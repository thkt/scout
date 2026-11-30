---
status: "accepted"
date: 2026-10-08
---

# Slackのメッセージ境界と打ち切り境界でコードフェンスを閉じる

## Context and Problem Statement

[Issue #492](https://github.com/thkt/scout/issues/492)は、Slack本文の未閉鎖フェンスが次の返信を取り込む問題と、100,000 byteの出力打ち切りが閉鎖フェンスを落として注記をコード内へ取り込む問題の修正を要求する。

[DR-0014](0014-output-injection-defense-for-agent-consumers.md)はYAML防御の根拠であり、Slackはコード内も無条件にマーカーを中和する。[DR-0031](0031-close-report-body-code-fences.md)はresearch/repo-overviewのreport境界の決定で、Slackの経路は対象外である。本記録はDR-0031のブロック解析を再利用し、Slack用の観測では閉鎖行範囲と未閉鎖情報を同時に取得する。

返信authorがバッククォートまたはチルダ3個だけの場合も、timestampとの連結で開始フェンスになる。幅90,000の閉鎖を上限外へ追加すると、出力は約190,000 byteになり得る。したがって本文の補完だけ、または無制限な閉鎖追加では要求を満たさない。

## Considered Options

- YAML中和後のメッセージを補完し、打ち切り時の閉鎖は本文予算内に置く。
- 全本文を追加のコードブロックで包む。
- 未閉鎖ブロックを常に省略する。
- 閉鎖フェンスを本文予算外に追加する。

## Decision Outcome

`src/slack/format.rs`の`finish_message`は、先に`slack_line_endings`で単独CRをLFへ揃えてから`neutralize_yaml_markers`を適用する。改行正規化を中和より先に置くのは、新しいLF行境界からYAMLマーカーが露出しないようにするためである。所有済みの結果を`observe_slack_fences`で一度だけ解析し、実閉鎖行の範囲と未閉鎖フェンスの情報を取得する。その観測結果から`normalize_closing_tabs`で終端tabのある閉鎖行だけを同byte数の空白へ変換し、未閉鎖の場合だけ必要な改行と同文字・同幅の閉鎖をそのバッファへ追加する。コード本文・通常の文章のtabとCRLFは保持する。変換後の同一入力は再解析しない。

`observe_slack_fences`は`src/markdown.rs`の`observe_report_fences`を使う。共有report経路の出力や判定は変更しない。Slackはコード内も含む全行を既に中和しているため、report向けの`finish_report_body`による保守的走査・尾部の再中和・全文コピーは行わない。通常の閉鎖済み本文には余分なフェンスを追加しない。

返信authorとtimestampの表示は`reply_label`で改行を空白へ畳み、backslash・バッククォート・チルダをエスケープする。通常の表示名・timestamp表記とfrontmatterのキー・値処理は維持する。表示名の改行は表示上の空白になるが、一次メッセージ本文はこの処理を通さない。

`truncate_slack_output`は、既存と同じUTF-8・行境界の切断後、`observe_slack_fences`で切断結果の閉鎖行範囲と未閉鎖情報を同時に取得する。閉鎖フェンスとその改行の予算を確保するため切断位置を戻した場合だけ、新しい保持範囲を解析する。最終位置の観測結果を出力変換と補完へ使い、同じ範囲を再解析しない。開始行まで戻る必要がある場合はそのブロックを省略する。保持範囲にも同じ単独CR・閉鎖行の終端tab変換を適用する。変換は同byte数である。残した本文と補完フェンスの合計を上限以下に保ち、その後に既存形式のbyte-count注記を付ける。shownの数値は保持した元入力のbyte数で、合成フェンスは含まない。注記とdegradationの前置きは予算外のまま扱う。

`src/tools/query.rs`の`fetch_slack`だけがこの切断関数を`MAX_FETCH_OUTPUT_BYTES` (`src/tools.rs`) で呼ぶ。借用・所有の区別による`SlackOutputTruncated`判定、前置き挿入、JSONのurl/markdown、degradationの理由は既存経路のまま。SlackのJSONの`markdown`は、切断後の本文へ前置きを挿入したMarkdown出力と同じ値を持つ。通常fetchの`format_fetch_output` (`src/tools.rs`) は別の打ち切り契約を持ち、本決定はそれを変えない。SSRF、redaction、終了コード、他のfetch/research/repo出力の打ち切りは変更しない。

全本文を包む案は通常のMarkdownをコードに変えてしまう。常時省略は保持可能な一次ソースを失う。上限外の閉鎖追加は極端な幅で出力予算を破る。採用案はパーサー走査と必要なコピーを加え、極端なフェンスではブロックを省略する。

## Confirmation

`src/slack/format/format_tests.rs`のT-SK091はformatterから出た本文をpulldown-cmarkのイベントで読み、バッククォート・チルダ、異なる幅、未閉鎖・正常閉鎖、フェンスだけのauthorと改行を含むauthorで、返信本文・timestamp・後続authorがコード外にあり、元のコードが残ることを確認する。同じファイルのT-SK090は実際の切断関数で閉鎖済みの長いUTF-8本文を切り、注記がコード外にあり、幅90,000・100,001でも補完を含めた本文予算が維持されることを確認する。両テストは終端tab付きの閉鎖行と単独CRで区切った閉鎖行を含み、コード本文のtab、短い偽閉鎖行のtab、通常文章のtab、CRLF、YAML中和の保持も確認する。フェンス本数を成功条件にせず、補完helperを期待値に使わず、コード・非コードのイベントと原入力を観測する。

`src/tools/slack_fetch_tests.rs`のT-SK052は長い平文・改行なしの打ち切りを確認する。同じファイルのT-SK053は長い閉鎖済みコードの入力で、注記・degradationの前置きのコード外表示とJSONの`markdown`一致を確認する。既存のYAML中和・metadata・正常undegradedの検証は維持する。実Slack API、異なるMarkdown実装、任意のMarkdown入力への一般的保証は確認していない。
