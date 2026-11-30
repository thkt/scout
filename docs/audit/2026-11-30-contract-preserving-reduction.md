# Scout のコード削減と互換性の検証（2026-11-30）

Rust コードを 32,542 行から 32,227 行に減らした。純減は 315 行（0.97%）。半減には 16,271 行の削減が必要で、今回確かめた範囲を超える。採用したのは、同じ入力から得られる出力や副作用を新旧で照合できた変更である。

## 何を数えたか

基準は `afbb31a` に開始時の未コミット変更 16 ファイルを加えた作業ツリー。`src/` と `tests/` の Rust ファイルの改行を数えた。空行とコメントも含む。比較に使った両版は検証資料のパッチから復元できる。

| 対象 | 変更前 | 変更後 | 純減 |
| --- | ---: | ---: | ---: |
| Rust 全体 | 32,542 | 32,227 | 315 |
| テスト専用ファイル、テスト補助、インラインのテストモジュール | 21,775 | 21,584 | 191 |
| 残り（製品コードと同じ場所にあるテスト専用メソッド等を含む） | 10,767 | 10,643 | 124 |

テストと補助コードだけで開始時の少なくとも 66.9% を占める。残りの 10,767 行をすべて維持して全体を半減するなら、テスト側の約 74.7% を削る必要がある。既存テストを同じ粒度で残しながら、それだけの重複を除ける根拠は得られていない。

## 採用した変更

| 対象 | 純減 | 保存した振る舞いと証拠 |
| --- | ---: | --- |
| HTTP の再試行 | 103 行 | Brave・GitHub・Slack の各クライアントとビルダーから乱数源の受け渡しを外した。乱数を引くのは待ち時間を計算する箇所だけ。再試行番号 0〜9 の全 511,500 サンプルで、要求する乱数の上限と、得られる待ち時間が旧版・期待値の両方に一致した。サーバー指定の待機、300 秒の境界、最終試行は既存テストで確認した。[実装](../../src/retry.rs)・[テスト](../../src/retry/tests.rs) |
| Markdown のコードフェンス | 25 行 | research・repo-overview と Slack でトップレベルのフェンスを同じ処理で読む。52,404 入力で開始位置・記号・幅、閉鎖行のバイト範囲、Slack が書き換えるタブ付き閉鎖行、未閉鎖の判定が新旧で一致した。引用、リスト、HTML、改行 3 種、複数バイトの文字を含む本文の切り詰めも照合した。[共通処理](../../src/markdown.rs)・[Slack の整形](../../src/slack/format.rs) |
| Slack の劣化注記 | 8 行 | ページ上限・ユーザー数上限・名前解決失敗の注記を Markdown と JSON で共有する。本文の切り詰めは引き続き Markdown 末尾と JSON に掲載する。4 条件の全 16 通りを同じローカル応答で実行し、終了コードと注記の順序を確認した。Markdown と JSON の 32 出力、計 1,690,211 バイトが一致した。[実装](../../src/tools/query.rs)・[テスト](../../src/tools/slack_fetch_tests.rs) |
| HTML 表のテスト | 127 行 | 入力から Markdown を作る手順をまとめた。23 件のテスト名と ID、HTML 入力、33 個のアサーションと 14 個の `expect` の判定を保持した。照合用に入力を変えると差が出た。判定の否定を反転させても差が出た。[表のテスト](../../src/fetch/converter/table_tests.rs) |
| GitHub コマンドのテスト | 52 行 | 3 コマンドそれぞれに 30 秒遅れる応答を与え、200 ミリ秒の予算でタイムアウトすることを検査する。終了コード 124 の検査を 3 件すべてに適用した。repo-overview の 404 では後続 API 4 種の呼び出し回数が各 0 回であることを確認する。[リクエストのテスト](../../src/tools/repo_request_flow_tests.rs) |

## 削減の境界を決めた状態遷移

最後の HTTP リクエストで失敗したら、そのエラーを返す。試行が残っている間は、各クライアントがエラーの種類と待ち時間から再試行の可否を決める。

