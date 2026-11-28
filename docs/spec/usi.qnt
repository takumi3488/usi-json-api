// USI 将棋 GUI の Phase 1 提案モデル。
// USI セッション（起動・handshake・設定・対局開始・探索・ponder・停止・異常終了）と、
// 対局（先手/後手、人間/エンジン、持ち時間・秒読み・終局）を小さな有限選択で表す。
// 環境の選択（engine の id/option/info/bestmove/crash、時計の経過）は nondet。
// 探索は常に 1 件だけ。positionId は局面の版番号であり、特に ponder miss の予測局面と
// 実局面を区別する。検討中の PV/eval は positionId が一致する場合だけ表示する。
// engine crash 中の対局は中断（EngineCrashAbort）とする。再起動は NotStarted に戻る。
module usi {
  pure val MAIN_INIT = 1
  pure val BYOYOMI_TICKS = 2
  pure val INFO_EVALS = Set(-1, 0, 1)
  pure val META_MESSAGES = Set("id", "option")

  type Session = NotStarted | WaitUsiOk | Configuring | WaitReadyOk | Ready
    | Thinking | Pondering | Analyzing | Stopping | Crashed | Quit
  type GameStatus = Setup | Playing | Ended
  type Side = Sente | Gote
  type Player = Human | Engine
  type SearchMode = NoSearch | Normal | Ponder | Analysis
  type Bestmove = Move | Resign | Win
  type GameResult = NoResult | ResignSente | ResignGote | TimeoutSente | TimeoutGote
    | MateSente | MateGote | DeclaredWinSente | DeclaredWinGote | EngineCrashAbort | UserAbort

  type State = {
    session: Session,
    game: GameStatus,
    gameResult: GameResult,
    gameoverPending: bool,
    sentePlayer: Player,
    gotePlayer: Player,
    side: Side,
    ply: int,
    positionId: int,
    senteMain: int,
    goteMain: int,
    senteByo: int,
    goteByo: int,
    prepared: bool,
    readyAcknowledged: bool,
    metaCount: int,
    readyOkCount: int,
    searchMode: SearchMode,
    ponderOffered: bool,
    outstanding: bool,
    goIssued: int,
    resolvedSearches: int,
    acceptedBestmoves: int,
    discardedBestmoves: int,
    searchPositionId: int,
    discardPending: bool,
    restartPending: bool,
    restartMode: SearchMode,
    displayedInfo: bool,
    displayedInfoPositionId: int,
    sendCount: int,
    lastSent: str,
    sendAfterTerminal: bool,
    positionBeforeReady: bool,
    setoptionWhileSearching: bool,
    acceptedBestmoveStale: bool,
    ignoredBestmove: bool,
    event: str
  }
  var s: State

  pure def otherSide(side: Side): Side = if (side == Sente) Gote else Sente
  pure def playerAt(x: State, side: Side): Player =
    if (side == Sente) x.sentePlayer else x.gotePlayer
  pure def hasEnginePlayer(x: State): bool =
    x.sentePlayer == Engine or x.gotePlayer == Engine
  pure def isSearching(x: State): bool =
    x.session == Thinking or x.session == Pondering or x.session == Analyzing or x.session == Stopping
  pure def isTerminalSession(x: State): bool = x.session == Crashed or x.session == Quit
  pure def shouldDiscardBestmove(x: State): bool =
    x.discardPending or x.searchMode == Analysis or x.searchPositionId != x.positionId
      or x.game == Ended

  // GUI が送った message を記録。terminal 状態からの送信が将来追加された場合に invariant で検出する。
  pure def markSent(x: State, message: str): State = {
    ...x,
    lastSent: message,
    sendCount: x.sendCount + 1,
    sendAfterTerminal: x.sendAfterTerminal or isTerminalSession(x)
  }

