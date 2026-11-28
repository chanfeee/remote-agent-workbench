use super::queue::{MAX_BYTES, Next, Replay};
use crate::{error::Result, events::Event};
use remote_codex_client::application::SessionSnapshot;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

const WATCHDOG: Duration = Duration::from_secs(5);
const STREAM_BATCHES: usize = 4;

pub(super) struct Stream {
    pub(super) session_id: String,
    pub(super) epoch: u64,
    pub(super) opening: SessionSnapshot,
    pub(super) checkpoint: u64,
    pub(super) replay: Replay,
    ready: bool,
    applied: u64,
    sent: u64,
    high_water: u64,
    flights: VecDeque<Flight>,
}

struct Flight {
    through: u64,
    bytes: usize,
    retry_at: Instant,
    event: Event,
}

impl Stream {
    pub(super) fn new(session_id: String, epoch: u64, opening: SessionSnapshot) -> Self {
        Self {
            session_id,
            epoch,
            opening,
            checkpoint: 0,
            replay: Replay::default(),
            ready: false,
            applied: 0,
            sent: 0,
            high_water: 0,
            flights: VecDeque::new(),
        }
    }

    pub(super) fn detach(&mut self) {
        self.ready = false;
        self.flights.clear();
    }

    pub(super) fn reopen(&mut self, epoch: u64, mut opening: SessionSnapshot) {
        self.detach();
        self.epoch = epoch;
        opening.closed |= self.replay.closed.is_some();
        self.opening = opening;
        self.checkpoint = self.replay.through;
        self.applied = self.checkpoint;
        self.sent = self.checkpoint;
        self.high_water = self.checkpoint;
    }

    pub(super) fn ready(&mut self, checkpoint: u64) -> bool {
        if checkpoint != self.checkpoint {
            return false;
        }
        self.ready = true;
        self.replay.acknowledge(checkpoint);
        true
    }

    pub(super) fn ack(&mut self, through: u64) -> bool {
        if !self.ready || through > self.high_water {
            return false;
        }
        self.applied = self.applied.max(through);
        self.sent = self.sent.max(self.applied);
        self.replay.acknowledge(self.applied);
        while self
            .flights
            .front()
            .is_some_and(|flight| flight.through <= self.applied)
        {
            self.flights.pop_front();
        }
        true
    }

    pub(super) fn resync(&mut self, through: u64) {
        if self.ack(through) {
            self.rewind();
        }
    }

    pub(super) fn finished(&self) -> bool {
        self.replay.closed.is_some_and(|seq| seq <= self.applied)
    }

    pub(super) fn credits(&self) -> (usize, usize) {
        (
            self.flights.len(),
            self.flights.iter().map(|flight| flight.bytes).sum(),
        )
    }

    fn rewind(&mut self) {
        self.flights.clear();
        self.sent = self.applied;
    }

    fn retry(&mut self, now: Instant, send: &mut impl FnMut(Event)) {
        let Some(first) = self.flights.front() else {
            return;
        };
        if first.retry_at > now {
            return;
        }
        if matches!(first.event, Event::SessionBatch { .. })
            && matches!(self.replay.next(self.applied, now), Next::Checkpoint)
        {
            self.rewind();
            return;
        }
        // Preserve the original batch boundaries when an ACK or a frame was lost.
        for flight in &mut self.flights {
            flight.retry_at = now + WATCHDOG;
            send(flight.event.clone());
        }
    }

    pub(super) fn flush(
        &mut self,
        stream_id: &str,
        now: Instant,
        room: (usize, usize),
        snapshot: impl Fn() -> Result<SessionSnapshot>,
        mut send: impl FnMut(Event),
    ) -> Result<Option<Instant>> {
        if !self.ready {
            return Ok(None);
        }
        let (before_count, before_bytes) = self.credits();
        self.retry(now, &mut send);
        let (count, bytes) = self.credits();
        let mut room = (room.0 + before_count - count, room.1 + before_bytes - bytes);
        let mut flush_at = None;
        while self.flights.len() < STREAM_BATCHES && room.0 > 0 && room.1 > 0 {
            let (through, event, bytes) = match self.replay.next(self.sent, now) {
                Next::Batch {
                    first,
                    last,
                    entries,
                } => {
                    let event = Event::SessionBatch {
                        stream_id: stream_id.into(),
                        session_id: self.session_id.clone(),
                        epoch: self.epoch.to_string(),
                        first_seq: first.to_string(),
                        last_seq: last.to_string(),
                        entries,
                    };
                    let bytes = wire_size(&event)?;
                    if bytes > MAX_BYTES {
                        self.checkpoint_event(stream_id, &snapshot)?
                    } else {
                        (last, event, bytes)
                    }
                }
                Next::Checkpoint => self.checkpoint_event(stream_id, &snapshot)?,
                Next::Wait(at) => {
                    flush_at = Some(at);
                    break;
                }
                Next::Idle => break,
            };
            if bytes > room.1 {
                break;
            }
            self.sent = through;
            self.high_water = self.high_water.max(through);
            send(event.clone());
            self.flights.push_back(Flight {
                through,
                bytes,
                retry_at: now + WATCHDOG,
                event,
            });
            room = (room.0 - 1, room.1 - bytes);
        }
        Ok(
            [flush_at, self.flights.front().map(|flight| flight.retry_at)]
                .into_iter()
                .flatten()
                .min(),
        )
    }

