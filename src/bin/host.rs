//! hachiware-host: resident process. Owns the Claude Code (stream-json) child processes and the ConPTY terminals,
//! so closing the UI does not stop them. Clients talk JSON lines over a local named pipe (see proto.rs).
//! No network access, no telemetry; nothing is read from other tools' auth files.
#![windows_subsystem = "windows"] // prod28: the resident host has no console window of its own (its children are made with CREATE_NO_WINDOW or ConPTY)
use hachiware::archive;
use hachiware::blocks::Blocks;
use hachiware::proto::{self, b64dec, b64enc};
use hachiware::pty::{powershell_cmd, Pty};
use hachiware::restore;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

/// 3.14: per-session conversation summary cache: sid -> (history length it was made from, text); and the sessions being summarized now.
static SUMMARIES: Mutex<BTreeMap<u32, (usize, String)>> = Mutex::new(BTreeMap::new());
static SUM_BUSY: Mutex<Vec<u32>> = Mutex::new(Vec::new());

const NO_WINDOW: u32 = 0x0800_0000;
const TERM_BUF_CAP: usize = 1 << 20;

struct Session {
    id: u32, name: String, cwd: String, template: String, state: &'static str, // running | waiting | done
    branch: String, history: Vec<String>, stdin: Option<ChildStdin>, child: Option<Child>, terms: Vec<u32>, pending: Vec<(String, Value, Value)>, note: String, perm_mode: String,
    // prod20 #5: model / effort this session is meant to run with (explicit pick > template args > config default); run_* = what the live child was started with (a pick made later takes effect at the next start / resume)
    model: String, effort: String, run_model: String, run_effort: String,
    // prod27: run_perm = the permission mode the live child was started with (a perm_mode / cwd pick made later takes effect at the next start / resume, like model / effort)
    run_perm: String, run_cwd: String,
    // 3.15: instructions typed while the agent is answering; sent in order when the answer ends. In memory only (see report-prod12).
    queue: Vec<String>,
    // 3.9/3.10: unread = sequence number of the newest unseen notification (0 = none), last_note = its text, ports = TCP ports listening in this session's process tree. Memory only.
    unread: u64, last_note: String, ports: Vec<u16>,
    // 3.19: dev-server URLs seen in this session's terminal output, as (terminal id, url). Memory only.
    dev_urls: Vec<(u32, String)>,
    // 3.3 title / 3.4 archive bookkeeping
    named: bool, title_src: &'static str, started: u64, started_iso: String, first_prompt: String, claude_sid: String, turns: u32, archived: bool,
    // prod78: the one-press アーカイブ on a live session: end it, and take it off the list as soon as its archive record is written
    drop_after: bool,
    // prod25 R10: which child run this entry belongs to; a reader thread of an older run must not touch a resumed entry
    run_gen: u64,
}
static RUN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
struct TermS { id: u32, sid: u32, pty: Arc<Pty>, buf: Vec<u8>, cols: u16, rows: u16, blocks: Blocks, log: Option<hachiware::termlog::TermLog> } // gone as soon as the shell ends or the user closes it
struct State {
    sessions: BTreeMap<u32, Session>, terms: BTreeMap<u32, TermS>, subs: Vec<Sender<String>>,
    next: u32, awake: bool, advisor_supported: Option<bool>, quit: bool, usage: Value,
}
type Shared = Arc<Mutex<State>>;
static JOB: std::sync::LazyLock<proto::AgentJob> = std::sync::LazyLock::new(proto::AgentJob::new);

/// prod20 #5: the picks the UI offers. Template args may carry any id; only a request is held to this list.
const MODELS: [&str; 3] = ["sonnet", "opus", "haiku"];
const EFFORTS: [&str; 3] = ["low", "medium", "high"];
fn valid_pick(flag: &str, v: &str) -> bool { if flag == "--model" { MODELS.contains(&v) } else { EFFORTS.contains(&v) } }
/// request field "model" / "effort": Ok(None) when absent, Err when not in the offered list
fn pick(req: &Value, k: &str) -> Result<Option<String>, String> {
    let Some(v) = req[k].as_str() else { return Ok(None) };
    if valid_pick(if k == "model" { "--model" } else { "--effort" }, v) { Ok(Some(v.to_string())) } else { Err(format!("invalid {k}: {v}")) }
}
fn arg_val(args: &[String], flag: &str) -> Option<String> { args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned() }
fn strip_flag(args: &mut Vec<String>, flag: &str) { while let Some(i) = args.iter().position(|a| a == flag) { args.remove(i); if i < args.len() { args.remove(i); } } }
fn cfg_path() -> std::path::PathBuf { proto::data_dir().join("config.json") }
fn default_config() -> Value {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
    json!({
        "default_cwd": home,
        "default_permission_mode": "default", // default (confirm every time) | acceptEdits | bypassPermissions; templates may override
        "theme": "dot", "theme_v": 2, // dot (default, white dotted outlines) | hachiware (monochrome) | gilt | classic | a | b | c (UI also cycles with Ctrl+Shift+T)
        // Fable is deliberately not a candidate (outside the Pro quota, billed separately).
        "summary_source": "claude", // who writes titles and hover summaries: claude (default; uses the Pro quota) | local (title_llm below)
        "title_llm": {"url": "http://127.0.0.1:8080", "model": ""}, // local OpenAI-compatible server; loopback only
        "templates": [
            {"name": "標準", "command": "claude", "args": ["--model", "sonnet"], "advisor": "opus"},
            {"name": "編集は自動", "command": "claude", "args": ["--model", "sonnet"], "advisor": "opus", "permission_mode": "acceptEdits"},
            {"name": "全部自動 ⚠", "command": "claude", "args": ["--model", "sonnet"], "advisor": "opus", "permission_mode": "bypassPermissions"},
            {"name": "慎重 (effort medium)", "command": "claude", "args": ["--model", "sonnet", "--effort", "medium"], "advisor": "opus"}
        ]
    })
}
fn load_cfg() -> Value {
    std::fs::read_to_string(cfg_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(default_config)
}
fn save_cfg(v: &Value) { let _ = std::fs::write(cfg_path(), serde_json::to_string_pretty(v).unwrap()); }

fn broadcast(st: &mut State, line: String) { st.subs.retain(|s| s.send(line.clone()).is_ok()); }
fn session_info(s: &Session) -> Value {
    json!({"ev":"session","id":s.id,"name":s.name,"cwd":s.cwd,"branch":s.branch,"state":s.state,"template":s.template,"terms":s.terms,"pending":s.pending.len(),"note":s.note,"title_src":s.title_src,"perm_mode":s.perm_mode,"model":s.model,"effort":s.effort,"run_model":s.run_model,"run_effort":s.run_effort,"run_perm":s.run_perm,"run_cwd":s.run_cwd,"resumable":resumable(s),"forkable":forkable(s),"queue":s.queue,"unread":s.unread,"last_note":s.last_note,"turns":s.turns,"started":s.started,"ports":s.ports,"dev_urls":s.dev_urls.iter().map(|(_, u)| u.as_str()).collect::<Vec<_>>()})
}
/// 3.11: a finished session whose Claude Code session id is known can be continued with --resume.
/// 3.15: the agent is mid-answer (running) or blocked on a permission prompt: a new instruction must wait its turn.
fn busy(s: &Session) -> bool { s.state == "running" || !s.pending.is_empty() }
/// prod78: a fork only needs the Claude Code session id - the source may be running (it is not touched; the fork starts from its last completed turn).
fn forkable(s: &Session) -> bool { !s.claude_sid.is_empty() }
fn resumable(s: &Session) -> bool { s.state == "done" && s.child.is_none() && !s.claude_sid.is_empty() }

static PERSIST_LOCK: Mutex<()> = Mutex::new(());
/// 3.11: write the session list to sessions.json (only sessions that have a Claude Code session id are restorable).
/// The record is built under the state lock, the file is written after it is released.
fn persist(sh: &Shared) {
    let recs: Vec<Value> = { let st = sh.lock().unwrap();
        let mut v: Vec<&Session> = st.sessions.values().filter(|s| !s.claude_sid.is_empty()).collect();
        let skip = v.len().saturating_sub(restore::MAX_SESSIONS); v.drain(..skip);
        v.iter().map(|s| json!({"id":s.id,"name":s.name,"cwd":s.cwd,"template":s.template,"perm_mode":s.perm_mode,"model":s.model,"effort":s.effort,"claude_sid":s.claude_sid,"named":s.named,"title_src":s.title_src,
            "started":s.started,"started_iso":s.started_iso,"first_prompt":s.first_prompt,"turns":s.turns,"archived":s.archived,"branch":s.branch})).collect() };
    let recs: Vec<Value> = recs.iter().map(hachiware::mask::mask_value).collect(); // 3.16: sessions.json holds the first instruction too
    let _g = PERSIST_LOCK.lock().unwrap();
    restore::save_records(&proto::data_dir(), &recs);
}
fn static_src(s: &str) -> &'static str { match s { "manual" => "manual", "fallback" => "fallback", "llm" => "llm", _ => "folder" } }

/// 3.11: bring the previous list back at host start. Every restored session is "done" (its Claude Code child is gone) and resumable.
fn restore_sessions(sh: &Shared) {
    let dir = proto::data_dir();
    let mut st = sh.lock().unwrap();
    let mut late_archive = vec![];
    for r in restore::load_records(&dir) {
        let (Some(id), Some(csid)) = (r["id"].as_u64().map(|x| x as u32), r["claude_sid"].as_str().filter(|x| !x.is_empty())) else { continue };
        let js = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let history = restore::load_history(&dir, id);
        let s = Session { id, name: js("name"), cwd: js("cwd"), template: js("template"), state: "done", branch: js("branch"), history, stdin: None, child: None, terms: vec![], pending: vec![], queue: vec![], unread: 0, last_note: String::new(), ports: vec![], dev_urls: vec![],
            note: "前回のセッションです。「↻」で続きから再開できます".into(), perm_mode: js("perm_mode"), model: js("model"), effort: js("effort"), run_model: String::new(), run_effort: String::new(), run_perm: String::new(), run_cwd: String::new(), named: r["named"].as_bool().unwrap_or(false), title_src: static_src(r["title_src"].as_str().unwrap_or("")),
            started: r["started"].as_u64().unwrap_or(0), started_iso: js("started_iso"), first_prompt: js("first_prompt"), claude_sid: csid.to_string(), turns: r["turns"].as_u64().unwrap_or(0) as u32, archived: r["archived"].as_bool().unwrap_or(false), drop_after: false, run_gen: 0 };
        st.next = st.next.max(id + 1);
        if !s.archived { late_archive.push(id); } // the host died before the 3.4 archive write: do it now
        st.sessions.insert(id, s);
    }
    for id in late_archive { if let Some(s) = st.sessions.get_mut(&id) { s.archived = true; archive_session(s); } }
    drop(st);
    persist(sh);
}

/// 3.9: a notification (done / waiting for approval / usage-limit stop) marks the session unread until the UI reports it seen.
fn notify(s: &mut Session, note: String) { static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1); s.unread = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed); s.last_note = note; }
fn jtext(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_default() }
fn short(t: &str) -> String { t.lines().next().unwrap_or("").chars().take(40).collect() }

