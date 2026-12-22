//! AI engine builds: which ones exist, which one fits this PC, and installing them.
//!
//! Two engines, each compiled for different backends (CPU, Vulkan, CUDA, ...):
//! - llama.cpp (`llama-server.exe`) runs the chat models;
//! - stable-diffusion.cpp (`sd-cli.exe`) creates images (phase 3).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::download::{self, emit};
use crate::hardware::{Hardware, Vendor};
use crate::paths::{write_atomic, Paths};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Build {
    pub id: &'static str,
    pub engine: &'static str,
    /// What it is for: chat models or creating images.
    pub kind: Kind,
    pub label: &'static str,
    pub backend: &'static str,
    pub uses_gpu: bool,
    pub description: &'static str,
    /// Less tested; never recommended automatically.
    pub experimental: bool,
    /// GitHub repository the releases come from.
    #[serde(skip)]
    repo: &'static str,
    /// The program Locruss runs.
    #[serde(skip)]
    exe: &'static str,
    #[serde(skip)]
    asset: &'static str,
    #[serde(skip)]
    extra_asset: Option<&'static str>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Chat,
    Image,
    /// Dictation: speech to text.
    Speech,
}

const LLAMA: &str = "ggml-org/llama.cpp";
const SD: &str = "leejet/stable-diffusion.cpp";
const WHISPER: &str = "ggml-org/whisper.cpp";

/// Regexes match release asset names such as `llama-b12977-bin-win-vulkan-x64.zip` or
/// `sd-master-825c96f-bin-win-vulkan-x64.zip`.
pub const BUILDS: &[Build] = &[
    Build {
        id: "llama-cuda12", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "NVIDIA (CUDA 12)", backend: "cuda",
        uses_gpu: true, experimental: false,
        description: "Fastest on NVIDIA graphics cards. Works with most NVIDIA drivers.",
        asset: r"^llama-b\d+-bin-win-cuda-12[\d.]*-x64\.zip$",
        extra_asset: Some(r"^cudart-llama-bin-win-cuda-12[\d.]*-x64\.zip$"),
    },
    Build {
        id: "llama-cuda13", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "NVIDIA (CUDA 13)", backend: "cuda",
        uses_gpu: true, experimental: false,
        description: "For recent NVIDIA cards with an up-to-date driver.",
        asset: r"^llama-b\d+-bin-win-cuda-13[\d.]*-x64\.zip$",
        extra_asset: Some(r"^cudart-llama-bin-win-cuda-13[\d.]*-x64\.zip$"),
    },
    Build {
        id: "llama-vulkan", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "Any GPU (Vulkan)", backend: "vulkan",
        uses_gpu: true, experimental: false,
        description: "Works on AMD, Intel and NVIDIA graphics, including built-in (integrated) GPUs.",
        asset: r"^llama-b\d+-bin-win-vulkan-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "llama-cpu", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "CPU only", backend: "cpu",
        uses_gpu: false, experimental: false,
        description: "Runs on any PC. Slower, but always works.",
        asset: r"^llama-b\d+-bin-win-cpu-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "llama-rocm", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "AMD (ROCm)", backend: "rocm",
        uses_gpu: true, experimental: true,
        description: "AMD's own GPU platform. Can be faster than Vulkan on supported Radeon cards.",
        asset: r"^llama-b\d+-bin-win-rocm-[\d.]+-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "llama-sycl", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "Intel GPU (SYCL)", backend: "sycl",
        uses_gpu: true, experimental: true,
        description: "Intel's GPU platform for Arc graphics.",
        asset: r"^llama-b\d+-bin-win-sycl-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "llama-openvino", engine: "llama.cpp", kind: Kind::Chat, repo: LLAMA, exe: "llama-server.exe", label: "Intel (OpenVINO)", backend: "openvino",
        uses_gpu: true, experimental: true,
        description: "Intel's AI toolkit for Intel CPUs, GPUs and NPUs.",
        asset: r"^llama-b\d+-bin-win-openvino-[\d.]+-x64\.zip$",
        extra_asset: None,
    },
    // Image engines (stable-diffusion.cpp). Their ids map to the chat builds' ids ("llama-x" → "sd-x")
    // for recommendations.
    Build {
        id: "sd-cuda12", engine: "stable-diffusion.cpp", kind: Kind::Image, repo: SD, exe: "sd-cli.exe",
        label: "NVIDIA (CUDA 12)", backend: "cuda", uses_gpu: true, experimental: false,
        description: "Fastest on NVIDIA graphics cards.",
        asset: r"^sd-master-[0-9a-f]+-bin-win-cuda12-x64\.zip$",
        extra_asset: Some(r"^cudart-sd-bin-win-cu12-x64\.zip$"),
    },
    Build {
        id: "sd-vulkan", engine: "stable-diffusion.cpp", kind: Kind::Image, repo: SD, exe: "sd-cli.exe",
        label: "Any GPU (Vulkan)", backend: "vulkan", uses_gpu: true, experimental: false,
        description: "Works on AMD, Intel and NVIDIA graphics, including built-in (integrated) GPUs.",
        asset: r"^sd-master-[0-9a-f]+-bin-win-vulkan-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "sd-cpu", engine: "stable-diffusion.cpp", kind: Kind::Image, repo: SD, exe: "sd-cli.exe",
        label: "CPU only", backend: "cpu", uses_gpu: false, experimental: false,
        description: "Runs on any PC, but creating an image can take several minutes.",
        asset: r"^sd-master-[0-9a-f]+-bin-win-cpu-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "sd-rocm", engine: "stable-diffusion.cpp", kind: Kind::Image, repo: SD, exe: "sd-cli.exe",
        label: "AMD (ROCm)", backend: "rocm", uses_gpu: true, experimental: true,
        description: "AMD's own GPU platform, for supported Radeon cards.",
        asset: r"^sd-master-[0-9a-f]+-bin-win-rocm-[\d.]+-x64\.zip$",
        extra_asset: None,
    },
    Build {
        id: "whisper-cpu", engine: "whisper.cpp", kind: Kind::Speech, repo: WHISPER, exe: "whisper-cli.exe", label: "Speech to text", backend: "cpu",
        uses_gpu: false, experimental: false,
        description: "Turns what you say into text (dictation). Runs on the processor, on any PC.",
        asset: r"^whisper-bin-x64\.zip$",
        extra_asset: None,
    },
];

