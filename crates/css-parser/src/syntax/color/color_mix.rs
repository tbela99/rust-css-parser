//! Port of `src/syntax/color/color-mix.ts`.
//!
//! The mixed values are javascript arrays that may hold `undefined` (`color[3]` of an opaque color): `Option<f64>`.

use super::color::{color_values, get_number, minmax, values_token};
use super::hub::convert_values;
use super::hwb::hwbvalues;
use super::lch::get_lch_components;
use super::oklch::get_oklch_components;
use super::srgb::hslvalues;
use super::utils::color_type::{color_type_of, is_hdr_color};
use super::utils::components::get_color_components;
use crate::ast::arena::{AstArena, TokenValue};
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken};
use crate::parser::utils::text::equals_ignore_case;
use crate::syntax::syntax::{is_polar_colorspace, is_rectangular_orthogonal_colorspace, parse_color};

type JsValues = Vec<Option<f64>>;

fn interpolate_hue(method: &str, mut h1: f64, mut h2: f64) -> (f64, f64) {
    match method {
        "longer" => {
            if h2 - h1 < 180.0 && h2 - h1 > 0.0 {
                h1 += 360.0;
            } else if h2 - h1 <= 0.0 && h2 - h1 > -180.0 {
                h2 += 360.0;
            }
        }
        "increasing" => {
            if h2 < h1 {
                h2 += 360.0;
            }
        }
        "decreasing" => {
            if h2 > h1 {
                h1 += 360.0;
            }
        }
        _ => {
            // shorter
            if h2 - h1 > 180.0 {
                h1 += 360.0;
            } else if h2 - h1 < -180.0 {
                h2 += 360.0;
            }
        }
    }
    (h1, h2)
}

/// `array[i] = value` (the array grows with holes)
fn set(values: &mut JsValues, i: usize, value: Option<f64>) {
    if values.len() <= i {
        values.resize(i + 1, None);
    }
    values[i] = value;
}

fn get(values: &JsValues, i: usize) -> Option<f64> {
    values.get(i).copied().flatten()
}

/// an lch or oklch color without chroma, black or white: its hue is powerless. the converted values are not rounded,
/// they are compared to `epsilon`. `white`: the lightness of white
fn is_achromatic(color: &JsValues, white: f64) -> bool {
    let chroma = get(color, 1).unwrap_or(f64::NAN);
    let lightness = get(color, 0).unwrap_or(f64::NAN);
    let e = crate::syntax::constants::epsilon;
    (-e < chroma && chroma < e) || (-e < lightness && lightness < e) || (white - e < lightness && lightness < white + e)
}

/// the hue of an hsl or hwb color that is gray, black or white is powerless: it is a missing component
fn is_powerless_hue(color_space: &str, color: &JsValues) -> bool {
    let c1 = get(color, 1).unwrap_or(f64::NAN);
    let c2 = get(color, 2).unwrap_or(f64::NAN);
    (color_space == "hsl" && (c1 <= 0.001 || c2 <= 0.001 || c2 >= 99.999)) || (color_space == "hwb" && c1 + c2 >= 99.999)
}

struct Mix {
    color: JsValues,
    alpha: f64,
}

