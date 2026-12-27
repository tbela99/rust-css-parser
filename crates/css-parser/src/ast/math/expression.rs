//! Port of `src/ast/math/expression.ts`.
//!
//! `Math[name.toUpperCase()]` lookups of the typescript are `math_constant()`: `undefined` is `None`.

use crate::ast::arena::{is_numeric_token_type, AstArena, TokenField, TokenValue};
use crate::ast::math::math::{compute, rem, simplify, NumOrFraction};
use crate::ast::types::{EnumAstNodeStatus, EnumToken};
use crate::parser::utils::text::equals_ignore_case;
use crate::printer::render::{render_value, RenderOptions};
use crate::syntax::constants::MATH_FUNCS;
use crate::validation::calc_type::can_add;
use crate::utils::number::{js_parse_number, js_round, to_fixed};

/// functions that return a number (`numbers`)
const NUMBERS: [&str; 6] = ["sin", "cos", "asin", "acos", "sign", "tan"];

/// `Math[name.toUpperCase()]` when it is a number
fn math_constant(name: &str) -> Option<f64> {
    use std::f64::consts as c;
    match name.to_uppercase().as_str() {
        "E" => Some(c::E),
        "LN10" => Some(c::LN_10),
        "LN2" => Some(c::LN_2),
        "LOG10E" => Some(c::LOG10_E),
        "LOG2E" => Some(c::LOG2_E),
        "PI" => Some(c::PI),
        "SQRT1_2" => Some(c::FRAC_1_SQRT_2),
        "SQRT2" => Some(c::SQRT_2),
        _ => None,
    }
}

/// `Math.sign()`
fn js_sign(v: f64) -> f64 {
    if v.is_nan() || v == 0.0 {
        v
    } else {
        v.signum()
    }
}

/// `Math[name](val)`
fn math_function(name: &str, v: f64) -> f64 {
    match name {
        "sin" => v.sin(),
        "cos" => v.cos(),
        "tan" => v.tan(),
        "asin" => v.asin(),
        "acos" => v.acos(),
        "atan" => v.atan(),
        "abs" => v.abs(),
        "sign" => js_sign(v),
        "sqrt" => v.sqrt(),
        "exp" => v.exp(),
        _ => f64::NAN,
    }
}

fn str_of(arena: &AstArena, token: u32) -> crate::ast::strings::SharedStr {
    arena.resolve_string(arena.string_value.get(token))
}

fn is_math_func(name: &str) -> bool {
    MATH_FUNCS.contains(&name)
}

/// numeric value of a token: a number or a fraction
fn numeric_value(arena: &AstArena, token: u32) -> NumOrFraction {
    let fraction = arena.get_fraction(token);
    if fraction != 0 {
        return NumOrFraction::Fraction(
            arena.numeric_value.get(arena.first_child.get(fraction)),
            arena.numeric_value.get(arena.last_child.get(fraction)),
        );
    }
    NumOrFraction::Num(get_value(arena, token).unwrap_or(f64::NAN))
}

/// set the numeric value of a token: a number or a fraction
fn set_numeric_value(arena: &AstArena, token: u32, val: NumOrFraction) {
    match val {
        NumOrFraction::Num(v) => {
            arena.set_fraction(token, None);
            arena.numeric_value.set(token, v);
        }
        NumOrFraction::Fraction(n, d) => {
            let fraction = arena.create_fraction(
                arena.create_token(EnumToken::NumberTokenType, TokenValue::Num(n), None),
                arena.create_token(EnumToken::NumberTokenType, TokenValue::Num(d), None),
            );
            arena.set_fraction(token, Some(fraction));
        }
    }
}

/// allocate a token with the location of another token
fn token_at(arena: &AstArena, typ: u8, location: u32, val: TokenValue, unit: Option<&str>) -> u32 {
    let token = arena.create_token(typ, val, unit);
    arena.copy_location(token, location);
    token
}

/// evaluate an array of tokens. the tokens are cloned: the result does not share any token with the input
pub fn evaluate(arena: &AstArena, tokens: &[u32]) -> Vec<u32> {
    let cloned: Vec<u32> = tokens.iter().map(|&token| arena.clone_node_deep(token, true, None)).collect();
    evaluate_tokens(arena, cloned)
}

