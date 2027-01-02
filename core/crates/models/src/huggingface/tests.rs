use super::*;
use std::collections::BTreeMap;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

struct Avatars(Vec<(&'static str, u16, Vec<u8>)>, Mutex<Vec<String>>);

struct Bytes(Vec<u8>);

thread_local! {
    /// Chunks the bodies on this test's thread handed out.
    static CHUNKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl crate::download::Body for Bytes {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        if self.0.is_empty() {
            return Ok(None);
        }
        CHUNKS.with(|chunks| chunks.set(chunks.get() + 1));
        let rest = self.0.split_off(self.0.len().min(64 * 1024));
        Ok(Some(std::mem::replace(&mut self.0, rest)))
    }
}

impl HttpClient for Avatars {
    type Body = Bytes;

    async fn get(
        &self,
        url: &str,
        _headers: &[(String, String)],
        _stall: Option<Duration>,
    ) -> Result<Reply<Bytes>, TransportError> {
        locked(&self.1).push(url.to_owned());
        let (status, body) = self
            .0
            .iter()
            .find(|(prefix, _, _)| url == *prefix)
            .map(|(_, status, body)| (*status, body.clone()))
            .unwrap_or((404, b"{}".to_vec()));
        Ok(Reply {
            status,
            headers: BTreeMap::new(),
            body: Bytes(body),
        })
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

#[test]
fn an_organization_avatar_is_read_through_the_hub_and_then_its_picture() {
    let json = br#"{"avatarUrl":"https://cdn-avatars.huggingface.co/v1/production/uploads/q.png"}"#
        .to_vec();
    let hub = HuggingFace::new(Avatars(
        vec![
            (
                "https://huggingface.co/api/organizations/Qwen/avatar",
                200,
                json,
            ),
            (
                "https://cdn-avatars.huggingface.co/v1/production/uploads/q.png",
                200,
                PNG.to_vec(),
            ),
        ],
        Mutex::new(Vec::new()),
    ));
    assert_eq!(
        block_on(hub.org_avatar("Qwen")),
        Avatar::Image {
            bytes: PNG.to_vec(),
            kind: "png"
        }
    );
    assert_eq!(locked(&hub.client.1).len(), 2);
}

#[test]
fn a_user_is_tried_after_an_organization_and_a_name_that_is_not_one_is_never_asked() {
    let json = br#"{"avatarUrl":"https://cdn-avatars.huggingface.co/u.png"}"#.to_vec();
    let hub = HuggingFace::new(Avatars(
        vec![
            (
                "https://huggingface.co/api/users/bartowski/avatar",
                200,
                json,
            ),
            (
                "https://cdn-avatars.huggingface.co/u.png",
                200,
                b"<html>".to_vec(),
            ),
        ],
        Mutex::new(Vec::new()),
    ));
    assert_eq!(
        block_on(hub.org_avatar("bartowski")),
        Avatar::Missing,
        "a page is not a picture"
    );
    assert_eq!(block_on(hub.org_avatar("nobody")), Avatar::Missing);
    let asked = locked(&hub.client.1).len();
    for name in ["../api", "a/b", "", "my model"] {
        assert_eq!(block_on(hub.org_avatar(name)), Avatar::Missing);
    }
    assert_eq!(locked(&hub.client.1).len(), asked);
}

#[test]
fn a_picture_past_the_size_cap_is_not_read_to_its_end() {
    let json = br#"{"avatarUrl":"https://cdn-avatars.huggingface.co/big.png"}"#.to_vec();
    let mut big = PNG.to_vec();
    big.resize(4 * 1024 * 1024, 0);
    let hub = HuggingFace::new(Avatars(
        vec![
            (
                "https://huggingface.co/api/organizations/Big/avatar",
                200,
                json,
            ),
            ("https://cdn-avatars.huggingface.co/big.png", 200, big),
        ],
        Mutex::new(Vec::new()),
    ));
    assert_eq!(block_on(hub.org_avatar("Big")), Avatar::Missing);
    assert!(CHUNKS.with(std::cell::Cell::get) <= 1 + MAX_AVATAR_BYTES / (64 * 1024) + 1);
}

#[test]
fn a_failed_read_is_unknown_so_it_is_asked_again() {
    let hub = HuggingFace::new(Avatars(
        vec![(
            "https://huggingface.co/api/organizations/Qwen/avatar",
            503,
            Vec::new(),
        )],
        Mutex::new(Vec::new()),
    ));
    assert_eq!(block_on(hub.org_avatar("Qwen")), Avatar::Unknown);
}

fn file(path: &str, size: u64) -> RepoFile {
    RepoFile {
        path: path.to_owned(),
        size,
    }
}

#[test]
fn a_quant_is_read_from_the_name_then_the_folders() {
    assert_eq!(extract_quant("m-Q4_K_M-00001-of-00002.gguf"), "Q4_K_M");
    assert_eq!(extract_quant("IQ2_XS/Flash.gguf"), "IQ2_XS");
    assert_eq!(extract_quant("plain.gguf"), "");
}

#[test]
fn a_projector_is_never_a_model_file() {
    assert!(!is_model_file("mmproj-F16.gguf"));
    assert!(!is_model_file("MTP/mtp-x-Q8_0.gguf"));
    assert!(is_projector_file("sub/mmproj-F16.gguf"));
}

#[test]
fn half_precision_projectors_come_first() {
    let picked = pick_projector(&[file("mmproj-F32.gguf", 40), file("mmproj-F16.gguf", 20)]);
    assert_eq!(
        picked.map(|found| found.path),
        Some("mmproj-F16.gguf".to_owned())
    );
}

#[test]
fn an_unsloth_dynamic_tag_finds_its_ud_file() {
    let files = [
        file("Qwen3.8-27B-Q3_K_M.gguf", 13),
        file("Qwen3.8-27B-UD-Q3_K_XL.gguf", 14),
        file("UD-Q4_K_XL/Big-UD-Q4_K_XL-00001-of-00002.gguf", 30),
        file("UD-Q4_K_XL/Big-UD-Q4_K_XL-00002-of-00002.gguf", 12),
    ];
    let whole = match_files_for_tag(&files, "UD-Q3_K_XL").map(|found| found.primary.path);
    assert_eq!(whole.as_deref(), Some("Qwen3.8-27B-UD-Q3_K_XL.gguf"));
    assert_eq!(
        match_files_for_tag(&files, "UD-Q4_K_XL").map(|found| found.bytes),
        Some(42)
    );
    assert_eq!(match_files_for_tag(&files, "UD-Q3_K_M"), None);
}

#[test]
fn a_shard_group_is_summed_and_a_lone_file_is_taken_as_is() {
    let parts = match_files_for_tag(
        &[
            file("big-Q4_K_M-00002-of-00002.gguf", 12),
            file("big-Q4_K_M-00001-of-00002.gguf", 30),
        ],
        "Q4_K_M",
    );
    assert_eq!(parts.map(|found| found.bytes), Some(42));
    assert_eq!(
        match_files_for_tag(&[file("a-PQ2_0.gguf", 5)], "Q2_0"),
        None
    );
}

#[test]
fn the_fallback_quants_stand_in_for_a_repo_with_no_siblings() {
    assert_eq!(
        extract_available_sizes(&NULL_VALUE),
        vec!["Q4_K_M", "Q5_K_M", "Q8_0"]
    );
}

#[test]
fn parameters_round_ties_up_like_to_fixed() {
    assert_eq!(format_parameters("acme/Odd-GGUF", 2_250_000_000.0), "2.3B");
    assert_eq!(format_parameters("acme/Named-7B-GGUF", 0.0), "7B");
}

#[test]
fn js_trim_keeps_next_line_out_of_the_trim() {
    assert_eq!(draggy_js::trim("\u{FEFF} hi \u{A0}"), "hi");
    assert_eq!(draggy_js::trim("\u{85}x"), "\u{85}x");
}

#[test]
fn query_escaping_matches_encode_uri_component() {
    assert_eq!(draggy_js::encode_uri_component("qwen 2.5"), "qwen%202.5");
    assert_eq!(draggy_js::encode_uri_component("a&b"), "a%26b");
}

#[test]
fn a_template_that_takes_an_effort_or_writes_mistrals_tags_can_think() {
    let context = super::Context {
        repo: "org/model",
        author: "org",
        base: "",
        task: "text-generation",
        tags: &[],
        kind: None,
    };
    let thinks =
        |template| detect_capabilities(&context, template).contains(&"thinking".to_owned());
    assert!(thinks("{{ reasoning_effort }}"));
    assert!(thinks("[THINK]{{ thinking }}[/THINK]"));
    assert!(!thinks("{{ messages }}"));
}
