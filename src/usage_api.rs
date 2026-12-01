//! prod58 (spec 3.8): the official usage percentages (GET api.anthropic.com/api/oauth/usage), with the local transcript estimate as fallback.
//! The access token is read from Claude Code's own login file on EVERY fetch (so a token Claude Code refreshed is picked up) and is
//! only ever put into curl's stdin config: never logged, never in argv, never in any returned value. CLAUDE_CODE_OAUTH_TOKEN is never used (403 scope).
//! A 401 is answered by letting Claude Code refresh itself (one tiny `claude -p` run without that variable), never by our own refresh_token POST.
use serde_json::Value;
use std::path::PathBuf;

pub const MIN_INTERVAL: u64 = 300; // between fetches (5 min); doubled on failure up to MAX_INTERVAL
pub const MAX_INTERVAL: u64 = 3600;
pub const REFRESH_GAP: u64 = 1800; // between self-refresh attempts (30 min); doubled on failure up to MAX_REFRESH_GAP
pub const MAX_REFRESH_GAP: u64 = 6 * 3600;
pub const STALE: u64 = 1200; // an official reading older than this is dropped (the bars fall back to the local estimate)

#[derive(Clone, Debug, PartialEq)]
pub struct Official { pub p5: f64, pub p7: f64, pub at: u64 }
impl Official {
    pub fn json(&self) -> Value { serde_json::json!({"w5":{"pct":self.p5},"w7":{"pct":self.p7},"at":self.at}) }
}

pub enum Http { Ok(String), Unauthorized, Limited, Other }

/// The outside world, so the polling rules can be tested without network, files or processes.
pub trait World {
    fn token(&mut self) -> Option<String>;
    fn get(&mut self, token: &str) -> Http;
    /// Ask Claude Code to refresh its own login file. true = the run finished OK.
    fn self_refresh(&mut self) -> bool;
}

/// five_hour / seven_day utilization (%) from the API body.
pub fn parse(body: &str) -> Option<(f64, f64)> {
    let v: Value = serde_json::from_str(body).ok()?;
    Some((v["five_hour"]["utilization"].as_f64()?, v["seven_day"]["utilization"].as_f64()?))
}

pub struct Poller { next_fetch: u64, interval: u64, next_refresh: u64, refresh_gap: u64, last: Option<Official> }
impl Default for Poller { fn default() -> Self { Poller { next_fetch: 0, interval: MIN_INTERVAL, next_refresh: 0, refresh_gap: REFRESH_GAP, last: None } } }
impl Poller {
    /// Called often (every 30 s); only touches the network when due. Returns the official reading if it is fresh, else None (= use the local estimate).
    pub fn poll(&mut self, now: u64, w: &mut dyn World) -> Option<Official> {
        if now >= self.next_fetch { self.fetch(now, w); }
        self.last.clone().filter(|o| now.saturating_sub(o.at) <= STALE)
    }
    fn fail(&mut self, now: u64) { self.interval = (self.interval * 2).min(MAX_INTERVAL); self.next_fetch = now + self.interval; }
    fn fetch(&mut self, now: u64, w: &mut dyn World) {
        let Some(tok) = w.token() else { return self.fail(now) };
        let mut r = w.get(&tok);
        if matches!(r, Http::Unauthorized) && now >= self.next_refresh {
            self.next_refresh = now + self.refresh_gap; // counted even if it fails: at most one attempt per gap
            if w.self_refresh() { if let Some(t2) = w.token() { r = w.get(&t2); } } // the API is retried once, only after a refresh
            if matches!(r, Http::Unauthorized) { self.refresh_gap = (self.refresh_gap * 2).min(MAX_REFRESH_GAP); }
            else { self.refresh_gap = REFRESH_GAP; }
        }
        match r {
            Http::Ok(body) => match parse(&body) {
                Some((a, b)) => { self.last = Some(Official { p5: a, p7: b, at: now }); self.interval = MIN_INTERVAL; self.next_fetch = now + MIN_INTERVAL; }
                None => self.fail(now),
            },
            _ => self.fail(now),
        }
    }
}

/// Claude Code's config folder: HACHIWARE_CLAUDE_DIR (tests) > CLAUDE_CONFIG_DIR > %USERPROFILE%\.claude
pub fn claude_dir() -> PathBuf {
    crate::proto::env("CLAUDE_DIR").or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok()).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join(".claude"))
}

pub fn read_token() -> Option<String> {
    let t = std::fs::read_to_string(claude_dir().join(".credentials.json")).ok()?;
    let v: Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()?;
    v["claudeAiOauth"]["accessToken"].as_str().filter(|s| !s.is_empty()).map(String::from)
}

