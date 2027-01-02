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

/// Answers one visitor with `start` and then with `more` again and again, `gap` apart, until the visitor leaves.
async fn never_ending_reply(start: &str, more: &'static [u8], gap: Duration) -> Reply<ReqwestBody> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/", listener.local_addr().expect("address"));
    let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{start}");
    tokio::spawn(async move {
        let (mut visitor, _) = listener.accept().await.expect("visitor");
        let _ = visitor.read(&mut [0; 4096]).await;
        let mut sent = visitor.write_all(head.as_bytes()).await;
        while sent.is_ok() {
            tokio::time::sleep(gap).await;
            sent = visitor.write_all(more).await;
        }
    });
    ReqwestClient::new()
        .expect("client")
        .get(&url, &[], None)
        .await
        .expect("reply")
}

/// Far longer than reading up to a limit takes, so a read that ends sooner ended because of its size.
const AMPLE: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(300);
const DRIP: Duration = Duration::from_millis(20);

/// The answer of `read`, or a failed test when it is still reading long after `SHORT`.
async fn ends<T>(read: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), read)
        .await
        .expect("the read never ends")
}

#[tokio::test]
async fn a_page_that_never_ends_is_read_up_to_the_limit() {
    let mut reply = never_ending_reply("<link rel=icon>", &[b'x'; 8192], Duration::ZERO).await;

    let start = ends(read_start_by(
        &mut reply.body,
        100_000,
        Instant::now() + AMPLE,
    ))
    .await;

    assert_eq!(start.len(), 100_000);
    assert!(start.starts_with(b"<link rel=icon>"));
}

#[tokio::test]
async fn a_page_that_drips_on_gives_what_arrived_in_time() {
    let mut reply = never_ending_reply("<link rel=icon>", b"x", DRIP).await;

    let start = ends(read_start_by(
        &mut reply.body,
        100_000,
        Instant::now() + SHORT,
    ))
    .await;

    assert!(start.starts_with(b"<link rel=icon>"));
    assert!(start.len() < 1000, "{} bytes", start.len());
}

#[tokio::test]
async fn an_icon_that_never_ends_is_given_up_on() {
    let mut endless = never_ending_reply("GIF89a", &[b'x'; 8192], Duration::ZERO).await;
    let too_long = ends(read_whole_by(
        &mut endless.body,
        100_000,
        Instant::now() + AMPLE,
    ))
    .await;
    assert_eq!(too_long, None);

    let mut dripping = never_ending_reply("GIF89a", b"x", DRIP).await;
    let too_slow = ends(read_whole_by(
        &mut dripping.body,
        100_000,
        Instant::now() + SHORT,
    ))
    .await;
    assert_eq!(too_slow, None);
}
