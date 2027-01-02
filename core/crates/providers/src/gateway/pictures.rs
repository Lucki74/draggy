//! Pictures on their way to the built-in engine. It reads JPEG, PNG, GIF and BMP by itself and others only through an
//! ffmpeg on the computer, and it refuses the whole chat over one it cannot read. A WebP is made a PNG for it here.

use std::io::Cursor;
use std::panic::catch_unwind;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image_webp::WebPDecoder;
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};

/// How base64 starts for the pictures every engine reads: JPEG, PNG, GIF and BMP.
const READ_BY_ENGINE: [&str; 4] = ["/9j/", "iVBOR", "R0lGOD", "Qk"];
const WEBP: &str = "UklGR";
/// A larger WebP is not opened, and the engine gets it as it is.
const MOST_PIXELS: u64 = 40_000_000;
/// The longest side of the PNG, as for a picture the page redraws.
const LONGEST_SIDE: u32 = 2048;
/// How much base64 of finished PNGs is kept: about 25 photos.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
/// What llama-server says about a picture it cannot read. Its status depends on the build, 400 or 500.
pub(super) const REFUSAL: &str = "Failed to load image";
/// Read by the model alone.
const NOT_READ: &str = "[A picture was here that the engine you run on cannot read, so you did not get it. If the answer depends on it, say that you cannot see it and ask for it as a JPEG or PNG.]";

/// A chat request with a note in place of each picture the engine may be unable to read, or None when it has none.
pub(super) fn without_unreadable(body: &str) -> Option<String> {
    with_pictures(body, |data| {
        let readable = READ_BY_ENGINE.iter().any(|start| data.starts_with(start));
        (!readable).then(|| json!({ "type": "text", "text": NOT_READ }))
    })
}

/// The request with each WebP as a PNG, or None when it has none. The same WebP gives the same bytes every time, so the
/// engine still knows the part of the chat it has read.
pub(super) fn webp_as_png(body: &str) -> Option<String> {
    if !body.contains(&format!(";base64,{WEBP}")) {
        return None;
    }
    with_pictures(body, |data| {
        let url = data
            .starts_with(WEBP)
            .then(|| once(&KEPT, "png", data, png_address))??;
        Some(json!({ "type": "image_url", "image_url": { "url": &*url } }))
    })
}

/// What became of a picture: the data URL of the new one, or None when it could not be made.
pub(super) type Made = Option<Arc<str>>;
/// Finished pictures by the hash of the first ones and what was asked, the last used at the end.
type Kept = Vec<([u8; 32], Made)>;

/// A chat sends its pictures with every message, and a photo takes a third of a second.
pub(super) static KEPT: Mutex<Kept> = Mutex::new(Vec::new());

/// What `make` made of a picture, now or for an earlier message. `asked` says what for, as one may be needed in two
/// forms. Beyond `KEPT_BYTES` the longest unused are dropped.
pub(super) fn once(
    kept: &Mutex<Kept>,
    asked: &str,
    data: &str,
    make: impl FnOnce(&str) -> Made,
) -> Made {
    let mut hash = Context::new(&SHA256);
    hash.update(asked.as_bytes());
    hash.update(data.as_bytes());
    let mut key = [0; 32];
    key.copy_from_slice(hash.finish().as_ref());
    let lock = || kept.lock().unwrap_or_else(PoisonError::into_inner);
    let known = |kept: &Kept| kept.iter().position(|(one, _)| *one == key);
    let made = {
        let mut kept = lock();
        known(&kept).map(|at| kept.remove(at).1)
    };
    // Made without the lock, so other chats go on meanwhile.
    let made = made.unwrap_or_else(|| make(data));
    let mut kept = lock();
    if known(&kept).is_none() {
        kept.push((key, made.clone()));
    }
    let size = |(_, made): &([u8; 32], Made)| made.as_ref().map_or(0, |url| url.len());
    let mut total: usize = kept.iter().map(size).sum();
    while total > KEPT_BYTES {
        total -= size(&kept.remove(0));
    }
    made
}

