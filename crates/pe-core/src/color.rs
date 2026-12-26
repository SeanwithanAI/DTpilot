//! Color conversions and color-difference formulas.
//!
//! Conventions: RGB triples are `[f32; 3]`. "Linear sRGB" means linear light with sRGB/Rec.709
//! primaries and a D65 white point. CIELAB here uses the D65 white point, which is the usual
//! choice when comparing sRGB images with each other.

use crate::matrix::{self, Mat3};

/// D65 white point in XYZ, normalized to Y = 1.
pub const D65_XYZ: [f32; 3] = [0.950_47, 1.0, 1.088_83];

/// sRGB transfer function, encoded value to linear light.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB transfer function, linear light to encoded value.
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Linear sRGB to CIE XYZ (D65).
pub fn linear_srgb_to_xyz(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    [
        0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b,
        0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b,
        0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b,
    ]
}

/// CIE XYZ to CIELAB relative to the given white point.
pub fn xyz_to_lab(xyz: [f32; 3], white: [f32; 3]) -> [f32; 3] {
    const EPS: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    let f = |t: f32| {
        if t > EPS {
            t.cbrt()
        } else {
            (KAPPA * t + 16.0) / 116.0
        }
    };
    let fx = f(xyz[0] / white[0]);
    let fy = f(xyz[1] / white[1]);
    let fz = f(xyz[2] / white[2]);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Linear sRGB to CIELAB (D65 white).
pub fn linear_srgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    xyz_to_lab(linear_srgb_to_xyz(rgb), D65_XYZ)
}

/// CIELAB relative to the given white point back to CIE XYZ; the inverse of [`xyz_to_lab`].
pub fn lab_to_xyz(lab: [f32; 3], white: [f32; 3]) -> [f32; 3] {
    const EPS: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    let inverse = |f: f32| {
        let cube = f * f * f;
        if cube > EPS {
            cube
        } else {
            (116.0 * f - 16.0) / KAPPA
        }
    };
    [
        inverse(fx) * white[0],
        inverse(fy) * white[1],
        inverse(fz) * white[2],
    ]
}

/// CIELAB (D65 white) to linear sRGB; the inverse of [`linear_srgb_to_lab`].
pub fn lab_to_linear_srgb(lab: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = lab_to_xyz(lab, D65_XYZ);
    [
        3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z,
        -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z,
        0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z,
    ]
}

/// Linear sRGB to OKLab (Björn Ottosson, 2020).
pub fn linear_srgb_to_oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// CIE xy chromaticity of the D65 white point.
pub const D65_XY: [f64; 2] = [0.3127, 0.3290];
/// CIE xy chromaticity of the D50 white point.
pub const D50_XY: [f64; 2] = [0.3457, 0.3585];

/// Linear Rec.2020 (D65) to CIE XYZ.
pub const REC2020_TO_XYZ: Mat3 = [
    [
        0.636_958_048_301_291,
        0.144_616_903_586_208,
        0.168_880_975_164_172,
    ],
    [
        0.262_700_212_011_267,
        0.677_998_071_518_871,
        0.059_301_716_469_862,
    ],
    [0.0, 0.028_072_693_049_087, 1.060_985_057_710_791],
];

/// Linear sRGB (D65) to CIE XYZ, in double precision.
pub const SRGB_TO_XYZ: Mat3 = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175_0],
    [0.019_333_9, 0.119_192_0, 0.950_304_1],
];

/// Linear ProPhoto RGB (ROMM, D50 white) to XYZ. DNG rendering (tone curves, gain maps) is
/// defined in this space.
pub const PROPHOTO_TO_XYZ: Mat3 = [
    [0.797_674_9, 0.135_191_7, 0.031_353_4],
    [0.288_040_2, 0.711_874_1, 0.000_085_7],
    [0.0, 0.0, 0.825_21],
];

/// Linear Rec.2020 (D65) to linear ProPhoto RGB (D50), with Bradford adaptation.
pub fn rec2020_to_prophoto() -> Mat3 {
    let adapt = bradford(xy_to_xyz(D65_XY), xy_to_xyz(D50_XY));
    let xyz_to_prophoto =
        crate::matrix::inverse(&PROPHOTO_TO_XYZ).expect("the ProPhoto matrix is invertible");
    crate::matrix::mul(
        &xyz_to_prophoto,
        &crate::matrix::mul(&adapt, &REC2020_TO_XYZ),
    )
}

