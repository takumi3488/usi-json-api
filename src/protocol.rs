//! Typed JSON frames and validated USI text helpers.
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A client request carried in one JSON text frame.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClientMessage {
    /// Start the USI handshake.
    Prepare,
    /// Set one or more client-approved engine options.
    SetOptions {
        /// Option names and requested values.
        options: std::collections::BTreeMap<String, String>,
    },
    /// Start a new game.
    NewGame,
    /// Start a search from a position and move history.
    Go {
        /// Client-chosen identifier unique within the session.
        #[serde(rename = "searchID")]
        search_id: String,
        /// Initial position.
        position: Position,
        /// Moves played from the initial position.
        moves: Vec<String>,
        /// Search mode.
        mode: SearchMode,
        /// Clock values required for normal and ponder searches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clock: Option<Clock>,
    },
    /// Stop the active search.
    Stop {
        /// Identifier of the active search.
        #[serde(rename = "searchID")]
        search_id: String,
    },
    /// Accept the predicted move for the active ponder search.
    #[serde(rename = "ponderhit")]
    PonderHit {
        /// Identifier of the active search.
        #[serde(rename = "searchID")]
        search_id: String,
    },
    /// Report the game result from the engine's point of view.
    Gameover {
        /// Game outcome.
        result: GameResult,
    },
    /// End the session.
    Quit,
}

/// A start position or an SFEN position supplied by the client.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Position {
    /// The standard shogi start position.
    Startpos(String),
    /// An SFEN position string.
    Sfen {
        /// Four-field SFEN representation.
        sfen: String,
    },
}

impl Position {
    /// Creates the `startpos` position variant.
    #[must_use]
    pub fn startpos() -> Self {
        Self::Startpos("startpos".to_owned())
    }

    /// Creates an SFEN position variant.
    #[must_use]
    pub fn sfen(sfen: String) -> Self {
        Self::Sfen { sfen }
    }
}

/// Search behavior requested for a `go` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    /// Clock-managed game search.
    Normal,
    /// Search the predicted opponent move.
    Ponder,
    /// Search without a clock limit.
    Analysis,
}

/// Clock values sent with a normal or ponder search.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clock {
    /// Black's remaining time in milliseconds.
    pub btime: u64,
    /// White's remaining time in milliseconds.
    pub wtime: u64,
    /// Byoyomi time in milliseconds, if used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byoyomi: Option<u64>,
    /// Black's increment in milliseconds, if used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binc: Option<u64>,
    /// White's increment in milliseconds, if used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winc: Option<u64>,
}

/// A game result from the engine's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GameResult {
    /// The engine won.
    Win,
    /// The engine lost.
    Lose,
    /// The game was drawn.
    Draw,
}

/// A complete server frame, including the connection-generation identifier.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ServerFrame {
    /// Unique identifier for this WebSocket connection.
    #[serde(rename = "sessionID")]
    pub session_id: String,
    /// Event-specific fields, including its `type` tag.
    #[serde(flatten)]
    pub event: ServerEvent,
}

/// Event types sent from the server to a WebSocket client.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerEvent {
    /// Sent once after the WebSocket connection is accepted.
    Hello {
        /// Selected engine profile identifier.
        #[serde(rename = "profileID")]
        profile_id: String,
    },
    /// Engine metadata and options available to the client.
    Ready {
        /// Engine identity reported during the USI handshake.
        engine: EngineInfo,
        /// Client-settable engine options.
        options: Vec<EngineOption>,
    },
    /// A new game is ready.
    GameStarted,
    /// A search has begun.
    SearchStarted {
        /// Identifier supplied by the client.
        #[serde(rename = "searchID")]
        search_id: String,
    },
    /// Search information from the engine.
    Info {
        /// Identifier supplied by the client.
        #[serde(rename = "searchID")]
        search_id: String,
        /// Parsed USI info fields.
        #[serde(flatten)]
        info: InfoFields,
    },
    /// The search has ended with a move or USI terminal result.
    Bestmove {
        /// Identifier supplied by the client.
        #[serde(rename = "searchID")]
        search_id: String,
        /// `resign`, `win`, or a USI move.
        #[serde(rename = "move")]
        movement: String,
        /// Engine's predicted reply, when present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ponder: Option<String>,
        /// Whether the search ended after a client stop request.
        stopped: bool,
    },
    /// A request or engine failure.
    Error {
        /// Machine-readable error category.
        code: ErrorCode,
        /// Human-readable explanation.
        message: String,
        /// Search identifier associated with the error, when any.
        #[serde(default, rename = "searchID", skip_serializing_if = "Option::is_none")]
        search_id: Option<String>,
    },
}

