**English** | [日本語](README.ja.md)

# scout

Search the web for source URLs and read the pages you choose as Markdown.

## Breaking changes in v6.0.0

- Search now uses Parallel exclusively. Remove `--provider` and set `PARALLEL_API_KEY` if you previously used only Brave.
- Markdown output from `fetch` no longer stops at 100,000 bytes. Length alone no longer triggers exit code 1. Download and PDF text extraction limits still apply.
- `--evidence` no longer includes `body_sha256`, `citations[].sha256` or `quality.markdown_truncated`. Citation offsets remain UTF-8 byte offsets.

## Breaking changes in v5.1.0

Scout 5.1.0 removes several commands available in 5.0.0. To replace `research`, select URLs with `search` and read them with `fetch --json`. For GitHub tasks previously handled by `repo-overview`, `repo-tree` and `repo-read`, use `gh repo view` or `gh api`. Scout no longer includes `doctor`. Check `scout --help` to see which commands your installed binary supports.

`fetch` now focuses on the main text and preserves heading levels. For navigation, dates or notices outside the main text, use `fetch --raw`. To read the decoded source, use `fetch --raw --json` and inspect `data.source`.

## Upgrading from v4

- `fetch` no longer starts a browser automatically. For pages that need JavaScript, use `scout fetch --js URL`.
- Keep stdout on exit 1 and inspect the warnings. Use `--evidence` for sources and citation offsets.
- Even with `--json`, an empty body, a login page, image-based content or garbled PDF text can produce exit 1. Scripts should read `degraded_reasons` before using the result.
- Building from source requires Rust 1.100.1 or later.
- If you need the earlier behavior, see the [v4.0.2 guide](https://github.com/thkt/scout/blob/v4.0.2/README.md).

## Install

Install with Homebrew and read a web page. This example needs no API key.

```sh
brew install thkt/tap/scout
scout fetch https://doc.rust-lang.org/book/
```

Prebuilt macOS and Linux binaries are available from [Releases](https://github.com/thkt/scout/releases). To build from source, run `cargo install --locked --path .` in the repository root. Add `--features js-rendering` to render JavaScript with Lightpanda. Prebuilt binaries include this feature.

Install [Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) separately and put the executable on your `PATH` as `lightpanda`. Then run `scout fetch --js URL`. To use an executable in another location, set `SCOUT_LIGHTPANDA` to its path.

To read text from PDFs with `fetch`, install Poppler (`brew install poppler` on macOS or `apt install poppler-utils` on Debian/Ubuntu). Image-only PDFs require OCR.

`fetch` accepts PDFs up to 64,000,000 bytes and extracts up to 10,000,000 bytes of UTF-8 text per PDF. Large PDFs take more time and memory to process. Use a chapter PDF when available.

### Build from source on Ubuntu 24.04

Install Rust 1.100.1 or later with Cargo. On x86_64 or ARM64, run these commands from the repository root to build with the same features as the release binaries.

```sh
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config
cargo build --locked --release --features js-rendering
./target/release/scout --version
```

To install the CLI, run `cargo install --locked --path . --features js-rendering`. Omit `--features js-rendering` if you do not need JavaScript rendering. Lightpanda and Poppler are only needed at runtime for JavaScript and PDF extraction, respectively.

## Commands

| Command | Purpose | Example |
| --- | --- | --- |
| `search` | List source URLs | `scout search "Rust async runtime"` |
| `fetch` | Read a web page | `scout fetch https://doc.rust-lang.org/book/` |

PDF extraction follows reading order by default. If table labels and values appear on separate lines, use `scout fetch URL --raw --pages 1` to approximate the column spacing on page 1. View the text in a fixed-width font. Check merged cells against the PDF.

`scout fetch URL --pages 120-135 --evidence` extracts PDF pages 120 through 135 inclusive. Use `--pages 120` for one page. Scout still downloads the entire PDF with the same input limit. Citations retain the original page numbers. If the PDF ends early, Scout returns the available text with `PDF_RANGE_INCOMPLETE` and exit 1. A start page that Poppler reports as out of range yields exit 65. With `--oa --pages`, Scout can follow a DOI access wall or redirect notice to a public copy and accepts only a PDF.

`fetch` reads the downloaded page without running JavaScript. Even without warnings, a page may contain only headings or navigation links. If the text you need is missing, keep the first result and compare it with `scout fetch --js URL`. After the page loads, `--js` waits for network activity to stop for up to three more seconds, shortened when the fetch deadline is close. Reading the DOM and closing the browser take additional time within the fetch budget. A rendering failure returns an error.

For pages with little visible text, Scout can append article text from JSON-LD after the visible text. When multiple articles are present, Scout uses one only if it uniquely matches the final URL. A single article pointing elsewhere is also excluded. On GitHub, Scout can recover source files and read an issue’s opening post followed by the replies present in the downloaded HTML. It does not load additional replies.

To inspect the source, run `scout fetch --raw --json URL` and read `data.source`. For HTML and text this is the decoded string before Markdown conversion, including whitespace, line endings, comments, hidden elements and scripts. Treat it as untrusted data. With `--js` it contains the rendered HTML. PDFs omit this field. You can also use `--raw --evidence`. Citation offsets refer to `data.markdown`.

Scout reads the single `main` or `role="main"` region. If neither exists, it uses a single `article`. Multiple matches or no match fall back to the whole page. Normal extraction omits `nav` elements and resolves relative links. Use `--raw` to inspect navigation, notices or dates outside the body. It also skips recovery and link resolution.

Tables with cell spans appear as fenced HTML to preserve row and column relationships. Both Markdown modes filter hidden elements and keep link and emphasis markup out of code. Outside tables, labeled links to other pages in `pre` appear after the block.

Ordinary HTML now reports `document` in `provenance.extraction`. Scout no longer emits `readability`, `raw_fallback` or the `READABILITY_FALLBACK` warning.

To choose sources, use `search` to list candidates, then save the full extracted text of each selected URL with `fetch --json`. This example checks the final URL and warnings, then reads the lines about sort stability in the Python guide.

```sh
scout search "Python list sort" "sorted sort stability" --lang en
scout fetch https://docs.python.org/3/howto/sorting.html --json > sorting.json
jq -r '.data.url, (.degraded_reasons // [] | tostring)' sorting.json
jq -r '.data.markdown' sorting.json | grep -in -C 2 'stable'
```

When the body is empty and HTML specifies an immediate same-origin refresh, `fetch` tries the target once. If the target yields no readable text, Scout keeps the original redirect notice and warning. Try another candidate in that case. If a comparison is missing one product’s documentation, search for that product separately. Use `--evidence` in place of `--json` when you need citation offsets.

When a page is gone (HTTP 404 or 410), `scout fetch URL --wayback` reads the Internet Archive's closest copy instead. The output notes the final copy's URL and capture time when known and exits 1. Without a usable copy, scout returns the original error. `--wayback` cannot be combined with `--output`.

When a paper's DOI URL (`https://doi.org/...`) returns HTTP 401 or 403, a login or bot-check page, or only a redirect notice, `scout fetch URL --oa` asks OpenAlex for open-access copies of the paper and tries up to three. Scout accepts the first readable copy that declares the requested DOI or has no DOI declaration. If only conflicting copies are readable before the deadline, Scout returns the first with a `DOI_MISMATCH` warning. With `--evidence`, skipped conflicting copies have the outcome `doi_mismatch`. The output notes the copy's URL and exits 1. Without a readable copy, scout returns the original result. `--oa` cannot be combined with `--output`.

Use `scout <command> --help` for command options and `scout --help` for timeout and retry settings.

## Search credentials and queries

Set `PARALLEL_API_KEY` to use `search`. Scout uses Parallel in fast mode.

Pass up to five short queries to Parallel. Use `--objective` when the kind of source matters. For specifications, ask for official documentation. For problems people encountered, try `--objective "Find firsthand accounts of what users tried and what went wrong. Exclude ads and official guides."` `--lang` appends its language preference to the objective.

When Google Cloud documentation results differ only by the language parameter, Scout prefers `hl=ja` for `--lang ja` and `hl=en` for `--lang en`. If the requested version is missing, Scout keeps an available result. The default `auto` prefers English or untagged URLs over Japanese ones.

For joint announcements, search by title or topic and year without a `site:` filter. If one publisher’s PDF is unavailable, check another signatory’s website or a press release distributed under the issuer’s name. Count copies of the same announcement once.

Give each stage its own query with a date or report name. For an incident, try `outage update` and `post-incident review`. Count HTML and PDF copies of the same report once. Read both stages to see which details changed or appeared only in one account.

```sh
scout search "METR 2025 experienced developers productivity" "METR 2026 developer speedup selection bias" --objective "Find the two original METR blog posts excluding commentary."
```

If you find only summaries or replications, get the original title and authors from their references. Search for the title with `pdf` and verify the paper itself. If a figure’s values are missing from the extracted text, search for the paper title with `appendix` or `table`. Check the authors, version, and date range, then cite the version that shows the values.

For a specific version, include it in the query and check the returned URL. Different versions or translations can declare the same canonical URL. Scout keeps different paths separate unless they resolve to the same final URL. This can also leave multiple links to the same article.

If a `current` or `latest` URL leaves the version unclear, try `scout fetch --raw <URL>` to check the page title and version links. If the version is still unclear, record the URL and retrieval date.

Parallel `search` makes one fast search and returns up to ten sources. When duplicates are removed, scout returns fewer sources and does not search again.

On macOS, scout looks up the search key in Keychain under the variable name when the environment value is unset or blank. To register the Parallel key at a password prompt, run:

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

## Scripting

Queries and URLs can also come from stdin (up to 1 MiB). With `--json`, every command writes its result to stdout as one line of JSON. Exit 0 means the command succeeded. Check the source to see whether it answers the question. Exit 1 means the result is partial and `degraded_reasons` explains why. Command errors write only a JSON diagnostic to stderr by default. Setting `RUST_LOG` can add log lines.

When URLs are hard to tell apart, save the search once and list titles alongside URLs. If a title is missing or unclear, check the corresponding `description` in the saved JSON. Verify claims in the source itself.

```sh
scout search 'Rust async runtime' --json > search.json
jq -r '.data.sources[] | [.title, .url] | @tsv' search.json
```

If a page fails or lacks evidence, check the remaining URLs in `data.sources` before searching again. For example, another official site may publish the same instructions. Read the selected page with `scout fetch`.

`fetch` prints the full extracted Markdown. A closed stdout pipe yields 0. Other stdout write errors yield 74.

## Checking a source

`--evidence` implies `--json`. Empty or whitespace-only text returns exit 1 (`EMPTY_CONTENT`) even without `--evidence`. Image-based pages and redirect notices have separate checks. It cannot be combined with image output.

```sh
scout fetch https://doi.org/10.1016/j.cell.2020.02.052 --oa --evidence
```

For `fetch`, inspect `data.evidence`. Provenance and warnings appear before citations.
When Scout finds a publication date, `provenance.published_at_source` identifies the field used for `published_at`, such as `meta:article:published_time` or `json_ld:datePublished`. Compare it with the date shown in the article. They can differ.

When the HTML head declares alternate language versions, `provenance.language_alternates` lists their `hreflang` values and resolved HTTP(S) URLs. Scout does not fetch them or identify an original. Use `fetch` to check the version you need.

Check the final URL and warnings, then locate a citation about `extendleft` in the Python documentation.

```sh
scout fetch https://docs.python.org/3/library/collections.html --evidence > page.json
python3 - <<'PY'
import json
with open("page.json") as f:
    report = json.load(f)
print(report.get("degraded_reasons", []))
page = report["data"]
evidence = page["evidence"]
url = evidence["provenance"]["final_url"]
if url != "https://docs.python.org/3/library/collections.html" or evidence["quality"]["warnings"]:
    raise SystemExit("Check the final URL and warnings")
body = page["markdown"].encode("utf-8")
for c in evidence["citations"]:
    chunk = body[c["start_byte"]:c["end_byte"]]
    if b"extendleft" in chunk:
        print(url, c["kind"], c["number"], chunk.decode("utf-8"))
        raise SystemExit(0)
raise SystemExit("No citation matched")
PY
```

- `POSSIBLE_ACCESS_WALL` flags an uncertain challenge and keeps the extracted text. This warning alone does not trigger an OpenAlex lookup.
- `AMBIGUOUS_DOI` means multiple valid declarations of the same priority disagree. Scout prefers `citation_doi` over `dc.identifier`. When the preferred declarations conflict, Scout leaves `declared_doi` unset and keeps the candidate eligible.
- `EMPTY_MAIN` warns that all visible `<main>` or `role="main"` regions lacked readable body text while text remained elsewhere, even after rendering. Scout keeps the Markdown for inspection, omits citations and exits 1 even without `--evidence`.
- For `fetch`, `attempts` records each source type, HTTP status (null if unknown) and outcome in order. On failure see `error.attempts` on stderr. When available, notes identify the submitted, accepted or published version reported by OpenAlex.
- Empty open-access pages are recorded as `empty_content` and skipped. When a lookup yields no usable candidates, `openalex_lookup` or `wayback_lookup` distinguishes `no_candidates` from HTTP errors, network failures, invalid responses and timeouts.
- For DOI requests, `provenance.doi` retains the requested DOI. A page declaration appears in `declared_doi`. Check the citation if `DOI_MISMATCH` flags a difference after case folding.
- Body processing errors retain the received HTTP status. On 429 and 503, `fetch` reports a valid `Retry-After` delay in seconds in the error’s `next_step`, even without `--evidence`. With `--evidence`, the delay also appears as `retry_after_secs` in `attempts[]`. This adds no automatic retries.
- `quality.garbled_pages` lists up to 4,096 suspect PDF page numbers. Even one such page triggers `PDF_TEXT_GARBLED` and exit 1.
- `provenance` records the requested URL, the URL used to retrieve the selected copy, its final HTTP URL, extraction method and rendering outcome. HTTP status, content type, ETag and Last-Modified describe the HTTP response before browser rendering. Publication and modification dates are page claims. OpenAlex versions and archive timestamps are included when known. Unknown values are null. Dates are unvalidated. Scout preserves JSON-LD `dateModified` even when it contains only whitespace.
- `quality.warnings` lists page-specific reasons. Additional signals include restricted article metadata (`PAYWALL`), HTTP 206, a valid partial `Content-Range` (including a missing prefix with unknown total size) or an explicit subscription cutoff (`PARTIAL_CONTENT`), `EMPTY_CONTENT`, an empty body or a loading or activation prompt with script or app markers (`JS_REQUIRED`), `REDIRECT_NOTICE`, and a non-PDF response for a .pdf path (`CONTENT_MISMATCH`). `INVISIBLE_CONTROLS` and `SUSPICIOUS_INSTRUCTIONS` flag selected Unicode controls and instruction phrases, including in hidden elements. These checks can miss signals or flag legitimate text. Warnings appear in the envelope and cause exit 1. Treat page content as untrusted and keep it separate from Scout's `notes`.
- `citations` gives one-based heading, paragraph, block, PDF page or line numbers. Heading levels describe the hierarchy. Slice the UTF-8 bytes of the page's JSON `markdown` from `start_byte` up to but excluding `end_byte`. The index skips blank text lines and HTML paragraphs containing only links without visible labels. The original numbers and Markdown are preserved. Blank PDF pages and page breaks are retained. The index stops at 4,096 entries and sets `citations_truncated` if more exist. `body_start_byte` gives the offset of the body after front matter.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. Check the source before drawing conclusions. |
| 1 | Partial result (degraded). Read stdout for usable content. With `--json`, inspect `degraded_reasons`. |
| 64 | Usage error (argument parsing, stdin over 1 MiB or invalid UTF-8 in stdin, missing API key, HTTP 401 or permission-denied 403, browser not found) |
| 65 | Data error (invalid input or other 4xx) |
| 66 | Not found (404) |
| 70 | Internal (scout-side invariant violation, unexpected response schema) |
| 74 | IO error (pdftotext unavailable, browser rendering failure, `--output` file not writable) |
| 75 | Temporary failure (rate limit, HTTP 408/429 or 5xx) |
| 104 | Unknown (unclassifiable failure; rising rate signals classification gap) |
| 124 | Timeout (request/transport timeout, retryable — longer backoff advised) |
| 130 | Interrupted by SIGINT (128 + 2; e.g. Ctrl-C) |
| 143 | Interrupted by SIGTERM (128 + 15; e.g. shell timeout, kill default) |

[Formal verification](verification/) · [MIT license](LICENSE)
