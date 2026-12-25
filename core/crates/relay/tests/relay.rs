//! The relay with a real app host and device on either side, over loopback sockets.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_relay::{Options, Relay, Tap, router};
use draggy_remote::client;
use draggy_remote::host::{Event, Host, Identity};
use draggy_remote::message::{AppMessage, Content, DeviceMessage};
use draggy_remote::wire::{Frame, Kind};
use draggy_remote::{encode, noise};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const MARKER: &str = "plaintext-marker-7f3a";

async fn start(tap: Option<Tap>) -> String {
    let relay = tap.map(Relay::tapped).unwrap_or_default();
    let (listener, base) = listen().await;
    tokio::spawn(async move { axum::serve(listener, router(relay)).await });
    base
}

/// A relay behind one proxy, which the tests play by naming the client's address themselves.
async fn start_behind_a_proxy(options: Options) -> String {
    let relay = Relay::with_options(Options {
        proxies: 1,
        ..options
    });
    let (listener, base) = listen().await;
    tokio::spawn(draggy_relay::serve(listener, relay));
    base
}

async fn listen() -> (tokio::net::TcpListener, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    (listener, format!("ws://{address}"))
}

async fn dial_app(base: &str, room: &str, secret: &[u8; 32]) -> Result<Socket, Box<Error>> {
    dial_app_from("", base, room, secret).await
}

async fn dial_app_from(
    client: &str,
    base: &str,
    room: &str,
    secret: &[u8; 32],
) -> Result<Socket, Box<Error>> {
    let mut request = format!("{base}/app/{room}")
        .into_client_request()
        .map_err(Box::new)?;
    let secret = format!("Bearer {}", encode(secret));
    request
        .headers_mut()
        .insert("authorization", secret.parse().unwrap());
    request
        .headers_mut()
        .insert("x-forwarded-for", client.parse().unwrap());
    Ok(connect_async(request).await.map_err(Box::new)?.0)
}

