//! Port of `src/syntax/color/oklab.ts`.

use super::color::get_number;
use super::lab::scaled;
use super::tokens::numbers_with_alpha;
use super::utils::components::get_color_components;
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// create an `oklab()` token
pub fn oklab_token(arena: &AstArena, values: &[f64]) -> Option<u32> {
    let chi = numbers_with_alpha(arena, values, values.len() == 4 && values[3] != 1.0);
    Some(arena.create_color("oklab", ColorType::OKLAB, Some(&chi)))
}

/// the channels of an `oklab()` token, `None` when one is not a number
pub fn get_oklab_components(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let components = get_color_components(arena, token)?;
    if components.len() < 3 {
        return None;
    }
    let l = get_number(arena, components[0]);
    let a = scaled(arena, &components, 1, 0.4);
    let b = scaled(arena, &components, 2, 0.4);
    let alpha = if components.len() > 3 { Some(get_number(arena, components[3])) } else { None };
    let mut rgb = vec![l, a, b];
    if let Some(alpha) = alpha.filter(|&a| a != 1.0) {
        rgb.push(alpha);
    }
    Some(rgb)
}
