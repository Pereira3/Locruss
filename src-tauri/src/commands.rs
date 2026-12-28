//! Running a command in a chat's project folder (the coding coworker's third step): tests, builds,
//! `git status`.
//!
//! The model proposes one command with `run_command`. It is only prepared here: the user sees the
//! exact program and arguments and decides, every time (automatic approval of file changes never
//! covers commands). What keeps a command within bounds:
//!
//! - **No shell.** A command is one program with its arguments. Pipes, redirection, `&&`, `;`,
//!   backticks and variables are refused, and so are the shells and script hosts themselves.
//! - **The program is found on the PC's PATH**, never in the project folder under a bare name (a
//!   project can't put its own `git.exe` in the way). A program inside the project can be run by
//!   its path, and the card says that it comes from the project.
//! - **It runs in the project folder**, as the user (the Windows sandbox can't run developer tools
//!   without changing who may use the user's own folders).
//! - **Asked to stay offline** unless the user chooses "with internet": proxy settings point
//!   nowhere and the common package tools are told to work offline. This is a request tools
//!   honour, not a block.
//! - **Passwords and keys in the environment are not passed on.**
//! - **Limits:** a time limit, a memory limit, ended with Stop and when Locruss closes, and only so
//!   much of the output is kept.

use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a command may run.
/// How much of the output is kept while it runs (the end is what matters: older text is dropped).
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// How much of it the chat keeps for the user to look at.
pub const MAX_SHOWN_CHARS: usize = 6000;
const MAX_COMMAND_CHARS: usize = 600;
const MAX_ARGS: usize = 40;

pub fn is_tool(name: &str) -> bool {
    name == "run_command"
}

pub fn tool_definitions() -> Value {
    json!([{
        "type": "function",
        "function": {
            "name": "run_command",
            "description": "Run one command in the project folder, e.g. the project's tests or build, or 'git status'. One program with its arguments: no pipes, no redirection, no '&&' or ';', no shell. The user sees the command and decides whether it runs; you get its output and exit code. It has no internet unless the user allows it, and it can't answer questions (no input).",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The command line, e.g. python -m pytest -q" },
                    "folder": { "type": "string", "description": "Folder to run it in, relative to the project folder. Empty for the project folder itself." }
                },
                "required": ["command"]
            }
        }
    }])
}

/// A command that was checked and is ready to run, as the user is shown it.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    /// The command as it will run: the program and each argument, quoted where needed.
    pub command: String,
    /// The program file that will be started.
    pub program: String,
    /// Where it runs, relative to the project folder ("" for the folder itself).
    pub folder: String,
    /// What the user should know before saying yes.
    pub notes: Vec<String>,
    #[serde(skip)]
    exe: PathBuf,
    #[serde(skip)]
    args: Vec<String>,
    #[serde(skip)]
    cwd: PathBuf,
    /// The folder above the project: Git does not look for a repository there or higher.
    #[serde(skip)]
    ceiling: String,
    /// The project folder.
    #[serde(skip)]
    #[cfg_attr(windows, allow(dead_code))]
    root: PathBuf,
}

/// Programs that run other commands from text: with them a command is no longer what it shows.
const SHELLS: &[&str] = &[
    "cmd", "powershell", "pwsh", "bash", "sh", "zsh", "fish", "wsl", "wscript", "cscript", "mshta", "rundll32", "regsvr32", "start", "explorer",
    "conhost", "wt", "runas", "sudo", "at", "schtasks", "msiexec", "reg", "regedit", "forfiles", "ssh", "scp", "sftp", "ftp", "telnet",
    "env", "busybox", "dash", "ksh", "csh", "tcsh", "nu", "xonsh", "xargs", "nohup", "winpty", "mintty", "git-bash", "powershell_ise", "wmic", "setx",
    "psexec", "bitsadmin", "certutil",
];
/// The same, for programs only Linux has: they start other commands, or reach other computers.
const MORE_SHELLS: &[&str] = if cfg!(windows) {
    &[]
} else {
    &[
        "su", "doas", "pkexec", "chroot", "setsid", "timeout", "nice", "ionice", "stdbuf", "unshare", "nsenter", "systemd-run", "flatpak-spawn", "watch",
        "script", "nc", "ncat", "netcat", "socat", "rsh", "rlogin", "ash", "mksh", "rbash", "time", "flock", "taskset", "chrt", "prlimit", "setarch",
        "setpriv", "runuser", "strace", "ltrace", "gdb", "parallel", "run-parts", "systemd-inhibit", "dbus-run-session", "systemctl", "crontab", "batch",
        "tmux", "screen", "toybox", "ld.so", "bwrap", "fakeroot", "sg", "start-stop-daemon", "firejail", "unbuffer", "expect", "xterm", "gnome-terminal", "konsole", "x-terminal-emulator",
    ]
};
/// The system's name, for messages.
const SYSTEM: &str = if cfg!(windows) { "Windows" } else { "this system" };

/// Splits a command line into the program and its arguments, the way a simple shell would, and
/// refuses anything only a shell could do.
pub fn split(line: &str) -> Result<Vec<String>> {
    let line = line.trim();
    if line.is_empty() {
        bail!("the command is empty");
    }
    if line.chars().count() > MAX_COMMAND_CHARS {
        bail!("the command is too long");
    }
    if line.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        bail!("a command is one line: run one command per call");
    }
    // What the user reads must be what runs.
    // (Blank characters that are not spaces, and wide forms of ASCII that some programs read as
    // the ASCII character itself, quotes included.)
    if line.chars().any(|c| crate::untrusted::is_invisible(c) || matches!(c as u32, 0x2800 | 0x3164 | 0x115F | 0x1160 | 0xFFA0)) {
        bail!("the command has characters that can't be seen: write it with ordinary characters");
    }
    if line.chars().any(|c| matches!(c as u32, 0xFF01..=0xFF5E)) {
        bail!("full-width characters (like ＂ or ：) are not accepted in a command: use the ordinary ones");
    }
    let (mut parts, mut now, mut quote, mut started) = (Vec::new(), String::new(), None::<char>, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') if chars.peek() == Some(&'"') => {
                now.push('"');
                chars.next();
            }
            (Some(_), c) => now.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started || !now.is_empty() {
                    parts.push(std::mem::take(&mut now));
                    started = false;
                }
            }
            (None, '|' | '&' | ';' | '<' | '>' | '`' | '^') => {
                bail!("'{c}' is not available: a command is one program with its arguments, with no pipes, redirection or chaining. Run one command per call")
            }
            (None, '$' | '%') if chars.peek().is_some_and(|n| n.is_alphabetic() || *n == '(' || *n == '{') => {
                bail!("variables like '{c}NAME' are not filled in: write the value itself")
            }
            (None, c) => now.push(c),
        }
    }
    if quote.is_some() {
        bail!("a quote in the command is not closed");
    }
    if started || !now.is_empty() {
        parts.push(now);
    }
    if parts.len() > MAX_ARGS + 1 {
        bail!("the command has too many arguments");
    }
    Ok(parts)
}

