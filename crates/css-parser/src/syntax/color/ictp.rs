//! Port of `src/syntax/color/ictp.ts`
use super::color::{color_values, convert_color};
use super::hub::convert_values;
use super::utils::pq::{multiply_matrix, pq_decode, pq_encode, PQ_EXPONENT};
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;
use crate::syntax::constants::color_name_to_hex;
use crate::syntax::syntax::is_color;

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

/// the ICtCp values of a color (css-color-hdr-1): the color is converted from the values of its color space, without
/// rounding. the colors that do not have values (`color-mix()`, relative colors) are converted to `xyz-d65` first.
/// returns the I, Ct and Cp values, and the alpha when it is written (`#ff000080`, `rgb(255 0 0 / 50%)`). `None` if
/// the color cannot be converted (`currentcolor`, the system colors, `var()`)
pub fn ictcp_values(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let kind = arena.color_type.get(token);
    // the value of `currentcolor`, of the system colors and of `var()` is not known
    if !is_color(arena, token, None)
        || kind == ColorType::SYS
        || kind == ColorType::DPSYS
        || (kind == ColorType::LIT && color_name_to_hex(&arena.resolve_string(arena.lower_string_id(arena.string_value.get(token)))).is_none())
    {
        return None;
    }
    let color = match color_values(arena, token) {
        Some(color) => color,
        None => color_values(arena, convert_color(arena, token, ColorType::XYZ_D65)?)?,
    };
    let mut values = convert_values(color.kind, ColorType::ICTCP, &color.values)?;
    if let Some(alpha) = color.alpha {
        values.push(alpha);
    }
    Some(values)
}
