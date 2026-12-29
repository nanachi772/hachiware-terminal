//! libghostty-vt FFI (hand-written, from the round-2 prototype) + a small Term wrapper.
#![allow(non_snake_case, clippy::missing_safety_doc)]
use std::ffi::c_void;
use std::ptr::{null, null_mut};

pub type H = *mut c_void;
#[repr(C)] #[derive(Clone, Copy, Default)] pub struct Rgb { pub r: u8, pub g: u8, pub b: u8 }
#[repr(C)] pub struct Colors { pub size: usize, pub background: Rgb, pub foreground: Rgb, pub cursor: Rgb, pub cursor_has_value: bool, pub palette: [Rgb; 256] }
#[repr(C)] pub struct Cursor { pub size: usize, pub viewport_has_value: bool, pub viewport_x: u16, pub viewport_y: u16, pub wide_tail: bool, pub visible: bool, pub blinking: bool, pub password_input: bool, pub visual_style: i32 }
#[repr(C)] #[derive(Clone, Copy, Default)] pub struct StyleColor { pub tag: u8, pub v: [u8; 3] }
#[repr(C)] #[derive(Clone, Copy, Default)] pub struct Style { pub fg: StyleColor, pub bg: StyleColor, pub ul: StyleColor, pub flags: u16, pub reserved: u16 }
#[repr(C)] pub struct Buffer { pub ptr: *mut u8, pub cap: usize, pub len: usize }
pub const D_COLORS: i32 = 19; pub const D_ROW_ITER: i32 = 4; pub const D_CURSOR: i32 = 18;
pub const ROW_CELLS: i32 = 3;
pub const C_RAW: i32 = 1; pub const C_STYLE: i32 = 2; pub const C_FG: i32 = 6; pub const C_BG: i32 = 5; pub const C_UTF8: i32 = 9;
pub const CELL_WIDE: i32 = 3;
pub const F_BOLD: u16 = 1; pub const F_INVERSE: u16 = 16; pub const F_INVISIBLE: u16 = 32;
pub const F_STRIKE: u16 = 64; pub const F_UL_MASK: u16 = 0x700;
// prod143: the terminal-owned selection (libghostty tracks it through output, scrolling and reflow)
pub const D_SELECTION: i32 = 31; pub const OPT_SELECTION: i32 = 22; pub const ROW_SELECTION: i32 = 4;
const POINT_VIEWPORT: i32 = 1; const FMT_UNWRAP: i32 = 2; const FMT_TRIM: i32 = 3; const FMT_SELECTION: i32 = 4;
#[repr(C)] #[derive(Clone, Copy)] pub struct GridRef { node: *mut c_void, x: u16, y: u16 }
#[repr(C)] #[derive(Clone, Copy)] pub struct Selection { start: GridRef, end: GridRef, rectangle: bool }
#[repr(C)] #[derive(Clone, Copy)] pub struct Point { tag: i32, value: [u64; 2] } // the coordinate {u16 x, u32 y} packed in value[0]
// prod144: scrollback, the viewport, and what the running program asked for
const DATA_ACTIVE_SCREEN: i32 = 6; const DATA_SCROLLBAR: i32 = 9; const DATA_MOUSE_TRACKING: i32 = 11;
const OPT_SCROLLBACK_BYTES: i32 = 28; const OPT_SCROLLBACK_LINES: i32 = 29;
const VIEW_BOTTOM: i32 = 1; const VIEW_DELTA: i32 = 2;
#[repr(C)] pub struct ScrollTo { tag: i32, value: [u64; 2] }
#[repr(C)] #[derive(Clone, Copy, Default, Debug)] pub struct Scrollbar { pub total: u64, pub offset: u64, pub len: u64 }
#[repr(C)] struct MouseSize { size: usize, screen_w: u32, screen_h: u32, cell_w: u32, cell_h: u32, pad: [u32; 4] }
#[repr(C)] #[derive(Clone, Copy)] struct MousePos { x: f32, y: f32 }
#[repr(C)] pub struct RowSelection { pub size: usize, pub start_x: u16, pub end_x: u16 }
const _: () = assert!(std::mem::size_of::<GridRef>() == 16 && std::mem::size_of::<Selection>() == 40 && std::mem::size_of::<Point>() == 24);
extern "C" {
    pub fn ghostty_terminal_new(a: *const u8, t: *mut H, cols: u16, rows: u16) -> i32;
    pub fn ghostty_terminal_vt_write(t: H, p: *const u8, n: usize);
    pub fn ghostty_terminal_resize(t: H, cols: u16, rows: u16, cw: u32, ch: u32) -> i32;
    pub fn ghostty_terminal_free(t: H);
    pub fn ghostty_render_state_new(a: *const u8, s: *mut H) -> i32;
    pub fn ghostty_render_state_update(s: H, t: H) -> i32;
    pub fn ghostty_render_state_get(s: H, d: i32, out: *mut c_void) -> i32;
    pub fn ghostty_render_state_clean(s: H) -> i32;
    pub fn ghostty_render_state_row_iterator_new(a: *const u8, it: *mut H) -> i32;
    pub fn ghostty_render_state_row_iterator_next(it: H) -> bool;
    pub fn ghostty_render_state_row_get(it: H, d: i32, out: *mut c_void) -> i32;
    pub fn ghostty_render_state_row_cells_new(a: *const u8, c: *mut H) -> i32;
    pub fn ghostty_render_state_row_cells_next(c: H) -> bool;
    pub fn ghostty_render_state_row_cells_get(c: H, d: i32, out: *mut c_void) -> i32;
    pub fn ghostty_cell_get(cell: u64, d: i32, out: *mut c_void) -> i32;
    pub fn ghostty_terminal_get(t: H, d: i32, out: *mut c_void) -> i32;
    pub fn ghostty_terminal_set(t: H, opt: i32, v: *const c_void) -> i32;
    pub fn ghostty_terminal_grid_ref(t: H, p: Point, out: *mut GridRef) -> i32;
    pub fn ghostty_formatter_terminal_new(a: *const u8, f: *mut H, t: H) -> i32;
    pub fn ghostty_formatter_set(f: H, opt: i32, v: *const c_void) -> i32;
    pub fn ghostty_formatter_format_buf(f: H, buf: *mut u8, len: usize, written: *mut usize) -> i32;
    pub fn ghostty_formatter_free(f: H);
    pub fn ghostty_terminal_scroll_viewport(t: H, b: ScrollTo);
    pub fn ghostty_mouse_encoder_new(a: *const u8, e: *mut H) -> i32;
    pub fn ghostty_mouse_encoder_set(e: H, opt: i32, v: *const c_void);
    pub fn ghostty_mouse_encoder_set_from_terminal(e: H, t: H);
    pub fn ghostty_mouse_encoder_encode(e: H, ev: H, buf: *mut u8, len: usize, written: *mut usize) -> i32;
    pub fn ghostty_mouse_encoder_free(e: H);
    pub fn ghostty_mouse_event_new(a: *const u8, ev: *mut H) -> i32;
    pub fn ghostty_mouse_event_set_action(ev: H, action: i32);
    pub fn ghostty_mouse_event_set_button(ev: H, button: i32);
    fn ghostty_mouse_event_set_position(ev: H, p: MousePos);
    pub fn ghostty_mouse_event_free(ev: H);
}