/// evaluate an array of tokens. the tokens are moved into the result
fn evaluate_tokens(arena: &AstArena, tokens: Vec<u32>) -> Vec<u32> {
    let t = |x: u32| arena.data_types.get(x);
    // a malformed expression that a substituted function may complete is not evaluated: `calc(1px var(--op) 2px)`, see
    // parse_declaration()
    if tokens.len() == 1 && arena.flags.get(tokens[0]) & EnumAstNodeStatus::Malformed != 0 {
        return tokens;
    }
    if tokens.len() == 1
        && matches!(t(tokens[0]), EnumToken::MathFunctionTokenType | EnumToken::FunctionTokenType)
        && is_math_func(&str_of(arena, tokens[0]))
    {
        // the arguments, with their whitespace
        let mut chi: Vec<Vec<u32>> = Vec::new();
        let mut tk = arena.first_token.get(tokens[0]);
        while tk != 0 {
            let typ = t(tk);
            if chi.is_empty() || typ == EnumToken::CommaTokenType {
                chi.push(Vec::new());
            }
            if typ != EnumToken::CommaTokenType {
                chi.last_mut().unwrap().push(tk);
            }
            tk = arena.next_sibling.get(tk);
        }
        let mut children: Vec<u32> = Vec::new();
        for group in chi {
            if !children.is_empty() {
                children.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
            }
            let values: Vec<u32> = group.iter().copied().filter(|&x| !matches!(t(x), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)).collect();
            // an argument of several values is not a calculation: its values are kept, the math functions are
            // computed. `repeat(2, 1fr 2fr)`, `repeat(2, [a] 1fr [b])`, `anchor(--a right)`, `repeat(2, calc(1px +
            // 2px) 1fr)` is `repeat(2, 3px 1fr)`
            if !is_calculation(arena, &values) {
                let mut start = 0;
                let mut end = group.len();
                while start < end && t(group[start]) == EnumToken::WhitespaceTokenType {
                    start += 1;
                }
                while end > start && t(group[end - 1]) == EnumToken::WhitespaceTokenType {
                    end -= 1;
                }
                for &token in &group[start..end] {
                    let typ = t(token);
                    if typ == EnumToken::MathFunctionTokenType || (typ == EnumToken::FunctionTokenType && is_math_func(&str_of(arena, token))) {
                        let result = evaluate_tokens(arena, vec![token]);
                        // a value that is not computed keeps its function: `calc(1px + var(--a))`
                        children.push(if result.len() == 1 && t(result[0]) != EnumToken::BinaryExpressionTokenType { result[0] } else { token });
                        continue;
                    }
                    children.push(token);
                }
                continue;
            }
            children.extend(evaluate_tokens(arena, values));
        }
        arena.set_token_list(tokens[0], &children);
        let Some(result) = evaluate_func(arena, tokens[0]) else {
            return tokens;
        };
        if t(result[0]) == EnumToken::MathFunctionTokenType && &*str_of(arena, result[0]) == "calc" && arena.token_count(result[0]) == 1 {
            return arena.tokens(result[0]);
        }
        return result;
    }
    let expression = build_expression(arena, &tokens);
    // a malformed expression is not evaluated: `calc(1px +)` in the value of a custom property
    if expression == 0 {
        return tokens;
    }
    let nodes = inline_expression(arena, evaluate_expression(arena, expression));
    if nodes.len() <= 1 {
        if nodes.len() == 1 {
            if t(nodes[0]) == EnumToken::BinaryExpressionTokenType {
                return inline_expression(arena, nodes[0]);
            }
            if t(nodes[0]) == EnumToken::IdenTokenType {
                if let Some(val) = math_constant(&str_of(arena, nodes[0])) {
                    arena.reset_token(nodes[0], EnumToken::NumberTokenType, TokenValue::Num(val), None);
                    return nodes;
                }
            }
        }
        return nodes;
    }
    // insertion ordered `Map<EnumToken, Token[]>`
    let mut map: Vec<(u8, Vec<u32>)> = Vec::new();
    let mut i = 0usize;
    while i < nodes.len() {
        let mut token = nodes[i];
        let mut typ = t(token);
        if typ == EnumToken::Add || typ == EnumToken::Plus {
            i += 1;
            continue;
        }
        if typ == EnumToken::Sub {
            let next = nodes.get(i + 1).copied().unwrap_or(0);
            if !is_scalar_token(arena, next) {
                token = arena.create_list(EnumToken::ListToken, Some(&[nodes[i], next]));
                arena.span_location(token, nodes[i], next);
            } else {
                let minus_one = token_at(arena, EnumToken::NumberTokenType, next, TokenValue::Num(-1.0), None);
                token = do_evaluate(arena, next, minus_one, EnumToken::Mul);
                if t(token) == EnumToken::BinaryExpressionTokenType {
                    token = arena.create_list(EnumToken::ListToken, Some(&[nodes[i], next]));
                    arena.span_location(token, nodes[i], next);
                }
            }
            i += 1;
            typ = t(token);
        }
        match map.iter_mut().find(|(k, _)| *k == typ) {
            Some((_, values)) => values.push(token),
            None => map.push((typ, vec![token])),
        }
        i += 1;
    }
    // the terms of the result: whether it is subtracted, and the token
    let mut terms: Vec<(bool, u32)> = Vec::new();
    // the terms of the sum, see do_evaluate()
    let sum_terms: Vec<u32> = map.iter().flat_map(|(_, values)| values.iter().copied()).collect();
    for (key, values) in map {
        // the subtracted terms that are not computed (`- var(--a)`) carry their sign: they are not added together
        if key == EnumToken::ListToken {
            for &value in &values {
                terms.push((true, arena.tokens(value)[1]));
            }
            continue;
        }
        let computed = if is_numeric_token_type(key) {
            merge_compatible_values(arena, &values, &sum_terms)
        } else {
            vec![add_values(arena, &values, &sum_terms)]
        };
        for token in computed {
            // a subtracted zero is -0: `1px - 0` is not `1px + -0`
            let value = arena.numeric_value.get(token);
            if t(token) != EnumToken::BinaryExpressionTokenType && is_numeric_token_type(t(token)) && (value < 0.0 || (value == 0.0 && value.is_sign_negative())) {
                arena.numeric_value.set(token, -value);
                terms.push((true, token));
                continue;
            }
            terms.push((false, token));
        }
    }
    // a computed term that is 0 is dropped when a compatible term remains: `1px - (var(--a) + 1px)` is `-1*var(--a)`.
    // zero numbers and zero percentages are always additive identities.
    let mut kept: Vec<(bool, u32)> = terms
        .iter()
        .copied()
        .filter(|&(_, token)| terms.len() == 1 || !is_zero(arena, token) || !can_drop_zero_term(arena, token, &terms))
        .collect();
    // every term is 0: a term that is not a percentage is kept, `0%` does not change a sum. `calc(0% + 0px)` is `0px`
    if kept.is_empty() {
        if let Some(&term) = terms.iter().find(|&&(_, token)| t(token) != EnumToken::PercentageTokenType).or(terms.first()) {
            kept.push(term);
        }
    }
    let mut result: Vec<u32> = Vec::new();
    for (i, &(negative, token)) in kept.iter().enumerate() {
        if i > 0 {
            result.push(token_at(arena, if negative { EnumToken::Sub } else { EnumToken::Add }, token, TokenValue::None, None));
            result.push(token);
        } else if !negative {
            result.push(token);
        } else if is_numeric_token_type(t(token)) {
            // the first term keeps its sign: `-1px - var(--a)`
            arena.numeric_value.set(token, -arena.numeric_value.get(token));
            result.push(token);
        } else {
            // a subtracted term that is not computed is multiplied by -1: `calc(-1*var(--a))`
            let minus_one = token_at(arena, EnumToken::NumberTokenType, token, TokenValue::Num(-1.0), None);
            let product = arena.create_binary_expression(EnumToken::Mul, minus_one, token);
            arena.copy_location(product, token);
            result.push(product);
        }
    }
    result
}

/// the sum of the values
fn add_values(arena: &AstArena, values: &[u32], sum_terms: &[u32]) -> u32 {
    let mut token = values[0];
    for &curr in &values[1..] {
        token = do_evaluate_in(arena, token, curr, EnumToken::Add, Some(sum_terms));
    }
    token
}

/// add the values whose units can be converted together: a sum for each group of compatible units
fn merge_compatible_values(arena: &AstArena, values: &[u32], sum_terms: &[u32]) -> Vec<u32> {
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for &value in values {
        match groups.iter_mut().find(|group| group.iter().all(|&other| can_convert_units(arena, value, other))) {
            Some(group) => group.push(value),
            None => groups.push(vec![value]),
        }
    }
    groups.iter().map(|group| shortest_sum(arena, group, sum_terms)).collect()
}

/// true if the tokens have the same type and unit, or units that can be converted to each other
fn can_convert_units(arena: &AstArena, a: u32, b: u32) -> bool {
    if arena.data_types.get(a) != arena.data_types.get(b) {
        return false;
    }
    if arena.unit.get(a) == arena.unit.get(b) {
        return true;
    }
    arena.unit.get(a) != 0 && arena.unit.get(b) != 0 && convert_unit(arena, a, b).is_some() && convert_unit(arena, b, a).is_some()
}

/// the sum of values of compatible units, in the unit that gives the shortest result
fn shortest_sum(arena: &AstArena, values: &[u32], sum_terms: &[u32]) -> u32 {
    if values.len() < 2 {
        return values[0];
    }
    let mut best: Option<u32> = None;
    let mut best_length = usize::MAX;
    let mut units: Vec<u32> = Vec::new();
    for &target in values {
        let unit = arena.unit.get(target);
        if units.contains(&unit) {
            continue;
        }
        units.push(unit);
        let mut result: Option<u32> = None;
        for &value in values {
            let converted =
                if arena.unit.get(value) == unit { Some(arena.clone_node_deep(value, true, None)) } else { convert_unit(arena, value, target) };
            result = converted.map(|converted| match result {
                None => converted,
                Some(sum) => do_evaluate_in(arena, sum, converted, EnumToken::Add, Some(sum_terms)),
            });
            if result.is_none_or(|sum| arena.data_types.get(sum) == EnumToken::BinaryExpressionTokenType) {
                result = None;
                break;
            }
        }
        if let Some(sum) = result {
            let length = rendered_length(arena, sum);
            if length < best_length {
                best = Some(sum);
                best_length = length;
            }
        }
    }
    best.unwrap_or_else(|| add_values(arena, values, sum_terms))
}

/// evaluate arithmetic operation
fn do_evaluate(arena: &AstArena, l: u32, r: u32, op: u8) -> u32 {
    do_evaluate_in(arena, l, r, op, None)
}

