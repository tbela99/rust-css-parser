//! Port of `src/syntax/color/lab.ts`.

use super::color::get_number;
use super::tokens::numbers_with_alpha;
use super::utils::components::get_color_components;
use crate::ast::arena::AstArena;
use crate::ast::types::{ColorType, EnumToken};

/// create a `lab()` token
pub fn lab_token(arena: &AstArena, values: &[f64]) -> Option<u32> {
    let chi = numbers_with_alpha(arena, values, values.len() == 4);
    Some(arena.create_color("lab", ColorType::LAB, Some(&chi)))
}

/// the numeric components of a lab-like color: numbers, percentages, angles and identifiers
pub(super) fn numeric_components(arena: &AstArena, token: u32) -> Option<Vec<u32>> {
    let components = get_color_components(arena, token)?;
    for &c in &components {
        if !matches!(
            arena.data_types.get(c),
            EnumToken::NumberTokenType | EnumToken::PercentageTokenType | EnumToken::AngleTokenType | EnumToken::IdenTokenType
        ) {
            return None;
        }
    }
    Some(components)
}

/// `getNumber(t) * (t is a percentage ? percentage : 1)`, `NaN` when the component is missing
pub(super) fn scaled(arena: &AstArena, components: &[u32], index: usize, percentage: f64) -> f64 {
    components.get(index).map_or(f64::NAN, |&t| {
        get_number(arena, t) * if arena.data_types.get(t) == EnumToken::PercentageTokenType { percentage } else { 1.0 }
    })
}

// L: 0% = 0.0, 100% = 100.0
// for a and b: -100% = -125, 100% = 125

/// the channels of a `lab()` token, `None` when one is not a number
pub fn get_lab_components(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let components = numeric_components(arena, token)?;
    let l = scaled(arena, &components, 0, 100.0);
    let a = scaled(arena, &components, 1, 125.0);
    let b = scaled(arena, &components, 2, 125.0);
    let alpha = components.get(3).map_or(1.0, |&t| get_number(arena, t));
    let mut result = vec![l, a, b];
    if alpha != 1.0 {
        result.push(alpha);
    }
    Some(result)
}
