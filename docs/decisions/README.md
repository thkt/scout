# Decision Records

This directory contains important decisions about the project.

## DR List

| Number | Title | Status | Date |
|--------|-------|--------|------|
| [0001](0001-ssrf-defense-architecture-and-fetchrs-module-structure.md) | SSRF Defense Architecture and fetch.rs Module Structure | accepted | 2026-05-13 |
| [0002](0002-adopt-sysexitsh-exit-code-convention-for-cli.md) | Adopt sysexits.h Exit Code Convention for CLI | accepted | 2026-05-13 |
| [0003](0003-error-classification-contract-for-sysexits-and-json-output.md) | Error Classification Contract for sysexits and JSON Output | accepted | 2026-05-13 |
| [0004](0004-github-client-behavioral-limits.md) | GitHub Client Behavioral Limits | accepted | 2026-05-13 |
| [0005](0005-switch-search-backend-from-gemini-grounding-to-brave-search-api.md) | Switch Search Backend from Gemini Grounding to Brave Search API | accepted | 2026-05-15 |
| [0006](0006-centralize-retry-after-delay-in-retry-helper.md) | Centralize retry-after delay in retry helper | accepted | 2026-05-16 |
| [0007](0007-unify-brave-client-init-via-factory-and-result-based-https-check.md) | Unify Brave client init via factory and Result-based https check | accepted | 2026-05-17 |
| [0008](0008-trait-injection-and-scoutbuilder-for-test-seam.md) | Test seam architecture via `Arc<dyn Trait>` fields and `ScoutBuilder` | accepted | 2026-05-19 |
| [0009](0009-object-safe-dns-resolver-and-arc-injection.md) | Object-safe `DnsResolver` and `Arc<dyn DnsResolver>` injection via `ScoutBuilder` | accepted | 2026-05-19 |
| [0010](0010-scout-local-json-envelope-contract.md) | Scout-local JSON envelope contract | accepted | 2026-05-19 |
| [0011](0011-scout-local-classification-priority-policy.md) | Scout-local Classification Priority Policy | accepted | 2026-05-19 |
| [0012](0012-connect-time-ip-guard-for-ssrf-dns-rebinding.md) | Connect-time IP Guard for SSRF DNS Rebinding, with CDP Path Asymmetry | accepted | 2026-05-30 |
| [0013](0013-charset-detection-and-decode-policy.md) | Charset Detection and Decode Policy | accepted | 2026-06-24 |
| [0014](0014-output-injection-defense-for-agent-consumers.md) | Output-Injection Defense for AI-Agent Consumers | accepted | 2026-06-24 |
| [0015](0015-redacted-mandatory-secret-carrier.md) | Redacted Mandatory Secret Carrier | accepted | 2026-06-24 |
| [0016](0016-github-formatter-output-schema.md) | GitHub Formatter Output Schema and README Byte Cap | accepted | 2026-06-24 |
| [0017](0017-signal-exit-codes-and-graceful-drain.md) | Signal Exit Codes and Graceful Drain | accepted | 2026-06-24 |
| [0018](0018-github-token-resolution-precedence.md) | GitHub Token Resolution Precedence and Leak Containment | accepted | 2026-06-24 |
| [0019](0019-env-var-validation-and-timeout-hierarchy.md) | Environment-Variable Validation and Timeout Hierarchy | accepted | 2026-06-24 |
| [0020](0020-search-default-output-one-url-per-line.md) | Search Default Output: One URL Per Line | accepted | 2026-06-24 |
| [0021](0021-cdp-chromium-launch-egress-flags.md) | CDP Chromium Launch Egress Flags | accepted | 2026-06-24 |
| [0022](0022-slack-user-token-prefix-enforced-at-construction.md) | Slack User-Token Prefix Enforced at Construction | accepted | 2026-06-24 |
| [0023](0023-proxy-egress-delegation-for-fetch.md) | Proxy Egress Delegation for Fetch | accepted | 2026-07-21 |
| [0024](0024-signal-test-skips-per-external-prerequisite.md) | Signal Test Skips per External Prerequisite | accepted | 2026-08-06 |
| [0025](0025-span-newline-preserved-inside-pre.md) | Span Newline Preserved Inside `<pre>` | accepted | 2026-08-14 |
| [0026](0026-pre-body-rebuilt-from-dom.md) | Pre Body Rebuilt from DOM, Not Reverse-Escaped from htmd's Walked Text | accepted | 2026-08-14 |
| [0027](0027-fetch-body-line-break-handling.md) | Fetch Body Line-Break Handling: Paragraph Folding as Contract, `<br>`/`<pre>` as the Named Exceptions | accepted | 2026-08-14 |
| [0028](0028-dr-code-refs-by-symbol-name.md) | DR のコード参照はシンボル名で指す | accepted | 2026-08-18 |
| [0029](0029-explicit-plain-text-fetch.md) | 明示的な text/plain を HTML として解釈しない | accepted | 2026-10-08 |
| [0030](0030-research-search-failure-markdown-warning.md) | Show research search failures in default Markdown | accepted | 2026-10-08 |
| [0031](0031-close-report-body-code-fences.md) | Close code fences at report body boundaries | accepted | 2026-10-08 |
| [0032](0032-browser-group-cleanup-on-future-drop.md) | Future破棄時にもブラウザgroupを停止する | accepted | 2026-10-08 |
| [0033](0033-bound-repo-candidate-matching.md) | repoの候補照合に仕事量上限と中断点を設ける | accepted | 2026-10-08 |
| [0034](0034-explicit-non-html-text-xml-fetch.md) | 明示的な非HTML text/XML を一次ソース本文として返す | accepted | 2026-10-08 |
| [0035](0035-close-slack-message-and-truncation-fences.md) | Slackのメッセージ境界と打ち切り境界でコードフェンスを閉じる | accepted | 2026-10-08 |
| [0036](0036-replace-unsupported-dom-and-cdp-dependencies.md) | HTML DOMとCDP接続の依存を置き換える | accepted | 2026-10-25 |
| [0037](0037-save-image-responses-to-a-caller-named-file.md) | 画像の応答を呼び出し側が指定したファイルへ保存する | accepted | 2026-11-12 |
| [0038](0038-identify-untyped-image-responses-by-signature.md) | Content-Type が画像を名乗らない応答を先頭バイトで画像と判定する | accepted | 2026-11-28 |
| [0039](0039-read-brave-and-slack-secrets-from-the-macos-keychain.md) | Brave と Slack の秘密を、環境変数に無いとき macOS の Keychain から読む | accepted | 2026-11-28 |
| [0040](0040-surface-site-announced-search-endpoint-in-fetch-frontmatter.md) | サイトが案内する検索 API を fetch の frontmatter に出す | proposed | 2026-11-29 |