/// evaluate arithmetic operation. `terms`: the terms of the sum that contains the operation, a zero is dropped when it
/// can be added to every term
fn do_evaluate_in(arena: &AstArena, l: u32, r: u32, op: u8, terms: Option<&[u32]>) -> u32 {
    let mut l = l;
    let mut r = r;
    let default_return = |l: u32, r: u32| {
        let token = arena.create_binary_expression(op, l, r);
        arena.span_location(token, l, r);
        token
    };
    let t = |x: u32| arena.data_types.get(x);
    let mut l_type = t(l);
    let mut r_type = t(r);
    if !is_scalar_token(arena, l) || !is_scalar_token(arena, r) {
        return default_return(l, r);
    }
    // a zero does not change a sum when it can be added to the other terms: `0% + 1px` is `1px`, `1px - 0%` is `1px`,
    // `0px + 1em` is `1em`, `1rem - 0%` is `1rem`. the terms that cannot be added are kept: `0px + 1s` and `0 + 1px`
    // are invalid, `0s + 3% + 1px` is invalid (the percentage is a length). the operands of the same type and unit
    // are computed
    if (op == EnumToken::Add || op == EnumToken::Plus || op == EnumToken::Sub) && (l_type != r_type || arena.unit.get(l) != arena.unit.get(r)) {
        let l_zero = is_zero(arena, l);
        let r_zero = is_zero(arena, r);
        // the zero that is dropped: a zero percentage is dropped before a zero that is not a percentage,
        // `calc(0% + 0px)` is `0px`
        let drop_right = r_zero && !(l_zero && l_type == EnumToken::PercentageTokenType && r_type != EnumToken::PercentageTokenType);
        if (l_zero || r_zero) && can_add(arena, l, r) && terms.is_none_or(|terms| fits_sum(arena, if drop_right { r } else { l }, terms)) {
            if drop_right {
                return l;
            }
            if op != EnumToken::Sub {
                return r;
            }
            // `0% - 1px` is `0px - 1px`, `0px - 1em` is `0em - 1em`
            if is_numeric_token_type(r_type) {
                let zero = arena.clone_node_deep(r, true, None);
                set_numeric_value(arena, zero, NumOrFraction::Num(0.0));
                return do_evaluate(arena, zero, r, op);
            }
        }
    }
    // the units of a quotient are converted, see ratio()
    if op != EnumToken::Div && l_type == r_type && arena.unit.get(l) != 0 && arena.unit.get(r) != 0 && arena.unit.get(l) != arena.unit.get(r) {
        // the operands of a sum are converted to the unit of either operand, the shorter result is kept:
        // `1dppx + 1x` is 2x, `1in + 1px` is 97px, `1cm + 1mm` is 11mm
        if op == EnumToken::Add || op == EnumToken::Plus || op == EnumToken::Sub {
            if let Some(right) = convert_unit(arena, r, l) {
                if let Some(left) = convert_unit(arena, l, r) {
                    let a = do_evaluate(arena, l, right, op);
                    let b = do_evaluate(arena, left, r, op);
                    return if rendered_length(arena, b) < rendered_length(arena, a) { b } else { a };
                }
            }
        }
        return default_return(l, r);
    }
    if l_type == EnumToken::IdenTokenType {
        let val = str_of(arena, l);
        if equals_ignore_case(&val, "Infinity") {
            l_type = EnumToken::InfinityTokenType;
            arena.data_types.set(l, l_type);
        } else if equals_ignore_case(&val, "-Infinity") {
            l_type = EnumToken::NegativeInfinityTokenType;
            arena.data_types.set(l, l_type);
        } else if equals_ignore_case(&val, "NaN") {
            l_type = EnumToken::NaNTokenType;
            arena.data_types.set(l, l_type);
        }
    }
    if r_type == EnumToken::IdenTokenType {
        let val = str_of(arena, r);
        if equals_ignore_case(&val, "Infinity") {
            r_type = EnumToken::InfinityTokenType;
            arena.data_types.set(r, r_type);
        } else if equals_ignore_case(&val, "-Infinity") {
            r_type = EnumToken::NegativeInfinityTokenType;
            arena.data_types.set(r, r_type);
        } else if equals_ignore_case(&val, "NaN") {
            r_type = EnumToken::NaNTokenType;
            arena.data_types.set(r, r_type);
        }
    }
    // https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Values/calc-keyword#notes
    if l_type == EnumToken::NaNTokenType || r_type == EnumToken::NaNTokenType {
        return compute_nan(arena, l, r, &default_return);
    }
    if matches!(l_type, EnumToken::InfinityTokenType | EnumToken::NegativeInfinityTokenType)
        || matches!(r_type, EnumToken::InfinityTokenType | EnumToken::NegativeInfinityTokenType)
    {
        return compute_infinity(arena, l, r, op, &default_return);
    }
    let is_function = |x: u8| x == EnumToken::FunctionTokenType || x == EnumToken::MathFunctionTokenType;
    if is_function(l_type) {
        match evaluate_func(arena, l) {
            None => return default_return(l, r),
            Some(val) => {
                if val.len() == 1 && is_function(t(val[0])) {
                    return default_return(l, r);
                }
                if val.len() == 1 {
                    l = val[0];
                    l_type = t(l);
                }
            }
        }
    }
    if is_function(r_type) {
        match evaluate_func(arena, r) {
            None => return default_return(l, r),
            Some(val) => {
                if val.len() == 1 && is_function(t(val[0])) {
                    return default_return(l, r);
                }
                if val.len() == 1 {
                    r = val[0];
                    r_type = t(r);
                }
            }
        }
    }
    if (op == EnumToken::Add || op == EnumToken::Plus || op == EnumToken::Sub) && l_type != r_type {
        return default_return(l, r);
    }
    let typ = if l_type == EnumToken::NumberTokenType || l_type == EnumToken::IdenTokenType {
        r_type
    } else if r_type == EnumToken::NumberTokenType {
        l_type
    } else if l_type == EnumToken::PercentageTokenType {
        r_type
    } else {
        l_type
    };
    // a product of dimensions is unchanged: `1px * 2px` is a length². a percentage is multiplied (`2px * 50%` is 1px)
    if op == EnumToken::Mul
        && is_dimension_type(l_type)
        && is_dimension_type(r_type)
        && l_type != EnumToken::PercentageTokenType
        && r_type != EnumToken::PercentageTokenType
    {
        return default_return(l, r);
    }
    // a quotient of dimensions: a number when the units are compatible (`10px / 2px` is 5, `1s / 500ms` is 2),
    // unchanged otherwise (`1px / 1em`, `10 / 3px`)
    if op == EnumToken::Div && is_dimension_type(r_type) {
        return ratio(arena, l, r).unwrap_or_else(|| default_return(l, r));
    }
    let mut v1 = numeric_value(arena, l);
    let mut v2 = numeric_value(arena, r);
    if op == EnumToken::Mul && l_type != EnumToken::NumberTokenType && r_type != EnumToken::NumberTokenType {
        if let (NumOrFraction::Num(v), EnumToken::PercentageTokenType) = (v1, l_type) {
            v1 = NumOrFraction::Fraction(v, 100.0);
        } else if let (NumOrFraction::Num(v), EnumToken::PercentageTokenType) = (v2, r_type) {
            v2 = NumOrFraction::Fraction(v, 100.0);
        }
    }
    // `v == 0`: a fraction (array) is never equal to 0
    let is_zero = |v: NumOrFraction| matches!(v, NumOrFraction::Num(n) if n == 0.0);
    let as_number = |v: NumOrFraction| match v {
        NumOrFraction::Num(n) => n,
        NumOrFraction::Fraction(..) => f64::NAN,
    };
    // division by zero: NaN or an infinity, with the unit of the dividend (`calc(1px / 0)` is `calc(1/0*1px)`)
    if op == EnumToken::Div && is_zero(v2) {
        let dividend = match v1 {
            NumOrFraction::Num(n) => n,
            NumOrFraction::Fraction(n, d) => n / d,
        };
        // the sign of the zero is the sign of the infinity: 1 / -0 is -Infinity
        let result = if dividend == 0.0 || dividend.is_nan() { f64::NAN } else { dividend / as_number(v2) };
        let token = arena.create_token(if l_type == EnumToken::IdenTokenType { EnumToken::NumberTokenType } else { l_type }, TokenValue::None, None);
        arena.unit.set(token, arena.unit.get(l));
        set_numeric_value(arena, token, NumOrFraction::Num(result));
        arena.span_location(token, l, r);
        return token;
    }
    let val = compute(v1, v2, op);
    // the result inherits the unit of the dimension operand
    let base = if l_type == EnumToken::NumberTokenType || l_type == EnumToken::IdenTokenType { r } else { l };
    let token = arena.create_token(if typ == EnumToken::IdenTokenType { EnumToken::NumberTokenType } else { typ }, TokenValue::None, None);
    arena.unit.set(token, arena.unit.get(base));
    set_numeric_value(arena, token, val);
    arena.span_location(token, l, r);
    token
}

