//! hachiware: native client (Win32 + Direct2D/DirectWrite). Talks to hachiware-host over the local pipe.
//! Base screen = chat (stream-json driven by the host); terminal panes (independent ConPTY + libghostty-vt) sit on the right.
//!   hachiware                      window mode (starts the host if it is not running)
//!   hachiware --png out.png [--sid N] [--w W --h H] [--expand]   offscreen: connect, replay, render one frame, exit
//!     --theme n | --hover min|max|close | --zoomed  picks the theme, a hovered caption button, the restore glyph (prod9 evidence shots)
#![windows_subsystem = "windows"] // prod28: a GUI-subsystem exe never gets a console window (started from a shortcut / task / Explorer); --png output still works through pipes and files
#![allow(non_snake_case, clippy::missing_safety_doc)]
use hachiware::agents::Agent;
use hachiware::anim::{self, Kind, Pose, Scene};
use hachiware::workers;
use hachiware::keys;
use hachiware::links;
use hachiware::proto::{self, b64dec, b64enc};
use hachiware::vt::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Registry::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::System::Memory::GlobalSize;
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ------------------------------------------------------------------ model
enum Blk {
    User(String), Asst(String),
    Tool { id: String, name: String, input: String, raw: String, result: Option<String>, open: bool }, // input = one-line summary (folded row); raw = pretty JSON (shown only when opened)
    Perm { rid: String, tool: String, input: String, answered: Option<bool>, rule: Option<String>, always: bool },
    Info(String, bool),
}
#[derive(Default)]
struct Sess { id: u32, name: String, cwd: String, branch: String, state: String, pending: u64, perm_mode: String, model: String, effort: String, run_model: String, run_effort: String, run_perm: String, run_cwd: String, note: String, blocks: Vec<Blk>, partial: String, terms: Vec<u32>, scroll: f32, send_gen: u64, resumable: bool, forkable: bool, queue: Vec<String>, unread: u64, last_note: String, ports: Vec<u64>, dev_urls: Vec<String>, done_at: u64, turns: u64, started: u64, agent: String, ed: keys::Buffer }
/// 3.17: one finished command (text from the host, which cut it by OSC 133). `view` = the block shown in place of the live screen (None = live).
struct BlockUi { n: u32, cmd: String, output: String, exit: Option<i64>, ms: u64 }
struct TermUi { sid: u32, term: Term, blocks: Vec<BlockUi>, view: Option<usize> }
/// 3.17 prompt jump: dir -1 = the previous block (from live: the newest), +1 = the next one (past the last: back to live).
fn block_step(t: &mut TermUi, dir: i32) {
    let n = t.blocks.len();
    t.view = match (t.view, dir) { (None, d) if d < 0 && n > 0 => Some(n - 1), (Some(i), d) if d < 0 => Some(i.saturating_sub(1)), (Some(i), d) if d > 0 => if i + 1 < n { Some(i + 1) } else { None }, (v, _) => v };
}
#[derive(Clone, Copy, PartialEq)] enum Focus { Chat, Term(u32) }
struct Model { sessions: BTreeMap<u32, Sess>, terms: BTreeMap<u32, TermUi>, cur: Option<u32>, focus: Focus, replayed: bool, connected: bool, dirty: bool, expand_all: bool, default_cwd: String, new_mode: String, notice: String, copied: String, ask_fetch: bool, usage: Value, summaries: BTreeMap<u32, String>, hover_sid: Option<u32>, arch: Option<Arch>, arch_items: Vec<Value>, arch_open: bool, fonts: Vec<String>, fontpick: Option<(bool, usize)>, optpick: Option<usize>, opt_top: usize, // prod32: installed families; the open picker = (mono?, first row shown)
    // prod39: every archived record (raw; masked where drawn) and whether the session pane shows the archive list
   
    side_scroll: f32, // prod25 R3: how far the session list is scrolled (px, 0 = top)
    // prod19: scene preset, the mascot's tail spring + last finish (stretch), the status panel, the hover tooltip, the last user input (for the sleep pose)
    scene: Scene, tail: anim::Spring, stretch_at: u64, panel: bool, tip: Option<(String, f32, f32)>, last_input: u64, pose_force: Option<Pose>, outline_open: bool, tail_t: u64,
    // prod20: the settings screen (None = closed; Some = open, with the text field being edited), the model/effort menu (session id), the host's config as last read
    set: Option<SetUi>, menu: Option<u32>, menu_perm: bool, menu_eff: bool, card_menu: Option<u32>, agent_menu: bool, np: NewPick, dragging: bool, over_div: bool, cfg: Value, board: bool, board_drawer: bool, board_scroll: f32, board_pin: bool,
    lvl: [f32; 5], // prod77: the last five input levels (0..1, newest last) drawn left of the mic button while listening
    mic: Mic, // prod60: the chat box's voice input (idle / listening / converting / fetching the model)
    keypick: Option<usize>, key_rec: bool, key_top: usize, // prod95: the keybinding list (selected row, recording the next key, first row shown)
    ui_zoom: usize, // prod71: the zoom percent of the WHOLE screen (settings row 9 + Ctrl+wheel). Saved in config.json; only ZOOM_STEPS values pass, so the dot-art grain stays a fixed fraction of a logical px
    ime_burst: usize, ime_single: bool, // prod99: chars still to come from an IME commit of 2+ characters (they never open a list) / the last commit was ONE character (a key the IME handled itself: counts as typed)
    eat_char: Option<char>, // prod97
    md_copy: Option<(u32, usize, usize)>, // prod116: the code-block copy button last pressed (sid, block key, fence index), so it can say コピー済
    set_top: usize, tpl: Option<TplUi>, pairp: Option<PairUi>, // prod139: first settings row shown (the rows scroll), the template editor and the phone-pairing panel (side panels like the keybinding list)
    sel: Option<Sel>, tsel: Option<TSel>, tsel_text: String, copy_held: bool, wheel: (u32, f32) } // prod105: the mouse selection in the chat text: the WM_CHAR the KEYDOWN just consumed (Tab, Enter, Backspace, Ctrl+], ...), dropped once when it arrives
// menu_perm: the open menu is the permission menu (else model / effort)
#[derive(Default)] struct SetUi { edit: Option<usize>, buf: String }
/// prod139: the template editor. sel = index into `tpl_list`, top = first list row shown, arm = 削除 was pressed once (the second press deletes)
#[derive(Default, Clone)] struct TplUi { sel: usize, top: usize, arm: bool }
/// prod139: the pairing panel. url = the one-time pairing address the host made (drawn as a QR, never as text), at = when (ms)
#[derive(Default, Clone)] struct PairUi { url: String, at: u64 }
const PAIR_TTL_MS: u64 = 120_000; // remote::PAIR_TTL

/// 3.4: the archive screen. `items` come from the host's `archive` search and are masked (3.16) on arrival;
/// `sel` = the opened record, `top` = the first row shown (the wheel / PageUp-Down move it), `err` = why the list is empty when the host is away.
#[derive(Default)] struct Arch { q: String, items: Vec<Value>, cur: usize, sel: Option<usize>, top: usize, err: Option<String>, gen: u64, loading: bool, dscroll: f32 }
static ARCH_GEN: Mutex<u64> = Mutex::new(0);
impl Arch {
    /// prod16fix: `items` keep the host's RAW values (links/cwd drive Open / ArchNew); only what is DRAWN goes through the mask (field / show_link).
    fn set_result(&mut self, r: Option<&Value>) {
        match r { Some(r) => { self.items = r["items"].as_array().cloned().unwrap_or_default(); self.err = None; }
            None => { self.items = Vec::new(); self.err = Some("ホストに接続できません".to_string()); } } // 3.13: say what failed instead of passing an empty list off as "no records"
        self.loading = false; self.cur = self.cur.min(self.items.len().saturating_sub(1)); self.sel = None; self.top = 0;
    }
    /// offscreen drivers only (--archive): the window never waits on the pipe.
    fn load(&mut self) { let r = req(json!({"cmd":"archive","q":self.q,"limit":ARCH_LIMIT})); self.set_result(r.as_ref()); }
    /// window path: queue the search on the background worker; the answer returns as an "archive" event carrying this generation,
    /// and apply() drops any answer older than the newest request. Old rows stay on screen meanwhile.
    fn request(&mut self) {
        let g = { let mut g = ARCH_GEN.lock().unwrap(); *g += 1; *g }; self.gen = g; self.loading = true;
        req_bg(json!({"cmd":"archive","q":self.q,"limit":ARCH_LIMIT,"gen":g}));
    }
    fn field(&self, i: usize, k: &str) -> String { self.items.get(i).map(|r| jstr(&r[k])).filter(|t| t != "null").map(|t| hachiware::mask::mask(&t)).unwrap_or_default() } // 3.16: the view masks
}
/// row pitch of the archive list and the first row's y (shared by the drawing and by the scroll limits, so a scroll never shows an empty band)
const ARCH_ROW: f32 = 54.0;
const ARCH_LIMIT: usize = 0; // prod39: 0 = no cap, so the archive screen and the session pane show every saved record
const ARCH_LIST_TOP: f32 = BAR_H + 110.0;
/// prod39: the archive list inside the session pane. Its header (box icon, count, search) and one row per record.
const ARCH_SIDE_ROW: f32 = 34.0;
const ARCH_SIDE_HEAD: f32 = 30.0;
fn arch_side_h(m: &Model) -> f32 { if m.arch_open { ARCH_SIDE_HEAD + ARCH_SIDE_ROW * m.arch_items.len() as f32 } else { 0.0 } } // exactly what is drawn below the sessions: a scroll never shows an empty band (same rule as ARCH_ROW)
fn side_content_h(m: &Model) -> f32 { ROW_H * m.sessions.len() as f32 + arch_side_h(m) }
fn arch_rows_fit(h: f32) -> usize { (((h - 8.0 - ARCH_LIST_TOP) / ARCH_ROW).floor() as usize).max(1) }
/// move the shown window only as far as needed: inside the list, and so the highlighted record stays visible
/// after the window grew, `top` may now leave an empty band below the last row: pull it back (WM_SIZE)
fn arch_clamp(a: &mut Arch, h: f32) { a.top = a.top.min(a.items.len().saturating_sub(arch_rows_fit(h))); }
fn arch_follow(a: &mut Arch, h: f32) { let n = arch_rows_fit(h); a.top = a.top.min(a.items.len().saturating_sub(n));
    if a.cur < a.top { a.top = a.cur } else if a.cur >= a.top + n { a.top = a.cur.saturating_sub(n - 1) } }
/// one wheel notch over the archive screen moves three rows; the highlight is left where it is (↑↓ follow it instead)
/// prod25 R3: the session list's viewport. Returns (bottom y of the list area, largest scroll). The usage block keeps its own place under the list, so a long list scrolls instead of pushing it out.
/// prod39: the archive section is part of that same column, so it scrolls with the sessions (no second scrollbar).
fn side_geom(m: &Model, h: f32) -> (f32, f32) {
    let vb = h - SIDE_BOTTOM; let top = BAR_H + 36.0;
    (vb, (side_content_h(m) - (vb - top)).max(0.0))
}
/// rows of the font picker that fit (shared by the drawing and the wheel limit)
impl Model { fn picking(&self) -> bool { self.fontpick.is_some() || self.optpick.is_some() || self.keypick.is_some() || self.tpl.is_some() || self.pairp.is_some() } } // prod68 / prod95: a font list, an option list or the keybinding list is open
/// prod69: the settings panel and its choice list sit side by side. (settings x0, settings width, list x0, list width); alone, the list is centred
/// prod70: the local LLM URL row is shown only while the summary source is local, directly under that source row
fn settings_rows(m: &Model) -> Vec<usize> {
    // prod139: grouped - how it looks (0 2 9 29 6 7 8, 17 = キー割り当て), new sessions (4 1 18 21 19 20), titles/summaries (5, then the local URL + model or the Claude command), voice (10), phone link (22 11 23), 子ワーカー (12..16), usage anchors (26 27). Ids never change (tests and the opt lists key on them).
    let mut v = vec![0usize, 2, 9, 29, 6, 7, 8, 17, 4, 1, 18, 21, 19, 20, 5];
    if m.cfg["summary_source"].as_str() == Some("local") { v.extend_from_slice(&[3, 24]); } else { v.push(25); }
    v.extend_from_slice(&[10, 22, 28, 11, 23]);
    // prod138: 子ワーカー - which CLIs this PC has (row 12), the model of each defined CLI (13 OpenCode / 14 Codex / 15 Antigravity; default = the CLI's own setting), the user's routing text (16)
    v.push(12); for (i, a) in WORKER_CLIS.iter().enumerate() { if workers::is_enabled(&m.cfg, *a) { v.push(13 + i); } } v.push(16);
    v.extend_from_slice(&[26, 27]);
    v
}
const WORKER_CLIS: [Agent; 3] = [Agent::OpenCode, Agent::Codex, Agent::Antigravity];
/// prod138: the detection lamp of one CLI - "確認中" until the host's background look is done; never changes what is defined
fn detect_lamp(cfg: &Value, a: Agent) -> &'static str {
    if cfg["_detect"]["done"] != true { return "確認中…"; }
    if cfg["_detect"]["agents"][a.name()]["found"] == true { "見つかりました" } else { "見つかりません ⚠" }
}
/// prod139: every template as (template, editable): the ones stored in config.json first, then the host's built-ins (read-only; 複製 makes an editable copy)
fn tpl_list(c: &Value) -> Vec<(Value, bool)> {
    c["templates"].as_array().into_iter().flatten().map(|t| (t.clone(), true)).chain(c["_builtins"].as_array().into_iter().flatten().map(|t| (t.clone(), false))).collect()
}
fn tpl_stored(c: &Value) -> usize { c["templates"].as_array().map_or(0, |a| a.len()) }
fn tpl_default_name(c: &Value) -> String { c["default_template"].as_str().map(String::from).or_else(|| c["templates"][0]["name"].as_str().map(String::from)).unwrap_or_default() }
fn tpl_agent(t: &Value) -> Agent { t["agent"].as_str().and_then(Agent::from_name).unwrap_or(Agent::Claude) }
fn tpl_args(t: &Value) -> Vec<String> { t["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect() }
const TPL_PERMS: [(&str, &str); 5] = [("継承", ""), ("確認", "default"), ("編集自動", "acceptEdits"), ("全部自動", "bypassPermissions"), ("計画", "plan")];
fn remote_value(c: &Value) -> String {
    let r = &c["_remote"];
    if c["remote"]["enabled"] != true { return "オフ（スマホからは接続できません）".into(); }
    if r["running"] == true { return format!("オン（動作中 {}。Tailscale 内のみ）", r["addr"].as_str().unwrap_or("")); }
    match r["error"].as_str().filter(|e| !e.is_empty()) { Some(e) => format!("オン ⚠ 起動できません: {e}"), None => "オン（起動中…）".into() }
}
fn keys_value(c: &Value) -> String {
    let n = keys::SPECS.iter().filter(|s| keys::is_changed(c, s.id)).count(); let d = keys::conflicts(c).len();
    format!("{}{}", if n == 0 { "すべて既定".to_string() } else { format!("{n} 件を変更中") }, if d > 0 { format!("／⚠ 同じキーが重複 {d} 件") } else { String::new() })
}
fn opt_text(v: &str, empty: &str) -> String { if v.is_empty() { empty.to_string() } else { v.to_string() } }
fn model_value(cfg: &Value, a: Agent) -> String { let m = workers::model_for(cfg, a); if m.is_empty() { "そのCLIの設定に従う（既定）".to_string() } else { m } }
fn workers_value(cfg: &Value) -> String { workers::enabled(cfg).iter().map(|a| if cfg["_detect"]["done"] == true && cfg["_detect"]["agents"][a.name()]["found"] != true { format!("{} ⚠", workers::label(*a)) } else { workers::label(*a).to_string() }).collect::<Vec<_>>().join("、") }
fn settings_h(n: usize) -> f32 { 62.0 + 46.0 * n as f32 + 40.0 } // the pitch stays 46 whenever it fits - every regression that measures rows keeps seeing this exact geometry
/// prod71: zooming shrinks the LOGICAL height (h here is window-height / zoom). If the panel would not fit, tighten the row
/// pitch only as far as needed and never below a clickable 26pt, so no item is crushed; when the default panel fits nothing moves.
fn settings_rh(h: f32, n: usize) -> f32 {
    if settings_h(n) <= h - (BAR_H + 56.0) - 4.0 { 46.0 } else { ((h - (BAR_H + 56.0) - 4.0 - 62.0 - 40.0) / n as f32).clamp(26.0, 46.0) } }
/// prod139: how many settings rows are drawn at once. All of them while the panel fits the window at the normal pitch; otherwise as many as fit (at least 5) and the wheel scrolls the rest.
fn settings_vis(m: &Model, h: f32) -> usize {
    let n = settings_rows(m).len(); let avail = h - (BAR_H + 56.0) - 4.0;
    if settings_h(n) <= avail { n } else { (((avail - 62.0 - 40.0) / 46.0).floor().max(0.0) as usize).clamp(5, n) }
}
fn settings_panel_h(m: &Model, h: f32) -> f32 { let n = if m.set.is_some() { settings_vis(m, h) } else { 10 }; 62.0 + settings_rh(h, n) * n as f32 + 40.0 } // the choice list is drawn exactly as tall as the settings panel (prod69 rule), tightened or not
fn side_w(m: &Model) -> f32 { if m.tpl.is_some() || m.pairp.is_some() { 460.0 } else { 320.0 } } // prod139: the editors want a wider list than a choice list
fn pick_layout(w: f32, picking: bool, with_set: bool, sw: f32) -> (f32, f32, f32, f32) {
    let avail = w - SIDEBAR_W - 32.0; let (gap, mut pkw) = (12.0f32, sw);
    if !picking { let pw = 540.0f32.min(avail); return (SIDEBAR_W + (w - SIDEBAR_W - pw) / 2.0, pw, 0.0, 0.0); }
    if !with_set { let pk = pkw.min(avail); let x = SIDEBAR_W + (w - SIDEBAR_W - pk) / 2.0; return (0.0, 0.0, x, pk); }
    let mut pw = 540.0f32; if pw + gap + pkw > avail { pw = (avail - gap - pkw).max(340.0); } if pw + gap + pkw > avail { pkw = (avail - gap - pw).max(180.0); } // prod71: a zoomed window is logically small - both panels give way (never past the sidebar or the right edge)
    let x0 = (SIDEBAR_W + (w - SIDEBAR_W - (pw + gap + pkw)) / 2.0).max(SIDEBAR_W + 8.0); (x0, pw, x0 + pw + gap, pkw)
}
fn fontpick_rows(ph: f32) -> usize { ((ph - 52.0 - 12.0) / 28.0).floor() as usize } // the list is as tall as the settings panel
/// prod95: the keybinding list keeps a 46px header (title / 閉じる) and a 70px foot (既定に戻す / hint); the rest scrolls.
fn keypick_rows(ph: f32) -> usize { (((ph - 46.0 - 70.0) / 26.0).floor() as usize).max(1) }
fn keypick_max(ph: f32) -> usize { keys::SPECS.len().saturating_sub(keypick_rows(ph)) }
fn arch_wheel(a: &mut Arch, notches: f32, h: f32) { let max = a.items.len().saturating_sub(arch_rows_fit(h));
    a.top = ((a.top as i64 + (notches * 3.0).round() as i64).clamp(0, max as i64)) as usize }
impl Model {
    fn new() -> Model { Model { sessions: BTreeMap::new(), terms: BTreeMap::new(), cur: None, focus: Focus::Chat, replayed: false, connected: false, dirty: true, expand_all: false, default_cwd: String::new(), new_mode: String::new(), notice: String::new(), copied: String::new(), ask_fetch: false, usage: Value::Null, summaries: BTreeMap::new(), hover_sid: None, arch: None, arch_items: Vec::new(), arch_open: false, fonts: Vec::new(), fontpick: None, optpick: None, opt_top: 0, side_scroll: 0.0, scene: Scene::Normal, tail: Default::default(), stretch_at: 0, panel: false, tip: None, last_input: now_ms(), pose_force: None, outline_open: false, tail_t: now_ms(), set: None, menu: None, menu_perm: false, menu_eff: false, card_menu: None, agent_menu: false, np: NewPick::default(), dragging: false, over_div: false, cfg: Value::Null, board: false, board_drawer: false, board_scroll: 0.0, board_pin: false, ui_zoom: 100, lvl: [0.0; 5], mic: Mic::Idle, keypick: None, key_rec: false, key_top: 0, ime_burst: 0, ime_single: false, eat_char: None, md_copy: None, set_top: 0, tpl: None, pairp: None, sel: None, tsel: None, tsel_text: String::new(), copy_held: false, wheel: (0, 0.0) } }
    /// prod71: the paint-time scale of the WHOLE UI. All drawing stays in LOGICAL points; only the render target's
    /// transform scales, so chat / terminal / sidebar / cat / gauges grow together and a 100% frame is bit-identical.
    fn z(&self) -> f32 { self.ui_zoom as f32 / 100.0 }
}
/// prod71: the zoom ladder - fixed steps only, so the dot-art grain keeps the same fraction of a logical px at every step.
/// The settings list, Ctrl+wheel, the offscreen drivers and the host's config_set all speak exactly these numbers.
const ZOOM_STEPS: [usize; 6] = [80, 90, 100, 110, 125, 150];
fn zoom_from_cfg(v: &Value) -> usize { let want = v["ui_zoom"].as_u64().unwrap_or(100); *ZOOM_STEPS.iter().find(|z| **z as u64 == want).unwrap_or(&100) } // prod71: a saved value must be one of the steps, else 100%
/// Ctrl+wheel: one notch moves exactly one step, clamped at both ends (pure; --zoom-wheel runs this same fn)
fn zoom_step(cur: usize, dir: i32) -> usize {
    let i = ZOOM_STEPS.iter().position(|z| *z == cur).unwrap_or(2) as i32;
    ZOOM_STEPS[(i + dir).clamp(0, (ZOOM_STEPS.len() - 1) as i32) as usize]
}
/// the render-target transform for scale s; only ever set when s != 1.0 (at 100% nothing is touched, so output is byte-identical)
fn zoom_mtx(s: f32) -> windows_numerics::Matrix3x2 { windows_numerics::Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: 0.0, M32: 0.0 } }
fn i_prev_tool(b: &[Blk], i: usize) -> bool { i > 0 && matches!(b[i - 1], Blk::Tool { .. }) }
fn jstr_or(v: &Value) -> String { v.as_str().unwrap_or("").to_string() } // prod139: a missing key is an empty text box, not the word "null"
fn jstr(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| v.to_string()) }
fn tool_text(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), Value::Array(a) => a.iter().filter_map(|x| x["text"].as_str()).collect::<Vec<_>>().join("\n"), o => o.to_string() }
}
/// Claude Code's own persistent-rule suggestion (type addRules) -> "Bash(touch x)". None when the request carries none (no "always" button then).
fn perm_rule(sugg: &Value) -> Option<String> {
    let r = sugg.as_array()?.iter().find(|x| x["type"] == "addRules")?["rules"].as_array()?.first()?.clone();
    let tool = r["toolName"].as_str()?; Some(match r["ruleContent"].as_str() { Some(c) => format!("{tool}({c})"), None => tool.to_string() })
}
fn mono_mark(label: &str) -> (&'static str, i32) { match label { "実行中" => ("● ", 1), "入力待ち" => ("◇ ", 2), "承認待ち" => ("◆ ", 2), "完了" => ("○ ", 0), "エラー" => ("▲ ", 3), _ => ("", 0) } }
/// 3.10 one-line meta: branch, folder, listening ports (only when something listens)
fn sidebar_meta(s: &Sess) -> String {
    let ports = if s.ports.is_empty() { String::new() } else { format!("  {}", s.ports.iter().take(3).map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ")) };
    format!("⎇ {}  {}{}", if s.branch.is_empty() { "-" } else { &s.branch }, short_path(&s.cwd, if ports.is_empty() { 30 } else { 20 }), ports)
}
/// 3.9: the session whose newest unseen notification is the latest
/// prod52: the ONE hover box of a session card: the conversation summary (when there is one), then the branch and listening ports, then the context lines
/// (no working folder, no usage - those are gone from the hover). Display only: the box never takes a click.
fn card_hover_text(m: &Model, s: &Sess) -> String {
    let mut info: Vec<String> = Vec::new();
    if !s.branch.is_empty() { info.push(format!("⎇ {}", s.branch)); }
    if !s.ports.is_empty() { info.push(s.ports.iter().take(6).map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ")); }
    let rows = panel_rows(m, s); info.extend(rows.into_iter().skip(1)); // [0] is the name (already on the card)
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = m.summaries.get(&s.id).filter(|t| !t.is_empty()) { parts.push(t.clone()); }
    // prod134: the card carries no state word; the hover does (and the note the card used to show)
    parts.push(match (s.state.as_str(), s.pending > 0) { ("running", _) => "実行中", (_, true) => "判断待ち", ("done", _) => "完了", _ => "入力待ち" }.to_string());
    if !s.last_note.is_empty() { parts.push(s.last_note.clone()); }
    if !info.is_empty() { parts.push(info.join("
")); }
    parts.join("

")
}
fn latest_unread(m: &Model) -> Option<u32> { m.sessions.values().filter(|s| s.unread > 0).max_by_key(|s| s.unread).map(|s| s.id) }
/// prod33: the token the host wrote for the local UI (lets 全部自動 through; ctl never sends it)
fn ui_token() -> String { std::fs::read_to_string(proto::data_dir().join("ui_token")).unwrap_or_default().trim().to_string() }
fn perm_label(m: &str) -> &str { match m { "default" => "毎回確認", "acceptEdits" => "編集は自動", "bypassPermissions" => "全部自動 ⚠", o => o } }
/// permission mode a new session would get (default template -> config default), for the sidebar footer
fn new_mode_label(c: &Value) -> String {
    let tname = c["default_template"].as_str().or_else(|| c["templates"][0]["name"].as_str()).unwrap_or("-");
    let t = c["templates"].as_array().and_then(|a| a.iter().find(|t| t["name"] == tname));
    let mode = t.and_then(|t| t["permission_mode"].as_str()).or_else(|| c["default_permission_mode"].as_str()).unwrap_or("default");
    format!("{}  ({tname})", perm_label(mode))
}
fn input_summary(v: &Value) -> String {
    for k in ["command", "file_path", "path", "pattern", "url", "query", "description", "prompt", "skill", "subject", "text"] { if let Some(s) = v[k].as_str() { return s.to_string(); } }
    // prod32: never let a raw JSON object reach the folded row - first string field, else the key names
    if let Some(o) = v.as_object() { if let Some(s) = o.values().find_map(|x| x.as_str()) { return s.to_string(); } return o.keys().cloned().collect::<Vec<_>>().join(", "); }
    jstr(v)
}
fn pretty_input(v: &Value) -> String { serde_json::to_string_pretty(v).unwrap_or_default().chars().take(1500).collect() }
fn chat_event(m: &mut Model, sid: u32, v: &Value) {
    let expand = m.expand_all;
    let Some(s) = m.sessions.get_mut(&sid) else { return };
    match v["type"].as_str().unwrap_or("") {
        "hachiware_user" | "oreore_user" => { s.partial.clear(); s.scroll = 0.0; s.blocks.push(Blk::User(jstr(&v["text"]))); }
        "stream_event" => if v["event"]["delta"]["type"] == "text_delta" { s.partial.push_str(v["event"]["delta"]["text"].as_str().unwrap_or("")); },
        "assistant" => {
            s.partial.clear();
            for c in v["message"]["content"].as_array().into_iter().flatten() {
                match c["type"].as_str() {
                    Some("text") => { let t = hachiware::orch::strip(&jstr(&c["text"])); if !t.is_empty() || c["text"].as_str().is_some_and(|x| x.is_empty()) { s.blocks.push(Blk::Asst(t)); } } // prod120: a block-only answer leaves no empty bubble
                    Some("tool_use") => s.blocks.push(Blk::Tool { id: jstr(&c["id"]), name: jstr(&c["name"]), input: hachiware::mask::mask(input_summary(&c["input"]).lines().next().unwrap_or("")), raw: hachiware::mask::mask(&pretty_input(&c["input"])), // 3.16: the opened detail shows the whole input, so it is masked like the rest of the view
                     result: None, open: expand }),
                    _ => {}
                }
            }
            if v["error"].is_string() { s.blocks.push(Blk::Info(format!("エラー: {}", jstr(&v["error"])), true)); }
        }
        "user" => for c in v["message"]["content"].as_array().into_iter().flatten() {
            if c["type"] == "tool_result" {
                let id = jstr(&c["tool_use_id"]);
                for b in s.blocks.iter_mut() { if let Blk::Tool { id: tid, result, .. } = b { if *tid == id { *result = Some(tool_text(&c["content"])); } } }
            }
        },
        "control_request" if v["request"]["subtype"] == "can_use_tool" =>
            s.blocks.push(Blk::Perm { rid: jstr(&v["request_id"]), tool: jstr(&v["request"]["tool_name"]), input: input_summary(&v["request"]["input"]), answered: None, rule: perm_rule(&v["request"]["permission_suggestions"]), always: false }),
        "hachiware_orch" => s.blocks.push(Blk::Info(jstr(&v["text"]), false)), // prod120: one short line per delegation step
        "hachiware_answer" | "oreore_answer" => { let rid = jstr(&v["request_id"]); for b in s.blocks.iter_mut() { if let Blk::Perm { rid: r, answered, always, .. } = b { if *r == rid { *answered = Some(v["allow"].as_bool().unwrap_or(false)); *always = v["always"].as_bool().unwrap_or(false); } } } }
        "result" => {
            s.partial.clear();
            if v["is_error"] == true { s.blocks.push(Blk::Info(format!("エラー: {}", jstr(&v["result"])), true)); }
            else { s.blocks.push(Blk::Info(format!("{} ms", v["duration_ms"]), false)); }
        }
        _ => {}
    }
}
/// remove a terminal pane from the UI model (the × button and term_closed both use this). prod8b: the id also leaves
/// that session's term list - the host pushes the corrected list anyway, but the local books must not keep an entry
/// the screen no longer shows. prod8c: scrub EVERY session's list, not only the pane's own - a term_closed can arrive
/// for an id m.terms never had (its term_open did not land first, or it was dropped twice), and then the old code
/// skipped the bookkeeping entirely. Nothing is drawn from s.terms, so this stays pure bookkeeping honesty.
fn drop_pane(m: &mut Model, tid: u32) {
    m.terms.remove(&tid);
    for s in m.sessions.values_mut() { s.terms.retain(|x| *x != tid); }
    if m.focus == Focus::Term(tid) { m.focus = Focus::Chat; }
}
fn apply(m: &mut Model, ev: &Value) {
    m.dirty = true;
    match ev["ev"].as_str().unwrap_or("") {
        "reset" => { let (e, d, nm, nt) = (m.expand_all, m.default_cwd.clone(), m.new_mode.clone(), m.notice.clone()); *m = Model::new(); m.expand_all = e; m.default_cwd = d; m.new_mode = nm; m.notice = nt; m.connected = true; }
        "disconnected" => { m.connected = false; }
        // a background request came back (see req_bg): select = a new session was created, notice = what failed
        "select" => { if let Some(sid) = ev["sid"].as_u64() { m.cur = Some(sid as u32); m.focus = Focus::Chat; } }
        "archive" if ev["gen"].as_u64() == Some(0) => { m.arch_items = ev["items"].as_array().cloned().unwrap_or_default(); } // prod39: the session pane's list keeps every record (no take(12))
        "archive" => { if let Some(a) = m.arch.as_mut() { if ev["gen"].as_u64() == Some(a.gen) { a.set_result(if ev["ok"] == true { Some(ev) } else { None }); } } } // stale answers (older gen) are dropped
        "config" => { if ev["cfg"].is_object() { m.default_cwd = jstr(&ev["cfg"]["default_cwd"]); m.new_mode = new_mode_label(&ev["cfg"]); m.cfg = ev["cfg"].clone(); m.ui_zoom = zoom_from_cfg(&ev["cfg"]); } } // prod20 + prod71: a settings change was saved; show what the host really holds, including the zoom step
        "pair" => { if let Some(p) = m.pairp.as_mut() { p.url = jstr_or(&ev["url"]); p.at = now_ms(); } } // prod139: the host made a one-time pairing address
        "notice" => { m.notice = jstr(&ev["text"]); }
        // prod60: the recognizer's answer (or why there is none). The text goes into THE SESSION THE RECORDING STARTED IN, appended, never sent.
        "voice" => { m.mic = Mic::Idle; let (t, e) = (jstr(&ev["text"]), jstr(&ev["err"]));
            if !e.is_empty() && e != "null" { m.notice = e; } else if t.is_empty() || t == "null" { m.notice = "音声が聞き取れませんでした".into(); }
            else if let Some(s) = ev["sid"].as_u64().and_then(|i| m.sessions.get_mut(&(i as u32))) { s.ed.insert_str(&t); } }
        "voice_fetched" => { m.mic = Mic::Idle; let e = jstr(&ev["err"]); m.notice = if e.is_empty() || e == "null" { "音声入力の準備ができました。マイクを押して話してください".into() } else { e }; }
        "voice_cap" => { if ev["gen"].as_u64() == Some(MIC_GEN.load(std::sync::atomic::Ordering::Relaxed)) { mic_stop(m); } } // the recording reached its length cap
        "summary" => { if let (Some(sid), Some(t)) = (ev["sid"].as_u64(), ev["text"].as_str()) { m.summaries.insert(sid as u32, t.to_string()); } } // 3.14: the local model's answer for a hovered session
        "usage" => { m.usage = ev.clone(); } // 3.8: the host aggregates (usage.rs); the UI only shows
        // a failed send puts its text back into that session's box (see keep_draft). prod8c generations: every send is
        // numbered (send_chat), and only the reply carrying THE NEWEST number may refill - resending right after a
        // failure bumps it, so an old draft stays away once a newer send owns the box. sid and gen are both REQUIRED
        // (keep_draft always attaches them): without either, nothing happens. Empty box only: anything typed since wins.
        "restore_draft" => { if let (Some(sid), Some(gen)) = (ev["sid"].as_u64(), ev["gen"].as_u64()) { if let Some(s) = m.sessions.get_mut(&(sid as u32)) { if s.send_gen == gen && s.ed.is_empty() { s.ed.set_text(jstr(&ev["text"])); } } } }
        "session" => {
            let id = ev["id"].as_u64().unwrap_or(0) as u32;
            let s = m.sessions.entry(id).or_default();
            let was_running = s.state == "running";
            s.id = id; s.name = jstr(&ev["name"]); s.cwd = jstr(&ev["cwd"]); s.branch = jstr(&ev["branch"]); s.state = jstr(&ev["state"]);
            s.pending = ev["pending"].as_u64().unwrap_or(0); s.perm_mode = jstr(&ev["perm_mode"]); s.agent = jstr(&ev["agent"]); s.model = jstr(&ev["model"]); s.effort = jstr(&ev["effort"]); s.run_model = jstr(&ev["run_model"]); s.run_effort = jstr(&ev["run_effort"]); s.run_perm = jstr(&ev["run_perm"]); s.run_cwd = jstr(&ev["run_cwd"]); s.note = jstr(&ev["note"]); s.resumable = ev["resumable"].as_bool().unwrap_or(false); s.forkable = ev["forkable"].as_bool().unwrap_or(false);
            s.unread = ev["unread"].as_u64().unwrap_or(0); s.turns = ev["turns"].as_u64().unwrap_or(0); s.started = ev["started"].as_u64().unwrap_or(0); s.last_note = jstr(&ev["last_note"]); s.ports = ev["ports"].as_array().into_iter().flatten().filter_map(|x| x.as_u64()).collect();
            let finished = m.replayed && was_running && s.state == "waiting" && s.pending == 0 && s.last_note.starts_with("完了"); // replay on a UI restart must not re-play old finishes
            if finished { s.done_at = now_ms(); }
            s.dev_urls = ev["dev_urls"].as_array().into_iter().flatten().map(jstr).collect();
            s.queue = ev["queue"].as_array().into_iter().flatten().map(jstr).collect();
            s.terms = ev["terms"].as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect();
            if m.cur.is_none() { m.cur = Some(id); }
            if finished { m.stretch_at = now_ms(); }
        }
        "session_gone" => { let id = ev["id"].as_u64().unwrap_or(0) as u32; m.sessions.remove(&id); m.summaries.remove(&id); if m.cur == Some(id) { m.cur = m.sessions.keys().next().copied(); } }
        "chat" => chat_event(m, ev["sid"].as_u64().unwrap_or(0) as u32, &ev["line"]),
        "term_open" => {
            let tid = ev["tid"].as_u64().unwrap_or(0) as u32;
            m.terms.insert(tid, TermUi { sid: ev["sid"].as_u64().unwrap_or(0) as u32, term: new_pane_term(ev["cols"].as_u64().unwrap_or(80) as u16, ev["rows"].as_u64().unwrap_or(24) as u16), blocks: vec![], view: None });
            if m.replayed { m.focus = Focus::Term(tid); }
        }
        "term" => { let tid = ev["tid"].as_u64().unwrap_or(0) as u32; if let Some(t) = m.terms.get(&tid) { t.term.write(&b64dec(ev["data"].as_str().unwrap_or(""))); } term_sel_check(m, tid); }
        "block" => if let Some(t) = m.terms.get_mut(&(ev["tid"].as_u64().unwrap_or(0) as u32)) {
            t.blocks.push(BlockUi { n: ev["n"].as_u64().unwrap_or(0) as u32, cmd: jstr(&ev["cmd"]), output: jstr(&ev["output"]), exit: ev["exit"].as_i64(), ms: ev["ms"].as_u64().unwrap_or(0) });
            if t.blocks.len() > 200 { t.blocks.remove(0); if let Some(v) = t.view { t.view = v.checked_sub(1); } }
        },
        // a terminal that ended (x pressed, or the shell exited) leaves the screen: the pane is dropped, not greyed out
        "term_closed" => { drop_pane(m, ev["tid"].as_u64().unwrap_or(0) as u32); }
        "replay_done" => m.replayed = true,
        _ => {}
    }
}

// ------------------------------------------------------------------ host connection (reader thread -> queue)
static Q: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static mut HWND_MAIN: HWND = HWND(null_mut());
fn push_q(s: String) { Q.lock().unwrap().push_back(s); unsafe { if !HWND_MAIN.0.is_null() { let _ = PostMessageW(Some(HWND_MAIN), WM_APP, WPARAM(0), LPARAM(0)); } } }
/// true when this call started a host (the pipe does not exist yet for a moment afterwards)
fn start_host_if_needed() -> bool {
    if proto::connect().is_ok() { return false; }
    let Ok(exe) = std::env::current_exe() else { return false };
    let host = exe.with_file_name("hachiware-host.exe");
    // prod25 R9: the host's stderr (slow-command lines, "title llm unavailable" ...) goes to host.log in the data folder (local only), not into the void
    let log = std::fs::OpenOptions::new().create(true).append(true).open(proto::data_dir().join("host.log")).ok();
    let mut c = std::process::Command::new(host);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log.map(std::process::Stdio::from).unwrap_or_else(std::process::Stdio::null)).creation_flags(0x0800_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    c.spawn().is_ok()
}
/// prod25 R2: a host we just started opens its pipe only after it restored its state, so the first request retries for up to 4 s (startup only, before the window exists).
fn req_after_start(v: Value, started: bool) -> Option<Value> {
    for i in 0..40 { if let Some(r) = req(v.clone()) { return Some(r); } if !started || i == 39 { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
    None
}
fn spawn_reader() {
    std::thread::spawn(|| loop {
        match proto::connect() {
            Ok(mut f) => {
                if proto::send_line(&mut f, &json!({"cmd":"subscribe"})).is_ok() {
                    push_q(json!({"ev":"reset"}).to_string());
                    for l in BufReader::new(f).lines() { match l { Ok(l) => push_q(l), Err(_) => break } }
                }
                push_q(json!({"ev":"disconnected"}).to_string());
            }
            Err(_) => {}
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    });
}
fn req(v: Value) -> Option<Value> { proto::request(&v).ok() }

/// Requests the user triggers must not wait for a reply on the message-loop thread: while a request was
/// in flight the window stopped taking messages (the 2026-11-26 report: "x on a terminal pane freezes the UI").
/// They run on ONE worker thread, FIFO, so typing and control actions keep their order; the window paints on.
/// Anything that comes back goes through Q like every other event.
static BG: Mutex<VecDeque<(Value, bool)>> = Mutex::new(VecDeque::new()); // (request, is its reply needed by the UI?)
static NOTICED: Mutex<bool> = Mutex::new(false); // a failure notice is on screen now, so a later success can clear it once
fn req_bg(v: Value) { BG.lock().unwrap().push_back((v, false)); }
fn req_bg_reply(v: Value) { BG.lock().unwrap().push_back((v, true)); }
fn notify(s: String) { *NOTICED.lock().unwrap() = !s.is_empty(); push_q(json!({"ev":"notice","text":s}).to_string()); }
/// prod8b: send_chat clears the input box BEFORE the request goes (the window must never wait on the pipe), so a
/// FAILED send would swallow the draft. Requeue it as restore_draft; apply() only refills while the box is still EMPTY
/// AND the requeued GENERATION is still the newest one (prod8c) - a newer send owns the box, an old draft stays away.
/// Covers both a refused send and an unreachable host. The gen field rides along untouched from send_chat's request.
fn keep_draft(v: &Value) {
    if v["cmd"] == "send" { if let (Some(sid), Some(text), Some(gen)) = (v["sid"].as_u64(), v["text"].as_str(), v["gen"].as_u64()) { push_q(json!({"ev":"restore_draft","sid":sid,"text":text,"gen":gen}).to_string()); } }
}
fn spawn_bg_worker() {
    std::thread::spawn(|| loop {
        let jobs: Vec<(Value, bool)> = BG.lock().unwrap().drain(..).collect();
        if jobs.is_empty() { std::thread::sleep(std::time::Duration::from_millis(16)); continue; }
        for (i, (v, want_reply)) in jobs.iter().enumerate() {
            let (v, want_reply) = (v.clone(), *want_reply);
            if v["cmd"] == "_board_done" { // prod59 確認済み: the session leaves the list into the archive (the same host "drop" the sidebar uses); a live one (an error card) is ended first
                let drop_req = json!({"cmd":"drop","sid":v["sid"]}); let done = || proto::request(&drop_req).map(|r| r["ok"] == true).unwrap_or(false);
                let mut ok = done();
                if !ok { let _ = proto::request(&json!({"cmd":"kill","sid":v["sid"]})); for _ in 0..25 { std::thread::sleep(std::time::Duration::from_millis(120)); ok = done(); if ok { break; } } }
                if ok { BG.lock().unwrap().push_back((json!({"cmd":"archive","q":"","limit":0,"gen":0}), false)); } else { notify("確認済みにできませんでした".to_string()); }
                continue;
            }
            if v["cmd"] == "archive" { // only the newest search of a batch is worth asking; the rest are already out of date
                if jobs[i + 1..].iter().any(|(j, _)| j["cmd"] == "archive") { continue; }
                let r = proto::request(&v).ok().filter(|r| r["ok"] == true);
                push_q(match r { Some(r) => json!({"ev":"archive","ok":true,"gen":v["gen"],"items":r["items"]}), None => json!({"ev":"archive","ok":false,"gen":v["gen"]}) }.to_string()); continue;
            }
            match proto::request(&v) {
                Ok(r) => if r["ok"] != true { notify(format!("{} が失敗: {}", v["cmd"].as_str().unwrap_or("?"), jstr(&r["error"]))); keep_draft(&v); }
                    else { if *NOTICED.lock().unwrap() { notify(String::new()); }
                        if want_reply && (v["cmd"] == "new" || v["cmd"] == "fork") { push_q(json!({"ev":"select","sid":r["sid"]}).to_string()); }
                        if want_reply && v["cmd"] == "remote_pair" { push_q(json!({"ev":"pair","url":r["url"]}).to_string()); }
                        if want_reply && v["cmd"] == "config_get" { push_q(json!({"ev":"config","cfg":r}).to_string()); } }
                Err(e) => { notify(format!("ホストに届きません（{})", e)); keep_draft(&v); }
            }
        }
    });
}

// ------------------------------------------------------------------ graphics
const SIDEBAR_W: f32 = 280.0;
// prod59: Board mode. Five fixed-width lanes (a lane is never squeezed: the board scrolls sideways instead); the chat of a picked card opens as a drawer over the board's right edge.
const BOARD_COL_W: f32 = 264.0; const BOARD_GAP: f32 = 12.0; const BOARD_PAD: f32 = 16.0; const BOARD_CARD_H: f32 = 84.0; const BOARD_HEAD: f32 = 40.0;
const BOARD_NAMES: [&str; 5] = ["キュー", "実行中", "承認待ち", "インプット待ち", "レビュー待ち"];
fn board_content_w() -> f32 { BOARD_PAD * 2.0 + 5.0 * BOARD_COL_W + 4.0 * BOARD_GAP }
fn board_max_scroll(w: f32) -> f32 { (board_content_w() - w).max(0.0) }
fn board_drawer_w(w: f32) -> f32 { 600.0f32.min(w * 0.9) } // about 600px; a narrow window gives it most of the width
// prod137: the header's icon cells sit on five fixed 32px slots (4px gaps, 16px right margin), numbered from the right:
// 0 New / 1 Archive (dot) or 司令塔 (non-dot) / 2 Board / 3 選ぶ / 4 未読. Every top icon has its own cell in normal and
// Board views, so none covers another and the Board cell returns from the same spot in every theme.
const TOP_BTN_W: f32 = 32.0; const TOP_BTN_GAP: f32 = 4.0;
fn top_btn(slot: usize) -> D2D_RECT_F { let right = SIDEBAR_W - 16.0 - slot as f32 * (TOP_BTN_W + TOP_BTN_GAP); rect(right - TOP_BTN_W, BAR_H + 4.0, right, BAR_H + 28.0) }
fn board_btn() -> D2D_RECT_F { top_btn(2) } // the same cell in both modes, so a second click on the same spot returns
fn board_col_of(s: &Sess) -> usize { anim::board_col(anim::kind_of(&s.state, s.pending, &s.last_note), s.turns > 0) }
fn board_cols(m: &Model) -> [Vec<u32>; 5] { let mut c: [Vec<u32>; 5] = Default::default(); for s in m.sessions.values() { c[board_col_of(s)].push(s.id); } c }
fn board_esc(m: &mut Model) -> bool { if m.board && m.board_drawer { m.board_drawer = false; m.dirty = true; true } else { false } } // Esc: always closes the drawer (never the board, never the selection)
/// prod75: the drawer can always be pinned (sits RIGHT of the lanes instead of over them); no width condition - the lanes scroll in what is left
fn board_pinned(m: &Model) -> bool { m.board && m.board_drawer && m.board_pin } // a view state only (never saved)
/// the width the lanes get: all of it, or what is left of it beside a pinned drawer
fn board_view_w(m: &Model, w: f32) -> f32 { if board_pinned(m) { w - board_drawer_w(w) } else { w } }
/// tilt (horizontal wheel, WM_MOUSEHWHEEL): tilting right moves the lanes right, through the same step as the vertical wheel
fn board_tilt(m: &mut Model, notches: f32, w: f32) { board_wheel(m, -notches, w); }
fn board_wheel(m: &mut Model, notches: f32, w: f32) { m.board_scroll = (m.board_scroll - notches * 60.0).clamp(0.0, board_max_scroll(w)); m.dirty = true; }
const ROW_H: f32 = 84.0; // prod32/33: one session card (88px) + 10px gap
const SIDE_BOTTOM: f32 = 132.0; // the sidebar's fixed foot (gauges + cat + icon row), measured up from the window bottom
const TOOL_ROW: f32 = 30.0; // prod32: one folded tool row
/// Wall clock for every animation. Offscreen pictures pin it (`--now-ms`) so a frame is reproducible; 0 = not pinned.
static PIN_NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn now_ms() -> u64 { let p = PIN_NOW.load(std::sync::atomic::Ordering::Relaxed); if p != 0 { p } else { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(1) } }
static PAINTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); // WM_PAINT count: the idle 0-fps measurement (--paint-stats)
/// prod18 running-lamp pulse: 7x7 frames, centre dot -> diamond -> big ring -> back; 6 steps x 140ms = 840ms seamless loop
const PULSE: [[&str; 7]; 6] = [
    [".......", ".......", ".......", "...X...", ".......", ".......", "......."],
    [".......", ".......", "...X...", "..XXX..", "...X...", ".......", "......."],
    [".......", "...X...", "..X.X..", ".X...X.", "..X.X..", "...X...", "......."],
    ["..XXX..", ".X...X.", "X.....X", "X.....X", "X.....X", ".X...X.", "..XXX.."],
    [".......", "...X...", "..X.X..", ".X...X.", "..X.X..", "...X...", "......."],
    [".......", ".......", "...X...", "..XXX..", "...X...", ".......", "......."],
];
// ------------------------------------------------------------------ window chrome (prod9): the native title bar is gone, the frame is ours
// WM_NCCALCSIZE answers with the proposed rect UNCHANGED, so the client area covers the whole window and no
// caption/title bar is ever painted. But WS_OVERLAPPEDWINDOW STAYS SET on purpose: that is what keeps DWM's
// drop shadow, rounded corners and Snap Assist alive (the borderless-with-shadow recipe), and it leaves the
// classic invisible resize band - which our own WM_NCHITTEST now answers, including HTMAXBUTTON so hovering
// the drawn maximize button still opens the Windows 11 snap-layout flyout. When maximized, Windows hands out
// its oversized legacy rect; NCCALCSIZE insets it by that frame here, so content lands exactly inside the
// work area and never hangs off screen (Windows Terminal's approach; taskbar respected by default MINMAXINFO).
const BAR_H: f32 = 40.0; // title-bar height at 100% DPI: a touch above Win11's 32px caption, for roomier glyph cells
const CELL_W: f32 = 46.0; // caption-button cell width - the same number Windows 11 itself uses
#[derive(Clone, Copy, Default)] struct Chrome { hover: Option<u32>, pressed: Option<u32>, zoomed: bool } // cell ids: 0=min 1=max 2=close
/// [min,max,close] right-aligned in CLIENT coords (min | max | close, left to right, like Windows).
/// ONE geometry serves draw_chrome + WM_NCHITTEST + the hits table, because the snap flyout silently dies when
/// two places compute the button rects differently (a hard-won lesson from frameless-app implementations).
fn cap_cells(w: f32) -> [D2D_RECT_F; 3] { let x0 = w - 3.0 * CELL_W; [rect(x0, 0.0, x0 + CELL_W, BAR_H), rect(x0 + CELL_W, 0.0, w - CELL_W, BAR_H), rect(w - CELL_W, 0.0, w, BAR_H)] }
/// the invisible resize band of a classic frame: after NCCALCSIZE it is inside our client, yet DWM still routes
/// its mouse input to us; hit-testing it HERE restores edge/corner resize and the snap-zone hover.
unsafe fn grab_x() -> i32 { GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) }
unsafe fn grab_y() -> i32 { GetSystemMetrics(SM_CYFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) }
/// screen lParam -> POINT with SIGNED halves (negative coordinates do happen: several monitors, or the
/// maximized oversized rect that sits partly off screen)
/// mouse-message lParam is MAKELONG(x,y): TWO signed 16-bit halves in the low 32 bits (GET_X/Y_LPARAM). The old code
/// split at bit 32, so x swallowed y and y was always 0 -> every point read as "far right, top row" = resize cursor everywhere (prod9b).
fn lp_point(lp: LPARAM) -> POINT { POINT { x: (lp.0 as u32 & 0xFFFF) as i16 as i32, y: ((lp.0 as u32 >> 16) & 0xFFFF) as i16 as i32 } }
/// pure hit test in window coords (window == client now): resize band (not when zoomed), caption cells, bar body, else client.
/// `g`,`gy` = band thickness. Kept free of Win32 calls so a grid regression can sweep it.
fn nc_hit(x: i32, y: i32, ww: i32, whh: i32, zoomed: bool, g: i32, gy: i32) -> isize {
    if !zoomed {
        if x < g && y < gy { return HT_TOPLEFT; }
        if x >= ww - g && y < gy { return HT_TOPRIGHT; }
        if x < g && y >= whh - gy { return HT_BOTTOMLEFT; }
        if x >= ww - g && y >= whh - gy { return HT_BOTTOMRIGHT; }
        if x < g { return HT_LEFT; }
        if x >= ww - g { return HT_RIGHT; }
        if y < gy { return HT_TOP; } // this row still invites Snap Assist when dragged up
        if y >= whh - gy { return HT_BOTTOM; }
    }
    if y >= 0 && y < BAR_H as i32 {
        for (i, c) in cap_cells(ww as f32).iter().enumerate() {
            if x >= c.left as i32 && x < c.right as i32 { return match i { 0 => HT_MINB, 1 => HT_MAXB, _ => HT_CLOSE }; } // HT_MAXB hover opens the Win11 snap flyout
        }
        return HT_CAPTION; // the bar body drags like any caption; DefWindowProc adds double-click-to-maximize
    }
    HT_CLIENT
}
// hit-test codes are fixed ABI numbers (winuser.h), spelled out so no windows-crate feature gate can break this build
/// prod35: what WM_NCHITTEST answers for a hit code: the maximize cell is client area (no Snap flyout, one click maximizes); everything else is unchanged
fn nc_reply(code: isize) -> isize { if code == HT_MAXB { HT_CLIENT } else { code } }
const HT_CAPTION: isize = 2; const HT_MINB: isize = 8; const HT_MAXB: isize = 9; const HT_LEFT: isize = 10; const HT_RIGHT: isize = 11;
const HT_TOP: isize = 12; const HT_TOPLEFT: isize = 13; const HT_TOPRIGHT: isize = 14; const HT_BOTTOM: isize = 15; const HT_BOTTOMLEFT: isize = 16; const HT_BOTTOMRIGHT: isize = 17; const HT_CLOSE: isize = 19; const HT_CLIENT: isize = 1;
const WM_NC_LEAVE: u32 = 0x02A2; // WM_NCMOUSELEAVE: posted by the system when the pointer leaves a hovered non-client area
const WM_MOUSE_LEAVE: u32 = 0x0202; // WM_MOUSELEAVE: same duty inside the client area (armed via TrackMouseEvent once per entry)
unsafe fn repaint_bar(h: HWND) { let z = (*APP).m.z(); let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc); let _ = InvalidateRect(Some(h), Some(&RECT { left: 0, top: 0, right: rc.right, bottom: ((BAR_H + 1.0) * z).ceil() as i32 }), false); } // prod71: the bar is DRAWN scaled (the bar strip lives above everything else), so the invalid rect covers its physical height; ×1.0 at 100% keeps the same int
unsafe fn unhover(app: &mut App, h: HWND) { if app.hover.is_some() { app.hover = None; repaint_bar(h); } } // the pointer left a caption cell: drop its plate

fn rgb(h: u32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: (h >> 16 & 255) as f32 / 255.0, g: (h >> 8 & 255) as f32 / 255.0, b: (h & 255) as f32 / 255.0, a: 1.0 } }
// ------------------------------------------------------------------ themes (role tokens + shape language)
// Colours are ROLE tokens (Radix-style: app background / surface / line / text steps / solid accent / semantic states),
// so a theme is one const. `look` selects the shape language used by the component helpers (corner shape, border
// treatment, shadow, toggle/button/segmented form). The only theme is THEME_D ("dot", shown as Hachiware, prod65).
#[derive(Clone, Copy, PartialEq)] enum Look { Current, Soft, Brutal, Frame, Gilt }
#[derive(Clone, Copy)]
struct Theme {
    name: &'static str, look: Look,
    bg: u32,     // app background        (Radix step 1-2)
    side: u32,   // chrome / sidebar      (step 1)
    panel: u32,  // raised surface        (step 3)
    hair: u32,   // lines / borders       (step 6-7)
    text: u32,   // primary text          (step 12)
    soft: u32,   // reading text          (step 11)
    dim: u32,    // secondary text        (step 11, lower emphasis)
    acc: u32,    // solid accent          (step 9)
    ring: u32,   // prod32: the ONE hue of the dot look (emerald, the cat's eye): waiting lamp / selected card / focus ring only. Other themes: = acc
    on_acc: u32, // text on accent
    wait: u32, run: u32, done: u32, ok: u32, bad: u32, // state colours
    shadow: u32, // offset / drop shadow colour
    col_max: f32, // reading column width
    grain: f32,   // film-grain overlay opacity (0 = none)
    glow: u32,    // warm top glow colour (0 = none)
    mono: bool,   // monochrome theme: states are told apart by SHAPE + lightness (marks, inverted chips), not hue
    dot: bool,    // dot-art look (prod17): outlines are dotted, nothing is filled, glyphs are pixel icons, lamps are dot patterns
}
// D (既定, prod17): ドット絵風味。ターミナルの黒に白いドットの輪郭だけ（塗りなし・発光なし）。本文は通常書体のまま。状態は H と同じく形と明度で区別（ランプはドット柄）
const THEME_D: Theme = Theme { name: "ハチワレ", look: Look::Gilt, bg: 0x11100f, side: 0x11100f, panel: 0x11100f, hair: 0x5c584f, text: 0xece3cf, soft: 0xd3cab7, dim: 0x9d9686,
    acc: 0xffffff, on_acc: 0xffffff, wait: 0x1e6e4c, run: 0xffffff, done: 0x8a8a8a, ok: 0xe6e6e6, bad: 0xffffff, ring: 0x1e6e4c, shadow: 0x000000, col_max: 736.0, grain: 0.0, glow: 0, mono: true, dot: true };
/// prod67: colour variants of the one dot theme. (key, name, bg, panel, hair, text, dim, accent). "dot" = the original, unchanged.
/// Rule for the rest of the tokens: side = bg; soft = text 12% toward bg; wait = ring = the accent; acc = run = bad = text pushed 80% to white (dark bg) / black (light bg);
/// ok = text 10% toward bg; done = dim 20% toward bg; on_acc = bg; shadow = black (dark) / bg 30% to black (light). State is told apart by shape (mono), as before.
const VARIANTS: [(&str, &str, u32, u32, u32, u32, u32, u32); 10] = [
    ("kijitora", "キジトラ", 0x1a140d, 0x241c13, 0x4f3d24, 0xeadfc6, 0xa68f68, 0x8fae3e),
    ("sabatora", "サバトラ", 0x141414, 0x1c1c1c, 0x454545, 0xececec, 0xa3a3a3, 0x6fae94),
    ("chatora", "茶トラ", 0x1c1107, 0x281809, 0x5a3c1c, 0xf6e7c6, 0xb39468, 0xef8f2c),
    ("mike", "三毛", 0xf1ebdd, 0xfaf6ec, 0xd3c7a9, 0x2b2320, 0x8a7a63, 0xcf6a1f),
    ("sabi", "サビ", 0x150c09, 0x1f110d, 0x4d2c20, 0xf0d9c0, 0xab8a72, 0xb84a1e),
    ("russian", "ロシアンブルー", 0x10141a, 0x161d26, 0x37424f, 0xdfe6ec, 0x93a1af, 0x3fae6a),
    ("kuro", "黒猫", 0x080808, 0x101010, 0x2e2c28, 0xede8db, 0x9a958a, 0xe0ac22),
    ("shiro", "白猫", 0xf7f5ef, 0xffffff, 0xd9d5c9, 0x26262a, 0x8b887e, 0x4a7fb5),
    ("siam", "シャム", 0xf3ecdd, 0xfaf4e6, 0xd8c9a8, 0x3a2c22, 0x97836a, 0x46689f),
    ("chinchilla", "チンチラシルバー", 0xedf0ee, 0xf8faf8, 0xccd4cd, 0x2c3432, 0x84918a, 0x3d9e63),
];
fn is_light(bg: u32) -> bool { (((bg >> 16 & 255) * 299 + (bg >> 8 & 255) * 587 + (bg & 255) * 114) / 1000) > 128 }
fn theme(n: &str) -> Theme {
    let Some(&(_, name, bg, panel, hair, text, dim, accent)) = VARIANTS.iter().find(|v| v.0 == n) else { return THEME_D };
    let ext = if is_light(bg) { 0x000000 } else { 0xffffff }; let acc = mix(text, ext, 0.8);
    Theme { name, bg, side: bg, panel, hair, text, soft: mix(text, bg, 0.12), dim, acc, on_acc: bg, wait: accent, ring: accent, run: acc, bad: acc,
        done: mix(dim, bg, 0.2), ok: mix(text, bg, 0.1), shadow: if is_light(bg) { mix(bg, 0, 0.3) } else { 0 }, ..THEME_D }
}
const THEME_NAMES: [&str; 11] = ["dot", "kijitora", "sabatora", "chatora", "mike", "sabi", "russian", "kuro", "shiro", "siam", "chinchilla"];
// ---- dot art (prod17). Grids are rows of 'X' (lit) / '.'; drawn as `dot`px squares on a `pitch`px lattice (mock: 3px dots / 5px pitch; UI uses 2px / 4px outlines, 2px / 3px glyphs so 13px text still reads).
const DOT: f32 = 2.0; const PITCH: f32 = 4.0;
const STAIR_CORNERS: bool = true; // prod32 trial: dot-stair corners on frames (flip to false = the old square corners)
/// ハチワレ猫 16x16: forehead line = peak (cols 7-8) sagging down to the face edge at row 8, above the eyes (row 10)
const CAT: [&str; 16] = [
    "................",
    ".XX..........XX.",
    ".X.X........X.X.",
    ".X..X......X..X.",
    ".X...XXXXXX...X.",
    ".X............X.",
    ".X.....XX.....X.",
    ".X....X..X....X.",
    ".X..XX....XX..X.",
    ".XXX........XXX.",
    ".X............X.",
    ".X..XX....XX..X.",
    ".X.....XX.....X.",
    "..X..........X..",
    "...XXXXXXXXXX...",
    "................"];
const IC_GEAR: [&str; 7] = ["..X.X..", ".XXXXX.", "XX...XX", ".X.X.X.", "XX...XX", ".XXXXX.", "..X.X.."];
const MODEL_PICKS: [&str; 3] = ["sonnet", "opus", "haiku"]; const EFFORT_PICKS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"]; // prod130: the whole range `claude --effort` takes
const IC_MODEL: [&str; 7] = [".X.X.X.", "XXXXXXX", "X.....X", "X.XXX.X", "X.....X", "XXXXXXX", ".X.X.X."]; // prod40: a chip (the model); the effort is the bars icon drawn by effort_icon (was one sliders icon for both)
const IC_TERM: [&str; 7] = ["XXXXXXX", "X.....X", "XXXXXXX", "X.X...X", "X..X..X", "X.X.XXX", "XXXXXXX"];
const IC_PLUS: [&str; 7] = ["...X...", "...X...", "...X...", "XXXXXXX", "...X...", "...X...", "...X..."]; // prod36: a plain plus = add (was a box with a plus)
const IC_LOCK: [&str; 7] = ["..XXX..", ".X...X.", ".X...X.", "XXXXXXX", "XXX.XXX", "XXX.XXX", "XXXXXXX"]; // prod23: permission mode (band)
const IC_BOX: [&str; 7] = ["XXXXXXX", "X.....X", "XXXXXXX", ".X...X.", ".X.X.X.", ".X...X.", ".XXXXX."]; // prod36: an archive box (wide lid, narrower body with a grip), closed
const IC_BOARD: [&str; 7] = ["XXX.XXX", "X.X.X.X", "XXX.XXX", ".......", "XXX.XXX", "X.X.XXX", "XXX.XXX"]; // prod59: cards standing in two lanes (an outlined one and a filled one) = the Board
const IC_BOX_OPEN: [&str; 7] = ["XXXXXXX", ".......", ".X...X.", ".X...X.", ".X.X.X.", ".X...X.", ".XXXXX."]; // the same box with the lid lifted off: the archive is open
const IC_FOLDER: [&str; 7] = ["XXX....", "X..XXXX", "X.....X", "XXXXXXX", "X.....X", "X.....X", "XXXXXXX"];
const IC_BELL: [&str; 7] = ["...X...", "..X.X..", ".X...X.", ".X...X.", "XXXXXXX", "X.....X", "..XXX.."];
const IC_SEARCH: [&str; 7] = [".XXX...", "X...X..", "X...X..", "X...X..", ".XXX...", ".....X.", "......X"];
const IC_SC_NORMAL: [&str; 7] = ["...X...", ".X.X.X.", "..XXX..", "XXXXXXX", "..XXX..", ".X.X.X.", "...X..."]; // prod50 scene 通常: a sun (filled centre + long rays + diagonals; sample sun2-B). The centre stays solid so it never reads as the gear
const IC_SC_FOCUS: [&str; 7] = [".E.E...", "E.E....", "XXXX...", "XXXXXXX", "XXXX..X", "XXXXXXX", "XXXX..."]; // scene 集中: a mug with a handle ring; E = the steam in the theme ring colour (sample sunmugmoon)
const IC_SC_ECO: [&str; 7] = ["..XXXX.", ".XXX...", "XXX....", "XXX..E.", "XXX....", ".XXX...", "..XXXX."]; // scene 省電: a crescent moon + one star (E)
const IC_CHECK2: [&str; 7] = ["......X", ".....X.", "X...X..", ".X.X...", "..X....", ".......", "XXXXXXX"]; // allow, and keep allowing (check on a rule line)
const IC_BACKTERM: [&str; 7] = [".......", "XXXXXXX", "X.....X", "X.....X", "X.....X", "XXXXXXX", "......."]; // an empty screen: "live"
const IC_COPY: [&str; 7] = ["XXXX...", "X..X...", "X.XXXXX", "X.X...X", "XXX...X", "..X...X", "..XXXXX"];
const IC_DOWN: [&str; 7] = [".......", ".......", "XXXXXXX", ".XXXXX.", "..XXX..", "...X...", "......."];
const IC_ADD: [&str; 7] = ["...X...", "...X...", "...X...", "XXXXXXX", "...X...", "...X...", "...X..."];
const IC_CLOCK: [&str; 7] = [".XXXXX.", "X..X..X", "X..X..X", "X..XXXX", "X.....X", "X.....X", ".XXXXX."];
const IC_CAL: [&str; 7] = ["X.X.X.X", "XXXXXXX", "X.....X", "X.X.X.X", "X.....X", "X.X.X.X", "XXXXXXX"];
const IC_UP: [&str; 7] = ["...X...", "..XXX..", ".X.X.X.", "X..X..X", "...X...", "...X...", "...X..."];
const IC_LOGS: [&str; 7] = ["XXX....", "X..XXXX", "X.....X", "X.XXX.X", "X.....X", "X.XXX.X", "XXXXXXX"]; // prod43: a folder with text lines (the terminal logs); the plain IC_FOLDER stays the working-folder button
const IC_DOTS: [&str; 7] = ["...X...", ".......", ".......", "...X...", ".......", ".......", "...X..."]; // prod45: three dots, stacked vertically (the card menu)
const IC_PIN: [&str; 7] = [".XXXXX.", "..X.X..", "..X.X..", ".XXXXX.", "...X...", "...X...", "...X..."]; // prod73: drawer pin (open = outline head)
const IC_PIN_ON: [&str; 7] = [".XXXXX.", ".XXXXX.", ".XXXXX.", ".XXXXX.", "...X...", "...X...", "...X..."]; // pinned = filled head
const IC_PREV: [&str; 7] = ["...X...", "..XX...", ".XXX...", "XXXX...", ".XXX...", "..XX...", "...X..."];
const IC_NEXT: [&str; 7] = ["...X...", "...XX..", "...XXX.", "...XXXX", "...XXX.", "...XX..", "...X..."];
const IC_X: [&str; 7] = ["X.....X", ".X...X.", "..X.X..", "...X...", "..X.X..", ".X...X.", "X.....X"];
const IC_PLAY_S: [&str; 7] = [".X.....", ".XX....", ".XXX...", ".XXXX..", ".XXX...", ".XX....", ".X....."]; // prod64: the card's resume mark, a filled triangle (16 dots, even 1-step edge); drawn in th.dim next to the 3-dot menu mark
const IC_PLAY: [&str; 7] = ["XX.....", "X.XX...", "X...XX.", "X.....X", "X...XX.", "X.XX...", "XX....."];
const IC_CHECK: [&str; 7] = [".......", "......X", ".....X.", "X...X..", ".X.X...", "..X....", "......."];
const IC_BACK: [&str; 7] = ["...X...", "..X....", ".X.....", "XXXXXXX", ".X.....", "..X....", "...X..."];
const IC_MIN: [&str; 7] = [".......", ".......", ".......", "XXXXXXX", ".......", ".......", "......."];
const IC_MAX: [&str; 7] = ["XXXXXXX", "X.....X", "X.....X", "X.....X", "X.....X", "X.....X", "XXXXXXX"];
const IC_RESTORE: [&str; 7] = ["..XXXXX", "..X...X", "XXXXX.X", "X...XXX", "X...X..", "X...X..", "XXXXX.."];
const IC_MIC: [&str; 7] = ["..XXX..", "..XXX..", "..XXX..", "X.XXX.X", ".XXXXX.", "...X...", "..XXX.."]; // prod60: a microphone (capsule, cradle, stem, base)
const IC_STOP: [&str; 7] = [".......", ".XXXXX.", ".XXXXX.", ".XXXXX.", ".XXXXX.", ".XXXXX.", "......."];
const IC_FIND: [&str; 7] = [".XXX...", "X...X..", "X...X..", "X...X..", ".XXX...", "....X..", ".....X."]; // prod136: the find row
const IC_SLIDERS: [&str; 7] = ["XX.XXXX", ".......", ".......", "XXXXX.X", ".......", ".......", "X.XXXXX"]; // prod134: the pick door (model / permission / orchestrator are chosen before it starts)
const IC_ORCH: [&str; 7] = ["..XXX..", "..XXX..", "...X...", "XXXXXXX", "X..X..X", "XX.X.XX", "XX.X.XX"]; // prod134: a conductor box above three workers = the 司令塔
const IC_KEYS: [&str; 7] = [".......", "XXXXXXX", "X.X.X.X", "XXXXXXX", "X.....X", "XXXXXXX", "......."]; // prod134: a keyboard (the key bindings)
const IC_UNDO: [&str; 7] = ["..X....", ".XX.XX.", "XXXX..X", ".XX...X", "..X...X", ".....X.", "..XXX.."]; // prod134: back to the default
const IC_SWAP: [&str; 7] = [".......", "..X....", "XXXXXX.", "..X....", ".....X.", ".XXXXXX", ".....X."]; // prod134: replace one
const IC_SWAPALL: [&str; 7] = ["..X.X..", "XXXXXXX", "..X.X..", ".......", "..X.X..", "XXXXXXX", "..X.X.."]; // prod134: replace all (two rows of swaps)
const IC_SHIELD: [&str; 7] = ["XXXXXXX", "X..X..X", "X..X..X", "XXXXXXX", ".X.X.X.", "..XXX..", "...X..."]; // prod134: permission = ask every time
const IC_PEN: [&str; 7] = ["....XX.", "...XXX.", "..XXX..", ".XXX...", "XXX....", "XX.....", "XXXXXX."]; // prod134: permission = edits go through by themselves
const IC_BOLT: [&str; 7] = ["....XX.", "...XX..", "..XX...", ".XXXXX.", "...XX..", "..XX...", ".XX...."]; // prod134: permission = everything goes through
const IC_SPARK1: [&str; 7] = ["...X...", "...X...", "..XXX..", "XXXXXXX", "..XXX..", "...X...", "...X..."]; // prod134: Claude Sonnet (one spark)
const IC_SPARK2: [&str; 7] = ["X..X..X", ".X.X.X.", "..XXX..", "XXXXXXX", "..XXX..", ".X.X.X.", "X..X..X"]; // prod134: Claude Opus (the bigger, eight-ray spark)
const IC_ANGLE: [&str; 7] = [".......", "..X.X..", ".X...X.", "X.....X", ".X...X.", "..X.X..", "......."]; // prod134: OpenCode <>
const IC_PROMPT: [&str; 7] = ["XX.....", ".XX....", "..XX...", ".XX....", "XX.....", ".......", "..XXXX."]; // prod134: Codex  >_
const IC_PEAK: [&str; 7] = ["...X...", "..XXX..", "..X.X..", ".XX.XX.", ".X...X.", "XX...XX", "X.....X"]; // prod134: Antigravity (a peak)
const IC_RING: [&str; 7] = ["..XXX..", ".X...X.", "X..X..X", "X.XXX.X", "X..X..X", ".X...X.", "..XXX.."]; // prod134: 既定 (a ring with a centre)
/// which pixel icon a button label gets (and the label with its ASCII-ish prefix glyph removed)
fn button_icon(label: &str) -> (Option<&'static [&'static str; 7]>, &str) {
    // prod19 #7: in the dot look a button is its icon and nothing else (the hover tooltip names it); the caller draws no label for Some(icon)
    let ic: Option<&'static [&'static str; 7]> = if label.contains("選ぶ") { Some(&IC_SLIDERS) } else if label.contains("司令塔") { Some(&IC_ORCH) } else if label == "作成" || label == "コピー済" { Some(&IC_CHECK) } else if label == "取得する" { Some(&IC_DOWN) } else if label == "やめる" || label == "×" { Some(&IC_X) } else if label == "キー割り当て" { Some(&IC_KEYS) } else if label == "既定に戻す" { Some(&IC_UNDO) } else if label == "折り畳む" { Some(&IC_BOX_OPEN) } else if label == "次" { Some(&IC_DOWN) } else if label == "置換" { Some(&IC_SWAP) } else if label == "全部" { Some(&IC_SWAPALL) } else if label == "一覧へ戻る" { Some(&IC_BACK) } else if label.starts_with("＋ 端末") { Some(&IC_TERM) } else if label.starts_with("＋") || label.starts_with("この場所で新規") { Some(&IC_PLUS) }
        else if label == "アーカイブ中" { Some(&IC_BOX_OPEN) } else if label.starts_with("アーカイブ") { Some(&IC_BOX) } else if label == "開く" { Some(&IC_FOLDER) } else if label == "固定" { Some(&IC_PIN) } else if label == "固定中" { Some(&IC_PIN_ON) } else if label.starts_with("閉じる") || label == "拒否" || label == "無効" { Some(&IC_X) }
        else if label.starts_with("←") { Some(&IC_BACK) } else if label == "今後も許可" { Some(&IC_CHECK2) } else if label.ends_with("許可") { Some(&IC_CHECK) } else if label.starts_with("未読") { Some(&IC_BELL) }
        else if label == "設定" { Some(&IC_GEAR) } else if label == "作業フォルダ" { Some(&IC_FOLDER) } else if label == "送信" { Some(&IC_UP) } else if label == "音声" { Some(&IC_MIC) } else if label == "停止" { Some(&IC_STOP) } else if label == "変換中" { Some(&IC_CLOCK) } else if label == "取得中" { Some(&IC_DOWN) } else if label.starts_with("モデル") { Some(&IC_MODEL) } else if label.starts_with("▶") { Some(&IC_PLAY) } else if label == "ライブ" { Some(&IC_BACKTERM) } else if label == "コピー" { Some(&IC_COPY) } else if label.starts_with("Board") { Some(&IC_BOARD) } else if label == "確認済み" { Some(&IC_CHECK) } else { None };
    (ic, label)
}
/// Hover tooltip text (the only words a dot-look button may show, and only while the pointer rests on it).
/// the tooltip as shown: the static name, plus the CURRENT state where the button's face cannot say it (prod20: scene, model / effort)
fn tip_text(a: &Act, m: &Model) -> Option<String> {
    match a {
        Act::Scene => Some(format!("アニメーション: {}（クリックで切替）", scene_label(m.scene))),
        Act::EffortMenu(sid) => m.sessions.get(sid).map(|s| format!("エフォート: {}（クリックで変更）{}", pick_label(&s.effort), if pend_start(s) { "／次回の起動・再開から反映" } else { "" })),
        Act::ModelMenu(sid) => m.sessions.get(sid).map(|s| format!("モデル: {} ／ エフォート: {}（クリックで変更）{}", pick_label(&s.model), pick_label(&s.effort), if pend_start(s) { "／次回の起動・再開から反映" } else { "" })),
        Act::BandCwd(sid) => m.sessions.get(sid).map(|s| format!("作業フォルダ: {}（クリックで変更。次回の起動・再開から）", s.cwd)),
        Act::BandBranch(sid) => m.sessions.get(sid).map(|s| format!("ブランチ: {}", s.branch)),
        Act::BandPerm(sid) => m.sessions.get(sid).map(|s| format!("権限モード: {}（クリックで変更。次回の起動・再開から。新規の既定は設定で変更）", perm_label(&s.perm_mode))),
        Act::Panel(_) => None, // prod57: the gauge shares the card's one hover box (card_hover_text); the click still opens the panel
        Act::Mascot => Some(format!("{}（クリックで内訳）", mascot_state_text(m))),
        Act::ArchSidePick(i) => m.arch_items.get(*i).map(|r| format!("{}（{}）\n{}", hachiware::mask::mask(&jstr(&r["title"])), jstr(&r["ended"]), hachiware::mask::mask(&jstr(&r["cwd"])))), // prod39: the row is short, the hover carries the whole title and folder
        Act::Mic => Some(mic_tip(m.mic, voice_kind(&m.cfg)).to_string()),
        Act::Ed(i) => ed_tip(m, *i),
        Act::NoticeCopy => Some("クリックでコピー".into()),
        Act::PickPerm(_, o) => Some(format!("権限モード: {}", perm_label(o))),
        Act::PickModel(_, o) => Some(format!("モデル: {o}")),
        Act::PickEffort(_, o) => Some(format!("エフォート: {o}")),
        Act::NewOrchTog => Some(format!("司令塔: {}（作業ごとに振り分ける。Claude のみ）", if m.np.orch { "オン" } else { "オフ" })),
        Act::NewPerm(k) => Some(format!("自動設定: {}", perm_label(PERM_PICKS[(*k).min(PERM_PICKS.len() - 1)]))),
        Act::NewMk(k) => Some(format!("モデル: {}", NEW_MODELS[(*k).min(NEW_MODELS.len() - 1)].0)),
        Act::NewAgy(id) => Some(format!("モデル: {}{}", pick_label(id), if !agy_ids(&m.cfg).is_empty() { "" } else if m.cfg["_detect"]["done"] != true { "（一覧を確認中）" } else { "（一覧なし: agy 未ログインなど）" })),
        Act::NewEff(k) => Some(format!("エフォート: {}{}", if *k == 0 { "既定" } else { EFFORT_PICKS[(*k - 1).min(EFFORT_PICKS.len() - 1)] }, if m.np.claude() { "" } else { "（Claude のみ）" })),
        Act::JumpUnread => Some(format!("未読へ移動（{}件）", m.sessions.values().filter(|s| s.unread > 0).count())),
        Act::Usage => usage_tip(&m.usage), // prod21/48: the gauge face carries no numbers; the hover carries the percentage only
        Act::UsageBar(i) => usage_gauges(&m.usage).get(*i).map(usage_pct),
        _ => tip_for(a).map(String::from),
    }
}
/// The main cat's pose for this model / scene / clock (the window and --dump-pose both use it).
fn mascot_pose(m: &Model, scene: Scene, now: u64) -> Pose {
    let kinds: Vec<Kind> = m.sessions.values().map(|s| anim::kind_of(&s.state, s.pending, &s.last_note)).collect();
    let moves = scene.moves();
    let stretching = moves && m.stretch_at > 0 && now.saturating_sub(m.stretch_at) < anim::STRETCH_MS;
    let idle = match scene { Scene::Normal => now.saturating_sub(m.last_input), Scene::Focus => 0, Scene::Eco => anim::SLEEP_AFTER_MS }; // prod53: normal = as before; focus = sitting still; eco = lying asleep, still
    m.pose_force.unwrap_or_else(|| anim::pose_for(anim::most_urgent(&kinds), stretching, idle))
}
/// prod23 #3: what the one main cat is saying right now, in words (the hover on it).
fn mascot_state_text(m: &Model) -> String {
    let kinds: Vec<Kind> = m.sessions.values().map(|s| anim::kind_of(&s.state, s.pending, &s.last_note)).collect();
    match anim::most_urgent(&kinds) {
        Some(Kind::Approval) => "判断待ち: 許可を求めているセッションがあります", Some(Kind::Error) => "エラー: 止まったセッションがあります", Some(Kind::Limit) => "制限到達: 使用制限で止まっています",
        Some(Kind::Running) => "実行中: 作業が進んでいます", Some(Kind::Input) => "完了: 次の指示を待っています", Some(Kind::Done) | None => "アイドル: 動いているセッションはありません",
    }.to_string()
}
fn scene_label(s: Scene) -> &'static str { match s { Scene::Normal => "動く", Scene::Focus => "静止", Scene::Eco => "省電" } }
/// prod27: a model / effort / permission / folder pick that the live child has not started with yet (it applies at the next start / resume)
fn pend_start(s: &Sess) -> bool { s.state != "done" && (s.model != s.run_model || s.effort != s.run_effort || (!s.run_perm.is_empty() && s.perm_mode != s.run_perm) || (!s.run_cwd.is_empty() && s.cwd != s.run_cwd)) }
/// prod127 / prod130: the new-session popup's independent picks (the door "+ 選ぶ"), in the order the popup draws them: 司令塔 switch, permission, model, effort. Reset every time it opens.
/// eff: 0 = Claude Code's own default, 1.. = EFFORT_PICKS[eff - 1].
/// agm / top (prod141): Antigravity's chosen id ("" = none sent; model and depth are both in the id) and the scroll of its name list.
#[derive(Clone, Default)] struct NewPick { mk: usize, perm: usize, orch: bool, eff: usize, agm: String, top: usize }
/// prod141: the ids `agy models` returned (empty = not looked yet, signed out or failed)
fn agy_ids(cfg: &Value) -> Vec<String> { cfg["_detect"]["agents"]["antigravity"]["models"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() }
const AGY_ROW: f32 = 26.0;
fn agy_vis(h: f32) -> usize { (((h - BAR_H - 46.0) / AGY_ROW).floor() as usize).max(3) }
/// (label, agent, Claude model). Rows are in the order the popup draws them.
const NEW_MODELS: [(&str, &str, &str); 5] = [("Claude Sonnet", "claude", "sonnet"), ("Claude Opus", "claude", "opus"), ("OpenCode", "opencode", ""), ("Codex", "codex", ""), ("Antigravity", "antigravity", "")];
/// prod138: the NEW_MODELS rows this PC's user defined as workers (settings 子ワーカー). An agent that is not defined cannot be picked by hand either.
fn new_model_idx(cfg: &Value) -> Vec<usize> { let on = workers::enabled(cfg); (0..NEW_MODELS.len()).filter(|&k| Agent::from_name(NEW_MODELS[k].1).is_some_and(|a| on.contains(&a))).collect() }
impl NewPick {
    fn claude(&self) -> bool { NEW_MODELS[self.mk.min(NEW_MODELS.len() - 1)].1 == "claude" }
    fn agy(&self) -> bool { NEW_MODELS[self.mk.min(NEW_MODELS.len() - 1)].1 == "antigravity" }
    /// the `new` request for these picks: explicit agent / model / permission / 司令塔 / 慎重, no template (the host starts from its default template and applies them)
    fn request(&self, token: &str) -> Value {
        let (_, agent, model) = NEW_MODELS[self.mk.min(NEW_MODELS.len() - 1)]; let cl = agent == "claude";
        let mut v = json!({"cmd":"new","agent":agent,"permission_mode":PERM_PICKS[self.perm.min(PERM_PICKS.len() - 1)],"orch":cl && self.orch,"ui_token":token});
        if agent == "antigravity" && !self.agm.is_empty() { v["model"] = self.agm.as_str().into(); }
        if cl { v["model"] = model.into(); v["effort"] = if self.eff == 0 { "" } else { EFFORT_PICKS[(self.eff - 1).min(EFFORT_PICKS.len() - 1)] }.into(); } v
    }
}
const PERM_PICKS: [&str; 3] = ["default", "acceptEdits", "bypassPermissions"]; // prod33 (user decision 2026-11-28): 全部自動 is selectable here; over the pipe (ctl) it still is not
/// prod119: the name above an assistant message follows the session's agent
fn is_cli(agent: &str) -> bool { matches!(agent, "opencode" | "codex" | "antigravity") } // prod124: every agent that runs through hachiware-agent (not Claude Code)
fn who_label(th: &Theme, agent: &str) -> &'static str { match (agent, th.look == Look::Gilt) { ("opencode", true) => "◆ opencode", ("opencode", false) => "opencode", ("codex", true) => "◆ codex", ("codex", false) => "codex", ("antigravity", true) => "◆ antigravity", ("antigravity", false) => "antigravity", (_, true) => "◆ claude", _ => "claude" } }
fn pick_label(v: &str) -> &str { if v.is_empty() { "既定" } else { v } }
fn tip_for(a: &Act) -> Option<&'static str> {
    Some(match a {
        Act::BoardPin => "Board の右に固定", Act::New => "新規セッション", Act::AgentMenu => "モデル・権限・司令塔を選んで新規セッション", Act::NewMk(_) => "モデル", Act::NewPerm(_) => "権限モード", Act::NewOrchTog => "司令塔", Act::NewEff(_) => "エフォート", Act::NewGo => "この内容で作成", Act::AskYes => "取得する", Act::AskNo => "やめる", Act::KeyOpen => "キー割り当て", Act::KeyResetAll => "すべて既定に戻す", Act::FindNext => "次を探す（Enter）", Act::FindOne => "この1件を置換（Ctrl+Enter）", Act::FindAll => "すべて置換", Act::FindClose => "検索を閉じる（Esc）", Act::NewOrch => "司令塔で新規セッション", Act::JumpUnread => "未読へ移動", Act::ArchOpen => "アーカイブを開く", Act::ArchShut => "アーカイブを畳む", Act::ArchSearch => "アーカイブを検索（全画面）", Act::ArchClose => "閉じる", Act::ArchBack => "一覧へ戻る", Act::ArchNew(_) => "この場所で新規セッション",
        Act::MdCopy(..) => "コードをコピー", Act::Open(..) => "開く", Act::OpenTerm => "端末を開く", Act::Answer(_, _, true) => "許可", Act::Answer(_, _, false) => "拒否", Act::AnswerAlways(..) => "今後も許可",
        Act::BlockPrev(_) => "前のコマンド", Act::BlockNext(_) => "次のコマンド", Act::BlockLive(_) => "ライブへ戻る", Act::BlockCopy(_) => "コピー", Act::Kill(_) => "終了", Act::Resume(_) => "再開", Act::Drop(_) | Act::Archive(_) => "アーカイブ",
        Act::Send => "送信（Enter）", Act::Mic => "音声入力", Act::NoticeClose => "閉じる", Act::OpenLogs => "端末ログのフォルダを開く", Act::CardMenu(_) => "メニュー", Act::Fork(_) => "この会話を引き継いで新しいセッションを作る", Act::OpenWorkdir => "作業フォルダを開く", Act::Scene => "アニメーション切替（動く／静止／省電）", Act::ModelMenu(_) => "モデル", Act::EffortMenu(_) => "エフォート", Act::Panel(_) => "コンテキスト残量・内訳", Act::Mascot => "状態とコンテキスト内訳", Act::SetOpen => "設定", Act::SetClose => "閉じる", Act::CloseTerm(_) => "端末を閉じる", Act::BoardToggle => "Board 表示の切替", Act::BoardClose => "閉じる（Esc）", Act::BoardDone(_) => "確認済み（アーカイブして Board から外す）", _ => return None,
    })
}
/// BGRA pixels (top-down) of the cat at `cell` px per grid cell: white lines on black, for the window/taskbar icon
fn cat_icon_bgra(cell: usize) -> Vec<u8> {
    let n = 16 * cell; let mut v = vec![0u8; n * n * 4];
    for i in 0..n * n { v[i * 4 + 3] = 255; }
    for (r, row) in CAT.iter().enumerate() { for (c, ch) in row.bytes().enumerate() { if ch == b'X' { for dy in 0..cell { for dx in 0..cell { let i = ((r * cell + dy) * n + c * cell + dx) * 4; v[i] = 245; v[i + 1] = 245; v[i + 2] = 245; } } } } }
    v
}
/// prod32: which family to use. Order: environment (HACHIWARE_UI_FONT / _MONO_FONT, as before) > the settings choice (only if this PC has it) > the built-in default.
fn resolve_font(env: Option<String>, cfg: &str, default: &str, has: &dyn Fn(&str) -> bool) -> String {
    if let Some(e) = env.filter(|e| !e.is_empty()) { return e; }
    if !cfg.is_empty() && has(cfg) { return cfg.to_string(); }
    default.to_string()
}
const DEF_UI_FONT: &str = "UDEV Gothic"; const DEF_MONO_FONT: &str = "Consolas";
unsafe fn sys_fonts(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> { let mut c: Option<IDWriteFontCollection> = None; dw.GetSystemFontCollection(&mut c, false).ok()?; c }
unsafe fn font_exists(dw: &IDWriteFactory, name: &str) -> bool {
    let Some(c) = sys_fonts(dw) else { return false };
    let u: Vec<u16> = name.encode_utf16().chain(Some(0)).collect(); let (mut i, mut ex) = (0u32, windows::core::BOOL(0));
    c.FindFamilyName(PCWSTR(u.as_ptr()), &mut i, &mut ex).is_ok() && ex.as_bool()
}
/// every font family installed on this PC (en-us names, sorted, no duplicates). Nothing is bundled: the fonts are only listed and used from where they already are.
unsafe fn list_fonts(dw: &IDWriteFactory) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Some(c) = sys_fonts(dw) else { return out };
    for i in 0..c.GetFontFamilyCount() {
        let Ok(f) = c.GetFontFamily(i) else { continue }; let Ok(n) = f.GetFamilyNames() else { continue };
        let (mut ix, mut ex) = (0u32, windows::core::BOOL(0)); let _ = n.FindLocaleName(w!("en-us"), &mut ix, &mut ex); if !ex.as_bool() { ix = 0; }
        let Ok(len) = n.GetStringLength(ix) else { continue }; let mut buf = vec![0u16; len as usize + 1];
        if n.GetString(ix, &mut buf).is_ok() { out.push(String::from_utf16_lossy(&buf[..len as usize])); }
    }
    out.sort_by_key(|n| n.to_lowercase()); out.dedup(); out
}
/// the dot frame colour: near-white dots on the charcoal ground (the design sample's #f4f1ea family), a touch below the text so frames stay quiet
fn frame_c(th: &Theme) -> u32 { if is_light(th.bg) { mix(th.bg, th.text, 0.8) } else { mix(th.bg, 0xf4f1ea, 0.8) } }
fn mix(a: u32, b: u32, t: f32) -> u32 { let ch = |s: u32| (((a >> s & 255) as f32 * (1.0 - t) + (b >> s & 255) as f32 * t).round() as u32) & 255; ch(16) << 16 | ch(8) << 8 | ch(0) }
struct G { d2d: ID2D1Factory, dw: IDWriteFactory, ui: IDWriteTextFormat, ui_b: IDWriteTextFormat, ui_s: IDWriteTextFormat, ui_h: IDWriteTextFormat, mono: IDWriteTextFormat, mono_s: IDWriteTextFormat, tf: IDWriteTextFormat, tf_b: IDWriteTextFormat, cw: f32, ch: f32, mono_name: Vec<u16> }
// prod116: MdCopy(sid, block key, fence index) = the copy button of fence #3 of chat block #2
#[derive(Clone)] enum Act { BoardPin, Select(u32), New, AgentMenu, NewMk(usize), NewPerm(usize), NewOrchTog, NewEff(usize), NewAgy(String), NewGo, NewOrch, Kill(u32), Resume(u32), Drop(u32), Archive(u32), JumpUnread, Unqueue(u32, usize), OpenTerm, Open(String, String), BlockPrev(u32), BlockNext(u32), BlockCopy(u32), BlockLive(u32), MdCopy(u32, usize, usize), Tool(u32, usize), Answer(u32, String, bool), AnswerAlways(u32, String), FocusChat, FocusTerm(u32), CloseTerm(u32), WinMin, WinMax, WinClose, ArchOpen, ArchShut, ArchSearch, ArchSidePick(usize), ArchClose, ArchPick(usize), ArchBack, ArchNew(String), Scene, Panel(u32), Mascot, Jump(usize), BoardToggle, BoardPick(u32), BoardClose, BoardDone(u32),
    // prod20: settings screen (open / close / a row), model & effort menu (open / close / pick), and the click-eater behind an overlay
    Ed(usize), // prod139: every hit inside the template editor / pairing panel (ed_act decodes the number)
    SetOpen, SetClose, SetRow(usize), ModelMenu(u32), MenuClose, PickModel(u32, &'static str), PickEffort(u32, &'static str), PickPerm(u32, &'static str), Usage, UsageBar(usize), Divider, BandCwd(u32), BandBranch(u32), BandPerm(u32), EffortMenu(u32), OpenLogs, OpenWorkdir, CardMenu(u32), Fork(u32), Send, PickFont(usize), FontClose, Mic, NoticeCopy, NoticeClose, AskYes, AskNo, KeyOpen, KeyRow(usize), KeyResetAll, KeyClose, FindField(u8), FindNext, FindPrev, FindOne, FindAll, FindClose, Nop } // prod9: the integrated title bar's three buttons join the same table as everything else
struct Hit { r: D2D_RECT_F, a: Act }
/// keep the tail of a path (the folder name is what identifies the work)
/// Token count for the usage block: 950 -> "950", 34509 -> "34.5k", 2_300_000 -> "2.3M".
fn fmt_tok(n: u64) -> String { if n < 1000 { n.to_string() } else if n < 1_000_000 { format!("{:.1}k", n as f64 / 1e3) } else { format!("{:.1}M", n as f64 / 1e6) } }
/// "1h32m" / "45m" / "<1m": the span from a session's first to last reply.
fn fmt_span(secs: u64) -> String { if secs >= 3600 { format!("{}h{:02}m", secs / 3600, secs % 3600 / 60) } else if secs >= 60 { format!("{}m", secs / 60) } else { "<1m".into() } }
/// prod20 #1: the status panel (opened by the gauge or the cat) is the CONTEXT breakdown only: this session's window, then model rows (main / subagent).
/// Usage (5 h / week windows, forecast) is not here - it lives in the sidebar block as gauges (prod21).
fn panel_rows(m: &Model, s: &Sess) -> Vec<String> {
    let n = |v: &Value| v.as_u64().unwrap_or(0); let e = &m.usage["ctx"][s.id.to_string()];
    let (t, mx) = (n(&e["tokens"]), e["max"].as_u64().unwrap_or(200_000));
    let mut r = vec![s.name.clone(), format!("コンテキスト {} / {}（{}%）  {}", fmt_tok(t), fmt_tok(mx), if mx > 0 { t * 100 / mx } else { 0 }, jstr(&e["model"])), "モデル別（主セッション / サブエージェント）".to_string()];
    let models: Vec<&Value> = e["models"].as_array().map(|a| a.iter().take(4).collect()).unwrap_or_default();
    if models.is_empty() { r.push("  記録なし".into()); }
    for mo in models { r.push(format!("  {}  主 {} / サブ {}", jstr(&mo["model"]).chars().take(26).collect::<String>(), fmt_tok(n(&mo["main"])), fmt_tok(n(&mo["sub"])))); }
    r
}
/// prod20 #1: one short line for a window's forecast (host's f5 / f7), shown in the usage tooltip
fn forecast_text(fc: &Value, at: u64) -> String {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    if fc["cap"].is_null() { "なし（上限を未観測）".into() } else if fc["eta"].is_null() { "なし（直近1時間は消費なし）".into() }
    else if n(&fc["eta"]) <= at { "上限に達しています".into() } else if fc["reaches"] == true { format!("約{}後に尽きる見込み", fmt_span(n(&fc["eta"]) - at)) } else { "この枠では尽きない見込み".into() }
}
/// days since 1970-01-01 -> (year, month, day), civil arithmetic (no dependency, no locale).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468; let era = z.div_euclid(146_097); let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
/// epoch seconds -> the PC's local clock, "14:32" (same day) or "11/29 14:32". Local records only; no network.
fn fmt_clock(epoch: u64) -> String {
    let ft = FILETIME { dwLowDateTime: ((epoch + 11_644_473_600) * 10_000_000) as u32, dwHighDateTime: (((epoch + 11_644_473_600) * 10_000_000) >> 32) as u32 };
    let mut local = FILETIME::default();
    if unsafe { FileTimeToLocalFileTime(&ft, &mut local) }.is_err() { return "--:--".into(); }
    let secs = (((local.dwHighDateTime as u64) << 32) | local.dwLowDateTime as u64) / 10_000_000;
    let local_epoch = secs.saturating_sub(11_644_473_600); let days = (local_epoch / 86_400) as i64; let rem = local_epoch % 86_400;
    let (_, mo, d) = civil_from_days(days);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|x| x.as_secs()).unwrap_or(0);
    if now / 86_400 == days as u64 { format!("{:02}:{:02}", rem / 3600, rem % 3600 / 60) }
    else { format!("{mo}/{d} {:02}:{:02}", rem / 3600, rem % 3600 / 60) }
}
/// prod21: one window's gauge model. `scale` is that window's denominator: a limit observed at a real stop
/// (usage-caps.json) when one exists, otherwise the calibrated ceiling for that window (prod38). The windows
/// no longer share one ceiling; the exact figures stay in the tooltip.
#[derive(Clone, Debug, PartialEq)]
struct UsageGauge { label: &'static str, window: u64, used: u64, scale: u64, cap: Option<u64>, main: u64, sub: u64,
    inp: u64, out: u64, cw: u64, cr: u64, eta: Option<u64>, reaches: bool, at: u64, start: u64 }
impl UsageGauge { #[cfg(test)] fn clone_for_test(&self) -> UsageGauge { self.clone() } }
/// The two window gauges (5 h / week), or empty before the host's first aggregate. Display only: the numbers
/// the host aggregated (usage.rs) are untouched; only the shape is drawn in the sidebar.
fn usage_gauges(u: &Value) -> Vec<UsageGauge> {
    if u.is_null() || u.get("w5").is_none() { return vec![]; }
    let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
    use hachiware::usage::{CAL_W5, CAL_W7, D7, H5};
    [("5時間", "w5", "f5", "s5", H5, CAL_W5), ("週間", "w7", "f7", "s7", D7, CAL_W7)].iter().map(|(label, k, fk, sk, window, cal)| {
        let (w, f) = (&u[*k], &u[*fk]); let cap = f["cap"].as_u64().filter(|c| *c > 0);
        let scale = hachiware::usage::gauge_scale(cap, *cal);
        // prod58: the official percentage wins; the bar and the hover keep working in used/scale terms, so express it in that unit
        let used = match u["off"][*k]["pct"].as_f64() { Some(p) if scale > 0 => (p.max(0.0) * scale as f64 / 100.0).round() as u64, _ => n(w, "total") };
        UsageGauge { label, window: *window, used, scale, cap,
            main: n(&u["split"][*k], "main"), sub: n(&u["split"][*k], "sub"),
            inp: n(w, "in"), out: n(w, "out"), cw: n(w, "cache_w"), cr: n(w, "cache_r"),
            eta: f["eta"].as_u64(), reaches: f["reaches"] == true, at: n(u, "at"), start: n(&u["win"], sk) }
    }).collect()
}
/// Where the "runs out at this pace" marker sits over a gauge (0 = now/left, 1 = the window's end/right).
/// Only a forecast that actually reaches the cap inside the window gets a marker; no observed cap = none.
fn usage_marker(g: &UsageGauge) -> Option<f32> {
    g.cap?; let eta = g.eta?; if !g.reaches { return None; }
    // fixed grid cell (prod42): position along the cell = (eta - cell start) / cell length
    Some((eta.saturating_sub(g.start) as f64 / g.window as f64).clamp(0.0, 1.0) as f32)
}
/// Hover text for the usage block: the exact totals, the four-way breakdown, the main/sub split and the forecast.
/// The sidebar face itself carries no token figures (prod21: gauges only).
/// prod48 (user decision): a usage bar's hover says ONE thing - the current percentage (used / the bar's denominator, the same ratio the bar draws). No token counts, no ceiling, no explanation.
fn usage_pct(g: &UsageGauge) -> String {
    if g.scale == 0 || g.used == 0 { return "0%".into(); }
    let p = g.used as f64 * 100.0 / g.scale as f64; if p < 0.5 { "<1%".into() } else { format!("{}%", p.round() as u64) }
}
/// the legacy one-bubble form (word themes' footer block): one line per bar, label + percentage
fn usage_tip(u: &Value) -> Option<String> {
    let gs = usage_gauges(u); if gs.is_empty() { return None; }
    Some(gs.iter().map(|g| format!("{} {}", g.label, usage_pct(g))).collect::<Vec<_>>().join("
"))
}
/// (x, y) of the caret = the leading edge of text position `pos` (UTF-16 units) inside a laid-out text; (0, 0) if DirectWrite cannot say.
unsafe fn caret_in(l: &IDWriteTextLayout, pos: u32) -> (f32, f32) {
    let (mut x, mut y) = (0.0f32, 0.0f32); let mut hm = DWRITE_HIT_TEST_METRICS::default();
    if l.HitTestTextPosition(pos, false, &mut x, &mut y, &mut hm).is_err() { return (0.0, 0.0); } (x, y)
}
fn short_path(p: &str, max: usize) -> String { let n = p.chars().count(); if n <= max { p.to_string() } else { format!("…{}", p.chars().skip(n - (max - 1)).collect::<String>()) } }
/// prod24 (user decision): the "--advisor … 付けていません" warning is no longer drawn under the chat heading. Only the
/// view changed: host.rs still probes --advisor, omits it and keeps the note on the session. Any other notice (e.g. the
/// restored-session hint) keeps rendering as before.
fn head_note(note: &str) -> Option<&str> { if note.is_empty() || note.starts_with("--advisor") { None } else { Some(note) } }
fn inside(r: &D2D_RECT_F, x: f32, y: f32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }
/// which action a click at (x,y) means, given the regions of the current frame. Shared by the window's WM_LBUTTONDOWN
/// and the offscreen --click hook, so a test exercises exactly what the mouse would do.
/// prod33: where a click goes. While the font list is open ONLY its own hits (rows, body, the close-eater) may answer, whatever order the table is in, so no settings row behind it can take the click.
fn click_at(hits: &[Hit], picking: bool, x: f32, y: f32) -> Option<Act> {
    // prod95: the keybinding list is an overlay like the font list: nothing behind it may take its click.
    if picking && hits.iter().any(|h| matches!(h.a, Act::KeyRow(_) | Act::KeyResetAll | Act::KeyClose)) {
        hits.iter().find(|hh| matches!(hh.a, Act::KeyRow(_) | Act::KeyResetAll | Act::KeyClose | Act::Nop) && inside(&hh.r, x, y)).map(|hh| hh.a.clone())
    } else if picking { hits.iter().find(|hh| matches!(hh.a, Act::PickFont(_) | Act::FontClose | Act::Nop | Act::SetRow(_) | Act::SetClose | Act::Ed(_)) && inside(&hh.r, x, y)).map(|hh| hh.a.clone()) } else { hit_at(hits, x, y) }
}
/// prod45: the session card under a point (for the right click), whatever small button lies on top of it
fn card_at(hits: &[Hit], x: f32, y: f32) -> Option<u32> { hits.iter().find_map(|hh| match hh.a { Act::Select(i) if inside(&hh.r, x, y) => Some(i), _ => None }) }
/// prod47: where a hover bubble hangs. A session card's bubble sits just under the card, so it never covers the conversation-summary box beside the pane; everything else keeps the pointer's place.
fn tip_anchor(hits: &[Hit], act: Option<&Act>, x: f32, y: f32) -> (f32, f32) {
    if let Some(Act::Select(id)) = act { if let Some(r) = hits.iter().find(|hh| matches!(hh.a, Act::Select(i) if i == *id)).map(|hh| hh.r) { return (r.left + 4.0, r.bottom - 16.0); } }
    (x, y)
}
fn hit_at(hits: &[Hit], x: f32, y: f32) -> Option<Act> { hits.iter().find(|hh| inside(&hh.r, x, y)).map(|hh| hh.a.clone()) }

// ---------------------------------------------------------------- prod105: selecting chat text with the mouse
// The selection lives in CONTENT coordinates (block index, UTF-16 offset), never in pixels, so scrolling, new messages and streaming
// text do not move it. The text of a block comes from `block_text` (the very string the layout is built from), so a copy never
// depends on what the last frame happened to show. The streaming text is the virtual block `blocks.len()` (that is where the finished message lands).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)] struct Pos(usize, u32);
#[derive(Clone, Copy)] struct Sel { sid: u32, a: Pos, f: Pos, down: bool }
/// one drawn text run of the last frame: what a pointer position can be turned back into
struct TRun { key: usize, lay: IDWriteTextLayout, ox: f32, oy: f32, h: f32, len: u32 }
thread_local! { static RUNS: std::cell::RefCell<(Vec<TRun>, Option<(f32, f32, f32, f32)>)> = std::cell::RefCell::new((Vec::new(), None)); } // (runs top to bottom, the reading area l,t,r,b)
// prod114: Markdown in the assistant's text. The layout, the selection and the copy all use the DISPLAYED text (markers removed); `MD_COLS` is how many mono cells the last frame's column held (tables are cut to it)
thread_local! { static MD_COLS: std::cell::Cell<usize> = std::cell::Cell::new(80); }
fn asst_md(t: &str) -> hachiware::md::Md { hachiware::md::render(&hachiware::orch::strip(t), MD_COLS.with(|c| c.get())) } // prod120: the delegation block is an internal detail, never shown
fn tool_body(raw: &str, result: Option<&str>) -> String { format!("{raw}\n── 結果 ──\n{}", result.unwrap_or("(実行中…)")).chars().take(3000).collect() }
fn perm_text(tool: &str, input: &str, rule: Option<&str>) -> String { format!("承認が必要です: {tool}\n{input}{}", rule.map(|r| format!("\nルール候補: {r}")).unwrap_or_default()) }
/// the text a block shows as one selectable run (None: nothing to select, e.g. a folded tool row)
fn block_text(b: &Blk) -> Option<String> {
    match b { Blk::Asst(t) => Some(asst_md(t).text), Blk::User(t) | Blk::Info(t, _) => Some(t.clone()),
        Blk::Tool { raw, result, open: true, .. } => Some(tool_body(raw, result.as_deref())),
        Blk::Perm { tool, input, rule, .. } => Some(perm_text(tool, input, rule.as_deref())), _ => None }
}
fn sel_src(s: &Sess, key: usize) -> Option<String> {
    if key < s.blocks.len() { block_text(&s.blocks[key]) } else if key == s.blocks.len() && !s.partial.is_empty() { Some(asst_md(&s.partial).text) } else { None }
}
/// prod116: the raw code of fence #i of chat block `key` (key == blocks.len() = the streaming partial). Only a CLOSED fence is in
/// `Md::fences`, so an unfinished one can never be copied half-way.
fn fence_text(s: &Sess, key: usize, i: usize) -> Option<String> {
    let src = if key < s.blocks.len() { match &s.blocks[key] { Blk::Asst(t) => t.clone(), _ => return None } }
        else if key == s.blocks.len() && !s.partial.is_empty() { s.partial.clone() } else { return None };
    let md = asst_md(&src); let &(a, b) = md.fences.get(i)?; Some(utf16_slice(&md.text, a, b))
}
fn utf16_slice(t: &str, a: u32, b: u32) -> String { let u: Vec<u16> = t.encode_utf16().collect(); let (a, b) = ((a as usize).min(u.len()), (b as usize).min(u.len())); if a >= b { String::new() } else { String::from_utf16_lossy(&u[a..b]) } }
/// the text between two positions (either order); blocks are joined by a blank line, offsets past the end are clamped
fn sel_extract(s: &Sess, a: Pos, f: Pos) -> String {
    let (lo, hi) = if a <= f { (a, f) } else { (f, a) };
    let mut parts = Vec::new();
    for key in lo.0..=hi.0.min(s.blocks.len()) {
        let Some(t) = sel_src(s, key) else { continue };
        let n = t.encode_utf16().count() as u32;
        let mut p = utf16_slice(&t, if key == lo.0 { lo.1 } else { 0 }, if key == hi.0 { hi.1 } else { n });
        if key >= s.blocks.len() || matches!(s.blocks[key], Blk::Asst(_)) { p = hachiware::md::copy_plain(&p); } // prod114: no table rules / bars in the copy
        if !p.is_empty() { parts.push(p); }
    }
    parts.join("\n\n")
}
/// what Ctrl+C copies from the conversation: the selection of the open session, if it holds any text
fn sel_copy_text(m: &Model) -> Option<String> {
    let sel = m.sel?; if Some(sel.sid) != m.cur { return None; }
    let t = sel_extract(m.sessions.get(&sel.sid)?, sel.a, sel.f); (!t.is_empty()).then_some(t)
}
/// the chat text position under (x,y) in logical px. A gap between messages snaps to the end of the one above; above / below everything, to the first / last run.
unsafe fn sel_pos_at(x: f32, y: f32) -> Option<Pos> {
    RUNS.with(|r| { let r = r.borrow(); let runs = &r.0; runs.first()?;
        let mut prev: Option<&TRun> = None;
        for t in runs {
            if y < t.oy { return Some(match prev { Some(p) => Pos(p.key, p.len), None => Pos(t.key, 0) }); }
            if y <= t.oy + t.h {
                let (mut trail, mut ins, mut hm) = (windows::core::BOOL(0), windows::core::BOOL(0), DWRITE_HIT_TEST_METRICS::default());
                if t.lay.HitTestPoint(x - t.ox, y - t.oy, &mut trail, &mut ins, &mut hm).is_err() { return Some(Pos(t.key, 0)); }
                return Some(Pos(t.key, (hm.textPosition + if trail.as_bool() { hm.length } else { 0 }).min(t.len)));
            }
            prev = Some(t);
        }
        prev.map(|p| Pos(p.key, p.len)) })
}
fn sel_ok(m: &Model) -> bool { m.cur.is_some() && m.set.is_none() && m.arch.is_none() && !m.picking() && m.menu.is_none() && m.card_menu.is_none() && !m.agent_menu && !(m.board && !m.board_drawer) }
/// button down at (x,y): starts a selection when the point is in the reading area. Returns whether one started (the window then captures the mouse).
unsafe fn sel_down(m: &mut Model, x: f32, y: f32) -> bool {
    m.sel = None;
    let area = RUNS.with(|r| r.borrow().1);
    let Some((l, t, r, b)) = area else { return false };
    if !sel_ok(m) || x < l || x > r || y < t || y > b { return false; }
    let (Some(sid), Some(p)) = (m.cur, sel_pos_at(x, y)) else { return false };
    m.sel = Some(Sel { sid, a: p, f: p, down: true }); m.focus = Focus::Chat; m.dirty = true; true
}
/// pointer moved while the button is held: the far end follows; past the top / bottom edge the conversation scrolls on each move
unsafe fn sel_move(m: &mut Model, x: f32, y: f32) {
    let Some(sel) = m.sel.filter(|s| s.down) else { return };
    let area = RUNS.with(|r| r.borrow().1);
    if let (Some((_, t, _, b)), Some(s)) = (area, m.sessions.get_mut(&sel.sid)) { if y < t { s.scroll += 24.0; } else if y > b { s.scroll = (s.scroll - 24.0).max(0.0); } }
    if let Some(p) = sel_pos_at(x, y) { if let Some(s) = m.sel.as_mut() { s.f = p; } }
    m.dirty = true;
}
/// button up: a plain click (nothing dragged) leaves no selection
fn sel_up(m: &mut Model) {
    if let Some(s) = m.sel.as_mut().filter(|s| s.down) { s.down = false; if s.a == s.f { m.sel = None; } m.dirty = true; }
}
// ---------------------------------------------------------------- prod143: selecting text on the live terminal screen
// The selection itself belongs to libghostty (it follows output, scrolling and reflow); here is only the pointer gesture.
#[derive(Clone, Copy)] struct TSel { tid: u32, at: (u16, u16), px: f32, py: f32, down: bool, on: bool } // on = dragged far enough to have selected something
const SCROLLBACK_LINES: usize = 10_000; const SCROLLBACK_BYTES: usize = 32 << 20; // prod144, per pane
fn new_pane_term(cols: u16, rows: u16) -> Term { let t = Term::new(cols, rows); t.set_scrollback(SCROLLBACK_BYTES, SCROLLBACK_LINES); t }
/// prod144: one wheel turn at (x,y), `notches` > 0 = up. None = the pointer is on no live pane (the chat scrolls as before).
/// Some(bytes) = the pane took it; `bytes` go to its shell (mouse report / arrow keys), empty when only the history moved.
fn term_wheel(m: &mut Model, x: f32, y: f32, notches: f32, shift: bool) -> Option<(u32, Vec<u8>)> {
    let a = TAREAS.with(|a| a.borrow().iter().find(|a| x >= a.1 - 8.0 && x < a.3 + 8.0 && y >= a.2 - 26.0 && y < a.4 + 6.0).copied())?; // the whole pane, header and margins included
    if !sel_ok(m) { return None; }
    let t = &m.terms.get(&a.0)?.term;
    let (report, alt) = (!shift && t.mouse_tracking(), !shift && t.alternate_screen());
    // a program gets one report per notch, everything else 3 rows / 3 arrows; touchpads send fractions, so the rest is carried over
    let carry = if m.wheel.0 == a.0 { m.wheel.1 } else { 0.0 };
    let sum = carry + notches * if report { 1.0 } else { 3.0 };
    let steps = sum.trunc() as isize;
    m.wheel = (a.0, sum - steps as f32);
    if steps == 0 { return Some((a.0, vec![])); }
    let (up, n) = (steps > 0, steps.unsigned_abs().min(100));
    if report {
        let one = t.wheel_report(up, area_cell(&a, x, y));
        if !one.is_empty() { return Some((a.0, one.repeat(n))); }
    }
    if alt { return Some((a.0, (if up { b"\x1b[A" } else { b"\x1b[B" }).repeat(n))); }
    // a press that has not moved yet is only a screen cell: pin it to its text before the rows move under it
    if let Some(s) = m.tsel.as_mut().filter(|s| s.down && !s.on && s.tid == a.0) { s.on = t.select(s.at, s.at); }
    t.scroll_rows(-steps); m.dirty = true;
    term_sel_move(m, x, y); // a drag in progress reaches on into the rows just revealed
    Some((a.0, vec![]))
}
/// input really goes to the shell: the selection ends and the view returns to the newest line
fn term_to_bottom(m: &mut Model, tid: u32) { term_sel_clear(m); if let Some(t) = m.terms.get(&tid) { t.term.scroll_bottom(); } m.dirty = true; }
/// after output: once the selected rows have left the history the library puts the band on unrelated text - drop the band (the kept copy stays)
fn term_sel_check(m: &mut Model, tid: u32) {
    let Some(s) = m.tsel.filter(|s| s.on && !s.down && s.tid == tid) else { return };
    if let Some(t) = m.terms.get(&s.tid) { if t.term.selection_text().is_some_and(|now| now != m.tsel_text) { t.term.clear_selection(); } }
}
/// (tid, text area l,t,r,b, cell w,h) of every LIVE pane of the last frame
type TArea = (u32, f32, f32, f32, f32, f32, f32);
thread_local! { static TAREAS: std::cell::RefCell<Vec<TArea>> = std::cell::RefCell::new(Vec::new()); }
fn term_area(tid: u32) -> Option<TArea> { TAREAS.with(|a| a.borrow().iter().find(|a| a.0 == tid).copied()) }
fn area_cell(a: &TArea, x: f32, y: f32) -> (u16, u16) { (((x - a.1) / a.5).floor().max(0.0) as u16, ((y - a.2) / a.6).floor().max(0.0) as u16) } // the far edge is clamped by the Term
fn term_sel_clear(m: &mut Model) { if m.tsel.take().is_some() { m.dirty = true; } for t in m.terms.values() { t.term.clear_selection(); } }
/// button down at (x,y): a drag may start when the point is on a live pane's text. The window then captures the mouse.
fn term_sel_down(m: &mut Model, x: f32, y: f32) -> bool {
    term_sel_clear(m);
    let Some(a) = TAREAS.with(|a| a.borrow().iter().find(|a| x >= a.1 && x < a.3 && y >= a.2 && y < a.4).copied()) else { return false };
    if !sel_ok(m) { return false; }
    m.sel = None; m.focus = Focus::Term(a.0); m.tsel = Some(TSel { tid: a.0, at: area_cell(&a, x, y), px: x, py: y, down: true, on: false }); m.dirty = true; true
}
fn term_sel_move(m: &mut Model, x: f32, y: f32) {
    let Some(mut sel) = m.tsel.filter(|s| s.down) else { return };
    let (Some(a), Some(t)) = (term_area(sel.tid), m.terms.get(&sel.tid)) else { return };
    let c = area_cell(&a, x, y);
    if sel.on { if !t.term.extend_selection(c) { return; } } else if (x - sel.px).abs() >= a.5 / 2.0 || (y - sel.py).abs() >= a.6 / 2.0 { /* half a cell of travel: a shaky click selects nothing */ sel.on = t.term.select(sel.at, c); } else { return; }
    m.tsel_text = t.term.selection_text().unwrap_or_default(); // kept now: once the rows fall out of the scrollback the library hands back other text
    m.tsel = Some(sel); m.dirty = true;
}
/// button up: a click that dragged nothing leaves no selection
fn term_sel_up(m: &mut Model) { if let Some(s) = m.tsel.as_mut() { s.down = false; if !s.on { m.tsel = None; } } }
/// the pane whose selection Ctrl+C would copy: focused, live, of the open session. Scrolled off screen still counts: output must not turn a copy into an interrupt
fn term_selected(m: &Model) -> Option<u32> {
    let Focus::Term(tid) = m.focus else { return None };
    let t = m.terms.get(&tid)?;
    (sel_ok(m) && m.cur == Some(t.sid) && t.view.is_none() && m.tsel.is_some_and(|s| s.on && s.tid == tid)).then_some(tid)
}
/// Ctrl+C / Ctrl+Shift+C on a focused pane. None = not ours (Ctrl+C then reaches the shell as the interrupt);
/// Some(text) = the press is consumed and nothing goes to the shell; `text` is what to put on the clipboard.
fn term_copy_key(m: &mut Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool, repeat: bool) -> Option<Option<String>> {
    if !ctrl || alt || vk != VIRTUAL_KEY(b'C' as u16) || !matches!(m.focus, Focus::Term(_)) || !sel_ok(m) { return None; }
    if term_selected(m).is_some() {
        let text = std::mem::take(&mut m.tsel_text);
        term_sel_clear(m); m.copy_held = true; m.dirty = true;
        return Some(Some(text).filter(|t| !t.is_empty()));
    }
    if repeat && m.copy_held { return Some(None); } // the key that copied is still held: its repeats must not interrupt
    m.copy_held = false;
    shift.then_some(None) // Ctrl+Shift+C never reaches the shell
}
/// one WM_CHAR for a focused pane -> the bytes for the shell (None: the KEYDOWN already consumed this press)
fn term_char(m: &mut Model, c: char) -> Option<Vec<u8>> {
    if m.eat_char.take() == Some(c) { return None; }
    if let Focus::Term(tid) = m.focus { term_to_bottom(m, tid); }
    Some(if c == '\u{8}' { vec![0x7f] } else { c.to_string().into_bytes() })
}
/// short name for an action, used by --dump-hits and --click output so scripts can assert on it
fn act_label(a: &Act) -> String {
    match a {
        Act::Select(i) => format!("select {i}"), Act::New => "new".to_string(), Act::AgentMenu => "agent_menu".to_string(), Act::NewMk(i) => format!("new_mk {i}"), Act::NewAgy(id) => format!("new_agy {}", if id.is_empty() { "-" } else { id }), Act::NewPerm(i) => format!("new_perm {i}"), Act::NewOrchTog => "new_orch_tog".to_string(), Act::NewEff(i) => format!("new_eff {i}"), Act::NewGo => "new_go".to_string(), Act::NewOrch => "new_orch".to_string(), Act::Kill(i) => format!("kill {i}"), Act::Resume(i) => format!("resume {i}"), Act::Drop(i) => format!("drop {i}"), Act::Archive(i) => format!("archive {i}"), Act::JumpUnread => "jump_unread".to_string(), Act::Unqueue(i, n) => format!("unqueue {i} {n}"),
        Act::Open(t, _) => format!("open {t}"), Act::BlockPrev(t) => format!("block_prev {t}"), Act::BlockNext(t) => format!("block_next {t}"), Act::BlockCopy(t) => format!("block_copy {t}"), Act::BlockLive(t) => format!("block_live {t}"), Act::MdCopy(sid, key, i) => format!("md_copy {sid} {key} {i}"),
        Act::OpenTerm => "open_term".to_string(), Act::Tool(_, _) => "tool".to_string(), Act::Answer(..) => "answer".to_string(),
        Act::AnswerAlways(..) => "answer_always".to_string(), Act::FocusChat => "focus_chat".to_string(), Act::Send => "send".to_string(), Act::NoticeCopy => "notice_copy".to_string(), Act::NoticeClose => "notice_close".to_string(), Act::AskYes => "ask_yes".to_string(), Act::AskNo => "ask_no".to_string(), Act::OpenLogs => "open_logs".to_string(), Act::CardMenu(i) => format!("card_menu {i}"), Act::Fork(i) => format!("fork {i}"), Act::OpenWorkdir => "open_workdir".to_string(), Act::EffortMenu(i) => format!("effort_menu {i}"), Act::PickFont(i) => format!("pick_font {i}"), Act::FontClose => "font_close".to_string(), Act::Mic => "mic".to_string(),
        Act::FocusTerm(t) => format!("focus_term {t}"), Act::CloseTerm(t) => format!("close_term {t}"),
        Act::WinMin => "win_min".to_string(), Act::WinMax => "win_max".to_string(), Act::WinClose => "win_close".to_string(),
        Act::ArchOpen => "arch_open".to_string(), Act::ArchShut => "arch_shut".to_string(), Act::ArchSearch => "arch_search".to_string(), Act::ArchSidePick(i) => format!("arch_side_pick {i}"), Act::ArchClose => "arch_close".to_string(), Act::ArchPick(i) => format!("arch_pick {i}"), Act::ArchBack => "arch_back".to_string(), Act::ArchNew(_) => "arch_new".to_string(), Act::Scene => "scene".to_string(), Act::Panel(i) => format!("panel {i}"), Act::Ed(i) => format!("ed {i}"), Act::SetOpen => "set_open".to_string(), Act::SetClose => "set_close".to_string(), Act::SetRow(i) => format!("set_row {i}"), Act::ModelMenu(i) => format!("model_menu {i}"), Act::MenuClose => "menu_close".to_string(), Act::PickModel(i, v) => format!("pick_model {i} {v}"), Act::PickEffort(i, v) => format!("pick_effort {i} {v}"), Act::PickPerm(i, v) => format!("pick_perm {i} {v}"), Act::Usage => "usage".to_string(), Act::UsageBar(i) => format!("usage_bar {i}"), Act::Divider => "divider".to_string(), Act::BandCwd(i) => format!("band_cwd {i}"), Act::BandBranch(i) => format!("band_branch {i}"), Act::BandPerm(i) => format!("band_perm {i}"), Act::Nop => "nop".to_string(), Act::Mascot => "mascot".to_string(), Act::Jump(i) => format!("jump {i}"),
        Act::KeyOpen => "key_open".to_string(), Act::KeyRow(i) => format!("key_row {i}"), Act::KeyResetAll => "key_reset_all".to_string(), Act::KeyClose => "key_close".to_string(),
        Act::FindField(i) => format!("find_field {i}"), Act::FindNext => "find_next".to_string(), Act::FindPrev => "find_prev".to_string(),
        Act::FindOne => "find_one".to_string(), Act::FindAll => "find_all".to_string(), Act::FindClose => "find_close".to_string(),
        Act::BoardToggle => "board_toggle".to_string(), Act::BoardPin => "board_pin".to_string(), Act::BoardPick(i) => format!("board_pick {i}"), Act::BoardClose => "board_close".to_string(), Act::BoardDone(i) => format!("board_done {i}"),
    }
}
fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F { D2D_RECT_F { left: l, top: t, right: r, bottom: b } }

impl G {
    unsafe fn new() -> G { G::with(&Value::Null) }
    /// `cfg` = the host config (ui_font / mono_font keys); Null = built-in defaults (offscreen drivers)
    unsafe fn with(cfg: &Value) -> G {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
        let mk = |f: PCWSTR, wt: DWRITE_FONT_WEIGHT, px: f32| dw.CreateTextFormat(f, None, wt, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px, w!("ja-jp")).unwrap();
        // monospace font (terminal pane, small labels, code); HACHIWARE_MONO_FONT overrides it for font comparison samples
        let has = |n: &str| font_exists(&dw, n);
        let mname: Vec<u16> = resolve_font(proto::env("MONO_FONT"), cfg["mono_font"].as_str().unwrap_or(""), DEF_MONO_FONT, &has).encode_utf16().chain(Some(0)).collect();
        let monof = PCWSTR(mname.as_ptr());
        let tf = mk(monof, DWRITE_FONT_WEIGHT_NORMAL, 16.0);
        let m: Vec<u16> = "M".encode_utf16().collect();
        let mut tm = DWRITE_TEXT_METRICS::default();
        dw.CreateTextLayout(&m, &tf, 1000.0, 1000.0).unwrap().GetMetrics(&mut tm).unwrap();
        // UI font is overridable for side-by-side comparison (HACHIWARE_UI_FONT); default chosen in report-prod2.md
        let name: Vec<u16> = resolve_font(proto::env("UI_FONT"), cfg["ui_font"].as_str().unwrap_or(""), DEF_UI_FONT, &has).encode_utf16().chain(Some(0)).collect();
        let sans = PCWSTR(name.as_ptr());
        let ui = mk(sans, DWRITE_FONT_WEIGHT_NORMAL, 15.0);
        let _ = ui.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, 25.0, 19.0);
        G { ui, ui_b: mk(sans, DWRITE_FONT_WEIGHT_BOLD, 14.5), ui_s: mk(sans, DWRITE_FONT_WEIGHT_NORMAL, 12.0), ui_h: mk(sans, DWRITE_FONT_WEIGHT_BOLD, 18.0),
            mono: mk(monof, DWRITE_FONT_WEIGHT_NORMAL, 13.0), mono_s: mk(monof, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
            tf_b: mk(monof, DWRITE_FONT_WEIGHT_BOLD, 16.0), tf, cw: tm.widthIncludingTrailingWhitespace.round(), ch: tm.height.ceil(), mono_name: mname.clone(), d2d, dw }
    }
    unsafe fn lay(&self, s: &str, f: &IDWriteTextFormat, w: f32) -> IDWriteTextLayout {
        let u: Vec<u16> = s.encode_utf16().collect();
        self.dw.CreateTextLayout(&u, f, w.max(10.0), 100000.0).unwrap()
    }
    /// prod114: bold / italic / mono ranges of a Markdown text onto its layout
    unsafe fn md_style(&self, l: &IDWriteTextLayout, md: &hachiware::md::Md) {
        use hachiware::md::St;
        let u: Vec<u16> = md.text.encode_utf16().collect(); let l1 = l.cast::<IDWriteTextLayout1>().ok();
        let mw = self.width(&self.lay("M", &self.mono, 200.0));
        for &(a, b, st) in &md.spans { let r = DWRITE_TEXT_RANGE { startPosition: a, length: b - a };
            match st {
                St::Bold => { let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, r); }
                St::Italic => { let _ = l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r); }
                St::Head => { let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, r); let _ = l.SetFontSize(16.5, r); }
                St::Block => { if let Some(l1) = &l1 { // every wide character takes exactly 2 mono cells (the fallback font's own widths differ), so table columns line up
                        for (x, y) in hachiware::md::wide_ranges(&String::from_utf16_lossy(&u[a as usize..b as usize])) { let _ = l1.SetCharacterSpacing(0.0, 0.0, 2.0 * mw, DWRITE_TEXT_RANGE { startPosition: a + x, length: y - x }); } }
                    let _ = l.SetFontFamilyName(PCWSTR(self.mono_name.as_ptr()), r); let _ = l.SetFontSize(13.0, r); }
                St::Code => { let _ = l.SetFontFamilyName(PCWSTR(self.mono_name.as_ptr()), r); let _ = l.SetFontSize(13.0, r); }
            } }
    }
    unsafe fn height(&self, l: &IDWriteTextLayout) -> f32 { let mut tm = DWRITE_TEXT_METRICS::default(); l.GetMetrics(&mut tm).unwrap(); tm.height }
    unsafe fn width(&self, l: &IDWriteTextLayout) -> f32 { let mut tm = DWRITE_TEXT_METRICS::default(); l.GetMetrics(&mut tm).unwrap(); tm.widthIncludingTrailingWhitespace }
}

/// Everything below draws one frame onto any render target (HWND or WIC bitmap) and records clickable regions.
struct Frame<'a> { th: &'a Theme, g: &'a G, rt: &'a ID2D1RenderTarget, br: ID2D1SolidColorBrush, hits: Vec<Hit>, ime: (i32, i32), caret: std::cell::Cell<Option<(f32, f32)>>, term_want: Vec<(u32, u16, u16)>, chrome: Chrome, scene: Scene, now: u64, rail: Option<Rail>, usage_r: Option<D2D_RECT_F> }
/// prod19 #6: the chat's turn starts of the last frame (content y of each user turn, total/view heights) - Alt+Up/Down and the rail read it.
#[derive(Clone, Default)] struct Rail { starts: Vec<f32>, titles: Vec<String>, total: f32, view: f32, top_y: f32, x: f32, y0: f32, y1: f32 }
impl Frame<'_> {
    unsafe fn fill(&self, r: D2D_RECT_F, c: u32) { self.br.SetColor(&rgb(c)); self.rt.FillRectangle(&r, &self.br); }
    unsafe fn round(&self, r: D2D_RECT_F, c: u32, rad: f32) { self.br.SetColor(&rgb(c)); self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &self.br); }
    unsafe fn text(&self, l: &IDWriteTextLayout, x: f32, y: f32, c: u32) { self.br.SetColor(&rgb(c)); self.rt.DrawTextLayout(windows_numerics::Vector2 { X: x, Y: y }, l, &self.br, D2D1_DRAW_TEXT_OPTIONS_NONE); }
    /// single line, clipped to `r`
    unsafe fn line(&self, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: u32) {
        let l = self.g.lay(s, f, 100000.0); let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        self.rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); self.text(&l, r.left, r.top, c); self.rt.PopAxisAlignedClip();
    }
    unsafe fn dot(&self, x: f32, y: f32, rad: f32, c: u32) { self.br.SetColor(&rgb(c)); self.rt.FillEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: x, Y: y }, radiusX: rad, radiusY: rad }, &self.br); }
    unsafe fn outline(&self, r: D2D_RECT_F, c: u32, rad: f32, wd: f32) { self.br.SetColor(&rgb(c)); self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &self.br, wd, None); }
    // ---- shape primitives: Look::Frame cuts corners (chamfer), the others round them
    unsafe fn geo_chamfer(&self, r: D2D_RECT_F, c: f32) -> ID2D1PathGeometry {
        let geo = self.g.d2d.CreatePathGeometry().unwrap(); let sink = geo.Open().unwrap();
        let v = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        let p = [v(r.left + c, r.top), v(r.right - c, r.top), v(r.right, r.top + c), v(r.right, r.bottom - c), v(r.right - c, r.bottom), v(r.left + c, r.bottom), v(r.left, r.bottom - c), v(r.left, r.top + c)];
        sink.BeginFigure(p[0], D2D1_FIGURE_BEGIN_FILLED); for q in &p[1..] { sink.AddLine(*q); } sink.EndFigure(D2D1_FIGURE_END_CLOSED); sink.Close().unwrap(); geo
    }
    unsafe fn fshape(&self, r: D2D_RECT_F, c: u32, rad: f32, alpha: f32) {
        if self.th.dot { return; } // dot look: nothing is filled
        self.br.SetColor(&rgb(c)); self.br.SetOpacity(alpha);
        if self.th.look == Look::Frame { self.rt.FillGeometry(&self.geo_chamfer(r, rad), &self.br, None); }
        else { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &self.br); }
        self.br.SetOpacity(1.0);
    }
    /// dotted rectangle outline: DOT px squares every PITCH px, spread evenly so all four corners carry a dot
    unsafe fn dotrect(&self, r: D2D_RECT_F, c: u32) {
        self.br.SetColor(&rgb(c));
        let (l, t) = (r.left.round(), r.top.round()); let (rr, b) = ((r.right - DOT).round(), (r.bottom - DOT).round());
        let run = |a: f32, z: f32| -> Vec<f32> { let n = (((z - a) / PITCH).round() as i32).max(1); (0..=n).map(|i| (a + (z - a) * i as f32 / n as f32).round()).collect() };
        // prod32 (trial): big frames drop each corner down a dot-stair (corner dot out, one diagonal dot in); small frames / icons stay square
        let st = STAIR_CORNERS && rr - l >= 5.0 * PITCH && b - t >= 5.0 * PITCH; let k = if st { 2.0 * PITCH } else { 0.0 };
        for x in run(l + k, rr - k) { for y in [t, b] { self.rt.FillRectangle(&rect(x, y, x + DOT, y + DOT), &self.br); } }
        for y in run(t + k, b - k) { for x in [l, rr] { self.rt.FillRectangle(&rect(x, y, x + DOT, y + DOT), &self.br); } }
        if st { for (x, y) in [(l + PITCH, t + PITCH), (rr - PITCH, t + PITCH), (l + PITCH, b - PITCH), (rr - PITCH, b - PITCH)] { self.rt.FillRectangle(&rect(x, y, x + DOT, y + DOT), &self.br); } }
    }
    /// dotted horizontal / vertical rule
    unsafe fn dotrule(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: u32) {
        self.br.SetColor(&rgb(mix(c, if is_light(self.th.bg) { 0 } else { 0xffffff }, 0.45)));
        let (dx, dy) = (x1 - x0, y1 - y0); let n = ((dx.abs().max(dy.abs())) / PITCH) as i32;
        for i in 0..=n { let (x, y) = ((x0 + dx.signum() * 0.0 + if dx != 0.0 { i as f32 * PITCH } else { 0.0 }).round(), (y0 + if dy != 0.0 { i as f32 * PITCH } else { 0.0 }).round()); self.rt.FillRectangle(&rect(x, y, x + DOT, y + DOT), &self.br); }
    }
    /// pixel-art grid: lit cells become DOT-px squares on a `pitch` lattice, top-left at (x, y)
    unsafe fn pxgrid(&self, rows: &[&str], x: f32, y: f32, pitch: f32, dot: f32, c: u32) {
        self.br.SetColor(&rgb(c));
        for (r, row) in rows.iter().enumerate() { for (i, ch) in row.bytes().enumerate() { if ch == b'X' { let (px, py) = ((x + i as f32 * pitch).round(), (y + r as f32 * pitch).round()); self.rt.FillRectangle(&rect(px, py, px + dot, py + dot), &self.br); } } }
    }
    unsafe fn pxgrid_s(&self, rows: &[String], x: f32, y: f32, pitch: f32, dot: f32, c: u32) { let v: Vec<&str> = rows.iter().map(|r| r.as_str()).collect(); self.pxgrid(&v, x, y, pitch, dot, c); }
    /// 7x7 glyph centred on (cx, cy), 3px pitch (~19px)
    /// prod50: a two-colour glyph: 'X' = `c`, 'E' = the theme's ring colour (the mug's steam, the moon's star)
    unsafe fn px_icon2(&self, ic: &[&str; 7], cx: f32, cy: f32, c: u32) {
        let (x0, y0) = (cx - 9.5, cy - 9.5);
        for (r, row) in ic.iter().enumerate() { for (i, ch) in row.bytes().enumerate() { if ch == b'X' || ch == b'E' { self.br.SetColor(&rgb(if ch == b'E' { self.th.ring } else { c })); let (px, py) = ((x0 + i as f32 * 3.0).round(), (y0 + r as f32 * 3.0).round()); self.rt.FillRectangle(&rect(px, py, px + DOT, py + DOT), &self.br); } } }
    }
    unsafe fn px_icon(&self, ic: &[&str; 7], cx: f32, cy: f32, c: u32) { self.pxgrid(ic, cx - 9.5, cy - 9.5, 3.0, DOT, c); }
    /// status lamp as a 5x5 dot pattern (shape tells the state, as in the other monochrome marks): running = solid disc,
    /// waiting = diamond (filled when a human must approve), done = ring, error = triangle
    unsafe fn lamp(&self, k: Kind, done_at: u64, cx: f32, cy: f32, pitch: f32, c: u32) {
        let moves = self.scene.moves(); let ph = anim::phase(self.now);
        let big = |g: &[&str; 7]| self.pxgrid(g, cx - 3.5 * pitch + (pitch - DOT) / 2.0, cy - 3.5 * pitch + (pitch - DOT) / 2.0, pitch, DOT, c);
        if k == Kind::Running { return big(&PULSE[if moves { (ph % 6) as usize } else { 2 }]); } // prod18 pulse; a still diamond-with-centre when the scene stops motion
        if k == Kind::Input && moves && done_at > 0 { if let Some(f) = anim::ripple_frame(self.now.saturating_sub(done_at)) { return big(&PULSE[f]); } } // prod19 #1: a few waves after a finish, then the still lamp
        if k == Kind::Approval { // prod32 (sample 06): a decision is needed = '?' (5 wide x 7 tall); off-phase of the blink leaves only its dot
            let q: [&str; 7] = if !moves || anim::approval_on(ph) { [".XXX.", "X...X", "....X", "..XX.", "..X..", ".....", "..X.."] } else { [".....", ".....", ".....", ".....", ".....", ".....", "..X.."] };
            return self.pxgrid(&q, cx - 2.5 * pitch + (pitch - DOT) / 2.0, cy - 3.5 * pitch + (pitch - DOT) / 2.0, pitch, DOT, c);
        }
        let g: [&str; 5] = match k {
            Kind::Approval => if !moves || anim::approval_on(ph) { ["..X..", ".XXX.", "XXXXX", ".XXX.", "..X.."] } else { [".....", ".....", "..X..", ".....", "....."] }, // blink: a decision is needed
            Kind::Input => ["..X..", ".X.X.", "X...X", ".X.X.", "..X.."],
            Kind::Error => ["..X..", ".X.X.", ".X.X.", "X...X", "XXXXX"],
            Kind::Limit => [".XXX.", "X...X", "X....", "X...X", ".XX.."], // a ring with dots missing: the quota ran out
            _ => [".XXX.", "X...X", "X...X", "X...X", ".XXX."],
        };
        self.pxgrid(&g, cx - 2.5 * pitch + (pitch - DOT) / 2.0, cy - 2.5 * pitch + (pitch - DOT) / 2.0, pitch, DOT, c);
    }
    unsafe fn sshape(&self, r: D2D_RECT_F, c: u32, rad: f32, wd: f32) {
        if self.th.dot { return self.dotrect(r, mix(c, if is_light(self.th.bg) { 0 } else { 0xffffff }, 0.5)); }
        self.br.SetColor(&rgb(c));
        if self.th.look == Look::Frame { self.rt.DrawGeometry(&self.geo_chamfer(r, rad), &self.br, wd, None); }
        else { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &self.br, wd, None); }
    }
    unsafe fn seg(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: u32, wd: f32) {
        self.br.SetColor(&rgb(c)); self.rt.DrawLine(windows_numerics::Vector2 { X: x0, Y: y0 }, windows_numerics::Vector2 { X: x1, Y: y1 }, &self.br, wd, None);
    }
    /// accent corner brackets on a chamfered frame
    unsafe fn brackets(&self, r: D2D_RECT_F, c: f32, col: u32) {
        let l = 16.0;
        for (x, y, dx, dy) in [(r.left, r.top, 1.0, 1.0), (r.right, r.top, -1.0, 1.0), (r.left, r.bottom, 1.0, -1.0), (r.right, r.bottom, -1.0, -1.0)] {
            self.seg(x + dx * c, y, x + dx * (c + l), y, col, 2.0);
            self.seg(x, y + dy * c, x, y + dy * (c + l), col, 2.0);
            self.seg(x + dx * c, y, x, y + dy * c, col, 2.0);
        }
    }
    fn shifted(r: D2D_RECT_F, d: f32) -> D2D_RECT_F { rect(r.left + d, r.top + d, r.right + d, r.bottom + d) }

    // ---- components (each reads th.look)
    unsafe fn panel(&self, r: D2D_RECT_F, fill: u32, border: Option<u32>) {
        let th = self.th;
        if th.dot && border == Some(th.wait) { return self.dotrect(r, th.ring); } // a pending decision: emerald ring
        match th.look {
            Look::Current => { self.fshape(r, fill, 6.0, 1.0); if let Some(b) = border { self.sshape(r, b, 6.0, 1.0); } }
            Look::Soft => {
                for (i, a) in [(8.0, 0.04), (4.0, 0.06), (1.0, 0.08)] { self.fshape(rect(r.left - i, r.top - i + 4.0, r.right + i, r.bottom + i + 4.0), th.shadow, 18.0 + i, a); }
                self.fshape(r, border.map(|b| mix(fill, b, 0.13)).unwrap_or(fill), 18.0, 1.0);
            }
            Look::Brutal => { self.fshape(Self::shifted(r, 5.0), th.shadow, 2.0, 1.0); self.fshape(r, fill, 2.0, 1.0); self.sshape(r, border.unwrap_or(th.text), 2.0, 2.0); }
            Look::Frame => { self.fshape(r, fill, 10.0, 1.0); self.sshape(r, border.unwrap_or(th.hair), 10.0, 1.0); self.brackets(r, 10.0, th.acc); }
            Look::Gilt => { if let Some(b) = border { self.fshape(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), b, 11.0, 0.08); } self.fshape(r, fill, 8.0, 1.0); self.sshape(r, border.map(|b| mix(fill, b, 0.6)).unwrap_or_else(|| mix(th.bg, 0xffffff, 0.09)), 8.0, 1.0); }
        }
    }
    unsafe fn button(&mut self, label: &str, r: D2D_RECT_F, c: u32, primary: bool, a: Act) {
        let th = self.th; let hh = r.bottom - r.top;
        if th.dot { // outline only (primary = double outline); a known button is its icon alone (prod19 #7), the hit area is the drawn cell
            let col = if c == th.acc { th.text } else { c };
            let (ic, lb) = button_icon(label);
            let r = if ic.is_none() { r } else if r.right - r.left > 60.0 { rect(r.right - 34.0, r.top, r.right, r.bottom) } else { let cx = (r.left + r.right) / 2.0; rect(cx - 17.0, r.top, cx + 17.0, r.bottom) };
            if ic.is_none() { self.dotrect(r, col); if primary { self.dotrect(rect(r.left + 4.0, r.top + 4.0, r.right - 4.0, r.bottom - 4.0), col); } } // prod23 #1: a known button is its bare icon (no dotted frame around it); only a word button keeps the frame
            if let Some(ic) = ic { self.px_icon(ic, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, col); }
            else { let l = self.g.lay(lb, &self.g.ui_s, 1000.0); let wd = self.g.width(&l); self.text(&l, r.left + (r.right - r.left - wd) / 2.0, r.top + (r.bottom - r.top - 16.0) / 2.0, col); }
            self.hits.push(Hit { r, a }); return;
        }
        let tc = match th.look {
            Look::Current => { if primary { self.round(r, c, 5.0); th.on_acc } else { self.outline(r, c, 5.0, 1.0); c } }
            Look::Soft => { if primary { self.fshape(r, c, hh / 2.0, 1.0); th.on_acc } else { self.fshape(r, mix(th.bg, c, 0.13), hh / 2.0, 1.0); c } }
            Look::Brutal => { self.fshape(Self::shifted(r, 3.0), th.shadow, 2.0, 1.0); self.fshape(r, if primary { c } else { th.panel }, 2.0, 1.0); self.sshape(r, th.text, 2.0, 2.0); if primary { th.on_acc } else { c } }
            Look::Frame => { if primary { self.fshape(r, c, 7.0, 1.0); th.on_acc } else { self.sshape(r, c, 7.0, 1.0); c } }
            Look::Gilt => { if primary { self.fshape(r, c, 8.0, 1.0); th.on_acc } else { self.fshape(r, mix(th.bg, 0xffffff, 0.04), 8.0, 1.0); self.sshape(r, mix(th.bg, 0xffffff, 0.17), 8.0, 1.0); if c == th.acc { th.text } else { c } } }
        };
        if let (Some(ic), _) = button_icon(label) { self.px_icon(ic, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, tc); self.hits.push(Hit { r, a }); return; } // prod134: the flat looks follow the dot look - a known button is its icon, no word
        let l = self.g.lay(label, &self.g.ui_s, 1000.0); let wd = self.g.width(&l);
        self.text(&l, r.left + (r.right - r.left - wd) / 2.0, r.top + (r.bottom - r.top - 16.0) / 2.0, tc);
        self.hits.push(Hit { r, a });
    }
    /// prod134: the icon of one permission mode (pick = PERM_PICKS index)
    fn perm_icon(mode: &str) -> &'static [&'static str; 7] { match mode { "acceptEdits" => &IC_PEN, "bypassPermissions" => &IC_BOLT, _ => &IC_SHIELD } }
    /// prod134: the glyph of a model pick: the Claude models by name, the other CLIs by agent
    fn model_icon(agent: &str, model: &str) -> &'static [&'static str; 7] { match (agent, model) { ("opencode", _) => &IC_ANGLE, ("codex", _) => &IC_PROMPT, ("antigravity", _) => &IC_PEAK, (_, "opus") => &IC_SPARK2, (_, "sonnet") => &IC_SPARK1, _ => &IC_MODEL } }
    /// prod134: five effort bars (level 0 = 既定: all dim, 1..5 = low..max filled up to that many)
    unsafe fn effort5(&self, cx: f32, cy: f32, level: usize, c: u32) {
        let (x0, y0) = (cx - 13.0, cy - 10.0);
        for i in 0..5usize {
            let hgt = 4.0 + 3.0 * i as f32; let col = if i < level { c } else { mix(self.th.bg, c, 0.3) }; self.br.SetColor(&rgb(col));
            let px = (x0 + i as f32 * 6.0).round(); self.rt.FillRectangle(&rect(px, (y0 + 20.0 - hgt).round(), px + 4.0, (y0 + 20.0).round()), &self.br);
        }
    }
    /// prod117: the code-block copy button in the dot look = the bare 7x7 pixel icon like every other dot button (a frame's 4px lattice clashes with the icon's 3px one); a check once copied;
    /// the hover tooltip says コピー). Other looks keep the normal word button so each theme keeps one shape language.
    unsafe fn copy_button(&mut self, done: bool, r: D2D_RECT_F, c: u32, a: Act) {
        if !self.th.dot { return self.button(if done { "コピー済" } else { "コピー" }, r, c, false, a); }
        self.px_icon(&IC_COPY, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, if done { self.th.ring } else { c }); // prod117d: copied = the theme accent (th.ring; th.acc is the inverted white/black in the dot look)
        self.hits.push(Hit { r, a });
    }
    unsafe fn input_box(&self, r: D2D_RECT_F, focused: bool) {
        let th = self.th;
        if th.dot { return self.dotrect(r, if focused { th.ring } else { mix(th.bg, th.text, 0.85) }); } // prod32: white-cream dots; the focus ring is the emerald
        match th.look {
            Look::Current => { self.round(r, th.panel, 8.0); self.outline(r, if focused { th.acc } else { th.hair }, 8.0, if focused { 1.5 } else { 1.0 }); }
            Look::Soft => { self.fshape(r, th.panel, 18.0, 1.0); self.sshape(r, if focused { th.acc } else { th.hair }, 18.0, if focused { 2.0 } else { 1.0 }); }
            Look::Brutal => { if focused { self.fshape(Self::shifted(r, 4.0), th.acc, 2.0, 1.0); } self.fshape(r, th.panel, 2.0, 1.0); self.sshape(r, if focused { th.text } else { th.dim }, 2.0, 2.0); }
            Look::Frame => { self.fshape(r, th.panel, 8.0, 1.0); self.sshape(r, if focused { th.acc } else { th.hair }, 8.0, if focused { 1.5 } else { 1.0 }); if focused { self.brackets(r, 8.0, th.acc); } }
            Look::Gilt => { if focused { self.fshape(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), th.acc, 11.0, 0.12); } self.fshape(r, th.panel, 8.0, 1.0); self.sshape(r, if focused { th.acc } else { mix(th.bg, 0xffffff, 0.16) }, 8.0, if focused { 1.5 } else { 1.0 }); }
        }
    }
    unsafe fn sel_row(&self, r: D2D_RECT_F) {
        let th = self.th; let i = rect(r.left + 8.0, r.top + 2.0, r.right - 8.0, r.bottom - 2.0);
        match th.look {
            Look::Current => { self.fill(r, th.panel); self.fill(rect(r.left, r.top, r.left + 3.0, r.bottom), th.acc); }
            Look::Soft => { self.fshape(rect(i.left, i.top + 2.0, i.right, i.bottom + 2.0), th.shadow, 16.0, 0.07); self.fshape(i, th.panel, 16.0, 1.0); }
            Look::Brutal => { self.fshape(Self::shifted(i, 3.0), th.shadow, 2.0, 1.0); self.fshape(i, th.panel, 2.0, 1.0); self.sshape(i, th.text, 2.0, 2.0); }
            Look::Frame => { self.fshape(i, th.panel, 8.0, 1.0); self.sshape(i, th.hair, 8.0, 1.0); self.brackets(i, 8.0, th.acc); }
            Look::Gilt => { self.fshape(i, mix(th.bg, 0xffffff, 0.06), 8.0, 1.0); self.fshape(rect(i.left + 5.0, i.top + 14.0, i.left + 7.5, i.bottom - 14.0), th.acc, 1.2, 1.0); }
        }
    }
    unsafe fn chip_w(&self, label: &str) -> f32 { self.g.width(&self.g.lay(label, &self.g.ui_s, 1000.0)) + 22.0 }
    /// state label; right edge at xr. Current keeps the plain coloured text.
    unsafe fn diamond(&self, cx: f32, cy: f32, r: f32, filled: bool) {
        let geo = self.g.d2d.CreatePathGeometry().unwrap(); let sink = geo.Open().unwrap(); let v = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        sink.BeginFigure(v(cx, cy - r), if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
        sink.AddLine(v(cx + r, cy)); sink.AddLine(v(cx, cy + r)); sink.AddLine(v(cx - r, cy)); sink.EndFigure(D2D1_FIGURE_END_CLOSED); sink.Close().unwrap();
        self.br.SetColor(&rgb(self.th.text));
        if filled { self.rt.FillGeometry(&geo, &self.br, None); } else { self.rt.DrawGeometry(&geo, &self.br, 1.4, None); }
    }
    /// monochrome state chip: mark + word; "a human is needed" states are INVERTED (white chip), running is outlined, done is dim
    unsafe fn mono_state(&self, label: &str, xr: f32, y: f32) {
        let th = self.th;
        let (mark, style) = mono_mark(label);
        let mark = if th.dot { "      " } else { mark }; // dot look: room for the lamp pattern, drawn below
        if th.dot { // prod19 #7: a state is its lamp, no word. The outline weight still tells the urgency (double = a human is needed, bold ring = error)
            let r = rect(xr - 30.0, y, xr, y + 22.0);
            match style { 2 => { self.dotrect(r, th.text); self.dotrect(rect(r.left + 3.0, r.top + 3.0, r.right - 3.0, r.bottom - 3.0), th.text); } 1 => self.dotrect(r, th.text), 3 => { self.dotrect(r, th.text); self.dotrect(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), th.text); } _ => {} }
            self.lamp(match label { "実行中" => Kind::Running, "入力待ち" => Kind::Input, "承認待ち" => Kind::Approval, "エラー" => Kind::Error, _ => Kind::Done }, 0, r.left + 15.0, y + 11.0, 2.0, if style == 0 { th.dim } else { th.text }); return;
        }
        let t = format!("{mark}{label}"); let w = self.chip_w(&t); let r = rect(xr - w, y, xr, y + 22.0);
        let fg = match style { 2 => { self.fshape(r, th.text, 6.0, 1.0); th.bg } 1 => { self.sshape(r, th.text, 6.0, 1.0); th.text } 3 => { self.sshape(r, th.text, 6.0, 2.0); th.text } _ => th.dim };
        self.line(&t, &self.g.ui_s, rect(r.left + 11.0, y + 3.0, r.right, y + 19.0), fg);
    }
    unsafe fn state_label(&self, label: &str, xr: f32, y: f32, col: u32) {
        let th = self.th; if th.mono { return self.mono_state(label, xr, y); } let w = self.chip_w(label);
        let r = rect(xr - w, y, xr, y + 22.0);
        match th.look {
            Look::Current => { self.line(label, &self.g.ui_s, rect(xr - 44.0, y + 3.0, xr, y + 19.0), col); return; }
            Look::Soft => self.fshape(r, mix(th.bg, col, 0.15), 11.0, 1.0),
            Look::Brutal => { self.sshape(r, col, 2.0, 2.0); }
            Look::Frame => self.sshape(r, col, 5.0, 1.0),
            Look::Gilt => self.fshape(r, mix(th.bg, col, 0.18), 6.0, 1.0),
        }
        self.line(label, &self.g.ui_s, rect(r.left + 11.0, y + 3.0, r.right, y + 19.0), col);
    }
    /// toggle switch, right edge xr, vertical centre yc
    unsafe fn toggle(&self, xr: f32, yc: f32, on: bool) {
        let th = self.th;
        if th.dot { // dotted track; knob = 3x3 dot block (on, right) or a small dotted square (off, left)
            self.dotrect(rect(xr - 44.0, yc - 12.0, xr, yc + 12.0), if on { th.text } else { th.dim });
            if on { self.pxgrid(&["XXX", "XXX", "XXX"], xr - 28.0, yc - 5.0, 4.0, DOT, th.text); } else { self.dotrect(rect(xr - 38.0, yc - 6.0, xr - 26.0, yc + 6.0), th.dim); }
            return;
        }
        match th.look {
            Look::Current => { let r = rect(xr - 44.0, yc - 12.0, xr, yc + 12.0); self.fshape(r, if on { th.acc } else { th.hair }, 12.0, 1.0); self.dot(if on { xr - 12.0 } else { xr - 32.0 }, yc, 8.0, if on { th.on_acc } else { th.dim }); }
            Look::Soft => { // Material 3 switch: 52x32 track, 24px thumb on / 16px off
                let r = rect(xr - 52.0, yc - 16.0, xr, yc + 16.0);
                if on { self.fshape(r, th.acc, 16.0, 1.0); self.dot(xr - 16.0, yc, 12.0, th.on_acc); }
                else { self.fshape(r, mix(th.bg, th.dim, 0.18), 16.0, 1.0); self.sshape(rect(r.left + 1.0, r.top + 1.0, r.right - 1.0, r.bottom - 1.0), th.dim, 15.0, 2.0); self.dot(xr - 52.0 + 16.0, yc, 8.0, th.dim); }
            }
            Look::Brutal => {
                let r = rect(xr - 64.0, yc - 15.0, xr, yc + 15.0);
                self.fshape(Self::shifted(r, 3.0), th.shadow, 2.0, 1.0); self.fshape(r, if on { th.acc } else { th.panel }, 2.0, 1.0); self.sshape(r, th.text, 2.0, 2.0);
                let k = if on { rect(xr - 28.0, yc - 11.0, xr - 6.0, yc + 11.0) } else { rect(xr - 58.0, yc - 11.0, xr - 36.0, yc + 11.0) };
                self.fshape(k, if on { th.on_acc } else { th.text }, 1.0, 1.0);
                self.line(if on { "ON" } else { "OFF" }, &self.g.mono_s, if on { rect(xr - 56.0, yc - 8.0, xr - 30.0, yc + 8.0) } else { rect(xr - 32.0, yc - 8.0, xr - 4.0, yc + 8.0) }, if on { th.on_acc } else { th.dim });
            }
            Look::Gilt => {
                let r = rect(xr - 40.0, yc - 11.0, xr, yc + 11.0);
                if on { self.fshape(r, th.acc, 11.0, 1.0); self.dot(xr - 11.0, yc, 8.0, th.on_acc); }
                else { self.fshape(r, mix(th.bg, 0xffffff, 0.10), 11.0, 1.0); self.sshape(r, mix(th.bg, 0xffffff, 0.22), 11.0, 1.0); self.dot(xr - 29.0, yc, 7.0, th.text); }
            }
            Look::Frame => {
                let r = rect(xr - 64.0, yc - 14.0, xr, yc + 14.0);
                if on { self.fshape(rect(r.left - 4.0, r.top - 4.0, r.right + 4.0, r.bottom + 4.0), th.acc, 9.0, 0.16); }
                self.fshape(r, th.bg, 7.0, 1.0); self.sshape(r, if on { th.acc } else { th.hair }, 7.0, 1.0);
                for i in 1..6 { let x = r.left + 8.0 + i as f32 * 8.0; self.seg(x, yc - 4.0, x, yc + 4.0, if on { mix(th.bg, th.acc, 0.35) } else { th.hair }, 1.0); }
                let k = if on { rect(r.right - 30.0, r.top + 3.0, r.right - 3.0, r.bottom - 3.0) } else { rect(r.left + 3.0, r.top + 3.0, r.left + 30.0, r.bottom - 3.0) };
                self.fshape(k, if on { th.acc } else { th.hair }, 5.0, 1.0);
            }
        }
    }
    unsafe fn segmented(&self, x: f32, y: f32, w: f32, h: f32, labels: &[&str], sel: usize) {
        let th = self.th; let n = labels.len() as f32; let sw = w / n;
        let whole = rect(x, y, x + w, y + h);
        match th.look {
            Look::Current => { self.outline(whole, th.hair, 5.0, 1.0); }
            Look::Soft => { self.fshape(whole, mix(th.bg, th.dim, 0.14), h / 2.0, 1.0); }
            Look::Brutal => { self.fshape(Self::shifted(whole, 3.0), th.shadow, 2.0, 1.0); self.fshape(whole, th.panel, 2.0, 1.0); }
            Look::Frame => { self.sshape(whole, th.hair, 8.0, 1.0); }
            Look::Gilt => { self.fshape(whole, mix(th.bg, 0xffffff, 0.04), 8.0, 1.0); self.sshape(whole, mix(th.bg, 0xffffff, 0.14), 8.0, 1.0); }
        }
        for (i, lb) in labels.iter().enumerate() {
            let s = rect(x + sw * i as f32 + 3.0, y + 3.0, x + sw * (i as f32 + 1.0) - 3.0, y + h - 3.0);
            let on = i == sel;
            if on { match th.look { Look::Current => self.fshape(s, mix(th.panel, th.acc, 0.25), 4.0, 1.0), Look::Soft => self.fshape(s, th.acc, (h - 6.0) / 2.0, 1.0), Look::Brutal => { self.fshape(s, th.acc, 1.0, 1.0); } Look::Frame => self.fshape(s, th.acc, 6.0, 1.0), Look::Gilt => { self.fshape(s, mix(th.panel, th.acc, 0.2), 6.0, 1.0); self.sshape(s, th.acc, 6.0, 1.0); } } }
            if i > 0 && th.look == Look::Brutal { self.seg(x + sw * i as f32, y, x + sw * i as f32, y + h, th.text, 2.0); }
            let l = self.g.lay(lb, &self.g.ui_s, 1000.0); let wd = self.g.width(&l);
            self.text(&l, s.left + (s.right - s.left - wd) / 2.0, y + (h - 16.0) / 2.0, if on { if matches!(th.look, Look::Current | Look::Gilt) { th.text } else { th.on_acc } } else { th.soft });
        }
        if th.look == Look::Brutal { self.sshape(whole, th.text, 2.0, 2.0); }
    }

    unsafe fn backdrop(&self, w: f32, h: f32) {
        let th = self.th;
        if th.glow != 0 { // warm light from above the chat column (Hermes "warmGlow")
            let c = rgb(th.glow);
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { a: 0.16, ..c } }, D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { a: 0.0, ..c } }];
            if let Ok(sc) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center: windows_numerics::Vector2 { X: SIDEBAR_W + (w - SIDEBAR_W) * 0.45, Y: -60.0 }, gradientOriginOffset: windows_numerics::Vector2 { X: 0.0, Y: 0.0 }, radiusX: 620.0, radiusY: 420.0 };
                if let Ok(gb) = self.rt.CreateRadialGradientBrush(&props, None, &sc) { self.rt.FillRectangle(&rect(0.0, 0.0, w, h), &gb); }
            }
        }
        if th.grain > 0.0 { // fixed pseudo-random film grain (deterministic: no flicker between frames)
            let mut x = 12345u32; self.br.SetColor(&rgb(0xffffff));
            for _ in 0..(w * h / 260.0) as u32 { x = x.wrapping_mul(1664525).wrapping_add(1013904223); let (px, py) = ((x >> 8) as f32 % w, (x >> 3) as f32 % h); self.br.SetOpacity(th.grain * (0.35 + (x & 7) as f32 / 10.0)); self.rt.FillRectangle(&rect(px, py, px + 1.0, py + 1.0), &self.br); }
            self.br.SetOpacity(1.0);
        }
    }

    /// prod9: the title bar itself — drawn FIRST, so the backdrop's glow/grain lay over it like everywhere else
    /// (it is window chrome painted by the app, not a strip bolted on top). Hover/press plates follow th.look;
    /// the glyphs keep Microsoft's own shapes, because min/max/close are read by SHAPE, never by decoration —
    /// only the plate under them is themed. maximize swaps to the restore mark when ch.zoomed. The three cells
    /// register in THIS hit table too, so --click / --dump-hits exercise them exactly as a real window does.
    /// 3.19: a clickable region: underline it and register it (clipped to the area it is visible in, so a link scrolled half
    /// under the input box cannot steal clicks from it). `lk` is merged at the FRONT of the hit table at the end of draw.
    unsafe fn add_link(&self, lk: &mut Vec<Hit>, r: D2D_RECT_F, target: &str, cwd: &str, clip: D2D_RECT_F) {
        let r = rect(r.left.max(clip.left), r.top.max(clip.top), r.right.min(clip.right), r.bottom.min(clip.bottom));
        if r.right <= r.left || r.bottom <= r.top { return; }
        self.fill(rect(r.left, r.bottom - 1.0, r.right, r.bottom), self.th.acc);
        lk.push(Hit { r, a: Act::Open(target.to_string(), cwd.to_string()) });
    }
    /// prod114: the dark ground behind `code` and code / table blocks (call before the text; blocks span the whole column width `w`)
    unsafe fn md_bg(&self, md: &hachiware::md::Md, lay: &IDWriteTextLayout, ox: f32, oy: f32, w: f32) {
        let c = mix(self.th.bg, self.th.text, 0.10);
        for &(a, b, st) in &md.spans {
            let block = match st { hachiware::md::St::Block => true, hachiware::md::St::Code => false, _ => continue };
            let mut n = 0u32; let _ = lay.HitTestTextRange(a, b - a, ox, oy, None, &mut n);
            let mut v = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
            if n == 0 || lay.HitTestTextRange(a, b - a, ox, oy, Some(&mut v), &mut n).is_err() { continue; }
            if block { let (t, bt) = v.iter().take(n as usize).fold((f32::MAX, 0f32), |(t, bt), k| (t.min(k.top), bt.max(k.top + k.height))); self.fill(rect(ox - 8.0, t - 3.0, ox + w + 4.0, bt + 3.0), c); }
            else { for k in v.iter().take(n as usize) { self.fill(rect(k.left - 2.0, k.top + 2.0, k.left + k.width + 2.0, k.top + k.height - 2.0), c); } }
        }
    }
    /// prod116: one small copy button per closed ``` fence. It sits on the free right end of the lowest line that leaves room,
    /// else in the blank space under the block. Either way it never covers code and never moves the layout.
    unsafe fn md_copy_buttons(&mut self, m: &Model, sid: u32, key: usize, md: &hachiware::md::Md, lay: &IDWriteTextLayout, ox: f32, oy: f32, right: f32, limit: f32, clip: D2D_RECT_F) {
        let u: Vec<u16> = md.text.encode_utf16().collect();
        for (i, &(a, b)) in md.fences.iter().enumerate() {
            if b <= a { continue; }
            let mut n = 0u32; let _ = lay.HitTestTextRange(a, b - a, ox, oy, None, &mut n);
            if n == 0 { continue; }
            let mut v = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
            if lay.HitTestTextRange(a, b - a, ox, oy, Some(&mut v), &mut n).is_err() || n == 0 { continue; }
            let v = &v[..n as usize];
            let bot = v.iter().map(|k| k.top + k.height).fold(0f32, f32::max);
            let (bw, bh) = (if self.th.dot { 34.0 } else { 68.0 }, 24.0); // prod117: the dot look is a 34x24 icon cell (the 19px icon + room to press); other looks keep the word
            let mut r = None;
            // the bottom-most line that leaves room on its right end (usually the last one; a full-width last line must not hide the
            // button when a shorter line above it can hold it)
            // prod117b: top-right like the phone - the top-most line that leaves room (usually the first)
            if let Some(k) = v.iter().filter(|k| right - bw >= k.left + k.width + 8.0).min_by(|x, y| x.top.total_cmp(&y.top)) {
                r = Some(rect(right - bw, k.top + (k.height - bh) / 2.0, right, k.top + (k.height + bh) / 2.0));
            }
            if r.is_none() { // else the blank space under the block - only when the next real line (or the message end) is far enough
                let mut k = b as usize; while k < u.len() && u[k] == b'\n' as u16 { k += 1; }
                let next_top = if k < u.len() {
                    let (mut x, mut y, mut hm) = (0f32, 0f32, DWRITE_HIT_TEST_METRICS::default());
                    if lay.HitTestTextPosition(k as u32, false, &mut x, &mut y, &mut hm).is_err() { f32::MAX } else { y }
                } else { f32::MAX };
                if bot + 5.0 + bh <= next_top.min(limit) { r = Some(rect(right - bw, bot + 5.0, right, bot + 5.0 + bh)); }
            }
            let Some(r) = r else { continue };
            if r.left < clip.left || r.right > clip.right || r.top < clip.top || r.bottom > clip.bottom { continue; } // half scrolled away: no button to press
            self.copy_button(m.md_copy == Some((sid, key, i)) || std::env::var_os("HACHIWARE_SHOW_COPIED").is_some(), r, if self.th.dot { self.th.dim } else { self.th.acc }, Act::MdCopy(sid, key, i)); // prod117b: the dot icon in the muted text colour
        }
    }
    /// prod105: registers a text run of the chat (so the pointer can find it) and paints its selected part BEHIND the text (call before drawing the text)
    unsafe fn sel_run(&self, m: &Model, key: usize, text: &str, lay: &IDWriteTextLayout, ox: f32, oy: f32, base: u32) {
        let (len, h) = (text.encode_utf16().count() as u32, self.g.height(lay));
        RUNS.with(|r| r.borrow_mut().0.push(TRun { key, lay: lay.clone(), ox, oy, h, len }));
        let Some(sel) = m.sel.filter(|s| Some(s.sid) == m.cur) else { return };
        let (lo, hi) = if sel.a <= sel.f { (sel.a, sel.f) } else { (sel.f, sel.a) };
        if key < lo.0 || key > hi.0 { return; }
        let (a, b) = ((if key == lo.0 { lo.1 } else { 0 }).min(len), (if key == hi.0 { hi.1 } else { len }).min(len));
        if a >= b { return; }
        let mut n = 0u32; let _ = lay.HitTestTextRange(a, b - a, ox, oy, None, &mut n); // first call: how many rectangles (one per wrapped line)
        let mut v = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
        if n == 0 || lay.HitTestTextRange(a, b - a, ox, oy, Some(&mut v), &mut n).is_err() { return; }
        for k in v.iter().take(n as usize) { self.fill(rect(k.left, k.top, k.left + k.width.max(5.0), k.top + k.height), mix(base, self.th.acc, 0.30)); }
    }
    /// links inside laid-out text (DirectWrite gives one rectangle per wrapped line of the link)
    unsafe fn chat_links(&self, lk: &mut Vec<Hit>, text: &str, lay: &IDWriteTextLayout, ox: f32, oy: f32, cwd: &str, clip: D2D_RECT_F) {
        if !text.contains(':') { return; }
        let chars: Vec<char> = text.chars().collect();
        let u16len = |a: usize, b: usize| chars[a..b].iter().map(|c| c.len_utf16() as u32).sum::<u32>();
        for l in links::find(text) {
            let mut m = [DWRITE_HIT_TEST_METRICS::default(); 8]; let mut n = 0u32;
            if lay.HitTestTextRange(u16len(0, l.start), u16len(l.start, l.end), ox, oy, Some(&mut m), &mut n).is_err() { continue; }
            for k in m.iter().take((n as usize).min(8)) { self.add_link(lk, rect(k.left, k.top, k.left + k.width, k.top + k.height), &l.target, cwd, clip); }
        }
    }
    /// 3.4: the archive screen replaces the chat area. List (newest first) + search box; a click / Enter opens one record's details.
    unsafe fn draw_arch(&mut self, a: &Arch, w: f32, h: f32, outline_open: bool) {
        let (th, g) = (self.th, self.g);
        let (x0, x1) = (SIDEBAR_W + 28.0, w - 28.0);
        self.line("アーカイブ", &g.ui_h, rect(x0, BAR_H + 12.0, x0 + 300.0, BAR_H + 38.0), th.text);
        self.button("閉じる  Esc", rect(x1 - 110.0, BAR_H + 14.0, x1, BAR_H + 38.0), th.acc, false, Act::ArchClose);
        if let Some(i) = a.sel {
            self.button("← 一覧へ", rect(x0 + 130.0, BAR_H + 14.0, x0 + 220.0, BAR_H + 38.0), th.acc, false, Act::ArchBack);
            let (cwd, mut y) = (a.items.get(i).map(|r| jstr(&r["cwd"])).filter(|t| t != "null").unwrap_or_default(), BAR_H + 56.0);
            self.line(&a.field(i, "title"), &g.ui_h, rect(x0, y, x1, y + 28.0), th.text); y += 32.0;
            self.line(&format!("{} → {}   ⎇ {}   {}", a.field(i, "started"), a.field(i, "ended"), a.field(i, "branch"), a.field(i, "template")), &g.mono_s, rect(x0, y, x1, y + 16.0), th.dim); y += 20.0;
            self.line(&hachiware::mask::mask(&cwd), &g.mono_s, rect(x0, y, x1 - 230.0, y + 16.0), th.dim);
            if !cwd.is_empty() { self.button("この場所で新規セッション", rect(x1 - 220.0, y - 6.0, x1, y + 18.0), th.acc, false, Act::ArchNew(cwd.clone())); }
            y += 30.0; if th.dot { self.dotrule(x0, y, x1, y, th.hair); } else { self.fill(rect(x0, y, x1, y + 1.0), th.hair); } y += 12.0;
            // prod19 #6: the detail is split into chapters (first instruction / summary / reports); the rail ticks them, Alt+Up/Down scroll from one to the next
            let ctop = y; y -= a.dscroll; let base = y; let (mut starts, mut titles) = (vec![], vec![]);
            self.rt.PushAxisAlignedClip(&rect(x0 - 8.0, ctop, x1 + 8.0, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            for (lab, key) in [("最初の指示", "first_prompt"), ("要約", "summary")] {
                let t = a.field(i, key); if t.is_empty() { continue; }
                starts.push(y - base); titles.push(lab.to_string());
                self.line(lab, &g.mono_s, rect(x0, y, x1, y + 16.0), th.dim); y += 20.0;
                let lay = g.lay(&t, &g.ui, x1 - x0); let bh = g.height(&lay).min(h - ctop - 160.0).max(25.0);
                self.rt.PushAxisAlignedClip(&rect(x0, y, x1, y + bh), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); self.text(&lay, x0, y, th.text); self.rt.PopAxisAlignedClip(); y += bh + 14.0;
            }
            let links: Vec<String> = a.items[i]["links"].as_array().into_iter().flatten().map(jstr).collect();
            starts.push(y - base); titles.push("報告書・差分".to_string());
            self.line(&format!("報告書・差分（{}）", links.len()), &g.mono_s, rect(x0, y, x1, y + 16.0), th.dim); y += 22.0;
            for l in links.iter().take(8) { if y > h - 30.0 { break; } if y >= ctop - 2.0 { self.line(&short_path(&hachiware::mask::mask(l), 90), &g.mono_s, rect(x0 + 8.0, y + 4.0, x1 - 90.0, y + 20.0), th.acc); self.button("開く", rect(x1 - 70.0, y, x1, y + 22.0), th.acc, false, Act::Open(l.clone(), cwd.clone())); } y += 28.0; }
            if links.is_empty() { self.line("（なし）", &g.mono_s, rect(x0 + 8.0, y, x1, y + 16.0), th.dim); y += 20.0; }
            self.rt.PopAxisAlignedClip();
            let total = y - base + 40.0;
            if starts.len() >= 2 && total > h - ctop { self.draw_rail(outline_open, Rail { starts, titles, total, view: h - ctop, top_y: a.dscroll, x: w - 16.0, y0: ctop + 8.0, y1: h - 12.0 }); }
            return;
        }
        let sb = rect(x0, BAR_H + 50.0, x1, BAR_H + 80.0);
        self.outline(sb, th.acc, 5.0, 1.0);
        let q = if a.q.is_empty() { "タイトル・フォルダ・ブランチ・本文・日付で検索（空白で絞り込み）".to_string() } else { format!("{}▏", a.q) };
        self.line(&q, &g.ui, rect(x0 + 10.0, BAR_H + 54.0, x1 - 10.0, BAR_H + 78.0), if a.q.is_empty() { th.dim } else { th.text });
        let n = arch_rows_fit(h); let end = (a.top + n).min(a.items.len());
        self.line(&format!("{} 件{}", a.items.len(), if a.items.len() > n { format!("（{}-{}/{} を表示・ホイールで続く）", a.top + 1, end, a.items.len()) } else { String::new() }),
            &g.mono_s, rect(x0, BAR_H + 88.0, x0 + 300.0, BAR_H + 104.0), th.dim);
        let mut y = ARCH_LIST_TOP;
        match &a.err { // 3.13: the host being away is not "no records" — say which it is
            Some(e) => self.line(&format!("{e}（ホストを起動してからこの画面を開き直してください）"), &g.ui_s, rect(x0, y, x1, y + 20.0), th.dim),
            None => if a.loading && a.items.is_empty() { self.line("読み込み中…", &g.ui_s, rect(x0, y, x1, y + 20.0), th.dim) } else if a.items.is_empty() { self.line("該当する記録がありません", &g.ui_s, rect(x0, y, x1, y + 20.0), th.dim) },
        }
        for i in a.top..end {
            let r = rect(SIDEBAR_W + 8.0, y, w - 8.0, y + 52.0);
            if i == a.cur { self.sel_row(r); }
            self.line(&a.field(i, "title"), &g.ui_b, rect(x0, y + 6.0, x1 - 190.0, y + 28.0), th.text);
            self.line(&a.field(i, "ended"), &g.mono_s, rect(x1 - 180.0, y + 9.0, x1, y + 25.0), th.dim);
            self.line(&format!("{}   ⎇ {}", short_path(&a.field(i, "cwd"), 70), a.field(i, "branch")), &g.mono_s, rect(x0, y + 30.0, x1, y + 46.0), th.dim);
            self.hits.push(Hit { r, a: Act::ArchPick(i) }); y += ARCH_ROW;
        }
    }
    /// prod142: the accent line round the window, 2 DIP whatever the UI zoom. The outer side is the square target and
    /// the inner side is rounded, so it stays unbroken whether DWM rounds the window's corners or not (maximized: square).
    unsafe fn edge(&self, c: u32) {
        const W: f32 = 2.0; const CORNER: f32 = 8.0; // Windows 11's window corner radius
        self.rt.SetTransform(&zoom_mtx(1.0));
        let s = self.rt.GetSize(); let rad = if self.chrome.zoomed { 0.0 } else { CORNER - W };
        let d2d = &self.g.d2d;
        let (Ok(outer), Ok(inner)) = (d2d.CreateRectangleGeometry(&rect(0.0, 0.0, s.width, s.height)), d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: rect(W, W, s.width - W, s.height - W), radiusX: rad, radiusY: rad })) else { return };
        let parts = [outer.cast::<ID2D1Geometry>().ok(), inner.cast::<ID2D1Geometry>().ok()];
        if let Ok(ring) = d2d.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &parts) { self.br.SetColor(&rgb(c)); self.rt.FillGeometry(&ring, &self.br, None); }
    }
    unsafe fn draw_chrome(&mut self, w: f32) {
        let th = self.th; let g = self.g; let ch = self.chrome; let wd = match th.look { Look::Brutal => 2.0, Look::Frame => 1.6, Look::Soft => 1.2, _ => 1.3 };
        self.fill(rect(0.0, 0.0, w, BAR_H), th.side); // one tone with the sidebar/pane columns below: the frame reads as continuous
        // brand: wordmark + the half-filled cursor-block mark (ハチワレ) from the old sidebar header, scaled into the bar
        let bx = if th.dot { 54.0 } else { 16.0 };
        if th.dot { self.pxgrid(&CAT, 12.0, 4.0, 2.0, 2.0, th.text); } // title-bar cat: solid 2px cells (thicker than the 2px/4px dotted outlines) so it stays readable small
        self.line("HACHIWARE", &g.ui_b, rect(bx, (BAR_H - 19.0) / 2.0, bx + 194.0, BAR_H - 8.0), if th.mono { th.text } else { mix(th.soft, th.text, 0.55) });
        if !th.dot { let cx = bx + g.width(&g.lay("HACHIWARE", &g.ui_b, 1000.0)) + 6.0; let mk = rect(cx, (BAR_H - 14.0) / 2.0, cx + 12.0, (BAR_H + 14.0) / 2.0);
          if th.mono { self.fill(mk, th.bg); self.fill(rect(cx + 6.0, mk.top, mk.right, mk.bottom), th.text); self.br.SetColor(&rgb(th.text)); self.rt.DrawRectangle(&mk, &self.br, 1.2, None); }
          else { self.fill(mk, th.acc); } }
        for i in 0..3u32 {
            let r = cap_cells(w)[i as usize];
            let strong = ch.pressed == Some(i); let hot = ch.hover == Some(i) || strong;
            let inv = i == 2 && th.mono; // monochrome: "a human is needed" is told by INVERSION, like the state chips (prod7)
            if hot && th.dot { self.dotrect(rect(r.left + 6.0, r.top + 6.0, r.right - 6.0, r.bottom - 6.0), th.text); }
            else if hot {
                match th.look {
                    Look::Current => self.fshape(r, mix(th.bg, if i == 2 { th.bad } else { th.text }, if strong { 0.16 } else { 0.1 }), 5.0, 1.0),
                    Look::Soft => { let p = rect(r.left + 4.0, r.top + 4.0, r.right - 4.0, r.bottom - 4.0); self.fshape(p, mix(th.side, if i == 2 { th.bad } else { th.text }, if strong { 0.24 } else { 0.12 }), (BAR_H - 8.0) / 2.0, 1.0); } // paper look: an inset pill, never a loud full-cell wash
                    Look::Brutal => { self.fshape(Self::shifted(r, 2.0), th.shadow, 2.0, 1.0); self.fshape(r, if i == 2 { mix(th.panel, th.bad, 0.5) } else { th.panel }, 2.0, 1.0); self.sshape(r, if i == 2 { th.bad } else { th.text }, 2.0, if strong { 2.4 } else { 2.0 }); }
                    Look::Frame => { self.fshape(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), mix(th.side, if i == 2 { th.bad } else { th.acc }, if hot && i == 2 { 0.16 } else { 0.1 }), 9.0, 1.0); self.fshape(r, mix(th.side, if i == 2 { th.bad } else { th.acc }, if strong { 0.26 } else { 0.14 }), 7.0, 1.0); self.sshape(r, if i == 2 { th.bad } else { th.acc }, 7.0, 1.0); } // tube look: soft glow + hairline
                    Look::Gilt => self.fill(r, if inv { th.text } else if i == 2 { mix(th.side, th.bad, if strong { 0.44 } else { 0.3 }) } else { mix(th.side, 0xffffff, if strong { 0.18 } else if th.mono { 0.16 } else { 0.1 }) }), // near-black looks: a lightness step; close is tinted or inverted, edge-to-edge like native caption buttons
                }
            }
            // glyph: dim at rest, brighter when hovered (the OS's own convention); press thickens the stroke a hair
            let gc = if th.dot { if hot { th.text } else { th.dim } } else if inv && hot { th.bg } else if hot { if i == 2 && th.look == Look::Soft { th.bad } else { th.text } } else { th.dim };
            let wdg = wd + if strong { 0.4 } else { 0.0 };
            let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            if th.dot { self.px_icon(match i { 0 => &IC_MIN, 1 => if ch.zoomed { &IC_RESTORE } else { &IC_MAX }, _ => &IC_X }, cx, cy, gc); }
            else if i == 0 { self.seg(cx - 6.0, cy, cx + 6.0, cy, gc, wdg); }
            else if i == 1 && !ch.zoomed { let s = 5.5; for (a, b) in [((cx - s, cy - s), (cx + s, cy - s)), ((cx + s, cy - s), (cx + s, cy + s)), ((cx + s, cy + s), (cx - s, cy + s)), ((cx - s, cy + s), (cx - s, cy - s))] { self.seg(a.0, a.1, b.0, b.1, gc, wdg); } }
            else if i == 1 { // restore: two overlapping windows — the back one thin up-right, the front one heavier down-left
                let s = 4.5; let off = 4.0;
                for (a, b) in [((cx - s + off, cy - s - off), (cx + s + off, cy - s - off)), ((cx + s + off, cy - s - off), (cx + s + off, cy + s - off)), ((cx + s + off, cy + s - off), (cx - s + off, cy + s - off)), ((cx - s + off, cy + s - off), (cx - s + off, cy - s - off))] { self.seg(a.0, a.1, b.0, b.1, mix(gc, th.side, 0.35), wdg * 0.75); }
                for (a, b) in [((cx - s - off, cy - s + off), (cx + s - off, cy - s + off)), ((cx + s - off, cy - s + off), (cx + s - off, cy + s + off)), ((cx + s - off, cy + s + off), (cx - s - off, cy + s + off)), ((cx - s - off, cy + s + off), (cx - s - off, cy - s + off))] { self.seg(a.0, a.1, b.0, b.1, gc, wdg * 1.25); }
            }
            else { self.seg(cx - 6.0, cy - 6.0, cx + 6.0, cy + 6.0, gc, wdg); self.seg(cx + 6.0, cy - 6.0, cx - 6.0, cy + 6.0, gc, wdg); }
            self.hits.push(Hit { r, a: match i { 0 => Act::WinMin, 1 => Act::WinMax, _ => Act::WinClose } });
        }
        let seam = match th.look { Look::Brutal => mix(th.side, th.text, 0.3), _ => th.hair }; // the bar/content seam in each theme's own line step; content starts at BAR_H+1 below
        if th.dot { self.dotrule(0.0, BAR_H, w, BAR_H, th.hair); } else { self.fill(rect(0.0, BAR_H, w, BAR_H + 1.0), seam); }
    }

    /// Component sheet: one image that shows the theme's shape language.
    unsafe fn draw_sheet(&mut self, w: f32, h: f32, concept: &str) {
        let th = self.th; let g = self.g;
        self.rt.Clear(Some(&rgb(th.bg)));
        self.backdrop(w, h);
        self.fill(rect(0.0, 0.0, w, 84.0), th.side);
        self.line(&format!("HACHIWARE 部品見本  {}", th.name), &g.ui_h, rect(40.0, 18.0, w - 40.0, 46.0), th.text);
        self.line(concept, &g.mono_s, rect(40.0, 54.0, w - 40.0, 72.0), th.dim);
        let lab = |s: &Self, t: &str, x: f32, y: f32| s.line(t, &g.mono_s, rect(x, y, x + 300.0, y + 14.0), th.dim);
        let (lx, rx, cw) = (40.0, 660.0, 560.0);
        // toggles in a settings panel
        lab(self, "TOGGLE · 設定", lx, 104.0);
        let pr = rect(lx, 124.0, lx + cw, 124.0 + 3.0 * 52.0 + 28.0); self.panel(pr, th.panel, None);
        for (i, (t, on)) in [("実行中はスリープを止める", true), ("完了時に通知する", false), ("起動時にホストを自動起動", true)].iter().enumerate() {
            let yc = pr.top + 38.0 + i as f32 * 52.0;
            self.line(t, &g.ui, rect(lx + 28.0, yc - 12.0, lx + cw - 120.0, yc + 12.0), th.text);
            self.toggle(lx + cw - 28.0, yc, *on);
        }
        // buttons
        lab(self, "BUTTON", lx, 332.0);
        let by = 352.0;
        self.button("許可", rect(lx, by, lx + 96.0, by + 40.0), th.acc, true, Act::FocusChat);
        self.button("拒否", rect(lx + 112.0, by, lx + 208.0, by + 40.0), th.bad, false, Act::FocusChat);
        self.button("＋ 新規", rect(lx + 224.0, by, lx + 336.0, by + 40.0), th.acc, false, Act::FocusChat);
        self.button("無効", rect(lx + 352.0, by, lx + 448.0, by + 40.0), th.dim, false, Act::FocusChat);
        // inputs
        lab(self, "INPUT", lx, 414.0);
        let i1 = rect(lx, 434.0, lx + cw, 490.0); self.input_box(i1, false);
        self.line("❯", &g.mono, rect(i1.left + 14.0, i1.top + 17.0, i1.left + 30.0, i1.top + 37.0), th.dim);
        self.line("ここに入力（Enter 改行・Ctrl+Enter 送信）", &g.ui, rect(i1.left + 38.0, i1.top + 15.0, i1.right - 8.0, i1.top + 40.0), th.dim);
        let i2 = rect(lx, 508.0, lx + cw, 564.0); self.input_box(i2, true);
        self.line("❯", &g.mono, rect(i2.left + 14.0, i2.top + 17.0, i2.left + 30.0, i2.top + 37.0), th.acc);
        self.line("src/bin/ui.rs の描画を直して▏", &g.ui, rect(i2.left + 38.0, i2.top + 15.0, i2.right - 8.0, i2.top + 40.0), th.text);
        // segmented
        lab(self, "SEGMENTED · 起動テンプレート", lx, 590.0);
        self.segmented(lx, 610.0, 400.0, 40.0, &["標準", "慎重 (effort medium)", "自分で指定"], 0);
        // states
        lab(self, "STATE · 状態", lx, 676.0);
        let mut x = lx;
        for (t, c) in [("実行中", th.run), ("入力待ち", th.wait), ("承認待ち", th.wait), ("完了", th.done), ("エラー", th.bad)] {
            let wd = if th.mono { self.chip_w(&format!("{}{}", mono_mark(t).0, t)) } else { self.chip_w(t) }; if th.look == Look::Current { self.dot(x + 5.0, 712.0, 3.5, c); self.line(t, &g.ui_s, rect(x + 14.0, 704.0, x + wd + 14.0, 722.0), c); x += wd + 22.0; }
            else { self.state_label(t, x + wd, 700.0, c); x += wd + 14.0; }
        }
        // right: framed panel (permission card)
        lab(self, "PANEL · 枠", rx, 104.0);
        let p = rect(rx, 124.0, rx + 580.0, 330.0); self.panel(p, th.panel, Some(th.wait));
        self.line("承認が必要です: Bash", &g.ui_b, rect(p.left + 26.0, p.top + 22.0, p.right - 20.0, p.top + 46.0), th.text);
        self.line("git push origin main", &g.mono, rect(p.left + 26.0, p.top + 56.0, p.right - 20.0, p.top + 76.0), th.soft);
        self.line("ホストの設定どおり Claude Code 本体が確認を求めています", &g.ui_s, rect(p.left + 26.0, p.top + 86.0, p.right - 20.0, p.top + 106.0), th.dim);
        self.button("許可", rect(p.left + 26.0, p.bottom - 62.0, p.left + 122.0, p.bottom - 22.0), th.acc, true, Act::FocusChat);
        self.button("拒否", rect(p.left + 138.0, p.bottom - 62.0, p.left + 234.0, p.bottom - 22.0), th.bad, false, Act::FocusChat);
        // list rows
        lab(self, "LIST ROW · サイドバー", rx, 362.0);
        for (i, (nm, st, col, sel)) in [("本制作 第1段階", "実行中", th.run, true), ("調査(別フォルダ)", "入力待ち", th.wait, false)].iter().enumerate() {
            let r = rect(rx, 384.0 + i as f32 * 70.0, rx + 580.0, 384.0 + i as f32 * 70.0 + 60.0);
            if *sel { self.sel_row(r); }
            self.dot(r.left + 30.0, r.top + 19.0, 3.5, *col);
            self.line(nm, &g.ui_b, rect(r.left + 48.0, r.top + 9.0, r.right - 150.0, r.top + 30.0), th.text);
            self.state_label(st, r.right - 24.0, r.top + 9.0, *col);
            self.line("⎇ master  …/user/hachiware-terminal", &g.mono_s, rect(r.left + 48.0, r.top + 34.0, r.right - 20.0, r.top + 50.0), th.dim);
        }
        // palette
        lab(self, "PALETTE · 役割トークン", rx, 540.0);
        let sw = [("bg", th.bg), ("side", th.side), ("panel", th.panel), ("hair", th.hair), ("dim", th.dim), ("text", th.text), ("acc", th.acc), ("wait", th.wait), ("bad", th.bad)];
        for (i, (n, c)) in sw.iter().enumerate() {
            let x = rx + i as f32 * 64.0; self.fill(rect(x, 562.0, x + 54.0, 614.0), *c); self.br.SetColor(&rgb(th.hair)); self.rt.DrawRectangle(&rect(x, 562.0, x + 54.0, 614.0), &self.br, 1.0, None);
            self.line(n, &g.mono_s, rect(x, 620.0, x + 60.0, 636.0), th.dim);
        }
        self.line("角 / 輪郭 / 影 / トグル / ボタン は look で切替（色とは独立）", &g.mono_s, rect(rx, 660.0, rx + 580.0, 678.0), th.dim);
        if th.dot { // pixel-art parts: cat (icon / title-bar), glyph icons, lamps
            lab(self, "DOT · 猫 / アイコン / ランプ", rx, 690.0);
            self.pxgrid(&CAT, rx, 710.0, 2.0, 2.0, th.text);
            for (i, ic) in [&IC_GEAR, &IC_TERM, &IC_PLUS, &IC_BOX, &IC_FOLDER, &IC_BELL, &IC_SEARCH, &IC_X, &IC_PLAY].iter().enumerate() { self.px_icon(ic, rx + 70.0 + i as f32 * 36.0, 726.0, th.text); }
            for (i, (st, _p)) in [(Kind::Running, false), (Kind::Input, false), (Kind::Approval, true), (Kind::Done, false), (Kind::Error, false), (Kind::Limit, false)].iter().enumerate() { self.lamp(*st, 0, rx + 80.0 + i as f32 * 36.0, 766.0, 3.0, th.text); }
        }
        let _ = h;
    }

    /// prod19: whole frame = the screen, then the status panel and the hover tooltip on top (both belong to every early-returning screen path)
    /// prod59: the Board - five lanes of cards, state read from the live sessions every frame (nothing stored). The sidebar is folded away;
    /// only its foot (usage gauges, the one cat, settings / folder / scene) stays, so the mascot and the settings door never disappear.
    unsafe fn draw_board(&mut self, m: &Model, w_full: f32, h: f32) {
        let (th, g) = (self.th, self.g);
        self.line("BOARD", &g.mono_s, rect(18.0, BAR_H + 8.0, 160.0, BAR_H + 24.0), th.dim);
        self.button("＋ 新規", top_btn(0), th.acc, false, Act::New);
        self.button("＋ 選ぶ", top_btn(3), th.acc, false, Act::AgentMenu); // prod124 / prod127: the door of the model / permission / 司令塔 picker
        if !th.dot { self.button("司令塔", top_btn(1), th.acc, false, Act::NewOrch); } // prod120 (the dot look has its own door in the list foot)
        if th.dot { self.button("Board中", board_btn(), th.ring, false, Act::BoardToggle); } else { self.button("一覧へ戻る", board_btn(), th.acc, false, Act::BoardToggle); }
        let ug = usage_gauges(&m.usage);
        if th.dot { self.side_foot(m, &ug, 0.0, 0.0, 1.0, h); } else { self.button("設定", rect(16.0, h - 34.0, 76.0, h - 10.0), th.acc, false, Act::SetOpen); }
        let (yc0, yc1) = (BAR_H + 40.0, h - SIDE_BOTTOM - 8.0);
        let w = board_view_w(m, w_full); let cols = board_cols(m); let max = board_max_scroll(w); let scroll = m.board_scroll.clamp(0.0, max);
        self.rt.PushAxisAlignedClip(&rect(0.0, yc0, w, yc1 + 8.0), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let h0 = self.hits.len();
        for (i, ids) in cols.iter().enumerate() {
            let x = BOARD_PAD - scroll + i as f32 * (BOARD_COL_W + BOARD_GAP);
            if x + BOARD_COL_W < 0.0 || x > w { continue; }
            let cr = rect(x, yc0, x + BOARD_COL_W, yc1);
            if th.dot { self.dotrect(cr, th.hair); self.dotrule(x + 10.0, yc0 + BOARD_HEAD - 4.0, x + BOARD_COL_W - 10.0, yc0 + BOARD_HEAD - 4.0, th.hair); }
            else { self.panel(cr, th.panel, Some(th.hair)); self.fill(rect(x + 10.0, yc0 + BOARD_HEAD - 4.0, x + BOARD_COL_W - 10.0, yc0 + BOARD_HEAD - 3.0), th.hair); }
            self.line(BOARD_NAMES[i], &g.ui_b, rect(x + 14.0, yc0 + 9.0, x + BOARD_COL_W - 48.0, yc0 + 29.0), th.text);
            self.line(&ids.len().to_string(), &g.mono_s, rect(x + BOARD_COL_W - 40.0, yc0 + 11.0, x + BOARD_COL_W - 12.0, yc0 + 27.0), th.dim);
            let top = yc0 + BOARD_HEAD + 2.0; let fit = (((yc1 - 8.0 - top) / (BOARD_CARD_H + 8.0)).floor() as usize).max(1);
            let shown = if ids.len() > fit { fit - 1 } else { ids.len() };
            for (k, id) in ids.iter().take(shown).enumerate() {
                let Some(s) = m.sessions.get(id) else { continue };
                let y = top + k as f32 * (BOARD_CARD_H + 8.0);
                self.board_card(m, s, rect(x + 8.0, y, x + BOARD_COL_W - 8.0, y + BOARD_CARD_H), i == 4);
            }
            if ids.len() > shown { self.line(&format!("ほか {} 件", ids.len() - shown), &g.mono_s, rect(x + 14.0, top + shown as f32 * (BOARD_CARD_H + 8.0) + 4.0, x + BOARD_COL_W - 10.0, top + shown as f32 * (BOARD_CARD_H + 8.0) + 20.0), th.dim); }
        }
        if m.sessions.is_empty() { self.line("セッションがありません", &g.ui_s, rect(BOARD_PAD + 14.0, yc0 + BOARD_HEAD + 8.0, BOARD_PAD + 14.0 + 240.0, yc0 + BOARD_HEAD + 28.0), th.dim); }
        self.rt.PopAxisAlignedClip();
        let mut k = h0; while k < self.hits.len() { let hr = &mut self.hits[k].r; hr.left = hr.left.max(0.0); hr.right = hr.right.min(w); if hr.right <= hr.left { self.hits.remove(k); } else { k += 1; } } // a card cut by the screen edge is clickable only where it shows
        if max > 0.0 { // where the view sits in the board (a thin track + thumb under the lanes)
            let (t0, t1) = (BOARD_PAD, w - BOARD_PAD); let len = ((t1 - t0) * w / board_content_w()).max(24.0); let tx = t0 + (t1 - t0 - len) * scroll / max;
            self.fill(rect(t0, yc1 + 4.0, t1, yc1 + 5.0), th.hair); self.fill(rect(tx, yc1 + 3.0, tx + len, yc1 + 6.0), th.dim);
        }
        if m.board_drawer && !board_pinned(m) && m.cfg["board_outside_close"].as_bool().unwrap_or(true) { self.hits.push(Hit { r: rect(0.0, 0.0, w_full, h), a: Act::BoardClose }); } // pinned: the lanes stay beside the drawer, a click there never closes it; // the setting (default off): a click on the board side closes the drawer; the cards above it still pick
    }
    /// prod59: one Board card. Same facts as the sidebar card: lamp, name, folder, model, time; the lane says the state, the lamp shape says Limit / Error.
    unsafe fn board_card(&mut self, m: &Model, s: &Sess, r: D2D_RECT_F, review: bool) {
        let (th, g) = (self.th, self.g);
        let k = anim::kind_of(&s.state, s.pending, &s.last_note);
        let sel = m.board_drawer && m.cur == Some(s.id);
        self.dotrect(r, if sel { th.ring } else { frame_c(th) });
        if s.unread > 0 { self.dotrect(rect(r.left + 9.0, r.top + 11.0, r.left + 31.0, r.top + 33.0), th.text); } // unread = the cream ring round the lamp (a review card stays until 確認済み, read or not)
        self.lamp(k, s.done_at, r.left + 20.0, r.top + 22.0, 3.0, if k == Kind::Approval { th.ring } else if k == Kind::Done { th.dim } else { th.text });
        self.line(&s.name, &g.ui_b, rect(r.left + 42.0, r.top + 9.0, r.right - 12.0, r.top + 29.0), if k == Kind::Done { th.dim } else { th.text });
        let model = if !s.run_model.is_empty() { &s.run_model } else { &s.model };
        self.line(&format!("{}  {}", short_path(&s.cwd, 22), pick_label(model)), &g.mono_s, rect(r.left + 42.0, r.top + 33.0, r.right - 12.0, r.top + 49.0), th.dim);
        let mut t = if s.started > 0 { format!("経過 {}", fmt_span((self.now / 1000).saturating_sub(s.started))) } else { "-".to_string() };
        if k == Kind::Limit { t.push_str("  制限で停止"); } else if k == Kind::Error { t.push_str("  ▲ エラー"); }
        self.line(&t, &g.mono_s, rect(r.left + 42.0, r.top + 55.0, r.right - if review { 48.0 } else { 12.0 }, r.top + 71.0), if k == Kind::Error { th.bad } else { th.dim });
        if review { let bw = if th.dot { 34.0 } else { 70.0 }; self.button("確認済み", rect(r.right - 8.0 - bw, r.bottom - 34.0, r.right - 8.0, r.bottom - 8.0), th.acc, false, Act::BoardDone(s.id)); }
        self.hits.push(Hit { r, a: Act::BoardPick(s.id) });
    }
    unsafe fn draw(&mut self, m: &Model, w: f32, h: f32) {
        TAREAS.with(|a| a.borrow_mut().clear()); // prod143
        self.draw_inner(m, w, h);
        let (front, rest): (Vec<Hit>, Vec<Hit>) = std::mem::take(&mut self.hits).into_iter().partition(|hh| matches!(hh.a, Act::Jump(_))); self.hits = front; self.hits.extend(rest); // the outline sits over the chat: its rows are tested first
        if m.panel && m.arch.is_none() { self.draw_panel(m); }
        let n0 = self.hits.len(); // prod20: overlays own the clicks while open - their hits go to the front (rows, then the panel body, then the click-eater behind)
        self.draw_settings(m, w, h); let n1 = self.hits.len(); self.draw_fontpick(m, w, h); self.draw_keypick(m, w, h); self.draw_tpl(m, w, h); self.draw_pair(m, w, h); self.hits[n0..].rotate_left(n1 - n0); // the pickers are drawn over the settings, so their hits are tested before the settings rows'
        if m.arch.is_none() { self.draw_model_menu(m, w, h); }
        self.draw_card_menu(m, w, h); self.draw_agent_menu(m, w, h); self.draw_ask(m, w, h);
        if self.hits.len() > n0 { let ov = self.hits.split_off(n0); self.hits.splice(0..0, ov); }
        if let Some((t, x, y)) = &m.tip { // one line for a button; the usage block's detail is multi-line
            let l = self.g.lay(t, &self.g.ui_s, 620.0); let tw = self.g.width(&l) + 20.0; let th_ = self.g.height(&l) + 10.0;
            let (tx, ty) = if self.usage_r.map(|u| inside(&u, *x, *y)).unwrap_or(false) {
                (6.0, (self.usage_r.unwrap().top - th_ - 6.0).max(4.0)) // never cover the gauges the hover explains
            } else {
                ((x + 12.0).min(w - tw - 4.0).max(4.0), if y + 22.0 + th_ <= h - 4.0 { y + 22.0 } else { (y - th_ - 8.0).max(4.0) })
            };
            let r = rect(tx, ty, tx + tw, ty + th_);
            if self.th.dot { self.fill(r, self.th.bg); self.dotrect(r, self.th.text); } else { self.panel(r, self.th.panel, Some(self.th.hair)); }
            self.text(&l, r.left + 10.0, r.top + 5.0, self.th.text); }
    }
    /// 4: context gauge - a dotted outline with the used share filled in dot columns (no liquid, no ripple); a click opens the breakdown
    /// prod32: one session card of the dot look (design sample 06): dotted frame, lamp, name + context gauge, folder line, state line.
    /// Selected = emerald frame; waiting-for-a-decision = emerald lamp and state text; finished = quiet grey. Hits: select / kill / resume / drop.
    unsafe fn session_card(&mut self, m: &Model, s: &Sess, y: f32, cur: bool) {
        let (th, g) = (self.th, self.g);
        let r = rect(16.0, y, SIDEBAR_W - 16.0, y + 74.0); // prod47: no branch / folder / port line any more (it is in the hover) - the card is one row shorter
        let waiting = s.state == "waiting" && s.pending > 0;
        self.dotrect(r, if cur { th.ring } else { frame_c(th) });
        if s.unread > 0 { self.dotrect(rect(25.0, y + 13.0, 47.0, y + 35.0), th.text); } // unread is not a decision: cream, not emerald
        let lamp_c = if waiting { th.ring } else if s.state == "done" { th.dim } else { th.text };
        self.lamp(anim::kind_of(&s.state, s.pending, &s.last_note), s.done_at, 36.0, y + 24.0, 3.0, lamp_c);
        self.line(&s.name, &g.ui_b, rect(58.0, y + 9.0, SIDEBAR_W - 48.0, y + 29.0), if s.state == "done" { th.dim } else { th.text });
        self.ctx_gauge(m, s.id, rect(58.0, y + 33.0, 58.0 + 120.0, y + 47.0)); // prod33: under the name, not beside it
        let ago = if s.done_at > 0 { let mins = now_ms().saturating_sub(s.done_at) / 60000; Some(if mins < 1 { "たった今".to_string() } else if mins < 60 { format!("{mins}分前") } else if mins < 1440 { format!("{}時間前", mins / 60) } else { format!("{}日前", mins / 1440) }) } else { None };
        let st = if s.state == "running" || waiting { String::new() } else { ago.clone().unwrap_or_default() }; // prod134: no state word (the lamp at the left says it; the hover has the note) - only how long ago it finished
        let rx = SIDEBAR_W - 26.0;
        self.line(&st, &g.ui_s, rect(58.0, y + 52.0, if s.resumable { rx - 22.0 } else { rx }, y + 70.0), if waiting { th.text } else if s.unread > 0 { th.text } else { th.dim });
        // prod45: no x on the card (a running session is too easy to end by mistake). The vertical three dots open a menu: 一覧から外す / 終了.
        let open = m.card_menu == Some(s.id);
        self.px_icon(&IC_DOTS, SIDEBAR_W - 30.0, y + 20.0, if open { th.ring } else { th.dim }); self.hits.push(Hit { r: rect(SIDEBAR_W - 44.0, y + 6.0, SIDEBAR_W - 16.0, y + 34.0), a: Act::CardMenu(s.id) });
        if s.resumable { self.px_icon(&IC_PLAY_S, SIDEBAR_W - 30.0, y + 50.0, th.dim); self.hits.push(Hit { r: rect(SIDEBAR_W - 44.0, y + 36.0, SIDEBAR_W - 16.0, y + 66.0), a: Act::Resume(s.id) }); } // prod61: the resume button sits right under the dots
        self.hits.push(Hit { r, a: Act::Select(s.id) });
    }
    /// prod32: the sidebar's lower part for the dot look: the "+" card in the space the cards leave (prod39: the
    /// archived sessions live INSIDE the list now, opened by the header's box, so no past block sits here),
    /// then the fixed foot - usage gauges (icon + dots) left, the one cat right, settings / scene icons on one row.
    unsafe fn side_foot(&mut self, m: &Model, ug: &[UsageGauge], list_end: f32, vb: f32, smax: f32, h: f32) {
        let th = self.th;
        if smax <= 0.0 { // the list does not scroll: the "+" card follows the last row (or the archive section)
            let py = list_end;
            if py + 44.0 <= vb { // prod119 / prod120: three doors - the plain + (Claude Code, as before), OpenCode, and the 司令塔 (orchestrator)
                self.dotrect(rect(16.0, py, 76.0, py + 44.0), frame_c(th)); self.px_icon(&IC_ADD, 46.0, py + 22.0, th.dim); self.hits.push(Hit { r: rect(16.0, py, 76.0, py + 44.0), a: Act::New });
                for (ic, r2, a) in [(&IC_SLIDERS, rect(82.0, py, 182.0, py + 44.0), Act::AgentMenu), (&IC_ORCH, rect(188.0, py, SIDEBAR_W - 16.0, py + 44.0), Act::NewOrch)] { // prod134: the doors are icons (the hover names them)
                    self.dotrect(r2, frame_c(th)); self.px_icon(ic, (r2.left + r2.right) / 2.0, py + 22.0, th.dim);
                    self.hits.push(Hit { r: r2, a }); } }
        }
        let cat_x = SIDEBAR_W - 16.0 - 66.0;
        self.dotrule(16.0, h - 124.0, SIDEBAR_W - 16.0, h - 124.0, th.hair);
        for (i, gg) in ug.iter().enumerate() {
            let cy = h - 92.0 + 34.0 * i as f32;
            self.px_icon(if gg.label.starts_with('5') { &IC_CLOCK } else { &IC_CAL }, 26.0, cy, th.dim);
            self.usage_gauge(gg, rect(46.0, cy - 4.0, cat_x - 12.0, cy + 6.0));
        }
        if !ug.is_empty() { self.usage_r = Some(rect(12.0, h - 120.0, cat_x - 6.0, h - 40.0)); for i in 0..ug.len() { let cy = h - 92.0 + 34.0 * i as f32; self.hits.push(Hit { r: rect(12.0, cy - 15.0, cat_x - 6.0, cy + 15.0), a: Act::UsageBar(i) }); } } // prod48: one hover per bar
        self.dotrule(16.0, h - 37.0, cat_x - 12.0, h - 37.0, th.hair);
        self.mascot_block(m, h - 118.0); // prod53: the cat stays in every scene (it is also the way into the state / context panel); only its motion changes
        self.button("設定", rect(16.0, h - 34.0, 50.0, h - 10.0), th.acc, false, Act::SetOpen);
        // prod36: the archive button moved up to the session list header (see draw_inner); the foot keeps settings and scene only
        self.button("作業フォルダ", rect(SIDEBAR_W / 2.0 - 17.0, h - 34.0, SIDEBAR_W / 2.0 + 17.0, h - 10.0), th.acc, false, Act::OpenWorkdir); // prod44: the shown session's working folder in Explorer (settings | folder | scene)
        self.scene_button(rect(SIDEBAR_W - 50.0, h - 34.0, SIDEBAR_W - 16.0, h - 10.0));
        self.notice_bubble(m, h);
    }
    /// prod74: every notice (a failure, or the voice input's state) speaks from the cat: a bubble right above it, text wrapped in full.
    /// A click on the bubble copies the whole text; x closes it. Its hits go to the front, so the session rows under it never take the click.
    unsafe fn notice_bubble(&mut self, m: &Model, h: f32) {
        if m.notice.is_empty() { return; }
        let (th, g) = (self.th, self.g); let n0 = self.hits.len();
        let copied = m.copied == m.notice;
        let l = g.lay(&m.notice, &g.mono_s, SIDEBAR_W - 24.0 - 20.0 - 18.0);
        let ph = (g.height(&l) + 16.0 + if copied { 16.0 } else { 0.0 }).min(h - SIDE_BOTTOM - BAR_H - 16.0);
        let r = rect(12.0, h - 134.0 - ph, SIDEBAR_W - 12.0, h - 134.0);
        self.fill(r, th.bg); self.dotrect(r, if copied { th.text } else { th.soft });
        self.rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); self.text(&l, r.left + 10.0, r.top + 8.0, th.text);
        if copied { self.pxgrid(&IC_CHECK, r.left + 10.0, r.bottom - 22.0, 2.0, 2.0, th.ring); } // prod136: copied = a check, not a word
        self.rt.PopAxisAlignedClip();
        let tx = SIDEBAR_W - 16.0 - 33.0; // the tail points at the cat's head
        self.fill(rect(tx - 14.0, r.bottom - 2.0, tx + 14.0, r.bottom + 2.0), th.bg);
        self.pxgrid(&["XXXXXXX", ".XXXXX.", "..XXX..", "...X..."], tx - 12.0, r.bottom - 2.0, 4.0, DOT, th.soft);
        let xr = rect(r.right - 22.0, r.top + 2.0, r.right - 2.0, r.top + 22.0);
        self.pxgrid(&["X...X", ".X.X.", "..X..", ".X.X.", "X...X"], xr.left + 6.0, xr.top + 5.0, 2.0, DOT, th.dim);
        self.hits.push(Hit { r: xr, a: Act::NoticeClose }); self.hits.push(Hit { r, a: Act::NoticeCopy });
        let ov = self.hits.split_off(n0); self.hits.splice(0..0, ov);
    }
    /// prod74: the first-use question for the voice model, drawn here (it used to be an OS message box). Yes / No / a click outside all close it.
    unsafe fn draw_ask(&mut self, m: &Model, w: f32, h: f32) {
        if !m.ask_fetch { return; }
        let (th, g) = (self.th, self.g); let pw = 380.0f32.min(w - 24.0);
        let k = voice_kind(&m.cfg); // prod80: names the model that is picked in the settings (軽量 reads exactly as before)
        let l = g.lay(&format!("音声入力には認識モデル（{}）が必要です。\n\n取得元: {}\nサイズ: {}\n\n認識はこのPC内だけで行い、音声は送信しません。\n取得しますか？", k.model_name(), k.source(), k.size_label()), &g.ui_s, pw - 40.0);
        let ph = g.height(&l) + 44.0 + 54.0; let (x0, y0) = ((w - pw) / 2.0, ((h - ph) / 2.0).max(BAR_H + 4.0));
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line("音声入力", &g.ui_b, rect(x0 + 20.0, y0 + 14.0, x0 + pw - 20.0, y0 + 36.0), th.text);
        self.text(&l, x0 + 20.0, y0 + 44.0, th.soft);
        let by = pr.bottom - 38.0;
        self.button("取得する", rect(x0 + pw - 20.0 - 168.0, by, x0 + pw - 20.0 - 88.0, by + 26.0), th.acc, true, Act::AskYes);
        self.button("やめる", rect(x0 + pw - 20.0 - 78.0, by, x0 + pw - 20.0, by + 26.0), th.acc, false, Act::AskNo);
        self.hits.push(Hit { r: pr, a: Act::Nop }); self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::AskNo });
    }
    unsafe fn ctx_gauge(&mut self, m: &Model, sid: u32, r: D2D_RECT_F) {
        let th = self.th; let e = &m.usage["ctx"][sid.to_string()];
        if m.sessions.get(&sid).is_some_and(|s| is_cli(&s.agent)) { return; } // prod119: the gauge is Claude Code's own context count; OpenCode has none to show
        let (t, mx) = (e["tokens"].as_u64().unwrap_or(0), e["max"].as_u64().unwrap_or(200_000));
        let cols = ((r.right - r.left - 8.0) / 4.0) as usize; let n = anim::gauge_cols(t, mx, cols);
        self.dotrect(r, if t == 0 { th.dim } else { th.text });
        if mx > 0 && t * 100 / mx >= 85 { self.dotrect(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), th.text); } // nearly full: a second outline
        for i in 0..n { self.pxgrid(&["X", "X"], r.left + 5.0 + i as f32 * 4.0, r.top + 3.0, 5.0, DOT, th.text); }
        self.hits.push(Hit { r: rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), a: Act::Panel(sid) });
    }
    /// prod21: a usage window as a shape, never as a row of digits. Dot theme = dot columns (same idiom as the
    /// context gauge); other themes = a filled track. The forecast marker sits above it only when one exists.
    unsafe fn usage_gauge(&self, g: &UsageGauge, r: D2D_RECT_F) {
        let th = self.th; let cols = 20usize; let pitch = (r.right - r.left) / cols as f32;
        let n = anim::gauge_cols(g.used, g.scale, cols);
        if th.dot {
            let units = anim::gauge_units(g.used, g.scale, cols, 3); // prod34: 3 dot-heights per column, so the fill is the nearest 1/60 of used/scale (was: whole columns, 1/20)
            for i in 0..cols {
                let x = (r.left + i as f32 * pitch + (pitch - DOT) / 2.0).round();
                let lit = units.saturating_sub(i * 3).min(3); // dots lit in this column, from the bottom
                for k in 0..3usize { let y = r.top + 6.0 - 3.0 * k as f32; if k < lit { self.pxgrid(&["X"], x, y, 3.0, DOT, th.text); } else if k == 0 { self.pxgrid(&["X"], x, y, 3.0, DOT, mix(th.hair, th.text, 0.35)); } }
            }
        } else {
            let rad = (r.bottom - r.top) / 2.0;
            self.fshape(r, mix(th.bg, th.text, 0.10), rad, 1.0);
            if n > 0 { self.fshape(rect(r.left, r.top, r.left + pitch * n as f32, r.bottom), if th.mono { th.text } else { th.acc }, rad, 1.0); }
            self.sshape(r, mix(th.bg, th.text, 0.18), rad, 1.0);
        }
        if let Some(p) = usage_marker(g) { // "runs out at this pace": nearer the right = sooner; none without a cap
            let x = (r.left + p * (r.right - r.left)).clamp(r.left, r.right - 6.0).round();
            if th.dot { self.pxgrid(&["X...X", ".X.X.", "..X.."], x - 5.0, r.top - 9.0, 2.0, DOT, th.text); }
            else { self.fill(rect(x - 1.0, r.top - 6.0, x + 1.0, r.top - 1.0), th.text); self.fill(rect(x - 3.0, r.top - 7.0, x + 3.0, r.top - 5.0), th.text); }
        }
    }
    /// prod20 #4: the settings screen. Five rows, all backed by config.json keys; nothing is written until the user changes a row.
    unsafe fn draw_settings(&mut self, m: &Model, w: f32, h: f32) {
        let Some(st) = &m.set else { return };
        let (th, g) = (self.th, self.g); let c = &m.cfg;
        let (x0, pw, _, _) = pick_layout(w, m.picking(), true, side_w(m)); let y0 = BAR_H + 56.0;
        let rows = settings_rows(m); let n = rows.len(); let rh = settings_rh(h, settings_vis(m, h)); // prod71: 46 whenever the panel fits this window (byte-identical), tightened only when a zoomed screen runs short
        let pr = rect(x0, y0, x0 + pw, y0 + 62.0 + rh * settings_vis(m, h) as f32 + 40.0); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line("設定", &g.ui_h, rect(x0 + 18.0, y0 + 14.0, x0 + 200.0, y0 + 40.0), th.text);
        self.button("閉じる", rect(x0 + pw - 76.0, y0 + 14.0, x0 + pw - 16.0, y0 + 38.0), th.acc, false, Act::SetClose);
        self.button("キー割り当て", rect(x0 + pw - 84.0 - 108.0, y0 + 14.0, x0 + pw - 84.0, y0 + 38.0), th.acc, false, Act::KeyOpen); // prod95: the list opens beside the panel (p71's 11 rows keep their geometry)
        let perm = c["default_permission_mode"].as_str().unwrap_or("default");
        let local_src = c["summary_source"].as_str() == Some("local");
        let fam = |k: &str, d: &str, ev: &str| -> String { if proto::env(ev).is_some() { format!("{}（環境変数で上書き中）", proto::env(ev).unwrap_or_default()) } else { let n = c[k].as_str().unwrap_or(""); if n.is_empty() { format!("{d}（既定）") } else { n.to_string() } } };
        let vis = settings_vis(m, h); let top = m.set_top.min(n - vis);
        let vals: [(&str, String); 30] = [
            ("テーマ", th.name.to_string()),
            ("権限モード（新規セッションの初期値）", perm_label(perm).to_string()),
            ("アニメーション", scene_label(m.scene).to_string()),
            ("ローカルLLMのURL（要約・タイトル用）", { let u = jstr(&c["title_llm"]["url"]); if u.is_empty() { "（未設定）".to_string() } else { u } }),
            ("新規セッションの作業フォルダ", jstr(&c["default_cwd"])),
            ("要約・タイトルを作るAI", if local_src { "ローカルLLM（Pro の枠は使わない）".to_string() } else { "Claude（既定。Pro の枠を少し使う）".to_string() }),
            ("画面の文字のフォント", fam("ui_font", DEF_UI_FONT, "UI_FONT")),
            ("ターミナルのフォント", fam("mono_font", DEF_MONO_FONT, "MONO_FONT")),
            ("Board: 右のチャット画面を外側クリックで閉じる", if c["board_outside_close"].as_bool().unwrap_or(true) { "オン（既定）".to_string() } else { "オフ".to_string() }),
            ("画面全体のズーム（Ctrl+ホイールでも変更可）", format!("{}%", m.ui_zoom)),
            ("音声入力のモデル（初回のみダウンロード）", { let k = voice_kind(&m.cfg); let base = if k == hachiware::voice::Kind::Light { format!("{}（{}・既定）", k.label(), k.model_name()) } else { format!("{}（{}）", k.label(), k.model_name()) };
                if proto::env("VOICE_MODEL").is_some() { format!("{base}（保存先は環境変数で上書き中）") } else { base } }),
            ("ログオン時にハチワレとスマホ連携を自動起動する", if c["remote"]["autostart"] == true { "オン（Windows ログオン時にハチワレとサーバーが起動。Tailscale 内のみ）".to_string() } else { "オフ（既定）".to_string() }),
            ("子ワーカー（このPCで使えるAI。定義がすべて）", workers_value(c)),
            ("OpenCode のモデル", model_value(c, Agent::OpenCode)), ("Codex のモデル", model_value(c, Agent::Codex)), ("Antigravity のモデル", model_value(c, Agent::Antigravity)),
            ("司令塔への振り分け方針（空なら中立）", { let p = workers::policy(c); if p.is_empty() { "（未設定）".to_string() } else { p } }),
            ("キー割り当て（ショートカット）", keys_value(c)),
            ("既定のテンプレート（新規セッションで最初に使う）", { let n = tpl_default_name(c); if c["default_template"].as_str().is_some() { n } else { format!("{n}（先頭・既定）") } }),
            ("既定のモデル（テンプレートの引数に --model が無いときだけ使う）", opt_text(c["default_model"].as_str().unwrap_or(""), "指定なし（Claude Code の既定）")),
            ("既定のエフォート（テンプレートの引数に --effort が無いときだけ使う）", opt_text(c["default_effort"].as_str().unwrap_or(""), "指定なし（Claude Code の既定）")),
            ("テンプレートの編集（名前・コマンド・権限・作業フォルダ ほか）", format!("{} 件（既定: {}）", tpl_stored(c), tpl_default_name(c))),
            ("スマホ連携（リモートサーバー）", remote_value(c)),
            ("スマホのペアリング（QR）", format!("ペアリング済み {} 台。クリックで QR を表示", c["_remote"]["devices"].as_array().map_or(0, |d| d.len()))),
            ("ローカルLLMのモデル名（空ならサーバー既定）", opt_text(c["title_llm"]["model"].as_str().unwrap_or(""), "（サーバー既定）")),
            ("要約用の Claude コマンド（空なら claude）", opt_text(c["summary_claude_cmd"].as_str().unwrap_or(""), "claude（既定）")),
            ("使用量ゲージ: 5時間枠の起点（空なら既定）", opt_text(c["usage_anchor_5h"].as_str().unwrap_or(""), "（既定）")),
            ("使用量ゲージ: 週枠の起点（空なら既定）", opt_text(c["usage_anchor_week"].as_str().unwrap_or(""), "（既定）")),
            ("スマホ連携のポート（変えるとサーバーが入れ替わり、QR は作り直し）", match c["remote"]["port"].as_u64() { Some(p) => p.to_string(), None => format!("{}（既定）", hachiware::remote::DEFAULT_PORT) }),
            ("使用中のウィンドウの縁を Windows のアクセントカラーにする", if border_setting(c) { "オン（既定）".to_string() } else { "オフ".to_string() }), // prod142
        ];
        for (slot, &i) in rows.iter().skip(top).take(vis).enumerate() {
            let (lab, val) = &vals[i];
            let ry = y0 + 54.0 + rh * slot as f32; let rr = rect(x0 + 12.0, ry, x0 + pw - 12.0, ry + rh - 6.0);
            let editing = st.edit == Some(i); let chosen = m.optpick == Some(i) || m.fontpick.map(|(mono, _)| i == if mono { 7 } else { 6 }).unwrap_or(false) || (i == 17 && m.keypick.is_some()) || (i == 21 && m.tpl.is_some()) || (i == 23 && m.pairp.is_some());
            let tight = rh < 45.0; // prod71: a tightened row puts label and value on ONE line so both stay readable on short/zoomed screens; rows at the default pitch (46) draw exactly as before. prod138: was < 40 - at a pitch of 40..46 the two-line layout cut the value text off at the row border (the 子ワーカー rows made 13 rows the usual case on a 780px window)
            if tight {
                let v = if editing { format!("{}▏", st.buf) } else { val.clone() };
                self.line(&format!("{lab}  {v}"), &g.ui_s, rect(rr.left + 8.0, rr.top + 3.0, rr.right - 6.0, rr.bottom - 2.0), th.soft);
            } else {
                self.line(lab, &g.ui_s, rect(rr.left + 10.0, rr.top + 4.0, rr.right - 14.0, rr.top + 22.0), th.dim);
                let shown = if editing { format!("{}▏", st.buf) } else { val.clone() };
                self.line(&shown, &g.mono_s, rect(rr.left + 10.0, rr.top + 22.0, rr.right - 14.0, rr.bottom - 2.0), if editing { th.text } else { th.soft });
            }
            self.dotrect(rr, if editing || chosen { th.text } else { th.hair });
            self.hits.push(Hit { r: rr, a: Act::SetRow(i) });
        }
        if vis < n { // prod139: the rows scroll - a thin bar on the panel's right edge shows where the window sits
            let (t0, t1) = (y0 + 54.0, y0 + 54.0 + rh * vis as f32 - 6.0); let len = t1 - t0; let th_h = (len * vis as f32 / n as f32).max(14.0);
            let ty = t0 + (len - th_h) * (top as f32 / (n - vis) as f32);
            self.fill(rect(x0 + pw - 8.0, t0, x0 + pw - 6.0, t1), th.hair); self.fill(rect(x0 + pw - 9.0, ty, x0 + pw - 5.0, ty + th_h), th.dim);
        }
        let note_top = y0 + 62.0 + rh * vis as f32 + 10.0; // prod71: on a very short zoomed screen even the tightened panel can run past the window - draw the note only when it really fits there
        if note_top + 20.0 <= h { let msg = if vis < n { format!("文字欄はクリックして入力、Enter で保存、Esc で取消。ホイールで上下（{}〜{} / {} 行）", top + 1, top + vis, n) } else { "文字欄はクリックして入力、Enter で保存、Esc で取消。ほかの行は一覧から選びます。".to_string() };
            self.line(&msg, &g.mono_s, rect(x0 + 18.0, note_top, x0 + pw - 10.0, y0 + 62.0 + rh * vis as f32 + 30.0), th.dim); }
        self.hits.push(Hit { r: pr, a: Act::Nop });
        self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: if m.keypick.is_some() { Act::KeyClose } else if m.picking() { Act::FontClose } else { Act::SetClose } }); // outside click closes the open list first
    }
    /// prod32: pick a family from every font installed on this PC. Row 0 = back to the built-in default; each name is drawn in its own face.
    unsafe fn draw_fontpick(&mut self, m: &Model, w: f32, h: f32) {
        if let Some(row) = m.optpick { return self.draw_optpick(m, row, w, h); }
        let Some((mono, top)) = m.fontpick else { return };
        let (th, g) = (self.th, self.g);
        let rh = 28.0; let (_, _, x0, pw) = pick_layout(w, true, m.set.is_some(), side_w(m)); let y0 = BAR_H + 56.0; let ph = settings_panel_h(m, h); let n = fontpick_rows(ph);
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line(if mono { "ターミナルのフォント" } else { "画面の文字のフォント" }, &g.ui_b, rect(x0 + 16.0, y0 + 12.0, x0 + pw - 60.0, y0 + 34.0), th.text);
        self.button("閉じる", rect(x0 + pw - 50.0, y0 + 10.0, x0 + pw - 14.0, y0 + 34.0), th.acc, false, Act::FontClose);
        let cur = m.cfg[if mono { "mono_font" } else { "ui_font" }].as_str().unwrap_or("");
        for k in 0..n {
            let idx = top + k; if idx > m.fonts.len() { break; }
            let rr = rect(x0 + 10.0, y0 + 46.0 + rh * k as f32, x0 + pw - 10.0, y0 + 46.0 + rh * (k + 1) as f32);
            let name = if idx == 0 { if mono { DEF_MONO_FONT } else { DEF_UI_FONT } } else { m.fonts[idx - 1].as_str() };
            let on = if idx == 0 { cur.is_empty() } else { cur == name };
            let u: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let f = self.g.dw.CreateTextFormat(PCWSTR(u.as_ptr()), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 14.0, w!("ja-jp")).unwrap();
            self.line(&format!("{} {}{}", if on { "●" } else { "○" }, name, if idx == 0 { "（既定）" } else { "" }), &f, rect(rr.left + 8.0, rr.top + 3.0, rr.right - 4.0, rr.bottom), if on { th.text } else { th.soft });
            if on { self.dotrect(rr, th.text); }
            self.hits.push(Hit { r: rr, a: Act::PickFont(idx) });
        }
        self.hits.push(Hit { r: pr, a: Act::Nop });
        if m.set.is_none() { self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::FontClose }); } // beside the settings, the settings' own click-eater closes the list
    }
    /// prod68: a settings choice as a list, drawn like the font picker (same panel, rows, marks, 閉じる)
    unsafe fn draw_optpick(&mut self, m: &Model, row: usize, w: f32, h: f32) {
        let (th, g) = (self.th, self.g); let (title, opts, cur) = opt_list(m, row, th.name);
        let rh = 28.0; let (_, _, x0, pw) = pick_layout(w, true, m.set.is_some(), side_w(m)); let y0 = BAR_H + 56.0; let ph = settings_panel_h(m, h);
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line(title, &g.ui_b, rect(x0 + 16.0, y0 + 12.0, x0 + pw - 60.0, y0 + 34.0), th.text);
        self.button("閉じる", rect(x0 + pw - 50.0, y0 + 10.0, x0 + pw - 14.0, y0 + 34.0), th.acc, false, Act::FontClose);
        let vis = fontpick_rows(ph); let top = m.opt_top.min(opts.len().saturating_sub(vis)); // prod138: a long list (the model names) scrolls
        let defined = workers::enabled(&m.cfg);
        for (k, (lab, id)) in opts.iter().enumerate().skip(top).take(vis).map(|(i, o)| (i - top, o)) {
            let rr = rect(x0 + 10.0, y0 + 46.0 + rh * k as f32, x0 + pw - 10.0, y0 + 46.0 + rh * (k + 1) as f32); let on = if row == 12 { Agent::from_name(id).is_some_and(|a| defined.contains(&a)) } else { *id == cur };
            self.line(&format!("{} {}", if on { "●" } else { "○" }, lab), &g.ui_s, rect(rr.left + 8.0, rr.top + 3.0, rr.right - 4.0, rr.bottom), if on { th.text } else { th.soft });
            if on { self.dotrect(rr, th.text); }
            self.hits.push(Hit { r: rr, a: Act::PickFont(top + k) });
        }
        self.hits.push(Hit { r: pr, a: Act::Nop }); if m.set.is_none() { self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::FontClose }); }
    }
    /// prod95: the keybinding list. It shows every action id, its effective key (config.json wins), whether it was
    /// changed, and a ⚠ when two actions share a key. prod96 rows are drawn dim and cannot record yet; the user
    /// clicks a row and presses the key (recording happens in WM_KEYDOWN, saving to config.json).
    unsafe fn draw_keypick(&mut self, m: &Model, w: f32, h: f32) {
        let Some(sel) = m.keypick else { return };
        let (th, g) = (self.th, self.g);
        let (mut x0, mut pw) = { let (_, _, x, p) = pick_layout(w, true, m.set.is_some(), side_w(m)); (x, p) };
        // prod95: at a zoomed / narrow window the settings panel and this list cannot sit side by side (the pair would
        // run off the right edge). The list then centres alone and covers the panel - it is drawn second and owns clicks.
        if m.set.is_some() && x0 + pw > w - 4.0 { let (_, _, x, p) = pick_layout(w, true, false, side_w(m)); x0 = x; pw = p; }
        let y0 = BAR_H + 56.0; let ph = settings_panel_h(m, h);
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line("キー割り当て", &g.ui_b, rect(x0 + 16.0, y0 + 12.0, x0 + pw - 60.0, y0 + 34.0), th.text);
        self.button("閉じる", rect(x0 + pw - 50.0, y0 + 10.0, x0 + pw - 14.0, y0 + 34.0), th.acc, false, Act::KeyClose);
        let rh = 26.0; let n = keypick_rows(ph); let top = m.key_top.min(keypick_max(ph));
        let conflicted: std::collections::BTreeSet<String> = keys::conflicts(&m.cfg).into_iter().map(|(a, _)| a).collect();
        for k in 0..n {
            let i = top + k; let Some(sp) = keys::SPECS.get(i) else { break };
            let rr = rect(x0 + 10.0, y0 + 44.0 + rh * k as f32, x0 + pw - 10.0, y0 + 44.0 + rh * (k + 1) as f32);
            let next = sp.phase == keys::Phase::Next;
            let rec = m.key_rec && sel == i;
            let key = keys::effective(&m.cfg, sp.id).display();
            let mark = if rec { "●" } else if sel == i { "▸" } else { " " };
            let shown = if rec { "キーを押してください…".to_string() } else if next { format!("{key}（次回）") } else { key };
            let col = if next { th.dim } else if rec || sel == i { th.text } else { th.soft };
            self.line(&format!("{mark}{}  {shown}", sp.label), &g.ui_s, rect(rr.left + 8.0, rr.top + 4.0, rr.right - 24.0, rr.bottom), col);
            if conflicted.contains(sp.id) { self.line("⚠", &g.ui_s, rect(rr.right - 22.0, rr.top + 4.0, rr.right - 4.0, rr.bottom), th.text); }
            if rec || sel == i { self.dotrect(rr, th.text); }
            self.hits.push(Hit { r: rr, a: Act::KeyRow(i) });
        }
        let fy = y0 + ph - 64.0;
        self.button("既定に戻す", rect(x0 + 16.0, fy, x0 + 112.0, fy + 26.0), th.acc, false, Act::KeyResetAll);
        let hint = if m.key_rec { "Esc で取り消し（修飾キーだけでは確定しません）".to_string() }
            else if let Some(sp) = keys::SPECS.get(sel) {
                if sp.phase == keys::Phase::Next { format!("{} は prod96 で実装します（今は変更できません）", sp.id) }
                else { format!("行をクリック → 次のキーを押すと保存（{}）", if keys::is_changed(&m.cfg, sp.id) { "変更済み" } else { "既定" }) }
            } else { String::new() };
        self.line(&hint, &g.mono_s, rect(x0 + 16.0, fy + 32.0, x0 + pw - 14.0, fy + 56.0), th.dim);
        self.hits.push(Hit { r: pr, a: Act::Nop });
        if m.set.is_none() { self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::KeyClose }); }
    }
    /// prod139: one icon cell (hit area = the cell); `on` frames it
    unsafe fn icell(&mut self, r: D2D_RECT_F, ic: &[&str; 7], col: u32, on: bool, act: Act) {
        self.px_icon(ic, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, col); if on { self.dotrect(r, self.th.text); } self.hits.push(Hit { r, a: act });
    }
    /// prod139: the template editor - the list of templates (★ = the default) on top, the selected one's fields below. Built-ins are shown but read-only.
    unsafe fn draw_tpl(&mut self, m: &Model, w: f32, h: f32) {
        let Some(tu) = &m.tpl else { return };
        let (th, g) = (self.th, self.g); let c = &m.cfg;
        let (mut x0, mut pw) = { let (_, _, x, p) = pick_layout(w, true, m.set.is_some(), side_w(m)); (x, p) }; if pw < 400.0 { let (_, _, x, p) = pick_layout(w, true, false, side_w(m)); x0 = x; pw = p; } // a narrow / zoomed window: the editor centres alone over the settings panel, like the keybinding list
        let y0 = BAR_H + 56.0; let ph = settings_panel_h(m, h);
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line("テンプレート", &g.ui_b, rect(x0 + 16.0, y0 + 12.0, x0 + pw - 190.0, y0 + 34.0), th.text);
        self.button("閉じる", rect(x0 + pw - 50.0, y0 + 10.0, x0 + pw - 14.0, y0 + 34.0), th.acc, false, Act::FontClose);
        let list = tpl_list(c); let sel = tu.sel.min(list.len().saturating_sub(1)); let editable = list.get(sel).is_some_and(|x| x.1);
        let cx = x0 + pw - 50.0 - 14.0 - 32.0; // add / duplicate / delete, left of 閉じる (a gap keeps the minus from reading as another close)
        self.icell(rect(cx - 64.0, y0 + 9.0, cx - 32.0, y0 + 35.0), &IC_ADD, th.text, false, Act::Ed(140));
        self.icell(rect(cx - 32.0, y0 + 9.0, cx, y0 + 35.0), &IC_COPY, th.text, false, Act::Ed(141));
        self.icell(rect(cx, y0 + 9.0, cx + 32.0, y0 + 35.0), &IC_MIN, if editable { th.text } else { th.dim }, tu.arm, if editable { Act::Ed(142) } else { Act::Nop });
        let dn = tpl_default_name(c); let lrows = tpl_list_rows(ph); let top = tu.top.min(list.len().saturating_sub(lrows));
        for k in 0..lrows {
            let Some((t, ed)) = list.get(top + k) else { break }; let ed = *ed;
            let idx = top + k; let rr = rect(x0 + 10.0, y0 + 44.0 + 26.0 * k as f32, x0 + pw - 10.0, y0 + 44.0 + 26.0 * (k + 1) as f32);
            let name = t["name"].as_str().unwrap_or(""); let isdef = ed && name == dn;
            self.line(&format!("{}{}", name, if ed { String::new() } else { "（組み込み）".to_string() }), &g.ui_s, rect(rr.left + 30.0, rr.top + 4.0, rr.right - 100.0, rr.bottom), if idx == sel { th.text } else if ed { th.soft } else { th.dim });
            self.line(&format!("{}{}", workers::label(tpl_agent(t)), if t["orchestrate"] == true { " 司令塔" } else { "" }), &g.mono_s, rect(rr.right - 98.0, rr.top + 5.0, rr.right - 6.0, rr.bottom), th.dim);
            if idx == sel { self.dotrect(rr, th.text); }
            if ed { let sr = rect(rr.left, rr.top, rr.left + 26.0, rr.bottom); self.line(if isdef { "★" } else { "☆" }, &g.ui_s, rect(sr.left + 6.0, sr.top + 4.0, sr.right, sr.bottom), if isdef { th.text } else { th.dim }); self.hits.push(Hit { r: sr, a: Act::Ed(200 + idx.min(99)) }); } // the star's hit goes first: the first hit under the pointer wins
            self.hits.push(Hit { r: rr, a: Act::Ed(idx.min(99)) });
        }
        let fy0 = y0 + 44.0 + 26.0 * lrows as f32 + 10.0; self.fill(rect(x0 + 10.0, fy0 - 5.0, x0 + pw - 10.0, fy0 - 4.0), th.hair);
        if let Some((t, _)) = list.get(sel) {
            let ag = tpl_agent(t); let claude = ag == Agent::Claude; let st = m.set.as_ref();
            let lw = 100.0; let mut y = fy0;
            let label = |me: &Self, y: f32, s: &str| me.line(s, &g.ui_s, rect(x0 + 16.0, y + 5.0, x0 + 16.0 + lw, y + 26.0), th.dim);
            let field = |me: &mut Self, y: f32, id: usize, val: String| {
                let rr = rect(x0 + 16.0 + lw, y + 1.0, x0 + pw - 14.0, y + 27.0); let editing = st.is_some_and(|s| s.edit == Some(id));
                let shown = if editing { format!("{}▏", st.map(|s| s.buf.as_str()).unwrap_or("")) } else { val };
                me.line(&shown, &g.mono_s, rect(rr.left + 6.0, rr.top + 4.0, rr.right - 4.0, rr.bottom), if editing { th.text } else if editable { th.soft } else { th.dim });
                me.dotrect(rr, if editing { th.text } else { th.hair }); if editable { me.hits.push(Hit { r: rr, a: Act::Ed(id) }); } };
            label(self, y, "名前"); field(self, y, 100, jstr_or(&t["name"])); y += 28.0;
            label(self, y, "エージェント");
            let cw = (pw - 30.0 - lw) / 4.0; let defd = workers::enabled(c);
            for (k, a) in workers::ALL.iter().enumerate() { let rr = rect(x0 + 16.0 + lw + cw * k as f32, y + 1.0, x0 + 16.0 + lw + cw * (k + 1) as f32 - 3.0, y + 27.0); let on = *a == ag; let can = defd.contains(a) && editable;
                self.line(&format!("{}{}", if on { "● " } else { "○ " }, workers::label(*a)), &g.ui_s, rect(rr.left + 4.0, rr.top + 4.0, rr.right, rr.bottom), if on { th.text } else if can { th.soft } else { th.dim });
                if on { self.dotrect(rr, th.text); } if can { self.hits.push(Hit { r: rr, a: Act::Ed(110 + k) }); } }
            y += 28.0;
            if claude { label(self, y, "コマンド"); field(self, y, 101, t["command"].as_str().unwrap_or("claude").to_string()); y += 28.0; }
            label(self, y, "引数"); field(self, y, 102, workers::args_join(&tpl_args(t))); y += 28.0;
            label(self, y, "作業フォルダ"); field(self, y, 103, opt_text(t["cwd"].as_str().unwrap_or(""), "（既定の作業フォルダ）")); y += 28.0;
            label(self, y, "権限");
            let pc = (pw - 30.0 - lw) / TPL_PERMS.len() as f32; let cur = t["permission_mode"].as_str().unwrap_or("");
            for (k, (lab, v)) in TPL_PERMS.iter().enumerate() { let rr = rect(x0 + 16.0 + lw + pc * k as f32, y + 1.0, x0 + 16.0 + lw + pc * (k + 1) as f32 - 3.0, y + 27.0); let on = *v == cur;
                self.line(*lab, &g.ui_s, rect(rr.left + 4.0, rr.top + 4.0, rr.right, rr.bottom), if on { th.text } else if editable { th.soft } else { th.dim });
                if on { self.dotrect(rr, th.text); } if editable { self.hits.push(Hit { r: rr, a: Act::Ed(120 + k) }); } }
            y += 28.0;
            if claude {
                label(self, y, "アドバイザー"); field(self, y, 104, opt_text(t["advisor"].as_str().unwrap_or(""), "（なし）")); y += 28.0;
                label(self, y, "司令塔");
                let rr = rect(x0 + 16.0 + lw, y + 1.0, x0 + pw - 14.0, y + 27.0); let on = t["orchestrate"] == true;
                self.line(if on { "● 司令塔として使う（作業を子ワーカーへ振り分ける）" } else { "○ 司令塔として使わない" }, &g.ui_s, rect(rr.left + 6.0, rr.top + 4.0, rr.right, rr.bottom), if on { th.text } else if editable { th.soft } else { th.dim });
                if on { self.dotrect(rr, th.text); } if editable { self.hits.push(Hit { r: rr, a: Act::Ed(130) }); } y += 28.0;
            }
            let hint = if editable { "文字欄はクリックして入力、Enter で保存、Esc で取消。★ で既定のテンプレートにします。" } else { "組み込みは書き換えられません。複製（右上）すると編集できるコピーができます。" };
            if y + 20.0 <= y0 + ph { self.line(hint, &g.mono_s, rect(x0 + 16.0, y + 6.0, x0 + pw - 10.0, y + 26.0), th.dim); }
        }
        self.hits.push(Hit { r: pr, a: Act::Nop });
    }
    /// prod139: pairing a phone. A QR of the host's one-time address (drawn as squares, white on dark themes too: scanners need that contrast), and the paired devices with a revoke cell each.
    unsafe fn draw_pair(&mut self, m: &Model, w: f32, h: f32) {
        let Some(pu) = &m.pairp else { return };
        let (th, g) = (self.th, self.g); let r = &m.cfg["_remote"];
        let (mut x0, mut pw) = { let (_, _, x, p) = pick_layout(w, true, m.set.is_some(), side_w(m)); (x, p) }; if pw < 400.0 { let (_, _, x, p) = pick_layout(w, true, false, side_w(m)); x0 = x; pw = p; }
        let y0 = BAR_H + 56.0; let ph = settings_panel_h(m, h);
        let pr = rect(x0, y0, x0 + pw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        self.line("スマホのペアリング", &g.ui_b, rect(x0 + 16.0, y0 + 12.0, x0 + pw - 60.0, y0 + 34.0), th.text);
        self.button("閉じる", rect(x0 + pw - 50.0, y0 + 10.0, x0 + pw - 14.0, y0 + 34.0), th.acc, false, Act::FontClose);
        let mut y = y0 + 46.0; let running = r["running"] == true;
        if !running { self.line("スマホ連携が動いていません。設定の「スマホ連携」をオンにしてから開いてください。", &g.ui_s, rect(x0 + 16.0, y, x0 + pw - 12.0, y + 20.0), th.soft);
            if let Some(e) = r["error"].as_str().filter(|e| !e.is_empty()) { self.line(e, &g.mono_s, rect(x0 + 16.0, y + 22.0, x0 + pw - 12.0, y + 42.0), th.dim); } y += 52.0; }
        else {
            let expired = pu.at != 0 && now_ms().saturating_sub(pu.at) > PAIR_TTL_MS;
            match hachiware::remote::qr_modules(&pu.url) {
                Ok((side, dark)) if !pu.url.is_empty() => {
                    let quiet = 4usize; let tot = side + quiet * 2; let cell = (((ph - 46.0 - 150.0).min(pw - 40.0) / tot as f32).floor()).clamp(2.0, 6.0);
                    let qx = x0 + (pw - cell * tot as f32) / 2.0; let qr = rect(qx, y, qx + cell * tot as f32, y + cell * tot as f32);
                    self.fill(qr, 0xffffff);
                    for yy in 0..side { let mut xx = 0; while xx < side { if dark[yy * side + xx] { let s0 = xx; while xx < side && dark[yy * side + xx] { xx += 1; }
                        self.fill(rect(qx + cell * (quiet + s0) as f32, y + cell * (quiet + yy) as f32, qx + cell * (quiet + xx) as f32, y + cell * (quiet + yy + 1) as f32), 0x000000); } else { xx += 1; } } }
                    if expired { self.fill(qr, mix(th.bg, 0xffffff, 0.12)); self.line("期限切れです。右の更新で作り直します", &g.ui_s, rect(qr.left + 12.0, qr.top + qr.bottom.min(qr.top + 40.0) - qr.top, qr.right - 8.0, qr.bottom), th.text); }
                    y = qr.bottom + 8.0;
                    self.icell(rect(x0 + pw - 44.0, y0 + 44.0, x0 + pw - 14.0, y0 + 72.0), &IC_UNDO, th.text, false, Act::Ed(150));
                }
                _ => { self.line("QR を作っています…", &g.ui_s, rect(x0 + 16.0, y, x0 + pw - 12.0, y + 20.0), th.soft); y += 28.0; }
            }
            self.line("スマホのカメラで読み取ります。120 秒で期限切れ、1回だけ有効です。", &g.mono_s, rect(x0 + 16.0, y, x0 + pw - 12.0, y + 20.0), th.dim); y += 28.0;
        }
        let devs = r["devices"].as_array().cloned().unwrap_or_default();
        self.line(&format!("ペアリング済みの機器（{} 台）", devs.len()), &g.ui_s, rect(x0 + 16.0, y, x0 + pw - 12.0, y + 20.0), th.text); y += 24.0;
        for (k, d) in devs.iter().enumerate().take(((y0 + ph - y - 8.0) / 28.0).floor().max(0.0) as usize) {
            let rr = rect(x0 + 10.0, y, x0 + pw - 10.0, y + 26.0);
            self.line(d["name"].as_str().unwrap_or("（名前なし）"), &g.ui_s, rect(rr.left + 8.0, rr.top + 4.0, rr.right - 40.0, rr.bottom), th.soft); self.dotrect(rr, th.hair);
            self.icell(rect(rr.right - 32.0, rr.top, rr.right - 4.0, rr.bottom), &IC_X, th.text, false, Act::Ed(160 + k.min(39))); y += 28.0;
        }
        self.hits.push(Hit { r: pr, a: Act::Nop });
    }
    /// prod45/78: the session card's menu (opened by the dots or a right click): 分岐 (known Claude id) and アーカイブ.
    /// prod127 / prod130: the "+ 選ぶ" popup - the independent picks (司令塔, permission, model, effort) and 作成. Replaces the old one-tap CLI list.
    unsafe fn draw_agent_menu(&mut self, m: &Model, w: f32, h: f32) {
        if !m.agent_menu { return; }
        let dr = self.hits.iter().filter(|hh| matches!(hh.a, Act::AgentMenu)).max_by(|a, b| a.r.top.total_cmp(&b.r.top)).map(|hh| hh.r) /* the dot look has its door at the list foot, the others in the header */.unwrap_or_else(|| top_btn(3));
        // prod134: icons only - one row of icon cells per axis (the hover names each one); the chosen cell is framed, a disabled axis (non-Claude) is dim and takes no click
        let (th, _g) = (self.th, self.g); let (mw, cw, rh) = (262.0f32, 40.0f32, 34.0f32); let np = &m.np; let cl = np.claude(); let ids = if np.agy() { agy_ids(&m.cfg) } else { Vec::new() };
        let ph = 12.0 + rh * 5.0 + 3.0 * 10.0 + 6.0;
        let x0 = dr.left.min(SIDEBAR_W - 8.0 - mw).max(8.0); let y0 = (if dr.top > h / 2.0 { dr.top - ph - 4.0 } else { dr.bottom + 4.0 }).min(h - ph - 8.0).max(BAR_H + 4.0); // above a door at the list foot, below one in the header
        let pr = rect(x0, y0, x0 + mw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        let mut y = y0 + 6.0;
        // order as on the phone and web forms: 司令塔 -> 権限 -> モデル -> エフォート, then 作成
        let cell = |me: &mut Self, x: f32, y: f32, on: bool, enabled: bool, act: Act, draw: &dyn Fn(&mut Self, f32, f32, u32)| {
            let rr = rect(x, y, x + cw - 4.0, y + rh - 4.0); let c = if !enabled { mix(th.bg, th.text, 0.25) } else if on { th.text } else { th.dim };
            draw(me, (rr.left + rr.right) / 2.0, (rr.top + rr.bottom) / 2.0, c);
            if enabled { if on { me.dotrect(rr, th.text); } me.hits.push(Hit { r: rr, a: act }); }
        };
        let gx = x0 + 12.0;
        cell(self, gx, y, np.orch && cl, cl, Act::NewOrchTog, &|me, cx, cy, c| me.px_icon(&IC_ORCH, cx, cy, c)); y += rh + 10.0;
        for (k, o) in PERM_PICKS.iter().enumerate() { cell(self, gx + cw * k as f32, y, np.perm == k, true, Act::NewPerm(k), &|me, cx, cy, c| me.px_icon(Self::perm_icon(o), cx, cy, c)); } y += rh + 10.0;
        for (pos, k) in new_model_idx(&m.cfg).into_iter().enumerate() { let (_, ag, md) = NEW_MODELS[k]; cell(self, gx + cw * pos as f32, y, np.mk == k, true, Act::NewMk(k), &|me, cx, cy, c| me.px_icon(Self::model_icon(ag, md), cx, cy, c)); } y += rh + 10.0;
        // prod141: for Antigravity the bars are the depths the chosen model really has (the ring = an id without one); each cell stands for a whole listed id
        let (base, level) = if np.agm.is_empty() { ("", 0) } else { workers::agy_split(&np.agm) };
        for k in 0..=EFFORT_PICKS.len() {
            let (on, en, act) = if np.agy() {
                let id = workers::agy_at(&ids, base, k);
                (level == k, if base.is_empty() { k == 0 } else { id.is_some() }, Act::NewAgy(id.unwrap_or("").to_string()))
            } else { (np.eff == k, cl, Act::NewEff(k)) };
            cell(self, gx + cw * k as f32, y, on, en, act, &|me, cx, cy, c| if k == 0 { me.px_icon(&IC_RING, cx, cy, c) } else { me.effort5(cx, cy, k, c) });
        }
        y += rh + 6.0;
        if np.agy() && !ids.is_empty() { // prod141: one glyph cannot tell models apart - their names sit in a list beside the popup
            let mut rows: Vec<(String, String, bool)> = vec![(String::new(), String::new(), np.agm.is_empty())]; // the first row is 既定: the ring glyph, no words
            rows.extend(workers::agy_bases(&ids).into_iter().map(|b| (b.to_string(), workers::agy_choose(&ids, b, level).unwrap_or("").to_string(), b == base)));
            let vis = agy_vis(h).min(rows.len()); let top = np.top.min(rows.len() - vis);
            let lh = 12.0 + AGY_ROW * vis as f32;
            let (lx, ly) = (x0 + mw + 6.0, y0.min(h - lh - 8.0).max(BAR_H + 4.0));
            let lr = rect(lx, ly, lx + 270.0, ly + lh); self.fill(lr, th.bg); self.dotrect(lr, th.text);
            for (i, (name, id, on)) in rows.into_iter().skip(top).take(vis).enumerate() {
                let rr = rect(lx + 6.0, ly + 6.0 + AGY_ROW * i as f32, lx + 264.0, ly + 4.0 + AGY_ROW * (i + 1) as f32);
                let c = if on { th.text } else { th.dim };
                if id.is_empty() { self.px_icon(&IC_RING, rr.left + 16.0, (rr.top + rr.bottom) / 2.0, c); } else { self.line(&name, &_g.mono_s, rect(rr.left + 8.0, rr.top + 4.0, rr.right - 4.0, rr.bottom), c); }
                if on { self.dotrect(rr, th.text); }
                self.hits.push(Hit { r: rr, a: Act::NewAgy(id) });
            }
            self.hits.push(Hit { r: lr, a: Act::Nop });
        }
        let gr = rect(x0 + mw - 12.0 - 56.0, y, x0 + mw - 12.0, y + rh - 4.0); self.button("作成", gr, th.acc, false, Act::NewGo);
        self.hits.push(Hit { r: pr, a: Act::Nop }); self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::MenuClose });
    }
    unsafe fn draw_card_menu(&mut self, m: &Model, w: f32, h: f32) {
        let Some(sid) = m.card_menu else { return }; let Some(s) = m.sessions.get(&sid) else { return };
        let cr = self.hits.iter().find(|hh| matches!(hh.a, Act::Select(i) if i == sid)).map(|hh| hh.r).unwrap_or(rect(0.0, BAR_H + 40.0, SIDEBAR_W, BAR_H + 120.0)); // a card scrolled out of view: the menu still opens (at the top)
        let (th, g) = (self.th, self.g); let (mw, rh) = (150.0f32, 28.0f32);
        let mut items: Vec<(&str, Act)> = Vec::new(); if s.forkable { items.push(("分岐", Act::Fork(sid))); } // prod78: any session with a known Claude Code session id can fork (a live one is left running)
        items.push(("アーカイブ", Act::Archive(sid))); // prod78: 終了 + 一覧から外す in one
        let ph = 12.0 + rh * items.len() as f32; let x0 = SIDEBAR_W - 16.0 - mw - 4.0; let y0 = (cr.top + 30.0).min(h - ph - 8.0).max(BAR_H + 4.0);
        let pr = rect(x0, y0, x0 + mw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        for (k, (lab, act)) in items.into_iter().enumerate() {
            let rr = rect(x0 + 8.0, y0 + 6.0 + rh * k as f32, x0 + mw - 8.0, y0 + 6.0 + rh * (k + 1) as f32);
            self.line(lab, &g.ui_s, rect(rr.left + 10.0, rr.top + 5.0, rr.right, rr.bottom), th.text); self.hits.push(Hit { r: rr, a: act });
        }
        self.hits.push(Hit { r: pr, a: Act::Nop }); self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::MenuClose });
    }
    /// prod20 #5: the model / effort menu under the chat header's button. The pick is stored on the session and applies at its next start / resume.
    unsafe fn draw_model_menu(&mut self, m: &Model, w: f32, h: f32) {
        let Some(s) = m.menu.and_then(|i| m.sessions.get(&i)) else { return };
        // prod33: two menus with one job each - the model button opens model / effort, the permission cell opens the permission mode only
        let Some(br) = self.hits.iter().find(|hh| if m.menu_perm { matches!(hh.a, Act::BandPerm(_)) } else if m.menu_eff { matches!(hh.a, Act::EffortMenu(_)) } else { matches!(hh.a, Act::ModelMenu(_)) }).map(|hh| hh.r) else { return };
        let (th, g) = (self.th, self.g); let (mw, rh) = (260.0, 24.0);
        let groups: Vec<(&str, String, Vec<(String, Act)>)> = if m.menu_perm {
            vec![("権限モード", s.perm_mode.clone(), PERM_PICKS.iter().map(|o| (perm_label(o).to_string(), Act::PickPerm(s.id, *o))).collect())]
        } else if m.menu_eff { // prod40: effort has its own entrance (the bars icon), so its menu holds effort only
            vec![("エフォート", s.effort.clone(), EFFORT_PICKS.iter().map(|o| (o.to_string(), Act::PickEffort(s.id, *o))).collect())]
        } else {
            vec![("モデル", s.model.clone(), MODEL_PICKS.iter().map(|o| (o.to_string(), Act::PickModel(s.id, *o))).collect())]
        };
        let pend = pend_start(s); let (cw, rh) = (40.0f32, 34.0f32);
        let ph = 10.0 + rh + 4.0 + 48.0;
        let x0 = (br.right - mw).max(SIDEBAR_W + 8.0); let y0 = (br.top - 6.0 - ph).max(BAR_H + 4.0); // the cell is in the band at the bottom, so the menu opens upward
        let pr = rect(x0, y0, x0 + mw, y0 + ph); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        let y = y0 + 8.0;
        // prod136: icons only (the hover names each); the chosen one is framed
        for (_, cur, opts) in groups {
            for (k, (_, act)) in opts.into_iter().enumerate() {
                let val = match &act { Act::PickModel(_, o) | Act::PickEffort(_, o) | Act::PickPerm(_, o) => o.to_string(), _ => String::new() }; let on = cur == val;
                let rr = rect(x0 + 12.0 + cw * k as f32, y, x0 + 12.0 + cw * (k + 1) as f32 - 4.0, y + rh - 4.0); let (cx, cy) = ((rr.left + rr.right) / 2.0, (rr.top + rr.bottom) / 2.0); let c = if on { th.text } else { th.dim };
                match &act { Act::PickPerm(_, o) => self.px_icon(Self::perm_icon(o), cx, cy, c), Act::PickModel(_, o) => self.px_icon(Self::model_icon("claude", o), cx, cy, c), Act::PickEffort(_, o) => self.effort5(cx, cy, EFFORT_PICKS.iter().position(|e| e == o).map_or(0, |i| i + 1), c), _ => {} }
                if on { self.dotrect(rr, th.text); }
                self.hits.push(Hit { r: rr, a: act });
            }
        }
        let y = y + rh + 4.0;
        self.line("選んだ値は次回の起動・再開から効きます", &g.mono_s, rect(x0 + 14.0, y, x0 + mw - 6.0, y + 20.0), th.dim);
        if pend { self.line("（起動中の分はそのままです）", &g.mono_s, rect(x0 + 14.0, y + 16.0, x0 + mw - 6.0, y + 36.0), th.dim); }
        self.hits.push(Hit { r: pr, a: Act::Nop });
        self.hits.push(Hit { r: rect(0.0, 0.0, w, h), a: Act::MenuClose });
    }
    /// prod23 #4: ONE line under the chat input: working folder / branch / permission mode / model·effort. The model button opens the menu (upward from here).
    /// In the dot look the folder and permission carry an icon and the full text is in the hover; segments that do not fit are dropped, the model always stays.
    /// prod40: the effort as three ascending bars; the bars up to the current level are lit, the rest stay dim (level 0 = 既定: all dim)
    unsafe fn effort_icon(&self, cx: f32, cy: f32, level: usize) {
        let th = self.th; let (x0, y0) = (cx - 9.5, cy - 9.5);
        for (i, (h, col)) in [(3usize, 1usize), (5, 3), (7, 5)].iter().enumerate() {
            let c = if i < level { th.text } else { mix(th.hair, th.text, 0.35) };
            let rows: Vec<&str> = (0..7).map(|r| if r >= 7 - h { "X" } else { " " }).collect();
            self.br.SetColor(&rgb(c));
            for (r, ch) in rows.iter().enumerate() { if *ch == "X" { let (px, py) = ((x0 + *col as f32 * 3.0).round(), (y0 + r as f32 * 3.0).round()); self.rt.FillRectangle(&rect(px, py, px + DOT, py + DOT), &self.br); } }
        }
    }
    /// prod60: the voice input button. Its face says the state (microphone / stop / clock / download); listening is the one filled-in (primary) look.
    unsafe fn mic_button(&mut self, m: &Model, sid: u32, r: D2D_RECT_F) {
        let th = self.th;
        let (lab, c, primary) = match m.mic { Mic::Idle => ("音声", th.acc, false), Mic::Listening(x) if x == sid => ("停止", th.acc, true), Mic::Listening(_) | Mic::Busy(_) | Mic::Fetching => (if m.mic == Mic::Fetching { "取得中" } else if matches!(m.mic, Mic::Busy(_)) { "変換中" } else { "音声" }, th.dim, false) };
        self.button(lab, r, c, primary, Act::Mic);
        if matches!(m.mic, Mic::Listening(x) if x == sid) && m.scene != Scene::Eco { // prod77: level bars (省電 = none); a quiet room keeps them at one dot high
            for (i, v) in m.lvl.iter().enumerate() { let bh = 3.0 + (v.clamp(0.0, 1.0) * 17.0).round(); let x = r.left - 40.0 + i as f32 * 7.0; let cy = (r.top + r.bottom) / 2.0;
                self.fill(rect(x, (cy - bh).round(), x + 4.0, (cy + bh).round()), if *v > 0.05 { th.acc } else { th.dim }); }
        }
    }
    unsafe fn draw_band(&mut self, s: &Sess, r: D2D_RECT_F) {
        let (th, g) = (self.th, self.g); let cy = (r.top + r.bottom) / 2.0;
        let pend = pend_start(s);
        let mt = if th.dot { String::new() } else if is_cli(&s.agent) { Some(s.model.rsplit('/').next().unwrap_or("")).filter(|x| !x.is_empty()).unwrap_or(&s.agent).to_string() } else if th.dot { format!("{}{}", pick_label(&s.model), if pend { " ※" } else { "" }) } else { format!("{}/{}{}", pick_label(&s.model), pick_label(&s.effort), if pend { " ※" } else { "" }) };
        let mw = g.width(&g.lay(&mt, &g.mono_s, 1000.0));
        let (lab, left_edge);
        if th.dot && is_cli(&s.agent) { // prod134: the model is its glyph (the hover names it)
            lab = rect(r.right - 34.0, r.top, r.right, r.bottom);
            self.px_icon(Self::model_icon(&s.agent, ""), (lab.left + lab.right) / 2.0, cy, th.dim);
            left_edge = lab.left;
        } else if is_cli(&s.agent) { // prod119: the model is fixed by the template; no Claude model / effort menu
            lab = rect(r.right - mw, r.top, r.right, r.bottom);
            self.line(&mt, &g.mono_s, rect(lab.left, cy - 8.0, lab.right + 2.0, cy + 8.0), th.dim);
            left_edge = lab.left;
        } else if th.dot { // prod40: two entrances - [chip + model name] opens the model menu; [bars] (filled = the effort) opens the effort menu
            let eb = rect(r.right - 34.0, r.top, r.right, r.bottom);
            let level = match s.effort.as_str() { "low" => 1, "medium" => 2, "high" => 3, _ => 0 };
            self.effort_icon((eb.left + eb.right) / 2.0, cy, level);
            self.hits.push(Hit { r: eb, a: Act::EffortMenu(s.id) });
            lab = rect(eb.left - 4.0, r.top, eb.left - 4.0, r.bottom);
            let cb = rect(eb.left - 34.0, r.top, eb.left - 4.0, r.bottom); // prod134: the model is its glyph, no name; a ring dot at its corner = applies from the next start
            self.px_icon(Self::model_icon(&s.agent, &s.model), (cb.left + cb.right) / 2.0, cy, th.dim);
            if pend { self.fill(rect(cb.right - 7.0, cy - 11.0, cb.right - 3.0, cy - 7.0), th.ring); }
            self.hits.push(Hit { r: cb, a: Act::ModelMenu(s.id) });
            left_edge = cb.left;
        } else {
            let bw = 64.0;
            let mb = rect(r.right - bw, r.top, r.right, r.bottom);
            lab = rect(mb.left - 8.0 - mw, r.top, mb.left - 4.0, r.bottom);
            self.line(&mt, &g.mono_s, rect(lab.left, cy - 8.0, lab.right + 2.0, cy + 8.0), th.dim);
            self.hits.push(Hit { r: rect(lab.left - 4.0, r.top, mb.left, r.bottom), a: Act::ModelMenu(s.id) });
            self.button("モデル", mb, th.acc, false, Act::ModelMenu(s.id));
            left_edge = lab.left;
        }
        let right = left_edge - 12.0; let mut x = r.left;
        let segs: [(Option<&[&str; 7]>, String, Act); 3] = [
            (Some(&IC_FOLDER), short_path(&s.cwd, if th.dot { 16 } else { 20 }), Act::BandCwd(s.id)), // prod32: the band now sits inside the input box (narrower)
            (None, format!("⎇ {}", s.branch), Act::BandBranch(s.id)),
            (Some(Self::perm_icon(&s.perm_mode)), if th.dot { String::new() } else { perm_label(&s.perm_mode).to_string() }, Act::BandPerm(s.id)), // prod134: the mode is its icon in the dot look (shield / pen / bolt; the hover names it)
        ];
        for (ic, t, a) in segs {
            if (t.trim().is_empty() && !(th.dot && matches!(a, Act::BandPerm(_)))) || t == "⎇ " { continue; }
            let icw = if ic.is_some() && th.dot { 24.0 } else { 0.0 };
            let t = if !th.dot && matches!(a, Act::BandPerm(_)) { format!("◆ 権限:{t}") } else { t };
            let w = if t.is_empty() { 24.0 } else { icw + g.width(&g.lay(&t, &g.mono_s, 1000.0)) };
            if x + w > right { continue; }
            if th.dot { if let Some(ic) = ic { self.px_icon(ic, x + 10.0, cy, th.dim); } }
            self.line(&t, &g.mono_s, rect(x + icw, cy - 8.0, x + w + 4.0, cy + 8.0), th.dim);
            self.hits.push(Hit { r: rect(x, r.top, x + w, r.bottom), a }); // prod27: the folder opens the folder dialog, the permission opens the menu (hit by Act::BandPerm in do_act)
            x += w + 18.0;
        }
    }
    unsafe fn draw_panel(&mut self, m: &Model) {
        let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) else { return };
        let (th, g) = (self.th, self.g);
        let rows = panel_rows(m, s); // [0] name, [1] context line, [2] model header, then one row per model, last = pointer to the sidebar
        let (x0, y0, wd) = (SIDEBAR_W + 16.0, BAR_H + 72.0, 460.0); let hh = 22.0 + 18.0 * (rows.len() + 1) as f32;
        let pr = rect(x0, y0, x0 + wd, y0 + hh); self.fill(pr, th.bg); self.dotrect(pr, th.text);
        let mut y = y0 + 12.0; let x = x0 + 16.0;
        for (i, t) in rows.iter().enumerate() {
            let (c, f) = match i { 0 => (th.text, &g.ui_b), 1 => (th.soft, &g.mono_s), _ if i == rows.len() - 1 || i == 2 || t.starts_with("  記録なし") => (th.dim, &g.mono_s), _ => (th.soft, &g.mono_s) };
            self.line(t, f, rect(x, y, x0 + wd - 12.0, y + 18.0), c); y += 18.0;
            if i == 1 { self.ctx_gauge(m, s.id, rect(x, y + 2.0, x + 200.0, y + 16.0)); y += 22.0; }
        }
    }
    /// the perch cat (main, one), the shelf of running sessions, and the click target. `bottom` = y of the perch line
    unsafe fn mascot_block(&mut self, m: &Model, top: f32) {
        let th = self.th;
        let moves = self.scene.moves();
        let pose = mascot_pose(m, self.scene, self.now);
        let tail = if pose == Pose::Watch && moves { m.tail.x.round().clamp(-2.0, 2.0) as i32 } else { 0 };
        let sp = anim::sprite_at(pose, tail, if moves { anim::phase(self.now) } else { 0 }); let x0 = SIDEBAR_W - 16.0 - 66.0;
        self.pxgrid_s(&sp, x0, top, 3.0, DOT, th.text);
        self.dotrule(x0 - 6.0, top + 81.0, SIDEBAR_W - 12.0, top + 81.0, th.hair); // the perch
        self.hits.push(Hit { r: rect(x0 - 6.0, top, SIDEBAR_W - 12.0, top + 84.0), a: Act::Mascot });
        // prod23 #3: ONE cat. The shelf of small cats (one per running session) is gone; the row lamps already count the running sessions.
    }
    /// rail ticks + hover outline. Fills `self.rail` for the key handler and the hover test (same frame, same numbers).
    unsafe fn draw_rail(&mut self, open: bool, r: Rail) {
        let th = self.th; let g = self.g; let span = (r.y1 - r.y0).max(1.0);
        let cur = r.starts.iter().rposition(|&y| y <= r.top_y + 1.0).unwrap_or(0);
        for (i, y0) in r.starts.iter().enumerate() {
            let ty = (r.y0 + (y0 / r.total.max(1.0)) * span).round();
            self.pxgrid(if i == cur { &["XXXX"] } else { &["XX"] }, r.x + if i == cur { -4.0 } else { 0.0 }, ty, 4.0, DOT, if i == cur { th.text } else { th.dim });
        }
        if open { // outline: the turns around the current one (14 rows), each a jump target
            let n = r.starts.len(); let first = cur.saturating_sub(7).min(n.saturating_sub(14)); let last = (first + 14).min(n);
            let (ow, rh) = (300.0, 22.0); let (x1, y0) = (r.x - 14.0, r.y0 + 4.0);
            let pr = rect(x1 - ow, y0, x1, y0 + 10.0 + rh * (last - first) as f32); self.fill(pr, th.bg); self.dotrect(pr, th.text);
            for i in first..last { let rr = rect(x1 - ow + 6.0, y0 + 6.0 + rh * (i - first) as f32, x1 - 6.0, y0 + 6.0 + rh * (i - first + 1) as f32);
                self.line(&format!("{}  {}", i + 1, r.titles[i]), &g.mono_s, rect(rr.left + 6.0, rr.top + 3.0, rr.right, rr.bottom), if i == cur { th.text } else { th.dim });
                if i == cur { self.dotrect(rect(rr.left, rr.top, rr.right, rr.bottom - 1.0), th.text); }
                self.hits.push(Hit { r: rr, a: Act::Jump(i) }); }
        }
        self.rail = Some(r);
    }
    /// prod19 evidence sheet (--sheet out.png --p19): every mascot pose, every lamp state and animation frame, the gauge, the face, the scene icons - drawn by the app's own functions
    unsafe fn draw_p19_sheet(&mut self, w: f32, h: f32) {
        let (th, g) = (self.th, self.g);
        self.rt.Clear(Some(&rgb(th.bg)));
        let lab = |f: &Frame, t: &str, x: f32, y: f32| f.line(t, &g.mono_s, rect(x, y, x + 250.0, y + 16.0), th.dim);
        self.line("PROD19  マスコット 7ポーズ ・ ランプ ・ ゲージ ・ アニメーション（白ドットのみ、塗りなし）", &g.ui_b, rect(24.0, 12.0, w - 20.0, 34.0), th.text);
        let poses = [(Pose::Sit, 0, 0u64, "待機（座る）"), (Pose::Sleep, 0, 0, "無操作→伏せて眠る"), (Pose::Watch, -2, 0, "実行中 尾 左"), (Pose::Watch, 2, 0, "実行中 尾 右"), (Pose::Watch, 0, 8, "右耳 途中"), (Pose::Watch, 0, 10, "右耳 横向き"), (Pose::Watch, 0, 26, "左耳 横向き"), (Pose::Alert, 0, 0, "判断待ち 耳立ち＋？"), (Pose::Stretch, 0, 0, "完了 伸び（1回）"), (Pose::Curl, 0, 0, "制限到達 丸まって眠る"), (Pose::Down, 0, 0, "エラー うつむく")];
        for (i, (p, t, ph, name)) in poses.iter().enumerate() { let x = 24.0 + i as f32 * 112.0; self.pxgrid_s(&anim::sprite_at(*p, *t, *ph), x, 50.0, 3.0, DOT, th.text); lab(self, name, x, 134.0); }
        // lamps: running pulse frames, approval blink, done ripple, then the still states
        lab(self, "ランプ 実行中（脈動 6コマ）", 24.0, 168.0);
        for k in 0..6u64 { self.now = k * anim::FRAME_MS; self.lamp(Kind::Running, 0, 40.0 + k as f32 * 34.0, 204.0, 3.0, th.text); }
        lab(self, "判断待ち（点滅 4コマ）", 280.0, 168.0);
        for k in 0..4u64 { self.now = k * anim::FRAME_MS; self.lamp(Kind::Approval, 0, 296.0 + k as f32 * 34.0, 204.0, 3.0, th.text); }
        lab(self, "完了（波打ち 6コマ→静止）", 470.0, 168.0);
        for k in 0..6u64 { self.now = 1_000_000 + k * anim::FRAME_MS + 10; self.lamp(Kind::Input, 1_000_000, 486.0 + k as f32 * 34.0, 204.0, 3.0, th.text); }
        self.now = 9_000_000; self.lamp(Kind::Input, 1_000_000, 486.0 + 6.0 * 34.0, 204.0, 3.0, th.text);
        lab(self, "静止: 入力待ち / 完了 / 制限 / エラー", 24.0, 232.0);
        for (i, k) in [Kind::Input, Kind::Done, Kind::Limit, Kind::Error].iter().enumerate() { self.lamp(*k, 0, 40.0 + i as f32 * 34.0, 268.0, 3.0, th.text); }
        lab(self, "静止・省電では動かない", 280.0, 232.0);
        self.scene = Scene::Focus; self.lamp(Kind::Running, 0, 296.0, 268.0, 3.0, th.text); self.lamp(Kind::Approval, 0, 330.0, 268.0, 3.0, th.text); self.scene = Scene::Normal;
        // gauge, face, scene icons, shelf
        lab(self, "コンテキスト残量計 0 / 10 / 45 / 90%", 24.0, 296.0);
        let mut m = Model::new();
        for (i, t) in [0u64, 20_000, 90_000, 180_000].iter().enumerate() { m.usage = json!({"ctx":{"1":{"tokens":t,"max":200000}}}); self.ctx_gauge(&m, 1, rect(30.0 + i as f32 * 72.0, 322.0, 30.0 + i as f32 * 72.0 + 52.0, 338.0)); }
        lab(self, "顔（開 / 閉）", 340.0, 296.0);
        self.pxgrid(&anim::face(false), 344.0, 318.0, 3.0, DOT, th.text); self.pxgrid(&anim::face(true), 392.0, 318.0, 3.0, DOT, th.dim);
        lab(self, "アニメーション 動く / 静止 / 省電", 480.0, 296.0);
        for (i, ic) in [&IC_SC_NORMAL, &IC_SC_FOCUS, &IC_SC_ECO].iter().enumerate() { let x = 484.0 + i as f32 * 44.0; self.dotrect(rect(x, 316.0, x + 34.0, 340.0), th.text); self.px_icon2(ic, x + 17.0, 328.0, th.text); }
        lab(self, "棚: 実行中の数だけ並ぶ", 660.0, 296.0);
        for i in 0..3 { self.pxgrid(&anim::face(false), 664.0 + i as f32 * 28.0, 318.0, 2.0, DOT, th.text); } self.dotrule(660.0, 337.0, 664.0 + 3.0 * 28.0, 337.0, th.hair);
        lab(self, "文字なしボタン（ホバーで説明）", 24.0, 362.0);
        for (i, l) in ["＋ 新規", "未読", "アーカイブ", "＋ 端末", "▶", "許可", "今後も許可", "拒否", "ライブ", "コピー"].iter().enumerate() { self.button(l, rect(30.0 + i as f32 * 50.0, 384.0, 64.0 + i as f32 * 50.0, 408.0), th.acc, false, Act::FocusChat); }
        lab(self, "状態は文字でなくランプで表す", 24.0, 430.0);
        for (i, st) in ["実行中", "入力待ち", "承認待ち", "完了", "エラー"].iter().enumerate() { self.state_label(st, 100.0 + i as f32 * 60.0, 454.0, th.text); }
        let _ = h;
    }
    unsafe fn scene_button(&mut self, r: D2D_RECT_F) {
        let th = self.th;
        let ic = match self.scene { Scene::Normal => &IC_SC_NORMAL, Scene::Focus => &IC_SC_FOCUS, Scene::Eco => &IC_SC_ECO };
        self.px_icon2(ic, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, th.text); self.hits.push(Hit { r, a: Act::Scene }); // prod23 #1: bare icon, like every other button
    }
    unsafe fn draw_inner(&mut self, m: &Model, w: f32, h: f32) {
        let g = self.g; let th = self.th;
        self.rt.Clear(Some(&rgb(th.bg)));
        self.draw_chrome(w); // prod9: the integrated title bar, drawn before everything so glow/grain lie over it uniformly
        self.backdrop(w, h);
        // ---------------- sidebar (3.1 / 3.10) under the bar: quiet navigation - no cards, grouping by spacing, one accent bar for "current".
        // The big wordmark moved INTO the chrome (that is where an app's identity lives once the native bar is gone),
        // so this area is just the list + its label row; rows start earlier, which pays most of the bar's height back.
        if m.board { self.draw_board(m, w, h); } else {
        self.fill(rect(0.0, BAR_H + 1.0, SIDEBAR_W, h), th.side);
        self.line("SESSIONS", &g.mono_s, rect(18.0, BAR_H + 8.0, 160.0, BAR_H + 24.0), if m.connected { th.dim } else { th.bad });
        if !m.connected { self.lamp(Kind::Error, 0, 76.0, BAR_H + 16.0, 2.0, th.bad); } // prod136 / prod137: no host = a red error lamp after the heading; sits left of the fixed icon slots
        self.button("＋ 新規", top_btn(0), th.acc, false, Act::New);
        self.button("＋ 選ぶ", top_btn(3), th.acc, false, Act::AgentMenu); // prod124 / prod127: the door of the model / permission / 司令塔 picker
        if !th.dot { self.button("司令塔", top_btn(1), th.acc, false, Act::NewOrch); } // prod120 (the dot look has its own door in the list foot)
        if th.dot { // prod36's place, prod39's meaning: the box toggles the archive list INSIDE this pane (collapsed box = closed,
            // lifted lid in emerald = expanded; press again to collapse). The full search screen moved onto the section's own header.
            let open = m.arch_open;
            self.button(if open { "アーカイブ中" } else { "アーカイブ" }, top_btn(1), if open { th.ring } else { th.acc }, false, if open { Act::ArchShut } else { Act::ArchOpen });
        }
        self.button("Board", board_btn(), th.acc, false, Act::BoardToggle); // prod59 / prod137: the lane view in every theme; the same cell holds the "back" button while it is on
        let nun = m.sessions.values().filter(|s| s.unread > 0).count();
        if nun > 0 { self.button(&format!("未読 {nun}"), top_btn(4), if th.dot { th.acc } else { th.wait }, false, Act::JumpUnread); } // 3.9: Ctrl+J does the same
        let top0 = BAR_H + 36.0;
        let (vb, smax) = side_geom(m, h); let y0 = top0 - m.side_scroll.clamp(0.0, smax);
        let (h0, mut y) = (self.hits.len(), y0);
        self.rt.PushAxisAlignedClip(&rect(0.0, top0, SIDEBAR_W, vb), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for s in m.sessions.values() {
            if y + ROW_H < top0 || y > vb { y += ROW_H; continue; } // prod25 R3: rows outside the viewport are neither drawn nor clickable
            let r = rect(0.0, y, SIDEBAR_W, y + 74.0);
            let cur = Some(s.id) == m.cur;
            if th.dot { self.session_card(m, s, y, cur); y += ROW_H; continue; }
            if cur { self.sel_row(r); }
            // 3.9 unread ring: an accent outline around the whole row + a ring around the state dot; gone once the session is opened (host `seen`)
            let (col, lab) = match s.state.as_str() { "running" => (th.run, "実行中"), "waiting" => (th.wait, if s.pending > 0 { "承認待ち" } else { "入力待ち" }), _ => (th.done, "完了") };
            if th.dot { // lamp = dot pattern; unread = dotted ring around it, running gets no extra ring (its solid shape already differs)
                if s.unread > 0 { self.dotrect(rect(10.0, y + 5.0, 38.0, y + 33.0), th.acc); }
                self.lamp(anim::kind_of(&s.state, s.pending, &s.last_note), s.done_at, 24.0, y + 19.0, 3.0, if s.state == "done" { th.dim } else { th.text });
            } else {
            if s.unread > 0 { self.br.SetColor(&rgb(th.acc)); self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(4.0, y + 2.0, SIDEBAR_W - 4.0, y + 72.0), radiusX: 6.0, radiusY: 6.0 }, &self.br, 1.5, None);
                self.rt.DrawEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: 24.0, Y: y + 19.0 }, radiusX: 10.0, radiusY: 10.0 }, &self.br, 2.0, None); }
            if s.state == "running" { self.br.SetColor(&rgb(col)); self.rt.DrawEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: 24.0, Y: y + 19.0 }, radiusX: 7.0, radiusY: 7.0 }, &self.br, 1.0, None); }
            if th.mono { match s.state.as_str() {
                "waiting" => self.diamond(24.0, y + 19.0, 5.5, s.pending > 0),
                "done" => { self.br.SetColor(&rgb(col)); self.rt.DrawEllipse(&D2D1_ELLIPSE { point: windows_numerics::Vector2 { X: 24.0, Y: y + 19.0 }, radiusX: 4.0, radiusY: 4.0 }, &self.br, 1.2, None); }
                _ => self.dot(24.0, y + 19.0, 3.5, col) } } else { self.dot(24.0, y + 19.0, 3.5, col); }
            }
            let fg_name = if s.state == "done" { th.dim } else { th.text };
            if th.dot { // prod19: name | context gauge | face; the state word is gone (the lamp at the left says it)
                self.line(&s.name, &g.ui_b, rect(42.0, y + 9.0, SIDEBAR_W - 100.0, y + 30.0), fg_name);
                self.ctx_gauge(m, s.id, rect(SIDEBAR_W - 92.0, y + 11.0, SIDEBAR_W - 48.0, y + 25.0)); // prod23 #2: the cat face is gone from the row; the cat lives in the one mascot
            } else {
                self.line(&s.name, &g.ui_b, rect(42.0, y + 9.0, SIDEBAR_W - 88.0, y + 30.0), fg_name);
                self.state_label(lab, SIDEBAR_W - 34.0, y + 9.0, col);
            }
            let meta = sidebar_meta(s);
            let rx = if s.state == "done" { SIDEBAR_W - 38.0 } else { SIDEBAR_W - 14.0 }; // done rows keep the lower right corner for the "remove from list" mark
            self.line(&meta, &g.mono_s, rect(42.0, y + 34.0, rx, y + 50.0), th.dim);
            if !s.last_note.is_empty() { self.line(&format!("通知 {}", s.last_note.chars().take(26).collect::<String>()), &g.mono_s, rect(42.0, y + 52.0, rx, y + 68.0), if s.unread > 0 { th.text } else { th.dim }); }
            if s.state != "done" { if th.dot { self.px_icon(&IC_X, SIDEBAR_W - 17.0, y + 19.0, th.dim); } else { self.line("×", &g.ui_b, rect(SIDEBAR_W - 26.0, y + 9.0, SIDEBAR_W - 10.0, y + 28.0), th.dim); } self.hits.push(Hit { r: rect(SIDEBAR_W - 32.0, y + 4.0, SIDEBAR_W - 4.0, y + 30.0), a: Act::Kill(s.id) }); }
            if s.resumable { if th.dot { self.px_icon(&IC_PLAY_S, SIDEBAR_W - 17.0, y + 19.0, th.dim); } else { self.line("↻", &g.ui_b, rect(SIDEBAR_W - 26.0, y + 9.0, SIDEBAR_W - 10.0, y + 28.0), th.acc); } self.hits.push(Hit { r: rect(SIDEBAR_W - 32.0, y + 4.0, SIDEBAR_W - 4.0, y + 30.0), a: Act::Resume(s.id) }); } // 3.11: continue with --resume
            if s.state == "done" { // prod25 R3: take a finished session off the list (the archive keeps it); small, bottom right, away from the resume mark
                if th.dot { self.px_icon(&IC_X, SIDEBAR_W - 22.0, y + 58.0, th.dim); } else { self.line("×", &g.ui_s, rect(SIDEBAR_W - 30.0, y + 48.0, SIDEBAR_W - 12.0, y + 68.0), th.dim); }
                self.hits.push(Hit { r: rect(SIDEBAR_W - 36.0, y + 42.0, SIDEBAR_W - 6.0, y + 72.0), a: Act::Drop(s.id) }); }
            self.hits.push(Hit { r, a: Act::Select(s.id) });
            y += ROW_H;
        }
        // prod39: the archived sessions, expanded INSIDE this column under the live rows. The model holds every saved
        // record (limit 0 - nothing old drops out); the section scrolls and clips like the rows above it (one column,
        // no second scrollbar). Its header carries the full-screen search (magnifier); a row opens that record's detail;
        // the hover carries what the short row cannot show. Collapsed is the default, like the box's closed state.
        if m.arch_open {
            let hy = y; let n = m.arch_items.len();
            if hy + ARCH_SIDE_HEAD >= top0 && hy <= vb { // the section header only when it lies on screen
                if th.dot { self.dotrule(16.0, hy + 2.0, SIDEBAR_W - 16.0, hy + 2.0, th.hair); } else { self.fill(rect(16.0, hy + 2.0, SIDEBAR_W - 16.0, hy + 3.0), th.hair); }
                self.px_icon(&IC_BOX_OPEN, 28.0, hy + 15.0, th.ring);
                self.line(&format!("{n}件"), &g.mono_s, rect(44.0, hy + 9.0, SIDEBAR_W - 70.0, hy + 25.0), th.dim);
                self.px_icon(&IC_SEARCH, SIDEBAR_W - 26.0, hy + 15.0, th.dim);
                self.hits.push(Hit { r: rect(SIDEBAR_W - 44.0, hy + 4.0, SIDEBAR_W - 12.0, hy + 26.0), a: Act::ArchSearch });
            }
            let mut ry = hy + ARCH_SIDE_HEAD;
            for i in 0..n {
                if ry + ARCH_SIDE_ROW < top0 || ry > vb { ry += ARCH_SIDE_ROW; continue; } // outside the viewport: neither drawn nor clickable (the session rows' own rule)
                let rec = &m.arch_items[i];
                self.fill(rect(20.0, ry + 13.0, 23.0, ry + 16.0), th.dim); // one dim dot: an archived row stays quieter than a live one
                self.line(&hachiware::mask::mask(rec["title"].as_str().unwrap_or("")), &g.ui_s, rect(34.0, ry + 8.0, SIDEBAR_W - 64.0, ry + 24.0), th.dim);
                self.line(&jstr(&rec["ended"]).get(5..10).unwrap_or("").replace('-', "/"), &g.mono_s, rect(SIDEBAR_W - 56.0, ry + 9.0, SIDEBAR_W - 16.0, ry + 24.0), th.dim);
                self.hits.push(Hit { r: rect(16.0, ry + 2.0, SIDEBAR_W - 12.0, ry + ARCH_SIDE_ROW - 2.0), a: Act::ArchSidePick(i) }); // the whole row opens the record (the hover says which)
                ry += ARCH_SIDE_ROW;
            }
        }
        self.rt.PopAxisAlignedClip();
        // a row cut by the viewport edge must not be clickable in the part that is clipped away
        let mut k = h0; while k < self.hits.len() { let hr = &mut self.hits[k].r; hr.top = hr.top.max(top0); hr.bottom = hr.bottom.min(vb); if hr.bottom <= hr.top { self.hits.remove(k); } else { k += 1; } }
        let y = top0 + ROW_H * m.sessions.len() as f32 + arch_side_h(m); // unscrolled end of everything below the header: side_foot's "+" card and the mascot's room test use it (prod39: the archive section counts too)
        // prod136: no empty-state hint here - it sat under the door icons that the sidebar foot draws in the same place, and named a "＋ 新規" label that no longer exists (the doors are icons; the hover names them)
        // 3.8 / prod21 usage (local aggregate from the host): two gauges, no token figures on the face.
        // Shown only when the session list leaves room; the exact numbers live in the hover tooltip.
        let ug = usage_gauges(&m.usage);
        let uy = h - 62.0 - if ug.is_empty() { 0.0 } else { 18.0 + 27.0 * ug.len() as f32 };
        if th.dot { self.side_foot(m, &ug, y, vb, smax, h); } else {
        if !ug.is_empty() {
            self.line("使用量", &g.mono_s, rect(18.0, uy, SIDEBAR_W - 18.0, uy + 14.0), th.dim);
            for (i, gg) in ug.iter().enumerate() {
                let ry = uy + 18.0 + 27.0 * i as f32;
                self.line(gg.label, &g.mono_s, rect(18.0, ry + 7.0, 58.0, ry + 23.0), th.dim);
                self.usage_gauge(gg, rect(62.0, ry + 9.0, SIDEBAR_W - 18.0, ry + 18.0));
            }
            self.usage_r = Some(rect(12.0, uy, SIDEBAR_W - 12.0, h - 62.0));
            self.hits.push(Hit { r: rect(12.0, uy, SIDEBAR_W - 12.0, h - 62.0), a: Act::Usage });
        }
        if th.dot { self.dotrule(16.0, h - 40.0, SIDEBAR_W - 16.0, h - 40.0, th.hair); } else { self.fill(rect(16.0, h - 40.0, SIDEBAR_W - 16.0, h - 39.0), th.hair); }
        // prod24 (user decision): the "既定 …（フォルダの末尾）" line that sat here is gone — the band under the input now shows
        // the folder for the current session, so this was a duplicate. The default-folder config and its resolution order are untouched.
        if th.dot { self.button("設定", rect(SIDEBAR_W - 130.0, h - 34.0, SIDEBAR_W - 96.0, h - 10.0), th.acc, false, Act::SetOpen); } else { self.button("設定", rect(SIDEBAR_W - 152.0, h - 34.0, SIDEBAR_W - 104.0, h - 10.0), th.acc, false, Act::SetOpen); } // prod20 #4
        self.button(if m.arch_open { "折り畳む" } else { "アーカイブ" }, rect(SIDEBAR_W - 98.0, h - 34.0, SIDEBAR_W - 16.0, h - 10.0), th.acc, false, if m.arch_open { Act::ArchShut } else { Act::ArchOpen }); // 3.4 / prod39: word themes keep their footer button; it opens / collapses the same list in the pane
        if th.dot { self.scene_button(rect(SIDEBAR_W - 92.0, h - 34.0, SIDEBAR_W - 58.0, h - 10.0)); } // prod19 #5: scene preset (通常 / 集中 / 省電), Ctrl+Shift+S too
        if th.dot { let my = uy - 92.0; if y <= my - 4.0 { self.mascot_block(m, my); } } // prod19: the perch + shelf, only where the session list leaves room
        }
        } // prod59: end of the sidebar (folded away while the Board is on)
        if let Some(a) = &m.arch { self.draw_arch(a, w, h, m.outline_open); return; }

        let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) else { return };
        let mut lk: Vec<Hit> = Vec::new(); // 3.19 link regions, merged in front of the other hits at the end
        // ---------------- layout: [sidebar][chat (centered reading column)][terminal pane]
        let my_terms: Vec<u32> = m.terms.iter().filter(|(_, t)| t.sid == s.id).map(|(k, _)| *k).collect();
        if m.board && !m.board_drawer { return; } // Board without a drawer: the lanes are the whole screen
        let my_terms = if m.board { Vec::new() } else { my_terms }; // a drawer shows the conversation only; terminals stay in the normal view
        let tw = if my_terms.is_empty() { 0.0 } else { term_width(w, term_ratio(m)) }; // prod51: the divider can be dragged (the share is kept in the host config)
        let (cx0, cx1) = if m.board { (w - board_drawer_w(w), w) } else { (SIDEBAR_W, w - tw) };
        let n_dr = self.hits.len(); // everything drawn from here on belongs to the drawer when the Board is on: its hits are moved to the front at the end
        if m.board { // opaque, framed on its left edge, over the lanes
            self.fill(rect(cx0, BAR_H + 1.0, w, h), th.bg);
            if th.dot { self.dotrule(cx0, BAR_H + 2.0, cx0, h, th.text); } else { self.fill(rect(cx0 - 1.0, BAR_H + 1.0, cx0, h), th.hair); }
        }
        let colw = th.col_max.min(cx1 - cx0 - 48.0);
        let colx = cx0 + (cx1 - cx0 - colw) / 2.0;
        // ---------------- chat header: below the bar now (prod9 moved the native caption into our chrome).
        // The header keeps its exact role; every y simply rides BAR_H down so nothing shares pixels with it.
        // 3.19: a dev server was seen in this session's terminal output: one button opens its newest URL
        let tw0 = if th.dot { 46.0 } else { 92.0 }; // room for ＋端末 at the right edge (the model / effort button moved down into the band, prod23 #4)
        let mut name_r = cx1 - 130.0 - if m.board { 40.0 } else { 0.0 }; // the pin sits left of 閉じる in the Board drawer
        if let Some(u) = s.dev_urls.last() {
            let lab = format!("▶ {}", u.trim_start_matches("http://").trim_start_matches("https://")); let bw0 = self.chip_w(&lab).max(90.0);
            if th.dot { // icon button + the address itself as plain text (an address is content, not a label)
                let br0 = rect(colx + colw - tw0 - 34.0, BAR_H + 16.0, colx + colw - tw0, BAR_H + 40.0);
                self.button("▶", br0, th.acc, false, Act::Open(u.clone(), s.cwd.clone()));
                let ur = rect(br0.left - 8.0 - 190.0, BAR_H + 20.0, br0.left - 8.0, BAR_H + 38.0); self.line(&lab[4..], &self.g.mono_s, ur, th.dim); name_r = name_r.min(ur.left - 8.0);
            } else {
            let br0 = rect(colx + colw - tw0 - bw0, BAR_H + 16.0, colx + colw - tw0, BAR_H + 40.0);
            self.button(&lab, br0, th.acc, false, Act::Open(u.clone(), s.cwd.clone())); name_r = name_r.min(br0.left - 8.0); }
        }
        self.line(&s.name, &g.ui_h, rect(colx, BAR_H + 12.0, name_r, BAR_H + 38.0), th.text);
        if let Some(n) = head_note(&s.note) { self.line(&format!("⚠ {}", n), &g.mono_s, rect(colx, BAR_H + 38.0, cx1 - 130.0, BAR_H + 52.0), th.dim); } // prod23 #4: under the title only the notice; the facts moved into the band under the input. prod24: the --advisor wording is filtered out of this view (head_note), everything else stays
        if m.board { // prod75: pin toggle left of 閉じる; always a normal button (the lanes scroll beside it, whatever the window width)
            let pr = rect(colx + colw - 84.0 - 38.0, BAR_H + 16.0, colx + colw - 84.0 - 6.0, BAR_H + 40.0);
            self.button(if m.board_pin { "固定中" } else { "固定" }, pr, if m.board_pin { th.ring } else { th.acc }, false, Act::BoardPin);
            self.button("閉じる", rect(colx + colw - 84.0, BAR_H + 16.0, colx + colw, BAR_H + 40.0), th.acc, false, Act::BoardClose); } else { self.button("＋ 端末", rect(colx + colw - 84.0, BAR_H + 16.0, colx + colw, BAR_H + 40.0), th.acc, false, Act::OpenTerm); }
        if th.dot { self.dotrule(cx0, BAR_H + 54.0, cx1, BAR_H + 54.0, th.hair); } else { self.fill(rect(cx0, BAR_H + 54.0, cx1, BAR_H + 55.0), th.hair); }
        // ---------------- input box
        let il = g.lay(&s.ed.text, &g.ui, colw - 100.0); // prod60: the right 44px of the typing area belong to the mic button. prod95: the caret is drawn at its own position, not appended as a glyph
        let ih = (g.height(&il) + 24.0).clamp(56.0, 220.0);
        let bandh = if th.dot { 40.0 } else { 0.0 }; // prod32 (sample 08): in the dot look the band is the lower part of the input box itself
        let ir = if th.dot { rect(colx, h - ih - bandh - 18.0, colx + colw, h - 18.0) } else { rect(colx, h - ih - 44.0, colx + colw, h - 44.0) }; // prod23 #4: (other looks) the band takes the last 44px
        let tr = rect(ir.left, ir.top, ir.right, ir.bottom - bandh); // the typing area
        self.input_box(ir, m.focus == Focus::Chat); // focus outline stays visible (a11y)
        self.line("❯", &g.mono, rect(ir.left + 14.0, ir.top + 14.0, ir.left + 30.0, ir.top + 34.0), th.acc);
        self.rt.PushAxisAlignedClip(&tr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if s.ed.is_empty() {
            // prod79: the paused box says what a send will do (resume AND deliver). A half-cut sentence would hide that meaning,
            // so when the field cannot hold the whole line the shorter form carries it instead. Every other state's placeholder is
            // exactly as before; the ▶ under the ⋮ menu still resumes with no message (geometry untouched).
            // prod99: the idle / paused lines also name the three triggers; the longest form that fits the field wins (the same width rule the typed text uses: colw - 100 keeps the mic button's right edge clear)
            let first = |c: &[&str]| c.iter().find(|l| g.width(&g.lay(l, &g.ui, 1000.0)) <= colw - 100.0).copied().unwrap_or(c[c.len() - 1]).to_string();
            let msg = if s.state == "running" || s.pending > 0 { "返答中です（Ctrl+Enter で次の指示を順番待ちに）".to_string() }
                else if s.resumable { first(&["ここに入力（送信で再開して届ける　@ファイル $スキル /コマンド）", "ここに入力（送信で再開して届ける）", "ここに入力（送ると再開）"]) }
                else { first(&["ここに入力（Enter 改行・Ctrl+Enter 送信　@ファイル $スキル /コマンド）", "ここに入力（@ファイル $スキル /コマンド）", "ここに入力（@ $ / で候補）", "ここに入力"]) };
            self.line(&msg, &g.ui, rect(ir.left + 38.0, ir.top + 12.0, ir.right - 8.0, ir.top + 38.0), th.dim);
        } else { self.text(&il, ir.left + 38.0, ir.top + 12.0, th.text); }
        // prod95: the caret sits where the text will be inserted. The box used to be append-only, so the
        // "▏" was simply hung at the end; now Ctrl+A/E/B/F etc. move it, so the bar is drawn at that spot.
        if m.focus == Focus::Chat {
            let (cx, cy) = caret_in(&il, s.ed.caret_utf16());
            let x = ir.left + 38.0 + cx; let y = ir.top + 12.0 + cy;
            self.fill(rect(x.floor(), y, x.floor() + 1.0, y + 18.0), th.acc);
        }
        self.rt.PopAxisAlignedClip();
        self.mic_button(m, s.id, rect(ir.right - 46.0, ir.top + 8.0, ir.right - 10.0, ir.top + 40.0)); // prod60: voice input, top-right of the typing area (above the 送信 / band row in the dot look)
        { let (cx, cy) = caret_in(&il, s.ed.caret_utf16()); self.ime = ((ir.left + 38.0 + cx) as i32, (ir.top + 12.0 + cy).min(tr.bottom - 24.0) as i32); } // prod23 #5: the IME window goes to the caret (prod95: the caret moves now)
        self.hits.push(Hit { r: if th.dot { tr } else { ir }, a: Act::FocusChat });
        if th.dot {
            self.dotrule(ir.left + 14.0, tr.bottom, ir.right - 14.0, tr.bottom, th.hair);
            self.draw_band(s, rect(ir.left + 12.0, tr.bottom + 6.0, ir.right - 50.0, ir.bottom - 6.0));
            self.button("送信", rect(ir.right - 46.0, tr.bottom + 4.0, ir.right - 10.0, ir.bottom - 4.0), if s.ed.text.trim().is_empty() { th.dim } else { th.text }, false, Act::Send);
            self.hits.push(Hit { r: ir, a: Act::FocusChat }); // after the band's own hits: the rest of the box focuses the input
        } else { self.draw_band(s, rect(colx, h - 40.0, colx + colw, h - 14.0)); }
        // ---------------- conversation (3.22): blocks laid out top-down, scrolled from the bottom
        // 3.15: queued instructions sit right above the input box (oldest first), each with its own x to cancel it
        let shown = s.queue.len().min(4);
        for (i, t) in s.queue.iter().take(shown).enumerate() {
            let y = ir.top - 6.0 - 24.0 * (shown - i) as f32;
            self.line(&format!("{}. {}", i + 1, t.replace('\n', " ")), &g.mono_s, rect(colx + 8.0, y, colx + colw - 40.0, y + 20.0), th.soft);
            self.px_icon(&IC_X, colx + colw - 18.0, y + 10.0, th.dim); // prod136: the cancel x is the pixel icon in every look
            self.hits.push(Hit { r: rect(colx + colw - 34.0, y - 2.0, colx + colw, y + 22.0), a: Act::Unqueue(s.id, i) });
        }
        if s.queue.len() > shown { self.line(&format!("ほか {} 件", s.queue.len() - shown), &g.mono_s, rect(colx + 8.0, ir.top - 6.0 - 24.0 * (shown + 1) as f32, colx + colw, ir.top - 6.0 - 24.0 * shown as f32), th.dim); }
        let qh = if s.queue.is_empty() { 0.0 } else { 24.0 * (shown + (s.queue.len() > shown) as usize) as f32 + 6.0 };
        // ---------------- prod96: the chat box's own overlays sit directly above the input (same column, same theme).
        // They are drawn after the queue so a search / find panel always covers it, and their hits are added last
        // (tested first), so a click on the panel never reaches the conversation behind it.
        let mut oy = ir.top - 6.0 - qh;
        let status = s.ed.status();
        if let Some(f) = s.ed.find.as_ref() { // find & replace panel: two fields, counts, and its own buttons
            let (q, r, field, n, cur) = (f.q.clone(), f.r.clone(), f.field, f.matches.len(), f.cur);
            let ph = 78.0;
            let pr = rect(colx + 6.0, oy - ph, colx + colw - 6.0, oy);
            self.round(pr, th.panel, 8.0); self.outline(pr, th.acc, 8.0, 1.0);
            let fg = if field == 0 { th.acc } else { th.hair };
            self.px_icon(&IC_FIND, pr.left + 27.0, pr.top + 18.0, th.dim); // prod136: icon, not the word
            let qf = rect(pr.left + 48.0, pr.top + 6.0, pr.right - 10.0, pr.top + 30.0);
            self.fill(qf, mix(th.bg, th.text, 0.05)); self.outline(qf, fg, 5.0, 1.0);
            if q.is_empty() { self.line("検索する文字列", &g.ui, rect(qf.left + 6.0, qf.top + 4.0, qf.right - 4.0, qf.bottom - 2.0), th.dim); }
            else { let l = g.lay(&q, &g.ui, 10000.0); self.text(&l, qf.left + 6.0, qf.top + 4.0, th.text); }
            if field == 0 { let l = g.lay(&q, &g.ui, 10000.0); let cx = (qf.left + 6.0 + g.width(&l)).min(qf.right - 4.0); self.fill(rect(cx.floor(), qf.top + 4.0, cx.floor() + 1.0, qf.bottom - 4.0), th.acc); }
            self.hits.push(Hit { r: qf, a: Act::FindField(0) });
            let (bw1, bw2, bw3, bw4) = (40.0, 54.0, 54.0, 28.0);
            let bx4 = pr.right - 10.0; let bx3 = bx4 - bw4 - 6.0; let bx2 = bx3 - bw3 - 6.0; let bx1 = bx2 - bw2 - 6.0;
            let fg2 = if field == 1 { th.acc } else { th.hair };
            self.px_icon(&IC_SWAP, pr.left + 27.0, pr.top + 50.0, th.dim);
            let rf = rect(pr.left + 48.0, pr.top + 38.0, bx1 - 6.0, pr.top + 62.0);
            self.fill(rf, mix(th.bg, th.text, 0.05)); self.outline(rf, fg2, 5.0, 1.0);
            if r.is_empty() { self.line("置換後の文字列", &g.ui, rect(rf.left + 6.0, rf.top + 4.0, rf.right - 4.0, rf.bottom - 2.0), th.dim); }
            else { let l = g.lay(&r, &g.ui, 10000.0); self.text(&l, rf.left + 6.0, rf.top + 4.0, th.text); }
            if field == 1 { let l = g.lay(&r, &g.ui, 10000.0); let cx = (rf.left + 6.0 + g.width(&l)).min(rf.right - 4.0); self.fill(rect(cx.floor(), rf.top + 4.0, cx.floor() + 1.0, rf.bottom - 4.0), th.acc); }
            self.hits.push(Hit { r: rf, a: Act::FindField(1) });
            self.button("次", rect(bx1, pr.top + 38.0, bx1 + bw1, pr.top + 62.0), th.acc, false, Act::FindNext);
            self.button("置換", rect(bx2, pr.top + 38.0, bx2 + bw2, pr.top + 62.0), th.acc, false, Act::FindOne);
            self.button("全部", rect(bx3, pr.top + 38.0, bx3 + bw3, pr.top + 62.0), th.acc, false, Act::FindAll);
            self.button("×", rect(bx4, pr.top + 38.0, bx4 + bw4, pr.top + 62.0), th.dim, false, Act::FindClose);
            let msg = if q.is_empty() { "Enter 次・Shift+Enter 前・Ctrl+Enter 置換・Esc 閉じる".to_string() }
                else if n == 0 { "一致なし".to_string() } else { format!("一致 {}/{}", cur + 1, n) };
            self.line(&msg, &g.mono_s, rect(pr.left + 10.0, pr.top + 60.0, pr.right - 10.0, pr.bottom - 2.0), th.dim);
            oy = pr.top;
        } else if let Some(t) = status.as_deref() { // one line for history search / prefix walk / jump / completion
            let y = oy - 20.0;
            self.fill(rect(colx + 6.0, y, colx + colw - 6.0, y + 18.0), mix(th.bg, th.text, 0.04));
            self.line(t, &g.mono_s, rect(colx + 10.0, y + 1.0, colx + colw - 10.0, y + 17.0), th.dim);
            oy = y;
        }
        if s.ed.comp_open && !s.ed.pick_active() { if let Some(c) = s.ed.comp.as_ref() { // Alt+? without touching the line
            let n = c.len().min(6); let ph = 8.0 + 18.0 * n as f32;
            let pr = rect(colx + 6.0, oy - ph - 4.0, colx + colw - 6.0, oy - 4.0);
            self.round(pr, th.panel, 8.0); self.outline(pr, th.acc, 8.0, 1.0);
            for (i, cand) in c.iter().take(n).enumerate() { self.line(&format!("{}  {}", i + 1, cand), &g.mono_s, rect(pr.left + 10.0, pr.top + 4.0 + 18.0 * i as f32, pr.right - 10.0, pr.top + 20.0 + 18.0 * i as f32), th.text); }
            if c.len() > n { self.line(&format!("… ほか {} 件", c.len() - n), &g.mono_s, rect(pr.left + 10.0, pr.bottom - 16.0, pr.right - 10.0, pr.bottom), th.dim); }
        } }
        let (ay0, ay1) = (BAR_H + 62.0, ir.top - 10.0 - qh); // the reading area starts under the bar and the shifted header
        let bw = colw;
        struct Item { h: f32, lay: Option<IDWriteTextLayout>, lay2: Option<IDWriteTextLayout>, idx: usize, md: Option<hachiware::md::Md> }
        MD_COLS.with(|c| c.set((((bw - 28.0) / g.width(&g.lay("M", &g.mono, 200.0)).max(1.0)) as usize).saturating_sub(1).max(20)));
        let mut items: Vec<Item> = Vec::new();
        for (i, b) in s.blocks.iter().enumerate() {
            let mut md = None;
            let (l, l2, hh, gap) = match b {
                Blk::User(t) => { let l = g.lay(t, &g.ui, bw - 56.0); let hh = g.height(&l) + 24.0; (Some(l), None, hh, 22.0) }
                Blk::Asst(t) => { let m2 = asst_md(t); let l = g.lay(&m2.text, &g.ui, bw - 28.0); g.md_style(&l, &m2); md = Some(m2); let hh = g.height(&l) + 22.0; (Some(l), None, hh, 20.0) }
                Blk::Tool { raw, result, open, .. } => { // prod32: the folded row is drawn field by field (no layout needed); only the opened detail needs a layout
                    if *open { let body = tool_body(raw, result.as_deref()); let l2 = g.lay(&body, &g.mono_s, bw - 56.0); let hh = TOOL_ROW + g.height(&l2) + 12.0; (None, Some(l2), hh, 8.0) }
                    else { (None, None, TOOL_ROW, 8.0) }
                }
                Blk::Perm { tool, input, rule, .. } => { let l = g.lay(&perm_text(tool, input, rule.as_deref()), &g.mono, bw - 36.0); let hh = g.height(&l) + 64.0; (Some(l), None, hh, 18.0) }
                Blk::Info(t, _) => { let l = g.lay(t, &g.mono_s, bw); let hh = g.height(&l) + 2.0; (Some(l), None, hh, 14.0) }
            };
            items.push(Item { h: hh + gap, lay: l, lay2: l2, idx: i, md });
        }
        for i in 0..items.len().saturating_sub(1) { if matches!(s.blocks[items[i].idx], Blk::Tool { .. }) && matches!(s.blocks[items[i + 1].idx], Blk::Tool { .. }) { items[i].h -= 8.0; } } // consecutive tool calls form one group
        let partial = if s.partial.is_empty() { None } else { let mut m2 = asst_md(&s.partial); let l = g.lay(&format!("{}▌", m2.text), &g.ui, bw - 28.0); g.md_style(&l, &m2); m2.text.push('▌'); Some((g.height(&l) + 22.0, l, m2)) };
        RUNS.with(|r| { let mut r = r.borrow_mut(); r.0.clear(); r.1 = Some((cx0, ay0, cx1, ay1)); }); // prod105: the runs of THIS frame (a stale list from an overlay screen can never be hit)
        let total: f32 = items.iter().map(|i| i.h).sum::<f32>() + partial.as_ref().map(|p| p.0 + 20.0).unwrap_or(0.0) + 10.0;
        let view = ay1 - ay0;
        let max_scroll = (total - view).max(0.0);
        let sc = s.scroll.clamp(0.0, max_scroll);
        let mut y = ay0 + 10.0 + if total < view { 0.0 } else { view - total + sc };
        self.rt.PushAxisAlignedClip(&rect(cx0, ay0, cx1, ay1), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for it in &items {
            if y + it.h >= ay0 && y <= ay1 {
                let x = colx; let l = it.lay.as_ref();
                match &s.blocks[it.idx] {
                    Blk::User(_) => { let l = l.unwrap(); let r = rect(x, y, x + bw, y + it.h - 22.0); self.panel(r, th.panel, None); self.line("❯", &g.mono, rect(r.left + 14.0, r.top + 10.0, r.left + 30.0, r.top + 30.0), th.acc);
                        if let Blk::User(t) = &s.blocks[it.idx] { self.sel_run(m, it.idx, t, l, r.left + 38.0, r.top + 10.0, th.panel); }
                        self.text(l, r.left + 38.0, r.top + 10.0, th.text);
                        if let Blk::User(t) = &s.blocks[it.idx] { self.chat_links(&mut lk, t, l, r.left + 38.0, r.top + 10.0, &s.cwd, rect(cx0, ay0, cx1, ay1)); } }
                    Blk::Asst(_) => { let l = l.unwrap(); let md = it.md.as_ref().unwrap(); self.line(who_label(th, &s.agent), &g.mono_s, rect(x, y, x + 200.0, y + 14.0), th.acc); self.md_bg(md, l, x, y + 16.0, bw - 28.0); self.sel_run(m, it.idx, &md.text, l, x, y + 16.0, th.bg); self.text(l, x, y + 16.0, th.soft); self.md_copy_buttons(m, s.id, it.idx, md, l, x, y + 16.0, x + bw - 28.0, y + it.h - 2.0, rect(cx0, ay0, cx1, ay1)); self.chat_links(&mut lk, &md.text, l, x, y + 16.0, &s.cwd, rect(cx0, ay0, cx1, ay1)); }
                    Blk::Tool { name, input, raw, result, open, .. } => {
                        let prev_tool = i_prev_tool(&s.blocks, it.idx); let next_tool = matches!(s.blocks.get(it.idx + 1), Some(Blk::Tool { .. }));
                        if !prev_tool { // group frame: from this row to the last consecutive tool row (dotted, hair colour; never filled)
                            let mut gh = 0.0; let mut k = it.idx; for jt in items.iter().filter(|j| j.idx >= it.idx) { if !matches!(s.blocks[jt.idx], Blk::Tool { .. }) || jt.idx != k { break; } gh += jt.h; k += 1; }
                            self.dotrect(rect(x, y, x + bw, y + gh - 8.0), frame_c(th));
                        } else { self.dotrule(x + 6.0, y, x + bw - 6.0, y, th.hair); }
                        let _ = next_tool;
                        let cy = y + TOOL_ROW / 2.0;
                        let done = result.is_some();
                        self.lamp(if done { Kind::Done } else { Kind::Running }, 0, x + 24.0, cy, 3.0, if done { th.dim } else { th.text });
                        self.line(name, &g.ui_b, rect(x + 46.0, cy - 10.0, x + 176.0, cy + 10.0), th.text);
                        let sx = x + 184.0; let ex = x + bw - 44.0;
                        self.line(input, &g.ui_s, rect(sx, cy - 8.0, ex, cy + 8.0), th.dim);
                        self.px_icon(if *open { &IC_DOWN } else { &IC_NEXT }, x + bw - 22.0, cy, th.dim);
                        if *open { if let Some(l2) = &it.lay2 { self.dotrule(x + 12.0, y + TOOL_ROW, x + bw - 12.0, y + TOOL_ROW, th.hair);
                            let body = tool_body(raw, result.as_deref()); self.sel_run(m, it.idx, &body, l2, x + 28.0, y + TOOL_ROW + 8.0, th.bg); self.text(l2, x + 28.0, y + TOOL_ROW + 8.0, th.soft); self.chat_links(&mut lk, &body, l2, x + 28.0, y + TOOL_ROW + 8.0, &s.cwd, rect(cx0, ay0, cx1, ay1)); } }
                        self.hits.push(Hit { r: rect(x, y, x + bw, y + TOOL_ROW), a: Act::Tool(s.id, it.idx) });
                    }
                    Blk::Perm { rid, answered, rule, always, tool, input, .. } => { let l = l.unwrap();
                        let r = rect(x, y, x + bw, y + it.h - 18.0); self.panel(r, th.panel, Some(th.wait));
                        if th.look == Look::Current { self.fill(rect(r.left, r.top + 8.0, r.left + 3.0, r.bottom - 8.0), th.wait); }
                        self.sel_run(m, it.idx, &perm_text(tool, input, rule.as_deref()), l, x + 18.0, y + 10.0, th.panel);
                        self.text(l, x + 18.0, y + 10.0, th.text);
                        let by = r.bottom - 38.0;
                        match answered {
                            None => { let (w1, w2, w3) = if th.dot { (34.0, 34.0, 34.0) } else { (80.0, 112.0, 80.0) }; // dot look: icon-only cells
                                self.button("許可", rect(x + 18.0, by, x + 18.0 + w1, by + 28.0), th.acc, true, Act::Answer(s.id, rid.clone(), true)); let mut bx = x + 18.0 + w1 + 10.0;
                                if rule.is_some() { self.button("今後も許可", rect(bx, by, bx + w2, by + 28.0), th.acc, false, Act::AnswerAlways(s.id, rid.clone())); bx += w2 + 10.0; }
                                self.button("拒否", rect(bx, by, bx + w3, by + 28.0), th.bad, false, Act::Answer(s.id, rid.clone(), false)); }
                            Some(a) if th.dot => { self.px_icon(if *a { &IC_CHECK } else { &IC_X }, x + 28.0, by + 14.0, if *a { th.ok } else { th.bad }); if *a && *always { self.px_icon(&IC_CHECK2, x + 56.0, by + 14.0, th.ok); } } // answered: the icon, no sentence
                            Some(a) => self.line(if *a { if *always { "✔ 許可しました（今後も）" } else { "✔ 許可しました" } } else { "✖ 拒否しました" }, &g.ui_s, rect(x + 18.0, by + 6.0, x + 260.0, by + 26.0), if *a { th.ok } else { th.bad }),
                        }
                    }
                    Blk::Info(_, err) => { let l = l.unwrap(); let fin = matches!(&s.blocks[it.idx], Blk::Info(t, false) if t.strip_suffix(" ms").map_or(false, |n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))); if fin { self.pxgrid(&IC_CHECK, x - 2.0, y - 1.0, 2.0, 2.0, th.dim); } else { self.line("·", &g.mono_s, rect(x, y, x + 10.0, y + 14.0), th.dim); } if let Blk::Info(t, _) = &s.blocks[it.idx] { self.sel_run(m, it.idx, t, l, x + 12.0, y, th.bg); } self.text(l, x + 12.0, y, if *err { th.bad } else { th.dim }); }
                }
            }
            y += it.h;
        }
        if let Some((ph, l, pm)) = &partial { self.line(who_label(th, &s.agent), &g.mono_s, rect(colx, y, colx + 200.0, y + 14.0), th.acc); self.md_bg(pm, l, colx, y + 16.0, bw - 28.0); self.sel_run(m, s.blocks.len(), &pm.text, l, colx, y + 16.0, th.bg); self.text(l, colx, y + 16.0, th.soft); self.md_copy_buttons(m, s.id, s.blocks.len(), pm, l, colx, y + 16.0, colx + bw - 28.0, y + ph + 18.0, rect(cx0, ay0, cx1, ay1)); }
        self.rt.PopAxisAlignedClip();
        if let Some(p) = s.ed.pick.as_ref().filter(|p| !p.shown.is_empty()) { // prod98 / prod99: the @ / $ / / candidate list. Painted AFTER the chat blocks (they are drawn later in this function and used to cover it)
            let total = p.shown.len(); let n = total.min(6);
            let first = if p.sel < n { 0 } else { (p.sel + 1 - n).min(total - n) };
            let ph = 12.0 + 18.0 * (n + 1) as f32;
            let pr = rect(colx + 6.0, oy - ph - 4.0, colx + colw - 6.0, oy - 4.0);
            self.fill(rect(colx - 2.0, pr.top - 3.0, colx + colw + 2.0, pr.bottom + 2.0), th.bg); // the chat's own text starts at colx, 6px outside the panel: wipe that sliver so nothing of the chat shows beside the list
            self.round(pr, th.panel, 8.0); self.outline(pr, th.acc, 8.0, 1.0);
            let namew = p.shown[first..first + n].iter().map(|&i| g.width(&g.lay(&p.items[i].name, &g.mono_s, 2000.0))).fold(0.0f32, f32::max);
            let col = (namew + 16.0).min((pr.right - pr.left) * 0.5);
            for k in 0..n {
                let it = &p.items[p.shown[first + k]];
                let (y0, sel) = (pr.top + 4.0 + 18.0 * k as f32, first + k == p.sel);
                if sel { self.fill(rect(pr.left + 4.0, y0, pr.right - 4.0, y0 + 18.0), mix(th.panel, th.acc, 0.25)); }
                self.line(&it.name, &g.mono_s, rect(pr.left + 10.0, y0 + 1.0, pr.left + 10.0 + col - 8.0, y0 + 17.0), if sel { th.acc } else { th.text });
                let tag = if it.src.label().is_empty() { String::new() } else { format!("[{}] ", it.src.label()) };
                if !(tag.is_empty() && it.desc.is_empty()) { self.line(&format!("{tag}{}", it.desc), &g.mono_s, rect(pr.left + 10.0 + col, y0 + 1.0, pr.right - 10.0, y0 + 17.0), th.dim); }
            }
            let cut = if p.cut { "・多いので浅い階層から一部のみ" } else { "" };
            self.line(&format!("↑↓ 選択  Tab / Enter 決定  Esc 閉じる  （{}/{} 件{cut}）", p.sel + 1, total), &g.mono_s, rect(pr.left + 10.0, pr.bottom - 19.0, pr.right - 10.0, pr.bottom - 3.0), th.dim);
        }
        // ---------------- prod19 #6 rail outline: one tick per user turn on the chat's right edge; hover opens the outline, Alt+Up/Down jump (chat only, never the terminal grid)
        { let mut cum = 0.0f32; let (mut starts, mut titles) = (vec![], vec![]);
          for it in &items { if let Blk::User(t) = &s.blocks[it.idx] { starts.push(cum); titles.push(t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(34).collect::<String>()); } cum += it.h; }
          let top_y = total - view - sc;
          if starts.len() >= 2 && total > view { self.draw_rail(m.outline_open, Rail { starts, titles, total, view, top_y, x: cx1 - 18.0, y0: ay0 + 8.0, y1: ay1 - 8.0 }); }
        }
        // ---------------- terminal panes (3.22): independent PTYs, opened in the session's working folder
        if !my_terms.is_empty() {
            self.fill(rect(cx1, BAR_H + 1.0, w, h), th.side); // panes live strictly below the bar: a pane's × can never share pixels with the window's close cell
            self.hits.push(Hit { r: rect(cx1 - 5.0, BAR_H + 1.0, cx1 + 5.0, h), a: Act::Divider }); // prod51: grab it to resize chat | terminal
            if th.dot { self.dotrule(cx1, BAR_H + 2.0, cx1, h, if m.dragging || m.over_div { th.ring } else { th.hair }); } else { self.fill(rect(cx1, BAR_H + 1.0, cx1 + 1.0, h), th.hair); }
            let ph = (h - BAR_H - 1.0) / my_terms.len() as f32;
            for (n, tid) in my_terms.iter().enumerate() {
                let t = &m.terms[tid];
                let (y0, y1) = (BAR_H + 1.0 + n as f32 * ph, BAR_H + 1.0 + (n + 1) as f32 * ph);
                let focused = m.focus == Focus::Term(*tid);
                // 3.17: block navigation in the pane header (only once a command block exists): ◀ previous / ▶ next; while a block is shown also コピー and ライブ
                let mut title_r = w - 82.0; // prod43b/c: ◀▶ pair | 20px | log folder | 20px | ×  (cells; the icons are 19px so the visible gaps are ~25px)
                { let r = rect(w - 76.0, y0 + 2.0, w - 52.0, y0 + 22.0); if th.dot { self.px_icon(&IC_LOGS, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, th.acc); } else { self.line("ログ", &g.ui_s, rect(r.left, r.top + 1.0, r.right, r.bottom), th.acc); } self.hits.push(Hit { r, a: Act::OpenLogs }); } // prod43
                if !t.blocks.is_empty() {
                    for (k, (lab, a)) in [("◀", Act::BlockPrev(*tid)), ("▶", Act::BlockNext(*tid))].into_iter().enumerate() {
                        let r = rect(w - 144.0 + 24.0 * k as f32, y0 + 2.0, w - 120.0 + 24.0 * k as f32, y0 + 22.0);
                        if th.dot { self.px_icon(if lab == "◀" { &IC_PREV } else { &IC_NEXT }, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, th.acc); } else { self.line(lab, &g.ui_b, rect(r.left + 5.0, r.top, r.right, r.bottom), th.acc); } self.hits.push(Hit { r, a });
                    }
                    title_r = w - 150.0;
                    if t.view.is_some() {
                        for (k, (lab, a)) in [("ライブ", Act::BlockLive(*tid)), ("コピー", Act::BlockCopy(*tid))].into_iter().enumerate() {
                            let r = rect(w - 198.0 - 52.0 * k as f32, y0 + 2.0, w - 148.0 - 52.0 * k as f32, y0 + 22.0);
                            if th.dot { self.px_icon(if lab == "ライブ" { &IC_BACKTERM } else { &IC_COPY }, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0 - 1.0, th.acc); } else { self.line(lab, &g.ui_s, rect(r.left + 2.0, r.top + 1.0, r.right, r.bottom), th.acc); }
                            self.hits.push(Hit { r, a });
                        }
                        title_r = w - 254.0;
                    }
                }
                self.line(&format!("端末 #{}  {}", n + 1, s.cwd), &g.mono_s, rect(cx1 + 12.0, y0 + 6.0, title_r, y0 + 22.0), if focused { th.acc } else { th.dim });
                if th.dot { self.px_icon(&IC_X, w - 20.0, y0 + 12.0, th.acc); } else { self.line("×", &g.ui_b, rect(w - 26.0, y0 + 2.0, w - 8.0, y0 + 22.0), th.acc); } // prod56: the same token (th.acc) as the log-folder button beside it, so it is not mistaken for the window's close x (th.dim / th.text) // prod43c: the dot look's × is the same 19px icon as its neighbours (was a small text glyph)
                self.hits.push(Hit { r: rect(w - 32.0, y0, w, y0 + 24.0), a: Act::CloseTerm(*tid) });
                let area = rect(cx1 + 8.0, y0 + 26.0, w - 8.0, y1 - 6.0);
                self.hits.push(Hit { r: rect(cx1, y0, w, y1), a: Act::FocusTerm(*tid) });
                if focused { self.br.SetColor(&rgb(th.acc)); self.rt.DrawRectangle(&rect(area.left - 2.0, area.top - 2.0, area.right + 2.0, area.bottom + 2.0), &self.br, 1.0, None); }
                let (cols, rows) = (((area.right - area.left) / g.cw).floor().max(10.0) as u16, ((area.bottom - area.top) / g.ch).floor().max(3.0) as u16);
                self.term_want.push((*tid, cols, rows));
                if t.view.is_none() { TAREAS.with(|a| a.borrow_mut().push((*tid, area.left, area.top, area.right, area.bottom, g.cw, g.ch))); } // prod143
                self.rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                self.caret.set(None);
                let rows = self.draw_term(&t.term, area.left, area.top, focused);
                if focused { if let Some((cx, cy)) = self.caret.get() { self.ime = (cx.round() as i32, cy.round() as i32); } } // prod23 #5
                // 3.19: URLs / path:line on the live screen (one row at a time; a link wrapped over two rows is not joined)
                if t.view.is_none() { for (y, (cs, xs)) in rows.iter().enumerate() {
                    let text: String = cs.iter().collect(); if !text.contains(':') { continue; }
                    for l in links::find(&text) {
                        let (x0, x1) = (area.left + xs[l.start] as f32 * g.cw, area.left + (xs[l.end - 1] + 1) as f32 * g.cw);
                        self.add_link(&mut lk, rect(x0, area.top + y as f32 * g.ch, x1, area.top + (y + 1) as f32 * g.ch), &l.target, &s.cwd, area);
                    }
                } }
                // 3.17: the chosen command block is shown over the live screen (command, exit code, time, output); the shell keeps running underneath
                if let Some((i, b)) = t.view.and_then(|i| t.blocks.get(i).map(|b| (i, b))) {
                    self.fill(area, th.panel);
                    let (ic, col, code) = match b.exit { Some(0) => (&IC_CHECK, th.ok, String::new()), Some(c) => (&IC_X, th.bad, format!("  {c}")), None => (&IC_RING, th.dim, String::new()) }; // prod136: exit state = icon (check / x / ring), the code number only when it is not 0
                    self.pxgrid(ic, area.left + 8.0, area.top + 6.0, 2.0, 2.0, col);
                    self.line(&format!("{}/{}{}  {}ms", i + 1, t.blocks.len(), code, b.ms), &g.mono_s, rect(area.left + 26.0, area.top + 6.0, area.right - 8.0, area.top + 22.0), col);
                    self.line(&format!("❯ {}", b.cmd), &g.mono, rect(area.left + 8.0, area.top + 26.0, area.right - 8.0, area.top + 48.0), th.acc);
                    self.fill(rect(area.left + 8.0, area.top + 52.0, area.right - 8.0, area.top + 53.0), th.hair);
                    let ol = g.lay(&b.output, &g.tf, area.right - area.left - 20.0);
                    self.text(&ol, area.left + 8.0, area.top + 58.0, th.soft);
                    self.chat_links(&mut lk, &b.output, &ol, area.left + 8.0, area.top + 58.0, &s.cwd, rect(area.left, area.top + 54.0, area.right, area.bottom));
                }
                self.rt.PopAxisAlignedClip();
            }
        }
        if m.board { self.hits.push(Hit { r: rect(cx0, BAR_H + 1.0, w, h), a: Act::Nop }); let dr = self.hits.split_off(n_dr); self.hits.splice(0..0, dr); } // prod59: the drawer owns the clicks over it
        lk.append(&mut self.hits); self.hits = lk; // link regions first: the pane / row regions behind them must not win the click
        // 3.14 / prod52: the hovered session card's ONE box (summary + branch/ports + context), drawn last, opaque, NOT in the hit table (it never takes a click)
        if let Some(sid) = m.hover_sid {
            let row = self.hits.iter().find(|x| matches!(x.a, Act::Select(i) if i == sid)).map(|x| x.r);
            if let (Some(sess), Some(row)) = (m.sessions.get(&sid), row) {
                let t = card_hover_text(m, sess);
                if !t.is_empty() {
                    let l = g.lay(&t, &g.ui_s, 300.0); let (bw, bh) = (324.0, g.height(&l) + 22.0);
                    let (x0, y0) = (SIDEBAR_W + 6.0, row.top.min(h - bh - 8.0).max(BAR_H + 4.0));
                    let r = rect(x0, y0, x0 + bw, y0 + bh); self.fill(r, th.bg); self.dotrect(r, frame_c(th)); // an opaque ground in the app colour: nothing shows through
                    self.text(&l, x0 + 12.0, y0 + 11.0, th.text);
                }
            }
        }
    }

    /// libghostty-vt render state -> Direct2D (backgrounds first, then glyphs, so wide glyphs are not overpainted).
    unsafe fn draw_term(&self, t: &Term, ox: f32, oy: f32, cursor_on: bool) -> Vec<(Vec<char>, Vec<u32>)> {
        let g = self.g;
        let mut rows_out: Vec<(Vec<char>, Vec<u32>)> = Vec::new(); // per screen row: its characters and the column each one sits in (3.19 link detection)
        if ghostty_render_state_update(t.rs, t.term) != 0 { return rows_out; }
        let mut colors: Colors = std::mem::zeroed(); colors.size = std::mem::size_of::<Colors>();
        ghostty_render_state_get(t.rs, D_COLORS, &mut colors as *mut _ as *mut c_void);
        let mut cur: Cursor = std::mem::zeroed(); cur.size = std::mem::size_of::<Cursor>();
        ghostty_render_state_get(t.rs, D_CURSOR, &mut cur as *mut _ as *mut c_void);
        let light = self.th.dot && is_light(self.th.bg); // prod67: on a light variant the terminal's light-on-dark defaults are swapped for the theme's own, and bright ANSI colours are darkened to stay readable
        let to_rgb = |c: u32| Rgb { r: (c >> 16 & 255) as u8, g: (c >> 8 & 255) as u8, b: (c & 255) as u8 };
        if light { colors.foreground = to_rgb(self.th.text); colors.background = to_rgb(self.th.side); }
        let dark_on_light = |c: Rgb| if light && (c.r as u32 * 299 + c.g as u32 * 587 + c.b as u32 * 114) / 1000 > 140 { let k = |v: u8| (v as f32 * 0.45) as u8; Rgb { r: k(c.r), g: k(c.g), b: k(c.b) } } else { c };
        let col = |c: Rgb| D2D1_COLOR_F { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: 1.0 };
        let (w, h) = (t.cols as f32 * g.cw, t.rows as f32 * g.ch);
        self.br.SetColor(&if self.th.dot { rgb(self.th.side) } else { col(colors.background) }); self.rt.FillRectangle(&rect(ox, oy, ox + w, oy + h), &self.br); // prod32: the dot look paints the pane in the app ground colour (charcoal), not libghostty's black
        ghostty_render_state_get(t.rs, D_ROW_ITER, &mut t.rows_it.clone() as *mut H as *mut c_void);
        let mut y = 0u32;
        while ghostty_render_state_row_iterator_next(t.rows_it) {
            ghostty_render_state_row_get(t.rows_it, ROW_CELLS, &mut t.cells.clone() as *mut H as *mut c_void);
            let mut x = 0u32;
            let picked = t.row_selection(); // prod143
            let mut glyphs: Vec<(D2D_RECT_F, Rgb, Vec<u16>, u16)> = Vec::new();
            let (mut rc, mut rx): (Vec<char>, Vec<u32>) = (vec![], vec![]);
            while ghostty_render_state_row_cells_next(t.cells) {
                let mut raw = 0u64; ghostty_render_state_row_cells_get(t.cells, C_RAW, &mut raw as *mut _ as *mut c_void);
                let mut wide = 0i32; ghostty_cell_get(raw, CELL_WIDE, &mut wide as *mut _ as *mut c_void);
                let mut style = Style::default(); ghostty_render_state_row_cells_get(t.cells, C_STYLE, &mut style as *mut _ as *mut c_void);
                let (mut fg, mut bg, mut has_bg, mut c) = (colors.foreground, colors.background, false, Rgb::default());
                if ghostty_render_state_row_cells_get(t.cells, C_FG, &mut c as *mut _ as *mut c_void) == 0 { fg = dark_on_light(c); }
                if ghostty_render_state_row_cells_get(t.cells, C_BG, &mut c as *mut _ as *mut c_void) == 0 { bg = c; has_bg = true; }
                if style.flags & F_INVERSE != 0 { std::mem::swap(&mut fg, &mut bg); has_bg = true; }
                let (px, py) = (ox + x as f32 * g.cw, oy + y as f32 * g.ch);
                let r = rect(px, py, px + g.cw * if wide == 1 { 2.0 } else { 1.0 }, py + g.ch);
                if has_bg { self.br.SetColor(&col(bg)); self.rt.FillRectangle(&r, &self.br); }
                // prod143: the chat's band (accent 30%) behind the glyph; a wide character is highlighted whole, whichever half was picked
                if picked.is_some_and(|(a, b)| { let hit = |x: u32| x >= a && x <= b; hit(x) || (wide == 1 && hit(x + 1)) || (wide == 2 && x > 0 && hit(x - 1)) }) {
                    let ground = if has_bg { (bg.r as u32) << 16 | (bg.g as u32) << 8 | bg.b as u32 } else if self.th.dot { self.th.side } else { (colors.background.r as u32) << 16 | (colors.background.g as u32) << 8 | colors.background.b as u32 };
                    self.br.SetColor(&rgb(mix(ground, self.th.acc, 0.30))); self.rt.FillRectangle(&r, &self.br);
                }
                let mut tmp = [0u8; 64]; let mut b = Buffer { ptr: tmp.as_mut_ptr(), cap: 64, len: 0 };
                ghostty_render_state_row_cells_get(t.cells, C_UTF8, &mut b as *mut _ as *mut c_void);
                if wide != 2 { if b.len > 0 { for ch in String::from_utf8_lossy(&tmp[..b.len]).chars() { rc.push(ch); rx.push(x); } } else { rc.push(' '); rx.push(x); } }
                if b.len > 0 && wide != 2 && style.flags & F_INVISIBLE == 0 {
                    let s: Vec<u16> = String::from_utf8_lossy(&tmp[..b.len]).encode_utf16().collect();
                    if s != [0x20] { glyphs.push((r, fg, s, style.flags)); }
                }
                x += 1;
            }
            for (r, fg, s, flags) in glyphs {
                self.br.SetColor(&col(fg));
                self.rt.DrawText(&s, if flags & F_BOLD != 0 { &g.tf_b } else { &g.tf }, &r, &self.br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                if flags & F_UL_MASK != 0 { self.rt.FillRectangle(&D2D_RECT_F { top: r.bottom - 2.0, ..r }, &self.br); }
                if flags & F_STRIKE != 0 { let mid = (r.top + r.bottom) / 2.0; self.rt.FillRectangle(&D2D_RECT_F { top: mid, bottom: mid + 1.0, ..r }, &self.br); }
            }
            rows_out.push((rc, rx));
            y += 1;
        }
        let _ = ghostty_render_state_clean(t.rs);
        if cur.visible && cur.viewport_has_value && cursor_on {
            let (px, py) = (ox + cur.viewport_x as f32 * g.cw, oy + cur.viewport_y as f32 * g.ch);
            self.br.SetColor(&col(if colors.cursor_has_value { colors.cursor } else { colors.foreground }));
            self.rt.DrawRectangle(&rect(px, py, px + g.cw * if cur.wide_tail { 2.0 } else { 1.0 }, py + g.ch), &self.br, 1.5, None);
            self.caret.set(Some((px, py))); // prod23 #5: the IME composition window goes to this cell (the focused pane's caret)
        }
        rows_out
    }
}

// ------------------------------------------------------------------ app (window mode)
struct App { theme: Theme, theme_idx: usize, g: G, m: Model, rt: Option<ID2D1HwndRenderTarget>, hits: Vec<Hit>, ime: (i32, i32), hi_surrogate: u16, sent_sizes: BTreeMap<u32, (u16, u16)>,
    hover: Option<u32>, pressed: Option<u32>, tme_armed: bool,
    rail: Option<Rail>, timer_ms: u64, last_phase: u64, last_tail: i32,
    border_on: bool, // prod142: the last known "accent_border" setting; outlives a "reset" that empties Model.cfg
    edge: Option<u32> } // prod142: the edge line to draw (0xRRGGBB); None while inactive or off // chrome button cell under the pointer / pressed down; TrackMouseEvent is armed once per entry
static mut APP: *mut App = null_mut();

static HOVER: Mutex<u32> = Mutex::new(0); // the session row the pointer is on now (0 = none); a delayed request is sent only if it is still the one
/// 3.14: the pointer moved over `a`. A new session row -> ask the host for its summary after a short rest (never while the pointer just passes by).
fn hover_row(m: &mut Model, a: Option<Act>) {
    let sid = match a { Some(Act::Select(i)) | Some(Act::Panel(i)) => Some(i), _ => None }; // prod57: name, gauge and status open the same box
    if m.hover_sid == sid { return; }
    m.hover_sid = sid; m.dirty = true; *HOVER.lock().unwrap() = sid.unwrap_or(0);
    if let Some(sid) = sid { std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(350)); if *HOVER.lock().unwrap() == sid { req_bg(json!({"cmd":"summary","sid":sid})); } }); }
}

// ---- 3.20: image paste / drop -> a file path in the prompt (no inline display, no side preview)
fn image_dir() -> std::path::PathBuf { proto::data_dir().join("images") }
fn new_image_path() -> std::path::PathBuf {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let d = image_dir(); let _ = std::fs::create_dir_all(&d); d.join(format!("clip-{ms}.png"))
}
unsafe fn write_png(path: &std::path::Path, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
    let bmp = wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, bgra).map_err(|e| e.to_string())?;
    let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, null()).map_err(|e| e.to_string())?;
    let stream = wic.CreateStream().map_err(|e| e.to_string())?;
    let wpath: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
    stream.InitializeFromFilename(PCWSTR(wpath.as_ptr()), 0x40000000).map_err(|e| e.to_string())?;
    enc.Initialize(&stream, WICBitmapEncoderNoCache).map_err(|e| e.to_string())?;
    let mut frame = None; enc.CreateNewFrame(&mut frame, null_mut()).map_err(|e| e.to_string())?;
    let frame = frame.ok_or("no frame")?;
    frame.Initialize(None).map_err(|e| e.to_string())?; frame.SetSize(w, h).map_err(|e| e.to_string())?;
    let mut pf = GUID_WICPixelFormat32bppBGRA; frame.SetPixelFormat(&mut pf).map_err(|e| e.to_string())?;
    frame.WriteSource(&bmp, null()).map_err(|e| e.to_string())?; frame.Commit().map_err(|e| e.to_string())?; enc.Commit().map_err(|e| e.to_string())
}
/// A DIB (the clipboard's CF_DIB payload) -> a PNG file under data/images; returns its path.
unsafe fn save_dib_png(dib: &[u8]) -> Result<String, String> {
    let (w, h, px) = hachiware::img::dib_to_bgra(dib).ok_or("対応していない画像形式です（24/32bit のビットマップのみ）")?;
    let p = new_image_path(); write_png(&p, w, h, &px)?; Ok(p.to_string_lossy().replace('\\', "/"))
}
unsafe fn clip_bytes(fmt: u32) -> Option<Vec<u8>> {
    let hd = GetClipboardData(fmt).ok()?; let hg = HGLOBAL(hd.0); let n = GlobalSize(hg); let p = GlobalLock(hg) as *const u8;
    if p.is_null() { return None }
    let v = std::slice::from_raw_parts(p, n).to_vec(); let _ = GlobalUnlock(hg); Some(v)
}
/// The clipboard's image (a "PNG" format is written as is; otherwise CF_DIB is converted) -> a file path. Err("none") = no image there.
unsafe fn save_clip_image(h: HWND) -> Result<String, String> {
    OpenClipboard(Some(h)).map_err(|e| format!("クリップボードを開けません: {e}"))?;
    let r = (|| {
        let png = RegisterClipboardFormatW(w!("PNG"));
        if png != 0 && IsClipboardFormatAvailable(png).is_ok() { if let Some(b) = clip_bytes(png) { if b.starts_with(b"\x89PNG") {
            let p = new_image_path(); std::fs::write(&p, &b).map_err(|e| e.to_string())?; return Ok(p.to_string_lossy().replace('\\', "/")); } } }
        if IsClipboardFormatAvailable(8).is_ok() { let b = clip_bytes(8).ok_or("クリップボードの画像を読めません")?; return save_dib_png(&b); }
        Err("none".to_string())
    })();
    let _ = CloseClipboard(); r
}
/// Put image paths into the current session's prompt box (paste and drop both end here).
fn attach_paths(m: &mut Model, paths: &[String]) {
    if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { hachiware::img::insert_paths(&mut s.ed.text, paths); s.ed.caret = s.ed.text.len(); m.dirty = true; }
}
/// Dropped files: images go into the prompt as paths, anything else is refused with a notice.
fn drop_paths(m: &mut Model, files: Vec<String>) {
    let (img, other): (Vec<String>, Vec<String>) = files.into_iter().map(|f| f.replace('\\', "/")).partition(|f| hachiware::img::is_image_path(f));
    if !other.is_empty() { m.notice = format!("画像ではないので入れませんでした: {}", other.join(", ")); }
    attach_paths(m, &img);
}
unsafe fn paste_image(app: &mut App, h: HWND) {
    match save_clip_image(h) { Ok(p) => attach_paths(&mut app.m, &[p]), Err(e) if e == "none" => {}, Err(e) => app.m.notice = format!("画像を貼れませんでした: {e}") }
}

unsafe fn clipboard_text(h: HWND) -> Option<String> {
    OpenClipboard(Some(h)).ok()?;
    let r = (|| { let hd = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?; let p = GlobalLock(HGLOBAL(hd.0)) as *const u16; if p.is_null() { return None; }
        let mut n = 0; while *p.add(n) != 0 { n += 1; } let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n)); let _ = GlobalUnlock(HGLOBAL(hd.0)); Some(s) })();
    let _ = CloseClipboard(); r
}
/// prod46: does this key press send the chat message? Only Ctrl+Enter, only in the chat box (a plain Enter is a new line; the terminal panes are untouched).
fn enter_sends(vk: VIRTUAL_KEY, ctrl: bool, in_chat: bool) -> bool { vk == VK_RETURN && ctrl && in_chat }
/// prod95: the key the window just saw, in the form config.json stores (shared by WM_KEYDOWN and WM_SYSKEYDOWN).
fn key_of(vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> keys::Key { keys::Key::new(ctrl, alt, shift, vk.0) }
/// prod95 / prod96: does this key press mean one of the chat box's actions? A user assignment wins over the
/// default because `effective` reads config.json first; conflicts resolve in SPECS order (the settings screen warns).
fn chat_key(m: &Model, key: keys::Key) -> Option<keys::Act> { keys::key_action(&m.cfg, key) }
/// prod95: the chat box owns its keys only while it is the focused, unblocked input (the same gate Ctrl+Enter uses).
fn chat_ready(m: &Model) -> bool { m.focus == Focus::Chat && m.set.is_none() && m.arch.is_none() && !m.picking() && !(m.board && !m.board_drawer) }
/// prod98: the folder `@` files are listed from = the folder Claude Code itself runs in (the live child's, else the session's).
fn trigger_cwd(s: &Sess) -> std::path::PathBuf { std::path::PathBuf::from(if s.run_cwd.is_empty() { &s.cwd } else { &s.run_cwd }) }
/// prod96: path completion is against the process's current directory (the definition says so, not the session's cwd).
fn chat_cwd() -> std::path::PathBuf { std::env::current_dir().unwrap_or_default() }

/// prod97 (R1–R3): the WM_CHAR `TranslateMessage` sends right after this KEYDOWN. A key the chat box
/// consumed on KEYDOWN (Tab, Enter, Backspace, Ctrl+], Ctrl+G, ...) must not leave its character behind,
/// so the window remembers this and `chat_char` drops exactly that one WM_CHAR.
fn key_char(vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> Option<char> {
    if alt { return None; } // Alt+… arrives as WM_SYSCHAR (AltGr layouts may send WM_CHAR; chat_char's guards cover it)
    match vk.0 {
        v if v == VK_BACK.0 => Some('\u{8}'),
        v if v == VK_TAB.0 => Some('\t'),
        v if v == VK_RETURN.0 => Some('\r'),
        v if v == VK_ESCAPE.0 => Some('\u{1b}'),
        v if v == VK_SPACE.0 && !ctrl => Some(' '),
        0x41..=0x5A if ctrl => char::from_u32((vk.0 - 0x40) as u32), // Ctrl+A..Z -> 0x01..0x1A
        0x41..=0x5A => char::from_u32(if shift { vk.0 as u32 } else { vk.0 as u32 + 32 }), // plain typing (driver stage)
        0x30..=0x39 if !ctrl => char::from_u32(vk.0 as u32),
        0xDB if ctrl => Some('\u{1b}'), // Ctrl+[
        0xDC if ctrl => Some('\u{1c}'), // Ctrl+\
        0xDD if ctrl => Some('\u{1d}'), // Ctrl+]  <- the one that ate the jump (R1)
        0xDE if ctrl => Some('\u{1e}'), // Ctrl+^
        0xBD if ctrl => Some('\u{1f}'), // Ctrl+_ / Ctrl+-
        _ => None,
    }
}
/// prod95: run one chat editing key. Kills also go to the clipboard, so Ctrl+V puts them back (the decision file).
fn chat_apply(m: &mut Model, act: keys::Act) -> Option<String> {
    let Some(sid) = m.cur else { return None };
    let Some(s) = m.sessions.get_mut(&sid) else { return None };
    let killed = s.ed.apply_act(act, &chat_cwd());
    s.ed.pick_sync(); // prod98: a caret move / kill / history recall may have left the trigger word
    m.dirty = true;
    killed.filter(|t| !t.is_empty())
}
/// prod97 (R11): the cancel key comes from config.json like every other binding — a reassigned
/// `chat.search-cancel` must work inside the find panel / history search / jump wait too. Esc is kept.
fn is_cancel_key(m: &Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> bool {
    vk == VK_ESCAPE || matches!(chat_key(m, key_of(vk, ctrl, alt, shift)), Some(keys::Act::SearchCancel))
}

/// prod96: one typed character, through the SAME path the window's WM_CHAR and the offscreen driver use.
/// While a history search or the find panel is open, the characters belong to it; a pending jump eats exactly one.
fn chat_char(m: &mut Model, c: char) -> bool {
    // prod97 (R1–R3): the character of a key that KEYDOWN already handled. It must not type, insert a
    // newline, run a second Backspace, or become the jump target — drop it once and keep going.
    if let Some(e) = m.eat_char.take() {
        if e == c { return true; }
    }
    if m.focus != Focus::Chat { return false; }
    if !c.is_control() { m.sel = None; } // prod105: typing ends the selection (a control char such as the Ctrl+C one must not)
    let Some(sid) = m.cur else { return false };
    let (burst, single) = (m.ime_burst > 0, m.ime_single);
    m.ime_burst = m.ime_burst.saturating_sub(1); m.ime_single = false;
    // prod99: an IME that handles a lone key itself (this machine: MS-IME with NoDirectInputMode=1) hands back "/" or "$", or the full-width "／" "＄" "＠" - one character: that IS the typed trigger
    let direct = !burst;
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    let c = if single { let a = match c { '／' => '/', '＄' => '$', '＠' => '@', o => o }; if a != c && !s.ed.trigger_pos_ok(a) { c } else { a } } else { c }; // a full-width character becomes the ASCII trigger only where that trigger could open
    if s.ed.hs.is_some() {
        match c { '\r' => s.ed.hsearch_accept(), '\u{8}' => s.ed.hsearch_backspace(), '\u{1b}' => { s.ed.cancel_all(); }
            c if c >= ' ' => s.ed.hsearch_char(c), _ => {} }
        m.dirty = true; return true;
    }
    if s.ed.find.is_some() {
        match c { '\r' | '\t' | '\u{8}' => {} '\u{1b}' => { s.ed.cancel_all(); }
            c if c >= ' ' => s.ed.find_char(c), _ => {} }
        m.dirty = true; return true;
    }
    if s.ed.jump.is_some() {
        // R1: only a printable character is a jump target. A stray control WM_CHAR (Ctrl+] itself, Tab,
        // a failed AltGr delivery) must leave the wait armed instead of cancelling it.
        if c >= ' ' && c != '\u{7f}' { s.ed.jump_char(c); }
        m.dirty = true; return true;
    }
    if c == '\r' { s.ed.push_char('\n'); }
    else if c == '\u{8}' { s.ed.backspace(); }
    else if (c >= ' ' && c != '\u{7f}' && c != '\u{1b}') || c == '\t' {
        let pos_ok = matches!(c, '@' | '$' | '/') && s.ed.trigger_pos_ok(c);
        s.ed.push_char(c);
        // prod98: @ / $ / / open a candidate list - only from a real key press (`direct`), never from an IME commit
        if matches!(c, '@' | '$' | '/') {
            s.ed.typed_trigger(c, direct, &trigger_cwd(s), &hachiware::trigger::home_dir());
            if !direct && pos_ok { s.ed.note = "IME が確定した文字なので候補は出しません（半角で直接打つと出ます）".into(); }
        }
    }
    else { return false; }
    s.ed.pick_sync();
    m.dirty = true; true
}

/// prod96: keys that belong to the find & replace panel while it is open (nothing else may fire behind it).
fn find_key(m: &mut Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> bool {
    if m.focus != Focus::Chat { return false; } // a terminal pane keeps every key, panel or not
    let Some(sid) = m.cur else { return false };
    if !m.sessions.get(&sid).map(|s| s.ed.find.is_some()).unwrap_or(false) { return false; }
    let cancel = is_cancel_key(m, vk, ctrl, alt, shift);
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    let hit = |s: &mut Sess| -> bool {
        if cancel { s.ed.cancel_all(); }
        else if ctrl && vk == VIRTUAL_KEY(b'R' as u16) { if shift { s.ed.find_replace_all(); } else { s.ed.find_replace_one(); } }
        else if ctrl && vk == VK_RETURN { if shift { s.ed.find_replace_all(); } else { s.ed.find_replace_one(); } }
        else if vk == VK_TAB { let f = s.ed.find.as_mut().unwrap(); f.field = if f.field == 0 { 1 } else { 0 }; }
        else if vk == VK_RETURN { s.ed.find_step(if shift { -1 } else { 1 }); }
        else if vk == VK_UP { s.ed.find_step(-1); }
        else if vk == VK_DOWN { s.ed.find_step(1); }
        else if vk == VK_BACK && !ctrl { s.ed.find_backspace(); }
        true
    };
    let r = hit(s); m.dirty = true; r
}

/// prod96: the keys that belong to an incremental history search (typing is WM_CHAR, handled by chat_char).
fn hsearch_key(m: &mut Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> bool {
    if m.focus != Focus::Chat { return false; }
    let Some(sid) = m.cur else { return false };
    if !m.sessions.get(&sid).map(|s| s.ed.hs.is_some()).unwrap_or(false) { return false; }
    let act = chat_key(m, key_of(vk, ctrl, alt, shift));
    let cancel = is_cancel_key(m, vk, ctrl, alt, shift);
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    if cancel { s.ed.cancel_all(); }
    else if vk == VK_RETURN { s.ed.hsearch_accept(); }
    else if vk == VK_BACK && !ctrl { s.ed.hsearch_backspace(); }
    else if act == Some(keys::Act::HistorySearchBack) { s.ed.hsearch_repeat(true); } // prod97 (R5)
    else if act == Some(keys::Act::HistorySearchForward) { s.ed.hsearch_repeat(false); }
    m.dirty = true; true
}
/// prod96: while waiting for the jump character, Esc / the cancel key stop it and every other press is
/// consumed (the character itself arrives as WM_CHAR and is taken by chat_char).
fn jump_key(m: &mut Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> bool {
    if m.focus != Focus::Chat { return false; }
    let Some(sid) = m.cur else { return false };
    if !m.sessions.get(&sid).map(|s| s.ed.jump.is_some()).unwrap_or(false) { return false; }
    let cancel = is_cancel_key(m, vk, ctrl, alt, shift);
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    if cancel { s.ed.cancel_all(); } // prod97 (R4): all search states at once
    m.dirty = true; true
}
/// prod98: the keys of an open trigger list. Only while it has a match: Up / Down move, Tab / Enter choose, Esc / the cancel key close.
/// Ctrl+Enter is NOT taken (it still sends); every other key (typing, Backspace, caret keys) edits the text and the list follows it.
fn pick_key(m: &mut Model, vk: VIRTUAL_KEY, ctrl: bool, alt: bool, shift: bool) -> bool {
    if !chat_ready(m) { return false; }
    let Some(sid) = m.cur else { return false };
    if !m.sessions.get(&sid).map(|s| s.ed.pick_active()).unwrap_or(false) { return false; }
    if ctrl && vk == VK_RETURN { return false; }
    let cancel = is_cancel_key(m, vk, ctrl, alt, shift);
    let plain = !ctrl && !alt && !shift;
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    if cancel { s.ed.pick_close(); }
    else if plain && vk == VK_UP { s.ed.pick_move(-1); }
    else if plain && vk == VK_DOWN { s.ed.pick_move(1); }
    else if plain && (vk == VK_TAB || vk == VK_RETURN) { s.ed.pick_accept(); }
    else { return false; }
    m.dirty = true; true
}
/// prod97: whether the WM_CHAR followed by a handled KEYDOWN must be dropped. True only when the KEYDOWN
/// already did that key's work (Tab / Enter / Backspace / Esc and every Ctrl shortcut); never for a plain
/// printable key, whose WM_CHAR is the input itself (jump target, history query, find text).
fn eat_for(key: keys::Key) -> Option<char> {
    if key.alt { return None; }
    let vk = VIRTUAL_KEY(key.vk);
    if key.ctrl { return key_char(vk, true, false, key.shift); }
    match key.vk {
        v if v == VK_ESCAPE.0 || v == VK_RETURN.0 || v == VK_TAB.0 || v == VK_BACK.0 => key_char(vk, false, false, key.shift),
        _ => None,
    }
}
/// prod97: the KEYDOWN stage of one chat-box press, in the window's order. Returns Some(kill text) when
/// the key was consumed (None inside = nothing for the clipboard), None when nothing claimed it.
fn chat_key_down(m: &mut Model, key: keys::Key) -> Option<Option<String>> { let r = chat_key_down_inner(m, key); if r.is_some() { m.sel = None; } r } // prod105: a key the box handled ends the selection
fn chat_key_down_inner(m: &mut Model, key: keys::Key) -> Option<Option<String>> {
    let vk = VIRTUAL_KEY(key.vk);
    m.eat_char = None; // a new press invalidates the previous expectation
    if vk.0 != 0xE5 { m.ime_burst = 0; m.ime_single = false; } // prod99: a real key ends whatever the IME was committing
    if find_key(m, vk, key.ctrl, key.alt, key.shift) { m.eat_char = eat_for(key); return Some(None); }
    if hsearch_key(m, vk, key.ctrl, key.alt, key.shift) { m.eat_char = eat_for(key); return Some(None); }
    if jump_key(m, vk, key.ctrl, key.alt, key.shift) { m.eat_char = eat_for(key); return Some(None); }
    if pick_key(m, vk, key.ctrl, key.alt, key.shift) { m.eat_char = eat_for(key); return Some(None); }
    if !chat_ready(m) { return None; }
    let Some(act) = chat_key(m, key) else { return arrow_key(m, key) };
    let killed = chat_apply(m, act);
    m.eat_char = key_char(vk, key.ctrl, key.alt, key.shift); // an action consumed the key: its char must not type
    Some(killed)
}
/// prod100 / prod101: the plain arrow keys move the caret; Home / End / Delete do what Ctrl+A / Ctrl+E / Ctrl+D do (nothing in the 44 bindings claimed them). Left / Right = one character, Up / Down = one
/// line. They are tried only AFTER the binding lookup, so a user's own assignment of an arrow still wins; an open candidate list took
/// Up / Down earlier (pick_key) and Left / Right edit through here, the list following. Shift / Ctrl / Alt arrows are not taken.
fn arrow_key(m: &mut Model, key: keys::Key) -> Option<Option<String>> {
    if key.ctrl || key.alt || key.shift { return None; }
    let vk = VIRTUAL_KEY(key.vk);
    let (left, right, up, down) = (vk == VK_LEFT, vk == VK_RIGHT, vk == VK_UP, vk == VK_DOWN);
    let op = if vk == VK_HOME { Some(keys::ChatOp::LineStart) } else if vk == VK_END { Some(keys::ChatOp::LineEnd) } else if vk == VK_DELETE { Some(keys::ChatOp::DeleteChar) } else { None }; // prod101: Home / End / Delete = Ctrl+A / Ctrl+E / Ctrl+D
    if !(left || right || up || down) && op.is_none() { return None; }
    let sid = m.cur?;
    let s = m.sessions.get_mut(&sid)?;
    if let Some(op) = op { s.ed.apply_act(keys::Act::Edit(op), &chat_cwd()); }
    else if left { s.ed.apply_act(keys::Act::Edit(keys::ChatOp::CharBack), &chat_cwd()); }
    else if right { s.ed.apply_act(keys::Act::Edit(keys::ChatOp::CharForward), &chat_cwd()); }
    else { s.ed.line_move(down); }
    s.ed.pick_sync(); m.dirty = true;
    Some(None)
}
/// prod97: the offscreen driver's / tests' one key press = the KEYDOWN stage above *plus* the WM_CHAR the
/// window would receive next. Running both stages is what makes R1–R3 visible offscreen.
fn chat_key_press(m: &mut Model, key: keys::Key) -> Option<Option<String>> {
    let r = chat_key_down(m, key);
    if let Some(c) = key_char(VIRTUAL_KEY(key.vk), key.ctrl, key.alt, key.shift) { chat_char(m, c); }
    r
}
/// prod96: load this session's sent inputs out of the host's own history file, once per UI process.
fn ensure_hist(m: &mut Model) {
    let Some(sid) = m.cur else { return };
    let Some(s) = m.sessions.get_mut(&sid) else { return };
    if s.ed.hist_loaded { return; }
    let lines = hachiware::restore::load_history(&hachiware::proto::data_dir(), sid);
    s.ed.set_history(keys::history_inputs(&lines));
}
/// prod96: one greppable line with everything an offscreen test needs (text, caret, history / search / find state).
fn dump_state(m: &Model, step: &str) {
    let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) else { println!("state step={step} sid=none"); return };
    let e = &s.ed;
    let hs = e.hs.as_ref().map(|h| format!("{}:{}", if h.back { "back" } else { "fwd" }, h.q)).unwrap_or_else(|| "-".into());
    let find = e.find.as_ref().map(|f| format!("open:{}:{}:{}:{}", f.field, f.q, f.r, f.matches.len())).unwrap_or_else(|| "-".into());
    let comp = format!("{}:{}", e.comp.as_ref().map(|c| c.len()).unwrap_or(0), if e.comp_open { 1 } else { 0 });
    let jump = e.jump.map(|j| if j == keys::Jump::Back { "back" } else { "fwd" }).unwrap_or("-");
    let pick = e.pick.as_ref().map(|p| format!("{:?}:{}:{}:{}:{}", p.kind, p.q, p.shown.len(), p.sel, p.shown.get(p.sel).map(|&i| p.items[i].name.as_str()).unwrap_or("-"))).unwrap_or_else(|| "-".into());
    println!("state step={step} text={} caret={} cbytes={} hp={}/{} hs={hs} find={find} comp={comp} jump={jump} pick={pick} status={}",
        e.text.replace('\n', "\\n"), e.caret_utf16(), e.caret, e.hp, e.hist.len(), e.status().unwrap_or_default().replace('\n', " "));
}
/// prod95: Ctrl+C / Ctrl+X have no selection to work on, so they act on the whole box (X is one undo step).
/// prod105: Ctrl+C copies the selected conversation text when there is some; with no selection (and for Ctrl+X) it is the box, as before.
unsafe fn chat_copy(m: &mut Model, h: HWND, cut: bool) -> bool {
    if !cut { if let Some(t) = sel_copy_text(m) { set_clipboard(h, &t); m.dirty = true; return true; } }
    let Some(sid) = m.cur else { return false };
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    let t = if cut { s.ed.cut_all() } else { (!s.ed.text.is_empty()).then(|| s.ed.text.clone()) };
    if let Some(t) = t.filter(|t| !t.is_empty()) { set_clipboard(h, &t); }
    m.dirty = true; true
}
/// prod95: the keybinding list is waiting for a key. Returns true when the press belongs to recording (the caller
/// must not run any shortcut). Esc cancels; modifiers alone wait for the real key; a recorded key is saved at once.
unsafe fn key_record(app: &mut App, vk: VIRTUAL_KEY) -> bool {
    if !app.m.key_rec { return false; }
    if vk == VK_ESCAPE { app.m.key_rec = false; app.m.dirty = true; return true; }
    if matches!(vk.0, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C) { return true; } // Shift / Ctrl / Alt / Win alone: not a binding
    let Some(sp) = app.m.keypick.and_then(|i| keys::SPECS.get(i)) else { return true };
    if sp.phase != keys::Phase::Chat { return true; }
    let k = key_of(vk, GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_MENU.0 as i32) < 0, shift_down());
    let mut map = app.m.cfg["keybinds"].as_object().cloned().unwrap_or_default();
    keys::assign(&mut map, sp.id, k);
    app.m.cfg["keybinds"] = Value::Object(map.clone());
    req_bg(json!({"cmd":"config_set","keybinds":map}));
    req_bg_reply(json!({"cmd":"config_get"}));
    app.m.key_rec = false; app.m.dirty = true; true
}
/// prod51: the terminal pane's width. `ratio` = its share of the space right of the sidebar; never narrower than 240px, and the chat keeps at least 360px.
fn term_width(w: f32, ratio: f32) -> f32 { let avail = (w - SIDEBAR_W).max(0.0); (avail * ratio).floor().clamp(240.0, (avail - 360.0).max(240.0)) }
fn term_ratio(m: &Model) -> f32 { m.cfg["term_ratio"].as_f64().map(|v| (v as f32).clamp(0.15, 0.85)).unwrap_or(0.45) }
/// the share a pointer at client x means (clamped by term_width when drawn)
fn ratio_for_x(x: f32, w: f32) -> f32 { ((w - x) / (w - SIDEBAR_W).max(1.0)).clamp(0.15, 0.85) }
fn shift_down() -> bool { unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 } }

/// opening a session clears its unread mark: locally at once, and on the host (which owns the mark) in the background
fn mark_seen(m: &mut Model, id: u32) { if let Some(s) = m.sessions.get_mut(&id) { if s.unread > 0 { s.unread = 0; req_bg(json!({"cmd":"seen","sid":id})); } } }
/// 3.16/3.19: what a clicked link means. http(s) URLs as they are; "path:line" is resolved against the session folder and must be
/// an existing file that is not a program/script/shortcut (clicking text from a conversation must never start something).
fn resolve_target(t: &str, cwd: &str) -> Result<String, String> {
    if t.starts_with("http://") || t.starts_with("https://") {
        return if t.chars().any(|c| c.is_whitespace() || c.is_control()) { Err("URL が不正です".into()) } else { Ok(t.to_string()) };
    }
    let path = match t.rsplit_once(':') { Some((p, l)) if !l.is_empty() && l.chars().all(|c| c.is_ascii_digit()) => p, _ => t };
    let p = std::path::Path::new(path);
    // UNC / device paths (\\server\share, \\?\, //host) would reach out over the network or to devices: never from clicked text
    if path.replace('/', "\\").starts_with("\\\\") { return Err("ネットワーク／デバイスのパスは開きません".into()); }
    // a trailing dot or space in any segment is stripped by Windows, so "evil.txt." could be a different file than the name checked
    if path.split(|c| c == '/' || c == '\\').any(|seg| seg.ends_with('.') && seg != "." && seg != ".." || seg.ends_with(' ')) { return Err("パスが不正です".into()); }
    let full = if p.is_absolute() { p.to_path_buf() } else { std::path::Path::new(cwd).join(p) };
    let full = std::fs::canonicalize(&full).map_err(|_| format!("ファイルが見つかりません: {}", full.display()))?;
    if !full.is_file() { return Err(format!("ファイルが見つかりません: {}", full.display())); }
    let canon = full.to_string_lossy().to_string();
    let plain = match canon.strip_prefix("\\\\?\\") { Some(r) => r.to_string(), None => canon };
    let b = plain.as_bytes();
    if !(b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') { return Err("ドライブ上のファイル以外（UNC・デバイス）は開きません".into()); }
    // ALLOWLIST (a denylist of program types always misses one): plain text / source / data / document / image files only
    let ext = full.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    const OK: [&str; 41] = ["txt", "md", "log", "rs", "toml", "json", "jsonl", "yaml", "yml", "xml", "csv", "tsv", "ini", "cfg", "conf", "diff", "patch", "lock",
        "ts", "tsx", "jsx", "css", "scss", "c", "h", "cpp", "hpp", "cs", "go", "java", "kt", "dart", "sql", "vue", "svelte",
        "png", "jpg", "jpeg", "gif", "webp", "pdf"];
    if !OK.contains(&ext.as_str()) { return Err(format!("この種類のファイルは開きません: .{ext}（テキスト・ソース・画像・PDF のみ）")); }
    Ok(plain)
}
/// HACHIWARE_NO_OPEN=1 (E2E only): report instead of launching anything
/// prod44: the folder to open for a session's working directory, or the quiet notice to show
fn workdir_target(cwd: &str) -> Result<std::path::PathBuf, String> {
    if cwd.is_empty() { return Err("作業フォルダがありません".into()); }
    let p = std::path::PathBuf::from(cwd); if p.is_dir() { Ok(p) } else { Err(format!("フォルダが見つかりません: {}", hachiware::mask::mask(cwd))) }
}
fn open_target(t: &str, cwd: &str) -> Result<(), String> {
    let r = resolve_target(t, cwd)?;
    if std::env::var_os("HACHIWARE_NO_OPEN").is_some() { println!("opened {r}"); return Ok(()); }
    let w: Vec<u16> = r.encode_utf16().chain(Some(0)).collect();
    let h = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(w.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if h.0 as isize > 32 { Ok(()) } else { Err(format!("開けませんでした: {r}")) }
}
unsafe fn set_clipboard(h: HWND, s: &str) {
    if OpenClipboard(Some(h)).is_err() { return; }
    let _ = EmptyClipboard();
    let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    if let Ok(hm) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
        let p = GlobalLock(hm) as *mut u16;
        if !p.is_null() { std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len()); let _ = GlobalUnlock(hm); let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hm.0))); }
    }
    let _ = CloseClipboard();
}
/// 3.4: typing in the archive screen edits the search words (list re-queried each time); Enter opens the highlighted record.
unsafe fn arch_char(app: &mut App, h: HWND, c: char) {
    let Some(a) = app.m.arch.as_mut() else { return };
    if c == '\r' { if a.sel.is_none() && a.cur < a.items.len() { a.sel = Some(a.cur); } return; }
    if a.sel.is_some() { return; }
    if c == '\u{16}' { if let Some(t) = clipboard_text(h) { a.q.push_str(&t.replace(['\r', '\n'], " ")); a.request(); } }
    else if c == '\u{8}' { a.q.pop(); a.request(); }
    else if c >= ' ' { a.q.push(c); a.request(); }
}
/// prod68: the settings screen's choice rows open a list (like the font picker) instead of cycling. (title, [(label, id)], current id)
fn opt_list(m: &Model, row: usize, th_name: &str) -> (&'static str, Vec<(String, String)>, String) {
    let c = &m.cfg;
    match row {
        0 => ("テーマ", THEME_NAMES.iter().map(|k| (theme(k).name.to_string(), k.to_string())).collect(), THEME_NAMES.iter().find(|k| theme(k).name == th_name).unwrap_or(&"dot").to_string()),
        1 => ("権限モード", PERM_PICKS.iter().map(|v| (perm_label(v).to_string(), v.to_string())).collect(), c["default_permission_mode"].as_str().unwrap_or("default").to_string()),
        2 => ("アニメーション", [Scene::Normal, Scene::Focus, Scene::Eco].iter().map(|s| (scene_label(*s).to_string(), s.name().to_string())).collect(), m.scene.name().to_string()),
        5 => ("要約・タイトルを作るAI", vec![("Claude".into(), "claude".into()), ("ローカルLLM".into(), "local".into())], if c["summary_source"].as_str() == Some("local") { "local" } else { "claude" }.to_string()),
        9 => ("画面全体のズーム", ZOOM_STEPS.iter().map(|z| (format!("{z}%"), z.to_string())).collect(), m.ui_zoom.to_string()), // prod71: the same ladder Ctrl+wheel walks; nothing else on this screen changes
        10 => ("音声入力のモデル", [hachiware::voice::Kind::Light, hachiware::voice::Kind::High].iter().map(|k| (k.label().to_string(), k.id().to_string())).collect(), voice_kind(c).id().to_string()), // prod80: 軽量 / 高精度, the same list picker as every other choice row
        11 => ("リモートサーバーを自動起動する", vec![("オフ".into(), "false".into()), ("オン".into(), "true".into())], (c["remote"]["autostart"] == true).to_string()), // prod115
        12 => ("子ワーカー（クリックでオン・オフ）", workers::ALL.iter().map(|a| (format!("{}　{}", workers::label(*a), detect_lamp(c, *a)), a.name().to_string())).collect(), String::new()), // prod138: on/off is drawn per row (draw_optpick), `cur` is unused
        18 => ("既定のテンプレート", std::iter::once(("先頭のテンプレート（指定しない）".to_string(), String::new())).chain(c["templates"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str()).map(|n| (n.to_string(), n.to_string()))).collect(), c["default_template"].as_str().unwrap_or("").to_string()),
        19 => ("既定のモデル", std::iter::once(("指定なし（Claude Code の既定）".to_string(), String::new())).chain(MODEL_PICKS.iter().map(|k| (k.to_string(), k.to_string()))).collect(), c["default_model"].as_str().unwrap_or("").to_string()),
        20 => ("既定のエフォート", std::iter::once(("指定なし（Claude Code の既定）".to_string(), String::new())).chain(EFFORT_PICKS.iter().map(|k| (k.to_string(), k.to_string()))).collect(), c["default_effort"].as_str().unwrap_or("").to_string()),
        22 => ("スマホ連携（リモートサーバー）", vec![("オフ".into(), "false".into()), ("オン".into(), "true".into())], (c["remote"]["enabled"] == true).to_string()),
        13..=15 => { let a = WORKER_CLIS[row - 13]; let cur = workers::model_for(c, a);
            let mut v: Vec<(String, String)> = vec![("そのCLIの設定に従う（既定）".into(), String::new())];
            let found: Vec<String> = c["_detect"]["agents"][a.name()]["models"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
            if !cur.is_empty() && !found.contains(&cur) { v.push((format!("{cur}（設定済み）"), cur.clone())); }
            v.extend(found.into_iter().map(|x| (x.clone(), x)));
            (match a { Agent::OpenCode => "OpenCode のモデル", Agent::Codex => "Codex のモデル", _ => "Antigravity のモデル" }, v, cur) }
        29 => ("ウィンドウの縁のアクセントカラー", vec![("オフ".into(), "false".into()), ("オン".into(), "true".into())], border_setting(c).to_string()), // prod142
        _ => ("Board: 右のチャット画面を外側クリックで閉じる", vec![("オフ".into(), "false".into()), ("オン".into(), "true".into())], c["board_outside_close"].as_bool().unwrap_or(true).to_string()),
    }
}
/// prod142: "accent_border" (default on)
fn border_setting(c: &Value) -> bool { c["accent_border"].as_bool().unwrap_or(true) }
/// prod142: HKCU AccentColor is 0xAABBGGRR; a COLORREF is 0x00BBGGRR
fn accent_colorref(abgr: u32) -> u32 { abgr & 0x00ff_ffff }
/// prod142: AccentColor as 0xRRGGBB, the form `rgb` takes
fn accent_rgb(abgr: u32) -> u32 { let c = accent_colorref(abgr); (c & 0xff) << 16 | (c & 0xff00) | c >> 16 }
unsafe fn read_accent() -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\DWM"), w!("AccentColor"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut n)).is_ok().then_some(v)
}
/// prod142: the Windows accent colour on the window's edge while it is active. The line is drawn by us inside the
/// client (`Frame::edge`): our client covers the whole window and DWM's own border was not visible on screen. The
/// DWM attribute is still set so that any edge pixel the system does draw has the same colour. Failures are silent.
unsafe fn apply_border(app: &mut App, h: HWND, active: bool) {
    let accent = if active && app.border_on { read_accent() } else { None };
    let edge = accent.map(accent_rgb);
    if edge != app.edge { app.edge = edge; app.m.dirty = true; }
    let color = accent.map_or(DWMWA_COLOR_DEFAULT, accent_colorref);
    let r = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &color as *const u32 as *const c_void, 4);
    // tests only: DWM cannot read this attribute back, so the applied value is printed for evidence
    if std::env::var_os("HACHIWARE_BORDER_LOG").is_some() { eprintln!("border active={} on={} color={color:#010x} ok={}", active as u8, app.border_on as u8, r.is_ok() as u8); }
}
/// prod142: re-apply when the setting changed (an empty cfg, as right after "reset", keeps the last value)
unsafe fn sync_border(app: &mut App, h: HWND) {
    if !app.m.cfg.is_object() { return; }
    let on = border_setting(&app.m.cfg);
    if on != app.border_on { app.border_on = on; apply_border(app, h, GetForegroundWindow() == h); }
}
/// prod68: apply the chosen option of `row` (saved at once, as the cycling rows were)
unsafe fn apply_opt(app: &mut App, h: HWND, row: usize, id: &str) {
    match row {
        0 => { if let Some(i) = THEME_NAMES.iter().position(|k| *k == id) { app.theme_idx = i; app.theme = theme(id); req_bg(json!({"cmd":"config_set","theme":id})); if !h.0.is_null() { let _ = InvalidateRect(Some(h), None, false); } } }
        1 => { req_bg(json!({"cmd":"config_set","default_permission_mode":id,"ui_token":ui_token()})); req_bg_reply(json!({"cmd":"config_get"})); }
        2 => { app.m.scene = Scene::parse(id); req_bg(json!({"cmd":"config_set","scene":app.m.scene.name()})); }
        5 => { if id != "local" { if let Some(st) = app.m.set.as_mut() { if st.edit == Some(3) { st.edit = None; } } } req_bg(json!({"cmd":"config_set","summary_source":id})); req_bg_reply(json!({"cmd":"config_get"})); } // prod70: the URL row leaves with the local source
        // prod71: whole-UI zoom. Applies right away (redraw now, the next frame scales) and saves the chosen step.
        9 => { app.m.ui_zoom = id.parse().unwrap_or(100); req_bg(json!({"cmd":"config_set","ui_zoom":app.m.ui_zoom})); if !h.0.is_null() { let _ = InvalidateRect(Some(h), None, false); } }
        10 => { req_bg(json!({"cmd":"config_set","voice_model":id})); req_bg_reply(json!({"cmd":"config_get"})); } // prod80: the next recording uses it; a model that is not on disk is asked for at the mic button
        11 => { req_bg(json!({"cmd":"remote_autostart","enabled":id == "true"})); req_bg_reply(json!({"cmd":"config_get"})); } // prod115: the host registers / removes the Windows logon entry
        18 => { req_bg(json!({"cmd":"config_set","default_template":id})); req_bg_reply(json!({"cmd":"config_get"})); } // prod139: "" = the first template
        19 => { req_bg(json!({"cmd":"config_set","default_model":id})); req_bg_reply(json!({"cmd":"config_get"})); }
        20 => { req_bg(json!({"cmd":"config_set","default_effort":id})); req_bg_reply(json!({"cmd":"config_get"})); }
        22 => { req_bg(json!({"cmd":"remote_set","enabled":id == "true"})); req_bg_reply(json!({"cmd":"config_get"})); } // prod139: switches the server now (the logon autostart is row 11)
        13..=15 => { req_bg(json!({"cmd":"config_set","worker_model":{"agent":WORKER_CLIS[row - 13].name(),"model":id}})); req_bg_reply(json!({"cmd":"config_get"})); } // prod138: "" = back to the CLI's own model
        29 => { app.m.cfg["accent_border"] = json!(id == "true"); sync_border(app, h); req_bg(json!({"cmd":"config_set","accent_border":id == "true"})); req_bg_reply(json!({"cmd":"config_get"})); } // prod142: the edge changes at once
        _ => { req_bg(json!({"cmd":"config_set","board_outside_close":id == "true"})); req_bg_reply(json!({"cmd":"config_get"})); }
    }
}
/// prod27: Windows' standard folder picker. HACHIWARE_PICK_FOLDER (tests only) answers instead of opening the dialog.
unsafe fn choose_folder(owner: HWND) -> Option<String> {
    if let Ok(v) = std::env::var("HACHIWARE_PICK_FOLDER") { return Some(v).filter(|v| !v.is_empty()); }
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_PICKFOLDERS, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};
    let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    dlg.SetOptions(dlg.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
    dlg.Show(Some(owner)).ok()?; // cancel = Err -> None
    let name = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok(); CoTaskMemFree(Some(name.0 as *const _)); path
}
/// prod20 #4: a click on a settings row. Cycling rows save at once (the user just changed them); text rows open an editor and save on Enter.
unsafe fn settings_row(app: &mut App, _h: HWND, i: usize) { // prod71: no row needs the window handle now (the zoom row saves through apply_opt)
    app.m.fontpick = None; app.m.optpick = None; app.m.keypick = None; app.m.key_rec = false; app.m.tpl = None; app.m.pairp = None; // prod69 / prod95: picking another row swaps the list beside the panel
    match i {
        6 | 7 => { if app.m.fonts.is_empty() { app.m.fonts = list_fonts(&app.g.dw); } app.m.fontpick = Some((i == 7, 0)); app.m.dirty = true; }
        0 | 1 | 2 | 5 | 8 | 9 | 10 | 11 | 18 | 19 | 20 | 22 | 29 => { app.m.optpick = Some(i); }
        17 => do_act(app, _h, Act::KeyOpen), // prod139: the keybinding list has its own row now (the keyboard icon in the header stays too)
        21 => { let def = tpl_default_name(&app.m.cfg); let sel = app.m.cfg["templates"].as_array().and_then(|a| a.iter().position(|t| t["name"] == def.as_str())).unwrap_or(0); app.m.tpl = Some(TplUi { sel, top: 0, arm: false }); if let Some(st) = app.m.set.as_mut() { st.edit = None; } }
        23 => { app.m.pairp = Some(PairUi::default()); if app.m.cfg["_remote"]["running"] == true { req_bg_reply(json!({"cmd":"remote_pair"})); } }
        24 | 25 | 26 | 27 | 28 => { let c = &app.m.cfg; let cur = match i { 24 => jstr_or(&c["title_llm"]["model"]), 25 => jstr_or(&c["summary_claude_cmd"]), 26 => jstr_or(&c["usage_anchor_5h"]), 27 => jstr_or(&c["usage_anchor_week"]), _ => c["remote"]["port"].as_u64().unwrap_or(hachiware::remote::DEFAULT_PORT as u64).to_string() }; app.m.set = Some(SetUi { edit: Some(i), buf: cur }); } // prod68: a list, not a cycle (prod71 adds the zoom row)
        12 => { app.m.optpick = Some(i); app.m.opt_top = 0; req_bg(json!({"cmd":"workers_detect"})); req_bg_reply(json!({"cmd":"config_get"})); } // prod138: a fresh look runs behind; the lamps update on the next read
        13..=15 => { app.m.optpick = Some(i); app.m.opt_top = 0; }
        16 => { let cur = workers::policy(&app.m.cfg); app.m.set = Some(SetUi { edit: Some(i), buf: cur }); }
        3 | 4 => { let cur = if i == 3 { jstr(&app.m.cfg["title_llm"]["url"]) } else { jstr(&app.m.cfg["default_cwd"]) }; app.m.set = Some(SetUi { edit: Some(i), buf: cur }); }
        _ => {}
    }
    app.m.dirty = true;
}
/// prod139: list rows the template editor shows (the rest scrolls); the fields below it keep their room
fn tpl_list_rows(ph: f32) -> usize { (((ph - 46.0 - 8.0 * 28.0 - 62.0) / 26.0).floor().max(2.0) as usize).min(6) }
fn ed_tip(m: &Model, i: usize) -> Option<String> {
    Some(match i {
        110..=113 => format!("エージェント: {}", workers::label(workers::ALL[i - 110])),
        120..=124 => format!("権限: {}", TPL_PERMS[i - 120].0),
        130 => "司令塔として使う（Claude のみ）".into(),
        140 => "テンプレートを追加".into(), 141 => "選んだテンプレートを複製（組み込みも複製して編集できる）".into(),
        142 => if m.tpl.as_ref().is_some_and(|t| t.arm) { "もう一度押すと削除".into() } else { "選んだテンプレートを削除".into() },
        150 => "QR を作り直す（120 秒で期限切れ・1回だけ使える）".into(),
        160..=199 => "この機器のペアリングを取り消す".into(),
        200..=299 => "このテンプレートを既定にする".into(),
        _ => return None,
    })
}
/// the selected template when it is editable (stored in config.json): (its current name, the template as stored)
fn tpl_selected(m: &Model) -> Option<(String, Value)> {
    let sel = m.tpl.as_ref()?.sel; let (t, ed) = tpl_list(&m.cfg).get(sel)?.clone(); if !ed { return None; }
    Some((t["name"].as_str().unwrap_or("").to_string(), t))
}
fn tpl_send(app: &mut App, orig: &str, t: Value) { req_bg(json!({"cmd":"launch_tpl_save","template":t,"orig":orig,"ui_token":ui_token()})); req_bg_reply(json!({"cmd":"config_get"})); app.m.dirty = true; }
/// Enter in a text field of the template editor (ids 100 name / 101 command / 102 args / 103 cwd / 104 advisor)
fn tpl_text_commit(app: &mut App, id: usize, v: &str) {
    let Some((orig, mut t)) = tpl_selected(&app.m) else { return };
    match id {
        100 => { if v.is_empty() { notify("テンプレート名は空にできません".into()); return; } t["name"] = v.into(); }
        101 => { t["command"] = v.into(); }
        102 => match workers::args_split(v) { Ok(a) => t["args"] = json!(a), Err(e) => { notify(format!("引数を読めません: {e}")); return; } },
        103 => { if v.is_empty() { if let Some(o) = t.as_object_mut() { o.remove("cwd"); } } else { t["cwd"] = v.into(); } }
        _ => { if v.is_empty() { if let Some(o) = t.as_object_mut() { o.remove("advisor"); } } else { t["advisor"] = v.into(); } }
    }
    tpl_send(app, &orig, t);
}
/// a click inside the template editor / pairing panel (numbers: see ed_tip and draw_tpl / draw_pair)
unsafe fn ed_act(app: &mut App, i: usize) {
    let c = app.m.cfg.clone(); let list = tpl_list(&c); let stored = tpl_stored(&c);
    if i != 142 { if let Some(t) = app.m.tpl.as_mut() { t.arm = false; } }
    match i {
        0..=99 => { if let Some(t) = app.m.tpl.as_mut() { t.sel = i.min(list.len().saturating_sub(1)); } if let Some(st) = app.m.set.as_mut() { st.edit = None; } }
        200..=299 => { if let Some((t, true)) = list.get(i - 200) { if let Some(n) = t["name"].as_str() { req_bg(json!({"cmd":"config_set","default_template":n})); req_bg_reply(json!({"cmd":"config_get"})); } } }
        140 => { let names: Vec<&str> = c["templates"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str()).collect();
            let name = (1..).map(|n| if n == 1 { "新しいテンプレート".to_string() } else { format!("新しいテンプレート {n}") }).find(|n| !names.contains(&n.as_str())).unwrap_or_default();
            req_bg(json!({"cmd":"launch_tpl_save","template":{"name":name,"command":"claude","args":["--model","sonnet"]},"ui_token":ui_token()})); req_bg_reply(json!({"cmd":"config_get"}));
            if let Some(t) = app.m.tpl.as_mut() { t.sel = stored; } }
        141 => { if let Some((t, _)) = app.m.tpl.as_ref().and_then(|u| list.get(u.sel)) { req_bg(json!({"cmd":"launch_tpl_dup","name":t["name"]})); req_bg_reply(json!({"cmd":"config_get"})); if let Some(u) = app.m.tpl.as_mut() { u.sel = stored; } } }
        142 => { let Some(u) = app.m.tpl.as_mut() else { return };
            if !u.arm { u.arm = true; } else { u.arm = false;
                if let Some((t, true)) = list.get(u.sel) { req_bg(json!({"cmd":"launch_tpl_del","name":t["name"]})); req_bg_reply(json!({"cmd":"config_get"})); u.sel = u.sel.saturating_sub(1); } } }
        100..=104 => { if let Some((_, t)) = tpl_selected(&app.m) {
            let cur = match i { 100 => jstr_or(&t["name"]), 101 => t["command"].as_str().unwrap_or("claude").to_string(), 102 => workers::args_join(&tpl_args(&t)), 103 => jstr_or(&t["cwd"]), _ => jstr_or(&t["advisor"]) };
            app.m.set = Some(SetUi { edit: Some(i), buf: cur }); } }
        110..=113 => { if let Some((orig, mut t)) = tpl_selected(&app.m) { let a = workers::ALL[i - 110]; if a == Agent::Claude { if let Some(o) = t.as_object_mut() { o.remove("agent"); } } else { t["agent"] = a.name().into(); } tpl_send(app, &orig, t); } }
        120..=124 => { if let Some((orig, mut t)) = tpl_selected(&app.m) { let v = TPL_PERMS[i - 120].1; if v.is_empty() { if let Some(o) = t.as_object_mut() { o.remove("permission_mode"); } } else { t["permission_mode"] = v.into(); } tpl_send(app, &orig, t); } }
        130 => { if let Some((orig, mut t)) = tpl_selected(&app.m) { if t["orchestrate"] == true { if let Some(o) = t.as_object_mut() { o.remove("orchestrate"); } } else { t["orchestrate"] = true.into(); } tpl_send(app, &orig, t); } }
        150 => { if c["_remote"]["running"] == true { if let Some(p) = app.m.pairp.as_mut() { *p = PairUi::default(); } req_bg_reply(json!({"cmd":"remote_pair"})); } }
        160..=199 => { if let Some(d) = c["_remote"]["devices"].as_array().and_then(|d| d.get(i - 160)) { req_bg(json!({"cmd":"remote_revoke","id":d["id"]})); req_bg_reply(json!({"cmd":"config_get"})); } }
        _ => {}
    }
    app.m.dirty = true;
}
/// prod20: typing while the settings screen is open (WM_CHAR). Esc = cancel the edit / close, Enter = save the edited text row.
unsafe fn settings_char(app: &mut App, h: HWND, c: char) {
    let Some(st) = app.m.set.as_mut() else { return };
    match (st.edit, c) {
        (_, '\u{1b}') => { if st.edit.is_some() { st.edit = None } else { app.m.set = None } }
        (Some(i), '\r') => { let v = st.buf.trim().to_string(); st.edit = None;
            if (100..110).contains(&i) { tpl_text_commit(app, i, &v); return; } // prod139: a field of the template editor
            if i == 28 { match v.parse::<u64>() { Ok(p) if (1024..=65535).contains(&p) => req_bg(json!({"cmd":"remote_set","port":p})), _ => notify("ポートは 1024〜65535 の数字で入力してください".into()) } } else // prod139
            if let Some(k) = match i { 24 => Some("title_llm_model"), 25 => Some("summary_claude_cmd"), 26 => Some("usage_anchor_5h"), 27 => Some("usage_anchor_week"), _ => None } { req_bg(json!({"cmd":"config_set", (k): v})); } else // prod139: "" puts the key back to its built-in default; the host checks the form
            if i == 16 { req_bg(json!({"cmd":"config_set","worker_policy":v})); } else // prod138: an empty text is valid (= neutral routing)
            if i == 3 { req_bg(json!({"cmd":"config_set","title_llm_url":v})); } else if !v.is_empty() { req_bg(json!({"cmd":"config_set","default_cwd":v})); }
            req_bg_reply(json!({"cmd":"config_get"})); }
        (Some(_), '\u{8}') => { st.buf.pop(); }
        (Some(_), '\u{16}') => { if let Some(t) = clipboard_text(h) { st.buf.push_str(&t.replace(['\r', '\n'], " ")); } }
        (Some(_), c) if c >= ' ' => st.buf.push(c),
        _ => {}
    }
}
unsafe fn do_act(app: &mut App, hwnd: HWND, a: Act) {
    term_sel_clear(&mut app.m); // prod143: any button / session switch / focus change ends the terminal selection
    match a {
        Act::Select(id) => { app.m.cur = Some(id); app.m.focus = Focus::Chat; mark_seen(&mut app.m, id); }
        Act::JumpUnread => if let Some(id) = latest_unread(&app.m) { app.m.cur = Some(id); app.m.focus = Focus::Chat; if app.m.board { app.m.board_drawer = true; } mark_seen(&mut app.m, id); },
        // prod59: Board. The mode and the drawer are screen state only (nothing is saved); the picked session stays selected when the drawer closes.
        Act::BoardToggle => { app.m.board = !app.m.board; app.m.board_drawer = false; app.m.card_menu = None; app.m.dirty = true; }
        Act::BoardPick(id) => { app.m.cur = Some(id); app.m.board_drawer = true; app.m.focus = Focus::Chat; mark_seen(&mut app.m, id); app.m.dirty = true; }
        Act::BoardClose => { app.m.board_drawer = false; app.m.dirty = true; }
        Act::BoardPin => { app.m.board_pin = !app.m.board_pin; app.m.dirty = true; } // prod73: view state only, not saved
        Act::BoardDone(id) => { if app.m.cur == Some(id) { app.m.board_drawer = false; } app.m.dirty = true; req_bg(json!({"cmd":"_board_done","sid":id})); }
        // new session: default folder + default template (3.7 / 3.23). The reply arrives as a "select" event.
        Act::New => req_bg_reply(json!({"cmd":"new"})),
        Act::NewOrch => req_bg_reply(json!({"cmd":"new","agent":"orchestrator"})), // prod120
        Act::AgentMenu => { if !app.m.agent_menu { app.m.np = NewPick { perm: app.m.cfg["default_permission_mode"].as_str().and_then(|m| PERM_PICKS.iter().position(|p| *p == m)).unwrap_or(0), mk: new_model_idx(&app.m.cfg).first().copied().unwrap_or(0), ..Default::default() }; } app.m.agent_menu = !app.m.agent_menu; app.m.card_menu = None; app.m.menu = None; app.m.set = None; app.m.panel = false; app.m.dirty = true; if app.m.agent_menu { if workers::is_enabled(&app.m.cfg, Agent::Antigravity) && agy_ids(&app.m.cfg).is_empty() { req_bg(json!({"cmd":"workers_detect"})); } req_bg_reply(json!({"cmd":"config_get"})); } } // prod141: the agy list is found behind, after the first read
        // prod127: model / permission / 司令塔 / 慎重 are separate picks; the popup stays open while they are chosen and 作成 sends them all at once
        Act::NewMk(i) => { app.m.np.mk = i; if !app.m.np.claude() { app.m.np.orch = false; app.m.np.eff = 0; } if app.m.np.agy() { req_bg_reply(json!({"cmd":"config_get"})); } app.m.dirty = true; }
        Act::NewPerm(i) => { app.m.np.perm = i; app.m.dirty = true; }
        Act::NewAgy(id) => { if app.m.np.agy() { app.m.np.agm = id; } app.m.dirty = true; }
        Act::NewOrchTog => { if app.m.np.claude() { app.m.np.orch = !app.m.np.orch; } app.m.dirty = true; }
        Act::NewEff(i) => { if app.m.np.claude() { app.m.np.eff = i.min(EFFORT_PICKS.len()); } app.m.dirty = true; }
        Act::NewGo => { app.m.agent_menu = false; app.m.dirty = true; req_bg_reply(app.m.np.request(&ui_token())) }
        // prod39: the box in the session list header expands / collapses the archive list INSIDE the pane; the full
        // screen (search + detail) is opened by the magnifier on that section's header (ArchSearch).
        Act::ArchOpen => { app.m.arch_open = true; req_bg(json!({"cmd":"archive","q":"","limit":0,"gen":0})); app.m.dirty = true; }
        Act::ArchShut => { app.m.arch_open = false; app.m.dirty = true; }
        Act::ArchSearch => { let mut a = Arch::default(); a.request(); app.m.arch = Some(a); app.m.dirty = true; }
        Act::ArchSidePick(i) => { let items = app.m.arch_items.clone(); if i < items.len() { app.m.arch = Some(Arch { items, cur: i, sel: Some(i), ..Default::default() }); } app.m.dirty = true; } // the record's detail (the same screen the list uses)
        Act::ArchClose => { app.m.arch = None; app.m.dirty = true; }
        Act::ArchPick(i) => { if let Some(a) = app.m.arch.as_mut() { if i < a.items.len() { a.cur = i; a.sel = Some(i); a.dscroll = 0.0; } } app.m.dirty = true; }
        Act::ArchBack => { if let Some(a) = app.m.arch.as_mut() { a.sel = None; a.dscroll = 0.0; } app.m.dirty = true; }
        Act::ArchNew(cwd) => { app.m.arch = None; app.m.dirty = true; req_bg_reply(json!({"cmd":"new","cwd":cwd})); }
        Act::Scene => { app.m.scene = app.m.scene.next(); req_bg(json!({"cmd":"config_set","scene":app.m.scene.name()})); } // 通常 -> 集中 -> 省電; written to the host config only now, by the user's own switch
        Act::Ed(i) => ed_act(app, i),
        Act::SetOpen => { app.m.set = Some(SetUi::default()); app.m.set_top = 0; app.m.tpl = None; app.m.pairp = None; app.m.menu = None; app.m.panel = false; app.m.keypick = None; app.m.key_rec = false; app.m.dirty = true; req_bg_reply(json!({"cmd":"config_get"})); } // prod20 #4: re-read the host's config (async)
        Act::SetClose => { app.m.set = None; app.m.tpl = None; app.m.pairp = None; app.m.fontpick = None; app.m.optpick = None; app.m.keypick = None; app.m.key_rec = false; app.m.dirty = true; }
        Act::SetRow(i) => settings_row(app, hwnd, i),
        // prod95: keybindings. Opening the list never changes a key; a row arms recording (prod96 rows are view-only);
        // 既定に戻す clears the whole saved map, so every action falls back to its default.
        Act::KeyOpen => { app.m.fontpick = None; app.m.optpick = None; app.m.tpl = None; app.m.pairp = None; app.m.keypick = Some(0); app.m.key_rec = false; app.m.key_top = 0; if let Some(st) = app.m.set.as_mut() { st.edit = None; } app.m.dirty = true; }
        Act::KeyRow(i) => { if i < keys::SPECS.len() { app.m.keypick = Some(i); app.m.key_rec = keys::SPECS[i].phase == keys::Phase::Chat; app.m.dirty = true; } }
        Act::KeyResetAll => { let mut map = serde_json::Map::new(); keys::reset_all(&mut map); app.m.cfg["keybinds"] = Value::Object(map.clone());
            req_bg(json!({"cmd":"config_set","keybinds":map})); req_bg_reply(json!({"cmd":"config_get"})); app.m.key_rec = false; app.m.dirty = true; }
        Act::KeyClose => { app.m.keypick = None; app.m.key_rec = false; app.m.dirty = true; }
        Act::EffortMenu(sid) => { app.m.menu = if app.m.menu == Some(sid) && app.m.menu_eff { None } else { Some(sid) }; app.m.menu_perm = false; app.m.menu_eff = true; app.m.set = None; app.m.panel = false; app.m.dirty = true; }
        Act::ModelMenu(sid) => { app.m.menu = if app.m.menu == Some(sid) && !app.m.menu_perm && !app.m.menu_eff { None } else { Some(sid) }; app.m.menu_perm = false; app.m.menu_eff = false; app.m.set = None; app.m.panel = false; app.m.dirty = true; }
        Act::MenuClose => { app.m.menu = None; app.m.card_menu = None; app.m.agent_menu = false; app.m.dirty = true; }
        Act::CardMenu(id) => { app.m.card_menu = if app.m.card_menu == Some(id) { None } else { Some(id) }; app.m.menu = None; app.m.set = None; app.m.panel = false; app.m.dirty = true; } // prod45
        Act::FontClose => { app.m.fontpick = None; app.m.optpick = None; app.m.tpl = None; app.m.pairp = None; if let Some(st) = app.m.set.as_mut() { if st.edit.is_some_and(|e| e >= 100) { st.edit = None; } } app.m.dirty = true; }
        Act::PickFont(i) if app.m.optpick == Some(12) => { // prod138: toggle one worker; the list stays open. Never zero defined workers.
            if let Some(a) = workers::ALL.get(i) { let mut on = workers::enabled(&app.m.cfg); if on.contains(a) { on.retain(|x| x != a); } else { on.push(*a); }
                if on.is_empty() { notify("子ワーカーは1つ以上必要です".into()); } else { req_bg(json!({"cmd":"config_set","workers_enabled":on.iter().map(|x| x.name()).collect::<Vec<_>>()})); req_bg_reply(json!({"cmd":"config_get"})); } }
            app.m.dirty = true; }
        Act::PickFont(i) if app.m.optpick.is_some() => { let row = app.m.optpick.take().unwrap_or(0); let (_, opts, _) = opt_list(&app.m, row, app.theme.name); if let Some((_, id)) = opts.get(i) { apply_opt(app, hwnd, row, id); } app.m.dirty = true; } // prod68
        Act::PickFont(i) => if let Some((mono, _)) = app.m.fontpick { // prod32: save the choice, apply it now (new text formats -> new cell size; the panes re-measure next frame)
            let name = if i == 0 { String::new() } else { app.m.fonts.get(i - 1).cloned().unwrap_or_default() }; let key = if mono { "mono_font" } else { "ui_font" };
            req_bg(json!({"cmd":"config_set", (key): name.clone()})); app.m.cfg[key] = json!(name); app.g = G::with(&app.m.cfg); app.rt = None; app.m.fontpick = None; app.m.dirty = true; }
        Act::PickModel(sid, v) => { if let Some(s) = app.m.sessions.get_mut(&sid) { s.model = v.into(); } req_bg(json!({"cmd":"session_set","sid":sid,"model":v})); app.m.dirty = true; }
        Act::PickEffort(sid, v) => { if let Some(s) = app.m.sessions.get_mut(&sid) { s.effort = v.into(); } req_bg(json!({"cmd":"session_set","sid":sid,"effort":v})); app.m.dirty = true; }
        Act::Usage | Act::UsageBar(_) | Act::Divider => {} // prod21: the usage block is read-only; its details live in the hover tooltip
        Act::PickPerm(sid, v) => { if let Some(s) = app.m.sessions.get_mut(&sid) { s.perm_mode = v.into(); } req_bg(json!({"cmd":"session_set","sid":sid,"perm_mode":v,"ui_token":ui_token()})); app.m.dirty = true; }
        Act::BandPerm(sid) => { app.m.menu = if app.m.menu == Some(sid) && app.m.menu_perm { None } else { Some(sid) }; app.m.menu_perm = true; app.m.menu_eff = false; app.m.set = None; app.m.panel = false; app.m.dirty = true; } // prod33: its own menu (permission mode only)
        Act::BandCwd(sid) => { if let Some(d) = choose_folder(hwnd) { if let Some(s) = app.m.sessions.get_mut(&sid) { s.cwd = d.clone(); } req_bg(json!({"cmd":"session_set","sid":sid,"cwd":d})); app.m.dirty = true; } }
        Act::Nop | Act::BandBranch(_) => {} // the branch stays display-only (hover text)
        Act::Panel(sid) => { if app.m.panel && app.m.cur == Some(sid) { app.m.panel = false; } else { app.m.cur = Some(sid); app.m.panel = true; } }
        Act::Mascot => { // a decision waiting somewhere: jump there; otherwise the cat opens the same status panel the gauge opens
            let ask = app.m.sessions.values().find(|s| anim::kind_of(&s.state, s.pending, &s.last_note) == Kind::Approval && Some(s.id) != app.m.cur).map(|s| s.id);
            if let Some(id) = ask { app.m.cur = Some(id); app.m.focus = Focus::Chat; mark_seen(&mut app.m, id); } else if let Some(c) = app.m.cur { if app.m.panel { app.m.panel = false; } else { app.m.panel = true; let _ = c; } } }
        Act::Jump(i) => rail_goto(app, i),
        Act::Fork(id) => { app.m.card_menu = None; app.m.dirty = true; req_bg_reply(json!({"cmd":"fork","sid":id})); } // prod55: the reply selects the new card
        Act::Kill(id) => { app.m.card_menu = None; app.m.dirty = true; req_bg(json!({"cmd":"kill","sid":id})); }
        Act::Archive(id) => { app.m.card_menu = None; app.m.dirty = true; if app.m.sessions.get(&id).map_or(true, |s| s.state == "done") { req_bg(json!({"cmd":"drop","sid":id})); } else { req_bg(json!({"cmd":"kill","sid":id,"then_drop":true})); } req_bg(json!({"cmd":"archive","q":"","limit":0,"gen":0})); } // prod78: done = drop now; live = end, the host drops it once archived
        Act::Drop(id) => { app.m.card_menu = None; app.m.dirty = true; req_bg(json!({"cmd":"drop","sid":id})); req_bg(json!({"cmd":"archive","q":"","limit":0,"gen":0})); } // prod39: the dropped session joins the archive - refresh the pane's list with every record
        Act::Resume(id) => { app.m.cur = Some(id); app.m.focus = Focus::Chat; req_bg(json!({"cmd":"resume","sid":id})); }
        Act::Unqueue(id, idx) => req_bg(json!({"cmd":"unqueue","sid":id,"idx":idx})),
        Act::Open(t, cwd) => if let Err(e) = open_target(&t, &cwd) { app.m.notice = hachiware::mask::mask(&e); },
        Act::BlockPrev(t) => if let Some(x) = app.m.terms.get_mut(&t) { block_step(x, -1); app.m.focus = Focus::Term(t); },
        Act::BlockNext(t) => if let Some(x) = app.m.terms.get_mut(&t) { block_step(x, 1); app.m.focus = Focus::Term(t); },
        Act::BlockLive(t) => if let Some(x) = app.m.terms.get_mut(&t) { x.view = None; },
        Act::BlockCopy(t) => if let Some(b) = app.m.terms.get(&t).and_then(|x| x.view.and_then(|i| x.blocks.get(i))) { set_clipboard(hwnd, &format!("{}\n{}", b.cmd, b.output)); },
        Act::MdCopy(sid, key, i) => if let Some(t) = app.m.sessions.get(&sid).and_then(|s| fence_text(s, key, i)) { set_clipboard(hwnd, &t); app.m.md_copy = Some((sid, key, i)); app.m.dirty = true; }, // prod116: the code alone, never the ``` or the language
        Act::OpenTerm => if let Some(sid) = app.m.cur { req_bg(json!({"cmd":"term_open","sid":sid,"cols":80,"rows":24})); },
        Act::Tool(sid, i) => if let Some(Blk::Tool { open, .. }) = app.m.sessions.get_mut(&sid).and_then(|s| s.blocks.get_mut(i)) { *open = !*open; },
        Act::Answer(sid, rid, allow) => req_bg(json!({"cmd":"answer","sid":sid,"request_id":rid,"allow":allow,"input":{}})),
        Act::AnswerAlways(sid, rid) => req_bg(json!({"cmd":"answer","sid":sid,"request_id":rid,"allow":true,"always":true,"input":{}})),
        Act::FocusChat => app.m.focus = Focus::Chat,
        // prod96: the find & replace panel's own buttons (the keyboard reaches the same Buffer methods)
        Act::FindField(i) => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_field(i); },
        Act::FindNext => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_step(1); },
        Act::FindPrev => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_step(-1); },
        Act::FindOne => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_replace_one(); },
        Act::FindAll => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_replace_all(); },
        Act::FindClose => if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.find_close(); },
        Act::Send => send_chat(app),
        Act::Mic => mic_click(app, hwnd),
        Act::NoticeCopy => { set_clipboard(hwnd, &app.m.notice); app.m.copied = app.m.notice.clone(); app.m.dirty = true; }
        Act::NoticeClose => { app.m.notice.clear(); app.m.dirty = true; }
        Act::AskYes => { mic_fetch(app); app.m.dirty = true; }
        Act::AskNo => { mic_declined(&mut app.m); app.m.dirty = true; }
        Act::OpenWorkdir => match workdir_target(app.m.cur.and_then(|c| app.m.sessions.get(&c)).map(|s| s.cwd.as_str()).unwrap_or("")) { // prod44
            Ok(d) => { if std::env::var_os("HACHIWARE_NO_OPEN").is_some() { println!("opened-workdir {}", d.display()); } else { let _ = std::process::Command::new("explorer").arg(&d).creation_flags(0x0800_0000).spawn(); } }
            Err(e) => { app.m.notice = e; app.m.dirty = true; } } // quiet notice in the sidebar foot (same place as other failures)
        Act::OpenLogs => { let d = proto::data_dir().join("logs"); let _ = std::fs::create_dir_all(&d); let _ = std::process::Command::new("explorer").arg(&d).creation_flags(0x0800_0000).spawn(); } // prod43: the transcript folder (created first if it is not there yet)
        Act::FocusTerm(t) => { app.m.focus = Focus::Term(t); if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.ed.hs = None; s.ed.jump = None; s.ed.comp = None; s.ed.comp_open = false; s.ed.pick = None; s.ed.find = None; s.ed.note.clear(); } }, // prod96: overlays belong to the chat box; leave no hidden search behind
        // x on a terminal pane: the pane goes away at once (the host drops it too, see term_close), and the
        // request itself runs on the background worker so no reply can stall the window.
        Act::CloseTerm(t) => { drop_pane(&mut app.m, t); app.sent_sizes.remove(&t); req_bg(json!({"cmd":"term_close","tid":t})); }
        // window buttons: standard OS window commands, not fake rects. min/maximize/restore/close are
        // what ShowWindow does; snap layouts and shadow keep working because the styles are untouched.
        Act::WinMin => if !hwnd.0.is_null() { let _ = ShowWindow(hwnd, SW_MINIMIZE); },
        Act::WinMax => if !hwnd.0.is_null() { let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); },
        Act::WinClose => if !hwnd.0.is_null() { let _ = DestroyWindow(hwnd); }, // same as the OS close button: WM_DESTROY follows
    }
    app.m.dirty = true; let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn send_term(_app: &App, tid: u32, bytes: &[u8]) { req_bg(json!({"cmd":"term_in","tid":tid,"data":b64enc(bytes)})); }
/// 3.18: command templates, typed in the chat box. `/t` lists, `/t name [k=v | words]` fills the box with the expanded text (not sent, so the
/// user can edit it), `/tsave name body` stores one ({{field}}, {{field=default}}, {{now}}), `/tdel name` removes one. Returns true when the line was one of these.
fn slash(m: &mut Model, sid: u32) -> bool {
    let Some(s) = m.sessions.get_mut(&sid) else { return false };
    let text = s.ed.text.trim().to_string();
    let (cmd, rest) = text.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((text.as_str(), ""));
    if !matches!(cmd, "/t" | "/tsave" | "/tdel") { return false; }
    let info = |s: &mut Sess, t: String, err: bool| s.blocks.push(Blk::Info(t, err));
    let reply = |v: Value| -> Result<Value, String> { match req(v) { Some(r) if r["ok"] == true => Ok(r), Some(r) => Err(jstr(&r["error"])), None => Err("ホストに届きません".into()) } };
    let (name, tail) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    match (cmd, name.is_empty()) {
        ("/t", true) => match reply(json!({"cmd":"tpl_list"})) {
            Ok(r) => { let l: Vec<String> = r["templates"].as_array().into_iter().flatten().map(|t| format!("/t {}  {}", jstr(&t["name"]), jstr(&t["body"]))).collect();
                info(s, if l.is_empty() { "テンプレートは未登録です。/tsave 名前 本文（穴は {{名前}} / {{名前=初期値}} / {{now}}）で登録".into() } else { l.join("
") }, false); s.ed.clear(); }
            Err(e) => info(s, format!("テンプレート一覧を取得できません: {e}"), true),
        },
        ("/t", false) => match reply(json!({"cmd":"tpl_expand","name":name,"args":tail})) {
            Ok(r) => s.ed.set_text(jstr(&r["text"])),
            Err(e) => info(s, format!("/t {name}: {e}"), true),
        },
        ("/tsave", false) => match reply(json!({"cmd":"tpl_save","name":name,"body":tail})) {
            Ok(_) => { info(s, format!("テンプレート {name} を保存しました"), false); s.ed.clear(); }
            Err(e) => info(s, format!("/tsave: {e}"), true),
        },
        ("/tdel", false) => match reply(json!({"cmd":"tpl_del","name":name})) {
            Ok(_) => { info(s, format!("テンプレート {name} を削除しました"), false); s.ed.clear(); }
            Err(e) => info(s, format!("/tdel: {e}"), true),
        },
        _ => info(s, "使い方: /t（一覧） /t 名前 値… /tsave 名前 本文 /tdel 名前".into(), true),
    }
    m.dirty = true; true
}

unsafe fn send_chat(app: &mut App) {
    let Some(sid) = app.m.cur else { return };
    let Some(s) = app.m.sessions.get_mut(&sid) else { return };
    let text = s.ed.text.trim().to_string();
    if text.is_empty() { return; } // prod79: a PAUSED session no longer refuses the send - the host resumes it and delivers this text in one action.
    // A resume that fails (no Claude Code id, a broken template) answers with an error, and keep_draft puts the text back in the box.
    if slash(&mut app.m, sid) { return; }
    let Some(s) = app.m.sessions.get_mut(&sid) else { return };
    s.ed.remember_sent(&text);
    s.ed.clear();
    s.send_gen += 1; // this send owns generation N now: a failure reply for an OLDER gen may no longer refill the box
    req_bg(json!({"cmd":"send","sid":sid,"text":text,"gen":s.send_gen}));
}

/// prod28: keep the HWND render target the exact size of the client area. A Resize that was skipped or failed (the old buffer stays,
/// the grown part is never presented: black) now drops the target, so the next paint builds a fresh one at the right size.
unsafe fn sync_rt(app: &mut App, h: HWND) {
    let Some(rt) = &app.rt else { return };
    let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc);
    let (w, hh) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
    let cur = rt.GetPixelSize();
    if cur.width == w && cur.height == hh { return; }
    if rt.Resize(&D2D_SIZE_U { width: w, height: hh }).is_err() { eprintln!("rt resize {}x{} -> {w}x{hh} failed; recreating", cur.width, cur.height); app.rt = None; }
    app.m.dirty = true;
}
/// prod19: every window message passes here. (1) input resets the idle clock (the sleeping mascot wakes with one repaint), (2) the animation timer is the ONLY
/// periodic wake-up and exists only while something moves (anim::next_wake), (3) anything that marked the model dirty gets its repaint here - so a quiet window has no
/// timer and no paint at all (0 fps), instead of the old 33 ms poll.
unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = &mut *APP;
    if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CHAR | WM_MOUSEMOVE) {
        let now = now_ms(); if now.saturating_sub(app.m.last_input) >= anim::SLEEP_AFTER_MS && app.m.scene.moves() { app.m.dirty = true; } app.m.last_input = now;
    }
    if msg == WM_PAINT { PAINTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    let r = if msg == WM_TIMER { if wp.0 == 2 { anim_tick(app, h); } LRESULT(0) } else { wndproc_inner(h, msg, wp, lp) };
    if app.m.dirty && msg != WM_PAINT { let _ = InvalidateRect(Some(h), None, false); }
    sync_anim(app, h);
    r
}
fn anim_in(m: &Model, dot: bool, now: u64) -> anim::AnimIn {
    let mut i = anim::AnimIn::default();
    for s in m.sessions.values() {
        match anim::kind_of(&s.state, s.pending, &s.last_note) { Kind::Running => i.running |= dot, Kind::Approval => i.approval |= dot, _ => {} }
        if s.done_at > 0 && dot { i.ripple_left_ms = i.ripple_left_ms.max((s.done_at + anim::RIPPLE_MS).saturating_sub(now)); }
    }
    if m.stretch_at > 0 && dot { i.stretch_left_ms = (m.stretch_at + anim::STRETCH_MS).saturating_sub(now); }
    i.idle_ms = now.saturating_sub(m.last_input); i.mascot_shown = dot;
    i
}
unsafe fn sync_anim(app: &mut App, h: HWND) {
    let wake = anim::next_wake(app.m.scene, &anim_in(&app.m, app.theme.dot, now_ms()));
    let wake = if matches!(app.m.mic, Mic::Listening(_)) && app.m.scene != Scene::Eco { Some(wake.map_or(LEVEL_MS, |w| w.min(LEVEL_MS))) } else { wake }; // prod77: level bars poll while listening (省電 = no extra timer)
    match wake {
        Some(ms) => if app.timer_ms != ms { SetTimer(Some(h), 2, ms as u32, None); app.timer_ms = ms; },
        None => if app.timer_ms != 0 { let _ = KillTimer(Some(h), 2); app.timer_ms = 0; },
    }
}
/// One animation tick: advance the tail spring, and repaint the sidebar (lamps, mascot, gauges all live there) only when the frame or the tail step changed.
unsafe fn anim_tick(app: &mut App, h: HWND) {
    let now = now_ms(); let dt = (now.saturating_sub(app.m.tail_t)).min(250) as f32 / 1000.0; app.m.tail_t = now;
    let running = app.m.sessions.values().any(|s| s.state == "running"); let streaming = app.m.sessions.values().any(|s| s.state == "running" && !s.partial.is_empty());
    let lvl_changed = mic_level_tick(&mut app.m);
    let target = if running { anim::tail_target(streaming, now as f64 / 1000.0) } else { 0.0 };
    if running { app.m.tail.step_w(target, dt, anim::RUN_TAIL_W) } else { app.m.tail.step(target, dt) }
    let (ph, tq) = (anim::phase(now), app.m.tail.x.round().clamp(-2.0, 2.0) as i32);
    let live = { let i = anim_in(&app.m, app.theme.dot, now); i.running || i.approval || i.ripple_left_ms > 0 || i.stretch_left_ms > 0 };
    let sig = if live { tq } else { let (b, f) = anim::idle_motion(ph); 100 + b as i32 + 2 * f as i32 }; // prod53: awake and idle, repaint only when the faint frame (blink / flick) changes
    if lvl_changed { app.m.dirty = true; }
    if if live { ph != app.last_phase || sig != app.last_tail } else { sig != app.last_tail } {
        app.last_phase = ph; app.last_tail = sig; let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc);
        let s = app.m.z(); // prod71: geometry is LOGICAL; an invalid rect is PHYSICAL px, so scale its edges (×1.0 at 100% keeps every int identical)
        let _ = InvalidateRect(Some(h), Some(&RECT { left: 0, top: (BAR_H * s).max(0.0) as i32, right: if app.m.board { rc.right } else { ((SIDEBAR_W as f32 * s) as i32).min(rc.right) }, bottom: rc.bottom }), false);
    }
}
/// Alt+Up/Down: the previous / next turn (chat) or chapter (archive detail). Returns whether the key was used.
fn rail_step(app: &mut App, dir: i32) -> bool {
    let Some(r) = app.rail.clone() else { return false };
    if app.m.arch.is_none() && !matches!(app.m.focus, Focus::Chat) { return false; } // the terminal grid keeps its keys
    match anim::turn_step(&r.starts, r.top_y, dir) { Some(i) => rail_goto(app, i), None if dir > 0 => rail_goto_end(app), None => {} }
    app.m.dirty = true; true
}
fn rail_goto_end(app: &mut App) { if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { if app.m.arch.is_none() { s.scroll = 0.0; } } }
fn rail_goto(app: &mut App, i: usize) {
    let Some(r) = app.rail.clone() else { return }; let Some(&y) = r.starts.get(i) else { return };
    if let Some(a) = app.m.arch.as_mut() { a.dscroll = y; return; }
    if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.scroll = (r.total - r.view - y).clamp(0.0, (r.total - r.view).max(0.0)); }
}
unsafe extern "system" fn wndproc_inner(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = &mut *APP;
    ensure_hist(&mut app.m); // prod96: load this session's sent inputs before any key can walk them (once per Buffer)
    match msg {
        WM_APP => { drain(app); sync_border(app, h); LRESULT(0) }
        // prod142: DefWindowProc must still see these (activation moves the keyboard focus)
        WM_ACTIVATE => { apply_border(app, h, (wp.0 & 0xffff) != 0); DefWindowProcW(h, msg, wp, lp) }
        WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => { apply_border(app, h, GetForegroundWindow() == h); DefWindowProcW(h, msg, wp, lp) }
        WM_SYSKEYDOWN => { // Alt+Up / Alt+Down arrive here, not as WM_KEYDOWN: jump to the previous / next turn (chat) or chapter (archive detail)
            let vk = VIRTUAL_KEY(wp.0 as u16);
            if vk.0 == 0xE5 { return DefWindowProcW(h, msg, wp, lp); } // prod95: VK_PROCESSKEY = an IME is converting; the IME owns every key until it commits
            if key_record(app, vk) { return LRESULT(0); } // prod95: Alt+… recordings arrive here, not as WM_KEYDOWN
            if app.m.keypick.is_some() { return LRESULT(0); }
            // prod96/prod97: the find panel / history search / jump owns every key, Alt combinations included;
            // the chat box's Alt keys come from the same lookup as WM_KEYDOWN.
            let sys_ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if let Some(killed) = chat_key_down(&mut app.m, key_of(vk, sys_ctrl, true, shift_down())) {
                if let Some(t) = killed { set_clipboard(h, &t); }
                return LRESULT(0);
            }
            if (vk == VK_UP || vk == VK_DOWN) && rail_step(app, if vk == VK_UP { -1 } else { 1 }) { return LRESULT(0); }
            DefWindowProcW(h, msg, wp, lp) }
        WM_SIZE => { if wp.0 != 1 { sync_rt(app, h); } // prod28: not while minimized (SIZE_MINIMIZED=1, 0x0 client)
            let z = app.m.z(); // prod71: rows are measured in LOGICAL px; the size message reports physical (÷1.0 at 100% is identical)
            if let Some(a) = app.m.arch.as_mut() { arch_clamp(a, ((lp.0 >> 16) & 0xffff) as f32 / z); }
            app.m.dirty = true; LRESULT(0) }
        WM_PAINT => {
            let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc);
            let (w, hh) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
            if app.rt.is_none() {
                let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: h, pixelSize: D2D_SIZE_U { width: w, height: hh }, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
                let hw = app.g.d2d.CreateHwndRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES::default(), &hp);
                app.rt = match hw { Ok(r) => Some(r), Err(e) => { eprintln!("HW render target failed ({e}); using software"); app.g.d2d.CreateHwndRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, ..Default::default() }, &hp).ok() } };
            }
            sync_rt(app, h); // prod28: whatever the size messages did, the target must match the client before drawing
            if let Some(rt) = app.rt.clone() {
                let rt: ID2D1RenderTarget = rt.cast().unwrap();
                let th = app.theme;
                let br = rt.CreateSolidColorBrush(&rgb(th.text), None).unwrap();
                let mut f = Frame { th: &th, g: &app.g, rt: &rt, br, hits: vec![], ime: (0, 0), caret: Default::default(), term_want: vec![], chrome: Chrome { hover: app.hover, pressed: app.pressed, zoomed: IsZoomed(h).as_bool() }, scene: app.m.scene, now: now_ms(), rail: None, usage_r: None };
                rt.BeginDraw();
                let s = app.m.z(); // prod71: scale the WHOLE frame (chat, terminal, sidebar, cat, gauges - all at once); identity at 100%, so every pixel stays exactly as before
                rt.SetTransform(&zoom_mtx(s)); // always set: the target outlives a zoom change, so going back to 100% must RESET the matrix (a stale 1.5 under 1.0 hit coordinates shifted every button)
                f.draw(&app.m, (w as f32) / s, (hh as f32) / s); // draw in LOGICAL points; no drawing math was touched for any zoom step
                if let Some(c) = app.edge { f.edge(c); } // prod142: last, over everything
                // prod25 R1: a lost display device (RDP <-> console, GPU reset) makes EndDraw answer D2DERR_RECREATE_TARGET; drop the target so the next paint builds a new one (the brushes are made per frame, the DirectWrite objects do not depend on the device)
                if std::env::var_os("HACHIWARE_SIZE_PROBE").is_some() { if let Some(hw) = &app.rt { let p = hw.GetPixelSize(); eprintln!("paint client={w}x{hh} rt={}x{} zoomed={}", p.width, p.height, IsZoomed(h).as_bool()); } } // test-only: client vs target size at every paint
                let lost = matches!(rt.EndDraw(None, None), Err(e) if e.code().0 as u32 == 0x8899000C);
                if lost { app.rt = None; app.m.dirty = true; let _ = InvalidateRect(Some(h), None, false); }
                app.hits = std::mem::take(&mut f.hits); app.ime = f.ime; app.rail = f.rail.take();
                // keep the PTY/vt grids in step with the pane size (background: never wait on the pipe here)
                app.sent_sizes.retain(|tid, _| app.m.terms.contains_key(tid)); // panes that were closed must not hold a size
                for (tid, c, r) in std::mem::take(&mut f.term_want) {
                    if app.sent_sizes.get(&tid) != Some(&(c, r)) { app.sent_sizes.insert(tid, (c, r)); if let Some(t) = app.m.terms.get_mut(&tid) { t.term.resize(c, r, app.g.cw as u32, app.g.ch as u32); } req_bg(json!({"cmd":"term_resize","tid":tid,"cols":c,"rows":r})); }
                }
            }
            app.m.dirty = false; let _ = ValidateRect(Some(h), None); LRESULT(0)
        }
        WM_LBUTTONUP => { // prod51: drop the divider; remember the share the way the layout really applied it
            if app.m.sel.map_or(false, |s| s.down) { sel_up(&mut app.m); let _ = ReleaseCapture(); return LRESULT(0); } // prod105: the selection is final
            if app.m.tsel.map_or(false, |s| s.down) { term_sel_up(&mut app.m); let _ = ReleaseCapture(); return LRESULT(0); } // prod143
            if app.m.dragging {
                app.m.dragging = false; let _ = ReleaseCapture(); let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc); let w = (rc.right - rc.left) as f32 / app.m.z(); // prod71: term_ratio is measured in LOGICAL px like the drag itself
                let eff = term_width(w, term_ratio(&app.m)) / (w - SIDEBAR_W).max(1.0); app.m.cfg["term_ratio"] = json!(eff);
                req_bg(json!({"cmd":"config_set","term_ratio":eff})); app.m.dirty = true;
            }
            LRESULT(0)
        }
        WM_SETCURSOR => { if (lp.0 & 0xffff) == 1 && (app.m.over_div || app.m.dragging) { SetCursor(Some(LoadCursorW(None, IDC_SIZEWE).unwrap())); return LRESULT(1); } DefWindowProcW(h, msg, wp, lp) }
        WM_RBUTTONDOWN => { // prod45: a right click on a session card opens the same menu as its dots
            let (x, y) = ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32);
            let (x, y) = (x / app.m.z(), y / app.m.z()); // prod71: hits are recorded in LOGICAL points; convert the pointer (÷1.0 at 100% leaves the values identical)
            if let Some(id) = card_at(&app.hits, x, y) { do_act(app, h, Act::CardMenu(id)); }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32);
            let (x, y) = (x / app.m.z(), y / app.m.z()); // prod71: hits are recorded in LOGICAL points (the frame is drawn scaled); at 100% the divided values are byte-identical
            if matches!(click_at(&app.hits, app.m.picking(), x, y), Some(Act::Divider)) { app.m.dragging = true; let _ = SetCapture(h); app.m.dirty = true; return LRESULT(0); } // prod51: start dragging the chat | terminal divider
            term_sel_clear(&mut app.m); // prod143
            // prod105: text is no hit region (buttons, links and tool rows are), so a press that lands on no action - or on the board's Nop shield - starts a selection
            match click_at(&app.hits, app.m.picking(), x, y) {
                Some(a) if !matches!(a, Act::Nop) => { app.m.sel = None; app.m.dirty = true; let pane = matches!(a, Act::FocusTerm(_)); do_act(app, h, a); if pane && term_sel_down(&mut app.m, x, y) { let _ = SetCapture(h); } } // prod143: a press on a pane's text may become a selection
                _ => { if sel_down(&mut app.m, x, y) { let _ = SetCapture(h); } else { app.m.dirty = true; } }
            }
            LRESULT(0)
        }
        WM_MOUSEHWHEEL => { // prod73: tilt = the same Board scroll as the vertical wheel (same place, same step, same logical-px handling)
            let d = (wp.0 >> 16) as i16 as f32 / 120.0; let z = app.m.z();
            let mut pt = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: (lp.0 >> 16 & 0xffff) as i16 as i32 }; let _ = ScreenToClient(h, &mut pt);
            let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc);
            let (ptx, pty, lw) = (pt.x as f32 / z, pt.y as f32 / z, (rc.right - rc.left) as f32 / z);
            if app.m.board && pty > BAR_H && !(app.m.board_drawer && ptx >= lw - board_drawer_w(lw)) { let vw = board_view_w(&app.m, lw); board_tilt(&mut app.m, d, vw); return LRESULT(0); }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEWHEEL => {
            let d = (wp.0 >> 16) as i16 as f32 / 120.0;
            let mut pt = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: (lp.0 >> 16 & 0xffff) as i16 as i32 }; let _ = ScreenToClient(h, &mut pt);
            let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc);
            if GetKeyState(VK_CONTROL.0 as i32) < 0 { // prod71: Ctrl+wheel = the WHOLE UI's zoom - one notch per step (up = larger), clamped at both ends; consumed here so it never scrolls a pane
                app.m.ui_zoom = zoom_step(app.m.ui_zoom, if d > 0.0 { 1 } else { -1 }); req_bg(json!({"cmd":"config_set","ui_zoom":app.m.ui_zoom})); let _ = InvalidateRect(Some(h), None, false); app.m.dirty = true; return LRESULT(0); } // prod71: saved like every other setting, and the whole window redraws scaled now
            let z = app.m.z(); let (ptx, pty, lw, lh) = (pt.x as f32 / z, pt.y as f32 / z, (rc.right - rc.left) as f32 / z, ((rc.bottom - rc.top).max(1)) as f32 / z); // pointer and panels measured in LOGICAL px (÷1.0 at 100% leaves every value identical)
            if app.m.agent_menu && app.m.np.agy() { let max = (workers::agy_bases(&agy_ids(&app.m.cfg)).len() + 1).saturating_sub(agy_vis(lh)); app.m.np.top = ((app.m.np.top as f32 - d * 3.0).round().max(0.0) as usize).min(max); app.m.dirty = true; return LRESULT(0); } // prod141
            if app.m.set.is_some() { // prod139: over the settings panel the wheel scrolls its rows (a list beside it keeps the wheel when the pointer is over that list)
                let (_, _, lx, _) = pick_layout(lw, app.m.picking(), true, side_w(&app.m));
                if !app.m.picking() || ptx < lx { let max = settings_rows(&app.m).len().saturating_sub(settings_vis(&app.m, lh)); app.m.set_top = ((app.m.set_top as f32 - d * 2.0).round().max(0.0) as usize).min(max); app.m.dirty = true; return LRESULT(0); } }
            if app.m.tpl.is_some() { let n = tpl_list(&app.m.cfg).len(); let max = n.saturating_sub(tpl_list_rows(settings_panel_h(&app.m, lh))); if let Some(t) = app.m.tpl.as_mut() { t.top = ((t.top as f32 - d).round().max(0.0) as usize).min(max); } app.m.dirty = true; return LRESULT(0); }
            if app.m.keypick.is_some() { let max = keypick_max(settings_panel_h(&app.m, lh)); app.m.key_top = ((app.m.key_top as f32 - d * 3.0).round().max(0.0) as usize).min(max); app.m.dirty = true; return LRESULT(0); } // prod95: the keybinding list scrolls like the font list
            if let Some(row) = app.m.optpick { let n = opt_list(&app.m, row, app.theme.name).1.len(); let max = n.saturating_sub(fontpick_rows(settings_panel_h(&app.m, lh))); app.m.opt_top = ((app.m.opt_top as f32 - d * 3.0).round().max(0.0) as usize).min(max); app.m.dirty = true; return LRESULT(0); } // prod138: a long model list scrolls like the font list
            if let Some((mono, top)) = app.m.fontpick { let max = (app.m.fonts.len() + 1).saturating_sub(fontpick_rows(settings_panel_h(&app.m, lh))); app.m.fontpick = Some((mono, ((top as f32 - d * 3.0).round().max(0.0) as usize).min(max))); app.m.dirty = true; return LRESULT(0); }
            if app.m.board && pty > BAR_H { // prod59: over the lanes the wheel moves the board sideways; over the drawer it falls through to the chat below
                if !(app.m.board_drawer && ptx >= lw - board_drawer_w(lw)) { let vw = board_view_w(&app.m, lw); board_wheel(&mut app.m, d, vw); return LRESULT(0); } }
            else if ptx < SIDEBAR_W && pty > BAR_H { // prod25 R3: the wheel over the sidebar scrolls the session list
                let (_, smax) = side_geom(&app.m, lh); app.m.side_scroll = (app.m.side_scroll - d * 60.0).clamp(0.0, smax); app.m.dirty = true; return LRESULT(0);
            }
            if let Some((tid, bytes)) = term_wheel(&mut app.m, ptx, pty, d, shift_down()) { if !bytes.is_empty() { send_term(app, tid, &bytes); } return LRESULT(0); } // prod144
            if let Some(a) = app.m.arch.as_mut() { arch_wheel(a, d, lh); app.m.dirty = true; } // 3.4: the wheel scrolls the archive list while that screen is open
            else if let Some(s) = app.m.cur.and_then(|c| app.m.sessions.get_mut(&c)) { s.scroll = (s.scroll + d * 60.0).max(0.0); app.m.dirty = true; }
            LRESULT(0)
        }
        WM_CHAR => {
            let u = wp.0 as u16;
            let ch = if (0xD800..0xDC00).contains(&u) { app.hi_surrogate = u; return LRESULT(0) }
                else if (0xDC00..0xE000).contains(&u) { char::decode_utf16([app.hi_surrogate, u]).next().and_then(|r| r.ok()) } else { char::from_u32(u as u32) };
            let Some(c) = ch else { return LRESULT(0) };
            // prod95: while the keybinding list is open the keyboard belongs to it (Esc was handled in WM_KEYDOWN, so
            // the Esc that cancels a recording cannot also close the list on the WM_CHAR that follows it).
            if app.m.keypick.is_some() { return LRESULT(0); }
            if app.m.set.is_some() { settings_char(app, h, c); app.m.dirty = true; return LRESULT(0); } // prod20: the settings screen owns the keyboard while open
            if c == '\u{1b}' && (app.m.card_menu.is_some() || app.m.agent_menu) { app.m.card_menu = None; app.m.agent_menu = false; app.m.dirty = true; return LRESULT(0); }
            if c == '\u{1b}' && app.m.picking() { app.m.fontpick = None; app.m.optpick = None; app.m.dirty = true; return LRESULT(0); }
            if c == '\u{1b}' && app.m.menu.is_some() { app.m.menu = None; app.m.dirty = true; return LRESULT(0); }
            if c == '\u{1b}' && board_esc(&mut app.m) { return LRESULT(0); } // prod59: Esc always closes the drawer
            if app.m.board && !app.m.board_drawer { return LRESULT(0); } // no chat is on screen: typing must not land in a hidden input
            if app.m.arch.is_some() { arch_char(app, h, c); app.m.dirty = true; return LRESULT(0); } // 3.4: the archive screen owns the keyboard while open
            match app.m.focus {
                Focus::Term(tid) => if let Some(b) = term_char(&mut app.m, c) { send_term(app, tid, &b) }
                Focus::Chat => {
                    if c == '\u{16}' { // Ctrl+V: text wins (Word/Excel put both on the clipboard); an image only when there is no text
                        match clipboard_text(h).filter(|t| !t.is_empty()) { Some(t) => if let Some(s) = app.m.cur.and_then(|x| app.m.sessions.get_mut(&x)) { s.ed.insert_str(&t.replace("\r\n", "\n")); }, None => paste_image(app, h) } }
                    else { chat_char(&mut app.m, c); } // prod96: history search / find panel / jump / typing all take the same path as --keys
                }
            }
            app.m.dirty = true; LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            if vk.0 == 0xE5 { return DefWindowProcW(h, msg, wp, lp); } // prod95: VK_PROCESSKEY = an IME is converting; never translate / move the caret / cut while it does
            if key_record(app, vk) { return LRESULT(0); } // prod95: the keybinding list takes the next press
            if app.m.keypick.is_some() && vk == VK_ESCAPE { app.m.keypick = None; app.m.key_rec = false; app.m.dirty = true; return LRESULT(0); }
            if app.m.keypick.is_some() { return LRESULT(0); } // the list is open but not recording: no shortcut fires behind it
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = shift_down();
            // prod97: one KEYDOWN of the chat path. It also arms the discard of the WM_CHAR that
            // TranslateMessage sends next, so a handled key never types (R1–R3, R11).
            if let Some(killed) = chat_key_down(&mut app.m, key_of(vk, ctrl, alt, shift)) {
                if let Some(t) = killed { set_clipboard(h, &t); }
                return LRESULT(0);
            }
            if enter_sends(vk, ctrl, app.m.focus == Focus::Chat && app.m.set.is_none() && app.m.arch.is_none() && !app.m.picking() && !(app.m.board && !app.m.board_drawer)) { app.m.eat_char = key_char(vk, ctrl, alt, shift); send_chat(app); app.m.dirty = true; return LRESULT(0); } // prod46: Ctrl+Enter sends (a conversion in progress reports VK_PROCESSKEY, never VK_RETURN)
            // prod95: the chat box's editing keys come from config.json; Ctrl+C / Ctrl+X keep their Windows meaning.
            if chat_ready(&app.m) {
                if ctrl && !alt && (vk == VIRTUAL_KEY(b'C' as u16) || vk == VIRTUAL_KEY(b'X' as u16)) {
                    app.m.eat_char = key_char(vk, ctrl, alt, shift);
                    chat_copy(&mut app.m, h, vk == VIRTUAL_KEY(b'X' as u16)); return LRESULT(0);
                }
            }
            if let Some(t) = term_copy_key(&mut app.m, vk, ctrl, alt, shift, lp.0 & (1 << 30) != 0) { app.m.eat_char = Some('\u{3}'); if let Some(t) = t { set_clipboard(h, &t); } return LRESULT(0); } // prod143: its WM_CHAR (0x03) must not reach the shell
            if ctrl && shift_down() && vk == VIRTUAL_KEY(b'T' as u16) { // prod68: opens the theme list (no cycling)
                app.m.fontpick = None; app.m.optpick = Some(0); app.m.dirty = true; return LRESULT(0);
            }
            if ctrl && shift_down() && vk == VIRTUAL_KEY(b'S' as u16) { do_act(app, h, Act::Scene); return LRESULT(0); } // prod19 #5
            if ctrl && !app.m.board && vk == VIRTUAL_KEY(b'T' as u16) { do_act(app, h, Act::OpenTerm); return LRESULT(0); }
            if ctrl && shift_down() && vk == VIRTUAL_KEY(b'A' as u16) { do_act(app, h, if app.m.arch.is_some() { Act::ArchClose } else if app.m.arch_open { Act::ArchShut } else { Act::ArchOpen }); return LRESULT(0); } // prod39: mirrors the box (full screen closes first; otherwise the list in the pane opens / collapses)
            let z = app.m.z(); // prod71: rows are LOGICAL px; the window reports physical, so heights below divide (×1.0 at 100% is identical)
            if let Some(a) = app.m.arch.as_mut() { // ↑↓ move the highlight (the shown window follows it), PgUp/PgDn scroll, Esc steps back / closes
                let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc); let hh = (rc.bottom - rc.top).max(1) as f32 / z; // prod71: the list's rows are LOGICAL px, so the key's scroll window measures logical height too
                if vk == VK_ESCAPE { if a.sel.is_some() { a.sel = None } else { app.m.arch = None } app.m.dirty = true; return LRESULT(0); }
                if a.sel.is_none() && !a.items.is_empty() {
                    if vk == VK_UP || vk == VK_DOWN { a.cur = if vk == VK_UP { a.cur.saturating_sub(1) } else { (a.cur + 1).min(a.items.len() - 1) }; arch_follow(a, hh); app.m.dirty = true; return LRESULT(0); }
                    if vk == VK_PRIOR { a.top = a.top.saturating_sub(arch_rows_fit(hh)); app.m.dirty = true; return LRESULT(0); }
                    if vk == VK_NEXT { a.top = (a.top + arch_rows_fit(hh)).min(a.items.len().saturating_sub(arch_rows_fit(hh))); app.m.dirty = true; return LRESULT(0); }
                }
            }
            if ctrl && vk == VIRTUAL_KEY(b'J' as u16) { do_act(app, h, Act::JumpUnread); return LRESULT(0); }
            if ctrl && vk == VIRTUAL_KEY(b'N' as u16) { do_act(app, h, Act::New); return LRESULT(0); }
            if let Focus::Term(tid) = app.m.focus {
                if ctrl && (vk == VK_UP || vk == VK_DOWN) { do_act(app, h, if vk == VK_UP { Act::BlockPrev(tid) } else { Act::BlockNext(tid) }); return LRESULT(0); } // 3.17 prompt jump
                let seq: Option<&[u8]> = match vk { VK_UP => Some(b"\x1b[A"), VK_DOWN => Some(b"\x1b[B"), VK_RIGHT => Some(b"\x1b[C"), VK_LEFT => Some(b"\x1b[D"), VK_DELETE => Some(b"\x1b[3~"), VK_HOME => Some(b"\x1b[H"), VK_END => Some(b"\x1b[F"), VK_PRIOR => Some(b"\x1b[5~"), VK_NEXT => Some(b"\x1b[6~"), _ => None };
                if let Some(s) = seq { term_to_bottom(&mut app.m, tid); send_term(app, tid, s); return LRESULT(0); }
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION => {
            // Put the candidate/composition window at the input caret. (Unverified: needs an interactive session.)
            let imc = ImmGetContext(h);
            if !imc.is_invalid() {
                if msg == WM_IME_COMPOSITION && (lp.0 as u32 & 0x0800) != 0 { // GCS_RESULTSTR: how many characters the IME is about to deliver as WM_CHAR (prod99)
                    let bytes = ImmGetCompositionStringW(imc, GCS_RESULTSTR, None, 0);
                    let mut buf = vec![0u16; (bytes.max(0) as usize) / 2];
                    if !buf.is_empty() { ImmGetCompositionStringW(imc, GCS_RESULTSTR, Some(buf.as_mut_ptr() as *mut c_void), bytes as u32); }
                    let n = String::from_utf16_lossy(&buf).chars().count();
                    app.m.ime_burst = if n > 1 { n } else { 0 }; app.m.ime_single = n == 1;
                }
                let (sx, sy) = app.ime; // prod71: the caret is LOGICAL (the frame draws scaled); Windows places its windows in PHYSICAL px
                let z = app.m.z(); let (x, y) = ((sx as f32 * z).round() as i32, (sy as f32 * z).round() as i32); // ×1.0 at 100% keeps the same integers as before
                let cf = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: POINT { x, y }, rcArea: RECT::default() };
                let _ = ImmSetCompositionWindow(imc, &cf);
                let cd = CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_CANDIDATEPOS, ptCurrentPos: POINT { x, y: (y as f32 + (app.g.ch as f32 + 2.0) * z).round() as i32 }, rcArea: RECT::default() };
                let _ = ImmSetCandidateWindow(imc, &cd); let _ = ImmReleaseContext(h, imc);
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        // ==== prod9: the stock title bar is gone; the bar is painted by us, and these handlers route its input
        // through standard hit-test codes so Windows keeps doing what it does natively: drag-move, double-click
        // maximize/restore, edge resize, Snap Assist (drag to top / hover over the maximize button), system menu,
        // DWM shadow and rounded corners - because WS_OVERLAPPEDWINDOW stays set (see the note above BAR_H).
        WM_NCCALCSIZE => {
            if wp.0 == 1 && lp.0 != 0 {
                let r = lp.0 as *mut NCCALCSIZE_PARAMS;
                unsafe { if IsZoomed(h).as_bool() { // maximizing hands out an oversized rect on purpose (the frame
                    // would hang off screen); trimming exactly that frame here makes content fill the work area */
                    let (g, gy) = (grab_x(), grab_y()); let rc = &mut (*r).rgrc[0]; rc.left += g; rc.right -= g; rc.top += gy; rc.bottom -= gy; } }
            }
            LRESULT(0) // otherwise the proposed rect stands: no caption reserved, the client covers the whole window
        }
        WM_NCHITTEST => {
            let p = lp_point(lp);
            let mut wr = RECT::default(); let _ = GetWindowRect(h, &mut wr);
            let z = app.m.z(); // prod71: the bar/cells are DRAWN scaled; hit-test in logical units like everything else (÷1.0 at 100% yields byte-identical integers)
            let (ww, whh) = (((wr.right - wr.left) as f32 / z) as i32, ((wr.bottom - wr.top) as f32 / z) as i32);
            let (x, y) = (((p.x - wr.left) as f32 / z) as i32, ((p.y - wr.top) as f32 / z) as i32); // coords inside our window, which IS the client now
            let code = nc_hit(x, y, ww, whh, IsZoomed(h).as_bool(), (grab_x() as f32 / z) as i32, (grab_y() as f32 / z) as i32);
            let cell = match code { HT_MINB => Some(0), HT_MAXB => Some(1), HT_CLOSE => Some(2), _ => None };
            if let Some(id) = cell { if app.hover != Some(id) { app.hover = Some(id); repaint_bar(h); } } else { unhover(app, h); }
            // prod35: the maximize cell answers as plain client area. HTMAXBUTTON makes Windows 11 open its Snap Layouts flyout on hover/press and the maximize then waits on a second click inside that flyout; as client area the press goes through WM_LBUTTONDOWN -> hit_at -> do_act(WinMax) and maximizes / restores at once (the hover plate above is still ours).
            LRESULT(nc_reply(code))
        }
        WM_NCLBUTTONDOWN => { // the pressed plate is ours to draw; maximize rides the default proc (its click and
            // flyout stay OS-owned), everything not on min/close goes through untouched (caption drag, system menu...)
            let z = app.m.z(); let p = lp_point(lp); let mut wr = RECT::default(); let _ = GetWindowRect(h, &mut wr); // prod71: cells are drawn scaled, so this press hit-tests in logical units (÷1.0 at 100% is identical)
            let (x, y) = (((p.x - wr.left) as f32 / z).floor() as i32, ((p.y - wr.top) as f32 / z).floor() as i32);
            for (i, c) in cap_cells((wr.right - wr.left) as f32 / z).iter().enumerate() {
                if i != 1 && x >= c.left as i32 && x < c.right as i32 && y >= 0 && y < BAR_H as i32 {
                    app.pressed = Some(i as u32); app.hover = Some(i as u32); repaint_bar(h); return LRESULT(0);
                }
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_NCLBUTTONUP => { // releasing ON THE SAME cell runs the action through hit_at + do_act - the same path the
            // --click regression exercises; releasing somewhere else cancels, like a native press dragged off the button
            if let Some(id) = app.pressed.take() {
                let z = app.m.z(); let p = lp_point(lp); let mut wr = RECT::default(); let _ = GetWindowRect(h, &mut wr); // prod71: same logical conversion as the press (and hits are stored logical)
                let (x, y) = ((p.x - wr.left) as f32 / z, (p.y - wr.top) as f32 / z);
                repaint_bar(h);
                match (id, hit_at(&app.hits, x + 0.5, y + 0.5)) {
                    (0, Some(a @ Act::WinMin)) | (2, Some(a @ Act::WinClose)) => do_act(app, h, a),
                    _ => {}
                }
                return LRESULT(0);
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEMOVE => { // ask for ONE leave notification per entry so a hover plate can never stick behind the pointer
            let (mx, my) = ((lp.0 & 0xffff) as i16 as f32, (lp.0 >> 16 & 0xffff) as i16 as f32);
            let z = app.m.z(); let (mx, my) = (mx / z, my / z); // prod71: hover/hits/rail all live in LOGICAL points; ÷1.0 at 100% changes nothing
            if app.m.sel.map_or(false, |s| s.down) { // prod105: the far end of the selection follows the pointer; a lost button (alt-tab) ends it
                if wp.0 & 1 == 0 { sel_up(&mut app.m); let _ = ReleaseCapture(); } else { sel_move(&mut app.m, mx, my); return LRESULT(0); } }
            if app.m.tsel.map_or(false, |s| s.down) { // prod143
                if wp.0 & 1 == 0 { term_sel_up(&mut app.m); let _ = ReleaseCapture(); } else { term_sel_move(&mut app.m, mx, my); return LRESULT(0); } }
            if app.m.dragging { let mut rc = RECT::default(); let _ = GetClientRect(h, &mut rc); app.m.cfg["term_ratio"] = json!(ratio_for_x(mx, (rc.right - rc.left) as f32 / z)); app.m.dirty = true; return LRESULT(0); } // prod51: follows the pointer while dragging
            { let over = matches!(hit_at(&app.hits, mx, my), Some(Act::Divider)); if over != app.m.over_div { app.m.over_div = over; app.m.dirty = true; } }
            let act = hit_at(&app.hits, mx, my);
            let (tax, tay) = tip_anchor(&app.hits, act.as_ref(), mx, my); let tip = act.as_ref().and_then(|a| tip_text(a, &app.m)).map(|t| (t, tax, tay)); // hover tooltip: the only place a dot-look button gets a word
            if tip.as_ref().map(|t| &t.0) != app.m.tip.as_ref().map(|t| &t.0) { app.m.tip = tip; app.m.dirty = true; }
            let in_rail = app.rail.as_ref().map(|r| my >= r.y0 && my <= r.y1 && (mx >= r.x - 14.0 - if app.m.outline_open { 300.0 } else { 0.0 }) && mx <= r.x + 14.0).unwrap_or(false);
            if in_rail != app.m.outline_open { app.m.outline_open = in_rail; app.m.dirty = true; } // hover the right edge: the outline
            hover_row(&mut app.m, act);
            if !app.tme_armed { app.tme_armed = true; let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 }); }
            LRESULT(0)
        }
        WM_MOUSE_LEAVE | WM_NC_LEAVE => { app.tme_armed = false; hover_row(&mut app.m, None); if app.m.tip.take().is_some() | std::mem::take(&mut app.m.outline_open) { app.m.dirty = true; } if app.hover.take().is_some() || app.pressed.take().is_some() { repaint_bar(h); } LRESULT(0) } // leaving either area drops the plates
        0x0233 => { // WM_DROPFILES
            let hd = HDROP(wp.0 as *mut c_void); let n = DragQueryFileW(hd, 0xFFFF_FFFF, None);
            let files: Vec<String> = (0..n).map(|i| { let len = DragQueryFileW(hd, i, None) as usize; let mut b = vec![0u16; len + 1]; DragQueryFileW(hd, i, Some(&mut b)); String::from_utf16_lossy(&b[..len]) }).collect();
            DragFinish(hd); drop_paths(&mut app.m, files); LRESULT(0)
        }
        WM_DESTROY => { PostQuitMessage(0); LRESULT(0) }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
/// prod60: voice input. State lives here (the window thread only flips `Model.mic`); the microphone and the recognizer run on their own threads.
#[derive(Clone, Copy, PartialEq, Debug)] enum Mic { Idle, Listening(u32), Busy(u32), Fetching }
static REC: Mutex<Option<hachiware::voice::Recorder>> = Mutex::new(None);
static ENGINE: Mutex<Option<(hachiware::voice::Kind, hachiware::voice::Engine)>> = Mutex::new(None); // prod80: the worker of the model in use; a switch in the settings replaces it (the old one frees its model)
static MIC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const LEVEL_MS: u64 = 80;
/// prod77: shift the newest input level into `lvl` (listening only; rises at once, falls gently). True = the picture changed.
fn mic_level_tick(m: &mut Model) -> bool {
    if !matches!(m.mic, Mic::Listening(_)) || m.scene == Scene::Eco { return false; }
    let raw = REC.lock().unwrap().as_ref().map_or(0.0, |r| r.level()); let prev = m.lvl[4];
    let v = if raw >= prev { raw } else { prev * 0.6 + raw * 0.4 };
    if m.lvl == [m.lvl[1], m.lvl[2], m.lvl[3], m.lvl[4], v] { return false; }
    m.lvl = [m.lvl[1], m.lvl[2], m.lvl[3], m.lvl[4], v]; true
}
/// prod80: the picked model (config "voice_model": "light" | "high"; anything else = 軽量)
fn voice_kind(cfg: &Value) -> hachiware::voice::Kind { hachiware::voice::Kind::from_cfg(cfg["voice_model"].as_str().unwrap_or("")) }
fn mic_model_dir(k: hachiware::voice::Kind) -> std::path::PathBuf { proto::env("VOICE_MODEL").map(Into::into).unwrap_or_else(|| k.dir()) }
fn mic_tip(st: Mic, k: hachiware::voice::Kind) -> String { match st {
    Mic::Idle => format!("音声入力: 押して話し、もう一度押すと入力欄に入ります{}", if hachiware::voice::model_ready(k, &mic_model_dir(k)) { "" } else { "／初回はモデルを取得" }),
    Mic::Listening(_) => "聞き取り中: もう一度押すと入力欄に入ります".into(), Mic::Busy(_) => "文字に変換中…".into(), Mic::Fetching => format!("音声モデルを取得中…（{}）", k.size_label()) } }
/// recognize on the worker; the answer comes back as a "voice" event (the same path the window and --voice-wav use)
fn mic_submit(sid: u32, kind: hachiware::voice::Kind, pcm: Vec<f32>) {
    if hachiware::voice::too_short(&pcm) { push_q(json!({"ev":"voice","sid":sid,"text":""}).to_string()); return; }
    let mut g = ENGINE.lock().unwrap(); if g.as_ref().map_or(true, |(k, _)| *k != kind) { *g = Some((kind, hachiware::voice::Engine::spawn(kind, mic_model_dir(kind)))); }
    g.as_ref().unwrap().1.recognize(pcm, move |r| push_q(match r { Ok(t) => json!({"ev":"voice","sid":sid,"text":t}), Err(e) => json!({"ev":"voice","sid":sid,"err":e}) }.to_string()));
}
/// stop the microphone (if it is on) and hand the recording to the recognizer
fn mic_stop(m: &mut Model) {
    let Mic::Listening(sid) = m.mic else { return };
    m.mic = Mic::Busy(sid);
    if let Some(r) = REC.lock().unwrap().take() { mic_submit(sid, voice_kind(&m.cfg), r.stop()); } else { push_q(json!({"ev":"voice","sid":sid,"err":"録音が見つかりません"}).to_string()); }
}
fn mic_declined(m: &mut Model) { m.ask_fetch = false; m.notice = "音声入力は、モデルを取得すると使えます".into(); }
fn mic_fetch(app: &mut App) {
    let k = voice_kind(&app.m.cfg); let dir = mic_model_dir(k); app.m.ask_fetch = false; app.m.mic = Mic::Fetching; app.m.notice = format!("音声モデルを取得しています（{}）…", k.size_label());
    std::thread::spawn(move || { let e = hachiware::voice::download_model(k, &dir).err().unwrap_or_default(); push_q(json!({"ev":"voice_fetched","err":e}).to_string()); });
}
unsafe fn mic_click(app: &mut App, hwnd: HWND) {
    match app.m.mic {
        Mic::Fetching | Mic::Busy(_) => {}
        Mic::Listening(_) => mic_stop(&mut app.m),
        Mic::Idle => {
            let Some(sid) = app.m.cur else { return };
            let k = voice_kind(&app.m.cfg);
            if !hachiware::voice::model_ready(k, &mic_model_dir(k)) { // first use: ask in HACHIWARE's own panel (where it comes from, how big), fetch only if the user agrees
                match proto::env("VOICE_ANSWER").as_deref() { Some("yes") => mic_fetch(app), Some(_) => mic_declined(&mut app.m), None if hwnd.0.is_null() => mic_declined(&mut app.m), // offscreen runs never open the panel
                    None => app.m.ask_fetch = true }
                app.m.dirty = true; return;
            }
            match hachiware::voice::Recorder::start() {
                Ok(r) => { *REC.lock().unwrap() = Some(r); app.m.mic = Mic::Listening(sid); app.m.lvl = [0.0; 5]; app.m.notice.clear();
                    let g = MIC_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1; // auto-stop at the length cap
                    std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_secs(hachiware::voice::MAX_SECS as u64 + 1)); push_q(json!({"ev":"voice_cap","gen":g}).to_string()); }); }
                Err(e) => app.m.notice = e,
            }
        }
    }
    app.m.dirty = true;
}

fn drain(app: &mut App) {
    let lines: Vec<String> = Q.lock().unwrap().drain(..).collect();
    for l in lines { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut app.m, &v); if v["ev"] == "reset" { app.sent_sizes.clear(); } } }
    // 3.9: the session on screen in the active window is being watched, so its notifications never stay unread
    if unsafe { GetForegroundWindow() } == unsafe { HWND_MAIN } { if let Some(c) = app.m.cur { mark_seen(&mut app.m, c); } }
}

unsafe fn window() {
    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
    let started = start_host_if_needed();
    let mut m = Model::new();
    let mut tname = "dot".to_string();
    if let Some(c) = req_after_start(json!({"cmd":"config_get"}), started) { m.default_cwd = jstr(&c["default_cwd"]); m.new_mode = new_mode_label(&c); m.cfg = c.clone(); m.ui_zoom = zoom_from_cfg(&c); if let Some(t) = c["theme"].as_str() { tname = t.to_string(); } m.scene = Scene::parse(c["scene"].as_str().unwrap_or("")); } // prod71: the saved zoom step is applied on the very first frame
    if m.cfg.is_null() { eprintln!("config_get failed (host not reachable); starting with built-in defaults"); }
    let theme_idx = THEME_NAMES.iter().position(|n| *n == tname).unwrap_or(0);
    let border_on = border_setting(&m.cfg);
    APP = Box::into_raw(Box::new(App { theme: theme(&tname), theme_idx, g: G::with(&m.cfg), m, rt: None, hits: vec![], ime: (0, 0), hi_surrogate: 0, sent_sizes: BTreeMap::new(), hover: None, pressed: None, tme_armed: false, rail: None, timer_ms: 0, last_phase: 0, last_tail: 0, border_on, edge: None }));
    req_bg(json!({"cmd":"archive","q":"","limit":0,"gen":0})); // prod32 → prod39: EVERY archived record for the session pane (0 = no cap; gen 0 = not an archive-screen search)
    spawn_reader();
    spawn_bg_worker(); // user-triggered requests leave the message loop immediately
    let hi = GetModuleHandleW(None).unwrap();
    let cls = w!("HachiwareWnd");
    let mk_icon = |cell: usize| { let n = (16 * cell) as i32; let x = cat_icon_bgra(cell); let a = vec![0u8; (n as usize / 8).max(1) * n as usize]; CreateIcon(Some(hi.into()), n, n, 1, 32, a.as_ptr(), x.as_ptr()).ok() };
    let (ic_big, ic_small) = (mk_icon(2), mk_icon(1)); // the dot-art cat (taskbar / Alt-Tab / window)
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hi.into(), lpszClassName: cls, hCursor: LoadCursorW(None, IDC_ARROW).unwrap(), hIcon: ic_big.unwrap_or_default(), ..Default::default() });
    let hwnd = CreateWindowExW(Default::default(), cls, w!("HACHIWARE"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 80, 1360, 840, None, None, Some(hi.into()), None).unwrap();
    if let Some(i) = ic_big { let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(i.0 as isize))); }
    if let Some(i) = ic_small { let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(i.0 as isize))); }
    DragAcceptFiles(hwnd, true); // 3.20: dropping image files on the window puts their paths in the prompt (WM_DROPFILES)
    HWND_MAIN = hwnd;
    let _ = PostMessageW(Some(hwnd), WM_APP, WPARAM(0), LPARAM(0)); // events the reader queued before the window existed were never announced; there is no polling timer any more, so announce once
    let quit_after = std::env::args().skip_while(|a| a != "--quit-after").nth(1).and_then(|s| s.parse::<u64>().ok());
    if quit_after.is_some() { SetTimer(Some(hwnd), 3, 1000, None); } // the quit check only runs after a message; this is the sole wake-up of an otherwise silent window (test runs only)
    let begin = std::time::Instant::now();
    sync_anim(&mut *APP, hwnd); // an animation may be due right at startup (sessions already running)
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg); DispatchMessageW(&msg);
        if quit_after.map(|s| begin.elapsed().as_secs() >= s).unwrap_or(false) { break; }
    }
    if std::env::args().any(|a| a == "--paint-stats") { println!("paints={} timer_ms={}", PAINTS.load(std::sync::atomic::Ordering::Relaxed), (*APP).timer_ms); } // 0-fps evidence: WM_PAINT count over the run
}

// ------------------------------------------------------------------ offscreen PNG (evidence in non-interactive sessions)
unsafe fn png_mode(args: &[String]) {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let path = get("--png").unwrap_or_else(|| "ui.png".into());
    let (w, h) = (get("--w").and_then(|s| s.parse().ok()).unwrap_or(1280u32), get("--h").and_then(|s| s.parse().ok()).unwrap_or(780u32));
    CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
    let g = G::new();
    let mut m = Model::new();
    m.expand_all = args.iter().any(|a| a == "--expand");
    let (mut cfg_theme, mut cfg_scene) = (String::new(), String::new());
    if let Some(c) = req(json!({"cmd":"config_get"})) { m.default_cwd = jstr(&c["default_cwd"]); m.new_mode = new_mode_label(&c); cfg_theme = c["theme"].as_str().unwrap_or("").to_string(); cfg_scene = c["scene"].as_str().unwrap_or("").to_string(); }
    spawn_reader();
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_secs() < 10 {
        let lines: Vec<String> = Q.lock().unwrap().drain(..).collect();
        for l in lines { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut m, &v); } }
        if m.replayed { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    for l in Q.lock().unwrap().drain(..) { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut m, &v); } }
    if let Some(sid) = get("--sid").and_then(|s| s.parse().ok()) { m.cur = Some(sid); }
    // prod19 evidence drivers (same state the window holds): --scene, --now-ms (pinned clock), --pose/--tail (a forced mascot pose), --panel, --outline, --idle-ms
    m.scene = Scene::parse(&get("--scene").unwrap_or_else(|| cfg_scene.clone()));
    if let Some(n) = get("--now-ms").and_then(|s| s.parse::<u64>().ok()) { PIN_NOW.store(n, std::sync::atomic::Ordering::Relaxed); }
    if let Some(p) = get("--pose") { m.pose_force = Some(match p.as_str() { "sleep" => Pose::Sleep, "watch" => Pose::Watch, "alert" => Pose::Alert, "stretch" => Pose::Stretch, "curl" => Pose::Curl, "down" => Pose::Down, _ => Pose::Sit }); }
    if let Some(t) = get("--tail").and_then(|s| s.parse::<f32>().ok()) { m.tail.x = t; }
    if let Some(i) = get("--idle-ms").and_then(|s| s.parse::<u64>().ok()) { m.last_input = now_ms().saturating_sub(i); }
    m.panel = args.iter().any(|a| a == "--panel");
    if let Some(c) = req(json!({"cmd":"config_get"})) { m.ui_zoom = zoom_from_cfg(&c); m.cfg = c; } // prod20 + prod71: the settings screen shows what the host really holds, including the saved zoom step
    if args.iter().any(|a| a == "--settings") { m.set = Some(SetUi::default()); } if args.iter().any(|a| a == "--menu") { m.menu = m.cur; m.menu_perm = args.iter().any(|a| a == "--perm"); m.menu_eff = args.iter().any(|a| a == "--effort"); } m.outline_open = args.iter().any(|a| a == "--outline");
    if let Some(r) = req(json!({"cmd":"archive","q":"","limit":0})) { apply(&mut m, &json!({"ev":"archive","ok":true,"gen":0,"items":r["items"]})); } // prod39: every record, so the pane driver shows the same complete list the window would (offscreen drivers)
    m.arch_open = args.iter().any(|a| a == "--arch-side"); // prod39 offscreen driver: expand the pane's archive exactly like pressing the header's box
    if let Some(n) = get("--optpick").and_then(|s| s.parse::<usize>().ok()) { m.optpick = Some(n); } // prod68: a settings option list open (evidence + hit test)
    // prod139 offscreen drivers: --tpl N = the template editor with list row N selected, --set-top N = settings scrolled to row N, --pair = the pairing panel with a fresh one-time address from the host
    if let Some(n) = get("--tpl").and_then(|s| s.parse::<usize>().ok()) { m.tpl = Some(TplUi { sel: n, top: 0, arm: false }); }
    if let Some(n) = get("--set-top").and_then(|s| s.parse::<usize>().ok()) { m.set_top = n; }
    if args.iter().any(|a| a == "--pair") { let mut p = PairUi::default(); if let Some(r) = req(json!({"cmd":"remote_pair"})) { if r["ok"] == true { p.url = jstr_or(&r["url"]); p.at = now_ms(); } } m.pairp = Some(p); }
    // prod71: whole-UI zoom offscreen drivers. --ui-zoom N renders the frame at that step (the same matrix the window uses,
    // set on the render target only - the model stays logical); --zoom-wheel N runs the REAL wheel step (Ctrl+wheel code path)
    // and prints where it landed; --dump-zoom reports the step and its multiplier so scripts can assert on it.
    if let Some(n) = get("--ui-zoom").and_then(|s| s.parse::<usize>().ok()) { m.ui_zoom = zoom_from_cfg(&json!({"ui_zoom": n})); }
    if let Some(n) = get("--zoom-wheel").and_then(|s| s.parse::<i32>().ok()) { let z0 = m.ui_zoom; m.ui_zoom = zoom_step(m.ui_zoom, n); println!("zoom-wheel {z0} -> {}", m.ui_zoom); }
    if args.iter().any(|a| a == "--dump-zoom") { println!("zoom {} x{}", m.ui_zoom, m.z()); }
    if args.iter().any(|a| a == "--fontpick") { m.fonts = list_fonts(&G::new().dw); m.fontpick = Some((args.iter().any(|a| a == "--mono"), 0)); } // prod32: the font picker open (evidence + hit test)
    if let Some(r) = get("--term-ratio").and_then(|s| s.parse::<f64>().ok()) { m.cfg["term_ratio"] = json!(r); } // prod51: the divider at another share (evidence + hit test)
    // prod127 / prod130: --np mk,perm,orch,effort presets the popup's picks (indexes into NEW_MODELS / PERM_PICKS; orch 0|1; effort 0 = default, 1..5 = low..max) so a test can click 作成 on any combination
    if let Some(v) = args.iter().position(|a| a == "--np").and_then(|i| args.get(i + 1)) { let p: Vec<usize> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect(); if p.len() == 4 { m.np = NewPick { mk: p[0].min(NEW_MODELS.len() - 1), perm: p[1].min(PERM_PICKS.len() - 1), orch: p[2] == 1, eff: p[3].min(EFFORT_PICKS.len()), ..Default::default() }; } }
    if let Some(v) = get("--np-agy") { m.np.agm = v.to_string(); } // prod141: the Antigravity id already chosen
    if args.iter().any(|a| a == "--agent-menu") { m.agent_menu = true; } // prod124 / prod127: the "＋ 選ぶ" popup open (evidence + hit test)
    if let Some(n) = get("--card-menu").and_then(|s| s.parse::<u32>().ok()) { m.card_menu = Some(n); } // prod45: the card menu open (evidence + hit test)
    // prod59 Board drivers: --board turns the mode on, --board-open SID opens that card's drawer (the BoardPick change), --board-wheel N is N wheel notches over the lanes, --board-scroll N is an absolute px offset
    if args.iter().any(|a| a == "--board") { m.board = true; }
    let board_esc_run = args.iter().any(|a| a == "--board-esc"); // the Esc key's own function, run after the drawer is opened
    if let Some(n) = get("--board-open").and_then(|s| s.parse::<u32>().ok()) { m.board = true; m.cur = Some(n); m.board_drawer = true; }
    if args.iter().any(|a| a == "--board-pin") { m.board_pin = true; } // prod73 offscreen: the drawer pin on
    if board_esc_run { println!("board-esc closed={}", board_esc(&mut m)); } // prod75: after the pin, so a pinned drawer's Esc is the one tested
    if let Some(n) = get("--board-scroll").and_then(|s| s.parse::<f32>().ok()) { m.board_scroll = n; }
    if let Some(n) = get("--board-wheel").and_then(|s| s.parse::<f32>().ok()) { let vw = board_view_w(&m, w as f32); board_wheel(&mut m, n, vw); }
    if let Some(n) = get("--board-tilt").and_then(|s| s.parse::<f32>().ok()) { let vw = board_view_w(&m, w as f32); board_tilt(&mut m, n, vw); } // prod73: N tilt notches (right = +)
    if let Some(n) = get("--side-scroll").and_then(|s| s.parse::<f32>().ok()) { m.side_scroll = n; } // prod25 R3: session list scrolled by n px (offscreen check of the sidebar wheel)
    if let Some(n) = get("--scroll").and_then(|s| s.parse::<f32>().ok()) { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { s.scroll = n; } }
    if let Some(Focus::Term(t)) = args.iter().any(|a| a == "--focus-term").then(|| m.terms.keys().next().map(|t| Focus::Term(*t))).flatten() { m.focus = Focus::Term(t); }
    if let Some(n) = get("--block").and_then(|s| s.parse::<usize>().ok()) { for t in m.terms.values_mut() { if n >= 1 && n <= t.blocks.len() { t.view = Some(n - 1); } } } // E2E/pictures: show the n-th block
    // prod60: --mic idle|listening|busy|fetching draws that state; --voice-wav FILE runs the real recognition pipeline (WAV -> 16 kHz mono -> SenseVoice -> the chat box) with no microphone
    if let (Some(st), Some(c)) = (get("--mic"), m.cur) { m.mic = match st.as_str() { "listening" => Mic::Listening(c), "busy" => Mic::Busy(c), "fetching" => Mic::Fetching, _ => Mic::Idle }; }
    if let Some(t) = get("--mic-level") { for (i, v) in t.split(',').take(5).enumerate() { m.lvl[i] = v.parse().unwrap_or(0.0); } } // prod77: draw these five input levels (0..1) while --mic listening
    if let Some(t) = get("--notice") { m.notice = t; } // prod74: the cat's bubble with this text (evidence + hit test)
    if args.iter().any(|a| a == "--ask-fetch") { m.ask_fetch = true; } // prod74: the voice-model question open
    if let Some(txt) = get("--typed") { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { s.ed.set_text(txt); } }
    // prod95 offscreen drivers (the same lookup + Buffer entry point the window runs through chat_key/chat_edit):
    // --keys walks a key sequence; --keypick N opens the list on row N (--recording arms it);
    // --record KEY saves into that row through keys::assign (the host validates, exactly as config_set does);
    // --dump-keys / --dump-clip print the resulting text, caret and clipboard in one greppable line.
    if let Some(n) = get("--keypick").and_then(|s| s.parse::<usize>().ok()) { let i = n.min(keys::SPECS.len().saturating_sub(1)); m.keypick = Some(i); m.key_top = i.saturating_sub(3); m.key_rec = args.iter().any(|a| a == "--recording"); } // the offscreen picker scrolls like a click on a row below the fold
    if let Some(k) = get("--record") { if let (Some(i), Some(kk)) = (m.keypick, keys::Key::parse(&k)) { if let Some(sp) = keys::SPECS.get(i).filter(|sp| sp.phase == keys::Phase::Chat) {
        let mut map = m.cfg["keybinds"].as_object().cloned().unwrap_or_default(); keys::assign(&mut map, sp.id, kk); m.cfg["keybinds"] = Value::Object(map.clone());
        let ok = req(json!({"cmd":"config_set","keybinds":map})).map(|r| r["ok"] == true).unwrap_or(false);
        println!("record {} {} saved={}", sp.id, kk.display(), ok);
        if let Some(c) = req(json!({"cmd":"config_get"})) { m.cfg = c; } } } }
    if let Some(t) = get("--clip-text") { set_clipboard(HWND(null_mut()), &t); } // seed the clipboard for a Ctrl+V check
    // prod96 offscreen drivers. --history "a|b|c" seeds this session's sent inputs (the same `set_history` the
    // window fills from history/<sid>.jsonl); without it the file is loaded exactly like the window does.
    // --keys adds `char:X` (one typed character) and sends `type:` / Enter / parsed keys through the production
    // helpers (`chat_char`, `find_key`, `hsearch_key`, `jump_key`, `chat_key` → `apply_act`), so a script
    // exercises the same state machine the window does. --trace-state / --dump-state print one `state` line.
    if let Some(h) = get("--history") { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) {
        s.ed.set_history(if h.is_empty() { Vec::new() } else { h.split('|').map(|x| x.replace("\\n", "\n")).collect() }); } }
    ensure_hist(&mut m);
    let run_keys = |mut m: &mut Model, seq: &str| { // prod105: a closure so --keys-after-drag runs the very same steps
        let trace = args.iter().any(|a| a == "--trace-keys");
        let trace_state = args.iter().any(|a| a == "--trace-state");
        for seg in seq.split(';') { let seg = seg.trim(); if seg.is_empty() { continue; }
            if let Some(t) = seg.strip_prefix("type:") { m.ime_burst = 0; m.ime_single = false; for c in t.replace("\\n", "\n").chars() { chat_char(&mut m, c); } }
            else if let Some(t) = seg.strip_prefix("ime:") { let n = t.chars().count(); m.ime_burst = if n > 1 { n } else { 0 }; m.ime_single = n == 1; for c in t.chars() { chat_char(&mut m, c); } } // prod98: the characters of an IME commit (no real key before them)
            else if let Some(t) = seg.strip_prefix("char:") { if let Some(c) = t.replace("\\r", "\r").replace("\\n", "\n").replace("\\t", "\t").chars().next() { chat_char(&mut m, c); } }
            else if let Some(t) = seg.strip_prefix("set:") { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { s.ed.set_text(t.replace("\\n", "\n")); } }
            else if let Some(t) = seg.strip_prefix("at:") { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { s.ed.caret = t.parse().unwrap_or(s.ed.text.len()).min(s.ed.text.len()); s.ed.clamp_caret(); } }
            else if seg == "Enter" { chat_char(&mut m, '\r'); }
            else if seg == "Ctrl+C" || seg == "Ctrl+X" || seg == "Ctrl+V" { // the window's own keep-Windows-meaning trio
                if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) {
                    if seg == "Ctrl+V" { if let Some(t) = unsafe { clipboard_text(HWND(null_mut())) } { s.ed.insert_str(&t.replace("\r\n", "\n")); } }
                    else { chat_copy(m, HWND(null_mut()), seg == "Ctrl+X"); } } }
            else if let Some(k) = keys::Key::parse(seg.strip_prefix("key:").unwrap_or(seg)) { // key:Enter = the real Enter KEYDOWN (a bare `Enter` stays the old newline character)
                // prod97: the window's own two stages — KEYDOWN (panels, then the config lookup) and the
                // WM_CHAR that follows it — so a key it consumed cannot leave its character behind.
                match chat_key_press(&mut m, k) {
                    Some(killed) => if let Some(t) = killed { set_clipboard(HWND(null_mut()), &t); },
                    None => { println!("keys unknown: {seg}"); continue; } } }
            else { println!("keys unknown: {seg}"); continue; }
            if trace { if let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) { println!("step {seg} text={} caret={}", s.ed.text.replace('\n', "\\n"), s.ed.caret_utf16()); } }
            if trace_state { dump_state(&m, seg); }
        }
    };
    if let Some(seq) = get("--keys") { run_keys(&mut m, &seq); }
    if args.iter().any(|a| a == "--dump-keys") { if let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) {
        let ch: Vec<&str> = keys::SPECS.iter().filter(|sp| keys::is_changed(&m.cfg, sp.id)).map(|sp| sp.id).collect();
        println!("keys text={} caret={} cbytes={} keybinds={} changed={} conflicts={}", s.ed.text.replace('\n', "\\n"), s.ed.caret_utf16(), s.ed.caret, m.cfg["keybinds"], ch.len(), keys::conflicts(&m.cfg).len()); } }
    if args.iter().any(|a| a == "--dump-state") { dump_state(&m, "final"); } // prod96: the same fields as --trace-state, after the last step
    if args.iter().any(|a| a == "--dump-clip") { println!("clip={}", unsafe { clipboard_text(HWND(null_mut())) }.unwrap_or_default().replace('\n', "\\n")); }
    if let (Some(wav), Some(c)) = (get("--voice-wav"), m.cur) {
        match hachiware::voice::read_wav(std::path::Path::new(&wav)) {
            Ok((x, rate)) => { m.mic = Mic::Busy(c); mic_submit(c, voice_kind(&m.cfg), hachiware::voice::to_16k(&x, rate));
                for _ in 0..1500 { for l in Q.lock().unwrap().drain(..) { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut m, &v); } } if m.mic == Mic::Idle { break } std::thread::sleep(std::time::Duration::from_millis(20)); } }
            Err(e) => m.notice = e }
    }
    // 3.18 / 3.20 offscreen drivers. Each runs the SAME function the window runs (slash = send_chat's template step; the clipboard / WM_DROPFILES
    // steps are replaced by a file read / a path argument, everything after them is shared), so the flow is testable with no desktop.
    if args.iter().any(|a| a == "--run-slash") { if let Some(c) = m.cur { println!("slash handled={}", slash(&mut m, c)); } }
    if let Some(f) = get("--paste-image") { match std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| if b.len() > 14 { save_dib_png(&b[14..]) } else { Err("short file".into()) }) { Ok(p) => { println!("pasted-image {p}"); attach_paths(&mut m, &[p]); } Err(e) => println!("paste-image failed: {e}") } } // a .bmp file = the clipboard's CF_DIB payload plus a 14-byte file header
    if args.iter().any(|a| a == "--paste-clip") { match save_clip_image(HWND(null_mut())) { Ok(p) => { println!("pasted-clip {p}"); attach_paths(&mut m, &[p]); } Err(e) => println!("paste-clip: {e}") } } // the real clipboard (may be unavailable without a desktop)
    for d in args.iter().enumerate().filter(|(_, a)| *a == "--drop").filter_map(|(i, _)| args.get(i + 1)) { drop_paths(&mut m, vec![d.clone()]); }
    if args.iter().any(|a| a == "--dump-input") { if let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) { println!("input: {}", s.ed.text); if let Some(Blk::Info(t, e)) = s.blocks.last() { println!("info(err={e}): {}", t.replace('\n', " | ")); } } println!("notice: {}", m.notice); }
    // 3.4 offscreen drivers: --archive "words" opens the archive screen with that search (the same Arch::load the window runs), --wheel N scrolls it
    // by the same rows WM_MOUSEWHEEL would move, --arch-pick N opens the N-th record (1-based, same state change as ArchPick).
    // What the screen holds is printed by --dump-arch after the frame (and again after --click), like --dump-block does.
    if let Some(q) = get("--archive") { let mut a = Arch { q, ..Default::default() }; a.load();
        if let Some(n) = get("--wheel").and_then(|s| s.parse::<f32>().ok()) { arch_wheel(&mut a, n, h as f32) }
        if let Some(n) = get("--arch-pick").and_then(|s| s.parse::<usize>().ok()) { if n >= 1 && n <= a.items.len() { a.cur = n - 1; a.sel = Some(n - 1); arch_follow(&mut a, h as f32); } } m.arch = Some(a); }
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
    let bmp = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap();
    let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, ..Default::default() };
    let rt: ID2D1RenderTarget = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap().cast().unwrap();
    let mut th = theme(&get("--theme").unwrap_or_else(|| cfg_theme.clone()));
    if args.iter().any(|a| a == "--flat") { th.dot = false; } // prod125: every shipped theme is dot, so the plain (non-dot) look is only reachable for evidence shots
    let br = rt.CreateSolidColorBrush(&rgb(th.text), None).unwrap();
    // --hover min|max|close paints a pressed-looking plate on that cell, and --zoomed marks the maximized
    // state, so offscreen samples can show hover/press/maximize without a desktop. Neither changes geometry
    // the E2E relies on; they are for the picture-taking scripts only.
    let chrm = Chrome { hover: match get("--hover").as_deref() { Some("min") => Some(0), Some("max") => Some(1), Some("close") => Some(2), _ => None }, pressed: None, zoomed: args.iter().any(|a| a == "--zoomed") };
    let mut f = Frame { th: &th, g: &g, rt: &rt, br, hits: vec![], ime: (0, 0), caret: Default::default(), term_want: vec![], chrome: chrm, scene: m.scene, now: now_ms(), rail: None, usage_r: None };
    // --hover-at x,y (3.14): the pointer rests on that point. Draw once to learn the hit table, run the same hover_row the window runs, ask the host
    // (as the window's delayed request would), wait for the summary event, then the real frame below includes the tooltip.
    if let Some((x, y)) = get("--hover-at").and_then(|s| s.split_once(',').and_then(|(a, b)| a.trim().parse::<f32>().ok().zip(b.trim().parse::<f32>().ok()))) {
        let (s, zm) = (m.z(), zoom_mtx(m.z())); // prod71: the same whole-UI scale the window applies at paint
    rt.BeginDraw(); if s != 1.0 { rt.SetTransform(&zm); } f.draw(&m, w as f32 / s, h as f32 / s); rt.EndDraw(None, None).unwrap();
        let a = hit_at(&f.hits, x, y); let (tax, tay) = tip_anchor(&f.hits, a.as_ref(), x, y); f.hits.clear();
        if let Some(t) = a.as_ref().and_then(|a| tip_text(a, &m)) { m.tip = Some((t.clone(), tax, tay)); for l in t.lines() { println!("hover-tip: {l}"); } }
        let sid = match &a { Some(Act::Select(i)) | Some(Act::Panel(i)) => Some(*i), _ => None };
        hover_row(&mut m, a);
        if let Some(sid) = sid {
            let _ = req(json!({"cmd":"summary","sid":sid}));
            for _ in 0..150 { for l in Q.lock().unwrap().drain(..) { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut m, &v); } } if m.summaries.contains_key(&sid) { break } std::thread::sleep(std::time::Duration::from_millis(40)); }
            println!("hover-summary sid={sid}: {}", m.summaries.get(&sid).map(|t| t.as_str()).unwrap_or("(none)"));
            if let Some(se) = m.sessions.get(&sid) { for l in card_hover_text(&m, se).lines() { println!("hover-box: {l}"); } } // prod52: the one box
        } else { println!("hover-summary: not on a session row"); }
    }
    let t1 = std::time::Instant::now();
    let (s, zm) = (m.z(), zoom_mtx(m.z())); // prod71: the same whole-UI scale the window applies at paint
    rt.BeginDraw(); if s != 1.0 { rt.SetTransform(&zm); } f.draw(&m, w as f32 / s, h as f32 / s);
    if args.iter().any(|a| a == "--edge") { if let Some(v) = read_accent() { f.edge(accent_rgb(v)); } } // prod142: the active window's line, for pictures without a desktop
    rt.EndDraw(None, None).unwrap();
    println!("frame: {} us, {} sessions, {} terms, {} hit regions", t1.elapsed().as_micros(), m.sessions.len(), m.terms.len(), f.hits.len());
    // prod105 offscreen driver: --drag x1,y1,x2,y2 presses at (x1,y1), moves to (x2,y2) and releases through the window's own
    // sel_down / sel_move / sel_up on the runs of the frame just drawn (--scroll N scrolls first); --keys-after-drag "..." then runs
    // the usual --keys steps (Ctrl+C, type:..); the frame is drawn again so the PNG shows the highlight. --dump-runs lists the runs (where to aim).
    if args.iter().any(|a| a == "--dump-runs") { RUNS.with(|r| for t in r.borrow().0.iter() { println!("run key={} x={:.0} y={:.0} h={:.0} len={}", t.key, t.ox, t.oy, t.h, t.len); }); }
    if let Some(v) = get("--drag").map(|t| t.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<_>>()).filter(|v| v.len() == 4) {
        let started = sel_down(&mut m, v[0], v[1]); sel_move(&mut m, v[2], v[3]); sel_up(&mut m);
        println!("drag started={started} sel={}", m.sel.map(|s| format!("{:?}->{:?}", s.a, s.f)).unwrap_or("none".into()));
        if let Some(seq) = get("--keys-after-drag") { run_keys(&mut m, &seq); }
        println!("drag-text={}", sel_copy_text(&m).unwrap_or_default().replace('\n', "\\n"));
        println!("drag-clip={}", unsafe { clipboard_text(HWND(null_mut())) }.unwrap_or_default().replace('\n', "\\n"));
        f.hits.clear(); f.rail = None;
        let (s, zm) = (m.z(), zoom_mtx(m.z()));
        rt.BeginDraw(); if s != 1.0 { rt.SetTransform(&zm); } f.draw(&m, w as f32 / s, h as f32 / s); rt.EndDraw(None, None).unwrap();
    }
    // prod143 offscreen driver: --tdrag x1,y1,x2,y2 is the drag on a terminal pane (same click_at test and term_sel_* as the window);
    // --tkeys "Ctrl+C;repeat:Ctrl+C;Ctrl+Shift+C;type:ab" then presses keys on the focused pane (term_copy_key / term_char), sending with a blocking request.
    // prod144: --wheel-at x,y,n is one wheel turn at that point before the drag (repeatable, in order); a "wheel:N" / "shift-wheel:N"
    // segment of --tkeys turns it over the dragged pane afterwards. Both run the window's term_wheel, else its chat scroll.
    let pos = |m: &Model, tid: u32| m.terms.get(&tid).map(|t| { let s = t.term.scrollbar(); format!("offset={} total={} len={}", s.offset, s.total, s.len) }).unwrap_or_default();
    let turn = |m: &mut Model, x: f32, y: f32, n: f32, shift: bool| match term_wheel(m, x, y, n, shift) {
        Some((tid, b)) => { if !b.is_empty() { let _ = req(json!({"cmd":"term_in","tid":tid,"data":b64enc(&b)})); } println!("wheel {n}: pane sent={:?} {}", String::from_utf8_lossy(&b), pos(m, tid)); }
        None => { if let Some(s) = m.cur.and_then(|c| m.sessions.get_mut(&c)) { s.scroll = (s.scroll + n * 60.0).max(0.0); println!("wheel {n}: chat scroll={}", s.scroll); } }
    };
    for v in args.iter().enumerate().filter(|(_, a)| *a == "--wheel-at").filter_map(|(i, _)| args.get(i + 1)).map(|v| v.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<_>>()) {
        if v.len() == 3 { turn(&mut m, v[0], v[1], v[2], false); }
    }
    if let Some(v) = get("--tdrag").map(|t| t.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<_>>()).filter(|v| v.len() == 4) {
        let started = matches!(click_at(&f.hits, m.picking(), v[0], v[1]), Some(Act::FocusTerm(_))) && term_sel_down(&mut m, v[0], v[1]);
        term_sel_move(&mut m, v[2], v[3]); term_sel_up(&mut m);
        println!("tdrag started={started} selected={}", term_selected(&m).is_some());
        println!("tdrag-text={}", term_selected(&m).map(|_| m.tsel_text.clone()).unwrap_or_default().replace('\n', "\\n"));
        for seg in get("--tkeys").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
            let Focus::Term(tid) = m.focus else { println!("tkeys {seg}: no pane focused"); continue };
            if let Some((shift, n)) = seg.strip_prefix("wheel:").map(|n| (false, n)).or_else(|| seg.strip_prefix("shift-wheel:").map(|n| (true, n))) { turn(&mut m, v[0], v[1], n.parse().unwrap_or(0.0), shift); println!("tkeys {seg}: selected={}", term_selected(&m).is_some()); continue; }
            let (seg2, repeat) = seg.strip_prefix("repeat:").map_or((seg, false), |s| (s, true));
            let mut sent: Vec<u8> = vec![];
            if let Some(t) = seg2.strip_prefix("type:") { for c in t.replace("\\r", "\r").chars() { m.eat_char = None; sent.extend(term_char(&mut m, c).unwrap_or_default()); } }
            else if seg2 == "Ctrl+C" || seg2 == "Ctrl+Shift+C" {
                m.eat_char = None;
                if let Some(t) = term_copy_key(&mut m, VIRTUAL_KEY(b'C' as u16), true, false, seg2.contains("Shift"), repeat) { m.eat_char = Some('\u{3}'); if let Some(t) = t { set_clipboard(HWND(null_mut()), &t); } }
                sent.extend(term_char(&mut m, '\u{3}').unwrap_or_default());
            } else { println!("tkeys unknown: {seg}"); continue; }
            if !sent.is_empty() { let _ = req(json!({"cmd":"term_in","tid":tid,"data":b64enc(&sent)})); }
            println!("tkeys {seg}: sent={:?} selected={} {}", String::from_utf8_lossy(&sent), term_selected(&m).is_some(), pos(&m, tid));
        }
        println!("tdrag-clip={}", unsafe { clipboard_text(HWND(null_mut())) }.unwrap_or_default().replace('\n', "\\n"));
        f.hits.clear(); f.rail = None;
        let (s, zm) = (m.z(), zoom_mtx(m.z()));
        rt.BeginDraw(); if s != 1.0 { rt.SetTransform(&zm); } f.draw(&m, w as f32 / s, h as f32 / s); rt.EndDraw(None, None).unwrap();
    }
    if args.iter().any(|a| a == "--dump-tareas") { TAREAS.with(|a| for a in a.borrow().iter() { println!("tarea tid={} x={:.0} y={:.0} r={:.0} b={:.0} cw={} ch={}", a.0, a.1, a.2, a.3, a.4, a.5, a.6); }); }
    // --dump-block: the command blocks the UI holds and which one is shown (3.17), for E2E; printed again after --click
    let dump_block = |m: &Model| for (tid, t) in &m.terms { println!("blocks tid={tid} count={} view={}", t.blocks.len(), t.view.map(|i| (i + 1).to_string()).unwrap_or("live".into()));
        if let Some(b) = t.view.and_then(|i| t.blocks.get(i)) { println!("block-view tid={tid} n={} exit={:?} cmd={} | {}", b.n, b.exit, b.cmd, b.output.lines().next().unwrap_or("")); } };
    if args.iter().any(|a| a == "--dump-block") { dump_block(&m); }
    // --dump-arch: what the archive screen holds (3.4): the search result, how many rows fit this height, where the shown window is,
    // any host error, and the opened record. Printed again after --click so a scrolled row's details can be asserted too.
    let dump_arch = |m: &Model| { if let Some(a) = &m.arch {
        println!("arch q={:?} count={} sel={:?} top={} rows={}", a.q, a.items.len(), a.sel.map(|i| i + 1), a.top, arch_rows_fit(h as f32));
        for i in 0..a.items.len() { println!("arch-row {} | {} | {} | {}", i + 1, a.field(i, "ended"), a.field(i, "title"), a.field(i, "cwd")); }
        if let Some(e) = &a.err { println!("arch-err {}", e.replace(' ', "_")); } // 3.13: an unreachable host is told apart from an empty archive
        if let Some(i) = a.sel { println!("arch-detail title={} | cwd={} | prompt={} | summary={} | links={}", a.field(i, "title"), a.field(i, "cwd"),
            a.field(i, "first_prompt").replace('\n', " "), a.field(i, "summary"), a.items[i]["links"].as_array().map(|l| l.len()).unwrap_or(0)); } } };
    if args.iter().any(|a| a == "--dump-arch") { dump_arch(&m); }
    // --dump-arch-side (prod39): what the session pane's archive section holds - whether it is expanded, every record it keeps
    // (the list has no cap), its height and the scroll that reaches the last row, and one line per record. Printed again after --click.
    let dump_arch_side = |m: &Model| { println!("arch-side open={} count={} section_h={:.0} max_scroll={:.0}", m.arch_open as u8, m.arch_items.len(), arch_side_h(m), side_geom(m, h as f32).1);
        if m.arch_open { for i in 0..m.arch_items.len() { println!("arch-side-line {} | {} | {}", i + 1, jstr(&m.arch_items[i]["ended"]).get(5..10).unwrap_or("").replace('-', "/"), hachiware::mask::mask(&jstr(&m.arch_items[i]["title"]))); } } };
    if args.iter().any(|a| a == "--dump-arch-side") { dump_arch_side(&m); }
    // --dump-board (prod59): the mode, the drawer, the scroll (and how far it can go at this width), the setting, and which session ids sit in each lane. Printed again after --click.
    let dump_board = |m: &Model| { let vw = board_view_w(m, w as f32); println!("board pin={} pinned={} view_w={:.0} max_scroll={:.0}", m.board_pin as u8, board_pinned(m) as u8, vw, board_max_scroll(vw)); println!("board on={} drawer={} cur={} scroll={:.0} outside_close={} content_w={:.0}", m.board as u8, m.board_drawer as u8, m.cur.map(|c| c.to_string()).unwrap_or("-".into()), m.board_scroll.clamp(0.0, board_max_scroll(vw)), m.cfg["board_outside_close"].as_bool().unwrap_or(true) as u8, board_content_w());
        for (i, ids) in board_cols(m).iter().enumerate() { println!("board-col {} {} | {}", i + 1, BOARD_NAMES[i], ids.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")); } };
    if args.iter().any(|a| a == "--dump-board") { dump_board(&m); }
    // --dump-anim: what the window's timer logic decides for this exact state (the 0-fps rule): wake=none means NO timer and NO paint until an event arrives
    if args.iter().any(|a| a == "--dump-anim") { let i = anim_in(&m, th.dot, now_ms()); let w = anim::next_wake(m.scene, &i);
        println!("anim: scene={} wake={} running={} approval={} ripple_ms={} stretch_ms={} idle_ms={} mascot={}", m.scene.name(), w.map(|x| x.to_string()).unwrap_or("none".into()), i.running, i.approval, i.ripple_left_ms, i.stretch_left_ms, i.idle_ms.min(999999), i.mascot_shown); }
    // prod23: --dump-ime = where the IME composition window will be put (the focused input's caret); --dump-pose = the one cat's pose, its frames over a second, the words on its hover
    if args.iter().any(|a| a == "--dump-ime") { println!("ime: {} {} focus={}", f.ime.0, f.ime.1, match m.focus { Focus::Chat => "chat".to_string(), Focus::Term(t) => format!("term {t}") }); }
    if args.iter().any(|a| a == "--dump-pose") { let pose = mascot_pose(&m, m.scene, now_ms()); let tail = if pose == Pose::Watch && m.scene.moves() { m.tail.x.round().clamp(-2.0, 2.0) as i32 } else { 0 };
        let mut frames = std::collections::HashSet::new(); for k in 0..64u64 { frames.insert(anim::sprite_at(pose, tail, if m.scene.moves() { k } else { 0 })); }
        println!("mascot: pose={:?} distinct_frames={} tip={}", pose, frames.len(), mascot_state_text(&m)); }
    // --dump-ctx: the context gauge + forecast rows the status panel shows (E2E)
    if args.iter().any(|a| a == "--dump-ctx") { for s in m.sessions.values() { let e = &m.usage["ctx"][s.id.to_string()]; println!("ctx {} tokens={} max={} cols={} models={}", s.id, e["tokens"].as_u64().unwrap_or(0), e["max"].as_u64().unwrap_or(200000), anim::gauge_cols(e["tokens"].as_u64().unwrap_or(0), e["max"].as_u64().unwrap_or(200000), 9), e["models"].as_array().map(|a| a.len()).unwrap_or(0)); }
        println!("split w5={} w7={} f5cap={} f5eta={}", m.usage["split"]["w5"], m.usage["split"]["w7"], m.usage["f5"]["cap"], m.usage["f5"]["eta"]); }
    if args.iter().any(|a| a == "--dump-scroll") { if let Some(s) = m.cur.and_then(|c| m.sessions.get(&c)) { println!("scroll {}", s.scroll as i64); } println!("rail {}", f.rail.as_ref().map(|r| format!("turns={} total={} view={}", r.starts.len(), r.total as i64, r.view as i64)).unwrap_or("none".into())); }
    // --dump-usage (prod21): the sidebar block is shapes now. Print each gauge's model (no formatted token text on the
    // face) and the hover text, so E2E can assert both the shape and that the numbers exist only in the tooltip.
    if args.iter().any(|a| a == "--dump-usage") {
        for g in usage_gauges(&m.usage) {
            // prod38: scale = the denominator in use; cap = a limit actually observed at a stop (none = calibrated default)
            println!("usage: gauge label={} used={} scale={} cols={}/20 units={}/60 marker={} cap={}", g.label, g.used, g.scale,
                anim::gauge_cols(g.used, g.scale, 20), anim::gauge_units(g.used, g.scale, 20, 3), usage_marker(&g).map(|p| format!("{p:.2}")).unwrap_or("none".into()),
                g.cap.map(|c| c.to_string()).unwrap_or("none".into()));
        }
        if let Some(t) = usage_tip(&m.usage) { for l in t.lines() { println!("usage-tip: {l}"); } }
        for (i, g) in usage_gauges(&m.usage).iter().enumerate() { println!("usage-bar-tip {i}: {}", usage_pct(g)); }
    }
    // --dump-sidebar: what the sidebar rows say (3.9 ring flag, 3.10 meta line + latest notification), for E2E
    if args.iter().any(|a| a == "--dump-sidebar") { for s in m.sessions.values() { println!("side {} ring={} | {} | 通知 {}", s.id, s.unread > 0, sidebar_meta(s), s.last_note); } }
    // --dump-head (prod24): separates what the HOST holds on the session (raw) from what the header would PAINT (drawn).
    // An advisor-omitted session must always paint nothing; other notices still pass through exactly as drawn.
    if args.iter().any(|a| a == "--dump-head") { match m.cur.and_then(|c| m.sessions.get(&c)) {
        Some(s) => { let d = head_note(&s.note); println!("head: raw_len={} drawn_len={}{}", s.note.chars().count(), d.map(|x| x.chars().count()).unwrap_or(0), d.map(|x| format!(" text={}", x)).unwrap_or_else(|| "".into())); }
        None => println!("head: none raw_len=0 drawn_len=0"), } }
    // --dump-hits: the window E2E needs exact click points, and they depend on the size/DPI of the real window.
    if args.iter().any(|a| a == "--dump-hits") {
        for hh in &f.hits { println!("hit {} {} {} {} {}", hh.r.left as i32, hh.r.top as i32, hh.r.right as i32, hh.r.bottom as i32, act_label(&hh.a)); }
    }
    let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, null()).unwrap();
    let stream = wic.CreateStream().unwrap();
    let wpath: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    stream.InitializeFromFilename(PCWSTR(wpath.as_ptr()), 0x40000000).unwrap();
    enc.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
    let mut frame = None; enc.CreateNewFrame(&mut frame, null_mut()).unwrap();
    let frame = frame.unwrap();
    frame.Initialize(None).unwrap(); frame.SetSize(w, h).unwrap();
    let mut pf = GUID_WICPixelFormat32bppBGRA; frame.SetPixelFormat(&mut pf).unwrap();
    frame.WriteSource(&bmp, null()).unwrap(); frame.Commit().unwrap(); enc.Commit().unwrap();
    let mut pmc = windows::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS::default();
    windows::Win32::System::ProcessStatus::GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut pmc, std::mem::size_of_val(&pmc) as u32).unwrap();
    println!("wrote {path} ({w}x{h}); ui working set {:.1} MB", pmc.WorkingSetSize as f64 / 1048576.0);
    // --click x,y runs what a real click at that point would run (same hit_at + do_act as the window's WM_LBUTTONDOWN),
    // then lets the background worker deliver it to the host before exiting. That way the × path is testable with no desktop.
    if let Some((x, y)) = get("--click").and_then(|s| s.split_once(',').and_then(|(a, b)| a.trim().parse::<f32>().ok().zip(b.trim().parse::<f32>().ok()))) {
        let hits = std::mem::take(&mut f.hits); let rail = f.rail.take();
        drop(f);
        match click_at(&hits, m.picking(), x, y) {
            Some(a) => {
                let label = act_label(&a);
                let mut app = App { theme: th.clone(), theme_idx: 0, g, m, rt: None, hits, ime: (0, 0), hi_surrogate: 0, sent_sizes: Default::default(), hover: None, pressed: None, tme_armed: false, rail, timer_ms: 0, last_phase: 0, last_tail: 0, border_on: true, edge: None };
                spawn_bg_worker();
                println!("click ({x:.0},{y:.0}) -> {label}");
                do_act(&mut app, HWND(std::ptr::null_mut()), a);
                if let Some(t) = get("--set-type") { if let Some(st) = app.m.set.as_mut() { st.buf.clear(); } for ch in t.chars().chain(Some('\r')) { unsafe { settings_char(&mut app, HWND(std::ptr::null_mut()), ch); } } } // prod139: type into the field the click opened, through the window's own settings_char (Enter saves)
                if args.iter().any(|a| a == "--dump-state") { dump_state(&app.m, "click"); } // prod96: what the click's action left behind
                if args.iter().any(|a| a == "--dump-p20") { let s = app.m.cur.and_then(|c| app.m.sessions.get(&c)); println!("after click: set={} edit={:?} menu={} model={} effort={} optpick={:?}", app.m.set.is_some(), app.m.set.as_ref().and_then(|s| s.edit), app.m.menu.is_some(), s.map(|s| s.model.as_str()).unwrap_or("-"), s.map(|s| s.effort.as_str()).unwrap_or("-"), app.m.optpick); }
                if args.iter().any(|a| a == "--dump-clip") { println!("after click: clip={}", unsafe { clipboard_text(HWND(std::ptr::null_mut())) }.unwrap_or_default().replace('\n', "\\n")); } // prod116: what a code-block copy put there
                if args.iter().any(|a| a == "--dump-mic") { println!("after click: mic={:?} ask={} copied={} clip={} notice={} input={}", app.m.mic, app.m.ask_fetch, app.m.copied == app.m.notice && !app.m.notice.is_empty(), unsafe { clipboard_text(HWND(std::ptr::null_mut())) }.unwrap_or_default().replace('\n', "|"), app.m.notice, app.m.cur.and_then(|c| app.m.sessions.get(&c)).map(|s| s.ed.text.as_str()).unwrap_or("")); } // prod60
                if args.iter().any(|a| a == "--dump-block") { println!("after click:"); dump_block(&app.m); }
                if args.iter().any(|a| a == "--dump-scroll") { println!("after click: scroll {} panel={} scene={}", app.m.cur.and_then(|c| app.m.sessions.get(&c)).map(|s| s.scroll as i64).unwrap_or(-1), app.m.panel, app.m.scene.name()); if let Some(a) = &app.m.arch { println!("after click: dscroll {}", a.dscroll as i64); } }
                if args.iter().any(|a| a == "--dump-arch") { println!("after click:"); dump_arch(&app.m); } // 3.4: a row click opens that record, and the screen shows it
                if args.iter().any(|a| a == "--dump-board") { println!("after click:"); dump_board(&app.m); }
                if args.iter().any(|a| a == "--dump-arch-side") { println!("after click:"); dump_arch_side(&app.m); } // prod39: a toggle click expands / collapses; a row click opens the record's detail
                std::thread::sleep(std::time::Duration::from_millis(get("--settle").and_then(|s| s.parse().ok()).unwrap_or(900u64))); // the worker must get the request out before we exit (--settle MS: a longer wait for a multi-step job such as 確認済み)
                // prod79: a send runs through the window's own path (send_chat -> the background worker). What the box holds afterwards
                // is what a window would show: empty when the host resumed and delivered, the SAME text back when it refused.
                if args.iter().any(|a| a == "--dump-input") {
                    for l in Q.lock().unwrap().drain(..) { if let Ok(v) = serde_json::from_str::<Value>(&l) { apply(&mut app.m, &v); } }
                    let s = app.m.cur.and_then(|c| app.m.sessions.get(&c));
                    println!("after click: input={} notice={} state={}", s.map(|s| s.ed.text.replace('\n', " | ")).unwrap_or_default(), app.m.notice, s.map(|s| s.state.as_str()).unwrap_or("-"));
                }
            }
            None => println!("click ({x:.0},{y:.0}) -> no hit"),
        }
    } else if let Some(d) = get("--alt").and_then(|s| s.parse::<i32>().ok()) { // Alt+Up (-1) / Alt+Down (1) through the very rail_step the window's WM_SYSKEYDOWN calls
        let hits = std::mem::take(&mut f.hits); let rail = f.rail.take(); drop(f);
        let mut app = App { theme: th.clone(), theme_idx: 0, g, m, rt: None, hits, ime: (0, 0), hi_surrogate: 0, sent_sizes: Default::default(), hover: None, pressed: None, tme_armed: false, rail, timer_ms: 0, last_phase: 0, last_tail: 0, border_on: true, edge: None };
        let used = rail_step(&mut app, d);
        println!("alt {d}: used={used} scroll={} dscroll={}", app.m.cur.and_then(|c| app.m.sessions.get(&c)).map(|s| s.scroll as i64).unwrap_or(-1), app.m.arch.as_ref().map(|a| a.dscroll as i64).unwrap_or(-1));
    }
}

// ------------------------------------------------------------------ component sheet (design proposals; no host needed)
unsafe fn sheet_mode(args: &[String]) {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let path = get("--sheet").unwrap_or_else(|| "sheet.png".into());
    let th = theme(&get("--theme").unwrap_or_default());
    let concept = if th.dot { "D(既定): ドット絵風味。黒地に白いドットの輪郭だけ（塗りなし・発光なし）。本文は通常書体。ボタンはドット絵アイコン、状態ランプはドット柄（●実行中＝塗り円 / ◇入力待ち＝菱形 / ◆承認待ち＝塗り菱形 / ○完了＝輪 / ▲エラー）" } else if th.mono { "H(既定): ハチワレ＝白黒の毛柄。黒地・白文字・明度の階段だけで構成（T3 Code 的）。状態は色でなく形（●◇◆○▲）と反転チップで区別。主ボタンは白塗り" } else { match th.look {
        Look::Current => "現行: 暖色インク＋ミント。細線の枠、角丸5〜8px、丸いトグル",
        Look::Soft => "A: 明るい和紙色。輪郭を消して面の明るさ差と影で区切る。角は大きく丸め、ボタンはピル型、トグルは Material 3 の 52x32",
        Look::Brutal => "B: 暗色＋酸性ライム。2px の太い輪郭と、ずらした硬い影。角はほぼ直角、トグルは角形スロット＋四角いつまみ＋ON/OFF文字",
        Look::Gilt => "G(既定): T3 Code の構造（黒に近い地・8%白の細線・8px角・736px列）＋Hermes の温かさ（クリーム文字・琥珀の枠線とグロー・粒子）。トグルは小型ピル、選択は細い琥珀のピル印",
        Look::Frame => "C: 蛍光管の琥珀。角を面取りし、細線＋角ブラケットで囲む。トグルは目盛り付きスロット、状態は発光",
    } };
    let (w, h) = (1280u32, 792u32);
    CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
    let g = G::new();
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
    let bmp = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap();
    let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, ..Default::default() };
    let rt: ID2D1RenderTarget = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props).unwrap().cast().unwrap();
    let br = rt.CreateSolidColorBrush(&rgb(th.text), None).unwrap();
    let mut f = Frame { th: &th, g: &g, rt: &rt, br, hits: vec![], ime: (0, 0), caret: Default::default(), term_want: vec![], chrome: Chrome::default(), scene: Scene::Normal, now: now_ms(), rail: None, usage_r: None };
    rt.BeginDraw(); if args.iter().any(|a| a == "--p19") { f.draw_p19_sheet(w as f32, h as f32) } else { f.draw_sheet(w as f32, h as f32, concept) } rt.EndDraw(None, None).unwrap();
    let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, null()).unwrap();
    let stream = wic.CreateStream().unwrap();
    let wpath: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    stream.InitializeFromFilename(PCWSTR(wpath.as_ptr()), 0x40000000).unwrap();
    enc.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
    let mut frame = None; enc.CreateNewFrame(&mut frame, null_mut()).unwrap();
    let frame = frame.unwrap();
    frame.Initialize(None).unwrap(); frame.SetSize(w, h).unwrap();
    let mut pf = GUID_WICPixelFormat32bppBGRA; frame.SetPixelFormat(&mut pf).unwrap();
    frame.WriteSource(&bmp, null()).unwrap(); frame.Commit().unwrap(); enc.Commit().unwrap();
    println!("wrote {path} ({w}x{h}) theme={}", th.name);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--voice-download") { let k = args.iter().position(|a| a == "--voice-kind").and_then(|i| args.get(i + 1)).map_or(hachiware::voice::Kind::Light, |v| hachiware::voice::Kind::from_cfg(v)); println!("voice-download: {:?} -> {}", hachiware::voice::download_model(k, &mic_model_dir(k)), mic_model_dir(k).display()); return; } // prod60: the real first-use fetch, with no window and no dialog (scratch HACHIWARE_HOME in the e2e)
    unsafe { if args.iter().any(|a| a == "--sheet") { sheet_mode(&args) } else if args.iter().any(|a| a == "--png") { png_mode(&args) } else { window() } }
}

#[cfg(test)]
mod model_ledger_tests { // prod8b/prod8c regressions for the model's books (no host needed; drawing is untouched)
    use super::*;

    static Q_TEST: Mutex<()> = Mutex::new(()); // prod8c: a couple of tests clear the GLOBAL Q, so they hold this lock
    // across their whole run - that serializes them against any other Q-touching test instead of racing it. A proper
    // per-test queue would be cleaner; recorded as future work rather than restructuring the binary now.

    fn model_with_term(sid: u32, tid: u32) -> Model {
        let mut m = Model::new();
        m.sessions.entry(sid).or_default().terms.push(tid);
        m.terms.insert(tid, TermUi { sid, term: Term::new(80, 24), blocks: vec![], view: None });
        m.focus = Focus::Term(tid);
        m
    }

    #[test]
    fn drop_pane_clears_the_session_term_list_too() {
        let mut m = model_with_term(3, 7);
        drop_pane(&mut m, 7);
        assert!(m.terms.is_empty());
        assert_eq!(m.sessions[&3].terms, Vec::<u32>::new()); // both books agree with the screen now
        assert!(m.focus == Focus::Chat);
    }

    #[test]
    fn drop_pane_twice_changes_nothing_and_keeps_other_terms() {
        let mut m = model_with_term(3, 7); // a second × on an already-gone pane must not disturb siblings
        m.sessions.entry(3).or_default().terms.push(8);
        m.terms.insert(8, TermUi { sid: 3, term: Term::new(80, 24), blocks: vec![], view: None });
        drop_pane(&mut m, 7); drop_pane(&mut m, 7);
        assert!(m.terms.contains_key(&8));
        assert_eq!(m.sessions[&3].terms, vec![8]);
    }

    #[test]
    fn restore_draft_refills_only_an_empty_box() {
        let mut m = Model::new();
        m.sessions.entry(4).or_default().send_gen = 1; // one send happened: a reply tagged gen 1 belongs to it
        apply(&mut m, &json!({"ev":"restore_draft","sid":4,"gen":1,"text":"送信に失敗した下書き"}));
        assert_eq!(m.sessions[&4].ed.text, "送信に失敗した下書き"); // the draft comes back after a failed send
        apply(&mut m, &json!({"ev":"restore_draft","sid":4,"gen":1,"text":"別の失敗送信"}));
        assert_eq!(m.sessions[&4].ed.text, "送信に失敗した下書き"); // never overwrite text typed since the failure
        apply(&mut m, &json!({"ev":"restore_draft","sid":99,"gen":1,"text":"x"})); // unknown sid: nothing happens, no panic
    }

    #[test]
    fn restore_draft_of_an_older_send_does_not_refill_a_box_a_newer_send_owns() {
        let mut m = Model::new();
        m.sessions.entry(4).or_default().send_gen = 2; // a second send went out (send_chat bumps it) while the first
        // failure's reply was still on its way - prod8c: that OLD draft must not reappear over the newer ownership
        apply(&mut m, &json!({"ev":"restore_draft","sid":4,"gen":1,"text":"古い失敗送信の下書き"}));
        assert!(m.sessions[&4].ed.text.is_empty());
        apply(&mut m, &json!({"ev":"restore_draft","sid":4,"gen":2,"text":"今度の失敗送信の下書き"}));
        assert_eq!(m.sessions[&4].ed.text, "今度の失敗送信の下書き"); // only the CURRENT generation's own draft comes back
    }

    #[test]
    fn keep_draft_covers_send_failures_only() {
        let _g = Q_TEST.lock().unwrap(); // serialized against every other test that clears Q (see note above)
        Q.lock().unwrap().clear();
        keep_draft(&json!({"cmd":"send","sid":4,"text":"消えたら困る本文","gen":3}));
        let got: Vec<Value> = Q.lock().unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
        assert!(got.iter().any(|v| v["ev"] == "restore_draft" && v["sid"] == 4u64 && v["text"] == "消えたら困る本文" && v["gen"] == 3u64)); // the generation rides along; apply() refills only the newest one
        Q.lock().unwrap().clear();
        keep_draft(&json!({"cmd":"send","sid":4,"text":"世代の無い要求"})); // prod8c: no gen on the request -> NOTHING requeues (send_chat always tags one)
        assert!(Q.lock().unwrap().is_empty());
        Q.lock().unwrap().clear();
        keep_draft(&json!({"cmd":"kill","sid":4})); // other commands keep their plain notice and no draft event
        assert!(Q.lock().unwrap().is_empty());
    }

    // --- prod8c regressions (these two FAIL against the pre-fix code on purpose: they state the new rules)
    #[test]
    fn drop_pane_scrubs_session_lists_even_when_the_pane_is_already_gone() {
        let mut m = Model::new();
        m.sessions.entry(3).or_default().terms.push(9); // no pane anywhere: term_open never arrived, or it died first
        drop_pane(&mut m, 9);
        assert!(m.terms.is_empty());
        assert_eq!(m.sessions[&3].terms, Vec::<u32>::new()); // prod8c: the session-side list must lose the id too
    }

    #[test]
    fn restore_draft_without_sid_does_nothing() {
        let mut m = Model::new();
        m.sessions.entry(0).or_default(); // pre-fix code mapped a missing sid to 0 and refilled THAT box
        apply(&mut m, &json!({"ev":"restore_draft","text":"sid のない復元イベント"}));
        assert!(m.sessions[&0].ed.text.is_empty()); // keep_draft always attaches a sid; an event without one acts on nobody
    }
}

// ------------------------------------------------------------------ prod9: the integrated title bar. These tests pin the THREE things
// that silently break in frameless implementations: divergent button rects (draw vs hit-test vs flyout),
// cells losing their right-edge flush, and buttons acting where they were not pressed. ONE geometry (cap_cells)
// feeds all three here, exactly as it feeds draw_chrome + WM_NCHITTEST + the hits table in the real window.
#[cfg(test)]
mod chrome_tests {
    #[test] fn font_resolution_order() { // prod32: env > settings (only if installed) > default
        let has = |n: &str| n == "Yu Gothic UI";
        assert_eq!(resolve_font(Some("Meiryo".into()), "Yu Gothic UI", "UDEV Gothic", &has), "Meiryo");
        assert_eq!(resolve_font(None, "Yu Gothic UI", "UDEV Gothic", &has), "Yu Gothic UI");
        assert_eq!(resolve_font(None, "No Such Font", "UDEV Gothic", &has), "UDEV Gothic");
        assert_eq!(resolve_font(Some(String::new()), "", "Consolas", &has), "Consolas");
    }
    use super::*;

    #[test]
    fn caption_cells_tile_right_with_no_gap_no_overlap_and_flush_edge() {
        let c = cap_cells(1360.0);
        assert_eq!(c[0].right, c[1].left); // min | max share a border - no dead pixel between them...
        assert_eq!(c[1].right, c[2].left); // ...which is what the snap flyout quietly dies of when rects drift
        assert_eq!(c[2].right, 1360.0); // close sits flush to the right edge like Windows' own buttons
        assert!(c[0].left > 1360.0 - 3.0 * CELL_W - 1.0); // three cells only; never reaches into the brand area
        for cell in &c { assert_eq!(cell.top, 0.0); assert_eq!(cell.bottom, BAR_H); } // full bar height, edge to edge
        assert_eq!(c[0].left, 1360.0 - 3.0 * CELL_W); // left to right order stays min | max | close (Windows' order)
    }

    #[test]
    fn window_button_hits_resolve_through_the_same_hit_at_the_window_uses() {
        let c = cap_cells(1360.0);
        let hits = vec![Hit { r: c[0], a: Act::WinMin }, Hit { r: c[1], a: Act::WinMax }, Hit { r: c[2], a: Act::WinClose }];
        let mid = |i: usize| ((c[i].left + c[i].right) / 2.0, BAR_H / 2.0);
        assert_eq!(act_label(&hit_at(&hits, mid(2).0, mid(2).1).unwrap()), "win_close"); // the E2E asserts these labels and clicks these points
        assert_eq!(act_label(&hit_at(&hits, mid(1).0, mid(1).1).unwrap()), "win_max");
        assert_eq!(act_label(&hit_at(&hits, mid(0).0, mid(0).1).unwrap()), "win_min");
        assert!(hit_at(&hits, c[0].left - 1.0, BAR_H / 2.0).is_none()); // just left of min is bar body (drag), not a button
        assert!(hit_at(&hits, c[2].right - 0.5, BAR_H / 2.0).is_some()); // the last pixel of close still belongs to close
        assert!(hit_at(&hits, mid(2).0, BAR_H + 5.0).is_none()); // below the bar is content again - never the buttons' row
    }

    #[test]
    fn action_labels_are_stable_strings_for_the_scripts() {
        assert_eq!(act_label(&Act::JumpUnread), "jump_unread");
        assert_eq!(act_label(&Act::WinMin), "win_min"); // scripts grep these in --dump-hits / --click output; renaming breaks them silently
        assert_eq!(act_label(&Act::WinMax), "win_max");
        assert_eq!(act_label(&Act::WinClose), "win_close");
        assert_eq!(act_label(&Act::MdCopy(2, 1, 0)), "md_copy 2 1 0"); // prod116
    }

    #[test]
    fn code_copy_takes_only_the_fence_body() { // prod116: no ``` lines, no language name, never a half-streamed fence
        let mut s = Sess::default();
        s.blocks.push(Blk::Asst("前\n```rust\nlet x = 1;\n```\n後".into()));
        assert_eq!(fence_text(&s, 0, 0).as_deref(), Some("let x = 1;"));
        assert!(fence_text(&s, 0, 1).is_none());
        s.partial = "```\nopen".into();
        assert!(fence_text(&s, 1, 0).is_none());
        s.partial = "```\na\n```".into();
        assert_eq!(fence_text(&s, 1, 0).as_deref(), Some("a"));
    }

    #[test]
    fn lparam_splits_into_signed_16_bit_halves() {
        let mk = |x: i32, y: i32| LPARAM((((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF)) as isize);
        for (x, y) in [(0, 0), (700, 400), (1359, 839), (-5, 30), (30, -5), (-1920, 1080)] { let p = lp_point(mk(x, y)); assert_eq!((p.x, p.y), (x, y)); }
    }

    #[test]
    fn nc_hit_grid_only_edges_resize() { // prod9b: the whole window answered resize; sweep a grid so that cannot recur
        let (ww, whh, g, gy) = (1360, 840, 8, 8);
        let is_rz = |c: isize| (HT_LEFT..=HT_BOTTOMRIGHT).contains(&c);
        let mut interior = 0;
        for y in (0..whh).step_by(4) { for x in (0..ww).step_by(4) {
            let c = nc_hit(x, y, ww, whh, false, g, gy);
            let edge = x < g || x >= ww - g || y < gy || y >= whh - gy;
            assert_eq!(is_rz(c), edge, "({x},{y}) -> {c}");
            if !edge { interior += 1; if y >= BAR_H as i32 { assert_eq!(c, HT_CLIENT, "({x},{y})"); } }
        } }
        assert!(interior > 10000);
        assert_eq!(nc_hit(700, 400, ww, whh, false, g, gy), HT_CLIENT);
        assert_eq!(nc_hit(0, 0, ww, whh, false, g, gy), HT_TOPLEFT);
        assert_eq!(nc_hit(ww - 1, whh - 1, ww, whh, false, g, gy), HT_BOTTOMRIGHT);
        assert_eq!(nc_hit(0, 400, ww, whh, false, g, gy), HT_LEFT);
        assert_eq!(nc_hit(700, whh - 1, ww, whh, false, g, gy), HT_BOTTOM);
        assert_eq!(nc_hit(400, 20, ww, whh, false, g, gy), HT_CAPTION);
        assert_eq!(nc_hit(ww - 23, 20, ww, whh, false, g, gy), HT_CLOSE);
        assert_eq!(nc_hit(ww - 69, 20, ww, whh, false, g, gy), HT_MAXB);
        assert_eq!(nc_reply(HT_MAXB), HT_CLIENT); assert_eq!(nc_reply(HT_MINB), HT_MINB); assert_eq!(nc_reply(HT_CLOSE), HT_CLOSE); assert_eq!(nc_reply(HT_CAPTION), HT_CAPTION); // prod35
        // a click on the maximize cell reaches do_act as win_max through the same hit table the window uses
        let hits = vec![Hit { r: cap_cells(ww as f32)[1], a: Act::WinMax }]; let c = cap_cells(ww as f32)[1];
        assert_eq!(act_label(&click_at(&hits, false, (c.left + c.right) / 2.0, BAR_H / 2.0).unwrap()), "win_max");
        assert_eq!(nc_hit(ww - 115, 20, ww, whh, false, g, gy), HT_MINB);
        for y in (0..whh).step_by(4) { for x in (0..ww).step_by(4) { assert!(!is_rz(nc_hit(x, y, ww, whh, true, g, gy))); } } // zoomed: no band at all
    }
}

#[cfg(test)]
mod usage_view_tests { // 3.8: the UI only formats what the host aggregated
    use super::*;
    #[test]
    fn token_and_span_formats() {
        assert_eq!((fmt_tok(950).as_str(), fmt_tok(34509).as_str(), fmt_tok(2_300_000).as_str()), ("950", "34.5k", "2.3M"));
        assert_eq!((fmt_span(30).as_str(), fmt_span(117000).as_str(), fmt_span(2700).as_str()), ("<1m", "32h30m", "45m"));
    }
    #[test]
    fn panel_is_context_only_and_usage_is_sidebar_only() {
        let mut m = Model::new(); let mut se = Sess::default(); se.id = 1; se.name = "本制作".into(); m.sessions.insert(1, se);
        m.usage = json!({"w5":{"total":5},"w7":{"total":7},"f5":{"cap":9,"eta":99999,"reaches":true},"f7":{"cap":null,"eta":null},"at":1,"split":{"w5":{"main":1,"sub":2},"w7":{"main":1,"sub":2}},
            "ctx":{"1":{"tokens":90200,"max":1000000,"model":"claude-sonnet-5-5","models":[{"model":"claude-sonnet-5-5","main":5,"sub":0}]}}});
        let p = panel_rows(&m, &m.sessions[&1]).join("\n");
        assert!(p.contains("90.2k / 1.0M（9%）") && p.contains("モデル別") && p.contains("主 5 / サブ 0"), "{p}");
        for w in ["5時間枠", "週間枠", "尽きる", "予測", "使用量"] { assert!(!p.contains(w), "usage leaked into the panel: {w}"); }
    }
    fn sample() -> Value {
        json!({"at":1000,"w5":{"in":10,"out":100,"cache_w":1000,"cache_r":10000,"total":11110},
            "w7":{"in":15,"out":150,"cache_w":1500,"cache_r":15000,"total":16665},
            "f5":{"cap":null,"eta":null,"reaches":false},"f7":{"cap":null,"eta":null,"reaches":false},
            "split":{"w5":{"main":11110,"sub":0},"w7":{"main":16665,"sub":0}}})
    }
    #[test]
    fn gauges_use_each_windows_calibrated_ceiling_until_a_cap_is_observed() {
        let gs = usage_gauges(&sample());
        assert_eq!(gs.len(), 2);
        assert_eq!((gs[0].used, gs[0].scale, gs[0].cap), (11110, 41_500_000, None)); // 5 h: its own ceiling
        assert_eq!((gs[1].used, gs[1].scale, gs[1].cap), (16665, 576_000_000, None)); // week: its own ceiling
        assert_ne!(gs[0].scale, gs[1].scale, "prod38: no shared ceiling");
        // a limit observed at a real stop wins over the calibrated default, window by window
        let mut u = sample(); u["f5"] = json!({"cap":20000,"eta":null,"reaches":false});
        let gs = usage_gauges(&u);
        assert_eq!((gs[0].scale, gs[0].cap), (20000, Some(20000)));
        assert_eq!(gs[1].scale, 576_000_000, "the other window keeps its default");
        assert!(usage_gauges(&Value::Null).is_empty());
    }
    #[test]
    fn the_face_is_shape_only_and_the_tip_carries_the_numbers() { // prod21: no token figures may sit on the sidebar face
        let gs = usage_gauges(&sample());
        for g in &gs {
            let face = format!("gauge label={} used={} scale={} cols={}/20", g.label, g.used, g.scale, anim::gauge_cols(g.used, g.scale, 20));
            assert!(!face.contains('計') && !face.contains(&fmt_tok(g.used)), "figure leaked onto the face: {face}");
        }
        let gs = usage_gauges(&sample()); // prod48: the hover is the percentage and nothing else
        assert_eq!(usage_pct(&gs[0]), "<1%"); // 11,110 of the 41.5M denominator
        let tip = usage_tip(&sample()).unwrap(); assert_eq!(tip, "5時間 <1%
週間 <1%");
        for w in ["合計", "上限", "内訳", "予測", "目盛り", "主 "] { assert!(!tip.contains(w), "{w} leaked into the hover: {tip}"); }
        let mut g = gs[0].clone_for_test(); g.used = 20_750_000; g.scale = 41_500_000; assert_eq!(usage_pct(&g), "50%"); g.used = 62_258_711; assert_eq!(usage_pct(&g), "150%"); g.used = 0; assert_eq!(usage_pct(&g), "0%");
        let mut o = sample(); o["off"] = json!({"w5":{"pct":37.0},"w7":{"pct":12.4}}); // prod58: official percentages win over the local tally
        let og = usage_gauges(&o); assert_eq!((usage_pct(&og[0]), usage_pct(&og[1])), ("37%".to_string(), "12%".to_string()));
        assert!(usage_tip(&Value::Null).is_none());
    }
    #[test]
    fn marker_needs_an_observed_cap_and_a_forecast_that_reaches_it() {
        let mut u = sample(); u["f5"] = json!({"cap":20000,"eta":8200,"reaches":true}); u["win"] = json!({"s5":1000,"s7":0});
        let gs = usage_gauges(&u);
        assert_eq!(gs[0].cap, Some(20000));
        let p = usage_marker(&gs[0]).unwrap(); assert!((p - 0.4).abs() < 1e-6, "{p}"); // 7200 s into the cell of 18000
        assert!(usage_marker(&gs[1]).is_none(), "no observed cap, no marker");
        u["f5"] = json!({"cap":20000,"eta":99999,"reaches":false});
        assert!(usage_marker(&usage_gauges(&u)[0]).is_none(), "does not deplete in-window, no marker");
    }
}

#[cfg(test)]
mod block_link_tests { // 3.17 prompt jump / 3.19 what a click may open
    use super::*;
    fn tui(n: usize) -> TermUi { TermUi { sid: 1, term: Term::new(80, 24), blocks: (1..=n as u32).map(|i| BlockUi { n: i, cmd: format!("c{i}"), output: String::new(), exit: Some(0), ms: 1 }).collect(), view: None } }
    #[test] fn block_jump_walks_back_and_forth_and_returns_to_live() {
        let mut t = tui(3);
        block_step(&mut t, 1); assert_eq!(t.view, None); // nothing to go forward to from live
        block_step(&mut t, -1); assert_eq!(t.view, Some(2)); // newest first
        block_step(&mut t, -1); block_step(&mut t, -1); block_step(&mut t, -1); assert_eq!(t.view, Some(0)); // stops at the oldest
        block_step(&mut t, 1); assert_eq!(t.view, Some(1));
        block_step(&mut t, 1); block_step(&mut t, 1); assert_eq!(t.view, None); // past the newest = live again
        let mut e = tui(0); block_step(&mut e, -1); assert_eq!(e.view, None);
    }
    #[test] fn click_targets_resolve_only_to_safe_things() {
        let d = std::env::temp_dir().join(format!("hachiware-open-test-{}", std::process::id())); let _ = std::fs::create_dir_all(&d);
        std::fs::write(d.join("a.rs"), "x").unwrap(); std::fs::write(d.join("run.bat"), "x").unwrap();
        let cwd = d.to_string_lossy().to_string();
        assert_eq!(resolve_target("https://example.com/x", &cwd).unwrap(), "https://example.com/x");
        assert!(resolve_target("http://a b", &cwd).is_err());
        assert!(resolve_target("a.rs:12", &cwd).unwrap().ends_with("a.rs")); // relative to the session folder; the line is dropped
        assert!(resolve_target("missing.rs:1", &cwd).unwrap_err().contains("見つかりません"));
        assert!(resolve_target("run.bat:1", &cwd).unwrap_err().contains("開きません"));
        std::fs::write(d.join("x.pyw"), "x").unwrap(); std::fs::write(d.join("x.py"), "x").unwrap(); std::fs::write(d.join("x.html"), "x").unwrap(); assert!(["x.pyw:1", "x.py:1", "x.html:1"].iter().all(|t| resolve_target(t, &cwd).is_err())); // not on the allowlist
        assert!(resolve_target("\\\\server\\share\\a.txt:1", &cwd).is_err() && resolve_target("//server/share/a.txt:1", &cwd).is_err());
        assert!(resolve_target("a.rs.:1", &cwd).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod archive_async_tests { // prod16fix: the archive screen never waits on the host pipe; stale answers are dropped; actions keep RAW values
    use super::*;
    #[test]
    fn request_only_queues_and_stale_answers_are_dropped() {
        let t = std::time::Instant::now();
        let mut m = Model::new(); m.arch = Some(Arch::default());
        { let a = m.arch.as_mut().unwrap(); a.q = "a".into(); a.request(); a.q = "ab".into(); a.request(); }
        assert!(t.elapsed().as_millis() < 200, "request() must only queue (no pipe wait)");
        let g = m.arch.as_ref().unwrap().gen;
        apply(&mut m, &json!({"ev":"archive","ok":true,"gen":g - 1,"items":[{"title":"old"}]}));
        assert!(m.arch.as_ref().unwrap().items.is_empty() && m.arch.as_ref().unwrap().loading, "older generation must be ignored");
        apply(&mut m, &json!({"ev":"archive","ok":true,"gen":g,"items":[{"title":"new"}]}));
        let a = m.arch.as_ref().unwrap(); assert!(!a.loading && a.field(0, "title") == "new");
        apply(&mut m, &json!({"ev":"archive","ok":false,"gen":g})); assert!(m.arch.as_ref().unwrap().err.is_some());
    }
    #[test]
    fn view_is_masked_but_items_keep_raw_values() {
        let key = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz";
        let mut a = Arch::default();
        a.set_result(Some(&json!({"items":[{"title":"t","cwd":format!("C:/w/{key}"),"links":[format!("C:/w/{key}/r.md")]}]})));
        assert!(!a.field(0, "cwd").contains("AbCdEf") && a.items[0]["cwd"].as_str().unwrap().contains(key));
        assert!(a.items[0]["links"][0].as_str().unwrap().contains(key));
    }
    #[test]
    fn silent_host_does_not_stall_the_message_loop_path() { // prod16fix2: a host that accepts but never answers must not make request() wait
        std::env::set_var("HACHIWARE_PIPE", "hachiware-test-silent-host");
        std::thread::spawn(|| { let _ = proto::serve(|f| { std::thread::sleep(std::time::Duration::from_secs(5)); drop(f); }); });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut a = Arch::default();
        let t = std::time::Instant::now();
        for q in ["a", "ab", "abc"] { a.q = q.into(); a.request(); }
        assert!(a.loading && t.elapsed().as_millis() < 200, "request() returned only after {:?}", t.elapsed());
    }
    #[test]
    fn resize_pulls_top_back_and_limit_is_named() {
        let mut a = Arch::default(); a.items = vec![json!({}); 30]; a.top = 25;
        arch_clamp(&mut a, 2000.0); assert_eq!(a.top, 30usize.saturating_sub(arch_rows_fit(2000.0))); // grown window: no empty band below the last row
        arch_clamp(&mut a, 300.0); assert!(a.top + arch_rows_fit(300.0) <= 30 || a.top == 0);
    }
}

#[cfg(test)]
mod prod19_tests { // #7: in the dot look no button carries a word - every label the UI draws on a button maps to an icon; the hover tooltip names the action
    use super::*;
    #[test]
    fn every_button_label_has_an_icon() {
        for l in ["＋ 新規", "未読 3", "アーカイブ", "＋ 端末", "▶ localhost:5173", "許可", "今後も許可", "拒否", "閉じる  Esc", "← 一覧へ", "この場所で新規セッション", "開く", "ライブ", "コピー", "無効"] {
            assert!(button_icon(l).0.is_some(), "button {l:?} would still show its word in the dot look");
        }
    }
    #[test]
    fn tooltips_name_the_icon_actions() {
        assert_eq!(tip_for(&Act::OpenTerm), Some("端末を開く")); assert_eq!(tip_for(&Act::Scene).is_some(), true); { let mut m = Model::new(); m.scene = Scene::Focus; assert_eq!(tip_text(&Act::Scene, &m).unwrap(), "アニメーション: 静止（クリックで切替）"); } assert_eq!(tip_for(&Act::Panel(1)).is_some(), true);
        assert_eq!(tip_for(&Act::Answer(1, "r".into(), false)), Some("拒否")); assert!(tip_for(&Act::Select(1)).is_none());
    }
}

#[cfg(test)]
mod prod23_tests { // #2 no face in the rows, #3 one cat, #4 the band's hover words, #1 the dot buttons
    use super::*;
    fn drawing_src() -> &'static str { let s = include_str!("ui.rs"); let a = s.find("unsafe fn draw_inner").unwrap(); let b = s[a..].find("/// libghostty-vt render state").unwrap(); &s[a..a + b] }
    #[test] fn session_rows_and_the_mascot_block_draw_no_cat_face() {
        assert!(!drawing_src().contains("anim::face("), "the small cat face (row icon / running shelf) must not come back to the sidebar");
        let s = include_str!("ui.rs"); let a = s.find("unsafe fn mascot_block").unwrap(); let b = s[a..].find("unsafe fn draw_rail").unwrap(); assert!(!s[a..a + b].contains("anim::face("), "one cat only: no shelf");
    }
    #[test] fn the_chat_header_no_longer_carries_the_facts() {
        let src = drawing_src(); let a = src.find("// ---------------- chat header").unwrap(); let b = src.find("// ---------------- input box").unwrap();
        let head = &src[a..b]; for k in ["perm_label", "pick_label", "short_path(&s.cwd", "Act::ModelMenu"] { assert!(!head.contains(k), "heading still has {k}"); }
        assert!(src[b..].contains("self.draw_band("), "the band is drawn under the input");
    }
    fn sess() -> Sess { Sess { id: 1, name: "n".into(), cwd: "C:/work/proj".into(), branch: "main".into(), state: "waiting".into(), pending: 0, perm_mode: "acceptEdits".into(), model: "opus".into(), effort: String::new(), run_model: "sonnet".into(), run_effort: String::new(), run_perm: String::new(), run_cwd: String::new(), note: String::new(), blocks: vec![], partial: String::new(), terms: vec![], scroll: 0.0, send_gen: 0, resumable: false, forkable: false, queue: vec![], unread: 0, last_note: String::new(), ports: vec![], dev_urls: vec![], done_at: 0, turns: 0, started: 0, agent: String::new(), ed: Default::default() } }
    #[test] fn band_hover_words_and_the_mascot_state_words() {
        let mut m = Model::new(); m.sessions.insert(1, sess());
        assert!(tip_text(&Act::BandCwd(1), &m).unwrap().starts_with("作業フォルダ: C:/work/proj")); assert!(tip_text(&Act::BandPerm(1), &m).unwrap().contains("編集は自動"));
        let mt = tip_text(&Act::ModelMenu(1), &m).unwrap(); assert!(mt.contains("opus") && mt.contains("既定") && mt.contains("次回"), "{mt}"); let et = tip_text(&Act::EffortMenu(1), &m).unwrap(); assert!(et.starts_with("エフォート") && et.contains("既定"), "{et}"); assert_eq!(act_label(&Act::EffortMenu(2)), "effort_menu 2"); // prod40: model and effort are separate entrances
        assert!(mascot_state_text(&m).starts_with("完了")); m.sessions.get_mut(&1).unwrap().pending = 1; assert!(mascot_state_text(&m).starts_with("判断待ち"));
        m.sessions.get_mut(&1).unwrap().state = "running".into(); m.sessions.get_mut(&1).unwrap().pending = 0; assert!(mascot_state_text(&m).starts_with("実行中"));
        assert_eq!(mascot_pose(&m, Scene::Normal, 1000), Pose::Watch); m.sessions.get_mut(&1).unwrap().last_note = "使用制限で停止".into(); m.sessions.get_mut(&1).unwrap().state = "waiting".into(); assert_eq!(mascot_pose(&m, Scene::Normal, 1000), Pose::Curl);
        m.sessions.get_mut(&1).unwrap().last_note = "エラー: x".into(); assert_eq!(mascot_pose(&m, Scene::Normal, 1000), Pose::Down); m.sessions.clear(); assert!(mascot_state_text(&m).starts_with("アイドル"));
    }
    #[test] fn prod27_band_picks() {
        let mut m = Model::new(); let mut s = sess(); s.run_perm = "acceptEdits".into(); s.run_cwd = "C:/work/proj".into(); s.run_model = "opus".into(); m.sessions.insert(1, s);
        assert!(!pend_start(&m.sessions[&1]));
        m.sessions.get_mut(&1).unwrap().perm_mode = "default".into(); assert!(pend_start(&m.sessions[&1]));
        assert!(tip_text(&Act::BandPerm(1), &m).unwrap().contains("次回")); assert!(tip_text(&Act::BandCwd(1), &m).unwrap().contains("次回"));
        m.sessions.get_mut(&1).unwrap().perm_mode = "acceptEdits".into(); m.sessions.get_mut(&1).unwrap().cwd = "C:/other".into(); assert!(pend_start(&m.sessions[&1]));
        m.sessions.get_mut(&1).unwrap().state = "done".into(); assert!(!pend_start(&m.sessions[&1]));
        assert!(PERM_PICKS.contains(&"bypassPermissions")); assert_eq!(act_label(&Act::PickPerm(2, "default")), "pick_perm 2 default");
    }
    /// prod28: no child process may open a console window - every `Command::new` carries a no-window creation flag, the exes are GUI subsystem, the pty goes through ConPTY
    #[test] fn child_processes_never_show_a_console() {
        for (name, src) in [("host", include_str!("host.rs")), ("archive", include_str!("../archive.rs")), ("ui", include_str!("ui.rs"))] {
            for (i, l) in src.lines().enumerate().filter(|(_, l)| l.contains("Command::new(") && !l.contains("include_str")) {
                let blk: String = src.lines().skip(i).take(3).collect::<Vec<_>>().join(" ");
                assert!(blk.contains("creation_flags") || blk.contains("c.stdin") || blk.contains("NO_WINDOW") || blk.contains("0x0800_0000") /* prod29: job-spawn helper takes the flag */, "{name}:{} spawns without a creation flag", i + 1);
            }
        }
        assert!(include_str!("host.rs").contains("windows_subsystem = \"windows\"") && include_str!("ui.rs").contains("windows_subsystem = \"windows\""));
        assert!(include_str!("../pty.rs").contains("CreatePseudoConsole"));
    }
    #[test] fn workdir_button_opens_existing_folders_and_says_when_not() { assert_eq!(act_label(&Act::OpenWorkdir), "open_workdir"); assert!(workdir_target(".").is_ok()); assert!(workdir_target("C:/no/such/dir-xyz").unwrap_err().contains("見つかりません")); assert!(workdir_target("").is_err()); } // prod44
    #[test] fn card_menu_actions_and_the_right_click_lookup() { // prod45
        assert_eq!(act_label(&Act::CardMenu(4)), "card_menu 4"); assert_eq!(tip_for(&Act::CardMenu(4)), Some("メニュー"));
        let hits = vec![Hit { r: rect(0.0, 0.0, 10.0, 10.0), a: Act::Kill(1) }, Hit { r: rect(0.0, 0.0, 100.0, 90.0), a: Act::Select(3) }];
        assert_eq!(card_at(&hits, 5.0, 5.0), Some(3)); assert_eq!(card_at(&hits, 500.0, 5.0), None);
    }
    #[test] fn only_ctrl_enter_sends_and_only_in_the_chat_box() { // prod46
        assert!(enter_sends(VK_RETURN, true, true));
        assert!(!enter_sends(VK_RETURN, false, true), "a plain Enter is a new line");
        assert!(!enter_sends(VK_RETURN, true, false), "the terminal panes / other screens keep their keys");
        assert!(!enter_sends(VIRTUAL_KEY(0xE5), true, true), "VK_PROCESSKEY = an IME is converting: Enter there confirms the conversion, it never sends");
        assert!(!enter_sends(VIRTUAL_KEY(b'J' as u16), true, true), "Ctrl+J is the jump-to-unread key");
    }
    #[test] fn one_card_hover_box_has_summary_branch_ports_and_context_but_no_folder_or_usage() { // prod52
        let mk = || { let mut s = sess(); s.branch = "feature/x".into(); s.cwd = "C:/work/proj".into(); s.ports = vec![5173, 3000]; s };
        let s = mk(); let mut m = Model::new(); m.sessions.insert(1, mk()); m.summaries.insert(1, "要約の本文".into());
        m.usage = json!({"ctx":{"1":{"tokens":90200,"max":1000000,"model":"claude-sonnet-5-5","models":[{"model":"claude-sonnet-5-5","main":5,"sub":0}]}}});
        let t = card_hover_text(&m, &s);
        assert!(t.starts_with("要約の本文") && t.contains("⎇ feature/x") && t.contains(":5173 :3000") && t.contains("コンテキスト 90.2k"), "{t}");
        assert!(!t.contains("C:/work/proj") && !t.contains("使用量") && !t.contains("5時間"), "folder / usage leaked into the hover: {t}");
        assert!(tip_text(&Act::Select(1), &m).is_none(), "the old separate bubble is gone");
        m.summaries.clear(); assert!(!card_hover_text(&m, &s).starts_with("要約"), "no summary yet: the info alone");
    }
    #[test] fn the_context_gauge_hover_carries_the_breakdown() { // prod54
        let mut m = Model::new(); m.sessions.insert(1, sess());
        m.usage = json!({"ctx":{"1":{"tokens":90200,"max":1000000,"model":"claude-sonnet-5-5","models":[{"model":"claude-sonnet-5-5","main":5,"sub":0}]}}});
        assert!(tip_text(&Act::Panel(1), &m).is_none()); // prod57: no separate bubble; the card box carries it
        let t = card_hover_text(&m, m.sessions.get(&1).unwrap());
        assert!(t.contains("90.2k / 1.0M") && t.contains("モデル別") && t.contains("主 5 / サブ 0"), "{t}");
        assert!(!t.contains("使用量"), "no usage text in the context hover: {t}");
    }
    #[test] fn theme_variants_are_all_there_and_the_default_is_unchanged() { // prod67
        assert_eq!(THEME_NAMES.len(), 1 + VARIANTS.len());
        assert_eq!((theme("dot").bg, theme("dot").ring, theme("dot").text), (0x11100f, 0x1e6e4c, 0xece3cf)); assert_eq!(theme("old-gilt").bg, 0x11100f); // unknown keys fall back to the default
        for (k, n, bg, _, _, text, _, accent) in VARIANTS { let t = theme(k); assert_eq!((t.name, t.bg, t.text, t.ring, t.wait), (n, bg, text, accent, accent)); assert!(THEME_NAMES.contains(&k));
            let l = |c: u32| ((c >> 16 & 255) * 299 + (c >> 8 & 255) * 587 + (c & 255) * 114) / 1000; assert!(l(t.text).abs_diff(l(t.bg)) > 120, "{n}: text must contrast with the ground"); }
        assert!(is_light(theme("shiro").bg) && !is_light(theme("kuro").bg));
    }
    #[test] fn board_pin_needs_only_the_drawer_and_tilt_follows_the_wheel() { // prod75: no width condition
        let mut m = Model::new(); m.board = true; m.board_drawer = true; m.board_pin = true;
        assert!(board_pinned(&m)); assert_eq!(board_view_w(&m, 2100.0), 1500.0); // lanes get what the drawer leaves
        assert_eq!(board_view_w(&m, 1280.0), 680.0); // the user's 1280 window pins too, and the lanes scroll in 680
        assert_eq!(board_view_w(&m, 1920.0), 1320.0); // the user's 1920 window: lanes scroll in 1320
        m.board_drawer = false; assert!(!board_pinned(&m)); assert_eq!(board_view_w(&m, 2100.0), 2100.0); // no drawer, no pin
        m.board_pin = false; m.board_drawer = true; assert!(!board_pinned(&m)); // not asked: it overlaps
        let (mut a, mut b) = (Model::new(), Model::new()); board_tilt(&mut a, 2.0, 800.0); board_wheel(&mut b, -2.0, 800.0);
        assert_eq!(a.board_scroll, b.board_scroll); assert_eq!(a.board_scroll, 120.0); board_tilt(&mut a, -9.0, 800.0); assert_eq!(a.board_scroll, 0.0);
        assert_eq!(act_label(&Act::BoardPin), "board_pin"); assert!(tip_for(&Act::BoardPin).is_some());
    }
    #[test] fn fork_action_is_named_and_has_a_hover() { assert_eq!(act_label(&Act::Fork(3)), "fork 3"); assert!(tip_for(&Act::Fork(3)).is_some()); } // prod55
    #[test] fn log_folder_button_is_named_and_has_a_hover() { assert_eq!(act_label(&Act::OpenLogs), "open_logs"); assert_eq!(tip_for(&Act::OpenLogs), Some("端末ログのフォルダを開く")); } // prod43
    #[test] fn band_actions_are_read_only_labels() { assert_eq!(act_label(&Act::BandCwd(3)), "band_cwd 3"); assert_eq!(act_label(&Act::BandPerm(3)), "band_perm 3"); assert_eq!(act_label(&Act::BandBranch(3)), "band_branch 3"); }
}

#[cfg(test)]
mod prod24_tests { // two displays that finished their job are gone: the sidebar's bottom-left 既定 folder line, and the --advisor warning under the heading. Both removals are display-only.
    use super::*;
    const ADVISOR: &str = "--advisor opus は この claude では未対応/未確認のため付けていません"; // the exact words host.rs builds when the probe says --advisor is absent
    fn draw_area() -> &'static str { let s = include_str!("ui.rs"); let a = s.find("unsafe fn draw_inner").unwrap(); let b = s[a..].find("/// libghostty-vt render state").unwrap(); &s[a..a + b] }
    #[test] fn sidebar_footer_builds_no_default_folder_line() {
        // the footer (rule, settings/archive buttons) may stay; the duplicated folder text must never be built again.
        // assert on the exact words it drew ("既定" + two spaces + the shortened path), so this comment's own wording can't fake-pass it
        assert!(!draw_area().contains("既定  "), "the sidebar must not print the default folder again - it lives in the band under the input and in the settings screen only");
        assert!(!draw_area().contains("short_path(&m.default_cwd"), "default_cwd has no drawing path left in draw_inner");
        assert!(draw_area().contains("self.button(\"設定\""), "the footer itself still exists");
    }
    #[test] fn advisor_notice_is_never_drawn_but_other_notices_stay() {
        assert_eq!(head_note(""), None);
        assert_eq!(head_note(ADVISOR), None, "the host keeps making this note, but the heading no longer paints it");
        let resume = "前回のセッションです。「↻」で続きから再開できます"; // the other note host.rs makes — not an advisor warning, still shown
        assert_eq!(head_note(resume), Some(resume));
        assert!(draw_area().contains("head_note(&s.note)"), "the header must take the notice through the prod24 filter");
    }
}

#[cfg(test)]
mod prod39_tests { // the archived sessions expand INSIDE the session pane: every record is kept, collapsed is the default, and the geometry rides the existing scroll rules.
    use super::*;
    fn sess() -> Sess { Sess { id: 1, name: "n".into(), cwd: "C:/work/proj".into(), branch: "main".into(), state: "waiting".into(), pending: 0, perm_mode: "acceptEdits".into(), model: "opus".into(), effort: String::new(), run_model: "sonnet".into(), run_effort: String::new(), run_perm: String::new(), run_cwd: String::new(), note: String::new(), blocks: vec![], partial: String::new(), terms: vec![], scroll: 0.0, send_gen: 0, resumable: false, forkable: false, queue: vec![], unread: 0, last_note: String::new(), ports: vec![], dev_urls: vec![], done_at: 0, turns: 0, started: 0, agent: String::new(), ed: Default::default() } }
    #[test] fn pane_keeps_every_record_and_shows_only_while_expanded() {
        let mut m = Model::new(); m.sessions.insert(1, sess());
        let items: Vec<Value> = (0..60).map(|i| json!({"title": format!("zz arch row {i}"), "ended": "2026-11-27 09:15:00"})).collect();
        apply(&mut m, &json!({"ev":"archive","ok":true,"gen":0,"items":items})); // the pane's gen-0 answer
        assert_eq!(m.arch_items.len(), 60, "no take(N) may trim the pane list");
        assert!(!m.arch_open, "collapsed by default - prod36's closed-box state is the resting state");
        assert_eq!(arch_side_h(&m), 0.0); let (_, mclosed) = side_geom(&m, 500.0);
        m.arch_open = true;
        assert_eq!(arch_side_h(&m), ARCH_SIDE_HEAD + ARCH_SIDE_ROW * 60.0, "exactly what is drawn: header + one row per record, so no empty band");
        assert_eq!(side_content_h(&m), ROW_H * m.sessions.len() as f32 + arch_side_h(&m));
        let (_, mopen) = side_geom(&m, 500.0);
        let view = 500.0 - SIDE_BOTTOM - (BAR_H + 36.0); // the list viewport at this window height
        assert!(mclosed == 0.0 && (mopen - (side_content_h(&m) - view)).abs() < 0.5, "one column: the scroll range is the whole content (sessions + section) minus the viewport, so wheeling reaches every archive row ({mclosed} -> {mopen})");
    }
    #[test] fn row_actions_are_named_and_the_hover_masks_secrets() {
        let key = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz";
        let mut m = Model::new();
        apply(&mut m, &json!({"ev":"archive","ok":true,"gen":0,"items":[{"title":format!("報告 {key}"), "cwd":format!("C:/w/{key}"), "ended":"2026-11-27 09:00:00"}]})); // RAW values in the model (links/cwd drive actions, prod16fix); only what is DRAWN goes through the mask
        let tip = tip_text(&Act::ArchSidePick(0), &m).unwrap();
        assert!(tip.contains("[MASKED]") && !tip.contains("AbCdEf"), "the short row's hover must hide secrets: {tip}");
        assert_eq!(act_label(&Act::ArchShut), "arch_shut"); assert_eq!(act_label(&Act::ArchSearch), "arch_search"); assert_eq!(act_label(&Act::ArchSidePick(2)), "arch_side_pick 2");
        assert_eq!(tip_for(&Act::ArchShut), Some("アーカイブを畳む")); assert_eq!(tip_for(&Act::ArchOpen), Some("アーカイブを開く"));
    }
    #[test] fn the_toggle_follows_the_pane_state_and_the_old_past_block_is_gone() {
        let s = include_str!("ui.rs");
        assert!(!s.contains(&format!("m.{}", "past")), "the sidebar's separate past list must not come back - archived sessions live inside the list now");
        let a = s.find("unsafe fn draw_inner").unwrap(); let b = s[a..].find("/// libghostty-vt render state").unwrap(); let d = &s[a..a + b];
        assert!(d.contains("let open = m.arch_open;"), "the header's box must show / act on the pane's expand state, not the full screen's");
        assert!(d.contains("Act::ArchSidePick(i)"), "each row of the expanded section must be clickable");
        assert!(d.contains("Act::ArchSearch"), "the section header keeps the full-screen search");
    }
}
#[cfg(test)]
mod prod71_tests { // whole-UI zoom: the ladder only, the wheel walks it, the settings row exists beside the scene row, and a default run draws unscaled
    use super::*;
    #[test] fn wheel_walks_the_ladder_and_clamps_both_ends() {
        assert_eq!(zoom_step(100, -1), 90); assert_eq!(zoom_step(90, -1), 80); assert_eq!(zoom_step(80, -1), 80);
        assert_eq!(zoom_step(100, 1), 110); assert_eq!(zoom_step(110, 1), 125); assert_eq!(zoom_step(150, 1), 150);
        assert_eq!(zoom_step(100, 2), 125); assert_eq!(zoom_step(150, -6), 80); // a multi-notch call walks that many steps; off the end it clamps
        assert_eq!(zoom_step(107, 1), 110); // a stored odd value still lands on a step
    }
    #[test] fn workers_rows_follow_the_definition() { // prod138
        let mut m = Model::new(); m.cfg = json!({});
        assert_eq!(new_model_idx(&m.cfg), vec![0, 1], "undefined = Claude only: no OpenCode / Codex / Antigravity to pick");
        m.cfg = json!({"workers": {"enabled": ["claude", "opencode", "antigravity"]}});
        assert_eq!(new_model_idx(&m.cfg), vec![0, 1, 2, 4]); assert!(settings_rows(&m).ends_with(&[12, 13, 15, 16, 26, 27]), "a model row only for each defined CLI");
        let (_, opts, cur) = opt_list(&m, 13, "ink"); assert_eq!((opts.len(), opts[0].1.as_str(), cur.as_str()), (1, "", ""), "default = the CLI's own model; nothing detected = only that");
        m.cfg["_detect"] = json!({"done": true, "agents": {"opencode": {"found": true, "models": ["opencode/a", "opencode/b"]}, "codex": {"found": false, "models": []}}});
        m.cfg["workers"]["models"] = json!({"opencode": "old/gone"});
        let (_, opts, cur) = opt_list(&m, 13, "ink"); assert_eq!(opts.iter().map(|o| o.1.as_str()).collect::<Vec<_>>(), ["", "old/gone", "opencode/a", "opencode/b"]); assert_eq!(cur, "old/gone", "a pinned model that is no longer listed stays visible");
        let (_, w, _) = opt_list(&m, 12, "ink"); assert!(w[1].0.contains("見つかりました") && w[2].0.contains("見つかりません") && w[3].0.contains("見つかりません"), "{w:?}"); // detection is only a lamp
        assert_eq!(new_model_idx(&m.cfg).len(), 4, "a lamp never changes what is defined");
        assert!(workers_value(&m.cfg).contains("Claude") && workers_value(&m.cfg).contains("Antigravity ⚠"));
    }
    #[test] fn every_agy_id_can_be_picked_and_is_sent_as_it_is() { // prod141
        let ids = ["gemini-4-neon-high", "gemini-4-neon-xhigh", "gemini-4-hydrogen-low", "gemini-pro-orchestrator", "foo-x", "foo-x-max"];
        let cfg = json!({"_detect": {"done": true, "agents": {"antigravity": {"found": true, "models": ids}}}});
        let v = agy_ids(&cfg);
        for id in ids {
            let (base, level) = workers::agy_split(id);
            assert!(workers::agy_bases(&v).contains(&base) && workers::agy_at(&v, base, level) == Some(id), "{id}: a name row and a depth cell lead to it");
            assert_eq!(NewPick { mk: 4, agm: id.into(), ..Default::default() }.request("t")["model"], id);
        }
        assert!(NewPick { mk: 4, ..Default::default() }.request("t").get("model").is_none(), "nothing picked = no model: agy's own default");
        assert!(NewPick { mk: 3, agm: "gemini-4-neon-high".into(), ..Default::default() }.request("t").get("model").is_none(), "Codex never gets an agy id");
    }
    #[test] fn every_setting_is_reachable_and_the_keys_row_is_a_row() { // prod139
        let mut m = Model::new(); m.cfg = json!({"workers": {"enabled": ["claude", "opencode", "codex", "antigravity"]}, "summary_source": "local"});
        let mut ids = settings_rows(&m); ids.sort(); assert_eq!(ids, (0..30).filter(|i| *i != 25).collect::<Vec<usize>>(), "every id once (the Claude command row 25 is the Claude-source twin of the local URL + model rows 3 / 24)");
        m.cfg["summary_source"] = json!("claude"); assert!(settings_rows(&m).contains(&25) && !settings_rows(&m).contains(&24) && !settings_rows(&m).contains(&3));
        assert!(settings_rows(&m).iter().position(|r| *r == 17).unwrap() < 8, "the keybinding row is among the first rows, not behind a scroll");
        m.cfg = json!({"templates": [{"name": "a"}, {"name": "b"}], "default_template": "b", "default_model": "opus", "remote": {"enabled": true}});
        let (_, o, cur) = opt_list(&m, 18, "ink"); assert_eq!((o.len(), cur.as_str()), (3, "b")); let (_, o, cur) = opt_list(&m, 19, "ink"); assert_eq!((o.len(), cur.as_str()), (4, "opus"));
        assert_eq!(opt_list(&m, 20, "ink").1.len(), 6); assert_eq!(opt_list(&m, 22, "ink").2, "true");
    }
    #[test] fn the_settings_rows_scroll_instead_of_crushing() { // prod139
        let mut m = Model::new(); m.cfg = json!({"workers": {"enabled": ["claude", "opencode", "codex", "antigravity"]}, "summary_source": "local"}); let n = settings_rows(&m).len();
        assert_eq!(settings_vis(&m, 1600.0), n, "a tall window shows every row at the normal pitch");
        let v = settings_vis(&m, 780.0); assert!(v < n && v >= 5, "{v}"); assert_eq!(settings_rh(780.0, v), 46.0, "the pitch is not tightened - the rest scrolls");
        assert_eq!(settings_vis(&m, 300.0), 5, "never fewer than 5");
    }
    #[test] fn template_list_and_value_texts() { // prod139
        let c = json!({"templates": [{"name": "標準"}], "_builtins": [{"name": "司令塔", "orchestrate": true}], "remote": {"enabled": true}, "_remote": {"running": false, "error": "Tailscale の IP が見つかりません"}});
        let l = tpl_list(&c); assert_eq!((l.len(), l[0].1, l[1].1), (2, true, false)); assert_eq!(tpl_default_name(&c), "標準");
        assert!(remote_value(&c).contains("起動できません")); assert_eq!(remote_value(&json!({})), "オフ（スマホからは接続できません）");
        assert!(keys_value(&json!({})).contains("すべて既定"));
    }
    #[test] fn accent_border_setting_and_colour() { // prod142
        assert!(border_setting(&json!({}))); assert!(!border_setting(&json!({"accent_border": false})));
        assert_eq!(accent_colorref(0xffd4_7800), 0x00d4_7800, "#0078D4: the alpha byte goes, the BGR order stays");
        assert_eq!((accent_rgb(0xffd4_7800), accent_rgb(0xff6a_cc00)), (0x0078d4, 0x00cc6a), "the low byte is red");
        let mut m = Model::new(); m.cfg = json!({"accent_border": false});
        let (_, o, cur) = opt_list(&m, 29, "ink"); assert_eq!((o.len(), cur.as_str()), (2, "false"));
    }
    #[test] fn cfg_zoom_is_a_listed_step_or_100() {
        assert_eq!(zoom_from_cfg(&json!({})), 100); assert_eq!(zoom_from_cfg(&json!({"ui_zoom": 125})), 125);
        assert_eq!(zoom_from_cfg(&json!({"ui_zoom": 107})), 100); assert_eq!(zoom_from_cfg(&json!({"ui_zoom": "x"})), 100);
        let m = Model::new(); assert_eq!(m.ui_zoom, 100); assert_eq!(m.z(), 1.0); // default drawing is untouched
    }
    #[test] fn the_zoom_row_shows_the_steps_and_never_removes_an_item() {
        let mut m = Model::new(); m.cfg = json!({"summary_source": "cloud"});
        assert_eq!(settings_rows(&m), vec![0, 2, 9, 29, 6, 7, 8, 17, 4, 1, 18, 21, 19, 20, 5, 25, 10, 22, 28, 11, 23, 12, 16, 26, 27]); // prod139: grouped; the Claude command row while the source is Claude; 子ワーカー without a model row until a CLI is defined
        m.cfg["summary_source"] = json!("local"); assert!(settings_rows(&m).contains(&3), "the URL row stays with the local source");
        let (label, opts, cur) = opt_list(&m, 9, "ink"); assert!(label.contains("ズーム"));
        assert_eq!(opts.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), ["80", "90", "100", "110", "125", "150"]);
        assert_eq!(cur, "100");
        m.ui_zoom = 125; assert_eq!(opt_list(&m, 9, "ink").2, "125");
        assert_eq!(zoom_mtx(1.5).M11, 1.5); assert_eq!(zoom_mtx(1.0).M11, 1.0); // the matrix is only ever set on the render target when s != 1
    }
    #[test] fn the_voice_model_row_lists_light_and_high_and_defaults_to_light() {
        use hachiware::voice::Kind; let mut m = Model::new(); m.cfg = json!({});
        let (label, opts, cur) = opt_list(&m, 10, "ink"); assert_eq!(label, "音声入力のモデル");
        assert_eq!(opts, vec![("軽量".to_string(), "light".to_string()), ("高精度".to_string(), "high".to_string())]); assert_eq!(cur, "light");
        m.cfg = json!({"voice_model": "high"}); assert_eq!(opt_list(&m, 10, "ink").2, "high"); assert_eq!(voice_kind(&m.cfg), Kind::High);
        m.cfg = json!({"voice_model": "nonsense"}); assert_eq!(voice_kind(&m.cfg), Kind::Light);
        assert!(mic_tip(Mic::Fetching, Kind::High).contains("1.04GB") && mic_tip(Mic::Fetching, Kind::Light).contains("163MB"));
    }
}
#[cfg(test)]
mod prod95_tests { // the chat box's key dispatch: config.json wins over the defaults, prod96-only ids stay dormant, and the same gate as Ctrl+Enter decides who owns the keys
    use super::*;
    fn kb(s: &str) -> keys::Key { keys::Key::parse(s).unwrap() }
    #[test] fn chat_keys_read_config_first_and_fall_back_to_the_defaults() {
        let mut m = Model::new();
        assert_eq!(chat_key(&m, kb("Ctrl+A")), Some(keys::Act::Edit(keys::ChatOp::LineStart)));
        assert_eq!(chat_key(&m, kb("Alt+F")), Some(keys::Act::Edit(keys::ChatOp::WordForward)));
        assert_eq!(chat_key(&m, kb("Ctrl+_")), Some(keys::Act::Edit(keys::ChatOp::Undo)), "the shifted underscore must parse");
        assert_eq!(chat_key(&m, kb("Ctrl+Q")), None, "an unassigned key is not a chat action");
        m.cfg = json!({"keybinds": {"chat.line-start": "Ctrl+L"}}); // a saved assignment replaces the default...
        assert_eq!(chat_key(&m, kb("Ctrl+L")), Some(keys::Act::Edit(keys::ChatOp::LineStart)));
        assert_eq!(chat_key(&m, kb("Ctrl+A")), None, "...and the old key stops firing");
        m.cfg = json!({"keybinds": {"chat.line-start": "not-a-key"}}); // a bad stored value falls back, like effective() everywhere else
        assert_eq!(chat_key(&m, kb("Ctrl+A")), Some(keys::Act::Edit(keys::ChatOp::LineStart)));
        m.cfg = json!({});
        assert_eq!(chat_key(&m, kb("Ctrl+P")), Some(keys::Act::HistoryPrev), "history arrived in prod96");
        assert_eq!(chat_key(&m, kb("Tab")), Some(keys::Act::Complete), "completion arrived in prod96");
        assert_eq!(chat_key(&m, kb("Alt+Up")), Some(keys::Act::HistoryPrev), "the history arrows arrived in prod96");
        // every prod96 key from the decision table, through the same config lookup the window runs
        for (key, act) in [
            ("Ctrl+P", keys::Act::HistoryPrev), ("Ctrl+N", keys::Act::HistoryNext),
            ("Alt+Up", keys::Act::HistoryPrev), ("Alt+Down", keys::Act::HistoryNext),
            ("Alt+P", keys::Act::HistoryPrefixBack), ("Alt+N", keys::Act::HistoryPrefixForward),
            ("Alt+<", keys::Act::HistoryFirst), ("Alt+>", keys::Act::HistoryLast),
            ("Ctrl+R", keys::Act::HistorySearchBack), ("Ctrl+S", keys::Act::HistorySearchForward),
            ("Tab", keys::Act::Complete), ("Alt+?", keys::Act::CompleteList), ("Ctrl+Alt+I", keys::Act::CompleteHistory),
            ("Ctrl+H", keys::Act::SearchReplace), ("Ctrl+G", keys::Act::SearchCancel),
            ("Ctrl+]", keys::Act::JumpChar), ("Ctrl+Alt+]", keys::Act::JumpCharBack),
        ] { assert_eq!(chat_key(&m, kb(key)), Some(act), "{key}"); }
        m.cfg = json!({"keybinds": {"chat.history-prev": "Ctrl+L"}}); // a prod96 row is reassignable like any other
        assert_eq!(chat_key(&m, kb("Ctrl+L")), Some(keys::Act::HistoryPrev));
        assert_eq!(chat_key(&m, kb("Ctrl+P")), None);
    }
    #[test] fn all_44_chat_defaults_resolve_to_an_action() {
        let m = Model::new();
        assert_eq!(keys::SPECS.len(), 44, "27 prod95 + the 17 prod96 rows the decision table lists");
        for sp in keys::SPECS {
            let k = keys::Key::parse(sp.default).unwrap();
            assert_eq!(chat_key(&m, k), keys::act_of(sp.id), "{} ({})", sp.id, sp.default);
            assert_eq!(sp.phase, keys::Phase::Chat, "{} must be enabled in the settings list", sp.id);
        }
    }
    #[test] fn find_panel_owns_typing_and_navigation_while_open() {
        let mut m = Model::new(); let mut s = Sess::default(); s.id = 1; m.sessions.insert(1, s); m.cur = Some(1);
        m.sessions.get_mut(&1).unwrap().ed.set_text("one two one".into());
        assert!(m.sessions.get_mut(&1).unwrap().ed.find_open());
        for c in "one".chars() { chat_char(&mut m, c); }
        assert_eq!((m.sessions[&1].ed.text.as_str(), m.sessions[&1].ed.find.as_ref().unwrap().matches.len()), ("one two one", 2), "typing edits the panel, not the prompt");
        assert!(find_key(&mut m, VK_RETURN, false, false, false)); assert_eq!(m.sessions[&1].ed.caret, 0);
        assert!(find_key(&mut m, VK_RETURN, false, false, false)); assert_eq!(m.sessions[&1].ed.caret, 8, "Enter walks to the next match");
        assert!(find_key(&mut m, VK_TAB, false, false, false)); chat_char(&mut m, 'X');
        assert!(find_key(&mut m, VK_RETURN, true, false, false)); assert_eq!(m.sessions[&1].ed.text, "one two X", "Ctrl+Enter replaces the current match");
        assert!(find_key(&mut m, VK_ESCAPE, false, false, false)); assert!(m.sessions[&1].ed.find.is_none());
        // a terminal pane keeps its keys even if a panel was left open
        m.sessions.get_mut(&1).unwrap().ed.find_open(); m.focus = Focus::Term(1);
        assert!(!find_key(&mut m, VK_RETURN, false, false, false));
        m.focus = Focus::Chat; m.sessions.get_mut(&1).unwrap().ed.find_close(); assert!(!find_key(&mut m, VK_RETURN, false, false, false), "closed panel takes nothing");
    }
    #[test] fn chat_char_routes_history_search_and_normal_typing() {
        let mut m = Model::new(); let mut s = Sess::default(); s.id = 1; m.sessions.insert(1, s); m.cur = Some(1);
        m.sessions.get_mut(&1).unwrap().ed.set_history(vec!["alpha".into(), "beta".into()]);
        m.sessions.get_mut(&1).unwrap().ed.hsearch(true);
        for c in "be".chars() { assert!(chat_char(&mut m, c)); }
        assert_eq!(m.sessions[&1].ed.text, "beta", "the search previews the match in the box");
        assert_eq!(m.sessions[&1].ed.hs.as_ref().unwrap().q, "be");
        assert!(chat_char(&mut m, '\r')); assert!(m.sessions[&1].ed.hs.is_none(), "Enter keeps the line, never sends");
        m.sessions.get_mut(&1).unwrap().ed.clear();
        assert!(chat_char(&mut m, 'x')); assert_eq!(m.sessions[&1].ed.text, "x");
    }
    #[test] fn chat_ready_is_the_same_gate_as_ctrl_enter() {
        let mut m = Model::new();
        assert!(chat_ready(&m), "the fresh chat box owns its keys");
        m.focus = Focus::Term(1); assert!(!chat_ready(&m), "a terminal pane keeps its own keys");
        m.focus = Focus::Chat;
        m.set = Some(SetUi::default()); assert!(!chat_ready(&m), "typing in settings must not edit the prompt");
        m.set = None;
        m.arch = Some(Arch::default()); assert!(!chat_ready(&m), "the archive screen takes the keys");
        m.arch = None;
        m.keypick = Some(0); assert!(!chat_ready(&m), "while the keybinding list is open, keys go to the list");
        m.keypick = None;
        m.board = true; assert!(!chat_ready(&m), "the board drawer covers the chat box");
        m.board_drawer = true; assert!(chat_ready(&m), "the open drawer gives the chat back");
    }
}

#[cfg(test)]
mod prod97_tests { // R1-R6 / R11: every press runs the window's two stages (KEYDOWN, then the WM_CHAR TranslateMessage sends)
    use super::*;
    fn pm() -> Model { let mut m = Model::new(); let mut s = Sess::default(); s.id = 1; m.sessions.insert(1, s); m.cur = Some(1); m }
    fn kb(s: &str) -> keys::Key { keys::Key::parse(s).unwrap() }
    /// One real key press: KEYDOWN dispatch, then the WM_CHAR stage. A key the box consumed must leave nothing behind.
    fn press(m: &mut Model, s: &str) { assert!(chat_key_press(m, kb(s)).is_some(), "{s} was not consumed by the chat box"); }
    fn text(m: &Model) -> String { m.sessions[&1].ed.text.clone() }
    fn set(m: &mut Model, t: &str) { m.sessions.get_mut(&1).unwrap().ed.set_text(t.into()); }
    fn hist(m: &mut Model, h: &[&str]) { m.sessions.get_mut(&1).unwrap().ed.set_history(h.iter().map(|s| s.to_string()).collect()); }

    #[test] fn r1_ctrl_bracket_jump_survives_its_own_wm_char() {
        let mut m = pm(); set(&mut m, "abcabc"); m.sessions.get_mut(&1).unwrap().ed.caret = 0;
        press(&mut m, "Ctrl+]");
        assert!(m.sessions[&1].ed.jump.is_some(), "the control WM_CHAR must not become the jump target");
        press(&mut m, "b");
        assert_eq!(m.sessions[&1].ed.caret, 1, "the next character jumps");
        assert!(m.sessions[&1].ed.jump.is_none());
        press(&mut m, "Ctrl+]"); press(&mut m, "b");
        assert_eq!(m.sessions[&1].ed.caret, 4, "and again from the new caret");
    }

    #[test] fn r2_tab_completion_leaves_no_tab_character() {
        let mut m = pm(); hist(&mut m, &["git status", "git stash"]); set(&mut m, "git st");
        press(&mut m, "Tab");
        assert_eq!(text(&m), "git sta", "the common prefix is inserted");
        chat_char(&mut m, 'X');
        assert_eq!(text(&m), "git staX", "no tab character followed the completion");
        // no candidate at all: still no tab
        set(&mut m, "zzz");
        press(&mut m, "Tab");
        assert_eq!(text(&m), "zzz");
        assert!(!text(&m).contains('\t'));
    }

    #[test] fn r3_history_enter_and_backspace_are_not_replayed_as_characters() {
        let mut m = pm(); hist(&mut m, &["alpha", "beta"]); set(&mut m, "typing");
        press(&mut m, "Ctrl+R");
        for c in "be".chars() { chat_char(&mut m, c); }
        assert_eq!(text(&m), "beta");
        press(&mut m, "Enter");
        assert!(m.sessions[&1].ed.hs.is_none());
        assert_eq!(text(&m), "beta", "Enter confirms; it must not add a newline");
        // Backspace deletes the query exactly once
        press(&mut m, "Ctrl+R");
        for c in "be".chars() { chat_char(&mut m, c); }
        press(&mut m, "Backspace");
        assert_eq!(m.sessions[&1].ed.hs.as_ref().unwrap().q, "b", "one Backspace = one character");
    }

    #[test] fn r4_cancel_stops_every_search_state_in_one_press() {
        let mut m = pm(); hist(&mut m, &["git status", "git stash"]); set(&mut m, "git st");
        press(&mut m, "Tab");
        assert!(m.sessions[&1].ed.comp.is_some());
        press(&mut m, "Ctrl+]");
        assert!(m.sessions[&1].ed.jump.is_some());
        press(&mut m, "Ctrl+G");
        assert!(m.sessions[&1].ed.jump.is_none() && m.sessions[&1].ed.comp.is_none(), "one Ctrl+G clears both");
    }

    #[test] fn r5_ctrl_r_and_ctrl_s_repeat_inside_the_search() {
        let mut m = pm(); hist(&mut m, &["alpha", "beta one", "beta two"]); set(&mut m, "typing");
        press(&mut m, "Ctrl+R");
        for c in "beta".chars() { chat_char(&mut m, c); }
        assert_eq!(text(&m), "beta two");
        press(&mut m, "Ctrl+R");
        assert_eq!(text(&m), "beta one", "Ctrl+R again walks to the older match");
        press(&mut m, "Ctrl+S");
        assert_eq!(text(&m), "beta two", "Ctrl+S walks newer");
    }

    #[test] fn r11_a_reassigned_cancel_key_works_inside_search_and_jump() {
        let mut m = pm(); m.cfg = json!({"keybinds": {"chat.search-cancel": "Ctrl+Q"}});
        hist(&mut m, &["alpha"]); set(&mut m, "draft");
        press(&mut m, "Ctrl+R"); chat_char(&mut m, 'a');
        assert_eq!(text(&m), "alpha");
        press(&mut m, "Ctrl+Q");
        assert!(m.sessions[&1].ed.hs.is_none(), "the user's key cancels the search");
        assert_eq!(text(&m), "draft", "and puts the pre-search line back");
        press(&mut m, "Ctrl+]");
        press(&mut m, "Ctrl+Q");
        assert!(m.sessions[&1].ed.jump.is_none(), "the same key cancels the jump");
        // the old default no longer cancels: the find panel consumes it and stays open
        m.sessions.get_mut(&1).unwrap().ed.find_open();
        press(&mut m, "Ctrl+G");
        assert!(m.sessions[&1].ed.find.is_some());
    }
}

#[cfg(test)]
mod prod98_tests { // @ file / $ skill / / command lists: scan, filter, insert, hidden /clear /model, IME guard. Keys go KEYDOWN -> WM_CHAR like the window.
    use super::*;
    fn put(p: &std::path::Path, body: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, body).unwrap(); }
    /// A user home and a project folder under temp; HACHIWARE_TRIGGER_HOME always gets the same value, so parallel tests cannot disagree.
    fn fixture() -> std::path::PathBuf {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let root = std::env::temp_dir().join(format!("hachiware-p98-ui-{}", std::process::id()));
        let (h, p) = (root.join("home"), root.join("proj"));
        ONCE.call_once(|| {
        put(&h.join(".claude/skills/review/SKILL.md"), "---\nname: review\ndescription: user level review\n---\n");
        put(&h.join(".claude/skills/yomiyasu/SKILL.md"), "---\nname: yomiyasu\ndescription: >\n  polish japanese\n  text\n---\n");
        put(&p.join(".claude/skills/review/SKILL.md"), "---\nname: review\ndescription: PROJECT copy\n---\n");
        put(&p.join(".claude/skills/deploy/SKILL.md"), "---\nname: deploy\ndescription: ship\n---\n");
        put(&p.join(".claude/commands/ops/restart.md"), "---\ndescription: restart it\n---\n");
        put(&p.join("src/main.rs"), ""); put(&p.join("src/lib.rs"), ""); put(&p.join("README.md"), ""); put(&p.join("node_modules/x.js"), "");
        });
        std::env::set_var("HACHIWARE_TRIGGER_HOME", &h);
        p
    }
    fn pm() -> Model { let p = fixture(); let mut m = Model::new(); let mut s = Sess::default(); s.id = 1; s.cwd = p.to_string_lossy().to_string(); m.sessions.insert(1, s); m.cur = Some(1); m }
    fn kb(s: &str) -> keys::Key { keys::Key::parse(s).unwrap() }
    fn press(m: &mut Model, s: &str) -> bool { chat_key_press(m, kb(s)).is_some() }
    /// a plain character from a REAL key: the KEYDOWN stage (unbound key, clears the IME flag), then its WM_CHAR
    fn typ(m: &mut Model, t: &str) { for c in t.chars() { chat_key_down(m, keys::Key::new(false, false, false, 0xFF)); chat_char(m, c); } }
    fn ed(m: &Model) -> &keys::Buffer { &m.sessions[&1].ed }
    fn names(m: &Model) -> Vec<String> { ed(m).pick.as_ref().map(|p| p.shown.iter().map(|&i| p.items[i].name.clone()).collect()).unwrap_or_default() }

    #[test] fn at_lists_files_filters_and_inserts_the_relative_path() {
        let mut m = pm();
        typ(&mut m, "see @");
        assert_eq!(&names(&m)[..3], &["README.md", "src/lib.rs", "src/main.rs"], "files under the session folder, shallow first");
        assert!(!names(&m).iter().any(|n| n.contains("node_modules")), "node_modules skipped");
        typ(&mut m, "mai");
        assert_eq!(names(&m), vec!["src/main.rs"], "typing filters the cached list");
        assert!(press(&mut m, "Tab"));
        assert_eq!(ed(&m).text, "see @src/main.rs ", "Tab chooses; the trigger word becomes @relative/path");
        assert!(ed(&m).pick.is_none() && !ed(&m).text.contains('\t'), "the list closed and the Tab character did not type");
        let mut m = pm(); typ(&mut m, "mail a@");
        assert!(ed(&m).pick.is_none(), "@ inside a word (an e-mail) does not open the list");
        typ(&mut m, " @"); assert!(ed(&m).pick.is_some());
    }
    #[test] fn dollar_at_the_head_lists_skills_once_per_name_and_inserts_slash_name() {
        let mut m = pm(); typ(&mut m, "$");
        let p = ed(&m).pick.as_ref().unwrap();
        let rows: Vec<(String, &str, String)> = p.shown.iter().map(|&i| (p.items[i].name.clone(), p.items[i].src.label(), p.items[i].desc.clone())).collect();
        assert_eq!(rows, vec![("deploy".into(), "プロジェクト", "ship".into()), ("review".into(), "ユーザー", "user level review".into()), ("yomiyasu".into(), "ユーザー", "polish japanese text".into())],
            "both levels scanned; the same name appears once (the user-level one); block-scalar description joined");
        typ(&mut m, "rev"); assert!(press(&mut m, "Enter"));
        assert_eq!(ed(&m).text, "/review ", "a chosen $skill is what Claude Code accepts: /name at the head");
        assert!(!slash(&mut m, 1), "the plain /name text is not swallowed by the local /t handler");
        // in the middle: a literal $, said out loud, no list
        let mut m = pm(); typ(&mut m, "run $");
        assert!(ed(&m).pick.is_none() && ed(&m).note.contains("先頭"), "mid-text $ stays a character and the note says skills only work at the head: {}", ed(&m).note);
        let mut m = pm(); typ(&mut m, "cost US$"); assert!(ed(&m).pick.is_none() && ed(&m).note.is_empty(), "$ glued to a word is just money");
        let mut m = pm(); typ(&mut m, "  $"); assert!(ed(&m).pick.is_some(), "leading spaces still count as the head (send trims them)");
    }
    #[test] fn new_popup_picks_become_one_independent_request() {
        let p = NewPick { mk: 1, perm: 2, orch: true, eff: 4, ..Default::default() }; let r = p.request("tok");
        assert_eq!((r["agent"].as_str(), r["model"].as_str(), r["permission_mode"].as_str(), r["orch"].as_bool(), r["effort"].as_str(), r["ui_token"].as_str()), (Some("claude"), Some("opus"), Some("bypassPermissions"), Some(true), Some("xhigh"), Some("tok")));
        assert!(r.get("template").is_none(), "no template: the host starts from its default and applies the picks");
        // 司令塔 / 慎重 / a Claude model never ride along with another CLI, even if the switches were left on
        let r = NewPick { mk: 2, perm: 1, orch: true, eff: 5, ..Default::default() }.request("t"); assert_eq!((r["agent"].as_str(), r["orch"].as_bool(), r.get("effort").is_none(), r.get("model").is_none()), (Some("opencode"), Some(false), true, true));
        assert_eq!(NewPick { mk: 0, ..Default::default() }.request("t")["effort"], "", "default effort is sent as empty so a template's own is dropped"); assert_eq!(NewPick { mk: 0, eff: 5, ..Default::default() }.request("t")["effort"], "max");
        assert_eq!(act_label(&Act::NewMk(3)), "new_mk 3");
    }
    #[test] fn slash_lists_custom_and_four_builtins_but_never_clear_or_model() {
        let mut m = pm(); typ(&mut m, "/");
        assert_eq!(names(&m), vec!["ops:restart", "compact", "context", "cost", "usage"], "custom (subfolder = ops: namespace) first, then the 4 verified built-ins");
        typ(&mut m, "co"); assert_eq!(names(&m), vec!["cost", "compact", "context"], "shorter names first among equal matches");
        assert!(press(&mut m, "Down")); assert!(press(&mut m, "Tab"));
        assert_eq!(ed(&m).text, "/compact ");
        // typed by hand, /clear and /model pass straight through: no list entry, nothing swallows them
        let mut m = pm(); typ(&mut m, "/clear");
        assert!(!ed(&m).pick_active() && names(&m).is_empty(), "no candidate for /clear");
        assert_eq!(ed(&m).text, "/clear"); assert!(!slash(&mut m, 1), "send path leaves /clear alone");
        let mut m = pm(); typ(&mut m, "/model"); assert!(names(&m).is_empty()); assert_eq!(ed(&m).text, "/model"); assert!(!slash(&mut m, 1));
        let mut m = pm(); typ(&mut m, "hi /"); assert!(ed(&m).pick.is_none(), "/ only triggers at the head of the message");
    }
    #[test] fn list_keys_move_close_and_leave_ctrl_enter_to_send() {
        let mut m = pm(); typ(&mut m, "/co");
        assert!(press(&mut m, "Down")); assert_eq!(ed(&m).pick.as_ref().unwrap().sel, 1);
        assert!(press(&mut m, "Up")); assert!(press(&mut m, "Up")); assert_eq!(ed(&m).pick.as_ref().unwrap().sel, 2, "wraps around");
        assert!(!pick_key(&mut m, VK_RETURN, true, false, false), "Ctrl+Enter is not taken: it still sends");
        assert!(press(&mut m, "Escape")); assert!(ed(&m).pick.is_none() && ed(&m).text == "/co", "Esc closes the list and keeps the text");
        typ(&mut m, "x"); assert!(ed(&m).pick.is_none(), "closed means closed: typing on does not reopen it");
        // Backspace over the query keeps the list; over the trigger closes it
        let mut m = pm(); typ(&mut m, "/co"); press(&mut m, "Backspace");
        assert!(ed(&m).pick.is_some()); press(&mut m, "Backspace"); press(&mut m, "Backspace"); assert!(ed(&m).pick.is_none() && ed(&m).text.is_empty());
        // an open list with no match takes no keys: Enter is a newline again
        let mut m = pm(); typ(&mut m, "/zzz"); assert!(!pick_key(&mut m, VK_RETURN, false, false, false));
        // Tab with no list open is still the existing completion key
        let m = pm(); assert_eq!(chat_key(&m, kb("Tab")), Some(keys::Act::Complete));
        // a send clears the box and the list with it
        let mut m = pm(); typ(&mut m, "/co"); m.sessions.get_mut(&1).unwrap().ed.clear(); assert!(ed(&m).pick.is_none());
    }
    #[test] fn home_end_delete_work_like_ctrl_a_e_d() {
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().ed.set_text("あいう\nえお\nか".into());
        m.sessions.get_mut(&1).unwrap().ed.caret = "あいう\nえ".len();
        assert!(press(&mut m, "Home")); assert_eq!(ed(&m).caret, "あいう\n".len(), "this line's start");
        assert!(press(&mut m, "End")); assert_eq!(ed(&m).caret, "あいう\nえお".len(), "this line's end");
        assert!(press(&mut m, "Delete")); assert_eq!(ed(&m).text, "あいう\nえおか", "Delete at a line end joins the next line");
        assert!(press(&mut m, "Home")); assert!(press(&mut m, "Delete")); assert_eq!(ed(&m).text, "あいう\nおか", "one whole character (Japanese)");
        assert!(press(&mut m, "End")); assert!(press(&mut m, "Delete")); assert_eq!(ed(&m).text, "あいう\nおか", "at the very end nothing happens");
        // a user's own assignment wins
        let mut m = pm(); m.cfg = serde_json::json!({"keybinds": {"chat.line-end": "Home"}}); typ(&mut m, "abc");
        assert!(press(&mut m, "Home")); assert_eq!(ed(&m).caret, 3, "Home reassigned to line-end");
        // modifiers are not taken
        let mut m = pm(); typ(&mut m, "abc");
        for k in ["Shift+Home", "Shift+End", "Shift+Delete", "Alt+Delete"] { assert!(chat_key_down(&mut m, kb(k)).is_none(), "{k}"); }
        // candidate list open: Delete edits (list follows), Home moves
        let mut m = pm(); typ(&mut m, "/co"); press(&mut m, "Left"); assert!(press(&mut m, "Delete"));
        assert_eq!(ed(&m).text, "/c"); assert_eq!(ed(&m).pick.as_ref().unwrap().q, "c", "the list follows the edit");
        assert!(press(&mut m, "Home")); assert!(ed(&m).pick.is_none(), "caret left the word: closed");
    }
    #[test] fn arrow_keys_move_the_caret_in_the_chat_box() {
        let mut m = pm(); typ(&mut m, "abc");
        assert!(press(&mut m, "Left")); assert_eq!(ed(&m).caret, 2);
        assert!(press(&mut m, "Left")); assert!(press(&mut m, "Left")); assert!(press(&mut m, "Left")); assert_eq!(ed(&m).caret, 0, "stops at the start");
        assert!(press(&mut m, "Right")); assert_eq!(ed(&m).caret, 1);
        typ(&mut m, "X"); assert_eq!(ed(&m).text, "aXbc", "typing lands at the moved caret");
        // lines: the column is kept across a short line, characters (not bytes) are counted
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().ed.set_text("あいう
え
おかきく".into());
        let e = |m: &mut Model, c: usize| { m.sessions.get_mut(&1).unwrap().ed.caret = c; };
        e(&mut m, "あいう
え
おか".len()); assert!(press(&mut m, "Up")); assert_eq!(ed(&m).caret, "あいう
え".len(), "short line: the end of it");
        assert!(press(&mut m, "Up")); assert_eq!(ed(&m).caret, "あい".len(), "back to the wanted column 2");
        assert!(press(&mut m, "Up")); assert_eq!(ed(&m).caret, "あい".len(), "first line: nothing moves");
        assert!(press(&mut m, "Down")); assert!(press(&mut m, "Down")); assert_eq!(ed(&m).caret, "あいう
え
おか".len());
        assert!(press(&mut m, "Down")); assert_eq!(ed(&m).caret, "あいう
え
おか".len(), "last line: nothing moves");
        // history stays on its own keys: an arrow never recalls a line
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().ed.set_history(vec!["old".into()]); typ(&mut m, "new");
        press(&mut m, "Up"); press(&mut m, "Left"); assert_eq!(ed(&m).text, "new");
        assert!(press(&mut m, "Ctrl+P")); assert_eq!(ed(&m).text, "old", "Ctrl+P is still the history");
        // a user's own assignment of an arrow wins over the default caret move
        let mut m = pm(); m.cfg = serde_json::json!({"keybinds": {"chat.line-start": "Left"}}); typ(&mut m, "abc");
        assert!(press(&mut m, "Left")); assert_eq!(ed(&m).caret, 0, "Left reassigned to line-start");
        // modifier arrows are not taken here
        let mut m = pm(); typ(&mut m, "abc"); assert!(chat_key_down(&mut m, kb("Shift+Left")).is_none());
        // candidate list: Up / Down choose, Left / Right edit and the list follows
        let mut m = pm(); typ(&mut m, "/co");
        assert!(press(&mut m, "Down")); assert_eq!(ed(&m).pick.as_ref().unwrap().sel, 1); assert_eq!(ed(&m).caret, 3, "Down chose, the caret stayed");
        assert!(press(&mut m, "Left")); assert_eq!(ed(&m).caret, 2); assert_eq!(ed(&m).pick.as_ref().unwrap().q, "c", "the list follows the caret");
        assert!(press(&mut m, "Left")); assert!(press(&mut m, "Left")); assert!(ed(&m).pick.is_none(), "caret left the word: closed");
    }
    #[test] fn paste_or_voice_while_the_list_is_open_never_gets_overwritten() {
        let mut m = pm(); typ(&mut m, "@"); m.sessions.get_mut(&1).unwrap().ed.insert_str("src/ma");
        assert_eq!(ed(&m).pick.as_ref().unwrap().q, "src/ma", "the query follows pasted text");
        assert!(press(&mut m, "Tab")); assert_eq!(ed(&m).text, "@src/main.rs ");
        let mut m = pm(); typ(&mut m, "/co"); m.sessions.get_mut(&1).unwrap().ed.insert_str(" hi");
        assert!(ed(&m).pick.is_none() && !pick_key(&mut m, VK_RETURN, false, false, false), "pasted whitespace ends the word: the list closes and Enter is a newline again");
        assert_eq!(ed(&m).text, "/co hi");
    }
    #[test] fn real_key_codes_for_at_dollar_slash_reach_the_trigger() {
        // KEYDOWN with the real virtual-key (and Shift where the layout needs it), then the WM_CHAR with the matching character
        for (vk, shift, ch) in [(0xC0u16, false, '@'), (0x32, true, '@'), (0x34, true, '$'), (0xBF, false, '/')] {
            let mut m = pm();
            if ch == '@' { typ(&mut m, "x "); }
            assert!(chat_key_down(&mut m, keys::Key::new(false, false, shift, vk)).is_none(), "the key for {ch} is not a bound chat action");
            chat_char(&mut m, ch);
            assert!(ed(&m).pick.is_some(), "vk {vk:#x} shift={shift} -> {ch} opens a list");
        }
    }
    #[test] fn no_trigger_from_a_multi_character_ime_commit_but_a_lone_key_the_ime_handled_counts() {
        // an IME commit of 2+ characters (the window sets the count from GCS_RESULTSTR): none of its characters opens a list
        let mut m = pm(); m.ime_burst = 6;
        for c in "メール@/$".chars() { chat_char(&mut m, c); }
        assert!(ed(&m).pick.is_none() && ed(&m).text == "メール@/$", "an IME commit containing @ / $ never opens a list");
        let mut m = pm(); m.ime_burst = 3;
        for c in "$ab".chars() { chat_char(&mut m, c); }
        assert!(ed(&m).pick.is_none(), "a multi-character commit starting with $ at the head does not open a list either");
        let mut m = pm(); m.ime_burst = 2; for c in " /".chars() { chat_char(&mut m, c); }
        assert!(ed(&m).pick.is_none() && ed(&m).note.contains("IME"), "a commit that ends on a head / says why no list opened instead of staying silent: {}", ed(&m).note);
        assert_eq!(m.ime_burst, 0, "the burst is used up, the next typed character is direct again");
        // prod99: VK_PROCESSKEY alone never blocks (an IME with NoDirectInputMode sends EVERY key as 0xE5, then hands back the character)
        let mut m = pm(); chat_key_press(&mut m, keys::Key::new(false, false, false, 0xE5)); chat_char(&mut m, '/');
        assert!(ed(&m).pick.is_some(), "0xE5 then a lone '/' = the user typed /");
        // a one-character commit by the IME: ASCII or its full-width form is the typed trigger (the text gets the ASCII one)
        for (given, want) in [('/', "/"), ('／', "/"), ('＄', "$"), ('＠', "@")] {
            let mut m = pm(); m.ime_single = true; chat_char(&mut m, given);
            assert!(ed(&m).pick.is_some() && ed(&m).text == want, "IME single commit {given} -> {want}");
        }
        // where no list could open, the IME's character stays as it gave it and nothing is said
        let mut m = pm(); typ(&mut m, "ab"); m.ime_single = true; chat_char(&mut m, '＠');
        assert!(ed(&m).text == "ab＠" && ed(&m).pick.is_none() && ed(&m).note.is_empty(), "mid-word full-width ＠ is left alone: {:?}", ed(&m).text);
        let mut m = pm(); typ(&mut m, "ab"); m.ime_burst = 2; chat_char(&mut m, '/'); assert!(ed(&m).note.is_empty(), "no IME note where / could never open");
        // a real key hands the keyboard back
        let mut m = pm(); m.ime_burst = 3; typ(&mut m, "@"); assert!(ed(&m).pick.is_some(), "a real @ after the IME is done opens it again");
        // full-width characters typed WITHOUT the IME saying so are plain text
        let mut m = pm(); typ(&mut m, "＠"); typ(&mut m, "／"); assert!(ed(&m).pick.is_none());
        // paste / voice insert never triggers
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().ed.insert_str("@"); assert!(ed(&m).pick.is_none());
    }
    #[test] fn big_folders_are_cut_off_quickly_and_one_scan_serves_many_keystrokes() {
        let p = std::env::temp_dir().join(format!("hachiware-p98-big-{}", std::process::id()));
        for i in 0..300 { put(&p.join(format!("d{}/f{}.txt", i % 10, i)), ""); }
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().cwd = p.to_string_lossy().to_string();
        let t = std::time::Instant::now(); typ(&mut m, "@"); assert!(t.elapsed().as_millis() < 1000);
        let n0 = ed(&m).pick.as_ref().unwrap().items.len(); assert_eq!(n0, 300);
        typ(&mut m, "f29"); assert_eq!(ed(&m).pick.as_ref().unwrap().items.len(), n0, "keystrokes filter the cached items; no rescan");
        assert_eq!(names(&m).len(), 11, "f29, f290..f299");
        let (_, cut) = hachiware::trigger::scan_files(&p, 50, 1000); assert!(cut);
        // a missing folder: a clear note instead of a list
        let mut m = pm(); m.sessions.get_mut(&1).unwrap().cwd = "C:/definitely/not/here".into(); typ(&mut m, "@"); assert!(ed(&m).pick.is_none() && ed(&m).note.contains("作業フォルダ"));
    }
}

mod prod105_tests { // selecting chat text: the pure part (which text lies between two positions) and the Ctrl+C gate
    use super::*;
    fn sess() -> Sess {
        let mut s = Sess::default();
        s.blocks = vec![Blk::User("first question".into()), Blk::Asst("answer one 😀 end".into()),
            Blk::Tool { id: "t".into(), name: "Bash".into(), input: "ls".into(), raw: "{}".into(), result: Some("ok".into()), open: false },
            Blk::Asst("answer two".into())];
        s
    }
    #[test] fn within_one_block() { let s = sess(); assert_eq!(sel_extract(&s, Pos(0, 6), Pos(0, 14)), "question"); }
    #[test] fn across_blocks_skips_a_folded_tool_and_joins_with_a_blank_line() {
        let s = sess(); assert_eq!(sel_extract(&s, Pos(0, 6), Pos(3, 6)), "question\n\nanswer one 😀 end\n\nanswer");
    }
    #[test] fn an_opened_tool_body_is_selectable() {
        let mut s = sess(); if let Blk::Tool { open, .. } = &mut s.blocks[2] { *open = true; }
        assert!(sel_extract(&s, Pos(1, 0), Pos(3, 0)).contains("── 結果 ──\nok"));
    }
    #[test] fn a_backwards_drag_gives_the_same_text() { let s = sess(); assert_eq!(sel_extract(&s, Pos(3, 6), Pos(0, 6)), sel_extract(&s, Pos(0, 6), Pos(3, 6))); }
    #[test] fn offsets_past_the_end_and_stale_blocks_never_panic() {
        let s = sess();
        assert_eq!(sel_extract(&s, Pos(0, 0), Pos(0, 9999)), "first question");
        assert_eq!(sel_extract(&s, Pos(99, 5), Pos(120, 7)), "");
        assert_eq!(sel_extract(&s, Pos(3, 9999), Pos(1, 0)), "answer one 😀 end\n\nanswer two");
    }
    #[test] fn emoji_are_cut_on_utf16_units_without_breaking() {
        let s = sess(); // "answer one " is 11 units, the emoji takes 2
        assert_eq!(sel_extract(&s, Pos(1, 11), Pos(1, 13)), "😀");
        assert_eq!(sel_extract(&s, Pos(1, 11), Pos(1, 12)), "\u{fffd}", "half a pair is replaced, never a panic or a lone surrogate");
    }
    #[test] fn the_streaming_text_is_the_block_after_the_last() {
        let mut s = sess(); s.partial = "typing now".into();
        assert_eq!(sel_extract(&s, Pos(3, 7), Pos(4, 6)), "two\n\ntyping");
    }
    #[test] fn ctrl_c_prefers_the_selection_of_the_open_session_only() {
        let mut m = Model::new(); m.sessions.insert(1, sess()); m.cur = Some(1);
        assert_eq!(sel_copy_text(&m), None, "no selection");
        m.sel = Some(Sel { sid: 1, a: Pos(0, 0), f: Pos(0, 5), down: false }); assert_eq!(sel_copy_text(&m).as_deref(), Some("first"));
        m.sel = Some(Sel { sid: 2, a: Pos(0, 0), f: Pos(0, 5), down: false }); assert_eq!(sel_copy_text(&m), None, "another session's selection is not copied");
        m.sel = Some(Sel { sid: 1, a: Pos(0, 3), f: Pos(0, 3), down: false }); assert_eq!(sel_copy_text(&m), None, "an empty range copies nothing");
    }
    #[test] fn typing_ends_the_selection_but_a_control_character_does_not() {
        let mut m = Model::new(); m.sessions.insert(1, sess()); m.cur = Some(1);
        m.sel = Some(Sel { sid: 1, a: Pos(0, 0), f: Pos(0, 5), down: false });
        chat_char(&mut m, '\u{3}'); assert!(m.sel.is_some(), "the WM_CHAR of Ctrl+C itself keeps it");
        chat_char(&mut m, 'a'); assert!(m.sel.is_none());
    }
}

#[cfg(test)]
mod prod137_tests { // the sidebar header icons sit on five disjoint cells; the Board cell is reachable by its own centre in normal and Board views
    use super::*;
    fn overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool { a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom }
    fn dot_hit(r: D2D_RECT_F) -> D2D_RECT_F { let cx = (r.left + r.right) / 2.0; rect(cx - 17.0, r.top, cx + 17.0, r.bottom) }
    #[test] fn top_header_cells_are_disjoint_in_every_theme() {
        let cells: Vec<D2D_RECT_F> = (0..5).map(top_btn).collect();
        for i in 0..cells.len() { for j in i + 1..cells.len() {
            assert!(!overlap(cells[i], cells[j]), "top cells {i} and {j} overlap (non-dot hit rects)");
            assert!(!overlap(dot_hit(cells[i]), dot_hit(cells[j])), "top cells {i} and {j} overlap (dot hit rects)");
        } }
        assert_eq!((board_btn().left, board_btn().right), (cells[2].left, cells[2].right));
        assert!(cells.iter().all(|r| r.left >= 18.0 && r.right <= SIDEBAR_W - 16.0), "cells stay inside the sidebar margin");
    }
    #[test] fn board_centre_resolves_to_board_toggle_not_another_top_icon() {
        // same five actions the header places; the dot look narrows an icon cell's hit to 34px around its centre
        let acts = [Act::New, Act::NewOrch, Act::BoardToggle, Act::AgentMenu, Act::JumpUnread];
        for dot in [false, true] {
            let hits: Vec<Hit> = (0..5).map(|i| { let r = top_btn(i); Hit { r: if dot { dot_hit(r) } else { r }, a: acts[i].clone() } }).collect();
            for (i, hh) in hits.iter().enumerate() {
                let (cx, cy) = ((hh.r.left + hh.r.right) / 2.0, (hh.r.top + hh.r.bottom) / 2.0);
                assert_eq!(act_label(&hit_at(&hits, cx, cy).expect("centre of an icon must hit")), act_label(&acts[i]), "centre of slot {i}");
            }
            let (bx, by) = ((board_btn().left + board_btn().right) / 2.0, (board_btn().top + board_btn().bottom) / 2.0);
            assert_eq!(act_label(&hit_at(&hits, bx, by).unwrap()), "board_toggle");
        }
    }
    #[test] fn board_view_uses_the_same_board_cell_as_the_list_view() {
        let s = include_str!("ui.rs");
        let b = s.find("unsafe fn draw_board").unwrap(); let e = s[b..].find("unsafe fn board_card").unwrap(); let board = &s[b..b + e];
        let i = s.find("unsafe fn draw_inner").unwrap(); let ie = s[i..].find("/// libghostty-vt render state").unwrap(); let inner = &s[i..i + ie];
        assert!(board.contains("board_btn()") && inner.contains("board_btn()"), "both views must draw the Board toggle through board_btn()");
        assert_eq!(inner.matches("board_btn()").count(), 1, "the normal view draws Board in every theme (not only the dot look)");
        assert!(inner.matches("top_btn(3)").count() >= 1 && board.matches("top_btn(3)").count() >= 1, "both views place the picker door on the same slot");
    }
}

#[cfg(test)]
mod prod143_vt_tests { // the DLL really does what the selection relies on: wide cells, soft wrap, trailing blanks, scrolling
    use super::*;
    fn term(cols: u16, rows: u16, text: &str) -> Term { let t = Term::new(cols, rows); t.write(text.as_bytes()); t }
    fn sel(t: &Term, a: (u16, u16), b: (u16, u16)) -> String { assert!(t.select(a, b)); t.selection_text().unwrap_or_default() }
    #[test] fn trailing_blanks_are_dropped_and_rows_joined() {
        let t = term(20, 5, "abc   \r\ndef\r\n");
        assert_eq!(sel(&t, (0, 0), (19, 1)), "abc\ndef");
        assert_eq!(sel(&t, (19, 1), (0, 0)), "abc\ndef"); // dragged backwards
    }
    #[test] fn wide_characters_are_never_cut() {
        let t = term(20, 5, "a日本語b");
        assert_eq!(sel(&t, (0, 0), (19, 0)), "a日本語b");
        assert_eq!(sel(&t, (1, 0), (3, 0)), "日本"); // ends on the lead cell of 本
        assert_eq!(sel(&t, (2, 0), (4, 0)), "日本"); // starts and ends on the second half
    }
    #[test] fn a_soft_wrapped_line_copies_as_one_line() {
        let t = term(10, 5, "0123456789ABCDE\r\nx");
        assert_eq!(sel(&t, (0, 0), (9, 2)), "0123456789ABCDE\nx");
    }
    #[test] fn the_selection_follows_the_text_as_output_scrolls() {
        let t = term(20, 3, "one\r\ntwo\r\nthree");
        assert_eq!(sel(&t, (0, 1), (19, 1)), "two");
        t.write(b"\r\nfour"); // scrolls by one row
        assert_eq!(t.selection_text().as_deref(), Some("two"));
        assert!(t.extend_selection((19, 1))); assert_eq!(t.selection_text().as_deref(), Some("two\nthree"));
        t.write(b"\r\n5\r\n6\r\n7");
        assert_eq!(t.selection_text().as_deref(), Some("two\nthree")); // off screen, still the same text
        t.clear_selection(); assert_eq!(t.selection_text(), None);
    }
}

#[cfg(test)]
mod prod143_tests { // the gesture and the Ctrl+C split, on the same functions the window runs
    use super::*;
    const C: VIRTUAL_KEY = VIRTUAL_KEY(b'C' as u16);
    fn model() -> Model {
        let mut m = Model::new(); m.cur = Some(1);
        let t = Term::new(20, 5); t.write("hello world\r\n日本語".as_bytes());
        m.terms.insert(7, TermUi { sid: 1, term: t, blocks: vec![], view: None });
        TAREAS.with(|a| *a.borrow_mut() = vec![(7, 100.0, 50.0, 300.0, 150.0, 10.0, 20.0)]);
        m
    }
    fn drag(m: &mut Model, a: (f32, f32), b: (f32, f32)) { assert!(term_sel_down(m, a.0, a.1)); term_sel_move(m, b.0, b.1); term_sel_up(m); }
    fn ctrl_c(m: &mut Model, shift: bool, repeat: bool) -> Option<Option<String>> { term_copy_key(m, C, true, false, shift, repeat) }
    #[test] fn ctrl_c_with_a_selection_copies_and_does_not_interrupt() {
        let mut m = model(); drag(&mut m, (101.0, 55.0), (148.0, 55.0));
        assert_eq!(ctrl_c(&mut m, false, false), Some(Some("hello".into())));
        assert_eq!(term_selected(&m), None);
        assert_eq!(ctrl_c(&mut m, false, true), Some(None)); // key repeat of the copy
        assert_eq!(ctrl_c(&mut m, false, false), None); // a fresh press interrupts again
        m.eat_char = None; assert_eq!(term_char(&mut m, '\u{3}'), Some(vec![3]));
    }
    #[test] fn a_selection_scrolled_off_screen_still_copies_the_same_text() {
        for lines in [20, 5000] {
            let mut m = model(); drag(&mut m, (101.0, 55.0), (148.0, 55.0));
            m.terms[&7].term.write("\r\nnoise".repeat(lines).as_bytes());
            assert_eq!(ctrl_c(&mut m, false, false), Some(Some("hello".into())), "after {lines} lines");
        }
    }
    #[test] fn a_one_pixel_wobble_across_a_cell_border_selects_nothing() {
        let mut m = model(); drag(&mut m, (109.5, 69.5), (110.5, 70.5));
        assert_eq!((term_selected(&m), ctrl_c(&mut m, false, false)), (None, None));
    }
    #[test] fn ctrl_c_without_a_selection_is_the_interrupt_and_ctrl_shift_c_never_is() {
        let mut m = model(); m.focus = Focus::Term(7);
        assert_eq!(ctrl_c(&mut m, false, false), None); assert_eq!(ctrl_c(&mut m, true, false), Some(None));
        m.eat_char = Some('\u{3}'); assert_eq!(term_char(&mut m, '\u{3}'), None); // the consumed press's WM_CHAR is dropped
    }
    #[test] fn ctrl_shift_c_copies_japanese_and_a_plain_click_selects_nothing() {
        let mut m = model(); drag(&mut m, (101.0, 75.0), (290.0, 75.0));
        assert_eq!(ctrl_c(&mut m, true, false), Some(Some("日本語".into())));
        drag(&mut m, (105.0, 55.0), (105.0, 55.0)); assert_eq!(term_selected(&m), None);
    }
    #[test] fn typing_block_view_and_other_focus_end_or_ignore_the_selection() {
        let mut m = model(); drag(&mut m, (101.0, 55.0), (148.0, 55.0));
        assert_eq!(term_char(&mut m, 'a'), Some(b"a".to_vec())); assert_eq!(term_selected(&m), None);
        drag(&mut m, (101.0, 55.0), (148.0, 55.0));
        m.focus = Focus::Chat; assert_eq!((term_selected(&m), ctrl_c(&mut m, false, false)), (None, None));
        m.focus = Focus::Term(7); m.terms.get_mut(&7).unwrap().view = Some(0); assert_eq!(term_selected(&m), None);
    }
}

#[cfg(test)]
mod prod144_tests { // the wheel on a pane, on the same function the window runs
    use super::*;
    const UP: &[u8] = b"\x1b[A";
    fn model(lines: usize) -> Model {
        let mut m = Model::new(); m.cur = Some(1);
        let t = new_pane_term(20, 5);
        for i in 0..lines { t.write(format!("\r\nrow {i}").as_bytes()); }
        m.terms.insert(7, TermUi { sid: 1, term: t, blocks: vec![], view: None });
        TAREAS.with(|a| *a.borrow_mut() = vec![(7, 100.0, 50.0, 300.0, 150.0, 10.0, 20.0)]);
        m
    }
    fn term(m: &Model) -> &Term { &m.terms[&7].term }
    fn wheel(m: &mut Model, n: f32) -> Vec<u8> { term_wheel(m, 150.0, 100.0, n, false).expect("on the pane").1 }
    fn top_row(m: &Model) -> String { assert!(term(m).select((0, 0), (19, 0))); let t = term(m).selection_text().unwrap_or_default(); term(m).clear_selection(); t }
    fn at_bottom(m: &Model) -> bool { let s = term(m).scrollbar(); s.offset + s.len == s.total }
    fn drag_top_row(m: &mut Model) { assert!(term_sel_down(m, 101.0, 55.0)); term_sel_move(m, 290.0, 55.0); term_sel_up(m); }
    #[test] fn wheel_reaches_old_output_and_comes_back() {
        let mut m = model(3000);
        assert_eq!(top_row(&m), "row 2995");
        assert!(wheel(&mut m, 1.0).is_empty()); assert_eq!(top_row(&m), "row 2992");
        wheel(&mut m, 100.0); assert_eq!(top_row(&m), "row 2692"); assert!(!at_bottom(&m));
        for _ in 0..100 { wheel(&mut m, -40.0); }
        assert!(at_bottom(&m)); assert_eq!(top_row(&m), "row 2995");
    }
    #[test] fn history_is_far_more_than_the_librarys_one_page() {
        let mut m = model(3000); for _ in 0..200 { wheel(&mut m, 33.0); }
        assert_eq!(term(&m).scrollbar().offset, 0); assert_eq!(top_row(&m), ""); // the blank row before "row 0"
    }
    #[test] fn output_keeps_a_scrolled_view_still_and_typing_returns_to_the_bottom() {
        let mut m = model(100); wheel(&mut m, 2.0); let seen = top_row(&m);
        term(&m).write(b"\r\nnew\r\nnew"); assert_eq!(top_row(&m), seen); assert!(!at_bottom(&m));
        m.focus = Focus::Term(7); m.eat_char = Some('\u{3}'); assert_eq!(term_char(&mut m, '\u{3}'), None); assert!(!at_bottom(&m)); // a copy key sends nothing
        assert_eq!(term_char(&mut m, 'a'), Some(b"a".to_vec())); assert!(at_bottom(&m));
    }
    #[test] fn touchpad_fractions_add_up() {
        let mut m = model(100); let before = term(&m).scrollbar().offset;
        for _ in 0..10 { wheel(&mut m, 0.1); }
        assert!((2..=3).contains(&(before - term(&m).scrollbar().offset)));
    }
    #[test] fn a_selection_made_while_scrolled_copies_what_is_shown_and_survives_scrolling() {
        let mut m = model(100); wheel(&mut m, 5.0); let seen = top_row(&m); drag_top_row(&mut m);
        assert_eq!(m.tsel_text, seen); wheel(&mut m, 3.0); wheel(&mut m, -100.0 / 3.0);
        assert_eq!(term_copy_key(&mut m, VIRTUAL_KEY(b'C' as u16), true, false, false, false), Some(Some(seen)));
    }
    #[test] fn wheel_during_a_drag_extends_into_the_history() {
        let mut m = model(100); assert!(term_sel_down(&mut m, 101.0, 55.0)); // top row "row 95", not moved yet
        term_wheel(&mut m, 101.0, 55.0, 1.0, false); term_sel_up(&mut m); // the pointer stays put and is now over "row 92"
        assert_eq!(m.tsel_text, "row 92\nrow 93\nrow 94\nr");
    }
    #[test] fn a_band_whose_rows_left_the_history_is_dropped_but_still_copies() {
        let mut m = model(10); m.terms[&7].term.set_scrollback(1, 1); drag_top_row(&mut m); let seen = m.tsel_text.clone(); assert!(!seen.is_empty());
        for _ in 0..50 { term(&m).write("\r\nnoise".repeat(100).as_bytes()); }
        term_sel_check(&mut m, 7);
        assert_eq!(term(&m).selection_text(), None);
        assert_eq!(term_copy_key(&mut m, VIRTUAL_KEY(b'C' as u16), true, false, false, false), Some(Some(seen)));
    }
    #[test] fn a_program_with_mouse_reporting_gets_the_wheel_and_shift_scrolls_history() {
        let mut m = model(100); term(&m).write(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(wheel(&mut m, 1.0), b"\x1b[<64;6;3M"); assert_eq!(wheel(&mut m, -2.0), b"\x1b[<65;6;3M".repeat(2)); assert!(at_bottom(&m));
        assert!(term_wheel(&mut m, 150.0, 100.0, 1.0, true).unwrap().1.is_empty()); assert!(!at_bottom(&m));
    }
    #[test] fn the_alternate_screen_gets_arrow_keys() {
        let mut m = model(100); term(&m).write(b"\x1b[?1049h");
        assert_eq!(wheel(&mut m, 1.0), UP.repeat(3));
    }
    #[test] fn off_the_pane_and_block_view_are_left_to_the_chat() {
        let mut m = model(100);
        assert!(term_wheel(&mut m, 40.0, 100.0, 1.0, false).is_none());
        TAREAS.with(|a| a.borrow_mut().clear()); // a pane in block view is not registered
        assert!(term_wheel(&mut m, 150.0, 100.0, 1.0, false).is_none());
    }
}