/// Engine identity reported by `id name` and `id author`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    /// Name reported by the engine.
    pub name: String,
    /// Author reported by the engine.
    pub author: String,
}

/// One client-settable option advertised by a USI engine.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineOption {
    /// Option name reported by the engine.
    pub name: String,
    /// USI option type, such as `spin`, `check`, or `combo`.
    pub kind: String,
    /// Engine's default value, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Minimum numeric value, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    /// Maximum numeric value, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    /// Values advertised by `var` fields, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
}

/// Error categories carried by server `error` frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// The client sent malformed or invalid data.
    InvalidRequest,
    /// The engine session is not ready for this operation.
    NotReady,
    /// The requested search is not current.
    UnknownSearch,
    /// A queued search was replaced by a newer search.
    Superseded,
    /// An option is not client-settable.
    OptionNotAllowed,
    /// An operation timed out.
    Timeout,
    /// The engine violated the USI protocol.
    Protocol,
    /// The engine process exited.
    EngineExited,
    /// The client lease expired.
    LeaseExpired,
}

/// A parsed USI score and optional bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Score {
    /// Centipawn score.
    Cp {
        /// Centipawns from the side-to-move perspective.
        cp: i32,
        /// Optional score bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bound: Option<ScoreBound>,
    },
    /// Mate distance.
    Mate {
        /// Mate score from the side-to-move perspective.
        mate: i32,
        /// Optional score bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bound: Option<ScoreBound>,
    },
}

/// Bound attached to a USI score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScoreBound {
    /// The score is a lower bound.
    Lower,
    /// The score is an upper bound.
    Upper,
}

/// Optional fields parsed from an engine `info` line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoFields {
    /// Search depth in plies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// Selective search depth in plies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seldepth: Option<u32>,
    /// Elapsed search time in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
    /// Nodes searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<u64>,
    /// Nodes searched per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nps: Option<u64>,
    /// Hash-table fullness in per-mille.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hashfull: Option<u32>,
    /// Principal variation index, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multipv: Option<u32>,
    /// Evaluation from the side-to-move perspective.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<Score>,
    /// Current move being searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currmove: Option<String>,
    /// Principal variation moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pv: Option<Vec<String>>,
    /// Engine-supplied diagnostic text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub string: Option<String>,
}

/// A parsed line from the engine's stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineLine {
    /// Engine name reported by `id name`.
    IdName(String),
    /// Engine author reported by `id author`.
    IdAuthor(String),
    /// An option reported by `option`.
    Option(EngineOption),
    /// The engine completed the USI handshake.
    UsiOk,
    /// The engine completed the readiness check.
    ReadyOk,
    /// A search ended with a move or terminal result.
    Bestmove {
        /// `resign`, `win`, or a USI move.
        movement: String,
        /// Predicted reply, if reported.
        ponder: Option<String>,
    },
    /// Search statistics and evaluation.
    Info(InfoFields),
    /// An unrecognized or malformed line, preserved verbatim.
    Other(String),
}

/// Validation failures for client data and USI command builders.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    /// A search identifier does not use the allowed alphabet or length.
    #[error("invalid searchID")]
    InvalidSearchId,
    /// A move is not valid USI move notation.
    #[error("invalid USI move")]
    InvalidMove,
    /// An SFEN string does not have the required safe fields.
    #[error("invalid SFEN")]
    InvalidSfen,
    /// An option name or value contains a control character.
    #[error("option name or value contains a control character")]
    InvalidOption,
    /// Clock fields do not form a valid USI clock command.
    #[error("invalid clock fields")]
    InvalidClock,
    /// A search mode and clock combination is invalid.
    #[error("invalid search mode and clock combination")]
    InvalidSearchClock,
}

/// Checks that a search identifier contains 1–64 allowed ASCII characters.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidSearchId`] for an invalid identifier.
pub fn validate_search_id(search_id: &str) -> Result<(), ValidationError> {
    if (1..=64).contains(&search_id.len())
        && search_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        Ok(())
    } else {
        Err(ValidationError::InvalidSearchId)
    }
}

