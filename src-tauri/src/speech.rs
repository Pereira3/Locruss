//! Dictation: speech to text with whisper.cpp, entirely on this PC.
//!
//! The window records the microphone and hands over plain sound samples. Locruss writes them to a
//! file of its own, runs `whisper-cli.exe` on it inside the Windows sandbox (no network, by
//! Windows), reads the text it wrote and deletes the recording. `whisper-cli` does one job and
//! exits: no server, no port, nothing left running. It is never run outside the sandbox.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use tauri::AppHandle;

use crate::download;
use crate::engine::Installed;
use crate::paths::Paths;

/// The engine build dictation uses (see `engine::BUILDS`).
pub const ENGINE: &str = "whisper-cpu";

/// Sound samples a second: what whisper.cpp expects.
pub const RATE: usize = 16_000;
/// The longest recording that is transcribed.
pub const MAX_SECONDS: usize = 120;
/// The most text one recording can turn into (two minutes of fast speech is far below this).
const MAX_TEXT: usize = 8_000;

/// The models come from whisper.cpp's own repository on Hugging Face, at this exact revision, and
/// are checked against these fingerprints after the download.
const REPO: &str = "ggerganov/whisper.cpp";
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub size: u64,
    #[serde(skip)]
    file: &'static str,
    #[serde(skip)]
    sha256: &'static str,
}

