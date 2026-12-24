//! Minimal USI engine for tests. Not a shogi engine: it plays fixed moves.
//!
//! Every `go` is numbered from 1 and announced with `info string go <n>`; its `bestmove` is
//! `MOVES[n % MOVES.len()]`, so tests can check which search a line belongs to.
//!
//! Flags: `--think-ms N` (normal search length, default 200), `--ready-delay-ms N`,
//! `--never-readyok`, `--crash-on-go N` (exit 3 on the Nth `go`), `--premature-bestmove`
//! (answer `go ponder`/`go infinite` at once, before `stop`), `--stop-delay-ms N` (keep
//! printing `info` for N ms after `stop` before the `bestmove`), `--malformed-bestmove`,
//! `--shift-jis` (print lines that are not UTF-8 to stdout and stderr on `usi` and `go`).

use std::io::{BufRead as _, Write as _};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const MOVES: [&str; 5] = ["7g7f", "2g2f", "6i7h", "3i4h", "5i6h"];
/// "info string 定跡" as older engines on Windows encode it.
const SHIFT_JIS: &[u8] = b"info string \x92\xe8\x90\xd5\n";
const TICK: Duration = Duration::from_millis(10);

#[derive(Default)]
struct Flags {
    think_ms: u64,
    ready_delay_ms: u64,
    never_readyok: bool,
    crash_on_go: Option<u32>,
    premature_bestmove: bool,
    stop_delay_ms: u64,
    malformed_bestmove: bool,
    /// Printed to stdout and stderr on `usi` and `go`.
    noise: &'static [u8],
}

struct Search {
    number: u32,
    /// `None` while pondering or infinite.
    deadline: Option<Instant>,
    stop_at: Option<Instant>,
    depth: u32,
}

fn main() {
    let flags = parse_flags();
    let (sender, receiver) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });

    let mut out = std::io::stdout().lock();
    let mut goes = 0_u32;
    let mut search: Option<Search> = None;
    loop {
        let line = match receiver.recv_timeout(TICK) {
            Ok(line) => Some(line),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let now = Instant::now();
        if let Some(line) = line {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.first().copied() {
                Some("usi") => {
                    say(&mut out, "id name FakeUsiEngine");
                    say(&mut out, "id author usi-json-api tests");
                    say_noise(&mut out, flags.noise);
                    say(
                        &mut out,
                        "option name MultiPV type spin default 1 min 1 max 10",
                    );
                    say(&mut out, "option name USI_Ponder type check default false");
                    say(
                        &mut out,
                        "option name Threads type spin default 1 min 1 max 64",
                    );
                    say(&mut out, "option name EvalDir type filename default eval");
                    say(&mut out, "usiok");
                }
                Some("isready") => {
                    if !flags.never_readyok {
                        std::thread::sleep(Duration::from_millis(flags.ready_delay_ms));
                        say(&mut out, "readyok");
                    }
                }
                Some("go") => {
                    goes += 1;
                    if flags.crash_on_go == Some(goes) {
                        say(&mut out, "info string crashing");
                        std::process::exit(3);
                    }
                    say_noise(&mut out, flags.noise);
                    let open_ended = words.contains(&"ponder") || words.contains(&"infinite");
                    say(&mut out, &format!("info string go {goes}"));
                    if open_ended && flags.premature_bestmove {
                        say(&mut out, &format!("bestmove {}", MOVES[0]));
                    }
                    search = Some(Search {
                        number: goes,
                        deadline: (!open_ended)
                            .then(|| now + Duration::from_millis(flags.think_ms)),
                        stop_at: None,
                        depth: 0,
                    });
                }
                Some("stop") => {
                    if let Some(search) = search.as_mut() {
                        search.stop_at = Some(now + Duration::from_millis(flags.stop_delay_ms));
                    }
                }
                Some("ponderhit") => {
                    if let Some(search) = search.as_mut() {
                        search.deadline = Some(now + Duration::from_millis(flags.think_ms));
                    }
                }
                Some("quit") => return,
                _ => {}
            }
        }
        if let Some(current) = search.as_mut()
            && advance(&mut out, current, &flags, now)
        {
            search = None;
        }
    }
}

/// Prints one round of `info` and, when the search is over, its `bestmove`; `true` when done.
fn advance(
    out: &mut std::io::StdoutLock<'_>,
    current: &mut Search,
    flags: &Flags,
    now: Instant,
) -> bool {
    current.depth += 1;
    let number = current.number as usize;
    for multipv in 1..=2 {
        say(
            out,
            &format!(
                "info depth {} multipv {multipv} score cp {} nodes {} pv {}",
                current.depth,
                i64::from(current.depth) * 10,
                u64::from(current.depth) * 1000,
                MOVES[(number + multipv) % MOVES.len()],
            ),
        );
    }
    let done =
        current.stop_at.is_some_and(|at| now >= at) || current.deadline.is_some_and(|at| now >= at);
    if done {
        if flags.malformed_bestmove {
            say(out, "bestmove ???");
        } else {
            let movement = MOVES[number % MOVES.len()];
            say(out, &format!("bestmove {movement} ponder 3c3d"));
        }
    }
    done
}

fn say(out: &mut std::io::StdoutLock<'_>, line: &str) {
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

fn say_noise(out: &mut std::io::StdoutLock<'_>, noise: &[u8]) {
    let mut err = std::io::stderr().lock();
    if out.write_all(noise).and_then(|()| out.flush()).is_err() || err.write_all(noise).is_err() {
        std::process::exit(4);
    }
}

fn parse_flags() -> Flags {
    let mut flags = Flags {
        think_ms: 200,
        ..Flags::default()
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
        };
        match flag.as_str() {
            "--think-ms" => flags.think_ms = number(),
            "--ready-delay-ms" => flags.ready_delay_ms = number(),
            "--stop-delay-ms" => flags.stop_delay_ms = number(),
            "--crash-on-go" => flags.crash_on_go = u32::try_from(number()).ok(),
            "--never-readyok" => flags.never_readyok = true,
            "--premature-bestmove" => flags.premature_bestmove = true,
            "--shift-jis" => flags.noise = SHIFT_JIS,
            "--malformed-bestmove" => flags.malformed_bestmove = true,
            _ => {}
        }
    }
    flags
}
