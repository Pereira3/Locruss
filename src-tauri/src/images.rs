//! Creating images (phase 3): image models for stable-diffusion.cpp and running its `sd-cli.exe`.
//!
//! `sd-cli` makes one image and exits: no server, no network port, nothing left running. The
//! description is passed in a file (not on the command line, which other programs can read).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tokio::io::AsyncReadExt;

use crate::download;
use crate::engine::{Build, Installed};
use crate::hardware::Hardware;
use crate::models::{fit, Fit};
use crate::paths::Paths;

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImageModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub license: String,
    /// Where the license can be read.
    #[serde(default, alias = "license_url")]
    pub license_url: String,
    /// Memory needed while making an image (GB), measured: [at the full size, at the small size].
    #[serde(alias = "need_gb")]
    pub need_gb: [f64; 2],
    /// The same while editing (the picture being changed takes memory too); None = as when creating.
    #[serde(default, alias = "edit_need_gb")]
    pub edit_need_gb: Option<[f64; 2]>,
    #[serde(alias = "gpu_score")]
    pub gpu_score: u32,
    #[serde(alias = "cpu_score")]
    pub cpu_score: u32,
    pub steps: u32,
    #[serde(alias = "cfg_scale")]
    pub cfg_scale: f32,
    #[serde(default)]
    pub sampler: Option<String>,
    /// Longest side of the image, in pixels: [full size (with a GPU), small size (CPU only, or to fit memory)].
    pub side: [u32; 2],
    /// Can also change an image the user gives it (not only create new ones).
    #[serde(default)]
    pub edits: bool,
    pub files: Vec<Part>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// Which engine option the file is for: model, diffusion-model, vae or llm.
    pub part: String,
    pub repo: String,
    pub revision: String,
    pub file: String,
    pub sha256: String,
    #[serde(alias = "download_gb")]
    pub download_gb: f64,
}

impl ImageModel {
    /// Memory needed with this engine build: the full size with a GPU, the small size on CPU.
    pub fn need_for(&self, hw: &Hardware, build: Option<&Build>) -> f64 {
        if uses_gpu(hw, build) { self.need_gb[0] } else { self.need_gb[1] }
    }

    /// The model as used for editing: with the memory measured for edits.
    pub fn for_editing(&self) -> ImageModel {
        let mut m = self.clone();
        if let Some(need) = self.edit_need_gb {
            m.need_gb = need;
        }
        m
    }

    pub fn download_gb(&self) -> f64 {
        (self.files.iter().map(|f| f.download_gb).sum::<f64>() * 10.0).round() / 10.0
    }
}

/// The engine option for a file. Only these are ever passed to the engine.
fn flag(part: &str) -> Option<&'static str> {
    match part {
        "model" => Some("--model"),
        "diffusion-model" => Some("--diffusion-model"),
        "vae" => Some("--vae"),
        "llm" => Some("--llm"),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<ImageModel>,
}

pub fn catalog() -> Vec<ImageModel> {
    let c: Catalog = serde_json::from_str(include_str!("../resources/image_models.json")).expect("built-in image_models.json is valid");
    c.models
}

pub fn find(id: &str) -> Option<ImageModel> {
    catalog().into_iter().find(|m| m.id == id)
}

/// `models/images/<id>/`: one folder per image model.
fn dir(paths: &Paths, id: &str) -> PathBuf {
    paths.models().join("images").join(id)
}

/// Where a file of the model is kept: `<part>.gguf` or `<part>.safetensors`.
fn part_path(paths: &Paths, id: &str, p: &Part) -> PathBuf {
    let ext = if p.file.to_ascii_lowercase().ends_with(".safetensors") { "safetensors" } else { "gguf" };
    dir(paths, id).join(format!("{}.{ext}", p.part))
}

pub fn is_installed(paths: &Paths, m: &ImageModel) -> bool {
    m.files.iter().all(|p| part_path(paths, &m.id, p).exists())
}

/// Bytes already downloaded of unfinished downloads (they resume from there).
pub fn partial_bytes(paths: &Paths, m: &ImageModel) -> u64 {
    m.files
        .iter()
        .map(|p| {
            let path = part_path(paths, &m.id, p);
            let part = path.with_extension(format!("{}.part", path.extension().unwrap_or_default().to_string_lossy()));
            std::fs::metadata(part).map_or(0, |m| m.len())
        })
        .sum()
}

/// The best-quality image model this PC runs well (see `models::best_quality`).
pub fn recommend(hw: &Hardware, build: Option<&Build>) -> Option<String> {
    let gpu = uses_gpu(hw, build);
    crate::models::best_quality(catalog().into_iter().filter_map(|m| {
        let score = if gpu { m.gpu_score } else { m.cpu_score };
        (score > 0).then(|| (score, fit_for(&m, hw, build).0, m.id))
    }))
}

/// The model used for editing: the one chosen for "Editing images"; else the image model, if it can
/// edit; else the best downloaded model that can (so editing works as soon as one is downloaded).
pub fn editing_model(paths: &Paths, chosen: Option<&str>, image_model: Option<&str>) -> Option<ImageModel> {
    let usable = |m: &ImageModel| m.edits && is_installed(paths, m);
    chosen
        .and_then(find)
        .filter(usable)
        .or_else(|| image_model.and_then(find).filter(usable))
        .or_else(|| catalog().into_iter().filter(usable).max_by_key(|m| m.gpu_score))
}

/// The downloaded model to create images with when the one in use is gone: the best one this PC runs
/// (see `recommend`), or simply the best one if none is rated as running here.
pub fn best_installed(paths: &Paths, hw: &Hardware, build: Option<&Build>) -> Option<String> {
    best_of(catalog().into_iter().filter(|m| is_installed(paths, m)).collect(), hw, build)
}

fn best_of(models: Vec<ImageModel>, hw: &Hardware, build: Option<&Build>) -> Option<String> {
    let gpu = uses_gpu(hw, build);
    let score = |m: &ImageModel| if gpu { m.gpu_score } else { m.cpu_score };
    crate::models::best_quality(models.iter().map(|m| (score(m), fit_for(m, hw, build).0, m.id.clone())))
        .or_else(|| models.iter().max_by_key(|m| score(m)).map(|m| m.id.clone()))
}

/// The best-quality model for editing images (only models that can edit).
pub fn recommend_editing(hw: &Hardware, build: Option<&Build>) -> Option<String> {
    let gpu = uses_gpu(hw, build);
    crate::models::best_quality(catalog().into_iter().filter(|m| m.edits).map(|m| m.for_editing()).filter_map(|m| {
        let score = if gpu { m.gpu_score } else { m.cpu_score };
        (score > 0).then(|| (score, fit_for(&m, hw, build).0, m.id))
    }))
}

