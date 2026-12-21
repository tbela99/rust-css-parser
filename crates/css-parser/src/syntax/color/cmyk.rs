//! Port of `src/syntax/color/cmyk.ts`.

use super::tokens::{percentage, slash};
use super::utils::values::js_max;
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// convert srgb channels to cmyk
pub fn srgb2cmykvalues(r: f64, g: f64, b: f64, a: Option<f64>) -> Vec<f64> {
    let k = 1.0 - js_max(&[r, g, b]);
    let div = 1.0 - k;
    let c = if k == 1.0 { 0.0 } else { (1.0 - r - k) / div };
    let m = if k == 1.0 { 0.0 } else { (1.0 - g - k) / div };
    let y = if k == 1.0 { 0.0 } else { (1.0 - b - k) / div };
    let mut result = vec![c, m, y, k];
    if let Some(a) = a.filter(|&a| a < 1.0) {
        result.push(a);
    }
    result
}

/// create a `device-cmyk()` token
pub fn cmyktoken(arena: &AstArena, values: &[f64]) -> u32 {
    let mut chi = Vec::new();
    for (index, &value) in values.iter().enumerate() {
        if index == 4 {
            chi.push(slash(arena));
        }
        chi.push(percentage(arena, value * 100.0));
    }
    arena.create_color("device-cmyk", ColorType::DEVICE_CMYK, Some(&chi))
}
