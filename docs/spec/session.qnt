// The server side of one USI engine session: `UsiSession` in src/usi.rs.
//
// usi.qnt is the GUI's model (game, clocks, pondering). This module models what the server
// adds: the depth-1 queue of searches, stop vs. bestmove, info thinning, handshake deadlines
// and the ways a session ends. tests/session_mbt.rs replays traces of `replayStep` against
// `UsiSession` and compares every returned output with `out`.
module session {
  type Phase = Fresh | WaitUsiOk | WaitReadyOk(str) | Ready | Closed

  // One line for the engine, one frame for the client, or the end of the session.
  // `id` is a searchID or ""; `n` numbers the info and bestmove lines of the engine.
  type Out = { kind: str, id: str, n: int, stopped: bool }

  type Search = { id: str, mode: str, stopped: bool }

  // Every action computes one of these from the state before it.
  type Next = {
    phase: Phase, inGame: bool, current: Search, queued: Search,
    pending: int -> int, sentAt: int -> int, out: List[Out],
  }

  pure val IDS = Set("a", "b", "c", "d", "e", "f", "g", "h")
  pure val MODES = Set("normal", "ponder", "analysis")
  pure val CANDIDATES = Set(1, 2)
  pure val HANDSHAKE_TIMEOUT = 3
  pure val READY_TIMEOUT = 4
  pure val INFO_INTERVAL = 2
  pure val NEVER = -100
  pure val NONE = { id: "", mode: "", stopped: false }

  var phase: Phase
  var deadline: int
  var now: int
  var inGame: bool
  var current: Search
  var queued: Search
  var usedIds: Set[str]
  // Number of the unsent info line per candidate, 0 when there is none.
  var pending: int -> int
  var sentAt: int -> int
  // Number of the last line the engine printed.
  var lines: int
  // Outputs of the last action.
  var out: List[Out]

  // Ghosts, used by the invariants only.
  var closedBefore: bool
  var goes: int
  // Final frames per accepted searchID.
  var ends: str -> int
  // Why the session closed: "", "client" (quit, lease), "engine" or "timeout".
  var closedBy: str
  // Newest info line of the engine, and newest one shown to the client, per candidate.
  var newest: int -> int
  var shown: int -> int
  // Info lines the client got although an earlier step had already shown a newer one.
  var reordered: bool

  // ---- Outputs

  pure def frame(kind: str, id: str): Out = { kind: kind, id: id, n: 0, stopped: false }
  pure def plain(kind: str): Out = frame(kind, "")
  pure def infoFrame(id: str, n: int): Out = { kind: "info", id: id, n: n, stopped: false }
  pure def goKind(mode: str): str =
    if (mode == "normal") "go" else if (mode == "ponder") "go ponder" else "go infinite"
  pure def startFrames(search: Search): List[Out] =
    [frame("position", search.id), plain(goKind(search.mode)), frame("searchStarted", search.id)]

  def started(search: Search): bool = search.id != ""
  pure def withoutPending: int -> int = CANDIDATES.mapBy(_ => 0)

  def same: Next = {
    phase: phase, inGame: inGame, current: current, queued: queued,
    pending: pending, sentAt: sentAt, out: [],
  }
  def says(kind: str, id: str): Next = { ...same, out: [frame(kind, id)] }
  def closing(frames: List[Out]): Next = {
    ...same, phase: Closed, current: NONE, queued: NONE, pending: withoutPending,
    out: frames.append(plain("close")),
  }
  def starting(search: Search, before: List[Out]): Next = {
    ...same, current: search, queued: NONE, pending: withoutPending,
    sentAt: CANDIDATES.mapBy(_ => NEVER), out: before.concat(startFrames(search)),
  }

  // Info frames of the candidates that match, in candidate order.
  def flushed(matches: int => bool): List[Out] =
    [1, 2].foldl([], (acc, c) =>
      if (pending.get(c) != 0 and matches(c)) acc.append(infoFrame(current.id, pending.get(c)))
      else acc)

