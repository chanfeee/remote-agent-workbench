mod delivery;
mod queue;

use crate::{
    error::{Error, Result},
    events::Event,
    state::{AppState, WindowState, unavailable},
};
use delivery::Stream;
use remote_codex_client::application::{SessionEvent, SessionHandle, SessionSnapshot};
use std::{
    collections::HashMap,
    ops::Deref,
    sync::{Arc, Weak, atomic::Ordering},
};
use tauri::{Manager, ipc::Channel};
use tokio::{sync::broadcast, time::Instant};

const WINDOW_BATCHES: usize = 16;

#[derive(Clone)]
pub(crate) struct LiveSession {
    pub stream_id: String,
    pub handle: SessionHandle,
}

impl Deref for LiveSession {
    type Target = SessionHandle;

    fn deref(&self) -> &Self::Target {
        &self.handle
    }
}

#[derive(serde::Serialize)]
pub(crate) struct SessionCheckpoint {
    pub stream_id: String,
    pub epoch: String,
    pub checkpoint_seq: String,
}

#[derive(Default)]
pub(crate) struct SessionStreams(HashMap<String, Stream>);

impl SessionStreams {
    pub(crate) fn retire_session(&mut self, id: &str) {
        self.0.retain(|_, stream| stream.session_id != id);
    }

    pub(crate) fn retire_all(&mut self) {
        self.0.clear();
    }

    fn room(&self) -> (usize, usize) {
        self.0.values().fold(
            (WINDOW_BATCHES, queue::MAX_BYTES),
            |(count, bytes), stream| {
                let (used_count, used_bytes) = stream.credits();
                (count - used_count, bytes - used_bytes)
            },
        )
    }
}

impl WindowState {
    pub(crate) fn attach_channel(&self, channel: Channel<Event>) -> Result<()> {
        let mut streams = self.session_streams.lock().map_err(|_| unavailable())?;
        let mut events = self.events.lock().map_err(|_| unavailable())?;
        *events = channel;
        self.attachment_epoch.fetch_add(1, Ordering::Relaxed);
        for stream in streams.0.values_mut() {
            stream.detach();
        }
        self.session_wake.notify_waiters();
        Ok(())
    }

    pub(crate) fn install_session(
        self: &Arc<Self>,
        handle: SessionHandle,
        app: tauri::AppHandle,
    ) -> Result<LiveSession> {
        let receiver = handle.events();
        let id = handle.session().id.clone();
        let stream_id = uuid::Uuid::new_v4().to_string();
        let live = LiveSession {
            stream_id: stream_id.clone(),
            handle,
        };
        {
            let mut streams = self.session_streams.lock().map_err(|_| unavailable())?;
            if self.closing.load(Ordering::Acquire) {
                return Err(unavailable());
            }
            let snapshot = live.snapshot()?;
            if snapshot.closed {
                return Err(Error::new(
                    "SESSION_CLOSED",
                    "The session closed during opening.",
                ));
            }
            let epoch = self.attachment_epoch.load(Ordering::Relaxed);
            let mut sessions = self.sessions.lock().map_err(|_| unavailable())?;
            streams.retire_session(&id);
            streams
                .0
                .insert(stream_id, Stream::new(id.clone(), epoch, snapshot));
            sessions.insert(id, live.clone());
        }
        self.session_wake.notify_waiters();
        let owner = Arc::downgrade(self);
        let running = live.clone();
        tokio::spawn(async move {
            let stream_id = running.stream_id.clone();
            if let Err(error) = pump(&owner, running, receiver, app).await {
                eprintln!("RAW session stream: {error:?}");
                if let Some(context) = owner.upgrade() {
                    let _ = context.retire_session_stream(&stream_id);
                    context.send(Event::Notice {
                        message: "Session updates stopped because the stream failed.".into(),
                    });
                }
            }
        });
        Ok(live)
    }

    pub(crate) fn session_opening(
        &self,
        live: &LiveSession,
    ) -> Result<(SessionCheckpoint, SessionSnapshot)> {
        let mut streams = self.session_streams.lock().map_err(|_| unavailable())?;
        let stream = streams.0.get_mut(&live.stream_id).ok_or_else(unavailable)?;
        let epoch = self.attachment_epoch.load(Ordering::Relaxed);
        if stream.epoch != epoch {
            stream.reopen(epoch, live.snapshot()?);
        }
        Ok((
            SessionCheckpoint {
                stream_id: live.stream_id.clone(),
                epoch: epoch.to_string(),
                checkpoint_seq: stream.checkpoint.to_string(),
            },
            stream.opening.clone(),
        ))
    }

