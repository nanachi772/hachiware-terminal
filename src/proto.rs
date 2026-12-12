//! Host <-> client transport: a local named pipe carrying one JSON object per line.
//! Pipe is reachable only locally (PIPE_REJECT_REMOTE_CLIENTS) and only by the owner/SYSTEM (SDDL).
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, LocalFree, HANDLE, HLOCAL, ERROR_PIPE_CONNECTED};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::*;

/// Env var HACHIWARE_<n>.
pub fn env(n: &str) -> Option<String> { std::env::var(format!("HACHIWARE_{n}")).ok() }

/// prod29 C1: the default pipe name carries the user's SID, so another local user cannot squat the name and two users can each run a host.
/// An explicit HACHIWARE_PIPE (tests) is used as given. Host, UI and ctl all derive the name here.
pub fn pipe_name_for(sid: &str, explicit: Option<String>) -> String {
    format!(r"\\.\pipe\{}", explicit.unwrap_or_else(|| format!("hachiware-host-v1-{sid}")))
}
pub fn pipe_name() -> String { pipe_name_for(&my_sid(), env("PIPE")) }

/// String SID (S-1-5-...) of the process token. None if the process cannot be inspected.
fn process_sid(h: HANDLE) -> Option<String> {
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(h, TOKEN_QUERY, &mut tok).ok()?;
        let mut n = 0u32;
        let _ = GetTokenInformation(tok, TokenUser, None, 0, &mut n);
        let mut buf = vec![0u8; n as usize];
        let r = GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut _), n, &mut n);
        let _ = windows::Win32::Foundation::CloseHandle(tok);
        r.ok()?;
        let mut ps = windows::core::PWSTR::null();
        ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut ps).ok()?;
        let out = ps.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(ps.0 as *mut _)));
        out
    }
}
/// This user's SID. Falls back to "unknown" (never an empty name); the server-owner check below still fails closed.
pub fn my_sid() -> String {
    static S: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    S.get_or_init(|| process_sid(unsafe { windows::Win32::System::Threading::GetCurrentProcess() }).unwrap_or_else(|| "unknown".into())).clone()
}
/// prod29 C1: true only if the process serving this pipe handle runs as `sid`. Fail closed on any error.
fn server_is(f: &File, sid: &str) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        if GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle() as *mut _), &mut pid).is_err() { return false; }
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let o = process_sid(h);
        let _ = windows::Win32::Foundation::CloseHandle(h);
        o.as_deref() == Some(sid) && sid != "unknown"
    }
}

/// One-time, non-destructive migration: files of the old data dir (oreore-terminal) that are missing in the new one are COPIED
/// (the old dir is left untouched so an old build keeps working / can be rolled back). Non-recursive: config.json, archive.jsonl, logs.
pub fn migrate_dir(old: &std::path::Path, new: &std::path::Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(old) {
        for e in rd.flatten() { let to = new.join(e.file_name()); if e.path().is_file() && !to.exists() && std::fs::copy(e.path(), &to).is_ok() { n += 1; } }
    }
    n
}

/// Per-user data dir (config, archive, logs): %LOCALAPPDATA%\hachiware. HACHIWARE_HOME overrides (tests).
/// Without an override, data from the old %LOCALAPPDATA%\oreore-terminal is copied in once per process (see migrate_dir).
pub fn data_dir() -> std::path::PathBuf {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let explicit = env("HOME").map(std::path::PathBuf::from);
    let base = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()));
    let p = explicit.clone().unwrap_or_else(|| base.join("hachiware"));
    let _ = std::fs::create_dir_all(&p);
    if explicit.is_none() { ONCE.call_once(|| { migrate_dir(&base.join("oreore-terminal"), &p); }); }
    p
}

pub fn connect() -> std::io::Result<File> { connect_to(&pipe_name(), &my_sid()) }
/// Opens with SECURITY_IDENTIFICATION (the server may identify us but never impersonate us), then refuses a server owned by anyone but `sid`.
pub fn connect_to(name: &str, sid: &str) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    for _ in 0..40 {
        match OpenOptions::new().read(true).write(true).security_qos_flags(0x0001_0000).open(name) { // SECURITY_IDENTIFICATION
            Ok(f) if server_is(&f, sid) => return Ok(f),
            Ok(_) => return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "pipe server is not owned by this user")),
            Err(e) if e.raw_os_error() == Some(231) => std::thread::sleep(std::time::Duration::from_millis(50)), // ERROR_PIPE_BUSY
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("pipe busy"))
}

pub fn send_line(f: &mut File, v: &Value) -> std::io::Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    f.write_all(s.as_bytes())
}

/// One request, one reply (fresh connection).
pub fn request(v: &Value) -> std::io::Result<Value> {
    let mut f = connect()?;
    send_line(&mut f, v)?;
    let mut line = String::new();
    BufReader::new(f).read_line(&mut line)?;
    serde_json::from_str(&line).map_err(std::io::Error::other)
}