/// XYZ (Y = 1) of a chromaticity.
pub fn xy_to_xyz(xy: [f64; 2]) -> [f64; 3] {
    [xy[0] / xy[1], 1.0, (1.0 - xy[0] - xy[1]) / xy[1]]
}

/// Chromaticity of an XYZ color.
pub fn xyz_to_xy(xyz: [f64; 3]) -> [f64; 2] {
    let sum = xyz[0] + xyz[1] + xyz[2];
    [xyz[0] / sum, xyz[1] / sum]
}

/// Bradford chromatic adaptation matrix taking XYZ colors seen under `from_white` to how they
/// look under `to_white` (both as XYZ).
pub fn bradford(from_white: [f64; 3], to_white: [f64; 3]) -> Mat3 {
    const CONE: Mat3 = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let cone_inverse = matrix::inverse(&CONE).expect("Bradford matrix is invertible");
    let from = matrix::mul_vec(&CONE, from_white);
    let to = matrix::mul_vec(&CONE, to_white);
    let scale = matrix::diagonal([to[0] / from[0], to[1] / from[1], to[2] / from[2]]);
    matrix::mul(&cone_inverse, &matrix::mul(&scale, &CONE))
}

/// CIE 1960 uv of the Planckian (black body) locus at `kelvin`, using Krystek's 1985
/// approximation, valid from 1000 K to 15000 K.
pub fn planckian_uv(kelvin: f64) -> [f64; 2] {
    let t = kelvin;
    let u = (0.860_117_757 + 1.541_182_54e-4 * t + 1.286_412_12e-7 * t * t)
        / (1.0 + 8.424_202_35e-4 * t + 7.081_451_63e-7 * t * t);
    let v = (0.317_398_726 + 4.228_062_45e-5 * t + 4.204_816_91e-8 * t * t)
        / (1.0 - 2.897_418_16e-5 * t + 1.614_560_53e-7 * t * t);
    [u, v]
}

/// CIE 1960 uv of a CIE xy chromaticity.
pub fn xy_to_uv(xy: [f64; 2]) -> [f64; 2] {
    let denominator = -2.0 * xy[0] + 12.0 * xy[1] + 3.0;
    [4.0 * xy[0] / denominator, 6.0 * xy[1] / denominator]
}

/// CIE xy of a CIE 1960 uv chromaticity.
pub fn uv_to_xy(uv: [f64; 2]) -> [f64; 2] {
    let denominator = 2.0 * uv[0] - 8.0 * uv[1] + 4.0;
    [3.0 * uv[0] / denominator, 2.0 * uv[1] / denominator]
}

/// Tint units per unit of distance from the Planckian locus in CIE 1960 uv, positive on the green
/// side. Same scale and sign as Adobe's raw converters, so numbers are comparable: like the
/// temperature, the tint describes the *light*. Greenish light (fluorescent tubes) has a positive
/// tint, and correcting for it moves the image toward magenta, which is why raising a tint slider
/// makes a photo more magenta.
const TINT_SCALE: f64 = 3000.0;

/// Unit vector across the Planckian locus at `kelvin`, pointing to the green side (above it).
fn locus_normal(kelvin: f64) -> [f64; 2] {
    let step = kelvin * 1e-4;
    let (a, b) = (planckian_uv(kelvin - step), planckian_uv(kelvin + step));
    let tangent = [b[0] - a[0], b[1] - a[1]];
    let length = tangent[0].hypot(tangent[1]);
    // Rotate the tangent a quarter turn, then make sure it points up (toward larger v).
    let normal = [-tangent[1] / length, tangent[0] / length];
    if normal[1] < 0.0 {
        [-normal[0], -normal[1]]
    } else {
        normal
    }
}

