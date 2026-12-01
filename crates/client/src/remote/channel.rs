use crate::{
    ClientError, Result,
    ssh::{SshTransport, quote},
    store::{ConnectionRecord, ServerAccess},
};
use remote_codex_protocol::{
    Call, Frame, MAX_TEXT_FILE, Request, TEXT_STREAM_CHUNK, TextReadHeader, VERSION, codec,
};
use serde_json::Value;
use std::time::Duration;

use tokio::io::{AsyncBufRead, BufReader};

pub(crate) struct Channel {
    pub(crate) reader: codec::Reader<BufReader<crate::ssh::Reader>>,
    pub(crate) writer: crate::ssh::Writer,
    _child: crate::ssh::SshProcess,
    pub(crate) expected_identity: Option<String>,
}

impl Channel {
    pub(crate) async fn open(
        ssh: &SshTransport,
        server: &ConnectionRecord,
        access: &ServerAccess,
    ) -> Result<Self> {
        let command = format!(
            "exec {} --state {} relay",
            quote(
                access
                    .service_executable
                    .as_deref()
                    .ok_or(ClientError::RemoteResponse)?
            )?,
            quote(
                access
                    .service_root
                    .as_deref()
                    .ok_or(ClientError::RemoteResponse)?
            )?
        );
        let mut child = ssh.execute(&server.endpoint, &command).await?;
        drain_diagnostics(child.stderr.take());
        let writer = child.stdin.take().ok_or(ClientError::RemoteResponse)?;
        let reader = codec::Reader::new(BufReader::new(
            child.stdout.take().ok_or(ClientError::RemoteResponse)?,
        ));
        Ok(Self {
            reader,
            writer,
            _child: child,
            expected_identity: None,
        })
    }

    pub(crate) async fn call(
        &mut self,
        profile: &str,
        request: Request,
    ) -> Result<serde_json::Value> {
        let call = Call {
            protocol: VERSION,
            id: uuid::Uuid::new_v4().to_string(),
            profile: profile.into(),
            expected_identity: self.expected_identity.clone(),
            request,
        };
        codec::write(&mut self.writer, &call).await?;
        read_result(&mut self.reader).await
    }

    pub(crate) async fn read_workspace_text(
        &mut self,
        profile: &str,
        request: Request,
    ) -> Result<(String, String)> {
        let header: TextReadHeader = serde_json::from_value(
            tokio::time::timeout(Duration::from_secs(40), self.call(profile, request))
                .await
                .map_err(|_| ClientError::Timeout)??,
        )?;
        let text = read_text_chunks(&mut self.reader, header.length).await?;
        Ok((text, header.revision))
    }
}

async fn read_result(reader: &mut codec::Reader<impl AsyncBufRead + Unpin>) -> Result<Value> {
    match reader.next::<Frame>().await? {
        Some(Frame::Result(value)) => Ok(value),
        Some(Frame::Error(error)) => Err(error.into()),
        _ => Err(ClientError::RemoteResponse),
    }
}

async fn read_text_chunks(
    reader: &mut codec::Reader<impl AsyncBufRead + Unpin>,
    length: usize,
) -> Result<String> {
    if length > MAX_TEXT_FILE {
        return Err(ClientError::RemoteResponse);
    }
    let mut text = String::with_capacity(length);
    while text.len() < length {
        let value = tokio::time::timeout(Duration::from_secs(40), read_result(reader))
            .await
            .map_err(|_| ClientError::Timeout)??;
        let Value::String(chunk) = value else {
            return Err(ClientError::RemoteResponse);
        };
        let remaining = length - text.len();
        let maximum = remaining.min(TEXT_STREAM_CHUNK);
        // A full frame can end up to three bytes early at a UTF-8 boundary.
        let minimum = if remaining > TEXT_STREAM_CHUNK {
            maximum - 3
        } else {
            maximum
        };
        if !(minimum..=maximum).contains(&chunk.len()) {
            return Err(ClientError::RemoteResponse);
        }
        text.push_str(&chunk);
    }
    Ok(text)
}

pub(crate) fn drain_diagnostics(stderr: Option<crate::ssh::Reader>) {
    if let Some(mut stderr) = stderr {
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspace_text_chunks_require_exact_bounded_utf8_length() -> Result<()> {
        let first = "x".repeat(TEXT_STREAM_CHUNK - 1);
        let last = "🙂\r\n";
        let frame = |text: &str| format!("{}\n", serde_json::json!({"type":"result","data":text}));
        let input = frame(&first) + &frame(last);
        let length = first.len() + last.len();
        let mut reader = codec::Reader::new(input.as_bytes());
        assert_eq!(read_text_chunks(&mut reader, length).await?, first + last);

        for (input, length) in [
            (String::new(), 1),
            (frame(""), 1),
            (frame("🙂"), 3),
            (frame("a"), 2),
            (frame("a"), TEXT_STREAM_CHUNK + 1),
            (String::new(), MAX_TEXT_FILE + 1),
        ] {
            let mut reader = codec::Reader::new(input.as_bytes());
            assert!(matches!(
                read_text_chunks(&mut reader, length).await,
                Err(ClientError::RemoteResponse)
            ));
        }
        let mut reader = codec::Reader::new("".as_bytes());
        assert_eq!(read_text_chunks(&mut reader, 0).await?, "");
        Ok(())
    }
}
