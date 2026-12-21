//! Port of `src/syntax/syntax.ts`.

use crate::ast::arena::{AstArena, TokenField, TokenValue};
use crate::ast::strings::StringFlag;
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken, WalkerOptionEnum};
use crate::ast::walk::{ValueWalker, WalkerValueOptions, WalkerValueResult};
use crate::parser::utils::angle::to_degrees;
use crate::parser::utils::text::{equals_ignore_case, lowercase};
use crate::syntax::color::utils::colorspace::get_color_space;
use crate::syntax::color::utils::components::get_color_components;
use crate::syntax::color::utils::distance::is_ok_lab_close;
use crate::syntax::color::utils::validate::{
    check_color_arguments, check_color_mix_item, has_checked_arguments, has_wild_card, invalid_color_at,
    ColorStatus,
};
use crate::syntax::constants::{
    anglePrecision, colorPrecision, hdrColorPrecision, color_name_to_hex, epsilon, is_substitution_type, non_standard_colors, validation_units, COLORS_FUNC,
    COLOR_FUNC_COLOR_SPACE, DEPRECATED_SYSTEM_COLORS, SYSTEM_COLORS, is_color_function_name, rectangular_color_spaces,
    CONVERTIBLE_COLOR_SPACES,
};
use crate::syntax::color::utils::color_type::is_hdr_color;
use crate::types::ErrorDescription;
use crate::utils::number::{js_number_to_string, js_round};
use crate::validation::match_::trim_array;
use crate::validation::utils::list::split_token_list_comma;
use std::cell::RefCell;
use crate::utils::fx::HashMap;

const REVERSE_SOLIDUS: u32 = 0x5c;

/// the units of `<flex>`
pub const FLEX_UNITS: [&str; 1] = ["fr"];
/// the units of `<frequency>`
pub const FREQUENCY_UNITS: [&str; 2] = ["Hz", "kHz"];
/// the units of `<time>`
pub const TIME_UNITS: [&str; 2] = ["ms", "s"];
/// the units of `<angle>`
pub const ANGLE_UNITS: [&str; 4] = ["rad", "turn", "deg", "grad"];
/// the units of `<resolution>`
pub const RESOLUTION_UNITS: [&str; 4] = ["dpi", "dpcm", "dppx", "x"];
/// the units of `<length>`
pub const DIMENSION_UNITS: [&str; 49] = ["cap", "ch", "cm", "cqb", "cqh", "cqi", "cqmax", "cqmin", "cqw", "dvb", "dvh", "dvi", "dvmax", "dvmin", "dvw", "em", "ex", "ic", "in", "lh", "lvb", "lvh", "lvi", "lvmax", "lvmin", "lvw", "mm", "pc", "pt", "px", "Q", "rcap", "rch", "rem", "rex", "ric", "rlh", "svb", "svh", "svi", "svmax", "svmin", "svw", "vb", "vh", "vi", "vmax", "vmin", "vw"];

/// the vendor prefixed aliases of the standard pseudo classes, pseudo elements, properties, values and functions:
/// `::-moz-selection` is `::selection`, `-webkit-box-orient` is `flex-direction`. maintained in
/// scripts/local-patch.json (`pseudoAliases`), copied by the syntax update script (`pseudoAliasMap`)
pub fn pseudo_alias_map(name: &str) -> Option<&'static str> {
    crate::syntax::constants::constants().pseudo_aliases.get(name).copied()
}

/// `renamedStandardProperties`
pub fn renamed_standard_properties(name: &str) -> Option<&'static str> {
    match name {
        "color-adjust" => Some("print-color-adjust"),
        "font-stretch" => Some("font-width"),
        "grid-column-gap" => Some("column-gap"),
        "grid-gap" => Some("gap"),
        "grid-row-gap" => Some("row-gap"),
        "word-wrap" => Some("overflow-wrap"),
        _ => None,
    }
}

/// `legacyFlexboxValues`: the keywords of the properties of the 2009 flexbox syntax that are renamed, without their vendor
/// prefix: `-webkit-box-pack: justify` is `justify-content: space-between`. the standard properties are the aliases of
/// [`pseudo_alias_map`]. the other keywords are the same: the inner option is none. none when the property is not one of
/// them
pub fn legacy_flexbox_value(property: &str, value: &str) -> Option<Option<&'static str>> {
    Some(match property {
        "box-align" => match value {
            "start" => Some("flex-start"),
            "end" => Some("flex-end"),
            _ => None,
        },
        "box-pack" => match value {
            "start" => Some("flex-start"),
            "end" => Some("flex-end"),
            "justify" => Some("space-between"),
            "distribute" => Some("space-around"),
            _ => None,
        },
        "box-orient" => match value {
            "horizontal" | "inline-axis" => Some("row"),
            "vertical" | "block-axis" => Some("column"),
            _ => None,
        },
        "box-direction" => match value {
            "normal" => Some("row"),
            "reverse" => Some("row-reverse"),
            _ => None,
        },
        "box-lines" => match value {
            "single" => Some("nowrap"),
            "multiple" => Some("wrap"),
            _ => None,
        },
        "box-flex" | "box-ordinal-group" => None,
        _ => return None,
    })
}

/// `renamedPrefixedProperties`: the flexbox properties of Internet Explorer 10, the standard property and the renamed
/// keywords (`-ms-flex-pack: justify` is `justify-content: space-between`, the other keywords are the same). the
/// declaration is renamed when its renamed value matches the syntax of the standard property, see parse_declaration()
pub fn renamed_prefixed_properties(name: &str) -> Option<(&'static str, fn(&str) -> Option<&'static str>)> {
    fn flex_align(value: &str) -> Option<&'static str> {
        match value {
            "start" => Some("flex-start"),
            "end" => Some("flex-end"),
            _ => None,
        }
    }
    fn flex_pack(value: &str) -> Option<&'static str> {
        match value {
            "start" => Some("flex-start"),
            "end" => Some("flex-end"),
            "justify" => Some("space-between"),
            "distribute" => Some("space-around"),
            _ => None,
        }
    }
    match name {
        "-ms-flex-align" => Some(("align-items", flex_align)),
        "-ms-flex-item-align" => Some(("align-self", flex_align)),
        "-ms-flex-line-pack" => Some(("align-content", flex_pack)),
        "-ms-flex-pack" => Some(("justify-content", flex_pack)),
        _ => None,
    }
}

/// true if a unit is known, ignoring the case: `px`, `PX`, `dB`, `cqw`: the units of the syntax definitions
/// (`validation_units`) and the units of the dimension tokens (lengths, angles, times, frequencies, resolutions, flex).
/// a declaration whose value contains a dimension with an unknown unit is unknown (`width: 10foo`): it is preserved in
/// lenient mode, it is rejected otherwise
pub fn is_known_unit(unit: &str) -> bool {
    thread_local! {
        static KNOWN_UNITS: crate::utils::fx::HashSet<String> = validation_units()
            .iter()
            .map(|u| u.as_str())
            .chain(DIMENSION_UNITS)
            .chain(ANGLE_UNITS)
            .chain(TIME_UNITS)
            .chain(FREQUENCY_UNITS)
            .chain(RESOLUTION_UNITS)
            .chain(FLEX_UNITS)
            .map(|u| u.to_lowercase())
            .collect();
    }
    KNOWN_UNITS.with(|units| units.contains(&*lowercase(unit)))
}