fn push_session(st: &mut State, id: u32) { if let Some(s) = st.sessions.get(&id) { let l = session_info(s).to_string(); broadcast(st, l); } }

fn git_branch(cwd: &str) -> String {
    Command::new("git").args(["-C", cwd, "rev-parse", "--abbrev-ref", "HEAD"]).stdin(Stdio::null()).stderr(Stdio::null())
        .creation_flags(NO_WINDOW).output().ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// 3.10: session id -> sorted TCP ports in LISTENING state owned by any process below the given roots (parent links from a ToolHelp snapshot).
fn listening_ports(roots: &[(u32, Vec<u32>)]) -> Vec<(u32, Vec<u16>)> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
    unsafe { if let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(h, &mut e).is_ok();
        while ok { parent.insert(e.th32ProcessID, e.th32ParentProcessID); ok = Process32NextW(h, &mut e).is_ok(); }
        let _ = windows::Win32::Foundation::CloseHandle(h);
    } }
    let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut listen: Vec<(u32, u16)> = Vec::new(); // (pid, port)
    for l in out.lines() { let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 5 && f[0] == "TCP" && f[3] == "LISTENING" { if let (Some(p), Ok(pid)) = (f[1].rsplit(':').next().and_then(|p| p.parse::<u16>().ok()), f[4].parse::<u32>()) { listen.push((pid, p)); } } }
    // netstat -p TCP lists IPv4 only on some builds; -p TCPv6 adds the rest
    let out6 = Command::new("netstat").args(["-ano", "-p", "TCPv6"]).stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    for l in out6.lines() { let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() >= 5 && f[0] == "TCP" && f[3] == "LISTENING" { if let (Some(p), Ok(pid)) = (f[1].rsplit(':').next().and_then(|p| p.parse::<u16>().ok()), f[4].parse::<u32>()) { listen.push((pid, p)); } } }
    roots.iter().map(|(sid, rs)| {
        let mut ports: Vec<u16> = listen.iter().filter(|(pid, _)| { let (mut cur, mut hops) = (*pid, 0); loop { if rs.contains(&cur) { return true; } match parent.get(&cur) { Some(p) if *p != cur && hops < 32 => { cur = *p; hops += 1; } _ => return false } } }).map(|(_, p)| *p).collect();
        ports.sort(); ports.dedup(); (*sid, ports) }).collect()
}

/// prod19 #2: a usage-limit stop is the only local evidence of where the cap is. Remember the window totals at that moment (data dir, NOT config.json)
/// so the forecast has a ceiling to aim at; nothing is sent anywhere, and without it the forecast stays off.
fn save_caps(u: &Value) {
    let (a, b) = (u["w5"]["total"].as_u64().unwrap_or(0), u["w7"]["total"].as_u64().unwrap_or(0));
    if a > 0 && b > 0 { let _ = std::fs::write(proto::data_dir().join("usage-caps.json"), json!({"w5":a,"w7":b,"at":archive::now_epoch()}).to_string()); }
}

