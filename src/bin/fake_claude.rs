//! Deterministic stand-in for `claude -p --input-format stream-json --output-format stream-json`, for E2E tests.
//! Emits the same event shapes (system/init, stream_event deltas, assistant, tool_use, control_request, user/tool_result, result).
//! Honours `--permission-mode X` (reported in init.permissionMode; acceptEdits/bypassPermissions skip the prompt for "edit" requests)
//! and echoes what the host sends back in control_response (updatedInput / updatedPermissions).
use std::io::{BufRead, Write};
fn out(s: &str) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{s}"); let _ = o.flush(); }
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.iter().position(|a| a == "--permission-mode").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "default".into());
    // --resume X (3.11): the session id stays X and init says so, so E2E can prove the host passed the saved id.
    let resumed = args.iter().position(|a| a == "--resume").and_then(|i| args.get(i + 1)).cloned();
    // prod20: init echoes the --model / --effort it was started with, so E2E can prove the host passed them (and in which order of precedence)
    let flag = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let (model, effort) = (flag("--model").unwrap_or_else(|| "fake".into()), flag("--effort").unwrap_or_default());
    // prod22: `claude -p --output-format text` (the summary / title call): read the prompt from stdin, answer in plain text, prove what was passed
    if flag("--output-format").as_deref() == Some("text") {
        let mut inp = String::new(); let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut inp);
        let sys = flag("--system-prompt").unwrap_or_default();
        let ok = flag("--model").as_deref() == Some("haiku") && args.iter().any(|a| a == "--no-session-persistence") && !inp.contains("ABCDEFGHIJ");
        println!("{}", if sys.contains("要約") { format!("テスト用Claude要約[{}]", if ok { "軽い呼び方・秘密なし" } else { "NG" }) } else { format!("「テスト用Claudeタイトル{}」", if ok { "" } else { "NG" }) });
        return;
    }
    // prod55: --resume X --fork-session: a NEW Claude session id that carries X's history (the real CLI does the same)
    let forked = args.iter().any(|a| a == "--fork-session");
    let sid = match (&resumed, forked) { (Some(x), true) => format!("fork-of-{x}"), (Some(x), false) => x.clone(), (None, _) => "fake-0001".into() };
    out(&serde_json::json!({"type":"system","subtype":"init","session_id":sid,"cwd":".","model":model,"effort":effort,"permissionMode":mode,"resumed":resumed,"forked":forked}).to_string());
    let mut loop_json: Option<String> = None; // prod125
    let mut _listeners: Vec<std::net::TcpListener> = vec![]; // kept open so the host can see a listening port in this process
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(l)) = lines.next() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) else { continue };
        if v["type"] != "user" { continue; }
        let text = v["message"]["content"].as_str().unwrap_or("").to_string();
        for part in ["こんにちは", "、", "OK です。"] {
            out(&format!(r#"{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":{}}}}}}}"#, serde_json::to_string(part).unwrap()));
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        out(&serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":format!("こんにちは、OK です。(受け取った指示: {text})")}]}}).to_string());
        if text.contains("show-sysprompt") { // prod138: lets an e2e read the 司令塔's instructions this process was started with
            out(&serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":format!("SYSPROMPT[{}]", flag("--append-system-prompt").unwrap_or_else(|| "NONE".into()))}]}}).to_string());
        }
        if text.contains("mdtest") { // prod114: a reply with a table, a code fence and inline marks
            let body = "## 結果のまとめ\n次の表と `inline code` を見てください。**太字**と*斜体*も使います。\n\n| 名前 | 点数 | メモ |\n|---|:--:|---|\n| りんご | 10 | **赤い** |\n| Banana | 200 | long note here |\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n- 箇条書き一\n- 箇条書き二\nおしまい";
            out(&serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":body}]}}).to_string());
        }
        if text.contains("edit") && mode != "default" {
            // real Claude Code does not ask for edits in acceptEdits / bypassPermissions
            out(r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu_e","name":"Edit","input":{"file_path":"x.txt"}}]}}"#);
            out(&serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu_e","content":format!("edited without prompt ({mode})")}]}}).to_string());
        } else if text.contains("tool") || text.contains("edit") || text.contains("nosugg") {
            out(r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu_1","name":"Bash","input":{"command":"echo hi","description":"print hi"}}]}}"#);
            let mut req = serde_json::json!({"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo hi"},"tool_use_id":"tu_1"}});
            if !text.contains("nosugg") {
                req["request"]["permission_suggestions"] = serde_json::json!([
                    {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"echo hi"}],"behavior":"allow","destination":"localSettings"},
                    {"type":"setMode","mode":"acceptEdits","destination":"session"}]);
            }
            out(&req.to_string());
            // wait for the host's answer, as Claude Code would
            let (mut allowed, mut cmd, mut saved) = (false, String::new(), String::new());
            while let Some(Ok(r)) = lines.next() {
                let Ok(a) = serde_json::from_str::<serde_json::Value>(&r) else { continue };
                if a["type"] == "control_response" {
                    let resp = &a["response"]["response"];
                    allowed = resp["behavior"] == "allow";
                    cmd = resp["updatedInput"]["command"].as_str().unwrap_or("<EMPTY updatedInput>").to_string();
                    if let Some(p) = resp["updatedPermissions"].as_array() { saved = p.iter().map(|x| format!("{}:{}", x["type"].as_str().unwrap_or(""), x["rules"][0]["ruleContent"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(","); }
                    break;
                }
            }
            let res = if allowed { format!("ran: {cmd}{}", if saved.is_empty() { String::new() } else { format!("; saved: {saved}") }) } else { "permission denied".to_string() };
            out(&serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu_1","content":res}]}}).to_string());
        }
        if text.contains("listen") { if let Ok(l) = std::net::TcpListener::bind("127.0.0.1:0") { out(&serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":format!("listening on {}", l.local_addr().unwrap().port())}]}}).to_string()); _listeners.push(l); } }
        if text.contains("veryslow") { std::thread::sleep(std::time::Duration::from_secs(14)); } else if text.contains("slow") { std::thread::sleep(std::time::Duration::from_secs(3)); } // prod59: veryslow = a Running card that stays running while the E2E looks
        if text.contains("limitstop") { out(&serde_json::json!({"type":"result","subtype":"success","is_error":true,"result":"Claude AI usage limit reached","duration_ms":1,"total_cost_usd":0,"session_id":sid}).to_string()); continue; }
        if text.contains("errstop") { out(&serde_json::json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom: something broke","duration_ms":1,"total_cost_usd":0,"session_id":sid}).to_string()); continue; } // prod59: an error that is not a usage limit (the Board's Error card)
        // prod125: "delegateloop:<json>" delegates AND delegates again every time the results come back (drives the 3-round limit)
        if let Some(j) = text.strip_prefix("delegateloop:") { loop_json = Some(j.to_string()); }
        if loop_json.is_some() && text.starts_with("[委譲の結果]") { if let Some(j) = &loop_json { out(&serde_json::json!({"type":"result","subtype":"success","is_error":false,"result":format!("もう一度。
```hachiware-delegate
{j}
```
"),"duration_ms":1,"total_cost_usd":0,"session_id":sid}).to_string()); continue; } }
        if let Some(j) = text.strip_prefix("delegateloop:") { out(&serde_json::json!({"type":"result","subtype":"success","is_error":false,"result":format!("やります。
```hachiware-delegate
{j}
```
"),"duration_ms":1,"total_cost_usd":0,"session_id":sid}).to_string()); continue; }
        if let Some(j) = text.strip_prefix("delegate:") { // prod120: an orchestrator turn that ends with a delegation block (the JSON follows the prefix)
            out(&serde_json::json!({"type":"result","subtype":"success","is_error":false,"result":format!("やります。
```hachiware-delegate
{j}
```
"),"duration_ms":1,"total_cost_usd":0,"session_id":sid}).to_string()); continue; }
        out(&serde_json::json!({"type":"result","subtype":"success","is_error":false,"result":"done","duration_ms":300,"total_cost_usd":0,"session_id":sid}).to_string());
    }
}
