use std::fmt;
use std::io;
use std::time::Duration;

use tokio::time::timeout;

use crate::endpoint::{CONNECT_TIMEOUT, Stream};
use crate::{
    Endpoint, Event, Failure, FrameError, Lines, Message, PROTOCOL_VERSION, Request, RequestFrame,
    Response, ServerFrame, Status,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug)]
pub enum ClientError {
    Connect(io::Error),
    Timeout,
    Disconnected,
    VersionMismatch { daemon: u32 },
    Protocol(String),
    Frame(FrameError),
    Rejected(Failure),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) =>
                write!(f, "the asciimural daemon is not running; start it with `asciimural daemon` ({e})"),
            Self::Connect(e) => write!(f, "can't connect to the asciimural daemon: {e}"),
            Self::Timeout => f.write_str("the asciimural daemon did not reply in time; check `asciimural status` before retrying a change"),
            Self::Disconnected => f.write_str("the asciimural daemon closed the connection"),
            Self::VersionMismatch { daemon } => write!(
                f, "IPC version mismatch: client speaks {PROTOCOL_VERSION}, daemon speaks {daemon}"
            ),
            Self::Protocol(message) => f.write_str(message),
            Self::Frame(e) => e.fmt(f),
            Self::Rejected(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ClientError {}

/// One request at a time. After a transport or protocol error, reconnect;
/// application-level rejections allow more requests on the same connection.
pub struct Client {
    lines: Lines<Stream>,
    next_id: u64,
}

impl Client {
    pub async fn connect(endpoint: &Endpoint) -> Result<Self, ClientError> {
        let stream = timeout(CONNECT_TIMEOUT, endpoint.connect())
            .await
            .map_err(|_| {
                ClientError::Connect(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IPC endpoint did not accept the connection",
                ))
            })?
            .map_err(ClientError::Connect)?;
        Ok(Self {
            lines: Lines::new(stream),
            next_id: 1,
        })
    }

    pub async fn request(&mut self, request: Request) -> Result<Response, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        timeout(REQUEST_TIMEOUT, async {
            self.lines
                .write(&RequestFrame {
                    version: PROTOCOL_VERSION,
                    id,
                    request,
                })
                .await
                .map_err(ClientError::Frame)?;
            let frame = receive(&mut self.lines).await?;
            match frame.message {
                Message::Response { response } if frame.id == Some(id) => Ok(response),
                Message::Error { error } if frame.id == Some(id) || frame.id.is_none() => {
                    Err(ClientError::Rejected(error))
                }
                _ => Err(ClientError::Protocol(
                    "unexpected reply from the asciimural daemon".into(),
                )),
            }
        })
        .await
        .map_err(|_| ClientError::Timeout)?
    }

    /// Converts the connection to a read-only event stream, with its initial
    /// snapshot. Reconnect and subscribe again after a disconnect.
    pub async fn subscribe(mut self) -> Result<(Status, Subscription), ClientError> {
        match self.request(Request::Subscribe).await? {
            Response::Status { status } => Ok((status, Subscription { lines: self.lines })),
            _ => Err(ClientError::Protocol(
                "expected an initial status snapshot".into(),
            )),
        }
    }
}

pub struct Subscription {
    lines: Lines<Stream>,
}

impl Subscription {
    pub async fn next_event(&mut self) -> Result<Event, ClientError> {
        let frame = receive(&mut self.lines).await?;
        match frame.message {
            Message::Event { event } if frame.id.is_none() => Ok(event),
            Message::Error { error } => Err(ClientError::Rejected(error)),
            _ => Err(ClientError::Protocol(
                "unexpected message on event subscription".into(),
            )),
        }
    }
}

async fn receive(lines: &mut Lines<Stream>) -> Result<ServerFrame, ClientError> {
    let line = lines
        .read()
        .await
        .map_err(ClientError::Frame)?
        .ok_or(ClientError::Disconnected)?;
    let text = std::str::from_utf8(&line)
        .map_err(|e| ClientError::Protocol(format!("invalid UTF-8 in IPC reply: {e}")))?;
    if !text.trim_start().starts_with('{') {
        return Err(ClientError::Protocol("expected an IPC reply object".into()));
    }
    #[derive(serde::Deserialize)]
    struct Version {
        version: u32,
    }
    // Check version before interpreting any version-dependent payload.
    let Version { version } =
        serde_json::from_str(text).map_err(|e| ClientError::Frame(FrameError::Json(e)))?;
    if version != PROTOCOL_VERSION {
        return Err(ClientError::VersionMismatch { daemon: version });
    }
    serde_json::from_str(text).map_err(|e| ClientError::Frame(FrameError::Json(e)))
}