/// Checks one USI board move or piece-drop move.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidMove`] if the string is not USI move notation.
pub fn validate_move(movement: &str) -> Result<(), ValidationError> {
    let bytes = movement.as_bytes();
    let valid_board_move = matches!(bytes.len(), 4 | 5)
        && bytes.first().is_some_and(u8::is_ascii_digit)
        && bytes
            .get(1)
            .is_some_and(|byte| (b'a'..=b'i').contains(byte))
        && bytes.get(2).is_some_and(u8::is_ascii_digit)
        && bytes
            .get(3)
            .is_some_and(|byte| (b'a'..=b'i').contains(byte))
        && bytes
            .first()
            .is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && bytes
            .get(2)
            .is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && (bytes.len() == 4 || bytes.get(4) == Some(&b'+'));
    let valid_drop = bytes.len() == 4
        && matches!(
            bytes.first(),
            Some(b'P' | b'L' | b'N' | b'S' | b'G' | b'B' | b'R')
        )
        && bytes.get(1) == Some(&b'*')
        && bytes
            .get(2)
            .is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && bytes
            .get(3)
            .is_some_and(|byte| (b'a'..=b'i').contains(byte));

    if valid_board_move || valid_drop {
        Ok(())
    } else {
        Err(ValidationError::InvalidMove)
    }
}

/// Checks SFEN field count, side-to-move, ply, and safe board/hand characters.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidSfen`] if the string is malformed or contains line breaks.
pub fn validate_sfen(sfen: &str) -> Result<(), ValidationError> {
    if sfen.contains(['\r', '\n']) {
        return Err(ValidationError::InvalidSfen);
    }
    let mut fields = sfen.split(' ');
    let (Some(board), Some(side), Some(hands), Some(ply)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(ValidationError::InvalidSfen);
    };
    if fields.next().is_some() {
        return Err(ValidationError::InvalidSfen);
    }
    let valid_board = !board.is_empty()
        && board.bytes().all(|byte| {
            (b'1'..=b'9').contains(&byte)
                || matches!(
                    byte,
                    b'+' | b'/'
                        | b'P'
                        | b'L'
                        | b'N'
                        | b'S'
                        | b'G'
                        | b'B'
                        | b'R'
                        | b'K'
                        | b'p'
                        | b'l'
                        | b'n'
                        | b's'
                        | b'g'
                        | b'b'
                        | b'r'
                        | b'k'
                )
        });
    let valid_hands = !hands.is_empty()
        && hands.bytes().all(|byte| {
            byte == b'-'
                || (b'1'..=b'9').contains(&byte)
                || matches!(
                    byte,
                    b'P' | b'L'
                        | b'N'
                        | b'S'
                        | b'G'
                        | b'B'
                        | b'R'
                        | b'p'
                        | b'l'
                        | b'n'
                        | b's'
                        | b'g'
                        | b'b'
                        | b'r'
                )
        });
    let valid_ply = !ply.is_empty() && ply.bytes().all(|byte| byte.is_ascii_digit());

    if matches!(side, "b" | "w") && valid_board && valid_hands && valid_ply {
        Ok(())
    } else {
        Err(ValidationError::InvalidSfen)
    }
}

/// Checks an option name and value for control characters.
///
/// # Errors
///
/// Returns [`ValidationError::InvalidOption`] if either string contains a control character.
pub fn validate_option(name: &str, value: &str) -> Result<(), ValidationError> {
    if name.chars().any(char::is_control) || value.chars().any(char::is_control) {
        Err(ValidationError::InvalidOption)
    } else {
        Ok(())
    }
}

/// Validates all untrusted fields in a client request.
///
/// # Errors
///
/// Returns the first [`ValidationError`] found in the request.
pub fn validate_client_message(message: &ClientMessage) -> Result<(), ValidationError> {
    match message {
        ClientMessage::Go {
            search_id,
            position,
            moves,
            mode,
            clock,
        } => {
            validate_search_id(search_id)?;
            match position {
                Position::Startpos(value) if value == "startpos" => {}
                Position::Startpos(_) => return Err(ValidationError::InvalidSfen),
                Position::Sfen { sfen } => validate_sfen(sfen)?,
            }
            for movement in moves {
                validate_move(movement)?;
            }
            go_line(*mode, clock.as_ref())?;
        }
        ClientMessage::Stop { search_id } | ClientMessage::PonderHit { search_id } => {
            validate_search_id(search_id)?;
        }
        ClientMessage::SetOptions { options } => {
            for (name, value) in options {
                validate_option(name, value)?;
            }
        }
        ClientMessage::Prepare
        | ClientMessage::NewGame
        | ClientMessage::Gameover { .. }
        | ClientMessage::Quit => {}
    }
    Ok(())
}