pub fn find(id: &str) -> Option<&'static Build> {
    BUILDS.iter().find(|b| b.id == id)
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub build: String,
    pub reason: String,
    /// What to try, in order, if the recommended build does not work on this PC.
    pub fallbacks: Vec<String>,
}

/// The image engine for this PC: the same choice as for chat, with stable-diffusion.cpp's builds.
pub fn recommend_image(hw: &Hardware) -> Recommendation {
    let to_sd = |id: &str| id.replacen("llama-", "sd-", 1);
    let r = recommend(hw);
    Recommendation {
        build: to_sd(&r.build),
        reason: r.reason,
        fallbacks: r.fallbacks.iter().map(|f| to_sd(f)).filter(|f| find(f).is_some()).collect(),
    }
}

pub fn recommend(hw: &Hardware) -> Recommendation {
    let rec = |build: &str, reason: String, fallbacks: &[&str]| Recommendation {
        build: build.into(),
        reason,
        fallbacks: fallbacks.iter().map(|s| s.to_string()).collect(),
    };
    match hw.best_gpu() {
        Some(g) if g.vendor == Vendor::Nvidia => rec(
            "llama-cuda12",
            format!("{} ({} GB) detected: CUDA is the fastest option for NVIDIA.", g.name, g.vram_gb),
            &["llama-vulkan", "llama-cpu"],
        ),
        Some(g) if !g.integrated => rec(
            "llama-vulkan",
            format!("{} ({} GB) detected: Vulkan uses it directly.", g.name, g.vram_gb),
            &["llama-cpu"],
        ),
        Some(g) if g.vendor == Vendor::Amd || g.name.to_lowercase().contains("arc") => rec(
            "llama-vulkan",
            format!(
                "{} is built into the processor and shares system memory; Vulkan lets it help the CPU.",
                g.name
            ),
            &["llama-cpu"],
        ),
        Some(g) => rec(
            "llama-cpu",
            format!("{} is a basic built-in GPU; the CPU build is usually faster.", g.name),
            &[],
        ),
        None => rec("llama-cpu", "No graphics card found: the CPU build runs everywhere.".into(), &[]),
    }
}

