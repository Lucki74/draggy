use image::{Rgb, RgbImage};

use super::*;
use crate::catalog::Catalog;

fn encoded(picture: &RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    picture.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

/// A picture no encoder can make much smaller, like the grain of a photo.
fn grain(width: u32, height: u32) -> RgbImage {
    let mut state = 1_u32;
    RgbImage::from_fn(width, height, |_, _| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = state.to_be_bytes();
        Rgb([red, green, blue])
    })
}

/// A chat with one message for each of these files.
fn chat(files: &[Vec<u8>]) -> Value {
    let message = |file: &Vec<u8>| {
        let url = format!("data:image/any;base64,{}", STANDARD.encode(file));
        json!({ "role": "user", "content": [
            { "type": "text", "text": "What is this?" },
            { "type": "image_url", "image_url": { "url": url } },
        ] })
    };
    json!({ "messages": files.iter().map(message).collect::<Vec<_>>() })
}

fn sent(files: &[Vec<u8>], limits: PictureLimits) -> Value {
    let mut request = chat(files);
    let length = request.to_string().len();
    fit_into(&mut request, length, &limits);
    request
}

/// What became of the picture in one message: its file, or None when a note took its place.
fn file(request: &Value, message: usize) -> Option<Vec<u8>> {
    let part = &request["messages"][message]["content"][1];
    if part["text"] == TOO_LARGE {
        return None;
    }
    let (_, data) = part["image_url"]["url"].as_str()?.split_once(";base64,")?;
    STANDARD.decode(data).ok()
}

#[test]
fn every_row_belongs_to_a_provider() {
    let catalog = Catalog::bundled();
    for (id, _) in LIMITS {
        assert!(catalog.find(id).is_some(), "{id}");
    }
}

#[test]
fn a_limit_holds_for_every_way_to_a_provider() {
    let claude = limits_of("anthropic", "claude-opus-5-6");
    assert!(claude.is_some());
    assert_eq!(limits_of("claude", "opus"), claude);
    assert_eq!(limits_of("openrouter", "anthropic/claude-opus-5.6"), claude);
    assert_eq!(limits_of("chatgpt", "gpt"), limits_of("openai", "gpt"));
    assert_eq!(limits_of("openrouter", "qwen/qwen3-vl"), None);
    assert_eq!(limits_of("custom", "claude-opus-5-6"), None);
}

#[test]
fn a_picture_that_fits_is_not_touched() {
    let files = [
        encoded(&grain(300, 200), ImageFormat::Jpeg),
        b"not a picture".to_vec(),
    ];
    let limits = PictureLimits {
        chars: Some(MB),
        side: Some(300),
        pixels: Some(60_000),
        request: Some(2 * MB),
        side_of_many: Some((2, 100)),
        count: Some(2),
    };
    assert_eq!(sent(&files, limits), chat(&files));
}

#[test]
fn a_heavy_picture_is_made_lighter_before_it_is_made_smaller() {
    let photo = encoded(&grain(600, 400), ImageFormat::Png);
    let light = |chars| {
        let limits = PictureLimits {
            chars: Some(chars),
            ..NONE
        };
        let file = file(&sent(std::slice::from_ref(&photo), limits), 0).unwrap();
        assert!(file.len().div_ceil(3) * 4 <= chars, "{chars}");
        assert_eq!(image::guess_format(&file).unwrap(), ImageFormat::Jpeg);
        let picture = image::load_from_memory(&file).unwrap();
        (picture.width(), picture.height())
    };
    assert_eq!(light(700_000), (600, 400));
    let (width, height) = light(100_000);
    assert!(
        width < 600 && (width * 2).abs_diff(height * 3) <= 3,
        "{width} by {height}"
    );
}

#[test]
fn a_drawing_stays_without_loss() {
    let drawing = RgbImage::from_fn(900, 300, |x, _| Rgb([if x < 450 { 0 } else { 255 }; 3]));
    let limits = PictureLimits {
        side: Some(300),
        ..NONE
    };
    let request = sent(&[encoded(&drawing, ImageFormat::Png)], limits);
    let file = file(&request, 0).unwrap();
    assert_eq!(image::guess_format(&file).unwrap(), ImageFormat::Png);
    let small = image::load_from_memory(&file).unwrap().into_rgb8();
    assert_eq!(small.dimensions(), (300, 100));
    assert_eq!(
        (small.get_pixel(9, 9).0, small.get_pixel(290, 9).0),
        ([0; 3], [255; 3])
    );
}

