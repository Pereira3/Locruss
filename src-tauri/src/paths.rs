//! Where the app keeps its data.
//!
//! Everything the app creates lives under one user-chosen "data folder" (default
//! `%LOCALAPPDATA%\LocrussData`), marked by a `.locruss` file. Outside it there is only a tiny
//! pointer that remembers where that folder is: `%APPDATA%\Locruss\location.json`, plus a
//! plain-text copy (`location.txt`) that the Windows uninstaller can read.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// The user-facing data subfolders. Each one can be opened or wiped from Settings.
pub const FOLDERS: &[(&str, &str)] = &[
    ("chats", "Chats (with their files and created images)"),
    ("images", "Image and dictation work files (temporary)"),
    ("uploads", "Attachments not sent yet"),
    ("models", "Models"),
    ("engines", "AI engines"),
    ("logs", "Logs"),
];

/// Marks a folder as Locruss's own data folder. Nothing is ever deleted from a folder without it.
pub const MARKER: &str = ".locruss";

/// Names from when the app was called Lychnos. An install carried over from then may still have
/// them: they are recognised everywhere, and renamed only when the user agrees (see `rebrand`).
pub const OLD_MARKER: &str = ".lychnos";
pub const OLD_CONFIG_DIR: &str = "Lychnos";
pub const OLD_DATA_DIR: &str = "LychnosData";
pub const OLD_IDENTIFIER: &str = "com.lychnos.app";

#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    pub fn chats(&self) -> PathBuf {
        self.folder("chats")
    }
    pub fn models(&self) -> PathBuf {
        self.folder("models")
    }
    pub fn engines(&self) -> PathBuf {
        self.folder("engines")
    }
    pub fn logs(&self) -> PathBuf {
        self.folder("logs")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn ensure(&self) -> Result<()> {
        // Outside the user profile (e.g. D:\), folders inherit permissions that let other accounts on
        // the PC read chats and replace the engine program. So there:
        // - a folder created by someone else (e.g. a pre-planted D:\LocrussData) is never used;
        // - on every start the folder is locked to this user (plus SYSTEM and Administrators),
        //   replacing its whole access list.
        // On Linux a home folder is often open to the PC's other accounts, so the same is done
        // wherever the folder is.
        let outside = cfg!(unix) || !inside_user_profile(&self.root);
        if outside && self.root.exists() {
            require_owned_by_me(&self.root)?;
        }
        fs::create_dir_all(&self.root).with_context(|| format!("cannot create {}", self.root.display()))?;
        if outside {
            restrict_to_current_user(&self.root)?;
        }
        for (name, _) in FOLDERS {
            fs::create_dir_all(self.folder(name))
                .with_context(|| format!("cannot create {}", self.folder(name).display()))?;
        }
        let marker = self.root.join(MARKER);
        // A folder still carrying the old mark keeps it until the user agrees to the rename.
        if !marker.exists() && !self.root.join(OLD_MARKER).exists() {
            fs::write(&marker, "This folder holds Locruss data (chats, models, settings).\n")?;
        }
        Ok(())
    }
}

/// Compares real locations (so a link inside the profile pointing to D: counts as outside).
/// If the folder doesn't exist yet it counts as outside, so it gets locked when created.
pub fn inside_user_profile(p: &Path) -> bool {
    match (fs::canonicalize(p), dirs::home_dir().and_then(|h| fs::canonicalize(h).ok())) {
        (Ok(real), Some(home)) => normalize(&real).starts_with(normalize(&home)),
        _ => false,
    }
}

/// Accounts allowed to own Locruss's data and engine files: this user, SYSTEM, Administrators.
#[cfg(windows)]
pub fn require_owned_by_me(path: &Path) -> Result<()> {
    let owner = win::owner_sid(path)?;
    let me = win::current_user_sid()?;
    if owner != me && owner != "S-1-5-18" && owner != "S-1-5-32-544" {
        bail!(
            "{} was created by another Windows account, so Locruss won't use it (it could contain files \
             planted by that account). Choose another folder.",
            path.display()
        );
    }
    Ok(())
}

