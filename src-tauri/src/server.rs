//! Runs the engine (llama-server) as a hidden background process and tracks whether it is
//! ready to chat: Stopped -> Starting -> Loading -> Testing -> Ready (or Error).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::process::{Child, Command};

use crate::engine::Installed;
use crate::paths::Paths;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Stopped,
    Starting,
    Loading,
    Testing,
    Ready,
    Error,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub message: String,
    pub model: Option<String>,
    pub engine: Option<String>,
    /// The loaded model can see images (its vision add-on is loaded).
    pub vision: bool,
    /// Context size the engine runs with (0 when stopped).
    pub ctx_size: u32,
}

impl Status {
    fn stopped() -> Self {
        Status { phase: Phase::Stopped, message: "No model currently running.".into(), model: None, engine: None, vision: false, ctx_size: 0 }
    }
}

/// The engines (llama.cpp, stable-diffusion.cpp) read many settings from LLAMA_* / GGML_* / SD_*
/// environment variables (some enable tools, downloads, remote connections or extra keys). Settings
/// made on this PC for other uses must not silently reconfigure Locruss's private engines, so none are
/// passed on. Neither are Hugging Face tokens or proxy settings: the engines never go online for
/// Locruss, so they have no use for them.
pub fn keep_engine_private(cmd: &mut tokio::process::Command) {
    for (k, _) in std::env::vars_os() {
        if !engine_may_see(&k.to_string_lossy()) {
            cmd.env_remove(&k);
        }
    }
}

/// Whether an engine started without a sandbox is given this variable of Locruss's environment.
/// On Linux only what programs and graphics drivers need: tokens,
/// keys and paths that other tools keep in the environment stay out of the engine's reach. (Not
/// `LD_LIBRARY_PATH`: the engine's libraries are only ever its own, from its own folder.)
pub fn engine_may_see(name: &str) -> bool {
    if is_engine_setting(name) {
        return false;
    }
    if cfg!(windows) {
        return true;
    }
    matches!(
        name,
        "PATH" | "HOME" | "USER" | "LOGNAME" | "LANG" | "LANGUAGE" | "TZ" | "TMPDIR" | "DISPLAY" | "WAYLAND_DISPLAY" | "DRI_PRIME"
            | "XDG_RUNTIME_DIR" | "XDG_CACHE_HOME" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" | "XDG_DATA_DIRS" | "XDG_CONFIG_DIRS" | "AMD_VULKAN_ICD"
    ) || ["LC_", "VK_", "__VK", "MESA_", "RADV_", "__NV", "__GL", "__EGL", "CUDA_", "NVIDIA_", "OMP_"].iter().any(|p| name.starts_with(p))
}

