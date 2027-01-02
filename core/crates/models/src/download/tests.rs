use super::*;

/// On APFS the block size is 1 MiB beside 4 KiB fragments, which inflated the figure 256 times.
#[cfg(unix)]
#[test]
fn free_space_fits_inside_the_volume() {
    let dir = std::env::temp_dir();
    let stats = nix::sys::statvfs::statvfs(&dir).expect("statvfs");
    let blocks = widen(stats.blocks()).expect("blocks");
    let total = blocks.saturating_mul(widen(stats.fragment_size()).expect("fragment size"));

    let free = SystemEnv.free_bytes(&dir).expect("free bytes");

    assert!(free <= total, "{free} bytes free on a {total} byte volume");
}

#[test]
fn a_name_without_the_suffix_gets_it() {
    assert_eq!(safe_gguf_name("model", false), "model.gguf");
    assert_eq!(safe_gguf_name("dir/model.gguf", false), "model.gguf");
    assert_eq!(
        safe_gguf_name("model.safetensors", true),
        "model.safetensors"
    );
    assert_eq!(safe_gguf_name("MODEL.GGUF", false), "MODEL.GGUF.gguf");
}

#[test]
fn the_partial_sits_beside_the_final_name() {
    assert_eq!(
        temp_path(Path::new("/m/a.gguf")),
        PathBuf::from("/m/a.gguf.download")
    );
}

#[test]
fn content_range_totals_are_read_after_the_slash() {
    assert_eq!(
        content_range_total(Some("bytes 4000-9999/10000")),
        Some(10000)
    );
    assert_eq!(content_range_total(Some("bytes */10000")), None);
    assert_eq!(content_range_total(None), None);
}

#[test]
fn content_range_needs_no_anchor_and_no_space_after_bytes_is_refused() {
    assert_eq!(content_range_total(Some("foo bytes 1-2/30")), Some(30));
    assert_eq!(content_range_total(Some("bytes1-2/30")), None);
}

#[test]
fn progress_rounds_to_one_decimal_like_to_fixed() {
    assert_eq!(progress_percent(1, 3), 33.3);
    assert_eq!(progress_percent(0, 0), 0.0);
}

#[test]
fn a_repo_is_read_from_a_resolve_url_only() {
    assert_eq!(
        repo_of("https://huggingface.co/acme/Model-GGUF/resolve/main/model.gguf"),
        Some("acme/Model-GGUF".to_owned())
    );
    assert_eq!(repo_of("https://huggingface.co/acme/Model-GGUF"), None);
}

#[tokio::test]
async fn only_the_public_client_refuses_a_name_that_leads_to_this_machine() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let url = format!("http://localhost:{port}/favicon.ico");

    // The server never answers, so a client either connects or fails. A time limit could run out on a busy machine
    // before the client gets that far.
    let public = ReqwestClient::public().expect("client");
    tokio::select! {
        refused = public.get(&url, &[], None) => assert!(refused.is_err()),
        _ = listener.accept() => panic!("the public client connected"),
    }

    let client = ReqwestClient::new().expect("client");
    tokio::select! {
        ended = client.get(&url, &[], None) => panic!("the client did not connect: {ended:?}"),
        visitor = listener.accept() => assert!(visitor.is_ok()),
    }
}
