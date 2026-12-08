//! Fallback leaf logo drawn in code.

pub const MINT: [u8; 3] = [62, 180, 137];
const VEIN: [u8; 3] = [30, 112, 84];

/// Sample point in the unit square (0..1). Returns a color if it's on the leaf.
fn sample(x: f32, y: f32) -> Option<[u8; 3]> {
    // leaf axis from bottom left to top right
    let (ax, ay) = (0.20_f32, 0.80_f32);
    let (bx, by) = (0.84_f32, 0.16_f32);
    let (dx, dy) = (bx - ax, by - ay);
    let len = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = (dx / len, dy / len);

    let (px, py) = (x - ax, y - ay);
    let s = (px * ux + py * uy) / len; // 0 = stem, 1 = tip
    let d = px * uy - py * ux; // distance across the axis

    // stem
    if (-0.14..0.0).contains(&s) && d.abs() < 0.022 {
        return Some(VEIN);
    }
    if !(0.0..=1.0).contains(&s) {
        return None;
    }
    // leaf width: round at the base, pointy at the tip
    let half_width = 0.30 * (std::f32::consts::PI * s).sin().powf(0.85) * (1.0 - 0.30 * s);
    if d.abs() > half_width {
        return None;
    }
    // center vein + two side veins
    let side_vein = |s0: f32| {
        let t = s - s0;
        t > 0.0 && t < 0.22 && (d.abs() - t * 1.1).abs() < 0.018
    };
    if (d.abs() < 0.018 && s > 0.04 && s < 0.9) || side_vein(0.25) || side_vein(0.5) {
        return Some(VEIN);
    }
    Some(MINT)
}

/// RGBA pixels of the logo (square, transparent, 4x4 supersampling).
pub fn leaf_rgba(size: u32) -> Vec<u8> {
    const SS: u32 = 4;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (mut r, mut g, mut b, mut hits) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    if let Some(c) = sample(x, y) {
                        r += c[0] as u32;
                        g += c[1] as u32;
                        b += c[2] as u32;
                        hits += 1;
                    }
                }
            }
            if hits == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let a = hits * 255 / (SS * SS);
                out.extend_from_slice(&[
                    (r / hits) as u8,
                    (g / hits) as u8,
                    (b / hits) as u8,
                    a as u8,
                ]);
            }
        }
    }
    out
}