/// Saved next to an installed build.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub id: String,
    pub version: String,
    /// Folder containing `llama-server.exe`.
    pub bin_dir: PathBuf,
    pub installed_at: String,
    /// Devices the engine reported, e.g. "Vulkan0: Intel(R) Arc(TM) ... (16384 MiB)".
    pub devices: Vec<String>,
    /// Every file of the engine as it was installed (empty for engines installed before this
    /// existed): checked again before the engine is first run each time Locruss is open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileMark>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileMark {
    /// Path inside the engine's folder, with forward slashes.
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

fn sha256_of(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The files under `dir` (not `engine.json`, not links), as relative paths.
fn files_under(dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d)? {
            let p = e?.path();
            if crate::paths::is_link(&p) {
                bail!("{} is a link", p.display());
            }
            if p.is_dir() {
                todo.push(p);
            } else if p != dir.join("engine.json") {
                out.push(p.strip_prefix(dir)?.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn mark_files(dir: &Path) -> Result<Vec<FileMark>> {
    files_under(dir)?
        .into_iter()
        .map(|path| {
            let full = dir.join(&path);
            Ok(FileMark { bytes: fs::metadata(&full)?.len(), sha256: sha256_of(&full)?, path })
        })
        .collect()
}

/// Compares the engine's folder with what was recorded when it was installed: every recorded file
/// must be there unchanged, and no program or library may have been added.
fn unchanged(dir: &Path, files: &[FileMark]) -> Result<()> {
    let now = files_under(dir)?;
    for extra in now.iter().filter(|p| !files.iter().any(|f| f.path == **p)) {
        let lower = extra.to_lowercase();
        if [".exe", ".dll", ".bat", ".cmd", ".com", ".ps1"].iter().any(|x| lower.ends_with(x)) {
            bail!("{extra} was added after the engine was installed");
        }
    }
    for f in files {
        let full = dir.join(&f.path);
        let same = fs::metadata(&full).is_ok_and(|m| m.is_file() && m.len() == f.bytes) && sha256_of(&full).is_ok_and(|h| h == f.sha256);
        if !same {
            bail!("{} is missing or has changed since the engine was installed", f.path);
        }
    }
    Ok(())
}

/// Before an engine is run: its files must be as they were installed. Checked once for each engine
/// while Locruss is open (it reads every file, which takes a moment for the larger engines).
pub fn check_unchanged(paths: &Paths, info: &Installed) -> Result<()> {
    static CHECKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if info.files.is_empty() {
        // Installed by a version that kept no record: the files are recorded as they are now, the
        // first time the engine is used, and checked against that from the next time on.
        let dir = build_dir(paths, &info.id);
        let record = || -> Result<()> {
            let mut with_files = info.clone();
            with_files.files = mark_files(&dir).context("its files cannot be read")?;
            // Not being able to write the record is no reason to refuse the engine.
            let _ = serde_json::to_string_pretty(&with_files).map(|text| write_atomic(&dir.join("engine.json"), text.as_bytes()));
            Ok(())
        };
        let multi = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        // Once while Locruss is open, like the check below (if the record could not be written).
        let key = format!("{}|{}|unrecorded", dir.display(), info.installed_at);
        if CHECKED.lock().is_ok_and(|c| c.contains(&key)) {
            return Ok(());
        }
        if multi { tokio::task::block_in_place(record) } else { record() }?;
        if let Ok(mut c) = CHECKED.lock() {
            c.push(key);
        }
        return Ok(());
    }
    let key = format!("{}|{}|{}", build_dir(paths, &info.id).display(), info.installed_at, info.files.len());
    if CHECKED.lock().is_ok_and(|c| c.contains(&key)) {
        return Ok(());
    }
    let dir = build_dir(paths, &info.id);
    let check = || unchanged(&dir, &info.files);
    // Reading the files blocks: let the other tasks of the app go on meanwhile.
    let multi = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if multi { tokio::task::block_in_place(check) } else { check() }?;
    if let Ok(mut c) = CHECKED.lock() {
        c.push(key);
    }
    Ok(())
}

/// The newest version available for a build (asks GitHub).
pub async fn latest_version(http: &reqwest::Client, build: &Build) -> Result<String> {
    Ok(find_release(http, build).await?.0)
}

impl Installed {
    /// The program to run: `llama-server.exe` (chat) or `sd-cli.exe` (images).
    pub fn server_exe(&self) -> PathBuf {
        self.bin_dir.join(exe_name(&self.id))
    }
}

fn exe_name(id: &str) -> &'static str {
    find(id).map_or("llama-server.exe", |b| b.exe)
}

const SANDBOX_NOTE: &str = "sandbox.ok";

/// Whether this installed engine has already worked inside the Windows sandbox on this PC. From
/// then on it is never run outside it: whatever keeps the sandbox from being used later could be
/// the doing of a model file that took the sandboxed engine over. The note is kept in the engine's
/// own folder, which a sandboxed engine can read but not write; installing the engine again (or
/// updating it) starts afresh.
pub fn sandbox_proven(paths: &Paths, id: &str) -> bool {
    build_dir(paths, id).join(SANDBOX_NOTE).is_file()
}

pub fn note_sandbox_proven(paths: &Paths, id: &str) {
    let note = build_dir(paths, id).join(SANDBOX_NOTE);
    if !note.exists() {
        let _ = fs::write(note, b"This engine has run inside the Windows sandbox on this PC.\n");
    }
}

fn build_dir(paths: &Paths, id: &str) -> PathBuf {
    paths.engines().join(id)
}

pub fn installed(paths: &Paths, id: &str) -> Option<Installed> {
    let dir = build_dir(paths, id);
    let text = fs::read_to_string(dir.join("engine.json")).ok()?;
    let mut info: Installed = serde_json::from_str(&text).ok()?;
    info.id = id.to_string(); // the build is the folder's, whatever the file says
    // Always run the engine from inside its own folder; never trust a path stored in a file
    // (it could point anywhere, e.g. at an old location someone else could create).
    info.bin_dir = find_file(&dir, exe_name(id))?.parent()?.to_path_buf();
    Some(info)
}

pub fn remove(paths: &Paths, id: &str) -> Result<()> {
    let dir = build_dir(paths, id);
    if dir.exists() {
        fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// "sha256:<hex>", published by GitHub for each release file.
    #[serde(default)]
    digest: Option<String>,
}

impl Asset {
    fn sha256(&self) -> Option<&str> {
        self.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64)
    }
}

/// Finds the newest llama.cpp release that contains this build. (The "latest" release
/// on GitHub is not always a binary release, so recent releases are scanned.)
async fn find_release(http: &reqwest::Client, build: &Build) -> Result<(String, Vec<Asset>)> {
    let releases: Vec<Release> = http
        .get(format!("https://api.github.com/repos/{}/releases?per_page=10", build.repo))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("cannot reach GitHub to find the engine download")?
        .error_for_status()
        .context("GitHub refused the request (try again in a few minutes)")?
        .json()
        .await?;
    let main_re = Regex::new(build.asset)?;
    let extra_re = build.extra_asset.map(Regex::new).transpose()?;
    for rel in releases {
        let Some(main) = rel.assets.iter().position(|a| main_re.is_match(&a.name)) else { continue };
        let extra = match &extra_re {
            Some(re) => match rel.assets.iter().position(|a| re.is_match(&a.name)) {
                Some(i) => Some(i),
                None => continue,
            },
            None => None,
        };
        let picked = std::iter::once(main)
            .chain(extra)
            .map(|i| rel.assets[i].clone())
            .collect();
        return Ok((rel.tag_name, picked));
    }
    bail!("no recent {} release contains a '{}' build", build.engine, build.label)
}

/// Moves a folder, waiting for security software: it often holds freshly unpacked programs open
/// for a moment while it checks them, and Windows then refuses the move.
async fn move_dir(from: &Path, to: &Path, tries: u32) -> io::Result<()> {
    let mut moved = fs::rename(from, to);
    for _ in 0..tries {
        if moved.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        moved = fs::rename(from, to);
    }
    moved
}

/// Tests the unpacked build and puts it in place of the installed one, which is only deleted once
/// the new one is complete (it is moved aside first, and moved back if anything fails).
async fn place(app: &AppHandle, paths: &Paths, build: &Build, id: &str, task: &str, staging: &Path, version: String) -> Result<Installed> {
    let exe = find_file(staging, build.exe).ok_or_else(|| anyhow!("the download does not contain {}", build.exe))?;
    let rel_bin = exe.parent().unwrap().strip_prefix(staging)?.to_path_buf();

    emit(app, task, "Testing the engine", 0, 0);
    // The speech engine is never run outside the sandbox, not even for this test: its first use,
    // in the sandbox, is its test.
    let devices = if build.kind == Kind::Speech {
        Vec::new()
    } else {
        let exe = exe.clone();
        tokio::task::spawn_blocking(move || probe(&exe)).await?.context("the engine was downloaded but could not be run to test it")?
    };
    if build.uses_gpu && devices.is_empty() {
        bail!(
            "the {} engine runs, but found no usable GPU (the graphics driver may be missing or too old)",
            build.label
        );
    }

    // Everything that can fail is done on the unpacked copy; putting it in place is then one move.
    let final_dir = build_dir(paths, id);
    emit(app, task, "Recording the engine's files", 0, 0);
    let dir = staging.to_path_buf();
    let files = tokio::task::spawn_blocking(move || mark_files(&dir)).await??;
    let info = Installed { id: id.into(), version, bin_dir: final_dir.join(rel_bin), installed_at: crate::chats::now(), devices, files };
    write_atomic(&staging.join("engine.json"), serde_json::to_string_pretty(&info)?.as_bytes())?;

    let old = old_dir(paths, id);
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    let had_old = final_dir.exists();
    if had_old {
        // Windows refuses this while one of the engine's programs is running, and nothing is lost.
        move_dir(&final_dir, &old, 4).await.context(
            "the installed engine is in use, so it was not replaced. Wait for the answer, image or model import to finish, stop the model, and try again",
        )?;
    }
    match move_dir(staging, &final_dir, 40).await {
        Ok(()) => {
            let _ = fs::remove_dir_all(&old);
            Ok(info)
        }
        Err(e) => {
            if had_old {
                let _ = move_dir(&old, &final_dir, 10).await;
            }
            Err(anyhow!(e).context("the engine was downloaded but could not be put in place (security software may still be checking it; try again in a minute)"))
        }
    }
}

fn old_dir(paths: &Paths, id: &str) -> PathBuf {
    paths.engines().join(format!("{id}.old"))
}

/// At start: an engine that was moved aside for an update that never finished (Locruss closed or
/// crashed in between) is put back; one whose update did finish is removed.
pub fn recover(paths: &Paths) {
    for build in BUILDS {
        let (dir, old) = (build_dir(paths, build.id), old_dir(paths, build.id));
        if !old.is_dir() || crate::paths::is_link(&old) {
            continue;
        }
        if dir.join("engine.json").exists() {
            let _ = fs::remove_dir_all(&old);
        } else {
            let _ = fs::remove_dir_all(&dir);
            let _ = fs::rename(&old, &dir);
        }
    }
}

/// Downloads, unpacks and tests a build. On success it is ready to use.
pub async fn install(
    app: &AppHandle,
    http: &reqwest::Client,
    paths: &Paths,
    id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<Installed> {
    let build = find(id).ok_or_else(|| anyhow!("unknown engine build '{id}'"))?;
    let task = format!("engine:{id}");
    emit(app, &task, "Finding the latest version", 0, 0);
    let (version, assets) = find_release(http, build).await?;

    let staging = paths.engines().join(format!("{id}.new"));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;
    let downloads = paths.engines().join("downloads");

    for asset in &assets {
        // Never run an engine that can't be verified.
        let sha256 = asset.sha256().ok_or_else(|| {
            anyhow!("GitHub publishes no fingerprint for {}, so it can't be verified; it was not installed", asset.name)
        })?;
        let zip_path = downloads.join(&asset.name);
        // Always download fresh (a leftover file from an earlier attempt is not trusted).
        let _ = fs::remove_file(&zip_path);
        let stage = format!("Downloading {}", asset.name);
        download::download(app, http, &asset.browser_download_url, &zip_path, &task, &stage, Some(sha256), cancel.clone())
            .await?;
        emit(app, &task, "Unpacking", 0, 0);
        let (zp, st) = (zip_path.clone(), staging.clone());
        tokio::task::spawn_blocking(move || unzip(&zp, &st)).await??;
    }

    // From here on a failure leaves nothing half-installed: the unpacked copy is removed and an
    // engine that was already installed stays (or is put back) as it was.
    let placed = place(app, paths, build, id, &task, &staging, version).await;
    if placed.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    let info = placed?;
    for asset in &assets {
        let _ = fs::remove_file(downloads.join(&asset.name));
    }
    Ok(info)
}

fn unzip(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("the downloaded file is damaged")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                fs::create_dir_all(p)?;
            }
            let mut f = fs::File::create(&out)?;
            io::copy(&mut entry, &mut f)?;
        }
    }
    Ok(())
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        // Links are never followed: the engine must really be inside its own folder.
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if let Some(found) = find_file(&p, name) {
                return Some(found);
            }
        } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            return Some(p);
        }
    }
    None
}