/// 3.8: local usage aggregate (transcripts only, see usage.rs). Sessions this host started get their sidebar name; the rest show the folder.
fn usage_now(sh: &Shared) -> Value {
    let caps = std::fs::read_to_string(proto::data_dir().join("usage-caps.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|c| Some((c["w5"].as_u64()?, c["w7"].as_u64()?)));
    let mut v = hachiware::usage::scan_with(&hachiware::usage::projects_dir(), archive::now_epoch(), caps, hachiware::usage::Win::from_cfg(&load_cfg()));
    let names: BTreeMap<String, String> = sh.lock().unwrap().sessions.values().filter(|s| !s.claude_sid.is_empty()).map(|s| (s.claude_sid.clone(), s.name.clone())).collect();
    // prod19 #4: the UI knows sessions by the host's id, so re-key the per-session context entries (claude session id -> host id)
    let ids: Vec<(String, u32)> = sh.lock().unwrap().sessions.values().filter(|s| !s.claude_sid.is_empty()).map(|s| (s.claude_sid.clone(), s.id)).collect();
    if let Some(c) = v["ctx"].as_object().cloned() { v["ctx"] = Value::Object(ids.iter().filter_map(|(k, i)| c.get(k).map(|e| (i.to_string(), e.clone()))).collect()); }
    for e in v["sessions"].as_array_mut().into_iter().flatten() {
        let name = names.get(e["claude_sid"].as_str().unwrap_or("")).cloned()
            .unwrap_or_else(|| e["cwd"].as_str().and_then(|c| c.rsplit(['/', '\\']).find(|x| !x.is_empty())).unwrap_or("?").to_string());
        e["name"] = name.into();
    }
    v["ev"] = "usage".into();
    if let Some(o) = OFFICIAL.lock().unwrap().clone() { v["off"] = o; } // prod58: official percentages (the UI draws these when present)
    v
}
/// prod58: latest official reading (None = use the local estimate). Written by the poller thread only.
static OFFICIAL: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn record(sh: &Shared, sid: u32, ev: Value) {
    let mut st = sh.lock().unwrap();
    let line = ev.to_string();
    if let Some(s) = st.sessions.get_mut(&sid) { s.history.push(line.clone()); }
    broadcast(&mut st, json!({"ev":"chat","sid":sid,"line":ev}).to_string());
    drop(st);
    if ev["type"] != "stream_event" { restore::append_history(&proto::data_dir(), sid, &hachiware::mask::mask_value(&ev).to_string()); } // prod25 R8: the history file is masked at save time too (a restored chat shows the masked text) // 3.11: finals only (deltas are redundant after the assistant message)
}

/// `resume`: Some(id) continues that finished session (same host id, same Claude Code session via --resume) instead of creating a new one.
fn spawn_session(sh: &Shared, name: Option<String>, cwd: Option<String>, template: Option<String>, mode_override: Option<String>, model: Option<String>, effort: Option<String>, resume: Option<u32>, fork: bool) -> Result<u32, String> {
    let (mut name, mut cwd, mut template, mut mode_override, mut model, mut effort) = (name, cwd, template, mode_override, model, effort);
    let mut resume_sid = String::new(); let mut trusted_mode = false;
    if let Some(rid) = resume {
        let st = sh.lock().unwrap();
        let s = st.sessions.get(&rid).ok_or("no such session")?;
        if !(if fork { forkable(s) } else { resumable(s) }) { return Err(if fork { "session can not be forked (no Claude Code session id yet)" } else { "session is not resumable (still running, or no Claude Code session id)" }.into()); }
        (name, cwd, template, mode_override, resume_sid) = (Some(if fork { format!("{} 分岐", s.name) } else { s.name.clone() }), Some(s.cwd.clone()), Some(s.template.clone()), Some(s.perm_mode.clone()).filter(|m| !m.is_empty()), s.claude_sid.clone()); trusted_mode = true; // prod33: the session's own mode (set by the UI or a template) is kept on resume
        (model, effort) = (Some(s.model.clone()), Some(s.effort.clone())); // resume keeps the session's own pick (a pick made while it was running takes effect now)
    }
    let cfg = load_cfg();
    let tname = template.or_else(|| cfg["default_template"].as_str().map(String::from)).unwrap_or_else(|| cfg["templates"][0]["name"].as_str().unwrap_or("標準").to_string());
    let t = cfg["templates"].as_array().and_then(|a| a.iter().find(|t| t["name"] == tname.as_str())).cloned().ok_or(format!("template not found: {tname}"))?;
    // 3.23: template folder wins over the default folder
    let cwd = cwd.or_else(|| t["cwd"].as_str().map(String::from)).or_else(|| cfg["default_cwd"].as_str().map(String::from)).unwrap_or_else(|| ".".into());
    if !std::path::Path::new(&cwd).is_dir() { return Err(format!("cwd not found: {cwd}")); }
    let command = t["command"].as_str().unwrap_or("claude").to_string();
    // Without --permission-prompt-tool stdio, claude auto-DENIES anything needing approval (observed 2.1.331) instead of sending can_use_tool.
    let mut args: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--permission-prompt-tool", "stdio"].map(String::from).to_vec();
    // Permission mode: explicit request > template > config default > "default" (confirm every time = safest). Passed to claude as --permission-mode.
    // bypassPermissions can NOT be requested over the pipe (override / config_set): only a template in config.json (edited by the user) may select it.
    if mode_override.as_deref() == Some("bypassPermissions") && !trusted_mode { return Err("bypassPermissions can only be set in a config.json template".into()); }
    let perm_mode = mode_override.or_else(|| t["permission_mode"].as_str().map(String::from)).or_else(|| cfg["default_permission_mode"].as_str().map(String::from)).unwrap_or_else(|| "default".into());
    if !matches!(perm_mode.as_str(), "default" | "acceptEdits" | "bypassPermissions") { return Err(format!("invalid permission_mode: {perm_mode}")); }
    args.push("--permission-mode".into()); args.push(perm_mode.clone());
    if !resume_sid.is_empty() { args.push("--resume".into()); args.push(resume_sid.clone()); if fork { args.push("--fork-session".into()); } } // prod55: a fork continues from the same history but is a NEW Claude session
    // prod20 #5: model / effort follow the same order as the permission mode: explicit pick (request / session) > template args > config default_model / default_effort > claude's own default
    let mut targs: Vec<String> = t["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect();
    for (flag, pick, key) in [("--model", model.filter(|x| !x.is_empty()), "default_model"), ("--effort", effort.filter(|x| !x.is_empty()), "default_effort")] {
        if let Some(v) = pick { strip_flag(&mut targs, flag); targs.push(flag.into()); targs.push(v); }
        else if arg_val(&targs, flag).is_none() { if let Some(v) = cfg[key].as_str().filter(|v| valid_pick(flag, v)) { targs.push(flag.into()); targs.push(v.into()); } }
    }
    let (run_model, run_effort) = (arg_val(&targs, "--model").unwrap_or_default(), arg_val(&targs, "--effort").unwrap_or_default());
    args.extend(targs);
    let mut note = String::new();
    if let Some(adv) = t["advisor"].as_str() {
        let supported = sh.lock().unwrap().advisor_supported;
        match supported { Some(true) => { args.push("--advisor".into()); args.push(adv.into()); }
            _ => note = format!("--advisor {adv} は この claude では未対応/未確認のため付けていません") }
    }
    let err_log = std::fs::File::create(proto::data_dir().join(format!("claude-stderr-{}.log", sh.lock().unwrap().next))).ok();
    let mut cmd = Command::new(&command); // prod29 C2: started suspended, joined to the job, then resumed (fail-closed)
    cmd.envs(proto::fresh_user_env()).args(&args).current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(err_log.map(Stdio::from).unwrap_or_else(Stdio::null));
    let mut child = JOB.spawn_child(&mut cmd, NO_WINDOW).map_err(|e| format!("spawn {command}: {e}"))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().unwrap();
    let name_given = name.is_some();
    let my_gen = RUN_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = { let mut st = sh.lock().unwrap();
        if let Some(rid) = resume.filter(|_| !fork) { // resumed run: revive the existing entry (history, title, id stay), new child
            if let Some(s) = st.sessions.get_mut(&rid) { s.state = "waiting"; s.model = run_model.clone(); s.effort = run_effort.clone(); s.run_model = run_model; s.run_effort = run_effort; s.perm_mode = perm_mode.clone(); s.run_perm = perm_mode; s.run_cwd = cwd.clone(); s.stdin = stdin; s.child = Some(child); s.pending.clear(); s.queue.clear(); s.note = String::new(); s.started = archive::now_epoch(); s.started_iso = archive::now_local(); s.archived = false; s.run_gen = my_gen; }
            push_session(&mut st, rid); rid
        } else {
        let id = st.next; st.next += 1;
        let name = name.unwrap_or_else(|| std::path::Path::new(&cwd).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| format!("session {id}")));
        st.sessions.insert(id, Session { id, name, cwd: cwd.clone(), template: tname, state: "waiting", branch: git_branch(&cwd), history: vec![], stdin, child: Some(child), terms: vec![], pending: vec![], queue: vec![], unread: 0, last_note: String::new(), ports: vec![], dev_urls: vec![], note, perm_mode: perm_mode.clone(), model: run_model.clone(), effort: run_effort.clone(), run_model, run_effort, run_perm: perm_mode.clone(), run_cwd: cwd.clone(), named: name_given, title_src: if name_given { "manual" } else { "folder" }, started: archive::now_epoch(), started_iso: archive::now_local(), first_prompt: String::new(), claude_sid: String::new(), turns: 0, archived: false, drop_after: false, run_gen: my_gen });
        push_session(&mut st, id); id } };
    let sh2 = sh.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let (ty, sub) = (v["type"].as_str().unwrap_or(""), v["subtype"].as_str().unwrap_or(""));
            if ty == "system" && sub != "init" { continue; } // hook_* etc. is noise for the UI
            let mut next: Option<String> = None; let mut refresh = false;
            {
                let mut st = sh2.lock().unwrap();
                let usage_snap = if ty == "result" { st.usage.clone() } else { Value::Null };
                if let Some(s) = st.sessions.get_mut(&id) {
                    match ty {
                        "control_request" if v["request"]["subtype"] == "can_use_tool" => { s.pending.push((v["request_id"].as_str().unwrap_or("").to_string(), v["request"]["input"].clone(), v["request"]["permission_suggestions"].clone())); s.state = "waiting"; let n = format!("承認待ち: {}", v["request"]["tool_name"].as_str().unwrap_or("?")); notify(s, n); }
                        "result" => { s.pending.clear(); s.state = "waiting"; s.turns += 1; refresh = true;
                            let txt = jtext(&v["result"]); let low = txt.to_lowercase();
                            let n = if v["is_error"] != true { format!("完了: {}", short(&txt)) } else if hachiware::usage::is_usage_limit(&low) { save_caps(&usage_snap); "使用制限で停止".to_string() } else { format!("エラー: {}", short(&txt)) };
                            notify(s, n);
                            // 3.15: the answer ended -> send the oldest queued instruction (empty queue: nothing happens)
                            if !s.queue.is_empty() { let t = s.queue.remove(0); if write_child(s, &json!({"type":"user","message":{"role":"user","content":t}})).is_ok() { s.state = "running"; next = Some(t); } else { s.queue.clear(); } } }
                        "system" => { if let Some(x) = v["session_id"].as_str() { if s.claude_sid != x { refresh = true; } s.claude_sid = x.to_string(); } }
                        _ => {}
                    }
                }
                push_session(&mut st, id);
            }
            // prod19: a session just learned its Claude id -> its context gauge can be keyed now, so refresh the usage view at once (off this thread)
            if refresh { let sh3 = sh2.clone(); std::thread::spawn(move || { let v = usage_now(&sh3); let mut st = sh3.lock().unwrap(); st.usage = v.clone(); broadcast(&mut st, v.to_string()); }); }
            let save = ty == "system" || ty == "result";
            record(&sh2, id, v);
            if let Some(t) = next { record(&sh2, id, json!({"type":"hachiware_user","text":t})); auto_title(&sh2, id, &t); }
            if save { persist(&sh2); }
        }
        // The child closed its stdout. Reap it WITHOUT the state lock held: wait() can sit for seconds while a
        // Claude Code child shuts down, and any request stuck behind that lock froze the window (2026-11-26 report).
        let child = { let mut st = sh2.lock().unwrap(); if let Some(s) = st.sessions.get_mut(&id).filter(|s| s.run_gen == my_gen) { s.state = "done"; s.pending.clear(); s.queue.clear(); s.stdin = None; } push_session(&mut st, id); st.sessions.get_mut(&id).filter(|s| s.run_gen == my_gen).and_then(|s| s.child.take()) };
        if let Some(mut c) = child { let _ = c.wait(); }
        let mut st = sh2.lock().unwrap(); // the archive write stays short (no child wait inside it)
        if let Some(s) = st.sessions.get_mut(&id).filter(|s| s.run_gen == my_gen) { if !s.archived { s.archived = true; archive_session(s); } } // 3.4 (prod25 R10: only if the entry still belongs to THIS run - a resume during the wait owns it now): a finished session is never just dropped
        let gone = st.sessions.get(&id).filter(|s| s.run_gen == my_gen && s.drop_after && s.archived && s.child.is_none() && s.terms.is_empty()).is_some(); // prod78: one-press アーカイブ - the record is written, so the card leaves the list now
        if gone { st.sessions.remove(&id); broadcast(&mut st, json!({"ev":"session_gone","id":id}).to_string()); }
        drop(st); if gone { SUMMARIES.lock().unwrap().remove(&id); restore::drop_history(&proto::data_dir(), id); } persist(&sh2);
    });
    Ok(id)
}

