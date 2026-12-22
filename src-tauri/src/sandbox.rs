//! A Windows sandbox (AppContainer) for the helper that reads attached files.
//!
//! The helper runs in an AppContainer with no capabilities, which Windows enforces:
//! - no network at all;
//! - no access to the user's files and folders (or other apps' data). It can only use what is explicitly
//!   granted to it: reading and running its own program file, and the one folder holding the file to read
//!   (where it also writes the result);
//! - low integrity, so it can't change anything belonging to normal programs.
//!
//! On top of that it runs in a Windows job: limited memory, no other programs, ended if Locruss ends.
//! The process is created suspended and only resumed once all of this is in place.
//!
//! If the sandbox can't be set up, nothing runs (the caller refuses the file).

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT,
    TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows::Win32::Security::{
    FreeSid, ACE_FLAGS, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows::Win32::Storage::FileSystem::{FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE};

/// What a sandboxed program may do in its work folder: read, write, run and delete, but not change
/// who may use the folder or who owns it (so Locruss can always remove it afterwards).
const WORK_RIGHTS: u32 = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | FILE_GENERIC_EXECUTE.0 | FILE_DELETE_CHILD.0 | 0x0001_0000; // + DELETE
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess, InitializeProcThreadAttributeList, ResumeThread,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTUPINFOEXW,
};

/// The sandbox's name (a per-user Windows profile; removed with `remove_profile`).
const NAME: &str = "Locruss.FileReader";

/// How a sandboxed run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Exited(u32),
    TimedOut,
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// One sandbox, used for a single run: its own identity, so two helpers running at the same time
/// can't reach each other (or each other's files). Its Windows profile is deleted when dropped.
struct Container {
    sid: PSID,
    name: Vec<u16>,
}

impl Drop for Container {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeSid(self.sid);
            let _ = DeleteAppContainerProfile(PCWSTR(self.name.as_ptr()));
        }
    }
}

fn new_container() -> Result<Container> {
    let mut r = [0u8; 8];
    getrandom::fill(&mut r).map_err(|e| anyhow!("{e}"))?;
    let suffix: String = r.iter().map(|b| format!("{b:02x}")).collect();
    let name = wide(OsStr::new(&format!("{NAME}.{suffix}")));
    let display = wide(OsStr::new("Locruss file reader"));
    let about = wide(OsStr::new("Reads one file attached in Locruss, with no network and no access to your files"));
    unsafe {
        let sid = match CreateAppContainerProfile(PCWSTR(name.as_ptr()), PCWSTR(display.as_ptr()), PCWSTR(about.as_ptr()), None) {
            Ok(sid) => sid,
            // A leftover with the same random name (practically impossible): reuse it.
            Err(e) if e.code().0 as u32 == 0x8007_00B7 => DeriveAppContainerSidFromAppContainerName(PCWSTR(name.as_ptr()))?,
            Err(e) => return Err(e.into()),
        };
        Ok(Container { sid, name })
    }
}

/// Removes the sandbox profile an earlier version created (used when Locruss's data is removed).
pub fn remove_profile() {
    let name = wide(OsStr::new(NAME));
    unsafe {
        let _ = DeleteAppContainerProfile(PCWSTR(name.as_ptr()));
    }
}

/// The sandbox profiles of the app's earlier name (Lychnos): its file reader's, and any left by a run
/// that crashed. Used once an install has been carried over.
pub fn remove_old_profiles() {
    const OLD: &str = "lychnos.filereader";
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return };
    let Ok(entries) = std::fs::read_dir(Path::new(&local).join("Packages")) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        // Exactly the old file reader's profile, or one of its per-run ones ("….<16 hex digits>").
        let ours = name.to_lowercase().strip_prefix(OLD).is_some_and(|rest| {
            rest.is_empty() || rest.strip_prefix('.').is_some_and(|hex| hex.len() == 16 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        });
        if ours {
            let wide_name = wide(OsStr::new(&name));
            unsafe {
                let _ = DeleteAppContainerProfile(PCWSTR(wide_name.as_ptr()));
            }
        }
    }
}

