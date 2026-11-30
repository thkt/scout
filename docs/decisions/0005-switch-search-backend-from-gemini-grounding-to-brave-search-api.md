---
status: "accepted"
date: 2026-05-15
decision-makers: thkt (project owner)
---

# Switch Search Backend from Gemini Grounding to Brave Search API

## Context and Problem Statement

`.claude/OUTCOME.md` は scout を「AI エージェントが一次ソースを直接読むためのツール」と定義し、Non-goals に「LLM による要約や統合判断を scout 側で代替すること」を明示する。

しかし制定時の実装は Gemini API の Google Search grounding を使用しており、OUTCOME と以下の点で矛盾していた:

1. grounding が返す URL は Google の redirect URL (`vertexaisearch.cloud.google.com/grounding-api-redirect/...`) でラップされ、真のソース URL が AI エージェントに届かない
2. 検索結果の出力は Gemini が生成した grounded answer (中間 LLM 要約) を `Search Result` セクションとして含む

どの検索バックエンドに切替えれば OUTCOME に整合するか。

## Decision Drivers

* OUTCOME 整合: 真の URL を返し、中間 LLM 要約を含まないこと
* 持続的無料運用: 個人 dev が月額課金なしで永続利用できること
* 構造的安定性: 第三者サービスのスクレイプ依存ではなく自立した index
* AI エージェント用途実績: Claude / 類似 agent ecosystem での採用事例

## Considered Options

* Brave Search API (Web Search エンドポイント)
* Google Custom Search JSON API
* Vertex AI Search (Grounding with Google Search)
* DuckDuckGo Instant Answer API
* SerpAPI
* Tavily
* Exa

## Decision Outcome

Chosen option: **Brave Search API (Web Search エンドポイント)**。OUTCOME 整合・継続無料枠・独立 index・Claude MCP 公式採用実績の 4 点が同時に満たされる唯一の候補。

### Consequences

* Good, because Web Search エンドポイントは真の URL を返し、grounded answer を含まない (OUTCOME 完全整合)
* Good, because `$5/月 (~1000q)` の継続無料クレジットで永続的に無料運用可能
* Good, because 30B+ pages の独立 index と SEO スパム削減ポリシーで「一次ソース」志向と一致
* Good, because Claude MCP 公式採用実績、scout の用途 (AI エージェント向け CLI) と一致
* Bad, because env var rename / 出力フォーマット変更 / コマンド意味変更を伴う **breaking change** (v1.1.2 → v2.0.0)
* Bad, because 既存ユーザは `BRAVE_SEARCH_API_KEY` 再設定が必要
* Bad, because Google index 規模より小さく、ニッチな技術ドキュメントで取りこぼし可能性
* Bad, because Brave サインアップに credit card 登録が必須 (無料枠内は課金されない)

### Design Refinements (post-DA review)

critic-design レビュー (2026-05-15) で以下の追加判断を確定。

#### Lang セマンティクス

Gemini 向けには query 末尾へ回答言語の指示を追記していた。Brave は文字列を素のトークンとして検索するため、この追記は query 汚染になる。新設計では:

* query text は変更せず Brave へそのまま渡す
* `Lang::Ja` → Brave の `search_lang=ja` パラメータへマッピング
* `Lang::En` → `search_lang=en` へマッピング
* `Lang::Auto` → lang パラメータ無し（Brave に検出させる）

#### bilingual query expansion の廃止

`Lang::Auto` 経路での bilingual 展開を全廃止。理由:

* bilingual は Gemini が両クエリ結果を LLM 側で統合する前提の設計。Brave は素の URL リスト返却のため第 2 クエリは dedup と `depth` 切り詰めで大半が無駄になる
* Brave の `search_lang` パラメータで充分。両言語必要な場合は呼び出し AI エージェントが scout を 2 回呼ぶ責務分離
* API quota 節約 (Brave 無料枠 ~1000q/月)

#### JSON `data` schema の明示定義

`scout --json search` および `scout --json research` の `data` payload schema を v2.0.0 で確定:

```json
// scout --json search "query"
{
  "data": {
    "query": "...",
    "sources": [
      {"url": "...", "title": "...", "description": "..."}
    ]
  }
}

// scout --json research "query"
{
  "data": {
    "query": "...",
    "sources": [...],
    "fetched_pages": [
      {"url": "...", "markdown": "..."}
    ],
    "failed_urls": [
      {"url": "...", "reason": "..."}
    ]
  }
}
```

旧 schema の `data.answer` フィールドは廃止。下流スクリプトの `jq '.data.answer'` 系は全て破壊変更となる (v2.0.0 で告知)。

