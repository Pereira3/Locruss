//! Changes to the files of a chat's project folder (the coding coworker's second step).
//!
//! The model proposes a change with one of two tools: `edit_file` (replace one piece of text in a
//! file) or `create_file` (a new file). A proposal is only prepared here: it is shown to the user
//! as a card and written when they apply it (or at once, in a chat where they switched automatic
//! approval on). Before a file is changed, a copy of it is kept in the chat's own folder in
//! Locruss's data, so every change can be undone without Git.
//!
//! Writing keeps the limits of reading (`project.rs`): only inside the project folder, never
//! through a link that leads out of it, never inside `.git` and similar folders, never a file that
//! usually holds passwords or keys. A file is only deleted or moved by a change of its own
//! (`delete_file`, `move_file`), which is always shown to the user first and can be undone like
//! the others.

use crate::paths::Paths;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// The largest file `create_file` writes.
const MAX_NEW_FILE_BYTES: usize = 200 * 1024;
/// The largest file `edit_file` leaves behind.
const MAX_EDITED_BYTES: usize = 2 * 1024 * 1024;
/// A card shows at most this many lines, each cut at `MAX_LINE_CHARS`.
const MAX_CARD_LINES: usize = 400;
const MAX_LINE_CHARS: usize = 2000;
/// Unchanged lines shown around each changed part.
const CONTEXT: usize = 3;

pub fn is_tool(name: &str) -> bool {
    matches!(name, "edit_file" | "create_file" | "delete_file" | "move_file")
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Change a text file of the project by replacing one piece of its text. Read the file first. old_text must be copied exactly from the file (without the line numbers read_file adds), including the spaces at the start of lines, and must be found only once in the file: include a few neighbouring lines if needed. The user sees the change and decides whether it is applied.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File, relative to the project folder, with forward slashes, e.g. src/main.rs" },
                        "old_text": { "type": "string", "description": "The exact text to replace, as it is in the file now" },
                        "new_text": { "type": "string", "description": "The text to put in its place (empty to remove old_text)" }
                    },
                    "required": ["path", "old_text", "new_text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "create_file",
                "description": "Create a new text file in the project. It must not exist yet (use edit_file to change a file). Keep it short: for a long file, create the beginning and add the rest with edit_file. The user sees the file and decides whether it is created.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "The new file, relative to the project folder, with forward slashes" },
                        "content": { "type": "string", "description": "The whole text of the new file" }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_file",
                "description": "Delete one text file of the project. Only when the user asked for that file to be deleted. The user sees it first and decides; it can be undone.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "The file to delete, relative to the project folder, with forward slashes" }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "move_file",
                "description": "Move or rename one text file of the project. Only when the user asked for it. The new place must not exist yet; its folders are made. Other files that name this one are not updated: change them with edit_file. The user sees it first and decides; it can be undone.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "The file as it is now, relative to the project folder, with forward slashes" },
                        "new_path": { "type": "string", "description": "Where it goes (folders and file name), relative to the project folder" }
                    },
                    "required": ["path", "new_path"]
                }
            }
        }
    ])
}

/// One line of a change card.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    /// " " unchanged, "+" added, "-" removed, "~" lines left out.
    pub kind: String,
    pub text: String,
    /// The line's number in the file before and after (0 when it is not there).
    pub old: u32,
    pub new: u32,
}

/// A change to one file, as shown on its card and kept with the chat.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub id: String,
    /// The file, relative to the project folder.
    pub path: String,
    /// A new file (otherwise an existing one was edited).
    pub created: bool,
    /// "" (a file edited or created), "delete" or "move".
    #[serde(default)]
    pub kind: String,
    /// For a move: where the file went, relative to the project folder.
    #[serde(default)]
    pub to: String,
    /// Folders made for this change (relative to the project folder, outermost first): undo
    /// removes those that are empty again.
    #[serde(default)]
    made_dirs: Vec<String>,
    /// "proposed", "applied", "rejected", "stopped" (the answer was stopped before the user chose) or "undone".
    pub status: String,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<DiffLine>,
    /// The card does not show every line of the change.
    pub cut: bool,
    /// What the file held once the change was written: undo only goes ahead if it still does.
    #[serde(default)]
    after_sha: String,
    /// The project folder the change was made in: undo only works there.
    #[serde(default)]
    root: String,
    pub time: String,
}

