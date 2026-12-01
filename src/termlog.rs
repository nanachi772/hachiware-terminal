//! prod43e (spec 3.26): terminal-pane transcript written from the terminal core's SCREEN STATE, not from raw bytes.
//! Why: ConPTY re-sends wrapped rows with explicit CRLFs once the screen scrolls, so the byte stream can not tell a wrap from a
//! real newline - but libghostty keeps the soft-wrap flags, and its formatter (plain, UNWRAP) hands back logical lines
//! (prod43d). Each pane owns a libghostty terminal of the SAME size as its ConPTY (resize follows), fed with the same bytes.
//! File = [committed lines][current tail]. Committed lines (everything older than the last `rows` logical lines, which can no
//! longer be on the screen) are appended once and never rewritten. The tail (what the screen still shows - prompts get redrawn
//! in place) is rewritten at every sync, so a redraw never leaves a duplicate. Syncs run at most about once a second while
//! output arrives, and once more when the pane closes; a crash keeps everything up to the last sync.
//! Masking (src/mask.rs) runs on each finished LOGICAL line (a token split by a wrap is whole again by then); a private-key block
//! is written as [MASKED] from BEGIN to END. While the alternate screen (vim, less ...) is active nothing is written: the log
//! keeps the normal screen's history only. Local only; masked text can not be recovered (user decision).
use crate::vt::{Term, H};
use std::ffi::c_void;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

extern "C" {
    fn ghostty_formatter_terminal_new(a: *const c_void, f: *mut H, t: H) -> i32;
    fn ghostty_formatter_set(f: H, opt: i32, v: *const c_void) -> i32;
    fn ghostty_formatter_format_buf(f: H, buf: *mut u8, len: usize, out: *mut usize) -> i32;
    fn ghostty_formatter_free(f: H);
    fn ghostty_terminal_get(t: H, d: i32, out: *mut c_void) -> i32;
}
const OPT_UNWRAP: i32 = 2; const DATA_ACTIVE_SCREEN: i32 = 6; const SCREEN_ALTERNATE: i32 = 1; const OUT_OF_SPACE: i32 = -3;
const SYNC_EVERY: Duration = Duration::from_millis(900);

pub struct TermLog {
    f: std::fs::File, term: Term, fmt: H, rows: u16, pub path: PathBuf,
    dirty: bool, last: Instant, last_cost: Duration,
    committed_lines: usize, committed_bytes: u64, anchor: Vec<String>, pem: bool,
}
unsafe impl Send for TermLog {} // only ever used under the host's shared lock

impl TermLog {
    /// `<dir>\\YYYY-MM-DD_HHMMSS_t<tid>.log`; the file is created new (a clash - same second, same id - gets -1, -2 ...). None = the log can not be made (the pane works without it).
    pub fn open(dir: &Path, tid: u32, cols: u16, rows: u16) -> Option<TermLog> {
        std::fs::create_dir_all(dir).ok()?;
        let stamp = crate::archive::now_local().replace(' ', "_").replace(':', ""); // "2026-11-28_171514"
        for n in 0..1000 {
            let name = if n == 0 { format!("{stamp}_t{tid}.log") } else { format!("{stamp}_t{tid}-{n}.log") };
            let path = dir.join(name);
            if let Ok(f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                let term = Term::new(cols.max(2), rows.max(1));
                let mut fmt: H = null_mut();
                unsafe { if ghostty_formatter_terminal_new(null(), &mut fmt, term.term) != 0 { return None; } let t = true; ghostty_formatter_set(fmt, OPT_UNWRAP, &t as *const bool as *const c_void); }
                return Some(TermLog { f, term, fmt, rows: rows.max(1), path, dirty: false, last: Instant::now(), last_cost: Duration::ZERO, committed_lines: 0, committed_bytes: 0, anchor: vec![], pem: false });
            }
        }
        None
    }
    /// the same bytes the ConPTY produced
    pub fn feed(&mut self, data: &[u8]) { self.term.write(data); self.dirty = true; self.tick(); }
    /// the ConPTY was resized: the core follows, so wraps keep matching what the shell drew
    pub fn resize(&mut self, cols: u16, rows: u16) { self.term.resize(cols.max(2), rows.max(1), 8, 16); self.rows = rows.max(1); self.dirty = true; }
    /// write now if something changed and the last write is old enough (a slow format - a big history - waits proportionally longer)
    pub fn tick(&mut self) { if self.dirty && self.last.elapsed() >= SYNC_EVERY.max(self.last_cost * 4) { self.sync(false); } }

