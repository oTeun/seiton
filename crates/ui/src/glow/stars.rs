//! A deterministic sky. The haze is continuous in texture coordinates, the stars are
//! sparse stamps in the same texture, so there is no per-frame particle work.
use super::{GlowStyle, blob, smoothstep};

/// Smooth value noise, sampled along and across the band of dust.
fn noise(x: f32, y: f32) -> f32 {
    let sample = |a: i32, b: i32| {
        let mut n = (a as u32).wrapping_mul(0x9e37_79b9) ^ (b as u32).wrapping_mul(0x85eb_ca6b);
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
        (n ^ (n >> 15)) as f32 / u32::MAX as f32 - 0.5
    };
    let (a, b) = (x.floor() as i32, y.floor() as i32);
    let u = smoothstep(0.0, 1.0, x - a as f32);
    let v = smoothstep(0.0, 1.0, y - b as f32);
    let row = |j| sample(a, j) * (1.0 - u) + sample(a + 1, j) * u;
    row(b) * (1.0 - v) + row(b + 1) * v
}

pub(super) fn haze(x: f32, y: f32) -> (f32, f32) {
    let cloud = blob(x, y, 0.84, 0.05, 0.37, 0.22);
    let wash = 0.56 * cloud + 0.26 * blob(x, y, 0.60, 0.01, 0.42, 0.18);
    if cloud < 0.01 {
        return (wash, 0.05);
    }
    let u = x * 0.86 - y * 0.5;
    let v = y + 0.4 * x - 0.415 + 0.064 * noise(u * 6.0, y * 7.0);
    let dust = 0.57 * noise(u * 13.0, v * 33.0)
        + 0.29 * noise(u * 31.0, v * 74.0)
        + 0.14 * noise(u * 73.0, v * 157.0);
    let band = blob(x, v, 0.79, 0.0, 0.34, 0.074) * (0.25 + 0.72 * dust).max(0.0);
    (wash + band, 0.03 + 0.49 * band)
}

/// Composite a glint over the straight-alpha glow, touching only its bounding box.
struct Sky<'a> {
    pixels: &'a mut [u8],
    width: usize,
    style: &'a GlowStyle,
}

impl Sky<'_> {
    fn stamp(&mut self, x: f32, y: f32, radius: f32, light: impl Fn(f32, f32) -> f32) {
        let w = self.width;
        let h = self.pixels.len() / (w * 4);
        let (cx, cy) = (x * w as f32, y * w as f32);
        for j in (cy - radius) as usize..h.min((cy + radius).ceil() as usize) {
            for i in (cx - radius) as usize..w.min((cx + radius).ceil() as usize) {
                let a = light(i as f32 + 0.5 - cx, j as f32 + 0.5 - cy).clamp(0.0, 1.0)
                    * self.style.strength;
                if a < 1.0 / 255.0 {
                    continue;
                }
                let p = &mut self.pixels[(j * w + i) * 4..][..4];
                let under = (1.0 - a) * f32::from(p[3]) / 255.0;
                for (c, glow) in p[..3].iter_mut().zip(self.style.glint) {
                    *c = ((glow * 255.0 * a + f32::from(*c) * under) / (a + under)).round() as u8;
                }
                p[3] = ((a + under) * 255.0).round() as u8;
            }
        }
    }
}

pub(super) fn scatter(pixels: &mut [u8], width: usize, style: &GlowStyle) {
    let mut sky = Sky {
        pixels,
        width,
        style,
    };
    // Only the count changes with density. Existing stars keep their positions.
    let mut seed = 765781u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    let scale = width as f32 / 900.0;
    for _ in 0..(200 + 16 * usize::from(style.tuning)) {
        let (x, y, mag) = (random(), random() * 0.48, random().powi(3));
        let a = (0.18 + 0.82 * mag) * (1.0 - smoothstep(0.075, 0.44, y)) * smoothstep(0.1, 0.6, x);
        let r = ((0.48 + mag * 0.73) * scale).max(0.5);
        sky.stamp(x, y, r + 0.5, |dx, dy| {
            a * (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
        });
    }
    for (x, y, size) in [
        (0.42, 0.054, 3.8),
        (0.645, 0.119, 3.1),
        (0.826, 0.035, 4.8),
        (0.925, 0.166, 2.8),
        (0.756, 0.025, 2.4),
        (0.516, 0.181, 2.1),
        (0.348, 0.235, 2.8),
        (0.905, 0.294, 2.0),
    ] {
        let r = (size * scale).max(1.0);
        sky.stamp(x, y, 3.5 * r, |dx, dy| {
            let (u, v) = (dx / r, dy / r);
            0.34 * (-(u * u + v * v) * 0.57).exp()
                + blob(u, v, 0.0, 0.0, 0.17, 0.92)
                + blob(u, v, 0.0, 0.0, 0.78, 0.17)
        });
    }
    for (x, y, length) in [
        (0.63, 0.068, 0.122),
        (0.791, 0.102, 0.056),
        (0.498, 0.12, 0.038),
    ] {
        let len = length * width as f32;
        sky.stamp(x, y, len, |dx, dy| {
            if dx < 0.0 {
                return 0.0;
            }
            let distance = (dy + dx * 0.4).abs() / scale.max(0.6);
            (0.9 * (-distance.powi(2)).exp() + 0.1 * (-(distance / 3.0).powi(2)).exp())
                * (1.0 - dx / len).powi(2)
        });
        sky.stamp(x, y, 2.0 * scale, |dx, dy| {
            blob(dx, dy, 0.0, 0.0, scale, scale)
        });
    }
}
