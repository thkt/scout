[English](README.md) | **日本語**

# scout

Web ページを検索し、原文を読むための CLI です。検索結果は URL の一覧で、ページ本文は Markdown で返します。

## v6.0.0 の破壊的変更

- 検索は Parallel 専用です。`--provider` を外し、Brave のキーだけを使っていた場合は `PARALLEL_API_KEY` を設定してください。
- `fetch` の Markdown 表示で 100,000 バイトを超えても出力を打ち切らなくなりました。表示する本文の長さだけで終了コード 1 になることもありません。取得と PDF テキスト抽出の上限は変わりません。
- `--evidence` から `body_sha256`、`citations[].sha256`、`quality.markdown_truncated` を削除しました。引用位置は引き続き UTF-8 のバイト単位です。

## v5.1.0 の破壊的変更

Scout 5.1.0 では、5.0.0 で使えたコマンドの一部を廃止しました。`research` の代わりに `search` で候補を選び、`fetch --json` で読みます。GitHub の `repo-overview`、`repo-tree`、`repo-read` に相当する操作には `gh repo view` や `gh api` を使えます。`doctor` は廃止しました。手元のバイナリが対応するコマンドは `scout --help` で確認できます。

`fetch` は本文を抽出し、見出しの階層を保ちます。目次や本文外の日付、注意書きは `fetch --raw` で確認できます。文字コード変換後の原文は `fetch --raw --json` の `data.source` に入ります。

## v4 からの移行

