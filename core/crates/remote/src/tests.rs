use crate::client;
use crate::host::{Event, Host, Identity, MAX_DEVICES};
use crate::message::{AppMessage, DeviceMessage, MAX_PROMPT, REPLY_PIECE};
use crate::noise;
use crate::pairing::{LIFETIME, Offer, page_of};
use crate::wire::{Frame, Kind};

const RELAY: &str = "wss://relay.example/";

fn sent(events: &[Event]) -> Vec<&Frame> {
    events
        .iter()
        .filter_map(|event| {
            if let Event::Send(frame) = event {
                Some(frame)
            } else {
                None
            }
        })
        .collect()
}

fn refused(events: &[Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, Event::Refused { .. }))
}

/// Pairs a new device on `conn` and returns its key, id and live session.
fn pair(host: &mut Host, conn: u32, now: u64) -> ([u8; 32], String, client::Session) {
    let offer = host.start_pairing(RELAY, now).unwrap();
    let device = noise::keypair().0;
    let (dialing, first) = client::pair(&offer, &device, "Phone").unwrap();
    let events = host.handle(Frame::data(conn, first), now as f64);
    assert!(
        events.iter().any(|event| matches!(event, Event::Paired(_))),
        "{events:?}"
    );
    let answer = sent(&events)[0].payload.clone();
    let (session, id) = dialing.finish(&answer).unwrap();
    (device, id, session)
}

fn connect(host: &mut Host, conn: u32, device: &[u8; 32]) -> (Vec<Event>, Option<client::Dialing>) {
    let identity = host.identity().clone();
    let (dialing, first) = client::connect(&identity.room, &identity.public(), device).unwrap();
    (host.handle(Frame::data(conn, first), 100.0), Some(dialing))
}

#[test]
fn pairs_then_reconnects_and_exchanges_messages() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (device, id, mut session) = pair(&mut host, 1, 10);
    assert_eq!(host.devices().len(), 1);
    assert_eq!(host.devices()[0].name, "Phone");
    assert!(!host.pairing_open(10), "the secret works once");

    let sealed = session
        .seal(&DeviceMessage::Prompt {
            text: "fix the build".into(),
            code: None,
        })
        .unwrap();
    let events = host.handle(Frame::data(1, sealed), 11.0);
    assert!(
        matches!(&events[..], [Event::Message { device, conn: 1, message: DeviceMessage::Prompt { text, .. } }]
        if *device == id && text == "fix the build")
    );

    let events = host.send(&id, &AppMessage::Status { working: true });
    let reply = session.open(&sent(&events)[0].payload).unwrap();
    assert_eq!(reply, AppMessage::Status { working: true });

    host.handle(Frame::close(1), 12.0);
    let (events, dialing) = connect(&mut host, 2, &device);
    assert!(!refused(&events), "{events:?}");
    let (_, again) = dialing.unwrap().finish(&sent(&events)[0].payload).unwrap();
    assert_eq!(again, id);
    assert_eq!(host.connected(), vec![id]);
}

#[test]
fn refuses_unpaired_and_revoked_devices() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let stranger = noise::keypair().0;
    let (events, _) = connect(&mut host, 1, &stranger);
    assert!(refused(&events));
    assert!(sent(&events).iter().any(|frame| frame.kind == Kind::Close));

    let (device, id, _) = pair(&mut host, 2, 10);
    let events = host.revoke(&id);
    assert!(
        sent(&events)
            .iter()
            .any(|frame| frame.kind == Kind::Close && frame.conn == 2)
    );
    let (events, _) = connect(&mut host, 3, &device);
    assert!(refused(&events), "a revoked device stays out");
}

#[test]
fn revoke_all_rotates_the_identity() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (device, _, _) = pair(&mut host, 1, 10);
    let old = host.identity().clone();
    host.revoke_all(Identity::new());
    assert!(host.devices().is_empty());
    assert_ne!(host.identity().public(), old.public());
    let (events, _) = connect(&mut host, 2, &device);
    assert!(refused(&events));
}