/// the first dimension whose unit is not known (see [`is_known_unit`]) in the tokens and in the tokens they contain, 0
/// if there is none. the user defined units (`10--a`) are not unknown. the result is computed once per unit
pub fn find_unknown_unit(arena: &AstArena, tokens: &[u32]) -> u32 {
    for &token in tokens {
        let found = find_unknown_unit_token(arena, token);
        if found != 0 {
            return found;
        }
    }
    0
}

/// see [`find_unknown_unit`]
fn find_unknown_unit_token(arena: &AstArena, token: u32) -> u32 {
    if arena.data_types.get(token) == EnumToken::DimensionTokenType && arena.unit.get(token) != 0 {
        let known = arena.string_derived(arena.unit.get(token), crate::ast::strings::StringDerived::KnownUnit, |id| {
            is_known_unit(&arena.resolve_string(id))
        });
        if !known {
            return token;
        }
    }
    let mut child = arena.first_token.get(token);
    while child != 0 {
        let found = find_unknown_unit_token(arena, child);
        if found != 0 {
            return found;
        }
        child = arena.next_sibling.get(child);
    }
    // the tokens of the structured fields (`l`, `r` of an expression, a media feature) and the child tokens, see
    // AstArena::sub_tokens(). the children of an ast node are nodes
    if arena.flags.get(token) & EnumAstNodeStatus::HasChildren == 0 {
        let mut child = arena.first_child.get(token);
        while child != 0 {
            let found = if arena.data_types.get(child) == EnumToken::ListTokenType {
                find_unknown_unit(arena, &arena.tokens(child))
            } else {
                find_unknown_unit_token(arena, child)
            };
            if found != 0 {
                return found;
            }
            child = arena.next_sibling.get(child);
        }
    }
    0
}

fn unit_in(units: &[&str], unit: &str) -> bool {
    units.iter().any(|u| u.eq_ignore_ascii_case(unit))
}

/// true if the unit is a length unit
pub fn is_length_unit(unit: &str) -> bool {
    unit_in(&DIMENSION_UNITS, unit)
}

/// true if the unit is a resolution unit
pub fn is_resolution_unit(unit: &str) -> bool {
    unit_in(&RESOLUTION_UNITS, unit)
}

/// true if the unit is an angle unit
pub fn is_angle_unit(unit: &str) -> bool {
    unit_in(&ANGLE_UNITS, unit)
}

/// true if the unit is a time unit
pub fn is_time_unit(unit: &str) -> bool {
    unit_in(&TIME_UNITS, unit)
}

/// true if the unit is a frequency unit
pub fn is_frequency_unit(unit: &str) -> bool {
    unit_in(&FREQUENCY_UNITS, unit)
}

/// true if the unit is a flex unit
pub fn is_flex_unit(unit: &str) -> bool {
    unit_in(&FLEX_UNITS, unit)
}

fn unit_test(arena: &AstArena, dimension: u32, test: fn(&str) -> bool) -> bool {
    arena.unit.get(dimension) != 0 && arena.with_string(arena.unit.get(dimension), test)
}

/// true if the unit is a length unit
pub fn is_length(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_length_unit)
}

/// true if the unit is a resolution unit
pub fn is_resolution(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_resolution_unit)
}

/// true if the unit is an angle unit
pub fn is_angle(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_angle_unit)
}

/// true if the unit is a time unit
pub fn is_time(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_time_unit)
}

/// true if the unit is a frequency unit
pub fn is_frequency(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_frequency_unit)
}

/// true if the unit is a flex unit
pub fn is_flex(arena: &AstArena, dimension: u32) -> bool {
    unit_test(arena, dimension, is_flex_unit)
}

fn rebuild_stops(arena: &AstArena, stops: &mut Vec<u32>, parts: &[Vec<u32>]) {
    stops.clear();
    for part in parts {
        if !stops.is_empty() {
            stops.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
        }
        stops.extend_from_slice(part);
    }
}

/// reduce color stops
pub fn reduce_color_stops(arena: &AstArena, stops: &mut Vec<u32>) {
    let mut parts = split_token_list_comma(arena, stops);
    let n = if parts.len() == 1 { 1.0 } else { (parts.len() - 1) as f64 };
    let mut k: f64 = -1.0;
    let mut updated = false;
    let mut i: isize = 0;
    while (i as usize) < parts.len() {
        let iu = i as usize;
        k += 1.0;
        if parts[iu].len() != 3 {
            i += 1;
            continue;
        }
        if iu > 0 && is_ok_lab_close(arena, parts[iu - 1][0], parts[iu][0]) {
            if parts[iu - 1].len() == 1 {
                let ws = arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None);
                let pc = arena.create_token(EnumToken::PercentageTokenType, TokenValue::Num(((k - 1.0) * 100.0) / n), None);
                parts[iu - 1].push(ws);
                parts[iu - 1].push(pc);
            }
            let tail: Vec<u32> = parts[iu][1..].to_vec();
            parts[iu - 1].extend(tail);
            parts.remove(iu);
            updated = true;
            continue;
        }
        for j in 0..parts[iu].len() {
            let t = parts[iu][j];
            let typ = arena.data_types.get(t);
            if (typ == EnumToken::LengthTokenType && arena.numeric_value.get(t) == 0.0)
                || typ == EnumToken::NumberTokenType
                || typ == EnumToken::PercentageTokenType
            {
                if arena.numeric_value.get(t) == (k * 100.0) / n {
                    parts[iu].truncate(j);
                    trim_array(arena, &mut parts[iu]);
                    updated = true;
                    break;
                }
            }
        }
        i += 1;
    }
    if updated {
        rebuild_stops(arena, stops, &parts);
    }
}

/// reduce background-position values
pub fn reducegradient_background_position(arena: &AstArena, positions: &mut Vec<u32>, position: &str) {
    let pc = |v: f64| arena.create_token(EnumToken::PercentageTokenType, TokenValue::Num(v), None);
    let ws = || arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None);
    let iden = |v: &str| arena.create_token(EnumToken::IdenTokenType, TokenValue::Str(v), None);
    let replace: Option<Vec<u32>> = match position {
        "50%" | "50% 50%" | "center" | "center center" => Some(vec![]),
        "0% 50%" | "0 50%" | "left" | "left center" | "center left" => Some(vec![pc(0.0)]),
        "50% 0%" | "50% 0" | "top center" | "center top" => Some(vec![iden("top")]),
        "bottom center" | "center bottom" | "bottom" | "50% 100%" => Some(vec![iden("bottom")]),
        "right center" | "center right" | "100% 50%" | "right" => Some(vec![pc(100.0)]),
        "bottom left" | "left bottom" => Some(vec![pc(0.0), ws(), pc(100.0)]),
        "bottom right" | "right bottom" => Some(vec![pc(100.0), ws(), pc(100.0)]),
        "top left" | "left top" => Some(vec![pc(0.0), ws(), pc(0.0)]),
        "top right" | "right top" => Some(vec![pc(100.0), ws(), pc(0.0)]),
        _ => None,
    };
    if let Some(replace) = replace {
        *positions = replace;
    }
}

