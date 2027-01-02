//! Image models: the catalogue, what is in the image folder, how a model is loaded and installed.
//! Families and request rules live in the submodules.

pub mod families;
pub mod requests;

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::OwnedMutexGuard;

use crate::engines::sd::Defaults;
use crate::models::large_store::sha256_unless;
use draggy_models::download::{Cancel, DownloadError, DownloadRequest, Downloaded};
use draggy_models::gguf::{GgufHeader, read_header};
use draggy_models::huggingface::Download;
use draggy_tools::files::write_whole;
use families::{Family, ModelFile};

/// Staged name a file downloads under until its hash matches; the image folder never lists it.
pub const UNVERIFIED: &str = ".unverified";
const FAMILY_FILE: &str = "families.json";
/// The names of the files Draggy downloaded into the folder. Any other file there may be the user's own.
const FETCHED_FILE: &str = "fetched.json";
/// Added by the downloader to a file that is not complete yet.
const PARTIAL: &str = ".download";
const IMAGE_EXTENSIONS: &[&str] = &[".gguf", ".safetensors", ".ckpt", ".sft"];

/// An image model Draggy offers by name. Every file is pinned by hash; no repository needs an account.
pub struct CatalogueEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub variant: &'static str,
    pub kind: &'static str,
    pub files: &'static [ModelFile],
    pub vram_gb: f64,
    pub server_args: &'static [&'static str],
    pub defaults: Defaults,
    pub license: &'static str,
    pub license_url: &'static str,
}

const fn file(
    role: &'static str,
    hf_repo: &'static str,
    repo_path: Option<&'static str>,
    filename: &'static str,
    sha256: &'static str,
    size: u64,
) -> ModelFile {
    ModelFile {
        role,
        hf_repo,
        repo_path,
        filename,
        sha256,
        size,
    }
}

const fn defaults(width: f64, steps: i64, cfg_scale: f64, max_side: f64) -> Defaults {
    Defaults {
        width,
        height: width,
        steps,
        cfg_scale: Some(cfg_scale),
        max_side: Some(max_side),
    }
}

const SD15_LICENSE: &str = "CreativeML OpenRAIL-M";
const SD15_LICENSE_URL: &str = "https://huggingface.co/spaces/CompVis/stable-diffusion-license";

pub const CATALOGUE: &[CatalogueEntry] = &[
    CatalogueEntry {
        id: "sd15-q8",
        name: "Stable Diffusion 1.5",
        variant: "Q8_0",
        kind: "single",
        files: &[file(
            "model",
            "second-state/stable-diffusion-v1-5-GGUF",
            None,
            "stable-diffusion-v1-5-pruned-emaonly-Q8_0.gguf",
            "d0555243938c62faeefb4ac93f6c7a053ad373a4290c5256bce229aeb193bf94",
            1_763_578_176,
        )],
        vram_gb: 2.5,
        server_args: &[],
        defaults: defaults(512.0, 20, 7.0, 768.0),
        license: SD15_LICENSE,
        license_url: SD15_LICENSE_URL,
    },
    CatalogueEntry {
        id: "sd15-q4",
        name: "Stable Diffusion 1.5",
        variant: "Q4_0",
        kind: "single",
        files: &[file(
            "model",
            "second-state/stable-diffusion-v1-5-GGUF",
            None,
            "stable-diffusion-v1-5-pruned-emaonly-Q4_0.gguf",
            "b8944e9fe0b69b36ae1b5bb0185b3a7b8ef14347fe0fa9af6c64c4829022261f",
            1_566_768_416,
        )],
        vram_gb: 2.0,
        server_args: &[],
        defaults: defaults(512.0, 20, 7.0, 768.0),
        license: SD15_LICENSE,
        license_url: SD15_LICENSE_URL,
    },
    CatalogueEntry {
        id: "z-image-turbo-q3",
        name: "Z-Image Turbo",
        variant: "Q3_K",
        kind: "bundle",
        files: &[
            file(
                "diffusion",
                "leejet/Z-Image-Turbo-GGUF",
                None,
                "z_image_turbo-Q3_K.gguf",
                "4b44bdaa7814f20d7cf144e3939bd93aa32f50660204dd0c2aea5c5376232980",
                3_143_559_104,
            ),
            file(
                "llm",
                "unsloth/Qwen3-4B-Instruct-2507-GGUF",
                None,
                "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
                "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
                2_497_281_120,
            ),
            file(
                "vae",
                "Comfy-Org/z_image_turbo",
                Some("split_files/vae/ae.safetensors"),
                "z-image-ae.safetensors",
                "afc8e28272cd15db3919bacdb6918ce9c1ed22e96cb12c4d5ed0fba823529e38",
                335_304_388,
            ),
        ],
        vram_gb: 6.0,
        // Flash attention in the diffusion model is what the upstream guide runs this model with.
        server_args: &["--diffusion-fa"],
        defaults: defaults(1024.0, 8, 1.0, 1024.0),
        license: "Apache 2.0",
        license_url: "https://www.apache.org/licenses/LICENSE-2.0",
    },
];

/// How sd-server is told which file plays which part. A single-file model is one `-m`.
pub fn role_flag(role: &str) -> Option<&'static str> {
    Some(match role {
        "model" => "-m",
        "diffusion" => "--diffusion-model",
        "vae" => "--vae",
        "llm" => "--llm",
        "llm_vision" => "--llm_vision",
        "clip_l" => "--clip_l",
        "clip_g" => "--clip_g",
        "t5xxl" => "--t5xxl",
        _ => return None,
    })
}

/// LoRA files live in a folder of their own inside the image folder.
pub fn loras_dir(image_dir: &Path) -> PathBuf {
    image_dir.join("loras")
}

pub fn is_image_file_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    IMAGE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

pub fn catalogue_entry(id: &str) -> Option<&'static CatalogueEntry> {
    CATALOGUE.iter().find(|entry| entry.id == id)
}

