//! The app's side: every device connection the relay forwards, from the handshake to the messages. It does no I/O:
//! the app feeds it the relay's frames and sends on whatever it returns, which keeps it testable without a network.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use snow::TransportState;

use crate::limit::Bucket;
use crate::message::{AppMessage, DeviceMessage};
use crate::noise::{self, CONNECT_TAG, Keys, MAX_PAYLOAD, PAIR_TAG};
use crate::pairing::{LIFETIME, Offer};
use crate::wire::{Frame, Kind};
use crate::{encode, random};

/// The most devices one app pairs.
pub const MAX_DEVICES: usize = 16;
const NAME_CHARS: usize = 64;

/// The app's key and room. A new one after "Revoke all devices" makes every old QR code and key useless.
#[derive(Clone)]
pub struct Identity {
    pub private: [u8; 32],
    pub room: [u8; 16],
}

impl Identity {
    pub fn new() -> Self {
        Self {
            private: noise::keypair().0,
            room: random(),
        }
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
        conn: u32,
        at: u64,
    },
    Disconnected {
        device: String,
        conn: u32,
    },
    Message {
        device: String,
        conn: u32,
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
    bucket: Bucket,
}

pub struct Host {
    identity: Identity,
    devices: Vec<Device>,
    pending: Option<Pending>,
    sessions: HashMap<u32, Session>,
    newest: HashMap<String, u32>,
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
            newest: HashMap::new(),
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
            Kind::Close => {
                let Some(session) = self.sessions.remove(&frame.conn) else {
                    return Vec::new();
                };
                if self.newest.get(&session.device) == Some(&frame.conn) {
                    self.newest.remove(&session.device);
                }
                vec![Event::Disconnected {
                    device: session.device,
                    conn: frame.conn,
                }]
            }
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
        let answer = serde_json::json!({ "deviceId": device }).to_string();
        let mut reply = vec![0u8; answer.len() + 128];
        let Ok(size) = state.write_message(answer.as_bytes(), &mut reply) else {
            return Self::refuse(conn, "the handshake failed");
        };
        reply.truncate(size);
        let Ok(transport) = state.into_transport_mode() else {
            return Self::refuse(conn, "the handshake failed");
        };
        if let Some(entry) = self.devices.iter_mut().find(|entry| entry.id == device) {
            entry.last_seen = Some(seconds);
        }
        events.push(Event::Send(Frame::data(conn, reply)));
        events.push(Event::Connected {
            device: device.clone(),
            conn,
            at: seconds,
        });
        let previous: Vec<u32> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.device == device)
            .map(|(connection, _)| *connection)
            .collect();
        for old in previous {
            self.sessions.remove(&old);
            events.push(Event::Send(Frame::close(old)));
            events.push(Event::Disconnected {
                device: device.clone(),
                conn: old,
            });
        }
        self.newest.insert(device.clone(), conn);
        self.sessions.insert(
            conn,
            Session {
                device,
                transport,
                bucket: Bucket::new(now),
            },
        );
        events
    }

    fn message(&mut self, conn: u32, payload: &[u8], now: f64) -> Vec<Event> {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return Vec::new();
        };
        if self.newest.get(&session.device) != Some(&conn) {
            return Vec::new();
        }
        let Ok(plain) = noise::open(&mut session.transport, payload) else {
            let device = session.device.clone();
            self.sessions.remove(&conn);
            let mut events = Self::refuse(conn, "a message did not decrypt");
            if self.newest.get(&device) == Some(&conn) {
                self.newest.remove(&device);
            }
            events.push(Event::Disconnected {
                device,
                conn,
            });
            return events;
        };
        let message = match DeviceMessage::parse(&plain) {
            Ok(message) => message,
            Err(error) => return self.notice(conn, &error),
        };
        if message.is_request() && !session.bucket.take(now) {
            return self.notice(conn, "Too many requests. Wait a minute and try again.");
        }
        vec![Event::Message {
            device: session.device.clone(),
            conn,
            message,
        }]
    }

    fn notice(&mut self, conn: u32, text: &str) -> Vec<Event> {
        self.send_conn(
            conn,
            &AppMessage::Notice {
                text: text.to_string(),
            },
        )
    }

    pub fn is_newest(&self, device: &str, conn: u32) -> bool {
        self.newest.get(device) == Some(&conn) && self.sessions.contains_key(&conn)
    }

    /// Sends only to the named socket, and only while it is that device's current connection.
    pub fn send_to(&mut self, device: &str, conn: u32, message: &AppMessage) -> Vec<Event> {
        if !self.is_newest(device, conn) {
            return Vec::new();
        }
        self.send_conn(conn, message)
    }

    fn send_conn(&mut self, conn: u32, message: &AppMessage) -> Vec<Event> {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return Vec::new();
        };
        let bytes = message.to_bytes();
        if bytes.len() > MAX_PAYLOAD {
            return Vec::new();
        }
        match noise::seal(&mut session.transport, &bytes) {
            Ok(sealed) => vec![Event::Send(Frame::data(conn, sealed))],
            Err(_) => Vec::new(),
        }
    }

    /// A message only to the device's newest live session.
    pub fn send(&mut self, device: &str, message: &AppMessage) -> Vec<Event> {
        let Some(conn) = self.newest.get(device).copied() else {
            return Vec::new();
        };
        self.send_to(device, conn, message)
    }

    /// Forgets one device and drops its sessions.
    pub fn revoke(&mut self, device: &str) -> Vec<Event> {
        self.devices.retain(|entry| entry.id != device);
        self.drop_sessions(|session| session.device == device)
    }

    /// Forgets every device, drops every session and starts again with a new key and room.
    pub fn revoke_all(&mut self, identity: Identity) -> Vec<Event> {
        self.devices.clear();
        self.pending = None;
        self.identity = identity;
        self.drop_sessions(|_| true)
    }

    fn drop_sessions(&mut self, which: impl Fn(&Session) -> bool) -> Vec<Event> {
        let mut conns: Vec<u32> = self
            .sessions
            .iter()
            .filter(|(_, session)| which(session))
            .map(|(conn, _)| *conn)
            .collect();
        conns.sort_unstable();
        let mut events = Vec::new();
        for conn in conns {
            if let Some(session) = self.sessions.remove(&conn) {
                if self.newest.get(&session.device) == Some(&conn) {
                    self.newest.remove(&session.device);
                }
                events.push(Event::Send(Frame::close(conn)));
                events.push(Event::Disconnected {
                    device: session.device,
                    conn,
                });
            }
        }
        events
    }

    /// The relay connection dropped: every session with it.
    pub fn relay_lost(&mut self) -> Vec<Event> {
        self.newest.clear();
        self.sessions
            .drain()
            .map(|(conn, session)| Event::Disconnected {
                device: session.device,
                conn,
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
