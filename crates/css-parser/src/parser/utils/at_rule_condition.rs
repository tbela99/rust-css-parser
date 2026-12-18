//! Port of `src/parser/utils/at-rule-condition.ts`.
//!
//! the conditions of the at-rules are minified once they are parsed. the functions are shared by `@media`, `@container`,
//! `@supports`, `@when`, `@else` and `@import`. the conditions that contain a comment are kept as they are written.
//!
//! the functions that minify a list of tokens return `None` when the list is not changed

use super::eq::eq_token;
use crate::ast::arena::{AstArena, TokenField, TokenValue};
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::syntax::constants::is_function_type;
use crate::validation::match_::get_mf_info;

/// the operator of the negated comparison: `not (width <= 1024px)` is `(width > 1024px)`
fn negated_operator(operator: u8) -> Option<u8> {
    match operator {
        EnumToken::LtTokenType => Some(EnumToken::GteTokenType),
        EnumToken::LteTokenType => Some(EnumToken::GtTokenType),
        EnumToken::GtTokenType => Some(EnumToken::LteTokenType),
        EnumToken::GteTokenType => Some(EnumToken::LtTokenType),
        _ => None,
    }
}

/// the features that are false when they have this value: `not (hover: none)` is `(hover)`
fn false_value(name: &str) -> Option<&'static str> {
    match name {
        "hover" | "any-hover" | "pointer" | "any-pointer" => Some("none"),
        "prefers-reduced-motion" => Some("no-preference"),
        _ => None,
    }
}

/// minify the list of conditions of an at-rule, in fast mode too:
/// - `not (width <= 1024px)` is `(width > 1024px)`, `not (orientation: portrait)` is `(orientation: landscape)`
/// - `not (not (color))`, `((color))`, `(color) and (color)` are `(color)`
/// - `(width >= 400px) and (width <= 700px)` is `(400px <= width <= 700px)`
/// - `all and (color)` is `(color)`
///
/// `at_rule_name` is the lowercase name of the at-rule, `stream` is updated in place
pub fn minify_condition_list(arena: &AstArena, at_rule_name: &str, stream: &mut Vec<u32>, options: &ParserOptions) {
    if options.minify != Some(true) && options.fast_mode != Some(true) {
        return;
    }
    let is_media = at_rule_name == "media";
    let mut result: Vec<u32> = Vec::with_capacity(stream.len());
    let mut comma = 0;
    let mut never: Option<Vec<u32>> = None;
    let mut start = 0;
    for i in 0..=stream.len() {
        if i < stream.len() && arena.data_types.get(stream[i]) != EnumToken::CommaTokenType {
            continue;
        }
        let part = &stream[start..i];
        let minified = if is_media {
            minify_media_query(arena, part)
        } else if at_rule_name == "container" {
            minify_container_condition(arena, part)
        } else {
            minify_whole_condition(arena, part)
        };
        let part = minified.as_deref().unwrap_or(part);
        // `not all` does not match: `not all, (color)` is `(color)`
        if is_media && is_not_all(arena, part) {
            never = Some(part.to_vec());
        } else {
            if !result.is_empty() {
                result.push(comma);
            }
            result.extend_from_slice(part);
        }
        if i < stream.len() {
            comma = stream[i];
        }
        start = i + 1;
    }
    *stream = match never {
        Some(never) if result.is_empty() => never,
        _ => result,
    };
}

/// minify the arguments of `media()` and `supports()`: a feature, a declaration or a condition.
/// `supports((display: grid))` is `supports(display: grid)`
pub fn minify_condition_function(arena: &AstArena, token: u32) {
    let children = arena.tokens(token);
    let result = minify_condition(arena, &children);
    let tokens = result.as_ref().unwrap_or(&children);
    if tokens.len() == 1 && arena.data_types.get(tokens[0]) == EnumToken::ParensTokenType {
        arena.set_token_list(token, &arena.tokens(tokens[0]));
    } else if let Some(result) = result {
        arena.set_token_list(token, &result);
    }
}

