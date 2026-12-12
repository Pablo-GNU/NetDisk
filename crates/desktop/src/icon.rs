//! Procedural NetDisk brand icon: a graphite cut-corner disk cartridge with a violet rim and
//! base, a chunky slanted network "N" and electric-lime terminals/LEDs.
//!
//! One vector-like description in unit coordinates is rasterised at any size with supersampled
//! anti-aliasing, so the tray, window and `.ico` resources (see `build.rs`, which includes this
//! file) all come from the same source. No dependencies.

const VIOLET: [f32; 3] = [0x97 as f32, 0x65 as f32, 0xFF as f32];
const GRAPHITE: [f32; 3] = [0x11 as f32, 0x10 as f32, 0x21 as f32];
const LIME: [f32; 3] = [0xB4 as f32, 0xFF as f32, 0x41 as f32];
const FROST: [f32; 3] = [0xF2 as f32, 0xF0 as f32, 0xFF as f32];

/// Horizontal slant of the "N": the top leans right by this much of the height.
const SLANT: f32 = 0.14;

type Point = (f32, f32);

/// Inside a convex polygon given in either winding order.
fn inside(poly: &[Point], (px, py): Point) -> bool {
    let (mut pos, mut neg) = (false, false);
    for (i, &(ax, ay)) in poly.iter().enumerate() {
        let (bx, by) = poly[(i + 1) % poly.len()];
        let cross = (bx - ax) * (py - ay) - (by - ay) * (px - ax);
        pos |= cross > 0.0;
        neg |= cross < 0.0;
    }
    !(pos && neg)
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32, p: Point) -> bool {
    (x0..x1).contains(&p.0) && (y0..y1).contains(&p.1)
}

/// Octagon with a different chamfer on each corner (top-left, top-right, bottom-right,
/// bottom-left).
fn cartridge(l: f32, t: f32, r: f32, b: f32, cut: [f32; 4], p: Point) -> bool {
    let [tl, tr, br, bl] = cut;
    inside(
        &[
            (l + tl, t),
            (r - tr, t),
            (r, t + tr),
            (r, b - br),
            (r - br, b),
            (l + bl, b),
            (l, b - bl),
            (l, t + tl),
        ],
        p,
    )
}

/// Colour at a point of the unit square, or `None` where the icon is transparent.
fn shade(p: Point, size: u32) -> Option<[f32; 3]> {
    if !cartridge(0.04, 0.04, 0.96, 0.96, [0.08, 0.22, 0.08, 0.22], p) {
        return None;
    }
    if !cartridge(0.12, 0.12, 0.88, 0.80, [0.04, 0.16, 0.04, 0.12], p) {
        // Violet rim and thick base: LEDs and a slot only where they stay readable.
        if size >= 32 && (rect(0.22, 0.855, 0.27, 0.905, p) || rect(0.31, 0.855, 0.36, 0.905, p)) {
            return Some(LIME);
        }
        if size >= 48 && rect(0.55, 0.855, 0.80, 0.905, p) {
            return Some(GRAPHITE);
        }
        return Some(VIOLET);
    }
    // The N is drawn unslanted and the sample point is sheared back into that frame.
    let q = (p.0 - (0.5 - p.1) * SLANT, p.1);
    let terminal = rect(0.60, 0.19, 0.74, 0.30, q) || rect(0.26, 0.60, 0.40, 0.71, q);
    if terminal {
        return Some(LIME);
    }
    let stems = rect(0.27, 0.19, 0.39, 0.71, q) || rect(0.61, 0.19, 0.73, 0.71, q);
    let diagonal = inside(&[(0.27, 0.19), (0.40, 0.19), (0.73, 0.71), (0.60, 0.71)], q);
    if stems || diagonal {
        return Some(FROST);
    }
    if size >= 64 && rect(0.18, 0.17, 0.34, 0.19, p) {
        return Some(VIOLET);
    }
    Some(GRAPHITE)
}

/// Straight (non-premultiplied) RGBA pixels, `size * size * 4` bytes, top row first.
pub(crate) fn rgba(size: u32) -> Vec<u8> {
    let n = if size <= 64 { 6 } else { 3 };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hit) = ([0.0f32; 3], 0u32);
            for sy in 0..n {
                for sx in 0..n {
                    let u = (x as f32 + (sx as f32 + 0.5) / n as f32) / size as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / n as f32) / size as f32;
                    if let Some(c) = shade((u, v), size) {
                        hit += 1;
                        for i in 0..3 {
                            sum[i] += c[i];
                        }
                    }
                }
            }
            if hit == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let h = hit as f32;
                let alpha = (255.0 * h / (n * n) as f32).round() as u8;
                out.extend(sum.iter().map(|s| (s / h).round() as u8));
                out.push(alpha);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];

    fn px(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        buf[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn every_size_has_exact_length_transparent_corners_and_opaque_body() {
        for size in SIZES {
            let buf = rgba(size);
            assert_eq!(buf.len(), (size * size * 4) as usize, "size {size}");
            assert_eq!(px(&buf, size, 0, 0)[3], 0, "size {size} corner");
            assert_eq!(
                px(&buf, size, size - 1, size - 1)[3],
                0,
                "size {size} corner"
            );
            assert_eq!(
                px(&buf, size, size / 2, size / 2 - 1)[3],
                255,
                "size {size} body"
            );
            assert!(
                buf.chunks(4).any(|p| p == [0xB4, 0xFF, 0x41, 255]),
                "size {size} lime"
            );
            assert!(
                buf.chunks(4).any(|p| p == [0x97, 0x65, 0xFF, 255]),
                "size {size} violet"
            );
            assert!(
                buf.chunks(4).any(|p| p[3] > 0 && p[3] < 255),
                "size {size} anti-aliasing"
            );
        }
    }
}
