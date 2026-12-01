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
}
impl Drop for Term { fn drop(&mut self) { unsafe { ghostty_terminal_free(self.term) } } }