/// One argument as shown to the user.
fn show(arg: &str) -> String {
    if arg.is_empty() || arg.chars().any(|c| c.is_whitespace() || "\"'|&;<>`^$%".contains(c)) {
        // One argument must read as one: with a quote inside, single quotes are used around it.
        // (Backslashes are shown as they are: a path must read as the path that is used.)
        if arg.contains('"') && !arg.contains('\'') { format!("'{arg}'") } else { format!("\"{}\"", arg.replace('"', "\\\"")) }
    } else {
        arg.to_string()
    }
}

/// The program's file for a bare name, from the folders of the PC's PATH. Folders that are not
/// full paths, and folders inside the project, are skipped: under a bare name only programs
/// installed on the PC run.
#[cfg(windows)]
fn find_on_path(name: &str, root: &Path) -> Option<PathBuf> {
    // Programs first, then the scripts package tools install (npm.cmd and the like). A name like
    // "python3.12" has no extension of a program yet.
    let exts = program_exts(name);
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        if !dir.is_absolute() {
            continue;
        }
        let Ok(real) = std::fs::canonicalize(&dir) else { continue };
        if real.starts_with(root) {
            continue;
        }
        for ext in exts {
            // The file's real name and place: a short name (POWERS~1) or a link is not what it seems.
            let named = real.join(format!("{name}{ext}"));
            match std::fs::canonicalize(&named) {
                Ok(file) if file.is_file() && !file.starts_with(root) => return Some(file),
                Ok(_) => {}
                // Programs from the Microsoft Store are entries Windows starts but can't be opened
                // to look at. (Never under a short name.)
                Err(_) if !name.contains('~') && named.symlink_metadata().is_ok_and(|m| !m.is_dir()) => return Some(named),
                Err(_) => {}
            }
        }
    }
    None
}

/// Whether Windows can start the file as a program.
#[cfg(windows)]
fn startable(path: &Path) -> bool {
    matches!(path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("exe" | "cmd" | "bat" | "com"))
}

/// Whether a variable's value is an address with a name, password or key in it (a database's,
/// say): anything before an "@" in an address counts. Held back once too often rather than
/// passed on once.
fn holds_login(name: &str, value: &str) -> bool {
    if name.to_uppercase().ends_with("_PROXY") {
        return false;
    }
    value.match_indices("://").any(|(at, _)| {
        let address = value[at + 3..].split(|c: char| c == '?' || c.is_whitespace()).next().unwrap_or("");
        address.rfind('@').is_some_and(|end| end > 0)
    })
}

/// On Linux: the program under the name it was asked for (many programs are one file under
/// several names, and do what their name says), from the PATH's folders outside the project.
#[cfg(not(windows))]
fn find_on_path(name: &str, root: &Path) -> Option<PathBuf> {
    find_in(&std::env::var_os("PATH")?, name, root)
}

#[cfg(not(windows))]
fn find_in(path: &std::ffi::OsStr, name: &str, root: &Path) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        if !dir.is_absolute() {
            continue;
        }
        let Ok(real) = std::fs::canonicalize(&dir) else { continue };
        if real.starts_with(root) {
            continue;
        }
        let named = real.join(name);
        // What the name leads to must be a program outside the project too.
        if std::fs::canonicalize(&named).is_ok_and(|file| !file.starts_with(root) && startable(&file)) {
            return Some(named);
        }
    }
    None
}