/// Starts an engine that runs without a sandbox. On Linux the system ends it when Locruss ends,
/// however Locruss ends (closed, crashed or killed): Linux ties that to the thread that started
/// the program, so it is started from a thread of its own that stays for as long as it runs.
pub(crate) fn spawn_engine(mut cmd: tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    #[cfg(target_os = "linux")]
    {
        let me = std::process::id();
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // Locruss ended between starting it and this line: nothing would end it later.
                if libc::getppid() as u32 != me {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let runtime = tokio::runtime::Handle::current();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("engine-parent".into()).spawn(move || {
            let child = {
                let _in = runtime.enter();
                cmd.spawn()
            };
            let pid = child.as_ref().ok().and_then(|c| c.id());
            if tx.send(child).is_err() {
                return; // nobody took it: dropped here, which ends it
            }
            // Stays while the program is a running child of Locruss.
            let mine = format!("PPid:\t{me}\n");
            while let Some(pid) = pid {
                match std::fs::read_to_string(format!("/proc/{pid}/status")) {
                    Ok(status) if !status.contains(&mine) => break,
                    // Gone. (Any other trouble reading is not a reason to leave: leaving ends the engine.)
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    _ => std::thread::sleep(Duration::from_millis(500)),
                }
            }
        })?;
        rx.recv().map_err(|_| std::io::Error::other("the engine's thread ended"))?
    }
    #[cfg(not(target_os = "linux"))]
    cmd.spawn()
}

pub fn is_engine_setting(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["LLAMA_", "GGML_", "SD_", "HF_", "HUGGING_FACE_", "HUGGINGFACE_"].iter().any(|p| n.starts_with(p))
        || matches!(n.as_str(), "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY")
}

/// What a sandboxed program gets of Locruss's own environment: only what Windows programs and
/// graphics drivers need. Everything else (tokens, keys and paths that other tools keep in
/// environment variables) stays out of reach of a model file that took the engine over.
pub fn sandbox_env(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    !is_engine_setting(name)
        && (matches!(
            n.as_str(),
            "SYSTEMROOT" | "SYSTEMDRIVE" | "WINDIR" | "PATH" | "PATHEXT" | "COMSPEC" | "TEMP" | "TMP" | "OS"
                | "NUMBER_OF_PROCESSORS" | "PROGRAMDATA" | "PROGRAMFILES" | "PROGRAMFILES(X86)" | "PROGRAMW6432"
                | "COMMONPROGRAMFILES" | "COMMONPROGRAMFILES(X86)" | "COMMONPROGRAMW6432" | "ALLUSERSPROFILE" | "PUBLIC"
                | "DRIVERDATA" | "USERPROFILE" | "LOCALAPPDATA" | "APPDATA" | "HOMEDRIVE" | "HOMEPATH"
        ) || ["PROCESSOR_", "VK_", "CUDA_", "NVIDIA_", "DISABLE_LAYER_", "ENABLE_LAYER_", "OMP_"].iter().any(|p| n.starts_with(p)))
}

pub struct Server {
    child: tokio::sync::Mutex<Option<Engine>>,
    port: Mutex<u16>,
    /// Random key for this engine session: only Locruss knows it, so other programs on the PC
    /// (or a web page in the browser) cannot use the local AI.
    key: Mutex<String>,
    status: Mutex<Status>,
    /// How the engine was last started while Locruss has been open: in the sandbox, or why not.
    boxed: Mutex<Option<std::result::Result<(), String>>>,
    /// Set once an engine has run in the sandbox since Locruss was opened. From then on the engine is
    /// never started outside it: whatever stops the sandbox from being used could be the doing of a
    /// model file that took the sandboxed engine over.
    sandboxed_once: std::sync::atomic::AtomicBool,
    /// Bumped on every start/stop, so an older start that is still waiting gives up.
    run: AtomicU64,
}

/// The running chat engine.
enum Engine {
    Plain(Child),
    /// In the sandbox, with no network: it listens on a socket file, and `relay` passes
    /// connections on to it from a port Locruss itself holds on 127.0.0.1.
    #[cfg(windows)]
    Boxed { running: crate::sandbox::Running, relay: Arc<std::sync::atomic::AtomicBool>, dir: PathBuf },
    /// (On Linux `child` is the sandbox's own program: when it ends, everything inside ends.)
    #[cfg(target_os = "linux")]
    Boxed { child: Child, relay: Arc<std::sync::atomic::AtomicBool>, dir: PathBuf },
}

impl Engine {
    /// How it ended, once it has.
    fn exited(&mut self) -> Option<String> {
        match self {
            Engine::Plain(child) => match child.try_wait() {
                Ok(Some(code)) => Some(code.to_string()),
                Ok(None) => None,
                Err(e) => Some(e.to_string()),
            },
            #[cfg(windows)]
            Engine::Boxed { running, .. } => running.try_wait().map(|code| format!("exit code: {code:#x}")),
            #[cfg(target_os = "linux")]
            Engine::Boxed { child, .. } => match child.try_wait() {
                Ok(Some(code)) => Some(code.to_string()),
                Ok(None) => None,
                Err(e) => Some(e.to_string()),
            },
        }
    }

    fn id(&self) -> Option<u32> {
        match self {
            Engine::Plain(child) => child.id(),
            #[cfg(windows)]
            Engine::Boxed { running, .. } => Some(running.pid()),
            #[cfg(target_os = "linux")]
            Engine::Boxed { child, .. } => child.id(),
        }
    }

    /// The process that must be the one listening on the engine's port: the engine itself, or
    /// Locruss when it passes connections on to a sandboxed engine.
    fn port_owner(&self) -> Option<u32> {
        match self {
            Engine::Plain(child) => child.id(),
            #[cfg(any(windows, target_os = "linux"))]
            Engine::Boxed { .. } => Some(std::process::id()),
        }
    }

    async fn kill(&mut self) {
        match self {
            Engine::Plain(child) => {
                let _ = child.kill().await;
            }
            // Waits until it is gone (a moment for a large model): not on a thread the app needs.
            #[cfg(windows)]
            Engine::Boxed { running, relay, dir } => {
                relay.store(true, Ordering::SeqCst);
                let dir = dir.clone();
                let running = &*running;
                let end = move || {
                    running.kill();
                    let _ = fs::remove_dir_all(&dir); // its socket file
                };
                let multi = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
                if multi { tokio::task::block_in_place(end) } else { end() }
            }
            #[cfg(target_os = "linux")]
            Engine::Boxed { child, relay, dir } => {
                relay.store(true, Ordering::SeqCst);
                let _ = child.kill().await;
                let _ = fs::remove_dir_all(&*dir); // its socket file
            }
        }
    }

    fn start_kill(&mut self) {
        match self {
            Engine::Plain(child) => {
                let _ = child.start_kill();
            }
            #[cfg(windows)]
            Engine::Boxed { running, relay, .. } => {
                relay.store(true, Ordering::SeqCst);
                running.terminate();
            }
            #[cfg(target_os = "linux")]
            Engine::Boxed { child, relay, .. } => {
                relay.store(true, Ordering::SeqCst);
                let _ = child.start_kill();
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        #[cfg(any(windows, target_os = "linux"))]
        if let Engine::Boxed { relay, .. } = self {
            relay.store(true, Ordering::SeqCst); // the sandboxed engine itself ends with its handle
        }
        // (An engine that ended by itself leaves its socket file's folder.)
        #[cfg(target_os = "linux")]
        if let Engine::Boxed { dir, .. } = self {
            let _ = fs::remove_dir_all(&*dir);
        }
    }
}

const SOCKET_FILE: &str = "e.sock";

/// The first of these folders in which a socket file's address fits: the system gives it 108 bytes,
/// and the path is written in UTF-8 (so letters outside plain English ones count for more).
fn socket_folder(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|dir| dir.join(SOCKET_FILE).to_str().is_some_and(|p| p.len() <= 100)).cloned()
}

/// At start: removes socket folders that earlier runs left behind (in the data folder, and those of
/// Locruss windows that are no longer running in the temporary folder). Links are left alone.
pub fn clear_run_dirs(paths: &Paths) {
    // (folder, the process number its name starts with)
    let mut found: Vec<(PathBuf, u32)> = Vec::new();
    let pid_of = |name: &str| name.split('-').next().and_then(|p| p.parse::<u32>().ok());
    for entry in fs::read_dir(run_dir(paths)).into_iter().flatten().flatten() {
        if let Some(pid) = pid_of(&entry.file_name().to_string_lossy()) {
            found.push((entry.path(), pid));
        }
    }
    for entry in fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // (Also the ones left under the app's earlier name.)
        if let Some(pid) = name.strip_prefix("locruss-engine-").or_else(|| name.strip_prefix("lychnos-engine-")).and_then(pid_of) {
            found.push((entry.path(), pid));
        }
    }
    if found.is_empty() {
        return;
    }
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, sysinfo::ProcessRefreshKind::nothing());
    for (path, pid) in found {
        let in_use = pid != std::process::id() && sys.process(sysinfo::Pid::from_u32(pid)).is_some();
        if !in_use && path.is_dir() && !crate::paths::is_link(&path) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Where sandboxed engines keep their socket file (one subfolder per Locruss window).
pub fn run_dir(paths: &Paths) -> PathBuf {
    paths.logs().join("engine-run")
}

/// Passes each connection made to Locruss's port on 127.0.0.1 on to the sandboxed engine's socket
/// file, until told to stop. Only connections whose first request may pass (see `may_pass`) get
/// through; nothing is changed on the way, and the engine still asks for the key itself.
#[cfg(any(windows, target_os = "linux"))]
fn relay(listener: std::net::TcpListener, sock: PathBuf, key: String, stop: Arc<std::sync::atomic::AtomicBool>) {
    // Without this the wait below could not be ended: better no engine than a port left open.
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(port) = listener.local_addr().map(|a| a.port()) else { return };
    let open = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((client, _)) => {
                // A limited number at a time, and a thread that can't be made is a refused
                // connection, never a crash: another program on this PC can't wear Locruss out.
                if open.load(Ordering::SeqCst) >= 64 {
                    continue;
                }
                let (sock, key, open) = (sock.clone(), key.clone(), open.clone());
                open.fetch_add(1, Ordering::SeqCst);
                let made = std::thread::Builder::new().spawn({
                    let open = open.clone();
                    move || {
                        let _ = pass_on(client, &sock, &key, port);
                        open.fetch_sub(1, Ordering::SeqCst);
                    }
                });
                if made.is_err() {
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(15)),
        }
    }
}

/// Whether the first request of a connection may be passed on to the sandboxed engine: it carries
/// the key, or it is the health check (which Locruss sends without the key), addressed to
/// 127.0.0.1 itself, and does not come from a web page. So a page in a browser can never talk to an engine that a model file has taken over.
fn may_pass(head: &str, key: &str, port: u16) -> bool {
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let headers: Vec<(String, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim())).collect();
    let has_key = headers.iter().any(|(n, v)| n == "authorization" && v.strip_prefix("Bearer ").is_some_and(|k| !key.is_empty() && k == key));
    let from_page = headers.iter().any(|(n, _)| n == "origin" || n == "referer" || n.starts_with("sec-fetch-"));
    // Asked for by this PC's own address, not by a name that merely points to it (a browser adds the
    // headers above only for the former).
    let hosts: Vec<&str> = headers.iter().filter(|(n, _)| n == "host").map(|(_, v)| *v).collect();
    let by_address = hosts.len() == 1 && hosts[0] == format!("127.0.0.1:{port}");
    has_key || (!from_page && by_address && (first == "GET /health HTTP/1.1" || first == "GET /health HTTP/1.0"))
}

