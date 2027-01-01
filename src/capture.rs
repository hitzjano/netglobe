//! Reads the socket tables of the operating system. Only addresses, ports and owners, never packet contents.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;

use netstat2::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, TcpState};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::timing::{Meter, Traffic};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Transport {
    Tcp,
    Udp,
}

impl Transport {
    pub fn label(self) -> &'static str {
        match self {
            Transport::Tcp => "TCP",
            Transport::Udp => "UDP",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Opening,
    Open,
    Closing,
    /// UDP has no connection state.
    Stateless,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub transport: Transport,
    pub local: (IpAddr, u16),
    /// `None`: a UDP socket whose peers the system does not reveal.
    pub remote: Option<(IpAddr, u16)>,
    /// Only set without `remote`, where several programs may share one port. Otherwise a closing connection, which
    /// has lost its owner, would look like a new one.
    pub owner: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Socket {
    pub key: Key,
    pub pid: Option<u32>,
    pub state: State,
    /// The other side called us.
    pub incoming: bool,
    /// Name of the program, `None` if the system does not tell.
    pub program: Option<String>,
    /// Only for TCP, `None` if the system does not tell.
    pub traffic: Option<Traffic>,
}

#[derive(Default)]
pub struct Capture {
    names: HashMap<u32, Option<String>>,
    meter: Meter,
}

impl Capture {
    pub fn sockets(&mut self) -> Result<Vec<Socket>, String> {
        let infos = netstat2::get_sockets_info(
            AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
            ProtocolFlags::TCP | ProtocolFlags::UDP,
        )
        .map_err(|e| e.to_string())?;
        let udp_peers = crate::udp::peers();
        let mut listening = HashSet::new();
        for info in &infos {
            if let ProtocolSocketInfo::Tcp(t) = &info.protocol_socket_info
                && t.state == TcpState::Listen
            {
                listening.insert(t.local_port);
            }
        }
        let mut sockets = Vec::new();
        let mut seen = HashSet::new();
        for info in infos {
            let pid = info.associated_pids.first().copied().filter(|p| *p != 0);
            let (key, state, incoming) = match &info.protocol_socket_info {
                ProtocolSocketInfo::Tcp(t) => {
                    let Some(state) = tcp_state(t.state) else { continue };
                    let key = Key {
                        transport: Transport::Tcp,
                        local: (t.local_addr.to_canonical(), t.local_port),
                        remote: Some((t.remote_addr.to_canonical(), t.remote_port)),
                        owner: None,
                    };
                    (key, state, listening.contains(&t.local_port))
                }
                ProtocolSocketInfo::Udp(u) => {
                    #[cfg(target_os = "linux")]
                    let id = u64::from(info.inode);
                    #[cfg(not(target_os = "linux"))]
                    let id = crate::udp::id(pid.unwrap_or(0), u.local_port, u.local_addr.is_ipv6());
                    // Windows can have several sockets of one process on the same port, so there may be several peers.
                    let peers = match udp_peers.get(&id) {
                        Some(peers) => peers.iter().copied().map(Some).collect(),
                        None => vec![None],
                    };
                    for remote in peers {
                        let key = Key {
                            transport: Transport::Udp,
                            local: (u.local_addr.to_canonical(), u.local_port),
                            remote: remote.map(|(ip, port): (IpAddr, u16)| (ip.to_canonical(), port)),
                            owner: pid.filter(|_| remote.is_none()),
                        };
                        if seen.insert(key.clone()) {
                            sockets.push(Socket {
                                key,
                                pid,
                                state: State::Stateless,
                                incoming: false,
                                program: None,
                                traffic: None,
                            });
                        }
                    }
                    continue;
                }
            };
            if seen.insert(key.clone()) {
                sockets.push(Socket { key, pid, state, incoming, program: None, traffic: None });
            }
        }
        self.name(&mut sockets);
        let ends = |s: &Socket| s.key.remote.filter(|_| s.key.transport == Transport::Tcp).map(|r| (s.key.local, r));
        let traffic = self.meter.read(&sockets.iter().filter_map(ends).collect::<Vec<_>>());
        for s in &mut sockets {
            s.traffic = ends(s).and_then(|e| traffic.get(&e).copied());
        }
        Ok(sockets)
    }

    /// Looks up each process once and forgets it when it has no sockets left, because PIDs are reused.
    fn name(&mut self, sockets: &mut [Socket]) {
        let pids: HashSet<u32> = sockets.iter().filter_map(|s| s.pid).collect();
        self.names.retain(|pid, _| pids.contains(pid));
        let new: Vec<Pid> = pids.iter().filter(|p| !self.names.contains_key(p)).map(|p| Pid::from_u32(*p)).collect();
        if !new.is_empty() {
            let kind = ProcessRefreshKind::nothing().with_exe(UpdateKind::Always).without_tasks();
            let mut system = System::new().ok();
            if let Some(system) = &mut system {
                system.refresh_processes_specifics(ProcessesToUpdate::Some(&new), false, kind);
            }
            for pid in new {
                let name = system.as_ref().and_then(|s| s.process(pid)).and_then(program_name);
                self.names.insert(pid.as_u32(), name);
            }
        }
        for s in sockets {
            s.program = s.pid.and_then(|pid| self.names.get(&pid).cloned().flatten());
        }
    }
}

/// The file name of the executable is better than the process name: Linux cuts names after 15 characters and
/// threads can rename themselves.
fn program_name(process: &sysinfo::Process) -> Option<String> {
    let from_exe = process.exe().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
    // For scripts the executable is only the interpreter and the process name says more.
    let interpreter = |n: &String| ["python", "perl", "ruby", "node", "bash"].iter().any(|i| n.starts_with(i));
    let own = process.name().to_string_lossy().into_owned();
    let name = from_exe.filter(|n| !interpreter(n) || own.is_empty()).unwrap_or(own);
    let name = name.trim_end_matches(" (deleted)");
    let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
    (!name.is_empty()).then(|| name.to_owned())
}

fn tcp_state(state: TcpState) -> Option<State> {
    match state {
        TcpState::SynSent | TcpState::SynReceived => Some(State::Opening),
        TcpState::Established => Some(State::Open),
        TcpState::FinWait1 | TcpState::FinWait2 | TcpState::CloseWait | TcpState::Closing | TcpState::LastAck => {
            Some(State::Closing)
        }
        // TimeWait is only a leftover entry in the table, the connection is already over.
        TcpState::Listen | TcpState::Closed | TcpState::TimeWait | TcpState::DeleteTcb | TcpState::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream, UdpSocket};

    #[test]
    fn sees_own_sockets_with_peer_and_program() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.connect(server.local_addr().unwrap()).unwrap();

        let sockets = Capture::default().sockets().unwrap();
        let find = |transport, port| {
            sockets.iter().find(|s| s.key.transport == transport && s.key.local.1 == port).expect("socket is listed")
        };
        let t = find(Transport::Tcp, tcp.local_addr().unwrap().port());
        assert_eq!(t.key.remote.unwrap().1, listener.local_addr().unwrap().port());
        assert_eq!(t.pid, Some(std::process::id()));
        assert!(t.program.as_ref().unwrap().starts_with("netglobe"), "{:?}", t.program);
        assert!(!t.incoming);

        let u = find(Transport::Udp, udp.local_addr().unwrap().port());
        assert_eq!(u.pid, Some(std::process::id()));
        // Windows before 11 does not reveal UDP peers, so there it may be missing.
        if cfg!(target_os = "linux") || u.key.remote.is_some() {
            assert_eq!(u.key.remote.unwrap().1, server.local_addr().unwrap().port());
        }
        assert_eq!(find(Transport::Udp, server.local_addr().unwrap().port()).key.remote, None);
    }
}
