use crate::{
    Checked, Result,
    execution::{Attachment, Input},
    service::Service,
};
use remote_codex_protocol::{
    Call, Fault, Frame, Request, TEXT_STREAM_BUSY, TEXT_STREAM_CHUNK, TextReadHeader, codec,
};
use serde_json::{Value, json};
use std::{
    io,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncWrite, BufReader},
    net::UnixStream,
};

pub(crate) async fn connection(service: Arc<Service>, stream: UnixStream) -> Result<()> {
    let credentials = stream
        .peer_cred()
        .checked("CONNECTION_DENIED", "cannot inspect execution peer")?;
    if credentials.uid() != nix::unistd::geteuid().as_raw() {
        return Err(Fault::new(
            "CONNECTION_DENIED",
            "execution peer has another identity",
        ));
    }
    let (read, mut write) = stream.into_split();
    let mut reader = codec::Reader::new(BufReader::new(read));
    let call: Call = tokio::time::timeout(Duration::from_secs(15), reader.next())
        .await
        .checked("TIMEOUT", "execution handshake timed out")?
        .checked("INVALID_REQUEST", "invalid execution handshake")?
        .ok_or_else(|| Fault::new("CONNECTION_CLOSED", "execution handshake missing"))?;
    if matches!(&call.request, Request::Transfer { .. }) {
        return crate::transfers::serve(&service, &call, reader.into_inner(), write).await;
    }
    if let Request::WorkspaceText {
        workspace,
        expected_root,
        path,
    } = &call.request
    {
        let result = async {
            service.validate(&call)?;
            if call.expected_identity.as_deref() != Some(&service.store.identity) {
                return Err(Fault::new(
                    "CONNECTION_DENIED",
                    "Workspace text streaming requires a verified installation identity",
                ));
            }
            let permit = service
                .workspace_text_streams
                .clone()
                .try_acquire_owned()
                .checked(
                    TEXT_STREAM_BUSY,
                    "Too many workspace text reads. Retry shortly.",
                )?;
            let (workspace, expected_root, path) =
                (workspace.clone(), expected_root.clone(), path.clone());
            tokio::task::spawn_blocking(move || {
                let text = crate::files::read_text(&workspace, &expected_root, &path)?;
                // Keep the admission slot while the snapshot is being read or sent.
                Ok((permit, text))
            })
            .await
            .checked("FILE_SERVICE", "File service stopped.")?
        }
        .await;
        let (_permit, text) = match result {
            Ok(snapshot) => snapshot,
            Err(error) => return write_text_frame(&mut write, Frame::Error(error)).await,
        };
        write_text_frame(
            &mut write,
            Frame::Result(json!(TextReadHeader {
                revision: text.revision,
                length: text.text.len(),
            })),
        )
        .await?;
        let mut remaining = text.text.as_str();
        while !remaining.is_empty() {
            let end = remaining.floor_char_boundary(TEXT_STREAM_CHUNK);
            let (chunk, rest) = remaining.split_at(end);
            write_text_frame(&mut write, Frame::Result(Value::String(chunk.into()))).await?;
            remaining = rest;
        }
        return write_text_frame(&mut write, Frame::Result(Value::Null)).await;
    }
    let validation = service.validate(&call);
    let streaming = matches!(&call.request, Request::AttachExecution { .. });
    if validation.is_err() || !streaming {
        let result = match validation {
            Ok(()) => service.dispatch(&call).await,
            Err(error) => Err(error),
        };
        let frame = match result {
            Ok(value) => Frame::Result(value),
            Err(error) => Frame::Error(error),
        };
        let stopping = matches!(
            (&call.request, &frame),
            (Request::StopForUpdate, Frame::Result(_))
        );
        let written = codec::write(&mut write, &frame)
            .await
            .checked("CONNECTION_CLOSED", "cannot deliver execution response");
        if stopping {
            service.trigger_shutdown();
        }
        return written;
    }
    let result = async {
    let Request::AttachExecution { channel, after } = &call.request else {
        return Ok(());
    };
    if call.expected_identity.as_deref() != Some(&service.store.identity) {
        return Err(Fault::new(
            "CONNECTION_DENIED",
            "execution streaming requires a verified installation identity",
        ));
    }
    let handle = service.execution(&call.profile, channel).await?;
    let epoch = handle.begin_attachment();
    let _attachment = Attachment(handle.clone(), epoch);
    handle.send_with_backpressure(Input::Touch(epoch)).await?;
    codec::write(
        &mut write,
        &Frame::Result(json!({"channel":channel,"cursor":after})),
    )
    .await
    .checked("CONNECTION_CLOSED", "cannot attach execution")?;
    let mut cursor = *after;
    let mut acknowledged = 0;
    let mut deferred = None;
    let mut timer = tokio::time::interval(Duration::from_millis(250));
    loop {
        if handle.epoch.load(Ordering::Acquire) != epoch {
            return Ok(());
        }
        let events = service.store.execution_events(channel, cursor).await?;
        for (next, message) in events {
            codec::write(
                &mut write,
                &Frame::Event {
                    cursor: next,
                    message,
                },
            )
            .await
            .checked("CONNECTION_CLOSED", "execution subscriber disconnected")?;
            cursor = next;
        }
        if !handle.alive.load(Ordering::Acquire) {
            return Err(Fault::unknown("execution backend closed"));
        }
        tokio::select! {
            frame=async {
                match deferred.take() {
                    Some(frame) => frame,
                    None => reader.next::<Frame>().await,
                }
            }=>match frame.checked("CONNECTION_CLOSED","execution subscriber disconnected")? {
                Some(Frame::Execute{operation,message,replay,approval,permissions})=>{
                    uuid::Uuid::parse_str(&operation).map_err(|_|Fault::new("INVALID_REQUEST","invalid execution operation identity"))?;
                    handle.send_with_backpressure(Input::Execute{operation,message,replay,approval,permissions}).await?;
                }
                Some(Frame::Ack{cursor:ack}) if ack<=cursor=>{
                    let (highest, next) = coalesce_acks(&mut reader, ack, cursor).await;
                    deferred = next;
                    if highest > acknowledged {
                        service.store.acknowledge_events(channel, highest).await?;
                        acknowledged = highest;
                    }
                }
                Some(Frame::Heartbeat)=>{handle.send_with_backpressure(Input::Touch(epoch)).await?;codec::write(&mut write, &Frame::Heartbeat).await.checked("CONNECTION_CLOSED", "cannot acknowledge heartbeat")?;},
                Some(Frame::Detach)=>{handle.note_disconnection(epoch);handle.send_with_backpressure(Input::Detached(epoch)).await?;return Ok(())},
                None=>return Ok(()),
                _=>return Err(Fault::new("INVALID_REQUEST","unexpected execution frame")),
            },
            _=handle.changed.notified()=>{},
            _=timer.tick()=>{},
        }
    }
    }.await;
    if let Err(error) = &result {
        let _ = codec::write(&mut write, &Frame::Error(error.clone())).await;
    }
    result
}