#[cfg(any(windows, target_os = "linux"))]
fn pass_on(mut client: std::net::TcpStream, sock: &Path, key: &str, port: u16) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpStream};
    client.set_nonblocking(false)?;
    let _ = client.set_nodelay(true);
    // The request's first lines, before anything reaches the engine.
    client.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut head: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    // (One limit for all of them, so a connection can't be held open a byte at a time.)
    let began = Instant::now();
    let end = loop {
        let n = client.read(&mut buf)?;
        if n == 0 || began.elapsed() > Duration::from_secs(15) {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
        if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if head.len() > 64 * 1024 {
            return Ok(());
        }
    };
    if !may_pass(&String::from_utf8_lossy(&head[..end]), key, port) {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(());
    }
    client.set_read_timeout(None)?;
    // The folder is the engine's to write in: only its socket itself is connected to, never a
    // link it put there.
    #[cfg(unix)]
    if !fs::symlink_metadata(sock).is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_socket(&m.file_type())) {
        return Ok(());
    }
    let engine = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    engine.connect(&socket2::SockAddr::unix(sock)?)?;
    let mut engine: TcpStream = engine.into(); // only read, written and closed: the same for any stream socket
    engine.write_all(&head)?;
    let (mut from_client, mut to_engine) = (client.try_clone()?, engine.try_clone()?);
    let (mut from_engine, mut to_client) = (engine, client);
    // When either side ends, both are closed: a request that is dropped stops the engine's answer.
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_client, &mut to_engine);
        let _ = to_engine.shutdown(Shutdown::Both);
        let _ = from_client.shutdown(Shutdown::Both);
    });
    let _ = std::io::copy(&mut from_engine, &mut to_client);
    let _ = to_client.shutdown(Shutdown::Both);
    let _ = from_engine.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

pub struct StartArgs {
    pub engine: Installed,
    pub model_id: String,
    pub model_name: String,
    pub model_path: PathBuf,
    /// Vision add-on to load with the model, if any.
    pub mmproj: Option<PathBuf>,
    /// Already checked against the model's limit and the free memory (context.rs).
    pub ctx_size: u32,
    /// Shown to the user when the context differs from what they chose.
    pub note: Option<String>,
}

/// Whether this engine build has `--load-mode dio` (older ones stop at a flag they don't know).
/// Looked for in the engine's own files: nothing is run. Remembered for each installed build.
fn knows_direct_loading(engine: &Installed) -> bool {
    static KNOWN: Mutex<Vec<(String, String, bool)>> = Mutex::new(Vec::new());
    if let Some((_, _, yes)) = KNOWN.lock().unwrap().iter().find(|(id, version, _)| *id == engine.id && *version == engine.version) {
        return *yes;
    }
    // (Reading the files takes a moment: not while holding the list, and not in the way of other work.)
    let yes = tokio::task::block_in_place(|| files_know_direct_loading(&engine.bin_dir));
    KNOWN.lock().unwrap().push((engine.id.clone(), engine.version.clone(), yes));
    yes
}

fn files_know_direct_loading(bin_dir: &Path) -> bool {
    // The words of the engine's own help for the mode, in the part of it that reads the options.
    const WORDS: &[u8] = b"dio: use DirectIO";
    fs::read_dir(bin_dir).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let ours = ["llama-common", "llama.", "libllama", "llama-server"].iter().any(|start| name.starts_with(start));
        ours && entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024)
            && fs::read(entry.path()).is_ok_and(|bytes| bytes.windows(WORDS.len()).any(|w| w == WORDS))
    })
}

const LOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);