#[cfg(windows)]
mod real {
    use super::*;
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const NO_WINDOW: u32 = 0x0800_0000;
    pub struct Real;
    impl World for Real {
        fn token(&mut self) -> Option<String> { read_token() }
        fn get(&mut self, token: &str) -> Http {
            let url = crate::proto::env("USAGE_URL").unwrap_or_else(|| "https://api.anthropic.com/api/oauth/usage".into());
            let curl = crate::proto::env("CURL").unwrap_or_else(|| "curl.exe".into());
            let Ok(mut c) = Command::new(curl).args(["-sS", "-m", "20", "-K", "-", "-w", "\n%{http_code}"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW).spawn() else { return Http::Other };
            // header lines go through stdin so the token never appears on a command line
            let cfg = format!("url = \"{url}\"\nheader = \"Authorization: Bearer {token}\"\nheader = \"anthropic-beta: oauth-2025-04-20\"\nheader = \"User-Agent: claude-code/2.1.0\"\n");
            if let Some(mut s) = c.stdin.take() { let _ = s.write_all(cfg.as_bytes()); }
            let Ok(out) = c.wait_with_output() else { return Http::Other };
            let s = String::from_utf8_lossy(&out.stdout); let (body, code) = s.rsplit_once('\n').unwrap_or(("", ""));
            match code.trim() { "200" => Http::Ok(body.to_string()), "401" => Http::Unauthorized, "429" => Http::Limited, _ => Http::Other }
        }
        fn self_refresh(&mut self) -> bool {
            let bin = crate::proto::env("USAGE_CLAUDE").unwrap_or_else(|| "claude".into());
            let Ok(mut c) = Command::new(bin).args(["-p", "Reply with OK only", "--model", "haiku"]).env_remove("CLAUDE_CODE_OAUTH_TOKEN").current_dir(crate::proto::data_dir()) // fixed folder: never load a project's own Claude config/hooks
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW).spawn() else { return false };
            let t0 = std::time::Instant::now();
            loop {
                match c.try_wait() { Ok(Some(st)) => return st.success(), Ok(None) if t0.elapsed().as_secs() < 120 => std::thread::sleep(std::time::Duration::from_millis(500)), _ => { let _ = c.kill(); return false } }
            }
        }
    }
}
#[cfg(windows)]
pub use real::Real;

#[cfg(test)]
mod tests {
    use super::*;
    struct Mock { gets: Vec<Http>, refreshes: u32, refresh_ok: bool, tok: Option<&'static str>, calls: u32 }
    impl World for Mock {
        fn token(&mut self) -> Option<String> { self.tok.map(String::from) }
        fn get(&mut self, _t: &str) -> Http { self.calls += 1; if self.gets.is_empty() { Http::Other } else { self.gets.remove(0) } }
        fn self_refresh(&mut self) -> bool { self.refreshes += 1; self.refresh_ok }
    }
    fn m(gets: Vec<Http>, refresh_ok: bool) -> Mock { Mock { gets, refreshes: 0, refresh_ok, tok: Some("t"), calls: 0 } }
    const BODY: &str = r#"{"five_hour":{"utilization":37.0,"resets_at":"x"},"seven_day":{"utilization":12.5,"resets_at":"y"}}"#;

    #[test] fn parses_both_windows() { assert_eq!(parse(BODY), Some((37.0, 12.5))); assert_eq!(parse("{}"), None); assert_eq!(parse("nope"), None); }
    #[test] fn ok_is_returned_and_cached_for_five_minutes() {
        let (mut p, mut w) = (Poller::default(), m(vec![Http::Ok(BODY.into())], true));
        assert_eq!(p.poll(1000, &mut w).map(|o| (o.p5, o.p7)), Some((37.0, 12.5)));
        assert!(p.poll(1299, &mut w).is_some()); assert_eq!(w.calls, 1); // inside the interval: no second request
        w.gets.push(Http::Ok(BODY.into())); p.poll(1300, &mut w); assert_eq!(w.calls, 2);
    }
    #[test] fn limited_backs_off_and_stale_reading_falls_back() {
        let (mut p, mut w) = (Poller::default(), m(vec![Http::Ok(BODY.into()), Http::Limited, Http::Limited], true));
        p.poll(0, &mut w); p.poll(300, &mut w); // 429 -> interval 600
        assert_eq!(p.interval, 600); p.poll(899, &mut w); assert_eq!(w.calls, 2);
        assert!(p.poll(900, &mut w).is_some()); assert_eq!(p.interval, 1200); // 429 again; reading is 900 s old: still fresh
        assert!(p.poll(1201, &mut w).is_none()); // older than STALE: local estimate takes over
    }
    #[test] fn unauthorized_self_refreshes_once_then_retries_once() {
        let (mut p, mut w) = (Poller::default(), m(vec![Http::Unauthorized, Http::Ok(BODY.into())], true));
        assert!(p.poll(0, &mut w).is_some()); assert_eq!((w.refreshes, w.calls), (1, 2));
    }
    #[test] fn self_refresh_is_rate_limited_to_one_per_30_min_and_backs_off() {
        let (mut p, mut w) = (Poller::default(), m(vec![Http::Unauthorized], false));
        assert!(p.poll(0, &mut w).is_none()); assert_eq!(w.refreshes, 1);
        assert_eq!(p.refresh_gap, 3600); // failed refresh doubles the gap
        for t in [600u64, 1800, 3000] { w.gets.push(Http::Unauthorized); p.next_fetch = 0; p.poll(t, &mut w); } // fetches go on, refresh must not (next allowed at 1800)
        assert_eq!(w.refreshes, 2); // only the one at t=1800 (gap was counted from t=0 with the OLD 1800 s)
        w.gets.push(Http::Unauthorized); p.next_fetch = 0; p.poll(3600, &mut w); assert_eq!(w.refreshes, 2); // 1800 + 3600 = 5400 not reached
    }
    #[test] fn no_token_or_garbage_means_fallback_without_requests() {
        let mut w = m(vec![], true); w.tok = None; let mut p = Poller::default();
        assert!(p.poll(0, &mut w).is_none()); assert_eq!(w.calls, 0);
        let (mut p, mut w) = (Poller::default(), m(vec![Http::Ok("<html>".into())], true)); assert!(p.poll(0, &mut w).is_none());
    }
    #[test] fn token_is_read_from_the_login_file_each_time() {
        let d = std::env::temp_dir().join("hw-usage-api-test"); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"AAA"}}"#).unwrap();
        std::env::set_var("HACHIWARE_CLAUDE_DIR", &d);
        assert_eq!(read_token().as_deref(), Some("AAA"));
        std::fs::write(d.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"BBB"}}"#).unwrap();
        assert_eq!(read_token().as_deref(), Some("BBB"));
        std::env::remove_var("HACHIWARE_CLAUDE_DIR");
    }
}
