//! The app's side: every device connection the relay forwards, from the handshake to the messages. It does no I/O:
//! the app feeds it the relay's frames and sends on whatever it returns, which keeps it testable without a network.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use snow::TransportState;

use crate::limit::Bucket;
use crate::message::{AppMessage, Content, DeviceMessage, Joiner, MAX_FROM_DEVICE, PROTOCOL};
use crate::noise::{self, CONNECT_TAG, Keys, PAIR_TAG};
use crate::pairing::{LIFETIME, Offer};
use crate::wire::{Frame, Kind};
use crate::{encode, random};

/// The most devices one app pairs.
pub const MAX_DEVICES: usize = 16;
const NAME_CHARS: usize = 64;

/// The app's key and the room that follows from it. A new one after "Revoke all devices" makes every old QR code and key useless.
#[derive(Clone)]
pub struct Identity {
    pub private: [u8; 32],
    pub room: [u8; 16],
}

impl Identity {
    pub fn new() -> Self {
        Self::from_private(noise::keypair().0)
    }

    pub fn from_private(private: [u8; 32]) -> Self {
        let room = noise::room_of(&noise::room_secret(&private));
        Self { private, room }
    }

    /// What the relay asks for before it hands this app its room.
    pub fn room_secret(&self) -> [u8; 32] {
        noise::room_secret(&self.private)
    }

    pub fn public(&self) -> [u8; 32] {
        noise::public_of(&self.private)
    }
}

impl Default for Identity {
    fn default() -> Self {
        Self::new()
    }
}

/// A paired device, as the app keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Its public key.
    pub key: String,
    pub paired_at: u64,
    #[serde(default)]
    pub last_seen: Option<u64>,
}

#[derive(Debug)]
pub enum Event {
    /// A frame for the relay.
    Send(Frame),
    Paired(Device),
    Connected {
        device: String,
        at: u64,
    },
    Disconnected {
        device: String,
    },
    Message {
        device: String,
        message: DeviceMessage,
    },
    /// A connection the app turned away, and why, for the log.
    Refused {
        conn: u32,
        reason: String,
    },
}

struct Pending {
    secret: [u8; 32],
    expires: u64,
}

struct Session {
    device: String,
    transport: TransportState,
    joiner: Joiner,
    bucket: Bucket,
    /// The device has shown it holds the keys. Until then this could be an old first message sent again.
    live: bool,
}

pub struct Host {
    identity: Identity,
    devices: Vec<Device>,
    pending: Option<Pending>,
    sessions: HashMap<u32, Session>,
}

#[derive(Deserialize)]
struct Hello {
    #[serde(default)]
    name: String,
}

