//! The filter lists behind both ad blockers. Each one is fetched and kept by itself, so an address that does not
//! answer costs its own list at most, and they are renewed while the blocker is in use.

use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use flate2::read::GzDecoder;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING};
use sha2::{Digest, Sha256};

use crate::pricing::refresh::write_atomic;

const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// Five times the largest list, so that no answer can fill the memory.
const MAX_BYTES: usize = 100_000_000;
/// A list is used for this long before it is fetched again.
const MAX_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// How often to look for lists that are due, which includes the ones that failed the last time.
const RECHECK: Duration = Duration::from_secs(60 * 60);
const FOLDER: &str = "adblock-lists";
const TOO_LARGE: &str = "a filter list is too large";

/// Electron's list set: uBlock Origin's defaults, AdGuard's, OISD, and the anti-adblock wall list.
const LIST_URLS: &[&str] = &[
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/easylist/easylist.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/peter-lowe/serverlist.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/badware.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2020.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2021.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2022.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2023.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2024.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters-2025.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/filters.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/quick-fixes.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/resource-abuse.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/unbreak.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/easylist/easyprivacy.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/privacy.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/easylist/easylist-cookie.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/annoyances-others.txt",
    "https://raw.githubusercontent.com/ghostery/adblocker/master/packages/adblocker/assets/ublock-origin/annoyances-cookies.txt",
    "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/filters/filter_2_Base/filter.txt",
    "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/filters/filter_3_Spyware/filter.txt",
    "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/filters/filter_11_Mobile/filter.txt",
    "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/filters/filter_14_Annoyances/filter.txt",
    "https://raw.githubusercontent.com/AdguardTeam/FiltersRegistry/master/filters/filter_17_TrackParam/filter.txt",
    "https://easylist-downloads.adblockplus.org/antiadblockfilters.txt",
    "https://small.oisd.nl/abp",
];

/// With fewer lists than this, a compiled copy made from all of them is still the better one.
const ENOUGH: usize = LIST_URLS.len() * 3 / 4;

/// How a blocker turns the lists into what it uses. The compiled copy in `cache` is what a start uses at once.
pub struct Compiler<T> {
    pub cache: &'static str,
    pub read: fn(&Path) -> Option<T>,
    /// Compiles the lists and saves the result to the path.
    pub build: fn(Vec<String>, &Path) -> Option<T>,
}

/// What a look for due lists brought.
struct Renewed<T> {
    /// None when what is in use is still the best there is.
    compiled: Option<T>,
    /// How many lists were asked for and did not come.
    failed: usize,
}