/// `typeof Math[name.toUpperCase()] === "string"`: never true
fn is_math_string(_name: &str) -> bool {
    false
}

fn compute_nan(arena: &AstArena, l: u32, r: u32, default_return: &dyn Fn(u32, u32) -> u32) -> u32 {
    let l_type = arena.data_types.get(l);
    let r_type = arena.data_types.get(r);
    if l_type == EnumToken::NaNTokenType {
        if r_type == EnumToken::NumberTokenType || (r_type == EnumToken::IdenTokenType && is_math_string(&str_of(arena, r))) {
            return l;
        }
        // NaN Infinity e pi ...
        if matches!(r_type, EnumToken::IdenTokenType | EnumToken::InfinityTokenType | EnumToken::NegativeInfinityTokenType) {
            return l;
        }
        if is_numeric_token_type(r_type) {
            set_numeric_value(arena, r, NumOrFraction::Num(1.0));
        }
        return if r_type == EnumToken::NaNTokenType { l } else { default_return(l, r) };
    }
    if r_type == EnumToken::NaNTokenType {
        if l_type == EnumToken::NumberTokenType || (l_type == EnumToken::IdenTokenType && is_math_string(&str_of(arena, l))) {
            return r;
        }
        if is_numeric_token_type(l_type) {
            set_numeric_value(arena, l, NumOrFraction::Num(1.0));
        }
    }
    default_return(l, r)
}

fn compute_infinity(arena: &AstArena, l: u32, r: u32, op: u8, default_return: &dyn Fn(u32, u32) -> u32) -> u32 {
    let l_type = arena.data_types.get(l);
    let r_type = arena.data_types.get(r);
    let is_infinity = |x: u8| x == EnumToken::InfinityTokenType || x == EnumToken::NegativeInfinityTokenType;
    if is_infinity(l_type) {
        if is_infinity(r_type) {
            // Infinity / Infinity Infinity - Infinity
            if op == EnumToken::Div || (op == EnumToken::Add && l_type != r_type) || (op == EnumToken::Sub && l_type == r_type) {
                arena.data_types.set(l, EnumToken::NaNTokenType);
                return l;
            }
            // Infinity * -Infinity is -Infinity, -Infinity * -Infinity is Infinity. the sign of a sum is the sign of its
            // left operand: -Infinity - Infinity is -Infinity
            if op == EnumToken::Mul {
                arena.data_types.set(l, if l_type == r_type { EnumToken::InfinityTokenType } else { EnumToken::NegativeInfinityTokenType });
            }
            return l;
        }
        let value = get_value(arena, r).unwrap_or(f64::NAN);
        let sign = js_sign(value);
        let is_number = r_type == EnumToken::NumberTokenType || r_type == EnumToken::IdenTokenType;
        // Infinity * 0
        if value == 0.0 && op == EnumToken::Mul {
            arena.data_types.set(l, EnumToken::NaNTokenType);
            return if is_number { l } else { default_return(l, r) };
        }
        if is_number {
            let v = arena.numeric_value.get(r);
            arena.numeric_value.set(r, v / (v * sign));
        }
        if op == EnumToken::Div {
            if is_number {
                arena.reset_token(r, EnumToken::NumberTokenType, TokenValue::Num(if sign < 0.0 { -0.0 } else { 0.0 }), None);
                return r;
            }
            return default_return(l, r);
        }
        // Infinity * -1 is -Infinity, Infinity + -1 is Infinity
        if sign == -1.0 && op == EnumToken::Mul {
            arena.data_types.set(
                l,
                if l_type == EnumToken::InfinityTokenType { EnumToken::NegativeInfinityTokenType } else { EnumToken::InfinityTokenType },
            );
        }
        return if is_number { l } else { default_return(l, r) };
    }
    if is_infinity(r_type) {
        let value = get_value(arena, l).unwrap_or(f64::NAN);
        let sign = js_sign(value);
        let is_number = l_type == EnumToken::NumberTokenType || l_type == EnumToken::IdenTokenType;
        if is_number {
            arena.reset_token(l, EnumToken::NumberTokenType, TokenValue::Num(sign), None);
        }
        if value == 0.0 && op == EnumToken::Mul {
            arena.data_types.set(l, EnumToken::NaNTokenType);
            return l;
        }
        if op == EnumToken::Div {
            if is_number {
                arena.reset_token(l, EnumToken::NumberTokenType, TokenValue::Num(if sign < 0.0 { -0.0 } else { 0.0 }), None);
                return l;
            }
            return default_return(l, r);
        }
        // 1 - Infinity is -Infinity, -1 * Infinity is -Infinity
        if is_number && (op == EnumToken::Sub || (op == EnumToken::Mul && sign < 0.0)) {
            arena.data_types.set(
                r,
                if r_type == EnumToken::InfinityTokenType { EnumToken::NegativeInfinityTokenType } else { EnumToken::InfinityTokenType },
            );
        }
        return if is_number || value == 0.0 { r } else { default_return(l, r) };
    }
    default_return(l, r)
}

/// numeric value of a scalar token. `None`: `undefined` (an identifier that is not a `Math` constant)
fn get_value(arena: &AstArena, t: u32) -> Option<f64> {
    let typ = arena.data_types.get(t);
    if typ == EnumToken::IdenTokenType {
        return math_constant(&str_of(arena, t));
    }
    if typ == EnumToken::FractionTokenType {
        return Some(arena.numeric_value.get(arena.first_child.get(t)) / arena.numeric_value.get(arena.last_child.get(t)));
    }
    if !is_numeric_token_type(typ) {
        // not a number
        return Some(f64::NAN);
    }
    let fraction = arena.get_fraction(t);
    if fraction != 0 {
        return Some(arena.numeric_value.get(arena.first_child.get(fraction)) / arena.numeric_value.get(arena.last_child.get(fraction)));
    }
    Some(arena.numeric_value.get(t))
}

/// convert an angle token to radians (in place)
fn to_radians(arena: &AstArena, token: u32) -> u32 {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::NumberTokenType {
        arena.data_types.set(token, EnumToken::AngleTokenType);
        arena.set_unit_string(token, Some("rad"));
    } else if typ == EnumToken::AngleTokenType {
        let factor = match &*arena.resolve_string(arena.unit.get(token)) {
            "deg" => Some(std::f64::consts::PI / 180.0),
            "grad" => Some(std::f64::consts::PI / 200.0),
            "turn" => Some(2.0 * std::f64::consts::PI),
            _ => None,
        };
        if let Some(factor) = factor {
            arena.numeric_value.set(token, arena.numeric_value.get(token) * factor);
            arena.set_unit_string(token, Some("rad"));
        }
    }
    token
}

/// evaluate a math function
/// the value of a dimension in the canonical unit of its type (px, deg, ms, Hz, dppx), None when the unit cannot be
/// converted (the relative lengths, the flexible lengths, the unknown units)
pub fn canonical_value(t: u8, unit: &str, value: f64) -> Option<f64> {
    match t {
        EnumToken::LengthTokenType => match unit {
            "px" => Some(value),
            "cm" => Some(value * 96.0 / 2.54),
            "mm" => Some(value * 96.0 / 25.4),
            "q" => Some(value * 96.0 / 101.6),
            "in" => Some(value * 96.0),
            "pc" => Some(value * 16.0),
            "pt" => Some(value * 4.0 / 3.0),
            _ => None,
        },
        EnumToken::AngleTokenType => match unit {
            "deg" => Some(value),
            "rad" => Some(value * 180.0 / std::f64::consts::PI),
            "grad" => Some(value * 9.0 / 10.0),
            "turn" => Some(value * 360.0),
            _ => None,
        },
        EnumToken::TimeTokenType => match unit {
            "ms" => Some(value),
            "s" => Some(value * 1000.0),
            _ => None,
        },
        EnumToken::FrequencyTokenType => match unit {
            "hz" => Some(value),
            "khz" => Some(value * 1000.0),
            _ => None,
        },
        EnumToken::ResolutionTokenType => match unit {
            "dppx" | "x" => Some(value),
            "dpi" => Some(value / 96.0),
            "dpcm" => Some(value * 2.54 / 96.0),
            _ => None,
        },
        _ => None,
    }
}