/// reduce conic-gradient color stops
pub fn reduce_conic_color_stops(arena: &AstArena, stops: &mut Vec<u32>) {
    let mut parts = split_token_list_comma(arena, stops);
    let n = if parts.len() == 1 { 1.0 } else { (parts.len() - 1) as f64 };
    let mut k: f64 = -1.0;
    let mut updated = false;
    let mut i: usize = 0;
    while i < parts.len() {
        k += 1.0;
        if parts[i].len() != 3 {
            i += 1;
            continue;
        }
        if i > 0 && is_ok_lab_close(arena, parts[i - 1][0], parts[i][0]) {
            if parts[i - 1].len() == 1 {
                let ws = arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None);
                let an = arena.create_token(EnumToken::AngleTokenType, TokenValue::Num(((k - 1.0) * 100.0) / n), Some("deg"));
                parts[i - 1].push(ws);
                parts[i - 1].push(an);
            }
            let tail: Vec<u32> = parts[i][1..].to_vec();
            parts[i - 1].extend(tail);
            parts.remove(i);
            updated = true;
            continue;
        }
        for j in 0..parts[i].len() {
            let t = parts[i][j];
            let typ = arena.data_types.get(t);
            if (typ == EnumToken::NumberTokenType && arena.numeric_value.get(t) == 0.0) || typ == EnumToken::AngleTokenType {
                if arena.numeric_value.get(to_degrees(arena, t)) == (k * 360.0) / n {
                    parts[i].truncate(j);
                    trim_array(arena, &mut parts[i]);
                    updated = true;
                    break;
                }
            }
        }
        i += 1;
    }
    if updated {
        rebuild_stops(arena, stops, &parts);
    }
}

/// is rectangular orthogonal colorspace
pub fn is_rectangular_orthogonal_colorspace(arena: &AstArena, token: u32) -> bool {
    // `<rectangular-color-space>`: the rec2100 color spaces of `color()` are not interpolation color spaces
    arena.data_types.get(token) == EnumToken::IdenTokenType
        && arena.with_string(arena.string_value.get(token), |v| rectangular_color_spaces().iter().any(|t| equals_ignore_case(t, v)))
}

/// is polar colorspace
pub fn is_polar_colorspace(arena: &AstArena, token: u32) -> bool {
    arena.data_types.get(token) == EnumToken::IdenTokenType
        && arena.with_string(arena.string_value.get(token), |v| ["hsl", "hwb", "lch", "oklch"].iter().any(|t| equals_ignore_case(t, v)))
}

/// is ident color
pub fn is_ident_color(arena: &AstArena, token: u32) -> bool {
    let kin = arena.color_type.get(token);
    arena.data_types.get(token) == EnumToken::ColorTokenType
        && kin != ColorType::NONE
        && [ColorType::SYS, ColorType::DPSYS, ColorType::LIT].contains(&kin)
        && arena.with_string(arena.string_value.get(token), is_ident)
}

/// true if the identifier is a color: a system color, a named color, `currentcolor` or `transparent`
pub fn is_color_name(str: &str) -> bool {
    let val = lowercase(str);
    let val: &str = &val;
    if SYSTEM_COLORS.contains(&val) || DEPRECATED_SYSTEM_COLORS.contains(&val) || non_standard_colors().contains(val) {
        return true;
    }
    color_name_to_hex(val).is_some() || val == "currentcolor" || val == "transparent"
}

/// color function arguments of the given types
fn filter_children(arena: &AstArena, token: u32, types: &[u8]) -> Vec<u32> {
    arena.token_iter(token).filter(|&t| types.contains(&arena.data_types.get(t))).collect()
}

const COLOR_KEYWORDS: [&str; 9] = ["in", "hue", "from", "alpha", "none", "shorter", "longer", "increasing", "decreasing"];

/// `typeof Math[val.toUpperCase()] === "number"`: the `Math` constants
fn is_math_constant(val: &str) -> bool {
    matches!(val.to_uppercase().as_str(), "E" | "LN10" | "LN2" | "LOG10E" | "LOG2E" | "PI" | "SQRT1_2" | "SQRT2")
}

/// `color_space` is a string of channel names (one character each)
/// `ColorType[name.replace('-', '_').toUpperCase()]`: the name is converted in a buffer on the stack
fn color_type_of(name: &str) -> u8 {
    let mut buffer = [0u8; 32];
    if name.len() > buffer.len() || !name.is_ascii() {
        return ColorType::value(&name.replace('-', "_").to_uppercase()).unwrap_or(0);
    }
    for (i, b) in name.bytes().enumerate() {
        buffer[i] = if b == b'-' { b'_' } else { b.to_ascii_uppercase() };
    }
    // SAFETY: ascii
    ColorType::value(unsafe { std::str::from_utf8_unchecked(&buffer[..name.len()]) }).unwrap_or(0)
}

fn unexpected_constant(val: &str, color_space: &str) -> bool {
    !is_math_constant(val)
        && !COLOR_KEYWORDS.contains(&val)
        && !COLORS_FUNC().contains(&val)
        && !(val.chars().count() == 1 && color_space.contains(val))
        && !COLOR_FUNC_COLOR_SPACE().contains(&val)
}

fn push_error(errors: &mut Option<&mut Vec<ErrorDescription>>, message: String, node: u32) {
    if let Some(errors) = errors.as_deref_mut() {
        errors.push(ErrorDescription::drop(message).with_node(node));
    }
}

/// true if the token is a valid color that can be converted by `convert_color()`. a color that is valid but cannot be
/// converted (`rgb(var(--a) 0 0)`, `rgb(from currentcolor r g b)`) is not a color for this function, see
/// [`is_valid_color`] and [`get_color_status`]
pub fn is_color(arena: &AstArena, token: u32, errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    get_color_status(arena, token, errors, false) == ColorStatus::Convertible
}

/// true if the token is a valid color, whether it can be converted or not: `rgb(var(--a) 0 0)`, `rgb(from currentcolor
/// r g b)`, see [`get_color_status`]
pub fn is_valid_color(arena: &AstArena, token: u32, errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    get_color_status(arena, token, errors, false) >= ColorStatus::Valid
}