/// A change that was prepared and checked, and not written yet.
#[derive(Debug)]
pub struct Proposal {
    pub change: Change,
    real: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    /// For a move: where the file goes.
    to_real: Option<PathBuf>,
    /// Always shown to the user first, whatever the chat's automatic approval says: a file or
    /// folder whose name starts with a dot, a file that tools run (see `always_ask`), and every
    /// deletion and move.
    pub always_ask: bool,
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Files that tools run or take their orders from: a change to one is as good as a command, so
/// the user sees it first even in a chat that applies changes automatically. That is: anything
/// under a name that starts with a dot, build and package files, and scripts.
fn always_ask(path: &str) -> bool {
    const NAMES: [&str; 33] = [
        "package.json", "makefile", "gnumakefile", "build.rs", "cargo.toml", "setup.py", "setup.cfg", "pyproject.toml", "conftest.py",
        "noxfile.py", "tox.ini", "cmakelists.txt", "justfile", "taskfile.yml", "taskfile.yaml", "rakefile", "gemfile", "build.gradle",
        "build.gradle.kts", "settings.gradle", "settings.gradle.kts", "pom.xml", "composer.json", "deno.json", "deno.jsonc", "dockerfile",
        "docker-compose.yml", "docker-compose.yaml", "compose.yaml", "compose.yml", "build.zig", "meson.build", "wscript",
    ];
    const ENDINGS: [&str; 16] = [".sh", ".bash", ".zsh", ".bat", ".cmd", ".ps1", ".psm1", ".csproj", ".fsproj", ".vbproj", ".props", ".targets", ".mk", ".cmake", ".gradle", ".sln"];
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    // "vite.config.ts", "webpack.config.js", "gulpfile.js", "Gruntfile.js": run by the tool they configure.
    let config = [".js", ".cjs", ".mjs", ".ts", ".mts", ".cts"].iter().any(|e| name.strip_suffix(e).is_some_and(|stem| stem.ends_with(".config") || stem == "gulpfile" || stem == "gruntfile"));
    path.split('/').any(|part| part.starts_with('.')) || NAMES.contains(&name.as_str()) || ENDINGS.iter().any(|e| name.ends_with(e)) || config
}

fn new_change(root: &Path, path: String, created: bool, before: &str, after: &str) -> Result<Change> {
    let (lines, added, removed, cut) = diff(before, after);
    Ok(Change {
        id: crate::attach::new_id()?,
        path,
        created,
        status: "proposed".into(),
        added,
        removed,
        lines,
        cut,
        kind: String::new(),
        to: String::new(),
        made_dirs: vec![],
        after_sha: String::new(),
        root: root.to_string_lossy().to_string(),
        time: crate::chats::now(),
    })
}

/// Prepares replacing `old_text` by `new_text` in a file of the project.
pub fn propose_edit(root: &Path, path: &str, old_text: &str, new_text: &str) -> Result<Proposal> {
    let real = crate::project::resolve(root, path)?;
    let rel = crate::project::relative(root, &real);
    // The same checks as for reading (a folder, a file of keys, not text, too large).
    crate::project::text_of(&real)?;
    let before = fs::read(&real).with_context(|| format!("cannot read '{rel}'"))?;
    // Written back the way the file is kept (UTF-8, UTF-16 with its mark, or one byte a character).
    let Some((text, encoding)) = crate::project::decode(&before) else { bail!("'{rel}' is not a text file") };
    if old_text.is_empty() {
        bail!("old_text is empty. To add text, give the line just before the place as old_text and repeat that line at the start of new_text");
    }
    // The file's own line endings are kept, whichever kind the model wrote.
    let crlf = text.contains("\r\n");
    let own = |s: &str| {
        // (A carriage return by itself is dropped: it would not show on the card.)
        let s = s.replace("\r\n", "\n").replace('\r', "");
        if crlf { s.replace('\n', "\r\n") } else { s }
    };
    let (mut old, mut new) = (own(old_text), own(new_text));
    if crlf && !text.contains(&old) {
        // A file with both kinds of line endings: the text as the model wrote it.
        (old, new) = (old_text.replace("\r\n", "\n"), new_text.replace("\r\n", "\n"));
    }
    // The model was shown the file with the marks of chat models broken by a space (see
    // `untrusted::without_control_tokens`): text it copied from there is taken as the file has it.
    if !text.contains(&old) {
        let (whole_old, whole_new) = (crate::untrusted::with_control_tokens(&old), crate::untrusted::with_control_tokens(&new));
        if whole_old != old && text.matches(&whole_old).count() == 1 {
            (old, new) = (whole_old, whole_new);
        }
    }
    if old == new {
        bail!("old_text and new_text are the same: nothing would change");
    }
    match text.matches(&old).count() {
        0 => bail!(
            "old_text was not found in '{rel}'. It must be copied exactly from the file, without the line numbers read_file adds and \
             with the same spaces at the start of each line. Read that part of the file again and use its text as it is"
        ),
        1 => {}
        n => bail!("old_text is found {n} times in '{rel}'. Include one or two of the lines around it, so that it is found only once"),
    }
    let after_text = text.replacen(&old, &new, 1);
    let Some(after) = crate::project::encode(&after_text, encoding) else {
        bail!("'{rel}' is kept in an older encoding (Windows-1252), which has no way to write some characters of new_text. Use only characters the file already uses");
    };
    if after.len() > MAX_EDITED_BYTES {
        bail!("'{rel}' would become too large");
    }
    let change = new_change(root, rel.clone(), false, &text, &after_text)?;
    Ok(Proposal { always_ask: always_ask(&rel), change, real, before: Some(before), after, to_real: None })
}

/// Prepares a new file in the project.
pub fn propose_create(root: &Path, path: &str, content: &str) -> Result<Proposal> {
    let real = crate::project::resolve_new(root, path)?;
    let rel = crate::project::relative(root, &real);
    if content.len() > MAX_NEW_FILE_BYTES {
        bail!("the file is too large to create in one step ({} KB): create its beginning and add the rest with edit_file", content.len() / 1024);
    }
    if content.contains('\0') {
        bail!("only text files can be created");
    }
    let change = new_change(root, rel.clone(), true, "", content)?;
    Ok(Proposal { always_ask: always_ask(&rel), change, real, before: None, after: content.as_bytes().to_vec(), to_real: None })
}

/// A file is only deleted or moved when Locruss could put it back where it is: its path must be
/// one Locruss would write (the rules for a new file are stricter than those for reading one).
fn could_go_back(root: &Path, rel: &str) -> Result<()> {
    match crate::project::resolve_new(root, rel) {
        Err(e) if !format!("{e:#}").ends_with(crate::project::ALREADY_THERE) => bail!("Locruss can't delete or move '{rel}' because it could not put it back ({e:#}). Do this one yourself"),
        _ => Ok(()),
    }
}

/// Whether `to` is `from` itself under a name that differs only in capital letters, on a disk
/// that takes the two for one file (Windows, macOS). A link is never taken for the file.
fn only_case_differs(from: &Path, to: &Path) -> bool {
    let lower = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
    from != to
        && from.parent() == to.parent()
        && lower(from).is_some()
        && lower(from) == lower(to)
        && fs::symlink_metadata(to).is_ok_and(|m| m.is_file())
        && fs::symlink_metadata(from).is_ok_and(|m| m.is_file())
        && fs::canonicalize(from).is_ok_and(|a| fs::canonicalize(to).is_ok_and(|b| a == b))
}

/// The place for a rename that only changes capital letters in the file's name (`readme.md` to
/// `README.md`), where the disk takes both names for the same file: the usual check would find
/// the file itself in the way. The name passed every check already, as the file's own.
fn case_twin(real: &Path, rel: &str, new_path: &str) -> Option<PathBuf> {
    let given = new_path.trim().replace('\\', "/");
    let given = given.trim_matches('/');
    let (folder, name) = given.rsplit_once('/').map_or(("", given), |(f, n)| (f, n));
    let (old_folder, old_name) = rel.rsplit_once('/').map_or(("", rel), |(f, n)| (f, n));
    if folder != old_folder || name == old_name || name.to_lowercase() != old_name.to_lowercase() {
        return None;
    }
    let twin = real.with_file_name(name);
    only_case_differs(real, &twin).then_some(twin)
}

/// Prepares deleting a text file of the project. The card shows what the file holds.
pub fn propose_delete(root: &Path, path: &str) -> Result<Proposal> {
    let real = crate::project::resolve(root, path)?;
    let rel = crate::project::relative(root, &real);
    could_go_back(root, &rel)?;
    // The same checks as for reading: only what the model could have read is deleted.
    crate::project::text_of(&real)?;
    let before = fs::read(&real).with_context(|| format!("cannot read '{rel}'"))?;
    let Some((text, _)) = crate::project::decode(&before) else { bail!("'{rel}' is not a text file") };
    let mut change = new_change(root, rel, false, &text, "")?;
    change.kind = "delete".into();
    Ok(Proposal { always_ask: true, change, real, before: Some(before), after: vec![], to_real: None })
}

/// Prepares moving (or renaming) a text file of the project to a place where nothing is yet.
pub fn propose_move(root: &Path, path: &str, new_path: &str) -> Result<Proposal> {
    let real = crate::project::resolve(root, path)?;
    let rel = crate::project::relative(root, &real);
    could_go_back(root, &rel)?;
    crate::project::text_of(&real)?;
    let before = fs::read(&real).with_context(|| format!("cannot read '{rel}'"))?;
    // The same checks as for a new file (inside the project, no file of keys, nothing there yet).
    let to_real = match case_twin(&real, &rel, new_path) {
        Some(twin) => Ok(twin),
        None => crate::project::resolve_new(root, new_path),
    };
    let to_real = to_real.map_err(|e| anyhow!("{}", format!("{e:#}").replace(": use edit_file to change it", ": a file can only be moved to a place where nothing is yet")))?;
    let to = crate::project::relative(root, &to_real);
    // A move changes no line. But when the new name is one that tools run or read their settings
    // from, the card shows what the file holds: the user is approving that content under that name.
    let shown = if always_ask(&to) { crate::project::decode(&before).map(|(text, _)| text).unwrap_or_default() } else { String::new() };
    let mut change = new_change(root, rel, false, "", &shown)?;
    (change.added, change.removed) = (0, 0);
    change.kind = "move".into();
    change.to = to;
    Ok(Proposal { always_ask: true, change, real, before: Some(before), after: vec![], to_real: Some(to_real) })
}

/// Where a chat's changes are kept: for each, `<id>.json` (the card) and, for an edited file,
/// `<id>.before` (the file as it was).
fn dir(paths: &Paths, chat_id: &str) -> Result<PathBuf> {
    Ok(crate::chats::chat_dir(paths, chat_id)?.join("changes"))
}

fn valid_id(id: &str) -> Result<()> {
    if id.len() != 32 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("invalid change id");
    }
    Ok(())
}

