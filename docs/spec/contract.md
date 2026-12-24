# USI JSON API: contract and USI session rules

Extracted from the #93 Phase 1 report (full report, diagrams and the GUI: [takumi3488/usi-shogi `docs/spec/`](https://github.com/takumi3488/usi-shogi/tree/main/docs/spec)). This repository is the server side of the §2 "JSON API 契約案": it runs server-registered USI engines, one process per WSS connection, on the home k8s cluster.

> **承認済みの決定（2026-11-28、オーナー承認）：** 案 B（Mac はローカル USI を `Process` で起動、iPhone・iPad は自宅の JSON API に WSS 接続）。この repo は公開（public）、Rust。

## 2. エンジン配置・連携

| 案 | Mac | iPhone・iPad | 判断 |
|---|---|---|---|
| **B：外部 USI ＋自宅 JSON API** | `Foundation.Process` ＋標準入出力。必要なら遠隔にも接続 | `URLSessionWebSocketTask` ＋認証付き WSS で自宅 Mac／サーバーに接続 | **推奨**。強さ・評価関数を選べる。アプリにエンジンを含めない。API の稼働と回線が必要 |
| A：静的ライブラリ | 直接起動または同梱 | C++ を署名済みアプリに組み込み、専用スレッドとキューで USI 相当の入出力 | オフライン思考必須なら代案。iOS 移植・メモリ／発熱・GPL と評価関数の配布権が別途必要 |
| C：思考なし | ローカル USI | 棋譜の閲覧・入力と保存済み検討結果の表示のみ | サーバーなしを優先する場合の代案。iPad での候補手比較・エンジン対局はできない |

**実装境界案。** Swift の対局・時計・棋譜を GUI 側で共有。Mac は `executableURL` と作業ディレクトリを明示し、シェルを介さず起動。stdout を改行で分割し、stderr は診断として別に非同期で読み取る。実行ファイル・定跡・重みは利用者が自分で入手・配置。既定で実行ファイルをダウンロードしたり、Gatekeeper を解除したりしない。

**JSON API 契約案（`f2638e7a` と合意する項目）。** `GET /v1/engines` でサーバー管理のプロファイル ID を列挙。WSS `/v1/engine-sessions/{profileID}` で接続ごとに 1 プロセスと USI 状態を所有。準備、オプション適用、対局開始、探索、停止、先読み一致、終了を型付き JSON にする。探索要求は `searchID`・初期 SFEN／平手・初手からの全手順・モード・時計、イベントは `searchID` 付き `info`／`bestmove`／エラー。`stop` も同じ接続で送る。サーバーは一探索ずつ直列化し、終了イベントを落とさず、途中の `info` は候補ごとに間引ける。切断・リース切れでプロセスを終了。接続の世代を変えて再接続し、古いイベントを受理しない。端末の棋譜はリモートに永続保存しない。エンジン登録・パス・実行引数／ファイル系オプションはサーバー管理、クライアントから任意コマンドやパスを通さない。CPU・メモリと同時接続数に上限、認証トークンは Keychain。TLS 検証を省略せず、公開の無認証ポートを置かない。LAN に直結する場合は [`NSLocalNetworkUsageDescription`](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)。自動発見と対人 CSA サーバー接続は対象外。

## 4. USI の状態と競合の扱い

[USI 原案](https://hgm.nubati.net/usi.html) と、秒読み・`gameover`・入玉を含む [将棋所の USI 定義](https://shogidokoro2.stars.ne.jp/usi.html) を参照対象にする。初回 `usi → id/option* → usiok → setoption* → isready → readyok → usinewgame`。対局開始時は準備を再確認し、各探索の `position startpos|sfen … [moves …]` の直後に `go`。履歴を送るのは千日手など過去局面を必要とするため。`go mate → checkmate` は通常の `bestmove` と別プロトコルなので受入対象外。

- 1 接続につき未完了の `go` は 1 件。`info` は候補と探索の局面にひもづけ、局面が変われば隠す。`score cp` は当該探索の視点から先手視点に変換し、符号を反転するときは上下限も反転。`mate` は別扱い。エンジン間で評価値の尺度が同じとはみなさない。
- `bestmove … ponder …` で得た相手の予想手が合法で `USI_Ponder` 有効なら、仮想局面に `position; go ponder`。実着手と一致 → `ponderhit`、不一致 → `stop` の後に旧 `bestmove` を受け取って捨ててから、実局面を送る。対局の盤には予想手を確定しない。
- 検討切替・終局・切れ負けで探索中なら `stop` → 終端受信。検討の `bestmove` は着手ではない。タイムアウト・EOF 時は旧接続を閉じてから手動で再接続し、応答待ちのまま次の `go` を送らない。勝敗が確定した対局ではエンジン視点で `gameover win|lose|draw`。切断では送らず、勝敗なしの中断ではセッションを閉じる。アプリ／プロファイル終了は `quit`、終了しなければプロセス回収。
- USI の行には探索 ID がない。**`stop` 後の終端受信が次の探索の境界**。受け手側は接続の世代と探索 ID と棋譜のノード ID（同手数の別枝を区別）で UI 更新を絞る。探索なしの `bestmove`、`ponderhit`／`stop` より前の先読み応答、`stop` より前の無制限探索の `bestmove` は診断し無視。現探索の違法な手は適用せず、プロトコル異常として中断。終端を二重送信する非準拠エンジンは、次の探索にまたがると stdio だけでは完全に識別できない。

## Quint models

[`usi.qnt`](usi.qnt): one engine session plus a game with a 1-tick main time and 2-tick byoyomi. `combinedInvariant` checks search count, no sends before `readyok` or after a crash, no stale moves/PV, and clock/result consistency. Run in `docs/spec/`: `quint typecheck usi.qnt`, `quint test usi.qnt`.

[`session.qnt`](session.qnt): the server's `UsiSession` (handshake, the depth-1 search queue, `stop` against `bestmove`, info thinning, deadlines, session end). `tests/session_mbt.rs` replays its traces against the Rust code with [quint-connect](https://quint.sh/docs/model-based-testing). Run `npm ci --prefix docs/spec`, then `npm --prefix docs/spec test` and `npm --prefix docs/spec run mbt`.