/// Accept loop; each connection is handed to `handler` on its own thread. Fails if another host owns the pipe.
pub fn serve(handler: impl Fn(File) + Send + Sync + 'static) -> std::io::Result<()> { serve_on(&pipe_name(), handler) }
pub fn serve_on(name: &str, handler: impl Fn(File) + Send + Sync + 'static) -> std::io::Result<()> {
    let handler = std::sync::Arc::new(handler);
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;GA;;;OW)(A;;GA;;;SY)"), SDDL_REVISION_1, &mut sd, None)
            .map_err(std::io::Error::other)?;
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let mut first = true;
        loop {
            let open = if first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
            let h = CreateNamedPipeW(PCWSTR(name.as_ptr()), open, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 255, 65536, 65536, 0, Some(&sa));
            if h.is_invalid() { let e = std::io::Error::last_os_error(); let _ = LocalFree(Some(HLOCAL(sd.0))); return Err(e); }
            first = false;
            if ConnectNamedPipe(h, None).is_err() && GetLastError() != ERROR_PIPE_CONNECTED { let _ = windows::Win32::Foundation::CloseHandle(h); continue; }
            let f = File::from_raw_handle(h.0 as *mut _);
            let hd = handler.clone();
            std::thread::spawn(move || hd(f));
        }
    }
}
/// Pid of the process on the other end of a server-side pipe handle.
pub fn client_pid(f: &File) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    let mut pid = 0u32;
    unsafe { GetNamedPipeClientProcessId(HANDLE(f.as_raw_handle() as *mut _), &mut pid).ok()?; }
    Some(pid)
}
/// Job Object holding every process the host starts (claude children, PTY shells). Job membership is inherited by
/// all descendants and survives the parent exiting, so orphaned/`start`-ed grandchildren stay inside (unlike a
/// parent-pid walk). Callers inside the job are refused by the host API, so an agent cannot answer its own
/// permission prompts through the pipe. Residual: processes launched outside the tree (e.g. via WMI/Task Scheduler)
/// are not caught - agents run as the same user, so this is a guard rail, not a security boundary.
pub struct AgentJob(HANDLE);
unsafe impl Send for AgentJob {}
unsafe impl Sync for AgentJob {}
impl AgentJob {
    pub fn new() -> AgentJob { unsafe { AgentJob(windows::Win32::System::JobObjects::CreateJobObjectW(None, PCWSTR::null()).expect("job")) } }
    pub fn add_pid(&self, pid: u32) -> bool {
        use windows::Win32::System::Threading::*;
        unsafe { let Ok(h) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) else { return false };
            let ok = windows::Win32::System::JobObjects::AssignProcessToJobObject(self.0, h).is_ok(); let _ = windows::Win32::Foundation::CloseHandle(h); ok }
    }
    /// prod29 C2: start `cmd` suspended, put it in the job, then resume it, so no grandchild can exist outside the job.
    /// fail-closed: if the job refuses it (or it cannot be resumed) the child is killed and an error returned.
    pub fn spawn_child(&self, cmd: &mut std::process::Command, flags: u32) -> std::io::Result<std::process::Child> {
        use std::os::windows::process::CommandExt;
        let mut child = cmd.creation_flags(flags | 0x4).spawn()?; // CREATE_SUSPENDED
        if !self.add_pid(child.id()) || !resume_process(child.id()) {
            let _ = child.kill(); let _ = child.wait();
            return Err(std::io::Error::other("could not place child in the agent job; refused to run it unguarded"));
        }
        Ok(child)
    }
    /// prod122: every process in this job is killed when the job handle closes - i.e. when the process that owns it dies, however it dies
    /// (the host ends a session with TerminateProcess on the adapter, which can run no cleanup).
    pub fn kill_on_close(&self) -> bool {
        use windows::Win32::System::JobObjects::*;
        unsafe { let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default(); i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(self.0, JobObjectExtendedLimitInformation, &i as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32).is_ok() }
    }
    /// true if `pid` is inside the job. Fail closed: if the process cannot be inspected, treat it as inside.
    pub fn contains(&self, pid: u32) -> bool {
        use windows::Win32::System::Threading::*;
        unsafe { let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
            let mut r = windows::core::BOOL(0);
            let ok = windows::Win32::System::JobObjects::IsProcessInJob(h, Some(self.0), &mut r).is_ok(); let _ = windows::Win32::Foundation::CloseHandle(h); !ok || r.as_bool() }
    }
}

