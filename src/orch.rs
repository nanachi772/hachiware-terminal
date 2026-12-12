//! prod120: orchestrator - Claude (the "司令塔" template) hands tasks to other CLI agents.
//! Claude cannot call the host (the host refuses every client inside the agent job on purpose, so no ctl / MCP route), so it asks in plain
//! text: a fenced block tagged `hachiware-delegate` holding a JSON array of tasks at the end of its answer. The host (src/bin/host.rs) parses
//! it, starts one worker session per task (cwd and permission mode are the orchestrator's own - the model never picks them), collects every
//! result and sends ONE synthesized message back to Claude. Pure parsing / formatting lives here so it can be unit tested.
//! To add a delegation target: add the agent to `Agent` (src/agents.rs); `Agent::from_name` makes it valid here with no change.
use crate::agents::Agent;
use serde_json::Value;

pub const TAG: &str = "hachiware-delegate";
pub const MAX_TASKS: usize = 4; // per block
pub const MAX_ROUNDS: u32 = 3; // delegation rounds per user instruction (a worker's answer may lead to more work, but not forever)
/// May another delegation round start, given how many ran since the user last typed? (the host calls this; a 4th block is not run)
pub fn round_allowed(rounds: u32) -> bool { rounds < MAX_ROUNDS }
pub const MAX_PROMPT: usize = 8000; // chars
pub const MAX_RESULT: usize = 6000; // chars of one worker's answer handed back to Claude

#[derive(Debug, Clone, PartialEq)]
pub struct Task { pub agent: Agent, pub title: String, pub prompt: String }
#[derive(Debug, PartialEq)]
pub enum Parsed { None, Tasks(Vec<Task>), Bad(String) }

