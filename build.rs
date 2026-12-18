//! Puts the icon into the exe, for the Start menu and "Installed apps": a
//! compiled resource file written by hand, which the MSVC linker takes.
#[path = "src/icon.rs"]
mod icon;

/// One resource of a `.res` file: type and name are numbers.
fn entry(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for v in [0xffff, kind, 0xffff, name] {
        out.extend(v.to_le_bytes());
    }
    out.extend([0; 4]); // data version
    out.extend(0x1010u16.to_le_bytes());
    out.extend(0x0409u16.to_le_bytes());
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// An icon image: a bitmap header of twice the height, rows from the bottom,
/// then the (unused) one-bit mask.
fn image(side: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [40, side as u32, 2 * side as u32] {
        b.extend(v.to_le_bytes());
    }
    b.extend([1, 0, 32, 0]);
    b.extend([0; 24]);
    for row in icon::pixels(side).chunks_exact(side * 4).rev() {
        b.extend(row);
    }
    b.resize(b.len() + side.div_ceil(32) * 4 * side, 0);
    b
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let sides = [16usize, 24, 32, 48, 256];
    let mut res = Vec::new();
    // every .res file starts with an empty entry
    entry(&mut res, 0, 0, &[]);
    res[14..16].fill(0);
    let mut group = vec![0, 0, 1, 0, sides.len() as u8, 0];
    for (id, side) in (1u16..).zip(sides) {
        let data = image(side);
        entry(&mut res, 3, id, &data);
        group.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((data.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut res, 14, 1, &group);
    let file = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&file, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", file.display());
}
