# Observable CLI contracts

The six [CLI commands](../src/tools/params.rs) share input, output and exit conventions. Rust tests exercise the implementation. The Lean proofs model individual decisions given inputs such as a returned page or a completed request. Counterexamples describe possible inputs without estimating their frequency. Upstream completeness and whole-program correctness remain outside these checks. [Shared Lean contracts](Contracts.lean).

## Search and research

An explicit provider choice consults only that provider. Automatic selection tries Parallel first, falls back to Brave when the Parallel key is missing, and stops on a lookup error. Lean models which providers Scout consults. Rust tests cover routing and deadlines during credential lookup, search and page fetching. [Search proofs](Search.lean), [provider tests](../src/tools/provider_tests.rs) and [budget tests](../src/tools/budget_tests.rs).

**Search results.** Scout keeps HTTP(S) candidates, upgrades HTTP to HTTPS and groups URLs after ignoring tracking parameters. It also removes Anthropic’s `spm` parameter, and on `aws.amazon.com` the `nc1`, `nc2`, `hp` and `sc_*` parameters, from the emitted URL. Three rules affect what remains in the original ranked slot.

| Candidates | Selection rule | Evidence |
| --- | --- | --- |
| Matching English and Japanese Google Cloud URLs | Keep the English payload (default language or `hl=en`) at the original rank. The host and remaining decoded `hl` values determine eligibility. | `locale_key_tag`, `first_english_at_original_rank` |
| Same origin and a shared nonempty title, or the same path with a query variant | Confirm a shared final URL or canonical before merging. Keep the first confirmed rank in both output formats. | `shared_destination`, `retained_destination_keeps_first` |
| Same origin and only a shared nonempty slug | Require a shared same-origin canonical retaining the slug, or one result resolving to the other at its original URL. Applying this match transitively can merge distinct results. | `slug_match_nontransitive` |

Within each comparison group, the direct-hit bit from the first retained row at a destination suffices for later checks. `search_retains_in_order` and `search_stdout_roundtrip` cover empty URLs, CR/LF filtering, order and line framing. The Rust tests for parsing, HTTPS conversion and deduplication include `auto_search_keeps_distinct_query_values_without_a_language_filter`, `search_prefers_english_cloud_docs_and_removes_anthropic_spm` and `confirmed_aliases_preserve_rank_and_refill_research_depth`. [Search proofs](Search.lean) and [query tests](../src/tools/query_tests.rs).

A Parallel search with fewer than ten distinct results and time remaining makes one optional refill. Research uses the first batch. The refill objective includes earlier URLs that fit within 5,000 UTF-8 bytes. [Search.lean](Search.lean) proves this bound for any sequence of URL lengths starting from a prefix within budget. Its retry model shows that a zero retry budget returns the first response. The [Parallel wire tests](../src/parallel/tests.rs) check that an oversized URL leaves room for a later exact fit and that even an immediate retry hint receives only one refill request.

**Research sources.** Select up to `depth` unique sources. Fetch over HTTPS. List successes and failures in rank order within each group. Given the selected input list, `research_selection` and `research_accounts_for_each` cover prefix selection and accounting, and `all_slots_ready` covers completion order. The [TLS fixture test](../src/tools/concurrency_tests.rs) exercises deduplication before selection, out-of-order completion and rejection of redirects to HTTP. The [browser request tests](../src/fetch/cdp/connection/tests.rs) exercise the HTTPS rule for intercepted requests.

## Fetch

For a body already within the cap, the [Rust chunk guard](body_chunk.rs) accepts the next chunk exactly when the sum fits in `usize` and stays within the cap. Kani checks one append for arbitrary lengths. Lean’s `complete_body_or_reject` covers sequences of chunks.

For a validated initial URL, the redirect budget counts hops. An initial HTTP 500 can add one HTTPS GET before consuming a redirect. [Download.lean](Download.lean) proves that the download loop can issue at most `cap + 2` GETs and gives a chain attaining the bound. The [Rust download test](../src/fetch/download/download_tests.rs) observes one HTTP GET and one HTTPS GET at cap zero.

