//! prod95: key bindings and the chat box's readline-style editing.
//!
//! The defaults live in `SPECS` and follow `shortcut-definition.md` exactly (the user's
//! decision file). Everything here is pure data / pure functions so `cargo test` can check
//! the rules (words are split at character-class changes, lines are logical lines, kill
//! text is returned for the caller to put on the clipboard).
use serde_json::{Map, Value};

// Virtual-key codes (the same numbers Windows reports in WM_KEYDOWN). Only the keys the
// shortcut table uses are named here; everything is stored as a number in `Key`.
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_DELETE: u16 = 0x2E;
const VK_OEM_1: u16 = 0xBA;
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_COMMA: u16 = 0xBC;
const VK_OEM_MINUS: u16 = 0xBD;
const VK_OEM_PERIOD: u16 = 0xBE;
const VK_OEM_2: u16 = 0xBF;
const VK_OEM_3: u16 = 0xC0;
const VK_OEM_4: u16 = 0xDB;
const VK_OEM_5: u16 = 0xDC;
const VK_OEM_6: u16 = 0xDD;
const VK_OEM_7: u16 = 0xDE;

/// One key press: the modifiers that matter plus the virtual-key code.
/// Shift is kept even when the punctuation already implies it, so a recorded key compares
/// equal to the default written as "Ctrl+_" (which is Ctrl+Shift+OEM_MINUS).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key { pub ctrl: bool, pub alt: bool, pub shift: bool, pub vk: u16 }

impl Key {
    pub fn new(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Key { Key { ctrl, alt, shift, vk } }

    /// "Ctrl+A", "Alt+Backspace", "Ctrl+_", "Alt+<", "Tab" ...
    pub fn parse(s: &str) -> Option<Key> {
        let mut ctrl = false; let mut alt = false; let mut shift = false;
        let mut last: Option<&str> = None;
        for part in s.split('+') {
            let p = part.trim();
            if p.is_empty() { continue; }
            if last.is_none() {
                match p.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => { ctrl = true; continue; }
                    "alt" => { alt = true; continue; }
                    "shift" => { shift = true; continue; }
                    _ => {}
                }
            } else { return None; } // a second non-modifier token: "Nope+X" is not a key
            last = Some(p);
        }
        let (vk, need_shift) = vk_of_token(last?)?;
        Some(Key::new(ctrl, alt, shift || need_shift, vk))
    }

    /// Canonical spelling. Shifted punctuation is written as the character itself
    /// ("Ctrl+_", "Alt+<") because that is how the table names it.
    pub fn display(&self) -> String {
        let punct_shift = self.shift && !is_letter_or_digit(self.vk);
        let mut s = String::new();
        if self.ctrl { s.push_str("Ctrl+"); }
        if self.alt { s.push_str("Alt+"); }
        if self.shift && !punct_shift { s.push_str("Shift+"); }
        s.push_str(&if punct_shift { shifted_char(self.vk).map(|c| c.to_string()).unwrap_or_else(|| vk_label(self.vk)) } else { vk_label(self.vk) });
        s
    }

    /// The value compared against a real WM_KEYDOWN when the chat box looks the key up.
    pub fn norm(&self) -> (bool, bool, bool, u16) { (self.ctrl, self.alt, self.shift, self.vk) }
}

fn is_letter_or_digit(vk: u16) -> bool { (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) }

fn vk_label(vk: u16) -> String {
    match vk {
        VK_BACK => "Backspace".into(), VK_TAB => "Tab".into(), VK_RETURN => "Enter".into(), VK_ESCAPE => "Escape".into(),
        VK_SPACE => "Space".into(), VK_PRIOR => "PageUp".into(), VK_NEXT => "PageDown".into(), VK_END => "End".into(),
        VK_HOME => "Home".into(), VK_LEFT => "←".into(), VK_UP => "↑".into(), VK_RIGHT => "→".into(), VK_DOWN => "↓".into(),
        VK_DELETE => "Delete".into(),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk as u32).map(|c| c.to_string()).unwrap_or_default(),
        VK_OEM_MINUS => "-".into(), VK_OEM_PLUS => "=".into(), VK_OEM_COMMA => ",".into(), VK_OEM_PERIOD => ".".into(),
        VK_OEM_2 => "/".into(), VK_OEM_3 => "`".into(), VK_OEM_4 => "[".into(), VK_OEM_5 => "\\".into(),
        VK_OEM_6 => "]".into(), VK_OEM_7 => "'".into(), VK_OEM_1 => ";".into(),
        _ => format!("VK{vk:02X}"),
    }
}

/// The character a shifted OEM key produces (US/JIS share these five).
fn shifted_char(vk: u16) -> Option<char> {
    match vk {
        VK_OEM_MINUS => Some('_'), VK_OEM_COMMA => Some('<'), VK_OEM_PERIOD => Some('>'),
        VK_OEM_2 => Some('?'), VK_OEM_4 => Some('{'), VK_OEM_6 => Some('}'), VK_OEM_7 => Some('"'),
        VK_OEM_3 => Some('~'), VK_OEM_5 => Some('|'), VK_OEM_1 => Some(':'), VK_OEM_PLUS => Some('+'),
        _ => None,
    }
}

fn vk_of_token(tok: &str) -> Option<(u16, bool)> {
    let lower = tok.to_ascii_lowercase();
    let named = match lower.as_str() {
        "backspace" | "bs" => Some(VK_BACK), "tab" => Some(VK_TAB), "enter" | "return" => Some(VK_RETURN),
        "escape" | "esc" => Some(VK_ESCAPE), "space" => Some(VK_SPACE), "pageup" | "pgup" => Some(VK_PRIOR),
        "pagedown" | "pgdn" => Some(VK_NEXT), "end" => Some(VK_END), "home" => Some(VK_HOME),
        "left" | "←" => Some(VK_LEFT), "up" | "↑" => Some(VK_UP), "right" | "→" => Some(VK_RIGHT), "down" | "↓" => Some(VK_DOWN),
        "delete" | "del" => Some(VK_DELETE), _ => None,
    };
    if let Some(vk) = named { return Some((vk, false)); }
    let mut it = tok.chars();
    let c = it.next()?;
    if it.next().is_some() { return None; }
    let vk = if c.is_ascii_alphabetic() { (c as u8).to_ascii_uppercase() as u16 }
        else if c.is_ascii_digit() { c as u16 }
        else {
            let shifted = c.is_ascii_uppercase() || !c.is_ascii_lowercase() && matches!(c, '<' | '>' | '_' | '?' | '{' | '}' | '"' | '~' | '|' | ':' | '+');
            let vk = match c.to_ascii_lowercase() {
                '-' | '_' => VK_OEM_MINUS, '=' | '+' => VK_OEM_PLUS, ',' | '<' => VK_OEM_COMMA,
                '.' | '>' => VK_OEM_PERIOD, '/' | '?' => VK_OEM_2, '`' | '~' => VK_OEM_3,
                '[' | '{' => VK_OEM_4, '\\' | '|' => VK_OEM_5, ']' | '}' => VK_OEM_6,
                '\'' | '"' => VK_OEM_7, ';' | ':' => VK_OEM_1,
                _ => return None,
            };
            return Some((vk, shifted));
        };
    Some((vk, false))
}

// ------------------------------------------------------------------ actions

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Implemented in prod95 (the chat box's editing keys).
    Chat,
    /// Reserved now, implemented in prod96 (history / completion / search).
    Next,
}

pub struct Spec {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub default: &'static str,
    pub phase: Phase,
}

use Phase::Chat;

