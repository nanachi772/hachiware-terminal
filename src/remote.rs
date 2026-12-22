//! prod104 / spec 6 (phone link, stage 1): a small HTTP server inside the host that relays a fixed handful of the host's pipe commands
//! to a phone. Off by default; when on it binds ONLY a Tailscale address (100.64.0.0/10, fd7a:115c:a1e0::/48), never 0.0.0.0.
//! Pairing: a QR carries a one-time token (120 s) that the phone swaps for its own device key; the host keeps only the key's sha256,
//! so a single device can be revoked. Remote can do exactly: list, read chat (SSE), send, answer a permission prompt, and (prod106) create a session from
//! the host's own short list of templates and folders (`remote_choices`). prod108 (user decision 2026-12-02): the phone may pick the new session's
//! permission mode, including bypassPermissions. It still cannot change settings, cannot name a folder or template the host did not offer, and cannot
//! send model / command / free paths - those commands are never built here, whatever the phone sends.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

pub const PAIR_TTL: u64 = 120;
pub const DEFAULT_PORT: u16 = 47631;
const MAX_CONNS: usize = 32;
const MAX_STREAMS: usize = 8;
const INDEX: &str = include_str!("web/index.html");

pub fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// Tailscale's own address ranges.
pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip { IpAddr::V4(a) => { let o = a.octets(); o[0] == 100 && (64..=127).contains(&o[1]) } IpAddr::V6(a) => a.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] }
}
/// This PC's Tailscale address: ask the OS which local address it would use toward Tailscale's resolver (100.100.100.100). A UDP connect sends nothing.
pub fn tailscale_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?; s.connect("100.100.100.100:53").ok()?;
    let ip = s.local_addr().ok()?.ip(); is_tailscale(ip).then_some(ip)
}

pub fn random_hex(n: usize) -> String {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut b = vec![0u8; n];
    // fail closed: no key from a weak source
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(st.0 >= 0, "system RNG unavailable");
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn sha(s: &str) -> String { let mut h = crate::voice::Sha256::new(); h.update(s.as_bytes()); h.hex() }

// ---------------------------------------------------------------- devices and pairing tokens
#[derive(Clone)]
pub struct Device { pub id: u32, pub name: String, hash: String, pub created: u64, pub last: u64 }
pub struct Auth { file: Option<PathBuf>, st: Mutex<AuthSt> }
#[derive(Default)]
struct AuthSt { devices: Vec<Device>, tokens: Vec<(String, u64)> /* sha256(token), expiry */ }

impl Auth {
    /// `dir`: where remote_devices.json lives (None = memory only, tests).
    pub fn new(dir: Option<PathBuf>) -> Auth {
        let file = dir.map(|d| d.join("remote_devices.json"));
        let devices = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|d| Some(Device {
                id: d["id"].as_u64()? as u32, name: d["name"].as_str()?.into(), hash: d["hash"].as_str()?.into(), created: d["created"].as_u64().unwrap_or(0), last: d["last"].as_u64().unwrap_or(0) })).collect();
        Auth { file, st: Mutex::new(AuthSt { devices, tokens: vec![] }) }
    }
    fn save(&self, st: &AuthSt) {
        if let Some(f) = &self.file { let v: Vec<Value> = st.devices.iter().map(|d| json!({"id":d.id,"name":d.name,"hash":d.hash,"created":d.created,"last":d.last})).collect(); let _ = std::fs::write(f, Value::Array(v).to_string()); }
    }
    /// A fresh one-time token, valid PAIR_TTL seconds. Older unused tokens stay valid until their own expiry.
    pub fn new_token(&self, now: u64) -> String {
        let t = random_hex(16); let mut st = self.st.lock().unwrap();
        st.tokens.retain(|x| x.1 > now); st.tokens.push((sha(&t), now + PAIR_TTL)); t
    }
    /// Swap a token for a device key. The token is spent whether or not it was valid in time; expired / unknown / reused = None.
    pub fn redeem(&self, token: &str, name: &str, now: u64) -> Option<(u32, String)> {
        let mut st = self.st.lock().unwrap();
        let h = sha(token);
        let i = st.tokens.iter().position(|x| x.0 == h)?;
        let (_, exp) = st.tokens.remove(i);
        if exp <= now { return None; }
        let key = random_hex(32);
        let id = st.devices.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        st.devices.push(Device { id, name: if name.is_empty() { "スマホ".into() } else { name }, hash: sha(&key), created: now, last: now });
        self.save(&st); Some((id, key))
    }
    /// Device id for a key, None for anything unknown or revoked.
    pub fn check(&self, key: &str, now: u64) -> Option<u32> {
        if key.is_empty() || key.len() > 128 { return None; }
        let h = sha(key); let mut st = self.st.lock().unwrap();
        st.devices.iter_mut().find(|d| d.hash == h).map(|d| { d.last = now; d.id })
    }
    pub fn revoke(&self, id: u32) -> bool {
        let mut st = self.st.lock().unwrap(); let n = st.devices.len(); st.devices.retain(|d| d.id != id);
        let gone = st.devices.len() != n; if gone { self.save(&st); } gone
    }
    pub fn devices(&self) -> Vec<Device> { self.st.lock().unwrap().devices.clone() }
}

// ---------------------------------------------------------------- what the server needs from the host
pub trait Backend: Send + Sync {
    fn request(&self, v: &Value) -> Result<Value, String>;
    /// Blocks, handing every pushed line to `on_line` until it returns false, `stop` is set, or the source ends.
    /// It MUST return soon after `stop` is set: an orphaned relay keeps a pipe instance (255 max) and exhausting them stops the host.
    fn stream(&self, stop: &AtomicBool, on_line: &mut dyn FnMut(String) -> bool) -> Result<(), String>;
}
/// The real thing: the host's own named pipe (same JSON commands as the PC UI and ctl).
pub struct PipeBackend;
impl Backend for PipeBackend {
    fn request(&self, v: &Value) -> Result<Value, String> { crate::proto::request(v).map_err(|e| e.to_string()) }
    fn stream(&self, stop: &AtomicBool, on_line: &mut dyn FnMut(String) -> bool) -> Result<(), String> {
        use std::os::windows::io::AsRawHandle;
        let mut f = crate::proto::connect().map_err(|e| e.to_string())?;
        crate::proto::send_line(&mut f, &json!({"cmd":"subscribe"})).map_err(|e| e.to_string())?;
        let h = windows::Win32::Foundation::HANDLE(f.as_raw_handle() as *mut _);
        let mut pend: Vec<u8> = vec![];
        // A blocking read cannot be cancelled, so poll: peek for bytes, sleep when there are none, and look at `stop` each round.
        while !stop.load(Ordering::SeqCst) {
            let mut avail = 0u32;
            if unsafe { windows::Win32::System::Pipes::PeekNamedPipe(h, None, 0, None, Some(&mut avail), None) }.is_err() { break; } // host gone
            if avail == 0 { std::thread::sleep(Duration::from_millis(50)); continue; }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let n = f.read(&mut buf).map_err(|e| e.to_string())?; if n == 0 { break; }
            pend.extend_from_slice(&buf[..n]);
            while let Some(i) = pend.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pend.drain(..=i).collect();
                if !on_line(String::from_utf8_lossy(&line[..line.len() - 1]).trim_end_matches('\r').to_string()) { return Ok(()); }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- server
pub struct Server { pub addr: SocketAddr, stop: Arc<AtomicBool> }
impl Server {
    pub fn stop(&self) { self.stop.store(true, Ordering::SeqCst); }
}
impl Drop for Server { fn drop(&mut self) { self.stop(); } }

struct Ctx { auth: Arc<Auth>, be: Arc<dyn Backend>, stop: Arc<AtomicBool>, conns: AtomicUsize, streams: AtomicUsize }

/// Binds `ip:port`. Refuses anything that is not a Tailscale address (loopback too, unless `allow_loopback` - tests only).
pub fn start(ip: IpAddr, port: u16, auth: Arc<Auth>, be: Arc<dyn Backend>, allow_loopback: bool) -> std::io::Result<Server> {
    if !(is_tailscale(ip) || (allow_loopback && ip.is_loopback())) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "remote server binds only a Tailscale address"));
    }
    let l = TcpListener::bind(SocketAddr::new(ip, port))?; l.set_nonblocking(true)?;
    let addr = l.local_addr()?; let stop = Arc::new(AtomicBool::new(false));
    let cx = Arc::new(Ctx { auth, be, stop: stop.clone(), conns: AtomicUsize::new(0), streams: AtomicUsize::new(0) });
    std::thread::spawn(move || {
        while !cx.stop.load(Ordering::SeqCst) {
            match l.accept() {
                Ok((s, _)) => {
                    if cx.conns.load(Ordering::SeqCst) >= MAX_CONNS { continue; }
                    cx.conns.fetch_add(1, Ordering::SeqCst); let c = cx.clone();
                    std::thread::spawn(move || { let _ = s.set_nonblocking(false); conn(&c, s); c.conns.fetch_sub(1, Ordering::SeqCst); });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(40)),
            }
        }
    });
    Ok(Server { addr, stop })
}

