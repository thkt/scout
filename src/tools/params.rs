use crate::fetch::PdfPages;
use clap::{Args, Subcommand};

use crate::search::{Lang, Provider};

pub(super) const QUERY: &str = "QUERY";
pub(super) const URL: &str = "URL";
const OWNER_REPO: &str = "OWNER/REPO";
pub(super) const FILE_PATH: &str = "FILE_PATH";

macro_rules! command_help {
    (search) => {
        "  PARALLEL_API_KEY      Preferred for search (fast mode).
  BRAVE_SEARCH_API_KEY  Used when only Brave is configured or explicitly selected.
  macOS also reads the Keychain item named after each key."
    };
    (results) => {
        "For joint announcements, search the title or topic and year without a site: filter.
Check another signatory's site or a press release issued by the same organization.

Results:
  Parallel returns up to 10 sources from one search, and removing duplicates
  can leave fewer. Same-site results that share a title, differ only in the
  query string, or end in the same path segment are fetched to compare their
  canonical links and final URLs. A page without a canonical link uses its
  og:url when that URL has the final URL's origin and path; only the query
  string may differ.
  A shared canonical alone can merge query variants of the same path. Different
  paths require a shared final URL. The higher-ranked result stays.
  Printed URLs drop tracking parameters (utm_*, gclid, fbclid,
  msclkid, sc_channel, trk). On anthropic.com they also drop spm, and on
  aws.amazon.com nc1, nc2, hp and sc_*."
    };
    (github) => {
        "  GITHUB_TOKEN  Optional. Increases rate limit and enables private repos."
    };
    ($env:ident, $examples:literal) => {
        concat!(
            "Examples:\n",
            $examples,
            "\n\nEnvironment:\n",
            command_help!($env)
        )
    };
    ($env:ident, $examples:literal, $extra:ident) => {
        concat!(
            command_help!($env, $examples),
            "\n\n",
            command_help!($extra)
        )
    };
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Check optional tools and credential environment variables offline
    #[command(after_help = "Examples:\n  scout doctor\n  scout doctor --json")]
    Doctor,
    #[command(about = "List candidate URLs. Use scout fetch to read the sources you choose")]
    #[command(after_help = command_help!(search,
"  scout search \"Rust async patterns\"
  scout search \"状態管理\" --lang ja
  echo \"Rust async patterns\" | scout search
  scout search -
  scout search \"Rust async patterns\" --provider brave
  scout search \"METR 2025 developer study\" \"METR 2026 follow-up\" --objective \"Find both original METR reports, excluding commentary.\"

If you only find summaries or follow-ups, look in their references for the
original title and authors. Try the title with pdf, then verify the paper itself.", results))]
    Search(SearchParams),
    #[command(about = "Read one URL. --json puts the full extracted text in data.markdown")]
    Fetch(FetchParams),
    #[command(
        about = "Preview top results as excerpts. --json puts full extracted text in data.fetched_pages[].markdown"
    )]
    Research(ResearchParams),
    /// List files in a remote GitHub repository
    RepoTree(RepoTreeParams),
    /// Read a file from a remote GitHub repository
    RepoRead(RepoReadParams),
    /// Get a comprehensive overview of a remote GitHub repository
    #[command(after_help = command_help!(github,
"  scout repo-overview facebook/react
  scout repo-overview rust-lang/rust
  echo \"facebook/react\" | scout repo-overview
  scout repo-overview -

Output:
  Metadata, README, the 5 open issues and 5 open pull requests GitHub returns
  first, and the 3 most recent releases. Not paginated: each list is one page,
  so a busier repository holds more than this shows."))]
    RepoOverview(RepositoryArg),
}

impl Command {
    pub(crate) fn evidence(&self) -> bool {
        match self {
            Self::Doctor | Self::Search(_) => false,
            Self::Research(params) => params.evidence,
            Self::Fetch(params) => params.evidence,
            Self::RepoRead(params) => params.repo.evidence,
            Self::RepoTree(params) => params.repo.evidence,
            Self::RepoOverview(params) => params.evidence,
        }
    }
}