/// The action ids of the chat box. Terminal keys are not here: the terminal pane passes
/// every key through to the child process and is unchanged by prod95.
pub const SPECS: &[Spec] = &[
    Spec { id: "chat.line-start", group: "移動", label: "行頭へ移動", default: "Ctrl+A", phase: Chat },
    Spec { id: "chat.line-end", group: "移動", label: "行末へ移動", default: "Ctrl+E", phase: Chat },
    Spec { id: "chat.char-back", group: "移動", label: "1文字戻る", default: "Ctrl+B", phase: Chat },
    Spec { id: "chat.char-forward", group: "移動", label: "1文字進む", default: "Ctrl+F", phase: Chat },
    Spec { id: "chat.word-back", group: "移動", label: "1単語戻る", default: "Alt+B", phase: Chat },
    Spec { id: "chat.word-forward", group: "移動", label: "1単語進む", default: "Alt+F", phase: Chat },
    Spec { id: "chat.word-back-win", group: "移動", label: "1単語戻る（Win）", default: "Ctrl+Left", phase: Chat },
    Spec { id: "chat.word-forward-win", group: "移動", label: "1単語進む（Win）", default: "Ctrl+Right", phase: Chat },
    Spec { id: "chat.buffer-start", group: "移動", label: "入力全体の先頭", default: "Ctrl+Home", phase: Chat },
    Spec { id: "chat.buffer-end", group: "移動", label: "入力全体の末尾", default: "Ctrl+End", phase: Chat },
    Spec { id: "chat.delete-char", group: "削除", label: "カーソル位置の1文字削除", default: "Ctrl+D", phase: Chat },
    Spec { id: "chat.delete-forward", group: "削除", label: "1文字削除（Delete）", default: "Delete", phase: Chat },
    Spec { id: "chat.kill-line-end", group: "切り取り", label: "行末まで切り取り", default: "Ctrl+K", phase: Chat },
    Spec { id: "chat.kill-line-start", group: "切り取り", label: "行頭まで切り取り", default: "Ctrl+U", phase: Chat },
    Spec { id: "chat.kill-word-back", group: "切り取り", label: "直前の単語を切り取り", default: "Ctrl+W", phase: Chat },
    Spec { id: "chat.kill-word-back-alt", group: "切り取り", label: "直前の単語を切り取り（Alt）", default: "Alt+Backspace", phase: Chat },
    Spec { id: "chat.kill-word-back-win", group: "切り取り", label: "直前の単語を切り取り（Win）", default: "Ctrl+Backspace", phase: Chat },
    Spec { id: "chat.kill-word-forward", group: "切り取り", label: "単語末尾まで切り取り（Alt）", default: "Alt+D", phase: Chat },
    Spec { id: "chat.kill-word-forward-win", group: "切り取り", label: "単語末尾まで切り取り（Win）", default: "Ctrl+Delete", phase: Chat },
    Spec { id: "chat.upper-word", group: "変換", label: "単語を大文字化", default: "Alt+U", phase: Chat },
    Spec { id: "chat.lower-word", group: "変換", label: "単語を小文字化", default: "Alt+L", phase: Chat },
    Spec { id: "chat.capitalize-word", group: "変換", label: "単語の先頭を大文字化", default: "Alt+C", phase: Chat },
    Spec { id: "chat.transpose-words", group: "変換", label: "単語の入れ替え", default: "Alt+T", phase: Chat },
    Spec { id: "chat.transpose-chars", group: "変換", label: "文字の入れ替え", default: "Ctrl+T", phase: Chat },
    Spec { id: "chat.undo", group: "アンドゥ", label: "元に戻す", default: "Ctrl+Z", phase: Chat },
    Spec { id: "chat.undo-alt", group: "アンドゥ", label: "元に戻す（Ctrl+_）", default: "Ctrl+_", phase: Chat },
    Spec { id: "chat.redo", group: "アンドゥ", label: "やり直す", default: "Ctrl+Y", phase: Chat },
    // prod96: history / completion / find & replace (all implemented)
    Spec { id: "chat.history-prev", group: "履歴", label: "前の履歴", default: "Ctrl+P", phase: Chat },
    Spec { id: "chat.history-next", group: "履歴", label: "次の履歴", default: "Ctrl+N", phase: Chat },
    Spec { id: "chat.history-prev-alt", group: "履歴", label: "前の履歴（Alt+↑）", default: "Alt+Up", phase: Chat },
    Spec { id: "chat.history-next-alt", group: "履歴", label: "次の履歴（Alt+↓）", default: "Alt+Down", phase: Chat },
    Spec { id: "chat.history-search-back", group: "履歴", label: "履歴を後方検索", default: "Ctrl+R", phase: Chat },
    Spec { id: "chat.history-search-forward", group: "履歴", label: "履歴を前方検索", default: "Ctrl+S", phase: Chat },
    Spec { id: "chat.history-prefix-back", group: "履歴", label: "前方一致で履歴検索（後方）", default: "Alt+P", phase: Chat },
    Spec { id: "chat.history-prefix-forward", group: "履歴", label: "前方一致で履歴検索（前方）", default: "Alt+N", phase: Chat },
    Spec { id: "chat.history-first", group: "履歴", label: "履歴の先頭", default: "Alt+<", phase: Chat },
    Spec { id: "chat.history-last", group: "履歴", label: "履歴の末尾", default: "Alt+>", phase: Chat },
    Spec { id: "chat.complete", group: "補完", label: "補完（パス／過去の入力）", default: "Tab", phase: Chat },
    Spec { id: "chat.complete-list", group: "補完", label: "補完候補の一覧", default: "Alt+?", phase: Chat },
    Spec { id: "chat.complete-history", group: "補完", label: "過去の入力からの補完", default: "Alt+Ctrl+I", phase: Chat },
    Spec { id: "chat.search-replace", group: "検索と置換", label: "検索と置換", default: "Ctrl+H", phase: Chat },
    Spec { id: "chat.search-cancel", group: "検索と置換", label: "検索の中止", default: "Ctrl+G", phase: Chat },
    Spec { id: "chat.jump-char", group: "検索と置換", label: "指定文字までジャンプ", default: "Ctrl+]", phase: Chat },
    Spec { id: "chat.jump-char-back", group: "検索と置換", label: "指定文字まで逆ジャンプ", default: "Alt+Ctrl+]", phase: Chat },
];

pub fn spec(id: &str) -> Option<&'static Spec> { SPECS.iter().find(|s| s.id == id) }

/// The effective key of an action: the saved assignment when it parses, else the default.
pub fn effective(cfg: &Value, id: &str) -> Key {
    let sp = match spec(id) { Some(s) => s, None => return Key::new(false, false, false, 0) };
    cfg["keybinds"][id].as_str().and_then(Key::parse).or_else(|| Key::parse(sp.default)).unwrap_or(Key::new(false, false, false, 0))
}

pub fn is_changed(cfg: &Value, id: &str) -> bool { effective(cfg, id).display() != spec(id).map(|s| Key::parse(s.default).map(|k| k.display()).unwrap_or_default()).unwrap_or_default() }

/// Which actions share this key (in SPECS order). More than one = the settings screen warns.
pub fn conflicts(cfg: &Value) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (i, a) in SPECS.iter().enumerate() {
        let ka = effective(cfg, a.id);
        let mut ids = Vec::new();
        for (j, b) in SPECS.iter().enumerate() { if i != j && effective(cfg, b.id).norm() == ka.norm() { ids.push(b.id.to_string()); } }
        if !ids.is_empty() { out.push((a.id.to_string(), ids)); }
    }
    out
}

/// The key the user just pressed, written into the config map (the caller saves the map).
pub fn assign(cfg_binds: &mut Map<String, Value>, id: &str, key: Key) {
    let d = spec(id).map(|s| s.default).unwrap_or("");
    let dk = Key::parse(d).map(|k| k.display()).unwrap_or_default();
    if key.display() == dk { cfg_binds.remove(id); } else { cfg_binds.insert(id.to_string(), Value::String(key.display())); }
}

pub fn reset_all(cfg_binds: &mut Map<String, Value>) { cfg_binds.clear(); }

// ------------------------------------------------------------------ text editing

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChatOp {
    LineStart, LineEnd, CharBack, CharForward, WordBack, WordForward, BufferStart, BufferEnd,
    DeleteChar, KillLineEnd, KillLineStart, KillWordBack, KillWordForward,
    UpperWord, LowerWord, CapitalizeWord, TransposeWords, TransposeChars, Undo, Redo,
}

pub fn chat_op(id: &str) -> Option<ChatOp> {
    Some(match id {
        "chat.line-start" => ChatOp::LineStart, "chat.line-end" => ChatOp::LineEnd,
        "chat.char-back" => ChatOp::CharBack, "chat.char-forward" => ChatOp::CharForward,
        "chat.word-back" | "chat.word-back-win" => ChatOp::WordBack,
        "chat.word-forward" | "chat.word-forward-win" => ChatOp::WordForward,
        "chat.buffer-start" => ChatOp::BufferStart, "chat.buffer-end" => ChatOp::BufferEnd,
        "chat.delete-char" | "chat.delete-forward" => ChatOp::DeleteChar,
        "chat.kill-line-end" => ChatOp::KillLineEnd, "chat.kill-line-start" => ChatOp::KillLineStart,
        "chat.kill-word-back" | "chat.kill-word-back-alt" | "chat.kill-word-back-win" => ChatOp::KillWordBack,
        "chat.kill-word-forward" | "chat.kill-word-forward-win" => ChatOp::KillWordForward,
        "chat.upper-word" => ChatOp::UpperWord, "chat.lower-word" => ChatOp::LowerWord,
        "chat.capitalize-word" => ChatOp::CapitalizeWord, "chat.transpose-words" => ChatOp::TransposeWords,
        "chat.transpose-chars" => ChatOp::TransposeChars,
        "chat.undo" | "chat.undo-alt" => ChatOp::Undo, "chat.redo" => ChatOp::Redo,
        _ => return None,
    })
}

/// prod96: every chat-box action the window can run. The first variant keeps the prod95 editing ops exactly as
/// they were; the rest are the history / completion / find / jump actions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Edit(ChatOp),
    HistoryPrev, HistoryNext, HistorySearchBack, HistorySearchForward,
    HistoryPrefixBack, HistoryPrefixForward, HistoryFirst, HistoryLast,
    Complete, CompleteList, CompleteHistory,
    SearchReplace, SearchCancel, JumpChar, JumpCharBack,
}

pub fn act_of(id: &str) -> Option<Act> {
    if let Some(op) = chat_op(id) { return Some(Act::Edit(op)); }
    Some(match id {
        "chat.history-prev" | "chat.history-prev-alt" => Act::HistoryPrev,
        "chat.history-next" | "chat.history-next-alt" => Act::HistoryNext,
        "chat.history-search-back" => Act::HistorySearchBack,
        "chat.history-search-forward" => Act::HistorySearchForward,
        "chat.history-prefix-back" => Act::HistoryPrefixBack,
        "chat.history-prefix-forward" => Act::HistoryPrefixForward,
        "chat.history-first" => Act::HistoryFirst,
        "chat.history-last" => Act::HistoryLast,
        "chat.complete" => Act::Complete,
        "chat.complete-list" => Act::CompleteList,
        "chat.complete-history" => Act::CompleteHistory,
        "chat.search-replace" => Act::SearchReplace,
        "chat.search-cancel" => Act::SearchCancel,
        "chat.jump-char" => Act::JumpChar,
        "chat.jump-char-back" => Act::JumpCharBack,
        _ => return None,
    })
}

/// The action a real key press means, config.json first and SPECS order for conflicts. This is the ONE lookup the
/// window, the settings screen and the offscreen driver all use (prod95's `chat_key` in the UI is a thin wrapper).
pub fn key_action(cfg: &Value, key: Key) -> Option<Act> {
    SPECS.iter().find(|s| effective(cfg, s.id).norm() == key.norm()).and_then(|s| act_of(s.id))
}

/// prod96: incremental history search (Ctrl+R / Ctrl+S). `before` is the line to put back on Ctrl+G.
#[derive(Clone, Debug, PartialEq)]
pub struct HSearch { pub back: bool, pub q: String, pub idx: Option<usize>, pub before: (String, usize) }

/// prod96: the find & replace panel's own state. `matches` holds byte offsets (the panel is app UI, not history).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find { pub q: String, pub r: String, pub field: u8, pub cur: usize, pub matches: Vec<usize>, pub open: bool }

/// The chat box's text plus its caret. `caret` is a byte offset on a char boundary.
/// Undo stores (text, caret) snapshots; a kill / transform / delete pushes one, and the
/// caller decides when a whole run (typing a word, say) becomes one step.
///
/// prod96 adds the per-session history (sent inputs only) and the transient search / completion / jump state.
/// All of it lives here so the window and the offscreen driver run the same pure code.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Buffer {
    pub text: String,
    pub caret: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    pub hist: Vec<String>,
    pub hist_loaded: bool,
    pub hp: usize,                       // index into hist; hist.len() means "the draft"
    draft: Option<(String, usize)>,
    prefix: Option<String>,              // the fixed prefix while Alt+P/N walks the history
    pub hs: Option<HSearch>,
    pub comp: Option<Vec<String>>,       // the last Tab candidates
    pub comp_open: bool,                 // Alt+? asked for the list
    pub jump: Option<Jump>,
    pub find: Option<Find>,
    pub note: String,                    // one line shown beside the input (search / completion / jump)
    goal: Option<usize>,                 // prod100: the column (in characters) Up / Down try to keep across short lines; any other edit or move forgets it
    pub pick: Option<Pick>,              // prod98: the open @ / $ / / candidate list (kept apart from `comp`: touch() clears that on every keystroke)
}

