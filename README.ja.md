[English](README.md) | **日本語**

# scout

Web 調査と GitHub リポジトリ探索 — 人間と AI エージェントのどちらでも使えます。読むのは要約ではなく、ソースそのものです。

## 課題

Next.js App Router の認証方式を調べたい場合に、どのような課題があるでしょうか。

| 方法      | 手順                                    | 結果                                                    |
| --------- | --------------------------------------- | ------------------------------------------------------- |
| scoutなし | `curl` でHTML取得、`gh api` でJSON取得… | HTMLの壁、生JSON、ノイズだらけ                          |
| scoutあり | `scout search` / `scout research`       | 生のソースURL一覧、または上位ページ全文をMarkdownで取得 |

```sh
scout search "Next.js App Router authentication"

  https://nextjs.org/docs/.../authentication
  https://authjs.dev/getting-started/installation
  ...
```

```sh
scout research "Next.js App Router authentication best practices" --depth 5

  # Research: Next.js App Router authentication best practices

  ## Fetched Pages
  ### https://nextjs.org/docs/.../authentication
  （要約ではなく、実際のページ内容がMarkdownで返る）
  ...他4ページ...

  ## Sources
  - [Next.js Authentication](https://nextjs.org/docs/...)
  - [Auth.js](https://authjs.dev/...)
```

`search` は Parallel Search または Brave Search で見つけた URL を返します。`research` は上位 N ページの本文を Markdown で返すので、一次情報を直接読めます。

## scoutを使うべき場面（と使わなくていい場面）

| scoutが向いているとき                             | 理由                                          |
| ------------------------------------------------- | --------------------------------------------- |
| 複数ソースにまたがる調査                          | `research` が検索 → 取得 → まとめを一括で行う |
| ページ全文を見たい                                | `fetch` はLLM要約なしの生Markdownを返す       |
| リモートのGitHubリポジトリをcloneせずに探索したい | `repo-tree`、`repo-read`、`repo-overview`     |

| 既存ツールが向いているとき | 理由                                                                     |
| -------------------------- | ------------------------------------------------------------------------ |
| `curl` で十分なとき        | scoutの利点はReadability抽出とSSRF防御なので、不要なら `curl` で事足りる |
| ファイルがローカルにある   | ネットワーク不要                                                         |
| 複雑なブラウザ操作が必要   | SPAのJSレンダリングには対応するが、ログインフローや動的操作には非対応    |

## セットアップ

### インストール

```sh
brew install thkt/tap/scout
```

ソースからビルドする場合は、`Cargo.toml` の `rust-version` 以上の Rust が必要です。

```sh
cargo install --path .
```