/// validate a color:
/// - `ColorStatus::Invalid`: the arguments of the color are invalid (see `check_color_arguments()`): the color is marked
///   with the flag `EnumAstNodeStatus::ValidationFailed`, the declaration that contains it is invalid
/// - `ColorStatus::NotColor`: the token is not a color
/// - `ColorStatus::Valid`: the color is valid, it cannot be converted: it contains a wildcard function, or it is a
///   relative color whose origin cannot be converted, see `is_convertible`
/// - `ColorStatus::Convertible`: the color is valid, it can be converted by `convert_color()`
///
/// the arguments of a color are checked when it is parsed (`check_arguments`), the result is kept in the flag
/// `EnumAstNodeStatus::ValidationFailed`: the colors created by the library (the result of a conversion) write the alpha
/// after the channels without a `/`, their arguments are not checked
pub fn get_color_status(arena: &AstArena, token: u32, mut errors: Option<&mut Vec<ErrorDescription>>, check_arguments: bool) -> ColorStatus {
    let typ = arena.data_types.get(token);
    // var(), env(), if(), attr(), --fn(): the value is substituted
    if is_substitution_type(typ) {
        return ColorStatus::Valid;
    }
    // the arguments of the color are invalid, see check_color_arguments()
    if arena.flags.get(token) & EnumAstNodeStatus::ValidationFailed != 0 {
        return ColorStatus::Invalid;
    }
    if check_arguments
        && (typ == EnumToken::FunctionTokenType
            || (typ == EnumToken::ColorTokenType
                && !matches!(
                    arena.color_type.get(token),
                    ColorType::HEX | ColorType::LIT | ColorType::SYS | ColorType::DPSYS | ColorType::NON_STD
                )))
        && arena.string_value.get(token) != 0
    {
        let raw = arena.resolve_string(arena.string_value.get(token));
        let name = lowercase(&raw);
        // a color that contains an invalid color is invalid: `color-mix(in srgb, red, rgb(1 2))`
        if let Some(child) = arena.token_iter(token).find(|&child| {
            arena.data_types.get(child) == EnumToken::ColorTokenType && arena.flags.get(child) & EnumAstNodeStatus::ValidationFailed != 0
        }) {
            invalid_color_at(arena, token, format!("invalid color in {}()", name), errors, Some(child));
            return ColorStatus::Invalid;
        }
        // rgb(), rgba(), hsl(), hsla(), hwb(), lab(), lch(), oklab(), oklch(), device-cmyk() and color(): the commas,
        // the number and the type of the arguments. `rgb()` has no argument
        if has_checked_arguments(&name)
            && !check_color_arguments(arena, token, &name, &|t| is_valid_color(arena, t, None), errors.as_deref_mut())
        {
            return ColorStatus::Invalid;
        }
        // the items of color-mix(): a color and an optional percentage
        if name == "color-mix" && !check_color_mix_items(arena, token, errors.as_deref_mut()) {
            return ColorStatus::Invalid;
        }
    }
    if !is_color_syntax(arena, token, errors) {
        return ColorStatus::NotColor;
    }
    if is_convertible(arena, token) {
        ColorStatus::Convertible
    } else {
        ColorStatus::Valid
    }
}

/// the tokens of a function, without whitespace and comments, in a pooled buffer
fn significant_children(arena: &AstArena, token: u32) -> crate::utils::pool::PooledVec {
    let mut children = crate::utils::pool::PooledVec::new();
    children.extend(
        arena
            .token_iter(token)
            .filter(|&t| !matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)),
    );
    children
}

/// true if the token is the identifier `name`, ignoring the case
fn is_ident_named(arena: &AstArena, token: u32, name: &str) -> bool {
    arena.data_types.get(token) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), name)
}

/// check the items of color-mix(), see `check_color_mix_item()`. the first item may be the interpolation method
/// (`in srgb`), it is checked by [`is_color_syntax`]
fn check_color_mix_items(arena: &AstArena, token: u32, mut errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    let mut items: Vec<Vec<u32>> = vec![Vec::new()];
    for t in arena.token_iter(token) {
        match arena.data_types.get(t) {
            EnumToken::CommaTokenType => items.push(Vec::new()),
            EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType => {}
            _ => items.last_mut().unwrap().push(t),
        }
    }
    for (i, item) in items.iter().enumerate() {
        if i == 0 && !item.is_empty() && is_ident_named(arena, item[0], "in") {
            continue;
        }
        if !check_color_mix_item(arena, token, item, &|t| is_valid_color(arena, t, None), errors.as_deref_mut()) {
            return false;
        }
    }
    true
}

/// true if a valid color can be converted by `convert_color()`. a color that contains a wildcard function
/// (`rgb(var(--a) 0 0)`), a relative color whose origin cannot be converted (`rgb(from currentcolor r g b)`), a
/// `color-mix()` whose colors cannot be converted or whose percentage precedes a color, a color in a custom color space
/// (`color(--custom 1 2 3)`) cannot be converted
fn is_convertible(arena: &AstArena, token: u32) -> bool {
    let typ = arena.data_types.get(token);
    // named colors, hex colors, system colors
    if typ == EnumToken::IdenTokenType || (typ == EnumToken::ColorTokenType && arena.first_token.get(token) == 0) {
        return true;
    }
    // a color function that the library does not convert (its color type is not known): `color-hdr()`, the color
    // functions added by the syntax update script. the hdr colors (`ictcp()`, `jzazbz()`, `jzczhz()`) are validated
    // like the other colors, their conversion is opt-in: see convert_color() and Features::LOWER_HDR_COLORS
    if typ != EnumToken::ColorTokenType
        || arena.color_type.get(token) == ColorType::NONE
        || arena.color_type.get(token) == ColorType::CUSTOM_COLOR
        || has_wild_card(arena, token)
    {
        return false;
    }
    let children = significant_children(arena, token);
    let raw = arena.resolve_string(arena.string_value.get(token));
    let name = lowercase(&raw);
    // a custom color space: `color(from red --custom a b c d)`
    if name == "color" && children.iter().any(|&child| arena.data_types.get(child) == EnumToken::DashedIdenTokenType) {
        return false;
    }
    // a color space that the library does not convert: `color(rec2100-pq 1 0 0)`, `color(from red rec2100-hlg r g b)`
    if name == "color" {
        let relative = !children.is_empty() && is_ident_named(arena, children[0], "from");
        let convertible = children.get(if relative { 2 } else { 0 }).is_some_and(|&color_space| {
            arena.data_types.get(color_space) == EnumToken::IdenTokenType
                && CONVERTIBLE_COLOR_SPACES.contains(&&*arena.resolve_string(arena.lower_string_id(arena.string_value.get(color_space))))
        });
        if !convertible {
            return false;
        }
    }
    // the conversion of the hdr colors is opt-in
    if name == "light-dark" {
        return children.iter().all(|&child| {
            arena.data_types.get(child) == EnumToken::CommaTokenType || (is_color(arena, child, None) && !is_hdr_color(arena, child))
        });
    }
    // rgb(from <color> r g b): the origin is a color that can be converted
    if children.len() > 1 && is_ident_named(arena, children[0], "from") {
        return is_convertible_color_argument(arena, children[1], false);
    }
    // the items of color-mix() are a color and an optional percentage that follows it (see color_mix()):
    // `color-mix(in srgb, 10% red, blue)` cannot be converted. the hdr colors are mixed in the xyz color spaces only:
    // the colors are converted to them without losing information, see convert_color()
    if name == "color-mix" {
        let hdr = children.len() > 1
            && is_ident_named(arena, children[0], "in")
            && arena.data_types.get(children[1]) == EnumToken::IdenTokenType
            && XYZ_COLOR_SPACES.contains(&&*arena.resolve_string(arena.lower_string_id(arena.string_value.get(children[1]))));
        for item in children.split(|&t| arena.data_types.get(t) == EnumToken::CommaTokenType) {
            // the interpolation method
            if !(!item.is_empty() && is_ident_named(arena, item[0], "in"))
                && !(!item.is_empty()
                    && item.len() <= 2
                    && is_convertible_color_argument(arena, item[0], hdr)
                    && (item.len() == 1
                        || arena.data_types.get(item[1]) == EnumToken::PercentageTokenType
                        || (arena.data_types.get(item[1]) == EnumToken::NumberTokenType && arena.numeric_value.get(item[1]) == 0.0)))
            {
                return false;
            }
        }
    }
    true
}

