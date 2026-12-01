# Observable CLI contracts

The scope is the six variants in `src/tools/params.rs`, from argument resolution through stdout, stderr, exit status, and file creation. The table names the implementation and the strongest evidence available for each route. The theorems in [Contracts.lean](Contracts.lean) describe local decisions with supplied inputs. Rust tests run the implementation. Neither establishes that an upstream service returns truthful or complete data.

| Route and modules | Observable contract | Evidence and boundary |
| --- | --- | --- |
| search · brave, tools/query | The Markdown payload joins source URLs in response order. JSON retains each source record. | `search_lines_roundtrip` recovers the same nonempty list, including duplicates, when every URL is LF-free. The theorem precedes stdout framing. `search_returns_plain_url_list_and_exact_source_data` runs the handler. Embedded LF violates one physical line per result ([#642](https://github.com/thkt/scout/issues/642)). |
| research · search/engine, tools/query | Fetch at most the requested prefix, partition outcomes by success, and retain rank within both groups. Distinguish lookup failure from zero results. | `research_selection`, `research_accounts_for_each`, `research_dispatch`. The concurrency tests exercise five active requests, refill, and out-of-order completion. The model assumes each selected request produces an outcome. |
| fetch · fetch/download, extractor, converter, charset, body_limit | Enforce the byte cap before appending, render at most once, and report fallback or uncertain decoding. Plain text keeps literal heading syntax. | `complete_body_or_reject`, `at_most_one_render`, the fetch media-type integration tests and query tests. Readability, decoding quality and HTML-to-Markdown equivalence are outside these proofs. |
| fetch --output · tools/save | A successful save creates a new file with the received image bytes. An existing file survives. Cancellation observed before the save prevents creation. | `saved_verbatim_iff`, `existing_file_preserved`, `interrupted_image_fetch_writes_no_file`. The file model assumes a single writer. A failed cleanup can leave a partial file. |
| fetch (Slack) · slack/url, client, mention, format | Page continuation requires more results, a cursor and remaining budget. Cap the rendered thread, flag omissions, and resolve names when available. | `page_continues_iff`, `slack_closed_body_fits`, Slack HTTP and format tests. No proof of API pagination completeness or name resolution. |
| repo-tree · github/helpers, format, tools/repo | Emit precisely matching blobs from the returned tree in input order and report GitHub's truncation flag. | `tree_selection`, `tree_filters` and tree formatting tests. Predicate truth, the completeness of the remote tree and glob library semantics are inputs. |
| repo-read · github/encoding, helpers, tools/repo, typo | Return the selected inclusive line interval, with its encoding label. A failed optional spelling lookup leaves the primary not-found error intact. | `repo_line_at`, `repo_window_count`, `repo_decode_agrees`, `dp_budget`. Handler tests cover missing files and bounded hints. Decoding a source to its author's intended text is outside the model. |
| repo-overview · github/format, tools/repo | Required metadata failure stops the command. Optional failures produce paired notes and reasons. Nest README headings and preserve code during the heading edit. Emit the README last. | `failed_sections`, `notes_and_reasons`, `heading_gap_preserved`; request-flow and overview formatting tests. The heading proof assumes parser-supplied disjoint edit ranges. Markdown parser tests check that the three list headings survive a truncated README comment, CR-only fence lines, and a tab after a closing fence ([#641](https://github.com/thkt/scout/issues/641)). |

## Shared modules and remaining boundaries

| Modules | Checked behavior | Boundary |
| --- | --- | --- |
| main, lib, cli, envelope, signals, tools/input, errors, config, builder | One stdin consumer; stdin over 1 MiB is rejected before command processing; interrupt notification stays set; exit classification, JSON envelopes and stdout framing have Rust tests. | `stdin_bound`, `sticky_interrupt`, `transport_exit_contract`. Rust stdin boundary tests check full input at 1 MiB, rejection above it with at most one probe byte, and stopping before search processing ([#614](https://github.com/thkt/scout/issues/614)); `stdin_bound` only models consumer count. Clap, OS signals, write failures and process scheduling have no end-to-end proof. |
| classify, retry, clock, secret_source, redacted | Retry only eligible outcomes with remaining budget; credential resolution obeys environment precedence. | `retry_reaches`, `retry_budget`, `expired_hint`; secret-source tests use injected commands and clocks. No live credential-store or wall-clock guarantee. |
| fetch/ssrf, cdp, agent_search, rendering_heuristics | Direct and proxy egress have different resolution boundaries. The browser path bounds pending checks and uses loader/frame events. | `pending_checks`, `dial_budget`, `loader_matches` and loopback/browser fixtures. These local properties do not certify network isolation, remote hosts or browser behavior. |
| markdown, yaml, fetch/converter/html | Copy gaps between heading edits, bound marker repair, and preserve parser byte offsets across line-ending normalization. | `heading_gap_preserved`, `closes_fence_iff`, `yaml_suffix_fits`, `prefix_offsets_preserved`. HTML conversion, YAML neutralization and final Markdown reparsing have fixture coverage, not a grammar-wide equivalence proof. |

## Heading and fence transitions

| Input seen by the heading editor | Result |
| --- | --- |
| Closed leading frontmatter, code, or a nested block | Copy the original bytes. |
| Top-level ATX heading | Replace the opening hash run; cap the result at six. |
| Top-level Setext heading with soft line breaks | Emit one ATX heading and fold the title lines. Escape a literal trailing hash run that would become a closing delimiter. |
| Setext heading with an explicit hard break | Preserve its source. For example, `a␠␠\nb\n---` keeps level two even with an offset of two. A single ATX line cannot encode that break using its original Markdown spelling. |

The parser supplies heading ranges. The conservative YAML scan has a separate purpose and accepts additional apparent openers. Once open, a fence closes only on up to three leading ASCII spaces, the opening marker repeated at least its original width, and optional trailing spaces, tabs or CR. A shorter run, a different marker, or trailing text keeps it open. The Lean close theorem starts after whitespace separation; Rust regression cases cover the separation itself.
