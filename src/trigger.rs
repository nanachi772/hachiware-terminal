//! prod98: the chat box's input triggers. `@` = a file under the session folder, `$` = a skill (becomes `/name`),
//! `/` = a custom command or one of four built-ins. Everything here is pure: every scan takes its roots as arguments
//! (tests use temp folders), and a scan runs once when the list opens - typing only filters the cached list.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { File, Skill, Command }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Src { User, Project, Builtin, File }
impl Src { pub fn label(self) -> &'static str { match self { Src::User => "ユーザー", Src::Project => "プロジェクト", Src::Builtin => "組み込み", Src::File => "" } } }

/// One candidate. `name` is what is shown AND inserted (after the trigger character); `key` is its lowercase form for filtering.
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub name: String, pub desc: String, pub src: Src, pub key: String }
impl Item { fn new(name: String, desc: String, src: Src) -> Item { let key = name.to_lowercase(); Item { name, desc, src, key } } }

/// The built-ins that were checked on a real Claude Code stream-json run (2026-12-01). `/clear` and `/model` work when typed
/// by hand but are deliberately NOT candidates (HACHIWARE's own conversation / model display would disagree with them).
pub const BUILTIN: [(&str, &str); 4] = [
    ("compact", "会話を要約して文脈を軽くする"),
    ("context", "いまの文脈の使用量を見る"),
    ("cost", "このセッションの費用を見る"),
    ("usage", "プランの使用量を見る"),
];

/// The user-level root. HACHIWARE_TRIGGER_HOME (tests / e2e only) replaces the real home so no run reads the real ~/.claude.
pub fn home_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("HACHIWARE_TRIGGER_HOME") { return PathBuf::from(h); }
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default()
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2 && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\'')) { v[1..v.len() - 1].to_string() } else { v.to_string() }
}

/// (name, description) from a Markdown file's `---` frontmatter. Handles plain, quoted and block-scalar (`>`, `|`, `>-`) values;
/// a block scalar is joined onto one line. Anything unreadable is None (the caller falls back to the file / folder name).
pub fn parse_front(text: &str) -> (Option<String>, Option<String>) {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(|l| l.trim_end()) != Some("---") { return (None, None); }
    let body: Vec<&str> = lines.take_while(|l| l.trim_end() != "---").collect();
    let (mut name, mut desc) = (None, None);
    let mut i = 0;
    while i < body.len() {
        let l = body[i]; i += 1;
        if l.starts_with(' ') || l.starts_with('\t') { continue; }
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        let val = if v.starts_with('>') || v.starts_with('|') {
            let mut parts: Vec<&str> = Vec::new();
            while i < body.len() && (body[i].starts_with(' ') || body[i].starts_with('\t') || body[i].trim().is_empty()) { if !body[i].trim().is_empty() { parts.push(body[i].trim()); } i += 1; }
            parts.join(" ")
        } else {
            // a plain multi-line scalar continues on the more-indented lines that follow
            let mut s = unquote(v);
            while i < body.len() && (body[i].starts_with(' ') || body[i].starts_with('\t')) && !body[i].trim().is_empty() && !v.is_empty() { s.push(' '); s.push_str(body[i].trim()); i += 1; }
            s
        };
        let val = val.split_whitespace().collect::<Vec<_>>().join(" ");
        match k.trim() { "name" if !val.is_empty() => name = Some(val), "description" if !val.is_empty() => desc = Some(val), _ => {} }
    }
    (name, desc)
}

fn read_head(p: &Path) -> String { // frontmatter + the first lines only: a 5 MB markdown file must not be read to show one description
    use std::io::Read;
    let mut s = Vec::new();
    if let Ok(f) = std::fs::File::open(p) { let _ = f.take(16 * 1024).read_to_end(&mut s); }
    String::from_utf8_lossy(&s).to_string()
}

fn skills_in(dir: &Path, src: Src, out: &mut Vec<Item>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let f = p.join("SKILL.md");
        if !f.is_file() { continue; }
        let dirname = e.file_name().to_string_lossy().to_string();
        let (n, d) = parse_front(&read_head(&f));
        out.push(Item::new(n.filter(|n| !n.contains(char::is_whitespace)).unwrap_or(dirname), d.unwrap_or_default(), src));
    }
}
/// Same name at both levels: ONE entry, the user-level one (Claude Code's own order: "Enterprise over personal, and personal over project").
fn merge(user: Vec<Item>, project: Vec<Item>) -> Vec<Item> {
    let mut all = user;
    for p in project { if !all.iter().any(|u| u.key == p.key) { all.push(p); } }
    all.sort_by(|a, b| a.key.cmp(&b.key));
    all
}
/// `$` candidates: `<home>/.claude/skills/*/SKILL.md` and `<cwd>/.claude/skills/*/SKILL.md`. `/<name>` uses the frontmatter `name`,
/// the folder name when there is none.
pub fn scan_skills(home: &Path, cwd: &Path) -> Vec<Item> {
    let (mut u, mut p) = (Vec::new(), Vec::new());
    skills_in(&home.join(".claude").join("skills"), Src::User, &mut u);
    skills_in(&cwd.join(".claude").join("skills"), Src::Project, &mut p);
    merge(u, p)
}

