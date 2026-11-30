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
| 74   | EX_IOERR      | 外部ツールやファイルへの I/O の失敗 (CDP、HTTP client 構築、出力の書き込み) |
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

`[T-ER001a]`〜`[T-ER001c]` と `[T-ER003]` (`src/tools/errors/exit_code_tests.rs`) は、各 domain error が表の exit code へ写像されることを確かめる。`[T-ER003]` は connection refused の `reqwest::Error` を組み立て、exit 75 になることを確かめる。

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

### 他の DR との分担

ADR-0065 (dotclaude の meta ADR) から 3 つの DR へ分けた経緯は ADR-0011 の「Supersedes」節にある。本 ADR が決めるのは `ErrorCode` から exit code への写像だけである。domain error から `ErrorCode` への写像は ADR-0003 と ADR-0011 が、JSON の `error.code` と envelope の形は ADR-0010 が決める。中断による 130 (SIGINT) と 143 (SIGTERM) は sysexits とは別の軸で、ADR-0017 が決める。`--help` は両方の軸の code を並べて表示する。

### 採用 code 詳細

network 層の `reqwest::Error` は 74 にならない。`Classification::from_reqwest` (`src/classify.rs`) は、`is_timeout()` なら `Timeout` (124)、`is_transient_network()` なら `TempFailure` (75)、どちらでもなければ `Unknown` (104) を返す。timeout も transient として判定されるので、timeout の判定を先に置く。認識できない transport の失敗を 74 や 75 に丸めると、`Unknown` の増加という分類漏れの signal が消える。

| Code | 利用箇所 (例)                                                                                             |
| ---- | --------------------------------------------------------------------------------------------------------- |
| 64   | clap parse 失敗、auth misconfig (401/403)                                                                 |
| 65   | URL parse 失敗、JSON parse 失敗、API 4xx (other)                                                          |
| 66   | repo not found、page 404                                                                                  |
| 70   | API schema mismatch (deserialize bug)、scout 内部不変条件違反 (`ScoutError::internal_bug`)                |
| 74   | 下の 4 経路                                                                                               |
| 75   | rate limit (429)、5xx (500-599)、transient な network error                                               |
| 104  | 分類できなかった transport error を含む、priority 1-5 の退避 (`Classification::new(ErrorCode::Unknown)`)  |
| 124  | reqwest request timeout、transport-level timeout (`ScoutError::timeout`)                                  |

exit 74 (`ErrorCode::IoError`) を作る経路は次の 4 つである。network の失敗はここに入らない。

| 経路                               | 場所                                                                                                        |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| headless browser の CDP の失敗     | `FetchError::BrowserFailed` (`src/fetch.rs` の `classify`)                                                  |
| HTTP client と proxy の構築失敗    | `build_clients_from` (`src/tools/builder.rs`)                                                               |
| 標準出力への書き込み失敗           | `write_failure_line` (`src/lib.rs`)。`BrokenPipe` だけは成功として終了する                                  |
| `--output` のファイル書き込み失敗  | `src/tools/save.rs` (DR-0037)                                                                               |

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