fn png_address(webp: &str) -> Made {
    let bytes = STANDARD.decode(webp).ok()?;
    // The decoder reports most damage. What it trips over must not end the chat either.
    let png = catch_unwind(|| to_png(&bytes)).ok()??;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png)).into())
}

/// A WebP as a PNG on white, of an animation the first picture.
fn to_png(webp: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = WebPDecoder::new(Cursor::new(webp)).ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return None;
    }
    let mut pixels = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut pixels).ok()?;
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let (width, height, rgb) = shrink(&pixels, width, height, channels);

    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    writer.finish().ok()?;
    Some(png)
}

/// The pixels as RGB on white, at most `LONGEST_SIDE` long. Each new pixel is the mean of those it stands for.
fn shrink(pixels: &[u8], width: u32, height: u32, channels: usize) -> (u32, u32, Vec<u8>) {
    let longest = u64::from(width.max(height));
    let limit = longest.min(u64::from(LONGEST_SIDE));
    let shorter = |side: u32| (u64::from(side) * limit / longest).max(1) as usize;
    let (from_wide, from_high) = (width as usize, height as usize);
    let (wide, high) = (shorter(width), shorter(height));
    let mut rgb = Vec::with_capacity(wide * high * 3);
    for y in 0..high {
        let rows = y * from_high / high..(y + 1) * from_high / high;
        for x in 0..wide {
            let columns = x * from_wide / wide..(x + 1) * from_wide / wide;
            let count = (rows.len() * columns.len()) as u32;
            let mut sums = [0_u32; 3];
            for row in rows.clone() {
                let line = &pixels[(row * from_wide + columns.start) * channels..]
                    [..columns.len() * channels];
                for pixel in line.chunks_exact(channels) {
                    let alpha = pixel.get(3).map_or(255, |alpha| u32::from(*alpha));
                    for (sum, color) in sums.iter_mut().zip(pixel) {
                        *sum += (u32::from(*color) * alpha + 255 * (255 - alpha)) / 255;
                    }
                }
            }
            rgb.extend(sums.map(|sum| (sum / count) as u8));
        }
    }
    (wide as u32, high as u32, rgb)
}

/// The request with each picture replaced by what `change` makes of its base64, or None when nothing changes.
fn with_pictures(body: &str, change: impl FnMut(&str) -> Option<Value>) -> Option<String> {
    let mut request: Value = serde_json::from_str(body).ok()?;
    each_picture(&mut request, change).then(|| request.to_string())
}