/// Whether the system can start the file as a program: a file marked as one.
#[cfg(not(windows))]
fn startable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The endings tried after a program's name.
fn program_exts(name: &str) -> &'static [&'static str] {
    // Programs first, then the scripts package tools install (npm.cmd and the like). A name like
    // "python3.12" has no extension of a program yet.
    if cfg!(windows) && !matches!(Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("exe" | "cmd" | "bat" | "com")) {
        &[".exe", ".com", ".cmd", ".bat"]
    } else {
        &[""]
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Checks a command the model wrote and prepares it. Nothing runs here.
pub fn propose(root: &Path, command: &str, folder: &str) -> Result<Proposal> {
    let parts = split(command)?;
    let (first, args) = (parts[0].clone(), parts[1..].to_vec());
    let cwd = if folder.trim().trim_matches(['/', '\\']).is_empty() { root.to_path_buf() } else { crate::project::resolve(root, folder)? };
    if !cwd.is_dir() {
        bail!("'{folder}' is not a folder of the project");
    }
    let mut notes = Vec::new();
    let exe = if first.contains(['/', '\\']) {
        // A program of the project itself, by its path.
        let rel = first.trim_start_matches("./").trim_start_matches(".\\");
        let mut found = None;
        for ext in program_exts(rel) {
            if let Ok(p) = crate::project::resolve(root, &format!("{rel}{ext}")) {
                if p.is_file() {
                    found = Some(p);
                    break;
                }
            }
        }
        let Some(p) = found else {
            bail!("there is no program '{first}' in the project that {SYSTEM} can start. A script is run with its interpreter (e.g. 'python {first}'), and programs installed on the PC by their name alone (e.g. 'git'), not by a path")
        };
        notes.push("This program is a file of the project itself, not one installed on the PC.".to_string());
        p
    } else {
        if first.contains(':') {
            bail!("'{first}' is not a program name");
        }
        match find_on_path(&first, root) {
            Some(p) => p,
            None => bail!("'{first}' is not installed on this PC (not found on the PATH). Tell the user which program is needed"),
        }
    };
    if !startable(&exe) {
        bail!("'{first}' is not a program {SYSTEM} can start");
    }
    // (And the programs that open a Linux system installed on the PC: "ubuntu run …".) What the
    // name leads to counts too: "sh" is another shell under that name on many systems.
    let is_shell = |p: &Path| {
        let full = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if cfg!(windows) {
            let name = stem(p);
            return SHELLS.contains(&name.as_str()) || ["ubuntu", "debian", "kali", "opensuse", "sles", "fedora", "alpine", "archlinux"].iter().any(|d| name.starts_with(d));
        }
        // By its whole name ("start.sh" is not "start"), also under a version ("zsh-5.9", "bash5"),
        // and the system's own program loader, which starts any program it is given.
        let unversioned = full.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
        [full.as_str(), unversioned].iter().any(|n| SHELLS.contains(n) || MORE_SHELLS.contains(n)) || full.starts_with("ld-linux") || full.starts_with("ld-musl")
    };
    // (On small Linux systems every tool is one program under many names, "busybox": there the
    // name asked for is what counts.)
    let many_in_one = |real: &Path| real.file_name().is_some_and(|n| ["busybox", "toybox"].contains(&n.to_string_lossy().to_lowercase().as_str()));
    let asked = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if is_shell(&exe) || std::fs::canonicalize(&exe).is_ok_and(|real| is_shell(&real) && !(many_in_one(&real) && !["busybox", "toybox"].contains(&asked.as_str()))) {
        bail!("'{}' is not run from here: it would start other commands or reach other computers. Run the program you need directly", stem(&exe));
    }
    // Code given on the command line runs whatever it says: the user is told to read it.
    let name = stem(&exe);
    // (python3.12 and python are the same program here.)
    let family = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let interpreter = ["python", "pythonw", "py", "pypy", "node", "nodejs", "deno", "bun", "ruby", "perl", "php", "lua", "rscript", "tclsh", "julia"].contains(&family);
    let carries_code = |a: &String| {
        // "-c", "-e" and short groups that end in them ("-Bc"), or with the code attached.
        let short = a.strip_prefix('-').filter(|rest| !rest.starts_with('-'));
        short.is_some_and(|s| s.starts_with(['c', 'e']) || (s.len() <= 4 && s.ends_with(['c', 'e', 'E'])))
            || a == "eval"
            || ["--eval", "--exec", "--print"].iter().any(|f| a.starts_with(f))
            || (a == "-r" && family == "php")
            || (a == "-p" && matches!(family, "node" | "bun" | "deno"))
    };
    // (For awk and sed the program is an ordinary argument.)
    if (interpreter && args.iter().any(carries_code)) || matches!(family, "awk" | "gawk" | "mawk" | "nawk" | "sed") {
        notes.push("The command may carry its own code: read all of it before running.".to_string());
    }
    if matches!(family, "npx" | "pnpx" | "bunx")
        || (matches!(family, "npm" | "pnpm" | "yarn" | "bun") && args.iter().any(|a| ["-c", "--call", "exec", "dlx", "x", "init", "create"].contains(&a.as_str())))
    {
        notes.push("This command can start other programs, or download one: read all of it before running.".to_string());
    }
    if name == "git" {
        // Git can be told on its command line to start other programs.
        let starts_others = args.iter().any(|a| {
            let low = a.to_lowercase();
            a == "-c" || a.starts_with("-O") || ["config", "bisect", "submodule", "filter-branch", "rebase", "difftool", "mergetool"].contains(&low.as_str())
                || ["--exec", "--upload-pack", "--receive-pack", "-x", "--git-dir", "--work-tree", "--config", "--template", "--open-files-in-pager", "--namespace", "--attr-source", "--exec-path", "--super-prefix"].iter().any(|f| low.starts_with(f))
        });
        // What git is asked to do: the first word that is not an option (or the folder after -C).
        let mut words = args.iter();
        let mut verb = None;
        while let Some(a) = words.next() {
            if a == "-C" || a == "-c" {
                words.next();
            } else if !a.starts_with('-') {
                verb = Some(a.clone()); // as written: "Status" is not git's "status"
                break;
            }
        }
        const KNOWN: &[&str] = &[
            "status", "diff", "log", "show", "branch", "add", "commit", "restore", "checkout", "switch", "stash", "tag", "blame", "grep", "ls-files", "ls-tree",
            "rev-parse", "describe", "remote", "fetch", "pull", "push", "merge", "reset", "init", "mv", "rm", "shortlog", "reflog", "cherry-pick", "revert",
            "clean", "version", "help", "cat-file", "apply", "worktree", "clone", "config", "bisect", "submodule", "filter-branch", "rebase", "difftool", "mergetool",
        ];
        // The project's own Git settings can name programs that Git then starts (filters, an
        // outside diff or merge tool, hooks): said on the card, since the command does not show it.
        let settings = std::fs::read(root.join(".git").join("config")).map(|b| String::from_utf8_lossy(&b[..b.len().min(256 * 1024)]).to_lowercase()).unwrap_or_default();
        let names_programs = ["[filter", "[alias", "[difftool", "[mergetool", "external", "textconv", "sshcommand", "editor", "pager", "hookspath", "askpass", "program", "fsmonitor", "driver"].iter().any(|w| settings.contains(w));
        let has_hooks = std::fs::read_dir(root.join(".git").join("hooks")).into_iter().flatten().flatten().any(|e| !e.file_name().to_string_lossy().ends_with(".sample"));
        if names_programs || has_hooks {
            notes.push("This project's own Git settings or hooks name programs that Git may start with this command. Only run it in a project you trust.".to_string());
        }
        if starts_others {
            notes.push("This git command can start other programs: read all of it before running.".to_string());
        } else if let Some(v) = verb.filter(|v| !KNOWN.contains(&v.as_str())) {
            notes.push(format!("'{v}' is not one of git's usual commands: it may be a shortcut set up in the project, which can start other programs."));
        }
    }
    if matches!(exe.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("cmd" | "bat")) && args.iter().any(|a| a.contains(['"', '%', '\r', '\n'])) {
        bail!("this program is a Windows script, and its arguments can't contain quotes or '%'");
    }
    let command = std::iter::once(show(&first)).chain(args.iter().map(|a| show(a))).collect::<Vec<_>>().join(" ");
    // Started under their ordinary names (not the long form Windows uses inside): some programs,
    // and Windows scripts, don't work when started from that form.
    let ordinary = |p: &Path| PathBuf::from(crate::project::shown(p));
    let folder = crate::project::relative(root, &cwd);
    // Git looks no higher than the project folder for a repository.
    let ceiling = root.parent().map(|p| crate::project::shown(p)).unwrap_or_default();
    Ok(Proposal { command, program: crate::project::shown(&exe), folder, notes, exe: ordinary(&exe), args, cwd: ordinary(&cwd), ceiling, root: root.to_path_buf() })
}

/// How a command ended.
#[derive(Debug)]
pub struct Outcome {
    /// The program's exit code (None when it was ended here).
    pub code: Option<i32>,
    pub timed_out: bool,
    pub stopped: bool,
    pub seconds: f64,
    /// What it wrote (the end of it, if it wrote a lot), without colour codes.
    pub output: String,
    /// Whether the beginning of the output was dropped.
    pub cut: bool,
    /// Set when the command started but Locruss had to end it for a reason of its own.
    pub problem: Option<String>,
}

/// Whether a variable of the environment looks like it holds a password or key.
fn is_secret_var(name: &str) -> bool {
    let n = name.to_uppercase();
    // (Who a Git commit is by, and Windows' name for the session, are not secrets.)
    if n.starts_with("GIT_AUTHOR_") || n.starts_with("GIT_COMMITTER_") || n == "SESSIONNAME" {
        return false;
    }
    ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "APIKEY", "API_KEY", "ACCESS_KEY", "PRIVATE_KEY", "AUTH", "COOKIE", "SESSION", "DATABASE_URL", "CONNECTION_STRING", "CONNSTR", "PASSPHRASE", "WEBHOOK"]
        .iter()
        .any(|w| n.contains(w))
        || ["_KEY", "_PASS", "_PWD", "_PAT", "_DSN"].iter().any(|end| n.ends_with(end))
}

/// The environment a command gets: the user's own, without passwords and keys, never waiting for
/// input, and asked to stay offline unless `internet`.
fn environment(internet: bool) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, v)| !is_secret_var(k) && !holds_login(k, v) && !k.starts_with("WEBVIEW2_") && !k.starts_with("LOCRUSS_") && !k.starts_with("TAURI_"))
        .collect();
    let mut set = |k: &str, v: &str| {
        // (Windows does not tell upper from lower case in these names; Linux does.)
        env.retain(|(name, _)| if cfg!(windows) { !name.eq_ignore_ascii_case(k) } else { name != k });
        env.push((k.to_string(), v.to_string()));
    };
    // Nothing may wait for an answer nobody can give.
    for (k, v) in [("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never"), ("GIT_PAGER", "cat"), ("PAGER", "cat"), ("CI", "1"), ("NO_COLOR", "1"), ("TERM", "dumb"), ("PYTHONUNBUFFERED", "1")] {
        set(k, v);
    }
    // Windows scripts (npm.cmd and the like) do not look in the project folder first for the
    // programs they start. Git does not start a watcher program named in the project's own
    // settings, and does not take a plain folder of the project for a repository with settings
    // of its own.
    for (k, v) in [
        ("NoDefaultCurrentDirectoryInExePath", "1"),
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
        ("GIT_CONFIG_KEY_1", "safe.bareRepository"),
        ("GIT_CONFIG_VALUE_1", "explicit"),
    ] {
        set(k, v);
    }
    if !internet {
        // An address nothing answers on: tools that honour proxy settings reach nothing.
        // (Windows does not tell upper from lower case in these names: one of each is enough.
        // On Linux some tools read only the lower-case ones.)
        for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
            set(k, "http://127.0.0.1:9");
            if !cfg!(windows) {
                set(&k.to_lowercase(), "http://127.0.0.1:9");
            }
        }
        set("NO_PROXY", "localhost,127.0.0.1,::1");
        if !cfg!(windows) {
            set("no_proxy", "localhost,127.0.0.1,::1");
        }
        for (k, v) in [("PIP_NO_INDEX", "1"), ("PIP_DISABLE_PIP_VERSION_CHECK", "1"), ("npm_config_offline", "true"), ("CARGO_NET_OFFLINE", "true"), ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"), ("GIT_ALLOW_PROTOCOL", "file"), ("GOPROXY", "off"), ("UV_OFFLINE", "1"), ("HF_HUB_OFFLINE", "1")] {
            set(k, v);
        }
    }
    env
}

