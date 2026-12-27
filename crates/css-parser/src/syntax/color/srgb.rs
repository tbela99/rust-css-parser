//! Port of `src/syntax/color/srgb.ts` (from <https://www.w3.org/TR/css-color-4/#color-conversion-code>).

use super::color::{get_angle, get_number};
use super::hex::expand_hex_value;
use super::utils::components::get_color_components;
use crate::ast::arena::AstArena;
use crate::ast::types::{ColorType, EnumToken};
use crate::parser::utils::text::lowercase;
use crate::syntax::constants::color_name_to_hex;
use crate::utils::number::{js_parse_number, to_fixed};

fn is_none(arena: &AstArena, t: u32) -> bool {
    arena.data_types.get(t) == EnumToken::IdenTokenType && &*arena.resolve_string(arena.string_value.get(t)) == "none"
}

/// the srgb channels of a `rgb()` token, `None` when one is not a number
pub fn rgb2srgb(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    Some(
        get_color_components(arena, token)?
            .iter()
            .enumerate()
            .map(|(index, &t)| {
                if index == 3 {
                    if is_none(arena, t) {
                        1.0
                    } else {
                        get_number(arena, t)
                    }
                } else {
                    (if arena.data_types.get(t) == EnumToken::PercentageTokenType { 255.0 } else { 1.0 }) * get_number(arena, t) / 255.0
                }
            })
            .collect(),
    )
}

/// `COLORS_NAMES[name]` of a named color or the value of a hex color, expanded
pub(super) fn hex_value(arena: &AstArena, token: u32) -> String {
    let val = arena.resolve_string(arena.string_value.get(token));
    if arena.color_type.get(token) == ColorType::LIT {
        // typescript: `undefined` when the name is not a color name
        expand_hex_value(color_name_to_hex(&lowercase(&val)).unwrap_or(""))
    } else {
        expand_hex_value(&val)
    }
}

/// `parseInt(value.slice(i, i + 2), 16)`
pub(super) fn parse_hex_pair(value: &str, i: usize) -> f64 {
    let s: String = value.chars().skip(i).take(2).collect();
    let digits: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if digits.is_empty() {
        f64::NAN
    } else {
        u32::from_str_radix(&digits, 16).unwrap() as f64
    }
}

/// the srgb channels of a hex color or a named color
pub fn hex2srgbvalues(arena: &AstArena, token: u32) -> Vec<f64> {
    let value = hex_value(arena, token);
    let len = value.chars().count();
    let mut rgb = Vec::new();
    let mut i = 1;
    while i < len {
        rgb.push(parse_hex_pair(&value, i) / 255.0);
        i += 2;
    }
    if rgb.len() == 4 {
        rgb[3] = js_parse_number(&to_fixed(rgb[3], 2));
    }
    rgb
}

/// convert hwb to sRGB
pub fn hwb2srgb(h: f64, w: f64, b: f64, alpha: Option<f64>) -> Vec<f64> {
    use crate::utils::number::js_round;
    let w_norm = w / 100.0;
    let b_norm = b / 100.0;
    if w_norm + b_norm >= 1.0 {
        let gray = w_norm / (w_norm + b_norm);
        let g = js_round(gray * 10000.0) / 10000.0;
        return vec![g, g, g];
    }
    // the hue is an angle: -120deg and 600deg are 240deg
    let h_prime = (((h % 360.0) + 360.0) % 360.0) / 60.0;
    let x = 1.0 - ((h_prime % 2.0) - 1.0).abs();
    let (r_chroma, g_chroma, b_chroma) = if (0.0..1.0).contains(&h_prime) {
        (1.0, x, 0.0)
    } else if (1.0..2.0).contains(&h_prime) {
        (x, 1.0, 0.0)
    } else if (2.0..3.0).contains(&h_prime) {
        (0.0, 1.0, x)
    } else if (3.0..4.0).contains(&h_prime) {
        (0.0, x, 1.0)
    } else if (4.0..5.0).contains(&h_prime) {
        (x, 0.0, 1.0)
    } else if (5.0..=6.0).contains(&h_prime) {
        (1.0, 0.0, x)
    } else {
        (0.0, 0.0, 0.0)
    };
    let factor = 1.0 - w_norm - b_norm;
    let mut srgb = vec![r_chroma * factor + w_norm, g_chroma * factor + w_norm, b_chroma * factor + w_norm];
    if let Some(alpha) = alpha {
        if alpha != 1.0 {
            srgb.push(alpha);
        }
    }
    srgb
}

/// h, s, l, a values of a hsl color
pub struct HslValues {
    /// hue
    pub h: f64,
    /// saturation
    pub s: f64,
    /// lightness
    pub l: f64,
    /// alpha
    pub a: Option<f64>,
}

/// the channels of a `hsl()` token, `None` when one is not a number
pub fn hslvalues(arena: &AstArena, token: u32) -> Option<HslValues> {
    let components = get_color_components(arena, token)?;
    let n = |i: usize| components.get(i).map_or(f64::NAN, |&t| get_number(arena, t));
    let typ = |i: usize| components.get(i).map_or(0, |&t| arena.data_types.get(t));
    let h = components.first().map_or(f64::NAN, |&t| get_angle(arena, t)) * 360.0;
    let mut s = n(1);
    let mut l = n(2);
    if typ(1) == EnumToken::PercentageTokenType {
        s *= 100.0;
    }
    if typ(2) == EnumToken::PercentageTokenType {
        l *= 100.0;
    }
    let a = if components.len() == 4 { Some(n(3)) } else { None };
    Some(HslValues { h, s, l, a })
}

/// convert hsl channels to srgb
pub fn hslvalues2srgbvalues(h: f64, s: f64, l: f64, a: Option<f64>) -> Vec<f64> {
    let s_norm = s / 100.0;
    let l_norm = l / 100.0;
    let chroma = (1.0 - (2.0 * l_norm - 1.0).abs()) * s_norm;
    // the hue is an angle: -120deg and 600deg are 240deg
    let h_prime = (((h % 360.0) + 360.0) % 360.0) / 60.0;
    let x = chroma * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let (r, g, b) = if (0.0..1.0).contains(&h_prime) {
        (chroma, x, 0.0)
    } else if (1.0..2.0).contains(&h_prime) {
        (x, chroma, 0.0)
    } else if (2.0..3.0).contains(&h_prime) {
        (0.0, chroma, x)
    } else if (3.0..4.0).contains(&h_prime) {
        (0.0, x, chroma)
    } else if (4.0..5.0).contains(&h_prime) {
        (x, 0.0, chroma)
    } else if (5.0..=6.0).contains(&h_prime) {
        (chroma, 0.0, x)
    } else {
        (0.0, 0.0, 0.0)
    };
    let m = l_norm - chroma / 2.0;
    let mut values = vec![r + m, g + m, b + m];
    if let Some(a) = a {
        values.push(a);
    }
    // exact float decimals instead of multiplying by 255
    values
}
