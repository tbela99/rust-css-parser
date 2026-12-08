//! Port of `src/syntax/color/utils/color-type.ts`.

use crate::ast::arena::AstArena;
use crate::ast::types::{ColorType, EnumToken};
use crate::syntax::constants::is_hdr_color_type;

/// color type of the color components. `None`: unknown (`undefined` / `null`)
pub fn get_color_type(arena: &AstArena, color: u32) -> Option<u8> {
    if arena.color_type.get(color) == ColorType::COLOR_MIX || &*arena.resolve_string(arena.unit.get(color)) == "rel" {
        let token = arena.get_token_at(color, 2)?;
        return if arena.color_type.get(color) == ColorType::COLOR_MIX {
            color_type_of(&arena.resolve_string(arena.string_value.get(token)))
        } else {
            get_color_type(arena, token)
        };
    }
    Some(arena.color_type.get(color))
}

thread_local! {
    /// the lowercase names of the color types, by color type, see [`color_type_key`]
    static COLOR_TYPE_KEYS: std::cell::RefCell<Vec<Option<&'static str>>> = const { std::cell::RefCell::new(Vec::new()) };
    /// the css names of the color types, by color type, see [`color_type_name`]
    static COLOR_TYPE_NAMES: std::cell::RefCell<Vec<Option<&'static str>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// a name computed once by color type. the names are created once: the color types are a closed set
fn cached(cache: &'static std::thread::LocalKey<std::cell::RefCell<Vec<Option<&'static str>>>>, kind: u8, compute: impl FnOnce() -> String) -> &'static str {
    cache.with(|cell| {
        let mut names = cell.borrow_mut();
        let index = kind as usize;
        if index >= names.len() {
            names.resize(index + 1, None);
        }
        *names[index].get_or_insert_with(|| Box::leak(compute().into_boxed_str()))
    })
}

/// the lowercase name of a color type, like `ColorType[type].toLowerCase()`: `prophoto_rgb`. the name is created once
pub fn color_type_key(kind: u8) -> &'static str {
    cached(&COLOR_TYPE_KEYS, kind, || ColorType::name(kind).unwrap_or("").to_ascii_lowercase())
}

/// the css name of a color type, like `ColorType[type].toLowerCase().replaceAll("_", "-")`: `prophoto-rgb`. the name
/// is created once
pub fn color_type_name(kind: u8) -> &'static str {
    cached(&COLOR_TYPE_NAMES, kind, || color_type_key(kind).replace('_', "-"))
}

/// the color type of a css name, the inverse of [`color_type_name`]: `display-p3-linear` is
/// `ColorType::DISPLAY_P3_LINEAR`, `jzazbz` is `ColorType::JZAZBZ`. the name is case-insensitive. `None` if the name is
/// not the name of a color type
pub fn color_type_of(name: &str) -> Option<u8> {
    ColorType::value(&name.to_uppercase().replace('-', "_"))
}

/// true if a token is an hdr color: `jzazbz()`, `jzczhz()`, `ictcp()`, `color(rec2100-pq …)`, `color(rec2100-hlg …)`,
/// `color(rec2100-linear …)`, see `HDR_COLOR_TYPES`, or a `color-mix()` that mixes an hdr color:
/// `color-mix(in xyz-d65, jzazbz(.2 .01 -.02), red)`
pub fn is_hdr_color(arena: &AstArena, token: u32) -> bool {
    if arena.data_types.get(token) != EnumToken::ColorTokenType {
        return false;
    }
    let kind = arena.color_type.get(token);
    if is_hdr_color_type(kind) {
        return true;
    }
    if kind == ColorType::COLOR_MIX {
        let mut child = arena.first_token.get(token);
        while child != 0 {
            if is_hdr_color(arena, child) {
                return true;
            }
            child = arena.next_sibling.get(child);
        }
        return false;
    }
    if kind != ColorType::COLOR {
        return false;
    }
    // the color space of `color()`: the first argument, the third of a relative color (`color(from red rec2100-pq r g
    // b)`)
    let mut space = arena.first_token.get(token);
    let mut index: i32 = 0;
    while space != 0 {
        let typ = arena.data_types.get(space);
        if typ != EnumToken::WhitespaceTokenType && typ != EnumToken::CommentTokenType {
            if index == 0 && typ == EnumToken::IdenTokenType && &*arena.resolve_string(arena.lower_string_id(arena.string_value.get(space))) == "from" {
                index = -2;
            }
            let current = index;
            index += 1;
            if current == 0 {
                break;
            }
        }
        space = arena.next_sibling.get(space);
    }
    if space == 0 || arena.data_types.get(space) != EnumToken::IdenTokenType {
        return false;
    }
    color_type_of(&arena.resolve_string(arena.string_value.get(space))).is_some_and(is_hdr_color_type)
}

/// replace the color space `xyz-d65` of a `color()` or a `color-mix()` with its alias `xyz`: `color(xyz-d65 .1 .2 .3)`
/// is `color(xyz .1 .2 .3)`, `color-mix(in xyz-d65, red, blue)` is `color-mix(in xyz, red, blue)`. the other
/// identifiers of their arguments are not `xyz-d65` (from, in, the channel keywords, the hue interpolation method)
pub fn alias_color_space(arena: &AstArena, token: u32) {
    let mut arg = arena.first_token.get(token);
    while arg != 0 {
        if arena.data_types.get(arg) == EnumToken::IdenTokenType && &*arena.resolve_string(arena.lower_string_id(arena.string_value.get(arg))) == "xyz-d65" {
            arena.string_value.set(arg, arena.intern_string("xyz"));
            return;
        }
        arg = arena.next_sibling.get(arg);
    }
}
