//! Port of `src/syntax/color/utils/color-type.ts`.

use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;

/// color type of the color components. `None`: unknown (`undefined` / `null`)
pub fn get_color_type(arena: &AstArena, color: u32) -> Option<u8> {
    if arena.color_type.get(color) == ColorType::COLOR_MIX || &*arena.resolve_string(arena.unit.get(color)) == "rel" {
        let token = arena.get_token_at(color, 2)?;
        return if arena.color_type.get(color) == ColorType::COLOR_MIX {
            // `ColorType[val.toUpperCase().replace("-", "_")]`: the first "-" only
            ColorType::value(&arena.resolve_string(arena.string_value.get(token)).to_uppercase().replacen('-', "_", 1))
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
