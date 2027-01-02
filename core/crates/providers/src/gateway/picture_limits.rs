//! Pictures on their way to a cloud provider. One over the provider's limit ends the chat for good, since a chat sends
//! its old pictures with every message. Such a picture is redrawn here, for sending only: the chat keeps the original.

use std::io::Cursor;
use std::panic::catch_unwind;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{PixelType, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbImage};
use serde_json::{Value, json};

use super::pictures::{KEPT, Made, each_picture, once};

const MB: usize = 1_000_000;

/// What a provider takes, as its documentation says. None where it names no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PictureLimits {
    /// The most base64 characters of one picture. Pages that do not say what they count are read this way, the stricter one.
    chars: Option<usize>,
    /// The longest side in pixels.
    side: Option<u32>,
    /// The longest side once a request has more than this many pictures.
    side_of_many: Option<(usize, u32)>,
    pixels: Option<u64>,
    /// The most characters of a whole request.
    request: Option<usize>,
    /// The most pictures in a request.
    count: Option<usize>,
}

const NONE: PictureLimits = PictureLimits {
    chars: None,
    side: None,
    side_of_many: None,
    pixels: None,
    request: None,
    count: None,
};

/// The limits by provider, all looked up on 2026-12-27. Sizes a provider scales down by itself are not listed.
/// Anthropic, Cerebras and Mistral allow a number of pictures that depends on the model or the plan, so none is listed.
/// Together, OpenRouter, Hugging Face, NVIDIA, SambaNova, SiliconFlow and Novita document none that hold for every model.
#[rustfmt::skip]
const LIMITS: [(&str, PictureLimits); 15] = [
    // platform.claude.com/docs/en/build-with-claude/vision and /api/overview
    ("anthropic", PictureLimits { chars: Some(10 * MB), side: Some(8000), side_of_many: Some((20, 3000)), request: Some(128 * MB), ..NONE }),
    // developers.openai.com/api/docs/guides/images-vision: 30,000 patches of 32 by 32 pixels
    ("openai", PictureLimits { pixels: Some(30_000 * 32 * 32), request: Some(512 * MB), count: Some(1500), ..NONE }),
    // ai.google.dev/gemini-api/docs/image-understanding. The page on file input says 100 MB.
    ("gemini", PictureLimits { request: Some(20 * MB), count: Some(3600), ..NONE }),
    // docs.x.ai/docs/guides/image-understanding
    ("xai", PictureLimits { chars: Some(25 * MB), ..NONE }),
    // api-docs.deepseek.com/guides/vision: the smaller side counts from 15 pictures on
    ("deepseek", PictureLimits { chars: Some(32 * MB), side: Some(8192), side_of_many: Some((14, 4096)), request: Some(48 * MB), count: Some(600), ..NONE }),
    // docs.mistral.ai/resources/known-limitations and /capabilities/vision
    ("mistral", PictureLimits { chars: Some(20 * MB), side: Some(10_000), ..NONE }),
    // console.groq.com/docs/vision
    ("groq", PictureLimits { chars: Some(20 * MB), ..NONE }),
    // inference-docs.cerebras.ai/capabilities/image-inputs
    ("cerebras", PictureLimits { side: Some(15_000), pixels: Some(100_000_000), request: Some(10 * MB), ..NONE }),
    // docs.fireworks.ai/guides/querying-vision-language-models: all pictures together
    ("fireworks", PictureLimits { request: Some(10 * MB), count: Some(120), ..NONE }),
    // alibabacloud.com/help/en/model-studio/regions: 16 MiB on the address the app uses, and /vision: 250 as base64
    ("qwen", PictureLimits { request: Some(16 * MB), count: Some(250), ..NONE }),
    // platform.kimi.ai/docs/guide/use-kimi-vision-model
    ("moonshot", PictureLimits { request: Some(100 * MB), ..NONE }),
    // docs.z.ai/api-reference/llm/chat-completion
    ("zai", PictureLimits { chars: Some(5 * MB), side: Some(6000), ..NONE }),
    // platform.minimax.io/docs/api-reference/text-chat-openai
    ("minimax", PictureLimits { chars: Some(10 * MB), request: Some(128 * MB), count: Some(200), ..NONE }),
    // docs.tokenfactory.nebius.com/api-reference/inference/create-chat-completion
    ("nebius", PictureLimits { chars: Some(13_981_514), request: Some(128 * MB), ..NONE }),
    // docs.cohere.com/docs/image-inputs
    ("cohere", PictureLimits { request: Some(20 * MB), count: Some(20), ..NONE }),
];

