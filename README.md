**English** | [日本語](README.ja.md)

# scout

Web research and GitHub exploration — for humans and AI agents alike. Read the sources, not a summary of the sources.

## The problem

You need to research how Next.js App Router handles authentication.

**Without scout:**

```
curl https://nextjs.org/docs/.../authentication | # wall of HTML
gh api /repos/vercel/next.js/... | # raw JSON
```

Multiple tools, multiple formats, lots of noise.

**With scout:**

```sh
scout search "Next.js App Router authentication"

  https://nextjs.org/docs/.../authentication
  https://authjs.dev/getting-started/installation
  ...
```

```sh
scout research "Next.js App Router authentication best practices" --depth 5

  # Research: Next.js App Router authentication best practices

  ## Fetched Pages
  ### https://nextjs.org/docs/.../authentication
  (actual page content as Markdown — not a summary)

  ### https://authjs.dev/getting-started/installation
  (actual page content as Markdown)

  ...3 more pages...

  ## Sources
  - [Next.js Authentication](https://nextjs.org/docs/...)
  - [Auth.js](https://authjs.dev/...)
```

`search` returns source URLs from Parallel Search or Brave Search. `research` fetches the top N pages as Markdown so you can read the primary sources.

## When to use scout (and when not to)

**Use scout when:**

- You need to investigate a topic across multiple sources — `research` does the search → fetch → compile loop for you
- You want full page content, not an LLM summary — `fetch` returns raw Markdown
- You need to explore a remote GitHub repo without cloning — `repo-tree`, `repo-read`, `repo-overview`

**Use existing tools when:**

- A quick `curl` is enough — scout adds Readability extraction and SSRF protection on top
- The file is already on disk — no network needed
- You need complex browser interactions — scout handles JS rendering for SPAs but not login flows or dynamic interactions

## Setup

### Install

```sh
brew install thkt/tap/scout
```

Or build from source (requires the Rust version named by `rust-version` in `Cargo.toml`):

```sh
cargo install --path .
```

