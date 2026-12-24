//! One WebSocket connection: owns one engine process and drives [`UsiSession`].

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Split};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use tracing::Instrument as _;

use crate::config::{Config, EngineProfile};
use crate::protocol::{ClientMessage, ErrorCode, ServerEvent, ServerFrame};
use crate::usi::{Output, Timing, UsiSession};

/// Everything a new socket session needs.
pub(crate) struct SessionContext {
    pub(crate) profile: EngineProfile,
    pub(crate) config: Arc<Config>,
}

pub(crate) async fn run(socket: WebSocket, context: SessionContext) {
    let session_id = uuid::Uuid::new_v4().to_string();
    let span = tracing::info_span!("session", %session_id, profile = %context.profile.id);
    drive(socket, context, session_id).instrument(span).await;
}

async fn drive(mut socket: WebSocket, context: SessionContext, session_id: String) {
    let SessionContext { profile, config } = context;
    let spawned = Engine::spawn(&profile);
    let hello = ServerEvent::Hello {
        profile_id: profile.id.clone(),
    };
    if !send_event(&mut socket, &session_id, hello).await {
        return;
    }
    let mut engine = match spawned {
        Ok(engine) => engine,
        Err(error) => {
            tracing::error!(%error, "engine failed to start");
            let event = ServerEvent::Error {
                code: ErrorCode::EngineExited,
                message: "engine failed to start".to_owned(),
                search_id: None,
            };
            send_event(&mut socket, &session_id, event).await;
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    tracing::info!("engine started");

    let mut usi = UsiSession::new(
        profile,
        Timing {
            handshake_timeout: Duration::from_secs(config.handshake_timeout_secs),
            ready_timeout: Duration::from_secs(config.ready_timeout_secs),
            info_interval: Duration::from_millis(config.info_interval_ms),
        },
    );
    let lease = Duration::from_secs(config.lease_secs);
    let mut tick = interval(Duration::from_millis(
        config.info_interval_ms.clamp(10, 100),
    ));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut ping = interval(Duration::from_secs(config.ping_interval_secs.max(1)));
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_seen = Instant::now();
    let mut engine_alive = true;

    loop {
        let outputs = tokio::select! {
            frame = socket.recv() => {
                last_seen = Instant::now();
                let Some(outputs) = client_frame(&mut usi, frame) else {
                    tracing::info!("client disconnected");
                    break;
                };
                outputs
            }
            line = engine.stdout.next_segment(), if engine_alive => {
                if let Ok(Some(line)) = line {
                    let line = String::from_utf8_lossy(&line);
                    usi.on_engine(line.trim_end_matches('\r'), std::time::Instant::now())
                } else {
                    engine_alive = false;
                    usi.on_engine_exit()
                }
            }
            _ = tick.tick() => usi.on_tick(std::time::Instant::now()),
            _ = ping.tick() => {
                if last_seen.elapsed() > lease {
                    tracing::info!("lease expired");
                    usi.abort(ErrorCode::LeaseExpired, "no frame or pong from the client within the lease")
                } else {
                    if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                    Vec::new()
                }
            }
        };
        if !apply(outputs, &mut socket, &session_id, &mut engine, engine_alive).await {
            break;
        }
    }

    engine
        .shutdown(engine_alive, Duration::from_secs(config.quit_grace_secs))
        .await;
    let _ = socket.send(Message::Close(None)).await;
}

struct Engine {
    child: Child,
    stdin: ChildStdin,
    /// Lines as bytes: older engines print names and messages in `Shift_JIS`.
    stdout: Split<BufReader<ChildStdout>>,
}

impl Engine {
    fn spawn(profile: &EngineProfile) -> std::io::Result<Self> {
        let mut command = Command::new(&profile.path);
        command
            .args(&profile.args)
            .current_dir(&profile.working_dir)
            // The engine must not inherit server secrets such as the bearer token.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(limit_mb) = profile.memory_limit_mb {
            limit_address_space(&mut command, limit_mb.saturating_mul(1024 * 1024));
        }
        let mut child = command.spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(std::io::Error::other("engine stdio was not piped"));
        };
        tokio::spawn(
            async move {
                // Read to the end: closing this pipe early would kill the engine on its next write.
                let mut lines = BufReader::new(stderr).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    tracing::debug!(line = %String::from_utf8_lossy(&line), "engine stderr");
                }
            }
            .in_current_span(),
        );
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout).split(b'\n'),
        })
    }

    async fn send(&mut self, line: &str) -> std::io::Result<()> {
        tracing::debug!(%line, "to engine");
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.write_all(b"\n").await?;
        self.stdin.flush().await
    }

    /// Sends `quit` if the engine is still talking, then kills it after `grace`.
    async fn shutdown(mut self, alive: bool, grace: Duration) {
        if alive && let Err(error) = self.send("quit").await {
            tracing::debug!(%error, "sending quit failed");
        }
        drop(self.stdin);
        match timeout(grace, self.child.wait()).await {
            Ok(Ok(status)) => tracing::info!(%status, "engine exited"),
            Ok(Err(error)) => tracing::warn!(%error, "waiting for the engine failed"),
            Err(_) => {
                tracing::warn!("engine ignored quit; killing it");
                if let Err(error) = self.child.kill().await {
                    tracing::error!(%error, "killing the engine failed");
                }
            }
        }
    }
}

