# Observable CLI contracts

The scope is the six variants in `src/tools/params.rs`, from argument resolution through stdout, stderr, exit status, and file creation. The table names the implementation and the strongest evidence available for each route. The theorems in [Contracts.lean](Contracts.lean) and the adjacent Lean files describe local decisions with supplied inputs. Rust tests run the implementation. Neither establishes that an upstream service returns truthful or complete data.

| Route and modules | Observable contract | Evidence and boundary |
| --- | --- | --- |
| search · brave, parallel, tools/query | Keep HTTP(S) candidates, upgrade HTTP to HTTPS, and group sources by URL after ignoring tracking parameters. For matching Google Cloud URLs, keep the English result (default language or `hl=en`) in the first slot when a Japanese variant also appears. Remove Anthropic’s `spm` parameter and compare same-origin results sharing a nonempty title or a path with a query variant. Also compare same-origin URLs sharing a nonempty slug. Slug-only matches require a shared same-origin canonical retaining the slug or one result resolving to the other result at its original URL. Keep the first confirmed rank. Preserve rank in both output formats. | `shared_destination` proves that the stored direct-hit bit gives the same decision as checking every retained row at that destination. `retained_destination_keeps_first` proves the first retained value suffices for later rows. `slug_match_nontransitive` gives a counterexample to merging slug-only matches transitively. `locale_key_tag` shows that the host and remaining decoded `hl` values determine locale eligibility. For an already grouped locale key, `first_english_at_original_rank` proves which payload survives. The Lean model checks the provider filter for empty URLs and CR/LF, its ordering, and line framing (`search_retains_in_order`, `search_stdout_roundtrip`). URL parsing, HTTPS conversion, and deduplication are exercised by `auto_search_keeps_distinct_query_values_without_a_language_filter`, `search_prefers_english_cloud_docs_and_removes_anthropic_spm`, and `confirmed_aliases_preserve_rank_and_refill_research_depth` in the [Rust query tests](../src/tools/query_tests.rs). |
| research · search/engine, tools/query | Select up to `depth` unique sources. Fetch over HTTPS. List successes and failures in rank order within each group. | Given the selected input list, `research_selection` and `research_accounts_for_each` cover prefix selection and accounting, and `all_slots_ready` covers completion order. The [TLS fixture test](../src/tools/concurrency_tests.rs) exercises deduplication before selection, out-of-order completion and rejection of redirects to HTTP. The [browser request tests](../src/fetch/cdp/connection/tests.rs) exercise the HTTPS rule for intercepted requests. |
| fetch · fetch/download, extractor, converter, charset, body_limit | The capped body reader checks each chunk before appending it. Image signature detection can buffer a whole chunk before this check. Render at most once and report fallback or uncertain decoding. Plain text keeps literal heading syntax. | [Kani chunk-size check](body_chunk.rs), `complete_body_or_reject`, `at_most_one_render`, the fetch media-type integration tests and query tests. Readability, decoding quality and HTML-to-Markdown equivalence are outside these proofs. |
| fetch --output · tools/save | A successful save creates a new file with the received image bytes. An existing file survives. Cancellation observed before the save prevents creation. | `saved_verbatim_iff`, `existing_file_preserved`, `interrupted_image_fetch_writes_no_file`. The file model assumes a single writer. A failed cleanup can leave a partial file. |
| fetch (Slack) · slack/url, client, mention, format | Duplicate envelope keys take their last value. Check the final `ok` before decoding the payload. `exact_page_count` counts every continuing reply page plus the first terminal page within the budget. On the last permitted reply page, completion, a missing cursor and an API error each take precedence over the page cap. [Pagination proof](Slack.lean) On a capped thread, the command tests check the omission notes and their order for every combination of capped users, failed channel lookup and truncated output. [Envelope and paging tests](../src/slack/client/http_tests.rs) Cap the rendered thread, flag omissions, and resolve names when available. | `page_continues_iff`, `slack_closed_body_fits`, Slack HTTP and format tests. No proof of API pagination completeness or name resolution. |
| repo-tree · github/helpers, format, tools/repo | Compile the path glob before contacting GitHub. Without an explicit ref, validate the full metadata response before requesting the default branch tree. With a ref, request the tree directly. [Request sequence tests](../src/github/http_tests.rs) Emit matching blobs in input order and report GitHub's truncation flag. | `tree_selection`, `tree_filters` and tree formatting tests. `invalid_repo_options_fail_before_any_request` checks that a bad pattern, range or encoding returns 65 with zero requests to a server configured to return 404. Predicate truth, tree completeness and glob library semantics are inputs. |
| repo-read · github/encoding, helpers, tools/repo, typo | Validate the encoding hint before contacting GitHub. Return the selected inclusive line interval, with its encoding label. A failed optional spelling lookup leaves the primary not-found error intact. | `repo_line_at`, `repo_window_count`, `repo_decode_agrees`, `dp_budget`. [RepoRead.lean](RepoRead.lean) proves `known_missing_survives` for every modeled event sequence and `deadline_at_each_stage` for the two active phases. The request-flow tests exercise a deadline before the file response (124) and after an observed 404 during optional tree lookup (66 with no candidates). `suggested_path_readable` proves that every hint passes the path parser, including after ranking and truncation. The 4,096-entry cap applies to the whole tree. `candidate_tree_bound` proves that selecting readable blobs leaves the matcher within the same bound. The handler tests both 4,096 and 4,097 entries containing directories. Decoding a source to its author's intended text is outside the model. |
| repo-overview · github/format, tools/repo | Required metadata failure stops the command. After metadata succeeds, the README request can overlap all three list requests. A follow-up README blob request can also overlap those lists. Issue labels retain their order, including empty names, before the optional author. [Label proof](Markdown.lean) Optional failures produce paired notes and reasons in README, issues, pulls, releases order regardless of completion order. Nest README headings and preserve code during the heading edit. Emit the README last. | `failed_sections`, [`overview_failure_order`](Contracts.lean), `notes_and_reasons`, `heading_gap_preserved`. [`repo_readme_decode_agrees`](Contracts.lean) proves that discarding the encoding label preserves the selected decoder’s text or error. The [request-flow test](../src/tools/repo_request_flow_tests.rs) gates replies on the arrival of sibling requests. Awaiting README before starting the lists fails its deadline. A truncated README uses its final LF, if present, as the first newline before the byte count. The [separator proof](Markdown.lean) and [overview formatting tests](../src/github/format/overview_tests.rs) cover this rule. The heading proof assumes parser-supplied disjoint edit ranges. Markdown parser tests check that the three list headings survive a truncated README comment, CR-only fence lines, and a tab after a closing fence ([#641](https://github.com/thkt/scout/issues/641)). |

A Parallel search with fewer than ten distinct results and time remaining makes one optional refill. Research uses the first batch. The refill objective includes earlier URLs that fit within 5,000 UTF-8 bytes. [Search.lean](Search.lean) proves this bound for any sequence of URL lengths starting from a prefix within budget. Its retry model shows that a zero retry budget returns the first response and that mapping a successful Brave response inside the loop preserves the last request index and the mapped result for every response stream. The [Parallel wire tests](../src/parallel/tests.rs) check that an oversized URL leaves room for a later exact fit and that even an immediate retry hint receives only one refill request.

For a validated initial URL, the redirect budget counts hops. An initial HTTP 500 can add one HTTPS GET before consuming a redirect. [Download.lean](Download.lean) proves that the download loop can issue at most `cap + 2` GETs and gives a chain attaining the bound. The [Rust download test](../src/fetch/download/download_tests.rs) observes one HTTP GET and one HTTPS GET at cap zero.

## Slack reply pagination

```mermaid
stateDiagram-v2
    [*] --> ReadPage: thread_ts present
    [*] --> ReadHistory: thread_ts absent
    ReadHistory --> Error: API request fails
    ReadHistory --> ReadPage: first row matches target and has replies
    ReadHistory --> History: any other successful history response
    ReadPage --> Error: API request fails
    ReadPage --> Complete: has_more is false
    ReadPage --> MissingCursor: more replies but no usable cursor
    ReadPage --> ReadPage: usable cursor and fewer than 50 pages read
    ReadPage --> PageCap: usable cursor on page 50
```

History renders only the target. Each successful replies page contributes its messages before the stop decision. If the target is missing, PageCap and MissingCursor explain where paging stopped, even for an empty result.
[Slack.lean](Slack.lean) proves that the model returns the page-cap outcome
exactly when every permitted page asks to continue. Two traces both read
50 pages but return different reasons when only the last cursor differs.
The [HTTP tests](../src/slack/client/http_tests.rs) exercise the boundary in Rust.
An API observation in the model includes the outcome of any internal retries.

## Fetch rendering decisions

The first matching row determines whether the browser runs. Endpoint lookup
applies only to HTML when requested. Returning downloaded content preserves its
decode uncertainty. A successful render clears that flag.

| Condition | Browser action | On success | On failure |
| --- | --- | --- | --- |
| Explicit JS, feature disabled | No call | — | Return the feature error before downloading. |
| PDF | No call | Return the text extracted by Poppler. The [CLI media-type test](../tests/fetch_media_type.rs) extracts Latin and Japanese text from one bilingual PDF fixture. | If pdftotext is missing, direct fetch exits 74. Research records a failed URL. |
| Source text, automatic mode | No call | Keep the literal body. Skip endpoint lookup. | — |
| X page with a login prompt | Check the downloaded or rendered HTML. | Extract the article linked to the requested post when it accompanies the sign-up heading. | Report that login is required when only the login screen is available. |
| Explicit JS, or an HTML page detected as JS-dependent | Render before extraction. | Extract content and look up the endpoint in the rendered document. | Explicit mode returns the error. Automatic mode uses the downloaded document for both. |
| Automatic mode with a thin extraction, raw mode off | Render after extraction. | Extract content from the rendered document. Look up the endpoint in the downloaded document. | Keep the original extraction and downloaded document. |
| Other HTML | No call | Use the downloaded document for both. | — |

With the feature disabled, an automatic render takes its fallback without
calling the browser. `Scout.Render.same_dispatch` proves that the Lean models of the old and new
dispatch logic produce the same call count, page or error, source documents,
and decode uncertainty for each combination of inputs. The model takes media
classification, the two heuristics and the browser outcome as inputs.
For executable discovery, `lightpanda_override` and `lightpanda_first_executable`
prove which path receives the canonicalization attempt, including when that
attempt fails. The filesystem supplies executability and canonicalization results.
[Render.lean](Render.lean)

## Browser process lifetime

```mermaid
stateDiagram-v2
    [*] --> Endpoint: child spawned
    Endpoint --> Connect: DevTools URL
    Endpoint --> Reap: timeout or stderr failure
    Connect --> Navigate: connected
    Connect --> Reap: connection failure
    Navigate --> Reap: result, timeout or cancellation
    Reap --> [*]: return saved result
```

The diagram follows the normally polled future after spawn. Dropping the future instead runs the process owner's drop handler. The [browser fixtures](../src/fetch/cdp/launch/cdp_integration_tests.rs) exercise process cleanup. During navigation, each CDP command waits for its own reply and for outstanding interception work.

```mermaid
stateDiagram-v2
    [*] --> AwaitReply
    AwaitReply --> Ready: matching success and no pending work
    AwaitReply --> Held: matching success with pending work
    Held --> Held: DNS checks or interception acknowledgments remain
    Held --> Ready: both pending collections empty
    AwaitReply --> Failed: command or dispatch fails
    Held --> Failed: dispatch fails after saved success
    Ready --> [*]: decode saved reply
```

Pending work can arrive before or after the matching reply. For example, if an interception acknowledgment reports an error after a successful command reply was saved, the command fails. The [Stateright model](../src/fetch/cdp/connection/command_model.rs) explores two interceptions. Removing either zero-count check yielded a counterexample: returning while an acknowledgment or a DNS check was still outstanding. The [connection test](../src/fetch/cdp/connection/tests.rs) exercises the late failure in Rust.

## Shared modules and remaining boundaries

| Modules | Checked behavior | Boundary |
| --- | --- | --- |
| main, lib, cli, envelope, signals, errors, builder | Interrupt notification stays set. Rust tests cover exit classification, JSON envelopes and stdout framing. | `sticky_interrupt`, `transport_exit_contract`. Clap, OS signals, write failures and process scheduling have no end-to-end proof. |
| tools/config | Read each timeout in declaration order, then the retry count. The first invalid setting ends startup with exit 64 and no override events. After the last success, emit one INFO event per changed numeric value in read order. | [CLI proofs](Cli.lean) establish `first_invalid_discards_overrides` and `valid_overrides_in_order` given each read’s result. [Rust tests](../src/tools/config.rs) exercise numeric parsing, key order and emitted events. |
| classify, retry, secret_source, redacted | Retry eligible outcomes while budget remains. Credentials follow environment precedence. | `retry_after_first_limit` proves when a second request follows a rate limit. A 301-second hint stops retries even with budget left. [Kani](retry_delay.rs) verifies the Rust delay decision. `retry_reaches`, `retry_budget` and `expired_hint` cover the budget and clock. The secret-source tests use injected commands and clocks. No live credential-store or wall-clock guarantee. |
| fetch/ssrf, cdp, agent_search, rendering_heuristics | Direct and proxy egress have different resolution boundaries. The browser path bounds pending checks and uses loader/frame events. | `pending_checks`, [Kani dial budget](dial_budget.rs), `loader_matches` and loopback/browser fixtures. These local properties do not certify network isolation, remote hosts or browser behavior. |
| markdown, yaml, fetch/converter/html | Copy gaps between heading edits, bound marker repair, and preserve parser byte offsets across line-ending normalization. | `heading_gap_preserved`, `closes_fence_iff`, `yaml_suffix_fits`, `prefix_offsets_preserved`. HTML conversion, YAML neutralization and final Markdown reparsing have fixture coverage, not a grammar-wide equivalence proof. |

## repo-read deadline transitions

```mermaid
stateDiagram-v2
    [*] --> Validate
    Validate --> Timeout: deadline while reading input
    Validate --> Rejected: invalid local option
    Validate --> RequestFile: options valid
    RequestFile --> Timeout: budget expires before observed result
    RequestFile --> Done: file or other primary result
    RequestFile --> Missing: file 404, suggestions disabled
    RequestFile --> LookupHints: file 404, suggestions enabled
    LookupHints --> Missing: hints complete, fail, or run out of time
```

Input, credentials, file retrieval and optional hints share one absolute deadline. Only a 404 from the contents request starts hint lookup. A fallback blob error remains a primary error. `Timeout` exits 124. `Missing` exits 66 for the original path. Hints also have a five-second cap. A failed or expired lookup attaches no candidates. The proof starts at the pending primary operation and takes the observed event order as input.

## Heading and fence transitions

| Input seen by the heading editor | Result |
| --- | --- |
| Closed leading frontmatter, code, or a nested block | Copy the original bytes. |
| Top-level ATX heading | Replace the opening hash run; cap the result at six. |
| Top-level Setext heading with soft line breaks | Emit one ATX heading and fold the title lines. Within a multiline code span, fold each CR and LF to one space and retain adjacent whitespace. [Lean](Markdown.lean) proves this byte mapping preserves length and is idempotent. The [README test](../src/github/format/overview_tests.rs) compares the parsed code before and after nesting. Escape a literal trailing hash run that would become a closing delimiter. |
| Setext heading with an explicit hard break | Preserve its source. For example, `a␠␠\nb\n---` keeps level two even with an offset of two. A single ATX line cannot encode that break using its original Markdown spelling. |

The parser supplies heading ranges. The conservative YAML scan has a separate purpose and accepts additional apparent openers. Once open, a fence closes only on up to three leading ASCII spaces, the opening marker repeated at least its original width, and optional trailing spaces, tabs or CR. A shorter run, a different marker, or trailing text keeps it open. The Lean close theorem starts after whitespace separation; Rust regression cases cover the separation itself.

| Conservative fence state at EOF | Position of a recognized YAML marker | README output |
| --- | --- | --- |
| Open | Anywhere | Rewrite the marker. |
| Closed | At or after the Markdown parser’s unclosed fence opener | Rewrite the marker. |
| Closed | Before that opener, or the parser found none | Keep markers inside a fence and rewrite those outside. |

The renderer can defer the whole-document decision until the scan ends. The final fence state and the per-line rewrite choices agree with a separate preliminary scan. [Lean proof](Yaml.lean) and [README counterexamples](../src/github/format/overview_tests.rs).

`Markdown.cut_prefers_complete` in [Markdown.lean](Markdown.lean) models the reverse search from the UTF-8 cut. A bare CR ends a line. A CR immediately before an LF outside the budget cannot end a complete CRLF pair. A bounded test checks the selected prefix against every legal byte cut for mixed line endings and multibyte characters. `Markdown.read_escaped` proves that decoding the formatter's escaped delimiters recovers the original bytes modulo CR/LF folding. Rust parser tests check displayed labels and destinations with backslashes or literal named and numeric character references. Research query and source fixtures retain the visible type parameters in `Vec<T>`; HTML conversion fixtures check parsed link and image attributes after the HTML and Markdown parsing stages.

Fence repair analyzes normalized line endings and trailing tabs. When embedding a fetched page in research or composing Slack messages, scout replaces tabs on recognized closing fences with spaces. The parser regression checks that a tilde fence closed by three tildes and a tab leaves the following `## Sources` visible as a level-two heading. Tabs in the code itself, standalone plain-text fetch output, and the fetched page’s Markdown in research JSON keep their original spelling. An unfinished HTML comment in arbitrary plain text can still extend into following sections. The fence model only describes fenced code blocks. A backtick in an HTML language class can prevent a Markdown fence from opening even when it is wider than every body run. [Converter counterexample](../src/fetch/converter/pre_tests.rs)

For HTML tables, a row is eligible when it has at least one direct cell. The first eligible row in a `thead` becomes the header. All other eligible rows keep their order. Without an explicit header, only an all-`th` first row can supply one. Lean proves the explicit-header rule after every row, and Rust tests exercise the DOM selection, fallback and padding. [Proof](Render.lean) and [renderer tests](../src/fetch/converter/table_tests.rs).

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

## Rechecking tests and proofs

From the repository root, run the Rust tests for both feature configurations.
Enable loopback fixtures and include the ignored integration tests. Browser
fixtures require Lightpanda. See the [CI workflow](../.github/workflows/ci.yml) for the runner setup.

```sh
SCOUT_NETWORK_TESTS=1 cargo test --locked --no-default-features -- --include-ignored
SCOUT_NETWORK_TESTS=1 cargo test --locked --all-features -- --include-ignored
```

With elan installed, run the same command as the Formal contracts workflow from the repository root:

```sh
for file in verification/*.lean; do
  lean +leanprover/lean4:v4.36.0 -DwarningAsError=true "$file" || exit 1
done
```

Each Lean file checks independently using the Lean standard library. Warnings are errors, so a placeholder proof using `sorry` fails the check.

With Kani 0.68.0 installed, run `kani verification/image_signature.rs` to check the production image signature detector with Kani.

Run `kani verification/body_chunk.rs` to check one append with arbitrary
`usize` lengths. Given a body already within the cap, the production guard
accepts exactly when the sum fits in `usize` and stays within the cap.
Lean's `complete_body_or_reject` covers arbitrary sequences of chunks.

The [SOCKS5 negotiation tests](../src/fetch/cdp/proxy/proxy_tests.rs) check the transition after a complete greeting.

| Offered methods | Reply | Next state |
| --- | --- | --- |
| Includes no authentication | `0x00` | Read the request header. |
| Omits no authentication, including an empty list | `0xff` | End the connection with the request header unread. |

Run `kani verification/dial_budget.rs` to check the timeout for one proxy
connection attempt for any remaining duration up to the 10-second dial deadline.
For every valid address index the divisor stays nonzero,
including when the number of remaining addresses exceeds `u32::MAX`. The
timeout lies between `min(2 seconds, remaining)` and `remaining`.

Run `kani verification/retry_delay.rs` for retry arithmetic and
`kani verification/ip_policy.rs` for IPv4 and IPv6 address classification.
The [formal contracts workflow](../.github/workflows/contracts.yml) pins the tools.

The [Stateright test for CDP command replies](../src/fetch/cdp/connection/command_model.rs) runs with
`cargo test --features js-rendering --lib command_reply_event_orderings`.
It explores one page command and up to two paused requests. Each request can
finish its check and receive a successful or failed interception reply. The
model delivers both success and error replies on unrelated IDs and foreign sessions. A reachable state holds a successful command reply while one request awaits DNS and a second awaits an acknowledgment. It calls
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
| All commands · stdin | `stdin_uses_exact` counts one use iff input is available and at least one argument requests it, implying `stdin_bound`. Resolving two requests independently counts two uses. For completed reads, `stdin_probe_exact` preserves input through the 1 MiB cap and rejects longer input after at most one extra byte. | `read_args` applies `Read::take` before decoding or trimming. Rust tests check the byte counts and rejection before search starts ([#614](https://github.com/thkt/scout/issues/614)). Stalled and failed reads take separate paths. |
| All commands · success JSON | `degraded_wire_agrees` proves that the flag is set and the reasons field is present exactly when at least one degradation was pushed. | Uses the append-only construction of `Degradation` and Serde's empty-vector omission rule. |
| Service clients | `credential_precedence` and `credentials_exhausted` characterize the first usable environment value and fallback. `credential_reads` proves the lookup visits keys in order through the first usable value, or visits every key if all are absent. [`retry_wait_bounded`](retry_delay.rs) bounds each admitted sleep at 300 seconds, including provider hints. | The credential input has already been trimmed and validated. A second harness checks equivalence to the previous backoff for every `u32` attempt and every sample in the original range. OS scheduling and request duration are outside these checks. |
| search and research · provider selection | An explicit choice consults only that provider. Automatic selection tries Parallel first and falls back to Brave only when the Parallel key is missing. A lookup error stops selection. | [Search.lean](Search.lean) models the choice and the providers consulted. `src/tools/provider_tests.rs` and `src/tools/budget_tests.rs` cover routing and timeouts during credential lookup, search and page fetching. |
| fetch · charset | `Charset.quoted_separators` in [Charset.lean](Charset.lean) proves that every delimiter within a well-formed quoted parameter is suppressed and scanning resumes outside after its closing quote. An unclosed quote consumes the rest of the field. | A loopback response declares Windows-1252 inside a quoted parameter and UTF-8 outside it. The emitted `£` distinguishes the two decodings. The proof covers field boundaries, not the encoding of the response bytes. |
| fetch · image output | [`signature_matches_each_declared_format`](image_signature.rs) verifies the detected format against the PNG, JPEG, GIF87a/GIF89a and WebP signatures for every byte prefix of length 0 through 12. `sniff_conserves_bytes` shows that the signature buffer and remaining stream reconstruct the full input. `sniff_signature_prefix` proves that the first 12 bytes used for detection are independent of chunk boundaries. `sniff_overshoot` refutes a 12-byte bound on the preliminary buffer: one chunk of 12 + k bytes is copied in full. | Applies to generic or missing MIME, successful reads and Rust's whole-chunk append. At the exact cap the success reader still polls for EOF or error. The diagnostic reader returns its prefix immediately. [Stream tests](../src/body_limit/tests.rs) |
| fetch · browser command | `unrelated_replies_preserve` shows that any sequence of other IDs/sessions preserves the stored successful reply. `command_returns_iff` characterizes release of that reply. | In `Connection::command`, both pending collections must be empty. Processing a message can still fail, as exercised by `interception_failure_is_not_hidden_by_a_ready_command_reply`. The gate proves no deadline or eventual delivery. |
| fetch · Slack | `slack_first_payload` proves first occurrence wins for each present timestamp, for any prior seen set. `slack_untimed` proves every untimed payload survives, in order. | The theorem `slack_page_boundary` shows that carrying the timestamp set to the next page preserves the exact result, including order. `slack_lookup_once` applies the same first-occurrence rule to authors and mentions: the capped list can go directly to concurrent lookups. `timestamp_dedup_keeps_first_payload_and_each_untimed_message` exercises both properties through rendered thread output. [Slack.lean](Slack.lean) characterizes the exact history row that permits a replies request and the precedence of found, incomplete, and absent targets. A mock returns an older parent with two replies; no replies or user lookup follows. A separate empty page advertises more replies with no cursor. The model consumes returned rows and cannot establish remote completeness. |
| repo-tree → repo-read | `tree_rows_collision` and `listed_path_unreadable` refute unique recovery from fenced rows and universal reuse of a listed path. | Two size-less blobs with paths `["a\nb","c"]` and `["a","b\nc"]` give identical full Markdown, including the count. `RepoPath::parse` rejects the LF in the first path. Structured tree entries preserve the distinction. |
| repo-read · decoding | `encoding_intent_ambiguous` refutes universal recovery of intended text from bytes alone. | The same bytes `C2 A3` decode to `£` under UTF-8 and `Â£` under Windows-1252. Both explicit decodes succeed in `decoding_priority_and_metadata`. Numbered line rendering also discards the distinction between `a\r\nb\r\n` and `a\nb`. |
| repo-overview | `overview_filter_after_fallback` proves filtering after the empty-list fallback preserves the selected rows on success and failure. `overview_first_page` bounds ordinary issues by the size of the first mixed page. The adjacent witness has five PRs followed by five ordinary issues and returns zero issues. | Assumes the API respects the requested page size. The [command test](../src/tools/repo.rs) serves five PRs on the first issues page and checks empty JSON issues, no Markdown issues heading, and exactly one issues request. The README documents that no replacement page is fetched. |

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
| Complete result written to stdout | Finish with the result | Exit 0 in Markdown and JSON modes |
| Degraded result written to stdout | Keep the partial result available to the caller | Exit 1 in both modes. JSON includes `degraded: true` and `degraded_reasons` |
| Command returns an error | Write the diagnostic to stderr | Exit with the classified error code |
| SIGINT or SIGTERM | Set cancellation and drain the command up to the shutdown deadline | Signal diagnostic and exit 130 or 143, including when the command completes during the drain |
| Writing a command result, help or version to stdout reports a broken pipe | Stop writing | Exit 0 |
| The stdout writer reports another error | Try to report the error on stderr | Exit 74 |
| Writing a diagnostic or the version hint to stderr fails | Keep the primary exit status | The diagnostic or hint may be missing |

The [process-level exit tests](../tests/exit_code_contract.rs) fetch valid and mislabeled text through a local proxy and check stdout and exit 0 or 1 in both output formats. With pdftotext absent from PATH, they check empty stdout, a JSON diagnostic on stderr, and exit 74. [Writer tests](../src/lib.rs) inject a broken pipe and a storage error. `degraded_wire_agrees` covers the JSON fields in the Lean model. The Lean theorem `stdout_exit_agrees` checks equivalence of the old and new exit decisions for both degradation states and all three write outcomes, including emission of the write-error diagnostic. The Rust tests observe the executable and its output.

When a signal and command are both ready, the scheduler supplies the winner. The browser cleanup fixture exercises cancellation, the shutdown deadline, and the resulting process exit status. [Cli.lean](Cli.lean) proves that only an exact `--json` before the first `--` affects usage-error formatting. The executable regression in `tests/cli_integration/display.rs` covers both an option following a parse error and a positional spelling after the delimiter.