ビルド済みバイナリは[Releases](https://github.com/thkt/scout/releases)から入手できます（macOS Apple Silicon/Intel、Linux x86_64/ARM64）。

### 環境変数

利用する検索先の API キーを設定します。`search` と `research` はどちらも、いずれか一方のキーがあれば使えます。

```sh
export PARALLEL_API_KEY="..."       # Parallel Search の fast モード
export BRAVE_SEARCH_API_KEY="..."   # Brave Search
export GITHUB_TOKEN="..."           # 任意: 5,000回/時 vs 未設定60回/時
export SLACK_TOKEN="..."            # 任意: Slackパーマリンクを `fetch` するときに必要（User OAuthトークン、xoxp-…）
```

`GITHUB_TOKEN`/`GH_TOKEN`/`gh auth token` の順で認証されます。

macOS では、検索用のキーや `SLACK_TOKEN` の環境変数が未設定、空、または空白文字だけの場合、scout は同じ名前のサービスを Keychain から読みます。シェルの設定を読み込まない GUI アプリでも利用できます。使いたいサービスのキーを登録してください。末尾の `-w` でキーを対話入力でき、`-U` は登録済みの項目を更新します。

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
security add-generic-password -s BRAVE_SEARCH_API_KEY -a "$USER" -U -w
security add-generic-password -s SLACK_TOKEN -a "$USER" -U -w
```

`SCOUT_NO_KEYCHAIN=1` を設定すると Keychain を読みません。

### チューニング

ビルトインのタイムアウトとリトライ予算を上書きできます。不正な値はリクエストを送る前に終了コード 64（使い方エラー）で失敗します。

実時間予算は、どの予算を使うかが決まった時点から数え始めます。予算には、標準入力の読み取り、引数の検証、認証情報の取得（環境変数、Keychain、`gh auth token`）、すべての通信が入ります。`search`、`research`、`repo-*` では、コマンドの開始がその時点です。`fetch` は URL を見て Slack 用とページ用のどちらの予算かを決めるので、予算は URL を読み終えた直後に始まり、標準入力の待ちは別の 30 秒の上限だけで打ち切ります。予算を使い切ると、コマンドは終了コード 124 で止まります。ただし、`repo-read` が対象ファイルの 404 を受け取った後、別のパスの候補を探している間に予算が尽きると、候補を省いて終了コード 66 を返します。

| 環境変数                      | デフォルト | 範囲   | 効果                                                                    |
| ----------------------------- | ---------- | ------ | ----------------------------------------------------------------------- |
| `SCOUT_FETCH_TIMEOUT_SECS`    | 95         | 1〜600 | `fetch` のURLごとの実時間予算                                           |
| `SCOUT_SEARCH_TIMEOUT_SECS`   | 45         | 1〜600 | `search` の実時間予算                                                   |
| `SCOUT_RESEARCH_TIMEOUT_SECS` | 45         | 1〜600 | `research` の実時間予算                                                 |
| `SCOUT_SLACK_TIMEOUT_SECS`    | 60         | 1〜600 | Slackパーマリンク `fetch` の実時間予算                                  |
| `SCOUT_GITHUB_TIMEOUT_SECS`   | 180        | 1〜600 | `repo-tree` / `repo-read` / `repo-overview` ごとの実時間予算            |
| `SCOUT_MAX_RETRIES`           | 2          | 0〜10  | 一時的なAPIエラー時のリトライ回数（初回試行に加算、`0` でリトライ無効） |

### オプション: JSレンダリング（SPA対応）

`fetch` は JS 依存ページ（React、Next.js、Vue、Nuxt）を自動検出し、ヘッドレス Chrome（CDP）でレンダリングします。Chrome または Chromium のローカルインストールが必要です。無い場合、自動検出されたページは元の HTML にフォールバックし、`--js` はエラーを返します。

ビルド済みバイナリ（Homebrew、GitHub Releases）は `js-rendering` feature を有効にして配布しています。ソースからビルドする場合はインストール時に有効化します:

```sh
cargo install --path . --features js-rendering
```

fetchのtimeout（終了コード124）や、scoutが処理したSIGINT/SIGTERM（130/143）では、
起動したブラウザのprocess groupと一時profileを清掃します。signal時は最大7秒の
graceful drainを行い、fetchのFutureが破棄される場合は、別の非同期タスクを待たずに
所有groupへSIGKILLを送ります。scout自体へのSIGKILLや、所有groupから離れた
ブラウザプロセスは対象外です。OSのsignal送信・profile削除エラーや、
割込み不能なkernel待機により清掃が完了しない場合があります。

### Claude Code連携

プロジェクトの `CLAUDE.md` に追加します。

```markdown
## Tools

- `scout search "query"` — Web 検索で見つけた URL の一覧
- `scout fetch URL` — WebページをクリーンなMarkdownに変換
- `scout research "query" --depth N` — 複数ソース深掘り調査
- `scout repo-tree owner/repo` — GitHubリポジトリのファイル一覧
- `scout repo-read owner/repo path` — GitHubリポジトリのファイル読み取り
- `scout repo-overview owner/repo` — リポジトリ概要
```

scout は CLI なので、MCP の設定は要りません。

## コマンド

すべてのコマンドはクエリ/URL/リポジトリを位置引数・パイプ入力・対話的 stdin（`-`）のいずれかで受け取れます（例: `echo "クエリ" | scout search`、`scout search -`）。

標準入力の上限は前後の空白を取り除く前のバイト数で 1 MiB（1,048,576 バイト）です。上限を超える入力はコマンドの本処理を始める前に入力エラーとして拒否します。

任意のコマンドに `--json` を付けると、Markdown の代わりに 1 行 JSON エンベロープが返ります。`jq` パイプラインや AI エージェントへの構造化データ受け渡しに便利です。成功時の出力は stdout、エラー時の JSON エンベロープは stderr へ出力されます。

バージョン確認は `scout --version`（または `-V`）、ヘルプは `scout --help`/`scout <command> --help` で表示できます。

### `scout search` — ソースURLを返すWeb検索

検索結果の URL を標準出力に1行ずつ書き出します。`search` と `research` は、Parallel のキーがあれば Parallel の `fast`、Brave のキーだけなら Brave を使います。`--provider parallel` または `--provider brave` を指定した場合は、その検索先のキーが必要です。必要なキーがなければ終了コード 64 で設定方法を案内します。

アクセス拒否やタイムアウトなどで Keychain の照会自体が失敗した場合は、検索文を送る前にエラーを返します。どちらの検索 API でも、リダイレクトをたどるのはスキーム、ホスト名、ポートが元の送信先と同じ場合だけです。

1回の呼び出しで使う検索先は1つです。検索が失敗したときや、結果が少ないとき、0件のときも同じです。別の結果を見たいときは、呼び出し側が検索先を指定して再検索します。どちらの検索先でも、URL に CR または LF を含む結果を除き、残りは元の順に返します。

```sh
scout search "Next.js server actions security"

  https://nextjs.org/docs/...
  https://...
```

```sh
scout search "StrykerJS bun test runner support"
scout search "StrykerJS bun test runner support" --provider brave
scout search "Rust async runtime" | head -3 | xargs -I _ scout fetch _
```

| フラグ       | 説明                                                                                                            |
| ------------ | --------------------------------------------------------------------------------------------------------------- |
| `--provider` | `parallel` または `brave`。省略すると、設定済みのキーから検索先を選ぶ |
| `-l, --lang` | `ja` または `en`。Parallel では `objective` に希望言語を書き、Brave では `search_lang` で指定する。既定の `auto` は言語を指定しない |

`--json` では `data = {query, sources}` を返します。`sources` の各要素には `url`、`title`、`description` が入ります。`description` は Parallel の場合は抜粋を空行でつないだもの、Brave の場合は検索結果のスニペットです。結果が0件なら `sources: []` を返します。

### `scout research` — 複数ソース深掘り調査

選んだ検索先の上位 N ページを取得し、ページ本文、取得に失敗した URL、ソース一覧をレポートにまとめます。

Markdownレポートの各ページ本文は4,500バイトを上限とし、可能な場合はUTF-8文字境界・改行位置で打ち切り、`(truncated: showing … / … bytes)` と表示します。YAMLマーカーの中和後に開いたコードフェンスを閉じ、次のページ、Failed URLs、Sourcesを独立したセクションに保ちます。

```sh
scout research "Rust async runtime comparison" --depth 5
scout research "Rust async runtime comparison" --depth 5 --provider brave
```

| フラグ        | 説明                                                                    |
| ------------- | ----------------------------------------------------------------------- |
| `-d, --depth` | 取得するページ数（1〜10、デフォルト3）                                  |
| `--provider`  | `parallel` または `brave`。省略時の選び方は `search` と同じ |
| `-l, --lang`  | `ja`、`en`、`auto`（既定）。検索先への指定方法は `search` と同じ |

JSON エンベロープは `data = {query, sources, fetched_pages, failed_urls}` です。配列が空のときは `[]` を返します。

HTTP 503 などで検索を再試行しても一時的な失敗が続くと、`research` は空の縮退レポートを返します（終了コード 0）。Markdown の警告には検索先の名前が入ります。JSON には `degraded: true` と `notes` が付き、`degraded_reasons` に `PARALLEL_SEARCH_FAILED` または `BRAVE_SEARCH_FAILED` が入ります。検索に成功して結果が0件だった場合、この警告は付きません。認証に失敗すると終了コード 64 を返します。

### `scout fetch` — WebページをMarkdownに変換

ページをダウンロードし、Readability で本文を抽出して Markdown に変換します。`js-rendering` feature 有効時、JS 依存ページ（SPA）は自動検出しヘッドレス Chrome（CDP）でレンダリングします。LLM は介在しません。

```sh
scout fetch https://react.dev/blog/2024/12/05/react-19
```

| フラグ            | 説明                                                                 |
| ----------------- | -------------------------------------------------------------------- |
| `--js`            | CDP経由のJSレンダリングを強制（`js-rendering` feature + Chrome必要） |
| `--raw`           | Readabilityをスキップし、active HTML を除くページ全体を変換          |
| `--output <path>` | PNG・JPEG・GIF・WebP の応答を本文出力の代わりに `<path>` へ保存      |

ページのメタデータ（タイトル/著者/日付）は YAML フロントマターとして付与されます。フロントマターブロックは常に出力され、各フィールドはページから取得できた場合に含まれます。

**サイトの検索 API** — HTML ページが `<meta name="agent:endpoint">` と `<meta name="agent:method">` で GET の検索先を案内している場合、フロントマターに入れ子の `agent:` ブロックが入り、`endpoint`（`{query}` を含むテンプレートをそのまま）と `method: "GET"` を持ちます。通常・`--raw`・`--js` の fetch に適用され、`--json` では `data.markdown` に入ります。ブロックは次の条件をすべて満たすときだけ出ます。2 つの meta タグがどちらもある（name は ASCII の大文字小文字を区別せずに比べ、同じ name は文書順で最初のタグを使う）。method が大文字小文字を問わず `GET` である。endpoint が `http` か `https` の絶対 URL で、オリジン（scheme、host、port）がリダイレクト後の最終 URL と同じである。endpoint が `{query}` を含み、2,048 バイト以下である。endpoint にバックスラッシュが無く、authority（`://` の後から最初の `/`、`?`、`#` まで）が空でなく、`@`、`%`、タブ、LF、CR を含まない。これにより、どの URL パーサーでも同じ host に読めます。条件を満たさない場合はブロックを出さず、本文と他の項目は変わりません。`agent:instructions` と `agent:documentation` は出力せず、`research` の出力にもブロックは入りません。

```yaml
---
title: "Cloudflare Docs"
agent:
  endpoint: "https://developers.cloudflare.com/.well-known/search?q={query}"
  method: "GET"
---
```

明示的な受理済み非HTML text/XML 応答（`text/html` を除く `text/*`、`application/xml`、`application/xhtml+xml` を除く `application/*+xml`）では、通常・`--raw` とも HTML 抽出・変換を省きます。デコード済みの本文は、タグ・属性・文字参照のリテラル・コード・見出し風の文字列、末尾空行を含む改行を保持し、空のフロントマター付きで Markdown または JSON（`data.markdown`）へ届きます。初期の YAML マーカー中和は両形式に適用されます。既存の100,000バイトの出力上限と、切断後の YAML マーカー再中和は Markdown 出力だけに適用されます。JSON の `data.markdown` は、既存のレスポンス取得上限内の、出力切断前の本文を含みます。明示的な非HTML応答では JS レンダリングを自動実行しません。`--js` は引き続きブラウザー出力を明示的に要求します。HTML・XHTML、および Content-Type が欠落・空・読取り不能の場合は従来の HTML 経路を使います。`application/json` などの未対応媒体は引き続き拒否します。

**画像** — `fetch <url> --output <path>` は、`image/png`・`image/jpeg`・`image/gif`・`image/webp` の応答をバイト列のまま `<path>` へ保存します。エージェントはそのファイルを画像入力として開けます。Content-Type ヘッダが無いか空の応答と `application/octet-stream` の応答は、先頭12バイトが4形式のいずれかのシグネチャに合えば保存します。`image/jpg` は `image/jpeg` として扱います。標準出力は `path`・`url`・`content_type`・`bytes` を持つフロントマターブロックだけで、本文は出しません。`--json` では同じ4項目が `data` に入ります。scout は本文の先頭バイトを Content-Type と照合し、一致しない応答を書き込み前に終了65で拒否します。既存のファイルは置き換えません。保存先が既にある場合とディレクトリが無い場合は、リクエストの前に終了74になります。書き込みや同期に失敗すると、scout は書きかけのファイルの削除を試み、終了コード74を返します。削除にも失敗すると、ファイルは残ります。保存先のパスは UTF-8 に限り、長さにかかわらず全体を返します。`--output` の無い画像URL、画像以外の応答への `--output`、画像への `--js` は終了65です。`image/svg+xml` とその他の画像媒体は引き続き拒否し、`research` は画像を保存しません。ダウンロード上限の10MBも適用されます。

```sh
scout fetch https://example.com/logo.png --output logo.png
```

**Slackパーマリンク** — `fetch` は `*.slack.com/archives/{channel}/p{ts}` 形式の URL を検出し、HTML スクレイピングではなく Slack Web API へルーティングします。スレッドの親メッセージとリプライが、著者・タイムスタンプのメタデータ付きで保持されます。`SLACK_TOKEN`（User OAuth トークン、`xoxp-…`）が必要です。 各メッセージの未閉鎖コードフェンスを次のリプライの前で閉じます。単独CR改行はLFへ、閉鎖行の終端tabは空白へ変換し、本文中のtabとCRLFは保持します。著者の表示行はフェンス文字をエスケープして改行を空白へ畳みます。100,000 byteでの出力打ち切り時は、追加の閉鎖フェンスも本文予算内に収め、打ち切り注記の前に置きます。開始・閉鎖フェンスを一緒に収められないコードブロックは開始行から省略します。注記とdegradationの前置きは従来どおり本文予算外です。SlackのYAMLマーカーはコード内も中和します。

### `scout repo-tree` — リモートファイル一覧

```sh
scout repo-tree denoland/deno --path cli/ --pattern "*.rs"

  denoland/deno (ref: main)
  files: 42

  cli/args.rs (38.2 KB)
  cli/build.rs (1.1 KB)
  ...
```

```sh
# タグ・ブランチ・コミットSHAを指定
scout repo-tree denoland/deno --ref v2.0.0 --path cli/
```

| フラグ       | 説明                                              |
| ------------ | ------------------------------------------------- |
| `--ref`      | ブランチ、タグ、またはコミットSHA                 |
| `-p, --path` | パスプレフィックスでフィルタ                      |
| `--pattern`  | リポジトリ相対パス全体に当てる glob（`src/*.rs`） |

### `scout repo-read` — リモートファイル読み取り

```sh
scout repo-read facebook/react src/ReactElement.js --lines 1-50
```

```sh
# UTF-8以外のファイルをエンコーディング指定で読む
scout repo-read owner/repo legacy.txt --encoding shift_jis
```

| フラグ        | 説明                                                                                                                                                                                                           |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--ref`       | ブランチ、タグ、またはコミットSHA                                                                                                                                                                              |
| `-l, --lines` | 行範囲: `1-80`、`50-`、または `100`（先頭N行）                                                                                                                                                                 |
| `--encoding`  | 文字エンコーディング（例: `shift_jis`, `euc-jp`, `gbk`）。省略時はUTF-8・Shift_JIS・EUC-JP・GBK・EUC-KRなどマルチバイトを自動検出。windows-1252・ISO-8859-\*等のシングルバイトは `--encoding` で明示指定が必要 |

ファイルが見つからない場合、`error.candidates` にOSA編集距離3以内のパスを最大3件提示します（隣接文字の入れ替えを含む）。候補は補助情報で、tree取得と照合には合わせて5秒の予算を設けています。treeが4,096件を超える場合（ディレクトリを含む）、対象または候補がUnicode文字数で512文字を超える場合、距離計算が1,000,000セルを超える場合は候補を省略します。元のnot-foundエラー（終了66）は維持し、正常なファイル読み取りにはこの上限を適用しません。

### `scout repo-overview` — リポジトリ概要

```sh
scout repo-overview denoland/deno
```

リポジトリのメタデータ、README、GitHub が先頭に返すオープンな Issue 5 件と PR 5 件、最新のリリース 3 件。リポジトリの存在確認後、残りを並列取得します。

Markdown 出力では、Issue・PR・リリースの見出しが README の内容に埋もれないよう、README を末尾に置きます。README 本文の上限は見出し変換前の 24,000 バイトです。上限を超えると改行または UTF-8 の文字境界で切り詰め、表示したバイト数を示します。scout は YAML マーカーを無効にしたあと、閉じていないコードフェンスを検出した場合はそれを閉じます。

各一覧は先頭の1ページを取得します。リクエストで指定する件数は Issue 5件、PR 5件、リリース3件です。Issue 一覧に含まれる PR を取り除いた後、残りの枠を埋める追加取得は行いません。

全 GitHub コマンドは `owner/repo`、フル URL（`https://github.com/denoland/deno`）、`.git`付き URL を受け付けます。

## 仕組み

| コマンド | 仕組み                                                                                                                                                         |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Research | 選択した検索先の上位 N ページを5件ずつ並行して取得し、レポートにまとめる |
| Fetch    | SSRF多層防御（下記参照）                                                                                                                                       |
| Search   | Parallel は `POST /v1/search` に `x-api-key` を付け、元のクエリを `search_queries` に入れて `fast` モードで検索する。Brave は `GET /res/v1/web/search` に `X-Subscription-Token` を付け、元のクエリを `q` に入れる |
| GitHub   | Git Trees APIでツリー全体を取得 → クライアント側でglobフィルタリング。大きなファイルにはContents APIのblobフォールバック                                       |

### Fetchパイプライン

```text
URL検証 → DNS事前チェック → ダウンロード（リダイレクトの各ホップで SSRF チェック） → リダイレクト後再チェック → Readability → Markdown
```

リテラルなプライベート/ループバック IP は URL 検証時と各リダイレクトホップで、全モード共通に拒否します。既定の直接接続モードでは、scout 自身がホストを解決・接続し、接続時の IP を再検証することで、事前チェックと実接続の間の DNS リバインディングの穴を塞ぎます。標準のプロキシ環境変数（`HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY`）が設定されている場合は、そのプロキシ経由で fetch します。この場合もリテラルなプライベート/ループバック宛先は各ホップで拒否し続けますが、scout 自身の DNS 解決は行わず、名前解決に基づく防御（DNS リバインディングを含む）はプロキシの egress control へ委譲します。エラーメッセージ中のクレデンシャルは除去します。サイズ上限は Limitations を参照してください。

## アーキテクチャ

```text
src/
├── main.rs              バイナリのエントリーポイント（lib.rs を呼ぶ）
├── lib.rs               CLI の起動処理
├── cli.rs               CLI 定義（clap）
├── tools/               コマンドハンドラー、パラメータ、エラー型
├── search.rs            検索先と言語の指定
├── search/engine.rs     検索結果の取り扱い、ページの取得、レポートの作成
├── parallel.rs          Parallel Search API クライアントとレスポンス型
├── fetch/
│   ├── extractor.rs     Readability記事抽出
│   ├── converter.rs     HTML → Markdown変換
│   └── ssrf.rs          SSRF防御（URL検証、DNS事前チェック）
├── brave/               Brave Search APIクライアントとレスポンス型
├── github/              GitHub APIクライアント（遅延初期化）、ツリーフィルタリング、出力整形
├── slack/               Slackメッセージ取得（スレッド、リプライパーマリンク）
├── envelope.rs          JSON出力エンベロープ
├── markdown.rs          Markdownユーティリティ（見出しシフト、切り詰め、エスケープ）
├── retry.rs             バックオフ付きリトライ（一時エラー、レート制限）
└── redacted.rs          トークン用秘匿ラッパー
```

シングルバイナリで、ランタイム依存はありません。

## 終了コード

[`sysexits.h`](https://man.openbsd.org/sysexits)に GNU coreutils の `timeout` コード（124）、分類不能用の拡張コード（104）、POSIX シグナル規約（128 + シグナル番号）による中断コードを加えた体系です。

| コード | 意味                                                                        |
| ------ | --------------------------------------------------------------------------- |
| 0      | 成功                                                                        |
| 64     | 使い方エラー（引数の解析に失敗、標準入力が 1 MiB を超えるか UTF-8 として読めない、APIキー未設定、HTTP 401/403、ブラウザが見つからない） |
| 65     | データエラー（リポジトリ名・ref・パスが不正、リポジトリのファイルが UTF-8 として読めない、その他の4xx） |
| 66     | Not Found（リポジトリ/ファイルが存在しない、404）                           |
| 70     | 内部エラー（scout側の不変条件違反、想定外のレスポンススキーマ）             |
| 74     | IOエラー（ブラウザでの描画の失敗、`--output` のファイルに書き込めない）     |
| 75     | 一時的失敗（レート制限、5xx、短時間バックオフで再試行可能）                 |
| 104    | 不明（分類不能。発生率上昇は分類カテゴリ不足のシグナル）                    |
| 124    | タイムアウト（リクエスト/転送タイムアウト、より長めのバックオフ推奨）       |
| 130    | SIGINT による中断（128 + 2、例: Ctrl-C）                                    |
| 143    | SIGTERM による中断（128 + 15、例: シェルの timeout、kill デフォルト）       |

## v2への移行ガイド

scout v2.0.0 は検索バックエンドを Gemini Grounding から Brave Search API に切り替えました。env var・出力フォーマット・JSON スキーマすべてが変更されています（破壊的変更）。

**環境変数**

```diff
-export GEMINI_API_KEY="..."
+export BRAVE_SEARCH_API_KEY="..."   # 取得先: https://api-dashboard.search.brave.com/
```

v2.0.0 の `search` と `research` には `BRAVE_SEARCH_API_KEY` が必要でした。現在は `PARALLEL_API_KEY` でも使えます。[環境変数](#環境変数)

**`scout search` の出力**

v1 は Gemini が合成した回答と `**Sources:**` Markdown リストを返していましたが、v2 は装飾なしの生 URL を 1 行ずつ出力します。

```diff
- Claude, developed by Anthropic, offers robust capabilities...
- ---
- **Sources:**
- - [Claude Code](https://vertexaisearch.cloud.google.com/grounding-api-redirect/...)
+ https://www.anthropic.com/claude-code
+ https://docs.anthropic.com/...
```

Sources は実際の到達先 URL（Google のリダイレクト経由ではない）になります。

**`scout research` の出力**

`## Search Result` セクション（Gemini が生成した回答を載せていた箇所）は削除されました。`## Fetched Pages`（ページ本文）、`## Sources`（URL リスト）、および `## Failed URLs`（取得に失敗した source があるときだけ出ます）は維持されます。

現在の検索先ごとの警告と縮退レポートについては、[`scout research`](#scout-research--複数ソース深掘り調査) を参照してください。

**`--json` スキーマ**

- `data.answer` は廃止（v1 では Gemini の回答を載せていた）
- v2.0.0 で `data.sources[i]` の `{url, title}` に `description`（Brave の検索結果のスニペット）が加わりました
- `data.fetched_pages` と `data.failed_urls`（research のみ）は形は変わらず、空のときも `[]` を返す（`null` にはならない）

**削除**

- v2.0.0 で `Lang::apply_to_query` を削除し、クエリ末尾に `(日本語で回答)` や `(answer in English)` を付ける処理を廃止しました。Brave は `search_lang` で言語を指定します
- `--lang auto` のバイリンガル展開: 日本語入力に対する英語クエリの追加発行は廃止。両方必要な場合は呼び出し側で 2 回 `scout` を実行してください

## 制限事項

| 制限                         | 内容                                                                                                                            |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| 検索用の API キーが必要 | `search` と `research` には `PARALLEL_API_KEY` か `BRAVE_SEARCH_API_KEY` が必要 |
| JSレンダリングにChromeが必要 | `fetch` はSPAを自動検出。`--features js-rendering` でビルドするとヘッドレスChrome（CDP）でJSレンダリング。Chrome/Chromiumが必要 |
| GitHubレート制限             | 未認証: 60回/時。トークンあり: 5,000回/時。`repo-overview` の通常経路は存在確認を含め5回、README の blob が必要なら6回。再試行分は別に加算                                        |
| 取得サイズ上限               | ダウンロード10MB、出力100Kバイト                                                                                                |

## ライセンス

MIT
