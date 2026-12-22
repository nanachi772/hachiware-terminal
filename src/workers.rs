//! prod138: 子ワーカー - which AI CLIs this PC has, as the USER defined them (config.json `workers`), plus a background detection
//! that only feeds the settings screen's lamps and warnings. The definition is the truth: detection never adds or removes a worker.
//! config.json shape (all keys optional): {"workers": {"enabled": ["claude","opencode"], "models": {"opencode": "provider/model"}, "policy": "free text"}}
//! Absent = Claude only, every CLI's own default model, no routing policy.
use crate::agents::{Agent, AGY_ENV, CODEX_ENV};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const ALL: [Agent; 4] = [Agent::Claude, Agent::OpenCode, Agent::Codex, Agent::Antigravity];
pub const MAX_POLICY: usize = 400;

/// The defined workers in canonical order. Never empty (a config that names none, or only junk, is Claude only).
pub fn enabled(cfg: &Value) -> Vec<Agent> {
    let names: Vec<&str> = cfg["workers"]["enabled"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let v: Vec<Agent> = ALL.iter().copied().filter(|a| names.contains(&a.name())).collect();
    if v.is_empty() { vec![Agent::Claude] } else { v }
}
pub fn is_enabled(cfg: &Value, a: Agent) -> bool { enabled(cfg).contains(&a) }
/// The model the user pinned for a CLI worker; "" = follow the CLI's own setting (the default). Claude's model is picked per session, not here.
pub fn model_for(cfg: &Value, a: Agent) -> String { if a == Agent::Claude { return String::new(); } cfg["workers"]["models"][a.name()].as_str().unwrap_or("").trim().to_string() }
pub fn policy(cfg: &Value) -> String { cfg["workers"]["policy"].as_str().unwrap_or("").trim().to_string() }
pub fn label(a: Agent) -> &'static str { match a { Agent::Claude => "Claude", Agent::OpenCode => "OpenCode", Agent::Codex => "Codex", Agent::Antigravity => "Antigravity" } }
/// A model id is one token of ordinary characters (`provider/model#variant`); anything else never reaches a command line.
pub fn model_ok(m: &str) -> bool { m.len() <= 120 && m.chars().all(|c| c.is_ascii_alphanumeric() || "/._:#@+-".contains(c)) }

fn claude_bin() -> String { std::env::var("HACHIWARE_CLAUDE_DETECT").unwrap_or_else(|_| "claude".into()) }
fn bin_of(a: Agent) -> String {
    match a {
        Agent::Claude => claude_bin(),
        Agent::OpenCode => std::env::var("HACHIWARE_OPENCODE").unwrap_or_else(|_| "opencode.cmd".into()),
        Agent::Codex => std::env::var(CODEX_ENV).unwrap_or_else(|_| "codex.cmd".into()),
        Agent::Antigravity => std::env::var(AGY_ENV).ok().or_else(|| std::env::var("LOCALAPPDATA").ok().map(|d| format!("{d}\\agy\\bin\\agy.exe")).filter(|p| std::path::Path::new(p).exists())).unwrap_or_else(|| "agy.exe".into()),
    }
}
/// stdout of `bin args` within `limit`, or Err("none") when the program does not exist / "timeout" / "failed". Never blocks the caller past `limit`.
fn run_limited(bin: &str, args: &[&str], limit: Duration) -> Result<String, &'static str> {
    use std::os::windows::process::CommandExt;
    use std::io::Read;
    let mut c = Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn().map_err(|_| "none")?;
    let mut so = c.stdout.take().ok_or("failed")?;
    let rd = std::thread::spawn(move || { let mut s = String::new(); let _ = so.read_to_string(&mut s); s });
    let t0 = Instant::now();
    loop {
        match c.try_wait() { Ok(Some(st)) => { let s = rd.join().unwrap_or_default(); return if st.success() { Ok(s) } else { Err("failed") }; }
            Ok(None) => { if t0.elapsed() > limit { let _ = c.kill(); let _ = c.wait(); return Err("timeout"); } std::thread::sleep(Duration::from_millis(40)); }
            Err(_) => return Err("failed") }
    }
}
/// Pure: `opencode models` prints one `provider/model` per line.
pub fn parse_models(out: &str) -> Vec<String> { out.lines().map(|l| l.trim()).filter(|l| !l.is_empty() && model_ok(l)).take(300).map(String::from).collect() }

