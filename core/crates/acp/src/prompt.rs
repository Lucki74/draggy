//! An ACP prompt's content blocks as the user's message: text and links in the text, images and embedded files as
//! attachments, each checked and bounded before anything is sent.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_agent::task_manager::Attachment;
use serde_json::Value;

/// The image types every provider adapter takes.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMAGES: usize = 10;
/// An embedded file past this is cut, and the model is told to read the rest itself.
const MAX_FILE_BYTES: usize = 256 * 1024;
const MAX_FILES: usize = 64;

/// What the user sent: the text, and what came with it.
#[derive(Debug, Default)]
pub struct Prompt {
    pub text: String,
    pub attachments: Vec<Attachment>,
}

/// Reads the blocks in order. Text and links join the text; an error says which block is wrong.
pub fn parse(blocks: &Value) -> Result<Prompt, String> {
    let blocks = blocks
        .as_array()
        .ok_or("session/prompt needs a prompt array.")?;
    let mut parts: Vec<String> = Vec::new();
    let mut prompt = Prompt::default();
    let (mut images, mut files) = (0, 0);
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => parts.push(block["text"].as_str().unwrap_or_default().to_owned()),
            Some("resource_link") => parts.push(path_of(block["uri"].as_str().unwrap_or_default())),
            Some("image") => {
                images += 1;
                let name = block["uri"].as_str().map(path_of);
                prompt.attachments.push(image(
                    block["mimeType"].as_str(),
                    block["data"].as_str(),
                    name,
                    images,
                )?);
            }
            Some("resource") => {
                let resource = &block["resource"];
                let uri = path_of(resource["uri"].as_str().unwrap_or_default());
                let kind = resource["mimeType"].as_str();
                if let Some(text) = resource["text"].as_str() {
                    files += 1;
                    if files > MAX_FILES {
                        return Err(format!(
                            "A prompt takes at most {MAX_FILES} embedded files."
                        ));
                    }
                    prompt.attachments.push(Attachment {
                        name: uri,
                        kind: kind.unwrap_or("text/plain").to_owned(),
                        content: bounded(text),
                    });
                } else if kind.is_some_and(|kind| IMAGE_TYPES.contains(&kind)) {
                    images += 1;
                    let blob = resource["blob"].as_str();
                    prompt
                        .attachments
                        .push(image(kind, blob, Some(uri), images)?);
                } else {
                    // Other binary files are named so the model knows of them, never sent.
                    parts.push(uri);
                }
            }
            other => {
                return Err(format!(
                    "Content of type {} is not supported; send text, images or files.",
                    other.unwrap_or("(none)")
                ));
            }
        }
        if images > MAX_IMAGES {
            return Err(format!("A prompt takes at most {MAX_IMAGES} images."));
        }
    }
    if parts.iter().all(|part| part.trim().is_empty()) && prompt.attachments.is_empty() {
        return Err("session/prompt needs some text.".to_owned());
    }
    prompt.text = parts.join("\n");
    Ok(prompt)
}

/// An image block as an attachment holding its data URL, once its type, size and base64 check out.
fn image(
    kind: Option<&str>,
    data: Option<&str>,
    name: Option<String>,
    number: usize,
) -> Result<Attachment, String> {
    let kind = kind
        .filter(|kind| IMAGE_TYPES.contains(kind))
        .ok_or_else(|| format!("Image {number} must be one of {}.", IMAGE_TYPES.join(", ")))?;
    let data = data
        .filter(|data| !data.is_empty())
        .ok_or_else(|| format!("Image {number} has no data."))?;
    if data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err(format!(
            "Image {number} is over {} MiB.",
            MAX_IMAGE_BYTES >> 20
        ));
    }
    STANDARD
        .decode(data)
        .map_err(|_| format!("Image {number} is not valid base64."))?;
    let extension = kind.trim_start_matches("image/");
    Ok(Attachment {
        name: name.unwrap_or_else(|| format!("image-{number}.{extension}")),
        kind: kind.to_owned(),
        content: format!("data:{kind};base64,{data}"),
    })
}

/// A `file://` URI as its path on this system, which the file tools take; any other URI as it is.
fn path_of(uri: &str) -> String {
    url::Url::parse(uri)
        .ok()
        .filter(|parsed| parsed.scheme() == "file")
        .and_then(|parsed| parsed.to_file_path().ok())
        .map_or_else(|| uri.to_owned(), |path| path.display().to_string())
}

/// The text, cut at `MAX_FILE_BYTES` on a character boundary with a note saying so.
fn bounded(text: &str) -> String {
    if text.len() <= MAX_FILE_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_FILE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[Cut at {} KiB. Read the file for the rest.]",
        &text[..end],
        MAX_FILE_BYTES >> 10
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_big_embedded_file_is_cut_on_a_character_boundary() {
        let (uri, expected) = if cfg!(windows) {
            ("file:///C:/p/big.txt", r"C:\p\big.txt")
        } else {
            ("file:///p/big.txt", "/p/big.txt")
        };
        let text = "é".repeat(MAX_FILE_BYTES);
        let prompt = parse(&json!([{"type": "resource", "resource": {
            "uri": uri, "text": text,
        }}]))
        .expect("parsed");
        let file = &prompt.attachments[0];
        assert_eq!(file.name, expected);
        assert!(file.content.len() < MAX_FILE_BYTES + 100);
        assert!(file.content.ends_with("Read the file for the rest.]"));
    }

    #[cfg(unix)]
    #[test]
    fn file_uris_decode_percent_escapes_and_drop_fragments() {
        assert_eq!(path_of("file:///p/my%20file.rs"), "/p/my file.rs");
        assert_eq!(path_of("file:///p/a.rs#L10:20"), "/p/a.rs");
        assert_eq!(path_of("zed:///agent/rules"), "zed:///agent/rules");
    }

    #[cfg(windows)]
    #[test]
    fn file_uris_decode_windows_drive_paths() {
        assert_eq!(path_of("file:///C:/p/a%20b.rs"), r"C:\p\a b.rs");
        assert_eq!(path_of("file:///C:/p/a.rs#L10:20"), r"C:\p\a.rs");
        assert_eq!(path_of("zed:///agent/rules"), "zed:///agent/rules");
    }

    #[test]
    fn images_past_the_limits_are_refused() {
        let one = json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="});
        let many: Vec<Value> = std::iter::repeat_n(one.clone(), MAX_IMAGES + 1).collect();
        assert!(parse(&json!(many)).unwrap_err().contains("at most"));
        assert_eq!(
            parse(&json!([one])).expect("one image").attachments.len(),
            1
        );
        let huge = "A".repeat(MAX_IMAGE_BYTES.div_ceil(3) * 4 + 4);
        let big = json!([{"type": "image", "mimeType": "image/png", "data": huge}]);
        assert!(parse(&big).unwrap_err().contains("MiB"));
        let svg = json!([{"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz4="}]);
        assert!(parse(&svg).unwrap_err().contains("must be one of"));
    }
}