/// How demanding an image model is on this PC. The engine moves image models to the graphics card
/// piece by piece, so they run well split between its memory and normal memory. If the full size is
/// too much, the smaller size is judged (Locruss makes smaller images when memory is short). On the
/// processor alone images take minutes, so that is never better than "high".
pub fn fit_for(m: &ImageModel, hw: &Hardware, build: Option<&Build>) -> (Fit, String) {
    let (f, note) = demand(m, hw, build);
    // The rating must agree with the memory check made before each image (`plan`): a model that would
    // be refused even with the PC's memory as free as it usually gets is too big, whatever the rules
    // above say.
    if f != Fit::TooBig && plan(m, hw, build, hw.ram_gb * USUALLY_FREE, "square").is_err() {
        return (Fit::TooBig, "Too big for this PC's memory".into());
    }
    (f, note)
}

/// The share of a PC's memory that is free when little else is running (Windows keeps the rest).
const USUALLY_FREE: f64 = 0.75;

fn demand(m: &ImageModel, hw: &Hardware, build: Option<&Build>) -> (Fit, String) {
    if uses_gpu(hw, build) {
        // Split between a graphics card and normal memory, the engine also keeps all of the model's
        // files in normal memory (see `plan`): they must fit there comfortably too.
        let judge = |need: f64| {
            let (f, note) = fit(need, hw, build, true);
            let split = hw.best_gpu().is_some_and(|g| !g.integrated && need > g.vram_gb * 0.95);
            let files = (m.download_gb() + 1.0) / hw.ram_gb.max(1.0);
            match () {
                _ if split && files > 0.65 => (Fit::TooBig, "Too big for this PC's memory".to_string()),
                _ if split && files > 0.35 && f < Fit::High => {
                    (Fit::High, "Partly on the graphics card; its files also take much of the normal memory".to_string())
                }
                _ => (f, note),
            }
        };
        let full = judge(m.need_gb[0]);
        if full.0.comfortable() {
            return full;
        }
        // A PC that only makes the smaller size comfortably is never "low demand" for this model (so
        // a PC with more memory, which makes the full size, is never rated worse).
        let small = judge(m.need_gb[1]);
        let rated = small.0.max(Fit::Medium);
        if rated < full.0 {
            let note = if rated > small.0 {
                "Makes smaller images comfortably; the full size takes much of this PC's memory".to_string()
            } else {
                format!("{} (at a smaller image size)", small.1)
            };
            return (rated, note);
        }
        return full;
    }
    // On the processor everything is in normal memory, next to Windows and other programs: a model
    // whose small size needs more than half of the PC's memory would be refused most of the time.
    let (f, note) = fit(m.need_gb[1], hw, build, true);
    if f == Fit::TooBig || m.need_gb[1] > hw.ram_gb * 0.5 {
        return (Fit::TooBig, if f == Fit::TooBig { note } else { "Too big for this PC's memory".into() });
    }
    (Fit::High, "Works on the processor alone: a few minutes per image".into())
}

pub async fn download(app: &AppHandle, http: &reqwest::Client, paths: &Paths, m: &ImageModel, cancel: Arc<AtomicBool>) -> Result<()> {
    let task = format!("image-model:{}", m.id);
    std::fs::create_dir_all(dir(paths, &m.id))?;
    let total = m.files.len();
    for (i, p) in m.files.iter().enumerate() {
        let dest = part_path(paths, &m.id, p);
        if dest.exists() {
            continue;
        }
        if p.revision.len() != 40 || !p.revision.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("{} is not pinned to a repository version", p.file);
        }
        let url = format!("https://huggingface.co/{}/resolve/{}/{}", p.repo, p.revision, p.file);
        let stage = format!("Downloading part {} of {total}", i + 1);
        download::download(app, http, &url, &dest, &task, &stage, Some(&p.sha256), cancel.clone()).await?;
    }
    Ok(())
}

pub fn delete(paths: &Paths, id: &str) -> Result<()> {
    let d = dir(paths, id);
    if d.exists() {
        std::fs::remove_dir_all(&d).with_context(|| format!("cannot delete {}", d.display()))?;
    }
    Ok(())
}

/// Removes work folders left by an image that was being made when Locruss closed.
pub fn clear_work(paths: &Paths) {
    clear_work_but(paths, "");
}

/// The same before an image is made, leaving a dictation that is running at that moment alone.
pub fn clear_image_work(paths: &Paths) {
    clear_work_but(paths, "work-speech-");
}

fn clear_work_but(paths: &Paths, keep: &str) {
    let Ok(entries) = std::fs::read_dir(paths.folder("images")) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !keep.is_empty() && name.starts_with(keep) {
            continue;
        }
        // Only real folders named by Locruss (never following a link).
        if name.starts_with("work-") && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn uses_gpu(hw: &Hardware, build: Option<&Build>) -> bool {
    build.is_some_and(|b| b.uses_gpu) && hw.best_gpu().is_some()
}

/// How an image will be made, decided just before starting, from the memory free right now.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub size: (u32, u32),
    /// Longest side chosen (full or small size).
    pub side: u32,
    /// Part of the model stays in normal memory (a graphics card with too little memory of its own).
    pub offload: bool,
    /// Cap on the engine's own working memory (bytes): it is stopped rather than crowd out the PC.
    pub memory_limit: u64,
    /// Told to the user when the image is made smaller than usual.
    pub note: Option<String>,
}

/// Like the chat model's memory check (context.rs): refuses, rather than letting the PC run out of
/// memory, when the image model doesn't fit the memory free now (after a reserve for Windows). Uses
/// the smaller size when only that fits.
pub fn plan(m: &ImageModel, hw: &Hardware, build: Option<&Build>, available_ram_gb: f64, shape: &str) -> Result<Plan> {
    let budget = crate::context::live_budget_gb(hw, build, available_ram_gb);
    let gpu = uses_gpu(hw, build);
    let options: &[(u32, f64)] = if gpu { &[(m.side[0], m.need_gb[0]), (m.side[1], m.need_gb[1])] } else { &[(m.side[1], m.need_gb[1])] };
    // The cap covers the engine's own (system) memory, not the graphics card's: free RAM minus the
    // same reserve for Windows as above.
    let ram_free = available_ram_gb - (hw.ram_gb * 0.1).max(2.0);
    // With the model split between the graphics card and normal memory, the engine keeps all of the
    // model's files in normal memory: they must fit there too (under the cap), or it would only fail
    // after loading for a while.
    let weights = m.download_gb() + 1.0;
    let card = crate::models::has_card(hw, build);
    let splits = |need: f64| card && !crate::models::card_holds(need, hw, build);
    // The first size (the full one first) that fits the free memory, also counting the files when split.
    let fits_budget = |need: f64| need <= budget;
    let Some(&(side, need)) = options.iter().find(|(_, need)| fits_budget(*need) && !(splits(*need) && weights > ram_free)) else {
        if !options.iter().any(|(_, need)| fits_budget(*need)) {
            let least = options.last().map_or(0.0, |o| o.1);
            bail!(
                "Not enough free memory to create an image safely: {} needs about {least:.0} GB, and about {budget:.1} GB is \
                 free after keeping a reserve for Windows. Close other programs, or choose a smaller image model in Setup.",
                m.name
            );
        }
        bail!(
            "Not enough free memory to create an image safely: the graphics card has too little memory of its own for {}, \
             so its files (about {weights:.0} GB) must also fit in the PC's normal memory, and about {:.1} GB is free after \
             keeping a reserve for Windows. Close other programs, or choose a smaller image model in Setup.",
            m.name,
            ram_free.max(0.0)
        );
    };
    let note = (gpu && side < m.side[0]).then(|| "made smaller than usual to fit the free memory".to_string());
    let offload = splits(need);
    let ram_free = ram_free.max(1.0);
    Ok(Plan { size: size_for(side, shape), side, offload, memory_limit: (ram_free * 1024.0 * 1024.0 * 1024.0) as u64, note })
}

