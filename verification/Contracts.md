# Scout command contracts

This audit follows all six CLI entry points on the working tree based on `bdecbf2`, including Slack, images, and optional browser rendering. The Lean file models discrete decisions, lengths and loop transitions. The mapping below is a source review. Rust, its dependencies, and the OS have not been translated into Lean. A test name denotes executable evidence for particular inputs.

The proof file contains 45 named theorems and five concrete examples. The original audit runs executed 538 cases with default features and 568 with all features including ignored cases. Both runs had zero skips. Before the interrupt fix, the late-subscriber assertion failed under paused Tokio time.

Run the proofs with `lean +leanprover/lean4:v4.36.0 verification/Contracts.lean`. Run the Rust suites with `SCOUT_NETWORK_TESTS=1 cargo nextest run --locked` and again with `--all-features --run-ignored all`. The latter requires a supported browser.

## Command boundaries

| Path | State transition and invariant | Evidence and assumptions |
| --- | --- | --- |
| CLI and positionals | A literal leaves the stdin slot untouched. A consumer takes the slot or returns an error. At most one value is supplied by stdin per resolution. | `tools/input.rs::read_args` owns one `Option` and calls `take`. `stdin_bound` counts successful consumptions for any list of consumers. An empty buffer or a missing terminal argument can stop earlier. |
| Credentials and config | Env lookup stops at the first nonempty credential. The helper runs at most once per lookup. Successful Brave/Slack initialization is cached. Failed initialization can be retried. | `secret_source::resolve` returns immediately on an env hit and takes a `FnOnce` runner. `Scout::{brave,slack}` use Tokio's `get_or_try_init`. `tools/config.rs` rejects a configured invalid value before dispatch. This assumes the documented behavior of Tokio and the process environment. |
| Search | Missing or null `web` yields an empty result. Present results retain order, cardinality and duplicates. | `WebSearchResponse::into_results` moves the vector. `search_order` proves identity in the model. An empty output alone cannot distinguish `{}` from `{"web":{"results":[]}}`. |
| Research | Of the first `min(depth, sources.len())` ranked sources, each completed attempt contributes exactly one fetched page or one failure. Sorting by the unique original index restores rank within each output list. | `SearchResults::fetch_pages` enumerates once, collects all outcomes, sorts, then pushes once per outcome. `research_accounts_for_each` proves the count by induction. After sorting, `outcome_order` proves both projections preserve source order and duplicate occurrences that pass their predicate. Command cancellation before collection completes produces no such report. |
| Fetch / source and HTML | Non-HTML source text takes the literal-text path unless JS was requested. The early browser branch and the thin-extract retry are mutually exclusive. | `Fetcher::page` returns early for source text. The later branch includes `!need_js`. `at_most_one_render` checks every combination of the three controlling booleans. Browser launch success and article quality are external outcomes. |
| Fetch / images | A returned image has one of four signatures and a matching output format. Declared and sniffed formats converge at the same final check. | `download_image` rejects unsupported declarations, JS and mismatched signatures before returning bytes. The four format predicates have disjoint first bytes, enumerated in `unique_image_prefix`. Matching a prefix cannot prove the rest of the file decodes as an image. |
| Fetch / Slack | A page continues iff it advertises more, supplies a nonempty cursor, and another page is permitted. Dedup retains the first message for each present timestamp. A missing timestamp is kept. | `fetch_replies` appends before the continuation test. The loop permits at most 50 iterations. `page_continues_iff` covers the eight combinations. `HashSet::insert` succeeds once per distinct timestamp. The HTTP tests count calls and cover repeated parents and missing cursors. |
| Repo-tree | Every emitted entry is a blob satisfying both optional filters. Output order is a subsequence of API order. | `filter_tree_entries` compiles the glob before iteration, then chains three stable filters. `tree_filters` checks the truth table after treating an absent filter as true. `tree_order` proves the three filters produce a subsequence of the input. GitHub may itself truncate a tree. |
| Repo-read | Nonempty inline content takes no blob request. Missing or empty content chooses one logical blob request, which can retry. For a validated nonempty in-file range, the selected lines form a nonempty contiguous subsequence. | `GitHubClient::file_body` consumes the inline string. `blob_request_iff` covers presence and length. `repo_slice` covers the arithmetic after `parse_line_range`. If there is no end, substitute the file length. `repo_window` and `repo_window_count` cover exact contents and count for arbitrary bounds. Starts beyond EOF take a separate diagnostic branch. |
| Repo-overview | Failure of the repository lookup prevents all four section lookups. Once it succeeds, each failed list adds one ordered note/reason and contributes an empty list. A missing README is a healthy absence. | `repo_overview` awaits the lookup before the join. It processes the three list results in fixed order. `failed_sections` bounds their failure count. `outcome_order` gives the order of failures once outcomes are in processing order. `repo_overview_sections_match_in_markdown_and_json` and `repo_overview_distinguishes_missing_empty_and_invalid_readme_bodies` exercise the actual envelope. |

