use std::borrow::Cow;
#[cfg(feature = "js-rendering")]
use std::future::Future;
#[cfg(feature = "js-rendering")]
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(feature = "js-rendering")]
use std::process::ExitStatus;
#[cfg(feature = "js-rendering")]
use std::time::Duration;

#[cfg(feature = "js-rendering")]
use rustix::io::Errno;
#[cfg(feature = "js-rendering")]
use rustix::process::{Pid, Signal, kill_process_group};
#[cfg(feature = "js-rendering")]
use tempfile::{Builder, TempDir};
#[cfg(feature = "js-rendering")]
use tokio::io::{AsyncBufRead, BufReader};
#[cfg(feature = "js-rendering")]
use tokio::process::{Child as TokioChild, ChildStderr, Command as TokioCommand};
#[cfg(feature = "js-rendering")]
use tokio::time::{sleep, timeout};
use tracing::warn;

use super::BrowserError;
use crate::fetch::ssrf::{self, RedactedLogUrl};

#[cfg(feature = "js-rendering")]
pub(super) fn resolve_browser_binary() -> Result<PathBuf, BrowserError> {
    #[cfg(target_os = "macos")]
    let path_commands: &[&str] = &["chromium"];
    #[cfg(not(target_os = "macos"))]
    let path_commands: &[&str] = &[
        "google-chrome-stable",
        "google-chrome",
        "chromium-browser",
        "chromium",
    ];

    #[cfg(target_os = "macos")]
    let known_paths: &[&Path] = &[
        Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        Path::new("/Applications/Chromium.app/Contents/MacOS/Chromium"),
    ];
    #[cfg(not(target_os = "macos"))]
    let known_paths: &[&Path] = &[];

    resolve_browser_binary_from(path_commands, known_paths)
}

// source: https://chromium.googlesource.com/chromium/src/+/HEAD/net/docs/proxy.md
#[cfg(feature = "js-rendering")]
const PROXY_LOOPBACK_AND_LINK_LOCAL_TOO: &str = "--proxy-bypass-list=<-loopback>";

#[cfg(feature = "js-rendering")]
const KEEP_ALL_EGRESS_ON_PROXIED_TCP: &str = "--disable-quic";

#[cfg(feature = "js-rendering")]
fn proxy_server_resolving_hosts_at_the_proxy(proxy_port: u16) -> String {
    format!("--proxy-server=socks5://127.0.0.1:{proxy_port}")
}

#[cfg(feature = "js-rendering")]
fn build_launch_args(proxy_port: u16) -> Vec<String> {
    vec![
        "--headless=new".to_owned(),
        "--disable-webrtc".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-features=DnsOverHttps".to_owned(),
        "--disable-domain-reliability".to_owned(),
        "--no-pings".to_owned(),
        "--disable-extensions".to_owned(),
        "--no-first-run".to_owned(),
        "--disable-default-apps".to_owned(),
        proxy_server_resolving_hosts_at_the_proxy(proxy_port),
        PROXY_LOOPBACK_AND_LINK_LOCAL_TOO.to_owned(),
        KEEP_ALL_EGRESS_ON_PROXIED_TCP.to_owned(),
    ]
}

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
pub(super) async fn check_browser_request(url: &str, resolver: &dyn ssrf::DnsResolver) -> bool {
    let check_url = if url.starts_with("http://") || url.starts_with("https://") {
        Cow::Borrowed(url)
    } else if let Some(rest) = url.strip_prefix("ws://") {
        Cow::Owned(format!("http://{rest}"))
    } else if let Some(rest) = url.strip_prefix("wss://") {
        Cow::Owned(format!("https://{rest}"))
    } else if url.starts_with("data:")
        || url.starts_with("about:")
        || url.starts_with("chrome:")
        || url.starts_with("blob:")
    {
        return true;
    } else {
        warn!(url = %RedactedLogUrl(url), "SSRF: blocked browser subrequest with unrecognized scheme");
        return false;
    };
    ssrf::ssrf_check(&check_url, resolver, &ssrf::EgressMode::Direct)
        .await
        .is_ok()
}

#[cfg(feature = "js-rendering")]
const PGROUP_SIGTERM_GRACE: Duration = Duration::from_millis(50);

#[cfg(feature = "js-rendering")]
const CHILD_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(feature = "js-rendering")]
pub(super) struct ChromiumProcess {
    child: TokioChild,
    pgid: Pid,
    group_armed: bool,
    _profile: TempDir,
}

#[cfg(feature = "js-rendering")]
impl ChromiumProcess {
    pub(super) async fn reap(&mut self) {
        reap_group(
            self.pgid,
            &mut self.group_armed,
            self.child.wait(),
            kill_process_group,
        )
        .await;
    }

