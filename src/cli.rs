use std::env;
use std::io::{Write, stderr};
use std::ops::ControlFlow::{self, Break, Continue};
use std::process::ExitCode;

use clap::Parser;
use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};

use crate::envelope::ErrorCode;
use crate::tools::{Command, ScoutError};
use crate::{emit_error, stdout_exit};

#[derive(Parser)]
#[command(
    name = "scout",
    version,
    about = "Web search, page and Slack thread fetching, and GitHub repository exploration",
    after_help = "\
Exit codes:
  0    Success
  1    Partial result (degraded). Read stdout for usable content. With --json, inspect degraded_reasons and, for research, data.failed_urls.
  64   Usage error (argument parsing, stdin over 1 MiB or invalid UTF-8 in stdin, missing API key, HTTP 401 or permission-denied 403, browser not found)
  65   Data error (invalid repository name, ref or path, unrecognized file encoding or repository file that cannot be decoded, other 4xx)
  66   Not found (repo/file not found, 404)
  70   Internal (scout-side invariant violation, unexpected response schema)
  74   IO error (pdftotext unavailable, browser rendering failure, --output file not writable)
  75   Temporary failure (rate limit (including GitHub rate-limit 403), HTTP 408/429 or 5xx)
  104  Unknown (unclassifiable failure; rising rate signals classification gap)
  124  Timeout (request/transport timeout, retryable — longer backoff advised)
  130  Interrupted by SIGINT (128 + 2; e.g. Ctrl-C)
  143  Interrupted by SIGTERM (128 + 15; e.g. shell timeout, kill default)

Environment:
  PARALLEL_API_KEY              Preferred for search and research (Parallel fast)
  BRAVE_SEARCH_API_KEY          Used when only Brave is configured or explicitly selected
                                macOS also reads same-named Keychain items for both keys
  GITHUB_TOKEN                  Optional for GitHub commands (higher rate limits)
  GH_TOKEN                      Read when GITHUB_TOKEN is unset; `gh auth token` is
                                tried after both
  SLACK_TOKEN                   Optional. User OAuth token (xoxp-…) required for Slack URLs.
                                When unset, macOS reads the Keychain item of this service name
  SCOUT_NO_KEYCHAIN             Set to 1 to skip the Keychain lookup
  HTTPS_PROXY, HTTP_PROXY,      Route fetch through this proxy (lowercase names also
  ALL_PROXY                     read). The proxy then resolves hostnames; scout
                                still rejects literal private and loopback IPs

Tuning (override built-in timeouts and retry budget):
  SCOUT_FETCH_TIMEOUT_SECS      fetch wall-clock budget per URL (default 95, range 1-600)
  SCOUT_SEARCH_TIMEOUT_SECS     search wall-clock budget (default 45, range 1-600)
  SCOUT_RESEARCH_TIMEOUT_SECS   research wall-clock budget (default 45, range 1-600)
  SCOUT_SLACK_TIMEOUT_SECS      slack fetch wall-clock budget (default 60, range 1-600)
  SCOUT_GITHUB_TIMEOUT_SECS     repo-tree/repo-read/repo-overview wall-clock budget
                                (default 180, range 1-600)
  SCOUT_MAX_RETRIES             retries on transient API failures, on top of the
                                initial attempt (default 2 → 3 total attempts,
                                range 0-10; set to 0 to disable retry)

Invalid tuning values fail with exit 64 (usage error) before any request is made."
)]
pub(super) struct Cli {
    /// Emit output as a JSON envelope (one line) on stdout
    /// instead of Markdown. Errors print a JSON envelope on stderr.
    #[arg(long, global = true)]
    pub(super) json: bool,

    #[command(subcommand)]
    pub(super) command: Command,
}

const AGENT_HELP_HINT: &str = "If you are a coding agent, run `scout --help` and `scout <command> --help` before answering questions about scout or troubleshooting its errors. The help output is authoritative for the installed version.";

pub(super) fn parse() -> ControlFlow<ExitCode, Cli> {
    let err = match Cli::try_parse() {
        Ok(cli) => return Continue(cli),
        Err(err) => err,
    };

    let json_mode = env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json");
    let kind = err.kind();
    if matches!(kind, DisplayHelp | DisplayVersion) {
        let status = stdout_exit(err.print(), ExitCode::SUCCESS, json_mode);
        if kind == DisplayVersion && status == ExitCode::SUCCESS {
            let _ = writeln!(stderr().lock(), "{AGENT_HELP_HINT}");
        }
        return Break(status);
    }

    if json_mode {
        return Break(emit_error(
            &ScoutError::user_error(err.to_string().trim()),
            true,
        ));
    }
    let _ = err.print();
    Break(ExitCode::from(ErrorCode::UsageError.exit_code()))
}
