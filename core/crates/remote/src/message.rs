//! What the device and the app say to each other once the handshake is done. Each one is a JSON object in one Noise
//! message; the web client in `shared/remote-client` reads and writes the same shapes.

use serde::{Deserialize, Serialize};

/// The longest prompt a device may send, in bytes.
pub const MAX_PROMPT: usize = 16_000;
/// The longest piece of a reply in one message. A longer reply goes in several, all but the last with `more`.
pub const REPLY_PIECE: usize = 32_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeviceMessage {
    /// A request for the device's chat.
    Prompt { text: String },
    /// Start a new chat, with a first request when there is one.
    New {
        #[serde(default)]
        text: String,
    },
    /// Stop the reply being written.
    Stop {},
    /// The answer to an approval the app asked for.
    Answer { id: String, allow: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum AppMessage {
    /// A reply, or a piece of one.
    Reply {
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        more: bool,
    },
    /// Whether a reply is being written.
    Status { working: bool },
    /// A call waiting on the device's answer.
    Approval { id: String, text: String },
    /// Something the device should show: the chat is new, a request was refused.
    Notice { text: String },
}

fn is_false(value: &bool) -> bool {
    !value
}

impl DeviceMessage {
    /// Reads one message, refusing an unknown kind, an unknown field or a prompt over the limit.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let message: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        match &message {
            Self::Prompt { text } | Self::New { text } if text.len() > MAX_PROMPT => {
                Err("The request is too long.".into())
            }
            Self::Prompt { text } if text.trim().is_empty() => Err("The request is empty.".into()),
            Self::Answer { id, .. } if id.is_empty() || id.len() > 200 => {
                Err("The answer names no approval.".into())
            }
            _ => Ok(message),
        }
    }

    /// Whether it counts against the device's rate limit: requests do, stops and answers never wait.
    pub fn is_request(&self) -> bool {
        matches!(self, Self::Prompt { .. } | Self::New { .. })
    }
}

impl AppMessage {
    /// A reply split into pieces that each fit one message, on character boundaries.
    pub fn reply(text: &str) -> Vec<Self> {
        let mut pieces = Vec::new();
        let mut rest = text;
        while rest.len() > REPLY_PIECE {
            let mut cut = REPLY_PIECE;
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            pieces.push(Self::Reply {
                text: rest[..cut].to_string(),
                more: true,
            });
            rest = &rest[cut..];
        }
        pieces.push(Self::Reply {
            text: rest.to_string(),
            more: false,
        });
        pieces
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a message serialises")
    }
}