/// Puts what `change` makes of a picture's base64 in its place, from the oldest picture on. Says whether any changed.
pub(super) fn each_picture(
    request: &mut Value,
    mut change: impl FnMut(&str) -> Option<Value>,
) -> bool {
    let messages = request.get_mut("messages").and_then(Value::as_array_mut);
    let parts = messages
        .into_iter()
        .flatten()
        .filter_map(|message| message.get_mut("content")?.as_array_mut())
        .flatten();
    let mut changed = false;
    for part in parts {
        let url = part["image_url"]["url"].as_str().unwrap_or_default();
        let new = url
            .split_once(";base64,")
            .and_then(|(_, data)| change(data));
        if let Some(new) = new {
            *part = new;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    // Six by four pixels, red on the left and blue on the right.
    const RED_BLUE: &str = "UklGRh4AAABXRUJQVlA4TBIAAAAvBcAAAA8Q87//8x8OehDR/wA=";
    // The same, followed by a green picture.
    const ANIMATED: &str = "UklGRoYAAABXRUJQVlA4WAoAAAACAAAABQAAAwAAQU5JTQYAAAD/////AABBTk1GKgAAAAAAAAAAAAUAAAMAAPQBAAJWUDhMEgAAAC8FwAAADxDzv//zHw56ENH/AEFOTUYoAAAAAAAAAAAABQAAAwAA9AEAAFZQOEwPAAAALwXAAAAH0P+I/gciov8BAA==";
    const CLEAR: &str = "UklGRhoAAABXRUJQVlA4TA0AAAAvBcAAEAcQERGIiP4HAA==";

    fn chat(data: &str) -> String {
        json!({ "model": "m.gguf", "messages": [
            { "role": "user", "content": [
                { "type": "text", "text": "What is this?" },
                { "type": "image_url", "image_url": { "url": format!("data:image/webp;base64,{data}") } },
            ] },
        ] })
        .to_string()
    }

    /// The size and the pixels of the PNG in a request.
    fn png_in(request: &str) -> (u32, u32, Vec<u8>) {
        let request: Value = serde_json::from_str(request).unwrap();
        let url = request["messages"][0]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        let data = url.strip_prefix("data:image/png;base64,").unwrap();
        let png = Cursor::new(STANDARD.decode(data).unwrap());
        let mut reader = png::Decoder::new(png).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        (info.width, info.height, pixels)
    }

    #[test]
    fn a_webp_is_sent_as_the_same_png_every_time() {
        let sent = webp_as_png(&chat(RED_BLUE)).unwrap();
        let row = [[255, 0, 0].repeat(3), [0, 0, 255].repeat(3)].concat();
        assert_eq!(png_in(&sent), (6, 4, row.repeat(4)));
        assert_eq!(webp_as_png(&chat(RED_BLUE)), Some(sent));
    }

    #[test]
    fn a_picture_is_made_once_until_others_take_its_place() {
        let kept = Mutex::new(Vec::new());
        let made = std::cell::RefCell::new(Vec::new());
        let ask = |name: &str, bytes: usize| {
            once(&kept, "png", name, |webp| {
                made.borrow_mut().push(webp.to_owned());
                (bytes > 0).then(|| "x".repeat(bytes).into())
            })
        };
        let third = KEPT_BYTES / 3;
        for (name, bytes) in [("a", third), ("b", third), ("damaged", 0), ("a", third)] {
            assert_eq!(ask(name, bytes).map_or(0, |url| url.len()), bytes);
        }
        assert_eq!(ask("damaged", 0), None);
        assert_eq!(made.take(), ["a", "b", "damaged"]);
        // Room for c is made by b, which was not used for longer than a.
        for name in ["c", "d", "a", "b"] {
            ask(name, third);
        }
        assert_eq!(made.take(), ["c", "d", "b"]);
    }

    #[test]
    fn an_animation_is_sent_as_its_first_picture() {
        assert_eq!(webp_as_png(&chat(ANIMATED)), webp_as_png(&chat(RED_BLUE)));
    }

    #[test]
    fn what_is_clear_becomes_white() {
        let (.., pixels) = png_in(&webp_as_png(&chat(CLEAR)).unwrap());
        assert_eq!(pixels, [255; 6 * 4 * 3]);
    }

    #[test]
    fn a_damaged_webp_stays_and_gets_a_note_once_it_is_refused() {
        let whole = STANDARD.decode(ANIMATED).unwrap();
        for end in 4..whole.len() / 2 {
            let request = chat(&STANDARD.encode(&whole[..end]));
            assert_eq!(webp_as_png(&request), None, "{end} bytes");
        }
        let note = without_unreadable(&chat("UklGRgAA")).unwrap();
        assert!(note.contains(NOT_READ) && !note.contains("UklGR"));
    }

    #[test]
    fn a_large_picture_is_made_smaller() {
        let mut webp = Vec::new();
        image_webp::WebPEncoder::new(&mut webp)
            .encode(&[9; 3000 * 30 * 3], 3000, 30, image_webp::ColorType::Rgb8)
            .unwrap();
        let (width, height, pixels) = png_in(&webp_as_png(&chat(&STANDARD.encode(webp))).unwrap());
        assert_eq!((width, height), (2048, 20));
        assert!(pixels.iter().all(|color| *color == 9));
    }

    #[test]
    fn a_huge_picture_is_not_opened() {
        // 16000 by 2501 pixels in one color, just over the limit.
        let huge = STANDARD.encode(include_bytes!("huge.webp"));
        assert_eq!(webp_as_png(&chat(&huge)), None);
    }

    #[test]
    fn a_chat_without_a_webp_is_left_alone() {
        assert_eq!(webp_as_png(&chat("iVBORw0K")), None);
        assert_eq!(webp_as_png("not json;base64,UklGR"), None);
    }
}
