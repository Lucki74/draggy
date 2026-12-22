//! Where the auxiliary model runs next to the main one: on the GPU, on the CPU, or not at all, in which case its
//! jobs go to the user's cloud tier. The main model is counted at its full context, so the auxiliary one never
//! pushes it into partial offload.

use serde::Serialize;

const GB: f64 = 1e9;
const OS_RESERVE_MIN_GB: f64 = 6.0;
const OS_RESERVE_FRACTION: f64 = 0.15;
const VRAM_USABLE_FRACTION: f64 = 0.9;
const VRAM_RUNTIME_OVERHEAD_GB: f64 = 0.8;
/// q8_0 cache bytes per token for a model that does not say.
pub const DEFAULT_KV_Q8_BYTES: f64 = 64.0 * 1024.0;

/// A model's memory: its weights and its cache at the window it runs with.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Footprint {
    pub weights_gb: f64,
    pub cache_gb: f64,
}

impl Footprint {
    /// From the file size, the cache bytes per token and the window.
    pub fn of(file_bytes: u64, kv_bytes_per_token: Option<f64>, context: u64) -> Self {
        let per_token = kv_bytes_per_token
            .filter(|value| *value > 0.0)
            .unwrap_or(DEFAULT_KV_Q8_BYTES);
        Self {
            weights_gb: file_bytes as f64 / GB,
            cache_gb: per_token * context as f64 / GB,
        }
    }

    pub fn total_gb(&self) -> f64 {
        self.weights_gb + self.cache_gb
    }
}

/// The machine, as the hardware probe reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hardware {
    pub ram_gb: f64,
    pub vram_gb: f64,
    /// Apple silicon: the GPU uses the same RAM, so there is one pool.
    pub unified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Gpu,
    Cpu,
    Cloud,
}

/// RAM left for models once the system keeps its share.
fn usable_ram(ram_gb: f64) -> f64 {
    (ram_gb - OS_RESERVE_MIN_GB.max(ram_gb * OS_RESERVE_FRACTION)).max(0.0)
}

fn usable_vram(vram_gb: f64) -> f64 {
    if vram_gb > 0.0 {
        (vram_gb * VRAM_USABLE_FRACTION - VRAM_RUNTIME_OVERHEAD_GB).max(0.0)
    } else {
        0.0
    }
}

/// Where the auxiliary model goes. The main model takes the GPU first and spills into RAM; the auxiliary model
/// gets the GPU only when what is left holds all of it, else RAM, else nothing.
pub fn place(main: Option<Footprint>, aux: Footprint, hardware: Hardware) -> Placement {
    let main = main.map_or(0.0, |footprint| footprint.total_gb());
    let need = aux.total_gb();
    if hardware.unified {
        let pool = usable_ram(hardware.ram_gb.max(hardware.vram_gb));
        return if main + need <= pool {
            Placement::Gpu
        } else {
            Placement::Cloud
        };
    }
    let vram = usable_vram(hardware.vram_gb);
    let ram = usable_ram(hardware.ram_gb);
    let main_in_vram = main.min(vram);
    let main_in_ram = main - main_in_vram;
    if need <= vram - main_in_vram {
        Placement::Gpu
    } else if need <= ram - main_in_ram {
        Placement::Cpu
    } else {
        Placement::Cloud
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gb(weights: f64, cache: f64) -> Footprint {
        Footprint {
            weights_gb: weights,
            cache_gb: cache,
        }
    }

    const LAPTOP: Hardware = Hardware {
        ram_gb: 32.0,
        vram_gb: 12.0,
        unified: false,
    };

    #[test]
    fn a_small_model_next_to_a_small_main_model_fits_on_the_gpu() {
        assert_eq!(
            place(Some(gb(5.0, 1.0)), gb(1.0, 0.5), LAPTOP),
            Placement::Gpu
        );
    }

    #[test]
    fn a_full_gpu_sends_the_auxiliary_model_to_the_cpu() {
        assert_eq!(
            place(Some(gb(8.0, 2.0)), gb(1.5, 0.5), LAPTOP),
            Placement::Cpu
        );
    }

    #[test]
    fn no_room_anywhere_falls_back_to_the_cloud() {
        let small = Hardware {
            ram_gb: 16.0,
            vram_gb: 0.0,
            unified: false,
        };
        assert_eq!(
            place(Some(gb(8.0, 1.0)), gb(2.0, 0.5), small),
            Placement::Cloud
        );
    }

    #[test]
    fn the_main_model_counts_at_its_full_context() {
        // The weights alone leave room on the GPU; the main model's long window does not.
        assert_eq!(
            place(Some(gb(5.0, 0.0)), gb(1.0, 0.5), LAPTOP),
            Placement::Gpu
        );
        assert_eq!(
            place(Some(gb(5.0, 4.0)), gb(1.0, 0.5), LAPTOP),
            Placement::Cpu
        );
    }

    #[test]
    fn with_no_main_model_loaded_only_the_auxiliary_one_counts() {
        assert_eq!(place(None, gb(1.0, 0.5), LAPTOP), Placement::Gpu);
    }

    #[test]
    fn unified_memory_is_one_pool() {
        let mac = Hardware {
            ram_gb: 32.0,
            vram_gb: 0.0,
            unified: true,
        };
        assert_eq!(
            place(Some(gb(10.0, 4.0)), gb(2.0, 0.5), mac),
            Placement::Gpu
        );
        assert_eq!(
            place(Some(gb(20.0, 4.0)), gb(2.0, 0.5), mac),
            Placement::Cloud
        );
    }

    #[test]
    fn a_footprint_counts_the_cache_at_its_window() {
        let footprint = Footprint::of(2_000_000_000, Some(100_000.0), 10_000);
        assert!((footprint.weights_gb - 2.0).abs() < 1e-9);
        assert!((footprint.cache_gb - 1.0).abs() < 1e-9);
        let unknown = Footprint::of(0, None, 16384);
        assert!(unknown.cache_gb > 0.0);
    }
}
