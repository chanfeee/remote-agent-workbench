use crate::{
    Checked, Result,
    execution::{Attachment, Input},
    service::Service,
};
use remote_codex_protocol::{Call, Fault, Frame, Request, codec};
use serde_json::json;
use std::{
    io,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, BufReader},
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
    let epoch = handle.epoch.fetch_add(1, Ordering::AcqRel) + 1;
    let _attachment = Attachment(handle.clone(), epoch);
    handle.note_attachment(epoch, true);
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
                Some(Frame::Detach)=>{handle.note_attachment(epoch, false);handle.send_with_backpressure(Input::Detached(epoch)).await?;return Ok(())},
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
