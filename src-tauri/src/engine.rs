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

/// The release file of a build for Linux on an ordinary (x86-64) PC, where one is published and
/// Locruss has been tried with it. The chat engine is built on Ubuntu 22.04 and the image engine
/// on Ubuntu 24.04: both need a system at least that recent.
fn linux_asset(id: &str) -> Option<&'static str> {
    Some(match id {
        "llama-vulkan" => r"^llama-b\d+-bin-ubuntu-vulkan-x64\.tar\.gz$",
        "llama-cpu" => r"^llama-b\d+-bin-ubuntu-x64\.tar\.gz$",
        "sd-vulkan" => r"^sd-master-[0-9a-f]+-bin-Linux-Ubuntu-[\d.]+-x86_64-vulkan\.zip$",
        "sd-cpu" => r"^sd-master-[0-9a-f]+-bin-Linux-Ubuntu-[\d.]+-x86_64\.zip$",
        _ => return None,
    })
}

impl Build {
    /// The release file for this system, and a second one some builds need; `None` when the
    /// build is not published for this system.
    fn assets(&self) -> Option<(&'static str, Option<&'static str>)> {
        if cfg!(windows) {
            Some((self.asset, self.extra_asset))
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            linux_asset(self.id).map(|a| (a, None))
        } else {
            None
        }
    }

    /// Whether this build can be installed on this system.
    pub fn here(&self) -> bool {
        self.assets().is_some()
    }

    /// The program's file name on this system.
    fn program(&self) -> &'static str {
        if cfg!(windows) { self.exe } else { self.exe.trim_end_matches(".exe") }
    }
}

/// A recommendation with only builds that exist for this system.
fn for_this_system(mut r: Recommendation) -> Recommendation {
    let here = |id: &String| find(id).is_some_and(|b| b.here());
    r.fallbacks.retain(here);
    if !here(&r.build) && !r.fallbacks.is_empty() {
        r.build = r.fallbacks.remove(0);
        let label = find(&r.build).map_or("", |b| b.label);
        r.reason = format!("{}. The build made for it is not available for this system yet, so \"{label}\" is used.", r.reason.split(": ").next().unwrap_or_default().trim().replace(" (0 GB)", ""));
    }
    r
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
    for_this_system(recommend_any(hw))
}

fn recommend_any(hw: &Hardware) -> Recommendation {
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
        // (On Linux: libraries, and any file marked as a program.)
        if [".exe", ".dll", ".bat", ".cmd", ".com", ".ps1", ".so"].iter().any(|x| lower.ends_with(x)) || lower.contains(".so.") || marked_as_program(&dir.join(extra)) {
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
    find(id).map_or(if cfg!(windows) { "llama-server.exe" } else { "llama-server" }, |b| b.program())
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
        let _ = fs::write(note, b"This engine has run inside the sandbox on this PC.\n");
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
    let Some((asset, extra_asset)) = build.assets() else { bail!("the {} engine ({}) is not available for this system", build.engine, build.label) };
    let main_re = Regex::new(asset)?;
    let extra_re = extra_asset.map(Regex::new).transpose()?;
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
    let exe = find_file(staging, build.program()).ok_or_else(|| anyhow!("the download does not contain {}", build.program()))?;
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
        tokio::task::spawn_blocking(move || unpack(&zp, &st)).await??;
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

/// Whether Linux would start the file as a program.
fn marked_as_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Marks an unpacked file as a program when the download says it is one (Linux).
fn keep_program_mark(path: &Path, mode: Option<u32>) {
    #[cfg(unix)]
    if mode.is_some_and(|m| m & 0o111 != 0) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    if archive.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(".tar.gz")) {
        untar(archive, dest)
    } else {
        unzip(archive, dest)
    }
}

/// Unpacks a `.tar.gz` (how Linux engines are published). Nothing is written outside `dest`, and
/// no links: a link in the download is a second name for a file in the same folder
/// (`libllama.so` for `libllama.so.1`), and is written as a copy of that file.
fn untar(tar_path: &Path, dest: &Path) -> Result<()> {
    use std::path::Component;
    let plain = |p: &Path| p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) && p.components().any(|c| matches!(c, Component::Normal(_)));
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(tar_path)?));
    // (Where the copy goes, and the file it is a copy of.)
    let mut links: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in archive.entries().context("the downloaded file is damaged")? {
        let mut entry = entry.context("the downloaded file is damaged")?;
        let rel = entry.path().context("the downloaded file is damaged")?.into_owned();
        let kind = entry.header().entry_type();
        if kind.is_dir() && !plain(&rel) {
            continue; // "./"
        }
        if !plain(&rel) {
            bail!("the download has a file outside its own folder ({})", rel.display());
        }
        let out = dest.join(&rel);
        if kind.is_dir() {
            fs::create_dir_all(&out)?;
        } else if kind.is_file() {
            if let Some(p) = out.parent() {
                fs::create_dir_all(p)?;
            }
            let mut f = fs::File::create(&out)?;
            io::copy(&mut entry, &mut f)?;
            drop(f);
            keep_program_mark(&out, entry.header().mode().ok());
        } else if kind.is_symlink() || kind.is_hard_link() {
            let target = entry.link_name().context("the downloaded file is damaged")?.context("the download has a link that leads nowhere")?.into_owned();
            // The first kind names a file beside it; the second a file by its place in the download.
            let from = if kind.is_symlink() {
                if target.components().count() != 1 || !plain(&target) {
                    bail!("the download has a link that leaves its folder ({})", rel.display());
                }
                out.with_file_name(&target)
            } else {
                if !plain(&target) {
                    bail!("the download has a link that leaves its folder ({})", rel.display());
                }
                dest.join(&target)
            };
            links.push((out, from));
        } else if !matches!(kind, tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName | tar::EntryType::GNULongLink) {
            bail!("the download has something that is not a file ({})", rel.display());
        }
    }
    // A link may lead to another link: copied in rounds, until none is left.
    while !links.is_empty() {
        let before = links.len();
        links.retain(|(out, from)| {
            !(from != out && from.is_file() && out.parent().is_some_and(|p| fs::create_dir_all(p).is_ok()) && fs::copy(&from, out).is_ok())
        });
        if links.len() == before {
            bail!("the download has a link to a file that is not in it");
        }
    }
    Ok(())
}