/// `convertValue()`: a value converted from a unit to another unit of the same type: `192dpi` is `2dppx`, `1in` is
/// `96px`. None when the units cannot be converted (the relative lengths, the flexible lengths, the unknown units)
pub fn convert_value(t: u8, unit: &str, value: f64, target: &str) -> Option<f64> {
    if unit == target {
        return Some(value);
    }
    let a = canonical_value(t, unit, value)?;
    let b = canonical_value(t, target, 1.0)?;
    Some(a / b)
}

/// `resolutionRenderUnits`: the units a resolution is rendered with, the shortest result is kept: `192dpi` is `2x`,
/// `100dpi` is kept
pub const RESOLUTION_RENDER_UNITS: [&str; 3] = ["x", "dpi", "dpcm"];

/// minified length of a token, in UTF-16 code units like the typescript string length: the results of a sum are
/// compared in their minified form
fn rendered_length(arena: &AstArena, token: u32) -> usize {
    thread_local! {
        static OPTIONS: RenderOptions = RenderOptions { minify: Some(true), ..RenderOptions::default() };
    }
    OPTIONS.with(|options| render_value(arena, token, options).encode_utf16().count())
}

/// a dimension converted to the unit of another dimension of the same type, None when the units cannot be converted
/// (`1em` to px)
fn convert_unit(arena: &AstArena, token: u32, target: u32) -> Option<u32> {
    let typ = arena.data_types.get(token);
    let value = match numeric_value(arena, token) {
        NumOrFraction::Num(n) => n,
        NumOrFraction::Fraction(n, d) => n / d,
    };
    let converted = convert_value(
        typ,
        &arena.resolve_string(arena.lower_string_id(arena.unit.get(token))),
        value,
        &arena.resolve_string(arena.lower_string_id(arena.unit.get(target))),
    )?;
    let unit = arena.resolve_string(arena.unit.get(target));
    Some(token_at(arena, typ, token, TokenValue::Num(converted), Some(&unit)))
}

/// the quotient of two dimensions: a number when the units are compatible (the same unit, or units of the same type
/// that are converted: `1in / 1px` is 96), None otherwise
fn ratio(arena: &AstArena, l: u32, r: u32) -> Option<u32> {
    let l_type = arena.data_types.get(l);
    if l_type != arena.data_types.get(r) {
        return None;
    }
    let v1 = numeric_value(arena, l);
    let v2 = numeric_value(arena, r);
    let as_number = |v: NumOrFraction| match v {
        NumOrFraction::Num(n) => n,
        NumOrFraction::Fraction(n, d) => n / d,
    };
    let l_unit = arena.resolve_string(arena.lower_string_id(arena.unit.get(l)));
    let r_unit = arena.resolve_string(arena.lower_string_id(arena.unit.get(r)));
    let val = if l_unit == r_unit {
        // the same unit: the fraction is kept when it is shorter (`10px / 3px` is 10/3)
        let (a, b) = (as_number(v1), as_number(v2));
        if b == 0.0 {
            NumOrFraction::Num(a / b)
        } else {
            compute(v1, v2, EnumToken::Div)
        }
    } else {
        let a = canonical_value(l_type, &l_unit, as_number(v1))?;
        let b = canonical_value(l_type, &r_unit, as_number(v2))?;
        NumOrFraction::Num(a / b)
    };
    let token = arena.create_token(EnumToken::NumberTokenType, TokenValue::None, None);
    set_numeric_value(arena, token, val);
    arena.span_location(token, l, r);
    Some(token)
}

/// the trigonometric functions: their arguments are numbers or angles, not percentages
const TRIGONOMETRIC_FUNCTIONS: [&str; 7] = ["sin", "cos", "tan", "asin", "acos", "atan", "atan2"];

/// true if tokens contain a percentage: the tokens, their children and the operands of the binary expressions
fn contains_percentage(arena: &AstArena, tokens: &[u32]) -> bool {
    tokens.iter().any(|&token| {
        let t = arena.data_types.get(token);
        t == EnumToken::PercentageTokenType
            || (t == EnumToken::BinaryExpressionTokenType
                && contains_percentage(arena, &[arena.field(token, TokenField::L), arena.field(token, TokenField::R)]))
            || (arena.first_token.get(token) != 0 && contains_percentage(arena, &arena.tokens(token)))
    })
}

/// true if a token type is a percentage or a dimension: not a number (`sqrt(10%)`, `pow(2px, 2)` are not computed)
fn is_dimension_type(t: u8) -> bool {
    t != EnumToken::NumberTokenType && is_numeric_token_type(t)
}

