---
status: "accepted"
date: 2026-05-19
decision-makers: thkt (project owner)
---

# Scout-local Classification Priority Policy

## Context and Problem Statement

scout の `ScoutError` → `ErrorCode` 分類で、複数の条件が同一 error に当てはまる場合 (例: `*Error::Api { 4xx }` が "URL data error" にも "auth misconfig" にも該当しうる)、評価順序が contract の一部となる。

この order は ADR-0065 (`~/.claude/docs/decisions/0065-scout-json-output-schema-and-sysexits-exit-code-policy.md`, dotclaude meta) §Classification Priority で定義され、code-side では `// per ADR-0065 priority N` の inline comment で各 arm に明記してきた。

2026-05-19 時点で、code-side ref 12 箇所 (`src/envelope.rs:197`, `src/tools/errors.rs:84, 165, 256, 277, 577, 580, 602, 624, 648, 667, 713`) が `per ADR-0065` を指していた。scout repo を clone した contributor は `~/.claude/docs/decisions/0065-...` を読めず、この参照先を解決できない。

## Decision Drivers

- 分類 priority は `match` arm 順序として code-level invariant。order が崩れると 4xx classification が priority 4 (TempFailure) に流れる等の silent regression を起こす。型/lint で機械 enforce できず、ADR + inline comment が source of truth。
- AI agent contributor が match arm 順序の rationale を問うとき、参照先が scout repo 外 (dotclaude meta) だと clone-only な user に解決できない。
- `Unknown` rate の上昇は classification 設計 audit の signal として機能する。この設計意図を scout-local ADR で pin する。

## Considered Options

- (Chosen) Option A: 新規 scout-local ADR-0011 起票、ADR-0065 §Classification Priority を supersede。
- Option B: ADR-0010 に Classification Priority section を追加 (scope 拡大)。
- Option C: ADR-0003 (HTTP status → ErrorCode mapping) に Classification Priority section を追加。
- Option D: code-side ref を inline comment + table のみで維持 (ADR 化なし)。

## Decision Outcome

Chosen: Option A — 新規 ADR-0011、ADR-0065 §Classification Priority を supersede。

### Classification Priority Table

`ScoutError` → `ErrorCode` mapping は以下の優先順位で評価する。上から順、最初にマッチした priority で確定。

| 優先 | 条件                                                                                 | `ErrorCode`                    | sysexits (per ADR-0002) |
| ---- | ------------------------------------------------------------------------------------ | ------------------------------ | ----------------------- |
| 1    | env var missing / 設定起因 / 引数誤り / auth misconfig (401/403)                     | `UsageError`                   | 64 EX_USAGE             |
| 2    | URL / owner / repo / encoding の形式不正、API 4xx (401/403/404/408/429 を除く)       | `DataError`                    | 65 EX_DATAERR           |
| 3    | リソース不在 (404)                                                                   | `NotFound`                     | 66 EX_NOINPUT           |
| 4    | retry で回復見込みあり (rate limit 429, request timeout 408, 5xx, transport timeout) | `TempFailure` または `Timeout` | 75 EX_TEMPFAIL / 124    |
| 5    | scout 内部不変条件違反 (schema mismatch, invalid state)                              | `Internal`                     | 70 EX_SOFTWARE          |
| 退避 | priority 1-5 のどれにも fall through しなかった                                      | `Unknown`                      | 104 (PJ extension)      |

検索の 0 件は priority 3 に入らない。`search` と `research` は Brave が 0 件を返しても、空の `sources` を成功 envelope に載せて exit 0 で返す (`[T-TS027]`、`src/tools/query_tests.rs`)。0 件は探した結果であって、不在のエラーではない。

`IoError` (74 EX_IOERR) は priority slot を占めない。external tool や IO の失敗 (例: headless browser の CDP error) は scout の bug (priority 5) でも retry 見込み (priority 4) でもない別の軸なので、直接 `ErrorCode::IoError` に分類する。priority 5 と退避の周辺にある 3 つの code は次のように作り分ける。caller は scout の bug (70)、外部要因 (74)、分類漏れ (104) を exit code で判別できる。

| code          | 作り方                                                                                                |
| ------------- | ----------------------------------------------------------------------------------------------------- |
| 70 `Internal` | `ScoutError::internal_bug` (`src/tools/errors.rs`)、または各 backend の `classify` の priority 5 arm |
| 74 `IoError`  | `ScoutError::io_error` (`src/tools/errors.rs`)、または `FetchError::BrowserFailed` の arm             |
| 104 `Unknown` | `Classification::new(ErrorCode::Unknown)`。`ScoutError` 側に専用の constructor は無い                |

### Application Rule

上から順に評価、マッチした時点で確定。

例 1: GitHub API から 404 と rate limit 余地のあるレスポンスが同時にあった場合、優先 3 で `NotFound` (exit 66) を採用 (rate limit より先に 404 評価)。

