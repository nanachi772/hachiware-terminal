//! Spec 3.19: find clickable things in plain text: http(s) URLs and `path:line` references. Indices are CHAR offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct Link { pub start: usize, pub end: usize, pub target: String } // target: the URL, or "path:line" for a file reference

const TRAIL: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"', '`', '>', '、', '。', '」', '）'];
const LEAD: &[char] = &['(', '[', '{', '\'', '"', '`', '<', '「', '（'];

pub fn find(text: &str) -> Vec<Link> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_whitespace() { i += 1; continue; }
        let mut j = i; while j < c.len() && !c[j].is_whitespace() { j += 1; }
        // the whitespace-delimited token c[i..j]; a URL may be glued to text like "(https://x)"
        let tok: String = c[i..j].iter().collect();
        if let Some(off) = tok.find("https://").or_else(|| tok.find("http://")) {
            let s = i + tok[..off].chars().count();
            let mut e = j;
            while e > s && TRAIL.contains(&c[e - 1]) {
                // keep a closing ')' that balances an opening '(' inside the URL (wikipedia style)
                if c[e - 1] == ')' && c[s..e].iter().filter(|x| **x == '(').count() >= c[s..e].iter().filter(|x| **x == ')').count() { break; }
                e -= 1;
            }
            let url: String = c[s..e].iter().collect();
            let after = url.find("://").unwrap() + 3;
            if url.len() > after && !url.chars().any(|x| x.is_control()) { out.push(Link { start: s, end: e, target: url }); }
        } else {
            let mut s = i; while s < j && LEAD.contains(&c[s]) { s += 1; }
            let mut e = j; while e > s && TRAIL.contains(&c[e - 1]) { e -= 1; }
            if e > s { if let Some(t) = path_line(&c[s..e].iter().collect::<String>()) { out.push(Link { start: s, end: e, target: t }); } }
        }
        i = j;
    }
    out
}

/// "src/a.rs:42" / "C:\x\y.rs:7:3" / "./a/b.ts:10" -> "path:line". The line is required; a path needs a separator or an extension.
fn path_line(t: &str) -> Option<String> {
    let (rest, last) = t.rsplit_once(':')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 7 && s.chars().all(|x| x.is_ascii_digit());
    if !digits(last) { return None; }
    // path:line:col -> the line wins (a single letter before is a drive, not a line)
    let (path, line) = match rest.rsplit_once(':') { Some((p, l)) if digits(l) && p.len() > 1 => (p, l), _ => (rest, last) };
    let drive = path.len() > 2 && path.as_bytes()[1] == b':' && path.as_bytes()[0].is_ascii_alphabetic();
    if path.is_empty() || (path.contains(':') && !(drive && !path[2..].contains(':'))) { return None; }
    if path.chars().any(|x| matches!(x, '<' | '>' | '|' | '*' | '?' | '"')) { return None; }
    let name = path.rsplit(|x| x == '/' || x == '\\').next()?;
    let has_ext = name.rsplit_once('.').map_or(false, |(_, e)| !e.is_empty() && e.len() <= 8 && e.chars().all(|x| x.is_ascii_alphanumeric()));
    if name.is_empty() || !(has_ext || path.contains('/') || path.contains('\\')) { return None; }
    Some(format!("{path}:{line}"))
}

/// Dev-server URLs in `text` (localhost / 127.0.0.1 / 0.0.0.0 / [::1] with an explicit port); 0.0.0.0 is shown as localhost.
pub fn dev_urls(text: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for l in find(text) {
        let Some(rest) = l.target.strip_prefix("http://").or_else(|| l.target.strip_prefix("https://")) else { continue };
        let scheme = if l.target.starts_with("https") { "https" } else { "http" };
        let hostport = rest.split(|x| x == '/' || x == '?' || x == '#').next().unwrap_or("");
        let (host, port) = match hostport.rsplit_once(':') { Some((h, p)) if !p.is_empty() && p.chars().all(|x| x.is_ascii_digit()) => (h, p), _ => continue };
        if !matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "[::]") { continue; }
        let host = if host == "0.0.0.0" || host == "[::]" { "localhost" } else { host };
        let u = format!("{scheme}://{host}:{port}"); if !v.contains(&u) { v.push(u); }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str) -> Vec<String> { find(s).into_iter().map(|l| l.target).collect() }
    #[test] fn urls() {
        assert_eq!(t("see https://example.com/a?b=1. ok"), ["https://example.com/a?b=1"]);
        assert_eq!(t("(http://localhost:5173/)"), ["http://localhost:5173/"]);
        assert_eq!(t("参照: https://en.wikipedia.org/wiki/Foo_(bar) です"), ["https://en.wikipedia.org/wiki/Foo_(bar)"]);
        assert!(t("http://").is_empty());
        let l = &find("ab https://x.io/p cd")[0]; assert_eq!((l.start, l.end), (3, 17));
    }
    #[test] fn paths() {
        assert_eq!(t("error at src/main.rs:42:7: boom"), ["src/main.rs:42"]);
        assert_eq!(t(r"see C:\Users\a\b.rs:7 now"), [r"C:\Users\a\b.rs:7"]);
        assert_eq!(t("(./a/b.ts:10)"), ["./a/b.ts:10"]);
        assert_eq!(t("README.md:3"), ["README.md:3"]);
        assert!(t("time 12:30 ratio 3:4 note: x").is_empty());
        assert!(t("src/main.rs and plain words").is_empty());
    }
    #[test] fn dev() {
        assert_eq!(dev_urls("  ➜  Local:   http://localhost:5173/\n  Network: http://192.168.0.2:5173/"), ["http://localhost:5173"]);
        assert_eq!(dev_urls("Listening on http://0.0.0.0:8000 and http://127.0.0.1:8000"), ["http://localhost:8000", "http://127.0.0.1:8000"]);
        assert!(dev_urls("https://example.com:443/").is_empty());
    }
}
