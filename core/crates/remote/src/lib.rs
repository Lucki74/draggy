//! Remote access from a paired device. The device and the app meet on a relay that only forwards ciphertext: each
//! side speaks Noise to the other, so the relay sees frame lengths and nothing else.
//!
//! Pairing runs `Noise_IKpsk1`: the QR code carries the app's public key and a one-time secret, so only the device
//! that scanned it can finish the handshake. Every later session runs `Noise_IK`, and the app lets in only the keys
//! it paired and has not revoked.

pub mod client;
pub mod host;
pub mod limit;
pub mod message;
pub mod noise;
pub mod pairing;
pub mod policy;
pub mod wire;

#[cfg(test)]
mod tests;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Bytes as URL-safe base64 without padding: keys, rooms and secrets in a QR code and on disk.
pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The reverse of [`encode`], for a value of exactly `N` bytes.
pub fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    URL_SAFE_NO_PAD.decode(text.trim()).ok()?.try_into().ok()
}

/// `N` random bytes from the operating system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the operating system gives random bytes");
    bytes
}