  // ---- Bookkeeping shared by all actions

  pure def frames(outs: List[Out], keep: Out => bool): int = outs.select(keep).length()
  pure def isEnd(o: Out): bool = and {
    o.id != "",
    Set("bestmove", "error superseded", "error engineExited", "error protocol").contains(o.kind),
  }
  // The highest info number of a candidate shown in `outs`; numbers are even for candidate 2.
  pure def candidateOf(n: int): int = if (n % 2 == 0) 2 else 1
  pure def lastShown(outs: List[Out], c: int, before: int): int =
    outs.foldl(before, (acc, o) =>
      if (o.kind == "info" and candidateOf(o.n) == c) o.n else acc)
  pure def goesBack(outs: List[Out], c: int, before: int): bool =
    outs.foldl({ last: before, bad: false }, (acc, o) =>
      if (o.kind == "info" and candidateOf(o.n) == c)
        { last: o.n, bad: acc.bad or o.n <= acc.last }
      else acc).bad

  action apply(result: Next, why: str): bool = all {
    phase' = if (phase == Closed) Closed else result.phase,
    inGame' = if (phase == Closed) inGame else result.inGame,
    current' = if (phase == Closed) current else result.current,
    queued' = if (phase == Closed) queued else result.queued,
    pending' = if (phase == Closed) pending else result.pending,
    sentAt' = if (phase == Closed) sentAt else result.sentAt,
    val outs = if (phase == Closed) [] else result.out
    all {
      out' = outs,
      closedBefore' = (phase == Closed),
      closedBy' = if (phase != Closed and result.phase == Closed) why else closedBy,
      goes' = goes + frames(outs, o => Set("go", "go ponder", "go infinite").contains(o.kind))
        - frames(outs, o => isEnd(o) and o.id == current.id),
      ends' = ends.keys().mapBy(id => ends.get(id) + frames(outs, o => isEnd(o) and o.id == id)),
      shown' = CANDIDATES.mapBy(c => lastShown(outs, c, shown.get(c))),
      reordered' = CANDIDATES.exists(c => goesBack(outs, c, shown.get(c))),
    },
  }
  // For actions that neither print an engine line, accept a search nor move the clock.
  action quiet: bool = all {
    deadline' = deadline, now' = now, usedIds' = usedIds, lines' = lines, newest' = newest,
  }

  action reset: bool = all {
    phase' = Fresh, deadline' = 0, now' = 0, inGame' = false, current' = NONE, queued' = NONE,
    usedIds' = Set(), pending' = withoutPending, sentAt' = CANDIDATES.mapBy(_ => NEVER),
    lines' = 0, out' = [], closedBefore' = false, goes' = 0, ends' = IDS.mapBy(_ => 0),
    closedBy' = "", newest' = withoutPending, shown' = withoutPending, reordered' = false,
  }

  // ---- Client requests

  def idle: bool = phase == Ready and not(started(current)) and not(started(queued))

  // isready followed by a deadline.
  action isready(result: Next, accepted: bool): bool = all {
    apply(result, ""),
    deadline' = if (accepted) now + READY_TIMEOUT else deadline,
    now' = now, usedIds' = usedIds, lines' = lines, newest' = newest,
  }

  action prepare: bool = all {
    apply(if (phase == Fresh) { ...same, phase: WaitUsiOk, out: [plain("usi")] }
      else says("error invalidRequest", ""), ""),
    deadline' = if (phase == Fresh) now + HANDSHAKE_TIMEOUT else deadline,
    now' = now, usedIds' = usedIds, lines' = lines, newest' = newest,
  }

  // `choice`: an allowed value, a value out of range, or an option that is not client-settable.
  action setOptions(choice: str): bool = isready(
    if (not(idle)) says("error notReady", "")
    else if (choice == "allowed")
      { ...same, phase: WaitReadyOk("ready"), out: [plain("setoption MultiPV"), plain("isready")] }
    else if (choice == "range") says("error invalidRequest", "")
    else says("error optionNotAllowed", ""),
    idle and choice == "allowed")

