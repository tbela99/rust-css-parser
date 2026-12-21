//! Port of `src/syntax/color/utils/validate.ts`: the arguments of the color functions.

use std::cell::Cell;

use crate::ast::arena::{AstArena, TokenField};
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
    COLOR_FUNC_COLOR_SPACE().contains(&name)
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
/// keyword of its color space or `alpha`. the type of a math function is checked, see [`math_type`]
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
        // a hue is a number or an angle, the other channels a number or a percentage
        _ if is_math(typ) => {
            let result = math_type(arena, token, keywords);
            result == MathType::ANY
                || result == EnumToken::NumberTokenType as i32
                || result == if hue { EnumToken::AngleTokenType } else { EnumToken::PercentageTokenType } as i32
        }
        _ => is_substitution_type(typ),
    }
}

/// an error in the arguments of a color, see [`check_color_arguments`]
struct ArgumentError {
    message: &'static str,
    /// the token that is not valid: an argument, the operand of a math function whose type is incompatible, the first
    /// argument in excess. `None` (the color) when an argument is missing
    node: Option<u32>,
}

impl ArgumentError {
    fn new(message: &'static str, node: Option<u32>) -> Option<Self> {
        Some(Self { message, node })
    }
}

/// the error of an invalid channel, see [`is_channel`]: a math function whose operands have incompatible types points
/// to the operand
///
/// `keywords`: the channel keywords, when the color is relative
fn channel_error(arena: &AstArena, token: u32, keywords: Option<&[&str]>) -> ArgumentError {
    if is_math(arena.data_types.get(token)) {
        let error = Cell::new(0u32);
        if math_type_at(arena, token, keywords, Some(&error)) == MathType::INVALID {
            let node = match leaf_operand(arena, error.get()) {
                0 => token,
                node => node,
            };
            return ArgumentError { message: "incompatible types in math function", node: Some(node) };
        }
    }
    ArgumentError { message: "invalid argument", node: Some(token) }
}

/// the type of a math expression that is not a token type, see [`math_type`]
#[allow(non_snake_case)]
pub mod MathType {
    /// the operands have incompatible types: `min(h, 10deg)`, `calc(l + 10%)`
    pub const INVALID: i32 = -1;
    /// the type is not known: a substitution function (`var()`), an identifier that is not a channel keyword (the
    /// rounding strategy of `round()`)
    pub const ANY: i32 = -2;
}

/// the math functions whose result is a number: the type of their arguments is checked, it does not propagate
const NUMBER_MATH_FUNCTIONS: [&str; 8] = ["sin", "cos", "tan", "exp", "log", "pow", "sqrt", "sign"];

/// the math functions whose result is an angle
const ANGLE_MATH_FUNCTIONS: [&str; 4] = ["asin", "acos", "atan", "atan2"];

/// the math constants, they are numbers
const MATH_CONSTANTS: [&str; 5] = ["pi", "e", "infinity", "-infinity", "nan"];

/// the type of a math expression (<https://drafts.csswg.org/css-values-4/#calc-type-checking>): the token type of its
/// result (number, percentage, angle, length, ...), [`MathType::INVALID`] when the operands of an addition, a
/// subtraction or a comparison function (`min()`, `max()`, `clamp()`, ...) have incompatible types, or
/// [`MathType::ANY`] when it is not known.
///
/// the channel keywords of a relative color and `alpha` are numbers: `lch(from red l c min(h, 10deg))` and
/// `lch(from red calc(l + 10%) c h)` are invalid, a percentage is not resolved against a number in a color
///
/// `keywords`: the channel keywords, when the color is relative
pub fn math_type(arena: &AstArena, token: u32, keywords: Option<&[&str]>) -> i32 {
    math_type_at(arena, token, keywords, None)
}