struct Req { method: String, path: String, headers: HashMap<String, String>, body: Vec<u8> }
fn read_req(s: &mut TcpStream) -> Option<Req> {
    let mut buf = Vec::new(); let mut tmp = [0u8; 2048];
    let t0 = std::time::Instant::now(); // total budget for the whole request: a per-read timeout alone lets a trickle of bytes hold a slot forever
    let late = || t0.elapsed() > Duration::from_secs(10);
    let end = loop {
        if late() { return None; }
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break p; }
        if buf.len() > 16 * 1024 { return None; }
        let n = s.read(&mut tmp).ok()?; if n == 0 { return None; } buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let mut lines = head.split("\r\n"); let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > 64 * 1024 { return None; }
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len { if late() { return None; } let n = s.read(&mut tmp).ok()?; if n == 0 { return None; } body.extend_from_slice(&tmp[..n]); }
    body.truncate(len);
    Some(Req { method, path, headers, body })
}
fn respond(s: &mut TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str) {
    let reason = match code { 200 => "OK", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", 409 => "Conflict", _ => "Error" };
    let head = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'\r\n{extra}Connection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes()); let _ = s.write_all(body);
}
fn jresp(s: &mut TcpStream, code: u16, v: Value) { respond(s, code, "application/json; charset=utf-8", v.to_string().as_bytes(), ""); }

fn key_of(r: &Req) -> String {
    if let Some(b) = r.headers.get("authorization").and_then(|a| a.strip_prefix("Bearer ")) { return b.trim().to_string(); }
    r.headers.get("cookie").and_then(|c| c.split(';').filter_map(|p| p.trim().strip_prefix("hw=")).next()).unwrap_or("").to_string()
}

fn conn(cx: &Ctx, mut s: TcpStream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10))); let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
    let Some(r) = read_req(&mut s) else { return };
    let path = r.path.split('?').next().unwrap_or("");
    // public: the page itself and pairing (the token is the credential there). Everything else needs a live device key.
    match (r.method.as_str(), path) {
        ("GET", "/") => { // the page is public, so only the colour key (a word) leaves the config; anything unexpected falls back to the default
            let th = cx.be.request(&json!({"cmd":"config_get"})).ok().and_then(|c| c["theme"].as_str().map(str::to_string)).filter(|t| !t.is_empty() && t.len() < 20 && t.bytes().all(|b| b.is_ascii_lowercase())).unwrap_or_default();
            return respond(&mut s, 200, "text/html; charset=utf-8", INDEX.replacen("name=\"hw-theme\" content=\"\"", &format!("name=\"hw-theme\" content=\"{th}\""), 1).as_bytes(), "") }
        ("GET", "/manifest.webmanifest") => return respond(&mut s, 200, "application/manifest+json", br##"{"name":"HACHIWARE","short_name":"HACHIWARE","start_url":"/","display":"standalone","background_color":"#11100f","theme_color":"#11100f","icons":[{"src":"/icon-192.png","sizes":"192x192","type":"image/png"},{"src":"/icon-512.png","sizes":"512x512","type":"image/png"},{"src":"/icon.svg","sizes":"any","type":"image/svg+xml"}]}"##, ""),
        ("GET", "/icon.svg") => return respond(&mut s, 200, "image/svg+xml", br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#111"/><text x="32" y="44" font-size="34" font-family="sans-serif" font-weight="700" text-anchor="middle" fill="#fff">H</text></svg>"##, ""),
("GET", "/icon-192.png") => return respond(&mut s, 200, "image/png", include_bytes!("web/icon-192.png"), ""),
("GET", "/icon-512.png") => return respond(&mut s, 200, "image/png", include_bytes!("web/icon-512.png"), ""),
        ("POST", "/api/pair") => {
            if r.headers.get("x-hw").is_none() { return jresp(&mut s, 403, json!({"ok":false})); }
            let b: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            return match cx.auth.redeem(b["token"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or(""), now()) {
                Some((id, key)) => { let ck = format!("Set-Cookie: hw={key}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000\r\n"); respond(&mut s, 200, "application/json; charset=utf-8", json!({"ok":true,"id":id,"key":key}).to_string().as_bytes(), &ck) }
                None => jresp(&mut s, 403, json!({"ok":false,"error":"QRが無効か、期限切れです"})),
            };
        }
        _ => {}
    }
    if !path.starts_with("/api/") { return jresp(&mut s, 404, json!({"ok":false})); }
    let key = key_of(&r);
    if cx.auth.check(&key, now()).is_none() { return jresp(&mut s, 401, json!({"ok":false,"error":"unauthorized"})); }
    if r.method == "POST" && r.headers.get("x-hw").is_none() { return jresp(&mut s, 403, json!({"ok":false})); } // cross-site forms cannot set this header
    let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
    let sid = body["sid"].as_u64();
    match (r.method.as_str(), path) {
        ("GET", "/api/sessions") => match cx.be.request(&json!({"cmd":"list"})) { Ok(v) => jresp(&mut s, 200, v), Err(e) => jresp(&mut s, 409, json!({"ok":false,"error":e})) },
        ("GET", "/api/events") => events(cx, s, &key),
        ("POST", "/api/send") => {
            let (Some(sid), Some(text)) = (sid, body["text"].as_str().filter(|t| !t.trim().is_empty() && t.chars().count() <= 20000)) else { return jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) };
            fwd(cx, &mut s, json!({"cmd":"send","sid":sid,"text":text}))
        }
        ("POST", "/api/answer") => {
            let (Some(sid), Some(rid), Some(allow)) = (sid, body["request_id"].as_str().filter(|x| x.len() < 200), body["allow"].as_bool()) else { return jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) };
            fwd(cx, &mut s, json!({"cmd":"answer","sid":sid,"request_id":rid,"allow":allow})) // no "always": a persistent rule is set on the PC only
        }
        ("GET", "/api/choices") => fwd(cx, &mut s, json!({"cmd":"remote_choices"})),
        ("POST", "/api/create") => create(cx, &mut s, &body),
        // prod109: session operations (the same host commands the PC's card menu uses), usage, input candidates, launch-template management.
        ("POST", "/api/end") => match sid { Some(sid) => fwd(cx, &mut s, json!({"cmd":"kill","sid":sid})), None => jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) },
        ("POST", "/api/fork") => match sid { Some(sid) => fwd(cx, &mut s, json!({"cmd":"fork","sid":sid})), None => jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) },
        ("POST", "/api/archive") => archive(cx, &mut s, sid),
        ("POST", "/api/rename") => {
            let n: String = body["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(40).collect();
            match sid { Some(sid) if !n.trim().is_empty() => fwd(cx, &mut s, json!({"cmd":"rename","sid":sid,"name":n.trim()})), _ => jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) }
        }
        ("GET", "/api/usage") => match cx.be.request(&json!({"cmd":"usage"})) { Ok(v) if v["ok"] != false => jresp(&mut s, 200, usage_view(&v)), Ok(v) => jresp(&mut s, 409, v), Err(e) => jresp(&mut s, 409, json!({"ok":false,"error":e})) },
        ("POST", "/api/suggest") => suggest(cx, &mut s, sid, &body),
        ("POST", "/api/template") => template_save(cx, &mut s, &body),
        ("POST", "/api/template_delete") => match body["name"].as_str() { Some(n) => fwd(cx, &mut s, json!({"cmd":"remote_tpl_del","name":n})), None => jresp(&mut s, 400, json!({"ok":false,"error":"bad request"})) },
        _ => jresp(&mut s, 404, json!({"ok":false})),
    }
}
/// The four permission modes a phone may name. bypassPermissions is forwarded with the host's ui_token (the same proof the local UI uses).
fn perm_of(b: &Value, req: &mut Value) -> Result<(), ()> {
    match b.get("permission_mode") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(m)) if matches!(m.as_str(), "default" | "acceptEdits" | "plan" | "bypassPermissions") => {
            req["permission_mode"] = m.as_str().into();
            if m == "bypassPermissions" { if let Ok(t) = std::fs::read_to_string(crate::proto::data_dir().join("ui_token")) { let t = t.trim(); if !t.is_empty() { req["ui_token"] = t.into(); } } }
            Ok(())
        }
        _ => Err(()),
    }
}
/// prod109: アーカイブ = what the PC's card menu does: a finished session is dropped from the list, a live one is ended and then dropped once archived.
fn archive(cx: &Ctx, s: &mut TcpStream, sid: Option<u64>) {
    let Some(sid) = sid else { return jresp(s, 400, json!({"ok":false,"error":"bad request"})) };
    let done = match cx.be.request(&json!({"cmd":"list"})) { Ok(v) => v["sessions"].as_array().into_iter().flatten().find(|x| x["id"] == sid).map(|x| x["state"] == "done"), Err(e) => return jresp(s, 409, json!({"ok":false,"error":e})) };
    match done { None => jresp(s, 409, json!({"ok":false,"error":"no such session"})), Some(true) => fwd(cx, s, json!({"cmd":"drop","sid":sid})), Some(false) => fwd(cx, s, json!({"cmd":"kill","sid":sid,"then_drop":true})) }
}
/// prod109: candidates for the chat box (`@` file, `$` skill, `/` command), with the PC's own scan and ranking. The folder is the host's record of the
/// session (run_cwd, else cwd) - never a path from the phone. shortcut: rescans per request (files capped at 150 ms), cache if it ever feels slow.
fn suggest(cx: &Ctx, s: &mut TcpStream, sid: Option<u64>, b: &Value) {
    use crate::trigger as t;
    let (Some(sid), Some(kind)) = (sid, b["kind"].as_str().filter(|k| matches!(*k, "file" | "skill" | "command"))) else { return jresp(s, 400, json!({"ok":false,"error":"bad request"})) };
    let q = b["q"].as_str().unwrap_or(""); if q.chars().count() > 100 || q.chars().any(char::is_whitespace) { return jresp(s, 400, json!({"ok":false,"error":"bad request"})); }
    let cwd = match cx.be.request(&json!({"cmd":"list"})) { Ok(v) => v["sessions"].as_array().into_iter().flatten().find(|x| x["id"] == sid).map(|x| x["run_cwd"].as_str().filter(|c| !c.is_empty()).or(x["cwd"].as_str()).unwrap_or("").to_string()), Err(e) => return jresp(s, 409, json!({"ok":false,"error":e})) };
    let Some(cwd) = cwd.filter(|c| std::path::Path::new(c).is_dir()) else { return jresp(s, 409, json!({"ok":false,"error":"no folder"})) };
    let (cwd, home) = (PathBuf::from(cwd), t::home_dir());
    let (items, cut) = match kind { "file" => t::scan_files(&cwd, t::FILE_CAP, t::FILE_MS), "skill" => (t::scan_skills(&home, &cwd), false), _ => (t::scan_commands(&home, &cwd), false) };
    let out: Vec<Value> = t::filter(&items, q, 30).into_iter().map(|i| json!({"name":items[i].name,"desc":items[i].desc})).collect();
    jresp(s, 200, json!({"ok":true,"items":out,"cut":cut}))
}
/// prod109: create / edit a launch template. Only name, permission_mode and cwd come from the phone; the host copies command / args / advisor itself and
/// checks the folder against the offered list.
fn template_save(cx: &Ctx, s: &mut TcpStream, b: &Value) {
    let mut req = json!({"cmd":"remote_tpl_save"});
    let Some(name) = b["name"].as_str() else { return jresp(s, 400, json!({"ok":false,"error":"bad request"})) };
    req["name"] = name.into();
    if let Some(o) = b["orig"].as_str() { req["orig"] = o.into(); }
    if let Some(c) = b["cwd"].as_str() { req["cwd"] = c.into(); }
    // prod127: a template is agent (+ Claude model) + permission + 司令塔 + 慎重 + folder; only these reach the host, each checked against the same short lists the create form offers
    if let Some(a) = b.get("agent").filter(|a| !a.is_null()) { let Some(a) = a.as_str().filter(|a| ["claude", "opencode", "codex", "antigravity"].contains(a)) else { return jresp(s, 400, json!({"ok":false,"error":"bad agent"})) }; req["agent"] = a.into(); }
    let agy = b["agent"] == "antigravity"; // prod141: an agy id ("" = none); a template only writes config.json, the host checks it again
    if let Some(m) = b.get("model").filter(|m| !m.is_null()) { let Some(m) = m.as_str().filter(|m| if agy { crate::workers::model_ok(m) && !m.starts_with('-') } else { ["sonnet", "opus"].contains(m) }) else { return jresp(s, 400, json!({"ok":false,"error":"bad model"})) }; req["model"] = m.into(); }
    for k in ["orch", "careful"] { if let Some(v) = b.get(k).filter(|v| !v.is_null()) { let Some(v) = v.as_bool() else { return jresp(s, 400, json!({"ok":false,"error":"bad option"})) }; req[k] = v.into(); } }
    if let Some(e) = b.get("effort").filter(|e| !e.is_null()) { let Some(e) = e.as_str().filter(|e| e.is_empty() || EFFORTS.contains(e)) else { return jresp(s, 400, json!({"ok":false,"error":"bad effort"})) }; req["effort"] = e.into(); }
    let mut b2 = b.clone(); if b2["permission_mode"] == "" { b2["permission_mode"] = Value::Null; }
    if perm_of(&b2, &mut req).is_err() { return jresp(s, 400, json!({"ok":false,"error":"bad permission_mode"})); }
    fwd(cx, s, req)
}
/// prod109: the two usage gauges as the PC draws them (official percentage when known, else tokens / the window's ceiling) - and nothing else
/// of the host's aggregate (its per-project list names folders outside the offered set).
pub fn usage_view(u: &Value) -> Value {
    use crate::usage::{gauge_scale, CAL_W5, CAL_W7, D7, H5};
    let mut out = json!({"ok":true,"at":u["at"]});
    for (k, fk, sk, cal, len) in [("w5", "f5", "s5", CAL_W5, H5), ("w7", "f7", "s7", CAL_W7, D7)] {
        let cap = u[fk]["cap"].as_u64().filter(|c| *c > 0);
        let scale = gauge_scale(cap, cal);
        let pct = match u["off"][k]["pct"].as_f64() { Some(p) => p.max(0.0), None if scale > 0 => u[k]["total"].as_u64().unwrap_or(0) as f64 * 100.0 / scale as f64, None => 0.0 };
        out[k] = json!({"pct":pct,"official":u["off"][k]["pct"].is_number(),"reset":u["win"][sk].as_u64().map(|s| s + len),"eta":if cap.is_some() { u[fk]["eta"].clone() } else { Value::Null },"reaches":u[fk]["reaches"] == true});
    }
    out
}
/// prod130: what `claude --effort` accepts (claude --help). The host holds the same list and re-checks.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
fn norm_dir(p: &str) -> String { p.replace('\\', "/").trim_end_matches('/').to_lowercase() }
/// prod106: create a session. Template and folder must come from the host's `remote_choices` (re-read on every call, so a PC-side change applies at once);
/// the host command is rebuilt here from those, never from the request (no model, command or free path). prod108 (user decision 2026-12-02): the phone
/// may choose `permission_mode`, but only from the four known names; bypassPermissions is forwarded with the host's ui_token, the same proof the local
/// UI uses, so a plain pipe client still cannot ask for it.
fn create(cx: &Ctx, s: &mut TcpStream, b: &Value) {
    let bad = |s: &mut TcpStream, e: &str| jresp(s, 400, json!({"ok":false,"error":e}));
    let ch = match cx.be.request(&json!({"cmd":"remote_choices"})) { Ok(v) if v["ok"] != false => v, Ok(v) => return jresp(s, 409, v), Err(e) => return jresp(s, 409, json!({"ok":false,"error":e})) };
    // prod127: `template` (a preset) and/or the three independent picks: agent (+ model for Claude), permission_mode, orch (司令塔), careful (慎重). At least one of template / agent is needed.
    let mut req = json!({"cmd":"new"});
    match b.get("template").filter(|t| !t.is_null()) {
        Some(t) => { let Some(t) = t.as_str().filter(|t| ch["templates"].as_array().into_iter().flatten().any(|x| x["name"] == *t)) else { return bad(s, "template not offered") }; req["template"] = t.into(); }
        None if b.get("agent").is_some_and(|a| !a.is_null()) => {}
        None => return bad(s, "template not offered"),
    }
    let agent = match b.get("agent").filter(|a| !a.is_null()) { None => None, Some(a) => { let Some(a) = a.as_str().filter(|a| ch["agents"].as_array().into_iter().flatten().any(|x| x["id"] == *a)) else { return bad(s, "agent not offered") }; req["agent"] = a.into(); Some(a) } };
    for k in ["orch", "careful"] { match b.get(k).filter(|v| !v.is_null()) { None => {} Some(v) => { let Some(v) = v.as_bool() else { return bad(s, "bad option") }; req[k] = v.into(); } } }
    if let Some(m) = b.get("model").filter(|m| !m.is_null()) {
        let Some(m) = m.as_str() else { return bad(s, "bad model") };
        if agent == Some("antigravity") { // prod141: only what this PC offers: agy's own list, or a model a template already carries
            let listed = ch["agents"].as_array().into_iter().flatten().any(|x| x["id"] == "antigravity" && x["variants"].as_array().into_iter().flatten().any(|v| v == m))
                || ch["templates"].as_array().into_iter().flatten().any(|x| x["pick"]["agent"] == "antigravity" && x["pick"]["model"] == m);
            if !m.is_empty() && !listed { return bad(s, "bad model"); }
        } else {
            if !["sonnet", "opus"].contains(&m) { return bad(s, "bad model"); }
            if agent.is_some_and(|a| a != "claude") { return bad(s, "model is for Claude only"); }
        }
        req["model"] = m.into();
    }
    if let Some(e) = b.get("effort").filter(|e| !e.is_null()) { let Some(e) = e.as_str().filter(|e| e.is_empty() || EFFORTS.contains(e)) else { return bad(s, "bad effort") }; req["effort"] = e.into(); }
    if agent.is_some_and(|a| a != "claude") && (req["orch"] == true || req["careful"] == true || req["effort"].as_str().is_some_and(|e| !e.is_empty())) { return bad(s, "orch / careful / effort are for Claude only"); }
    if perm_of(b, &mut req).is_err() { return bad(s, "bad permission_mode"); }
    if let Some(c) = b.get("cwd").filter(|c| !c.is_null()) {
        let Some(f) = c.as_str().and_then(|c| ch["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).find(|f| norm_dir(f) == norm_dir(c))) else { return bad(s, "folder not offered") };
        req["cwd"] = f.into();
    }
    if let Some(n) = b["name"].as_str() { let n: String = n.chars().filter(|c| !c.is_control()).take(40).collect(); if !n.trim().is_empty() { req["name"] = n.into(); } }
    let text = match b.get("text").filter(|t| !t.is_null()) { None => None, Some(t) => match t.as_str().filter(|t| !t.trim().is_empty() && t.chars().count() <= 20000) { Some(t) => Some(t.to_string()), None => return bad(s, "bad text") } };
    let v = match cx.be.request(&req) { Ok(v) if v["ok"] != false => v, Ok(v) => return jresp(s, 409, v), Err(e) => return jresp(s, 409, json!({"ok":false,"error":e})) };
    let Some(sid) = v["sid"].as_u64() else { return jresp(s, 409, json!({"ok":false,"error":"no session id"})) };
    let mut out = json!({"ok":true,"sid":sid});
    if let Some(t) = text { match cx.be.request(&json!({"cmd":"send","sid":sid,"text":t})) { Ok(r) if r["ok"] != false => out["sent"] = true.into(), Ok(r) => out["send_error"] = r["error"].clone(), Err(e) => out["send_error"] = e.into() } }
    jresp(s, 200, out)
}
fn fwd(cx: &Ctx, s: &mut TcpStream, req: Value) {
    match cx.be.request(&req) { Ok(v) if v["ok"] == false => jresp(s, 409, v), Ok(v) => jresp(s, 200, v), Err(e) => jresp(s, 409, json!({"ok":false,"error":e})) }
}

/// Long string values (a Write tool's whole file, a big tool result) are cut so a phone never pulls megabytes.
fn clip(v: Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > 4000 => Value::String(s.chars().take(4000).collect::<String>() + "…"),
        Value::Array(a) => Value::Array(a.into_iter().map(clip).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, clip(x))).collect()),
        x => x,
    }
}
/// Host push line -> (SSE event name, data) for what the phone may see. Terminals, command blocks, usage and everything else stay on the PC.
pub fn filter_event(line: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ev = v["ev"].as_str()?;
    match ev {
        "session" | "session_gone" | "replay_done" => Some((ev.into(), line.into())),
        "chat" => {
            let l = &v["line"];
            let ok = match l["type"].as_str()? {
                "hachiware_user" | "oreore_user" | "assistant" | "user" | "hachiware_answer" | "oreore_answer" | "result" => true,
                "control_request" => l["request"]["subtype"] == "can_use_tool",
                "stream_event" => l["event"]["delta"]["type"] == "text_delta",
                _ => false,
            };
            if !ok { return None; }
            let mut out = json!({"ev":"chat","sid":v["sid"],"line":clip(crate::mask::mask_value(l))});
            if v["replay"] == true { out["replay"] = true.into(); }
            Some(("chat".into(), out.to_string()))
        }
        _ => None,
    }
}

