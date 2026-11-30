use clap::{Args, Subcommand};

use crate::search::Lang;

pub(super) const QUERY: &str = "QUERY";
pub(super) const URL: &str = "URL";
pub(super) const OWNER_REPO: &str = "OWNER/REPO";
pub(super) const FILE_PATH: &str = "FILE_PATH";

#[derive(Subcommand)]
#[cfg_attr(test, derive(Debug))]
pub(crate) enum Command {
    /// Search the web using Brave Search API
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
    RepoOverview(RepoOverviewParams),
}

#[derive(Args)]
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout search \"Rust async patterns\"
  scout search \"状態管理\" --lang ja
  echo \"Rust async patterns\" | scout search
  scout search -

Environment:
  BRAVE_SEARCH_API_KEY  Required. Brave Search API key for web search. When unset,
                        macOS reads the Keychain item of this service name.")]
pub(crate) struct SearchParams {
    /// Search query
    #[arg(value_name = QUERY)]
    pub(super) query: Option<String>,
    /// Search language
    #[arg(short, long, value_enum, default_value_t = Lang::Auto)]
    pub(super) lang: Lang,
}

#[derive(Args)]
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout fetch https://example.com
  scout fetch https://example.com --js
  scout fetch https://example.com --raw
  scout fetch https://example.com/logo.png --output logo.png
  scout fetch https://acme.slack.com/archives/C123/p1700000000000000
  echo \"https://example.com\" | scout fetch
  scout fetch -

Environment:
  SLACK_TOKEN  Required when the URL is a Slack permalink. User OAuth token (xoxp-…).
               When unset, macOS reads the Keychain item of this service name.")]
pub(crate) struct FetchParams {
    /// URL to fetch (must be HTTP or HTTPS)
    #[arg(value_name = URL)]
    pub(super) url: Option<String>,
    /// Force JavaScript rendering via headless Chrome / CDP (requires the `js-rendering` build feature and Chrome/Chromium). Usually unnecessary — auto-detected for SPA pages and pages with too little extracted content.
    #[arg(long)]
    pub(super) js: bool,
    /// Skip Readability extraction and convert the whole page. Script, style and other active HTML still have their content dropped.
    #[arg(long)]
    pub(super) raw: bool,
    /// Save a PNG, JPEG, GIF or WebP response to this file, byte for byte, and print its path, URL, media type and size instead of a body. Required for an image URL; fails if the file exists or the response is not one of those types.
    // `String`, not `PathBuf`: clap then rejects a non-UTF-8 path, which
    // frontmatter and JSON could not report back unchanged.
    #[arg(long, value_name = "PATH")]
    pub(super) output: Option<String>,
}

#[cfg(test)]
impl FetchParams {
    /// Named rather than `Default` so a test that cares about `js` or `raw` has to
    /// set the flag visibly.
    pub(super) fn for_test(url: &str) -> Self {
        Self {
            url: Some(url.to_owned()),
            js: false,
            raw: false,
            output: None,
        }
    }
}

#[derive(Args)]
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout research \"state management\"
  scout research \"Rust error handling\" --depth 5
  scout research \"型安全\" --lang ja --depth 3
  echo \"state management\" | scout research
  scout research -

Environment:
  BRAVE_SEARCH_API_KEY  Required. Brave Search API key for web search. When unset,
                        macOS reads the Keychain item of this service name.")]
pub(crate) struct ResearchParams {
    /// Research query
    #[arg(value_name = QUERY)]
    pub(super) query: Option<String>,
    /// Number of URLs to fetch for deep analysis (1-10)
    #[arg(short, long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=10))]
    pub(super) depth: u8,
    /// Search language
    #[arg(short, long, value_enum, default_value_t = Lang::Auto)]
    pub(super) lang: Lang,
}

#[derive(Args)]
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout repo-tree facebook/react
  scout repo-tree facebook/react --path src/
  scout repo-tree facebook/react --pattern \"*.rs\"
  scout repo-tree facebook/react --ref v18.0.0
  echo \"facebook/react\" | scout repo-tree
  scout repo-tree -

Environment:
  GITHUB_TOKEN  Optional. Increases rate limit and enables private repos.")]
pub(crate) struct RepoTreeParams {
    /// GitHub repository in "owner/repo" format (e.g., "facebook/react")
    #[arg(value_name = OWNER_REPO)]
    pub(super) repository: Option<String>,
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
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout repo-read facebook/react README.md
  scout repo-read facebook/react src/index.ts --lines 1-80
  scout repo-read facebook/react Cargo.toml --ref main
  scout repo-read owner/repo legacy.txt --encoding shift_jis
  echo \"README.md\" | scout repo-read facebook/react
  echo \"facebook/react\" | scout repo-read - README.md

Environment:
  GITHUB_TOKEN  Optional. Increases rate limit and enables private repos.")]
pub(crate) struct RepoReadParams {
    /// GitHub repository in "owner/repo" format (e.g., "facebook/react")
    #[arg(value_name = OWNER_REPO)]
    pub(super) repository: Option<String>,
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
#[cfg_attr(test, derive(Debug))]
#[command(after_help = "\
Examples:
  scout repo-overview facebook/react
  scout repo-overview rust-lang/rust
  echo \"facebook/react\" | scout repo-overview
  scout repo-overview -

Output:
  Metadata, README, the 5 open issues and 5 open pull requests GitHub returns
  first, and the 3 most recent releases. Not paginated: each list is one page,
  so a busier repository holds more than this shows.

Environment:
  GITHUB_TOKEN  Optional. Increases rate limit and enables private repos.")]
pub(crate) struct RepoOverviewParams {
    /// GitHub repository in "owner/repo" format (e.g., "facebook/react")
    #[arg(value_name = OWNER_REPO)]
    pub(super) repository: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::{assert_matches, iter, mem};