```mermaid
flowchart LR
    call[HTTP を実行] -->|成功| ok[結果を返す]
    call -->|失敗| budget{残り試行あり}
    budget -->|いいえ| fail[今回のエラーを返す]
    budget -->|はい| retry{再試行可能}
    retry -->|いいえ| fail
    retry -->|はい| delay{Retry-After}
    delay -->|指定あり| wait[指定秒数を待つ]
    delay -->|指定なし| jitter[乱数を使って計算した時間だけ待つ]
    jitter --> call
    wait --> call
```

レート制限で指定された待ち時間が 300 秒を超えると、各クライアントは「再試行可能」の判定で失敗を返す。乱数で決める待ち時間にも 300 秒の上限がある。外側のコマンドが先にタイムアウトする場合もある。[再試行のテスト](../../src/retry/tests.rs)・[コマンドの時間制限](../../src/tools.rs)

コードフェンスの判定には開いた記号と幅のほか、どのブロックで開いたかも必要になる。たとえば引用内のフェンスを閉じるためにレポート本文の末尾へ記号を足すと、結合後の Markdown が変わる。

```mermaid
stateDiagram-v2
    [*] --> Outside
    Outside --> Open: 最上位でフェンスを開く
    Outside --> Outside: 引用・リストなどの内部
    Open --> Open: 異なる記号・幅不足・本文
    Open --> Outside: 有効な閉鎖行の範囲を記録
    Open --> Dangling: 本文が終わる
    Dangling --> [*]: 組み立て側が閉鎖位置と幅を使う
    Outside --> [*]: 本文が終わる
```

Slack は閉鎖行内のタブを空白へ直し、切り詰め時は閉じ記号が入る分を本文の予算に含める。YAML マーカーを保護する判定は別の規則を使う。[Slack のテスト](../../src/slack/format/format_tests.rs)・[YAML の処理](../../src/yaml.rs)

ほかの経路でも処理順や後始末が利用者から見える。各コマンドの詳しい遷移は前回の監査に記録した。[11 月 10 日の状態遷移一覧](2026-11-10-hot-paths-and-state-machines.md)

| 経路 | 保存する条件 | 根拠 |
| --- | --- | --- |
| research | 検索が正常に 0 件なら無警告。再試行可能な検索失敗は警告付きの成功、認証失敗はエラー。並行取得しても結果は検索順位順に並ぶ。 | [検索の結果処理](../../src/tools/query_tests.rs)・[順位と件数の検査](../../src/tools/concurrency_tests.rs) |
| 認証情報 | Brave と Slack は最初の該当コマンドで環境変数を読み、条件を満たす macOS だけ Keychain を試す。GitHub は環境変数の優先順と `gh` の呼び出し条件を持つ。 | [キー解決](../../src/secret_source.rs)・[GitHub の解決順](../../src/token_source.rs) |
| 画像保存 | 保存先の検査 → ダウンロードと型・サイズ・署名の検査 → 割込み確認 → 排他的な作成 → 書込みと同期。既存ファイルを残す。新規作成後の書込み・同期に失敗したら作成したパスの削除を試みる。 | [コマンド入口のテスト](../../tests/fetch_image.rs)・[割込み](../../src/tools/image_fetch_tests.rs)・[書込み](../../src/tools/save.rs) |
| ブラウザ | 通常の CDP コマンドは対応する応答と進行中のリクエスト検査を待つ。終了時は検査を中止し、close の応答または切断で終了処理に進む。プロセスグループとプロファイルの片付けまで確認する。 | [接続のテスト](../../src/fetch/cdp/connection/tests.rs)・[終了処理のテスト](../../src/fetch/cdp/cdp_integration_tests.rs) |
| ページが案内する検索 API | ページ内の最初のメタ情報を読み、GET・同一オリジンなどの条件を通過した場合だけ fetch の frontmatter に案内を載せる。 | [抽出とテスト](../../src/fetch/extractor.rs)・[DR-0040](../decisions/0040-surface-site-announced-search-endpoint-in-fetch-frontmatter.md) |

HTML 変換器の全面置換は採用しなかった。以前にライブラリの組み込み変換を試した際、77 テスト中 31 件で表・コード・リンクなどの出力が変わった。これは過去の実測であり、今回その置換を再実行した結果ではない。[DR-0036](../decisions/0036-replace-unsupported-dom-and-cdp-dependencies.md)

## 検証結果