/// Server-sent events: the host's subscribe stream, filtered. Re-checks the key every second, so a revoked device is cut off at once.
fn events(cx: &Ctx, mut s: TcpStream, key: &str) {
    if cx.streams.fetch_add(1, Ordering::SeqCst) >= MAX_STREAMS { cx.streams.fetch_sub(1, Ordering::SeqCst); return jresp(&mut s, 409, json!({"ok":false,"error":"too many streams"})); }
    let _ = s.set_read_timeout(Some(Duration::from_millis(1))); // only used to notice the phone hanging up (peek below)
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n";
    if s.write_all(head.as_bytes()).is_ok() {
        let (tx, rx) = mpsc::channel::<String>(); let be = cx.be.clone();
        let done = Arc::new(AtomicBool::new(false)); let d2 = done.clone();
        std::thread::spawn(move || { let _ = be.stream(&d2, &mut |l| tx.send(l).is_ok()); });
        let mut idle = 0;
        loop {
            if cx.stop.load(Ordering::SeqCst) || cx.auth.check(key, now()).is_none() { break; }
            // the client closed (FIN / reset): stop now instead of at the next keepalive write
            match s.peek(&mut [0u8; 1]) { Ok(0) => break, Err(e) if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break, _ => {} }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(l) => { idle = 0; if let Some((ev, data)) = filter_event(&l) { if s.write_all(format!("event: {ev}\ndata: {data}\n\n").as_bytes()).is_err() { break; } } }
                Err(mpsc::RecvTimeoutError::Timeout) => { idle += 1; if idle >= 15 { idle = 0; if s.write_all(b": keepalive\n\n").is_err() { break; } } }
                Err(_) => break,
            }
        }
        done.store(true, Ordering::SeqCst); // the relay lets go of its pipe instance
    }
    cx.streams.fetch_sub(1, Ordering::SeqCst);
}

