//! What the device and the app say to each other once the handshake is done. A message is JSON, or bytes for the
//! interface the app sends, and travels in one or more pieces: a flag byte, then the content. The web client in
//! `shared/remote-client` reads and writes the same shapes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::noise::MAX_PAYLOAD;

/// The version of these shapes. The app names it in the handshake, so a newer web client can tell.
pub const PROTOCOL: u32 = 1;
/// The longest message a device may send, in bytes: a few photos in one request.
pub const MAX_FROM_DEVICE: usize = 24 * 1024 * 1024;
/// More pieces of the same message follow.
const MORE: u8 = 1;
/// The content is bytes, not JSON.
const BINARY: u8 = 2;
/// The longest content of one piece.
const PIECE: usize = MAX_PAYLOAD - 1;
const NAME_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeviceMessage {
    /// Asks for the interface, naming the one the device already has.
    Ui {
        #[serde(default)]
        have: String,
    },
    /// Asks the app's window for something. The window knows which names exist.
    Call {
        id: u64,
        name: String,
        #[serde(default)]
        args: Value,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum AppMessage {
    /// The interface's hash and length. Its bytes come next, unless the device has the same one.
    Ui {
        hash: String,
        size: usize,
        same: bool,
    },
    /// The answer to a call: a value, or why it failed.
    Result {
        id: u64,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Something changed in the app.
    Event { name: String, value: Value },
}

impl DeviceMessage {
    /// Reads one message, refusing an unknown kind, an unknown field or a name that cannot be one.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let message: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let name = match &message {
            Self::Ui { have } => have,
            Self::Call { name, .. } if name.is_empty() => {
                return Err("a call without a name".into());
            }
            Self::Call { name, .. } => name,
        };
        if name.len() > NAME_BYTES {
            return Err("the name is too long".into());
        }
        Ok(message)
    }
}

impl AppMessage {
    pub fn failed(id: u64, error: &str) -> Self {
        Self::Result {
            id,
            value: Value::Null,
            error: Some(error.to_string()),
        }
    }
}

/// One whole message, before it is cut into pieces or after they are joined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Json(Vec<u8>),
    Binary(Vec<u8>),
}

impl Content {
    pub fn json(message: &impl Serialize) -> Self {
        Self::Json(serde_json::to_vec(message).unwrap_or_default())
    }

    /// The pieces to seal, in the order they must arrive.
    pub fn pieces(&self) -> Vec<Vec<u8>> {
        let (bytes, kind) = match self {
            Self::Json(bytes) => (bytes, 0),
            Self::Binary(bytes) => (bytes, BINARY),
        };
        let count = bytes.len().div_ceil(PIECE).max(1);
        (0..count)
            .map(|index| {
                let end = bytes.len().min((index + 1) * PIECE);
                let more = if index + 1 < count { MORE } else { 0 };
                let mut piece = vec![kind | more];
                piece.extend_from_slice(&bytes[index * PIECE..end]);
                piece
            })
            .collect()
    }
}

/// Joins the pieces of one direction back into messages.
#[derive(Default)]
pub struct Joiner {
    bytes: Vec<u8>,
}

impl Joiner {
    /// Takes one piece and gives the message once it is whole, or an error past `limit` bytes.
    pub fn push(&mut self, piece: &[u8], limit: usize) -> Result<Option<Content>, String> {
        let Some((&flags, content)) = piece.split_first() else {
            return Err("an empty piece".into());
        };
        if flags & !(MORE | BINARY) != 0 {
            return Err("an unknown piece".into());
        }
        if self.bytes.len() + content.len() > limit {
            return Err("the message is too long".into());
        }
        self.bytes.extend_from_slice(content);
        if flags & MORE != 0 {
            return Ok(None);
        }
        let bytes = std::mem::take(&mut self.bytes);
        Ok(Some(if flags & BINARY != 0 {
            Content::Binary(bytes)
        } else {
            Content::Json(bytes)
        }))
    }
}