/// Removes `<lora:name:weight>` tags: in the description they would make the engine look for and
/// load extra model files by name (descriptions copied from prompt-sharing sites often contain them).
/// Only the model files Locruss chose are ever loaded.
pub fn without_engine_tags(prompt: &str) -> String {
    static TAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)<\s*lora\s*:[^>]*>").unwrap());
    let mut s = prompt.to_string();
    // Repeated, because removing an inner tag can join the text around it into a new one.
    while TAG.is_match(&s) {
        s = TAG.replace_all(&s, "").into_owned();
    }
    s.trim().to_string()
}

/// Whether the image model fits beside the loaded chat model, so the chat model can stay loaded (no
/// wait to load it again after the image). With a graphics card that has its own memory, both must
/// fit in that memory with room to spare. A built-in GPU can use about half of the PC's memory, so
/// both must fit in that half. On the processor, the free-memory check (`plan`, which sees the
/// memory the chat model takes) decides.
pub fn fits_beside(m: &ImageModel, hw: &Hardware, build: Option<&Build>, chat_gb: f64) -> bool {
    match build.filter(|b| b.uses_gpu).and_then(|_| hw.best_gpu()) {
        Some(g) if !g.integrated => chat_gb + m.need_gb[0] <= g.vram_gb * 0.9,
        Some(_) => chat_gb + m.need_gb[0] <= hw.ram_gb * 0.5,
        None => true,
    }
}

/// For an edit: the size of the new image, with the shape of the picture being changed.
pub fn size_like(long: u32, (w, h): (u32, u32)) -> (u32, u32) {
    let (w, h) = (w.max(1) as u64, h.max(1) as u64);
    let short = |a: u64, b: u64| ((long as u64 * b / a) / 64 * 64).max(64) as u32;
    if w >= h { (long, short(w, h)) } else { (short(h, w), long) }
}

/// Width and height of a PNG Locruss stored, read from its header (the picture itself is not decoded
/// here: images are only decoded by the isolated file reader).
pub fn png_size(path: &Path) -> Result<(u32, u32)> {
    use std::io::Read;
    let mut head = [0u8; 24];
    std::fs::File::open(path)?.read_exact(&mut head)?;
    if head[..8] != [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] || &head[12..16] != b"IHDR" {
        bail!("the image is not a PNG");
    }
    let n = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    Ok((n(16), n(20)))
}

/// Image shapes offered in the chat.
pub fn size_for(long: u32, shape: &str) -> (u32, u32) {
    // Sizes must be multiples of 64; the short side is 3/4 of the long one.
    let short = (long * 3 / 4) / 64 * 64;
    match shape {
        "wide" => (long, short),
        "tall" => (short, long),
        _ => (long, long),
    }
}

/// At most this many pictures in one edit: the one to change and others to take things from.
pub const MAX_PICTURES: usize = 3;

/// The part of a picture the user painted to be changed: a grid of cells over the picture,
/// row by row, '1' where painted. (A grid and not an image file: nothing has to be decoded.)
#[derive(Deserialize, Clone, Debug)]
pub struct Painted {
    pub w: u32,
    pub h: u32,
    pub cells: String,
}

impl Painted {
    /// Writes the mask the engine reads: an image of the given size, white where painted, with
    /// soft edges. Refused when nothing is painted or the grid is not what the window makes.
    pub fn write_mask(&self, (width, height): (u32, u32), to: &Path) -> Result<()> {
        let fits = (8..=256).contains(&self.w) && (8..=256).contains(&self.h) && self.cells.len() == (self.w * self.h) as usize;
        if !fits || !self.cells.bytes().all(|c| c == b'0' || c == b'1') {
            bail!("the painted area could not be read");
        }
        if !self.cells.contains('1') {
            bail!("no part of the picture is painted");
        }
        let grid = image::GrayImage::from_fn(self.w, self.h, |x, y| image::Luma([if self.cells.as_bytes()[(y * self.w + x) as usize] == b'1' { 255 } else { 0 }]));
        image::imageops::resize(&grid, width, height, image::imageops::FilterType::Triangle).save_with_format(to, image::ImageFormat::Png)?;
        Ok(())
    }
}

/// Progress of the image being made.
pub enum Progress {
    Loading,
    Step(u32, u32),
    Finishing,
}

/// Everything the image engine is started with. It can also download models and use other computers
/// (`--mode dgl --script … --autodl on`, `--rpc-servers`), but only when started with those options:
/// Locruss passes this fixed list and nothing else (see the test `only_known_options_reach_the_engine`).
/// The description is in a file, so its words can never become options.
fn engine_args(paths: &Paths, m: &ImageModel, plan: &Plan, work: &Path, references: &[PathBuf], mask: Option<&Path>) -> Result<Vec<std::ffi::OsString>> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut add = |flag: &str, value: &std::ffi::OsStr| {
        args.push(flag.into());
        args.push(value.into());
    };
    for p in &m.files {
        let f = flag(&p.part).ok_or_else(|| anyhow!("unknown model part '{}'", p.part))?;
        let path = part_path(paths, &m.id, p);
        if crate::paths::is_link(&path) {
            bail!("a file of this image model is a link; delete the model in Setup and download it again");
        }
        add(f, path.as_os_str());
    }
    let (width, height) = plan.size;
    add("--prompt-file", work.join("prompt.txt").as_os_str());
    add("--output", work.join("image.png").as_os_str());
    add("--steps", m.steps.to_string().as_ref());
    add("--cfg-scale", m.cfg_scale.to_string().as_ref());
    add("--width", width.to_string().as_ref());
    add("--height", height.to_string().as_ref());
    add("--seed", "-1".as_ref()); // a new image every time
    // Extra model files (LoRA) are never loaded: tags asking for them are removed from the description,
    // and the engine's LoRA folder is an empty folder. Likewise for SD 1.x "embeddings" (looked up by
    // words of the description).
    add("--lora-model-dir", work.join("empty").as_os_str());
    add("--embd-dir", work.join("empty").as_os_str());
    // For an edit: the picture to change first, then any other pictures to take things from.
    for r in references {
        add("--ref-image", r.as_os_str());
    }
    // Only the painted part changes: the engine starts from the picture itself and keeps the rest
    // of it as it is (white in the mask = change).
    if let (Some(mask), Some(first)) = (mask, references.first()) {
        add("--init-img", first.as_os_str());
        add("--mask", mask.as_os_str());
        add("--strength", "1".as_ref());
    }
    if let Some(s) = &m.sampler {
        add("--sampling-method", s.as_ref());
    }
    if plan.offload {
        args.push("--offload-to-cpu".into());
    }
    Ok(args)
}

