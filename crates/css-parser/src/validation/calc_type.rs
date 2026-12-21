//! Port of `src/validation/calc-type.ts`.
//!
//! The type of a math function (CSS Values 4, "Type Checking"): the type of its result, a length, an angle, a number,
//! ..., checked against the type expected by the syntax. `width: atan2(1px, 2px)` is invalid: an angle is not a
//! length. `rotate: calc(10% + 1deg)` is invalid: the syntax of `rotate` does not accept percentages. the
//! trigonometric functions (`sin()`, `cos()`, `tan()`, `asin()`, `acos()`, `atan()`, `atan2()`) accept numbers and
//! angles, not percentages: `width: calc(sin(10%) * 1px)` is invalid.
//!
//! A type is the exponents of the base types (a length times a length is a length², divided by a length it is a
//! length). A percentage is a base type until it is added to another type: `10% + 1px` is a length (the percentage is
//! resolved against a length). The values that cannot be typed (`var()`, `env()`, an unknown function or unit) are not
//! checked.

use crate::ast::arena::{AstArena, TokenField};
use crate::ast::strings::SharedStr;
use crate::ast::types::EnumToken;
use crate::syntax::constants::is_function_def_type;

/// the base types: index of the exponents in a [`CalcType`]
const LENGTH: usize = 0;
const ANGLE: usize = 1;
const TIME: usize = 2;
const FREQUENCY: usize = 3;
const RESOLUTION: usize = 4;
const FLEX: usize = 5;
const PERCENT: usize = 6;
const COUNT: usize = 7;

/// the exponents of the base types
type CalcType = [i32; COUNT];

/// the type of a calculation: its type, and whether it contains a percentage
#[derive(Clone, Copy)]
struct Typed {
    typ: CalcType,
    percent: bool,
}

/// the type of a value: a type, unknown (not checked), or invalid (`1px + 1deg`)
#[derive(Clone, Copy)]
enum TypeResult {
    Typed(Typed),
    Unknown,
    Invalid,
}

use TypeResult::{Invalid, Unknown};

/// the keywords that are numbers in a calculation
const NUMBER_KEYWORDS: [&str; 5] = ["e", "pi", "infinity", "-infinity", "nan"];

/// the math functions that are not calculations: their arguments are not checked
const NOT_CALCULATIONS: [&str; 3] = ["minmax", "repeat", "fit-content"];

fn number_type(percent: bool) -> TypeResult {
    TypeResult::Typed(Typed { typ: [0; COUNT], percent })
}

fn base_type(base: usize) -> Typed {
    let mut typ = [0; COUNT];
    typ[base] = 1;
    Typed { typ, percent: base == PERCENT }
}

/// the base type of a numeric token type
fn token_base(t: u8) -> Option<usize> {
    match t {
        EnumToken::LengthTokenType => Some(LENGTH),
        EnumToken::AngleTokenType => Some(ANGLE),
        EnumToken::TimeTokenType => Some(TIME),
        EnumToken::FrequencyTokenType => Some(FREQUENCY),
        EnumToken::ResolutionTokenType => Some(RESOLUTION),
        EnumToken::FlexTokenType => Some(FLEX),
        EnumToken::PercentageTokenType => Some(PERCENT),
        _ => None,
    }
}

/// the base type of a type that is a single base type with the exponent 1
fn single(typ: &CalcType) -> Option<usize> {
    let mut base = None;
    for (i, &exponent) in typ.iter().enumerate() {
        if exponent == 0 {
            continue;
        }
        if exponent != 1 || base.is_some() {
            return None;
        }
        base = Some(i);
    }
    base
}

fn is_number_type(typ: &CalcType) -> bool {
    typ.iter().all(|&exponent| exponent == 0)
}

/// add two types (`+`, `-`, the arguments of `min()`, `max()`, `clamp()`, ...): the types are the same, or one is a
/// percentage and the other is a base type (the percentage is resolved against it)
fn add(a: TypeResult, b: TypeResult) -> TypeResult {
    let (a, b) = match (a, b) {
        (Invalid, _) | (_, Invalid) => return Invalid,
        (Unknown, _) | (_, Unknown) => return Unknown,
        (TypeResult::Typed(a), TypeResult::Typed(b)) => (a, b),
    };
    let percent = a.percent || b.percent;
    if a.typ == b.typ {
        return TypeResult::Typed(Typed { typ: a.typ, percent });
    }
    match (single(&a.typ), single(&b.typ)) {
        (Some(PERCENT), Some(_)) => TypeResult::Typed(Typed { typ: b.typ, percent }),
        (Some(_), Some(PERCENT)) => TypeResult::Typed(Typed { typ: a.typ, percent }),
        _ => Invalid,
    }
}