/// Runs `<engine> --list-devices`: proves the engine starts on this PC and returns
/// the GPUs it can use (empty for the CPU build).
pub(crate) fn probe(exe: &Path) -> Result<Vec<String>> {
    let mut cmd = Command::new(exe);
    cmd.arg("--list-devices");
    // Run from its own folder, so its libraries are only ever loaded from there.
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    for (k, _) in std::env::vars_os() {
        if crate::server::is_engine_setting(&k.to_string_lossy()) {
            cmd.env_remove(&k);
        }
    }
    no_window(&mut cmd);
    let out = cmd.output().with_context(|| format!("cannot run {}", exe.display()))?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        let tail: Vec<&str> = text.lines().rev().take(5).collect();
        bail!(
            "the engine failed to start on this PC (exit {}): {}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    devices_in(&text)
}

/// The graphics devices in what an engine prints for `--list-devices`.
pub(crate) fn devices_in(text: &str) -> Result<Vec<String>> {
    // Device lines look like "  Vulkan0: Intel(R) Arc(TM) Graphics (16384 MiB, 15000 MiB free)"
    // (llama.cpp) or "Vulkan0<TAB>Intel(R) Arc(TM) Graphics" (stable-diffusion.cpp).
    let re = Regex::new(r"^\s*([A-Za-z]+\d+)(?::\s+|\t)(.+)$")?;
    Ok(text
        .lines()
        .filter_map(|l| re.captures(l))
        .filter(|c| !c[1].starts_with("CPU"))
        .map(|c| format!("{}: {}", &c[1], c[2].trim()))
        .collect())
}

pub fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(test)]
mod file_tests {
    use super::*;

