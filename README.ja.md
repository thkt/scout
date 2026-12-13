[English](README.md) | **日本語**

# scout

Web ページの本文を読み、GitHub リポジトリを調べるための CLI です。検索結果は URL の一覧で、ページ本文や調査レポートは Markdown で返します。

## v4 からの移行

- `fetch` と `research` はブラウザーを自動で起動しなくなりました。JavaScript が必要なページでは、`scout doctor` で Lightpanda を確認してから `scout fetch --js URL` を実行してください。
- `fetch` の Markdown 表示が途中で切れると終了コード 1 を返します。終了コード 1 でも標準出力を残し、警告を確認してください。抽出した全文は `--json` で、出典と引用位置も必要なときは `--evidence` で取得できます。
- `--json` でも、本文が空の場合や、ログイン画面、画像中心のページ、PDF の文字化けを検出した場合は終了コード 1 になることがあります。スクリプトでは結果を使う前に `degraded_reasons` を確認してください。
- ソースからビルドするには Rust 1.100.1 以降が必要です。
- 以前の動作は [v4.0.2 のガイド](https://github.com/thkt/scout/blob/v4.0.2/README.ja.md) に記載しています。

## インストール

Homebrew でインストールし、公開リポジトリのファイルを読んでみます。この例には API キーは不要です。

```sh
brew install thkt/tap/scout
scout repo-read thkt/scout Cargo.toml --lines 1-20
```

macOS と Linux 用のバイナリは [Releases](https://github.com/thkt/scout/releases) から入手できます。ソースからはリポジトリ直下で `cargo install --path .` を実行します。JavaScript を描画するには、ソースからのインストール時に `--features js-rendering` を付けてください。配布バイナリではこの機能が有効です。

[Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) を別途インストールし、実行ファイルを `lightpanda` という名前で `PATH` の通ったディレクトリに置いてください。これで `scout fetch --js URL` を実行できます。別の場所に置く場合は、環境変数 `SCOUT_LIGHTPANDA` に実行ファイルのパスを指定してください。

`fetch` と `research` で PDF のテキストを読むには Poppler が必要です。macOS では `brew install poppler`、Debian や Ubuntu では `apt install poppler-utils` でインストールできます。画像だけの PDF は、先に OCR でテキストに変換してください。

`fetch` は PDF 入力を 64,000,000 バイトまで受け付けます。複数の資料を並行取得する `research` の PDF 入力と、両コマンドで抽出した UTF-8 テキストの上限は、各資料につき 10,000,000 バイトです。大型 PDF は処理時間とメモリ消費が増えるため、必要な章の分割版があればそちらを利用してください。

## コマンド

| コマンド | 用途 | 実行例 |
| --- | --- | --- |
| `search` | 検索結果の URL を1行ずつ表示 | `scout search "Rust async runtime"` |
| `fetch` | Web ページの本文を取得 | `scout fetch https://doc.rust-lang.org/book/` |
| `research` | 検索上位のページを抜粋して一覧表示 | `scout research "Rust async runtime" --depth 3` |
| `repo-tree` | 条件に合うファイルを一覧表示 | `scout repo-tree thkt/scout --pattern "*.rs"` |
| `repo-read` | ファイルの指定行を読む | `scout repo-read thkt/scout README.md --lines 1-10` |
| `doctor` | ローカルの実行環境を確認 | `scout doctor --json` |
| `repo-overview` | 概要、Issue、PR、リリース、README を表示 | `scout repo-overview thkt/scout` |

`scout doctor` は外部に接続せず、JS 描画機能の有無、pdftotext と Lightpanda のバージョン、検索と GitHub の認証用環境変数が設定されているかを表示します。値の表示、認証の検証、Keychain や gh への問い合わせは行いません。任意ツールが使えない場合も診断は成功します。タイムアウトや再試行回数の設定に誤りがある場合、`data.invalid_settings` に設定名と許容範囲を列挙します。設定値は表示しません。ほかのコマンドは従来どおり終了 64 で停止します。

PDF は通常、読み順に沿ってテキストを抽出します。表の項目と値が別々の行に分かれたら、`scout fetch URL --raw --pages 1` で 1 ページ目の列配置を保ったテキストを取得し、等幅フォントで確認します。配置は近似なので、結合セルは元の PDF と照合してください。

`scout fetch URL --pages 120-135 --evidence` は PDF の 120〜135 ページを抽出します。1 ページだけなら `--pages 120` と指定します。PDF 全体をダウンロードするため、通信量と入力上限は変わりません。引用には元のページ番号を使います。指定した末尾より前に PDF が終わった場合は、抽出できた本文と `PDF_RANGE_INCOMPLETE` を返し、終了 1 になります。Poppler が開始ページの範囲外を報告した場合は終了 65 です。`--oa --pages` は DOI の確認画面や転送案内を経由しても、PDF だけを採用します。

`fetch` と `research` は通常、JavaScript を実行せずに取得したページを読みます。警告が出なくても、見出しやリンクしか取れていない場合があります。必要な本文が見当たらなければ、初回の結果を残し、`scout fetch --js URL` で再取得した結果と比較してください。描画に失敗するとエラーを返します。

画面上の本文が短い場合、Scout は JSON-LD から記事本文を探します。JSON-LD に複数の記事がある場合は、取得先の最終 URL と一致する記事を一つに絞れたときだけ使います。記事が一つでも、別の URL を指す場合は使いません。GitHub ではファイルのソースコードを復元します。Issue では元の投稿と取得した HTML に含まれる返信を順に読み取ります。追加読み込みが必要な返信は含みません。`--raw` を付けると、これらの復元と Readability による抽出を省きます。どちらのモードでも非表示の HTML 要素を除きます。

出典を自分で選ぶときは、`search` で候補を確認し、必要な URL ごとに `fetch --json` で抽出した全文を保存します。次の例は Python 公式ガイドの最終 URL と警告を確認し、ソートの安定性に関する行だけを読みます。

```sh
scout search "Python list sort" "sorted sort stability" --lang en
scout fetch https://docs.python.org/3/howto/sorting.html --json > sorting.json
jq -r '.data.url, (.degraded_reasons // [] | tostring)' sorting.json
jq -r '.data.markdown' sorting.json | grep -in -C 2 'stable'
```

本文が空で、HTML に同一オリジンへの 0 秒転送がある場合、`fetch` と `research` は転送先を 1 回だけ取得します。転送先の本文が読めなければ元の転送案内と警告を残します。その場合は別の候補を開きます。比較対象の公式資料が候補にない場合は、その製品名で再検索します。引用位置やハッシュも必要なら `--json` の代わりに `--evidence` を使います。

上位の資料をまとめて見るには `research` を使います。Markdown では長いページの後半から最大2か所を抜粋することがあります。Parallel は複数の検索語句、Brave は最初の語句だけを使います。終了コードが 0 でも `[…]` や `truncated` は省略を示します。`research --json` の `data.fetched_pages[].markdown` には各ページの抽出全文が入ります。

`research` は取得先のURLがクエリを除いて同じで、読み取れた本文も一致するとき、先頭の1件を残して次の候補を取得します。再検索はしません。別のURLに同じ本文が掲載されている場合は、`--evidence` の `data.source_overlaps` で重複を確認できます。

ページが消えている（HTTP 404 か 410）ときは、`scout fetch URL --wayback` で Internet Archive の保存版を代わりに読めます。出力には実際に読んだ保存版の URL と保存時刻（特定できなければ不明） が注記され、終了コードは 1 になります。使える保存版が無いときは、元のエラーを返します。`--wayback` は `--output` と同時に使えません。

論文の DOI の URL（`https://doi.org/...`）が HTTP 401 か 403、ログインや bot 確認の画面を返すときや、転送案内だけが残るときは、`scout fetch URL --oa` で OpenAlex から論文の公開版を探し、読めた最初のものを代わりに読めます。出力には公開版の URL が注記され、終了コードは 1 になります。読める公開版が無いときは、元の結果を返します。`--oa` は `--output` と同時に使えません。

オプションは `scout <command> --help`、タイムアウトや再試行の設定は `scout --help` で確認できます。

## 認証と検索先

`search` と `research` には `PARALLEL_API_KEY` か `BRAVE_SEARCH_API_KEY` が必要です。既定では Parallel の fast モードを使い、Parallel のキーがなく Brave のキーがある場合は Brave を使います。検索が失敗したり結果が少なかったりしても、検索先は自動で変わりません。Brave の結果も見たいときは、検索先を指定して再実行します。

```sh
scout search "Rust async runtime" --provider brave
```

Parallel には短い検索語句を最大5つ渡せます。資料の種類が重要なら `--objective` で指定します。仕様なら公式文書を、実際に困った点を知りたいなら `--objective "自分で使った人が具体的な経験や困った点を語る投稿を探す。公式文書や宣伝は除く。"` のように指定します。`--lang` を付けると、言語の希望が目的の文の末尾に加わります。Brave には目的を渡す項目がないため、scout は最初の検索語だけで検索し、警告を表示します。

共同発表は `site:` で 1 社に絞らず、表題やテーマと発表年で探します。ある会社の PDF を読めない場合は、連名の他社のサイトや発表元名義の配信記事を確認します。同じ発表の掲載先が複数あっても、根拠は 1 件です。

初報と続報には、発表時期や資料名を入れた検索語句を1つずつ使います。たとえば障害の初報（`outage update`）と事後報告（`post-incident review`）です。同じ報告の HTML と PDF は1件と数え、各時点の本文で原因や条件の違いを確かめます。

```sh
scout search --provider parallel "METR 2025 experienced developers productivity" "METR 2026 developer speedup selection bias" --objective "Find the two original METR blog posts excluding commentary."
```

解説や追試しか見つからないときは、参考文献から原論文の題名と著者を拾い、題名に `pdf` を加えて再検索します。図から数値を読み取れないときは、論文名に `appendix` や `table` を加えて検索し、著者・版・集計期間を照合してから、数値を確認できた版を引用します。

特定の版を調べるときは、検索語に版を入れ、結果の URL も確認してください。版や言語が違っても同じ正規 URL を宣言するページがあります。Scout はパスが異なる候補を、最終 URL が一致しない限り別々に残します。そのため、同じ記事への別のリンクも残ることがあります。

URL が `current` や `latest` で本文に版番号がなければ、`scout fetch --raw <URL>` でページのタイトルや版の案内も確認できます。版を特定できない場合は、確認できた URL と取得日を記録してください。

Parallel で `search` を実行すると、scout は fast モードで1回だけ検索し、最大10件を返します。重複を除いて10件に満たなくなっても、検索し直さずにその件数で返します。

macOS では検索キーを同名のサービスとしてキーチェーンに保存できます。環境変数が未設定か空白だけのときに読み込みます。たとえば次のコマンドは Parallel のキーを対話入力で登録します。

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

GitHub の認証には `GITHUB_TOKEN`、`GH_TOKEN`、`gh auth token` の順で使えるトークンを探します。

## スクリプトで使う

クエリや URL は標準入力からも渡せます。上限は 1 MiB です。`--json` を付けると、どのコマンドも結果を標準出力に1行の JSON で書き出します。終了コード 0 は処理の成功を示します。質問の答えが本文にあるかは別途確認してください。部分結果なら 1 です。部分結果には `degraded: true` と理由を示す `degraded_reasons` が付きます。コマンドがエラーになると、標準エラー出力には既定で診断の JSON だけを書き出します。`RUST_LOG` を設定するとログも混ざることがあります。

URL だけでは候補を見分けにくいときは、検索結果を保存してタイトルと URL を並べます。タイトルが空か曖昧なら、保存した JSON でその候補の `description` を確認します。回答の根拠は原典の本文で確かめてください。

```sh
scout search 'Rust async runtime' --json > search.json
jq -r '.data.sources[] | [.title, .url] | @tsv' search.json
```

取得に失敗したり、必要な根拠が見つからなかったりしたら、再検索の前に保存済みの `data.sources` で残りの候補を確認します。たとえば、提供元が別の公式サイトにも手順を掲載している場合があります。選んだ URL を `scout fetch` で開きます。

`fetch` の Markdown 表示は注記を含めて 100,000 バイトを超えると、途中で切った位置を末尾に示し、終了コード 1 を返します。`--json` と `--evidence` は抽出した全文を返すため、表示上の省略だけでは終了コードは変わりません。標準出力のパイプが閉じていれば 0、その他の書き込みエラーでは 74 を返します。`research` では `data.failed_urls` で失敗したページを確認できます。検索先の一時エラーが再試行後も続いた場合は、空のレポートに `degraded: true` と理由が付きます。検索が成功して結果が0件だった場合と区別するには `degraded_reasons` を確認してください。

## 出典と取得結果を確認する

`--evidence` を付けると JSON 形式で出力します。`--json` は省略できます。本文が空か空白だけなら、`--evidence` がなくても終了 1（`EMPTY_CONTENT`）になります。画像が中心のページと転送案内は別に判定します。画像保存用の `--output` とは併用できません。

```sh
scout fetch https://doi.org/10.1016/j.cell.2020.02.052 --oa --evidence
scout research "Rust async runtime" --depth 3 --evidence
scout repo-read thkt/scout Cargo.toml --lines 1-20 --evidence
```

`fetch` は `data.evidence`、`research` は各ページの `data.fetched_pages[].evidence` を確認します。

各ページの出典と警告は引用一覧より先に出力されます。複数ページの最終 URL と警告だけを確認するには、保存した JSON を次のように絞り込みます。

```sh
jq -c '.data.fetched_pages[].evidence | {url: .provenance.final_url, warnings: .quality.warnings}' research.json
```

公開日を取得できた場合、`provenance.published_at_source` に `published_at` の取得元（`meta:article:published_time` や `json_ld:datePublished` など）が入ります。記事に表示された日付と異なることがあるため、本文と照合してください。

HTML の head に言語別のページが指定されている場合、`provenance.language_alternates` に `hreflang` と解決済みの HTTP(S) URL が並びます。Scout はリンク先の自動取得や原典の判定を行いません。必要な版を選んで `fetch` で確認します。

長い JSON はファイルに保存し、最終 URL と引用の本文を照合します。次の例は、警告のない Zenn 公式記事から `=250x` の使用例を探します。別の著者の記事にしか見つからない場合や、該当する引用がない場合は Python が終了 1 を返します。ハッシュで確認できるのは切り出した範囲の一致だけです。

```sh
scout research "Zenn Markdown 画像 幅 指定" --lang ja --depth 3 --evidence > research.json
python3 - <<'PY'
import hashlib, json
with open("research.json") as f:
    report = json.load(f)
print(report.get("degraded_reasons", []))
for page in report["data"]["fetched_pages"]:
    evidence = page["evidence"]
    url = evidence["provenance"]["final_url"]
    if not url.startswith("https://zenn.dev/zenn/articles/") or evidence["quality"]["warnings"]:
        continue
    body = page["markdown"].encode("utf-8")
    for c in evidence["citations"]:
        chunk = body[c["start_byte"]:c["end_byte"]]
        if b"=250x" in chunk and hashlib.sha256(chunk).hexdigest() == c["sha256"]:
            print(url, c["kind"], c["number"], chunk.decode("utf-8"))
            raise SystemExit(0)
raise SystemExit("No verified citation matched")
PY
```

- `EMPTY_MAIN` は、表示対象の `<main>` や `role="main"` がすべて空で、ほかの場所にテキストが残った場合の警告です。JavaScript の描画後も起こります。ナビゲーションやフッターを確認できるよう Markdown は残し、引用一覧は空にします。`--evidence` なしでも終了 1 になります。
- `fetch` の `attempts` は実際に試した取得元の種類、HTTP ステータス（不明なら null）、結果を順に示します。取得失敗時は標準エラーの `error.attempts` に残ります。OpenAlex の版が分かる場合は投稿稿・受理稿・出版版を注記します。
- 空の公開版は `empty_content` として次の候補に進みます。利用できる候補がなかった場合は `openalex_lookup` または `wayback_lookup` の結果で、`no_candidates`、HTTP エラー、通信障害、応答形式の異常、時間切れを区別します。
- DOI 指定時の `provenance.doi` は元の DOI です。ページに DOI の宣言があれば `declared_doi` に保持し、大文字小文字を除いて異なる場合は `DOI_MISMATCH` で知らせます。引用前に論文を照合してください。
- 本文処理が失敗しても受信済みの HTTP ステータスを残します。429・503 で有効な `Retry-After` を受け取ると、`fetch` は `--evidence` がなくてもエラーの `next_step` に待ち時間を秒数で示します。`--evidence` では `attempts[]` または `failed_urls[]` の `retry_after_secs` に秒数で示します。自動再試行は追加しません。
- `research` の `data.failed_urls[]` は `url` と `reason` に加え、`code`、`retryable`、判明した場合は `http_status` を返します。
- `quality.garbled_pages` は文字化けが疑われる PDF ページの番号です（最大 4,096 件）。1 ページでも検出すると `PDF_TEXT_GARBLED` と終了コード 1 を返します。
- `provenance` に指定 URL、採用した版の取得先、HTTP 転送後の最終 URL、抽出方法、JS 描画の結果を記録します。HTTP ステータス、メディア型、ETag、Last-Modified は描画前の応答に基づきます。公開日時と更新日時はページ側の申告です。OpenAlex が示す版や保存版の時刻も取得できれば記録します。不明な値は null です。
- `quality.warnings` はページごとの警告です。有料を示す記事メタデータ（`PAYWALL`）、HTTP 206、部分応答を示す有効な `Content-Range`（総サイズ不明でも先頭欠落が分かる場合を含む）、購読を求めて途切れた本文（`PARTIAL_CONTENT`）、空の本文（`EMPTY_CONTENT`）、スクリプトやアプリの痕跡があり、本文が空か読み込み中・有効化の案内だけのページ（`JS_REQUIRED`）、転送案内（`REDIRECT_NOTICE`）、.pdf のパスに対する PDF 以外の応答（`CONTENT_MISMATCH`）を区別します。`INVISIBLE_CONTROLS` は一部の不可視制御文字、`SUSPICIOUS_INSTRUCTIONS` は非表示要素を含めて特定の指示文を検出します。誤検出や見落としはあり得ます。警告は最上位にも反映し、終了コードは 1 になります。外部の本文は未検証のデータとして扱い、Scout の `notes` と区別してください。
- `citations` には見出し、段落、ブロック、PDF のページ、行の番号を 1 から記録します。見出しには階層も付きます。JSON 内の各ページの `markdown` を UTF-8 に変換し、`start_byte` 以上 `end_byte` 未満を切り出すと引用できます。各引用の `sha256` はこの範囲のハッシュです。空白だけの行と、表示文字のないリンクだけで構成された HTML の段落は引用一覧から省きます。元の番号と Markdown 本文は変わりません。PDF の空白ページと改ページは保持します。引用位置は最大 4,096 件で、超過時は `citations_truncated` が true になります。`body_sha256` は先頭のメタデータを除いた `body_start_byte` から末尾までのハッシュです。`quality.markdown_truncated` は Markdown 表示の長さ制限を示し、JSON には抽出した全文を残します。
- `research` の `data.source_overlaps` は、本文の完全一致、同じ DOI、本文の類似を検出したページの組を、0 始まりの配列番号で示します。類似判定は 200 バイト以上の本文から連続する 12 文字を抽出して比較します。262,144 バイトを超える本文は全体から等間隔に 8 か所を抽出します。該当ページも残します。一致がなくても、独立した出典とは限りません。

`repo-read` と `repo-tree` は GitHub API への問い合わせを 1 回追加してコミットを確定してから取得します。`repo-read` は実際の行範囲、固定リンク、デコード後のファイル全体の SHA-256 も返します。`repo-overview` で固定するのは README だけです。Issue、PR、リリースは取得時点の情報です。`fetch` で GitHub のファイルページを読む場合は、埋め込まれたコミット情報があれば記録します。

## 終了コード

| コード | 意味 |
| --- | --- |
| 0 | 成功。結論を出す前に、出典に根拠があるか確認してください。 |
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
