// Compare the shared classifier to the original branches on every address.
#[path = "../src/fetch/ssrf/ip.rs"]
mod ip;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn previous_ipv4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || octets[0] == 0
        || v4.is_broadcast()
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

#[kani::proof]
fn ipv4_policy_agrees() {
    let v4 = Ipv4Addr::from(kani::any::<[u8; 4]>());
    assert_eq!(ip::is_private_ip(IpAddr::V4(v4)), previous_ipv4(v4));
}

#[kani::proof]
fn ipv6_policy_agrees() {
    let v6 = Ipv6Addr::from(kani::any::<[u8; 16]>());
    let embedded = v6.to_ipv4().or_else(|| {
        let (high, low) = match v6.segments() {
            [0x64, 0xff9b, 0, 0, 0, 0, h, l] | [0x64, 0xff9b, 1, _, _, _, h, l] => (h, l),
            [0x2002, h, l, ..] => (h, l),
            _ => return None,
        };
        Some(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)))
    });
    let previous = v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_unicast_link_local()
        || v6.is_unique_local()
        || embedded.is_some_and(previous_ipv4);
    assert_eq!(ip::is_private_ip(IpAddr::V6(v6)), previous);
}