impl Host {
    pub fn new(identity: Identity, devices: Vec<Device>) -> Self {
        Self {
            identity,
            devices,
            pending: None,
            sessions: HashMap::new(),
        }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// The devices with a live session.
    pub fn connected(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .sessions
            .values()
            .filter(|session| session.live)
            .map(|session| session.device.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// A new one-time offer for the QR code. Any earlier one stops working.
    pub fn start_pairing(&mut self, relay: &str, now: u64) -> Result<Offer, String> {
        if self.devices.len() >= MAX_DEVICES {
            return Err(format!(
                "Draggy pairs at most {MAX_DEVICES} devices. Revoke one first."
            ));
        }
        let secret = random::<32>();
        let offer = Offer::new(relay, &self.identity.room, &self.identity.public(), &secret);
        offer.url()?;
        self.pending = Some(Pending {
            secret,
            expires: now + LIFETIME,
        });
        Ok(offer)
    }

    pub fn cancel_pairing(&mut self) {
        self.pending = None;
    }

    pub fn pairing_open(&self, now: u64) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| now < pending.expires)
    }

    /// One frame from the relay. `now` is in seconds.
    pub fn handle(&mut self, frame: Frame, now: f64) -> Vec<Event> {
        match frame.kind {
            Kind::Open => Vec::new(),
            Kind::Close => match self.sessions.remove(&frame.conn) {
                Some(session) if session.live => vec![Event::Disconnected {
                    device: session.device,
                }],
                _ => Vec::new(),
            },
            Kind::Data if self.sessions.contains_key(&frame.conn) => {
                self.message(frame.conn, &frame.payload, now)
            }
            Kind::Data => self.handshake(frame.conn, &frame.payload, now),
        }
    }

    fn refuse(conn: u32, reason: &str) -> Vec<Event> {
        vec![
            Event::Send(Frame::close(conn)),
            Event::Refused {
                conn,
                reason: reason.to_string(),
            },
        ]
    }

    fn handshake(&mut self, conn: u32, payload: &[u8], now: f64) -> Vec<Event> {
        let Some((&tag, message)) = payload.split_first() else {
            return Self::refuse(conn, "empty first message");
        };
        let seconds = now as u64;
        let pairing = match tag {
            PAIR_TAG => match &self.pending {
                Some(pending) if seconds < pending.expires => Some(pending.secret),
                _ => return Self::refuse(conn, "no pairing is open"),
            },
            CONNECT_TAG => None,
            _ => return Self::refuse(conn, "unknown handshake"),
        };
        let keys = Keys {
            private: &self.identity.private,
            room: &self.identity.room,
            secret: pairing.as_ref(),
        };
        let Ok(mut state) = noise::responder(&keys, None) else {
            return Self::refuse(conn, "the handshake could not start");
        };
        let mut hello = vec![0u8; message.len()];
        let Ok(size) = state.read_message(message, &mut hello) else {
            return Self::refuse(
                conn,
                if pairing.is_some() {
                    "wrong pairing secret"
                } else {
                    "the handshake failed"
                },
            );
        };
        let Some(key) = state.get_remote_static().map(encode) else {
            return Self::refuse(conn, "no device key");
        };
        let mut events = Vec::new();
        let device = if pairing.is_some() {
            let name = serde_json::from_slice::<Hello>(&hello[..size])
                .map(|hello| hello.name)
                .unwrap_or_default();
            let name = clean_name(&name);
            self.pending = None;
            let known = self.devices.iter().position(|device| device.key == key);
            match known {
                Some(index) => {
                    let device = &mut self.devices[index];
                    device.name = name;
                    events.push(Event::Paired(device.clone()));
                    device.id.clone()
                }
                None if self.devices.len() >= MAX_DEVICES => {
                    return Self::refuse(conn, "too many devices");
                }
                None => {
                    let device = Device {
                        id: encode(&random::<9>()),
                        name,
                        key,
                        paired_at: seconds,
                        last_seen: Some(seconds),
                    };
                    events.push(Event::Paired(device.clone()));
                    self.devices.push(device.clone());
                    device.id
                }
            }
        } else {
            match self.devices.iter().find(|device| device.key == key) {
                Some(device) => device.id.clone(),
                None => return Self::refuse(conn, "the device is not paired"),
            }
        };
        let answer = serde_json::json!({ "deviceId": device, "v": PROTOCOL }).to_string();
        let mut reply = vec![0u8; answer.len() + 128];
        let Ok(size) = state.write_message(answer.as_bytes(), &mut reply) else {
            return Self::refuse(conn, "the handshake failed");
        };
        reply.truncate(size);
        let Ok(transport) = state.into_transport_mode() else {
            return Self::refuse(conn, "the handshake failed");
        };
        // One unproven session per device, so repeats of an old message cannot pile up.
        events.extend(self.drop_sessions(|_, session| session.device == device && !session.live));
        events.push(Event::Send(Frame::data(conn, reply)));
        self.sessions.insert(
            conn,
            Session {
                device,
                transport,
                joiner: Joiner::default(),
                bucket: Bucket::new(now),
                live: false,
            },
        );
        // The pairing secret works once, so this message cannot be an old one.
        if pairing.is_some() {
            events.extend(self.make_live(conn, seconds));
        }
        events
    }

    /// The device answered with its keys, so this session takes over from any other it had.
    fn make_live(&mut self, conn: u32, at: u64) -> Vec<Event> {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return Vec::new();
        };
        session.live = true;
        let device = session.device.clone();
        if let Some(entry) = self.devices.iter_mut().find(|entry| entry.id == device) {
            entry.last_seen = Some(at);
        }
        // A phone that changes network leaves its old connection behind, which would hold a place in the room.
        let mut events =
            self.drop_sessions(|other, session| other != conn && session.device == device);
        events.push(Event::Connected { device, at });
        events
    }