/// Hugging Face says what a repository is for; an image one is downloaded here, not beside chat models.
pub fn is_image_repo(task: &str, tags: &[&str]) -> bool {
    const IMAGE_TASKS: &[&str] = &[
        "text-to-image",
        "image-to-image",
        "unconditional-image-generation",
    ];
    if IMAGE_TASKS.contains(&task) {
        return true;
    }
    tags.iter().any(|tag| {
        let lower = tag.to_lowercase();
        IMAGE_TASKS.contains(&lower.as_str())
            || lower == "diffusers"
            || lower.starts_with("diffusers:")
    })
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Bytes of a catalogue file fetched so far: the staged copy, or the transfer's partial.
fn staged_bytes(dir: &Path, file: &ModelFile) -> u64 {
    let staged = dir.join(format!("{}{UNVERIFIED}", file.filename));
    let partial = dir.join(format!("{}{UNVERIFIED}.download", file.filename));
    size_of(&staged).max(size_of(&partial)).min(file.size)
}

/// One of the two notes, empty when there is none. An error when it can't be read, `InvalidData` when it is damaged.
fn read_note<T: serde::de::DeserializeOwned + Default>(path: &Path) -> std::io::Result<T> {
    match fs::read(path) {
        Ok(text) => serde_json::from_slice(&text).map_err(std::io::Error::from),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

fn is_damaged(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{InvalidData, UnexpectedEof};
    matches!(error.kind(), InvalidData | UnexpectedEof)
}

/// Where the damaged versions of a note are kept, the first one first.
fn damaged_copies(path: &Path) -> impl Iterator<Item = PathBuf> {
    (1..).map(move |number| {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".damaged-{number}"));
        PathBuf::from(name)
    })
}

/// A note that is about to be written anew. A damaged one is moved aside first, so it is never saved over.
fn note_to_change<T: serde::de::DeserializeOwned + Default>(path: &Path) -> std::io::Result<T> {
    match read_note(path) {
        Err(error) if is_damaged(&error) => {
            let free = |copy: &PathBuf| !may_exist(copy);
            if let Some(copy) = damaged_copies(path).take(100).find(free) {
                fs::rename(path, copy)?;
                return Ok(T::default());
            }
            Err(error)
        }
        read => read,
    }
}

fn may_exist(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// Held while a note is read and written again, as two downloads can do so at the same time.
static NOTES: Mutex<()> = Mutex::new(());

/// Families recorded at download, for a file whose own name does not say what it is.
fn read_family_map(dir: &Path) -> serde_json::Map<String, Value> {
    read_note(&dir.join(FAMILY_FILE)).unwrap_or_default()
}

/// The recorded families, for deciding what may be deleted. None once the note was damaged: any model may then need
/// any part.
fn known_families(dir: &Path) -> std::io::Result<Option<serde_json::Map<String, Value>>> {
    let path = dir.join(FAMILY_FILE);
    if damaged_copies(&path)
        .next()
        .is_some_and(|copy| may_exist(&copy))
    {
        return Ok(None);
    }
    match read_note(&path) {
        Err(error) if is_damaged(&error) => Ok(None),
        read => read.map(Some),
    }
}

/// Records, or with `None` forgets, the family of a downloaded file.
pub fn record_family(dir: &Path, filename: &str, family: Option<&str>) -> std::io::Result<()> {
    let _writing = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut map: serde_json::Map<String, Value> = note_to_change(&dir.join(FAMILY_FILE))?;
    match family {
        Some(id) => {
            map.insert(filename.to_owned(), Value::from(id));
        }
        None => {
            map.remove(filename);
        }
    }
    fs::create_dir_all(dir)?;
    let text =
        serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_else(|_| "{}".to_owned());
    write_whole(&dir.join(FAMILY_FILE), text.as_bytes())
}

fn fetched_files(dir: &Path) -> std::io::Result<BTreeSet<String>> {
    read_note(&dir.join(FETCHED_FILE))
}

/// Notes that Draggy downloaded a file, or with `false` that it is gone.
fn record_fetched(dir: &Path, filename: &str, there: bool) -> std::io::Result<()> {
    let _writing = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut names: BTreeSet<String> = note_to_change(&dir.join(FETCHED_FILE))?;
    let changed = if there {
        names.insert(filename.to_owned())
    } else {
        names.remove(filename)
    };
    if !changed {
        return Ok(());
    }
    write_whole(&dir.join(FETCHED_FILE), json!(names).to_string().as_bytes())
}

/// GGUF header of a file, if it parses. Anything else gives None.
fn gguf_header(path: &Path) -> Option<GgufHeader> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
    {
        return None;
    }
    let mut file = File::open(path).ok()?;
    read_header(&mut file).ok()
}

/// A text encoder, not a model to pick: only a language model records a context length.
pub fn is_component_file(path: &Path) -> bool {
    gguf_header(path).is_some_and(|header| header.context_length.is_some())
}

/// The family of a file in the image folder: recorded at download, else read from its name and architecture.
pub fn family_of_file(
    dir: &Path,
    name: &str,
    map: &serde_json::Map<String, Value>,
) -> Option<&'static Family> {
    if let Some(family) = map
        .get(name)
        .and_then(Value::as_str)
        .and_then(families::family_by_id)
    {
        return Some(family);
    }
    let architecture = gguf_header(&dir.join(name))
        .map(|h| h.architecture)
        .unwrap_or_default();
    families::family_of(&[name, architecture.as_str()])
}

fn defaults_json(d: &Defaults) -> Value {
    json!({
        "width": d.width,
        "height": d.height,
        "steps": d.steps,
        "cfgScale": d.cfg_scale,
        "maxSide": d.max_side,
    })
}

/// A model file the user downloaded, with the encoders and VAE its family needs beside it.
fn custom_entry(dir: &Path, name: &str, map: &serde_json::Map<String, Value>) -> Value {
    let family = family_of_file(dir, name, map);
    let parts = family.map(families::parts_of).unwrap_or_default();
    let mut files = vec![json!({
        "role": family.map_or("model", |f| f.main),
        "filename": name,
        "size": size_of(&dir.join(name)),
        "present": true,
    })];
    for part in &parts {
        files.push(json!({
            "role": part.role,
            "filename": part.filename,
            "size": part.size,
            "present": size_of(&dir.join(part.filename)) == part.size,
        }));
    }
    let complete = files.iter().all(|f| f["present"] == true);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut entry = json!({
        "id": format!("file:{name}"),
        "name": stem,
        "variant": "",
        "kind": if parts.is_empty() { "single" } else { "bundle" },
        "family": family.map(|f| f.id),
        "curated": false,
        "installed": complete,
        "partial": !complete,
        "size": files.iter().map(|f| f["size"].as_u64().unwrap_or(0)).sum::<u64>(),
        "vramGB": 0,
        "defaults": defaults_json(&families::defaults_for(family, &[name])),
        "referenceMode": families::reference_mode_of(family, &[name]),
        "license": "",
        "licenseUrl": "",
        "files": files,
    });
    if let Some(args) = server_args_of(family) {
        entry["serverArgs"] = args;
    }
    entry
}

/// The `serverArgs` field of a file model: an empty list without a family, none when the family has no arguments.
fn server_args_of(family: Option<&families::Family>) -> Option<Value> {
    match family {
        None => Some(json!([])),
        Some(f) if !f.server_args.is_empty() => Some(json!(f.server_args)),
        Some(_) => None,
    }
}

#[cfg(test)]
mod server_args_tests {
    use super::*;

    #[test]
    fn server_args_key_is_omitted_when_the_family_has_none() {
        assert_eq!(server_args_of(None), Some(json!([])));
    }
}

/// The catalogue with what is on disk, then any other model file the user put in the folder themselves.
pub fn list_image_models(dir: &Path) -> Vec<Value> {
    let names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| is_image_file_name(n))
                .collect()
        })
        .unwrap_or_default();
    let map = read_family_map(dir);
    let mut claimed: Vec<&str> = CATALOGUE
        .iter()
        .flat_map(|entry| entry.files.iter().map(|f| f.filename))
        .collect();
    claimed.extend(families::component_filenames());

    let mut out: Vec<Value> = CATALOGUE
        .iter()
        .map(|entry| {
            let files: Vec<Value> = entry
                .files
                .iter()
                .map(|file| {
                    let present = names.iter().any(|n| n == file.filename)
                        && size_of(&dir.join(file.filename)) == file.size;
                    let on_disk = if present {
                        file.size
                    } else {
                        staged_bytes(dir, file)
                    };
                    json!({
                        "role": file.role,
                        "filename": file.filename,
                        "size": file.size,
                        "present": present,
                        "onDisk": on_disk,
                    })
                })
                .collect();
            let installed = files.iter().all(|f| f["present"] == true);
            let any_bytes = files.iter().any(|f| f["onDisk"].as_u64().unwrap_or(0) > 0);
            json!({
                "id": entry.id,
                "name": entry.name,
                "variant": entry.variant,
                "kind": entry.kind,
                "curated": true,
                "installed": installed,
                "partial": any_bytes && !installed,
                "size": entry.files.iter().map(|f| f.size).sum::<u64>(),
                "onDiskBytes": files.iter().map(|f| f["onDisk"].as_u64().unwrap_or(0)).sum::<u64>(),
                "vramGB": entry.vram_gb,
                "defaults": defaults_json(&entry.defaults),
                "license": entry.license,
                "licenseUrl": entry.license_url,
                "files": files,
            })
        })
        .collect();

    for name in names.iter().filter(|n| !claimed.contains(&n.as_str())) {
        if is_component_file(&dir.join(name)) {
            continue;
        }
        out.push(custom_entry(dir, name, &map));
    }
    out
}

