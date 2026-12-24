//! The device's side, as the web client in `shared/remote-client` runs it. The tests and the relay's checks use this
//! one.

use serde_json::Value;
use snow::{HandshakeState, TransportState};

use crate::decode;
use crate::message::{Content, DeviceMessage, Joiner};
use crate::noise::{self, CONNECT_TAG, Keys, PAIR_TAG};
use crate::pairing::Offer;

pub struct Dialing {
    state: HandshakeState,
}

/// Starts pairing from an offer: the first frame to send, tag included.
pub fn pair(offer: &Offer, private: &[u8; 32], name: &str) -> Result<(Dialing, Vec<u8>), String> {
    let room = decode::<16>(&offer.room).ok_or("bad room")?;
    let app = decode::<32>(&offer.key).ok_or("bad key")?;
    let secret = decode::<32>(&offer.secret).ok_or("bad secret")?;
    let keys = Keys {
        private,
        room: &room,
        secret: Some(&secret),
    };
    let state = noise::initiator(&keys, &app, None).map_err(|error| error.to_string())?;
    start(
        state,
        PAIR_TAG,
        serde_json::json!({ "name": name }).to_string().as_bytes(),
    )
}

/// Starts a session with an app this device paired with.
pub fn connect(
    room: &[u8; 16],
    app: &[u8; 32],
    private: &[u8; 32],
) -> Result<(Dialing, Vec<u8>), String> {
    let keys = Keys {
        private,
        room,
        secret: None,
    };
    let state = noise::initiator(&keys, app, None).map_err(|error| error.to_string())?;
    start(state, CONNECT_TAG, b"{}")
}

fn start(mut state: HandshakeState, tag: u8, hello: &[u8]) -> Result<(Dialing, Vec<u8>), String> {
    let mut message = vec![0u8; hello.len() + 256];
    let size = state
        .write_message(hello, &mut message)
        .map_err(|error| error.to_string())?;
    let mut frame = vec![tag];
    frame.extend_from_slice(&message[..size]);
    Ok((Dialing { state }, frame))
}

impl Dialing {
    /// Reads the app's answer: the session, and the device id the app gave.
    pub fn finish(mut self, answer: &[u8]) -> Result<(Session, String), String> {
        let mut payload = vec![0u8; answer.len()];
        let size = self
            .state
            .read_message(answer, &mut payload)
            .map_err(|error| error.to_string())?;
        let value: Value =
            serde_json::from_slice(&payload[..size]).map_err(|error| error.to_string())?;
        let id = value
            .get("deviceId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let transport = self
            .state
            .into_transport_mode()
            .map_err(|error| error.to_string())?;
        Ok((
            Session {
                transport,
                joiner: Joiner::default(),
            },
            id,
        ))
    }
}

pub struct Session {
    transport: TransportState,
    joiner: Joiner,
}

impl Session {
    /// The frames to send for one message, in order.
    pub fn seal(&mut self, message: &DeviceMessage) -> Result<Vec<Vec<u8>>, String> {
        Content::json(message)
            .pieces()
            .iter()
            .map(|piece| noise::seal(&mut self.transport, piece).map_err(|error| error.to_string()))
            .collect()
    }

    /// Takes one frame and gives the message once every piece of it is here.
    pub fn open(&mut self, frame: &[u8]) -> Result<Option<Content>, String> {
        let piece = noise::open(&mut self.transport, frame).map_err(|error| error.to_string())?;
        self.joiner.push(&piece, usize::MAX)
    }
}