  action newGame: bool = isready(
    if (idle) { ...same, phase: WaitReadyOk("newGame"), out: [plain("isready")] }
    else says("error notReady", ""),
    idle)

  action go(id: str, mode: str): bool = {
    val search = { id: id, mode: mode, stopped: false }
    val fresh = phase == Ready and inGame and not(usedIds.contains(id))
    all {
      apply(
        if (phase != Ready or not(inGame)) says("error notReady", id)
        else if (usedIds.contains(id)) says("error invalidRequest", id)
        else if (not(started(current))) starting(search, [])
        else {
          val replaced = if (started(queued)) [frame("error superseded", queued.id)] else []
          val stopping = if (current.stopped) [] else [plain("stop")]
          { ...same, queued: search, current: { ...current, stopped: true },
            out: replaced.concat(stopping) }
        }, ""),
      usedIds' = if (fresh) usedIds.union(Set(id)) else usedIds,
      deadline' = deadline, now' = now, lines' = lines,
      newest' = if (fresh and not(started(current))) shown else newest,
    }
  }

  // Refused without using up the searchID.
  action goPonderWithoutMove(id: str): bool = all {
    apply(says(if (phase == Ready and inGame) "error invalidRequest" else "error notReady", id), ""),
    quiet,
  }

  action stop(id: str): bool = all {
    apply(
      if (started(queued) and queued.id == id)
        { ...same, queued: NONE, out: [frame("error superseded", id)] }
      else if (started(current) and current.id == id)
        { ...same, current: { ...current, stopped: true },
          out: if (current.stopped) [] else [plain("stop")] }
      else says("error unknownSearch", id), ""),
    quiet,
  }

  action ponderhit(id: str): bool = all {
    apply(
      if (started(current) and current.id == id and current.mode == "ponder" and not(current.stopped))
        { ...same, current: { ...current, mode: "normal" }, out: [plain("ponderhit")] }
      else says("error unknownSearch", id), ""),
    quiet,
  }

  action gameover: bool = all {
    apply(if (idle and inGame) { ...same, inGame: false, out: [plain("gameover")] }
      else says("error notReady", ""), ""),
    quiet,
  }

  // A frame that fails validation (searchID with a line break).
  action malformedRequest: bool = all { apply(says("error invalidRequest", ""), ""), quiet }

  action quit: bool = all { apply(closing([]), "client"), quiet }

  action leaseExpires: bool = all { apply(closing([plain("error leaseExpired")]), "client"), quiet }

  // ---- Engine output

  action usiok: bool = {
    val awaited = phase == WaitUsiOk
    isready(
      if (awaited)
        { ...same, phase: WaitReadyOk("ready"), out: [plain("setoption Threads"), plain("isready")] }
      else same,
      awaited)
  }

  action readyok: bool = all {
    apply(match phase {
      | WaitReadyOk(after) =>
        if (after == "newGame")
          { ...same, phase: Ready, inGame: true, out: [plain("usinewgame"), plain("gameStarted")] }
        else { ...same, phase: Ready, out: [plain("ready")] }
      | _ => same
    }, ""),
    quiet,
  }

  // Before stop or ponderhit a ponder or infinite search cannot end: such a bestmove is ignored.
  def bestmoveCounts: bool = started(current) and (current.stopped or current.mode == "normal")

  action bestmove: bool = all {
    apply(
      if (not(bestmoveCounts)) same
      else {
        val finished = flushed(_ => true).append(
          { kind: "bestmove", id: current.id, n: lines + 1, stopped: current.stopped })
        if (started(queued)) starting(queued, finished)
        else { ...same, current: NONE, pending: withoutPending, out: finished }
      }, ""),
    lines' = lines + 1,
    deadline' = deadline, now' = now, usedIds' = usedIds, newest' = newest,
  }

