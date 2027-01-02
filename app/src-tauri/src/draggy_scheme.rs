//! The `draggy` scheme: created pictures, site icons and cached model files for the renderer. Ports Electron's
//! `protocol.handle("draggy")` (main.cjs serveCachedModelFile, imageIpc.cjs, favicon.cjs, modelCache.cjs).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draggy_models::download::{
    Body, HttpClient, Reply, ReqwestBody, ReqwestClient, read_start_by, read_whole_by,
};
use regex::Regex;
use tauri::http::{Response, header};
use tauri::{AppHandle, Manager, UriSchemeResponder, Url};
use tokio::time::{Instant, timeout_at};

use crate::AppState;
use crate::engines::sd::created_mime;
use crate::ipc::files::created_dir;

const MODEL_ORIGIN: &str = "https://huggingface.co";
/// What a site gets to send its icon, or the page that names one, from the first connection to the last byte.
const ICON_TIMEOUT: Duration = Duration::from_secs(5);
/// A model download that sends nothing for this long is given up on.
const MODEL_STALL: Duration = Duration::from_secs(30);
const MAX_ICON_BYTES: usize = 256 * 1024;
const ICON_PAGE_CHARS: usize = 60_000;
/// Room for that many characters at their longest, four bytes each. The rest of a page is never read.
const ICON_PAGE_BYTES: usize = 4 * ICON_PAGE_CHARS;
const ICON_CACHE_SECONDS: u32 = 604_800;
const REDIRECT_LIMIT: usize = 20;
/// Hosts whose icons come from another name, as Electron's HOST_ALIASES.
const HOST_ALIASES: &[(&str, &str)] = &[("spotify.com", "open.spotify.com")];

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Favicon(String),
    Images(String),
    Media(String),
    Models(String),
    Video(String),
    Unknown,
}

/// Answers one `draggy://` request. The work runs off the webview thread: a model may be downloaded first.
pub fn handle(
    app: AppHandle,
    uri: String,
    range: Option<String>,
    origin: Option<String>,
    responder: UriSchemeResponder,
) {
    tauri::async_runtime::spawn(async move {
        let response = match route(&uri) {
            Route::Video(hash) => video(&app, &hash, range).await,
            Route::Media(name) => media(name, range).await,
            _ => serve(&app, &uri).await,
        };
        responder.respond(with_cors_origin(response, origin.as_deref()));
    });
}

async fn serve(app: &AppHandle, uri: &str) -> Response<Vec<u8>> {
    let data = app.state::<AppState>().storage.data_dir().to_path_buf();
    match route(uri) {
        Route::Images(name) => serve_created(&created_dir(&data), &name),
        Route::Favicon(host) => favicon(app, &data.join("favicon-cache"), &host).await,
        Route::Models(relative) if uri.ends_with("?stored") => {
            stored(&data.join("model-cache"), &relative)
        }
        Route::Models(folder) if uri.ends_with("?arrived") => text(
            200,
            &arrivals_in(&folder)
                .iter()
                .map(|one| one.bytes.load(Ordering::Relaxed))
                .sum::<u64>()
                .to_string(),
        ),
        Route::Models(folder) if uri.ends_with("?stop") => {
            for one in arrivals_in(&folder) {
                one.stopped.store(true, Ordering::Relaxed);
            }
            text(200, "")
        }
        Route::Models(relative) => model(app, &data.join("model-cache"), &relative).await,
        Route::Media(_) | Route::Video(_) | Route::Unknown => text(404, "Not found"),
    }
}

