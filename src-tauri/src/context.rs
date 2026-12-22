//! Context-size safeguards: how much memory a context size needs for a given model, which
//! sizes this PC can handle, and the size to actually use when starting the engine.
//!
//! Memory needed = model file + KV cache (the model's "working memory" for the conversation,
//! which grows with the context size) + working buffers.

use anyhow::{bail, Result};
use serde::Serialize;

use crate::engine::Build;
use crate::gguf::ModelInfo;
use crate::hardware::Hardware;
use crate::models::{self, Fit};

pub const MIN_CTX: u32 = 4096;
/// "Auto" never goes above this: bigger contexts make every answer slower to start.
pub const AUTO_MAX: u32 = 32768;
pub const STEPS: [u32; 7] = [4096, 8192, 16384, 32768, 65536, 131072, 262144];

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Architectures whose metadata `sliding_window` means "most layers only keep the last N
/// tokens", and which layers are the exceptions (full context). Unknown architectures are
/// treated as full context in every layer, which over-estimates (the safe direction).
fn is_full_context_layer(arch: &str, layer: usize) -> Option<bool> {
    match arch {
        "gemma3" => Some((layer + 1) % 6 == 0), // 5 local layers, then 1 global
        "gemma2" | "gpt-oss" | "cohere2" => Some(layer % 2 == 1),
        _ => None,
    }
}

/// Bytes of KV cache for `ctx` tokens: 16 bits a value (llama.cpp's default), or the compact
/// form (q8_0: 34 bytes for every 32 values).
pub fn kv_bytes(info: &ModelInfo, ctx: u32) -> u64 {
    let values = info.key_len as u64 + info.value_len as u64;
    let bytes = if info.compact_kv { values * 17 / 16 } else { values * 2 };
    let per_token_layer = |l: usize| (info.n_head_kv[l] as u64).saturating_mul(bytes);
    (0..info.n_layer as usize)
        .map(|l| {
            let tokens = match (info.sliding_window, is_full_context_layer(&info.arch, l)) {
                (Some(w), Some(false)) => ctx.min(w.saturating_add(512)), // window + one batch of slack
                _ => ctx,
            };
            per_token_layer(l).saturating_mul(tokens as u64)
        })
        .fold(0u64, |acc, x| acc.saturating_add(x))
}

/// Total memory (GB) to run the model with this context.
pub fn need_gb(info: &ModelInfo, ctx: u32) -> f64 {
    let kv = kv_bytes(info, ctx) as f64;
    (info.file_bytes as f64 + kv * 1.1) / GB + 0.6
}

/// The largest context that is useful for this model (its trained limit).
pub fn max_ctx(info: &ModelInfo) -> u32 {
    if info.n_ctx_train >= MIN_CTX { info.n_ctx_train } else { 131072 }
}

/// Picks "Auto": the largest size up to 32K that fits comfortably. If none does, the minimum:
/// on a PC that is already tight, the smallest context is the safest choice.
pub fn auto_ctx(info: &ModelInfo, hw: &Hardware, build: Option<&Build>) -> u32 {
    STEPS
        .iter()
        .copied()
        .filter(|c| *c <= AUTO_MAX.min(max_ctx(info)))
        .rev()
        .find(|c| fit_at(info, *c, hw, build).comfortable())
        .unwrap_or(MIN_CTX)
}

