//! Port of `src/syntax/color/utils/validate.ts`: the arguments of the color functions.

use crate::ast::arena::AstArena;
use crate::ast::types::{EnumAstNodeStatus, EnumToken};
use crate::parser::utils::text::lowercase;
use crate::syntax::constants::{is_substitution_type, COLOR_FUNC_COLOR_SPACE};
use crate::types::ErrorDescription;
use crate::utils::pool::PooledVec;

/// the result of the validation of a color, see `get_color_status()`. the order matters: `status >= ColorStatus::Valid`
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorStatus {
    /// the arguments of the color are invalid: the color is marked with the flag `EnumAstNodeStatus::ValidationFailed`,
    /// the declaration that contains it is invalid
    Invalid,
    /// the token is not a color
    NotColor,
    /// the color is valid, it cannot be converted: it contains a wildcard function (`var()`, `env()`, `if()`), or it is
    /// a relative color whose origin cannot be converted (`rgb(from currentcolor r g b)`)
    Valid,
    /// the color is valid, it can be converted by `convert_color()`
    Convertible,
}

/// the arguments of a color function: the number of channels, the index of the hue channel (-1 when there is none) and
/// the channel keywords of the relative color syntax (`rgb(from red r g b)`)
#[derive(Clone, Copy, Debug)]
struct ChannelSyntax {
    channels: usize,
    hue: isize,
    keywords: &'static [&'static str],
    /// the number of channels is a minimum: `color(--custom 1 2 3 4)`
    variadic: bool,
}

const RGB_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: -1, keywords: &["r", "g", "b"], variadic: false };
const HSL_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: 0, keywords: &["h", "s", "l"], variadic: false };
const HWB_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: 0, keywords: &["h", "w", "b"], variadic: false };
const LAB_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: -1, keywords: &["l", "a", "b"], variadic: false };
const LCH_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: 2, keywords: &["l", "c", "h"], variadic: false };
const XYZ_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 3, hue: -1, keywords: &["x", "y", "z"], variadic: false };
// device-cmyk() has no relative color syntax
const CMYK_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 4, hue: -1, keywords: &[], variadic: false };
// the channel keywords of a custom color space are not known
const CUSTOM_SYNTAX: ChannelSyntax = ChannelSyntax { channels: 1, hue: -1, keywords: &[], variadic: true };

/// `colorSyntaxes`: the syntax of the color functions whose arguments are checked by [`check_color_arguments`], by
/// function name. `Some(None)`: `color()` depends on its color space, see [`color_syntax`]
fn color_syntaxes(name: &str) -> Option<Option<ChannelSyntax>> {
    Some(Some(match name {
        "rgb" | "rgba" => RGB_SYNTAX,
        "hsl" | "hsla" => HSL_SYNTAX,
        "hwb" => HWB_SYNTAX,
        "lab" | "oklab" => LAB_SYNTAX,
        "lch" | "oklch" => LCH_SYNTAX,
        "device-cmyk" => CMYK_SYNTAX,
        "color" => return Some(None),
        _ => return None,
    }))
}

/// `commaColorFunctions`: the color functions that accept comma separated arguments: `rgb(255, 0, 0)`,
/// `hsla(120, 50%, 50%, .5)`
fn is_comma_color_function(name: &str) -> bool {
    matches!(name, "rgb" | "rgba" | "hsl" | "hsla")
}

/// `colorSpaces`: the color spaces of `color()`: the predefined rgb color spaces, the xyz color spaces and the color
/// spaces the library supports (`lab`, `oklab`, see `COLOR_FUNC_COLOR_SPACE`)
fn is_color_space(name: &str) -> bool {
    COLOR_FUNC_COLOR_SPACE.contains(&name) || matches!(name, "rec2100-pq" | "rec2100-hlg" | "rec2100-linear")
}