/// the color spaces of `color-mix()` that mix the hdr colors, see [`is_convertible`]
const XYZ_COLOR_SPACES: [&str; 3] = ["xyz", "xyz-d65", "xyz-d50"];

/// true if a color that is the argument of another color can be converted: the origin of a relative color, a color of
/// `color-mix()`. `currentcolor` and the system colors cannot be converted. `hdr`: the color may be an hdr color, it is
/// mixed in an xyz color space
fn is_convertible_color_argument(arena: &AstArena, token: u32, hdr: bool) -> bool {
    arena.data_types.get(token) == EnumToken::ColorTokenType
        // the hdr colors would lose information: the color that contains them is not converted
        && (hdr || !is_hdr_color(arena, token))
        && !matches!(
            arena.color_type.get(token),
            ColorType::SYS | ColorType::DPSYS | ColorType::NON_STD | ColorType::CUSTOM_COLOR
        )
        && !arena.string_equals_ignore_case(arena.string_value.get(token), "currentcolor")
        && is_color(arena, token, None)
}

/// the syntax of a color, see [`get_color_status`]
fn is_color_syntax(arena: &AstArena, token: u32, mut errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::ColorTokenType && arena.color_type.get(token) != ColorType::NONE && arena.first_token.get(token) == 0 {
        return true;
    }
    if typ == EnumToken::IdenTokenType {
        return arena.string_flag(arena.string_value.get(token), StringFlag::Color, is_color_name);
    }
    if (typ == EnumToken::FunctionTokenType || typ == EnumToken::ColorTokenType) && arena.first_token.get(token) != 0 {
        let name = arena.resolve_string(arena.string_value.get(token));
        // a function is a color only when it is a color function: `color: foo(1)` does not match `<color>`
        if typ == EnumToken::FunctionTokenType && !is_color_function_name(&lowercase(&name)) {
            return false;
        }
        if &*name == "light-dark" {
            let children = filter_children(
                arena,
                token,
                &[
                    EnumToken::IdenTokenType,
                    EnumToken::NumberTokenType,
                    EnumToken::LiteralTokenType,
                    EnumToken::ColorTokenType,
                    EnumToken::FunctionTokenType,
                    EnumToken::PercentageTokenType,
                    EnumToken::WildCardFunctionTokenType,
                    EnumToken::AttrFunctionTokenType,
                    EnumToken::CustomFunctionTokenType,
                ],
            );
            if children.len() != 2 {
                push_error(&mut errors, "light-dark function must have 2 arguments".into(), token);
                return false;
            }
            // the arguments are colors: `light-dark(red, none)` is not a color, `none` is not a color channel
            return is_valid_color(arena, children[0], None) && is_valid_color(arena, children[1], None);
        }
        if let Some(components) = get_color_components(arena, token) {
            // the channel keywords of a custom color space are the components of its color profile:
            // `@color-profile --custom { components: a b c d }`, `color(from red --custom a b c d)`
            if let Some(color_space) = get_color_space(arena, token)
                .filter(|_| !components.iter().any(|&c| arena.data_types.get(c) == EnumToken::DashedIdenTokenType))
            {
                for &value in &components {
                    if arena.data_types.get(value) == EnumToken::IdenTokenType {
                        let val = arena.resolve_string(arena.lower_string_id(arena.string_value.get(value)));
                        if unexpected_constant(&val, &color_space) {
                            push_error(&mut errors, format!("Unexpected constant '{}'", val), value);
                            return false;
                        }
                    } else if arena.data_types.get(value) == EnumToken::MathFunctionTokenType
                        && arena.with_string(arena.string_value.get(value), |n| equals_ignore_case("calc", n))
                    {
                        let tokens = arena.tokens(value);
                        let mut walker = ValueWalker::of_tokens(&tokens, WalkerValueOptions::default(), false);
                        while let Some(v) = walker.next(arena) {
                            if arena.data_types.get(v) == EnumToken::IdenTokenType {
                                let val = arena.resolve_string(arena.lower_string_id(arena.string_value.get(v)));
                                if unexpected_constant(&val, &color_space) {
                                    push_error(&mut errors, format!("Unexpected constant '{}'", val), v);
                                    return false;
                                }
                            }
                        }
                    }
                }
            }
        }
        let tokens = arena.tokens(token);
        let mut walker = ValueWalker::of_tokens(
            &tokens,
            WalkerValueOptions {
                fn_: Some(Box::new(|arena, value, _| {
                    if is_substitution_type(arena.data_types.get(value)) {
                        WalkerValueResult::Option(WalkerOptionEnum::Ignore | WalkerOptionEnum::IgnoreChildren)
                    } else {
                        WalkerValueResult::None
                    }
                })),
                ..Default::default()
            },
            false,
        );
        while let Some(value) = walker.next(arena) {
            let parent = match arena.get_value_parent(value) {
                0 => token,
                p => p,
            };
            let mut tk = 0;
            let mut tl = 0;
            if arena.data_types.get(value) == EnumToken::BinaryExpressionTokenType {
                tk = arena.field(value, TokenField::L);
                tl = arena.field(value, TokenField::R);
            } else if parent != token
                && arena.data_types.get(parent) == EnumToken::MathFunctionTokenType
                && arena.string_equals(arena.string_value.get(parent), "calc")
            {
                let children = arena.tokens(parent);
                let k = 0;
                let mut l = k + 1;
                while l + 1 < children.len() {
                    let t = arena.data_types.get(children[l]);
                    if matches!(
                        t,
                        EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType | EnumToken::Add | EnumToken::Sub | EnumToken::Div | EnumToken::Mul
                    ) {
                        l += 1;
                        continue;
                    }
                    break;
                }
                tk = children.get(k).copied().unwrap_or(0);
                tl = children.get(l).copied().unwrap_or(0);
            }
            if tk != 0 && tl != 0 {
                let (a, b) = (arena.data_types.get(tk), arena.data_types.get(tl));
                if (a == EnumToken::PercentageTokenType || b == EnumToken::PercentageTokenType) && a != b {
                    push_error(&mut errors, "adding percentage and number is not allowed".into(), token);
                    return false;
                }
            }
        }
        if &*name == "color" {
            let children = filter_children(
                arena,
                token,
                &[
                    EnumToken::DashedIdenTokenType,
                    EnumToken::IdenTokenType,
                    EnumToken::NumberTokenType,
                    EnumToken::LiteralTokenType,
                    EnumToken::ColorTokenType,
                    EnumToken::FunctionTokenType,
                    EnumToken::MathFunctionTokenType,
                    EnumToken::PercentageTokenType,
                ],
            );
            let is_relative = children.first().is_some_and(|&c| {
                arena.data_types.get(c) == EnumToken::IdenTokenType && arena.string_equals(arena.string_value.get(c), "from")
            });
            let offset = if is_relative { 2 } else { 0 };
            if offset < children.len() && arena.data_types.get(children[offset]) == EnumToken::DashedIdenTokenType {
                if children.len() <= offset + 1 {
                    push_error(&mut errors, "Invalid color".into(), token);
                    return false;
                }
                for &child in &children[offset + 1..] {
                    let child_type = arena.data_types.get(child);
                    if matches!(
                        child_type,
                        EnumToken::NumberTokenType
                            | EnumToken::LiteralTokenType
                            | EnumToken::ColorTokenType
                            | EnumToken::FunctionTokenType
                            | EnumToken::MathFunctionTokenType
                            | EnumToken::PercentageTokenType
                    ) || is_valid_color(arena, child, None)
                        // the channel keywords of a relative color in a custom color space are the components of its
                        // color profile
                        || (child_type == EnumToken::IdenTokenType
                            && (is_relative || arena.string_equals_ignore_case(arena.string_value.get(child), "none")))
                    {
                        continue;
                    }
                    return false;
                }
                return true;
            }
            return true;
        } else if &*name == "color-mix" {
            let mut children: Vec<Vec<u32>> = vec![Vec::new()];
            for t in arena.token_iter(token) {
                let tt = arena.data_types.get(t);
                if tt == EnumToken::CommaTokenType {
                    children.push(Vec::new());
                } else if tt != EnumToken::WhitespaceTokenType && tt != EnumToken::CommentTokenType {
                    children.last_mut().unwrap().push(t);
                }
            }
            let j = 0;
            let mut k = 0;
            let first = &children[j];
            let s = |t: u32| arena.resolve_string(arena.string_value.get(t));
            if !first.is_empty()
                && arena.data_types.get(first[0]) == EnumToken::IdenTokenType
                && equals_ignore_case("in", &s(first[k]))
            {
                k += 1;
                if k < first.len() && arena.data_types.get(first[k]) == EnumToken::IdenTokenType {
                    if !is_rectangular_orthogonal_colorspace(arena, first[k]) {
                        // the interpolation color space is a rectangular, a polar or a custom color space:
                        // `color-mix(in rec2100-pq, red, blue)` is not valid
                        if !is_polar_colorspace(arena, first[k]) {
                            push_error(&mut errors, "invalid interpolation color space in color-mix()".into(), first[k]);
                            return false;
                        }
                        let polar = is_polar_colorspace(arena, first[k]);
                        k += 1;
                        if polar {
                            if k == first.len() {
                            } else if arena.data_types.get(first[k]) != EnumToken::IdenTokenType {
                                return false;
                            } else if equals_ignore_case("hue", &s(first[k])) {
                            } else {
                                match &*s(first[k]) {
                                    "increasing" | "decreasing" | "longer" | "shorter" => k += 1,
                                    _ => return false,
                                }
                                if k >= first.len()
                                    || arena.data_types.get(first[k]) != EnumToken::IdenTokenType
                                    || !equals_ignore_case("hue", &s(first[k]))
                                {
                                    return false;
                                }
                            }
                        }
                    }
                }
            }
            return true;
        }
        return true;
    }
    false
}