/// prod141: `agy models` prints `id label` per line (signed out: an error on stderr, exit 1). Only an id-shaped first word counts, so headings,
/// notices and URLs never become a model. Every id is kept as it is - it is what `--model` gets.
pub fn parse_agy_models(out: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for id in out.lines().filter_map(|l| l.split_whitespace().next()) {
        let shaped = id.starts_with(|c: char| c.is_ascii_lowercase()) && id.contains('-') && !id.ends_with(['.', '-']) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c));
        if shaped && model_ok(id) && v.len() < 300 && !v.iter().any(|x| x == id) { v.push(id.to_string()); }
    }
    v
}
/// The depth suffixes of an agy model id; level 0 = no suffix, 1.. = AGY_LEVELS[level - 1].
pub const AGY_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// (base, level) of an id - for grouping on screen only; a launch always uses the whole id.
pub fn agy_split(id: &str) -> (&str, usize) {
    if let Some((b, s)) = id.rsplit_once('-') { if let Some(i) = AGY_LEVELS.iter().position(|l| *l == s) { return (b, i + 1); } }
    (id, 0)
}
pub fn agy_bases(ids: &[String]) -> Vec<&str> { let mut v: Vec<&str> = vec![]; for id in ids { let b = agy_split(id).0; if !v.contains(&b) { v.push(b); } } v }
/// The listed id for this model at this depth, if the list has that combination.
pub fn agy_at<'a>(ids: &'a [String], base: &str, level: usize) -> Option<&'a str> { ids.iter().find(|i| agy_split(i) == (base, level)).map(|s| s.as_str()) }
/// What choosing a model selects: the depth already chosen if it has it, else no suffix, else medium, else its first one.
pub fn agy_choose<'a>(ids: &'a [String], base: &str, level: usize) -> Option<&'a str> {
    [level, 0, 2].into_iter().chain(1..=AGY_LEVELS.len()).find_map(|l| agy_at(ids, base, l))
}

