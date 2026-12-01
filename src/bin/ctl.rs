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
        _ => { eprintln!("usage: hachiware-ctl req <json> | watch <secs> [substring]"); std::process::exit(1) }, // unknown subcommand or no args: usage on stderr, non-zero exit
    }
}