/// [`math_type`], `error` receives the operand where the type becomes invalid: `10deg` in `min(h, 10deg)` (0 when the
/// type is valid)
pub fn math_type_at(arena: &AstArena, token: u32, keywords: Option<&[&str]>, error: Option<&Cell<u32>>) -> i32 {
    let typ = arena.data_types.get(token);
    match typ {
        EnumToken::NumberTokenType
        | EnumToken::PercentageTokenType
        | EnumToken::LengthTokenType
        | EnumToken::AngleTokenType
        | EnumToken::TimeTokenType
        | EnumToken::FrequencyTokenType
        | EnumToken::ResolutionTokenType
        | EnumToken::FlexTokenType
        | EnumToken::DimensionTokenType => typ as i32,
        EnumToken::IdenTokenType => {
            let value = arena.resolve_string(arena.string_value.get(token));
            let value = lowercase(&value);
            if MATH_CONSTANTS.contains(&&*value) {
                return EnumToken::NumberTokenType as i32;
            }
            // `calc(-h * 2)`
            let value = value.strip_prefix(['-', '+']).unwrap_or(&value);
            if keywords.is_some_and(|keywords| value == "alpha" || keywords.contains(&value)) {
                EnumToken::NumberTokenType as i32
            } else {
                MathType::ANY
            }
        }
        EnumToken::BinaryExpressionTokenType => {
            let right = arena.field_tokens(token, TokenField::R);
            let typ = combine_math_types(
                arena.numeric_value.get(token) as u8,
                math_list_type(arena, &arena.field_tokens(token, TokenField::L), keywords, error),
                math_list_type(arena, &right, keywords, error),
            );
            invalid_operand(error, first_operand(arena, &right), typ)
        }
        EnumToken::FractionTokenType => {
            let typ = combine_math_types(
                EnumToken::Div,
                math_type_at(arena, arena.first_child.get(token), keywords, error),
                math_type_at(arena, arena.last_child.get(token), keywords, error),
            );
            invalid_operand(error, arena.last_child.get(token), typ)
        }
        EnumToken::UnaryExpressionTokenType => match arena.first_child.get(token) {
            0 => MathType::ANY,
            child => math_type_at(arena, child, keywords, error),
        },
        EnumToken::ParensTokenType => math_list_type(arena, &arena.tokens(token), keywords, error),
        EnumToken::MathFunctionTokenType => math_function_type(arena, token, keywords, error),
        _ => MathType::ANY,
    }
}

/// record the operand where the type of an expression becomes invalid, see [`math_type_at`]. the operand found by a
/// nested expression is kept: it is more precise. returns the type
fn invalid_operand(error: Option<&Cell<u32>>, operand: u32, typ: i32) -> i32 {
    if let Some(error) = error {
        if typ == MathType::INVALID && error.get() == 0 {
            error.set(operand);
        }
    }
    typ
}

/// the first operand of a list of tokens: whitespace, comments and operators are skipped
fn first_operand(arena: &AstArena, tokens: &[u32]) -> u32 {
    tokens
        .iter()
        .copied()
        .find(|&token| {
            !matches!(
                arena.data_types.get(token),
                EnumToken::WhitespaceTokenType
                    | EnumToken::CommentTokenType
                    | EnumToken::Add
                    | EnumToken::Sub
                    | EnumToken::Mul
                    | EnumToken::Div
            )
        })
        .unwrap_or(0)
}

/// the first leaf operand of an expression: `10%` in `10% * 2`
pub fn leaf_operand(arena: &AstArena, mut token: u32) -> u32 {
    while token != 0 && arena.data_types.get(token) == EnumToken::BinaryExpressionTokenType {
        let left = first_operand(arena, &arena.field_tokens(token, TokenField::L));
        if left == 0 {
            break;
        }
        token = left;
    }
    token
}

/// the type of a math function: its arguments are separated by commas, see [`math_type`]
fn math_function_type(arena: &AstArena, token: u32, keywords: Option<&[&str]>, error: Option<&Cell<u32>>) -> i32 {
    let mut args: Vec<u32> = Vec::new();
    let mut result = MathType::ANY;
    let mut child = arena.first_token.get(token);
    loop {
        if child != 0 && arena.data_types.get(child) != EnumToken::CommaTokenType {
            args.push(child);
            child = arena.next_sibling.get(child);
            continue;
        }
        let typ = math_list_type(arena, &args, keywords, error);
        if typ == MathType::INVALID {
            return MathType::INVALID;
        }
        // the arguments of the comparison functions (min(), max(), clamp(), round(), mod(), rem(), hypot(), atan2())
        // have the same type
        result = invalid_operand(error, first_operand(arena, &args), combine_math_types(EnumToken::Add, result, typ));
        if result == MathType::INVALID {
            return MathType::INVALID;
        }
        if child == 0 {
            break;
        }
        args.clear();
        child = arena.next_sibling.get(child);
    }
    let name = arena.resolve_string(arena.string_value.get(token));
    let name = lowercase(&name);
    if NUMBER_MATH_FUNCTIONS.contains(&&*name) {
        return EnumToken::NumberTokenType as i32;
    }
    if ANGLE_MATH_FUNCTIONS.contains(&&*name) {
        return EnumToken::AngleTokenType as i32;
    }
    result
}