`Charset.quoted_separators` in [Charset.lean](Charset.lean) proves that every delimiter within a well-formed quoted parameter is suppressed and scanning resumes outside after its closing quote. An unclosed quote consumes the rest of the field. A loopback response declares Windows-1252 inside a quoted parameter and UTF-8 outside it. The emitted `£` distinguishes the two decodings. The proof covers field boundaries, not the encoding of the response bytes.

**Image output.** When the MIME type is generic or missing, Scout sniffs the incoming chunks before enforcing the body cap. [`signature_matches_each_declared_format`](image_signature.rs) verifies the detected format against the PNG, JPEG, GIF87a/GIF89a and WebP signatures for every byte prefix of length 0 through 12. `sniff_conserves_bytes` shows that the signature buffer and remaining stream reconstruct the full input. `sniff_signature_prefix` proves that the first 12 bytes used for detection are independent of chunk boundaries. `sniff_overshoot` refutes a 12-byte bound on the preliminary buffer. One chunk of 12 + k bytes is copied in full. The stream model assumes successful reads. At the exact cap the success reader still polls for EOF or error. The diagnostic reader returns its prefix immediately. [Stream tests](../src/body_limit/tests.rs)

A successful `fetch --output` creates a new file with the received image bytes. An existing file survives. Cancellation observed before the save prevents creation. Lean checks `saved_verbatim_iff` and `existing_file_preserved`. The Rust regression is `interrupted_image_fetch_writes_no_file`. The file model assumes a single writer. A failed cleanup can leave a partial file.

### Fetch rendering decisions

A fetch renders at most once (`at_most_one_render`). The first applicable row gives the browser action. Endpoint lookup runs only when requested on the extraction path. Using downloaded content preserves its decode-uncertainty flag. A successful render clears it and replaces the downloaded document for both extraction and endpoint lookup. Fetch reports fallback or uncertain decoding. Plain text preserves literal heading syntax.

| Condition | Browser action | On success | On failure |
| --- | --- | --- | --- |
| Explicit JS, feature disabled | No call | — | Return the feature error before downloading. |
| PDF | No call | Return the text extracted by Poppler. The [CLI media-type test](../tests/fetch_media_type.rs) extracts Latin and Japanese text from one bilingual PDF fixture. | If pdftotext is missing, direct fetch exits 74. Research records a failed URL. |
| Source text, automatic mode | No call | Keep the literal body. Skip endpoint lookup. | — |
| Explicit JS, or an HTML page detected as JS-dependent | Render before extraction. | Extract content and look up the endpoint in the rendered document. | Explicit mode returns the error. Automatic mode uses the downloaded document for both. |
| Automatic mode with a thin extraction, raw mode off | Render after extraction. | Extract content and look up the endpoint in the rendered document. | Keep the original extraction and downloaded document. |
| Other HTML | No call | Use the downloaded document for both. | — |

On the extraction path, Scout checks X login screens before it decides whether to render and again after a successful render. An X login path, recognized login title or login button returns a login error. With the sign-up heading, only an article linking to the requested path proceeds to extraction. These checks can end the fetch even in automatic mode. [Dispatch](../src/fetch.rs) and [X page tests](../src/fetch/fetch_page_tests.rs).

With the feature disabled, an automatic render takes its fallback without
calling the browser. `Scout.Render.dispatch` models the decision with media
classification, the two heuristics and the browser outcome as inputs.
`call_iff` states when the browser is called. `rendered_iff` shows that the
rendered document supplies the page exactly when that call succeeds.
`explicit_failure_iff` limits errors to explicit mode. `render_clears_uncertainty`
ties the decode flag to the document used.
For executable discovery, `lightpanda_override` and `lightpanda_first_executable`
prove which path receives the canonicalization attempt, including when that
attempt fails. The filesystem supplies executability and canonicalization results.
[Render.lean](Render.lean). The fetch media-type and query tests cover concrete pages. Readability, decoding quality and HTML-to-Markdown equivalence remain outside the model.

### Byline of a repeated per-item author

Scout extracts a second time only when the first byline came from the body, not from metadata, and the first byline candidate in the body matches it. The extracted body must also repeat the candidate's tag and nonempty class with different text. The second extraction runs on the original document with an injected `<meta name="author">` placeholder, which keeps the candidate in the body. Scout then drops the placeholder from the byline. `Scout.Byline.resolve` takes the first byline, the three body checks, the metadata flag and the second byline as inputs. [Byline.lean](Byline.lean) and [byline tests](../src/fetch/extractor/byline/tests.rs).