/// Hands over the compiled copy on disk, however old it is, and a new one each time newer lists came in.
pub async fn keep_fresh<T, Fut>(
    dir: PathBuf,
    compiler: Compiler<T>,
    wanted: impl Fn() -> bool,
    fetch: impl Fn(&'static str) -> Fut,
    ready: impl Fn(T),
    warn: impl Fn(String),
) where
    T: Send + 'static,
    Fut: Future<Output = Result<String, &'static str>>,
{
    let cache = dir.join(compiler.cache);
    let read = compiler.read;
    let cached = tokio::task::spawn_blocking(move || read(&cache))
        .await
        .ok()
        .flatten();
    let mut have = cached.is_some();
    if let Some(compiled) = cached {
        ready(compiled);
    }
    loop {
        // With the blocker off nothing is renewed, but there are lists to turn it on with.
        if wanted() || !have {
            match renew(&dir, &compiler, have, &fetch).await {
                Ok(renewed) => {
                    if renewed.failed > 0 {
                        warn(format!("{} lists could not be fetched", renewed.failed));
                    }
                    if let Some(compiled) = renewed.compiled {
                        ready(compiled);
                        have = true;
                    }
                }
                Err(reason) => warn(reason.to_owned()),
            }
        }
        tokio::time::sleep(RECHECK).await;
    }
}

/// Fetches the lists that are due and compiles all of them when that brought something new.
async fn renew<T, Fut>(
    dir: &Path,
    compiler: &Compiler<T>,
    have: bool,
    fetch: impl Fn(&'static str) -> Fut,
) -> Result<Renewed<T>, &'static str>
where
    T: Send + 'static,
    Fut: Future<Output = Result<String, &'static str>>,
{
    let folder = dir.join(FOLDER);
    let due = LIST_URLS
        .iter()
        .copied()
        .filter(|url| is_due(&folder.join(file_name(url))));
    let answers = futures_util::future::join_all(due.map(|url| {
        let answer = fetch(url);
        async move { (url, answer.await) }
    }))
    .await;
    let asked = answers.len();
    let mut fetched: HashMap<&str, String> = answers
        .into_iter()
        .filter_map(|(url, text)| Some((url, text.ok()?)))
        .collect();
    let failed = asked - fetched.len();
    let cache = dir.join(compiler.cache);
    let build = compiler.build;
    let compiled = tokio::task::spawn_blocking(move || {
        // A list that cannot be written only costs the next start a fetch.
        let _ = fs::create_dir_all(&folder);
        for (url, text) in &fetched {
            let _ = write_atomic(&folder.join(file_name(url)), text);
        }
        let files = LIST_URLS.iter().map(|url| folder.join(file_name(url)));
        let newest = files.filter_map(|file| modified(&file)).max();
        // Lists that came in just before the app was closed are not in the compiled copy yet.
        if have && fetched.is_empty() && newest <= modified(&cache) {
            return Ok(None);
        }
        let texts: Vec<String> = LIST_URLS
            .iter()
            .filter_map(|url| {
                let kept = || fs::read_to_string(folder.join(file_name(url))).ok();
                fetched.remove(url).or_else(kept)
            })
            .collect();
        if texts.is_empty() {
            return if have {
                Ok(None)
            } else {
                Err("no filter list could be fetched")
            };
        }
        if have && texts.len() < ENOUGH {
            return Ok(None);
        }
        build(texts, &cache)
            .map(Some)
            .ok_or("the filter lists could not be compiled")
    })
    .await
    .map_err(|_| "the filter lists failed to compile")??;
    Ok(Renewed { compiled, failed })
}

fn modified(file: &Path) -> Option<SystemTime> {
    fs::metadata(file).and_then(|meta| meta.modified()).ok()
}

/// A file from the future says nothing about its age, so it counts as old.
fn is_due(file: &Path) -> bool {
    modified(file)
        .and_then(|time| time.elapsed().ok())
        .is_none_or(|age| age > MAX_AGE)
}

/// Many lists are called `filter.txt`, so the whole address names the file.
fn file_name(url: &str) -> String {
    let hash = Sha256::digest(url.as_bytes());
    let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{hex}.txt")
}

/// Fetches one list. Errors carry no URL: a list address is not something to write to the log.
pub async fn fetch(url: &'static str) -> Result<String, &'static str> {
    let client = draggy_web::tls::platform_roots(reqwest::Client::builder())
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|_| "the HTTP client failed to start")?;
    let mut response = client
        .get(url)
        .header(ACCEPT_ENCODING, "gzip")
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|_| "a filter list could not be fetched")?;
    let encoding = response.headers().get(CONTENT_ENCODING);
    let gzip = encoding.is_some_and(|name| name == "gzip");
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "a filter list could not be read")?
    {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return Err(TOO_LARGE);
        }
    }
    let text = tokio::task::spawn_blocking(move || unpack(&body, gzip, MAX_BYTES))
        .await
        .map_err(|_| "a filter list could not be unpacked")??;
    if is_list(&text) {
        Ok(text)
    } else {
        Err("an answer was not a filter list")
    }
}

