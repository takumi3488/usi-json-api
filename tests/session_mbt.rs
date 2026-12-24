//! Model-based tests: replays traces of `docs/spec/session.qnt` against
//! [`usi_json_api::usi::UsiSession`].
//!
//! Every step of a trace makes the call that `src/session.rs` makes for a client frame, an engine
//! line or a tick, and the returned outputs are compared with the specification. Run with
//! `npm --prefix docs/spec run mbt`, which puts the pinned Quint on `PATH`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use quint_connect::{Driver, Result, State, Step, quint_run, switch};
use serde::{Deserialize, Deserializer};
use usi_json_api::config::EngineProfile;
use usi_json_api::protocol::{
    ClientMessage, Clock, EngineInfo, ErrorCode, GameResult, InfoFields, Position, Score,
    SearchMode, ServerEvent,
};
use usi_json_api::usi::{Output, Timing, UsiSession};

/// One unit of the specification's clock.
const TICK: Duration = Duration::from_secs(1);
/// The search with the nth ID starts from its own position, so that `position` lines show which
/// request was started.
const IDS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
const FILES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
/// Engine moves; the nth line of the engine carries the nth move.
const RANKS: [&str; 9] = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];

/// An [`Output`] in the vocabulary of the specification.
#[derive(Debug, Deserialize, PartialEq)]
struct Out {
    kind: String,
    id: String,
    n: u32,
    stopped: bool,
}

#[derive(Debug, Deserialize, PartialEq)]
struct SpecState {
    out: Vec<Out>,
    #[serde(rename = "phase", deserialize_with = "is_closed")]
    closed: bool,
}

fn is_closed<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<bool, D::Error> {
    #[derive(Deserialize)]
    struct Phase {
        tag: String,
    }
    Ok(Phase::deserialize(deserializer)?.tag == "Closed")
}

struct SessionDriver {
    usi: UsiSession,
    now: Instant,
    /// Number of the last line the engine printed.
    lines: u32,
    out: Vec<Output>,
}

impl Default for SessionDriver {
    fn default() -> Self {
        Self {
            usi: new_session(),
            now: Instant::now(),
            lines: 0,
            out: Vec::new(),
        }
    }
}

fn new_session() -> UsiSession {
    UsiSession::new(
        EngineProfile {
            id: "fake".to_owned(),
            name: "Fake".to_owned(),
            path: "/fake".to_owned(),
            args: Vec::new(),
            working_dir: "/".to_owned(),
            memory_limit_mb: None,
            fixed_options: BTreeMap::from([("Threads".to_owned(), "2".to_owned())]),
            client_options: vec!["MultiPV".to_owned()],
        },
        Timing {
            handshake_timeout: TICK * 3,
            ready_timeout: TICK * 4,
            info_interval: TICK * 2,
        },
    )
}

fn clock() -> Clock {
    Clock {
        btime: 1000,
        wtime: 2000,
        byoyomi: Some(3000),
        binc: None,
        winc: None,
    }
}

fn opening_move(id: &str) -> Result<String> {
    let file = IDS.iter().position(|known| *known == id);
    let file = file.and_then(|index| FILES.get(index));
    let file = file.ok_or_else(|| anyhow::anyhow!("unknown searchID {id}"))?;
    Ok(format!("{file}g{file}f"))
}

fn engine_move(n: u32) -> Result<String> {
    let (file, rank) = (n / 9 % 9 + 1, n as usize % 9);
    let rank = RANKS
        .get(rank)
        .ok_or_else(|| anyhow::anyhow!("no rank {rank}"))?;
    Ok(format!("{file}{rank}5e"))
}

fn go(id: &str, mode: &str, moves: Vec<String>) -> Result<ClientMessage> {
    let mode = match mode {
        "normal" => SearchMode::Normal,
        "ponder" => SearchMode::Ponder,
        "analysis" => SearchMode::Analysis,
        _ => anyhow::bail!("unknown mode {mode}"),
    };
    Ok(ClientMessage::Go {
        search_id: id.to_owned(),
        position: Position::startpos(),
        moves,
        mode,
        clock: (mode != SearchMode::Analysis).then(clock),
    })
}