impl Server {
    pub fn new() -> Self {
        Server {
            child: tokio::sync::Mutex::new(None),
            port: Mutex::new(0),
            key: Mutex::new(String::new()),
            status: Mutex::new(Status::stopped()),
            boxed: Mutex::new(None),
            sandboxed_once: std::sync::atomic::AtomicBool::new(false),
            run: AtomicU64::new(0),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// For Setup: `None` until the engine has been started since Locruss was opened; then whether
    /// Windows blocked it from the network (`Ok`), or why it could not (`Err`).
    pub fn last_sandbox(&self) -> Option<std::result::Result<(), String>> {
        self.boxed.lock().unwrap().clone()
    }

    /// Starts the engine in the sandbox, listening on a socket file, with a port of
    /// Locruss's own on 127.0.0.1 that passes connections on to it. The reason is given when the
    /// sandbox can't be used on this PC (the engine is then started the ordinary way).
    #[cfg(any(windows, target_os = "linux"))]
    async fn start_boxed(&self, paths: &Paths, a: &StartArgs, args: &[std::ffi::OsString], key: &str, log: &fs::File) -> std::result::Result<(Engine, u16), String> {
        // A folder of this Locruss window's own (a second window has its own), emptied for each start:
        // in the data folder, or in the user's temporary folder when the data folder's path is too long
        // for a socket file's address.
        // A new folder for every start, so nothing an earlier engine left in its own can be in the way.
        // Test builds only: as if the sandbox could not be set up.
        if cfg!(debug_assertions) && std::env::var_os("LOCRUSS_TEST_SANDBOX_FAILS").is_some() {
            return Err("test".into());
        }
        // A name already there (left by an earlier window with the same process number) is skipped.
        static STARTS: AtomicU64 = AtomicU64::new(0);
        let mut tries = 0;
        let dir = loop {
            let own = format!("{}-{}", std::process::id(), STARTS.fetch_add(1, Ordering::SeqCst));
            match self.new_socket_folder(paths, &own) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 200 => tries += 1,
                other => break other.map_err(|e| e.to_string())?,
            }
        };
        if crate::paths::is_link(&dir) {
            return Err("the engine's work folder is a link".into());
        }
        let started = self.start_in(paths, a, args, key, log, &dir).await;
        if started.is_err() {
            let _ = fs::remove_dir_all(&dir);
        }
        started
    }

    /// Makes the folder for one start's socket file; an error when it is already there.
    #[cfg(any(windows, target_os = "linux"))]
    fn new_socket_folder(&self, paths: &Paths, own: &str) -> std::io::Result<PathBuf> {
        let mut places = vec![run_dir(paths).join(own), std::env::temp_dir().join(format!("locruss-engine-{own}"))];
        // Test builds only: as if the data folder's path were too long.
        if cfg!(debug_assertions) && std::env::var_os("LOCRUSS_TEST_SOCKET_TEMP").is_some() {
            places.remove(0);
        }
        let dir = socket_folder(&places).ok_or_else(|| {
            std::io::Error::other("the paths of the data folder and of the temporary folder are too long for a socket file")
        })?;
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        // Made new by this call: it fails if something is already there.
        fs::create_dir(&dir)?;
        Ok(dir)
    }

    #[cfg(target_os = "linux")]
    async fn start_in(&self, paths: &Paths, a: &StartArgs, args: &[std::ffi::OsString], key: &str, log: &fs::File, dir: &Path) -> std::result::Result<(Engine, u16), String> {
        let sock = dir.join(SOCKET_FILE);
        crate::images::sandbox_works(paths, &a.engine, dir).await?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut all: Vec<std::ffi::OsString> = args.to_vec();
        all.push("--host".into());
        all.push(sock.clone().into());
        // What it may read: its own program files and the model's files, nothing else in the data folder.
        let engine_dir = paths.engines().join(&a.engine.id);
        let mut readable: Vec<&Path> = vec![&engine_dir, &a.model_path];
        if let Some(p) = &a.mmproj {
            readable.push(p);
        }
        let line = crate::linux::engine_sandbox(&a.engine.server_exe(), &all, &a.engine.bin_dir, &readable, dir)?;
        let mut cmd = Command::new(&line[0]);
        // Its whole environment; the key passes through it rather than the command line, which
        // other programs can read.
        cmd.args(&line[1..]).env_clear().envs(crate::linux::sandbox_env()).env("LLAMA_API_KEY", key);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
            .stderr(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
            .kill_on_drop(true);
        let child = spawn_engine(cmd).map_err(|e| format!("cannot start the sandbox: {e}"))?;
        // From here on a model file is read inside the sandbox: this engine is never run outside it again.
        self.sandboxed_once.store(true, Ordering::SeqCst);
        crate::engine::note_sandbox_proven(paths, &a.engine.id);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let relay_key = key.to_string();
        std::thread::spawn(move || relay(listener, sock, relay_key, flag));
        Ok((Engine::Boxed { child, relay: stop, dir: dir.to_path_buf() }, port))
    }

    #[cfg(windows)]
    async fn start_in(&self, paths: &Paths, a: &StartArgs, args: &[std::ffi::OsString], key: &str, log: &fs::File, dir: &Path) -> std::result::Result<(Engine, u16), String> {
        let sock = dir.join(SOCKET_FILE);
        crate::images::sandbox_works(paths, &a.engine, dir).await?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut all: Vec<std::ffi::OsString> = args.to_vec();
        all.push("--host".into());
        all.push(sock.clone().into());
        let refs: Vec<&std::ffi::OsStr> = all.iter().map(|x| x.as_os_str()).collect();
        // What it may read: its own program files and the model's files, nothing else in the data folder.
        let engine_dir = paths.engines().join(&a.engine.id);
        let mut readable: Vec<&Path> = vec![&engine_dir, &a.model_path];
        if let Some(p) = &a.mmproj {
            readable.push(p);
        }
        // No memory cap of its own (the check before loading decides what fits), as before.
        let mut running = crate::sandbox::start(&a.engine.server_exe(), &refs, &a.engine.bin_dir, &readable, dir, 1usize << 44, sandbox_env, &[("LLAMA_API_KEY", key)])
            .map_err(|e| format!("{e:#}"))?;
        // From here on a model file is read inside the sandbox: this engine is never run outside it again.
        self.sandboxed_once.store(true, Ordering::SeqCst);
        crate::engine::note_sandbox_proven(paths, &a.engine.id);
        for mut from in [running.stdout.take(), running.stderr.take()].into_iter().flatten() {
            if let Ok(mut to) = log.try_clone() {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                });
            }
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let relay_key = key.to_string();
        std::thread::spawn(move || relay(listener, sock, relay_key, flag));
        Ok((Engine::Boxed { running, relay: stop, dir: dir.to_path_buf() }, port))
    }

    /// Base URL of the OpenAI-compatible API and its access key, only when the model is ready.
    pub fn api(&self) -> Option<(String, String)> {
        (self.status().phase == Phase::Ready).then(|| {
            (format!("http://127.0.0.1:{}/v1", *self.port.lock().unwrap()), self.key.lock().unwrap().clone())
        })
    }

    /// Like `api`, but also confirms right now that the engine is still running and still the one
    /// listening on the port, so a chat is never sent (with the key) to a program that took the port
    /// over after the engine stopped.
    pub async fn api_checked(&self) -> Result<(String, String), &'static str> {
        let (url, key) = self.api().ok_or("The AI is not ready yet.")?;
        let port = *self.port.lock().unwrap();
        let pid = {
            let mut guard = self.child.lock().await;
            let child = guard.as_mut().ok_or("The AI is not running. Press Start.")?;
            if child.exited().is_some() {
                return Err("The AI engine has stopped. Press Start to run it again.");
            }
            child.port_owner().ok_or("The AI engine has stopped. Press Start to run it again.")?
        };
        if !port_is_ours(port, pid) {
            return Err("Another program is answering on the AI engine's port, so nothing was sent. Press Start to restart the engine.");
        }
        Ok((url, key))
    }