/// Chromaticity of light described by a color temperature (1000 to 15000 K) and a tint: the
/// point on the Planckian locus at that temperature, moved across the locus by the tint
/// (positive toward green, negative toward magenta).
pub fn temperature_tint_to_xy(kelvin: f64, tint: f64) -> [f64; 2] {
    let kelvin = kelvin.clamp(1000.0, 15000.0);
    let (point, normal) = (planckian_uv(kelvin), locus_normal(kelvin));
    let offset = tint / TINT_SCALE;
    uv_to_xy([point[0] + offset * normal[0], point[1] + offset * normal[1]])
}

/// Color temperature and tint of a chromaticity; the inverse of [`temperature_tint_to_xy`].
pub fn xy_to_temperature_tint(xy: [f64; 2]) -> (f64, f64) {
    let kelvin = correlated_color_temperature(xy);
    let (uv, point, normal) = (xy_to_uv(xy), planckian_uv(kelvin), locus_normal(kelvin));
    let offset = (uv[0] - point[0]) * normal[0] + (uv[1] - point[1]) * normal[1];
    (kelvin, offset * TINT_SCALE)
}

/// Correlated color temperature in Kelvin of a chromaticity: the temperature of the nearest
/// point on the Planckian locus in CIE 1960 uv. Clamped to 1000..15000 K.
pub fn correlated_color_temperature(xy: [f64; 2]) -> f64 {
    let uv = xy_to_uv(xy);
    let distance = |t: f64| {
        let p = planckian_uv(t);
        (p[0] - uv[0]).powi(2) + (p[1] - uv[1]).powi(2)
    };
    // Coarse scan in mired steps, then golden-section refinement around the best sample.
    let (mut best, mut best_distance) = (1000.0, f64::MAX);
    let mut mired = 1e6 / 15000.0;
    while mired <= 1000.0 {
        let t = 1e6 / mired;
        let d = distance(t);
        if d < best_distance {
            (best, best_distance) = (t, d);
        }
        mired += 2.0;
    }
    let best_mired = 1e6 / best;
    let (mut low, mut high) = (
        1e6 / (best_mired + 2.0).min(1000.0),
        1e6 / (best_mired - 2.0).max(1e6 / 15000.0),
    );
    const PHI: f64 = 0.618_033_988_749_895;
    for _ in 0..60 {
        let a = high - PHI * (high - low);
        let b = low + PHI * (high - low);
        if distance(a) < distance(b) {
            high = b;
        } else {
            low = a;
        }
    }
    (low + high) / 2.0
}

