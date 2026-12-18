//! The program's icon, for the tray and for the exe itself (`build.rs`).

/// `side` x `side` pixels, BGRA from the top: three level bars on a dark
/// rounded square.
pub fn pixels(side: usize) -> Vec<u8> {
    let mut p = vec![0u8; side * side * 4];
    for y in 0..side {
        for x in 0..side {
            // the drawing is laid out on a 32 px grid
            let (u, v) = (x * 32 / side, y * 32 / side);
            // 7 px corner radius
            let (dx, dy) = (7usize.saturating_sub(u.min(31 - u)), 7usize.saturating_sub(v.min(31 - v)));
            if dx * dx + dy * dy > 49 {
                continue;
            }
            let colour = match (u, v) {
                (5..=10, 17..=26) => [255, 200, 120], // blue, as the labels
                (13..=18, 5..=26) => [255, 255, 255],
                (21..=26, 11..=26) => [48, 176, 255], // amber
                _ => [34, 28, 26],
            };
            p[(y * side + x) * 4..][..4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
    }
    p
}
