//! Port of `src/syntax/color/rec2100.ts`
use super::utils::pq::{pq_decode, pq_encode, HDR_REFERENCE_WHITE, PQ_EXPONENT};

/// linear rec2100 (the rec2020 primaries) to xyz-d65. `1` is the hdr reference white (203 cd/m²)
pub const REC2100_TO_XYZ_D65: [[f64; 3]; 3] = [
    [0.6369580483012911, 0.1446169035862084, 0.1688809751641721],
    [0.262700212011267, 0.677998071518871, 0.059301716469862],
    [0.0, 0.0280726930490874, 1.0609850577107909],
];

/// xyz-d65 to linear rec2100, the inverse of [`REC2100_TO_XYZ_D65`]
pub const XYZ_D65_TO_REC2100: [[f64; 3]; 3] = [
    [1.7166511879712674, -0.3556707837763923, -0.2533662813736597],
    [-0.6666843518324892, 1.6164812366349395, 0.0157685458139111],
    [0.0176398574453108, -0.0427706132578085, 0.9421031212354738],
];

// the hlg constants (itu-r bt.2100)
const HLG_A: f64 = 0.17883277;
const HLG_B: f64 = 0.28466892; // 1 - 4a
const HLG_C: f64 = 0.55991073; // 0.5 - a * ln(4a)
// anchors 0.75 hlg (diffuse white) to 1.0 linear
const HLG_SCALE: f64 = 3.7743;

/// a rec2100-pq channel to linear light: `1` is the hdr reference white, the sign is kept
pub fn pq_to_linear(value: f64) -> f64 {
    pq_decode(value, 10000.0, PQ_EXPONENT) / HDR_REFERENCE_WHITE
}

/// a linear light channel (`1` is the hdr reference white) to rec2100-pq, the sign is kept
pub fn linear_to_pq(value: f64) -> f64 {
    pq_encode(value * HDR_REFERENCE_WHITE, 10000.0, PQ_EXPONENT)
}

/// a rec2100-hlg channel to linear light: `1` is the hdr reference white, the sign is kept
pub fn hlg_to_linear(value: f64) -> f64 {
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    let v = value.abs();

    sign * (if v <= 0.5 { (v * v) / 3.0 } else { (((v - HLG_C) / HLG_A).exp() + HLG_B) / 12.0 }) * HLG_SCALE
}

/// a linear light channel (`1` is the hdr reference white) to rec2100-hlg, the sign is kept
pub fn linear_to_hlg(value: f64) -> f64 {
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    let v = value.abs() / HLG_SCALE;

    sign * (if v <= 1.0 / 12.0 { (3.0 * v).sqrt() } else { HLG_A * (12.0 * v - HLG_B).ln() + HLG_C })
}