fn is_shared_part(name: &str) -> bool {
    families::component_filenames().any(|part| part == name)
}

/// The shared parts that a model in the folder needs. None are needed by a file that is a shared part itself.
fn parts_needed_by(dir: &Path, name: &str, map: &serde_json::Map<String, Value>) -> Vec<ModelFile> {
    if is_shared_part(name) {
        return Vec::new();
    }
    let entry = CATALOGUE
        .iter()
        .find(|entry| entry.files.iter().any(|file| file.filename == name));
    let mut files = match entry {
        Some(entry) => entry.files.to_vec(),
        None => family_of_file(dir, name, map)
            .map(families::parts_of)
            .unwrap_or_default(),
    };
    files.retain(|file| is_shared_part(file.filename));
    files
}

/// The shared parts in the folder that no model needs, complete or not. `in_flight` names the files of running
/// downloads. Only a real file with a part's own name and size counts, but the user may have put that there too.
pub fn unused_parts(dir: &Path, in_flight: &[String]) -> std::io::Result<Vec<ModelFile>> {
    unused_parts_without(dir, in_flight, None)
}

/// The same as if the model file `gone` were deleted already.
fn unused_parts_without(
    dir: &Path,
    in_flight: &[String],
    gone: Option<&str>,
) -> std::io::Result<Vec<ModelFile>> {
    let Some(map) = known_families(dir)? else {
        return Ok(Vec::new());
    };
    let mut names = in_flight.to_vec();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let name = entry?.file_name().to_string_lossy().into_owned();
                if gone != Some(name.as_str()) {
                    names.push(name);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }
    let mut needed: BTreeSet<&str> = in_flight
        .iter()
        .filter_map(|file| file.strip_suffix(UNVERIFIED))
        .collect();
    for file in &names {
        let file = file.strip_suffix(PARTIAL).unwrap_or(file);
        let file = file.strip_suffix(UNVERIFIED).unwrap_or(file);
        let path = dir.join(file);
        if !is_image_file_name(file) || is_component_file(&path) {
            continue;
        }
        if is_unknown_model(dir, file, &map) {
            return Ok(Vec::new());
        }
        needed.extend(
            parts_needed_by(dir, file, &map)
                .iter()
                .map(|part| part.filename),
        );
    }
    let unused = |part: &ModelFile| {
        // Not `fs::metadata`, which would follow a link.
        let real = fs::symlink_metadata(dir.join(part.filename))
            .is_ok_and(|meta| meta.is_file() && meta.len() == part.size);
        real && !needed.contains(part.filename)
    };
    Ok(families::COMPONENTS
        .iter()
        .map(|(_, part)| *part)
        .filter(unused)
        .collect())
}

/// A model that may need any part: recorded as a family this version does not know, or a GGUF file whose name says
/// nothing and whose header cannot be read yet.
fn is_unknown_model(dir: &Path, name: &str, map: &serde_json::Map<String, Value>) -> bool {
    let in_catalogue =
        |entry: &CatalogueEntry| entry.files.iter().any(|file| file.filename == name);
    if is_shared_part(name) || CATALOGUE.iter().any(in_catalogue) {
        return false;
    }
    if let Some(recorded) = map.get(name) {
        return recorded.as_str().and_then(families::family_by_id).is_none();
    }
    let path = dir.join(name);
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
        && family_of_file(dir, name, map).is_none()
        && gguf_header(&path).is_none()
}

/// Removes one part with `remove`. The note goes first: if this stops halfway, the file counts as the user's own.
fn remove_part(
    dir: &Path,
    part: &ModelFile,
    remove: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    record_fetched(dir, part.filename, false)?;
    remove(&dir.join(part.filename)).inspect_err(|error| {
        tracing::warn!(target: "engine.models", file = part.filename, %error, "unused file not removed");
    })
}

/// Hands each offered part that still no model needs to `recycle`. The answer names the files that could not go.
pub fn remove_unused_parts(
    dir: &Path,
    in_flight: &[String],
    offered: &[String],
    recycle: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<Vec<&'static str>> {
    let mut failed = Vec::new();
    for part in unused_parts(dir, in_flight)? {
        if !offered.iter().any(|name| name == part.filename) {
            continue;
        }
        if remove_part(dir, &part, &recycle).is_err() {
            failed.push(part.filename);
        }
    }
    Ok(failed)
}

/// Removes a model and the shared parts Draggy downloaded that no other model needs, complete or not. `in_flight`
/// names the files of running downloads. False for an id that names no model.
pub fn delete_image_model(dir: &Path, id: &str, in_flight: &[String]) -> std::io::Result<bool> {
    let pinned = catalogue_entry(id).and_then(|entry| entry.files.first());
    let Some(name) = pinned.map(|file| file.filename).or_else(|| own_model(id)) else {
        return Ok(false);
    };
    // All of this is read before anything is removed, as it decides what goes along.
    let parts = match known_families(dir)? {
        Some(map) => parts_needed_by(dir, name, &map),
        None => Vec::new(),
    };
    let fetched = match fetched_files(dir) {
        Err(error) if is_damaged(&error) => BTreeSet::new(),
        read => read?,
    };
    let mut unused = unused_parts_without(dir, in_flight, Some(name))?;
    unused.retain(|part| {
        fetched.contains(part.filename) && parts.iter().any(|own| own.filename == part.filename)
    });

    let path = dir.join(name);
    // With another size it is not the model that was downloaded, but a file of the user's that was never listed.
    if pinned.is_none_or(|file| size_matches(&path, file.size)) {
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // The model is gone by now, and a note too many does no harm.
        let _ = record_family(dir, name, None);
        let _ = record_fetched(dir, name, false);
    }
    for part in unused {
        // One that stays is shown among the files no model uses.
        let _ = remove_part(dir, &part, |path| fs::remove_file(path));
    }
    Ok(true)
}

/// The file a `file:` id names, if it can be a model of its own.
fn own_model(id: &str) -> Option<&str> {
    let name = id.strip_prefix("file:")?;
    let plain = Path::new(name).file_name()?.to_str()? == name;
    (plain && is_image_file_name(name) && !is_shared_part(name)).then_some(name)
}

/// A model ready to start: its id, display name, family and the full path of each role's file.
pub struct Resolved {
    pub id: String,
    pub name: String,
    pub family: Option<&'static Family>,
    pub server_args: &'static [&'static str],
    pub paths: Vec<(&'static str, PathBuf)>,
}

fn size_matches(path: &Path, size: u64) -> bool {
    size_of(path) == size
}

/// A model ready to start, or None if any file is missing. `id` is a catalogue id or `file:<name>`.
pub fn resolve_image_model(dir: &Path, id: &str) -> Option<Resolved> {
    if let Some(entry) = catalogue_entry(id) {
        let mut paths = Vec::new();
        for file in entry.files {
            let full = dir.join(file.filename);
            if !size_matches(&full, file.size) {
                return None;
            }
            paths.push((file.role, full));
        }
        return Some(Resolved {
            id: entry.id.to_owned(),
            name: entry.name.to_owned(),
            family: None,
            server_args: entry.server_args,
            paths,
        });
    }
    let raw = id.strip_prefix("file:")?;
    let name = Path::new(raw).file_name()?.to_str()?.to_owned();
    let full = dir.join(&name);
    if !is_image_file_name(&name) || !full.exists() {
        return None;
    }
    let map = read_family_map(dir);
    let family = family_of_file(dir, &name, &map);
    let mut paths = vec![(family.map_or("model", |f| f.main), full)];
    for part in family.map(families::parts_of).unwrap_or_default() {
        let path = dir.join(part.filename);
        if !size_matches(&path, part.size) {
            return None;
        }
        paths.push((part.role, path));
    }
    Some(Resolved {
        id: format!("file:{name}"),
        name: name
            .rsplit_once('.')
            .map_or(name.clone(), |(s, _)| s.to_owned()),
        family,
        server_args: family.map_or(&[][..], |f| f.server_args),
        paths,
    })
}