/// The host picks the kind on draggy://<kind>/; WebView2 asks http://draggy.localhost/<kind>/, which Tauri hands over as draggy://localhost/<kind>/.
fn route(uri: &str) -> Route {
    let Some((_, rest)) = uri.split_once("://") else {
        return Route::Unknown;
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (kind, tail) = if host.eq_ignore_ascii_case("draggy.localhost")
        || host.eq_ignore_ascii_case("localhost")
    {
        path.split_once('/').unwrap_or((path, ""))
    } else {
        (host, path)
    };
    let Some(name) = percent_decode(tail).map(|decoded| decoded.trim_start_matches('/').to_owned())
    else {
        return Route::Unknown;
    };
    match kind {
        "favicon" => Route::Favicon(name),
        "images" => Route::Images(name),
        "media" => Route::Media(name),
        "models" => Route::Models(name),
        "video" => Route::Video(name),
        _ => Route::Unknown,
    }
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A picture the chat made, from the created-files folder: a bare name of an allowed type, nothing else.
fn serve_created(dir: &Path, name: &str) -> Response<Vec<u8>> {
    let Some(content_type) = created_mime(name) else {
        return text(400, "Bad request");
    };
    // One plain component only: "C:x.png" would join as a drive-relative path outside the folder.
    let mut parts = Path::new(name).components();
    let bare = matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
    if !bare || name.contains(['/', '\\', ':']) {
        return text(400, "Bad request");
    }
    let target = dir.join(name);
    if !target.is_file() {
        return text(404, "Not found");
    }
    match fs::read(&target) {
        Ok(bytes) => respond(200, content_type, bytes),
        Err(_) => text(500, "Read failed"),
    }
}

/// The cached path for a model file, lexically resolved; None when it would leave the cache folder.
fn cached_path(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut kept: Vec<&str> = Vec::new();
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(name) => kept.push(name.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                kept.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if kept.is_empty() {
        return None;
    }
    Some(
        kept.iter()
            .fold(root.to_path_buf(), |path, part| path.join(part)),
    )
}

/// Whether a model file is cached, so the renderer can ask before a download starts.
fn stored(root: &Path, relative: &str) -> Response<Vec<u8>> {
    match cached_path(root, relative) {
        Some(target) if target.is_file() => text(200, ""),
        _ => text(404, "Not found"),
    }
}

/// A model file on its way here. The page gets it in one piece at the end, so it asks here how far it is.
#[derive(Default)]
struct Arrival {
    bytes: AtomicU64,
    stopped: AtomicBool,
}

/// The latest download of each model file since the app started.
static ARRIVALS: Mutex<BTreeMap<String, Arc<Arrival>>> = Mutex::new(BTreeMap::new());

fn arrivals_in(folder: &str) -> Vec<Arc<Arrival>> {
    let arrivals = ARRIVALS.lock().unwrap_or_else(PoisonError::into_inner);
    arrivals
        .iter()
        .filter(|(file, _)| Path::new(file).starts_with(folder))
        .map(|(_, arrival)| Arc::clone(arrival))
        .collect()
}

/// A whole model file. None when it broke off or was stopped.
async fn receive<B: Body>(body: &mut B, arrival: &Arrival) -> Option<Vec<u8>> {
    let mut whole = Vec::new();
    while !arrival.stopped.load(Ordering::Relaxed) {
        let Some(chunk) = body.next_chunk().await.ok()? else {
            return Some(whole);
        };
        whole.extend_from_slice(&chunk);
        arrival.bytes.store(whole.len() as u64, Ordering::Relaxed);
    }
    None
}

async fn model(app: &AppHandle, root: &Path, relative: &str) -> Response<Vec<u8>> {
    let Some(target) = cached_path(root, relative) else {
        return text(400, "Bad request");
    };
    if target.exists() {
        return match fs::read(&target) {
            Ok(bytes) => model_response(relative, bytes),
            Err(_) => text(500, "Read failed"),
        };
    }
    let Some(client) = client() else {
        return text(502, "Upstream unreachable");
    };
    let arrival = Arc::new(Arrival::default());
    ARRIVALS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(relative.to_owned(), Arc::clone(&arrival));
    let Some(mut reply) = fetch(
        app,
        client,
        &format!("{MODEL_ORIGIN}/{relative}"),
        Some(MODEL_STALL),
    )
    .await
    else {
        return text(502, "Upstream unreachable");
    };
    if !(200..300).contains(&reply.status) {
        return text(reply.status, "Fetch refused");
    }
    let Some(bytes) = receive(&mut reply.body, &arrival).await else {
        return text(502, "Download failed");
    };
    store(&target, &bytes);
    model_response(relative, bytes)
}

/// Writes beside the final name and renames once whole, so a cut download never reads as cached. Best effort.
fn store(target: &Path, bytes: &[u8]) {
    let Some(parent) = target.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let partial = PathBuf::from(format!(
        "{}.{}-{nanos}.part",
        target.display(),
        std::process::id()
    ));
    if fs::write(&partial, bytes).is_ok() && fs::rename(&partial, target).is_err() {
        let _ = fs::remove_file(&partial);
    }
}

fn model_response(relative: &str, bytes: Vec<u8>) -> Response<Vec<u8>> {
    let content_type = match Path::new(relative).extension().and_then(|ext| ext.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("json") => "application/json",
        Some(ext) if ext.eq_ignore_ascii_case("txt") => "text/plain",
        _ => "application/octet-stream",
    };
    respond(200, content_type, bytes)
}

async fn favicon(app: &AppHandle, cache_dir: &Path, hostname: &str) -> Response<Vec<u8>> {
    if !is_valid_hostname(hostname) {
        return text(400, "Bad request");
    }
    let host = HOST_ALIASES
        .iter()
        .find(|(from, _)| *from == hostname)
        .map_or(hostname, |(_, to)| to);
    let cached = cache_dir.join(format!("{host}.icon"));
    // A miss is kept for a day only: a site that was down or slow gets asked again.
    let known = fs::read(&cached)
        .ok()
        .filter(|bytes| !bytes.is_empty() || !miss_expired(&cached));
    let bytes = match known {
        Some(known) => (!known.is_empty()).then_some(known),
        None => {
            let fetched = fetch_icon(app, host).await;
            let _ = fs::create_dir_all(cache_dir);
            let _ = fs::write(&cached, fetched.as_deref().unwrap_or_default());
            fetched
        }
    };
    match bytes {
        Some(bytes) => {
            let content_type = sniff_image_type(&bytes).unwrap_or("image/x-icon");
            let builder = Response::builder()
                .status(200)
                .header(header::CONTENT_TYPE, content_type)
                .header(
                    header::CACHE_CONTROL,
                    format!("max-age={ICON_CACHE_SECONDS}"),
                );
            with_common(builder, bytes)
        }
        // 204 keeps a site without an icon out of the console as a failed request.
        None => respond(204, "text/plain; charset=utf-8", Vec::new()),
    }
}

const MISS_SECONDS: u64 = 86_400;

fn miss_expired(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_none_or(|age| age.as_secs() > MISS_SECONDS)
}

/// The names to ask for an icon: the host, its www twin, then each parent domain down to two labels.
fn icon_hosts(host: &str) -> Vec<String> {
    let bare = host.strip_prefix("www.").unwrap_or(host);
    let mut hosts = vec![host.to_owned()];
    hosts.push(if bare == host {
        format!("www.{bare}")
    } else {
        bare.to_owned()
    });
    let labels: Vec<&str> = bare.split('.').collect();
    for start in 1..labels.len().saturating_sub(1) {
        hosts.push(labels[start..].join("."));
    }
    hosts
}

/// The icon a host declares, asked of the site itself; a subdomain without one falls back to its parent's.
async fn fetch_icon(app: &AppHandle, host: &str) -> Option<Vec<u8>> {
    for name in icon_hosts(host) {
        if let Some(bytes) = fetch_host_icon(app, &name).await {
            return Some(bytes);
        }
    }
    None
}

/// /favicon.ico first, then the page's own link tags.
async fn fetch_host_icon(app: &AppHandle, host: &str) -> Option<Vec<u8>> {
    let origin = format!("https://{host}");
    if let Some(bytes) = icon_at(app, &format!("{origin}/favicon.ico")).await {
        return Some(bytes);
    }
    for url in declared_icon_urls(app, &origin).await {
        if let Some(bytes) = icon_at(app, &url).await {
            return Some(bytes);
        }
    }
    None
}

async fn icon_at(app: &AppHandle, url: &str) -> Option<Vec<u8>> {
    let deadline = Instant::now() + ICON_TIMEOUT;
    let mut reply = icon_reply(app, url, deadline).await?;
    let bytes = read_whole_by(&mut reply.body, MAX_ICON_BYTES, deadline).await?;
    sniff_image_type(&bytes).map(|_| bytes)
}

/// A good answer to an icon request, or None once `deadline` has passed, however many redirects it took.
async fn icon_reply(app: &AppHandle, url: &str, deadline: Instant) -> Option<Reply<ReqwestBody>> {
    let answer = fetch(app, icon_client()?, url, None);
    let reply = timeout_at(deadline, answer).await.ok()??;
    (200..300).contains(&reply.status).then_some(reply)
}

async fn declared_icon_urls(app: &AppHandle, origin: &str) -> Vec<String> {
    let deadline = Instant::now() + ICON_TIMEOUT;
    let Some(mut reply) = icon_reply(app, origin, deadline).await else {
        return Vec::new();
    };
    let bytes = read_start_by(&mut reply.body, ICON_PAGE_BYTES, deadline).await;
    let page: String = String::from_utf8_lossy(&bytes)
        .chars()
        .take(ICON_PAGE_CHARS)
        .collect();
    let Ok(base) = Url::parse(origin) else {
        return Vec::new();
    };
    let mut urls = Vec::new();
    for tag in link_icon_re().find_iter(&page) {
        let Some(mut href) = href_of(tag.as_str()) else {
            continue;
        };
        // A bare value swallows the slash of a self-closing tag; no icon path ends in one.
        if href.ends_with('/') {
            href.pop();
        }
        if href.is_empty() {
            continue;
        }
        if let Ok(joined) = base.join(&href) {
            urls.push(joined.to_string());
        }
        if urls.len() >= 3 {
            break;
        }
    }
    urls
}

fn href_of(tag: &str) -> Option<String> {
    let caps = href_re().captures(tag)?;
    caps.get(1)
        .or(caps.get(2))
        .or(caps.get(3))
        .map(|value| value.as_str().to_owned())
}

fn link_icon_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)<link\b[^>]*\brel\s*=\s*(?:"[^"]*\bicon\b[^"]*"|'[^']*\bicon\b[^']*'|[^\s"'>]*icon[^\s>]*)[^>]*>"#)
            .expect("the icon link pattern is valid")
    })
}

fn href_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\bhref\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
            .expect("the href pattern is valid")
    })
}