| Theorem | Property | Rust tests |
| --- | --- | --- |
| `reparse_iff` | Scout extracts again exactly when all five conditions hold. | `per_item_authors_with_different_names_stay_in_the_body_and_leave_no_byline`, `per_item_author_names_marked_with_itemprop_name_stay_in_the_body_and_leave_no_byline`, `per_item_authors_after_nested_site_header_leave_no_byline` extract again. `article_byline_survives_when_same_class_repeats_only_outside_the_extracted_body`, `byline_survives_when_every_repeated_author_field_names_the_same_person`, `per_item_authors_marked_only_with_rel_author_keep_the_first_as_byline`, `extracts_article_content` do not. |
| `metadata_byline_kept` | A byline from metadata is returned unchanged. | `meta_author_stays_the_byline_on_a_page_with_per_item_authors`, `metadata_author_matching_the_first_item_author_stays_the_byline` |
| `missing_candidate_keeps_first` | Without a candidate, the first byline is returned. | None. dom_smoothie 0.20.0 always finds the candidate when it takes a byline from the body. |
| `reparsed_byline` | After a second extraction, the placeholder becomes `none` and any other byline is returned. | `per_item_authors_with_different_names_stay_in_the_body_and_leave_no_byline` |
| `never_emits_suppressed` | When the first byline is not the placeholder, the returned byline is not the placeholder. | `injected_author_placeholder_appears_in_neither_byline_nor_body` |

The model takes the candidate check as an input. Scout copies dom_smoothie's private byline scan and its `is_valid_byline` test. Agreement between that copy and dom_smoothie remains outside the model.

### Render thresholds before and after extraction

Both rendering heuristics skip from `<` through the next `>`. Scout scans once, remembering the most recent opener. EOF inside a tag ends the scan. A `>` outside a tag is ordinary text. In malformed input such as `<bad<script>`, the last `<` starts the name used for script/style detection.

| Decision | Text that counts | Threshold |
| --- | --- | --- |
| Before extraction, is the body thin? | Hide script/style contents. Count Unicode scalars, with one space for each internal whitespace run. | Below 100. This pre-extraction trigger also requires a script or SPA marker. |
| After extraction, is the article thin? | Skip markup and Unicode whitespace. Script/style contents count like other text. | Below 50. Raw fallback always counts as thin. |

`ExtractText.thin_iff` establishes the post-extraction threshold. Rust tests exercise the classifier, malformed tags and both thresholds. [Threshold proof](Contracts.lean) and [implementation and tests](../src/fetch/rendering_heuristics.rs).

A quoted attribute can contain `>`. For example, an otherwise empty
`<i title=">…"></i>` with 50 letters in place of the ellipsis reaches the
threshold because the first `>` leaves the scanner outside. This limits what
the heuristic establishes about text a reader would see.

### Browser process lifetime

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

When the fetch future runs to completion, Scout saves the outcome, reaps the browser process group and then returns. Dropping the future invokes the process owner’s drop handler. [Launch code](../src/fetch/cdp/launch.rs) and [browser cleanup fixtures](../src/fetch/cdp/launch/cdp_integration_tests.rs).

During navigation, `Connection::command` waits for a reply with its ID and session. It can decode a saved success only when both the DNS checks and the interception acknowledgments are clear. [Connection loop](../src/fetch/cdp/connection.rs).

```mermaid
stateDiagram-v2
    [*] --> AwaitReply
    AwaitReply --> Saved: matching success
    AwaitReply --> Failed: command or dispatch error
    Saved --> Saved: interception work remains
    Saved --> Failed: dispatch error while waiting
    Saved --> Decode: both pending collections empty
    Decode --> [*]: return decoded reply or decoding error
    Failed --> [*]: return error
```

A saved reply can be ready immediately. `unrelated_replies_preserve` covers any sequence of other IDs or sessions. `command_returns_iff` characterizes the readiness check. In Rust, `interception_failure_is_not_hidden_by_a_ready_command_reply` exercises a failed acknowledgment after a successful command reply. [Connection tests](../src/fetch/cdp/connection/tests.rs).