fn options(choice: &str) -> Result<ClientMessage> {
    let (name, value) = match choice {
        "allowed" => ("MultiPV", "2"),
        "range" => ("MultiPV", "11"),
        "unlisted" => ("Threads", "8"),
        _ => anyhow::bail!("unknown choice {choice}"),
    };
    Ok(ClientMessage::SetOptions {
        options: BTreeMap::from([(name.to_owned(), value.to_owned())]),
    })
}

impl SessionDriver {
    fn client(&mut self, message: ClientMessage) {
        self.out = self.usi.on_client(message, self.now);
    }

    fn engine(&mut self, line: &str) {
        self.out = self.usi.on_engine(line, self.now);
    }

    /// The `id` and `option` lines that precede `usiok`, none of which causes an output.
    fn identify(&mut self) -> Result {
        for line in [
            "id name FakeEngine",
            "id author Tester",
            "option name MultiPV type spin default 1 min 1 max 10",
            "option name Threads type spin default 1 min 1 max 64",
        ] {
            self.engine(line);
            anyhow::ensure!(self.out.is_empty(), "{line} caused {:?}", self.out);
        }
        Ok(())
    }

    fn info(&mut self, candidate: u32) -> Result {
        self.lines += if (self.lines + 1) % 2 == candidate % 2 {
            1
        } else {
            2
        };
        let (n, movement) = (self.lines, engine_move(self.lines)?);
        // An engine that shows one candidate may leave out `multipv`.
        let multipv = if candidate == 1 { "" } else { " multipv 2" };
        self.engine(&format!(
            "info depth {n}{multipv} score cp {n} pv {movement}"
        ));
        Ok(())
    }

    fn bestmove(&mut self) -> Result {
        self.lines += 1;
        let movement = engine_move(self.lines)?;
        self.engine(&format!("bestmove {movement} ponder 3c3d"));
        Ok(())
    }
}

impl Driver for SessionDriver {
    type State = SpecState;

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            init => *self = Self::default(),
            reconnect => *self = Self::default(),
            prepare => self.client(ClientMessage::Prepare),
            setOptions(choice: String) => self.client(options(&choice)?),
            newGame => self.client(ClientMessage::NewGame),
            go(id: String, mode: String) => {
                let moves = vec![opening_move(&id)?];
                self.client(go(&id, &mode, moves)?);
            },
            goPonderWithoutMove(id: String) => self.client(go(&id, "ponder", Vec::new())?),
            stop(target: String) => self.client(ClientMessage::Stop { search_id: target }),
            ponderhit(target: String) => {
                self.client(ClientMessage::PonderHit { search_id: target });
            },
            gameover => self.client(ClientMessage::Gameover { result: GameResult::Win }),
            malformedRequest => {
                self.client(ClientMessage::Stop { search_id: "a\nquit".to_owned() });
            },
            quit => self.client(ClientMessage::Quit),
            leaseExpires => self.out = self.usi.abort(ErrorCode::LeaseExpired, "lease expired"),
            usiok => {
                self.identify()?;
                self.engine("usiok");
            },
            readyok => self.engine("readyok"),
            bestmove => self.bestmove()?,
            malformedBestmove => self.engine("bestmove ???"),
            engineExit => self.out = self.usi.on_engine_exit(),
            info(candidate: u32) => self.info(candidate)?,
            infoString => self.engine("info string diagnostic"),
            wait => {
                self.now += TICK;
                self.out = Vec::new();
            },
            tick => self.out = self.usi.on_tick(self.now),
        })
    }
}

fn frame(kind: &str, id: &str) -> Out {
    Out {
        kind: kind.to_owned(),
        id: id.to_owned(),
        n: 0,
        stopped: false,
    }
}

