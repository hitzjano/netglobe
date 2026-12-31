//! Peers of connected UDP sockets. netstat2 does not report them, so they are read here.

use std::collections::HashMap;
use std::net::IpAddr;

/// Socket id to peers. The id is the inode on Linux and [`id`] elsewhere.
pub type Peers = HashMap<u64, Vec<(IpAddr, u16)>>;

#[cfg(target_os = "linux")]
pub fn peers() -> Peers {
    let mut peers = Peers::new();
    for path in ["/proc/self/net/udp", "/proc/self/net/udp6"] {
        // Without IPv6 the second file does not exist.
        if let Ok(table) = std::fs::read_to_string(path) {
            for (inode, peer) in table.lines().skip(1).filter_map(linux::parse_line) {
                peers.entry(inode).or_default().push(peer);
            }
        }
    }
    peers
}

#[cfg(target_os = "linux")]
mod linux {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    /// Inode and peer of one line of /proc/net/udp, `None` if the socket has no peer.
    pub fn parse_line(line: &str) -> Option<(u64, (IpAddr, u16))> {
        let mut fields = line.split_ascii_whitespace();
        let (ip, port) = fields.nth(2)?.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let ip = parse_ip(ip)?;
        let inode = fields.nth(6)?.parse().ok()?;
        (port != 0 && !ip.is_unspecified()).then_some((inode, (ip, port)))
    }

    /// The kernel prints addresses as 32-bit words in host byte order.
    fn parse_ip(hex: &str) -> Option<IpAddr> {
        let word = |i: usize| Some(u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok()?.to_ne_bytes());
        match hex.len() {
            8 => Some(Ipv4Addr::from(word(0)?).into()),
            32 => {
                let mut octets = [0; 16];
                for i in 0..4 {
                    octets[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
                }
                Some(Ipv6Addr::from(octets).into())
            }
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_proc_lines() {
            let v4 = " 2411: 2BB2A8C0:C5A7 0E1FFA8E:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 99887 2 0 0";
            assert_eq!(parse_line(v4), Some((99887, ("142.250.31.14".parse().unwrap(), 443))));
            let v6 = "  10: 00000000000000000000000000000000:C5A7 60480120604801200000000088880000:0035 01 00000000:00000000 00:00000000 00000000  1000        0 7 2 0 0";
            let (inode, (ip, port)) = parse_line(v6).unwrap();
            assert_eq!((inode, port), (7, 53));
            assert_eq!(ip, "2001:4860:2001:4860::8888".parse::<IpAddr>().unwrap());
            let open =
                "  10: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 5 2 0 0";
            assert_eq!(parse_line(open), None);
            assert_eq!(parse_line("garbage"), None);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn id(pid: u32, local_port: u16) -> u64 {
    u64::from(pid) << 16 | u64::from(local_port)
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn peers() -> Peers {
    Peers::new()
}

/// Windows 11 knows the peers, its own netstat shows them. The documented API does not return them, so this uses the
/// same functions as netstat, looked up at run time. Where they are missing, UDP sockets simply have no peer.
#[cfg(windows)]
pub fn peers() -> Peers {
    let mut peers = Peers::new();
    for (function, row) in [(c"InternalGetUdpTable2", &windows::V4), (c"InternalGetUdp6Table2", &windows::V6)] {
        for (pid, local_port, peer) in windows::read(function, row) {
            peers.entry(id(pid, local_port)).or_default().push(peer);
        }
    }
    peers
}

#[cfg(windows)]
mod windows {
    use std::ffi::{CStr, c_void};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA};
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapFree, HeapSize};

    /// Byte offsets inside MIB_UDPROW2 and MIB_UDP6ROW2.
    pub struct Row {
        size: usize,
        address_len: usize,
        local_port: usize,
        pid: usize,
        remote_address: usize,
        remote_port: usize,
    }

    pub const V4: Row = Row { size: 168, address_len: 4, local_port: 4, pid: 8, remote_address: 160, remote_port: 164 };
    pub const V6: Row =
        Row { size: 200, address_len: 16, local_port: 20, pid: 24, remote_address: 176, remote_port: 196 };
    /// The row count, padded because rows contain 64-bit values.
    const HEADER: usize = 8;

    type GetTable = unsafe extern "system" fn(table: *mut *mut c_void, heap: *mut c_void, flags: u32) -> u32;

    pub fn read(function: &CStr, row: &Row) -> Vec<(u32, u16, (IpAddr, u16))> {
        // SAFETY: iphlpapi.dll is a system library and stays loaded. The function allocates the table on the heap
        // passed in; the slice below never exceeds the size of that allocation, which is freed afterwards.
        unsafe {
            let library =
                LoadLibraryExA(c"iphlpapi.dll".as_ptr().cast(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() {
                return Vec::new();
            }
            let Some(address) = GetProcAddress(library, function.as_ptr().cast()) else { return Vec::new() };
            let get: GetTable = std::mem::transmute(address);
            let heap = GetProcessHeap();
            let mut table = std::ptr::null_mut();
            if get(&mut table, heap, 0) != 0 || table.is_null() {
                return Vec::new();
            }
            let size = HeapSize(heap, 0, table);
            let rows = if size == usize::MAX {
                Vec::new()
            } else {
                parse(std::slice::from_raw_parts(table.cast::<u8>(), size), row)
            };
            HeapFree(heap, 0, table);
            rows
        }
    }

    pub fn parse(table: &[u8], row: &Row) -> Vec<(u32, u16, (IpAddr, u16))> {
        let u32_at = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let port_at = |bytes: &[u8], at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        if table.len() < HEADER {
            return Vec::new();
        }
        let count = u32_at(table, 0) as usize;
        let rows = &table[HEADER..];
        // A different layout in some future version must not produce nonsense.
        if count.saturating_mul(row.size) > rows.len() {
            return Vec::new();
        }
        rows.chunks_exact(row.size)
            .take(count)
            .filter_map(|r| {
                let address = &r[row.remote_address..row.remote_address + row.address_len];
                let ip: IpAddr = match <[u8; 4]>::try_from(address) {
                    Ok(v4) => Ipv4Addr::from(v4).into(),
                    Err(_) => Ipv6Addr::from(<[u8; 16]>::try_from(address).ok()?).into(),
                };
                let port = port_at(r, row.remote_port);
                (port != 0 && !ip.is_unspecified())
                    .then(|| (u32_at(r, row.pid), port_at(r, row.local_port), (ip, port)))
            })
            .collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn rejects_a_table_that_is_too_short() {
            let mut table = vec![0; HEADER + V4.size];
            table[0] = 2;
            assert!(parse(&table, &V4).is_empty());
        }

        #[test]
        fn reads_a_row() {
            let mut table = vec![0; HEADER + V4.size];
            table[0] = 1;
            let r = &mut table[HEADER..];
            r[4..6].copy_from_slice(&[0xf0, 0xbd]);
            r[8..12].copy_from_slice(&5364u32.to_le_bytes());
            r[160..164].copy_from_slice(&[9, 9, 9, 9]);
            r[164..166].copy_from_slice(&[0x12, 0x34]);
            assert_eq!(parse(&table, &V4), vec![(5364, 61629, ("9.9.9.9".parse().unwrap(), 4660))]);
        }
    }
}