#[test]
fn pairing_needs_the_right_secret_in_time() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let offer = host.start_pairing(RELAY, 0).unwrap();
    let mut wrong = offer.clone();
    wrong.secret = crate::encode(&[7u8; 32]);
    let (_, first) = client::pair(&wrong, &noise::keypair().0, "x").unwrap();
    assert!(refused(&host.handle(Frame::data(1, first), 1.0)));
    assert!(host.devices().is_empty());

    let (_, first) = client::pair(&offer, &noise::keypair().0, "x").unwrap();
    assert!(
        refused(&host.handle(Frame::data(2, first), (LIFETIME + 1) as f64)),
        "an old QR code is dead"
    );

    host.start_pairing(RELAY, 0).unwrap();
    host.cancel_pairing();
    let (_, first) = client::pair(&offer, &noise::keypair().0, "x").unwrap();
    assert!(refused(&host.handle(Frame::data(3, first), 1.0)));
}

#[test]
fn rate_limits_requests() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (_, _, mut session) = pair(&mut host, 1, 0);
    let mut accepted = 0;
    let mut notices = 0;
    for _ in 0..20 {
        let sealed = session
            .seal(&DeviceMessage::Prompt {
                text: "go".into(),
                code: None,
            })
            .unwrap();
        for event in host.handle(Frame::data(1, sealed), 0.0) {
            match event {
                Event::Message { .. } => accepted += 1,
                Event::Send(frame) => {
                    assert!(matches!(
                        session.open(&frame.payload).unwrap(),
                        AppMessage::Notice { .. }
                    ));
                    notices += 1;
                }
                other => panic!("{other:?}"),
            }
        }
    }
    assert_eq!(accepted, 10);
    assert_eq!(notices, 10);
    // Stop and answers are never limited.
    let sealed = session.seal(&DeviceMessage::Stop {}).unwrap();
    assert!(matches!(
        &host.handle(Frame::data(1, sealed), 0.0)[..],
        [Event::Message { .. }]
    ));
}

#[test]
fn a_bad_ciphertext_ends_the_session() {
    let mut host = Host::new(Identity::new(), Vec::new());
    pair(&mut host, 1, 0);
    let events = host.handle(Frame::data(1, vec![1, 2, 3]), 1.0);
    assert!(refused(&events));
    assert!(host.connected().is_empty());
}

#[test]
fn caps_paired_devices() {
    let mut host = Host::new(Identity::new(), Vec::new());
    for conn in 0..MAX_DEVICES as u32 {
        pair(&mut host, conn, 0);
    }
    assert!(host.start_pairing(RELAY, 0).is_err());
}

