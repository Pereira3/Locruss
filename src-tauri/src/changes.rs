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
//! usually holds passwords or keys. Files are never deleted, except a file this module created,
//! when its creation is undone.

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
    matches!(name, "edit_file" | "create_file")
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
    /// "proposed", "applied", "rejected" or "undone".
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
    /// In a file or folder whose name starts with a dot (settings of tools, which some of them
    /// run): always shown to the user first, whatever the chat's automatic approval says.
    pub always_ask: bool,
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn always_ask(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.'))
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
    let Ok(text) = String::from_utf8(before.clone()) else {
        bail!("'{rel}' is not UTF-8 text: Locruss only changes UTF-8 files");
    };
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
    let after = text.replacen(&old, &new, 1);
    if after.len() > MAX_EDITED_BYTES {
        bail!("'{rel}' would become too large");
    }
    let change = new_change(root, rel.clone(), false, &text, &after)?;
    Ok(Proposal { always_ask: always_ask(&rel), change, real, before: Some(before), after: after.into_bytes() })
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
    Ok(Proposal { always_ask: always_ask(&rel), change, real, before: None, after: content.as_bytes().to_vec() })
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

/// Writes a prepared change. The file must still be as it was when the change was prepared.
pub fn apply(paths: &Paths, chat_id: &str, proposal: Proposal) -> Result<Change> {
    use std::io::Write;
    let Proposal { mut change, real, before, after, .. } = proposal;
    let dir = dir(paths, chat_id)?;
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    // The place was checked when the change was prepared; since then (the user was reading the
    // card) no folder on the way may have become a link that leads somewhere else.
    let same_place = |p: &Path| fs::canonicalize(p).is_ok_and(|now| now == p);
    change.status = "applied".into();
    change.after_sha = sha(&after);
    let record = dir.join(format!("{}.json", change.id));
    match &before {
        Some(before) => {
            // A real file (never a link put there meanwhile), holding what the user was shown.
            if !same_place(&real) || !fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file()) || fs::read(&real).ok().as_ref() != Some(before) {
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
        None => {
            // The project folder itself must still be there (it is never made again).
            if !change.root.is_empty() && !same_place(Path::new(&change.root)) {
                bail!("the project folder is not where it was, so '{}' was not created", change.path);
            }
            if let Some(parent) = real.parent() {
                // The folders still to be made, one level at a time, under a folder that is still
                // where it was.
                let mut missing = Vec::new();
                let mut at = parent;
                while fs::symlink_metadata(at).is_err() {
                    missing.push(at);
                    at = at.parent().ok_or_else(|| anyhow!("'{}' has no folder", change.path))?;
                }
                if !same_place(at) {
                    bail!("the folder of '{}' now leads somewhere else, so the file was not created", change.path);
                }
                for folder in missing.iter().rev() {
                    fs::create_dir(folder).with_context(|| format!("cannot create the folder of '{}'", change.path))?;
                }
                if !same_place(parent) {
                    bail!("the folder of '{}' now leads somewhere else, so the file was not created", change.path);
                }
            }
            save(paths, chat_id, &change)?;
            // Never over something that appeared meanwhile.
            let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(&real) {
                Ok(file) => file,
                Err(e) => {
                    let _ = fs::remove_file(record);
                    bail!("cannot create '{}' (it may exist now): {e}", change.path);
                }
            };
            if let Err(e) = file.write_all(&after).and_then(|()| file.sync_all()) {
                drop(file);
                // Made here a moment ago, and not whole: not left behind.
                let _ = fs::remove_file(&real);
                let _ = fs::remove_file(record);
                bail!("cannot write '{}': {e}", change.path);
            }
        }
    }
    Ok(change)
}

/// Keeps a change the user rejected, so the chat still shows what was proposed.
pub fn reject(paths: &Paths, chat_id: &str, proposal: Proposal) -> Result<Change> {
    let mut change = proposal.change;
    change.status = "rejected".into();
    save(paths, chat_id, &change)?;
    Ok(change)
}

/// Takes an applied change back: the edited file gets its earlier content, a created file is
/// removed. Only if the file is still exactly as the change left it, so nothing done since is lost.
pub fn undo(paths: &Paths, chat_id: &str, root: &Path, id: &str) -> Result<Change> {
    let mut change = load(paths, chat_id, id)?;
    if change.status != "applied" {
        bail!("this change is not applied (it is {})", change.status);
    }
    if !change.root.is_empty() && Path::new(&change.root) != root {
        bail!("this change was made in another project folder ({}), so it can't be undone from here", change.root);
    }
    let real = crate::project::resolve(root, &change.path).with_context(|| format!("'{}' can't be found in the project any more", change.path))?;
    if !fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file()) {
        bail!("'{}' is not a file any more", change.path);
    }
    let now = fs::read(&real).with_context(|| format!("cannot read '{}'", change.path))?;
    if sha(&now) != change.after_sha {
        bail!("'{}' was changed after this change was applied, so undoing it would lose that. Nothing was changed", change.path);
    }
    if change.created {
        fs::remove_file(&real).with_context(|| format!("cannot remove '{}'", change.path))?;
    } else {
        let before = fs::read(dir(paths, chat_id)?.join(format!("{id}.before"))).map_err(|_| anyhow!("the copy of '{}' from before the change is gone", change.path))?;
        if let Err(e) = overwrite(&real, &before) {
            // Half written: as it was a moment ago, so undo can be tried again.
            let _ = overwrite(&real, &now);
            bail!("cannot write '{}': {e}", change.path);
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