fn hostname_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^[a-z0-9][a-z0-9.-]{0,253}$").expect("the hostname pattern is valid")
    })
}

fn is_valid_hostname(hostname: &str) -> bool {
    hostname_re().is_match(hostname) && !hostname.contains("..")
}

/// The format of an image, sniffed from its bytes rather than trusted, so an HTML error page is never an icon.
fn sniff_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 4 {
        return None;
    }
    if bytes[0] == 0x89 && bytes[1] == 0x50 {
        return Some("image/png");
    }
    if bytes[0] == 0x47 && bytes[1] == 0x49 {
        return Some("image/gif");
    }
    if bytes[0] == 0xff && bytes[1] == 0xd8 {
        return Some("image/jpeg");
    }
    if bytes[..3] == [0x00, 0x00, 0x01] {
        return Some("image/x-icon");
    }
    if bytes[..3] == [0x52, 0x49, 0x46] {
        return Some("image/webp");
    }
    let head = &bytes[..bytes.len().min(300)];
    head.windows(4)
        .any(|window| window == b"<svg")
        .then_some("image/svg+xml")
}

/// One GET that follows redirects by hand, so every hop passes the URL policy. None on refusal or no answer.
async fn fetch(
    app: &AppHandle,
    client: &ReqwestClient,
    first: &str,
    stall: Option<Duration>,
) -> Option<Reply<ReqwestBody>> {
    let mut url = first.to_owned();
    for _ in 0..=REDIRECT_LIMIT {
        if !allowed(app, &url) {
            return None;
        }
        let reply = client.get(&url, &[], stall).await.ok()?;
        if !(300..400).contains(&reply.status) {
            return Some(reply);
        }
        let Some(location) = reply.header("location").map(str::to_owned) else {
            return Some(reply);
        };
        url = Url::parse(&url).ok()?.join(&location).ok()?.to_string();
    }
    None
}

