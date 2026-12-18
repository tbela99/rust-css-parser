//! Port of `src/parser/lowering.ts`: the syntax lowering, the modern css syntax is converted into a syntax that the
//! older browsers support, see `Features`. every feature is opt-in.

use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;
use crate::syntax::color::color::{color_values, convert_color, values_token};
use crate::syntax::color::hub::convert_values;

/// convert an hdr color, or a `color-mix()` that mixes hdr colors, to `to`. the color is converted to xyz-d65 by
/// `convert_color()`: the hdr colors are not converted to the other color spaces by it
pub fn lower_color(arena: &AstArena, token: u32, to: u8) -> Option<u32> {
    let xyz = convert_color(arena, token, ColorType::XYZ_D65)?;
    if to == ColorType::XYZ_D65 {
        return Some(xyz);
    }
    let color = color_values(arena, xyz)?;
    let values = convert_values(color.kind, to, &color.values)?;
    values_token(arena, to, &values, color.alpha, true)
}