/// The arguments that load this model, file roles mapped onto sd-server's flags.
pub fn model_args(resolved: &Resolved) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    for (role, path) in &resolved.paths {
        let flag = role_flag(role).ok_or_else(|| format!("Unknown model file role: {role}"))?;
        args.push(flag.to_owned());
        args.push(path.to_string_lossy().into_owned());
    }
    args.extend(resolved.server_args.iter().map(|s| (*s).to_owned()));
    Ok(args)
}

/// The model's memory need in GB: the catalogue's figure, or the files' size when it has none.
pub fn memory_need_gb(resolved: &Resolved, vram_gb: f64) -> f64 {
    if vram_gb > 0.0 {
        return vram_gb;
    }
    let bytes: u64 = resolved.paths.iter().map(|(_, p)| size_of(p)).sum();
    ((bytes as f64) / 1024f64.powi(3) * 1.3).max(1.0)
}

/// Progress of one model install: bytes done across all files, and the stage it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct InstallProgress {
    pub completed: u64,
    pub total: u64,
    pub stage: &'static str,
}

/// Why an install stopped short.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallError {
    Cancelled,
    Download(String),
    Hash {
        filename: String,
    },
    /// Another file has the name, and it may be the user's own.
    InTheWay {
        filename: String,
    },
    Io(String),
}

/// Whether the file is there. With another size it is not the one a model needs; 0 is a size nobody told us.
fn is_present(path: &Path, size: u64) -> bool {
    path.exists() && (size == 0 || size_matches(path, size))
}

/// Refuses when a finished file here has one of these names but another size: downloading would replace it.
pub fn refuse_other_files<'a>(
    dir: &Path,
    files: impl IntoIterator<Item = (&'a str, u64)>,
) -> Result<(), InstallError> {
    for (filename, size) in files {
        let path = dir.join(filename);
        if fs::symlink_metadata(&path).is_ok() && !is_present(&path, size) {
            return Err(InstallError::InTheWay {
                filename: filename.to_owned(),
            });
        }
    }
    Ok(())
}

/// Hashes a staged file away from the async threads, which also carry the chat. Stops when cancelled.
async fn hash_staged(path: &Path, cancel: &Cancel) -> Result<String, InstallError> {
    let (path, cancel) = (path.to_owned(), cancel.clone());
    tokio::task::spawn_blocking(move || sha256_unless(&path, || cancel.is_cancelled()))
        .await
        .map_err(|e| InstallError::Io(e.to_string()))?
        .map_err(|e| InstallError::Io(e.to_string()))?
        .ok_or(InstallError::Cancelled)
}

/// How often a download that waits for another one reports how far that one is.
const WAIT_REPORT: Duration = Duration::from_secs(1);

/// The right to fetch one file. Models share parts, so two downloads can want the same file at once. The second waits
/// here and then finds the file finished, or goes on with what the first one left.
async fn turn_for(path: &Path, cancel: &Cancel) -> Result<OwnedMutexGuard<()>, InstallError> {
    static TURNS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let turn = {
        let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(turns.entry(path.to_owned()).or_default())
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(InstallError::Cancelled),
        held = turn.lock_owned() => Ok(held),
    }
}

/// Runs one transfer until it ends or is cancelled. What it has written stays for whoever needs the file next.
async fn unless_cancelled(
    cancel: &Cancel,
    transfer: impl Future<Output = Result<Downloaded, DownloadError>>,
) -> Result<Downloaded, InstallError> {
    let outcome = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(DownloadError::Cancelled),
        outcome = transfer => outcome,
    };
    outcome.map_err(|error| match error {
        DownloadError::Cancelled => InstallError::Cancelled,
        other => InstallError::Download(other.to_string()),
    })
}

/// Fetches a model file that has no pinned hash, unless it is there already.
pub async fn install_unpinned<Fut>(
    dir: &Path,
    file: &Download,
    cancel: &Cancel,
    fetch: impl FnOnce(DownloadRequest) -> Fut,
) -> Result<(), InstallError>
where
    Fut: Future<Output = Result<Downloaded, DownloadError>>,
{
    let _turn = turn_for(&dir.join(&file.filename), cancel).await?;
    refuse_other_files(dir, [(file.filename.as_str(), file.size)])?;
    if is_present(&dir.join(&file.filename), file.size) {
        return Ok(());
    }
    let mut request = DownloadRequest::new(file.url.clone(), dir, &file.filename);
    request.keep_extension = true;
    unless_cancelled(cancel, fetch(request)).await.map(|_| ())
}

/// Fetches each file not yet in `dir` under its staged name, then gives it its real name only once its SHA-256
/// matches. `fetch` downloads one request; progress is reported through `on_progress`.
pub async fn install_files<F, Fut>(
    files: &[ModelFile],
    dir: &Path,
    cancel: &Cancel,
    mut fetch: F,
    mut on_progress: impl FnMut(InstallProgress),
) -> Result<(), InstallError>
where
    F: FnMut(DownloadRequest) -> Fut,
    Fut: Future<Output = Result<Downloaded, DownloadError>>,
{
    // All of them first, so nobody waits for gigabytes to hear that the last name is taken.
    refuse_other_files(dir, files.iter().map(|f| (f.filename, f.size)))?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut before = 0u64;
    for file in files {
        let target = dir.join(file.filename);
        let turn = turn_for(&target, cancel);
        tokio::pin!(turn);
        let _turn = loop {
            tokio::select! {
                biased;
                turn = &mut turn => break turn?,
                () = tokio::time::sleep(WAIT_REPORT) => on_progress(InstallProgress {
                    completed: before + staged_bytes(dir, file),
                    total,
                    stage: "model-wait",
                }),
            }
        };
        if !size_matches(&target, file.size) {
            let staged = format!("{}{UNVERIFIED}", file.filename);
            let mut request = DownloadRequest::new(file.url(), dir, &staged);
            request.keep_extension = true;
            let downloaded = unless_cancelled(cancel, fetch(request)).await?;
            on_progress(InstallProgress {
                completed: before,
                total,
                stage: "model-verify",
            });
            let hash = match hash_staged(&downloaded.path, cancel).await {
                Ok(hash) => hash,
                Err(error) => {
                    // A retry fetches the file anew, so a staged one would only take up space.
                    let _ = fs::remove_file(&downloaded.path);
                    return Err(error);
                }
            };
            if hash != file.sha256 {
                let _ = fs::remove_file(&downloaded.path);
                return Err(InstallError::Hash {
                    filename: file.filename.to_owned(),
                });
            }
            // Again, as the user may have put a file there while this one was arriving.
            if let Err(error) = refuse_other_files(dir, [(file.filename, file.size)]) {
                let _ = fs::remove_file(&downloaded.path);
                return Err(error);
            }
            fs::rename(&downloaded.path, &target).map_err(|e| InstallError::Io(e.to_string()))?;
            // Without this note the file stays when its model is deleted, which is no reason to fail here.
            let _ = record_fetched(dir, file.filename, true);
        }
        before += file.size;
        on_progress(InstallProgress {
            completed: before,
            total,
            stage: "model-download",
        });
    }
    on_progress(InstallProgress {
        completed: total,
        total,
        stage: "model-done",
    });
    Ok(())
}

