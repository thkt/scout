[English](README.md) | **日本語**

# scout

Web ページの本文を読み、GitHub リポジトリを調べるための CLI です。検索結果は URL の一覧で、ページ本文や調査レポートは Markdown で返します。

## インストール

Homebrew でインストールし、公開リポジトリのファイルを読んでみます。この例には API キーは不要です。

```sh
brew install thkt/tap/scout
scout repo-read thkt/scout Cargo.toml --lines 1-20
```

macOS と Linux 用のバイナリは [Releases](https://github.com/thkt/scout/releases) から入手できます。ソースからはリポジトリ直下で `cargo install --path .` を実行します。JavaScript を描画するには、ソースからのインストール時に `--features js-rendering` を付けてください。配布バイナリではこの機能が有効です。

[Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) を別途インストールし、実行ファイルを `lightpanda` という名前で `PATH` の通ったディレクトリに置いてください。これで `scout fetch --js URL` を実行できます。別の場所に置く場合は、環境変数 `SCOUT_LIGHTPANDA` に実行ファイルのパスを指定してください。

`fetch` と `research` で PDF のテキストを読むには Poppler が必要です。macOS では `brew install poppler`、Debian や Ubuntu では `apt install poppler-utils` でインストールできます。画像だけの PDF は、先に OCR でテキストに変換してください。

## コマンド

| コマンド | 用途 | 実行例 |
| --- | --- | --- |
| `search` | 検索結果の URL を1行ずつ表示 | `scout search "Rust async runtime"` |
| `fetch` | Web ページの本文を取得 | `scout fetch https://doc.rust-lang.org/book/` |
| `research` | 検索上位のページを取得してレポートにまとめる | `scout research "Rust async runtime" --depth 3` |
| `repo-tree` | 条件に合うファイルを一覧表示 | `scout repo-tree thkt/scout --pattern "*.rs"` |
| `repo-read` | ファイルの指定行を読む | `scout repo-read thkt/scout README.md --lines 1-10` |
| `repo-overview` | 概要、Issue、PR、リリース、README を表示 | `scout repo-overview thkt/scout` |

ページが消えている（HTTP 404 か 410）ときは、`scout fetch URL --wayback` で Internet Archive の保存版を代わりに読めます。出力には保存の時刻と保存版の URL が注記され、終了コードは 1 になります。使える保存版が無いときは、元のエラーを返します。`--wayback` は `--output` と同時に使えません。

論文の DOI の URL（`https://doi.org/...`）が HTTP 401 か 403、ログインや bot 確認の画面を返すときや、転送案内だけが残るときは、`scout fetch URL --oa` で OpenAlex から論文の公開版を探し、読めた最初のものを代わりに読めます。出力には公開版の URL が注記され、終了コードは 1 になります。読める公開版が無いときは、元の結果を返します。`--oa` は `--output` と同時に使えません。

オプションは `scout <command> --help`、タイムアウトや再試行の設定は `scout --help` で確認できます。

## 認証と検索先

`search` と `research` には `PARALLEL_API_KEY` か `BRAVE_SEARCH_API_KEY` が必要です。既定では Parallel の fast モードを使い、Parallel のキーがなく Brave のキーがある場合は Brave を使います。検索が失敗したり結果が少なかったりしても、検索先は自動で変わりません。Brave の結果も見たいときは、検索先を指定して再実行します。

```sh
scout search "Rust async runtime" --provider brave
```

Parallel から欲しいページを得るには、`--objective` に目的を1文で書き、短い検索語を最大5つ渡します。入門記事や Getting Started のように要らないページも、目的の文に書きます。`--lang` を付けると、言語の希望が目的の文の末尾に加わります。Brave には目的を渡す項目がないため、scout は最初の検索語だけで検索し、警告を表示します。

```sh
scout search "tokio cancel safety" "select macro cancel" --objective "Official docs or maintainer posts on which tokio futures are cancel-safe, not beginner tutorials"
```

Parallel で `search` を実行すると、scout は fast モードで1回だけ検索し、最大10件を返します。重複を除いて10件に満たなくなっても、検索し直さずにその件数で返します。

macOS では検索キーを同名のサービスとしてキーチェーンに保存できます。環境変数が未設定か空白だけのときに読み込みます。たとえば次のコマンドは Parallel のキーを対話入力で登録します。

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

GitHub の認証には `GITHUB_TOKEN`、`GH_TOKEN`、`gh auth token` の順で使えるトークンを探します。

## スクリプトで使う

クエリや URL は標準入力からも渡せます。上限は 1 MiB です。`--json` を付けると、どのコマンドも結果を標準出力に1行の JSON で書き出します。完全な結果なら終了コードは 0、部分結果なら 1 です。部分結果には `degraded: true` と理由を示す `degraded_reasons` が付きます。コマンドがエラーになると、診断を標準エラー出力に JSON で書き出します。

```sh
scout search 'Rust async runtime' --json | jq -r '.data.sources[].url'
```

Markdown 出力でも終了コードは同じです。標準出力のパイプが閉じていれば 0、その他の書き込みエラーでは 74 を返します。`research` では `data.failed_urls` で失敗したページを確認できます。検索先の一時エラーが再試行後も続いた場合は、空のレポートに `degraded: true` と理由が付きます。検索が成功して結果が0件だった場合と区別するには `degraded_reasons` を確認してください。

## 終了コード

| コード | 意味 |
| --- | --- |
| 0 | 成功 |
| 1 | 部分結果あり |
| 64 | 使い方エラー（引数の解析に失敗、標準入力が 1 MiB を超えるか UTF-8 として読めない、APIキー未設定、HTTP 401、権限不足による 403、ブラウザが見つからない） |
| 65 | データエラー（リポジトリ名・ref・パスが不正、文字コードが不明、またはその文字コードでファイルを読めない、その他の4xx） |
| 66 | Not Found（リポジトリ/ファイルが存在しない、404） |
| 70 | 内部エラー（scout側の不変条件違反、想定外のレスポンススキーマ） |
| 74 | IOエラー（pdftotext を起動できない、ブラウザでの描画の失敗、`--output` のファイルに書き込めない） |
| 75 | 一時的失敗（レート制限（GitHub のレート制限による 403 を含む）、HTTP 408・429・5xx） |
| 104 | 不明（分類不能。発生率上昇は分類カテゴリ不足のシグナル） |
| 124 | タイムアウト（リクエスト/転送タイムアウト、より長めのバックオフ推奨） |
| 130 | SIGINT による中断（128 + 2、例: Ctrl-C） |
| 143 | SIGTERM による中断（128 + 15、例: シェルの timeout、kill デフォルト） |

[形式検証](verification/) · [MIT ライセンス](LICENSE)