/// At start: removes sandbox profiles left by a run that crashed (a profile is normally deleted when
/// its run ends). Windows keeps a folder per profile, named after it, which is how they are found.
/// Ones younger than an hour are left: a second Locruss window may be using them.
pub fn remove_leftover_profiles() {
    remove_profiles_older_than(Duration::from_secs(3600), None);
}

/// `only`: just the profile of that name (for the test, which must not touch the profiles of
/// sandboxes other tests are running at the same moment).
fn remove_profiles_older_than(age_limit: Duration, only: Option<&str>) {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return };
    let Ok(entries) = std::fs::read_dir(Path::new(&local).join("Packages")) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        // Windows may store the name in lower case.
        let ours = name.to_lowercase().strip_prefix(&NAME.to_lowercase()).and_then(|rest| rest.strip_prefix('.').map(str::to_string)).is_some_and(|hex| hex.len() == 16 && hex.chars().all(|c| c.is_ascii_hexdigit()));
        let old = e.metadata().and_then(|m| m.created()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= age_limit);
        if ours && old && only.is_none_or(|o| o.eq_ignore_ascii_case(&name)) {
            let wide_name = wide(OsStr::new(&name));
            unsafe {
                let _ = DeleteAppContainerProfile(PCWSTR(wide_name.as_ptr()));
            }
        }
    }
}

/// Lets sandboxes read and run Locruss's own program file (granted to "all application packages",
/// as Windows does for programs in Program Files), once per app run. A sandbox gets nothing else.
fn allow_sandboxes_to_run(exe: &Path) -> Result<()> {
    static DONE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if DONE.get().is_some() {
        return Ok(());
    }
    let all_packages = wide(OsStr::new("S-1-15-2-1"));
    let mut sid = PSID::default();
    unsafe {
        windows::Win32::Security::Authorization::ConvertStringSidToSidW(PCWSTR(all_packages.as_ptr()), &mut sid)?;
    }
    let r = grant(exe, sid, FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0, false);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sid.0)));
    }
    r?;
    // And to "all restricted application packages", for the strict sandbox.
    {
        let restricted = wide(OsStr::new("S-1-15-2-2"));
        let mut sid = PSID::default();
        unsafe {
            windows::Win32::Security::Authorization::ConvertStringSidToSidW(PCWSTR(restricted.as_ptr()), &mut sid)?;
        }
        let r = grant(exe, sid, FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0, false);
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sid.0)));
        }
        r?;
    }
    let _ = DONE.set(());
    Ok(())
}

/// Adds one entry to a file's or folder's access list: `access` for the sandbox (other entries are kept).
fn grant(path: &Path, sid: PSID, access: u32, inherit: bool) -> Result<()> {
    let name = wide(path.as_os_str());
    let mut old: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        let err = GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut old),
            None,
            &mut sd,
        );
        if err.0 != 0 {
            bail!("cannot read the access list of {} (error {})", path.display(), err.0);
        }
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: if inherit { SUB_CONTAINERS_AND_OBJECTS_INHERIT } else { ACE_FLAGS(NO_INHERITANCE.0) },
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: PWSTR(sid.0 as *mut u16),
                ..Default::default()
            },
        };
        let mut new: *mut ACL = std::ptr::null_mut();
        let err = SetEntriesInAclW(Some(&[entry]), Some(old), &mut new);
        let result = if err.0 != 0 {
            Err(anyhow!("cannot build the access list (error {})", err.0))
        } else {
            let err = SetNamedSecurityInfoW(PCWSTR(name.as_ptr()), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(new), None);
            if err.0 != 0 { Err(anyhow!("cannot set the access list of {} (error {})", path.display(), err.0)) } else { Ok(()) }
        };
        if !new.is_null() {
            let _ = LocalFree(Some(HLOCAL(new as _)));
        }
        if !sd.0.is_null() {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
        result
    }
}