両版で同じ `Cargo.lock` を使い、ローカル通信を利用できなければテストを失敗させる `SCOUT_NETWORK_TESTS=1` を設定した。全機能を有効にして ignored を含めた既存テストは、変更前後とも 924 件すべて成功した。

| 変更後の検査 | 結果 |
| --- | --- |
| CLI の新旧比較 | 6 コマンドの成功・入力エラー・認証エラーなどを含む 28 ケース。終了コード、標準出力、標準エラー、HTTP リクエスト列、保存ファイルの内容が一致 |
| 通常構成の nextest | 896 件成功、スキップ 0 件 |
| fmt・Clippy | `cargo fmt -- --check` と、通常・全機能の両構成の `clippy-strict.sh --all-targets` に合格 |

最初の通常構成の実行では、比較用テストとビルド先を共有したため 3 件が失敗した。比較用テストのないソースを専用のビルド先でコンパイルし直し、上の結果を確認した。CLI の初回比較ではヘルプに表示される実行名が異なったため、両版を同じ `scout` という名前で起動して全文を照合した。

検証資料には両版を復元するパッチ、入力を生成するスクリプトと実行手順を収めた。実際の外部 API、OS とブラウザの全組み合わせ、実運用の性能は未検証。

## 設計記録と実装の差

- **中断通知**。11 月 10 日の一覧と `Scout.cancel` のコメントは通知後の購読でも中断を受け取ると説明する。実装は `watch::channel(false).0` で初期受信者を破棄し、`drive` は `send(true)` の結果を捨てる。固定した Tokio 1.54.1 で同じ操作を実行すると、受信者が 0 人のときの送信は失敗し、あとから購読すると値は `false` だった。受信者がいる場合は後の購読者も `true` を受け取った。変更前からある差で、OS シグナルからそのタイミングに至る経路は今回再現していない。[初期化](../../src/tools/builder.rs)・[中断処理](../../src/lib.rs)・[取得中に購読する画像保存](../../src/tools/query.rs)
- **タイムアウト**。両言語の README は research と Slack の予算をコマンドの実時間で説明するが、初回の認証情報取得は計時前で、research の stdin 読み込みも計時前にある。DR-0019 は GitHub の設定変更後も外側の予算が内側を上回ると説明する。実装は外側に 1 秒を指定でき、内側の HTTP の 30 秒を下回る。[README](../../README.md)・[日本語版](../../README.ja.md)・[DR-0019](../decisions/0019-env-var-validation-and-timeout-hierarchy.md)・[設定の検証](../../src/tools/config.rs)
- **クライアントと再試行**。DR-0008 本文には Brave の即時初期化が残る。現行は DR-0039 の遅延初期化。今回、DR-0008・0009 に登場するクライアント側の乱数源、DR-0008 追記の `FixedRng`、DR-0006 の内側の `retry_with` を取り除いた。乱数を固定する場所は待ち時間の計算へ移した。[DR-0006](../decisions/0006-centralize-retry-after-delay-in-retry-helper.md)・[DR-0008](../decisions/0008-trait-injection-and-scoutbuilder-for-test-seam.md)・[DR-0009](../decisions/0009-object-safe-dns-resolver-and-arc-injection.md)・[DR-0039](../decisions/0039-read-brave-and-slack-secrets-from-the-macos-keychain.md)
- **変換器とフェンス**。11 月 10 日の一覧にある raw-text の処理は現在 `html/xhtml.rs` にある。DR-0036 の比較データは当時 86 件、現在 85 件で、`pre` 内に兄弟テキストがある場合は仕様変更後の専用テスト T-HMD008 が扱う。DR-0031 導入時の pulldown-cmark は 0.13.4、検証したロック版は 0.13.6。DR-0035 が記録した Slack の正規化は、今回共通のフェンス走査を通して呼ぶ。[raw-text の処理](../../src/fetch/converter/html/xhtml.rs)・[HTML の比較テスト](../../src/fetch/converter/html/tests.rs)・[DR-0031](../decisions/0031-close-report-body-code-fences.md)・[DR-0035](../decisions/0035-close-slack-message-and-truncation-fences.md)
- **テストの依存**。`Cargo.toml` は `Response::json` の利用を再試行テストだけと説明するが、Slack のエラー分類テストも使う。[依存の説明](../../Cargo.toml)・[Slack のテスト](../../src/slack/classify_tests.rs)
