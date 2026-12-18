//! The frames between the app and the relay. A device's socket carries bare Noise messages; the app's one socket
//! carries every device's, each tagged with the relay's number for that connection.

/// The largest frame either side sends: one Noise message plus the tag.
pub const MAX_FRAME: usize = 65_535 + HEADER;
/// Kind and connection number.
pub const HEADER: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Bytes from or for a device.
    Data = 0,
    /// A device connected.
    Open = 1,
    /// A device went away, or the app tells the relay to drop it.
    Close = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub conn: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn data(conn: u32, payload: Vec<u8>) -> Self {
        Self {
            kind: Kind::Data,
            conn,
            payload,
        }
    }

    pub fn close(conn: u32) -> Self {
        Self {
            kind: Kind::Close,
            conn,
            payload: Vec::new(),
        }
    }

    pub fn open(conn: u32) -> Self {
        Self {
            kind: Kind::Open,
            conn,
            payload: Vec::new(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + self.payload.len());
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(&self.conn.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < HEADER || bytes.len() > MAX_FRAME {
            return None;
        }
        let kind = match bytes[0] {
            0 => Kind::Data,
            1 => Kind::Open,
            2 => Kind::Close,
            _ => return None,
        };
        let conn = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        Some(Self {
            kind,
            conn,
            payload: bytes[HEADER..].to_vec(),
        })
    }
}