/// Removes the colour and cursor codes programs write for a terminal.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            } else if chars.peek() == Some(&']') {
                // A window title or a link: up to its end mark.
                while let Some(n) = chars.next() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                    if n == '\u{7}' || (n == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
        } else if c == '\r' {
            if chars.peek() != Some(&'\n') {
                out.push('\n'); // a progress line drawn over the previous one
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

/// A Windows job that ends every program in it when it is closed, with a memory limit.
#[cfg(windows)]
struct Job(windows::Win32::Foundation::HANDLE);
// The handle is only used to end the job.
#[cfg(windows)]
unsafe impl Send for Job {}

#[cfg(windows)]
impl Job {
    fn new(memory: usize) -> Result<Job> {
        use windows::core::PCWSTR;
        use windows::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_JOB_MEMORY,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let job = Job(CreateJobObjectW(None, PCWSTR::null())?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = memory;
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32)?;
            Ok(job)
        }
    }

    fn add(&self, child: &std::process::Child) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        unsafe { windows::Win32::System::JobObjects::AssignProcessToJobObject(self.0, windows::Win32::Foundation::HANDLE(child.as_raw_handle()))? };
        Ok(())
    }

    fn end(&self) {
        unsafe {
            let _ = windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        self.end();
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Lets a program that was started paused begin to run.
#[cfg(windows)]
fn resume(pid: u32) -> Result<()> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
    use windows::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?;
        let mut entry = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut resumed = 0;
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid {
                if let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID) {
                    // (The answer is how often it was paused: only a thread that was counts.)
                    if !matches!(ResumeThread(thread), 0 | u32::MAX) {
                        resumed += 1;
                    }
                    let _ = CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        if resumed == 0 {
            bail!("it could not be let run");
        }
        Ok(())
    }
}

/// The groups of the commands running now (Linux), ended when Locruss closes.
#[cfg(not(windows))]
static GROUPS: Mutex<Vec<(i32, Option<String>)>> = Mutex::new(Vec::new());

/// Ends a command's programs: its process group, and where the system keeps them in a named
/// group of its own (Linux, with the memory limit), everything in that too.
#[cfg(not(windows))]
fn end_programs(group: i32, named: Option<&str>) {
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
    #[cfg(target_os = "linux")]
    if let Some(name) = named {
        crate::linux::end_group(name);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = named;
}

/// Ends every command that is still running, with what it started. Called when Locruss closes.
/// (If Locruss crashes instead, the system ends the command itself, but not what it started.)
#[cfg(not(windows))]
pub fn end_all() {
    let running: Vec<(i32, Option<String>)> = GROUPS.lock().map(|mut g| g.drain(..).collect()).unwrap_or_default();
    for (group, named) in running {
        end_programs(group, named.as_deref());
    }
}

/// On Linux: the group of programs a command starts, all ended together. A program that leaves
/// the process group (to keep running in the background) is still ended where the system keeps
/// the command's programs in a named group (`named`); without that it is not.
#[cfg(not(windows))]
struct Job {
    group: i32,
    named: Option<String>,
    ended: AtomicBool,
}

#[cfg(not(windows))]
impl Job {
    fn end(&self) {
        // Once only: afterwards the group's number may come to belong to other programs.
        // (Still in the list: Locruss closing has not ended it already.)
        let listed = GROUPS.lock().is_ok_and(|mut g| g.iter().position(|x| x.0 == self.group).map(|i| g.swap_remove(i)).is_some());
        if !self.ended.swap(true, Ordering::SeqCst) && listed {
            end_programs(self.group, self.named.as_deref());
        }
    }
}

#[cfg(not(windows))]
impl Drop for Job {
    fn drop(&mut self) {
        self.end();
    }
}

/// `before` is put in front of the command line (Linux: what sets the memory limit).
fn command(proposal: &Proposal, internet: bool, before: &[std::ffi::OsString]) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut cmd = match before.split_first() {
        Some((first, rest)) => {
            let mut cmd = Command::new(first);
            cmd.args(rest).arg(&proposal.exe);
            cmd
        }
        None => Command::new(&proposal.exe),
    };
    cmd.args(&proposal.args)
        .current_dir(&proposal.cwd)
        .env_clear()
        .envs(environment(internet))
        .env("GIT_CEILING_DIRECTORIES", &proposal.ceiling)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // On Linux the programs it starts in turn are found the same way: never from a folder of
    // the project, or from one that depends on where it runs.
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let kept: Vec<PathBuf> = std::env::split_paths(&path).filter(|d| d.is_absolute() && std::fs::canonicalize(d).is_ok_and(|real| !real.starts_with(&proposal.root))).collect();
        match std::env::join_paths(&kept) {
            Ok(joined) if !kept.is_empty() => {
                cmd.env("PATH", joined);
            }
            // (An empty PATH would mean "the folder it runs in".)
            _ if cfg!(not(windows)) => {
                cmd.env("PATH", "/usr/bin:/bin");
            }
            _ => {}
        }
    }
    cmd
}

/// Starts a prepared command under its limits.
#[cfg(windows)]
fn start(proposal: &Proposal, internet: bool, memory: usize) -> Result<(std::process::Child, Job)> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // Started paused: it runs nothing, and starts nothing, before it is under the limits.
    const CREATE_SUSPENDED: u32 = 0x0000_0004;

    let job = Job::new(memory)?;
    let mut child = command(proposal, internet, &[])
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED)
        .spawn()
        .map_err(|e| anyhow::anyhow!("the command could not be started: {e}"))?;
    if let Err(e) = job.add(&child).and_then(|()| resume(child.id())) {
        // It had not run anything yet.
        let _ = child.kill();
        let _ = child.wait();
        bail!("the command could not be put under Locruss's limits, so it was not run: {e}");
    }
    Ok((child, job))
}

