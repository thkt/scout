use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use tracing::debug;

use crate::fetch::ssrf::{DnsResolver, first_blocked_ip};

#[cfg(test)]
mod proxy_tests;
mod transport;

#[cfg_attr(not(feature = "js-rendering"), allow(unused_imports))]
pub(in crate::fetch::cdp) use transport::spawn_ssrf_proxy;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

// source: https://www.rfc-editor.org/rfc/rfc1928#section-3
const SOCKS5_VERSION: u8 = 0x05;
const METHOD_NO_AUTH: u8 = 0x00;
const METHOD_UNACCEPTABLE: u8 = 0xff;

// source: https://www.rfc-editor.org/rfc/rfc1928#section-4
const CMD_CONNECT: u8 = 0x01;
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

// source: https://www.rfc-editor.org/rfc/rfc1928#section-6
const REP_SUCCESS: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_NOT_ALLOWED: u8 = 0x02;
const REP_HOST_UNREACHABLE: u8 = 0x04;
const REP_CMD_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDR_NOT_SUPPORTED: u8 = 0x08;

enum Target {
    Ip(IpAddr),
    Domain(String),
}

async fn handle_conn<S>(mut stream: S, resolver: &dyn DnsResolver) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (target, port) = match timeout(HANDSHAKE_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(Some(parsed))) => parsed,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(e)) => return Err(e),
        Err(_elapsed) => {
            debug!("SOCKS5 handshake timed out");
            return Ok(());
        }
    };

    let (host_label, ips): (String, Vec<IpAddr>) = match target {
        Target::Ip(ip) => (ip.to_string(), vec![ip]),
        Target::Domain(domain) => match resolver.lookup(&domain, port).await {
            Ok(ips) if !ips.is_empty() => (domain, ips),
            Ok(_) | Err(_) => return send_reply(&mut stream, REP_HOST_UNREACHABLE).await,
        },
    };

    if first_blocked_ip("proxy", &host_label, &ips).is_some() {
        return send_reply(&mut stream, REP_NOT_ALLOWED).await;
    }

    transport::dial_and_tunnel(&mut stream, &dial_candidates(&ips, port)).await
}

fn dial_candidates(ips: &[IpAddr], port: u16) -> Vec<SocketAddr> {
    let mut candidates: Vec<SocketAddr> = Vec::with_capacity(ips.len());
    for &ip in ips {
        let addr = SocketAddr::new(ip, port);
        if !candidates.contains(&addr) {
            candidates.push(addr);
        }
    }
    candidates
}

async fn read_bytes<const N: usize>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn read_request<S>(stream: &mut S) -> io::Result<Option<(Target, u16)>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let [version, count] = read_bytes(stream).await?;
    if version != SOCKS5_VERSION {
        return Ok(None);
    }
    let mut methods = vec![0u8; usize::from(count)];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&METHOD_NO_AUTH) {
        stream
            .write_all(&[SOCKS5_VERSION, METHOD_UNACCEPTABLE])
            .await?;
        return Ok(None);
    }
    stream.write_all(&[SOCKS5_VERSION, METHOD_NO_AUTH]).await?;

    let [version, command, _, address_type] = read_bytes(stream).await?;
    if version != SOCKS5_VERSION {
        return Ok(None);
    }
    if command != CMD_CONNECT {
        send_reply(stream, REP_CMD_NOT_SUPPORTED).await?;
        return Ok(None);
    }
    let target = match address_type {
        ATYP_IPV4 => Target::Ip(IpAddr::from(read_bytes::<4>(stream).await?)),
        ATYP_IPV6 => Target::Ip(IpAddr::from(read_bytes::<16>(stream).await?)),
        ATYP_DOMAIN => {
            let [len] = read_bytes(stream).await?;
            let mut name = vec![0u8; usize::from(len)];
            stream.read_exact(&mut name).await?;
            Target::Domain(String::from_utf8_lossy_owned(name))
        }
        _ => {
            send_reply(stream, REP_ADDR_NOT_SUPPORTED).await?;
            return Ok(None);
        }
    };
    let port = u16::from_be_bytes(read_bytes(stream).await?);
    Ok(Some((target, port)))
}

async fn send_reply<S>(stream: &mut S, rep: u8) -> io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let reply = [SOCKS5_VERSION, rep, 0x00, ATYP_IPV4, 0, 0, 0, 0, 0, 0];
    stream.write_all(&reply).await
}
