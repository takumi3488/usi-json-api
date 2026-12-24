//! Pure USI session state machine: client requests and engine lines in, USI lines and
//! server events out. The async driver in `session.rs` owns the process and the socket.
//!
//! Invariants (docs/spec/session.qnt, docs/api.md):
//! - at most one `go` is outstanding;
//! - nothing but `usi`/`isready`/`quit` is sent before `readyok`; `setoption` only while idle;
//! - output after `stop` up to the terminal `bestmove` belongs to the stopped search, never to
//!   the next one;
//! - every started search gets exactly one terminal frame;
//! - nothing is sent after `quit` or engine exit.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use crate::config::EngineProfile;
use crate::protocol::{
    ClientMessage, Clock, EngineInfo, EngineLine, EngineOption, ErrorCode, GameResult, InfoFields,
    Position, SearchMode, ServerEvent, go_line, position_line, validate_client_message,
};

/// Effect requested by the state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Write this line (without newline) to the engine's stdin.
    Send(String),
    /// Send this event to the client.
    Emit(ServerEvent),
    /// End the session: stop reading, quit or kill the engine, close the socket.
    Close,
}

/// Timeouts and pacing the state machine needs.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// `usi` -> `usiok`.
    pub handshake_timeout: Duration,
    /// `isready` -> `readyok`.
    pub ready_timeout: Duration,
    /// Minimum gap between forwarded `info` frames of one candidate.
    pub info_interval: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterReady {
    Prepare,
    SetOptions,
    NewGame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Fresh,
    WaitUsiOk { deadline: Instant },
    WaitReadyOk { deadline: Instant, then: AfterReady },
    Ready,
    Closed,
}

#[derive(Debug, Clone)]
struct GoRequest {
    search_id: String,
    position: Position,
    moves: Vec<String>,
    mode: SearchMode,
    clock: Option<Clock>,
}

#[derive(Debug)]
struct Search {
    id: String,
    mode: SearchMode,
    stopped: bool,
    /// Latest unsent `info` per candidate.
    pending: BTreeMap<u32, InfoFields>,
    /// When each candidate's last `info` frame went out.
    last_sent: BTreeMap<u32, Instant>,
}

/// One USI engine session.
#[derive(Debug)]
pub struct UsiSession {
    profile: EngineProfile,
    timing: Timing,
    phase: Phase,
    /// `usinewgame` sent and no `gameover` since.
    in_game: bool,
    engine: EngineInfo,
    options: Vec<EngineOption>,
    current: Option<Search>,
    queued: Option<GoRequest>,
    used_search_ids: HashSet<String>,
}

impl UsiSession {
    /// Creates a session for a profile; nothing is sent until `prepare`.
    #[must_use]
    pub fn new(profile: EngineProfile, timing: Timing) -> Self {
        Self {
            profile,
            timing,
            phase: Phase::Fresh,
            in_game: false,
            engine: EngineInfo {
                name: String::new(),
                author: String::new(),
            },
            options: Vec::new(),
            current: None,
            queued: None,
            used_search_ids: HashSet::new(),
        }
    }