## By Status

### Accepted

- **0001**: SSRF Defense Architecture and fetch.rs Module Structure
- **0002**: Adopt sysexits.h Exit Code Convention for CLI
- **0003**: Error Classification Contract for sysexits and JSON Output
- **0004**: GitHub Client Behavioral Limits
- **0005**: Switch Search Backend from Gemini Grounding to Brave Search API
- **0006**: Centralize retry-after delay in retry helper
- **0007**: Unify Brave client init via factory and Result-based https check
- **0008**: Test seam architecture via `Arc<dyn Trait>` fields and `ScoutBuilder`
- **0009**: Object-safe `DnsResolver` and `Arc<dyn DnsResolver>` injection via `ScoutBuilder`
- **0010**: Scout-local JSON envelope contract
- **0011**: Scout-local Classification Priority Policy
- **0012**: Connect-time IP Guard for SSRF DNS Rebinding, with CDP Path Asymmetry
- **0013**: Charset Detection and Decode Policy
- **0014**: Output-Injection Defense for AI-Agent Consumers
- **0015**: Redacted Mandatory Secret Carrier
- **0016**: GitHub Formatter Output Schema and README Byte Cap
- **0017**: Signal Exit Codes and Graceful Drain
- **0018**: GitHub Token Resolution Precedence and Leak Containment
- **0019**: Environment-Variable Validation and Timeout Hierarchy
- **0020**: Search Default Output: One URL Per Line
- **0021**: CDP Chromium Launch Egress Flags
- **0022**: Slack User-Token Prefix Enforced at Construction
- **0023**: Proxy Egress Delegation for Fetch
- **0024**: Signal Test Skips per External Prerequisite
- **0025**: Span Newline Preserved Inside `<pre>`
- **0026**: Pre Body Rebuilt from DOM, Not Reverse-Escaped from htmd's Walked Text
- **0027**: Fetch Body Line-Break Handling: Paragraph Folding as Contract, `<br>`/`<pre>` as the Named Exceptions
- **0028**: DR のコード参照はシンボル名で指す
- **0029**: 明示的な text/plain を HTML として解釈しない
- **0030**: Show research search failures in default Markdown
- **0031**: Close code fences at report body boundaries
- **0032**: Future破棄時にもブラウザgroupを停止する
- **0033**: repoの候補照合に仕事量上限と中断点を設ける
- **0034**: 明示的な非HTML text/XML を一次ソース本文として返す
- **0035**: Slackのメッセージ境界と打ち切り境界でコードフェンスを閉じる
- **0036**: HTML DOMとCDP接続の依存を置き換える
- **0037**: 画像の応答を呼び出し側が指定したファイルへ保存する
- **0038**: Content-Type が画像を名乗らない応答を先頭バイトで画像と判定する
- **0039**: Brave と Slack の秘密を、環境変数に無いとき macOS の Keychain から読む

### Proposed

- **0040**: サイトが案内する検索 API を fetch の frontmatter に出す

## About MADR Format

This project uses [MADR (Markdown Any Decision Records)](https://adr.github.io/madr/) format, v4.

### How to Create a Decision Record

```bash
/dr "Decision Title"
```

### Status Meanings

- **Proposed**: Awaiting review
- **Accepted**: Approved, implementing or completed
- **Rejected**: Considered but not adopted
- **Deprecated**: Retired without a replacement DR
- **Superseded**: Replaced by another DR (e.g. `superseded by DR-NNNN`)

---

*Last updated: 2026-11-29*
*Generated by update-index.py through DR-0028; DR-0029–0040 added manually.*
