//! Linux only: the sandbox for the AI engines (made with bubblewrap, the program desktop Linux
//! uses for its own app sandboxes) and a memory limit for programs Locruss starts (through the
//! system's own program groups).
//!
//! - **Sandbox:** inside it an engine has no network, sees no other programs, and can read only
//!   the system's program files, its own files and the model. It can write only in one folder
//!   Locruss gives it. None of the user's files, no settings, a reduced environment. The graphics
//!   card's devices are passed in, so the engine works as fast as outside.
//! - **Memory limit:** `systemd-run --user --scope`, which puts the program and everything it
//!   starts in a group of its own with a ceiling. Used only where the system applies the ceiling
//!   (found out once); elsewhere the program runs without one.

use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// bubblewrap, from the system's own folders only (never from a folder named in PATH).
pub fn bwrap() -> Result<&'static str, String> {
    ["/usr/bin/bwrap", "/bin/bwrap"].into_iter().find(|p| Path::new(p).is_file()).ok_or_else(|| "bubblewrap is not installed: install the package \"bubblewrap\"".to_string())
}

/// bubblewrap's arguments for the system's program files, read-only: `/usr`, and the folders the
/// system's libraries are found from (links into `/usr` on most systems, folders on some).
pub fn system_binds() -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--ro-bind", "/usr", "/usr"].iter().map(OsString::from).collect();
    for dir in ["/lib", "/lib64", "/lib32", "/bin", "/sbin"] {
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.file_type().is_symlink() => {
                if let Ok(to) = std::fs::read_link(dir) {
                    args.extend(["--symlink".into(), to.into_os_string(), dir.into()]);
                }
            }
            Ok(m) if m.is_dir() => args.extend(["--ro-bind", dir, dir].iter().map(OsString::from)),
            _ => {}
        }
    }
    args.extend(["--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache"].iter().map(OsString::from));
    args
}

/// Why the sandbox itself could not be made, from bubblewrap's own words, with the usual cause
/// named: systems that do not let ordinary programs make one.
pub fn not_made(line: &str) -> String {
    let said: String = line.chars().take(200).collect();
    let forbidden = ["uid map", "Permission denied", "Operation not permitted", "user namespace", "RTM_NEWADDR"].iter().any(|w| said.contains(w));
    format!(
        "the sandbox could not be made: {said}{}",
        if forbidden { " (this system does not let ordinary programs make a sandbox; on Ubuntu 24.04 and later that is the setting kernel.apparmor_restrict_unprivileged_userns)" } else { "" }
    )
}

/// Whether a sandboxed engine is given this variable of Locruss's environment: only what
/// graphics drivers and the language of messages need. No home folder, no session, no display,
/// none of the keys and tokens other programs keep there.
fn sandbox_may_see(name: &str) -> bool {
    !crate::server::is_engine_setting(name)
        && (matches!(name, "LANG" | "LANGUAGE" | "TZ" | "DRI_PRIME" | "AMD_VULKAN_ICD")
            || ["LC_", "VK_", "__VK", "MESA_", "RADV_", "__NV", "__GL", "__EGL", "CUDA_", "NVIDIA_", "OMP_"].iter().any(|p| name.starts_with(p)))
}

/// The whole environment of a sandboxed engine.
pub fn sandbox_env() -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os().filter(|(k, _)| sandbox_may_see(&k.to_string_lossy())).collect();
    env.push(("PATH".into(), "/usr/bin:/bin".into()));
    env.push(("HOME".into(), "/tmp".into())); // an empty folder of its own (drivers keep small caches there)
    env
}

