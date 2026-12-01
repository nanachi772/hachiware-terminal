//! Spec 3.11: session list + per-session chat history kept on local disk, so a host/PC restart can bring them back.
//! sessions.json = JSON array (atomic tmp+rename). history/<id>.jsonl = final chat events only (no stream deltas).
//! Local files only; nothing is sent anywhere.
use serde_json::Value;
use std::io::Write;
use std::path::Path;

pub const MAX_SESSIONS: usize = 50;
pub const MAX_HISTORY: usize = 2000;

pub fn save_records(dir: &Path, recs: &[Value]) {
    let tmp = dir.join("sessions.json.tmp");
    if std::fs::write(&tmp, serde_json::to_string_pretty(recs).unwrap_or_default()).is_ok() { let _ = std::fs::rename(&tmp, dir.join("sessions.json")); }
}
/// Missing or corrupt file => empty list (never blocks host start).
pub fn load_records(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("sessions.json")).ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default()
}
fn hist_path(dir: &Path, id: u32) -> std::path::PathBuf { dir.join("history").join(format!("{id}.jsonl")) }
pub fn append_history(dir: &Path, id: u32, line: &str) {
    let _ = std::fs::create_dir_all(dir.join("history"));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(hist_path(dir, id)) { let _ = writeln!(f, "{line}"); }
}
/// Last MAX_HISTORY lines; the file is rewritten when it grew past 2x that (called at load only).
pub fn load_history(dir: &Path, id: u32) -> Vec<String> {
    let p = hist_path(dir, id);
    let all: Vec<String> = std::fs::read_to_string(&p).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(String::from).collect();
    let keep = all.len().saturating_sub(MAX_HISTORY);
    if all.len() > 2 * MAX_HISTORY { let _ = std::fs::write(&p, all[keep..].join("\n") + "\n"); }
    all[keep..].to_vec()
}
pub fn drop_history(dir: &Path, id: u32) { let _ = std::fs::remove_file(hist_path(dir, id)); }

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> std::path::PathBuf { let t = std::env::temp_dir().join(format!("hachiware-restore-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&t); std::fs::create_dir_all(&t).unwrap(); t }
    #[test] fn records_roundtrip_and_corrupt_is_empty() {
        let d = tmp("rec");
        assert!(load_records(&d).is_empty());
        save_records(&d, &[serde_json::json!({"id":3,"claude_sid":"abc"})]);
        assert_eq!(load_records(&d)[0]["claude_sid"], "abc");
        std::fs::write(d.join("sessions.json"), "{broken").unwrap();
        assert!(load_records(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn history_appends_and_caps() {
        let d = tmp("hist");
        for i in 0..(2 * MAX_HISTORY + 5) { append_history(&d, 7, &format!("{{\"n\":{i}}}")); }
        let h = load_history(&d, 7);
        assert_eq!(h.len(), MAX_HISTORY);
        assert_eq!(h.last().unwrap(), &format!("{{\"n\":{}}}", 2 * MAX_HISTORY + 4));
        assert_eq!(load_history(&d, 7).len(), MAX_HISTORY); // rewritten file reads the same
        drop_history(&d, 7); assert!(load_history(&d, 7).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
