//! Whether a ROCm build in the engine folder really computes on the card. A device list is not enough: on a Radeon
//! 780M the ROCm build lists the card and serves short prompts, then aborts in rocBLAS on the first long one.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::binary_manager::{read_engine_meta, write_engine_meta};
use crate::command::{CommandRunner, ProcessSpec};
use crate::engine_updater::engine_env;
use crate::platform::{Os, Platform};

/// HIP starts in a few seconds even on a laptop; a run past this counts as not using the card.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// The `engine.json` key holding the answer and the tag of the build it was made on.
const META_KEY: &str = "usesCard";

/// The answer recorded for the build now in the folder, if any.
pub fn recorded(meta: &Map<String, Value>) -> Option<bool> {
    let answer = meta.get(META_KEY)?;
    if answer.get("tag") != meta.get("tag") {
        return None;
    }
    answer.get("answer").and_then(Value::as_bool)
}

/// Asks the build in `llama_dir` once, then answers from `engine.json` until another build replaces it. None when the
/// probe could not run, which says nothing about the card, so nothing is saved.
pub async fn uses_card(
    runner: &impl CommandRunner,
    platform: &Platform,
    user_data: &Path,
    llama_dir: &Path,
    vram_gb: f64,
    nvidia: bool,
) -> Option<bool> {
    let mut meta = read_engine_meta(llama_dir);
    if let Some(answer) = recorded(&meta) {
        return Some(answer);
    }
    let started = Instant::now();
    let answer = bench(runner, platform, user_data, llama_dir, vram_gb, nvidia).await?;
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(target: "engine.binary", answer, ms, "probed whether the ROCm engine computes on the card");
    let mut entry = Map::new();
    if let Some(tag) = meta.get("tag") {
        entry.insert("tag".to_owned(), tag.clone());
    }
    entry.insert("answer".to_owned(), Value::from(answer));
    meta.insert(META_KEY.to_owned(), Value::Object(entry));
    write_engine_meta(llama_dir, &meta);
    Some(answer)
}

/// `llama-bench` runs one 512-token batch through a tiny model on the card, which goes through rocBLAS.
async fn bench(
    runner: &impl CommandRunner,
    platform: &Platform,
    user_data: &Path,
    llama_dir: &Path,
    vram_gb: f64,
    nvidia: bool,
) -> Option<bool> {
    let model = PathBuf::from(format!("{}.probe.gguf", llama_dir.display()));
    if let Err(error) = fs::write(&model, tiny_model()) {
        tracing::warn!(target: "engine.binary", kind = ?error.kind(), "probe model not written; keeping the ROCm engine");
        return None;
    }
    let tool = if platform.os == Os::Windows {
        "llama-bench.exe"
    } else {
        "llama-bench"
    };
    let server = llama_dir.join(platform.server_name());
    let model_arg = model.to_string_lossy().into_owned();
    let args = [
        "-m", &model_arg, "-p", "512", "-n", "0", "-ngl", "99", "-r", "1", "-o", "jsonl",
    ];
    let spec = ProcessSpec {
        program: llama_dir.join(tool),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd: Some(llama_dir.to_path_buf()),
        env: Some(engine_env(platform, user_data, vram_gb, &server, nvidia)),
        timeout: PROBE_TIMEOUT,
    };
    let output = runner.run(spec).await;
    if let Err(error) = fs::remove_file(&model) {
        tracing::warn!(target: "engine.binary", kind = ?error.kind(), "probe model not removed");
    }
    let Some(output) = output else {
        tracing::warn!(target: "engine.binary", "llama-bench did not start; keeping the ROCm engine");
        return None;
    };
    Some(output.success && names_a_gpu(&output.stdout))
}

/// A ROCm build's only GPU backend is HIP, so any GPU in the result means it ran there.
fn names_a_gpu(jsonl: &str) -> bool {
    jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|row| {
            row.get("gpu_info")
                .and_then(Value::as_str)
                .is_some_and(|gpu| !gpu.trim().is_empty())
        })
}