pub struct Term { pub term: H, pub rs: H, pub rows_it: H, pub cells: H, pub cols: u16, pub rows: u16 }
impl Term {
    pub fn new(cols: u16, rows: u16) -> Term {
        unsafe {
            let (mut term, mut rs, mut it, mut cells) = (null_mut(), null_mut(), null_mut(), null_mut());
            assert_eq!(ghostty_terminal_new(null(), &mut term, cols, rows), 0);
            assert_eq!(ghostty_render_state_new(null(), &mut rs), 0);
            assert_eq!(ghostty_render_state_row_iterator_new(null(), &mut it), 0);
            assert_eq!(ghostty_render_state_row_cells_new(null(), &mut cells), 0);
            Term { term, rs, rows_it: it, cells, cols, rows }
        }
    }
    pub fn write(&self, d: &[u8]) { unsafe { ghostty_terminal_vt_write(self.term, d.as_ptr(), d.len()) } }
    pub fn resize(&mut self, cols: u16, rows: u16, cw: u32, ch: u32) {
        if (cols, rows) != (self.cols, self.rows) { unsafe { ghostty_terminal_resize(self.term, cols, rows, cw, ch); } self.cols = cols; self.rows = rows; }
    }
    /// prod143: the screen cell (col, row), clamped to the grid
    fn cell_ref(&self, c: (u16, u16)) -> Option<GridRef> {
        let p = Point { tag: POINT_VIEWPORT, value: [c.0.min(self.cols - 1) as u64 | (c.1.min(self.rows - 1) as u64) << 32, 0] };
        let mut r = GridRef { node: null_mut(), x: 0, y: 0 };
        (unsafe { ghostty_terminal_grid_ref(self.term, p, &mut r) } == 0).then_some(r)
    }
    /// valid only until the next call that changes the terminal: read, use, drop
    fn selection(&self) -> Option<Selection> {
        let mut s: Selection = unsafe { std::mem::zeroed() };
        (unsafe { ghostty_terminal_get(self.term, D_SELECTION, &mut s as *mut _ as *mut c_void) } == 0).then_some(s)
    }
    fn set_selection(&self, s: &Selection) -> bool { unsafe { ghostty_terminal_set(self.term, OPT_SELECTION, s as *const _ as *const c_void) == 0 } }
    pub fn clear_selection(&self) { unsafe { ghostty_terminal_set(self.term, OPT_SELECTION, null()); } }
    /// a new selection from cell `a` to cell `b`, both included, either order
    pub fn select(&self, a: (u16, u16), b: (u16, u16)) -> bool {
        let (Some(start), Some(end)) = (self.cell_ref(a), self.cell_ref(b)) else { return false };
        self.set_selection(&Selection { start, end, rectangle: false })
    }
    /// move the far end; the near end stays with the text it was put on, however far output has scrolled it
    pub fn extend_selection(&self, b: (u16, u16)) -> bool {
        let Some(mut s) = self.selection() else { return false };
        let Some(end) = self.cell_ref(b) else { return false };
        s.end = end; self.set_selection(&s)
    }
    /// the selected column range (inclusive) of the row the render iterator is on
    pub fn row_selection(&self) -> Option<(u32, u32)> {
        let mut r = RowSelection { size: std::mem::size_of::<RowSelection>(), start_x: 0, end_x: 0 };
        (unsafe { ghostty_render_state_row_get(self.rows_it, ROW_SELECTION, &mut r as *mut _ as *mut c_void) } == 0).then_some((r.start_x as u32, r.end_x as u32))
    }
    /// the selected text as Ghostty copies it: soft-wrapped rows joined, trailing blanks dropped, rows joined by \n
    pub fn selection_text(&self) -> Option<String> {
        let sel = self.selection()?;
        unsafe {
            let mut f: H = null_mut();
            if ghostty_formatter_terminal_new(null(), &mut f, self.term) != 0 { return None; }
            let on = true;
            for (opt, v) in [(FMT_UNWRAP, &on as *const bool as *const c_void), (FMT_TRIM, &on as *const bool as *const c_void), (FMT_SELECTION, &sel as *const Selection as *const c_void)] { ghostty_formatter_set(f, opt, v); }
            let mut n = 0usize; ghostty_formatter_format_buf(f, null_mut(), 0, &mut n);
            let mut buf = vec![0u8; n];
            let ok = n > 0 && ghostty_formatter_format_buf(f, buf.as_mut_ptr(), buf.len(), &mut n) == 0;
            ghostty_formatter_free(f);
            ok.then(|| { buf.truncate(n); String::from_utf8_lossy(&buf).into_owned() })
        }
    }
    /// keep this much history (the library's default is 10,000 bytes, about one page)
    pub fn set_scrollback(&self, bytes: usize, lines: usize) {
        for (opt, v) in [(OPT_SCROLLBACK_BYTES, bytes), (OPT_SCROLLBACK_LINES, lines)] { unsafe { ghostty_terminal_set(self.term, opt, &v as *const usize as *const c_void); } }
    }
    /// move the view through the history; negative = toward older rows. A view at the bottom follows new output, one above it stays put.
    pub fn scroll_rows(&self, delta: isize) { unsafe { ghostty_terminal_scroll_viewport(self.term, ScrollTo { tag: VIEW_DELTA, value: [delta as u64, 0] }) } }
    pub fn scroll_bottom(&self) { unsafe { ghostty_terminal_scroll_viewport(self.term, ScrollTo { tag: VIEW_BOTTOM, value: [0, 0] }) } }
    pub fn scrollbar(&self) -> Scrollbar { let mut s = Scrollbar::default(); unsafe { ghostty_terminal_get(self.term, DATA_SCROLLBAR, &mut s as *mut _ as *mut c_void); } s }
    pub fn mouse_tracking(&self) -> bool { let mut on = false; unsafe { ghostty_terminal_get(self.term, DATA_MOUSE_TRACKING, &mut on as *mut _ as *mut c_void); } on }
    pub fn alternate_screen(&self) -> bool { let mut s = 0i32; unsafe { ghostty_terminal_get(self.term, DATA_ACTIVE_SCREEN, &mut s as *mut _ as *mut c_void); } s == 1 }
    /// one wheel notch at cell (col, row) in whatever mouse format the program asked for; empty if its mode has no wheel
    pub fn wheel_report(&self, up: bool, cell: (u16, u16)) -> Vec<u8> {
        let mut out = [0u8; 64]; let mut n = 0usize;
        unsafe {
            let (mut e, mut ev): (H, H) = (null_mut(), null_mut());
            if ghostty_mouse_encoder_new(null(), &mut e) != 0 { return vec![]; }
            if ghostty_mouse_event_new(null(), &mut ev) == 0 {
                const CW: u32 = 10; const CH: u32 = 20; // made-up whole pixels: the position is only turned back into a cell
                let size = MouseSize { size: std::mem::size_of::<MouseSize>(), screen_w: self.cols as u32 * CW, screen_h: self.rows as u32 * CH, cell_w: CW, cell_h: CH, pad: [0; 4] };
                ghostty_mouse_encoder_set_from_terminal(e, self.term);
                ghostty_mouse_encoder_set(e, 3, &size as *const _ as *const c_void); // OPT_SIZE
                ghostty_mouse_event_set_action(ev, 0); // press
                ghostty_mouse_event_set_button(ev, if up { 4 } else { 5 });
                ghostty_mouse_event_set_position(ev, MousePos { x: (cell.0.min(self.cols - 1) as u32 * CW + CW / 2) as f32, y: (cell.1.min(self.rows - 1) as u32 * CH + CH / 2) as f32 });
                if ghostty_mouse_encoder_encode(e, ev, out.as_mut_ptr(), out.len(), &mut n) != 0 { n = 0; }
                ghostty_mouse_event_free(ev);
            }
            ghostty_mouse_encoder_free(e);
        }
        out[..n].to_vec()
    }
}
impl Drop for Term { fn drop(&mut self) { unsafe { ghostty_terminal_free(self.term) } } }
