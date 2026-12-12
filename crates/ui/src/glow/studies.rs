//! Multi-layer backdrop variations for Aurora (UI-27).
//!
//! Every pigment layer is derived from the active theme's accent colour via OKLCH hue shifts,
//! lightness, and chroma share—so each variation keeps its multi-colour harmony on Midnight
//! while adapting cleanly to any dark, light, or custom accent theme.

use super::{GlowStyle, blob, smoothstep};

type Rgb = [f32; 3];

/// Named variations for [`super::GlowShape::Aurora`].
pub const AURORA_VARIANTS: [&str; 5] = ["Silk", "Polar glass", "Afterglow", "Iris", "Noctilucent"];

/// Precomputed sRGB pigment layers for one Aurora variation under a specific [`GlowStyle`].
/// Computed once per texture so the per-pixel loop does no colour-space conversions.
pub(super) struct AuroraPalette {
    c: [Rgb; 6],
}

impl AuroraPalette {
    pub(super) fn of(variant: u8, style: &GlowStyle) -> Self {
        let t = |l: f32, dh: f32, chroma: f32| style.tone(l, dh, chroma);
        let c = match variant {
            // 0: Silk — deep sky, accent ribbon, lighter warm-shifted fold, cool contrasting
            // curtain, and a crisp pale edge highlight.
            0 => [
                t(0.46, -22.0, 0.92),
                t(0.64, -2.0, 0.92),
                t(0.78, 16.0, 0.85),
                t(0.76, -65.0, 0.95),
                t(0.94, 6.0, 0.28),
                t(0.50, 0.0, 0.50),
            ],
            // 1: Polar glass — deep sky, subtle accent echo, cool ocean base, crystalline
            // split-harmony curtain, bright crest, and delicate motes.
            1 => [
                t(0.45, -24.0, 0.88),
                t(0.62, 10.0, 0.86),
                t(0.60, -56.0, 0.92),
                t(0.70, -52.0, 0.94),
                t(0.84, -104.0, 0.96),
                t(0.92, -96.0, 0.42),
            ],
            // 2: Afterglow — deep shadow sky, accent veil, warm rose-shifted band, golden
            // sunset edge, bright filaments, and a soft accent counter-rim.
            2 => [
                t(0.44, -8.0, 0.86),
                t(0.60, 4.0, 0.92),
                t(0.66, 62.0, 0.96),
                t(0.78, 106.0, 0.94),
                t(0.93, 114.0, 0.36),
                t(0.78, 14.0, 0.78),
            ],
            // 3: Iris — deep sky, cool blue-shifted wash, refracted accent-to-magenta fold,
            // bright cyan-shifted reflection, soft halo, and luminous fold highlight.
            3 => [
                t(0.44, -18.0, 0.90),
                t(0.56, -42.0, 0.92),
                t(0.58, -4.0, 0.94),
                t(0.72, 42.0, 0.92),
                t(0.84, -82.0, 0.92),
                t(0.89, 34.0, 0.48),
            ],
            // 4: Noctilucent — deep sky, accent whisper, cool mid-cloud, bright backlit edge,
            // icy crest, and fine pinpoint motes.
            _ => [
                t(0.45, -24.0, 0.88),
                t(0.56, -6.0, 0.84),
                t(0.58, -42.0, 0.92),
                t(0.79, -68.0, 0.90),
                t(0.95, -72.0, 0.28),
                t(0.93, -64.0, 0.32),
            ],
        };
        Self { c }
    }
}

fn g(d: f32, w: f32) -> f32 {
    (-(d / w).powi(2)).exp()
}

fn ramp(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

fn blend(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| blend(a[i], b[i], t))
}

fn hash(x: i32, y: i32) -> f32 {
    let mut s = (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b);
    s = (s ^ (s >> 16)).wrapping_mul(0x7feb_352d);
    s = (s ^ (s >> 15)).wrapping_mul(0x846c_a68b);
    (s ^ (s >> 16)) as f32 / u32::MAX as f32
}

fn noise(x: f32, y: f32) -> f32 {
    let (a, b) = (x.floor() as i32, y.floor() as i32);
    let u = ramp(x - x.floor());
    let row = |j| blend(hash(a, j), hash(a + 1, j), u);
    blend(row(b), row(b + 1), ramp(y - y.floor())) - 0.5
}

