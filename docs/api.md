# usi-json-api wire protocol

Concrete JSON shapes for the contract in [`spec/contract.md`](spec/contract.md) (§2, §4). All JSON keys are camelCase. Times are milliseconds.

## Server configuration

TOML file at `$USI_JSON_API_CONFIG` (default `/app/config.toml`). Clients never supply paths, commands, arguments or file options.

```toml
listen = "0.0.0.0:8080"      # plain HTTP; TLS terminates in front (Cloudflare Tunnel)
max_sessions = 2              # concurrent WebSocket sessions (= engine processes)
lease_secs = 30               # no frame/pong from the client for this long -> session ends
ping_interval_secs = 10
handshake_timeout_secs = 10   # usi -> usiok
ready_timeout_secs = 120      # isready -> readyok (evaluation files can be slow)
quit_grace_secs = 2           # quit -> kill
info_interval_ms = 100        # info thinning window per candidate (multipv)

[[engines]]
id = "yaneuraou-material"     # [A-Za-z0-9_-]{1,64}
name = "YaneuraOu (material)" # display name
path = "/engines/yaneuraou/YaneuraOu-by-gcc"
args = []
working_dir = "/engines/yaneuraou"
memory_limit_mb = 2048        # RLIMIT_AS for the engine process (optional)
# Options always sent by the server after usiok; clients cannot change them.
fixed_options = { Threads = "4", USI_Hash = "1024" }
# Engine options a client may set (never `filename` type, never a fixed option).
client_options = ["MultiPV", "USI_Ponder"]
```

The bearer token comes from `$USI_JSON_API_TOKEN` (or the file named by `$USI_JSON_API_TOKEN_FILE`). The server refuses to start without one.

## HTTP

| Method | Path | Auth | Response |
|---|---|---|---|
| `GET` | `/healthz` | none | `200 ok` (liveness/readiness) |
| `GET` | `/v1/engines` | bearer | `200 {"engines":[{"id":"…","name":"…"}]}` |
| `GET` (upgrade) | `/v1/engine-sessions/{profileID}` | bearer | WebSocket; `404` unknown profile, `503` session limit reached |

Auth failures return `401` with `WWW-Authenticate: Bearer`. Tokens are compared in constant time.

## WebSocket session

One connection = one engine process = one USI state. Closing the socket, a lease expiry, or `quit` ends the process (`quit`, then kill after `quit_grace_secs`). Text frames only, at most 64 KiB, one JSON object per frame, tagged by `type`. The engine runs with an empty environment and, when `memory_limit_mb` is set, an address-space limit of that size; CPU use is bounded by the profile's fixed `Threads` option and the container's CPU limit.

On connect the server sends `hello` with a fresh random `sessionID` (the connection generation). Every later server frame carries the same `sessionID`; a client that reconnects drops frames whose `sessionID` is not the current one.

### Client → server

| `type` | Fields | USI | Allowed when |
|---|---|---|---|
| `prepare` | — | `usi` … `usiok`, fixed `setoption`s, `isready` … `readyok` | once, first |
| `setOptions` | `options: {name: value}` | `setoption`* then `isready` … `readyok` | ready, no search outstanding |
| `newGame` | — | `isready` … `readyok` if needed, `usinewgame` | ready, no search outstanding |
| `go` | `searchID`, `position`, `moves`, `mode`, `clock?` | `position …` then `go …` | after `newGame` |
| `stop` | `searchID` | `stop` | that search is current |
| `ponderhit` | `searchID` | `ponderhit` | that search is current and `mode: "ponder"` |
| `gameover` | `result: "win"\|"lose"\|"draw"` (engine's view) | `gameover …` | no search outstanding |
| `quit` | — | `quit` | any time |

- `searchID`: client-chosen string, 1–64 chars of `[A-Za-z0-9_-]`, unique per session.
- `position`: `"startpos"` or `{"sfen": "<board> <side> <hands> <ply>"}`.
- `moves`: every move from that position in USI notation (`7g7f`, `8h2b+`, `P*5e`). For `mode: "ponder"` the last move is the predicted opponent move.
- `mode`: `"normal"` (`go …clock`), `"ponder"` (`go ponder …clock`), `"analysis"` (`go infinite`).
- `clock` (required for `normal`/`ponder`): `{"btime", "wtime", "byoyomi"?, "binc"?, "winc"?}`.
- Option values, SFEN and moves are validated; nothing a client sends reaches the engine verbatim without validation (no line breaks, no unlisted options).

### Server → client

| `type` | Fields |
|---|---|
| `hello` | `sessionID`, `profileID` |
| `ready` | `engine: {name, author}`, `options: [{name, kind, default?, min?, max?, choices?}]` (client-settable only) |
| `gameStarted` | — |
| `searchStarted` | `searchID` |
| `info` | `searchID`, `multipv?`, `depth?`, `seldepth?`, `timeMs?`, `nodes?`, `nps?`, `hashfull?`, `score?: {cp\|mate, bound?: "lower"\|"upper"}`, `pv?: [move]`, `currmove?`, `string?` |
| `bestmove` | `searchID`, `move` (`resign`, `win` or a move), `ponder?`, `stopped: bool` |
| `error` | `code`, `message`, `searchID?` |

`pv` holds the moves before the first token that is no move (engines append markers such as `rep_draw`, `win` or `resign`) and is left out when there is none. `score` is left out for `score mate +` and `score mate -`, a mate of unknown length.

Every frame also carries `sessionID`. Scores are the raw engine values from the side to move at the searched position; the client converts to sente's view (and flips `bound` when it flips the sign). `mate` is separate from `cp`.

### Search serialization (§4)

- At most one `go` is outstanding per session.
- A `go` while a search is outstanding is queued (depth 1; a newer `go` replaces the queued one, which gets `error` `superseded`; `stop` with the queued `searchID` cancels it the same way, and so does the engine exiting or breaking the protocol). The server sends `stop` to the current search if it has not already, waits for its `bestmove`, emits that `bestmove` with the **old** `searchID`, then starts the queued search. The `bestmove` after `stop` is the boundary: nothing the engine prints before it is attributed to the next search.
- Every started search ends with exactly one terminal frame: `bestmove`, or `error` with its `searchID` (`engineExited`, `protocol`). `quit` and a lease expiry end the session without one.
- `info` is thinned per `multipv` to at most one frame per `info_interval_ms`; the latest pending `info` of each candidate is flushed before `bestmove`.
- A `bestmove` with no search outstanding, or from a `ponder`/`analysis` search before `stop`/`ponderhit`, is logged and ignored (the search stays outstanding).
- Nothing except `usi`/`isready`/`quit` is sent before `readyok`; `setoption` is never sent while a search is outstanding.

### Error codes

`invalidRequest`, `notReady`, `unknownSearch`, `superseded`, `optionNotAllowed`, `timeout`, `protocol` (engine broke USI; session ends), `engineExited` (session ends), `leaseExpired` (session ends).

Game records are never stored; the server keeps only the current session state in memory.