/// The most pictures in a request where the same pages give a number for one model, by how its id starts.
const COUNTS: [(&str, &str, usize); 3] = [
    ("groq", "qwen/qwen3.8-27b", 3),
    ("groq", "meta-models/muse-spark-open", 5),
    ("zai", "glm-5v", 150),
];

/// OpenRouter passes a request on to the maker of a closed model, so the maker's limits hold.
const MAKERS: [(&str, &str); 4] = [
    ("anthropic/", "anthropic"),
    ("openai/", "openai"),
    ("google/", "gemini"),
    ("x-ai/", "xai"),
];
/// Read by the model alone.
const TOO_LARGE: &str = "[A picture was here that is too large for the service you run on, so you did not get it. If the answer depends on it, say that you cannot see it and ask for a smaller one.]";
const TOO_MANY: &str = "[A picture was here. The service you run on takes a limited number of pictures at a time and got the latest ones, so you did not get this one. If the answer depends on it, say that you cannot see it any more and ask for it again.]";
/// A picture that takes more memory than this is not opened. A phone's 200 megapixels just fit.
const MOST_BYTES: u64 = 640 * 1024 * 1024;
/// A picture this small says nothing any more.
const SMALLEST_SIDE: f64 = 64.0;
/// The first is hard to tell from the original, and text stays sharp at both.
const QUALITIES: [u8; 2] = [92, 85];

/// What one picture of a request may be.
#[derive(Clone, Copy, Debug)]
struct Room {
    chars: usize,
    side: u32,
    pixels: u64,
}

/// Redraws the pictures of a request that its provider would refuse, and puts a note in place of those that cannot be
/// made to fit. `length` is the request's own, in characters.
pub(super) fn fit(request: &mut Value, length: usize, provider: &str, model: &str) {
    if let Some(limits) = limits_of(provider, model) {
        fit_into(request, length, &limits);
    }
}

fn limits_of(provider: &str, model: &str) -> Option<PictureLimits> {
    let name = match provider {
        "openrouter" => MAKERS.iter().find(|(start, _)| model.starts_with(start))?.1,
        "claude" => "anthropic",
        "chatgpt" => "openai",
        own => own,
    };
    let mut limits = LIMITS.iter().find(|(id, _)| *id == name)?.1;
    let of_model = |(id, start, _): &&(&str, &str, usize)| *id == name && model.starts_with(start);
    if let Some((.., count)) = COUNTS.iter().find(of_model) {
        limits.count = Some(*count);
    }
    Some(limits)
}

fn fit_into(request: &mut Value, length: usize, limits: &PictureLimits) {
    let mut sizes = sizes_in(request);
    let text = length.saturating_sub(sizes.iter().sum());
    let mut over = limits
        .count
        .map_or(0, |most| sizes.len().saturating_sub(most));
    sizes.drain(..over);
    each_picture(request, |_| {
        over = over.checked_sub(1)?;
        Some(note(TOO_MANY))
    });
    // The provider's own form of the request is a little longer or shorter, hence the two percent.
    let total = limits
        .request
        .map_or(usize::MAX, |most| (most - most / 50).saturating_sub(text));
    let side = match limits.side_of_many {
        Some((many, side)) if sizes.len() > many => Some(side),
        _ => limits.side,
    };
    let room = Room {
        chars: share(&sizes, limits, total),
        side: side.unwrap_or(u32::MAX),
        pixels: limits.pixels.unwrap_or(u64::MAX),
    };
    each_picture(request, |data| {
        (!room.holds(data)).then(|| {
            let made = once(&KEPT, &format!("{room:?}"), data, |data| {
                smaller_address(data, room)
            });
            made.map_or_else(
                || note(TOO_LARGE),
                |url| json!({ "type": "image_url", "image_url": { "url": &*url } }),
            )
        })
    });
    // With very many pictures even small ones are too much together. The oldest are left out then.
    sizes = sizes_in(request);
    let mut sum: usize = sizes.iter().sum();
    each_picture(request, |data| {
        (sum > total).then(|| {
            sum -= data.len();
            note(TOO_LARGE)
        })
    });
}

