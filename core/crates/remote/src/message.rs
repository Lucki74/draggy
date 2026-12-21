//! What the device and the app say to each other once the handshake is done. Each one is a JSON object in one Noise
//! message; the web client in `shared/remote-client` reads and writes the same shapes.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// The longest prompt a device may send, in bytes.
pub const MAX_PROMPT: usize = 16_000;
/// The longest piece of a reply in one message. A longer reply goes in several, all but the last with `more`.
pub const REPLY_PIECE: usize = 32_000;

static NEXT_CHUNK: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeviceMessage {
    /// A request for the device's chat.
    Prompt {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<bool>,
    },
    /// Start a new chat, with a first request when there is one.
    New {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<bool>,
    },
    /// Stop the reply being written.
    Stop {},
    /// The answer to an approval the app asked for.
    Answer { id: String, allow: bool },
    /// One existing Rust command, with a correlation id for its answer.
    Rpc {
        id: String,
        channel: String,
        args: Vec<serde_json::Value>,
    },
    /// Start receiving one kind of app event.
    Listen { channel: String },
    /// Stop receiving one kind of app event.
    Unlisten { channel: String },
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
    /// The complete current reply while a turn is still running.
    ReplySnapshot {
        text: String,
        #[serde(default)]
        reset: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        more: bool,
    },
    /// Whether a reply is being written.
    Status { working: bool },
    /// A call waiting on the device's answer.
    Approval { id: String, text: String },
    /// Something the device should show: the chat is new, a request was refused.
    Notice { text: String },
    /// The answer to one RPC call.
    RpcResult {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A large JSON answer or event split into pieces.
    Chunk {
        id: String,
        channel: String,
        text: String,
        more: bool,
    },
    /// One app event the device asked to receive.
    Event {
        channel: String,
        value: serde_json::Value,
    },
    /// Ask once before a mutating RPC call.
    Confirm { id: String, channel: String },
}

fn is_false(value: &bool) -> bool {
    !value
}

impl DeviceMessage {
    /// Reads one message, refusing an unknown kind, an unknown field or a prompt over the limit.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let message: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        match &message {
            Self::Prompt { text, .. } | Self::New { text, .. } if text.len() > MAX_PROMPT => {
                Err("The request is too long.".into())
            }
            Self::Prompt { text, .. } if text.trim().is_empty() => {
                Err("The request is empty.".into())
            }
            Self::New { text, .. } if !text.is_empty() && text.trim().is_empty() => {
                Err("The request is empty.".into())
            }
            Self::Answer { id, .. } if id.is_empty() || id.len() > 200 => {
                Err("The answer names no approval.".into())
            }
            Self::Rpc { id, channel, .. }
                if id.is_empty() || id.len() > 200 || channel.is_empty() || channel.len() > 128 =>
            {
                Err("The request names no command.".into())
            }
            Self::Rpc { args, .. } if args.len() > 32 => Err("Too many arguments.".into()),
            Self::Listen { channel } | Self::Unlisten { channel }
                if channel.is_empty() || channel.len() > 128 =>
            {
                Err("The event name is invalid.".into())
            }
            _ => Ok(message),
        }
    }

    /// Whether it counts against the device's rate limit: requests do, stops and answers never wait.
    pub fn is_request(&self) -> bool {
        matches!(
            self,
            Self::Prompt { .. } | Self::New { .. } | Self::Rpc { .. } | Self::Listen { .. }
        )
    }
}

impl AppMessage {
    /// A complete reply snapshot, split into pieces when it is too large for one message.
    pub fn reply_snapshot(text: &str, reset: bool) -> Vec<Self> {
        let mut pieces = Self::reply_snapshot_pieces(text);
        if let Some(Self::ReplySnapshot {
            reset: first_reset, ..
        }) = pieces.first_mut()
        {
            *first_reset = reset;
        }
        pieces
    }

    fn reply_snapshot_pieces(text: &str) -> Vec<Self> {
        Self::reply(text)
            .into_iter()
            .map(|piece| match piece {
                Self::Reply { text, more } => Self::ReplySnapshot {
                    text,
                    reset: false,
                    more,
                },
                other => other,
            })
            .collect()
    }

    /// Snapshots are complete values, not append-only reply chunks.
    pub fn snapshot(text: &str, reset: bool) -> Self {
        Self::ReplySnapshot {
            text: text.to_owned(),
            reset,
            more: false,
        }
    }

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

    /// A JSON answer split without losing characters at piece boundaries.
    pub fn rpc_result(id: &str, result: Result<serde_json::Value, String>) -> Vec<Self> {
        let encoded = serde_json::to_vec(&Self::RpcResult {
            id: id.to_owned(),
            result: result.as_ref().ok().cloned(),
            error: result.err(),
        })
        .expect("a message serialises");
        if encoded.len() <= REPLY_PIECE {
            return vec![serde_json::from_slice(&encoded).expect("a message serialises")];
        }
        chunks(
            id,
            "result",
            &String::from_utf8(encoded).expect("JSON is UTF-8"),
        )
    }

    /// An event too large for one Noise message.
    pub fn event(channel: &str, value: serde_json::Value) -> Vec<Self> {
        let encoded = serde_json::to_vec(&Self::Event {
            channel: channel.to_owned(),
            value,
        })
        .expect("a message serialises");
        if encoded.len() <= REPLY_PIECE {
            return vec![serde_json::from_slice(&encoded).expect("a message serialises")];
        }
        chunks(
            channel,
            channel,
            &String::from_utf8(encoded).expect("JSON is UTF-8"),
        )
    }
}

fn chunks(id: &str, channel: &str, text: &str) -> Vec<AppMessage> {
    let id = if channel == "result" {
        id.to_owned()
    } else {
        format!("{id}:{}", NEXT_CHUNK.fetch_add(1, Ordering::Relaxed))
    };
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut cut = REPLY_PIECE.min(rest.len());
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        pieces.push(AppMessage::Chunk {
            id: id.clone(),
            channel: channel.to_owned(),
            text: rest[..cut].to_owned(),
            more: cut < rest.len(),
        });
        rest = &rest[cut..];
    }
    pieces
}
