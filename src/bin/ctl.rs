//! hachiware-ctl: tiny local CLI for the host's pipe API (the 3.12 foothold).
//!   hachiware-ctl req '<json>'                      one request, prints the reply
//!   hachiware-ctl watch <secs> [substring]          print pushed events; stops early when a line contains <substring>
use std::io::{BufRead, BufReader};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(|s| s.as_str()) {
        Some("req") => { // one bad/missing json arg must print a clean error and exit non-zero, never panic
            let v = match a.get(2).map(|s| s.as_str()) {
                None => { eprintln!("error: missing json argument; usage: hachiware-ctl req <json>"); std::process::exit(1) }
                Some(s) => match serde_json::from_str::<serde_json::Value>(s) { Ok(v) => v, Err(e) => { eprintln!("error: json: {e}"); std::process::exit(1) } },
            };
            match hachiware::proto::request(&v) { Ok(v) => println!("{v}"), Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } } }
        Some("status") => match hachiware::proto::request(&serde_json::json!({"cmd":"status"})) { Ok(v) => println!("{v}"), Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } },
        Some("archive") => { // hachiware-ctl archive [words...]  (newest first; every word must match title/folder/branch/prompt/date)
            let q = a[2..].join(" ");
            match hachiware::proto::request(&serde_json::json!({"cmd":"archive","q":q})) {
                Ok(v) => for r in v["items"].as_array().into_iter().flatten() {
                    println!("{}  {}  [{}]  {}", r["ended"].as_str().unwrap_or(""), r["title"].as_str().unwrap_or(""), r["cwd"].as_str().unwrap_or(""), r["links"].as_array().map(|l| l.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default());
                },
                Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } }
        }
        // prod104: phone link. `remote on|off|status`, `pair` (QR on screen), `devices`, `revoke <id>`
        Some("remote") => { let v = match a.get(2).map(|s| s.as_str()) { Some("on") => serde_json::json!({"cmd":"remote_set","enabled":true}), Some("off") => serde_json::json!({"cmd":"remote_set","enabled":false}), _ => serde_json::json!({"cmd":"remote_status"}) };
            match hachiware::proto::request(&v) { Ok(v) => println!("{v}"), Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } } }
        Some("pair") => match hachiware::proto::request(&serde_json::json!({"cmd":"remote_pair"})) {
            Ok(v) if v["ok"] == true => { let url = v["url"].as_str().unwrap_or("");
                match hachiware::remote::qr_lines(url) { Ok(l) => for x in l { println!("\x1b[30;47m{x}\x1b[0m") }, Err(e) => eprintln!("QR: {e}") }
                println!("{url}
{} 秒以内に、スマホで読み取ってください（1回だけ使えます）", v["expires_in"]); }
            Ok(v) => { eprintln!("error: {}", v["error"].as_str().unwrap_or("?")); std::process::exit(1) }
            Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } },
        Some("devices") => match hachiware::proto::request(&serde_json::json!({"cmd":"remote_status"})) {
            Ok(v) => for d in v["devices"].as_array().into_iter().flatten() { println!("{}  {}  最終 {}", d["id"], d["name"].as_str().unwrap_or(""), d["last"]); },
            Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } },
        Some("revoke") => { let id: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            match hachiware::proto::request(&serde_json::json!({"cmd":"remote_revoke","id":id})) { Ok(v) if v["ok"] == true => println!("revoked {id}"), Ok(v) => { eprintln!("error: {}", v["error"].as_str().unwrap_or("?")); std::process::exit(1) } Err(e) => { eprintln!("error: {e}"); std::process::exit(1) } } }
        Some("watch") => {
            let secs: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
            let until = a.get(3).cloned();
            let mut f = match hachiware::proto::connect() { Ok(f) => f, Err(e) => { eprintln!("error: connect: {e}"); std::process::exit(1) } }; // no pipe/host: clean error, exit non-zero, never panic
            if let Err(e) = hachiware::proto::send_line(&mut f, &serde_json::json!({"cmd":"subscribe"})) { eprintln!("error: subscribe: {e}"); std::process::exit(1) }
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || for l in BufReader::new(f).lines() { match l { Ok(l) => { if tx.send(l).is_err() { break } } Err(_) => break } });
            let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
            let mut hit = false;
            while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(l) => { let short: String = if hachiware::proto::env("CTL_FULL").is_some() || l.contains("\"data\":") { l.clone() } else { l.chars().take(400).collect() }; println!("{short}"); if until.as_ref().map(|u| l.contains(u.as_str())).unwrap_or(false) { hit = true; break; } }
                    Err(_) => break,
                }
            }
            if until.is_some() && !hit { eprintln!("TIMEOUT waiting for {:?}", until.unwrap()); std::process::exit(3); }
        }
        _ => { eprintln!("usage: hachiware-ctl req <json> | watch <secs> [substring] | remote on|off|status | pair | devices | revoke <id>"); std::process::exit(1) }, // unknown subcommand or no args: usage on stderr, non-zero exit
    }
}
