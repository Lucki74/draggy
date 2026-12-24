//! Which rung of the model ladder a machine can run. Port of src/modelRecommendations.ts. The MLX ladder and the
//! `modelRecommendations` name are aliases of this one ladder, so the port keeps only the ladder.

use crate::js;

/// The share of RAM a model may use. The rest stays with the system, other apps and Draggy itself.
pub const USABLE_RAM_FRACTION: f64 = 0.8;
/// The system needs about this much however little RAM there is, so small machines keep back more than a fifth.
pub const MIN_SYSTEM_RAM_GB: f64 = 3.5;
/// Below this the "card" is the slice an integrated GPU borrows, so the model is planned for RAM alone.
pub const SMALLEST_CARD_GB: f64 = 2.0;
/// Unified memory macOS lets the GPU wire, leaving the rest to the system.
pub const USABLE_UNIFIED_RAM_FRACTION: f64 = 0.75;
/// Macs up to 36 GB get a smaller share, as `apple_silicon_budget_gb` in the engine has it.
pub const USABLE_SMALL_UNIFIED_FRACTION: f64 = 0.67;
pub const SMALL_UNIFIED_GB: f64 = 36.0;
/// Estimated tokens a second a suggestion has to reach. People read some 5 (Brysbaert 2019), and the thinking comes
/// first. An MoE may estimate lower: the engine keeps its busiest layers on the card, so it runs well above this.
pub const MIN_DENSE_TOKENS_PER_SECOND: f64 = 12.0;
pub const MIN_MOE_TOKENS_PER_SECOND: f64 = 8.0;
/// Gigabytes of weights read per second, from published llama.cpp runs on a dual-channel DDR5 laptop.
pub const RAM_GB_PER_SECOND: f64 = 34.0;
/// The slow end of tier_planner.rs's card range, just under the 215 measured on an RTX 4060 Laptop.
pub const CARD_GB_PER_SECOND: f64 = 200.0;
/// Cards of 20 GB or more have wider memory: two thirds of the planner's fast end, so slower ones still get there.
pub const BIG_CARD_GB: f64 = 20.0;
pub const BIG_CARD_GB_PER_SECOND: f64 = 300.0;
/// The cache of the window Draggy opens, 16K tokens for an MoE and 8K otherwise, is about 0.3 GB for every rung. The
/// compute buffer is the rest: 1.4 GB measured with the 2048 batch a CUDA card gets, 0.5 with the 512 of RAM and Macs.
pub const CARD_CONTEXT_GB: f64 = 1.7;
pub const RAM_CONTEXT_GB: f64 = 0.8;

/// Model files are counted in billions of bytes, memory in units of 1024 cubed.
const GB_PER_MEMORY_GB: f64 = 1_073_741_824.0 / 1e9;

/// A dense model lives on the card; an MoE keeps its experts in RAM and the rest on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dense,
    Moe,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dense => "dense",
            Self::Moe => "moe",
        }
    }
}

/// One rung, sizes in billions of bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rung {
    pub model: &'static str,
    pub label: &'static str,
    pub params: &'static str,
    /// The whole download, projector included.
    pub size_gb: f64,
    /// The language weights held in memory. An n-gram table that llama.cpp leaves on disk is not in here.
    pub weights_gb: f64,
    /// The projector that reads images. It takes its place in memory, but no token reads it.
    pub projector_gb: f64,
    /// The share of the weights read for each token: all of a dense model but its lookup tables, the active experts
    /// of an MoE.
    pub active_share: f64,
    pub kind: Kind,
    /// Needs a llama.cpp build upstream does not ship yet, so it is never picked.
    pub pending: bool,
}

const fn dense(
    model: &'static str,
    label: &'static str,
    params: &'static str,
    weights_gb: f64,
    projector_gb: f64,
    active_share: f64,
) -> Rung {
    Rung {
        model,
        label,
        params,
        size_gb: weights_gb + projector_gb,
        weights_gb,
        projector_gb,
        active_share,
        kind: Kind::Dense,
        pending: false,
    }
}

const fn moe(
    model: &'static str,
    label: &'static str,
    params: &'static str,
    size_gb: f64,
    weights_gb: f64,
    projector_gb: f64,
    active_share: f64,
) -> Rung {
    Rung {
        model,
        label,
        params,
        size_gb,
        weights_gb,
        projector_gb,
        active_share,
        kind: Kind::Moe,
        pending: false,
    }
}

