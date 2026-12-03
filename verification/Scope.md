# Observable CLI contracts

The scope is the six variants in `src/tools/params.rs`, from argument resolution through stdout, stderr, exit status, and file creation. The table names the implementation and the strongest evidence available for each route. The theorems in [Contracts.lean](Contracts.lean) and the adjacent Lean files describe local decisions with supplied inputs. Rust tests run the implementation. Neither establishes that an upstream service returns truthful or complete data.

| Route and modules | Observable contract | Evidence and boundary |
| --- | --- | --- |
| search · brave, parallel, tools/query | Both providers discard empty URLs and URLs containing CR or LF. Markdown lists the remaining URLs in response order, including duplicates. JSON retains the corresponding source records. | `retained_urls_nonempty`, `search_retains_in_order`, `search_lines_roundtrip` and `search_stdout_roundtrip` cover filtering and output framing. Mock Brave responses check stdout and JSON when some or all rows are discarded ([#642](https://github.com/thkt/scout/issues/642)). |
| research · search/engine, tools/query | Fetch at most the requested prefix. Report successes and failures in rank order within each group. A failed lookup and an empty result are distinct outcomes. | `research_selection`, `research_accounts_for_each`, `research_dispatch`. Each selected occurrence owns one result slot. `all_slots_ready` in [Search.lean](Search.lean) recovers the input order after every rank completes, including duplicate URLs. `research_restores_order` establishes the same order for the former rank sort. The five-slot concurrency test exercises refill and out-of-order completion. |
| fetch · fetch/download, extractor, converter, charset, body_limit | The capped body reader checks each chunk before appending it. Image signature detection can buffer a whole chunk before this check. Render at most once and report fallback or uncertain decoding. Plain text keeps literal heading syntax. | [Kani chunk-size check](body_chunk.rs), `complete_body_or_reject`, `at_most_one_render`, the fetch media-type integration tests and query tests. Readability, decoding quality and HTML-to-Markdown equivalence are outside these proofs. |
| fetch --output · tools/save | A successful save creates a new file with the received image bytes. An existing file survives. Cancellation observed before the save prevents creation. | `saved_verbatim_iff`, `existing_file_preserved`, `interrupted_image_fetch_writes_no_file`. The file model assumes a single writer. A failed cleanup can leave a partial file. |
| fetch (Slack) · slack/url, client, mention, format | Page continuation requires more results, a cursor and remaining budget. Cap the rendered thread, flag omissions, and resolve names when available. | `page_continues_iff`, `slack_closed_body_fits`, Slack HTTP and format tests. No proof of API pagination completeness or name resolution. |
| repo-tree · github/helpers, format, tools/repo | Compile the path glob before contacting GitHub. Emit matching blobs in input order and report GitHub's truncation flag. | `tree_selection`, `tree_filters` and tree formatting tests. `invalid_repo_options_fail_before_any_request` checks that a bad pattern, range or encoding returns 65 with zero requests to a server configured to return 404. Predicate truth, tree completeness and glob library semantics are inputs. |
| repo-read · github/encoding, helpers, tools/repo, typo | Validate the encoding hint before contacting GitHub. Return the selected inclusive line interval, with its encoding label. A failed optional spelling lookup leaves the primary not-found error intact. | `repo_line_at`, `repo_window_count`, `repo_decode_agrees`, `dp_budget`. [RepoRead.lean](RepoRead.lean) proves `known_missing_survives` for every modeled event sequence and `deadline_at_each_stage` for the two active phases. The request-flow tests exercise a deadline before the file response (124) and after an observed 404 during optional tree lookup (66 with no candidates). `suggested_path_readable` proves that every hint passes the path parser, including after ranking and truncation. The 4,096-entry cap applies to the whole tree. `candidate_tree_bound` proves that selecting readable blobs leaves the matcher within the same bound. The handler tests both 4,096 and 4,097 entries containing directories. Decoding a source to its author's intended text is outside the model. |
| repo-overview · github/format, tools/repo | Required metadata failure stops the command. Optional failures produce paired notes and reasons. Nest README headings and preserve code during the heading edit. Emit the README last. | `failed_sections`, `notes_and_reasons`, `heading_gap_preserved`; request-flow and overview formatting tests. The heading proof assumes parser-supplied disjoint edit ranges. Markdown parser tests check that the three list headings survive a truncated README comment, CR-only fence lines, and a tab after a closing fence ([#641](https://github.com/thkt/scout/issues/641)). |

## Fetch rendering decisions

The first matching row determines whether the browser runs. Endpoint lookup
applies only to HTML when requested. Returning downloaded content preserves its
decode uncertainty. A successful render clears that flag.

| Condition | Browser action | On success | On failure |
| --- | --- | --- | --- |
| Explicit JS, feature disabled | No call | — | Return the feature error before downloading. |
| Source text, automatic mode | No call | Keep the literal body. Skip endpoint lookup. | — |
| Explicit JS, or an HTML page detected as JS-dependent | Render before extraction. | Extract content and look up the endpoint in the rendered document. | Explicit mode returns the error. Automatic mode uses the downloaded document for both. |
| Automatic mode with a thin extraction, raw mode off | Render after extraction. | Extract content from the rendered document. Look up the endpoint in the downloaded document. | Keep the original extraction and downloaded document. |
| Other HTML | No call | Use the downloaded document for both. | — |

With the feature disabled, an automatic render takes its fallback without
calling the browser. `Scout.Render.same_dispatch` proves that the Lean models of the old and new
dispatch logic produce the same call count, page or error, source documents,
and decode uncertainty for each combination of inputs. The model takes media
classification, the two heuristics and the browser outcome as inputs.
[Render.lean](Render.lean)

## Shared modules and remaining boundaries

| Modules | Checked behavior | Boundary |
| --- | --- | --- |
| main, lib, cli, envelope, signals, errors, config, builder | Interrupt notification stays set. Rust tests cover exit classification, JSON envelopes and stdout framing. | `sticky_interrupt`, `transport_exit_contract`. Clap, OS signals, write failures and process scheduling have no end-to-end proof. |
| classify, retry, clock, secret_source, redacted | Retry only eligible outcomes with remaining budget; credential resolution obeys environment precedence. | `retry_reaches`, `retry_budget`, `expired_hint`; secret-source tests use injected commands and clocks. No live credential-store or wall-clock guarantee. |
| fetch/ssrf, cdp, agent_search, rendering_heuristics | Direct and proxy egress have different resolution boundaries. The browser path bounds pending checks and uses loader/frame events. | `pending_checks`, [Kani dial budget](dial_budget.rs), `loader_matches` and loopback/browser fixtures. These local properties do not certify network isolation, remote hosts or browser behavior. |
| markdown, yaml, fetch/converter/html | Copy gaps between heading edits, bound marker repair, and preserve parser byte offsets across line-ending normalization. | `heading_gap_preserved`, `closes_fence_iff`, `yaml_suffix_fits`, `prefix_offsets_preserved`. HTML conversion, YAML neutralization and final Markdown reparsing have fixture coverage, not a grammar-wide equivalence proof. |

## repo-read deadline transitions

```mermaid
stateDiagram-v2
    [*] --> Validate
    Validate --> Rejected: invalid local option
    Validate --> RequestFile: options valid
    RequestFile --> Timeout: budget expires before observed result
    RequestFile --> Done: file or other primary result
    RequestFile --> Missing: file 404, suggestions disabled
    RequestFile --> LookupHints: file 404, suggestions enabled
    LookupHints --> Missing: hints complete, fail, or run out of time
```

`Timeout` exits 124. `Missing` exits 66 for the original path. A completed hint lookup may attach candidates; a failed or expired lookup attaches none. The budget also covers earlier input and credential resolution. The proof starts at the pending primary operation and treats the observed ordering of events as input.

## Heading and fence transitions

| Input seen by the heading editor | Result |
| --- | --- |
| Closed leading frontmatter, code, or a nested block | Copy the original bytes. |
| Top-level ATX heading | Replace the opening hash run; cap the result at six. |
| Top-level Setext heading with soft line breaks | Emit one ATX heading and fold the title lines. Escape a literal trailing hash run that would become a closing delimiter. |
| Setext heading with an explicit hard break | Preserve its source. For example, `a␠␠\nb\n---` keeps level two even with an offset of two. A single ATX line cannot encode that break using its original Markdown spelling. |

The parser supplies heading ranges. The conservative YAML scan has a separate purpose and accepts additional apparent openers. Once open, a fence closes only on up to three leading ASCII spaces, the opening marker repeated at least its original width, and optional trailing spaces, tabs or CR. A shorter run, a different marker, or trailing text keeps it open. The Lean close theorem starts after whitespace separation; Rust regression cases cover the separation itself.

`Markdown.cut_prefers_complete` in [Markdown.lean](Markdown.lean) models the reverse search from the UTF-8 cut. A bare CR ends a line. A CR immediately before an LF outside the budget cannot end a complete CRLF pair. A bounded test checks the selected prefix against every legal byte cut for mixed line endings and multibyte characters. `Markdown.read_escaped` proves that decoding the formatter's escaped delimiters recovers the original bytes modulo CR/LF folding. Rust parser tests check displayed labels and destinations with backslashes or literal named and numeric character references. Research query and source fixtures retain the visible type parameters in `Vec<T>`; HTML conversion fixtures check parsed link and image attributes after the HTML and Markdown parsing stages.

Fence repair analyzes normalized line endings and trailing tabs. When embedding a fetched page in research or composing Slack messages, scout replaces tabs on recognized closing fences with spaces. The parser regression checks that a tilde fence closed by three tildes and a tab leaves the following `## Sources` visible as a level-two heading. Tabs in the code itself, standalone plain-text fetch output, and the fetched page’s Markdown in research JSON keep their original spelling. An unfinished HTML comment in arbitrary plain text can still extend into following sections. The fence model only describes fenced code blocks.

## YAML field encoding

Bounded metadata keeps a prefix of up to 450 UTF-8 source bytes and 900 escaped bytes. The writer stops before the first scalar that would exceed either budget and appends one ellipsis when input remains. The three page metadata values together occupy at most 2,709 bytes including the ellipses. The whole-field writer emits every escaped scalar in a saved image path.

[Yaml.lean](Yaml.lean) models the emitted UTF-8 tokens and proves the encoded bound (`escaped_field_bound`) and exact output when both limits fit (`whole_field`). NUL contributes no bytes in either writer. The Unix CLI regression saves an image with form feed and NEL in the filename and checks the path escapes.

## Extracted article rendering heuristic

For `is_thin_extract`, raw fallback immediately counts as thin. Other
extractions start outside a tag and scan Rust Unicode scalar values in order.
Each cell gives the next state and whether this scalar counts.

| Current state | `<` | `>` | Unicode whitespace | Other scalar |
| --- | --- | --- | --- | --- |
| Outside | Inside, skip | Outside, count | Outside, skip | Outside, count |
| Inside | Inside, skip | Outside, skip | Inside, skip | Inside, skip |

The 50th counted scalar ends the scan with a non-thin result. Earlier EOF
means thin. `ExtractText.nth_agrees` proves that selecting the threshold
element agrees with the old early-exit counter for every finite classified
input and every positive threshold. `ExtractText.thin_iff` characterizes the
result including the raw fallback. Rust tests exercise the actual scalar
classification. The separate pre-extraction body scan has different whitespace
and script handling.

A quoted attribute can contain `>`. For example, an otherwise empty
`<i title=">…"></i>` with 50 letters in place of the ellipsis reaches the
threshold because the first `>` leaves the scanner outside. This limits what
the heuristic establishes about text a reader would see.

## Rechecking the proofs

With elan installed, run the same command as the Formal contracts workflow from the repository root:

```sh
for file in verification/*.lean; do
  lean +leanprover/lean4:v4.36.0 -DwarningAsError=true "$file" || exit 1
done
```

Each Lean file checks independently using the Lean standard library. Warnings are errors, so a placeholder proof using `sorry` fails the check.

Run `kani verification/image_signature.rs` to check the production image signature detector with Kani.

Run `kani verification/body_chunk.rs` to check one append with arbitrary
`usize` lengths. Given a body already within the cap, the production guard
accepts exactly when the sum fits in `usize` and stays within the cap.
Lean's `complete_body_or_reject` covers arbitrary sequences of chunks.

Run `kani verification/dial_budget.rs` to check the timeout for one proxy
connection attempt for any remaining duration up to the 10-second dial deadline.
For every valid address index the divisor stays nonzero,
including when the number of remaining addresses exceeds `u32::MAX`. The
timeout lies between `min(2 seconds, remaining)` and `remaining`.

The Stateright test for CDP command replies runs with
`cargo test --features js-rendering --lib command_reply_event_orderings`.
It explores one page command and up to two paused requests. Each request can
finish its check and receive a successful or failed interception reply. The
model also delivers unrelated IDs and replies from another session. It calls
the same reply handlers and readiness check as the connection, and compares
their results with the expected outcome after each event. Socket delivery,
Tokio scheduling, the five-check capacity limit and eventual progress are
outside this finite model.

## Contracts across command boundaries

The claims below extend the route inventory above. “Returned page” and
“completed request” are inputs to these proofs. A counterexample describes
a possible input, without estimating how often a provider sends it.

| Route | Verified property | Connection to Rust |
| --- | --- | --- |
| All commands · stdin | `stdin_bound` limits stdin to one consumer. For completed reads, `stdin_probe_exact` preserves input through the 1 MiB cap and rejects longer input after at most one extra byte. | `read_args` applies `Read::take` before decoding or trimming. Rust tests check the byte counts and rejection before search starts ([#614](https://github.com/thkt/scout/issues/614)). Stalled and failed reads take separate paths. |
| All commands · success JSON | `degraded_wire_agrees` proves that the flag is set and the reasons field is present exactly when at least one degradation was pushed. | Uses the append-only construction of `Degradation` and Serde's empty-vector omission rule. |
| Service clients | `credential_precedence` and `credentials_exhausted` characterize the first usable environment value and when fallback determines the result. [`retry_wait_bounded`](retry_delay.rs) bounds each admitted sleep at 300 seconds, including provider hints. | The credential input has already been trimmed and validated. Run `kani verification/retry_delay.rs` to verify the Rust delay calculation. A second harness checks equivalence to the previous backoff for every `u32` attempt and every sample in the original range. OS scheduling and request duration are outside these checks. |
| search and research · provider selection | An explicit choice consults only that provider. Automatic selection tries Parallel first and falls back to Brave only when the Parallel key is missing. A lookup error stops selection. | [Search.lean](Search.lean) models the choice and the providers consulted. `src/tools/provider_tests.rs` and `src/tools/budget_tests.rs` cover routing and timeouts during credential lookup, search and page fetching. |
| fetch · charset | `Charset.quoted_separators` in [Charset.lean](Charset.lean) proves that every delimiter within a well-formed quoted parameter is suppressed and scanning resumes outside after its closing quote. An unclosed quote consumes the rest of the field. | A loopback response declares Windows-1252 inside a quoted parameter and UTF-8 outside it. The emitted `£` distinguishes the two decodings. The proof covers field boundaries, not the encoding of the response bytes. |
| fetch · image output | [`signature_matches_each_declared_format`](image_signature.rs) verifies the detected format against the PNG, JPEG, GIF87a/GIF89a and WebP signatures for every byte prefix of length 0 through 12. `sniff_conserves_bytes` shows that the signature buffer and remaining stream reconstruct the full input. `sniff_overshoot` refutes a 12-byte bound on the preliminary buffer: one chunk of 12 + k bytes is copied in full. | Applies to generic or missing MIME, successful reads and Rust's whole-chunk append. The later download limit is a separate check. |
| fetch · browser command | `unrelated_replies_preserve` shows that any sequence of other IDs/sessions preserves the stored successful reply. `command_returns_iff` characterizes release of that reply. | In `Connection::command`, both pending collections must be empty. Processing a message can still fail, as exercised by `interception_failure_is_not_hidden_by_a_ready_command_reply`. The gate proves no deadline or eventual delivery. |
| fetch · Slack | `slack_first_payload` proves first occurrence wins for each present timestamp, for any prior seen set. `slack_untimed` proves every untimed payload survives, in order. | Covers the fetched pages together, before selecting the target. `slack_lookup_once` applies the same first-occurrence rule to authors and mentions: the capped list can go directly to concurrent lookups. `timestamp_dedup_keeps_first_payload_and_each_untimed_message` exercises both properties through rendered thread output. [Slack.lean](Slack.lean) characterizes the exact history row that permits a replies request and the precedence of found, incomplete, and absent targets. A mock returns an older parent with two replies; no replies or user lookup follows. A separate empty page advertises more replies with no cursor. The model consumes returned rows and cannot establish remote completeness. |
| repo-tree → repo-read | `tree_rows_collision` and `listed_path_unreadable` refute unique recovery from fenced rows and universal reuse of a listed path. | Two size-less blobs with paths `["a\nb","c"]` and `["a","b\nc"]` give identical full Markdown, including the count. `RepoPath::parse` rejects the LF in the first path. Structured tree entries preserve the distinction. |
| repo-read · decoding | `encoding_intent_ambiguous` refutes universal recovery of intended text from bytes alone. | The same bytes `C2 A3` decode to `£` under UTF-8 and `Â£` under Windows-1252. Both explicit decodes succeed in `decoding_priority_and_metadata`. Numbered line rendering also discards the distinction between `a\r\nb\r\n` and `a\nb`. |
| repo-overview | `overview_first_page` bounds ordinary issues by the size of the first mixed page. The adjacent witness has five PRs followed by five ordinary issues and returns zero issues. | Assumes the API respects the requested page size. A mocked first page of five PRs produced an empty issue list with one request. The README documents that no replacement page is fetched. |

`unseen_suffix_ambiguous` gives a precise limit to completeness claims.
A consumer observing only the first *n* rows gets the same input from a list
of length *n* and from that list with one more row. No reconstruction function
of that page alone can return both originals. Additional requests or trustworthy
out-of-band information change the premise.

These results leave external-service completeness, byte-to-intended-text
inference, arbitrary HTML/Markdown parser behavior, OS failure and scheduling,
and the correspondence of all Rust paths to the Lean models outside a whole-program
proof. The byte and path collisions above specifically rule out inferring the
original structured values from the corresponding Markdown output alone.

## Command termination and error output

| First completed operation | Next step | Observable result |
| --- | --- | --- |
| Command returns a value or an error | Finish immediately | Its Markdown/JSON output or diagnostic |
| SIGINT or SIGTERM | Set cancellation and drain the command up to the shutdown deadline | Signal diagnostic and exit 130 or 143, including when the command completes during the drain |
| Writing a command result, help or version to stdout reports a broken pipe | Stop writing | Exit 0 |
| The stdout writer reports another error | Try to report the error on stderr | Exit 74 |
| Writing a diagnostic or the version hint to stderr fails | Keep the primary exit status | The diagnostic or hint may be missing |

When a signal and command are both ready, the scheduler supplies the winner. The browser cleanup fixture exercises cancellation, the shutdown deadline, and the resulting process exit status. [Cli.lean](Cli.lean) proves that only an exact `--json` before the first `--` affects usage-error formatting. The executable regression in `tests/cli_integration/display.rs` covers both an option following a parse error and a positional spelling after the delimiter.

## Measured reductions from 5c4d8ef

The primary measure counts nonblank, noncomment physical lines occupied by
production Rust tokens in the binary and library module trees, including all
feature and platform branches. It excludes test-only items, test attributes
and standalone proof harnesses. Run `uv run --script verification/production_lines.py`
from the checkout. The same script accepts an extracted revision's `src` directory.
The baseline is 7,543 lines in 60 files. Half requires at most 3,771 lines.
The secondary measure includes every physical line in tracked text files,
including tests, proofs, comments, workflows and Cargo.lock. The baseline is
32,365 lines in 180 files. For a checkout with all candidate files tracked,
run `git ls-files -z | xargs -0 cat | wc -l` (these files end in LF).
This change leaves 7,424 production lines (119 fewer) and 32,418 tracked
lines (53 more, including the counting script and the new proof).

| Change | Contract and evidence |
| --- | --- |
| HTTP body cap | The consumed prefix and declared length are checked before reading further. Chunk admission uses the production arithmetic in [the Kani harness](body_chunk.rs). An I/O failure uses each caller's existing error conversion. Rust loopback tests distinguish an oversized declaration from a truncated stream. |
| Provider failures | Retry and CLI error construction use the same per-type classification. Hint, retry budget, URL redaction and exit code still belong to the respective provider or CLI layer. The retry tests use a real provider error and a paused clock. |
| Browser startup | After a successful spawn, timeout waiting for the endpoint, invalid stderr and connection failure all await reap before returning their respective errors. Fixture tests check the process group and profile directory after each failure. The launch test checks the entire argument vector in order. |
| Visible body length | Whitespace between visible characters counts once. Leading and trailing whitespace count zero. In [Render.lean](Render.lean), `thin_from_empty` proves the old and new decisions agree for every threshold and finite stream of visible characters. Rust tests exercise the classifier around ignored markup at the 100-character threshold. |
| Fence repair | Slack message and YAML formatting both append a missing line ending and the original fence marker at its original width. The Slack truncation path reserves a separate separator. The parser and formatting tests cover that distinction. |
| GitHub command deadlines | Tree, read and overview receive the same configured budget. Read keeps a confirmed missing-file error across a timeout during the optional suggestion lookup. See [RepoRead.lean](RepoRead.lean) and the request-flow tests. |

```mermaid
stateDiagram-v2
    [*] --> Endpoint: child spawned
    Endpoint --> Connect: DevTools URL
    Endpoint --> Reap: timeout or stderr failure
    Connect --> Navigate: connected
    Connect --> Reap: connection failure
    Navigate --> Close: result, timeout or cancellation
    Close --> Reap: close succeeds, fails or times out
    Reap --> [*]: return saved result
```

The diagram follows the normally polled future after spawn. Dropping the
future instead runs the process owner's drop handler. The Stateright
`command_reply_event_orderings` test explores the separate command-reply gate
with two interceptions. It includes a reachable counterexample to returning a
stored successful reply immediately. An interception can still fail.

The next reduction constructs Scout directly from the three HTTP clients and
keeps the configurable builder in tests. Both paths use the same client
assembly. CDP process launch compiles only with JS rendering, while default
unit tests still exercise browser discovery and subrequest validation.
After this step the two counts are 7,373 production lines and 32,392 tracked lines.

### Slack mention boundaries

The cursor scanner used two persistent states. Splitting at each closing
delimiter gives the same candidate spans without storing byte offsets in Rust.

| State before token | Opener `<@` | Closer `>` | End of input |
| --- | --- | --- | --- |
| Outside | Remember this opener | Stay outside | Emit nothing |
| Inside | Keep the first opener | Emit candidate, return outside | Preserve unmatched text |

A rejected candidate consumes its closer. For example, `<@bad<@U> <@V>`
leaves the first chunk literal and resolves only V. [Slack.lean](Slack.lean)
proves equal opener/closer offset pairs on arbitrary finite token streams
represented by closed chunks and a tail. The lexer and name validation are
covered by Rust tests. A differential run compared both the collected IDs
and the rendered bytes against fa3e327 on all 597,871 sequences of up to six
fragments from `<`, `@`, `<@`, `>`, `|`, `U`, space, `猫`, and `λ`.
Together with the CLI error formatter change, this leaves 7,359 production Rust lines and 32,462 tracked lines.

### Markdown block depth

Both fence inspection and heading rewriting consume parser events with their
parent depth. A top-level block has parent depth zero on both entry and exit.

| Event | Parent depth reported | Next depth | Consumer action |
| --- | --- | --- | --- |
| Start | Current | Current + 1 | At root, reset the hard-break flag and inspect a fenced block |
| Hard break | Current | Current | Set the flag, including inside nested inline markup |
| End | Current − 1 | Current − 1 | Shift a root heading only when the flag is clear |

[Markdown.lean](Markdown.lean) proves `same_actions` for arbitrary finite
event sequences in the model. The Rust depth subtraction relies on the
parser emitting matched starts and ends. The model takes the event stream
as input. A direct comparison with e3166ec on 14,641 four-fragment documents
checked dangling fences, closing tabs and the exact output at heading shifts
of one and usize::MAX. Fixtures cover a closing frontmatter marker at EOF,
lone CR, and a hard break before the next root heading.
This step leaves 7,353 production Rust lines and 32,529 tracked lines.

### Retry policy shared by the four HTTP API clients

GitHub, Slack, Brave and Parallel carry the same configured retry budget and
clock through client initialization. Relative HTTP dates use that clock. Each
request starts a fresh budget, including requests served by a cached client.

| Budget at start of attempt | Operation outcome | Next action |
| --- | --- | --- |
| Zero | Any result | Return it directly |
| Positive | Success or ineligible error | Return the result |
| Positive | Eligible error, hint above 300 s | Return the error |
| Positive | Other eligible error | Wait, spend one retry and try again |

[Contracts.lean](Contracts.lean) proves the attempt bound and first terminal
outcome for sequences of classified results. [retry_delay.rs](retry_delay.rs)
checks the production delay calculation with Kani. The paused-clock Rust
test in [retry/tests.rs](../src/retry/tests.rs) distinguishes hints of 300 and
301 seconds. An HTTP request or a timer completing on time is an external
assumption. This step leaves 7,320 production Rust lines and 32,533 tracked lines.

### Credential outcomes during client initialization

The production lookup calls the system resolver directly. Scripted and
blocking sources use the same client constructors in tests. The result of
the first lookup has different effects on the per-client cache.

| Lookup observation | GitHub | Slack | Parallel or Brave |
| --- | --- | --- | --- |
| Usable credential | Cache client | Cache client for a user token | Cache client |
| Missing credential | Cache anonymous client | Usage error, leave cache empty | Usage error, automatic selection may try Brave after Parallel |
| Lookup error | Cache anonymous client | Same result as missing | I/O error, stop selection and leave cache empty |

[Search.lean](Search.lean) proves the exact fallback condition over all
modeled key outcomes. [Builder tests](../src/tools/builder_tests.rs) exercise
overlapping first uses, repeated attempts after a rejected token, and the
authorization header seen after GitHub lookup failure. A live credential
store, OS scheduling and Tokio's implementation of OnceCell are outside
these proofs. This step leaves 7,312 production Rust lines and 32,566 tracked lines.

### Resolving the revision for a GitHub tree

Both repo-tree and the optional repo-read spelling lookup use the same
request sequence. The tree's resolved revision also supplies repo-tree's
Markdown heading and JSON ref field.

| Input | Logical request order |
| --- | --- |
| Explicit revision | Tree for that revision |
| No revision, metadata succeeds | Repository metadata, then tree for its default branch |
| No revision, metadata fails | Repository metadata only |

[RepoRead.lean](RepoRead.lean) proves the ordered sequence for arbitrary
revision strings and metadata outcomes. The loopback test checks the exact
paths and query strings for an omitted ref followed by an explicit ref
containing a hash. The model excludes HTTP retries, timeouts and remote
branch changes. Candidate lookup errors still return the primary file 404.
This step leaves 7,303 production Rust lines and 32,618 tracked lines.

### Article extraction

| Input | Article body | Title, author and date | Raw fallback flag |
| --- | --- | --- | --- |
| Raw requested | Original HTML | Renderer reads the document title | Clear |
| Readability succeeds | Extracted HTML | Readability fields, omitting an empty title | Clear |
| Readability fails | Original HTML | Renderer reads the document title | Set |

One entry point now owns this choice. The [extractor tests](../src/fetch/extractor.rs)
check raw requests, constructor failures and parse failures. A differential run
against add39d3 compared all 384 combinations of four heads, eight bodies,
three suffixes, absolute or relative URL, and raw mode on or off. The article
fields, thinness flag and Markdown matched byte for byte. [Render.lean](Render.lean)
covers the downstream dispatch given the extraction result. The dependency's
article-selection algorithm is outside that proof.
This step leaves 7,296 production Rust lines and 32,626 tracked lines.

### Shared page and image download

The two readers consume the same FinalResponse type. Its private fields pair
the successful response with its final validated URL. The request loop owns
the current URL, so the reader cannot accidentally receive the initial URL
after following a redirect.

| Observation | Next action |
| --- | --- |
| Initial URL rejected | Return its error before dispatch |
| Redirect with a missing, malformed or rejected Location | Return the redirect error, including on the last permitted request |
| Valid redirect | Advance to the validated URL if budget remains, otherwise return the cap error |
| Successful status | Transfer the final URL and response to the selected reader |
| Other status or transport error | Return the error before body decoding |

[Download.lean](Download.lean) proves at most one initial GET plus the redirect
allowance for every modeled response sequence. A zero-cap Rust fixture checks
that a missing Location still wins over the cap error. Page decoding and image
signature/body budgets retain their own tests and Kani harnesses. The model
assumes the HTTP client hands redirects back to this loop and takes URL
admission as input. It does not prove DNS, proxy or transport behavior.
This step leaves 7,277 production Rust lines and 32,670 tracked lines.

### HTML element and ancestor selection

Rendering reads local names and namespaces from the parsed DOM. Looking for
a preformatted or table ancestor stops at the first match. Math span
selection inspects at most two children and borrows the attributes.

| Node or parser input | Consequence |
| --- | --- |
| SVG desc, or a raw-text tag in the suppression list | Omit its contents; an HTML desc still renders |
| Math span in pre | Render its children without math delimiters |
| Span with just the recognized class and one safe text child | Preserve the text between math delimiters, including whitespace-only text |
| An extra attribute, sibling comment or element child | Use ordinary span rendering |

[HTML renderer tests](../src/fetch/converter/html/tests.rs) replay the 22
stored compatibility examples and check the singleton and namespace rules
with the pinned DOM parser. The head-noscript fixture exposes a parser
choice: html5ever's default suppresses the nested image, whereas dom_query's
default document constructor moves it into the rendered body. These are
fixture comparisons; the full HTML grammar is outside the verification.
This step leaves 7,261 production Rust lines and 32,696 tracked lines.

### Slack message source and user lookup budget

| Message source | Context after selecting the first matching timestamp |
| --- | --- |
| History | Render the target alone |
| Complete replies | Render the other messages in order |
| Truncated replies | Keep that order and retain the page-cap or missing-cursor diagnostic |

MessageSource encodes those three cases. Message resolution consumes the
rows, moving their timestamps and unresolved author IDs. Across authors
then mentions, the first insertion of each ID determines its rank.
Only the first 50 unique IDs enter the lookup vector. The set still
counts every distinct ID so the diagnostic reports the full count.

[Slack.lean](Slack.lean) proves that collecting below the rank cap equals
taking the prefix of the complete distinct-ID stream for arbitrary lists
and caps. The proof assumes that successful set insertions emit the first
occurrence. Rust tests check duplicates, author priority, 50 versus 51
users, untimed messages, and both truncation reasons.
This step leaves 7,255 production Rust lines and 32,737 tracked lines.

### CDP dispatch during command and navigation waits

Both waits consume one decoded envelope at a time. Event dispatch owns
the message, allowing paused request strings and lifecycle IDs to move
directly into the pending check or observed-load set.

| Envelope | Work before the caller resumes |
| --- | --- |
| Reply | Validate an outstanding interception acknowledgement first; pass the reply to the waiting command if that check succeeded |
| Current page event | Apply its effects, then recheck the caller's condition, even when no command reply arrived |
| Foreign session event | Leave the page state unchanged and recheck the condition |

The [Stateright model](../src/fetch/cdp/connection/command_model.rs) checks
one command and up to two interceptions using the production reply
handlers. The WebSocket fixtures exercise both load/reply orders, including
a load received after the navigation reply. The model assumes delivery of
its input events and does not prove browser or network progress.
The model visited 55 states. This step leaves 7,248 production Rust lines and 32,748 tracked lines.

### Success output selection

| Output requested | Payload handed to the stdout writer |
| --- | --- |
| Markdown | Move the existing Markdown string into the writer path |
| JSON | Release the Markdown buffer, then serialize data, degraded, notes and any reasons in that order |

Both paths consume the same command result. The raw-byte fixtures in
[envelope tests](../src/envelope/tests.rs) include a newline inside the
JSON data and two ordered degradation events. The CLI writer still owns
final-newline and broken-pipe handling. The Lean theorem
`degraded_wire_agrees` covers the flag and omission rule for any event
sequence, under the paired-append contract.
This step leaves 7,241 production Rust lines and 32,751 tracked lines.

### Research page completion

| Event | Result |
| --- | --- |
| Select the first depth sources | Allocate one empty slot per occurrence in source order |
| Admit a request | Borrow its slot exclusively and start the per-page timeout |
| Page, error or timeout arrives | Fill that slot and release a concurrency permit |
| All workers return | Traverse slots in source order, emitting each page or failure exactly once |

[Search.lean](Search.lean) proves that filling slots in any completion
order preserves the outcome at each rank. The complete traversal assumes
every selected worker returned. Cancellation skips the traversal.
The [concurrency tests](../src/tools/concurrency_tests.rs) hold the first
four requests open and release the fifth so the sixth starts. A second
fixture mixes failures and successes and checks both output orders.
Network progress and timer precision remain external.
This step leaves 7,238 production Rust lines and 32,785 tracked lines.

### GitHub tree output

| Point in the command | Data used |
| --- | --- |
| Parse the optional filter path | Borrow the exact validated spelling from the CLI argument |
| Receive the tree | Retain matching blobs in the response vector, preserving duplicates and traversal order |
| Render Markdown and JSON | Read the same retained entries and the original GitHub truncation flag |

`tree_retain_agrees` in [Contracts.lean](Contracts.lean) proves equality
with the former three successive filters for arbitrary lists and predicates.
The [filter fixtures](../src/github/helpers/tests.rs) exercise the actual
path and glob rules. The [command fixture](../src/tools/repo_io_tests.rs)
compares the entire Markdown body and JSON data for a filtered response.
The alternate 404 hint path still applies its entry budget to the full tree.
This step leaves 7,232 production Rust lines and 32,820 tracked lines.

### Rendering HTML tables

The renderer keeps one DOM reference per nonempty row and the largest cell
count. It renders cell text directly into the Markdown table after selecting
the header. A cell with no text still occupies one column.

| Rows in DOM order | Header | Remaining rows |
| --- | --- | --- |
| A nonempty row belongs to a thead | First such row | All others in order |
| No such thead, first nonempty row has only th cells | First nonempty row | Later nonempty rows |
| Other nonempty rows | Empty header padded to the table width | All nonempty rows |
| No row has a cell | Render the table's children as ordinary content | None |

`Table.header_width` in [Markdown.lean](Markdown.lean) proves that computing
the maximum before moving a header gives the former column count for any
row widths and any header position. The [table fixtures](../src/fetch/converter/table_tests.rs)
cover header precedence, captions, row padding, pipes and preformatted text.
A differential run against e4041c5 compared 512 three-part tables including
nested tables and empty sections. These cases use the pinned HTML parser.
This step leaves 7,224 production Rust lines and 32,853 tracked lines.

### Choosing bytes and encoding for text

| Source | First attempt | On a decoding error |
| --- | --- | --- |
| Web response | HTTP charset, default UTF-8, with BOM recognition | Try the detector, then return lossy UTF-8 with the uncertainty flag |
| GitHub file with encoding hint | Explicit encoding and the entire byte string | Return the hint-specific error |
| GitHub file with BOM and no hint | BOM encoding and bytes after the BOM | Return the BOM-specific error |
| Other GitHub file | Reject NUL first, then try the detector | Reject, suggesting a label only for an untrusted guess |

The Web label and the trusted detector guess share the decoder's error
flag. A literal U+FFFD can be valid input. For bytes FE FF 00 41 under a
UTF-8 label, Web fetch yields A and an explicit repo-read hint fails.
[Web fixtures](../src/fetch/download/charset_tests.rs) and
[file fixtures](../src/github/encoding/tests.rs) cover these cases.
File and README inputs discard Unicode whitespace in their owned base64
buffer before decoding. A comparison with the preceding revision matched
both routes on 1,280 byte strings with each of six hint settings per route,
including exact file error messages. `repo_decode_agrees` models how the
selected result becomes output. Detector accuracy is external.
This step leaves 7,218 production Rust lines and 32,890 tracked lines.

### Standard input and positional diagnostics

| Observation | Next step |
| --- | --- |
| Any dash, or an omitted argument on a pipe | Let the detached worker read at most 1 MiB plus one probe byte |
| Worker read fails, exceeds the cap or returns invalid UTF-8 | Report the corresponding read diagnostic before resolving positions |
| First stdin consumer after a successful read | Report a terminal omission or empty input, otherwise take the trimmed text |
| Later consumer | Report the diagnostic for its own spelling, dash or omission |
| Literal argument | Move its original string through unchanged |

[Cli.lean](Cli.lean) proves the read decision for any argument sequence.
At the resolver boundary a terminal omission followed by a dash still
requests a read. The [Rust test](../src/tools/input.rs) gives this same
array invalid UTF-8, oversized invalid UTF-8 and valid bytes, and checks
all three distinct diagnostics. Clap determines which arrays are reachable
through each command. The timeout bounds waiting on the worker, while
completion of a blocked OS read depends on the input producer.
This step leaves 7,211 production Rust lines and 32,947 tracked lines.

### Browser proxy frame boundaries

| Reader state | Bytes needed to advance |
| --- | --- |
| Greeting | Two fixed octets and the declared number of methods, then emit the greeting reply |
| Request header | Four fixed octets before checking the version, command and address type |
| Address and port | Four or sixteen address octets, or a length-prefixed domain, followed by two big-endian port octets |

Each fixed field uses Tokio's exact read. A test cuts three in-memory
frames at every byte boundary and checks the error kind, error text and
reply prefix. Complete frames return the expected address and port and
leave the first following byte unread. The test ends before any DNS lookup
or dial. [Proxy tests](../src/fetch/cdp/proxy/proxy_tests.rs)
This step leaves 7,203 production Rust lines and 33,007 tracked lines.

### Carrying classification hints into CLI errors

| Source | CLI hint | Retry loop |
| --- | --- | --- |
| Bare exit code | Absent | No provider delay |
| Fixed provider advice, including GitHub rate limits without a delay | Borrow the literal | Use classification and any supplied delay |
| GitHub rate limit with seconds | Move the formatted string into the CLI error | Use the numeric delay |

The [classification tests](../src/tools/errors/classification_tests.rs) exercise both
ownership forms, optional JSON fields, display, and exit status across providers.
The CLI uses the code to report retryability. Formatting a hint never overrides
the delay used by the retry policy. These tests start with classified inputs or
constructed provider errors and do not exercise a live rate-limit response.

### Runtime setting admission

| Environment value | Outcome |
| --- | --- |
| Absent / non-Unicode | Use the setting default / report invalid UTF-8 |
| Trimmed value fails typed integer parsing | Quote the original environment string |
| Parsed integer exceeds its setting's bounds | Print the numeric value in the setting-specific range diagnostic |
| All six settings accepted | Log only nondefault overrides in declaration order |

The [config tests](../src/tools/config.rs) exercise the same spelling
` 004294967296 ` as a timeout and as a retry count. The former fits a
64-bit integer and fails its range check. The latter overflows a 32-bit
integer during parsing. Emitting overrides during parsing would also log an
earlier override when a later setting is invalid. The tests supply the
environment reader and capture tracing events.

### Inline code delimiters

| Rendering context | Required backtick width |
| --- | --- |
| Ordinary inline code, neither edge a backtick | Smallest positive width absent from the content |
| Either edge a backtick, or preformatted table content | One more than the longest run, with zero for the empty maximum |

Sorting the run widths permits one forward scan for the first gap. The
longest-run case needs no vector. [Markdown.lean](Markdown.lean) proves
that the scan of any sorted list returns a missing width and that every
width from its starting candidate up to that gap is present. It assumes
sorted input. The [Rust test](../src/fetch/converter/html/tests.rs) compares
1,000 rendered strings against direct membership and maximum rules,
including delimiter padding, duplicate widths, and empty runs.

### Slack reply formatting

| Part | Emitted bytes |
| --- | --- |
| Author | Reply separator, then the escaped label |
| Timestamp | Space and parenthesized escaped label only if nonempty |
| Body | Colon and newline, then the finished body |

The renderer appends each part directly to the report. The
[reply tests](../src/slack/format/format_tests.rs) check exact bytes with
empty bodies, optional timestamps, line breaks and escaped markers. Other
fixtures parse the final Markdown to check where a message's code block
ends and the next reply begins. Slack API availability is outside the test.

Across these four changes, production Rust declined from 7,203 to 7,194
lines. All tracked files increased from 33,007 to 33,177 lines, including
the new proof, regression cases and contract tables.

### HTML block fragments

At 8576690, the largest module trees were fetch (2,511 production lines),
tools (1,326), GitHub (889) and Slack (718). A prototype storing the HTTP
client, endpoint and retry policy in one transport raised the total from
7,194 to 7,205. The extra layer still required separate credential types
and provider status handling. The prototype was discarded.

| Fragment | Bytes appended |
| --- | --- |
| Empty fragment | None |
| First nonempty fragment | Two newlines, then the fragment |
| Each later nonempty fragment | Context separator, then the fragment |
| End of nonempty block | Two newlines |

Block quotes and mixed preformatted content emit fragments as they are
rendered. The [renderer tests](../src/fetch/converter/html/tests.rs) compare
300 sequences and separators with filtering and joining. The compatibility
fixtures exercise the DOM entry point. An empty quote line becomes `> `
and is retained. A whitespace-only non-code sibling in a preformatted block
can render to an empty string and is skipped.

### Page degradation records

| Page flags | Fetch notes and reasons, in order |
| --- | --- |
| Neither | None |
| Readability fallback only | Readability fallback |
| Uncertain decoding only | Uncertain decoding |
| Both | Readability fallback, then uncertain decoding |

One ordered record per reason supplies the page predicate, reason code,
Markdown note, fetch diagnostic and grouped research diagnostic.
[Search.lean](Search.lean) proves the order for all flag pairs and equality
of the old and new URL groups for every list of pages, including duplicate
URLs. [Research tests](../src/search/engine/tests.rs) and
[fetch tests](../src/tools/query_tests.rs) check the emitted wording.
The model starts after extraction and decoding have set the two flags.

### Content-Type at the download boundary

| Header | Page | Image with a PNG body |
| --- | --- | --- |
| Absent | HTML defaults, debug log | Sniff and save |
| Non-ASCII | HTML defaults, warning | Reject before sniffing, suggest text |
| Empty or parameters only | HTML, inspect any charset | Sniff and save |
| Literal `missing` or `not valid ASCII` | Reject with the supplied spelling | Reject, list supported formats |
| ASCII raster type | Reject, suggest image output | Verify the declared signature before saving |

The page classifier returns the original MIME slice on rejection. The download
boundary owns the resulting error. The CLI reuses the classifier for hints.
[Kani](image_signature.rs) compares production image MIME lookup with the
case-folded wire names for every ASCII input from zero through ten bytes
(the longest supported name). Longer inputs are outside the harness.
[Page tests](../src/fetch/download/content_type_tests.rs) check parameters
and spelling. [Image CLI tests](../tests/fetch_image.rs) exercise the distinct
diagnostics for missing, invalid and literal header values. The MIME harness
starts after the HTTP library has exposed a header value.

From 8576690 through these changes, production Rust fell from 7,194 to
7,174 lines. All tracked files grew from 33,177 to 33,322 lines.

### CDP connection and process ownership

The [browser startup diagram](#measured-reductions-from-5c4d8ef) now has
one corresponding reap call for all paths after a successful spawn. The
cancellation receiver and connected socket stay in scope through reap.
The connection constructor owns the announcement deadline. The
[handshake test](../src/fetch/cdp/connection/tests.rs) advances the clock
beyond that deadline while a peer holds the handshake open, then checks
that disconnecting produces a connection error. The real and simulated
[browser fixtures](../src/fetch/cdp/launch/cdp_integration_tests.rs) check cleanup.
An outer command deadline can still drop the whole future.

A compiled alternative combined capped reads and JSON parsing for GitHub,
Slack, Brave and Parallel. It increased production Rust from 7,174 to 7,195
lines. GitHub has a separate cap, Slack first needs a generic JSON value,
and only Brave logs the parse error at this boundary. The prototype was
discarded.

### GitHub file and tree fences

| Input to the renderer | Contribution to delimiter width |
| --- | --- |
| Raw path, including embedded newlines | Longest run of backticks in the path |
| Optional size annotation and row terminator | End the preceding run |
| Empty file list | Opening and closing fences of width three |

Tree output scans path widths before writing rows into the final report.
[Markdown.lean](Markdown.lean) proves that the longest run over any list
of paths with non-backtick padding and a separator equals the maximum
of the individual path widths. The [tree tests](../src/github/format/tree_tests.rs)
compare the resulting bytes with fencing the complete formatted body in
144 combinations. Size formatting itself is covered by Rust fixtures.
For file contents, canonical language names borrow the extension. The
[file tests](../src/github/format/file_content_tests.rs) cover all 23
accepted extensions, aliases and unsupported names.

### Ownership of an admitted fetch URL

| Stage | URL and checks |
| --- | --- |
| Input or redirect | Parse and apply the scheme and host checks. A blocked host logs the redacted input at the rejection site. |
| Direct domain request | Check the DNS answer before constructing the validated value. |
| Direct literal or proxy mode | The static checks suffice for preflight. |
| HTTP request and final output | Give reqwest a clone of the parsed URL. Transfer its original serialization to the page or image result. |

Joining a redirect produces an ordinary URL that undergoes admission on
the next hop. [DNS tests](../src/fetch/ssrf/dns_tests.rs) compare requests
built from string and URL inputs and check reuse of the serialization's
allocation for three canonicalization cases. These checks cover the request
builder and output, without making a claim about DNS or remote servers.

### Slack name lookup outcomes

| Response after one request | Channel result | User result | Mark lookup failed |
| --- | --- | --- | --- |
| Name available | Prefix the name with `#`, including an empty name | Prefer nonempty display name, then real name (which may be empty) | No |
| Successful response without a name | Raw channel ID | Raw user ID | No |
| HTTP, API or decode error | Raw channel ID | Raw user ID | Yes |

Each endpoint decodes its own response type. They share the final name,
fallback and failure decision. The [loopback tests](../src/slack/client/http_tests.rs)
exercise missing and empty names and a 500 response with exactly one request.
Dropping raw-ID entries from the user cache would change the output for
`<@U123|alice>`: an absent entry renders `@alice`, and a cached fallback
renders `@U123`. The [mention tests](../src/slack/mention/mention_tests.rs)
exercise both. The fixtures assume the supplied Slack responses.

Across the four changes since ef2d331, production Rust fell from 7,174 to
7,157 lines. All tracked files grew from 33,322 to 33,541 lines.

### Search and research argument parsing

| Input | Search | Research |
| --- | --- | --- |
| Positional query | Search query help | Research query help |
| Language and provider | Shared value parsers, defaults and flags | Same |
| Depth | Unknown argument | Validated research-only option |
| Examples | Search command examples | Research command examples |

Build the all-feature scout executable at each revision with the same basename,
then run `sh verification/compare_cli.sh OLD/scout NEW/scout`. The script
compares stdout, stderr and exit status for 33 offline help and error cases.
Provider selection and successful execution are covered by the tools tests.

### Bounded ranking for missing file hints

| Event while scanning tree entries | Effect on retained hints |
| --- | --- |
| Distance qualifies | Insert by (distance, input position), then remove the worst if over the requested count. |
| Distance exceeds threshold | Retain earlier matches. |
| Path or work limit exceeded | Discard all hints, including exact matches already found. |
| End of input | Emit the retained paths in rank order. |

The CLI asks for three hints. Ranking now holds at most four candidate
records during insertion and three between iterations. The distance rows,
cell accounting, yield points and tree-entry limit are independent of ranking.
[RepoRead.lean](RepoRead.lean) proves by induction that truncating after each
insertion gives the same prefix as truncating after the last insertion, for
every finite sequence of ranks and every prefix length. The model also proves the retained-count bound and that, within the
4,096-entry tree limit, numeric ranks order distance first and position second. Rust's heap implementation and its ordering
are exercised separately by `cargo test top_n_matches_a_stable_full_sort`,
which compares 960 ordered cases, including ties and duplicate paths.

### JSON diagnostics

| Input state | Serialized fields after code and message |
| --- | --- |
| Hint present | Emit next_step. |
| Nonempty candidates | Emit candidates after any hint, in their supplied order. |
| Any error | Emit retryable last, derived from the exit classification. |

The envelope borrows the error's fields directly. The only computed field
is retryable. `cargo test json_diagnostic` checks exact field order and bytes
across eight combinations of hint, candidate list and retry class. The CLI
comparison above also exercises the actual stderr path for parse failures.

### GitHub contents, blobs and diagnostic messages

| Response shape | Accepted by |
| --- | --- |
| File with sha and absent, null or empty content | Contents or README, followed by one blob lookup |
| File with sha and nonempty content | Contents or README, use the inline content |
| Object containing only string content | Blob endpoint |
| Array of listing objects | Contents endpoint, produces the directory diagnostic |
| Positional array containing sha and string content | Contents and README accept a file |

The blob fallback reads its stricter type at the only request site.
`cargo test blob_and_contents_have_different_required_fields` gives both
counterexamples to using the same response type. Issue filtering retains
the decoded order. The CLI help says five issues, but the first mixed page can yield zero. A string message in a GitHub diagnostic transfers its
allocation to the error. Other shapes use the first 200 characters of the
original body. `cargo test error_message_is_the_json_message_field_or_the_plain_body`
covers multibyte boundaries, duplicate keys and non-object responses.
These are contracts for received bytes; endpoint availability is external.

An array alone does not establish a directory. Serde also accepts positional
struct fields. The untagged contents decoder tries the file first, so
`["sha","aGk="]` is a file. The blob decoder accepts `["aGk="]`. Reproduce
with `cargo test positional_arrays_matching_file_fields`.

### Required search keys at cache initialization

| Credential result | Cache and client state |
| --- | --- |
| Lookup error | Empty cache, propagate the provider's lookup error |
| No key | Empty cache, report that provider's missing-key error |
| Nonempty key | Construct an authenticated client and cache it |

Brave and Parallel constructors now take a validated key. The cache
initializer handles absence. The [selection proof](Search.lean) covers
automatic fallback and explicit selection for all three outcomes. The
builder tests exercise overlapping first uses and recovery after a missing
key, and the provider tests inspect which loopback server receives requests.
Tokio's OnceCell implementation and the OS credential store are external.

### Parallel request replay

| Stage | Serialized query data |
| --- | --- |
| Before first attempt | Encode the query and its optional language objective once. |
| Attempt or retry | Give reqwest a shared handle to the same immutable bytes. |
| Response | Apply the existing status, size and JSON checks to that response. |

The existing bytes crate is a direct dependency so retries can share the
body without copying its contents. Each send still builds its own headers
and applies the same request timeout. The loopback test
`cargo test retry_replays_identical_serialized_query_and_headers` returns
429 then 200 and compares both bodies to the exact expected UTF-8 JSON.
It also checks the credential and content type on both requests. It does
not establish the remote service's behavior after receiving a repeated POST.

Across the changes since 8d83cbf, production Rust fell from 7,157 to
7,144 lines. Tracked files grew from 33,541 to 33,843 lines.

### HTML list numbering and continuation indentation

| Child | Rendering |
| --- | --- |
| Direct list item | Use its zero-based position among items; add the list start with saturation. |
| Other child | Emit nothing and consume no number. |
| Nonempty continuation line | Indent by the byte width of the marker already written. |

The renderer writes the marker and indentation into the output buffer.
`cargo test list_numbers_count_only_items_and_saturate` compares the output
with successive saturated increments across decimal-width changes and at
the platform maximum. Existing converter fixtures cover loose and nested lists.

### XHTML raw-text start tags

| Delimiter in the opening tag | Next scan position |
| --- | --- |
| Unquoted greater-than | End of the tag, measured in UTF-8 bytes |
| Single or double quote | After the next matching quote; other delimiters inside are data |
| Missing matching quote or tag end | No complete opening tag |

The scanner consumes a quoted span as one unit. The differential test
`cargo test tag_end_matches_the_quote_state_scanner` compares offsets with
a bytewise state machine on 3,905 suffixes containing both quote types,
greater-than, slash and multibyte text. The caller starts at a UTF-8
boundary immediately after an ASCII tag name. This covers the raw-text
preprocessor, independent of the downstream DOM parser.

[Render.lean](Render.lean) proves the list ordinal formula for every
start within the limit and every item count, including repeated saturation.
The DOM traversal and marker formatting are covered by the Rust tests.

### Explicit Git refs in repo-read and repo-tree

| Validation | Ownership of the CLI argument |
| --- | --- |
| Accepted | The parsed ref owns the original string. |
| Rejected | The invalid-ref diagnostic owns the original string. |

The helper tests check the text and storage pointer on both paths. They
cover the existing valid and invalid fixtures, independent of whether
the named revision exists on GitHub.

One proposed savings in command output would always use the JSON markdown
field for text output. `cargo test complete_output_serializes_with_empty_notes`
provides a counterexample: one output renders `md` as text and carries
`a\nb` in JSON. Slack can share its text only through a distinct representation.

Since d159b91, production Rust fell from 7,144 to 7,139 lines. Tracked
files grew from 33,843 to 33,955 lines including tests and proofs.

### Selecting a Chromium executable

| Candidate in platform order | Acceptance |
| --- | --- |
| Command name | Successful which exit, with trimmed, lossily decoded stdout as its path |
| Absolute path | The path exists |

The first accepted candidate wins. macOS still tries chromium before its
two application paths. Other supported Unix builds try the four command
names in order. `cargo test browser_binary_tests` covers absence, absolute
paths and both orders of a mixed list on Unix. Executability of an existing
path is checked later when the process is spawned.

`Render.first_browser_in_platform_order` proves that the unified search
selects the same result as trying all command names before all absolute paths,
for lists of any length and any fixed results from the two probes. The
hypotheses about relative names and absolute installation paths correspond to
the platform constants. Changes to the environment during a lookup are
outside the model.

### Extraction state carried into reports

| Body source | Shift headings | Readability warning |
| --- | --- | --- |
| Plain text | No | No |
| Readability or explicitly requested raw HTML | Yes | No |
| Raw HTML after extraction failure | Yes | Yes |

The result carries the HTML extraction mode when one exists. This rules
out plain text carrying a readability-failure flag. Decode uncertainty is
independent in all four cases. The converter tests exercise each source with
both uncertainty values, including the plain text JSON shape and borrowed
heading output. The source classification itself is an input to these checks.

A prototype borrowing the raw HTML throughout extraction compiled in the
all-feature build but cost 11 production lines. Downloaded and rendered
documents have different lifetimes when endpoint discovery retains the
original document. A separate single hint constructor for service error
classifications cost 51 formatted production lines in a source-only trial.
Neither prototype was retained.

### Transferring output strings to JSON

| Output | Owned strings moved after Markdown formatting | Other JSON fields |
| --- | --- | --- |
| Repository file | Numbered content and optional encoding label | Path string and total line count |
| Saved image | Output path and URL | MIME string and byte count |

Both objects previously borrowed the finished strings for serialization into
a new JSON value. The result now owns those strings directly. The repository
test compares Markdown and compact JSON across four encoding cases. The image
CLI test compares the complete stdout envelope and the saved PNG bytes with a
local HTTP fixture. These tests cover the serialized values and field order.
No peak-memory measurement was made.

Since 255ceed, production Rust fell from 7,139 to 7,129 lines. Tracked
files grew from 33,955 to 34,070 lines, including tests and the Lean proof.

### Slack replies at the page limit

| Observation, in priority order | Returned messages and source |
| --- | --- |
| The request fails after its retries | Return the API error and discard all pages |
| The page reports no more replies | Include the page and return complete replies |
| More replies, missing or empty cursor | Include the page and report a missing cursor |
| More replies, valid cursor, budget exhausted | Include the page and report the page cap |
| More replies, valid cursor, budget left | Query with that cursor |

Each accepted page retains the first message with each exact timestamp and
every untimed message in arrival order. The page budget counts logical pages;
the existing retry policy applies within each page. `cargo test
slack::client::http_tests` exercises all three successful stop reasons on page
50, duplicates across pages, untimed rows and an error on page two. The mock
checks the request count. Slack's consistency across requests is outside
these tests.

`Slack.Pagination.budget_and_first_stop` proves that the loop model reads
at most its budget and reports the first terminal observation within it,
including on the last allowed page. If every page requests continuation,
the only remaining outcome is the page cap. The theorem holds for arbitrary
budgets and observations; it assumes the HTTP adapter's page classification.

### Joining rendered HTML children

| Child | Handling at the join |
| --- | --- |
| Preformatted text node | Append its text verbatim |
| Any other node, including an empty comment | Keep up to two line feeds, giving the incoming fragment priority; then trim leading ASCII spaces if the preceding fragment is empty or ends in a space or line feed |

`Render.child_boundary_slices` proves the retained byte length on the left
and the skipped byte count on the right are identical to the previous
implementation for any lengths. Line feeds are single-byte UTF-8 scalars.
The search and trim operate only on these delimiters. The proof assumes the
rendered fragments and excludes DOM parsing. The converter tests cover
Unicode text, spaces following newlines, an empty comment and the existing
HTML compatibility fixtures. The new join cases also passed against the
previous renderer.

### CDP check completion and command scope

| Input during a command | Result |
| --- | --- |
| Request check permits the URL | Carry its request ID to the continue command |
| Request check denies the URL | Carry its ID and URL; log the redacted URL and send the failure |
| Saved reply, with a check or an interception pending | Keep the reply for the next dispatch |
| Saved reply, both sets empty | Transfer the value to its caller |

Only attachment changes the page session. A command holds exclusive access
to the connection and the receive loop keeps that session, so a reply can use
the current session for page commands and no session for browser commands.
The socket tests check the outbound session field, both interception commands
and what happens to malformed text and binary frames. Ordinary commands
reject these frames; close skips both and accepts a dropped connection.
This is a counterexample to using the same receive rules for both waits.
`cargo test --all-features fetch::cdp::connection` runs the socket tests and
the Stateright model. The model explores two requests and does not establish
DNS correctness, eventual frame delivery or browser availability.

Since a60860c, production Rust fell from 7,129 to 7,114 lines. The tracked
files grew from 34,070 to 34,242 lines, including tests and proofs.

### Log directive normalization

| Input | Filter construction |
| --- | --- |
| No whitespace | Pass the original string to the dependency; its lossy parser skips empty comma-separated entries |
| Whitespace present | Trim each directive, preserving internal spaces and the order of invalid-directive diagnostics |
| Valid global level or target prefix matching scout | Honor the supplied level |
| Only unrelated or invalid directives | Add the default scout info directive |

Only a candidate global level or target prefix needs a second directive parse
for the default-level decision. The dependency still produces the diagnostics.
`verification/compare_cli.sh OLD NEW` compares exit status and stdout/stderr
bytes, including thirteen log filters on version output. The CLI log-visibility
test separately checks which directives suppress an actual info event.

### Credential command outcomes

| Observation after the environment lookup | Lookup result |
| --- | --- |
| Search key command succeeds | Require valid UTF-8 and nonempty trimmed text |
| Slack or GitHub command succeeds | Decode lossily and treat empty trimmed text as absent |
| Keychain exits 44 | Absent |
| GitHub CLI exits 44 or another command failure occurs | Preserve the provider's diagnostic and return a lookup error |

The decoder consumes owned stdout and the stored secret holds exactly its
trimmed text. `cargo test secret_source::` covers invalid bytes, exit 44 for
both command types, environment precedence, timeout, spawn failure and log
redaction using injected child results. `cargo test redacted::` checks
trimming and debug output. These tests do not access a credential store.

### Tracking the location of an open fence

| State before a line | Next state |
| --- | --- |
| Outside, opening marker | Store the line's byte offset, marker and width |
| Outside, ordinary line | Stay outside |
| Inside, matching closer | Drop the opener |
| Inside, any other line | Keep the original opener |

The YAML scanner uses one byte-offset source for marker rewriting and
conservative fence detection. `YamlMarkers.opener_location_agrees` proves
that the stored opener agrees with the previous marker and separate start
variable for any sequence of classified lines. The Rust regression covers
LF, CR, CRLF, multibyte text, indentation and a too-short closer. The theorem
assumes the existing opening and closing predicates.

### Address classification in fetch

| Address input | Decision |
| --- | --- |
| Native IPv4 | Apply the IPv4 predicate |
| IPv6 link-local or unique-local | Block |
| Other IPv6 with a recognized IPv4 representation | Apply the same IPv4 predicate to the extracted address |
| Remaining IPv6 | Allow at this decision point |

`kani verification/ip_policy.rs` runs the production classifier against the
previous IPv4 and IPv6 decisions using unconstrained 4-byte and 16-byte
inputs. This verifies the removal of the recursive call and the separate
unspecified/loopback cases covered by IPv4 conversion. The equivalence is
about address values under Kani's Rust standard library. Host parsing, DNS,
proxy behavior and the suitability of the policy itself are outside it.

Since 78b28d2, production Rust fell from 7,114 to 7,100 lines. All tracked
files grew from 34,242 to 34,420 lines, including proofs and tests.

### Success envelope ownership

| Format | Data used at render time |
| --- | --- |
| Text | Move out the Markdown |
| JSON | Drop the Markdown, then serialize data, degraded, notes and optional degraded_reasons in order |

The note and reason arrays now stay in their original Degradation object
through serialization. The flag is computed once as the object is moved
into an immutable CommandOutput. A render-only envelope deriving the flag
later cost five extra production lines and broke direct serialization at
nine test call sites. The retained version saves one production line.
`cargo test envelope::tests` compares complete and partial JSON byte strings.

### GitHub overview list requests

| Decoded row | Request under the repository | Post-decode rule | Failure reason |
| --- | --- | --- | --- |
| IssueInfo | issues, open, updated descending, 5 | Keep rows with absent or null pull_request | ISSUES_FETCH_FAILED |
| PullInfo | pulls, open, updated descending, 5 | Keep all rows | PULLS_FETCH_FAILED |
| ReleaseInfo | releases, 3 | Keep all rows | RELEASES_FETCH_FAILED |

The decoded row type selects the request, filter, warning label and reason.
The three lists and README start together after the repository request
succeeds. List diagnostics are consumed in table order even if requests
finish in another order. README retains its separate 404 and blob handling.
`SCOUT_NETWORK_TESTS=1 cargo test --all-features repo_overview` checks the
exact queries against local HTTP fixtures, the parallel start, filtered
rows, ordered errors and README cases. Live GitHub responses are outside
these tests.

### Slack truncation with an open fence

| Observation at end of retained prefix | Action |
| --- | --- |
| No open fence | Finish with the ordinary truncation note |
| Open fence and prefix fits after reserving width + 2 bytes | Append LF, closing marker and LF before the note |
| Open fence and prefix exceeds that budget | Recut at a line boundary, at or after the opening line's start, and observe again |

`slack_prefix_budget` in Contracts.lean proves the new fit test equivalent
to the previous one for every prefix with start < end ≤ budget. Marker
width is bounded by the source string length, so adding two fits usize.
The adjacent counterexample shows why the opener precondition matters for
saturating subtraction. The existing `slack_cut_decreases` theorem covers
strict progress under its line-cut assumptions. These arithmetic results
do not model the Markdown parser. The Rust test
`every_small_cut_reports_a_valid_source_prefix_and_budgets_the_close`
exercises every byte budget of fixtures including long fences, multibyte
text and mixed CR, LF and CRLF. The explanatory note is outside the cap.

Since 42db8d1, production Rust fell from 7,100 to 7,094 occupied lines.
All tracked files, including tests and evidence, grew from 34,420 to 34,480.

### Character encodings eligible for automatic detection

| Encoding reported by the detector | Decision |
| --- | --- |
| Legacy single-byte encoding, including x-user-defined | Reject |
| UTF-16BE, UTF-16LE or replacement | Reject |
| Remaining multibyte encoding | Decode and check for errors |

The classifier uses encoding_rs's single-byte property. The Rust test
`only_multi_byte_encodings_pass_the_reliability_gate` compares all 40
encodings exported by the locked encoding_rs 0.8.35 against the previous
eight accepted values. Label aliases resolve to the same Encoding.
This check covers acceptance after detection, not the accuracy of guesses.

### GitHub issue label suffix

| Label input | Markdown suffix |
| --- | --- |
| Empty list | Empty |
| One empty name | Space and two escaped parentheses |
| One or more names | Escaped names in order, separated by comma-space, inside escaped parentheses |

The comma and closing parenthesis cannot continue a character reference
started inside a label. Escaping each name therefore keeps the join
boundary intact. The writer drops the intermediate vector of borrowed
names and the full unescaped suffix. The test
`issue_labels_match_escaping_the_joined_suffix` compares bytes with the
old join for empty labels, entities, punctuation, Unicode and newlines.
Issue and pull rows retain the same shared writer. The wire types stay
distinct because their fourth positional fields decode differently.

### DOM replacements investigated with dom_query 0.30

| Candidate | Result |
| --- | --- |
| Replace endpoint metadata collection with two CSS first-match queries | Seven fewer production lines and six endpoint tests passed. Two metadata tags after N ordinary elements require two traversals of those N elements, versus one traversal and two short searches through the collected tags. |
| Collect only the first method and endpoint during one traversal | Two saved node handles suffice, but tracking the two slots added six production lines. |
| Replace the recursive preformatted text rule with DOM text extraction | The DOM text accessor drops the break and includes script text. The formatted accessor changes whitespace. |

The original metadata and raw-text implementations remain in use.
`endpoint_uses_the_first_element_even_when_content_is_missing` exercises
a missing first attribute in HTML, SVG and template contents, including a
numeric reference and mixed case. `raw_preformatted_text_has_distinct_dom_text_rules`
reproduces both accessor differences on the same parsed subtree. The
traversal comparison counts nodes visited, not elapsed wall time.

Since a4197ff, production Rust fell from 7,094 to 7,088 lines. Tracked
files grew from 34,480 to 34,579 lines including tests and evidence.

### Slack resolution in message order

| Input row | Resolution after user lookups |
| --- | --- |
| Author present | Use the cached nonempty name or retain the original ID |
| Author missing | Log debug and use the no-author placeholder |
| Text and timestamp | Substitute mentions, then warn on a missing timestamp and use an empty string |

Each message consumes its own fields. The thread collects the mapped
messages in input order before removing the target. History rows discarded
at that point still pass through resolution and its diagnostics. The
channel lookup still overlaps the thread future. The former explicit
second buffer is gone from the resolver. Reuse of the original allocation
by Vec collection is an implementation detail. The Slack test group covers
missing-field logs, lookup limits, a target on a later page and row order.

### CDP envelope decoding

| Input at the untagged envelope boundary | Outcome |
| --- | --- |
| Valid reply, including an object with a method as well | Reply wins |
| Paused or lifecycle method | Decode params before checking the session |
| Detached or crashed method | Detached, regardless of params |
| Other method | Other, regardless of params |
| Neither a valid reply nor a valid event | Return the untagged envelope error |

The retained decoder places the session and typed event directly in the
envelope. WireEvent still reads positional fields and materializes params
as a JSON value. Duplicate params object keys follow Value's last-value
rule, whereas duplicate method fields fail event decoding. The change
keeps both decoding steps and their order. A flattened, adjacently tagged
derive saved 16 production lines but rejected an unknown method with an
object payload in the existing known-events test.

`envelope_selection_preserves_wire_shapes_and_error_text` checks nine
inputs against outcomes also run on the 334eccf decoder. The Stateright
test `command_reply_event_orderings` checks reply release after decoding
with two intercepted requests. Neither test quantifies over all JSON
inputs or establishes progress of the browser or network.

Since 334eccf, production Rust fell from 7,088 to 7,072 lines. Tracked
files grew from 34,579 to 34,645 lines, including tests and evidence.

### Connect-time DNS result ownership

| Answer | Result exposed to the HTTP client |
| --- | --- |
| Any blocked IP | Error before any address iterator is returned |
| Empty or all public | Iterator over every IP in order, with port zero for reqwest to replace |

The adapter now owns the validated IP vector and constructs socket
addresses as consumed. It no longer materializes a second vector. The
Rust resolver tests exercise empty, single, duplicate and mixed-family
answers, plus rejection of a public/private mixture. Inputs are injected
answers. DNS freshness and the HTTP client's address selection are external.

After this change the counts are 7,069 production Rust lines and 34,659
tracked lines.

### Slack fetch failure diagnostics

| Failure point under the command deadline | Warnings from the fetch command |
| --- | --- |
| Client initialization | None |
| Slack API call | Fetch failed |
| Deadline, including time spent initializing | Timed out, then fetch failed |

Initialization and the API call now produce one Result inside the timeout.
The shared failure reporter logs the service error before converting it to
a CLI error. The local tests `slack_fetch_failure_warning_starts_after_client_initialization`
and `fetch_slack_timeout_message_states_the_timeout_once` check warning
presence, order and CLI classification with injected credentials and HTTP
fixtures. The tests do not constrain the operating system's scheduling.

### Signal names, exit codes and listener fallback

| Listener outcome | Signal reported | CLI exit |
| --- | --- | --- |
| Ctrl-C future completes | SIGINT | 130 |
| Unix termination receiver completes | SIGTERM | 143 |
| Unix SIGTERM listener installation fails | Warn once, then await Ctrl-C | 130 after completion |

One exhaustive signal match supplies the trace name and the CLI error
code. The Ctrl-C-only path is shared with non-Unix builds. The existing
`interruption_output_reports_the_signal_and_exit_status` test covers the
JSON and plain diagnostic. With js-rendering, the Unix integration test
`signal_drain_cutoff_reaps_browser_descendant_and_profile` delivers both
signals to the running CLI. It does not force OS listener registration
to fail or exercise a non-Unix kernel.

### Shared Slack output and distinct proxy addresses

| Prototype | Observed contract and cost | Decision |
| --- | --- | --- |
| Retrieve Slack Markdown from the JSON object's field when writing plain output | Twelve Slack mock tests and four envelope tests passed. Making the plain buffer optional added 16 production lines and a runtime assumption about the JSON field's type. | Keep the typed plain buffer. |
| Compact validated IPs in place and map them to sockets while dialing | Twenty proxy tests passed. Tracking the write position and the iterator's remaining count added nine production lines. | Keep stable first-occurrence filtering before allocating dial time. |

The paused-clock test `dial_time_is_shared_between_distinct_addresses_in_first_seen_order`
supplies two distinct candidates in descending address order and repeats the first.
The first stalls and the second succeeds at five seconds of a ten-second budget.
This ties duplicate removal to the actual dial loop for this input.
The `dial_budget.rs` Kani harness checks the integer budget calculation independently
of DNS order, Tokio scheduling and real network latency.

At this point the counter reports 7,061 production Rust lines and the tracked files contain 34,761 lines.

### Slack permalink spelling

| Consumer | URL representation |
| --- | --- |
| Routing and API arguments | Parsed workspace, encoded channel path and decoded thread query parameter |
| Front matter and JSON | The original input slice, including original case, escapes and explicit port |

The fetch future keeps the input alive through formatting. The parser no longer
copies the entire permalink. `permalink_keeps_the_original_spelling_for_output`
checks bytes and allocation identity alongside the parsed fields. The Slack
format and mock-client tests cover both output paths. DNS and HTTP admission
for ordinary URLs are outside this change.

### File handle access at image creation

| Step | Observable outcome |
| --- | --- |
| Preflight finds an existing file or dangling symlink | Reject before downloading |
| Another file exists at exclusive open | Report the existing path and preserve its bytes |
| Write or sync fails after exclusive creation | Close the handle and attempt to unlink the partial output |

`cargo test --lib tools::save` exercises these paths. The access-mode test
also shows why substituting `File::create_new` changes the contract: a
read on the empty file then returns EOF, while a read on the production
write-only handle fails. Cleanup after process death or a failed unlink
is outside the tested guarantee.

### Provider-specific search diagnostics

| Typed search error | Shared decision | Service-specific detail |
| --- | --- | --- |
| Missing or rejected key | Usage error | Display and recovery hint |
| Rate limit | Temporary failure with optional retry delay | Display and Brave warning |
| HTTP or transport failure | Status or reqwest classification | Brave error-body snippet, URL-free transport display |

A prototype mapped the two services' enums to a six-variant borrowed
classification input. It passed the 24 Brave and five Parallel tests,
including status and URL redaction cases, but increased production Rust
from 7,058 to 7,078 lines. The provider-to-variant matches were still
necessary. The existing code calls the shared classification functions
directly. These tests cover fixture responses and local connection errors.

The resulting counts are 7,058 production Rust lines and 34,829 tracked lines.

### Chromium startup announcement and last-chance group cleanup

| Observation | Result |
| --- | --- |
| A stderr line has multiple announcement markers | Only the suffix following the rightmost marker is eligible |
| The suffix starts with ws and contains devtools/browser | Return its trimmed text immediately, including on a final unterminated line |
| The process group accepted SIGKILL or no longer exists | Reaping disarms the fallback |
| A different SIGKILL error occurred | Log the error and keep the group armed for Drop |

The kill operation now returns the retry decision directly. During Drop there is
no later retry state to update. The launch tests exercise signal errors, a
cancelled grace period, and the relative order of valid, invalid, and unterminated
stderr lines. They do not verify whether Chromium's announcement is truthful.

### Parser input byte offsets

| Byte in the original input | Normalized parser byte |
| --- | --- |
| CR immediately before LF | CR |
| Other CR | LF |
| Tab followed only by spaces and tabs up to a line ending or EOF | Space |
| Other byte | Original byte |

The reverse scan now handles both transformations in one buffer. The
line-oriented differential test checks all 19,531 inputs of up to six
characters over CR, LF, tab, space and 猫, including unchanged byte length.
A local optimized comparison over twelve passes of approximately one MB of
mixed lone CR and tabs took 11.6 ms versus 43.6 ms with the previous scanner.
A separate trial sharing this scan with Slack's CR-only normalizer regressed
on tab-heavy input and was discarded. These timings describe local fixtures.

### Independent source and escaped YAML field limits

| Input at the 450/900-byte production caps | Binding limit and effect |
| --- | --- |
| 451 NULs | Input cap drops the final scalar; output is only the ellipsis |
| 226 copies of U+0001 | Encoded cap admits 225 complete four-byte escapes before the ellipsis |

The concrete Lean theorems `discarded_nuls_still_use_source_budget` and
`controls_can_exceed_encoded_budget` show that removing either check
changes the result. The Rust NUL and complete-escape tests exercise the
production writer. The general Lean bound models token costs, without
executing Rust's formatter or an external YAML reader.

README and repo-read already share blob retrieval and base64 decoding.
A prototype using three error observers in the optional README path passed
six overview tests but added two production lines. Routing the warnings
through one observer instead added ten. The original stage-specific
branches preserve the distinction between a missing README, blob retrieval
failure and base64/charset failure.

An additional trial normalized fetched line endings while emitting YAML
markers. Carrying that choice through the other marker writers added six
production lines. The original boundary remains. At the end of this pass
the counts are 7,057 production Rust lines and 34,961 tracked lines.

### Raw text accumulation in preformatted HTML

| Node | Contribution to the output buffer |
| --- | --- |
| Text | Append its stored text |
| Suppressed element | Skip its entire subtree |
| br | Append LF |
| Other node | Visit children in document order |

One buffer now owns the returned raw text. The old visitor returned a String
from every subtree. The differential test checks depths 0, 1, 32 and 128 with
a 6,145-byte visible body. At depth 128 the old visitor returned 798,850
aggregate bytes across the recursive calls. This counts bytes in returned
strings, not allocator traffic. The compatibility corpus and converter tests
cover the surrounding preformatted rendering. The writer costs one production
line and retains recursive DOM traversal. The Lean theorem
`Scout.RawPreformatted.write_agrees` in `Render.lean` proves byte equality
for any finite classified forest and initial output. The Rust fixture tests
the node classification; the theorem assumes that classification as input.

### URL lists in research diagnostics

| Matching pages in rank order | Note |
| --- | --- |
| None | Omit |
| First | Start the reason-specific text with the first URL |
| Further matches | Append comma-space and the URL, preserving repeats |
| End of list | Append the reason-specific suffix and the selected provider |

The report now writes each URL into its final note. It no longer collects a
vector of URL references or allocates a joined URL string. The existing
`page_notes_group_by_reason_and_preserve_repeated_urls_in_rank_order` and
`page_degradations_keep_each_note_paired_with_its_reason` tests check complete
note text, order and reason codes for supplied page outcomes.

### GitHub command arguments and search preparation trials

| Trial | Comparison with its starting point |
| --- | --- |
| Flatten a common repository and revision argument struct into repo-tree and repo-read | Four extra production lines including the consumers. Twenty-four offline argument cases across all three repo commands matched exit status and stdout/stderr bytes. repo-overview has no revision argument. |
| Return the selected provider and a prepared request future instead of the two-client dispatch enum | Eight extra production lines. Seven provider tests passed. Initialization still had to finish before marking the provider, and the lookup still had to run after that mark. |

Both trials were removed. The argument comparison covers help, invalid options,
missing values and excess positional input. The provider tests exercise
credential failures, requests and timeouts using injected sources.

The production count is 7,056 lines. All tracked files contain 35,075 lines.

### Selecting repo-tree output before building either representation

| Selection in the trial | Markdown buffer | JSON data |
| --- | --- | --- |
| CLI plain | Format filtered tree | Skip |
| CLI JSON | Skip | Serialize filtered tree |
| Both from one fetched tree | Format filtered tree | Serialize filtered tree |

A compiled trial carried the CLI's JSON flag through Scout construction to
repo-tree. It added ten production lines (7,056 to 7,066). The loopback
comparison used the same filtered tree in three modes. The selected bytes
matched the two-format result, and each invocation made one metadata request
and one tree request. The existing write-error test passed for both modes.
The retained loopback test pins the exact JSON envelope alongside the Markdown.

The tree's wire fields are strings, integers and booleans with derived
serialization. The outer JSON encoding and stdout writes stayed at the output
boundary. The trial saved the unused allocation but left the command result
able to render the wrong selection as empty Markdown or null data. Extending
it requires selection branches at each independent formatter or changing the
result type. We kept the existing result and early Markdown release. This
experiment did not measure allocator failures or peak process memory.

### Article extraction after a page download

The download returns the validated final URL, the media classification and
the decoder's body directly. This removes a second struct that repackaged
the text and its uncertainty flag. The selection keeps the article's decode
status separate from the document used for endpoint discovery.

| HTML path | Documents passed to article extraction in order |
| --- | --- |
| Early render succeeds | Rendered |
| Forced render fails or feature is unavailable | None |
| Automatic early render fails or is unavailable | Downloaded |
| Successful retry after a thin extraction | Downloaded, rendered |
| Other HTML, including an unsuccessful late retry | Downloaded |

Literal source text in automatic mode has no article extraction. In
[Render.lean](Render.lean), `never_extract_same_source_twice` bounds calls to
two and excludes duplicate sources. `last_extraction_supplies_html` connects
the final call to the article source in the dispatch model for every flag
and browser outcome. The model takes heuristic results as inputs. It counts
article extraction calls, excluding DOM work inside Readability, endpoint
discovery and Markdown conversion. The existing download and JS fallback
tests exercise the Rust paths, including late success retaining the original
document's advertised endpoint.

### Escaping visible HTML text without a normalized copy

| Raw text | Markdown treatment |
| --- | --- |
| Run of Rust ASCII whitespace | Emit one ordinary space |
| List or heading marker followed by such a run | Apply the marker escape using the raw byte offset |
| Vertical tab, nonbreaking or ideographic space | Preserve the character, including after a marker |
| Text-only sibling of code in a preformatted block | Trim ASCII whitespace at the edges before escaping |

Normal DOM text, image alt text and non-code siblings in a preformatted
block now normalize whitespace while writing the escaped output. This
removes the intermediate normalized string on all three paths. The test
`markdown_escapes_use_collapsed_ascii_whitespace` checks concrete output
bytes. A differential run against 2e37412 checked all 3,368,421 strings
of length zero through five over a 20-scalar alphabet, with and without
the trimming policy. The corpus included ASCII whitespace, a vertical tab,
nonbreaking space, a multibyte letter, and Markdown punctuation. The corpus
does not exhaust Unicode or longer strings. The HTML compatibility fixtures
exercise the full converter.

### GitHub file line ranges

| Accepted input | Inclusive line numbers |
| --- | --- |
| Single count N | 1 through N |
| A-B | A through B |
| A- | A through the largest representable index |
| Option omitted | 1 through the largest representable index |

The parser hands the formatter a single inclusive range. It rejects zero
and descending ranges before fetching, and invalid input reports the
trimmed original argument. The formatter uses the same total, padding and
out-of-range diagnostic for both open and explicit ends.
`open_range_takes_the_same_rows` in [RepoRead.lean](RepoRead.lean) proves
the row selection for all finite lists whose lengths fit the index type.
The Rust tests cover the parser, overflow, multibyte text, CRLF, empty
lines, numbering width and byte output. The theorem starts after line
splitting and does not model integer parsing or text formatting.

A differential run against dad82a1 checked all 111,111 strings of at most
five scalars from digits, signs, separators, whitespace and a non-ASCII
letter. Accepted inputs selected identical numbered rows on five sample
files. Rejected inputs produced the same diagnostic value.

At this checkpoint the production count is 7,038 and all tracked files contain 35,256 lines.

### Working storage for path-edit distance

| Stage | Distance state |
| --- | --- |
| Before row 1 | Column j starts with the previous distance j |
| Computing a row | Each column holds three slots. The recurrence uses the previous row for ordinary edits and the older row for adjacent transposition |
| After a row | Rotate the three slot indices. The previous slot now contains the completed row |

One vector now owns the three slots for every column, replacing three
allocations with one of the same total element count. Empty inputs still
allocate no cells. The change costs one production line. Optimized isolated
runs over roughly four million cells per case gave 7.8 ms versus 11–12 ms
at width 8 and overlapping 11–12 ms times at width 512. These observations
exclude scheduler time and do not bound elapsed time.
`same_rows_after_any_rotation` in RepoRead.lean proves the logical row pair
is preserved after any finite sequence of row computations. It assumes each
row computes the same recurrence from its two inputs.
The edit-script comparison checks short Unicode inputs. The poll test checks
the suspension count at the row boundaries, alongside the existing timeout
and candidate-budget tests. The synchronous strsim 0.11 implementation has
no suspension point within a comparison and cannot preserve that contract.

A source trial retaining both candidate and column buffers across paths added
four production lines. For successive path lengths 255, 256, 512 and 1,
clearing and extending the column vector on this toolchain yielded capacities
256, 512, 1024 and 1024. The chosen per-comparison allocation needs at most
513 columns and releases them before the next candidate.

### Search result admission before reporting

| Wire input | Required outcome |
| --- | --- |
| Brave has no web object | Log the count of zero and warn about the missing object |
| Brave has an empty results list | Log zero and return the empty list |
| Parallel has a valid row followed by a malformed row whose URL is empty | Return a parse error even though that URL could never enter the report |
| Parallel response omits results | Return a parse error |

Brave filters the existing vector in place. Parallel first decodes all typed
rows, releases the HTTP body, filters URLs and only then joins excerpts.
A compiled streaming Serde visitor removed the wire vector but added 18
production lines and joined earlier excerpts while the HTTP body was still
live, including on a later parse failure. We retained the two-stage
conversion. The loopback test for invalid success bodies checks the failure
and a single request. These checks do not establish upstream API behavior.

### Ownership through fetch output truncation

| Input to truncation | Within the byte budget | Over budget |
| --- | --- | --- |
| Borrowed plain-text body without notes | Borrow until the caller needs its output String | Build only the truncated result |
| Owned heading-shifted or prefixed body | Return the same allocation | Build the truncated result |

The CLI used to copy the entire plain-text body before checking its output
budget. It now passes the existing owned or borrowed representation into
truncation. The YAML tests compare the returned bytes at every byte budget
of four fixtures and check that an uncut owned string keeps its allocation.
The existing fetch tests cover prefix ordering and marker repair when a cut
removes the closing fence. These checks cover output construction after
decoding, without measuring total process memory.

This checkpoint has 7,031 production Rust lines and 35,393 tracked lines.

### DOM sharing for raw articles

| Head content before the advertised method and endpoint | Discovery tree | Markdown tree |
| --- | --- | --- |
| Both meta elements inside noscript | Sees both | Sees neither |
| Self-closing script immediately before the meta elements | Sees neither | Sees both |

The Rust test `endpoint_discovery_and_markdown_require_distinct_trees_for_some_raw_articles`
uses the production endpoint reader and converter parser. Discovery uses
dom_query with scripting disabled. The converter enables scripting and
repairs self-closing raw-text tags before parsing. A compiled trial shared
one DOM for explicitly raw articles after the meta prefilter, excluding
possible noscript and self-closing markup. Production grew by 16 lines,
with extra source scans and a second prefilter on some fallback paths.
Automatic late rendering can also select a different article and endpoint
document. The original sequential parsers release the discovery tree before
building the article tree. We retained those lifetimes. The two examples
disprove unconditional sharing; they do not characterize every parser difference.

### Heading shifts without a second report body

| Parser outcome | Returned content |
| --- | --- |
| Zero offset or no eligible heading | Borrow original source bytes |
| First eligible heading | Allocate the edited body and copy the preceding source |
| Further eligible headings | Append edits and the intervening original bytes |

The heading editor now delays allocating its output until its first edit.
The README writer takes ownership if it needs to append a truncation note.
The heading fixtures check bytes, with borrowed output also checked for
zero offset, fences, tables, nested headings and explicit hard breaks.
A heading shift can change later fence byte offsets; cutting the document
can remove its closing fence. The downstream fence scan therefore runs on
the selected report text. Parser normalization may still allocate a scratch
buffer. This change concerns the separate output body.

### CDP page setup acknowledgements

| Matching setup reply | Outcome |
| --- | --- |
| Contains an error | Report that error even when a result is present |
| Missing or null result | Report the method-specific missing-result diagnostic |
| Any other result shape | Finish the acknowledgement after pending interception work |

Page, lifecycle and request-interception setup use the same page-session
acknowledgement. Decoding with Serde's IgnoredAny avoids constructing a
second JSON value just to discard it. The envelope decoder still reads the
incoming JSON once. Each setup request is constructed after its predecessor
completes. Target, session, navigation and DOM replies keep their typed
decoders. Loopback tests exercise nested and scalar acknowledgements, exact
error messages, command order and navigation load order. The Stateright
command-wait model checks the ordering independently of the payload grammar.

A separate report-writer trial appended Markdown and neutralized YAML
directly into caller buffers. It increased production by five more lines
on top of the heading change, spreading prefix and rollback management
across the converter, YAML writer and two report consumers. We kept the
existing report writer.

Two regression tests pin additional boundaries. For a heading shifted by two
levels, the following fence moves by two bytes; cutting away its closer
changes the parser's dangling state. CDP target and DOM replies accept
positional JSON arrays, whereas looking up a named JSON key alone would
miss them. A session ID cannot satisfy a missing target ID. The setup
acknowledgement optimization applies only to payloads that are discarded.

At this checkpoint production Rust is 7,028 lines and the tracked total is 35,545 lines.

### HTML link scheme recognition before allocating a cleaned destination

| Scheme after deleting ASCII controls and space | Cleaned destination needed |
| --- | --- |
| Absent, invalid, HTTP or HTTPS | No |
| Other ASCII scheme starting with a letter | Yes, for inert text |

The classifier isolates the prefix at the first colon, which survives
cleaning. It compares the significant prefix characters and only builds a
cleaned string when the caller needs the inert destination. Ordinary links
still use their original attribute value for Markdown escaping. The Rust
test inserts each byte 0–32 and 127 at every scalar boundary of 13
representative destinations. It includes Unicode, relative references,
mixed-case HTTP(S) and valid punctuation. The converter fixtures also cover
entity decoding, inert rendering and title placement. The Lean theorem
`LinkScheme.filter_scheme_prefix` proves for arbitrary character lists and
any filter retaining the colon that prefix selection commutes with filtering.

### Slack message ownership during mention substitution

| First literal `<@` | Part copied for substitution |
| --- | --- |
| Absent | Empty suffix; the original string is returned |
| Present | Split at that byte offset and append the rendered suffix to the original prefix |

A prefix without an opener cannot produce a mention even when it contains
closing delimiters. The existing parser still decides which remaining chunks
to replace and whether to use the cached name, label or ID. The pointer and
byte regression covers a long plain message. A differential run against
`0e95cee` agreed on 177,156 strings of up to five fragments drawn from
delimiters, two IDs, text and whitespace. This measures local substitution;
Slack transport, allocator behavior on growth and timing are outside it.

### Earliest changed marker on a dangling fence

| Final conservative fence state | Markers requiring the unconditional policy |
| --- | --- |
| Closed | None |
| Open | All protected markers, including ones in previously closed blocks |

The regression exercises LF, CRLF and lone CR. Blank marker suffixes
before the first protected marker shorten the output, so input and output
byte offsets can differ. A trial searched the first-pass output for the
first remaining marker and rebuilt its suffix. All 18 existing YAML tests
passed, but this cost five production lines. With a protected marker near
the start it copied nearly the entire rebuilt suffix back into the first
buffer, an extra copy over the existing fallback. We discarded the trial.

### HTML image and link targets

| Source | Emit attribute title |
| --- | --- |
| Image with src; ordinary link with empty label | When the title attribute exists, including an explicitly empty title |
| Ordinary link with a visible label; inert link | Never |

Image and link destinations use one target buffer. A scalar pass escapes
the original destination; inserted backslashes and percent sequences are
literal output. Only ASCII space calls for angle brackets. The regression
compares both title states on every pair of 13 fragments. Parser-based
tests cover the HTML attribute and Markdown consumer boundaries separately.

### Tag boundaries shared by the two rendering heuristics

| Input | Scanner action |
| --- | --- |
| Less-than sign | Remember the byte after the most recent opener |
| Greater-than sign with a saved opener | Consume the tag; optionally update script/style suppression |
| Greater-than sign with no opener | Emit it if text is visible |
| Other scalar | Emit only outside tags and suppressed text |

The extraction heuristic counts non-whitespace emitted scalars. The body
heuristic also suppresses script/style and counts a whitespace run between
visible scalars once. Both consumers can stop at their thresholds without
building an intermediate string. The Lean theorem
`ExtractText.shared_visible_extract` proves that the shared scanner with
suppression disabled, followed by the whitespace filter, emits the old
stream for every classified input and every initial opener. It abstracts
Unicode classification and UTF-8 byte offsets. Rust regressions cover
malformed tags, mixed case and the two suppression modes. An additional
comparison against `5be19ec` agreed for both decisions on 128,840 inputs
near the two thresholds. Neither heuristic models HTML parsing by a browser.

At this checkpoint production Rust is 7,025 lines and the tracked total is 35768 lines.

### Final HTTP chunk ownership

| Consumer at its threshold | Action on the chunk crossing it | Poll again |
| --- | --- | --- |
| Diagnostic | Keep just the requested prefix | No |
| Image signature | Retain the whole chunk for the subsequent image body | No, until image validation requests the rest |
| Capped success | Reject overflow; accept equality provisionally | At equality, yes, to distinguish EOF, overflow and network failure |

The loopback test sends exactly five chunk data bytes and omits the terminal
chunk. Diagnosis returns the prefix; success at the same limit reports the
network error. An Exact/WholeChunks prefix reader passed the six existing
body-limit tests but added five production lines and still required a separate
EOF-checking success loop. The separate readers preserve these poll boundaries.

### GitHub path and ref encoding

| Input | Wire form |
| --- | --- |
| Literal slash in a path or ref | Slash |
| Literal percent in an already percent-looking input | %25 |
| Space | %20 |
| Existing base query / fragment | Replace the query; preserve the fragment |

The percent encoder now formats directly into the destination. A contents
request appends its optional ref to the same endpoint string. The URL tests
compare the serialized outputs, including Unicode and an enterprise-style
base path. Using URL join on the absolute request path drops that prefix.
The tests check request construction; they do not model GitHub routing.

Brave, GitHub and Slack now initialize their production URLs directly.
Constructor tests read the actual clients' base URLs. A shared
path-appending helper across Slack and GitHub gave no net reduction and
needed an extra slash convention. Slack retains its base query and
appends ordered form pairs; GitHub replaces it with the endpoint query.

### Credential removal from log URLs

| Input | Diagnostic representation |
| --- | --- |
| No at sign, or parsed URL without credentials | Original spelling |
| Failed parse with an at sign, or userinfo setters would reject the host/scheme | Fixed redaction placeholder |
| Valid nonempty userinfo | Canonical serialization minus the username-to-host interval |

The admitted branch takes the parser's owned serialization and removes
one range. It avoids separate username and password mutations and another
serialization copy. The guard matches url 2.5.9's credential setters.
`Download.omit_userinfo` proves removal preserves both flanking byte
sequences for arbitrary component lengths. The parser supplies the ranges.
The Rust differential test compares the actual setters and output for
360 combinations of scheme, userinfo, host and suffix.

Slack now appends each method's ordered parameters with one URL query
serializer. Opening it for zero pairs would introduce a bare question mark
on a base with no query. The comparison with per-pair appends exercises all
prefixes of three pairs, including duplicate keys, on absent, empty and
populated base queries and checks the complete serialized URL.

At this checkpoint production Rust is 7,021 lines and the tracked total is 35,950 lines.

### Ownership after selecting a character encoding

| Selected input | Result |
| --- | --- |
| UTF-8, no BOM skipped, exact-size buffer, valid bytes | Transfer the buffer to the output string |
| Same case with malformed bytes | Restore the original bytes for detection, diagnostics or lossy fallback |
| A BOM must be skipped, spare capacity exists, or another encoding was selected | Decode the selected slice with encoding_rs; reject malformed input |

The Web path still sniffs the BOM before applying its label. A GitHub
explicit label takes precedence and keeps an initial UTF-8 BOM when UTF-8
is requested. Automatic detection still runs before choosing its encoding.
The success fast path saves a 1,050,000-byte copy at both entries in pointer
tests. Excess reserved input capacity is never transferred to an otherwise
small output. The comparison with encoding_rs checks 1,797 byte strings
under six encodings and two capacities, including ISO-2022-JP escape
sequences, legitimate U+FFFD and conflicting BOMs. These tests concern
equivalence to the selected decoder; they cannot identify an author's
intended encoding. After deriving the Web uncertainty flag from the absence
of a lossless decode, the ownership change costs 15 production lines.

### Deciding the research report prefix before writing the body

| Condition, in order | First line |
| --- | --- |
| Search failed | Provider-specific search failure warning |
| Any failed URL or any nonempty page-reason group | Search provider note |
| Otherwise | Research heading |

Each page-reason filter yields its first matching page and retains its
iterator for the remaining URLs. This determines the prefix without moving
the rendered body or evaluating a group's predicate twice on the same page.
The array has one entry per reason; the number of pages does not affect
its size. Reason notes remain ordered by search failure, failed URL and
then the rule table. The Lean theorem `PageNotes.provider_prefix` covers
arbitrary finite groups. Rust tests cover every combination of four causes
for both providers and the actual emitted prefix and reason order.

At this checkpoint production Rust is 7,037 lines and the tracked total is 36139 lines.

### Browser errors at the fetch boundary

| Browser outcome | Automatic fallback warning | Forced rendering error | Exit code |
| --- | --- | --- | --- |
| No browser binary | Installation guidance | Browser unavailable, followed by the same guidance | 64 |
| Process or protocol failure | `browser failed: …` | `browser rendering failed: …` | 74 |
| Timed out or cancelled | Distinct timeout or signal detail | `fetch timed out: …`, with the original detail | 124 |

A prototype carried the original enum through a single browser variant of
`FetchError`. Preserving the caller-specific display and exit classification
required another formatter and match. Both feature configurations compiled,
but production grew from 7,037 to 7,043 lines. The existing conversion moves
the process message into the fetch error. `cargo test diagnostic_tests`
covers both display paths, debug formatting and the retry hint for all four
variants. The feature-disabled CLI has a separate build-feature diagnostic.
The tests do not model browser availability or delivery of an OS signal.

The launch module now owns browser discovery through process reaping. Its
feature gate replaces thirteen separate gates on imports and entry points.
The render entry point, announcement reader and CDP timeout are shared
across that boundary. Creation and reaping of the process owner are
private. Close warnings retain the original tracing target. The state
diagram above still applies. Both feature builds exercise the diagnostic
test, and the JS-enabled fixtures exercise startup, cancellation and reap.
This consolidation reduces production Rust by 15 lines.

### Fetch notes at the command byte limit

| Budget ends in the first body line, after one or both fetch notes | Last retained byte |
| --- | --- |
| No complete body line, including a split multibyte scalar or split CRLF | Final LF of the notes |
| Lone CR exactly at the cap, followed by ordinary text | That CR |
| Earlier complete body line before the partial line | End of the earlier line |

`Markdown.note_precedes_partial_line` proves the first-line selection for
any delimiter-free byte fragment after an LF at the UTF-8 floor. The
existing split-CRLF theorem covers the one-byte lookahead. The new Rust
test runs 18 exact-output cases against the 100,000-byte command cap.
The experiment appended only through the scalar containing the lookahead
and passed the original byte count separately for the truncation note.
The new cases and existing truncation tests passed. Keeping the uncut
ownership contract and accounting for the omitted bytes added seven
production lines, so the full concatenation on annotated pages remains.
The proof concerns byte selection. Heap usage and the Markdown parser
are outside its scope.

At this checkpoint production Rust is 7,022 lines and the tracked files contain 36,267 lines.

### Required-key search client ownership

| Shared state in the trial | Behavior kept by each outer type |
| --- | --- |
| HTTP handle, validated key, endpoint URL, retry policy | Brave GET and its redacted Debug representation; Parallel POST and its own errors |

The trial retained distinct client types and independent OnceCells. It passed
6 constructor, 7 provider and 13 builder tests. The common fields and
initializer required 7,025 production lines versus 7,022 before the trial.
The existing separate constructors remain. The Brave constructor test also
checks the exact Debug representation with a fixture key. These tests cover
local initialization and request routing, not external credential stores.

### Edits to a report fence closing line

| Observation | Work on final output |
| --- | --- |
| No accepted closer contains a tab | Return the existing borrowed or owned string |
| Accepted closer has a tab | Fill from its first tab to the end of its padding with ASCII spaces |
| Slack tries a smaller truncation budget | Discard the recorded ranges; apply edits only to the chosen prefix |

The parser input preserves byte offsets. A recognized closer has spaces
before the markers and only horizontal padding after them. Line endings
are outside the recorded span. The range now describes the exact suffix
to fill, eliminating the second per-byte tab check. The Lean theorem
`fill_closing_padding` covers any suffix of spaces and tabs. The Rust
test `closing_fence_padding_is_the_only_range_filled` exercises 576
combinations of padding, indentation, delimiters and newlines, with tabs
in surrounding Unicode text. The proof assumes the recognizer found the
suffix; the fixtures exercise the pinned parser.

### File sizes in repository tree rows

| Decoded size | Row suffix |
| --- | --- |
| Absent | Empty |
| Below 1,024 bytes | Exact integer bytes |
| Below 1,048,576 bytes | Binary kilobytes rounded to one decimal |
| Otherwise | Binary megabytes rounded to one decimal |

The row writer appends the size directly to the output buffer. The wire
type accepts any u64; the previous comment's small-size assumption is
unnecessary. The two largest integers both render as 17592186044416.0 MB.
The size fixtures decode these values through the wire type and compare
whole rows. The fence comparison uses independent literal size suffixes.
The JSON representation still carries the original integer.

### Row discovery in nested HTML tables

| Row owner | Included by descendant lookup | Included in outer row list |
| --- | --- | --- |
| Outer table or one of its direct row groups | Yes | Yes |
| Table nested inside a cell | Yes | No |

Replacing the manual traversal with dom_query's `find(&["tr"])` reduced
production from 7,013 to 6,999 lines. It also rendered the inner header
twice, once inside the outer cell and once as a separate outer row.
`nested_table_rows_are_rendered_only_inside_their_own_cell` reproduces the
counterexample. Filtering after the lookup still materializes all nested
row references. The direct traversal remains.

At this checkpoint production Rust is 7,013 lines and tracked files contain 36386 lines.

### Deadline diagnostics and a confirmed missing file

| State at expiry | Diagnostic returned |
| --- | --- |
| Search or research before provider selection | Command label and budget in whole seconds |
| Search or research after provider selection | Provider, command label and budget |
| GitHub before a confirmed 404 | Command timeout (exit 124) |
| Repo-read collecting hints after a 404 | GitHub timeout warning, then the original missing path (exit 66) |

A compiled prototype used one timeout around a second match on the command.
It saved five production lines but repeated command classification, introduced
unreachable fetch arms, and selected diagnostics by string comparison.
Sharing just the diagnostic constructor saves seven lines and removes the
temporary provider-label string. The timers still surround the original
operations. The provider and budget tests exercise the selection boundary.
The repo-read mock waits on hint collection and checks both the warning and
the returned 404. These tests do not bound scheduler or network latency.

### Slack name lookup schemas after a successful envelope

| Value under the endpoint's key | Channel lookup | User lookup |
| --- | --- | --- |
| Null or absent | Raw ID, no failure | Raw ID, no failure |
| Wrong scalar type | Raw ID, failed | Raw ID, failed |
| One positional string | Channel name with leading hash | Raw ID, failed |
| Real name followed by null profile in an array | Invalid array length | Real name |

An invalid sibling under the other endpoint's key is ignored. A prototype
projected the selected field from the validated envelope and deserialized
the rest as an optional typed value. After formatting it cost five more
production lines than the two typed envelopes. The endpoint mock test
`only_the_requested_name_object_is_type_checked` checks both success and
the failure flag; retry and logging policy are exercised separately.

### GitHub overview headings and row writers

| List | Diagnostic label | Markdown heading |
| --- | --- | --- |
| Issues | issues | Recent Issues |
| Pulls | pull requests | Recent Pull Requests |
| Releases | releases | Recent Releases |

Associating the heading and writer function with each OverviewItem
compiled and passed all 14 overview formatting tests. It added eight
production lines and required exposing three row writers to the parent
module. The headings and writers stay together in the renderer.

### Resolver ownership across direct HTTP lookups

| Phase for a DNS host | Resolver input and output |
| --- | --- |
| Direct preflight | Look up the actual URL port and validate the returned IPs |
| Create a reqwest connect lookup | Retain the resolver until the future runs or is dropped |
| Poll that lookup | Resolve again with port zero, check the fresh IPs, return them in order |
| Configured proxy | Do not install the direct connect resolver |

The production builder shares one stateless Tokio resolver between preflight
and direct HTTP connection setup. It previously allocated an independent
resolver for each. The reqwest adapter owns the shared handle and caches
no answers. The test `sharing_the_resolver_still_obtains_a_fresh_answer_at_connect`
returns two different public addresses, checking the ports, call count
before polling and the address actually delivered. Existing resolver tests
cover empty and mixed answers. This covers the adapter when reqwest asks
for a lookup. Connection pooling, the OS resolver and DNS cache lifetimes
are outside this model.

At this checkpoint production Rust is 6,992 lines and tracked files contain 36,520 lines.

### Owned text at the stdin and credential boundaries

| Consumed input | Owned result |
| --- | --- |
| Exact allocation, no surrounding Unicode whitespace | Transfer the allocation |
| Leading or trailing whitespace | Copy just the trimmed slice |
| Untrimmed input with spare capacity | Box the string, releasing spare capacity |

Both boundaries now consume an owned string and produce tightly sized text.
Literal positional arguments bypass this operation. Stdin reads, byte-limit
checks and UTF-8 validation still precede positional errors. Only a successful
stdin consumer takes ownership. The worker and its timeout are unchanged.
The pointer test covers an exact 1 MiB allocation and a three-byte result from
a 1 MiB reservation. Allocator behavior when shrinking spare capacity is
unspecified. Unicode endpoint cases exercise the CLI argument resolver.

### DOM ancestry and whitespace mode in HTML spans

| Ancestors of the math span | Whitespace mode | Math delimiters |
| --- | --- | --- |
| Inline code outside pre | Preserve | Present |
| Code inside pre | Preserve | Absent |
| List item inside pre | Normal | Absent |
| Table cell inside pre | Normal | Absent |

A prototype propagated three flags (whitespace, pre ancestry and cell
ancestry) through children, lists, tables and code. It eliminated the span
and pre ancestor walks and passed all 58 converter tests, but increased
production by 35 lines. The two ancestor checks remain local. The four
exact outputs in `math_span_uses_dom_ancestry_independently_of_whitespace_mode`
exercise the pinned HTML parser; they do not model every repaired DOM.

The retained change checks the exact class before fetching the child's
text. A non-math class therefore skips the raw-math text read entirely.
For a recognized class, the first child must be text with no next sibling.
The existing whitespace-only and comment-split fixtures exercise the
distinction from dom_query's nonblank-only text predicate.

At this checkpoint production Rust is 6,988 lines and tracked files contain 36,600 lines.

### Copying gaps between YAML marker edits

| Selected line | Source bytes replaced by three asterisks |
| --- | --- |
| Three marker bytes followed only by spaces or tabs | Entire line, excluding its terminator |
| Marker followed by horizontal whitespace and content | First three bytes only |
| Unselected line or any other prefix | None |

The fence callback still observes every chunk at its original byte offset.
Only a selected marker flushes the preceding source slice. The final copy
preserves the remaining bytes, including CR, LF and CRLF. The writer reserves
the source length once. With no matches it now appends one slice for the body.
`marker_edits_copy_original_gaps_and_visit_every_chunk` compares the output
and callback sequence on 192 pairs and endings. It covers UTF-8, horizontal
padding, retained content and a protected second line. The existing
`dangling_fence_changes_a_marker_in_an_earlier_closed_block` covers the
second pass triggered by a late opener. In Lean, `flush_gaps_agrees` proves
identical bytes for any sequence of classified verbatim runs and selected
markers. The Rust cases check the byte ranges and classification feeding the
model. The theorem assumes they are correct.

A prototype also returned borrowed bodies to report and Slack callers on
no change. It passed the 24 existing YAML-related tests but added ten
production lines across the ownership boundaries. The retained gap writer
uses the existing owned return and reduces production by two lines.

### Last redirect and the response status

| Response or target on the final allowed request | Outcome |
| --- | --- |
| Success | Return the response and current validated URL |
| Neither success nor redirection | Return the status error |
| Redirect without a usable Location | Return the Location error |
| Location resolves to a hostname with an empty direct DNS answer | Return the DNS error |
| Valid target | Log the normalized destination, then report the hop limit |

The success and status-error exits now precede the redirect path. The loop
advances only after validating its target, including on the final request.
The zero-hop test checks a mixed-case URL with a default port, dot segment,
query and fragment. Its static resolver verifies error precedence independently
of external DNS. The mock cases exercise HTTP responses, not network timing.

A prototype parsed Location relative to the previous validated URL inside
the shared validation entry point. It passed nine redirect tests, but the
base argument and choice of raw versus normalized diagnostic text added
eight production lines. The existing join followed by validation remains.

### A shared range writer for three output formats

A separate source-tree prototype routed YAML marker replacement, Markdown
heading shifts and XHTML raw-text tag expansion through one ordered range
writer. Heading edits and YAML reserve the source byte length. XHTML grows
the buffer on demand. Keeping both policies and the borrowed no-edit result
brought the formatted prototype to 7,003 production lines, 18 above the
three local implementations. It was rejected on size before compilation.
The Lean gap theorem covers the classified YAML fragments only.

This checkpoint has 6,985 production Rust lines and 36,728 tracked lines.

### Relative delays and absolute reset times

| Header | Delay at the retry boundary |
| --- | --- |
| Retry-After containing an unsigned integer | The integer, independent of the clock |
| Retry-After containing an HTTP date | Epoch seconds minus the current seconds, floored at zero |
| GitHub reset timestamp on a rate-limited response | The same subtraction, only when Retry-After supplied no delay |

The clock owns the saturating subtraction and both system-time conversions use
the same pre-epoch floor. The retry-header and loopback GitHub rate-limit tests
cover equal, expired and future timestamps, malformed values and header
precedence. The same decimal spelling of the largest u64 gives the largest
relative delay but zero remaining seconds at that absolute timestamp.
Clock adjustments during a real request remain outside the fixed-clock cases.

### Filtering the GitHub tree at the retrieval boundary

| Wire tree | Candidate lookup |
| --- | --- |
| 4,096 entries, including one nearby file | The file can be suggested |
| Same tree plus one directory, or truncated flag set | No suggestions |
| Malformed path or size on a non-file | Tree decode fails before selection |

A prototype retained blobs in get_tree and returned the original count.
The candidate integration test passed; production remained at 6,976 lines.
The prototype scanned an oversized or truncated tree to compact it before
the caller could reject it. It also made repo-tree path filtering a separate
pass. The existing single-pass selection and early candidate exit remain.
The wire test includes an unknown kind with a valid path and malformed
non-files on a truncated response. These cases use local JSON and mock HTTP.

### Framing a successful CLI rendering

| Selected rendering | Writes in order |
| --- | --- |
| Empty | None |
| Ends in LF | Body |
| Nonempty without final LF | Body, then one LF if the body write succeeded |

The success path now frames the selected bytes directly. A failing writer
test injects broken pipe and storage errors before the first byte, inside
the body and at the added newline, for Markdown and JSON. Broken pipe exits
successfully; a storage error exits 74. The regular byte-output tests use
the same rendering entry point. Clap still writes its own help/version, and
shares the exit conversion. Its version hint depends on that exit result.
The boundary tests use Rust writers and the existing executable fixtures.

The Lean theorem `stdout_framing_idempotent` covers every byte list after
all writes succeed. Applying the framing again yields the same bytes.
Partial writes and OS errors are exercised by the Rust tests above.

This checkpoint has 6,973 production Rust lines and 36,823 tracked lines.

### Construction of the three HTTP clients

| Build order | Policy and final owner |
| --- | --- |
| API | Bounded redirects; Scout holds the handle |
| Search | Same-origin bounded redirects; Scout holds the handle |
| Fetch | Manual redirects; Fetcher owns the handle and egress setting |

Each build can return its existing initialization error before the next
starts. Configuration is read first. Direct fetch disables inherited
proxies and uses the supplied connect-time resolver. Production uses
the same resolver for preflight. All four service caches start empty.
The intermediate transport bundle and its conversion into Scout are gone.
The test builder configures the same constructed Scout, with independent
preflight DNS and an optional fetch transport applied last.

The two direct-client tests verify redirects and proxy handling against
loopback. The override-order test exercises both setter orders. The builder
tests cover authentication on first use, concurrent initialization, and
DNS failures. These fixtures do not prove OS proxy discovery or TLS behavior.

### Rendering an HTML table cell into the row

| Input scalar after trimming | Output inside the cell |
| --- | --- |
| CR / LF | Nothing / one space |
| Pipe | Backslash followed by pipe |
| Any other scalar | Original scalar |

The row writer consumes the child rendering directly, removing the three
successive replacement strings at the same production line count. Header
separators and missing cells still use the same row framing. The Lean
theorem `trim_commutes` proves that trimming either side of this mapping
gives the same result for any list of classified scalars. Rust compares
512 three-scalar inputs with the previous replacement order, including
literal backslash, nonbreaking space and multibyte text. The HTML fixtures
cover DOM classification and the complete table rendering on examples.

A trial also streamed link titles and shared backslash escaping with table
cells. It passed 58 converter tests but added eight production lines. Title
line joining and cell newline replacement have distinct whitespace rules.

### Cancellation sender ownership

| Moment | Channel observation |
| --- | --- |
| Fetcher construction | A fresh sender initialized to false |
| CLI receives a signal | The borrowed sender publishes true, even with no receiver |
| Image save check or a later browser subscriber | Observes the same current value |

Every former constructor call supplied a fresh false channel. The Fetcher now
creates it once and lends its sender to the command driver and save check.
The owner outlives both borrows. The existing late-subscriber and interrupted
image-save tests exercise the transition. The Lean `sticky_interrupt` theorem
models the stored value for any receiver count; Tokio scheduling is external.

This checkpoint has 6,949 production Rust lines and 36,920 tracked lines.

### One fenced block rendering for file contents and HTML pre

| Caller | Body passed to the formatter |
| --- | --- |
| GitHub file | Complete numbered text, including a trailing LF if supplied |
| HTML pre with no direct code child | Strip leading and trailing LF |
| Direct code child in pre | Strip at most one final LF |

The formatter owns the delimiter and borrows the language and body. It
writes into the caller's destination, so the no-code pre path can frame the
block without allocating an intermediate fenced body. The file test compares
empty text, UTF-8 and embedded delimiters with and without an encoding label.
The converter fixtures cover HTML normalization and the distinct table-cell
path. Delimiter selection continues to use the existing backtick-run rule.

A fence wider than every backtick run in the body is sufficient to avoid
matching a body run. It does not guarantee that an HTML language class
produces a valid Markdown opener. The converter preserves a backtick in
the class suffix; pulldown-cmark treats the first line as a paragraph.
`cargo test fence_width_alone_does_not_validate_an_html_language_class`
compares this case with a plain language suffix through both parsers.
The file formatter gets its suffix from a fixed extension mapping.

### Slack response envelope precedence

| Last value at the key | Result |
| --- | --- |
| `ok` is true | Deserialize the payload. Ignore the shape of `error`. |
| Other `ok`, string `error` | Move the reason into the API error, or classify `ratelimited`. |
| Other `ok`, missing or non-string `error` | Return the envelope diagnostic before checking the payload. |

A derived envelope with a flattened typed payload added five production lines
and rejected two `ok` keys before reading the last one. The HTTP fixture
`envelope_precedes_payload_validation_and_uses_the_last_key` checks this
counterexample, duplicate payload and error keys, and a top-level array.
The retained implementation transfers the owned error string out of the
existing JSON tree. Syntax diagnostics still come from the first parser and
the capped body read and retry decisions are unchanged. The fixtures exercise
local HTTP responses. The Lean theorem `Envelope.last_key_wins` proves that
folding arbitrary field sequences with replacement picks the last occurrence
of the selected key, including null. It assumes the parser has delivered
those fields and makes no claim about network responses or JSON syntax.

### Parallel search request bytes

| Language | Keys in wire order |
| --- | --- |
| Automatic | mode, search_queries |
| English or Japanese | mode, objective, search_queries |

A borrowed serializable request removed the dynamic JSON tree, but the typed
fields and optional-field rule added nine production lines. Both versions
passed the three-language loopback comparison with a quote, backslash, tab
and multibyte characters in the query. We kept the existing request builder.
The retry test independently observes identical bytes on consecutive sends.
These checks cover the generated body, not the service's interpretation.

This checkpoint has 6,944 production Rust lines and 37,085 tracked lines.

### GitHub metadata validation before tree lookup

| Ref input | First successful response needed for the tree |
| --- | --- |
| Explicit | Tree response for the supplied ref |
| Omitted | Full repository metadata, including the default branch |

A default-branch-only Serde projection took seven more production lines.
The loopback test `tree_without_ref_validates_metadata_before_requesting_the_tree`
also caught a behavioral difference: the prototype sent a tree request for
a branch-only object, moving the failure from get_repo to get_tree. The test
covers missing metadata, an invalid topic and a positional array. All stop
after the metadata request in the retained implementation. A complete
positional metadata array succeeds and requests the tree second. With an
explicit ref the tree is the only request. Live service availability and
schema changes are outside the test.

### Markdown inline and link output ownership

| Destination | Formatting prototype |
| --- | --- |
| GitHub issue labels and overview rows | Append escaped scalars directly to the output |
| Research headings, URLs and sources | Borrow label and destination through final formatting |

The prototype returned borrowing formatters for inline text, destinations
and complete links. The five md_link tests passed, including Unicode,
entity references and inactive URLs. The complete implementation grew from
6,944 to 6,948 production lines and replaced direct String appends with
formatter calls for every scalar. We kept the existing code. No runtime
speedup was measured.

### GitHub row formatting at its output boundary

| Row | Fragments after numbered title, before author |
| --- | --- |
| Issue without labels or ordinary pull | None |
| Issue with labels, including empty names | Opening parenthesis, escaped names separated by comma and space, closing parenthesis |
| Draft pull | Literal draft marker |

Writing these fragments directly removes the assembled suffix String and
the need to pass it through a common row formatter. Both paths still share
the numbered title and optional author writers. The file-content header
also borrows its display arguments until the final output is built.
`IssueLabels.direct_labels` in Markdown.lean proves the same fragment
sequence for any list of escaped labels. Rust compares actual escaped
bytes, including empty names, entities, newlines and Unicode, in
`issue_labels_match_escaping_the_joined_suffix`. The overview and file
fixtures exercise author placement, the draft flag and encoding labels.
The theorem assumes the existing escaping function and makes no allocator
or runtime performance claim.

### HTML list framing trial

| List | Empty output before parent normalization | Nonempty outer padding |
| --- | --- | --- |
| Direct child of li | Two line feeds | One line feed at either end |
| Other | Empty | Two line feeds at either end |

A single-buffer prototype delayed each item's trailing separator until
the next item. The 26 HTML renderer tests passed, including loose and nested
lists. This saved a final list copy but kept the same 6,923 production lines
and required separate initial buffer, separator and padding states. Expressing
the empty-list rule as an explicit pair of output strings added one line.
The existing formatter was retained.

### Overnight reduction checkpoint

Production Rust totals 6,923 lines against the 7,543-line baseline at
`5c4d8ef`. The target of 3,771 requires another 3,152 lines of reduction.
The tracked tree totals 37,232 lines, including the verification sources
and this record, against 32,365 at baseline.
