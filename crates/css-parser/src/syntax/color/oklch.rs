//! Port of `src/syntax/color/oklch.ts`.

use super::color::{get_angle, get_number};
use super::lab::scaled;
use super::tokens::numbers_with_alpha;
use super::utils::components::get_color_components;
use crate::ast::arena::AstArena;
use crate::ast::types::{ColorType, EnumToken};

/// create an `oklch()` token
pub fn oklch_token(arena: &AstArena, values: &[f64]) -> Option<u32> {
    let chi = numbers_with_alpha(arena, values, values.len() == 4);
    Some(arena.create_color("oklch", ColorType::OKLCH, Some(&chi)))
}

/// the components of an oklch color. an empty list when a component is not numeric
pub fn get_oklch_components(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let components = get_color_components(arena, token)?;
    for &c in &components {
        if !matches!(
            arena.data_types.get(c),
            EnumToken::NumberTokenType | EnumToken::PercentageTokenType | EnumToken::AngleTokenType | EnumToken::IdenTokenType
        ) {
            return Some(Vec::new());
        }
    }
    let l = components.first().map_or(f64::NAN, |&t| get_number(arena, t));
    let c = scaled(arena, &components, 1, 0.4);
    let h = components.get(2).map_or(f64::NAN, |&t| get_angle(arena, t)) * 360.0;
    let alpha = match components.get(3) {
        None => 1.0,
        Some(&t) if arena.data_types.get(t) == EnumToken::IdenTokenType && &*arena.resolve_string(arena.string_value.get(t)) == "none" => 1.0,
        Some(&t) => get_number(arena, t),
    };
    Some(vec![l, c, h, alpha])
}