/// the tokens without the whitespace, `None` when there is a comment
fn significant_tokens(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let mut result = Vec::with_capacity(tokens.len());
    for &token in tokens {
        match arena.data_types.get(token) {
            EnumToken::CommentTokenType => return None,
            EnumToken::WhitespaceTokenType => {}
            _ => result.push(token),
        }
    }
    Some(result)
}

fn is_ident(arena: &AstArena, token: u32, name: &str) -> bool {
    arena.data_types.get(token) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), name)
}

/// true if the tokens are `not` and its operand: `not (color)`, `not media(color)`. the tokens do not contain whitespace
fn is_negation(arena: &AstArena, tokens: &[u32]) -> bool {
    tokens.len() == 2
        && (arena.data_types.get(tokens[0]) == EnumToken::NotTokenType || is_ident(arena, tokens[0], "not"))
        && (arena.data_types.get(tokens[1]) == EnumToken::ParensTokenType || is_function_type(arena.data_types.get(tokens[1])))
}

fn is_not_all(arena: &AstArena, tokens: &[u32]) -> bool {
    tokens.len() == 3
        && significant_tokens(arena, tokens)
            .is_some_and(|list| list.len() == 2 && is_ident(arena, list[0], "not") && is_ident(arena, list[1], "all"))
}

/// the operator of a condition: `AndTokenType`, `OrTokenType`. 0 for the other tokens
fn logical_operator(arena: &AstArena, token: u32) -> u8 {
    if !matches!(
        arena.data_types.get(token),
        EnumToken::MediaQueryConditionTokenType | EnumToken::SupportsQueryConditionTokenType | EnumToken::WhenElseQueryConditionTokenType
    ) {
        return 0;
    }
    let operator = arena.data_types.get(arena.field(token, TokenField::Op));
    if operator == EnumToken::AndTokenType || operator == EnumToken::OrTokenType { operator } else { 0 }
}

/// the feature in parentheses with a value: `(width >= 400px)`, `(hover: none)`. 0 for the other tokens
fn feature_of(arena: &AstArena, token: u32) -> u32 {
    if arena.data_types.get(token) != EnumToken::ParensTokenType || arena.token_count(token) != 1 {
        return 0;
    }
    let feature = arena.first_token.get(token);
    if arena.data_types.get(feature) == EnumToken::MediaQueryConditionTokenType
        && logical_operator(arena, feature) == 0
        && feature_name(arena, feature) != 0
    {
        feature
    } else {
        0
    }
}

/// the name of a feature, 0 when it is not an identifier
fn feature_name(arena: &AstArena, feature: u32) -> u32 {
    let name = arena.field(feature, TokenField::L);
    if arena.data_types.get(name) == EnumToken::IdenTokenType && arena.next_sibling.get(name) == 0 { name } else { 0 }
}

/// true if the values of a feature are ordered, the custom, prefixed and unknown features are not
fn is_range_feature(name: &str) -> bool {
    if name == "inline-size" || name == "block-size" {
        return true;
    }
    if name.starts_with('-') || name.starts_with("min-") || name.starts_with("max-") {
        return false;
    }
    // the types of the media features that are compared with `<`, `<=`, `>` and `>=`
    get_mf_info(name)
        .and_then(|info| info["type"].as_str())
        .is_some_and(|typ| matches!(typ, "length" | "ratio" | "resolution" | "integer" | "number"))
}

/// minify a condition
fn minify_condition(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let list = significant_tokens(arena, tokens)?;
    if list.len() == 1 {
        let result = minify_operand(arena, list[0]);
        return (result != list[0]).then(|| vec![result]);
    }
    if is_negation(arena, &list) {
        let operand = minify_operand(arena, list[1]);
        let negated = negate(arena, operand);
        if negated != 0 {
            return Some(vec![negated]);
        }
        if operand != list[1] {
            return Some(vec![list[0], arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None), operand]);
        }
    }
    None
}

