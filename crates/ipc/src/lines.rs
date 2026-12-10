use std::io;

use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Maximum size of one line, not including its final newline.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    TooLarge,
    Truncated,
    Json(serde_json::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::TooLarge => write!(f, "IPC line exceeds {MAX_LINE_BYTES} bytes"),
            Self::Truncated => f.write_str("IPC line ended without a newline"),
            Self::Json(e) => write!(f, "invalid IPC JSON: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// A bounded line reader and writer on a duplex stream. A cancelled read can
/// be retried; a cancelled write must close the connection.
pub struct Lines<S> {
    stream: BufReader<S>,
    partial: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Lines<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream: BufReader::new(stream),
            partial: Vec::new(),
        }
    }

    pub async fn read(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        loop {
            let buf = self.stream.fill_buf().await.map_err(FrameError::Io)?;
            if buf.is_empty() {
                return if self.partial.is_empty() {
                    Ok(None)
                } else {
                    Err(FrameError::Truncated)
                };
            }
            let end = buf.iter().position(|&b| b == b'\n');
            let n = end.unwrap_or(buf.len());
            if self.partial.len() + n > MAX_LINE_BYTES {
                return Err(FrameError::TooLarge);
            }
            self.partial.extend_from_slice(&buf[..n]);
            self.stream.consume(n + usize::from(end.is_some()));
            if end.is_some() {
                return Ok(Some(std::mem::take(&mut self.partial)));
            }
        }
    }

    pub async fn write(&mut self, value: &impl Serialize) -> Result<(), FrameError> {
        let mut bytes = serde_json::to_vec(value).map_err(FrameError::Json)?;
        if bytes.len() > MAX_LINE_BYTES {
            return Err(FrameError::TooLarge);
        }
        bytes.push(b'\n');
        // Both socket types are unbuffered writers. In particular, flushing a
        // Windows named pipe can wait for the other end to read everything.
        self.stream
            .get_mut()
            .write_all(&bytes)
            .await
            .map_err(FrameError::Io)
    }
}
