//! When data last went over a TCP connection, how much, and how long it travels. The system keeps these numbers anyway.
//! Linux gives them to everybody, Windows only to administrators. Where they are missing, the travel time can come from
//! a ping, which netglobe only sends after the user has agreed.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime};

type End = (IpAddr, u16);
/// Own end and other end.
pub type Ends = (End, End);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Traffic {
    /// There and back, as smoothed by the system.
    pub round_trip: Option<Duration>,
    pub sent: u64,
    pub received: u64,
    pub last_sent: Option<SystemTime>,
    pub last_received: Option<SystemTime>,
}

pub fn clock(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time).format("%H:%M:%S").to_string()
}

pub fn milliseconds(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1.0 {
        "<1 ms".into()
    } else if ms < 10.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

pub fn bytes(n: u64) -> String {
    let n = n as f64;
    match n {
        ..1e3 => format!("{n:.0} B"),
        ..1e6 => format!("{:.1} kB", n / 1e3),
        ..1e9 => format!("{:.1} MB", n / 1e6),
        _ => format!("{:.1} GB", n / 1e9),
    }
}

/// Reads the numbers of all TCP connections.
#[derive(Default)]
pub struct Meter {
    #[cfg(windows)]
    windows: windows::Meter,
}

impl Meter {
    #[cfg(target_os = "linux")]
    pub fn read(&mut self, _: &[Ends]) -> HashMap<Ends, Traffic> {
        linux::read().unwrap_or_default()
    }

    #[cfg(windows)]
    pub fn read(&mut self, connections: &[Ends]) -> HashMap<Ends, Traffic> {
        self.windows.read(connections)
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    pub fn read(&mut self, _: &[Ends]) -> HashMap<Ends, Traffic> {
        HashMap::new()
    }
}

/// The same way as `ss -ti`: ask the kernel for its table with the details of each connection.
#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::io::{Error, Read};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::time::{Duration, SystemTime};

    use super::{Ends, Traffic};

    const SOCK_DIAG_BY_FAMILY: u16 = 20;
    const INET_DIAG_INFO: u16 = 2;
    /// Established and the closing states, but neither listening nor TIME_WAIT.
    const STATES: u32 = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 4 | 1 << 5 | 1 << 8 | 1 << 9 | 1 << 11;

    pub fn read() -> Result<HashMap<Ends, Traffic>, Error> {
        let mut all = HashMap::new();
        for family in [libc::AF_INET, libc::AF_INET6] {
            dump(family as u8, &mut all)?;
        }
        Ok(all)
    }

    fn dump(family: u8, all: &mut HashMap<Ends, Traffic>) -> Result<(), Error> {
        // SAFETY: plain system calls with valid pointers and sizes; the new descriptor is owned by nobody else.
        let socket = unsafe {
            let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_SOCK_DIAG);
            if fd < 0 {
                return Err(Error::last_os_error());
            }
            let socket = OwnedFd::from_raw_fd(fd);
            let limit = libc::timeval { tv_sec: 0, tv_usec: 500_000 };
            let size = size_of_val(&limit) as u32;
            libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO, (&raw const limit).cast(), size);
            socket
        };
        let mut request = [0u8; 72];
        request[0..4].copy_from_slice(&72u32.to_ne_bytes());
        request[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        request[6..8].copy_from_slice(&((libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16).to_ne_bytes());
        request[16] = family;
        request[17] = libc::IPPROTO_TCP as u8;
        request[18] = 1 << (INET_DIAG_INFO - 1);
        request[20..24].copy_from_slice(&STATES.to_ne_bytes());
        let mut socket = std::fs::File::from(socket);
        std::io::Write::write_all(&mut socket, &request)?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let length = socket.read(&mut buffer)?;
            if length == 0 || !parse(&buffer[..length], SystemTime::now(), all) {
                return Ok(());
            }
        }
    }

    fn u16_at(data: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_ne_bytes(data.get(at..at + 2)?.try_into().ok()?))
    }
    fn u32_at(data: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(data.get(at..at + 4)?.try_into().ok()?))
    }
    fn u64_at(data: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_ne_bytes(data.get(at..at + 8)?.try_into().ok()?))
    }

    /// Returns whether more is to come.
    fn parse(mut data: &[u8], now: SystemTime, all: &mut HashMap<Ends, Traffic>) -> bool {
        while let (Some(length), Some(kind)) = (u32_at(data, 0), u16_at(data, 4)) {
            let length = length as usize;
            if kind != SOCK_DIAG_BY_FAMILY || length < 16 || length > data.len() {
                // The end of the list, or an error.
                return false;
            }
            if let Some((ends, traffic)) = connection(&data[16..length], now) {
                all.insert(ends, traffic);
            }
            data = data.get(length.next_multiple_of(4)..).unwrap_or_default();
        }
        true
    }

    /// `inet_diag_msg` and its attributes.
    fn connection(m: &[u8], now: SystemTime) -> Option<(Ends, Traffic)> {
        let v4 = i32::from(*m.first()?) == libc::AF_INET;
        let ip = |at: usize| -> Option<IpAddr> {
            Some(if v4 {
                Ipv4Addr::from(<[u8; 4]>::try_from(m.get(at..at + 4)?).ok()?).into()
            } else {
                IpAddr::from(Ipv6Addr::from(<[u8; 16]>::try_from(m.get(at..at + 16)?).ok()?)).to_canonical()
            })
        };
        let port = |at: usize| Some(u16::from_be_bytes([*m.get(at)?, *m.get(at + 1)?]));
        let ends = ((ip(8)?, port(4)?), (ip(24)?, port(6)?));
        let mut rest = m.get(72..)?;
        while let (Some(length), Some(kind)) = (u16_at(rest, 0), u16_at(rest, 2)) {
            let length = usize::from(length);
            if kind == INET_DIAG_INFO {
                return Some((ends, traffic(rest.get(4..length)?, now)?));
            }
            rest = rest.get(length.max(4).next_multiple_of(4)..)?;
        }
        None
    }

    /// The fields of `struct tcp_info`, which only ever grows at its end.
    fn traffic(info: &[u8], now: SystemTime) -> Option<Traffic> {
        let ago = |at: usize| now.checked_sub(Duration::from_millis(u32_at(info, at)?.into()));
        // Kernels before 4.19 only count what has been confirmed.
        let sent = u64_at(info, 200).or_else(|| u64_at(info, 120)).unwrap_or(0);
        let received = u64_at(info, 128).unwrap_or(0);
        Some(Traffic {
            round_trip: u32_at(info, 68).filter(|us| *us > 0).map(|us| Duration::from_micros(us.into())),
            sent,
            received,
            last_sent: if sent > 0 { ago(44) } else { None },
            last_received: if received > 0 { ago(52) } else { None },
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn garbage_is_harmless() {
            for length in 0..200 {
                for byte in [0, 1, 20, 255] {
                    let mut data = vec![byte; length];
                    parse(&data, SystemTime::now(), &mut HashMap::new());
                    if length >= 16 {
                        data[0..4].copy_from_slice(&(length as u32).to_ne_bytes());
                        data[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
                        parse(&data, SystemTime::now(), &mut HashMap::new());
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::ptr::{null, null_mut};
    use std::time::{Duration, SystemTime};

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::Networking::WinSock::{AF_INET6, SOCKADDR_IN6};

    use super::{Ends, Traffic};

    enum Row {
        V4(MIB_TCPROW_LH),
        V6(MIB_TCP6ROW),
    }

    impl Row {
        fn new(((local, local_port), (remote, remote_port)): &Ends) -> Option<Self> {
            let port = |p: &u16| u32::from(p.to_be());
            match (local, remote) {
                (IpAddr::V4(local), IpAddr::V4(remote)) => {
                    // SAFETY: all zeros is a valid value of this plain structure.
                    let mut row: MIB_TCPROW_LH = unsafe { std::mem::zeroed() };
                    row.Anonymous.dwState = MIB_TCP_STATE_ESTAB as u32;
                    row.dwLocalAddr = u32::from_ne_bytes(local.octets());
                    row.dwLocalPort = port(local_port);
                    row.dwRemoteAddr = u32::from_ne_bytes(remote.octets());
                    row.dwRemotePort = port(remote_port);
                    Some(Self::V4(row))
                }
                (IpAddr::V6(local), IpAddr::V6(remote)) => {
                    // SAFETY: as above.
                    let mut row: MIB_TCP6ROW = unsafe { std::mem::zeroed() };
                    row.State = MIB_TCP_STATE_ESTAB;
                    row.LocalAddr.u.Byte = local.octets();
                    row.dwLocalPort = port(local_port);
                    row.RemoteAddr.u.Byte = remote.octets();
                    row.dwRemotePort = port(remote_port);
                    Some(Self::V6(row))
                }
                _ => None,
            }
        }

        /// Asks the system to count. Returns the error code.
        fn enable(&self, kind: TCP_ESTATS_TYPE) -> u32 {
            // Both structures start with this one byte and have nothing else.
            let on = 1u8;
            // SAFETY: the row and the one byte large setting are valid for the call.
            unsafe {
                match self {
                    Self::V4(row) => SetPerTcpConnectionEStats(row, kind, &raw const on, 0, 1, 0),
                    Self::V6(row) => SetPerTcp6ConnectionEStats(row, kind, &raw const on, 0, 1, 0),
                }
            }
        }

        fn get<T>(&self, kind: TCP_ESTATS_TYPE) -> Option<T> {
            // SAFETY: T is one of the plain structures that belong to `kind`, and its real size is passed.
            unsafe {
                let mut data: T = std::mem::zeroed();
                let (out, size) = ((&raw mut data).cast::<u8>(), size_of::<T>() as u32);
                let (no, none) = (null_mut(), 0);
                let error = match self {
                    Self::V4(row) => GetPerTcpConnectionEStats(row, kind, no, 0, none, null_mut(), 0, 0, out, 0, size),
                    Self::V6(row) => GetPerTcp6ConnectionEStats(row, kind, no, 0, none, null_mut(), 0, 0, out, 0, size),
                };
                (error == 0).then_some(data)
            }
        }
    }

    #[derive(Default)]
    pub struct Meter {
        denied: bool,
        known: HashMap<Ends, Traffic>,
    }

    impl Meter {
        pub fn read(&mut self, connections: &[Ends]) -> HashMap<Ends, Traffic> {
            let mut all = HashMap::new();
            for ends in connections {
                if self.denied {
                    break;
                }
                let Some(row) = Row::new(ends) else { continue };
                let old = self.known.get(ends).copied();
                if old.is_none() {
                    self.denied = row.enable(TcpConnectionEstatsData) == ERROR_ACCESS_DENIED;
                    row.enable(TcpConnectionEstatsPath);
                }
                let Some(data) = row.get::<TCP_ESTATS_DATA_ROD_v0>(TcpConnectionEstatsData) else { continue };
                let path = row.get::<TCP_ESTATS_PATH_ROD_v0>(TcpConnectionEstatsPath);
                // 0xFFFFFFFF: not measured yet.
                let round_trip = path.map(|p| p.SmoothedRtt).filter(|ms| *ms != 0 && *ms != u32::MAX);
                let old = old.unwrap_or_default();
                // Windows only counts, so the time is that of the round in which the number has grown.
                let when = |grown: bool, before| if grown { Some(SystemTime::now()) } else { before };
                let traffic = Traffic {
                    round_trip: round_trip.map(|ms| Duration::from_millis(ms.into())),
                    sent: data.DataBytesOut,
                    received: data.DataBytesIn,
                    last_sent: when(data.DataBytesOut > old.sent, old.last_sent),
                    last_received: when(data.DataBytesIn > old.received, old.last_received),
                };
                all.insert(*ends, traffic);
            }
            self.known.clone_from(&all);
            all
        }
    }

    pub fn ping(ip: IpAddr, timeout: Duration) -> Option<Duration> {
        let data = [0u8; 8];
        // Room for the reply, the data, and the 8 + 16 bytes that the documentation asks for.
        let mut reply = [0u64; 32];
        let (out, size) = (reply.as_mut_ptr().cast(), size_of_val(&reply) as u32);
        let timeout = timeout.as_millis() as u32;
        // SAFETY: the handle is checked and closed, the buffers live until the synchronous calls return, and the reply
        // is only read as the structure the system has written there. The array is aligned for both structures.
        unsafe {
            let handle = if ip.is_ipv4() { IcmpCreateFile() } else { Icmp6CreateFile() };
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let (no_event, size_of_data) = (null_mut(), data.len() as u16);
            let count = match ip {
                IpAddr::V4(ip) => {
                    let to = u32::from_ne_bytes(ip.octets());
                    let data = data.as_ptr().cast();
                    IcmpSendEcho2(handle, no_event, None, null(), to, data, size_of_data, null(), out, size, timeout)
                }
                IpAddr::V6(ip) => {
                    let mut from: SOCKADDR_IN6 = std::mem::zeroed();
                    from.sin6_family = AF_INET6;
                    let mut to = from;
                    to.sin6_addr.u.Byte = ip.octets();
                    let data = data.as_ptr().cast();
                    Icmp6SendEcho2(
                        handle,
                        no_event,
                        None,
                        null(),
                        &from,
                        &to,
                        data,
                        size_of_data,
                        null(),
                        out,
                        size,
                        timeout,
                    )
                }
            };
            let (status, ms) = if ip.is_ipv4() {
                let r = reply.as_ptr().cast::<ICMP_ECHO_REPLY>().read();
                (r.Status, r.RoundTripTime)
            } else {
                let r = reply.as_ptr().cast::<ICMPV6_ECHO_REPLY_LH>().read();
                (r.Status, r.RoundTripTime)
            };
            IcmpCloseHandle(handle);
            (count > 0 && status == IP_SUCCESS).then(|| Duration::from_millis(ms.into()))
        }
    }
}

/// Whether travel times need pings on this system.
pub const PINGS: bool = cfg!(windows);

#[cfg(windows)]
fn ping(ip: IpAddr) -> Option<Duration> {
    windows::ping(ip, Duration::from_millis(900))
}

#[cfg(not(windows))]
fn ping(_: IpAddr) -> Option<Duration> {
    None
}

/// Results of the pings, each with the time it was made.
#[derive(Default)]
pub struct Pings {
    known: HashMap<IpAddr, (Instant, Option<Duration>)>,
}

impl Pings {
    /// Slow enough to disturb nobody.
    const AGAIN: Duration = Duration::from_secs(30);

    pub fn get(&self, ip: IpAddr) -> Option<Duration> {
        self.known.get(&ip)?.1
    }

    /// Addresses whose turn it is. Forgets those which are not in use.
    pub fn due(&mut self, used: &[IpAddr], now: Instant) -> Vec<IpAddr> {
        self.known.retain(|ip, _| used.contains(ip));
        let mut due: Vec<IpAddr> = used
            .iter()
            .copied()
            .filter(|ip| self.known.get(ip).is_none_or(|(at, _)| now.saturating_duration_since(*at) >= Self::AGAIN))
            .collect();
        due.sort_unstable();
        due.dedup();
        due.truncate(16);
        due
    }

    pub fn store(&mut self, results: Vec<(IpAddr, Option<Duration>)>, now: Instant) {
        self.known.extend(results.into_iter().map(|(ip, time)| (ip, (now, time))));
    }
}

/// Asks several servers at the same time.
pub fn ping_all(addresses: &[IpAddr]) -> Vec<(IpAddr, Option<Duration>)> {
    std::thread::scope(|s| {
        let running: Vec<_> = addresses.iter().map(|ip| (*ip, s.spawn(move || ping(*ip)))).collect();
        running.into_iter().map(|(ip, thread)| (ip, thread.join().ok().flatten())).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(milliseconds(Duration::from_micros(300)), "<1 ms");
        assert_eq!(milliseconds(Duration::from_micros(4260)), "4.3 ms");
        assert_eq!(milliseconds(Duration::from_millis(151)), "151 ms");
        assert_eq!([bytes(999), bytes(1500), bytes(2_500_000)], ["999 B", "1.5 kB", "2.5 MB"]);
        assert_eq!(clock(SystemTime::now()).len(), 8);
    }

    #[test]
    fn pings_take_turns() {
        let (mut pings, now) = (Pings::default(), Instant::now());
        let [a, b] = ["192.0.2.1", "192.0.2.2"].map(|ip| ip.parse::<IpAddr>().unwrap());
        assert_eq!(pings.due(&[b, a, a], now), [a, b]);
        pings.store(vec![(a, Some(Duration::from_millis(5))), (b, None)], now);
        assert!(pings.due(&[a, b], now + Duration::from_secs(5)).is_empty());
        assert_eq!(pings.get(a), Some(Duration::from_millis(5)));
        assert_eq!(pings.due(&[a], now + Pings::AGAIN), [a]);
        assert_eq!(pings.due(&[a, b], now), [b], "it was forgotten when it was not in use");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn numbers_of_an_own_connection() {
        use std::io::{Read, Write};
        for address in ["127.0.0.1:0", "[::1]:0"] {
            // Some build machines have no IPv6.
            let Ok(listener) = std::net::TcpListener::bind(address) else { continue };
            let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            client.write_all(&[7; 1234]).unwrap();
            server.read_exact(&mut [0; 1234]).unwrap();
            let (local, remote) = (client.local_addr().unwrap(), client.peer_addr().unwrap());
            let ends = ((local.ip(), local.port()), (remote.ip(), remote.port()));
            let all = Meter::default().read(&[]);
            let here = all[&ends];
            assert_eq!((here.sent, here.received), (1234, 0));
            assert!(here.round_trip.unwrap() < Duration::from_secs(1));
            assert!(here.last_sent.unwrap().elapsed().unwrap_or_default() < Duration::from_secs(5));
            assert_eq!(here.last_received, None);
            assert_eq!(all[&(ends.1, ends.0)].received, 1234);
        }
    }

    #[cfg(windows)]
    #[test]
    fn ping_to_this_computer() {
        assert!(ping("127.0.0.1".parse().unwrap()).is_some());
        assert!(ping("::1".parse().unwrap()).is_some());
    }
}
