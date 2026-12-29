# What the contracts check

[Formal contracts](../.github/workflows/contracts.yml) runs every top-level
`.rs` and `.lean` file here. Kani compiles selected production functions into
standalone harnesses. Lean checks definitions written in Lean. The links below
identify related Rust code and example tests. No automated check establishes
equivalence between the Lean definitions and Rust, even where the names match.

## Kani · production Rust

Each harness imports the linked file with `#[path]`. The claims apply to the
compiled target, under the harness assumptions. Callers, external services
and end-to-end behavior are outside these checks.

| Harness and implementation | Property and limits | Related tests |
| --- | --- | --- |
| [body_chunk](body_chunk.rs) · [chunk_fits](../src/body_limit/chunk.rs) | For arbitrary `usize` cap, used and incoming, accept exactly when the widened sum fits. Does not check stream accounting. | [Body limits](../src/body_limit/tests.rs) |
| [dial_budget](dial_budget.rs) · [dial_budget](../src/fetch/cdp/proxy/transport/budget.rs) | For index < count and remaining ≤ 10 s, one attempt gets between min(2 s, remaining) and remaining. Does not measure elapsed time. | [Proxy](../src/fetch/cdp/proxy/proxy_tests.rs) |
| [image_signature](image_signature.rs) · [ImageFormat](../src/fetch/image_format.rs) | PNG, JPEG, GIF and WebP recognition against explicit patterns. ASCII MIME inputs ≤ 10 bytes and prefixes ≤ 12 bytes, unwind bounds 12 and 13 respectively. No image decoding. | [Image headers](../src/fetch/download/image_format_tests.rs) |
| [ip_policy](ip_policy.rs) · [is_private_ip](../src/fetch/ssrf/ip.rs) | IPv4 and IPv6 classifications agree with the reference policy in the harness, including embedded addresses. Does not establish policy completeness or DNS behavior. | [URL checks](../src/fetch/ssrf/tests.rs) |
| [retry_delay](retry_delay.rs) · [retry_delay_ms](../src/retry/delay.rs) | Eligibility, hint conversion or rejection above 300 s, jitter interval and 300,000 ms ceiling. Samples are constrained to the supplied range. No distribution or scheduler guarantees. | [Retries](../src/retry/tests.rs) |

For example, `chunk_fits(8, 3, 5)` must accept equality. The implementation
uses checked addition. The harness adds in `u128`, so even `usize::MAX + 1`
on a 64-bit target has an exact reference value and must be rejected for
every cap. This checks the actual comparison used by Scout.

## Lean · models

For example, [wire_request_bound](Download.lean) proves that the modeled
download uses at most `cap + 2` requests, including one possible upgrade.
The proof takes a sequence of abstract hop outcomes. It cannot tell whether
the HTTP client issues a request outside those transitions. Review the
[download loop](../src/fetch/download.rs) and its tests when changing retries.

| Model | What the theorems cover and where the model stops | Related Rust and tests |
| --- | --- | --- |
| [Byline](Byline.lean) | Metadata precedence and the single-article, single-signature fallback. Assumes the DOM candidates, line-break flag and normalized UTF-8 length are supplied correctly. | [Extractor](../src/fetch/extractor.rs), [signature tests](../src/fetch/extractor/byline/tests.rs) |
| [Charset](Charset.lean) | Semicolon boundaries under double quotes and escapes. No encoding detection or decoding. | [extract_charset](../src/fetch/download.rs), [header tests](../src/fetch/download/charset_tests.rs) |
| [Cli](Cli.lean) | JSON flag before the argument terminator, positional input, override order and optional fields over abstract tokens. No proof of clap parsing. | [CLI](../src/cli.rs), [arguments](../src/tools/params.rs), [integration tests](../tests/cli_integration.rs) |
| [Contracts](Contracts.lean) | Separate models for XHTML scanning, errors, retries, body limits, cancellation, output framing, saving, credentials and browser events. Their assumptions do not compose into a whole-command guarantee. | [XHTML](../src/fetch/converter/html/xhtml.rs), [body](../src/body_limit.rs), [credentials](../src/secret_source.rs), [exit tests](../tests/exit_code_contract.rs) |
| [Download](Download.lean) | Redirect and upgrade budget, removal of a supplied userinfo segment. Assumes hop classification and byte boundaries. | [Download](../src/fetch/download.rs), [request tests](../src/fetch/download/download_tests.rs) |
| [Markdown](Markdown.lean) | Escaping, backtick runs, fence selection and scheme filtering on lists. No parser equivalence. | [Markdown and unit tests](../src/markdown.rs), [code block tests](../src/fetch/converter/pre_tests.rs) |
| [Render](Render.lean) | Binary choice, render and extraction decisions, preformatted text and table traversal given flags and trees. No browser timing or DOM fidelity. | [Binary lookup](../src/fetch/cdp/binary.rs), [fetch](../src/fetch.rs), [JS tests](../src/fetch/js_tests.rs), [tables](../src/fetch/converter/table_tests.rs) |
| [Retrieval](Retrieval.lean) | Bounded candidates, archive and open-access selection, history, PDF ranges and citation offsets. Assumes candidate metadata and valid range hypotheses. No upstream availability guarantee. | [Query](../src/tools/query.rs), [citations](../src/fetch/converter/evidence/citations.rs), [open access tests](../src/tools/open_access_tests/) |
| [Search](Search.lean) | Rank slots given completion events, locale preference and pairwise destination rules. Does not prove the full grouping algorithm or search relevance. | [Normalization](../src/search.rs), [grouping](../src/search/candidates.rs), [query tests](../src/tools/query_tests/search.rs) |
| [Yaml](Yaml.lean) | Source and escaped budgets under specified costs, preservation of gaps around marker edits. No YAML parser round trip. | [Writer and unit tests](../src/yaml.rs) |

## Reproduce from the repository root

Use the workflow's versions with elan and Cargo installed. The first Kani
setup downloads the matching toolchain. Run the two loops independently
if only one tool is installed.

```sh
for file in verification/*.lean; do
  lean +leanprover/lean4:v4.36.0 -DwarningAsError=true "$file" || exit 1
done
```

```sh
cargo install --locked kani-verifier --version 0.68.0
cargo kani setup
for file in verification/*.rs; do
  kani "$file" --output-format terse || exit 1
done
```