    /// Whether the session has ended.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.phase == Phase::Closed
    }

    /// Handles one client request.
    pub fn on_client(&mut self, message: ClientMessage, now: Instant) -> Vec<Output> {
        if self.is_closed() {
            return Vec::new();
        }
        if let Err(error) = validate_client_message(&message) {
            return vec![error_out(
                ErrorCode::InvalidRequest,
                error.to_string(),
                None,
            )];
        }
        match message {
            ClientMessage::Prepare => self.prepare(now),
            ClientMessage::SetOptions { options } => self.set_options(&options, now),
            ClientMessage::NewGame => self.new_game(now),
            ClientMessage::Go {
                search_id,
                position,
                moves,
                mode,
                clock,
            } => self.go(GoRequest {
                search_id,
                position,
                moves,
                mode,
                clock,
            }),
            ClientMessage::Stop { search_id } => self.stop(&search_id),
            ClientMessage::PonderHit { search_id } => self.ponderhit(&search_id),
            ClientMessage::Gameover { result } => self.gameover(result),
            ClientMessage::Quit => self.close(),
        }
    }

    /// Handles one line from the engine's stdout.
    pub fn on_engine(&mut self, line: &str, now: Instant) -> Vec<Output> {
        if self.is_closed() {
            return Vec::new();
        }
        match crate::protocol::parse_engine_line(line) {
            EngineLine::IdName(name) if matches!(self.phase, Phase::WaitUsiOk { .. }) => {
                self.engine.name = name;
                Vec::new()
            }
            EngineLine::IdAuthor(author) if matches!(self.phase, Phase::WaitUsiOk { .. }) => {
                self.engine.author = author;
                Vec::new()
            }
            EngineLine::Option(option) if matches!(self.phase, Phase::WaitUsiOk { .. }) => {
                if option.kind != "filename" && self.profile.client_options.contains(&option.name) {
                    self.options.push(option);
                }
                Vec::new()
            }
            EngineLine::UsiOk if matches!(self.phase, Phase::WaitUsiOk { .. }) => {
                let mut out: Vec<Output> = self
                    .profile
                    .fixed_options
                    .iter()
                    .map(|(name, value)| {
                        Output::Send(format!("setoption name {name} value {value}"))
                    })
                    .collect();
                out.extend(self.isready(AfterReady::Prepare, now));
                out
            }
            EngineLine::ReadyOk => self.readyok(),
            EngineLine::Bestmove { movement, ponder } => self.bestmove(movement, ponder),
            EngineLine::Info(info) => self.info(info, now),
            EngineLine::Other(other) if other.starts_with("bestmove") => {
                tracing::warn!(line = %other, "malformed bestmove");
                let search_id = self.current.as_ref().map(|search| search.id.clone());
                let mut out = vec![error_out(
                    ErrorCode::Protocol,
                    "engine sent a malformed bestmove".to_owned(),
                    search_id,
                )];
                if let Some(queued) = self.queued.take() {
                    out.push(error_out(
                        ErrorCode::Superseded,
                        "the session ended before the search started".to_owned(),
                        Some(queued.search_id),
                    ));
                }
                out.extend(self.close());
                out
            }
            other => {
                tracing::debug!(?other, "engine line ignored");
                Vec::new()
            }
        }
    }

    /// Flushes due `info` frames and enforces handshake deadlines.
    pub fn on_tick(&mut self, now: Instant) -> Vec<Output> {
        let deadline = match self.phase {
            Phase::WaitUsiOk { deadline } | Phase::WaitReadyOk { deadline, .. } => Some(deadline),
            Phase::Fresh | Phase::Ready | Phase::Closed => None,
        };
        if deadline.is_some_and(|deadline| now >= deadline) {
            let mut out = vec![error_out(
                ErrorCode::Timeout,
                "engine did not answer the handshake in time".to_owned(),
                None,
            )];
            out.extend(self.close());
            return out;
        }
        let interval = self.timing.info_interval;
        let Some(search) = self.current.as_mut() else {
            return Vec::new();
        };
        let due: Vec<u32> = search
            .pending
            .keys()
            .copied()
            .filter(|key| {
                search
                    .last_sent
                    .get(key)
                    .is_none_or(|sent| now.duration_since(*sent) >= interval)
            })
            .collect();
        let mut out = Vec::with_capacity(due.len());
        for key in due {
            if let Some(info) = search.pending.remove(&key) {
                search.last_sent.insert(key, now);
                out.push(Output::Emit(ServerEvent::Info {
                    search_id: search.id.clone(),
                    info,
                }));
            }
        }
        out
    }

    /// Handles engine EOF or exit: ends every search and the session.
    pub fn on_engine_exit(&mut self) -> Vec<Output> {
        if self.is_closed() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(search) = self.current.take() {
            out.push(error_out(
                ErrorCode::EngineExited,
                "engine exited during the search".to_owned(),
                Some(search.id),
            ));
        }
        if let Some(queued) = self.queued.take() {
            out.push(error_out(
                ErrorCode::Superseded,
                "engine exited before the search started".to_owned(),
                Some(queued.search_id),
            ));
        }
        out.push(error_out(
            ErrorCode::EngineExited,
            "engine exited".to_owned(),
            None,
        ));
        out.extend(self.close());
        out
    }

    /// Ends the session with an error the driver detected (for example, an expired lease).
    pub fn abort(&mut self, code: ErrorCode, message: &str) -> Vec<Output> {
        if self.is_closed() {
            return Vec::new();
        }
        let mut out = vec![error_out(code, message.to_owned(), None)];
        out.extend(self.close());
        out
    }

    fn prepare(&mut self, now: Instant) -> Vec<Output> {
        if self.phase != Phase::Fresh {
            return vec![error_out(
                ErrorCode::InvalidRequest,
                "prepare was already sent".to_owned(),
                None,
            )];
        }
        self.phase = Phase::WaitUsiOk {
            deadline: now + self.timing.handshake_timeout,
        };
        vec![Output::Send("usi".to_owned())]
    }

    fn set_options(&mut self, options: &BTreeMap<String, String>, now: Instant) -> Vec<Output> {
        if let Some(error) = self.require_idle() {
            return vec![error];
        }
        let mut lines = Vec::with_capacity(options.len());
        for (name, value) in options {
            let Some(option) = self.options.iter().find(|option| &option.name == name) else {
                return vec![error_out(
                    ErrorCode::OptionNotAllowed,
                    format!("option {name} is not client-settable"),
                    None,
                )];
            };
            match option_line(option, value) {
                Some(line) => lines.push(Output::Send(line)),
                None => {
                    return vec![error_out(
                        ErrorCode::InvalidRequest,
                        format!("invalid value for option {name}"),
                        None,
                    )];
                }
            }
        }
        lines.extend(self.isready(AfterReady::SetOptions, now));
        lines
    }

    fn new_game(&mut self, now: Instant) -> Vec<Output> {
        if let Some(error) = self.require_idle() {
            return vec![error];
        }
        self.isready(AfterReady::NewGame, now)
    }

    fn gameover(&mut self, result: GameResult) -> Vec<Output> {
        if let Some(error) = self.require_idle() {
            return vec![error];
        }
        if !self.in_game {
            return vec![error_out(
                ErrorCode::NotReady,
                "no game in progress".to_owned(),
                None,
            )];
        }
        self.in_game = false;
        let result = match result {
            GameResult::Win => "win",
            GameResult::Lose => "lose",
            GameResult::Draw => "draw",
        };
        vec![Output::Send(format!("gameover {result}"))]
    }

    fn go(&mut self, request: GoRequest) -> Vec<Output> {
        if self.phase != Phase::Ready || !self.in_game {
            return vec![error_out(
                ErrorCode::NotReady,
                "send newGame and wait for gameStarted first".to_owned(),
                Some(request.search_id),
            )];
        }
        if request.mode == SearchMode::Ponder && request.moves.is_empty() {
            return vec![error_out(
                ErrorCode::InvalidRequest,
                "a ponder search needs the predicted move as its last move".to_owned(),
                Some(request.search_id),
            )];
        }
        if !self.used_search_ids.insert(request.search_id.clone()) {
            return vec![error_out(
                ErrorCode::InvalidRequest,
                "searchID was already used in this session".to_owned(),
                Some(request.search_id),
            )];
        }
        let Some(current) = self.current.as_mut() else {
            return start(&mut self.current, request);
        };
        let mut out = Vec::new();
        if let Some(replaced) = self.queued.replace(request) {
            out.push(error_out(
                ErrorCode::Superseded,
                "replaced by a newer search".to_owned(),
                Some(replaced.search_id),
            ));
        }
        if !current.stopped {
            current.stopped = true;
            out.push(Output::Send("stop".to_owned()));
        }
        out
    }

    fn stop(&mut self, search_id: &str) -> Vec<Output> {
        if self
            .queued
            .as_ref()
            .is_some_and(|queued| queued.search_id == search_id)
        {
            self.queued = None;
            return vec![error_out(
                ErrorCode::Superseded,
                "stopped before it started".to_owned(),
                Some(search_id.to_owned()),
            )];
        }
        match self.current.as_mut() {
            Some(search) if search.id == search_id => {
                if search.stopped {
                    Vec::new()
                } else {
                    search.stopped = true;
                    vec![Output::Send("stop".to_owned())]
                }
            }
            _ => vec![unknown_search(search_id)],
        }
    }

    fn ponderhit(&mut self, search_id: &str) -> Vec<Output> {
        match self.current.as_mut() {
            Some(search)
                if search.id == search_id
                    && search.mode == SearchMode::Ponder
                    && !search.stopped =>
            {
                search.mode = SearchMode::Normal;
                vec![Output::Send("ponderhit".to_owned())]
            }
            _ => vec![unknown_search(search_id)],
        }
    }

    fn readyok(&mut self) -> Vec<Output> {
        let Phase::WaitReadyOk { then, .. } = self.phase else {
            tracing::warn!("unexpected readyok ignored");
            return Vec::new();
        };
        self.phase = Phase::Ready;
        match then {
            AfterReady::Prepare | AfterReady::SetOptions => {
                vec![Output::Emit(ServerEvent::Ready {
                    engine: self.engine.clone(),
                    options: self.options.clone(),
                })]
            }
            AfterReady::NewGame => {
                self.in_game = true;
                vec![
                    Output::Send("usinewgame".to_owned()),
                    Output::Emit(ServerEvent::GameStarted),
                ]
            }
        }
    }

    fn bestmove(&mut self, movement: String, ponder: Option<String>) -> Vec<Output> {
        let Some(search) = self.current.as_ref() else {
            tracing::warn!(%movement, "bestmove without a search ignored");
            return Vec::new();
        };
        if !search.stopped && search.mode != SearchMode::Normal {
            tracing::warn!(%movement, "bestmove before stop/ponderhit ignored");
            return Vec::new();
        }
        let Some(mut search) = self.current.take() else {
            return Vec::new();
        };
        let mut out: Vec<Output> = std::mem::take(&mut search.pending)
            .into_values()
            .map(|info| {
                Output::Emit(ServerEvent::Info {
                    search_id: search.id.clone(),
                    info,
                })
            })
            .collect();
        out.push(Output::Emit(ServerEvent::Bestmove {
            search_id: search.id,
            movement,
            ponder,
            stopped: search.stopped,
        }));
        if let Some(next) = self.queued.take() {
            out.extend(start(&mut self.current, next));
        }
        out
    }

    fn info(&mut self, info: InfoFields, now: Instant) -> Vec<Output> {
        let Some(search) = self.current.as_mut() else {
            return Vec::new();
        };
        if info.string.is_some() && info.pv.is_none() && info.score.is_none() {
            return vec![Output::Emit(ServerEvent::Info {
                search_id: search.id.clone(),
                info,
            })];
        }
        let key = info.multipv.unwrap_or(1);
        let due = search
            .last_sent
            .get(&key)
            .is_none_or(|sent| now.duration_since(*sent) >= self.timing.info_interval);
        if due {
            search.pending.remove(&key);
            search.last_sent.insert(key, now);
            vec![Output::Emit(ServerEvent::Info {
                search_id: search.id.clone(),
                info,
            })]
        } else {
            search.pending.insert(key, info);
            Vec::new()
        }
    }

    fn isready(&mut self, then: AfterReady, now: Instant) -> Vec<Output> {
        self.phase = Phase::WaitReadyOk {
            deadline: now + self.timing.ready_timeout,
            then,
        };
        vec![Output::Send("isready".to_owned())]
    }

    fn require_idle(&self) -> Option<Output> {
        if self.phase != Phase::Ready {
            return Some(error_out(
                ErrorCode::NotReady,
                "engine is not ready".to_owned(),
                None,
            ));
        }
        if self.current.is_some() || self.queued.is_some() {
            return Some(error_out(
                ErrorCode::NotReady,
                "a search is outstanding".to_owned(),
                None,
            ));
        }
        None
    }

    fn close(&mut self) -> Vec<Output> {
        self.phase = Phase::Closed;
        self.current = None;
        self.queued = None;
        vec![Output::Close]
    }
}