/// prod98: an open trigger list. `start` = byte offset of the trigger character in the text; the query is `text[start+1..caret]`.
/// `items` was scanned once when the list opened; `shown` = indexes of the items matching the query (recomputed only when it changes).
#[derive(Clone, Debug, PartialEq)]
pub struct Pick { pub kind: crate::trigger::Kind, pub start: usize, pub items: Vec<crate::trigger::Item>, pub q: String, pub shown: Vec<usize>, pub sel: usize, pub cut: bool }
pub const PICK_MAX: usize = 200; // matches kept per query (the list scrolls inside them)

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Jump { Forward, Back }

pub const UNDO_MAX: usize = 200;

fn prev_b(t: &str, i: usize) -> usize {
    let mut j = i.min(t.len());
    if j == 0 { return 0; }
    j -= 1;
    while j > 0 && !t.is_char_boundary(j) { j -= 1; }
    j
}
fn next_b(t: &str, i: usize) -> usize {
    if i >= t.len() { return t.len(); }
    let mut j = i + 1;
    while j < t.len() && !t.is_char_boundary(j) { j += 1; }
    j
}
fn ch_at(t: &str, i: usize) -> Option<char> { t.get(i..).and_then(|s| s.chars().next()) }
fn ch_before(t: &str, i: usize) -> Option<char> { t.get(..i).and_then(|s| s.chars().next_back()) }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharClass { Kanji, Hiragana, Katakana, Alnum, Symbol }

/// The user's decision: a word ends where the character class changes
/// (kanji / hiragana / katakana / alphanumeric / symbol). Whitespace is a symbol.
pub fn class(c: char) -> CharClass {
    let u = c as u32;
    if (0x3041..=0x3096).contains(&u) || u == 0x309D || u == 0x309E { CharClass::Hiragana }
    else if (0x30A1..=0x30FA).contains(&u) || (0x30FC..=0x30FE).contains(&u) || u == 0x30A0 { CharClass::Katakana }
    else if (0x3400..=0x4DBF).contains(&u) || (0x4E00..=0x9FFF).contains(&u) || (0xF900..=0xFAFF).contains(&u)
        || (0x20000..=0x2FA1F).contains(&u) || u == 0x3005 || u == 0x3007 { CharClass::Kanji }
    else if c.is_alphanumeric() { CharClass::Alnum }
    else { CharClass::Symbol }
}

/// The run of one character class that ends at `i` (start, i). Empty at 0.
fn run_back(t: &str, i: usize) -> (usize, usize) {
    if i == 0 { return (0, 0); }
    let cl = match ch_before(t, i) { Some(c) => class(c), None => return (i, i) };
    let mut s = prev_b(t, i);
    loop {
        if s == 0 { break; }
        let p = prev_b(t, s);
        match ch_before(t, s) { Some(c) if class(c) == cl => s = p, _ => break }
    }
    (s, i)
}
/// The run of one character class that starts at `i` (i, end). Empty at the end.
fn run_forward(t: &str, i: usize) -> (usize, usize) {
    let cl = match ch_at(t, i) { Some(c) => class(c), None => return (i, i) };
    let mut e = i;
    while let Some(c) = ch_at(t, e) { if class(c) != cl { break; } e = next_b(t, e); }
    (i, e)
}

fn line_start(t: &str, i: usize) -> usize { t.get(..i).and_then(|s| s.rfind('\n')).map(|p| p + 1).unwrap_or(0) }
fn line_end(t: &str, i: usize) -> usize { t.get(i..).and_then(|s| s.find('\n')).map(|p| i + p).unwrap_or(t.len()) }

impl Buffer {
    pub fn from(text: &str) -> Buffer { let mut b = Buffer::default(); b.text = text.to_string(); b.caret = b.text.len(); b }
    pub fn set_text(&mut self, t: String) {
        self.text = t; self.caret = self.text.len(); self.undo.clear(); self.redo.clear();
        self.hs = None; self.comp = None; self.comp_open = false; self.jump = None; self.find = None; self.note.clear(); self.pick = None;
        self.hp = self.hist.len(); self.draft = None; self.prefix = None;
    }
    pub fn clear(&mut self) { self.set_text(String::new()); }
    pub fn is_empty(&self) -> bool { self.text.is_empty() }
    pub fn caret_utf16(&self) -> u32 { self.text.get(..self.caret).map(|s| s.encode_utf16().count()).unwrap_or(0) as u32 }
    pub fn clamp_caret(&mut self) {
        if self.caret > self.text.len() { self.caret = self.text.len(); }
        while self.caret > 0 && !self.text.is_char_boundary(self.caret) { self.caret -= 1; }
    }

    /// prod96: replace the loaded history of this session and stand the cursor at the draft.
    pub fn set_history(&mut self, h: Vec<String>) { self.hist = h; self.hist_loaded = true; self.leave_nav(); self.hs = None; }
    /// prod96: a sent input joins the tail (one duplicate in a row is dropped, as in readline).
    pub fn remember_sent(&mut self, text: &str) {
        let t = text.trim();
        if t.is_empty() { return; }
        if self.hist.last().map(|x| x.as_str()) != Some(t) { self.hist.push(t.to_string()); }
        self.leave_nav(); self.hs = None;
    }
    fn leave_nav(&mut self) { self.hp = self.hist.len(); self.draft = None; self.prefix = None; }
    /// typing or deleting means the recalled line is being edited: it is no longer "history browsing".
    fn touch(&mut self) { self.leave_nav(); self.comp = None; self.comp_open = false; if self.hs.is_none() { self.note.clear(); } }

    fn snap(&mut self) {
        self.goal = None;
        if self.undo.len() >= UNDO_MAX { self.undo.remove(0); }
        self.undo.push((self.text.clone(), self.caret));
        self.redo.clear();
    }

    /// Insert text at the caret (typing, paste, voice). One snapshot per call.
    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() { return; }
        self.clamp_caret();
        self.touch();
        self.snap();
        self.text.insert_str(self.caret, s);
        self.caret += s.len();
        self.find_fix(); // prod97 (R9): voice / paste can change the text while the panel is open
        self.pick_sync(); // prod98: a paste / voice insert while a trigger list is open: the query follows it (or the list closes), so Enter never overwrites the pasted text
    }

    /// prod97 (R9): the find panel's byte offsets describe the text it last saw; after any other edit
    /// they are stale, so recompute before the next replace slices the buffer.
    fn find_fix(&mut self) { if self.find.is_some() { self.find_refresh(); } }
    pub fn push_char(&mut self, c: char) { let mut b = [0u8; 4]; self.insert_str(c.encode_utf8(&mut b)); }

    pub fn backspace(&mut self) {
        self.clamp_caret();
        if self.caret == 0 { return; }
        self.touch();
        self.snap();
        let p = prev_b(&self.text, self.caret);
        self.text.replace_range(p..self.caret, "");
        self.caret = p;
    }

    pub fn delete_forward(&mut self) {
        self.clamp_caret();
        if self.caret >= self.text.len() { return; }
        self.snap();
        let n = next_b(&self.text, self.caret);
        self.text.replace_range(self.caret..n, "");
    }

    /// Ctrl+X with no selection: the whole box leaves at once, as one undo step.
    pub fn cut_all(&mut self) -> Option<String> {
        if self.text.is_empty() { return None; }
        self.snap();
        self.caret = 0;
        Some(std::mem::take(&mut self.text))
    }

    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some((t, c)) => { self.redo.push((std::mem::replace(&mut self.text, t), self.caret)); self.caret = c; true }
            None => false,
        }
    }
    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some((t, c)) => { self.undo.push((std::mem::replace(&mut self.text, t), self.caret)); self.caret = c; true }
            None => false,
        }
    }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }

    /// Run one chat editing operation. Returns the text that should also go to the
    /// clipboard (kill operations only; empty string = nothing).
    pub fn apply(&mut self, op: ChatOp) -> Option<String> {
        self.clamp_caret();
        // prod97 (R6): only caret movement leaves history browsing intact. Every kill / delete /
        // transform / undo ends it, so Alt+P looks at the line as it is now (and typing starts a
        // fresh walk), exactly like insert_str / backspace already did through touch().
        match op {
            ChatOp::LineStart | ChatOp::LineEnd | ChatOp::CharBack | ChatOp::CharForward
            | ChatOp::WordBack | ChatOp::WordForward | ChatOp::BufferStart | ChatOp::BufferEnd => {}
            _ => self.touch(),
        }
        self.goal = None;
        let r = self.apply_inner(op);
        self.find_fix(); // prod97 (R9): an edit while the find panel is open invalidates its offsets
        r
    }

    fn apply_inner(&mut self, op: ChatOp) -> Option<String> {
        match op {
            ChatOp::LineStart => { self.caret = line_start(&self.text, self.caret); None }
            ChatOp::LineEnd => { self.caret = line_end(&self.text, self.caret); None }
            ChatOp::CharBack => { self.caret = prev_b(&self.text, self.caret); None }
            ChatOp::CharForward => { self.caret = next_b(&self.text, self.caret); None }
            ChatOp::WordBack => { self.caret = run_back(&self.text, self.caret).0; None }
            ChatOp::WordForward => { self.caret = run_forward(&self.text, self.caret).1; None }
            ChatOp::BufferStart => { self.caret = 0; None }
            ChatOp::BufferEnd => { self.caret = self.text.len(); None }
            ChatOp::DeleteChar => { self.delete_forward(); None }
            ChatOp::KillLineEnd => {
                let e = line_end(&self.text, self.caret);
                let (a, b) = if e == self.caret && self.caret < self.text.len() { (self.caret, next_b(&self.text, self.caret)) } else { (self.caret, e) };
                self.cut(a, b)
            }
            ChatOp::KillLineStart => { let a = line_start(&self.text, self.caret); let c = self.caret; self.cut(a, c) }
            ChatOp::KillWordBack => { let (a, b) = run_back(&self.text, self.caret); self.cut(a, b) }
            ChatOp::KillWordForward => { let (a, b) = run_forward(&self.text, self.caret); self.cut(a, b) }
            ChatOp::UpperWord => { self.transform_word(|s| s.chars().flat_map(|c| c.to_uppercase()).collect()); None }
            ChatOp::LowerWord => { self.transform_word(|s| s.chars().flat_map(|c| c.to_lowercase()).collect()); None }
            ChatOp::CapitalizeWord => { self.transform_word(|s| { let mut it = s.chars(); match it.next() { Some(f) => f.to_uppercase().collect::<String>() + &it.as_str().to_lowercase(), None => String::new() } }); None }
            ChatOp::TransposeWords => { self.transpose_words(); None }
            ChatOp::TransposeChars => { self.transpose_chars(); None }
            ChatOp::Undo => { self.undo(); None }
            ChatOp::Redo => { self.redo(); None }
        }
    }

    fn cut(&mut self, a: usize, b: usize) -> Option<String> {
        if a >= b { return None; }
        self.snap();
        let killed = self.text.get(a..b)?.to_string();
        self.text.replace_range(a..b, "");
        self.caret = a;
        Some(killed)
    }

    /// The word at the caret, or the next one; symbols are skipped (readline's word rules).
    fn word_span(&self, caret: usize) -> Option<(usize, usize)> {
        let t = &self.text;
        if caret < t.len() {
            let (a, b) = run_forward(t, caret);
            if a < b && class(ch_at(t, a)?) != CharClass::Symbol { return Some((a, b)); }
            let mut j = b;
            while j < t.len() { let (c, d) = run_forward(t, j); if c >= d { break; } if class(ch_at(t, c)?) != CharClass::Symbol { return Some((c, d)); } j = d; }
        }
        if caret > 0 { let (a, b) = run_back(t, caret); if a < b && class(ch_at(t, a)?) != CharClass::Symbol { return Some((a, b)); } }
        None
    }

    fn transform_word<F: Fn(&str) -> String>(&mut self, f: F) {
        let Some((a, b)) = self.word_span(self.caret) else { return };
        let new = f(&self.text[a..b]);
        if new == self.text[a..b] { return; }
        self.snap();
        self.text.replace_range(a..b, &new);
        self.caret = a + new.len();
    }

    fn transpose_chars(&mut self) {
        if self.text.chars().count() < 2 { return; }
        if self.caret >= self.text.len() {
            let b1 = prev_b(&self.text, self.text.len()); let b2 = prev_b(&self.text, b1);
            let last = self.text[b1..].to_string(); let prev = self.text[b2..b1].to_string();
            let end = self.text.len();
            self.snap();
            self.text.replace_range(b2..end, &format!("{last}{prev}"));
            self.caret = self.text.len();
        } else {
            let a = prev_b(&self.text, self.caret); let b = next_b(&self.text, self.caret);
            if a == self.caret { return; } // at the very start: nothing left to drag forward
            let left = self.text[a..self.caret].to_string(); let right = self.text[self.caret..b].to_string();
            self.snap();
            self.text.replace_range(a..b, &format!("{right}{left}"));
            self.caret = b;
        }
    }

    fn transpose_words(&mut self) {
        let mut i = self.caret;
        // skip trailing symbols, then take the word before the caret
        while i > 0 && ch_before(&self.text, i).map(|c| class(c) == CharClass::Symbol).unwrap_or(false) { i = prev_b(&self.text, i); }
        if i == 0 { return; }
        let (w2s, w2e) = run_back(&self.text, i);
        if w2s == w2e { return; }
        let mut j = w2s;
        while j > 0 && ch_before(&self.text, j).map(|c| class(c) == CharClass::Symbol).unwrap_or(false) { j = prev_b(&self.text, j); }
        if j == 0 { return; }
        let (w1s, w1e) = run_back(&self.text, j);
        if w1s == w1e { return; }
        let new = format!("{}{}{}{}{}", &self.text[..w1s], &self.text[w2s..w2e], &self.text[w1e..w2s], &self.text[w1s..w1e], &self.text[w2e..]);
        self.snap();
        self.text = new;
        self.caret = w2e;
    }
}