/// Resumes the threads of a freshly created suspended process (it has exactly one: the main thread).
pub fn resume_process(pid: u32) -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return false };
        let mut e = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let (mut ok, mut more) = (false, Thread32First(snap, &mut e).is_ok());
        while more {
            if e.th32OwnerProcessID == pid {
                if let Ok(t) = OpenThread(THREAD_SUSPEND_RESUME, false, e.th32ThreadID) { ok |= ResumeThread(t) != u32::MAX; let _ = windows::Win32::Foundation::CloseHandle(t); }
            }
            more = Thread32Next(snap, &mut e).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        ok
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub fn b64enc(d: &[u8]) -> String {
    let mut o = String::with_capacity(d.len().div_ceil(3) * 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { if i <= c.len() { o.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char) } else { o.push('=') } }
    }
    o
}
pub fn b64dec(s: &str) -> Vec<u8> {
    let (mut o, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for ch in s.bytes() {
        let Some(v) = B64.iter().position(|&b| b == ch) else { continue };
        acc = acc << 6 | v as u32; bits += 6;
        if bits >= 8 { bits -= 8; o.push((acc >> bits) as u8); acc &= (1 << bits) - 1; }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn migrate_copies_missing_only() {
        let t = std::env::temp_dir().join(format!("hachiware-mig-{}", std::process::id())); let (o, n) = (t.join("old"), t.join("new"));
        let _ = std::fs::create_dir_all(&o); let _ = std::fs::create_dir_all(&n);
        std::fs::write(o.join("archive.jsonl"), "old-archive").unwrap(); std::fs::write(o.join("config.json"), "old-config").unwrap(); std::fs::write(n.join("config.json"), "new-config").unwrap();
        assert_eq!(migrate_dir(&o, &n), 1);
        assert_eq!(std::fs::read_to_string(n.join("archive.jsonl")).unwrap(), "old-archive");
        assert_eq!(std::fs::read_to_string(n.join("config.json")).unwrap(), "new-config"); // never overwritten
        assert_eq!(std::fs::read_to_string(o.join("archive.jsonl")).unwrap(), "old-archive"); // old dir untouched
        let _ = std::fs::remove_dir_all(&t);
    }
    // prod29 C1 regression: default name carries the SID, override is verbatim, and a pipe served by us connects only when the expected owner SID matches.
    #[test] fn pipe_name_has_sid() {
        let sid = my_sid(); assert!(sid.starts_with("S-1-"), "{sid}");
        assert_eq!(pipe_name_for(&sid, None), format!(r"\\.\pipe\hachiware-host-v1-{sid}"));
        assert_eq!(pipe_name_for(&sid, Some("x".into())), r"\\.\pipe\x");
    }
    #[test] fn connect_verifies_server_owner() {
        let name = format!(r"\\.\pipe\hachiware-test-c1-{}", std::process::id());
        let n2 = name.clone(); std::thread::spawn(move || { let _ = serve_on(&n2, |_f| {}); });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(connect_to(&name, &my_sid()).is_ok(), "own server must be accepted");
        let e = connect_to(&name, "S-1-5-21-1-2-3-4").unwrap_err(); // pretend we expect a different owner
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(connect_to(&name, "unknown").is_err());
    }
    // prod29 C2 regression: a child is in the job before it runs and is resumed; a job that refuses it means no child.
    #[test] fn spawn_child_is_in_job_and_runs() {
        let job = AgentJob::new();
        let mut c = std::process::Command::new("cmd"); c.args(["/c", "exit 7"]);
        let mut ch = job.spawn_child(&mut c, 0x0800_0000).expect("spawn");
        assert_eq!(ch.wait().unwrap().code(), Some(7), "child must have been resumed");
        let mut c2 = std::process::Command::new("cmd"); c2.args(["/c", "ping -n 30 127.0.0.1 >nul"]);
        let mut ch2 = job.spawn_child(&mut c2, 0x0800_0000).expect("spawn2");
        assert!(job.contains(ch2.id())); let _ = ch2.kill(); let _ = ch2.wait();
    }
    #[test] fn spawn_child_fails_closed() {
        let mut c = std::process::Command::new("cmd"); c.args(["/c", "ping -n 30 127.0.0.1 >nul"]);
        let bad = AgentJob(HANDLE(std::ptr::null_mut())); // add_pid must fail -> no child runs
        assert!(bad.spawn_child(&mut c, 0x0800_0000).is_err(), "must not run unguarded");
    }
    #[test] fn b64_roundtrip() { for n in 0..20 { let d: Vec<u8> = (0..n as u8).map(|x| x.wrapping_mul(37)).collect(); assert_eq!(b64dec(&b64enc(&d)), d); } }
}

/// Environment a fresh logon would give this user (system + user registry env), via CreateEnvironmentBlock.
/// A long-lived parent (service session, old shell) can hold a STALE environment that lacks variables set later,
/// e.g. CLAUDE_CODE_OAUTH_TOKEN; the child claude then falls back to an expired login ("authentication_failed").
/// Only variables ABSENT from our own environment are added; nothing is logged or stored by the host.
pub fn fresh_user_env() -> Vec<(String, String)> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{TOKEN_QUERY, TOKEN_DUPLICATE};
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut out = Vec::new();
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut tok).is_err() { return out; }
        let mut blk: *mut std::ffi::c_void = std::ptr::null_mut();
        if CreateEnvironmentBlock(&mut blk, Some(tok), false).is_ok() && !blk.is_null() {
            let mut p = blk as *const u16;
            loop {
                let mut n = 0; while *p.add(n) != 0 { n += 1; }
                if n == 0 { break; }
                let kv = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                if let Some((k, v)) = kv.split_once('=') { if !k.is_empty() && std::env::var_os(k).is_none() { out.push((k.to_string(), v.to_string())); } }
                p = p.add(n + 1);
            }
            let _ = DestroyEnvironmentBlock(blk);
        }
        let _ = CloseHandle(tok);
    }
    out
}