// ---------------------------------------------------------------- host-side switch
/// Owns the on/off state of the server. The host calls `apply` with the config on start, every few seconds, and after `remote_set`.
pub struct Manager { pub auth: Arc<Auth>, be: Arc<dyn Backend>, srv: Mutex<Option<(Server, u16)>>, test_bind: Option<IpAddr> }
impl Manager {
    /// `test_bind`: HACHIWARE_REMOTE_BIND (loopback only, for tests); normally None.
    pub fn new(dir: Option<PathBuf>, be: Arc<dyn Backend>, test_bind: Option<IpAddr>) -> Manager { Manager { auth: Arc::new(Auth::new(dir)), be, srv: Mutex::new(None), test_bind } }
    /// Idempotent. enabled=false stops everything (nothing listens). Err = could not (re)start now, e.g. no Tailscale address yet.
    pub fn apply(&self, enabled: bool, port: u16) -> Result<(), String> {
        let mut g = self.srv.lock().unwrap();
        if !enabled { *g = None; return Ok(()); }
        let ip = self.test_bind.or_else(tailscale_ip).ok_or("Tailscale の IP が見つかりません（Tailscale が起動していません）")?;
        if let Some((s, p)) = g.as_ref() { if s.addr.ip() == ip && *p == port { return Ok(()); } }
        *g = None; // let go of the old port first
        let s = start(ip, port, self.auth.clone(), self.be.clone(), self.test_bind.is_some()).map_err(|e| format!("{ip}:{port} を待ち受けできません: {e}"))?;
        *g = Some((s, port)); Ok(())
    }
    pub fn addr(&self) -> Option<SocketAddr> { self.srv.lock().unwrap().as_ref().map(|x| x.0.addr) }
    pub fn status(&self) -> Value {
        let d: Vec<Value> = self.auth.devices().iter().map(|d| json!({"id":d.id,"name":d.name,"created":d.created,"last":d.last})).collect();
        json!({"running":self.addr().is_some(),"addr":self.addr().map(|a| a.to_string()),"devices":d})
    }
    /// A pairing URL for the QR (token in the #fragment: never sent to the server, never in an access log).
    pub fn pair(&self) -> Result<Value, String> {
        let a = self.addr().ok_or("スマホ連携が動いていません")?;
        let t = self.auth.new_token(now());
        Ok(json!({"url":format!("http://{a}/#p={t}"),"expires_in":PAIR_TTL}))
    }
}