#[derive(Args)]
pub(crate) struct SearchParams {
    #[arg(value_name = QUERY, num_args = 0..=5, help = "Parallel accepts up to 5 short queries. For comparisons, use one query per source and include its version or year. Brave searches only the first query")]
    pub(super) query: Vec<String>,
    #[arg(
        long,
        value_name = "TEXT",
        help = "Describe the sources you want (e.g. official docs or firsthand user reports) and what to exclude. Parallel only, up to 4000 characters"
    )]
    pub(super) objective: Option<String>,
    /// Search only this provider (default: Parallel fast if configured, otherwise Brave)
    #[arg(long, value_enum)]
    pub(super) provider: Option<Provider>,
    /// Choose the desired source language (en or ja) before searching. Use auto to leave the language to the provider.
    #[arg(short, long, value_enum, default_value_t = Lang::Auto)]
    pub(super) lang: Lang,
}

#[derive(Args)]
#[command(after_help = "Examples:
  scout fetch https://example.com
  scout fetch https://example.com --evidence
  scout fetch https://example.com --raw
  scout fetch https://example.com/logo.png --output logo.png
  scout fetch https://example.com/removed-page --wayback
  scout fetch https://doi.org/10.7717/peerj.4375 --oa
  echo \"https://example.com\" | scout fetch
  scout fetch -

Plain Markdown stops at 100,000 bytes (exit 1). Use --json for the full extraction.
Even without warnings, check that the page contains the evidence you need.
If extraction skipped a section, try --raw. If only navigation or a loading
message appears, check --js availability and compare with the original.")]
pub(crate) struct FetchParams {
    /// Extract one PDF page or an inclusive 1-based range. Downloads the entire PDF.
    #[arg(long, value_name = "N|START-END", conflicts_with = "output")]
    pub(super) pages: Option<PdfPages>,
    /// Include per-page provenance, warnings, content hashes and citation locations. Implies --json.
    #[arg(long, conflicts_with = "output")]
    pub(super) evidence: bool,
    /// URL to fetch (HTTP or HTTPS). If the initial HTTP request returns 500, retry once over HTTPS.
    #[arg(value_name = URL)]
    pub(super) url: Option<String>,
    #[arg(
        long,
        help = if cfg!(feature = "js-rendering") {
            "Run JavaScript with Lightpanda. Check installation with scout doctor. Off by default"
        } else {
            "JavaScript rendering is unavailable in this build. Requires --features js-rendering and Lightpanda"
        }
    )]
    pub(super) js: bool,
    /// Preserve column spacing in PDFs. For HTML, skip Readability and structured data recovery. Hidden elements, scripts and styles are still omitted.
    #[arg(long)]
    pub(super) raw: bool,
    /// Save a PNG, JPEG, GIF or WebP response to this file, byte for byte, and print its path, URL, media type and size instead of a body. Required for an image URL; fails if the file exists or the response is not one of those types.
    #[arg(long, value_name = "PATH")]
    pub(super) output: Option<String>,
    /// When the URL returns HTTP 404 or 410, ask the Internet Archive's Wayback Machine (archive.org) once for its closest copy and read that copy instead. The output notes the final copy's URL and capture time when known and exits 1; without a usable copy, the original error is returned. Cannot be combined with --output.
    #[arg(long, conflicts_with = "output")]
    pub(super) wayback: bool,
    /// When a https://doi.org/, http://doi.org/ or https://dx.doi.org/ URL returns HTTP 401 or 403, a login, access-denied or bot-check page, or only a redirect notice, ask OpenAlex (api.openalex.org) once for open-access copies of that DOI and read the first readable one, trying at most 3. The output notes the copy's URL and exits 1; without a readable copy, the original result is returned. Cannot be combined with --output.
    #[arg(long, conflicts_with = "output")]
    pub(super) oa: bool,
}

#[derive(Args)]
#[command(after_help = command_help!(search,
"  scout research \"state management\"
  scout research \"Rust error handling\" --depth 5
  scout research \"型安全\" --lang ja --depth 3
  echo \"state management\" | scout research
  scout research -
  scout research \"state management\" --provider brave --json
  scout research \"React state management\" \"Zustand Redux comparison\" --objective \"Trade-offs between client state libraries for a mid-size React app\"

Even at exit 0, excerpts can omit details. Check data.fetched_pages[].markdown
in saved JSON first. If a page failed or lacks evidence, look in data.sources
for another URL to read with scout fetch. Search again if none fits.", results))]
pub(crate) struct ResearchParams {
    /// Include per-page provenance, warnings, content hashes and citation locations. Implies --json.
    #[arg(long)]
    pub(super) evidence: bool,
    #[arg(help = "Number of top results to fetch (1-10)", short, long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=10))]
    pub(super) depth: u8,
    #[command(flatten)]
    pub(super) search: SearchParams,
}