/// multiply (`*`, sign 1) or divide (`/`, sign -1) two types: the exponents are added or subtracted
fn multiply(a: TypeResult, b: TypeResult, sign: i32) -> TypeResult {
    let (a, b) = match (a, b) {
        (Invalid, _) | (_, Invalid) => return Invalid,
        (Unknown, _) | (_, Unknown) => return Unknown,
        (TypeResult::Typed(a), TypeResult::Typed(b)) => (a, b),
    };
    let mut typ = a.typ;
    for i in 0..COUNT {
        typ[i] += sign * b.typ[i];
    }
    TypeResult::Typed(Typed { typ, percent: a.percent || b.percent })
}

/// an argument of a math function: its type, and its name when it is an identifier (`none` of `clamp()`, the rounding
/// strategy of `round()`)
struct Argument {
    typed: TypeResult,
    ident: Option<SharedStr>,
}

impl Argument {
    fn typed(typed: TypeResult) -> Self {
        Self { typed, ident: None }
    }
}

/// the type of the arguments of a function, added (`min()`, `max()`, `clamp()`, `hypot()`, `mod()`, `atan2()`, ...)
fn same_type<'a>(args: impl IntoIterator<Item = &'a Argument>) -> TypeResult {
    let mut result: Option<TypeResult> = None;
    for arg in args {
        result = Some(match result {
            None => arg.typed,
            Some(r) => add(r, arg.typed),
        });
    }
    result.unwrap_or(Unknown)
}

/// true if a type is a number (`sin()` accepts a number or an angle)
fn is_number(typed: TypeResult, angle: bool) -> bool {
    match typed {
        Unknown => true,
        Invalid => false,
        TypeResult::Typed(t) => match single(&t.typ) {
            None => is_number_type(&t.typ),
            Some(base) => angle && base == ANGLE,
        },
    }
}

/// the type of a math function
fn function_type(name: &str, args: &[Argument]) -> TypeResult {
    match name {
        "calc" | "abs" => {
            if args.len() == 1 {
                args[0].typed
            } else {
                Unknown
            }
        }
        "min" | "max" | "hypot" | "mod" | "rem" => same_type(args),
        // `none` is an argument of clamp()
        "clamp" => same_type(args.iter().filter(|arg| arg.ident.as_deref() != Some("none"))),
        "round" => {
            // the rounding strategy: nearest, up, down, to-zero
            let strategy = args.first().and_then(|arg| arg.ident.as_deref()).is_some_and(|ident| !NUMBER_KEYWORDS.contains(&ident));
            same_type(args.iter().skip(if strategy { 1 } else { 0 }))
        }
        "sign" => match args {
            [arg] => match arg.typed {
                TypeResult::Typed(t) => number_type(t.percent),
                other => other,
            },
            _ => Unknown,
        },
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" => {
            let typed = if args.len() == 1 { args[0].typed } else { Unknown };
            let trigonometric = matches!(name, "sin" | "cos" | "tan");
            // sin(), cos() and tan() accept a number or an angle, the inverse functions a number. a percentage is not
            // accepted: sin(10%), sin(10% + 1deg), sin(10% / 10%)
            if !is_number(typed, trigonometric) || matches!(typed, TypeResult::Typed(t) if t.percent) {
                return Invalid;
            }
            match typed {
                TypeResult::Typed(t) => {
                    let mut result = if trigonometric { Typed { typ: [0; COUNT], percent: false } } else { base_type(ANGLE) };
                    result.percent = t.percent;
                    TypeResult::Typed(result)
                }
                other => other,
            }
        }
        "atan2" => match same_type(args) {
            // the arguments have the same type: the angle of the vector (x, y). a percentage is not accepted
            TypeResult::Typed(t) if t.percent => Invalid,
            TypeResult::Typed(t) => {
                let mut result = base_type(ANGLE);
                result.percent = t.percent;
                TypeResult::Typed(result)
            }
            other => other,
        },
        "pow" | "sqrt" | "log" | "exp" => {
            let mut percent = false;
            for arg in args {
                if !is_number(arg.typed, false) {
                    return Invalid;
                }
                match arg.typed {
                    TypeResult::Typed(t) => percent |= t.percent,
                    _ => return Unknown,
                }
            }
            number_type(percent)
        }
        _ => Unknown,
    }
}

/// the arguments of a parsed function: the tokens between the commas, without the whitespace and the comments
fn arguments_of(arena: &AstArena, token: u32) -> Vec<Vec<u32>> {
    let mut args: Vec<Vec<u32>> = vec![Vec::new()];
    let mut child = arena.first_token.get(token);
    while child != 0 {
        match arena.data_types.get(child) {
            EnumToken::CommaTokenType => args.push(Vec::new()),
            EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType => {}
            _ => args.last_mut().expect("an argument").push(child),
        }
        child = arena.next_sibling.get(child);
    }
    args
}