例 2: `*Error::Api { code }` で 401/403/404/408/429 以外の 4xx (例: 422) は、優先 2 で `DataError` を採用する。408 と 429 は priority 4 の `TempFailure` (75、retryable) になる。

例 3: Slack `internal_error` レスポンスは API endpoint からの transient signal なので priority 4 `TempFailure` を採用 (priority 5 `Internal` ではない、scout-side bug ではないため)。

### 実装の置き場所

各 backend の `classify()` (`src/fetch.rs`, `src/github/errors.rs`, `src/slack.rs`, `src/brave/client.rs`) が本 ADR table の priority 順で `match` arm を並べ、各 arm に `// Priority N:` のコメントを付ける。`src/tools/errors.rs` の `From<*Error> for ScoutError` は各 backend の `classify()` へ委譲するので、priority の判定はバリアント定義の隣で exhaustiveness-checked に保たれる。

HTTP status を持つ arm (`GitHubError::Api`、`BraveError::Api`、`FetchError::Status`) は `Classification::from_http_status` (`src/classify.rs`) の共有表 (ADR-0003) へ委譲する。GitHub の 401 専用 arm は認証 hint を足すために先行し、code は共有表と同じ `UsageError` になる。`reqwest::Error` は `Classification::from_reqwest` (`src/classify.rs`) が priority 4 か退避へ振る。

### Slack の `Api` 文字列経路

`SlackError::Api` は HTTP status ではなく `error` 文字列で分類する。一致しない文字列は `Unknown` へ退避し、HTTP status 経由の 3 backend と同じ設計に揃える。

列挙の出典は `conversations.history`、`conversations.replies`、`users.info` の公式 error 一覧が共有する 30 文字列である。うち 6 文字列は arm を作らない。`invalid_charset`、`invalid_form_data`、`invalid_post_type`、`missing_post_type`、`request_timeout` は Slack の説明が `POST` に限ると明記しており、scout は `api_get_once` (`src/slack/client.rs`) で GET しか発行しない。`invalid_array_arg` は、params の型 `&[(&str, &str)]` が配列値を渡せないので到達しない。

Slack 自身が「予期しない要因で他の error 文字列も返しうる」と明記するので、列挙は閉じた集合ではない。列挙を最新化し続ける仕組みは置かず、`_ => Classification::new(ErrorCode::Unknown)` の退避そのものを Slack 側の文字列追加の検知機構として使う。live docs と列挙を突き合わせる CI テストは意図的に置かない。

transient arm (`internal_error`、`service_unavailable`、`fatal_error`、`team_added_to_org`、`org_login_required`、`invalid_cursor`) を再試行してよい前提は、scout が read-only な GET しか発行しないことである。Slack は `fatal_error` と `internal_error` の説明で、操作の一部が成功済みの可能性を警告している。write method を scout に追加する場合は、この再試行の安全性を再検討する。

### 応答サイズ超過の写像

応答サイズ超過は、表のどの priority にも置いていない。そのため backend ごとに別の類推を選び、同じ意味の失敗が違う exit code になっている。

| 発生元                          | 現行の写像       | 類推                                                              |
| ------------------------------- | ---------------- | ----------------------------------------------------------------- |
| `FetchError::TooLarge`          | `DataError` (65) | 呼び出し側が URL を選び直せる。priority 2                         |
| `GitHubError::ResponseTooLarge` | `Internal` (70)  | 上限つき API が上限を超えた。priority 5 の schema mismatch と同類 |
| `BraveError::ResponseTooLarge`  | `Internal` (70)  | 同上                                                              |

どちらも retryable は false なので `error.retryable` は割れない。割れるのは exit code (65 と 70) だけである。user 入力の URL を扱う fetch と、上限が既知の API を分けたままにしている。この非対称を変えるときは 3 つの `classify` と `[T-GHC010]` (`src/tools/errors/exit_code_tests.rs`) を同じ変更単位で扱う。

### Unknown 退避の意味

`Unknown` rate の上昇は classification 設計の verification signal として機能する。`Unknown` を `false` retryable mapping (per ADR-0010 Rule 1) としているのは、blind retry によって signal が消えるのを防ぐため。`anyhow::Error` 等の握り潰しを `Unknown` で expose する目的で意図的に独立した priority slot を持たない (退避扱い)。

### Consequences

- Good, because Classification Priority portion が scout-local 化、dotclaude meta への code-level dep が解消される。
- Good, because `match` arm 順序の rationale が ADR table で確認可能。AI agent contributor が new ErrorCode variant 追加時に priority slot を決定できる。
- Bad, because 分類の契約が ADR-0002 / ADR-0003 / ADR-0010 / 本 ADR の 4 つに分かれ、読み合わせが要る。

### Confirmation

