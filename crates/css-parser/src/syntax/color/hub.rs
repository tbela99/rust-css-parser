//! Port of `src/syntax/color/hub.ts`: the conversion of the color values between the color spaces. xyz-d65 is the hub:
//! it does not lose information (the values are not clamped, the out of gamut and the hdr values are kept).
//!
//! every color space has an anchor: a linear color space whose values are converted to xyz-d65 with a matrix
//! (`srgb-linear` for `srgb`, `hsl`, `hwb` and `device-cmyk`, `xyz-d50` for `lab` and `lch`, the lms of oklab for
//! `oklab` and `oklch`). a color space is converted to its anchor and from its anchor with one function (`lch` to
//! `xyz-d50` computes lab and xyz in the same function). the conversion between two anchors is one matrix, precomputed
//! from their matrices (`display-p3-linear` to `srgb-linear` is `XYZ_TO_LINEAR_SRGB × LINEAR_P3_TO_XYZ`): a conversion
//! is one function, one matrix and one function.
//!
//! the color spaces of a family are converted without their anchor: `hsl` to `hwb` goes through `srgb`, `lch` to `lab`
//! does not go through `xyz-d50`
use std::sync::OnceLock;

use super::cmyk::srgb2cmykvalues;
use super::hsl::srgb2hslvalues;
use super::hwb::srgb2hwb;
use super::ictp::{ictcp_to_lms, lms_to_ictcp};
use super::jzazbz::{jzazbz_to_lms, lms_to_jzazbz, JZ_PARAMS, LMS_TO_XYZ_JZ, XYZ_TO_LMS_JZ};
use super::rec2100::{hlg_to_linear, linear_to_hlg, linear_to_pq, pq_to_linear, REC2100_TO_XYZ_D65, XYZ_D65_TO_REC2100};
use super::srgb::{hslvalues2srgbvalues, hwb2srgb};
use super::utils::pq::HDR_REFERENCE_WHITE;
use crate::ast::types::ColorType;
use crate::syntax::constants::D50;

// the chroma below which the hue is powerless: css color 4 (lch, oklch) and css color hdr 1 (jzczhz)
const LCH_POWERLESS_CHROMA: f64 = 0.0015;
const OKLCH_POWERLESS_CHROMA: f64 = 0.000004;
const JZCZHZ_POWERLESS_CHROMA: f64 = 0.0000026;

type Matrix = [[f64; 3]; 3];
type Convert = fn(&[f64]) -> Vec<f64>;

/// a color space: the channels without the alpha
struct ColorSpace {
    /// the index of the anchor of the color space in the precomputed matrices
    anchor: usize,
    /// the values of the anchor, from the values of the color space
    to_anchor: Convert,
    /// the values of the color space, from the values of its anchor
    from_anchor: Convert,
    /// the color spaces of a family are converted through the color space of the family (`srgb` for `hsl` and `hwb`),
    /// not through their anchor
    family: Option<Family>,
}

/// a family of color spaces, see [`ColorSpace::family`]
struct Family {
    /// the name of the color space of the family
    name: &'static str,
    /// the values of the color space of the family
    to_family: Convert,
    /// the values of the color space, from the values of the color space of the family
    from_family: Convert,
}

// the matrices of the anchors: their values to xyz-d65 and xyz-d65 to their values
// https://www.w3.org/TR/css-color-4/#color-conversion-code

const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

const LINEAR_SRGB_TO_XYZ: Matrix = [
    [0.4123907992659595, 0.35758433938387796, 0.1804807884018343],
    [0.21263900587151036, 0.7151686787677559, 0.07219231536073371],
    [0.01933081871559185, 0.11919477979462599, 0.9505321522496606],
];

