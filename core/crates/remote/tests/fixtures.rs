//! The handshake bytes the web client (`shared/remote-client/noise.js`) must reproduce, and the device messages it
//! sends. Set `DRAGGY_WRITE_FIXTURES=1` to rewrite the expected bytes after a deliberate change.

use draggy_remote::message::{Content, DeviceMessage, Joiner};
use draggy_remote::noise::{self, CONNECT_TAG, Keys, PAIR_TAG};
use draggy_remote::{decode, encode};
use serde_json::{Value, json};

fn key<const N: usize>(input: &Value, name: &str) -> [u8; N] {
    decode::<N>(input[name].as_str().unwrap_or_else(|| panic!("{name}")))
        .unwrap_or_else(|| panic!("{name}"))
}

fn run(input: &Value) -> Value {
    let app_static = key::<32>(input, "appStatic");
    let app_ephemeral = key::<32>(input, "appEphemeral");
    let device_static = key::<32>(input, "deviceStatic");
    let device_ephemeral = key::<32>(input, "deviceEphemeral");
    let room = key::<16>(input, "room");
    let secret = input["secret"].as_str().map(|_| key::<32>(input, "secret"));
    let text = |name: &str| input[name].as_str().unwrap().as_bytes().to_vec();

    let device_keys = Keys {
        private: &device_static,
        room: &room,
        secret: secret.as_ref(),
    };
    let app_keys = Keys {
        private: &app_static,
        room: &room,
        secret: secret.as_ref(),
    };
    let mut device = noise::initiator(
        &device_keys,
        &noise::public_of(&app_static),
        Some(&device_ephemeral),
    )
    .unwrap();
    let mut app = noise::responder(&app_keys, Some(&app_ephemeral)).unwrap();

    let mut buffer = vec![0u8; 1024];
    let size = device.write_message(&text("hello"), &mut buffer).unwrap();
    let mut first = vec![if secret.is_some() {
        PAIR_TAG
    } else {
        CONNECT_TAG
    }];
    first.extend_from_slice(&buffer[..size]);
    let mut read = vec![0u8; 1024];
    let got = app.read_message(&first[1..], &mut read).unwrap();
    assert_eq!(read[..got], text("hello")[..]);
    assert_eq!(
        app.get_remote_static().unwrap(),
        noise::public_of(&device_static)
    );

    let size = app.write_message(&text("answer"), &mut buffer).unwrap();
    let answer = buffer[..size].to_vec();
    device.read_message(&answer, &mut read).unwrap();

    let mut device = device.into_transport_mode().unwrap();
    let mut app = app.into_transport_mode().unwrap();
    let sealed = noise::seal(&mut device, &text("message")).unwrap();
    assert_eq!(noise::open(&mut app, &sealed).unwrap(), text("message"));
    let reply = noise::seal(&mut app, &text("message")).unwrap();

    json!({
        "devicePublic": encode(&noise::public_of(&device_static)),
        "appPublic": encode(&noise::public_of(&app_static)),
        "first": encode(&first),
        "answer": encode(&answer),
        "sealed": encode(&sealed),
        "reply": encode(&reply),
    })
}

#[test]
fn handshakes_match_the_fixture() {
    let path = draggy_testkit::fixtures_root()
        .join("remote")
        .join("handshake.json");
    let mut file = draggy_testkit::load("remote", "handshake.json");
    let write = std::env::var_os("DRAGGY_WRITE_FIXTURES").is_some();
    for case in file["cases"].as_array_mut().unwrap() {
        let got = run(&case["input"]);
        if write {
            case["expected"] = got;
        } else {
            assert_eq!(got, case["expected"], "{}", case["name"]);
        }
    }
    if write {
        std::fs::write(path, serde_json::to_string_pretty(&file).unwrap() + "\n").unwrap();
    }
}

#[test]
fn device_messages_match_the_fixture() {
    for case in draggy_testkit::cases("remote", "messages.json") {
        let input = case["input"].as_str().unwrap();
        let parsed = DeviceMessage::parse(input.as_bytes());
        assert_eq!(
            parsed.is_ok(),
            case["expected"]["ok"].as_bool().unwrap(),
            "{}: {parsed:?}",
            case["name"]
        );
    }
}

#[test]
fn pieces_match_the_fixture() {
    for case in draggy_testkit::cases("remote", "pieces.json") {
        let bytes = vec![7u8; case["input"]["bytes"].as_u64().unwrap() as usize];
        let content = if case["input"]["binary"].as_bool().unwrap() {
            Content::Binary(bytes)
        } else {
            Content::Json(bytes)
        };
        let pieces = content.pieces();
        let shapes: Vec<Value> = pieces
            .iter()
            .map(|piece| json!({ "flags": piece[0], "bytes": piece.len() - 1 }))
            .collect();
        assert_eq!(json!(shapes), case["expected"], "{}", case["name"]);

        let mut joiner = Joiner::default();
        let joined = pieces
            .iter()
            .filter_map(|piece| joiner.push(piece, usize::MAX).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(joined, [content], "{}", case["name"]);
    }
}