#[test]
fn a_photo_taken_sideways_is_sent_upright() {
    // Red on the left and blue on the right, with a note to turn it a quarter to the right.
    let lying = RgbImage::from_fn(400, 200, |x, _| {
        Rgb(if x < 200 { [255, 0, 0] } else { [0, 0, 255] })
    });
    let mut photo = Vec::new();
    let mut encoder = JpegEncoder::new(&mut photo);
    let turned = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    encoder.set_exif_metadata(turned.to_vec()).unwrap();
    lying.write_with_encoder(encoder).unwrap();

    let limits = PictureLimits {
        side: Some(200),
        ..NONE
    };
    let file = file(&sent(&[photo], limits), 0).unwrap();
    let upright = image::load_from_memory(&file).unwrap().into_rgb8();
    assert_eq!(upright.dimensions(), (100, 200));
    let color = |y| upright.get_pixel(50, y).0.map(|part| part > 128);
    assert_eq!(
        (color(20), color(180)),
        ([true, false, false], [false, false, true])
    );
}

#[test]
fn many_pictures_share_the_room_and_have_a_smaller_side() {
    let photo = encoded(&grain(200, 200), ImageFormat::Jpeg);
    let one = photo.len().div_ceil(3) * 4;
    let limits = PictureLimits {
        request: Some(one * 2),
        side_of_many: Some((3, 150)),
        ..NONE
    };
    let request = sent(&vec![photo.clone(); 3], limits);
    assert!(request.to_string().len() <= one * 2);
    assert!((0..3).all(|at| file(&request, at).is_some()));

    let limits = PictureLimits {
        request: None,
        ..limits
    };
    let request = sent(&vec![photo; 4], limits);
    let small = image::load_from_memory(&file(&request, 3).unwrap()).unwrap();
    assert_eq!((small.width(), small.height()), (150, 150));
}

#[test]
fn what_cannot_be_made_to_fit_gets_a_note_the_oldest_first() {
    let limits = PictureLimits {
        chars: Some(1000),
        ..NONE
    };
    let damaged = vec![7; 1000];
    assert_eq!(file(&sent(&[damaged], limits), 0), None);

    // A hundred small pictures are too much together, and the last ones are what the chat is about.
    let small = encoded(&grain(16, 16), ImageFormat::Png);
    let one = small.len().div_ceil(3) * 4;
    let text = chat(&vec![Vec::new(); 100]).to_string().len();
    let limits = PictureLimits {
        request: Some(text * 51 / 50 + one * 82),
        ..NONE
    };
    let request = sent(&vec![small.clone(); 100], limits);
    let whole = (0..100).filter(|at| file(&request, *at).is_some());
    assert_eq!(whole.collect::<Vec<_>>(), (20..100).collect::<Vec<_>>());
}

#[test]
fn over_the_number_of_pictures_only_the_oldest_get_a_note() {
    let photo = |side| encoded(&grain(side, side), ImageFormat::Jpeg);
    let files = [photo(200), photo(30), photo(40), photo(50)];
    let ask = |files: &[Vec<u8>], model| {
        let mut request = chat(files);
        let length = request.to_string().len();
        fit(&mut request, length, "groq", model);
        request
    };
    let three = "qwen/qwen3.8-27b";
    assert_eq!(ask(&files[1..], three), chat(&files[1..]));
    assert_eq!(ask(&files, "meta-models/muse-spark-open"), chat(&files));
    assert_eq!(ask(&files, "another"), chat(&files));

    let mut expected = chat(&files);
    expected["messages"][0]["content"][1] = json!({ "type": "text", "text": TOO_MANY });
    assert_eq!(ask(&files, three), expected);

    // The one that is left out takes no room from the others, and does not make them many.
    let rest = chat(&files[1..]).to_string().len();
    let limits = PictureLimits {
        count: Some(3),
        side_of_many: Some((3, 20)),
        request: Some(rest * 51 / 50 + 1000),
        ..NONE
    };
    assert_eq!(sent(&files, limits), expected);
}