- `fetch` はブラウザーを自動で起動しなくなりました。JavaScript が必要なページでは、`scout fetch --js URL` を実行してください。
- 終了コード 1 でも標準出力を残し、警告を確認してください。出典と引用位置は `--evidence` で取得できます。
- `--json` でも、本文が空の場合や、ログイン画面、画像中心のページ、PDF の文字化けを検出した場合は終了コード 1 になることがあります。スクリプトでは結果を使う前に `degraded_reasons` を確認してください。
- ソースからビルドするには Rust 1.101.0 以降が必要です。
- 以前の動作は [v4.0.2 のガイド](https://github.com/thkt/scout/blob/v4.0.2/README.ja.md) に記載しています。

## インストール

Homebrew でインストールし、Web ページを読んでみます。この例には API キーは不要です。

```sh
brew install thkt/tap/scout
scout fetch https://doc.rust-lang.org/book/
```

macOS と Linux 用のバイナリは [Releases](https://github.com/thkt/scout/releases) から入手できます。ソースからはリポジトリ直下で `cargo install --locked --path .` を実行します。JavaScript を描画するには、ソースからのインストール時に `--features js-rendering` を付けてください。配布バイナリではこの機能が有効です。

[Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) を別途インストールし、実行ファイルを `lightpanda` という名前で `PATH` の通ったディレクトリに置いてください。これで `scout fetch --js URL` を実行できます。別の場所に置く場合は、環境変数 `SCOUT_LIGHTPANDA` に実行ファイルのパスを指定してください。

`fetch` で PDF のテキストを読むには Poppler が必要です。macOS では `brew install poppler`、Debian や Ubuntu では `apt install poppler-utils` でインストールできます。画像だけの PDF は、先に OCR でテキストに変換してください。

`fetch` は PDF 入力を 64,000,000 バイト、抽出した UTF-8 テキストを 10,000,000 バイトまで受け付けます。大型 PDF は処理時間とメモリ消費が増えるため、必要な章の分割版があればそちらを利用してください。

### Ubuntu 24.04 でソースからビルドする

Rust 1.101.0 以降と Cargo を用意してください。x86_64 と ARM64 のどちらでも、リポジトリ直下で次のコマンドを実行すると、配布バイナリと同じ機能を有効にしてビルドできます。

```sh
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config
cargo build --locked --release --features js-rendering
./target/release/scout --version
```

インストールするには `cargo install --locked --path . --features js-rendering` を実行します。JavaScript の描画が不要なら `--features js-rendering` を省略できます。Lightpanda は JavaScript の描画時、Poppler は PDF のテキスト抽出時にのみ必要です。

## コマンド

| コマンド | 用途 | 実行例 |
| --- | --- | --- |
| `search` | 検索結果の URL を1行ずつ表示 | `scout search "Rust async runtime"` |
| `fetch` | Web ページの本文を取得 | `scout fetch https://doc.rust-lang.org/book/` |

PDF は通常、読み順に沿ってテキストを抽出します。表の項目と値が別々の行に分かれたら、`scout fetch URL --raw --pages 1` で 1 ページ目の列配置を保ったテキストを取得し、等幅フォントで確認します。配置は近似なので、結合セルは元の PDF と照合してください。

`scout fetch URL --pages 120-135 --evidence` は PDF の 120〜135 ページを抽出します。1 ページだけなら `--pages 120` と指定します。PDF 全体をダウンロードするため、通信量と入力上限は変わりません。引用には元のページ番号を使います。指定した末尾より前に PDF が終わった場合は、抽出できた本文と `PDF_RANGE_INCOMPLETE` を返し、終了 1 になります。Poppler が開始ページの範囲外を報告した場合は終了 65 です。`--oa --pages` は DOI の確認画面や転送案内を経由しても、PDF だけを採用します。

`fetch` は通常、JavaScript を実行せずに取得したページを読みます。警告が出なくても、見出しやリンクしか取れていない場合があります。必要な本文が見当たらなければ、初回の結果を残し、`scout fetch --js URL` で再取得した結果と比較してください。`--js` はページの読み込み後、通信が落ち着くまで最大3秒待ちます。取得期限が近い場合は待機を短縮します。DOM の読み取りとブラウザーの終了にも取得時間の一部を使います。描画に失敗するとエラーを返します。

画面上の本文が短い場合、Scout は JSON-LD から記事本文を探し、ページの文言を残したまま末尾に補います。JSON-LD に複数の記事がある場合は、取得先の最終 URL と一致する記事を一つに絞れたときだけ使います。記事が一つでも、別の URL を指す場合は使いません。GitHub ではファイルのソースコードを復元します。Issue では元の投稿と取得した HTML に含まれる返信を順に読み取ります。追加読み込みが必要な返信は含みません。

HTML の原文を確認するには `scout fetch --raw --json URL` を実行し、`data.source` を読みます。HTML とテキストでは、文字コードを変換した後、Markdown に加工する前の文字列が入ります。空白、改行、コメント、非表示要素、スクリプトも含むので、実行せずデータとして扱ってください。`--js` を併用すると描画後の HTML が入ります。PDF にはこのフィールドはありません。`--raw --evidence` でも取得できます。引用位置は `data.markdown` に対するものです。

通常の HTML では、本文として指定された `main` または `role="main"` を読みます。指定がなければ単独の `article` を使います。候補が複数あるか、どちらもなければページ全体を使います。通常の抽出では `nav` を省き、相対リンクを解決します。本文外の注意書き、目次、更新日を確認するには `--raw` を使ってください。記事の復元と相対リンクの解決も省きます。

セル結合を指定した表は、行と列の対応を保つため HTML のコードブロックで示します。どちらの Markdown でも非表示要素を除き、コードの中にはリンクや強調の記法を入れません。表の外の `pre` では、文字のある別ページへのリンクをブロックの直後に残します。

通常の HTML の `provenance.extraction` は `document` です。従来の `readability`、`raw_fallback` と警告 `READABILITY_FALLBACK` は出力しません。

出典を自分で選ぶときは、`search` で候補を確認し、必要な URL ごとに `fetch --json` で抽出した全文を保存します。次の例は Python 公式ガイドの最終 URL と警告を確認し、ソートの安定性に関する行だけを読みます。

```sh
scout search "Python list sort" "sorted sort stability" --lang en
scout fetch https://docs.python.org/3/howto/sorting.html --json > sorting.json
jq -r '.data.url, (.degraded_reasons // [] | tostring)' sorting.json
jq -r '.data.markdown' sorting.json | grep -in -C 2 'stable'
```

本文が空で、HTML に同一オリジンへの 0 秒転送がある場合、`fetch` は転送先を 1 回だけ取得します。転送先の本文が読めなければ元の転送案内と警告を残します。その場合は別の候補を開きます。比較対象の公式資料が候補にない場合は、その製品名で再検索します。引用位置も必要なら `--json` の代わりに `--evidence` を使います。

ページが消えている（HTTP 404 か 410）ときは、`scout fetch URL --wayback` で Internet Archive の保存版を代わりに読めます。出力には実際に読んだ保存版の URL と保存時刻（特定できなければ不明） が注記され、終了コードは 1 になります。使える保存版が無いときは、元のエラーを返します。`--wayback` は `--output` と同時に使えません。

論文の DOI の URL（`https://doi.org/...`）が HTTP 401 か 403、ログインや bot 確認の画面を返すときや、転送案内だけが残るときは、`scout fetch URL --oa` で OpenAlex から論文の公開版を最大3件試します。読めた候補のうち、指定した DOI と一致するか DOI の記載がない最初のものを採用します。制限時間内に異なる DOI の公開版しか読めなかった場合は、最初の公開版に `DOI_MISMATCH` 警告を付けて返します。`--evidence` では DOI の不一致で見送った候補を `doi_mismatch` と記録します。出力には公開版の URL が注記され、終了コードは 1 になります。読める公開版が無いときは、元の結果を返します。`--oa` は `--output` と同時に使えません。

オプションは `scout <command> --help`、タイムアウトや再試行の設定は `scout --help` で確認できます。

## 検索の認証と使い方

`search` は Parallel の fast モードを使います。`PARALLEL_API_KEY` を設定してください。

Parallel には短い検索語句を最大5つ渡せます。資料の種類が重要なら `--objective` で指定します。仕様なら公式文書を、実際に困った点を知りたいなら `--objective "自分で使った人が具体的な経験や困った点を語る投稿を探す。公式文書や宣伝は除く。"` のように指定します。`--lang` を付けると、言語の希望が目的の文の末尾に加わります。

Google Cloud の同じ文書に複数の言語版がある場合、`--lang ja` では `hl=ja`、`--lang en` では `hl=en` の URL を優先します。指定した言語版がなければ、取得できた候補を残します。既定の `auto` では、日本語版よりも英語版または言語指定のない URL を優先します。

共同発表は `site:` で 1 社に絞らず、表題やテーマと発表年で探します。ある会社の PDF を読めない場合は、連名の他社のサイトや発表元名義の配信記事を確認します。同じ発表の掲載先が複数あっても、根拠は 1 件です。

初報と続報には、発表時期や資料名を入れた検索語句を1つずつ使います。たとえば障害の初報（`outage update`）と事後報告（`post-incident review`）です。同じ報告の HTML と PDF は1件と数え、各時点の本文で原因や条件の違いを確かめます。

```sh
scout search "METR 2025 experienced developers productivity" "METR 2026 developer speedup selection bias" --objective "Find the two original METR blog posts excluding commentary."
```

解説や追試しか見つからないときは、参考文献から原論文の題名と著者を拾い、題名に `pdf` を加えて再検索します。図から数値を読み取れないときは、論文名に `appendix` や `table` を加えて検索し、著者・版・集計期間を照合してから、数値を確認できた版を引用します。

特定の版を調べるときは、検索語に版を入れ、結果の URL も確認してください。版や言語が違っても同じ正規 URL を宣言するページがあります。Scout はパスが異なる候補を、最終 URL が一致しない限り別々に残します。そのため、同じ記事への別のリンクも残ることがあります。

URL が `current` や `latest` で本文に版番号がなければ、`scout fetch --raw <URL>` でページのタイトルや版の案内も確認できます。版を特定できない場合は、確認できた URL と取得日を記録してください。

Parallel で `search` を実行すると、scout は fast モードで1回だけ検索し、最大10件を返します。重複を除いて10件に満たなくなっても、検索し直さずにその件数で返します。

macOS では検索キーを同名のサービスとしてキーチェーンに保存できます。環境変数が未設定か空白だけのときに読み込みます。たとえば次のコマンドは Parallel のキーを対話入力で登録します。

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

## スクリプトで使う

クエリや URL は標準入力からも渡せます。上限は 1 MiB です。`--json` を付けると、どのコマンドも結果を標準出力に1行の JSON で書き出します。終了コード 0 は処理の成功を示します。質問の答えが本文にあるかは別途確認してください。部分結果なら 1 です。部分結果には `degraded: true` と理由を示す `degraded_reasons` が付きます。コマンドがエラーになると、標準エラー出力には既定で診断の JSON だけを書き出します。`RUST_LOG` を設定するとログも混ざることがあります。

URL だけでは候補を見分けにくいときは、検索結果を保存してタイトルと URL を並べます。タイトルが空か曖昧なら、保存した JSON でその候補の `description` を確認します。回答の根拠は原典の本文で確かめてください。

```sh
scout search 'Rust async runtime' --json > search.json
jq -r '.data.sources[] | [.title, .url] | @tsv' search.json
```

取得に失敗したり、必要な根拠が見つからなかったりしたら、再検索の前に保存済みの `data.sources` で残りの候補を確認します。たとえば、提供元が別の公式サイトにも手順を掲載している場合があります。選んだ URL を `scout fetch` で開きます。

`fetch` は通常の Markdown 表示でも抽出した全文を出力します。標準出力のパイプが閉じていれば 0、その他の書き込みエラーでは 74 を返します。

## 出典と取得結果を確認する

`--evidence` を付けると JSON 形式で出力します。`--json` は省略できます。本文が空か空白だけなら、`--evidence` がなくても終了 1（`EMPTY_CONTENT`）になります。画像が中心のページと転送案内は別に判定します。画像保存用の `--output` とは併用できません。

```sh
scout fetch https://doi.org/10.1016/j.cell.2020.02.052 --oa --evidence
```

`fetch` の `data.evidence` には出典と警告、続いて引用一覧が入ります。
公開日を取得できた場合、`provenance.published_at_source` に `published_at` の取得元（`meta:article:published_time` や `json_ld:datePublished` など）が入ります。記事に表示された日付と異なることがあるため、本文と照合してください。

HTML の head に言語別のページが指定されている場合、`provenance.language_alternates` に `hreflang` と解決済みの HTTP(S) URL が並びます。Scout はリンク先の自動取得や原典の判定を行いません。必要な版を選んで `fetch` で確認します。

保存した JSON で最終 URL と警告を確認し、Python 公式資料から `extendleft` の説明を探します。

```sh
scout fetch https://docs.python.org/3/library/collections.html --evidence > page.json
python3 - <<'PY'
import json
with open("page.json") as f:
    report = json.load(f)
print(report.get("degraded_reasons", []))
page = report["data"]
evidence = page["evidence"]
url = evidence["provenance"]["final_url"]
if url != "https://docs.python.org/3/library/collections.html" or evidence["quality"]["warnings"]:
    raise SystemExit("Check the final URL and warnings")
body = page["markdown"].encode("utf-8")
for c in evidence["citations"]:
    chunk = body[c["start_byte"]:c["end_byte"]]
    if b"extendleft" in chunk:
        print(url, c["kind"], c["number"], chunk.decode("utf-8"))
        raise SystemExit(0)
raise SystemExit("No citation matched")
PY
```

- `POSSIBLE_ACCESS_WALL` はアクセス制限の可能性がある場合に本文を残して警告します。この警告だけで OpenAlex の検索を始めることはありません。
- DOI は有効な `citation_doi` を `dc.identifier` より優先します。優先した項目に複数の異なる DOI がある場合は `AMBIGUOUS_DOI` で警告し、`declared_doi` を未確定のまま候補に残します。
- `EMPTY_MAIN` は、表示対象の `<main>` や `role="main"` のいずれにも読み取れる本文がなく、ほかの場所にテキストが残った場合の警告です。JavaScript の描画後も起こります。ナビゲーションやフッターを確認できるよう Markdown は残し、引用一覧は空にします。`--evidence` なしでも終了 1 になります。
- `fetch` の `attempts` は実際に試した取得元の種類、HTTP ステータス（不明なら null）、結果を順に示します。取得失敗時は標準エラーの `error.attempts` に残ります。OpenAlex の版が分かる場合は投稿稿・受理稿・出版版を注記します。
- 空の公開版は `empty_content` として次の候補に進みます。利用できる候補がなかった場合は `openalex_lookup` または `wayback_lookup` の結果で、`no_candidates`、HTTP エラー、通信障害、応答形式の異常、時間切れを区別します。
- DOI 指定時の `provenance.doi` は元の DOI です。ページに DOI の宣言があれば `declared_doi` に保持し、大文字小文字を除いて異なる場合は `DOI_MISMATCH` で知らせます。引用前に論文を照合してください。
- 本文処理が失敗しても受信済みの HTTP ステータスを残します。429・503 で有効な `Retry-After` を受け取ると、`fetch` は `--evidence` がなくてもエラーの `next_step` に待ち時間を秒数で示します。`--evidence` では `attempts[]` の `retry_after_secs` に秒数で示します。自動再試行は追加しません。
- `quality.garbled_pages` は文字化けが疑われる PDF ページの番号です（最大 4,096 件）。1 ページでも検出すると `PDF_TEXT_GARBLED` と終了コード 1 を返します。
- `provenance` に指定 URL、採用した版の取得先、HTTP 転送後の最終 URL、抽出方法、JS 描画の結果を記録します。HTTP ステータス、メディア型、ETag、Last-Modified は描画前の応答に基づきます。公開日時と更新日時はページ側の申告です。OpenAlex が示す版や保存版の時刻も取得できれば記録します。不明な値は null です。日時の形式は検証しません。JSON-LD の `dateModified` は空白だけでもそのまま返します。
- `quality.warnings` はページごとの警告です。有料を示す記事メタデータ（`PAYWALL`）、HTTP 206、部分応答を示す有効な `Content-Range`（総サイズ不明でも先頭欠落が分かる場合を含む）、購読を求めて途切れた本文（`PARTIAL_CONTENT`）、空の本文（`EMPTY_CONTENT`）、スクリプトやアプリの痕跡があり、本文が空か読み込み中・有効化の案内だけのページ（`JS_REQUIRED`）、転送案内（`REDIRECT_NOTICE`）、.pdf のパスに対する PDF 以外の応答（`CONTENT_MISMATCH`）を区別します。`INVISIBLE_CONTROLS` は一部の不可視制御文字、`SUSPICIOUS_INSTRUCTIONS` は非表示要素を含めて特定の指示文を検出します。誤検出や見落としはあり得ます。警告は最上位にも反映し、終了コードは 1 になります。外部の本文は未検証のデータとして扱い、Scout の `notes` と区別してください。
- `citations` には見出し、段落、ブロック、PDF のページ、行の番号を 1 から記録します。見出しには階層も付きます。JSON 内の各ページの `markdown` を UTF-8 に変換し、`start_byte` 以上 `end_byte` 未満を切り出すと引用できます。空白だけの行と、表示文字のないリンクだけで構成された HTML の段落は引用一覧から省きます。元の番号と Markdown 本文は変わりません。PDF の空白ページと改ページは保持します。引用位置は最大 4,096 件で、超過時は `citations_truncated` が true になります。 `body_start_byte` は先頭のメタデータを除く本文の開始位置です。

## 終了コード

| コード | 意味 |
| --- | --- |
| 0 | 成功。結論を出す前に、出典に根拠があるか確認してください。 |
| 1 | 部分結果あり |
| 64 | 使い方エラー（引数の解析に失敗、標準入力が 1 MiB を超えるか UTF-8 として読めない、APIキー未設定、HTTP 401、権限不足による 403、ブラウザが見つからない） |
| 65 | データエラー（入力が不正、その他の 4xx） |
| 66 | Not Found（404） |
| 70 | 内部エラー（scout側の不変条件違反、想定外のレスポンススキーマ） |
| 74 | IOエラー（pdftotext を起動できない、ブラウザでの描画の失敗、`--output` のファイルに書き込めない） |
| 75 | 一時的失敗（レート制限、HTTP 408・429・5xx） |
| 104 | 不明（分類不能。発生率上昇は分類カテゴリ不足のシグナル） |
| 124 | タイムアウト（リクエスト/転送タイムアウト、より長めのバックオフ推奨） |
| 130 | SIGINT による中断（128 + 2、例: Ctrl-C） |
| 143 | SIGTERM による中断（128 + 15、例: シェルの timeout、kill デフォルト） |

[形式検証](verification/) · [MIT ライセンス](LICENSE)