/// On Linux: this user, or the system's administrator account.
#[cfg(unix)]
pub fn require_owned_by_me(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let owner = fs::symlink_metadata(path)?.uid();
    if owner != unsafe { libc::geteuid() } && owner != 0 {
        bail!(
            "{} was created by another account of this PC, so Locruss won't use it (it could contain files \
             planted by that account). Choose another folder.",
            path.display()
        );
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub fn require_owned_by_me(_path: &Path) -> Result<()> {
    Ok(())
}

/// `require_owned_by_me` for a folder and everything inside it. Links (symlinks, junctions) are
/// refused rather than followed: Locruss never creates them, so one there was put by someone else.
pub fn require_tree_owned_by_me(dir: &Path) -> Result<()> {
    const MAX_ENTRIES: usize = 20_000;
    let mut seen = 0usize;
    if is_link(dir) {
        bail!("{} is a link, which Locruss never creates; it won't use this folder", dir.display());
    }
    let mut stack = vec![dir.to_path_buf()];
    require_owned_by_me(dir)?;
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).with_context(|| format!("cannot read {}", d.display()))? {
            let entry = entry?;
            seen += 1;
            if seen > MAX_ENTRIES {
                bail!("{} has too many files to check", dir.display());
            }
            let p = entry.path();
            let ft = entry.file_type()?;
            if ft.is_symlink() {
                bail!("{} is a link, which Locruss never creates; it won't use this folder", p.display());
            }
            require_owned_by_me(&p)?;
            if ft.is_dir() {
                stack.push(p);
            }
        }
    }
    Ok(())
}

/// Gives full access to this user, SYSTEM and Administrators only: the folder's whole access list
/// is replaced (no inherited or leftover entries), and subfolders follow.
#[cfg(windows)]
fn restrict_to_current_user(dir: &Path) -> Result<()> {
    win::set_private_dacl(dir).with_context(|| {
        format!("could not restrict access to {}; choose a folder inside your user profile instead", dir.display())
    })
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{bail, Result};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW,
        SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, SET_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID,
        TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn sid_to_string(sid: PSID) -> Result<String> {
        let mut s = PWSTR::null();
        unsafe {
            ConvertSidToStringSidW(sid, &mut s)?;
            let out = s.to_string()?;
            let _ = LocalFree(Some(HLOCAL(s.0 as _)));
            Ok(out)
        }
    }

    pub fn current_user_sid() -> Result<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let mut len = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            // u64 elements: correctly aligned for the TOKEN_USER structure read below.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            let res = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as _), len, &mut len);
            let _ = CloseHandle(token);
            res?;
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            sid_to_string(user.User.Sid)
        }
    }

    pub fn owner_sid(path: &Path) -> Result<String> {
        let name = wide(path);
        let mut owner = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let err = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(name.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                &mut sd,
            )
        };
        if err.0 != 0 {
            bail!("cannot read the owner of {} (error {})", path.display(), err.0);
        }
        let out = sid_to_string(owner);
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sd.0 as _)));
        }
        out
    }

    /// Replaces the folder's access list with: this user, SYSTEM, Administrators (full control,
    /// inherited by everything inside), and blocks inheritance from the parent folder.
    pub fn set_private_dacl(dir: &Path) -> Result<()> {
        let me = current_user_sid()?;
        let sids: Vec<Vec<u16>> = [me.as_str(), "S-1-5-18", "S-1-5-32-544"]
            .iter()
            .map(|s| s.encode_utf16().chain(std::iter::once(0)).collect())
            .collect();
        let mut psids: Vec<PSID> = Vec::new();
        for s in &sids {
            let mut p = PSID::default();
            unsafe { ConvertStringSidToSidW(PCWSTR(s.as_ptr()), &mut p)? };
            psids.push(p);
        }
        let entries: Vec<EXPLICIT_ACCESS_W> = psids
            .iter()
            .map(|sid| EXPLICIT_ACCESS_W {
                grfAccessPermissions: FILE_ALL_ACCESS.0,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_UNKNOWN,
                    ptstrName: PWSTR(sid.0 as *mut u16),
                    ..Default::default()
                },
            })
            .collect();
        let mut acl: *mut ACL = std::ptr::null_mut();
        let err = unsafe { SetEntriesInAclW(Some(&entries), None, &mut acl) };
        let result = if err.0 != 0 {
            Err(anyhow::anyhow!("cannot build the access list (error {})", err.0))
        } else {
            let name = wide(dir);
            let err = unsafe {
                SetNamedSecurityInfoW(
                    PCWSTR(name.as_ptr()),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(acl),
                    None,
                )
            };
            if err.0 != 0 {
                Err(anyhow::anyhow!("cannot set the access list (error {})", err.0))
            } else {
                Ok(())
            }
        };
        unsafe {
            if !acl.is_null() {
                let _ = LocalFree(Some(HLOCAL(acl as _)));
            }
            for p in psids {
                let _ = LocalFree(Some(HLOCAL(p.0 as _)));
            }
        }
        result
    }
}

