//! Local socket service. A private I/O runtime handles framing, deadlines
//! and subscriptions; it never runs disk or compositor work.

use std::io;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use asciimural_ipc::{
    Endpoint, ErrorCode, Event, Failure, FrameError, Lines, Listener, Message, Request,
    RequestFrame, Response, ServerFrame,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Semaphore, broadcast, oneshot};
use tokio::task::JoinSet;
use tokio::time::{interval, sleep, timeout};

use crate::{
    control::{Pending, Work},
    live::Live,
};

const MAX_CLIENTS: usize = 16;
const MAX_PENDING: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const APPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Server {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(
        endpoint: Endpoint,
        live: Arc<Live>,
        work: mpsc::Sender<Work>,
    ) -> io::Result<Self> {
        let (ready, bound) = mpsc::sync_channel(0);
        let (stop, closed) = oneshot::channel();
        let thread = thread::Builder::new().name("ipc".into()).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            runtime.block_on(async move {
                match endpoint.bind().await {
                    Ok(listener) => {
                        let _ = ready.send(Ok(()));
                        serve(listener, live, work, closed).await;
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                }
            });
        })?;
        bound
            .recv()
            .map_err(|_| io::Error::other("IPC listener stopped during startup"))??;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn serve(
    listener: Listener,
    live: Arc<Live>,
    work: mpsc::Sender<Work>,
    mut closed: oneshot::Receiver<()>,
) {
    let pending = Arc::new(Semaphore::new(MAX_PENDING));
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = &mut closed => break,
            _ = clients.join_next(), if !clients.is_empty() => {},
            // One extra slot for a bounded busy reply, including on Windows
            // where accepting also creates the next listening pipe instance.
            conn = listener.accept(), if clients.len() <= MAX_CLIENTS => {
                match conn {
                    Ok(stream) => {
                        let mut lines = Lines::new(stream);
                        if clients.len() == MAX_CLIENTS {
                            clients.spawn(async move {
                                // Read the request before closing so a valid client sees the
                                // busy reply, not a reset due to unread input.
                                let _ = timeout(WRITE_TIMEOUT, lines.read()).await;
                                reject(&mut lines, None, busy()).await;
                            });
                        } else {
                            clients.spawn(session(lines, live.clone(), work.clone(), pending.clone()));
                        }
                    }
                    Err(e) => {
                        log::warn!("IPC accept: {e}");
                        tokio::select! { _ = &mut closed => break, _ = sleep(Duration::from_millis(250)) => {} }
                    }
                }
            }
        }
    }
    if live.quitting() {
        // Let subscriptions flush Quit before cancelling the client tasks.
        let _ = timeout(WRITE_TIMEOUT, live.wait_for_subscribers()).await;
    }
    clients.shutdown().await;
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    mut lines: Lines<S>,
    live: Arc<Live>,
    work: mpsc::Sender<Work>,
    pending: Arc<Semaphore>,
) {
    loop {
        let line = match timeout(READ_TIMEOUT, lines.read()).await {
            Ok(Ok(Some(line))) => line,
            Ok(Err(FrameError::Io(_))) | Ok(Ok(None)) => return,
            Ok(Err(e)) => {
                reject(
                    &mut lines,
                    None,
                    Failure::new(ErrorCode::Protocol, e.to_string()),
                )
                .await;
                return;
            }
            Err(_) => return,
        };
        let RequestFrame { id, request, .. } = match RequestFrame::decode(&line) {
            Ok(request) => request,
            Err((id, failure)) => {
                reject(&mut lines, id, failure).await;
                return;
            }
        };
        let result = match request {
            Request::Status => Ok(Response::Status {
                status: live.status(),
            }),
            Request::Resources => Ok(Response::Resources {
                resources: live.resources(),
            }),
            Request::Subscribe => {
                subscribe(&mut lines, id, &live).await;
                return;
            }
            _ => dispatch(request, &work, &pending).await,
        };
        let message = match result {
            Ok(response) => Message::Response { response },
            Err(error) => Message::Error { error },
        };
        if !send(&mut lines, Some(id), message).await {
            return;
        }
    }
}

