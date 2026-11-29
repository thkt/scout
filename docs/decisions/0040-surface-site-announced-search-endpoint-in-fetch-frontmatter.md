---
status: "proposed"
date: 2026-11-29
---

# サイトが案内する検索 API を fetch の frontmatter に出す

## Context and Problem Statement

[Issue #575](https://github.com/thkt/scout/issues/575) は、公式ドキュメントを開いたエージェントが、サイトの提供する検索 API をその場で見つけて使えるようにすることを求めている。基準版は `8309ddf`。Cloudflare Docs は各ページの HTML に `<meta name="agent:endpoint">` と `<meta name="agent:method">` を置き、検索先のテンプレートと HTTP メソッドを案内している（[Cloudflare の発表](https://blog.cloudflare.com/search-for-agents/#discoverability)）。scout 2.8.0 の `scout fetch` は frontmatter に title、author、date だけを書くので、その案内を出力から読み取れない。

案内の値はページが書いた文字列であり、scout はその内容を信頼できない。検索先をそのまま出すと、悪意あるページがエージェントの質問文を別ドメインへ送らせる経路になる。自由文の項目を出すと、[DR-0014](0014-output-injection-defense-for-agent-consumers.md) が防いでいる出力経由の指示注入を広げる。

## Decision Drivers

- エージェントが通常のページ取得だけで、サイトの検索先と HTTP メソッドを読み取れる。
- エージェントの質問文を、取得したページと別のオリジンへ送らせない。
- ページがエージェントへ向けた自由文を出力に加えない（DR-0014）。
- frontmatter の YAML 構造は、ページが書いた値で壊れない。
- 案内のないページ、条件を満たさないページの出力は従来と変わらない。

## Considered Options

- 入れ子の `agent:` の下に `endpoint` と `method` を置き、5 条件をすべて満たすときだけ出す
- 平たいキー（`agent_endpoint`、`agent_method`）で出す
- `agent:instructions` と `agent:documentation` も出す
- オリジンを比べずに、http(s) の絶対 URL なら出す
- 変更しない

## Decision Outcome

Chosen option: 「入れ子の `agent:` の下に `endpoint` と `method` を置き、5 条件をすべて満たすときだけ出す」。キー名は Cloudflare の Markdown for Agents が返す frontmatter と同じにする。エージェントは、Markdown for Agents の応答と scout の出力を同じキーで読める。

出す条件は次の 5 つである。1 つでも欠けたら `agent:` ごと出さず、本文と既存の項目は従来どおり出す。

| 条件 | 内容 |
| --- | --- |
| 1. 両方の `<meta>` がある | `name` 属性が `agent:endpoint` と `agent:method` の `<meta>` がどちらもあり、`content` 属性を持つ。属性名と値の比較は ASCII の大文字小文字を区別しない。同じ name が複数あるときは文書順で最初のものを使い、それが条件を満たさなければ後のものは見ない |
| 2. method が GET | `agent:method` の `content` が前後の空白を除いて `GET` である（大文字小文字は区別しない）。出力では `GET` と書く |
| 3. 絶対 URL | `agent:endpoint` の `content` が `http` か `https` の絶対 URL として解析できる。相対 URL は出さない |
| 4. 同じオリジン | その URL のオリジン（scheme、host、port）が、リダイレクト後の最終 URL のオリジンと一致する。既定のポートの明示（`:443`）は省略と同じに扱う |
| 5. `{query}` と長さ | `content` が `{query}` を含み、長さが 2,048 バイト以下である。切り詰めたテンプレートは使えないので、超えたら切り詰めずに出さない |

実装の扱いは次のとおりである。

| 項目 | 決定 |
| --- | --- |
| 読み違えの起きる authority | `content` に `\` を含むもの、`://` を含まないもの、`://` から最初の `/`・`?`・`#` までの authority が空のもの、authority に `@`、`%`、タブ、LF、CR を含むものは出さない。オリジンは WHATWG の `url::Url` で比べるが、出すのは `content` の生の文字列である。WHATWG は `\` を `/` と読み、タブと改行を取り除き、`//` の無い `https:host` と `https:///host` も host として読み、host の `%` を復号する。RFC 3986 系のパーサーはこれらを別の host と読むことがあるので、条件 4 を通った文字列が別ドメインへ質問文を送る |
| 判定する関数 | `agent_search_endpoint`（`src/fetch/extractor.rs`）。`content` は dom_query で解析した値なので、文字参照（`&amp;` など）は復号済みである |
| 出す値 | `content` の前後の空白を除いた文字列そのもの。`url::Url` で再シリアライズすると、パス中の `{query}` が `%7Bquery%7D` に変わる |
| YAML への書き出し | `format_with_frontmatter`（`src/fetch/converter.rs`）が `write_yaml_str_whole` で書く。`escape_yaml` が `"` と改行をエスケープする。`write_yaml_str` の項目上限（450 バイト）で切ると条件 5 の 2,048 バイトを満たせないので、上限のない方を使う |
| 経路 | 通常・`--raw`・`--js` の 3 経路。`fetch_page`（`src/fetch.rs`）が抽出の後に判定し、`ExtractedArticle` に載せる。`--json` は `data.markdown` の frontmatter に同じ内容が入る |
| 判定する HTML | `--js` では CDP が返した HTML を使う。取得結果が薄いときの JS 描画の再取得では、最初に取得した HTML を使う |
| `research` | `FetchOptions` の `agent_search` を `fetch` だけが立てる。`research` は既定値のままなので、各ページの frontmatter に `agent:` は入らない。1 ページ 4,500 バイトの予算をテンプレートで消費しない |
| 解析の省略 | HTML に `agent:endpoint` の文字列（ASCII の大文字小文字は区別しない）が無いときは、文書を解析せずに判定を終える。案内のないページで文書の解析を 1 回増やさない |

### Consequences

- Good, because エージェントは通常の `scout fetch` の出力から、同じオリジンの検索テンプレートを読み取れる。
- Good, because 別のオリジンへ質問文を送らせる案内と、ページの自由文は出力に入らない。
- Bad, because 検索を別のドメインで提供するサイトの案内は拾わない。
- Bad, because 案内のあるページでは、Readability とは別に文書を 1 回解析する。
- Bad, because `name` 属性に文字参照を使って `agent:endpoint` と書いたページは、解析を省略する判定で取りこぼす。

### Confirmation

`src/fetch/extractor.rs` の T-FX019 から T-FX029 で、5 条件のそれぞれ、読み違えの起きる authority の拒否、大文字小文字、前後の空白、文書順で最初の `<meta>`、2,048 バイトの境界、文字参照の復号を確かめる。`src/fetch/converter/fetch_result_tests.rs` の T-FC112 から T-FC114 で、入れ子の `agent:` の形、案内のないときの出力、`"` と改行を含む値で frontmatter が壊れないことを確かめる。`src/fetch/fetch_page_tests.rs` の T-F095 から T-F097 で、通常・`--raw` の経路の出力と、`research` と同じ既定の `FetchOptions` で `agent:` が出ないことを確かめる。`src/tools/query_tests.rs` の T-TS048 で、`fetch` が機能を有効にし、Markdown の出力と `data.markdown` の両方に `agent:` が出ることを確かめる。

## More Information

平たいキーの案は採らない。Cloudflare の Markdown for Agents が返す frontmatter と形が食い違い、エージェントが 2 通りの読み方を持つことになる。

`agent:instructions` を出す案は採らない。ページがエージェントへ向けた自由文であり、DR-0014 の出力経由の指示注入を広げる。`agent:documentation` も、検索先の発見という目的に要らないので出さない。

オリジンを比べない案は採らない。悪意あるページが別ドメインのテンプレートを案内すると、エージェントの質問文がそのドメインへ送られる。

`--js` の出力と、リダイレクトを経た最終 URL でのオリジンの比較は、`fetch_page` を通す自動テストで確かめていない。前者は Chrome が要り、後者は使っているテスト用プロキシがリダイレクトを返さない。どちらも `agent_search_endpoint` に渡す HTML と最終 URL が変わるだけで、判定は T-FX019 から T-FX029 と同じ関数を通る。実サイト（developers.cloudflare.com）での出力は、テストを外部サイトの変化に依存させないために確かめていない。

### Reassessment Triggers

- 検索を別のドメインで提供するサイトから、案内を拾う要求が来た場合
- GET 以外のメソッド（POST など）の検索を案内するサイトが広まった場合
- `agent:` の名前空間の meta タグが標準化され、キー名や条件が変わった場合
- `research` の出力にも検索先を出す要求が来た場合