    /// `set`, but only if no newer start/stop happened (checked while holding the status lock, so a
    /// newer run's status is never overwritten).
    fn set_if_run(&self, app: &AppHandle, run: u64, phase: Phase, message: impl Into<String>) {
        let mut s = self.status.lock().unwrap();
        if self.run.load(Ordering::SeqCst) != run || s.phase != Phase::Ready {
            return;
        }
        s.phase = phase;
        s.message = message.into();
        let _ = app.emit("engine-status", s.clone());
    }

    /// `set`, for a start in progress: only while it is still the current run, checked under the
    /// status lock (a stop or a newer start in the meantime must keep its own status).
    fn set_for_run(&self, app: &AppHandle, run: u64, phase: Phase, message: impl Into<String>, args: &StartArgs) {
        let s = self.status.lock().unwrap();
        if self.run.load(Ordering::SeqCst) != run {
            return;
        }
        self.apply(app, s, phase, message.into(), Some(args));
    }

    fn set(&self, app: &AppHandle, phase: Phase, message: impl Into<String>, args: Option<&StartArgs>) {
        let s = self.status.lock().unwrap();
        self.apply(app, s, phase, message.into(), args);
    }

    fn apply(&self, app: &AppHandle, mut s: std::sync::MutexGuard<'_, Status>, phase: Phase, message: String, args: Option<&StartArgs>) {
        s.phase = phase;
        s.message = message;
        if let Some(a) = args {
            s.model = Some(a.model_id.clone());
            s.engine = Some(a.engine.id.clone());
            s.vision = a.mmproj.is_some();
            s.ctx_size = a.ctx_size;
        }
        if phase == Phase::Stopped {
            s.model = None;
            s.engine = None;
            s.vision = false;
            s.ctx_size = 0;
        }
        let _ = app.emit("engine-status", s.clone());
    }

    /// Starts the engine with a model and waits until it has answered a test question.
    /// Progress is reported through `engine-status` events.
    /// Returns the id of this run, for `watch`.
    pub async fn start(&self, app: &AppHandle, http: &reqwest::Client, paths: &Paths, args: StartArgs) -> Result<u64> {
        self.kill().await;
        let run = self.run.fetch_add(1, Ordering::SeqCst) + 1;
        // An engine that fails after starting in the sandbox is NOT started again outside it: a model
        // file that made it fail on purpose would otherwise be loaded with the user's own rights.
        let result = self.start_inner(app, http, paths, &args, run).await;
        if let Err(e) = &result {
            if self.run.load(Ordering::SeqCst) == run {
                self.kill().await;
                self.set(app, Phase::Error, format!("{e:#}"), Some(&args));
            }
        }
        result.map(|()| run)
    }

    /// Watchdog step, called every few seconds after a start: reports when the engine stops on
    /// its own (crash, out of memory, killed from Task Manager) instead of leaving the app
    /// showing "Ready". Returns false when there is nothing more to watch.
    pub async fn watch(&self, app: &AppHandle, run: u64, log_path: &Path) -> bool {
        if self.run.load(Ordering::SeqCst) != run {
            return false; // stopped or restarted by the app
        }
        let mut guard = self.child.lock().await;
        let exited = match guard.as_mut() {
            Some(child) => child.exited(),
            None => return false,
        };
        let Some(code) = exited else { return true };
        if self.run.load(Ordering::SeqCst) != run {
            return false;
        }
        guard.take();
        drop(guard);
        self.set_if_run(app, run, Phase::Error, format!("The AI engine stopped unexpectedly ({code}). Press Start to run it again. {}", log_tail(log_path)));
        false
    }