The [Stateright model](../src/fetch/cdp/connection/command_model.rs) compares the production reply handlers and readiness check against the expected outcome after each event. It explores one command, up to two paused requests, successful and failed acknowledgments, and unrelated replies on other IDs or sessions. One reachable state has a saved success, one outstanding DNS check and one outstanding acknowledgment. Removing either empty-collection check allows an early return. Socket delivery, Tokio scheduling, the five-check limit and eventual progress are outside this finite model.

Direct and proxy egress resolve addresses at different boundaries. `pending_checks`, `loader_matches` and the loopback/browser fixtures cover the bound on pending checks and loader/frame selection. Network isolation, remote hosts and browser behavior remain outside these local checks.

The [SOCKS5 negotiation tests](../src/fetch/cdp/proxy/proxy_tests.rs) check the transition after a complete greeting.

| Methods in the client greeting | Selected method (reply byte) | Next state |
| --- | --- | --- |
| Includes method `0x00` (no authentication) | `0x00` | Read the request header. |
| Omits method `0x00`, including an empty list | `0xff` | End the connection with the request header unread. |

The [Kani dial budget harness](dial_budget.rs) checks each proxy connection attempt for any remaining duration up to the ten-second deadline. For every valid address index the divisor stays nonzero, including above `u32::MAX` remaining addresses. The timeout lies between `min(2 seconds, remaining)` and `remaining`. The [IP policy harness](ip_policy.rs) checks Rust’s IPv4 and IPv6 classification.

## GitHub repositories

**repo-tree.** Compile the path glob before contacting GitHub. With an explicit ref, request its tree directly. Otherwise validate the full metadata response first and request the default branch tree. Emit matching blobs in input order and report GitHub’s truncation flag. `tree_selection` and `tree_filters` take predicate truth, tree completeness and glob semantics as inputs. The formatting tests exercise emitted rows. `invalid_repo_options_fail_before_any_request` covers invalid globs, ranges and encodings across the repository commands (exit 65, zero requests even if the server would return 404). [Request sequence tests](../src/github/http_tests.rs).

`tree_rows_collision` and `listed_path_unreadable` refute unique recovery from fenced rows and universal reuse of a listed path. Two size-less blobs with paths `["a\nb","c"]` and `["a","b\nc"]` give identical full Markdown, including the count. `RepoPath::parse` rejects the LF in the first path. Structured tree entries preserve the distinction.

### repo-read deadline transitions

Validate the path, ref, line range and encoding before contacting GitHub. Input, credential lookup, the contents request, any fallback blob request and optional spelling hints share one absolute deadline. Only a 404 from the contents request establishes that the requested path is missing. [Command handler](../src/tools/repo.rs).

```mermaid
stateDiagram-v2
    state "Primary lookup" as Primary
    state "Look up hints" as Hints
    state "Timeout (124)" as Timeout
    state "Path missing (66)" as Missing
    [*] --> Primary: resolve input and validate options
    Primary --> Timeout: deadline before primary result
    Primary --> [*]: input error, file or other primary result
    Primary --> Hints: contents 404
    Hints --> Missing: include candidates on success
    Hints --> Missing: no candidates on failure or deadline
```

A failed fallback blob request keeps its own primary error. Markdown and JSON modes report the same candidates: the text diagnostic appends them as quoted Rust string literals after the hint, and JSON adds a `candidates` array. Hint lookup ends at the command deadline or after five seconds, whichever comes first. In [RepoRead.lean](RepoRead.lean), `known_missing_survives` preserves the original path across every modeled event sequence. `deadline_at_each_stage` proves the two deadline outcomes starting with the pending primary operation and a supplied event order. The [request-flow tests](../src/tools/repo_request_flow_tests.rs) exercise both exit codes and a missing fallback blob.

`suggested_path_readable` proves that every hint passes the path parser after ranking and truncation. The 4,096-entry cap applies to the whole tree. `candidate_tree_bound` shows that filtering for readable blobs leaves the matcher within the same bound. The handler tests both 4,096 and 4,097 entries containing directories. [Candidate tests](../src/tools/repo.rs).