/// A one-layer llama with zero weights and 256 placeholder tokens, about 1.4 MB, in GGUF version 3.
fn tiny_model() -> Vec<u8> {
    enum Field {
        Text(&'static str),
        Int(u32),
        Float(f32),
    }
    const EMBED: u64 = 256;
    const FFN: u64 = 512;
    const F32: u32 = 0;
    const F16: u32 = 1;
    let fields = [
        ("general.architecture", Field::Text("llama")),
        ("llama.context_length", Field::Int(1024)),
        ("llama.embedding_length", Field::Int(256)),
        ("llama.block_count", Field::Int(1)),
        ("llama.feed_forward_length", Field::Int(512)),
        ("llama.attention.head_count", Field::Int(2)),
        ("llama.attention.layer_norm_rms_epsilon", Field::Float(1e-5)),
        ("llama.vocab_size", Field::Int(256)),
        ("tokenizer.ggml.model", Field::Text("none")),
    ];
    let tensors: [(&str, &[u64], u32); 11] = [
        ("token_embd.weight", &[EMBED, 256], F16),
        ("output_norm.weight", &[EMBED], F32),
        ("blk.0.attn_norm.weight", &[EMBED], F32),
        ("blk.0.attn_q.weight", &[EMBED, EMBED], F16),
        ("blk.0.attn_k.weight", &[EMBED, EMBED], F16),
        ("blk.0.attn_v.weight", &[EMBED, EMBED], F16),
        ("blk.0.attn_output.weight", &[EMBED, EMBED], F16),
        ("blk.0.ffn_norm.weight", &[EMBED], F32),
        ("blk.0.ffn_gate.weight", &[EMBED, FFN], F16),
        ("blk.0.ffn_up.weight", &[EMBED, FFN], F16),
        ("blk.0.ffn_down.weight", &[FFN, EMBED], F16),
    ];
    let text = |out: &mut Vec<u8>, value: &str| {
        out.extend((value.len() as u64).to_le_bytes());
        out.extend(value.as_bytes());
    };
    let mut out = b"GGUF".to_vec();
    out.extend(3_u32.to_le_bytes());
    out.extend((tensors.len() as u64).to_le_bytes());
    out.extend((fields.len() as u64).to_le_bytes());
    for (key, value) in fields {
        text(&mut out, key);
        match value {
            Field::Text(value) => {
                out.extend(8_u32.to_le_bytes());
                text(&mut out, value);
            }
            Field::Int(value) => {
                out.extend(4_u32.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
            Field::Float(value) => {
                out.extend(6_u32.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
        }
    }
    let mut data = 0_u64;
    for (name, dims, kind) in tensors {
        text(&mut out, name);
        out.extend((dims.len() as u32).to_le_bytes());
        for dim in dims {
            out.extend(dim.to_le_bytes());
        }
        out.extend(kind.to_le_bytes());
        out.extend(data.to_le_bytes());
        let width = if kind == F32 { 4 } else { 2 };
        data += (dims.iter().product::<u64>() * width).next_multiple_of(32);
    }
    // Header padded to the 32-byte alignment, then every weight as zero.
    out.resize(out.len().next_multiple_of(32) + data as usize, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiny_model_is_a_gguf_of_about_one_and_a_half_megabytes() {
        let model = tiny_model();
        assert_eq!(&model[..8], b"GGUF\x03\0\0\0");
        assert_eq!(model.len(), 1_445_920);
    }

    #[test]
    fn only_a_run_on_a_gpu_counts() {
        assert!(names_a_gpu(
            "{\"backends\": \"ROCm\", \"gpu_info\": \"AMD Radeon RX 7900 XT\"}\n"
        ));
        assert!(!names_a_gpu(
            "{\"backends\": \"CPU\", \"gpu_info\": \"\"}\n"
        ));
        assert!(!names_a_gpu(
            "rocBLAS error: Cannot read TensileLibrary.dat\n"
        ));
    }
}
