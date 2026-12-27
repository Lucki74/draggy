//! The host end of network on. The guest has no network device: each connection to its proxy port arrives here as
//! one stream, and this module carries it to a public address or refuses it. Issue #278 has the design.
//! Not refused: a LAN numbered with public IPv4 addresses, and the router's own WAN address.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, sleep_until, timeout};

/// The request line and headers, read whole before anything is forwarded.
const MAX_HEAD: usize = 16 << 10;

/// Open connections across every VM. A macOS GUI app can start with only 256 file descriptors.
static CONNECTIONS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(128));

/// Open connections for one VM, so one VM cannot use up `CONNECTIONS` for the others.
const VM_CONNECTIONS: usize = 32;

/// How long one address may stall before the next is tried beside it, as RFC 8305 recommends.
const CONNECT_STAGGER: Duration = Duration::from_millis(250);

/// Extra sockets one VM may hold while racing addresses, so a name with many dead ones cannot use up file descriptors.
const VM_RACERS: usize = 16;

/// Dropped from a forwarded request: they describe the guest's hop, and the proxy sets its own Host and Connection.
const HOP_HEADERS: [&str; 5] = [
    "host",
    "connection",
    "proxy-connection",
    "keep-alive",
    "proxy-authorization",
];

/// Turns a host name into addresses. Tests inject their own; the app uses `SystemResolver`.
pub trait Resolve {
    fn resolve(&self, host: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send;
}

pub struct SystemResolver;

impl Resolve for SystemResolver {
    async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, 0))
            .await?
            .map(|addr| addr.ip())
            .collect())
    }
}

/// What the proxy lets through and how long it waits. The default is what the app runs with.
/// A backend makes one per sandbox and reuses it for every `serve` call; one per connection would defeat the VM budget.
#[derive(Clone, Debug)]
pub struct Policy {
    /// Exact addresses exempt from the address rules but not from the own-address check. Empty in the app.
    pub allow: Vec<IpAddr>,
    /// The only ports the proxy connects to, for every request.
    pub ports: Vec<u16>,
    pub head_timeout: Duration,
    /// Covers resolving the name and connecting.
    pub connect_timeout: Duration,
    /// A tunnel with no bytes moving either way for this long is closed.
    pub idle_timeout: Duration,
    /// This VM's permits, one per open connection; a connection over the limit waits for one.
    pub connections: Arc<Semaphore>,
    /// This VM's permits for connection attempts beside a connection's first; without one, the next address waits.
    pub racers: Arc<Semaphore>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            ports: vec![80, 443],
            head_timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(5 * 60),
            connections: Arc::new(Semaphore::new(VM_CONNECTIONS)),
            racers: Arc::new(Semaphore::new(VM_RACERS)),
        }
    }
}

impl Policy {
    fn permits(&self, ip: IpAddr) -> bool {
        self.allow.contains(&ip) || !is_refused(ip)
    }
}

/// Handles one proxied connection: `CONNECT host:port`, or one plain HTTP request with an absolute `http://` URI.
pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(
    mut guest: S,
    resolver: &impl Resolve,
    policy: &Policy,
) {
    // The VM's own permit first, so a VM at its limit holds none of the shared ones.
    let _vm_permit = policy.connections.acquire().await;
    let _permit = CONNECTIONS.acquire().await;
    match open(&mut guest, resolver, policy).await {
        Ok((mut upstream, first)) => {
            let spliced = async {
                upstream.write_all(&first).await?;
                splice(&mut guest, upstream, policy.idle_timeout).await
            };
            if let Err(error) = spliced.await {
                tracing::debug!(%error, "proxied connection ended with an error");
            }
        }
        Err(reject) => {
            tracing::debug!(status = reject.status, reason = %reject.reason, "proxy refused a connection");
            let answered = async {
                guest.write_all(reject.response().as_bytes()).await?;
                guest.shutdown().await
            };
            if let Err(error) = answered.await {
                tracing::debug!(%error, "the guest left before the proxy's answer");
            }
        }
    }
}