## Bounds and composition

| Component | Derivation or counterexample |
| --- | --- |
| Retry and classification | With zero retries the operation runs once. At each additional step it either returns immediately or spends one retry. `retry_budget` proves the bound for any sequence of decisions. `Classification::delay` can stop earlier on a nonretryable error or an excessive server hint. Past reset dates give zero seconds by `expired_hint`. Wall-clock completion also requires the runtime to poll the task. |
| HTTP body | Headers and the existing head are checked before the first chunk. The full-body reader rejects chunks larger than the remaining space before copying. The diagnostic reader copies at most the remaining prefix. See the transition table and witnesses below. |
| Envelope and exits | Default creates two empty vectors and successful `push` is the only operation extending either. `notes_and_reasons` proves equal lengths in every reachable state. Testing notes alone therefore decides emptiness. Error retryability is derived from the same error code used for JSON and process status. |
| Redirects, DNS and browser | `download::final_response` sends at most `max_redirects + 1` requests and replaces the current URL only after validating the next URL. The browser waits for its own frame/loader pair before reading the DOM (`loader_matches`). Only a paused request grows the DNS-check set. At capacity it removes one before pushing, so `pending_checks` proves the bound and the nonempty precondition of the awaited pop. The proxy attempts approved addresses with each wait clipped to the remaining deadline (`dial_budget`). These local gates do not prove properties of an upstream proxy, DNS service, browser or scheduler. |
| Encoding and markup | Detection returns a trusted decoded result only after an allowlisted encoding and a clean decode. Explicit labels and BOMs take separate paths. A detected encoding can still be a different valid interpretation of the bytes. In `converter/html.rs`, a missing inline backtick width always exists because the interval includes one more than the longest run. `fence_wider` also proves the generated block fence exceeds every content run. HTML conversion and CommonMark interpretation rely on their respective parsers. |
| HTML tables and metadata | A remembered header index always identifies an inserted nonempty row. It is recorded immediately before insertion and rows are removed only after collection. `write_row` pads and takes exactly the maximum width. `agent_search::endpoint` returns only after the first matching method and template pass their checks and parsed origins compare equal. |
| File output | `save_new_file_with` returns success only after exclusive creation, write and sync (`save_success`). On a write/sync error it attempts removal. The previous README promised removal. On macOS an isolated harness using the repository’s save function wrote a partial file, changed its temporary parent directory to mode 0500, and returned an injected write error. Removal failed and the partial bytes remained. The cleanup result is explicitly discarded. Both READMEs now describe the condition. OS failure and concurrent filesystem mutation are outside the proof. |
| Candidates | The candidate loop starts with a fixed cell budget and uses checked subtraction before each eligible distance computation. A failed subtraction returns no candidates. `dp_budget` proves conservation of the remaining budget over every admitted sequence. Stable sorting preserves source order among ties, then `take(top_n)` bounds output count. This bounds DP cells evaluated inside the recurrence, not total allocated bytes. |
| Signals | Once the interrupt branch is selected, cancellation must be observable by both existing and later subscribers. The previous sender lost the update with zero receivers. The regression test starts with the builder's sender-only state, drives SIGINT and subscribes afterwards. `sticky_interrupt` proves persistence across receiver counts given the `send_replace` operation and the absence of subsequent resets. Simultaneous readiness does not imply signal priority in the unbiased select. |
| CI and release | The CI job requests loopback tests and builds both feature configurations. The release job depends on the build job and validates a version before publication. Workflow order supplies prerequisites; it does not establish that a remote runner ran this checkout, that artifacts exist, or that publication succeeded. |

