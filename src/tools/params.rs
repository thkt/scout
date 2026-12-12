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
        "Results:
  Parallel returns up to 10 sources from one search, and removing duplicates
  can leave fewer. Same-site results that share a title, differ only in the
  query string, or end in the same path segment are fetched to compare their
  canonical links and final URLs. A page without a canonical link uses its
  og:url when that URL has the final URL's origin and path; only the query
  string may differ.
  A pair merges only when that evidence matches, and the higher-ranked result
  stays. Printed URLs drop tracking parameters (utm_*, gclid, fbclid,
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
    /// Search the web using Parallel fast or Brave
    #[command(after_help = command_help!(search,
"  scout search \"Rust async patterns\"
  scout search \"状態管理\" --lang ja
  echo \"Rust async patterns\" | scout search
  scout search -
  scout search \"Rust async patterns\" --provider brave
  scout search \"tokio cancel safety\" \"select macro cancel\" --objective \"Official docs or maintainer posts on which tokio futures are cancel-safe, not beginner tutorials\"", results))]
    Search(SearchParams),
    /// Fetch a web page and convert it to clean Markdown
    Fetch(FetchParams),
    /// Deep research: search the web, fetch top results, and compile a report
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
    /// Search query. Pass up to 5 short keyword queries (3-6 words each) to search from several angles; Brave searches only the first
    #[arg(value_name = QUERY, num_args = 0..=5)]
    pub(super) query: Vec<String>,
    /// State what you want in one sentence, including what to avoid (Parallel only; at most 4000 characters)
    #[arg(long, value_name = "TEXT")]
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
  scout fetch https://example.com --js
  scout fetch https://example.com --raw
  scout fetch https://example.com/logo.png --output logo.png
  scout fetch https://example.com/removed-page --wayback
  scout fetch https://doi.org/10.7717/peerj.4375 --oa
  echo \"https://example.com\" | scout fetch
  scout fetch -")]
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
    /// Force JavaScript rendering with Lightpanda (install the lightpanda executable on PATH) (requires the `js-rendering` build feature). Usually unnecessary — auto-detected for SPA pages and pages with too little extracted content.
    #[arg(long)]
    pub(super) js: bool,
    /// Skip Readability and structured data recovery and convert the whole page. Hidden elements, scripts and styles are still omitted.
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
  scout research \"state management\" --provider brave
  scout research \"React state management\" \"Zustand Redux comparison\" --objective \"Trade-offs between client state libraries for a mid-size React app\"", results))]
pub(crate) struct ResearchParams {
    /// Include per-page provenance, warnings, content hashes and citation locations. Implies --json.
    #[arg(long)]
    pub(super) evidence: bool,
    /// Number of URLs to fetch for deep analysis (1-10)
    #[arg(short, long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=10))]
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
                &["--output", "--wayback", "404 or 410", "--oa", "OpenAlex"],
            ),
            (
                "research",
                &[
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
    fn wayback_and_oa_cannot_be_combined_with_output() {
        let conflict = |args: &[&str]| Cli::try_parse_from(args).err().map(|error| error.kind());
        for flag in ["--wayback", "--oa"] {
            assert_eq!(
                conflict(&[
                    "scout",
                    "fetch",
                    "https://example.com/a.png",
                    flag,
                    "--output",
                    "a.png"
                ]),
                Some(ErrorKind::ArgumentConflict),
                "{flag}"
            );
            assert_eq!(
                conflict(&["scout", "fetch", "https://example.com/", flag]),
                None,
                "{flag}"
            );
        }
        assert_eq!(
            conflict(&[
                "scout",
                "fetch",
                "https://example.com/",
                "--oa",
                "--wayback"
            ]),
            None
        );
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
}

#[cfg(test)]
mod evidence_tests {
    use crate::cli::Cli;
    use clap::Parser;

    #[test]
    fn evidence_accepts_global_json_in_either_position_and_conflicts_with_image_output() {
        for args in [
            &[
                "scout",
                "--json",
                "fetch",
                "https://example.org",
                "--evidence",
            ][..],
            &[
                "scout",
                "fetch",
                "https://example.org",
                "--evidence",
                "--json",
            ],
            &["scout", "repo-overview", "a/b", "--evidence"],
        ] {
            assert!(Cli::try_parse_from(args).unwrap().command.evidence());
        }
        assert!(
            Cli::try_parse_from(["scout", "fetch", "url", "--output", "file", "--evidence"])
                .is_err()
        );
    }
}