    #[test]
    fn changed_engine_files_are_noticed() {
        let dir = std::env::temp_dir().join(format!("locruss-engine-files-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/llama-server.exe"), b"program").unwrap();
        fs::write(dir.join("bin/ggml.dll"), b"library").unwrap();
        fs::write(dir.join("engine.json"), b"{}").unwrap();
        let marks = mark_files(&dir).unwrap();
        assert_eq!(marks.iter().map(|m| m.path.as_str()).collect::<Vec<_>>(), ["bin/ggml.dll", "bin/llama-server.exe"]);
        assert_eq!(marks[0].sha256.len(), 64);
        assert!(unchanged(&dir, &marks).is_ok());
        // The engine's own notes and a rewritten engine.json are not a change.
        fs::write(dir.join("bin/notes.txt"), b"x").unwrap();
        fs::write(dir.join("engine.json"), b"{\"a\":1}").unwrap();
        assert!(unchanged(&dir, &marks).is_ok());
        // A library added beside the program is.
        fs::write(dir.join("bin/version.DLL"), b"planted").unwrap();
        assert!(unchanged(&dir, &marks).unwrap_err().to_string().contains("was added"));
        fs::remove_file(dir.join("bin/version.DLL")).unwrap();
        // So is a changed file (same size), and a missing one.
        fs::write(dir.join("bin/ggml.dll"), b"librarY").unwrap();
        assert!(unchanged(&dir, &marks).unwrap_err().to_string().contains("ggml.dll"));
        fs::remove_file(dir.join("bin/ggml.dll")).unwrap();
        assert!(unchanged(&dir, &marks).is_err());
        // An engine installed before files were recorded still loads and is not refused.
        let old: Installed = serde_json::from_str(r#"{"id":"x","version":"b1","binDir":"C:/x","installedAt":"t","devices":[]}"#).unwrap();
        assert!(old.files.is_empty());
        let paths = Paths::new(dir.clone());
        let old_dir = build_dir(&paths, "x");
        fs::create_dir_all(old_dir.join("bin")).unwrap();
        fs::write(old_dir.join("bin/llama-server.exe"), b"program").unwrap();
        assert!(check_unchanged(&paths, &old).is_ok());
        assert!(fs::read_to_string(old_dir.join("engine.json")).unwrap().contains("llama-server.exe"));
        // One whose files cannot be read for the record is refused.
        let gone: Installed = serde_json::from_str(r#"{"id":"missing","version":"b1","binDir":"C:/x","installedAt":"t","devices":[]}"#).unwrap();
        assert!(check_unchanged(&paths, &gone).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_builds_match_release_names() {
        let m = |id: &str, name: &str| Regex::new(find(id).unwrap().asset).unwrap().is_match(name);
        assert!(m("sd-vulkan", "sd-master-825c96f-bin-win-vulkan-x64.zip"));
        assert!(m("sd-cuda12", "sd-master-825c96f-bin-win-cuda12-x64.zip"));
        assert!(m("sd-cpu", "sd-master-825c96f-bin-win-cpu-x64.zip"));
        assert!(m("sd-rocm", "sd-master-825c96f-bin-win-rocm-10.1.0-x64.zip"));
        assert!(!m("sd-cpu", "sd-master-825c96f-bin-Linux-Ubuntu-26.04-x86_64.zip"));
        assert!(Regex::new(find("sd-cuda12").unwrap().extra_asset.unwrap()).unwrap().is_match("cudart-sd-bin-win-cu12-x64.zip"));
        // Every chat recommendation has an image counterpart.
        let hw = Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: 16.0, avx2: true, gpus: vec![] };
        assert_eq!(recommend_image(&hw).build, "sd-cpu");
    }
}
