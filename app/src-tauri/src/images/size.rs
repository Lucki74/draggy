//! Width and height out of a picture's own header.

/// The size of a PNG, JPEG or WebP. None for anything else, or when the header is cut off.
pub fn size_of(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = match crate::images::cloud::format_of(bytes)?.1 {
        "png" => png(bytes),
        "jpg" => jpeg(bytes),
        _ => webp(bytes),
    };
    size.filter(|(width, height)| *width > 0 && *height > 0)
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    let side = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((side(16)?, side(20)?))
}

/// The size is in the frame header, after any number of other segments.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let number = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let mut at = 2;
    loop {
        let [0xff, marker] = *bytes.get(at..at + 2)? else {
            return None;
        };
        match marker {
            // Bytes that only fill up the space before a marker.
            0xff => at += 1,
            // The other numbers in this range are tables, not frames.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some((number(at + 7)?.into(), number(at + 5)?.into()));
            }
            _ => at += 2 + usize::from(number(at + 2)?),
        }
    }
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    let little = |at: usize, count: usize| {
        let part = bytes.get(at..at + count)?;
        Some(
            part.iter()
                .rev()
                .fold(0, |sum, byte| sum << 8 | u32::from(*byte)),
        )
    };
    match bytes.get(12..16)? {
        b"VP8 " => Some((little(26, 2)? & 0x3fff, little(28, 2)? & 0x3fff)),
        b"VP8L" => {
            let packed = little(21, 4)?;
            Some(((packed & 0x3fff) + 1, (packed >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => Some((little(24, 3)? + 1, little(27, 3)? + 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::cloud::decode_b64;

    // The headers of 48 by 32 pictures written by Pillow.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxL";
    const JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDABsSFBcUERsXFhceHBsgKEIrKCUlKFE6PTBCYFVlZF9VXVtqeJmBanGQc1tdhbWGkJ6jq62rZ4C8ybqmx5moq6T/2wBDARweHigjKE4rK06kbl1upKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKT/wAARCAAgADADASIAAhEBAxEB";
    const WEBP: &str = "UklGRkQAAABXRUJQVlA4IDgAAABQAwCdASowACAA";
    const WEBP_LOSSLESS: &str = "UklGRh4AAABXRUJQVlA4TBEAAAAvL8AHAAdQrSKX";
    const WEBP_ALPHA: &str = "UklGRmgAAABXRUJQVlA4WAoAAAAQAAAALwAAHwAA";

    #[test]
    fn every_format_a_provider_sends_tells_its_size() {
        for picture in [PNG, JPEG, WEBP, WEBP_LOSSLESS, WEBP_ALPHA] {
            let bytes = decode_b64(picture).expect("base64");
            assert_eq!(size_of(&bytes), Some((48, 32)), "{picture}");
            assert_eq!(size_of(&bytes[..15]), None);
        }
        assert_eq!(size_of(b"<html>busy</html>"), None);
    }
}
