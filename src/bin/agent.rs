//! hachiware-agent: runs one CLI-agent adapter (src/agents.rs) as a child of the host, speaking Claude Code's stream-json on stdin / stdout.
//! `hachiware-agent --agent opencode|codex|antigravity [--model M] [--permission-mode P] [--resume SID [--fork-session]]`
//! stdin : {"type":"user","message":{"role":"user","content":"..."}} per line (the host's send format)
//! stdout: system/init, assistant, user/tool_result and one result per turn. It stays alive between turns (stdout closing = the session is over).
use hachiware::agents::{agent_result, agy_args, agy_mode_ok, agy_translate, codex_args, codex_translate, opencode_api_translate, opencode_args, opencode_asks, opencode_model_ref, opencode_permission_env, opencode_reply_from_response, opencode_result, opencode_translate, Agent, OcTurn};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::os::windows::process::CommandExt;

fn user_text(v: &Value) -> String { match &v["message"]["content"] { Value::String(s) => s.clone(), Value::Array(a) => a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n"), _ => String::new() } }
fn out(v: &Value) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let Some(agent) = Agent::from_name(&flag("--agent").unwrap_or_default()).filter(|a| a.is_adapter()) else { eprintln!("hachiware-agent: --agent opencode|codex|antigravity"); std::process::exit(2) };
    let model = flag("--model").unwrap_or_default(); // prod138: empty = the CLI's own configured model, for every agent (no model is forced any more)
    let perm = flag("--permission-mode").unwrap_or_else(|| "default".into());
    let mut sid = flag("--resume").unwrap_or_default();
    let mut fork = !sid.is_empty() && args.iter().any(|a| a == "--fork-session"); // only the first turn forks; afterwards the new session id is used
    let init = |sid: &str| { let mut v = json!({"type":"system","subtype":"init","agent":agent.name(),"model":model,"permissionMode":perm}); if !sid.is_empty() { v["session_id"] = sid.into(); } out(&v); };
    init(if fork { "" } else { &sid }); // a fork has no id of its own until opencode answers
    if agent != Agent::OpenCode { return cli_mode(agent, &perm, &model, sid, fork, &init); } // prod124
    let bin = std::env::var("HACHIWARE_OPENCODE").unwrap_or_else(|_| "opencode.cmd".into()); // the npm shim is a .cmd on Windows
    if opencode_asks(&perm) { return serve_mode(&bin, &model, &perm, sid, fork, &init); } // prod122: modes that can ask are driven through a private `opencode serve`
    let stdin = std::io::stdin();
    for l in stdin.lock().lines() {
        let Ok(l) = l else { break };
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        if v["type"] != "user" { continue; }
        let text = user_text(&v);
        let t0 = std::time::Instant::now();
        let mut t = OcTurn::default(); let mut note = String::new();
        let mut cmd = Command::new(&bin); cmd.args(opencode_args(&model, &sid, fork, &perm));
        if let Ok(d) = std::env::current_dir() { cmd.env("PWD", d); } // OpenCode takes its folder from $PWD when set (a host started from a shell carries that shell's) - without this it worked in the wrong folder
        if let Some(c) = opencode_permission_env(&perm) { cmd.env("OPENCODE_CONFIG_CONTENT", c); } // without this OpenCode would run shell / edits unasked
        let child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x0800_0000).spawn();
        let ok = match child {
            Err(e) => { note = format!("opencode を起動できません: {e}"); false }
            Ok(mut c) => {
                if let Some(mut w) = c.stdin.take() { let _ = w.write_all(text.as_bytes()); } // dropped here = EOF = the prompt is complete
                let mut told = false;
                for line in BufReader::new(c.stdout.take().unwrap()).lines() {
                    let Ok(line) = line else { break };
                    let before = t.sid.clone();
                    for ev in opencode_translate(&line, &mut t) { out(&ev); }
                    if t.sid != before && t.sid != sid && !told { told = true; init(&t.sid); } // the session id becomes known (new / forked session)
                }
                c.wait().map(|s| s.success()).unwrap_or(false)
            }
        };
        if !t.sid.is_empty() { sid = t.sid.clone(); fork = false; }
        out(&opencode_result(&t, ok, &note, t0.elapsed().as_millis() as u64));
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// prod122: permission questions answered from the screen.
// `opencode run` auto-rejects every ask on its own client side, so for 毎回確認 / 編集は自動 the adapter runs ONE private `opencode serve`
// (a child of this process = inside the host's Job Object) and drives it over its HTTP API: POST the prompt, read the SSE stream, and turn
// each `permission.asked` into a Claude-dialect `control_request`. The HOST (which the human answers through) writes the `control_response`
// on our stdin; only that is relayed to .../permission/{id}/reply. Nothing the model runs can reach the reply: the serve's password is
// generated by the serve itself, read from its stdout, kept in this process's memory and never put in an environment variable.
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::net::TcpStream;
use std::process::Child;
use std::sync::mpsc;
use std::time::Duration;

enum Msg { In(Value), InEnd, Ev(Value), SseEnd }

fn b64(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { if i <= c.len() { o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char) } else { o.push('=') } }
    }
    o
}

