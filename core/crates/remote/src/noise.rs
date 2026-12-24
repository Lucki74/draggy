//! The two Noise handshakes. Both use X25519, AES-GCM and SHA-256, which a browser's WebCrypto has, so the web client
//! needs no library of its own.

use snow::{Builder, HandshakeState, TransportState};

/// Pairing: the device knows the app's key and the QR code's secret. The secret goes into the first message, so the app
/// turns a wrong one away before it records anything.
pub const PAIR: &str = "Noise_IKpsk1_25519_AESGCM_SHA256";
/// Every later session: the device knows the app's key, and the app knows the device's from pairing.
pub const CONNECT: &str = "Noise_IK_25519_AESGCM_SHA256";

/// The first byte of a device's first message, outside the encryption: which handshake follows.
pub const PAIR_TAG: u8 = 1;
pub const CONNECT_TAG: u8 = 2;

/// The longest Noise message.
pub const MAX_MESSAGE: usize = 65_535;
/// The longest payload in one transport message.
pub const MAX_PAYLOAD: usize = MAX_MESSAGE - 16;

/// Binds both handshakes to the room, so a message cannot be replayed into another one.
pub fn prologue(room: &[u8]) -> Vec<u8> {
    let mut bytes = b"draggy-remote-1".to_vec();
    bytes.extend_from_slice(room);
    bytes
}

/// A new X25519 key pair: (private, public).
pub fn keypair() -> ([u8; 32], [u8; 32]) {
    let pair = Builder::new(CONNECT.parse().expect("the pattern parses"))
        .generate_keypair()
        .expect("a key pair");
    (
        pair.private.try_into().expect("32 bytes"),
        pair.public.try_into().expect("32 bytes"),
    )
}

/// The public key of an X25519 private key.
pub fn public_of(private: &[u8; 32]) -> [u8; 32] {
    use snow::resolvers::{CryptoResolver, DefaultResolver};
    let mut dh = DefaultResolver
        .resolve_dh(&snow::params::DHChoice::Curve25519)
        .expect("X25519");
    dh.set(private);
    dh.pubkey().try_into().expect("32 bytes")
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    use snow::resolvers::{CryptoResolver, DefaultResolver};
    let mut hash = DefaultResolver
        .resolve_hash(&snow::params::HashChoice::SHA256)
        .expect("SHA-256");
    for part in parts {
        hash.input(part);
    }
    let mut out = [0u8; 32];
    hash.result(&mut out);
    out
}

/// What the app shows the relay to open its room. Only the holder of the app's private key can work it out.
pub fn room_secret(private: &[u8; 32]) -> [u8; 32] {
    sha256(&[b"draggy-remote-room-1", private])
}

/// The room a secret opens. A device knows the room but not the secret, so it cannot take the app's place.
pub fn room_of(secret: &[u8; 32]) -> [u8; 16] {
    let mut room = [0u8; 16];
    room.copy_from_slice(&sha256(&[secret])[..16]);
    room
}

pub struct Keys<'a> {
    pub private: &'a [u8; 32],
    pub room: &'a [u8],
    /// The pairing secret, for the pairing handshake only.
    pub secret: Option<&'a [u8; 32]>,
}

fn builder<'a>(keys: &'a Keys<'a>, prologue: &'a [u8]) -> Result<Builder<'a>, snow::Error> {
    let pattern = if keys.secret.is_some() { PAIR } else { CONNECT };
    let mut builder = Builder::new(pattern.parse()?)
        .local_private_key(keys.private)?
        .prologue(prologue)?;
    if let Some(secret) = keys.secret {
        builder = builder.psk(1, secret)?;
    }
    Ok(builder)
}

/// The device's side: it starts, knowing the app's key.
pub fn initiator(
    keys: &Keys,
    app: &[u8; 32],
    ephemeral: Option<&[u8; 32]>,
) -> Result<HandshakeState, snow::Error> {
    let prologue = prologue(keys.room);
    let mut builder = builder(keys, &prologue)?.remote_public_key(app)?;
    if let Some(ephemeral) = ephemeral {
        builder = builder.fixed_ephemeral_key_for_testing_only(ephemeral);
    }
    builder.build_initiator()
}

/// The app's side.
pub fn responder(keys: &Keys, ephemeral: Option<&[u8; 32]>) -> Result<HandshakeState, snow::Error> {
    let prologue = prologue(keys.room);
    let mut builder = builder(keys, &prologue)?;
    if let Some(ephemeral) = ephemeral {
        builder = builder.fixed_ephemeral_key_for_testing_only(ephemeral);
    }
    builder.build_responder()
}

/// Encrypts one payload.
pub fn seal(transport: &mut TransportState, payload: &[u8]) -> Result<Vec<u8>, snow::Error> {
    let mut buffer = vec![0u8; payload.len() + 16];
    let size = transport.write_message(payload, &mut buffer)?;
    buffer.truncate(size);
    Ok(buffer)
}

/// Decrypts one message.
pub fn open(transport: &mut TransportState, message: &[u8]) -> Result<Vec<u8>, snow::Error> {
    let mut buffer = vec![0u8; message.len()];
    let size = transport.read_message(message, &mut buffer)?;
    buffer.truncate(size);
    Ok(buffer)
}
