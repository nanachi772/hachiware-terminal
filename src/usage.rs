//! 3.8 usage view: local aggregation of the transcripts Claude Code keeps on this PC (~/.claude/projects/**/*.jsonl) - the breakdown and the fallback estimate.
//! This file reads ONLY those transcripts; the official percentages (and the login file) live in usage_api.rs (prod58).
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

pub const H5: u64 = 5 * 3600;
pub const D7: u64 = 7 * 86400;

/// prod38: default ceilings for the two sidebar gauges, used until a stop has been observed locally.
/// Calibrated against the official usage display on 2026-11-27 (5 h 65% at 26,987,315 tokens -> 41.5M;
/// week 33% at 190,163,884 -> 576M). Estimates, not promises: an observed limit always wins (see `gauge_scale`).
pub const CAL_W5: u64 = 41_500_000;
pub const CAL_W7: u64 = 576_000_000;

/// prod42: the official windows are fixed grids, not rolling: 5 h cells (07-12-17-22-03 JST) and a week from Tuesday 12:00 JST.
/// An anchor is any epoch on the grid; config.json keys `usage_anchor_5h` / `usage_anchor_week` (ISO, e.g. "2026-11-27T07:00:00+09:00") override it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Win { pub a5: u64, pub a7: u64 }
impl Default for Win { fn default() -> Self { Win { a5: parse_ts("2026-11-26T22:00:00Z").unwrap(), a7: parse_ts("2026-12-01T03:00:00Z").unwrap() } } }
impl Win {
    /// Start of the grid cell of length `len` that contains `now` (anchors after `now` work too).
    pub fn start(now: u64, anchor: u64, len: u64) -> u64 { (anchor as i64 + (now as i64 - anchor as i64).div_euclid(len as i64) * len as i64) as u64 }
    pub fn from_cfg(cfg: &Value) -> Win {
        let d = Win::default(); let g = |k: &str, d: u64| cfg.get(k).and_then(Value::as_str).and_then(parse_ts_off).unwrap_or(d);
        Win { a5: g("usage_anchor_5h", d.a5), a7: g("usage_anchor_week", d.a7) }
    }
}
/// "2026-11-27T07:00:00+09:00" / "...Z" -> epoch seconds.
pub fn parse_ts_off(s: &str) -> Option<u64> {
    let t = parse_ts(s)? as i64;
    let off = match s.get(19..) { Some("Z") | Some("") | None => 0, Some(o) if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
        let m = o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60; if o.starts_with('-') { -m } else { m } } _ => return None };
    u64::try_from(t - off).ok()
}

/// Denominator for a window's gauge: a limit observed at a real stop (usage-caps.json) wins over the
/// calibrated default. The two values are never blended, so a wide gap stays visible in the dump/report.
pub fn gauge_scale(observed: Option<u64>, calibrated: u64) -> u64 {
    observed.filter(|c| *c > 0).unwrap_or(calibrated)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rec { pub mid: String, pub sid: String, pub cwd: String, pub model: String, pub ts: u64, pub inp: u64, pub out: u64, pub cw: u64, pub cr: u64, pub sub: bool }

/// "2026-11-26T02:47:12.089Z" -> epoch seconds (UTC). Civil-date arithmetic, no dependency.
pub fn parse_ts(s: &str) -> Option<u64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400); let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    u64::try_from(days * 86400 + h * 3600 + mi * 60 + se).ok()
}

/// One transcript line -> a usage record (model replies with a usage block only). `fallback_sid` = file stem.
pub fn parse_line(line: &str, fallback_sid: &str) -> Option<Rec> {
    if !line.contains("\"usage\"") { return None; } // cheap pre-filter: most lines are not model replies
    let v: Value = serde_json::from_str(line).ok()?;
    let m = v.get("message")?;
    let u = m.get("usage")?;
    let g = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let mid = m.get("id").and_then(Value::as_str).or_else(|| v.get("requestId").and_then(Value::as_str)).or_else(|| v.get("uuid").and_then(Value::as_str))?.to_string();
    Some(Rec { mid, sid: v.get("sessionId").and_then(Value::as_str).unwrap_or(fallback_sid).to_string(), cwd: v.get("cwd").and_then(Value::as_str).unwrap_or("").to_string(),
        model: m.get("model").and_then(Value::as_str).unwrap_or("").to_string(), ts: parse_ts(v.get("timestamp")?.as_str()?)?,
        inp: g("input_tokens"), out: g("output_tokens"), cw: g("cache_creation_input_tokens"), cr: g("cache_read_input_tokens"), sub: false })
}