- `[T-ER023]` と `[T-ER024]` (`src/tools/errors/classification_tests.rs`) は、GitHub / Brave の `Api` と Fetch の `Status` の 4xx が `DataError` (65、非 retryable)、5xx が `TempFailure` (75、retryable) になることを検証する。これは分類結果・exit code・retryable の保証で、arm の評価順そのものを検証するものではない
- `[T-ER034]` (同ファイル) は 408/429 を含む共有表の写像を固定期待値で検証する
- `[T-SLC012]` (`src/slack/classify_tests.rs`) は Slack の `Api` 文字列の分類と hint を検証する
- `ugrep "ADR-0065" src/ tests/` が 0 件を返す

## Pros and Cons of the Options

### Option A: 新規 ADR-0011 + ADR-0065 §Classification Priority supersede (採用)

- Good, because ADR-0002/ADR-0010 と同じ shape で meta ADR の portion 切り出しを完結。
- Good, because Classification Priority の rationale が単独 ADR として閲覧可能、ADR-0010 の field-level rule とは別軸で読める。
- Bad, because ADR 件数が増える (number 消費)。

### Option B: ADR-0010 への section 追加

- Good, because 既存 ADR 再利用、新規番号消費なし。
- Bad, because ADR-0010 は field-level rule (omit policy, retryable mapping, `[]`-never-`null`) を扱う ADR で、Classification Priority は別 concern。混入で ADR-0010 の Decision section が肥大化。
- Bad, because ADR-0010 supersede notice の boundary (JSON schema portion) を侵食する。

### Option C: ADR-0003 への section 追加

- Good, because ADR-0003 が既に HTTP status → ErrorCode mapping を扱う。Classification Priority も近接 concern。
- Bad, because ADR-0003 は HTTP-axis (status code → ErrorCode) の mapping、本 ADR は ScoutError variant-axis (どの priority に振るか) で軸が違う。混入で ADR-0003 の責務が unclear に。
- Bad, because ADR-0065 supersede の line (sysexits/JSON schema/Classification Priority の 3 portion 切り出し) に対し、ADR-0003 は ADR-0065 supersede chain の外にある。Pattern を壊す。

### Option D: inline comment + table のみ (ADR 化なし)

- Good, because doc 追加コストゼロ。
- Bad, because match arm 順序の rationale (なぜ priority 2 が priority 4 より優先か) を ADR table で justify できない。
- Bad, because dotclaude meta への code-level dep が残り続ける。

## More Information

### Supersedes (ADR-0065 Classification Priority portion)

ADR-0065 (dotclaude の meta ADR) の 3 つの portion は、次の scout-local DR へ切り出した。本 ADR が 3 つ目で、これで code から ADR-0065 を参照する必要が無くなった。ADR-0065 は historical reference としてだけ残る。

| ADR-0065 の portion                                                        | scout-local DR | supersede 日 |
| -------------------------------------------------------------------------- | -------------- | ------------ |
| sysexits (exit code 64/65/66/70/74/75/104/124)                             | ADR-0002       | 2026-05-13   |
| JSON schema (envelope、`error.code`、field omit policy、`[]`-never-`null`) | ADR-0010       | 2026-05-19   |
| Classification Priority (priority 1-5 + `Unknown` 退避)                    | ADR-0011       | 2026-05-19   |

### Reassessment Triggers

| Trigger                                                              | アクション                                                                                                   |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| 新規 `ErrorCode` variant 追加、priority slot が現行 5 段に収まらない | priority table 拡張、`match` arm 順序を本 ADR に同期                                                         |
| `Unknown` rate が caller logs で持続的に上昇                         | classification design audit、`Unknown` を新規 priority slot に分類できないか検討 (新規 ErrorCode variant 化) |
| priority 評価順 (上から順、マッチで確定) が用法上不適と判明          | 評価 model 再考 (例: priority weight に変更、本 ADR supersede + 移行 ADR 起票)                               |
| IoError を priority slot に取り込みたい case が surface              | 本 ADR table の axis 再評価 (`io_error` constructor の存在意義を再検討)                                      |
| Slack の write method (POST 系) を scout に追加する                  | Slack transient arm の再試行安全性を再検討                                                                   |

### 参照

- `docs/decisions/0002-adopt-sysexitsh-exit-code-convention-for-cli.md` (exit code の値)
- `docs/decisions/0003-error-classification-contract-for-sysexits-and-json-output.md` (HTTP status → ErrorCode の共有表、本 ADR と別軸)
- `docs/decisions/0010-scout-local-json-envelope-contract.md` (Rule 1 `is_retryable` が本 ADR の Unknown 退避と整合)
- `~/.claude/docs/decisions/0065-scout-json-output-schema-and-sysexits-exit-code-policy.md` §Classification Priority (本 ADR が supersede する meta ADR section)
- `src/classify.rs` (`Classification` 型の home)
- `src/tools/errors.rs` (`From<*Error>` の委譲、`ScoutError` の home)
- [`docs/audit/2026-05-19-undocumented-decisions.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-19-undocumented-decisions.md) (TE-01 と TE-02 は「Slack の `Api` 文字列経路」で閉じた)