/// A handle closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Quotes one command-line argument the way Windows programs (and Rust) parse it back.
fn quote(arg: &OsStr) -> Vec<u16> {
    let s: Vec<u16> = arg.encode_wide().collect();
    let needs = s.is_empty() || s.iter().any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16);
    if !needs {
        return s;
    }
    let mut out = vec![b'"' as u16];
    let mut backslashes = 0;
    for &c in &s {
        if c == b'\\' as u16 {
            backslashes += 1;
        } else {
            if c == b'"' as u16 {
                out.extend(std::iter::repeat_n(b'\\' as u16, backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
    out.push(b'"' as u16);
    out
}

/// Lets every sandbox read (and run programs from) a folder that holds nothing private: an engine's
/// program files, a downloaded model (or one such file). Granted to "all application packages", every time: the folder
/// may have been replaced since (an engine update, a model downloaded again), and granting twice
/// changes nothing. Never through a link, which would put the entry on some other folder.
fn allow_sandboxes_to_read(dir: &Path) -> Result<()> {
    if crate::paths::is_link(dir) {
        bail!("{} is a link", dir.display());
    }
    let all_packages = wide(OsStr::new("S-1-15-2-1"));
    let mut sid = PSID::default();
    unsafe {
        windows::Win32::Security::Authorization::ConvertStringSidToSidW(PCWSTR(all_packages.as_ptr()), &mut sid)?;
    }
    let r = grant(dir, sid, FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0, dir.is_dir());
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sid.0)));
    }
    r
}

/// A program running in the sandbox whose output can be read while it runs. It is ended by `kill`,
/// or when this is dropped (also when Locruss closes or crashes: the job handle closes with it).
pub struct Running {
    // Dropped in this order: the job (which ends the program), then the sandbox's profile.
    process: std::os::windows::io::OwnedHandle,
    job: std::os::windows::io::OwnedHandle,
    _container: Container,
    pub stdout: Option<std::fs::File>,
    pub stderr: Option<std::fs::File>,
}

// The only thing in it that is not already sendable is the sandbox's identity (a pointer Windows
// allocated), which is only ever freed, once, when this is dropped.
unsafe impl Send for Running {}

impl Running {
    /// The exit code, once it has ended.
    pub fn try_wait(&self) -> Option<u32> {
        use std::os::windows::io::AsRawHandle;
        let h = HANDLE(self.process.as_raw_handle());
        unsafe {
            if WaitForSingleObject(h, 0) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            GetExitCodeProcess(h, &mut code).ok().map(|_| code)
        }
    }

    /// Its process number.
    pub fn pid(&self) -> u32 {
        use std::os::windows::io::AsRawHandle;
        unsafe { windows::Win32::System::Threading::GetProcessId(HANDLE(self.process.as_raw_handle())) }
    }

    /// Ends it, without waiting for it to be gone.
    pub fn terminate(&self) {
        use std::os::windows::io::AsRawHandle;
        unsafe {
            let _ = TerminateJobObject(HANDLE(self.job.as_raw_handle()), 1);
        }
    }

    /// Ends it and waits (up to 5 s) until it is really gone, so its folder can be removed.
    pub fn kill(&self) {
        use std::os::windows::io::AsRawHandle;
        self.terminate();
        unsafe {
            let _ = WaitForSingleObject(HANDLE(self.process.as_raw_handle()), 5000);
        }
    }
}