// ------------------------------------------------------------------ prod96: history, completion, find & jump

/// Read the sent inputs out of one `history/<sid>.jsonl` (the host's own file). Newer files mark them
/// `hachiware_user`; older ones may only carry a plain user message (the first name was `oreore_user`,
/// which the window and the host still accept), so both shapes are accepted too.
pub fn history_inputs(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let t = if v["type"] == "hachiware_user" || v["type"] == "oreore_user" { v["text"].as_str().map(String::from) }
            else if v["type"] == "user" {
                match &v["message"]["content"] {
                    Value::String(s) => Some(s.clone()),
                    Value::Array(a) => a.iter().find(|x| x["type"] == "text").and_then(|x| x["text"].as_str()).map(String::from),
                    _ => None,
                }
            } else { None };
        if let Some(t) = t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if out.last() != Some(&t) { out.push(t); }
        }
    }
    out
}

/// The common leading characters of the candidates (a completion stops here when several match).
pub fn common_prefix(v: &[String]) -> String {
    let Some(first) = v.first() else { return String::new() };
    let mut n = first.chars().count();
    for s in &v[1..] { n = n.min(s.chars().zip(first.chars()).take_while(|(a, b)| a == b).count()); }
    first.chars().take(n).collect()
}

/// Path-ish means "Tab should look at the file system": a separator, a drive colon, a home tilde, or a leading dot.
pub fn path_like(t: &str) -> bool { t.contains('/') || t.contains('\\') || t.contains(':') || t.contains('~') || t.starts_with('.') }

fn home_dir() -> std::path::PathBuf { std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default() }

/// Complete one token against the process's current directory (the definition says the process cwd).
/// Directory candidates end with a separator so a second Tab can go on inside them.
/// prod97 (R7): `~` / `..` / `.` without a separator mean the home / parent / current directory, and a
/// bare drive ("C:") means that drive's root; before, all three looked for a file of that exact name.
pub fn path_candidates(token: &str, cwd: &std::path::Path) -> Vec<String> {
    let owned: String;
    let (dirpart, namepart) = if token == "~" { ("~/", "") }
        else if token == ".." { ("../", "") }
        else if token == "." { ("./", "") }
        else if token.len() == 2 && token.ends_with(':') { owned = format!("{token}\\"); (owned.as_str(), "") }
        else {
            match token.rfind(|c| c == '/' || c == '\\') { Some(i) => token.split_at(i + 1), None => ("", token) }
        };
    let sep = dirpart.chars().last().unwrap_or('\\');
    let base: std::path::PathBuf = if dirpart.is_empty() { cwd.to_path_buf() }
        else if let Some(rest) = dirpart.strip_prefix('~') { home_dir().join(rest.trim_start_matches(['/', '\\'])) }
        else { let p = std::path::PathBuf::from(dirpart); if p.is_absolute() { p } else { cwd.join(p) } };
    let Ok(rd) = std::fs::read_dir(&base) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.to_lowercase().starts_with(&namepart.to_lowercase()) { continue; }
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        out.push(format!("{dirpart}{name}{}", if is_dir { sep.to_string() } else { String::new() }));
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    out
}

impl Buffer {
    // ---------------------------------------------------------- history

    /// Save the line being edited the first time a history action runs.
    fn begin_nav(&mut self) { if self.draft.is_none() { self.draft = Some((self.text.clone(), self.caret)); } }
    fn show_hist(&mut self, i: usize) {
        self.snap(); // prod97 (R6): recalling a line is undoable (Ctrl+Z returns to the line before it)
        self.hp = i; self.text = self.hist[i].clone(); self.caret = self.text.len();
    }

    /// Ctrl+P / Alt+↑: one older sent input. At the oldest one it stays there.
    pub fn hist_prev(&mut self) -> bool {
        if self.hist.is_empty() { self.note = "履歴がありません".into(); return false; }
        self.begin_nav(); self.hs = None; self.comp = None; self.comp_open = false;
        if self.hp == 0 { self.note = "これが一番古い履歴です".into(); return false; }
        let i = self.hp.min(self.hist.len()) - 1; self.show_hist(i); self.note.clear(); true
    }
    /// Ctrl+N / Alt+↓: one newer sent input; past the newest, the draft comes back.
    pub fn hist_next(&mut self) -> bool {
        self.hs = None; self.comp = None; self.comp_open = false;
        if self.draft.is_none() { self.note = "履歴をたどっていません".into(); return false; }
        if self.hp + 1 < self.hist.len() { self.show_hist(self.hp + 1); self.note.clear(); true }
        else { self.restore_draft(); true }
    }
    fn restore_draft(&mut self) {
        if let Some((t, c)) = self.draft.take() { self.snap(); self.text = t; self.caret = c; } // prod97 (R6): one undo step
        self.hp = self.hist.len(); self.prefix = None; self.note.clear();
    }
    /// Alt+<: the oldest sent input.
    pub fn hist_first(&mut self) -> bool {
        if self.hist.is_empty() { self.note = "履歴がありません".into(); return false; }
        self.begin_nav(); self.show_hist(0); self.note.clear(); true
    }
    /// Alt+>: back to the line that was being edited.
    pub fn hist_last(&mut self) -> bool {
        if self.draft.is_none() { self.note = "履歴をたどっていません".into(); return false; }
        self.hs = None; self.restore_draft(); true
    }
    /// Alt+P / Alt+N: walk the history by a fixed prefix (the line as it was when the walk began).
    pub fn hist_prefix(&mut self, back: bool) -> bool {
        if self.hist.is_empty() { self.note = "履歴がありません".into(); return false; }
        if self.prefix.is_none() { self.begin_nav(); self.prefix = Some(self.text.clone()); }
        let p = self.prefix.clone().unwrap_or_default();
        self.hs = None; self.comp = None; self.comp_open = false;
        let found = if back {
            if self.hp == 0 { None } else { (0..self.hp.min(self.hist.len())).rev().find(|&i| self.hist[i].starts_with(&p)) }
        } else if self.hp + 1 < self.hist.len() {
            (self.hp + 1..self.hist.len()).find(|&i| self.hist[i].starts_with(&p))
        } else { None };
        match found { Some(i) => { self.show_hist(i); self.note = format!("前方一致 \"{p}\""); true }
            None => { self.note = format!("前方一致 \"{p}\" の履歴はありません"); false } }
    }

    // ---------------------------------------------------------- incremental search (Ctrl+R / Ctrl+S)