/// prod25 R5: Claude Code writes `<synthetic>` / all-zero rows for interrupts and API errors; they must not become "the newest main reply" (the gauge would fall to 0).
fn is_synthetic(r: &Rec) -> bool { r.model == "<synthetic>" || r.inp + r.out + r.cw + r.cr == 0 }

/// prod25 R6: does a result's error text (lower-cased) say the plan's usage limit stopped the run? A bare "limit" is not enough
/// (rate limits / 429 / context limits are different errors and must not teach the forecast a cap).
pub fn is_usage_limit(low: &str) -> bool {
    if low.contains("rate limit") || low.contains("rate_limit") || low.contains("context limit") { return false; }
    ["usage limit", "5-hour limit", "weekly limit", "session limit", "hit your limit", "limit reached"].iter().any(|k| low.contains(k))
}

#[derive(Default, Clone, Copy)]
struct T { inp: u64, out: u64, cw: u64, cr: u64 }
impl T {
    fn add(&mut self, r: &Rec) { self.inp += r.inp; self.out += r.out; self.cw += r.cw; self.cr += r.cr; }
    fn total(&self) -> u64 { self.inp + self.out + self.cw + self.cr }
    fn json(&self) -> Value { json!({"in":self.inp,"out":self.out,"cache_w":self.cw,"cache_r":self.cr,"total":self.total()}) }
}
struct S { t7: T, t5: T, first: u64, last: u64, cwd: String, models: BTreeMap<String, u64>, n: u64 }

/// Aggregate as of `now`: totals for the last 5 h / 7 d plus a per-session breakdown (within 7 d, biggest first).
/// A message streamed as several lines (same message id) counts once.
pub fn summarize(recs: &[Rec], now: u64) -> Value { summarize_with(recs, now, None, Win::default()) }

/// prod19: tokens of a record (all four kinds, as everywhere else in this file)
fn tot(r: &Rec) -> u64 { r.inp + r.out + r.cw + r.cr }

/// prod19 #2: when would `used` reach `cap` at the pace of the last hour? Linear, local records only.
/// Returns (eta epoch, "ok" = it reaches the cap before the window ends). None = no pace (no use in the last hour) or no cap.
pub fn forecast(used: u64, recent_hour: u64, cap: Option<u64>, now: u64, reset_at: u64) -> Option<(u64, bool)> {
    let cap = cap?; if recent_hour == 0 { return None; }
    if used >= cap { return Some((now, true)); }
    let eta = now + ((cap - used) as f64 / (recent_hour as f64 / 3600.0)).ceil() as u64;
    Some((eta, eta <= reset_at))
}

