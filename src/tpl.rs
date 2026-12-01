//! 3.18: command templates with fill-in fields. Body syntax: `{{name}}`, `{{name=default}}`, built-in defaults `{{now}}` (date+time) and `{{date}}`.
//! Stored by the host in cmd_templates.json (separate from the 3.7 launch templates in config.json).
use serde_json::{json, Value};
use std::path::Path;

/// Distinct fields in order of first appearance: (name, default). `now`/`date` are built-ins, not fields.
pub fn fields(body: &str) -> Vec<(String, Option<String>)> {
    let mut v: Vec<(String, Option<String>)> = vec![];
    for (n, d) in parse(body) { if !is_builtin(&n) && !v.iter().any(|(x, _)| *x == n) { v.push((n, d)); } }
    v
}
fn is_builtin(n: &str) -> bool { n == "now" || n == "date" }
fn parse(body: &str) -> Vec<(String, Option<String>)> {
    let mut out = vec![]; let mut rest = body;
    while let Some(a) = rest.find("{{") {
        let Some(b) = rest[a + 2..].find("}}") else { break };
        let inner = &rest[a + 2..a + 2 + b]; rest = &rest[a + 2 + b + 2..];
        let (n, d) = inner.split_once('=').map(|(n, d)| (n.trim(), Some(d.to_string()))).unwrap_or((inner.trim(), None));
        if !n.is_empty() { out.push((n.to_string(), d)); }
    }
    out
}
/// `k=v`, `k="a b"` and bare words (bare words fill the still-unnamed fields in order).
pub fn parse_args(a: &str) -> (Vec<(String, String)>, Vec<String>) {
    let (mut named, mut bare) = (vec![], vec![]);
    let cs: Vec<char> = a.chars().collect(); let mut i = 0;
    while i < cs.len() {
        while i < cs.len() && cs[i].is_whitespace() { i += 1 }
        if i >= cs.len() { break }
        let mut tok = String::new(); let mut q = false; let mut key: Option<String> = None;
        while i < cs.len() && (q || !cs[i].is_whitespace()) {
            if cs[i] == '"' { q = !q } else if cs[i] == '=' && key.is_none() && !q { key = Some(std::mem::take(&mut tok)) } else { tok.push(cs[i]) }
            i += 1;
        }
        match key { Some(k) if !k.is_empty() => named.push((k, tok)), Some(_) => bare.push(format!("={tok}")), None => bare.push(tok) }
    }
    (named, bare)
}
/// Fill the body. Unfilled fields use their default; a field with neither stays as `{{name}}` so the user sees what is left to fill.
pub fn expand(body: &str, args: &str, now: &str) -> String {
    let (named, bare) = parse_args(args);
    let fl = fields(body); let mut vals: Vec<(String, String)> = named;
    let mut bi = bare.into_iter();
    for (n, _) in &fl { if !vals.iter().any(|(k, _)| k == n) { if let Some(b) = bi.next() { vals.push((n.clone(), b)); } } }
    let mut out = String::new(); let mut rest = body;
    while let Some(a) = rest.find("{{") {
        let Some(b) = rest[a + 2..].find("}}") else { break };
        out.push_str(&rest[..a]);
        let inner = &rest[a + 2..a + 2 + b]; rest = &rest[a + 2 + b + 2..];
        let (n, d) = inner.split_once('=').map(|(n, d)| (n.trim(), Some(d))).unwrap_or((inner.trim(), None));
        match n {
            "now" => out.push_str(now),
            "date" => out.push_str(now.split(' ').next().unwrap_or(now)),
            _ => match vals.iter().find(|(k, _)| k == n) {
                Some((_, v)) => out.push_str(v),
                None => match d { Some(d) => out.push_str(d), None => { out.push_str("{{"); out.push_str(n); out.push_str("}}") } },
            },
        }
    }
    out.push_str(rest); out
}

fn path(dir: &Path) -> std::path::PathBuf { dir.join("cmd_templates.json") }
pub fn load(dir: &Path) -> Vec<(String, String)> {
    let v: Value = std::fs::read_to_string(path(dir)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    v.as_array().into_iter().flatten().filter_map(|t| Some((t["name"].as_str()?.to_string(), t["body"].as_str()?.to_string()))).collect()
}
fn store(dir: &Path, v: &[(String, String)]) -> Result<(), String> {
    let j: Vec<Value> = v.iter().map(|(n, b)| json!({"name": n, "body": b})).collect();
    let tmp = path(dir).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&j).unwrap()).and_then(|_| std::fs::rename(&tmp, path(dir))).map_err(|e| e.to_string())
}
pub fn save(dir: &Path, name: &str, body: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().any(char::is_whitespace) { return Err("テンプレート名は空白なしで指定してください".into()); }
    if body.trim().is_empty() { return Err("本文が空です".into()); }
    let mut v = load(dir); v.retain(|(n, _)| n != name); v.push((name.to_string(), body.to_string())); store(dir, &v)
}
pub fn delete(dir: &Path, name: &str) -> Result<bool, String> {
    let mut v = load(dir); let n = v.len(); v.retain(|(x, _)| x != name);
    if v.len() == n { return Ok(false) }
    store(dir, &v).map(|_| true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn expand_defaults_builtins_and_unfilled() {
        let b = "git commit -m \"{{msg}}\" # {{now}} {{branch=main}} {{msg}}";
        assert_eq!(fields(b), vec![("msg".to_string(), None), ("branch".to_string(), Some("main".to_string()))]);
        assert_eq!(expand(b, "", "2026-11-26 21:00:00"), "git commit -m \"{{msg}}\" # 2026-11-26 21:00:00 main {{msg}}");
        assert_eq!(expand(b, "msg=\"fix a bug\" branch=dev", "N"), "git commit -m \"fix a bug\" # N dev fix a bug");
        assert_eq!(expand(b, "初回 dev", "N"), "git commit -m \"初回\" # N dev 初回"); // bare words fill the fields in order
        assert_eq!(expand("echo {{date}} {{x", "", "2026-11-26 21:00:00"), "echo 2026-11-26 {{x");
    }
    #[test] fn store_roundtrip() {
        let d = std::env::temp_dir().join(format!("hachiware-tpl-test-{}", std::process::id())); let _ = std::fs::create_dir_all(&d); let _ = std::fs::remove_file(d.join("cmd_templates.json"));
        save(&d, "deploy", "ssh {{host=h1}}").unwrap(); save(&d, "deploy", "ssh -v {{host}}").unwrap(); save(&d, "ls", "ls {{dir=.}}").unwrap();
        assert_eq!(load(&d), vec![("deploy".into(), "ssh -v {{host}}".into()), ("ls".into(), "ls {{dir=.}}".into())]);
        assert!(save(&d, "a b", "x").is_err()); assert!(save(&d, "n", " ").is_err());
        assert_eq!(delete(&d, "ls"), Ok(true)); assert_eq!(delete(&d, "ls"), Ok(false)); assert_eq!(load(&d).len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