  pure val initState: State = {
    session: NotStarted,
    game: Setup,
    gameResult: NoResult,
    gameoverPending: false,
    sentePlayer: Human,
    gotePlayer: Engine,
    side: Sente,
    ply: 0,
    positionId: 0,
    senteMain: MAIN_INIT,
    goteMain: MAIN_INIT,
    senteByo: BYOYOMI_TICKS,
    goteByo: BYOYOMI_TICKS,
    prepared: false,
    readyAcknowledged: false,
    metaCount: 0,
    readyOkCount: 0,
    searchMode: NoSearch,
    ponderOffered: false,
    outstanding: false,
    goIssued: 0,
    resolvedSearches: 0,
    acceptedBestmoves: 0,
    discardedBestmoves: 0,
    searchPositionId: 0,
    discardPending: false,
    restartPending: false,
    restartMode: NoSearch,
    displayedInfo: false,
    displayedInfoPositionId: 0,
    sendCount: 0,
    lastSent: "none",
    sendAfterTerminal: false,
    positionBeforeReady: false,
    setoptionWhileSearching: false,
    acceptedBestmoveStale: false,
    ignoredBestmove: false,
    event: "init"
  }
  action init = s' = initState

  // ---- USI handshake / 設定 ----
  action guiUsi = all {
    s.session == NotStarted,
    s' = { ...markSent(s, "usi"), session: WaitUsiOk, readyAcknowledged: false,
      metaCount: 0, event: "usi" }
  }

  // engine は usiok より前に id / option を 0〜2 件出せる（小さな有限モデル）。
  action engineMetaWith(kind: str): bool = all {
    s.session == WaitUsiOk,
    s.metaCount < 2,
    META_MESSAGES.contains(kind),
    s' = { ...s, metaCount: s.metaCount + 1, event: kind }
  }
  action engineMeta = nondet kind = META_MESSAGES.oneOf() engineMetaWith(kind)

  action engineUsiOk = all {
    s.session == WaitUsiOk,
    s' = { ...s, session: Configuring, event: "usiok" }
  }

  // setoption は設定中または idle-ready のみ。ready 中に変更した場合は再度 isready が必要。
  action guiSetOption = all {
    s.session == Configuring or s.session == Ready,
    s.game != Playing,
    not(s.outstanding),
    s' = { ...markSent(s, "setoption"),
      readyAcknowledged: if (s.session == Ready) false else s.readyAcknowledged,
      setoptionWhileSearching: s.setoptionWhileSearching or s.outstanding,
      event: "setoption" }
  }
  action guiIsReady = all {
    (s.session == Configuring or s.session == Ready),
    not(s.outstanding),
    s' = { ...markSent(s, "isready"), session: WaitReadyOk,
      readyAcknowledged: false, event: "isready" }
  }
  action engineReadyOk = all {
    s.session == WaitReadyOk,
    s' = { ...s, session: Ready, readyAcknowledged: true,
      readyOkCount: s.readyOkCount + 1, event: "readyok" }
  }

  // usinewgame は readyok 後に送る。探索開始は position + go を 1 操作として表す。
  action guiNewGame = all {
    s.session == Ready,
    s.readyAcknowledged,
    not(s.outstanding),
    s.game != Playing,
    not(s.gameoverPending),
    s' = { ...markSent(s, "usinewgame"), prepared: true, event: "usinewgame" }
  }

  pure def canGo(x: State, mode: SearchMode): bool = {
    x.session == Ready and x.readyAcknowledged and x.prepared and not(x.outstanding)
      and (not(x.restartPending) or x.restartMode == mode) and (
        (mode == Normal and x.game == Playing and playerAt(x, x.side) == Engine)
        or (mode == Ponder and x.game == Playing and playerAt(x, x.side) == Human
          and x.ponderOffered)
        or (mode == Analysis and x.game != Playing and not(x.gameoverPending))
      )
  }
  action sendGoWith(mode: SearchMode): bool = all {
    mode != NoSearch,
    canGo(s, mode),
    s' = { ...markSent(s, "position+go"),
      session: if (mode == Normal) Thinking else if (mode == Ponder) Pondering else Analyzing,
      searchMode: mode,
      ponderOffered: false,
      outstanding: true,
      goIssued: s.goIssued + 1,
      searchPositionId: if (mode == Ponder) s.positionId + 1 else s.positionId,
      discardPending: false,
      positionBeforeReady: s.positionBeforeReady or not(s.readyAcknowledged),
      restartPending: false,
      restartMode: NoSearch,
      displayedInfo: false,
      event: if (mode == Normal) "go" else if (mode == Ponder) "goPonder" else "goInfinite"
    }
  }
  action sendGo = nondet mode = Set(Normal, Ponder, Analysis).oneOf() sendGoWith(mode)
  action restartPendingSearch = all {
    s.session == Ready,
    s.restartPending,
    sendGoWith(s.restartMode)
  }

  // ---- 探索中の GUI 操作 ----
  action ponderHit = all {
    s.session == Pondering,
    s.outstanding,
    s' = { ...markSent(s, "ponderhit"), session: Thinking, searchMode: Normal,
      side: otherSide(s.side), ply: s.ply + 1, positionId: s.positionId + 1,
      senteByo: if (s.side == Sente) BYOYOMI_TICKS else s.senteByo,
      goteByo: if (s.side == Gote) BYOYOMI_TICKS else s.goteByo,
      event: "ponderhit" }
  }

  // 通常 stop は bestmove を最終手として受け入れる。ponder / analysis の bestmove は捨てる。
  action guiStop = all {
    s.session == Thinking or s.session == Pondering or s.session == Analyzing,
    s.outstanding,
    s' = { ...markSent(s, "stop"), session: Stopping,
      discardPending: s.searchMode == Ponder or s.searchMode == Analysis,
      event: "stop" }
  }

  // ponder miss: 相手の着手を反映した別 positionId に移り、旧探索の bestmove を必ず捨ててから再探索。
  action ponderMiss = all {
    s.session == Pondering,
    s.outstanding,
    s' = { ...markSent(s, "stop"), session: Stopping,
      side: otherSide(s.side), ply: s.ply + 1, positionId: s.positionId + 2,
      senteByo: if (s.side == Sente) BYOYOMI_TICKS else s.senteByo,
      goteByo: if (s.side == Gote) BYOYOMI_TICKS else s.goteByo,
      discardPending: true, restartPending: true, restartMode: Normal,
      displayedInfo: false, event: "ponderMiss" }
  }

  // 検討中の stop の後でも、bestmove を待っている間にユーザーが局面を変えられる。
  // Analyzing からの直接変更では stop を送り、Stopping なら重ねて送らない。
  action analysisPositionChange = all {
    (s.session == Analyzing or (s.session == Stopping and s.searchMode == Analysis)),
    s.outstanding,
    s' = if (s.session == Analyzing)
      { ...markSent(s, "stop"), session: Stopping, positionId: s.positionId + 1,
        discardPending: true, restartPending: true, restartMode: Analysis,
        displayedInfo: false, event: "analysisPositionChange" }
      else
      { ...s, positionId: s.positionId + 1,
        discardPending: true, restartPending: true, restartMode: Analysis,
        displayedInfo: false, event: "analysisPositionChange" }
  }

  // ---- engine の非決定的応答 ----
  action engineInfoWith(eval: int): bool = all {
    isSearching(s),
    s.outstanding,
    not(s.discardPending),
    INFO_EVALS.contains(eval),
    s' = { ...s,
      displayedInfo: if (s.searchPositionId == s.positionId) true else s.displayedInfo,
      displayedInfoPositionId: if (s.searchPositionId == s.positionId)
        s.searchPositionId else s.displayedInfoPositionId,
      event: "info" }
  }
  action engineInfo = nondet eval = INFO_EVALS.oneOf() engineInfoWith(eval)

  pure def resultForResign(side: Side): GameResult =
    if (side == Sente) ResignSente else ResignGote
  pure def resultForWin(side: Side): GameResult =
    if (side == Sente) DeclaredWinSente else DeclaredWinGote
  pure def timeoutResult(side: Side): GameResult =
    if (side == Sente) TimeoutSente else TimeoutGote
  pure def mateResult(winner: Side): GameResult =
    if (winner == Sente) MateSente else MateGote

  // 停止・ponderhit より早い bestmove は異常。探索枠を解放せず、停止応答または切断を待つ。
  action engineBestmoveWithOffer(kind: Bestmove, offer: bool): bool = all {
    if (not(s.outstanding) or s.session == Pondering or s.session == Analyzing)
      all {
        not(s.session == NotStarted or s.session == Crashed or s.session == Quit),
        s' = { ...s, ignoredBestmove: true, event: "bestmoveIgnored" }
      }
    else if (shouldDiscardBestmove(s))
      s' = { ...s, session: Ready, searchMode: NoSearch, outstanding: false,
        resolvedSearches: s.resolvedSearches + 1,
        discardedBestmoves: s.discardedBestmoves + 1,
        discardPending: false, displayedInfo: false,
        event: "bestmoveDiscarded" }
    else
      s' = { ...s,
        session: Ready, searchMode: NoSearch, outstanding: false,
        ponderOffered: kind == Move and offer and playerAt(s, otherSide(s.side)) == Human,
        resolvedSearches: s.resolvedSearches + 1,
        acceptedBestmoves: s.acceptedBestmoves + 1,
        discardPending: false, restartPending: false,
        displayedInfo: false,
        acceptedBestmoveStale: s.acceptedBestmoveStale or (s.searchPositionId != s.positionId),
        game: if (kind == Resign or kind == Win) Ended else s.game,
        gameoverPending: kind != Move,
        gameResult: if (kind == Resign) resultForResign(s.side)
          else if (kind == Win) resultForWin(s.side) else s.gameResult,
        side: if (kind == Move) otherSide(s.side) else s.side,
        ply: if (kind == Move) s.ply + 1 else s.ply,
        positionId: if (kind == Move) s.positionId + 1 else s.positionId,
        senteByo: if (kind == Move and s.side == Sente) BYOYOMI_TICKS else s.senteByo,
        goteByo: if (kind == Move and s.side == Gote) BYOYOMI_TICKS else s.goteByo,
        event: if (kind == Move) "bestmove" else if (kind == Resign) "bestmoveResign" else "bestmoveWin"
      }
  }
  action engineBestmoveWith(kind: Bestmove): bool = engineBestmoveWithOffer(kind, false)
  action engineBestmove = nondet kind = Set(Move, Resign, Win).oneOf()
    nondet offer = Set(false, true).oneOf() engineBestmoveWithOffer(kind, offer)

  // ---- 対局 / 時計 ----
  action startGameWith(sente: Player, gote: Player, first: Side): bool = all {
    s.game == Setup,
    not(s.outstanding),
    (sente == Human and gote == Human) or
      (s.session == Ready and s.readyAcknowledged and s.prepared),
    s' = { ...s, game: Playing, gameResult: NoResult,
      sentePlayer: sente, gotePlayer: gote, side: first,
      restartPending: false, restartMode: NoSearch, displayedInfo: false,
      event: "startGame" }
  }
  action startGame = nondet sente = Set(Human, Engine).oneOf()
    nondet gote = Set(Human, Engine).oneOf()
    nondet first = Set(Sente, Gote).oneOf() startGameWith(sente, gote, first)

  // 人間の着手は人間番かつ engine 探索がないときだけ。着手ごとに本人の秒読みを戻す。
  action humanMove = all {
    s.game == Playing,
    playerAt(s, s.side) == Human,
    not(s.outstanding),
    s' = { ...s, side: otherSide(s.side), ply: s.ply + 1,
      positionId: s.positionId + 1,
      senteByo: if (s.side == Sente) BYOYOMI_TICKS else s.senteByo,
      goteByo: if (s.side == Gote) BYOYOMI_TICKS else s.goteByo,
      displayedInfo: false, event: "humanMove" }
  }

  // 終局時、未停止の探索だけに stop を送る。旧 bestmove は受け取っても適用しない。
  pure def endGame(x: State, result: GameResult, event: str): State = {
    ...(if (x.outstanding and x.session != Stopping) markSent(x, "stop") else x),
    game: Ended, gameResult: result, event: event, ponderOffered: false,
    gameoverPending: result != UserAbort and hasEnginePlayer(x),
    session: if (x.outstanding) Stopping else x.session,
    discardPending: x.outstanding, restartPending: false, displayedInfo: false
  }

  // 主時間を先に消費し、その後に小さな有限秒読みを消費する。最後の秒読み tick で時間切れ。
  action clockTick = all {
    s.game == Playing,
    s' = if (s.side == Sente)
      if (s.senteMain > 0)
        { ...s, senteMain: s.senteMain - 1, event: "clockTick" }
      else if (s.senteByo > 1)
        { ...s, senteByo: s.senteByo - 1, event: "clockTick" }
      else
        endGame({ ...s, senteByo: 0 }, TimeoutSente, "timeout")
    else if (s.goteMain > 0)
      { ...s, goteMain: s.goteMain - 1, event: "clockTick" }
    else if (s.goteByo > 1)
      { ...s, goteByo: s.goteByo - 1, event: "clockTick" }
    else
      endGame({ ...s, goteByo: 0 }, TimeoutGote, "timeout")
  }

  action endByCheckmateWith(winner: Side): bool = all {
    s.game == Playing,
    s' = endGame(s, mateResult(winner), "checkmate")
  }
  action endByCheckmate = nondet winner = Set(Sente, Gote).oneOf() endByCheckmateWith(winner)

  action humanResign = all {
    s.game == Playing,
    playerAt(s, s.side) == Human,
    s' = endGame(s, resultForResign(s.side), "humanResign")
  }

  action userAbort = all {
    s.game == Playing,
    s' = endGame(s, UserAbort, "userAbort")
  }

  // abnormal EOF/crash は起動後の任意時点で起きる。進行中の探索を解放し、対局中なら中断する。
  action engineCrash = all {
    s.session != NotStarted,
    s.session != Crashed,
    s.session != Quit,
    s' = { ...s,
      session: Crashed,
      game: if (s.game == Playing and hasEnginePlayer(s)) Ended else s.game,
      gameResult: if (s.game == Playing and hasEnginePlayer(s)) EngineCrashAbort else s.gameResult,
      gameoverPending: false,
      resolvedSearches: if (s.outstanding) s.resolvedSearches + 1 else s.resolvedSearches,
      outstanding: false, searchMode: NoSearch, discardPending: false, ponderOffered: false,
      restartPending: false, displayedInfo: false, event: "engineCrash" }
  }
  action restartEngine = all {
    s.session == Crashed,
    s' = { ...s, session: NotStarted, prepared: false, readyAcknowledged: false,
      searchMode: NoSearch, outstanding: false, discardPending: false,
      restartPending: false, displayedInfo: false, event: "restart" }
  }

  // 終局通知と quit も USI GUI message。terminal になった後は送信 action が成立しない。
  action guiGameover = all {
    s.session == Ready,
    s.gameoverPending,
    not(s.outstanding),
    s' = { ...markSent(s, "gameover"), gameoverPending: false, prepared: false,
      readyAcknowledged: false, event: "gameover" }
  }
  action guiQuit = all {
    s.session != NotStarted,
    s.session != Crashed,
    s.session != Quit,
    s.game != Playing or not(hasEnginePlayer(s)),
    s' = { ...markSent(s, "quit"), session: Quit,
      gameoverPending: false,
      resolvedSearches: if (s.outstanding) s.resolvedSearches + 1 else s.resolvedSearches,
      outstanding: false, searchMode: NoSearch, discardPending: false, ponderOffered: false,
      restartPending: false, displayedInfo: false, event: "quit" }
  }

  action step = any {
    guiUsi, engineMeta, engineUsiOk, guiSetOption, guiIsReady, engineReadyOk,
    guiNewGame, sendGo, restartPendingSearch, ponderHit, guiStop, ponderMiss,
    analysisPositionChange, engineInfo, engineBestmove, startGame, humanMove,
    clockTick, endByCheckmate, humanResign, userAbort, engineCrash, restartEngine,
    guiGameover, guiQuit
  }

  // ---- Safety invariants ----
  val searchAccounting = s.goIssued == s.resolvedSearches + (if (s.outstanding) 1 else 0)
  val atMostOneSearch = s.outstanding == isSearching(s)
  val everyAcceptedBestmoveHasGo = s.acceptedBestmoves <= s.goIssued
    and s.acceptedBestmoves + s.discardedBestmoves <= s.resolvedSearches
  val noPositionGoBeforeReadyok = not(s.positionBeforeReady)
    and (not(s.outstanding) or s.readyAcknowledged)
    and (s.goIssued == 0 or s.readyOkCount > 0)
  val noStaleBestmoveAccepted = not(s.acceptedBestmoveStale)
  val setoptionOnlyWhileIdle = not(s.setoptionWhileSearching)
  val noMessageAfterCrashOrQuit = not(s.sendAfterTerminal)
  val displayedPvBelongsToCurrentPosition =
    not(s.displayedInfo) or s.displayedInfoPositionId == s.positionId
  val searchModeConsistent =
    (s.outstanding and s.searchMode != NoSearch) or (not(s.outstanding) and s.searchMode == NoSearch)
  val gameResultConsistent = (s.game == Ended) == (s.gameResult != NoResult)
  val gameoverPendingConsistent = not(s.gameoverPending)
    or (s.game == Ended and hasEnginePlayer(s) and not(isTerminalSession(s))
      and s.gameResult != UserAbort and s.gameResult != EngineCrashAbort)
  val clocksBounded = s.senteMain >= 0 and s.senteMain <= MAIN_INIT
    and s.goteMain >= 0 and s.goteMain <= MAIN_INIT
    and s.senteByo >= 0 and s.senteByo <= BYOYOMI_TICKS
    and s.goteByo >= 0 and s.goteByo <= BYOYOMI_TICKS
  val combinedInvariant = and {
    searchAccounting,
    atMostOneSearch,
    everyAcceptedBestmoveHasGo,
    noPositionGoBeforeReadyok,
    noStaleBestmoveAccepted,
    setoptionOnlyWhileIdle,
    noMessageAfterCrashOrQuit,
    displayedPvBelongsToCurrentPosition,
    searchModeConsistent,
    gameResultConsistent,
    gameoverPendingConsistent,
    clocksBounded
  }

  action readySession = guiUsi.then(engineUsiOk).then(guiIsReady)
    .then(engineReadyOk).then(guiNewGame)

  // ---- run tests ----
  run normalHandshakeOneMoveTest =
    init.then(guiUsi).then(engineMetaWith("id")).then(engineMetaWith("option"))
      .then(engineUsiOk).then(guiSetOption).then(guiIsReady).then(engineReadyOk)
      .then(guiNewGame).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(engineInfoWith(0))
      .then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.game == Playing),
        assert(s.goIssued == 1), assert(s.acceptedBestmoves == 1),
        assert(s.resolvedSearches == 1), assert(s.ply == 1), assert(s.side == Gote), s' = s })

  run ponderHitTest =
    init.then(readySession).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(engineBestmoveWithOffer(Move, true))
      .then(sendGoWith(Ponder)).then(ponderHit).then(engineInfoWith(1))
      .then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.acceptedBestmoves == 2),
        assert(s.positionId == 3), assert(s.side == Gote), assert(not(s.displayedInfo)), s' = s })

  run ponderMissDiscardsBestmoveTest =
    init.then(readySession).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(engineBestmoveWithOffer(Move, true))
      .then(sendGoWith(Ponder)).then(ponderMiss).then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.discardedBestmoves == 1),
        assert(s.acceptedBestmoves == 1), assert(s.ply == 2),
        assert(s.positionId == 3), assert(s.restartPending), s' = s })
      .then(restartPendingSearch)
      .then(all { assert(s.session == Thinking), assert(s.searchPositionId == s.positionId),
        assert(s.goIssued == 3), s' = s })

  run prematurePonderBestmoveDoesNotCloseSearchTest =
    init.then(readySession).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(engineBestmoveWithOffer(Move, true))
      .then(sendGoWith(Ponder)).then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Pondering), assert(s.ignoredBestmove), assert(s.ply == 1), s' = s })
      .then(ponderHit).then(engineBestmoveWith(Move))
      .then(all { assert(s.acceptedBestmoves == 2), assert(s.resolvedSearches == 2), s' = s })

  run analysisStopPositionChangeTest =
    init.then(readySession)
      .then(sendGoWith(Analysis)).then(engineInfoWith(1)).then(guiStop)
      .then(analysisPositionChange).then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.discardedBestmoves == 1),
        assert(s.acceptedBestmoves == 0), assert(s.positionId == 1),
        assert(not(s.displayedInfo)), assert(s.restartPending), s' = s })
      .then(restartPendingSearch).then(engineInfoWith(-1))
      .then(all { assert(s.session == Analyzing), assert(s.displayedInfo),
        assert(s.displayedInfoPositionId == s.positionId), s' = s })

  run crashDuringThinkingTest =
    init.then(readySession).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(engineCrash)
      .then(all { assert(s.session == Crashed), assert(s.game == Ended),
        assert(s.gameResult == EngineCrashAbort), assert(not(s.outstanding)),
        assert(s.resolvedSearches == 1), s' = s })
      .then(restartEngine)
      .then(all { assert(s.session == NotStarted), s' = s })

  run bestmoveIdleIgnoredTest =
    init.then(guiUsi).then(engineUsiOk).then(guiIsReady).then(engineReadyOk)
      .then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.ignoredBestmove),
        assert(s.acceptedBestmoves == 0), assert(s.goIssued == 0),
        assert(s.event == "bestmoveIgnored"), s' = s })

  run quitBlocksFurtherGuiMessagesTest =
    init.then(guiUsi).then(guiQuit).then(guiSetOption).fail()

  run crashBlocksFurtherGuiMessagesTest =
    init.then(guiUsi).then(engineCrash).then(guiSetOption).fail()

  run timeoutByoyomiExhaustedTest =
    init.then(startGameWith(Human, Human, Sente))
      .then(clockTick).then(all { assert(s.senteMain == 0), assert(s.game == Playing), s' = s })
      .then(clockTick).then(all { assert(s.senteByo == 1), assert(s.game == Playing), s' = s })
      .then(clockTick)
      .then(all { assert(s.senteByo == 0), assert(s.game == Ended),
        assert(s.gameResult == TimeoutSente), s' = s })
  run timeoutDuringSearchDiscardsBestmoveTest =
    init.then(readySession).then(startGameWith(Engine, Human, Sente))
      .then(sendGoWith(Normal)).then(clockTick).then(clockTick).then(clockTick)
      .then(all { assert(s.session == Stopping), assert(s.lastSent == "stop"), s' = s })
      .then(engineBestmoveWith(Move))
      .then(all { assert(s.session == Ready), assert(s.game == Ended),
        assert(s.gameResult == TimeoutSente), assert(s.acceptedBestmoves == 0),
        assert(s.discardedBestmoves == 1), assert(s.ply == 0), s' = s })
      .then(guiGameover)
      .then(all { assert(s.lastSent == "gameover"), assert(not(s.gameoverPending)),
        assert(not(s.readyAcknowledged)), s' = s })
      .then(guiGameover.fail())
}
