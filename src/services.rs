//! What a connection is probably for, judged by transport protocol and port, plus the texts that explain it.

use crate::capture::Transport;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Https,
    Http,
    Quic,
    Dns,
    Remote,
    Mail,
    Realtime,
    Vpn,
    OtherTcp,
    OtherUdp,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Https,
        Kind::Http,
        Kind::OtherTcp,
        Kind::Remote,
        Kind::Mail,
        Kind::Quic,
        Kind::Dns,
        Kind::Realtime,
        Kind::Vpn,
        Kind::OtherUdp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Https => "HTTPS",
            Kind::Http => "HTTP",
            Kind::Quic => "QUIC",
            Kind::Dns => "DNS",
            Kind::Remote => "Remote",
            Kind::Mail => "Mail",
            Kind::Realtime => "Call/Time",
            Kind::Vpn => "VPN",
            Kind::OtherTcp => "Other TCP",
            Kind::OtherUdp => "Other UDP",
        }
    }

    /// Blue and red are missing here, they stand for local and external.
    pub fn color(self) -> [u8; 3] {
        match self {
            Kind::Https => [70, 225, 240],
            Kind::Http => [255, 138, 61],
            Kind::Quic => [200, 112, 255],
            Kind::Dns => [255, 214, 64],
            Kind::Remote => [245, 240, 250],
            Kind::Mail => [240, 180, 150],
            Kind::Realtime => [40, 200, 140],
            Kind::Vpn => [165, 235, 70],
            Kind::OtherTcp => [140, 155, 175],
            Kind::OtherUdp => [255, 130, 200],
        }
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Kind::Https => {
                "Encrypted web traffic: websites, app updates and most cloud services. Others on the way can see \
                 which server you talk to, but not what is said."
            }
            Kind::Http => {
                "Unencrypted web traffic. Everyone on the way could read it. Today it is mostly used for redirects \
                 to HTTPS, certificate checks and some update downloads that are signed separately."
            }
            Kind::Quic => {
                "HTTP/3, the newest version of the web protocol. It runs over UDP and does encryption and delivery \
                 checks itself, so pages start loading faster than over TCP."
            }
            Kind::Dns => {
                "The phone book of the internet: turns a name like example.org into the IP address your PC needs. \
                 This happens before almost every other connection."
            }
            Kind::Remote => "Remote control of another computer, for example SSH for a terminal or RDP for a desktop.",
            Kind::Mail => "An e-mail program sending mail (SMTP) or fetching it (IMAP, POP3).",
            Kind::Realtime => {
                "Something where timing matters: voice and video calls (STUN/TURN help both sides find each other) \
                 or setting the clock (NTP)."
            }
            Kind::Vpn => {
                "A VPN tunnel. All traffic inside it leaves the internet at the VPN server, so the real destinations \
                 are hidden from this map."
            }
            Kind::OtherTcp => {
                "A TCP connection on a port without a common meaning. Games, chats and sync tools do this."
            }
            Kind::OtherUdp => {
                "UDP traffic on a port without a common meaning, typical for games, calls and peer-to-peer."
            }
        }
    }
}

/// Well-known name of a port, if there is one.
pub fn port_name(transport: Transport, port: u16) -> Option<(&'static str, Kind)> {
    use Transport::{Tcp, Udp};
    Some(match (transport, port) {
        (Tcp, 443 | 8443) => ("HTTPS", Kind::Https),
        (Udp, 443) => ("QUIC / HTTP/3", Kind::Quic),
        (Tcp, 80 | 8080) => ("HTTP", Kind::Http),
        (_, 53) => ("DNS", Kind::Dns),
        (_, 853) => ("DNS, encrypted", Kind::Dns),
        (Udp, 5353) => ("mDNS, finds devices nearby", Kind::Dns),
        (Tcp, 22) => ("SSH", Kind::Remote),
        (Tcp, 23) => ("Telnet", Kind::Remote),
        (_, 3389) => ("Remote Desktop", Kind::Remote),
        (Tcp, 5900..=5903) => ("VNC", Kind::Remote),
        (Tcp, 25 | 465 | 587) => ("SMTP, sends mail", Kind::Mail),
        (Tcp, 143 | 993) => ("IMAP, reads mail", Kind::Mail),
        (Tcp, 110 | 995) => ("POP3, fetches mail", Kind::Mail),
        (Udp, 123) => ("NTP, sets the clock", Kind::Realtime),
        (_, 3478..=3481 | 5349) | (Udp, 19302..=19309) => ("STUN/TURN, calls", Kind::Realtime),
        (Udp, 51820) => ("WireGuard VPN", Kind::Vpn),
        (_, 1194) => ("OpenVPN", Kind::Vpn),
        (Udp, 500 | 4500) => ("IPsec VPN", Kind::Vpn),
        (Tcp, 21) => ("FTP", Kind::OtherTcp),
        (Tcp, 445) => ("SMB, shared folders", Kind::OtherTcp),
        (Tcp, 1883 | 8883) => ("MQTT, smart home", Kind::OtherTcp),
        (Tcp, 5222 | 5223) => ("XMPP / push messages", Kind::OtherTcp),
        (Tcp, 5228..=5230) => ("Google push messages", Kind::OtherTcp),
        (Tcp, 6667 | 6697) => ("IRC chat", Kind::OtherTcp),
        (Tcp, 9418) => ("Git", Kind::OtherTcp),
        (Udp, 1900) => ("SSDP, finds devices nearby", Kind::OtherUdp),
        _ => return None,
    })
}

/// `service_port` is the port on the side that was called: remote for outgoing, local for incoming connections.
pub fn kind(transport: Transport, service_port: u16) -> Kind {
    port_name(transport, service_port).map_or(
        match transport {
            Transport::Tcp => Kind::OtherTcp,
            Transport::Udp => Kind::OtherUdp,
        },
        |(_, kind)| kind,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_matters() {
        assert_eq!(kind(Transport::Tcp, 443), Kind::Https);
        assert_eq!(kind(Transport::Udp, 443), Kind::Quic);
        assert_eq!(kind(Transport::Tcp, 40000), Kind::OtherTcp);
        assert_eq!(kind(Transport::Udp, 40000), Kind::OtherUdp);
        assert_eq!(kind(Transport::Udp, 53), Kind::Dns);
    }

    #[test]
    fn colors_are_distinct() {
        for (i, a) in Kind::ALL.iter().enumerate() {
            for b in &Kind::ALL[i + 1..] {
                let d: i32 = a.color().iter().zip(b.color()).map(|(x, y)| (*x as i32 - y as i32).abs()).sum();
                assert!(d > 60, "{a:?} and {b:?} look alike");
            }
        }
    }
}