struct Serve { child: Child, port: u16, auth: String }
impl Serve {
    fn stop(&mut self) { // the .cmd shim starts opencode.exe as a grandchild: kill the whole tree (this process's own child only)
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &self.child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x0800_0000).status();
        let _ = self.child.kill(); let _ = self.child.wait();
    }
    /// One request, HTTP/1.0 + Connection: close (the serve then answers un-chunked). Returns (status, body).
    fn http(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, String), String> {
        let mut c = TcpStream::connect(("127.0.0.1", self.port)).map_err(|e| e.to_string())?;
        c.set_read_timeout(Some(Duration::from_secs(60))).ok();
        let b = body.map(|v| v.to_string()).unwrap_or_default();
        let req = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Basic {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", self.auth, b.len());
        c.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut raw = Vec::new(); c.read_to_end(&mut raw).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, rest) = text.split_once("\r\n\r\n").ok_or("bad response")?;
        let code = head.split_whitespace().nth(1).and_then(|x| x.parse().ok()).ok_or("bad status")?;
        Ok((code, rest.to_string()))
    }
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let (code, b) = self.http(method, path, body)?;
        if code >= 300 { return Err(format!("opencode serve {path}: HTTP {code} {}", b.chars().take(200).collect::<String>())); }
        Ok(serde_json::from_str(&b).unwrap_or(Value::Null))
    }
}

