//! Carrying an install over from the app's earlier name, Lychnos.
//!
//! Nothing here runs on its own: the window asks first ("Lychnos is now Locruss"), and Locruss works
//! from a data folder that still has the old name for as long as the user likes. Data is only ever
//! renamed, never copied, merged or deleted, and every step can be repeated or undone (`go_back`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::paths::{self, DATA_DIR, MARKER, OLD_CONFIG_DIR, OLD_DATA_DIR, OLD_IDENTIFIER, OLD_MARKER};

const OLD_EXE: &str = "lychnos.exe";
/// Lychnos's notes of where the data folder is.
const NOTES: [&str; 3] = ["location.json", "location.txt", "location-preview.json"];

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The Lychnos program is still installed next to Locruss.
    pub old_program: bool,
    /// The data folder still has Lychnos's name or mark.
    pub old_data: bool,
    /// Lychnos's own small settings (where the data folder is, the window's cache) are still there.
    pub old_settings: bool,
}

impl Status {
    pub fn pending(&self) -> bool {
        self.old_program || self.old_data || self.old_settings
    }
}

pub fn status(root: Option<&Path>) -> Status {
    Status {
        old_program: old_program_dir().is_some(),
        old_data: root.is_some_and(has_old_name),
        old_settings: old_config_dir().is_some_and(|d| NOTES.iter().any(|f| d.join(f).exists())) || old_caches().iter().any(|d| d.exists()),
    }
}

fn has_old_name(root: &Path) -> bool {
    root.join(OLD_MARKER).is_file() || named(root, OLD_DATA_DIR)
}

fn named(p: &Path, name: &str) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
}

fn old_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(OLD_CONFIG_DIR))
}

/// The old window's cache folders (named after the old app identifier).
fn old_caches() -> Vec<PathBuf> {
    [dirs::data_local_dir(), dirs::config_dir()].into_iter().flatten().map(|b| b.join(OLD_IDENTIFIER)).collect()
}

/// Where Lychnos is installed, if it still is: the folder its installer recorded (or its default
/// one), and only when it holds both the program and its uninstaller. Never Locruss's own folder.
fn old_program_dir() -> Option<PathBuf> {
    let mine = paths::program_dir();
    let mut places = Vec::new();
    #[cfg(windows)]
    places.extend(recorded_install_dir());
    places.extend(dirs::data_local_dir().map(|d| d.join("Lychnos")));
    places.into_iter().find(|d| {
        d.join(OLD_EXE).is_file()
            && d.join("uninstall.exe").is_file()
            && mine.as_ref().is_none_or(|m| m.to_string_lossy().to_lowercase() != d.to_string_lossy().to_lowercase())
    })
}

/// The uninstaller is only run from inside this user's own profile, where no other account can change
/// it (owning a file elsewhere doesn't stop someone with write access from replacing its contents).
/// Never through a link or from a network folder.
fn safe_to_run_from(dir: &Path) -> bool {
    let un = dir.join("uninstall.exe");
    !paths::is_link(dir) && !paths::is_link(&un) && !paths::is_network_path(dir) && paths::inside_user_profile(dir)
}