async fn write_text_frame(write: &mut (impl AsyncWrite + Unpin), frame: Frame) -> Result<()> {
    codec::write(write, &frame)
        .await
        .checked("CONNECTION_CLOSED", "Cannot deliver workspace text.")
}

async fn coalesce_acks(
    reader: &mut codec::Reader<impl AsyncBufRead + Unpin>,
    mut highest: i64,
    sent: i64,
) -> (i64, Option<io::Result<Option<Frame>>>) {
    for _ in 1..64 {
        let next = tokio::select! {
            biased;
            frame = reader.next::<Frame>() => Some(frame),
            _ = std::future::ready(()) => None,
        };
        match next {
            Some(Ok(Some(Frame::Ack { cursor }))) if cursor <= sent => {
                highest = highest.max(cursor);
            }
            other => return (highest, other),
        }
    }
    (highest, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use remote_codex_protocol::VERSION;
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn workspace_text_returns_admission_fault_and_releases_slots_on_disconnect()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        std::fs::create_dir(&project)?;
        let (workspace, expected_root) =
            crate::config::workspace_identity(project.to_str().ok_or("invalid test path")?).await?;
        std::fs::write(project.join("note.txt"), "\x01".repeat(TEXT_STREAM_CHUNK))?;
        let service = Service::open(&root.path().join("state")).await?;
        let admission = service.workspace_text_streams.clone();
        let request = Call {
            protocol: VERSION,
            id: "test".into(),
            profile: "test".into(),
            expected_identity: Some(service.store.identity.clone()),
            request: Request::WorkspaceText {
                workspace,
                expected_root,
                path: "note.txt".into(),
            },
        };

        let slots = admission.available_permits() as u32;
        let held = admission.clone().try_acquire_many_owned(slots)?;
        let (mut peer, socket) = UnixStream::pair()?;
        let worker = tokio::spawn(connection(service.clone(), socket));
        codec::write(&mut peer, &request).await?;
        let mut reader = codec::Reader::new(BufReader::new(peer));
        let Some(Frame::Error(error)) = reader.next().await? else {
            return Err("expected admission error frame".into());
        };
        assert_eq!(error.code, TEXT_STREAM_BUSY);
        worker.await??;
        drop(held);

        let (mut peer, socket) = UnixStream::pair()?;
        let worker = tokio::spawn(connection(service, socket));
        codec::write(&mut peer, &request).await?;
        drop(peer);
        assert!(worker.await?.is_err());
        assert_eq!(admission.available_permits(), slots as usize);
        Ok(())
    }

    #[tokio::test]
    async fn workspace_text_checks_bindings_and_streams_one_revision()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        std::fs::create_dir(&project)?;
        let (workspace, identity) =
            crate::config::workspace_identity(project.to_str().ok_or("invalid test path")?).await?;
        let text = "\x01".repeat(TEXT_STREAM_CHUNK - 1) + "🙂\r\n";
        std::fs::write(project.join("note.txt"), &text)?;
        let service = Service::open(&root.path().join("state")).await?;
        let read = |expected_identity, expected_root| Call {
            protocol: VERSION,
            id: "test".into(),
            profile: "test".into(),
            expected_identity,
            request: Request::WorkspaceText {
                workspace: workspace.clone(),
                expected_root,
                path: "note.txt".into(),
            },
        };

        let (mut peer, socket) = UnixStream::pair()?;
        let worker = tokio::spawn(connection(service.clone(), socket));
        codec::write(
            &mut peer,
            &read(Some(service.store.identity.clone()), identity.clone()),
        )
        .await?;
        peer.shutdown().await?;
        let mut reader = codec::Reader::new(BufReader::new(peer));
        let Some(Frame::Result(header)) = reader.next().await? else {
            return Err("expected text header".into());
        };
        let header: TextReadHeader = serde_json::from_value(header)?;
        assert_eq!(
            header.revision,
            format!("{:x}", Sha256::digest(text.as_bytes()))
        );
        assert_eq!(header.length, text.len());
        let Some(Frame::Result(Value::String(first))) = reader.next().await? else {
            return Err("expected first text frame".into());
        };
        assert_eq!(first.len(), TEXT_STREAM_CHUNK - 1);
        let Some(Frame::Result(Value::String(last))) = reader.next().await? else {
            return Err("expected final text frame".into());
        };
        assert_eq!(first + &last, text);
        assert!(matches!(
            reader.next().await?,
            Some(Frame::Result(Value::Null))
        ));
        assert!(reader.next::<Frame>().await?.is_none());
        worker.await??;

        std::fs::rename(&project, root.path().join("moved"))?;
        std::fs::create_dir(&project)?;
        std::fs::write(project.join("note.txt"), "replacement")?;
        for (expected_identity, code) in [
            (None, "CONNECTION_DENIED"),
            (Some("wrong-installation".into()), "REMOTE_IDENTITY_CHANGED"),
            (Some(service.store.identity.clone()), "FILE_ROOT_CHANGED"),
        ] {
            let (mut peer, socket) = UnixStream::pair()?;
            let worker = tokio::spawn(connection(service.clone(), socket));
            codec::write(&mut peer, &read(expected_identity, identity.clone())).await?;
            let mut reader = codec::Reader::new(BufReader::new(peer));
            let Some(Frame::Error(error)) = reader.next().await? else {
                return Err("expected error frame".into());
            };
            assert_eq!(error.code, code);
            worker.await??;
        }
        Ok(())
    }
}