/// On Linux: only this user can open the folder, whatever is inside it.
#[cfg(unix)]
fn restrict_to_current_user(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).with_context(|| format!("Locruss cannot make {} private to you (the folder is not yours, or its disk does not keep permissions). Choose another folder", dir.display()))
}

#[cfg(not(any(windows, unix)))]
fn restrict_to_current_user(_dir: &Path) -> Result<()> {
    Ok(())
}

/// Network folders are refused: others may be able to change the engine program stored there,
/// and Windows would send your login credentials to that server.
#[cfg(windows)]
pub(crate) fn is_network_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    if s.starts_with(r"\\") || s.starts_with("//") {
        return true;
    }
    let Some(drive) = s.get(..2).filter(|d| d.ends_with(':')) else { return false };
    let wide: Vec<u16> = format!("{drive}\\").encode_utf16().chain([0]).collect();
    // 4 = DRIVE_REMOTE
    unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) == 4 }
}

/// On Linux: whether the folder is on a disk of another computer, from the system's list of
/// mounted disks.
#[cfg(not(windows))]
pub(crate) fn is_network_path(p: &Path) -> bool {
    fs::read("/proc/self/mounts").is_ok_and(|mounts| on_network_mount(&String::from_utf8_lossy(&mounts), &fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())))
}

