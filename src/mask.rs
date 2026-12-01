//! Spec 3.16: mask secrets (API keys, tokens, passwords, private keys) before anything is archived or persisted.
//! Hand-rolled scanner (no regex dependency). Detection is by well-known token shapes plus `key=value` / `key: value`
//! pairs whose key looks secret. It errs on the masking side. Idempotent: mask(mask(x)) == mask(x). Local only.
use serde_json::Value;

pub const MASK: &str = "[MASKED]";
const KEYS: [&str; 14] = ["api_key", "apikey", "api-key", "secret", "token", "password", "passwd", "pwd", "credential", "private_key", "access_key", "パスワード", "トークン", "秘密鍵"];

fn tok(c: char) -> bool { c.is_ascii_alphanumeric() || c == '_' || c == '-' }
fn run(c: &[char], from: usize, f: impl Fn(char) -> bool) -> usize { c[from..].iter().take_while(|x| f(**x)).count() }
fn starts(c: &[char], i: usize, p: &str) -> bool { p.chars().enumerate().all(|(k, ch)| c.get(i + k) == Some(&ch)) }

/// length of a well-known secret token starting at i (0 = none)
fn known_token(c: &[char], i: usize) -> usize {
    let alnum = |x: char| x.is_ascii_alphanumeric();
    let b64 = |x: char| x.is_ascii_alphanumeric() || x == '_' || x == '-';
    let mut best = 0;
    let pats: [(&str, usize, &dyn Fn(char) -> bool); 20] = [("sk-", 20, &b64), ("ghp_", 30, &alnum), ("gho_", 30, &alnum), ("ghu_", 30, &alnum), ("ghs_", 30, &alnum), ("ghr_", 30, &alnum),
        ("github_pat_", 20, &b64), ("glpat-", 20, &b64), ("AKIA", 16, &alnum), ("ASIA", 16, &alnum), ("AIza", 35, &b64), ("npm_", 30, &alnum), ("hf_", 30, &alnum),
        ("sk_live_", 16, &alnum), ("rk_live_", 16, &alnum), ("xoxb-", 10, &b64), ("xoxp-", 10, &b64), ("xoxa-", 10, &b64), ("xoxr-", 10, &b64), ("xoxs-", 10, &b64)];
    for (p, min, f) in pats {
        if starts(c, i, p) { let pl = p.chars().count(); let n = run(c, i + pl, f); if n >= min { best = best.max(pl + n); } }
    }
    if starts(c, i, "eyJ") { // JWT: three base64url parts
        let a = run(c, i, b64); let j = i + a;
        if a >= 10 && c.get(j) == Some(&'.') { let b = run(c, j + 1, b64); if b >= 5 && c.get(j + 1 + b) == Some(&'.') { let d = run(c, j + 2 + b, b64); best = best.max(a + b + d + 2); } }
    }
    best
}

pub fn mask(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < c.len() {
        let word_start = i == 0 || !tok(c[i - 1]);
        // PEM private key block
        if starts(&c, i, "-----BEGIN ") {
            let head: String = c[i..(i + 60).min(c.len())].iter().collect();
            if head.contains("PRIVATE KEY-----") {
                let rest: String = c[i..].iter().collect();
                let end = rest.find("-----END ").and_then(|e| rest[e + 9..].find("-----").map(|k| e + 9 + k + 5)).unwrap_or(rest.len());
                out.push_str(MASK); i += rest[..end].chars().count(); continue;
            }
        }
        if word_start {
            let n = known_token(&c, i);
            if n > 0 { out.push_str(MASK); i += n; continue; }
            // "Bearer <token>"
            if starts(&c, i, "Bearer ") { let n = run(&c, i + 7, |x| tok(x) || matches!(x, '.' | '+' | '/' | '=' | '~')); if n >= 16 { out.push_str("Bearer "); out.push_str(MASK); i += 7 + n; continue; } }
            // key=value / key: value with a secret-looking key (the key may be a longer identifier such as MY_API_KEY)
            let idn = run(&c, i, |x| tok(x) || x == '.' || (!x.is_ascii() && x.is_alphanumeric()));
            if idn > 0 {
                let id: String = c[i..i + idn].iter().collect::<String>().to_lowercase();
                if KEYS.iter().any(|k| id.contains(k)) {
                    let mut j = i + idn;
                    if c.get(j).map_or(false, |x| matches!(x, '"' | '\'')) { j += 1; }
                    let mut sep = false; // allow  =  :  :=  with spaces
                    while c.get(j).map_or(false, |x| matches!(x, ' ' | '=' | ':' | '：')) { if matches!(c[j], '=' | ':' | '：') { sep = true; } j += 1; }
                    if sep {
                        if c.get(j).map_or(false, |x| matches!(x, '"' | '\'' | '`')) { j += 1; }
                        let vn = run(&c, j, |x| !x.is_whitespace() && !matches!(x, '"' | '\'' | '`' | ',' | ';' | '&' | '<' | '>' | ')'));
                        let v: String = c[j..j + vn].iter().collect();
                        // the whole non-space run is the value; a run with NO ASCII character at all is Japanese prose (no spaces between words), not a secret
                        if vn >= 6 && !v.starts_with(MASK) && v.chars().any(|x| x.is_ascii_graphic()) { out.extend(&c[i..j]); out.push_str(MASK); i = j + vn; continue; }
                    }
                }
            }
        }
        out.push(c[i]); i += 1;
    }
    mask_url_creds(&out)
}

