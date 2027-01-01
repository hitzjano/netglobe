//! Follows connections over time and combines them into arcs.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime};

use crate::capture::{Key, Socket, State, Transport};
use crate::geo::{Geo, Place};
use crate::ipfilter::Scope;
use crate::services::{self, Kind};
use crate::timing::Traffic;

/// How long a new connection glows and an ended one stays visible.
pub const GLOW: Duration = Duration::from_millis(2500);
pub const FADE: Duration = Duration::from_secs(4);

pub const UNKNOWN: &str = "unknown";

#[derive(Clone, Debug)]
pub struct Connection {
    pub id: u64,
    pub key: Key,
    pub pid: Option<u32>,
    pub program: Option<String>,
    pub state: State,
    pub incoming: bool,
    pub scope: Scope,
    pub kind: Kind,
    pub geo: Geo,
    pub since: Instant,
    /// It was there before netglobe looked for the first time, so its real age is unknown.
    pub preexisting: bool,
    pub ended: Option<Instant>,
    /// Time of day when netglobe noticed it.
    pub noticed: SystemTime,
    pub traffic: Option<Traffic>,
    /// Travel time there and back, measured with a ping.
    pub ping: Option<Duration>,
}

impl Connection {
    pub fn program(&self) -> &str {
        self.program.as_deref().unwrap_or(UNKNOWN)
    }

    /// Travel time there and back.
    pub fn round_trip(&self) -> Option<Duration> {
        self.traffic.and_then(|t| t.round_trip).or(self.ping)
    }

    pub fn age(&self, now: Instant) -> Duration {
        self.ended.unwrap_or(now).saturating_duration_since(self.since)
    }

    /// 1 for a brand new connection, 0 after the glow.
    pub fn glow(&self, now: Instant) -> f32 {
        if self.preexisting { 0.0 } else { 1.0 - fraction(now.saturating_duration_since(self.since), GLOW) }
    }

    /// 1 while the connection exists, then down to 0.
    pub fn opacity(&self, now: Instant) -> f32 {
        self.ended.map_or(1.0, |e| 1.0 - fraction(now.saturating_duration_since(e), FADE))
    }
}

/// The port that tells the purpose: ours for incoming connections and UDP without a known peer.
fn service_port(key: &Key, incoming: bool) -> u16 {
    match key.remote {
        Some((_, port)) if !incoming => port,
        _ => key.local.1,
    }
}

fn fraction(elapsed: Duration, whole: Duration) -> f32 {
    (elapsed.as_secs_f32() / whole.as_secs_f32()).min(1.0)
}

#[derive(Default)]
pub struct Tracker {
    connections: HashMap<Key, Connection>,
    next_id: u64,
}

