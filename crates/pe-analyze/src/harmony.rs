//! What darktable's **auto** button in color harmonizer finds: the harmony rule and the anchor hue
//! that cover most of a photo's color as it is. A port of `_update_histogram`, `_score_harmony` and
//! `_auto_detect_harmony` in darktable 5.6.2's `src/iop/colorharmonizer.c` (GPL-3.0-or-later),
//! in single precision like the original, so that ties fall the same way.

use std::f32::consts::PI;
use std::sync::LazyLock;

use pe_core::color::{REC2020_TO_XYZ, SRGB_TO_XYZ};
use pe_core::matrix;

const HUE_BINS: usize = 360;
/// Steps of the tables between darktable's UCS hue and the painter's (RYB) hue.
const STEPS: usize = 720;

/// Chroma-weighted amount of each hue.
pub type HueHistogram = [f32; HUE_BINS];

/// The rules in darktable's order (`dt_iop_colorharmonizer_rule_t`): the name and the hues in
/// twelfths of the painter's circle from the anchor.
const RULES: [(&str, &[f32]); 9] = [
    ("monochromatic", &[0.0]),
    ("analogous", &[-1.0, 0.0, 1.0]),
    ("analogous complementary", &[-1.0, 0.0, 1.0, 6.0]),
    ("complementary", &[0.0, 6.0]),
    ("split complementary", &[0.0, 5.0, 7.0]),
    ("dyad", &[-1.0, 1.0]),
    ("triad", &[0.0, 4.0, 8.0]),
    ("tetrad", &[-1.0, 1.0, 5.0, 7.0]),
    ("square", &[0.0, 3.0, 6.0, 9.0]),
];

/// A harmony as color harmonizer stores it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Harmony {
    /// darktable's number of the rule.
    pub rule: u8,
    /// The anchor in darktable's UCS hue, 0 to 1.
    pub anchor_hue: f32,
    /// Share of the photo's color the harmony covers already, 0 to 1.
    pub covered: f32,
}

impl Harmony {
    /// darktable's English name of the rule.
    pub fn rule_name(&self) -> &'static str {
        RULES[self.rule as usize].0
    }

    /// The anchor as darktable's slider shows it, in degrees of the painter's circle.
    pub fn anchor_degrees(&self) -> f32 {
        look_up(&TABLES.0, self.anchor_hue) * 360.0
    }
}

/// The hues of an image as color harmonizer receives it: linear sRGB values, unclipped.
pub fn hue_histogram(pixels: &[[f32; 3]]) -> HueHistogram {
    let to_rec2020 = matrix::to_f32(&matrix::mul(
        &matrix::inverse(&REC2020_TO_XYZ).expect("the Rec.2020 matrix is invertible"),
        &SRGB_TO_XYZ,
    ));
    let to_xyz = matrix::to_f32(&REC2020_TO_XYZ);
    let mut histogram = [0.0; HUE_BINS];
    for pixel in pixels {
        // darktable's working space is linear Rec.2020, and the module clips negative values there.
        let rgb = matrix::apply(&to_rec2020, *pixel).map(|v| v.max(0.0));
        let (chroma, hue) = chroma_and_hue(matrix::apply(&to_xyz, rgb));
        if chroma > 0.01 {
            let hue = (hue + PI) / (2.0 * PI);
            histogram[(hue * HUE_BINS as f32) as usize % HUE_BINS] += chroma;
        }
    }
    histogram
}

/// The rule and anchor that cover most of the color. `None` for a photo without color.
pub fn detect(histogram: &HueHistogram) -> Option<Harmony> {
    let mut smooth = *histogram;
    for _ in 0..3 {
        let before = smooth;
        for (bin, value) in smooth.iter_mut().enumerate() {
            let previous = before[(bin + HUE_BINS - 1) % HUE_BINS];
            let next = before[(bin + 1) % HUE_BINS];
            *value = (previous + before[bin] + next) * (1.0 / 3.0);
        }
    }
    if smooth.iter().sum::<f32>() <= 1e-6 {
        return None;
    }
    let mut best: Option<Harmony> = None;
    for rule in 0..RULES.len() as u8 {
        for step in 0..360u16 {
            let anchor_hue = f32::from(step) / 360.0;
            let covered = score(&smooth, &nodes(rule, anchor_hue));
            if best.is_none_or(|b| covered > b.covered) {
                best = Some(Harmony {
                    rule,
                    anchor_hue,
                    covered,
                });
            }
        }
    }
    best
}

