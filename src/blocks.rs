//! Spec 3.17 / 3.19 (host side): follow a terminal's byte stream and
//!  - cut it into command blocks using the shell-integration marks OSC 133 (A prompt, B prompt end, C output start, D end;exit),
//!    where C carries the command line (base64) so the block text does not depend on echo/redraw noise;
//!  - spot dev-server URLs (http://localhost:PORT) in completed output lines.
//! A tiny stateful escape-sequence skipper keeps plain text only; chunk boundaries may fall anywhere. Local only.
use crate::proto::b64dec;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub struct Block { pub n: u32, pub cmd: String, pub output: String, pub exit: Option<i32>, pub ms: u64 }

#[derive(Clone, Copy, PartialEq)]
enum St { Ground, Esc, EscSkip1, Csi, Osc, OscEsc }
struct Cap { cmd: String, start: Instant, out: Vec<u8> }
pub const MAX_BLOCKS: usize = 200;
const OUT_CAP: usize = 8000; // chars kept per block (the end of the output)
pub struct Blocks { st: St, osc: Vec<u8>, cap: Option<Cap>, line: Vec<u8>, seen_dev: Vec<String>, next: u32, pub done: Vec<Block> }
#[derive(Default)]
pub struct Feed { pub finished: Vec<Block>, pub dev: Vec<String> }

impl Default for Blocks { fn default() -> Self { Blocks { st: St::Ground, osc: vec![], cap: None, line: vec![], seen_dev: vec![], next: 1, done: vec![] } } }
impl Blocks {
    pub fn feed(&mut self, data: &[u8]) -> Feed {
        let mut f = Feed::default();
        for &b in data {
            match self.st {
                St::Ground => match b {
                    0x1b => self.st = St::Esc,
                    b'\n' => { self.text(b); self.scan_line(&mut f); }
                    b'\t' => self.text(b),
                    0..=0x1f | 0x7f => {}
                    _ => self.text(b),
                },
                St::Esc => self.st = match b { b'[' => St::Csi, b']' | b'P' | b'X' | b'^' | b'_' => { self.osc.clear(); St::Osc } b'(' | b')' | b'*' | b'+' | b'#' | b'%' => St::EscSkip1, _ => St::Ground },
                St::EscSkip1 => self.st = St::Ground,
                St::Csi => if (0x40..=0x7e).contains(&b) { self.st = St::Ground },
                St::Osc => match b { 0x07 => { self.mark(&mut f); self.st = St::Ground } 0x1b => self.st = St::OscEsc, _ => if self.osc.len() < 4096 { self.osc.push(b) } },
                St::OscEsc => { if b == b'\\' { self.mark(&mut f); self.st = St::Ground } else { self.st = St::Ground } }
            }
        }
        f
    }
    fn text(&mut self, b: u8) {
        if let Some(c) = &mut self.cap { if c.out.len() < 1 << 20 { c.out.push(b); } }
        if self.line.len() < 1024 { self.line.push(b); }
    }
    fn scan_line(&mut self, f: &mut Feed) {
        let l = String::from_utf8_lossy(&self.line).to_string(); self.line.clear();
        if !l.contains("http") { return; }
        for u in crate::links::dev_urls(&l) { if !self.seen_dev.contains(&u) { self.seen_dev.push(u.clone()); f.dev.push(u); } }
    }
    fn mark(&mut self, f: &mut Feed) {
        let o = String::from_utf8_lossy(&self.osc).to_string(); self.osc.clear();
        let Some(rest) = o.strip_prefix("133;") else { return };
        let (kind, arg) = rest.split_once(';').unwrap_or((rest, ""));
        match kind {
            "C" => self.cap = Some(Cap { cmd: String::from_utf8_lossy(&b64dec(arg)).trim().to_string(), start: Instant::now(), out: vec![] }),
            "D" => if let Some(c) = self.cap.take() {
                let mut out = String::from_utf8_lossy(&c.out).replace("\r\n", "\n").replace('\r', "\n");
                out = out.trim_matches(|x: char| x == '\n' || x == ' ').to_string();
                let n = out.chars().count();
                if n > OUT_CAP { out = format!("…(前略)\n{}", out.chars().skip(n - OUT_CAP).collect::<String>()); }
                if c.cmd.is_empty() && out.is_empty() { return; } // an empty Enter
                let b = Block { n: self.next, cmd: c.cmd, output: out, exit: arg.trim().parse().ok(), ms: c.start.elapsed().as_millis() as u64 };
                self.next += 1; self.done.push(b.clone()); if self.done.len() > MAX_BLOCKS { self.done.remove(0); }
                f.finished.push(b);
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::b64enc;
    fn osc(s: &str) -> Vec<u8> { format!("\x1b]133;{s}\x07").into_bytes() }
    #[test] fn one_block_with_split_chunks_and_escapes() {
        let mut b = Blocks::default();
        let mut all = vec![]; all.extend(osc("A")); all.extend(b"PS C:\\> "); all.extend(osc("B"));
        all.extend(osc(&format!("C;{}", b64enc("echo こんにちは".as_bytes()))));
        all.extend("\r\n\x1b[32mこんにちは\x1b[0m\r\nline2\r\n".as_bytes()); all.extend(osc("D;3")); all.extend(osc("A"));
        let mut fin = vec![];
        for ch in all.chunks(5) { fin.extend(b.feed(ch).finished); } // 5-byte chunks cut escapes and UTF-8 in half
        assert_eq!(fin.len(), 1);
        assert_eq!((fin[0].n, fin[0].cmd.as_str(), fin[0].output.as_str(), fin[0].exit), (1, "echo こんにちは", "こんにちは\nline2", Some(3)));
        assert_eq!(b.done, fin);
    }
    #[test] fn empty_enter_and_st_terminator_and_numbering() {
        let mut b = Blocks::default();
        b.feed(&osc("C;")); assert!(b.feed(&osc("D;0")).finished.is_empty()); // nothing typed, nothing printed
        b.feed(b"\x1b]133;C;YQ==\x1b\\x\r\n\x1b]133;D;0\x1b\\");
        b.feed(&osc(&format!("C;{}", b64enc(b"b")))); let f = b.feed(&osc("D;1"));
        assert_eq!(b.done.len(), 2); assert_eq!((b.done[0].cmd.as_str(), b.done[0].output.as_str(), b.done[1].n, f.finished[0].exit), ("a", "x", 2, Some(1)));
    }
    #[test] fn dev_server_url_once_per_line() {
        let mut b = Blocks::default();
        assert!(b.feed(b"  Local:   http://local").dev.is_empty()); // a half line is not judged
        assert_eq!(b.feed(b"host:5173/\r\n").dev, ["http://localhost:5173"]);
        assert!(b.feed(b"again http://localhost:5173/\n").dev.is_empty());
    }
}