/// Copies both ways until both sides finish sending, or until nothing has moved either way for `idle`.
async fn splice<S: AsyncRead + AsyncWrite + Unpin>(
    guest: &mut S,
    upstream: TcpStream,
    idle: Duration,
) -> io::Result<()> {
    let moved = Moved(Instant::now(), AtomicU64::new(0));
    let (guest_read, guest_write) = tokio::io::split(guest);
    let (upstream_read, upstream_write) = upstream.into_split();
    let both = async {
        tokio::try_join!(
            pump(guest_read, upstream_write, &moved),
            pump(upstream_read, guest_write, &moved),
        )
    };
    let idle_out = async {
        loop {
            let deadline = moved.last() + idle;
            if Instant::now() >= deadline {
                return;
            }
            sleep_until(deadline).await;
        }
    };
    tokio::select! {
        result = both => result.map(drop),
        () = idle_out => Err(io::Error::new(io::ErrorKind::TimedOut, "no bytes moved for the idle timeout")),
    }
}

/// When a tunnel last carried bytes: its start and the milliseconds after it.
struct Moved(Instant, AtomicU64);

impl Moved {
    fn now(&self) {
        let since = u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.1.store(since, Ordering::Relaxed);
    }

    fn last(&self) -> Instant {
        self.0 + Duration::from_millis(self.1.load(Ordering::Relaxed))
    }
}

/// Copies one way, then passes on the end of the stream so the other way can keep going.
async fn pump(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    moved: &Moved,
) -> io::Result<()> {
    let mut buffer = vec![0u8; 16 << 10];
    loop {
        let read = from.read(&mut buffer).await?;
        if read == 0 {
            return to.shutdown().await;
        }
        moved.now();
        to.write_all(&buffer[..read]).await?;
    }
}

/// Reads and vets the request and connects. Returns the upstream stream and the bytes it must get first.
async fn open<S: AsyncRead + AsyncWrite + Unpin>(
    guest: &mut S,
    resolver: &impl Resolve,
    policy: &Policy,
) -> Result<(TcpStream, Vec<u8>), Reject> {
    let (head, early) = timeout(policy.head_timeout, read_head(guest))
        .await
        .map_err(|_| Reject::new(TIMED_OUT, "the request head took too long"))??;
    let request = parse_head(&head)?;
    let upstream = timeout(
        policy.connect_timeout,
        reach(&request.host, request.port, resolver, policy),
    )
    .await
    .map_err(|_| Reject::new(BAD_GATEWAY, format!("{} timed out", request.host)))??;
    let mut first = match request.forward {
        Some(head) => head,
        None => {
            guest
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .map_err(|error| Reject::new(BAD_REQUEST, error.to_string()))?;
            Vec::new()
        }
    };
    first.extend_from_slice(&early);
    Ok((upstream, first))
}

/// Resolves once, refuses unless every address is permitted, then races the vetted addresses.
async fn reach(
    host: &Host,
    port: u16,
    resolver: &impl Resolve,
    policy: &Policy,
) -> Result<TcpStream, Reject> {
    if !policy.ports.contains(&port) {
        return Err(Reject::new(
            FORBIDDEN,
            format!(
                "{host} is on port {port}, not one of the proxy's ports {:?}",
                policy.ports
            ),
        ));
    }
    let ips = match host {
        Host::Ip(ip) => vec![*ip],
        Host::Name(name) => resolver.resolve(name).await.map_err(|error| {
            Reject::new(BAD_GATEWAY, format!("could not resolve {name}: {error}"))
        })?,
    };
    if let Some(ip) = ips.iter().find(|ip| !policy.permits(**ip)) {
        return Err(Reject::new(
            FORBIDDEN,
            format!("{host} is {ip}, a private or local address"),
        ));
    }
    if let Some(ip) = ips.iter().find(|ip| is_own_network(**ip, port)) {
        return Err(Reject::new(
            FORBIDDEN,
            format!("{host} is {ip}, this computer's own address or network"),
        ));
    }
    race(host, alternate_families(ips), port, policy).await
}

