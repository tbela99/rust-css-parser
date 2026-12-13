//! Port of `src/parser/lowering.ts`: the syntax lowering, the modern css syntax is converted into a syntax that the
//! older browsers support, see `Features`. every feature is opt-in.

use crate::ast::arena::AstArena;
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken, SyntaxLoweredEnum};
use crate::syntax::color::color::{color_values, convert_color, values_token};
use crate::syntax::color::hub::convert_values;
use crate::syntax::color::utils::color_type::is_hdr_color;
use crate::syntax::constants::hdrConversionColorType;

/// insert a converted copy before each declaration that contains an hdr color (`EnumAstNodeStatus::HdrColor`), see
/// `Features::HDR_COLORS`. the hdr colors of the copy are converted to `to`, the copy is flagged
/// `EnumAstNodeStatus::Preserve`: it is not removed as a duplicate declaration. its converted colors are flagged
/// `EnumAstNodeStatus::ColorFallback`: they are not converted when they are rendered. the copy is not flagged
/// `EnumAstNodeStatus::HdrColor`. `to`: the color space of the converted colors, `xyz-d65` by default
pub fn lower_hdr_colors(arena: &AstArena, root: u32, to: Option<u8>) {
    let to = to.unwrap_or(hdrConversionColorType);
    let mut stack: Vec<u32> = vec![root];
    while let Some(node) = stack.pop() {
        if arena.data_types.get(node) == EnumToken::DeclarationNodeType {
            if arena.flags.get(node) & EnumAstNodeStatus::HdrColor != 0 {
                lower_declaration(arena, node, to);
            }
            continue;
        }
        let mut child = arena.first_child.get(node);
        while child != 0 {
            stack.push(child);
            child = arena.next_sibling.get(child);
        }
    }
}

/// insert the converted copy of a declaration before it, see [`lower_hdr_colors`]. it is flagged
/// `SyntaxLoweredEnum::HdrColorLowered`: it is not copied again when the ast is lowered again. it is not copied when
/// one of its hdr colors cannot be converted
fn lower_declaration(arena: &AstArena, declaration: u32, to: u8) {
    if arena.flags.get(declaration) & SyntaxLoweredEnum::HdrColorLowered != 0 {
        return;
    }
    // the declaration is lowered once by this feature: its copy is inserted, or one of its hdr colors cannot be
    // converted. the other syntax lowering features may lower it
    arena.flags.set(declaration, arena.flags.get(declaration) | SyntaxLoweredEnum::HdrColorLowered);
    let copy = arena.clone_node_deep(declaration, true, None);
    let mut stack: Vec<u32> = Vec::new();
    let mut token = arena.first_token.get(copy);
    while token != 0 {
        stack.push(token);
        token = arena.next_sibling.get(token);
    }
    while let Some(token) = stack.pop() {
        if is_hdr_color(arena, token) {
            // the declaration is not copied: it would not be a fallback
            let Some(converted) = lower_color(arena, token, to) else {
                return;
            };
            arena.flags.set(converted, arena.flags.get(converted) | EnumAstNodeStatus::ColorFallback);
            arena.replace_token(token, &[converted]);
            continue;
        }
        // the hdr colors that are the arguments of a function: `linear-gradient(jzazbz(.2 .01 -.02), red)`
        let mut child = arena.first_token.get(token);
        while child != 0 {
            stack.push(child);
            child = arena.next_sibling.get(child);
        }
    }
    arena.flags.set(
        copy,
        (arena.flags.get(copy) & !(EnumAstNodeStatus::HdrColor | SyntaxLoweredEnum::HdrColorLowered)) | EnumAstNodeStatus::Preserve,
    );
    arena.insert_before(declaration, &[copy]);
}

/// convert an hdr color, or a `color-mix()` that mixes hdr colors, to `to`. the color is converted to xyz-d65 by
/// `convert_color()`: the hdr colors are not converted to the other color spaces by it
fn lower_color(arena: &AstArena, token: u32, to: u8) -> Option<u32> {
    let xyz = convert_color(arena, token, ColorType::XYZ_D65)?;
    if to == ColorType::XYZ_D65 {
        return Some(xyz);
    }
    let color = color_values(arena, xyz)?;
    let values = convert_values(color.kind, to, &color.values)?;
    values_token(arena, to, &values, color.alpha, true)
}