/// Whether `path` lies on a network disk according to a list of mounts ("device folder kind …").
#[cfg(any(not(windows), test))]
fn on_network_mount(mounts: &str, path: &Path) -> bool {
    // The mount that holds the path is the one with the longest folder that contains it.
    let mut best: Option<(usize, &str)> = None;
    for line in mounts.lines() {
        let mut f = line.split_whitespace();
        let (Some(_), Some(folder), Some(kind)) = (f.next(), f.next(), f.next()) else { continue };
        let folder = unescape_mount(folder);
        if path.starts_with(&folder) && best.is_none_or(|(len, _)| folder.len() >= len) {
            best = Some((folder.len(), kind));
        }
    }
    best.is_some_and(|(_, kind)| {
        matches!(kind, "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "ncpfs" | "afs" | "ceph" | "glusterfs" | "lustre" | "davfs" | "ocfs2" | "gfs2" | "beegfs")
            || ["fuse.sshfs", "fuse.rclone", "fuse.davfs", "fuse.gvfsd", "fuse.s3fs", "fuse.glusterfs", "fuse.kio-fuse", "fuse.curlftpfs", "fuse.gcsfuse"].iter().any(|k| kind.starts_with(k))
    })
}

/// A folder's name as the list of mounts writes it: a space, tab, new line or backslash is
/// written as a backslash and three digits ("\\040" for a space).
#[cfg(any(not(windows), test))]
fn unescape_mount(text: &str) -> String {
    let b = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let code = (b[i] == b'\\').then(|| text.get(i + 1..i + 4)).flatten().filter(|d| d.bytes().all(|c| (b'0'..=b'7').contains(&c))).and_then(|d| u8::from_str_radix(d, 8).ok());
        match code {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn is_data_folder(root: &Path) -> bool {
    root.join(MARKER).is_file() || root.join(OLD_MARKER).is_file()
}

/// Marked with Locruss's own mark (not just the old one). Locruss's uninstaller only ever offers to
/// delete such a folder, so data that Lychnos may still be using is never offered.
pub fn is_locruss_data_folder(root: &Path) -> bool {
    root.join(MARKER).is_file()
}

#[derive(Serialize, Deserialize)]
struct Location {
    root: PathBuf,
}

/// Folder (under %APPDATA%) holding the pointer file.
const CONFIG_DIR: &str = "Locruss";
/// Default data folder name (under %LOCALAPPDATA%). Deliberately NOT "Locruss": the installer
/// puts the program itself in %LOCALAPPDATA%\Locruss, and data must never live in the program
/// folder (uninstalling would delete it).
pub const DATA_DIR: &str = "LocrussData";

/// Set by `--first-run-preview`: the app behaves as on a brand-new PC (welcome screen), using a
/// separate pointer file that is reset at every start, so the real setup is never touched.
static PREVIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn enable_first_run_preview() {
    PREVIEW.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(f) = pointer_file() {
        let _ = fs::remove_file(f);
    }
}

pub fn is_preview() -> bool {
    PREVIEW.load(std::sync::atomic::Ordering::Relaxed)
}

/// The folder holding the pointer file (`%APPDATA%\Locruss`).
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(CONFIG_DIR))
}

fn pointer_file() -> Option<PathBuf> {
    let name = if is_preview() { "location-preview.json" } else { "location.json" };
    config_dir().map(|d| d.join(name))
}

pub fn default_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(DATA_DIR)
}

/// The folder the program is installed in; never usable as (or inside) the data folder.
pub fn program_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// A data folder must be named "LocrussData" (the UI creates it inside the folder the user
/// picks) or already be marked as one, and must not be inside the program folder.
pub fn check_root(root: &Path) -> Result<()> {
    let named = root
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(DATA_DIR) || n.to_string_lossy().eq_ignore_ascii_case(OLD_DATA_DIR));
    if !named && !is_data_folder(root) {
        bail!("The data folder must be a folder named {DATA_DIR} (Locruss creates it inside the folder you pick).");
    }
    if is_network_path(root) {
        bail!("Network folders can't be used for Locruss data. Choose a folder on this PC.");
    }
    if let Some(prog) = program_dir() {
        // Path::starts_with compares whole components, so "LocrussData" is not inside "Locruss".
        let (r, p) = (normalize(root), normalize(&prog));
        if r.starts_with(&p) || p.starts_with(&r) {
            bail!(
                "That folder contains the Locruss program itself ({}). Choose another folder, so uninstalling the app can never delete your data.",
                prog.display()
            );
        }
    }
    Ok(())
}

/// Lowercased on Windows, whose paths are case-insensitive.
fn normalize(p: &Path) -> PathBuf {
    if cfg!(windows) { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p.to_path_buf() }
}

/// The saved data folder, if the user already chose one.
pub fn load_root() -> Option<PathBuf> {
    let read = |file: PathBuf| -> Option<PathBuf> {
        let loc: Location = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
        Some(loc.root)
    };
    if let Some(root) = pointer_file().and_then(read) {
        return Some(or_renamed_sibling(root));
    }
    // An install carried over from Lychnos: its note of where the data is.
    if is_preview() {
        return None;
    }
    dirs::config_dir().map(|d| d.join(OLD_CONFIG_DIR).join("location.json")).and_then(read).map(or_renamed_sibling)
}

