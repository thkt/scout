---
status: "accepted"
date: 2026-05-13
decision-makers: thkt (project owner)
---

# SSRF Defense Architecture and fetch.rs Module Structure

## Context and Problem Statement

scout は Web fetch + GitHub repo exploration CLI で、user 入力 URL を取得する責務がある。SSRF 攻撃を防ぐため fetch 経路は複数の防御層 (DNS pre-check, redirect 制御, headless browser subrequest 制御) を持つ。

scout は 2 種類の `reqwest::Client` を持つ。API 用の auto-redirect client と、user URL 用の `Policy::none()` client である。どちらを使うべきかという未来 contributor 向けの rule は明示されておらず、型でも強制されていなかった。

制定時の `fetch.rs` は 1 ファイルで `js-rendering` feature を `#[cfg]` で plain HTTP path と同居させており、module 構造についても判断を明文化する必要があった。

## Decision Drivers

- SSRF contract 違反は silent security incident に直結 (型で守られない不変条件)
- 個人 OSS scale で型強制 (Newtype) と code review 依存のコスト比較が必要
- `fetch.rs` の module split は thin-extract heuristic の locality を損なう可能性

## Considered Options

- Option A: Newtype 化 + module split (full enforcement)
- Option B: ADR で contract 明文化 + 現状構造維持 (lightweight)
- Option C: コメント拡充のみ (no ADR)

## Decision Outcome

Chosen option: Option B, because 個人 OSS scale の review 負荷とコード変更コストのバランスで、ADR が「未来 contributor 向け rule」を提供しつつ実装変更を回避できる。client 単位の Newtype (`SsrfSafeClient`) は trigger 条件 (incident or 規模超過) まで保留する。

module 構造の「現状維持」は、trigger 発火ではなく可読性を理由に上書きされた。`fetch.rs` は commit `a7a7a4f` で `src/fetch/` 配下の `ssrf.rs`、`cdp/`、`download.rs`、`converter.rs`、`extractor.rs` などへ分割された。本文が短いときに JS 描画を試すかの判定は `src/fetch/rendering_heuristics.rs` の `is_js_dependent` と `is_thin_extract` にあり、描画を試す順序と描画失敗時に返す内容は `src/fetch.rs` の `Fetcher::page` が決める。

client 単位とは別軸の、URL 単位の型強制も後から入った (commit `871da8f`、issue #100)。`src/fetch/ssrf.rs` の `ValidatedUrl` は `ssrf_check` だけが構築でき、`download` などの下流は `&ValidatedUrl` を受け取る。これは Option A の client 軸 newtype の採用ではないので、Option B の決定は変わらない。

### Consequences

- Good, because 新規 command 追加時の SSRF 配慮 path が明文化された
- Good, because user URL が SSRF check を通過したことは `ValidatedUrl` 型で強制される
- Bad, because user URL 経路で redirect-free client を選ぶことは型では強制されず、Implementation Guidelines と code review に依存する
- Bad, because `js-rendering` を `#[cfg]` で切り替える構造は分割後も残り、`src/fetch/cdp.rs` と `src/fetch/cdp/launch.rs` (`check_browser_request` ほか) に `#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]` が散在する

| SSRF contract の構成要素                       | enforcement                                                  |
| ---------------------------------------------- | ------------------------------------------------------------ |
| user URL が SSRF check を通過したか            | `ValidatedUrl` 型で強制 (`ssrf_check` 以外で構築不能)        |
| user URL 経路で redirect-free client を使うか  | 型では未強制、Implementation Guidelines + code review に依存 |

### Confirmation

新規 command PR で `Scout.http` を使う箇所に対し、reviewer が URL source (user 入力か信頼済みか) を確認する。

## Pros and Cons of the Options

### Option A: Newtype 化 + module split

`SsrfSafeClient` newtype 導入と `fetch.rs` の module split。

- Good, because contract 違反が compile error として検出される
- Good, because module boundary が明確になり、`#[cfg]` smell が消える
- Bad, because 既存 6 command のリファクタリング cost が大きい
- Bad, because fallback heuristic と orchestrator が別 module になり、code review 時の文脈分断

### Option B: ADR 明文化 + 現状維持 (採用)

ADR で SSRF contract と fetch.rs 構造判断を記録、Newtype/split は trigger 条件で再評価。

- Good, because 実装変更ゼロで未来 contributor への rule を提供
- Good, because trigger 条件 (incident or 規模超過) で再評価できる
- Bad, because 型強制ではないので review 依存
- Bad, because `allow(dead_code)` smell は残る

### Option C: コメント拡充のみ

field コメントに contract を追記、ADR は作らない。

- Good, because 最小コスト
- Bad, because rule の根拠 (なぜ Newtype を選ばないか) が記録されない
- Bad, because contract がコメントに散在し、未来 contributor が全体像を把握しにくい

## More Information

### Implementation Guidelines

| Client                       | 用途                                      | Redirect Policy                                       |
| ---------------------------- | ----------------------------------------- | ----------------------------------------------------- |
| `Scout.http` (`src/tools.rs`) | Brave Search API / GitHub API / Slack API | `limited(5)`                                          |
| `Fetcher.client` (`src/fetch.rs`) | user 入力 URL を扱う全 fetch 経路     | `Policy::none()` + 手動 redirect + per-hop SSRF check |

新規 command 追加時のルール:

- user 入力 URL を含む経路は MUST `Fetcher` (`Fetcher::page` / `Fetcher::image`) を通す
- 信頼済みエンドポイントなら `Scout.http` でよい

両 client は `src/tools/builder.rs` の `build_clients_from` が作り、`ScoutBuilder::build` が redirect-free client から `Fetcher` を 1 つ組み立てる。

### SSRF 境界の一次ソース

blocklist と subrequest の判定表はコードが真実源で、この DR には写さない。

- blocked-host の合成は `src/fetch/ssrf.rs` の `validate_url_sync`、`is_blocked_host`、`is_private_ip`、`translated_ipv4` が持つ。host の無い URL は block する (fail closed)。IPv6 に埋め込まれた IPv4 (mapped、compatible、NAT64、6to4) は取り出して IPv4 として再判定する。検証は `src/fetch/ssrf/tests.rs` の `[T-FS028]` と `[T-FS030]`。
- `is_private_ip` は connect-time の `SsrfResolver` (ADR-0012) も共用するので、pre-flight と connect 時の blocklist が一致する。
- CDP subrequest の scheme 判定は `src/fetch/cdp/launch.rs` の `check_browser_request` が持つ。`src/fetch/cdp/connection.rs` が `Fetch.requestPaused` を受けるたびに呼ばれ、分類できない scheme は block する。`ws`/`wss` は http(s) に写してから同じ blocklist に通す。検証は `src/fetch/cdp/launch/browser_request_tests.rs` の `[T-F047]`。

### Reassessment Triggers

| Trigger                                                  | アクション                            |
| -------------------------------------------------------- | ------------------------------------- |
| SSRF contract 違反 incident 発生                         | `SsrfSafeClient` newtype 化を即検討   |
| 新規 command 追加で計 9 以上                             | Review 漏れリスク上昇、Newtype 化検討 |
| `src/fetch/` の 1 実装ファイルが 1000 行超               | そのファイルの split 検討             |

### 参照

- [`docs/audit/2026-05-13-undocumented-decisions.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-13-undocumented-decisions.md) (本 ADR の根拠 audit)
- [`docs/audit/2026-06-24-020601-adr-gaps.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-06-24-020601-adr-gaps.md) (分割と `ValidatedUrl` を本 DR へ反映した監査)
