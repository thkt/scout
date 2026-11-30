---
status: "accepted"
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
| 判定する関数 | [agent_search::endpoint](../../src/fetch/agent_search.rs) が最終 URL と HTML を受け取る。dom_query が `content` の文字参照（`&amp;` など）を復号する |
| 出す値 | `content` の前後の空白を除いた文字列そのもの。`url::Url` で再シリアライズすると、パス中の `{query}` が `%7Bquery%7D` に変わる |
| YAML への書き出し | [to_fetch_result](../../src/fetch/converter.rs) が `write_yaml_str_whole` で検索先を書く。引用符と改行はエスケープし、2,048 バイトまでのテンプレートをすべて残す。タイトルなどの項目には 450 バイトの上限がある |
| 経路 | [fetch_page](../../src/fetch.rs) が通常・`--raw`・`--js` の各経路で記事を抽出した後、検索先を一度だけ判定する。記事と検索先を別々に出力関数へ渡す。`--json` では同じ内容が `data.markdown` に入る |
| 判定する HTML | 明示した `--js` または抽出前の自動描画が成功したら、描画後の HTML を使う。記事が短く、抽出後に描画し直した場合は、本文を更新しても検索先は最初の HTML から読む |
| `research` | `FetchOptions` の `agent_search` を `fetch` だけが立てる。`research` は既定値のままなので、各ページの frontmatter に `agent:` は入らない。1 ページ 4,500 バイトの予算をテンプレートで消費しない |
| 解析の省略 | HTML に `agent:endpoint` の文字列（ASCII の大文字小文字は区別しない）が無いときは、文書を解析せずに判定を終える。案内のないページで文書の解析を 1 回増やさない |

検索先を表示するまでに、scout がその検索先へ HTTP 要求を送ることはない。

```mermaid
flowchart TD
    A{取得経路} -->|research・HTML 変換を通らないテキスト| O[検索案内を出さない]
    A -->|HTML を扱う fetch| B{記事の抽出前の描画}
    B -->|成功| R[描画後の HTML]
    B -->|描画なし・自動描画失敗| H[最初に取得した HTML]
    B -->|明示した --js が失敗| E[エラーで終了]
    R --> C{最初の meta が上の条件をすべて満たすか}
    H --> C
    C -->|はい| Y[テンプレートと GET を出力]
    C -->|いいえ| O
```

### Consequences

- Good, because エージェントは通常の `scout fetch` の出力から、同じオリジンの検索テンプレートを読み取れる。
- Good, because 別のオリジンへ質問文を送らせる案内と、ページの自由文は出力に入らない。
- Bad, because 検索を別のドメインで提供するサイトの案内は拾わない。
- Bad, because 案内のあるページでは、Readability とは別に文書を 1 回解析する。
- Bad, because `name` 属性に文字参照を使って `agent:endpoint` と書いたページは、解析を省略する判定で取りこぼす。

### Confirmation

[判定テスト](../../src/fetch/agent_search.rs)（T-FX019〜T-FX029）は、最初のタグの優先、文字参照の復号、URL の受理条件、2,048 バイトの境界を検査する。[変換テスト](../../src/fetch/converter/fetch_result_tests.rs)（T-FC114）は、引用符と改行を含むテンプレートが一つの YAML 値に収まることを確かめる。

[コマンドのテスト](../../src/tools/query_tests.rs)（T-F095〜T-F097、T-FC112・T-FC113、T-TS042・T-TS048）は、通常の `fetch`、`fetch --raw`、`research` で同じリダイレクトと HTML 応答を使う。最終 URL と同じオリジンの案内が `fetch` の Markdown と JSON に入り、`research` の本文からは省かれることを確かめる。各コマンドが送った HTTP 要求の順序も照合する。

## More Information

平たいキーの案は採らない。Cloudflare の Markdown for Agents が返す frontmatter と形が食い違い、エージェントが 2 通りの読み方を持つことになる。

`agent:instructions` を出す案は採らない。ページがエージェントへ向けた自由文であり、DR-0014 の出力経由の指示注入を広げる。`agent:documentation` も、検索先の発見という目的に要らないので出さない。

オリジンを比べない案は採らない。悪意あるページが別ドメインのテンプレートを案内すると、エージェントの質問文がそのドメインへ送られる。

コマンドのテストでは、別のオリジンへのリダイレクトをローカルの HTTP 応答で再現する。描画経路の新旧 CLI 比較では、テスト用のブラウザーが CDP 経由で固定の HTML を返す。実サイトの出力は検証対象に含めていない。

### Reassessment Triggers

- 検索を別のドメインで提供するサイトから、案内を拾う要求が来た場合
- GET 以外のメソッド（POST など）の検索を案内するサイトが広まった場合
- `agent:` の名前空間の meta タグが標準化され、キー名や条件が変わった場合
- `research` の出力にも検索先を出す要求が来た場合

### Amended 2026-11-30

`fetch_page` (`src/fetch.rs`) is now `Fetcher::page` in the same file, and `FetchOptions` is now `PageOptions`, which has no egress field. `Scout::fetch` (`src/tools/query.rs`) still sets `agent_search`. `SearchResults::fetch_pages` (`src/search/engine.rs`) passes `PageOptions::default()`, so `research` still leaves it off.