/// Bolt's per-layer embeddings, 1.59 of its 5.06 GB, are looked up rather than read through.
const BOLT_ACTIVE: f64 = 3.47 / 5.06;
const MINICPM5_ACTIVE: f64 = 2.5 / 15.0;
const QWEN4_ACTIVE: f64 = 3.0 / 35.0;
const NEMOCHONK_ACTIVE: f64 = 6.7 / 95.2;
const DEEPSEEK_ACTIVE: f64 = 16.0 / 552.0;

/// Ascending by quality, so the best rung that fits is the last one that does. Ordered by independent tests of
/// December 2026. Nothing goes below 4 bits, where long conversations fall apart; more bits only where tests gain.
pub const GGUF_LADDER: &[Rung] = &[
    dense(
        "LiquidAI/LFM3-1.7B-GGUF:Q4_K_M",
        "LFM3 1.7B",
        "1.7B",
        1.1,
        0.0,
        1.0,
    ),
    dense(
        "unsloth/Qwen3.5-4B-GGUF:Q4_K_M",
        "Qwen 3.5 4B",
        "4B",
        2.74,
        0.67,
        1.0,
    ),
    dense(
        "unsloth/Qwen3.5-4B-GGUF:Q6_K",
        "Qwen 3.5 4B Q6",
        "4B",
        3.53,
        0.67,
        1.0,
    ),
    dense(
        "unsloth/NVIDIA-Nemotron-3.5-Bolt-E4B-GGUF:UD-Q4_K_XL",
        "Nemotron 3.5 Bolt E4B",
        "8B",
        5.06,
        0.99,
        BOLT_ACTIVE,
    ),
    moe(
        "openbmb/MiniCPM5-15B-A2.5B-GGUF:Q4_K_M",
        "MiniCPM 5 15B",
        "15B MoE",
        9.12,
        9.12,
        0.0,
        MINICPM5_ACTIVE,
    ),
    moe(
        "unsloth/Qwen4-35B-A3B-GGUF:UD-IQ4_XS",
        "Qwen 4 35B IQ4",
        "35B MoE",
        32.94,
        20.52,
        0.9,
        QWEN4_ACTIVE,
    ),
    moe(
        "unsloth/Qwen4-35B-A3B-GGUF:UD-Q4_K_M",
        "Qwen 4 35B",
        "35B MoE",
        36.08,
        23.66,
        0.9,
        QWEN4_ACTIVE,
    ),
    moe(
        "unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF:UD-Q4_K_XL",
        "NemoChonk Nano 95B",
        "95B MoE",
        56.72,
        53.38,
        3.34,
        NEMOCHONK_ACTIVE,
    ),
    dense(
        "unsloth/Muse-Glimmer-1.5-30B-GGUF:UD-Q4_K_XL",
        "Muse Glimmer 1.5 30B",
        "30B",
        15.69,
        3.85,
        1.0,
    ),
    moe(
        "unsloth/DeepSeek-V4.1-Flash-1214-GGUF:UD-Q4_K_XL",
        "DeepSeek V4.1 Flash",
        "552B MoE",
        507.82,
        298.0,
        0.97,
        DEEPSEEK_ACTIVE,
    ),
];

/// What the choice is made from: the platform, architecture, RAM (GB) and CPU model. Unset fields are absent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeTarget {
    pub platform: Option<String>,
    pub arch: Option<String>,
    pub ram: Option<f64>,
    pub cpu_model: Option<String>,
}

/// Apple Silicon chip classes, widest memory bandwidth last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipClass {
    Base,
    Pro,
    Max,
    Ultra,
}

impl ChipClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Pro => "pro",
            Self::Max => "max",
            Self::Ultra => "ultra",
        }
    }
}

/// The slowest chip of each class in llama.cpp's own Apple Silicon table (discussion 4167), in GB per second.
fn unified_gb_per_second(class: ChipClass) -> f64 {
    match class {
        ChipClass::Base => 54.0,
        ChipClass::Pro => 117.0,
        ChipClass::Max => 209.0,
        ChipClass::Ultra => 286.0,
    }
}

/// Reads "Apple M2 Pro" style CPU strings. Unknown and non-Apple CPUs are base, the class that asks least of memory.
pub fn chip_class_of(cpu_model: Option<&str>) -> ChipClass {
    let chars: Vec<char> = cpu_model.unwrap_or_default().chars().collect();
    (0..chars.len())
        .find_map(|start| apple_match(&chars, start))
        .unwrap_or(ChipClass::Base)
}