pub const MODELS: &[Model] = &[
    Model {
        id: "base",
        label: "Base",
        note: "Fast. Good for clear speech; makes more mistakes with accents and noise.",
        size: 147_951_465,
        file: "ggml-base.bin",
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    Model {
        id: "small",
        label: "Small",
        note: "More accurate, especially outside English; about three times slower.",
        size: 487_601_967,
        file: "ggml-small.bin",
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
];

pub fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

fn dir(paths: &Paths) -> PathBuf {
    paths.models().join("speech")
}

fn path(paths: &Paths, m: &Model) -> PathBuf {
    dir(paths).join(m.file)
}

pub fn is_downloaded(paths: &Paths, m: &Model) -> bool {
    std::fs::metadata(path(paths, m)).is_ok_and(|f| f.is_file() && f.len() == m.size)
}

pub fn task(m: &Model) -> String {
    format!("speech-model:{}", m.id)
}

pub async fn download(app: &AppHandle, http: &reqwest::Client, paths: &Paths, m: &Model, cancel: Arc<AtomicBool>) -> Result<()> {
    let url = format!("https://huggingface.co/{REPO}/resolve/{REVISION}/{}", m.file);
    download::download(app, http, &url, &path(paths, m), &task(m), "Downloading the speech model", Some(m.sha256), cancel).await
}

/// Removes every speech model (and unfinished downloads of one).
pub fn delete_models(paths: &Paths) -> Result<()> {
    let d = dir(paths);
    if crate::paths::is_link(&d) {
        bail!("{} is a link, so it was left as it is", d.display());
    }
    if d.exists() {
        std::fs::remove_dir_all(&d).with_context(|| format!("cannot delete {}", d.display()))?;
    }
    Ok(())
}

/// "auto" (the model works it out) or a language code such as "en" or "pt".
pub fn valid_language(code: &str) -> bool {
    code == "auto" || ((2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase()))
}

/// A WAV file (16 kHz, one channel, 16 bit) holding these samples. Written by Locruss itself, so
/// the engine never reads a sound file that came from anywhere else.
fn wav(pcm: &[i16]) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // plain samples
    out.extend_from_slice(&1u16.to_le_bytes()); // one channel
    out.extend_from_slice(&(RATE as u32).to_le_bytes());
    out.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// What the engine wrote, as one line of text. Its markers for "nothing was said" (`[BLANK_AUDIO]`,
/// `(silence)`, `[Music]`…) are dropped.
fn clean(raw: &str) -> String {
    let mut text = String::new();
    let mut depth = 0usize;
    for c in raw.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            c if depth == 0 && !c.is_control() => text.push(c),
            c if depth == 0 && c.is_whitespace() => text.push(' '),
            _ => {}
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(MAX_TEXT).collect()
}

/// Turns a recording into text (blocking: a few seconds to a minute, by length and model).
/// The recording is deleted again whatever happens.
pub fn transcribe(
    paths: &Paths,
    engine: &Installed,
    m: &Model,
    pcm: &[i16],
    language: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    if pcm.len() < RATE / 3 {
        bail!("That was too short to hear anything. Click the microphone, speak, then click it again.");
    }
    if pcm.len() > RATE * MAX_SECONDS {
        bail!("The recording is longer than {} minutes.", MAX_SECONDS / 60);
    }
    if !valid_language(language) {
        bail!("Unknown language.");
    }
    if !is_downloaded(paths, m) {
        bail!("The speech model is not downloaded (Setup → AI engines → Speech engine).");
    }
    crate::engine::check_unchanged(paths, engine)?;
    let work = paths.folder("images").join(format!("work-speech-{}", crate::attach::new_id()?));
    // Deleted on every way out of this function, a panic included.
    let work = Work(work, std::cell::Cell::new(false));
    std::fs::create_dir_all(&work.0).with_context(|| format!("cannot create {}", work.0.display()))?;
    let text = run(paths, engine, m, pcm, language, &work.0, cancel)?;
    if !work.delete() {
        bail!("The recording could not be deleted from {}. Close Locruss and delete that folder.", work.0.display());
    }
    Ok(text)
}

/// The folder holding one recording while it is turned into text.
struct Work(PathBuf, std::cell::Cell<bool>);

impl Work {
    /// The recording first, then the folder; tried for a moment, as a program that was just stopped
    /// can keep a file open for an instant. False if anything is still there. Tried once only.
    fn delete(&self) -> bool {
        if self.1.replace(true) {
            return !self.0.exists();
        }
        for _ in 0..20 {
            let _ = std::fs::remove_file(self.0.join("in.wav"));
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.0.exists()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.delete();
    }
}

#[cfg(windows)]
fn run(
    paths: &Paths,
    engine: &Installed,
    m: &Model,
    pcm: &[i16],
    language: &str,
    work: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    use std::io::Read;
    let (sound, out) = (work.join("in.wav"), work.join("out"));
    std::fs::write(&sound, wav(pcm)).context("cannot write the recording")?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(2, 8);
    let args: Vec<OsString> = vec![
        "-m".into(),
        path(paths, m).into(),
        "-f".into(),
        sound.into(),
        "-l".into(),
        language.into(),
        "-t".into(),
        threads.to_string().into(),
        "-nt".into(), // no time stamps
        "-np".into(), // nothing but the result
        "-otxt".into(),
        "-of".into(),
        out.clone().into(),
    ];
    let refs: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
    let (engine_dir, model_dir) = (paths.engines().join(&engine.id), dir(paths));
    let mut running = crate::sandbox::start(
        &engine.server_exe(),
        &refs,
        &engine.bin_dir,
        &[&engine_dir, &model_dir],
        work,
        3 << 30,
        crate::server::sandbox_env,
        &[],
    )
    .context("cannot start the speech engine in the Windows sandbox")?;
    // Its output is read as it comes (a full pipe would make it wait for ever) and only its end is kept.
    let tail = |mut f: std::fs::File| {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = f.by_ref().take(1 << 20).read_to_end(&mut all);
            let _ = std::io::copy(&mut f, &mut std::io::sink());
            String::from_utf8_lossy(&all[all.len().saturating_sub(600)..]).into_owned()
        })
    };
    let (o, e) = (running.stdout.take().map(tail), running.stderr.take().map(tail));
    let (start, limit) = (Instant::now(), Duration::from_secs(180));
    let code = loop {
        if let Some(code) = running.try_wait() {
            break code;
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            running.kill();
            bail!("Dictation was stopped.");
        }
        if start.elapsed() > limit {
            running.kill();
            bail!("The speech engine took too long and was stopped.");
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    let errors = e.and_then(|t| t.join().ok()).unwrap_or_default();
    drop(o);
    if code != 0 {
        bail!("The speech engine failed (exit {code}): {}", errors.lines().rev().take(3).collect::<Vec<_>>().join(" | "));
    }
    // What the sandboxed engine wrote: only a real file (never a link), and only its beginning.
    let written = out.with_extension("txt");
    if !std::fs::symlink_metadata(&written).is_ok_and(|f| f.file_type().is_file()) {
        bail!("The speech engine wrote no text.");
    }
    let mut raw = Vec::new();
    std::fs::File::open(&written)
        .and_then(|f| f.take(4 * MAX_TEXT as u64).read_to_end(&mut raw))
        .context("the speech engine wrote no text")?;
    let text = clean(&String::from_utf8_lossy(&raw));
    if text.is_empty() {
        bail!("Nothing was heard. Check that the right microphone is selected in Windows and try again.");
    }
    Ok(text)
}

#[cfg(not(windows))]
fn run(_: &Paths, _: &Installed, _: &Model, _: &[i16], _: &str, _: &Path, _: &std::sync::atomic::AtomicBool) -> Result<String> {
    bail!("Dictation is only available on Windows for now.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_file_is_a_plain_wav() {
        let w = wav(&[0, 1, -1, i16::MAX]);
        assert_eq!(w.len(), 44 + 8);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(w[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 8);
        assert_eq!(&w[46..48], &1i16.to_le_bytes());
    }

    #[test]
    fn the_text_is_one_clean_line() {
        assert_eq!(clean(" Hello there.\n How are you?\n"), "Hello there. How are you?");
        assert_eq!(clean("[BLANK_AUDIO]\n"), "");
        assert_eq!(clean(" (silence) [Music] Yes. \u{7}\n"), "Yes.");
        assert_eq!(clean(&"word ".repeat(5_000)).chars().count(), MAX_TEXT);
    }

    #[test]
    fn only_plain_language_codes_are_accepted() {
        for ok in ["auto", "en", "pt", "haw"] {
            assert!(valid_language(ok), "{ok}");
        }
        for bad in ["", "e", "EN", "en-US", "--help", "a b", "english"] {
            assert!(!valid_language(bad), "{bad}");
        }
    }

    #[test]
    fn recordings_out_of_range_are_refused_before_anything_runs() {
        let paths = Paths::new(std::env::temp_dir().join("locruss-speech-test-none"));
        let engine = Installed {
            id: ENGINE.into(),
            version: "x".into(),
            bin_dir: paths.root.clone(),
            installed_at: String::new(),
            devices: vec![],
            files: vec![],
        };
        let short = transcribe(&paths, &engine, &MODELS[0], &[0; 100], "auto", &AtomicBool::new(false)).unwrap_err().to_string();
        assert!(short.contains("too short"), "{short}");
        let long = transcribe(&paths, &engine, &MODELS[0], &vec![0; RATE * MAX_SECONDS + 1], "auto", &AtomicBool::new(false)).unwrap_err().to_string();
        assert!(long.contains("longer than"), "{long}");
        let lang = transcribe(&paths, &engine, &MODELS[0], &vec![0; RATE], "--x", &AtomicBool::new(false)).unwrap_err().to_string();
        assert!(lang.contains("language"), "{lang}");
    }

    /// Developer check with a real engine and model (offline; needs dictation set up):
    /// `LOCRUSS_SPEECH_ROOT=<data folder> LOCRUSS_SPEECH_PCM=<file of 16 kHz 16-bit samples> cargo test --lib real_recording -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_recording_through_the_sandbox() {
        let paths = Paths::new(PathBuf::from(std::env::var("LOCRUSS_SPEECH_ROOT").expect("set LOCRUSS_SPEECH_ROOT")));
        let raw = std::fs::read(std::env::var("LOCRUSS_SPEECH_PCM").expect("set LOCRUSS_SPEECH_PCM")).unwrap();
        let pcm: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let engine = crate::engine::installed(&paths, ENGINE).expect("the speech engine is not installed");
        for m in MODELS.iter().filter(|m| is_downloaded(&paths, m)) {
            let start = Instant::now();
            let text = transcribe(&paths, &engine, m, &pcm, &std::env::var("LOCRUSS_SPEECH_LANG").unwrap_or("auto".into()), &AtomicBool::new(false)).unwrap();
            println!("{} ({:.1} s of sound, {:.1} s): {text}", m.id, pcm.len() as f32 / RATE as f32, start.elapsed().as_secs_f32());
        }
        let left = std::fs::read_dir(paths.folder("images")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("work-speech-")).count();
        assert_eq!(left, 0, "the recording must not be kept");
    }
}