/// The harmony's hues in darktable's UCS hue, 0 to 1.
fn nodes(rule: u8, anchor_hue: f32) -> Vec<f32> {
    let rotation = (look_up(&TABLES.0, anchor_hue) * 360.0).round() as i32 % 360;
    let anchor = rotation as f32 / 360.0;
    RULES[rule as usize]
        .1
        .iter()
        .map(|twelfths| {
            let angle = twelfths / 12.0 + anchor;
            look_up(&TABLES.1, angle - angle.floor())
        })
        .collect()
}

fn circular_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
    if d > 0.5 { 1.0 - d } else { d }
}

fn score(histogram: &HueHistogram, nodes: &[f32]) -> f32 {
    let sigma = 0.5 / nodes.len() as f32;
    let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma);
    let (mut total, mut covered) = (0.0f32, 0.0f32);
    for (bin, amount) in histogram.iter().enumerate() {
        if *amount <= 0.0 {
            continue;
        }
        let hue = (bin as f32 + 0.5) / HUE_BINS as f32;
        let weight = nodes
            .iter()
            .map(|n| circular_distance(hue, *n))
            .map(|d| (-d * d * inv_2sigma2).exp())
            .fold(0.0, f32::max);
        covered += amount * weight;
        total += amount;
    }
    if total > 1e-6 { covered / total } else { 0.0 }
}

/// UCS hue to painter's hue, and back.
static TABLES: LazyLock<(Vec<f32>, Vec<f32>)> = LazyLock::new(|| {
    let to_ryb: Vec<f32> = (0..STEPS)
        .map(|i| ryb_hue(i as f32 / STEPS as f32))
        .collect();
    let to_ucs = (0..STEPS)
        .map(|j| {
            let target = j as f32 / STEPS as f32;
            let (mut nearest, mut at) = (1.0, 0);
            for (i, hue) in to_ryb.iter().enumerate() {
                let d = circular_distance(*hue, target);
                if d < nearest {
                    (nearest, at) = (d, i);
                }
            }
            at as f32 / STEPS as f32
        })
        .collect();
    (to_ryb, to_ucs)
});

fn look_up(table: &[f32], hue: f32) -> f32 {
    let position = hue * STEPS as f32;
    let first = position as usize % STEPS;
    let (mut a, mut b) = (table[first], table[(first + 1) % STEPS]);
    if b - a > 0.5 {
        b -= 1.0;
    } else if a - b > 0.5 {
        a -= 1.0;
    }
    let hue = a + position.fract() * (b - a);
    if hue < 0.0 { hue + 1.0 } else { hue }
}

/// `_ucs_hue_to_ryb_hue`: a vivid sRGB color of this hue, its RGB hue, and that on the painter's
/// circle.
fn ryb_hue(ucs_hue: f32) -> f32 {
    const LIGHTNESS: f32 = 0.65;
    const RYB: [f32; 7] = [
        0.0,
        1.0 / 3.0,
        0.472_217,
        0.611_105,
        0.715_271,
        5.0 / 6.0,
        1.0,
    ];
    let hue = ucs_hue * 2.0 * PI - PI;
    let (mut low, mut high) = (0.0f32, 2.0f32);
    for _ in 0..16 {
        let middle = (low + high) * 0.5;
        if ucs_to_linear_srgb(LIGHTNESS, middle, hue)
            .iter()
            .all(|v| (0.0..=1.0).contains(v))
        {
            low = middle;
        } else {
            high = middle;
        }
    }
    let [r, g, b] = ucs_to_linear_srgb(LIGHTNESS, low * 0.85, hue).map(|v| v.clamp(0.0, 1.0));
    let max = r.max(g).max(b);
    let delta = max - r.min(g).min(b);
    let sixths = if r == max {
        (g - b) / delta
    } else if g == max {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };
    let hue = (sixths / 6.0).rem_euclid(1.0);
    let knot = ((hue * 6.0) as usize).min(5);
    RYB[knot] + (hue * 6.0 - knot as f32) * (RYB[knot + 1] - RYB[knot])
}

const L_STAR_RANGE: f32 = 2.098_883_8;
const FACTORS: [f32; 2] = [1.396_562_2, 1.451_395_4];
const HALF_VALUES: [f32; 2] = [1.492_173_6, 1.524_886_4];

fn l_star(y: f32) -> f32 {
    let y_hat = y.powf(0.631_651_34);
    L_STAR_RANGE * y_hat / (y_hat + 1.124_267_7)
}

fn away_from_zero(v: f32) -> f32 {
    if v >= 0.0 {
        v.max(f32::MIN_POSITIVE)
    } else {
        v.min(-f32::MIN_POSITIVE)
    }
}