/// LoRA files in the loras folder, by the name a request uses.
pub fn list_loras(dir: &Path) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let lower = n.to_lowercase();
            [".safetensors", ".gguf", ".ckpt", ".pt"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        })
        .map(|file| {
            let name = file
                .rsplit_once('.')
                .map_or(file.clone(), |(s, _)| s.to_owned());
            json!({ "name": name, "file": file })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use draggy_models::download::{Body, Downloader, HttpClient, Reply, SystemEnv, TransportError};
    use std::io::Write;

    fn write(path: &Path, bytes: usize) {
        let mut file = File::create(path).expect("create");
        file.write_all(&vec![7u8; bytes]).expect("write");
    }

    #[test]
    fn repo_kind_follows_the_hub_task_and_tags() {
        assert!(is_image_repo("text-to-image", &[]));
        assert!(is_image_repo("", &["diffusers:StableDiffusionPipeline"]));
        assert!(!is_image_repo("text-generation", &["gguf"]));
    }

    #[test]
    fn catalogue_pins_are_well_formed() {
        for entry in CATALOGUE {
            for file in entry.files {
                assert_eq!(file.sha256.len(), 64, "{}", file.filename);
                assert!(file.size > 0);
            }
        }
        assert_eq!(role_flag("diffusion"), Some("--diffusion-model"));
        assert_eq!(role_flag("unknown"), None);
    }

    #[test]
    fn bundle_loads_with_role_flags_and_server_args() {
        let z = catalogue_entry("z-image-turbo-q3").expect("z-image entry");
        let resolved = Resolved {
            id: z.id.to_owned(),
            name: z.name.to_owned(),
            family: None,
            server_args: z.server_args,
            paths: z
                .files
                .iter()
                .map(|f| (f.role, PathBuf::from(f.filename)))
                .collect(),
        };
        let args = model_args(&resolved).expect("args");
        assert!(args.windows(2).any(|w| w[0] == "--diffusion-model"));
        assert!(args.windows(2).any(|w| w[0] == "--llm"));
        assert!(args.windows(2).any(|w| w[0] == "--vae"));
        assert_eq!(args.last().map(String::as_str), Some("--diffusion-fa"));
    }

    #[test]
    fn partial_files_are_not_resolved_and_are_listed_as_partial() {
        let temp = tempfile::tempdir().expect("temp dir");
        write(
            &temp
                .path()
                .join("stable-diffusion-v1-5-pruned-emaonly-Q8_0.gguf.unverified"),
            10,
        );
        assert!(resolve_image_model(temp.path(), "sd15-q8").is_none());
        let listed = list_image_models(temp.path());
        let sd = listed
            .iter()
            .find(|m| m["id"] == "sd15-q8")
            .expect("listed");
        assert_eq!(sd["installed"], false);
        assert_eq!(sd["partial"], true);
    }

    #[test]
    fn custom_files_are_listed_and_text_is_not() {
        let temp = tempfile::tempdir().expect("temp dir");
        write(&temp.path().join("my-model.safetensors"), 4);
        write(&temp.path().join("notes.txt"), 4);
        let listed = list_image_models(temp.path());
        assert!(
            listed
                .iter()
                .any(|m| m["id"] == "file:my-model.safetensors")
        );
        assert!(!listed.iter().any(|m| m["id"] == "file:notes.txt"));
    }

    #[test]
    fn record_family_round_trips_and_forgets() {
        let temp = tempfile::tempdir().expect("temp dir");
        record_family(temp.path(), "abenzerps-Q4_K_M.gguf", Some("qwen-image-2.1"))
            .expect("record");
        let map = read_family_map(temp.path());
        assert_eq!(
            map.get("abenzerps-Q4_K_M.gguf").and_then(Value::as_str),
            Some("qwen-image-2.1")
        );
        record_family(temp.path(), "abenzerps-Q4_K_M.gguf", None).expect("forget");
        assert!(
            read_family_map(temp.path())
                .get("abenzerps-Q4_K_M.gguf")
                .is_none()
        );
    }

    #[tokio::test]
    async fn install_rejects_a_hash_mismatch_and_keeps_nothing() {
        let temp = tempfile::tempdir().expect("temp dir");
        let file = ModelFile {
            role: "model",
            hf_repo: "x/y",
            repo_path: None,
            filename: "pinned.gguf",
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
            size: 5,
        };
        let dir = temp.path().to_path_buf();
        let fetch = move |request: DownloadRequest| {
            let path = dir.join(&request.filename);
            async move {
                write(&path, 5);
                Ok(Downloaded {
                    path,
                    filename: request.filename.clone(),
                })
            }
        };
        let result = install_files(&[file], temp.path(), &Cancel::new(), fetch, |_| {}).await;
        assert!(matches!(result, Err(InstallError::Hash { .. })));
        assert!(!temp.path().join("pinned.gguf").exists());
        assert!(!temp.path().join("pinned.gguf.unverified").exists());
    }

    const FLUX: &str = "flux1-dev-Q4_0.gguf";
    const CHROMA: &str = "chroma-unlocked-v40-Q4_K_M.gguf";
    const Z_IMAGE: &str = "z_image_turbo-Q3_K.gguf";

    /// The VAE that Z-Image, FLUX.1 and Chroma share.
    fn shared_vae() -> ModelFile {
        families::component_by_id("flux-vae").expect("flux-vae is a component")
    }

    /// A folder with these files, and the shared VAE at its full size as if Draggy had downloaded it.
    fn folder_with_vae(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().expect("temp dir");
        for name in files {
            write(&temp.path().join(name), 4);
            let pinned = CATALOGUE
                .iter()
                .find(|entry| entry.files[0].filename == *name);
            if let Some(entry) = pinned {
                let file = File::create(temp.path().join(name)).expect("create");
                file.set_len(entry.files[0].size).expect("size");
            }
        }
        let vae = temp.path().join(shared_vae().filename);
        let file = File::create(&vae).expect("create");
        file.set_len(shared_vae().size).expect("size");
        record_fetched(temp.path(), shared_vae().filename, true).expect("record");
        (temp, vae)
    }

    fn delete(dir: &Path, name: &str) {
        assert!(delete_image_model(dir, &format!("file:{name}"), &[]).expect("delete"));
        assert!(!dir.join(name).exists());
    }

    #[test]
    fn deleting_the_last_model_that_uses_a_part_takes_the_part_along() {
        let (temp, vae) = folder_with_vae(&[FLUX, CHROMA]);
        delete(temp.path(), FLUX);
        assert!(vae.exists(), "Chroma still needs it");
        delete(temp.path(), CHROMA);
        assert!(!vae.exists());
        assert!(fetched_files(temp.path()).expect("read").is_empty());
    }

    #[test]
    fn deleting_a_model_of_the_catalogue_leaves_the_parts_another_model_needs() {
        let (temp, vae) = folder_with_vae(&[Z_IMAGE, FLUX]);
        assert!(delete_image_model(temp.path(), "z-image-turbo-q3", &[]).expect("delete"));
        assert!(!temp.path().join(Z_IMAGE).exists());
        assert!(vae.exists());
        delete(temp.path(), FLUX);
        assert!(!vae.exists());
    }

    #[test]
    fn a_part_stays_for_a_model_that_is_not_complete_yet() {
        let flux = format!("file:{FLUX}");
        for (id, partial) in [
            ("z-image-turbo-q3", format!("{CHROMA}{PARTIAL}")),
            (&flux, format!("{Z_IMAGE}{UNVERIFIED}{PARTIAL}")),
            (&flux, format!("{Z_IMAGE}{UNVERIFIED}")),
        ] {
            let (temp, vae) = folder_with_vae(&[Z_IMAGE, FLUX, &partial]);
            let other = if id == flux { Z_IMAGE } else { FLUX };
            fs::remove_file(temp.path().join(other)).expect("only the partial one is left");
            delete_image_model(temp.path(), id, &[]).expect("delete");
            assert!(vae.exists(), "{partial}");
        }
        // Its own file is not on disk yet, only its download is running.
        let (temp, vae) = folder_with_vae(&[Z_IMAGE]);
        let running = [format!("{}{UNVERIFIED}", shared_vae().filename)];
        delete_image_model(temp.path(), "z-image-turbo-q3", &running).expect("delete");
        assert!(vae.exists());
    }

    #[test]
    fn a_part_the_user_put_there_is_never_deleted_with_a_model() {
        for id in ["z-image-turbo-q3".to_owned(), format!("file:{FLUX}")] {
            let (temp, vae) = folder_with_vae(&[Z_IMAGE]);
            fs::remove_file(temp.path().join(FETCHED_FILE)).expect("no note");
            delete_image_model(temp.path(), &id, &[]).expect("delete");
            assert!(vae.exists(), "{id}");

            // Downloaded once, then replaced by hand.
            let (temp, vae) = folder_with_vae(&[Z_IMAGE]);
            write(&vae, 9);
            delete_image_model(temp.path(), &id, &[]).expect("delete");
            assert!(vae.exists(), "{id}");
        }
    }

    const TEXT_ENCODER: &str = "Qwen3-4B-Instruct-2507-Q4_K_M.gguf";

    /// What an older version left of Z-Image: its text encoder and VAE, without a note, beside these files.
    fn left_behind(files: &[&str]) -> tempfile::TempDir {
        let (temp, _) = folder_with_vae(files);
        let encoder = families::component_by_id("qwen3-4b-instruct").expect("a component");
        assert_eq!(encoder.filename, TEXT_ENCODER);
        let file = File::create(temp.path().join(TEXT_ENCODER)).expect("create");
        file.set_len(encoder.size).expect("size");
        fs::remove_file(temp.path().join(FETCHED_FILE)).expect("no note");
        temp
    }

    fn unused(dir: &Path, in_flight: &[String]) -> Vec<&'static str> {
        let parts = unused_parts(dir, in_flight).expect("folder");
        parts.iter().map(|part| part.filename).collect()
    }

    #[test]
    fn parts_that_no_model_needs_are_listed() {
        let vae = shared_vae().filename;
        let temp = left_behind(&[]);
        assert_eq!(unused(temp.path(), &[]), [vae, TEXT_ENCODER]);
        assert_eq!(families::families_with(TEXT_ENCODER), ["Z-Image"]);
        // Chroma needs only the VAE.
        assert_eq!(unused(left_behind(&[CHROMA]).path(), &[]), [TEXT_ENCODER]);
        assert!(unused(&temp.path().join("missing"), &[]).is_empty());
    }

    #[test]
    fn a_part_is_not_listed_while_a_model_needs_it() {
        let nothing: [&str; 0] = [];
        for file in [
            Z_IMAGE.to_owned(),
            format!("{Z_IMAGE}{UNVERIFIED}"),
            format!("{Z_IMAGE}{UNVERIFIED}{PARTIAL}"),
            format!("z-image-other.gguf{PARTIAL}"),
        ] {
            assert_eq!(unused(left_behind(&[&file]).path(), &[]), nothing, "{file}");
        }
        let temp = left_behind(&[]);
        let staged = |name: &str| format!("{name}{UNVERIFIED}");
        let running = [staged(TEXT_ENCODER), staged(shared_vae().filename)];
        assert_eq!(unused(temp.path(), &running), nothing);
        assert_eq!(unused(temp.path(), &[Z_IMAGE.to_owned()]), nothing);
    }

    #[test]
    fn a_model_draggy_cannot_place_yet_keeps_every_part() {
        for file in ["mystery.gguf", "mystery.gguf.download"] {
            assert!(
                unused(left_behind(&[file]).path(), &[]).is_empty(),
                "{file}"
            );
        }
        assert_eq!(
            unused(left_behind(&["mystery.safetensors"]).path(), &[]).len(),
            2
        );
    }

    #[test]
    fn only_a_real_file_with_the_size_of_a_part_is_listed() {
        let temp = left_behind(&["notes.txt", "my-vae.safetensors"]);
        let vae = temp.path().join(shared_vae().filename);
        write(&vae, 9);
        assert_eq!(unused(temp.path(), &[]), [TEXT_ENCODER]);
        #[cfg(unix)]
        {
            let elsewhere = tempfile::tempdir().expect("temp dir");
            let own = elsewhere.path().join("own.safetensors");
            let file = File::create(&own).expect("create");
            file.set_len(shared_vae().size).expect("size");
            fs::remove_file(&vae).expect("remove");
            std::os::unix::fs::symlink(&own, &vae).expect("link");
            assert_eq!(unused(temp.path(), &[]), [TEXT_ENCODER]);
        }
    }

    #[test]
    fn a_part_that_is_needed_by_now_stays() {
        let vae = shared_vae().filename;
        let offered = [vae.to_owned(), TEXT_ENCODER.to_owned()];
        let remove = |dir: &Path, in_flight: &[String], offered: &[String]| {
            remove_unused_parts(dir, in_flight, offered, |path| fs::remove_file(path))
                .expect("folder")
        };
        let temp = left_behind(&[]);
        assert_eq!(unused(temp.path(), &[]), offered);
        write(&temp.path().join(format!("{CHROMA}{PARTIAL}")), 4);
        assert!(remove(temp.path(), &[], &offered).is_empty());
        assert!(temp.path().join(vae).exists(), "Chroma came in between");
        assert!(!temp.path().join(TEXT_ENCODER).exists());

        let temp = left_behind(&[]);
        let running = [format!("{TEXT_ENCODER}{UNVERIFIED}")];
        // Only what the user was asked about goes, and no other name does anything.
        write(&temp.path().join("notes.txt"), 4);
        let asked = [TEXT_ENCODER.to_owned(), "notes.txt".to_owned()];
        assert!(remove(temp.path(), &running, &asked).is_empty());
        for name in [vae, TEXT_ENCODER, "notes.txt"] {
            assert!(temp.path().join(name).exists(), "{name}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_removed_is_named_and_the_rest_goes() {
        let vae = shared_vae().filename;
        let temp = left_behind(&[]);
        let failed = remove_unused_parts(
            temp.path(),
            &[],
            &[vae.to_owned(), TEXT_ENCODER.to_owned()],
            |path| {
                if path.ends_with(vae) {
                    return Err(std::io::Error::other("in use"));
                }
                fs::remove_file(path)
            },
        );
        assert_eq!(failed.expect("folder"), [vae]);
        assert_eq!(unused(temp.path(), &[]), [vae]);
    }

    #[test]
    fn a_note_that_could_not_be_read_is_never_saved_over() {
        for note in [FETCHED_FILE, FAMILY_FILE] {
            let (temp, vae) = folder_with_vae(&[FLUX]);
            let path = temp.path().join(note);
            let _ = fs::remove_file(&path);
            // A folder in its place can't be read on any system.
            fs::create_dir(&path).expect("a folder");

            assert!(delete_image_model(temp.path(), &format!("file:{FLUX}"), &[]).is_err());
            assert!(temp.path().join(FLUX).exists() && vae.exists(), "{note}");
            assert_eq!(
                record_fetched(temp.path(), CHROMA, true).is_err(),
                note == FETCHED_FILE
            );
            assert_eq!(
                record_family(temp.path(), CHROMA, Some("chroma")).is_err(),
                note == FAMILY_FILE
            );
            assert!(path.is_dir());
        }
    }

    #[test]
    fn with_damaged_notes_a_model_goes_and_every_part_stays() {
        for note in [FETCHED_FILE, FAMILY_FILE] {
            let (temp, vae) = folder_with_vae(&[FLUX]);
            fs::write(temp.path().join(note), "{\"cut of").expect("write");
            delete(temp.path(), FLUX);
            assert!(vae.exists(), "{note}");

            // Also after a new note was begun, and the damaged one is still there to look at.
            record_fetched(temp.path(), shared_vae().filename, true).expect("record");
            record_family(temp.path(), "odd.gguf", Some("chroma")).expect("record");
            let copy = temp.path().join(format!("{note}.damaged-1"));
            assert_eq!(fs::read_to_string(copy).expect("kept"), "{\"cut of");
            if note == FAMILY_FILE {
                write(&temp.path().join(FLUX), 4);
                delete(temp.path(), FLUX);
                assert!(vae.exists());
                assert!(unused(temp.path(), &[]).is_empty());
            }
        }
    }

    #[test]
    fn a_family_this_version_does_not_know_keeps_every_part() {
        let (temp, vae) = folder_with_vae(&[FLUX, "odd.safetensors"]);
        record_family(temp.path(), "odd.safetensors", Some("from-a-newer-version"))
            .expect("record");
        assert!(unused(temp.path(), &[]).is_empty());
        delete(temp.path(), FLUX);
        assert!(vae.exists());
    }

    #[test]
    fn an_id_that_names_no_model_deletes_nothing() {
        let (temp, vae) = folder_with_vae(&[FLUX, "notes.txt"]);
        let vae_id = format!("file:{}", shared_vae().filename);
        let outside = format!("file:sub/{FLUX}");
        for id in ["file:fetched.json", "file:notes.txt", &vae_id, &outside] {
            assert!(
                !delete_image_model(temp.path(), id, &[]).expect("read"),
                "{id}"
            );
        }
        for name in [FLUX, "notes.txt", FETCHED_FILE] {
            assert!(temp.path().join(name).exists(), "{name}");
        }
        assert!(vae.exists());
    }

    #[test]
    fn a_file_of_the_user_with_the_name_of_a_catalogue_model_stays() {
        let (temp, _) = folder_with_vae(&[]);
        let own = temp.path().join(Z_IMAGE);
        write(&own, 9);
        assert!(delete_image_model(temp.path(), "z-image-turbo-q3", &[]).expect("delete"));
        assert_eq!(size_of(&own), 9);
    }

    #[test]
    fn a_part_that_was_half_removed_counts_as_the_users_own() {
        let (temp, vae) = folder_with_vae(&[FLUX]);
        let stops = |_: &Path| Err(std::io::Error::other("the app was closed"));
        let offered = [shared_vae().filename.to_owned()];
        fs::remove_file(temp.path().join(FLUX)).expect("remove");
        assert_eq!(
            remove_unused_parts(temp.path(), &[], &offered, stops).expect("folder"),
            offered
        );
        write(&temp.path().join(FLUX), 4);
        delete(temp.path(), FLUX);
        assert!(vae.exists());
    }

    #[test]
    fn a_catalogue_model_has_one_file_of_its_own() {
        for entry in CATALOGUE {
            let shared =
                |file: &&ModelFile| families::component_filenames().any(|f| f == file.filename);
            assert_eq!(
                entry.files.iter().filter(shared).count(),
                entry.files.len() - 1
            );
            assert!(!shared(&&entry.files[0]), "{}", entry.id);
        }
    }

    #[tokio::test]
    async fn only_a_file_that_was_downloaded_is_noted_as_such() {
        let temp = tempfile::tempdir().expect("temp dir");
        // SHA-256 of five bytes of 7, as `write` leaves them.
        const SEVENS: &str = "dcaee57a8101f9b948dd74b43f69c82b8c4d2382abee8e60b997a362e888c576";
        let file = |filename| ModelFile {
            role: "vae",
            hf_repo: "x/y",
            repo_path: None,
            filename,
            sha256: SEVENS,
            size: 5,
        };
        write(&temp.path().join("own.gguf"), 5);
        let dir = temp.path().to_path_buf();
        let fetch = move |request: DownloadRequest| {
            let path = dir.join(&request.filename);
            async move {
                write(&path, 5);
                Ok(Downloaded {
                    path,
                    filename: request.filename.clone(),
                })
            }
        };
        let files = [file("own.gguf"), file("fetched.gguf")];
        install_files(&files, temp.path(), &Cancel::new(), fetch, |_| {})
            .await
            .expect("install");
        assert_eq!(
            fetched_files(temp.path()).expect("read"),
            BTreeSet::from(["fetched.gguf".to_owned()])
        );
    }

    /// Five bytes of 7, as `arrives` writes them.
    fn pinned(filename: &'static str) -> ModelFile {
        ModelFile {
            role: "vae",
            hf_repo: "x/y",
            repo_path: None,
            filename,
            sha256: "dcaee57a8101f9b948dd74b43f69c82b8c4d2382abee8e60b997a362e888c576",
            size: 5,
        }
    }

    async fn arrives(request: DownloadRequest) -> Result<Downloaded, DownloadError> {
        let path = request.models_dir.join(&request.filename);
        write(&path, 5);
        Ok(Downloaded {
            path,
            filename: request.filename,
        })
    }

    #[tokio::test]
    async fn a_file_the_user_put_there_is_never_replaced() {
        let temp = tempfile::tempdir().expect("temp dir");
        let own = temp.path().join("own.gguf");
        write(&own, 9);
        let files = [pinned("first.gguf"), pinned("own.gguf")];
        let outcome = install_files(&files, temp.path(), &Cancel::new(), arrives, |_| {}).await;
        let in_the_way = Err(InstallError::InTheWay {
            filename: "own.gguf".to_owned(),
        });
        assert_eq!(outcome, in_the_way);
        assert_eq!(size_of(&own), 9);
        let nothing_fetched = !temp.path().join("first.gguf").exists();
        assert!(nothing_fetched, "it says so before the first download");

        let model = Download {
            url: "https://huggingface.co/x/y".to_owned(),
            filename: "own.gguf".to_owned(),
            size: 5,
            draft: None,
            parts: None,
        };
        let outcome = install_unpinned(temp.path(), &model, &Cancel::new(), arrives).await;
        assert_eq!(outcome, in_the_way);
        assert_eq!(size_of(&own), 9);
    }

    #[tokio::test]
    async fn a_file_the_user_adds_during_the_download_stays() {
        let temp = tempfile::tempdir().expect("temp dir");
        let own = temp.path().join("own.gguf");
        let fetch = |request: DownloadRequest| {
            write(&own, 9);
            arrives(request)
        };
        let files = [pinned("own.gguf")];
        let outcome = install_files(&files, temp.path(), &Cancel::new(), fetch, |_| {}).await;
        assert!(matches!(outcome, Err(InstallError::InTheWay { .. })));
        assert_eq!(size_of(&own), 9);
        assert!(!temp.path().join("own.gguf.unverified").exists());
    }

    #[tokio::test]
    async fn an_unfinished_download_is_no_file_in_the_way() {
        let temp = tempfile::tempdir().expect("temp dir");
        write(&temp.path().join("part.gguf.unverified"), 3);
        write(&temp.path().join("part.gguf.unverified.download"), 3);
        let files = [pinned("part.gguf")];
        install_files(&files, temp.path(), &Cancel::new(), arrives, |_| {})
            .await
            .expect("install");
        assert_eq!(size_of(&temp.path().join("part.gguf")), 5);
    }

    /// A server that sends three of the five bytes and then nothing more, until it is asked for the rest.
    #[derive(Default)]
    struct Stalls {
        asked_from: Mutex<Vec<Option<String>>>,
        goes_on: Arc<tokio::sync::Notify>,
    }

    struct Bytes(Vec<Vec<u8>>, Option<Arc<tokio::sync::Notify>>);

    impl Body for Bytes {
        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
            if self.0.len() == 1
                && let Some(goes_on) = self.1.take()
            {
                goes_on.notified().await;
            }
            Ok(self.0.pop())
        }
    }

    impl HttpClient for Stalls {
        type Body = Bytes;

        async fn get(
            &self,
            _url: &str,
            headers: &[(String, String)],
            _stall: Option<Duration>,
        ) -> Result<Reply<Bytes>, TransportError> {
            let range = headers.iter().find(|(name, _)| name == "Range");
            let from = range.map(|(_, value)| value.clone());
            let (status, header, body) = match &from {
                None => (
                    200,
                    ("content-length", "5"),
                    Bytes(vec![vec![7; 2], vec![7; 3]], Some(self.goes_on.clone())),
                ),
                Some(_) => (
                    206,
                    ("content-range", "bytes 3-4/5"),
                    Bytes(vec![vec![7; 2]], None),
                ),
            };
            self.asked_from.lock().expect("lock").push(from);
            Ok(Reply {
                status,
                headers: [(header.0.to_owned(), header.1.to_owned())].into(),
                body,
            })
        }
    }

    /// Two downloads that share `part.gguf`, the first of them stopped in the middle of it.
    struct Pair {
        temp: tempfile::TempDir,
        server: Arc<Downloader<Stalls, SystemEnv>>,
        goes_on: Arc<tokio::sync::Notify>,
        first: tokio::task::JoinHandle<Result<(), InstallError>>,
        first_cancel: Cancel,
    }

    async fn install_part(
        dir: PathBuf,
        server: Arc<Downloader<Stalls, SystemEnv>>,
        cancel: Cancel,
        on_progress: impl FnMut(InstallProgress),
    ) -> Result<(), InstallError> {
        let fetch = |request| server.download(request, |_| {});
        install_files(&[pinned("part.gguf")], &dir, &cancel, fetch, on_progress).await
    }

    impl Pair {
        async fn start() -> Self {
            let temp = tempfile::tempdir().expect("temp dir");
            let stalls = Stalls::default();
            let goes_on = Arc::clone(&stalls.goes_on);
            let server = Arc::new(Downloader::new(stalls, SystemEnv));
            let first_cancel = Cancel::new();
            let first = tokio::spawn(install_part(
                temp.path().to_owned(),
                Arc::clone(&server),
                first_cancel.clone(),
                |_| {},
            ));
            let partial = temp.path().join("part.gguf.unverified.download");
            while size_of(&partial) < 3 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Self {
                temp,
                server,
                goes_on,
                first,
                first_cancel,
            }
        }

        fn second(
            &self,
            cancel: &Cancel,
            on_progress: impl FnMut(InstallProgress) + Send + 'static,
        ) -> tokio::task::JoinHandle<Result<(), InstallError>> {
            tokio::spawn(install_part(
                self.temp.path().to_owned(),
                Arc::clone(&self.server),
                cancel.clone(),
                on_progress,
            ))
        }
    }

    async fn ends<T>(task: tokio::task::JoinHandle<T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("it ends")
            .expect("no panic")
    }

    #[tokio::test]
    async fn two_downloads_that_share_a_part_both_finish() {
        let pair = Pair::start().await;
        let second = pair.second(&Cancel::new(), |_| {});
        tokio::time::sleep(Duration::from_millis(20)).await;
        pair.goes_on.notify_one();
        assert_eq!(ends(pair.first).await, Ok(()));
        assert_eq!(ends(second).await, Ok(()));
        assert_eq!(size_of(&pair.temp.path().join("part.gguf")), 5);
    }

    #[tokio::test]
    async fn cancelling_one_download_lets_the_other_go_on_with_the_part() {
        let pair = Pair::start().await;
        let second = pair.second(&Cancel::new(), |_| {});
        tokio::time::sleep(Duration::from_millis(20)).await;
        pair.first_cancel.cancel();
        assert_eq!(ends(pair.first).await, Err(InstallError::Cancelled));
        assert_eq!(ends(second).await, Ok(()));
        assert_eq!(size_of(&pair.temp.path().join("part.gguf")), 5);
    }

    #[tokio::test]
    async fn cancelling_the_download_that_waits_leaves_the_other_alone() {
        let pair = Pair::start().await;
        let cancel = Cancel::new();
        let (report, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let second = pair.second(&cancel, move |progress| {
            let _ = report.send((progress.stage, progress.completed));
        });
        let heard = tokio::time::timeout(Duration::from_secs(10), reports.recv()).await;
        assert_eq!(heard, Ok(Some(("model-wait", 3))), "it shows how far it is");
        cancel.cancel();
        assert_eq!(ends(second).await, Err(InstallError::Cancelled));
        pair.goes_on.notify_one();
        assert_eq!(ends(pair.first).await, Ok(()));
    }

    #[tokio::test]
    async fn two_models_with_one_file_name_do_not_replace_each_other() {
        let temp = tempfile::tempdir().expect("temp dir");
        let model = |size| Download {
            url: format!("https://huggingface.co/x/{size}"),
            filename: "model.gguf".to_owned(),
            size,
            draft: None,
            parts: None,
        };
        let slowly = |request| async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            arrives(request).await
        };
        let cancel = Cancel::new();
        let (five, nine) = (model(5), model(9));
        let (first, second) = tokio::join!(
            install_unpinned(temp.path(), &five, &cancel, slowly),
            install_unpinned(temp.path(), &nine, &cancel, slowly),
        );
        assert_eq!(first, Ok(()));
        assert!(matches!(second, Err(InstallError::InTheWay { .. })));
    }

    #[tokio::test]
    async fn cancel_works_while_a_file_is_being_checked() {
        const SIZE: u64 = 64 << 20;
        let temp = tempfile::tempdir().expect("temp dir");
        let dir = temp.path().to_path_buf();
        let fetch = move |request: DownloadRequest| {
            let path = dir.join(&request.filename);
            async move {
                File::create(&path)?.set_len(SIZE)?;
                Ok(Downloaded {
                    path,
                    filename: request.filename.clone(),
                })
            }
        };
        let file = ModelFile {
            filename: "big.gguf",
            size: SIZE,
            ..shared_vae()
        };
        let cancel = Cancel::new();
        let checking = Arc::new(tokio::sync::Notify::new());
        // The test has one async thread, so this task only runs when the check leaves it free.
        let button = tokio::spawn({
            let (cancel, checking) = (cancel.clone(), Arc::clone(&checking));
            async move {
                checking.notified().await;
                cancel.cancel();
            }
        });
        let outcome = install_files(&[file], temp.path(), &cancel, fetch, |progress| {
            if progress.stage == "model-verify" {
                checking.notify_one();
            }
        })
        .await;
        assert_eq!(outcome, Err(InstallError::Cancelled));
        button.await.expect("the button");
        let left = fs::read_dir(temp.path()).expect("folder").count();
        assert_eq!(left, 0, "nothing of a cancelled file stays");
    }

    #[tokio::test]
    async fn a_cancelled_install_fetches_no_further_file() {
        let temp = tempfile::tempdir().expect("temp dir");
        let cancel = Cancel::new();
        cancel.cancel();
        let fetch = |_: DownloadRequest| async { Err(DownloadError::Status(500)) };
        let outcome = install_files(&[shared_vae()], temp.path(), &cancel, fetch, |_| {}).await;
        assert_eq!(outcome, Err(InstallError::Cancelled));
    }

    #[test]
    fn loras_list_by_name_only_for_model_extensions() {
        let temp = tempfile::tempdir().expect("temp dir");
        write(&temp.path().join("style.safetensors"), 1);
        write(&temp.path().join("readme.md"), 1);
        let loras = list_loras(temp.path());
        assert_eq!(loras.len(), 1);
        assert_eq!(loras[0]["name"], "style");
    }
}