/// Starts `exe args…` in the sandbox (no network, by Windows) and returns at once.
/// - `readable`: folders with nothing private that it may read and run programs from.
/// - `work_dir`: the only folder it can write to (and read anything private from).
/// - `memory`: the most memory it may use, in bytes.
/// - `keep_env`: which of Locruss's own environment variables it is given.
/// The environment of a sandboxed program: Locruss's own, without what `keep` leaves out, plus
/// `extra` ("NAME=value\0…\0").
fn environment(keep: impl Fn(&str) -> bool, extra: &[(&str, &str)]) -> Vec<u16> {
    let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().filter(|(k, _)| !k.is_empty() && keep(&k.to_string_lossy())).collect();
    vars.retain(|(k, _)| !extra.iter().any(|(name, _)| k.to_string_lossy().eq_ignore_ascii_case(name)));
    vars.extend(extra.iter().map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v))));
    vars.sort_by_key(|(k, _)| k.to_string_lossy().to_uppercase());
    let mut env: Vec<u16> = Vec::new();
    for (k, v) in &vars {
        env.extend(k.encode_wide());
        env.push(b'=' as u16);
        env.extend(v.encode_wide());
        env.push(0);
    }
    env.extend([0, 0]);
    env
}

pub fn start(
    exe: &Path,
    args: &[&OsStr],
    cwd: &Path,
    readable: &[&Path],
    work_dir: &Path,
    memory: usize,
    keep_env: impl Fn(&str) -> bool,
    // Added to its environment (a secret is passed this way, not on the command line).
    extra_env: &[(&str, &str)],
) -> Result<Running> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::System::Pipes::CreatePipe;
    use windows::Win32::System::Threading::{CREATE_UNICODE_ENVIRONMENT, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES};

    for dir in readable {
        allow_sandboxes_to_read(dir).with_context(|| format!("cannot let the sandbox read {}", dir.display()))?;
    }
    let container = new_container().context("cannot create the sandbox")?;
    grant(work_dir, container.sid, WORK_RIGHTS, true).context("cannot prepare the sandbox")?;

    let mut cmdline: Vec<u16> = quote(exe.as_os_str());
    for a in args {
        cmdline.push(b' ' as u16);
        cmdline.extend(quote(a));
    }
    cmdline.push(0);
    let app = wide(exe.as_os_str());
    let cwd = wide(cwd.as_os_str());
    let env = environment(keep_env, extra_env);

    unsafe {
        // Two pipes for what it prints. Only their writing ends are handed to it.
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: true.into() };
        let pipe = || -> Result<(OwnedHandle, OwnedHandle)> {
            let (mut r, mut w) = (HANDLE::default(), HANDLE::default());
            CreatePipe(&mut r, &mut w, Some(&sa), 0)?;
            let (r, w) = (OwnedHandle::from_raw_handle(r.0), OwnedHandle::from_raw_handle(w.0));
            SetHandleInformation(HANDLE(r.as_raw_handle()), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))?;
            Ok((r, w))
        };
        let (out_r, out_w) = pipe().context("cannot read from the sandbox")?;
        let (err_r, err_w) = pipe().context("cannot read from the sandbox")?;

        // Job first: memory cap, a single process, ended when the handle closes.
        let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0);
        let job_h = HANDLE(job.as_raw_handle());
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        info.ProcessMemoryLimit = memory;
        SetInformationJobObject(
            job_h,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )?;

        // The AppContainer with no capabilities (so no network), and exactly these two handles.
        let caps = SECURITY_CAPABILITIES { AppContainerSid: container.sid, ..Default::default() };
        let handles = [HANDLE(out_w.as_raw_handle()), HANDLE(err_w.as_raw_handle())];
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 2, None, &mut size);
        let mut attr_buf = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(attrs), 2, None, &mut size)?;
        let updated = UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            Some(&caps as *const _ as *const std::ffi::c_void),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            None,
            None,
        )
        .and_then(|_| {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr() as *const std::ffi::c_void),
                std::mem::size_of_val(&handles),
                None,
                None,
            )
        });
        if let Err(e) = updated {
            DeleteProcThreadAttributeList(attrs);
            return Err(e.into());
        }

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
        si.StartupInfo.hStdOutput = handles[0];
        si.StartupInfo.hStdError = handles[1];
        si.lpAttributeList = attrs;
        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            true, // only the two handles in the list above
            CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            Some(env.as_ptr() as *const std::ffi::c_void),
            PCWSTR(cwd.as_ptr()),
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(attrs);
        created.context("cannot start the program in the sandbox")?;
        let process = OwnedHandle::from_raw_handle(pi.hProcess.0);
        let thread = Owned(pi.hThread);
        // Our copies of the writing ends are closed, so reading ends when the program does.
        drop((out_w, err_w));

        // Into the job before it runs a single instruction; if that fails, it never runs.
        if let Err(e) = AssignProcessToJobObject(job_h, HANDLE(process.as_raw_handle())) {
            let _ = TerminateJobObject(job_h, 1);
            let _ = windows::Win32::System::Threading::TerminateProcess(HANDLE(process.as_raw_handle()), 1);
            return Err(anyhow!(e).context("cannot limit the sandboxed program"));
        }
        if ResumeThread(thread.0) == u32::MAX {
            let _ = TerminateJobObject(job_h, 1);
            bail!("cannot start the sandboxed program");
        }
        Ok(Running { process, job, _container: container, stdout: Some(std::fs::File::from(out_r)), stderr: Some(std::fs::File::from(err_r)) })
    }
}

