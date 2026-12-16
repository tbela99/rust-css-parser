//! Port of `src/parser/utils/at-rule-container.ts`.

use crate::ast::arena::{AstArena, TokenField, TokenValue};
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::parser::utils::text::equals_ignore_case;
use crate::syntax::constants::{is_function_def_type, mFGT, mFLT, tokens_func_def_map};
use crate::types::ErrorDescription;
use crate::validation::config::get_syntax_rule;
use crate::ast::math::expression::{build_expression, evaluate};
use crate::validation::match_::{create_validation_context, drop_error, match_all_syntaxes, trim_array, without_comma_whitespace};
use crate::validation::parser::typedef::ValidationSyntaxGroupEnum;

fn trimmed(arena: &AstArena, v: &[u32]) -> Vec<u32> {
    let mut v = v.to_vec();
    trim_array(arena, &mut v);
    v
}

fn slice(v: &[u32], start: isize, end: isize) -> Vec<u32> {
    let len = v.len() as isize;
    let norm = |i: isize| if i < 0 { (len + i).max(0) } else { i.min(len) } as usize;
    let (s, e) = (norm(start), norm(end));
    if s < e {
        v[s..e].to_vec()
    } else {
        Vec::new()
    }
}

fn index_of(v: &[u32], value: Option<u32>) -> isize {
    value.and_then(|value| v.iter().position(|&x| x == value)).map_or(-1, |i| i as isize)
}

fn is_ws(arena: &AstArena, t: u32) -> bool {
    matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)
}

