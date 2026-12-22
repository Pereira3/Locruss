//! The model catalog: what can be downloaded, what fits this PC, and downloading.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::download;
use crate::engine::Build;
use crate::hardware::Hardware;
use crate::paths::Paths;

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub repo: String,
    #[serde(default)]
    pub quant: Option<String>,
    #[serde(alias = "download_gb")]
    pub download_gb: f64,
    #[serde(alias = "need_gb")]
    pub need_gb: f64,
    #[serde(alias = "gpu_score")]
    pub gpu_score: u32,
    #[serde(alias = "cpu_score")]
    pub cpu_score: u32,
    /// Mixture-of-experts model: stays fast when partly in normal memory (see `fit`).
    #[serde(default)]
    pub moe: bool,
    /// Preference for the "Reading images" role, [with a GPU, CPU only]; absent = never recommended.
    #[serde(default, alias = "vision_score", skip_serializing_if = "Option::is_none")]
    pub vision_score: Option<[u32; 2]>,
    /// Preference for the "Coding" role, [with a GPU, CPU only]; absent = never recommended.
    #[serde(default, alias = "coding_score", skip_serializing_if = "Option::is_none")]
    pub coding_score: Option<[u32; 2]>,
    #[serde(default)]
    pub notes: String,
    /// The model's own license (e.g. "Apache-2.0", "Gemma Terms of Use"), shown in Setup.
    #[serde(default)]
    pub license: String,
    /// Exact file in the repository. Built-in models and models added by the user are pinned to a
    /// file, a repository version (`revision`) and its SHA-256, so a swapped file is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Repository version (commit) the file is downloaded from; "main" if unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// SHA-256 published by Hugging Face for `file`, checked after downloading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Added by the user from a Hugging Face link, not part of the built-in list.
    #[serde(default)]
    pub custom: bool,
    /// For models that can see images: the vision add-on ("multimodal projector") in the same
    /// repository and version, pinned by SHA-256 like the model itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj: Option<Projector>,
    /// A very large model published as several files (`…-00001-of-00003.gguf`): its parts in order,
    /// each pinned by SHA-256. They are downloaded, checked and joined into the one file Locruss
    /// uses; `sha256` is then the joined file's own fingerprint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Projector {
    pub file: String,
    pub sha256: String,
    #[serde(alias = "download_gb")]
    pub download_gb: f64,
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<CatalogModel>,
}

/// The built-in list.
pub fn catalog() -> Vec<CatalogModel> {
    let c: Catalog = serde_json::from_str(include_str!("../resources/models.json"))
        .expect("built-in models.json is valid");
    c.models
}

/// Model IDs are also file names: lowercase letters, digits and dashes only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 120 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Models the user added; each is described by `models/<id>.json` next to its `.gguf`.
/// A description whose ID is unsafe or doesn't match its file name is ignored.
pub fn custom(paths: &Paths) -> Vec<CatalogModel> {
    let Ok(entries) = std::fs::read_dir(paths.models()) else { return vec![] };
    let mut list: Vec<CatalogModel> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let m: CatalogModel = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            let stem = e.path().file_stem()?.to_string_lossy().to_string();
            (m.custom && valid_id(&m.id) && m.id == stem).then_some(m)
        })
        .collect();
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

/// Built-in models followed by the user's own.
pub fn all(paths: &Paths) -> Vec<CatalogModel> {
    let mut list = catalog();
    list.extend(custom(paths));
    list
}

pub fn find(paths: &Paths, id: &str) -> Option<CatalogModel> {
    all(paths).into_iter().find(|m| m.id == id)
}

fn sidecar(paths: &Paths, id: &str) -> PathBuf {
    paths.models().join(format!("{id}.json"))
}

pub fn save_custom(paths: &Paths, m: &CatalogModel) -> Result<()> {
    std::fs::create_dir_all(paths.models())?;
    crate::paths::write_atomic(&sidecar(paths, &m.id), serde_json::to_string_pretty(m)?.as_bytes())
}

/// How demanding a model is for this PC. Locruss recommends the best-quality model with a low or
/// medium demand, so a capable PC gets a capable model; "high" still works, but uses most of the
/// memory or is slower; "too big" would not run well.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum Fit {
    Low,
    Medium,
    High,
    TooBig,
}

impl Fit {
    /// Runs well on this PC: what recommendations choose from first.
    pub fn comfortable(self) -> bool {
        self <= Fit::Medium
    }
}