/// The folder a note names, or, when that folder is gone and the same data sits right next to it
/// under the app's other name, that one: a rename between the two names that was cut short (power
/// loss, or the note could not be written) must never end in an empty new folder.
fn or_renamed_sibling(root: PathBuf) -> PathBuf {
    if fs::symlink_metadata(&root).is_ok() {
        return root;
    }
    let other = match root.file_name().and_then(|n| n.to_str()) {
        Some(n) if n.eq_ignore_ascii_case(OLD_DATA_DIR) => DATA_DIR,
        Some(n) if n.eq_ignore_ascii_case(DATA_DIR) => OLD_DATA_DIR,
        _ => return root,
    };
    let sibling = root.with_file_name(other);
    if is_data_folder(&sibling) && !is_link(&sibling) { sibling } else { root }
}

pub fn save_root(root: &Path) -> Result<()> {
    let file = pointer_file().context("no config folder on this system")?;
    fs::create_dir_all(file.parent().unwrap())?;
    write_atomic(&file, serde_json::to_string_pretty(&Location { root: root.to_path_buf() })?.as_bytes())?;
    let _ = fs::remove_file(file.with_file_name("location.txt")); // used by older builds' uninstaller
    Ok(())
}

/// Write to a temp file and rename it, so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    // A unique temporary name: two saves of the same file at once can never mix their contents.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id() as u64 * 1_000_000 + n));
    let result = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
        f.write_all(data).with_context(|| format!("cannot write {}", tmp.display()))?;
        f.sync_all()?; // on disk before it replaces the old file, so a power cut can't leave it empty
        drop(f);
        fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp); // no leftovers when a save fails
    }
    result
}

pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Removes everything Locruss stored in its data folder: its own subfolders, settings and
/// marker, then the folder itself if that leaves it empty. Only names Locruss created are
/// touched, so other files a user may have put there survive. Refuses unmarked folders.
/// Returns true if the data folder itself was removed (false = it still holds other files).
pub fn remove_all_data(paths: &Paths) -> Result<bool> {
    if !is_data_folder(&paths.root) {
        bail!("{} is not marked as a Locruss data folder, so nothing was deleted", paths.root.display());
    }
    // Chats last: they are the one thing that can't be downloaded again, so if a file that is still
    // open stops this part-way, they are still there.
    let (chats, rest): (Vec<_>, Vec<_>) = FOLDERS.iter().partition(|(name, _)| *name == "chats");
    for (name, _) in rest.into_iter().chain(chats) {
        let p = paths.folder(name);
        if is_link(&p) {
            // A link to a folder elsewhere (e.g. models shared with another app): remove only the link.
            fs::remove_dir(&p).or_else(|_| fs::remove_file(&p)).with_context(|| format!("cannot remove the link {}", p.display()))?;
        } else if p.exists() {
            fs::remove_dir_all(&p).with_context(|| format!("cannot delete {}", p.display()))?;
        }
    }
    for f in [paths.settings_file(), paths.root.join(MARKER), paths.root.join(OLD_MARKER)] {
        let _ = fs::remove_file(f);
    }
    // Leftover temporary files from an interrupted settings save (settings.<n>.tmp).
    for entry in fs::read_dir(&paths.root)?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("settings.") && name.ends_with(".tmp") && entry.path().is_file() {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(fs::remove_dir(&paths.root).is_ok()) // only succeeds if empty
}

/// Removes the pointer files in %APPDATA%\Locruss (used when uninstalling everything).
pub fn remove_config() {
    if let Some(dir) = config_dir() {
        let _ = fs::remove_dir_all(dir);
    }
}

/// Removes the window's own cache (WebView2 profile), named after the app identifier. Only
/// possible while Locruss is closed (the uninstaller runs it then).
pub fn remove_window_cache() {
    const IDENTIFIER: &str = "com.locruss.app";
    for base in [dirs::data_local_dir(), dirs::config_dir()].into_iter().flatten() {
        let _ = fs::remove_dir_all(base.join(IDENTIFIER));
    }
}

/// Delete everything inside one of the data subfolders, keeping the subfolder itself.
/// Refuses anything that is not directly inside a marked Locruss data folder.
pub fn clear_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if !path.parent().is_some_and(is_data_folder) {
        bail!("{} is not inside a Locruss data folder, so nothing was deleted", path.display());
    }
    if is_link(path) {
        bail!(
            "{} is a link to a folder elsewhere (perhaps shared with another app), so Locruss won't empty it",
            path.display()
        );
    }
    for entry in fs::read_dir(path)?.flatten() {
        let p = entry.path();
        if is_link(&p) {
            fs::remove_dir(&p).or_else(|_| fs::remove_file(&p)) // remove the link, never its target
        } else if p.is_dir() {
            fs::remove_dir_all(&p)
        } else {
            fs::remove_file(&p)
        }
        .with_context(|| format!("cannot delete {}", p.display()))?;
    }
    Ok(())
}

