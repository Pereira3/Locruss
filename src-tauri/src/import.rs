//! Adding a text model from a `.gguf` file that is already on this PC.
//!
//! The file is chosen in a Windows dialog shown by Locruss (the page never names a path) and is
//! **copied** into the data folder, so it gets the same protections as a downloaded model and the
//! original is left alone. Nothing here goes online.
//!
//! Very large models come split into several files (`name-00001-of-00003.gguf`). Those are joined
//! into one file with `llama-gguf-split`, a tool that ships with the chat engine, so the rest of
//! Locruss keeps dealing with one file per model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use tauri::AppHandle;

use crate::download::{emit, Cancelled};

/// What was picked: one file, or the parts of a split model (in order).
#[derive(Debug, PartialEq)]
pub struct Picked {
    /// ID in the model list (also the file name in the data folder).
    pub id: String,
    /// Name shown in the list.
    pub name: String,
    pub parts: Vec<PathBuf>,
    pub bytes: u64,
}

/// `name-00001-of-00003.gguf` → ("name", 1, 3).
pub fn split_of(file_name: &str) -> Option<(String, u32, u32)> {
    let stem = strip_gguf(file_name)?;
    // "-00001-of-00003" is 15 characters.
    let cut = stem.len().checked_sub(15)?;
    if !stem.is_char_boundary(cut) {
        return None;
    }
    let (prefix, tail) = stem.split_at(cut);
    let t = tail.as_bytes();
    let digits = |r: std::ops::Range<usize>| t[r].iter().all(u8::is_ascii_digit);
    if prefix.is_empty() || t[0] != b'-' || t[6..10] != *b"-of-" || !digits(1..6) || !digits(10..15) {
        return None;
    }
    Some((prefix.to_string(), tail[1..6].parse().ok()?, tail[10..15].parse().ok()?))
}

fn strip_gguf(file_name: &str) -> Option<&str> {
    let cut = file_name.len().checked_sub(5)?;
    (file_name.is_char_boundary(cut) && file_name[cut..].eq_ignore_ascii_case(".gguf")).then(|| &file_name[..cut])
}

/// The model's ID: `local-` and the file name in lowercase letters, digits and dashes.
pub fn id_for(name: &str) -> String {
    let mut id = String::from("local-");
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    id.truncate(100);
    let id = id.trim_end_matches('-');
    if id == "local" { "local-model".into() } else { id.to_string() }
}

/// Checks the chosen file and works out what to copy. For a split model any part may be chosen;
/// all parts must be in the same folder.
pub fn picked(src: &Path) -> Result<Picked> {
    let file_name = src.file_name().and_then(|n| n.to_str()).context("that file has no usable name")?.to_string();
    let Some(stem) = strip_gguf(&file_name) else { bail!("Choose a model file in GGUF format (its name ends in .gguf).") };
    if file_name.to_lowercase().starts_with("mmproj") {
        bail!("That file is a vision add-on, not a model. Choose the model's own .gguf file.");
    }
    let (name, parts) = match split_of(&file_name) {
        None => (stem.to_string(), vec![src.to_path_buf()]),
        // "1 of 1" is one whole file.
        Some((prefix, 1, 1)) => (prefix, vec![src.to_path_buf()]),
        Some((prefix, _, count)) => {
            if !(2..=200).contains(&count) {
                bail!("That file's name says it is split into {count} parts, which doesn't look right.");
            }
            let dir = src.parent().context("that file has no folder")?;
            let parts: Vec<PathBuf> = (1..=count).map(|i| dir.join(format!("{prefix}-{i:05}-of-{count:05}.gguf"))).collect();
            if let Some(missing) = parts.iter().find(|p| !p.is_file()) {
                bail!(
                    "This model is split into {count} files and one is missing from that folder: {}. Put all the parts in one folder and try again.",
                    missing.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            (prefix, parts)
        }
    };
    let mut bytes = 0u64;
    for p in &parts {
        // Only ordinary files: a link could point anywhere.
        if crate::paths::is_link(p) || !p.is_file() {
            bail!("{} is not an ordinary file.", p.display());
        }
        bytes += std::fs::metadata(p)?.len();
    }
    Ok(Picked { id: id_for(&name), name, parts, bytes })
}

/// Removes copies left unfinished by an import that was cut short (Locruss closed or crashed
/// meanwhile). Only imports: an unfinished *download* is kept, because it resumes.
pub fn clear_unfinished(models_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(models_dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("local-") && name.ends_with(".gguf.part") && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
        // The work folder of a join that was cut short, and an import's own copy of the parts.
        let folder = e.file_type().is_ok_and(|t| t.is_dir());
        if folder && (name.ends_with(".joinwork") || (name.starts_with("local-") && name.ends_with(".parts"))) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Copies one file with "Copying" progress. Blocking: call it off the async threads.
pub fn copy(app: &AppHandle, src: &Path, dest: &Path, task: &str, cancel: &AtomicBool) -> Result<()> {
    use std::io::{Read, Write};
    let mut from = std::fs::File::open(src).with_context(|| format!("cannot read {}", src.display()))?;
    let total = from.metadata()?.len();
    let mut to = std::fs::File::create(dest).context("cannot write to the models folder")?;
    let mut buf = vec![0u8; 4 << 20];
    let (mut done, mut last) = (0u64, Instant::now());
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n]).context("cannot write to the models folder (is the disk full?)")?;
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(250) {
            emit(app, task, "Copying", done, total);
            last = Instant::now();
        }
    }
    to.sync_all()?;
    Ok(())
}


const JOIN_FAILED: &str = "The parts could not be joined into one model file (they may be incomplete or from different models).";

/// Why joining failed, from the last things the tool said. Only fixed sentences are shown, never the
/// tool's own text.
#[cfg_attr(not(windows), allow(dead_code))]
fn join_failure(said: &str) -> &'static str {
    let said = said.to_lowercase();
    if said.contains("no space") || said.contains("not enough space") || said.contains("disk full") {
        "The parts could not be joined: the disk is full. Free some space and try again."
    } else if said.contains("no such file") || said.contains("failed to open") || said.contains("cannot open") || said.contains("failed to load") {
        "The parts could not be joined: one of the parts is missing or can't be read. All parts must be complete and in the same folder."
    } else if said.contains("failed to write") || said.contains("write error") || said.contains("access is denied") || said.contains("permission denied") {
        "The parts could not be joined: the joined file could not be written (the disk may be full or the folder protected)."
    } else {
        JOIN_FAILED
    }
}