/// Speed on the processor: large models that use all their weights for every word are slow there
/// (mixture-of-experts models only use a few experts per word, so they stay usable).
fn processor_speed(need_gb: f64, splits_well: bool) -> Fit {
    match (splits_well, need_gb) {
        (false, n) if n > 16.0 => Fit::TooBig,
        (false, n) if n > 9.0 => Fit::High,
        _ => Fit::Low,
    }
}

/// The share of the PC's memory up to which a model is medium / high demand when it runs on the
/// processor. Beyond the second it is too big (the same limits as before the demand ratings).
const ON_PROCESSOR: [f64; 2] = [0.6, 0.8];
/// The same for a built-in GPU, which can use about half of the PC's memory comfortably.
const BUILT_IN: [f64; 2] = [0.5, 0.7];

/// How much of the PC's normal memory a model takes when all of it is there.
fn by_ram(need_gb: f64, ram: f64, [medium, high]: [f64; 2]) -> Fit {
    if need_gb <= ram * 0.35 {
        Fit::Low
    } else if need_gb <= ram * medium {
        Fit::Medium
    } else if need_gb <= ram * high {
        Fit::High
    } else {
        Fit::TooBig
    }
}

/// The memory of a graphics card with its own memory that the build in use can run on.
fn card_gb(hw: &Hardware, build: Option<&Build>) -> Option<f64> {
    build.filter(|b| b.uses_gpu).and_then(|_| hw.best_gpu()).filter(|g| !g.integrated).map(|g| g.vram_gb)
}

/// Whether the build in use runs on a graphics card with its own memory.
pub fn has_card(hw: &Hardware, build: Option<&Build>) -> bool {
    card_gb(hw, build).is_some()
}

/// Whether something that needs `need_gb` fits entirely in that card's memory.
pub fn card_holds(need_gb: f64, hw: &Hardware, build: Option<&Build>) -> bool {
    card_gb(hw, build).is_some_and(|vram| need_gb <= vram * 0.95)
}

/// Memory only, without judging speed: how much of this PC's memory `need_gb` takes. Used for
/// context sizes, where the model is already chosen and only the memory changes.
pub fn memory_fit(need_gb: f64, hw: &Hardware, build: Option<&Build>) -> Fit {
    let vram = match build.filter(|b| b.uses_gpu).and_then(|_| hw.best_gpu()) {
        Some(g) if !g.integrated => g.vram_gb,
        Some(_) => return by_ram(need_gb, hw.ram_gb, BUILT_IN),
        None => return by_ram(need_gb, hw.ram_gb, ON_PROCESSOR),
    };
    let whole_in_ram = by_ram(need_gb, hw.ram_gb, ON_PROCESSOR);
    let in_ram = need_gb - vram * 0.95;
    let with_card = if need_gb <= vram * 0.8 {
        Fit::Low
    } else if in_ram <= hw.ram_gb * 0.4 {
        Fit::Medium
    } else if in_ram <= hw.ram_gb * 0.5 {
        Fit::High
    } else {
        Fit::TooBig
    };
    with_card.min(whole_in_ram)
}

/// Everything on the processor, where big models are slow.
fn on_processor(need_gb: f64, ram: f64, splits_well: bool) -> (Fit, String) {
    let by_memory = by_ram(need_gb, ram, ON_PROCESSOR);
    let by_speed = processor_speed(need_gb, splits_well);
    match by_memory.max(by_speed) {
        Fit::Low => (Fit::Low, format!("Runs on the processor ({ram} GB RAM)")),
        Fit::Medium => (Fit::Medium, "Runs on the processor, using a good part of the memory".into()),
        Fit::High => (Fit::High, "Works on the processor, but slowly or with most of the memory".into()),
        Fit::TooBig if by_speed == Fit::TooBig && by_memory != Fit::TooBig => (Fit::TooBig, "Would be very slow on the processor".into()),
        Fit::TooBig => (Fit::TooBig, "Too big for this PC's memory".into()),
    }
}