    use clap::{Parser, error::ErrorKind};

    use crate::cli::Cli;

    fn help_text(name: &str) -> String {
        let help = Cli::try_parse_from(["scout", name, "--help"])
            .err()
            .expect("--help should display the subcommand help");
        assert_eq!(help.kind(), ErrorKind::DisplayHelp, "{name}: {help}");
        help.to_string()
    }

    /// [T-H012] repo-tree --help states that --pattern matches the whole
    /// repo-relative path
    #[test]
    fn repo_tree_help_states_pattern_matches_the_repo_relative_path() {
        let help = help_text("repo-tree");
        assert!(
            help.contains("repo-relative path"),
            "--pattern help must say the glob matches the repo-relative path:\n{help}"
        );
        assert!(
            help.contains("src/*.rs"),
            "--pattern help must show a path-scoped example:\n{help}"
        );
    }

    /// [T-H013] repo-overview --help states the per-section item caps and the
    /// absence of pagination
    #[test]
    fn repo_overview_help_states_item_caps_and_no_pagination() {
        let help = help_text("repo-overview");
        for expected in [
            "5 open issues",
            "5 open pull requests",
            "3 most recent",
            "Not paginated",
        ] {
            assert!(
                help.contains(expected),
                "repo-overview help must state {expected:?}:\n{help}"
            );
        }
    }

    /// Split an example line the way a shell would. Only double quotes appear in
    /// these examples, so nothing else is handled.
    fn shell_split(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        for ch in s.chars() {
            match ch {
                '"' => quoted.toggle(),
                c if c.is_whitespace() && !quoted => {
                    if !current.is_empty() {
                        out.push(mem::take(&mut current));
                    }
                }
                c => current.push(c),
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
        out
    }

    /// The argv of every line in the help's `Examples:` block, taken from the
    /// last `scout ` on the line so a piped example contributes the command and
    /// not the `echo` in front of it.
    fn example_argvs(help: &str) -> Vec<Vec<String>> {
        help.lines()
            .skip_while(|line| !line.trim_start().starts_with("Examples:"))
            .skip(1)
            .take_while(|line| !line.trim().is_empty())
            .filter_map(|line| {
                line.rsplit_once("scout ")
                    .map(|(_, rest)| shell_split(rest))
            })
            .collect()
    }

    /// [T-H009] [T-H011] Each subcommand documents its
    /// environment and piped usage. Every printed example parses with the real CLI.
    #[test]
    fn help_examples_parse() {
        let mut checked = 0;
        for (name, env_key) in [
            // [T-H001]
            ("search", "BRAVE_SEARCH_API_KEY"),
            // [T-H002]
            ("fetch", "SLACK_TOKEN"),
            // [T-H003]
            ("research", "BRAVE_SEARCH_API_KEY"),
            // [T-H004]
            ("repo-tree", "GITHUB_TOKEN"),
            // [T-H005]
            ("repo-read", "GITHUB_TOKEN"),
            // [T-H006]
            ("repo-overview", "GITHUB_TOKEN"),
        ] {
            let help = help_text(name);
            for required in ["Examples:", "Environment:", env_key] {
                assert!(help.contains(required), "{name} help missing {required}");
            }
            assert!(
                help.contains(&format!("| scout {name}")),
                "{name} help missing stdin example"
            );
            let examples = example_argvs(&help);
            assert!(
                !examples.is_empty(),
                "{name} help has no parseable examples"
            );
            for argv in examples {
                let full = iter::once("scout").chain(argv.iter().map(String::as_str));
                assert!(
                    Cli::try_parse_from(full).is_ok(),
                    "help shows an example that does not parse: scout {}",
                    argv.join(" ")
                );
                checked += 1;
            }
        }
        // Guards the extraction itself: a change to the help layout that stopped
        // matching would otherwise leave this test passing on zero examples.
        assert!(
            checked >= 25,
            "expected every subcommand's examples to be checked, got {checked}"
        );
    }

    /// [T-P001] research --depth accepts valid range 1..=10 and rejects out-of-range
    #[test]
    fn research_depth_valid_range() {
        for val in ["1", "3", "10"] {
            let result = Cli::try_parse_from(["scout", "research", "test query", "--depth", val]);
            assert!(result.is_ok(), "depth={val} should be accepted");
        }
        for val in ["0", "11", "255"] {
            let result = Cli::try_parse_from(["scout", "research", "test query", "--depth", val]);
            assert!(result.is_err(), "depth={val} should be rejected");
        }
    }

    /// [T-S001]
    #[test]
    fn optional_positional_is_none_when_omitted() {
        let cli = Cli::try_parse_from(["scout", "search"])
            .expect("parse should succeed with query omitted");
        assert_matches!(
            cli.command,
            super::Command::Search(ref p) if p.query.is_none(),
            "`scout search` must parse as the search command with no query"
        );
    }
}
