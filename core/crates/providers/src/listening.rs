//! Which TCP ports programs on this computer listen on, read from each system's own table, and which are worth a
//! request. The app reads the tables; these parsers work on their text, so saved output tests all three.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Below 1024 only the web's own ports are asked: the rest belong to system services such as SSH, mail and printing.
const FIRST_OPEN_PORT: u16 = 1024;
const WEB_PORTS: [u16; 2] = [80, 443];

/// Ports above 1023 that are never sent a request, since they do not speak HTTP or act on what they are sent.
const NEVER_ASKED: [u16; 48] = [
    // Databases, caches and queues.
    1433, 1521, 2181, 3306, 4222, 5432, 5433, 5671, 5672, 6379, 6380, 7687, 9042, 9092, 9093, 9300,
    11211, 11300, 16379, 26379, 27017, 27018, 27019, 28015, 33060,
    // Message brokers, file servers, screen sharing and printers that print whatever arrives.
    1883, 8883, 2049, 3283, 3389, 5900, 5901, 5902, 9100, 9101, 9102, 6000, 6001,
    // Debuggers and device bridges.
    2345, 5037, 5555, 5678, 8009, 9222, 9229, 9230, 1099, 62078,
];

/// How many ports `sweep` tries at once. On Windows each closed one costs its whole wait. macOS refuses a port in no time,
/// and with 32 at once it ran out of room for connections, which then also failed for the servers that were found.
const SWEEPERS: usize = if cfg!(windows) { 256 } else { 8 };
/// The most addresses one port is asked at.
const MAX_HOSTS: usize = 3;

/// A socket that accepts connections: the address it is bound to and its port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub address: IpAddr,
    pub port: u16,
}

/// Whether a port outside the usual ones may be sent a GET.
pub fn may_ask(port: u16) -> bool {
    if port < FIRST_OPEN_PORT {
        return WEB_PORTS.contains(&port);
    }
    !NEVER_ASKED.contains(&port)
}

/// The addresses of this computer where `port` answers, loopback first. Link-local ones need a zone a URL cannot carry.
pub fn hosts_of(listeners: &[Listener], port: u16) -> Vec<IpAddr> {
    let local_v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let local_v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    let mut hosts = Vec::new();
    for listener in listeners.iter().filter(|listener| listener.port == port) {
        match listener.address {
            IpAddr::V4(address) if address.is_unspecified() => hosts.push(local_v4),
            // Most systems let an IPv6 socket bound to every address answer IPv4 as well.
            IpAddr::V6(address) if address.is_unspecified() => hosts.extend([local_v4, local_v6]),
            IpAddr::V6(address) if address.is_unicast_link_local() => {}
            address => hosts.push(address),
        }
    }
    hosts.sort_by_key(|host| (*host != local_v4, *host != local_v6, *host));
    hosts.dedup();
    hosts.truncate(MAX_HOSTS);
    hosts
}

/// Linux: the listening rows of `/proc/net/tcp` or `/proc/net/tcp6`.
pub fn from_proc_net_tcp(text: &str) -> Vec<Listener> {
    const LISTEN: &str = "0A";
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut cells = line.split_whitespace().skip(1);
            let local = cells.next()?;
            if cells.nth(1)? != LISTEN {
                return None;
            }
            let (address, port) = local.split_once(':')?;
            Some(Listener {
                address: proc_address(address)?,
                port: u16::from_str_radix(port, 16).ok()?,
            })
        })
        .collect()
}

/// The kernel prints an address as 32-bit words in the machine's own byte order.
fn proc_address(hex: &str) -> Option<IpAddr> {
    let word = |index: usize| {
        let digits = hex.get(index * 8..index * 8 + 8)?;
        Some(u32::from_str_radix(digits, 16).ok()?.to_ne_bytes())
    };
    match hex.len() {
        8 => Some(IpAddr::from(word(0)?)),
        32 => {
            let mut bytes = [0; 16];
            for (index, chunk) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *chunk = word(index)?;
            }
            Some(IpAddr::from(bytes).to_canonical())
        }
        _ => None,
    }
}

/// macOS: the listening rows of `netstat -anW -p tcp`, which shows every user's sockets without extra rights.
pub fn from_macos_netstat(text: &str) -> Vec<Listener> {
    text.lines()
        .filter_map(|line| {
            let mut cells = line.split_whitespace();
            let family = cells.next().filter(|cell| cell.starts_with("tcp"))?;
            let local = cells.nth(2)?;
            if cells.nth(1)? != "LISTEN" {
                return None;
            }
            let (address, port) = local.rsplit_once('.')?;
            let address = match address.split('%').next()? {
                "*" if family == "tcp4" => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                "*" => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                address => address.parse().ok()?,
            };
            Some(Listener {
                address,
                port: port.parse().ok()?,
            })
        })
        .collect()
}

/// macOS, where `netstat` shows an app nothing: the sockets that `lsof -nP -iTCP -sTCP:LISTEN -F tn` names, one field a
/// line. It shows only the user's own programs, so a server run by a service account is missing from it.
pub fn from_macos_lsof(text: &str) -> Vec<Listener> {
    let mut is_v6 = false;
    text.lines()
        .filter_map(|line| {
            if let Some(family) = line.strip_prefix('t') {
                is_v6 = family == "IPv6";
                return None;
            }
            let (address, port) = line.strip_prefix('n')?.rsplit_once(':')?;
            let address = match address.trim_matches(['[', ']']).split('%').next()? {
                "*" if is_v6 => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                "*" => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                address => address.parse().ok()?,
            };
            Some(Listener {
                address,
                port: port.parse().ok()?,
            })
        })
        .collect()
}

/// Windows: the listening rows of `netstat -an`. The state is a translated word, so a row is known by its empty peer.
pub fn from_windows_netstat(text: &str) -> Vec<Listener> {
    text.lines()
        .filter_map(|line| {
            let mut cells = line.split_whitespace();
            cells.next().filter(|cell| *cell == "TCP")?;
            let local: SocketAddr = cells.next()?.parse().ok()?;
            if !matches!(cells.next()?, "0.0.0.0:0" | "[::]:0") {
                return None;
            }
            Some(Listener {
                address: local.ip(),
                port: local.port(),
            })
        })
        .collect()
}

/// Where the table cannot be read: tries every port on loopback until `limit` is over, lowest first, and on `::1` only
/// where 127.0.0.1 is closed. `connects` says whether a connection was accepted; nothing is sent over it.
pub fn sweep(limit: Duration, connects: impl Fn(IpAddr, u16) -> bool + Sync) -> Vec<Listener> {
    let loopback = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let until = Instant::now() + limit;
    let next = AtomicUsize::new(usize::from(FIRST_OPEN_PORT));
    let found = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..SWEEPERS {
            scope.spawn(|| {
                while Instant::now() < until {
                    let Ok(port) = u16::try_from(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if !may_ask(port) {
                        continue;
                    }
                    if let Some(address) = loopback.into_iter().find(|host| connects(*host, port)) {
                        found
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(Listener { address, port });
                    }
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort_by_key(|listener| listener.port);
    found
}