impl Tracker {
    /// Takes over the current sockets and returns all connections including the fading ones, oldest first.
    pub fn update(
        &mut self,
        sockets: Vec<Socket>,
        now: Instant,
        mut locate: impl FnMut(IpAddr) -> (Scope, Geo),
    ) -> Vec<Connection> {
        let first = self.next_id == 0;
        self.next_id = self.next_id.max(1);
        let mut alive: HashMap<Key, Socket> = sockets.into_iter().map(|s| (s.key.clone(), s)).collect();
        self.connections.retain(|key, c| {
            match alive.remove(key) {
                // The same address pair again after the end is a new connection.
                Some(socket) if c.ended.is_some() => {
                    alive.insert(key.clone(), socket);
                    return false;
                }
                Some(socket) => {
                    c.state = socket.state;
                    c.traffic = socket.traffic.or(c.traffic);
                    // A closing connection loses its process, keep what was known.
                    if socket.pid.is_some() {
                        c.pid = socket.pid;
                        c.program = socket.program.or(c.program.take());
                    }
                    if let Some((ip, _)) = key.remote {
                        (c.scope, c.geo) = locate(ip);
                    }
                }
                None => {
                    c.ended.get_or_insert(now);
                }
            }
            c.ended.is_none_or(|e| now.saturating_duration_since(e) < FADE)
        });
        for (key, s) in alive {
            // Already being torn down and without an owner: nothing useful to show.
            if s.state == State::Closing && s.pid.is_none() {
                continue;
            }
            let (scope, geo) =
                key.remote.map_or_else(|| (crate::ipfilter::scope(key.local.0), Geo::default()), |(ip, _)| locate(ip));
            let connection = Connection {
                id: self.next_id,
                kind: services::kind(key.transport, service_port(&key, s.incoming)),
                pid: s.pid,
                program: s.program,
                state: s.state,
                incoming: s.incoming,
                scope,
                geo,
                since: now,
                preexisting: first,
                ended: None,
                noticed: SystemTime::now(),
                traffic: s.traffic,
                ping: None,
                key: key.clone(),
            };
            self.next_id += 1;
            self.connections.insert(key, connection);
        }
        let mut all: Vec<_> = self.connections.values().cloned().collect();
        all.sort_by_key(|c| c.id);
        all
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ColorBy {
    /// This PC and the home network blue, the internet red.
    Side,
    Protocol,
    Program,
}

/// Where the other end is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    /// This PC itself or a device in the home network.
    Local,
    External,
}

impl Side {
    pub fn of(scope: Scope) -> Self {
        match scope {
            Scope::Loopback | Scope::Local | Scope::Multicast => Side::Local,
            Scope::Public | Scope::Reserved => Side::External,
        }
    }