/// Aggregate with optional caps (w5, w7) learned from past limit stops (see host usage-caps.json). Adds, beyond `summarize`'s old shape:
/// main/sub split per window (`w5.main/sub`), forecasts `f5`/`f7`, and `ctx` per Claude session id (latest main reply's context size + per-model split).
pub fn summarize_with(recs: &[Rec], now: u64, caps: Option<(u64, u64)>, win: Win) -> Value {
    let (st5, st7) = (Win::start(now, win.a5, H5), Win::start(now, win.a7, D7));
    let mut by_mid: HashMap<&str, &Rec> = HashMap::new();
    for r in recs { by_mid.insert(&r.mid, r); }
    let (mut w5, mut w7) = (T::default(), T::default());
    let (mut m5, mut s5, mut m7, mut s7, mut hour) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut ss: BTreeMap<String, S> = BTreeMap::new();
    for r in by_mid.values() {
        if r.ts > now || now - r.ts > D7 { continue; }
        if now - r.ts <= 3600 { hour += tot(r); }
        let s = ss.entry(r.sid.clone()).or_insert(S { t7: T::default(), t5: T::default(), first: r.ts, last: r.ts, cwd: String::new(), models: BTreeMap::new(), n: 0 });
        if r.ts >= st7 { w7.add(r); if r.sub { s7 += tot(r) } else { m7 += tot(r) } s.t7.add(r); }
        s.n += 1; s.first = s.first.min(r.ts); s.last = s.last.max(r.ts);
        if !r.cwd.is_empty() { s.cwd = r.cwd.clone(); }
        if !r.model.is_empty() { *s.models.entry(r.model.clone()).or_default() += r.out + r.inp + r.cw + r.cr; }
        if r.ts >= st5 { w5.add(r); s.t5.add(r); if r.sub { s5 += tot(r) } else { m5 += tot(r) } }
    }
    let mut list: Vec<(&String, &S)> = ss.iter().collect();
    list.sort_by(|a, b| b.1.t7.total().cmp(&a.1.t7.total()).then(a.0.cmp(b.0)));
    let sessions: Vec<Value> = list.iter().map(|(id, s)| {
        let mut ms: Vec<_> = s.models.iter().collect(); ms.sort_by(|a, b| b.1.cmp(a.1));
        json!({"claude_sid":id,"cwd":s.cwd,"models":ms.iter().map(|m| m.0.clone()).collect::<Vec<_>>(),"w7":s.t7.json(),"w5":s.t5.json(),"secs":s.last - s.first,"last":s.last,"messages":s.n})
    }).collect();
    // forecasts: one pace (last hour, both windows share it), each window's own cap and reset time (first reply in the window + its length)
    let fc = |used: u64, cap: Option<u64>, first: u64, len: u64| match forecast(used, hour, cap, now, first + len) {
        Some((eta, ok)) => json!({"eta":eta,"reaches":ok,"cap":cap}), None => json!({"eta":null,"reaches":false,"cap":cap}) };
    let (c5, c7) = (caps.map(|c| c.0), caps.map(|c| c.1));
    // per Claude session: context size = the newest MAIN reply's input side (what the next turn has to carry); split by model, main vs subagent (whole session, not windowed)
    let mut ctx: BTreeMap<String, (u64, u64, String, BTreeMap<String, (u64, u64)>)> = BTreeMap::new();
    for r in by_mid.values() {
        let e = ctx.entry(r.sid.clone()).or_insert((0, 0, String::new(), BTreeMap::new()));
        if !r.sub && r.ts >= e.0 && !is_synthetic(r) { e.0 = r.ts; e.1 = r.inp + r.cw + r.cr; e.2 = r.model.clone(); }
        let m = e.3.entry(r.model.clone()).or_default(); if r.sub { m.1 += tot(r) } else { m.0 += tot(r) }
    }
    let ctx: serde_json::Map<String, Value> = ctx.into_iter().map(|(k, (_, t, model, ms))| (k, json!({"tokens":t,"model":model,"max":ctx_max(&model),
        "models":ms.into_iter().map(|(m, (a, b))| json!({"model":m,"main":a,"sub":b})).collect::<Vec<_>>()}))).collect();
    json!({"at":now,"w5":w5.json(),"w7":w7.json(),"sessions":sessions,
        "split":{"w5":{"main":m5,"sub":s5},"w7":{"main":m7,"sub":s7}},"win":{"s5":st5,"s7":st7},"f5":fc(w5.total(), c5, st5, H5),"f7":fc(w7.total(), c7, st7, D7),"ctx":ctx})
}