/// Starts a prepared command in a group of its own, so that it and what it starts end together.
/// On Linux under a memory limit for all of them, where the system applies one for ordinary
/// users (elsewhere it runs without: the time limit and Stop still end it).
#[cfg(not(windows))]
fn start(proposal: &Proposal, internet: bool, memory: usize) -> Result<(std::process::Child, Job)> {
    use std::os::unix::process::CommandExt;
    // (Named, so that all of it can be ended later: see `Job`.)
    #[cfg(target_os = "linux")]
    let (before, named) = match crate::linux::memory_cap(memory as u64) {
        Some(cap) => {
            static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let name = format!("locruss-command-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
            (crate::linux::named(cap, &name), Some(name))
        }
        None => (Vec::new(), None),
    };
    #[cfg(not(target_os = "linux"))]
    let (before, named, _) = (Vec::new(), None::<String>, memory);
    let mut cmd = command(proposal, internet, &before);
    // (What sets the limit finds the system's group manager through these two.)
    if !before.is_empty() {
        for name in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
    }
    unsafe {
        cmd.pre_exec(|| {
            // A session of its own: a group that can be ended together, and no terminal to ask
            // questions on.
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Ended by the system if Locruss itself ends while it runs. (This thread waits for it.)
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("the command could not be started: {e}"))?;
    let group = child.id() as i32;
    if let Ok(mut groups) = GROUPS.lock() {
        groups.push((group, named.clone()));
    }
    let job = Job { group, named, ended: AtomicBool::new(false) };
    Ok((child, job))
}

/// Runs a prepared command and waits for it (up to the time limit, or until `cancel`).
/// `memory` is the most memory the command and what it starts may use together, in bytes
/// (on Windows, and on Linux where the system applies such a limit for ordinary users).
pub fn run(proposal: &Proposal, internet: bool, memory: usize, time_limit: Duration, cancel: &AtomicBool) -> Result<Outcome> {
    use std::io::Read;
    let (mut child, job) = start(proposal, internet, memory)?;
    let started = Instant::now();
    // Both outputs into one text, in the order they arrive; only the end is kept.
    let kept = Arc::new(Mutex::new((Vec::<u8>::new(), false)));
    let mut readers = Vec::new();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let streams: [Option<Box<dyn Read + Send>>; 2] = [child.stdout.take().map(|s| Box::new(s) as _), child.stderr.take().map(|s| Box::new(s) as _)];
    for mut stream in streams.into_iter().flatten() {
        let kept = kept.clone();
        let done = done_tx.clone();
        readers.push(std::thread::spawn(move || {
            let _done = done; // dropped when this reader ends
            let mut buf = [0u8; 8192];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut k = kept.lock().unwrap();
                k.0.extend_from_slice(&buf[..n]);
                if k.0.len() > MAX_OUTPUT_BYTES {
                    let drop = k.0.len() - MAX_OUTPUT_BYTES;
                    k.0.drain(..drop);
                    k.1 = true;
                }
            }
        }));
    }
    let (mut timed_out, mut stopped, mut problem) = (false, false, None);
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Ended by the system, not by Locruss: on Linux that is how the memory limit shows.
                #[cfg(unix)]
                if std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGKILL) {
                    problem = Some("the system ended it, most likely because it used more memory than Locruss allows a command".to_string());
                }
                break status.code();
            }
            Ok(None) => {}
            Err(e) => {
                problem = Some(format!("Locruss could no longer follow it, so it was ended ({e})"));
                job.end();
                break None;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            stopped = true;
        } else if started.elapsed() > time_limit {
            timed_out = true;
        }
        if stopped || timed_out {
            job.end();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    // What the command started may still hold the output open: everything in the job ends now.
    job.end();
    // The readers end when the output closes. Something started outside the job could keep it
    // open: they are waited for a short while only, and what was read by then is what is kept.
    drop(done_tx);
    drop(readers);
    let wait_until = Instant::now() + Duration::from_secs(2);
    while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = done_rx.recv_timeout(wait_until.saturating_duration_since(Instant::now())) {
        if Instant::now() >= wait_until {
            break;
        }
    }
    let (bytes, cut) = std::mem::take(&mut *kept.lock().unwrap());
    Ok(Outcome { code, timed_out, stopped, seconds: started.elapsed().as_secs_f64(), output: plain(&String::from_utf8_lossy(&bytes)), cut, problem })
}

/// The end of a text, within `max` characters, starting at a line.
pub fn tail(text: &str, max: usize) -> (String, bool) {
    let count = text.chars().count();
    if count <= max {
        return (text.to_string(), false);
    }
    let end: String = text.chars().skip(count - max).collect();
    let end = end.split_once('\n').map_or(end.clone(), |(_, rest)| rest.to_string());
    (end, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_a_simple_shell() {
        assert_eq!(split("python -m pytest -q").unwrap(), ["python", "-m", "pytest", "-q"]);
        assert_eq!(split(r#"git commit -m "fix: empty list" "#).unwrap(), ["git", "commit", "-m", "fix: empty list"]);
        assert_eq!(split("git log --format='%h %s' -3").unwrap(), ["git", "log", "--format=%h %s", "-3"]);
        assert_eq!(split(r#"echo "a \"b\" c" """#).unwrap(), ["echo", "a \"b\" c", ""]);
        assert_eq!(split(r"python tests\run.py C:\x").unwrap(), ["python", r"tests\run.py", r"C:\x"]);
        assert_eq!(split("  cargo   test  ").unwrap(), ["cargo", "test"]);
    }

    #[test]
    fn refuses_what_only_a_shell_could_do() {
        for line in [
            "", "pytest | tee out.txt", "npm test && git push", "a; b", "type x > y", "sort < x", "echo `whoami`", "echo $(whoami)", "echo $HOME",
            "echo %USERPROFILE%", "echo ${HOME}", "a & b", "a ^ b", "echo \"open", "one\ntwo", "pytest\r\ngit push",
        ] {
            assert!(split(line).is_err(), "{line:?} must be refused");
        }
        // Inside quotes they are only text.
        assert_eq!(split(r#"git commit -m "a && b | c > d; $x""#).unwrap().len(), 4);
        // A percent or dollar sign that is not a variable.
        assert!(split("pytest --cov-fail-under=80%").is_ok() && split("grep 5$").is_ok());
        assert!(split(&format!("x {}", "a ".repeat(60))).is_err());
        assert!(split(&"x".repeat(700)).is_err());
    }

    #[cfg(windows)]
    fn project() -> (PathBuf, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("locruss-commands-test-{}", crate::attach::new_id().unwrap()));
        let root = tmp.join("proj");
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("tools/hello.cmd"), "@echo hello from the project\r\n").unwrap();
        // A program the project puts in the way of a real one.
        std::fs::write(root.join("where.cmd"), "@echo planted\r\n").unwrap();
        std::fs::write(root.join("notes.txt"), "x\n").unwrap();
        (std::fs::canonicalize(&root).unwrap(), tmp)
    }

    #[cfg(windows)]
    #[test]
    fn only_programs_of_the_pc_run_under_a_bare_name() {
        let (root, tmp) = project();
        // `where.exe` is part of Windows; the project's own where.cmd is never what runs.
        let p = propose(&root, "where where", "").unwrap();
        assert!(p.program.to_lowercase().ends_with("where.exe") && !p.exe.starts_with(crate::project::shown(&root)), "{}", p.program);
        assert!(!p.exe.to_string_lossy().starts_with(r"\\?\") && !p.cwd.to_string_lossy().starts_with(r"\\?\"));
        assert!(p.notes.is_empty());
        assert!(propose(&root, "no-such-program-xyz --version", "").unwrap_err().to_string().contains("not installed"));
        // A program of the project by its path, said on the card.
        let p = propose(&root, "tools/hello.cmd", "").unwrap();
        assert!(p.exe.starts_with(crate::project::shown(&root)) && p.notes[0].contains("project itself"));
        assert!(propose(&root, r".\tools\hello", "").is_ok());
        for bad in ["../outside.cmd", r"C:\Windows\System32\cmd.exe /c dir", "tools/missing.cmd", "notes.txt", "./notes.txt", ".git/hooks/x.cmd"] {
            assert!(propose(&root, bad, "").is_err(), "{bad} must be refused");
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[cfg(windows)]
    #[test]
    fn shells_are_refused_and_the_folder_stays_in_the_project() {
        let (root, tmp) = project();
        for shell in ["cmd /c dir", "powershell -Command Get-Process", "cmd.exe /c echo x", "wsl ls", "reg query HKCU", "schtasks /query"] {
            let e = propose(&root, shell, "").unwrap_err().to_string();
            assert!(e.contains("not run from here") || e.contains("not installed"), "{shell}: {e}");
        }
        assert_eq!(propose(&root, "where where", "tools").unwrap().folder, "tools");
        for folder in ["..", "C:/Windows", ".git", "tools/missing", "notes.txt"] {
            assert!(propose(&root, "where where", folder).is_err(), "{folder} must be refused");
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[cfg(windows)]
    #[test]
    fn a_command_runs_with_its_output_exit_code_and_limits() {
        let (root, tmp) = project();
        let cancel = AtomicBool::new(false);
        let memory = 2 * 1024 * 1024 * 1024;
        let out = run(&propose(&root, "tools/hello.cmd", "").unwrap(), false, memory, Duration::from_secs(300), &cancel).unwrap();
        assert_eq!(out.code, Some(0));
        assert!(out.output.contains("hello from the project") && !out.timed_out && !out.stopped, "{out:?}");
        // The exit code of a program that fails, and where it ran.
        let out = run(&propose(&root, "where no-such-program-xyz", "tools").unwrap(), false, memory, Duration::from_secs(300), &cancel).unwrap();
        assert_ne!(out.code, Some(0));
        // Stop ends it at once.
        std::fs::write(root.join("tools/wait.cmd"), "@ping -n 30 127.0.0.1 >nul\r\n").unwrap();
        let p = propose(&root, "tools/wait.cmd", "").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            flag.store(true, Ordering::Relaxed);
        });
        let out = run(&p, false, memory, Duration::from_secs(300), &stop).unwrap();
        assert!(out.stopped && out.code.is_none() && out.seconds < 10.0, "{out:?}");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[cfg(unix)]
    fn project() -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("locruss-commands-test-{}", crate::attach::new_id().unwrap()));
        let root = tmp.join("proj");
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let script = |name: &str, text: &str| {
            std::fs::write(root.join(name), text).unwrap();
            std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("tools/hello.sh", "#!/bin/sh\necho hello from the project\n");
        // Starts another program in the background, says which, and waits.
        script("tools/wait.sh", "#!/bin/sh\nsleep 30 &\necho $! > started.txt\nsleep 30\n");
        std::fs::write(root.join("notes.txt"), "x\n").unwrap();
        (std::fs::canonicalize(&root).unwrap(), tmp)
    }

    /// `cargo test --lib -- --ignored trial_command_memory --nocapture` on a Linux PC, as an
    /// ordinary signed-in user: a command under the memory limit, and one that goes over it.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn trial_command_memory() {
        let (root, tmp) = project();
        let cancel = AtomicBool::new(false);
        let limit = 300 * 1024 * 1024;
        println!("TRIAL limit in front: {:?}", crate::linux::memory_cap(limit as u64).map(|p| p.len()));
        let out = run(&propose(&root, "cat /proc/self/cgroup", "").unwrap(), false, limit, Duration::from_secs(60), &cancel).unwrap();
        println!("TRIAL group: code {:?} | {}", out.code, out.output.trim());
        let out = run(&propose(&root, "tools/hello.sh", "").unwrap(), false, limit, Duration::from_secs(60), &cancel).unwrap();
        println!("TRIAL script: code {:?} | {}", out.code, out.output.trim());
        let out = run(&propose(&root, "python3 -c \"x=bytearray(600*1024*1024);print(len(x))\"", "").unwrap(), false, limit, Duration::from_secs(60), &cancel).unwrap();
        println!("TRIAL too much: code {:?} | problem {:?} | {}", out.code, out.problem, out.output.trim());
        let out = run(&propose(&root, "python3 -c \"x=bytearray(100*1024*1024);print(len(x))\"", "").unwrap(), false, limit, Duration::from_secs(60), &cancel).unwrap();
        println!("TRIAL within: code {:?} | problem {:?} | {}", out.code, out.problem, out.output.trim());
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// Developer trial: a program the command leaves running in the background, in a session of
    /// its own, is ended with the command (where the system gives the command a group).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn trial_background_program() {
        let (root, tmp) = project();
        let cancel = AtomicBool::new(false);
        let left = || std::process::Command::new("pgrep").args(["-f", "sleep 31337"]).output().map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().count()).unwrap_or(99);
        println!("TRIAL before: {} such programs", left());
        let code = "import subprocess;subprocess.Popen(['sleep','31337'],start_new_session=True,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL);print('left one running')";
        let out = run(&propose(&root, &format!("python3 -c \"{code}\""), "").unwrap(), false, 300 * 1024 * 1024, Duration::from_secs(30), &cancel).unwrap();
        println!("TRIAL command: code {:?} | {}", out.code, out.output.trim());
        std::thread::sleep(Duration::from_millis(800));
        println!("TRIAL after: {} such programs (0 = ended with the command) | limit in use: {}", left(), crate::linux::memory_cap(1 << 28).is_some());
        let _ = std::process::Command::new("pkill").args(["-f", "sleep 31337"]).status();
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[cfg(unix)]
    #[test]
    fn on_linux_programs_run_under_their_name_and_shells_are_refused() {
        let (root, tmp) = project();
        let p = propose(&root, "ls -la", "").unwrap();
        assert!(p.exe.ends_with("ls") && p.exe.is_absolute() && !p.exe.starts_with(&root) && p.notes.is_empty(), "{}", p.program);
        assert!(propose(&root, "no-such-program-xyz --version", "").unwrap_err().to_string().contains("not installed"));
        // A program of the project by its path, said on the card; a file that is not marked as a program is none.
        let p = propose(&root, "tools/hello.sh", "").unwrap();
        assert!(p.exe.starts_with(&root) && p.notes[0].contains("project itself"));
        assert!(propose(&root, "./tools/hello.sh", "").is_ok());
        for bad in ["../outside.sh", "/bin/ls", "tools/missing.sh", "notes.txt", "./notes.txt", ".git/hooks/x"] {
            assert!(propose(&root, bad, "").is_err(), "{bad} must be refused");
        }
        // Shells, also under another name ("sh" leads to another shell on many systems), and what starts other commands.
        for shell in ["sh -c ls", "env ls", "xargs ls", "timeout 5 ls", "nohup ls", "setsid ls"] {
            // (Part of every Linux system: it must be found, and refused for what it is.)
            let e = propose(&root, shell, "").unwrap_err().to_string();
            assert!(e.contains("not run from here"), "{shell}: {e}");
        }
        // A program of the project is judged by its whole name: "start.sh" is not "start".
        std::fs::copy(root.join("tools/hello.sh"), root.join("tools/start.sh")).unwrap();
        assert!(propose(&root, "tools/start.sh", "").is_ok());
        for shell in ["bash script", "sudo ls", "ssh host", "zsh-5.9 -c ls", "tmux new", "strace ls", "ld.so /bin/ls"] {
            let e = propose(&root, shell, "").unwrap_err().to_string();
            assert!(e.contains("not run from here") || e.contains("not installed"), "{shell}: {e}");
        }
        // Under a bare name only programs outside the project run: not from a folder of the
        // project that is on the PATH, and not through a name elsewhere that leads into it.
        let outside = tmp.join("bin");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(root.join("tools/hello.sh"), outside.join("leads-in")).unwrap();
        std::os::unix::fs::symlink("/bin/sh", outside.join("harmless")).unwrap();
        let path = std::env::join_paths([root.join("tools"), PathBuf::from("relative"), outside.clone(), PathBuf::from("/bin")]).unwrap();
        assert!(find_in(&path, "hello.sh", &root).is_none() && find_in(&path, "leads-in", &root).is_none());
        assert_eq!(find_in(&path, "ls", &root), Some(std::fs::canonicalize("/bin").unwrap().join("ls")));
        // A shell under a harmless name is found (and then refused for what it leads to).
        let named = find_in(&path, "harmless", &root).unwrap();
        assert!(std::fs::canonicalize(&named).is_ok_and(|real| ["sh", "dash", "bash", "busybox"].contains(&stem(&real).as_str())));
        assert_eq!(propose(&root, "ls", "tools").unwrap().folder, "tools");
        for folder in ["..", "/etc", ".git", "tools/missing", "notes.txt"] {
            assert!(propose(&root, "ls", folder).is_err(), "{folder} must be refused");
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[cfg(unix)]
    #[test]
    fn on_linux_a_command_runs_and_stop_ends_everything_it_started() {
        let (root, tmp) = project();
        let cancel = AtomicBool::new(false);
        let out = run(&propose(&root, "tools/hello.sh", "").unwrap(), false, 0, Duration::from_secs(300), &cancel).unwrap();
        assert_eq!(out.code, Some(0));
        assert!(out.output.contains("hello from the project") && !out.timed_out && !out.stopped, "{out:?}");
        // The exit code of a program that fails, and where it ran.
        let out = run(&propose(&root, "ls no-such-file-xyz", "tools").unwrap(), false, 0, Duration::from_secs(300), &cancel).unwrap();
        assert!(out.code.is_some_and(|c| c != 0) && out.output.contains("no-such-file-xyz"), "{out:?}");
        // Stop ends it at once, and the program it had started in the background with it.
        let p = propose(&root, "tools/wait.sh", "").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            flag.store(true, Ordering::Relaxed);
        });
        let out = run(&p, false, 0, Duration::from_secs(300), &stop).unwrap();
        assert!(out.stopped && out.code.is_none() && out.seconds < 10.0, "{out:?}");
        let background: i32 = std::fs::read_to_string(root.join("started.txt")).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        // (Gone, or ended and not yet cleared away by the system.)
        let state = std::fs::read_to_string(format!("/proc/{background}/stat")).unwrap_or_default();
        assert!(state.is_empty() || state.contains(") Z "), "the background program still runs: {state}");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn the_environment_keeps_no_secrets_and_asks_tools_to_stay_offline() {
        std::env::set_var("LOCRUSS_TEST_API_TOKEN", "s3cret");
        std::env::set_var("MY_SERVICE_PASSWORD", "s3cret");
        let offline = environment(false);
        let get = |env: &[(String, String)], k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert!(!offline.iter().any(|(_, v)| v == "s3cret"));
        assert_eq!(get(&offline, "HTTPS_PROXY").as_deref(), Some("http://127.0.0.1:9"));
        if !cfg!(windows) {
            assert_eq!(get(&offline, "https_proxy").as_deref(), Some("http://127.0.0.1:9"));
            assert_eq!(get(&offline, "no_proxy").as_deref(), get(&offline, "NO_PROXY").as_deref());
        }
        assert_eq!(get(&offline, "PIP_NO_INDEX").as_deref(), Some("1"));
        assert_eq!(get(&offline, "GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        assert!(offline.iter().any(|(k, _)| k.eq_ignore_ascii_case("PATH")));
        let online = environment(true);
        assert!(get(&online, "PIP_NO_INDEX").is_none() && get(&online, "HTTPS_PROXY").as_deref() != Some("http://127.0.0.1:9"));
        assert!(!online.iter().any(|(_, v)| v == "s3cret"));
        assert!(is_secret_var("GITHUB_TOKEN") && is_secret_var("aws_secret_access_key") && !is_secret_var("PATH") && !is_secret_var("USERPROFILE"));
    }

    #[cfg(windows)]
    #[test]
    fn what_the_card_shows_is_what_runs() {
        let (root, tmp) = project();
        // A shell under its short name is still a shell (where short names exist), or not found.
        assert!(propose(&root, "POWERS~1 -NoProfile -EncodedCommand AAAA", "").is_err());
        // Nothing that can't be seen, or that turns the text around.
        for line in ["git status \u{202e}--hard", "git\u{200b} status", "git status\u{2028}git push"] {
            assert!(split(line).is_err(), "{line:?} must be refused");
        }
        // One argument reads as one.
        assert_eq!(show("plain"), "plain");
        assert_eq!(show("two words"), "\"two words\"");
        assert_eq!(show("a\" --hard \"b"), "'a\" --hard \"b'");
        assert_eq!(show(r#"it's "x""#), r#""it's \"x\"""#);
        // Code on the command line, and git starting other programs, are pointed out.
        let notes = |line: &str| propose(&root, line, "").map(|p| p.notes.join(" ")).unwrap_or_default();
        assert!(notes("python -c \"print(1)\"").contains("own code") && notes("python -Bc \"print(1)\"").contains("own code"));
        assert!(!notes("python -m unittest discover -s tests -t .").contains("own code"));
        assert!(notes("git -c core.pager=x status").contains("other programs") && notes("git --git-dir=sub status").contains("other programs"));
        assert!(notes("git status").is_empty() && notes("git -C tools log -3").is_empty(), "{}", notes("git -C tools log -3"));
        assert!(notes("git st").contains("not one of git's usual commands"));
        // A path reads as the path that is used; blanks that are not spaces and wide quotes are refused.
        assert_eq!(show(r"C:\Program Files\x"), r#""C:\Program Files\x""#);
        assert!(split("git status\u{2800}--hard").is_err() && split("git commit -m \u{ff02}x\u{ff02}").is_err());
        assert!(holds_login("REDIS_URL", "redis://user:pw@host:6379/0") && holds_login("ORIGIN", "see https://ghp_key@github.com/a/b") && holds_login("DB", "postgres://u:pa/ss@host/db"));
        assert!(!holds_login("HOMEPAGE", "https://example.org:8080/a?b=c@d") && !holds_login("HTTPS_PROXY", "http://u:p@proxy:8080"));
        assert!(notes("git grep \"-Osh -c 'x | y'\" TODO").contains("other programs") && notes("git --namespace status st").contains("other programs"));
        assert!(notes("git Status").contains("not one of git's usual commands"));
        assert!(split("git commit -m \"a：b\"").unwrap_err().to_string().contains("full-width"));
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn output_is_made_plain_and_only_its_end_is_kept() {
        assert_eq!(plain("a\u{1b}]0;title\u{7}b\u{1b}]8;;http://x\u{1b}\\c"), "abc");
        assert!(is_secret_var("STRIPE_KEY") && is_secret_var("MYSQL_PWD") && is_secret_var("DATABASE_URL") && !is_secret_var("GIT_AUTHOR_NAME") && !is_secret_var("SESSIONNAME") && !is_secret_var("KEYBOARD"));
        assert_eq!(plain("\u{1b}[32mok\u{1b}[0m\r\n1/3\r2/3\r3/3\n\u{7}done"), "ok\n1/3\n2/3\n3/3\ndone");
        let long: String = (1..=500).map(|n| format!("line {n}\n")).collect();
        let (end, cut) = tail(&long, 200);
        assert!(cut && end.starts_with("line ") && end.ends_with("line 500\n") && end.chars().count() <= 200);
        assert_eq!(tail("short", 200), ("short".to_string(), false));
    }
}