fn save(paths: &Paths, chat_id: &str, change: &Change) -> Result<()> {
    let dir = dir(paths, chat_id)?;
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    crate::paths::write_atomic(&dir.join(format!("{}.json", change.id)), &serde_json::to_vec(change)?)
}

fn load(paths: &Paths, chat_id: &str, id: &str) -> Result<Change> {
    valid_id(id)?;
    let file = dir(paths, chat_id)?.join(format!("{id}.json"));
    let change: Change = serde_json::from_slice(&fs::read(&file).map_err(|_| anyhow!("that change is not kept any more"))?)?;
    if change.id != id {
        bail!("that change's record is damaged");
    }
    Ok(change)
}

/// Every change kept with a chat (for its cards).
pub fn all(paths: &Paths, chat_id: &str) -> Result<Vec<Change>> {
    let Ok(entries) = fs::read_dir(dir(paths, chat_id)?) else { return Ok(vec![]) };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(id) = name.strip_suffix(".json") {
            if let Ok(change) = load(paths, chat_id, id) {
                out.push(change);
            }
        }
    }
    Ok(out)
}

/// Replaces what a file holds (the file itself stays: its permissions, and other names it has).
fn overwrite(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().write(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Whether a path is still where it was checked to be (no folder on the way became a link).
fn same_place(p: &Path) -> bool {
    fs::canonicalize(p).is_ok_and(|now| now == p)
}

/// Makes the folders a new file needs, one level at a time, under a folder that is still where
/// it was. Returns the folders made, relative to the project folder, outermost first.
fn make_folders(change: &Change, real: &Path) -> Result<Vec<String>> {
    let shown = if change.to.is_empty() { &change.path } else { &change.to };
    // The project folder itself must still be there (it is never made again).
    if !change.root.is_empty() && !same_place(Path::new(&change.root)) {
        bail!("the project folder is not where it was, so '{shown}' was not written");
    }
    let Some(parent) = real.parent() else { return Ok(vec![]) };
    let mut missing = Vec::new();
    let mut at = parent;
    while fs::symlink_metadata(at).is_err() {
        missing.push(at);
        at = at.parent().ok_or_else(|| anyhow!("'{shown}' has no folder"))?;
    }
    if !same_place(at) {
        bail!("the folder of '{shown}' now leads somewhere else, so nothing was written");
    }
    let mut made = Vec::new();
    for folder in missing.iter().rev() {
        fs::create_dir(folder).with_context(|| format!("cannot create the folder of '{shown}'"))?;
        if let Ok(rel) = folder.strip_prefix(&change.root) {
            made.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    if !same_place(parent) {
        bail!("the folder of '{shown}' now leads somewhere else, so nothing was written");
    }
    Ok(made)
}

/// Removes the folders a change made, where they are empty again (innermost first).
fn remove_made_folders(root: &Path, change: &Change) {
    for rel in change.made_dirs.iter().rev() {
        let folder = root.join(rel);
        // (Only a real folder inside the project; `remove_dir` leaves one that holds anything.)
        if fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_dir()) && fs::canonicalize(&folder).is_ok_and(|real| real.starts_with(root) && real != root) {
            let _ = fs::remove_dir(&folder);
        }
    }
}

/// Moves a file to a place where nothing is: never over something that appeared meanwhile.
fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    // The file's own name in other capitals: nothing else is there to protect.
    if only_case_differs(from, to) {
        return fs::rename(from, to);
    }
    match fs::hard_link(from, to) {
        // (A second name for the file, then the first one is taken away.)
        Ok(()) => fs::remove_file(from).inspect_err(|_| {
            let _ = fs::remove_file(to);
        }),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        // A disk without second names: checked, then renamed.
        Err(_) if fs::symlink_metadata(to).is_ok() => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(_) => fs::rename(from, to),
    }
}

/// Writes a prepared change. The file must still be as it was when the change was prepared.
pub fn apply(paths: &Paths, chat_id: &str, proposal: Proposal) -> Result<Change> {
    use std::io::Write;
    let Proposal { mut change, real, before, after, to_real, .. } = proposal;
    let dir = dir(paths, chat_id)?;
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    // The place was checked when the change was prepared; since then (the user was reading the
    // card) no folder on the way may have become a link that leads somewhere else.
    change.status = "applied".into();
    change.after_sha = sha(&after);
    let record = dir.join(format!("{}.json", change.id));
    // A real file (never a link put there meanwhile), holding what the user was shown.
    let unchanged = |before: &Vec<u8>| same_place(&real) && fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file()) && fs::read(&real).ok().as_ref() == Some(before);
    match (change.kind.as_str(), &before) {
        ("delete", Some(before)) => {
            if !unchanged(before) {
                bail!("'{}' was changed by something else while this was waiting, so it was not deleted. Read the file again", change.path);
            }
            // What undo checks for a deleted file: the copy it puts back.
            change.after_sha = sha(before);
            let copy = dir.join(format!("{}.before", change.id));
            crate::paths::write_atomic(&copy, before)?;
            if let Err(e) = save(paths, chat_id, &change) {
                let _ = fs::remove_file(&copy);
                return Err(e);
            }
            if let Err(e) = fs::remove_file(&real) {
                let _ = fs::remove_file(record);
                let _ = fs::remove_file(&copy);
                bail!("cannot delete '{}': {e}", change.path);
            }
        }
        ("move", Some(before)) => {
            let to = to_real.ok_or_else(|| anyhow!("the move has no new place"))?;
            if !unchanged(before) {
                bail!("'{}' was changed by something else while this was waiting, so it was not moved. Read the file again", change.path);
            }
            change.after_sha = sha(before);
            change.made_dirs = make_folders(&change, &to)?;
            if let Err(e) = save(paths, chat_id, &change) {
                remove_made_folders(Path::new(&change.root), &change);
                return Err(e);
            }
            if let Err(e) = place(&real, &to) {
                let _ = fs::remove_file(record);
                remove_made_folders(Path::new(&change.root), &change);
                bail!("cannot move '{}' to '{}' (something may be there now): {e}", change.path, change.to);
            }
        }
        (_, Some(before)) => {
            if !unchanged(before) {
                bail!("'{}' was changed by something else while this change was waiting, so it was not applied. Read the file again", change.path);
            }
            // The copy for undo and the change's record are on disk before the file is touched, so
            // a change is never in the file without its card (if Locruss ends in between, undo
            // finds the file different from what it expects and leaves it alone).
            let copy = dir.join(format!("{}.before", change.id));
            crate::paths::write_atomic(&copy, before)?;
            if let Err(e) = save(paths, chat_id, &change) {
                let _ = fs::remove_file(&copy);
                return Err(e);
            }
            if let Err(e) = overwrite(&real, &after) {
                let _ = fs::remove_file(record);
                // Half written (a full disk, for example): the file as it was.
                if overwrite(&real, before).is_err() {
                    bail!("cannot write '{}' ({e}), and it could not be put back as it was: a copy of it from before is in {}", change.path, copy.display());
                }
                let _ = fs::remove_file(&copy);
                bail!("cannot write '{}': {e}", change.path);
            }
        }
        (_, None) => {
            change.made_dirs = make_folders(&change, &real)?;
            save(paths, chat_id, &change)?;
            // Never over something that appeared meanwhile.
            let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(&real) {
                Ok(file) => file,
                Err(e) => {
                    let _ = fs::remove_file(record);
                    remove_made_folders(Path::new(&change.root), &change);
                    bail!("cannot create '{}' (it may exist now): {e}", change.path);
                }
            };
            if let Err(e) = file.write_all(&after).and_then(|()| file.sync_all()) {
                drop(file);
                // Made here a moment ago, and not whole: not left behind.
                let _ = fs::remove_file(&real);
                let _ = fs::remove_file(record);
                remove_made_folders(Path::new(&change.root), &change);
                bail!("cannot write '{}': {e}", change.path);
            }
        }
    }
    Ok(change)
}

/// Keeps a change the user rejected (or left unanswered when they stopped the answer), so the
/// chat still shows what was proposed.
pub fn reject(paths: &Paths, chat_id: &str, proposal: Proposal, unanswered: bool) -> Result<Change> {
    let mut change = proposal.change;
    change.status = if unanswered { "stopped" } else { "rejected" }.into();
    save(paths, chat_id, &change)?;
    Ok(change)
}

/// Takes an applied change back: the edited file gets its earlier content, a created file is
/// removed, a deleted file is put back, a moved file goes back. Only if the file is still exactly
/// as the change left it, so nothing done since is lost.
pub fn undo(paths: &Paths, chat_id: &str, root: &Path, id: &str) -> Result<Change> {
    use std::io::Write;
    let mut change = load(paths, chat_id, id)?;
    if change.status != "applied" {
        bail!("this change is not applied (it is {})", change.status);
    }
    if !change.root.is_empty() && Path::new(&change.root) != root {
        bail!("this change was made in another project folder ({}), so it can't be undone from here", change.root);
    }
    // Where a file that is gone from its place goes back to: nothing may be there now.
    let free_place = |path: &str| -> Result<PathBuf> {
        let real = crate::project::resolve_new(root, path).map_err(|e| match format!("{e:#}") {
            why if why.ends_with(crate::project::ALREADY_THERE) => anyhow!("'{path}' can't be put back: something is there now. Nothing was changed"),
            why => anyhow!("'{path}' can't be put back ({why}). Nothing was changed"),
        })?;
        if !real.parent().is_some_and(|p| p.is_dir()) {
            bail!("'{path}' can't be put back: its folder is gone. Nothing was changed");
        }
        Ok(real)
    };
    // The file as the change left it.
    let as_left = |path: &str| -> Result<(PathBuf, Vec<u8>)> {
        let real = crate::project::resolve(root, path).with_context(|| format!("'{path}' can't be found in the project any more"))?;
        if !fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file()) {
            bail!("'{path}' is not a file any more");
        }
        let now = fs::read(&real).with_context(|| format!("cannot read '{path}'"))?;
        if sha(&now) != change.after_sha {
            bail!("'{path}' was changed after this change was applied, so undoing it would lose that. Nothing was changed");
        }
        Ok((real, now))
    };
    match change.kind.as_str() {
        "delete" => {
            let real = free_place(&change.path)?;
            let before = fs::read(dir(paths, chat_id)?.join(format!("{id}.before"))).map_err(|_| anyhow!("the copy of '{}' from before it was deleted is gone", change.path))?;
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&real).with_context(|| format!("cannot put '{}' back", change.path))?;
            if let Err(e) = file.write_all(&before).and_then(|()| file.sync_all()) {
                drop(file);
                let _ = fs::remove_file(&real);
                bail!("cannot write '{}': {e}", change.path);
            }
        }
        "move" => {
            let (now_at, _) = as_left(&change.to)?;
            // (A rename that only changed capitals goes back the same way.)
            let old_name = change.path.rsplit('/').next().unwrap_or(&change.path);
            let back = match now_at.with_file_name(old_name) {
                twin if change.path.to_lowercase() == change.to.to_lowercase() && only_case_differs(&now_at, &twin) => twin,
                _ => free_place(&change.path)?,
            };
            place(&now_at, &back).with_context(|| format!("cannot move '{}' back", change.to))?;
            remove_made_folders(root, &change);
        }
        _ => {
            let (real, now) = as_left(&change.path)?;
            if change.created {
                fs::remove_file(&real).with_context(|| format!("cannot remove '{}'", change.path))?;
                remove_made_folders(root, &change);
            } else {
                let before = fs::read(dir(paths, chat_id)?.join(format!("{id}.before"))).map_err(|_| anyhow!("the copy of '{}' from before the change is gone", change.path))?;
                if let Err(e) = overwrite(&real, &before) {
                    // Half written: as it was a moment ago, so undo can be tried again.
                    let _ = overwrite(&real, &now);
                    bail!("cannot write '{}': {e}", change.path);
                }
            }
        }
    }
    change.status = "undone".into();
    save(paths, chat_id, &change)?;
    Ok(change)
}