/// compute a math function. `None` when it cannot be computed
pub fn evaluate_func(arena: &AstArena, token: u32) -> Option<Vec<u32>> {
    let t = |x: u32| arena.data_types.get(x);
    let mut values = arena.tokens(token);
    let name = str_of(arena, token).to_string();
    let value_or_nan = |x: u32| get_value(arena, x).unwrap_or(f64::NAN);
    match name.as_str() {
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "abs" | "sign" | "sqrt" | "exp" => {
            // the trigonometric functions do not accept percentages: sin(10%), sin(10% + 1deg) are not computed
            if TRIGONOMETRIC_FUNCTIONS.contains(&name.as_str()) && contains_percentage(arena, &values) {
                return None;
            }
            // the argument is evaluated on a copy: the function is returned unchanged when it cannot be computed
            let args: Vec<u32> = values.iter().map(|&v| arena.clone_node_deep(v, true, None)).collect();
            let value = evaluate_tokens(arena, args);
            // the argument of sin(), cos() and tan() is a number of radians or an angle, converted to radians once it is
            // computed: the numbers of the expression are not angles (`sin(pi / 4)`)
            if matches!(name.as_str(), "sin" | "cos" | "tan") && value.len() == 1 && t(value[0]) == EnumToken::AngleTokenType {
                to_radians(arena, value[0]);
            }
            let first = value.first().copied().unwrap_or(0);
            let value_type = t(first);
            // the type of the argument: sin(), cos() and tan() accept a number or an angle, the inverse functions,
            // sqrt() and exp() a number (or a constant: e, pi, ...). a percentage or a dimension is not computed
            if value.len() != 1
                || (matches!(name.as_str(), "sin" | "cos" | "tan") && is_dimension_type(value_type) && value_type != EnumToken::AngleTokenType)
                || (matches!(name.as_str(), "asin" | "acos" | "atan" | "sqrt" | "exp") && is_dimension_type(value_type))
            {
                return None;
            }
            let computed = math_function(&name, value_or_nan(first));
            // `abs(-1px)` is `1px`
            let unit = if name == "abs" && arena.unit.get(first) != 0 { Some(arena.resolve_string(arena.unit.get(first))) } else { None };
            Some(vec![if matches!(name.as_str(), "asin" | "acos" | "atan") {
                token_at(arena, EnumToken::AngleTokenType, first, TokenValue::Num(computed), Some("rad"))
            } else {
                token_at(arena, if NUMBERS.contains(&name.as_str()) { EnumToken::NumberTokenType } else { t(first) }, first, TokenValue::Num(computed), unit.as_deref())
            }])
        }
        "hypot" => {
            let chi: Vec<u32> = values
                .iter()
                .copied()
                .filter(|&x| !matches!(t(x), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType | EnumToken::CommaTokenType))
                .collect();
            let mut all: Vec<f64> = Vec::new();
            for &c in &chi {
                // `Number.isNaN(undefined)` is false
                let val = get_value(arena, c);
                // the arguments have the same type and the same unit: `hypot(3px, 4em)` is not computed
                if val.is_some_and(f64::is_nan) || t(c) != t(chi[0]) || arena.unit.get(c) != arena.unit.get(chi[0]) {
                    return None;
                }
                all.push(val.unwrap_or(f64::NAN));
            }
            let result = arena.clone_node_deep(chi.first().copied().unwrap_or(0), true, None);
            set_numeric_value(arena, result, NumOrFraction::Num(js_hypot(&all)));
            arena.copy_location(result, token);
            Some(vec![result])
        }
        "mod" | "atan2" | "pow" | "rem" => {
            let first = arena.first_token.get(token);
            let typ = if first == 0 { 0 } else { t(first) };
            let mut tk = if first == 0 { 0 } else { arena.next_sibling.get(first) };
            while tk != 0 {
                // the units are the same: `mod(5px, 3em)` is not computed. the angles of atan2() are converted
                if !matches!(t(tk), EnumToken::WhitespaceTokenType | EnumToken::CommaTokenType | EnumToken::CommentTokenType)
                    && (t(tk) != typ || (arena.unit.get(tk) != arena.unit.get(first) && (name != "atan2" || typ != EnumToken::AngleTokenType)))
                {
                    return None;
                }
                tk = arena.next_sibling.get(tk);
            }
            // pow() accepts numbers. the trigonometric functions do not accept percentages
            if (name == "pow" && is_dimension_type(typ)) || (name == "atan2" && contains_percentage(arena, &values)) {
                return None;
            }
            let chi: Vec<u32> = values.iter().copied().filter(|&x| !matches!(t(x), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)).collect();
            if name == "atan2" {
                for &c in &chi {
                    to_radians(arena, c);
                }
            }
            // https://developer.mozilla.org/en-US/docs/Web/CSS/mod
            let v1 = evaluate_tokens(arena, vec![chi.first().copied().unwrap_or(0)]);
            let v2 = evaluate_tokens(arena, vec![chi.get(2).copied().unwrap_or(0)]);
            let val1 = value_or_nan(v1[0]);
            let val2 = value_or_nan(v2[0]);
            let result = arena.clone_node_deep(v1[0], true, None);
            if name == "rem" {
                set_numeric_value(arena, result, NumOrFraction::Num(js_parse_number(&to_fixed(val1 % val2, rem(&[val1, val2])))));
                return Some(vec![result]);
            }
            arena.copy_location(result, token);
            if name == "pow" {
                set_numeric_value(arena, result, NumOrFraction::Num(val1.powf(val2)));
                return Some(vec![result]);
            }
            if name == "atan2" {
                arena.data_types.set(result, EnumToken::AngleTokenType);
                arena.set_unit_string(result, Some("rad"));
                set_numeric_value(arena, result, NumOrFraction::Num(val1.atan2(val2)));
                return Some(vec![result]);
            }
            set_numeric_value(arena, result, NumOrFraction::Num(if val2 == 0.0 { val1 } else { val1 - (val1 / val2).floor() * val2 }));
            Some(vec![result])
        }
        "clamp" => {
            arena.set_token_list(token, &values);
            Some(vec![token])
        }
        "log" | "round" | "min" | "max" => {
            let strategy = if name == "round" && !values.is_empty() && t(values[0]) == EnumToken::IdenTokenType {
                Some(str_of(arena, values.remove(0)).to_string())
            } else {
                None
            };
            let mut values_map: Vec<(String, Vec<u32>)> = Vec::new();
            for &curr in &values {
                if matches!(t(curr), EnumToken::CommaTokenType | EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
                    continue;
                }
                // the argument is evaluated on a copy: the function is returned unchanged when it cannot be computed
                let result = evaluate_tokens(arena, vec![arena.clone_node_deep(curr, true, None)]);
                let first = result.first().copied().unwrap_or(0);
                let key = format!("{}{}", t(first), arena.resolve_string(arena.unit.get(first)));
                match values_map.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, v)) => v.push(first),
                    None => values_map.push((key, vec![first])),
                }
            }
            if values_map.len() == 1 {
                let values = &values_map[0].1;
                if name == "log" {
                    // log() accepts numbers
                    if is_dimension_type(t(values[0])) {
                        return None;
                    }
                    let val1 = value_or_nan(values[0]);
                    let result = arena.clone_node_deep(values[0], true, None);
                    // the natural logarithm without a base
                    let log = if values.len() == 2 { val1.ln() / value_or_nan(values[1]).ln() } else { val1.ln() };
                    set_numeric_value(arena, result, NumOrFraction::Num(log));
                    arena.copy_location(result, token);
                    return Some(vec![result]);
                }
                if name == "min" || name == "max" {
                    let mut val = value_or_nan(values[0]);
                    let mut ret = values[0];
                    for &curr in &values[1..] {
                        let val2 = value_or_nan(curr);
                        if val2 < val && name == "min" {
                            val = val2;
                            ret = curr;
                        } else if val2 > val && name == "max" {
                            val = val2;
                            ret = curr;
                        }
                    }
                    return Some(vec![ret]);
                }
                if name == "round" {
                    // the step is 1 when it is omitted, the value is a number
                    if values.len() == 1 && is_dimension_type(t(values[0])) {
                        return None;
                    }
                    let step = if values.len() == 1 { 1.0 } else { value_or_nan(values[1]).abs() };
                    let quotient = value_or_nan(values[0]) / step;
                    // `nearest` is the default strategy
                    let val = step
                        * match strategy.as_deref() {
                            Some("up") => quotient.ceil(),
                            Some("down") => quotient.floor(),
                            Some("to-zero") => quotient.trunc(),
                            _ => js_round(quotient),
                        };
                    let result = arena.clone_node_deep(values[0], true, None);
                    set_numeric_value(arena, result, NumOrFraction::Num(val));
                    arena.copy_location(result, token);
                    return Some(vec![result]);
                }
            }
            Some(vec![token])
        }
        _ => Some(vec![token]),
    }
}

/// `Math.hypot()`
fn js_hypot(values: &[f64]) -> f64 {
    if values.iter().any(|v| v.is_infinite()) {
        return f64::INFINITY;
    }
    if values.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    values.iter().fold(0.0f64, |acc, &v| acc.hypot(v))
}

/// convert BinaryExpression into an array
pub fn inline_expression(arena: &AstArena, token: u32) -> Vec<u32> {
    let mut terms: Vec<(bool, u32)> = Vec::new();
    collect_terms(arena, token, false, &mut terms);
    // the first term is preceded by `-` when it is subtracted
    let mut result: Vec<u32> = Vec::new();
    for (i, &(negative, term)) in terms.iter().enumerate() {
        if i > 0 || negative {
            result.push(token_at(arena, if negative { EnumToken::Sub } else { EnumToken::Add }, term, TokenValue::None, None));
        }
        result.push(term);
    }
    result
}

/// the terms of a sum, with their sign: the sign of a subtracted sum is distributed to its terms, `a - (b + c)` is
/// `a - b - c`, `a - (b - c)` is `a - b + c`. the products and the quotients are terms
fn collect_terms(arena: &AstArena, token: u32, negative: bool, terms: &mut Vec<(bool, u32)>) {
    if arena.data_types.get(token) == EnumToken::BinaryExpressionTokenType {
        let op = arena.numeric_value.get(token) as u8;
        if op == EnumToken::Add || op == EnumToken::Sub {
            collect_terms(arena, arena.field(token, TokenField::L), negative, terms);
            collect_terms(arena, arena.field(token, TokenField::R), if op == EnumToken::Sub { !negative } else { negative }, terms);
            return;
        }
        if op == EnumToken::Mul {
            let left = arena.field(token, TokenField::L);
            let right = arena.field(token, TokenField::R);
            if is_negative_one(arena, left) {
                collect_terms(arena, right, !negative, terms);
                return;
            }
            if is_negative_one(arena, right) {
                collect_terms(arena, left, !negative, terms);
                return;
            }
        }
    }
    terms.push((negative, token));
}

