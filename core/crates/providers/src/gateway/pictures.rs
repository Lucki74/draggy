//! Pictures on their way to the built-in engine. It reads JPEG, PNG, GIF and BMP by itself and others only through an
//! ffmpeg on the computer, and it refuses the whole chat over one it cannot read.

use serde_json::{Value, json};

/// How base64 starts for the pictures every engine reads: JPEG, PNG, GIF and BMP.
const READ_BY_ENGINE: [&str; 4] = ["/9j/", "iVBOR", "R0lGOD", "Qk"];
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

/// The request with each picture replaced by what `change` makes of its base64, or None when nothing changes.
fn with_pictures(body: &str, change: impl Fn(&str) -> Option<Value>) -> Option<String> {
    let mut request: Value = serde_json::from_str(body).ok()?;
    let parts = request
        .get_mut("messages")?
        .as_array_mut()?
        .iter_mut()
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
    changed.then(|| request.to_string())
}