fn start(slot: &mut Option<Search>, request: GoRequest) -> Vec<Output> {
    // Validated in on_client; a failure here would be a bug, reported rather than sent.
    let lines = position_line(&request.position, &request.moves)
        .and_then(|position| Ok((position, go_line(request.mode, request.clock.as_ref())?)));
    let (position, go) = match lines {
        Ok(lines) => lines,
        Err(error) => {
            return vec![error_out(
                ErrorCode::InvalidRequest,
                error.to_string(),
                Some(request.search_id),
            )];
        }
    };
    *slot = Some(Search {
        id: request.search_id.clone(),
        mode: request.mode,
        stopped: false,
        pending: BTreeMap::new(),
        last_sent: BTreeMap::new(),
    });
    vec![
        Output::Send(position),
        Output::Send(go),
        Output::Emit(ServerEvent::SearchStarted {
            search_id: request.search_id,
        }),
    ]
}

/// Builds a `setoption` line if `value` fits the option's declared type.
fn option_line(option: &EngineOption, value: &str) -> Option<String> {
    let name = &option.name;
    let valid = match option.kind.as_str() {
        "check" => value == "true" || value == "false",
        "spin" => value.parse::<i64>().is_ok_and(|number| {
            option.min.is_none_or(|min| number >= min) && option.max.is_none_or(|max| number <= max)
        }),
        "combo" => option
            .choices
            .as_ref()
            .is_some_and(|choices| choices.iter().any(|choice| choice == value)),
        "string" => !value.is_empty(),
        "button" => return Some(format!("setoption name {name}")),
        _ => false,
    };
    valid.then(|| format!("setoption name {name} value {value}"))
}