/// true if a token is the number -1
fn is_negative_one(arena: &AstArena, token: u32) -> bool {
    arena.data_types.get(token) == EnumToken::NumberTokenType
        && arena.unit.get(token) == 0
        && !arena.has_fraction(token)
        && arena.numeric_value.get(token) == -1.0
}

/// evaluate expression
fn evaluate_expression(arena: &AstArena, token: u32) -> u32 {
    evaluate_expression_in(arena, token, None)
}

/// evaluate expression. `terms`: the terms of the sum that contains the operation, see do_evaluate_in()
fn evaluate_expression_in(arena: &AstArena, token: u32, terms: Option<&[u32]>) -> u32 {
    if arena.data_types.get(token) != EnumToken::BinaryExpressionTokenType {
        return token;
    }
    let op = arena.numeric_value.get(token) as u8;
    if matches!(op, EnumToken::Add | EnumToken::Plus | EnumToken::Sub) && terms.is_none() {
        if let Some(sum) = evaluate_sum(arena, token) {
            return sum;
        }
    }
    // the terms of the sum that contains the operation. the operands of a product or a quotient are other sums
    let collected: Vec<u32>;
    let sum: Option<&[u32]> = if op == EnumToken::Add || op == EnumToken::Plus || op == EnumToken::Sub {
        match terms {
            Some(terms) => Some(terms),
            None => {
                let mut list: Vec<(bool, u32)> = Vec::new();
                collect_terms(arena, token, false, &mut list);
                collected = list.into_iter().map(|(_, term)| term).collect();
                Some(&collected)
            }
        }
    } else {
        None
    };
    let mut l = arena.field(token, TokenField::L);
    let mut r = arena.field(token, TokenField::R);
    if arena.data_types.get(r) == EnumToken::BinaryExpressionTokenType {
        r = evaluate_expression_in(arena, r, sum);
    }
    if arena.data_types.get(l) == EnumToken::BinaryExpressionTokenType {
        l = evaluate_expression_in(arena, l, sum);
    }
    if op == EnumToken::Div && is_positive_number(arena, r) {
        return divide_by_number(arena, l, r);
    }
    do_evaluate_in(arena, l, r, op, sum)
}

/// the sum of numeric terms whose units can be converted together, None when the terms are not computed at once
fn evaluate_sum(arena: &AstArena, token: u32) -> Option<u32> {
    let mut signed_terms: Vec<(bool, u32)> = Vec::new();
    collect_terms(arena, token, false, &mut signed_terms);
    if signed_terms.len() < 2 || !signed_terms.iter().all(|&(_, term)| is_numeric_token_type(arena.data_types.get(term))) {
        return None;
    }
    let mut values: Vec<u32> = Vec::with_capacity(signed_terms.len());
    for (negative, term) in signed_terms {
        let mut value = arena.clone_node_deep(term, true, None);
        if negative {
            let minus_one = token_at(arena, EnumToken::NumberTokenType, value, TokenValue::Num(-1.0), None);
            value = do_evaluate(arena, value, minus_one, EnumToken::Mul);
        }
        if arena.data_types.get(value) == EnumToken::BinaryExpressionTokenType {
            return None;
        }
        values.push(value);
    }
    values.iter().all(|&value| can_convert_units(arena, value, values[0])).then(|| shortest_sum(arena, &values, &values))
}

/// true if a token is a number greater than 0
fn is_positive_number(arena: &AstArena, token: u32) -> bool {
    arena.unit.get(token) == 0
        && matches!(arena.data_types.get(token), EnumToken::NumberTokenType | EnumToken::FractionTokenType)
        && get_value(arena, token).is_some_and(|v| v > 0.0)
}

/// true if a token is the function `min()` or `max()`
fn is_min_max(arena: &AstArena, token: u32) -> bool {
    matches!(arena.data_types.get(token), EnumToken::MathFunctionTokenType | EnumToken::FunctionTokenType) && {
        let name = str_of(arena, token);
        equals_ignore_case(&name, "min") || equals_ignore_case(&name, "max")
    }
}

/// the expressions of the arguments of `min()` and `max()`, None when an argument is malformed. the tokens are cloned
fn argument_expressions(arena: &AstArena, token: u32) -> Option<Vec<u32>> {
    let tokens = arena.tokens(token);
    tokens
        .split(|&child| arena.data_types.get(child) == EnumToken::CommaTokenType)
        .map(|argument| {
            let argument: Vec<u32> = argument.iter().map(|&x| arena.clone_node_deep(x, true, None)).collect();
            match build_expression(arena, &argument) {
                0 => None,
                expression => Some(expression),
            }
        })
        .collect()
}

/// the tokens, separated by commas
fn comma_separated(arena: &AstArena, tokens: &[u32]) -> Vec<u32> {
    let mut children: Vec<u32> = Vec::with_capacity(tokens.len() * 2);
    for &token in tokens {
        if !children.is_empty() {
            children.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
        }
        children.push(token);
    }
    children
}

/// divide the terms of a sum and the arguments of `min()` and `max()` by a positive number
fn divide_by_number(arena: &AstArena, numerator: u32, divisor: u32) -> u32 {
    if arena.data_types.get(numerator) == EnumToken::BinaryExpressionTokenType
        && matches!(arena.numeric_value.get(numerator) as u8, EnumToken::Add | EnumToken::Plus | EnumToken::Sub)
    {
        let mut terms: Vec<(bool, u32)> = Vec::new();
        collect_terms(arena, numerator, false, &mut terms);
        if !terms.iter().all(|&(_, term)| can_divide_by_number(arena, term)) {
            return do_evaluate(arena, numerator, divisor, EnumToken::Div);
        }
        let mut result: Option<u32> = None;
        for (negative, term) in terms {
            let value = divide_by_number(arena, arena.clone_node_deep(term, true, None), arena.clone_node_deep(divisor, true, None));
            result = Some(match result {
                None if negative => {
                    let minus_one = token_at(arena, EnumToken::NumberTokenType, value, TokenValue::Num(-1.0), None);
                    do_evaluate(arena, minus_one, value, EnumToken::Mul)
                }
                None => value,
                Some(sum) => do_evaluate(arena, sum, value, if negative { EnumToken::Sub } else { EnumToken::Add }),
            });
        }
        if let Some(result) = result {
            return result;
        }
    }
    if is_min_max(arena, numerator) {
        if !can_divide_by_number(arena, numerator) {
            return do_evaluate(arena, numerator, divisor, EnumToken::Div);
        }
        let Some(expressions) = argument_expressions(arena, numerator) else {
            return do_evaluate(arena, numerator, divisor, EnumToken::Div);
        };
        let args: Vec<u32> =
            expressions.into_iter().map(|expression| divide_by_number(arena, expression, arena.clone_node_deep(divisor, true, None))).collect();
        let result = arena.clone_node_deep(numerator, true, None);
        arena.set_token_list(result, &comma_separated(arena, &args));
        return match factor_common_fraction(arena, result, &args) {
            Some(factored) if rendered_length(arena, factored) < rendered_length(arena, result) => factored,
            _ => result,
        };
    }
    do_evaluate(arena, numerator, divisor, EnumToken::Div)
}