A successful read returns the inclusive line interval and its encoding label (`repo_line_at`, `repo_window_count`, `repo_label_absent_iff`). `dp_budget` bounds the spelling matcher. `encoding_intent_ambiguous` refutes universal recovery of intended text from bytes alone. The same bytes `C2 A3` decode to `£` under UTF-8 and `Â£` under Windows-1252. Both explicit decodes succeed in `decoding_priority_and_metadata`. Numbered line rendering also discards the distinction between `a\r\nb\r\n` and `a\nb`.

### repo-overview

A metadata failure stops the command. After metadata succeeds, the README request and any follow-up blob request can overlap the issues, pulls and releases requests. The Rust fixture withholds replies until sibling requests arrive, so awaiting the README before starting the lists misses the deadline. [Request-flow tests](../src/tools/repo_request_flow_tests.rs).

Optional failures produce paired notes and reasons in README, issues, pulls, releases order regardless of completion order (`failed_sections`, `overview_failure_order`, `notes_and_reasons`). Discarding the encoding label preserves the decoder’s text or error (`repo_readme_decode_agrees`). [Overview proofs](Contracts.lean).

Issue labels retain their order, including empty names, before the optional author. The README appears last. Nesting its headings preserves intervening code given disjoint parser-supplied edit ranges (`heading_gap_preserved`). A truncated README’s final LF, if present, supplies the first newline before the byte count. Parser tests check that all three list headings survive a truncated README comment, CR-only fence lines and a tab after a closing fence. [Separator proof](Markdown.lean), [formatting tests](../src/github/format/overview_tests.rs) and [issue #641](https://github.com/thkt/scout/issues/641).

`overview_first_page` bounds ordinary issues by the size of the first mixed page. The adjacent witness has five PRs followed by five ordinary issues and returns zero issues. The bound assumes the API respects the requested page size. The [command test](../src/tools/repo.rs) serves five PRs on the first issues page and checks empty JSON issues, no Markdown issues heading, and exactly one issues request. The README documents that no replacement page is fetched.

`unseen_suffix_ambiguous` gives a precise limit to completeness claims.
A consumer observing only the first *n* rows gets the same input from a list
of length *n* and from that list with one more row. No reconstruction function
of that page alone can return both originals. Additional requests or trustworthy
out-of-band information change the premise.

## Markdown and YAML output

The heading editor copies gaps between parser-supplied ranges (`heading_gap_preserved`). Line-ending normalization preserves parser byte offsets (`prefix_offsets_preserved`). Rewriting YAML markers cannot increase the modeled byte count (`yaml_suffix_fits`). Rust fixtures cover final Markdown reparsing, HTML conversion and YAML neutralization for the cases below.

### Heading and fence transitions

| Input seen by the heading editor | Result |
| --- | --- |
| Closed leading frontmatter, code, or a nested block | Copy the original bytes. |
| Top-level ATX heading | Replace the opening hash run and cap the result at six. |
| Top-level Setext heading with soft line breaks | Emit one ATX heading and fold the title lines. Within a multiline code span, fold each CR and LF to one space and retain adjacent whitespace. [Lean](Markdown.lean) proves this byte mapping preserves length and is idempotent. The [README test](../src/github/format/overview_tests.rs) compares the parsed code before and after nesting. Escape a literal trailing hash run that would become a closing delimiter. |
| Setext heading with an explicit hard break | Preserve its source. For example, `a␠␠\nb\n---` keeps level two even with an offset of two. A single ATX line cannot encode that break using its original Markdown spelling. |

The Markdown parser supplies heading ranges and fenced code blocks. A fence closes only on up to three leading ASCII spaces, the opening marker repeated at least its original width, and optional trailing spaces, tabs or CR. A shorter run, a different marker, or trailing text keeps it open. The Lean theorem `closes_fence_iff` starts after whitespace separation. Rust regression cases cover the separation itself.

A recognized YAML marker line stays verbatim only inside a top-level fenced code block that the parser closes. Every other marker line becomes `***`, including lines inside a fence left open at EOF, lines after an invalid opener such as a backtick info string, and lines after a four-space-indented pseudo-opener. The converter applies this rule to each fetched body, and README output applies it to the whole README.

| Output | Markers rewritten after formatting |
| --- | --- |
| README in repo overview | Every marker outside a closed fence. |
| Fetched page in research, truncated fetch output | Every marker from the line where the parser opened the fence that the cut left unclosed. |

The fetched-page row relies on two facts. First, the converter already rewrote every marker outside a closed fence. Second, CommonMark determines block structure line by line, so a fence closed before the cut is also closed in the full body ([CommonMark 0.31.2, Appendix A, Phase 1](https://spec.commonmark.org/0.31.2/#phase-1-block-structure)). The cut can therefore expose markers only inside the fence whose closing line it removed. `rewrite_from_opener` shows that selecting lines by position equals rewriting that suffix. The frontmatter precedes every fence, so this rule keeps its delimiters. [Lean proof](Yaml.lean), [marker tests](../src/yaml.rs) and [README tests](../src/github/format/overview_tests.rs).

`Markdown.cut_prefers_complete` in [Markdown.lean](Markdown.lean) models the reverse search from the UTF-8 cut. A bare CR ends a line. A CR immediately before an LF outside the budget cannot end a complete CRLF pair. A bounded test checks the selected prefix against every legal byte cut for mixed line endings and multibyte characters. `Markdown.read_escaped` proves that decoding the formatter's escaped delimiters recovers the original bytes modulo CR/LF folding. Rust parser tests check displayed labels and destinations with backslashes or literal named and numeric character references. Research query and source fixtures retain the visible type parameters in `Vec<T>`. HTML conversion fixtures check parsed link and image attributes after the HTML and Markdown parsing stages.

Fence repair analyzes normalized line endings and trailing tabs. When embedding a fetched page in research, scout replaces tabs on recognized closing fences with spaces. The parser regression checks that a tilde fence closed by three tildes and a tab leaves the following `## Sources` visible as a level-two heading. Tabs in the code itself, standalone plain-text fetch output, and the fetched page’s Markdown in research JSON keep their original spelling. An unfinished HTML comment in arbitrary plain text can still extend into following sections. The fence model only describes fenced code blocks. The converter drops an HTML language class that contains a backtick, because CommonMark forbids a backtick in a backtick fence’s info string. The fence then opens with an empty info string. [Converter test](../src/fetch/converter/pre_tests.rs)

For HTML tables, a row is eligible when it has at least one direct cell. The first eligible row in a `thead` becomes the header. All other eligible rows keep their order. Without an explicit header, only an all-`th` first row can supply one. Lean proves the explicit-header rule after every row, and Rust tests exercise the DOM selection, fallback and padding. [Proof](Render.lean) and [renderer tests](../src/fetch/converter/table_tests.rs).

### YAML field encoding

Bounded metadata keeps a prefix of up to 450 UTF-8 source bytes and 900 escaped bytes. The writer stops before the first scalar that would exceed either budget and appends one ellipsis when input remains. The three page metadata values together occupy at most 2,709 bytes including the ellipses. The whole-field writer emits every escaped scalar in a saved image path.

[Yaml.lean](Yaml.lean) models the emitted UTF-8 tokens and proves the encoded bound (`escaped_field_bound`) and exact output when both limits fit (`whole_field`). NUL contributes no bytes in either writer. The Unix CLI regression saves an image with form feed and NEL in the filename and checks the path escapes.

## Shared CLI behavior

**Standard input.** `stdin_uses_exact` counts one use iff input is available and at least one argument requests it, implying `stdin_bound`. Resolving two requests independently counts two uses. For completed reads, `stdin_probe_exact` preserves input through the 1 MiB cap and rejects longer input after at most one extra byte. `read_args` applies `Read::take` before decoding or trimming. Rust tests check the byte counts and rejection before search starts ([#614](https://github.com/thkt/scout/issues/614)). Stalled and failed reads take separate paths.

**Startup configuration.** Read each timeout in declaration order, then the retry count. The first invalid setting ends startup with exit 64 and no override events. After the last success, emit one INFO event per changed numeric value in read order. [CLI proofs](Cli.lean) establish `first_invalid_discards_overrides` and `valid_overrides_in_order` given each read’s result. [Rust tests](../src/tools/config.rs) exercise numeric parsing, key order and emitted events.

**Credentials and retries.** `credential_precedence` and `credentials_exhausted` characterize the first usable environment value and fallback. `credential_reads` proves the lookup visits keys in order through the first usable value, or visits every key if all are absent. [`retry_wait_bounded`](retry_delay.rs) bounds each admitted sleep at 300 seconds, including provider hints. Without a hint, attempt *n* below ten waits at least 500·2ⁿ ms and less than twice that, capped at 300 seconds. The credential input has already been trimmed and validated. A `gh auth token` output that is not valid UTF-8 counts as a failed lookup, so GitHub requests proceed unauthenticated. OS scheduling and request duration are outside these checks.

`retry_after_first_limit` proves when a second request follows a rate limit. A 301-second hint stops retries even with budget left. [Kani](retry_delay.rs) verifies the Rust delay decision. `retry_reaches`, `retry_budget` and `expired_hint` cover the budget and clock. The secret-source tests use injected commands and clocks. No live credential-store or wall-clock guarantee.

### Command termination and error output

| Event or write outcome | Next step | Observable result |
| --- | --- | --- |
| Complete result written to stdout | Finish with the result | Exit 0 in Markdown and JSON modes |
| Degraded result written to stdout | Keep the partial result available to the caller | Exit 1 in both modes. JSON includes `degraded: true` and `degraded_reasons` |
| Command returns an error | Write the diagnostic to stderr | Exit with the classified error code |
| SIGINT or SIGTERM | Set cancellation and drain the command up to the shutdown deadline | Signal diagnostic and exit 130 or 143, including when the command completes during the drain |
| Writing a command result, help or version to stdout reports a broken pipe | Stop writing | Exit 0 |
| The stdout writer reports another error | Try to report the error on stderr | Exit 74 |
| Writing a diagnostic or the version hint to stderr fails | Keep the primary exit status | The diagnostic or hint may be missing |

Interrupt notification stays set (`sticky_interrupt`). `transport_exit_contract` covers transport exit classification. Clap, OS signals, write failures and scheduling lack an end-to-end proof. In success JSON, `degraded_wire_agrees` ties the degraded flag and the presence of reasons to at least one appended reason. This relies on append-only `Degradation` and Serde’s empty-vector omission.

The [process-level exit tests](../tests/exit_code_contract.rs) fetch valid and mislabeled text through a local proxy and check stdout and exit 0 or 1 in both output formats. With pdftotext absent from PATH, they check empty stdout, a JSON diagnostic on stderr, and exit 74. [Writer tests](../src/lib.rs) inject a broken pipe and a storage error.

When a signal and command are both ready, the scheduler supplies the winner. The browser cleanup fixture exercises cancellation, the shutdown deadline, and the resulting process exit status. [Cli.lean](Cli.lean) proves that only an exact `--json` before the first `--` affects usage-error formatting. The executable regression in `tests/cli_integration/display.rs` covers both an option following a parse error and a positional spelling after the delimiter.

## Rechecking tests and proofs

From the repository root, run the Rust tests for both feature configurations.
Enable loopback fixtures and include the ignored integration tests. Browser
fixtures require Lightpanda. See the [CI workflow](../.github/workflows/ci.yml) for the runner setup.

```sh
SCOUT_NETWORK_TESTS=1 cargo test --locked --no-default-features -- --include-ignored
SCOUT_NETWORK_TESTS=1 cargo test --locked --all-features -- --include-ignored
```

To run the Stateright reply model alone, use `cargo test --locked --features js-rendering --lib command_reply_event_orderings`.

The [formal contracts workflow](../.github/workflows/contracts.yml) pins Lean and Kani. With elan installed, run each Lean file from the repository root. Warnings are errors, so a placeholder proof using `sorry` fails the check.

```sh
for file in verification/*.lean; do
  lean +leanprover/lean4:v4.36.0 -DwarningAsError=true "$file" || exit 1
done
```

With Kani 0.68.0 installed, run the five Rust harnesses from the same directory.

```sh
for file in verification/*.rs; do
  kani "$file" --output-format terse || exit 1
done
```