/// How demanding a context size is: by memory only (the model's speed was judged when it was
/// chosen). One more rule: an ordinary model that fits in the graphics card should stay there, so a
/// size that pushes part of it into normal memory (much slower) is never a comfortable one.
fn fit_at(info: &ModelInfo, ctx: u32, hw: &Hardware, build: Option<&Build>) -> Fit {
    let need = need_gb(info, ctx);
    let memory = models::memory_fit(need, hw, build);
    let leaves_the_card =
        !info.experts && models::card_holds(need_gb(info, MIN_CTX), hw, build) && !models::card_holds(need, hw, build);
    if leaves_the_card { memory.max(Fit::High) } else { memory }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CtxOption {
    pub value: u32,
    pub need_gb: f64,
    pub fit: Fit,
}

/// The sizes offered in Settings, with their memory estimate and fit.
pub fn options(info: &ModelInfo, hw: &Hardware, build: Option<&Build>) -> Vec<CtxOption> {
    STEPS
        .iter()
        .copied()
        .filter(|c| *c <= max_ctx(info))
        .map(|c| {
            let need = need_gb(info, c);
            CtxOption { value: c, need_gb: (need * 10.0).round() / 10.0, fit: fit_at(info, c, hw, build) }
        })
        .collect()
}

/// Memory the engine may use right now (GB): free RAM minus a reserve for Windows and other
/// programs, plus the graphics card's own memory when the model can go there.
pub fn live_budget_gb(hw: &Hardware, build: Option<&Build>, available_ram_gb: f64) -> f64 {
    let reserve = (hw.ram_gb * 0.1).max(2.0);
    let ram = (available_ram_gb - reserve).max(0.0);
    match build.filter(|b| b.uses_gpu).and_then(|_| hw.best_gpu()) {
        Some(g) if !g.integrated => g.vram_gb * 0.95 + ram,
        _ => ram,
    }
}

/// The context to start the engine with, and a note for the user if it differs from what they
/// asked for. Fails (rather than letting the PC run out of memory) if even the minimum won't fit.
pub fn choose_for_start(
    info: &ModelInfo,
    requested: u32,
    hw: &Hardware,
    build: Option<&Build>,
    available_ram_gb: f64,
) -> Result<(u32, Option<String>)> {
    let mut notes = Vec::new();
    let mut ctx = if requested == 0 { auto_ctx(info, hw, build) } else { requested };
    if ctx > max_ctx(info) {
        notes.push(format!("context limited to {} (this model's maximum)", label(max_ctx(info))));
        ctx = max_ctx(info);
    }
    let budget = live_budget_gb(hw, build, available_ram_gb);
    let wanted = ctx;
    while need_gb(info, ctx) > budget {
        if ctx <= MIN_CTX {
            bail!(
                "Not enough free memory to start safely: this model needs about {:.1} GB, and about {:.1} GB is free \
                 after keeping a reserve for Windows. Close other programs, or choose a smaller model in Setup.",
                need_gb(info, MIN_CTX),
                budget
            );
        }
        ctx = (ctx / 2).max(MIN_CTX);
    }
    if ctx < wanted {
        notes.push(format!("context reduced from {} to {} to fit the free memory", label(wanted), label(ctx)));
    }
    Ok((ctx, (!notes.is_empty()).then(|| notes.join("; "))))
}

pub fn label(ctx: u32) -> String {
    format!("{}K", ctx / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{Gpu, Vendor};

    fn qwen30b() -> ModelInfo {
        ModelInfo {
            compact_kv: false,
            arch: "qwen3moe".into(),
            n_layer: 48,
            n_ctx_train: 262144,
            n_head_kv: vec![4; 48],
            key_len: 128,
            value_len: 128,
            sliding_window: None,
            file_bytes: (18.6 * GB) as u64,
            experts: true,
        }
    }

    fn pc(ram: f64, gpu: Option<Gpu>) -> Hardware {
        Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: ram, avx2: true, gpus: gpu.into_iter().collect() }
    }

    #[test]
    fn kv_cache_matches_hand_calculation() {
        // 48 layers × 4 heads × (128+128) × 2 bytes = 98,304 bytes per token
        assert_eq!(kv_bytes(&qwen30b(), 16384), 98_304 * 16384);
    }

    #[test]
    fn sliding_window_models_need_much_less() {
        let mut gemma = qwen30b();
        gemma.arch = "gemma3".into();
        gemma.n_layer = 48;
        gemma.sliding_window = Some(1024);
        let full = { let mut g = gemma.clone(); g.sliding_window = None; kv_bytes(&g, 32768) };
        let swa = kv_bytes(&gemma, 32768);
        assert!(swa * 4 < full, "swa {swa} full {full}");
    }

    #[test]
    fn auto_picks_largest_comfortable_size() {
        let cpu = pc(64.0, None);
        assert_eq!(auto_ctx(&qwen30b(), &cpu, None), 32768);
        let small = pc(32.0, None); // more than half of 32 GB for the model itself: no room for a big context
        assert!(auto_ctx(&qwen30b(), &small, None) <= 8192);
    }

    #[test]
    fn the_compact_context_takes_about_half_the_memory() {
        let (plain, compact) = (qwen30b(), ModelInfo { compact_kv: true, ..qwen30b() });
        let share = kv_bytes(&compact, 32768) as f64 / kv_bytes(&plain, 32768) as f64;
        assert!((0.52..0.54).contains(&share), "{share}");
        assert!(need_gb(&compact, 65536) < need_gb(&plain, 65536) && need_gb(&compact, 65536) > need_gb(&plain, 32768));
    }

    /// An ordinary (not mixture-of-experts) model of about 9 GB, like Qwen3 14B.
    fn dense14b() -> ModelInfo {
        ModelInfo { arch: "qwen3".into(), file_bytes: (9.0 * GB) as u64, experts: false, n_ctx_train: 40960, ..qwen30b() }
    }

    #[test]
    fn context_is_judged_by_memory_not_by_the_models_speed() {
        // On the processor a model this size is slow ("high demand"), but there is plenty of memory:
        // that must not shrink the context or grey out sizes.
        let cpu = pc(32.0, None);
        assert_eq!(auto_ctx(&dense14b(), &cpu, None), 32768);
        assert!(options(&dense14b(), &pc(64.0, None), None).iter().all(|o| o.fit != Fit::TooBig));
    }

    #[test]
    fn an_ordinary_model_stays_in_the_graphics_card() {
        let vulkan = crate::engine::find("llama-vulkan");
        let card = |gb: f64| Gpu { name: "g".into(), vendor: crate::hardware::Vendor::Nvidia, vram_gb: gb, integrated: false };
        // 12 GB card: the model fits with a small context; Auto must not pick a size that pushes it out.
        let hw = pc(64.0, Some(card(12.0)));
        let auto = auto_ctx(&dense14b(), &hw, vulkan);
        assert!(models::card_holds(need_gb(&dense14b(), auto), &hw, vulkan), "auto {auto}");
        // Larger sizes stay available (slower), not "too big".
        assert!(options(&dense14b(), &hw, vulkan).iter().all(|o| o.fit != Fit::TooBig));
        // A card too small for the model at any size is no worse than no card.
        let tiny = pc(64.0, Some(card(4.0)));
        assert_eq!(auto_ctx(&dense14b(), &tiny, vulkan), auto_ctx(&dense14b(), &pc(64.0, None), None));
    }

    /// The context rules, checked over many PCs (see `models::tests::ratings_never_contradict_themselves`).
    #[test]
    fn context_sizes_never_contradict_themselves() {
        let vulkan = crate::engine::find("llama-vulkan");
        let card = |gb: f64| Gpu { name: "g".into(), vendor: crate::hardware::Vendor::Nvidia, vram_gb: gb, integrated: false };
        let small = ModelInfo { file_bytes: (2.5 * GB) as u64, ..dense14b() };
        let rams = [4.0, 8.0, 16.0, 32.0, 64.0, 128.0];
        for info in [qwen30b(), dense14b(), small] {
            for v in [None, Some(4.0), Some(8.0), Some(12.0), Some(24.0), Some(48.0)] {
                let build = if v.is_some() { vulkan } else { None };
                let mut last_auto = 0;
                for &ram in &rams {
                    let hw = pc(ram, v.map(card));
                    let at = format!("{} GB file, {ram} GB RAM, card {v:?}", info.file_bytes as f64 / GB);
                    // A bigger context is never rated better.
                    let opts = options(&info, &hw, build);
                    assert!(opts.windows(2).all(|w| w[1].fit >= w[0].fit), "bigger context rated better: {at}");
                    // Auto is one of the sizes offered, never "too big" unless even the smallest is, and
                    // comfortable whenever any size is.
                    let auto = auto_ctx(&info, &hw, build);
                    let rated = opts.iter().find(|o| o.value == auto).unwrap_or_else(|| panic!("auto {auto} not offered: {at}")).fit;
                    assert!(rated != Fit::TooBig || opts[0].fit == Fit::TooBig, "auto too big: {at}");
                    assert!(rated.comfortable() || !opts.iter().any(|o| o.fit.comfortable()), "auto not comfortable: {at}");
                    // More memory in the PC never gives a smaller Auto.
                    assert!(auto >= last_auto, "more memory, smaller auto: {at}");
                    last_auto = auto;
                }
            }
        }
    }

    #[test]
    fn never_beyond_trained_context() {
        let mut m = qwen30b();
        m.n_ctx_train = 8192;
        let (ctx, note) = choose_for_start(&m, 65536, &pc(64.0, None), None, 50.0).unwrap();
        assert_eq!(ctx, 8192);
        assert!(note.unwrap().contains("maximum"));
        assert!(options(&m, &pc(64.0, None), None).iter().all(|o| o.value <= 8192));
    }

    #[test]
    fn reduces_context_when_memory_is_short() {
        // 64 GB PC but only 24 GB free right now: 64K (~25 GB) can't fit, smaller can.
        let (ctx, note) = choose_for_start(&qwen30b(), 65536, &pc(64.0, None), None, 30.0).unwrap();
        assert!(ctx < 65536);
        assert!(need_gb(&qwen30b(), ctx) <= live_budget_gb(&pc(64.0, None), None, 30.0));
        assert!(note.unwrap().contains("reduced"));
    }

    #[test]
    fn refuses_to_start_when_even_minimum_does_not_fit() {
        let err = choose_for_start(&qwen30b(), 0, &pc(16.0, None), None, 12.0).unwrap_err();
        assert!(err.to_string().contains("Not enough free memory"));
    }

    #[test]
    fn discrete_gpu_memory_counts() {
        let gpu = Gpu { name: "RTX".into(), vendor: Vendor::Nvidia, vram_gb: 24.0, integrated: false };
        let hw = pc(16.0, Some(gpu));
        let build = crate::engine::find("llama-cuda12");
        // 16 GB RAM alone could not hold an 18.6 GB model, but 24 GB of VRAM can.
        assert!(choose_for_start(&qwen30b(), 16384, &hw, build, 10.0).is_ok());
    }
}

#[cfg(test)]
mod real {
    /// `cargo test --lib -- --ignored real_estimates --nocapture`
    #[test]
    #[ignore]
    fn real_estimates() {
        let p = dirs::data_local_dir().unwrap().join("LocrussData/models/qwen3-30b-a3b.gguf");
        let t = std::time::Instant::now();
        let info = crate::gguf::read(&p).unwrap();
        println!("read header in {:?}: arch={} layers={} train_ctx={} kv_heads={} k/v={}/{} swa={:?}",
            t.elapsed(), info.arch, info.n_layer, info.n_ctx_train, info.n_head_kv[0], info.key_len, info.value_len, info.sliding_window);
        let hw = crate::hardware::detect();
        let build = crate::engine::find("llama-vulkan");
        for o in super::options(&info, &hw, build) {
            println!("  {:>5}: needs {:>5.1} GB -> {:?}", super::label(o.value), o.need_gb, o.fit);
        }
        println!("auto = {}", super::label(super::auto_ctx(&info, &hw, build)));
        let avail = crate::hardware::available_ram_gb();
        println!("free RAM now {:.1} GB, budget {:.1} GB", avail, super::live_budget_gb(&hw, build, avail));
        println!("start with 256K requested -> {:?}", super::choose_for_start(&info, 262144, &hw, build, avail));
    }
}
