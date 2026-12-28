use std::future::Future;
use std::io;
use std::mem::DropGuard;
use std::net::SocketAddrV4;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tempfile::{Builder, TempDir};
use tokio::io::{AsyncBufRead, BufReader};
use tokio::process::{Child as TokioChild, ChildStderr, Command as TokioCommand};
use tokio::sync::watch;
use tokio::time::{Instant, timeout, timeout_at};
use tracing::warn;

use super::{BrowserError, binary, connection, proxy};
use crate::fetch::ssrf::{self, ValidatedUrl};

fn browser_command(browser: &Path, profile: &Path, proxy_port: u16) -> TokioCommand {
    use std::process::Stdio;
    let mut cmd = TokioCommand::new(browser);
    cmd.env_clear()
        .env("HOME", profile)
        .env("LIGHTPANDA_DISABLE_TELEMETRY", "true")
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--log-format",
            "logfmt",
            "--block-private-networks",
            "--block-cidrs",
            "-127.0.0.1/32",
            "--block-urls",
            "file:*",
            "--http-proxy",
        ])
        .arg(format!("socks5h://127.0.0.1:{proxy_port}"));
    cmd.stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    cmd
}

const PGROUP_SIGTERM_GRACE: Duration = Duration::from_millis(50);

const CHILD_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

struct BrowserProcess {
    child: TokioChild,
    pgid: Pid,
    group_armed: bool,
    _profile: TempDir,
}

impl BrowserProcess {
    async fn reap(&mut self) {
        reap_group(
            self.pgid,
            &mut self.group_armed,
            self.child.wait(),
            kill_process_group,
            test_kill_process_group,
        )
        .await;
    }
}

async fn reap_group(
    pgid: Pid,
    armed: &mut bool,
    wait: impl Future<Output = io::Result<ExitStatus>>,
    mut signal: impl FnMut(Pid, Signal) -> Result<(), Errno>,
    mut probe: impl FnMut(Pid) -> Result<(), Errno>,
) {
    tokio::pin!(wait);
    let mut exited = None;
    let mut kill_error = None;
    match signal(pgid, Signal::TERM) {
        Err(Errno::SRCH) => *armed = false,
        term => {
            if let Err(e) = term {
                warn!(error = %e, pgid = %pgid, "killpg SIGTERM failed");
            }
            exited = timeout(PGROUP_SIGTERM_GRACE, &mut wait).await.ok();
            if matches!(exited, Some(Ok(_))) && probe(pgid) == Err(Errno::SRCH) {
                *armed = false;
                return;
            }
            kill_error = signal(pgid, Signal::KILL).err();
            *armed = !matches!(kill_error, None | Some(Errno::SRCH));
        }
    }
    let outcome = match exited {
        Some(result) => Ok(result),
        None => timeout(CHILD_EXIT_TIMEOUT, wait).await,
    };
    match outcome {
        Ok(Ok(_)) => {
            if kill_error == Some(Errno::PERM) && probe(pgid) == Err(Errno::SRCH) {
                *armed = false;
                kill_error = None;
            }
        }
        Ok(Err(e)) => warn!(error = %e, pgid = %pgid, "browser child.wait() failed during reap"),
        Err(_) => {
            warn!(timeout_secs = CHILD_EXIT_TIMEOUT.as_secs(), pgid = %pgid, "browser child did not exit within timeout after SIGKILL")
        }
    }
    warn_on_kill_failure(pgid, kill_error);
}

fn warn_on_kill_failure(pgid: Pid, error: Option<Errno>) {
    if let Some(e) = error.filter(|e| *e != Errno::SRCH) {
        warn!(error = %e, pgid = %pgid, "killpg SIGKILL failed");
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        if self.group_armed {
            warn_on_kill_failure(self.pgid, kill_process_group(self.pgid, Signal::KILL).err());
        }
    }
}

