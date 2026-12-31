//! Decides which addresses are on the public internet and may appear on the map.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// This computer itself.
    Loopback,
    /// Home or company network, link-local and carrier-grade NAT.
    Local,
    /// Multicast and broadcast: one packet for several receivers.
    Multicast,
    /// Unspecified, documentation, benchmarking and other addresses without a real peer.
    Reserved,
    Public,
}

pub fn scope(ip: IpAddr) -> Scope {
    match ip.to_canonical() {
        IpAddr::V4(v4) => scope_v4(v4),
        IpAddr::V6(v6) => scope_v6(v6),
    }
}

fn scope_v4(ip: Ipv4Addr) -> Scope {
    let [a, b, c, _] = ip.octets();
    match (a, b, c) {
        (127, ..) => Scope::Loopback,
        (255, 255, 255) if ip.is_broadcast() => Scope::Multicast,
        (224..=239, ..) => Scope::Multicast,
        (10, ..) | (192, 168, _) | (172, 16..=31, _) | (169, 254, _) | (100, 64..=127, _) => Scope::Local,
        (0, ..) | (240.., ..) | (198, 18..=19, _) => Scope::Reserved,
        (192, 0, 0) | (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => Scope::Reserved,
        _ => Scope::Public,
    }
}

fn scope_v6(ip: Ipv6Addr) -> Scope {
    let s = ip.segments();
    if ip.is_loopback() {
        Scope::Loopback
    } else if ip.is_multicast() {
        Scope::Multicast
    } else if s[0] & 0xfe00 == 0xfc00 || s[0] & 0xffc0 == 0xfe80 || s[0] & 0xffc0 == 0xfec0 {
        Scope::Local
    } else if let Some(v4) = nat64(ip) {
        scope_v4(v4)
    } else if s[0] & 0xe000 != 0x2000 || (s[0] == 0x2001 && s[1] == 0x0db8) || (s[0] == 0x3fff && s[1] < 0x1000) {
        // Only 2000::/3 is handed out for the internet; 2001:db8::/32 and 3fff::/20 are for documentation.
        Scope::Reserved
    } else {
        Scope::Public
    }
}

/// IPv4 address inside the NAT64 prefix 64:ff9b::/96.
fn nat64(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = ip.segments();
    (s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]).then(|| {
        let o = ip.octets();
        Ipv4Addr::new(o[12], o[13], o[14], o[15])
    })
}

/// The address to look up in the location database.
pub fn lookup_address(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => nat64(v6).map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(expected: Scope, addresses: &[&str]) {
        for a in addresses {
            assert_eq!(scope(a.parse().unwrap()), expected, "{a}");
        }
    }

    #[test]
    fn public() {
        check(
            Scope::Public,
            &["8.8.8.8", "1.1.1.1", "172.15.0.1", "172.32.0.1", "100.63.0.1", "100.128.0.1", "192.169.0.1"],
        );
        check(
            Scope::Public,
            &["2001:4860:4860::8888", "2620:fe::fe", "2a00:1450::1", "::ffff:8.8.8.8", "64:ff9b::808:808"],
        );
    }

    #[test]
    fn local() {
        check(Scope::Local, &["10.0.0.1", "172.16.0.1", "172.31.255.255", "192.168.1.1", "169.254.1.1", "100.64.0.1"]);
        check(Scope::Local, &["fe80::1", "fd00::1", "fc00::1", "::ffff:192.168.1.1", "64:ff9b::a00:1"]);
    }

    #[test]
    fn loopback_and_multicast() {
        check(Scope::Loopback, &["127.0.0.1", "127.5.5.5", "::1", "::ffff:127.0.0.1"]);
        check(Scope::Multicast, &["224.0.0.251", "239.255.255.250", "255.255.255.255", "ff02::fb"]);
    }

    #[test]
    fn reserved() {
        check(Scope::Reserved, &["0.0.0.0", "192.0.2.1", "198.51.100.7", "203.0.113.9", "198.18.0.1", "240.0.0.1"]);
        check(Scope::Reserved, &["::", "2001:db8::1", "3fff::1", "100::1"]);
    }

    #[test]
    fn nat64_is_looked_up_as_ipv4() {
        assert_eq!(lookup_address("64:ff9b::808:808".parse().unwrap()), "8.8.8.8".parse::<IpAddr>().unwrap());
        assert_eq!(lookup_address("::ffff:9.9.9.9".parse().unwrap()), "9.9.9.9".parse::<IpAddr>().unwrap());
    }
}