/// A line as the card shows it: characters that can't be seen (or that turn the text around) are
/// made visible, and whether the line had to be cut.
fn card_line(s: &str) -> (String, bool) {
    let long = s.chars().count() > MAX_LINE_CHARS;
    let mut text: String = s.chars().take(MAX_LINE_CHARS).map(|c| if crate::untrusted::is_invisible(c) || (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}') { '\u{fffd}' } else { c }).collect();
    if long {
        text.push('…');
    }
    (text, long)
}

/// The lines of a change card: what was removed and added, with a few unchanged lines around.
/// Returns (lines, added, removed, whether lines were left out because the card is full).
fn diff(before: &str, after: &str) -> (Vec<DiffLine>, usize, usize, bool) {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    // ' ' kept, '-' removed, '+' added, over the part in the middle that differs.
    let mut ops: Vec<(char, &str)> = Vec::new();
    if ma.len().saturating_mul(mb.len()) <= 1_000_000 {
        // Longest common subsequence, by lines.
        let w = mb.len() + 1;
        let mut t = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                t[i * w + j] = if ma[i] == mb[j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < ma.len() && j < mb.len() {
            if ma[i] == mb[j] {
                ops.push((' ', ma[i]));
                i += 1;
                j += 1;
            } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
                ops.push(('-', ma[i]));
                i += 1;
            } else {
                ops.push(('+', mb[j]));
                j += 1;
            }
        }
        ops.extend(ma[i..].iter().map(|l| ('-', *l)));
        ops.extend(mb[j..].iter().map(|l| ('+', *l)));
    } else {
        ops.extend(ma.iter().map(|l| ('-', *l)));
        ops.extend(mb.iter().map(|l| ('+', *l)));
    }
    let (added, removed) = (ops.iter().filter(|o| o.0 == '+').count(), ops.iter().filter(|o| o.0 == '-').count());

    // With the unchanged lines around it, numbered.
    let lead = start.min(CONTEXT);
    let mut all: Vec<(char, &str)> = a[start - lead..start].iter().map(|l| (' ', *l)).collect();
    all.extend(ops);
    all.extend(a[a.len() - end..].iter().take(CONTEXT).map(|l| (' ', *l)));
    let (mut old, mut new) = ((start - lead) as u32, (start - lead) as u32);
    let numbered: Vec<(char, &str, u32, u32)> = all
        .into_iter()
        .map(|(k, text)| {
            if k != '+' {
                old += 1;
            }
            if k != '-' {
                new += 1;
            }
            (k, text, if k == '+' { 0 } else { old }, if k == '-' { 0 } else { new })
        })
        .collect();
    // Long runs of unchanged lines between two changed parts are left out.
    let near = |i: usize| {
        let from = i.saturating_sub(CONTEXT);
        let to = (i + CONTEXT + 1).min(numbered.len());
        numbered[from..to].iter().any(|l| l.0 != ' ')
    };
    let mut lines = Vec::new();
    let mut cut = false;
    let mut gap = false;
    for (i, (k, text, o, n)) in numbered.iter().enumerate() {
        if *k == ' ' && !near(i) {
            gap = true;
            continue;
        }
        if lines.len() >= MAX_CARD_LINES {
            cut = true;
            break;
        }
        if std::mem::take(&mut gap) {
            lines.push(DiffLine { kind: "~".into(), text: String::new(), old: 0, new: 0 });
        }
        let (text, long) = card_line(text);
        cut |= long; // the card then says that it does not show everything
        lines.push(DiffLine { kind: k.to_string(), text, old: *o, new: *n });
    }
    // Lines are compared without their endings: a change to the last line break is said in words.
    if !before.is_empty() && !after.is_empty() && before.ends_with('\n') != after.ends_with('\n') {
        let what = if after.ends_with('\n') { "Adds a line break at the end of the file." } else { "Removes the line break at the end of the file." };
        lines.push(DiffLine { kind: "~".into(), text: what.into(), old: 0, new: 0 });
    }
    (lines, added, removed, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (Paths, PathBuf, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("locruss-changes-test-{}", crate::attach::new_id().unwrap()));
        let (data, root) = (tmp.join("data"), tmp.join("proj"));
        fs::create_dir_all(data.join("chats").join("c1")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {\r\n    println!(\"one\");\r\n    println!(\"two\");\r\n}\r\n").unwrap();
        fs::write(root.join(".env"), "KEY=1\n").unwrap();
        (Paths::new(data), fs::canonicalize(&root).unwrap(), tmp)
    }

    #[test]
    fn an_edit_is_applied_and_undone_and_keeps_line_endings() {
        let (paths, root, tmp) = project();
        let file = root.join("src/main.rs");
        let original = fs::read(&file).unwrap();
        // The model writes "\n"; the file has "\r\n".
        let p = propose_edit(&root, "src/main.rs", "    println!(\"one\");\n", "    println!(\"1\");\n    println!(\"1b\");\n").unwrap();
        assert_eq!((p.change.added, p.change.removed, p.change.created, p.always_ask), (2, 1, false, false));
        assert_eq!(fs::read(&file).unwrap(), original, "nothing is written by proposing");
        let c = apply(&paths, "c1", p).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert_eq!(after, "fn main() {\r\n    println!(\"1\");\r\n    println!(\"1b\");\r\n    println!(\"two\");\r\n}\r\n");
        assert_eq!(c.status, "applied");
        assert_eq!(all(&paths, "c1").unwrap().len(), 1);
        let u = undo(&paths, "c1", &root, &c.id).unwrap();
        assert_eq!(u.status, "undone");
        assert_eq!(fs::read(&file).unwrap(), original);
        assert!(undo(&paths, "c1", &root, &c.id).is_err(), "not twice");
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn undo_refuses_when_the_file_was_changed_since() {
        let (paths, root, tmp) = project();
        let c = apply(&paths, "c1", propose_edit(&root, "src/main.rs", "\"two\"", "\"2\"").unwrap()).unwrap();
        fs::write(root.join("src/main.rs"), "mine now\n").unwrap();
        let e = undo(&paths, "c1", &root, &c.id).unwrap_err().to_string();
        assert!(e.contains("was changed after"), "{e}");
        assert_eq!(fs::read_to_string(root.join("src/main.rs")).unwrap(), "mine now\n");
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn apply_refuses_when_the_file_changed_while_waiting() {
        let (paths, root, tmp) = project();
        let p = propose_edit(&root, "src/main.rs", "\"two\"", "\"2\"").unwrap();
        fs::write(root.join("src/main.rs"), "changed meanwhile\n").unwrap();
        assert!(apply(&paths, "c1", p).is_err());
        assert_eq!(fs::read_to_string(root.join("src/main.rs")).unwrap(), "changed meanwhile\n");
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn old_text_must_be_there_exactly_once() {
        let (_, root, tmp) = project();
        assert!(propose_edit(&root, "src/main.rs", "not there", "x").unwrap_err().to_string().contains("not found"));
        assert!(propose_edit(&root, "src/main.rs", "println!", "print!").unwrap_err().to_string().contains("2 times"));
        assert!(propose_edit(&root, "src/main.rs", "", "x").is_err());
        assert!(propose_edit(&root, "src/main.rs", "main", "main").is_err());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn a_file_is_created_with_its_folders_and_removed_by_undo() {
        let (paths, root, tmp) = project();
        let p = propose_create(&root, "src/util/text.rs", "pub fn id(s: &str) -> &str {\n    s\n}\n").unwrap();
        assert!(p.change.created && p.change.added == 3 && !root.join("src/util").exists());
        let c = apply(&paths, "c1", p).unwrap();
        assert!(root.join("src/util/text.rs").is_file());
        assert!(propose_create(&root, "src/util/text.rs", "x").unwrap_err().to_string().contains("already exists"));
        undo(&paths, "c1", &root, &c.id).unwrap();
        assert!(!root.join("src/util/text.rs").exists());
        // The folder made for it goes too; one that holds something else stays.
        assert!(!root.join("src/util").exists() && root.join("src").is_dir());
        let c = apply(&paths, "c1", propose_create(&root, "docs/api/a.md", "a\n").unwrap()).unwrap();
        fs::write(root.join("docs/other.md"), "kept").unwrap();
        undo(&paths, "c1", &root, &c.id).unwrap();
        assert!(!root.join("docs/api").exists() && root.join("docs/other.md").is_file());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn a_file_is_deleted_and_moved_and_both_are_undone() {
        let (paths, root, tmp) = project();
        let was = fs::read(root.join("src/main.rs")).unwrap();
        // Deleting: always shown first, the card holds the file, undo puts it back as it was.
        let p = propose_delete(&root, "src/main.rs").unwrap();
        assert!(p.always_ask && p.change.kind == "delete" && p.change.removed == 4 && p.change.added == 0);
        let c = apply(&paths, "c1", p).unwrap();
        assert!(!root.join("src/main.rs").exists());
        // Something put there meanwhile is not overwritten.
        fs::write(root.join("src/main.rs"), "new").unwrap();
        assert!(undo(&paths, "c1", &root, &c.id).unwrap_err().to_string().contains("something is there now"));
        fs::remove_file(root.join("src/main.rs")).unwrap();
        assert_eq!(undo(&paths, "c1", &root, &c.id).unwrap().status, "undone");
        assert_eq!(fs::read(root.join("src/main.rs")).unwrap(), was);
        // Moving: to a place where nothing is, with its folders; undo brings it back and removes them.
        fs::write(root.join("src/lib.rs"), "x").unwrap();
        assert!(propose_move(&root, "src/main.rs", "src/lib.rs").unwrap_err().to_string().contains("already exists"));
        assert!(propose_move(&root, "src/main.rs", "../out.rs").is_err());
        assert!(propose_move(&root, "src/main.rs", ".git/hooks/pre-commit").is_err());
        assert!(propose_move(&root, ".env", "env.txt").is_err());
        let p = propose_move(&root, "src/main.rs", "app/bin/start.rs").unwrap();
        assert!(p.always_ask && p.change.kind == "move" && p.change.to == "app/bin/start.rs");
        let c = apply(&paths, "c1", p).unwrap();
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(fs::read(root.join("app/bin/start.rs")).unwrap(), was);
        undo(&paths, "c1", &root, &c.id).unwrap();
        assert_eq!(fs::read(root.join("src/main.rs")).unwrap(), was);
        assert!(!root.join("app").exists());
        // Only the capitals of the name: works where the disk takes both names for one file too.
        fs::write(root.join("notes.md"), "n").unwrap();
        let names = |root: &Path| fs::read_dir(root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>();
        let p = propose_move(&root, "notes.md", "NOTES.md").unwrap();
        assert_eq!(p.change.to, "NOTES.md");
        let c = apply(&paths, "c1", p).unwrap();
        assert!(names(&root).contains(&"NOTES.md".to_string()) && !names(&root).contains(&"notes.md".to_string()));
        undo(&paths, "c1", &root, &c.id).unwrap();
        assert!(names(&root).contains(&"notes.md".to_string()) && !names(&root).contains(&"NOTES.md".to_string()));
        // A moved file that was changed since stays where it is.
        let c = apply(&paths, "c1", propose_move(&root, "src/main.rs", "src/start.rs").unwrap()).unwrap();
        fs::write(root.join("src/start.rs"), "changed").unwrap();
        assert!(undo(&paths, "c1", &root, &c.id).unwrap_err().to_string().contains("was changed after"));
        // A file changed while its card was shown is neither deleted nor moved.
        let p = propose_delete(&root, "src/lib.rs").unwrap();
        fs::write(root.join("src/lib.rs"), "y").unwrap();
        assert!(apply(&paths, "c1", p).is_err() && root.join("src/lib.rs").is_file());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn files_in_other_encodings_are_changed_and_written_back_the_same_way() {
        let (paths, root, tmp) = project();
        // UTF-16 with its mark (how some Windows tools write settings and scripts).
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("name = \"olá\"\r\nsize = 1\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        fs::write(root.join("wide.ini"), &wide).unwrap();
        let c = apply(&paths, "c1", propose_edit(&root, "wide.ini", "size = 1", "size = 2 €").unwrap()).unwrap();
        let now = fs::read(root.join("wide.ini")).unwrap();
        assert_eq!(crate::project::decode(&now).unwrap(), ("name = \"olá\"\r\nsize = 2 €\r\n".to_string(), crate::project::Encoding::Utf16Le));
        undo(&paths, "c1", &root, &c.id).unwrap();
        assert_eq!(fs::read(root.join("wide.ini")).unwrap(), wide);
        // One byte a character: every other byte of the file stays as it was.
        let old: Vec<u8> = b"titulo = \"Ol\xe1\"\nautor = \"Jo\xe3o\"\n\x81\n".to_vec();
        fs::write(root.join("old.txt"), &old).unwrap();
        apply(&paths, "c1", propose_edit(&root, "old.txt", "titulo", "nome").unwrap()).unwrap();
        assert_eq!(fs::read(root.join("old.txt")).unwrap(), b"nome = \"Ol\xe1\"\nautor = \"Jo\xe3o\"\n\x81\n".to_vec());
        // A character that encoding can't write is refused, and nothing is changed.
        assert!(propose_edit(&root, "old.txt", "nome", "名前").unwrap_err().to_string().contains("older encoding"));
        // Not text at all.
        fs::write(root.join("bin.dat"), [1u8, 0, 2, 0, 3]).unwrap();
        assert!(propose_edit(&root, "bin.dat", "a", "b").is_err() && propose_delete(&root, "bin.dat").is_err());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn writing_keeps_the_limits_of_reading() {
        let (_, root, tmp) = project();
        for path in ["../out.txt", "C:/Windows/x.txt", ".git/hooks/pre-commit", ".GIT/config", "src/../../x.txt", "src/con.txt", "a:b.txt", "id_rsa", "new/.env", "secrets.json", "x.pem", ""] {
            assert!(propose_create(&root, path, "x").is_err(), "{path} must not be created");
        }
        for path in [".env", ".git/config", "../proj/src/main.rs"] {
            assert!(propose_edit(&root, path, "KEY", "K").is_err(), "{path} must not be edited");
        }
        // Tool settings (which some tools run) are allowed, but always shown first.
        assert!(propose_create(&root, ".vscode/tasks.json", "{}").unwrap().always_ask);
        assert!(propose_create(&root, "docs/.hidden/a.md", "x").unwrap().always_ask);
        assert!(!propose_create(&root, "docs/a.md", "x").unwrap().always_ask);
        // Files that tools run, under any name they are known by.
        for run in ["package.json", "sub/Makefile", "build.rs", "Cargo.toml", "tools/setup.sh", "vite.config.ts", "gulpfile.js", "app/App.csproj", "run.PS1"] {
            assert!(propose_create(&root, run, "x").unwrap().always_ask, "{run}");
        }
        for plain in ["src/lib.rs", "config.json", "README.md", "src/build_rs.rs", "notes/makefile.md"] {
            assert!(!propose_create(&root, plain, "x").unwrap().always_ask, "{plain}");
        }
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn a_link_out_of_the_project_is_not_written_through() {
        let (_, root, tmp) = project();
        let outside = tmp.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("a.txt"), "outside\n").unwrap();
        // A folder link (a junction needs no special rights on Windows).
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(root.join("link")).arg(&outside).output().is_ok_and(|o| o.status.success());
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(&outside, root.join("link")).is_ok();
        if linked {
            assert!(propose_edit(&root, "link/a.txt", "outside", "inside").is_err());
            assert!(propose_create(&root, "link/new.txt", "x").is_err());
            assert!(propose_create(&root, "link/sub/new.txt", "x").is_err());
            let _ = fs::remove_dir(root.join("link"));
        }
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn undo_only_works_in_the_folder_the_change_was_made_in() {
        let (paths, root, tmp) = project();
        let c = apply(&paths, "c1", propose_edit(&root, "src/main.rs", "\"two\"", "\"2\"").unwrap()).unwrap();
        // A copy of the project, which the chat was switched to.
        let other = tmp.join("copy");
        fs::create_dir_all(other.join("src")).unwrap();
        fs::copy(root.join("src/main.rs"), other.join("src/main.rs")).unwrap();
        let other = fs::canonicalize(&other).unwrap();
        let e = undo(&paths, "c1", &other, &c.id).unwrap_err().to_string();
        assert!(e.contains("another project folder"), "{e}");
        assert!(fs::read_to_string(other.join("src/main.rs")).unwrap().contains("\"2\""));
        undo(&paths, "c1", &root, &c.id).unwrap();
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn cards_do_not_hide_what_is_approved() {
        // A change far along a long line: the card says that it does not show everything.
        let long = format!("ok();{}danger();\n", " ".repeat(MAX_LINE_CHARS + 50));
        let (lines, _, _, cut) = diff("", &long);
        assert!(cut && lines[0].text.ends_with('…'));
        // Only the last line break changes: said in words.
        let (lines, added, removed, _) = diff("a\nb\n", "a\nb");
        assert_eq!((added, removed), (0, 0));
        assert!(lines.last().is_some_and(|l| l.kind == "~" && l.text.contains("Removes the line break")));
        // Characters that turn the text around are shown as a mark, and not accepted in new names.
        let (lines, ..) = diff("", "x = 1 \u{202e}// safe\n");
        assert!(lines[0].text.contains('\u{fffd}') && !lines[0].text.contains('\u{202e}'));
        let (_, root, tmp) = project();
        assert!(propose_create(&root, "src/a\u{202e}txt.exe", "x").is_err());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn cards_show_the_change_with_lines_around_it() {
        let before: String = (1..=40).map(|n| format!("line {n}\n")).collect();
        let after = before.replace("line 20\n", "line twenty\nline 20b\n").replace("line 35\n", "");
        let (lines, added, removed, cut) = diff(&before, &after);
        assert_eq!((added, removed, cut), (2, 2, false));
        let shown: Vec<String> = lines.iter().map(|l| format!("{}{}", l.kind, l.text)).collect();
        assert_eq!(shown[..3], [" line 17", " line 18", " line 19"]);
        assert!(shown.contains(&"-line 20".to_string()) && shown.contains(&"+line twenty".to_string()) && shown.contains(&"-line 35".to_string()));
        assert!(shown.contains(&"~".to_string()), "the unchanged lines between the two parts are left out");
        assert!(!shown.contains(&" line 1".to_string()) && !shown.contains(&" line 40".to_string()));
        let minus = lines.iter().find(|l| l.text == "line 35").unwrap();
        assert_eq!((minus.old, minus.new), (35, 0));
        // A new file: every line added.
        let (lines, added, removed, _) = diff("", "a\nb\n");
        assert_eq!((lines.len(), added, removed), (2, 2, 0));
        // A very long change is cut on the card, and counted whole.
        let long: String = (1..=900).map(|n| format!("n{n}\n")).collect();
        let (lines, added, _, cut) = diff("", &long);
        assert!(cut && lines.len() == MAX_CARD_LINES && added == 900);
    }
}