#[derive(Args)]
#[command(after_help = command_help!(github,
"  scout repo-tree facebook/react
  scout repo-tree facebook/react --path src/
  scout repo-tree facebook/react --pattern \"*.rs\"
  scout repo-tree facebook/react --ref v18.0.0
  echo \"facebook/react\" | scout repo-tree
  scout repo-tree -"))]
pub(crate) struct RepoTreeParams {
    #[command(flatten)]
    pub(super) repo: RepositoryArg,
    /// Git ref: branch name, tag, or commit SHA
    #[arg(long, name = "ref")]
    pub(super) ref_: Option<String>,
    /// Filter to files under this path prefix (e.g., "src/components/")
    #[arg(short, long)]
    pub(super) path: Option<String>,
    /// Glob pattern matched against the whole repo-relative path
    /// (e.g., "*.rs", "src/*.rs", "*.{ts,tsx}")
    #[arg(long)]
    pub(super) pattern: Option<String>,
}

#[derive(Args)]
#[command(after_help = command_help!(github,
"  scout repo-read facebook/react README.md
  scout repo-read facebook/react src/index.ts --lines 1-80
  scout repo-read facebook/react Cargo.toml --ref main
  scout repo-read owner/repo legacy.txt --encoding shift_jis
  echo \"README.md\" | scout repo-read facebook/react
  echo \"facebook/react\" | scout repo-read - README.md"))]
pub(crate) struct RepoReadParams {
    #[command(flatten)]
    pub(super) repo: RepositoryArg,
    /// File path within the repository (e.g., "src/index.ts")
    #[arg(value_name = FILE_PATH)]
    pub(super) path: Option<String>,
    /// Git ref: branch name, tag, or commit SHA
    #[arg(long, name = "ref")]
    pub(super) ref_: Option<String>,
    /// Line range: "1-80", "50-", or "100" (first N lines)
    #[arg(short, long)]
    pub(super) lines: Option<String>,
    /// Character encoding label (e.g., shift_jis, euc-jp, gbk).
    /// When omitted, auto-detects UTF-8, Shift_JIS, EUC-JP, GBK, EUC-KR, and other
    /// multi-byte encodings via BOM and chardetng. Single-byte encodings (windows-1252,
    /// ISO-8859-*, etc.) require explicit --encoding.
    #[arg(long)]
    pub(super) encoding: Option<String>,
}

#[derive(Args)]
pub(crate) struct RepositoryArg {
    /// Resolve the requested ref to a commit SHA before reading and include citation metadata. Implies --json.
    #[arg(long)]
    pub(super) evidence: bool,

    /// GitHub repository in "owner/repo" format (e.g., "facebook/react")
    #[arg(value_name = OWNER_REPO)]
    repository: Option<String>,
}

impl RepositoryArg {
    pub(super) fn into_input(self) -> super::input::Positional {
        (self.repository, "repository", OWNER_REPO)
    }
}

#[cfg(test)]
mod tests {
    use clap::{Parser, error::ErrorKind};

    use crate::cli::Cli;

    #[test]
    fn every_subcommand_help_documents_its_contract_and_its_examples_parse() {
        let mut checked = 0;
        for (name, required) in [
            (
                "search",
                &[
                    "candidate URLs",
                    "scout fetch",
                    "BRAVE_SEARCH_API_KEY",
                    "up to 10 sources",
                    "og:url",
                    "tracking",
                    "anthropic.com",
                    "aws.amazon.com",
                ][..],
            ),
            (
                "fetch",
                &[
                    "data.markdown",
                    if cfg!(feature = "js-rendering") {
                        "scout doctor"
                    } else {
                        "unavailable in this build"
                    },
                    "without warnings",
                    "--output",
                    "--wayback",
                    "404 or 410",
                    "--oa",
                    "OpenAlex",
                ],
            ),
            (
                "research",
                &[
                    "excerpts",
                    "data.fetched_pages[].markdown",
                    "scout fetch",
                    "exit 0",
                    "BRAVE_SEARCH_API_KEY",
                    "up to 10 sources",
                    "og:url",
                    "tracking",
                ],
            ),
            (
                "repo-tree",
                &["GITHUB_TOKEN", "repo-relative path", "src/*.rs"],
            ),
            ("repo-read", &["GITHUB_TOKEN"]),
            (
                "repo-overview",
                &[
                    "GITHUB_TOKEN",
                    "5 open issues",
                    "5 open pull requests",
                    "3 most recent",
                    "Not paginated",
                ],
            ),
        ] {
            let response = Cli::try_parse_from(["scout", name, "--help"])
                .err()
                .expect("subcommand help");
            assert_eq!(
                response.kind(),
                ErrorKind::DisplayHelp,
                "{name}: {response}"
            );
            let help = response.to_string();
            for text in ["Examples:"]
                .into_iter()
                .chain((name != "fetch").then_some("Environment:"))
                .chain(required.iter().copied())
            {
                assert!(help.contains(text), "{name} help missing {text}: {help}");
            }
            assert!(
                help.contains(&format!("| scout {name}")),
                "{name} help missing stdin example"
            );
            let (_, examples) = help.split_once("Examples:\n").unwrap();
            let mut lines = examples
                .lines()
                .take_while(|line| !line.trim().is_empty())
                .peekable();
            assert!(lines.peek().is_some(), "{name} has no examples");
            for line in lines {
                let command = line.rsplit_once(" | ").map_or(line, |(_, cmd)| cmd);
                let argv = shlex::split(command).expect("help example has balanced shell quotes");
                assert_eq!(argv.first().map(String::as_str), Some("scout"), "{line}");
                Cli::try_parse_from(argv).unwrap_or_else(|error| panic!("{line}: {error}"));
                checked += 1;
            }
        }
        assert!(
            checked >= 25,
            "expected every subcommand's examples to be checked, got {checked}"
        );
    }

