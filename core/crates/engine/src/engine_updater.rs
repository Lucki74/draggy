//! Keeps the llama.cpp engine current. A check looks for a newer build of the kind installed. With automatic updates
//! on and no server running from the engine folder it downloads, probes and swaps that build in, deleting the old one;
//! otherwise it only reports it. The background timers belong to the shell.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};

use crate::binary_manager::{
    BinaryError, Downloader, Extractor, GpuProfile, Release, RunnerOptions, Toolkit, build_number,
    detect_gpu_runner, detect_gpu_runner_with, download_engine, engine_environment, gpu_profile,
    iso_from_ms, make_executable, ms_from_iso, newest_release, pick_release_assets_with,
    read_engine_meta, recover_engine, remove_tree, replace_engine, settled, verifiable,
    write_engine_meta,
};
use crate::card_probe;
use crate::command::{CommandRunner, ProcessSpec};
use crate::platform::{Arch, Os, Platform};

const CHECK_EVERY_MS: i64 = 3 * 24 * 3600 * 1000;
const FAILED_TAG_LIMIT: usize = 20;
const PROBE_TIMEOUT: Duration = Duration::from_millis(30000);

static BUILD_FROM_BANNER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\(build ([0-9]+)").ok());
static BUILD_OLD_BANNER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"version:\s*([0-9]+)\s*\(").ok());

/// Where a check downloads and probes a build before it is swapped in.
fn staging_dir(llama_dir: &Path) -> PathBuf {
    PathBuf::from(format!("{}.update-staging", llama_dir.display()))
}

/// The kind of build a variant names: "cuda-12.4" is "cuda", "rocm-10.0" or "hip" is "rocm", "vulkan" stays "vulkan".
fn kind_of(variant: &str) -> &str {
    match variant.split('-').next().unwrap_or("") {
        "hip" => "rocm",
        other => other,
    }
}

/// The kind of build installed, even for an engine installed before engine.json existed.
pub fn installed_kind(
    platform: &Platform,
    llama_dir: &Path,
    meta: &Map<String, Value>,
    vram_gb: f64,
    nvidia: bool,
) -> String {
    if let Some(variant) = meta.get("variant").and_then(Value::as_str)
        && variant != "adopted"
        && !variant.is_empty()
    {
        return kind_of(variant).to_owned();
    }
    detect_gpu_runner(platform, llama_dir, vram_gb, nvidia)
        .runner_type
        .to_owned()
}

/// Whether `wanted` is the kind of build installed (strict check without driver upgrade).
pub fn keeps_kind(installed: &str, wanted: &str) -> bool {
    keeps_kind_for(installed, wanted, false)
}

/// Whether `wanted` is acceptable for an engine of `installed` kind.
/// Same kind normally passes; with `cuda_upgrade` (x64 Linux or Windows with an NVIDIA driver) a Vulkan or CPU folder
/// takes only CUDA.
pub fn keeps_kind_for(installed: &str, wanted: &str, cuda_upgrade: bool) -> bool {
    let have = kind_of(installed);
    let next = kind_of(wanted);
    if cuda_upgrade && matches!(have, "vulkan" | "cpu") {
        return next == "cuda";
    }
    have == next
}

/// Whether this host can move a Vulkan or CPU folder to CUDA.
fn wants_cuda_upgrade(platform: &Platform, gpu: GpuProfile) -> bool {
    gpu.nvidia && gpu.vram_gb > 0.0 && platform.arch == Arch::X64 && platform.os != Os::MacOs
}