fn allowed(app: &AppHandle, url: &str) -> bool {
    let state = app.state::<AppState>();
    let mut policy = state
        .engines
        .policy
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    policy.is_fetchable_url(url, false)
}

fn client() -> Option<&'static ReqwestClient> {
    static CLIENT: OnceLock<Option<ReqwestClient>> = OnceLock::new();
    CLIENT.get_or_init(|| ReqwestClient::new().ok()).as_ref()
}

/// Any page names the hosts and links icons come from, so this client never connects to this machine or its network.
fn icon_client() -> Option<&'static ReqwestClient> {
    static CLIENT: OnceLock<Option<ReqwestClient>> = OnceLock::new();
    CLIENT.get_or_init(|| ReqwestClient::public().ok()).as_ref()
}

/// The origins the app's own pages load from: the packaged webview on each platform, and the dev server in debug builds.
fn allowed_origin(origin: &str) -> bool {
    const PACKAGED: [&str; 3] = [
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ];
    #[cfg(debug_assertions)]
    const DEV: [&str; 2] = ["http://127.0.0.1:5173", "http://localhost:5173"];
    #[cfg(not(debug_assertions))]
    const DEV: [&str; 0] = [];
    PACKAGED.contains(&origin) || DEV.contains(&origin)
}

/// Lets a cross-origin read through for the app's own origins only; any other page gets no CORS grant.
fn with_cors_origin(mut response: Response<Vec<u8>>, origin: Option<&str>) -> Response<Vec<u8>> {
    if let Some(origin) = origin.filter(|origin| allowed_origin(origin))
        && let Ok(value) = tauri::http::HeaderValue::from_str(origin)
    {
        response
            .headers_mut()
            .insert("Access-Control-Allow-Origin", value);
    }
    response.headers_mut().append(
        header::VARY,
        tauri::http::HeaderValue::from_static("Origin"),
    );
    response
}

