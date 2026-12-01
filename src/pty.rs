//! ConPTY wrapper (from the prototype), with working directory, resize and liveness check.
//! Handles are held as Options and each is closed exactly once: the same terminal can be dropped by the
//! reader thread and by a request handler at different times, and a double CloseHandle / ClosePseudoConsole
//! on another thread's handle would corrupt unrelated handles (the 2026-11-26 freeze investigation).
#![allow(clippy::missing_safety_doc)]
use std::ffi::c_void;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::*;
use windows::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows::Win32::System::Threading::*;

pub struct Pty { hpc: Option<HPCON>, input: Option<HANDLE>, output: Option<HANDLE>, process: Option<HANDLE> }
unsafe impl Send for Pty {}
unsafe impl Sync for Pty {}

/// Full path: a relative name could pick up a planted powershell.exe from the current directory.
pub fn powershell_cmd() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r#""{root}\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile"#)
}

impl Pty {
    pub fn spawn(cols: i16, rows: i16, cmdline: &str, cwd: Option<&str>, gate: Option<&dyn Fn(u32) -> bool>) -> windows::core::Result<Pty> {
        unsafe {
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            let sa: Option<*const SECURITY_ATTRIBUTES> = None;
            CreatePipe(&mut in_r, &mut in_w, sa, 0)?;
            CreatePipe(&mut out_r, &mut out_w, sa, 0)?;
            let hpc = CreatePseudoConsole(COORD { X: cols, Y: rows }, in_r, out_w, 0)?;
            let mut sz = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut sz);
            let mut buf = vec![0u8; sz];
            let al = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr() as *mut c_void);
            InitializeProcThreadAttributeList(Some(al), 1, None, &mut sz)?;
            UpdateProcThreadAttribute(al, 0, 0x00020016, Some(hpc.0 as *const c_void), std::mem::size_of::<HPCON>(), None, None)?;
            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = al;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES; // NULL std handles => child binds to the pty
            let mut cmd: Vec<u16> = cmdline.encode_utf16().chain(Some(0)).collect();
            let wcwd: Option<Vec<u16>> = cwd.map(|c| c.encode_utf16().chain(Some(0)).collect());
            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessW(None, Some(PWSTR(cmd.as_mut_ptr())), None, None, false, EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED, None,
                wcwd.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()), &si.StartupInfo, &mut pi)?;
            // prod29 C2: the shell starts suspended and runs only after `gate` (job registration) accepts it. fail-closed.
            if gate.is_some_and(|g| !g(pi.dwProcessId)) || ResumeThread(pi.hThread) == u32::MAX {
                let _ = TerminateProcess(pi.hProcess, 1);
                let _ = (CloseHandle(pi.hThread), CloseHandle(pi.hProcess), CloseHandle(in_r), CloseHandle(out_w), CloseHandle(in_w), CloseHandle(out_r));
                ClosePseudoConsole(hpc);
                return Err(windows::core::Error::new(E_FAIL, "could not place shell in the agent job"));
            }
            let _ = CloseHandle(pi.hThread);
            let _ = (CloseHandle(in_r), CloseHandle(out_w)); // the pseudoconsole owns its ends now
            Ok(Pty { hpc: Some(hpc), input: Some(in_w), output: Some(out_r), process: Some(pi.hProcess) })
        }
    }
    pub fn send(&self, s: &[u8]) { unsafe { let Some(h) = self.input else { return }; let mut n = 0; let _ = WriteFile(h, Some(s), Some(&mut n), None); } }
    pub fn resize(&self, cols: i16, rows: i16) { unsafe { let Some(h) = self.hpc else { return }; let _ = ResizePseudoConsole(h, COORD { X: cols, Y: rows }); } }
    /// Non-blocking read (ConPTY keeps the pipe open until ClosePseudoConsole, so blocking reads would hang).
    pub fn read_available(&self) -> Vec<u8> {
        let mut out = Vec::new();
        unsafe {
            let Some(h) = self.output else { return out; };
            loop {
                let mut avail = 0u32;
                if PeekNamedPipe(h, None, 0, None, Some(&mut avail), None).is_err() || avail == 0 { break; }
                let mut b = vec![0u8; avail.min(65536) as usize];
                let mut n = 0u32;
                if ReadFile(h, Some(&mut b), Some(&mut n), None).is_err() || n == 0 { break; }
                out.extend_from_slice(&b[..n as usize]);
            }
        }
        out
    }
    /// A closed pty is not alive: after Drop the handles are gone, and callers must treat it as ended.
    pub fn alive(&self) -> bool { unsafe { let Some(h) = self.process else { return false }; WaitForSingleObject(h, 0) == WAIT_TIMEOUT } }
    pub fn pid(&self) -> u32 { unsafe { let Some(h) = self.process else { return 0 }; GetProcessId(h) } }
    /// Terminate the shell. This does NOT wait for it, and does not close the pseudoconsole - that happens
    /// when the last reference goes (see Drop), off any request path.
    pub fn kill(&self) { unsafe { let Some(h) = self.process else { return }; let _ = TerminateProcess(h, 1); } }
}
impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            // each handle is closed exactly once, in this order: the pseudoconsole first so any pending
            // I/O on its ends completes with an error instead of blocking, then our own pipe ends.
            if let Some(hpc) = self.hpc.take() { ClosePseudoConsole(hpc); }
            if let Some(h) = self.input.take() { let _ = CloseHandle(h); }
            if let Some(h) = self.output.take() { let _ = CloseHandle(h); }
            if let Some(h) = self.process.take() { let _ = CloseHandle(h); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test] fn pty_lifecycle_survives_multiple_refs() {
        let p = Arc::new(Pty::spawn(40, 12, &powershell_cmd(), None, None).expect("spawn"));
        assert!(p.alive());
        let p2 = p.clone();
        p2.send(b"exit\r");
        // two references to one pty: closing one must not double-close the other's handles
        drop(p);
        let mut waited = 0;
        while p2.alive() && waited < 5000 { std::thread::sleep(std::time::Duration::from_millis(20)); waited += 20; }
        drop(p2); // runs ClosePseudoConsole exactly once, on the last reference
    }
}
