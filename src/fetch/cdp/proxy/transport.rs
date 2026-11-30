use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};
use tracing::{debug, warn};

use super::{REP_GENERAL_FAILURE, REP_SUCCESS, handle_conn, send_reply};
use crate::fetch::ssrf::DnsResolver;

const UPSTREAM_DIAL_TIMEOUT: Duration = Duration::from_secs(10);

const MIN_DIAL_ATTEMPT: Duration = Duration::from_secs(2);

const ACCEPT_RETRY_BACKOFF: Duration = Duration::from_millis(50);

pub(in crate::fetch::cdp) async fn spawn_ssrf_proxy(
    resolver: Arc<dyn DnsResolver>,
    cancel: watch::Receiver<bool>,
) -> io::Result<(u16, JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let task = tokio::spawn(accept_loop(listener, resolver, cancel));
    Ok((port, task))
}

async fn accept_loop(
    listener: TcpListener,
    resolver: Arc<dyn DnsResolver>,
    mut cancel: watch::Receiver<bool>,
) {
    loop {
        let accepted = tokio::select! {
            biased;
            _ = cancel.wait_for(|&c| c) => break,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, _peer)) => {
                let resolver = Arc::clone(&resolver);
                tokio::spawn(async move {
                    if let Err(e) = handle_conn(stream, resolver.as_ref()).await {
                        debug!(error = %e, "SOCKS5 proxy connection ended with error");
                    }
                });
            }
            Err(e) => {
                // why-not: ending the loop on one transient EMFILE fails every later chromium subrequest
                warn!(error = %e, "SOCKS5 proxy accept failed; retrying");
                sleep(ACCEPT_RETRY_BACKOFF).await;
            }
        }
    }
}

pub(super) async fn dial_first_reachable<T, D, Fut>(dial_addrs: &[SocketAddr], dial: D) -> Option<T>
where
    D: Fn(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    let deadline = Instant::now() + UPSTREAM_DIAL_TIMEOUT;
    for (index, &addr) in dial_addrs.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let addresses_left = u32::try_from(dial_addrs.len() - index).unwrap_or(u32::MAX);
        let attempt = (remaining / addresses_left)
            .max(MIN_DIAL_ATTEMPT)
            .min(remaining);
        match timeout(attempt, dial(addr)).await {
            Ok(Ok(stream)) => return Some(stream),
            Ok(Err(e)) => debug!(%addr, error = %e, "SOCKS5 upstream dial failed"),
            Err(_) => debug!(%addr, "SOCKS5 upstream dial timed out"),
        }
    }
    None
}

pub(super) async fn dial_and_tunnel<S>(client: &mut S, dial_addrs: &[SocketAddr]) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some(mut upstream) = dial_first_reachable(dial_addrs, TcpStream::connect).await else {
        return send_reply(client, REP_GENERAL_FAILURE).await;
    };
    send_reply(client, REP_SUCCESS).await?;

    if let Err(e) = copy_bidirectional(client, &mut upstream).await {
        debug!(error = %e, "SOCKS5 tunnel closed with error");
    }
    Ok(())
}
