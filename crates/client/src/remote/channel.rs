use crate::{
    ClientError, Result,
    ssh::{SshTransport, quote},
    store::{ConnectionRecord, ServerAccess},
};
use remote_codex_protocol::{
    Call, Frame, MAX_TEXT_FILE, Request, TEXT_STREAM_CHUNK, TextReadHeader, VERSION, codec,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncWriteExt, BufReader};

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
        self.send(profile, request).await?;
        read_result(&mut self.reader).await
    }

    async fn send(&mut self, profile: &str, request: Request) -> Result<()> {
        let call = Call {
            protocol: VERSION,
            id: uuid::Uuid::new_v4().to_string(),
            profile: profile.into(),
            expected_identity: self.expected_identity.clone(),
            request,
        };
        codec::write(&mut self.writer, &call).await?;
        Ok(())
    }

    pub(crate) async fn read_workspace_text(
        mut self,
        profile: &str,
        request: Request,
    ) -> Result<(String, String)> {
        self.send(profile, request).await?;
        // This request has no follow-up writes. EOF lets the relay exit
        // promptly if an older service closes without sending a response.
        tokio::time::timeout(Duration::from_secs(10), self.writer.shutdown())
            .await
            .map_err(|_| ClientError::Timeout)??;
        drop(self.writer);
        let header: TextReadHeader = match next_text_frame(&mut self.reader).await? {
            Some(Frame::Result(value)) => {
                serde_json::from_value(value).map_err(|_| invalid_text_stream())?
            }
            Some(Frame::Error(error)) => return Err(error.into()),
            // Older services close the relay on an unknown request. The
            // caller rechecks the identity and capability before using it.
            None => return Err(ClientError::RemoteResponse),
            _ => return Err(invalid_text_stream()),
        };
        let text = read_text_chunks(&mut self.reader, &header).await?;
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
    header: &TextReadHeader,
) -> Result<String> {
    let length = header.length;
    if length > MAX_TEXT_FILE {
        return Err(invalid_text_stream());
    }
    let mut text = String::with_capacity(length);
    while text.len() < length {
        let Some(Frame::Result(Value::String(chunk))) = next_text_frame(reader).await? else {
            return Err(invalid_text_stream());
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
            return Err(invalid_text_stream());
        }
        text.push_str(&chunk);
    }
    // The terminator ends this one-shot response without waiting for SSH exit.
    if !matches!(
        next_text_frame(reader).await?,
        Some(Frame::Result(Value::Null))
    ) || text.contains('\0')
        || format!("{:x}", Sha256::digest(text.as_bytes())) != header.revision
    {
        return Err(invalid_text_stream());
    }
    Ok(text)
}

fn invalid_text_stream() -> ClientError {
    ClientError::RemoteFault(
        "FILE_READ_INTEGRITY".into(),
        "Cannot verify the remote file contents. Retry opening the file.".into(),
        false,
    )
}

async fn next_text_frame(
    reader: &mut codec::Reader<impl AsyncBufRead + Unpin>,
) -> Result<Option<Frame>> {
    Ok(tokio::time::timeout(Duration::from_secs(40), reader.next())
        .await
        .map_err(|_| ClientError::Timeout)??)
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
        let end = "{\"type\":\"result\",\"data\":null}\n";
        let header = |text: &str| TextReadHeader {
            revision: format!("{:x}", Sha256::digest(text.as_bytes())),
            length: text.len(),
        };
        let input = frame(&first) + &frame(last) + end;
        let expected = first + last;
        let mut reader = codec::Reader::new(input.as_bytes());
        assert_eq!(
            read_text_chunks(&mut reader, &header(&expected)).await?,
            expected
        );

        for (input, header) in [
            (String::new(), header("a")),
            (frame(""), header("a")),
            (frame("🙂"), header("abc")),
            (frame("a") + end, header("ab")),
            (frame("a") + end, header("b")),
            (frame("a"), header("a")),
            (frame("a") + end, header("")),
            (frame("\0") + end, header("\0")),
            (frame("a"), header(&"x".repeat(TEXT_STREAM_CHUNK + 1))),
            (
                String::new(),
                TextReadHeader {
                    revision: String::new(),
                    length: MAX_TEXT_FILE + 1,
                },
            ),
        ] {
            let mut reader = codec::Reader::new(input.as_bytes());
            assert!(
                read_text_chunks(&mut reader, &header)
                    .await
                    .is_err_and(|error| error.code() == "FILE_READ_INTEGRITY")
            );
        }
        let mut reader = codec::Reader::new(end.as_bytes());
        assert_eq!(read_text_chunks(&mut reader, &header("")).await?, "");

        let (mut sender, receiver) = tokio::io::duplex(128);
        sender.write_all(end.as_bytes()).await?;
        let mut reader = codec::Reader::new(BufReader::new(receiver));
        let empty = header("");
        let received = tokio::time::timeout(
            Duration::from_secs(1),
            read_text_chunks(&mut reader, &empty),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        assert_eq!(received, "");
        drop(sender);
        Ok(())
    }
}