/// What to ask the release picker for so it returns a build of `kind`. A ROCm folder keeps ROCm once its probe said it
/// uses the card; until then a model start probes it first. A Vulkan or CPU folder moves to CUDA with an NVIDIA driver.
/// None for a CPU folder on a PC with a card: a model start replaces it, so an update of it would be wasted.
fn build_for_kind(
    platform: &Platform,
    kind: &str,
    meta: &Map<String, Value>,
    gpu: GpuProfile,
) -> Option<(GpuProfile, RunnerOptions)> {
    let card = GpuProfile {
        vram_gb: gpu.vram_gb.max(1.0),
        nvidia: false,
        cuda13: false,
    };
    let repaired_at_start = meta.get("variant").and_then(Value::as_str) == Some("cpu")
        && gpu.vram_gb > 0.0
        && !(platform.os == Os::Windows && platform.arch == Arch::Arm64);
    Some(match kind {
        "vulkan" | "cpu" if wants_cuda_upgrade(platform, gpu) => (gpu, RunnerOptions::default()),
        "cpu" if repaired_at_start => return None,
        "vulkan" => (card, RunnerOptions::default()),
        "rocm" if card_probe::recorded(meta) == Some(true) => (card, RunnerOptions { rocm: true }),
        "cpu" => (
            GpuProfile {
                vram_gb: 0.0,
                ..gpu
            },
            RunnerOptions::default(),
        ),
        _ => (gpu, RunnerOptions::current()),
    })
}

/// Whether `meta` describes a `llama.cpp` build that this updater may replace.
/// Absent or empty `source` stays compatible with existing `engine.json` files.
pub fn is_llama_cpp_source(meta: &Map<String, Value>) -> bool {
    match meta.get("source").and_then(Value::as_str) {
        None | Some("") | Some("llama.cpp") => !meta
            .get("variant")
            .and_then(Value::as_str)
            .is_some_and(|v| v.starts_with("draggy-engine")),
        Some(_) => false,
    }
}

/// Reads the build number from `--version` output, old ("version: 6789 (abc)") or new ("version: 0.25.1 (build 11146, commit abc)"). 0 when absent or from `draggy-engine`.
pub fn parse_build(output: &str) -> u64 {
    if output.to_ascii_lowercase().contains("draggy-engine") {
        return 0;
    }
    let from_banner = BUILD_FROM_BANNER
        .as_ref()
        .and_then(|re| re.captures(output))
        .and_then(|captures| captures.get(1))
        .and_then(|m| m.as_str().parse::<u64>().ok());
    let from_old = || {
        BUILD_OLD_BANNER
            .as_ref()
            .and_then(|re| re.captures(output))
            .and_then(|captures| captures.get(1))
            .and_then(|m| m.as_str().parse::<u64>().ok())
    };
    from_banner.or_else(from_old).unwrap_or(0)
}

/// What `llama-server --version` said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineProbe {
    pub ok: bool,
    pub build: u64,
    pub is_draggy_engine: bool,
}

/// Runs `llama-server --version` from its own folder: it loads every backend library, so a build that cannot start here
/// fails now rather than when a model loads.
pub async fn probe_engine(
    runner: &impl CommandRunner,
    binary: &Path,
    env: &[(String, String)],
) -> EngineProbe {
    let spec = ProcessSpec {
        program: binary.to_path_buf(),
        args: vec!["--version".to_owned()],
        cwd: binary.parent().map(Path::to_path_buf),
        env: Some(env.to_vec()),
        timeout: PROBE_TIMEOUT,
    };
    match runner.run(spec).await {
        Some(output) => {
            let text = format!("{}\n{}", output.stdout, output.stderr);
            EngineProbe {
                ok: output.success && text.contains("version:"),
                build: parse_build(&text),
                is_draggy_engine: text.to_ascii_lowercase().contains("draggy-engine"),
            }
        }
        None => EngineProbe {
            ok: false,
            build: 0,
            is_draggy_engine: false,
        },
    }
}

/// The environment for running `binary`: the app's own variables, with the GPU runner's paths in front.
pub fn engine_env(
    platform: &Platform,
    user_data: &Path,
    vram_gb: f64,
    binary: &Path,
    nvidia: bool,
) -> Vec<(String, String)> {
    let engine = engine_environment(platform, user_data, vram_gb, Some(binary), nvidia);
    let wanted: HashSet<String> = engine
        .env
        .iter()
        .map(|(key, _)| key.to_uppercase())
        .collect();
    let mut env: Vec<(String, String)> = platform
        .env
        .entries()
        .filter(|(key, _)| !wanted.contains(&key.to_uppercase()))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    env.extend(engine.env);
    env
}

/// What a check decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    NoEngine,
    Recent,
    Current {
        tag: Option<String>,
    },
    /// A newer build is out and was left alone: automatic updates are off or a server runs from the engine folder.
    Available {
        tag: String,
    },
    Installed {
        tag: String,
        variant: String,
    },
    Failed {
        tag: String,
        error: String,
    },
}