/// Runs `exe args…` in the sandbox and waits for it (blocking). `work_dir` is the only folder it can use.
/// `strict`: the tighter kind of sandbox (Windows' "less privileged AppContainer"), in which the program
/// is not even a member of "all application packages": Windows' network library does not start there, so
/// it cannot make a socket at all, whatever other software on the PC does with connections.
pub fn run(exe: &Path, args: &[&OsStr], work_dir: &Path, memory: usize, timeout: Duration, strict: bool) -> Result<Outcome> {
    // Its own program file: read and run. Its working folder: full access (and to what is created in it).
    // If the program file can't be granted (e.g. a locked-down install), the start below simply fails.
    let _ = allow_sandboxes_to_run(exe);
    let container = new_container().context("cannot create the sandbox")?;
    grant(work_dir, container.sid, WORK_RIGHTS, true).context("cannot prepare the sandbox")?;

    let mut cmdline: Vec<u16> = quote(exe.as_os_str());
    for a in args {
        cmdline.push(b' ' as u16);
        cmdline.extend(quote(a));
    }
    cmdline.push(0);
    let app = wide(exe.as_os_str());
    let cwd = wide(work_dir.as_os_str());

    unsafe {
        // Job first: memory cap, a single process, ended when the handle closes.
        let job = Owned(CreateJobObjectW(None, PCWSTR::null())?);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        info.ProcessMemoryLimit = memory;
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )?;

        // The AppContainer, with no capabilities (so no network). (Starting other programs is already
        // blocked by the job's one-process limit; Windows' separate "no child processes" policy is not
        // used: it makes a system library fail to start in this sandbox.)
        let caps = SECURITY_CAPABILITIES { AppContainerSid: container.sid, ..Default::default() };
        let opt_out: u32 = 1;
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 2, None, &mut size);
        // usize elements: the list holds pointers, so it must be pointer-aligned.
        let mut attr_buf = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(attrs), 2, None, &mut size)?;
        let mut updated = UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            Some(&caps as *const _ as *const std::ffi::c_void),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            None,
            None,
        );
        if strict && updated.is_ok() {
            updated = UpdateProcThreadAttribute(
                attrs,
                0,
                windows::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY as usize,
                Some(&opt_out as *const _ as *const std::ffi::c_void),
                std::mem::size_of::<u32>(),
                None,
                None,
            );
        }
        if let Err(e) = updated {
            DeleteProcThreadAttributeList(attrs);
            return Err(e.into());
        }

        let reader_env = environment(crate::server::sandbox_env, &[]);
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attrs;
        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessW(
            PCWSTR(app.as_ptr()),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false, // no handles are passed on
            CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | windows::Win32::System::Threading::CREATE_UNICODE_ENVIRONMENT,
            // Only what Windows programs need: none of the keys and tokens other tools keep there.
            Some(reader_env.as_ptr() as *const _),
            PCWSTR(cwd.as_ptr()),
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(attrs);
        created.context("cannot start the sandboxed file reader")?;
        let process = Owned(pi.hProcess);
        let thread = Owned(pi.hThread);

        // Into the job before it runs a single instruction; if that fails, it never runs.
        if let Err(e) = AssignProcessToJobObject(job.0, process.0) {
            let _ = TerminateJobObject(job.0, 1);
            let _ = windows::Win32::System::Threading::TerminateProcess(process.0, 1);
            return Err(anyhow!(e).context("cannot limit the file reader"));
        }
        if ResumeThread(thread.0) == u32::MAX {
            let _ = TerminateJobObject(job.0, 1);
            bail!("cannot start the file reader");
        }
        drop(thread);

        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let waited = WaitForSingleObject(process.0, ms);
        if waited == WAIT_TIMEOUT {
            // Ending is asynchronous: wait until it is really gone before its folder is touched.
            let _ = TerminateJobObject(job.0, 1);
            let _ = WaitForSingleObject(process.0, 5000);
            return Ok(Outcome::TimedOut);
        }
        if waited != WAIT_OBJECT_0 {
            let _ = TerminateJobObject(job.0, 1);
            let _ = WaitForSingleObject(process.0, 5000);
            bail!("lost track of the file reader");
        }
        let mut code = 0u32;
        GetExitCodeProcess(process.0, &mut code)?;
        Ok(Outcome::Exited(code))
    }
}

