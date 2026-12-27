//! Port of `src/syntax/color/rgb.ts`.

use super::color::minmax;
use super::tokens::{number, percentage};
use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;
use crate::syntax::constants::colorPrecision;
use crate::syntax::syntax::to_precision_value;
use crate::utils::number::js_round;

/// an srgb channel to 0 - 255. the value is rounded to `colorPrecision` decimals on the 0 - 255 scale before it is
/// rounded to an integer: the precision loss of the conversions is removed (`color(display-p3 .5 .5 .5)` is
/// 127.49999999999998, not 127.5) while 127.499992 stays 127
pub fn srgb2rgb(value: f64) -> f64 {
    minmax(js_round(to_precision_value(value * 255.0, colorPrecision)), 0.0, 255.0)
}

/// create a `rgb()` token
pub fn rgb2_rgb_token(arena: &AstArena, values: &[f64]) -> Option<u32> {
    let at = |i: usize| values.get(i).copied().unwrap_or(f64::NAN);
    let mut chi = vec![number(arena, at(0)), number(arena, at(1)), number(arena, at(2))];
    if values.len() == 4 {
        chi.push(percentage(arena, at(3) * 100.0));
    }
    Some(arena.create_color("rgb", ColorType::RGB, Some(&chi)))
}
