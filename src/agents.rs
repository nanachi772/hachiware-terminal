//! prod119: CLI agent adapters.
//! The host and the UI speak one dialect: Claude Code's stream-json (system/init, assistant, user/tool_result, result).
//! Every other CLI agent gets a small adapter that turns ITS output into that dialect; `hachiware-agent` (src/bin/agent.rs)
//! runs one adapter as a child process, so the host's spawn / history / queue / resume / kill path stays unchanged.
//! To add an agent: add a variant to `Agent`, its arg builder and its `translate` function here, and a branch in agent.rs.
use serde_json::{json, Value};

pub const OPENCODE_DEFAULT_MODEL: &str = "opencode/deepseek-v4.1-flash-free";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Agent { Claude, OpenCode, Codex, Antigravity }
impl Agent {
    pub fn from_name(s: &str) -> Option<Agent> { match s { "claude" | "" => Some(Agent::Claude), "opencode" => Some(Agent::OpenCode), "codex" => Some(Agent::Codex), "antigravity" => Some(Agent::Antigravity), _ => None } }
    pub fn name(self) -> &'static str { match self { Agent::Claude => "claude", Agent::OpenCode => "opencode", Agent::Codex => "codex", Agent::Antigravity => "antigravity" } }
    /// Runs through `hachiware-agent` (everything except Claude Code itself).
    pub fn is_adapter(self) -> bool { self != Agent::Claude }
}

/// What one OpenCode turn (one `opencode run`) has produced so far.
#[derive(Default, Debug)]
pub struct OcTurn { pub sid: String, pub last_text: String, pub error: Option<String>, pub input: u64, pub output: u64, pub reasoning: u64, pub cache_read: u64, pub cost: f64,
    /// prod124: `tag` makes tool ids unique across turns (Codex numbers items item_0.. per turn); `buf` collects an Antigravity reply that arrives in fragments; `mode` is what agy says it started in
    pub tag: String, pub buf: String, pub mode: String }

/// `opencode run` arguments for one turn (the prompt goes in on stdin, so no quoting problem).
/// Permission mapping (OpenCode's `run` cannot ask; see report-prod119.md): bypassPermissions -> --auto, plan -> its read-only `plan` agent;
/// default / acceptEdits are made restrictive by `opencode_permission_env` (OpenCode itself allows shell and edits unless told to ask).
pub fn opencode_args(model: &str, sid: &str, fork: bool, perm: &str) -> Vec<String> {
    // --standalone: a private server inside our process tree (the shared background service is outside the host's Job Object and could not be stopped with the session)
    let mut a: Vec<String> = ["run", "--standalone", "--format", "json"].map(String::from).to_vec();
    if !model.is_empty() { a.push("-m".into()); a.push(model.into()); }
    if !sid.is_empty() { a.push("-s".into()); a.push(sid.into()); if fork { a.push("--fork".into()); } }
    match perm { "bypassPermissions" => a.push("--auto".into()), "plan" => { a.push("--agent".into()); a.push("plan".into()); } _ => {} }
    a
}

/// OPENCODE_CONFIG_CONTENT for the turn: "ask" in a non-interactive `run` = auto-rejected, so the tool row shows as failed and nothing runs.
/// 毎回確認 (default): shell, file edits and web fetches are refused; 編集は自動 (acceptEdits): only edits are allowed. Merged over the user's own opencode config.
pub fn opencode_permission_env(perm: &str) -> Option<String> {
    let p = match perm { "default" | "" => json!({"bash":"ask","edit":"ask","webfetch":"ask"}), "acceptEdits" => json!({"bash":"ask","webfetch":"ask"}), _ => return None };
    Some(json!({"permission": p}).to_string())
}

