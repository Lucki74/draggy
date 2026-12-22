//! The pairing offer the QR code carries. It opens the relay's web client with the offer in the address's fragment,
//! which a browser never sends to the server.

use qrcode::QrCode;
use qrcode::render::svg;
use serde::{Deserialize, Serialize};

use crate::{decode, encode};

/// The relay the app uses unless the user names their own.
pub const DEFAULT_RELAY: &str = "wss://relay.draggy.org";

/// The relay address to dial: the user's own, or [`DEFAULT_RELAY`] when they have none.
pub fn relay_or_default(custom: &str) -> &str {
    let custom = custom.trim().trim_end_matches('/');
    if custom.is_empty() {
        DEFAULT_RELAY
    } else {
        custom
    }
}

/// Whether the app should hold a relay connection: remote access is on, and a device is paired or a QR code is
/// still good.
pub fn needs_relay(enabled: bool, paired: usize, expires: Option<u64>, now: u64) -> bool {
    enabled && (paired > 0 || expires.is_some_and(|expires| expires > now))
}

/// How long a QR code stays good, in seconds.
pub const LIFETIME: u64 = 10 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Offer {
    pub v: u32,
    /// The relay's WebSocket address.
    pub relay: String,
    pub room: String,
    /// The app's public key.
    pub key: String,
    /// The one-time pairing secret.
    pub secret: String,
}

impl Offer {
    pub fn new(relay: &str, room: &[u8; 16], key: &[u8; 32], secret: &[u8; 32]) -> Self {
        Self {
            v: 1,
            relay: relay.trim_end_matches('/').to_string(),
            room: encode(room),
            key: encode(key),
            secret: encode(secret),
        }
    }

    /// The address the QR code opens: the relay's own page, with the offer after `#`.
    pub fn url(&self) -> Result<String, String> {
        let page = page_of(&self.relay)?;
        let json = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        Ok(format!("{page}/#{}", encode(&json)))
    }

    /// Reads an offer from the part of an address after `#`.
    pub fn from_fragment(fragment: &str) -> Result<Self, String> {
        let bytes = base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            fragment.trim_start_matches('#'),
        )
        .map_err(|_| "The pairing code is not readable.".to_string())?;
        let offer: Self = serde_json::from_slice(&bytes)
            .map_err(|_| "The pairing code is not readable.".to_string())?;
        if offer.v != 1
            || decode::<16>(&offer.room).is_none()
            || decode::<32>(&offer.key).is_none()
            || decode::<32>(&offer.secret).is_none()
        {
            return Err("The pairing code is not readable.".into());
        }
        page_of(&offer.relay)?;
        Ok(offer)
    }
}

/// The web address of a relay from its WebSocket one: `wss://host/path` serves its page at `https://host/path`.
pub fn page_of(relay: &str) -> Result<String, String> {
    let relay = relay.trim().trim_end_matches('/');
    let page = if let Some(rest) = relay.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = relay.strip_prefix("ws://") {
        // Plain ws is for a relay on this computer only: a browser keeps WebCrypto to secure pages.
        let host = match rest.strip_prefix('[') {
            Some(inner) => inner
                .split(']')
                .next()
                .map(|ip| format!("[{ip}]"))
                .unwrap_or_default(),
            None => rest
                .split(['/', ':'])
                .next()
                .unwrap_or_default()
                .to_string(),
        };
        if host != "localhost" && host != "127.0.0.1" && host != "[::1]" {
            return Err("The relay address must start with wss://.".into());
        }
        format!("http://{rest}")
    } else {
        return Err("The relay address must start with wss://.".into());
    };
    if page.contains(['#', '?', ' ', '@']) {
        return Err("The relay address must start with wss://.".into());
    }
    Ok(page)
}

/// The QR code for an address, as an SVG.
pub fn qr_svg(text: &str) -> Result<String, String> {
    let code = QrCode::new(text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build())
}
