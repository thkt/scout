---
status: "accepted"
date: 2026-10-08
---

# Future破棄時にもブラウザgroupを停止する

## Context and Problem Statement

[Issue #482](https://github.com/thkt/scout/issues/482)は、外側fetch timeoutや終了時のFuture破棄でブラウザの子孫と一時profileが残る問題を扱う。親Issueは[#478](https://github.com/thkt/scout/issues/478)。Issueの偽chromiumによる残留観測は監査時の証拠であり、実Chromeでの残留数は測定していない。

[DR-0017](0017-signal-exit-codes-and-graceful-drain.md)は7秒のdrainを超えた際の子孫残留を受容している。本件はその清掃上の限界を改善する後続判断である。signalの写像と有限のdrainは維持する。[DR-0019](0019-env-var-validation-and-timeout-hierarchy.md)のtimeout値域と[DR-0021](0021-cdp-chromium-launch-egress-flags.md)の起動・egressフラグは変更しない。

## Decision Drivers

- 清掃責任をspawn直後からDevTools URL待ち、接続、描画、終了待ちまで保持する。
- Runtime終了時にも、追加タスクの実行や無制限の待機に清掃を依存させない。
- 正常終了と内部timeoutでは既存のgraceful closeと親のbounded reapを維持する。

## Considered Options

- process group、Child、一時profileを一つの所有ガードへまとめ、Dropで同期的にgroupを停止する。
- Future破棄時に非同期の清掃タスクを起動する。
- 外側timeoutやdrain上限を延ばし、明示的な完了経路へ到達するまで待つ。

## Decision Outcome

最初の案を採る。`src/fetch/cdp/launch.rs`の`ChromiumProcess`は、spawnから次のawaitまでの間にgroupの所有権を取得し、stderr取得失敗も含めて保持する。`ChromiumProcess::reap`は従来どおりSIGTERM、50msの猶予 (`PGROUP_SIGTERM_GRACE`)、SIGKILL、最大2秒の親waitを行う。清掃中のawaitで破棄されてもDropがSIGKILLを送る。SIGKILL成功またはESRCHでgroupの再送を無効にし、親reap後の数値PIDの再利用へ古いsignalを送らない。一時profileはその所有ガードが保持し、Dropのsignal送信より後に削除する。

`reap_group`と`kill_group_with` (`src/fetch/cdp/launch.rs`) は、killpgとChild::waitを引数として受け取る。所有ガードや清掃責任は移さない。TERMが失敗してもKILLとwaitを試みる。KILLが失敗したらgroupの再送を無効にせず、Dropで再試行する。waitの失敗とtimeoutは報告する。新しい状態、依存、CLI設定、非同期清掃タスクは追加しない。

`src/fetch/cdp.rs`の`fetch_with_cdp_with`が束縛する`_abort_proxy_on_drop`（`DropGuard`）はproxyタスクを保持し、Future破棄時のタスク切離しを防ぐ。proxyのabortガードはブラウザ所有ガードより後に破棄される。正常経路では従来のabortとawaitによるタスク結果の確認を続ける。

非同期清掃だけでは、CLI終了時にRuntimeが停止するとそのタスクの実行を保証できない。上限延長だけでは任意のFuture破棄を守れず、無制限drainはIssueの制約に反する。

### Consequences

- 外側fetch timeoutと7秒drainの打ち切りにも、所有groupへの同期的な停止処理を持てる。
- Dropではgraceful closeや親waitの完了を待たない。通常経路の5秒close、50ms猶予、2秒wait、外側7秒drainの上限と終了コード124/130/143は変えない。
- SIGKILLはOSへ停止を要求する操作であり、他のprocess groupへ移ったプロセスやuninterruptibleなkernel待機、scout自体へのSIGKILL、signal送信やprofile削除のOSエラーまで保証しない。通常のreapでは親を待ち、破棄時の親回収はTokio Childのkill-on-dropとOSに依存する。残留確認では実行不能のzombieと生存プロセスを区別する。
- 実Chromeのtimeout後の子孫残留数は測定していない。

### Confirmation

所有子孫が残る退行は終了コードだけでは検出できないため、偽ブラウザで実際のprocess groupと子孫を起動して観測する。偽ブラウザと後始末は`src/test_support/browser_fixture.rs`の`FakeBrowser`が持つ。

T-BGC005とT-BGC006はローカルHTTP proxyと一時PATHの偽ブラウザを使い、実際の`Scout::fetch`の外側timeoutとOSのSIGINT・SIGTERMを通す。ブラウザの起動済みprofile、生きた子孫、実際のgroup所属を確認してから、終了コードと当該PID・profileの清掃を確認する。signalはDevTools未通知の状態で送り、7秒drainの打ち切りを通す。この2件は既存の終了コードtest binaryに組み込む。signalケースは実際の7秒drainをそれぞれ待つ。内部timeoutの60秒を実時間で待つテストは置かず、T-BGC002は仮想時刻を進める。T-BGC007も仮想時刻で50ms・2秒を検証し、実OSの権限異常やkernel待機は再現しない。

fixtureの判定は次の条件を守る。`src/test_support/browser_fixture.rs`の`pid_state_with`は観測済みの生存・停止・観測失敗を`PidState`の3状態で区別する。`wait_ready`は`assert_pid_running_with`で観測済みの生存だけを準備完了として受け入れる。清掃側の`pid_running_with`は観測済みの停止だけを完了として扱い、観測失敗は期限まで待ってから失敗を報告する。観測失敗を清掃成功にしない。正常終了の空出力、および終了1でstdoutが空かつstderrなしの場合は対象不在として扱い、zombieは停止として扱う。準備5秒・清掃3秒・CLI終了待ち15秒の期限と10ms間隔は`wait_until`が持つ。`cleanup_with`は記録の読み直しと失敗集約を実際のDrop経路に残し、signal・生存待ち・削除の境界だけを注入可能にする。不変なgroup・descendantの記録は検証境界で一度読み、`wait_ready`が検証したPIDを呼出元へ返す。Dropは記録を独立して読み、失敗を集約してからprofile削除を試み、元のpanicを保持する。CLI子プロセスのkillとwaitは`OwnedScout`が持つ。

| テスト | 所在 | 防ぐ退行 |
| ------ | ---- | -------- |
| T-BGC005 `outer_fetch_timeout_reaps_browser_descendant_and_profile` | `tests/exit_code_contract/browser_cleanup.rs` | 実CLIの外側timeout (124) 後に所有子孫やprofileが残る |
| T-BGC006 `signal_drain_cutoff_reaps_browser_descendant_and_profile` | `tests/exit_code_contract/browser_cleanup.rs` | SIGINT・SIGTERMで7秒drainを打ち切った後に所有子孫やprofileが残る |
| T-BGC002 `internal_devtools_timeout_cleans_browser_group_and_profile` | `src/fetch/cdp/cdp_integration_tests.rs` | 内部DevTools timeoutでgroupやprofileが残る |
| T-BGC003 `devtools_eof_cleans_browser_group_and_profile` | `src/fetch/cdp/cdp_integration_tests.rs` | stderr EOFでgroupやprofileが残る |
| T-BGC004 `signal_drain_completion_cleans_browser_group_and_profile` | `src/fetch/cdp/cdp_integration_tests.rs` | 実際の`drive`で両signalのdrainが完了したときに清掃されない |
| T-BGC011 `devtools_connect_failure_cleans_browser_group_and_profile` | `src/fetch/cdp/cdp_integration_tests.rs` | DevTools通知後に接続できない場合にgroupやprofileが残る |
| T-BGC001 `browser_owner_cleans_interrupted_reap` | `src/fetch/cdp/launch/cdp_launch_tests.rs` | TERM猶予中のFuture破棄で、TERMを無視する子孫が残る |
| T-BGC007 `reap_preserves_fallback_on_os_errors` | `src/fetch/cdp/launch/cdp_launch_tests.rs` | TERM失敗での早期終了、KILL失敗時の誤った再送無効化、ESRCH後の不要なKILL、親waitの無限待機、診断の欠落 |
| T-BGC008 `fixture_cleanup_preserves_scope_and_collects_failures` | `src/test_support/browser_fixture_tests.rs` | 無効な記録から別groupへsignalを送る、清掃の一段階の失敗で後続削除を飛ばす |
| T-BGC009 `fixture_backstop_cleans_on_unwind` | `src/test_support/browser_fixture_tests.rs` | assertion unwind時にfixtureのDropがgroup停止とprofile削除を行わない、元のpanicを失う |
| T-BGC010 `fixture_wait_and_diagnostics_are_bounded` | `src/test_support/browser_fixture_tests.rs` | 無制限のpoll、清掃失敗の黙殺、二重panic |
| T-BGC012 `fixture_liveness_distinguishes_absence_from_observation_failure` | `src/test_support/browser_fixture_tests.rs` | psの観測失敗を生存確認や清掃成功として扱う |

実Chromeのignoredテスト`chromium_renders_the_page_and_removes_its_profile_dir` (`src/fetch/cdp/cdp_integration_tests.rs`) は、描画とその起動が作ったprofileの削除を一回のrenderで検証する。profileは全体snapshotではなく起動引数の記録で特定するため、並行する別テストのprofileを残留と誤認しない。その代わり、別の起動が残したprofileは検出しない。このテストは実Chromeの子孫残留を検出しない。