## XHTML raw-text preprocessing

| Input at or after cursor | Next scan position | Output action |
| --- | --- | --- |
| No literal less-than sign remains | Stop | Finish with the uncommitted suffix |
| Less-than sign, unrecognized name or boundary | After the less-than sign | Leave source pending |
| Recognized name, missing unquoted closing angle bracket | Stop | Leave all remaining bytes unchanged |
| Recognized start tag ending in a slash immediately before the unquoted closing bracket | After that bracket | Copy the pending prefix before the slash and emit an explicit closing tag with the canonical lowercase name |
| Other recognized start tag | At the next matching raw-text end-tag prefix, or EOF | Leave the entire skipped span pending |

The lookup accepts seven ASCII names case-insensitively. A longer name is excluded by the delimiter test. Inside a recognized start tag, single and double quotes mask angle brackets until the same quote appears. A rewrite consumes a positive number of bytes. Consequently zero copied bytes means exactly zero edits, and the borrowed/owned result can be selected by the committed offset alone (`xhtml_owned_iff`). An empty output buffer allocates on its first write.

For a UTF-8 input, every new slice starts at zero, EOF, an ASCII less-than sign, or just after an ASCII delimiter. A closing-tag search begins after the start tag and never goes backwards. Each continuing transition strictly reduces remaining bytes (`xhtml_cursor_progress`). `first_lt_after_prefix` and `first_lt_absent` cover both outcomes of skipping directly to the next literal less-than sign. Inductively both scanners choose the same candidate, append the same pending bytes on edits, and copy the same suffix on exit. The preprocessor can also rewrite text inside an HTML comment: `<!-- <STYLE/> -->` becomes `<!-- <STYLE></style> -->` before DOM parsing.

The differential run against `e75f107` compared both bytes and Cow variants for all 204,205 concatenations of zero to four tokens from this alphabet: `猫`, `<`, `<script`, `<STYLE`, `<title`, `<scriptlet`, `>`, `/>`, `</script>`, `</style`, `<textarea/>`, `<iframe/>`, `<noscript/>`, `<template/>`, form feed, equals followed by a single quote, equals followed by a double quote, single quote, double quote, slash, and space. The Rust suppression tests cover multiple edits, UTF-8 gaps, quoted brackets and an incomplete final tag.

## Shared network error classification

| First matching condition | Error kind | Inspect nested causes? |
| --- | --- | --- |
| Timeout | Timeout | No explicit decode-cause scan |
| Connection failure | Temporary failure | No explicit decode-cause scan |
| Decode error with an I/O cause | Temporary failure | Stop at the first I/O cause |
| Other error | Unknown | Only decode errors start the scan |

Brave, Slack, GitHub and the general fetcher use this classifier for reqwest errors. The old transient predicate rechecked timeout after the caller had excluded it. `network_classification_agrees` compares the old and new decisions for all sixteen combinations of the flags, including overlaps. `decode_io_iff` proves first-match search succeeds precisely when a finite source chain contains an I/O cause. These results assume stable reqwest predicates and a finite source chain. Retry execution also depends on the configured budget. The loopback tests distinguish a dropped response body from malformed JSON: both can fail during decoding, but only the former fixture yields a temporary failure.

## Report fences and YAML marker rewriting

| Conservative scan before the line | After the line | Candidate byte offset | Result if input ends here |
| --- | --- | --- | --- |
| Closed | Closed | Current line start | None |
| Closed | Open | Current line start | Current opener |
| Open | Open | Retain previous candidate | Same opener |
| Open | Closed | Retain previous candidate | None |