    pub(crate) fn session_flow(&self, stream_id: &str, epoch: u64, control: Flow) -> Result<()> {
        let mut streams = self.session_streams.lock().map_err(|_| unavailable())?;
        if epoch != self.attachment_epoch.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(stream) = streams
            .0
            .get_mut(stream_id)
            .filter(|stream| stream.epoch == epoch)
        else {
            return Ok(());
        };
        match control {
            Flow::Ready(checkpoint) if !stream.ready(checkpoint) => {
                return Err(Error::new(
                    "SESSION_CHECKPOINT",
                    "The session checkpoint is no longer available.",
                ));
            }
            Flow::Ready(_) => {}
            Flow::Ack(through) => {
                stream.ack(through);
            }
            Flow::Resync(expected) => stream.resync(expected),
        }
        if stream.finished() {
            streams.0.remove(stream_id);
        }
        self.session_wake.notify_waiters();
        Ok(())
    }

    pub(crate) fn retire_session_stream(&self, id: &str) -> Result<()> {
        self.session_streams
            .lock()
            .map_err(|_| unavailable())?
            .0
            .remove(id);
        self.session_wake.notify_waiters();
        Ok(())
    }

    pub(crate) fn remove_live_session(&self, live: &LiveSession) -> Result<bool> {
        let mut sessions = self.sessions.lock().map_err(|_| unavailable())?;
        Ok(remove_incarnation(
            &mut sessions,
            &live.session().id,
            &live.stream_id,
            |session| &session.stream_id,
        ))
    }
}

pub(crate) enum Flow {
    Ready(u64),
    Ack(u64),
    Resync(u64),
}

pub(crate) fn sequence(value: &str) -> Result<u64> {
    value
        .parse()
        .map_err(|_| Error::new("SESSION_SEQUENCE", "Invalid session stream sequence."))
}

fn remove_incarnation<T>(
    sessions: &mut HashMap<String, T>,
    id: &str,
    incarnation: &str,
    stream_id: impl Fn(&T) -> &str,
) -> bool {
    if sessions
        .get(id)
        .is_some_and(|session| stream_id(session) == incarnation)
    {
        sessions.remove(id);
        true
    } else {
        false
    }
}

async fn pump(
    owner: &Weak<WindowState>,
    live: LiveSession,
    mut receiver: broadcast::Receiver<SessionEvent>,
    app: tauri::AppHandle,
) -> Result<()> {
    let mut ended = false;
    while let Some(context) = owner.upgrade() {
        let wake = context.session_wake.notified();
        let deadline = {
            let mut streams = context.session_streams.lock().map_err(|_| unavailable())?;
            let room = streams.room();
            let Some(stream) = streams.0.get_mut(&live.stream_id) else {
                return Ok(());
            };
            stream.flush(
                &live.stream_id,
                Instant::now(),
                room,
                || Ok(live.snapshot()?),
                |event| context.send(event),
            )?
        };
        let received = tokio::select! {
            event = receiver.recv(), if !ended => event,
            _ = wake => continue,
            _ = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => continue,
        };
        let mut changed = false;
        let event = match received {
            Ok(event) => Some(event),
            Err(broadcast::error::RecvError::Lagged(_)) => None,
            Err(broadcast::error::RecvError::Closed) => Some(SessionEvent::Closed { reason: None }),
        };
        if let Some(event) = &event {
            ended = matches!(event, SessionEvent::Closed { .. });
            changed = matches!(event, SessionEvent::SessionUpdated { .. });
        }
        if ended {
            changed |= context.remove_live_session(&live)?;
        }
        if changed {
            app.state::<AppState>().changed();
        }
        let mut streams = context.session_streams.lock().map_err(|_| unavailable())?;
        if let Some(stream) = streams.0.get_mut(&live.stream_id) {
            if let Some(event) = event {
                stream.replay.push(event, Instant::now())?;
            } else {
                stream.replay.lose_events();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_stream_cannot_remove_a_reopened_incarnation() {
        let mut sessions = HashMap::from([("session".into(), "replacement".to_owned())]);
        assert!(!remove_incarnation(
            &mut sessions,
            "session",
            "closed",
            String::as_str
        ));
        assert_eq!(sessions["session"], "replacement");
        assert!(remove_incarnation(
            &mut sessions,
            "session",
            "replacement",
            String::as_str
        ));
        assert!(sessions.is_empty());
    }
}