/// Builds a validated USI `position` command.
///
/// # Errors
///
/// Returns a validation error for malformed SFEN or moves.
pub fn position_line(position: &Position, moves: &[String]) -> Result<String, ValidationError> {
    let mut line = match position {
        Position::Startpos(value) if value == "startpos" => "position startpos".to_owned(),
        Position::Startpos(_) => return Err(ValidationError::InvalidSfen),
        Position::Sfen { sfen } => {
            validate_sfen(sfen)?;
            format!("position sfen {sfen}")
        }
    };
    for movement in moves {
        validate_move(movement)?;
    }
    if !moves.is_empty() {
        line.push_str(" moves");
        for movement in moves {
            line.push(' ');
            line.push_str(movement);
        }
    }
    Ok(line)
}

/// Builds a validated USI `go` command for a search mode and optional clock.
///
/// Normal and ponder searches require a clock. Analysis uses `go infinite`.
///
/// # Errors
///
/// Returns a validation error when clock options are incomplete or conflict.
pub fn go_line(mode: SearchMode, clock: Option<&Clock>) -> Result<String, ValidationError> {
    match mode {
        SearchMode::Analysis => Ok("go infinite".to_owned()),
        SearchMode::Normal | SearchMode::Ponder => {
            let clock = clock.ok_or(ValidationError::InvalidSearchClock)?;
            let mut line = if mode == SearchMode::Ponder {
                format!("go ponder btime {} wtime {}", clock.btime, clock.wtime)
            } else {
                format!("go btime {} wtime {}", clock.btime, clock.wtime)
            };
            match (clock.byoyomi, clock.binc, clock.winc) {
                (Some(byoyomi), None, None) => {
                    let _ = write!(line, " byoyomi {byoyomi}");
                }
                (None, Some(binc), Some(winc)) => {
                    let _ = write!(line, " binc {binc} winc {winc}");
                }
                (None, None, None) => {}
                _ => return Err(ValidationError::InvalidClock),
            }
            Ok(line)
        }
    }
}

/// Parses one engine output line without panicking on malformed input.
///
/// Unknown or malformed lines are returned as [`EngineLine::Other`].
#[must_use]
pub fn parse_engine_line(line: &str) -> EngineLine {
    if let Some(name) = line.strip_prefix("id name ") {
        return EngineLine::IdName(name.trim().to_owned());
    }
    if let Some(author) = line.strip_prefix("id author ") {
        return EngineLine::IdAuthor(author.trim().to_owned());
    }
    if line == "usiok" {
        return EngineLine::UsiOk;
    }
    if line == "readyok" {
        return EngineLine::ReadyOk;
    }
    if let Some(rest) = line.strip_prefix("option ") {
        return parse_option(rest)
            .map_or_else(|| EngineLine::Other(line.to_owned()), EngineLine::Option);
    }
    if line.starts_with("bestmove ") {
        return parse_bestmove(line).unwrap_or_else(|| EngineLine::Other(line.to_owned()));
    }
    if line == "info" || line.starts_with("info ") {
        return parse_info(line)
            .map_or_else(|| EngineLine::Other(line.to_owned()), EngineLine::Info);
    }
    EngineLine::Other(line.to_owned())
}

fn parse_bestmove(line: &str) -> Option<EngineLine> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "bestmove" {
        return None;
    }
    let movement = fields.next()?;
    if movement != "resign" && movement != "win" {
        validate_move(movement).ok()?;
    }
    let ponder = match (fields.next(), fields.next(), fields.next()) {
        (None, None, None) => None,
        (Some("ponder"), Some(movement), None) => {
            validate_move(movement).ok()?;
            Some(movement.to_owned())
        }
        _ => return None,
    };
    Some(EngineLine::Bestmove {
        movement: movement.to_owned(),
        ponder,
    })
}