/// prod139: the QR as (side, dark modules row by row) - the settings screen draws them as filled squares, which scan better than a text font does.
pub fn qr_modules(data: &str) -> Result<(usize, Vec<bool>), String> {
    use qrcode::{Color, QrCode};
    let c = QrCode::new(data.as_bytes()).map_err(|e| e.to_string())?; Ok((c.width(), c.to_colors().into_iter().map(|x| x == Color::Dark).collect()))
}
/// QR as lines of half-block characters (2 rows per line), with a 2-module quiet zone.
pub fn qr_lines(data: &str) -> Result<Vec<String>, String> {
    use qrcode::{Color, QrCode};
    let c = QrCode::new(data.as_bytes()).map_err(|e| e.to_string())?; let w = c.width(); let cols = c.to_colors();
    let dark = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < w && cols[y as usize * w + x as usize] == Color::Dark;
    let q = 2i64; let mut out = vec![];
    let mut y = -q; while y < w as i64 + q {
        out.push(((-q)..(w as i64 + q)).map(|x| match (dark(x, y), dark(x, y + 1)) { (true, true) => '█', (true, false) => '▀', (false, true) => '▄', _ => ' ' }).collect());
        y += 2;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    /// The "session peer": records every request and answers like the host would.
    struct Fake { seen: Mutex<Vec<Value>>, lines: Vec<String>, live: AtomicUsize }
    impl Backend for Fake {
        fn request(&self, v: &Value) -> Result<Value, String> {
            self.seen.lock().unwrap().push(v.clone());
            match v["cmd"].as_str() {
                Some("remote_choices") => Ok(json!({"ok":true,"templates":[{"name":"標準","perm_mode":"default","cwd":null},{"name":"全自動","perm_mode":"bypassPermissions","cwd":null}],"folders":["C:\\work\\a","D:/b/"],"agents":[{"id":"claude"},{"id":"opencode"},{"id":"codex"}]})),
                Some("config_get") => Ok(json!({"ok":true,"theme":"chatora"})),
                Some("new") => Ok(json!({"ok":true,"sid":7})),
                Some("list") => Ok(json!({"ok":true,"sessions":[{"id":1,"name":"demo","state":"waiting","pending":1,"cwd":env!("CARGO_MANIFEST_DIR"),"run_cwd":""},{"id":2,"name":"old","state":"done","pending":0}]})), _ => Ok(json!({"ok":true})) }
        }
        fn stream(&self, stop: &AtomicBool, on_line: &mut dyn FnMut(String) -> bool) -> Result<(), String> {
            self.live.fetch_add(1, Ordering::SeqCst);
            for l in &self.lines { if !on_line(l.clone()) { self.live.fetch_sub(1, Ordering::SeqCst); return Ok(()); } }
            while !stop.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(20)); } // like the real relay: ends when told to
            self.live.fetch_sub(1, Ordering::SeqCst); Ok(())
        }
    }
    fn lines() -> Vec<String> { vec![
        json!({"ev":"session","id":1,"name":"demo"}).to_string(),
        json!({"ev":"chat","sid":1,"line":{"type":"hachiware_user","text":"こんにちは sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz"},"replay":true}).to_string(),
        json!({"ev":"chat","sid":1,"line":{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}}).to_string(),
        json!({"ev":"term","tid":1,"data":"c2VjcmV0"}).to_string(),
        json!({"ev":"usage","w5":{}}).to_string(),
        json!({"ev":"chat","sid":1,"line":{"type":"system","subtype":"hook_x"}}).to_string(),
        json!({"ev":"replay_done"}).to_string(),
    ] }
    fn up() -> (Server, Arc<Auth>, Arc<Fake>) {
        let auth = Arc::new(Auth::new(None)); let fake = Arc::new(Fake { seen: Mutex::new(vec![]), lines: lines(), live: AtomicUsize::new(0) });
        let srv = start("127.0.0.1".parse().unwrap(), 0, auth.clone(), fake.clone(), true).unwrap(); (srv, auth, fake)
    }
    /// One raw HTTP exchange; returns (status, body).
    fn http(a: SocketAddr, method: &str, path: &str, hdrs: &[(&str, &str)], body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(a).unwrap(); s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n", body.len());
        for (k, v) in hdrs { req += &format!("{k}: {v}\r\n"); } req += "\r\n"; req += body;
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new(); let _ = s.read_to_string(&mut out);
        let code = out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (code, out.split_once("\r\n\r\n").map(|x| x.1.to_string()).unwrap_or_default())
    }
    fn pair(a: SocketAddr, auth: &Auth) -> String {
        let t = auth.new_token(now());
        let (c, b) = http(a, "POST", "/api/pair", &[("X-HW", "1")], &json!({"token":t,"name":"テスト機"}).to_string()); assert_eq!(c, 200, "{b}");
        serde_json::from_str::<Value>(&b).unwrap()["key"].as_str().unwrap().to_string()
    }

    #[test] fn only_tailscale_addresses_are_bindable() {
        for ok in ["100.64.0.1", "100.101.102.103", "100.127.255.254", "fd7a:115c:a1e0::1"] { assert!(is_tailscale(ok.parse().unwrap()), "{ok}"); }
        for no in ["0.0.0.0", "127.0.0.1", "192.168.0.5", "10.0.0.1", "100.63.0.1", "100.128.0.1", "::", "::1", "fe80::1"] { assert!(!is_tailscale(no.parse().unwrap()), "{no}"); }
        let auth = Arc::new(Auth::new(None)); let be: Arc<dyn Backend> = Arc::new(Fake { seen: Mutex::new(vec![]), lines: vec![], live: AtomicUsize::new(0) });
        for bad in ["0.0.0.0", "192.168.0.5", "127.0.0.1", "::"] { assert!(start(bad.parse().unwrap(), 0, auth.clone(), be.clone(), false).is_err(), "{bad} must be refused"); }
        assert!(start("0.0.0.0".parse().unwrap(), 0, auth.clone(), be.clone(), true).is_err(), "test mode still refuses non-loopback");
    }
    #[test] fn disabled_means_nothing_listens() {
        let m = Manager::new(None, Arc::new(Fake { seen: Mutex::new(vec![]), lines: vec![], live: AtomicUsize::new(0) }), Some("127.0.0.1".parse().unwrap()));
        m.apply(false, 0).unwrap(); assert!(m.addr().is_none() && m.pair().is_err());
        m.apply(true, 0).unwrap(); let a = m.addr().unwrap();
        assert!(TcpStream::connect(a).is_ok());
        m.apply(false, 0).unwrap(); assert!(m.addr().is_none());
        std::thread::sleep(Duration::from_millis(200)); assert!(TcpStream::connect(a).is_err(), "port must be closed after disabling");
    }
    #[test] fn unauthenticated_requests_are_refused() {
        let (srv, _a, fake) = up(); let a = srv.addr;
        for (m, p) in [("GET", "/api/sessions"), ("GET", "/api/events"), ("POST", "/api/send"), ("POST", "/api/answer"), ("GET", "/api/other"), ("POST", "/api/end"), ("POST", "/api/fork"), ("POST", "/api/archive"), ("POST", "/api/rename"), ("GET", "/api/usage"), ("POST", "/api/suggest"), ("POST", "/api/template"), ("POST", "/api/template_delete")] {
            assert_eq!(http(a, m, p, &[("X-HW", "1")], r#"{"sid":1,"text":"x","request_id":"r","allow":true}"#).0, 401, "{m} {p}");
        }
        assert_eq!(http(a, "GET", "/api/sessions", &[("Authorization", "Bearer deadbeef")], "").0, 401);
        assert_eq!(http(a, "GET", "/api/sessions", &[("Cookie", "hw=deadbeef")], "").0, 401);
        assert_eq!(http(a, "POST", "/api/pair", &[("X-HW", "1")], r#"{"token":"nope"}"#).0, 403);
        assert!(fake.seen.lock().unwrap().is_empty(), "nothing reached the host");
        let (c, pg) = http(a, "GET", "/", &[], ""); assert_eq!(c, 200); // the page itself carries no data, only the colour key (prod113)
        assert!(pg.contains("name=\"hw-theme\" content=\"chatora\""), "theme key follows the host config");
    }
    #[test] fn pairing_token_expires_and_is_single_use() {
        let auth = Auth::new(None);
        let t = auth.new_token(1000);
        assert!(auth.redeem(&t, "a", 1000 + PAIR_TTL).is_none(), "expired at the deadline");
        assert!(auth.redeem(&t, "a", 1001).is_none(), "an expired token is spent, not revivable");
        let t = auth.new_token(1000);
        let (_, key) = auth.redeem(&t, "a", 1000 + PAIR_TTL - 1).expect("valid just before the deadline");
        assert!(auth.redeem(&t, "b", 1001).is_none(), "second use refused");
        assert!(auth.check(&key, 2000).is_some());
        assert!(auth.redeem("", "x", 1001).is_none() && auth.redeem("zz", "x", 1001).is_none());
        // two live tokens do not interfere
        let (t1, t2) = (auth.new_token(5000), auth.new_token(5000)); assert_ne!(t1, t2);
        assert!(auth.redeem(&t2, "x", 5001).is_some() && auth.redeem(&t1, "y", 5001).is_some());
    }
    #[test] fn revoked_key_is_refused_and_only_that_device() {
        let (srv, auth, _f) = up(); let a = srv.addr;
        let (k1, k2) = (pair(a, &auth), pair(a, &auth));
        for k in [&k1, &k2] { assert_eq!(http(a, "GET", "/api/sessions", &[("Authorization", &format!("Bearer {k}"))], "").0, 200); }
        let d = auth.devices(); assert_eq!(d.len(), 2); assert!(d[0].name == "テスト機");
        assert!(auth.revoke(d[0].id) && !auth.revoke(d[0].id));
        assert_eq!(http(a, "GET", "/api/sessions", &[("Authorization", &format!("Bearer {k1}"))], "").0, 401);
        assert_eq!(http(a, "GET", "/api/sessions", &[("Cookie", &format!("hw={k2}"))], "").0, 200, "the other device stays");
    }
    #[test] fn devices_survive_restart_and_store_only_a_hash() {
        let dir = std::env::temp_dir().join(format!("hw-remote-{}", random_hex(4))); std::fs::create_dir_all(&dir).unwrap();
        let a = Auth::new(Some(dir.clone())); let t = a.new_token(10); let (_, key) = a.redeem(&t, "x", 11).unwrap();
        let raw = std::fs::read_to_string(dir.join("remote_devices.json")).unwrap(); assert!(!raw.contains(&key), "the key itself is never stored");
        let b = Auth::new(Some(dir.clone())); assert!(b.check(&key, 12).is_some()); assert!(b.revoke(1));
        assert!(Auth::new(Some(dir.clone())).check(&key, 13).is_none(), "revocation is persistent"); let _ = std::fs::remove_dir_all(dir);
    }
    #[test] fn list_send_answer_round_trip_with_a_dummy_session() {
        let (srv, auth, fake) = up(); let a = srv.addr; let k = pair(a, &auth); let bearer = format!("Bearer {k}");
        let h = [("Authorization", bearer.as_str()), ("X-HW", "1")];
        let (c, b) = http(a, "GET", "/api/sessions", &h, ""); assert_eq!(c, 200); assert!(b.contains("\"demo\""), "{b}");
        let (c, _) = http(a, "POST", "/api/send", &h, r#"{"sid":1,"text":"やって","permission_mode":"bypassPermissions","cmd":"new"}"#); assert_eq!(c, 200);
        let (c, _) = http(a, "POST", "/api/answer", &h, r#"{"sid":1,"request_id":"r1","allow":true,"always":true,"permission_mode":"bypassPermissions"}"#); assert_eq!(c, 200);
        assert_eq!(http(a, "POST", "/api/send", &h, r#"{"sid":1,"text":"  "}"#).0, 400);
        assert_eq!(http(a, "POST", "/api/answer", &h, r#"{"sid":1,"allow":true}"#).0, 400);
        assert_eq!(http(a, "POST", "/api/new", &h, r#"{"name":"x"}"#).0, 404, "no such route");
        assert_eq!(http(a, "POST", "/api/send", &[("Authorization", bearer.as_str())], r#"{"sid":1,"text":"x"}"#).0, 403, "needs the X-HW header (cross-site forms)");
        let seen = fake.seen.lock().unwrap().clone();
        assert_eq!(seen, vec![json!({"cmd":"list"}), json!({"cmd":"send","sid":1,"text":"やって"}), json!({"cmd":"answer","sid":1,"request_id":"r1","allow":true})],
            "only the three whitelisted commands reach the host, built from validated fields (no permission_mode, no always)");
    }

    #[test] fn session_operations_map_to_host_commands_and_need_the_header() {
        let (srv, auth, fake) = up(); let a = srv.addr;
        let k = pair(a, &auth); let bearer = format!("Bearer {k}"); let h = [("Authorization", bearer.as_str()), ("X-HW", "1")];
        for p in ["end", "fork", "archive", "rename", "suggest", "template", "template_delete"] { assert_eq!(http(a, "POST", &format!("/api/{p}"), &[("Authorization", bearer.as_str())], r#"{"sid":1}"#).0, 403, "{p}: cross-site form"); }
        assert_eq!(http(a, "POST", "/api/end", &h, r#"{"sid":1}"#).0, 200);
        assert_eq!(http(a, "POST", "/api/end", &h, r#"{}"#).0, 400);
        assert_eq!(http(a, "POST", "/api/fork", &h, r#"{"sid":1}"#).0, 200);
        assert_eq!(http(a, "POST", "/api/archive", &h, r#"{"sid":1}"#).0, 200, "live: end then drop");
        assert_eq!(http(a, "POST", "/api/archive", &h, r#"{"sid":2}"#).0, 200, "finished: drop");
        assert_eq!(http(a, "POST", "/api/archive", &h, r#"{"sid":9}"#).0, 409, "unknown session");
        assert_eq!(http(a, "POST", "/api/rename", &h, r#"{"sid":1,"name":"  新\u0007名前  "}"#).0, 200);
        for bad in [r#"{"sid":1,"name":"   "}"#, r#"{"sid":1}"#, r#"{"name":"x"}"#] { assert_eq!(http(a, "POST", "/api/rename", &h, bad).0, 400, "{bad}"); }
        let seen = fake.seen.lock().unwrap().clone();
        let has = |v: Value| assert!(seen.contains(&v), "{v} not in {seen:?}");
        has(json!({"cmd":"kill","sid":1})); has(json!({"cmd":"fork","sid":1})); has(json!({"cmd":"kill","sid":1,"then_drop":true})); has(json!({"cmd":"drop","sid":2})); has(json!({"cmd":"rename","sid":1,"name":"新名前"}));
    }
    #[test] fn usage_shows_only_the_two_gauges() {
        use crate::usage::{CAL_W5, H5};
        let u = json!({"at":1000,"w5":{"total":CAL_W5/2},"w7":{"total":0},"f5":{"cap":null,"eta":null,"reaches":false},"f7":{"cap":null},"win":{"s5":500,"s7":0},"sessions":[{"cwd":"C:/secret/elsewhere"}],"ctx":{"1":{}}});
        let v = usage_view(&u);
        assert!((v["w5"]["pct"].as_f64().unwrap() - 50.0).abs() < 0.01 && v["w5"]["reset"] == 500 + H5 && v["w5"]["official"] == false, "{v}");
        assert!(!v.to_string().contains("secret") && v.get("sessions").is_none() && v.get("ctx").is_none(), "{v}");
        let mut o = u.clone(); o["off"] = json!({"w5":{"pct":37.5}}); assert_eq!(usage_view(&o)["w5"]["pct"], 37.5);
        let (srv, auth, _f) = up(); let k = pair(srv.addr, &auth);
        let (c, b) = http(srv.addr, "GET", "/api/usage", &[("Authorization", &format!("Bearer {k}"))], ""); assert_eq!(c, 200, "{b}"); assert!(b.contains("\"w5\"") && b.contains("\"w7\""));
    }
    #[test] fn suggest_scans_the_hosts_folder_never_a_phone_path() {
        let (srv, auth, _f) = up(); let a = srv.addr; let k = pair(a, &auth); let bearer = format!("Bearer {k}"); let h = [("Authorization", bearer.as_str()), ("X-HW", "1")];
        let (c, b) = http(a, "POST", "/api/suggest", &h, r#"{"sid":1,"kind":"file","q":"cargo.t","cwd":"C:/Windows"}"#);
        assert!(c == 200 && b.contains("Cargo.toml") && !b.contains("notepad"), "{b}");
        let (c, b) = http(a, "POST", "/api/suggest", &h, r#"{"sid":1,"kind":"command","q":"comp"}"#); assert!(c == 200 && b.contains("compact"), "{b}");
        for bad in [r#"{"sid":1,"kind":"dir","q":""}"#, r#"{"sid":1,"kind":"file","q":"a b"}"#, r#"{"kind":"file","q":""}"#] { assert_eq!(http(a, "POST", "/api/suggest", &h, bad).0, 400, "{bad}"); }
        assert_eq!(http(a, "POST", "/api/suggest", &h, r#"{"sid":2,"kind":"file","q":""}"#).0, 409, "no folder on record");
    }
    #[test] fn template_save_forwards_only_name_mode_and_folder() {
        let (srv, auth, fake) = up(); let a = srv.addr; let k = pair(a, &auth); let bearer = format!("Bearer {k}"); let h = [("Authorization", bearer.as_str()), ("X-HW", "1")];
        let body = r#"{"orig":"標準","name":"新","permission_mode":"acceptEdits","cwd":"D:/b/","command":"cmd","args":["--x"],"effort":"high","advisor":"x"}"#;
        assert_eq!(http(a, "POST", "/api/template", &h, body).0, 200);
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"name":"x","permission_mode":"yolo"}"#).0, 400);
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"name":"x","permission_mode":7}"#).0, 400);
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"permission_mode":"plan"}"#).0, 400, "name is required");
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"name":"y","permission_mode":""}"#).0, 200, "empty = follow the default");
        assert_eq!(http(a, "POST", "/api/template_delete", &h, r#"{"name":"新"}"#).0, 200);
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"name":"o","agent":"claude","model":"opus","orch":true,"careful":true,"permission_mode":"default"}"#).0, 200);
        for bad in [r#"{"name":"x","agent":"gpt"}"#, r#"{"name":"x","model":"haiku"}"#, r#"{"name":"x","orch":1}"#] { assert_eq!(http(a, "POST", "/api/template", &h, bad).0, 400, "{bad}"); }
        let seen = fake.seen.lock().unwrap().clone();
        assert!(seen.contains(&json!({"cmd":"remote_tpl_save","name":"新","orig":"標準","cwd":"D:/b/","permission_mode":"acceptEdits","effort":"high"})), "{seen:?}");
        assert!(seen.contains(&json!({"cmd":"remote_tpl_save","name":"y"})), "{seen:?}");
        assert!(seen.contains(&json!({"cmd":"remote_tpl_del","name":"新"})));
        assert!(!seen.iter().any(|v| v["cmd"] == "remote_tpl_save" && (v.get("command").is_some() || v.get("args").is_some())));
        assert_eq!(http(a, "POST", "/api/template", &h, r#"{"name":"e","effort":"xhigh"}"#).0, 200);
        for bad in [r#"{"name":"x","effort":"extra"}"#, r#"{"name":"x","effort":3}"#] { assert_eq!(http(a, "POST", "/api/template", &h, bad).0, 400, "{bad}"); }
        assert!(fake.seen.lock().unwrap().contains(&json!({"cmd":"remote_tpl_save","name":"e","effort":"xhigh"})));
        assert!(seen.contains(&json!({"cmd":"remote_tpl_save","name":"o","agent":"claude","model":"opus","orch":true,"careful":true,"permission_mode":"default"})), "{seen:?}");
    }
    #[test] fn create_uses_only_offered_template_and_folder_and_a_known_permission_mode() {
        let (srv, auth, fake) = up(); let a = srv.addr;
        let body = r#"{"template":"標準","cwd":"c:/WORK/a/","name":"phone","text":"はじめ","permission_mode":"bypassPermissions","command":"cmd","advisor":"x"}"#;
        assert_eq!(http(a, "POST", "/api/create", &[("X-HW", "1")], body).0, 401, "needs a key");
        let k = pair(a, &auth); let bearer = format!("Bearer {k}"); let h = [("Authorization", bearer.as_str()), ("X-HW", "1")];
        assert_eq!(http(a, "POST", "/api/create", &[("Authorization", bearer.as_str())], body).0, 403, "cross-site form");
        let (c, b) = http(a, "GET", "/api/choices", &h, ""); assert!(c == 200 && b.contains("標準") && b.contains("全自動") && b.contains("D:/b/"), "bypass templates are offered too: {b}");
        let n = fake.seen.lock().unwrap().len();
        for (bad, why) in [(r#"{"template":"全部自動 ⚠"}"#, "template not on the list"), (r#"{}"#, "no template"), (r#"{"template":"標準","cwd":"C:\\Windows"}"#, "folder not on the list"),
            (r#"{"template":"標準","cwd":"c:/work/a/.."}"#, "dot-dot"), (r#"{"template":"標準","cwd":5}"#, "non-string folder"), (r#"{"template":"標準","text":"  "}"#, "blank text"),
            (r#"{"template":"標準","permission_mode":"nope"}"#, "unknown permission mode"), (r#"{"template":"標準","permission_mode":5}"#, "non-string permission mode"), (r#"{"template":"標準","model":"x"}"#, "unknown model"), (r#"{"template":"標準","agent":"gpt"}"#, "unknown agent"), (r#"{"agent":"codex","orch":true}"#, "司令塔 outside Claude"), (r#"{"agent":"opencode","model":"opus"}"#, "a Claude model for another CLI"), (r#"{"template":"標準","careful":"yes"}"#, "non-bool option")] {
            assert_eq!(http(a, "POST", "/api/create", &h, bad).0, 400, "{why}");
        }
        assert!(!fake.seen.lock().unwrap()[n..].iter().any(|v| v["cmd"] == "new" || v["cmd"] == "send"), "a refused create never reaches the host");
        let (c, b) = http(a, "POST", "/api/create", &h, body); assert!(c == 200 && b.contains("\"sid\":7") && b.contains("\"sent\":true"), "{b}");
        let seen = fake.seen.lock().unwrap()[n..].to_vec();
        let new = seen.iter().find(|v| v["cmd"] == "new").expect("new reached the host");
        assert_eq!((new["template"].as_str(), new["cwd"].as_str(), new["name"].as_str()), (Some("標準"), Some("C:\\work\\a"), Some("phone")), "built from validated fields; the host's spelling of the folder: {seen:?}");
        assert_eq!(new["permission_mode"], "bypassPermissions", "the phone's pick is forwarded: {seen:?}");
        assert!(new.get("model").is_none() && new.get("command").is_none() && new.get("always").is_none(), "nothing else from the body: {seen:?}");
        assert!(seen.contains(&json!({"cmd":"send","sid":7,"text":"はじめ"})));
        // plan is a known name and is forwarded as-is; omitting it leaves the template / config default in charge
        assert_eq!(http(a, "POST", "/api/create", &h, r#"{"template":"標準","permission_mode":"plan"}"#).0, 200);
        assert_eq!(fake.seen.lock().unwrap().last().unwrap()["permission_mode"], "plan");
        assert_eq!(http(a, "POST", "/api/create", &h, r#"{"template":"標準"}"#).0, 200);
        assert!(fake.seen.lock().unwrap().last().unwrap().get("permission_mode").is_none());
        // prod127: the three picks without a template, and with one (a preset the form was filled from)
        assert_eq!(http(a, "POST", "/api/create", &h, r#"{"agent":"claude","model":"opus","permission_mode":"default","orch":true,"careful":false,"cwd":"D:/b/"}"#).0, 200);
        let l = fake.seen.lock().unwrap().iter().rev().find(|v| v["cmd"] == "new").cloned().unwrap();
        assert_eq!((l["agent"].as_str(), l["model"].as_str(), l["permission_mode"].as_str(), l["orch"].as_bool(), l["careful"].as_bool(), l.get("template").is_none()), (Some("claude"), Some("opus"), Some("default"), Some(true), Some(false), true), "{l}");
        assert_eq!(http(a, "POST", "/api/create", &h, r#"{"template":"標準","agent":"opencode","permission_mode":"bypassPermissions","orch":false}"#).0, 200);
        let l = fake.seen.lock().unwrap().iter().rev().find(|v| v["cmd"] == "new").cloned().unwrap();
        assert_eq!((l["template"].as_str(), l["agent"].as_str(), l["permission_mode"].as_str(), l.get("model").is_none()), (Some("標準"), Some("opencode"), Some("bypassPermissions"), true), "{l}");
        // prod130: effort - all five Claude levels, "" = default; anything else (or a non-Claude agent) is refused
        for e in ["low", "medium", "high", "xhigh", "max", ""] { assert_eq!(http(a, "POST", "/api/create", &h, &format!(r#"{{"agent":"claude","effort":"{e}"}}"#)).0, 200, "{e}"); assert_eq!(fake.seen.lock().unwrap().last().unwrap()["effort"], e); }
        for bad in [r#"{"agent":"claude","effort":"extra"}"#, r#"{"agent":"claude","effort":7}"#, r#"{"agent":"codex","effort":"max"}"#] { assert_eq!(http(a, "POST", "/api/create", &h, bad).0, 400, "{bad}"); }
        assert_eq!(http(a, "POST", "/api/create", &h, r#"{"agent":"codex","effort":""}"#).0, 200, "an empty effort is just the default");
        auth.revoke(1); assert_eq!(http(a, "POST", "/api/create", &h, body).0, 401, "a revoked device cannot create");
        assert_eq!(http(a, "GET", "/api/choices", &h, "").0, 401);
    }
    #[test] fn event_stream_is_filtered_masked_and_cut_on_revoke() {
        let (srv, auth, _f) = up(); let a = srv.addr; let k = pair(a, &auth);
        let mut s = TcpStream::connect(a).unwrap(); s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(s, "GET /api/events HTTP/1.1\r\nHost: x\r\nCookie: hw={k}\r\n\r\n").unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap()); let mut got = String::new();
        loop { let mut l = String::new(); if r.read_line(&mut l).unwrap() == 0 { break; } got += &l; if l.starts_with("data:") && l.contains("replay_done") { break; } }
        assert!(got.starts_with("HTTP/1.1 200") && got.contains("text/event-stream"));
        assert!(got.contains("event: session") && got.contains("event: chat") && got.contains("can_use_tool") && got.contains("こんにちは"));
        assert!(!got.contains("event: term") && !got.contains("usage") && !got.contains("hook_x") && !got.contains("c2VjcmV0"), "terminal / usage / noise never leave the PC: {got}");
        assert!(!got.contains("sk-ant-api03"), "secrets are masked: {got}");
        auth.revoke(1);
        let mut rest = String::new(); let _ = r.read_to_string(&mut rest); // the server hangs up within ~1 s
        assert!(rest.trim().is_empty(), "{rest}");
        assert_eq!(http(a, "GET", "/api/events", &[("Cookie", &format!("hw={k}"))], "").0, 401);
    }
    #[test] fn disconnecting_phones_leave_no_relay_behind() {
        let (srv, auth, f) = up(); let a = srv.addr; let k = pair(a, &auth);
        for _ in 0..20 { // flaky mobile network: connect, read a little, vanish
            let mut s = TcpStream::connect(a).unwrap(); s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(s, "GET /api/events HTTP/1.1\r\nHost: x\r\nCookie: hw={k}\r\n\r\n").unwrap();
            let mut b = [0u8; 64]; let _ = s.read(&mut b); drop(s);
        }
        let t0 = std::time::Instant::now();
        while f.live.load(Ordering::SeqCst) > 0 && t0.elapsed() < Duration::from_secs(8) { std::thread::sleep(Duration::from_millis(100)); }
        assert_eq!(f.live.load(Ordering::SeqCst), 0, "every relay ended (each leaked relay would hold one of the host's 255 pipe instances)");
        assert_eq!(http(a, "GET", "/api/sessions", &[("Cookie", &format!("hw={k}"))], "").0, 200, "stream slots are free again");
    }
    #[test] fn filter_event_drops_what_the_phone_does_not_need() {
        assert!(filter_event("{\"ev\":\"term\",\"tid\":1}").is_none() && filter_event("garbage").is_none() && filter_event("{\"ev\":\"block\"}").is_none());
        assert!(filter_event(&json!({"ev":"chat","sid":1,"line":{"type":"stream_event","event":{"delta":{"type":"input_json_delta"}}}}).to_string()).is_none());
        assert!(filter_event(&json!({"ev":"chat","sid":1,"line":{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"a"}}}}).to_string()).is_some());
        let big = filter_event(&json!({"ev":"chat","sid":1,"line":{"type":"user","x":"a".repeat(9000)}}).to_string()).unwrap().1; assert!(big.len() < 5000);
    }
    #[test] fn a_slow_trickle_does_not_hold_a_slot_forever() {
        let (srv, _a, _f) = up(); let mut s = TcpStream::connect(srv.addr).unwrap();
        for _ in 0..12 { let _ = s.write_all(b"G"); std::thread::sleep(Duration::from_secs(1)); } // never finishes the header; the budget is 10 s in total
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut b = [0u8; 8]; let r = s.read(&mut b);
        assert!(!matches!(&r, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut), "server still holding the connection: {r:?}");
    }
    #[test] fn qr_renders() { let q = qr_lines("http://100.64.0.1:47631/#p=00112233445566778899aabbccddeeff").unwrap(); assert!(q.len() > 10 && q.iter().all(|l| l.chars().count() == q[0].chars().count())); }
}
