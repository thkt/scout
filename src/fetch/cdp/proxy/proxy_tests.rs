use std::future::pending;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::yield_now;
use tokio::time::{Instant, timeout};
use tracing_test::traced_test;

use super::transport::{dial_and_tunnel, dial_first_reachable};
use super::{dial_candidates, first_blocked_ip, handle_conn, spawn_ssrf_proxy};
use crate::fetch::ssrf::StaticDnsResolver;

const GREETING: [u8; 3] = [0x05, 0x01, 0x00];

fn connect_domain(domain: &str, port: u16) -> Vec<u8> {
    let mut req = vec![
        0x05,
        CMD_CONNECT,
        0x00,
        0x03,
        u8::try_from(domain.len()).unwrap(),
    ];
    req.extend_from_slice(domain.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    req
}

const CMD_CONNECT: u8 = 0x01;
const CMD_BIND: u8 = 0x02;

const ATYP_IPV4: u8 = 0x01;
const ATYP_IPV6: u8 = 0x04;
const ATYP_UNKNOWN: u8 = 0x05;

const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_NOT_ALLOWED: u8 = 0x02;
const REP_HOST_UNREACHABLE: u8 = 0x04;
const REP_COMMAND_NOT_SUPPORTED: u8 = 0x07;
const REP_ADDRESS_TYPE_NOT_SUPPORTED: u8 = 0x08;

// why-not: bytes the server never reads make macOS reset the socket, which corrupts the client's read_to_end
fn request_header_without_address(version: u8, command: u8, address_type: u8) -> [u8; 4] {
    [version, command, 0x00, address_type]
}

#[tokio::test]
async fn request_reader_consumes_one_frame_and_preserves_partial_read_diagnostics() {
    let port = 0x1234_u16;
    for (kind, address, expected) in [
        (ATYP_IPV4, vec![192, 0, 2, 7], "192.0.2.7"),
        (
            ATYP_IPV6,
            "2001:db8::7".parse::<Ipv6Addr>().unwrap().octets().to_vec(),
            "2001:db8::7",
        ),
        (0x03, b"\x04host".to_vec(), "host"),
    ] {
        let mut frame = GREETING.to_vec();
        frame.extend(request_header_without_address(5, CMD_CONNECT, kind));
        frame.extend(address);
        frame.extend(port.to_be_bytes());
        for cut in 0..=frame.len() {
            let (mut client, mut server) = duplex(64);
            client.write_all(&frame[..cut]).await.unwrap();
            if cut == frame.len() {
                client.write_all(b"X").await.unwrap();
            }
            client.shutdown().await.unwrap();
            let result = super::read_request(&mut server).await;
            if cut == frame.len() {
                let (target, parsed_port) = result.unwrap().unwrap();
                let name = match target {
                    super::Target::Ip(ip) => ip.to_string(),
                    super::Target::Domain(name) => name,
                };
                assert_eq!((name.as_str(), parsed_port), (expected, port));
                assert_eq!(server.read_u8().await.unwrap(), b'X');
            } else {
                let Err(error) = result else {
                    panic!("accepted {cut} bytes of {kind}")
                };
                assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
                assert_eq!(error.to_string(), "early eof");
            }
            drop(server);
            let mut reply = Vec::new();
            client.read_to_end(&mut reply).await.unwrap();
            let greeting = if cut >= GREETING.len() {
                &[5, 0][..]
            } else {
                &[]
            };
            assert_eq!(reply, greeting);
        }
    }
}

async fn run_proxy(resolver: StaticDnsResolver, client_bytes: &[u8]) -> Vec<u8> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let _ = handle_conn(stream, &resolver).await;
    });

    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(client_bytes).await.unwrap();
    let mut reply = Vec::new();
    client.read_to_end(&mut reply).await.unwrap();
    server.await.unwrap();
    reply
}

fn reply_for(code: u8) -> [u8; 12] {
    [5, 0, 5, code, 0, ATYP_IPV4, 0, 0, 0, 0, 0, 0]
}

#[tokio::test]
#[traced_test]
async fn domain_rejections_distinguish_blocked_and_empty_answers() {
    let metadata = "169.254.169.254".parse().unwrap();
    let public = "93.184.216.34".parse().unwrap();
    for (domain, ips, code) in [
        ("evil.test", vec![metadata], REP_NOT_ALLOWED),
        ("evil.test", vec![public, metadata], REP_NOT_ALLOWED),
        ("empty.test", vec![], REP_HOST_UNREACHABLE),
    ] {
        let frame = [GREETING.as_slice(), &connect_domain(domain, 443)].concat();
        let reply = run_proxy(StaticDnsResolver(ips), &frame).await;
        assert_eq!(reply, reply_for(code));
        if code == REP_NOT_ALLOWED {
            assert!(logs_contain("blocked connect to private IP"));
        }
    }
}