/// How demanding a model that needs `need_gb` is on this PC, with the engine build in use.
/// `splits_well`: the model stays fast when part of it is kept in normal memory instead of the
/// graphics card's own memory (mixture-of-experts text models; image models, which the engine
/// moves to the graphics card piece by piece).
pub fn fit(need_gb: f64, hw: &Hardware, build: Option<&Build>, splits_well: bool) -> (Fit, String) {
    let ram = hw.ram_gb;
    let gpu = build.filter(|b| b.uses_gpu).and_then(|_| hw.best_gpu());
    match gpu {
        // A graphics card with its own memory: best inside it; what doesn't fit goes to normal memory.
        Some(g) if !g.integrated => {
            let vram = g.vram_gb;
            let on_card = vram * 0.95;
            // The part on the card only helps, so a PC with a graphics card is never rated worse than
            // the same PC without one (`alone`).
            let alone = on_processor(need_gb, ram, splits_well).0;
            if need_gb <= vram * 0.8 || (need_gb <= on_card && alone == Fit::Low) {
                return (Fit::Low, format!("Runs on the graphics card ({vram} GB)"));
            }
            if need_gb <= on_card {
                return (Fit::Medium, format!("Uses most of the graphics card's {vram} GB"));
            }
            let in_ram = need_gb - on_card;
            let shared: (Fit, String) = if in_ram > ram * 0.5 {
                (Fit::TooBig, "Too big for this PC's memory".into())
            } else if splits_well {
                if in_ram <= ram * 0.4 {
                    (Fit::Medium, "Partly on the graphics card, partly in RAM: runs well".into())
                } else {
                    (Fit::High, "Partly on the graphics card, partly in RAM: works, uses a lot of memory".into())
                }
            } else {
                // An ordinary text model shared with the processor: its speed is judged like on the
                // processor, less harshly when most of it is on the card.
                let mostly_on_card = on_card / need_gb >= 0.75;
                match processor_speed(need_gb, false) {
                    Fit::TooBig if !mostly_on_card => (Fit::TooBig, "Mostly in RAM on this PC: it would be very slow".into()),
                    Fit::Low if in_ram <= ram * 0.4 => {
                        (Fit::Medium, "Partly on the graphics card, partly on the processor: fine for a model this size".into())
                    }
                    _ if mostly_on_card => (Fit::High, "Mostly on the graphics card, the rest in RAM: works, but slower".into()),
                    _ => (Fit::High, "Shared between the graphics card and the processor: works, but slowly".into()),
                }
            };
            match alone {
                alone if alone >= shared.0 => shared,
                Fit::Low => (Fit::Low, "Shared between the graphics card and RAM: light for this PC".into()),
                Fit::Medium => (Fit::Medium, "Shared between the graphics card and RAM, using a good part of the memory".into()),
                alone => (alone, "Shared between the graphics card and RAM: works, but slowly or with most of the memory".into()),
            }
        }
        // A built-in GPU shares the PC's memory (it can use about half of it comfortably).
        Some(_) => match by_ram(need_gb, ram, BUILT_IN) {
            Fit::Low => (Fit::Low, format!("Runs comfortably in the memory the built-in GPU uses ({ram} GB PC)")),
            Fit::Medium => (Fit::Medium, "Uses a good part of this PC's memory".into()),
            Fit::High => (Fit::High, "Uses most of this PC's memory: close other programs".into()),
            Fit::TooBig => (Fit::TooBig, "Too big for this PC's memory".into()),
        },
        // No usable GPU: everything runs on the processor, where big models are slow.
        None => on_processor(need_gb, ram, splits_well),
    }
}

/// What a model is used for (model roles): each role has its own model and recommendation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Chat,
    Coding,
    Vision,
}

/// The best-scoring built-in model for a role that fits comfortably.
pub fn recommend(role: Role, hw: &Hardware, build: Option<&Build>) -> Option<String> {
    let gpu = build.is_some_and(|b| b.uses_gpu) && hw.best_gpu().is_some();
    let scored = catalog().into_iter().filter_map(|m| {
        let pair = match role {
            Role::Chat => [m.gpu_score, m.cpu_score],
            Role::Coding => m.coding_score.unwrap_or_default(),
            Role::Vision => m.vision_score.unwrap_or_default(),
        };
        let score = if gpu { pair[0] } else { pair[1] };
        (score > 0).then(|| (score, fit(m.need_gb, hw, build, m.moe).0, m.id))
    });
    best_quality(scored)
}

/// The best installed model for a role on this PC, by the same rule as the recommendation. Used when
/// the user chose none for the role: a coding chat is answered by a coding model when one is there.
pub fn best_installed(paths: &Paths, role: Role, hw: &Hardware, build: Option<&Build>) -> Option<String> {
    let gpu = build.is_some_and(|b| b.uses_gpu) && hw.best_gpu().is_some();
    let scored = all(paths).into_iter().filter_map(|m| {
        let pair = match role {
            Role::Chat => [m.gpu_score, m.cpu_score],
            Role::Coding => m.coding_score.unwrap_or_default(),
            Role::Vision => m.vision_score.unwrap_or_default(),
        };
        let score = if gpu { pair[0] } else { pair[1] };
        (score > 0 && is_installed(paths, &m.id)).then(|| (score, fit(m.need_gb, hw, build, m.moe).0, m.id))
    });
    best_quality(scored)
}