/// Caps the engine's address space (`RLIMIT_AS`) in the child before `exec`.
fn limit_address_space(command: &mut Command, bytes: u64) {
    let limit = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // SAFETY: the closure runs between fork and exec and only calls `setrlimit`, which is
    // async-signal-safe, on a value it owns.
    unsafe {
        command.pre_exec(move || {
            if libc::setrlimit(libc::RLIMIT_AS, &raw const limit) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
}

fn invalid_request(message: String) -> Output {
    Output::Emit(ServerEvent::Error {
        code: ErrorCode::InvalidRequest,
        message,
        search_id: None,
    })
}

async fn send_event(socket: &mut WebSocket, session_id: &str, event: ServerEvent) -> bool {
    let frame = ServerFrame {
        session_id: session_id.to_owned(),
        event,
    };
    let Ok(text) = serde_json::to_string(&frame) else {
        return false;
    };
    socket.send(Message::Text(text.into())).await.is_ok()
}

/// Turns one client frame into state-machine outputs; `None` when the client is gone.
fn client_frame(
    usi: &mut UsiSession,
    frame: Option<Result<Message, axum::Error>>,
) -> Option<Vec<Output>> {
    match frame? {
        Ok(Message::Text(text)) => {
            Some(match serde_json::from_str::<ClientMessage>(text.as_str()) {
                Ok(message) => usi.on_client(message, std::time::Instant::now()),
                Err(error) => vec![invalid_request(error.to_string())],
            })
        }
        Ok(Message::Binary(_)) => {
            Some(vec![invalid_request("text frames are required".to_owned())])
        }
        Ok(Message::Ping(_) | Message::Pong(_)) => Some(Vec::new()),
        Ok(Message::Close(_)) | Err(_) => None,
    }
}

/// Performs outputs in order; `false` when the session must end.
async fn apply(
    outputs: Vec<Output>,
    socket: &mut WebSocket,
    session_id: &str,
    engine: &mut Engine,
    engine_alive: bool,
) -> bool {
    let mut keep = true;
    for output in outputs {
        match output {
            Output::Send(line) => {
                if engine_alive && let Err(error) = engine.send(&line).await {
                    // The stdout EOF that follows ends the session.
                    tracing::warn!(%error, "writing to the engine failed");
                }
            }
            Output::Emit(event) => keep &= send_event(socket, session_id, event).await,
            Output::Close => keep = false,
        }
    }
    keep
}