#[tokio::test]
#[traced_test]
async fn domain_resolving_to_a_public_ip_passes_validation_without_a_block_log() {
    let public: IpAddr = "93.184.216.34".parse().unwrap();

    assert!(first_blocked_ip("proxy", "example.test", &[public]).is_none());
    assert!(
        !logs_contain("blocked connect to private IP"),
        "a public IP must not log a block"
    );
}

#[tokio::test]
async fn rejected_requests_return_only_the_reply_for_the_last_completed_phase() {
    let header = request_header_without_address;
    let ipv4 = [
        header(5, CMD_CONNECT, ATYP_IPV4).as_slice(),
        &[127, 0, 0, 1, 0, 80],
    ]
    .concat();
    let ipv6 = [
        header(5, CMD_CONNECT, ATYP_IPV6).as_slice(),
        &Ipv6Addr::LOCALHOST.octets(),
        &80u16.to_be_bytes(),
    ]
    .concat();
    for (request, reply) in [
        (ipv4, reply_for(REP_NOT_ALLOWED).to_vec()),
        (ipv6, reply_for(REP_NOT_ALLOWED).to_vec()),
        (
            header(5, CMD_BIND, ATYP_IPV4).to_vec(),
            reply_for(REP_COMMAND_NOT_SUPPORTED).to_vec(),
        ),
        (
            header(5, CMD_CONNECT, ATYP_UNKNOWN).to_vec(),
            reply_for(REP_ADDRESS_TYPE_NOT_SUPPORTED).to_vec(),
        ),
        (header(4, CMD_CONNECT, ATYP_IPV4).to_vec(), vec![5, 0]),
    ] {
        let frame = [GREETING.as_slice(), &request].concat();
        assert_eq!(
            run_proxy(StaticDnsResolver::public(), &frame).await,
            reply,
            "{request:?}"
        );
    }
    assert!(
        run_proxy(StaticDnsResolver::public(), &[4, 1])
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn refused_upstream_dial_replies_general_failure() {
    let closed_port = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dial_addr = closed_port.local_addr().unwrap();
    drop(closed_port);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = dial_and_tunnel(&mut stream, &[dial_addr]).await;
    });

    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut reply = Vec::new();
    client.read_to_end(&mut reply).await.unwrap();
    server.await.unwrap();

    assert_eq!(
        reply[1], REP_GENERAL_FAILURE,
        "refused dial must reply REP_GENERAL_FAILURE"
    );
}

#[tokio::test]
async fn refused_first_address_falls_back_to_the_next_validated_address() {
    const UPSTREAM_BYTES: &[u8] = b"upstream";
    const SUCCESS_REPLY_LEN: usize = 10;

    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (mut conn, _) = upstream.accept().await.unwrap();
        conn.write_all(UPSTREAM_BYTES).await.unwrap();
    });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let freed_after_every_other_bind = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let refused_addr = freed_after_every_other_bind.local_addr().unwrap();
    drop(freed_after_every_other_bind);

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = dial_and_tunnel(&mut stream, &[refused_addr, upstream_addr]).await;
    });

    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut reply = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut reply))
        .await
        .expect("client read must finish once the upstream closes")
        .unwrap();
    drop(client);
    timeout(Duration::from_secs(5), server)
        .await
        .expect("tunnel must end after both sides close")
        .unwrap();
    timeout(Duration::from_secs(5), upstream_task)
        .await
        .expect("the reachable upstream must be dialed")
        .unwrap();

    assert_eq!(
        reply.len(),
        SUCCESS_REPLY_LEN + UPSTREAM_BYTES.len(),
        "reply must be a 10-byte SOCKS5 reply followed by the upstream bytes, got {reply:?}"
    );
    assert_eq!(
        reply[1], 0x00,
        "a reachable later address must reply REP_SUCCESS"
    );
    assert_eq!(
        &reply[SUCCESS_REPLY_LEN..],
        UPSTREAM_BYTES,
        "the tunnel must carry the reachable upstream's bytes"
    );
}

