# Production Rust reduction trials

The baseline (`5c4d8ef`) contains 7,543 production Rust lines. The
2026-12-04 checkpoint (`d4eb11a`) contains 6,923. The target is 3,771.
The corresponding tracked-file counts were 32,365 and 37,232. These are
counts at those revisions, including the original verification journal.

| Alternative | Reason to reconsider only if the contract or cost changes |
| --- | --- |
| Decode Slack status and typed payload together | The derived envelope rejected duplicate `ok` keys. The current decoder uses the last value and reports an API error before validating the payload. |
| Fetch only GitHub’s default branch from repository metadata | A response containing only `default_branch` proceeded to the tree request. The current command fails at metadata validation, after one request. The prototype also added seven production lines. |
| Share a DOM between endpoint discovery and Markdown conversion | The parsers disagree on meta elements inside `noscript` and following a self-closing script. Guarding the shared path added 16 lines and extra source scans. |
| Use one reader for diagnostic snippets, image signatures and capped bodies | At the exact limit the diagnostic reader returns immediately, while a successful body still requires EOF. Image detection retains the whole final chunk. The common prefix reader added five lines. |
| Use borrowing formatters throughout Markdown link output | The prototype added four production lines and routed every scalar through a formatter. Writing only issue labels and pull markers directly into GitHub rows removed 21 lines and preserved the label sequence. |

From the repository root, retrieve the full trial record and its original
state diagrams with `git show d4eb11a22db92dd20191257acb32d3b4d2cd7752:verification/Scope.md`.
To repeat the counts on a checkout, run the following commands. The Rust
counter excludes blank lines, comments, test-only items and proof harnesses.

```sh
uv run --script verification/production_lines.py
git ls-files -z | xargs -0 cat | wc -l
```

The [verification scope](../../verification/Scope.md) links the current
contracts to their proofs and executable checks.