/// `min(25vw/3, 431px/3)` is `min(25vw, 431px)/3`, None when the arguments do not have the same denominator
fn factor_common_fraction(arena: &AstArena, token: u32, args: &[u32]) -> Option<u32> {
    if args.len() < 2 {
        return None;
    }
    let mut denominator: Option<(u32, f64)> = None;
    let mut numerators: Vec<u32> = Vec::with_capacity(args.len());
    for &arg in args {
        let fraction = arena.get_fraction(arg);
        if fraction == 0 {
            return None;
        }
        let numerator_value = get_value(arena, arena.first_child.get(fraction))?;
        let denominator_token = arena.last_child.get(fraction);
        let value = get_value(arena, denominator_token)?;
        if arena.data_types.get(denominator_token) != EnumToken::NumberTokenType
            || arena.unit.get(denominator_token) != 0
            || !numerator_value.is_finite()
            || !value.is_finite()
            || value == 0.0
        {
            return None;
        }
        let (reduced_numerator, divisor) = simplify(numerator_value, value);
        if divisor <= 1.0 || denominator.is_some_and(|(_, d)| d != divisor) {
            return None;
        }
        denominator.get_or_insert((denominator_token, divisor));
        let numerator_token = arena.clone_node_deep(arg, true, None);
        set_numeric_value(arena, numerator_token, NumOrFraction::Num(reduced_numerator));
        numerators.push(numerator_token);
    }
    let (denominator, denominator_value) = denominator?;
    let common_denominator = arena.clone_node_deep(denominator, true, None);
    set_numeric_value(arena, common_denominator, NumOrFraction::Num(denominator_value));
    let min_max = arena.clone_node_deep(token, true, None);
    arena.set_token_list(min_max, &comma_separated(arena, &numerators));
    let result = arena.create_binary_expression(EnumToken::Div, min_max, common_denominator);
    arena.span_location(result, token, denominator);
    Some(result)
}

/// true if a value can be divided by a number: a scalar, a sum of scalars, `min()` and `max()` of them
fn can_divide_by_number(arena: &AstArena, numerator: u32) -> bool {
    if arena.data_types.get(numerator) == EnumToken::BinaryExpressionTokenType {
        if !matches!(arena.numeric_value.get(numerator) as u8, EnumToken::Add | EnumToken::Plus | EnumToken::Sub) {
            return false;
        }
        let mut terms: Vec<(bool, u32)> = Vec::new();
        collect_terms(arena, numerator, false, &mut terms);
        return terms.iter().all(|&(_, term)| can_divide_by_number(arena, term));
    }
    if is_min_max(arena, numerator) {
        return argument_expressions(arena, numerator)
            .is_some_and(|expressions| expressions.iter().all(|&expression| can_divide_by_number(arena, expression)));
    }
    is_scalar_token(arena, numerator)
}

/// true if a token is an operator of a calculation: `+`, `-`, `*`, `/`
fn is_operator(arena: &AstArena, token: u32) -> bool {
    let typ = arena.data_types.get(token);
    matches!(typ, EnumToken::Add | EnumToken::Plus | EnumToken::Sub | EnumToken::Mul | EnumToken::Div | EnumToken::Star)
        || (typ == EnumToken::LiteralTokenType && matches!(&*str_of(arena, token), "+" | "-" | "*" | "/"))
}

/// true if tokens are a calculation: a value, or values separated by operators (`1px + 2px`). several values separated
/// by whitespace are not a calculation (`1fr 2fr`). `tokens`: the tokens, without the whitespace and the comments
fn is_calculation(arena: &AstArena, tokens: &[u32]) -> bool {
    tokens.iter().enumerate().all(|(i, &token)| is_operator(arena, token) == (i % 2 == 1)) && tokens.len() % 2 == 1
}

/// true if a token is a number, a percentage or a dimension whose value is 0
fn is_zero(arena: &AstArena, token: u32) -> bool {
    is_numeric_token_type(arena.data_types.get(token)) && !arena.has_fraction(token) && arena.numeric_value.get(token) == 0.0
}

/// true if a zero can be dropped from a sum: a number, a percentage, or a dimension that can be added to another term
fn can_drop_zero_term(arena: &AstArena, zero: u32, terms: &[(bool, u32)]) -> bool {
    let is_number = |token: u32| matches!(arena.data_types.get(token), EnumToken::NumberTokenType | EnumToken::PercentageTokenType);
    is_number(zero) || terms.iter().any(|&(_, term)| term != zero && !is_number(term) && can_add(arena, zero, term))
}

/// true if a zero can be added to every term of a sum: it is dropped without changing the type of the sum
fn fits_sum(arena: &AstArena, zero: u32, terms: &[u32]) -> bool {
    terms.iter().all(|&term| term == zero || can_add(arena, zero, term))
}

fn is_scalar_token(arena: &AstArena, token: u32) -> bool {
    let typ = arena.data_types.get(token);
    let iden = typ == EnumToken::IdenTokenType;
    arena.unit.get(token) != 0
        || typ == EnumToken::MathFunctionTokenType
        || (typ == EnumToken::FunctionTokenType && is_math_func(&str_of(arena, token)))
        || (iden && {
            let v = str_of(arena, token);
            math_constant(&v).is_some() || &*v == "NaN" || equals_ignore_case(&v, "Infinity") || equals_ignore_case(&v, "-Infinity")
        })
        || matches!(
            typ,
            EnumToken::NumberTokenType
                | EnumToken::FractionTokenType
                | EnumToken::PercentageTokenType
                | EnumToken::NaNTokenType
                | EnumToken::InfinityTokenType
                | EnumToken::NegativeInfinityTokenType
        )
}

/// generate a binary expression tree, 0 when there is no operand
pub fn build_expression(arena: &AstArena, tokens: &[u32]) -> u32 {
    // the comments are not operands: `calc(1px /* c */ + 2px)`
    let is_operand = |t: u32| !matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType);
    let mut filtered: Vec<u32> = Vec::with_capacity(tokens.len());
    for &token in tokens {
        // the tokens of a list are the tokens of the expression, see factor()
        if arena.data_types.get(token) == EnumToken::ListToken {
            filtered.extend(arena.tokens(token).into_iter().filter(|&t| is_operand(t)));
        } else if is_operand(token) {
            filtered.push(token);
        }
    }
    let first = factor(arena, filtered, &["/", "*"]);
    factor(arena, first, &["+", "-"]).first().copied().unwrap_or(0)
}

fn get_arithmetic_operation(op: &str) -> u8 {
    match op {
        "+" => EnumToken::Add,
        "-" => EnumToken::Sub,
        "/" => EnumToken::Div,
        _ => EnumToken::Mul,
    }
}

/// generate a binary expression tree
fn factor_token(arena: &AstArena, token: u32) -> u32 {
    let typ = arena.data_types.get(token);
    if typ == EnumToken::ParensTokenType
        || (matches!(typ, EnumToken::MathFunctionTokenType | EnumToken::FunctionTokenType) && &*str_of(arena, token) == "calc")
    {
        return match build_expression(arena, &arena.tokens(token)) {
            0 => token,
            expression => expression,
        };
    }
    token
}

/// generate a binary expression tree
fn factor(arena: &AstArena, mut tokens: Vec<u32>, ops: &[&str]) -> Vec<u32> {
    let op_list: Vec<u8> = ops.iter().map(|x| get_arithmetic_operation(x)).collect();
    if tokens.len() == 1 {
        return vec![factor_token(arena, tokens[0])];
    }
    let mut i: isize = 0;
    while (i as usize) < tokens.len() {
        let iu = i as usize;
        if arena.data_types.get(tokens[iu]) == EnumToken::ListToken {
            let inner = arena.tokens(tokens[iu]);
            tokens.splice(iu..iu + 1, inner);
            if iu >= tokens.len() {
                break;
            }
        }
        let typ = arena.data_types.get(tokens[iu]);
        let is_op = op_list.contains(&if typ == EnumToken::Plus { EnumToken::Add } else { typ });
        let literal_op = typ == EnumToken::LiteralTokenType && ops.contains(&&*str_of(arena, tokens[iu]));
        if is_op || typ == EnumToken::Star || literal_op {
            let op = if is_op {
                if typ == EnumToken::Plus {
                    EnumToken::Add
                } else {
                    typ
                }
            } else {
                get_arithmetic_operation(&str_of(arena, tokens[iu]))
            };
            let prev = if iu > 0 { tokens[iu - 1] } else { 0 };
            let next = tokens.get(iu + 1).copied().unwrap_or(0);
            let expression = arena.create_binary_expression(op, factor_token(arena, prev), factor_token(arena, next));
            arena.span_location(expression, prev, next);
            let start = iu.saturating_sub(1);
            let end = (iu + 2).min(tokens.len());
            tokens.splice(start..end, [expression]);
            i -= 1;
        }
        i += 1;
    }
    tokens
}