/// the type of a list of tokens: operands separated by operators (`h + 10deg`), whitespace and comments. the
/// multiplications and the divisions are computed before the additions and the subtractions
fn math_list_type(arena: &AstArena, tokens: &[u32], keywords: Option<&[&str]>, error: Option<&Cell<u32>>) -> i32 {
    // the type of the sum and of the current product, the first operand of the current product
    let mut sum = MathType::ANY;
    let mut product: Option<i32> = None;
    let mut product_start = 0u32;
    let mut operator = EnumToken::Mul;
    let mut empty = true;
    for &token in tokens {
        let typ = arena.data_types.get(token);
        match typ {
            EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType => continue,
            EnumToken::Add | EnumToken::Sub => {
                if let Some(product) = product.take() {
                    sum = invalid_operand(error, product_start, combine_math_types(EnumToken::Add, sum, product));
                    if sum == MathType::INVALID {
                        return MathType::INVALID;
                    }
                }
                operator = EnumToken::Mul;
                continue;
            }
            EnumToken::Mul | EnumToken::Div => {
                operator = typ;
                continue;
            }
            _ => {}
        }
        let operand = math_type_at(arena, token, keywords, error);
        empty = false;
        let value = match product {
            None => {
                product_start = token;
                operand
            }
            Some(product) => combine_math_types(operator, product, operand),
        };
        if invalid_operand(error, token, value) == MathType::INVALID {
            return MathType::INVALID;
        }
        product = Some(value);
    }
    if let Some(product) = product {
        sum = invalid_operand(error, product_start, combine_math_types(EnumToken::Add, sum, product));
    }
    if empty { MathType::ANY } else { sum }
}

/// the type of the result of an operation, see [`math_type`]
///
/// `operator`: [`EnumToken::Add`], [`EnumToken::Sub`], [`EnumToken::Mul`] or [`EnumToken::Div`]
fn combine_math_types(operator: u8, left: i32, right: i32) -> i32 {
    if left == MathType::INVALID || right == MathType::INVALID {
        return MathType::INVALID;
    }
    let number = EnumToken::NumberTokenType as i32;
    match operator {
        EnumToken::Add | EnumToken::Sub => {
            if left == MathType::ANY {
                right
            } else if right == MathType::ANY || left == right {
                left
            } else {
                MathType::INVALID
            }
        }
        EnumToken::Mul => {
            if left == number {
                right
            } else if right == number {
                left
            }
            // the product of two dimensions is not a valid channel: `calc(1deg * 1deg)`
            else if left == MathType::ANY || right == MathType::ANY {
                MathType::ANY
            } else {
                MathType::INVALID
            }
        }
        EnumToken::Div => {
            if right == number {
                left
            }
            // `calc(10deg / 1deg)` is a number
            else if left == right && left != MathType::ANY {
                number
            } else if left == MathType::ANY || right == MathType::ANY {
                MathType::ANY
            } else {
                MathType::INVALID
            }
        }
        _ => MathType::ANY,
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
    // the first comma
    let comma: Option<u32> = if commas > 0 {
        args.iter().copied().find(|&arg| arena.data_types.get(arg) == EnumToken::CommaTokenType)
    } else {
        None
    };
    if commas > 0 && arena.flags.get(token) & EnumAstNodeStatus::ModernColorSyntax != 0 {
        return invalid_color_at(
            arena,
            token,
            format!("comma separated arguments are not allowed in {}() written with space separated arguments", name),
            errors,
            comma,
        );
    }
    if commas > 0 && (relative || !is_comma_color_function(name)) {
        let message = if relative {
            "comma separated arguments are not allowed in a relative color".to_string()
        } else {
            format!("comma separated arguments are not allowed in {}()", name)
        };
        return invalid_color_at(arena, token, message, errors, comma);
    }
    let mut start = 0usize;
    // rgb(from <color> r g b)
    if relative {
        if name == "device-cmyk" {
            return invalid_color_at(
                arena,
                token,
                format!("relative color syntax is not allowed in {}()", name),
                errors,
                Some(args[0]),
            );
        }
        if args.len() < 2 || !is_color_value(args[1]) {
            return invalid_color_at(
                arena,
                token,
                format!("invalid origin color in {}()", name),
                errors,
                args.get(1).copied(),
            );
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
                Err(()) => {
                    return invalid_color_at(
                        arena,
                        token,
                        format!("invalid color space in {}()", name),
                        errors,
                        args.get(start - 1).copied(),
                    )
                }
            }
        }
    };
    let error = if commas > 0 {
        // the color functions that accept commas have a syntax
        check_comma_arguments(arena, &args, syntax.as_ref().unwrap_or(&RGB_SYNTAX))
    } else {
        check_space_arguments(arena, &args, start, syntax.as_ref(), relative)
    };
    match error {
        None => true,
        Some(error) => invalid_color_at(arena, token, format!("{} in {}()", error.message, name), errors, error.node),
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
fn check_space_arguments(
    arena: &AstArena,
    args: &[u32],
    start: usize,
    syntax: Option<&ChannelSyntax>,
    relative: bool,
) -> Option<ArgumentError> {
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
            return Some(channel_error(arena, arg, keywords));
        }
        // a substitution function after the `/` is the alpha, it is not replaced with channels: `rgb(/ var(--a))`
        if i < end {
            wild_card = wild_card || is_wild_card(arena, arg);
        }
    }
    // the alpha: exactly one value after the `/`. the `/` when the alpha is missing, the value in excess
    if let Some(slash) = slash {
        if args.len() - slash - 1 != 1 {
            return ArgumentError::new("invalid number of arguments", Some(*args.get(slash + 2).unwrap_or(&args[slash])));
        }
    }
    // the color space of color() is a substitution function: the number of channels is not known
    let syntax = syntax?;
    let channels = end as isize - start as isize;
    let count = args.len() as isize - start as isize - if slash.is_none() { 0 } else { 1 };
    if wild_card {
        // at least one and at most the channels and the alpha: the substitution function may be replaced with several
        // channels, the `/` and the alpha. the values after the `/` are the alpha
        if channels < 1 {
            return ArgumentError::new("invalid number of arguments", args.get(start).copied());
        }
        if !syntax.variadic
            && (count > syntax.channels as isize + 1 || (slash.is_some() && channels > syntax.channels as isize))
        {
            let node = if slash.is_some() && channels > syntax.channels as isize {
                args[start + syntax.channels]
            } else {
                args[args.len() - 1]
            };
            return ArgumentError::new("invalid number of arguments", Some(node));
        }
        return None;
    }
    if if syntax.variadic { channels < syntax.channels as isize } else { channels != syntax.channels as isize } {
        // the first channel in excess, the color when a channel is missing
        let node = if channels > syntax.channels as isize { Some(args[start + syntax.channels]) } else { None };
        return ArgumentError::new("invalid number of arguments", node);
    }
    None
}