/// 3.4: append the finished session to the local archive (title, dates, folder, links to reports/diffs).
fn archive_session(s: &Session) {
    let rec = json!({"uid": format!("{}-{}", s.started, s.id), "id": s.id, "title": s.name, "title_src": s.title_src, "started": s.started_iso, "ended": archive::now_local(),
        "started_epoch": s.started, "ended_epoch": archive::now_epoch(), "cwd": s.cwd, "branch": s.branch, "template": s.template,
        "first_prompt": s.first_prompt.chars().take(200).collect::<String>(), "claude_session_id": s.claude_sid, "turns": s.turns,
        "links": archive::find_links(&s.cwd, s.started),
        "summary": SUMMARIES.lock().unwrap().get(&s.id).map(|x| x.1.clone()).unwrap_or_default()}); // 3.14: only if a summary was already made (hover); the archive never waits for the model
    archive::archive_append(&proto::data_dir(), &rec);
}

/// 3.14: the recent conversation of one session as plain text (masked, newest ~1500 chars), from the history lines the host already keeps.
fn convo_text(history: &[String]) -> String {
    let mut lines: Vec<String> = vec![];
    for l in history {
        if l.contains("\"stream_event\"") { continue; } // deltas: cheap to skip before parsing
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        match v["type"].as_str() {
            Some("hachiware_user" | "oreore_user") => lines.push(format!("利用者: {}", v["text"].as_str().unwrap_or(""))),
            Some("assistant") => for c in v["message"]["content"].as_array().into_iter().flatten() { if c["type"] == "text" { lines.push(format!("Claude: {}", c["text"].as_str().unwrap_or(""))); } },
            _ => {}
        }
    }
    let all = lines.join("
"); let n = all.chars().count();
    hachiware::mask::mask(&all.chars().skip(n.saturating_sub(1500)).collect::<String>()) // 3.16: nothing unmasked goes to the model either
}

/// 3.14: answer from the cache or start ONE background summary per session. Always returns at once (the UI's request worker is serial);
/// the text arrives as an {"ev":"summary"} event. If the local model does not answer, nothing is broadcast and nothing is an error.
fn summary_request(sh: &Shared, sid: u32) -> Result<Value, String> {
    // clone under the lock, parse outside it: a long session keeps every stream delta in `history` (nothing slow may run while the shared lock is held)
    let (hist, n) = { let st = sh.lock().unwrap(); let s = st.sessions.get(&sid).ok_or("no such session")?; (s.history.clone(), s.history.len()) };
    let convo = convo_text(&hist);
    if convo.is_empty() { return Ok(json!({"summary":""})); }
    if let Some((k, t)) = SUMMARIES.lock().unwrap().get(&sid).cloned() { if k == n { broadcast(&mut sh.lock().unwrap(), json!({"ev":"summary","sid":sid,"text":t}).to_string()); return Ok(json!({"summary":t})); } }
    { let mut b = SUM_BUSY.lock().unwrap(); if b.contains(&sid) { return Ok(json!({"pending":true})); } b.push(sid); }
    let src = archive::Source::from_cfg(&load_cfg());
    let sh = sh.clone();
    std::thread::spawn(move || {
        let r = if src.disabled() { Err("title_llm.url is empty".to_string()) } else { archive::gen_summary(&src, &convo) };
        SUM_BUSY.lock().unwrap().retain(|x| *x != sid);
        match r {
            Ok(t) => { SUMMARIES.lock().unwrap().insert(sid, (n, t.clone())); broadcast(&mut sh.lock().unwrap(), json!({"ev":"summary","sid":sid,"text":t}).to_string()); }
            Err(e) => eprintln!("summary llm unavailable ({e}); no summary shown"),
        }
    });
    Ok(json!({"pending":true}))
}

/// 3.3: first instruction -> instant deterministic title, then a local LLM may replace it (loopback only; failures keep the fallback).
fn auto_title(sh: &Shared, sid: u32, text: &str) {
    let text = &hachiware::mask::mask(text); // 3.16: the stored first instruction, the title and the text sent to the title LLM are all masked
    let fb = archive::fallback_title(text);
    { let mut st = sh.lock().unwrap(); match st.sessions.get_mut(&sid) { Some(s) if !s.named && s.first_prompt.is_empty() => { s.first_prompt = text.to_string(); s.name = fb.clone(); s.title_src = "fallback"; } _ => return } push_session(&mut st, sid); }
    persist(sh);
    let src = archive::Source::from_cfg(&load_cfg());
    if src.disabled() { return; } // summary_source local + "title_llm.url": "" disables the LLM path entirely
    let (sh, text) = (sh.clone(), text.to_string());
    std::thread::spawn(move || match archive::gen_title(&src, &text) {
        Ok(t) => { let mut st = sh.lock().unwrap(); if let Some(s) = st.sessions.get_mut(&sid) { if !s.named && s.title_src == "fallback" { s.name = t; s.title_src = "llm"; push_session(&mut st, sid); drop(st); persist(&sh); } } }
        Err(e) => eprintln!("title llm unavailable ({e}); keeping fallback title"),
    });
}

fn write_child(s: &mut Session, v: &Value) -> Result<(), String> {
    let w = s.stdin.as_mut().ok_or("session ended")?;
    writeln!(w, "{v}").and_then(|_| w.flush()).map_err(|e| e.to_string())
}

/// Take terminals out of the host's state so their panes disappear everywhere (the UI's x button and session end).
/// The PTYs are returned UNKILLED: the caller terminates them after the state lock is released, because nothing
/// slow may run while the shared lock is held - a request stuck behind a held lock froze the window on 2026-11-26.
fn detach_terms(sh: &Shared, tids: &[u32]) -> Vec<Arc<Pty>> {
    let mut st = sh.lock().unwrap();
    let mut out = Vec::new();
    let mut touched: Vec<u32> = Vec::new();
    for &tid in tids {
        if let Some(t) = st.terms.remove(&tid) {
            out.push(t.pty);
            if !touched.contains(&t.sid) { touched.push(t.sid); }
            broadcast(&mut st, json!({"ev":"term_closed","tid":tid}).to_string());
        }
    }
    for sid in touched { if let Some(s) = st.sessions.get_mut(&sid) { s.terms.retain(|x| !tids.contains(x)); s.dev_urls.retain(|(x, _)| !tids.contains(x)); } push_session(&mut st, sid); }
    out
}

fn block_ev(tid: u32, b: &hachiware::blocks::Block) -> String { json!({"ev":"block","tid":tid,"n":b.n,"cmd":b.cmd,"output":b.output,"exit":b.exit,"ms":b.ms}).to_string() }

/// 3.17: PowerShell started with a prompt that emits OSC 133 (D;exit, A, B) and an Enter handler that emits C;<command, base64>.
/// Passed as -EncodedCommand (UTF-16LE base64) so no quoting can go wrong. The user's own prompt is wrapped, not replaced.
fn shell_integration_cmd() -> String {
    const INIT: &str = r#"$global:__hw_prompt = $function:prompt
function global:prompt {
  $ok = $?; $code = if ($ok) { 0 } elseif ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
  $e = [string][char]27; $b = [string][char]7
  $p = & $global:__hw_prompt
  "$e]133;D;$code$b$e]133;A$b$p$e]133;B$b"
}
if (Get-Module PSReadLine) { Set-PSReadLineKeyHandler -Key Enter -ScriptBlock {
  $l = $null; $c = $null; [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$l, [ref]$c)
  $t = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes([string]$l))
  [Console]::Write([string][char]27 + ']133;C;' + $t + [string][char]7)
  [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine() } }
"#;
    let u16le: Vec<u8> = INIT.encode_utf16().flat_map(|x| x.to_le_bytes()).collect();
    format!("{} -NoExit -EncodedCommand {}", powershell_cmd(), b64enc(&u16le))
}

fn term_open(sh: &Shared, sid: u32, cols: u16, rows: u16) -> Result<u32, String> {
    let cwd = sh.lock().unwrap().sessions.get(&sid).ok_or("no such session")?.cwd.clone();
    let pty = Arc::new(Pty::spawn(cols as i16, rows as i16, &shell_integration_cmd(), Some(&cwd), Some(&|pid| JOB.add_pid(pid))).map_err(|e| e.to_string())?);
    let tid = { let mut st = sh.lock().unwrap(); let tid = st.next; st.next += 1;
        st.terms.insert(tid, TermS { id: tid, sid, pty: pty.clone(), buf: vec![], cols, rows, blocks: Blocks::default(), log: hachiware::termlog::TermLog::open(&proto::data_dir().join("logs"), tid, cols, rows) }); // prod43e / spec 3.26: this pane's own transcript file (written from a libghostty screen of the same size), closed (flushed) when the pane goes
        if let Some(s) = st.sessions.get_mut(&sid) { s.terms.push(tid); }
        let l = json!({"ev":"term_open","tid":tid,"sid":sid,"cols":cols,"rows":rows}).to_string(); broadcast(&mut st, l);
        push_session(&mut st, sid); tid };
    let sh2 = sh.clone();
    std::thread::spawn(move || loop {
        let data = pty.read_available();
        let mut st = sh2.lock().unwrap();
        if !data.is_empty() {
            if let Some(t) = st.terms.get_mut(&tid) { t.buf.extend_from_slice(&data); if t.buf.len() > TERM_BUF_CAP { let cut = t.buf.len() - TERM_BUF_CAP; t.buf.drain(..cut); } }
            broadcast(&mut st, json!({"ev":"term","tid":tid,"data":b64enc(&data)}).to_string());
            // 3.17 command blocks (OSC 133) and 3.19 dev-server URLs, from the same bytes
            let (fin, dev) = match st.terms.get_mut(&tid) { Some(t) => { if let Some(l) = t.log.as_mut() { l.feed(&data); } let f = t.blocks.feed(&data); (f.finished, f.dev) } None => (vec![], vec![]) };
            for b in fin { broadcast(&mut st, block_ev(tid, &b)); }
            if !dev.is_empty() { let sid = st.terms.get(&tid).map(|t| t.sid); if let Some(sid) = sid { if let Some(s) = st.sessions.get_mut(&sid) { for u in dev { s.dev_urls.retain(|(_, x)| *x != u); s.dev_urls.push((tid, u)); } let k = s.dev_urls.len().saturating_sub(3); s.dev_urls.drain(..k); } push_session(&mut st, sid); } }
        } else if let Some(l) = st.terms.get_mut(&tid).and_then(|t| t.log.as_mut()).filter(|_| pty.alive()) { l.tick(); // prod43e: output stopped - the last lines still reach the file (rate-limited inside)
        } else if !pty.alive() {
            // The shell ended on its own (exit, crash). Forget it now so a reconnect never resurrects a dead pane,
            // and release the pty AFTER the lock is gone - ClosePseudoConsole must not run under the shared lock.
            // prod8b: term_close / kill already unregistered and announced term_closed. If THIS path finds nothing to
            // remove, another owner already announced it - sending again would double-send term_closed to all clients.
            let gone = st.terms.remove(&tid);
            if let Some(t) = &gone { if let Some(s) = st.sessions.get_mut(&t.sid) { s.terms.retain(|x| *x != tid); s.dev_urls.retain(|(x, _)| *x != tid); } push_session(&mut st, t.sid); broadcast(&mut st, json!({"ev":"term_closed","tid":tid}).to_string()); }
            drop(st);
            drop(gone);
            break;
        }
        drop(st);
        std::thread::sleep(Duration::from_millis(8));
    });
    Ok(tid)
}

/// prod33: the local UI may pick bypassPermissions (user decision 2026-11-28); a plain pipe client (ctl, scripts) still may not.
/// The UI proves itself with a random token the host writes to <data dir>/ui_token at start; ctl never sends it.
static UI_TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
fn ui_token() -> &'static str {
    UI_TOKEN.get_or_init(|| { use std::hash::{BuildHasher, Hasher}; let mut s = String::new();
        for i in 0..3u64 { let mut h = std::collections::hash_map::RandomState::new().build_hasher(); h.write_u64(i ^ std::process::id() as u64); s += &format!("{:016x}", h.finish()); } s })
}
fn from_ui(req: &Value) -> bool { req["ui_token"].as_str() == Some(ui_token()) }
fn handle(sh: &Shared, mut f: std::fs::File) {
    // Refuse clients inside the agent job (claude children, PTY shells and their descendants): they must not
    // answer their own permission prompts or type into other sessions. See proto::AgentJob for the residual risk.
    if proto::client_pid(&f).map(|p| JOB.contains(p)).unwrap_or(true) { let _ = writeln!(f, "{}", json!({"ok":false,"error":"refused: caller is inside an agent/terminal process tree"})); return; }
    let mut line = String::new();
    if BufReader::new(&f).read_line(&mut line).unwrap_or(0) == 0 { return; }
    let Ok(req) = serde_json::from_str::<Value>(&line) else { return };
    let cmd = req["cmd"].as_str().unwrap_or("");
    if cmd == "subscribe" { return subscribe(sh, f); }
    let id = |k: &str| req[k].as_u64().unwrap_or(0) as u32;
    let t0 = std::time::Instant::now(); // a slow command here means the state lock or child I/O held things up; logged locally only
    let r: Result<Value, String> = (|| match cmd {
        "new" => spawn_session(sh, req["name"].as_str().map(String::from), req["cwd"].as_str().map(String::from), req["template"].as_str().map(String::from), req["permission_mode"].as_str().map(String::from), pick(&req, "model")?, pick(&req, "effort")?, None, false).map(|sid| json!({"sid":sid})),
        "resume" => spawn_session(sh, None, None, None, None, None, None, Some(req["sid"].as_u64().ok_or("sid")? as u32), false).map(|sid| json!({"sid":sid})),
        "fork" => spawn_session(sh, None, None, None, None, None, None, Some(req["sid"].as_u64().ok_or("sid")? as u32), true).map(|sid| json!({"sid":sid})), // prod55: a new card that continues this session's conversation
        "list" => { let st = sh.lock().unwrap(); Ok(json!({"sessions": st.sessions.values().map(session_info).collect::<Vec<_>>()})) }
        "send" => {
            let text = req["text"].as_str().ok_or("text")?.to_string();
            let sid = id("sid");
            // prod79: a PAUSED session (ended, its Claude Code id known) resumes ON A SEND. "Send" already carries the intent
            // "continue and take this along", so ▶ and 送信 need not be two presses; ▶ stays for a resume with no message.
            // The same resume path as ▶ runs first (same entry, --resume <saved id>), then the delivery below goes to the new child.
            let paused = { let st = sh.lock().unwrap(); let s = st.sessions.get(&sid).ok_or("no such session")?; s.stdin.is_none() && resumable(s) };
            if paused { spawn_session(sh, None, None, None, None, None, None, Some(sid), false)?; }
            let mut st = sh.lock().unwrap();
            let s = st.sessions.get_mut(&sid).ok_or("no such session")?;
            if s.stdin.is_none() { return Err("session ended".into()); } // still closed: ended WITHOUT a Claude Code id to continue from (the UI puts the typed text back)
            if busy(s) { s.queue.push(text); let n = s.queue.len(); push_session(&mut st, sid); return Ok(json!({"queued":n})); } // 3.15
            write_child(s, &json!({"type":"user","message":{"role":"user","content":text}}))?;
            s.state = "running";
            drop(st);
            record(sh, sid, json!({"type":"hachiware_user","text":text}));
            auto_title(sh, sid, &text);
            let mut st = sh.lock().unwrap(); push_session(&mut st, sid); Ok(json!({}))
        }
        "unqueue" => { // 3.15: cancel one queued instruction (idx = position in the list the UI shows)
            let (sid, idx) = (id("sid"), req["idx"].as_u64().ok_or("idx")? as usize);
            let mut st = sh.lock().unwrap();
            let s = st.sessions.get_mut(&sid).ok_or("no such session")?;
            if idx >= s.queue.len() { return Err("no such queue entry (already sent?)".into()); }
            s.queue.remove(idx); push_session(&mut st, sid); Ok(json!({}))
        }
        "answer" => {
            // Claude Code's own permission prompt, answered from the UI. The host holds no permission logic.
            let (rid, allow) = (req["request_id"].as_str().ok_or("request_id")?.to_string(), req["allow"].as_bool().unwrap_or(false));
            let mut st = sh.lock().unwrap();
            let s = st.sessions.get_mut(&id("sid")).ok_or("no such session")?;
            // updatedInput REPLACES the tool input, so echo back the host-stored original (the UI cannot edit it).
            let orig = s.pending.iter().find(|p| p.0 == rid).map(|p| p.1.clone()).ok_or("unknown request_id")?;
            // "always": hand Claude Code its OWN persistent-rule suggestion (type addRules) back as updatedPermissions; Claude Code stores it
            // (settings.local.json of the project). The host keeps no allow-list of its own and never edits settings files.
            let rules: Vec<Value> = if allow && req["always"].as_bool().unwrap_or(false) { s.pending.iter().find(|p| p.0 == rid).and_then(|p| p.2.as_array().cloned()).unwrap_or_default().into_iter().filter(|x| x["type"] == "addRules").collect() } else { vec![] };
            let always = !rules.is_empty();
            let mut inner = if allow { json!({"behavior":"allow","updatedInput":orig}) } else { json!({"behavior":"deny","message":"denied from hachiware-terminal UI"}) };
            if always { inner["updatedPermissions"] = Value::Array(rules); }
            write_child(s, &json!({"type":"control_response","response":{"subtype":"success","request_id":rid,"response":inner}}))?;
            s.pending.retain(|p| p.0 != rid); if s.pending.is_empty() { s.state = "running"; }
            let sid = s.id; drop(st);
            record(sh, sid, json!({"type":"hachiware_answer","request_id":rid,"allow":allow,"always":always}));
            let mut st = sh.lock().unwrap(); push_session(&mut st, sid); Ok(json!({}))
        }
        "rename" => { let mut st = sh.lock().unwrap(); let sid = id("sid"); let s = st.sessions.get_mut(&sid).ok_or("no such session")?; s.name = req["name"].as_str().ok_or("name")?.to_string(); s.named = true; s.title_src = "manual"; push_session(&mut st, sid); drop(st); persist(sh); Ok(json!({})) }
        "archive" => Ok(json!({"items": archive::archive_search(&proto::data_dir(), req["q"].as_str().unwrap_or(""), req["limit"].as_u64().unwrap_or(50) as usize)})),
        "seen" => { let mut st = sh.lock().unwrap(); let sid = id("sid"); let s = st.sessions.get_mut(&sid).ok_or("no such session")?; if s.unread != 0 { s.unread = 0; push_session(&mut st, sid); } Ok(json!({})) }
        // prod25 R3: take a finished session off the sidebar list. The archive keeps it (it was written when the session ended); only the live entry, its history file and its summary go.
        "drop" => {
            let sid = id("sid");
            { let mut st = sh.lock().unwrap();
                let s = st.sessions.get(&sid).ok_or("no such session")?;
                if s.state != "done" || s.child.is_some() || !s.terms.is_empty() { return Err("only a finished session can be removed from the list".into()); }
                if !s.archived { return Err("not archived yet; try again in a moment".into()); }
                st.sessions.remove(&sid);
                broadcast(&mut st, json!({"ev":"session_gone","id":sid}).to_string()); }
            SUMMARIES.lock().unwrap().remove(&sid); restore::drop_history(&proto::data_dir(), sid); persist(sh); Ok(json!({}))
        }
        "kill" => {
            // session end (the sidebar x): drop its terminals first so panes vanish, and terminate everything
            // OUTSIDE the state lock. Child::kill does not wait; wait()/archive happen off-lock in the reader thread.
            let sid = id("sid");
            let tids = { let st = sh.lock().unwrap(); st.sessions.get(&sid).ok_or("no such session")?.terms.clone() };
            for p in detach_terms(sh, &tids) { p.kill(); }
            let then_drop = req["then_drop"].as_bool().unwrap_or(false); // prod78: アーカイブ on a live session = end it, then drop it once archived
            { let mut st = sh.lock().unwrap(); let s = st.sessions.get_mut(&sid).ok_or("no such session")?; if then_drop { s.drop_after = true; } s.stdin = None; if let Some(c) = s.child.as_mut() { let _ = c.kill(); } }
            Ok(json!({}))
        }
        "term_open" => term_open(sh, id("sid"), req["cols"].as_u64().unwrap_or(100) as u16, req["rows"].as_u64().unwrap_or(30) as u16).map(|t| json!({"tid":t})),
        // typing into a terminal: WriteFile can block while a command is running, so no lock is held during it
        "term_in" => { let pty = { let st = sh.lock().unwrap(); st.terms.get(&id("tid")).ok_or("no such term")?.pty.clone() };
            pty.send(&b64dec(req["data"].as_str().unwrap_or(""))); Ok(json!({})) }
        "term_resize" => {
            let (c, r) = (req["cols"].as_u64().unwrap_or(80) as u16, req["rows"].as_u64().unwrap_or(24) as u16);
            let pty = { let mut st = sh.lock().unwrap(); let t = st.terms.get_mut(&id("tid")).ok_or("no such term")?; t.cols = c; t.rows = r; if let Some(l) = t.log.as_mut() { l.resize(c, r); } t.pty.clone() }; // prod43e: the log's screen follows the ConPTY size
            pty.resize(c as i16, r as i16); Ok(json!({})) // ResizePseudoConsole waits for conhost: never under the shared lock
        }
        // x on a terminal pane: unregister FIRST (every client drops the pane), then terminate the shell outside the
        // state lock. TerminateProcess does not wait; ClosePseudoConsole runs on that terminal's reader thread.
        // IDEMPOTENT (prod8b): closing an already-gone term answers OK, not an error. The UI removes its pane at the
        // click and re-sends only if a second × is pressed - a reply of "no such term" would show a needless notice.
        // INPUT CHECK (prod8c review): ids are handed out from 1, so a MISSING / non-numeric tid and tid 0 or anything
        // above u32::MAX were never assigned and answer Err like every other id argument (req["tid"].as_u64() required).
        // Only a real id that is now detached keeps answering ok:true ("valid but already gone").
        // 3.17: the command blocks of one terminal (newest last), for scripts and tools: {"cmd":"term_blocks","tid":N}
        "summary" => summary_request(sh, id("sid")), // 3.14
        // 3.18 command templates (cmd_templates.json): list / save / delete / expand with arguments ("k=v" or bare words, see tpl.rs)
        "tpl_list" => Ok(json!({"templates": hachiware::tpl::load(&proto::data_dir()).iter().map(|(n, b)| json!({"name":n,"body":b,"fields":hachiware::tpl::fields(b).iter().map(|(f, d)| json!({"name":f,"default":d})).collect::<Vec<_>>()})).collect::<Vec<_>>()})),
        "tpl_save" => hachiware::tpl::save(&proto::data_dir(), req["name"].as_str().ok_or("name")?, req["body"].as_str().ok_or("body")?).map(|_| json!({})),
        "tpl_del" => hachiware::tpl::delete(&proto::data_dir(), req["name"].as_str().ok_or("name")?).and_then(|d| if d { Ok(json!({})) } else { Err("no such template".into()) }),
        "tpl_expand" => { let n = req["name"].as_str().ok_or("name")?; let t = hachiware::tpl::load(&proto::data_dir()); let (_, b) = t.iter().find(|(x, _)| x == n).ok_or("no such template")?;
            Ok(json!({"text": hachiware::tpl::expand(b, req["args"].as_str().unwrap_or(""), &archive::now_local())})) }
        "term_blocks" => { let st = sh.lock().unwrap(); let t = st.terms.get(&id("tid")).ok_or("no such term")?; Ok(json!({"blocks": t.blocks.done.iter().map(|b| json!({"n":b.n,"cmd":b.cmd,"output":b.output,"exit":b.exit,"ms":b.ms})).collect::<Vec<_>>()})) }
        "term_close" => { let tid = req["tid"].as_u64().ok_or("tid")?; if tid < 1 || tid > u32::MAX as u64 { return Err(format!("invalid tid: {tid}")); } for p in detach_terms(sh, &[tid as u32]) { p.kill(); } Ok(json!({})) }
        // prod20 #5: change the model / effort a session runs with. A live child keeps what it started with; the pick applies at the next start / resume (run_* shows what is live).
        // prod27: perm_mode (default | acceptEdits; bypassPermissions is never settable over the pipe) and cwd (an existing folder) follow the same rule.
        "session_set" => { let (m, e) = (pick(&req, "model")?, pick(&req, "effort")?);
            let pm = match req["perm_mode"].as_str() { None => None, Some(v @ ("default" | "acceptEdits")) => Some(v.to_string()), Some("bypassPermissions") if from_ui(&req) => Some("bypassPermissions".to_string()), Some(v) => return Err(format!("invalid permission_mode: {v}")) };
            let cw = match req["cwd"].as_str() { None => None, Some(d) if std::path::Path::new(d).is_dir() => Some(d.to_string()), Some(d) => return Err(format!("cwd not found: {d}")) };
            let mut st = sh.lock().unwrap(); let s = st.sessions.get_mut(&id("sid")).ok_or("no such session")?;
            if let Some(m) = m { s.model = m; } if let Some(e) = e { s.effort = e; }
            if let Some(p) = pm { s.perm_mode = p; } if let Some(c) = cw { s.branch = git_branch(&c); s.cwd = c; }
            let info = session_info(s); broadcast(&mut st, info.to_string()); drop(st); persist(sh); Ok(json!({})) }
        "config_get" => Ok(load_cfg()),
        "config_set" => { let mut c = load_cfg(); if let Some(d) = req["default_cwd"].as_str() { c["default_cwd"] = d.into(); } if let Some(t) = req["theme"].as_str() { c["theme"] = t.into(); c["theme_v"] = 2.into(); }
            if let Some(r) = req["term_ratio"].as_f64() { if !(0.15..=0.85).contains(&r) { return Err(format!("invalid term_ratio: {r}")); } c["term_ratio"] = r.into(); } // prod51: the terminal pane's share of the width (the user dragged the divider)
            if let Some(t) = req["scene"].as_str() { if !matches!(t, "normal" | "focus" | "eco") { return Err(format!("invalid scene: {t}")); } c["scene"] = t.into(); } // prod19 #5: written only when the user switches
            if let Some(m) = req["default_permission_mode"].as_str() { if !(matches!(m, "default" | "acceptEdits") || (m == "bypassPermissions" && from_ui(&req))) { return Err(format!("invalid permission_mode: {m}")); } c["default_permission_mode"] = m.into(); }
            // prod20 #4/#5: settings screen keys. Unknown keys of config.json are never touched (load -> change one key -> save).
            if let Some(u) = req["title_llm_url"].as_str() { if !u.is_empty() { archive::check_loopback_url(u)?; } if !c["title_llm"].is_object() { c["title_llm"] = json!({"model": ""}); } c["title_llm"]["url"] = u.into(); }
            for k in ["ui_font", "mono_font"] { if let Some(f) = req[k].as_str() { // prod32: a family name from the settings screen; empty = back to the built-in default
                if f.chars().count() > 100 || f.chars().any(|ch| ch.is_control()) { return Err(format!("invalid {k}")); }
                if f.is_empty() { if let Some(o) = c.as_object_mut() { o.remove(k); } } else { c[k] = f.into(); } } }
            if let Some(b) = req["board_outside_close"].as_bool() { c["board_outside_close"] = b.into(); } // prod59: Board drawer closes on a click outside it (default off)
            if let Some(v) = req["voice_model"].as_str() { if !matches!(v, "light" | "high") { return Err(format!("invalid voice_model: {v}")); } c["voice_model"] = v.into(); } // prod80: 音声入力の認識モデル（軽量 = SenseVoice、高精度 = Whisper）
            if let Some(v) = req["summary_source"].as_str() { if !matches!(v, "claude" | "local") { return Err(format!("invalid summary_source: {v}")); } c["summary_source"] = v.into(); } // prod22
            if let Some(d) = req["default_cwd"].as_str() { if !std::path::Path::new(d).is_dir() { return Err(format!("cwd not found: {d}")); } }
            if let Some(m) = pick(&req, "model")? { c["default_model"] = m.into(); } if let Some(e) = pick(&req, "effort")? { c["default_effort"] = e.into(); }
            if let Some(t) = req["default_template"].as_str() { c["default_template"] = t.into(); }
            if let Some(z) = req["ui_zoom"].as_u64() { if !matches!(z, 80 | 90 | 100 | 110 | 125 | 150) { return Err(format!("invalid ui_zoom: {z}")); } c["ui_zoom"] = z.into(); } // prod71: 画面全体のズーム率。ドットの粒を揃えたまま拡大縮小するので、設定画面もホイールも同じ目盛りしか書けない
            // prod95: the keybindings the settings screen recorded. Every id must be a real action and every value a key
            // the UI can parse; an empty object is the reset (defaults). Duplicates are allowed on purpose - the list
            // warns about them rather than silently dropping the user's choice.
            if !req["keybinds"].is_null() {
                let kb = req["keybinds"].as_object().ok_or("keybinds must be an object")?;
                if kb.len() > 64 { return Err(format!("too many keybinds: {}", kb.len())); }
                let mut out = serde_json::Map::new();
                for (id, v) in kb {
                    hachiware::keys::spec(id).ok_or_else(|| format!("unknown action: {id}"))?;
                    let s = v.as_str().ok_or_else(|| format!("keybind {id} must be a string"))?;
                    if s.chars().count() > 40 || hachiware::keys::Key::parse(s).is_none() { return Err(format!("invalid key for {id}: {s}")); }
                    out.insert(id.clone(), v.clone());
                }
                c["keybinds"] = Value::Object(out);
            }
            save_cfg(&c); Ok(c) }
        "usage" => { let v = usage_now(sh); sh.lock().unwrap().usage = v.clone(); Ok(v) }
        "status" => { let st = sh.lock().unwrap(); Ok(json!({"awake": st.awake, "sessions": st.sessions.len(), "advisor_supported": st.advisor_supported, "pid": std::process::id()})) }
        "shutdown" => { sh.lock().unwrap().quit = true; Ok(json!({})) }
        _ => Err(format!("unknown cmd {cmd}")),
    })();
    if t0.elapsed() >= Duration::from_millis(1000) { eprintln!("slow {}: {} ms (state lock / child I/O)", cmd, t0.elapsed().as_millis()); } // goes to host.log only - nothing is sent anywhere
    let reply = match r { Ok(mut v) => { v["ok"] = true.into(); v } Err(e) => json!({"ok":false,"error":e}) };
    let _ = writeln!(f, "{reply}");
}