  // An answer that is no move ends the session: the engine's state is unknown.
  action malformedBestmove: bool = all {
    apply(closing([frame("error protocol", current.id)].concat(
      if (started(queued)) [frame("error superseded", queued.id)] else [])), "engine"),
    quiet,
  }

  action engineExit: bool = all {
    apply(closing(
      (if (started(current)) [frame("error engineExited", current.id)] else [])
        .concat(if (started(queued)) [frame("error superseded", queued.id)] else [])
        .append(plain("error engineExited"))), "engine"),
    quiet,
  }

  action info(candidate: int): bool = {
    // The next number whose parity names the candidate.
    val n = if (candidateOf(lines + 1) == candidate) lines + 1 else lines + 2
    val due = now - sentAt.get(candidate) >= INFO_INTERVAL
    all {
      apply(
        if (not(started(current))) same
        else if (due) { ...same, pending: pending.set(candidate, 0), sentAt: sentAt.set(candidate, now),
          out: [infoFrame(current.id, n)] }
        else { ...same, pending: pending.set(candidate, n) }, ""),
      lines' = n,
      newest' = if (started(current)) newest.set(candidate, n) else newest,
      deadline' = deadline, now' = now, usedIds' = usedIds,
    }
  }

  // Diagnostic text is never thinned.
  action infoString: bool = all {
    apply(if (started(current)) says("info string", current.id) else same, ""),
    quiet,
  }

  // ---- Time. The driver ticks after some time has passed; lines can arrive in between.

  action wait: bool = all {
    apply(same, ""),
    now' = now + 1,
    deadline' = deadline, usedIds' = usedIds, lines' = lines, newest' = newest,
  }

  def handshaking: bool = match phase {
    | WaitUsiOk => true
    | WaitReadyOk(_) => true
    | _ => false
  }

  action tick: bool = all {
    apply(
      if (handshaking and now >= deadline) closing([plain("error timeout")])
      else {
        val due = CANDIDATES.filter(c => pending.get(c) != 0 and now - sentAt.get(c) >= INFO_INTERVAL)
        { ...same,
          pending: CANDIDATES.mapBy(c => if (due.contains(c)) 0 else pending.get(c)),
          sentAt: CANDIDATES.mapBy(c => if (due.contains(c)) now else sentAt.get(c)),
          out: flushed(c => due.contains(c)) }
      }, "timeout"),
    quiet,
  }

  // ---- Steps

  action init: bool = reset

  // A closed session is replaced by a new connection with a new `UsiSession`.
  action reconnect: bool = all { phase == Closed, reset }

  action step: bool = {
    nondet id = IDS.oneOf()
    nondet target = IDS.oneOf()
    nondet mode = MODES.oneOf()
    nondet candidate = CANDIDATES.oneOf()
    nondet choice = Set("allowed", "range", "unlisted").oneOf()
    any {
      prepare, setOptions(choice), newGame, go(id, mode), goPonderWithoutMove(id), stop(target),
      ponderhit(target), gameover, malformedRequest, quit, leaseExpires, usiok, readyok, bestmove,
      malformedBestmove, engineExit, info(candidate), infoString, wait, tick, reconnect,
    }
  }

  def outstanding: Set[str] = Set(current.id, queued.id).filter(id => id != "")