    async fn start_inner(&self, app: &AppHandle, http: &reqwest::Client, paths: &Paths, a: &StartArgs, run: u64) -> Result<()> {
        self.set_for_run(app, run, Phase::Starting, "Starting the engine…", a);
        let log_path = log_file(paths);
        let mut log = fs::File::create(&log_path).context("cannot create the engine log")?;
        let key = new_key()?;
        let mut args: Vec<std::ffi::OsString> = vec!["--model".into(), a.model_path.clone().into()];
        let mut add = |list: &[&str]| args.extend(list.iter().map(std::ffi::OsString::from));
        add(&["--ctx-size", &a.ctx_size.to_string()]);
        // One conversation at a time: a single slot keeps the whole context for it and
        // avoids extra working buffers.
        add(&["--parallel", "1"]);
        add(&["--alias", &a.model_id]);
        add(&["--jinja", "--no-webui"]); // llama.cpp's own chat page isn't used
        // The model file is read straight into memory: the fastest way to load it, and the one
        // with the lowest peak (measured 2026-12-06 and 2026-12-22). Only builds that know it.
        if knows_direct_loading(&a.engine) {
            add(&["--load-mode", "dio"]);
        }
        if let Some(p) = &a.mmproj {
            args.push("--mmproj".into());
            args.push(p.clone().into());
        }

        // Inside a sandbox with no network whenever the engine works the same in there. It
        // then listens on a socket file, and Locruss passes connections on from a port of its own.
        #[cfg(any(windows, target_os = "linux"))]
        let boxed = self.start_boxed(paths, a, &args, &key, &log).await;
        #[cfg(not(any(windows, target_os = "linux")))]
        let boxed: std::result::Result<(Engine, u16), String> = Err(crate::NO_SANDBOX_HERE.into());
        {
            use std::io::Write;
            let _ = writeln!(log, "[Locruss] network block by the system (sandbox): {}", match &boxed {
                Ok(_) => "on".to_string(),
                Err(why) => format!("off ({why})"),
            });
        }
        *self.boxed.lock().unwrap() = Some(boxed.as_ref().map(|_| ()).map_err(|e| e.clone()));
        let (child, port) = match boxed {
            Ok(started) => started,
            Err(why) if self.sandboxed_once.load(Ordering::SeqCst) || crate::engine::sandbox_proven(paths, &a.engine.id) => {
                *self.boxed.lock().unwrap() = None; // nothing was started
                bail!("The engine could not be started in the sandbox this time ({why}), and Locruss does not run it without one after it has worked in it. Try again; if it keeps happening, remove the engine in Setup and install it again.");
            }
            Err(why) => {
                // Never without the sandbox unless the user was told what that means and agreed.
                if !tokio::task::block_in_place(|| crate::ask_without_sandbox(app, &why)) {
                    *self.boxed.lock().unwrap() = None; // nothing was started
                    bail!("The AI engine was not started: it can't run in {} on this PC ({why}), and you chose not to run it without one.", if cfg!(windows) { "the Windows sandbox" } else { "a sandbox" });
                }
                let port = free_port()?;
                let mut cmd = Command::new(a.engine.server_exe());
                keep_engine_private(&mut cmd);
                // Passed through the environment rather than the command line, which other programs can read.
                cmd.env("LLAMA_API_KEY", &key);
                cmd.args(&args).args(["--host", "127.0.0.1", "--port", &port.to_string()]);
                cmd.current_dir(&a.engine.bin_dir)
                    .stdin(Stdio::null())
                    .stdout(Stdio::from(log.try_clone()?))
                    .stderr(Stdio::from(log))
                    .kill_on_drop(true);
                #[cfg(windows)]
                cmd.creation_flags(0x0800_0000); // no console window
                let child = spawn_engine(cmd).context("cannot start the engine")?;
                // Windows ends the engine automatically when Locruss ends, however it ends (closed,
                // crashed or killed), so it can never be left running in the background.
                #[cfg(windows)]
                if let Some(h) = child.raw_handle() {
                    if let Err(e) = tie_to_app_lifetime(h) {
                        eprintln!("could not tie the engine to the app's lifetime: {e}");
                    }
                }
                (Engine::Plain(child), port)
            }
        };
        {
            // Stopped (or restarted) while the engine was being launched: this engine must not be kept,
            // or it would keep running, untracked, with the model in memory.
            let mut guard = self.child.lock().await;
            if self.run.load(Ordering::SeqCst) != run {
                let mut child = child;
                child.kill().await;
                return Ok(());
            }
            if let Some(pid) = child.id() {
                let _ = fs::write(pid_file(paths), pid.to_string());
            }
            *guard = Some(child);
            // Only the current start records its pid, port and key (a slower, older start can't overwrite them).
            *self.port.lock().unwrap() = port;
            *self.key.lock().unwrap() = key.clone();
        }

        self.set_for_run(app, run, Phase::Loading, format!("Loading {} into memory…", a.model_name), a);
        let health = format!("http://127.0.0.1:{port}/health");
        let started = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if self.run.load(Ordering::SeqCst) != run {
                return Ok(()); // stopped or restarted meanwhile
            }
            if let Some(child) = self.child.lock().await.as_mut() {
                if let Some(code) = child.exited() {
                    bail!("the engine stopped while loading ({code}). {}", log_tail(&log_path));
                }
            }
            // /health needs no key, so the key is not sent until the port check below has passed.
            if let Ok(r) = http.get(&health).timeout(Duration::from_secs(2)).send().await {
                if r.status().is_success() {
                    break;
                }
            }
            if started.elapsed() > LOAD_TIMEOUT {
                bail!("the model took too long to load. {}", log_tail(&log_path));
            }
        }

        // Another program could have grabbed the port first and be answering in the engine's place;
        // make sure the one listening is our engine before giving it the session key.
        if self.run.load(Ordering::SeqCst) != run {
            return Ok(()); // stopped or restarted meanwhile: the key must not be sent
        }
        let pid = self.child.lock().await.as_ref().and_then(|c| c.port_owner());
        let Some(pid) = pid else { bail!("the engine stopped while loading. {}", log_tail(&log_path)) };
        if !port_is_ours(port, pid) {
            bail!("another program is answering on the engine's port {port}, so Locruss did not connect to it. Press Start to try again on a different port.");
        }
        if self.run.load(Ordering::SeqCst) != run {
            return Ok(());
        }

