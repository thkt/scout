---
status: "accepted"
date: 2026-05-13
decision-makers: thkt (project owner)
---

# Adopt sysexits.h Exit Code Convention for CLI

## Context and Problem Statement

scout は CLI で他 tool/shell script から呼ばれる前提があり、exit code は公開 API の一部となる。エラー時に 0/1 だけだと CLI script が「retry すべき」「設定が間違ってる」「アクセス不能」を区別できず、運用判断ができない。業界には複数の exit code 規約があり、どれを採用するかで CLI script の互換性と将来の変更可能性が決まる。

## Decision Drivers

- CLI script からの利用で retry/fail-fast の判断 path が必要
- exit code は公開 API であり、互換性破壊は downstream 全体に伝播する
- 個人 OSS 規模で覚えやすく、調査コストの低い規約が望ましい

## Considered Options

- Option A: sysexits.h (OpenBSD/BSD-derived) 規約
- Option B: 独自スキーマ
- Option C: 0/1 のみ (POSIX 最小)

## Decision Outcome

Chosen option: Option A (sysexits.h), because POSIX 慣習として浸透しており、CLI script 側で `man sysexits` 一発で意図が読める。独自スキーマ (Option B) は学習コストを scout uniform にし、0/1 のみ (Option C) は retry/fail-fast 判断ができない。

採用する code:

| Code | Name          | scout での意味                                                |
| ---- | ------------- | ------------------------------------------------------------- |
| 0    | EX_OK         | 成功                                                          |
| 64   | EX_USAGE      | コマンドラインの使い方が誤り                                  |
| 65   | EX_DATAERR    | 入力データが invalid (URL invalid 等)                         |
| 66   | EX_NOINPUT    | 入力ファイルやリソースが見つからない                          |
| 70   | EX_SOFTWARE   | scout-side invariant violation (deserialize 想定外 schema 等) |
| 74   | EX_IOERR      | 外部ツールの失敗 (headless browser の CDP、HTTP client 構築)  |
| 75   | EX_TEMPFAIL   | 一時的失敗 (rate limit, transient API error)                  |
| 104  | PJ extension  | 分類不能 (priority 1-5 のどれにも該当しない退避)              |
| 124  | GNU coreutils | Timeout (request-level / transport-level)                     |

### Consequences

- Good, because retry 判断 (EX_TEMPFAIL) が CLI script で `[ $? -eq 75 ] && retry` のように書ける
- Good, because `sysexits.h` という公開ドキュメントで規約意図が共有される
- Good, because 実際の `scout --help` に終了コード表と `sysexits.h` の表記があることを T-H000 で検査できる
- Bad, because Windows/非 POSIX 環境では命名が馴染まない

### Confirmation

[表示の契約テスト](../../tests/cli_integration/display.rs)（T-H000、T-H014）は、実際の `scout --help` の標準出力から終了コード表を読み、番号・意味・順序を英語 README と照合する。0、sysexits 等の 8 種類、シグナルによる終了の 130 と 143 の計 11 行を扱う。[README のテスト](../../src/envelope/tests.rs)（T-EN017）は、英語版・日本語版それぞれの番号を実装と照合する。

```mermaid
flowchart TD
    A[ログを初期化] --> P{clap の解析結果}
    P -->|コマンドが確定| C{Scout の初期化}
    C -->|成功| D[コマンドを実行]
    C -->|失敗| F[エラーを返して終了]
    P -->|ヘルプ| H[標準出力にヘルプを表示し終了 0]
    P -->|バージョン| V[標準出力にバージョン、標準エラーにヘルプへの案内を出して終了 0]
    P -->|引数不足・不正な引数| J{元の引数に --json があるか}
    J -->|ある| E[標準エラーに JSON を出して終了 64]
    J -->|ない| U[標準エラーに clap の案内を出して終了 64]
```

[引数の解析](../../src/cli.rs)は、コマンドが確定したときだけ [run](../../src/lib.rs) にコマンドを渡す。ヘルプ、バージョン、使用エラーでは `Scout` を初期化しない。引数が空なら使用エラーになり、ルートのヘルプを標準エラーに出す。使用エラーの形式は元の OS 引数全体に `--json` と完全一致する要素があるかで決まり、引数の解析に成功したときは clap が解釈したフラグに従う。