async fn next_binary(socket: &mut Socket) -> Option<Vec<u8>> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .ok()??
        {
            Ok(Message::Binary(bytes)) => return Some(bytes.to_vec()),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Feeds frames from the relay to the host until one gives events other than an open.
async fn pump(app: &mut Socket, host: &mut Host) -> Vec<Event> {
    loop {
        let bytes = next_binary(app).await.expect("a frame for the app");
        let frame = Frame::decode(&bytes).expect("a valid frame");
        let events = host.handle(frame, 1.0);
        let mut rest = Vec::new();
        for event in events {
            match event {
                Event::Send(frame) => app
                    .send(Message::Binary(frame.encode().into()))
                    .await
                    .unwrap(),
                other => rest.push(other),
            }
        }
        if !rest.is_empty() {
            return rest;
        }
    }
}

#[tokio::test]
async fn forwards_only_ciphertext_between_app_and_device() {
    let tap: Tap = Arc::new(Mutex::new(Vec::new()));
    let base = start(Some(tap.clone())).await;
    let mut host = Host::new(Identity::new(), Vec::new());
    let room = encode(&host.identity().room);
    let secret = host.identity().room_secret();
    let mut app = dial_app(&base, &room, &secret).await.unwrap();

    let offer = host.start_pairing(&format!("{base}/"), 0).unwrap();
    let (dialing, first) = client::pair(&offer, &noise::keypair().0, MARKER).unwrap();
    let (mut device, _) = connect_async(format!("{base}/device/{room}"))
        .await
        .unwrap();
    device.send(Message::Binary(first.into())).await.unwrap();

    let events = pump(&mut app, &mut host).await;
    let Some(Event::Paired(paired)) = events.first() else {
        panic!("{events:?}")
    };
    assert_eq!(paired.name, MARKER);
    let answer = next_binary(&mut device).await.unwrap();
    let (mut session, id) = dialing.finish(&answer).unwrap();

    let ask = DeviceMessage::Call {
        id: 1,
        name: "chats.send".into(),
        args: serde_json::json!({ "text": format!("say {MARKER}") }),
    };
    for frame in session.seal(&ask).unwrap() {
        device.send(Message::Binary(frame.into())).await.unwrap();
    }
    let events = pump(&mut app, &mut host).await;
    assert!(
        matches!(&events[..], [Event::Message { device, message }] if *device == id && *message == ask)
    );

    let answer = Content::json(&AppMessage::failed(1, MARKER));
    // The interface is far more pieces than the device's queue holds at once.
    let interface = Content::Binary(MARKER.repeat(500_000).into_bytes());
    for content in [&answer, &interface] {
        let frames: Vec<Frame> = host
            .send(&id, content)
            .into_iter()
            .filter_map(|event| match event {
                Event::Send(frame) => Some(frame),
                _ => None,
            })
            .collect();
        let sending = async {
            for frame in frames {
                app.send(Message::Binary(frame.encode().into()))
                    .await
                    .unwrap();
            }
        };
        let receiving = async {
            loop {
                let frame = next_binary(&mut device).await.expect("the next piece");
                if let Some(whole) = session.open(&frame).unwrap() {
                    return whole;
                }
            }
        };
        let (_, whole) = tokio::join!(sending, receiving);
        assert!(whole == *content);
    }

    let seen = tap.lock().unwrap();
    assert!(seen.len() >= 4, "the tap saw {} messages", seen.len());
    for bytes in seen.iter() {
        assert!(
            !bytes
                .windows(MARKER.len())
                .any(|window| window == MARKER.as_bytes()),
            "plaintext crossed the relay"
        );
    }
}

#[tokio::test]
async fn a_device_without_its_app_is_turned_away() {
    let base = start(None).await;
    let room = encode(&[9u8; 16]);
    let (mut device, _) = connect_async(format!("{base}/device/{room}"))
        .await
        .unwrap();
    let close = tokio::time::timeout(Duration::from_secs(5), device.next())
        .await
        .unwrap();
    match close {
        Some(Ok(Message::Close(Some(frame)))) => assert_eq!(frame.reason.as_str(), "offline"),
        other => panic!("{other:?}"),
    }
    assert!(
        connect_async(format!("{base}/device/not-a-room"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_app_hears_when_a_device_leaves() {
    let base = start(None).await;
    let secret = [3u8; 32];
    let room = encode(&noise::room_of(&secret));
    let mut app = dial_app(&base, &room, &secret).await.unwrap();
    let (mut device, _) = connect_async(format!("{base}/device/{room}"))
        .await
        .unwrap();
    let open = Frame::decode(&next_binary(&mut app).await.unwrap()).unwrap();
    assert_eq!(open.kind, Kind::Open);
    device.close(None).await.unwrap();
    let close = Frame::decode(&next_binary(&mut app).await.unwrap()).unwrap();
    assert_eq!((close.kind, close.conn), (Kind::Close, open.conn));
}

#[tokio::test]
async fn only_the_key_holder_takes_the_apps_place() {
    let base = start(None).await;
    let secret = [5u8; 32];
    let room = encode(&noise::room_of(&secret));
    let mut app = dial_app(&base, &room, &secret).await.unwrap();
    let refused = |error| matches!(error, Error::Http(answer) if answer.status() == 403);
    let guess = dial_app(&base, &room, &[6u8; 32]).await;
    assert!(refused(*guess.expect_err("a wrong secret")));
    let bare = connect_async(format!("{base}/app/{room}")).await;
    assert!(refused(bare.expect_err("no secret")));

    let (_device, _) = connect_async(format!("{base}/device/{room}"))
        .await
        .unwrap();
    assert!(next_binary(&mut app).await.is_some(), "the app stays");
}

/// The status an app is refused with, or `None` when it got its room.
async fn knock(base: &str, client: &str, number: u8) -> Result<Socket, u16> {
    let secret = [number; 32];
    let room = encode(&noise::room_of(&secret));
    let dialed = dial_app_from(client, base, &room, &secret).await;
    dialed.map_err(|error| match *error {
        Error::Http(answer) => answer.status().as_u16(),
        other => panic!("{other}"),
    })
}

#[tokio::test]
async fn one_network_cannot_take_every_room() {
    let base = start_behind_a_proxy(Options {
        rooms_per_network: 2,
        ..Options::default()
    })
    .await;
    let first = knock(&base, "2001:db8::1", 1).await.unwrap();
    let _second = knock(&base, "2001:db8::2", 2).await.unwrap();

    assert_eq!(knock(&base, "2001:db8::3", 3).await.unwrap_err(), 429);
    let claimed = "198.51.100.7, 2001:db8::3";
    assert_eq!(knock(&base, claimed, 3).await.unwrap_err(), 429);
    knock(&base, "2001:db8:0:1::1", 3)
        .await
        .expect("another network has its own rooms");
    let _again = knock(&base, "2001:db8::9", 2)
        .await
        .expect("an app comes back to the room it holds");

    drop(first);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while let Err(status) = knock(&base, "2001:db8::4", 4).await {
        assert_eq!(status, 429);
        assert!(
            tokio::time::Instant::now() < deadline,
            "a closed room still counts"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn rooms_count_before_their_connection_is_open() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let base = start_behind_a_proxy(Options {
        rooms_per_network: 3,
        ..Options::default()
    })
    .await;
    let host = base.replace("ws://", "");
    let tries = (1..=12u8).map(|number| {
        let host = host.clone();
        async move {
            let secret = [number; 32];
            let room = encode(&noise::room_of(&secret));
            let mut stream = TcpStream::connect(&host).await.unwrap();
            let request = format!(
                "GET /app/{room} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                 X-Forwarded-For: 203.0.113.9\r\nAuthorization: Bearer {}\r\n\r\n",
                encode(&secret)
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut status = [0u8; 12];
            stream.read_exact(&mut status).await.unwrap();
            (stream, status.ends_with(b"101"))
        }
    });
    let answers = futures_util::future::join_all(tries).await;
    assert_eq!(answers.iter().filter(|(_, open)| *open).count(), 3);
}

#[tokio::test]
async fn an_app_that_falls_silent_loses_its_room() {
    let base = start_behind_a_proxy(Options {
        rooms_per_network: 1,
        silence: Duration::from_millis(400),
        ..Options::default()
    })
    .await;
    let _silent = knock(&base, "203.0.113.9", 1).await.unwrap();
    let mut talking = knock(&base, "203.0.113.10", 2).await.unwrap();
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        talking
            .send(Message::Pong(Vec::new().into()))
            .await
            .unwrap();
    }
    knock(&base, "203.0.113.9", 3)
        .await
        .expect("the silent app's room is free");
    assert_eq!(knock(&base, "203.0.113.10", 4).await.unwrap_err(), 429);
}

#[tokio::test]
async fn serves_the_web_client_with_a_strict_policy() {
    let base = start(None).await.replace("ws://", "");
    let mut stream = TcpStream::connect(&base).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream
        .write_all(
            format!("GET / HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let lower = response.to_ascii_lowercase();
    assert!(lower.starts_with("http/1.1 200"));
    assert!(lower.contains("content-security-policy: default-src 'none'"));
    assert!(lower.contains("script-src 'self';"));
    assert!(!lower.contains("script-src 'self' blob:"));
    assert!(lower.contains("frame-src 'self'"));
    assert!(response.contains("draggy-remote"));
}

#[tokio::test]
async fn serves_the_sandboxed_frame_with_unique_nonces() {
    let base = start(None).await.replace("ws://", "");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fetch = || async {
        let mut stream = TcpStream::connect(&base).await.unwrap();
        stream
            .write_all(
                format!("GET /frame HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    };
    let first = fetch().await;
    let second = fetch().await;
    let nonce_of = |response: &str| {
        let marker = "'nonce-";
        let start = response.find(marker).expect("nonce in csp") + marker.len();
        let end = response[start..].find('\'').expect("end of nonce") + start;
        response[start..end].to_string()
    };
    for response in [&first, &second] {
        let lower = response.to_ascii_lowercase();
        assert!(lower.starts_with("http/1.1 200"));
        assert!(lower.contains("sandbox allow-scripts allow-forms"));
        assert!(!lower.contains("allow-same-origin"));
        assert!(lower.contains("connect-src 'none'"));
        assert!(lower.contains("frame-ancestors 'self'"));
        assert!(!response.contains("__NONCE__"));
        let nonce = nonce_of(response);
        assert!(response.contains(&format!("nonce=\"{nonce}\"")));
    }
    assert_ne!(nonce_of(&first), nonce_of(&second));
}