/// parse the prelude of `@container`
pub fn parse_at_rule_container_query_list(arena: &AstArena, stream: &mut Vec<u32>, context: u32, options: &ParserOptions) -> (bool, Vec<ErrorDescription>) {
    let t = |x: u32| arena.data_types.get(x);
    let ty = |v: &Vec<u32>, i: usize| v.get(i).map(|&x| t(x));
    let mut match_count = 0;
    let has_errors = false;
    let mut errors: Vec<ErrorDescription> = Vec::new();
    let rules = get_syntax_rule(ValidationSyntaxGroupEnum::AtRules, &format!("@{}", arena.get_name(context)));
    let syntax: Option<Vec<_>> = rules.and_then(|r| r.get_prelude_rules()).map(|p| p.iter().skip(1).cloned().collect());
    let mut parts: Vec<Vec<u32>> = vec![Vec::new()];
    let mut commas: Vec<u32> = Vec::new();
    for &token in stream.iter() {
        let typ = t(token);
        if typ == EnumToken::CommaTokenType && match_count == 0 {
            parts.push(Vec::new());
            commas.push(token);
            continue;
        }
        parts.last_mut().unwrap().push(token);
        if typ == EnumToken::StartParensTokenType || is_function_def_type(typ) {
            match_count += 1;
        } else if typ == EnumToken::EndParensTokenType && match_count > 0 {
            match_count -= 1;
        }
    }
    let result = match_all_syntaxes(arena, syntax.as_deref(), &create_validation_context(arena, stream), options);
    if !result.success {
        errors.extend(result.errors);
        return (false, errors);
    }
    for part in parts.iter_mut() {
        let stream = part.clone();
        let mut success = true;
        let mut scopes: Vec<(bool, bool)> = vec![(false, false)];
        let mut stack: Vec<u32> = Vec::new();
        // the calc() expression that is closed is malformed, see below
        let mut calc_malformed = false;
        let mut tokens: Vec<u32> = Vec::new();
        let mut expect_and_or = false;
        let mut i = 0usize;
        while i < stream.len() && is_ws(arena, stream[i]) {
            tokens.push(stream[i]);
            i += 1;
        }
        // the name, or `not`. the name may be followed by `not`: `foo not (width > 400px)`
        for count in 0..2 {
            if ty(&stream, i) != Some(EnumToken::IdenTokenType)
                || (count == 1 && !arena.string_equals_ignore_case(arena.string_value.get(stream[i]), "not"))
            {
                break;
            }
            tokens.push(stream[i]);
            i += 1;
            while i < stream.len() && is_ws(arena, stream[i]) {
                tokens.push(stream[i]);
                i += 1;
            }
        }
        if i < stream.len() && t(stream[i]) != EnumToken::StartParensTokenType && t(stream[i]) != EnumToken::ContainerFunctionTokenDefType {
            return (false, vec![drop_error(arena, "expecting <container-condition>".into(), stream[i], options)]);
        }
        while i < stream.len() {
            let current = stream[i];
            tokens.push(current);
            if is_ws(arena, current) {
                i += 1;
                continue;
            }
            if expect_and_or && t(current) == EnumToken::CommaTokenType {
                success = false;
                errors.push(drop_error(arena, "expecting <and>, <or> or comma".into(), current, options));
                break;
            }
            if t(current) == EnumToken::StartParensTokenType || is_function_def_type(t(current)) {
                scopes.push((false, false));
                stack.push(current);
                i += 1;
                continue;
            }
            // the top of the stack is a calc() expression, an expression in parentheses in a calc() expression or an
            // operator of the expression: the operators are checked. an operator is on the stack until the next operator
            // or `)`, like `(` until `)`: one value follows the operator, or the start of the expression. `calc(1px +)`,
            // `calc( + 1px)`, `calc(1px 2px)` are malformed
            // the expression is the top of the stack, or the entry under the parentheses on top of the stack
            let open = match stack.len() {
                0 => 0,
                n if n > 1 && t(stack[n - 1]) == EnumToken::StartParensTokenType => stack[n - 2],
                n => stack[n - 1],
            };
            let mut expression = open != 0
                && (matches!(t(open), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div)
                    || (t(open) == EnumToken::MathFunctionTokenDefType && arena.string_equals_ignore_case(arena.string_value.get(open), "calc")));
            if expression {
                match t(current) {
                    EnumToken::Plus => arena.data_types.set(current, EnumToken::Add),
                    EnumToken::Star => arena.data_types.set(current, EnumToken::Mul),
                    EnumToken::LiteralTokenType => {
                        if arena.string_equals(arena.string_value.get(current), "-") {
                            arena.data_types.set(current, EnumToken::Sub);
                        } else if arena.string_equals(arena.string_value.get(current), "/") {
                            arena.data_types.set(current, EnumToken::Div);
                        }
                    }
                    _ => {}
                }
                let operator = matches!(t(current), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div);
                if operator || t(current) == EnumToken::EndParensTokenType {
                    let open = stack[stack.len() - 1];
                    let mut values = 0;
                    let mut j = tokens.len() - 1;
                    while j > 0 && tokens[j - 1] != open {
                        j -= 1;
                        if !is_ws(arena, tokens[j]) {
                            values += 1;
                        }
                    }
                    if values != 1 {
                        calc_malformed = true;
                    }
                    if matches!(t(open), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div) {
                        stack.pop();
                    }
                }
                // the operands and the operators are the arguments of calc(), they are not read as a query
                if t(current) != EnumToken::EndParensTokenType {
                    if operator {
                        stack.push(current);
                    }
                    i += 1;
                    continue;
                }
                // the calc() expression is closed, not the parentheses
                expression = stack.last().is_some_and(|&s| t(s) == EnumToken::MathFunctionTokenDefType);
            }
            let top = |stack: &Vec<u32>| stack.last().map(|&s| t(s));
            'sw: {
                match t(current) {
                    EnumToken::ColonTokenType
                    | EnumToken::LtTokenType
                    | EnumToken::LteTokenType
                    | EnumToken::GtTokenType
                    | EnumToken::GteTokenType
                    | EnumToken::DelimTokenType => stack.push(current),
                    EnumToken::IdenTokenType => {
                        let val = arena.resolve_string(arena.lower_string_id(arena.string_value.get(current)));
                        if val == "not" {
                            arena.data_types.set(current, EnumToken::NotTokenType);
                            stack.push(current);
                        } else if val == "and" || val == "or" {
                            let op = if val == "and" { EnumToken::AndTokenType } else { EnumToken::OrTokenType };
                            arena.data_types.set(current, op);
                            // `and` and `or` are not mixed
                            if scopes.len() == 1 && (if val == "or" { scopes[0].0 } else { scopes[0].1 }) {
                                success = false;
                                errors.push(drop_error(arena, "cannot mix <and> and <or> at the same level".into(), current, options));
                                break 'sw;
                            }
                            if let Some(scope) = scopes.last_mut() {
                                if op == EnumToken::AndTokenType {
                                    scope.0 = true;
                                } else {
                                    scope.1 = true;
                                }
                            }
                            stack.push(current);
                        }
                    }
                    EnumToken::EndParensTokenType => {
                        let is_range_op = |s: u8| mFGT.contains(&s) || mFLT.contains(&s);
                        // a range with two operators: `(400px < width < 700px)`
                        if stack.len() > 2 && is_range_op(t(stack[stack.len() - 1])) && is_range_op(t(stack[stack.len() - 2])) {
                            let op2 = stack.pop().unwrap();
                            let op = stack.pop().unwrap();
                            let index0 = index_of(&tokens, stack.last().copied());
                            let index1 = index_of(&tokens, Some(op));
                            let index2 = index_of(&tokens, Some(op2));
                            let left = trimmed(arena, &slice(&tokens, index0 + 1, index1));
                            let names = trimmed(arena, &slice(&tokens, index1 + 1, index2));
                            let right = trimmed(arena, &slice(&tokens, index2 + 1, tokens.len() as isize - 1));
                            let range_query = arena.create_token(EnumToken::MediaRangeQueryTokenType, TokenValue::None, None);
                            arena.set_token_list(arena.field_list(range_query, TokenField::L), &left);
                            arena.set_token_list(arena.field_list(range_query, TokenField::Op), &[op]);
                            arena.set_token_list(arena.field_list(range_query, TokenField::Val), &names);
                            arena.set_token_list(arena.field_list(range_query, TokenField::Op2), &[op2]);
                            arena.set_token_list(arena.field_list(range_query, TokenField::R), &right);
                            if !left.is_empty() && !right.is_empty() {
                                arena.span_location(range_query, left[0], *right.last().unwrap());
                            }
                            let len = tokens.len() as isize;
                            let s = (index0 + 1).clamp(0, len) as usize;
                            let c = (len - index0 - 2).clamp(0, len - s as isize) as usize;
                            tokens.splice(s..s + c, [range_query]);
                        } else if top(&stack).is_some_and(|s| mFGT.contains(&s) || mFLT.contains(&s) || s == EnumToken::DelimTokenType || s == EnumToken::ColonTokenType) {
                            let index2 = index_of(&tokens, stack.last().copied());
                            let index3 = index_of(&tokens, if stack.len() >= 2 { Some(stack[stack.len() - 2]) } else { None });
                            let mut names = trimmed(arena, &slice(&tokens, index3 + 1, index2));
                            let mut values = trimmed(arena, &slice(&tokens, index2 + 1, tokens.len() as isize - 1));
                            let op = stack.pop().unwrap();
                            // the value is before the name: `(400px <= width)` is `(width >= 400px)`. the operands are
                            // swapped and the operator is reversed
                            if t(op) != EnumToken::ColonTokenType {
                                let left = names.iter().copied().find(|&n| !is_ws(arena, n));
                                let right = values.iter().copied().find(|&n| !is_ws(arena, n));
                                if let (Some(left), Some(right)) = (left, right) {
                                    if t(left) != EnumToken::IdenTokenType && t(right) == EnumToken::IdenTokenType {
                                        std::mem::swap(&mut names, &mut values);
                                        let reversed = match t(op) {
                                            EnumToken::LtTokenType => EnumToken::GtTokenType,
                                            EnumToken::LteTokenType => EnumToken::GteTokenType,
                                            EnumToken::GtTokenType => EnumToken::LtTokenType,
                                            EnumToken::GteTokenType => EnumToken::LteTokenType,
                                            other => other,
                                        };
                                        arena.data_types.set(op, reversed);
                                    }
                                }
                            }
                            // calc() is computed, like in a media query: `(width >= calc(100px * 4))` is `(width>=400px)`
                            if options.has_feature(crate::ast::types::Features::COMPUTE_CALC_EXPRESSION) {
                                for value in values.iter_mut() {
                                    if t(*value) == EnumToken::MathFunctionTokenType && arena.string_equals_ignore_case(arena.string_value.get(*value), "calc") {
                                        let computed = evaluate(arena, &[*value]);
                                        // a calculation that is not computed (`calc(var(--a) * 4)`) keeps its calc()
                                        if computed.len() == 1 && t(computed[0]) != EnumToken::BinaryExpressionTokenType {
                                            arena.copy_location(computed[0], *value);
                                            *value = computed[0];
                                        }
                                    }
                                }
                            }
                            let token = arena.create_token(EnumToken::MediaQueryConditionTokenType, TokenValue::None, None);
                            arena.set_token_list(arena.field_list(token, TokenField::L), &names);
                            arena.set_token_list(arena.field_list(token, TokenField::Op), &[op]);
                            arena.set_token_list(arena.field_list(token, TokenField::R), &values);
                            if !names.is_empty() && !values.is_empty() {
                                arena.span_location(token, names[0], *values.last().unwrap());
                            }
                            let len = tokens.len() as isize;
                            let s = (index3 + 1).clamp(0, len) as usize;
                            let c = (len - index3 - 2).clamp(0, len - s as isize) as usize;
                            tokens.splice(s..s + c, [token]);
                            if t(op) == EnumToken::ColonTokenType {
                                if let Some(name) = names.iter().copied().find(|&n| t(n) == EnumToken::IdenTokenType) {
                                    let val = arena.resolve_string(arena.string_value.get(name));
                                    if let Some(rest) = val.strip_prefix("min-") {
                                        arena.string_value.set(name, arena.intern_string(rest));
                                        arena.data_types.set(op, EnumToken::GteTokenType);
                                    } else if let Some(rest) = val.strip_prefix("max-") {
                                        arena.string_value.set(name, arena.intern_string(rest));
                                        arena.data_types.set(op, EnumToken::LteTokenType);
                                    }
                                }
                            }
                        }
                        let index = index_of(&tokens, stack.last().copied());
                        let empty_message;
                        if top(&stack).is_some_and(is_function_def_type) {
                            let func = tokens[index as usize];
                            arena.data_types.set(func, tokens_func_def_map(t(func)).unwrap_or(0));
                            arena.set_token_list(func, &without_comma_whitespace(arena, &trimmed(arena, &slice(&tokens, index + 1, tokens.len() as isize - 1))));
                            arena.span_location(func, func, current);
                            // the arguments of calc() are an expression, like in a declaration. the expression is checked
                            // while its tokens are read: a malformed expression is invalid
                            if expression && t(func) == EnumToken::MathFunctionTokenType {
                                if calc_malformed {
                                    calc_malformed = false;
                                    success = false;
                                    errors.push(drop_error(arena, "malformed calc() expression".into(), func, options));
                                } else {
                                    let expression = build_expression(arena, &arena.tokens(func));
                                    arena.set_token_list(func, &[expression]);
                                }
                            }
                            empty_message = format!("expecting '<{}-query>'", arena.resolve_string(arena.string_value.get(func)));
                        } else {
                            if index < 0 {
                                // typescript: `tokens[-1]` is undefined
                                success = false;
                                break 'sw;
                            }
                            let parens = tokens[index as usize];
                            arena.data_types.set(parens, EnumToken::ParensTokenType);
                            arena.set_token_list(parens, &slice(&tokens, index + 1, tokens.len() as isize - 1));
                            arena.span_location(parens, parens, current);
                            empty_message = "expecting '<query-in-parens>'".to_string();
                        }
                        if arena.token_iter(tokens[index as usize]).all(|x| is_ws(arena, x)) {
                            success = false;
                            errors.push(drop_error(arena, empty_message, current, options));
                            break 'sw;
                        }
                        tokens.truncate(index as usize + 1);
                        stack.pop();
                        scopes.pop();
                        if top(&stack) == Some(EnumToken::NotTokenType) {
                            let mut j = index_of(&tokens, stack.last().copied());
                            let k = j;
                            loop {
                                if j == 0 {
                                    j = -1;
                                    break;
                                }
                                j -= 1;
                                if j < 0 || !is_ws(arena, tokens[j as usize]) {
                                    break;
                                }
                            }
                            // `style(not (--a: 1))`
                            if j >= 0 && t(tokens[j as usize]) != EnumToken::StartParensTokenType && !is_function_def_type(t(tokens[j as usize])) {
                                success = false;
                                errors.push(drop_error(arena, "unexpected token 'not'".into(), tokens[k as usize], options));
                                break 'sw;
                            }
                            // the operand is read, the parentheses that contain `not` are closed next
                            stack.pop();
                        }
                        if matches!(top(&stack), Some(EnumToken::AndTokenType) | Some(EnumToken::OrTokenType)) {
                            let index = index_of(&tokens, stack.last().copied());
                            let mut l = index - 1;
                            while l > 0 && is_ws(arena, tokens[l as usize]) {
                                l -= 1;
                            }
                            let left = trimmed(arena, &slice(&tokens, l, index));
                            let right = trimmed(arena, &slice(&tokens, index + 1, tokens.len() as isize));
                            let op = stack.pop().unwrap();
                            let condition = arena.create_token(EnumToken::MediaQueryConditionTokenType, TokenValue::None, None);
                            arena.set_token_list(arena.field_list(condition, TokenField::Op), &[op]);
                            arena.set_token_list(arena.field_list(condition, TokenField::L), &left);
                            arena.set_token_list(arena.field_list(condition, TokenField::R), &right);
                            if !left.is_empty() && !right.is_empty() {
                                arena.span_location(condition, left[0], *right.last().unwrap());
                            }
                            let l = l.max(0) as usize;
                            if l < tokens.len() {
                                tokens[l] = condition;
                            } else {
                                tokens.push(condition);
                            }
                            tokens.truncate(l + 1);
                            expect_and_or = true;
                            if t(op) == EnumToken::AndTokenType {
                                let not_name_or_space = |x: &u32| !matches!(t(*x), EnumToken::WhitespaceTokenType | EnumToken::IdenTokenType);
                                let lc = left.iter().copied().find(not_name_or_space);
                                let rc = right.iter().copied().find(not_name_or_space);
                                if let (Some(lc), Some(rc)) = (lc, rc) {
                                    if t(lc) == EnumToken::ParensTokenType && t(rc) == EnumToken::ParensTokenType {
                                        let lc = arena.tokens(lc).into_iter().find(not_name_or_space);
                                        let rc = arena.tokens(rc).into_iter().find(not_name_or_space);
                                        if let (Some(lc), Some(rc)) = (lc, rc) {
                                            if t(lc) == EnumToken::MediaQueryConditionTokenType && t(rc) == EnumToken::MediaQueryConditionTokenType {
                                                let left_op = arena.field(lc, TokenField::Op);
                                                let right_op = arena.field(rc, TokenField::Op);
                                                let is_cmp = |o: u32| mFLT.contains(&t(o)) || mFGT.contains(&t(o));
                                                if is_cmp(left_op) && is_cmp(right_op) {
                                                    let name = arena.field_tokens(lc, TokenField::L).into_iter().find(|&x| t(x) == EnumToken::IdenTokenType);
                                                    let name2 = arena.field_tokens(rc, TokenField::L).into_iter().find(|&x| t(x) == EnumToken::IdenTokenType);
                                                    if let (Some(name), Some(name2)) = (name, name2) {
                                                        if equals_ignore_case(
                                                            &arena.resolve_string(arena.string_value.get(name)),
                                                            &arena.resolve_string(arena.string_value.get(name2)),
                                                        ) {
                                                            let flipped = match t(left_op) {
                                                                EnumToken::LtTokenType => Some(EnumToken::GtTokenType),
                                                                EnumToken::LteTokenType => Some(EnumToken::GteTokenType),
                                                                EnumToken::GtTokenType => Some(EnumToken::LtTokenType),
                                                                EnumToken::GteTokenType => Some(EnumToken::LteTokenType),
                                                                _ => None,
                                                            };
                                                            if let Some(f) = flipped {
                                                                arena.data_types.set(left_op, f);
                                                            }
                                                            let range_query = arena.create_token(EnumToken::MediaRangeQueryTokenType, TokenValue::None, None);
                                                            arena.set_token_list(arena.field_list(range_query, TokenField::L), &arena.field_tokens(lc, TokenField::R));
                                                            arena.set_token_list(arena.field_list(range_query, TokenField::Val), &[name]);
                                                            arena.set_token_list(arena.field_list(range_query, TokenField::Op), &[left_op]);
                                                            arena.set_token_list(arena.field_list(range_query, TokenField::Op2), &[right_op]);
                                                            arena.set_token_list(arena.field_list(range_query, TokenField::R), &arena.field_tokens(rc, TokenField::R));
                                                            arena.span_location(range_query, lc, rc);
                                                            let parens = arena.create_token(EnumToken::ParensTokenType, TokenValue::None, None);
                                                            arena.set_token_list(parens, &[range_query]);
                                                            arena.copy_location(parens, range_query);
                                                            tokens[l] = parens;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !success {
                break;
            }
            i += 1;
        }
        if !success {
            return (false, errors);
        }
        trim_array(arena, &mut tokens);
        *part = tokens;
    }
    stream.clear();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            stream.push(commas[i - 1]);
        }
        stream.extend_from_slice(part);
    }
    let success = !has_errors
        || stream.iter().any(|&x| !matches!(t(x), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType | EnumToken::CommaTokenType));
    (success, errors)
}