        self.set_for_run(app, run, Phase::Testing, "Checking that the model answers…", a);
        let resp = http
            .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
            .bearer_auth(&key)
            .timeout(Duration::from_secs(5 * 60))
            .json(&json!({
                "model": a.model_id,
                "messages": [{"role": "user", "content": "Reply with just: OK"}],
                "max_tokens": 8
            }))
            .send()
            .await
            .context("the test question failed")?;
        if !resp.status().is_success() {
            bail!("the test question failed (HTTP {}). {}", resp.status(), log_tail(&log_path));
        }
        let body: serde_json::Value = resp.json().await?;
        if body["choices"].as_array().map_or(true, |c| c.is_empty()) {
            bail!("the model gave no answer to the test question");
        }
        if self.run.load(Ordering::SeqCst) != run {
            return Ok(());
        }
        let mut msg = format!("{} is ready · {} context", a.model_name, crate::context::label(a.ctx_size));
        if let Some(n) = &a.note {
            msg.push_str(&format!(" ({n})"));
        }
        self.set_for_run(app, run, Phase::Ready, msg, a);
        Ok(())
    }

    /// Shows a start-up problem found before the engine was launched (e.g. not enough memory).
    pub fn report_error(&self, app: &AppHandle, message: &str, model: &str, engine: &str) {
        {
            let mut s = self.status.lock().unwrap();
            s.model = Some(model.into());
            s.engine = Some(engine.into());
        }
        self.set(app, Phase::Error, message, None);
    }

    pub async fn stop(&self, app: &AppHandle, paths: &Paths) {
        self.run.fetch_add(1, Ordering::SeqCst);
        self.kill().await;
        let _ = fs::remove_file(pid_file(paths));
        self.set(app, Phase::Stopped, "No model currently running.", None);
    }

    async fn kill(&self) {
        if let Some(mut child) = self.child.lock().await.take() {
            child.kill().await;
        }
    }

    /// Blocking variant for app shutdown.
    pub fn kill_now(&self) {
        if let Ok(mut guard) = self.child.try_lock() {
            if let Some(child) = guard.as_mut() {
                child.start_kill();
            }
        }
    }
}

fn pid_file(paths: &Paths) -> PathBuf {
    paths.logs().join(if crate::paths::is_preview() { "engine-preview.pid" } else { "engine.pid" })
}

/// If the app crashed last time, its engine may still be running and holding memory.
pub fn kill_leftover(paths: &Paths) {
    let file = pid_file(paths);
    let Some(pid) = fs::read_to_string(&file).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
        return;
    };
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut sys = System::new();
    let pid = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    if let Some(p) = sys.process(pid) {
        // Only Locruss's own engine (its program lives in our engines folder), never an unrelated
        // process that happens to reuse the same process number.
        let engines = paths.engines().to_string_lossy().to_lowercase();
        let ours = p.exe().is_some_and(|exe| exe.to_string_lossy().to_lowercase().starts_with(&engines));
        if ours {
            p.kill();
        }
    }
    let _ = fs::remove_file(file);
}

/// Puts the engine process in a Windows "job" that kills its processes when the job's last
/// handle closes. Locruss holds that handle for its whole life and never closes it, so the
/// handle (and the engine) only goes away when the Locruss process itself ends.
#[cfg(windows)]
pub(crate) fn tie_to_app_lifetime(process: std::os::windows::io::RawHandle) -> windows::core::Result<()> {
    use std::sync::OnceLock;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // Stored as an integer: the handle is process-wide and never closed.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = match JOB.get() {
        Some(j) => HANDLE(*j as *mut _),
        None => unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null())?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )?;
            HANDLE(*JOB.get_or_init(|| job.0 as usize) as *mut _)
        },
    };
    unsafe { AssignProcessToJobObject(job, HANDLE(process as *mut _)) }
}

/// A new random access key (256 bits from the operating system's secure random generator).
fn new_key() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("cannot create an access key: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").context("no free network port")?;
    Ok(l.local_addr()?.port())
}

/// The last meaningful lines of the engine log, to explain failures.
/// The engine's log. The first-run preview keeps its own, so it never disturbs the real one.
pub fn log_file(paths: &Paths) -> PathBuf {
    paths.logs().join(if crate::paths::is_preview() { "engine-preview.log" } else { "engine.log" })
}

pub fn log_tail(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(4)..];
    if tail.is_empty() {
        String::new()
    } else {
        format!("Last log lines: {}", tail.join(" | "))
    }
}

/// True when every IPv4 listener on 127.0.0.1:`port` (or 0.0.0.0:`port`) belongs to process `pid`,
/// and there is at least one.
#[cfg(windows)]
fn port_is_ours(port: u16, pid: u32) -> bool {
    match listeners(port) {
        Some(owners) => !owners.is_empty() && owners.iter().all(|&p| p == pid),
        None => false, // could not read the table: fail closed
    }
}

#[cfg(target_os = "linux")]
fn port_is_ours(port: u16, pid: u32) -> bool {
    let Ok(table) = fs::read_to_string("/proc/net/tcp") else { return false }; // fail closed
    let listening = listening_sockets(&table, port);
    let Ok(open) = fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
    // What the process has open: its sockets read "socket:[number]".
    let own: Vec<u64> = open
        .flatten()
        .filter_map(|e| fs::read_link(e.path()).ok())
        .filter_map(|l| l.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok())
        .collect();
    !listening.is_empty() && listening.iter().all(|s| own.contains(s))
}

/// The sockets listening on `port` at 127.0.0.1 or 0.0.0.0, by their number, from Linux's table of
/// connections (`/proc/net/tcp`).
#[cfg(any(target_os = "linux", test))]
fn listening_sockets(table: &str, port: u16) -> Vec<u64> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            // sl, local address, remote address, state, queues, timer, retransmits, user, timeout, socket number
            let f: Vec<&str> = line.split_whitespace().collect();
            let (addr, p) = f.get(1)?.split_once(':')?;
            let here = *f.get(3)? == "0A" && u16::from_str_radix(p, 16).ok()? == port && matches!(addr, "0100007F" | "00000000");
            if here { f.get(9)?.parse().ok() } else { None }
        })
        .collect()
}

#[cfg(all(not(windows), not(target_os = "linux")))]
fn port_is_ours(_port: u16, _pid: u32) -> bool {
    true // no check on this system yet
}