/// A whole answer with the headers every one carries, as Electron's RESOURCE_HEADERS.
fn respond(status: u16, content_type: &str, bytes: Vec<u8>) -> Response<Vec<u8>> {
    let builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type);
    with_common(builder, bytes)
}

fn with_common(builder: tauri::http::response::Builder, bytes: Vec<u8>) -> Response<Vec<u8>> {
    builder
        .header(header::CONTENT_LENGTH, bytes.len())
        .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
        .header("Access-Control-Allow-Headers", "*")
        .header("Cross-Origin-Resource-Policy", "cross-origin")
        .header("Cross-Origin-Embedder-Policy", "credentialless")
        // A file is only ever what its type says, so none runs as a script.
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(bytes)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// Longest piece of a video one answer carries, so seeking a long file never reads it whole.
const VIDEO_CHUNK: u64 = 4 * 1024 * 1024;

/// The byte span a `Range: bytes=a-b` header asks for, clamped to the file and to one chunk.
fn byte_range(header: Option<&str>, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let Some(spec) = header.and_then(|value| value.trim().strip_prefix("bytes=")) else {
        return Some((0, (size - 1).min(VIDEO_CHUNK - 1)));
    };
    let (from, to) = spec.split(',').next()?.split_once('-')?;
    let (start, end) = match (from.trim(), to.trim()) {
        ("", suffix) => {
            let count = suffix.parse::<u64>().ok()?.min(size);
            (size - count, size - 1)
        }
        (from, "") => (from.parse().ok()?, size - 1),
        (from, to) => (from.parse().ok()?, to.parse::<u64>().ok()?.min(size - 1)),
    };
    (start <= end && start < size).then(|| (start, end.min(start + VIDEO_CHUNK - 1)))
}

/// What a stored file is by its first bytes. A sound served as a video does not play everywhere.
fn stored_type(head: &[u8]) -> &'static str {
    let at = |from: usize, mark: &[u8]| head.get(from..).is_some_and(|rest| rest.starts_with(mark));
    if at(0, b"OggS") {
        return "audio/ogg";
    }
    if at(0, b"fLaC") {
        return "audio/flac";
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return "audio/wav";
    }
    if at(4, b"ftypM4A") {
        return "audio/mp4";
    }
    match head {
        [b'I', b'D', b'3', ..] => "audio/mpeg",
        [0xff, second, ..] if second & 0xf6 == 0xf0 => "audio/aac",
        [0xff, second, ..] if second & 0xe0 == 0xe0 => "audio/mpeg",
        _ => "video/mp4",
    }
}