/// Chroma and hue (radians) in darktable's UCS of a D65 XYZ color.
fn chroma_and_hue(xyz: [f32; 3]) -> (f32, f32) {
    let sum = xyz[0] + xyz[1] + xyz[2];
    if sum <= 0.0 {
        return (0.0, 0.0);
    }
    let (x, y) = (xyz[0] / sum, xyz[1] / sum);
    let d = away_from_zero(0.318_707_3 * x + 2.167_437 * y + 0.291_320_55);
    let uv = [
        (-0.783_941 * x + 0.277_512_98 * y + 0.153_836_58) / d,
        (0.745_273_5 * x - 0.205_375_87 * y - 0.165_478_38) / d,
    ];
    let star: [f32; 2] =
        std::array::from_fn(|c| FACTORS[c] * uv[c] / (uv[c].abs() + HALF_VALUES[c]));
    let u = -1.124_983_9 * star[0] - 0.980_483_7 * star[1];
    let v = 1.863_233_2 * star[0] + 1.971_853_1 * star[1];
    let chroma = 15.932_994 * l_star(xyz[1]).powf(0.652_399_8) * (u * u + v * v).powf(0.600_755_7)
        / l_star(1.0);
    (chroma, v.atan2(u))
}

fn ucs_to_linear_srgb(lightness: f32, chroma: f32, hue: f32) -> [f32; 3] {
    let white = l_star(1.0);
    let l = (lightness * white).clamp(0.0, 2.09885);
    let m = if l == 0.0 {
        0.0
    } else {
        (chroma * white / (15.932_994 * l.powf(0.652_399_8))).powf(0.832_285_1)
    };
    let (u, v) = (m * hue.cos(), m * hue.sin());
    let star = [
        -5.037_522_3 * u - 2.504_856_3 * v,
        4.760_029_3 * u + 2.874_013 * v,
    ];
    let uv: [f32; 2] =
        std::array::from_fn(|c| -HALF_VALUES[c] * star[c] / (star[c].abs() - FACTORS[c]));
    let d = away_from_zero(0.940_254_75 * uv[0] + uv[1] - 0.025_632_597);
    let x = (0.167_171_47 * uv[0] + 0.141_299_8 * uv[1] - 0.008_015_313) / d;
    let y = (-0.150_959_09 * uv[0] - 0.155_185_06 * uv[1] - 0.008_433_124) / d;
    let luminance = (1.124_267_7 * l / (L_STAR_RANGE - l)).powf(1.583_151_8);
    let xyz = if y == 0.0 {
        [0.0; 3]
    } else {
        [luminance * x / y, luminance, luminance * (1.0 - x - y) / y]
    };
    let [x, y, z] = xyz;
    [
        3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z,
        -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z,
        0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What darktable 5.6.2's own C code finds for the same histograms (its functions compiled
    /// on their own; `peaks` are position, half width and height of each hue).
    const DARKTABLE: &str = include_str!("../tests/data/harmony-darktable-5.6.2.jsonl");

    #[test]
    fn the_same_harmony_as_darktables_own_code() {
        let mut checked = 0;
        for line in DARKTABLE.lines() {
            let case: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut histogram = [0.0f32; HUE_BINS];
            for peak in case["peaks"].as_array().unwrap() {
                let [at, width, height] = [0, 1, 2].map(|i| peak[i].as_i64().unwrap());
                for (bin, amount) in histogram.iter_mut().enumerate() {
                    let d = (bin as i64 - at).abs();
                    let d = d.min(HUE_BINS as i64 - d);
                    if d < width {
                        *amount += (height * (width - d)) as f32;
                    }
                }
            }
            let found = detect(&histogram).unwrap();
            assert_eq!(i64::from(found.rule), case["rule"], "{line}: {found:?}");
            assert_eq!(
                (found.anchor_hue * 360.0).round() as i64,
                case["anchor_degrees_ucs"],
                "{line}: {found:?}"
            );
            checked += 1;
        }
        assert_eq!(checked, 40);
    }

    #[test]
    fn colors_land_where_darktable_puts_them() {
        // xyY (0.4, 0.35, 0.3) in darktable's C: chroma 0.038515, hue 0.503686.
        let (chroma, hue) = chroma_and_hue([0.3 * 0.4 / 0.35, 0.3, 0.3 * 0.25 / 0.35]);
        assert!((chroma - 0.038_515).abs() < 1e-5, "{chroma}");
        assert!((hue - 0.503_686).abs() < 1e-5, "{hue}");
    }

    #[test]
    fn a_gray_photo_has_no_harmony() {
        assert_eq!(detect(&hue_histogram(&[[0.18; 3]; 100])), None);
    }
}