/// parse a color token: set the color type of identifiers and color functions
pub fn parse_color(arena: &AstArena, token: u32) -> u32 {
    // the arguments of the color are invalid (see is_color()): `rgb(300 0 0 / 2 3)`
    if arena.flags.get(token) & EnumAstNodeStatus::ValidationFailed != 0 {
        return token;
    }
    let typ = arena.data_types.get(token);
    if typ == EnumToken::IdenTokenType {
        let val = arena.resolve_string(arena.lower_string_id(arena.string_value.get(token)));
        if non_standard_colors().contains(&*val) {
            arena.data_types.set(token, EnumToken::ColorTokenType);
            arena.color_type.set(token, ColorType::NON_STD);
            return token;
        }
        if SYSTEM_COLORS.contains(&val.as_str()) {
            arena.data_types.set(token, EnumToken::ColorTokenType);
            arena.color_type.set(token, ColorType::SYS);
            return token;
        }
        if DEPRECATED_SYSTEM_COLORS.contains(&val.as_str()) {
            arena.data_types.set(token, EnumToken::ColorTokenType);
            arena.color_type.set(token, ColorType::DPSYS);
            return token;
        }
        if color_name_to_hex(&val).is_some() || val == "currentcolor" {
            arena.data_types.set(token, EnumToken::ColorTokenType);
            arena.string_value.set(token, arena.intern_string(&val));
            arena.color_type.set(token, ColorType::LIT);
            return token;
        }
    }
    if typ == EnumToken::ColorTokenType {
        let val = arena.resolve_string(arena.string_value.get(token));
        if arena.color_type.get(token) == ColorType::NONE && arena.string_value.get(token) != 0 {
            arena.color_type.set(token, color_type_of(&val));
        }
        if arena.first_token.get(token) != 0 {
            let tk = arena.find_token(token, |arena, t| {
                let tt = arena.data_types.get(t);
                tt != EnumToken::WhitespaceTokenType && tt != EnumToken::CommentTokenType
            });
            if let Some(tk) = tk {
                if arena.data_types.get(tk) == EnumToken::IdenTokenType && arena.string_equals(arena.string_value.get(tk), "from") {
                    arena.unit.set(token, arena.intern_string("rel"));
                } else if &*val == "color-mix" && arena.string_equals(arena.string_value.get(tk), "in") {
                    arena.unit.set(token, arena.intern_string("mix"));
                }
                if &*val == "color" && arena.data_types.get(tk) == EnumToken::DashedIdenTokenType {
                    arena.color_type.set(token, ColorType::CUSTOM_COLOR);
                }
            }
        }
    }
    token
}

#[inline]
/// true if the code point is an ascii letter
pub fn is_letter(codepoint: u32) -> bool {
    (0x61..=0x7a).contains(&codepoint) || (0x41..=0x5a).contains(&codepoint)
}

#[inline]
fn is_non_ascii(codepoint: u32) -> bool {
    codepoint >= 0x80
}

#[inline]
/// true if the code point can start an identifier
pub fn is_ident_start(codepoint: u32) -> bool {
    // u32::MAX stands for `undefined` / NaN
    codepoint != u32::MAX && (codepoint == 0x5f || is_letter(codepoint) || is_non_ascii(codepoint) || codepoint == REVERSE_SOLIDUS)
}