/// CIEDE2000 color difference between two CIELAB colors.
///
/// Computed in `f64` because the formula is sensitive near hue discontinuities. Verified against
/// the test data published with Sharma, Wu and Dalal, "The CIEDE2000 Color-Difference Formula"
/// (2005).
pub fn delta_e_2000(lab1: [f32; 3], lab2: [f32; 3]) -> f32 {
    let (l1, a1, b1) = (lab1[0] as f64, lab1[1] as f64, lab1[2] as f64);
    let (l2, a2, b2) = (lab2[0] as f64, lab2[1] as f64, lab2[2] as f64);

    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let c_bar = (c1 + c2) / 2.0;
    let c_bar7 = c_bar.powi(7);
    let g = 0.5 * (1.0 - (c_bar7 / (c_bar7 + 25f64.powi(7))).sqrt());

    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = a1p.hypot(b1);
    let c2p = a2p.hypot(b2);

    let hue = |b: f64, ap: f64| {
        if b == 0.0 && ap == 0.0 {
            0.0
        } else {
            let h = b.atan2(ap).to_degrees();
            if h < 0.0 { h + 360.0 } else { h }
        }
    };
    let h1p = hue(b1, a1p);
    let h2p = hue(b2, a2p);

    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh_deg = if c1p * c2p == 0.0 {
        0.0
    } else {
        let d = h2p - h1p;
        if d > 180.0 {
            d - 360.0
        } else if d < -180.0 {
            d + 360.0
        } else {
            d
        }
    };
    let dh = 2.0 * (c1p * c2p).sqrt() * (dh_deg.to_radians() / 2.0).sin();

    let l_bar = (l1 + l2) / 2.0;
    let c_bar_p = (c1p + c2p) / 2.0;
    let h_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };

    let t = 1.0 - 0.17 * (h_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_bar).to_radians().cos()
        + 0.32 * (3.0 * h_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_bar - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let c_bar_p7 = c_bar_p.powi(7);
    let rc = 2.0 * (c_bar_p7 / (c_bar_p7 + 25f64.powi(7))).sqrt();
    let l50 = (l_bar - 50.0).powi(2);
    let sl = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let sc = 1.0 + 0.045 * c_bar_p;
    let sh = 1.0 + 0.015 * c_bar_p * t;
    let rt = -(2.0 * d_theta).to_radians().sin() * rc;

    let (tl, tc, th) = (dl / sl, dc / sc, dh / sh);
    (tl * tl + tc * tc + th * th + rt * tc * th).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test data from Sharma, Wu, Dalal (2005), Table 1: L1 a1 b1 L2 a2 b2 ΔE00.
    const SHARMA: [[f32; 7]; 34] = [
        [50.0, 2.6772, -79.7751, 50.0, 0.0, -82.7485, 2.0425],
        [50.0, 3.1571, -77.2803, 50.0, 0.0, -82.7485, 2.8615],
        [50.0, 2.8361, -74.0200, 50.0, 0.0, -82.7485, 3.4412],
        [50.0, -1.3802, -84.2814, 50.0, 0.0, -82.7485, 1.0000],
        [50.0, -1.1848, -84.8006, 50.0, 0.0, -82.7485, 1.0000],
        [50.0, -0.9009, -85.5211, 50.0, 0.0, -82.7485, 1.0000],
        [50.0, 0.0, 0.0, 50.0, -1.0, 2.0, 2.3669],
        [50.0, -1.0, 2.0, 50.0, 0.0, 0.0, 2.3669],
        [50.0, 2.4900, -0.0010, 50.0, -2.4900, 0.0009, 7.1792],
        [50.0, 2.4900, -0.0010, 50.0, -2.4900, 0.0010, 7.1792],
        [50.0, 2.4900, -0.0010, 50.0, -2.4900, 0.0011, 7.2195],
        [50.0, 2.4900, -0.0010, 50.0, -2.4900, 0.0012, 7.2195],
        [50.0, -0.0010, 2.4900, 50.0, 0.0009, -2.4900, 4.8045],
        [50.0, -0.0010, 2.4900, 50.0, 0.0010, -2.4900, 4.8045],
        [50.0, -0.0010, 2.4900, 50.0, 0.0011, -2.4900, 4.7461],
        [50.0, 2.5, 0.0, 50.0, 0.0, -2.5, 4.3065],
        [50.0, 2.5, 0.0, 73.0, 25.0, -18.0, 27.1492],
        [50.0, 2.5, 0.0, 61.0, -5.0, 29.0, 22.8977],
        [50.0, 2.5, 0.0, 56.0, -27.0, -3.0, 31.9030],
        [50.0, 2.5, 0.0, 58.0, 24.0, 15.0, 19.4535],
        [50.0, 2.5, 0.0, 50.0, 3.1736, 0.5854, 1.0000],
        [50.0, 2.5, 0.0, 50.0, 3.2972, 0.0, 1.0000],
        [50.0, 2.5, 0.0, 50.0, 1.8634, 0.5757, 1.0000],
        [50.0, 2.5, 0.0, 50.0, 3.2592, 0.3350, 1.0000],
        [
            60.2574, -34.0099, 36.2677, 60.4626, -34.1751, 39.4387, 1.2644,
        ],
        [
            63.0109, -31.0961, -5.8663, 62.8187, -29.7946, -4.0864, 1.2630,
        ],
        [61.2901, 3.7196, -5.3901, 61.4292, 2.2480, -4.9620, 1.8731],
        [35.0831, -44.1164, 3.7933, 35.0232, -40.0716, 1.5901, 1.8645],
        [
            22.7233, 20.0904, -46.6940, 23.0331, 14.9730, -42.5619, 2.0373,
        ],
        [36.4612, 47.8580, 18.3852, 36.2715, 50.5065, 21.2231, 1.4146],
        [90.8027, -2.0831, 1.4410, 91.1528, -1.6435, 0.0447, 1.4441],
        [90.9257, -0.5406, -0.9208, 88.6381, -0.8985, -0.7239, 1.5381],
        [6.7747, -0.2908, -2.4247, 5.8714, -0.0985, -2.2286, 0.6377],
        [2.0776, 0.0795, -1.1350, 0.9033, -0.0636, -0.5514, 0.9082],
    ];

    #[test]
    fn temperature_and_tint_round_trip_and_have_the_right_sign() {
        for kelvin in [2000.0, 2856.0, 4000.0, 5500.0, 6504.0, 9000.0, 14000.0] {
            for tint in [-80.0, -10.0, 0.0, 25.0, 100.0] {
                let (k, t) = xy_to_temperature_tint(temperature_tint_to_xy(kelvin, tint));
                assert!(
                    (k - kelvin).abs() < kelvin * 2e-4,
                    "{kelvin} K, tint {tint}: got {k} K"
                );
                assert!(
                    (t - tint).abs() < 0.05,
                    "{kelvin} K, tint {tint}: got tint {t}"
                );
            }
        }
        // Zero tint lies on the black body curve.
        let on_locus = xy_to_uv(temperature_tint_to_xy(5000.0, 0.0));
        let expected = planckian_uv(5000.0);
        assert!(
            (on_locus[0] - expected[0]).abs() < 1e-12 && (on_locus[1] - expected[1]).abs() < 1e-12
        );
        // Positive tint is greener light: a higher y at the same temperature.
        assert!(temperature_tint_to_xy(5000.0, 50.0)[1] > temperature_tint_to_xy(5000.0, 0.0)[1]);
        // Lower temperature is redder: a larger x.
        assert!(temperature_tint_to_xy(3000.0, 0.0)[0] > temperature_tint_to_xy(7000.0, 0.0)[0]);
        // Daylight (D65) sits slightly on the green side of the black body curve.
        let (k, t) = xy_to_temperature_tint(D65_XY);
        assert!((k - 6504.0).abs() < 15.0, "{k}");
        assert!(t > 0.0 && t < 15.0, "{t}");
        // uv conversion is its own inverse.
        let xy = uv_to_xy(xy_to_uv([0.4, 0.35]));
        assert!((xy[0] - 0.4).abs() < 1e-12 && (xy[1] - 0.35).abs() < 1e-12);
    }

    #[test]
    fn delta_e_2000_matches_sharma_test_data() {
        for (i, row) in SHARMA.iter().enumerate() {
            let a = [row[0], row[1], row[2]];
            let b = [row[3], row[4], row[5]];
            let got = delta_e_2000(a, b);
            assert!(
                (got - row[6]).abs() < 1e-4,
                "pair {}: got {got}, expected {}",
                i + 1,
                row[6]
            );
            let reversed = delta_e_2000(b, a);
            assert!((reversed - row[6]).abs() < 1e-4, "pair {} reversed", i + 1);
        }
    }

    #[test]
    fn delta_e_2000_of_identical_colors_is_zero() {
        assert_eq!(delta_e_2000([42.0, 10.0, -7.0], [42.0, 10.0, -7.0]), 0.0);
    }

    #[test]
    fn srgb_transfer_round_trips() {
        for i in 0..=255 {
            let v = i as f32 / 255.0;
            assert!((linear_to_srgb(srgb_to_linear(v)) - v).abs() < 1e-6);
        }
    }

    #[test]
    fn white_and_gray_are_neutral_in_lab_and_oklab() {
        let white = linear_srgb_to_lab([1.0, 1.0, 1.0]);
        assert!((white[0] - 100.0).abs() < 0.01, "{white:?}");
        assert!(white[1].abs() < 0.01 && white[2].abs() < 0.01, "{white:?}");

        // 18% gray has L* of about 49.5 and no chroma.
        let gray = linear_srgb_to_lab([0.18, 0.18, 0.18]);
        assert!((gray[0] - 49.5).abs() < 0.1, "{gray:?}");
        assert!(gray[1].abs() < 0.01 && gray[2].abs() < 0.01, "{gray:?}");

        let ok_white = linear_srgb_to_oklab([1.0, 1.0, 1.0]);
        assert!((ok_white[0] - 1.0).abs() < 1e-3, "{ok_white:?}");
        assert!(ok_white[1].abs() < 1e-3 && ok_white[2].abs() < 1e-3);
    }

    #[test]
    fn color_temperature_of_standard_illuminants() {
        // D65 has a correlated color temperature of about 6504 K, illuminant A of 2856 K.
        let d65 = correlated_color_temperature(D65_XY);
        assert!((d65 - 6504.0).abs() < 15.0, "{d65}");
        let a = correlated_color_temperature([0.447_57, 0.407_45]);
        assert!((a - 2856.0).abs() < 10.0, "{a}");
        let d50 = correlated_color_temperature(D50_XY);
        assert!((d50 - 5003.0).abs() < 15.0, "{d50}");
        // Chromaticities off the locus still get the nearest temperature; extremes are clamped.
        assert_eq!(correlated_color_temperature([0.2, 0.2]).round(), 15000.0);
    }

    #[test]
    fn bradford_maps_one_white_to_the_other_and_composes() {
        let d50 = xy_to_xyz(D50_XY);
        let d65 = xy_to_xyz(D65_XY);
        let a = xy_to_xyz([0.447_57, 0.407_45]);
        let adapted = matrix::mul_vec(&bradford(d50, d65), d50);
        for i in 0..3 {
            assert!((adapted[i] - d65[i]).abs() < 1e-12);
        }
        // A to D50 followed by D50 to D65 equals A to D65 directly.
        let two_steps = matrix::mul(&bradford(d50, d65), &bradford(a, d50));
        let direct = bradford(a, d65);
        for r in 0..3 {
            for c in 0..3 {
                assert!((two_steps[r][c] - direct[r][c]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn rec2020_white_is_d65_and_matches_srgb_white() {
        let white = matrix::mul_vec(&REC2020_TO_XYZ, [1.0, 1.0, 1.0]);
        let srgb_white = matrix::mul_vec(&SRGB_TO_XYZ, [1.0, 1.0, 1.0]);
        let xy = xyz_to_xy(white);
        assert!(
            (xy[0] - D65_XY[0]).abs() < 1e-4 && (xy[1] - D65_XY[1]).abs() < 1e-4,
            "{xy:?}"
        );
        // The sRGB matrix is the commonly published one, rounded for a D65 of (0.95047, 1,
        // 1.08883); the Rec.2020 matrix is exact for xy (0.3127, 0.3290), whose Z is 1.08906.
        for i in 0..3 {
            assert!(
                (white[i] - srgb_white[i]).abs() < 5e-4,
                "{white:?} vs {srgb_white:?}"
            );
        }
        // The Rec.2020 red primary is at xy (0.708, 0.292).
        let red = xyz_to_xy(matrix::mul_vec(&REC2020_TO_XYZ, [1.0, 0.0, 0.0]));
        assert!(
            (red[0] - 0.708).abs() < 1e-6 && (red[1] - 0.292).abs() < 1e-6,
            "{red:?}"
        );
    }

    #[test]
    fn srgb_red_has_known_lab_value() {
        // Widely published value for sRGB (255, 0, 0) under D65.
        let red = linear_srgb_to_lab([1.0, 0.0, 0.0]);
        assert!((red[0] - 53.24).abs() < 0.05, "{red:?}");
        assert!((red[1] - 80.09).abs() < 0.05, "{red:?}");
        assert!((red[2] - 67.20).abs() < 0.05, "{red:?}");
    }

    #[test]
    fn lab_round_trips_through_linear_srgb() {
        for rgb in [
            [0.2f32, 0.5, 0.8],
            [0.9, 0.1, 0.05],
            [0.01, 0.01, 0.01],
            [1.0, 1.0, 1.0],
        ] {
            let back = lab_to_linear_srgb(linear_srgb_to_lab(rgb));
            for c in 0..3 {
                assert!((back[c] - rgb[c]).abs() < 2e-4, "{rgb:?} -> {back:?}");
            }
        }
    }
}
