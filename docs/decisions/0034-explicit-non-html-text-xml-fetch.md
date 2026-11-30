---
status: "accepted"
date: 2026-10-08
---

# 明示的な非HTML text/XML を一次ソース本文として返す

> 状態の注記 (2026-11-10): プロジェクトオーナーが本記録を accepted と確認した。本文中で本記録や隣接 DR を「proposed」「承認待ち」とする記述は、執筆時点の状態を指す。

## Context and Problem Statement

[Issue #491](https://github.com/thkt/scout/issues/491) は、受理済みの非HTML text/XMLについて、通常/raw・Markdown/JSONでタグ・属性・文字参照のリテラル・コード・改行を保持する要求を合意している。基準版は `a46fb3ea0c2469b599339136824cd8f690301002`（2026-10-08）。Issueのproxy観測では、XMLのタグと属性、Markdownのコードと改行がHTML変換で失われた。基準版の `fetch_page`（`src/fetch.rs`）でも、`OtherText` がHTML抽出へ進む分岐を確認できる。

[DR-0029](0029-explicit-plain-text-fetch.md) は同じ基準版でproposedであり、実装済みのtext/plain経路と、その媒体だけに限った方式選択を記録している。本記録は後続の媒体拡張について実装方式をレビューへ提示する。元DRの本文と過去の確認記録は変更しない。

## Considered Options

- 受理済み非HTML媒体を既存の `plain_text_result` に直接渡す。
- 媒体ごとにXML解析やMarkdown変換を追加する。
- HTMLエスケープして `<pre>` を組み立て、既存のHTML変換へ渡す（DR-0029 から移した）。

## Decision Outcome

直接渡す方式を実装する。`PageFormat::from_content_type`（`src/fetch/download.rs`）は受理済みの非HTML媒体を `PageFormat::SourceText` に分類し、`Fetcher::page`（`src/fetch.rs`）はそれをHTML抽出・変換から分離する。対象は `text/html` を除く `text/*`、`application/xml`、`application/xhtml+xml` を除く `application/*+xml`。媒体ごとの解析は一次ソースのリテラルを再解釈し、追加の変換・保守を必要とするため採用しない。`<pre>` 方式はHTMLの空白・エンティティ処理とフェンス整形に依存するため採用しない。

HTML・XHTML・媒体不明は従来の抽出と自動JS判定を使う。明示的な `--js` は媒体にかかわらず既存の強制レンダリング要求を優先する。application/json等の受理範囲は拡張しない。

`Fetcher::page` では非HTMLかつ `!opts.js` の場合に早期returnするため、後段の自動JS判定で同じ媒体分類を再検査しない。明示的なJS要求では `need_js` がtrueとなり、薄い抽出のfallbackは既存の `!need_js` 条件で抑止される。`!opts.raw` 条件、ブラウザー実行後の再抽出と失敗処理は維持する。

### Consequences

非HTML本文はHTMLメタデータを抽出せず空のフロントマターを付け、Readability失敗とは扱わない。`FetchResult::with_heading_offset`（`src/fetch/converter.rs`）は `is_plain_text` で分岐し、非HTML本文ではfetch・researchの出力境界でも見出し風リテラル（setext風の行・行頭 `#`）と末尾空行を変換せずに保持する。HTML由来の見出しは従来どおり見出しレベルをずらす。HTTP charsetのデコードと不確実性は既存の `download` から受け渡す（[DR-0013](0013-charset-detection-and-decode-policy.md)）。XML宣言のencodingを新たなデコード入力にはしない。

`format_body`（`src/fetch/converter.rs`）による初期YAML中和はMarkdown/JSONの両形式で共有する。`format_fetch_output`（`src/tools.rs`）が適用する既定の100,000バイトの出力上限と、`truncate_and_reneutralize`（`src/yaml.rs`）による切断後の再中和はMarkdown出力だけに適用する（[DR-0014](0014-output-injection-defense-for-agent-consumers.md)）。`Scout::fetch`（`src/tools/query.rs`）は出力切断前の `FetchResult` をJSON用にシリアライズし、`CommandOutput::into_envelope`（`src/envelope.rs`）がそのdataを使うため、JSONの `data.markdown` は既存のレスポンス取得上限内の切断前本文を含む。この形式ごとの既存動作は変更しない。非HTMLの `<script>` 等は一次ソースのリテラルとして保持する。全バイトの無条件な一致や、消費者がMarkdownを表示する際の生HTML解釈まで保証するものではない。HTMLのactive markup除去と段落改行の契約は変更しない（[DR-0027](0027-fetch-body-line-break-handling.md)）。SSRF・redaction・JSONスキーマ・終了コードも既存経路を使う。

### Confirmation

`tests/fetch_media_type.rs` のT-C049は、XML・Markdown・text/plain・text/xml・RSSの原文一致を、通常/raw・Markdown/JSONの両方で確認する。空のメタデータ、文字参照・属性・コード・末尾空行の保持と、自動JS判定の抑止も同じテストが確認する。T-C050はHTML/XHTML・媒体不明の応答がHTML変換を通ることを、T-C051は非HTML本文のYAML中和を確認する。

`tests/exit_code_contract/browser_cleanup.rs` のT-BGC005/T-BGC006は、明示的な `application/xml` 応答に `--js` を付けるとブラウザーが起動することを確認する。同じテストが、タイムアウト時の終了124、SIGINT/SIGTERM時の終了130/143、所有プロセスとprofileの後始末を確認する。この確認はfake browserによるもので、実Chromiumでの非HTML＋明示的JSの描画結果は確認しない。

媒体の分類はT-F007/T-F079/T-F086（`src/fetch/download/content_type_tests.rs`）が `PageFormat::from_content_type` の `Html` と `SourceText` への振り分けで確認し、受理範囲外の拒否はT-F008/T-F080（同ファイル）が確認する。出力境界での本文保持はT-TS039（`src/tools/query_tests.rs`）とT-SE021（`src/search/engine/tests.rs`）が確認する。切断後のYAML防御はT-FC087（`src/tools/query_tests.rs`）とT-FC088（`src/search/engine/tests.rs`）が、未切断の未閉鎖フェンスで不要なコピーをしないことはT-FC105（`src/yaml.rs`）が確認する。

### Reassessment Triggers

媒体不明の推測、受理範囲、XML宣言のデコード、または `--js` の優先順位を変える要求が来た場合は、別途合意範囲と出力契約を確認する。