/// The command line that runs an engine program in the sandbox: bubblewrap first, the engine's
/// own arguments last. `readable` (the engine's folder, the model's files) is all it can read
/// besides the system's program files, `work` the only folder it can write in; each is at the
/// same path inside as outside. The environment is the caller's to set (`sandbox_env`): nothing
/// secret is put on a command line, which other programs can read.
pub fn engine_sandbox(exe: &Path, args: &[OsString], bin_dir: &Path, readable: &[&Path], work: &Path) -> Result<Vec<OsString>, String> {
    let mut all: Vec<OsString> = vec![bwrap()?.into()];
    let mut add = |list: &[&str]| all.extend(list.iter().map(OsString::from));
    // No network, no sight of other programs, ended with Locruss, no terminal to type into.
    add(&["--unshare-all", "--die-with-parent", "--new-session", "--cap-drop", "ALL"]);
    // (What sets a memory limit in front of this needs these two; the engine does not get them.)
    add(&["--unsetenv", "XDG_RUNTIME_DIR", "--unsetenv", "DBUS_SESSION_BUS_ADDRESS"]);
    all.extend(system_binds());
    let mut add = |list: &[&str]| all.extend(list.iter().map(OsString::from));
    // Where graphics drivers are told about (the files themselves are under /usr).
    for dir in ["/etc/vulkan", "/etc/glvnd", "/etc/OpenCL"] {
        add(&["--ro-bind-try", dir, dir]);
    }
    add(&["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
    // The graphics card: its devices, and the read-only facts drivers look up to find it.
    add(&["--dev-bind-try", "/dev/dri", "/dev/dri", "--dev-bind-try", "/dev/dxg", "/dev/dxg"]);
    for dir in ["/sys/dev/char", "/sys/devices"] {
        add(&["--ro-bind-try", dir, dir]);
    }
    for entry in std::fs::read_dir("/dev").into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("nvidia") {
            all.extend(["--dev-bind-try".into(), entry.path().into_os_string(), entry.path().into_os_string()]);
        }
    }
    for path in readable {
        if !path.is_absolute() {
            return Err(format!("{} is not a full path", path.display()));
        }
        all.extend(["--ro-bind".into(), path.as_os_str().to_os_string(), path.as_os_str().to_os_string()]);
    }
    all.extend(["--bind".into(), work.as_os_str().to_os_string(), work.as_os_str().to_os_string()]);
    all.extend(["--chdir".into(), bin_dir.as_os_str().to_os_string(), "--".into(), exe.as_os_str().to_os_string()]);
    all.extend(args.iter().cloned());
    Ok(all)
}

/// Runs a program to its end with a time limit and returns its exit code and what it printed.
fn run_briefly(mut cmd: std::process::Command, limit: Duration) -> Result<(Option<i32>, String), String> {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    // Each stream is read on a thread of its own, so a full one can't stall the program and a
    // program that hangs can't stall this.
    let read = |from: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(from) = from {
                let _ = from.take(1 << 20).read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).to_string()
        })
    };
    let out = read(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let started = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if started.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in time".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok((code, format!("{}\n{}", out.join().unwrap_or_default(), err.join().unwrap_or_default())))
}

/// Whether an engine can be run inside the sandbox on this PC: the sandbox can be made, the
/// engine starts in it, and it sees exactly the graphics devices it sees outside (otherwise it
/// would quietly work without the graphics card, many times slower). The reason when it can't.
pub fn engine_sandbox_works(exe: &Path, bin_dir: &Path, engine_dir: &Path, work: &Path) -> Result<(), String> {
    let outside = crate::engine::probe(exe).map_err(|e| format!("{e:#}"))?;
    let argv = engine_sandbox(exe, &["--list-devices".into()], bin_dir, &[engine_dir], work)?;
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]).env_clear().envs(sandbox_env());
    let (code, text) = run_briefly(cmd, Duration::from_secs(30)).map_err(|e| format!("the engine could not be tried in the sandbox: {e}"))?;
    // Not started at all (the sandbox itself failed): said with bubblewrap's own words.
    if let Some(line) = text.lines().find(|l| l.starts_with("bwrap:")) {
        return Err(not_made(line));
    }
    if code != Some(0) {
        return Err(format!("the engine does not start in the sandbox ({})", code.map_or("ended by the system".to_string(), |c| format!("code {c}"))));
    }
    let inside = crate::engine::devices_in(&text).map_err(|e| format!("{e:#}"))?;
    // Compared by name: the free memory printed beside a device changes from moment to moment.
    let names = |d: &[String]| d.iter().map(|x| x.split(" (").next().unwrap_or(x).trim().to_string()).collect::<Vec<_>>();
    if names(&inside) != names(&outside) {
        return Err(format!("the engine does not see the same graphics devices in the sandbox ({} instead of {})", inside.len(), outside.len()));
    }
    Ok(())
}