/// A stored video or sound, served in ranges so the player can seek. Only a hash the store knows is ever opened.
async fn video(app: &AppHandle, hash: &str, range: Option<String>) -> Response<Vec<u8>> {
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return text(404, "Not found");
    };
    let key = hash.to_owned();
    answer_with(move || {
        let path = storage.video_path(&key).ok().flatten()?;
        let mut head = Vec::new();
        let file = fs::File::open(&path).ok()?;
        file.take(12).read_to_end(&mut head).ok()?;
        piece(&path, stored_type(&head), range.as_deref())
    })
    .await
}

/// The largest picture served, since an `<img>` takes the whole of it at once.
const MAX_PICTURE_BYTES: u64 = 100 * 1024 * 1024;

/// A file the page opened. Its place is checked again for every piece, so one that is moved or blocked stops there.
async fn media(name: String, range: Option<String>) -> Response<Vec<u8>> {
    answer_with(move || {
        let file = crate::ipc::media::opened(&name)?;
        if !file.mime.starts_with("image/") {
            return piece(&file.path, file.mime, range.as_deref());
        }
        let bytes = (file.bytes <= MAX_PICTURE_BYTES).then(|| fs::read(&file.path).ok())??;
        let mut response = respond(200, file.mime, bytes);
        // An SVG may hold scripts and addresses. In an <img> neither works, and with this nowhere else either.
        // Pictures and fonts it carries inside itself are allowed.
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            tauri::http::HeaderValue::from_static(
                "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:",
            ),
        );
        Some(response)
    })
    .await
}

async fn answer_with(
    work: impl FnOnce() -> Option<Response<Vec<u8>>> + Send + 'static,
) -> Response<Vec<u8>> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| text(404, "Not found"))
}

/// The part of a file a player asked for.
fn piece(path: &Path, mime: &str, range: Option<&str>) -> Option<Response<Vec<u8>>> {
    use std::io::{Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let Some((start, end)) = byte_range(range, size) else {
        return Some(piece_response(mime, 416, size, 0, Vec::new()));
    };
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(end - start + 1).read_to_end(&mut bytes).ok()?;
    Some(piece_response(mime, 206, size, start, bytes))
}

fn piece_response(
    mime: &str,
    status: u16,
    size: u64,
    start: u64,
    bytes: Vec<u8>,
) -> Response<Vec<u8>> {
    let content_range = if status == 416 {
        format!("bytes */{size}")
    } else {
        format!("bytes {start}-{}/{size}", start + bytes.len() as u64 - 1)
    };
    let builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, content_range)
        // The page reads the size from Content-Range when it copies a file WebKitGTK's player cannot open.
        .header("Access-Control-Expose-Headers", "Content-Range");
    with_common(builder, bytes)
}

fn text(status: u16, body: &str) -> Response<Vec<u8>> {
    respond(
        status,
        "text/plain; charset=utf-8",
        body.as_bytes().to_vec(),
    )
}

#[cfg(test)]
mod tests {
    use draggy_models::download::TransportError;

    use super::*;

    #[test]
    fn icon_hosts_try_www_and_parents() {
        assert_eq!(
            icon_hosts("kaitchup.substack.com"),
            [
                "kaitchup.substack.com",
                "www.kaitchup.substack.com",
                "substack.com"
            ]
        );
        assert_eq!(
            icon_hosts("www.reddit.com"),
            ["www.reddit.com", "reddit.com"]
        );
        assert_eq!(icon_hosts("github.com"), ["github.com", "www.github.com"]);
    }

    #[test]
    fn the_host_picks_the_kind_in_both_address_forms() {
        assert_eq!(
            route("draggy://images/a%20b.png"),
            Route::Images("a b.png".into())
        );
        assert_eq!(
            route("http://draggy.localhost/favicon/example.com"),
            Route::Favicon("example.com".into())
        );
        assert_eq!(
            route("draggy://localhost/favicon/example.com"),
            Route::Favicon("example.com".into())
        );
        assert_eq!(
            route("draggy://models/onnx/model.onnx?x=1"),
            Route::Models("onnx/model.onnx".into())
        );
    }