/// The orchestrator's standing instructions (--append-system-prompt). Never shown in the UI.
pub fn system_prompt() -> String { format!("\
あなたは HACHIWARE の司令塔です。利用者の指示を受け、必要なら作業を分けて他の AI（ワーカー）に任せ、結果を集めて利用者に答えます。\n\
任せるときは、回答の最後に次の形式のブロックを1つだけ書いてください（書いたターンはそこで終わります。ワーカーの結果は次のメッセージで届きます）。\n\
```{TAG}\n[{{\"agent\":\"opencode\",\"title\":\"短い題名\",\"prompt\":\"ワーカーへの指示。これだけで完結するように、対象・やること・守ること・終わりの条件を書く\"}}]\n```\n\
- agent は任せ先の種類です。省略すると opencode（無料で軽い）になります。選べるのは次のとおりです。
  - opencode: 仕様が明確で局所的、テストで確かめられる実装・修正・テスト作成・雛形・調べもの。まずはこれを選びます（利用者の Claude の使用枠を食わないため）。
  - claude: ロジックが要る複雑な実装、原因調査・トラブルシューティング、opencode が失敗または質の悪い結果を返した作業のやり直し。使用枠を食うので、opencode で足りる作業には使わないでください。
  - codex / antigravity: 第二意見・別の目でのレビュー。使えない（未ログインなど）と失敗が返るので、その場合は claude か自分で引き取ります。
- 1ブロックに最大{MAX_TASKS}件、互いに独立した作業だけを並行で渡します。作業ごとに最も軽い任せ先を選んでください。
- 任せるのは、実装・修正・調べもの・テスト作成など手順が決まった作業です。設計の判断・原因の見極め・最終確認はあなた自身が行います。\n\
- ワーカーは利用者の許可なしには編集やシェル実行ができない場合があります。失敗が返ってきたら、理由を読んで自分で引き取るか、利用者に報告してください。黙って省かないでください。\n\
- 小さな作業は任せずに自分でやってかまいません。任せないときはブロックを書かないでください。\n\
- ワーカーの結果が届いたら、内容を確かめて、利用者向けに短くまとめて答えます（ブロックは書かない）。") }

fn strip_block(text: &str) -> Option<(usize, usize, String)> { // (start, end, inner) of the first tagged block; an unterminated one runs to the end
    let open = format!("```{TAG}");
    let s = text.find(&open)?;
    let after = s + open.len();
    let nl = text[after..].find('\n').map(|i| after + i + 1).unwrap_or(text.len());
    match text[nl..].find("```") { Some(i) => Some((s, nl + i + 3, text[nl..nl + i].to_string())), None => Some((s, text.len(), text[nl..].to_string())) }
}

/// The answer without the delegation block(s) - what the chat shows (the raw JSON is an internal detail).
pub fn strip(text: &str) -> String {
    let mut t = text.to_string();
    while let Some((s, e, _)) = strip_block(&t) { t.replace_range(s..e, ""); }
    t.trim().to_string()
}

/// Find the delegation block in a finished answer. A malformed block is reported (Bad), never dropped: the text goes back to Claude.
pub fn parse(text: &str) -> Parsed {
    let Some((_, _, inner)) = strip_block(text) else { return Parsed::None };
    let v: Value = match serde_json::from_str(inner.trim()) { Ok(v) => v, Err(e) => return Parsed::Bad(format!("ブロックの JSON を読めません: {e}")) };
    let arr = v.as_array().or_else(|| v["tasks"].as_array());
    let Some(arr) = arr else { return Parsed::Bad("ブロックは JSON の配列（[{\"agent\":..,\"title\":..,\"prompt\":..}]）にしてください".into()) };
    if arr.is_empty() { return Parsed::Bad("タスクが空です".into()); }
    if arr.len() > MAX_TASKS { return Parsed::Bad(format!("1ブロックのタスクは最大{MAX_TASKS}件です（{}件ありました）", arr.len())); }
    let mut out = vec![];
    for (i, t) in arr.iter().enumerate() {
        let an = t["agent"].as_str().unwrap_or("").trim();
        // shortcut: an omitted agent means opencode (the free, light worker); smarter routing (by task kind) when the model's own choice proves poor
        let agent = if an.is_empty() || an == "auto" { Some(Agent::OpenCode) } else { Agent::from_name(an) };
        let Some(agent) = agent else { return Parsed::Bad(format!("{}件目: agent は opencode / claude / codex / antigravity のどれかです（\"{an}\"）", i + 1)) };
        let prompt = t["prompt"].as_str().unwrap_or("").trim().to_string();
        if prompt.is_empty() { return Parsed::Bad(format!("{}件目: prompt が空です", i + 1)); }
        if prompt.chars().count() > MAX_PROMPT { return Parsed::Bad(format!("{}件目: prompt が長すぎます（{MAX_PROMPT}字まで）", i + 1)); }
        let title = t["title"].as_str().map(|s| s.trim().chars().take(40).collect::<String>()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("タスク{}", i + 1));
        out.push(Task { agent, title, prompt });
    }
    Parsed::Tasks(out)
}

fn clip(s: &str) -> String { let n = s.chars().count(); if n <= MAX_RESULT { s.to_string() } else { format!("{}\n…（{}字で切りました）", s.chars().take(MAX_RESULT).collect::<String>(), MAX_RESULT) } }

/// The one message that goes back to Claude: every task with its outcome (Ok(answer) / Err(reason)). Failures are always listed.
pub fn results_message(items: &[(Task, Result<String, String>)]) -> String {
    let mut m = String::from("[委譲の結果]\n");
    for (i, (t, r)) in items.iter().enumerate() {
        match r {
            Ok(a) => m.push_str(&format!("\n## {}. {}（{}・成功）\n{}\n", i + 1, t.title, t.agent.name(), clip(a))),
            Err(e) => m.push_str(&format!("\n## {}. {}（{}・失敗）\n理由: {}\n", i + 1, t.title, t.agent.name(), clip(e))),
        }
    }
    m.push_str("\n成功した結果は確かめて、利用者向けに短くまとめてください。失敗した分は、自分で引き取るか、理由を添えて利用者に報告してください。");
    m
}

/// What Claude gets when its block could not be used.
pub fn bad_message(why: &str) -> String { format!("[委譲できませんでした]\n理由: {why}\n\nブロックを直して書き直すか、自分で作業するか、利用者に報告してください。") }

#[cfg(test)]
mod tests {
    use super::*;
    fn wrap(j: &str) -> String { format!("やります。\n```{TAG}\n{j}\n```\n") }
    #[test]
    fn parses_tasks_and_strips_the_block() {
        let t = wrap(r#"[{"agent":"opencode","title":"A","prompt":"do a"},{"prompt":"do b"},{"agent":"claude","prompt":"c"},{"agent":"codex","prompt":"d"}]"#);
        let Parsed::Tasks(v) = parse(&t) else { panic!() };
        assert_eq!((v.len(), v[0].title.as_str(), v[1].title.as_str()), (4, "A", "タスク2"));
        assert_eq!(v.iter().map(|x| x.agent).collect::<Vec<_>>(), [Agent::OpenCode, Agent::OpenCode, Agent::Claude, Agent::Codex]); // omitted = opencode, never claude (Pro quota)
        assert_eq!(strip(&t), "やります。");
        assert_eq!(strip("```hachiware-delegate\n[{\"agent\":"), ""); // still streaming: the half block is hidden too
        assert_eq!(parse("ただの答え"), Parsed::None);
    }
    #[test]
    fn bad_blocks_are_reported_not_dropped() {
        for j in ["not json", "[]", r#"[{"agent":"gpt","prompt":"x"}]"#, r#"[{"agent":"opencode","prompt":" "}]"#, r#"{"a":1}"#] { assert!(matches!(parse(&wrap(j)), Parsed::Bad(_)), "{j}"); }
        let five = format!("[{}]", vec![r#"{"agent":"opencode","prompt":"x"}"#; MAX_TASKS + 1].join(","));
        assert!(matches!(parse(&wrap(&five)), Parsed::Bad(m) if m.contains("最大")));
        let long = format!(r#"[{{"agent":"opencode","prompt":"{}"}}]"#, "あ".repeat(MAX_PROMPT + 1));
        assert!(matches!(parse(&wrap(&long)), Parsed::Bad(m) if m.contains("長すぎ")));
    }
    #[test]
    fn the_fourth_round_is_refused() {
        assert_eq!((0..=4).map(round_allowed).collect::<Vec<_>>(), [true, true, true, false, false]);
    }
    #[test]
    fn results_message_lists_failures() {
        let t = |n: &str| Task { agent: Agent::OpenCode, title: n.into(), prompt: "p".into() };
        let m = results_message(&[(t("A"), Ok("answer-a".into())), (t("B"), Err("時間切れ".into()))]);
        assert!(m.contains("1. A（opencode・成功）\nanswer-a") && m.contains("2. B（opencode・失敗）\n理由: 時間切れ"));
        assert!(results_message(&[(t("C"), Ok("あ".repeat(MAX_RESULT + 50)))]).contains("字で切りました"));
        assert!(system_prompt().contains(TAG) && bad_message("x").contains("理由: x"));
    }
}