/// What to put in front of a program's command line so that it, and everything it starts, may
/// use at most `bytes` of memory together (and no swap beyond it). None where the system does not
/// apply such a ceiling for ordinary users: found out once while Locruss is open, by starting a
/// program under a ceiling and reading back the ceiling the system gave it.
pub fn memory_cap(bytes: u64) -> Option<Vec<OsString>> {
    static TOOL: OnceLock<Option<&'static str>> = OnceLock::new();
    let prefix = |tool: &str, bytes: u64| -> Vec<OsString> {
        let mut p: Vec<OsString> = [tool, "--user", "--scope", "--quiet", "--collect", "-p"].iter().map(OsString::from).collect();
        p.push(format!("MemoryMax={bytes}").into());
        p.extend(["-p", "MemorySwapMax=0", "--"].iter().map(OsString::from));
        p
    };
    let tool = *TOOL.get_or_init(|| {
        let tool = ["/usr/bin/systemd-run", "/bin/systemd-run"].into_iter().find(|p| Path::new(p).is_file())?;
        const TRIED: u64 = 256 * 1024 * 1024;
        let argv = prefix(tool, TRIED);
        let mut cmd = std::process::Command::new(&argv[0]);
        cmd.args(&argv[1..]).args(["/bin/sh", "-c", "cat \"/sys/fs/cgroup$(cut -d: -f3- /proc/self/cgroup)/memory.max\""]);
        let (code, text) = run_briefly(cmd, Duration::from_secs(15)).ok()?;
        (code == Some(0) && text.lines().any(|l| l.trim() == TRIED.to_string())).then_some(tool)
    });
    // (Never so low that the program could not even start.)
    tool.map(|tool| prefix(tool, bytes.max(64 * 1024 * 1024)))
}

/// Gives the group of programs that `memory_cap` makes a name (a letter, digits and dashes), so
/// that `end_group` can end all of it later.
pub fn named(mut cap: Vec<OsString>, name: &str) -> Vec<OsString> {
    let at = cap.iter().position(|a| a == "--").unwrap_or(cap.len());
    cap.insert(at, format!("--unit={name}").into());
    cap
}

/// Ends every program still in a named group: also one that left the command's own process
/// group (started to keep running in the background), which ending that group does not reach.
pub fn end_group(name: &str) {
    let Some(tool) = ["/usr/bin/systemctl", "/bin/systemctl"].into_iter().find(|p| Path::new(p).is_file()) else { return };
    let mut cmd = std::process::Command::new(tool);
    // (Every program in it, which is what this does unless told otherwise; the option that says
    // so has a different name on older systems.)
    cmd.args(["--user", "kill", "--signal=SIGKILL"]).arg(format!("{name}.scope"));
    // (An error only says the group is gone already, which is the usual case.)
    let _ = run_briefly(cmd, Duration::from_secs(5));
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    #[test]
    fn the_engine_sandbox_names_only_what_it_is_given() {
        if super::bwrap().is_err() {
            return; // not installed here
        }
        let args = super::engine_sandbox(Path::new("/opt/e/llama-server"), &[OsString::from("--port"), OsString::from("1")], Path::new("/opt/e"), &[Path::new("/opt/e"), Path::new("/models/m.gguf")], Path::new("/run/w")).unwrap();
        let text: Vec<String> = args.iter().map(|a| a.to_string_lossy().to_string()).collect();
        let joined = text.join(" ");
        assert!(joined.contains("--unshare-all") && joined.contains("--die-with-parent"));
        assert!(joined.contains("--ro-bind /models/m.gguf /models/m.gguf") && joined.contains("--bind /run/w /run/w"));
        assert!(joined.ends_with("--chdir /opt/e -- /opt/e/llama-server --port 1"));
        // Nothing of the user's is passed in, and no key is on the command line.
        assert!(!joined.contains("/home") && !joined.contains("--setenv") && joined.contains("--unsetenv XDG_RUNTIME_DIR"));
        assert!(super::engine_sandbox(Path::new("/e/x"), &[], Path::new("/e"), &[Path::new("models/m.gguf")], Path::new("/w")).is_err());
        assert!(!super::sandbox_env().iter().any(|(k, _)| k == "LLAMA_API_KEY" || k == "XDG_RUNTIME_DIR" || k == "DBUS_SESSION_BUS_ADDRESS"));
    }

    /// `cargo test --lib -- --ignored trial_memory_cap --nocapture` on a Linux PC.
    #[test]
    #[ignore]
    fn trial_memory_cap() {
        println!("TRIAL memory cap: {:?}", super::memory_cap(1 << 30));
    }
}