/// The best-quality choice among those that run well (low or medium demand); if none does, the best
/// one that still works (high demand). Never one that is too big.
pub fn best_quality<T>(choices: impl Iterator<Item = (u32, Fit, T)>) -> Option<T> {
    let all: Vec<_> = choices.filter(|(_, f, _)| *f != Fit::TooBig).collect();
    let comfortable = all.iter().any(|(_, f, _)| f.comfortable());
    all.into_iter()
        .filter(|(_, f, _)| !comfortable || f.comfortable())
        .max_by_key(|(score, _, _)| *score)
        .map(|(_, _, t)| t)
}

pub fn file_path(paths: &Paths, id: &str) -> PathBuf {
    paths.models().join(format!("{id}.gguf"))
}

pub fn is_installed(paths: &Paths, id: &str) -> bool {
    file_path(paths, id).exists()
}

/// Where the model's vision add-on is kept (IDs contain no dots, so this never clashes with a model).
pub fn mmproj_path(paths: &Paths, id: &str) -> PathBuf {
    paths.models().join(format!("{id}.mmproj.gguf"))
}

/// The model can see images on this PC: it has a vision add-on and it is downloaded.
pub fn has_vision(paths: &Paths, m: &CatalogModel) -> bool {
    m.mmproj.is_some() && mmproj_path(paths, &m.id).exists()
}

/// Files to check with "Verify": the model and, when downloaded, its vision add-on, with their
/// pinned fingerprints.
pub fn pinned_files(paths: &Paths, m: &CatalogModel) -> Vec<(PathBuf, Option<String>)> {
    let mut v = vec![(file_path(paths, &m.id), m.sha256.clone())];
    if let Some(p) = &m.mmproj {
        let path = mmproj_path(paths, &m.id);
        if path.exists() {
            v.push((path, Some(p.sha256.clone())));
        }
    }
    v
}