/// true if the arguments of the color function are checked by [`check_color_arguments`]
///
/// `name`: the name of the color function, lowercase
pub fn has_checked_arguments(name: &str) -> bool {
    color_syntaxes(name).is_some()
}

/// true if the token is a function that may be substituted by any number of values: a wildcard function (`var()`,
/// `env()`, `if()`, `attr()`) or a custom function call (`--fn()`). the number of arguments of a color that contains
/// such a function is not known
pub fn is_wild_card(arena: &AstArena, token: u32) -> bool {
    is_substitution_type(arena.data_types.get(token))
}

/// true if the token, or a token it contains, is a function that may be substituted by any number of values, see
/// [`is_wild_card`]: `calc(var(--a) * 2)`
pub fn has_wild_card(arena: &AstArena, token: u32) -> bool {
    if is_substitution_type(arena.data_types.get(token)) {
        return true;
    }
    let mut child = arena.first_token.get(token);
    while child != 0 {
        if has_wild_card(arena, child) {
            return true;
        }
        child = arena.next_sibling.get(child);
    }
    // the operands of a binary expression
    let mut child = arena.first_child.get(token);
    while child != 0 {
        if has_wild_card(arena, child) {
            return true;
        }
        child = arena.next_sibling.get(child);
    }
    false
}

/// true if the token is a math function, or the result of a math function that is not fully computed
fn is_math(typ: u8) -> bool {
    matches!(typ, EnumToken::MathFunctionTokenType | EnumToken::BinaryExpressionTokenType | EnumToken::FractionTokenType)
}

/// true if the token is a valid channel: a number, a percentage (an angle for a hue), `none`, a math function or a
/// function that may be substituted by any value (see [`is_wild_card`]). a channel of a relative color may be a channel
/// keyword of its color space or `alpha`
///
/// `keywords`: the channel keywords, when the color is relative
fn is_channel(arena: &AstArena, token: u32, hue: bool, keywords: Option<&[&str]>) -> bool {
    let typ = arena.data_types.get(token);
    match typ {
        EnumToken::NumberTokenType => true,
        EnumToken::PercentageTokenType => !hue,
        EnumToken::AngleTokenType => hue,
        EnumToken::IdenTokenType => {
            let value = arena.resolve_string(arena.string_value.get(token));
            let value = lowercase(&value);
            value == "none" || keywords.is_some_and(|keywords| value == "alpha" || keywords.contains(&&*value))
        }
        _ => is_math(typ) || is_substitution_type(typ),
    }
}

/// the syntax of the arguments of `color()`, from its color space: `color(srgb 1 0 0)`, `color(--custom 1 2 3 4)`.
/// `Err(())` when the color space is invalid, `Ok(None)` when the color space is a substitution function (`var()`)
fn color_syntax(arena: &AstArena, color_space: Option<u32>) -> Result<Option<ChannelSyntax>, ()> {
    let Some(color_space) = color_space else {
        return Err(());
    };
    if is_substitution_type(arena.data_types.get(color_space)) {
        return Ok(None);
    }
    match arena.data_types.get(color_space) {
        // the channel keywords of a custom color space are not known
        EnumToken::DashedIdenTokenType => Ok(Some(CUSTOM_SYNTAX)),
        EnumToken::IdenTokenType => {
            let value = arena.resolve_string(arena.string_value.get(color_space));
            let value = lowercase(&value);
            if !is_color_space(&value) {
                return Err(());
            }
            Ok(Some(if value.starts_with("xyz") {
                XYZ_SYNTAX
            } else if value == "lab" || value == "oklab" {
                LAB_SYNTAX
            } else {
                RGB_SYNTAX
            }))
        }
        _ => Err(()),
    }
}

/// true if the token is the `/` that precedes the alpha
fn is_slash(arena: &AstArena, token: u32) -> bool {
    arena.data_types.get(token) == EnumToken::LiteralTokenType && arena.string_equals(arena.string_value.get(token), "/")
}