fn commands_in(root: &Path, dir: &Path, ns: &str, src: Src, out: &mut Vec<Item>, depth: usize) {
    if depth > 4 { return; }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() { let ns2 = if ns.is_empty() { n } else { format!("{ns}:{n}") }; commands_in(root, &p, &ns2, src, out, depth + 1); }
        else if ft.is_file() && n.to_lowercase().ends_with(".md") && n.len() > 3 {
            let stem = &n[..n.len() - 3];
            if stem.contains(char::is_whitespace) { continue; }
            let head = read_head(&p);
            let (_, d) = parse_front(&head);
            // no description in the frontmatter: the first body line, as Claude Code does
            let d = d.unwrap_or_else(|| { let body = head.trim_start_matches('\u{feff}'); let body = if body.starts_with("---") { body.splitn(3, "---").nth(2).unwrap_or("") } else { body }; body.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("").to_string() });
            let name = if ns.is_empty() { stem.to_string() } else { format!("{ns}:{stem}") };
            out.push(Item::new(name, d, src));
        }
    }
    let _ = root;
}
/// `/` candidates: custom commands (`<home>|<cwd>/.claude/commands/**/*.md`, a subfolder is a `folder:` namespace) + the four built-ins.
/// A custom command that shares a built-in's name is hidden behind the built-in (one entry per name).
pub fn scan_commands(home: &Path, cwd: &Path) -> Vec<Item> {
    let (mut u, mut p) = (Vec::new(), Vec::new());
    let (ur, pr) = (home.join(".claude").join("commands"), cwd.join(".claude").join("commands"));
    commands_in(&ur, &ur, "", Src::User, &mut u, 0);
    commands_in(&pr, &pr, "", Src::Project, &mut p, 0);
    let mut all = merge(u, p);
    all.retain(|c| !BUILTIN.iter().any(|(n, _)| *n == c.key));
    for (n, d) in BUILTIN { all.push(Item::new(n.to_string(), d.to_string(), Src::Builtin)); }
    all.sort_by(|a, b| (a.src == Src::Builtin, &a.key).cmp(&(b.src == Src::Builtin, &b.key)));
    all
}

/// Limits of the file walk: a huge folder must never freeze the box.
pub const FILE_CAP: usize = 20_000;
pub const FILE_MS: u64 = 150;
const DEPTH_MAX: usize = 10;
fn skip_dir(n: &str) -> bool { n == ".git" || n == "node_modules" || n.starts_with("target") || n == "__pycache__" || n == ".venv" }
/// `@` candidates: files under `cwd`, shallow first (so a cut-off keeps the near files), relative paths with `/`. `.git`, `node_modules`,
/// `target*` are skipped; a path with a space is skipped (the inserted `@path` is split at spaces). Returns (items, cut off?).
pub fn scan_files(cwd: &Path, cap: usize, ms: u64) -> (Vec<Item>, bool) {
    let t0 = std::time::Instant::now();
    let mut out = Vec::new();
    let mut q = std::collections::VecDeque::new();
    q.push_back((PathBuf::new(), 0usize));
    while let Some((rel, depth)) = q.pop_front() {
        let Ok(rd) = std::fs::read_dir(cwd.join(&rel)) else { continue };
        let mut es: Vec<_> = rd.flatten().collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let n = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() { continue; }
            if ft.is_dir() { if depth < DEPTH_MAX && !skip_dir(&n) { q.push_back((rel.join(&n), depth + 1)); } }
            else if ft.is_file() && !n.contains(char::is_whitespace) {
                let r = rel.join(&n).to_string_lossy().replace('\\', "/");
                if r.contains(char::is_whitespace) { continue; }
                out.push(Item::new(r, String::new(), Src::File));
                if out.len() >= cap { return (out, true); }
            }
        }
        if t0.elapsed().as_millis() as u64 > ms { return (out, true); }
    }
    (out, false)
}