#[tokio::test]
#[traced_test]
async fn client_disconnecting_before_the_greeting_is_logged_as_a_connection_error() {
    let resolver = Arc::new(StaticDnsResolver::public());
    let (_tx, rx) = watch::channel(false);
    let (port, task) = spawn_ssrf_proxy(resolver, rx).await.unwrap();

    let client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    drop(client);

    for _ in 0..100 {
        if logs_contain("SOCKS5 proxy connection ended with error") {
            break;
        }
        yield_now().await;
    }
    task.abort();

    assert!(
        logs_contain("SOCKS5 proxy connection ended with error"),
        "an abrupt disconnect must be logged at the accept loop"
    );
}

#[tokio::test(start_paused = true)]
#[traced_test]
async fn handshake_timeout_preserves_only_the_completed_method_reply() {
    for (index, (input, expected)) in [(&[][..], &[][..]), (GREETING.as_slice(), &[5, 0])]
        .into_iter()
        .enumerate()
    {
        let (mut client, server) = duplex(64);
        client.write_all(input).await.unwrap();
        handle_conn(server, &StaticDnsResolver::public())
            .await
            .unwrap();
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, expected);
        logs_assert(|lines| {
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.contains("SOCKS5 handshake timed out"))
                    .count(),
                index + 1
            );
            Ok(())
        });
    }
}

fn candidate(last_octet: u8) -> SocketAddr {
    SocketAddr::from(([203, 0, 113, last_octet], 443))
}

async fn dial_stub(
    addr: SocketAddr,
    silent: &[SocketAddr],
    refusing: &[SocketAddr],
) -> io::Result<SocketAddr> {
    if silent.contains(&addr) {
        pending::<()>().await;
    }
    if refusing.contains(&addr) {
        return Err(io::ErrorKind::ConnectionRefused.into());
    }
    Ok(addr)
}

#[tokio::test(start_paused = true)]
async fn silent_first_address_gives_way_after_its_share_of_the_budget() {
    let (first, second) = (candidate(1), candidate(2));
    let started = Instant::now();

    let silent = [first];
    let dialed = dial_first_reachable(&[first, second], |addr| dial_stub(addr, &silent, &[])).await;

    assert_eq!(dialed, Some(second));
    assert_eq!(started.elapsed(), Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn refused_addresses_leave_their_time_to_the_remaining_ones() {
    let addrs = [candidate(1), candidate(2), candidate(3), candidate(4)];
    let started = Instant::now();

    let dialed =
        dial_first_reachable(&addrs, |addr| dial_stub(addr, &addrs[2..3], &addrs[..2])).await;

    assert_eq!(dialed, Some(addrs[3]));
    assert_eq!(
        started.elapsed(),
        Duration::from_secs(5),
        "the silent third address must get half of the untouched 10s, not a quarter"
    );
}

#[tokio::test(start_paused = true)]
async fn many_silent_addresses_keep_a_two_second_wait_and_stop_at_the_budget() {
    let addrs: Vec<SocketAddr> = (1..=16).map(candidate).collect();

    let started = Instant::now();
    let dialed = dial_first_reachable(&addrs, |addr| dial_stub(addr, &addrs[..1], &[])).await;
    assert_eq!(dialed, Some(addrs[1]));
    assert_eq!(started.elapsed(), Duration::from_secs(2));

    let started = Instant::now();
    let dialed = dial_first_reachable(&addrs, |addr| dial_stub(addr, &addrs, &[])).await;
    assert_eq!(dialed, None);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[test]
fn every_validated_ip_is_a_dial_candidate_once() {
    let (a, b): (IpAddr, IpAddr) = ([203, 0, 113, 1].into(), [203, 0, 113, 2].into());
    assert_eq!(
        dial_candidates(&[a, a, b], 443),
        [SocketAddr::new(a, 443), SocketAddr::new(b, 443)]
    );
}

#[tokio::test(start_paused = true)]
async fn dial_time_is_shared_between_distinct_addresses_in_first_seen_order() {
    let first = candidate(2);
    let second = candidate(1);
    let addrs = dial_candidates(&[first.ip(), second.ip(), first.ip()], 443);
    assert_eq!(addrs, [first, second]);
    let started = Instant::now();
    let silent = [first];
    let dialed = dial_first_reachable(&addrs, |addr| dial_stub(addr, &silent, &[])).await;
    assert_eq!(dialed, Some(second));
    assert_eq!(started.elapsed(), Duration::from_secs(5));
}
