---
status: "accepted"
date: 2026-10-08
---

# Close code fences at report body boundaries

## Context and Problem Statement

[Issue #481](https://github.com/thkt/scout/issues/481), split from [#478](https://github.com/thkt/scout/issues/478), requires truncated research pages and repo-overview READMEs to leave subsequent sections outside their code blocks. Before this decision, no closing fence preceded the following section when a cut landed inside a code block. The Issue calls the research limit 4,500 characters; `MAX_PAGE_BYTES` (`src/search/engine.rs`) limits bytes, and this decision keeps the byte contract.

[DR-0014](0014-output-injection-defense-for-agent-consumers.md) governs YAML neutralization, including the unclosed-fence defense from [#405](https://github.com/thkt/scout/issues/405). [DR-0016](0016-github-formatter-output-schema.md) governs README truncation and section order. This decision changes the open-fence consequence described in DR-0016, while preserving its body cap, note, and section order and DR-0014's fail-closed marker rewriting.

## Considered Options

- Append a closing delimiter after neutralizing the retained Markdown, locating dangling fences with a Markdown block parser.
- Append a closing delimiter, locating dangling fences with a local line scanner.
- Enclose the whole retained body in an additional code block.
- Drop the unfinished code block at the truncation point.

## Decision Outcome

Chosen option: delimiter completion located by a block parser. `dangling_report_fence` in `src/markdown.rs` uses pulldown-cmark's block events and source ranges to find top-level fenced code blocks. It checks the final source line separately from the opening line for a same-character closing run at least as wide as the opener, with no info string. HTML blocks, list and blockquote code blocks, and indented code cannot cause a synthetic top-level opening delimiter.

`report_parser_input` in `src/markdown.rs` normalizes lone CR to LF and trailing tabs to spaces for parsing only, preserving byte offsets and emitted text. pulldown-cmark scans block lines by LF and closing whitespace by spaces (`parse_fenced_code_block` in `pulldown-cmark-0.13.6/src/firstpass.rs`, and `scan_nextline` / `scan_closing_code_fence` in `pulldown-cmark-0.13.6/src/scanners.rs`). The dependency is declared with default features disabled in `Cargo.toml`; its CLI and HTML renderer are not needed.

`track_fence` in `src/markdown.rs`, used by heading shifting and YAML neutralization, keeps its conservative behavior, including treating fence-looking inline-code runs as fences. `tests/output_injection.rs` T-C042 depends on that behavior to trigger whole-body YAML rewriting. Strict Markdown recognition stays local to `dangling_report_fence`; the two trackers intentionally have different guarantees.

`finish_report_body` in `src/yaml.rs` selects the union of the conservative tracker's dangling range and the actual top-level fenced tail before rewriting, so each line is rewritten at most once, directly into the output buffer. `ReportBody::Fetched` uses the earliest required tail because fetch output is already neutralized. `ReportBody::Readme` uses the entire body when the conservative tracker is dangling, otherwise rewrites outside conservative fences and the actual dangling tail. A decoy close carrying an info string can hide a dangling tail from the conservative tracker; completion re-neutralizes that tail before adding the delimiter. Closed conservative fences outside these ranges retain markers verbatim. The original source must be neutralized before a synthetic close is appended; otherwise #405's defense would be weakened.

`ResearchReport::render` in `src/search/engine.rs` applies `FetchResult::with_heading_offset` (`src/fetch/converter.rs`), then `truncate_with_note` (`src/markdown.rs`) at `MAX_PAGE_BYTES`, then `finish_report_body` with `ReportBody::Fetched`. `with_heading_offset` shifts HTML-derived headings and preserves plain-text literals and terminal blank lines before the byte cut. `format_readme_section` in `src/github/format.rs` applies the byte cut at `MAX_README_BYTES`, heading shift, note, then `finish_report_body` with `ReportBody::Readme`. The generated note contains no YAML marker, so placing it before neutralization changes no marker behavior. When the cut is inside code, the note remains inside the completed code block.

Only the report composition boundaries invoke completion. Already unclosed short bodies also need completion to protect following sections. Fully closed bodies get no extra delimiter. Standalone fetch and Slack output contracts, CLI flags, JSON schemas, SSRF, and redaction are unchanged. The `MAX_PAGE_BYTES` (4,500) and `MAX_README_BYTES` (24,000) source budgets remain; the synthetic delimiter, like headings and the note, is formatting overhead outside those budgets. Container content is retained without adding container closing syntax; only a top-level dangling code block can absorb the later top-level report sections.

A local line scanner was rejected: it manufactured a new code block after a normal HTML comment, a closed list fence, or a pre/CDATA block, and each case needed another ad hoc exception. Wrapping the entire body would turn prose, headings, and links into literal code. Dropping the unfinished block would discard primary-source text inside the existing budget. Completion retains that text with a small structural addition, at the cost of a parser dependency, a forward scan, and a copy when completion is needed.

## Confirmation

T-SE023 in `src/search/engine/tests.rs` and T-GF048 in `src/github/format/overview_tests.rs` exercise the actual report formatters with closed source bodies whose closing delimiters lie after the byte cap. They compare literal closing-fence and section boundaries instead of repeating the production parser. They cover both fence characters, differing widths, decoy closing lines, YAML markers, the second page and Failed URLs/Sources, and all three recent GitHub sections. T-SE023 also keeps the info-string false-close YAML and section check. T-GF048 retains short and truncated HTML-comment, list, pre/CDATA, CR and trailing-tab bodies unchanged at the section boundary, and checks the whole-body YAML fallback with a prior closed block.

T-MD038 in `src/markdown.rs` supplies short, bare-opening, closed, invalid-info, indented-code, CRLF/CR and trailing-tab controls so completion does not add a fence to ordinary code or alter an already closed body. T-FC030 in `src/yaml.rs` covers the converted inline-code shape from T-C042 with an earlier closed block, without the server T-C042 requires. T-C042 in `tests/output_injection.rs` remains the CLI pipeline check for that composition.

The existing cap, UTF-8, line-boundary, heading-shift, and YAML-injection regressions stay; they defend separate failure conditions. These boundary assertions do not establish arbitrary CommonMark conformance or real Web or GitHub responses.
