//! prod114: a tiny Markdown reader for the chat text (tables, ``` fences, `code`, **bold**, *italic*, # headings, - bullets).
//! It turns the source into the text the chat DISPLAYS (markers removed) plus style ranges in UTF-16 offsets, so the layout, the
//! mouse selection and Ctrl+C (prod105) all work on the very same plain string. Anything unfinished (an unclosed fence or marker,
//! a table that has no separator row yet) stays literal, so streaming text never breaks.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum St { Bold, Italic, Code, Block, Head }

#[derive(Clone, Debug, Default)]
pub struct Md { pub text: String, pub spans: Vec<(u32, u32, St)>,
    /// prod116: UTF-16 ranges of the CLOSED ``` fences' contents in `text` (fence lines and the language name are not included).
    /// An unclosed fence still streaming is not listed, so no copy button can point at half a block.
    pub fences: Vec<(u32, u32)> }

struct B { text: String, n: u32, spans: Vec<(u32, u32, St)> }
impl B {
    fn put(&mut self, s: &str) { self.text.push_str(s); self.n += s.encode_utf16().count() as u32; }
    fn styled(&mut self, s: &str, st: St) { let a = self.n; self.put(s); if self.n > a { self.spans.push((a, self.n, st)); } }
}

/// display width in monospace cells (CJK / full-width / emoji = 2; the PC layout forces exactly that with a minimum advance, see `wide_ranges`)
pub fn cw(c: char) -> f32 {
    let u = c as u32;
    if (0x1100..=0x115f).contains(&u) || (0x2e80..=0xa4cf).contains(&u) || (0xac00..=0xd7a3).contains(&u) || (0xf900..=0xfaff).contains(&u)
        || (0xfe30..=0xfe6f).contains(&u) || (0xff00..=0xff60).contains(&u) || (0xffe0..=0xffe6).contains(&u) || (0x1f300..=0x1faff).contains(&u)
        || (0x20000..=0x3fffd).contains(&u) { 2.0 } else { 1.0 }
}
/// UTF-16 ranges of the runs of wide characters in `s` (the ui gives them a 2-cell minimum advance so every table column lines up whatever the fallback font's glyph widths are)
pub fn wide_ranges(s: &str) -> Vec<(u32, u32)> {
    let (mut out, mut n, mut start): (Vec<(u32, u32)>, u32, Option<u32>) = (vec![], 0, None);
    for c in s.chars() { let w = cw(c) > 1.0; if w && start.is_none() { start = Some(n); } if !w { if let Some(a) = start.take() { out.push((a, n)); } } n += c.len_utf16() as u32; }
    if let Some(a) = start { out.push((a, n)); } out
}
/// what Ctrl+C copies: table rules dropped, cells joined by tabs (no box-drawing symbols); everything else is untouched
pub fn copy_plain(s: &str) -> String {
    s.split('\n').filter(|l| !(l.contains('─') && l.chars().all(|c| matches!(c, '─' | '┼' | ' '))))
        .map(|l| if l.contains('│') { l.split('│').map(|c| c.trim()).collect::<Vec<_>>().join("\t") } else { l.to_string() })
        .collect::<Vec<_>>().join("\n")
}
fn sw(s: &str) -> f32 { s.chars().map(cw).sum() }

/// `text` with the inline markers removed (used for table cells, which are shown as plain monospace text)
pub fn plain(s: &str) -> String { let mut b = B { text: String::new(), n: 0, spans: vec![] }; inline(&mut b, s); b.text }

fn inline(b: &mut B, s: &str) {
    let c: Vec<char> = s.chars().collect(); let mut i = 0; let mut lit = String::new();
    macro_rules! flush { () => { if !lit.is_empty() { let t = std::mem::take(&mut lit); b.put(&t); } } }
    while i < c.len() {
        if c[i] == '`' { if let Some(e) = (i + 1..c.len()).find(|&k| c[k] == '`') { if e > i + 1 { flush!(); b.styled(&c[i + 1..e].iter().collect::<String>(), St::Code); i = e + 1; continue; } } }
        if c[i] == '*' && c.get(i + 1) == Some(&'*') && c.get(i + 2).is_some_and(|x| *x != '*' && !x.is_whitespace()) {
            if let Some(e) = (i + 3..c.len().saturating_sub(1)).find(|&k| c[k] == '*' && c[k + 1] == '*' && !c[k - 1].is_whitespace()) {
                flush!(); let a = b.n; inline(b, &c[i + 2..e].iter().collect::<String>()); if b.n > a { b.spans.push((a, b.n, St::Bold)); } i = e + 2; continue;
            }
        }
        if c[i] == '*' && c.get(i + 1).is_some_and(|x| *x != '*' && !x.is_whitespace()) {
            if let Some(e) = (i + 2..c.len()).find(|&k| c[k] == '*' && !c[k - 1].is_whitespace() && c.get(k + 1) != Some(&'*')) {
                flush!(); let a = b.n; inline(b, &c[i + 1..e].iter().collect::<String>()); if b.n > a { b.spans.push((a, b.n, St::Italic)); } i = e + 1; continue;
            }
        }
        lit.push(c[i]); i += 1;
    }
    flush!();
}

