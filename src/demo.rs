//! Invented connections for tests and screenshots. The addresses are reserved for documentation and belong to nobody.

use std::net::IpAddr;
use std::time::{Duration, SystemTime};

use crate::capture::{Key, Socket, State, Transport};
use crate::geo::{Geo, Place};
use crate::ipfilter::{self, Scope};
use crate::settings::Home;
use crate::timing::Traffic;

struct Entry {
    program: Option<(&'static str, u32)>,
    transport: Transport,
    ip: &'static str,
    port: u16,
    city: &'static str,
    country: &'static str,
    position: (f64, f64),
    network: &'static str,
    /// How many connections at most.
    count: u16,
    /// Seconds after which it comes and goes, 0 for always there.
    period: u64,
}

#[rustfmt::skip]
const ENTRIES: &[Entry] = {
    use Transport::{Tcp, Udp};
    const FIREFOX: Option<(&str, u32)> = Some(("firefox", 4211));
    const STEAM: Option<(&str, u32)> = Some(("steam", 5120));
    const SPOTIFY: Option<(&str, u32)> = Some(("spotify", 6033));
    const DISCORD: Option<(&str, u32)> = Some(("discord", 7340));
    #[allow(clippy::too_many_arguments)] // keeps the table below readable
    const fn e(program: Option<(&'static str, u32)>, transport: Transport, ip: &'static str, port: u16, city: &'static str, country: &'static str, position: (f64, f64), network: &'static str, count: u16, period: u64) -> Entry {
        Entry { program, transport, ip, port, city, country, position, network, count, period }
    }
    &[
        e(FIREFOX, Tcp, "192.0.2.10", 443, "Frankfurt", "Germany", (50.11, 8.68), "Example CDN", 6, 0),
        e(FIREFOX, Udp, "192.0.2.11", 443, "Frankfurt", "Germany", (50.11, 8.68), "Example CDN", 3, 11),
        e(FIREFOX, Tcp, "192.0.2.20", 443, "Ashburn", "United States", (39.04, -77.49), "Example Cloud", 4, 0),
        e(FIREFOX, Udp, "2001:db8:1::20", 443, "Mountain View", "United States", (37.39, -122.08), "Example Search", 2, 17),
        e(FIREFOX, Tcp, "192.0.2.30", 80, "Paris", "France", (48.86, 2.35), "Example Hosting", 1, 13),
        e(STEAM, Tcp, "198.51.100.5", 443, "Seattle", "United States", (47.61, -122.33), "Example Games", 2, 0),
        e(STEAM, Udp, "198.51.100.6", 27015, "Stockholm", "Sweden", (59.33, 18.07), "Example Games", 1, 19),
        e(SPOTIFY, Tcp, "198.51.100.40", 4070, "Stockholm", "Sweden", (59.33, 18.07), "Example Music", 1, 0),
        e(DISCORD, Udp, "203.0.113.8", 3478, "Rotterdam", "Netherlands", (51.92, 4.48), "Example Voice", 1, 0),
        e(DISCORD, Tcp, "203.0.113.9", 443, "Sao Paulo", "Brazil", (-23.55, -46.63), "Example Chat", 1, 0),
        e(Some(("thunderbird", 8801)), Tcp, "203.0.113.20", 993, "Dublin", "Ireland", (53.35, -6.26), "Example Mail", 2, 0),
        e(Some(("ssh", 9150)), Tcp, "2001:db8:22::1", 22, "Singapore", "Singapore", (1.35, 103.82), "Example Servers", 1, 0),
        e(Some(("systemd-resolved", 612)), Udp, "203.0.113.53", 53, "Vienna", "Austria", (48.21, 16.37), "Example DNS", 1, 5),
        e(Some(("chronyd", 640)), Udp, "203.0.113.123", 123, "Prague", "Czechia", (50.08, 14.44), "Example Time", 1, 23),
        e(Some(("wg-quick", 700)), Udp, "203.0.113.200", 51820, "Tokyo", "Japan", (35.68, 139.69), "Example VPN", 1, 0),
        e(None, Tcp, "192.0.2.77", 9001, "Johannesburg", "South Africa", (-26.2, 28.05), "Example Network", 1, 0),
        e(None, Tcp, "192.0.2.78", 443, "Sydney", "Australia", (-33.87, 151.21), "Example Cloud", 2, 29),
        e(Some(("firefox", 4211)), Udp, "192.168.1.1", 53, "", "", (0.0, 0.0), "", 1, 7),
    ]
};

pub fn home() -> Home {
    Home { city: "Zurich".into(), country: "Switzerland".into(), lat: 47.37, lon: 8.55 }
}

fn traffic(position: (f64, f64), phase: u64) -> Traffic {
    let km = crate::projection::distance_km((home().lat, home().lon), position);
    let now = SystemTime::now();
    Traffic {
        round_trip: Some(Duration::from_secs_f64((5.0 + km / 100.0 * 1.5) / 1000.0)),
        sent: 2_400 + phase * 310,
        received: 48_000 + phase * 9_700,
        last_sent: now.checked_sub(Duration::from_secs(phase % 9)),
        last_received: now.checked_sub(Duration::from_secs(phase % 4)),
    }
}

/// The sockets after so many seconds. The same second always gives the same result.
pub fn sockets(second: u64) -> Vec<Socket> {
    let mut sockets = Vec::new();
    for (i, e) in ENTRIES.iter().enumerate() {
        let i = i as u64;
        for n in 0..e.count {
            let phase = second + i * 5 + u64::from(n) * 3;
            // Present for two thirds of the period.
            if e.period != 0 && phase % e.period >= e.period * 2 / 3 {
                continue;
            }
            let round = phase.checked_div(e.period).unwrap_or(0);
            let port = 40_000 + ((i * 997 + u64::from(n) * 31 + round * 7) % 20_000) as u16;
            let ip: IpAddr = e.ip.parse().expect("valid address");
            let local = if ip.is_ipv4() { "192.168.1.23" } else { "2001:db8:cafe::23" };
            sockets.push(Socket {
                key: Key {
                    transport: e.transport,
                    local: (local.parse().expect("valid address"), port),
                    remote: Some((ip, e.port)),
                    owner: None,
                },
                pid: e.program.map(|p| p.1),
                state: match e.transport {
                    Transport::Tcp if e.period != 0 && phase.is_multiple_of(e.period) => State::Opening,
                    Transport::Tcp => State::Open,
                    Transport::Udp => State::Stateless,
                },
                incoming: false,
                program: e.program.map(|p| p.0.into()),
                traffic: (e.transport == Transport::Tcp).then(|| traffic(e.position, phase)),
            });
        }
    }
    let key = Key {
        transport: Transport::Tcp,
        local: ("192.168.1.23".parse().expect("valid address"), 22),
        remote: Some(("198.51.100.90".parse().expect("valid address"), 51544)),
        owner: None,
    };
    sockets.push(Socket {
        key,
        pid: Some(811),
        state: State::Open,
        incoming: true,
        program: Some("sshd".into()),
        traffic: Some(traffic((40.42, -3.7), second)),
    });
    sockets
}

pub fn locate(ip: IpAddr) -> (Scope, Geo) {
    let place = |city: &str, country: &str, (lat, lon): (f64, f64)| Place {
        lat,
        lon,
        city: Some(city.into()),
        country: Some(country.into()),
    };
    if ipfilter::scope(ip) == Scope::Local {
        return (Scope::Local, Geo::default());
    }
    let geo = match ENTRIES.iter().find(|e| e.ip.parse() == Ok(ip)) {
        Some(e) => Geo { place: Some(place(e.city, e.country, e.position)), network: Some(e.network.into()) },
        None => Geo { place: Some(place("Madrid", "Spain", (40.42, -3.7))), network: Some("Example Telecom".into()) },
    };
    (Scope::Public, geo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documentation_and_private_addresses() {
        for second in 0..60 {
            for s in sockets(second) {
                let ip = s.key.remote.unwrap().0;
                assert!(matches!(ipfilter::scope(ip), Scope::Reserved | Scope::Local), "{ip}");
                assert!(locate(ip).0 == Scope::Local || locate(ip).1.place.is_some());
            }
        }
    }

    #[test]
    fn repeatable_and_changing() {
        let ports = |s: u64| sockets(s).iter().map(|s| s.key.local.1).collect::<Vec<_>>();
        assert_eq!(ports(5), ports(5));
        assert_ne!(ports(5), ports(12));
    }
}