/// Owning process ids of the IPv4 TCP listeners on `port` at 127.0.0.1 or 0.0.0.0.
#[cfg(windows)]
fn listeners(port: u16) -> Option<Vec<u32>> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    const AF_INET: u32 = 2;
    const NO_ERROR: u32 = 0;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut size = 0u32;
    for _ in 0..4 {
        // u32 elements keep the buffer aligned for the table (which only has u32 fields).
        let mut buf = vec![0u32; (size as usize).div_ceil(4).max(1)];
        let mut len = (buf.len() * 4) as u32;
        let r = unsafe {
            GetExtendedTcpTable(Some(buf.as_mut_ptr().cast()), &mut len, false, AF_INET, TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        if r == ERROR_INSUFFICIENT_BUFFER {
            size = len + 1024; // the table can grow between calls
            continue;
        }
        if r != NO_ERROR {
            return None;
        }
        let bytes = buf.len() * 4;
        let header = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
        let row = std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
        let n = buf[0] as usize;
        if header + n.checked_mul(row)? > bytes {
            return None;
        }
        let rows = unsafe {
            std::slice::from_raw_parts(buf.as_ptr().cast::<u8>().add(header).cast::<MIB_TCPROW_OWNER_PID>(), n)
        };
        let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
        return Some(
            rows.iter()
                .filter(|r| u16::from_be((r.dwLocalPort & 0xffff) as u16) == port)
                .filter(|r| r.dwLocalAddr == loopback || r.dwLocalAddr == 0)
                .map(|r| r.dwOwningPid)
                .collect(),
        );
    }
    None
}

#[cfg(all(test, windows))]
mod port_tests {
    #[test]
    fn finds_own_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        // A socket file's folder: the first one short enough, counting bytes, not letters.
        let short = std::path::PathBuf::from(r"C:\Users\João\AppData\Local\LocrussData\logs\engine-run\1234");
        let long = std::path::PathBuf::from(format!(r"D:\{}\logs\engine-run\1234", "x".repeat(90)));
        let wide = std::path::PathBuf::from(format!(r"D:\{}\logs\engine-run\1234", "日".repeat(30)));
        assert_eq!(super::socket_folder(&[short.clone(), long.clone()]), Some(short.clone()));
        assert_eq!(super::socket_folder(&[long.clone(), short.clone()]), Some(short.clone()));
        assert_eq!(super::socket_folder(&[wide.clone(), short.clone()]), Some(short));
        assert_eq!(super::socket_folder(&[long, wide]), None);
        // What the relay passes on to a sandboxed engine.
        let ok = "POST /v1/chat/completions HTTP/1.1\r\nHost: evil.example\r\nauthorization: Bearer abc\r\nContent-Length: 2";
        assert!(super::may_pass(ok, "abc", 5));
        assert!(!super::may_pass(ok, "abd", 5) && !super::may_pass(ok, "", 5));
        assert!(!super::may_pass("POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:5", "abc", 5));
        assert!(super::may_pass("GET /health HTTP/1.1\r\nhost: 127.0.0.1:5\r\naccept: */*", "abc", 5));
        // Not by a name that points to this PC, another port, no host, or two of them.
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: data.evil.example:5", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: localhost:5", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: 127.0.0.1:6", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: 127.0.0.1:5\r\nHost: evil.example", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: 127.0.0.1:5\r\nOrigin: https://example.com", "abc", 5));
        assert!(!super::may_pass("GET /health HTTP/1.1\r\nHost: 127.0.0.1:5\r\nSec-Fetch-Mode: no-cors", "abc", 5));
        assert!(!super::may_pass("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:5", "abc", 5) && !super::may_pass("GET / HTTP/1.1\r\nHost: 127.0.0.1:5", "abc", 5));
        assert!(super::port_is_ours(port, std::process::id()));
        assert!(!super::port_is_ours(port, std::process::id() + 1));
        drop(l);
        assert!(!super::port_is_ours(port, std::process::id()), "no listener means not ours");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn linux_listeners_are_read_from_the_connection_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0\n\
   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 100 0 0 10 0\n\
   2: 0100007F:1F91 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5555 1 0000000000000000 100 0 0 10 0\n\
   3: 0100007F:1F90 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 6666 1 0000000000000000 100 0 0 10 0\n";
        assert_eq!(super::listening_sockets(table, 8080), [4242, 4343]);
        assert_eq!(super::listening_sockets(table, 8081), [5555]);
        assert!(super::listening_sockets(table, 9).is_empty());
    }

    use super::is_engine_setting;

    #[test]
    fn direct_loading_is_only_used_by_engines_that_have_it() {
        let dir = std::env::temp_dir().join(format!("locruss-server-test-{}", crate::attach::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        // An older build: the option exists nowhere in its files.
        std::fs::write(dir.join("llama-common.dll"), b"...--no-mmap  do not memory-map model...").unwrap();
        // (Words in a file that is not the engine's option reader don't count.)
        std::fs::write(dir.join("notes.txt"), b"dio: use DirectIO if available").unwrap();
        assert!(!super::files_know_direct_loading(&dir));
        std::fs::write(dir.join("llama-common.dll"), b"...- dio: use DirectIO if available...").unwrap();
        assert!(super::files_know_direct_loading(&dir));
        assert!(!super::files_know_direct_loading(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn engine_settings_and_credentials_are_not_passed_on() {
        for name in ["LLAMA_ARG_HF_REPO", "llama_api_key", "GGML_VK_VISIBLE_DEVICES", "SD_VK_DEVICE", "HF_TOKEN", "HF_ENDPOINT", "HUGGING_FACE_HUB_TOKEN", "https_proxy", "HTTP_PROXY", "NO_PROXY"] {
            assert!(is_engine_setting(name), "{name} must not reach the engines");
        }
        // What Windows programs need stays.
        for name in ["PATH", "SystemRoot", "TEMP", "USERPROFILE", "LOCALAPPDATA", "CUDA_PATH", "VK_ICD_FILENAMES"] {
            assert!(!is_engine_setting(name), "{name} must be kept");
            assert!(super::sandbox_env(name), "{name} must reach a sandboxed engine");
        }
        // A sandboxed engine gets nothing else: no tokens or keys of other tools.
        for name in ["GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "OPENAI_API_KEY", "NPM_TOKEN", "SSH_AUTH_SOCK", "HF_TOKEN", "USERNAME", "MY_SECRET"] {
            assert!(!super::sandbox_env(name), "{name} must not reach a sandboxed engine");
        }
    }
}