fn unzip(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("the downloaded file is damaged")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else { continue };
        // (No engine is published with links in a .zip; one would be written as a text file.)
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            bail!("the download has a link ({})", rel.display());
        }
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                fs::create_dir_all(p)?;
            }
            let mut f = fs::File::create(&out)?;
            io::copy(&mut entry, &mut f)?;
            drop(f);
            keep_program_mark(&out, entry.unix_mode());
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
        if !crate::server::engine_may_see(&k.to_string_lossy()) {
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
            "the engine failed to start on this PC (exit {}): {}{}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join(" | "),
            what_linux_lacks(&text).map(|w| format!(". {w}")).unwrap_or_default()
        );
    }
    devices_in(&text)
}

/// What a Linux system lacks when an engine does not start on it, in plain words and with what
/// to do, from what the system's loader said. The engines are built on Ubuntu: other systems
/// may have a newer or an older set of libraries. None when the words say nothing of the kind.
pub(crate) fn what_linux_lacks(said: &str) -> Option<String> {
    if said.contains("GLIBC_") || said.contains("GLIBCXX_") || said.contains("CXXABI_") {
        return Some("This system is older than the one the engine was built for: it needs Ubuntu 24.04, Debian 13, or another system at least that recent".into());
    }
    let after = said.split("error while loading shared libraries: ").nth(1)?;
    let library = after.split(':').next()?.trim();
    if library.is_empty() || library.len() > 80 {
        return None;
    }
    Some(if library.starts_with("libssl.so.3") || library.starts_with("libcrypto.so.3") {
        format!("This system no longer has the library the engine needs ({library}, OpenSSL 3). Install it, then install the engine again: on Fedora `sudo dnf install openssl3-libs`, on Arch `sudo pacman -S openssl-3`")
    } else if library.starts_with("libvulkan") {
        format!("This system lacks the library the engine needs ({library}). Install the Vulkan loader (the package is named libvulkan1, vulkan-loader or vulkan-icd-loader), or choose the engine for the processor")
    } else if library.starts_with("libgomp") {
        format!("This system lacks the library the engine needs ({library}). Install it (the package is named libgomp1 or libgomp), then install the engine again")
    } else {
        format!("This system lacks a library the engine needs ({library}). Install the package that has it, then install the engine again")
    })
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
    fn a_missing_library_on_linux_is_named_with_what_to_do() {
        let ssl = what_linux_lacks("./llama-server: error while loading shared libraries: libssl.so.3: cannot open shared object file: No such file or directory").unwrap();
        assert!(ssl.contains("libssl.so.3") && ssl.contains("openssl3-libs") && ssl.contains("openssl-3"), "{ssl}");
        let old = what_linux_lacks("./sd-cli: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.38' not found (required by /tmp/engine/libstable-diffusion.so)").unwrap();
        assert!(old.contains("Ubuntu 24.04") && old.contains("Debian 13"), "{old}");
        assert!(what_linux_lacks("error while loading shared libraries: libvulkan.so.1: cannot open").unwrap().contains("Vulkan loader"));
        assert!(what_linux_lacks("error while loading shared libraries: libfoo.so.2: cannot open").unwrap().contains("libfoo.so.2"));
        assert!(what_linux_lacks("ggml_vulkan: no devices found").is_none() && what_linux_lacks("error while loading shared libraries: ").is_none());
    }

    #[test]
    fn linux_builds_match_release_names() {
        let m = |id: &str, name: &str| Regex::new(linux_asset(id).unwrap()).unwrap().is_match(name);
        assert!(m("llama-cpu", "llama-b13604-bin-ubuntu-x64.tar.gz") && m("llama-vulkan", "llama-b13604-bin-ubuntu-vulkan-x64.tar.gz"));
        assert!(!m("llama-cpu", "llama-b13604-bin-ubuntu-arm64.tar.gz") && !m("llama-cpu", "llama-b13604-bin-ubuntu-vulkan-x64.tar.gz"));
        assert!(!m("llama-cpu", "llama-b13604-bin-ubuntu-26.04-s390x.tar.gz") && !m("llama-vulkan", "llama-b13604-bin-ubuntu-vulkan-arm64.tar.gz"));
        assert!(m("sd-cpu", "sd-master-96eeca1-bin-Linux-Ubuntu-24.04-x86_64.zip") && m("sd-vulkan", "sd-master-96eeca1-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip"));
        assert!(!m("sd-cpu", "sd-master-96eeca1-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip") && !m("sd-cpu", "sd-master-96eeca1-bin-Linux-Ubuntu-24.04-x86_64-rocm-10.1.0.zip"));
        assert!(linux_asset("llama-cuda12").is_none() && linux_asset("whisper-cpu").is_none());
        // A recommendation never names a build that is not published for this system.
        let nvidia = Hardware { cpu_name: "x".into(), cpu_cores: 8, ram_gb: 32.0, avx2: true, gpus: vec![crate::hardware::Gpu { name: "NVIDIA GeForce RTX".into(), vendor: Vendor::Nvidia, vram_gb: 12.0, integrated: false }] };
        let r = recommend(&nvidia);
        assert!(find(&r.build).unwrap().here() && r.fallbacks.iter().all(|f| find(f).unwrap().here()), "{r:?}");
        assert_eq!(r.build, if cfg!(windows) { "llama-cuda12" } else { "llama-vulkan" });
    }

    #[test]
    fn a_linux_engine_is_unpacked_without_links_and_inside_its_folder() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("locruss-untar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        let pack = |name: &str, entries: &[(&str, tar::EntryType, &str)]| {
            let gz = flate2::write::GzEncoder::new(fs::File::create(dir.join(name)).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            for (path, kind, text) in entries {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(*kind);
                h.set_mode(if path.ends_with("-server") { 0o755 } else { 0o644 });
                // (Written by hand: the library itself refuses to write a path with "..".)
                h.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
                if kind.is_file() {
                    h.set_size(text.len() as u64);
                    h.set_cksum();
                    b.append(&h, text.as_bytes()).unwrap();
                } else {
                    h.set_size(0);
                    h.as_old_mut().linkname[..text.len()].copy_from_slice(text.as_bytes());
                    h.set_cksum();
                    b.append(&h, std::io::empty()).unwrap();
                }
            }
            b.into_inner().unwrap().finish().unwrap().flush().unwrap();
            dir.join(name)
        };
        use tar::EntryType::{Directory, Fifo, Link, Regular, Symlink};
        // As llama.cpp publishes it: a folder, programs, and libraries under several names (a link to a link first).
        let good = pack("good.tar.gz", &[
            ("llama-b1/", Directory, ""),
            ("llama-b1/libllama.so", Symlink, "libllama.so.1"),
            ("llama-b1/libllama.so.1", Symlink, "libllama.so.1.2.0"),
            ("llama-b1/llama-server", Regular, "program"),
            ("llama-b1/libllama.so.1.2.0", Regular, "library"),
            ("llama-b1/sub/", Directory, ""),
            ("llama-b1/sub/again.so", Link, "llama-b1/libllama.so.1.2.0"),
        ]);
        unpack(&good, &dir.join("out")).unwrap();
        let at = |n: &str| dir.join("out/llama-b1").join(n);
        for n in ["libllama.so", "libllama.so.1", "libllama.so.1.2.0"] {
            assert_eq!(fs::read_to_string(at(n)).unwrap(), "library");
            assert!(!crate::paths::is_link(&at(n)), "{n} must be a file of its own");
        }
        assert_eq!(fs::read_to_string(at("sub/again.so")).unwrap(), "library");
        assert_eq!(files_under(&dir.join("out")).unwrap().len(), 5);
        if cfg!(unix) {
            assert!(marked_as_program(&at("llama-server")) && !marked_as_program(&at("libllama.so")));
        }
        // What leaves the folder, or leads nowhere, is refused.
        for (name, entries) in [
            ("up.tar.gz", vec![("../evil", Regular, "x")]),
            ("abs.tar.gz", vec![("/tmp/evil", Regular, "x")]),
            ("link-up.tar.gz", vec![("a/lib.so", Symlink, "../../outside")]),
            ("link-abs.tar.gz", vec![("a/lib.so", Symlink, "/etc/passwd")]),
            ("link-nowhere.tar.gz", vec![("a/lib.so", Symlink, "missing.so")]),
            ("link-self.tar.gz", vec![("a/lib.so", Symlink, "lib.so")]),
            ("hard-up.tar.gz", vec![("a/lib.so", Link, "../outside")]),
            ("pipe.tar.gz", vec![("a/pipe", Fifo, "")]),
        ] {
            let bad = pack(name, &entries);
            let into = dir.join(format!("bad-{name}"));
            fs::create_dir_all(&into).unwrap();
            assert!(unpack(&bad, &into).is_err(), "{name} must be refused");
        }
        assert!(!dir.join("evil").exists());
        let _ = fs::remove_dir_all(&dir);
    }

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
