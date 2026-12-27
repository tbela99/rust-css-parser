//! Port of `src/syntax/color/color.ts`.

use super::alpha::alpha;
use super::cmyk::cmyktoken;
use super::color_mix::color_mix;
use super::hex::{hex_token, reduce_hex_value};
use super::hsl::hsl_token;
use super::hub::{convert_values, is_convertible_color_type};
use super::hwb::{hwb_token, hwbvalues};
use super::lab::{get_lab_components, lab_token};
use super::lch::{get_lch_components, lch_token};
use super::oklab::{get_oklab_components, oklab_token};
use super::oklch::{get_oklch_components, oklch_token};
use super::relative_color::parse_relative_color_components;
use super::rgb::{rgb2_rgb_token, srgb2rgb};
use super::srgb::{hex2srgbvalues, hslvalues, rgb2srgb};
use super::utils::color_type::{color_type_name, color_type_of, is_hdr_color};
use super::utils::components::get_color_components;
use super::utils::values::hex2;
use crate::ast::arena::{AstArena, TokenValue};
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken};
use crate::parser::utils::text::equals_ignore_case;
use crate::syntax::constants::{is_hdr_color_type, COLOR_FUNC_COLOR_SPACE};
use crate::syntax::syntax::is_ident_color;
use crate::utils::number::js_round;
use crate::validation::match_::trim_array;

