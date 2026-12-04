//! Keeps the llama.cpp engine current. A check looks for a newer build of the kind installed. With automatic updates
//! on and no server running from the engine folder it downloads, probes and swaps that build in, deleting the old one;
//! otherwise it only reports it. The background timers belong to the shell.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};

use crate::binary_manager::{
    BinaryError, Downloader, Extractor, GpuProfile, RELEASES_URL, Release, RunnerOptions, Toolkit,
    build_number, detect_gpu_runner, download_engine, engine_environment, fetch_json, gpu_profile,
    iso_from_ms, make_executable, ms_from_iso, pick_release_assets_with, read_engine_meta,
    recover_engine, remove_tree, replace_engine, settled, verifiable, write_engine_meta,
};
use crate::command::{CommandRunner, ProcessSpec};
use crate::platform::{Os, Platform};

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

/// The kind of build a variant names: "cuda-12.4" is "cuda", "rocm-10.0" is "rocm", "vulkan" stays "vulkan".
fn kind_of(variant: &str) -> &str {
    variant.split('-').next().unwrap_or("")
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

/// Whether `wanted` is the kind of build installed. The updater never changes the kind; a release without it is skipped.
pub fn keeps_kind(installed: &str, wanted: &str) -> bool {
    kind_of(installed) == kind_of(wanted)
}

/// What to ask the release picker for so it returns a build of `kind`. A Linux ROCm folder gets the ROCm build although a
/// new install gets Vulkan; a Windows ROCm folder is left to the repair at a model start.
fn build_for_kind(platform: &Platform, kind: &str, gpu: GpuProfile) -> (GpuProfile, RunnerOptions) {
    let card = GpuProfile {
        vram_gb: gpu.vram_gb.max(1.0),
        nvidia: false,
        cuda13: false,
    };
    match kind {
        "vulkan" => (card, RunnerOptions::default()),
        "rocm" if platform.os == Os::Linux => (card, RunnerOptions { rocm: true }),
        "cpu" => (
            GpuProfile {
                vram_gb: 0.0,
                ..gpu
            },
            RunnerOptions::default(),
        ),
        _ => (gpu, RunnerOptions::current()),
    }
}

/// Reads the build number from `--version` output, old ("version: 6789 (abc)") or new ("version: 0.25.1 (build 11146, commit abc)"). 0 when absent.
pub fn parse_build(output: &str) -> u64 {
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
            }
        }
        None => EngineProbe {
            ok: false,
            build: 0,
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
        error: String,
    },
}

/// Looks for a newer build of the installed kind. With `install` it swaps that build in; without, it only reports it.
/// The shell passes `install` only with automatic updates on and no server running from the engine folder.
#[allow(clippy::too_many_arguments)]
pub async fn check_for_update<R, D, X>(
    kit: &Toolkit<'_, R, D, X>,
    platform: &Platform,
    user_data: &Path,
    vram_gb: f64,
    nvidia: bool,
    force: bool,
    install: bool,
    now: i64,
) -> Result<UpdateStatus, BinaryError>
where
    R: CommandRunner,
    D: Downloader,
    X: Extractor,
{
    let llama_dir = platform.engine_dir(user_data);
    // A check killed mid-download leaves its folder; with the switch off no later download would clear it.
    if let Err(error) = remove_tree(&staging_dir(&llama_dir)) {
        tracing::warn!(target: "engine.update", kind = ?error.kind(), "update staging folder not removed");
    }
    recover_engine(platform, user_data).await;
    let server_path = llama_dir.join(platform.server_name());
    if !server_path.exists() {
        return Ok(UpdateStatus::NoEngine);
    }
    let last_check = read_engine_meta(&llama_dir)
        .get("lastCheck")
        .and_then(Value::as_str)
        .and_then(ms_from_iso)
        .unwrap_or(0);
    if !force && now - last_check < CHECK_EVERY_MS {
        return Ok(UpdateStatus::Recent);
    }

    let gpu = gpu_profile(kit.runner, vram_gb, nvidia).await;
    let releases: Vec<Release> = fetch_json(kit.downloader, kit.policy, RELEASES_URL).await?;
    // Read after the fetch: a refused build may have been written meanwhile.
    let mut meta = read_engine_meta(&llama_dir);
    let failed = failed_tags(&meta);
    let kind = installed_kind(platform, &llama_dir, &meta, vram_gb, nvidia);
    let (profile, options) = build_for_kind(platform, &kind, gpu);
    let release = releases.iter().find(|entry| {
        let picked =
            pick_release_assets_with(platform.os, platform.arch, &entry.assets, &profile, options);
        !entry.draft
            && build_number(&entry.tag_name) > 0
            && !failed.contains(&entry.tag_name)
            && settled(entry.published_at.as_deref(), now)
            && verifiable(&picked, now)
            && picked
                .variant
                .as_deref()
                .is_some_and(|variant| keeps_kind(&kind, variant))
    });
    let checked = |meta: &mut Map<String, Value>| {
        meta.insert("lastCheck".to_owned(), Value::from(iso_from_ms(now)));
        write_engine_meta(&llama_dir, meta);
    };
    let Some(release) = release else {
        checked(&mut meta);
        return Ok(UpdateStatus::Current { tag: None });
    };
    let have_build = match meta
        .get("tag")
        .and_then(Value::as_str)
        .map_or(0, build_number)
    {
        0 => {
            probe_engine(
                kit.runner,
                &server_path,
                &engine_env(platform, user_data, vram_gb, &server_path, nvidia),
            )
            .await
            .build
        }
        build => build,
    };
    if build_number(&release.tag_name) <= have_build {
        checked(&mut meta);
        let tag = meta
            .get("tag")
            .and_then(Value::as_str)
            .map_or_else(|| format!("b{have_build}"), str::to_owned);
        return Ok(UpdateStatus::Current { tag: Some(tag) });
    }
    if !install {
        // Not recorded as a check, so the next one looks again and swaps it in once it may.
        return Ok(UpdateStatus::Available {
            tag: release.tag_name.clone(),
        });
    }
    checked(&mut meta);

    tracing::info!(
        target: "engine.update",
        tag = release.tag_name.as_str(),
        have_build,
        kind = kind.as_str(),
        "installing engine update"
    );
    let stage = staging_dir(&llama_dir);
    let installed = install_release(
        kit, platform, user_data, &stage, release, profile, options, &kind, vram_gb, nvidia, &meta,
        now,
    )
    .await;
    if let Err(error) = remove_tree(&stage) {
        tracing::warn!(target: "engine.update", kind = ?error.kind(), "update staging folder not removed");
    }
    match installed {
        Ok((tag, variant)) => Ok(UpdateStatus::Installed { tag, variant }),
        Err(error) => {
            tracing::warn!(target: "engine.update", error = %error, "engine update skipped");
            if matches!(
                error,
                BinaryError::NoGpuBackend(_) | BinaryError::DoesNotStart(_)
            ) {
                let mut latest = read_engine_meta(&llama_dir);
                let mut list = failed_tags(&latest);
                list.push(release.tag_name.clone());
                latest.insert("failedTags".to_owned(), tags_value(&list));
                write_engine_meta(&llama_dir, &latest);
            }
            Ok(UpdateStatus::Failed {
                error: error.to_string(),
            })
        }
    }
}