    pub fn color(self) -> [u8; 3] {
        match self {
            Side::Local => [64, 150, 255],
            Side::External => [255, 56, 68],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Side::Local => "Local",
            Side::External => "External",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    /// TCP and UDP stay apart, because one is a solid line and the other a dashed one.
    Side(Side, Transport),
    Kind(Kind),
    Program(Option<String>),
}

impl Category {
    pub fn of(c: &Connection, by: ColorBy) -> Self {
        match by {
            ColorBy::Side => Category::Side(Side::of(c.scope), c.key.transport),
            ColorBy::Protocol => Category::Kind(c.kind),
            ColorBy::Program => Category::Program(c.program.clone()),
        }
    }

    pub fn color(&self, programs: &ProgramColors) -> [u8; 3] {
        match self {
            Category::Side(side, _) => side.color(),
            Category::Kind(kind) => kind.color(),
            Category::Program(name) => programs.get(name.as_deref()),
        }
    }
}

/// Gives every program its own color. The name decides the first choice, so a program usually keeps its color after a
/// restart; if that is taken by another one, the next free color is used.
#[derive(Default)]
pub struct ProgramColors {
    slots: HashMap<String, usize>,
}

impl ProgramColors {
    /// 15 hues, once strong and once light.
    const SLOTS: usize = 30;
    const UNKNOWN: [u8; 3] = [140, 146, 156];

    pub fn assign(&mut self, name: &str) {
        if self.slots.contains_key(name) {
            return;
        }
        let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let wish = (hash ^ (hash >> 15)) as usize % Self::SLOTS;
        // With more programs than colors, sharing is unavoidable. 7 has no common factor with 30, so all are tried.
        let free =
            (0..Self::SLOTS).map(|i| (wish + i * 7) % Self::SLOTS).find(|s| !self.slots.values().any(|u| u == s));
        self.slots.insert(name.to_owned(), free.unwrap_or(wish));
    }

    pub fn get(&self, name: Option<&str>) -> [u8; 3] {
        let Some(slot) = name.and_then(|n| self.slots.get(n)) else { return Self::UNKNOWN };
        let hue = (slot / 2) as f32 * 24.0 / 60.0;
        let low = if slot % 2 == 0 { 60.0 } else { 160.0 };
        let part = |offset: f32| {
            let distance = ((hue + offset).rem_euclid(6.0) - 3.0).abs();
            (low + (250.0 - low) * (distance - 1.0).clamp(0.0, 1.0)) as u8
        };
        [part(0.0), part(4.0), part(2.0)]
    }
}

/// Position rounded to a tenth of a degree, about 10 km.
pub type Spot = (i32, i32);

pub fn spot(place: &Place) -> Spot {
    ((place.lat * 10.0).round() as i32, (place.lon * 10.0).round() as i32)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GroupKey {
    pub spot: Spot,
    pub category: Category,
}

/// All connections of one color to one place, drawn as a single arc.
#[derive(Clone, Debug)]
pub struct Group {
    pub key: GroupKey,
    pub place: Place,
    /// Indices into the list of connections.
    pub members: Vec<usize>,
    /// Number of the arc among those to the same place.
    pub lane: usize,
    pub only_udp: bool,
    pub only_incoming: bool,
}

pub fn group<'a>(connections: impl Iterator<Item = (usize, &'a Connection)>, by: ColorBy) -> Vec<Group> {
    let mut groups: HashMap<GroupKey, Group> = HashMap::new();
    for (index, c) in connections {
        let Some(place) = c.geo.place.as_ref().filter(|_| c.scope == Scope::Public) else { continue };
        let key = GroupKey { spot: spot(place), category: Category::of(c, by) };
        let g = groups.entry(key.clone()).or_insert_with(|| Group {
            key,
            place: place.clone(),
            members: Vec::new(),
            lane: 0,
            only_udp: true,
            only_incoming: true,
        });
        g.members.push(index);
        g.only_udp &= c.key.transport == Transport::Udp;
        g.only_incoming &= c.incoming;
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by(|a, b| (a.key.spot, &a.key.category).cmp(&(b.key.spot, &b.key.category)));
    for i in 1..groups.len() {
        if groups[i].key.spot == groups[i - 1].key.spot {
            groups[i].lane = groups[i - 1].lane + 1;
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(program: Option<&str>, transport: Transport, remote: &str) -> Socket {
        let pid = program.map(|p| p.len() as u32);
        Socket {
            key: Key {
                transport,
                local: ("192.168.1.2".parse().unwrap(), 50000),
                remote: Some((remote.parse().unwrap(), 443)),
                owner: None,
            },
            pid,
            state: State::Open,
            incoming: false,
            program: program.map(Into::into),
            traffic: None,
        }
    }

    /// Third number of the address decides the place.
    fn locate(ip: IpAddr) -> (Scope, Geo) {
        let IpAddr::V4(v4) = ip else { panic!() };
        let lat = f64::from(v4.octets()[2]) + f64::from(v4.octets()[3]) / 1000.0;
        let place = Place { lat, lon: 10.0, city: Some("X".into()), country: None };
        (crate::ipfilter::scope(ip), Geo { place: Some(place), network: None })
    }

    #[test]
    fn groups_by_place_and_color() {
        let sockets = vec![
            socket(Some("firefox"), Transport::Tcp, "8.8.1.1"),
            socket(Some("firefox"), Transport::Tcp, "8.8.1.2"),
            socket(Some("steam"), Transport::Tcp, "8.8.1.3"),
            socket(Some("firefox"), Transport::Udp, "8.8.1.1"),
            socket(Some("firefox"), Transport::Tcp, "8.8.2.1"),
            socket(Some("firefox"), Transport::Tcp, "192.168.2.1"),
        ];
        let all = Tracker::default().update(sockets, Instant::now(), locate);
        assert_eq!(all.len(), 6);

        let by_program = group(all.iter().enumerate(), ColorBy::Program);
        let sizes: Vec<_> = by_program.iter().map(|g| (g.key.spot.0, g.members.len(), g.lane, g.only_udp)).collect();
        assert_eq!(sizes, vec![(10, 3, 0, false), (10, 1, 1, false), (20, 1, 0, false)]);

        let by_side = group(all.iter().enumerate(), ColorBy::Side);
        let sizes: Vec<_> = by_side.iter().map(|g| (g.key.spot.0, g.members.len(), g.lane, g.only_udp)).collect();
        assert_eq!(sizes, vec![(10, 3, 0, false), (10, 1, 1, true), (20, 1, 0, false)]);
        assert!(by_side.iter().all(|g| matches!(g.key.category, Category::Side(Side::External, _))));

        let by_protocol = group(all.iter().enumerate(), ColorBy::Protocol);
        let sizes: Vec<_> = by_protocol.iter().map(|g| (g.key.spot.0, g.members.len(), g.lane, g.only_udp)).collect();
        assert_eq!(sizes, vec![(10, 3, 0, false), (10, 1, 1, true), (20, 1, 0, false)]);
    }

    #[test]
    fn local_and_unlocated_connections_have_no_arc() {
        let all = Tracker::default().update(
            vec![socket(None, Transport::Tcp, "10.0.0.1"), socket(None, Transport::Tcp, "8.8.8.8")],
            Instant::now(),
            |ip| (crate::ipfilter::scope(ip), Geo::default()),
        );
        assert_eq!(all.len(), 2);
        assert!(group(all.iter().enumerate(), ColorBy::Protocol).is_empty());
    }

    #[test]
    fn life_of_a_connection() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let old = socket(Some("a"), Transport::Tcp, "8.8.1.1");
        let new = socket(Some("bb"), Transport::Tcp, "8.8.1.2");
        let c = tracker.update(vec![old.clone()], start, locate);
        assert!(c[0].preexisting && c[0].glow(start) == 0.0);

        let c = tracker.update(vec![old.clone(), new.clone()], start + second, locate);
        assert!(!c[1].preexisting && c[1].glow(start + second) == 1.0);
        let id = c[1].id;

        // Closing sockets lose their process, the name stays.
        let mut closing = new.clone();
        (closing.pid, closing.program, closing.state) = (None, None, State::Closing);
        let c = tracker.update(vec![old.clone(), closing], start + second * 2, locate);
        assert_eq!((c[1].program(), c[1].pid, c[1].state), ("bb", Some(2), State::Closing));

        let c = tracker.update(vec![old.clone()], start + second * 3, locate);
        assert_eq!(c[1].ended, Some(start + second * 3));
        assert_eq!(c[1].age(start + second * 60), second * 2);
        assert!((c[1].opacity(start + second * 5) - 0.5).abs() < 0.01);

        // Same addresses again: a new entry, not the old one brought back.
        let c = tracker.update(vec![old.clone(), new], start + second * 4, locate);
        assert!(c[1].ended.is_none() && c[1].id != id);

        tracker.update(vec![], start + second * 5, locate);
        assert!(tracker.update(vec![], start + second * 10, locate).is_empty());
    }

    #[test]
    fn incoming_connections_are_named_after_our_port() {
        let mut s = socket(Some("sshd"), Transport::Tcp, "8.8.1.1");
        s.incoming = true;
        s.key.local.1 = 22;
        let c = Tracker::default().update(vec![s], Instant::now(), locate);
        assert_eq!(c[0].kind, Kind::Remote);
    }

    #[test]
    fn program_colors() {
        let mut colors = ProgramColors::default();
        let names: Vec<String> = (0..30).map(|i| format!("program{i}")).collect();
        names.iter().for_each(|n| colors.assign(n));
        let mut used: Vec<_> = names.iter().map(|n| colors.get(Some(n))).collect();
        let first = used[0];
        used.push(colors.get(None));
        used.sort();
        used.dedup();
        assert_eq!(used.len(), 31, "all different, also from unknown");
        colors.assign("one too many");
        assert_eq!(colors.get(Some(&names[0])), first, "colors do not change");
        let [r, g, b] = colors.get(None);
        assert!(r.abs_diff(g) < 20 && g.abs_diff(b) < 20, "unknown is gray");
    }
}