const XYZ_TO_LINEAR_SRGB: Matrix = [
    [12831.0 / 3959.0, -329.0 / 214.0, -1974.0 / 3959.0],
    [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
    [705.0 / 12673.0, -2585.0 / 12673.0, 705.0 / 667.0],
];

const LINEAR_P3_TO_XYZ: Matrix = [
    [608311.0 / 1250200.0, 189793.0 / 714400.0, 198249.0 / 1000160.0],
    [35783.0 / 156275.0, 247089.0 / 357200.0, 198249.0 / 2500400.0],
    [0.0, 32229.0 / 714400.0, 5220557.0 / 5000800.0],
];

const XYZ_TO_LINEAR_P3: Matrix = [
    [446124.0 / 178915.0, -333277.0 / 357830.0, -72051.0 / 178915.0],
    [-14852.0 / 17905.0, 63121.0 / 35810.0, 423.0 / 17905.0],
    [11844.0 / 330415.0, -50337.0 / 660830.0, 316169.0 / 330415.0],
];

const LINEAR_A98_TO_XYZ: Matrix = [
    [573536.0 / 994567.0, 263643.0 / 1420810.0, 187206.0 / 994567.0],
    [591459.0 / 1989134.0, 6239551.0 / 9945670.0, 374412.0 / 4972835.0],
    [53769.0 / 1989134.0, 351524.0 / 4972835.0, 4929758.0 / 4972835.0],
];

const XYZ_TO_LINEAR_A98: Matrix = [
    [1829569.0 / 896150.0, -506331.0 / 896150.0, -308931.0 / 896150.0],
    [-851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0],
    [16779.0 / 1248040.0, -147721.0 / 1248040.0, 1266979.0 / 1248040.0],
];

// bradford chromatic adaptation (css color 4). the two matrices are the inverse of each other
const D50_TO_D65: Matrix = [
    [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
    [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
    [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
];

const D65_TO_D50: Matrix = [
    [1.0479297925449969, 0.022946870601609652, -0.05019226628920524],
    [0.02962780877005599, 0.9904344267538799, -0.017073799063418826],
    [-0.009243040646204504, 0.015055191490298152, 0.7518742814281371],
];

// prophoto-rgb is relative to d50
const LINEAR_PROPHOTO_TO_XYZ_D50: Matrix = [
    [0.7977666449006423, 0.1351812974005331, 0.0313477341283922],
    [0.2880748288194013, 0.7118352342418731, 0.0000899369387256],
    [0.0, 0.0, 0.8251046025104602],
];

const XYZ_D50_TO_LINEAR_PROPHOTO: Matrix = [
    [1.3457868816471585, -0.2555720873797946, -0.0511018649755453],
    [-0.5446307051249019, 1.5082477428451466, 0.0205274474364214],
    [0.0, 0.0, 1.2119675456389452],
];

// oklab: xyz-d65 to lms and lms to xyz-d65 (the anchor), lms (cube root) to oklab and oklab to lms (cube root)
const OKLAB_LMS_TO_XYZ: Matrix = [
    [1.2268798758459243, -0.5578149944602171, 0.2813910456659647],
    [-0.0405757452148008, 1.112286803280317, -0.0717110580655164],
    [-0.0763729366746601, -0.4214933324022432, 1.5869240198367816],
];

const XYZ_TO_OKLAB_LMS: Matrix = [
    [0.819022437996703, 0.3619062600528904, -0.1288737815209879],
    [0.0329836539323885, 0.9292868615863434, 0.0361446663506424],
    [0.0481771893596242, 0.2642395317527308, 0.6335478284694309],
];

const OKLAB_TO_OKLAB_LMS: Matrix = [
    [1.0, 0.3963377773761749, 0.2158037573099136],
    [1.0, -0.1055613458156586, -0.0638541728258133],
    [1.0, -0.0894841775298119, -1.2914855480194092],
];

const OKLAB_LMS_TO_OKLAB: Matrix = [
    [0.210454268309314, 0.7936177747023054, -0.0040720430116193],
    [1.9779985324311684, -2.4285922420485799, 0.450593709617411],
    [0.0259040424655478, 0.7827717124575296, -0.8086757549230774],
];

// jzazbz: the blue pre-compensation of xyz (linear) and its inverse
const JZ_PRECOMPENSATION: Matrix = [
    [JZ_PARAMS.b, 0.0, 1.0 - JZ_PARAMS.b],
    [1.0 - JZ_PARAMS.g, JZ_PARAMS.g, 0.0],
    [0.0, 0.0, 1.0],
];

const JZ_PRECOMPENSATION_INVERSE: Matrix = [
    [1.0 / JZ_PARAMS.b, 0.0, (JZ_PARAMS.b - 1.0) / JZ_PARAMS.b],
    [
        (JZ_PARAMS.g - 1.0) / (JZ_PARAMS.g * JZ_PARAMS.b),
        1.0 / JZ_PARAMS.g,
        ((JZ_PARAMS.g - 1.0) * (JZ_PARAMS.b - 1.0)) / (JZ_PARAMS.g * JZ_PARAMS.b),
    ],
    [0.0, 0.0, 1.0],
];

// cie lab constants
const LAB_K: f64 = 24389.0 / 27.0; // 29^3/3^3
const LAB_E: f64 = 216.0 / 24389.0; // 6^3/29^3

// rec2020 transfer function (itu-r bt.2020)
const REC2020_ALPHA: f64 = 1.09929682680944;
const REC2020_BETA: f64 = 0.018053968510807;

// the polar color spaces: degrees to radians
const RADIANS: f64 = std::f64::consts::PI / 180.0;

/// the product of two 3×3 matrices
fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut m = [[0.0; 3]; 3];

    for (i, row) in a.iter().enumerate() {
        for j in 0..3 {
            m[i][j] = row[0] * b[0][j] + row[1] * b[1][j] + row[2] * b[2][j];
        }
    }

    m
}

/// a matrix multiplied by a number
fn scale(matrix: &Matrix, factor: f64) -> Matrix {
    matrix.map(|row| row.map(|value| value * factor))
}

/// the value of a vector by a matrix
fn transform(m: &Matrix, v: &[f64]) -> Vec<f64> {
    vec![
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// `Math.sign(value) || 1`
fn sign_or_one(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        1.0
    }
}

/// `Math.sign(value)`: 0 for 0
fn sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        value
    }
}

// the transfer functions of the rgb color spaces: they keep the sign of the values (the values out of the gamut)

fn srgb_to_linear(value: f64) -> f64 {
    let abs = value.abs();

    if abs <= 0.04045 {
        value / 12.92
    } else {
        sign_or_one(value) * ((abs + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f64) -> f64 {
    let abs = value.abs();

    if abs > 0.0031308 {
        sign_or_one(value) * (1.055 * abs.powf(1.0 / 2.4) - 0.055)
    } else {
        12.92 * value
    }
}

fn a98_to_linear(value: f64) -> f64 {
    (if value < 0.0 { -1.0 } else { 1.0 }) * value.abs().powf(563.0 / 256.0)
}

fn linear_to_a98(value: f64) -> f64 {
    (if value < 0.0 { -1.0 } else { 1.0 }) * value.abs().powf(256.0 / 563.0)
}

fn prophoto_to_linear(value: f64) -> f64 {
    let abs = value.abs();

    if abs >= 16.0 / 512.0 {
        sign(value) * abs.powf(1.8)
    } else {
        value / 16.0
    }
}

fn linear_to_prophoto(value: f64) -> f64 {
    let abs = value.abs();

    if abs >= 1.0 / 512.0 {
        sign(value) * abs.powf(1.0 / 1.8)
    } else {
        16.0 * value
    }
}

fn rec2020_to_linear(value: f64) -> f64 {
    let abs = value.abs();

    if abs < REC2020_BETA * 4.5 {
        value / 4.5
    } else {
        (if value < 0.0 { -1.0 } else { 1.0 }) * ((abs + REC2020_ALPHA - 1.0) / REC2020_ALPHA).powf(1.0 / 0.45)
    }
}

fn linear_to_rec2020(value: f64) -> f64 {
    let abs = value.abs();

    if abs > REC2020_BETA {
        (if value < 0.0 { -1.0 } else { 1.0 }) * (REC2020_ALPHA * abs.powf(0.45) - (REC2020_ALPHA - 1.0))
    } else {
        4.5 * value
    }
}

/// a transfer function applied to the three channels
fn channels(transfer: fn(f64) -> f64, values: &[f64]) -> Vec<f64> {
    vec![transfer(values[0]), transfer(values[1]), transfer(values[2])]
}

/// the hue of a polar color space, in degrees. the hue is powerless (0) when the chroma is not above the threshold of
/// the color space: the floating point errors of the matrices give the grays a chroma (about 1e-16) and a random hue,
/// and `atan2(0, -0)` is 180
fn hue(a: f64, b: f64, chroma: f64, powerless: f64) -> f64 {
    if chroma <= powerless {
        return 0.0;
    }

    let h = (b.atan2(a) * 180.0) / std::f64::consts::PI;

    if h < 0.0 {
        h + 360.0
    } else {
        h
    }
}

// the fused conversions of the color spaces to their anchor and from their anchor

/// lab, or lch (polar), to xyz-d50
fn lab_to_xyz_d50(values: &[f64], polar: bool) -> Vec<f64> {
    let l = values[0];
    let a = if polar { values[1] * (values[2] * RADIANS).cos() } else { values[1] };
    let b = if polar { values[1] * (values[2] * RADIANS).sin() } else { values[2] };
    let f1 = (l + 16.0) / 116.0;
    let f0 = a / 500.0 + f1;
    let f2 = f1 - b / 200.0;

    vec![
        (if f0.powi(3) > LAB_E { f0.powi(3) } else { (116.0 * f0 - 16.0) / LAB_K }) * D50[0],
        (if l > LAB_K * LAB_E { f1.powi(3) } else { l / LAB_K }) * D50[1],
        (if f2.powi(3) > LAB_E { f2.powi(3) } else { (116.0 * f2 - 16.0) / LAB_K }) * D50[2],
    ]
}

/// xyz-d50 to lab, or lch (polar)
fn xyz_d50_to_lab(values: &[f64], polar: bool) -> Vec<f64> {
    let x = values[0] / D50[0];
    let y = values[1] / D50[1];
    let z = values[2] / D50[2];
    let f0 = if x > LAB_E { x.cbrt() } else { (LAB_K * x + 16.0) / 116.0 };
    let f1 = if y > LAB_E { y.cbrt() } else { (LAB_K * y + 16.0) / 116.0 };
    let f2 = if z > LAB_E { z.cbrt() } else { (LAB_K * z + 16.0) / 116.0 };
    let a = 500.0 * (f0 - f1);
    let b = 200.0 * (f1 - f2);

    if !polar {
        return vec![116.0 * f1 - 16.0, a, b];
    }

    let chroma = (a * a + b * b).sqrt();

    vec![116.0 * f1 - 16.0, chroma, hue(a, b, chroma, LCH_POWERLESS_CHROMA)]
}

/// oklab, or oklch (polar), to the lms of oklab
fn oklab_to_lms(values: &[f64], polar: bool) -> Vec<f64> {
    let m = &OKLAB_TO_OKLAB_LMS;
    let l = values[0];
    let a = if polar { values[1] * (values[2] * RADIANS).cos() } else { values[1] };
    let b = if polar { values[1] * (values[2] * RADIANS).sin() } else { values[2] };

    vec![
        (m[0][0] * l + m[0][1] * a + m[0][2] * b).powi(3),
        (m[1][0] * l + m[1][1] * a + m[1][2] * b).powi(3),
        (m[2][0] * l + m[2][1] * a + m[2][2] * b).powi(3),
    ]
}

/// the lms of oklab to oklab, or oklch (polar)
fn lms_to_oklab(values: &[f64], polar: bool) -> Vec<f64> {
    let m = &OKLAB_LMS_TO_OKLAB;
    let l = values[0].cbrt();
    let mm = values[1].cbrt();
    let s = values[2].cbrt();
    let a = m[1][0] * l + m[1][1] * mm + m[1][2] * s;
    let b = m[2][0] * l + m[2][1] * mm + m[2][2] * s;
    let lightness = m[0][0] * l + m[0][1] * mm + m[0][2] * s;

    if !polar {
        return vec![lightness, a, b];
    }

    let chroma = (a * a + b * b).sqrt();

    vec![lightness, chroma, hue(a, b, chroma, OKLCH_POWERLESS_CHROMA)]
}

/// jzczhz to the lms of jzazbz
fn jzczhz_to_lms(values: &[f64]) -> Vec<f64> {
    jzazbz_to_lms([values[0], values[1] * (values[2] * RADIANS).cos(), values[1] * (values[2] * RADIANS).sin()]).to_vec()
}

/// the lms of jzazbz to jzczhz
fn lms_to_jzczhz(values: &[f64]) -> Vec<f64> {
    let [jz, az, bz] = lms_to_jzazbz([values[0], values[1], values[2]]);
    let cz = (az * az + bz * bz).sqrt();

    vec![jz, cz, hue(az, bz, cz, JZCZHZ_POWERLESS_CHROMA)]
}

/// device-cmyk to srgb
fn cmyk_to_srgb(values: &[f64]) -> Vec<f64> {
    let k = values[3];
    let mul = 1.0 - k;

    vec![
        1.0 - (values[0] * mul + k).min(1.0),
        1.0 - (values[1] * mul + k).min(1.0),
        1.0 - (values[2] * mul + k).min(1.0),
    ]
}

// the families and the conversions of the color spaces (fn pointers: the closures of the typescript module)

fn same(values: &[f64]) -> Vec<f64> {
    values.to_vec()
}

fn to_polar(values: &[f64], powerless: f64) -> Vec<f64> {
    let chroma = (values[1].powi(2) + values[2].powi(2)).sqrt();

    vec![values[0], chroma, hue(values[1], values[2], chroma, powerless)]
}

fn from_polar(values: &[f64]) -> Vec<f64> {
    vec![values[0], values[1] * (values[2] * RADIANS).cos(), values[1] * (values[2] * RADIANS).sin()]
}

fn hsl_to_srgb(values: &[f64]) -> Vec<f64> {
    hslvalues2srgbvalues(values[0], values[1], values[2], None)
}

fn srgb_to_hsl(values: &[f64]) -> Vec<f64> {
    srgb2hslvalues(values[0], values[1], values[2], None)
}

fn hwb_to_srgb(values: &[f64]) -> Vec<f64> {
    hwb2srgb(values[0], values[1], values[2], None)[..3].to_vec()
}

fn srgb_to_hwb(values: &[f64]) -> Vec<f64> {
    srgb2hwb(values[0], values[1], values[2], None)
}

fn srgb_to_cmyk(values: &[f64]) -> Vec<f64> {
    srgb2cmykvalues(values[0], values[1], values[2], None)
}

fn decode_srgb(values: &[f64]) -> Vec<f64> {
    channels(srgb_to_linear, values)
}

fn encode_srgb(values: &[f64]) -> Vec<f64> {
    channels(linear_to_srgb, values)
}

fn hsl_to_anchor(values: &[f64]) -> Vec<f64> {
    decode_srgb(&hsl_to_srgb(values))
}

fn hsl_from_anchor(values: &[f64]) -> Vec<f64> {
    srgb_to_hsl(&encode_srgb(values))
}

fn hwb_to_anchor(values: &[f64]) -> Vec<f64> {
    decode_srgb(&hwb_to_srgb(values))
}

fn hwb_from_anchor(values: &[f64]) -> Vec<f64> {
    srgb_to_hwb(&encode_srgb(values))
}

fn cmyk_to_anchor(values: &[f64]) -> Vec<f64> {
    decode_srgb(&cmyk_to_srgb(values))
}

fn cmyk_from_anchor(values: &[f64]) -> Vec<f64> {
    srgb_to_cmyk(&encode_srgb(values))
}

fn a98_decode(values: &[f64]) -> Vec<f64> {
    channels(a98_to_linear, values)
}

fn a98_encode(values: &[f64]) -> Vec<f64> {
    channels(linear_to_a98, values)
}

fn prophoto_decode(values: &[f64]) -> Vec<f64> {
    channels(prophoto_to_linear, values)
}

fn prophoto_encode(values: &[f64]) -> Vec<f64> {
    channels(linear_to_prophoto, values)
}

fn rec2020_decode(values: &[f64]) -> Vec<f64> {
    channels(rec2020_to_linear, values)
}

fn rec2020_encode(values: &[f64]) -> Vec<f64> {
    channels(linear_to_rec2020, values)
}

fn pq_decode_channels(values: &[f64]) -> Vec<f64> {
    channels(pq_to_linear, values)
}

fn pq_encode_channels(values: &[f64]) -> Vec<f64> {
    channels(linear_to_pq, values)
}

fn hlg_decode_channels(values: &[f64]) -> Vec<f64> {
    channels(hlg_to_linear, values)
}

fn hlg_encode_channels(values: &[f64]) -> Vec<f64> {
    channels(linear_to_hlg, values)
}

fn lab_to_anchor(values: &[f64]) -> Vec<f64> {
    lab_to_xyz_d50(values, false)
}

fn lab_from_anchor(values: &[f64]) -> Vec<f64> {
    xyz_d50_to_lab(values, false)
}

fn lch_to_anchor(values: &[f64]) -> Vec<f64> {
    lab_to_xyz_d50(values, true)
}

fn lch_from_anchor(values: &[f64]) -> Vec<f64> {
    xyz_d50_to_lab(values, true)
}

fn lch_from_family(values: &[f64]) -> Vec<f64> {
    to_polar(values, LCH_POWERLESS_CHROMA)
}

fn oklab_to_anchor(values: &[f64]) -> Vec<f64> {
    oklab_to_lms(values, false)
}

fn oklab_from_anchor(values: &[f64]) -> Vec<f64> {
    lms_to_oklab(values, false)
}

fn oklch_to_anchor(values: &[f64]) -> Vec<f64> {
    oklab_to_lms(values, true)
}

fn oklch_from_anchor(values: &[f64]) -> Vec<f64> {
    lms_to_oklab(values, true)
}

fn oklch_from_family(values: &[f64]) -> Vec<f64> {
    to_polar(values, OKLCH_POWERLESS_CHROMA)
}

fn jzazbz_to_anchor(values: &[f64]) -> Vec<f64> {
    jzazbz_to_lms([values[0], values[1], values[2]]).to_vec()
}

fn jzazbz_from_anchor(values: &[f64]) -> Vec<f64> {
    lms_to_jzazbz([values[0], values[1], values[2]]).to_vec()
}

fn jzczhz_from_family(values: &[f64]) -> Vec<f64> {
    to_polar(values, JZCZHZ_POWERLESS_CHROMA)
}

fn ictcp_to_anchor(values: &[f64]) -> Vec<f64> {
    ictcp_to_lms([values[0], values[1], values[2]]).to_vec()
}

fn ictcp_from_anchor(values: &[f64]) -> Vec<f64> {
    lms_to_ictcp([values[0], values[1], values[2]]).to_vec()
}

fn srgb_family(to_srgb: Convert, from_srgb: Convert) -> Option<Family> {
    Some(Family { name: "srgb", to_family: to_srgb, from_family: from_srgb })
}

// the anchors, by index
const XYZ_D65: usize = 0;
const XYZ_D50: usize = 1;
const SRGB_LINEAR: usize = 2;
const DISPLAY_P3_LINEAR: usize = 3;
const A98_LINEAR: usize = 4;
const PROPHOTO_LINEAR: usize = 5;
const REC2100_LINEAR: usize = 6;
const OKLAB_LMS: usize = 7;
const JZAZBZ_LMS: usize = 8;
const ICTCP_LMS: usize = 9;
const ANCHORS: usize = 10;

struct Hub {
    /// the conversion matrix between two anchors (`from × anchors + to`), `None` for the identity
    anchor_conversions: Vec<Option<Matrix>>,
}

/// the absolute xyz-d65 (cd/m²) to the lms of ictcp (ITU-R BT.2100, with the crosstalk matrix), see `ictp.rs`
const XYZ_TO_LMS_ICTCP: [[f64; 3]; 3] = [
    [0.359283259012122, 0.697605114777950, -0.035891593232029],
    [-0.192080846370499, 1.100476797037432, 0.075374865851912],
    [0.007079784460748, 0.074839666218637, 0.843326545389877],
];

/// the inverse of [`XYZ_TO_LMS_ICTCP`]
const LMS_TO_XYZ_ICTCP: [[f64; 3]; 3] = [
    [2.070152218389422, -1.3263473389671558, 0.20665104762940548],
    [0.3647385209748065, 0.6805660249472277, -0.04530454592203482],
    [-0.049747207535812826, -0.049260966696613666, 1.1880659249923036],
];

/// the matrices of the anchors: their values to xyz-d65 and xyz-d65 to their values, by anchor index
fn anchor_matrices() -> [(Matrix, Matrix); ANCHORS] {
    [
        (IDENTITY, IDENTITY),
        (D50_TO_D65, D65_TO_D50),
        (LINEAR_SRGB_TO_XYZ, XYZ_TO_LINEAR_SRGB),
        (LINEAR_P3_TO_XYZ, XYZ_TO_LINEAR_P3),
        (LINEAR_A98_TO_XYZ, XYZ_TO_LINEAR_A98),
        (multiply(&D50_TO_D65, &LINEAR_PROPHOTO_TO_XYZ_D50), multiply(&XYZ_D50_TO_LINEAR_PROPHOTO, &D65_TO_D50)),
        // rec2020 and rec2100 share their primaries: `1` is the sdr white of rec2020 and the hdr reference white of
        // rec2100
        (REC2100_TO_XYZ_D65, XYZ_D65_TO_REC2100),
        // the lms (cone response) color spaces of oklab, jzazbz and ictcp are linear. the lms of jzazbz and ictcp are
        // absolute (cd/m², the hdr reference white is 203): the blue pre-compensation of jzazbz is part of its matrix
        (OKLAB_LMS_TO_XYZ, XYZ_TO_OKLAB_LMS),
        (
            scale(&multiply(&JZ_PRECOMPENSATION_INVERSE, &LMS_TO_XYZ_JZ), 1.0 / HDR_REFERENCE_WHITE),
            scale(&multiply(&XYZ_TO_LMS_JZ, &JZ_PRECOMPENSATION), HDR_REFERENCE_WHITE),
        ),
        (scale(&LMS_TO_XYZ_ICTCP, 1.0 / HDR_REFERENCE_WHITE), scale(&XYZ_TO_LMS_ICTCP, HDR_REFERENCE_WHITE)),
    ]
}

fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();

    HUB.get_or_init(|| {
        let matrices = anchor_matrices();
        let mut anchor_conversions = Vec::with_capacity(ANCHORS * ANCHORS);

        // the conversion matrices between the anchors
        for from in 0..ANCHORS {
            for to in 0..ANCHORS {
                anchor_conversions.push(if from == to {
                    None
                } else if from == XYZ_D65 {
                    Some(matrices[to].1)
                } else if to == XYZ_D65 {
                    Some(matrices[from].0)
                } else {
                    Some(multiply(&matrices[to].1, &matrices[from].0))
                });
            }
        }

        Hub { anchor_conversions }
    })
}

/// a linear color space: its values are converted to xyz-d65 with a matrix
fn anchor(index: usize) -> ColorSpace {
    ColorSpace { anchor: index, to_anchor: same, from_anchor: same, family: None }
}

fn space(anchor: usize, to_anchor: Convert, from_anchor: Convert, family: Option<Family>) -> ColorSpace {
    ColorSpace { anchor, to_anchor, from_anchor, family }
}

/// the color space of a color type
fn color_space(type_: u8) -> Option<ColorSpace> {
    use ColorType as C;

    Some(match type_ {
        C::RGB | C::HEX | C::LIT | C::SRGB => space(SRGB_LINEAR, decode_srgb, encode_srgb, srgb_family(same, same)),
        C::SRGB_LINEAR => anchor(SRGB_LINEAR),
        C::DISPLAY_P3 => space(DISPLAY_P3_LINEAR, decode_srgb, encode_srgb, None),
        C::DISPLAY_P3_LINEAR => anchor(DISPLAY_P3_LINEAR),
        C::A98_RGB => space(A98_LINEAR, a98_decode, a98_encode, None),
        C::PROPHOTO_RGB => space(PROPHOTO_LINEAR, prophoto_decode, prophoto_encode, None),
        C::REC2020 => space(REC2100_LINEAR, rec2020_decode, rec2020_encode, None),
        C::XYZ_D65 => anchor(XYZ_D65),
        C::XYZ_D50 => anchor(XYZ_D50),
        C::HSL => space(SRGB_LINEAR, hsl_to_anchor, hsl_from_anchor, srgb_family(hsl_to_srgb, srgb_to_hsl)),
        C::HWB => space(SRGB_LINEAR, hwb_to_anchor, hwb_from_anchor, srgb_family(hwb_to_srgb, srgb_to_hwb)),
        C::DEVICE_CMYK => space(SRGB_LINEAR, cmyk_to_anchor, cmyk_from_anchor, srgb_family(cmyk_to_srgb, srgb_to_cmyk)),
        C::LAB => space(XYZ_D50, lab_to_anchor, lab_from_anchor, Some(Family { name: "lab", to_family: same, from_family: same })),
        C::LCH => space(
            XYZ_D50,
            lch_to_anchor,
            lch_from_anchor,
            Some(Family { name: "lab", to_family: from_polar, from_family: lch_from_family }),
        ),
        C::OKLAB => space(
            OKLAB_LMS,
            oklab_to_anchor,
            oklab_from_anchor,
            Some(Family { name: "oklab", to_family: same, from_family: same }),
        ),
        C::OKLCH => space(
            OKLAB_LMS,
            oklch_to_anchor,
            oklch_from_anchor,
            Some(Family { name: "oklab", to_family: from_polar, from_family: oklch_from_family }),
        ),
        // the hdr color spaces (css-color-hdr-1)
        C::REC2100_PQ => space(REC2100_LINEAR, pq_decode_channels, pq_encode_channels, None),
        C::REC2100_HLG => space(REC2100_LINEAR, hlg_decode_channels, hlg_encode_channels, None),
        C::REC2100_LINEAR => anchor(REC2100_LINEAR),
        C::JZAZBZ => space(
            JZAZBZ_LMS,
            jzazbz_to_anchor,
            jzazbz_from_anchor,
            Some(Family { name: "jzazbz", to_family: same, from_family: same }),
        ),
        C::JZCZHZ => space(
            JZAZBZ_LMS,
            jzczhz_to_lms,
            lms_to_jzczhz,
            Some(Family { name: "jzazbz", to_family: from_polar, from_family: jzczhz_from_family }),
        ),
        C::ICTCP => space(ICTCP_LMS, ictcp_to_anchor, ictcp_from_anchor, None),
        _ => return None,
    })
}

/// the color types that share a color space: the conversion between them returns a copy of the values
fn same_space(a: u8, b: u8) -> bool {
    use ColorType as C;

    let srgb = |t: u8| matches!(t, C::RGB | C::HEX | C::LIT | C::SRGB);

    a == b || (srgb(a) && srgb(b))
}

/// true if the values of a color type can be converted, see [`convert_values`]
pub fn is_convertible_color_type(type_: u8) -> bool {
    color_space(type_).is_some()
}

/// convert the channels of a color from a color space to another one, through xyz-d65 (see the top of the file).
/// the values are not clamped nor rounded. the alpha is not converted: it is not part of the channels
///
/// - the rgb color spaces: the channels are 0 to 1 (`rgb()`, the hex and the named colors are srgb)
/// - hsl and hwb: the hue in degrees, the other channels 0 to 100
/// - device-cmyk: 4 channels, 0 to 1
/// - lab, lch, oklab, oklch, jzazbz, jzczhz, ictcp: their values (the hue in degrees)
///
/// returns `None` if a color type cannot be converted
pub fn convert_values(from: u8, to: u8, values: &[f64]) -> Option<Vec<f64>> {
    let source = color_space(from)?;
    let target = color_space(to)?;

    if same_space(from, to) {
        return Some(values.to_vec());
    }

    // the color spaces of a family: `hsl` to `hwb` goes through `srgb`
    if let (Some(source_family), Some(target_family)) = (&source.family, &target.family) {
        if source_family.name == target_family.name {
            return Some((target_family.from_family)(&(source_family.to_family)(values)));
        }
    }

    // the anchor of the source, one matrix to the anchor of the target, the target
    let linear = (source.to_anchor)(values);

    Some((target.from_anchor)(&match &hub().anchor_conversions[source.anchor * ANCHORS + target.anchor] {
        None => linear,
        Some(matrix) => transform(matrix, &linear),
    }))
}