/// Start the private serve, wait until it listens, and open the event stream (events -> `tx`). Err = a message for the user.
fn start_serve(bin: &str, perm: &str, tx: &mpsc::Sender<Msg>) -> Result<Serve, String> {
    let mut cmd = Command::new(bin); cmd.args(["serve", "--hostname", "127.0.0.1", "--port", "0"]).env_remove("OPENCODE_SERVER_PASSWORD");
    if let Ok(d) = std::env::current_dir() { cmd.env("PWD", d); }
    if let Some(c) = opencode_permission_env(perm) { cmd.env("OPENCODE_CONFIG_CONTENT", c); } // the serve enforces it: the asks are the serve's, not the client's
    // the serve (and the .cmd shim's opencode.exe under it) lives in a job that dies with THIS process: the host ends a session by TerminateProcess on the adapter
    let job = hachiware::proto::AgentJob::new(); if !job.kill_on_close() { return Err("job object を設定できません".into()); }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = job.spawn_child(&mut cmd, 0x0800_0000).map_err(|e| format!("opencode を起動できません: {e}"))?;
    std::mem::forget(job); // never closed on purpose: the handle goes away with the process, which is what kills the serve
    let so = child.stdout.take().unwrap();
    let (ltx, lrx) = mpsc::channel::<(Option<u16>, Option<String>)>();
    std::thread::spawn(move || for l in BufReader::new(so).lines() { // keeps draining afterwards so the serve never blocks on a full pipe
        let Ok(l) = l else { break };
        let port = l.split("http://127.0.0.1:").nth(1).and_then(|r| r.trim().trim_end_matches('/').parse().ok());
        let pw = l.split("server password ").nth(1).map(|p| p.trim().to_string());
        if port.is_some() || pw.is_some() { let _ = ltx.send((port, pw)); }
    });
    let (mut port, mut pw) = (None, None); let t0 = std::time::Instant::now();
    while (port.is_none() || pw.is_none()) && t0.elapsed() < Duration::from_secs(45) {
        if let Ok((p, w)) = lrx.recv_timeout(Duration::from_millis(500)) { port = port.or(p); pw = pw.or(w); }
    }
    let (Some(port), Some(pw)) = (port, pw) else { let _ = child.kill(); return Err("opencode serve が起動しませんでした".into()) };
    let mut sv = Serve { child, port, auth: b64(format!("opencode:{pw}").as_bytes()) };
    // event stream: its own connection, filtered by the main loop
    let (rtx, rrx) = mpsc::channel::<()>();
    let (p, a, tx2) = (sv.port, sv.auth.clone(), tx.clone());
    std::thread::spawn(move || {
        let Ok(mut c) = TcpStream::connect(("127.0.0.1", p)) else { let _ = tx2.send(Msg::SseEnd); return };
        let _ = c.write_all(format!("GET /api/event HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Basic {a}\r\nConnection: close\r\n\r\n").as_bytes());
        let mut r = BufReader::new(c); let mut l = String::new(); let mut in_body = false;
        loop {
            l.clear();
            if r.read_line(&mut l).unwrap_or(0) == 0 { break; }
            if !in_body { if l.trim().is_empty() { in_body = true; } continue; }
            let Some(j) = l.strip_prefix("data:") else { continue };
            let Ok(v) = serde_json::from_str::<Value>(j.trim()) else { continue };
            if v["type"] == "server.connected" { let _ = rtx.send(()); }
            if tx2.send(Msg::Ev(v)).is_err() { return; }
        }
        let _ = tx2.send(Msg::SseEnd);
    });
    if rrx.recv_timeout(Duration::from_secs(15)).is_err() { sv.stop(); return Err("opencode serve のイベント接続に失敗しました".into()); }
    Ok(sv)
}

struct Active { t: OcTurn, tools: HashMap<String, String>, t0: std::time::Instant, asks: HashMap<String, String> }