/// What this PC has right now: per agent {found, models}. Slow (spawns each CLI) - the host runs it on a thread and caches the result.
pub fn detect_all() -> Value {
    let mut o = serde_json::Map::new();
    for a in ALL {
        let bin = bin_of(a);
        let (found, models) = if a == Agent::OpenCode { // `models` doubles as the presence check and the pick list
            match run_limited(&bin, &["models"], Duration::from_secs(25)) { Ok(s) => (true, parse_models(&s)), Err("none") => (false, vec![]), Err(_) => (true, vec![]) }
        } else if a == Agent::Antigravity { // prod141: signed out / failed / slow = installed, no list
            match run_limited(&bin, &["models"], Duration::from_secs(10)) { Ok(s) => (true, parse_agy_models(&s)), Err("none") => (false, vec![]), Err(_) => (true, vec![]) }
        } else { match run_limited(&bin, &["--version"], Duration::from_secs(10)) { Err("none") => (false, vec![]), _ => (true, vec![]) } };
        o.insert(a.name().into(), json!({"found": found, "models": models}));
    }
    Value::Object(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn undefined_means_claude_only_and_junk_is_ignored() {
        assert_eq!(enabled(&json!({})), [Agent::Claude]);
        assert_eq!(enabled(&json!({"workers":{"enabled":[]}})), [Agent::Claude]);
        assert_eq!(enabled(&json!({"workers":{"enabled":["gpt", 5]}})), [Agent::Claude]);
        assert_eq!(enabled(&json!({"workers":{"enabled":["codex","claude","opencode","opencode"]}})), [Agent::Claude, Agent::OpenCode, Agent::Codex]);
        assert!(!is_enabled(&json!({}), Agent::OpenCode) && is_enabled(&json!({"workers":{"enabled":["opencode"]}}), Agent::OpenCode));
    }
    #[test]
    fn model_defaults_to_the_cli_setting() {
        assert_eq!(model_for(&json!({}), Agent::OpenCode), "");
        assert_eq!(model_for(&json!({"workers":{"models":{"opencode":" opencode/x "}}}), Agent::OpenCode), "opencode/x");
        assert_eq!(model_for(&json!({"workers":{"models":{"claude":"opus"}}}), Agent::Claude), "");
        assert!(model_ok("opencode/deepseek-v4.1-flash-free#hi") && !model_ok("a b") && !model_ok("x;y") && !model_ok(&"a".repeat(121)));
        assert_eq!(parse_models("opencode/a\n\n bad one \nopencode/b\r\n"), ["opencode/a", "opencode/b"]);
    }
    #[test]
    fn agy_list_and_combinations() { // prod141
        let ids = parse_agy_models("Fetching available models...\nAvailable models:\n\ngemini-4-neon-high Gemini 4 Neon (High)\r\ngemini-4-neon-xhigh  Neon XHigh\ngemini-4-carbon-medium Carbon\ngemini-pro-orchestrator Orchestrator\ngemini-pro-orchestrator-neon Orchestrator Neon\nfoo-x plain\nfoo-x-high deep\nhttps://example.com/sign-in\n{\"a-b\":1}\ngemini-4-neon-high again\n");
        assert_eq!(ids, ["gemini-4-neon-high", "gemini-4-neon-xhigh", "gemini-4-carbon-medium", "gemini-pro-orchestrator", "gemini-pro-orchestrator-neon", "foo-x", "foo-x-high"]);
        assert!(parse_agy_models("Error: Please sign in to view available models. Launch the CLI without arguments to sign in.\n").is_empty());
        for id in &ids { let (b, l) = agy_split(id); assert!(agy_bases(&ids).contains(&b)); assert_eq!(agy_at(&ids, b, l), Some(id.as_str()), "every listed id is one (model, depth) on screen"); }
        assert_eq!(agy_choose(&ids, "gemini-4-neon", 0), Some("gemini-4-neon-high"));
        assert_eq!(agy_choose(&ids, "gemini-4-neon", 4), Some("gemini-4-neon-xhigh"));
        assert_eq!((agy_choose(&ids, "foo-x", 0), agy_choose(&ids, "foo-x", 3), agy_choose(&ids, "gemini-4-carbon", 3)), (Some("foo-x"), Some("foo-x-high"), Some("gemini-4-carbon-medium")));
    }
    #[test]
    fn a_missing_program_is_reported_not_hidden() {
        assert_eq!(run_limited("hachiware-no-such-cli.exe", &[], Duration::from_secs(1)), Err("none"));
    }
}

/// prod139: a template's `args` as one editable line and back. A word with a space / quote / backslash is wrapped in "..." (inner " and \ get a backslash),
/// so `--append-system-prompt "a b"` survives a round trip. Plain splitting on spaces would cut it into two args.
pub fn args_join(args: &[String]) -> String {
    args.iter().map(|a| if a.is_empty() || a.chars().any(|c| c.is_whitespace() || c == '"' || c == '\\') { format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\"")) } else { a.clone() }).collect::<Vec<_>>().join(" ")
}
pub fn args_split(s: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut inq, mut any) = (vec![], String::new(), false, false);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' if inq => match it.next() { Some(n @ ('"' | '\\')) => cur.push(n), Some(n) => { cur.push('\\'); cur.push(n); } None => return Err("引用符の中が \\ で終わっています".into()) },
            '"' => { inq = !inq; any = true; }
            c if c.is_whitespace() && !inq => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)); any = false; } }
            c => cur.push(c),
        }
    }
    if inq { return Err("引用符 \" が閉じていません".into()); }
    if any || !cur.is_empty() { out.push(cur); }
    Ok(out)
}
#[cfg(test)]
mod args_tests {
    use super::*;
    #[test] fn args_round_trip() {
        let a: Vec<String> = ["--model", "sonnet", "--append-system-prompt", "a b \"c\" \\d", "", "x"].iter().map(|s| s.to_string()).collect();
        assert_eq!(args_split(&args_join(&a)).unwrap(), a);
        assert_eq!(args_split("  --a   \"b c\"  ").unwrap(), vec!["--a", "b c"]);
        assert_eq!(args_split("").unwrap(), Vec::<String>::new());
        assert!(args_split("--a \"b").is_err());
    }
}
