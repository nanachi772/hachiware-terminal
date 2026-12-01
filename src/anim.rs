//! prod19: everything about WHEN the UI animates and WHAT the mascot looks like, as pure functions (unit-tested; the window only draws).
//! Rules this file enforces (spec 6, prod19): idle = 0 fps (`next_wake` is None), at most ~30 fps otherwise, lamps move only while
//! a session runs / waits for a decision / just finished, scene presets (通常 / 集中 / 省電) gate all of it, the head pattern of the
//! hachiware cat is copied from `CAT` in every pose and never redrawn.

pub const FRAME_MS: u64 = 140; // one animation frame: lamp pulse, blink step, tail step (7 fps, far below the 30 fps ceiling)
pub const WAKE_MS: u64 = 70; // timer period while something moves (a frame is never missed; the repaint is skipped when the frame did not change)
pub const SLEEP_AFTER_MS: u64 = 60_000; // no input for this long: the mascot lies down and the window stops drawing
pub const RIPPLE_MS: u64 = 3 * 6 * FRAME_MS; // "done": three waves, then still
pub const STRETCH_MS: u64 = 2_100; // the mascot stretches once

/// 通常 = lamps and mascot move; 集中 = static icons only; 省電 = everything stopped (the mascot is a still icon too).
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Scene { Normal, Focus, Eco }
impl Scene {
    pub fn parse(s: &str) -> Scene { match s { "focus" => Scene::Focus, "eco" => Scene::Eco, _ => Scene::Normal } }
    pub fn name(self) -> &'static str { match self { Scene::Normal => "normal", Scene::Focus => "focus", Scene::Eco => "eco" } }
    pub fn next(self) -> Scene { match self { Scene::Normal => Scene::Focus, Scene::Focus => Scene::Eco, Scene::Eco => Scene::Normal } }
    pub fn moves(self) -> bool { self == Scene::Normal }
}

/// What a session's lamp shows. Approval = a human must decide (blinks); Input = the turn ended and it waits for the next instruction.
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Kind { Running, Approval, Input, Done, Limit, Error }
/// Derives the lamp kind from what the host already sends (state, pending approvals, the last notification text). No host change needed.
pub fn kind_of(state: &str, pending: u64, last_note: &str) -> Kind {
    match state {
        "running" => Kind::Running,
        "waiting" if pending > 0 => Kind::Approval,
        "waiting" if last_note.starts_with("使用制限") => Kind::Limit,
        "waiting" if last_note.starts_with("エラー") => Kind::Error,
        "waiting" => Kind::Input,
        _ => Kind::Done,
    }
}

/// prod59: Board column for a session (0 キュー, 1 実行中, 2 承認待ち, 3 インプット待ち, 4 レビュー待ち). Pure mapping of the lamp kind;
/// `started` = the session has run at least one turn (host `turns` > 0). A never-run session that waits is still in the queue.
pub fn board_col(k: Kind, started: bool) -> usize {
    match k { Kind::Limit => 0, Kind::Running => 1, Kind::Approval => 2, Kind::Input => if started { 3 } else { 0 }, Kind::Done | Kind::Error => 4 }
}

pub fn phase(now_ms: u64) -> u64 { now_ms / FRAME_MS }
/// Waiting-for-a-decision blink: two quick blinks, then a pause (8 frames) - clearly different from the running pulse.
pub fn approval_on(ph: u64) -> bool { matches!(ph % 8, 0 | 2) }
/// Frame index (0..6) of the done-ripple, or None once the three waves are over (the lamp is then the still ring).
pub fn ripple_frame(since_ms: u64) -> Option<usize> { if since_ms < RIPPLE_MS { Some((since_ms / FRAME_MS % 6) as usize) } else { None } }

/// What currently needs the screen to keep changing.
#[derive(Clone, Copy, Default)]
pub struct AnimIn { pub running: bool, pub approval: bool, pub ripple_left_ms: u64, pub stretch_left_ms: u64, pub idle_ms: u64, pub mascot_shown: bool }
/// Milliseconds until the next repaint is needed, or None = nothing may be drawn until an event arrives (0 fps).
/// A live animation asks for `WAKE_MS`; otherwise only the one-off "fall asleep" moment is scheduled.
pub fn next_wake(scene: Scene, i: &AnimIn) -> Option<u64> {
    if !scene.moves() { return None; }
    if i.running || i.approval || i.ripple_left_ms > 0 || i.stretch_left_ms > 0 { return Some(WAKE_MS); }
    if i.mascot_shown && i.idle_ms < SLEEP_AFTER_MS { return Some(WAKE_MS); } // prod53: an awake cat in the normal scene keeps a faint life (blink, a flick of the tail tip); the window repaints only when that frame changes. Asleep (idle >= 60 s) = no timer
    None
}

