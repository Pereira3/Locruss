//! Resumable file downloads with progress reporting and cancellation.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;

/// Sent to the UI as the `progress` event.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// Which task this is, e.g. "model:qwen3-8b" or "engine:llama-vulkan".
    pub task: String,
    /// Human-readable step, e.g. "Downloading" or "Extracting".
    pub stage: String,
    pub received: u64,
    pub total: u64,
    pub done: bool,
    pub error: Option<String>,
}

pub fn emit(app: &AppHandle, task: &str, stage: &str, received: u64, total: u64) {
    let _ = app.emit(
        "progress",
        Progress {
            task: task.into(),
            stage: stage.into(),
            received,
            total,
            done: false,
            error: None,
        },
    );
}

pub fn emit_end(app: &AppHandle, task: &str, error: Option<String>) {
    let _ = app.emit(
        "progress",
        Progress {
            task: task.into(),
            stage: if error.is_some() { "Failed".into() } else { "Done".into() },
            received: 0,
            total: 0,
            done: true,
            error,
        },
    );
}

#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cancelled")
    }
}
impl std::error::Error for Cancelled {}

/// Downloads `url` to `dest`. Data goes to `dest.part` first, so an interrupted download
/// resumes where it stopped and a half-downloaded file is never mistaken for a complete one.
/// When the source publishes the file's SHA-256 (`sha256`), the result is verified against it
/// and deleted if it does not match.
pub async fn download(
    app: &AppHandle,
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    task: &str,
    stage: &str,
    sha256: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).await?;
    }
    let mut have = fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);

    // Some networks cut a new connection now and then: a connection that could not be made is
    // tried again twice before giving up (nothing has been received at that point).
    let mut tries = 0;
    let resp = loop {
        let mut req = http.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        match req.send().await {
            Ok(resp) => break resp,
            Err(e) if e.is_connect() && tries < 2 && !cancel.load(Ordering::Relaxed) => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e).with_context(|| format!("cannot reach {url}")),
        }
    };
    let status = resp.status();
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        // The partial file is already complete.
    } else if !status.is_success() {
        bail!("download failed: HTTP {status} for {url}");
    }
    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
    if !resumed && status != reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        have = 0; // server ignored the range: start over
    }
    let total = if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        have
    } else {
        resp.content_length().map(|l| l + have).unwrap_or(0)
    };

    if status != reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        // Don't start filling the disk with something that won't fit (keep 1 GB spare).
        if let Some(free) = free_space(dest) {
            let needed = total.saturating_sub(have) + (1 << 30);
            if total > 0 && needed > free {
                bail!(
                    "not enough free disk space: this download needs {:.1} GB and {:.1} GB is free",
                    (total - have) as f64 / GB,
                    free as f64 / GB
                );
            }
        }
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .await
            .with_context(|| format!("cannot write {}", part.display()))?;

        let mut stream = resp.bytes_stream();
        let mut received = have;
        let mut last = Instant::now() - Duration::from_secs(1);
        emit(app, task, stage, received, total);
        let mut idle = Duration::ZERO;
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.flush().await?;
                return Err(Cancelled.into());
            }
            // Wait in short steps, so Cancel works even when the connection has stalled.
            let chunk = match tokio::time::timeout(Duration::from_secs(1), stream.next()).await {
                Err(_) => {
                    idle += Duration::from_secs(1);
                    if idle >= Duration::from_secs(90) {
                        file.flush().await?;
                        bail!("the download stalled (no data for 90 seconds); try again to resume");
                    }
                    continue;
                }
                Ok(None) => break,
                Ok(Some(chunk)) => chunk,
            };
            idle = Duration::ZERO;
            let chunk = chunk.context("connection lost during download (it will resume next time)")?;
            file.write_all(&chunk).await?;
            received += chunk.len() as u64;
            if last.elapsed() >= Duration::from_millis(250) {
                emit(app, task, stage, received, total);
                last = Instant::now();
            }
        }
        file.flush().await?;
        drop(file);
        if total > 0 && received < total {
            bail!("download incomplete ({received} of {total} bytes); try again to resume");
        }
    }

    if let Some(expected) = sha256 {
        let actual = hash_file(app, &part, task, "Verifying the download", cancel).await?;
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = fs::remove_file(&part).await;
            bail!(
                "the downloaded file is damaged or was altered (its fingerprint does not match the one published \
                 by the source), so it was deleted. Please try again."
            );
        }
    }

    if dest.exists() {
        fs::remove_file(dest).await?;
    }
    fs::rename(&part, dest).await?;
    Ok(())
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Free bytes on the disk that holds `path` (the disk with the longest matching mount point).
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    // By whole folder names ("/mnt/data2" is not on the disk at "/mnt/data"); Windows does not
    // tell upper from lower case in them.
    let lower = |p: &Path| std::path::PathBuf::from(if cfg!(windows) { p.to_string_lossy().to_lowercase() } else { p.to_string_lossy().to_string() });
    let target = lower(path);
    disks
        .list()
        .iter()
        .filter(|d| target.starts_with(lower(d.mount_point())))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// SHA-256 of a file, as lowercase hex, with "Verifying" progress. Runs after the download
/// (rather than while streaming) so it also covers downloads resumed from an earlier session.
pub async fn hash_file(app: &AppHandle, path: &Path, task: &str, stage: &str, cancel: Arc<AtomicBool>) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let (app, path, task, stage) = (app.clone(), path.to_path_buf(), task.to_string(), stage.to_string());
    tokio::task::spawn_blocking(move || -> Result<String> {
        let mut file = std::fs::File::open(&path)?;
        let total = file.metadata()?.len();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 4 << 20];
        let (mut done, mut last) = (0u64, Instant::now());
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled.into());
            }
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            done += n as u64;
            if last.elapsed() >= Duration::from_millis(250) {
                emit(&app, &task, &stage, done, total);
                last = Instant::now();
            }
        }
        Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })
    .await?
}

#[cfg(test)]
mod tests {
    #[test]
    fn sha256_hex_format() {
        use sha2::{Digest, Sha256};
        let hex: String = Sha256::digest(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