/// scheme://user:PASSWORD@host  ->  scheme://user:[MASKED]@host
fn mask_url_creds(s: &str) -> String {
    let mut out = String::new(); let mut rest = s;
    while let Some(p) = rest.find("://") {
        let (head, tail) = rest.split_at(p + 3); out.push_str(head);
        let auth_end = tail.find(|ch: char| ch == '/' || ch.is_whitespace()).unwrap_or(tail.len());
        let auth = &tail[..auth_end];
        match (auth.rfind('@'), auth.find(':')) {
            (Some(at), Some(col)) if col < at && at - col > 1 && !auth[col + 1..at].starts_with(MASK) => { out.push_str(&auth[..col + 1]); out.push_str(MASK); out.push_str(&auth[at..]); }
            _ => out.push_str(auth),
        }
        rest = &tail[auth_end..];
    }
    out.push_str(rest); out
}

/// mask every string inside a JSON value (the archive record / the persisted session record)
pub fn mask_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(mask(s)),
        Value::Array(a) => Value::Array(a.iter().map(mask_value).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), mask_value(x))).collect()),
        o => o.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn known_tokens() {
        for s in ["sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789", "ghp_abcdefghijklmnopqrstuvwxyz0123456789", "AKIAIOSFODNN7EXAMPLE", "xoxb-1234567890-abcdefghij",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r_wW1gFWFOEjXk"] {
            let m = mask(&format!("使って {s} を。")); assert_eq!(m, "使って [MASKED] を。", "{s}");
        }
    }
    #[test] fn key_value_and_bearer_and_url() {
        assert_eq!(mask("password=hunter2xyz"), "password=[MASKED]");
        assert_eq!(mask("MY_API_KEY: \"abcd1234efgh\""), "MY_API_KEY: \"[MASKED]\"");
        assert_eq!(mask("パスワード：Zx9!qwerty"), "パスワード：[MASKED]");
        assert_eq!(mask("Authorization: Bearer abcdefghijklmnop.qrstu"), "Authorization: Bearer [MASKED]");
        assert_eq!(mask("git clone https://bob:s3cretPass@example.com/r.git"), "git clone https://bob:[MASKED]@example.com/r.git");
        assert_eq!(mask("パスワード：再設定画面の不具合を直して"), "パスワード：再設定画面の不具合を直して"); // Japanese prose has no spaces: only ASCII runs count as a value
        assert_eq!(mask("Claude Code のトークン: 使用量が多い"), "Claude Code のトークン: 使用量が多い");
        assert_eq!(mask("password=pässwörd2024"), "password=[MASKED]"); assert_eq!(mask("パスワード：秘密abc123"), "パスワード：[MASKED]"); // any ASCII in the value = masked whole
        assert_eq!(mask("-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\nok"), "[MASKED]\nok");
    }
    #[test] fn leaves_normal_text_and_is_idempotent() {
        for s in ["READMEに使い方を追記して", "token を数える関数を直して", "see https://example.com/a?b=1 and src/main.rs:42", "sk-short", "password=abc"] { assert_eq!(mask(s), s, "{s}"); }
        let m = mask("password=hunter2xyz sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz"); assert_eq!(mask(&m), m);
    }
    #[test] fn json_value() { let v = serde_json::json!({"a":["x sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz"],"n":3}); assert_eq!(mask_value(&v), serde_json::json!({"a":["x [MASKED]"],"n":3})); }
}
