**English** | [日本語](README.ja.md)

# scout

A CLI for reading web pages and exploring GitHub repositories. Search returns source URLs. Pages and research reports are available as Markdown.

## Install

Install with Homebrew and read a file from a public repository. This example works without an API key.

```sh
brew install thkt/tap/scout
scout repo-read thkt/scout Cargo.toml --lines 1-20
```

Prebuilt macOS and Linux binaries are available from [Releases](https://github.com/thkt/scout/releases). To build from source, run `cargo install --path .` in the repository root. Add `--features js-rendering` to render JavaScript with Lightpanda. Prebuilt binaries include this feature.

Install [Lightpanda 1.0.6](https://github.com/lightpanda-io/browser/releases/tag/1.0.6) separately and put the executable on your `PATH` as `lightpanda`. Then run `scout fetch --js URL`. To use an executable in another location, set `SCOUT_LIGHTPANDA` to its path.

To read text from PDFs with `fetch` or `research`, install Poppler (`brew install poppler` on macOS or `apt install poppler-utils` on Debian/Ubuntu). Image-only PDFs require OCR.

## Commands

| Command | Purpose | Example |
| --- | --- | --- |
| `search` | List source URLs | `scout search "Rust async runtime"` |
| `fetch` | Read a web page | `scout fetch https://doc.rust-lang.org/book/` |
| `research` | Fetch the top results into one report | `scout research "Rust async runtime" --depth 3` |
| `repo-tree` | List matching files | `scout repo-tree thkt/scout --pattern "*.rs"` |
| `repo-read` | Read a file or line range | `scout repo-read thkt/scout README.md --lines 1-10` |
| `repo-overview` | Show metadata, issues, PRs, releases and README | `scout repo-overview thkt/scout` |

Use `scout <command> --help` for command options and `scout --help` for timeout and retry settings.

Use Slack MCP to read Slack threads.

## Credentials and search providers

Set `PARALLEL_API_KEY` or `BRAVE_SEARCH_API_KEY` for `search` and `research`. Both default to Parallel in fast mode, and use Brave when only the Brave key is available. A failed search or a short result list does not trigger a switch. To see Brave’s results, select it explicitly.

```sh
scout search "Rust async runtime" --provider brave
```

To steer Parallel toward the pages you need, state the goal in `--objective` and pass up to five short keyword queries. Name what to avoid in the objective too, such as tutorials or getting-started pages. `--lang` appends its language preference to the objective. Brave has no objective field, so scout searches only the first query and prints a warning.

```sh
scout search "tokio cancel safety" "select macro cancel" --objective "Official docs or maintainer posts on which tokio futures are cancel-safe, not beginner tutorials"
```

Parallel `search` makes one fast search and returns up to ten sources. When duplicates are removed, scout returns fewer sources and does not search again.

When results from the same site share a title or differ only in the query string, scout requests the candidate pages directly. Matching canonical links or final URLs confirm a duplicate for those pairs. A page without a canonical link uses its `og:url` in place of one when that URL has the final URL’s origin and path. Only the query string may differ. Scout also checks same-site results with the same final path segment (slug). For slug-only pairs, both canonical links must point to the same URL on that site and retain the slug, or one result must resolve to the other result’s URL. The first result keeps its rank, and inconclusive checks leave both URLs in the list. These checks make no additional search-provider requests. `research` uses the same HTML it downloads for the report.

On macOS, scout looks up search keys in Keychain under the variable name when the environment value is unset or blank. To register the Parallel key at a password prompt, run:

```sh
security add-generic-password -s PARALLEL_API_KEY -a "$USER" -U -w
```

For GitHub authentication, scout tries `GITHUB_TOKEN`, `GH_TOKEN`, then `gh auth token`.

## Scripting

Queries and URLs can also come from stdin (up to 1 MiB). With `--json`, every command writes its result to stdout as one line of JSON. Exit 0 means the result is complete. Exit 1 means the result is partial and `degraded_reasons` explains why. Command errors produce a JSON diagnostic on stderr.

```sh
scout search 'Rust async runtime' --json | jq -r '.data.sources[].url'
```

Markdown output uses the same exit codes. A closed stdout pipe yields 0. Other stdout write errors yield 74. For `research`, check `data.failed_urls` for individual pages that failed. A transient provider error that persists after retries yields an empty report with `degraded: true`. Check `degraded_reasons` to distinguish this from a successful search with no results.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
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

[CLI contracts and verification scope](verification/Contracts.md) · [MIT license](LICENSE)