    pub fn hsearch(&mut self, back: bool) {
        let before = if let Some(hs) = &self.hs { hs.before.clone() } else { (self.text.clone(), self.caret) };
        self.hs = Some(HSearch { back, q: String::new(), idx: None, before });
        self.comp = None; self.comp_open = false;
        self.hsearch_update();
    }
    fn hsearch_update(&mut self) {
        let Some((q, back)) = self.hs.as_ref().map(|h| (h.q.clone(), h.back)) else { return };
        let head = if back { "後方検索" } else { "前方検索" };
        if q.is_empty() { self.note = format!("({head}) 検索文字列を入力（Enter 確定・Ctrl+G 中止）"); return; }
        let idx = if back { (0..self.hist.len()).rev().find(|&i| self.hist[i].starts_with(&q)) }
            else { (0..self.hist.len()).find(|&i| self.hist[i].starts_with(&q)) };
        if let Some(i) = idx {
            let shown: String = self.hist[i].chars().take(40).collect();
            self.text = self.hist[i].clone(); self.caret = self.text.len();
            self.note = format!("({head}) \"{q}\" → {shown}");
        } else {
            let b = self.hs.as_ref().map(|h| h.before.clone());
            if let Some((t, c)) = b { self.text = t; self.caret = c; }
            self.note = format!("({head}) \"{q}\" → 一致なし");
        }
        if let Some(h) = self.hs.as_mut() { h.idx = idx; }
    }
    pub fn hsearch_char(&mut self, c: char) { if let Some(h) = self.hs.as_mut() { h.q.push(c); } self.hsearch_update(); }
    pub fn hsearch_backspace(&mut self) {
        if let Some(h) = self.hs.as_mut() { h.q.pop(); }
        let empty = self.hs.as_ref().map(|h| h.q.is_empty()).unwrap_or(false);
        if empty { if let Some((t, c)) = self.hs.as_ref().map(|h| h.before.clone()) { self.text = t; self.caret = c; } }
        self.hsearch_update();
    }
    /// prod97 (R5): Ctrl+R / Ctrl+S again while searching walks to the older / newer match of the
    /// same query (readline repeats the search; the first call still starts it).
    pub fn hsearch_repeat(&mut self, back: bool) -> bool {
        let Some((q, idx)) = self.hs.as_ref().map(|h| (h.q.clone(), h.idx)) else { return false };
        if let Some(h) = self.hs.as_mut() { h.back = back; }
        let head = if back { "後方検索" } else { "前方検索" };
        if q.is_empty() { self.hsearch_update(); return false; }
        let found = match idx {
            Some(i) if back => (0..i).rev().find(|&j| self.hist[j].starts_with(&q)),
            Some(i) => (i + 1..self.hist.len()).find(|&j| self.hist[j].starts_with(&q)),
            None if back => (0..self.hist.len()).rev().find(|&j| self.hist[j].starts_with(&q)),
            None => (0..self.hist.len()).find(|&j| self.hist[j].starts_with(&q)),
        };
        match found {
            Some(i) => {
                let shown: String = self.hist[i].chars().take(40).collect();
                self.text = self.hist[i].clone(); self.caret = self.text.len();
                self.note = format!("({head}) \"{q}\" → {shown}");
                if let Some(h) = self.hs.as_mut() { h.idx = Some(i); }
                true
            }
            None => { self.note = format!("({head}) \"{q}\" → これ以上ありません"); false }
        }
    }
    /// Enter: keep the match and leave the search (this never sends).
    pub fn hsearch_accept(&mut self) { self.hs = None; self.note.clear(); }
    /// Ctrl+G / Esc: put the pre-search line and caret back.
    pub fn hsearch_cancel(&mut self) -> bool {
        match self.hs.take() { Some(h) => { self.text = h.before.0; self.caret = h.before.1; self.note.clear(); true } None => false }
    }

    // ---------------------------------------------------------- completion (Tab / Alt+? / Alt+Ctrl+I)