fn clouds(x: f32, y: f32) -> f32 {
    0.53 * noise(x, y)
        + 0.26 * noise(2.17 * x, 2.17 * y)
        + 0.14 * noise(4.5 * x, 4.5 * y)
        + 0.07 * noise(9.0 * x, 9.0 * y)
}

fn motes(x: f32, y: f32, rate: f32) -> f32 {
    let (a, b) = ((x * rate).floor(), (y * rate).floor());
    let h = |k| hash(a as i32 + k, b as i32 + 811);
    if h(2) < 0.74 {
        return 0.0;
    }
    let dist = (x - (a + 0.12 + 0.76 * h(3)) / rate).hypot(y - (b + 0.12 + 0.76 * h(5)) / rate);
    (0.25 + 0.75 * h(4)) * (g(dist, 0.0007 + 0.00045 * h(8)) + 0.12 * g(dist, 0.0031))
}

#[derive(Default)]
struct Light {
    weight: f32,
    rgb: Rgb,
}

impl Light {
    fn layer(&mut self, c: Rgb, p: f32) {
        let w = p.max(0.0);
        self.weight += w;
        for (sum, v) in self.rgb.iter_mut().zip(c) {
            *sum += v * w;
        }
    }

    fn finish(self) -> (f32, Rgb) {
        (self.weight, self.rgb.map(|v| v / self.weight.max(1e-6)))
    }
}