fn cells(l: &str) -> Vec<String> {
    let t = l.trim(); let t = t.strip_prefix('|').unwrap_or(t); let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|x| x.trim().to_string()).collect()
}
fn is_sep(l: &str) -> bool { let c = cells(l); l.contains('|') && c.iter().all(|x| x.contains('-') && x.chars().all(|y| y == '-' || y == ':')) }
fn is_row(l: &str) -> bool { l.trim_start().starts_with('|') }
fn pad(s: &str, w: f32) -> String { format!("{s}{}", " ".repeat((w - sw(s)).round().max(0.0) as usize)) }
fn fit(s: &str, w: f32) -> String {
    if sw(s) <= w + 0.01 { return s.to_string(); }
    let mut o = String::new(); let mut n = 0.0; for ch in s.chars() { if n + cw(ch) + 1.0 > w { break; } o.push(ch); n += cw(ch); } o.push('…'); o
}

fn table(b: &mut B, rows: &[Vec<String>], cols: usize) {
    let n = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut w: Vec<f32> = (0..n).map(|k| rows.iter().map(|r| r.get(k).map_or(0.0, |c| sw(c))).fold(1.0, f32::max)).collect();
    let sepw = 3 * n.saturating_sub(1);
    while w.iter().sum::<f32>() + sepw as f32 > cols.max(n * 4 + sepw) as f32 { // too wide: shave the widest column (cells are cut with …)
        let k = (0..n).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap(); if w[k] <= 4.0 { break; } w[k] -= 1.0;
    }
    let line = |r: &Vec<String>| (0..n).map(|k| pad(&fit(r.get(k).map_or("", |s| s.as_str()), w[k]), w[k])).collect::<Vec<_>>().join(" │ ").trim_end().to_string();
    let rule = w.iter().map(|&x| "─".repeat(x.round() as usize)).collect::<Vec<_>>().join("─┼─");
    let mut out = vec![line(&rows[0]), rule]; for r in &rows[1..] { out.push(line(r)); }
    let a = b.n; b.put(&out.join("\n")); b.spans.push((a, b.n, St::Block));
    let hl = out[0].encode_utf16().count() as u32; b.spans.push((a, a + hl, St::Bold));
}