新規 exit code 追加時は本 test を update する。test 削除は本 ADR を supersede してから行う。

## Pros and Cons of the Options

### Option A: sysexits.h 規約 (採用)

OpenBSD/FreeBSD の `<sysexits.h>` で定義されている標準 code。

- Good, because POSIX 系で標準的、`man sysexits` で意図が読める
- Good, because retry 判断 (EX_TEMPFAIL) が確立されている
- Good, because Rust の `process::exit(75)` で簡潔に書ける
- Bad, because Windows/非 POSIX で命名が馴染まない
- Bad, because sysexits.h は POSIX 標準ではなく BSD-derived (Linux glibc は同等の `<sysexits.h>` を提供するが標準準拠ではない)

### Option B: 独自スキーマ

scout 独自の意味づけ (例: 10 = network, 20 = parse, 30 = auth)。

- Good, because scout のドメインに合わせて意味設計できる
- Bad, because CLI script 側で `man scout-exitcodes` 等の追加調査が必要
- Bad, because 業界知識を活かせない

### Option C: 0/1 のみ (POSIX 最小)

成功 = 0、失敗 = 1。

- Good, because 最小コスト、覚えることなし
- Bad, because retry/fail-fast 判断ができない
- Bad, because diagnostic 価値が低い

## More Information

### Supersedes (sysexits portion)

This ADR supersedes the **sysexits portion** of `~/.claude/docs/decisions/0065-scout-json-output-schema-and-sysexits-exit-code-policy.md` (dotclaude meta ADR). The exit-code mapping table (64/65/66/74/75) was originally defined there as part of the agent-friendly CLI policy (ADR-0060 → ADR-0065 chain). It is now scout-local under this ADR. PR #94 で ADR-0065 9-code policy 採用に伴って追加された `70 EX_SOFTWARE`/`104 PJ extension`/`124 GNU coreutils` も本 ADR の scout-local 管理対象に含まれる (詳細は本 ADR 末尾の Note 2026-05-14 を参照)。

The **JSON output schema portion** of ADR-0065 (`error.code` field, `--json` mode, error envelope structure) is **not** included in this ADR. As of 2026-05-19, the JSON schema portion is captured by **ADR-0010 (scout-local)** which supersedes ADR-0065 for the `error.code` JSON tag, `ErrorEnvelope`/`SuccessEnvelope`/`ErrorPayload` structure, field omit policy, and `data` array `[]`-never-`null` invariant. The **Classification Priority portion** of ADR-0065 (the priority 1–5 + Unknown 退避 ranking for `ScoutError` → `ErrorCode` mapping) is captured by **ADR-0011 (scout-local)** as of 2026-05-19. Code that maps `ErrorCode` → exit code is governed by this ADR; code that maps domain errors → `ErrorCode` JSON tags and the envelope serialization rules are governed by ADR-0010; the `match` arm priority order is governed by ADR-0011. 中断由来の signal exit code (SIGINT→130/SIGTERM→143, POSIX 128+signo) は本 ADR の sysexits 軸とは別軸であり、**ADR-0017 (scout-local)** が統治する。`--help` (T-H000) は両軸 (sysexits codes + 130/143) を併記する。

### 採用 code 詳細

| Code | 利用箇所 (例)                                                 |
| ---- | ------------------------------------------------------------- |
| 64   | clap parse 失敗、auth misconfig (401/403)                     |
| 65   | URL parse 失敗、JSON parse 失敗、API 4xx (other)              |
| 66   | repo not found、page 404                                      |
| 70   | API schema mismatch (deserialize bug)、scout 内部不変条件違反 |
| 74   | headless browser の CDP error、HTTP client / proxy の構築失敗 |
| 75   | rate limit (429)、5xx (500-599)、transient な network error   |
| 104  | 分類できなかった transport error を含む、priority 1-5 の退避  |
| 124  | reqwest request timeout、transport-level timeout              |