/// The text of an answer. A compressed one that is cut off is an error, not a shorter list.
fn unpack(body: &[u8], gzip: bool, limit: usize) -> Result<String, &'static str> {
    if !gzip {
        return Ok(String::from_utf8_lossy(body).into_owned());
    }
    let mut text = Vec::new();
    GzDecoder::new(body)
        .take(limit as u64 + 1)
        .read_to_end(&mut text)
        .map_err(|_| "a filter list could not be unpacked")?;
    if text.len() > limit {
        return Err(TOO_LARGE);
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The sign-in page of a hotel or a train answers for every address, and would be kept for days.
fn is_list(text: &str) -> bool {
    let start = text.trim_start();
    !start.is_empty() && !start.starts_with('<')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    const CACHE: &str = "compiled.txt";
    const JOINED: Compiler<String> = Compiler {
        cache: CACHE,
        read: |cache| fs::read_to_string(cache).ok(),
        build: |texts, cache| {
            let joined = texts.join(" ");
            fs::write(cache, &joined).ok()?;
            Some(joined)
        },
    };

    /// Runs the blocker's upkeep for `time` and returns what it handed over and which lists it asked for.
    async fn run(
        dir: &Path,
        time: Duration,
        answer: impl Fn(&'static str) -> Result<String, &'static str>,
    ) -> (Vec<String>, Vec<&'static str>) {
        let (ready, asked) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let upkeep = keep_fresh(
            dir.to_owned(),
            JOINED,
            || true,
            |url| {
                asked.lock().unwrap().push(url);
                std::future::ready(answer(url))
            },
            |compiled| ready.lock().unwrap().push(compiled),
            |_| {},
        );
        let _ = tokio::time::timeout(time, upkeep).await;
        (ready.into_inner().unwrap(), asked.into_inner().unwrap())
    }

    fn all(text: &str) -> String {
        vec![text; LIST_URLS.len()].join(" ")
    }

    fn make_old(file: &Path) {
        let old = SystemTime::now() - MAX_AGE - Duration::from_secs(60);
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_modified(old).unwrap();
    }

    fn make_all_old(dir: &Path) {
        for url in LIST_URLS {
            make_old(&dir.join(FOLDER).join(file_name(url)));
        }
        make_old(&dir.join(CACHE));
    }

    const START: Duration = Duration::from_secs(60);

    #[tokio::test(start_paused = true)]
    async fn old_lists_are_used_at_once_and_then_renewed() {
        let dir = tempfile::tempdir().unwrap();
        // As the version before this one left it: a compiled copy, and no lists.
        fs::write(dir.path().join(CACHE), "years old").unwrap();
        let (ready, _) = run(dir.path(), START, |_| Ok("new".to_owned())).await;
        assert_eq!(ready, ["years old".to_owned(), all("new")]);

        let (ready, asked) = run(dir.path(), START, |_| Ok("newer".to_owned())).await;
        assert_eq!(ready, [all("new")]);
        assert!(asked.is_empty(), "fresh lists are left alone");

        make_all_old(dir.path());
        let (ready, _) = run(dir.path(), START, |_| Ok("newer".to_owned())).await;
        assert_eq!(ready, [all("new"), all("newer")]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_fails_is_left_out_and_asked_for_again_soon() {
        let dir = tempfile::tempdir().unwrap();
        let down = |url: &'static str| {
            if url == LIST_URLS[3] {
                Err("down")
            } else {
                Ok("a".to_owned())
            }
        };
        let (ready, _) = run(dir.path(), START, down).await;
        assert_eq!(ready, [vec!["a"; LIST_URLS.len() - 1].join(" ")]);

        let (ready, asked) = run(dir.path(), START, |_| Ok("a".to_owned())).await;
        assert_eq!(asked, [LIST_URLS[3]]);
        assert_eq!(ready.last(), Some(&all("a")));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_renewal_keeps_the_lists_there_are() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), START, |_| Ok("old".to_owned())).await;
        make_all_old(dir.path());
        let (ready, _) = run(dir.path(), START, |_| Err("offline")).await;
        assert_eq!(ready, [all("old")]);

        // One that does not come this time stays as it was, next to the new ones.
        let one_down = |url: &'static str| {
            if url == LIST_URLS[0] {
                Err("down")
            } else {
                Ok("new".to_owned())
            }
        };
        let (ready, _) = run(dir.path(), START, one_down).await;
        assert_eq!(
            ready.last(),
            Some(&all("new").replacen("new", "old", 1)),
            "the first list is the one that failed"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_few_lists_do_not_replace_a_compiled_copy_of_all() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CACHE), "all of them").unwrap();
        let calls = std::cell::Cell::new(0);
        let one_at_first = |_| {
            calls.set(calls.get() + 1);
            if (2..=LIST_URLS.len()).contains(&calls.get()) {
                Err("down")
            } else {
                Ok("a".to_owned())
            }
        };
        let (ready, _) = run(dir.path(), RECHECK + START, one_at_first).await;
        assert_eq!(ready, ["all of them".to_owned(), all("a")]);
    }

    #[tokio::test(start_paused = true)]
    async fn lists_come_without_a_restart_once_the_network_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let calls = std::cell::Cell::new(0);
        let (ready, _) = run(dir.path(), RECHECK + START, |_| {
            calls.set(calls.get() + 1);
            if calls.get() <= LIST_URLS.len() {
                Err("offline")
            } else {
                Ok("a".to_owned())
            }
        })
        .await;
        assert_eq!(ready, [all("a")]);
    }

    #[test]
    fn an_answer_is_unpacked_whole_or_not_at_all() {
        let list = "||ads.example^\n".repeat(1000);
        let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packer.write_all(list.as_bytes()).unwrap();
        let packed = packer.finish().unwrap();
        assert!(packed.len() < list.len() / 10);

        assert_eq!(unpack(&packed, true, list.len()), Ok(list.clone()));
        assert_eq!(unpack(list.as_bytes(), false, list.len()), Ok(list.clone()));
        assert_eq!(unpack(&packed, true, list.len() - 1), Err(TOO_LARGE));
        for cut in [0, 5, packed.len() / 2, packed.len() - 8, packed.len() - 1] {
            assert!(unpack(&packed[..cut], true, list.len()).is_err(), "{cut}");
        }
    }

    #[test]
    fn a_sign_in_page_is_not_a_list() {
        assert!(is_list("[Adblock Plus 2.0]\n||ads.example^"));
        assert!(is_list("! Title: filters\n"));
        assert!(!is_list("\n<!DOCTYPE html><title>Sign in</title>"));
        assert!(!is_list(""));
    }
}
