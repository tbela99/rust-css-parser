//! Port of `src/syntax/color/hwb.ts`.

use crate::ast::types::EnumToken;
use super::color::{get_angle, get_number};
use super::tokens::{number, percentage, slash};
use super::utils::components::get_color_components;
use super::utils::values::{js_max, js_min};
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// create a `hwb()` token
pub fn hwb_token(arena: &AstArena, values: &[f64]) -> u32 {
    let at = |i: usize| values.get(i).copied().unwrap_or(f64::NAN);
    let mut chi = vec![number(arena, at(0)), percentage(arena, at(1)), percentage(arena, at(2))];
    if values.len() == 4 {
        chi.push(slash(arena));
        chi.push(percentage(arena, at(3) * 100.0));
    }
    arena.create_color("hwb", ColorType::HWB, Some(&chi))
}

/// h, w, b, a values of a hwb color
pub struct HwbValues {
    /// hue
    pub h: f64,
    /// whiteness
    pub w: f64,
    /// blackness
    pub b: f64,
    /// alpha
    pub a: Option<f64>,
}

/// the channels of a `hwb()` token, `None` when its arguments are not known
pub fn hwbvalues(arena: &AstArena, token: u32) -> Option<HwbValues> {
    let components = get_color_components(arena, token)?;
    let n = |i: usize| components.get(i).map_or(f64::NAN, |&t| get_number(arena, t));
    let h = components.first().map_or(f64::NAN, |&t| get_angle(arena, t)) * 360.0;
    let percentage = |i: usize| components.get(i).is_some_and(|&t| arena.data_types.get(t) == EnumToken::PercentageTokenType);
    let w = if percentage(1) { n(1) * 100.0 } else { n(1) };
    let b = if percentage(2) { n(2) * 100.0 } else { n(2) };
    let a = if components.len() == 4 { Some(n(3)) } else { None };
    Some(HwbValues { h, w, b, a })
}

/// `Math.min(1, Math.max(0, v))`
fn clamp01(v: f64) -> f64 {
    js_min(&[1.0, js_max(&[0.0, v])])
}

/// convert srgb channels to hwb
pub fn srgb2hwb(r: f64, g: f64, b: f64, a: Option<f64>) -> Vec<f64> {
    // 1. Clamp inputs to the standard web-safe sRGB gamut [0.0, 1.0]
    let r_clamp = clamp01(r);
    let g_clamp = clamp01(g);
    let b_clamp = clamp01(b);
    let c_max = js_max(&[r_clamp, g_clamp, b_clamp]);
    let c_min = js_min(&[r_clamp, g_clamp, b_clamp]);
    let delta = c_max - c_min;
    // 2. Whiteness and Blackness calculations
    let w = c_min;
    let bl = 1.0 - c_max;
    // 3. Calculate Hue
    let mut h = 0.0;
    if delta != 0.0 {
        if c_max == r_clamp {
            h = 60.0 * (((g_clamp - b_clamp) / delta) % 6.0);
        } else if c_max == g_clamp {
            h = 60.0 * ((b_clamp - r_clamp) / delta + 2.0);
        } else if c_max == b_clamp {
            h = 60.0 * ((r_clamp - g_clamp) / delta + 4.0);
        }
        if h < 0.0 {
            h += 360.0;
        }
    }
    let mut result = vec![h, w * 100.0, bl * 100.0];
    if let Some(a) = a {
        result.push(a);
    }
    result
}
