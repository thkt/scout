use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub(super) fn is_private_ip(ip: IpAddr) -> bool {
    let ipv4 = match ip {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) if v6.is_unicast_link_local() || v6.is_unique_local() => return true,
        IpAddr::V6(v6) => v6.to_ipv4().or_else(|| ipv4_behind_nat64_or_6to4(v6)),
    };
    ipv4.is_some_and(|v4| {
        v4.is_loopback()
            || v4.is_private()
            || v4.is_link_local()
            || v4.is_broadcast()
            || matches!(v4.octets(), [0, ..] | [100, 64..=127, ..])
    })
}

// source: https://www.rfc-editor.org/rfc/rfc6052#section-2.1
// source: https://www.rfc-editor.org/rfc/rfc8215#section-1
// source: https://www.rfc-editor.org/rfc/rfc3056#section-2
fn ipv4_behind_nat64_or_6to4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = v6.segments();
    let (high, low) = match segments {
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x64, 0xff9b, 1, _, _, _, high, low] => {
            (high, low)
        }
        [0x2002, high, low, ..] => (high, low),
        _ => return None,
    };
    Some(Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)))
}
