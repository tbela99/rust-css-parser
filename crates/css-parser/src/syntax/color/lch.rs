//! Port of `src/syntax/color/lch.ts`.

use super::color::{get_angle, get_number};
use super::lab::{numeric_components, scaled};
use super::tokens::numbers_with_alpha;
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// create a `lch()` token
pub fn lch_token(arena: &AstArena, values: &[f64]) -> Option<u32> {
    let chi = numbers_with_alpha(arena, values, values.len() == 4);
    Some(arena.create_color("lch", ColorType::LCH, Some(&chi)))
}

/// the channels of a `lch()` token, `None` when one is not a number
pub fn get_lch_components(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let components = numeric_components(arena, token)?;
    let l = scaled(arena, &components, 0, 100.0);
    let c = scaled(arena, &components, 1, 150.0);
    let h = components.get(2).map_or(f64::NAN, |&t| get_angle(arena, t)) * 360.0;
    let alpha = components.get(3).map_or(1.0, |&t| get_number(arena, t));
    Some(vec![l, c, h, alpha])
}