/// minify an operand of a condition, or a condition made of two operands. returns the token that replaces it
fn minify_operand(arena: &AstArena, token: u32) -> u32 {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::ParensTokenType {
        let children = arena.tokens(token);
        let result = minify_condition(arena, &children);
        let tokens = result.as_ref().unwrap_or(&children);
        // `((color))` is `(color)`
        if tokens.len() == 1 && arena.data_types.get(tokens[0]) == EnumToken::ParensTokenType {
            return tokens[0];
        }
        if let Some(result) = result {
            arena.set_token_list(token, &result);
        }
        minify_feature(arena, token);
        return token;
    }
    if typ == EnumToken::WhenElseFunctionTokenType || typ == EnumToken::SupportsFunctionTokenType {
        let name = arena.string_value.get(token);
        if arena.string_equals_ignore_case(name, "media") || arena.string_equals_ignore_case(name, "supports") {
            minify_condition_function(arena, token);
        }
        return token;
    }
    // `@supports not (display: grid)`
    if typ == EnumToken::SupportsQueryUnaryConditionTokenType {
        let operand = arena.field_tokens(token, TokenField::R);
        let result = minify_condition(arena, &operand);
        let tokens = result.as_ref().unwrap_or(&operand);
        if tokens.len() == 1 {
            let negated = negate(arena, tokens[0]);
            if negated != 0 {
                return negated;
            }
        }
        if let Some(result) = result {
            arena.set_field(token, TokenField::R, &result);
        }
        return token;
    }
    let operator = logical_operator(arena, token);
    if operator == 0 { token } else { minify_operands(arena, token, operator) }
}

/// minify `left and right`, `left or right`. the conditions are left associative: `(a) and (b) and (c)` is
/// `((a) and (b)) and (c)`
fn minify_operands(arena: &AstArena, token: u32, operator: u8) -> u32 {
    let left_tokens = arena.field_tokens(token, TokenField::L);
    let right_tokens = arena.field_tokens(token, TokenField::R);
    let left_result = minify_condition(arena, &left_tokens);
    let right_result = minify_condition(arena, &right_tokens);
    let left = left_result.as_ref().unwrap_or(&left_tokens);
    let right = right_result.as_ref().unwrap_or(&right_tokens);
    if left.len() == 1 && right.len() == 1 {
        // `(color) and (color)` is `(color)`
        let mut operand = left[0];
        while operand != 0 {
            let is_condition = logical_operator(arena, operand) == operator;
            if eq_token(arena, if is_condition { arena.field(operand, TokenField::R) } else { operand }, right[0]) {
                return left[0];
            }
            operand = if is_condition { arena.field(operand, TokenField::L) } else { 0 };
        }
        if operator == EnumToken::AndTokenType {
            let is_condition = logical_operator(arena, left[0]) == operator;
            let range = merge_range(arena, if is_condition { arena.field(left[0], TokenField::R) } else { left[0] }, right[0]);
            if range != 0 {
                if !is_condition {
                    return range;
                }
                arena.set_field(left[0], TokenField::R, &[range]);
                return left[0];
            }
        }
    }
    if let Some(left) = left_result {
        arena.set_field(token, TokenField::L, &left);
    }
    if let Some(right) = right_result {
        arena.set_field(token, TokenField::R, &right);
    }
    token
}