  // Same actions as `step`, weighted so that traces reach searches quickly: requests that are
  // refused and events that end the session are rare, and searchIDs are mostly the relevant ones.
  action replayStep: bool = {
    nondet dice = 1.to(40).oneOf()
    if (dice <= 2) any { quit, leaseExpires, malformedBestmove, engineExit }
    else if (dice <= 4) {
      nondet id = IDS.oneOf()
      nondet target = IDS.oneOf()
      nondet mode = MODES.oneOf()
      nondet choice = Set("allowed", "range", "unlisted").oneOf()
      any {
        prepare, setOptions(choice), newGame, go(id, mode), goPonderWithoutMove(id), stop(target),
        ponderhit(target), gameover, malformedRequest, usiok, readyok,
      }
    }
    else if (phase == Closed) any { reconnect }
    else if (phase == Fresh) any { prepare }
    else if (handshaking) any { usiok, readyok, readyok, readyok, wait, tick }
    else if (not(inGame)) {
      nondet choice = Set("allowed", "range", "unlisted").oneOf()
      any { newGame, newGame, setOptions(choice) }
    }
    else if (not(started(current))) {
      nondet id = IDS.exclude(usedIds).oneOf()
      nondet mode = MODES.oneOf()
      nondet candidate = CANDIDATES.oneOf()
      nondet choice = Set("allowed", "range", "unlisted").oneOf()
      any {
        go(id, mode), go(id, mode), go(id, mode), goPonderWithoutMove(id), gameover, bestmove,
        info(candidate), setOptions(choice), newGame,
      }
    }
    else {
      nondet id = IDS.exclude(usedIds).oneOf()
      nondet target = outstanding.oneOf()
      nondet mode = MODES.oneOf()
      nondet candidate = CANDIDATES.oneOf()
      any {
        go(id, mode), stop(target), ponderhit(target), bestmove, bestmove,
        info(candidate), info(candidate), infoString, wait, tick,
      }
    }
  }

  // ---- Safety (header of src/usi.rs, docs/api.md)

  def kinds: Set[str] = out.indices().map(i => out[i].kind)
  def sends: Set[str] = kinds.intersect(Set("usi", "isready", "setoption Threads",
    "setoption MultiPV", "usinewgame", "position", "go", "go ponder", "go infinite", "stop",
    "ponderhit", "gameover"))

  val oneGoOutstanding: bool =
    and { goes >= 0, goes <= 1, phase != Closed implies goes == (if (started(current)) 1 else 0) }
  val onlyHandshakeBeforeReady: bool = handshaking implies
    sends.subseteq(Set("usi", "isready", "setoption Threads", "setoption MultiPV"))
  val noOptionWhileSearching: bool =
    started(current) implies not(kinds.contains("setoption MultiPV"))
  val nothingAfterClose: bool = closedBefore implies out == []
  val queueNeedsAStoppedSearch: bool = started(queued) implies started(current) and current.stopped
  // A search the server accepted has one final frame, also when the engine fails. Only the
  // client leaving ends a session without it.
  val oneEndPerSearch: bool = usedIds.forall(id =>
    if (outstanding.contains(id)) ends.get(id) == 0
    else if (closedBy == "client") ends.get(id) <= 1
    else ends.get(id) == 1)
  val noEndForRefusedSearch: bool = IDS.exclude(usedIds).forall(id => ends.get(id) == 0)
  // Thinning may drop a line only when a newer one of the same candidate replaces it.
  val newestInfoIsShown: bool = and {
    not(reordered),
    kinds.contains("bestmove") implies CANDIDATES.forall(c => shown.get(c) == newest.get(c)),
  }

  val safety: bool = and {
    oneGoOutstanding, onlyHandshakeBeforeReady, noOptionWhileSearching, nothingAfterClose,
    queueNeedsAStoppedSearch, oneEndPerSearch, noEndForRefusedSearch, newestInfoIsShown,
  }

  // ---- Scenarios

  run inGameTest = init.then(prepare).then(usiok).then(readyok).then(newGame).then(readyok)

  run switchWhileSearchingTest = inGameTest
    .then(go("a", "analysis")).then(go("b", "normal")).then(go("c", "normal"))
    .expect(ends.get("b") == 1 and out == [frame("error superseded", "b")])
    .then(bestmove).expect(current.id == "c" and ends.get("a") == 1 and safety)

  run malformedBestmoveEndsQueuedSearchTest = inGameTest
    .then(go("a", "analysis")).then(go("b", "normal")).then(malformedBestmove)
    .expect(ends.get("a") == 1 and ends.get("b") == 1 and safety)
}