/// Converts a color to another color space. `None`: not converted
pub fn convert_color(arena: &AstArena, token: u32, to: u8) -> Option<u32> {
    // the color is invalid (`rgb(300 0 0 / 2 3)`), or it cannot be converted (`rgb(var(--a) 0 0)`, `rgb(from
    // currentcolor r g b)`), see is_color(). the hdr colors are converted to xyz-d65 and to the other hdr color spaces
    // only: they do not lose information, the conversion to the other color spaces would clamp the values
    if !crate::syntax::syntax::is_color(arena, token, None) || (to != ColorType::XYZ_D65 && !is_hdr_color_type(to) && is_hdr_color(arena, token)) {
        return None;
    }
    let mut token = token;
    let s = |t: u32| arena.resolve_string(arena.string_value.get(t)).to_string();
    let kin = arena.color_type.get(token);
    if kin == ColorType::SYS || kin == ColorType::DPSYS || (is_ident_color(arena, token) && s(token) == "currentcolor") {
        return Some(token);
    }
    if arena.color_type.get(token) == ColorType::ALPHA {
        let mut args: Vec<u32> = arena
            .tokens(token)
            .into_iter()
            .filter(|&t| !matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
            .collect();
        let n = args.len();
        if n > 1 && arena.data_types.get(args[n - 2]) == EnumToken::LiteralTokenType && s(args[n - 2]) == "/" {
            args.remove(n - 2);
        }
        let mut values: Vec<u32> = args.get(1..).unwrap_or(&[]).to_vec();
        trim_array(arena, &mut values);
        token = alpha(arena, values.first().copied().unwrap_or(0), values.get(1).copied())?;
    }
    if arena.color_type.get(token) == ColorType::COLOR_MIX && to != ColorType::COLOR_MIX {
        // `children.flat(2)`: the tokens without the commas, whitespaces and comments
        let children: Vec<u32> = arena
            .tokens(token)
            .into_iter()
            .filter(|&t| !matches!(arena.data_types.get(t), EnumToken::CommaTokenType | EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
            .collect();
        token = color_mix(arena, &children)?;
    }
    if &*arena.resolve_string(arena.unit.get(token)) == "rel"
        && ["rgb", "hsl", "hwb", "lab", "lch", "oklab", "oklch", "color"].iter().any(|t| equals_ignore_case(t, &s(token)))
    {
        if let Some(chi) = get_color_components(arena, token) {
            let name = s(token);
            let offset = if name == "color" { 2 } else { 1 };
            let c = |i: usize| chi.get(i).copied().unwrap_or(0);
            let color = c(1);
            let keys = if equals_ignore_case(&name, "color") { s(c(offset)) } else { name.clone() };
            let components = parse_relative_color_components(arena, &keys, color, c(offset + 1), c(offset + 2), c(offset + 3), c(offset + 4))?;
            let kin = color_type_of(&name).unwrap_or(ColorType::NONE);
            let initial = if name == "color" { vec![arena.clone_node_deep(c(offset), false, None)] } else { Vec::new() };
            let tk = arena.create_color(&name, kin, Some(&initial));
            let mut seen: Vec<u32> = Vec::new();
            for (_, t) in components {
                if t == 0 {
                    continue;
                }
                // a component token may be used more than once: rgb(from #ff0 r g r)
                let token = if seen.contains(&t) || arena.parents.get(t) != 0 { arena.clone_node_deep(t, true, None) } else { t };
                arena.append_token(tk, token);
                seen.push(t);
            }
            arena.copy_location(tk, token);
            token = tk;
        }
    }
    let kin = arena.color_type.get(token);
    if kin == to {
        if kin == ColorType::HEX || kin == ColorType::LIT {
            let value = s(token);
            let val = reduce_hex_value(&value);
            // the shortest form is a new token: the color is not modified, it may be rendered again with other options
            // (`convertColor: false` renders it as it is written)
            if *val != *value {
                let tk = arena.create_color(&val, if val.starts_with('#') { ColorType::HEX } else { ColorType::LIT }, None);
                arena.copy_location(tk, token);
                return Some(tk);
            }
        }
        return Some(token);
    }
    if kin == ColorType::COLOR {
        let color_space = arena.find_token(token, |a, t| !matches!(a.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType));
        if let Some(color_space) = color_space {
            if s(color_space) == color_type_name(to) {
                for chi in arena.token_iter(token) {
                    if arena.data_types.get(chi) == EnumToken::NumberTokenType && !arena.has_fraction(chi) {
                        arena.numeric_value.set(chi, get_number(arena, chi));
                    }
                }
                return Some(token);
            }
        }
    }
    // the color is converted through xyz-d65, see convert_values()
    let color = color_values(arena, token)?;
    let values = convert_values(color.kind, to, &color.values)?;
    values_token(arena, to, &values, color.alpha, is_hdr_color_type(color.kind) || is_hdr_color_type(to))
}

/// the channels of a color in its color space, see [`color_values`]
pub struct ColorValues {
    /// the color space of the channels, see [`convert_values`]
    pub kind: u8,
    /// the channels, without the alpha
    pub values: Vec<f64>,
    /// the alpha, `None` if it is not written
    pub alpha: Option<f64>,
}

/// the value of 100% of the channels of the hdr color functions (css-color-hdr-1)
fn hdr_percentages(kind: u8) -> [f64; 3] {
    match kind {
        ColorType::JZAZBZ => [1.0, 0.21, 0.21],
        ColorType::JZCZHZ => [1.0, 0.26, 1.0],
        _ => [1.0, 0.5, 0.5],
    }
}

/// `values.slice(0, 3)`
fn first3(values: &[f64]) -> Vec<f64> {
    values[..values.len().min(3)].to_vec()
}

/// the channels of a color in its color space: the rgb colors (`rgb()`, hex and named colors) are srgb, the channels of
/// `color()` are in its color space. see [`convert_values`]
pub fn color_values(arena: &AstArena, token: u32) -> Option<ColorValues> {
    let mut kind = arena.color_type.get(token);
    let values: Option<Vec<f64>> = match kind {
        ColorType::LIT | ColorType::HEX => {
            kind = ColorType::SRGB;
            Some(hex2srgbvalues(arena, token))
        }
        ColorType::RGB => {
            let components = get_color_components(arena, token);
            let mut values = rgb2srgb(arena, token);
            kind = ColorType::SRGB;
            // the alpha `none` is 0: `rgb(255 255 0 / none)` is `#ff00`
            if let (Some(values), Some(components)) = (values.as_mut(), components.as_ref()) {
                if components.len() > 3 {
                    let alpha = get_number(arena, components[3]);
                    if values.len() > 3 {
                        values[3] = alpha;
                    } else {
                        values.resize(3, f64::NAN);
                        values.push(alpha);
                    }
                }
            }
            values
        }
        ColorType::HSL => hslvalues(arena, token).map(|hsl| {
            let mut v = vec![hsl.h, hsl.s, hsl.l];
            v.extend(hsl.a);
            v
        }),
        ColorType::HWB => hwbvalues(arena, token).map(|hwb| {
            let mut v = vec![hwb.h, hwb.w, hwb.b];
            v.extend(hwb.a);
            v
        }),
        ColorType::DEVICE_CMYK => {
            let components = get_color_components(arena, token)?;
            if components.len() < 4 {
                return None;
            }
            let values: Vec<f64> = components.iter().map(|&c| get_number(arena, c)).collect();
            let alpha = values.get(4).copied();
            return Some(ColorValues { kind, values: values[..4].to_vec(), alpha });
        }
        ColorType::LAB => get_lab_components(arena, token),
        ColorType::LCH => get_lch_components(arena, token),
        ColorType::OKLAB => get_oklab_components(arena, token),
        ColorType::OKLCH => get_oklch_components(arena, token),
        ColorType::JZAZBZ | ColorType::JZCZHZ | ColorType::ICTCP => {
            let components = get_color_components(arena, token)?;
            let percentages = hdr_percentages(kind);
            if components.len() < 3 {
                return None;
            }
            Some(
                components
                    .iter()
                    .enumerate()
                    .map(|(index, &component)| {
                        if index == 2 && kind == ColorType::JZCZHZ {
                            get_angle(arena, component) * 360.0
                        } else {
                            get_number(arena, component)
                                * if index < 3 && arena.data_types.get(component) == EnumToken::PercentageTokenType { percentages[index] } else { 1.0 }
                        }
                    })
                    .collect(),
            )
        }
        ColorType::COLOR => return color_function_values(arena, token),
        _ => None,
    };
    let values = values?;
    let alpha = values.get(3).copied();
    Some(ColorValues { kind, values: first3(&values), alpha })
}

/// the channels of a `color()` color in its color space
fn color_function_values(arena: &AstArena, token: u32) -> Option<ColorValues> {
    let mut components = get_color_components(arena, token)?;
    if components.len() < 4 {
        return None;
    }
    let color_space = components.remove(0);
    let values: Vec<f64> = components.iter().map(|&v| get_number(arena, v)).collect();
    let space = arena.resolve_string(arena.lower_string_id(arena.string_value.get(color_space))).to_string();
    let alpha = values.get(3).copied();
    // the lab and lch color spaces: the channels have the ranges of lab(), oklab(), lch() and oklch()
    if matches!(&*space, "lab" | "oklab" | "lch" | "oklch") {
        let ok = matches!(&*space, "oklab" | "oklch");
        let polar = matches!(&*space, "lch" | "oklch");
        // the value of 100% of each channel: lightness, a / chroma, b
        let scale = |index: usize, percentage: f64| -> f64 {
            values[index] * if arena.data_types.get(components[index]) == EnumToken::PercentageTokenType { percentage } else { 1.0 }
        };
        let kind = if polar {
            if ok { ColorType::OKLCH } else { ColorType::LCH }
        } else if ok {
            ColorType::OKLAB
        } else {
            ColorType::LAB
        };
        return Some(ColorValues {
            kind,
            values: vec![
                scale(0, if ok { 1.0 } else { 100.0 }),
                scale(1, if polar { if ok { 0.4 } else { 150.0 } } else if ok { 0.4 } else { 125.0 }),
                if polar { get_angle(arena, components[2]) * 360.0 } else { scale(2, if ok { 0.4 } else { 125.0 }) },
            ],
            alpha,
        });
    }
    let kind = color_type_of(&space)?;
    if !is_convertible_color_type(kind) {
        return None;
    }
    Some(ColorValues { kind, values: first3(&values), alpha })
}

/// the srgb values of a `color()` color, the alpha is the fourth value
pub fn color2srgbvalues(arena: &AstArena, token: u32) -> Option<Vec<f64>> {
    let color = color_function_values(arena, token)?;
    let mut values = convert_values(color.kind, ColorType::SRGB, &color.values)?;
    values.extend(color.alpha);
    Some(values)
}

/// the color of the channels of a color space
pub fn values_token(arena: &AstArena, to: u8, values: &[f64], alpha: Option<f64>, hdr: bool) -> Option<u32> {
    // the alpha is kept when it is not 1
    let mut with_alpha = values.to_vec();
    if let Some(alpha) = alpha.filter(|&a| a != 1.0) {
        with_alpha.push(alpha);
    }
    let at = |i: usize| values.get(i).copied().unwrap_or(f64::NAN);
    match to {
        ColorType::HEX | ColorType::LIT => {
            let mut hex = String::from("#");
            for i in 0..3 {
                hex.push_str(&hex2(srgb2rgb(at(i))));
            }
            if let Some(alpha) = alpha.filter(|&a| a < 1.0) {
                hex.push_str(&hex2(js_round(255.0 * minmax(alpha, 0.0, 1.0))));
            }
            return Some(hex_token(arena, &hex));
        }
        ColorType::RGB => {
            let mut rgb: Vec<f64> = values.iter().map(|&v| srgb2rgb(v)).collect();
            if let Some(alpha) = alpha.filter(|&a| a != 1.0) {
                rgb.push(alpha);
            }
            return rgb2_rgb_token(arena, &rgb);
        }
        ColorType::HSL => return Some(hsl_token(arena, &with_alpha)),
        ColorType::HWB => return Some(hwb_token(arena, &with_alpha)),
        ColorType::DEVICE_CMYK => return Some(cmyktoken(arena, &with_alpha)),
        ColorType::LAB => return lab_token(arena, &with_alpha),
        ColorType::LCH => return lch_token(arena, &with_alpha),
        ColorType::OKLAB => return oklab_token(arena, &with_alpha),
        ColorType::OKLCH => return oklch_token(arena, &with_alpha),
        _ => {}
    }
    let mut chi: Vec<u32> = values
        .iter()
        .map(|&value| {
            let channel = arena.create_token(EnumToken::NumberTokenType, TokenValue::Num(value), None);
            // a color converted from or to an hdr color space is rendered with more precision, see hdrColorPrecision
            if hdr {
                arena.flags.set(channel, arena.flags.get(channel) | EnumAstNodeStatus::HdrPrecision);
            }
            channel
        })
        .collect();
    if let Some(alpha) = alpha.filter(|&a| a != 1.0) {
        chi.push(arena.create_token(EnumToken::LiteralTokenType, TokenValue::Str("/"), None));
        chi.push(arena.create_token(EnumToken::PercentageTokenType, TokenValue::Num(alpha * 100.0), None));
    }
    let color_space = color_type_name(to);
    let is_color_func = COLOR_FUNC_COLOR_SPACE().contains(&color_space);
    // the color functions: `jzazbz()`, `jzczhz()`, `ictcp()`
    if !is_color_func && !is_hdr_color_type(to) {
        return None;
    }
    Some(if is_color_func || to == ColorType::REC2100_PQ || to == ColorType::REC2100_HLG || to == ColorType::REC2100_LINEAR {
        let mut tokens = vec![arena.create_token(EnumToken::IdenTokenType, TokenValue::Str(color_space), None)];
        tokens.extend(chi);
        arena.create_color("color", ColorType::COLOR, Some(&tokens))
    } else {
        arena.create_color(color_space, to, Some(&chi))
    })
}

/// clamp a value between two bounds
pub fn minmax(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// clamp color values
pub fn clamp(arena: &AstArena, token: u32) -> u32 {
    if arena.color_type.get(token) == ColorType::RGB {
        let mut index = 0;
        let mut t = arena.first_token.get(token);
        while t != 0 {
            let typ = arena.data_types.get(t);
            if !matches!(typ, EnumToken::LiteralTokenType | EnumToken::CommaTokenType | EnumToken::WhitespaceTokenType) {
                let v = arena.numeric_value.get(t);
                if typ == EnumToken::NumberTokenType {
                    arena.numeric_value.set(t, minmax(v, 0.0, if index <= 2 { 255.0 } else { 1.0 }));
                } else if typ == EnumToken::PercentageTokenType {
                    arena.numeric_value.set(t, minmax(v, 0.0, 100.0));
                }
                index += 1;
            }
            t = arena.next_sibling.get(t);
        }
    }
    token
}

/// numeric value of a number, percentage, fraction or `none` token. percentages are divided by 100
pub fn get_number(arena: &AstArena, token: u32) -> f64 {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::IdenTokenType && &*arena.resolve_string(arena.string_value.get(token)) == "none" {
        return 0.0;
    }
    let fraction = arena.get_fraction(token);
    let val = if fraction != 0 {
        arena.numeric_value.get(arena.first_child.get(fraction)) / arena.numeric_value.get(arena.last_child.get(fraction))
    } else {
        arena.numeric_value.get(token)
    };
    if typ == EnumToken::PercentageTokenType {
        val / 100.0
    } else {
        val
    }
}

/// convert an angle to turns
pub fn get_angle(arena: &AstArena, token: u32) -> f64 {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::IdenTokenType && &*arena.resolve_string(arena.string_value.get(token)) == "none" {
        return 0.0;
    }
    let val = get_number(arena, token);
    if typ == EnumToken::AngleTokenType {
        match &*arena.resolve_string(arena.unit.get(token)) {
            "deg" => return val / 360.0,
            "rad" => return val / (2.0 * std::f64::consts::PI),
            "grad" => return val / 400.0,
            "turn" => return val,
            _ => {}
        }
    }
    val / 360.0
}