fn parse_option(line: &str) -> Option<EngineOption> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let type_index = fields.iter().position(|field| *field == "type")?;
    if type_index <= 1 {
        return None;
    }
    let name = fields.get(1..type_index)?.join(" ");
    let kind = fields.get(type_index.checked_add(1)?)?.to_string();
    let mut option = EngineOption {
        name,
        kind,
        default: None,
        min: None,
        max: None,
        choices: None,
    };
    let mut index = type_index.checked_add(2)?;
    while let Some(field) = fields.get(index).copied() {
        match field {
            "default" => {
                let end = next_option_field(&fields, index + 1);
                if end == index + 1 && option.kind != "string" {
                    return None;
                }
                option.default = Some(fields.get(index + 1..end)?.join(" "));
                index = end;
            }
            "min" | "max" => {
                let value = fields.get(index + 1)?.parse::<i64>().ok()?;
                if field == "min" {
                    option.min = Some(value);
                } else {
                    option.max = Some(value);
                }
                index += 2;
            }
            "var" => {
                let end = next_option_field(&fields, index + 1);
                if end == index + 1 {
                    return None;
                }
                let choices = option.choices.get_or_insert_with(Vec::new);
                choices.push(fields.get(index + 1..end)?.join(" "));
                index = end;
            }
            _ => return None,
        }
    }
    Some(option)
}

fn next_option_field(fields: &[&str], start: usize) -> usize {
    fields
        .iter()
        .enumerate()
        .skip(start)
        .find_map(|(index, field)| {
            matches!(*field, "default" | "min" | "max" | "var").then_some(index)
        })
        .unwrap_or(fields.len())
}