/// Connects to the first address that answers, starting the next when one fails or stalls. Every address must be vetted.
async fn race(
    host: &Host,
    ips: Vec<IpAddr>,
    port: u16,
    policy: &Policy,
) -> Result<TcpStream, Reject> {
    let mut failure = format!("{host} has no address");
    let mut waiting = ips.into_iter();
    // Dropping the set, on a win or on the caller's timeout, cancels the attempts still in it.
    let mut attempts = JoinSet::new();
    loop {
        // A lone attempt is covered by the connection's own permit.
        let alone = attempts.is_empty();
        let racer = (!alone)
            .then(|| policy.racers.clone().try_acquire_owned().ok())
            .flatten();
        if (alone || racer.is_some())
            && let Some(ip) = waiting.next()
        {
            attempts.spawn(async move {
                let _racer = racer;
                (ip, TcpStream::connect((ip.to_canonical(), port)).await)
            });
        }
        tokio::select! {
            biased;
            Some(attempt) = attempts.join_next() => match attempt {
                Ok((_, Ok(stream))) => return refuse_own_address(stream, host),
                Ok((ip, Err(error))) => {
                    failure = format!("could not connect to {host} at {ip}: {error}");
                }
                Err(error) => failure = format!("could not connect to {host}: {error}"),
            },
            () = sleep(CONNECT_STAGGER), if waiting.len() > 0 => {}
            else => return Err(Reject::new(BAD_GATEWAY, failure)),
        }
    }
}

/// Alternates IPv6 and IPv4 from the resolver's first choice, so one broken family delays a connection only once.
fn alternate_families(ips: Vec<IpAddr>) -> Vec<IpAddr> {
    let is_v4 = |ip: &IpAddr| ip.to_canonical().is_ipv4();
    let first_is_v4 = ips.first().is_some_and(is_v4);
    let (preferred, other): (Vec<_>, Vec<_>) =
        ips.into_iter().partition(|ip| is_v4(ip) == first_is_v4);
    let mut other = other.into_iter();
    let mut ordered = Vec::new();
    for ip in preferred {
        ordered.push(ip);
        ordered.extend(other.next());
    }
    ordered.extend(other);
    ordered
}

/// Whether the host would send to `ip` from `ip` itself or, for IPv6, from the same /64. Routing a UDP socket sends nothing.
fn is_own_network(ip: IpAddr, port: u16) -> bool {
    let ip = ip.to_canonical();
    let unspecified = match ip {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    let socket = UdpSocket::bind((unspecified, 0));
    let local = socket.and_then(|socket| {
        socket.connect((ip, port))?;
        socket.local_addr()
    });
    local.is_ok_and(|local| shares_network(local.ip(), ip))
}

fn shares_network(local: IpAddr, target: IpAddr) -> bool {
    match (local, target) {
        (IpAddr::V6(local), IpAddr::V6(target)) => local.segments()[..4] == target.segments()[..4],
        _ => local == target,
    }
}

/// Backstop for `is_own_network`: a connection to the host's own address has it at both ends; measured on Linux.
fn refuse_own_address(stream: TcpStream, host: &Host) -> Result<TcpStream, Reject> {
    let ends = (stream.local_addr(), stream.peer_addr());
    let (Ok(local), Ok(peer)) = ends else {
        return Err(Reject::new(BAD_GATEWAY, format!("{host} hung up")));
    };
    if local.ip().to_canonical() == peer.ip().to_canonical() {
        return Err(Reject::new(
            FORBIDDEN,
            format!("{host} is {}, this computer's own address", peer.ip()),
        ));
    }
    Ok(stream)
}

/// Loopback, private, shared, link-local, multicast and reserved addresses, and IPv6 forms that embed them.
fn is_refused(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_refused_v4(ip),
        IpAddr::V6(ip) => is_refused_v6(ip),
    }
}

