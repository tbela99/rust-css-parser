//! Port of `src/parser/utils/nth.ts`.

use crate::ast::arena::AstArena;
use crate::ast::types::EnumToken;
use crate::utils::number::{js_number_to_string, js_parse_number};

/// an an+b expression
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NthExpression {
    /// `even`, `odd`, None for the other expressions
    pub keyword: Option<&'static str>,
    /// the step, None when the expression is an integer: `3`
    pub a: Option<f64>,
    /// the offset, None when there is none: `2n`
    pub b: Option<f64>,
    /// the number of tokens of the expression, the trailing whitespace is not counted
    pub length: usize,
}

/// true if the argument of a pseudo class function is an an+b expression. `name`: the name of the function,
/// `:nth-child`
pub fn is_nth_function(name: &str) -> bool {
    [":nth-child", ":nth-last-child", ":nth-of-type", ":nth-last-of-type"].iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// parse an an+b expression. the tokenizer splits the expression in many ways: `n-3` is an ident, `2n-3` a literal,
/// `2n- 3` a dimension and a number, `+n+3` a combinator, an ident and a number. the expression is matched against its
/// text. `tokens`: the expression ends at the last token or before the keyword `of`
pub fn parse_nth(arena: &AstArena, tokens: &[u32]) -> Option<NthExpression> {
    let mut text = String::new();
    let mut end = 0;
    for (i, &token) in tokens.iter().enumerate() {
        match arena.data_types.get(token) {
            EnumToken::CommentTokenType | EnumToken::CDOCOMMTokenType => continue,
            EnumToken::WhitespaceTokenType => {
                if !text.is_empty() {
                    text.push(' ');
                }
                continue;
            }
            EnumToken::NumberTokenType => {
                let value = arena.numeric_value.get(token);
                // the sign of a positive number is not kept: `n+3` is the ident `n` followed by the number 3
                if !(text.is_empty() || value < 0.0 || text.trim_end().ends_with(['+', '-'])) {
                    text.push('+');
                }
                text.push_str(&js_number_to_string(value));
            }
            EnumToken::DimensionTokenType => {
                text.push_str(&js_number_to_string(arena.numeric_value.get(token)));
                arena.with_string(arena.unit.get(token), |unit| text.push_str(unit));
            }
            typ @ (EnumToken::IdenTokenType | EnumToken::LiteralTokenType) => {
                let id = arena.string_value.get(token);
                if typ == EnumToken::IdenTokenType && arena.string_equals_ignore_case(id, "of") {
                    break;
                }
                arena.with_string(id, |value| text.push_str(value));
            }
            EnumToken::Add | EnumToken::Plus | EnumToken::NextSiblingCombinatorTokenType => {
                // `+ n` is invalid: the whitespace that follows a combinator is already removed from the selectors
                if text.is_empty() && tokens.get(i + 1).is_some_and(|&next| arena.get_span_end(token) != arena.get_span_start(next)) {
                    return None;
                }
                text.push('+');
            }
            EnumToken::Sub => text.push('-'),
            _ => return None,
        }
        end = i + 1;
    }
    let (keyword, a, b) = parse_text(text.trim())?;
    Some(NthExpression { keyword, a, b, length: end })
}

type NthValue = (Option<&'static str>, Option<f64>, Option<f64>);

/// `/^(?:(even|odd)|([+-]?\d+)|([+-]?\d*)n(?:\s*([+-])\s*(\d+))?)$/i`
fn parse_text(text: &str) -> Option<NthValue> {
    if text.eq_ignore_ascii_case("even") {
        return Some((Some("even"), None, None));
    }
    if text.eq_ignore_ascii_case("odd") {
        return Some((Some("odd"), None, None));
    }
    let is_digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    let Some((step, offset)) = text.split_once(['n', 'N']) else {
        let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
        return (!digits.is_empty() && is_digits(digits)).then(|| (None, None, Some(js_parse_number(text))));
    };
    if !is_digits(step.strip_prefix(['+', '-']).unwrap_or(step)) {
        return None;
    }
    let a = match step {
        "" | "+" => 1.0,
        "-" => -1.0,
        _ => js_parse_number(step),
    };
    if offset.is_empty() {
        return Some((None, Some(a), None));
    }
    let offset = offset.trim_start();
    let negative = offset.starts_with('-');
    let digits = offset.strip_prefix(['+', '-'])?.trim_start();
    if digits.is_empty() || !is_digits(digits) {
        return None;
    }
    let b = js_parse_number(digits);
    Some((None, Some(a), Some(if negative { -b } else { b })))
}