/// Joins a split model with the engine's tool, **in the sandbox**: the tool reads the parts with
/// llama.cpp's own reader, and a model file is never read by engine code outside the sandbox. The
/// parts must be in a folder of Locruss's own (the sandbox is given that folder to read); the tool
/// can write only to a work folder beside the result. Without the sandbox there is no join.
#[cfg(not(windows))]
pub async fn join(_: &AppHandle, _: &Path, _: &Path, _: &Path, _: u64, _: &str, _: Arc<AtomicBool>) -> Result<()> {
    // The parts are only ever joined inside a sandbox, and Locruss has none on this system yet.
    bail!("A model that comes in several parts can only be added on Windows for now. Use a model that is one file.")
}

#[cfg(windows)]
pub async fn join(app: &AppHandle, tool: &Path, first: &Path, dest: &Path, total: u64, task: &str, cancel: Arc<AtomicBool>) -> Result<()> {
    let bin = tool.parent().context("the engine's folder is missing")?.to_path_buf();
    let parts = first.parent().context("the parts' folder is missing")?.to_path_buf();
    let work = dest.with_extension("joinwork");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let out = work.join("joined.gguf");
    let started = {
        let args = [std::ffi::OsString::from("--merge"), first.as_os_str().to_os_string(), out.as_os_str().to_os_string()];
        let refs: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        // Memory: the tool holds one tensor at a time; 8 GB is far above the largest.
        crate::sandbox::start(tool, &refs, &bin, &[&bin, &parts], &work, 8 << 30, crate::server::sandbox_env, &[])
    };
    let mut running = match started {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            return Err(e.context("the parts are only joined in the Windows sandbox, and it could not be started"));
        }
    };
    // What the tool says is read on threads of its own (a full pipe would stall it); only the end
    // of it is kept, to explain a failure.
    let read = |from: Option<std::fs::File>| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut tail: Vec<u8> = Vec::new();
            let (Some(mut from), mut buf) = (from, [0u8; 4096]) else { return String::new() };
            while let Ok(n) = from.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > 8000 {
                    tail.drain(..tail.len() - 4000);
                }
            }
            String::from_utf8_lossy(&tail).to_string()
        })
    };
    let (said_out, said_err) = (read(running.stdout.take()), read(running.stderr.take()));
    let result = loop {
        if let Some(code) = running.try_wait() {
            let said = format!("{}\n{}", said_out.join().unwrap_or_default(), said_err.join().unwrap_or_default());
            break if code == 0 { Ok(()) } else { Err(anyhow::anyhow!("{}", join_failure(&said))) };
        }
        if cancel.load(Ordering::Relaxed) {
            running.kill();
            break Err(Cancelled.into());
        }
        emit(app, task, "Joining the parts", std::fs::metadata(&out).map_or(0, |m| m.len()).min(total), total);
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    drop(running);
    let result = result.and_then(|()| std::fs::rename(&out, dest).context("the joined file could not be put in place"));
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod join_tests {
    #[test]
    fn join_failures_are_explained() {
        use super::{join_failure, JOIN_FAILED};
        assert!(join_failure("gguf_merge: write: No space left on device").contains("disk is full"));
        assert!(join_failure("gguf_merge:  failed to load input GGUF from x-00002-of-00003.gguf").contains("missing"));
        assert!(join_failure("error: Access is denied.").contains("could not be written"));
        assert_eq!(join_failure("something else <script>"), JOIN_FAILED);
        assert_eq!(join_failure(""), JOIN_FAILED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_split_names() {
        assert_eq!(split_of("Qwen3-235B-Q4_K_M-00001-of-00003.gguf"), Some(("Qwen3-235B-Q4_K_M".into(), 1, 3)));
        assert_eq!(split_of("m-00002-of-00010.GGUF"), Some(("m".into(), 2, 10)));
        for not in ["Qwen3-8B-Q4_K_M.gguf", "-00001-of-00003.gguf", "m-0001-of-00003.gguf", "m-00001-of-0000x.gguf", "m-00001-of-00003.bin", "é.gguf", ""] {
            assert_eq!(split_of(not), None, "{not}");
        }
    }

    #[test]
    fn ids_are_safe_file_names() {
        for (name, id) in [
            ("Qwen2.5-Coder-7B-Instruct-Q4_K_M", "local-qwen2-5-coder-7b-instruct-q4-k-m"),
            ("..\\..\\evil", "local-evil"),
            ("  ", "local-model"),
            ("модель", "local-model"),
            ("a..b__c", "local-a-b-c"),
        ] {
            assert_eq!(id_for(name), id);
            assert!(crate::models::valid_id(&id_for(name)), "{name}");
        }
        assert!(id_for(&"x".repeat(500)).len() <= 100);
    }

    #[test]
    fn a_split_model_needs_all_its_parts_and_only_real_files() {
        let dir = std::env::temp_dir().join(format!("locruss-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let part = |i: u32| dir.join(format!("big-{i:05}-of-00003.gguf"));
        std::fs::write(part(1), b"aa").unwrap();
        std::fs::write(part(3), b"cccc").unwrap();
        // Part 2 is missing: refused, whichever part was chosen.
        assert!(picked(&part(3)).unwrap_err().to_string().contains("big-00002-of-00003.gguf"));
        std::fs::write(part(2), b"bbb").unwrap();
        let p = picked(&part(2)).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.bytes), ("local-big", "big", 9));
        assert_eq!(p.parts, vec![part(1), part(2), part(3)]);
        // "1 of 1" is one whole file.
        let whole = dir.join("solo-00001-of-00001.gguf");
        std::fs::write(&whole, b"1234").unwrap();
        let p = picked(&whole).unwrap();
        assert_eq!((p.id.as_str(), p.parts.len(), p.bytes), ("local-solo", 1, 4));
        // One file.
        let one = dir.join("Small.Model-Q4_K_M.gguf");
        std::fs::write(&one, b"12345").unwrap();
        let p = picked(&one).unwrap();
        assert_eq!((p.id.as_str(), p.parts.len(), p.bytes), ("local-small-model-q4-k-m", 1, 5));
        // Not a model file, or a vision add-on.
        assert!(picked(&dir.join("notes.txt")).is_err());
        std::fs::write(dir.join("mmproj-x.gguf"), b"1").unwrap();
        assert!(picked(&dir.join("mmproj-x.gguf")).is_err());
        // Unfinished imports are cleared; unfinished downloads and finished models are kept.
        for name in ["local-a.gguf.part", "hf-b.gguf.part", "local-c.gguf", "qwen3-8b.gguf.part"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        clear_unfinished(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains(".gguf") && !n.contains("-of-") && !n.starts_with("Small") && !n.starts_with("mmproj")).collect();
        left.sort();
        assert_eq!(left, ["hf-b.gguf.part", "local-c.gguf", "qwen3-8b.gguf.part"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