### Reassessment Triggers

| Trigger                                                                                                                | アクション                                       |
| ---------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| Windows 環境がサポート対象に加わる                                                                                     | exit code 規約を再評価 (Windows convention 検討) |
| 新規 error mode で現行 sysexits 軸 9 codes (0 + 8 non-zero、signal 由来の 130/143 は ADR-0017 管轄で別枠) に収まらない | code 追加 + T-H000 test update                   |
| sysexits.h 互換性違反 incident 発生                                                                                    | 本 ADR supersede + 移行 ADR 起票                 |

### 参照

- `<sysexits.h>` man page: https://man.openbsd.org/sysexits
- [日本語 README の終了コード表](../../README.ja.md#終了コード)
- [`docs/audit/2026-05-13-undocumented-decisions.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-13-undocumented-decisions.md) (本 ADR の根拠 audit)
- [`docs/audit/2026-05-14-adr-drift.md`](https://github.com/thkt/scout/blob/2c13610a265eb486fe552800c320b5c1d294a16c/docs/audit/2026-05-14-adr-drift.md) (PR #94 後の追従 audit)

> **Note (2026-05-14, post-implementation update)**: PR #94 で 5 non-zero codes (64/65/66/74/75) → 8 non-zero codes に拡張。`70 EX_SOFTWARE` (scout-side schema bug、`ScoutError::internal_bug`)、`104 PJ extension` (unclassifiable 退避、`ScoutError::unknown`)、`124 GNU coreutils` (timeout 専用 retry path、`ScoutError::timeout`) を追加。`~/.claude/docs/decisions/0065-...` の 9-code policy 採用に合わせ、本 ADR の Decision table と "採用 code 詳細" を同期し、T-H000 ref line range を最新化。実装側 (`src/tools/errors.rs`, `src/lib.rs`, `tests/cli_integration.rs`) は本更新前から ADR-0065 と整合済みで、本更新は ADR-0002 文言のみの追従。

## Addendum (2026-08-17): network error は 74 ではなく 75 / 124 / 104 へ写像する

Decision table の 74 行と「採用 code 詳細」の 74 行が、network error と TLS error を EX_IOERR (74) と書いていた。実装はそう振る舞わない。`Classification::from_reqwest` (`src/classify.rs`) は `reqwest::Error` を、`is_timeout()` なら `Timeout` (124)、`is_transient_network()` なら `TempFailure` (75)、どちらでもなければ `Unknown` (104) へ写像する。`ErrorCode::IoError` を作るのは headless browser の CDP 失敗 (`FetchError::BrowserFailed`) と HTTP client / proxy の構築失敗 (`src/tools/builder.rs`) だけで、network 層の `reqwest::Error` からは作られない。

この食い違いは公開契約の retry 意味を反転させる。DR を文字どおり読んだ script は network 失敗を retry 不可の 74 と扱い、本 ADR の Consequences が約束する `[ $? -eq 75 ] && retry` を飛ばす。`--help` (T-H000 が pin) と README は実装側と一致しており、ずれていたのは本 ADR の 2 つの表だけだった。両方を実装へ揃えた。

`is_transient_network` の判定順は load-bearing で、`src/classify.rs` のコメントが、認識できない transport 失敗を IoError へ丸めてはならない理由を書いている。`[T-ER003]` (`src/tools/errors/exit_code_tests.rs`) が connection refused の `reqwest::Error` を組み立てて exit 75 を assert する。

## Addendum (2026-11-10): exit 74 の 3 つ目の経路と `unknown` constructor

`ErrorCode::IoError` (exit 74) を作る経路は 3 つある。上の表とその後の注記は CDP 失敗と HTTP client / proxy の構築失敗の 2 つだけを挙げていた。3 つ目は stdout への書き込み失敗で、`src/lib.rs` の `write_failure_line` が `IoError` の行を stderr へ出す。`BrokenPipe` だけは成功として終了する。

2026-05-14 の注記にある `ScoutError::unknown` は存在しない。`ErrorCode::Unknown` は `src/classify.rs` の `Classification::new(ErrorCode::Unknown)` から作られる。