    fn candidates(&self, cwd: &std::path::Path, history_only: bool) -> Option<(usize, usize, Vec<String>)> {
        self.text.get(..self.caret)?;
        let start = self.text[..self.caret].rfind(char::is_whitespace).map(|i| i + self.text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)).unwrap_or(0);
        let token = &self.text[start..self.caret];
        if token.is_empty() { return None; }
        if !history_only && path_like(token) {
            let c = path_candidates(token, cwd);
            // prod97 (R7): a path-ish token with no file match ("メモ:abc", a URL) falls back to the
            // history candidates instead of dead-ending on "補完候補がありません".
            if !c.is_empty() { return Some((start, self.caret, c)); }
        }
        let prefix = &self.text[..self.caret];
        let out: Vec<String> = self.hist.iter().filter(|h| h.starts_with(prefix)).cloned().collect();
        Some((0, self.caret, out))
    }

    pub fn complete(&mut self, cwd: &std::path::Path, history_only: bool) -> Vec<String> {
        self.clamp_caret();
        self.comp = None; self.comp_open = false; self.pick = None;
        let Some((start, end, cands)) = self.candidates(cwd, history_only) else { self.note = "補完対象がありません".into(); return Vec::new() };
        if cands.is_empty() { self.note = "補完候補がありません".into(); return Vec::new() }
        if cands.len() == 1 {
            let c = cands[0].clone(); self.replace_span(start, end, &c); self.caret = start + c.len();
        } else {
            let cp = common_prefix(&cands);
            let old = self.text[start..end].chars().count();
            if cp.chars().count() > old { self.replace_span(start, end, &cp); self.caret = start + cp.len(); }
        }
        self.hs = None; self.leave_nav();
        self.comp = Some(cands.clone()); self.comp_open = false;
        self.note = if cands.len() == 1 { "補完しました".into() } else { format!("候補 {} 件（Alt+? で一覧）", cands.len()) };
        cands
    }
    /// Alt+?: show the candidates without changing the text. With nothing computed yet, look them up now.
    pub fn preview(&mut self, cwd: &std::path::Path) -> Vec<String> {
        self.pick = None;
        if self.comp.is_none() { if let Some((_, _, c)) = self.candidates(cwd, false) { self.comp = Some(c); } }
        let list = self.comp.clone().unwrap_or_default();
        self.comp_open = !list.is_empty();
        self.note = if list.is_empty() { "補完候補がありません".into() } else { format!("候補 {} 件", list.len()) };
        list
    }
    fn replace_span(&mut self, a: usize, b: usize, s: &str) {
        if a > b || b > self.text.len() { return; }
        self.snap(); self.text.replace_range(a..b, s);
    }

    // ---------------------------------------------------------- find & replace (Ctrl+H)

    pub fn find_open(&mut self) -> bool {
        if self.find.is_some() { return false; }
        self.find = Some(Find { open: true, ..Default::default() });
        self.comp = None; self.comp_open = false; self.hs = None; self.note.clear(); true
    }
    pub fn find_close(&mut self) { self.find = None; }

    /// Recompute every match (non-overlapping) and park `cur` on the first one at/after the caret.
    pub fn find_refresh(&mut self) {
        let (q, caret) = match self.find.as_ref() { Some(f) => (f.q.clone(), self.caret), None => return };
        if q.is_empty() { if let Some(f) = self.find.as_mut() { f.matches.clear(); f.cur = 0; } return; }
        let ms: Vec<usize> = self.text.match_indices(&q).map(|(i, _)| i).collect();
        if let Some(f) = self.find.as_mut() {
            f.cur = ms.iter().position(|&m| m >= caret).unwrap_or(0);
            f.matches = ms;
        }
    }
    pub fn find_field(&mut self, field: u8) { if let Some(f) = self.find.as_mut() { f.field = field; } }
    pub fn find_char(&mut self, c: char) {
        let Some(f) = self.find.as_mut() else { return };
        if f.field == 0 { f.q.push(c); } else { f.r.push(c); }
        self.find_refresh();
    }
    pub fn find_backspace(&mut self) {
        let Some(f) = self.find.as_mut() else { return };
        if f.field == 0 { f.q.pop(); } else { f.r.pop(); }
        self.find_refresh();
    }
    /// Move the caret to the next / previous match.
    pub fn find_step(&mut self, dir: i32) -> bool {
        let n = self.find.as_ref().map(|f| f.matches.len()).unwrap_or(0);
        if n == 0 { return false; }
        let f = self.find.as_mut().unwrap();
        if dir >= 0 && self.caret != f.matches[f.cur] {
            self.caret = f.matches[f.cur]; // Enter first lands on the current match, then walks forward
            return true;
        }
        f.cur = if dir >= 0 { (f.cur + 1) % n } else { (f.cur + n - 1) % n };
        self.caret = f.matches[f.cur]; true
    }
    pub fn find_replace_one(&mut self) -> bool {
        let Some(f) = self.find.as_ref() else { return false };
        if f.matches.is_empty() { return false; }
        let (m, q, r) = (f.matches[f.cur.min(f.matches.len() - 1)], f.q.clone(), f.r.clone());
        // prod97 (R9): the text may have changed since the matches were computed (voice input while the
        // panel is open). Never slice at a stale / non-boundary offset: recompute and give up instead.
        let Some(rest) = self.text.get(m..) else { self.find_refresh(); return false };
        if !rest.starts_with(&q) { self.find_refresh(); return false; }
        self.snap(); self.text.replace_range(m..m + q.len(), &r); self.caret = m + r.len();
        self.find_refresh(); true
    }
    pub fn find_replace_all(&mut self) -> usize {
        let Some(f) = self.find.as_ref() else { return 0 };
        if f.matches.is_empty() { return 0; }
        let (q, r, ms) = (f.q.clone(), f.r.clone(), f.matches.clone());
        self.snap();
        let mut done = 0;
        for &m in ms.iter().rev() {
            if self.text.get(m..).map(|s| s.starts_with(&q)).unwrap_or(false) {
                self.text.replace_range(m..m + q.len(), &r);
                done += 1;
            }
        }
        // prod97 (R9): the old caret may sit inside a multibyte character now (replacement lengths
        // differ); clamp_caret walks it back to a boundary so the next frame / slice is safe.
        self.caret = self.caret.min(self.text.len());
        self.clamp_caret();
        self.find_refresh(); done
    }
    pub fn find_status(&self) -> Option<String> {
        let f = self.find.as_ref()?;
        let n = f.matches.len();
        Some(if f.q.is_empty() { "検索と置換: 検索文字列を入力（Tab で置換欄・Enter 次・Shift+Enter 前・Ctrl+Enter 置換・Ctrl+Shift+Enter すべて・Esc 閉じる）".into() }
            else { format!("検索 \"{}\" / 一致 {}/{}", f.q, if n == 0 { 0 } else { f.cur + 1 }, n) })
    }

    // ---------------------------------------------------------- jump to a character (Ctrl+] / Alt+Ctrl+])

    pub fn jump_begin(&mut self, back: bool) { self.jump = Some(if back { Jump::Back } else { Jump::Forward }); self.note = "ジャンプ: 次の文字を押してください（Esc 中止）".into(); }
    pub fn jump_char(&mut self, c: char) -> bool {
        let Some(dir) = self.jump.take() else { return false };
        self.note.clear(); self.clamp_caret();
        match dir {
            Jump::Forward => {
                let from = self.caret + ch_at(&self.text, self.caret).map(|c| c.len_utf8()).unwrap_or(0);
                if let Some(p) = self.text.get(from..).and_then(|s| s.find(c)) { self.caret = from + p; true } else { false }
            }
            Jump::Back => {
                if let Some(p) = self.text.get(..self.caret).and_then(|s| s.rfind(c)) { self.caret = p; true } else { false }
            }
        }
    }

    // ---------------------------------------------------------- input triggers (@ file / $ skill / / command): prod98

    /// Called right after a plain typed character was inserted. `direct` = it came from a real key press, not from an IME commit.
    /// Opens the list for `@` (after whitespace / at the start), `$` and `/` (only at the very start of the message: Claude Code runs
    /// `/name` only there). A `$` in the middle stays a plain character and says so on the note line. Scans once, here.
    /// `cwd` = the session's folder, `home` = the user-level root (see `trigger::home_dir`).
    pub fn typed_trigger(&mut self, c: char, direct: bool, cwd: &std::path::Path, home: &std::path::Path) {
        use crate::trigger::{self as t, Kind};
        if !direct || !matches!(c, '@' | '$' | '/') || self.hs.is_some() || self.find.is_some() || self.jump.is_some() { return; }
        self.clamp_caret();
        let start = self.caret.saturating_sub(c.len_utf8());
        if self.text.get(start..self.caret) != Some(c.to_string().as_str()) { return; }
        let before = &self.text[..start];
        let head = before.trim().is_empty();
        let after_space = before.chars().next_back().map(|x| x.is_whitespace()).unwrap_or(true);
        let (kind, items, cut) = match c {
            '@' if after_space => {
                if !cwd.is_dir() { self.note = "作業フォルダがないので @ ファイルは出せません".into(); return; }
                let (f, cut) = t::scan_files(cwd, t::FILE_CAP, t::FILE_MS); (Kind::File, f, cut)
            }
            '$' if head => (Kind::Skill, t::scan_skills(home, cwd), false),
            '/' if head => (Kind::Command, t::scan_commands(home, cwd), false),
            '$' if after_space => { self.note = "$ でスキルを呼べるのはメッセージの先頭だけです（ここでは文字のままです）".into(); return; }
            _ => return,
        };
        self.comp = None; self.comp_open = false;
        self.pick = Some(Pick { kind, start, items, q: String::new(), shown: Vec::new(), sel: 0, cut });
        self.pick_sync();
    }
    /// Would typing `c` at the caret open a list? `@` needs the start or a space before it; `$` and `/` the head of the message.
    pub fn trigger_pos_ok(&self, c: char) -> bool {
        let before = self.text.get(..self.caret).unwrap_or("");
        match c { '@' => before.chars().next_back().map(|x| x.is_whitespace()).unwrap_or(true), '$' | '/' => before.trim().is_empty(), _ => false }
    }
    /// prod100: Up / Down inside the box move between lines (columns counted in characters, the first column asked for is kept across
    /// short lines). False = already on the first / last line (nothing moves; the history keys are separate: Ctrl+P / N, Alt+Up / Down).
    pub fn line_move(&mut self, down: bool) -> bool {
        self.clamp_caret();
        let ls = line_start(&self.text, self.caret);
        let col = self.goal.unwrap_or_else(|| self.text[ls..self.caret].chars().count());
        let target = if down {
            let le = line_end(&self.text, self.caret);
            if le >= self.text.len() { return false; }
            le + 1
        } else {
            if ls == 0 { return false; }
            line_start(&self.text, ls - 1)
        };
        let end = line_end(&self.text, target);
        let n = self.text[target..end].chars().count().min(col);
        self.caret = target + self.text[target..end].char_indices().nth(n).map(|(i, _)| i).unwrap_or(end - target);
        self.goal = Some(col);
        true
    }
    /// Keep the open list true to the text: it closes when the trigger character is gone, the caret left the word, or another
    /// search mode took the box; otherwise the matches follow the query.
    pub fn pick_sync(&mut self) {
        let Some(p) = self.pick.as_mut() else { return };
        let ok = self.hs.is_none() && self.find.is_none() && self.jump.is_none() && self.caret > p.start
            && self.text.get(p.start..p.start + 1).map(|ch| matches!((p.kind, ch), (crate::trigger::Kind::File, "@") | (crate::trigger::Kind::Skill, "$") | (crate::trigger::Kind::Command, "/"))).unwrap_or(false)
            && self.text.get(p.start + 1..self.caret).map(|q| !q.contains(char::is_whitespace)).unwrap_or(false);
        if !ok { self.pick = None; return; }
        let q = self.text[p.start + 1..self.caret].to_string();
        if q != p.q || p.shown.is_empty() { p.shown = crate::trigger::filter(&p.items, &q, PICK_MAX); if q != p.q { p.sel = 0; } p.q = q; p.sel = p.sel.min(p.shown.len().saturating_sub(1)); }
    }
    /// A list is on screen and owns Up / Down / Tab / Enter / Esc: open AND it has at least one match.
    pub fn pick_active(&self) -> bool { self.pick.as_ref().map(|p| !p.shown.is_empty()).unwrap_or(false) }
    pub fn pick_move(&mut self, d: i32) { if let Some(p) = self.pick.as_mut() { let n = p.shown.len() as i32; if n > 0 { p.sel = (p.sel as i32 + d).rem_euclid(n) as usize; } } }
    pub fn pick_close(&mut self) { self.pick = None; }
    /// Replace `<trigger><query>` with the choice: `@path ` / `/skill-name ` (a `$` becomes the `/name` Claude Code accepts) / `/command `.
    pub fn pick_accept(&mut self) -> bool {
        let Some(p) = self.pick.take() else { return false };
        let Some(&i) = p.shown.get(p.sel) else { return false };
        let it = &p.items[i];
        let ins = match p.kind { crate::trigger::Kind::File => format!("@{} ", it.name), _ => format!("/{} ", it.name) };
        let (a, b) = (p.start, self.caret.min(self.text.len()));
        if a > b || !self.text.is_char_boundary(a) || !self.text.is_char_boundary(b) { return false; }
        self.leave_nav();
        self.replace_span(a, b, &ins); self.caret = a + ins.len();
        self.note = format!("{} を入れました", ins.trim_end());
        true
    }

    // ---------------------------------------------------------- one entry point for every action

    /// Ctrl+G: stop every search state at once (history search, jump, completion, the find panel).
    /// False = nothing was running (the definition says do nothing).
    pub fn cancel_all(&mut self) -> bool {
        let mut any = false;
        if self.hsearch_cancel() { any = true; }
        if self.jump.take().is_some() { any = true; }
        if self.comp.is_some() || self.comp_open { self.comp = None; self.comp_open = false; any = true; }
        if self.pick.take().is_some() { any = true; }
        if self.find.is_some() { self.find = None; any = true; }
        if any { self.note.clear(); }
        any
    }

    pub fn status(&self) -> Option<String> {
        if let Some(f) = self.find_status() { return Some(f); }
        if !self.note.is_empty() { return Some(self.note.clone()); }
        None
    }

    /// Run one action id. The kill text is returned for the clipboard, exactly as prod95's `apply` did.
    pub fn apply_act(&mut self, act: Act, cwd: &std::path::Path) -> Option<String> {
        match act {
            Act::Edit(op) => self.apply(op),
            Act::HistoryPrev => { self.hist_prev(); None }
            Act::HistoryNext => { self.hist_next(); None }
            Act::HistoryFirst => { self.hist_first(); None }
            Act::HistoryLast => { self.hist_last(); None }
            Act::HistoryPrefixBack => { self.hist_prefix(true); None }
            Act::HistoryPrefixForward => { self.hist_prefix(false); None }
            Act::HistorySearchBack => { self.hsearch(true); None }
            Act::HistorySearchForward => { self.hsearch(false); None }
            Act::Complete => { self.complete(cwd, false); None }
            Act::CompleteHistory => { self.complete(cwd, true); None }
            Act::CompleteList => { self.preview(cwd); None }
            Act::SearchReplace => { self.find_open(); None }
            Act::SearchCancel => { self.cancel_all(); None }
            Act::JumpChar => { self.jump_begin(false); None }
            Act::JumpCharBack => { self.jump_begin(true); None }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(s: &str) -> Buffer { Buffer::from(s) }
    fn at(s: &str, caret: usize) -> Buffer { let mut b = Buffer::from(s); b.caret = caret; b }

    #[test]
    fn key_parse_display_round_trip() {
        for s in ["Ctrl+A", "Alt+Backspace", "Ctrl+←", "Ctrl+Home", "Ctrl+Delete", "Delete", "Tab", "Alt+↑", "Alt+<", "Alt+>", "Ctrl+_", "Ctrl+]", "Ctrl+Alt+I", "Ctrl+Shift+Z"] {
            let k = Key::parse(s).unwrap_or_else(|| panic!("parse {s}"));
            assert_eq!(k.display(), s, "round trip {s}");
        }
        assert_eq!(Key::parse("ctrl+a").unwrap().display(), "Ctrl+A");
        assert!(Key::parse("Ctrl+").is_none());
        assert!(Key::parse("Nope+X").is_none());
    }

    #[test]
    fn defaults_are_unique_and_parse() {
        let cfg = Value::Null;
        for s in SPECS { assert!(Key::parse(s.default).is_some(), "default of {} = {}", s.id, s.default); }
        assert!(conflicts(&cfg).is_empty(), "defaults must not collide: {:?}", conflicts(&cfg));
    }

    #[test]
    fn assignment_and_reset() {
        let mut map = Map::new();
        assign(&mut map, "chat.line-start", Key::parse("Ctrl+L").unwrap());
        assert_eq!(map["chat.line-start"], "Ctrl+L");
        let cfg = serde_json::json!({ "keybinds": map.clone() });
        assert!(is_changed(&cfg, "chat.line-start"));
        assert_eq!(effective(&cfg, "chat.line-start").display(), "Ctrl+L");
        // assigning the default removes the entry
        assign(&mut map, "chat.line-start", Key::parse("Ctrl+A").unwrap());
        assert!(map.is_empty());
        assign(&mut map, "chat.undo", Key::parse("Ctrl+Z").unwrap());
        reset_all(&mut map);
        assert!(map.is_empty());
    }

    #[test]
    fn conflicts_are_reported_both_ways() {
        let mut map = Map::new();
        assign(&mut map, "chat.line-end", Key::parse("Ctrl+A").unwrap());
        let c = conflicts(&serde_json::json!({ "keybinds": map }));
        assert!(c.iter().any(|(a, b)| a == "chat.line-start" && b.contains(&"chat.line-end".to_string())));
        assert!(c.iter().any(|(a, b)| a == "chat.line-end" && b.contains(&"chat.line-start".to_string())));
    }

    #[test]
    fn logical_lines() {
        let mut b = at("abc\ndef\nghi", 5); // inside "def": a logical line, not the whole buffer
        b.apply(ChatOp::LineStart); assert_eq!(b.caret, 4);
        b.apply(ChatOp::LineEnd); assert_eq!(b.caret, 7);
        b.apply(ChatOp::BufferStart); assert_eq!(b.caret, 0);
        let mut b = at("abc\ndef", 1);
        b.apply(ChatOp::KillLineEnd); assert_eq!(b.text, "a\ndef"); assert_eq!(b.caret, 1); // stops at the newline
        let mut b = at("abc\ndef", 7);
        b.apply(ChatOp::KillLineStart); assert_eq!(b.text, "abc\n"); assert_eq!(b.caret, 4); // back to this line's start only
    }

    #[test]
    fn word_rules_follow_character_class() {
        // kanji / hiragana / katakana / alnum / symbol boundaries
        let s = "今日は良い天気ですABCカタカナ!!";
        let mut b = buf(s);
        let mut seen = Vec::new();
        for _ in 0..20 { b.apply(ChatOp::WordBack); seen.push(b.caret); if b.caret == 0 { break } }
        // the first step goes back over "!!" (symbols), then katakana, then alnum, ...
        assert_eq!(&s[seen[0]..], "!!");
        assert_eq!(&s[seen[1]..seen[0]], "カタカナ");
        assert_eq!(&s[seen[2]..seen[1]], "ABC");
        assert_eq!(&s[seen[3]..seen[2]], "です");
        assert!(seen.contains(&0));
        // forward from the start
        let mut b = at(s, 0);
        b.apply(ChatOp::WordForward); assert_eq!(&s[..b.caret], "今日");
        b.apply(ChatOp::WordForward); assert_eq!(&s[..b.caret], "今日は");
        b.apply(ChatOp::WordForward); assert_eq!(&s[..b.caret], "今日は良");
    }

    #[test]
    fn kill_word_back_and_forward() {
        let mut b = buf("git commit -m x");
        b.apply(ChatOp::KillWordBack);
        assert_eq!(b.text, "git commit -m ");
        assert_eq!(b.caret, b.text.len());
        let killed = at("hello, world", 13).apply(ChatOp::KillWordBack);
        assert_eq!(killed.as_deref(), Some("world"));
        let mut b = at("abc def", 4);
        assert_eq!(b.apply(ChatOp::KillWordForward).as_deref(), Some("def"));
        assert_eq!(b.text, "abc ");
    }

    #[test]
    fn delete_and_caret_moves() {
        let mut b = at("abc", 1);
        b.apply(ChatOp::CharForward); assert_eq!(b.caret, 2);
        b.apply(ChatOp::CharBack); assert_eq!(b.caret, 1);
        b.apply(ChatOp::DeleteChar); assert_eq!(b.text, "ac");
        b.apply(ChatOp::BufferEnd); assert_eq!(b.caret, 2);
        b.apply(ChatOp::BufferStart); assert_eq!(b.caret, 0);
        // Ctrl+D at the end does nothing (no EOF behaviour)
        let mut b = buf("x"); b.apply(ChatOp::DeleteChar); assert_eq!(b.text, "x");
    }

    #[test]
    fn insert_is_at_the_caret_and_backspace_too() {
        let mut b = at("ab", 1);
        b.insert_str("X"); assert_eq!(b.text, "aXb"); assert_eq!(b.caret, 2);
        b.backspace(); assert_eq!(b.text, "ab"); assert_eq!(b.caret, 1);
        b.push_char('日'); assert_eq!(b.text, "a日b"); assert_eq!(b.caret, 4); // 日 is 3 bytes
        assert_eq!(b.caret_utf16(), 2);
    }

    #[test]
    fn transforms() {
        let mut b = buf("hello world");
        b.apply(ChatOp::UpperWord); assert_eq!(b.text, "hello WORLD");
        b.apply(ChatOp::LowerWord); assert_eq!(b.text, "hello world");
        let mut b = at("one two", 0);
        b.apply(ChatOp::CapitalizeWord); assert_eq!(b.text, "One two"); assert_eq!(b.caret, 3);
        let mut b = buf("あい うえ");
        b.apply(ChatOp::UpperWord); assert_eq!(b.text, "あい うえ"); // no case: unchanged
    }

    #[test]
    fn transposes() {
        let mut b = buf("ab"); b.apply(ChatOp::TransposeChars); assert_eq!(b.text, "ba"); assert_eq!(b.caret, 2);
        let mut b = at("abc", 2); b.apply(ChatOp::TransposeChars); assert_eq!(b.text, "acb");
        let mut b = buf("one two"); b.apply(ChatOp::TransposeWords); assert_eq!(b.text, "two one");
    }

    #[test]
    fn undo_redo_steps() {
        let mut b = buf("abc");
        b.backspace(); assert_eq!(b.text, "ab");
        b.apply(ChatOp::KillWordBack); assert_eq!(b.text, "");
        assert!(b.undo()); assert_eq!(b.text, "ab");
        assert!(b.undo()); assert_eq!(b.text, "abc");
        assert!(!b.undo());
        assert!(b.redo()); assert_eq!(b.text, "ab");
        assert!(b.redo()); assert_eq!(b.text, "");
        // moving the caret is not an undo step
        let mut b = buf("abc"); b.apply(ChatOp::BufferStart); assert!(!b.undo());
    }

    // ---------------------------------------------------------- prod96

    fn hb(h: &[&str]) -> Buffer { let mut b = Buffer::default(); b.set_history(h.iter().map(|s| s.to_string()).collect()); b }

    #[test]
    fn history_walk_saves_and_restores_the_draft() {
        let mut b = hb(&["a", "bb", "ccc"]);
        b.set_text("draft".into()); b.caret = 2;
        assert!(b.hist_prev()); assert_eq!((b.text.as_str(), b.caret), ("ccc", 3));
        assert!(b.hist_prev()); assert_eq!((b.text.as_str(), b.caret), ("bb", 2));
        assert!(b.hist_first()); assert_eq!(b.text, "a");
        assert!(b.hist_next()); assert_eq!(b.text, "bb");
        assert!(b.hist_last()); assert_eq!((b.text.as_str(), b.caret), ("draft", 2), "Alt+> returns to the edited line and its caret");
        // typing ends the walk
        assert!(b.hist_prev()); b.push_char('!'); assert_eq!(b.hp, b.hist.len());
        assert!(!b.hist_next());
    }

    #[test]
    fn history_prefix_walks_by_the_line_it_started_from() {
        let mut b = hb(&["git status", "git stash", "npm test"]);
        b.set_text("git s".into());
        assert!(b.hist_prefix(true)); assert_eq!(b.text, "git stash");
        assert!(b.hist_prefix(true)); assert_eq!(b.text, "git status");
        assert!(!b.hist_prefix(true), "no older match: the line stays");
        assert!(b.hist_prefix(false)); assert_eq!(b.text, "git stash");
        assert!(b.hist_last()); assert_eq!(b.text, "git s");
    }

    #[test]
    fn incremental_search_finds_and_cancels() {
        let mut b = hb(&["alpha", "beta one", "beta two"]);
        b.set_text("typing".into()); b.caret = 2;
        b.hsearch(true);
        assert!(b.status().unwrap().contains("検索文字列を入力"));
        for c in "beta ".chars() { b.hsearch_char(c); }
        assert_eq!(b.text, "beta two", "backward search takes the newest prefix match");
        assert!(b.status().unwrap().contains("beta "));
        b.hsearch_accept();
        assert!(b.hs.is_none());
        // a second search cancels back to the line it started from
        b.hsearch(true); b.hsearch_char('a');
        assert_eq!(b.text, "alpha");
        assert!(b.hsearch_cancel());
        assert_eq!((b.text.as_str(), b.caret), ("beta two", 8));
        // an unmatched query leaves the line alone and says so
        b.hsearch(true); b.hsearch_char('z');
        assert!(b.status().unwrap().contains("一致なし"));
        assert!(b.cancel_all());
    }

    #[test]
    fn completion_uses_the_common_prefix_then_the_single_entry() {
        let cwd = std::env::current_dir().unwrap();
        let mut b = hb(&["git status", "git stash"]);
        b.set_text("git st".into());
        let c = b.complete(&cwd, false);
        assert_eq!(c.len(), 2);
        assert_eq!(b.text, "git sta", "common prefix stops where the candidates part");
        b.set_text("git stat".into());
        assert_eq!(b.complete(&cwd, false), vec!["git status".to_string()]);
        assert_eq!(b.text, "git status");
        assert_eq!(b.caret, b.text.len());
        // history-only ignores path-like input
        let mut h = hb(&["src/keys.rs notes"]);
        h.set_text("src/".into());
        assert_eq!(h.complete(&cwd, true), vec!["src/keys.rs notes".to_string()], "Alt+Ctrl+I does not look at the file system");
        // Alt+? shows the last candidates without moving the text
        b.set_text("git st".into());
        b.complete(&cwd, false); let t = b.text.clone();
        assert_eq!(b.preview(&cwd).len(), 2); assert_eq!(b.text, t); assert!(b.comp_open);
    }

    #[test]
    fn path_completion_reads_a_directory_and_ends_directories_with_a_separator() {
        let d = std::env::temp_dir().join(format!("hachiware-prod96-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("aaa.txt"), "x").unwrap(); std::fs::write(d.join("aab.txt"), "x").unwrap();
        let mut b = Buffer::default(); b.set_text("./aa".into());
        let c = b.complete(&d, false);
        assert_eq!(c, vec!["./aaa.txt".to_string(), "./aab.txt".to_string()]);
        assert_eq!(b.text, "./aa");
        b.set_text("./aab".into()); b.complete(&d, false);
        assert_eq!(b.text, "./aab.txt");
        b.set_text("./su".into()); b.complete(&d, false);
        assert_eq!(b.text, "./sub/");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn find_replace_moves_and_replaces_all() {
        let mut b = buf("one two one");
        assert!(b.find_open());
        for c in "one".chars() { b.find_char(c); }
        assert_eq!(b.find.as_ref().unwrap().matches.len(), 2);
        b.find_field(1); for c in "X".chars() { b.find_char(c); }
        assert_eq!(b.find_replace_all(), 2);
        assert_eq!(b.text, "X two X");
        // one replacement keeps the rest
        let mut b = buf("cat cat cat"); b.find_open(); for c in "cat".chars() { b.find_char(c); }
        b.find_field(1); b.find_char('d'); b.find_char('o'); b.find_char('g');
        assert!(b.find_replace_one()); assert_eq!(b.text, "dog cat cat");
        assert!(b.status().unwrap().contains("一致"));
        b.find_close(); assert!(b.find.is_none());
    }

    #[test]
    fn jump_moves_to_the_next_and_previous_character_only_when_found() {
        let mut b = at("abcabc", 1);
        b.jump_begin(false); assert!(b.jump_char('b')); assert_eq!(b.caret, 4);
        b.jump_begin(true); assert!(b.jump_char('b')); assert_eq!(b.caret, 1);
        b.jump_begin(false); assert!(!b.jump_char('z'), "not found: the caret does not move"); assert_eq!(b.caret, 1);
    }

    #[test]
    fn history_inputs_reads_sent_lines_only() {
        let lines = vec![
            r#"{"type":"system","subtype":"init"}"#.to_string(),
            r#"{"type":"hachiware_user","text":"first"}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#.to_string(),
            r#"{"type":"hachiware_user","text":"first"}"#.to_string(),
            r#"{"type":"hachiware_user","text":"second"}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"text","text":"old format"}]}}"#.to_string(),
        ];
        assert_eq!(history_inputs(&lines), vec!["first".to_string(), "second".to_string(), "old format".to_string()]);
    }

    #[test]
    fn every_action_id_has_a_key_and_all_defaults_resolve() {
        let cfg = Value::Null;
        for sp in SPECS { assert!(act_of(sp.id).is_some(), "{} has no action", sp.id); }
        for sp in SPECS { assert_eq!(key_action(&cfg, Key::parse(sp.default).unwrap()), act_of(sp.id), "{}", sp.id); }
        // 27 prod95 + the 17 keys the definition actually lists for prod96 (the prompt says 18, the table lists 17).
        assert_eq!(SPECS.len(), 44);
    }

    // ---------------------------------------------------------- prod97 (R4-R9)

    #[test]
    fn r4_cancel_all_clears_completion_and_jump_together() {
        let mut b = hb(&["git status", "git stash"]);
        b.set_text("git st".into());
        b.complete(std::path::Path::new("."), false);
        assert!(b.comp.is_some());
        b.jump_begin(false);
        assert!(b.cancel_all(), "something was running");
        assert!(b.comp.is_none() && !b.comp_open && b.jump.is_none());
        assert!(!b.cancel_all(), "nothing left to cancel");
    }

    #[test]
    fn r5_repeating_the_search_walks_through_the_matches() {
        let mut b = hb(&["alpha", "beta one", "beta two"]);
        b.hsearch(true);
        for c in "beta".chars() { b.hsearch_char(c); }
        assert_eq!(b.text, "beta two");
        assert!(b.hsearch_repeat(true)); assert_eq!(b.text, "beta one");
        assert!(!b.hsearch_repeat(true), "no older match"); assert_eq!(b.text, "beta one");
        assert!(b.hsearch_repeat(false)); assert_eq!(b.text, "beta two");
        // Ctrl+S first (forward) starts from the oldest match, then walks newer
        b.hsearch_cancel();
        b.hsearch(false);
        for c in "beta".chars() { b.hsearch_char(c); }
        assert_eq!(b.text, "beta one");
        assert!(b.hsearch_repeat(false)); assert_eq!(b.text, "beta two");
    }

    #[test]
    fn r6_edits_end_history_browsing_and_are_undoable() {
        let mut b = hb(&["git status", "git stash"]);
        b.set_text("draft".into());
        assert!(b.hist_prev()); assert_eq!(b.text, "git stash");
        b.apply(ChatOp::KillLineStart); // an edit, not a caret move
        assert_eq!(b.text, "");
        assert_eq!(b.hp, b.hist.len(), "the recalled line is no longer being browsed");
        assert!(!b.hist_next(), "the draft is gone with the walk");
        // Ctrl+Z after a recall returns to the line before it
        let mut b = hb(&["git status"]);
        b.set_text("draft".into());
        assert!(b.hist_prev());
        assert!(b.undo()); assert_eq!(b.text, "draft");
        // caret moves alone leave the walk intact
        let mut b = hb(&["git status", "git stash"]);
        assert!(b.hist_prev()); assert_eq!(b.text, "git stash");
        b.apply(ChatOp::LineStart); assert_eq!(b.hp, 1);
    }

    #[test]
    fn r7_path_completion_handles_dot_dot_dot_and_a_bare_drive() {
        let d = std::env::temp_dir().join(format!("hachiware-prod97-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("aaa.txt"), "x").unwrap();
        let c = path_candidates("..", &d.join("sub"));
        assert!(c.contains(&"../aaa.txt".to_string()), "{c:?}");
        assert!(c.contains(&"../sub/".to_string()), "{c:?}");
        let home = path_candidates("~", &d);
        assert!(home.iter().all(|s| s.starts_with("~/")), "{home:?}");
        let root = path_candidates("C:", &d);
        assert!(!root.is_empty() && root.iter().all(|s| s.starts_with("C:\\")), "{root:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn r7_path_like_token_with_no_file_match_falls_back_to_history() {
        let mut b = hb(&["メモ:abc の続き", "メモ:abd"]);
        b.set_text("メモ:ab".into());
        let c = b.complete(std::path::Path::new("."), false);
        assert_eq!(c.len(), 2, "the ':' no longer dead-ends before the history lookup: {c:?}");
        assert_eq!(b.text, "メモ:ab", "only the common prefix is inserted");
        b.set_text("メモ:abc".into());
        assert_eq!(b.complete(std::path::Path::new("."), false), vec!["メモ:abc の続き".to_string()]);
        assert_eq!(b.text, "メモ:abc の続き");
    }

    #[test]
    fn r8_history_inputs_accept_the_old_oreore_user_name() {
        let lines = vec![
            r#"{"type":"oreore_user","text":"古い名前"}"#.to_string(),
            r#"{"type":"hachiware_user","text":"新しい名前"}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"text","text":"もっと古い"}]}}"#.to_string(),
        ];
        assert_eq!(history_inputs(&lines), vec!["古い名前".to_string(), "新しい名前".to_string(), "もっと古い".to_string()]);
    }

    #[test]
    fn r9_replace_all_keeps_the_caret_on_a_boundary() {
        let mut b = buf("あああ");
        b.caret = 1; // inside the first character
        b.find_open(); b.find_char('あ'); b.find_field(1); b.find_char('い');
        assert_eq!(b.find_replace_all(), 3);
        assert_eq!(b.text, "いいい");
        assert!(b.text.is_char_boundary(b.caret), "caret={} is inside a character", b.caret);
    }

    #[test]
    fn r9_stale_matches_never_slice_out_of_range_or_off_a_boundary() {
        let mut b = buf("ああ");
        b.find_open(); b.find_char('あ');
        // a stale non-boundary / out-of-range offset (as if the text changed under the panel)
        b.find.as_mut().unwrap().matches = vec![1, 99];
        assert!(!b.find_replace_one());
        assert_eq!(b.text, "ああ");
        b.find.as_mut().unwrap().matches = vec![99];
        assert_eq!(b.find_replace_all(), 0, "nothing matched at the stale offsets");
        assert_eq!(b.text, "ああ");
        // a real edit while the panel is open refreshes the offsets before the next replace
        b.find.as_mut().unwrap().matches = vec![0];
        b.caret = b.text.len();
        b.insert_str("x");
        assert_eq!(b.find.as_ref().unwrap().matches, vec![0, 3], "matches follow the new text");
        assert!(b.find_replace_one());
        assert_eq!(b.text, "あx");
    }

    // ---------------------------------------------------------- prod97: Japanese (multibyte) paths

    #[test]
    fn japanese_history_search_and_prefix_walk() {
        let mut b = hb(&["今日の天気", "今日の予定", "明日の予定"]);
        b.set_text("下書き".into()); b.caret = 3;
        b.hsearch(true);
        for c in "今日".chars() { b.hsearch_char(c); }
        assert_eq!(b.text, "今日の予定", "the newest match is previewed");
        assert!(b.hsearch_repeat(true));
        assert_eq!(b.text, "今日の天気", "Ctrl+R again reaches the older match");
        b.hsearch_accept();
        assert_eq!(b.caret, b.text.len());
        // prefix walk from a Japanese line
        let mut b = hb(&["日本語 その1", "日本語 その2", "English"]);
        b.set_text("日本語".into());
        assert!(b.hist_prefix(true)); assert_eq!(b.text, "日本語 その2");
        assert!(b.hist_prefix(true)); assert_eq!(b.text, "日本語 その1");
        b.apply(ChatOp::KillWordBack);
        assert_eq!(b.hp, b.hist.len(), "editing a Japanese line ends the walk");
    }

    #[test]
    fn japanese_completion_and_jump() {
        let mut b = hb(&["あいうえお", "あいかきく"]);
        b.set_text("あい".into());
        assert_eq!(b.complete(std::path::Path::new("."), false).len(), 2);
        assert_eq!(b.text, "あい", "the common prefix stays at あい");
        let mut b = at("あいあいあい", 0);
        b.jump_begin(false);
        assert!(b.jump_char('い'));
        assert_eq!(b.caret, 3, "a multibyte character is 3 bytes");
        b.jump_begin(false);
        assert!(b.jump_char('い'));
        assert_eq!(b.caret, 9);
        b.jump_begin(true);
        assert!(b.jump_char('あ'));
        assert_eq!(b.caret, 6);
    }

    #[test]
    fn japanese_find_replace_moves_by_bytes_and_replaces_all() {
        let mut b = buf("りんごとみかんとりんご");
        b.find_open();
        for c in "りんご".chars() { b.find_char(c); }
        assert_eq!(b.find.as_ref().unwrap().matches, vec![0, 24]);
        b.find_field(1);
        for c in "もも".chars() { b.find_char(c); }
        assert_eq!(b.find_replace_all(), 2);
        assert_eq!(b.text, "ももとみかんともも");
        assert!(b.text.is_char_boundary(b.caret));
        // replacing one Japanese match keeps the following text intact
        let mut b = buf("赤い花と青い花");
        b.find_open(); for c in "花".chars() { b.find_char(c); }
        b.find_field(1); b.find_char('実');
        assert!(b.find_replace_one());
        assert_eq!(b.text, "赤い実と青い花");
        assert_eq!(b.caret, "赤い実".len());
        assert!(b.find_step(1));
        assert_eq!(b.caret, "赤い実と青い".len());
    }
}