/// `cols` = how many monospace cells fit in the chat column (tables wider than that get their cells cut with …)
pub fn render(src: &str, cols: usize) -> Md {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut b = B { text: String::new(), n: 0, spans: vec![] };
    let mut fences: Vec<(u32, u32)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if i > 0 { b.put("\n"); }
        let l = lines[i]; let t = l.trim_start();
        if t.starts_with("```") {
            if let Some(j) = (i + 1..lines.len()).find(|&k| lines[k].trim_start().starts_with("```")) {
                let a = b.n;
                b.styled(&lines[i + 1..j].join("
"), St::Block);
                if b.n > a { fences.push((a, b.n)); } // prod116: what the copy button takes (the code alone)
                i = j + 1; continue;
            }
            // unclosed (still streaming): the rest is literal text
            b.put(&lines[i..].join("\n")); break;
        }
        if is_row(l) && i + 2 < lines.len() && is_sep(lines[i + 1]) && is_row(lines[i + 2]) && !cells(l).is_empty() { // header + separator alone (still streaming) stays literal
            let mut rows = vec![cells(l)]; let mut j = i + 2;
            while j < lines.len() && is_row(lines[j]) { rows.push(cells(lines[j])); j += 1; }
            for r in rows.iter_mut() { for c in r.iter_mut() { *c = plain(c); } }
            table(&mut b, &rows, cols); i = j; continue;
        }
        let hs = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hs) && t[hs..].starts_with(' ') { let a = b.n; inline(&mut b, t[hs..].trim()); if b.n > a { b.spans.push((a, b.n, St::Head)); } i += 1; continue; }
        let ind = &l[..l.len() - t.len()];
        if (t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ")) && t.len() > 2 { b.put(ind); b.put("• "); inline(&mut b, &t[2..]); i += 1; continue; }
        inline(&mut b, l); i += 1;
    }
    Md { text: b.text, spans: b.spans, fences }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sp(m: &Md, st: St) -> Vec<String> { m.spans.iter().filter(|s| s.2 == st).map(|s| utf16(&m.text, s.0, s.1)).collect() }
    fn utf16(t: &str, a: u32, b: u32) -> String { let u: Vec<u16> = t.encode_utf16().collect(); String::from_utf16_lossy(&u[a as usize..b as usize]) }
    #[test] fn inline_markers_are_removed() {
        let m = render("a **bold** and *it* and `co de` x", 80);
        assert_eq!(m.text, "a bold and it and co de x");
        assert_eq!(sp(&m, St::Bold), ["bold"]); assert_eq!(sp(&m, St::Italic), ["it"]); assert_eq!(sp(&m, St::Code), ["co de"]);
    }
    #[test] fn unfinished_markers_stay_literal() {
        for s in ["**open", "*open", "`open", "2 * 3 * 4", "a ** b", "snake_case_name", "| a | b |", "```rs\nlet x"] { assert_eq!(render(s, 80).text, s, "{s}"); assert!(render(s, 80).spans.is_empty(), "{s}"); }
    }
    #[test] fn fence_becomes_a_block_without_the_fence_lines() {
        let m = render("before\n```rust\nfn a() {}\nlet b = 1;\n```\nafter", 80);
        assert_eq!(m.text, "before\nfn a() {}\nlet b = 1;\nafter"); assert_eq!(sp(&m, St::Block), ["fn a() {}\nlet b = 1;"]);
    }
    #[test] fn table_is_aligned_with_a_rule_and_bold_header() {
        let m = render("| 名前 | 値 |\n|---|:--:|\n| a | 10 |\n| 長い名前 | **x** |", 80);
        let l: Vec<&str> = m.text.split('\n').collect();
        assert_eq!(l.len(), 4); assert!(l[0].starts_with("名前     │ 値")); assert!(l[1].contains("─┼─")); assert!(!m.text.contains('*'));
        assert_eq!(sw(l[0].split('│').next().unwrap()), sw(l[2].split('│').next().unwrap()));
        assert_eq!(sp(&m, St::Bold), ["名前     │ 値"]);
    }
    #[test] fn wide_table_is_cut_to_the_column() {
        let m = render("| a | b |\n|-|-|\n| 0123456789012345678901234567890123456789 | 0123456789012345678901234567890123456789 |", 40);
        assert!(m.text.split('\n').all(|x| sw(x) <= 40.0), "{}", m.text); assert!(m.text.contains('…'));
    }
    #[test] fn copy_drops_the_table_symbols() {
        let m = render("| 名前 | 値 |\n|---|---|\n| りんご | 10 |", 80);
        assert_eq!(copy_plain(&m.text), "名前\t値\nりんご\t10");
    }
    #[test] fn header_and_separator_alone_stay_literal() { let s = "| a | b |\n|---|---|"; assert_eq!(render(s, 80).text, s); assert!(render(s, 80).spans.is_empty()); }
    #[test] fn wide_runs_are_utf16_ranges() { assert_eq!(wide_ranges("a日本b😀"), vec![(1, 3), (4, 6)]); }
    #[test] fn fence_ranges_hold_the_code_alone() {
        let m = render("before\n```rust\nfn a() {}\nlet b = 1;\n```\nafter", 80);
        assert_eq!(m.fences.len(), 1);
        assert_eq!(utf16(&m.text, m.fences[0].0, m.fences[0].1), "fn a() {}\nlet b = 1;");
    }
    #[test] fn every_closed_fence_has_its_own_range() {
        let m = render("```\na\n```\n\n```sh\nb\nc\n```", 80);
        assert_eq!(m.fences.len(), 2);
        assert_eq!(utf16(&m.text, m.fences[0].0, m.fences[0].1), "a");
        assert_eq!(utf16(&m.text, m.fences[1].0, m.fences[1].1), "b\nc");
        assert_eq!(m.text, "a\n\nb\nc");
    }
    #[test] fn unfinished_fence_has_no_range() {
        assert!(render("```rs\nlet x = 1", 80).fences.is_empty());
        assert!(render("before\n```\n```\nafter", 80).fences.is_empty()); // empty block: nothing to copy
    }
    #[test] fn heading_and_bullets() {
        let m = render("## Title\n- one\n  * two\n+ **three**", 80);
        assert_eq!(m.text, "Title\n• one\n  • two\n• three"); assert_eq!(sp(&m, St::Head), ["Title"]); assert_eq!(sp(&m, St::Bold), ["three"]);
    }
    #[test] fn spans_are_utf16_offsets() { let m = render("😀 **ok**", 80); assert_eq!(m.spans, vec![(3, 5, St::Bold)]); }
}