fn spawn_browser_pgroup(
    browser: &Path,
    proxy_port: u16,
) -> Result<(BrowserProcess, BufReader<ChildStderr>), BrowserError> {
    let user_data_dir = Builder::new()
        .prefix("scout-browser-")
        .tempdir()
        .map_err(|e| BrowserError::ProcessFailed(format!("create browser profile dir: {e}")))?;
    let child = browser_command(browser, user_data_dir.path(), proxy_port)
        .spawn()
        .map_err(|e| BrowserError::ProcessFailed(format!("spawn lightpanda: {e}")))?;
    let pid = child
        .id()
        .ok_or_else(|| BrowserError::ProcessFailed("browser pid unavailable".into()))?;
    let pgid = i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| BrowserError::ProcessFailed("browser pid is not a positive i32".into()))?;

    let mut process = BrowserProcess {
        child,
        pgid,
        group_armed: true,
        _profile: user_data_dir,
    };
    let stderr = process
        .child
        .stderr
        .take()
        .ok_or_else(|| BrowserError::ProcessFailed("browser stderr missing".into()))?;
    Ok((process, BufReader::new(stderr)))
}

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
        if let Some((_, address)) =
            line.split_once(r#" $scope=note $level=note $msg="server running" address="#)
            && let Some(address) = address.split_ascii_whitespace().next()
            && let Ok(addr) = address.parse::<SocketAddrV4>()
            && addr.ip().is_loopback()
            && addr.port() != 0
        {
            return Ok(format!("ws://{addr}/"));
        }
    }
    Err(BrowserError::ProcessFailed(
        "browser exited before announcing DevTools URL. Check the version with lightpanda version. To select Lightpanda 1.0.11, set SCOUT_LIGHTPANDA to its executable path".into(),
    ))
}

pub(crate) const CDP_TIMEOUT: Duration = Duration::from_secs(60);

pub(in crate::fetch) async fn fetch_with_cdp(
    url: &ValidatedUrl,
    document: Option<connection::InitialDocument>,
    https_only: bool,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
    fetch_deadline: Option<Instant>,
) -> Result<String, BrowserError> {
    let browser = binary::resolve_browser_binary()?;
    fetch_with_cdp_with(
        url,
        document,
        https_only,
        &browser,
        resolver,
        cancel,
        fetch_deadline,
    )
    .await
}

async fn fetch_with_cdp_with(
    url: &ValidatedUrl,
    document: Option<connection::InitialDocument>,
    https_only: bool,
    browser: &Path,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
    fetch_deadline: Option<Instant>,
) -> Result<String, BrowserError> {
    let (proxy_port, proxy_task) =
        proxy::spawn_ssrf_proxy(Arc::clone(&resolver), cancel.subscribe())
            .await
            .map_err(|e| BrowserError::ProcessFailed(format!("spawn SSRF proxy: {e}")))?;

    let _abort_proxy_after_browser_drops = DropGuard::new(proxy_task, |task| task.abort());

    let (mut process, reader) = spawn_browser_pgroup(browser, proxy_port)?;

    let connection = connection::Connection::from_announcement(reader, https_only, resolver).await;
    let mut rx;
    let result = match connection {
        Err(error) => Err(error),
        Ok(mut connection) => {
            connection.initial_document = document;
            rx = cancel.subscribe();
            let cdp_deadline = Instant::now() + CDP_TIMEOUT;
            let deadline = fetch_deadline.unwrap_or(cdp_deadline).min(cdp_deadline);
            tokio::select! {
                biased;
                _ = rx.wait_for(|&cancelled| cancelled) => Err(BrowserError::Cancelled),
                r = timeout_at(deadline, connection.navigate(url, deadline)) => {
                    r.unwrap_or(Err(BrowserError::TimedOut))
                }
            }
        }
    };
    process.reap().await;

    result
}

#[cfg(test)]
mod cdp_integration_tests;
#[cfg(test)]
mod cdp_launch_tests;
#[cfg(test)]
mod ws_url_parse_tests;