/// compute a color mix
pub fn color_mix(arena: &AstArena, args: &[u32]) -> Option<u32> {
    let typ = |i: usize| args.get(i).map_or(0, |&t| arena.data_types.get(t));
    let s = |i: usize| args.get(i).map_or_else(String::new, |&t| arena.resolve_string(arena.string_value.get(t)).to_string());
    // invalid color or custom color profile
    if args.is_empty() || typ(0) == EnumToken::DashedIdenTokenType {
        return None;
    }
    let mut i = 0usize;
    let mut missing_percentage_count = 0usize;
    let mut total_percentage = 0.0f64;
    let mut left_over_percentage = 0.0f64;
    let mut color_space = String::from("oklab");
    // the hue is interpolated in the polar color spaces only: the third channel of a rectangular color space (the `b`
    // of lab) is not a hue. `color-mix(in lab, red, blue)` was interpolated with the shorter hue
    let mut hue_interpolation_method: Option<String> = None;
    let mut percentages: Vec<Option<f64>> = Vec::new();
    let mut component_values: Vec<JsValues> = Vec::new();
    let mut color_components: Vec<Vec<u32>> = Vec::new();
    let mut colors: Vec<u32> = Vec::new();
    if typ(i) == EnumToken::IdenTokenType {
        let v = s(i);
        i += 1;
        if !equals_ignore_case(&v, "in") {
            return None;
        }
        if typ(i) != EnumToken::IdenTokenType {
            return None;
        }
        if is_rectangular_orthogonal_colorspace(arena, args[i]) {
            color_space = s(i);
            i += 1;
        } else if is_polar_colorspace(arena, args[i]) {
            color_space = s(i);
            i += 1;
            hue_interpolation_method = Some(String::from("shorter"));
            if typ(i) != EnumToken::IdenTokenType && typ(i) != EnumToken::ColorTokenType {
                return None;
            }
            if typ(i) == EnumToken::IdenTokenType && !equals_ignore_case(&s(i), "hue") {
                hue_interpolation_method = Some(s(i));
                i += 1;
                if !matches!(hue_interpolation_method.as_deref(), Some("increasing" | "decreasing" | "longer" | "shorter")) {
                    return None;
                }
                let v = s(i);
                i += 1;
                if !equals_ignore_case(&v, "hue") {
                    return None;
                }
            }
        }
    }
    while i < args.len() {
        let kin = arena.color_type.get(args[i]);
        if typ(i) != EnumToken::ColorTokenType
            || matches!(kin, ColorType::SYS | ColorType::DPSYS | ColorType::NON_STD | ColorType::CUSTOM_COLOR)
            || equals_ignore_case(&s(i), "currentcolor")
        {
            return None;
        }
        // typescript: a `null` list throws when it is read
        color_components.push(get_color_components(arena, args[i]).unwrap_or_default());
        // the colors are converted to the color space of the interpolation through xyz-d65, see convert_values()
        let color = color_values(arena, if typ(i) == EnumToken::IdenTokenType { parse_color(arena, args[i]) } else { args[i] });
        let target = color_type_of(&color_space);
        // device-cmyk() is not allowed in color-mix()
        let color = color.filter(|c| c.kind != ColorType::DEVICE_CMYK)?;
        let mut values = convert_values(color.kind, target?, &color.values)?;
        if let Some(alpha) = color.alpha.filter(|&a| a != 1.0) {
            values.push(alpha);
        }
        colors.push(process_powerless_components(arena, args[i]));
        component_values.push(values.into_iter().map(Some).collect());
        i += 1;
        if i >= args.len() {
            missing_percentage_count += 1;
            percentages.push(None);
            break;
        }
        if typ(i) == EnumToken::ColorTokenType {
            percentages.push(None);
            missing_percentage_count += 1;
            continue;
        }
        if typ(i) == EnumToken::PercentageTokenType || (typ(i) == EnumToken::NumberTokenType && arena.numeric_value.get(args[i]) == 0.0) {
            if arena.numeric_value.get(args[i]) < 0.0 {
                return None;
            }
            let p = minmax(get_number(arena, args[i]), 0.0, 1.0);
            i += 1;
            percentages.push(Some(p));
            total_percentage += p;
        }
    }
    // no color: `color-mix(in srgb)`
    if colors.is_empty() {
        return None;
    }
    // normalize percentages
    if missing_percentage_count > 0 {
        let normalized = if total_percentage > 1.0 { 0.0 } else { 1.0 - total_percentage };
        for p in percentages.iter_mut() {
            if p.is_none() {
                *p = Some(normalized / missing_percentage_count as f64);
            }
        }
        total_percentage = percentages.iter().map(|p| p.unwrap_or(f64::NAN)).sum();
    }
    if total_percentage != 1.0 {
        if total_percentage < 1.0 {
            left_over_percentage = 1.0 - total_percentage;
        }
        let perc = if total_percentage == 0.0 { 1.0 } else { total_percentage };
        // scale down percentages
        for p in percentages.iter_mut() {
            *p = Some(p.unwrap_or(f64::NAN) / perc);
        }
    }
    let is_lch_or_oklch = color_space == "lch" || color_space == "oklch";
    let mut stack: Vec<Mix> = (0..component_values.len())
        .rev()
        .map(|i| Mix { color: component_values[i].clone(), alpha: percentages.get(i).copied().flatten().unwrap_or(f64::NAN) })
        .collect();
    let comp = |ci: usize, idx: usize| color_components.get(ci).and_then(|c| c.get(idx)).copied();
    let is_none_iden = |t: Option<u32>| {
        t.is_some_and(|t| arena.data_types.get(t) == EnumToken::IdenTokenType && &*arena.resolve_string(arena.string_value.get(t)) == "none")
    };
    let powerless = |t: Option<u32>| t.map_or(0, |t| arena.flags.get(t)) & EnumAstNodeStatus::PowerlessColorComponent != 0;
    let l_max = |color: u32| if arena.color_type.get(color) == ColorType::LCH { 100.0 } else { 1.0 };
    let mut current_index = 0usize;
    let mut offset1 = if arena.color_type.get(colors[0]) == ColorType::COLOR { 1 } else { 0 };
    if comp(0, offset1 + 3).is_some() && is_none_iden(comp(0, offset1 + 3)) && color_components.get(1).is_some_and(|c| c.len() == offset1 + 4) {
        // fix powerless alpha for last color if previous color has alpha
        let n = stack.len();
        let v = get(&stack[n - 2].color, 3);
        set(&mut stack[n - 1].color, 3, v);
    }
    if stack.len() > 1 {
        let n = stack.len();
        // powerless hue for lch spaces
        if (get(&stack[n - 1].color, 0) == Some(0.0) && is_none_iden(comp(0, offset1))) || powerless(comp(0, 0)) || is_powerless_hue(&color_space, &stack[n - 1].color) {
            let v = get(&stack[n - 2].color, 0);
            set(&mut stack[n - 1].color, 0, v);
        }
        if (get(&stack[n - 1].color, 1) == Some(0.0) && is_none_iden(comp(0, offset1 + 1))) || powerless(comp(0, 1)) {
            let v = get(&stack[n - 2].color, 1);
            set(&mut stack[n - 1].color, 1, v);
        }
        let last = &stack[n - 1].color;
        if (get(last, 2) == Some(0.0) && is_none_iden(comp(0, offset1 + 2)))
            || powerless(comp(0, 2))
            || (is_lch_or_oklch && is_achromatic(last, l_max(colors[0])))
        {
            let v = get(&stack[n - 2].color, 2);
            set(&mut stack[n - 1].color, 2, v);
        }
    }
    while stack.len() > 1 {
        let mut r1 = stack.pop().unwrap();
        let mut r2 = stack.pop().unwrap();
        current_index += 1;
        let color = colors.get(current_index).copied().unwrap_or(0);
        offset1 = if arena.color_type.get(color) == ColorType::COLOR { 1 } else { 0 };
        let ci = current_index;
        // r2 powerless alpha
        if comp(ci, offset1 + 3).is_some() && is_none_iden(comp(ci, offset1 + 3)) {
            set(&mut r2.color, 3, get(&r1.color, 3));
        }
        // powerless hue for lch spaces
        if (get(&r2.color, 0) == Some(0.0) && is_none_iden(comp(ci, offset1))) || powerless(comp(ci, offset1)) || is_powerless_hue(&color_space, &r2.color) {
            set(&mut r2.color, 0, get(&r1.color, 0));
        }
        if (get(&r2.color, 1) == Some(0.0) && is_none_iden(comp(ci, offset1 + 1))) || powerless(comp(ci, offset1 + 1)) {
            set(&mut r2.color, 1, get(&r1.color, 1));
        }
        if (get(&r2.color, 2) == Some(0.0) && is_none_iden(comp(ci, offset1 + 2)))
            || powerless(comp(ci, offset1 + 2))
            || (is_lch_or_oklch && is_achromatic(&r2.color, l_max(color)))
        {
            set(&mut r2.color, 2, get(&r1.color, 2));
        }
        if let Some(hue_interpolation_method) = &hue_interpolation_method {
            // the hue is in degrees
            let hue_index = if color_space == "hwb" || color_space == "hsl" { 0 } else { 2 };
            let (h1, h2) = interpolate_hue(
                hue_interpolation_method,
                get(&r1.color, hue_index).unwrap_or(f64::NAN),
                get(&r2.color, hue_index).unwrap_or(f64::NAN),
            );
            set(&mut r1.color, hue_index, Some(h1));
            set(&mut r2.color, hue_index, Some(h2));
        }
        let mult1 = get(&r1.color, 3).unwrap_or(1.0);
        let mult2 = get(&r2.color, 3).unwrap_or(1.0);
        let mult = mult1 * r1.alpha + mult2 * r2.alpha;
        let c = |m: &Mix, i: usize, k: f64| get(&m.color, i).unwrap_or(f64::NAN) * k * m.alpha;
        let mixed = [c(&r1, 0, mult1) + c(&r2, 0, mult2), c(&r1, 1, mult1) + c(&r2, 1, mult2), c(&r1, 2, mult1) + c(&r2, 2, mult2)];
        stack.push(if mult == 0.0 {
            Mix { color: vec![Some(0.0), Some(0.0), Some(0.0), Some(0.0)], alpha: 0.0 }
        } else {
            Mix { color: vec![Some(mixed[0] / mult), Some(mixed[1] / mult), Some(mixed[2] / mult)], alpha: mult }
        });
    }
    let result = stack.pop()?;
    let mut values: Vec<f64> = (0..3).map(|i| get(&result.color, i).unwrap_or(f64::NAN)).collect();
    let alpha = result.alpha * (1.0 - left_over_percentage);
    if alpha != 1.0 {
        values.push(alpha);
    }
    let number = |v: f64| arena.create_token(EnumToken::NumberTokenType, TokenValue::Num(v), None);
    match color_space.as_str() {
        // the xyz colors are not converted to lch: the hdr colors would lose information, see convert_color()
        "xyz" | "xyz-d65" | "xyz-d50" => values_token(
            arena,
            if color_space == "xyz-d50" { ColorType::XYZ_D50 } else { ColorType::XYZ_D65 },
            &values[..3],
            values.get(3).copied(),
            colors.iter().any(|&color| is_hdr_color(arena, color)),
        ),
        "srgb" | "srgb-linear" | "a98-rgb" | "rec2020" | "display-p3" | "display-p3-linear" | "prophoto-rgb" => {
            let mut chi = vec![arena.create_token(EnumToken::IdenTokenType, TokenValue::Str(&color_space), None)];
            chi.extend(values.iter().map(|&v| number(v)));
            let color = arena.create_color("color", ColorType::COLOR, Some(&chi));
            arena.set_unit_string(color, Some("col"));
            Some(color)
        }
        "hsl" | "hwb" | "lab" | "lch" | "oklab" | "oklch" => {
            if color_space == "hsl" || color_space == "hwb" {
                values[0] = ((values[0] % 360.0) + 360.0) % 360.0;
            } else if color_space == "lch" || color_space == "oklch" {
                if values[2] < 0.0 {
                    values[2] += 360.0;
                } else if values[2] > 360.0 {
                    values[2] %= 360.0;
                }
            }
            let components: Vec<u32> = values.iter().map(|&v| number(v)).collect();
            if color_space == "hsl" {
                arena.data_types.set(components[0], EnumToken::AngleTokenType);
                arena.set_unit_string(components[0], Some("deg"));
                arena.data_types.set(components[1], EnumToken::PercentageTokenType);
                arena.data_types.set(components[2], EnumToken::PercentageTokenType);
            }
            let kin = color_type_of(&color_space).unwrap_or(ColorType::NONE);
            Some(arena.create_color(&color_space, kin, Some(&components)))
        }
        _ => None,
    }
}