/// Bytes already downloaded of an unfinished download (it resumes from there).
pub fn partial_bytes(paths: &Paths, id: &str) -> u64 {
    let one = std::fs::metadata(paths.models().join(format!("{id}.gguf.part"))).map(|m| m.len()).unwrap_or(0);
    // A model that comes in parts: what is already in its parts folder.
    let parts: u64 = std::fs::read_dir(parts_dir(paths, id))
        .map(|d| d.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
        .unwrap_or(0);
    one.max(parts)
}

/// Where the parts of a split model are kept while it is downloaded (removed once joined).
fn parts_dir(paths: &Paths, id: &str) -> PathBuf {
    paths.models().join(format!("{id}.parts"))
}

/// Deletes the model's file (and, for a model the user added, its description, so it leaves the list).
pub fn delete(paths: &Paths, id: &str) -> Result<()> {
    let extra = [mmproj_path(paths, id), paths.models().join(format!("{id}.mmproj.gguf.part"))];
    for p in [file_path(paths, id), paths.models().join(format!("{id}.gguf.part")), sidecar(paths, id)].into_iter().chain(extra) {
        if p.exists() {
            std::fs::remove_file(&p).with_context(|| format!("cannot delete {}", p.display()))?;
        }
    }
    let parts = parts_dir(paths, id);
    // A real folder only (never following a link).
    if std::fs::symlink_metadata(&parts).is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(&parts).with_context(|| format!("cannot delete {}", parts.display()))?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct RepoFile {
    #[serde(rename = "type")]
    pub kind: String,
    pub path: String,
    #[serde(default)]
    pub size: u64,
    /// Large files are stored with Git LFS; `lfs.oid` is the file's SHA-256.
    #[serde(default)]
    pub lfs: Option<Lfs>,
}

#[derive(Deserialize)]
pub(crate) struct Lfs {
    pub oid: String,
    #[serde(default)]
    pub size: u64,
}

impl RepoFile {
    pub fn sha256(&self) -> Option<String> {
        self.lfs.as_ref().map(|l| l.oid.clone()).filter(|h| h.len() == 64)
    }
    pub fn bytes(&self) -> u64 {
        self.lfs.as_ref().map(|l| l.size).filter(|s| *s > 0).unwrap_or(self.size)
    }
}

/// Finds the .gguf file for this model's quantization in its Hugging Face repository.
/// Returns its download URL and the SHA-256 Hugging Face publishes for it.
async fn resolve_url(http: &reqwest::Client, m: &CatalogModel) -> Result<(String, Option<String>)> {
    let files: Vec<RepoFile> = http
        .get(format!("https://huggingface.co/api/models/{}/tree/main", m.repo))
        .send()
        .await
        .context("cannot reach Hugging Face")?
        .error_for_status()
        .with_context(|| format!("Hugging Face repository {} not found", m.repo))?
        .json()
        .await?;
    let ggufs: Vec<&RepoFile> = files
        .iter()
        .filter(|f| f.kind == "file")
        .filter(|f| {
            let p = f.path.to_lowercase();
            p.ends_with(".gguf") && !p.starts_with("mmproj")
        })
        .collect();
    let chosen = match &m.quant {
        Some(q) => {
            let q = q.to_lowercase();
            ggufs.iter().find(|f| {
                let p = f.path.to_lowercase();
                p.ends_with(&format!("-{q}.gguf")) || p.ends_with(&format!(".{q}.gguf"))
            })
        }
        None if ggufs.len() == 1 => ggufs.first(),
        None => None,
    }
    .ok_or_else(|| anyhow!("no matching .gguf file in {}", m.repo))?;
    Ok((format!("https://huggingface.co/{}/resolve/main/{}", m.repo, chosen.path), chosen.sha256()))
}

pub async fn download(
    app: &AppHandle,
    http: &reqwest::Client,
    paths: &Paths,
    id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let m = find(paths, id).ok_or_else(|| anyhow!("unknown model '{id}'"))?;
    // A model imported from a file on this PC has no place to download from: nothing is requested.
    if m.repo.is_empty() {
        bail!("This model was added from a file on this PC and can't be downloaded. Remove it and import the file again.");
    }
    let task = format!("model:{id}");
    // Already downloaded (e.g. only the vision add-on is missing): keep it.
    if !is_installed(paths, id) {
        if m.parts.is_empty() {
            download_model_file(app, http, paths, &m, &task, cancel.clone()).await?;
        } else {
            download_parts(app, http, paths, &m, &task, cancel.clone()).await?;
        }
    }
    if let Some(p) = &m.mmproj {
        let dest = mmproj_path(paths, id);
        if !dest.exists() {
            let rev = pinned_revision(&m).ok_or_else(|| anyhow!("the vision add-on is not pinned to a version"))?;
            let url = format!("https://huggingface.co/{}/resolve/{rev}/{}", m.repo, p.file);
            download::download(app, http, &url, &dest, &task, "Downloading image support", Some(&p.sha256), cancel).await?;
            let mut magic = [0u8; 4];
            let ok = std::fs::File::open(&dest).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic)).is_ok();
            if !ok || &magic != b"GGUF" {
                let _ = std::fs::remove_file(&dest);
                bail!("the downloaded vision add-on is not a usable file; it was deleted");
            }
        }
    }
    Ok(())
}

/// The repository version a model is pinned to, if it is a valid commit id.
fn pinned_revision(m: &CatalogModel) -> Option<&str> {
    m.revision.as_deref().filter(|r| r.len() == 40 && r.chars().all(|c| c.is_ascii_hexdigit()))
}

async fn download_model_file(
    app: &AppHandle,
    http: &reqwest::Client,
    paths: &Paths,
    m: &CatalogModel,
    task: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let id = m.id.as_str();
    download::emit(app, task, "Finding the file", 0, 0);
    let (url, sha256) = match &m.file {
        // Pinned: the exact file, version and fingerprint are in the catalog (built-in models) or
        // were recorded when the user added the model.
        Some(f) => {
            let rev = pinned_revision(m).unwrap_or("main");
            (format!("https://huggingface.co/{}/resolve/{rev}/{}", m.repo, f), m.sha256.clone())
        }
        None => resolve_url(http, m).await?,
    };
    // Never use a file that can't be verified.
    let sha256 = sha256.ok_or_else(|| {
        anyhow!("Hugging Face publishes no fingerprint for this file, so it can't be verified; it was not downloaded")
    })?;
    let dest = file_path(paths, id);
    download::download(app, http, &url, &dest, task, "Downloading", Some(&sha256), cancel).await?;

    // Make sure it really is a model file the engine can read (not, say, an error page).
    let check = dest.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || crate::gguf::read(&check)).await? {
        let _ = std::fs::remove_file(&dest);
        return Err(anyhow!("the downloaded file is not a usable model ({e:#}); it was deleted"));
    }
    Ok(())
}

