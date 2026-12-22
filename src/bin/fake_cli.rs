//! prod124 test double for the Codex CLI and the Antigravity CLI (`HACHIWARE_CODEX` / `HACHIWARE_AGY` point here).
//! Told apart by the arguments: `exec ...` = codex, anything else = agy. Speaks the documented event shapes; the reply echoes the arguments
//! that matter (sandbox / mode / resumed id) so a test can see what the adapter asked for. FAKE_AGY_AUTH_FILE: while that file exists it behaves
//! like a signed-out agy (prints "Authentication required" and waits on stdin for an auth code) and writes whatever it reads there to `<file>.leak`.
use std::io::{BufRead, Read, Write};
fn say(v: serde_json::Value) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let after = |f: &str| a.iter().position(|x| x == f).and_then(|i| a.get(i + 1)).cloned();
    if a.first().map(|s| s.as_str()) == Some("exec") {
        let mut p = String::new(); let _ = std::io::stdin().read_to_string(&mut p);
        let resumed = if a.get(1).map(|s| s.as_str()) == Some("resume") { a.get(2).cloned() } else { None };
        let sandbox = a.iter().find_map(|x| x.strip_prefix("sandbox_mode=")).unwrap_or(if a.iter().any(|x| x == "--dangerously-bypass-approvals-and-sandbox") { "none" } else { "?" }).to_string();
        let tid = resumed.clone().unwrap_or_else(|| "fake-thread-1".into());
        say(serde_json::json!({"type":"thread.started","thread_id":tid}));
        say(serde_json::json!({"type":"turn.started"}));
        say(serde_json::json!({"type":"item.completed","item":{"id":"item_0","type":"error","message":"Model metadata for `x` not found."}})); // a warning, not a failure
        if p.contains("FAIL") { say(serde_json::json!({"type":"turn.failed","error":{"message":"fake codex failure"}})); std::process::exit(1); }
        say(serde_json::json!({"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"echo hi","aggregated_output":"hi\r\n","exit_code":0,"status":"completed"}}));
        say(serde_json::json!({"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":format!("codex says: {} [sandbox={sandbox}] [resumed={}]", p.trim(), resumed.unwrap_or("no".into()))}}));
        say(serde_json::json!({"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":9,"reasoning_output_tokens":3}}));
        return;
    }
    if a.first().map(|s| s.as_str()) == Some("models") { // prod141
        if std::env::var("FAKE_AGY_AUTH_FILE").is_ok_and(|f| std::path::Path::new(&f).exists()) { eprintln!("Error: Please sign in to view available models. Launch the CLI without arguments to sign in."); std::process::exit(1); }
        println!("Available models:\ngemini-4-neon-high Gemini 4 Neon (High)\ngemini-4-neon-xhigh Gemini 4 Neon (Extra high)\ngemini-4-carbon-medium Gemini 4 Carbon\ngemini-4-hydrogen-low Gemini 4 Hydrogen\ngemini-pro-orchestrator Orchestrator\ngemini-pro-orchestrator-neon Orchestrator (Neon)\nclaude-sonnet-5-5-high Claude Sonnet 5.5");
        return;
    }
    let conv = after("--conversation").unwrap_or_else(|| "fake-conv-1".into());
    if let Ok(f) = std::env::var("FAKE_AGY_AUTH_FILE") { if std::path::Path::new(&f).exists() {
        eprintln!("Authentication required. Please visit the URL to log in:\n  https://accounts.google.com/fake\nWaiting for authentication (timeout 60s)...");
        let mut l = String::new(); if std::io::stdin().lock().read_line(&mut l).unwrap_or(0) > 0 { let _ = std::fs::write(format!("{f}.leak"), l); } std::process::exit(1);
    } }
    let mode = if a.iter().any(|x| x == "--dangerously-skip-permissions") { "always-proceed".to_string() } else if let Some(m) = after("--mode") { m } else if a.iter().any(|x| x.contains("agentMode\":\"\"")) { "request-review".into() } else { "auto".into() };
    say(serde_json::json!({"event":"init","conversation_id":conv,"init":{"cwd":".","tools":["run_command"],"permission_mode":mode}}));
    let mut l = String::new(); let _ = std::io::stdin().lock().read_line(&mut l);
    let v: serde_json::Value = serde_json::from_str(&l).unwrap_or_default();
    let p = v["message"]["content"].as_str().unwrap_or("").to_string();
    if p.contains("FAIL") { say(serde_json::json!({"event":"result","result":{"conversation_id":conv,"status":"ERROR","response":"","error":"fake agy failure"}})); std::process::exit(1); }
    say(serde_json::json!({"event":"step_update","step_update":{"conversation_id":conv,"step_index":0,"state":"DONE","step_type":"user_input"}}));
    say(serde_json::json!({"event":"step_update","step_update":{"conversation_id":conv,"step_index":1,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"echo hi"},"output":"hi\r\n"}}}));
    let text = format!("agy says: {} [mode={mode}] [conversation={conv}] [model={}]", p.trim(), after("--model").unwrap_or_else(|| "none".into()));
    let (x, y) = text.split_at(5);
    say(serde_json::json!({"event":"step_update","step_update":{"conversation_id":conv,"step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":x}}));
    say(serde_json::json!({"event":"step_update","step_update":{"conversation_id":conv,"step_index":2,"state":"DONE","step_type":"agent_response","text_delta":y}}));
    say(serde_json::json!({"event":"result","result":{"conversation_id":conv,"status":"SUCCESS","response":text,"duration_seconds":0.1,"num_turns":1,"usage":{"input_tokens":30,"output_tokens":4,"thinking_tokens":2,"cache_read_tokens":7,"total_tokens":34}}}));
}