/// Looks for a newer build of the installed kind, at most every three days unless `force`. A newer build is recorded in
/// engine.json with its files, and swapped in when `may_install` says so; the shell answers with the switch and whether a
/// server runs from the engine folder. It is asked again just before the swap.
#[allow(clippy::too_many_arguments)]
pub async fn check_for_update<R, D, X, F, Fut>(
    kit: &Toolkit<'_, R, D, X>,
    platform: &Platform,
    user_data: &Path,
    vram_gb: f64,
    nvidia: bool,
    force: bool,
    may_install: F,
    now: i64,
) -> Result<UpdateStatus, BinaryError>
where
    R: CommandRunner,
    D: Downloader,
    X: Extractor,
    F: Fn() -> Fut,
    Fut: Future<Output = bool>,
{
    let llama_dir = platform.engine_dir(user_data);
    let stage = staging_dir(&llama_dir);
    recover_engine(platform, user_data).await;
    let mut meta = read_engine_meta(&llama_dir);
    if !is_llama_cpp_source(&meta) {
        return Ok(UpdateStatus::Current {
            tag: meta.get("tag").and_then(Value::as_str).map(str::to_owned),
        });
    }
    let recorded: Option<Release> = meta
        .get("available")
        .and_then(|value| serde_json::from_value(value.clone()).ok());
    // A check killed mid-download leaves its folder; only a build kept for a later swap stays.
    if staged_tag(platform, &stage)
        .is_none_or(|tag| Some(&tag) != recorded.as_ref().map(|r| &r.tag_name))
        && let Err(error) = remove_tree(&stage)
    {
        tracing::warn!(target: "engine.update", kind = ?error.kind(), "update staging folder not removed");
    }
    let server_path = llama_dir.join(platform.server_name());
    if !server_path.exists() {
        return Ok(UpdateStatus::NoEngine);
    }
    let last_check = meta
        .get("lastCheck")
        .and_then(Value::as_str)
        .and_then(ms_from_iso)
        .unwrap_or(0);
    let recent = !force && now - last_check < CHECK_EVERY_MS;
    if recent && recorded.is_none() {
        return Ok(UpdateStatus::Recent);
    }
    // After a failed install the build is tried again at the next three-day check, or at once when the user presses
    // Install (`force`), so a build that keeps failing is not downloaded at every check.
    if recent
        && meta.contains_key("failedAt")
        && let Some(entry) = &recorded
    {
        return Ok(UpdateStatus::Failed {
            tag: entry.tag_name.clone(),
            error: "the last install of this build failed".to_owned(),
        });
    }

    let gpu = gpu_profile(kit.runner, vram_gb, nvidia).await;
    let cuda_upgrade = wants_cuda_upgrade(platform, gpu);
    let checked = |meta: &mut Map<String, Value>, fetched: bool| {
        if fetched {
            meta.insert("lastCheck".to_owned(), Value::from(iso_from_ms(now)));
        }
        write_engine_meta(&llama_dir, meta);
    };
    let unchanged = |tag: Option<String>, fetched: bool| {
        if !fetched {
            UpdateStatus::Recent
        } else {
            UpdateStatus::Current { tag }
        }
    };
    let kind = installed_kind(platform, &llama_dir, &meta, vram_gb, nvidia);
    let Some((profile, options)) = build_for_kind(platform, &kind, &meta, gpu) else {
        return Ok(UpdateStatus::Recent);
    };
    let pick_with_failed = |entry: &Release, failed: &[String]| {
        let picked =
            pick_release_assets_with(platform.os, platform.arch, &entry.assets, &profile, options);
        let allowed = !entry.draft
            && build_number(&entry.tag_name) > 0
            && !failed.contains(&entry.tag_name)
            && settled(entry.published_at.as_deref(), now)
            && verifiable(&picked, now)
            && picked
                .variant
                .as_deref()
                .is_some_and(|variant| keeps_kind_for(&kind, variant, cuda_upgrade));
        allowed.then(|| Release {
            assets: [picked.main, picked.extra]
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            ..entry.clone()
        })
    };
    let cached_release = if recent {
        // A build found inside the three days is taken from the record without fetching the list,
        // unless hardware or failed-tag state changed so the recorded assets no longer fit.
        let failed = failed_tags(&meta);
        recorded
            .as_ref()
            .and_then(|entry| pick_with_failed(entry, &failed))
    } else {
        None
    };
    let fetched = cached_release.is_none();
    let found_release = if let Some(entry) = cached_release {
        Some(entry)
    } else {
        // Read up to RELEASE_PAGES (#382).
        let failed = failed_tags(&meta);
        let matched = newest_release(kit.downloader, kit.policy, |entry| {
            pick_with_failed(entry, &failed).is_some()
        })
        .await?;
        meta = read_engine_meta(&llama_dir);
        let failed = failed_tags(&meta);
        matched.and_then(|entry| pick_with_failed(&entry, &failed))
    };
    meta.remove("available");
    meta.remove("failedAt");
    let Some(release) = found_release else {
        checked(&mut meta, fetched);
        return Ok(unchanged(None, fetched));
    };
    let have_build = match meta
        .get("tag")
        .and_then(Value::as_str)
        .map_or(0, build_number)
    {
        0 => {
            let probe = probe_engine(
                kit.runner,
                &server_path,
                &engine_env(platform, user_data, vram_gb, &server_path, nvidia),
            )
            .await;
            if probe.is_draggy_engine {
                checked(&mut meta, fetched);
                return Ok(UpdateStatus::Current {
                    tag: meta.get("tag").and_then(Value::as_str).map(str::to_owned),
                });
            }
            probe.build
        }
        build => build,
    };
    if build_number(&release.tag_name) <= have_build {
        checked(&mut meta, fetched);
        let tag = meta
            .get("tag")
            .and_then(Value::as_str)
            .map_or_else(|| format!("b{have_build}"), str::to_owned);
        return Ok(unchanged(Some(tag), fetched));
    }
    // Only this machine's files are kept, so a later check can install it without the 8.8 MB list.
    meta.insert(
        "available".to_owned(),
        serde_json::to_value(&release).unwrap_or(Value::Null),
    );
    let tag = release.tag_name.clone();
    if !may_install().await {
        checked(&mut meta, fetched);
        return Ok(UpdateStatus::Available { tag });
    }

    tracing::info!(
        target: "engine.update",
        tag = tag.as_str(),
        have_build,
        kind = kind.as_str(),
        "installing engine update"
    );
    let installed = install_release(
        kit,
        platform,
        user_data,
        &stage,
        &release,
        (profile, options),
        vram_gb,
        nvidia,
        &meta,
        &may_install,
        now,
    )
    .await;
    match installed {
        Ok(Some((tag, variant))) => {
            if let Err(error) = remove_tree(&stage) {
                tracing::warn!(target: "engine.update", kind = ?error.kind(), "update staging folder not removed");
            }
            Ok(UpdateStatus::Installed { tag, variant })
        }
        Ok(None) => {
            tracing::info!(target: "engine.update", tag = tag.as_str(), "the engine was in use or replaced during the download; the build waits for the next check");
            // Read again: a model-start repair may have rewritten engine.json meanwhile.
            let mut latest = read_engine_meta(&llama_dir);
            latest.insert(
                "available".to_owned(),
                serde_json::to_value(&release).unwrap_or(Value::Null),
            );
            checked(&mut latest, fetched);
            Ok(UpdateStatus::Available { tag })
        }
        Err(error) => {
            tracing::warn!(target: "engine.update", error = %error, "engine update skipped");
            if let Err(error) = remove_tree(&stage) {
                tracing::warn!(target: "engine.update", kind = ?error.kind(), "update staging folder not removed");
            }
            let mut latest = read_engine_meta(&llama_dir);
            if matches!(
                error,
                BinaryError::NoGpuBackend(_) | BinaryError::DoesNotStart(_)
            ) {
                latest.remove("available");
                latest.remove("failedAt");
                let mut list = failed_tags(&latest);
                list.push(tag.clone());
                latest.insert("failedTags".to_owned(), tags_value(&list));
            } else {
                // Keep the found release recorded so Install can retry it.
                latest.insert(
                    "available".to_owned(),
                    serde_json::to_value(&release).unwrap_or(Value::Null),
                );
                latest.insert("failedAt".to_owned(), Value::from(iso_from_ms(now)));
            }
            checked(&mut latest, fetched);
            Ok(UpdateStatus::Failed {
                tag,
                error: error.to_string(),
            })
        }
    }
}