fn note(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn sizes_in(request: &mut Value) -> Vec<usize> {
    let mut sizes = Vec::new();
    each_picture(request, |data| {
        sizes.push(data.len());
        None
    });
    sizes
}

/// How long each picture may be so that all fit into `total`. Halved from a fixed start, so that a growing chat keeps
/// sending the same bytes and the provider's cache goes on working.
fn share(sizes: &[usize], limits: &PictureLimits, total: usize) -> usize {
    let most = |limit: Option<usize>| limit.unwrap_or(usize::MAX);
    let mut share = most(limits.chars).min(most(limits.request));
    for _ in 0..6 {
        if sizes.iter().map(|size| *size.min(&share)).sum::<usize>() <= total {
            break;
        }
        share /= 2;
    }
    share
}

impl Room {
    /// Whether a picture can go as it is. One whose size cannot be read is left to the provider.
    fn holds(self, data: &str) -> bool {
        if data.len() > self.chars {
            return false;
        }
        if self.side == u32::MAX && self.pixels == u64::MAX {
            return true;
        }
        size_of(data).is_none_or(|(width, height)| self.scale(width, height) >= 1.0)
    }

    /// How much a picture must shrink for its sides and its pixels, 1 when it need not.
    fn scale(self, width: u32, height: u32) -> f64 {
        let side = f64::from(self.side) / f64::from(width.max(height));
        let pixels = self.pixels as f64 / (f64::from(width) * f64::from(height));
        side.min(pixels.sqrt()).min(1.0)
    }
}

fn size_of(data: &str) -> Option<(u32, u32)> {
    let bytes = STANDARD.decode(data).ok()?;
    let read = || {
        let reader = ImageReader::new(Cursor::new(&bytes));
        reader.with_guessed_format().ok()?.into_dimensions().ok()
    };
    catch_unwind(read).ok()?
}

fn smaller_address(data: &str, room: Room) -> Made {
    let bytes = STANDARD.decode(data).ok()?;
    // A decoder that trips over a damaged picture must not end the chat.
    let (kind, picture) = catch_unwind(|| smaller(&bytes, room)).ok()??;
    let data = STANDARD.encode(picture);
    Some(format!("data:image/{kind};base64,{data}").into())
}

/// The picture upright and on white, as large and as good as `room` allows. One without loss stays so if it can.
fn smaller(bytes: &[u8], room: Room) -> Option<(&'static str, Vec<u8>)> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.no_limits();
    let lossless = matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Gif));
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > MOST_BYTES {
        return None;
    }
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut colors = decoder.icc_profile().ok().flatten();
    // The pixels are RGB from here on, so a profile for print or for grey would be wrong.
    colors.take_if(|profile| profile.get(16..20) != Some(b"RGB "));
    let picture = on_white(DynamicImage::from_decoder(decoder).ok()?);

    let most = room.chars / 4 * 3;
    let longest = f64::from(picture.width().max(picture.height()));
    let mut scale = room.scale(picture.width(), picture.height());
    let mut as_png = lossless && bytes.len() as f64 * scale * scale < 2.0 * most as f64;
    while longest * scale >= SMALLEST_SIDE {
        let mut drawn = DynamicImage::ImageRgb8(resized(&picture, scale)?);
        drawn.apply_orientation(turn);
        if std::mem::take(&mut as_png) {
            let mut png = Vec::new();
            write(&drawn, PngEncoder::new(&mut png), &colors)?;
            if png.len() <= most {
                return Some(("png", png));
            }
        }
        let mut size = 0;
        for quality in QUALITIES {
            let mut jpeg = Vec::new();
            let encoder = JpegEncoder::new_with_quality(&mut jpeg, quality);
            write(&drawn, encoder, &colors)?;
            if jpeg.len() <= most {
                return Some(("jpeg", jpeg));
            }
            size = jpeg.len();
        }
        scale *= (most as f64 / size as f64).sqrt().min(0.9);
    }
    None
}

fn write(
    picture: &DynamicImage,
    mut encoder: impl ImageEncoder,
    colors: &Option<Vec<u8>>,
) -> Option<()> {
    if let Some(profile) = colors {
        encoder.set_icc_profile(profile.clone()).ok()?;
    }
    picture.write_with_encoder(encoder).ok()
}

fn on_white(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let picture = picture.into_rgba8();
    let mut rgb = RgbImage::new(picture.width(), picture.height());
    for (to, from) in rgb.pixels_mut().zip(picture.pixels()) {
        let alpha = u32::from(from[3]);
        to.0 =
            [0, 1, 2].map(|at| ((u32::from(from[at]) * alpha + 255 * (255 - alpha)) / 255) as u8);
    }
    rgb
}

fn resized(picture: &RgbImage, scale: f64) -> Option<RgbImage> {
    let (width, height) = picture.dimensions();
    let new = |side: u32| ((f64::from(side) * scale) as u32).max(1);
    let (wide, high) = (new(width), new(height));
    if (wide, high) == (width, height) {
        return Some(picture.clone());
    }
    let from = ImageRef::new(width, height, picture.as_raw(), PixelType::U8x3).ok()?;
    let mut to = Image::new(wide, high, PixelType::U8x3);
    Resizer::new().resize(&from, &mut to, None).ok()?;
    RgbImage::from_raw(wide, high, to.into_vec())
}

#[cfg(test)]
mod tests;
