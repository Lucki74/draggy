use crate::client;
use crate::host::{Event, Host, Identity, MAX_DEVICES};
use crate::message::{AppMessage, Content, DeviceMessage, Joiner, MAX_FROM_DEVICE};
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

fn call(name: &str, args: serde_json::Value) -> DeviceMessage {
    DeviceMessage::Call {
        id: 7,
        name: name.into(),
        args,
    }
}

/// Feeds one message from the device to the host.
fn deliver(
    host: &mut Host,
    conn: u32,
    session: &mut client::Session,
    message: &DeviceMessage,
) -> Vec<Event> {
    session
        .seal(message)
        .unwrap()
        .into_iter()
        .flat_map(|frame| host.handle(Frame::data(conn, frame), 0.0))
        .collect()
}

/// The one message the device reads from what the host sent.
fn read(session: &mut client::Session, events: &[Event]) -> Content {
    let mut whole: Vec<Content> = sent(events)
        .into_iter()
        .filter_map(|frame| session.open(&frame.payload).unwrap())
        .collect();
    assert_eq!(whole.len(), 1);
    whole.remove(0)
}

/// The first thing a device sends once connected, which proves it holds the keys.
fn greet(host: &mut Host, conn: u32, session: &mut client::Session) -> Vec<Event> {
    let hello = DeviceMessage::Ui {
        have: String::new(),
    };
    deliver(host, conn, session, &hello)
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

    let ask = call("chats.send", serde_json::json!({ "text": "fix the build" }));
    let events = deliver(&mut host, 1, &mut session, &ask);
    assert!(
        matches!(&events[..], [Event::Message { device, message }] if *device == id && *message == ask)
    );

    let answer = Content::json(&AppMessage::failed(7, "no such chat"));
    let events = host.send(&id, &answer);
    assert_eq!(read(&mut session, &events), answer);
    assert!(host.send("someone else", &answer).is_empty());

    host.handle(Frame::close(1), 12.0);
    let (events, dialing) = connect(&mut host, 2, &device);
    assert!(!refused(&events), "{events:?}");
    let (mut session, again) = dialing.unwrap().finish(&sent(&events)[0].payload).unwrap();
    assert_eq!(again, id);
    assert!(host.connected().is_empty(), "nothing proves the keys yet");
    greet(&mut host, 2, &mut session);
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
fn rate_limits_calls() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (_, _, mut session) = pair(&mut host, 1, 0);
    let ask = call("chats.list", serde_json::Value::Null);
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..crate::limit::BURST as usize + 5 {
        let events = deliver(&mut host, 1, &mut session, &ask);
        if matches!(&events[..], [Event::Message { .. }]) {
            accepted += 1;
        } else {
            let Content::Json(answer) = read(&mut session, &events) else {
                panic!("{events:?}")
            };
            let answer: AppMessage = serde_json::from_slice(&answer).unwrap();
            assert!(matches!(
                answer,
                AppMessage::Result {
                    id: 7,
                    error: Some(_),
                    ..
                }
            ));
            refused += 1;
        }
    }
    assert_eq!((accepted, refused), (crate::limit::BURST as usize, 5));
}

#[test]
fn a_new_connection_replaces_the_devices_old_one() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (device, id, _) = pair(&mut host, 1, 10);
    let (events, dialing) = connect(&mut host, 2, &device);
    let (mut session, _) = dialing.unwrap().finish(&sent(&events)[0].payload).unwrap();
    let events = greet(&mut host, 2, &mut session);
    assert!(
        sent(&events)
            .iter()
            .any(|frame| frame.kind == Kind::Close && frame.conn == 1)
    );
    let order: Vec<bool> = events
        .iter()
        .filter_map(|event| match event {
            Event::Disconnected { .. } => Some(false),
            Event::Connected { .. } => Some(true),
            _ => None,
        })
        .collect();
    assert_eq!(order, [false, true], "it ends up connected");
    let sent_to = host.send(&id, &Content::Binary(vec![1]));
    assert!(sent(&sent_to).iter().all(|frame| frame.conn == 2));
}

#[test]
fn a_replayed_first_message_disturbs_nothing() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (device, id, _) = pair(&mut host, 1, 10);
    let identity = host.identity().clone();
    let (dialing, first) = client::connect(&identity.room, &identity.public(), &device).unwrap();
    let events = host.handle(Frame::data(2, first.clone()), 20.0);
    let (mut session, _) = dialing.finish(&sent(&events)[0].payload).unwrap();
    greet(&mut host, 2, &mut session);

    for conn in 3..6 {
        let events = host.handle(Frame::data(conn, first.clone()), 900.0);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Connected { .. } | Event::Disconnected { .. })),
            "{events:?}"
        );
    }
    assert_eq!(host.connected(), vec![id.clone()]);
    assert!(host.devices()[0].last_seen < Some(900));
    let told = host.send(&id, &Content::Binary(vec![1]));
    assert!(!told.is_empty() && sent(&told).iter().all(|frame| frame.conn == 2));
}

#[test]
fn the_room_follows_from_the_key() {
    let identity = Identity::new();
    assert_eq!(Identity::from_private(identity.private).room, identity.room);
    assert_eq!(noise::room_of(&identity.room_secret()), identity.room);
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
    assert!(DeviceMessage::parse(br#"{"t":"call","id":1,"name":"chats.list"}"#).is_ok());
    assert!(DeviceMessage::parse(br#"{"t":"call","id":1,"name":""}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"call","id":1,"name":"a","x":1}"#).is_err());
    assert!(DeviceMessage::parse(br#"{"t":"shell","text":"rm"}"#).is_err());
    let long = format!(r#"{{"t":"ui","have":"{}"}}"#, "a".repeat(65));
    assert!(DeviceMessage::parse(long.as_bytes()).is_err());
}

#[test]
fn a_malformed_message_ends_the_session() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (_, _, mut session) = pair(&mut host, 1, 0);
    let events = deliver(
        &mut host,
        1,
        &mut session,
        &call("", serde_json::Value::Null),
    );
    assert!(refused(&events));
    assert!(host.connected().is_empty());
}

#[test]
fn long_messages_travel_in_pieces() {
    let mut host = Host::new(Identity::new(), Vec::new());
    let (_, id, mut session) = pair(&mut host, 1, 0);
    let photo = call("chats.send", serde_json::json!("é".repeat(200_000)));
    let events = deliver(&mut host, 1, &mut session, &photo);
    assert!(matches!(&events[..], [Event::Message { message, .. }] if *message == photo));

    for content in [
        Content::Binary(vec![9; 300_000]),
        Content::Binary(Vec::new()),
        Content::Json(vec![b'1'; 300_000]),
    ] {
        let events = host.send(&id, &content);
        assert!(
            sent(&events)
                .iter()
                .all(|frame| frame.payload.len() <= noise::MAX_MESSAGE)
        );
        assert_eq!(read(&mut session, &events), content);
    }
}

#[test]
fn pieces_stop_at_the_limit() {
    let mut joiner = Joiner::default();
    assert_eq!(joiner.push(&[1, 1, 2], 4), Ok(None));
    assert!(joiner.push(&[0, 3, 4, 5], 4).is_err());
    assert!(joiner.push(&[8, 1], 4).is_err(), "an unknown flag");
    assert!(joiner.push(&[], 4).is_err());
    const { assert!(MAX_FROM_DEVICE > 20_000_000) };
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