    fn alt_screen(&self) -> bool { unsafe { let mut s: i32 = 0; ghostty_terminal_get(self.term.term, DATA_ACTIVE_SCREEN, &mut s as *mut i32 as *mut c_void) == 0 && s == SCREEN_ALTERNATE } }
    fn logical_lines(&self) -> Vec<String> {
        unsafe {
            let mut need = 0usize; let r = ghostty_formatter_format_buf(self.fmt, null_mut(), 0, &mut need);
            if r != OUT_OF_SPACE || need == 0 { return vec![]; }
            let mut buf = vec![0u8; need]; let mut got = 0usize;
            if ghostty_formatter_format_buf(self.fmt, buf.as_mut_ptr(), need, &mut got) != 0 { return vec![]; }
            String::from_utf8_lossy(&buf[..got.min(need)]).split('\n').map(|l| l.trim_end_matches('\r').to_string()).collect()
        }
    }
    /// mask one logical line; `pem` carries the private-key-block state across lines
    fn masked(l: &str, pem: &mut bool) -> String {
        if *pem || (l.contains("-----BEGIN") && l.contains("PRIVATE KEY-----")) { *pem = !l.contains("-----END"); "[MASKED]".to_string() } else { crate::mask::mask(l) }
    }
    /// `last` = the pane is closing: every line is final
    pub fn sync(&mut self, last: bool) {
        self.dirty = false; self.last = Instant::now();
        if self.alt_screen() { return; } // also when the pane closes inside a full-screen app: the file keeps the last normal-screen sync, never the app's screen
        let t0 = Instant::now(); let lines = self.logical_lines(); self.last_cost = t0.elapsed();
        // the core's history is bounded: if its oldest lines were pruned the indices shift - find the committed tail again
        if self.committed_lines > 0 {
            let n = self.anchor.len();
            let ok = self.committed_lines >= n && lines.len() >= self.committed_lines && lines[self.committed_lines - n..self.committed_lines] == self.anchor[..];
            if !ok {
                self.committed_lines = (n..=lines.len()).rev().find(|&e| lines[e - n..e] == self.anchor[..]).unwrap_or_else(|| lines.len().saturating_sub(self.rows as usize));
            }
        }
        // everything older than the last `rows` logical lines can no longer be on the screen (a screen row belongs to one line)
        let n_commit = if last { lines.len() } else { lines.len().saturating_sub(self.rows as usize) }.max(self.committed_lines);
        if self.f.seek(SeekFrom::Start(self.committed_bytes)).is_err() { return; }
        let mut pem = self.pem; let mut out = Vec::<u8>::new();
        for l in &lines[self.committed_lines.min(lines.len())..n_commit.min(lines.len())] { out.extend_from_slice(Self::masked(l, &mut pem).as_bytes()); out.push(b'\n'); }
        let committed_len = out.len() as u64;
        let mut pem_tail = pem;
        for l in &lines[n_commit.min(lines.len())..] { out.extend_from_slice(Self::masked(l, &mut pem_tail).as_bytes()); out.push(b'\n'); }
        if self.f.write_all(&out).is_err() { return; }
        let _ = self.f.set_len(self.committed_bytes + out.len() as u64); let _ = self.f.flush();
        self.committed_bytes += committed_len; self.pem = pem;
        let from = self.committed_lines.min(lines.len()); self.committed_lines = n_commit.min(lines.len());
        let _ = from; self.anchor = lines[self.committed_lines.saturating_sub(3)..self.committed_lines].to_vec();
    }
}
impl Drop for TermLog { fn drop(&mut self) { self.sync(true); unsafe { ghostty_formatter_free(self.fmt); } } } // closing the pane writes everything that is left

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("hachiware-termlog-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); d }
    fn read(p: &Path) -> String { std::fs::read_to_string(p).unwrap() }
    #[test] fn autowrapped_text_is_one_line_and_real_newlines_stay() {
        let d = tmp("a"); let mut l = TermLog::open(&d, 7, 20, 5).unwrap(); let p = l.path.clone();
        l.feed(b"\x1b]0;title\x07\x1b[32mhello\x1b[0m\r\nAAAAAAAAAABBBBBBBBBBCCCCCCCCCCDDDDD\r\nsecond\r\n"); drop(l);
        assert_eq!(read(&p), "hello\nAAAAAAAAAABBBBBBBBBBCCCCCCCCCCDDDDD\nsecond\n");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_token_split_by_a_wrap_is_masked_and_not_on_disk() {
        let d = tmp("c"); let mut l = TermLog::open(&d, 1, 20, 5).unwrap(); let p = l.path.clone();
        l.feed(b"key= sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz ip 10.1.2.3\r\n"); // wraps at 20 columns, inside the token
        l.sync(false); let live = read(&p); drop(l); let got = read(&p);
        for g in [&live, &got] { assert!(g.contains("[MASKED]") && !g.contains("AbCdEf") && g.contains("10.1.2.3"), "{g}"); }
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn scrolling_output_has_no_gap_and_no_duplicate_and_redraws_leave_no_copy() {
        let d = tmp("d"); let mut l = TermLog::open(&d, 1, 30, 5).unwrap(); let p = l.path.clone();
        for i in 0..120 { l.feed(format!("line {i}\r\n").as_bytes()); l.sync(false); if i % 7 == 0 { l.feed(b"PS> typing\x1b[2K\rPS> typing more"); l.sync(false); l.feed(b"\x1b[2K\r"); } }
        drop(l);
        let got = read(&p); let lines: Vec<&str> = got.lines().filter(|x| x.starts_with("line ")).collect();
        assert_eq!(lines.len(), 120, "every line exactly once");
        for (i, x) in lines.iter().enumerate() { assert_eq!(*x, format!("line {i}")); }
        assert!(got.lines().filter(|x| x.starts_with("PS>")).count() <= 1, "a redrawn prompt must not repeat: {got}");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_long_history_beyond_the_core_scrollback_is_still_complete() { // committed lines are written once, so the core pruning its oldest rows loses nothing
        let d = tmp("l"); let mut l = TermLog::open(&d, 1, 60, 10).unwrap(); let p = l.path.clone();
        for i in 0..60_000 { l.feed(format!("history line number {i} with some padding text to take room\r\n").as_bytes()); if i % 300 == 0 { l.sync(false); } }
        drop(l); let got = read(&p); let n = got.lines().filter(|x| x.starts_with("history line number ")).count();
        assert_eq!(n, 60_000, "no gap");
        let mut prev = -1i64; for x in got.lines().filter(|x| x.starts_with("history line number ")) { let k: i64 = x.split(' ').nth(3).unwrap().parse().unwrap(); assert_eq!(k, prev + 1, "in order, once"); prev = k; }
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn the_file_is_current_after_a_sync_without_closing() {
        let d = tmp("e"); let mut l = TermLog::open(&d, 1, 40, 5).unwrap(); let p = l.path.clone();
        l.feed(b"hello world\r\nprompt> "); l.sync(false);
        assert!(read(&p).contains("hello world") && read(&p).contains("prompt>"), "{}", read(&p)); // survives a crash right here
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_private_key_block_is_masked_on_every_line() {
        let d = tmp("f"); let mut l = TermLog::open(&d, 1, 60, 6).unwrap(); let p = l.path.clone();
        l.feed(b"cat key.pem\r\n-----BEGIN OPENSSH PRIVATE KEY-----\r\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU\r\nAAAAB3NzaC1yc2EAAAADAQABAAABgQ\r\n-----END OPENSSH PRIVATE KEY-----\r\nafter\r\n"); drop(l);
        let got = read(&p); assert!(!got.contains("b3BlbnNz") && !got.contains("AAAAB3Nz") && got.contains("cat key.pem") && got.contains("after"), "{got}");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn the_alternate_screen_is_not_logged() {
        let d = tmp("g"); let mut l = TermLog::open(&d, 1, 40, 6).unwrap(); let p = l.path.clone();
        l.feed(b"before\r\n\x1b[?1049hFULLSCREEN-APP-TEXT\r\n"); l.sync(false); l.feed(b"\x1b[?1049lafter\r\n"); drop(l);
        let got = read(&p); assert!(got.contains("before") && got.contains("after") && !got.contains("FULLSCREEN"), "{got}");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn closing_the_pane_inside_a_fullscreen_app_does_not_write_its_screen() {
        let d = tmp("i"); let mut l = TermLog::open(&d, 1, 40, 6).unwrap(); let p = l.path.clone();
        l.feed(b"normal line\r\n"); l.sync(false); l.feed(b"\x1b[?1049hSECRET-FULLSCREEN\r\n"); drop(l);
        let got = read(&p); assert!(got.contains("normal line") && !got.contains("SECRET-FULLSCREEN"), "{got}");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn two_panes_in_the_same_second_get_two_files() {
        let d = tmp("h"); let a = TermLog::open(&d, 1, 20, 5).unwrap(); let b = TermLog::open(&d, 1, 20, 5).unwrap(); let c = TermLog::open(&d, 2, 20, 5).unwrap();
        assert!(a.path != b.path && a.path != c.path && b.path != c.path);
        assert!(a.path.file_name().unwrap().to_string_lossy().ends_with("_t1.log"));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3); drop((a, b, c)); let _ = std::fs::remove_dir_all(&d);
    }
}