/// Matches `Apple\s+M\d+\s*(Pro|Max|Ultra)?` at `start`, ignoring ASCII case. None when it does not match there.
fn apple_match(chars: &[char], start: usize) -> Option<ChipClass> {
    let mut at = start;
    for expected in ['a', 'p', 'p', 'l', 'e'] {
        if !chars.get(at)?.eq_ignore_ascii_case(&expected) {
            return None;
        }
        at += 1;
    }
    let after_space = skip_space(chars, at);
    if after_space == at {
        return None;
    }
    at = after_space;
    if !chars.get(at)?.eq_ignore_ascii_case(&'m') {
        return None;
    }
    at += 1;
    let digits_end = skip_while(chars, at, |c| c.is_ascii_digit());
    if digits_end == at {
        return None;
    }
    Some(variant_at(chars, skip_space(chars, digits_end)))
}

fn variant_at(chars: &[char], at: usize) -> ChipClass {
    let word = |text: &str| {
        text.chars().enumerate().all(|(offset, c)| {
            chars
                .get(at + offset)
                .is_some_and(|found| found.eq_ignore_ascii_case(&c))
        })
    };
    if word("pro") {
        ChipClass::Pro
    } else if word("max") {
        ChipClass::Max
    } else if word("ultra") {
        ChipClass::Ultra
    } else {
        ChipClass::Base
    }
}

fn skip_space(chars: &[char], at: usize) -> usize {
    skip_while(chars, at, is_js_space)
}

fn skip_while(chars: &[char], at: usize, keep: impl Fn(char) -> bool) -> usize {
    let mut end = at;
    while chars.get(end).is_some_and(|c| keep(*c)) {
        end += 1;
    }
    end
}

/// JavaScript's `\s`, which is wider than Rust's whitespace in one place and narrower in another.
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// The ladder. It has one list, so `ladderFor` returns it for any target.
pub fn ladder_for(_target: &RuntimeTarget) -> &'static [Rung] {
    GGUF_LADDER
}

/// Whether the machine could run the MLX builds. Only the GGUF engine ships, so never.
pub fn supports_mlx(_target: &RuntimeTarget) -> bool {
    false
}

/// Whether the hardware could run MLX. `supports_mlx` stays false until an MLX ladder is checked on a Mac.
pub fn mlx_capable(target: &RuntimeTarget) -> bool {
    is_apple_silicon(target)
}

fn is_apple_silicon(target: &RuntimeTarget) -> bool {
    target.platform.as_deref() == Some("darwin") && target.arch.as_deref() == Some("arm64")
}

/// A reported RAM of zero, negative or NaN counts as not reported.
fn known_ram(target: &RuntimeTarget) -> Option<f64> {
    target.ram.filter(|ram| *ram > 0.0)
}

fn safe_vram(vram: f64) -> f64 {
    if vram.is_finite() && vram > 0.0 {
        vram
    } else {
        0.0
    }
}

/// Where a model can go: the card or a Mac's GPU share first, then RAM, each with the speed it is read at.
struct MemoryPools {
    card_gb: f64,
    card_speed: f64,
    ram_gb: f64,
    /// The cache and compute buffers a model needs beside its weights.
    context_gb: f64,
}

/// The card without what the engine keeps free on it: `fit_target_mib` holds back more on Windows, whose desktop
/// shares the card. An unknown system counts as Windows.
fn usable_card_gb(card: f64, platform: Option<&str>) -> f64 {
    if card < SMALLEST_CARD_GB {
        return 0.0;
    }
    match platform {
        Some("linux" | "darwin") => card - (card * 0.1).max(1.0),
        _ => card - (card * 0.25).min(card * 0.15 + 0.8).max(2.0),
    }
}