fn serve_mode(bin: &str, model: &str, perm: &str, mut sid: String, mut fork: bool, init: &dyn Fn(&str)) {
    let (tx, rx) = mpsc::channel::<Msg>();
    let txi = tx.clone();
    std::thread::spawn(move || { for l in std::io::stdin().lock().lines() { let Ok(l) = l else { break }; if let Ok(v) = serde_json::from_str::<Value>(&l) { if txi.send(Msg::In(v)).is_err() { return; } } } let _ = txi.send(Msg::InEnd); });
    let mut serve: Option<Serve> = None;
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut act: Option<Active> = None;
    let fail = |msg: &str| out(&opencode_result(&OcTurn { error: Some(msg.to_string()), ..Default::default() }, false, msg, 0));
    loop {
        // start the next prompt when idle
        if act.is_none() {
            if let Some(text) = queue.pop_front() {
                let r = (|| -> Result<(), String> {
                    if serve.is_none() { serve = Some(start_serve(bin, perm, &tx)?); }
                    let sv = serve.as_ref().unwrap();
                    if sid.is_empty() || fork {
                        let r = if fork { sv.call("POST", &format!("/api/session/{sid}/fork"), Some(&json!({})))? } else { sv.call("POST", "/api/session", Some(&if model.is_empty() { json!({}) } else { json!({"model": opencode_model_ref(model)}) }))? };
                        sid = r["data"]["id"].as_str().ok_or("opencode: session id missing")?.to_string(); fork = false; init(&sid);
                    }
                    if !model.is_empty() { let _ = sv.call("POST", &format!("/api/session/{sid}/model"), Some(&json!({"model": opencode_model_ref(model)}))); } // an explicit pick, also for a resumed session; none = opencode's own configured model
                    sv.call("POST", &format!("/api/session/{sid}/prompt"), Some(&json!({"text": text})))?; Ok(())
                })();
                match r { Ok(()) => act = Some(Active { t: OcTurn { sid: sid.clone(), ..Default::default() }, tools: HashMap::new(), t0: std::time::Instant::now(), asks: HashMap::new() }), Err(e) => fail(&e) }
                continue;
            }
        }
        let m = match rx.recv_timeout(Duration::from_secs(2)) { Ok(m) => m, Err(mpsc::RecvTimeoutError::Timeout) => {
            if let (Some(sv), Some(_)) = (serve.as_mut(), act.as_ref()) { if sv.child.try_wait().ok().flatten().is_some() { act = None; fail("opencode serve が終了しました"); } }
            continue } Err(_) => break };
        match m {
            Msg::InEnd => break,
            Msg::SseEnd => { if act.take().is_some() { fail("opencode serve との接続が切れました"); } }
            Msg::In(v) => match v["type"].as_str().unwrap_or("") {
                "user" => queue.push_back(user_text(&v)),
                "control_response" => if let (Some(a), Some(sv), Some((id, body))) = (act.as_mut(), serve.as_ref(), opencode_reply_from_response(&v)) {
                    // only an ask this adapter itself announced can be answered
                    if let Some(ses) = a.asks.remove(&id) { let _ = sv.call("POST", &format!("/api/session/{ses}/permission/{id}/reply"), Some(&body)); }
                },
                _ => {}
            },
            Msg::Ev(e) => if let Some(a) = act.as_mut() {
                let o = opencode_api_translate(&e, &sid, &mut a.t, &mut a.tools);
                if let Some((id, ses)) = o.ask { a.asks.insert(id, ses); }
                for ev in &o.events { out(ev); }
                if let Some(end) = o.end { let a = act.take().unwrap(); out(&opencode_result(&a.t, end.is_ok(), "", a.t0.elapsed().as_millis() as u64)); }
            },
        }
    }
    if let Some(mut sv) = serve { sv.stop(); }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// prod124: Codex CLI / Antigravity CLI, one process per turn (resumed by the session id each reports). Neither can ask from the screen
// (codex exec auto-rejects approvals, agy headless soft-denies them) - the permission mode is enforced up front by the arguments.
// Everything the model could run lives in a job that dies with this adapter (the host ends a session by TerminateProcess on it).
fn cli_bin(agent: Agent) -> String {
    if agent == Agent::Codex { return std::env::var(hachiware::agents::CODEX_ENV).unwrap_or_else(|_| "codex.cmd".into()); } // the npm shim is a .cmd on Windows
    std::env::var(hachiware::agents::AGY_ENV).ok().or_else(|| std::env::var("LOCALAPPDATA").ok().map(|d| format!("{d}\\agy\\bin\\agy.exe")).filter(|p| std::path::Path::new(p).exists())).unwrap_or_else(|| "agy.exe".into())
}

fn cli_mode(agent: Agent, perm: &str, model: &str, mut sid: String, mut fork: bool, init: &dyn Fn(&str)) {
    let (bin, name) = (cli_bin(agent), agent.name());
    let job = hachiware::proto::AgentJob::new();
    if !job.kill_on_close() { out(&agent_result(name, &OcTurn::default(), false, "job object を設定できません", 0)); return; }
    let fail = |msg: &str| out(&agent_result(name, &OcTurn { error: Some(msg.to_string()), ..Default::default() }, false, msg, 0));
    for l in std::io::stdin().lock().lines() {
        let Ok(l) = l else { break };
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        if v["type"] != "user" { continue; }
        let text = user_text(&v); let t0 = std::time::Instant::now();
        if agent == Agent::Antigravity && fork { fail("Antigravity は会話の分岐に対応していません（agy にその機能がありません）"); continue; }
        let mut t = OcTurn { tag: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis().to_string()).unwrap_or_default(), sid: sid.clone(), ..Default::default() };
        let mut cmd = Command::new(&bin);
        cmd.args(if agent == Agent::Codex { codex_args(model, &sid, fork, perm) } else { agy_args(model, &sid, perm) });
        if let Ok(d) = std::env::current_dir() { cmd.env("PWD", d); }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(if agent == Agent::Codex { Stdio::null() } else { Stdio::piped() });
        let mut note = String::new();
        let ok = match job.spawn_child(&mut cmd, 0x0800_0000) {
            Err(e) => { note = format!("{name} を起動できません: {e}"); false }
            Ok(mut c) => {
                let mut told = false;
                let sidu = |t: &OcTurn, told: &mut bool| if !t.sid.is_empty() && t.sid != sid && !*told { *told = true; init(&t.sid); };
                if agent == Agent::Codex {
                    if let Some(mut w) = c.stdin.take() { let _ = w.write_all(text.as_bytes()); } // dropped = EOF = the prompt is complete
                    for line in BufReader::new(c.stdout.take().unwrap()).lines() {
                        let Ok(line) = line else { break };
                        for ev in codex_translate(&line, &mut t) { out(&ev); }
                        sidu(&t, &mut told);
                    }
                } else {
                    // agy without a login waits on stdin for an auth code: the prompt must NOT be written before agy has said it is ready (init)
                    let (tx, rx) = mpsc::channel::<(bool, Option<String>)>(); // (is_stdout, line); None = stdout closed
                    let (so, se, tx2) = (c.stdout.take().unwrap(), c.stderr.take().unwrap(), tx.clone());
                    std::thread::spawn(move || { for l in BufReader::new(so).lines() { let Ok(l) = l else { break }; if tx.send((true, Some(l))).is_err() { return; } } let _ = tx.send((true, None)); });
                    std::thread::spawn(move || for l in BufReader::new(se).lines() { let Ok(l) = l else { break }; if tx2.send((false, Some(l))).is_err() { return; } });
                    let (mut sent, mut last_err) = (false, String::new()); // `sent` = the prompt was written (only after init passed the mode check)
                    let mut stdin = c.stdin.take();
                    let send = |stdin: &mut Option<std::process::ChildStdin>| { if let Some(mut w) = stdin.take() { let _ = writeln!(w, "{}", json!({"event":"user","message":{"content":text}})); } }; // dropping stdin afterwards = the process ends after this turn
                    let start = std::time::Instant::now();
                    'rd: loop {
                        let wait = if sent { Duration::from_secs(3600) } else { Duration::from_secs(15).saturating_sub(start.elapsed()).max(Duration::from_millis(1)) };
                        match rx.recv_timeout(wait) {
                            Err(mpsc::RecvTimeoutError::Timeout) => { if sent { break } let _ = c.kill(); let m = "Antigravity が15秒以内に起動の応答（init）を返さなかったため、プロンプトを渡さず中止しました".to_string(); t.error = Some(m.clone()); note = m; break 'rd } // fail closed: no init = no prompt
                            Err(_) => break,
                            Ok((_, None)) => break 'rd,
                            Ok((is_out, Some(line))) => {
                                if line.contains("Authentication required") && !sent { let _ = c.kill(); note = "Antigravity にログインしていません。ターミナルで agy を一度起動して Google アカウントでログインしてください".into(); t.error = Some(note.clone()); break 'rd; }
                                if !is_out { last_err = line; continue; }
                                for ev in agy_translate(&line, &mut t) { out(&ev); }
                                sidu(&t, &mut told);
                                if !sent && serde_json::from_str::<Value>(&line).is_ok_and(|v| v["event"] == "init") {
                                    if !agy_mode_ok(perm, &t.mode) { let _ = c.kill(); let m = format!("Antigravity が選択中の権限より緩いモード（{}）で起動したため中止しました", t.mode); t.error = Some(m.clone()); note = m; break 'rd; }
                                    send(&mut stdin); sent = true;
                                }
                            }
                        }
                    }
                    if note.is_empty() { note = last_err; }
                }
                c.wait().map(|s| s.success()).unwrap_or(false)
            }
        };
        if !t.sid.is_empty() { sid = t.sid.clone(); fork = false; }
        out(&agent_result(name, &t, ok, &note, t0.elapsed().as_millis() as u64));
    }
}