fn is_refused_v4(ip: Ipv4Addr) -> bool {
    match ip.octets() {
        [0 | 10 | 127, ..] => true,
        [100, b, ..] => b & 0xc0 == 64,
        [169, 254, ..] | [192, 168, ..] | [192, 0, 0 | 2, _] | [192, 88, 99, _] => true,
        [198, 18 | 19, ..] | [198, 51, 100, _] | [203, 0, 113, _] => true,
        // Azure's host endpoint, reachable from any VM there.
        [168, 63, 129, 16] => true,
        [172, b, ..] => b & 0xf0 == 16,
        // Multicast, reserved and broadcast: everything from 224.0.0.0 up.
        [a, ..] => a >= 224,
    }
}

fn is_refused_v6(ip: Ipv6Addr) -> bool {
    let v4 = |hi: u16, lo: u16| Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
    match ip.segments() {
        // ::/96 holds the unspecified and loopback addresses and the deprecated IPv4-compatible form.
        [0, 0, 0, 0, 0, 0, _, _] => true,
        // IPv4-mapped, SIIT's IPv4-translated ::ffff:0:0/96, and NAT64.
        [0, 0, 0, 0, 0, 0xffff, hi, lo]
        | [0, 0, 0, 0, 0xffff, 0, hi, lo]
        | [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => is_refused_v4(v4(hi, lo)),
        // Local-use NAT64 only exists inside private networks.
        [0x64, 0xff9b, 1, ..] => true,
        [0x2002, hi, lo, ..] => is_refused_v4(v4(hi, lo)),
        // Documentation 2001:db8::/32 and discard-only 100::/64.
        [0x2001, 0xdb8, ..] | [0x100, 0, 0, 0, ..] => true,
        // Teredo: the server's address, then the client's with every bit flipped.
        [0x2001, 0, server_hi, server_lo, _, _, client_hi, client_lo] => {
            is_refused_v4(v4(server_hi, server_lo)) || is_refused_v4(v4(!client_hi, !client_lo))
        }
        // Unique local fc00::/7, link-local and the old site-local fe80::/9, multicast ff00::/8.
        [first, ..] => first & 0xfe00 == 0xfc00 || first & 0xff80 == 0xfe80 || first >> 8 == 0xff,
    }
}

/// Reads up to the blank line that ends the head. Returns the head without it and whatever arrived after it.
async fn read_head<S: AsyncRead + Unpin>(guest: &mut S) -> Result<(Vec<u8>, Vec<u8>), Reject> {
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    loop {
        let read = guest
            .read(&mut chunk)
            .await
            .map_err(|error| Reject::new(BAD_REQUEST, error.to_string()))?;
        if read == 0 {
            return Err(Reject::new(
                BAD_REQUEST,
                "the request ended inside its head",
            ));
        }
        let from = head.len().saturating_sub(3);
        head.extend_from_slice(&chunk[..read]);
        let end = head[from..]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|at| from + at);
        if let Some(end) = end.filter(|end| *end <= MAX_HEAD) {
            let early = head.split_off(end + 4);
            head.truncate(end);
            return Ok((head, early));
        }
        if head.len() > MAX_HEAD {
            return Err(Reject::new(BAD_REQUEST, "the request head is over 16 KiB"));
        }
    }
}

/// Where to connect, and for plain HTTP the rewritten head to send there.
struct Request {
    host: Host,
    port: u16,
    forward: Option<Vec<u8>>,
}

#[derive(Debug)]
enum Host {
    Ip(IpAddr),
    Name(String),
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(ip) => ip.fmt(f),
            Self::Name(name) => name.fmt(f),
        }
    }
}