    fn message(&mut self, conn: u32, payload: &[u8], now: f64) -> Vec<Event> {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return Vec::new();
        };
        let read = noise::open(&mut session.transport, payload)
            .map_err(|_| "a message did not decrypt".to_string())
            .and_then(|piece| session.joiner.push(&piece, MAX_FROM_DEVICE))
            .and_then(|content| match content {
                Some(Content::Json(bytes)) => DeviceMessage::parse(&bytes).map(Some),
                Some(Content::Binary(_)) => Err("a device sends no bytes".to_string()),
                None => Ok(None),
            });
        let message = match read {
            Ok(message) => message,
            Err(reason) => {
                let mut events = Self::refuse(conn, &reason);
                if let Some(session) = self.sessions.remove(&conn).filter(|session| session.live) {
                    events.push(Event::Disconnected {
                        device: session.device,
                    });
                }
                return events;
            }
        };
        let device = session.device.clone();
        let allowed = message.is_none() || session.bucket.take(now);
        let mut events = if session.live {
            Vec::new()
        } else {
            self.make_live(conn, now as u64)
        };
        let Some(message) = message else {
            return events;
        };
        if !allowed {
            events.extend(match message {
                DeviceMessage::Call { id, .. } => {
                    let answer =
                        AppMessage::failed(id, "Too many requests. Try again in a moment.");
                    self.send_conn(conn, &Content::json(&answer))
                }
                DeviceMessage::Ui { .. } => Vec::new(),
            });
            return events;
        }
        events.push(Event::Message { device, message });
        events
    }

    fn send_conn(&mut self, conn: u32, content: &Content) -> Vec<Event> {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return Vec::new();
        };
        content
            .pieces()
            .iter()
            .filter_map(|piece| noise::seal(&mut session.transport, piece).ok())
            .map(|sealed| Event::Send(Frame::data(conn, sealed)))
            .collect()
    }

    /// A message for one device, or nothing when it has no live session.
    pub fn send(&mut self, device: &str, content: &Content) -> Vec<Event> {
        let conn = self
            .sessions
            .iter()
            .find(|(_, session)| session.live && session.device == device)
            .map(|(conn, _)| *conn);
        conn.map(|conn| self.send_conn(conn, content))
            .unwrap_or_default()
    }

    /// Forgets one device and drops its sessions.
    pub fn revoke(&mut self, device: &str) -> Vec<Event> {
        self.devices.retain(|entry| entry.id != device);
        self.drop_sessions(|_, session| session.device == device)
    }

    /// Forgets every device, drops every session and starts again with a new key and room.
    pub fn revoke_all(&mut self, identity: Identity) -> Vec<Event> {
        self.devices.clear();
        self.pending = None;
        self.identity = identity;
        self.drop_sessions(|_, _| true)
    }

    fn drop_sessions(&mut self, which: impl Fn(u32, &Session) -> bool) -> Vec<Event> {
        let mut conns: Vec<u32> = self
            .sessions
            .iter()
            .filter(|(conn, session)| which(**conn, session))
            .map(|(conn, _)| *conn)
            .collect();
        conns.sort_unstable();
        let mut events = Vec::new();
        for conn in conns {
            if let Some(session) = self.sessions.remove(&conn) {
                events.push(Event::Send(Frame::close(conn)));
                if session.live {
                    events.push(Event::Disconnected {
                        device: session.device,
                    });
                }
            }
        }
        events
    }

    /// The relay connection dropped: every session with it.
    pub fn relay_lost(&mut self) -> Vec<Event> {
        self.sessions
            .drain()
            .filter(|(_, session)| session.live)
            .map(|(_, session)| Event::Disconnected {
                device: session.device,
            })
            .collect()
    }
}

fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Device".to_string()
    } else {
        name.to_string()
    }
}