    #[test]
    fn image_output_conflicts_with_copy_and_evidence_flags() {
        for flag in ["--wayback", "--oa", "--evidence"] {
            let args = ["scout", "fetch", "https://example.com/", flag];
            assert!(Cli::try_parse_from(args).is_ok());
            let with_output = args.into_iter().chain(["--output", "a.png"]);
            let conflict = Cli::try_parse_from(with_output).err().unwrap();
            assert_eq!(conflict.kind(), ErrorKind::ArgumentConflict, "{flag}");
        }
        assert!(Cli::try_parse_from(["scout", "fetch", "url", "--oa", "--wayback"]).is_ok());
    }

    #[test]
    fn both_readmes_describe_wayback_and_oa_in_their_commands_section() {
        for (readme, heading) in [
            (include_str!("../../README.md"), "\n## Commands\n"),
            (include_str!("../../README.ja.md"), "\n## コマンド\n"),
        ] {
            let (_, rest) = readme.split_once(heading).expect("commands section");
            let section = rest
                .split_once("\n## ")
                .map_or(rest, |(section, _)| section);
            for flag in ["--wayback", "--oa"] {
                assert!(section.contains(flag), "{heading} {flag}: {section}");
            }
        }
    }

    #[test]
    fn research_depth_valid_range() {
        for depth in 0..=u8::MAX {
            let value = depth.to_string();
            let result =
                Cli::try_parse_from(["scout", "research", "test query", "--depth", &value]);
            let parsed = result.ok().map(|cli| match cli.command {
                super::Command::Research(params) => params.depth,
                _ => panic!("expected research"),
            });
            assert_eq!(
                parsed,
                (1..=10).contains(&depth).then_some(depth),
                "depth={depth}"
            );
        }
    }

    #[test]
    fn search_accepts_one_to_five_keyword_queries_and_an_objective() {
        let words = ["a", "b", "c", "d", "e", "f"];
        for count in 1..=words.len() {
            let mut args = vec!["scout", "search"];
            args.extend(&words[..count]);
            args.extend(["--objective", "goal"]);
            let parsed = Cli::try_parse_from(args).ok().map(|cli| match cli.command {
                super::Command::Search(p) => (p.query, p.objective),
                _ => panic!("expected search"),
            });
            let expected = (count <= 5).then(|| {
                let queries = words[..count].iter().map(|&w| w.to_owned()).collect();
                (queries, Some("goal".to_owned()))
            });
            assert_eq!(parsed, expected, "count={count}");
        }
    }

    #[test]
    fn optional_positional_is_none_when_omitted() {
        let cli = Cli::try_parse_from(["scout", "search"])
            .expect("parse should succeed with query omitted");
        assert!(
            matches!(cli.command, super::Command::Search(p) if p.query.is_empty()),
            "`scout search` must parse as the search command with no query"
        );
    }

    #[test]
    fn evidence_accepts_global_json_in_either_position() {
        for args in [
            &["scout", "--json", "fetch", "url", "--evidence"][..],
            &["scout", "fetch", "url", "--evidence", "--json"],
            &["scout", "repo-overview", "a/b", "--evidence"],
        ] {
            assert!(Cli::try_parse_from(args).unwrap().command.evidence());
        }
    }
}