fn memory_pools(vram: f64, target: &RuntimeTarget) -> MemoryPools {
    let card = safe_vram(vram);
    let ram = known_ram(target);
    if is_apple_silicon(target) {
        // One pool, counted once. The real memory wins over the `vram` copy the specs report.
        let unified = ram.unwrap_or(card);
        let share = if unified > SMALL_UNIFIED_GB {
            USABLE_UNIFIED_RAM_FRACTION
        } else {
            USABLE_SMALL_UNIFIED_FRACTION
        };
        return MemoryPools {
            card_gb: unified * share,
            card_speed: unified_gb_per_second(chip_class_of(target.cpu_model.as_deref())),
            ram_gb: 0.0,
            context_gb: RAM_CONTEXT_GB,
        };
    }
    let ram = ram.unwrap_or(0.0);
    let card_gb = usable_card_gb(card, target.platform.as_deref());
    MemoryPools {
        card_gb,
        card_speed: if card < BIG_CARD_GB {
            CARD_GB_PER_SECOND
        } else {
            BIG_CARD_GB_PER_SECOND
        },
        ram_gb: (ram * USABLE_RAM_FRACTION)
            .min(ram - MIN_SYSTEM_RAM_GB)
            .max(0.0),
        context_gb: if card_gb > 0.0 {
            CARD_CONTEXT_GB
        } else {
            RAM_CONTEXT_GB
        },
    }
}

/// All the memory a rung needs on this machine, card and RAM together.
pub fn memory_needed_gb(rung: &Rung, vram: f64, target: &RuntimeTarget) -> f64 {
    (rung.weights_gb + rung.projector_gb) / GB_PER_MEMORY_GB + memory_pools(vram, target).context_gb
}

/// How much of the weights the card holds beside the context and the projector. The rest is read from RAM.
pub fn weights_on_card_gb(rung: &Rung, vram: f64, target: &RuntimeTarget) -> f64 {
    let pools = memory_pools(vram, target);
    let room = (pools.card_gb - pools.context_gb) * GB_PER_MEMORY_GB - rung.projector_gb;
    rung.weights_gb.min(room.max(0.0))
}

/// Memory bandwidth is what limits an answer: each token reads the active weights once, wherever they are.
pub fn estimate_tokens_per_second(rung: &Rung, vram: f64, target: &RuntimeTarget) -> f64 {
    let on_card = weights_on_card_gb(rung, vram, target);
    let card_speed = memory_pools(vram, target).card_speed;
    1.0 / (rung.active_share
        * (on_card / card_speed + (rung.weights_gb - on_card) / RAM_GB_PER_SECOND))
}

/// A rung has to fit card and RAM together, and answer at a usable speed from where its weights end up.
pub fn rung_fits(rung: &Rung, vram: f64, target: &RuntimeTarget) -> bool {
    let pools = memory_pools(vram, target);
    let floor = match rung.kind {
        Kind::Dense => MIN_DENSE_TOKENS_PER_SECOND,
        Kind::Moe => MIN_MOE_TOKENS_PER_SECOND,
    };
    memory_needed_gb(rung, vram, target) <= pools.card_gb + pools.ram_gb
        && estimate_tokens_per_second(rung, vram, target) >= floor
}

fn recommended_rung(vram: f64, target: &RuntimeTarget) -> &'static Rung {
    GGUF_LADDER
        .iter()
        .rfind(|rung| !rung.pending && rung_fits(rung, vram, target))
        .unwrap_or(&GGUF_LADDER[0])
}

/// The best rung that fits.
pub fn get_recommended_model(vram: f64, target: &RuntimeTarget) -> &'static str {
    recommended_rung(vram, target).model
}

/// The rung a machine can carry, as something the downloader understands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendedDownload {
    pub model: &'static str,
    pub label: &'static str,
    /// What the downloader resolves into files, split ones included.
    pub reference: &'static str,
    /// Roughly what it takes on disk, in bytes, for checking free space before asking.
    pub size: u64,
}

pub fn get_recommended_download(vram: f64, target: &RuntimeTarget) -> RecommendedDownload {
    let rung = recommended_rung(vram, target);
    RecommendedDownload {
        model: rung.model,
        label: rung.label,
        reference: rung.model,
        size: js::round(rung.size_gb * 1e9) as u64,
    }
}

#[cfg(test)]
mod mlx_tests {
    use super::*;

    #[test]
    fn only_apple_silicon_is_mlx_capable() {
        let mac = RuntimeTarget {
            platform: Some("darwin".into()),
            arch: Some("arm64".into()),
            ..Default::default()
        };
        assert!(mlx_capable(&mac));
        assert!(!mlx_capable(&RuntimeTarget {
            arch: Some("x64".into()),
            ..mac.clone()
        }));
        assert!(!supports_mlx(&mac));
    }
}