The initial fence is closed. Each finite line sequence terminates because the Rust loop visits each segment of LF-split text once. The first line starts at byte zero, and every later start follows an ASCII LF, so all visited offsets are UTF-8 slice boundaries. The increment after the last line is unused. For arbitrary scan transitions, `candidate_opener_agrees` proves that observing the candidate only in the open state reproduces the original optional offset. `candidate_opener_valid` lifts the validity of input line starts to every returned offset.

When finishing a report, a conservative opener contributes its own offset for fetched pages and zero for a README. The parser's opener contributes its own offset in both modes. Take the earliest available offset, or none when both are absent. `rewrite_start_cases` proves this rule for all offsets, both modes and both optional signals. Only the parser's opener requests a synthetic closing fence. A four-space indent followed by three backticks, LF and three hyphens is a counterexample to agreement of the two scanners: the conservative offset is zero and the parser reports no dangling fence.

After truncation, an owned string can keep its prefix and replace the suffix at the returned offset. A rewritten marker replaces three ASCII bytes with three asterisks and either preserves its remainder or discards whitespace. Other lines and LF separators are copied unchanged. `yaml_suffix_fits` proves the sum of line byte lengths never increases, so the replacement fits the existing string capacity. An uncut input still returns the original borrow.

Compared with `cd9203a`, all 16,105 sequences of zero to four lines over the fixtures below matched on the conservative offset and on the fetched-page and README output bytes and ownership. For every byte budget from zero through input length plus one, truncation also matched (307,316 comparisons). To reproduce, join each sequence with LF. Use the empty line, 猫, three hyphens, three dots followed by space and TAB, three and four tildes, three and four backticks, four spaces followed by three backticks, three backticks followed by lang, and CR. The test `truncation_rewrites_only_from_the_last_unclosed_fence` covers a closed block followed by a wider unclosed block after multibyte text.

## Byte caps and line windows

| Operation and state | Transition or output | Evidence |
| --- | --- | --- |
| Full body, accepted head of size `used ≤ cap` | Accept an entire chunk iff its size fits the remaining space. Otherwise return the size error. EOF returns the accumulated bytes. | `chunk_room` equates the subtraction guard to the original sum guard. `accepted_chunk_bounded` closes the induction over accepted chunks. |
| Diagnostic snippet, room remains | Append the prefix of the chunk that fits. Stop at the cap or EOF. A zero cap makes no read. | `snippet_prefix` proves the resulting bytes equal the capped prefix of the concatenation for arbitrary byte lists. Its result has length at most the cap, so the argument repeats at each chunk. An infinite stream of empty chunks gives no termination guarantee. |
| Line window, offset ≥ total lines | Return the original line count and the beyond-EOF message, including on empty content. | Both revisions count Rust `str::lines()` and use the same branch before selection. |
| Line window, offset < total lines | Take through the inclusive end (default EOF), skip the offset, and number each emitted line by its original one-based index. | `repo_window` proves equality to the corresponding half-open slice for any list and bounds. `repo_window_count` proves its exact length. |

The byte bound applies to accumulator length after an accepted head. Allocation capacity and bytes already held by the HTTP library are outside it. At `b370236`, a three-byte head followed by two bytes at cap four grew to five before rejection. Both readers now avoid copying the excess. Error text has a separate UTF-8 decoding step: 65,536 bytes of 0xFF produce 196,608 UTF-8 bytes of replacement characters. Thus a raw-byte cap does not imply the same cap on decoded diagnostics.

The range parser rejects a zero start or reversed bounds. The internal formatter also has defined behavior when called directly: start zero selects from line one, and an end before an in-file start yields empty text. The total includes unselected lines. A final LF does not create an extra empty line. The formatter counts lines first for alignment, then scans the requested prefix again to write the output. It no longer retains all line slices or a separate formatted string per selected line. To compare against `b370236`, exhaust lengths 0–5 over x, 猫, LF, CR and TAB, starts 0–7 or usize::MAX, and ends drawn from the same set or omitted. All 351,540 pairs of total count and rendered text matched.