    #[test]
    fn an_opened_file_is_named_by_its_address_alone() {
        assert_eq!(route("draggy://media/0af1"), Route::Media("0af1".into()));
        assert_eq!(
            route("http://draggy.localhost/media/0af1"),
            Route::Media("0af1".into())
        );
    }

    #[test]
    fn a_sound_is_served_in_the_part_asked_for_and_under_its_own_type() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.mp3");
        fs::write(&path, "0123456789").unwrap();
        let part = piece(&path, "audio/mpeg", Some("bytes=2-4")).unwrap();
        assert_eq!(
            (part.status().as_u16(), part.body().as_slice()),
            (206, &b"234"[..])
        );
        assert_eq!(part.headers()[header::CONTENT_TYPE], "audio/mpeg");
        assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(
            piece(&path, "audio/mpeg", Some("bytes=10-"))
                .unwrap()
                .status(),
            416
        );
        assert!(piece(&dir.path().join("gone.mp3"), "audio/mpeg", None).is_none());
    }

    #[test]
    fn an_unknown_host_is_not_found() {
        assert_eq!(route("draggy://nowhere/a.png"), Route::Unknown);
        assert_eq!(
            route("http://draggy.localhost/video/abc"),
            Route::Video("abc".into())
        );
        assert_eq!(text(404, "Not found").status(), 404);
    }

    /// A download that somebody stops when its second piece is there.
    struct Stopped<'a>(u8, &'a Arrival);

    impl Body for Stopped<'_> {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
            self.0 += 1;
            self.1.stopped.store(self.0 == 2, Ordering::Relaxed);
            assert!(self.0 < 3, "nothing is read after the stop");
            Ok(Some(vec![0; 10]))
        }
    }

    #[tokio::test]
    async fn a_stopped_model_is_read_no_further() {
        let arrival = Arrival::default();
        assert!(receive(&mut Stopped(0, &arrival), &arrival).await.is_none());
        assert_eq!(arrival.bytes.load(Ordering::Relaxed), 20);
    }

    #[test]
    fn path_traversal_is_refused_for_models() {
        let root = Path::new("/cache");
        assert_eq!(cached_path(root, "../secret.json"), None);
        assert_eq!(cached_path(root, "a/../../secret.json"), None);
        assert_eq!(cached_path(root, ""), None);
        assert_eq!(cached_path(root, "a/../b.json"), Some(root.join("b.json")));
    }

    #[test]
    fn a_model_file_counts_as_stored_only_once_cached() {
        let dir = tempfile::tempdir().expect("a temp folder");
        assert_eq!(stored(dir.path(), "onnx/model.onnx").status(), 404);
        fs::create_dir_all(dir.path().join("onnx")).expect("a folder");
        fs::write(dir.path().join("onnx/model.onnx"), b"weights").expect("a file");
        assert_eq!(stored(dir.path(), "onnx/model.onnx").status(), 200);
        assert_eq!(stored(dir.path(), "onnx").status(), 404);
    }

    #[test]
    fn a_bare_picture_of_an_allowed_type_is_served() {
        let dir = tempfile::tempdir().expect("a temp folder");
        fs::write(dir.path().join("fox.png"), b"\x89PNG-bytes").expect("write");
        let served = serve_created(dir.path(), "fox.png");
        assert_eq!(served.status(), 200);
        assert_eq!(served.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(served.body().as_slice(), b"\x89PNG-bytes");
        assert_eq!(serve_created(dir.path(), "../fox.png").status(), 400);
        assert_eq!(serve_created(dir.path(), "C:fox.png").status(), 400);
        assert_eq!(serve_created(dir.path(), "notes.txt").status(), 400);
        assert_eq!(serve_created(dir.path(), "missing.png").status(), 404);
    }

    #[test]
    fn a_cached_model_is_served_whole_even_for_a_range_request() {
        // Electron never answered ranges, so the renderer reads the whole file from this host.
        let dir = tempfile::tempdir().expect("a temp folder");
        let file = cached_path(dir.path(), "tokenizer.json").expect("a path");
        fs::write(&file, b"{\"a\":1}").expect("write");
        let served = model_response("tokenizer.json", fs::read(&file).expect("read"));
        assert_eq!(served.status(), 200);
        assert_eq!(served.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(served.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(served.body().as_slice(), b"{\"a\":1}");
    }

    #[test]
    fn icons_are_sniffed_and_hostnames_checked() {
        assert_eq!(sniff_image_type(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(sniff_image_type(b"<html>"), None);
        assert!(sniff_image_type(b"<svg xmlns").is_some());
        assert!(is_valid_hostname("example.com"));
        assert!(!is_valid_hostname("a..b"));
        assert!(!is_valid_hostname("-bad"));
    }

    #[test]
    fn icon_links_are_read_from_a_page() {
        let tag = r#"<link rel="shortcut icon" href="/static/i.png">"#;
        assert_eq!(href_of(tag).as_deref(), Some("/static/i.png"));
        assert!(link_icon_re().is_match(tag));
        assert!(!link_icon_re().is_match(r#"<link rel="stylesheet" href="/s.css">"#));
    }

    #[test]
    fn video_ranges_stay_inside_the_file_and_one_chunk() {
        assert_eq!(byte_range(None, 10), Some((0, 9)));
        assert_eq!(byte_range(Some("bytes=2-4"), 10), Some((2, 4)));
        assert_eq!(byte_range(Some("bytes=5-"), 10), Some((5, 9)));
        assert_eq!(byte_range(Some("bytes=-3"), 10), Some((7, 9)));
        assert_eq!(byte_range(Some("bytes=4-99"), 10), Some((4, 9)));
        assert_eq!(byte_range(Some("bytes=10-"), 10), None);
        assert_eq!(byte_range(Some("bytes=0-"), 0), None);
        let big = 100 * VIDEO_CHUNK;
        assert_eq!(
            byte_range(Some("bytes=0-"), big),
            Some((0, VIDEO_CHUNK - 1))
        );
    }

    #[test]
    fn a_stored_sound_is_served_as_the_sound_it_is() {
        for (head, mime) in [
            (&b"OggS\0\x02\0\0"[..], "audio/ogg"),
            (b"fLaC\0\0\0\x22", "audio/flac"),
            (b"RIFF\x24\x08\0\0WAVE", "audio/wav"),
            (b"RIFF\x24\x08\0\0AVI ", "video/mp4"),
            (b"\0\0\0\x1cftypM4A ", "audio/mp4"),
            (b"\0\0\0\x1cftypisom", "video/mp4"),
            (b"ID3\x04\0", "audio/mpeg"),
            (b"\xff\xfb\x90\x64", "audio/mpeg"),
            (b"\xff\xf1\x50\x80", "audio/aac"),
            (b"", "video/mp4"),
        ] {
            assert_eq!(stored_type(head), mime, "{head:?}");
        }
    }

    #[test]
    fn a_video_range_names_its_span_and_the_size_to_the_page() {
        let header = |response: &Response<Vec<u8>>, name: &str| {
            response.headers()[name].to_str().unwrap().to_owned()
        };
        let part = piece_response("video/mp4", 206, 100, 10, vec![0; 5]);
        assert_eq!(part.status(), 206);
        assert_eq!(header(&part, "content-range"), "bytes 10-14/100");
        assert_eq!(header(&part, "content-length"), "5");
        assert_eq!(header(&part, "accept-ranges"), "bytes");
        assert_eq!(header(&part, "content-type"), "video/mp4");
        assert_eq!(
            header(&part, "access-control-expose-headers"),
            "Content-Range"
        );
        let past_end = piece_response("video/mp4", 416, 100, 0, Vec::new());
        assert_eq!(header(&past_end, "content-range"), "bytes */100");
    }

    #[test]
    fn cors_is_granted_to_the_app_origins_only() {
        let granted = |origin: Option<&str>| {
            with_cors_origin(respond(200, "text/plain", Vec::new()), origin)
                .headers()
                .get("Access-Control-Allow-Origin")
                .map(|value| value.to_str().unwrap().to_owned())
        };
        assert_eq!(
            granted(Some("tauri://localhost")).as_deref(),
            Some("tauri://localhost")
        );
        assert_eq!(
            granted(Some("http://tauri.localhost")).as_deref(),
            Some("http://tauri.localhost")
        );
        assert_eq!(granted(Some("https://evil.example")), None);
        assert_eq!(granted(None), None);
    }
}