/// One line of `opencode run --format json` -> zero or more Claude-dialect events. Pure (the tests feed captured output).
pub fn opencode_translate(line: &str, t: &mut OcTurn) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
    if let Some(s) = v["sessionID"].as_str() { if !s.is_empty() { t.sid = s.to_string(); } }
    let p = &v["part"];
    match v["type"].as_str().unwrap_or("") {
        "text" => { let x = p["text"].as_str().unwrap_or(""); if x.is_empty() { return vec![]; } t.last_text = x.to_string();
            vec![json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":x}]}})] }
        "tool_use" => {
            let st = &p["state"]; let id = p["id"].as_str().or_else(|| p["partID"].as_str()).unwrap_or("tool");
            let failed = st["status"] == "error";
            let content = if failed { st["error"].as_str().unwrap_or("error") } else { st["output"].as_str().unwrap_or("") };
            vec![json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":p["tool"].as_str().unwrap_or("tool"),"input":st["input"]}]}}),
                 json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":failed}]}})]
        }
        "step_finish" => { let k = &p["tokens"]; let n = |x: &Value| x.as_u64().unwrap_or(0);
            t.input += n(&k["input"]); t.output += n(&k["output"]); t.reasoning += n(&k["reasoning"]); t.cache_read += n(&k["cache"]["read"]); t.cost += p["cost"].as_f64().unwrap_or(0.0); vec![] }
        "error" => { t.error = Some(v["error"]["message"].as_str().or_else(|| v["error"]["data"]["message"].as_str()).unwrap_or("opencode error").to_string()); vec![] }
        _ => vec![],
    }
}

/// The turn's closing event. `exit_ok`: the opencode process exited 0. Usage is OpenCode's own count (from step_finish), never Claude's.
pub fn opencode_result(t: &OcTurn, exit_ok: bool, fail_note: &str, dur_ms: u64) -> Value { agent_result("opencode", t, exit_ok, fail_note, dur_ms) }
pub fn agent_result(agent: &str, t: &OcTurn, exit_ok: bool, fail_note: &str, dur_ms: u64) -> Value {
    let err = t.error.clone().or_else(|| if exit_ok { None } else { Some(if fail_note.is_empty() { format!("{agent} が異常終了しました") } else { fail_note.to_string() }) });
    json!({"type":"result","subtype": if err.is_some() { "error_during_execution" } else { "success" }, "is_error": err.is_some(),
        "result": err.clone().unwrap_or_else(|| t.last_text.clone()), "duration_ms": dur_ms, "total_cost_usd": t.cost, "session_id": t.sid,
        "usage": {"agent":agent,"input_tokens":t.input,"output_tokens":t.output,"reasoning_tokens":t.reasoning,"cache_read_input_tokens":t.cache_read}})
}

// ---------------------------------------------------------------------------------------------------------------------------------
// prod122: permission questions answered from the screen. For the modes that can ask (毎回確認 / 編集は自動) the adapter drives a PRIVATE
// `opencode serve` over its HTTP API (`opencode run` auto-rejects every ask on the client side - there is no way to answer it there).
// The events below are the serve's SSE events (GET /api/event). A `permission.asked` becomes a Claude-dialect `control_request`
// (can_use_tool), which the host already shows as 承認待ち and answers with a `control_response`; the adapter relays that to
// POST /api/session/{sid}/permission/{id}/reply. The model never sees the serve's password (it is not in any environment variable).

/// Modes in which OpenCode may ask. bypassPermissions (--auto) and plan (read-only agent) stay on `opencode run`, byte-identical to prod119.
pub fn opencode_asks(perm: &str) -> bool { matches!(perm, "default" | "" | "acceptEdits") }

/// "provider/model#variant" -> (providerID, id, variant). Only the first `/` splits (`sakura/preview/X` -> `sakura`, `preview/X`).
pub fn opencode_model_ref(m: &str) -> Value {
    let (m, variant) = match m.split_once('#') { Some((a, v)) => (a, v), None => (m, "") };
    let (prov, id) = m.split_once('/').unwrap_or(("opencode", m));
    let mut r = json!({"providerID": prov, "id": id}); if !variant.is_empty() { r["variant"] = variant.into(); } r
}

/// What one serve SSE event means for the adapter.
#[derive(Default, Debug)]
pub struct ApiOut {
    pub events: Vec<Value>,
    /// permission.asked: (permission id, the session it belongs to) - the reply endpoint needs both
    pub ask: Option<(String, String)>,
    /// the turn is over: Ok(()) or Err(message)
    pub end: Option<Result<(), String>>,
}

/// `permission.asked` -> the Claude-dialect permission request (the host / UI render it as the usual approval card).
/// tool_name is OpenCode's action (shell / edit / webfetch); input carries what is about to happen. No `permission_suggestions` -> no "always" button.
pub fn opencode_permission_request(d: &Value, called: Option<&Value>) -> Value {
    let res: Vec<&str> = d["resources"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let action = d["action"].as_str().unwrap_or("permission");
    // What the card shows must be what will run: prefer the tool call's own input (the exact command / path / url) over `resources`,
    // which are OpenCode's parsed patterns (a piped or redirected command is split into pieces there).
    let c = |k: &str| called.and_then(|v| v[k].as_str()).map(String::from);
    let mut input = json!({});
    match action {
        "shell" => input["command"] = c("command").unwrap_or_else(|| res.join("
")).into(),
        "webfetch" => input["url"] = c("url").unwrap_or_else(|| res.join("
")).into(),
        "edit" => input["path"] = c("path").or_else(|| c("filePath")).unwrap_or_else(|| res.join("
")).into(),
        _ => { input["action"] = action.into(); input["resources"] = res.join("
").into(); if let Some(v) = called { input["tool_input"] = v.clone(); } } // unknown action: labelled, never shown as a path
    }
    if called.is_some() && action != "edit" { input["resources"] = res.join("
").into(); }
    if let Some(p) = d["metadata"]["files"][0]["patch"].as_str() { input["patch"] = p.into(); }
    json!({"type":"control_request","request_id":d["id"],"request":{"subtype":"can_use_tool","tool_name":action,"input":input,"permission_suggestions":[]}})
}

/// One SSE event (`{"type":..,"data":{..}}`) -> adapter actions. `sid` = the session of the running turn; `tools` remembers tool names by call id.
/// Pure: the tests feed events captured from a real serve.
pub fn opencode_api_translate(ev: &Value, sid: &str, t: &mut OcTurn, tools: &mut std::collections::HashMap<String, String>) -> ApiOut {
    let d = &ev["data"]; let mut o = ApiOut::default();
    let ty = ev["type"].as_str().unwrap_or("");
    if ty == "permission.asked" { // asks of any session (a sub-agent's too) belong to this private serve
        o.ask = Some((d["id"].as_str().unwrap_or("").to_string(), d["sessionID"].as_str().unwrap_or(sid).to_string()));
        let called = d["source"]["id"].as_str().and_then(|i| tools.remove(&format!("in:{i}"))).and_then(|x| serde_json::from_str::<Value>(&x).ok()); // used once; ids come from the model, so the card also lists OpenCode's own `resources` to expose any mismatch
        o.events.push(opencode_permission_request(d, called.as_ref())); return o;
    }
    if d["sessionID"].as_str() != Some(sid) { return o; }
    let id = d["id"].as_str().unwrap_or("tool").to_string();
    match ty {
        "session.tool.input.started" => { tools.insert(id, d["name"].as_str().unwrap_or("tool").to_string()); }
        "session.tool.called" => { tools.insert(format!("in:{id}"), d["input"].to_string()); o.events.push(json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":tools.get(&id).map(|s| s.as_str()).unwrap_or("tool"),"input":d["input"]}]}})) }
        "session.tool.success" | "session.tool.failed" => {
            let failed = ty == "session.tool.failed";
            let content = if failed { d["error"]["message"].as_str().unwrap_or("error").to_string() } else { d["content"].as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default() };
            o.events.push(json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":failed}]}}));
        }
        "session.text.ended" => { let x = d["text"].as_str().unwrap_or(""); if !x.is_empty() { t.last_text = x.to_string(); o.events.push(json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":x}]}})); } }
        "session.step.ended" => { let k = &d["tokens"]; let n = |x: &Value| x.as_u64().unwrap_or(0);
            t.input += n(&k["input"]); t.output += n(&k["output"]); t.reasoning += n(&k["reasoning"]); t.cache_read += n(&k["cache"]["read"]); t.cost += d["cost"].as_f64().unwrap_or(0.0); }
        "session.execution.succeeded" => o.end = Some(Ok(())),
        "session.execution.failed" => { let m = d["error"]["message"].as_str().unwrap_or("opencode error").to_string(); t.error = Some(m.clone()); o.end = Some(Err(m)); }
        _ => {}
    }
    o
}

/// The host's `control_response` -> (permission id, reply body for POST .../reply). allow -> "once"; anything else (deny, malformed) -> "reject".
pub fn opencode_reply_from_response(v: &Value) -> Option<(String, Value)> {
    let r = &v["response"]; let id = r["request_id"].as_str()?.to_string();
    if r["response"]["behavior"] == "allow" { Some((id, json!({"decision":"once"}))) }
    else { Some((id, json!({"decision":"reject","message": r["response"]["message"].as_str().unwrap_or("denied from HACHIWARE")}))) }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// prod124: Codex CLI and Antigravity CLI. Both are driven one turn at a time (a process per turn, resumed by session id) and neither can ASK
// from the screen: `codex exec` auto-rejects approvals and `agy` in headless mode soft-denies them (see report-prod124.md). So the permission
// mode is mapped to what each CLI can enforce up front, never shown as a question.

pub const CODEX_ENV: &str = "HACHIWARE_CODEX";
pub const AGY_ENV: &str = "HACHIWARE_AGY";

/// `codex exec` arguments for one turn; the prompt goes in on stdin (`-`). `-c` overrides are used for the sandbox because `exec resume` / `exec fork` have no `-s`.
/// 毎回確認 / 計画 -> read-only sandbox; 編集は自動 -> workspace-write (Codex cannot limit shell writes to edits only); bypass -> no sandbox. Approval is always "never" (exec cannot ask).
pub fn codex_args(model: &str, sid: &str, fork: bool, perm: &str) -> Vec<String> {
    let mut a: Vec<String> = vec!["exec".into()];
    if !sid.is_empty() { a.push(if fork { "fork" } else { "resume" }.into()); a.push(sid.into()); }
    a.extend(["--json", "--skip-git-repo-check", "-c", "approval_policy=never"].map(String::from));
    if !model.is_empty() { a.push("-m".into()); a.push(model.into()); }
    match perm { "bypassPermissions" => a.push("--dangerously-bypass-approvals-and-sandbox".into()),
        "acceptEdits" => { a.push("-c".into()); a.push("sandbox_mode=workspace-write".into()); }
        _ => { a.push("-c".into()); a.push("sandbox_mode=read-only".into()); } }
    a.push("-".into()); a
}

/// One line of `codex exec --json` -> Claude-dialect events. Only `turn.failed` is an error: top-level `error` lines ("Reconnecting...") and
/// `item.completed` of type "error" (warnings such as "Model metadata not found") are noise. Pure.
pub fn codex_translate(line: &str, t: &mut OcTurn) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
    let n = |x: &Value| x.as_u64().unwrap_or(0);
    match v["type"].as_str().unwrap_or("") {
        "thread.started" => { if let Some(s) = v["thread_id"].as_str() { t.sid = s.to_string(); } vec![] }
        "turn.completed" => { let u = &v["usage"]; t.input += n(&u["input_tokens"]); t.output += n(&u["output_tokens"]); t.reasoning += n(&u["reasoning_output_tokens"]); t.cache_read += n(&u["cached_input_tokens"]); vec![] }
        "turn.failed" => { t.error = Some(v["error"]["message"].as_str().unwrap_or("codex error").to_string()); vec![] }
        "item.completed" => {
            let i = &v["item"]; let id = format!("cx{}-{}", t.tag, i["id"].as_str().unwrap_or("item"));
            let tool = |name: &str, input: Value, content: String, failed: bool| vec![
                json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}),
                json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":failed}]}})];
            match i["type"].as_str().unwrap_or("") {
                "agent_message" => { let x = i["text"].as_str().unwrap_or(""); if x.is_empty() { return vec![]; } t.last_text = x.to_string();
                    vec![json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":x}]}})] }
                "command_execution" => { let failed = i["status"] != "completed" || i["exit_code"].as_i64().is_some_and(|c| c != 0);
                    tool("shell", json!({"command": i["command"]}), i["aggregated_output"].as_str().unwrap_or("").to_string(), failed) }
                "file_change" => { let ch: Vec<String> = i["changes"].as_array().into_iter().flatten().map(|c| format!("{} {}", c["kind"].as_str().unwrap_or("update"), c["path"].as_str().unwrap_or(""))).collect();
                    tool("edit", json!({"path": i["changes"][0]["path"], "changes": ch}), ch.join("\n"), i["status"] == "failed") }
                "mcp_tool_call" => { let err = i["error"]["message"].as_str().map(String::from);
                    tool(&format!("{}.{}", i["server"].as_str().unwrap_or("mcp"), i["tool"].as_str().unwrap_or("tool")), i["arguments"].clone(), err.clone().unwrap_or_else(|| i["result"].to_string()), err.is_some() || i["status"] == "failed") }
                "web_search" => tool("web_search", json!({"query": i["query"]}), String::new(), false),
                _ => vec![], // reasoning, todo_list, error (warning)
            }
        }
        _ => vec![],
    }
}

/// `agy` arguments for one turn (prompt is written to stdin as a stream-json `user` event). `--mode` has no "ask" value, so 毎回確認 pins agentMode "" through --settings.
pub fn agy_args(model: &str, sid: &str, perm: &str) -> Vec<String> {
    let mut a: Vec<String> = ["--input-format", "stream-json", "--output-format", "stream-json"].map(String::from).to_vec();
    if !model.is_empty() { a.push("--model".into()); a.push(model.into()); }
    if !sid.is_empty() { a.push("--conversation".into()); a.push(sid.into()); }
    match perm { "bypassPermissions" => a.push("--dangerously-skip-permissions".into()),
        "plan" => { a.push("--mode".into()); a.push("plan".into()); }
        "acceptEdits" => { a.push("--mode".into()); a.push("accept-edits".into()); }
        _ => { a.push("--settings".into()); a.push(r#"{"agentMode":""}"#.into()); } }
    a
}

/// What the started agy reports about itself must be exactly what the screen's mode means (allowlist; an unknown / empty value is refused, never assumed safe).
/// The names are from the docs (init.permission_mode: request-review / always-proceed; --mode: accept-edits / plan); a real run may show others - then the session stops with the value in its message.
pub fn agy_mode_ok(perm: &str, reported: &str) -> bool {
    match perm { "bypassPermissions" => !reported.is_empty(), "plan" => reported == "plan", "acceptEdits" => reported == "accept-edits", _ => reported == "request-review" }
}

/// One line of `agy --output-format stream-json` -> Claude-dialect events. Reply text arrives as fragments (ACTIVE ... DONE): collected in `t.buf`, emitted at DONE. Pure.
pub fn agy_translate(line: &str, t: &mut OcTurn) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
    let n = |x: &Value| x.as_u64().unwrap_or(0);
    let text_ev = |x: &str| json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":x}]}});
    match v["event"].as_str().unwrap_or("") {
        "init" => { if let Some(s) = v["conversation_id"].as_str() { t.sid = s.to_string(); } t.mode = v["init"]["permission_mode"].as_str().unwrap_or("").to_string(); vec![] }
        "step_update" => { let s = &v["step_update"]; let done = s["state"] == "DONE";
            match s["step_type"].as_str().unwrap_or("") {
                "agent_response" => { t.buf.push_str(s["text_delta"].as_str().unwrap_or(""));
                    if done { let x = std::mem::take(&mut t.buf); let x = x.trim_end().to_string(); if x.is_empty() { return vec![]; } t.last_text = x.clone(); vec![text_ev(&x)] } else { vec![] } }
                "tool" if done => { let i = &s["tool_info"]; let id = format!("ag{}-{}", t.tag, s["step_index"]); let failed = i["error"].is_object();
                    let content = if failed { i["error"]["message"].as_str().unwrap_or("error").to_string() } else { i["output"].as_str().unwrap_or("").to_string() };
                    vec![json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":i["name"].as_str().or_else(|| s["tool_name"].as_str()).unwrap_or("tool"),"input":i["parameters"]}]}}),
                         json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":id,"content":content,"is_error":failed}]}})] }
                _ => vec![] } }
        "result" => { let r = &v["result"]; if let Some(s) = r["conversation_id"].as_str().filter(|s| !s.is_empty()) { t.sid = s.to_string(); }
            let u = &r["usage"]; t.input = n(&u["input_tokens"]); t.output = n(&u["output_tokens"]); t.reasoning = n(&u["thinking_tokens"]); t.cache_read = n(&u["cache_read_tokens"]);
            if r["status"] != "SUCCESS" { t.error = Some(r["error"].as_str().filter(|e| !e.is_empty()).map(String::from).unwrap_or_else(|| format!("antigravity: {}", r["status"].as_str().unwrap_or("ERROR")))); return vec![]; }
            let x = r["response"].as_str().unwrap_or("").trim_end(); // a reply that never came through a step (nothing shown yet) is still shown
            if t.last_text.is_empty() && !x.is_empty() { t.last_text = x.to_string(); vec![text_ev(x)] } else { vec![] } }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // lines captured from a real `opencode run --format json` (v2.0.32): a tool call, a failed (auto-rejected) tool call, the closing text
    const TOOL: &str = r#"{"type":"tool_use","timestamp":1,"sessionID":"ses_a","part":{"partID":"prt_1","sessionID":"ses_a","type":"tool","id":"call_1","tool":"shell","state":{"status":"completed","input":{"command":"type a.txt"},"output":"hi\r\n","title":"shell"}}}"#;
    const REJ: &str = r#"{"type":"tool_use","sessionID":"ses_a","part":{"partID":"prt_2","type":"tool","id":"call_2","tool":"write","state":{"status":"error","input":{"path":"c.txt"},"error":"This non-interactive run cannot ask the user for permission, so the request was rejected."}}}"#;
    const FIN: &str = r#"{"type":"step_finish","sessionID":"ses_a","part":{"type":"step-finish","reason":"tool-calls","cost":0,"tokens":{"input":2448,"output":39,"reasoning":70,"cache":{"read":10240,"write":0}}}}"#;
    const TXT: &str = r#"{"type":"text","sessionID":"ses_a","part":{"type":"text","text":"a.txt contains hi"}}"#;

    #[test]
    fn translates_a_turn() {
        let mut t = OcTurn::default();
        let tool = opencode_translate(TOOL, &mut t);
        assert_eq!(tool.len(), 2); assert_eq!(tool[0]["message"]["content"][0]["type"], "tool_use"); assert_eq!(tool[0]["message"]["content"][0]["input"]["command"], "type a.txt");
        assert_eq!(tool[1]["message"]["content"][0]["tool_use_id"], "call_1"); assert_eq!(tool[1]["message"]["content"][0]["content"], "hi\r\n"); assert_eq!(tool[1]["message"]["content"][0]["is_error"], false);
        let rej = opencode_translate(REJ, &mut t); assert_eq!(rej[1]["message"]["content"][0]["is_error"], true);
        assert!(rej[1]["message"]["content"][0]["content"].as_str().unwrap().contains("rejected"));
        assert!(opencode_translate(FIN, &mut t).is_empty());
        assert_eq!(opencode_translate(TXT, &mut t)[0]["message"]["content"][0]["text"], "a.txt contains hi");
        assert_eq!((t.sid.as_str(), t.input, t.output, t.reasoning, t.cache_read), ("ses_a", 2448, 39, 70, 10240));
        let r = opencode_result(&t, true, "", 5); assert_eq!((r["is_error"].clone(), r["result"].as_str(), r["session_id"].as_str()), (json!(false), Some("a.txt contains hi"), Some("ses_a"))); assert_eq!(r["usage"]["input_tokens"], 2448);
    }
    #[test]
    fn errors_become_an_error_result() {
        let mut t = OcTurn::default();
        opencode_translate(r#"{"type":"error","sessionID":"ses_b","error":{"type":"provider.no-route","message":"Model unavailable: nosuch/model"}}"#, &mut t);
        let r = opencode_result(&t, false, "", 1); assert_eq!((r["is_error"].clone(), r["result"].as_str()), (json!(true), Some("Model unavailable: nosuch/model")));
        let r = opencode_result(&OcTurn::default(), false, "", 1); assert_eq!(r["is_error"], true); // no event at all + non-zero exit is still an error
        assert!(opencode_translate("not json", &mut OcTurn::default()).is_empty());
    }
    #[test]
    fn args_follow_the_permission_mode() {
        let a = opencode_args("m", "", false, "default"); assert_eq!(a, ["run", "--standalone", "--format", "json", "-m", "m"]);
        assert!(opencode_args("m", "ses_x", true, "bypassPermissions").join(" ").ends_with("-s ses_x --fork --auto"));
        assert!(opencode_args("", "ses_x", false, "plan").join(" ").ends_with("-s ses_x --agent plan"));
        assert!(opencode_permission_env("default").unwrap().contains(r#""edit":"ask""#) && opencode_permission_env("acceptEdits").unwrap().contains(r#""bash":"ask""#) && !opencode_permission_env("acceptEdits").unwrap().contains("edit"));
        assert!(opencode_permission_env("bypassPermissions").is_none() && opencode_permission_env("plan").is_none());
        assert_eq!(Agent::from_name("opencode"), Some(Agent::OpenCode)); assert_eq!(Agent::from_name("x"), None);
    }

    // prod122: events captured from a real `opencode serve` (v2.0.32) /api/event: a write that asks, is allowed / rejected, and a failed execution
    const ASK: &str = r#"{"type":"permission.asked","data":{"id":"per_24458c12d001bKZovTG2NXJ2Q1","sessionID":"ses_a","action":"edit","resources":["hello.txt"],"save":["*"],"metadata":{"files":[{"file":"hello.txt","patch":"Index: hello.txt\n+hi\n","status":"added","additions":1,"deletions":0}]},"source":{"type":"tool","messageID":"msg_1","id":"call_1"}}}"#;
    const ASK_SHELL: &str = r#"{"type":"permission.asked","data":{"id":"per_s","sessionID":"ses_a","action":"shell","resources":["set","grep -Ei 'PASSWORD'"],"save":["set *","grep *"],"source":{"type":"tool","messageID":"msg_1","id":"call_2"}}}"#;
    const T_START: &str = r#"{"type":"session.tool.input.started","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","id":"call_1","name":"write"}}"#;
    const T_CALLED: &str = r#"{"type":"session.tool.called","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","id":"call_1","input":{"path":"C:\\w\\hello.txt","content":"hi\n"},"executed":false}}"#;
    const T_OK: &str = r#"{"type":"session.tool.success","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","id":"call_1","content":[{"type":"text","text":"Created file successfully: hello.txt"}],"metadata":{"truncated":false}}}"#;
    const T_REJ: &str = r#"{"type":"session.tool.failed","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","id":"call_1","error":{"type":"permission.rejected","message":"denied from hachiware"},"executed":false}}"#;
    const STEP: &str = r#"{"type":"session.step.ended","data":{"sessionID":"ses_a","assistantMessageID":"msg_1","finish":"tool-calls","cost":0,"tokens":{"input":11173,"output":76,"reasoning":0,"cache":{"read":1536,"write":0}}}}"#;
    const TEXT: &str = r#"{"type":"session.text.ended","data":{"sessionID":"ses_a","assistantMessageID":"msg_2","ordinal":0,"text":"Created `hello.txt`."}}"#;
    const DONE: &str = r#"{"type":"session.execution.succeeded","data":{"sessionID":"ses_a"}}"#;
    const FAILED: &str = r#"{"type":"session.execution.failed","data":{"sessionID":"ses_a","error":{"type":"provider.no-route","message":"Model unavailable: nosuchprov/nosuch"}}}"#;
    fn api(s: &str, t: &mut OcTurn, tools: &mut std::collections::HashMap<String, String>) -> ApiOut { opencode_api_translate(&serde_json::from_str(s).unwrap(), "ses_a", t, tools) }

    #[test]
    fn a_permission_ask_becomes_the_claude_dialect_request() {
        let (mut t, mut tools) = (OcTurn::default(), Default::default());
        let o = api(ASK, &mut t, &mut tools);
        assert_eq!(o.ask, Some(("per_24458c12d001bKZovTG2NXJ2Q1".into(), "ses_a".into())));
        let r = &o.events[0]; assert_eq!((r["type"].as_str(), r["request"]["subtype"].as_str(), r["request"]["tool_name"].as_str()), (Some("control_request"), Some("can_use_tool"), Some("edit")));
        assert_eq!(r["request_id"], "per_24458c12d001bKZovTG2NXJ2Q1"); assert_eq!(r["request"]["input"]["path"], "hello.txt"); assert!(r["request"]["input"]["patch"].as_str().unwrap().contains("+hi"));
        assert_eq!(r["request"]["permission_suggestions"], json!([])); // empty: the screen shows no "always" button
        let (mut t2, mut tools2) = (OcTurn::default(), Default::default());
        api(r#"{"type":"session.tool.input.started","data":{"sessionID":"ses_a","id":"call_2","name":"shell"}}"#, &mut t2, &mut tools2);
        api(r#"{"type":"session.tool.called","data":{"sessionID":"ses_a","id":"call_2","input":{"command":"set | grep PASS > out.txt"}}}"#, &mut t2, &mut tools2);
        let e = api(ASK_SHELL, &mut t2, &mut tools2); assert_eq!(e.events[0]["request"]["input"]["command"], "set | grep PASS > out.txt"); // the real command, redirect included
        let u = api(r#"{"type":"permission.asked","data":{"id":"per_u","sessionID":"ses_a","action":"weird","resources":["x"]}}"#, &mut t2, &mut tools2); assert!(u.events[0]["request"]["input"].get("path").is_none() && u.events[0]["request"]["input"]["action"] == "weird");
        let s = api(ASK_SHELL, &mut t, &mut tools); assert_eq!(s.events[0]["request"]["tool_name"], "shell"); assert_eq!(s.events[0]["request"]["input"]["command"], "set\ngrep -Ei 'PASSWORD'");
    }
    #[test]
    fn allowed_and_rejected_turns_translate() {
        let (mut t, mut tools) = (OcTurn::default(), Default::default());
        assert!(api(T_START, &mut t, &mut tools).events.is_empty());
        let c = api(T_CALLED, &mut t, &mut tools); assert_eq!((c.events[0]["message"]["content"][0]["name"].as_str(), c.events[0]["message"]["content"][0]["id"].as_str()), (Some("write"), Some("call_1")));
        let ok = api(T_OK, &mut t, &mut tools); assert_eq!((ok.events[0]["message"]["content"][0]["is_error"].clone(), ok.events[0]["message"]["content"][0]["content"].as_str()), (json!(false), Some("Created file successfully: hello.txt")));
        let rej = api(T_REJ, &mut t, &mut tools); assert_eq!((rej.events[0]["message"]["content"][0]["is_error"].clone(), rej.events[0]["message"]["content"][0]["content"].as_str()), (json!(true), Some("denied from hachiware")));
        api(STEP, &mut t, &mut tools); assert_eq!((t.input, t.output, t.cache_read), (11173, 76, 1536));
        assert_eq!(api(TEXT, &mut t, &mut tools).events[0]["message"]["content"][0]["text"], "Created `hello.txt`.");
        assert_eq!(api(DONE, &mut t, &mut tools).end, Some(Ok(()))); assert_eq!(opencode_result(&t, true, "", 1)["is_error"], false);
        let o = api(FAILED, &mut t, &mut tools); assert_eq!(o.end, Some(Err("Model unavailable: nosuchprov/nosuch".into()))); assert_eq!(opencode_result(&t, true, "", 1)["result"], "Model unavailable: nosuchprov/nosuch");
        // another session's events are ignored
        let other = opencode_api_translate(&serde_json::from_str(DONE).unwrap(), "ses_zzz", &mut t, &mut tools); assert!(other.end.is_none() && other.events.is_empty());
    }
    #[test]
    fn the_hosts_answer_maps_to_a_reply() {
        let allow = json!({"type":"control_response","response":{"subtype":"success","request_id":"per_1","response":{"behavior":"allow","updatedInput":{}}}});
        assert_eq!(opencode_reply_from_response(&allow), Some(("per_1".into(), json!({"decision":"once"}))));
        let deny = json!({"type":"control_response","response":{"subtype":"success","request_id":"per_2","response":{"behavior":"deny","message":"denied from hachiware-terminal UI"}}});
        assert_eq!(opencode_reply_from_response(&deny).unwrap().1["decision"], "reject");
        assert_eq!(opencode_reply_from_response(&json!({"type":"control_response","response":{"request_id":"per_3"}})).unwrap().1["decision"], "reject"); // malformed = refuse
        assert!(opencode_reply_from_response(&json!({"type":"control_response"})).is_none());
    }
    #[test]
    fn model_refs_and_modes() {
        assert_eq!(opencode_model_ref("opencode/deepseek-v4.1-flash-free"), json!({"providerID":"opencode","id":"deepseek-v4.1-flash-free"}));
        assert_eq!(opencode_model_ref("sakura/preview/X#hi"), json!({"providerID":"sakura","id":"preview/X","variant":"hi"}));
        assert!(opencode_asks("default") && opencode_asks("acceptEdits") && !opencode_asks("bypassPermissions") && !opencode_asks("plan"));
    }
    // prod124. CX_FAIL_* were captured from the real `codex exec --json` (0.174.0) while NOT logged in (401). The success-path lines (CX_CMD ...) follow the
    // documented event shapes and could not be captured: they need a paid / signed-in Codex (see report-prod124.md).
    const CX_START: &str = r#"{"type":"thread.started","thread_id":"01a244a1-0c5d-7d91-af67-393a7ca30e46"}"#;
    const CX_WARN: &str = r#"{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Model metadata for `gpt-5` not found. Defaulting to fallback metadata; this can degrade performance and cause issues."}}"#;
    const CX_RECONNECT: &str = r#"{"type":"error","message":"Reconnecting... 2/5 (unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: wss://api.openai.com/v1/responses)"}"#;
    const CX_FAILED: &str = r#"{"type":"turn.failed","error":{"message":"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses"}}"#;
    const CX_CMD: &str = r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"type a.txt","aggregated_output":"hi\r\n","exit_code":0,"status":"completed"}}"#;
    const CX_CMD_BAD: &str = r#"{"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"del a.txt","aggregated_output":"","exit_code":1,"status":"failed"}}"#;
    const CX_FILE: &str = r#"{"type":"item.completed","item":{"id":"item_3","type":"file_change","changes":[{"path":"c.txt","kind":"add"}],"status":"completed"}}"#;
    const CX_MSG: &str = r#"{"type":"item.completed","item":{"id":"item_4","type":"agent_message","text":"a.txt contains hi"}}"#;
    const CX_DONE: &str = r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":9,"reasoning_output_tokens":3}}"#;

    #[test]
    fn codex_failure_is_only_turn_failed() {
        let mut t = OcTurn::default();
        for l in [CX_START, CX_WARN, CX_RECONNECT] { assert!(codex_translate(l, &mut t).is_empty()); }
        assert_eq!((t.sid.as_str(), t.error.is_none()), ("01a244a1-0c5d-7d91-af67-393a7ca30e46", true)); // warnings and reconnect lines are not errors
        codex_translate(CX_FAILED, &mut t);
        let r = agent_result("codex", &t, false, "", 7); assert_eq!((r["is_error"].clone(), r["usage"]["agent"].as_str()), (json!(true), Some("codex"))); assert!(r["result"].as_str().unwrap().contains("401"));
    }
    #[test]
    fn codex_turn_translates() {
        let mut t = OcTurn { tag: "9".into(), ..Default::default() };
        let c = codex_translate(CX_CMD, &mut t); assert_eq!((c[0]["message"]["content"][0]["name"].as_str(), c[0]["message"]["content"][0]["input"]["command"].as_str(), c[0]["message"]["content"][0]["id"].as_str()), (Some("shell"), Some("type a.txt"), Some("cx9-item_1")));
        assert_eq!((c[1]["message"]["content"][0]["content"].as_str(), c[1]["message"]["content"][0]["is_error"].clone()), (Some("hi\r\n"), json!(false)));
        assert_eq!(codex_translate(CX_CMD_BAD, &mut t)[1]["message"]["content"][0]["is_error"], true); // non-zero exit = a failed tool row
        let f = codex_translate(CX_FILE, &mut t); assert_eq!((f[0]["message"]["content"][0]["name"].as_str(), f[0]["message"]["content"][0]["input"]["path"].as_str(), f[1]["message"]["content"][0]["content"].as_str()), (Some("edit"), Some("c.txt"), Some("add c.txt")));
        assert_eq!(codex_translate(CX_MSG, &mut t)[0]["message"]["content"][0]["text"], "a.txt contains hi");
        assert!(codex_translate(CX_DONE, &mut t).is_empty()); assert_eq!((t.input, t.output, t.reasoning, t.cache_read), (100, 9, 3, 40));
        let r = agent_result("codex", &t, true, "", 1); assert_eq!((r["is_error"].clone(), r["result"].as_str()), (json!(false), Some("a.txt contains hi")));
        assert!(codex_translate("not json", &mut t).is_empty() && codex_translate(r#"{"type":"item.completed","item":{"id":"i","type":"reasoning","text":"x"}}"#, &mut t).is_empty());
    }
    #[test]
    fn codex_args_follow_the_permission_mode() {
        let j = |a: Vec<String>| a.join(" ");
        assert_eq!(j(codex_args("", "", false, "default")), "exec --json --skip-git-repo-check -c approval_policy=never -c sandbox_mode=read-only -");
        assert!(j(codex_args("m", "T1", false, "acceptEdits")).starts_with("exec resume T1 --json") && j(codex_args("m", "T1", false, "acceptEdits")).ends_with("-m m -c sandbox_mode=workspace-write -"));
        assert!(j(codex_args("", "T1", true, "plan")).starts_with("exec fork T1 ") && j(codex_args("", "T1", true, "plan")).contains("sandbox_mode=read-only"));
        assert!(j(codex_args("", "", false, "bypassPermissions")).contains("--dangerously-bypass-approvals-and-sandbox") && !j(codex_args("", "", false, "bypassPermissions")).contains("sandbox_mode"));
        assert!(!j(codex_args("", "", false, "default")).contains("--ephemeral")); // would break resume
        assert_eq!((Agent::from_name("codex"), Agent::from_name("antigravity"), Agent::from_name("claude").map(|a| a.is_adapter())), (Some(Agent::Codex), Some(Agent::Antigravity), Some(false)));
    }

    // Antigravity lines are the documented stream-json shapes (antigravity.google/docs/cli/headless); a signed-in run could not be captured.
    const AG_INIT: &str = r#"{"event":"init","conversation_id":"c1","init":{"cwd":"C:/w","tools":["run_command"],"permission_mode":"request-review"}}"#;
    const AG_A1: &str = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"app"}}"#;
    const AG_A2: &str = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"le \n"}}"#;
    const AG_TOOL: &str = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":4,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"echo hi"},"output":"hi\r\n"}}}"#;
    const AG_TOOL_ERR: &str = r#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":5,"state":"DONE","step_type":"tool","tool_name":"write_to_file","tool_info":{"name":"write_to_file","parameters":{},"error":{"type":"permission","message":"denied"}}}}"#;
    const AG_RES: &str = r#"{"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"apple \n","duration_seconds":1.4,"num_turns":1,"usage":{"input_tokens":30,"output_tokens":4,"thinking_tokens":2,"cache_read_tokens":7,"total_tokens":34}}}"#;

    #[test]
    fn antigravity_turn_translates() {
        let mut t = OcTurn { tag: "9".into(), ..Default::default() };
        assert!(agy_translate(AG_INIT, &mut t).is_empty()); assert_eq!((t.sid.as_str(), t.mode.as_str()), ("c1", "request-review"));
        assert!(agy_translate(AG_A1, &mut t).is_empty()); // a fragment alone is not shown
        let a = agy_translate(AG_A2, &mut t); assert_eq!(a[0]["message"]["content"][0]["text"], "apple"); // fragments joined at DONE
        let c = agy_translate(AG_TOOL, &mut t); assert_eq!((c[0]["message"]["content"][0]["name"].as_str(), c[0]["message"]["content"][0]["input"]["CommandLine"].as_str(), c[1]["message"]["content"][0]["content"].as_str()), (Some("run_command"), Some("echo hi"), Some("hi\r\n")));
        let e = agy_translate(AG_TOOL_ERR, &mut t); assert_eq!((e[1]["message"]["content"][0]["is_error"].clone(), e[1]["message"]["content"][0]["content"].as_str()), (json!(true), Some("denied")));
        assert!(agy_translate(AG_RES, &mut t).is_empty()); // already shown through the step
        let r = agent_result("antigravity", &t, true, "", 1); assert_eq!((r["is_error"].clone(), r["result"].as_str(), r["usage"]["input_tokens"].clone(), r["usage"]["reasoning_tokens"].clone()), (json!(false), Some("apple"), json!(30), json!(2)));
        let mut t2 = OcTurn::default(); assert_eq!(agy_translate(AG_RES, &mut t2)[0]["message"]["content"][0]["text"], "apple"); // no step text: the result's response is shown
        let mut t3 = OcTurn::default(); agy_translate(r#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"invalid model selection"}}"#, &mut t3);
        assert_eq!(agent_result("antigravity", &t3, true, "", 1)["result"], "invalid model selection");
    }
    #[test]
    fn antigravity_args_and_mode_guard() {
        let j = |a: Vec<String>| a.join(" ");
        assert_eq!(j(agy_args("", "", "default")), r#"--input-format stream-json --output-format stream-json --settings {"agentMode":""}"#);
        assert!(j(agy_args("m", "c1", "acceptEdits")).ends_with("--model m --conversation c1 --mode accept-edits") && j(agy_args("", "", "plan")).ends_with("--mode plan") && j(agy_args("", "", "bypassPermissions")).ends_with("--dangerously-skip-permissions"));
        assert!(agy_mode_ok("default", "request-review") && !agy_mode_ok("default", "auto") && !agy_mode_ok("default", "always-proceed") && !agy_mode_ok("default", "") && agy_mode_ok("acceptEdits", "accept-edits") && !agy_mode_ok("acceptEdits", "request-review") && agy_mode_ok("plan", "plan") && !agy_mode_ok("plan", "always-proceed") && agy_mode_ok("bypassPermissions", "always-proceed") && !agy_mode_ok("bypassPermissions", ""));
    }
}