fn parse_info(line: &str) -> Option<InfoFields> {
    let mut fields = line.split_whitespace();
    if fields.next()? != "info" {
        return None;
    }
    let mut info = InfoFields::default();
    let mut found = false;
    let mut token_index = 1;
    let tokens: Vec<&str> = line.split_whitespace().collect();
    while let Some(field) = tokens.get(token_index).copied() {
        match field {
            "depth" => {
                info.depth = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "seldepth" => {
                info.seldepth = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "time" => {
                info.time_ms = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "nodes" => {
                info.nodes = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "nps" => {
                info.nps = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "hashfull" => {
                info.hashfull = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "multipv" => {
                info.multipv = Some(tokens.get(token_index + 1)?.parse().ok()?);
                token_index += 2;
                found = true;
            }
            "score" => {
                let score_type = tokens.get(token_index + 1)?;
                let value = *tokens.get(token_index + 2)?;
                let bound = match tokens.get(token_index + 3).copied() {
                    Some("lowerbound") => Some(ScoreBound::Lower),
                    Some("upperbound") => Some(ScoreBound::Upper),
                    _ => None,
                };
                let consumed = if bound.is_some() { 4 } else { 3 };
                info.score = match (*score_type, value) {
                    ("cp", value) => Some(Score::Cp {
                        cp: value.parse().ok()?,
                        bound,
                    }),
                    // A mate of unknown length: the wire format has no value for it.
                    ("mate", "+" | "-") => None,
                    ("mate", value) => Some(Score::Mate {
                        mate: value.parse().ok()?,
                        bound,
                    }),
                    _ => return None,
                };
                token_index += consumed;
                found = true;
            }
            "currmove" => {
                let movement = tokens.get(token_index + 1)?;
                validate_move(movement).ok()?;
                info.currmove = Some((*movement).to_owned());
                token_index += 2;
                found = true;
            }
            "pv" => {
                // Engines end a pv with a marker such as `rep_draw`, `win` or `resign`.
                let pv: Vec<String> = tokens
                    .get(token_index + 1..)?
                    .iter()
                    .take_while(|movement| validate_move(movement).is_ok())
                    .map(|movement| (*movement).to_owned())
                    .collect();
                info.pv = (!pv.is_empty()).then_some(pv);
                found = true;
                break;
            }
            "string" => {
                info.string = Some(tokens.get(token_index + 1..)?.join(" "));
                found = true;
                break;
            }
            _ => token_index += 1,
        }
    }
    found.then_some(info)
}

#[cfg(test)]
mod tests {
    use super::{
        ClientMessage, Clock, EngineLine, ErrorCode, GameResult, Position, Score, ScoreBound,
        SearchMode, ServerEvent, ServerFrame, ValidationError, go_line, parse_engine_line,
        position_line, validate_client_message, validate_move, validate_option, validate_search_id,
        validate_sfen,
    };

    #[test]
    fn client_and_server_json_shapes_match_the_wire_contract() {
        let message = ClientMessage::Go {
            search_id: "s-1".to_owned(),
            position: Position::startpos(),
            moves: vec!["7g7f".to_owned()],
            mode: SearchMode::Normal,
            clock: Some(Clock {
                btime: 60_000,
                wtime: 60_000,
                byoyomi: Some(1_000),
                binc: None,
                winc: None,
            }),
        };
        let value = serde_json::to_value(message)
            .unwrap_or_else(|error| panic!("serializing a client message failed: {error}"));
        assert_eq!(
            value,
            serde_json::json!({
                "type": "go",
                "searchID": "s-1",
                "position": "startpos",
                "moves": ["7g7f"],
                "mode": "normal",
                "clock": {"btime": 60000, "wtime": 60000, "byoyomi": 1000}
            })
        );
        let decoded: ClientMessage = serde_json::from_value(value)
            .unwrap_or_else(|error| panic!("decoding a client message failed: {error}"));
        assert!(validate_client_message(&decoded).is_ok());

        let frame = ServerFrame {
            session_id: "generation".to_owned(),
            event: ServerEvent::Hello {
                profile_id: "engine_1".to_owned(),
            },
        };
        assert_eq!(
            serde_json::to_value(frame)
                .unwrap_or_else(|error| panic!("serializing a server frame failed: {error}")),
            serde_json::json!({
                "type": "hello",
                "sessionID": "generation",
                "profileID": "engine_1"
            })
        );

        let error = ServerEvent::Error {
            code: ErrorCode::InvalidRequest,
            message: "bad request".to_owned(),
            search_id: None,
        };
        assert_eq!(
            serde_json::to_value(error)
                .unwrap_or_else(|error| panic!("serializing an error frame failed: {error}")),
            serde_json::json!({"type":"error", "code":"invalidRequest", "message":"bad request"})
        );
        assert_eq!(
            serde_json::to_value(GameResult::Lose)
                .unwrap_or_else(|error| panic!("serializing a game result failed: {error}")),
            serde_json::json!("lose")
        );
    }

    #[test]
    fn client_message_variants_use_the_documented_wire_keys() {
        let client_messages = vec![
            (
                ClientMessage::Prepare,
                serde_json::json!({"type":"prepare"}),
            ),
            (
                ClientMessage::SetOptions {
                    options: [("Threads".to_owned(), "4".to_owned())]
                        .into_iter()
                        .collect(),
                },
                serde_json::json!({"type":"setOptions","options":{"Threads":"4"}}),
            ),
            (
                ClientMessage::NewGame,
                serde_json::json!({"type":"newGame"}),
            ),
            (
                ClientMessage::Stop {
                    search_id: "s-1".to_owned(),
                },
                serde_json::json!({"type":"stop","searchID":"s-1"}),
            ),
            (
                ClientMessage::PonderHit {
                    search_id: "s-1".to_owned(),
                },
                serde_json::json!({"type":"ponderhit","searchID":"s-1"}),
            ),
            (
                ClientMessage::Gameover {
                    result: GameResult::Draw,
                },
                serde_json::json!({"type":"gameover","result":"draw"}),
            ),
            (ClientMessage::Quit, serde_json::json!({"type":"quit"})),
        ];
        for (message, expected) in client_messages {
            let actual = serde_json::to_value(message)
                .unwrap_or_else(|error| panic!("serializing a client message failed: {error}"));
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn server_frame_variants_use_the_documented_wire_keys() {
        let frames = [
            (
                ServerEvent::Ready {
                    engine: super::EngineInfo {
                        name: "Example".to_owned(),
                        author: "Author".to_owned(),
                    },
                    options: vec![super::EngineOption {
                        name: "Threads".to_owned(),
                        kind: "spin".to_owned(),
                        default: Some("4".to_owned()),
                        min: Some(1),
                        max: Some(16),
                        choices: None,
                    }],
                },
                serde_json::json!({
                    "type":"ready",
                    "sessionID":"session-1",
                    "engine":{"name":"Example","author":"Author"},
                    "options":[{"name":"Threads","kind":"spin","default":"4","min":1,"max":16}]
                }),
            ),
            (
                ServerEvent::GameStarted,
                serde_json::json!({"type":"gameStarted","sessionID":"session-1"}),
            ),
            (
                ServerEvent::SearchStarted {
                    search_id: "s-1".to_owned(),
                },
                serde_json::json!({"type":"searchStarted","sessionID":"session-1","searchID":"s-1"}),
            ),
            (
                ServerEvent::Info {
                    search_id: "s-1".to_owned(),
                    info: super::InfoFields {
                        depth: Some(12),
                        time_ms: Some(42),
                        score: Some(Score::Cp {
                            cp: 34,
                            bound: Some(ScoreBound::Lower),
                        }),
                        ..super::InfoFields::default()
                    },
                },
                serde_json::json!({
                    "type":"info",
                    "sessionID":"session-1",
                    "searchID":"s-1",
                    "depth":12,
                    "timeMs":42,
                    "score":{"cp":34,"bound":"lower"}
                }),
            ),
            (
                ServerEvent::Bestmove {
                    search_id: "s-1".to_owned(),
                    movement: "7g7f".to_owned(),
                    ponder: Some("3c3d".to_owned()),
                    stopped: false,
                },
                serde_json::json!({
                    "type":"bestmove",
                    "sessionID":"session-1",
                    "searchID":"s-1",
                    "move":"7g7f",
                    "ponder":"3c3d",
                    "stopped":false
                }),
            ),
        ];
        for (event, expected) in frames {
            let actual = serde_json::to_value(ServerFrame {
                session_id: "session-1".to_owned(),
                event,
            })
            .unwrap_or_else(|error| panic!("serializing a server frame failed: {error}"));
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn rejects_search_ids_moves_sfen_and_option_injection() {
        assert!(validate_search_id("search-01").is_ok());
        assert!(validate_search_id("").is_err());
        assert!(validate_search_id(&"a".repeat(65)).is_err());
        assert!(validate_move("7g7f").is_ok());
        assert!(validate_move("8h2b+").is_ok());
        assert!(validate_move("P*5e").is_ok());
        assert!(validate_move("7g7f\nquit").is_err());
        assert!(
            validate_sfen("lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1")
                .is_ok()
        );
        assert!(validate_sfen("board b - 1\nquit").is_err());
        assert!(validate_option("MultiPV", "2").is_ok());
        assert!(validate_option("Threads", "4\nquit").is_err());
        assert_eq!(validate_move("bad"), Err(ValidationError::InvalidMove));
    }

    #[test]
    fn builds_position_and_clock_commands() {
        assert_eq!(
            position_line(&Position::startpos(), &["7g7f".to_owned()]).as_deref(),
            Ok("position startpos moves 7g7f")
        );
        let sfen = Position::sfen("board b - 1".to_owned());
        assert_eq!(position_line(&sfen, &[]), Err(ValidationError::InvalidSfen));
        let sfen = Position::sfen(
            "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1".to_owned(),
        );
        assert_eq!(
            position_line(&sfen, &["7g7f".to_owned()]).as_deref(),
            Ok(
                "position sfen lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1 moves 7g7f"
            )
        );
        let byoyomi = Clock {
            btime: 120,
            wtime: 240,
            byoyomi: Some(30),
            binc: None,
            winc: None,
        };
        assert_eq!(
            go_line(SearchMode::Normal, Some(&byoyomi)).as_deref(),
            Ok("go btime 120 wtime 240 byoyomi 30")
        );
        assert_eq!(
            go_line(SearchMode::Ponder, Some(&byoyomi)).as_deref(),
            Ok("go ponder btime 120 wtime 240 byoyomi 30")
        );
        assert_eq!(
            go_line(SearchMode::Analysis, None).as_deref(),
            Ok("go infinite")
        );
        assert_eq!(
            go_line(SearchMode::Normal, None),
            Err(ValidationError::InvalidSearchClock)
        );
        let increments = Clock {
            btime: 120,
            wtime: 240,
            byoyomi: None,
            binc: Some(3),
            winc: Some(5),
        };
        assert_eq!(
            go_line(SearchMode::Normal, Some(&increments)).as_deref(),
            Ok("go btime 120 wtime 240 binc 3 winc 5")
        );
    }

    #[test]
    fn parses_usi_metadata_bestmove_and_info_lines() {
        assert_eq!(
            parse_engine_line("id name Example Engine"),
            EngineLine::IdName("Example Engine".to_owned())
        );
        assert_eq!(
            parse_engine_line("id author A. Author"),
            EngineLine::IdAuthor("A. Author".to_owned())
        );
        assert_eq!(parse_engine_line("usiok"), EngineLine::UsiOk);
        assert_eq!(parse_engine_line("readyok"), EngineLine::ReadyOk);
        assert_eq!(
            parse_engine_line("option name MultiPV type spin default 1 min 1 max 8"),
            EngineLine::Option(super::EngineOption {
                name: "MultiPV".to_owned(),
                kind: "spin".to_owned(),
                default: Some("1".to_owned()),
                min: Some(1),
                max: Some(8),
                choices: None,
            })
        );
        assert_eq!(
            parse_engine_line(
                "option name Style type combo default Normal var Normal var Aggressive"
            ),
            EngineLine::Option(super::EngineOption {
                name: "Style".to_owned(),
                kind: "combo".to_owned(),
                default: Some("Normal".to_owned()),
                min: None,
                max: None,
                choices: Some(vec!["Normal".to_owned(), "Aggressive".to_owned()]),
            })
        );
        assert_eq!(
            parse_engine_line("bestmove 7g7f ponder 3c3d"),
            EngineLine::Bestmove {
                movement: "7g7f".to_owned(),
                ponder: Some("3c3d".to_owned()),
            }
        );
        let EngineLine::Info(info) = parse_engine_line(
            "info depth 12 seldepth 15 time 42 nodes 1200 nps 30000 hashfull 10 multipv 1 score cp 34 upperbound currmove 7g7f pv 7g7f 3c3d",
        ) else {
            panic!("expected parsed info line");
        };
        assert_eq!(info.depth, Some(12));
        assert_eq!(info.time_ms, Some(42));
        assert_eq!(
            info.score,
            Some(Score::Cp {
                cp: 34,
                bound: Some(ScoreBound::Upper)
            })
        );
        assert_eq!(info.currmove.as_deref(), Some("7g7f"));
        assert_eq!(info.pv, Some(vec!["7g7f".to_owned(), "3c3d".to_owned()]));
        assert_eq!(
            parse_engine_line("info string diagnostic output"),
            EngineLine::Info(super::InfoFields {
                string: Some("diagnostic output".to_owned()),
                ..super::InfoFields::default()
            })
        );
        assert!(matches!(
            parse_engine_line("info score mate -3 lowerbound"),
            EngineLine::Info(_)
        ));
        assert_eq!(
            parse_engine_line("unexpected engine output"),
            EngineLine::Other("unexpected engine output".to_owned())
        );
        assert!(matches!(
            parse_engine_line("bestmove 7g7f ponder"),
            EngineLine::Other(_)
        ));
        assert!(matches!(
            parse_engine_line("option name x type spin min nope"),
            EngineLine::Other(_)
        ));
    }

    fn info(line: &str) -> super::InfoFields {
        let EngineLine::Info(info) = parse_engine_line(line) else {
            panic!("expected an info line: {line}");
        };
        info
    }

    #[test]
    fn a_pv_ends_at_the_first_token_that_is_no_move() {
        // YaneuraOu ends a pv with `rep_draw` and the like, `win` or `resign`.
        let parsed = info("info depth 9 score cp 0 nodes 5 pv 7g7f 3c3d rep_draw");
        assert_eq!(parsed.depth, Some(9));
        assert_eq!(parsed.score, Some(Score::Cp { cp: 0, bound: None }));
        assert_eq!(parsed.pv, Some(vec!["7g7f".to_owned(), "3c3d".to_owned()]));

        let parsed = info("info depth 1 score mate 1 pv win");
        assert_eq!(
            parsed.score,
            Some(Score::Mate {
                mate: 1,
                bound: None
            })
        );
        assert_eq!(parsed.pv, None);
    }

    #[test]
    fn a_mate_of_unknown_length_keeps_the_other_info_fields() {
        for score in ["+", "-", "+ lowerbound"] {
            let parsed = info(&format!("info depth 9 score mate {score} pv 7g7f"));
            assert_eq!(parsed.depth, Some(9));
            assert_eq!(parsed.score, None);
            assert_eq!(parsed.pv, Some(vec!["7g7f".to_owned()]));
        }
        assert!(matches!(
            parse_engine_line("info depth 9 score cp +"),
            EngineLine::Other(_)
        ));
    }

    #[test]
    fn a_string_option_may_have_an_empty_default() {
        let EngineLine::Option(option) =
            parse_engine_line("option name BookFile type string default")
        else {
            panic!("expected an option line");
        };
        assert_eq!(option.default.as_deref(), Some(""));
        assert!(matches!(
            parse_engine_line("option name MultiPV type spin default min 1 max 8"),
            EngineLine::Other(_)
        ));
    }
}