/// The tag of a probed build kept in `stage` for a later swap.
fn staged_tag(platform: &Platform, stage: &Path) -> Option<String> {
    let built = stage.join("engine");
    if !built.join(platform.server_name()).exists() {
        return None;
    }
    read_engine_meta(&built)
        .get("tag")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Downloads a release into `stage` unless a probed copy waits there, checks that it starts, and swaps it in for the
/// engine the way setup does. None when `may_install` now says no: the build stays in `stage` without its archives.
#[allow(clippy::too_many_arguments)]
async fn install_release<R, D, X, F, Fut>(
    kit: &Toolkit<'_, R, D, X>,
    platform: &Platform,
    user_data: &Path,
    stage: &Path,
    release: &Release,
    (profile, options): (GpuProfile, RunnerOptions),
    vram_gb: f64,
    nvidia: bool,
    meta: &Map<String, Value>,
    may_install: &F,
    now: i64,
) -> Result<Option<(String, String)>, BinaryError>
where
    R: CommandRunner,
    D: Downloader,
    X: Extractor,
    F: Fn() -> Fut,
    Fut: Future<Output = bool>,
{
    let out_dir = stage.join("engine");
    if staged_tag(platform, stage).as_deref() != Some(release.tag_name.as_str()) {
        remove_tree(stage)?;
        let downloaded = download_engine(
            kit,
            platform,
            stage,
            profile,
            options,
            Some(release),
            false,
            &|_| {},
        )
        .await?;
        let staged_server = out_dir.join(platform.server_name());
        // Pass `options` so an unprobed staged ROCm folder (no `usesCard` yet for the new tag) is not read as cpu.
        let runner_type =
            detect_gpu_runner_with(platform, &out_dir, vram_gb, nvidia, options).runner_type;
        let wants_gpu =
            vram_gb > 0.0 && !downloaded.variant.starts_with("cpu") && platform.os != Os::MacOs;
        if wants_gpu && runner_type == "cpu" {
            return Err(BinaryError::NoGpuBackend(downloaded.tag));
        }
        make_executable(&staged_server, platform.os)?;
        let env = engine_env(platform, user_data, vram_gb, &staged_server, nvidia);
        if !probe_engine(kit.runner, &staged_server, &env).await.ok {
            return Err(BinaryError::DoesNotStart(downloaded.tag));
        }
        // Leave `usesCard` unset on the new build: for Windows ROCm, the next model start runs card_probe on the new tag.
        let mut record = Map::new();
        record.insert("tag".to_owned(), Value::from(downloaded.tag));
        record.insert("variant".to_owned(), Value::from(downloaded.variant));
        record.insert("failedTags".to_owned(), tags_value(&failed_tags(meta)));
        write_engine_meta(&out_dir, &record);
    }
    // A model started during the download: Windows would refuse to move its folder.
    if !may_install().await {
        if let Err(error) = remove_tree(&stage.join("_work")) {
            tracing::warn!(target: "engine.update", kind = ?error.kind(), "downloaded archives not removed");
        }
        return Ok(None);
    }
    // A model-start repair may have replaced the folder during the download; this build was picked for the old one.
    let live = read_engine_meta(&platform.engine_dir(user_data));
    if ["tag", "variant"]
        .iter()
        .any(|key| live.get(*key) != meta.get(*key))
    {
        remove_tree(stage)?;
        return Ok(None);
    }
    let mut record = read_engine_meta(&out_dir);
    record.insert("installedAt".to_owned(), Value::from(iso_from_ms(now)));
    record.insert("lastCheck".to_owned(), Value::from(iso_from_ms(now)));
    write_engine_meta(&out_dir, &record);
    let tag = record
        .get("tag")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let variant = record
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    replace_engine(platform, user_data, &out_dir).await?;
    tracing::info!(target: "engine.update", tag = tag.as_str(), "engine updated");
    Ok(Some((tag, variant)))
}

/// The tags a build was refused for, as the list in engine.json.
fn failed_tags(meta: &Map<String, Value>) -> Vec<String> {
    meta.get("failedTags")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The last twenty failed tags as a JSON array.
fn tags_value(tags: &[String]) -> Value {
    let start = tags.len().saturating_sub(FAILED_TAG_LIMIT);
    Value::Array(
        tags[start..]
            .iter()
            .map(|tag| Value::from(tag.clone()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_keeps_its_kind_and_moves_to_cuda_with_nvidia() {
        assert!(keeps_kind("cuda-12.4", "cuda-13.1"));
        assert!(keeps_kind("rocm", "rocm-7.1"));
        assert!(keeps_kind("hip", "rocm-7.1"));
        assert!(keeps_kind("vulkan", "vulkan"));
        assert!(!keeps_kind("cuda-12", "vulkan"));
        assert!(!keeps_kind("rocm", "vulkan"));
        assert!(!keeps_kind("vulkan", "cuda-12.4"));
        assert!(!keeps_kind("cpu", "vulkan"));
        assert!(!keeps_kind("vulkan", "cpu"));
        // Vulkan or CPU moves to CUDA once an NVIDIA driver is present.
        assert!(keeps_kind_for("vulkan", "cuda-12.4", true));
        assert!(keeps_kind_for("cpu", "cuda-12.8", true));
        assert!(!keeps_kind_for("vulkan", "vulkan", true));
        assert!(!keeps_kind_for("cpu", "cpu", true));
        assert!(!keeps_kind_for("rocm", "cuda-12.4", true));
        assert!(keeps_kind_for("rocm", "rocm-7.1", true));
        assert!(!keeps_kind_for("vulkan", "cuda-12.4", false));
    }

    #[test]
    fn the_build_is_read_from_both_banner_formats() {
        assert_eq!(
            parse_build("version: 0.25.1 (build 11146, commit a1b2c3)\nbuilt with gcc"),
            11146
        );
        assert_eq!(parse_build("version: 6789 (a1b2c3)\nbuilt with MSVC"), 6789);
        assert_eq!(parse_build("usage: llama-server"), 0);
        // A draggy-engine banner must never be compared against llama.cpp build numbers.
        assert_eq!(
            parse_build("draggy-engine version: 0.1.0 (build 42, commit abc)"),
            0
        );
        assert_eq!(parse_build("DRAGGY-ENGINE version: 99999 (abc)"), 0);
    }

    #[test]
    fn mismatched_engine_source_is_refused() {
        let mut meta = Map::new();
        assert!(is_llama_cpp_source(&meta));

        meta.insert("source".to_owned(), Value::from(""));
        assert!(is_llama_cpp_source(&meta));

        meta.insert("source".to_owned(), Value::from("llama.cpp"));
        meta.insert("variant".to_owned(), Value::from("cuda-12.4"));
        assert!(is_llama_cpp_source(&meta));

        meta.insert("source".to_owned(), Value::from("draggy-engine"));
        assert!(!is_llama_cpp_source(&meta));

        meta.insert("source".to_owned(), Value::from("unknown"));
        assert!(!is_llama_cpp_source(&meta));

        meta.remove("source");
        meta.insert("variant".to_owned(), Value::from("draggy-engine-cuda"));
        assert!(!is_llama_cpp_source(&meta));
    }

    #[tokio::test]
    async fn probe_detects_draggy_engine_banner_without_meta() {
        use crate::command::CommandOutput;
        struct FakeRunner(&'static str);
        impl CommandRunner for FakeRunner {
            async fn run(&self, _spec: ProcessSpec) -> Option<CommandOutput> {
                Some(CommandOutput {
                    success: true,
                    stdout: self.0.to_owned(),
                    stderr: String::new(),
                })
            }
        }

        let probe = probe_engine(
            &FakeRunner("draggy-engine version: 0.1.0 (build 42)"),
            Path::new("draggy-engine"),
            &[],
        )
        .await;
        assert!(probe.is_draggy_engine);
        assert_eq!(probe.build, 0);

        let llama = probe_engine(
            &FakeRunner("version: 0.25.1 (build 11146, commit abc)"),
            Path::new("llama-server"),
            &[],
        )
        .await;
        assert!(!llama.is_draggy_engine);
        assert_eq!(llama.build, 11146);
    }
}