#[inline]
/// true if the code point is an ascii digit
pub fn is_digit(codepoint: u32) -> bool {
    (0x30..=0x39).contains(&codepoint)
}

#[inline]
/// true if the code point is allowed in an identifier
pub fn is_ident_codepoint(codepoint: u32) -> bool {
    codepoint == 0x2d || is_digit(codepoint) || is_ident_start(codepoint)
}

/// true if the name is an identifier (over the utf-16 code units, like the typescript implementation)
pub fn is_ident(name: &str) -> bool {
    let units: Vec<u16> = if name.is_ascii() { name.bytes().map(|b| b as u16).collect() } else { name.encode_utf16().collect() };
    is_ident_units(&units)
}

/// the character of the escape at the position of a backslash, and the index of its last character: U+FFFD for the
/// surrogates and the values out of range
fn decode_escape(chars: &[char], position: usize) -> (char, usize) {
    let c = chars[position + 1];
    if !is_hex_digit(c as u32) {
        return (c, position + 1);
    }
    let end = escape_end(|k| chars.get(k).map_or(u32::MAX, |&c| c as u32), position);
    let digits: String = chars[position + 1..=end].iter().take_while(|c| c.is_ascii_hexdigit()).collect();
    (u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'), end)
}

/// true if an escaped character is not decoded: the control characters, the tab and the new lines (U+2028 and U+2029 are
/// new lines of the tokenizer)
pub fn is_escape_kept(codepoint: u32) -> bool {
    codepoint < 0x20 || (0x7f..=0x9f).contains(&codepoint) || matches!(codepoint, 0x2028 | 0x2029)
}

/// decode the escapes of a name: `\63olor` is `color`. the case is kept. the characters that are not printable stay
/// escaped (see [`is_escape_kept`]), and a delimiter is written with a backslash: the name is valid css, `--a\3a b` is
/// `--a\:b`. a class or a hash starts with `.` or `#`
pub fn normalize_name(name: &str) -> String {
    if let Some(rest) = name.strip_prefix(['.', '#']) {
        return format!("{}{}", &name[..1], normalize_name(rest));
    }
    let chars: Vec<char> = name.chars().collect();
    let mut result = String::with_capacity(name.len());
    // the result ends with the hexadecimal digits of an escape
    let mut hexadecimal = false;
    let mut i = 0;
    while i < chars.len() {
        let mut c = chars[i];
        let escaped = c == '\\' && i + 1 < chars.len();
        if escaped {
            (c, i) = decode_escape(&chars, i);
        }
        let codepoint = c as u32;
        // `\-1` is not the number `-1`
        if (is_digit(codepoint) && (result == "-" || (escaped && result.is_empty()))) || (escaped && is_escape_kept(codepoint)) {
            result.push_str(&format!("\\{:x}", codepoint));
            hexadecimal = true;
            i += 1;
            continue;
        }
        if escaped
            && (c == '\\'
                || !is_ident_codepoint(codepoint)
                // a hyphen is not an identifier
                || (c == '-' && result.is_empty() && i == chars.len() - 1))
        {
            result.push('\\');
        } else if hexadecimal && is_hex_digit(codepoint) {
            // the space ends the escape
            result.push(' ');
        }
        result.push(c);
        hexadecimal = false;
        i += 1;
    }
    // the whitespace that ends the last escape of the name is kept: what follows the name is not known
    if hexadecimal && chars.last().is_some_and(|&c| is_white_space(c as u32)) {
        result.push(' ');
    }
    result
}

/// true if a character is always escaped in an unquoted url: the space, the quotes, the parentheses and the backslash
pub fn is_url_delimiter(codepoint: u32) -> bool {
    matches!(codepoint, 0x20 | 0x22 | 0x27 | 0x28 | 0x29 | 0x5c)
}

/// decode the escapes of an unquoted url: `\61.png` is `a.png`. a character that is not allowed in an unquoted url stays
/// escaped: `a\29 b.png` is `a\)b.png`
pub fn normalize_url(url: &str) -> String {
    let chars: Vec<char> = url.chars().collect();
    let mut result = String::with_capacity(url.len());
    let mut hexadecimal = false;
    let mut i = 0;
    while i < chars.len() {
        let mut c = chars[i];
        let escaped = c == '\\' && i + 1 < chars.len();
        if escaped {
            (c, i) = decode_escape(&chars, i);
            if is_escape_kept(c as u32) {
                result.push_str(&format!("\\{:x}", c as u32));
                hexadecimal = true;
                i += 1;
                continue;
            }
        }
        if escaped && is_url_delimiter(c as u32) {
            result.push('\\');
        } else if hexadecimal && is_hex_digit(c as u32) {
            result.push(' ');
        }
        result.push(c);
        hexadecimal = false;
        i += 1;
    }
    result
}

/// true if the value is a hex color: `#` and 3, 4, 6 or 8 hexadecimal digits
pub fn is_hex_color(value: &str) -> bool {
    value.strip_prefix('#').is_some_and(|digits| matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// true if the code unit is a hexadecimal digit
#[inline]
pub fn is_hex_digit(codepoint: u32) -> bool {
    matches!(codepoint, 0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66)
}

/// the index of the last code unit of an escape: the character that follows the backslash, or one to six hexadecimal
/// digits followed by an optional whitespace, `\\31 ` is `1`. the whitespace ends the escape, it is not a separator
///
/// - `code_at`: the code unit at an index, `u32::MAX` after the end
/// - `position`: the index of the backslash
pub fn escape_end(code_at: impl Fn(usize) -> u32, position: usize) -> usize {
    let mut end = position + 1;
    if !is_hex_digit(code_at(end)) {
        return end;
    }
    while end - position < 6 && is_hex_digit(code_at(end + 1)) {
        end += 1;
    }
    if is_white_space(code_at(end + 1)) {
        end += 1;
        // \r\n is a single whitespace
        if code_at(end) == 0xd && code_at(end + 1) == 0xa {
            end += 1;
        }
    }
    end
}

/// [`is_ident`] over utf-16 code units
pub fn is_ident_units(name: &[u16]) -> bool {
    let at = |i: usize| name.get(i).map_or(u32::MAX, |&c| c as u32);
    let j: isize = name.len() as isize - 1;
    let mut i: isize = 0;
    let mut codepoint = at(0);
    if codepoint == 0x2d {
        let next = at(1);
        if next == u32::MAX || is_digit(next) {
            return false;
        }
        codepoint = next;
        i = 1;
    }
    if codepoint != 0x2d && !is_ident_start(codepoint) {
        return false;
    }
    if codepoint == REVERSE_SOLIDUS {
        if i + 1 > j {
            return false;
        }
        i = escape_end(at, i as usize) as isize;
    }
    while i < j {
        i += 1;
        codepoint = at(i as usize);
        if codepoint == REVERSE_SOLIDUS {
            if i + 1 > j {
                return false;
            }
            i = escape_end(at, i as usize) as isize;
            continue;
        }
        if codepoint != 0x2d && !is_ident_codepoint(codepoint) {
            return false;
        }
    }
    true
}

#[inline]
/// true if the code point is not allowed in an unquoted url
pub fn is_non_printable(codepoint: u32) -> bool {
    codepoint <= 0x8 || codepoint == 0xb || codepoint == 0x7f || (0xe..=0x1f).contains(&codepoint)
}

/// `:name`, `::name`, `:name(`
pub fn is_pseudo(name: &str) -> bool {
    if !name.starts_with(':') {
        return false;
    }
    let skip = if name[1..].starts_with(':') { 2 } else { 1 };
    (name.ends_with('(') && name.len() > skip && is_ident(&name[skip..name.len() - 1])) || is_ident(&name[skip..])
}

/// true if the name starts like an id selector: `#` and the start of an identifier
pub fn is_hash(name: &str) -> bool {
    name.starts_with('#') && is_ident_start(name.encode_utf16().nth(1).map_or(u32::MAX, |c| c as u32))
}

/// result of [`parse_dimension`]
#[derive(Clone, Debug, PartialEq)]
pub struct Dimension {
    /// token type
    pub typ: u8,
    /// value
    pub val: f64,
    /// unit, as written
    pub unit: String,
}

/// parse a dimension (`10px`)
pub fn parse_dimension(name: &str) -> Option<Dimension> {
    let bytes = name.as_bytes();
    let mut index = bytes.len();
    while index > 0 && is_letter(bytes[index - 1] as u32) {
        index -= 1;
    }
    // every character is a letter (the typescript index reaches -1)
    if index == 0 {
        return None;
    }
    let unit = &name[index..];
    let val = crate::utils::number::js_parse_number(&name[..index]);
    if val.is_nan() {
        return None;
    }
    let unit = validation_units().iter().find(|u| equals_ignore_case(u, unit)).cloned().unwrap_or_else(|| unit.to_lowercase());
    let typ = if is_angle_unit(&unit) {
        EnumToken::AngleTokenType
    } else if is_length_unit(&unit) {
        EnumToken::LengthTokenType
    } else if is_time_unit(&unit) {
        EnumToken::TimeTokenType
    } else if is_resolution_unit(&unit) {
        EnumToken::ResolutionTokenType
    } else if is_frequency_unit(&unit) {
        EnumToken::FrequencyTokenType
    } else if is_flex_unit(&unit) {
        EnumToken::FlexTokenType
    } else {
        EnumToken::DimensionTokenType
    };
    Some(Dimension { typ, val, unit })
}

/// true if the name is the start of a function: `foo(`
pub fn is_function(name: &str) -> bool {
    name.ends_with('(') && is_ident(&name[..name.len() - 1])
}

#[inline]
/// true if the code point is a new line
pub fn is_new_line(codepoint: u32) -> bool {
    matches!(codepoint, 0xa | 0xb | 0xc | 0xd | 0x2028 | 0x2029)
}

#[inline]
/// true if the code point is a whitespace
pub fn is_white_space(codepoint: u32) -> bool {
    matches!(codepoint, 0x9 | 0x20 | 0xa | 0xb | 0xc | 0xd | 0x2028 | 0x2029)
}

/// convert a length to px
pub fn length2_px(arena: &AstArena, value: u32) -> Option<f64> {
    let val = arena.numeric_value.get(value);
    let result = if arena.data_types.get(value) == EnumToken::NumberTokenType {
        Some(val)
    } else {
        match &*arena.resolve_string(arena.lower_string_id(arena.unit.get(value))) {
            "cm" => Some((val * 96.0) / 2.54),
            "mm" => Some((val * 96.0) / 25.4),
            "q" => Some((val * 96.0) / 101.6),
            "in" => Some(val * 96.0),
            "pc" => Some(val * 16.0),
            "pt" => Some((val * 4.0) / 3.0),
            "px" => Some(val),
            _ => None,
        }
    };
    result.filter(|r| !r.is_nan())
}

thread_local! {
    /// minified numbers, see [`minify_number`]
    static MINIFIED_NUMBERS: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::default());
}

const MINIFIED_NUMBERS_SIZE: usize = 4096;

/// run a function with the minified number: the cached string is borrowed (see [`minify_number`])
pub fn with_minified_number<R>(val: f64, f: impl FnOnce(&str) -> R) -> R {
    MINIFIED_NUMBERS.with(|cache| {
        if let Some(result) = cache.borrow().get(&val.to_bits()) {
            return f(result);
        }
        let result = minify_number_value(val);
        let output = f(&result);
        let mut cache = cache.borrow_mut();
        if cache.len() >= MINIFIED_NUMBERS_SIZE {
            cache.clear();
        }
        cache.insert(val.to_bits(), result);
        output
    })
}

/// minify a number
pub fn minify_number(val: f64) -> String {
    MINIFIED_NUMBERS.with(|cache| {
        if let Some(result) = cache.borrow().get(&val.to_bits()) {
            return result.clone();
        }
        let result = minify_number_value(val);
        let mut cache = cache.borrow_mut();
        if cache.len() >= MINIFIED_NUMBERS_SIZE {
            cache.clear();
        }
        cache.insert(val.to_bits(), result.clone());
        result
    })
}

/// minify a number given as a string
pub fn minify_number_str(val: &str) -> String {
    minify_number_value(crate::utils::number::js_parse_number(val))
}

/// minify a number
fn minify_number_value(val: f64) -> String {
    strip_leading_zero(js_number_to_string(to_precision_value(val, colorPrecision)))
}

/// minify a channel of a color converted from an hdr color space: the number is rounded to `hdrColorPrecision`
/// decimals and the values close to 0 are kept, see `EnumAstNodeStatus::HdrPrecision`
pub fn minify_hdr_number(val: f64) -> String {
    let factor = 10f64.powi(hdrColorPrecision);
    strip_leading_zero(js_number_to_string(js_round(val * factor) / factor))
}

/// remove the leading zero of a number: `0.5` is `.5`, `-0.5` is `-.5`
fn strip_leading_zero(val: String) -> String {
    if val == "0" {
        return "0".into();
    }
    if let Some(rest) = val.strip_prefix("-0") {
        return if rest.is_empty() { "0".into() } else { format!("-{}", rest) };
    }
    if let Some(rest) = val.strip_prefix('0') {
        return rest.into();
    }
    val
}

/// round a value to a precision (default `colorPrecision`)
pub fn to_precision_value(value: f64, precision: i32) -> f64 {
    let div = 10f64.powi(precision);
    let value = js_round(value * div) / div;
    if value.abs() < epsilon {
        0.0
    } else {
        value
    }
}

/// round an angle (default precision `anglePrecision`, corrected)
pub fn to_precision_angle(angle: f64, precision: i32, correct_value: bool) -> f64 {
    let mut angle = to_precision_value(angle, precision);
    if correct_value && angle.abs() >= 360.0 {
        angle %= 360.0;
    }
    if correct_value && angle < 0.0 {
        angle += 360.0;
    }
    angle
}

/// `toPrecisionAngle(angle)` with the default arguments
pub fn to_precision_angle_default(angle: f64) -> f64 {
    to_precision_angle(angle, anglePrecision, true)
}
