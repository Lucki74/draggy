//! OpenAI-compatible `POST {base}/images/generations`, answered with `data[0].b64_json`.
//! Used by OpenAI and xAI. Docs: https://developers.openai.com/api/docs/guides/image-generation

use serde_json::{Value, json};

use super::{Built, CloudError, Request, decode_b64};

/// The nearest size OpenAI's guide allows for GPT Image: sides in multiples of 16, none over three times the other,
/// and between 655,360 and 8,294,400 pixels. Sizes here stay under its limit of 3840 a side.
fn allowed(width: u32, height: u32) -> (u32, u32) {
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let (width, height) = (width.min(height * 3.0), height.min(width * 3.0));
    let grow = (655_360.0 / (width * height)).sqrt().max(1.0);
    let side = |length: f64| ((length * grow / 16.0).ceil() * 16.0) as u32;
    (side(width), side(height))
}

pub fn build(request: &Request) -> Built {
    let gpt_image = request.model.starts_with("gpt-image");
    let (width, height) = if gpt_image {
        allowed(request.width, request.height)
    } else {
        (request.width, request.height)
    };
    let mut body = json!({
        "model": request.model,
        "prompt": request.prompt,
        "n": 1,
        "size": format!("{width}x{height}"),
    });
    // gpt-image models always return base64 and reject the field, other models need it to return it.
    if !gpt_image {
        body["response_format"] = json!("b64_json");
    }
    Built {
        url: format!("{}/images/generations", request.base.trim_end_matches('/')),
        headers: vec![("Authorization", format!("Bearer {}", request.key))],
        body,
    }
}

pub fn parse(body: &[u8]) -> Result<Vec<u8>, CloudError> {
    let reply: Value = serde_json::from_slice(body).map_err(|_| CloudError::Malformed)?;
    let encoded = reply
        .pointer("/data/0/b64_json")
        .and_then(Value::as_str)
        .ok_or(CloudError::Malformed)?;
    decode_b64(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1PX: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    fn request(model: &'static str) -> Request<'static> {
        Request {
            base: "https://api.openai.com/v1/",
            key: "k-test",
            model,
            prompt: "a fox",
            width: 1024,
            height: 768,
        }
    }

    #[test]
    fn builds_generation_request_with_size_and_bearer_key() {
        let built = build(&request("gpt-image-2.6-flare"));
        assert_eq!(built.url, "https://api.openai.com/v1/images/generations");
        assert_eq!(
            built.headers,
            vec![("Authorization", "Bearer k-test".to_owned())]
        );
        assert_eq!(built.body["size"], "1024x768");
        assert!(built.body.get("response_format").is_none());
    }

    #[test]
    fn gpt_image_gets_only_sizes_its_guide_allows() {
        for size in [(1024, 1024), (1536, 864), (1024, 1536), (2048, 2048)] {
            assert_eq!(allowed(size.0, size.1), size, "an allowed size is kept");
        }
        assert_eq!(allowed(512, 512), (816, 816));
        for width in (64..=2048).step_by(31) {
            for height in (64..=2048).step_by(31) {
                let (w, h) = allowed(width, height);
                let fits = w % 16 == 0 && h % 16 == 0 && w.max(h) <= 3 * w.min(h);
                assert!(fits && w.max(h) <= 3840, "{width}x{height}: {w}x{h}");
                assert!((655_360..=8_294_400).contains(&(w * h)), "{w}x{h}");
            }
        }
        let small = Request {
            width: 500,
            height: 500,
            ..request("gpt-image-2")
        };
        assert_eq!(build(&small).body["size"], "816x816");
    }

    #[test]
    fn other_models_ask_for_base64() {
        let built = build(&request("grok-imagine-image"));
        assert_eq!(built.body["response_format"], "b64_json");
    }

    #[test]
    fn parses_first_b64_image() {
        let reply = format!(r#"{{"data":[{{"b64_json":"{PNG_1PX}"}}]}}"#);
        let bytes = parse(reply.as_bytes()).unwrap();
        assert!(bytes.starts_with(super::super::PNG_MAGIC));
    }

    #[test]
    fn reply_without_image_is_malformed() {
        assert_eq!(parse(br#"{"data":[]}"#).unwrap_err(), CloudError::Malformed);
    }
}