#[cfg(windows)]
fn recorded_install_dir() -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let key: Vec<u16> = "Software\\lychnos\\Lychnos\0".encode_utf16().collect();
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if r.is_err() {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    let text = String::from_utf16_lossy(&buf[..len]);
    let text = text.trim().trim_matches('"');
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// Removes the Lychnos program with its own uninstaller, run the quiet way ("/P"): every released
/// Lychnos uninstaller keeps the user's data in that mode. Waits until the program file is gone.
pub fn remove_old_program() -> Result<()> {
    let Some(dir) = old_program_dir() else { return Ok(()) };
    if !safe_to_run_from(&dir) {
        bail!(
            "Lychnos is installed outside your user folder ({}), so Locruss won't run its uninstaller. \
             Remove Lychnos in Windows Settings → Apps (keep your data when asked), then try again.",
            dir.display()
        );
    }
    let mut cmd = std::process::Command::new(dir.join("uninstall.exe"));
    cmd.arg("/P").current_dir(std::env::temp_dir());
    cmd.status().with_context(|| format!("cannot run the Lychnos uninstaller in {}", dir.display()))?;
    // The uninstaller carries on from a copy of itself, so its end isn't the end of the work.
    let start = Instant::now();
    while dir.join(OLD_EXE).exists() {
        if start.elapsed() > Duration::from_secs(90) {
            bail!("Lychnos is still installed in {}. Close Lychnos if it is open, then try again.", dir.display());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

/// Gives the data folder Locruss's name and mark. Returns where the data is afterwards.
/// A folder the user named themselves keeps its name; only the mark changes.
pub fn rename_data(root: &Path) -> Result<PathBuf> {
    rename_folder(root, OLD_DATA_DIR, DATA_DIR, OLD_MARKER, MARKER)
}

/// The reverse of `rename_data`, for going back to Lychnos.
pub fn restore_data_name(root: &Path) -> Result<PathBuf> {
    rename_folder(root, DATA_DIR, OLD_DATA_DIR, MARKER, OLD_MARKER)
}

fn rename_folder(root: &Path, from: &str, to: &str, from_mark: &str, to_mark: &str) -> Result<PathBuf> {
    if !paths::is_data_folder(root) {
        bail!("{} is not marked as a data folder, so it was left as it is", root.display());
    }
    if paths::is_link(root) {
        bail!("{} is a link, so it was left as it is", root.display());
    }
    let mut now = root.to_path_buf();
    if named(root, from) {
        let target = root.with_file_name(to);
        // (Asked without following links: a link of that name is in the way too.)
        if fs::symlink_metadata(&target).is_ok() {
            // Two folders: never merged and never deleted. The one in use stays in use.
            bail!(
                "A folder named {to} already exists next to your data ({}), so your data folder kept its name. \
                 Move or rename that other folder, then try again.",
                target.display()
            );
        }
        fs::rename(root, &target).with_context(|| {
            format!("cannot rename {} (a file in it may be open in another program; close it and try again)", root.display())
        })?;
        now = target;
    }
    // The mark: if it can't be renamed now, the folder still counts as renamed (both marks are
    // recognised everywhere), and the next try finishes it. Failing here would leave the caller
    // pointing at a folder that no longer exists.
    let (old, new) = (now.join(from_mark), now.join(to_mark));
    if old.is_file() {
        if new.exists() {
            let _ = fs::remove_file(&old);
        } else if fs::rename(&old, &new).is_err() {
            // At least the new mark must be there: the app the folder is for only knows its own.
            let _ = fs::write(&new, "This folder holds chats, models and settings.\n");
        }
    }
    Ok(now)
}

/// Removes Lychnos's own small settings: its note of where the data folder is, and its window's
/// cache. (Locruss has written its own note by now.) Nothing of the user's is in either.
pub fn remove_old_settings() -> Result<()> {
    if let Some(dir) = old_config_dir() {
        for f in NOTES {
            if dir.join(f).exists() {
                fs::remove_file(dir.join(f)).with_context(|| format!("cannot remove {}", dir.join(f).display()))?;
            }
        }
        let _ = fs::remove_dir(&dir); // only if that leaves it empty: anything else there isn't ours

    }
    for dir in old_caches() {
        if dir.exists() {
            fs::remove_dir_all(&dir).with_context(|| format!("cannot remove {} (is Lychnos still open?)", dir.display()))?;
        }
    }
    #[cfg(windows)]
    crate::sandbox::remove_old_profiles();
    Ok(())
}

pub struct WentBack {
    pub root: PathBuf,
    /// Lychnos is still installed, so it can simply be opened again.
    pub old_program: bool,
}

/// Puts everything back the way Lychnos expects it: the data folder's name and mark, and Lychnos's
/// note of where it is. Locruss's own note is removed, so its uninstaller finds no data to ask about.
pub fn go_back(root: &Path) -> Result<WentBack> {
    // Lychnos's note is written first, for where the data will be: if that can't be done, nothing has
    // been renamed yet.
    let dir = old_config_dir().context("no settings folder on this system")?;
    fs::create_dir_all(&dir)?;
    let note_file = dir.join("location.json");
    let before = fs::read(&note_file).ok();
    let target = if named(root, DATA_DIR) { root.with_file_name(OLD_DATA_DIR) } else { root.to_path_buf() };
    let note = serde_json::json!({ "root": target });
    paths::write_atomic(&note_file, serde_json::to_string_pretty(&note)?.as_bytes())?;
    let root = match restore_data_name(root) {
        Ok(now) => now,
        Err(e) => {
            // Nothing was renamed: Lychnos's note goes back to exactly what it was (or away again).
            match before {
                Some(bytes) => drop(paths::write_atomic(&note_file, &bytes)),
                None => drop(fs::remove_file(&note_file)),
            }
            return Err(e);
        }
    };
    paths::remove_config();
    Ok(WentBack { root, old_program: old_program_dir().is_some() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("locruss-rebrand-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn old_data(base: &Path) -> PathBuf {
        let root = base.join(OLD_DATA_DIR);
        fs::create_dir_all(root.join("chats")).unwrap();
        fs::write(root.join(OLD_MARKER), "x").unwrap();
        fs::write(root.join("chats").join("a.json"), "{\"title\":\"kept\"}").unwrap();
        root
    }

    #[test]
    fn data_is_renamed_and_can_go_back_with_nothing_lost() {
        let base = temp("there-and-back");
        let root = old_data(&base);
        assert!(has_old_name(&root));
        let new = rename_data(&root).unwrap();
        assert_eq!(new, base.join(DATA_DIR));
        assert!(!root.exists() && new.join(MARKER).is_file() && !new.join(OLD_MARKER).exists());
        assert_eq!(fs::read_to_string(new.join("chats").join("a.json")).unwrap(), "{\"title\":\"kept\"}");
        assert!(!has_old_name(&new));
        // Doing it again changes nothing.
        assert_eq!(rename_data(&new).unwrap(), new);
        let back = restore_data_name(&new).unwrap();
        assert_eq!(back, root);
        assert!(back.join(OLD_MARKER).is_file() && !back.join(MARKER).exists() && !new.exists());
        assert_eq!(fs::read_to_string(back.join("chats").join("a.json")).unwrap(), "{\"title\":\"kept\"}");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn two_folders_are_never_merged_or_deleted() {
        let base = temp("both");
        let root = old_data(&base);
        let other = base.join(DATA_DIR);
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("mine.txt"), "other").unwrap();
        assert!(rename_data(&root).is_err());
        assert!(root.join(OLD_MARKER).is_file() && root.join("chats").join("a.json").is_file());
        assert_eq!(fs::read_to_string(other.join("mine.txt")).unwrap(), "other");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_with_its_own_name_keeps_it_and_an_unmarked_one_is_left() {
        let base = temp("own-name");
        let root = base.join("MyAI");
        fs::create_dir_all(&root).unwrap();
        assert!(rename_data(&root).is_err(), "not marked: not touched");
        fs::write(root.join(OLD_MARKER), "x").unwrap();
        assert_eq!(rename_data(&root).unwrap(), root);
        assert!(root.join(MARKER).is_file() && !root.join(OLD_MARKER).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_open_stops_the_rename_and_leaves_everything() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = temp("in-use");
        let root = old_data(&base);
        // Opened the way a program that doesn't share a file does.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(root.join("chats").join("a.json")).unwrap();
        assert!(rename_data(&root).is_err());
        assert!(root.join(OLD_MARKER).is_file() && !base.join(DATA_DIR).exists());
        drop(held);
        assert_eq!(rename_data(&root).unwrap(), base.join(DATA_DIR)); // "Try again" then works
        let _ = fs::remove_dir_all(&base);
    }
}