/// Context window of a model id, from family + generation (official docs, 2026-11): 1M = Sonnet 4.6+/5+, Opus 4.6+/5+, Haiku 5.5+, Fable/Mythos 5 families;
/// anything else (4.5 generation, unknown ids) 200k. "[1m]" / "-1m" ids are always 1M. The figure feeds a gauge, not a promise.
pub fn ctx_max(model: &str) -> u64 {
    let m = model.to_ascii_lowercase();
    if m.contains("[1m]") || m.ends_with("-1m") || m.contains("-1m-") { return 1_000_000; }
    if m.contains("fable") || m.contains("mythos") { return 1_000_000; }
    for (fam, min) in [("sonnet", (4, 6)), ("opus", (4, 6)), ("haiku", (5, 5))] {
        let Some(i) = m.find(fam) else { continue };
        // up to two short numeric segments after the family name ("-5-5", "-4-8"); an 8-digit date segment is not a version
        let mut v = m[i + fam.len()..].split(|c: char| c == '-' || c == '.' || c == '[').filter(|x| !x.is_empty())
            .map_while(|x| if x.len() <= 2 { x.parse::<u32>().ok() } else { None });
        let (maj, mnr) = (v.next().unwrap_or(0), v.next().unwrap_or(0));
        return if (maj, mnr) >= min { 1_000_000 } else { 200_000 };
    }
    200_000
}

/// Folder holding the transcripts: HACHIWARE_CLAUDE_DIR (tests) > CLAUDE_CONFIG_DIR > %USERPROFILE%\.claude, then \projects.
pub fn projects_dir() -> PathBuf {
    let base = crate::proto::env("CLAUDE_DIR").or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok()).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join(".claude"));
    base.join("projects")
}

fn jsonl_files(dir: &Path, since: SystemTime, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let (p, Ok(md)) = (e.path(), e.metadata()) else { continue };
        if md.is_dir() { jsonl_files(&p, since, out); }
        else if p.extension().is_some_and(|x| x == "jsonl") { if let Ok(mt) = md.modified() { if mt >= since { out.push((p, md.len(), mt)); } } }
    }
}

