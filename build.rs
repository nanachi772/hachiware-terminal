fn main() {
    // Import library of the official ghostty-vt 1.0.2 zip (vendored). The DLL is copied next to the exes by scripts/build.sh.
    let d = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search=native={d}/vendor/ghostty-vt/lib");
    println!("cargo:rustc-link-lib=dylib=ghostty-vt");
    println!("cargo:rerun-if-changed=build.rs");
    embed_icon();
}

// prod76: embed assets/hachiware.ico (RT_GROUP_ICON + RT_ICON) into hachiware.exe. No resource compiler needed: the .res file is written by hand.
fn embed_icon() {
    let d = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let ico = std::fs::read(format!("{d}/assets/hachiware.ico")).expect("assets/hachiware.ico");
    let u16at = |o: usize| u16::from_le_bytes([ico[o], ico[o + 1]]);
    let u32at = |o: usize| u32::from_le_bytes([ico[o], ico[o + 1], ico[o + 2], ico[o + 3]]);
    let n = u16at(4) as usize;
    let mut res: Vec<u8> = Vec::new();
    // one resource: ordinal type + ordinal name, neutral language, 4-byte aligned
    let entry = |res: &mut Vec<u8>, ty: u16, id: u16, data: &[u8]| {
        res.extend((data.len() as u32).to_le_bytes()); res.extend(32u32.to_le_bytes());
        res.extend([0xFF, 0xFF]); res.extend(ty.to_le_bytes()); res.extend([0xFF, 0xFF]); res.extend(id.to_le_bytes());
        res.extend(0u32.to_le_bytes()); res.extend(0x1030u16.to_le_bytes()); res.extend(0u16.to_le_bytes()); // data version, flags (MOVEABLE|PURE|DISCARDABLE), language
        res.extend(0u32.to_le_bytes()); res.extend(0u32.to_le_bytes()); // version, characteristics
        res.extend(data); while res.len() % 4 != 0 { res.push(0); }
    };
    res.extend([0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // the empty resource every .res starts with
    let mut grp: Vec<u8> = vec![0, 0, 1, 0]; grp.extend((n as u16).to_le_bytes());
    for i in 0..n {
        let e = 6 + i * 16; let (size, off) = (u32at(e + 8) as usize, u32at(e + 12) as usize);
        grp.extend(&ico[e..e + 12]); grp.extend((i as u16 + 1).to_le_bytes());
        entry(&mut res, 3, i as u16 + 1, &ico[off..off + size]); // RT_ICON
    }
    entry(&mut res, 14, 1, &grp); // RT_GROUP_ICON
    let out = format!("{}/hachiware-icon.res", std::env::var("OUT_DIR").unwrap());
    std::fs::write(&out, res).unwrap();
    println!("cargo:rustc-link-arg-bin=hachiware={out}");
    println!("cargo:rerun-if-changed=assets/hachiware.ico");
}
