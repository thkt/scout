use crate::test_support::log_events;
use std::future::pending;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex, join};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::yield_now;
use tokio::time::{Instant, timeout};
use tracing_test::traced_test;

use super::transport::{dial_and_tunnel, dial_first_reachable};
use super::{dial_candidates, first_blocked_ip, handle_conn, spawn_ssrf_proxy};
use crate::fetch::ssrf::StaticDnsResolver;

const GREETING: [u8; 3] = [0x05, 0x01, 0x00];

fn connect_request(kind: u8, address: &[u8], port: u16) -> Vec<u8> {
    let header = request_header_without_address(5, CMD_CONNECT, kind);
    [header.as_slice(), address, &port.to_be_bytes()].concat()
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
        let request = connect_request(kind, &address, port);
        let frame = [GREETING.as_slice(), &request].concat();
        for cut in 0..=frame.len() {
            let mut input = frame[..cut].to_vec();
            if cut == frame.len() {
                input.push(b'X');
            }
            let mut server = join(input.as_slice(), Vec::new());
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
            let (_, reply) = server.into_inner();
            let greeting = if cut >= GREETING.len() {
                &[5, 0][..]
            } else {
                &[]
            };
            assert_eq!(reply, greeting);
        }
    }
}

#[tokio::test]
async fn only_an_offered_no_auth_method_allows_the_request_phase() {
    for (methods, selected) in [(&[2][..], 255), (&[], 255), (&[2, 0], 0), (&[0, 2], 0)] {
        let header = [5, u8::try_from(methods.len()).unwrap()];
        let request = [4, 1, 0, 1];
        let input = [header.as_slice(), methods, &request].concat();
        let mut stream = join(input.as_slice(), Vec::new());
        assert!(super::read_request(&mut stream).await.unwrap().is_none());
        let (unread, reply) = stream.into_inner();
        assert_eq!(unread, if selected == 255 { &request[..] } else { &[] });
        assert_eq!(reply, [5, selected]);
    }
}

async fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connect = TcpStream::connect(listener.local_addr().unwrap());
    let (client, (peer, _)) = tokio::try_join!(connect, listener.accept()).unwrap();
    (client, peer)
}

async fn refused_address() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
}

async fn run_proxy(resolver: StaticDnsResolver, client_bytes: &[u8]) -> Vec<u8> {
    let (mut client, stream) = tcp_pair().await;
    let server = tokio::spawn(async move { handle_conn(stream, &resolver).await });
    client.write_all(client_bytes).await.unwrap();
    let mut reply = Vec::new();
    client.read_to_end(&mut reply).await.unwrap();
    let _ = server.await.unwrap();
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
        let length = u8::try_from(domain.len()).unwrap();
        let address = [[length].as_slice(), domain.as_bytes()].concat();
        let request = connect_request(0x03, &address, 443);
        let frame = [GREETING.as_slice(), &request].concat();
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
    let ipv4 = connect_request(ATYP_IPV4, &[127, 0, 0, 1], 80);
    let ipv6 = connect_request(ATYP_IPV6, &Ipv6Addr::LOCALHOST.octets(), 80);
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
    assert_eq!(
        run_proxy(StaticDnsResolver::public(), &[5, 1, 2]).await,
        [5, 255]
    );
}

#[tokio::test]
async fn refused_upstream_dial_replies_general_failure() {
    let (mut client, mut stream) = tcp_pair().await;
    let dial_addr = refused_address().await;
    let server = tokio::spawn(async move { dial_and_tunnel(&mut stream, &[dial_addr]).await });
    let mut reply = Vec::new();
    client.read_to_end(&mut reply).await.unwrap();
    server.await.unwrap().unwrap();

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

    let (mut client, mut stream) = tcp_pair().await;
    let refused_addr = refused_address().await;
    let server = tokio::spawn(async move {
        let _ = dial_and_tunnel(&mut stream, &[refused_addr, upstream_addr]).await;
    });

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
        let expected = index + 1;
        logs_assert(log_events(
            ["SOCKS5 handshake timed out"],
            expected..=expected,
        ));
    }
}

fn candidate(last_octet: u8) -> SocketAddr {
    SocketAddr::from(([203, 0, 113, last_octet], 443))
}

async fn assert_dial(
    candidates: &[SocketAddr],
    silent: &[SocketAddr],
    refusing: &[SocketAddr],
    expected: Option<SocketAddr>,
    seconds: u64,
) {
    let started = Instant::now();
    let result = dial_first_reachable(candidates, async |addr| {
        if silent.contains(&addr) {
            pending::<()>().await;
        }
        if refusing.contains(&addr) {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        Ok(addr)
    })
    .await;
    assert_eq!(result, expected);
    assert_eq!(started.elapsed(), Duration::from_secs(seconds));
}

#[tokio::test(start_paused = true)]
async fn silent_first_address_gives_way_after_its_share_of_the_budget() {
    let addresses = [candidate(1), candidate(2)];
    assert_dial(&addresses, &addresses[..1], &[], Some(addresses[1]), 5).await;
}

#[tokio::test(start_paused = true)]
async fn refused_addresses_leave_their_time_to_the_remaining_ones() {
    let addrs = [candidate(1), candidate(2), candidate(3), candidate(4)];
    assert_dial(&addrs, &addrs[2..3], &addrs[..2], Some(addrs[3]), 5).await;
}

#[tokio::test(start_paused = true)]
async fn many_silent_addresses_keep_a_two_second_wait_and_stop_at_the_budget() {
    let addrs: Vec<_> = (1..=16).map(candidate).collect();
    assert_dial(&addrs, &addrs[..1], &[], Some(addrs[1]), 2).await;
    assert_dial(&addrs, &addrs, &[], None, 10).await;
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
    assert_dial(&addrs, &[first], &[], Some(second), 5).await;
}
