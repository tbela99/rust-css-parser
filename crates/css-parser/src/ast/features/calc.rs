//! Port of `src/ast/features/calc.ts`.

use super::r#type::FeatureWalkMode;
use super::{FeatureResult, MinifyFeature, SharedFeature};
use crate::ast::arena::{is_numeric_token_type, AstArena, TokenField, TokenValue};
use crate::ast::math::expression::evaluate;
use crate::ast::minify::MinifyContext;
use crate::ast::mixins::utils::is_in_template;
use crate::ast::types::{EnumAstNodeStatus, EnumToken};
use crate::ast::walk::{ValueWalker, WalkerValueOptions};
use crate::options::ParserOptions;
use crate::printer::render::{render_value, RenderOptions};
use crate::syntax::constants::{is_function_type, MATH_FUNCS};
use crate::syntax::syntax::minify_number;
use std::cell::RefCell;
use crate::utils::fx::HashSet;
use std::rc::Rc;

/// compute `calc()` and the other math functions, see `Features.COMPUTE_CALC_EXPRESSION`
pub struct ComputeCalcExpressionFeature;

const ACCEPT: [u8; 2] = [EnumToken::RuleNodeType, EnumToken::AtRuleNodeType];

impl ComputeCalcExpressionFeature {
    /// add the feature to the list when it is enabled by the options
    pub fn register(options: &ParserOptions, features: &mut Vec<SharedFeature>) {
        if options.has_feature(crate::ast::types::Features::COMPUTE_CALC_EXPRESSION) {
            features.push(Rc::new(RefCell::new(ComputeCalcExpressionFeature)));
        }
    }
}

impl MinifyFeature for ComputeCalcExpressionFeature {
    fn accept(&self) -> Option<&[u8]> {
        Some(&ACCEPT)
    }

    fn ordering(&self) -> i32 {
        3
    }

    fn process_mode(&self) -> u32 {
        FeatureWalkMode::Post
    }

    fn run(&mut self, arena: &AstArena, ast: u32, _options: &ParserOptions, _parent: u32, _context: &mut MinifyContext, _mode: u32) -> FeatureResult {
        // the mixin and custom function bodies are templates: the expressions are computed once they are used
        if arena.flags.get(ast) & EnumAstNodeStatus::HasChildren == 0 || is_in_template(arena, ast) {
            return FeatureResult::None;
        }
        let t = |x: u32| arena.data_types.get(x);
        let s = |x: u32| arena.resolve_string(arena.string_value.get(x));
        let mut node = arena.first_child.get(ast);
        while node != 0 {
            if t(node) == EnumToken::DeclarationNodeType && has_expression(arena, node) {
                // function tokens already evaluated, created on demand
                let mut set: Option<HashSet<u32>> = None;
                let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
                while let Some(value) = walker.next(arena) {
                    // the parent of a detached token is the declaration
                    let parent = match arena.get_value_parent(value) {
                        0 => node,
                        p => p,
                    };
                    if t(parent) == EnumToken::BinaryExpressionTokenType {
                        continue;
                    }
                    let typ = t(value);
                    if typ == EnumToken::BinaryExpressionTokenType {
                        let length = rendered_length(arena, value);
                        let result = evaluate(arena, &[value]);
                        if !result.is_empty() && result.iter().map(|&v| rendered_length(arena, v)).sum::<usize>() <= length {
                            arena.replace_token(value, &result);
                        }
                        continue;
                    }
                    if !is_function_type(typ) {
                        continue;
                    }
                    let set = set.get_or_insert_with(HashSet::default);
                    if !set.insert(value) {
                        continue;
                    }
                    let name = s(value);
                    // a malformed expression that a substituted function may complete is not evaluated:
                    // `calc(1px var(--op) 2px)`, see parse_declaration()
                    let should_evaluate = arena.flags.get(value) & EnumAstNodeStatus::Malformed == 0
                        && (typ == EnumToken::MathFunctionTokenType || (typ == EnumToken::FunctionTokenType && MATH_FUNCS.contains(&name.as_str())));
                    if !should_evaluate {
                        continue;
                    }
                    // the value is kept if the computed value is longer: calc(asin(2) * 1px)
                    let length = rendered_length(arena, value);
                    let cp: Vec<u32> = if name != "calc" { vec![value] } else { arena.tokens(value) };
                    let values = evaluate(arena, &cp);
                    // fix a + -b into a - b
                    let mut inner = ValueWalker::of_tokens(&values, WalkerValueOptions::default(), false);
                    while let Some(v) = inner.next(arena) {
                        if t(v) == EnumToken::BinaryExpressionTokenType {
                            let r = if arena.get_child_at(v, TokenField::R).is_none() { 0 } else { arena.field_tokens(v, TokenField::R).first().copied().unwrap_or(0) };
                            if arena.numeric_value.get(v) as u8 == EnumToken::Add && is_numeric_token_type(t(r)) && arena.numeric_value.get(r) < 0.0 {
                                arena.numeric_value.set(v, EnumToken::Sub as f64);
                                arena.numeric_value.set(r, -arena.numeric_value.get(r));
                            }
                        }
                    }
                    // the value is replaced by the computed tokens or wrapped into a calc() function
                    if values.len() == 1 && t(values[0]) != EnumToken::BinaryExpressionTokenType {
                        let v0 = values[0];
                        let wrap = !is_math_function(arena, parent)
                            && (!is_numeric_token_type(t(v0)) || arena.has_fraction(v0))
                            && !(t(v0) == EnumToken::MathFunctionTokenType || (t(v0) == EnumToken::FunctionTokenType && MATH_FUNCS.contains(&s(v0).as_str())));
                        let mut computed = if wrap { create_calc(arena, value, &values) } else { v0 };
                        // a fraction is replaced by its value when it is exact and shorter: calc(1/8) -> .125,
                        // calc(100/3) is kept
                        if wrap && arena.has_fraction(v0) && minify_number(arena.numeric_value.get(v0)).parse::<f64>().ok() == Some(arena.numeric_value.get(v0)) {
                            let quotient = without_fraction(arena, v0);
                            if rendered_length(arena, quotient) < rendered_length(arena, computed) {
                                computed = quotient;
                            }
                        }
                        replace_if_shorter(arena, value, computed, length);
                    } else {
                        let calc = create_calc(arena, value, &values);
                        replace_if_shorter(arena, value, calc, length);
                    }
                }
            }
            node = arena.next_sibling.get(node);
        }
        FeatureResult::None
    }
}

