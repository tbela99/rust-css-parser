//! Port of `src/syntax/color/hex.ts`.

use crate::ast::arena::AstArena;
use crate::ast::types::ColorType;
use crate::parser::utils::text::lowercase;
use crate::syntax::constants::{color_name_to_hex, hex_to_color_name};

/// shortest representation of a hex color or a named color
pub fn reduce_hex_value(value: &str) -> String {
    let mut value = value.to_string();
    if !value.starts_with('#') {
        if let Some(hex) = color_name_to_hex(&lowercase(&value)) {
            value = hex.to_string();
        }
    }
    let named_color = hex_to_color_name(&expand_hex_value(&value));
    let c: Vec<char> = value.chars().collect();
    if c.len() == 7 {
        if c[1] == c[2] && c[3] == c[4] && c[5] == c[6] {
            value = format!("#{}{}{}", c[1], c[3], c[5]);
        }
    } else if c.len() == 9 {
        if c[1] == c[2] && c[3] == c[4] && c[5] == c[6] && c[7] == c[8] {
            value = format!("#{}{}{}{}", c[1], c[3], c[5], if c[7] == 'f' { String::new() } else { c[7].to_string() });
        }
        if value.ends_with("ff") {
            value.truncate(value.len() - 2);
        }
    }
    match named_color {
        Some(n) if n.len() <= value.len() => n.to_string(),
        _ => value,
    }
}

/// `#abc` -> `#aabbcc`, `#abcd` -> `#aabbccdd`
pub fn expand_hex_value(value: &str) -> String {
    let c: Vec<char> = value.chars().collect();
    match c.len() {
        4 => format!("#{0}{0}{1}{1}{2}{2}", c[1], c[2], c[3]),
        5 => format!("#{0}{0}{1}{1}{2}{2}{3}{3}", c[1], c[2], c[3], c[4]),
        _ => value.to_string(),
    }
}

/// create a hex color token
pub fn hex_token(arena: &AstArena, value: &str) -> u32 {
    let value = reduce_hex_value(value);
    let kind = if value.starts_with('#') { ColorType::HEX } else { ColorType::LIT };
    arena.create_color(&value, kind, None)
}