/// an argument of a parsed function: a single value. a sequence of tokens is not typed
fn argument_of(arena: &AstArena, tokens: &[u32]) -> Argument {
    match tokens {
        [token] => Argument {
            typed: token_type(arena, *token),
            ident: (arena.data_types.get(*token) == EnumToken::IdenTokenType).then(|| lower(arena, *token)),
        },
        _ => Argument::typed(Unknown),
    }
}

fn lower(arena: &AstArena, token: u32) -> SharedStr {
    arena.resolve_string(arena.lower_string_id(arena.string_value.get(token)))
}

/// the type of a parsed math function
fn tree_function_type(arena: &AstArena, token: u32) -> TypeResult {
    let name = lower(arena, token);
    if NOT_CALCULATIONS.contains(&name.as_str()) {
        return Unknown;
    }
    let args: Vec<Argument> = arguments_of(arena, token).iter().map(|tokens| argument_of(arena, tokens)).collect();
    function_type(&name, &args)
}

/// the type of a token of a calculation
fn token_type(arena: &AstArena, token: u32) -> TypeResult {
    let t = arena.data_types.get(token);
    match t {
        EnumToken::NumberTokenType
        | EnumToken::FractionTokenType
        | EnumToken::InfinityTokenType
        | EnumToken::NegativeInfinityTokenType
        | EnumToken::NaNTokenType => number_type(false),
        EnumToken::IdenTokenType => {
            if NUMBER_KEYWORDS.contains(&lower(arena, token).as_str()) {
                number_type(false)
            } else {
                Unknown
            }
        }
        EnumToken::BinaryExpressionTokenType => {
            let l = token_type(arena, arena.field(token, TokenField::L));
            let r = token_type(arena, arena.field(token, TokenField::R));
            match arena.numeric_value.get(token) as u8 {
                EnumToken::Add | EnumToken::Sub => add(l, r),
                EnumToken::Mul => multiply(l, r, 1),
                EnumToken::Div => multiply(l, r, -1),
                _ => Unknown,
            }
        }
        EnumToken::ListTokenType | EnumToken::ParensTokenType => {
            let args = arguments_of(arena, token);
            if args.len() == 1 {
                argument_of(arena, &args[0]).typed
            } else {
                Unknown
            }
        }
        EnumToken::MathFunctionTokenType => tree_function_type(arena, token),
        _ => token_base(t).map_or(Unknown, |base| TypeResult::Typed(base_type(base))),
    }
}

/// the type of a math function that is a range of tokens: the function, its arguments and the closing parenthesis
/// (`atan2(` `10%` `,` `20%` `)`), the operators are tokens (`+`, `-`, `*`, `/`)
struct RangeParser<'a> {
    arena: &'a AstArena,
    tokens: &'a [u32],
    index: usize,
}