/// minified length of a token, in UTF-16 code units like the typescript string length
fn rendered_length(arena: &AstArena, token: u32) -> usize {
    thread_local! {
        // the computed value is compared with the original one in its minified form
        static OPTIONS: RenderOptions = RenderOptions { minify: Some(true), ..RenderOptions::default() };
    }
    // no cache: the render memo would return a stale string once the token is updated
    OPTIONS.with(|options| render_value(arena, token, options).encode_utf16().count())
}

/// replace the value by the computed token unless it is longer than the value
fn replace_if_shorter(arena: &AstArena, value: u32, computed: u32, length: usize) {
    if rendered_length(arena, computed) <= length {
        arena.replace_token(value, &[computed]);
    }
}

/// the token is a math function
fn is_math_function(arena: &AstArena, token: u32) -> bool {
    let typ = arena.data_types.get(token);
    typ == EnumToken::MathFunctionTokenType
        || (typ == EnumToken::FunctionTokenType && arena.resolve_string(arena.string_value.get(token)) == "calc")
}

/// copy of a numeric token without its fraction: 1/8 -> .125, 1px/8 -> .125px
fn without_fraction(arena: &AstArena, token: u32) -> u32 {
    let quotient = arena.create_token(arena.data_types.get(token), TokenValue::Num(arena.numeric_value.get(token)), None);
    arena.unit.set(quotient, arena.unit.get(token));
    arena.copy_location(quotient, token);
    quotient
}

/// wrap tokens into a calc() function
fn create_calc(arena: &AstArena, source: u32, values: &[u32]) -> u32 {
    let calc = arena.create_function(EnumToken::MathFunctionTokenType, "calc", Some(values));
    arena.copy_location(calc, source);
    calc
}

/// true if a value token of the declaration is a function, an expression or has children
fn has_expression(arena: &AstArena, node: u32) -> bool {
    let mut token = arena.first_token.get(node);
    while token != 0 {
        let typ = arena.data_types.get(token);
        if typ == EnumToken::BinaryExpressionTokenType || is_function_type(typ) || arena.first_token.get(token) != 0 || arena.first_child.get(token) != 0 {
            return true;
        }
        token = arena.next_sibling.get(token);
    }
    false
}