/// check the arguments of `rgb()`, `rgba()`, `hsl()`, `hsla()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`,
/// `device-cmyk()` and `color()`, see `get_color_status()`:
///
/// - the arguments are separated by commas only in `rgb()`, `rgba()`, `hsl()` and `hsla()`, when the color is not
///   relative: `lab(54.291, 80.805, 69.891)` and `rgb(from red r, g, b)` are invalid
/// - a relative color is `<function>(from <color> <channels>)`: the origin is a color, the channels may be the channel
///   keywords of the color space: `rgb(from red b g r)`. `device-cmyk()` has no relative color syntax
/// - the number of arguments is the number of channels, or the number of channels and the alpha, after a `/`
///   (`rgb(255 0 0 / 50%)`), or separated by commas (`rgb(255, 0, 0, .5)`). when the arguments contain a function that
///   may be substituted by any number of values (`var()`, `env()`, `if()`, `attr()`, `--fn()`), there are at least one
///   and at most the channels and the alpha
/// - the type of the arguments: a channel is a number, a percentage (an angle for a hue), `none`, a math function or a
///   substitution function. `rgb(10px 0 0)` is invalid
///
/// a color that does not pass the check is marked with the flag `EnumAstNodeStatus::ValidationFailed`: it is not parsed
/// again (see `parse_color()`), it is not converted (see `convert_color()`) and the declaration that contains it is
/// invalid
///
/// `name`: the name of the color function, lowercase. `is_color_value`: true if a token is a valid color: the origin of
/// a relative color. returns false if the arguments are invalid
pub fn check_color_arguments(
    arena: &AstArena,
    token: u32,
    name: &str,
    is_color_value: &dyn Fn(u32) -> bool,
    errors: Option<&mut Vec<ErrorDescription>>,
) -> bool {
    let Some(syntax) = color_syntaxes(name) else {
        return true;
    };
    // a pooled buffer: the arguments of every color function are checked when the color is parsed
    let mut args = PooledVec::new();
    let mut commas = 0usize;
    for child in arena.token_iter(token) {
        let typ = arena.data_types.get(child);
        if typ == EnumToken::WhitespaceTokenType || typ == EnumToken::CommentTokenType {
            continue;
        }
        if typ == EnumToken::CommaTokenType {
            commas += 1;
        }
        args.push(child);
    }
    let relative = !args.is_empty()
        && arena.data_types.get(args[0]) == EnumToken::IdenTokenType
        && lowercase(&arena.resolve_string(arena.string_value.get(args[0]))) == "from";

    record_color_syntax(arena, token, &args, commas);

    // the color is written with the modern syntax: the commas come from an inlined variable.
    // `rgba(var(--rgb) .5)` is `rgba(0, 0, 0 .5)` with `--rgb: 0, 0, 0`
    if commas > 0 && arena.flags.get(token) & EnumAstNodeStatus::ModernColorSyntax != 0 {
        return invalid_color(
            arena,
            token,
            format!("comma separated arguments are not allowed in {}() written with space separated arguments", name),
            errors,
        );
    }
    if commas > 0 && (relative || !is_comma_color_function(name)) {
        let message = if relative {
            "comma separated arguments are not allowed in a relative color".to_string()
        } else {
            format!("comma separated arguments are not allowed in {}()", name)
        };
        return invalid_color(arena, token, message, errors);
    }
    let mut start = 0usize;
    // rgb(from <color> r g b)
    if relative {
        if name == "device-cmyk" {
            return invalid_color(arena, token, format!("relative color syntax is not allowed in {}()", name), errors);
        }
        if args.len() < 2 || !is_color_value(args[1]) {
            return invalid_color(arena, token, format!("invalid origin color in {}()", name), errors);
        }
        start = 2;
    }
    // color(srgb 1 0 0): the syntax depends on the color space
    let syntax: Option<ChannelSyntax> = match syntax {
        Some(syntax) => Some(syntax),
        None => {
            let syntax = color_syntax(arena, args.get(start).copied());
            start += 1;
            match syntax {
                Ok(syntax) => syntax,
                Err(()) => return invalid_color(arena, token, format!("invalid color space in {}()", name), errors),
            }
        }
    };
    let message = if commas > 0 {
        // the color functions that accept commas have a syntax
        check_comma_arguments(arena, &args, syntax.as_ref().unwrap_or(&RGB_SYNTAX))
    } else {
        check_space_arguments(arena, &args, start, syntax.as_ref(), relative)
    };
    match message {
        None => true,
        Some(message) => invalid_color(arena, token, format!("{} in {}()", message, name), errors),
    }
}

