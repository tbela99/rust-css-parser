//! Port of `src/parser/utils/at-rule-generic.ts`.

use crate::ast::arena::{AstArena, TokenValue};
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::syntax::constants::{is_function_def_type, is_function_type};
use crate::types::ErrorDescription;
use crate::validation::match_::{drop_error, token_type_name};

/// validate the `and` / `or` / `,` structure of a generic at-rule prelude
pub fn match_generic_syntax(arena: &AstArena, stream: &[u32], options: &ParserOptions) -> (bool, Vec<ErrorDescription>) {
    let t = |x: u32| arena.data_types.get(x);
    let mut stack: Vec<u32> = Vec::new();
    let mut success = true;
    let mut expect_and_or = false;
    let mut expect_comma = false;
    let mut errors: Vec<ErrorDescription> = Vec::new();
    let mut scopes: Vec<(bool, bool)> = vec![(false, false)];
    let unexpected = |token: u32| drop_error(arena, format!("unexpected token {}", token_type_name(t(token))), token, options);
    for &token in stream {
        let tt = t(token);
        if tt == EnumToken::WhitespaceTokenType || tt == EnumToken::CommentTokenType {
            continue;
        }
        if tt == EnumToken::StartParensTokenType || is_function_def_type(tt) {
            stack.push(token);
            scopes.push((false, false));
            expect_and_or = false;
            continue;
        }
        if tt == EnumToken::EndParensTokenType {
            let top = stack.last().map(|&s| t(s));
            if top.is_none_or(|s| s != EnumToken::StartParensTokenType && !is_function_def_type(s)) {
                errors.push(unexpected(token));
                success = false;
                break;
            }
            stack.pop();
            scopes.pop();
            continue;
        }
        if tt == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), "and") {
            if !expect_and_or || scopes.last().is_some_and(|s| s.1) {
                errors.push(unexpected(token));
                success = false;
                break;
            }
            arena.data_types.set(token, EnumToken::AndTokenType);
            if let Some(s) = scopes.last_mut() {
                s.0 = true;
            }
            expect_comma = false;
            continue;
        }
        if tt == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), "or") {
            if !expect_and_or || scopes.last().is_some_and(|s| s.0) {
                errors.push(unexpected(token));
                success = false;
                break;
            }
            expect_comma = false;
            arena.data_types.set(token, EnumToken::OrTokenType);
            if let Some(s) = scopes.last_mut() {
                s.1 = true;
            }
            continue;
        }
        if tt == EnumToken::CommaTokenType {
            if !expect_comma {
                errors.push(unexpected(token));
                success = false;
                break;
            }
            stack.push(token);
            expect_comma = false;
            continue;
        }
        expect_and_or = true;
        expect_comma = true;
        if stack.last().is_some_and(|&s| t(s) == EnumToken::CommaTokenType) {
            stack.pop();
        }
    }
    if let Some(&last) = stack.last() {
        errors.push(drop_error(arena, format!("unexpected token {}", token_type_name(t(last))), last, options));
        success = false;
    }
    (success, errors)
}

/// `matchOperatorFunction()`: the whitespace that follows the `and` and `or` of a condition is mandatory:
/// `(color) and(hover)` is a function that follows a condition, it is invalid. the values of the declarations and the
/// arguments of the functions are not checked. `stream`: the tokens of the condition, the parentheses are not matched
pub fn match_operator_function(arena: &AstArena, stream: &[u32], options: &ParserOptions) -> Option<ErrorDescription> {
    // the open parentheses, true when their content is not a condition
    let mut parens: Vec<bool> = Vec::new();
    let mut previous = 0;
    for &token in stream {
        let typ = arena.data_types.get(token);
        if matches!(typ, EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
            continue;
        }
        if typ == EnumToken::StartParensTokenType {
            parens.push(false);
        } else if is_function_def_type(typ) {
            let name = arena.string_value.get(token);
            // a condition, or a media type: `screen and(color)`
            if (previous == EnumToken::EndParensTokenType || (previous == EnumToken::IdenTokenType && parens.is_empty()))
                && !parens.contains(&true)
                && (arena.string_equals_ignore_case(name, "and") || arena.string_equals_ignore_case(name, "or"))
            {
                return Some(drop_error(arena, format!("expecting a whitespace after '{}'", arena.resolve_string(name)), token, options));
            }
            parens.push(true);
        } else if typ == EnumToken::EndParensTokenType {
            parens.pop();
        } else if typ == EnumToken::ColonTokenType {
            if let Some(last) = parens.last_mut() {
                *last = true;
            }
        }
        previous = typ;
    }
    None
}

/// `separateOperators()`: add the whitespace around the `and` and `or` of a condition that is kept as tokens, the
/// condition of `if()` and the value of `@custom-media`: `(color)and (hover)` is `(color) and (hover)`
pub fn separate_operators(arena: &AstArena, tokens: &mut Vec<u32>) {
    let t = |x: u32| arena.data_types.get(x);
    let is = |x: u32, name: &str| arena.string_equals_ignore_case(arena.string_value.get(x), name);
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        let typ = t(token);
        if typ == EnumToken::ParensTokenType || (is_function_type(typ) && (is(token, "media") || is(token, "supports"))) {
            let mut children = arena.tokens(token);
            let count = children.len();
            separate_operators(arena, &mut children);
            if children.len() != count {
                arena.set_token_list(token, &children);
            }
            i += 1;
            continue;
        }
        if typ != EnumToken::IdenTokenType || !(is(token, "and") || is(token, "or")) {
            i += 1;
            continue;
        }
        // the operator follows a condition
        if tokens[..i]
            .iter()
            .rev()
            .map(|&x| t(x))
            .find(|&x| x != EnumToken::CommentTokenType)
            .is_some_and(|x| matches!(x, EnumToken::EndParensTokenType | EnumToken::ParensTokenType) || is_function_type(x))
        {
            tokens.insert(i, arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
            i += 1;
        }
        let j = i + 1 + tokens[i + 1..].iter().take_while(|&&x| t(x) == EnumToken::CommentTokenType).count();
        // a comment follows the operator: `and/**/(hover)` is not a function when the comment is removed
        if j > i + 1 && j < tokens.len() && t(tokens[j]) != EnumToken::WhitespaceTokenType {
            tokens.insert(i + 1, arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
        }
        i += 1;
    }
}