Pre-built binaries in [Releases](https://github.com/thkt/scout/releases) — macOS (Apple Silicon / Intel), Linux (x86_64 / ARM64).

### Environment

Configure an API key for each search provider you want to use. One key is enough for both `search` and `research`.

```sh
export PARALLEL_API_KEY="..."       # Parallel Search, fast mode
export BRAVE_SEARCH_API_KEY="..."   # Brave Search
export GITHUB_TOKEN="..."           # Optional: 5,000 req/hour vs 60/hour unauthenticated
export SLACK_TOKEN="..."            # Optional: required for `fetch` on Slack permalinks (User OAuth token, xoxp-…)
```

`GITHUB_TOKEN` / `GH_TOKEN` / `gh auth token` are all supported, in that order.

On macOS, scout looks up each search key and `SLACK_TOKEN` in the Keychain when its environment variable is unset, empty, or contains only whitespace. The service name must match the variable name. This also works for GUI apps that do not read your shell configuration. Register the credentials you use. A final `-w` prompts for the secret, and `-U` updates an existing item.

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
security add-generic-password -s BRAVE_SEARCH_API_KEY -a "$USER" -U -w
security add-generic-password -s SLACK_TOKEN -a "$USER" -U -w
```

Set `SCOUT_NO_KEYCHAIN=1` to skip the Keychain lookup.

### Tuning

Override the built-in timeouts and retry budget. Invalid values fail with exit 64 (usage error) before any request is made.

A budget starts counting as soon as scout knows which budget applies. It covers reading stdin, argument validation, the credential lookup (environment variable, Keychain, `gh auth token`), and every network request. For `search`, `research`, and `repo-*` that is the start of the command. `fetch` picks the Slack or the page budget from the URL, so its budget starts right after the URL is read, and only the separate 30-second stdin limit caps the wait for stdin. When a budget runs out, the command exits 124. If `repo-read` has already received a 404 for the requested file and the budget expires while it looks for alternative paths, it exits 66 with no suggestions.

| Env var                       | Default | Range | Effect                                                                                |
| ----------------------------- | ------- | ----- | ------------------------------------------------------------------------------------- |
| `SCOUT_FETCH_TIMEOUT_SECS`    | 95      | 1–600 | Per-URL wall-clock budget for `fetch`                                                 |
| `SCOUT_SEARCH_TIMEOUT_SECS`   | 45      | 1–600 | Wall-clock budget for `search`                                                        |
| `SCOUT_RESEARCH_TIMEOUT_SECS` | 45      | 1–600 | Wall-clock budget for `research`                                                      |
| `SCOUT_SLACK_TIMEOUT_SECS`    | 60      | 1–600 | Wall-clock budget for Slack permalink `fetch`                                         |
| `SCOUT_GITHUB_TIMEOUT_SECS`   | 180     | 1–600 | Wall-clock budget per `repo-tree` / `repo-read` / `repo-overview` command             |
| `SCOUT_MAX_RETRIES`           | 2       | 0–10  | Retries on transient API failures, on top of the initial attempt (`0` disables retry) |

### Optional: JS rendering (for SPAs)

`fetch` auto-detects JS-dependent pages (React, Next.js, Vue, Nuxt) and falls back to headless Chrome via CDP. Chrome or Chromium must be installed locally; without it, auto-detected pages fall back to the original HTML and `--js` returns an error.

Prebuilt binaries (Homebrew, GitHub Releases) ship with the `js-rendering` feature enabled. Source builds enable it per-install:

```sh
cargo install --path . --features js-rendering
```

On fetch timeout (exit 124) or handled SIGINT/SIGTERM (130/143), scout cleans up
its browser process group and temporary profile. Signals allow up to 7 seconds
for graceful drain; if the fetch future is dropped, cleanup sends SIGKILL to the
owned group without waiting for another async task. This does not cover killing
scout with SIGKILL or browser processes that leave the owned process group.
OS signal/profile deletion errors and uninterruptible kernel waits can prevent
cleanup from completing.

### Claude Code integration

Add to your project's `CLAUDE.md`:

```markdown
## Tools

- `scout search "query"` — web search (one source URL per line)
- `scout fetch URL` — web page to clean Markdown
- `scout research "query" --depth N` — multi-source deep research
- `scout repo-tree owner/repo` — list files in a GitHub repo
- `scout repo-read owner/repo path` — read a file from a GitHub repo
- `scout repo-overview owner/repo` — repository overview
```

scout is a CLI, so no MCP configuration is needed.

## Commands

All commands accept the query/URL/repo as a positional argument, piped stdin, or `-` to read stdin interactively (e.g., `echo "query" | scout search`, `scout search -`).

Stdin is limited to 1 MiB (1,048,576 bytes), measured before trimming whitespace. Larger input is rejected with an input error before the command's main processing begins.

Add `--json` to any command for a one-line JSON envelope instead of Markdown — useful for `jq` pipelines and feeding structured data back to AI agents. Successful output goes to stdout; errors emit a JSON envelope on stderr.

Use `scout --version` (or `-V`) to print the version and `scout --help` / `scout <command> --help` for built-in help.

### `scout search` — Web search returning source URLs

Returns one URL per line on stdout. Both `search` and `research` use Parallel in `fast` mode when its key is available, or Brave when only the Brave key is available. An explicit `--provider parallel` or `--provider brave` requires the selected provider’s key. Missing credentials produce a usage error (exit 64).

If the search key lookup in Keychain fails or times out, scout stops before sending the query. Both search providers follow HTTP redirects only within the original origin (scheme, hostname, and port).

Each invocation queries one provider, including when the search fails or finds few or zero results. To get another set of results, run the query again with the other provider. Both commands discard URLs containing a carriage return or line feed and preserve the order of the remaining results.

```sh
scout search "Next.js server actions security"

  https://nextjs.org/docs/...
  https://...
```

```sh
scout search "StrykerJS bun test runner support"
scout search "StrykerJS bun test runner support" --provider brave
scout search "Rust async runtime" | head -3 | xargs -I _ scout fetch _
```

| Flag         | Description                                                                                               |
| ------------ | --------------------------------------------------------------------------------------------------------- |
| `--provider` | `parallel` or `brave`. Omit to select by available key. |
| `-l, --lang` | `ja` or `en` adds a language preference to Parallel’s `objective` or sets Brave’s `search_lang`. The default `auto` sends no preference. |

With `--json`, `data = {query, sources}` and each source has `{url, title, description}`. The description contains Parallel’s excerpts joined with a blank line or Brave’s snippet. An empty result set produces `sources: []`.

### `scout research` — Multi-source deep research

Fetches the top N pages from the selected provider’s results and compiles their content, source URLs, and any fetch failures into a report.

Each page body in the Markdown report is limited to 4,500 bytes, cut at a UTF-8/line boundary where possible, with a `(truncated: showing … / … bytes)` note. An open code fence is closed after YAML marker neutralization so the next page, Failed URLs, and Sources remain separate sections.

```sh
scout research "Rust async runtime comparison" --depth 5
scout research "Rust async runtime comparison" --depth 5 --provider brave
```

| Flag          | Description                                                     |
| ------------- | --------------------------------------------------------------- |
| `-d, --depth` | Pages to fetch (1–10, default 3)                                |
| `--provider`  | `parallel` or `brave`. Uses the same key selection as `search` when omitted. |
| `-l, --lang`  | `ja`, `en`, or `auto` (default), as in `search`. |

JSON envelope: `data = {query, sources, fetched_pages, failed_urls}`. All array fields are `[]` when empty.

If a transient search failure such as HTTP 503 persists after retries, `research` returns an empty degraded report (exit 0). The Markdown warning names the provider. JSON includes `degraded: true`, `notes`, and either `PARALLEL_SEARCH_FAILED` or `BRAVE_SEARCH_FAILED` in `degraded_reasons`. A successful search with zero results has no search-failure warning. Authentication failures exit 64.

### `scout fetch` — Web page to Markdown

Downloads a page, extracts main content via Readability, converts to Markdown. With `js-rendering` feature, JS-dependent pages (SPAs) are automatically detected and rendered via headless Chrome (CDP). No LLM round-trip.

```sh
scout fetch https://react.dev/blog/2024/12/05/react-19
```

| Flag              | Description                                                                    |
| ----------------- | ------------------------------------------------------------------------------ |
| `--js`            | Force JS rendering via CDP (requires `js-rendering` feature + Chrome)          |
| `--raw`           | Skip Readability, convert the whole page except active HTML                    |
| `--output <path>` | Save a PNG, JPEG, GIF, or WebP response to `<path>` instead of printing a body |

Page metadata (title, author, date) is included as YAML frontmatter. The frontmatter block is always present; individual fields appear when the page provides them.

**Site search API** — When an HTML page announces a GET search endpoint with `<meta name="agent:endpoint">` and `<meta name="agent:method">`, the frontmatter carries a nested `agent:` block with `endpoint` (the template as written, `{query}` included) and `method: "GET"`. This applies to normal, `--raw`, and `--js` fetch, and `--json` carries it in `data.markdown`. The block appears only when all of these hold: both meta tags are present (names compared without ASCII case, first tag of each name in document order), the method is `GET` in any case, the endpoint is an absolute `http` or `https` URL with the same origin (scheme, host, port) as the final URL after redirects, the endpoint contains `{query}` and is at most 2,048 bytes, and the endpoint has no backslash and its authority (after `://`, up to the first `/`, `?`, or `#`) is not empty and has no `@`, `%`, tab, LF, or CR, so every URL parser reads the same host. Otherwise the block is left out and the body and other fields are unchanged. `agent:instructions` and `agent:documentation` are never output, and `research` output does not carry the block.

```yaml
---
title: "Cloudflare Docs"
agent:
  endpoint: "https://developers.cloudflare.com/.well-known/search?q={query}"
  method: "GET"
---
```

Explicit accepted non-HTML text/XML responses (`text/*` except `text/html`, `application/xml`, and `application/*+xml` except `application/xhtml+xml`) bypass HTML extraction and conversion in both normal and `--raw` fetch. The decoded body preserves tags, attributes, literal character references, code, heading-like text, and line breaks (including trailing blank lines) in Markdown and JSON (`data.markdown`), with an empty frontmatter block. Initial YAML marker neutralization applies to both formats. The existing 100,000-byte output limit and YAML marker re-neutralization after truncation apply to Markdown output only. JSON `data.markdown` contains the body before that truncation, within the existing response download limit. Explicit non-HTML responses do not trigger automatic JS rendering; `--js` still explicitly requests browser output. HTML, XHTML, and missing, empty, or unreadable Content-Type retain the HTML path. Unsupported types such as `application/json` remain rejected.

**Images** — `fetch <url> --output <path>` saves an `image/png`, `image/jpeg`, `image/gif`, or `image/webp` response to `<path>` byte for byte, so an agent can open the file as image input. A response with a missing or empty Content-Type, or with `application/octet-stream`, is saved when its first 12 bytes carry one of those four signatures, and `image/jpg` is read as `image/jpeg`. stdout carries a frontmatter block with `path`, `url`, `content_type`, and `bytes`, and no body; `--json` puts the same four fields in `data`. scout compares the leading bytes with the declared type and rejects a mismatch with exit 65 before writing. An existing file is never replaced. An existing path or missing directory exits 74 before any request. If writing or syncing fails, scout attempts to delete the partial file and exits 74. The file remains if deletion fails. The path must be valid UTF-8, and it is reported in full however long it is. An image URL without `--output`, `--output` on any other response, and `--js` on an image exit 65. `image/svg+xml` and other image types remain rejected, `research` saves no images, and the 10 MB download limit applies.

```sh
scout fetch https://example.com/logo.png --output logo.png
```

**Slack permalinks** — `fetch` detects `*.slack.com/archives/{channel}/p{ts}` URLs and routes them to the Slack Web API instead of HTML scraping. Thread parent + replies are preserved with author/timestamp metadata. Requires `SLACK_TOKEN` (User OAuth token, `xoxp-…`). Each message’s open code fence is completed before the next reply; lone CR line endings become LF and trailing tabs on closing delimiters become spaces while content tabs and CRLF are retained; reply labels escape fence characters and fold line breaks. At the 100,000-byte output cut, any added closing delimiter fits within the body budget and precedes the truncation note. A fenced block is omitted from its opening line if its opening and closing delimiters cannot fit together. Notes and degradation preambles remain additional formatting overhead. Slack YAML markers are still neutralized inside code blocks.

### `scout repo-tree` — Remote file listing

```sh
scout repo-tree denoland/deno --path cli/ --pattern "*.rs"

  denoland/deno (ref: main)
  files: 42

  cli/args.rs (38.2 KB)
  cli/build.rs (1.1 KB)
  ...
```

```sh
# Pin to a tag, branch, or commit SHA
scout repo-tree denoland/deno --ref v2.0.0 --path cli/
```

| Flag         | Description                                                    |
| ------------ | -------------------------------------------------------------- |
| `--ref`      | Branch, tag, or commit SHA                                     |
| `-p, --path` | Filter by path prefix                                          |
| `--pattern`  | Glob matched against the whole repo-relative path (`src/*.rs`) |

### `scout repo-read` — Read remote files

```sh
scout repo-read facebook/react src/ReactElement.js --lines 1-50
```

```sh
# Read a non-UTF-8 file by explicit encoding
scout repo-read owner/repo legacy.txt --encoding shift_jis
```

| Flag          | Description                                                                                                                                                                                                                                      |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `--ref`       | Branch, tag, or commit SHA                                                                                                                                                                                                                       |
| `-l, --lines` | Line range: `1-80`, `50-`, or `100` (first N lines)                                                                                                                                                                                              |
| `--encoding`  | Character encoding (e.g., `shift_jis`, `euc-jp`, `gbk`). When omitted, auto-detects UTF-8, Shift_JIS, EUC-JP, GBK, EUC-KR, and other multi-byte encodings. Single-byte encodings (windows-1252, ISO-8859-\*, etc.) require explicit `--encoding` |

When a file is not found, `error.candidates` may suggest up to three paths at OSA edit distance ≤3 (including adjacent transpositions). Hints are best-effort: the five-second budget covers tree lookup and matching. Hints are omitted if the tree has more than 4,096 entries (directories included), a target or candidate exceeds 512 Unicode characters, or matching would exceed 1,000,000 distance cells. The original not-found error (exit 66) is preserved; these limits do not restrict successful file reads.

### `scout repo-overview` — Repository at a glance

```sh
scout repo-overview denoland/deno
```

Repo metadata, README, the 5 open issues and 5 open pull requests GitHub returns first, and the 3 most recent releases. Verifies the repo exists first, then fetches the rest in parallel.

Markdown output places the README last so its contents cannot hide issue, pull request, or release headings. The README body is limited to 24,000 bytes before heading shifts, with the same UTF-8/line-boundary truncation note. After neutralizing YAML markers, scout closes any open code fence it detects.

Scout requests one page per list, with page sizes of 5 issues, 5 pull requests, and 3 releases. It removes pull requests from the issues response without fetching replacements.

All GitHub commands accept `owner/repo`, full URLs (`https://github.com/denoland/deno`), and `.git`-suffixed URLs.

## How it works

**Research** — Searches one provider, fetches up to N URLs (five at a time), and assembles the page content, failed URLs, and source list.

**Fetch** — SSRF defense-in-depth:

```
URL validation → DNS pre-check → Download (per-hop redirect SSRF check) → Post-redirect recheck → Readability → Markdown
```

Literal private/loopback IPs are rejected at URL validation and on every redirect hop, in every mode. In the default direct-connection mode, scout resolves and dials the host itself and re-checks the connect-time IP, closing the DNS-rebinding gap between the pre-check and the actual connection. When a standard proxy environment variable (`HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY`) is set, scout instead routes fetches through that proxy: it keeps rejecting literal private/loopback targets on every hop but skips its own DNS resolution and delegates name-resolution defenses (DNS rebinding included) to the proxy's egress control. Credentials are redacted from errors. See Limitations for size caps.

**Search** — Parallel sends `POST /v1/search` with `x-api-key`, the original query in `search_queries`, and `mode: "fast"`. Brave sends `GET /res/v1/web/search` with `X-Subscription-Token` and the original query in `q`. Both return ranked source records.

**GitHub** — Git Trees API for full-tree retrieval with client-side glob filtering. Contents API with blob fallback for large files.

## Architecture

```
src/
├── main.rs              Binary entry point (calls lib.rs)
├── lib.rs               Entry point for running the CLI
├── cli.rs               CLI definition (clap)
├── tools/               Command handlers, params, error types
├── search.rs            Search provider and language options
├── search/engine.rs     Research engine (search results, fetching, report)
├── parallel.rs          Parallel Search API client and response types
├── fetch/
│   ├── extractor.rs     Readability article extraction
│   ├── converter.rs     HTML → Markdown conversion
│   └── ssrf.rs          SSRF defense (URL validation, DNS pre-check)
├── brave/               Brave Search API client and response types
├── github/              GitHub API client (lazy-init), tree filtering, formatting
├── slack/               Slack message fetching (thread, reply permalink)
├── envelope.rs          JSON output envelope
├── markdown.rs          Markdown utilities (heading shift, truncation, escaping)
├── retry.rs             Retry with backoff (transient error, rate limit)
└── redacted.rs          Secret-safe wrapper for tokens
```

Single binary, zero runtime dependencies.

## Exit codes

Following [`sysexits.h`](https://man.openbsd.org/sysexits), with GNU coreutils `timeout` (124), an extension code (104) for unclassifiable failures, and the POSIX signal convention (128 + signal number) for interruption:

| Code | Meaning                                                                  |
| ---- | ------------------------------------------------------------------------ |
| 0    | Success                                                                  |
| 64   | Usage error (argument parsing, stdin over 1 MiB or invalid UTF-8 in stdin, missing API key, HTTP 401/403, browser not found) |
| 65   | Data error (invalid repository name, ref or path, non-UTF-8 repository file, other 4xx) |
| 66   | Not found (repo/file not found, 404)                                     |
| 70   | Internal (scout-side invariant violation, unexpected response schema)    |
| 74   | IO error (browser rendering failure, `--output` file not writable)       |
| 75   | Temporary failure (rate limit, 5xx, retryable — short backoff)           |
| 104  | Unknown (unclassifiable failure; rising rate signals classification gap) |
| 124  | Timeout (request/transport timeout, retryable — longer backoff advised)  |
| 130  | Interrupted by SIGINT (128 + 2; e.g. Ctrl-C)                             |
| 143  | Interrupted by SIGTERM (128 + 15; e.g. shell timeout, kill default)      |

## Migration to v2

scout v2.0.0 switches the search backend from Gemini Grounding to Brave Search API. The change is breaking: env var, output format, and JSON schema all changed.

**Env var**

```diff
-export GEMINI_API_KEY="..."
+export BRAVE_SEARCH_API_KEY="..."   # Get one at https://api-dashboard.search.brave.com/
```

In v2.0.0, both commands required `BRAVE_SEARCH_API_KEY`. Current versions also accept `PARALLEL_API_KEY` (see [Environment](#environment)).

**`scout search` output**

v1 returned a Gemini-synthesized answer plus a `**Sources:**` markdown list. v2 returns plain URLs — one per line, no decoration:

```diff
- Claude, developed by Anthropic, offers robust capabilities...
- ---
- **Sources:**
- - [Claude Code](https://vertexaisearch.cloud.google.com/grounding-api-redirect/...)
+ https://www.anthropic.com/claude-code
+ https://docs.anthropic.com/...
```

Sources are now the actual destination URLs (not Google redirect URLs).

**`scout research` output**

The `## Search Result` section (which carried the Gemini-generated answer) is removed. The report keeps `## Fetched Pages` (page content), `## Sources` (URL list), and `## Failed URLs` (shown only when a source could not be fetched).

For current provider-specific warnings and degraded reports, see [scout research](#scout-research--multi-source-deep-research).

**`--json` schema**

- `data.answer` is gone (v1 carried the Gemini answer)
- v2.0.0 added `description` (the Brave snippet) to each `{url, title}` source record
- `data.fetched_pages` and `data.failed_urls` (research only) are unchanged in shape; both default to `[]` (never `null`) when empty

**Removed**

- v2.0.0 removed `Lang::apply_to_query` and stopped appending `(日本語で回答)` / `(answer in English)` to the query. Brave uses `search_lang` for this setting.
- Bilingual expansion for `--lang auto`: scout no longer issues a second English-only query for Japanese inputs. If you need both, call `scout` twice from the caller side

## Limitations

| Limitation                  | Details                                                                                                                                   |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Search API key needed | Configure `PARALLEL_API_KEY` or `BRAVE_SEARCH_API_KEY` for `search` and `research`. |
| JS rendering needs Chrome   | `fetch` auto-detects SPAs. With `--features js-rendering`, falls back to headless Chrome (CDP) for JS rendering. Requires Chrome/Chromium |
| GitHub rate limits          | Unauthenticated: 60/hour. With token: 5,000/hour. `repo-overview` uses 5 requests on the normal path, including metadata (6 with a README blob). Retries add requests                                              |
| Fetch size cap              | 10 MB download limit (response body), 100 KB output cap (markdown after extraction)                                                       |

## License

MIT
