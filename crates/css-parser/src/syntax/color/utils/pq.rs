//! Port of `src/syntax/color/utils/pq.ts`: the perceptual quantizer (pq) transfer function of rec2100, jzazbz and ictcp.

/// cd/m² (nits)
pub const HDR_REFERENCE_WHITE: f64 = 203.0;

const PQ_N: f64 = 2610.0 / 16384.0;
const PQ_M: f64 = 2523.0 / 32.0;
const PQ_C1: f64 = 3424.0 / 4096.0;
const PQ_C2: f64 = 2413.0 / 128.0;
const PQ_C3: f64 = 2392.0 / 128.0;
const PQ_NINV: f64 = 16384.0 / 2610.0;

/// the standard exponent of the pq curve (`2523 / 2⁵`), the default of [`pq_encode`] and [`pq_decode`]
pub const PQ_EXPONENT: f64 = PQ_M;

/// multiply a matrix by a vector
pub fn multiply_matrix(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    let [x, y, z] = v;

    [
        m[0][0] * x + m[0][1] * y + m[0][2] * z,
        m[1][0] * x + m[1][1] * y + m[1][2] * z,
        m[2][0] * x + m[2][1] * y + m[2][2] * z,
    ]
}

/// the exponent of the pq curve of jzazbz: `1.7 × 2523 / 2⁵`, the standard pq curve uses `2523 / 2⁵`
pub const JZAZBZ_PQ_EXPONENT: f64 = (1.7 * 2523.0) / 32.0;

/// Forward PQ (nits ->) with sign preservation. m: the exponent of the curve, see [`JZAZBZ_PQ_EXPONENT`]
pub fn pq_encode(nits: f64, peak: f64, m: f64) -> f64 {
    let sign = if nits < 0.0 { -1.0 } else { 1.0 };
    let yn = (nits.abs() / peak).powf(PQ_N);

    sign * ((PQ_C1 + PQ_C2 * yn) / (1.0 + PQ_C3 * yn)).powf(m)
}

/// Inverse PQ ([0, 1] -> nits) with sign preservation. m: the exponent of the curve, see [`JZAZBZ_PQ_EXPONENT`]
pub fn pq_decode(val: f64, peak: f64, m: f64) -> f64 {
    let sign = if val < 0.0 { -1.0 } else { 1.0 };
    let vm = val.abs().powf(1.0 / m);
    let num = (vm - PQ_C1).max(0.0);
    let denom = PQ_C2 - PQ_C3 * vm;

    sign * (num / denom).powf(PQ_NINV) * peak
}