## File-name candidate distance

Let `D[i,j]` be the optimal string alignment distance between prefixes of `i` and `j` Unicode scalar values. Empty inputs return the other length immediately. For nonempty inputs the row buffers have these roles:

| Point in row i | Older | Previous | Current |
| --- | --- | --- | --- |
| Before the first cell | Row i−2 when i ≥ 2 | Row i−1 | Set column zero to i |
| Computing column j | Read j−2 for an adjacent transposition only | Read j and j−1 | Read j−1, then overwrite j |
| After rotation | Former previous | Completed row i | Former older, ready for reuse |

Row zero starts at `0..=n`. The first row never reads the older buffer. In later rows, induction over columns shows that every cell reads exactly the predecessors in the full matrix. No cell reads stale scratch data. Assuming this row recurrence, `osa_rows_agree` proves in Lean that rotation retains the correct pair at every subsequent row. The final score is therefore identical, as are the distance filter and stable ranking for any completed candidate scan.

At the 512-character limit on both inputs the matrix at `8266596` held 263,169 distance cells. The three buffers hold 1,539. Both versions evaluate the same cells and reach the same yield before each multiple of 16 rows. For a differential check, compare scores and yield counts on all ordered pairs of words of lengths 0–5 over `a,b,猫` (132,496 pairs). Also cross lengths 0, 1, 2, 15, 16, 17, 31, 32, 33, 511 and 512 using repeated `ab猫` and `ba猫` (121 pairs). All matched. The Rust test `transposition_counts_as_one` exercises separated swaps and the restricted edit distance of three from `CA` to `ABC`.

## HTML whitespace in ordinary text and image alt text

`html::collapse` starts with empty output. In the table, whitespace means exactly Rust's `char::is_ascii_whitespace`: space, TAB, LF, FF and CR. Vertical tab and nonbreaking space are copied literally.

| Output suffix before the character | Next character | Append | New suffix |
| --- | --- | --- | --- |
| Either | Non-whitespace | The character itself | No space |
| Empty or ends in a non-space | Whitespace | One ASCII space | Space |
| Ends in a space | Whitespace | Nothing | Space |

At `1bc120f`, the separate flag starts false, matching the empty output. A non-whitespace character cannot be an ASCII space, so appending it clears both the old flag and the suffix condition. A whitespace character leaves one space at the end and sets the old flag. By induction the flag equals the suffix condition after every prefix and both implementations emit the same string, including leading and trailing runs. This is a contract of the text helper. Its callers may subsequently trim or escape that string.

To reproduce the transition comparison, run both versions of `collapse` on each of the prefixes `""`, `"x"` and `"x "` followed by each `char::from_u32` value from 0 through 0x10FFFF, skipping invalid scalars. All 3,336,192 outputs matched. The Rust test `image_alt_preserves_one_space_at_each_edge_and_non_ascii_spaces` checks the rendered Markdown through the HTML parser.

## Slack truncation proof

Let `n` be the source byte length, `B` the budget, and `e` the retained source end. When `n ≤ B`, the function returns `None` and the caller uses the original string. Otherwise both requests to the common prefix helper use budgets at most `B < n`. Under precisely that condition it implements the old Slack rule. At equality the two helpers can differ: with source `a\nb` and budget 3 the whole string fits, whereas the old cut helper alone returns 2.