/// Stream mode: replay current state, then push every change. Used by the UI (and `hachiware-ctl watch`).
fn subscribe(sh: &Shared, mut f: std::fs::File) {
    let (tx, rx) = channel::<String>();
    {
        let mut st = sh.lock().unwrap();
        for s in st.sessions.values() {
            let _ = tx.send(session_info(s).to_string());
            for h in &s.history { let _ = tx.send(json!({"ev":"chat","sid":s.id,"line":serde_json::from_str::<Value>(h).unwrap_or(Value::Null),"replay":true}).to_string()); }
        }
        for t in st.terms.values() { // a terminal whose shell ended is already gone from the state, so nothing here is stale
            let _ = tx.send(json!({"ev":"term_open","tid":t.id,"sid":t.sid,"cols":t.cols,"rows":t.rows}).to_string());
            for ch in t.buf.chunks(32768) { let _ = tx.send(json!({"ev":"term","tid":t.id,"data":b64enc(ch)}).to_string()); }
            for b in &t.blocks.done { let _ = tx.send(block_ev(t.id, b)); } // 3.17: the UI rebuilds its block list after a restart
        }
        if !st.usage.is_null() { let _ = tx.send(st.usage.to_string()); }
        let _ = tx.send(json!({"ev":"replay_done"}).to_string());
        st.subs.push(tx);
    }
    while let Ok(l) = rx.recv() { if writeln!(f, "{l}").is_err() { break; } }
}

