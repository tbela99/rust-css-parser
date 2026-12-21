//! Port of `src/syntax/color/jzazbz.ts`
use super::utils::pq::{multiply_matrix, pq_decode, pq_encode, JZAZBZ_PQ_EXPONENT};

/// the constants of the jzazbz color space
pub struct JzParams {
    /// the b constant
    pub b: f64,
    /// the g constant
    pub g: f64,
    /// the d constant
    pub d: f64,
    /// the d0 constant
    pub d0: f64,
}

/// the constants of the jzazbz color space
pub const JZ_PARAMS: JzParams = JzParams { b: 1.15, g: 0.66, d: -0.56, d0: 1.6295499532821566e-11 };

/// xyz-d65 to the lms cone responses of jzazbz
pub const XYZ_TO_LMS_JZ: [[f64; 3]; 3] = [
    [0.41478972, 0.579999, 0.0146480],
    [-0.2015100, 1.120649, 0.0531008],
    [-0.0166008, 0.264800, 0.6684799],
];

/// the lms cone responses of jzazbz to xyz-d65
pub const LMS_TO_XYZ_JZ: [[f64; 3]; 3] = [
    [1.9242264357876067, -1.0047923125953657, 0.0376514040306180],
    [0.3503167620949991, 0.7264811939316552, -0.0653844229480850],
    [-0.0909828109828475, -0.3127282905230739, 1.5227665613052603],
];

const LMS_PQ_TO_IZAZBZ: [[f64; 3]; 3] = [
    [0.500000, 0.500000, 0.000000],
    [3.524000, -4.066708, 0.542708],
    [0.199076, 1.096799, -1.295875],
];

const IZAZBZ_TO_LMS_PQ: [[f64; 3]; 3] = [
    [1.0, 0.1386050432715393, 0.0580473161561189],
    [1.0, -0.1386050432715393, -0.0580473161561189],
    [1.0, -0.0960192420263189, -0.8118918960560390],
];

/// absolute lms (cd/m²) -> jzazbz
pub fn lms_to_jzazbz(lms: [f64; 3]) -> [f64; 3] {
    let lms_pq = lms.map(|v| pq_encode(v, 10000.0, JZAZBZ_PQ_EXPONENT));
    let [iz, az, bz] = multiply_matrix(&LMS_PQ_TO_IZAZBZ, lms_pq);
    let jz = ((1.0 + JZ_PARAMS.d) * iz) / (1.0 + JZ_PARAMS.d * iz) - JZ_PARAMS.d0;

    [jz, az, bz]
}

/// jzazbz -> absolute lms (cd/m²)
pub fn jzazbz_to_lms(values: [f64; 3]) -> [f64; 3] {
    let [jz, az, bz] = values;
    let jz_offset = jz + JZ_PARAMS.d0;
    let iz = jz_offset / (1.0 + JZ_PARAMS.d - JZ_PARAMS.d * jz_offset);
    let lms_pq = multiply_matrix(&IZAZBZ_TO_LMS_PQ, [iz, az, bz]);

    lms_pq.map(|v| pq_decode(v, 10000.0, JZAZBZ_PQ_EXPONENT))
}