/// merge a lower bound and an upper bound of the same feature: `(width >= 400px) and (width < 700px)` is
/// `(400px <= width < 700px)`. the operators of a range have the same direction: two lower bounds, or two upper bounds
/// are not merged. returns 0 when the features are not merged
fn merge_range(arena: &AstArena, left: u32, right: u32) -> u32 {
    let mut lower = feature_of(arena, left);
    let mut upper = if lower == 0 { 0 } else { feature_of(arena, right) };
    if upper == 0
        || arena.lower_string_id(arena.string_value.get(feature_name(arena, lower)))
            != arena.lower_string_id(arena.string_value.get(feature_name(arena, upper)))
    {
        return 0;
    }
    if is_upper_bound(arena, lower) {
        (lower, upper) = (upper, lower);
    }
    if !is_lower_bound(arena, lower) || !is_upper_bound(arena, upper) {
        return 0;
    }
    let range = arena.create_token(EnumToken::MediaRangeQueryTokenType, TokenValue::None, None);
    let parens = arena.create_token(EnumToken::ParensTokenType, TokenValue::None, None);
    let operator = arena.field(lower, TokenField::Op);
    // the value is written before the name: `width >= 400px` is `400px <= width`
    arena.data_types.set(
        operator,
        if arena.data_types.get(operator) == EnumToken::GteTokenType { EnumToken::LteTokenType } else { EnumToken::LtTokenType },
    );
    arena.set_token_list(arena.field_list(range, TokenField::L), &arena.field_tokens(lower, TokenField::R));
    arena.set_token_list(arena.field_list(range, TokenField::Val), &arena.field_tokens(lower, TokenField::L));
    arena.set_token_list(arena.field_list(range, TokenField::Op), &[operator]);
    arena.set_token_list(arena.field_list(range, TokenField::Op2), &[arena.field(upper, TokenField::Op)]);
    arena.set_token_list(arena.field_list(range, TokenField::R), &arena.field_tokens(upper, TokenField::R));
    arena.span_location(range, left, right);
    arena.set_token_list(parens, &[range]);
    arena.copy_location(parens, range);
    parens
}

fn is_lower_bound(arena: &AstArena, feature: u32) -> bool {
    matches!(arena.data_types.get(arena.field(feature, TokenField::Op)), EnumToken::GtTokenType | EnumToken::GteTokenType)
}

fn is_upper_bound(arena: &AstArena, feature: u32) -> bool {
    matches!(arena.data_types.get(arena.field(feature, TokenField::Op)), EnumToken::LtTokenType | EnumToken::LteTokenType)
}

/// `(color > 0)` and `(color >= 1)` are `(color)`
fn minify_feature(arena: &AstArena, token: u32) {
    let feature = feature_of(arena, token);
    if feature == 0 {
        return;
    }
    let name = feature_name(arena, feature);
    if !is_ident(arena, name, "color") {
        return;
    }
    let value = arena.field(feature, TokenField::R);
    let operator = arena.data_types.get(arena.field(feature, TokenField::Op));
    if arena.data_types.get(value) == EnumToken::NumberTokenType
        && arena.next_sibling.get(value) == 0
        && !arena.has_fraction(value)
        && ((operator == EnumToken::GtTokenType && arena.numeric_value.get(value) == 0.0)
            || (operator == EnumToken::GteTokenType && arena.numeric_value.get(value) == 1.0))
    {
        arena.set_token_list(token, &[name]);
    }
}

/// the negation of a condition in parentheses that is written without `not`. the token is updated in place.
/// returns 0 when there is no such condition
fn negate(arena: &AstArena, token: u32) -> u32 {
    if arena.data_types.get(token) != EnumToken::ParensTokenType {
        return 0;
    }
    let feature = feature_of(arena, token);
    if feature == 0 {
        // `not (not (color))` is `(color)`
        let Some(list) = significant_tokens(arena, &arena.tokens(token)) else {
            return 0;
        };
        if is_negation(arena, &list) {
            return list[1];
        }
        if list.len() == 1 && arena.data_types.get(list[0]) == EnumToken::SupportsQueryUnaryConditionTokenType {
            let operand = arena.field_tokens(list[0], TokenField::R);
            return if operand.len() == 1 { operand[0] } else { 0 };
        }
        return 0;
    }
    let name_token = feature_name(arena, feature);
    let name = arena.resolve_string(arena.lower_string_id(arena.string_value.get(name_token)));
    let name: &str = &name;
    let operator = arena.field(feature, TokenField::Op);
    if arena.data_types.get(operator) != EnumToken::ColonTokenType {
        return match negated_operator(arena.data_types.get(operator)) {
            Some(negated) if is_range_feature(name) => {
                arena.data_types.set(operator, negated);
                token
            }
            _ => 0,
        };
    }
    let value = arena.field(feature, TokenField::R);
    if arena.next_sibling.get(value) != 0 {
        return 0;
    }
    if name == "orientation" {
        let negated = if is_ident(arena, value, "portrait") {
            "landscape"
        } else if is_ident(arena, value, "landscape") {
            "portrait"
        } else {
            return 0;
        };
        arena.string_value.set(value, arena.intern_string(negated));
        return token;
    }
    if false_value(name).is_some_and(|false_value| is_ident(arena, value, false_value)) {
        arena.set_token_list(token, &[name_token]);
        return token;
    }
    0
}

