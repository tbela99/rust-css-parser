//! Port of `src/syntax/color/utils/distance.ts`.

use super::values::{at, opt};
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;
use crate::syntax::color::color::convert_color;
use crate::syntax::color::ictp::ictcp_values;
use crate::syntax::color::oklab::get_oklab_components;
use crate::syntax::constants::{colorDistancePrecision, colorPrecision};
use crate::syntax::syntax::to_precision_value;

/// distance between two colors in the oklab space (<https://drafts.csswg.org/css-color-4/#comparing-color-values>)
pub fn ok_lab_distance(arena: &AstArena, color1: u32, color2: u32) -> Option<f64> {
    let c1 = convert_color(arena, color1, ColorType::OKLAB)?;
    let c2 = convert_color(arena, color2, ColorType::OKLAB)?;
    let ok_lab1 = get_oklab_components(arena, c1)?;
    let ok_lab2 = get_oklab_components(arena, c2)?;
    let mut diff = vec![at(&ok_lab1, 0) - at(&ok_lab2, 0), at(&ok_lab1, 1) - at(&ok_lab2, 1), at(&ok_lab1, 2) - at(&ok_lab2, 2)];
    // include alpha
    if opt(&ok_lab1, 3).is_some() || opt(&ok_lab2, 3).is_some() {
        diff.push(opt(&ok_lab1, 3).unwrap_or(1.0) - opt(&ok_lab2, 3).unwrap_or(1.0));
    }
    let hypot = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2] + opt(&diff, 3).unwrap_or(0.0).powi(2)).sqrt();
    Some(to_precision_value(hypot, colorPrecision))
}

/// true if two colors are close in the oklab space: all their components, alpha included, are equal within the
/// standardized oklab ε of css color 4 (<https://www.w3.org/TR/css-color-4/#comparing-color-values>)
pub fn is_ok_lab_close(arena: &AstArena, color1: u32, color2: u32) -> bool {
    is_ok_lab_close_with(arena, color1, color2, colorDistancePrecision)
}

/// [`is_ok_lab_close`] with a threshold
pub fn is_ok_lab_close_with(arena: &AstArena, color1: u32, color2: u32, threshold: f64) -> bool {
    let Some(c1) = convert_color(arena, color1, ColorType::OKLAB) else {
        return false;
    };
    let Some(c2) = convert_color(arena, color2, ColorType::OKLAB) else {
        return false;
    };
    let (Some(ok_lab1), Some(ok_lab2)) = (get_oklab_components(arena, c1), get_oklab_components(arena, c2)) else {
        return false;
    };
    if !(0..3).all(|i| !((at(&ok_lab1, i) - at(&ok_lab2, i)).abs() > threshold)) {
        return false;
    }
    // the alpha is compared too: an omitted alpha is 1
    (opt(&ok_lab1, 3).is_none() && opt(&ok_lab2, 3).is_none())
        || (opt(&ok_lab1, 3).unwrap_or(1.0) - opt(&ok_lab2, 3).unwrap_or(1.0)).abs() <= threshold
}

/// the deltaE ITP (ΔE ITP) of css color hdr 1 (<https://drafts.csswg.org/css-color-hdr-1/#deltaEITP>) of two colors,
/// converted to ICtCp from any color space. a distance of 1 is a just noticeable difference. the difference of the
/// alphas is added when a color has an alpha (an omitted alpha is 1). `None` if a color cannot be converted
pub fn hdr1_color_distance(arena: &AstArena, color1: u32, color2: u32) -> Option<f64> {
    let ictcp1 = ictcp_values(arena, color1)?;
    let ictcp2 = ictcp_values(arena, color2)?;
    Some(to_precision_value(delta_e_itp(&ictcp1, &ictcp2), colorPrecision))
}

/// true if the deltaE ITP of two colors is at most 1, a just noticeable difference (ITU-R BT.2124-0, Annex 1)
pub fn is_hdr1_color_close(arena: &AstArena, color1: u32, color2: u32) -> bool {
    is_hdr1_color_close_with(arena, color1, color2, 1.0)
}

/// [`is_hdr1_color_close`] with a threshold
pub fn is_hdr1_color_close_with(arena: &AstArena, color1: u32, color2: u32, threshold: f64) -> bool {
    hdr1_color_distance(arena, color1, color2).is_some_and(|distance| distance <= threshold)
}

/// the deltaE ITP of two ICtCp colors: the scaled root sum of squares of ITU-R BT.2124-0 Annex 1. T is the half of
/// Ct, P is Cp. the difference of the alphas is added when a color has an alpha (an omitted alpha is 1)
fn delta_e_itp(reference: &[f64], sample: &[f64]) -> f64 {
    let d_i = at(reference, 0) - at(sample, 0);
    let d_t = 0.5 * (at(reference, 1) - at(sample, 1));
    let d_p = at(reference, 2) - at(sample, 2);
    let d_a = if opt(reference, 3).is_none() && opt(sample, 3).is_none() { 0.0 } else { opt(reference, 3).unwrap_or(1.0) - opt(sample, 3).unwrap_or(1.0) };
    720.0 * (d_i * d_i + d_t * d_t + d_p * d_p + d_a * d_a).sqrt()
}
