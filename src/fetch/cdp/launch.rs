use std::future::Future;
use std::io;
use std::mem::DropGuard;
use std::net::SocketAddrV4;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use tempfile::{Builder, TempDir};
use tokio::io::{AsyncBufRead, BufReader};
use tokio::process::{Child as TokioChild, ChildStderr, Command as TokioCommand};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use tracing::warn;

use super::{BrowserError, binary, connection, proxy};
use crate::fetch::BROWSER_CLOSE_TIMEOUT;
use crate::fetch::ssrf::{self, ValidatedUrl};

#[derive(Clone, Copy)]
enum Browser<'a> {
    Chromium(&'a Path),
    Lightpanda(&'a Path),
}

fn browser_command(browser: Browser<'_>, profile: &Path, proxy_port: u16) -> TokioCommand {
    use std::process::Stdio;
    let mut cmd = match browser {
        Browser::Lightpanda(path) => {
            let mut cmd = TokioCommand::new(path);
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
            cmd
        }
        Browser::Chromium(browser) => {
            let mut cmd = TokioCommand::new(browser);
            cmd.arg("--remote-debugging-port=0")
                .arg(format!("--user-data-dir={}", profile.display()))
                .args([
                    "--headless=new",
                    "--use-mock-keychain",
                    "--disable-webrtc",
                    "--disable-background-networking",
                    "--disable-features=DnsOverHttps",
                    "--disable-domain-reliability",
                    "--no-pings",
                    "--disable-extensions",
                    "--no-first-run",
                    "--disable-default-apps",
                ])
                .arg(format!("--proxy-server=socks5://127.0.0.1:{proxy_port}"))
                // source: https://chromium.googlesource.com/chromium/src/+/HEAD/net/docs/proxy.md
                .args(["--proxy-bypass-list=<-loopback>", "--disable-quic"]);
            cmd
        }
    };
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
        )
        .await;
    }
}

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
            *armed = kill_needs_retry(pgid, signal);
        }
    }
    match timeout(CHILD_EXIT_TIMEOUT, wait).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => warn!(error = %e, pgid = %pgid, "browser child.wait() failed during reap"),
        Err(_) => {
            warn!(timeout_secs = CHILD_EXIT_TIMEOUT.as_secs(), pgid = %pgid, "browser child did not exit within timeout after SIGKILL")
        }
    }
}

fn kill_needs_retry(pgid: Pid, signal: impl FnOnce(Pid, Signal) -> Result<(), Errno>) -> bool {
    match signal(pgid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => false,
        Err(e) => {
            warn!(error = %e, pgid = %pgid, "killpg SIGKILL failed");
            true
        }
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        if self.group_armed {
            kill_needs_retry(self.pgid, kill_process_group);
        }
    }
}

fn spawn_browser_pgroup(
    browser: Browser<'_>,
    proxy_port: u16,
) -> Result<(BrowserProcess, BufReader<ChildStderr>), BrowserError> {
    let user_data_dir = Builder::new()
        .prefix("scout-browser-")
        .tempdir()
        .map_err(|e| BrowserError::ProcessFailed(format!("create browser profile dir: {e}")))?;
    let name = match browser {
        Browser::Chromium(_) => "chromium",
        Browser::Lightpanda(_) => "lightpanda",
    };
    let child = browser_command(browser, user_data_dir.path(), proxy_port)
        .spawn()
        .map_err(|e| BrowserError::ProcessFailed(format!("spawn {name}: {e}")))?;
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
        if let Some((_, ws)) = line.rsplit_once("listening on ")
            && ws.starts_with("ws")
            && ws.contains("devtools/browser")
        {
            return Ok(ws.trim().to_owned());
        }
    }
    Err(BrowserError::ProcessFailed(
        "browser exited before announcing DevTools URL".into(),
    ))
}

pub(crate) const CDP_TIMEOUT: Duration = Duration::from_secs(60);

pub(in crate::fetch) async fn fetch_with_cdp(
    url: &ValidatedUrl,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
) -> Result<String, BrowserError> {
    let path;
    let browser = if let Some(value) = env::var_os("SCOUT_LIGHTPANDA") {
        path = fs::canonicalize(&value)
            .map_err(|e| BrowserError::LightpandaUnavailable(e.to_string()))?;
        Browser::Lightpanda(&path)
    } else {
        path = binary::resolve_browser_binary()?;
        Browser::Chromium(&path)
    };
    fetch_with_cdp_with(url, browser, resolver, cancel).await
}

async fn fetch_with_cdp_with(
    url: &ValidatedUrl,
    browser: Browser<'_>,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
) -> Result<String, BrowserError> {
    let (proxy_port, proxy_task) =
        proxy::spawn_ssrf_proxy(Arc::clone(&resolver), cancel.subscribe())
            .await
            .map_err(|e| BrowserError::ProcessFailed(format!("spawn SSRF proxy: {e}")))?;

    let _abort_proxy_after_browser_drops = DropGuard::new(proxy_task, |task| task.abort());

    let (mut process, reader) = spawn_browser_pgroup(browser, proxy_port)?;

    let connection = connection::Connection::from_announcement(reader, resolver).await;
    let mut rx;
    let result = match connection {
        Err(error) => Err(error),
        Ok(mut connection) => {
            rx = cancel.subscribe();
            let result = tokio::select! {
                biased;
                _ = rx.wait_for(|&cancelled| cancelled) => Err(BrowserError::Cancelled),
                r = timeout(CDP_TIMEOUT, connection.navigate(url)) => {
                    r.unwrap_or(Err(BrowserError::TimedOut))
                }
            };

            if matches!(browser, Browser::Chromium(_)) {
                match timeout(BROWSER_CLOSE_TIMEOUT, connection.close()).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => {
                        warn!(target: "scout::fetch::cdp", error = ?e, "CDP browser.close() returned error")
                    }
                    Err(_) => warn!(
                        target: "scout::fetch::cdp",
                        timeout_secs = BROWSER_CLOSE_TIMEOUT.as_secs(),
                        "CDP browser.close() exceeded timeout; falling back to process group cleanup"
                    ),
                }
            }
            result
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
