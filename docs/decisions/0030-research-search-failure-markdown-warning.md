---
status: "accepted"
date: 2026-10-08
---

# Show research search failures in default Markdown

## Context and Problem Statement

[Issue #480](https://github.com/thkt/scout/issues/480), split from [#478](https://github.com/thkt/scout/issues/478), requires callers reading only Markdown to distinguish a failed search from a successful search with zero hits. The agreed scope preserves the search backend, degraded-success exit code 0, JSON envelope, and authentication-error contract.

Before this decision, `Scout::research` (`src/tools/query.rs`) created the same empty `ResearchReport` in both cases. JSON recorded the failure, but the Markdown formatter saw only the empty report.

## Decision Drivers

- Deliver the search-failure signal in the default output itself.
- Preserve successful-empty output and existing JSON and exit-code contracts.
- Keep backend error text out of a new Markdown rendering boundary.

## Considered Options

- Prepend a fixed warning to the rendered report when the search itself failed.
- Put backend error details into Markdown.
- Change degraded searches into nonzero exits.

## Decision Outcome

Chosen option: a fixed blockquote before the report heading.

> Warning: Brave search failed; this is a degraded report, not a successful search with no results.

[DR-0003](0003-error-classification-contract-for-sysexits-and-json-output.md), [DR-0005](0005-switch-search-backend-from-gemini-grounding-to-brave-search-api.md), and [DR-0010](0010-scout-local-json-envelope-contract.md) continue to govern error classification, the backend, and JSON respectively. This decision changes none of them.

On a degradable Brave error, `Scout::research` builds the report with `ResearchReport::search_failed` (`src/search/engine.rs`), which records the error in the report's `search_failure` field. `ResearchReport::render` (`src/search/engine.rs`) emits the warning only when `search_failure` is set, and pushes the `BRAVE_SEARCH_FAILED` degradation at the same point. Page-fetch failures add their own degradations later in `render` and never set `search_failure`, so they cannot produce this warning. The warning uses no query, URL, or backend error interpolation. The sanitized report, source sections, and JSON notes are preserved. Both empty cases still show `(no results)` under Sources; the leading warning explains its failure context. Authentication errors continue to propagate instead of producing this report.

Putting backend error details into Markdown would add backend-controlled text to a new rendering boundary. A nonzero exit would break the agreed degraded-success contract.

### Consequences

- Markdown consumers can identify degraded search results without stderr or JSON.
- Fixed text adds no backend-controlled Markdown or secret-bearing content.
- Detailed diagnostics remain in the existing JSON notes and logs.
- Consumers comparing entire failed-search Markdown strings will see a change.
- A new pre-render degradation source must decide whether it sets `search_failure`; only a failure of the search itself may produce this warning.

## Confirmation

`research_search_failure_is_distinct_from_successful_zero_results` in `src/tools/query_tests.rs` (T-TS029, T-TS030, T-HP007) runs `Scout::run` with `Command::Research` against a mock Brave server and writes each result through the CLI's shared `emit_success` writer (`src/lib.rs`) in both Markdown and JSON modes, asserting exit code 0 for each write. It covers HTTP 503, HTTP 200 with empty results, and a depth-3 non-ASCII query with empty results. It checks the leading warning on 503, its absence on success, `BRAVE_SEARCH_FAILED`, the notes, and equal data payloads with three empty arrays. HTTP 401 exits 64 with a non-retryable `USAGE_ERROR` JSON error. The same test checks that `search` (not `research`) on 503 still exits 75 with `ErrorCode::TempFailure`.

Each scenario acquires one result and feeds both output modes through the test-only `Clone` derive on `CommandOutput` (`src/envelope.rs`). Each scenario calls `MockServer::verify` before the next `MockServer::reset`, because reset in wiremock 0.6.5 (`Cargo.lock`) discards mocks without verifying them. Without that call, a network failure before reaching the 503 fixture could satisfy the degraded-output assertions. The expected attempt counts follow `DEFAULT_MAX_RETRIES` in `src/retry.rs` (three HTTP calls for 503, one for 200). No live API key is needed.

`emit_success_preserves_write_failure_exit_codes` in `src/lib.rs` (T-W003) injects BrokenPipe and StorageFull at `emit_success` in both output modes and expects exit 0 and exit 74 respectively.

## Reassessment Triggers

Revisit this choice if research gains another pre-render degradation source or changes the agreed degraded-success policy. Other commands' output contracts are outside this decision.
