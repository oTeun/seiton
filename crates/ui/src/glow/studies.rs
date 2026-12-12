//! Multi-layer backdrop variations for Aurora and Eclipse (UI-27).
//!
//! Each variation composes translucent pigment layers in card-width coordinates (`x` in `0..1`,
//! `y` in `0..ASPECT`). Adding variations to other backdrop families can follow the same
//! pattern.

use super::{blob, smoothstep, srgb};

type Rgb = [f32; 3];

/// Named variations for [`super::GlowShape::Aurora`].
pub const AURORA_VARIANTS: [&str; 5] = ["Silk", "Polar glass", "Afterglow", "Iris", "Noctilucent"];

/// Named variations for [`super::GlowShape::Eclipse`].
pub const ECLIPSE_VARIANTS: [&str; 5] =
    ["Opal", "Prominence", "Blue hour", "Totality", "Thin film"];

fn g(d: f32, w: f32) -> f32 {
    (-(d / w).powi(2)).exp()
}

fn ramp(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

fn blend(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

fn tint(a: u32, b: u32, t: f32) -> Rgb {
    let c = srgb(a);
    let d = srgb(b);
    [0, 1, 2].map(|i| blend(c[i], d[i], t.clamp(0.0, 1.0)))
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
    fn add(&mut self, c: u32, p: f32) {
        self.layer(srgb(c), p);
    }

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

/// Paint one of the five Aurora variations (`variant` in `0..5`).
pub(super) fn aurora(variant: u8, x: f32, y: f32, depth: f32) -> (f32, Rgb) {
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
    match variant {
        // 0: Silk — five pigment layers with fine curtain grain.
        0 => {
            let near = reach * g(u - 0.65, 0.30) * silk;
            l.add(0x20_40e5, 0.54 * sky);
            l.add(
                0x91_71ff,
                reach * (0.36 * g(d + 0.054, 0.083) * silk + 0.13 * g(r + 0.06, 0.09)),
            );
            l.add(
                0xd7_a2ff,
                near * (0.32 * g(d, 0.021) + 0.14 * g(d + 0.018, 0.048) + 0.085 * g(d, 0.004)),
            );
            l.add(
                0x00_c5fa,
                (0.31 * g(r, 0.024) + 0.14 * g(r + 0.044, 0.064) + 0.073 * g(r, 0.005))
                    * g(u - 0.82, 0.32)
                    * silk,
            );
            l.add(0xec_e8ff, 0.045 * g(d, 0.009) * reach);
        }
        // 1: Polar glass — magnetic field lines along a gently rippled green curtain.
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
            l.add(0x27_3bca, 0.40 * sky);
            l.add(0x9c_5be9, 0.32 * g(r, 0.049) * g(u - 0.84, 0.20) * silk);
            l.add(0x05_8dbd, 0.34 * g(a + 0.065, 0.067) * weight);
            l.layer(
                tint(0x1d_a7ed, 0x33_ffb0, peak),
                0.60 * weight * g(a + 0.015, blend(0.048, 0.025, smoothstep(-0.02, 0.015, a))),
            );
            l.add(
                0xc8_ffdd,
                weight * (0.16 * g(a, 0.0045) + 0.11 * g(a + 0.005, 0.012)) * peak,
            );
            l.add(
                0xa6_ecff,
                0.25 * motes(x, y, 24.0) * g(y - 0.08, 0.07) * reach,
            );
        }
        // 2: Afterglow — peach filaments and violet shadows.
        2 => {
            let a = y - 0.051 - q * 0.040 * ((u - 0.553) * 9.5).cos();
            let b = y - 0.057 + q * 0.045 * ((u - 0.46) * 10.1).cos();
            let lamp = g(u - 0.575, 0.17);
            let fire = 0.84 + 0.54 * clouds(u * 22.0, a * 70.0 + 12.0);
            l.add(0x46_30b6, 0.44 * sky);
            l.add(
                0x8c_52fe,
                0.45 * g(b + 0.01, 0.048) * g(u - 0.76, 0.245) * silk,
            );
            l.add(
                0xff_3d91,
                0.53 * g(a + 0.014, 0.04) * g(u - 0.55, 0.243) * fire,
            );
            l.layer(
                tint(0xff_60ab, 0xff_ae63, lamp),
                0.47 * g(a, 0.012) * reach * fire,
            );
            for (shift, radius, energy) in [
                (0.0, 0.0025, 0.32),
                (-0.013, 0.0016, 0.13),
                (0.019, 0.0038, 0.09),
            ] {
                let drift = shift * (0.70 + 0.58 * (16.0 * u).sin() + 0.35 * noise(u * 18.0, 9.0));
                l.add(0xff_e6bf, energy * g(a - drift, radius) * lamp * fire);
            }
            l.add(0xd8_a1ff, 0.14 * g(b, 0.005) * g(u - 0.78, 0.16));
        }
        // 3: Iris — refracted violet and cyan across a flowing fold.
        3 => {
            let (j, k) = (x - 0.628, (y - 0.049) * 2.46);
            let (sn, cs) = (1.74 * q * g(j.hypot(k), 0.215) - 0.25).sin_cos();
            let (p, v) = (j * cs - k * sn, j * sn + k * cs);
            let fold = v + 0.056 + 0.012 * (p * 21.0).sin() + 0.014 * clouds(p * 15.0, v * 9.0);
            let s = g(p, 0.325);
            let f = 0.93 + 0.21 * noise(p * 114.0, v * 6.0);
            l.add(0x34_24c8, 0.46 * sky);
            l.add(0x28_5efd, 0.32 * g(v, 0.19) * s);
            l.layer(
                tint(0x71_38ff, 0xff_70de, 0.5 + 0.5 * (p * 13.0 + 1.0).cos()),
                0.56 * g(fold, 0.071) * s * f,
            );
            l.add(0x3c_edfc, 0.40 * g(v - 0.110, 0.051) * g(p + 0.01, 0.271));
            l.add(0xa4_a3ff, 0.11 * g(v - 0.125, 0.013) * s);
            l.add(
                0xff_ccfb,
                (0.31 * g(fold, 0.009) + 0.15 * g(fold + 0.023, 0.006)) * s * f,
            );
        }
        // 4: Noctilucent — icy edges along wisps of backlit cloud.
        _ => {
            let a = y - 0.056 + 0.043 * q * ((x - 0.595) * 10.1).sin();
            let drift = clouds(u * 8.2, 12.0 + a * 15.0);
            let f = a + 0.068 * drift;
            let fog = clouds(u * 26.0 + 2.0, f * 81.0);
            let w = g(u - 0.61, 0.29);
            let light = (0.44 + 1.05 * fog + 0.43 * drift).max(0.0);
            l.add(0x19_40d4, 0.44 * sky);
            l.add(0x5d_45de, 0.44 * g(r + 0.021, 0.047) * g(u - 0.84, 0.16));
            l.add(0x08_76ee, (0.38 + fog) * w * g(a, 0.070));
            l.add(0x3e_cafc, 0.90 * light * w * g(f, 0.032));
            l.add(
                0xda_ffff,
                light.powi(2) * w * (0.94 * g(f + 0.001, 0.010) + 0.32 * g(f - 0.016, 0.006)),
            );
            l.add(0xe1_ffff, 0.50 * motes(x, y, 37.0) * reach * g(a, 0.071));
        }
    }
    l.finish()
}

/// Paint one of the five Eclipse variations (`variant` in `0..5`).
pub(super) fn eclipse(variant: u8, x: f32, y: f32, position: f32) -> (f32, Rgb) {
    let mut l = Light::default();
    if y > 0.49 {
        return l.finish();
    }
    let (cx, cy, r, bias, range) = match variant {
        0 => (0.672, -0.086, 0.151, -0.12, 1.9),
        1 => (0.739, -0.122, 0.196, -0.49, 1.07),
        2 => (0.602, -0.59, 0.653, 0.02, 0.73),
        3 => (0.626, 0.054, 0.044, -0.61, 5.6),
        _ => (0.64, -0.152, 0.219, 0.14, 1.44),
    };
    let (u, v) = (x - cx, y - cy);
    let d = u.hypot(v) - r;
    let (s, c) = (bias + (position - 0.5) * range).sin_cos();
    let t = u * c - v * s;
    let n = u * s + v * c - r;
    let flare = |width, height| blob(t, n, 0.0, 0.0, width, height);
    let sky = blob(x, y, cx, 0.0, 0.35, 0.21);
    let outside = |width: f32| smoothstep(-width, width, d);
    let surface = outside(0.0028);
    let phase = u.atan2(v);
    let ray = 1.0
        + 0.73 * clouds(phase * 24.0 + 3.0, d * 9.0 + 5.0)
        + 0.20 * noise(phase * 107.0, d * 16.0);
    let dust = surface * motes(x, y, 31.0) * g(d - 0.016, 0.061) * sky;
    match variant {
        // 0: Opal — cool diffraction edge separating the dark disc from a violet corona.
        0 => {
            let f = flare(0.105, 0.065);
            let col = tint(0x20_bcff, 0xd3_65ff, smoothstep(-0.15, 0.095, t));
            l.add(0x49_30c7, 0.48 * sky * outside(0.016));
            l.layer(col, (0.32 + 0.31 * f) * ray * g(d, 0.037) * outside(0.008));
            l.add(0x59_67ff, 0.36 * g(d - 0.004, 0.008) * ray);
            l.add(0xff_ddfe, (0.25 + 0.67 * f) * g(d, 0.0019));
            l.add(0x66_e4ff, 0.20 * g(d + 0.003, 0.002) * flare(0.065, 0.05));
            l.add(0xd0_d5ff, 0.28 * dust);
        }
        // 1: Prominence — amber inner lip with thin tongues of plasma.
        1 => {
            let f = flare(0.115, 0.059);
            let plasma = clouds(t * 100.0 + 5.0, d * 175.0) + 0.45 * noise(t * 268.0, d * 235.0);
            let p = g(d - 0.004 - 0.013 * plasma, 0.0036) * (0.58 + plasma);
            l.add(0x71_2657, 0.42 * sky * outside(0.030));
            l.add(
                0xce_3d30,
                (0.19 + 0.62 * f) * ray * g(d, 0.042) * outside(0.007),
            );
            l.add(0xff_701b, (0.17 + 0.50 * f) * g(d, 0.011) * ray * surface);
            l.add(0xff_b13e, 1.19 * p * f);
            l.add(0xff_ecd4, (0.19 + 1.6 * f) * g(d, 0.0018));
            l.add(0xff_bb60, 0.63 * dust * f.sqrt());
        }
        // 2: Blue hour — warm sunrise peeking through a stratified blue horizon.
        2 => {
            let f = flare(0.093, 0.034);
            let haze = clouds(u * 19.0, d * 136.0 + 15.0);
            let upper = outside(0.005);
            l.add(0x06_2b96, 0.49 * sky * upper);
            l.add(0x19_7bf9, 0.47 * g(d, 0.038) * g(u, 0.306) * upper);
            l.add(0x75_dfff, 0.40 * g(d - 0.003, 0.005) * g(u, 0.288));
            l.add(0xb6_75b3, 0.42 * g(d - 0.001, 0.018) * g(t, 0.178));
            l.add(0xff_924e, 0.87 * f * g(d, 0.012));
            l.add(
                0xff_efd5,
                1.54 * g(d, 0.0022) * g(t, 0.088) + 1.2 * flare(0.018, 0.004),
            );
            l.add(
                0x6d_a2ff,
                0.55 * (0.29 + haze) * g(d + 0.011, 0.008) * g(u, 0.24),
            );
            l.add(0x86_b9ff, 0.25 * dust);
        }
        // 3: Totality — radial streamers, broken pink ring, cobalt sky.
        3 => {
            let f = flare(0.045, 0.053);
            let beam = (ray * ray).min(2.0);
            let mag = 0.53 + 0.42 * (phase * 2.0 - 0.8).cos();
            let outer = outside(0.005);
            l.add(0x39_2ab9, 0.36 * sky * outer);
            l.layer(
                tint(0x5c_30ff, 0xf1_4ebc, mag),
                0.50 * g(d, 0.062) * beam * outer,
            );
            l.add(0xff_88a6, 0.52 * g(d, 0.015) * outer * ray * f);
            l.add(0xff_9beb, 0.33 * g(d, 0.0034) * ray);
            l.add(0xff_ebfe, (0.11 + 0.71 * f) * g(d, 0.0016) * ray);
            l.add(0xea_d8ff, 0.44 * motes(x, y, 28.0) * outer * sky);
        }
        // 4: Thin film — green-to-rose iridescence with offset interference arcs.
        _ => {
            let a = 0.5 + 0.5 * (t * 19.0 + d * 49.0 + 1.6).cos();
            let f = flare(0.083, 0.033);
            let band = outside(0.008) * g(d, 0.043) * g(u, 0.238);
            l.add(0x17_4c97, 0.38 * sky * outside(0.030));
            l.layer(tint(0x21_e8c6, 0xff_85a6, a), 0.66 * band * ray);
            l.layer(
                tint(0xbc_fffa, 0xff_efa0, a),
                (0.38 + 0.38 * f) * g(d, 0.0022),
            );
            l.add(0x7a_ffdb, 0.20 * g(d - 0.010, 0.0017) * g(t + 0.09, 0.063));
            l.add(0xff_87c0, 0.14 * g(d + 0.007, 0.0022) * g(t - 0.042, 0.093));
            l.add(0xff_e6c6, 0.26 * f + 0.36 * flare(0.035, 0.005));
            l.add(
                0xff_fffa,
                0.81 * flare(0.007, 0.004)
                    + 0.33 * flare(0.0012, 0.017)
                    + 0.29 * flare(0.087, 0.0009),
            );
        }
    }
    l.finish()
}