/// record the syntax of the arguments of a color, when it is parsed (see `EnumAstNodeStatus::LegacyColorSyntax` and
/// `EnumAstNodeStatus::ModernColorSyntax`): the arguments are separated by commas, or by spaces (several arguments, or
/// a `/`). the syntax is not known when the arguments are a single value: `rgb(var(--a))`. the syntax is recorded once:
/// the arguments are checked again with it after the variables are inlined
fn record_color_syntax(arena: &AstArena, token: u32, args: &[u32], commas: usize) {
    let flags = arena.flags.get(token);
    if flags & (EnumAstNodeStatus::LegacyColorSyntax | EnumAstNodeStatus::ModernColorSyntax) != 0 {
        return;
    }
    if commas > 0 {
        arena.flags.set(token, flags | EnumAstNodeStatus::LegacyColorSyntax);
    } else if args.len() > 1 {
        arena.flags.set(token, flags | EnumAstNodeStatus::ModernColorSyntax);
    }
}

/// check the space separated arguments of a color: the channels, then an optional alpha after a `/`
///
/// `start`: the index of the first channel. `syntax`: `None` when the color space of `color()` is a substitution
/// function. `relative`: the channels may be channel keywords. returns the error, `None` when the arguments are valid
fn check_space_arguments(arena: &AstArena, args: &[u32], start: usize, syntax: Option<&ChannelSyntax>, relative: bool) -> Option<&'static str> {
    let slash: Option<usize> = args.iter().enumerate().position(|(index, &arg)| index >= start && is_slash(arena, arg));
    let end = slash.unwrap_or(args.len());
    // the channel keywords of a custom color space are not known
    let keywords: Option<&[&str]> = match syntax {
        Some(syntax) if relative && !syntax.variadic => Some(syntax.keywords),
        _ => None,
    };
    let unknown_keywords = syntax.is_none_or(|syntax| syntax.variadic);
    let mut wild_card = syntax.is_none();

    for (i, &arg) in args.iter().enumerate().skip(start) {
        if Some(i) == slash {
            continue;
        }
        // the channels before the `/`, the alpha after it
        let hue = syntax.is_some_and(|syntax| i as isize - start as isize == syntax.hue) && i < end;
        if !(relative && unknown_keywords && arena.data_types.get(arg) == EnumToken::IdenTokenType)
            && !is_channel(arena, arg, hue, keywords)
        {
            return Some("invalid argument");
        }
        // a substitution function after the `/` is the alpha, it is not replaced with channels: `rgb(/ var(--a))`
        if i < end {
            wild_card = wild_card || is_wild_card(arena, arg);
        }
    }
    // the alpha: exactly one value after the `/`
    if let Some(slash) = slash {
        if args.len() - slash - 1 != 1 {
            return Some("invalid number of arguments");
        }
    }
    // the color space of color() is a substitution function: the number of channels is not known
    let syntax = syntax?;
    let channels = end as isize - start as isize;
    let count = args.len() as isize - start as isize - if slash.is_none() { 0 } else { 1 };
    if wild_card {
        // at least one and at most the channels and the alpha: the substitution function may be replaced with several
        // channels, the `/` and the alpha. the values after the `/` are the alpha
        if channels < 1
            || (!syntax.variadic
                && (count > syntax.channels as isize + 1 || (slash.is_some() && channels > syntax.channels as isize)))
        {
            return Some("invalid number of arguments");
        }
        return None;
    }
    if if syntax.variadic { channels < syntax.channels as isize } else { channels != syntax.channels as isize } {
        return Some("invalid number of arguments");
    }
    None
}