/// Runs the engine and returns the PNG it wrote (in `work`).
#[allow(clippy::too_many_arguments)]
pub async fn generate(
    paths: &Paths,
    engine: &Installed,
    m: &ImageModel,
    prompt: &str,
    plan: &Plan,
    work: &Path,
    // For an edit: the picture to change, then other pictures to use (copies in `work`).
    references: &[PathBuf],
    // For an edit of one part: white where the picture may change (a file in `work`).
    mask: Option<&Path>,
    on_progress: impl Fn(Progress),
    // Asked when the engine can't run in the sandbox: may it run without one?
    without_sandbox: impl Fn(&str) -> bool,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    std::fs::create_dir_all(work.join("empty"))?;
    std::fs::write(work.join("prompt.txt"), without_engine_tags(prompt))?;
    let out = work.join("image.png");

    let args = engine_args(paths, m, plan, work, references, mask)?;
    let log_path = paths.logs().join(if crate::paths::is_preview() { "image-engine-preview.log" } else { "image-engine.log" });
    let mut log = std::fs::File::create(&log_path).context("cannot create the image engine log")?;
    // Inside a sandbox with no network whenever the engine works the same in there.
    #[cfg(any(windows, target_os = "linux"))]
    let boxed = sandbox_works(paths, engine, work).await;
    #[cfg(not(any(windows, target_os = "linux")))]
    let boxed: std::result::Result<(), String> = Err(crate::NO_SANDBOX_HERE.into());
    if let (Err(why), true) = (&boxed, crate::engine::sandbox_proven(paths, &engine.id)) {
        bail!("The image engine could not be started in the sandbox this time ({why}), and Locruss does not run it without one after it has worked in it. Try again; if it keeps happening, remove the image engine in Setup and install it again.");
    }
    if let Err(why) = &boxed {
        // Never without the sandbox unless the user was told what that means and agreed.
        if !tokio::task::block_in_place(|| without_sandbox(why)) {
            bail!("The image was not made: the image engine can't run in {} on this PC ({why}), and you chose not to run it without one.", if cfg!(windows) { "the Windows sandbox" } else { "a sandbox" });
        }
    }
    if let Ok(mut last) = LAST_SANDBOX.lock() {
        *last = Some(boxed.clone());
    }
    {
        use std::io::Write;
        let _ = writeln!(log, "[Locruss] network block by the system (sandbox): {}", match &boxed {
            Ok(()) => "on".to_string(),
            Err(why) => format!("off ({why})"),
        });
    }
    let mut running = 'started: {
        #[cfg(windows)]
        if boxed.is_ok() {
        let refs: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        let model_dir = dir(paths, &m.id);
        let mut r = crate::sandbox::start(
            &engine.server_exe(),
            &refs,
            &engine.bin_dir,
            &[&engine_dir(paths, engine), &model_dir],
            work,
            plan.memory_limit as usize,
            crate::server::sandbox_env,
            &[],
        )
        .context("cannot start the image engine")?;
        crate::engine::note_sandbox_proven(paths, &engine.id);
        let (o, e) = (r.stdout.take().context("no output from the image engine")?, r.stderr.take().context("no output from the image engine")?);
        break 'started Engine { stdout: Box::pin(tokio::fs::File::from_std(o)), stderr: Box::pin(tokio::fs::File::from_std(e)), process: Process::Boxed(r) };
        }
        // On Linux: in the sandbox when it works here, and under a memory limit where the system
        // applies one for ordinary users (the check before each image is the main protection).
        #[cfg(target_os = "linux")]
        let mut cmd = {
            // (Found out once, with a short test run: not on a thread the app needs.)
            let mut line = tokio::task::block_in_place(|| crate::linux::memory_cap(plan.memory_limit)).unwrap_or_default();
            let capped = !line.is_empty();
            if boxed.is_ok() {
                let model_dir = dir(paths, &m.id);
                line.extend(crate::linux::engine_sandbox(&engine.server_exe(), &args, &engine.bin_dir, &[&engine_dir(paths, engine), &model_dir], work).map_err(|e| anyhow!("cannot start the image engine: {e}"))?);
            } else {
                line.push(engine.server_exe().into());
                line.extend(args.iter().cloned());
            }
            {
                use std::io::Write;
                let _ = writeln!(log, "[Locruss] memory limit by the system: {}", if capped { "on" } else { "off (the system applies none for ordinary users here)" });
            }
            let mut cmd = tokio::process::Command::new(&line[0]);
            cmd.args(&line[1..]);
            if boxed.is_ok() {
                cmd.env_clear().envs(crate::linux::sandbox_env());
            } else {
                crate::server::keep_engine_private(&mut cmd);
            }
            // (What sets the memory limit finds the system's group manager through these two.)
            if capped {
                for name in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
                    if let Some(value) = std::env::var_os(name) {
                        cmd.env(name, value);
                    }
                }
            }
            cmd
        };
        #[cfg(not(target_os = "linux"))]
        let mut cmd = {
            let mut cmd = tokio::process::Command::new(engine.server_exe());
            crate::server::keep_engine_private(&mut cmd);
            cmd.args(&args);
            cmd
        };
        cmd.current_dir(&engine.bin_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // no console window
        // (On Linux the system ends it when Locruss ends.)
        let mut child = crate::server::spawn_engine(cmd).context("cannot start the image engine")?;
        // From here on a model file is read inside the sandbox: this engine is never run outside it again.
        #[cfg(target_os = "linux")]
        if boxed.is_ok() {
            crate::engine::note_sandbox_proven(paths, &engine.id);
        }
        // Its own Windows job: caps its memory, and ends it whenever this job handle closes (Stop, an
        // error, or Locruss closing or crashing). Without the cap it is not run at all.
        #[cfg(windows)]
        let job = match child.raw_handle().map(|h| Job::limit(h, plan.memory_limit)) {
            Some(Ok(job)) => job,
            _ => {
                let _ = child.kill().await;
                bail!("Locruss couldn't limit the image engine's memory on this PC, so it was not run");
            }
        };
        let (o, e) = (child.stdout.take().context("no output from the image engine")?, child.stderr.take().context("no output from the image engine")?);
        #[cfg(windows)]
        let process = Process::Plain(child, job);
        #[cfg(not(windows))]
        let process = Process::Plain(child);
        Engine { stdout: Box::pin(o), stderr: Box::pin(e), process }
    };

    on_progress(Progress::Loading);
    let (mut buf_out, mut buf_err) = ([0u8; 4096], [0u8; 4096]);
    let (mut out_open, mut err_open) = (true, true);
    let mut tracker = Tracker::default();
    let mut handle = |bytes: &[u8]| {
        use std::io::Write;
        let _ = log.write_all(bytes);
        for p in tracker.feed(&String::from_utf8_lossy(bytes)) {
            on_progress(p);
        }
    };
    // When the engine has ended, what is left of its output is read for a moment longer and no more
    // (another program started at the same instant can hold the output open).
    let mut ended_at: Option<std::time::Instant> = None;
    while out_open || err_open {
        if cancel.load(Ordering::SeqCst) {
            running.process.kill().await;
            bail!(download::Cancelled);
        }
        match ended_at {
            Some(at) if at.elapsed() > Duration::from_secs(2) => break,
            None if running.process.ended()?.is_some() => ended_at = Some(std::time::Instant::now()),
            _ => {}
        }
        tokio::select! {
            n = running.stdout.read(&mut buf_out), if out_open => match n {
                Ok(0) | Err(_) => out_open = false,
                Ok(n) => handle(&buf_out[..n]),
            },
            n = running.stderr.read(&mut buf_err), if err_open => match n {
                Ok(0) | Err(_) => err_open = false,
                Ok(n) => handle(&buf_err[..n]),
            },
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
    }
    // Its output has ended, so it is ending: how it ended.
    let (ok, status) = loop {
        if cancel.load(Ordering::SeqCst) {
            running.process.kill().await;
            bail!(download::Cancelled);
        }
        if let Some(ended) = running.process.ended()? {
            break ended;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    if !ok || !out.exists() {
        bail!(
            "the image engine stopped without an image ({status}). It may have needed more memory than is free: try a \
             smaller shape, close other programs, or use a smaller image model. {}",
            crate::server::log_tail(&log_path)
        );
    }
    Ok(out)
}

/// How the last image was made while Locruss has been open: in the sandbox, or why not.
static LAST_SANDBOX: std::sync::Mutex<Option<std::result::Result<(), String>>> = std::sync::Mutex::new(None);

/// For Setup: `None` until an image has been made since Locruss was opened; then whether Windows
/// blocked the image engine from the network (`Ok`), or why it could not (`Err`).
pub fn last_sandbox() -> Option<std::result::Result<(), String>> {
    LAST_SANDBOX.lock().ok().and_then(|l| l.clone())
}

/// The running image engine: in the sandbox, or as an ordinary program with its memory capped.
struct Engine {
    stdout: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    stderr: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    process: Process,
}

enum Process {
    #[cfg(windows)]
    Boxed(crate::sandbox::Running),
    #[cfg(windows)]
    Plain(tokio::process::Child, #[allow(dead_code)] Job),
    #[cfg(not(windows))]
    Plain(tokio::process::Child),
}

impl Process {
    async fn kill(&mut self) {
        match self {
            #[cfg(windows)]
            Process::Boxed(r) => r.kill(),
            #[cfg(windows)]
            Process::Plain(child, _) => {
                let _ = child.kill().await;
            }
            #[cfg(not(windows))]
            Process::Plain(child) => {
                let _ = child.kill().await;
            }
        }
    }

    /// Whether it ended well and how to describe the way it ended; `None` while it runs.
    fn ended(&mut self) -> Result<Option<(bool, String)>> {
        Ok(match self {
            #[cfg(windows)]
            Process::Boxed(r) => r.try_wait().map(|code| (code == 0, format!("exit code: {code:#x}"))),
            #[cfg(windows)]
            Process::Plain(child, _) => child.try_wait()?.map(|s| (s.success(), s.to_string())),
            #[cfg(not(windows))]
            Process::Plain(child) => child.try_wait()?.map(|s| (s.success(), s.to_string())),
        })
    }
}

fn engine_dir(paths: &Paths, engine: &Installed) -> PathBuf {
    paths.engines().join(&engine.id)
}

/// Whether an engine (image or chat) can be run inside the Windows sandbox on this PC: it must start there
/// and see exactly the graphics devices it sees outside (otherwise it would quietly work without the
/// graphics card, many times slower). Found out once for each installed engine while Locruss is open;
/// the reason is given when it can't.
#[cfg(windows)]
pub(crate) async fn sandbox_works(paths: &Paths, engine: &Installed, work: &Path) -> std::result::Result<(), String> {
    static KNOWN: std::sync::Mutex<Vec<(String, std::result::Result<(), String>)>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{}|{}", engine_dir(paths, engine).display(), engine.installed_at);
    if let Some(known) = KNOWN.lock().ok().and_then(|k| k.iter().find(|(id, _)| *id == key).map(|(_, r)| r.clone())) {
        return known;
    }
    let (exe, bin, dir, work) = (engine.server_exe(), engine.bin_dir.clone(), engine_dir(paths, engine), work.to_path_buf());
    let found = tokio::task::spawn_blocking(move || -> Result<()> {
        let outside = crate::engine::probe(&exe)?;
        let arg = std::ffi::OsString::from("--list-devices");
        let mut r = crate::sandbox::start(&exe, &[arg.as_os_str()], &bin, &[&dir], &work, 2 << 30, crate::server::sandbox_env, &[])?;
        let (out, err) = (r.stdout.take().context("no output")?, r.stderr.take().context("no output")?);
        // Each stream is read on a thread of its own, so a full one can't stall the program and a
        // program that hangs can't stall this: the wait below has a limit.
        let read = |mut from: std::fs::File| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = std::io::Read::read_to_end(&mut from, &mut bytes);
                String::from_utf8_lossy(&bytes).to_string()
            })
        };
        let (out, err) = (read(out), read(err));
        let started = std::time::Instant::now();
        let code = loop {
            if let Some(code) = r.try_wait() {
                break code;
            }
            if started.elapsed() > Duration::from_secs(30) {
                r.kill();
                bail!("the engine did not answer in the sandbox");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let text = format!("{}\n{}", out.join().unwrap_or_default(), err.join().unwrap_or_default());
        if code != 0 {
            bail!("the engine does not start in the sandbox (code {code:#x})");
        }
        let inside = crate::engine::devices_in(&text)?;
        // Compared by name: the free memory printed beside a device changes from moment to moment.
        let names = |d: &[String]| d.iter().map(|x| x.split(" (").next().unwrap_or(x).trim().to_string()).collect::<Vec<_>>();
        if names(&inside) != names(&outside) {
            bail!("the engine does not see the same graphics devices in the sandbox ({} instead of {})", inside.len(), outside.len());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r.map_err(|e| format!("{e:#}")));
    // Only a success is remembered: a failure may be passing (a busy graphics card), so the next
    // image tries again.
    if found.is_ok() {
        if let Ok(mut k) = KNOWN.lock() {
            k.push((key, Ok(())));
        }
    }
    found
}

/// Whether an engine (image or chat) can be run inside the Linux sandbox on this PC: the sandbox
/// can be made, the engine starts there and sees exactly the graphics devices it sees outside.
/// Found out once for each installed engine while Locruss is open; the reason when it can't.
#[cfg(target_os = "linux")]
pub(crate) async fn sandbox_works(paths: &Paths, engine: &Installed, work: &Path) -> std::result::Result<(), String> {
    static KNOWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{}|{}", engine_dir(paths, engine).display(), engine.installed_at);
    if KNOWN.lock().is_ok_and(|k| k.contains(&key)) {
        return Ok(());
    }
    let (exe, bin, dir, work) = (engine.server_exe(), engine.bin_dir.clone(), engine_dir(paths, engine), work.to_path_buf());
    let found = tokio::task::spawn_blocking(move || crate::linux::engine_sandbox_works(&exe, &bin, &dir, &work)).await.map_err(|e| e.to_string()).and_then(|r| r);
    // Only a success is remembered: a failure may be passing, so the next start tries again.
    if found.is_ok() {
        if let Ok(mut k) = KNOWN.lock() {
            k.push(key);
        }
    }
    found
}

/// A Windows job for one run of the image engine (see `generate`). Kept as an integer so the
/// future that holds it can move between threads.
#[cfg(windows)]
struct Job(usize);

#[cfg(windows)]
impl Job {
    fn limit(process: std::os::windows::io::RawHandle, memory: u64) -> windows::core::Result<Job> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        };
        unsafe {
            let job = Job(CreateJobObjectW(None, PCWSTR::null())?.0 as usize);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = memory as usize;
            SetInformationJobObject(
                HANDLE(job.0 as *mut _),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )?;
            AssignProcessToJobObject(HANDLE(job.0 as *mut _), HANDLE(process as *mut _))?;
            Ok(job)
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // Closing the last handle ends the engine if it is still running.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(self.0 as *mut _));
        }
    }
}

/// Reads the engine's output for progress. Output can come on either stream, in any chunks. Steps
/// are only counted between "sampling started" and "sample completed": loading the model shows
/// progress bars of the same form ("| 338/386 - ..."). Step bars look like "|=====>   | 3/8 - 2.51s/it".
#[derive(Default)]
struct Tracker {
    sampling: bool,
    done: bool,
    /// Number of steps, from "sampling started: ..., steps=8" (0 until known).
    total: u32,
    last: (u32, u32),
    /// The end of the previous piece of output, so a marker split between two reads is still found.
    tail: String,
}

static STEPS_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"steps=(\d+)").expect("valid regex"));
static BAR_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(\d+)/(\d+) - ").expect("valid regex"));

