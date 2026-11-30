---
status: "accepted"
date: 2026-05-13
decision-makers: thkt (project owner)
---

# Error Classification Contract for sysexits and JSON Output

## Context and Problem Statement

ADR-0002 は sysexits.h exit code の値を採用したが、各 domain error を `ErrorCode` に mapping するルールは未明示だった。Part 2 audit ([`docs/audit/2026-05-13-undocumented-decisions-part2.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-13-undocumented-decisions-part2.md)) で 2 つの contract gap が露出した。

1. `SlackError::Api` が全 HTTP status を `user_error` (exit 64) に mapping していた。Slack 5xx も exit 64 を返し、ADR-0002 の sysexits 規約に反していた (5xx は本来 EX_TEMPFAIL = 75)
2. GitHub error を log warning + prose note に silent 格下げする関数があった。`--json` 出力で partial failure を caller が programmatic 検出できなかった

ADR-0002 の table は exit code 値のみで domain mapping を扱わない。本 ADR は HTTP status から `ErrorCode` への写像と、partial failure の通知方法を決める。

## Decision Drivers

- exit code + JSON `--json` mode は CLI script/agent のメタ判断 source of truth
- 5xx の retryability は CLI script の retry/fail-fast 判断に直結
- partial failure (`repo_overview` で readme は取れたが issues は失敗等) を programmatic 通知できないと自動化価値が下がる

## Considered Options

- Option A: HTTP status → ErrorCode の uniform mapping rule + partial failure に `degraded` flag
- Option B: per-error-source ad-hoc mapping (制定前の状態)
- Option C: 全 error type をリッチに展開し、JSON output に full error union を expose

## Decision Outcome

Chosen option: Option A, because public CLI contract として一貫した classification を提供しつつ、既存 ADR-0002 を拡張する形で実装コストを抑えられる。

### HTTP status → ErrorCode mapping

表は `Classification::from_http_status` (`src/classify.rs`) の 1 箇所にあり、backend が status から個別に再導出しない。表にない 1xx と 3xx が error 経路に来た場合は `Unknown` (104) を返す。

| HTTP status   | ErrorCode   | sysexits       | Retryable?          |
| ------------- | ----------- | -------------- | ------------------- |
| 5xx (500-599) | TempFailure | 75 EX_TEMPFAIL | Yes                 |
| 408, 429      | TempFailure | 75 EX_TEMPFAIL | Yes                 |
| 404           | NotFound    | 66 EX_NOINPUT  | No                  |
| 401, 403      | UsageError  | 64 EX_USAGE    | No (auth misconfig) |
| 4xx (other)   | DataError   | 65 EX_DATAERR  | No                  |

例外: API-specific な再分類が必要な場合 (例: Slack 4xx の中で transient なものがあれば) は doc コメントで明示する。

表へ委譲する呼出元と、例外を持つ呼出元は次のとおりである。backend を追加または削除する変更では、この表と Confirmation と Reassessment Triggers を同じ変更単位で見直す。source 名を trigger に直書きしたまま backend が入れ替わると、新しい backend の 4xx 分岐が増えても trigger が発火しない。

| 呼出元                                     | 場所                                        | 表との関係                                                                     |
| ------------------------------------------ | ------------------------------------------- | ------------------------------------------------------------------------------ |
| `GitHubError::Api`                         | `src/github/errors.rs` の `classify`        | 委譲する。401 専用 arm は認証 hint を足すために先行し、code は表と同じ         |
| `BraveError::Api` / `BraveError::Server`   | `src/brave/client.rs` の `classify`         | 委譲する                                                                       |
| `FetchError::Status`                       | `src/fetch.rs` の `classify`                | 委譲する。401/403/404 の arm は hint だけを足す                                |
| `SlackError::Server`                       | `src/slack.rs` の `classify`                | 委譲しない。status を問わず `TempFailure` を返す                               |

Slack は app 層の失敗を HTTP 200 の body 内 `ok: false` で返す。したがって非 2xx は Slack の判断ではなく、間に入った proxy や gateway の応答である。status を表どおりに読むと gateway の 404 を「リソース不在」と誤報するので、`SlackError::Server(u16)` は全 status を transient と扱う。この例外の理由は `src/slack.rs` の doc コメントにも書く。

### Partial Failure Handling

`repo_overview` 等の multi-fetch 経路で部分失敗が発生した場合は、次のように扱う。

- 結果に `degraded: bool` と `degraded_reasons: Vec<DegradedReason>` を持たせる。`fetch_slack` は 1 回の出力に最大 4 個の理由を積むので、1 個に絞る形は採らない
- `--json` 出力にも expose する。`degraded_reasons` は空なら省略する (ADR-0010 Rule 3)
- `DegradedReason` (`src/envelope.rs`) は typed enum で、SCREAMING_SNAKE_CASE で直列化する
- silent log-only fallback は置かない。note と reason は `Degradation::push` で必ず対にして積む

`CommandOutput::with_degradation` (`src/envelope.rs`) は `degraded = !degradation.is_empty()` を無条件に置き、完成した `SuccessEnvelope` を保持する。`into_envelope` はそれを返す。

`degraded` は失敗だけでなく「出力が完全ではない」ことを表す。Slack の返信のページ上限やユーザー数の上限に達しただけでも理由を積むためである。`degraded` を失敗に限る案は採らない。上限到達を caller が検出する手段が `degraded_reasons` 以外に無く、flag を分けると 2 つの真実源ができる。

`DegradedReason` は 14 variants である。新しい variant の追加は serde additive で、既存の JSON consumer は `degraded_reasons` の有無で feature-detect できる。

| variant                                                         | 積む場所                                                                                  |
| --------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `IssuesFetchFailed` / `PullsFetchFailed` / `ReleasesFetchFailed` | `OverviewList::items` (`src/tools/errors.rs`)                                             |
| `ReadmeFetchFailed` / `ReadmeBlobFetchFailed` / `ReadmeDecodeFailed` | `src/tools/repo.rs` の README 解決                                                     |
| `BraveSearchFailed` / `UrlFetchFailed`                          | `src/search/engine.rs`                                                                    |
| `ReadabilityFallback` / `DecodeUncertain`                       | `src/fetch/converter.rs`                                                                  |
| `SlackThreadTruncated` / `SlackUsersCapped` / `SlackLookupFailed` | `src/slack/client.rs`                                                                   |
| `SlackOutputTruncated`                                          | `fetch_slack` (`src/tools/query.rs`)                                                      |

`DecodeUncertain` は charset の判定が付かず lossy に decode した本文を、exit 0 のまま返すときに立てる (DR-0013)。`FetchError` に decode 失敗の variant を足して exit 65 にする形は採らなかった。

Slack の理由は、Slack クライアントが返信のページ上限、ユーザーの検索件数の上限、名前解決の失敗の順に積む。ユーザーとチャンネルの両方で名前解決に失敗しても `SlackLookupFailed` は 1 件である。`fetch_slack` は本文をサイズ上限で切ってから、注記を frontmatter の直後に挿入する。本文を切った場合は、末尾に打ち切り位置を表示し、注記と理由の末尾に `SlackOutputTruncated` を加える。JSON の `data.markdown` と通常出力の Markdown は同じ本文になる。[旧版との比較](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-11-30-slack-permalink-contracts.md)

README が存在しない repo (404) は `degraded` を立てない。overview は他フィールドだけで成立し、JSON consumer は `data.readme` が null か否かで README の有無を判別できる。404 と fetch error の区別は `ReadmeFetchFailed` の有無で行う。403 等の non-404 4xx は `ReadmeFetchFailed` に集約し、status code 別の細分は scope 外とする。

### Consequences

- Good, because CLI script が exit code で retry/fail-fast 判断可能、ADR-0002 contract が enforced される
- Good, because `--json` caller が partial failure を programmatic 検出可能、agent が次アクションを自動判断できる
- Bad, because 表を 1 箇所に寄せた時点で caller 向け exit code が変わった。GitHub の 408 は 65 から 75 へ、Brave の 404 は 65 から 66 へ移り、Brave の 408 は `BraveError::is_degradable` が真になり、`scout research` で error ではなく degraded なレポートになった
- Bad, because `degraded` flag 導入で JSON schema が変わった (`degraded_reasons` の追加は additive で minor bump)

### Confirmation

- `[T-ER034]` (`src/tools/errors/classification_tests.rs`) が共有表と、GitHub / Brave の `Api`、Fetch の `Status` の写像を固定期待値で検証する。Slack の例外は `[T-SLC016]` (`src/slack/classify_tests.rs`) が別に検証する
- `[T-TS038]` (`src/tools/repo.rs`) が mock GitHub の issues 失敗を通した `repo_overview` の JSON に `degraded` と `degraded_reasons` が載ることを assert する
- `[T-EN011]` (`src/envelope/tests.rs`) が `DegradedReason` の SCREAMING_SNAKE_CASE 直列化を pin する

## Pros and Cons of the Options

### Option A: Uniform mapping rule + degraded flag (採用)

- Good, because mapping rule が単一 table、enforce が test 一本化可能
- Good, because `degraded` flag で partial failure 検出が programmatic
- Bad, because 既存 ad-hoc mapping (Slack、silent 格下げ関数) の refactoring が必要
- Bad, because behavior 変更で CLI 既存 caller (exit code を hardcode していた script) が break する可能性

### Option B: per-error-source ad-hoc mapping (制定前の状態)

- Good, because 現コードを変えなくて済む
- Bad, because ADR-0002 contract 違反が散発、契約として機能しない
- Bad, because reviewer が mapping rule を都度判断、code review 負荷大

### Option C: 全 error type を JSON union で expose

- Good, because 完全な error type 情報を caller に提供
- Bad, because JSON schema が複雑化、agent/script の処理コスト増
- Bad, because internal error type のリーク (encapsulation 違反)

## More Information

### Implementation Guidelines

- 各 `ErrorCode` バリアントの construction site で本 ADR の mapping table を参照する
- variant をどの priority に振るか、および 70 / 74 / 104 の使い分けは ADR-0011 が決める

### Reassessment Triggers

| Trigger                                                 | アクション                                     |
| ------------------------------------------------------- | ---------------------------------------------- |
| 5xx の中で 501/505 等 permanent な status が一般化      | mapping table の 5xx 全 retryable 規則を再評価 |
| GitHub / Slack / Fetch / Brave が新規 4xx status を導入 | mapping table に row 追加                      |
| backend を追加または削除する                            | 呼出元の表、Confirmation、本表を同時に見直す   |
| `degraded` flag が caller 側で無視される傾向が広まる    | flag 設計の usability 再評価                   |

### 参照

- `docs/decisions/0002-adopt-sysexitsh-exit-code-convention-for-cli.md` (exit code 値の source)
- `docs/decisions/0010-scout-local-json-envelope-contract.md` (envelope の形と field omit policy)
- `docs/decisions/0011-scout-local-classification-priority-policy.md` (Classification Priority と ADR-0065 からの切り出しの経緯)
- [`docs/audit/2026-05-13-undocumented-decisions-part2.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-13-undocumented-decisions-part2.md) (本 ADR の根拠 audit、Candidate #7 + #8)