type Cache = HashMap<PathBuf, (u64, SystemTime, Vec<Rec>)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Scan transcripts changed within ~8 d (unchanged files come from a per-file cache) and aggregate. Read-only.
pub fn scan(root: &Path, now: u64) -> Value { scan_with(root, now, None, Win::default()) }
pub fn scan_with(root: &Path, now: u64, caps: Option<(u64, u64)>, win: Win) -> Value {
    let since = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(now.saturating_sub(D7 + 86400));
    let mut files = vec![]; jsonl_files(root, since, &mut files);
    let mut guard = CACHE.lock().unwrap(); let cache = guard.get_or_insert_with(HashMap::new);
    let mut recs: Vec<Rec> = vec![];
    for (p, len, mt) in files {
        if !matches!(cache.get(&p), Some((l, m, _)) if *l == len && *m == mt) {
            let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let sub = p.components().any(|c| c.as_os_str() == "subagents");
            let rs = std::fs::read(&p).map(|b| String::from_utf8_lossy(&b).lines().filter_map(|l| parse_line(l, &stem)).map(|mut r| { r.sub = sub; r }).collect()).unwrap_or_default();
            cache.insert(p.clone(), (len, mt, rs));
        }
        recs.extend(cache[&p].2.iter().cloned());
    }
    summarize_with(&recs, now, caps, win)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn usage_limit_wording_only() {
        for t in ["claude ai usage limit reached|1700000000", "5-hour limit reached ∙ resets 3pm", "you've hit your limit", "weekly limit reached"] { assert!(is_usage_limit(&t.to_lowercase()), "{t}"); }
        for t in ["api error: 429 rate limit exceeded", "context limit exceeded", "something failed", "output token limit"] { assert!(!is_usage_limit(&t.to_lowercase()), "{t}"); }
    }
    #[test] fn synthetic_rows_do_not_move_the_context_gauge() {
        let mk = |model: &str, i| Rec { mid: "x".into(), sid: "s".into(), cwd: String::new(), model: model.into(), ts: 1, inp: i, out: 0, cw: 0, cr: 0, sub: false };
        assert!(is_synthetic(&mk("<synthetic>", 5))); assert!(is_synthetic(&mk("claude-sonnet-5-5", 0))); assert!(!is_synthetic(&mk("claude-sonnet-5-5", 5)));
    }
    // Fixture fixtures/usage, now = 2026-11-26T12:00:00Z. Hand tally (age = now - ts):
    //  sess-A  m0 sonnet 11-25 03:00 (33 h)  in2  out20 cw200  cr2000   -> 7 d only
    //          m1 sonnet 09:00 (3 h)         in10 out100 cw1000 cr10000 (written twice, same id: counts once)
    //          m2 sonnet 11:30               in5  out50  cw0    cr20000
    //          m3 opus   08:00 (4 h)         in1  out10  cw0    cr0
    //          m4 haiku  10:00, in subagents/x.jsonl (same sessionId)  in3 out30 cw300 cr3000
    //  sess-B  m5 sonnet 11-22 12:00 (4 d)   in7  out70  cw700  cr7000   -> 7 d only
    //          m6 sonnet 11-18 11:00 (8 d 1 h) outside both windows, ignored
    //  plus a user line without usage and a non-JSON line.
    fn now() -> u64 { parse_ts("2026-11-26T12:00:00Z").unwrap() }
    // fixture grid: 5 h cell starts 08:00Z (= 17:00 JST), the week starts Tue 11-24 03:00Z
    fn fwin() -> Win { Win { a5: parse_ts("2026-11-26T08:00:00Z").unwrap(), ..Win::default() } }
    fn load() -> Value { scan_with(&Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/usage"), now(), None, fwin()) }
    #[test] fn timestamp_parses() { assert_eq!(now(), 1795694400); assert_eq!(parse_ts("1970-01-02T00:00:01Z"), Some(86401)); assert_eq!(parse_ts("junk"), None); }
    #[test] fn totals_match_hand_tally() {
        let v = load();
        assert_eq!(v["w5"], json!({"in":19,"out":190,"cache_w":1300,"cache_r":33000,"total":34509}));
        // prod42: week = fixed, from Tue 11-24 12:00 JST (03:00Z): sess-B m5 (11-22) is outside, so 44508 - 7777
        assert_eq!(v["w7"], json!({"in":21,"out":210,"cache_w":1500,"cache_r":35000,"total":36731}));
    }
    #[test] fn sessions_split_sorted_and_timed() {
        let v = load(); let s = v["sessions"].as_array().unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!((s[0]["claude_sid"].as_str(), s[1]["claude_sid"].as_str()), (Some("sess-A"), Some("sess-B")));
        assert_eq!(s[0]["w7"], json!({"in":21,"out":210,"cache_w":1500,"cache_r":35000,"total":36731}));
        assert_eq!(s[0]["w5"]["total"], 34509);
        assert_eq!((s[1]["w7"]["total"].as_u64(), s[1]["w5"]["total"].as_u64()), (Some(0), Some(0)));
        assert_eq!(s[0]["secs"], 117000); // 11-25 03:00 -> 11-26 11:30 = 32.5 h
        assert_eq!(s[0]["models"][0], "claude-sonnet-5-5"); assert_eq!(s[0]["messages"], 5); assert_eq!(s[0]["cwd"], "C:/work/a");
    }
    #[test] fn split_forecast_and_context() {
        let v = scan_with(&Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/usage"), now(), Some((40000, 100000)), fwin());
        // 5 h window: main = m1 11110 + m2 20055 + m3 11 = 31176; sub (haiku m4 in subagents/) = 3333
        assert_eq!(v["split"]["w5"], json!({"main":31176,"sub":3333}));
        assert_eq!(v["split"]["w7"], json!({"main":33398,"sub":3333}));
        // pace = last hour (m2 at 11:30 = 20055 tokens) -> 5 h cap 40000, used 34509: 5491 left / (20055/3600 per s) = 985 s
        assert_eq!(v["f5"]["eta"], now() + 986); assert_eq!(v["f5"]["reaches"], true);
        // context of sess-A = newest MAIN reply (m2, 11:30): in5 + cw0 + cr20000 = 20005 of 200k; the haiku subagent shows in its own model row
        assert_eq!(v["ctx"]["sess-A"]["tokens"], 20005); assert_eq!(v["ctx"]["sess-A"]["max"], 1_000_000); // sonnet-5-5 = 1M
        let hk = v["ctx"]["sess-A"]["models"].as_array().unwrap().iter().find(|m| m["model"].as_str().unwrap_or("").contains("haiku")).unwrap().clone();
        assert_eq!((hk["main"].as_u64(), hk["sub"].as_u64()), (Some(0), Some(3333)));
    }
    #[test] fn gauge_denominator_prefers_an_observed_limit() {
        // prod38: unlearned = the per-window calibrated default; a real stop (usage-caps.json) wins; 0 is not a cap
        assert_eq!((gauge_scale(None, CAL_W5), gauge_scale(None, CAL_W7)), (41_500_000, 576_000_000));
        assert_eq!(gauge_scale(Some(0), CAL_W5), CAL_W5);
        assert_eq!((gauge_scale(Some(20_000), CAL_W5), gauge_scale(Some(900_000_000), CAL_W7)), (20_000, 900_000_000));
        assert_ne!(CAL_W5, CAL_W7);
    }
    #[test] fn fixed_grids_switch_at_the_cell_edges() {
        let w = Win::default(); let t = |s: &str| parse_ts(s).unwrap(); // JST = Z+9
        // 5 h cells run continuously from the anchor (07:00 JST 11-27, +5 h each: they drift 1 h a day): 11-28 13:00 JST is a cell start
        let (a, b) = (Win::start(t("2026-11-28T03:59:59Z"), w.a5, H5), Win::start(t("2026-11-28T04:00:00Z"), w.a5, H5));
        assert_eq!((a, b), (t("2026-11-27T23:00:00Z"), t("2026-11-28T04:00:00Z")));
        assert_eq!(Win::start(t("2026-11-26T12:00:00Z"), w.a5, H5), t("2026-11-26T12:00:00Z")); // before the anchor too
        // week: Tue 12:00 JST = Tue 03:00Z
        assert_eq!(Win::start(t("2026-11-24T02:59:59Z"), w.a7, D7), t("2026-11-17T03:00:00Z"));
        assert_eq!(Win::start(t("2026-11-24T03:00:00Z"), w.a7, D7), t("2026-11-24T03:00:00Z"));
        assert_eq!(Win::start(t("2026-11-28T06:05:00Z"), w.a7, D7), t("2026-11-24T03:00:00Z"));
        // config override parses offsets
        assert_eq!(parse_ts_off("2026-11-27T07:00:00+09:00"), Some(w.a5));
        assert_eq!(Win::from_cfg(&json!({"usage_anchor_5h":"2026-11-27T08:00:00+09:00"})).a5, w.a5 + 3600);
        assert_eq!(Win::from_cfg(&json!({})), w);
    }
    #[test] fn forecast_edges() {
        assert_eq!(forecast(10, 0, Some(100), 1000, 5000), None);              // no pace
        assert_eq!(forecast(10, 3600, None, 1000, 5000), None);                // no cap learned yet
        assert_eq!(forecast(100, 3600, Some(100), 1000, 5000), Some((1000, true))); // already at the cap
        assert_eq!(forecast(0, 3600, Some(100), 1000, 1050), Some((1100, false)));  // 1 token/s: runs out after the window resets
        assert_eq!(ctx_max("claude-opus-5-5[1m]"), 1_000_000);
        for id in ["claude-sonnet-5-5", "claude-sonnet-5", "claude-sonnet-4-6", "claude-opus-5-5", "claude-opus-5", "claude-opus-4-8", "claude-opus-4-7", "claude-opus-4-6", "claude-haiku-5-5", "claude-fable-5-2", "claude-mythos-5", "claude-sonnet-4-5-1m"] { assert_eq!(ctx_max(id), 1_000_000, "{id}"); }
        for id in ["claude-sonnet-4-5-20250929", "claude-opus-4-5", "claude-opus-4-1-20250805", "claude-haiku-4-5-20251001", "claude-haiku-5", "claude-3-5-sonnet-20241022", "unknown", ""] { assert_eq!(ctx_max(id), 200_000, "{id}"); }
    }
}