fn error_out(code: ErrorCode, message: String, search_id: Option<String>) -> Output {
    Output::Emit(ServerEvent::Error {
        code,
        message,
        search_id,
    })
}

fn unknown_search(search_id: &str) -> Output {
    error_out(
        ErrorCode::UnknownSearch,
        "searchID is not the current search".to_owned(),
        Some(search_id.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use super::{Output, Timing, UsiSession};
    use crate::config::EngineProfile;
    use crate::protocol::{
        ClientMessage, Clock, ErrorCode, GameResult, Position, SearchMode, ServerEvent,
    };

    const INTERVAL: Duration = Duration::from_millis(100);
    const NO_SENDS: [&str; 0] = [];
    const NO_OUTPUT: [Output; 0] = [];

    fn session() -> UsiSession {
        UsiSession::new(
            EngineProfile {
                id: "fake".to_owned(),
                name: "Fake".to_owned(),
                path: "/fake".to_owned(),
                args: Vec::new(),
                working_dir: "/".to_owned(),
                memory_limit_mb: None,
                fixed_options: BTreeMap::from([("Threads".to_owned(), "2".to_owned())]),
                client_options: vec![
                    "MultiPV".to_owned(),
                    "USI_Ponder".to_owned(),
                    "EvalDir".to_owned(),
                ],
            },
            Timing {
                handshake_timeout: Duration::from_secs(10),
                ready_timeout: Duration::from_secs(10),
                info_interval: INTERVAL,
            },
        )
    }

    fn sends(out: &[Output]) -> Vec<&str> {
        out.iter()
            .filter_map(|output| match output {
                Output::Send(line) => Some(line.as_str()),
                _ => None,
            })
            .collect()
    }

    fn events(out: &[Output]) -> Vec<&ServerEvent> {
        out.iter()
            .filter_map(|output| match output {
                Output::Emit(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    fn error_codes(out: &[Output]) -> Vec<(ErrorCode, Option<&str>)> {
        events(out)
            .into_iter()
            .filter_map(|event| match event {
                ServerEvent::Error {
                    code, search_id, ..
                } => Some((*code, search_id.as_deref())),
                _ => None,
            })
            .collect()
    }

    fn go(id: &str, mode: SearchMode, moves: &[&str]) -> ClientMessage {
        ClientMessage::Go {
            search_id: id.to_owned(),
            position: Position::startpos(),
            moves: moves
                .iter()
                .map(|movement| (*movement).to_owned())
                .collect(),
            mode,
            clock: (mode != SearchMode::Analysis).then_some(Clock {
                btime: 1000,
                wtime: 1000,
                byoyomi: Some(1000),
                binc: None,
                winc: None,
            }),
        }
    }

    fn engine(usi: &mut UsiSession, lines: &[&str], now: Instant) -> Vec<Output> {
        lines
            .iter()
            .flat_map(|line| usi.on_engine(line, now))
            .collect()
    }

    /// Runs prepare + newGame and returns the session in a game.
    fn in_game(now: Instant) -> UsiSession {
        let mut usi = session();
        usi.on_client(ClientMessage::Prepare, now);
        engine(&mut usi, &["usiok", "readyok"], now);
        usi.on_client(ClientMessage::NewGame, now);
        let out = usi.on_engine("readyok", now);
        assert_eq!(sends(&out), ["usinewgame"]);
        usi
    }

    #[test]
    fn nothing_but_handshake_lines_before_readyok() {
        let now = Instant::now();
        let mut usi = session();
        let out = usi.on_client(go("s1", SearchMode::Analysis, &[]), now);
        assert_eq!(sends(&out), NO_SENDS);
        assert_eq!(error_codes(&out), [(ErrorCode::NotReady, Some("s1"))]);

        assert_eq!(sends(&usi.on_client(ClientMessage::Prepare, now)), ["usi"]);
        let out = engine(
            &mut usi,
            &[
                "id name Fake",
                "id author Tester",
                "option name MultiPV type spin default 1 min 1 max 10",
                "option name USI_Ponder type check default false",
                "option name Threads type spin default 1 min 1 max 64",
                "option name EvalDir type filename default eval",
                "usiok",
            ],
            now,
        );
        assert_eq!(sends(&out), ["setoption name Threads value 2", "isready"]);

        for message in [
            ClientMessage::NewGame,
            go("s2", SearchMode::Analysis, &[]),
            ClientMessage::SetOptions {
                options: BTreeMap::from([("MultiPV".to_owned(), "2".to_owned())]),
            },
        ] {
            let out = usi.on_client(message, now);
            assert_eq!(sends(&out), NO_SENDS, "sent before readyok: {out:?}");
        }

        let out = usi.on_engine("readyok", now);
        let [ServerEvent::Ready { engine, options }] = events(&out)[..] else {
            panic!("expected ready, got {out:?}");
        };
        assert_eq!(engine.name, "Fake");
        let names: Vec<&str> = options.iter().map(|option| option.name.as_str()).collect();
        assert_eq!(
            names,
            ["MultiPV", "USI_Ponder"],
            "filename options are never exposed"
        );
    }

    #[test]
    fn options_are_type_checked_allowlisted_and_never_set_while_searching() {
        let now = Instant::now();
        let mut usi = session();
        usi.on_client(ClientMessage::Prepare, now);
        engine(
            &mut usi,
            &[
                "option name MultiPV type spin default 1 min 1 max 10",
                "option name USI_Ponder type check default false",
                "usiok",
                "readyok",
            ],
            now,
        );
        let set = |name: &str, value: &str| ClientMessage::SetOptions {
            options: BTreeMap::from([(name.to_owned(), value.to_owned())]),
        };
        let out = usi.on_client(set("Threads", "8"), now);
        assert_eq!(error_codes(&out), [(ErrorCode::OptionNotAllowed, None)]);
        let out = usi.on_client(set("MultiPV", "11"), now);
        assert_eq!(error_codes(&out), [(ErrorCode::InvalidRequest, None)]);
        let out = usi.on_client(set("USI_Ponder", "yes"), now);
        assert_eq!(error_codes(&out), [(ErrorCode::InvalidRequest, None)]);
        let out = usi.on_client(set("MultiPV", "3"), now);
        assert_eq!(sends(&out), ["setoption name MultiPV value 3", "isready"]);
        usi.on_engine("readyok", now);

        usi.on_client(ClientMessage::NewGame, now);
        usi.on_engine("readyok", now);
        usi.on_client(go("s1", SearchMode::Analysis, &[]), now);
        let out = usi.on_client(set("MultiPV", "2"), now);
        assert_eq!(sends(&out), NO_SENDS);
        assert_eq!(error_codes(&out), [(ErrorCode::NotReady, None)]);
    }

    #[test]
    fn one_go_outstanding_and_stale_output_stays_with_the_old_search() {
        let now = Instant::now();
        let mut usi = in_game(now);
        let out = usi.on_client(go("s1", SearchMode::Analysis, &[]), now);
        assert_eq!(sends(&out), ["position startpos", "go infinite"]);

        // A new go while s1 runs: stop s1, queue s2, send no second go.
        let out = usi.on_client(go("s2", SearchMode::Analysis, &["7g7f"]), now);
        assert_eq!(sends(&out), ["stop"]);
        // A newer go replaces the queued one; stop is not repeated.
        let out = usi.on_client(go("s3", SearchMode::Analysis, &["2g2f"]), now);
        assert_eq!(sends(&out), NO_SENDS);
        assert_eq!(error_codes(&out), [(ErrorCode::Superseded, Some("s2"))]);

        // Late info and the bestmove before the boundary belong to s1.
        let out = engine(
            &mut usi,
            &["info depth 9 score cp 5 pv 7g7f", "bestmove 7g7f"],
            now,
        );
        let tagged: Vec<(&str, &str)> = events(&out)
            .into_iter()
            .map(|event| match event {
                ServerEvent::Info { search_id, .. } => ("info", search_id.as_str()),
                ServerEvent::Bestmove { search_id, .. } => ("bestmove", search_id.as_str()),
                ServerEvent::SearchStarted { search_id } => ("searchStarted", search_id.as_str()),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            tagged,
            [("info", "s1"), ("bestmove", "s1"), ("searchStarted", "s3")]
        );
        assert_eq!(sends(&out), ["position startpos moves 2g2f", "go infinite"]);
        let bestmove_stopped = events(&out)
            .into_iter()
            .any(|event| matches!(event, ServerEvent::Bestmove { stopped: true, .. }));
        assert!(bestmove_stopped);
    }

    #[test]
    fn ponderhit_turns_the_ponder_search_into_the_real_one() {
        let now = Instant::now();
        let mut usi = in_game(now);
        let out = usi.on_client(go("p1", SearchMode::Ponder, &["7g7f", "3c3d"]), now);
        assert_eq!(
            sends(&out),
            [
                "position startpos moves 7g7f 3c3d",
                "go ponder btime 1000 wtime 1000 byoyomi 1000"
            ]
        );
        // A bestmove before ponderhit/stop is not the answer: ignored, search stays open.
        assert_eq!(usi.on_engine("bestmove 2g2f", now), NO_OUTPUT);
        let out = usi.on_client(go("x", SearchMode::Normal, &[]), now);
        assert_eq!(sends(&out), ["stop"], "p1 must still be outstanding");
        let out = usi.on_client(
            ClientMessage::Stop {
                search_id: "x".to_owned(),
            },
            now,
        );
        assert_eq!(error_codes(&out), [(ErrorCode::Superseded, Some("x"))]);

        let mut usi = in_game(now);
        usi.on_client(go("p1", SearchMode::Ponder, &["7g7f", "3c3d"]), now);
        let out = usi.on_client(
            ClientMessage::PonderHit {
                search_id: "p1".to_owned(),
            },
            now,
        );
        assert_eq!(sends(&out), ["ponderhit"]);
        let out = usi.on_engine("bestmove 2g2f ponder 8c8d", now);
        assert_eq!(
            events(&out),
            [&ServerEvent::Bestmove {
                search_id: "p1".to_owned(),
                movement: "2g2f".to_owned(),
                ponder: Some("8c8d".to_owned()),
                stopped: false,
            }]
        );
    }

    #[test]
    fn ponder_miss_stops_and_reports_the_old_bestmove_as_stopped() {
        let now = Instant::now();
        let mut usi = in_game(now);
        usi.on_client(go("p1", SearchMode::Ponder, &["7g7f", "3c3d"]), now);
        let out = usi.on_client(go("n1", SearchMode::Normal, &["7g7f", "8c8d"]), now);
        assert_eq!(sends(&out), ["stop"]);
        let out = usi.on_engine("bestmove 2g2f", now);
        let ids: Vec<_> = events(&out)
            .into_iter()
            .map(|event| match event {
                ServerEvent::Bestmove {
                    search_id, stopped, ..
                } => format!("bestmove {search_id} {stopped}"),
                ServerEvent::SearchStarted { search_id } => format!("started {search_id}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(ids, ["bestmove p1 true", "started n1"]);
        assert_eq!(
            sends(&out),
            [
                "position startpos moves 7g7f 8c8d",
                "go btime 1000 wtime 1000 byoyomi 1000"
            ]
        );
    }

    #[test]
    fn bestmove_without_search_is_ignored_and_ids_are_checked() {
        let now = Instant::now();
        let mut usi = in_game(now);
        assert_eq!(usi.on_engine("bestmove 7g7f", now), NO_OUTPUT);
        let out = usi.on_client(
            ClientMessage::Stop {
                search_id: "nope".to_owned(),
            },
            now,
        );
        assert_eq!(
            error_codes(&out),
            [(ErrorCode::UnknownSearch, Some("nope"))]
        );
        let out = usi.on_client(go("p", SearchMode::Ponder, &[]), now);
        assert_eq!(error_codes(&out), [(ErrorCode::InvalidRequest, Some("p"))]);

        usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        usi.on_engine("bestmove 7g7f", now);
        let out = usi.on_client(go("s1", SearchMode::Normal, &["7g7f"]), now);
        assert_eq!(sends(&out), NO_SENDS);
        assert_eq!(error_codes(&out), [(ErrorCode::InvalidRequest, Some("s1"))]);
        let out = usi.on_client(
            ClientMessage::PonderHit {
                search_id: "s1".to_owned(),
            },
            now,
        );
        assert_eq!(error_codes(&out), [(ErrorCode::UnknownSearch, Some("s1"))]);
    }

    #[test]
    fn info_is_thinned_per_candidate_and_flushed_before_bestmove() {
        let now = Instant::now();
        let mut usi = in_game(now);
        usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        let out = engine(
            &mut usi,
            &[
                "info depth 1 multipv 1 score cp 1 pv 7g7f",
                "info depth 1 multipv 2 score cp 0 pv 2g2f",
                "info depth 2 multipv 1 score cp 2 pv 7g7f",
                "info depth 3 multipv 1 score cp 3 pv 7g7f",
            ],
            now,
        );
        assert_eq!(
            events(&out).len(),
            2,
            "one frame per candidate in the window"
        );
        assert_eq!(usi.on_tick(now + INTERVAL / 2), NO_OUTPUT);
        let later = now + INTERVAL;
        let out = usi.on_tick(later);
        let [ServerEvent::Info { info, .. }] = events(&out)[..] else {
            panic!("expected the latest pending info, got {out:?}");
        };
        assert_eq!(info.depth, Some(3));

        usi.on_engine("info depth 4 multipv 1 score cp 4 pv 7g7f", later);
        let out = usi.on_engine("bestmove 7g7f", later);
        let kinds: Vec<_> = events(&out)
            .into_iter()
            .map(|event| match event {
                ServerEvent::Info { info, .. } => format!("info {:?}", info.depth),
                ServerEvent::Bestmove { .. } => "bestmove".to_owned(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["info Some(4)", "bestmove"]);
    }

    #[test]
    fn engine_exit_ends_the_search_and_nothing_is_sent_afterwards() {
        let now = Instant::now();
        let mut usi = in_game(now);
        usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        let out = usi.on_engine_exit();
        assert_eq!(
            error_codes(&out),
            [
                (ErrorCode::EngineExited, Some("s1")),
                (ErrorCode::EngineExited, None)
            ]
        );
        assert_eq!(out.last(), Some(&Output::Close));
        assert_eq!(usi.on_client(ClientMessage::NewGame, now), NO_OUTPUT);
        assert_eq!(usi.on_engine("readyok", now), NO_OUTPUT);
    }

    #[test]
    fn malformed_bestmove_is_a_protocol_error() {
        let now = Instant::now();
        let mut usi = in_game(now);
        usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        let out = usi.on_engine("bestmove ???", now);
        assert_eq!(error_codes(&out), [(ErrorCode::Protocol, Some("s1"))]);
        assert_eq!(out.last(), Some(&Output::Close));
    }

    #[test]
    fn malformed_bestmove_also_ends_the_queued_search() {
        let now = Instant::now();
        let mut usi = in_game(now);
        usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        usi.on_client(go("s2", SearchMode::Normal, &[]), now);
        let out = usi.on_engine("bestmove ???", now);
        assert_eq!(
            error_codes(&out),
            [
                (ErrorCode::Protocol, Some("s1")),
                (ErrorCode::Superseded, Some("s2")),
            ]
        );
        assert_eq!(out.last(), Some(&Output::Close));
    }

    #[test]
    fn handshake_deadline_closes_the_session() {
        let now = Instant::now();
        let mut usi = session();
        usi.on_client(ClientMessage::Prepare, now);
        assert_eq!(usi.on_tick(now + Duration::from_secs(9)), NO_OUTPUT);
        let out = usi.on_tick(now + Duration::from_secs(10));
        assert_eq!(error_codes(&out), [(ErrorCode::Timeout, None)]);
        assert_eq!(out.last(), Some(&Output::Close));
    }

    #[test]
    fn gameover_ends_the_game_and_requires_a_new_game_before_go() {
        let now = Instant::now();
        let mut usi = in_game(now);
        let out = usi.on_client(
            ClientMessage::Gameover {
                result: GameResult::Win,
            },
            now,
        );
        assert_eq!(sends(&out), ["gameover win"]);
        let out = usi.on_client(go("s1", SearchMode::Normal, &[]), now);
        assert_eq!(error_codes(&out), [(ErrorCode::NotReady, Some("s1"))]);
        let out = usi.on_client(
            ClientMessage::Gameover {
                result: GameResult::Win,
            },
            now,
        );
        assert_eq!(sends(&out), NO_SENDS);
    }
}
