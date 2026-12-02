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
use tokio::time::{Instant, sleep_until, timeout};

/// The request line and headers, read whole before anything is forwarded.
const MAX_HEAD: usize = 16 << 10;

/// Open connections across every VM. A macOS GUI app can start with only 256 file descriptors.
static CONNECTIONS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(128));

/// Open connections for one VM, so one VM cannot use up `CONNECTIONS` for the others.
const VM_CONNECTIONS: usize = 32;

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

/// Resolves once, refuses unless every address is permitted, then connects to a vetted address.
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
    let mut failure = format!("{host} has no address");
    for ip in &ips {
        match TcpStream::connect((ip.to_canonical(), port)).await {
            Ok(stream) => return refuse_own_address(stream, host),
            Err(error) => failure = format!("could not connect to {host} at {ip}: {error}"),
        }
    }
    Err(Reject::new(BAD_GATEWAY, failure))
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    /// Resolves every name to the same addresses.
    #[derive(Clone)]
    struct Fixed(Vec<IpAddr>);

    impl Resolve for Fixed {
        async fn resolve(&self, _host: &str) -> io::Result<Vec<IpAddr>> {
            Ok(self.0.clone())
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("an address")
    }

    /// A policy that lets the test's local server through: its addresses and its random port.
    fn allowing(addresses: &[&str], port: u16) -> Policy {
        Policy {
            allow: addresses.iter().map(|text| ip(text)).collect(),
            ports: vec![port],
            ..Policy::default()
        }
    }

    /// Sends `request` through `serve`, closes the guest's sending side, and returns everything the guest got back.
    async fn exchange(request: &[u8], resolver: &impl Resolve, policy: &Policy) -> String {
        let (mut guest, host) = tokio::io::duplex(64 << 10);
        let guest_side = async {
            guest.write_all(request).await.expect("writes");
            guest.shutdown().await.expect("shuts down");
            let mut answer = Vec::new();
            guest.read_to_end(&mut answer).await.expect("reads");
            String::from_utf8(answer).expect("UTF-8")
        };
        let both = async { tokio::join!(serve(host, resolver, policy), guest_side).1 };
        timeout(Duration::from_secs(5), both)
            .await
            .expect("the exchange ended")
    }

    async fn assert_no_connection(listener: &TcpListener) {
        let accepted = timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(accepted.is_err(), "the proxy connected: {accepted:?}");
    }

    fn embedded(v4: Ipv4Addr) -> [Ipv6Addr; 6] {
        let bits = u32::from(v4);
        let (hi, lo) = ((bits >> 16) as u16, bits as u16);
        let public = 0x0808;
        [
            v4.to_ipv6_mapped(),
            Ipv6Addr::new(0, 0, 0, 0, 0xffff, 0, hi, lo),
            Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, hi, lo),
            Ipv6Addr::new(0x2002, hi, lo, 0, 0, 0, 0, 1),
            Ipv6Addr::new(0x2001, 0, hi, lo, 0, 0, !public, !public),
            Ipv6Addr::new(0x2001, 0, public, public, 0x8000, 0, !hi, !lo),
        ]
    }

    #[test]
    fn every_refused_range_is_refused_at_both_edges_and_its_neighbours_are_not() {
        let refused_v4 = [
            "0.0.0.0",
            "0.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "100.64.0.0",
            "100.127.255.255",
            "127.0.0.0",
            "127.255.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.255.255",
            "192.0.0.0",
            "192.0.0.255",
            "192.0.2.0",
            "192.0.2.255",
            "192.88.99.0",
            "192.88.99.255",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.0",
            "198.51.100.255",
            "203.0.113.0",
            "203.0.113.255",
            "168.63.129.16",
            "224.0.0.0",
            "239.255.255.255",
            "240.0.0.0",
            "255.255.255.255",
        ];
        let public_v4 = [
            "1.0.0.0",
            "8.8.8.8",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "191.255.255.255",
            "192.0.1.0",
            "192.0.1.255",
            "192.0.3.0",
            "192.88.98.255",
            "192.88.100.0",
            "198.17.255.255",
            "198.20.0.0",
            "198.51.99.255",
            "198.51.101.0",
            "203.0.112.255",
            "203.0.114.0",
            "168.63.129.15",
            "168.63.129.17",
            "223.255.255.255",
        ];
        for text in refused_v4 {
            let v4: Ipv4Addr = text.parse().expect("an address");
            assert!(is_refused(v4.into()), "{text} passed");
            for v6 in embedded(v4) {
                assert!(is_refused(v6.into()), "{v6}, holding {text}, passed");
            }
        }
        for text in public_v4 {
            let v4: Ipv4Addr = text.parse().expect("an address");
            assert!(!is_refused(v4.into()), "{text} was refused");
            for v6 in embedded(v4) {
                assert!(!is_refused(v6.into()), "{v6}, holding {text}, was refused");
            }
        }
        let refused_v6 = [
            "::",
            "::1",
            "::ffff",
            "::ffff:ffff",
            "::8.8.8.8",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fec0::",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "64:ff9b:1::",
            "64:ff9b:1:ffff:ffff:ffff:ffff:ffff",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
            "2001:0:4136:e378:8000:63bf:80ff:fffe",
            "2001:db8::",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
            "100::",
            "100::ffff:ffff:ffff:ffff",
        ];
        let public_v6 = [
            "::1:0:0",
            "fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe00::",
            "fe7f:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:4860:4860::8888",
            "64:ff9b::1:0:0",
            "64:ff9b:2::",
            "2001:1::",
            "2003::",
            "1::",
            "2001:0:4136:e378:8000:63bf:f7f7:f7f7",
            "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
            "2001:db9::",
            "ff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "100:0:0:1::",
        ];
        for text in refused_v6 {
            assert!(is_refused(ip(text)), "{text} passed");
        }
        for text in public_v6 {
            assert!(!is_refused(ip(text)), "{text} was refused");
        }
    }

    #[tokio::test]
    async fn a_refused_target_gets_403_and_no_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.1")]);
        let answer = exchange(
            format!("CONNECT example.test:{port} HTTP/1.1\r\n\r\n").as_bytes(),
            &resolver,
            &Policy {
                ports: vec![port],
                ..Policy::default()
            },
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
        assert!(
            answer.ends_with("example.test is 127.0.0.1, a private or local address\n"),
            "{answer}"
        );
        assert_no_connection(&listener).await;
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn a_port_outside_the_list_gets_403_and_no_connection_over_connect_and_plain_http() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let policy = Policy {
            ports: vec![80, 443],
            ..allowing(&["127.0.0.2"], port)
        };
        for request in [
            format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n"),
            format!("GET http://public.test:{port}/ HTTP/1.1\r\n\r\n"),
        ] {
            let answer = exchange(request.as_bytes(), &resolver, &policy).await;
            assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
            assert!(
                answer.ends_with(&format!(
                    "public.test is on port {port}, not one of the proxy's ports [80, 443]\n"
                )),
                "{answer}"
            );
        }
        assert_no_connection(&listener).await;
    }

    #[tokio::test]
    async fn ports_80_and_443_and_a_plain_request_without_a_port_pass_the_port_rule() {
        // A private address is checked after the port, so passing the port rule shows as the address refusal.
        let resolver = Fixed(vec![ip("10.0.0.1")]);
        for request in [
            "CONNECT public.test:443 HTTP/1.1\r\n\r\n",
            "CONNECT public.test:80 HTTP/1.1\r\n\r\n",
            "GET http://public.test:443/ HTTP/1.1\r\n\r\n",
            "GET http://public.test/ HTTP/1.1\r\n\r\n",
        ] {
            let answer = exchange(request.as_bytes(), &resolver, &Policy::default()).await;
            assert!(
                answer.ends_with("public.test is 10.0.0.1, a private or local address\n"),
                "{request:?} got {answer}"
            );
        }
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn a_port_added_to_the_list_is_reached() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let policy = Policy {
            ports: vec![80, 443, port],
            ..allowing(&["127.0.0.2"], port)
        };
        let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
        let server = tokio::spawn(async move { listener.accept().await.map(drop) });
        let answer = exchange(request.as_bytes(), &resolver, &policy).await;
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(server.await.expect("joins").is_ok());
    }

    #[tokio::test]
    async fn a_name_with_one_private_address_is_refused_even_when_another_is_allowed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.1"), ip("10.0.0.1")]);
        let answer = exchange(
            format!("CONNECT mixed.test:{port} HTTP/1.1\r\n\r\n").as_bytes(),
            &resolver,
            &allowing(&["127.0.0.1"], port),
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
        assert!(answer.contains("10.0.0.1"), "{answer}");
        assert_no_connection(&listener).await;
    }

    #[tokio::test]
    async fn numeric_hosts_that_are_not_standard_literals_never_reach_the_resolver_or_a_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        // Were a form taken as a name, this resolver and policy would connect it to the listener.
        let resolver = Fixed(vec![ip("127.0.0.1")]);
        let policy = allowing(&["127.0.0.1"], port);
        let hosts = [
            "2130706433",
            "0x7f000001",
            "0x7f.1",
            "127.1",
            "127.0.1",
            "0177.0.0.1",
            "127.000.000.001",
            "127.0.0.1.",
            "0x7f.0.0.1",
            "017700000001",
            "0.0.0.0",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[::ffff:7f00:1]",
        ];
        for host in hosts {
            for request in [
                format!("CONNECT {host}:{port} HTTP/1.1\r\n\r\n"),
                format!("GET http://{host}:{port}/ HTTP/1.1\r\n\r\n"),
            ] {
                let answer = exchange(request.as_bytes(), &resolver, &policy).await;
                assert!(
                    answer.starts_with("HTTP/1.1 403 ") || answer.starts_with("HTTP/1.1 400 "),
                    "{request:?} got {answer}"
                );
            }
        }
        assert_no_connection(&listener).await;
    }

    #[tokio::test]
    async fn a_connection_to_this_computers_own_address_is_refused_before_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.1")]);
        let answer = exchange(
            format!("CONNECT self.test:{port} HTTP/1.1\r\n\r\n").as_bytes(),
            &resolver,
            &allowing(&["127.0.0.1"], port),
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
        assert!(
            answer.ends_with("self.test is 127.0.0.1, this computer's own address or network\n"),
            "{answer}"
        );
        assert_no_connection(&listener).await;
    }

    /// The address this computer sends from toward the internet: its LAN address behind a router.
    fn lan_address() -> IpAddr {
        let socket = UdpSocket::bind("0.0.0.0:0").expect("binds");
        socket.connect("8.8.8.8:53").expect("has a route");
        socket.local_addr().expect("has an address").ip()
    }

    #[tokio::test]
    async fn this_computers_lan_address_gets_the_same_403_open_or_closed_and_no_connection() {
        let lan = lan_address();
        let resolver = Fixed(vec![lan]);
        let listener = TcpListener::bind((lan, 0)).await.expect("binds");
        let open_port = listener.local_addr().expect("has an address").port();
        let closed_port = TcpListener::bind((lan, 0))
            .await
            .expect("binds")
            .local_addr()
            .expect("has an address")
            .port();
        let policy = Policy {
            allow: vec![lan],
            ports: vec![open_port, closed_port],
            ..Policy::default()
        };
        for port in [open_port, closed_port] {
            let request = format!("CONNECT lan.test:{port} HTTP/1.1\r\n\r\n");
            let answer = exchange(request.as_bytes(), &resolver, &policy).await;
            assert_eq!(
                answer.split_once("\r\n\r\n").map(|(_, body)| body),
                Some(
                    format!("lan.test is {lan}, this computer's own address or network\n").as_str()
                ),
                "port {port}: {answer}"
            );
        }
        assert_no_connection(&listener).await;
    }

    #[test]
    fn ipv6_neighbours_share_the_first_64_bits_and_ipv4_must_match_exactly() {
        let shared = [
            ("2001:db8:1:2::5", "2001:db8:1:2:ffff:ffff:ffff:ffff"),
            ("2001:db8:1:2::5", "2001:db8:1:2::5"),
            ("10.0.0.1", "10.0.0.1"),
        ];
        let separate = [
            ("2001:db8:1:2::5", "2001:db8:1:3::5"),
            ("2001:db8:1:2::5", "2001:db8:0:2::5"),
            ("10.0.0.1", "10.0.0.2"),
            ("::ffff:10.0.0.1", "10.0.0.1"),
        ];
        for (local, target) in shared {
            assert!(shares_network(ip(local), ip(target)), "{local} {target}");
        }
        for (local, target) in separate {
            assert!(!shares_network(ip(local), ip(target)), "{local} {target}");
        }
    }

    /// Counts lookups and answers each with the same addresses.
    struct Counting(AtomicUsize, Vec<IpAddr>);

    impl Resolve for Counting {
        async fn resolve(&self, _host: &str) -> io::Result<Vec<IpAddr>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(self.1.clone())
        }
    }

    // A second lookup could return a private address after the first was vetted, so there is exactly one.
    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn each_request_resolves_its_name_exactly_once() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let accepting = tokio::spawn(async move {
            for _ in 0..2 {
                drop(listener.accept().await.expect("accepts"));
            }
        });
        let policy = allowing(&["127.0.0.2"], port);
        for request in [
            format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n"),
            format!("GET http://public.test:{port}/ HTTP/1.1\r\n\r\n"),
        ] {
            let resolver = Counting(AtomicUsize::new(0), vec![ip("127.0.0.2")]);
            exchange(request.as_bytes(), &resolver, &policy).await;
            assert_eq!(resolver.0.load(Ordering::SeqCst), 1, "{request:?}");
        }
        accepting.await.expect("joins");
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn a_vm_at_its_budget_waits_while_another_vm_still_connects() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let full = Policy {
            connections: Arc::new(Semaphore::new(1)),
            ..allowing(&["127.0.0.2"], port)
        };
        let other = allowing(&["127.0.0.2"], port);
        let start = |guest, policy: &Policy| {
            let (resolver, policy) = (resolver.clone(), policy.clone());
            tokio::spawn(async move { serve(guest, &resolver, &policy).await })
        };
        let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
        let (mut first, first_host) = tokio::io::duplex(1024);
        let first_served = start(first_host, &full);
        first.write_all(request.as_bytes()).await.expect("writes");
        let (upstream, _) = listener.accept().await.expect("accepts the first");
        let (mut second, second_host) = tokio::io::duplex(1024);
        let second_served = start(second_host, &full);
        second.write_all(request.as_bytes()).await.expect("writes");
        assert_no_connection(&listener).await;
        let (mut third, third_host) = tokio::io::duplex(1024);
        let third_served = start(third_host, &other);
        third.write_all(request.as_bytes()).await.expect("writes");
        let accepted = timeout(Duration::from_secs(5), listener.accept()).await;
        assert!(accepted.is_ok(), "the other VM never connected");
        drop((third, accepted));
        third_served.await.expect("the third ends");
        drop((first, upstream));
        first_served.await.expect("the first ends");
        let accepted = timeout(Duration::from_secs(5), listener.accept()).await;
        assert!(accepted.is_ok(), "the second never connected");
        drop((second, accepted));
        second_served.await.expect("the second ends");
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn an_idle_tunnel_is_closed_and_gives_back_its_permit() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let policy = Policy {
            idle_timeout: Duration::from_millis(200),
            ..allowing(&["127.0.0.2"], port)
        };
        let (mut guest, host) = tokio::io::duplex(1024);
        let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
        guest.write_all(request.as_bytes()).await.expect("writes");
        let accepting = async { listener.accept().await.expect("accepts") };
        let served = timeout(Duration::from_secs(5), async {
            tokio::join!(serve(host, &resolver, &policy), accepting).1
        })
        .await;
        assert!(served.is_ok(), "the idle tunnel stayed open");
        assert_eq!(policy.connections.available_permits(), VM_CONNECTIONS);
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn a_tunnel_that_keeps_trickling_outlives_the_idle_timeout() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let trickle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                socket.write_all(b".").await.expect("writes");
            }
        });
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let policy = Policy {
            idle_timeout: Duration::from_millis(300),
            ..allowing(&["127.0.0.2"], port)
        };
        let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
        // The guest sends nothing after its head, so only the upstream's bytes keep the tunnel open.
        let answer = exchange(request.as_bytes(), &resolver, &policy).await;
        assert_eq!(
            answer,
            "HTTP/1.1 200 Connection established\r\n\r\n.........."
        );
        trickle.await.expect("joins");
    }

    #[test]
    fn header_values_pass_through_byte_for_byte() {
        let head = b"GET http://a.test/ HTTP/1.1\r\nX-Name: caf\xe9";
        let forward = parse_head(head).ok().and_then(|request| request.forward);
        assert_eq!(
            forward.as_deref(),
            Some(
                &b"GET / HTTP/1.1\r\nHost: a.test\r\nX-Name: caf\xe9\r\nConnection: close\r\n\r\n"
                    [..]
            )
        );
    }

    // The listener stands in for a public host. 127.0.0.2 gets source 127.0.0.1, so the own-address check passes.
    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn connect_tunnels_both_ways_including_bytes_sent_with_the_head() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let echo = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let (mut read, mut write) = socket.split();
            tokio::io::copy(&mut read, &mut write)
                .await
                .expect("echoes");
        });
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let policy = allowing(&["127.0.0.2"], port);
        let request = format!(
            "CONNECT public.test:{port} HTTP/1.1\r\nHost: public.test:{port}\r\n\r\nearly "
        );
        let (mut guest, host) = tokio::io::duplex(64 << 10);
        let guest_side = async {
            guest.write_all(request.as_bytes()).await.expect("writes");
            guest.write_all(b"late").await.expect("writes");
            guest.shutdown().await.expect("shuts down");
            let mut answer = String::new();
            guest.read_to_string(&mut answer).await.expect("reads");
            answer
        };
        let answer = tokio::join!(serve(host, &resolver, &policy), guest_side).1;
        assert_eq!(
            answer,
            "HTTP/1.1 200 Connection established\r\n\r\nearly late"
        );
        echo.await.expect("joins");
    }

    #[tokio::test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS has only 127.0.0.1 on its loopback interface"
    )]
    async fn a_plain_request_is_rewritten_to_origin_form_and_the_response_relayed() {
        let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
        let port = listener.local_addr().expect("has an address").port();
        let origin = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut received = Vec::new();
            socket.read_to_end(&mut received).await.expect("reads");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .expect("writes");
            String::from_utf8(received).expect("UTF-8")
        });
        let resolver = Fixed(vec![ip("127.0.0.2")]);
        let request = format!(
            "POST http://public.test:{port}/path?q=1 HTTP/1.1\r\nHost: elsewhere.test\r\nProxy-Connection: keep-alive\r\n\
             Content-Length: 4\r\nconnection: keep-alive\r\nAccept:  */* \r\n\r\nbody"
        );
        let answer = exchange(
            request.as_bytes(),
            &resolver,
            &allowing(&["127.0.0.2"], port),
        )
        .await;
        assert_eq!(answer, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        assert_eq!(
            origin.await.expect("joins"),
            format!(
                "POST /path?q=1 HTTP/1.1\r\nHost: public.test:{port}\r\nContent-Length: 4\r\nAccept: */*\r\n\
                 Connection: close\r\n\r\nbody"
            )
        );
    }

    #[tokio::test]
    async fn a_head_over_16_kib_is_refused() {
        let resolver = Fixed(vec![ip("8.8.8.8")]);
        let mut request = b"GET http://public.test/ HTTP/1.1\r\nX-Pad: ".to_vec();
        request.resize(MAX_HEAD + 1, b'a');
        let answer = exchange(&request, &resolver, &Policy::default()).await;
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            answer.ends_with("the request head is over 16 KiB\n"),
            "{answer}"
        );
    }

    #[tokio::test]
    async fn a_slow_head_times_out() {
        let resolver = Fixed(vec![ip("8.8.8.8")]);
        let policy = Policy {
            head_timeout: Duration::from_millis(100),
            ..Policy::default()
        };
        let (mut guest, host) = tokio::io::duplex(1024);
        let guest_side = async {
            guest
                .write_all(b"GET http://public.test/ HTTP/1.1\r\n")
                .await
                .expect("writes");
            let mut answer = String::new();
            guest.read_to_string(&mut answer).await.expect("reads");
            answer
        };
        let answer = timeout(Duration::from_secs(5), async {
            tokio::join!(serve(host, &resolver, &policy), guest_side).1
        })
        .await
        .expect("the proxy gave up on its own");
        assert!(answer.starts_with("HTTP/1.1 408 "), "{answer}");
    }

    #[test]
    fn malformed_heads_are_refused_with_400() {
        let heads = [
            "GET http://a.test/ HTTP/1.1 extra",
            "GET  http://a.test/ HTTP/1.1",
            "GET http://a.test/ HTTP/2",
            "GET / HTTP/1.1",
            "GET https://a.test/ HTTP/1.1",
            "GET http://user@a.test/ HTTP/1.1",
            "GET http://a.test/#frag HTTP/1.1",
            "GET http://a.test:/ HTTP/1.1",
            "GET http://a.test:+80/ HTTP/1.1",
            "GET http://a.test:0/ HTTP/1.1",
            "GET http://a.test:65536/ HTTP/1.1",
            "CONNECT a.test HTTP/1.1",
            "CONNECT ::1:443 HTTP/1.1",
            "CONNECT [fe80::1%25eth0]:443 HTTP/1.1",
            "CONNECT a test:443 HTTP/1.1",
            "CONNECT a.test:443 HTTP/1.1\r\nBad Name: x",
            "CONNECT a.test:443 HTTP/1.1\r\n folded: x",
            "CONNECT a.test:443 HTTP/1.1\r\nX: a\nb",
            "CONNECT a.test:443 HTTP/1.1\nX: y",
            "GET http://caf\u{e9}.test/ HTTP/1.1",
        ];
        for head in heads {
            let status = parse_head(head.as_bytes())
                .err()
                .map(|reject| reject.status);
            assert_eq!(status, Some(BAD_REQUEST), "{head:?}");
        }
    }
}