impl Tracker {
    fn feed(&mut self, piece: &str) -> Vec<Progress> {
        let mut out = Vec::new();
        let joined = format!("{}{piece}", self.tail);
        let keep = joined.char_indices().rev().nth(63).map_or(0, |(i, _)| i);
        self.tail = joined[keep..].to_string();
        let mut text = joined.as_str();
        if !self.sampling {
            let Some(i) = text.find("sampling started") else { return out };
            self.sampling = true;
            text = &text[i..];
        }
        if self.total == 0 {
            // Only trusted once something follows the number (a read may end in the middle of it).
            if let Some(c) = STEPS_RE.captures(text).filter(|c| c.get(0).is_some_and(|m| m.end() < text.len())) {
                self.total = c[1].parse().unwrap_or(0);
            }
        }
        if self.done {
            return out;
        }
        let end = text.find("sample completed");
        let steps = &text[..end.unwrap_or(text.len())];
        if let Some(c) = BAR_RE.captures_iter(steps).last() {
            let (n, t) = (c[1].parse().unwrap_or(0), c[2].parse().unwrap_or(0));
            // Only the image's steps: the model also loads after sampling starts, with bars of the same form.
            if t > 0 && (self.total == 0 || t == self.total) && (n, t) != self.last {
                self.last = (n, t);
                out.push(Progress::Step(n, t));
            }
        }
        if end.is_some() {
            self.done = true;
            out.push(Progress::Finishing);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_check_before_creating() {
        use crate::hardware::{Gpu, Vendor};
        let z = find("z-image-turbo").unwrap();
        let gpu = |vram: f64, integrated: bool| Gpu { name: "g".into(), vendor: Vendor::Intel, vram_gb: vram, integrated };
        let pc = |ram: f64, g: Option<Gpu>| Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: ram, avx2: true, gpus: g.into_iter().collect() };
        let vulkan = crate::engine::find("sd-vulkan");
        let cpu = crate::engine::find("sd-cpu");
        // Built-in GPU, plenty free: full size.
        let p = plan(&z, &pc(64.0, Some(gpu(0.5, true))), vulkan, 40.0, "square").unwrap();
        assert_eq!((p.size, p.offload, p.note.is_none()), ((1024, 1024), false, true));
        // Built-in GPU, only enough for the small size: smaller, and the user is told.
        let p = plan(&z, &pc(32.0, Some(gpu(0.5, true))), vulkan, 12.0, "wide").unwrap();
        assert_eq!(p.size, (512, 384));
        assert!(p.note.is_some());
        // Not enough for anything: refused.
        assert!(plan(&z, &pc(16.0, None), cpu, 6.0, "square").is_err());
        // Graphics card with too little memory of its own: part of the model stays in normal memory.
        let p = plan(&z, &pc(32.0, Some(gpu(8.0, false))), vulkan, 20.0, "square").unwrap();
        assert!(p.offload);
        assert_eq!(p.size, (1024, 1024));
        // The cap never exceeds what was free (minus the reserve).
        assert!(p.memory_limit < 20 * 1024 * 1024 * 1024);
        // The full size would be split with normal memory, but the model's files don't fit in what is
        // free there (16 GB PC, 8 GB card, 8 GB free: ~7.7 GB of files > 6 GB): the small size, which
        // fits in the card alone, is made instead.
        let p = plan(&z, &pc(16.0, Some(gpu(8.0, false))), vulkan, 8.0, "square").unwrap();
        assert_eq!((p.size, p.offload, p.note.is_some()), ((512, 512), false, true));
        // A card too small for either size, and the files don't fit in the free normal memory: refused
        // up front (it would only fail after loading for a while).
        let refused = plan(&z, &pc(16.0, Some(gpu(4.0, false))), vulkan, 8.0, "square").unwrap_err().to_string();
        assert!(refused.contains("its files"), "{refused}");
    }

    /// Ratings and the memory check before each image must agree, on many PCs: whatever is not rated
    /// "too big" can be made with the memory a PC usually has free, and more memory never rates worse.
    #[test]
    fn image_ratings_agree_with_the_memory_check() {
        use crate::hardware::{Gpu, Vendor};
        let pc = |ram: f64, g: Option<(f64, bool)>| Hardware {
            cpu_name: "x".into(),
            cpu_cores: 8,
            ram_gb: ram,
            avx2: true,
            gpus: g.map(|(vram_gb, integrated)| Gpu { name: "g".into(), vendor: Vendor::Nvidia, vram_gb, integrated }).into_iter().collect(),
        };
        let vulkan = crate::engine::find("sd-vulkan");
        let cpu = crate::engine::find("sd-cpu");
        let gpus = [None, Some((0.5, true)), Some((2.0, false)), Some((4.0, false)), Some((6.0, false)), Some((8.0, false)),
            Some((12.0, false)), Some((16.0, false)), Some((24.0, false))];
        let models: Vec<ImageModel> = catalog().into_iter().flat_map(|m| if m.edits { vec![m.clone(), m.for_editing()] } else { vec![m] }).collect();
        for m in &models {
            for g in gpus {
                let build = if g.is_some() { vulkan } else { cpu };
                let mut last = Fit::TooBig;
                for ram in [7.8, 12.0, 16.0, 24.0, 32.0, 64.0] {
                    let hw = pc(ram, g);
                    let rated = fit_for(m, &hw, build).0;
                    let at = format!("{} (needs {:?}), {ram} GB RAM, {g:?}", m.id, m.need_gb);
                    assert!(rated <= last, "more memory rated worse: {at}");
                    last = rated;
                    if rated != Fit::TooBig {
                        let made = plan(m, &hw, build, ram * USUALLY_FREE, "square");
                        assert!(made.is_ok(), "rated {rated:?} but refused with the memory that is usually free: {at}: {}", made.unwrap_err());
                    }
                }
            }
        }
        // What is recommended can be made.
        for g in gpus {
            for ram in [7.8, 12.0, 16.0, 32.0, 64.0] {
                let (hw, build) = (pc(ram, g), if g.is_some() { vulkan } else { cpu });
                if let Some(id) = recommend(&hw, build) {
                    assert_ne!(fit_for(&find(&id).unwrap(), &hw, build).0, Fit::TooBig, "{id}, {ram} GB RAM, {g:?}");
                }
                if let Some(id) = recommend_editing(&hw, build) {
                    let m = find(&id).unwrap();
                    assert!(m.edits, "{id} can't edit");
                    assert_ne!(fit_for(&m.for_editing(), &hw, build).0, Fit::TooBig, "{id} (editing), {ram} GB RAM, {g:?}");
                }
            }
        }
    }

    #[test]
    fn a_replacement_image_model_is_one_the_pc_runs() {
        // 12 GB PC without a graphics card, all models downloaded: Z-Image's small size (7 GB) is too
        // much there, Stable Diffusion 1.5 works. The best one that runs is chosen, not the best overall.
        let pc = Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: 11.9, avx2: true, gpus: vec![] };
        let cpu = crate::engine::find("sd-cpu");
        let left: Vec<ImageModel> = catalog().into_iter().filter(|m| m.id != "flux2-klein-4b").collect();
        let pick = best_of(left.clone(), &pc, cpu).unwrap();
        assert_ne!(fit_for(&find(&pick).unwrap(), &pc, cpu).0, Fit::TooBig, "{pick}");
        // If nothing runs here, still one of them (the user can then see why in Setup), never none.
        let tiny = Hardware { ram_gb: 2.0, ..pc };
        assert!(best_of(left, &tiny, cpu).is_some());
        assert_eq!(best_of(vec![], &tiny, cpu), None);
    }

