//! The relay with a real app host and device on either side, over loopback sockets.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_relay::{Relay, Tap, router};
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = tap.map(Relay::tapped).unwrap_or_default();
    tokio::spawn(async move { axum::serve(listener, router(relay)).await });
    format!("ws://{address}")
}

async fn dial_app(base: &str, room: &str, secret: &[u8; 32]) -> Result<Socket, Box<Error>> {
    let mut request = format!("{base}/app/{room}")
        .into_client_request()
        .map_err(Box::new)?;
    let secret = format!("Bearer {}", encode(secret));
    request
        .headers_mut()
        .insert("authorization", secret.parse().unwrap());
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
