//! Port of `src/syntax/color/ictp.ts`
use super::utils::pq::{multiply_matrix, pq_decode, pq_encode, PQ_EXPONENT};

pub const XYZ_TO_LMS_ICTCP: [[f64; 3]; 3] = [
    [0.359283259012122, 0.697605114777950, -0.035891593232029],
    [-0.192080846370499, 1.100476797037432, 0.075374865851912],
    [0.007079784460748, 0.074839666218637, 0.843326545389877],
];

/// the inverse of [`XYZ_TO_LMS_ICTCP`]
pub const LMS_TO_XYZ_ICTCP: [[f64; 3]; 3] = [
    [2.070152218389422, -1.3263473389671558, 0.20665104762940548],
    [0.3647385209748065, 0.6805660249472277, -0.04530454592203482],
    [-0.049747207535812826, -0.049260966696613666, 1.1880659249923036],
];

const LMS_PQ_TO_ICTCP: [[f64; 3]; 3] = [
    [0.500000000000000, 0.500000000000000, 0.000000000000000],
    [1.613769531250000, -3.323486328125000, 1.709716796875000],
    [4.378173828125000, -4.245605468750000, -0.132568359375000],
];

const ICTCP_TO_LMS_PQ: [[f64; 3]; 3] = [
    [1.000000000000000, 0.008609037037933, 0.111029625003026],
    [1.000000000000000, -0.008609037037933, -0.111029625003026],
    [1.000000000000000, 0.560031335710679, -0.320627174987319],
];

/// absolute lms (cd/m²) -> ictcp
pub fn lms_to_ictcp(lms: [f64; 3]) -> [f64; 3] {
    let lms_pq = lms.map(|v| pq_encode(v, 10000.0, PQ_EXPONENT));

    multiply_matrix(&LMS_PQ_TO_ICTCP, lms_pq)
}

/// ictcp -> absolute lms (cd/m²)
pub fn ictcp_to_lms(ictcp: [f64; 3]) -> [f64; 3] {
    let lms_pq = multiply_matrix(&ICTCP_TO_LMS_PQ, ictcp);

    lms_pq.map(|v| pq_decode(v, 10000.0, PQ_EXPONENT))
}