fn parse_head(head: &[u8]) -> Result<Request, Reject> {
    let malformed = |what: &str| Reject::new(BAD_REQUEST, format!("malformed {what}"));
    // Latin-1 maps each byte to one char, so header values pass through byte for byte; the rest must be ASCII anyway.
    let head: String = head.iter().map(|&b| char::from(b)).collect();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let parts: Vec<&str> = request_line.split(' ').collect();
    let [method, target, version] = parts[..] else {
        return Err(malformed("request line"));
    };
    if !is_token(method)
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || !target.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(malformed("request line"));
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(|| malformed("header"))?;
        if !is_token(name) || value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(malformed("header"));
        }
        headers.push((name, value.trim_matches([' ', '\t'])));
    }

    if method == "CONNECT" {
        let (host, port) = parse_authority(target, None)?;
        return Ok(Request {
            host,
            port,
            forward: None,
        });
    }
    let rest = target
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .map(|_| &target[7..])
        .ok_or_else(|| Reject::new(BAD_REQUEST, "expected CONNECT or an absolute http:// URI"))?;
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.contains('@') || target.contains('#') {
        return Err(malformed("URI"));
    }
    let (host, port) = parse_authority(authority, Some(80))?;
    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut forward = format!("{method} {slash}{path} {version}\r\nHost: {authority}\r\n");
    for (name, value) in headers {
        if !HOP_HEADERS.iter().any(|hop| name.eq_ignore_ascii_case(hop)) {
            forward.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    forward.push_str("Connection: close\r\n\r\n");
    Ok(Request {
        host,
        port,
        forward: Some(forward.chars().map(|c| c as u8).collect()),
    })
}

/// `host[:port]` or `[ipv6][:port]`. IP literals count only in their standard forms.
fn parse_authority(authority: &str, default_port: Option<u16>) -> Result<(Host, u16), Reject> {
    let malformed = || Reject::new(BAD_REQUEST, format!("malformed host {authority}"));
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let (ip, port) = rest.split_once(']').ok_or_else(malformed)?;
            let ip: Ipv6Addr = ip.parse().map_err(|_| malformed())?;
            (Host::Ip(ip.into()), port)
        }
        None => {
            let (name, port) = authority.split_at(authority.find(':').unwrap_or(authority.len()));
            (parse_host(name).ok_or_else(malformed)?, port)
        }
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => default_port,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            digits.parse().ok().filter(|port| *port != 0)
        }
        _ => None,
    };
    let port = port.ok_or_else(malformed)?;
    if let Host::Name(name) = &host
        && name
            .trim_end_matches('.')
            .rsplit('.')
            .next()
            .is_some_and(|label| label.starts_with(|c: char| c.is_ascii_digit()))
    {
        // Resolvers and URL parsers read a name ending in a number as IPv4: 127.1, 0x7f.1, 2130706433.
        return Err(Reject::new(
            FORBIDDEN,
            format!("{name} is neither a dotted-quad address nor a host name"),
        ));
    }
    Ok((host, port))
}

fn parse_host(host: &str) -> Option<Host> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(Host::Ip(ip.into()));
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    (name.len() <= 253 && name.split('.').all(label)).then(|| Host::Name(host.to_owned()))
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

const BAD_REQUEST: &str = "400 Bad Request";
const FORBIDDEN: &str = "403 Forbidden";
const TIMED_OUT: &str = "408 Request Timeout";
const BAD_GATEWAY: &str = "502 Bad Gateway";

/// Why the proxy answered instead of connecting: a status line and the one-line reason it sends as the body.
#[derive(Debug)]
struct Reject {
    status: &'static str,
    reason: String,
}

impl Reject {
    fn new(status: &'static str, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason: reason.into(),
        }
    }

    fn response(&self) -> String {
        format!(
            "HTTP/1.1 {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}\n",
            self.status,
            self.reason.len() + 1,
            self.reason
        )
    }
}

#[cfg(test)]
mod tests;
