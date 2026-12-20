//! The relay with a real app host and device on either side, over loopback sockets.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_relay::{Relay, Tap, router};
use draggy_remote::client;
use draggy_remote::host::{Event, Host, Identity};
use draggy_remote::message::{AppMessage, DeviceMessage};
use draggy_remote::wire::{Frame, Kind};
use draggy_remote::{encode, noise};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const MARKER: &str = "plaintext-marker-7f3a";

async fn start(tap: Option<Tap>) -> String {
    start_with_dist(tap, None).await
}

async fn start_with_dist(tap: Option<Tap>, dist: Option<std::path::PathBuf>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = match (tap, dist) {
        (Some(tap), Some(dist)) => Relay::with_tap_and_dist(tap, dist),
        (Some(tap), None) => Relay::tapped(tap),
        (None, Some(dist)) => Relay::with_dist(dist),
        (None, None) => Relay::default(),
    };
    tokio::spawn(async move { axum::serve(listener, router(relay)).await });
    format!("ws://{address}")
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
    let (mut app, _) = connect_async(format!("{base}/app/{room}")).await.unwrap();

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

    let prompt = DeviceMessage::Prompt {
        text: format!("say {MARKER}"),
        code: None,
    };
    device
        .send(Message::Binary(session.seal(&prompt).unwrap().into()))
        .await
        .unwrap();
    let events = pump(&mut app, &mut host).await;
    assert!(
        matches!(&events[..], [Event::Message { device, conn: 1, message }] if *device == id && *message == prompt)
    );

    for event in host.send(
        &id,
        &AppMessage::Reply {
            text: MARKER.into(),
            more: false,
        },
    ) {
        let Event::Send(frame) = event else { continue };
        app.send(Message::Binary(frame.encode().into()))
            .await
            .unwrap();
    }
    let reply = next_binary(&mut device).await.unwrap();
    assert_eq!(
        session.open(&reply).unwrap(),
        AppMessage::Reply {
            text: MARKER.into(),
            more: false
        }
    );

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
    let room = encode(&[3u8; 16]);
    let (mut app, _) = connect_async(format!("{base}/app/{room}")).await.unwrap();
    let (mut device, _) = connect_async(format!("{base}/device/{room}"))
        .await
        .unwrap();
    let open = Frame::decode(&next_binary(&mut app).await.unwrap()).unwrap();
    assert_eq!(open.kind, Kind::Open);
    device.close(None).await.unwrap();
    let close = Frame::decode(&next_binary(&mut app).await.unwrap()).unwrap();
    assert_eq!((close.kind, close.conn), (Kind::Close, open.conn));
}

async fn get_response(base: &str, path: &str) -> String {
    let address = base.strip_prefix("ws://").unwrap();
    let mut stream = TcpStream::connect(address).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test]
async fn serves_the_web_client_with_a_strict_policy() {
    let dist = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/remote");
    let base = start_with_dist(None, Some(dist.clone())).await;
    for (path, expected) in [
        ("/", "Draggy remote"),
        ("/remote.js", "createRoot"),
        ("/assets/remote.css", "--surface-canvas"),
        ("/assets/font.woff2", "font"),
        ("/assets/image.png", "image"),
        ("/assets/sound.wav", "sound"),
        ("/assets/nested/asset.txt", "nested asset"),
    ] {
        let response = get_response(&base, path).await;
        let lower = response.to_ascii_lowercase();
        assert!(lower.starts_with("http/1.1 200"), "{path}: {lower}");
        assert!(lower.contains("content-security-policy: default-src 'none'"));
        assert!(response.contains(expected), "{path}");
    }
    let refused = get_response(&base, "/assets/..%2fCargo.toml").await;
    assert!(refused.starts_with("HTTP/1.1 404"), "{refused}");
    let outside = dist.join("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    #[cfg(unix)]
    {
        let link = dist.join("assets/escape.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let escaped = get_response(&base, "/assets/escape.txt").await;
        assert!(escaped.starts_with("HTTP/1.1 404"), "{escaped}");
        let _ = std::fs::remove_file(link);
    }
    let _ = std::fs::remove_file(outside);
}