/// A symbolic link or Windows junction (deleting through it would delete someone else's files).
pub fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    #[test]
    fn linux_network_disks_are_recognised() {
        let mounts = "/dev/sda2 / ext4 rw 0 0\nserver:/export /home/me/shared nfs4 rw 0 0\n//nas/tab /mnt/a\\011b cifs rw 0 0\n//nas/docs /mnt/My\\040Docs cifs rw 0 0\n/dev/sdb1 /home/me/shared/local ext4 rw 0 0\nme@host: /home/me/remote fuse.sshfs rw 0 0\n";
        let on = |p: &str| super::on_network_mount(mounts, std::path::Path::new(p));
        assert!(on("/home/me/shared/project") && on("/mnt/My Docs/a") && on("/home/me/remote/x") && on("/mnt/a\tb/x"));
        assert!(!on("/home/me/code") && !on("/home/me/shared/local/x") && !on("/home/me/sharedness"));
    }

    use super::*;

    #[test]
    fn a_rename_cut_short_still_finds_the_data() {
        let base = std::env::temp_dir().join(format!("locruss-sibling-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (old, new) = (base.join(OLD_DATA_DIR), base.join(DATA_DIR));
        fs::create_dir_all(&new).unwrap();
        // Not marked: never taken for the data.
        assert_eq!(or_renamed_sibling(old.clone()), old);
        fs::write(new.join(MARKER), "x").unwrap();
        assert_eq!(or_renamed_sibling(old.clone()), new, "the note names the old folder, the data is under the new name");
        assert_eq!(or_renamed_sibling(new.clone()), new, "a folder that exists is used as it is");
        // The other direction (going back was cut short).
        fs::rename(&new, &old).unwrap();
        assert_eq!(or_renamed_sibling(new.clone()), old);
        // Both exist: the one the note names stays in use, nothing is guessed.
        fs::create_dir_all(&new).unwrap();
        assert_eq!(or_renamed_sibling(new.clone()), new);
        // Any other folder name is left alone.
        assert_eq!(or_renamed_sibling(base.join("Elsewhere")), base.join("Elsewhere"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn never_uses_the_program_folder() {
        let prog = program_dir().unwrap();
        assert!(check_root(&prog).is_err());
        assert!(check_root(&prog.join("LocrussData")).is_err());
        assert!(check_root(&default_root()).is_ok());
        assert!(default_root().ends_with("LocrussData"));
    }

    #[test]
    fn data_folder_must_be_named_or_marked() {
        let tmp = std::env::temp_dir().join("locruss-paths-test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Documents")).unwrap();
        assert!(check_root(&tmp.join("LocrussData")).is_ok());
        assert!(check_root(&tmp.join("Documents")).is_err());
        fs::write(tmp.join("Documents").join(MARKER), "").unwrap();
        assert!(check_root(&tmp.join("Documents")).is_ok());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn never_deletes_outside_a_marked_folder() {
        let tmp = std::env::temp_dir().join("locruss-delete-test");
        let _ = fs::remove_dir_all(&tmp);

        // An unmarked folder that happens to contain a "models" folder: untouched.
        let other = Paths::new(tmp.join("Other"));
        fs::create_dir_all(other.models()).unwrap();
        fs::write(other.models().join("keep.txt"), "x").unwrap();
        assert!(remove_all_data(&other).is_err());
        assert!(clear_dir(&other.models()).is_err());
        assert!(other.models().join("keep.txt").exists());

        // A real data folder with a file of the user's: our files go, theirs stays.
        let data = Paths::new(tmp.join("LocrussData"));
        data.ensure().unwrap();
        fs::write(data.models().join("m.gguf"), "x").unwrap();
        fs::write(data.root.join("my-notes.txt"), "not ours").unwrap();
        assert!(!remove_all_data(&data).unwrap());
        assert!(data.root.join("my-notes.txt").exists());
        assert!(!data.models().exists() && !data.root.join(MARKER).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    /// A data subfolder that is a junction to another app's folder: never emptied through.
    #[cfg(windows)]
    #[test]
    fn never_deletes_through_a_folder_link() {
        let tmp = std::env::temp_dir().join("locruss-link-test");
        let _ = fs::remove_dir_all(&tmp);
        let shared = tmp.join("OtherAppModels");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("their-model.gguf"), "x").unwrap();
        let data = Paths::new(tmp.join("LocrussData"));
        data.ensure().unwrap();
        fs::remove_dir(data.models()).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(data.models())
            .arg(&shared)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "could not create a junction");
        assert!(clear_dir(&data.models()).is_err());
        assert!(shared.join("their-model.gguf").exists());
        remove_all_data(&data).unwrap();
        assert!(shared.join("their-model.gguf").exists(), "the other app's file must survive");
        assert!(!data.models().exists(), "the link itself is removed");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// The engine-folder check walks everything inside and refuses links instead of following them.
    #[cfg(windows)]
    #[test]
    fn tree_check_refuses_links() {
        let tmp = std::env::temp_dir().join("locruss-tree-test");
        let _ = fs::remove_dir_all(&tmp);
        let engine = tmp.join("engine");
        fs::create_dir_all(engine.join("sub")).unwrap();
        fs::write(engine.join("sub").join("lib.dll"), "x").unwrap();
        require_tree_owned_by_me(&engine).unwrap();
        let elsewhere = tmp.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(engine.join("sub").join("link"))
            .arg(&elsewhere)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "could not create a junction");
        assert!(require_tree_owned_by_me(&engine).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(all(test, windows))]
mod acl {
    use super::*;

    /// A data folder outside the user profile is restricted to this user, SYSTEM and Administrators.
    /// Touches C:\ : `cargo test --lib -- --ignored data_folder_outside_profile --nocapture`
    #[test]
    #[ignore]
    fn data_folder_outside_profile_is_private() {
        let base = PathBuf::from(r"C:\locruss-acl-test");
        let _ = fs::remove_dir_all(&base);
        let data = Paths::new(base.join("LocrussData"));
        data.ensure().unwrap();
        let out = std::process::Command::new("icacls").arg(&data.root).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("{text}");
        let entries = text.lines().filter(|l| l.contains(":(")).count();
        assert_eq!(entries, 3, "only this user, SYSTEM and Administrators: {text}");
        assert!(!text.contains("(I)"), "nothing inherited from C:: {text}");
        // Subfolders follow, and the folder is recognised as ours on the next start.
        let sub = std::process::Command::new("icacls").arg(data.models()).output().unwrap();
        let sub = String::from_utf8_lossy(&sub.stdout).to_string();
        assert_eq!(sub.lines().filter(|l| l.contains(":(")).count(), 3, "{sub}");
        require_owned_by_me(&data.root).unwrap();
        data.ensure().unwrap(); // second start: still fine
        let _ = fs::remove_dir_all(&base);
    }
}