async fn dispatch(
    request: Request,
    work: &mpsc::Sender<Work>,
    pending: &Arc<Semaphore>,
) -> Result<Response, Failure> {
    let permit = pending.clone().try_acquire_owned().map_err(|_| busy())?;
    let (reply, result) = oneshot::channel();
    let unavailable = || {
        Failure::new(
            ErrorCode::Unavailable,
            "the asciimural daemon is shutting down",
        )
    };
    work.send(Work::Ipc(
        request,
        Pending {
            reply,
            _permit: permit,
        },
    ))
    .map_err(|_| unavailable())?;
    timeout(APPLY_TIMEOUT, result)
        .await
        .map_err(|_| {
            Failure::new(
                ErrorCode::Busy,
                "the daemon did not apply the request in time; check status before retrying",
            )
        })?
        .map_err(|_| unavailable())?
}

fn busy() -> Failure {
    Failure::new(
        ErrorCode::Busy,
        "the asciimural daemon is busy; try again shortly",
    )
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    lines: &mut Lines<S>,
    id: Option<u64>,
    message: Message,
) -> bool {
    let frame = ServerFrame::new(id, message);
    match timeout(WRITE_TIMEOUT, lines.write(&frame)).await {
        Ok(Ok(())) => true,
        Ok(Err(FrameError::TooLarge)) => {
            let frame = ServerFrame::new(
                id,
                Message::Error {
                    error: Failure::new(ErrorCode::Io, "IPC reply exceeds the line limit"),
                },
            );
            matches!(
                timeout(WRITE_TIMEOUT, lines.write(&frame)).await,
                Ok(Ok(()))
            )
        }
        _ => false,
    }
}

async fn reject<S: AsyncRead + AsyncWrite + Unpin>(
    lines: &mut Lines<S>,
    id: Option<u64>,
    error: Failure,
) {
    if send(lines, id, Message::Error { error }).await {
        // A named pipe server must stay open until the client reads the
        // terminal reply. Bound that grace period even if it never reads it.
        #[cfg(windows)]
        sleep(WRITE_TIMEOUT).await;
    }
}

async fn subscribe<S: AsyncRead + AsyncWrite + Unpin>(lines: &mut Lines<S>, id: u64, live: &Live) {
    let (status, mut events) = live.subscribe();
    let mut fps: std::collections::BTreeMap<_, _> =
        status.screens.iter().map(|s| (s.id, s.fps)).collect();
    if !send(
        lines,
        Some(id),
        Message::Response {
            response: Response::Status { status },
        },
    )
    .await
    {
        return;
    }
    // A subscription opened during shutdown may have missed the broadcast.
    if live.quitting() {
        send(lines, None, Message::Event { event: Event::Quit }).await;
        return;
    }
    let sample = Duration::from_secs(1);
    let mut tick = interval(sample);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick.tick().await;
    loop {
        tokio::select! {
            biased;
            line = lines.read() => {
                if matches!(line, Ok(Some(_))) {
                    reject(lines, None, Failure::new(ErrorCode::Protocol, "event subscriptions are read-only; use another connection for requests")).await;
                }
                return;
            }
            event = events.recv() => {
                match event {
                    Ok(event) => {
                        let quit = matches!(event, Event::Quit);
                        if !send(lines, None, Message::Event { event }).await || quit { return; }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        reject(lines, None, Failure::new(ErrorCode::Busy, "missed events; reconnect and subscribe again")).await;
                        return;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
            _ = tick.tick() => {
                let mut next = std::collections::BTreeMap::new();
                for screen in live.status().screens {
                    next.insert(screen.id, screen.fps);
                    if fps.get(&screen.id).copied().unwrap_or_default() != screen.fps
                        && !send(lines, None, Message::Event { event: Event::Fps { id: screen.id, fps: screen.fps } }).await
                    { return; }
                }
                fps = next;
            }
        }
    }
}