impl RangeParser<'_> {
    /// the type of the range, unknown when it is not a single math function
    fn parse(&mut self) -> TypeResult {
        let result = self.primary();
        self.skip();
        if self.index == self.tokens.len() {
            result.typed
        } else {
            Unknown
        }
    }

    fn skip(&mut self) {
        while self.index < self.tokens.len()
            && matches!(self.arena.data_types.get(self.tokens[self.index]), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)
        {
            self.index += 1;
        }
    }

    /// the type of the token at the current position, skipping the whitespace and the comments
    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.tokens.get(self.index).map(|&tk| self.arena.data_types.get(tk))
    }

    /// the operator at the current position: `+`, `-`, `*`, `/`
    fn operator(&mut self) -> Option<char> {
        match self.peek()? {
            EnumToken::Plus | EnumToken::Add => Some('+'),
            EnumToken::Sub => Some('-'),
            EnumToken::Star | EnumToken::Mul => Some('*'),
            EnumToken::Div => Some('/'),
            EnumToken::LiteralTokenType | EnumToken::DelimTokenType => {
                let token = self.tokens[self.index];
                self.arena.with_string(self.arena.string_value.get(token), |s| match s {
                    "+" => Some('+'),
                    "-" => Some('-'),
                    "*" => Some('*'),
                    "/" => Some('/'),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    /// a sum: products separated by `+` and `-`
    fn sum(&mut self) -> Argument {
        let mut result = self.product();
        while matches!(self.operator(), Some('+' | '-')) {
            self.index += 1;
            result = Argument::typed(add(result.typed, self.product().typed));
        }
        result
    }

    /// a product: values separated by `*` and `/`
    fn product(&mut self) -> Argument {
        let mut result = self.primary();
        while let Some(op @ ('*' | '/')) = self.operator() {
            self.index += 1;
            result = Argument::typed(multiply(result.typed, self.primary().typed, if op == '*' { 1 } else { -1 }));
        }
        result
    }

    /// a value: a number, a dimension, a keyword, a parenthesized sum or a function
    fn primary(&mut self) -> Argument {
        let Some(t) = self.peek() else {
            return Argument::typed(Unknown);
        };
        let token = self.tokens[self.index];
        if t == EnumToken::StartParensTokenType {
            self.index += 1;
            let result = self.sum();
            if self.peek() == Some(EnumToken::EndParensTokenType) {
                self.index += 1;
            }
            return Argument::typed(result.typed);
        }
        if t == EnumToken::MathFunctionTokenDefType {
            self.index += 1;
            let name = lower(self.arena, token);
            let mut args: Vec<Argument> = Vec::new();
            while self.peek().is_some_and(|t| t != EnumToken::EndParensTokenType) {
                args.push(self.sum());
                if self.peek() == Some(EnumToken::CommaTokenType) {
                    self.index += 1;
                } else if self.peek() != Some(EnumToken::EndParensTokenType) {
                    // not a calculation: the rest of the function is skipped
                    self.close(1);
                    return Argument::typed(Unknown);
                }
            }
            self.index += 1;
            return Argument::typed(if NOT_CALCULATIONS.contains(&name.as_str()) { Unknown } else { function_type(&name, &args) });
        }
        self.index += 1;
        // a function that is not a math function (var(), env(), ...): not typed
        if is_function_def_type(t) {
            self.close(1);
            return Argument::typed(Unknown);
        }
        Argument {
            typed: token_type(self.arena, token),
            ident: (t == EnumToken::IdenTokenType).then(|| lower(self.arena, token)),
        }
    }

    /// skip the tokens up to the parenthesis that closes the current function
    fn close(&mut self, mut depth: usize) {
        while self.index < self.tokens.len() && depth > 0 {
            let t = self.arena.data_types.get(self.tokens[self.index]);
            self.index += 1;
            if t == EnumToken::EndParensTokenType {
                depth -= 1;
            } else if t == EnumToken::StartParensTokenType || is_function_def_type(t) {
                depth += 1;
            }
        }
    }
}

/// true if two values of a calculation can be added (`+`, `-`): they have the same type, or one is a percentage and the
/// other is a base type (`0% + 1px`, `0px + 1em`). `0px + 1s` and `0 + 1px` cannot be added. the values that cannot be
/// typed (`var()`) can be added
pub fn can_add(arena: &AstArena, a: u32, b: u32) -> bool {
    !matches!(add(token_type(arena, a), token_type(arena, b)), Invalid)
}

/// the type of a syntax: its base type (None: a number), and whether it accepts percentages
fn expected(syntax: &str) -> Option<(Option<usize>, bool)> {
    Some(match syntax {
        "number" | "integer" | "zero" => (None, false),
        "percentage" => (Some(PERCENT), true),
        "length" => (Some(LENGTH), false),
        "length-percentage" => (Some(LENGTH), true),
        "angle" => (Some(ANGLE), false),
        "angle-percentage" => (Some(ANGLE), true),
        "time" => (Some(TIME), false),
        "time-percentage" => (Some(TIME), true),
        "frequency" => (Some(FREQUENCY), false),
        "frequency-percentage" => (Some(FREQUENCY), true),
        "resolution" => (Some(RESOLUTION), false),
        "flex" => (Some(FLEX), false),
        _ => return None,
    })
}

/// a math function: a parsed function token, or a range of tokens (the function, its arguments and the closing
/// parenthesis)
pub enum CalcTokens<'a> {
    /// a function token
    Token(u32),
    /// the tokens of the function
    Range(&'a [u32]),
}

/// true if the type of a math function is the type of the syntax (`<angle>`, `<length-percentage>`, ...). the types
/// that are not checked (`<calc-sum>`, `<dimension>`, ...) and the values that cannot be typed are accepted
pub fn matches_calc_type(arena: &AstArena, tokens: CalcTokens, syntax: &str) -> bool {
    let Some((target, percentages)) = expected(syntax) else {
        return true;
    };
    let typed = match tokens {
        CalcTokens::Range(range) => RangeParser { arena, tokens: range, index: 0 }.parse(),
        CalcTokens::Token(token) if arena.data_types.get(token) == EnumToken::MathFunctionTokenType => token_type(arena, token),
        CalcTokens::Token(_) => Unknown,
    };
    let typed = match typed {
        Unknown => return true,
        Invalid => return false,
        TypeResult::Typed(t) => t,
    };
    // a percentage in a syntax that does not accept percentages is not resolved: `rotate: atan2(10%, 20%)`
    if typed.percent && !percentages {
        return false;
    }
    match target {
        None => is_number_type(&typed.typ),
        // a percentage type is a percentage, or the type the percentage is resolved against
        Some(base) => {
            let single = single(&typed.typ);
            single == Some(base) || (percentages && single == Some(PERCENT))
        }
    }
}