// ------------------------------------------------------------------ mascot
#[derive(Clone, Copy, PartialEq, Debug)] pub enum Pose { Sit, Sleep, Watch, Alert, Stretch, Curl, Down }
/// The perch cat's pose: the most urgent session decides (a decision to make > an error > a limit stop > running > a fresh finish > idle).
pub fn pose_for(top: Option<Kind>, stretching: bool, idle_ms: u64) -> Pose {
    match top {
        Some(Kind::Approval) => Pose::Alert,
        Some(Kind::Error) => Pose::Down,
        Some(Kind::Limit) => Pose::Curl,
        Some(Kind::Running) => Pose::Watch,
        _ if stretching => Pose::Stretch,
        _ if idle_ms >= SLEEP_AFTER_MS => Pose::Sleep,
        _ => Pose::Sit,
    }
}
/// The most urgent kind among sessions (None = no session).
pub fn most_urgent(kinds: &[Kind]) -> Option<Kind> {
    let rank = |k: &Kind| match k { Kind::Approval => 5, Kind::Error => 4, Kind::Limit => 3, Kind::Running => 2, Kind::Input => 1, Kind::Done => 0 };
    kinds.iter().max_by_key(|k| rank(k)).copied()
}

/// The hachiware head (16x16, same rows the app icon uses; the head pattern is rows 6..=9 and is the ONLY thing never changed between poses).
pub const CAT: [&str; 16] = [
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
/// rows the head is drawn below the top of the sprite (the lying poses sit lower)
pub fn head_dy(p: Pose) -> i32 { 2 + match p { Pose::Down | Pose::Sleep | Pose::Stretch => 1, Pose::Curl => 2, _ => 0 } }
/// prod86: columns the head is drawn right of the sprite's left edge (the stretching cat's head sits right so the forepaws reach out in front of the face)
pub fn head_dx(p: Pose) -> i32 { if p == Pose::Stretch { 2 } else { 0 } }
pub const PATTERN_ROWS: std::ops::RangeInclusive<usize> = 6..=9;
pub const SPR_W: usize = 22;
pub const SPR_H: usize = 26;

/// The eye cells of a pose, in head coordinates (CAT's own eye row 11 is cleared first; eyes never touch the pattern rows 6..=9).
fn eyes(p: Pose) -> Vec<(usize, usize)> {
    let pair = |rows: &[usize], dx: usize| -> Vec<(usize, usize)> { rows.iter().flat_map(|&r| [4 + dx, 5 + dx, 10 + dx, 11 + dx].map(|c| (c, r))).collect() };
    match p {
        Pose::Alert => pair(&[10, 11, 12], 0),                    // wide open
        Pose::Watch => { let mut v = pair(&[11, 12], 0); for e in v.iter_mut() { if e.0 >= 10 { e.0 += 1; } else { e.0 -= 1; } } v } // prod37: eyes set one column wider apart, so two dots of gap separate each eye from the mouth (cols 7-8) and they never read as one shape
        Pose::Sleep | Pose::Curl | Pose::Stretch => pair(&[11], 0), // prod91/92: closed at the open eye's own row 11 (row 12 is the mouth's row)
        Pose::Sit | Pose::Down => pair(&[11, 12], 0),
    }
}

/// The mascot as SPR_W x SPR_H rows of 'X' / '.'. `tail` = -2..=2 sway (only meaningful while Watch; the others pass 0).
/// prod84: where the running cat's tail is heading (-4..4 around the swing, the spring then lags and halves it). The old 1.2 / 2.0 amplitude came out of the spring as
/// ~0.6 / ~1.0 and rounded to 0 / +-1, so the tail looked still; 3.2 / 4.0 reaches the full +-2 lean (tip 3 dots = 9 px at pitch 3). `secs` = wall clock in seconds.
/// prod87: the swing runs at TAIL_OMEGA rad/s (period 0.90 s = 6.4 frames; it was 3.5 rad/s = 1.80 s) so a running cat's tail is clearly quicker than the idle cat's;
/// `RUN_TAIL_W` is the spring's natural frequency matched to it (w = 9 > omega = 7 gives a critically damped gain of 1/(1+(7/9)^2) = 0.62, so the 3.2 / 4.0 targets reach +-2.0 / +-2.5 = the full lean on every swing, at the quicker tempo).
pub const TAIL_OMEGA: f32 = 7.0; pub const RUN_TAIL_W: f32 = 9.0;
/// prod93: secs is f64 and the phase is wrapped before the f32 sin, so epoch seconds (1.7e9, where f32 steps by 128 s) still swing.
pub fn tail_target(streaming: bool, secs: f64) -> f32 { (if streaming { 4.0 } else { 3.2 }) * ((secs * TAIL_OMEGA as f64).rem_euclid(std::f64::consts::TAU) as f32).sin() }
pub fn sprite(p: Pose, tail: i32) -> Vec<String> {
    let mut g = vec![vec![b'.'; SPR_W]; SPR_H];
    let mut set = |x: i32, y: i32| { if x >= 0 && y >= 0 && (x as usize) < SPR_W && (y as usize) < SPR_H { g[y as usize][x as usize] = b'X'; } };
    let hdy: i32 = head_dy(p);
    for (r, row) in CAT.iter().enumerate() { for (c, ch) in row.bytes().enumerate() {
        if ch != b'X' { continue; }
        if r == 11 && matches!(c, 4 | 5 | 10 | 11) { continue; }            // CAT's own eyes: replaced per pose
        if r == 1 && p == Pose::Down { continue; }                            // ear tips folded down
        set(c as i32 + head_dx(p), r as i32 + hdy);
    } }
    if p == Pose::Alert { for x in [1, 14] { set(x, hdy); } }                // ears stand a row taller
    for (c, r) in eyes(p) { set(c as i32 + head_dx(p), r as i32 + hdy); }
    let b = hdy + 15; // first row under the chin
    match p {
        Pose::Sit | Pose::Watch | Pose::Alert | Pose::Down => {
            for (i, row) in ["...X........X...", "...X........X...", "..X..........X..", "..X...X..X...X..", "..XXXXXXXXXXXX.."].iter().enumerate() {
                for (c, ch) in row.bytes().enumerate() { if ch == b'X' { set(c as i32, b + i as i32); } } }
            let by = b + 3; // tail rises from the right of the body; `tail` leans it
            for i in 1..=6 { set(15 + (i + 1) / 2 + (tail * i) / 4, by - i); }
        }
        // prod37: the lying poses say their posture by outline (side view, head on the left, never drawn inside the head box)
        Pose::Sleep => { // prone, head down on the front paws: a loaf-shaped back rises behind the head, paws and the floor line under the chin, the tail curls in front
            let hump = ["..XXXX...", ".X....X..", "X......X.", "X......X.", "X......X.", "X......X."];
            for (i, row) in hump.iter().enumerate() { for (c, ch) in row.bytes().enumerate() { if ch == b'X' { set(14 + c as i32, b - 5 + i as i32); } } }
            for c in 1..22 { set(c, b + 1); }                       // the floor / belly line
            for c in [3, 4, 9, 10] { set(c, b); }                    // two front paws tucked under the chin
        }
        Pose::Curl => { // a ball: the outline of a filled ellipse hugging the head from below and behind (pixels inside the head box are skipped)
            let (cx, cy, rx, ry) = (11.0f32, (b + 1) as f32, 10.8f32, 4.6f32);
            let inn = |x: i32, y: i32| (((x as f32 - cx) / rx).powi(2) + ((y as f32 - cy) / ry).powi(2)) <= 1.0;
            for y in (b - 6)..(b + 6) { for x in 0..SPR_W as i32 {
                let edge = inn(x, y) && !(inn(x - 1, y) && inn(x + 1, y) && inn(x, y - 1) && inn(x, y + 1));
                if edge && !((1..=14).contains(&x) && y <= hdy + 14) { set(x, y); }
            } }
        }
        // prod86: a rounded bow-stretch. The head sits 2 cols right (head_dx) so the forepaws reach out in front of the face; a neck post drops from the chin to the
        // foreleg, the back rises in one smooth curve over the shoulders to a round rump (the body is no longer a flat strip far to the right of the face)
        Pose::Stretch => {
            // prod90: the chest rounds into the foreleg (was a square corner at (6, b+4)): the neck drops straight for 3 rows, then eases 1-1 into the foreleg top
            for y in b..b + 3 { set(6, y); } set(5, b + 3);         // neck, left side (under the chin), curving out toward the foreleg
            for c in 2..5 { set(c, b + 4); } set(1, b + 5);         // top of the foreleg + the rounded paw tip, past the face
            for c in 1..13 { set(c, b + 6); }                       // floor under the forelegs
            for (x, y) in [(13, b + 5), (14, b + 5), (15, b + 4), (16, b + 4)] { set(x, y); } // belly line rising
            for (x, y) in [(14, b), (15, b), (16, b - 1), (17, b - 2), (18, b - 3), (19, b - 4)] { set(x, y); } // back: one curve from the chin over the shoulders to the rump
            // prod88: a round rump and a curved tail (was a straight col-20 line from tail tip to foot): the edge bulges to col 20 for 4 rows and eases back in above and below
            for (x, y) in [(20, b - 3), (20, b - 2), (20, b - 1), (20, b), (20, b + 1), (19, b + 2), (19, b + 3), (19, b + 4), (19, b + 5)] { set(x, y); }
            for y in (b + 4)..(b + 6) { set(17, y); } for c in 16..20 { set(c, b + 6); } // front of the hind leg + the foot
            for (x, y) in [(19, b - 5), (20, b - 6), (20, b - 7), (19, b - 8), (18, b - 8)] { set(x, y); } // the tail rises from the rump and curls over
        }
    }
    if p == Pose::Alert { for (i, row) in [".XXX.", "X...X", "....X", "..XX.", "..X..", ".....", "..X.."].iter().enumerate() { for (c, ch) in row.bytes().enumerate() { if ch == b'X' { set(16 + c as i32, hdy + 1 + i as i32); } } } }
    g.into_iter().map(|r| String::from_utf8(r).unwrap()).collect()
}

/// prod23: the one main cat says the state by MOTION as well as pose. `ph` = animation phase (0 when the scene does not move, which is the full still picture).
/// Alert: the "?" and the raised ears blink on the approval rhythm. Watch: a slow blink every 8th frame (on top of the tail sway). Other poses are still,
/// so idle / limit / error cost nothing (0 fps rule). The head pattern rows are never touched.
/// prod53: the awake idle cat's life signs by phase: (blink, tail-tip flick). A blink is one frame every ~4 s, the flick four frames every ~9 s (a running cat blinks every 8th frame and sways its tail all the time, so the difference stays clear).
pub fn idle_motion(ph: u64) -> (bool, bool) { (ph % 30 == 29, (50..54).contains(&(ph % 64))) }
pub fn sprite_at(p: Pose, tail: i32, ph: u64) -> Vec<String> {
    let (blink, flick) = idle_motion(ph); let tail = if p == Pose::Sit && tail == 0 && flick { 1 } else { tail };
    let mut rows: Vec<Vec<u8>> = sprite(p, tail).into_iter().map(String::into_bytes).collect();
    let hdy = head_dy(p) as usize;
    match p {
        Pose::Alert if !approval_on(ph) => {
            for x in [1usize, 14] { rows[hdy][x] = b'.'; }                                   // ears relax
            for y in (hdy + 1)..(hdy + 8) { for x in 16..21 { rows[y][x] = b'.'; } }         // the "?" is off
        }
        Pose::Sit if blink => { for (c, r) in eyes(p) { if r == 11 { rows[r + hdy][c] = b'.'; } } } // a slow blink while sitting awake
        Pose::Watch if ph % 8 == 7 => { for (c, r) in eyes(p) { if r == 11 { rows[r + hdy][c] = b'.'; } } } // blink: the upper eye row closes
        _ => {}
    }
    if p == Pose::Watch { for (left, st) in [(false, ear_turn(ph, 24, 8)), (true, ear_turn(ph, 40, 24))] { turn_ear(&mut rows, hdy, left, st); } }
    rows.into_iter().map(|r| String::from_utf8(r).unwrap()).collect()
}
/// prod89: a running cat's ear turns from facing forward (upright) to facing sideways (flattened, tip pointing out) and back. Stage per frame: 0 forward, 1 half turn, 2 sideways
/// (5 frames = 0.7 s: half, side, side, side, half). The right ear every 24 frames (~3.4 s), the left every 40 (~5.6 s); they overlap once per 120 frames and then both turn.
fn ear_turn(ph: u64, period: u64, start: u64) -> u8 { match ph % period { x if x == start || x == start + 4 => 1, x if x > start && x < start + 4 => 2, _ => 0 } }
/// Only CAT rows 1..=3 change (the pattern is rows 6..=9). Written for the left ear; the right one is its mirror (col c -> 15 - c).
fn turn_ear(rows: &mut [Vec<u8>], hdy: usize, left: bool, stage: u8) {
    let col = |c: usize| if left { c } else { 15 - c };
    let mut put = |c: usize, r: usize, on: bool| rows[r + hdy][col(c)] = if on { b'X' } else { b'.' };
    match stage {
        1 => { put(2, 1, false); put(0, 1, true); }                               // the tip bends out
        2 => { for (c, r) in [(1, 1), (2, 1), (1, 2), (3, 2), (1, 3)] { put(c, r, false); }
               for (c, r) in [(0, 2), (1, 2), (0, 3), (2, 3), (3, 3), (4, 3)] { put(c, r, true); } } // the ear lies flat, its tip pointing out
        _ => {}
    }
}

/// Small face for session rows and the shelf (11 x 8). `closed` = eyes shut (a finished session).
pub fn face(closed: bool) -> [&'static str; 8] {
    if closed { ["XX.......XX", "X.X.....X.X", "X....X....X", "X...X.X...X", "X..X...X..X", "X.........X", "X.XX...XX.X", ".XXXXXXXXX."] }
    else      { ["XX.......XX", "X.X.....X.X", "X....X....X", "X...X.X...X", "X..X...X..X", "X.........X", "X..X...X..X", ".XXXXXXXXX."] }
}

/// Critically damped spring: the tail follows its target with a delay instead of snapping (stable for dt up to ~0.2 s at these constants).
#[derive(Clone, Copy, Default)] pub struct Spring { pub x: f32, pub v: f32 }
impl Spring {
    pub fn step(&mut self, target: f32, dt: f32) { self.step_w(target, dt, 3.464) }
    /// `w` = natural frequency in rad/s. The step is cut into 4 sub-steps: at w = 7 and a 0.14 s tick, one Euler step sits on the stability edge and flips the tail every frame.
    pub fn step_w(&mut self, target: f32, dt: f32, w: f32) { let h = dt / 4.0; for _ in 0..4 { let a = w * w * (target - self.x) - 2.0 * w * self.v; self.v += a * h; self.x += self.v * h; } }
}

// ------------------------------------------------------------------ context gauge / outline helpers
/// Filled columns (0..=cols) of the context gauge; any use shows at least one column so "something is in there" stays visible.
/// prod34: the usage gauge's fill in finer units: `cols` columns x `steps` dot-heights each, the nearest to used/scale (any use shows at least one unit; over the scale = full).
pub fn gauge_units(used: u64, scale: u64, cols: usize, steps: usize) -> usize {
    if scale == 0 || used == 0 { 0 } else { (((used as f64 / scale as f64) * (cols * steps) as f64).round() as usize).clamp(1, cols * steps) }
}
pub fn gauge_cols(tokens: u64, max: u64, cols: usize) -> usize { if max == 0 || tokens == 0 { 0 } else { (((tokens as f64 / max as f64) * cols as f64).round() as usize).clamp(1, cols) } }
/// Outline jump: `starts` = y of each turn's top in content coordinates (ascending), `top` = the y now at the top of the view.
/// dir -1 = the previous turn (strictly above the top), +1 = the next one. Returns the turn index to bring to the top.
pub fn turn_step(starts: &[f32], top: f32, dir: i32) -> Option<usize> {
    if dir < 0 { starts.iter().rposition(|&y| y < top - 1.0) } else { starts.iter().position(|&y| y > top + 1.0) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn board_columns_follow_the_lamp_kind() {
        use Kind::*;
        for (k, st, col) in [(Running, true, 1), (Running, false, 1), (Approval, true, 2), (Input, true, 3), (Input, false, 0), (Limit, true, 0), (Done, true, 4), (Done, false, 4), (Error, true, 4)] {
            assert_eq!(board_col(k, st), col, "{k:?} started={st}");
        }
    }
    use super::*;
    const POSES: [Pose; 7] = [Pose::Sit, Pose::Sleep, Pose::Watch, Pose::Alert, Pose::Stretch, Pose::Curl, Pose::Down];
    fn dy_of(p: Pose) -> usize { head_dy(p) as usize }
    fn dx_of(p: Pose) -> usize { head_dx(p) as usize }
    fn at(s: &[String], x: usize, y: usize) -> bool { s[y].as_bytes()[x] == b'X' }

    #[test] fn idle_is_zero_fps() {
        let idle = AnimIn { idle_ms: SLEEP_AFTER_MS, mascot_shown: true, ..Default::default() };
        assert_eq!(next_wake(Scene::Normal, &idle), None);                                            // asleep, nothing running: no timer at all
        assert_eq!(next_wake(Scene::Normal, &AnimIn { idle_ms: 0, mascot_shown: true, ..Default::default() }), Some(WAKE_MS)); // prod53: awake = the faint idle life; it stops when the cat lies down
        assert_eq!(next_wake(Scene::Focus, &AnimIn { idle_ms: 0, mascot_shown: true, ..Default::default() }), None); assert_eq!(next_wake(Scene::Eco, &AnimIn { idle_ms: 0, mascot_shown: true, ..Default::default() }), None);
        assert_eq!(next_wake(Scene::Normal, &AnimIn::default()), None);                               // no mascot, nothing moving
    }
    #[test] fn animation_only_when_needed_and_under_30fps() {
        for i in [AnimIn { running: true, ..Default::default() }, AnimIn { approval: true, ..Default::default() }, AnimIn { ripple_left_ms: 1, ..Default::default() }, AnimIn { stretch_left_ms: 1, ..Default::default() }] {
            let w = next_wake(Scene::Normal, &i).unwrap(); assert!(w >= 34, "{w} ms would exceed 30 fps"); // 1000/30 = 33.3 ms
        }
    }
    #[test] fn focus_and_eco_never_animate() {
        let busy = AnimIn { running: true, approval: true, ripple_left_ms: 5, stretch_left_ms: 5, idle_ms: 0, mascot_shown: true };
        assert_eq!(next_wake(Scene::Focus, &busy), None); assert_eq!(next_wake(Scene::Eco, &busy), None);
        assert_eq!(Scene::Normal.next().next().next(), Scene::Normal); assert_eq!(Scene::parse("eco").name(), "eco"); assert_eq!(Scene::parse("???"), Scene::Normal);
    }
    #[test] fn the_awake_idle_cat_blinks_and_flicks_its_tail_tip_a_little() { // prod53
        let still = sprite_at(Pose::Sit, 0, 0); assert_eq!(still, sprite(Pose::Sit, 0));
        let blink = sprite_at(Pose::Sit, 0, 29); assert_ne!(blink, still, "a blink");
        let flick = sprite_at(Pose::Sit, 0, 50); assert_ne!(flick, still, "the tail tip moves");
        assert_eq!(sprite_at(Pose::Sit, 0, 29)[..], blink[..]); // deterministic
        for ph in 0..128 { let s = sprite_at(Pose::Sit, 0, ph); for r in PATTERN_ROWS { assert_eq!(&s[r + head_dy(Pose::Sit) as usize][..16], &sprite(Pose::Sit, 0)[r + head_dy(Pose::Sit) as usize][..16], "the head pattern never changes"); } }
        let moving = (0..64).filter(|p| idle_motion(*p) != (false, false)).count(); assert!(moving <= 6, "faint: {moving} of 64 frames differ");
        // a running cat blinks far more often than an idle one
        let w = (0..64).filter(|p| sprite_at(Pose::Watch, 0, *p) != sprite(Pose::Watch, 0)).count(); assert!(w >= 4 * (0..64).filter(|p| idle_motion(*p).0).count());
    }
    #[test] fn ripple_runs_three_waves_then_stills() {
        assert_eq!(ripple_frame(0), Some(0)); assert_eq!(ripple_frame(RIPPLE_MS - 1), Some(5)); assert_eq!(ripple_frame(RIPPLE_MS), None);
        let on = (0..8).filter(|p| approval_on(*p)).count(); assert_eq!(on, 2);
    }
    #[test] fn kinds_from_host_data() {
        assert_eq!(kind_of("running", 0, ""), Kind::Running); assert_eq!(kind_of("waiting", 1, ""), Kind::Approval);
        assert_eq!(kind_of("waiting", 0, "使用制限で停止"), Kind::Limit); assert_eq!(kind_of("waiting", 0, "エラー: x"), Kind::Error);
        assert_eq!(kind_of("waiting", 0, "完了: ok"), Kind::Input); assert_eq!(kind_of("done", 0, ""), Kind::Done);
        assert_eq!(most_urgent(&[Kind::Done, Kind::Running, Kind::Approval]), Some(Kind::Approval)); assert_eq!(most_urgent(&[]), None);
    }
    #[test] fn poses_follow_state() {
        assert_eq!(pose_for(Some(Kind::Approval), false, 0), Pose::Alert); assert_eq!(pose_for(Some(Kind::Running), false, 0), Pose::Watch);
        assert_eq!(pose_for(Some(Kind::Limit), false, 0), Pose::Curl); assert_eq!(pose_for(Some(Kind::Error), false, 0), Pose::Down);
        assert_eq!(pose_for(Some(Kind::Input), true, 0), Pose::Stretch); assert_eq!(pose_for(None, false, 0), Pose::Sit);
        assert_eq!(pose_for(None, false, SLEEP_AFTER_MS), Pose::Sleep);
    }
    /// The adopted head pattern is fixed: in EVERY pose and tail position the pattern rows equal CAT's, and no eye cell is on or beside a pattern cell.
    #[test] fn head_pattern_is_identical_in_every_pose() {
        for p in POSES { for t in -2..=2 {
            let s = sprite(p, t); assert_eq!((s.len(), s[0].len()), (SPR_H, SPR_W)); let dy = dy_of(p);
            for r in PATTERN_ROWS { for c in 0..16 { assert_eq!(at(&s, c + dx_of(p), r + dy), CAT[r].as_bytes()[c] == b'X', "{p:?} tail {t}: pattern cell ({c},{r}) differs"); } }
            for (c, r) in eyes(p) { for rr in PATTERN_ROWS { let pr = rr; for pc in 0..16 { if CAT[pr].as_bytes()[pc] == b'X' { assert!(!(c == pc && r == pr), "{p:?}: eye on pattern"); } } } assert!(!PATTERN_ROWS.contains(&r), "{p:?}: eye row {r} inside the pattern rows"); }
        } }
    }
    #[test] fn poses_differ_and_tail_sways() {
        let mut seen = std::collections::HashSet::new(); for p in POSES { seen.insert(sprite(p, 0)); } assert_eq!(seen.len(), POSES.len());
        assert_ne!(sprite(Pose::Watch, -2), sprite(Pose::Watch, 2)); assert_eq!(sprite(Pose::Sit, -2), sprite(Pose::Sit, -2));
        let a = face(false); let b = face(true); assert_ne!(a, b); assert!(a.iter().all(|r| r.len() == 11));
    }
    #[test] fn mascot_moves_by_state_and_keeps_the_pattern() { // prod23 #3
        assert_ne!(sprite_at(Pose::Alert, 0, 0), sprite_at(Pose::Alert, 0, 1), "alert blinks"); assert_eq!(sprite_at(Pose::Alert, 0, 0), sprite(Pose::Alert, 0), "phase 0 = the full picture");
        assert_ne!(sprite_at(Pose::Watch, 0, 6), sprite_at(Pose::Watch, 0, 7), "running blinks"); assert_eq!(sprite_at(Pose::Watch, 0, 6), sprite_at(Pose::Watch, 0, 5));
        for p in [Pose::Sit, Pose::Sleep, Pose::Stretch, Pose::Curl, Pose::Down] { for ph in 0..16 { assert_eq!(sprite_at(p, 0, ph), sprite(p, 0), "{p:?} stays still"); } }
        for p in POSES { for ph in 0..16 { let s = sprite_at(p, 1, ph); let dy = dy_of(p);
            for r in PATTERN_ROWS { for c in 0..16 { assert_eq!(at(&s, c + dx_of(p), r + dy), CAT[r].as_bytes()[c] == b'X', "{p:?} ph {ph}: pattern cell ({c},{r}) differs"); } } } }
        let seen: std::collections::HashSet<_> = POSES.iter().map(|p| sprite_at(*p, 0, 0)).collect(); assert_eq!(seen.len(), 7, "six states + idle are all told apart");
    }
    #[test] fn tail_target_still_swings_at_epoch_seconds() { // prod93
        for streaming in [false, true] { let (mut lo, mut hi) = (f32::MAX, f32::MIN); for k in 0..60 { let t = tail_target(streaming, 1.764593408e9 + k as f64 * 0.1); lo = lo.min(t); hi = hi.max(t); } assert!(lo < -3.0 && hi > 3.0, "streaming={streaming}: {lo}..{hi}"); }
    }
    #[test] fn running_tail_swings_the_full_lean_and_stretch_keeps_a_margin() { // prod84
        for streaming in [false, true] {
            let (mut sp, mut lo, mut hi) = (Spring::default(), 0i32, 0i32);
            for k in 0..400 { sp.step_w(tail_target(streaming, k as f64 * 0.07), 0.07, RUN_TAIL_W); let q = sp.x.round().clamp(-2.0, 2.0) as i32; if k > 100 { lo = lo.min(q); hi = hi.max(q); } }
            assert_eq!((lo, hi), (-2, 2), "streaming={streaming}: the tail must reach both full leans");
        }
        let s = sprite(Pose::Stretch, 0);
        for row in &s { let b = row.as_bytes(); assert_eq!((b[0], b[SPR_W - 1]), (b'.', b'.'), "stretch touches the edge: {row}"); }
        if std::env::var("P84_DUMP").is_ok() { for p in [Pose::Sit, Pose::Stretch] { println!("{p:?}
{}", sprite(p, 0).join("
")); } for t in [-2, 0, 2] { println!("Watch tail {t}
{}", sprite(Pose::Watch, t).join("
")); } }
    }
    #[test] fn running_tail_is_twice_as_quick_as_before_at_the_real_tick() { // prod87: 0.14 s ticks like the app; count full swings (left-lean to left-lean) per 60 s
        for streaming in [false, true] {
            let (mut sp, mut prev, mut swings, mut seq, mut lo, mut hi) = (Spring::default(), 0i32, 0u32, String::new(), 0i32, 0i32);
            for k in 0..430 { sp.step_w(tail_target(streaming, k as f64 * 0.14), 0.14, RUN_TAIL_W); let q = sp.x.round().clamp(-2.0, 2.0) as i32; if k >= 30 { lo = lo.min(q); hi = hi.max(q); if sp.x < 0.0 && prev == 0 { swings += 1; } let q = if sp.x < 0.0 { q.min(-1) } else { q.max(0) }; if k < 60 { seq += &format!("{q} "); } } prev = if sp.x < 0.0 { -1 } else { 0 }; }
            assert_eq!((lo, hi), (-2, 2), "streaming={streaming}: full lean at the real tick");
            let secs = (430 - 30) as f32 * 0.14; let period = secs / swings as f32;
            if std::env::var("P87_DUMP").is_ok() { println!("streaming={streaming} swings={swings} in {secs}s -> period {period:.2}s = {:.1} frames; frames: {seq}", period / 0.14); }
            assert!(period < 1.1 && period > 0.7, "streaming={streaming}: period {period}s (was 1.8 s)");
        }
        assert!(2.0 * std::f32::consts::PI / TAIL_OMEGA < 0.95);
    }
    #[test] fn running_ears_turn_forward_to_sideways_and_never_touch_the_pattern() { // prod89 (replaces prod86's tip bend)
        let base = sprite(Pose::Watch, 0); let dy = head_dy(Pose::Watch) as usize;
        for ph in 0..120u64 { let s = sprite_at(Pose::Watch, 0, ph);
            for (y, row) in s.iter().enumerate() { if row != &base[y] { assert!((1 + dy..=3 + dy).contains(&y) || y == 11 + dy || y == 12 + dy, "ph {ph}: row {y} changed"); } }
            for r in PATTERN_ROWS { for c in 0..16 { assert_eq!(at(&s, c, r + dy), CAT[r].as_bytes()[c] == b'X', "ph {ph}: pattern differs"); } } }
        let (half, side, back) = (sprite_at(Pose::Watch, 0, 8), sprite_at(Pose::Watch, 0, 10), sprite_at(Pose::Watch, 0, 13));
        assert!(half != base && side != base && half != side, "forward / half / sideways are three different frames"); assert_eq!(back, base, "back to forward");
        assert!((0..16).all(|c| (0..SPR_H).all(|y| at(&side, c, y) == at(&base, c, y) || (1 + dy..=3 + dy).contains(&y))), "sideways right ear only moves ear rows");
        assert_eq!(sprite_at(Pose::Watch, 0, 8).iter().zip(&base).filter(|(a, b)| a != b).count(), 1, "half turn = the tip row only");
        let left = sprite_at(Pose::Watch, 0, 26); assert!(left != base && (0..8).any(|c| at(&left, c, 2 + dy) != at(&base, c, 2 + dy)), "the left ear turns on its own beat");
        assert!((0..120).filter(|p| sprite_at(Pose::Sit, 0, *p) != sprite(Pose::Sit, 0)).count() > 0, "idle keeps its own signs");
    }
    #[test] fn stretch_is_round_with_a_neck_and_forepaws_in_front_of_the_face() { // prod86
        let s = sprite(Pose::Stretch, 0); let (dy, dx) = (head_dy(Pose::Stretch) as usize, head_dx(Pose::Stretch) as usize); let b = dy + 15;
        let face_left = (0..SPR_W).find(|&c| (dy + 1..dy + 13).any(|y| at(&s, c, y))).unwrap(); let paw_left = (0..SPR_W).find(|&c| (b..b + 7).any(|y| at(&s, c, y))).unwrap();
        assert!(paw_left + 1 < face_left && dx == 2, "forepaws reach past the face: paw col {paw_left}, face col {face_left}");
        for y in b..b + 3 { assert!((4..=13).any(|c| at(&s, c, y)), "neck row {y} missing under the chin"); }
        assert!((b..b + 7).all(|y| s[y].bytes().any(|c| c == b'X')), "body spans the rows under the chin");
    }
    #[test] fn spring_lags_then_settles() {
        let mut s = Spring::default(); s.step(2.0, 0.14); assert!(s.x > 0.0 && s.x < 1.0, "first step must lag behind the target: {}", s.x);
        for _ in 0..60 { s.step(2.0, 0.14); } assert!((s.x - 2.0).abs() < 0.05, "settles on the target: {}", s.x);
    }
    #[test] fn gauge_and_outline_helpers() {
        assert_eq!(gauge_cols(0, 200_000, 8), 0); assert_eq!(gauge_cols(1, 200_000, 8), 1); assert_eq!(gauge_cols(100_000, 200_000, 8), 4); assert_eq!(gauge_cols(900_000, 200_000, 8), 8);
        // prod34: usage fill = the nearest of cols*steps units to used/scale
        assert_eq!(gauge_units(0, 20_000, 20, 3), 0); assert_eq!(gauge_units(1, 20_000, 20, 3), 1); assert_eq!(gauge_units(10_000, 20_000, 20, 3), 30);
        assert_eq!(gauge_units(20_000, 20_000, 20, 3), 60); assert_eq!(gauge_units(90_000, 20_000, 20, 3), 60); assert_eq!(gauge_units(16_665, 20_000, 20, 3), 50);
        assert_eq!(gauge_units(11_110, 20_000, 20, 3), 33); assert_eq!(gauge_units(5, 0, 20, 3), 0);
        let starts = [0.0, 100.0, 250.0, 400.0];
        assert_eq!(turn_step(&starts, 120.0, -1), Some(1)); assert_eq!(turn_step(&starts, 120.0, 1), Some(2));
        assert_eq!(turn_step(&starts, 0.0, -1), None); assert_eq!(turn_step(&starts, 400.0, 1), None);
    }
}
