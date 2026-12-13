**English** | [日本語](README.ja.md)

# scout

A CLI for reading web pages and exploring GitHub repositories. Search returns source URLs. Pages and research reports are available as Markdown.

## Upgrading from v4

- `fetch` and `research` no longer start a browser automatically. For pages that need JavaScript, run `scout doctor` to check Lightpanda, then use `scout fetch --js URL`.
- A shortened Markdown response from `fetch` now exits 1. Keep stdout on exit 1 and inspect the warnings. Use `--json` for the full extracted text or `--evidence` to include sources and citation offsets.
- Even with `--json`, an empty body, a login page, image-based content or garbled PDF text can produce exit 1. Scripts should read `degraded_reasons` before using the result.
- Building from source requires Rust 1.100.1 or later.
- If you need the earlier behavior, see the [v4.0.2 guide](https://github.com/thkt/scout/blob/v4.0.2/README.md).

## Install

Install with Homebrew and read a file from a public repository. This example works without an API key.

```sh
brew install thkt/tap/scout
scout repo-read thkt/scout Cargo.toml --lines 1-20
```

Prebuilt macOS and Linux binaries are available from [Releases](https://github.com/thkt/scout/releases). To build from source, run `cargo install --path .` in the repository root. Add `--features js-rendering` to render JavaScript with Lightpanda. Prebuilt binaries include this feature.

Install [Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) separately and put the executable on your `PATH` as `lightpanda`. Then run `scout fetch --js URL`. To use an executable in another location, set `SCOUT_LIGHTPANDA` to its path.

To read text from PDFs with `fetch` or `research`, install Poppler (`brew install poppler` on macOS or `apt install poppler-utils` on Debian/Ubuntu). Image-only PDFs require OCR.

`fetch` accepts PDF files up to 64,000,000 bytes. For concurrent downloads, `research` limits each PDF to 10,000,000 bytes. Both commands limit extracted UTF-8 text to 10,000,000 bytes per PDF. Large PDFs take more time and memory to process. Use a chapter PDF when available.

## Commands

| Command | Purpose | Example |
| --- | --- | --- |
| `search` | List source URLs | `scout search "Rust async runtime"` |
| `fetch` | Read a web page | `scout fetch https://doc.rust-lang.org/book/` |
| `research` | Read excerpts from the top results | `scout research "Rust async runtime" --depth 3` |
| `repo-tree` | List matching files | `scout repo-tree thkt/scout --pattern "*.rs"` |
| `repo-read` | Read a file or line range | `scout repo-read thkt/scout README.md --lines 1-10` |
| `doctor` | Check local tools and settings | `scout doctor --json` |
| `repo-overview` | Show metadata, issues, PRs, releases and README | `scout repo-overview thkt/scout` |

`scout doctor` checks JS rendering support, pdftotext and Lightpanda versions, and whether search and GitHub credential variables are set. It runs offline, hides values, and leaves credentials, Keychain and gh unchecked. Missing optional tools do not cause a failure. Invalid timeouts and retry counts appear in `data.invalid_settings` with their allowed ranges. Values stay private. Other commands still exit 64 for invalid settings.

PDF extraction follows reading order by default. If table labels and values appear on separate lines, use `scout fetch URL --raw --pages 1` to approximate the column spacing on page 1. View the text in a fixed-width font. Check merged cells against the PDF.

`scout fetch URL --pages 120-135 --evidence` extracts PDF pages 120 through 135 inclusive. Use `--pages 120` for one page. Scout still downloads the entire PDF with the same input limit. Citations retain the original page numbers. If the PDF ends early, Scout returns the available text with `PDF_RANGE_INCOMPLETE` and exit 1. A start page that Poppler reports as out of range yields exit 65. With `--oa --pages`, Scout can follow a DOI access wall or redirect notice to a public copy and accepts only a PDF.

`fetch` and `research` read the downloaded page without running JavaScript. Even without warnings, a page may contain only headings or navigation links. If the text you need is missing, keep the first result and compare it with `scout fetch --js URL`. A rendering failure returns an error.

For pages with little visible text, Scout can recover article text from JSON-LD. When multiple articles are present, Scout uses one only if it uniquely matches the final URL. A single article pointing elsewhere is also excluded. On GitHub, Scout can recover source files and read an issue’s opening post followed by the replies present in the downloaded HTML. It does not load additional replies. Use `--raw` to skip recovery and Readability. Hidden HTML elements are filtered in both modes.

To choose sources, use `search` to list candidates, then save the full extracted text of each selected URL with `fetch --json`. This example checks the final URL and warnings, then reads the lines about sort stability in the Python guide.

```sh
scout search "Python list sort" "sorted sort stability" --lang en
scout fetch https://docs.python.org/3/howto/sorting.html --json > sorting.json
jq -r '.data.url, (.degraded_reasons // [] | tostring)' sorting.json
jq -r '.data.markdown' sorting.json | grep -in -C 2 'stable'
```

When the body is empty and HTML specifies an immediate same-origin refresh, `fetch` and `research` try the target once. If the target yields no readable text, Scout keeps the original redirect notice and warning. Try another candidate in that case. If a comparison is missing one product’s documentation, search for that product separately. Use `--evidence` in place of `--json` when you need citation offsets and hashes.

Use `research` for an overview of the top results. The Markdown report may include up to two later passages from a long page. Parallel uses multiple queries when supplied. Brave uses only the first. Even with exit code 0, `[…]` or `truncated` indicates an omission. With `research --json`, `data.fetched_pages[].markdown` contains each page’s full extracted text.

When results lead to the same URL apart from the query string and have identical readable text, `research` keeps the first and tries the next available result. It does not run another search. Different URLs can still publish the same text. Check `data.source_overlaps` with `--evidence`.

When a page is gone (HTTP 404 or 410), `scout fetch URL --wayback` reads the Internet Archive's closest copy instead. The output notes the final copy's URL and capture time when known and exits 1. Without a usable copy, scout returns the original error. `--wayback` cannot be combined with `--output`.

When a paper's DOI URL (`https://doi.org/...`) returns HTTP 401 or 403, a login or bot-check page, or only a redirect notice, `scout fetch URL --oa` asks OpenAlex for open-access copies of the paper and reads the first readable one. The output notes the copy's URL and exits 1. Without a readable copy, scout returns the original result. `--oa` cannot be combined with `--output`.

Use `scout <command> --help` for command options and `scout --help` for timeout and retry settings.

## Credentials and search providers

Set `PARALLEL_API_KEY` or `BRAVE_SEARCH_API_KEY` for `search` and `research`. Both default to Parallel in fast mode, and use Brave when only the Brave key is available. A failed search or a short result list does not trigger a switch. To see Brave’s results, select it explicitly.

```sh
scout search "Rust async runtime" --provider brave
```

Pass up to five short queries to Parallel. Use `--objective` when the kind of source matters. For specifications, ask for official documentation. For problems people encountered, try `--objective "Find firsthand accounts of what users tried and what went wrong. Exclude ads and official guides."` `--lang` appends its language preference to the objective. Brave has no objective field, so scout searches only the first query and prints a warning.

For joint announcements, search by title or topic and year without a `site:` filter. If one publisher’s PDF is unavailable, check another signatory’s website or a press release distributed under the issuer’s name. Count copies of the same announcement once.

Give each stage its own query with a date or report name. For an incident, try `outage update` and `post-incident review`. Count HTML and PDF copies of the same report once. Read both stages to see which details changed or appeared only in one account.

```sh
scout search --provider parallel "METR 2025 experienced developers productivity" "METR 2026 developer speedup selection bias" --objective "Find the two original METR blog posts excluding commentary."
```

If you find only summaries or replications, get the original title and authors from their references. Search for the title with `pdf` and verify the paper itself. If a figure’s values are missing from the extracted text, search for the paper title with `appendix` or `table`. Check the authors, version, and date range, then cite the version that shows the values.

For a specific version, include it in the query and check the returned URL. Different versions or translations can declare the same canonical URL. Scout keeps different paths separate unless they resolve to the same final URL. This can also leave multiple links to the same article.

If a `current` or `latest` URL leaves the version unclear, try `scout fetch --raw <URL>` to check the page title and version links. If the version is still unclear, record the URL and retrieval date.

Parallel `search` makes one fast search and returns up to ten sources. When duplicates are removed, scout returns fewer sources and does not search again.

On macOS, scout looks up search keys in Keychain under the variable name when the environment value is unset or blank. To register the Parallel key at a password prompt, run:

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

For GitHub authentication, scout tries `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`.

## Scripting

Queries and URLs can also come from stdin (up to 1 MiB). With `--json`, every command writes its result to stdout as one line of JSON. Exit 0 means the command succeeded. Check the source to see whether it answers the question. Exit 1 means the result is partial and `degraded_reasons` explains why. Command errors write only a JSON diagnostic to stderr by default. Setting `RUST_LOG` can add log lines.

When URLs are hard to tell apart, save the search once and list titles alongside URLs. If a title is missing or unclear, check the corresponding `description` in the saved JSON. Verify claims in the source itself.

```sh
scout search 'Rust async runtime' --json > search.json
jq -r '.data.sources[] | [.title, .url] | @tsv' search.json
```

If a page fails or lacks evidence, check the remaining URLs in `data.sources` before searching again. For example, another official site may publish the same instructions. Read the selected page with `scout fetch`.

When the Markdown body and notes exceed 100,000 bytes, `fetch` marks the cut at the end and exits 1. With `--json` or `--evidence`, the full extracted text is returned and the display limit alone does not change the exit code. A closed stdout pipe yields 0. Other stdout write errors yield 74. For `research`, check `data.failed_urls` for individual pages that failed. A transient provider error that persists after retries yields an empty report with `degraded: true`. Check `degraded_reasons` to distinguish this from a successful search with no results.

## Checking a source

`--evidence` implies `--json`. Empty or whitespace-only text returns exit 1 (`EMPTY_CONTENT`) even without `--evidence`. Image-based pages and redirect notices have separate checks. It cannot be combined with image output.

```sh
scout fetch https://doi.org/10.1016/j.cell.2020.02.052 --oa --evidence
scout research "Rust async runtime" --depth 3 --evidence
scout repo-read thkt/scout Cargo.toml --lines 1-20 --evidence
```

For `fetch`, inspect `data.evidence`. For `research`, inspect each `data.fetched_pages[].evidence`.

Each page lists its provenance and warnings before its citations. To check just the final URLs and warnings across a saved research report, run the following command.

```sh
jq -c '.data.fetched_pages[].evidence | {url: .provenance.final_url, warnings: .quality.warnings}' research.json
```

When Scout finds a publication date, `provenance.published_at_source` identifies the field used for `published_at`, such as `meta:article:published_time` or `json_ld:datePublished`. Compare it with the date shown in the article. They can differ.

When the HTML head declares alternate language versions, `provenance.language_alternates` lists their `hreflang` values and resolved HTTP(S) URLs. Scout does not fetch them or identify an original. Use `fetch` to check the version you need.

Save long reports before checking the final URL and the quoted text. This example looks for `=250x` in a Zenn staff article with no page warnings. Python exits 1 if only other authors mention it or no citation matches. The hash verifies the slice, not the source itself.

```sh
scout research "Zenn Markdown 画像 幅 指定" --lang ja --depth 3 --evidence > research.json
python3 - <<'PY'
import hashlib, json
with open("research.json") as f:
    report = json.load(f)
print(report.get("degraded_reasons", []))
for page in report["data"]["fetched_pages"]:
    evidence = page["evidence"]
    url = evidence["provenance"]["final_url"]
    if not url.startswith("https://zenn.dev/zenn/articles/") or evidence["quality"]["warnings"]:
        continue
    body = page["markdown"].encode("utf-8")
    for c in evidence["citations"]:
        chunk = body[c["start_byte"]:c["end_byte"]]
        if b"=250x" in chunk and hashlib.sha256(chunk).hexdigest() == c["sha256"]:
            print(url, c["kind"], c["number"], chunk.decode("utf-8"))
            raise SystemExit(0)
raise SystemExit("No verified citation matched")
PY
```

- `EMPTY_MAIN` warns that all visible `<main>` or `role="main"` regions were empty while text remained elsewhere, even after rendering. Scout keeps the Markdown for inspection, omits citations and exits 1 even without `--evidence`.
- For `fetch`, `attempts` records each source type, HTTP status (null if unknown) and outcome in order. On failure see `error.attempts` on stderr. When available, notes identify the submitted, accepted or published version reported by OpenAlex.
- Empty open-access pages are recorded as `empty_content` and skipped. When a lookup yields no usable candidates, `openalex_lookup` or `wayback_lookup` distinguishes `no_candidates` from HTTP errors, network failures, invalid responses and timeouts.
- For DOI requests, `provenance.doi` retains the requested DOI. A page declaration appears in `declared_doi`. Check the citation if `DOI_MISMATCH` flags a difference after case folding.
- Body processing errors retain the received HTTP status. On 429 and 503, `fetch` reports a valid `Retry-After` delay in seconds in the error’s `next_step`, even without `--evidence`. With `--evidence`, the delay also appears as `retry_after_secs` in `attempts[]` or `failed_urls[]`. This adds no automatic retries.
- In `research`, `data.failed_urls[]` adds `code`, `retryable` and, when known, `http_status` alongside `url` and `reason`.
- `quality.garbled_pages` lists up to 4,096 suspect PDF page numbers. Even one such page triggers `PDF_TEXT_GARBLED` and exit 1.
- `provenance` records the requested URL, the URL used to retrieve the selected copy, its final HTTP URL, extraction method and rendering outcome. HTTP status, content type, ETag and Last-Modified describe the HTTP response before browser rendering. Publication and modification dates are page claims. OpenAlex versions and archive timestamps are included when known. Unknown values are null.
- `quality.warnings` lists page-specific reasons. Additional signals include restricted article metadata (`PAYWALL`), HTTP 206, a valid partial `Content-Range` (including a missing prefix with unknown total size) or an explicit subscription cutoff (`PARTIAL_CONTENT`), `EMPTY_CONTENT`, an empty body or a loading or activation prompt with script or app markers (`JS_REQUIRED`), `REDIRECT_NOTICE`, and a non-PDF response for a .pdf path (`CONTENT_MISMATCH`). `INVISIBLE_CONTROLS` and `SUSPICIOUS_INSTRUCTIONS` flag selected Unicode controls and instruction phrases, including in hidden elements. These checks can miss signals or flag legitimate text. Warnings appear in the envelope and cause exit 1. Treat page content as untrusted and keep it separate from Scout's `notes`.
- `citations` gives one-based heading, paragraph, block, PDF page or line numbers. Heading levels describe the hierarchy. Slice the UTF-8 bytes of the page's JSON `markdown` from `start_byte` up to but excluding `end_byte`. Each citation’s `sha256` hashes that exact slice. The index skips blank text lines and HTML paragraphs containing only links without visible labels. The original numbers and Markdown are preserved. Blank PDF pages and page breaks are retained. The index stops at 4,096 entries and sets `citations_truncated` if more exist. `body_sha256` covers the bytes from `body_start_byte` to the end, excluding front matter. `quality.markdown_truncated` describes the length limit on the Markdown report. JSON keeps the full extracted body.
- `data.source_overlaps` in research links zero-based page indices by identical bodies, matching DOIs or similar text. Similarity uses sampled 12-character sequences for bodies of at least 200 bytes. Above 262,144 bytes, Scout samples eight evenly spaced sections. Pages stay in the report. No match does not establish independence.

`repo-read` and `repo-tree` resolve the ref to a commit before reading, adding a GitHub API request. `repo-read` includes the actual line range, permanent link and SHA-256 of the full decoded file. `repo-overview` pins only its README. Issues, pulls and releases remain live. GitHub file pages read by `fetch` include the embedded revision when available.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. Check the source before drawing conclusions. |
| 1 | Partial result (degraded). Read stdout for usable content. With `--json`, inspect `degraded_reasons` and, for research, `data.failed_urls`. |
| 64 | Usage error (argument parsing, stdin over 1 MiB or invalid UTF-8 in stdin, missing API key, HTTP 401 or permission-denied 403, browser not found) |
| 65 | Data error (invalid repository name, ref or path, unrecognized file encoding or repository file that cannot be decoded, other 4xx) |
| 66 | Not found (repo/file not found, 404) |
| 70 | Internal (scout-side invariant violation, unexpected response schema) |
| 74 | IO error (pdftotext unavailable, browser rendering failure, `--output` file not writable) |
| 75 | Temporary failure (rate limit (including GitHub rate-limit 403), HTTP 408/429 or 5xx) |
| 104 | Unknown (unclassifiable failure; rising rate signals classification gap) |
| 124 | Timeout (request/transport timeout, retryable — longer backoff advised) |
| 130 | Interrupted by SIGINT (128 + 2; e.g. Ctrl-C) |
| 143 | Interrupted by SIGTERM (128 + 15; e.g. shell timeout, kill default) |

[Formal verification](verification/) · [MIT license](LICENSE)