/// the parentheses around a whole condition are removed: `(not (color))` is `not (color)`
fn unwrap_condition(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    if tokens.len() != 1 || arena.data_types.get(tokens[0]) != EnumToken::ParensTokenType {
        return None;
    }
    let children = arena.tokens(tokens[0]);
    let list = significant_tokens(arena, &children)?;
    if is_negation(arena, &list) {
        return Some(children);
    }
    (list.len() == 1
        && (logical_operator(arena, list[0]) != 0 || arena.data_types.get(list[0]) == EnumToken::SupportsQueryUnaryConditionTokenType))
        .then_some(list)
}

/// minify a condition and remove the parentheses around it
fn minify_whole_condition(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let result = minify_condition(arena, tokens);
    unwrap_condition(arena, result.as_deref().unwrap_or(tokens)).or(result)
}

/// minify a container condition, the name of the container is kept: `foo ((width > 1px))` is `foo (width > 1px)`
fn minify_container_condition(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let list = significant_tokens(arena, tokens)?;
    if list.len() < 2 || arena.data_types.get(list[0]) != EnumToken::IdenTokenType || is_ident(arena, list[0], "not") {
        return minify_whole_condition(arena, tokens);
    }
    let start = tokens.iter().position(|&token| token == list[1]).unwrap_or(0);
    let condition = minify_whole_condition(arena, &tokens[start..])?;
    let mut result = vec![list[0], arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None)];
    result.extend(condition);
    Some(result)
}

/// minify a media query: `[not | only]? <media-type> [and <condition>]*`, or a condition
fn minify_media_query(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let list = significant_tokens(arena, tokens)?;
    let query = *list.last()?;
    if list.len() > 2 || logical_operator(arena, query) == 0 {
        return minify_whole_condition(arena, tokens);
    }
    let result = minify_operand(arena, query);
    // the condition that contains the media type, and the condition that contains it
    let mut first = result;
    let mut parent = 0;
    while logical_operator(arena, arena.field(first, TokenField::L)) != 0 {
        parent = first;
        first = arena.field(first, TokenField::L);
    }
    let is_all = logical_operator(arena, first) != 0 && is_ident(arena, arena.field(first, TokenField::L), "all");
    if list.len() == 1 {
        if !is_all {
            return (result != query).then(|| vec![result]);
        }
        // `all and (color)` is `(color)`
        let condition = arena.field_tokens(first, TokenField::R);
        if parent == 0 {
            return unwrap_condition(arena, &condition).or(Some(condition));
        }
        arena.set_field(parent, TokenField::L, &condition);
        return Some(vec![result]);
    }
    // `not all and (width <= 1024px)` is `(width > 1024px)`. the query is kept when the negation requires `not`:
    // `not (color)` is not supported by the browsers that support `not all and (color)`
    if is_all && parent == 0 && is_ident(arena, list[0], "not") {
        let negated = negate(arena, arena.field(first, TokenField::R));
        if negated != 0 {
            return unwrap_condition(arena, &[negated]).or(Some(vec![negated]));
        }
    }
    (result != query).then(|| vec![list[0], arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None), result])
}