/// check the comma separated arguments of a color: the channels and an optional alpha. returns the error, `None` when
/// the arguments are valid
fn check_comma_arguments(arena: &AstArena, args: &[u32], syntax: &ChannelSyntax) -> Option<ArgumentError> {
    // the comma separated values are visited in place: `index` is the index of the value, `length` the number of
    // arguments of the current value
    let mut index = 0isize;
    let mut length = 0usize;
    let mut count = 0usize;
    let mut wild_card = false;
    // the last comma, the first token of the first value in excess, the second token of the first value that has
    // several tokens
    let mut comma = 0u32;
    let mut excess = 0u32;
    let mut second = 0u32;
    for &arg in args {
        if arena.data_types.get(arg) == EnumToken::CommaTokenType {
            // a leading or a repeated comma
            if length == 0 {
                return ArgumentError::new("invalid number of arguments", Some(arg));
            }
            index += 1;
            length = 0;
            comma = arg;
            continue;
        }
        if !is_channel(arena, arg, index == syntax.hue, None) {
            return Some(channel_error(arena, arg, None));
        }
        wild_card = wild_card || is_wild_card(arena, arg);
        count += 1;
        length += 1;
        if length == 1 && index == syntax.channels as isize + 1 && excess == 0 {
            excess = arg;
        }
        if length == 2 && second == 0 {
            second = arg;
        }
    }
    // a trailing comma
    if length == 0 {
        return ArgumentError::new("invalid number of arguments", Some(comma));
    }
    // a value is a single argument, unless a substitution function is used: rgba(var(--rgb), .5)
    if count > syntax.channels + 1 {
        return ArgumentError::new("invalid number of arguments", if excess == 0 { None } else { Some(excess) });
    }
    if !wild_card {
        if second != 0 {
            return ArgumentError::new("invalid number of arguments", Some(second));
        }
        if count < syntax.channels {
            return ArgumentError::new("invalid number of arguments", None);
        }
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
    if valid {
        return true;
    }
    // the token that is not valid: the token in excess, a token that is neither a color nor a percentage
    let node = match item.len() {
        0 => None,
        1 => Some(item[0]),
        2 if is_color_value(item[0]) || is_percentage(item[0]) => Some(item[1]),
        2 => Some(item[0]),
        _ => Some(item[2]),
    };
    invalid_color_at(arena, token, "invalid argument in color-mix()".to_string(), errors, node)
}

/// mark a color as invalid, see [`check_color_arguments`]. returns false
pub fn invalid_color(arena: &AstArena, token: u32, message: String, errors: Option<&mut Vec<ErrorDescription>>) -> bool {
    invalid_color_at(arena, token, message, errors, None)
}

/// [`invalid_color`], the error points to `node`: the token of the color that is not valid (an argument, the operand
/// of a math function). the color when it is `None`
pub fn invalid_color_at(
    arena: &AstArena,
    token: u32,
    message: String,
    errors: Option<&mut Vec<ErrorDescription>>,
    node: Option<u32>,
) -> bool {
    arena.flags.set(token, arena.flags.get(token) | EnumAstNodeStatus::ValidationFailed);
    if let Some(errors) = errors {
        errors.push(ErrorDescription::drop(message).with_node(node.filter(|&node| node != 0).unwrap_or(token)));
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
