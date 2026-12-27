//! Port of `src/syntax/color/hsl.ts`.

use super::tokens::{number, percentage, slash};
use super::utils::values::{js_max, js_min};
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// create a `hsl()` token
pub fn hsl_token(arena: &AstArena, values: &[f64]) -> u32 {
    let mut values = values.to_vec();
    if values[1] == 0.0 {
        values[0] = 0.0;
    }
    if values[2] == 1.0 || values[2] == 0.0 {
        values[0] = 0.0;
        values[1] = 0.0;
    }
    let mut chi = vec![number(arena, values[0]), percentage(arena, values[1]), percentage(arena, values[2])];
    if values.len() == 4 && values[3] != 1.0 {
        chi.push(slash(arena));
        chi.push(percentage(arena, values[3] * 100.0));
    }
    arena.create_color("hsl", ColorType::HSL, Some(&chi))
}

/// convert srgb channels to hsl
pub fn srgb2hslvalues(r: f64, g: f64, b: f64, a: Option<f64>) -> Vec<f64> {
    let max = js_max(&[r, g, b]);
    let min = js_min(&[r, g, b]);
    let delta = max - min;
    let l = (max + min) / 2.0;
    let mut h = 0.0;
    let mut s = 0.0;
    if delta != 0.0 {
        s = delta / (1.0 - (2.0 * l - 1.0).abs());
        if max == r {
            h = 60.0 * (((g - b) / delta) % 6.0);
        } else if max == g {
            h = 60.0 * ((b - r) / delta + 2.0);
        } else if max == b {
            h = 60.0 * ((r - g) / delta + 4.0);
        }
    }
    h = ((h % 360.0) + 360.0) % 360.0;
    let mut hsl = vec![h, s * 100.0, l * 100.0];
    if let Some(a) = a.filter(|&a| a < 1.0) {
        hsl.push(a);
    }
    hsl
}