fn sent(line: &str) -> Result<Out> {
    let kind = match line {
        "usi" | "isready" | "usinewgame" | "stop" | "ponderhit" => line,
        "setoption name Threads value 2" => "setoption Threads",
        "setoption name MultiPV value 2" => "setoption MultiPV",
        "gameover win" => "gameover",
        "go infinite" => "go infinite",
        "go btime 1000 wtime 2000 byoyomi 3000" => "go",
        "go ponder btime 1000 wtime 2000 byoyomi 3000" => "go ponder",
        _ => {
            for id in IDS {
                if line == format!("position startpos moves {}", opening_move(id)?) {
                    return Ok(frame("position", id));
                }
            }
            anyhow::bail!("unexpected line to the engine: {line}");
        }
    };
    Ok(frame(kind, ""))
}

fn error_kind(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::InvalidRequest => "error invalidRequest",
        ErrorCode::NotReady => "error notReady",
        ErrorCode::UnknownSearch => "error unknownSearch",
        ErrorCode::Superseded => "error superseded",
        ErrorCode::OptionNotAllowed => "error optionNotAllowed",
        ErrorCode::Timeout => "error timeout",
        ErrorCode::Protocol => "error protocol",
        ErrorCode::EngineExited => "error engineExited",
        ErrorCode::LeaseExpired => "error leaseExpired",
    }
}

fn emitted(event: &ServerEvent) -> Result<Out> {
    Ok(match event {
        ServerEvent::Hello { .. } => anyhow::bail!("the session never says hello"),
        ServerEvent::Ready { engine, options } => {
            let names: Vec<&str> = options.iter().map(|option| option.name.as_str()).collect();
            anyhow::ensure!(names == ["MultiPV"], "unexpected options {names:?}");
            let expected = EngineInfo {
                name: "FakeEngine".to_owned(),
                author: "Tester".to_owned(),
            };
            anyhow::ensure!(*engine == expected, "unexpected engine {engine:?}");
            frame("ready", "")
        }
        ServerEvent::GameStarted => frame("gameStarted", ""),
        ServerEvent::SearchStarted { search_id } => frame("searchStarted", search_id),
        ServerEvent::Info { search_id, info } if info.string.is_some() => {
            let expected = InfoFields {
                string: Some("diagnostic".to_owned()),
                ..InfoFields::default()
            };
            anyhow::ensure!(*info == expected, "unexpected info {info:?}");
            frame("info string", search_id)
        }
        ServerEvent::Info { search_id, info } => {
            let n = info.depth.unwrap_or_default();
            let expected = InfoFields {
                depth: Some(n),
                multipv: (n % 2 == 0).then_some(2),
                score: Some(Score::Cp {
                    cp: i32::try_from(n)?,
                    bound: None,
                }),
                pv: Some(vec![engine_move(n)?]),
                ..InfoFields::default()
            };
            anyhow::ensure!(*info == expected, "unexpected info {info:?}");
            Out {
                n,
                ..frame("info", search_id)
            }
        }
        ServerEvent::Bestmove {
            search_id,
            movement,
            ponder,
            stopped,
        } => {
            anyhow::ensure!(ponder.as_deref() == Some("3c3d"), "ponder move {ponder:?}");
            let mut n = 1;
            while engine_move(n)? != *movement {
                n += 1;
                anyhow::ensure!(n < 81, "unexpected bestmove {movement}");
            }
            Out {
                n,
                stopped: *stopped,
                ..frame("bestmove", search_id)
            }
        }
        ServerEvent::Error {
            code, search_id, ..
        } => frame(error_kind(*code), search_id.as_deref().unwrap_or_default()),
    })
}

impl State<SessionDriver> for SpecState {
    fn from_driver(driver: &SessionDriver) -> Result<Self> {
        let out = driver.out.iter().map(|output| match output {
            Output::Send(line) => sent(line),
            Output::Emit(event) => emitted(event),
            Output::Close => Ok(frame("close", "")),
        });
        Ok(Self {
            out: out.collect::<Result<_>>()?,
            closed: driver.usi.is_closed(),
        })
    }
}

// The seed is fixed so that CI is reproducible. Change it locally to explore other traces.
#[quint_run(
    spec = "docs/spec/session.qnt",
    step = "replayStep",
    max_samples = 500,
    max_steps = 40,
    seed = "211"
)]
#[ignore = "requires Quint; run `npm --prefix docs/spec run mbt`"]
fn session_follows_the_specification() -> impl Driver {
    SessionDriver::default()
}