#[cfg(test)]
mod tests {
    /// A profile left behind (as after a crash) is found and removed; no other profile is touched.
    #[test]
    fn leftover_profiles_are_removed() {
        let left = super::new_container().unwrap();
        let name = String::from_utf16_lossy(&left.name[..left.name.len() - 1]);
        let folder = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Packages").join(&name);
        assert!(folder.is_dir(), "{}", folder.display());
        unsafe {
            let _ = super::FreeSid(left.sid);
        }
        std::mem::forget(left); // as if Locruss had been killed here
        super::remove_profiles_older_than(std::time::Duration::from_secs(3600), Some(&name));
        assert!(folder.is_dir(), "a fresh profile must be left alone");
        super::remove_profiles_older_than(std::time::Duration::ZERO, Some(&name));
        assert!(!folder.exists(), "{}", folder.display());
    }

    /// A program started in the sandbox can be read while it runs, gets only the environment it is
    /// allowed, and reports how it ended. (Nothing here uses the network.)
    #[test]
    fn started_program_is_read_and_limited() {
        let work = std::env::temp_dir().join(format!("locruss-start-test-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        std::env::set_var("LOCRUSS_TEST_HIDDEN", "secret");
        let cmd = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32").join("cmd.exe");
        let args: Vec<std::ffi::OsString> = vec!["/c".into(), "echo shown-%LOCRUSS_TEST_HIDDEN%-%LOCRUSS_TEST_GIVEN%& exit 7".into()];
        let refs: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
        let mut r = super::start(&cmd, &refs, &work, &[], &work, 256 << 20, |name| name != "LOCRUSS_TEST_HIDDEN", &[("LOCRUSS_TEST_GIVEN", "given")]).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut r.stdout.take().unwrap(), &mut text).unwrap();
        let code = loop {
            if let Some(code) = r.try_wait() {
                break code;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        drop(r);
        let _ = std::fs::remove_dir_all(&work);
        assert_eq!(code, 7);
        assert!(text.contains("shown-") && text.contains("-given"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }

    use super::quote;
    use std::ffi::OsStr;

    #[test]
    fn command_line_quoting() {
        let q = |s: &str| String::from_utf16(&quote(OsStr::new(s))).unwrap();
        assert_eq!(q(r"C:\simple\path"), r"C:\simple\path");
        assert_eq!(q(r"C:\Users\x\Desktop\-\Projects\a b\c"), r#""C:\Users\x\Desktop\-\Projects\a b\c""#);
        assert_eq!(q(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(q(""), r#""""#);
    }
}
