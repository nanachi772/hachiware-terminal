//! Test stand-in for a local OpenAI-compatible server: answers every POST with a fixed chat completion
//! (a title for the title prompt, a distinct text when the request is the 3.14 summary prompt).
//! usage: fake-llm <port>   (binds 127.0.0.1 only)
use std::io::{Read, Write};
fn main() {
    let port = std::env::args().nth(1).unwrap_or_else(|| "18089".into());
    let l = std::net::TcpListener::bind(format!("127.0.0.1:{port}")).expect("bind");
    for s in l.incoming().flatten() {
        let mut s = s; let mut buf: Vec<u8> = vec![]; let mut chunk = [0u8; 8192];
        let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(300)));
        // read the headers, then the whole body by Content-Length (a long Japanese conversation is more than one read)
        loop {
            let Ok(n) = s.read(&mut chunk) else { break }; if n == 0 { break }
            buf.extend_from_slice(&chunk[..n]);
            let t = String::from_utf8_lossy(&buf).to_string();
            if let Some((h, b)) = t.split_once("\r\n\r\n") {
                let want = h.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                if b.len() >= want { break }
            }
        }
        let req = String::from_utf8_lossy(&buf);
        let content = if req.contains("要約してください") { "テスト用ローカル要約: READMEの追記について話した会話" } else { "「テスト用ローカルタイトル」" };
        let body = format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":"{content}"}}}}]}}"#);
        let _ = write!(s, "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    }
}