/// Paint one of the five Aurora variations (`variant` in `0..5`) using `pal`.
pub(super) fn aurora(variant: u8, pal: &AuroraPalette, x: f32, y: f32, depth: f32) -> (f32, Rgb) {
    let mut l = Light::default();
    if y > 0.49 {
        return l.finish();
    }
    let q = 0.55 + 0.85 * depth;
    let u = x + 0.28 * y;
    let reach = smoothstep(0.055, 0.44, u) * g(u - 0.69, 0.55);
    let sky = blob(x, y, 0.70, 0.0, 0.49, 0.215);
    let d = y - 0.076 - q * (0.043 * (u * 8.6 + 0.1).sin() + 0.022 * (13.1 * u + 2.7).cos());
    let r = d - 0.026 - 0.055 * (u * 7.0 - 1.6).sin();
    let silk = 0.96
        + 0.16 * noise(u * 110.0, 11.0)
        + 0.15 * noise(u * 275.0, 11.0)
        + 0.065 * (u * 187.0).sin();
    let c = &pal.c;
    match variant {
        // 0: Silk — five pigment layers with fine curtain grain.
        0 => {
            let near = reach * g(u - 0.65, 0.30) * silk;
            l.layer(c[0], 0.54 * sky);
            l.layer(
                c[1],
                reach * (0.36 * g(d + 0.054, 0.083) * silk + 0.13 * g(r + 0.06, 0.09)),
            );
            l.layer(
                c[2],
                near * (0.32 * g(d, 0.021) + 0.14 * g(d + 0.018, 0.048) + 0.085 * g(d, 0.004)),
            );
            l.layer(
                c[3],
                (0.31 * g(r, 0.024) + 0.14 * g(r + 0.044, 0.064) + 0.073 * g(r, 0.005))
                    * g(u - 0.82, 0.32)
                    * silk,
            );
            l.layer(c[4], 0.045 * g(d, 0.009) * reach);
        }
        // 1: Polar glass — magnetic field lines along a gently rippled curtain.
        1 => {
            let s = x + 0.33 * y + 0.022 * (x * 13.0).sin();
            let a = y
                - 0.067
                - q * (0.028 * (s * 12.0 + 0.7).cos()
                    + 0.016 * (s * 20.0 - 0.45).sin()
                    + 0.004 * noise(23.0 * s, 3.0));
            let rays = 1.0
                + 0.34 * noise(s * 110.0, 5.0)
                + 0.28 * noise(s * 239.0, 9.0)
                + 0.16 * noise(s * 576.0, 2.0);
            let weight = g(s - 0.61, 0.29) * rays;
            let peak = 0.59 + 0.38 * (12.5 * s + 0.32).sin();
            l.layer(c[0], 0.40 * sky);
            l.layer(c[1], 0.32 * g(r, 0.049) * g(u - 0.84, 0.20) * silk);
            l.layer(c[2], 0.34 * g(a + 0.065, 0.067) * weight);
            l.layer(
                mix_rgb(c[3], c[4], peak),
                0.60 * weight * g(a + 0.015, blend(0.048, 0.025, smoothstep(-0.02, 0.015, a))),
            );
            l.layer(
                c[5],
                weight * (0.16 * g(a, 0.0045) + 0.11 * g(a + 0.005, 0.012)) * peak,
            );
            l.layer(c[5], 0.25 * motes(x, y, 24.0) * g(y - 0.08, 0.07) * reach);
        }
        // 2: Afterglow — warm shifted filaments and accent shadows.
        2 => {
            let a = y - 0.051 - q * 0.040 * ((u - 0.553) * 9.5).cos();
            let b = y - 0.057 + q * 0.045 * ((u - 0.46) * 10.1).cos();
            let lamp = g(u - 0.575, 0.17);
            let fire = 0.84 + 0.54 * clouds(u * 22.0, a * 70.0 + 12.0);
            l.layer(c[0], 0.44 * sky);
            l.layer(c[1], 0.45 * g(b + 0.01, 0.048) * g(u - 0.76, 0.245) * silk);
            l.layer(c[2], 0.53 * g(a + 0.014, 0.04) * g(u - 0.55, 0.243) * fire);
            l.layer(mix_rgb(c[2], c[3], lamp), 0.47 * g(a, 0.012) * reach * fire);
            for (shift, radius, energy) in [
                (0.0, 0.0025, 0.32),
                (-0.013, 0.0016, 0.13),
                (0.019, 0.0038, 0.09),
            ] {
                let drift = shift * (0.70 + 0.58 * (16.0 * u).sin() + 0.35 * noise(u * 18.0, 9.0));
                l.layer(c[4], energy * g(a - drift, radius) * lamp * fire);
            }
            l.layer(c[5], 0.14 * g(b, 0.005) * g(u - 0.78, 0.16));
        }
        // 3: Iris — refracted colour across a flowing, translucent fold.
        3 => {
            let (j, k) = (x - 0.628, (y - 0.049) * 2.46);
            let (sn, cs) = (1.74 * q * g(j.hypot(k), 0.215) - 0.25).sin_cos();
            let (p, v) = (j * cs - k * sn, j * sn + k * cs);
            let fold = v + 0.056 + 0.012 * (p * 21.0).sin() + 0.014 * clouds(p * 15.0, v * 9.0);
            let s = g(p, 0.325);
            let f = 0.93 + 0.21 * noise(p * 114.0, v * 6.0);
            l.layer(c[0], 0.46 * sky);
            l.layer(c[1], 0.32 * g(v, 0.19) * s);
            l.layer(
                mix_rgb(c[2], c[3], 0.5 + 0.5 * (p * 13.0 + 1.0).cos()),
                0.56 * g(fold, 0.071) * s * f,
            );
            l.layer(c[4], 0.40 * g(v - 0.110, 0.051) * g(p + 0.01, 0.271));
            l.layer(c[2], 0.11 * g(v - 0.125, 0.013) * s);
            l.layer(
                c[5],
                (0.31 * g(fold, 0.009) + 0.15 * g(fold + 0.023, 0.006)) * s * f,
            );
        }
        // 4: Noctilucent — fine icy edges along wisps of backlit cloud.
        _ => {
            let a = y - 0.056 + 0.043 * q * ((x - 0.595) * 10.1).sin();
            let drift = clouds(u * 8.2, 12.0 + a * 15.0);
            let f = a + 0.068 * drift;
            let fog = clouds(u * 26.0 + 2.0, f * 81.0);
            let w = g(u - 0.61, 0.29);
            let light = (0.44 + 1.05 * fog + 0.43 * drift).max(0.0);
            l.layer(c[0], 0.44 * sky);
            l.layer(c[1], 0.44 * g(r + 0.021, 0.047) * g(u - 0.84, 0.16));
            l.layer(c[2], (0.38 + fog) * w * g(a, 0.070));
            l.layer(c[3], 0.90 * light * w * g(f, 0.032));
            l.layer(
                c[4],
                light.powi(2) * w * (0.94 * g(f + 0.001, 0.010) + 0.32 * g(f - 0.016, 0.006)),
            );
            l.layer(c[5], 0.50 * motes(x, y, 37.0) * reach * g(a, 0.071));
        }
    }
    l.finish()
}
