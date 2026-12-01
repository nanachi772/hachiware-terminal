//! 3.20: pasted / dropped images -> a file path in the prompt. Only (1) is adopted: no inline display, no side preview.
//! Pure parts live here (DIB parsing, path insertion, image-file test) so they are unit-tested; the clipboard / drop plumbing and PNG encoding are in the UI.

/// A clipboard CF_DIB (BITMAPINFOHEADER[+masks]+pixels) -> top-down opaque BGRA. Supports 24/32 bpp, BI_RGB and the standard BI_BITFIELDS 32 bpp layout.
/// Alpha is forced to 255: clipboard 32 bpp BI_RGB data usually carries 0 there, which would give a see-through PNG.
pub fn dib_to_bgra(d: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let u32at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let hs = u32at(0)? as usize;
    if hs < 40 { return None }
    let (w, h) = (u32at(4)? as i32, u32at(8)? as i32);
    let bpp = u16::from_le_bytes([*d.get(14)?, *d.get(15)?]); let comp = u32at(16)?; let clr = u32at(32)? as usize;
    if w <= 0 || h == 0 || !(bpp == 24 || bpp == 32) || !(comp == 0 || comp == 3) { return None }
    if comp == 3 && (bpp != 32 || (u32at(40)?, u32at(44)?, u32at(48)?) != (0x00FF0000, 0x0000FF00, 0x000000FF)) { return None } // only the usual BGRA masks
    let off = hs + if comp == 3 && hs == 40 { 12 } else { 0 } + clr * 4;
    let (w, ah) = (w as usize, h.unsigned_abs() as usize);
    if w.checked_mul(ah)? > 100_000_000 { return None }
    let stride = (w * bpp as usize / 8 + 3) / 4 * 4;
    if d.len() < off + stride * ah { return None }
    let mut out = Vec::with_capacity(w * ah * 4);
    for r in 0..ah {
        let sr = if h > 0 { ah - 1 - r } else { r }; // positive height = bottom-up rows
        let row = &d[off + sr * stride..off + sr * stride + stride];
        for x in 0..w { let p = if bpp == 24 { &row[x * 3..x * 3 + 3] } else { &row[x * 4..x * 4 + 3] }; out.extend_from_slice(&[p[0], p[1], p[2], 255]); }
    }
    Some((w as u32, ah as u32, out))
}
pub fn is_image_path(p: &str) -> bool {
    let l = p.to_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp"].iter().any(|e| l.ends_with(&format!(".{e}")))
}
/// Append image paths to the prompt text: separated by a space, a path with spaces is quoted, a trailing space is left for typing on.
pub fn insert_paths(input: &mut String, paths: &[String]) {
    for p in paths {
        if !input.is_empty() && !input.ends_with(char::is_whitespace) { input.push(' '); }
        if p.contains(' ') { input.push('"'); input.push_str(p); input.push('"'); } else { input.push_str(p); }
        input.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dib(w: i32, h: i32, bpp: u16, px: &[u8]) -> Vec<u8> {
        let mut v = vec![]; v.extend(40u32.to_le_bytes()); v.extend(w.to_le_bytes()); v.extend(h.to_le_bytes()); v.extend(1u16.to_le_bytes()); v.extend(bpp.to_le_bytes());
        v.extend([0u8; 24]); v.extend_from_slice(px); v
    }
    #[test] fn bottom_up_24bpp_with_row_padding_becomes_top_down_opaque() {
        // 1x2, rows padded to 4 bytes. Bottom-up: first stored row = BOTTOM pixel (blue), second = TOP pixel (red). BGR order.
        let d = dib(1, 2, 24, &[255, 0, 0, 0, 0, 0, 255, 0]);
        let (w, h, p) = dib_to_bgra(&d).unwrap(); assert_eq!((w, h), (1, 2));
        assert_eq!(p, vec![0, 0, 255, 255, 255, 0, 0, 255]); // top = red, bottom = blue (BGRA)
    }
    #[test] fn bgra_32bpp_alpha_zero_is_made_opaque_and_top_down_is_kept() {
        let d = dib(1, -2, 32, &[1, 2, 3, 0, 4, 5, 6, 0]); // negative height = top-down
        assert_eq!(dib_to_bgra(&d).unwrap().2, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }
    #[test] fn rejects_what_it_cannot_read() {
        assert!(dib_to_bgra(&[0; 10]).is_none() && dib_to_bgra(&dib(2, 2, 24, &[0; 4])).is_none() && dib_to_bgra(&dib(1, 1, 8, &[0; 4])).is_none());
    }
    #[test] fn insert_paths_quotes_and_spaces() {
        let mut s = "これを見て".to_string(); insert_paths(&mut s, &["C:/a/b.png".into(), "C:/x y/c.png".into()]);
        assert_eq!(s, "これを見て C:/a/b.png \"C:/x y/c.png\" "); assert!(is_image_path("D:\\p\\SHOT.PNG") && !is_image_path("a.exe"));
    }
}