/// Downloads a release into `stage`, checks that it starts, and swaps it in for the engine the way setup does.
#[allow(clippy::too_many_arguments)]
async fn install_release<R, D, X>(
    kit: &Toolkit<'_, R, D, X>,
    platform: &Platform,
    user_data: &Path,
    stage: &Path,
    release: &Release,
    profile: GpuProfile,
    options: RunnerOptions,
    kind: &str,
    vram_gb: f64,
    nvidia: bool,
    meta: &Map<String, Value>,
    now: i64,
) -> Result<(String, String), BinaryError>
where
    R: CommandRunner,
    D: Downloader,
    X: Extractor,
{
    let downloaded = download_engine(
        kit,
        platform,
        stage,
        profile,
        options,
        Some(release),
        &|_| {},
    )
    .await?;
    let out_dir = downloaded.out_dir.clone();
    let staged_server = out_dir.join(platform.server_name());
    let runner_type = detect_gpu_runner(platform, &out_dir, vram_gb, nvidia).runner_type;
    let wants_gpu = vram_gb > 0.0 && kind != "cpu" && platform.os != Os::MacOs;
    if wants_gpu && runner_type == "cpu" {
        return Err(BinaryError::NoGpuBackend(downloaded.tag));
    }
    make_executable(&staged_server, platform.os)?;
    let env = engine_env(platform, user_data, vram_gb, &staged_server, nvidia);
    if !probe_engine(kit.runner, &staged_server, &env).await.ok {
        return Err(BinaryError::DoesNotStart(downloaded.tag));
    }

    let mut record = Map::new();
    record.insert("tag".to_owned(), Value::from(downloaded.tag.clone()));
    record.insert(
        "variant".to_owned(),
        Value::from(downloaded.variant.clone()),
    );
    record.insert("installedAt".to_owned(), Value::from(iso_from_ms(now)));
    record.insert("failedTags".to_owned(), tags_value(&failed_tags(meta)));
    record.insert("lastCheck".to_owned(), Value::from(iso_from_ms(now)));
    write_engine_meta(&out_dir, &record);
    replace_engine(platform, user_data, &out_dir).await?;
    tracing::info!(target: "engine.update", tag = downloaded.tag.as_str(), "engine updated");
    Ok((downloaded.tag, downloaded.variant))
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
    fn a_build_keeps_its_kind() {
        assert!(keeps_kind("cuda-12.4", "cuda-13.1"));
        assert!(keeps_kind("rocm", "rocm-7.1"));
        assert!(keeps_kind("vulkan", "vulkan"));
        assert!(!keeps_kind("cuda-12", "vulkan"));
        assert!(!keeps_kind("rocm", "vulkan"));
        assert!(!keeps_kind("vulkan", "cuda-12.4"));
        assert!(!keeps_kind("cpu", "vulkan"));
        assert!(!keeps_kind("vulkan", "cpu"));
    }

    #[test]
    fn the_build_is_read_from_both_banner_formats() {
        assert_eq!(
            parse_build("version: 0.25.1 (build 11146, commit a1b2c3)\nbuilt with gcc"),
            11146
        );
        assert_eq!(parse_build("version: 6789 (a1b2c3)\nbuilt with MSVC"), 6789);
        assert_eq!(parse_build("usage: llama-server"), 0);
    }
}