/// check the comma separated arguments of a color: the channels and an optional alpha. returns the error, `None` when
/// the arguments are valid
fn check_comma_arguments(arena: &AstArena, args: &[u32], syntax: &ChannelSyntax) -> Option<&'static str> {
    // the comma separated values are visited in place: `index` is the index of the value, `length` the number of
    // arguments of the current value
    let mut index = 0isize;
    let mut length = 0usize;
    let mut count = 0usize;
    let mut wild_card = false;
    let mut multiple = false;
    for &arg in args {
        if arena.data_types.get(arg) == EnumToken::CommaTokenType {
            // a leading or a repeated comma
            if length == 0 {
                return Some("invalid number of arguments");
            }
            index += 1;
            length = 0;
            continue;
        }
        if !is_channel(arena, arg, index == syntax.hue, None) {
            return Some("invalid argument");
        }
        wild_card = wild_card || is_wild_card(arena, arg);
        count += 1;
        length += 1;
        multiple = multiple || length > 1;
    }
    // a trailing comma
    if length == 0 {
        return Some("invalid number of arguments");
    }
    // a value is a single argument, unless a substitution function is used: rgba(var(--rgb), .5)
    if count > syntax.channels + 1 || (!wild_card && (count < syntax.channels || multiple)) {
        return Some("invalid number of arguments");
    }
    None
}

/// check an item of `color-mix()`: a color and an optional percentage. the percentage may precede the color, nothing
/// follows the percentage that follows the color: `color-mix(in srgb, red 10% 20%, blue)` is invalid
///
/// `token`: the color-mix() function. `item`: the tokens of the item, without whitespace and comments. returns false
/// if the item is invalid
pub fn check_color_mix_item(
    arena: &AstArena,
    token: u32,
    item: &[u32],
    is_color_value: &dyn Fn(u32) -> bool,
    errors: Option<&mut Vec<ErrorDescription>>,
) -> bool {
    let is_percentage = |t: u32| {
        let typ = arena.data_types.get(t);
        typ == EnumToken::PercentageTokenType || is_math(typ) || is_wild_card(arena, t)
    };
    let valid = !item.is_empty()
        && if item.iter().any(|&t| is_wild_card(arena, t)) {
            item.len() <= 2
        } else if item.len() == 1 {
            is_color_value(item[0])
        } else {
            item.len() == 2
                && ((is_color_value(item[0]) && is_percentage(item[1])) || (is_percentage(item[0]) && is_color_value(item[1])))
        };
    valid || invalid_color(arena, token, "invalid argument in color-mix()".to_string(), errors)
}

/// mark a color as invalid, see [`check_color_arguments`]. returns false
pub fn invalid_color(arena: &AstArena, token: u32, message: String, errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    arena.flags.set(token, arena.flags.get(token) | EnumAstNodeStatus::ValidationFailed);
    if let Some(errors) = errors {
        errors.push(ErrorDescription::drop(message).with_node(token));
    }
    false
}

/// true if the color, or a color it contains (`color-mix(in srgb, red, rgb(1 2))`), is marked as invalid, see
/// [`check_color_arguments`]. such a color is not converted nor minified
pub fn is_invalid_color(arena: &AstArena, token: u32) -> bool {
    if arena.flags.get(token) & EnumAstNodeStatus::ValidationFailed != 0 {
        return true;
    }
    arena
        .token_iter(token)
        .any(|child| arena.data_types.get(child) == EnumToken::ColorTokenType && is_invalid_color(arena, child))
}