/// A model published in several files: each part is downloaded from the pinned version and checked
/// against its fingerprint, then the parts are joined into the one file Locruss uses. The parts are
/// kept under names Locruss chooses (not the repository's), in the model's own parts folder, and
/// removed once joined; an interrupted download resumes part by part.
async fn download_parts(
    app: &AppHandle,
    http: &reqwest::Client,
    paths: &Paths,
    m: &CatalogModel,
    task: &str,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let id = m.id.as_str();
    let rev = pinned_revision(m).ok_or_else(|| anyhow!("this model is not pinned to a version, so its parts can't be verified"))?;
    let n = m.parts.len();
    if !(2..=200).contains(&n) || m.parts.iter().any(|p| p.sha256.len() != 64) {
        bail!("this model's list of parts is not usable; remove it and add it again from its link");
    }
    let dir = parts_dir(paths, id);
    if crate::paths::is_link(&dir) {
        bail!("the parts folder is a link");
    }
    std::fs::create_dir_all(&dir)?;
    let name = |i: usize| dir.join(format!("part-{:05}-of-{n:05}.gguf", i + 1));
    for (i, p) in m.parts.iter().enumerate() {
        let dest = name(i);
        if dest.exists() {
            // Kept from an earlier attempt: checked again, since it has been lying on the disk since.
            let stage = format!("Checking part {} of {n}", i + 1);
            if download::hash_file(app, &dest, task, &stage, cancel.clone()).await?.eq_ignore_ascii_case(&p.sha256) {
                continue;
            }
            std::fs::remove_file(&dest)?;
        }
        let url = format!("https://huggingface.co/{}/resolve/{rev}/{}", m.repo, p.file);
        download::download(app, http, &url, &dest, task, &format!("Downloading part {} of {n}", i + 1), Some(&p.sha256), cancel.clone()).await?;
    }
    let total = m.parts.iter().fold(0u64, |a, p| a.saturating_add(p.bytes));
    let joined = paths.models().join(format!("{id}.gguf.part"));
    let _ = std::fs::remove_file(&joined);
    // Each part is removed once it is in the joined file, so the most that is needed beside what
    // is already downloaded is room for the largest part.
    let largest = m.parts.iter().map(|p| p.bytes).max().unwrap_or(0);
    if let Some(free) = download::free_space(&paths.models()) {
        if free < largest.saturating_add(1 << 30) {
            bail!(
                "Not enough free disk space to join the parts: about {:.1} GB is needed and {:.1} GB is free. \
                 The downloaded parts are kept: free some space and press Download again.",
                largest.saturating_add(1 << 30) as f64 / (1u64 << 30) as f64,
                free as f64 / (1u64 << 30) as f64
            );
        }
    }
    // With room for both, the parts are kept until the joined file is whole (a cancel or a
    // failure then costs no download); otherwise each part is deleted once it is in the joined file.
    let as_it_goes = download::free_space(&paths.models()).is_some_and(|free| free < total.saturating_add(1 << 30));
    let result: Result<String> = async {
        crate::import::join(app, (0..n).map(name).collect(), &joined, total, as_it_goes, task, cancel.clone()).await?;
        let check = joined.clone();
        tokio::task::spawn_blocking(move || crate::gguf::read(&check))
            .await?
            .map_err(|e| anyhow!("the joined file is not a usable model ({e:#})"))?;
        // The joined file's own fingerprint, so "Verify" works on it later.
        download::hash_file(app, &joined, task, "Verifying", cancel.clone()).await
    }
    .await;
    let sha = match result {
        Ok(sha) => sha,
        Err(e) => {
            let _ = std::fs::remove_file(&joined);
            return Err(e);
        }
    };
    let mut done = m.clone();
    done.sha256 = Some(sha);
    save_custom(paths, &done)?;
    std::fs::rename(&joined, file_path(paths, id))?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{Gpu, Vendor};

    fn pc(ram: f64, vram: Option<f64>) -> Hardware {
        let gpus = vram.map(|v| Gpu { name: "g".into(), vendor: Vendor::Nvidia, vram_gb: v, integrated: false });
        Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: ram, avx2: true, gpus: gpus.into_iter().collect() }
    }

    /// The rules every rating must follow, checked over many PCs and model sizes (instead of a few
    /// examples): this is what keeps a change to the rating rules from contradicting itself.
    #[test]
    fn ratings_never_contradict_themselves() {
        let gpu = crate::engine::find("llama-vulkan");
        let cpu = crate::engine::find("llama-cpu");
        let rams = [0.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 128.0];
        let cards = [0.0, 2.0, 4.0, 6.0, 8.0, 11.0, 12.0, 16.0, 24.0, 32.0, 48.0];
        let needs: Vec<f64> = (1..=140).map(|n| n as f64 * 0.5).collect();
        let built_in = |ram: f64| {
            let mut hw = pc(ram, Some(0.5));
            hw.gpus[0].integrated = true;
            hw
        };
        for &ram in &rams {
            // Every kind of PC with this much memory: (hardware, engine build).
            let mut pcs = vec![(pc(ram, None), cpu), (built_in(ram), gpu)];
            pcs.extend(cards.iter().map(|&v| (pc(ram, Some(v)), gpu)));
            for (i, (hw, build)) in pcs.iter().enumerate() {
                for moe in [false, true] {
                    let mut last = (Fit::Low, Fit::Low);
                    for &need in &needs {
                        let f = fit(need, hw, *build, moe).0;
                        let m = memory_fit(need, hw, *build);
                        let at = format!("{need} GB, {ram} GB RAM, PC {i}, moe {moe}");
                        // A bigger model is never rated better.
                        assert!(f >= last.0 && m >= last.1, "bigger rated better: {at}");
                        last = (f, m);
                        // Speed can only make a rating worse than memory alone.
                        assert!(f >= m, "rating better than its memory: {at}");
                        // A mixture-of-experts model is never rated worse than an ordinary one of the same size.
                        assert!(fit(need, hw, *build, true).0 <= fit(need, hw, *build, false).0, "moe worse: {at}");
                        // A graphics card with its own memory never makes the rating worse than no card...
                        if i >= 2 {
                            assert!(f <= fit(need, &pcs[0].0, cpu, moe).0, "card worse than none: {at}");
                            assert!(m <= memory_fit(need, &pcs[0].0, cpu), "card worse than none (memory): {at}");
                        }
                        // ...and a bigger card never makes it worse than a smaller one.
                        if i >= 3 {
                            assert!(f <= fit(need, &pcs[i - 1].0, gpu, moe).0, "bigger card worse: {at}");
                            assert!(m <= memory_fit(need, &pcs[i - 1].0, gpu), "bigger card worse (memory): {at}");
                        }
                    }
                }
            }
        }
        // More memory in the PC never makes a rating worse.
        for pair in rams.windows(2) {
            for &need in &needs {
                for moe in [false, true] {
                    for v in cards.iter().map(|&v| Some(v)).chain([None]) {
                        let build = if v.is_some() { gpu } else { cpu };
                        let (less, more) = (pc(pair[0], v), pc(pair[1], v));
                        assert!(fit(need, &more, build, moe).0 <= fit(need, &less, build, moe).0, "{need} GB, {pair:?}, {v:?}");
                        assert!(memory_fit(need, &more, build) <= memory_fit(need, &less, build), "{need} GB, {pair:?}, {v:?}");
                    }
                    let (less, more) = (built_in(pair[0]), built_in(pair[1]));
                    assert!(fit(need, &more, gpu, moe).0 <= fit(need, &less, gpu, moe).0, "{need} GB, built-in, {pair:?}");
                }
            }
        }
        // What is recommended is never "too big", on any of these PCs.
        for &ram in &rams[1..] {
            for v in cards.iter().map(|&v| Some(v)).chain([None]) {
                let (hw, build) = (pc(ram, v), if v.is_some() { gpu } else { cpu });
                for role in [Role::Chat, Role::Coding, Role::Vision] {
                    if let Some(id) = recommend(role, &hw, build) {
                        let m = catalog().into_iter().find(|m| m.id == id).unwrap();
                        assert_ne!(fit(m.need_gb, &hw, build, m.moe).0, Fit::TooBig, "{id} on {ram} GB, {v:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn built_in_model_ids_are_valid() {
        // An ID that isn't valid is refused everywhere (download, select, roles).
        for m in catalog() {
            assert!(valid_id(&m.id), "{}", m.id);
        }
    }

    #[test]
    fn demand_on_a_graphics_card() {
        let gpu = crate::engine::find("llama-vulkan");
        // 12 GB card, 32 GB RAM (e.g. RTX 4070 Super).
        let hw = pc(32.0, Some(12.0));
        assert_eq!(fit(7.0, &hw, gpu, false).0, Fit::Low);
        assert_eq!(fit(11.0, &hw, gpu, false).0, Fit::Medium);
        // An ordinary model a little too big for the card: works, slower.
        assert_eq!(fit(14.0, &hw, gpu, false).0, Fit::High);
        // An ordinary model mostly outside the card: very slow.
        assert_eq!(fit(17.0, &hw, gpu, false).0, Fit::TooBig);
        // A mixture-of-experts model split between the card and RAM still runs well.
        assert_eq!(fit(21.0, &hw, gpu, true).0, Fit::Medium);
        // Nothing may need more normal memory than the PC can spare.
        assert_eq!(fit(40.0, &hw, gpu, true).0, Fit::TooBig);
    }

    #[test]
    fn a_small_graphics_card_is_never_worse_than_none() {
        let gpu = crate::engine::find("llama-vulkan");
        let cpu = crate::engine::find("llama-cpu");
        for need in [3.0, 3.5, 4.0, 7.0, 10.0, 11.0, 14.0] {
            let with_card = fit(need, &pc(16.0, Some(4.0)), gpu, false).0;
            let without = fit(need, &pc(16.0, None), cpu, false).0;
            assert!(with_card <= without, "{need} GB: {with_card:?} with a card, {without:?} without");
            assert!(memory_fit(need, &pc(16.0, Some(4.0)), gpu) <= memory_fit(need, &pc(16.0, None), cpu), "{need} GB memory");
        }
        // Also for mixture-of-experts models (2 GB card, 24 GB RAM, 14 GB model).
        assert!(fit(14.0, &pc(24.0, Some(2.0)), gpu, true).0 <= fit(14.0, &pc(24.0, None), cpu, true).0);
        assert_eq!(fit(4.0, &pc(16.0, Some(4.0)), gpu, false).0, Fit::Low);
        assert_eq!(fit(7.0, &pc(16.0, Some(4.0)), gpu, false).0, Fit::Medium);
        // More card memory never gives a worse rating either (a 21 GB mixture-of-experts model, 64 GB RAM).
        let by_card: Vec<Fit> = [None, Some(4.0), Some(12.0), Some(24.0), Some(32.0)]
            .into_iter()
            .map(|v| fit(21.0, &pc(64.0, v), if v.is_some() { gpu } else { cpu }, true).0)
            .collect();
        assert!(by_card.windows(2).all(|w| w[1] <= w[0]), "{by_card:?}");
    }

    #[test]
    fn what_ran_before_the_demand_ratings_is_not_called_too_big() {
        // A 21 GB model on a 32 GB PC without a graphics card of its own starts and runs: high demand,
        // not "too big" (the limits are those of 0.1.1: 80% of the memory on the processor, 70% on a
        // built-in GPU).
        let cpu = crate::engine::find("llama-cpu");
        let gpu = crate::engine::find("llama-vulkan");
        assert_eq!(fit(21.0, &pc(32.0, None), cpu, true).0, Fit::High);
        let mut built_in = pc(32.0, Some(0.5));
        built_in.gpus[0].integrated = true;
        assert_eq!(fit(21.0, &built_in, gpu, true).0, Fit::High);
        assert_eq!(memory_fit(21.0, &built_in, gpu), Fit::High);
        assert_eq!(memory_fit(26.0, &pc(32.0, None), cpu), Fit::TooBig);
    }

    #[test]
    fn recommends_quality_the_pc_runs_well() {
        let gpu = crate::engine::find("llama-vulkan");
        let cpu = crate::engine::find("llama-cpu");
        // A capable PC gets a capable model, never one that is too big.
        assert_eq!(recommend(Role::Chat, &pc(32.0, Some(12.0)), gpu).as_deref(), Some("qwen3-30b-a3b"));
        assert_eq!(recommend(Role::Chat, &pc(16.0, None), cpu).as_deref(), Some("qwen3-8b"));
        assert_eq!(recommend(Role::Chat, &pc(8.0, None), cpu).as_deref(), Some("qwen3-4b"));
        // Comfortable choices win over a better-scoring one that is only "high demand".
        let picks = [(9, Fit::High, "big"), (5, Fit::Medium, "mid"), (3, Fit::Low, "small"), (10, Fit::TooBig, "huge")];
        assert_eq!(best_quality(picks.into_iter()), Some("mid"));
        // With nothing comfortable, the best that still works; never one that is too big.
        assert_eq!(best_quality([(9, Fit::High, "big"), (10, Fit::TooBig, "huge")].into_iter()), Some("big"));
        assert_eq!(best_quality([(10, Fit::TooBig, "huge")].into_iter()), None);
    }
}