#[test]
fn messages_parse_strictly() {
    assert!(DeviceMessage::parse(br#"{"t":"prompt","text":"hi"}"#).is_ok());
    assert!(DeviceMessage::parse(br#"{"t":"new"}"#).is_ok());
    assert!(DeviceMessage::parse(br#"{"t":"new","text":""}"#).is_ok());
    assert!(DeviceMessage::parse(br#"{"t":"prompt","text":""}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"new","text":"  "}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"prompt","text":"hi","x":1}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"shell","text":"rm"}"#).is_err());
    assert!(
        DeviceMessage::parse(br#"{"t":"rpc","id":"r1","channel":"fs:read","args":["p","a.txt"]}"#)
            .is_ok()
    );
    assert!(DeviceMessage::parse(br#"{"t":"rpc","id":"","channel":"fs:read","args":[]}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"listen","channel":"shell:data"}"#).is_ok());
    assert!(DeviceMessage::parse(br#"{"t":"unlisten","channel":"shell:data"}"#).is_ok());
    let long = format!(
        r#"{{"t":"prompt","text":"{}"}}"#,
        "a".repeat(MAX_PROMPT + 1)
    );
    assert!(DeviceMessage::parse(long.as_bytes()).is_err());
}

#[test]
fn long_replies_split_on_char_boundaries() {
    let text = "é".repeat(REPLY_PIECE);
    let pieces = AppMessage::reply(&text);
    assert!(pieces.len() > 1);
    let mut joined = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        let AppMessage::Reply { text, more } = piece else {
            panic!()
        };
        assert_eq!(*more, index + 1 < pieces.len());
        assert!(piece.to_bytes().len() <= noise::MAX_PAYLOAD);
        joined.push_str(text);
    }
    assert_eq!(joined, text);
}

#[test]
fn reply_snapshots_keep_reset_on_the_first_piece() {
    let text = "é".repeat(REPLY_PIECE);
    let pieces = AppMessage::reply_snapshot(&text, true);
    assert!(pieces.len() > 1);
    let mut joined = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        let AppMessage::ReplySnapshot { text, reset, more } = piece else {
            panic!("expected a snapshot")
        };
        assert_eq!(*reset, index == 0);
        assert_eq!(*more, index + 1 < pieces.len());
        joined.push_str(text);
    }
    assert_eq!(joined, text);
}

#[test]
fn rpc_results_keep_their_correlation_id_when_chunked() {
    let result = serde_json::json!({"text": "x".repeat(REPLY_PIECE * 2)});
    let pieces = AppMessage::rpc_result("rpc-1", Ok(result.clone()));
    assert!(pieces.len() > 1);
    let mut encoded = String::new();
    let count = pieces.len();
    for (index, piece) in pieces.into_iter().enumerate() {
        let AppMessage::Chunk {
            id,
            channel,
            text,
            more,
        } = piece
        else {
            panic!("expected chunks")
        };
        assert_eq!(id, "rpc-1");
        assert_eq!(channel, "result");
        assert_eq!(more, index + 1 < count);
        encoded.push_str(&text);
    }
    let complete: AppMessage = serde_json::from_str(&encoded).unwrap();
    let AppMessage::RpcResult {
        id,
        result: found,
        error,
    } = complete
    else {
        panic!("expected an RPC result")
    };
    assert_eq!(id, "rpc-1");
    assert_eq!(found, Some(result));
    assert_eq!(error, None);
}

#[test]
fn large_events_have_unique_chunk_ids() {
    let first = AppMessage::event(
        "shell:data",
        serde_json::json!({"data": "x".repeat(REPLY_PIECE * 2)}),
    );
    let second = AppMessage::event(
        "shell:data",
        serde_json::json!({"data": "y".repeat(REPLY_PIECE * 2)}),
    );
    let id = |pieces: &[AppMessage]| match &pieces[0] {
        AppMessage::Chunk { id, .. } => id.clone(),
        other => panic!("{other:?}"),
    };
    assert_ne!(id(&first), id(&second));
}

#[test]
fn frames_round_trip() {
    let frame = Frame::data(0xdead_beef, b"abc".to_vec());
    assert_eq!(Frame::decode(&frame.encode()), Some(frame));
    assert_eq!(Frame::decode(&[0, 0, 0]), None);
    assert_eq!(Frame::decode(&[9, 0, 0, 0, 1]), None);
}

#[test]
fn the_relay_is_dialled_only_for_a_device_or_a_live_code() {
    use crate::pairing::{DEFAULT_RELAY, needs_relay, relay_or_default};

    assert!(!needs_relay(true, 0, None, 100));
    assert!(!needs_relay(true, 0, Some(100), 100));
    assert!(needs_relay(true, 0, Some(101), 100));
    assert!(needs_relay(true, 1, None, 100));
    assert!(!needs_relay(false, 1, Some(101), 100));

    assert_eq!(relay_or_default("  "), DEFAULT_RELAY);
    assert_eq!(
        relay_or_default("wss://relay.example.org/"),
        "wss://relay.example.org"
    );
    assert!(crate::pairing::page_of(DEFAULT_RELAY).is_ok());
}

#[test]
fn offers_round_trip_and_refuse_bad_relays() {
    let offer = Offer::new(RELAY, &[1; 16], &[2; 32], &[3; 32]);
    let url = offer.url().unwrap();
    assert!(url.starts_with("https://relay.example/#"));
    let fragment = url.split_once('#').unwrap().1;
    assert_eq!(Offer::from_fragment(fragment).unwrap(), offer);
    assert!(
        page_of("ws://evil.example").is_err(),
        "plain ws only for this machine"
    );
    assert!(page_of("ws://127.0.0.1:8787").is_ok());
    assert!(page_of("ws://[::1]:8787").is_ok());
    assert!(page_of("https://relay.example").is_err());
    assert!(page_of("wss://user@relay.example").is_err());
}
