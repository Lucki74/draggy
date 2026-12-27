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
            Some(format!("lan.test is {lan}, this computer's own address or network\n").as_str()),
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
            &b"GET / HTTP/1.1\r\nHost: a.test\r\nX-Name: caf\xe9\r\nConnection: close\r\n\r\n"[..]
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
    let request =
        format!("CONNECT public.test:{port} HTTP/1.1\r\nHost: public.test:{port}\r\n\r\nearly ");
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

/// Listens with a backlog already full, so Linux drops every new SYN and a connection attempt stalls.
struct Stalled {
    _listener: TcpListener,
    _fillers: JoinSet<io::Result<TcpStream>>,
}

impl Stalled {
    fn bind(address: &str, port: u16) -> Self {
        let socket = tokio::net::TcpSocket::new_v4().expect("opens");
        let address = std::net::SocketAddr::new(ip(address), port);
        socket.bind(address).expect("binds");
        let listener = socket.listen(1).expect("listens");
        let mut fillers = JoinSet::new();
        for _ in 0..4 {
            fillers.spawn(TcpStream::connect(address));
        }
        Self {
            _listener: listener,
            _fillers: fillers,
        }
    }
}

/// Asks for a tunnel to `addresses` with the first `stalled` of them blackholed, and times the answer.
async fn race_to(
    addresses: &[&str],
    stalled: usize,
    port: u16,
    adjust: impl FnOnce(&mut Policy),
) -> (String, Duration) {
    let _stalled: Vec<Stalled> = addresses[..stalled]
        .iter()
        .map(|address| Stalled::bind(address, port))
        .collect();
    sleep(Duration::from_millis(100)).await;
    let resolver = Fixed(addresses.iter().map(|text| ip(text)).collect());
    let mut policy = allowing(addresses, port);
    adjust(&mut policy);
    let spare = policy.racers.available_permits();
    let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
    let started = Instant::now();
    let answer = exchange(request.as_bytes(), &resolver, &policy).await;
    let took = started.elapsed();
    // A cancelled attempt gives its permit back when the runtime drops it, just after the race ends.
    sleep(Duration::from_millis(50)).await;
    assert_eq!(policy.racers.available_permits(), spare);
    (answer, took)
}

/// Accepts and closes connections on 127.0.0.2, so a tunnel to it ends at once.
async fn healthy() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
    let port = listener.local_addr().expect("has an address").port();
    let accepting = tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    (port, accepting)
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only Linux stalls on a full backlog"
)]
async fn each_stalled_address_costs_one_stagger_before_the_healthy_one_answers() {
    let addresses = ["127.0.0.3", "127.0.0.4", "127.0.0.2"];
    for stalled in 0..=2 {
        let (port, accepting) = healthy().await;
        let (answer, took) = race_to(&addresses[2 - stalled..], stalled, port, |_| {}).await;
        accepting.abort();
        assert!(answer.starts_with("HTTP/1.1 200 "), "{stalled}: {answer}");
        let least = CONNECT_STAGGER * u32::try_from(stalled).expect("fits");
        assert!(
            took >= least && took < least + CONNECT_STAGGER,
            "{stalled} stalled addresses took {took:?}"
        );
    }
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "Windows retries a refused connection and macOS has only 127.0.0.1"
)]
async fn a_refused_address_moves_on_without_waiting_for_the_stagger() {
    let (port, accepting) = healthy().await;
    let (answer, took) = race_to(&["127.0.0.3", "127.0.0.2"], 0, port, |_| {}).await;
    accepting.abort();
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    assert!(took < CONNECT_STAGGER, "took {took:?}");
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only Linux stalls on a full backlog"
)]
async fn dead_addresses_end_in_502_by_the_connect_timeout() {
    let (port, accepting) = healthy().await;
    accepting.abort();
    let limit = Duration::from_millis(600);
    let shorten = |policy: &mut Policy| policy.connect_timeout = limit;
    let (answer, took) = race_to(&["127.0.0.3", "127.0.0.4"], 2, port, shorten).await;
    assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
    assert!(answer.ends_with("public.test timed out\n"), "{answer}");
    assert!(took >= limit && took < limit * 2, "took {took:?}");

    let (answer, took) = race_to(&["127.0.0.5", "127.0.0.6"], 0, port, |_| {}).await;
    assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
    assert!(answer.contains("at 127.0.0.6: "), "{answer}");
    assert!(took < CONNECT_STAGGER, "took {took:?}");
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only Linux stalls on a full backlog"
)]
async fn a_vm_without_spare_racers_keeps_to_one_attempt_at_a_time() {
    let (port, accepting) = healthy().await;
    let (answer, _) = race_to(&["127.0.0.3", "127.0.0.2"], 1, port, |policy| {
        policy.connect_timeout = Duration::from_millis(800);
        policy.racers = Arc::new(Semaphore::new(0));
    })
    .await;
    accepting.abort();
    assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
}

#[tokio::test]
#[cfg_attr(
    target_os = "macos",
    ignore = "macOS has only 127.0.0.1 on its loopback interface"
)]
async fn a_refused_address_behind_others_stops_the_race_before_any_connection() {
    let listener = TcpListener::bind("127.0.0.2:0").await.expect("binds");
    let port = listener.local_addr().expect("has an address").port();
    let request = format!("CONNECT public.test:{port} HTTP/1.1\r\n\r\n");
    // 10.0.0.1 is private and not allowed; 127.0.0.1 is allowed but is this computer's own address.
    for (last, reason) in [
        ("10.0.0.1", "a private or local address"),
        ("127.0.0.1", "this computer's own address or network"),
    ] {
        let resolver = Fixed(vec![ip("127.0.0.3"), ip("127.0.0.2"), ip(last)]);
        let policy = allowing(&["127.0.0.3", "127.0.0.2", "127.0.0.1"], port);
        let answer = exchange(request.as_bytes(), &resolver, &policy).await;
        assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
        assert!(
            answer.ends_with(&format!("public.test is {last}, {reason}\n")),
            "{answer}"
        );
    }
    assert_no_connection(&listener).await;
}

// Skips the check before connecting, so only the one on the connected stream can refuse.
#[tokio::test]
async fn a_race_won_by_this_computers_own_address_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let port = listener.local_addr().expect("has an address").port();
    let host = Host::Name("self.test".to_owned());
    let won = race(&host, vec![ip("127.0.0.1")], port, &Policy::default()).await;
    let reject = won.expect_err("the own address was let through");
    assert_eq!(reject.status, FORBIDDEN);
    assert_eq!(
        reject.reason,
        "self.test is 127.0.0.1, this computer's own address"
    );
}

#[test]
fn address_families_alternate_from_the_resolvers_first_choice() {
    let order = |texts: &[&str]| alternate_families(texts.iter().map(|text| ip(text)).collect());
    let expected = |texts: &[&str]| texts.iter().map(|text| ip(text)).collect::<Vec<_>>();
    assert_eq!(
        order(&["2003::1", "2003::2", "2003::3", "8.8.8.8", "8.8.4.4"]),
        expected(&["2003::1", "8.8.8.8", "2003::2", "8.8.4.4", "2003::3"])
    );
    assert_eq!(
        order(&["8.8.8.8", "2003::1", "2003::2", "::ffff:8.8.4.4"]),
        expected(&["8.8.8.8", "2003::1", "::ffff:8.8.4.4", "2003::2"])
    );
    assert_eq!(
        order(&["8.8.8.8", "8.8.4.4"]),
        expected(&["8.8.8.8", "8.8.4.4"])
    );
    assert!(order(&[]).is_empty());
}