/// Indexes into `items` that match `q` (case-insensitive), best first: the file/command name starting with q, the whole path starting
/// with q, the name containing q, the path containing q, then (skills / commands) the description containing q. At most `max`.
pub fn filter(items: &[Item], q: &str, max: usize) -> Vec<usize> {
    if q.is_empty() { return (0..items.len().min(max)).collect(); }
    let q = q.to_lowercase();
    let mut hits: Vec<(u8, usize, usize)> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let base = it.key.rsplit('/').next().unwrap_or(&it.key);
        let s = if base.starts_with(&q) { 0 } else if it.key.starts_with(&q) { 1 } else if base.contains(&q) { 2 } else if it.key.contains(&q) { 3 }
            else if !it.desc.is_empty() && it.desc.to_lowercase().contains(&q) { 4 } else { continue };
        hits.push((s, it.key.len(), i));
    }
    hits.sort();
    hits.into_iter().take(max).map(|h| h.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("hachiware-trigger-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    fn put(p: &Path, body: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, body).unwrap(); }

    #[test] fn frontmatter_plain_quoted_and_block_scalars() {
        assert_eq!(parse_front("---\nname: abc\ndescription: \"quoted: text\"\n---\nbody"), (Some("abc".into()), Some("quoted: text".into())));
        assert_eq!(parse_front("---\nname: x\ndescription: >\n  first line\n  second line\nother: 1\n---\n").1, Some("first line second line".into()));
        assert_eq!(parse_front("---\ndescription: |-\n  a\n\n  b\nname: n\n---\n"), (Some("n".into()), Some("a b".into())));
        assert_eq!(parse_front("---\ndescription: 'it''s'\n---\n").1, Some("it''s".into()), "single-quoted stays simple: only the outer quotes go");
        assert_eq!(parse_front("---\ndescription: long text that\n  continues here\n---\n").1, Some("long text that continues here".into()));
        assert_eq!(parse_front("no front matter"), (None, None));
        assert_eq!(parse_front("\u{feff}---\nname: bom\n---\n").0, Some("bom".into()));
    }
    #[test] fn skills_two_levels_one_entry_per_name_user_wins() {
        let (h, c) = (tmp("sk-h"), tmp("sk-c"));
        put(&h.join(".claude/skills/review/SKILL.md"), "---\nname: review\ndescription: user review\n---\n");
        put(&h.join(".claude/skills/folder-only/SKILL.md"), "---\ndescription: no name field\n---\n");
        put(&c.join(".claude/skills/review/SKILL.md"), "---\nname: review\ndescription: project review\n---\n");
        put(&c.join(".claude/skills/deploy/SKILL.md"), "---\nname: deploy\ndescription: ship it\n---\n");
        put(&c.join(".claude/skills/notaskill/readme.md"), "x");
        let s = scan_skills(&h, &c);
        let names: Vec<_> = s.iter().map(|i| (i.name.as_str(), i.src, i.desc.as_str())).collect();
        assert_eq!(names, vec![("deploy", Src::Project, "ship it"), ("folder-only", Src::User, "no name field"), ("review", Src::User, "user review")], "same name -> ONE entry (user wins); no name -> folder name; a folder without SKILL.md is not a skill");
    }
    #[test] fn commands_namespaces_builtins_and_hidden_clear_model() {
        let (h, c) = (tmp("cm-h"), tmp("cm-c"));
        put(&h.join(".claude/commands/mine.md"), "---\ndescription: my command\n---\nbody");
        put(&c.join(".claude/commands/frontend/test.md"), "# Run the tests\nmore");
        put(&c.join(".claude/commands/mine.md"), "project copy");
        put(&c.join(".claude/commands/compact.md"), "shadow of a built-in");
        let s = scan_commands(&h, &c);
        let names: Vec<_> = s.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["frontend:test", "mine", "compact", "context", "cost", "usage"], "custom first (subfolder = folder: namespace), then the 4 built-ins");
        assert!(!names.contains(&"clear") && !names.contains(&"model"), "/clear and /model are never candidates");
        assert_eq!(s.iter().find(|i| i.name == "mine").unwrap().src, Src::User);
        assert_eq!(s.iter().find(|i| i.name == "frontend:test").unwrap().desc, "Run the tests", "no frontmatter description: the first body line");
        assert_eq!(s.iter().find(|i| i.name == "compact").unwrap().src, Src::Builtin);
        assert_eq!(scan_commands(&tmp("cm-e1"), &tmp("cm-e2")).len(), 4, "empty folders: just the built-ins");
    }
    #[test] fn files_relative_paths_skips_and_cap() {
        let c = tmp("fl");
        put(&c.join("a.txt"), ""); put(&c.join("src/b.rs"), ""); put(&c.join("src/deep/c.rs"), ""); put(&c.join(".git/x"), ""); put(&c.join("node_modules/y.js"), "");
        put(&c.join("target-dev80/z"), ""); put(&c.join("my file.txt"), "");
        let (f, cut) = scan_files(&c, 100, 1000);
        let n: Vec<_> = f.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(n, vec!["a.txt", "src/b.rs", "src/deep/c.rs"], "shallow first, '/' separators, .git / node_modules / target* / names with a space skipped");
        assert!(!cut);
        let (f2, cut2) = scan_files(&c, 2, 1000);
        assert!(cut2 && f2.len() == 2 && f2[0].name == "a.txt", "the cap keeps the NEAR files and reports the cut");
    }
    #[test] fn filter_ranks_and_limits() {
        let it: Vec<Item> = ["src/main.rs", "docs/main-guide.md", "domain.rs", "src/lib.rs"].iter().map(|n| Item::new(n.to_string(), String::new(), Src::File)).collect();
        let r = filter(&it, "MAIN", 10);
        assert_eq!(r.iter().map(|&i| it[i].name.as_str()).collect::<Vec<_>>(), vec!["src/main.rs", "docs/main-guide.md", "domain.rs"], "basename prefix wins, case-insensitive; then the contains-match");
        assert_eq!(filter(&it, "", 2), vec![0, 1]);
        assert_eq!(filter(&it, "src/", 10).len(), 2);
        assert!(filter(&it, "zzz", 10).is_empty());
    }
}