fn main() {
    let sh: Shared = Arc::new(Mutex::new(State { sessions: BTreeMap::new(), terms: BTreeMap::new(), subs: vec![], next: 1, awake: false, advisor_supported: None, quit: false, usage: Value::Null }));
    archive::set_spawn_hook(|cmd, flags| JOB.spawn_child(cmd, flags)); // prod25 R7: the summary / title `claude -p` child joins the agent job like every other child
    let _ = std::fs::write(proto::data_dir().join("ui_token"), ui_token()); // prod33: only the local UI reads this
    if !cfg_path().exists() { save_cfg(&default_config()); }
    // one-time: "gilt" was the OLD default (written into every config); the new default is "hachiware". A later explicit choice stores theme_v=2 and is kept.
    { let mut c = load_cfg(); if c["theme_v"].is_null() && !c["theme"].is_null() { /* no theme key = unset = the UI default (dot) */ if c["theme"].as_str().unwrap_or("gilt") == "gilt" { c["theme"] = "hachiware".into(); } c["theme_v"] = 2.into(); save_cfg(&c); } }
    { let n = archive::mask_existing(&proto::data_dir()); if n > 0 { eprintln!("3.16: masked secrets in {n} old archive line(s)"); } } // 3.16
    restore_sessions(&sh); // 3.11
    // Does this claude have --advisor? (probe once; absent => omitted and noted on the session)
    { let sh = sh.clone(); std::thread::spawn(move || {
        let ok = Command::new("claude").arg("--help").stdin(Stdio::null()).creation_flags(NO_WINDOW).output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("--advisor")).unwrap_or(false);
        sh.lock().unwrap().advisor_supported = Some(ok); }); }
    // Sleep inhibition (spec 3.6): any session actively running => keep the system awake; otherwise normal.
    // SetThreadExecutionState(ES_CONTINUOUS) is per thread, so one dedicated thread owns it. Also refreshes git branches.
    { let sh = sh.clone(); std::thread::spawn(move || { let mut tick = 0u32; loop {
        let (want, branches): (bool, Vec<(u32, String)>) = { let st = sh.lock().unwrap(); (st.sessions.values().any(|s| s.state == "running"), if tick % 3 == 0 { st.sessions.values().map(|s| (s.id, s.cwd.clone())).collect() } else { vec![] }) };
        unsafe { SetThreadExecutionState(if want { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }); }
        { let mut st = sh.lock().unwrap(); if st.awake != want { st.awake = want; eprintln!("sleep inhibit: {want}"); } }
        for (id, cwd) in branches { let b = git_branch(&cwd); let mut st = sh.lock().unwrap(); if st.sessions.get(&id).map(|s| s.branch != b).unwrap_or(false) { st.sessions.get_mut(&id).unwrap().branch = b; push_session(&mut st, id); } }
        tick += 1; std::thread::sleep(Duration::from_secs(1));
    } }); }
    // 3.10 ports: every 3 s, TCP listeners owned by a session's process tree (its Claude Code child + its terminals' shells). Local only: netstat + a process snapshot.
    { let sh = sh.clone(); std::thread::spawn(move || loop {
        let roots: Vec<(u32, Vec<u32>)> = { let st = sh.lock().unwrap(); st.sessions.values().filter(|s| s.child.is_some() || !s.terms.is_empty()).map(|s| (s.id,
            s.child.iter().map(|c| c.id()).chain(s.terms.iter().filter_map(|t| st.terms.get(t)).map(|t| t.pty.pid())).filter(|p| *p != 0).collect())).collect() };
        let found = if roots.is_empty() { vec![] } else { listening_ports(&roots) };
        for (sid, ports) in found { let mut st = sh.lock().unwrap(); if let Some(s) = st.sessions.get_mut(&sid) { if s.ports != ports { s.ports = ports; push_session(&mut st, sid); } } }
        std::thread::sleep(Duration::from_secs(3)); }); }
    // 3.8 usage: refresh every 30 s on its own thread (changed transcripts only are re-read) and push to every client. Local files only.
    { let sh = sh.clone(); std::thread::spawn(move || loop {
        let v = usage_now(&sh); { let mut st = sh.lock().unwrap(); st.usage = v.clone(); broadcast(&mut st, v.to_string()); }
        std::thread::sleep(Duration::from_secs(30)); }); }
    // prod58 3.8: official percentages from the API, polled on its own thread (it may wait on curl / a claude self-refresh); a failed or stale poll clears them = local estimate
    { let sh = sh.clone(); std::thread::spawn(move || { let mut p = hachiware::usage_api::Poller::default(); let mut w = hachiware::usage_api::Real; loop {
        let o = p.poll(archive::now_epoch(), &mut w).map(|o| o.json());
        let changed = { let mut g = OFFICIAL.lock().unwrap(); let c = *g != o; *g = o; c };
        if changed { let v = usage_now(&sh); let mut st = sh.lock().unwrap(); st.usage = v.clone(); broadcast(&mut st, v.to_string()); }
        std::thread::sleep(Duration::from_secs(30)); } }); }
    // quit watcher
    { let sh = sh.clone(); std::thread::spawn(move || loop { if sh.lock().unwrap().quit { std::thread::sleep(Duration::from_millis(200)); std::process::exit(0); } std::thread::sleep(Duration::from_millis(100)); }); }
    eprintln!("hachiware-host listening on {}", proto::pipe_name());
    let sh2 = sh.clone();
    if let Err(e) = proto::serve(move |f| handle(&sh2, f)) { eprintln!("cannot serve (already running?): {e}"); std::process::exit(2); }
}