1. Rust's `floor_char_boundary` returns a UTF-8 boundary at or below the budget. One byte past an ASCII LF is also a boundary. Taking the last such LF or using the floored end establishes `e ≤ B`. See `slack_cut_agrees` and `cut_bound`.
2. A dangling opener returned by the parser begins at a line start `s < e` because it contains at least three ASCII marker bytes. If its close does not fit, the new end is the maximum of `s` and a bounded cut at `B.saturating_sub(width + 2)`. Both choices are UTF-8 boundaries strictly below `e`. The natural-number variant `e` decreases, proving termination. See `slack_cut_decreases`. The fence width comes from an allocated Rust string, so adding two cannot overflow `usize`.
3. A synthetic close costs exactly one LF, `width` ASCII delimiters, and one LF. It is emitted only after the fit check. CR/LF and tab/space substitutions preserve byte widths and offsets. The retained body therefore fits `B` by `slack_closed_body_fits`. The truncation note counts retained **source** bytes, and is appended outside this budget. `cr_width` and `remaining_cr` formalize the one-character substitution. `prefix_offsets_preserved` lifts byte widths to every prefix of every character list by induction. In the forward Rust loop the next byte has not yet been modified.
4. `every_small_cut_reports_a_valid_source_prefix_and_budgets_the_close` exercises the actual formatter at every budget of four UTF-8/line-ending fixtures. Parser acceptance of a synthetic close is covered by integration with pulldown-cmark on the test cases. The arithmetic proof assumes the parser's offsets designate the reported fences.

## Slack permalink routing

The path checks below run on the path serialized by `url::Url`, after workspace validation.

| Consumed prefix | Required next input | Value retained |
| --- | --- | --- |
| Start | Literal `/archives/` | Remaining path |
| `/archives/` | Nonempty channel followed by the first literal slash | Channel as encoded, including any `%2F` |
| Channel and slash | Literal `p`, then at least seven ASCII digits through end of path | Seconds and the last six digits, joined by a dot |

Failure at any step returns `None` to the fetch dispatcher. In the locked `url` 2.5.9, `path_segments()` strips the leading slash and splits the remaining path on every literal slash. Thus every path accepted by the three-segment check at `1f740f2` passes the steps above with identical slices. Conversely, the first-slash split excludes slashes from the channel, and ASCII digits exclude them from the timestamp. A successful parse therefore has exactly the three original segments. Query and fragment are outside the serialized path. Host validation and query selection use the same parsed URL in both versions.

Run `cargo test --locked slack::url::` for the Rust boundary cases, including six versus seven digits, a literal trailing slash, and an encoded slash in the channel.

## Slack mention scanning

| From the current cursor | IDs emitted | Text replacement |
| --- | --- | --- |
| No `<@`, or no following `>` | Stop | Copy the remaining text |
| Empty ID, whitespace in ID, or `<` in ID | Skip through the first `>` | Preserve the entire candidate |
| Valid ID | Emit once, in source order | Prefix `@` to the first nonempty cached name, embedded label, or the ID |

The eager scanner at `6ca9417` and the iterator start at byte zero. Given equal cursors, both choose the first opener and the first subsequent closer, split once at the first pipe, and apply the same ID predicate. Both stop on an incomplete candidate. Otherwise the next cursor is one byte past the ASCII closer, including when the ID is invalid. This strictly advances to a UTF-8 boundary. Induction over candidates gives the same ordered spans. The renderer copies each gap and the final suffix, which also covers input with zero spans.

For a differential check against that revision, compare both the ID iterator and the replacement string with cache entries `U → 名` and `V → ""`. Exhaust lengths 0–7 over `["<", "@", ">", "|", "U", "文", " "]` and lengths 0–5 over `["<@U>", "<@V|v>", "<@Z|>", "<@>", "<@", "<@bad<@U>", "🦀", ">"]`. All 998,249 generated cases matched.

## Other reproducible contract limits

Two parser comments previously claimed rejection of control characters in general. Both accept an embedded TAB. In a shell supporting ANSI-C quoting, run `scout --json repo-read o/r file --ref $'a\tb' --lines 0` and `scout --json repo-read o/r $'a\tb' --lines 0`. Both reach the later invalid-line-range error. Ref and path validation run before range parsing, so these observations require no network or credentials. The upstream cleanup removed both comments.

The proof inventory quantifies over the stated inputs and transitions. Memory exhaustion, process termination, arbitrary parser implementations, and behavior of remote services need separate specifications. Passing the Rust tests does not establish equivalence of all Rust executions with the Lean models or completeness over every unstated property.