    fn kill_group(&mut self) {
        kill_group_with(self.pgid, &mut self.group_armed, kill_process_group);
    }
}

#[cfg(feature = "js-rendering")]
async fn reap_group(
    pgid: Pid,
    armed: &mut bool,
    wait: impl Future<Output = io::Result<ExitStatus>>,
    mut signal: impl FnMut(Pid, Signal) -> Result<(), Errno>,
) {
    match signal(pgid, Signal::TERM) {
        Err(Errno::SRCH) => *armed = false,
        term => {
            if let Err(e) = term {
                warn!(error = %e, pgid = %pgid, "killpg SIGTERM failed");
            }
            sleep(PGROUP_SIGTERM_GRACE).await;
            kill_group_with(pgid, armed, signal);
        }
    }
    match timeout(CHILD_EXIT_TIMEOUT, wait).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => warn!(error = %e, pgid = %pgid, "chromium child.wait() failed during reap"),
        Err(_) => {
            warn!(timeout_secs = CHILD_EXIT_TIMEOUT.as_secs(), pgid = %pgid, "chromium child did not exit within timeout after SIGKILL")
        }
    }
}

#[cfg(feature = "js-rendering")]
fn kill_group_with(
    pgid: Pid,
    armed: &mut bool,
    mut signal: impl FnMut(Pid, Signal) -> Result<(), Errno>,
) {
    match signal(pgid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => *armed = false,
        Err(e) => warn!(error = %e, pgid = %pgid, "killpg SIGKILL failed"),
    }
}

#[cfg(feature = "js-rendering")]
impl Drop for ChromiumProcess {
    fn drop(&mut self) {
        if self.group_armed {
            self.kill_group();
        }
    }
}

#[cfg(feature = "js-rendering")]
pub(super) fn spawn_chromium_pgroup(
    browser_path: &Path,
    proxy_port: u16,
) -> Result<(ChromiumProcess, BufReader<ChildStderr>), BrowserError> {
    use std::process::Stdio;

    let user_data_dir = Builder::new()
        .prefix("scout-chromium-")
        .tempdir()
        .map_err(|e| BrowserError::ProcessFailed(format!("create chromium profile dir: {e}")))?;
    let mut cmd = TokioCommand::new(browser_path);
    cmd.arg("--remote-debugging-port=0")
        .arg(format!(
            "--user-data-dir={}",
            user_data_dir.path().display()
        ))
        .args(build_launch_args(proxy_port))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);

    let child = cmd
        .spawn()
        .map_err(|e| BrowserError::ProcessFailed(format!("spawn chromium: {e}")))?;
    let pid = child
        .id()
        .ok_or_else(|| BrowserError::ProcessFailed("chromium pid unavailable".into()))?;
    let pgid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| BrowserError::ProcessFailed("chromium pid is not a positive i32".into()))?;

    let mut process = ChromiumProcess {
        child,
        pgid,
        group_armed: true,
        _profile: user_data_dir,
    };
    let stderr = process
        .child
        .stderr
        .take()
        .ok_or_else(|| BrowserError::ProcessFailed("chromium stderr missing".into()))?;
    Ok((process, BufReader::new(stderr)))
}

#[cfg(feature = "js-rendering")]
pub(super) async fn parse_ws_url_from_lines<R>(reader: R) -> Result<String, BrowserError>
where
    R: AsyncBufRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;

    let mut lines = reader.lines();
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| BrowserError::ProcessFailed(format!("stderr read: {e}")))?
    {
        if let Some((_, ws)) = line.rsplit_once("listening on ")
            && ws.starts_with("ws")
            && ws.contains("devtools/browser")
        {
            return Ok(ws.trim().to_owned());
        }
    }
    Err(BrowserError::ProcessFailed(
        "chromium exited before announcing DevTools URL".into(),
    ))
}

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
fn resolve_browser_binary_from(
    path_commands: &[&str],
    known_paths: &[&Path],
) -> Result<PathBuf, BrowserError> {
    for cmd in path_commands {
        if let Ok(output) = Command::new("which").arg(cmd).output()
            && output.status.success()
        {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok(PathBuf::from(path));
        }
    }

    for path in known_paths {
        if path.exists() {
            return Ok(path.to_path_buf());
        }
    }

    Err(BrowserError::NotFound)
}

#[cfg(test)]
mod browser_binary_tests;
#[cfg(test)]
mod browser_request_tests;
#[cfg(all(test, feature = "js-rendering"))]
mod cdp_launch_tests;
#[cfg(all(test, feature = "js-rendering"))]
mod ws_url_parse_tests;