    fn checkpoint_event(
        &self,
        stream_id: &str,
        snapshot: impl FnOnce() -> Result<SessionSnapshot>,
    ) -> Result<(u64, Event, usize)> {
        let through = self.replay.through;
        let mut snapshot = snapshot()?;
        if self.replay.closed.is_some() {
            snapshot.closed = true;
        }
        let event = Event::SessionCheckpoint {
            stream_id: stream_id.into(),
            session_id: self.session_id.clone(),
            epoch: self.epoch.to_string(),
            through_seq: through.to_string(),
            snapshot: Box::new(snapshot),
            pending_controls: self.replay.controls(),
        };
        // Replay bounds pending controls separately from the snapshot. Charge
        // the full byte window if the recovery frame exceeds the batch budget.
        let bytes = wire_size(&event)?.min(MAX_BYTES);
        Ok((through, event, bytes))
    }
}

fn wire_size(event: &Event) -> serde_json::Result<usize> {
    Ok(serde_json::to_vec(event)?.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::Error, session_streams::sequence};
    use remote_codex_client::application::SessionEvent;

    fn opening() -> Result<SessionSnapshot> {
        use remote_codex_client::application::{CollaborationMode, ConfirmedSettings};
        Ok(SessionSnapshot {
            status: Default::default(),
            current_turn: None,
            goal: None,
            plan: None,
            settings: ConfirmedSettings {
                mode: CollaborationMode::Agent,
                model: "model".into(),
                effort: None,
                service_tier: None,
                summary: None,
                plan_effort: None,
                full_access: false,
                approval_policy: "never".into(),
                reviewer: "user".into(),
            },
            environment: serde_json::from_value(serde_json::json!({"status": "ready"}))?,
            turn: None,
            pending: vec![],
            closed: false,
        })
    }

    #[test]
    fn handshake_cumulative_ack_gap_replay_and_watchdog() -> Result<()> {
        let now = Instant::now();
        let mut stream = Stream::new("session".into(), 1, opening()?);
        let mut emitted = Vec::new();
        let mut flush = |stream: &mut Stream, at| {
            emitted.clear();
            stream.flush("stream", at, (16, MAX_BYTES), opening, |event| {
                emitted.push(event)
            })?;
            emitted
                .iter()
                .map(|event| match event {
                    Event::SessionBatch { last_seq, .. } => sequence(last_seq),
                    _ => Err(Error::new("TEST_DELIVERY", "expected replay batch")),
                })
                .collect::<Result<Vec<_>>>()
        };
        for index in 1..=5 {
            stream.replay.push(
                SessionEvent::Warning {
                    message: index.to_string(),
                },
                now,
            )?;
        }
        assert!(flush(&mut stream, now)?.is_empty());
        assert!(!stream.ready(1));
        assert!(stream.ready(0));
        assert_eq!(flush(&mut stream, now)?, [1, 2, 3, 4]);
        assert!(flush(&mut stream, now + WATCHDOG - Duration::from_millis(1))?.is_empty());
        assert_eq!(flush(&mut stream, now + WATCHDOG)?, [1, 2, 3, 4]);
        assert!(!stream.ack(5));
        assert!(stream.ack(2));
        assert_eq!(flush(&mut stream, now + WATCHDOG)?, [5]);
        stream.resync(3);
        assert_eq!(flush(&mut stream, now + WATCHDOG)?, [4, 5]);
        assert!(stream.ack(5));
        assert_eq!(stream.credits(), (0, 0));
        Ok(())
    }

    #[test]
    fn watchdog_checkpoints_an_overwritten_batch_and_keeps_close_until_ack() -> Result<()> {
        let now = Instant::now();
        let mut stream = Stream::new("session".into(), 1, opening()?);
        assert!(stream.ready(0));
        stream.replay.push(
            SessionEvent::ApprovalRequested {
                request_id: "waiting".into(),
                description: "Review".into(),
                thread_id: None,
                subagent: false,
            },
            now,
        )?;
        stream.flush("stream", now, (16, MAX_BYTES), opening, |_| {})?;
        for _ in 0..256 {
            stream.replay.push(
                SessionEvent::Warning {
                    message: "queued".into(),
                },
                now,
            )?;
        }
        stream
            .replay
            .push(SessionEvent::Closed { reason: None }, now)?;
        let mut emitted = Vec::new();
        stream.flush(
            "stream",
            now + WATCHDOG,
            (16, MAX_BYTES),
            opening,
            |event| emitted.push(event),
        )?;
        let [
            Event::SessionCheckpoint {
                through_seq,
                snapshot,
                pending_controls,
                ..
            },
        ] = emitted.as_slice()
        else {
            return Err(Error::new("TEST_DELIVERY", "expected checkpoint"));
        };
        assert_eq!(through_seq, "258");
        assert!(snapshot.closed);
        assert!(matches!(
            pending_controls.as_slice(),
            [
                SessionEvent::ApprovalRequested { .. },
                SessionEvent::Closed { .. }
            ]
        ));
        assert!(!stream.finished());
        assert!(stream.ack(258));
        assert!(stream.finished());
        assert!(stream.replay.controls().is_empty());
        Ok(())
    }
}