    #[test]
    fn every_image_model_shows_its_license() {
        for m in catalog() {
            assert!(!m.license.is_empty() && m.license_url.starts_with("https://"), "{}", m.id);
        }
    }

    #[test]
    fn nothing_is_recommended_that_can_never_start() {
        use crate::hardware::Hardware;
        // 8 GB PC without a graphics card: only a model whose small size leaves room for Windows.
        let pc = Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: 7.8, avx2: true, gpus: vec![] };
        let cpu = crate::engine::find("sd-cpu");
        let pick = recommend(&pc, cpu).and_then(|id| find(&id)).expect("a model");
        assert!(pick.need_gb[1] <= pc.ram_gb * 0.5, "{}", pick.id);
        assert_eq!(recommend_editing(&pc, cpu), None);
        // A "16 GB" PC (15.8 reported) without a graphics card: editing with FLUX.2 klein needs 8 GB at the
        // small size, more than half of it, and would be refused most of the time: not recommended. Its
        // smaller file (7 GB) is the one for such a PC.
        let pc16 = Hardware { ram_gb: 15.8, ..pc.clone() };
        assert_eq!(recommend_editing(&pc16, cpu).as_deref(), Some("flux2-klein-4b-small"));
        let pick = recommend(&pc16, cpu).and_then(|id| find(&id)).expect("a model");
        assert!(pick.need_gb[1] <= pc16.ram_gb * 0.5, "{}", pick.id);
    }

    #[test]
    fn recommends_the_best_quality_the_pc_runs_well() {
        use crate::hardware::{Gpu, Vendor};
        let pc = |ram: f64, vram: f64| Hardware {
            cpu_name: "x".into(),
            cpu_cores: 8,
            ram_gb: ram,
            avx2: true,
            gpus: vec![Gpu { name: "g".into(), vendor: Vendor::Nvidia, vram_gb: vram, integrated: false }],
        };
        let vulkan = crate::engine::find("sd-vulkan");
        // A 12 GB graphics card with 32 GB RAM (e.g. RTX 4070 Super): Z-Image Turbo, not SD 1.5.
        let z = find("z-image-turbo").unwrap();
        assert!(fit_for(&z, &pc(32.0, 12.0), vulkan).0.comfortable());
        assert_eq!(recommend(&pc(32.0, 12.0), vulkan).as_deref(), Some("z-image-turbo"));
        // A 4 GB card with 8 GB RAM: only the small model runs well.
        assert_eq!(recommend(&pc(8.0, 4.0), vulkan).as_deref(), Some("sd15"));
        // Editing: only models that can edit are ever recommended for it.
        let edit = recommend_editing(&pc(32.0, 12.0), vulkan);
        assert!(edit.as_ref().is_some_and(|id| find(id).unwrap().edits));
        // Editing is judged with the memory measured for edits (more than for creating).
        let klein = find("flux2-klein-4b").unwrap();
        assert!(klein.for_editing().need_gb[0] > klein.need_gb[0]);
        assert!(fit_for(&klein.for_editing(), &pc(32.0, 12.0), vulkan).0.comfortable());
        assert_eq!(edit.as_deref(), Some("flux2-klein-4b"));
    }

    #[test]
    fn edits_keep_the_picture_shape() {
        assert_eq!(size_like(1024, (1280, 960)), (1024, 768));
        assert_eq!(size_like(1024, (720, 1280)), (576, 1024));
        assert_eq!(size_like(512, (1000, 1000)), (512, 512));
        // Extreme shapes never give a side of 0.
        assert_eq!(size_like(512, (5000, 10)), (512, 64));
    }

    #[test]
    fn png_size_reads_only_the_header() {
        let dir = std::env::temp_dir().join(format!("locruss-png-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.png");
        let mut head = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        head.extend_from_slice(b"IHDR");
        head.extend_from_slice(&640u32.to_be_bytes());
        head.extend_from_slice(&480u32.to_be_bytes());
        std::fs::write(&p, &head).unwrap();
        assert_eq!(png_size(&p).unwrap(), (640, 480));
        std::fs::write(&p, b"GIF89a not a png at all.").unwrap();
        assert!(png_size(&p).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_model_stays_loaded_only_when_both_fit() {
        use crate::hardware::{Gpu, Vendor};
        let z = find("z-image-turbo").unwrap();
        let vulkan = crate::engine::find("sd-vulkan");
        let card = |vram: f64| Hardware {
            cpu_name: "x".into(),
            cpu_cores: 8,
            ram_gb: 32.0,
            avx2: true,
            gpus: vec![Gpu { name: "g".into(), vendor: Vendor::Nvidia, vram_gb: vram, integrated: false }],
        };
        assert!(!fits_beside(&z, &card(12.0), vulkan, 6.0));
        assert!(fits_beside(&z, &card(24.0), vulkan, 6.0));
        // A built-in GPU shares the PC's memory and can use about half of it.
        let built_in = |ram: f64| Hardware {
            ram_gb: ram,
            gpus: vec![Gpu { name: "g".into(), vendor: Vendor::Intel, vram_gb: 0.1, integrated: true }],
            ..card(0.0)
        };
        let klein = find("flux2-klein-4b").unwrap().for_editing();
        assert!(!fits_beside(&klein, &built_in(64.0), vulkan, 21.0)); // 21 + 17 GB is more than half of 64 GB
        assert!(fits_beside(&klein, &built_in(64.0), vulkan, 6.0));
    }

    #[test]
    fn only_known_options_reach_the_engine() {
        // Privacy: the engine can go online only with options Locruss never passes. Every option must
        // be on this list, and every value must be Locruss's own (a path in its folders, or a number).
        const ALLOWED: [&str; 18] = [
            "--model", "--diffusion-model", "--vae", "--llm", "--prompt-file", "--output", "--steps", "--cfg-scale",
            "--width", "--height", "--seed", "--lora-model-dir", "--embd-dir", "--ref-image", "--sampling-method",
            "--init-img", "--mask", "--strength",
        ];
        let paths = Paths::new(std::path::PathBuf::from(r"C:\data"));
        let work = paths.folder("images").join("work-1");
        for m in catalog() {
            let (one, two) = (vec![work.join("source.png")], vec![work.join("source.png"), work.join("source-2.png")]);
            for (offload, references, mask) in [(false, vec![], None), (true, one.clone(), None), (false, two, None), (false, one, Some(work.join("mask.png")))] {
                let plan = Plan { size: (1024, 768), side: 1024, offload, memory_limit: 1, note: None };
                let args: Vec<String> = engine_args(&paths, &m, &plan, &work, &references, mask.as_deref())
                    .unwrap()
                    .into_iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                let mut i = 0;
                while i < args.len() {
                    if args[i] == "--offload-to-cpu" {
                        i += 1;
                        continue;
                    }
                    assert!(ALLOWED.contains(&args[i].as_str()), "{}: unexpected option {}", m.id, args[i]);
                    let value = &args[i + 1];
                    let ours = value.starts_with(r"C:\data") || value == "-1" || value.parse::<f64>().is_ok() || m.sampler.as_deref() == Some(value.as_str());
                    assert!(ours, "{}: unexpected value {value} for {}", m.id, args[i]);
                    i += 2;
                }
                for never in ["--script", "--mode", "-M", "--autodl", "--rpc-servers", "--allow-download-host", "--allow-download-dir"] {
                    assert!(!args.iter().any(|a| a == never), "{}: {never} must never be passed", m.id);
                }
                assert_eq!(args.iter().filter(|a| *a == "--ref-image").count(), references.len());
                // A mask always comes with the picture it is for.
                assert_eq!(args.iter().any(|a| a == "--mask"), mask.is_some());
                assert_eq!(args.iter().any(|a| a == "--init-img"), mask.is_some());
            }
        }
    }

    #[test]
    fn a_painted_area_becomes_a_mask() {
        let dir = std::env::temp_dir().join(format!("locruss-mask-test-{}", crate::attach::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        // The right half of an 8 by 8 grid.
        let painted = Painted { w: 8, h: 8, cells: "00001111".repeat(8) };
        painted.write_mask((640, 384), &dir.join("mask.png")).unwrap();
        let mask = image::open(dir.join("mask.png")).unwrap().to_luma8();
        assert_eq!((mask.width(), mask.height()), (640, 384));
        assert_eq!((mask.get_pixel(40, 200).0[0], mask.get_pixel(600, 200).0[0]), (0, 255));
        for bad in [Painted { w: 8, h: 8, cells: "0".repeat(64) }, Painted { w: 8, h: 8, cells: "1".repeat(63) }, Painted { w: 8, h: 8, cells: "2".repeat(64) }, Painted { w: 4000, h: 4000, cells: String::new() }] {
            assert!(bad.write_mask((64, 64), &dir.join("no.png")).is_err());
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extra_model_files_are_never_requested() {
        assert_eq!(without_engine_tags("a fox <lora:../../secret:1.0> in snow <LoRA : x:0.5>"), "a fox  in snow");
        assert_eq!(without_engine_tags("a <b>bold</b> fox"), "a <b>bold</b> fox");
        // Nested: removing the inner tag must not leave a working outer one.
        assert!(!without_engine_tags(r"a fox <lo<lora:x:1>ra:..\..\evil:1>").to_lowercase().contains("<lora"));
    }

    #[test]
    fn progress_counts_only_image_steps() {
        let mut t = Tracker::default();
        let steps = |v: Vec<Progress>| v.iter().map(|p| match p { Progress::Step(n, t) => format!("{n}/{t}"), Progress::Finishing => "done".into(), Progress::Loading => "loading".into() }).collect::<Vec<_>>().join(",");
        assert_eq!(steps(t.feed("loading tensors |=====> | 338/386 - 120.5it/s")), "");
        assert_eq!(steps(t.feed("[I] sampling started: method=euler, steps=8\n  |==>  | 1/8 - 15.56s/it")), "1/8");
        assert_eq!(steps(t.feed("\r  |====>  | 2/8 - 8.62s/it\r  |=====> | 3/8 - 8.60s/it")), "3/8");
        assert_eq!(steps(t.feed("loading tensors | 260/452 - 300it/s")), "");
        assert_eq!(steps(t.feed("| 8/8 - 8.69s/it\n[I] sample completed in 76.70 s")), "8/8,done");
        assert_eq!(steps(t.feed("decoding |==> | 5/9 - 1s/it")), "");
        // Markers split between two reads are still found.
        let mut t = Tracker::default();
        assert_eq!(steps(t.feed("[I] sampling sta")), "");
        assert_eq!(steps(t.feed("rted: method=euler, steps=4\n | 1/4 - 2s/it")), "1/4");
        assert_eq!(steps(t.feed(" | 4/4 - 2s/it [I] sample comp")), "4/4");
        assert_eq!(steps(t.feed("leted in 9 s")), "done");
        // The step count arriving later, or cut in half, is still read correctly.
        let mut t = Tracker::default();
        assert_eq!(steps(t.feed("[I] sampling started: method=euler, steps=1")), "");
        assert_eq!(steps(t.feed("6\n loading | 260/452 - 300it/s")), "");
        assert_eq!(steps(t.feed(" | 3/16 - 2s/it")), "3/16");
    }

    #[test]
    fn catalog_is_pinned_and_safe() {
        for m in catalog() {
            assert!(crate::models::valid_id(&m.id), "{}", m.id);
            assert!(!m.files.is_empty());
            for p in &m.files {
                assert!(flag(&p.part).is_some(), "{}: {}", m.id, p.part);
                assert_eq!(p.revision.len(), 40, "{}", p.file);
                assert_eq!(p.sha256.len(), 64, "{}", p.file);
            }
            for side in m.side {
                let (w, h) = size_for(side, "wide");
                assert!(w % 64 == 0 && h % 64 == 0 && w > h);
            }
            assert!(m.need_gb[0] >= m.need_gb[1]);
        }
    }
}