取得の質を表すフラグは `data` に載せず、degradation channel へ出す (issue #241)。consumer は `degraded` 1 つを見れば、本文をそのまま信用してよいかを判断できる。`src/fetch/converter.rs` の `FetchResult` は `used_raw_fallback` と `decode_uncertain` を `#[serde(skip_serializing)]` で持ち、`FetchResult::degradations` が `PageDegradation::ORDER` の順 (raw fallback、decode 不確実の順) で返す。`src/search/engine.rs` の `ResearchReport` がそれを page URL ごとにまとめ、同じ順で `degraded_reasons` と `notes` へ載せる。raw fallback の有無は `degraded_reasons` の `READABILITY_FALLBACK` で判定する。

#### Default 出力フォーマット (非 JSON)

* `scout search "query"`: 1 行 1 URL の plain text。出力契約は ADR-0020 が持つ
* `scout research "query"`: markdown 維持。`Search Result` セクションは削除。残るのは `Sources` と `Fetched Pages`、および fetch に失敗した source があるときだけ出る `Failed URLs`

#### 0 件結果の UX

Gemini 由来の "No answer returned — the query may have been filtered by safety settings" は廃止。新動作:

* search markdown / plain: 空出力 (exit code 0)
* search JSON: `{"data": {"query": "...", "sources": []}}`
* research markdown: `Sources` セクションに `(no results)` と明記
* research JSON: 空配列で同上

### Confirmation

* `src/tools/query_tests.rs` の `[T-TS024]` `[T-TS025]` `[T-TS027]` が、search の markdown が URL のみであること、JSON の `data` が `{query, sources}` だけであること、0 件で空出力になることを照合する。同じテストの mock は、`q` が入力 query のまま届き、`Lang::Auto` で `search_lang` が無いことを要求する
* `src/brave/client/http_tests.rs` の `[T-SL004]` `[T-SL005]` `[T-SL006]` が言語ごとの `search_lang` を確認する
* `src/search/engine/tests.rs` の `[T-SE003]` が research の `Failed URLs` と `Sources` を、`[T-SE007]` が 0 件時の `(no results)` を確認する
* `data.fetched_pages[i]` の要素形を assert するテストは無い。`src/tools/query_tests.rs` の `[T-TS029]` は `fetched_pages` が配列であることまでを見る

## Pros and Cons of the Options

### Brave Search API

* Good, because 独立 Web index (30B+ pages)、SEO スパム削減を公式に明言
* Good, because $5/月の継続無料クレジット、$5/1000q で予測可能
* Good, because Claude MCP 公式採用、Cohere / Mistral / Kagi も採用、ZDR 対応
* Bad, because credit card 登録必須 (検証用)
* Bad, because Google index 規模より小さい

### Google Custom Search JSON API

* Bad, because **2027-01-01 サービス終了が決定**、新規顧客受付済に停止 (`developers.google.com/custom-search/v1/overview?hl=ja`)
* 実質採用不可

### Vertex AI Search (Grounding with Google Search)

* Bad, because Gemini Grounding が内部で使用する同じ仕組み、redirect URL 問題が解決しない
* Bad, because grounded LLM response 前提の設計で中間 LLM 要約を回避できない
* Bad, because $4-6/1000q + LLM トークンコストの複合課金

### DuckDuckGo Instant Answer API

* Good, because 無料 / API キー不要
* Bad, because **SERP を提供しない** (instant answer のみ、Bing/Yandex の license 都合)
* Bad, because aggressive rate limiting / IP ban で scale しない

### SerpAPI

* Good, because Google 結果スクレイプで品質ストレート
* Bad, because 無料 250q/月は scout の用途で窮屈
* Bad, because Developer plan $75/月 ($15/1000q) で Brave の 3 倍
* Bad, because Google スクレイプ依存で構造的に脆弱

### Tavily

* Good, because 無料 1000 credits/月、credit card 不要
* Good, because AI agent 特化、180ms p50、JetBrains / IBM / Databricks 採用
* Bad, because `/extract` が scout の `fetch` と重複し設計分岐
* Bad, because AI 用整形が OUTCOME の「素」志向と微妙にズレ

### Exa

* Good, because セマンティック検索 + 真の URL、Cursor 等採用
* Bad, because $1000 one-time grant 切れ後は $7/1000q 課金で個人 dev に厳しい
* Bad, because セマンティック特化で scout の keyword 検索用途と一致度低い

## More Information

### Migration Strategy

一発切替。後方互換維持なし。scout は CLI ツールで in-process state を持たないため、deprecation 期間を設けず即時切替が安全。

### Rollback Plan

git revert + v1.1.2 タグからの patch release。Brave サービス停止等の場合は本 ADR を superseded に変更し、新規 ADR で代替バックエンドを選定。

### Success Criteria

* `scout search "query"` 出力に `vertexaisearch.cloud.google.com` ドメインが含まれない
* `scout search "query"` 出力に `Search Result` セクションが含まれない
* 1000 queries/month の無料枠内で個人 dev が運用可能
* 既存 `fetch` / `repo-*` コマンドは無影響

### Reassessment Triggers

| Trigger | Action |
| ------- | ------ |
| Brave Search API が新規受付停止 / 大幅値上げ | 本 ADR を superseded、Tavily / Exa を再評価 |
| OUTCOME.md の Behavior 変更 | 本 ADR の前提を再確認 |
| Brave index 取りこぼしがユーザから頻繁に報告される | 補完バックエンド (Tavily 併用等) 検討 |

### References

* `.claude/OUTCOME.md` (OUTCOME 整合根拠)
* `src/brave/client.rs` の `BraveClient::search` と `build_url` (Brave の呼び出しと `search_lang` の付与)
* `src/search/engine.rs` の `SearchResults` と `ResearchReport` (research の orchestration と出力)
* `src/tools/query.rs` の `search` (search の出力)
* `src/envelope.rs` の `SuccessEnvelope` (`data` 型定義)
* ADR-0020 (search の既定出力)
* Brave Search API: https://brave.com/search/api/
* Brave Web Search documentation (getting started): https://api-dashboard.search.brave.com/app/documentation/web-search/get-started
* Brave Web Search query parameters (一次ソース): https://api-dashboard.search.brave.com/app/documentation/web-search/query
* Google Custom Search 廃止: https://developers.google.com/custom-search/v1/overview?hl=ja
