//! Large renderer payloads arrive as chunks, since one big invoke body fails over the custom protocol.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The renderer's chunk size in UTF-16 units (`stagedArgs.ts`); each unit is at least one UTF-8 byte.
const STAGE_CHUNK: usize = 48 * 1024;
/// Enough chunks for MAX_BYTES to be the limit; a chunk can stop one unit short to keep a surrogate pair whole.
const MAX_CHUNKS: usize = MAX_BYTES.div_ceil(STAGE_CHUNK - 1);
const MAX_STAGED: usize = 8;
/// A payload that got no chunk for this long belongs to a window that was reloaded, and may give up its place.
const ABANDONED: Duration = Duration::from_secs(60);

struct Staged {
    total: usize,
    chunks: Vec<Option<String>>,
    bytes: usize,
    touched: Instant,
}

static STAGED: LazyLock<Mutex<HashMap<String, Staged>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Whether one more payload fits, once the abandoned ones are gone.
fn has_room(map: &mut HashMap<String, Staged>, now: Instant) -> bool {
    if map.len() >= MAX_STAGED {
        map.retain(|_, staged| now.duration_since(staged.touched) < ABANDONED);
    }
    map.len() < MAX_STAGED
}

/// Keeps one chunk of a payload until `take` assembles it.
pub fn stage(id: &str, index: usize, total: usize, chunk: String) -> Result<(), String> {
    if !valid_id(id) || total == 0 || total > MAX_CHUNKS || index >= total {
        return Err("invalid staged payload".to_owned());
    }
    let mut map = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    if !map.contains_key(id) && !has_room(&mut map, Instant::now()) {
        return Err("too many staged payloads".to_owned());
    }
    let entry = map.entry(id.to_owned()).or_insert_with(|| Staged {
        total,
        chunks: vec![None; total],
        bytes: 0,
        touched: Instant::now(),
    });
    entry.touched = Instant::now();
    if entry.total != total {
        return Err("invalid staged payload".to_owned());
    }
    let previous = entry.chunks[index].as_ref().map_or(0, String::len);
    if entry.bytes - previous + chunk.len() > MAX_BYTES {
        // The renderer stops at the first refused chunk, so the rest of the payload would never be taken.
        map.remove(id);
        return Err("staged payload too large".to_owned());
    }
    entry.bytes = entry.bytes - previous + chunk.len();
    entry.chunks[index] = Some(chunk);
    Ok(())
}

/// Removes a complete payload and returns its arguments as a JSON array.
pub fn take(id: &str) -> Result<Vec<Value>, String> {
    let staged = STAGED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(id)
        .ok_or_else(|| "unknown staged payload".to_owned())?;
    let mut text = String::with_capacity(staged.bytes);
    for chunk in staged.chunks {
        text.push_str(&chunk.ok_or_else(|| "incomplete staged payload".to_owned())?);
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(args)) => Ok(args),
        _ => Err("invalid staged arguments".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chunks_assemble_into_the_arguments_in_any_order() {
        stage("t-order", 1, 2, "\"b\"]".to_owned()).expect("stage");
        stage("t-order", 0, 2, "[\"a\",".to_owned()).expect("stage");
        assert_eq!(take("t-order").expect("take"), vec![json!("a"), json!("b")]);
    }

    #[test]
    fn an_incomplete_or_unknown_payload_is_refused() {
        stage("t-gap", 0, 2, "[1".to_owned()).expect("stage");
        assert!(take("t-gap").is_err());
        assert!(take("t-gap").is_err());
    }

    #[test]
    fn abandoned_payloads_make_room_and_the_others_stay() {
        let start = Instant::now();
        let staged = |touched| Staged {
            total: 2,
            chunks: vec![None; 2],
            bytes: 0,
            touched,
        };
        let mut map: HashMap<String, Staged> = (0..MAX_STAGED)
            .map(|index| (format!("old-{index}"), staged(start)))
            .collect();
        assert!(!has_room(&mut map, start + ABANDONED / 2));
        assert_eq!(map.len(), MAX_STAGED);

        map.insert("old-0".to_owned(), staged(start + ABANDONED));
        assert!(has_room(&mut map, start + ABANDONED));
        assert_eq!(map.keys().collect::<Vec<_>>(), ["old-0"]);
    }

    #[test]
    fn bad_ids_and_counts_are_refused() {
        assert!(stage("../x", 0, 1, "[]".to_owned()).is_err());
        assert!(stage("t-count", 0, 0, "[]".to_owned()).is_err());
        assert!(stage("t-index", 2, 2, "[]".to_owned()).is_err());
    }

    #[test]
    fn the_chunk_size_matches_the_renderer() {
        let renderer = include_str!("../../../src/platform/stagedArgs.ts");
        assert!(renderer.contains("const STAGE_CHUNK = 48 * 1024;"));
    }

    /// About 30 MB, as a chat with a few phone photos or a 3 MB PDF as a JSON byte array becomes.
    #[test]
    fn a_30_mb_payload_assembles() {
        let text = format!("[\"{}\"]", "x".repeat(30 * 1024 * 1024));
        let chunks: Vec<&str> = text
            .as_bytes()
            .chunks(STAGE_CHUNK)
            .map(|chunk| std::str::from_utf8(chunk).expect("ascii"))
            .collect();
        for (index, chunk) in chunks.iter().enumerate() {
            stage("t-large", index, chunks.len(), (*chunk).to_owned()).expect("stage");
        }
        let args = take("t-large").expect("take");
        assert_eq!(args[0].as_str().map(str::len), Some(30 * 1024 * 1024));
    }

    #[test]
    fn the_byte_cap_still_binds() {
        assert!(stage("t-many", 0, MAX_CHUNKS + 1, "[".to_owned()).is_err());
        let error = stage("t-big", 0, 2, "x".repeat(MAX_BYTES + 1)).expect_err("too large");
        assert_eq!(error, "staged payload too large");
        let _ = take("t-big");
    }

    #[test]
    fn a_payload_refused_partway_leaves_no_entry() {
        stage("t-partway", 0, 2, "x".repeat(MAX_BYTES - 1)).expect("stage");
        let error = stage("t-partway", 1, 2, "xx".to_owned()).expect_err("too large");
        assert_eq!(error, "staged payload too large");
        assert_eq!(
            take("t-partway").expect_err("gone"),
            "unknown staged payload"
        );
    }

    #[test]
    fn a_payload_that_is_not_an_array_is_refused() {
        stage("t-object", 0, 1, "{}".to_owned()).expect("stage");
        assert!(take("t-object").is_err());
    }
}