fn process_powerless_components(arena: &AstArena, color: u32) -> u32 {
    let kin = arena.color_type.get(color);
    match kin {
        ColorType::LCH | ColorType::OKLCH => {
            let values = if kin == ColorType::LCH { get_lch_components(arena, color) } else { get_oklch_components(arena, color) };
            let components = get_color_components(arena, color);
            let (Some(mut values), Some(components)) = (values, components) else {
                return color;
            };
            if values.len() < 3 {
                return color;
            }
            let max = if kin == ColorType::LCH { 100.0 } else { 1.0 };
            // https://www.w3.org/TR/css-color-4/#specifying-lab-lch
            let epsilon = if kin == ColorType::LCH { 0.0015 } else { 0.000004 };
            let none = |t: u32| arena.reset_token(t, EnumToken::IdenTokenType, TokenValue::Str("none"), None);
            let flag = |t: u32| arena.flags.set(t, arena.flags.get(t) | EnumAstNodeStatus::PowerlessColorComponent);
            if values[0] < epsilon || (max - epsilon < values[0] && values[0] < max + epsilon) {
                arena.reset_token(components[0], EnumToken::NumberTokenType, TokenValue::Num(if values[0] < epsilon { 0.0 } else { max }), None);
                none(components[1]);
                none(components[2]);
                flag(components[1]);
                flag(components[2]);
            } else if values[1] < epsilon {
                values[1] = 0.0;
                arena.reset_token(components[1], EnumToken::NumberTokenType, TokenValue::Num(0.0), None);
                none(components[2]);
                flag(components[2]);
            }
        }
        ColorType::HSL | ColorType::HWB => {
            // `Object.values(hslvalues() ?? {})`
            let values: Vec<f64> = if kin == ColorType::HSL {
                hslvalues(arena, color).map_or_else(Vec::new, |v| [Some(v.h), Some(v.s), Some(v.l), v.a].into_iter().flatten().collect())
            } else {
                hwbvalues(arena, color).map_or_else(Vec::new, |v| [Some(v.h), Some(v.w), Some(v.b), v.a].into_iter().flatten().collect())
            };
            let Some(components) = get_color_components(arena, color) else {
                return color;
            };
            if values.len() < 3 {
                return color;
            }
            // https://www.w3.org/TR/css-color-4/#the-hsl-notation
            if (kin == ColorType::HSL && values[1] <= 0.001) || (kin == ColorType::HWB && values[1] + values[2] >= 99.999) {
                arena.reset_token(components[0], EnumToken::IdenTokenType, TokenValue::Str("none"), None);
                arena.flags.set(components[0], arena.flags.get(components[0]) | EnumAstNodeStatus::PowerlessColorComponent);
            }
        }
        _ => {}
    }
    color
}
