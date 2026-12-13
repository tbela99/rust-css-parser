//! Port of `src/ast/features/inlinecssvariables.ts`.

use super::r#type::FeatureWalkMode;
use super::{FeatureResult, MinifyFeature, SharedFeature};
use crate::ast::arena::{AstArena, StrOrId, TokenField, TokenValue};
use crate::ast::strings::SharedStr;
use crate::ast::minify::{split_rule, MinifyContext};
use crate::ast::mixins::utils::is_in_template;
use crate::ast::types::{EnumAstNodeStatus, EnumToken};
use crate::ast::walk::{ValueWalker, WalkerValueOptions};
use crate::options::{ConvertColor, ParserOptions};
use crate::printer::render::render_value;
use crate::syntax::color::utils::validate::ColorStatus;
use crate::syntax::constants::MATH_FUNCS;
use crate::syntax::syntax::get_color_status;
use crate::types::ErrorDescription;
use crate::validation::match_::token_location;
use std::cell::RefCell;
use std::rc::Rc;

/// a custom property that may be inlined (`VariableScopeInfo`)
pub struct VariableScopeInfo {
    pub replaceable: bool,
    /// the rule that declares the property
    pub parent: u32,
    pub node: u32,
    /// detached copies of the value tokens
    pub values: Vec<u32>,
    /// the variable is still referenced: a declaration is kept as it is written because its substitution produced an
    /// invalid value. the declaration of the variable is not removed
    pub referenced: bool,
}

/// the custom properties by name, insertion ordered (`context.variableScope`)
pub type VariableScope = Rc<RefCell<crate::parser::declaration::JsMap<VariableScopeInfo>>>;

/// inline a binary expression into a parens token: (l op r)
fn inline_expression(arena: &AstArena, token: u32) -> Vec<u32> {
    if arena.data_types.get(token) != EnumToken::BinaryExpressionTokenType {
        return vec![token];
    }
    let mut chi = inline_expression(arena, arena.field(token, TokenField::L));
    chi.push(arena.create_token(arena.numeric_value.get(token) as u8, TokenValue::None, None));
    chi.extend(inline_expression(arena, arena.field(token, TokenField::R)));
    vec![arena.create_list(EnumToken::ParensTokenType, Some(&chi))]
}

/// the variable replaced with its value: `var(--a)` whose value is defined in a replaceable declaration. returns the
/// name of the variable and its declaration
fn get_replaceable_variable(arena: &AstArena, value: u32, variable_scope: &VariableScope) -> Option<(SharedStr, u32)> {
    let typ = arena.data_types.get(value);
    if typ == EnumToken::MathFunctionTokenType || (typ == EnumToken::WildCardFunctionTokenType && arena.string_equals(arena.string_value.get(value), "var")) {
        let first = arena.first_token.get(value);
        if first != 0 && arena.next_sibling.get(first) == 0 && arena.data_types.get(first) == EnumToken::DashedIdenTokenType {
            let scope = variable_scope.borrow();
            let name = arena.resolve_string(arena.string_value.get(first));
            // the variable declaration may have been released
            if let Some(info) = scope.get(&name) {
                if info.replaceable && arena.name.get(info.node) != 0 && arena.parents.get(value) != 0 {
                    return Some((name, info.node));
                }
            }
        }
    }
    None
}

/// the declaration contains a variable that can be replaced with its value
fn has_replaceable_variable(arena: &AstArena, node: u32, variable_scope: &VariableScope) -> bool {
    let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
    while let Some(value) = walker.next(arena) {
        if get_replaceable_variable(arena, value, variable_scope).is_some() {
            return true;
        }
    }
    false
}

/// replace the variables of a declaration with their values. `replaced_variables` records the variables that are
/// replaced (their name and their declaration). returns true if a variable is replaced
fn replace(arena: &AstArena, node: u32, variable_scope: &VariableScope, mut replaced_variables: Option<&mut Vec<(SharedStr, u32)>>) -> bool {
    let mut replaced = false;
    let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
    while let Some(value) = walker.next(arena) {
        // the parent of a detached token is the declaration
        let parent_value = match arena.get_value_parent(value) {
            0 => node,
            p => p,
        };
        if arena.data_types.get(value) == EnumToken::BinaryExpressionTokenType && parent_value != node && arena.parents.get(value) == parent_value {
            arena.replace_token(value, &inline_expression(arena, value));
        }
    }
    let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
    while let Some(value) = walker.next(arena) {
        if let Some((name, declaration)) = get_replaceable_variable(arena, value, variable_scope) {
            let tokens: Vec<u32> = arena.tokens(declaration).into_iter().map(|t| arena.clone_node_deep(t, true, None)).collect();
            arena.replace_token(value, &tokens);
            // the value of the variable contains an hdr color: the declaration is lowered, see Features::HDR_COLORS
            arena.flags.set(node, arena.flags.get(node) | (arena.flags.get(declaration) & crate::ast::types::EnumAstNodeStatus::HdrColor));
            if let Some(replaced_variables) = replaced_variables.as_deref_mut() {
                if !replaced_variables.iter().any(|(n, d)| *d == declaration && *n == name) {
                    replaced_variables.push((name, declaration));
                }
            }
            replaced = true;
        }
    }
    replaced
}

/// check the colors of a declaration whose variables are replaced: the number of their arguments may have changed,
/// their commas may come from a variable (see `EnumAstNodeStatus::ModernColorSyntax`). `rgba(var(--rgb) .03)` is
/// `rgba(0, 0, 0 .03)` with `--rgb: 0, 0, 0`: the color is invalid, the substitution is not completed. returns true if a color is invalid
fn has_invalid_color(arena: &AstArena, node: u32, mut errors: Option<&mut Vec<ErrorDescription>>, options: &ParserOptions) -> bool {
    let mut colors: Vec<u32> = Vec::new();
    let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
    while let Some(value) = walker.next(arena) {
        if arena.data_types.get(value) == EnumToken::ColorTokenType && arena.first_token.get(value) != 0 {
            colors.push(value);
        }
    }
    let mut invalid = false;
    // a color is checked after the colors it contains: `color-mix(in srgb, red, rgb(var(--a) 0 / .5))`
    for &color in colors.iter().rev() {
        let mut color_errors: Vec<ErrorDescription> = Vec::new();
        // a color may be invalid before the variables are inlined: the value of a variable is a custom property
        if get_color_status(arena, color, Some(&mut color_errors), true) == ColorStatus::Invalid {
            invalid = true;
            if let Some(errors) = errors.as_deref_mut() {
                let message = color_errors.last().map_or_else(|| "invalid color".to_string(), |e| e.message.clone());
                // the substitution is not completed: the declaration is kept as it is written
                let mut error = ErrorDescription::ignore(message).with_node(node);
                error.location = token_location(arena, node, options);
                errors.push(error);
            }
        }
    }
    invalid
}

pub struct InlineCssVariablesFeature;

const ACCEPT: [u8; 2] = [EnumToken::RuleNodeType, EnumToken::AtRuleNodeType];

impl InlineCssVariablesFeature {
    pub fn register(options: &ParserOptions, features: &mut Vec<SharedFeature>) {
        if options.has_feature(crate::ast::types::Features::INLINE_CSS_VARIABLES) {
            features.push(Rc::new(RefCell::new(InlineCssVariablesFeature)));
        }
    }
}

impl MinifyFeature for InlineCssVariablesFeature {
    fn accept(&self) -> Option<&[u8]> {
        Some(&ACCEPT)
    }

    fn ordering(&self) -> i32 {
        2
    }

    fn process_mode(&self) -> u32 {
        FeatureWalkMode::Post
    }

    fn run(&mut self, arena: &AstArena, ast: u32, _options: &ParserOptions, parent: u32, context: &mut MinifyContext, _mode: u32) -> FeatureResult {
        // the variables of a mixin or a custom function body are private variables
        if arena.flags.get(ast) & EnumAstNodeStatus::HasChildren == 0 || is_in_template(arena, ast) {
            return FeatureResult::None;
        }
        let variable_scope: VariableScope = context.get_or_insert_with("variableScope", VariableScope::default).clone();
        // [':root', 'html']
        let is_root = arena.data_types.get(parent) == EnumToken::StyleSheetNodeType && arena.data_types.get(ast) == EnumToken::RuleNodeType && {
            let raw = arena.raw.borrow().get(&ast).cloned().unwrap_or_else(|| std::rc::Rc::new(crate::ast::arena::RawSelector::from(split_rule(&arena.resolve_string(arena.name.get(ast))))));
            raw.iter().any(|segment| segment.iter().any(|s| s == ":root" || s == "html"))
        };
        let mut node = arena.first_child.get(ast);
        while node != 0 {
            let next = arena.next_sibling.get(node);
            if arena.data_types.get(node) == EnumToken::DeclarationNodeType {
                if arena.string_starts_with(arena.name.get(node), "--") {
                    // css variable: the last declaration wins
                    let name = arena.resolve_string(arena.name.get(node));
                    let values = arena.tokens(node).into_iter().map(|t| arena.clone_node_deep(t, true, None)).collect();
                    variable_scope.borrow_mut().set(name, VariableScopeInfo { replaceable: is_root, parent: ast, node, values, referenced: false });
                    let mut recursive = false;
                    let mut walker = ValueWalker::of_node(arena, node, WalkerValueOptions::default(), false);
                    while let Some(value) = walker.next(arena) {
                        let typ = arena.data_types.get(value);
                        if typ == EnumToken::MathFunctionTokenDefType
                            || (typ == EnumToken::WildCardFunctionTokenType
                                && arena.with_string(arena.string_value.get(value), |v| MATH_FUNCS.contains(&v) || v == "var"))
                        {
                            recursive = true;
                            break;
                        }
                    }
                    // a custom property is any value: its invalid colors are not converted, it is kept
                    if recursive && replace(arena, node, &variable_scope, None) {
                        has_invalid_color(arena, node, None, _options);
                    }
                } else if has_replaceable_variable(arena, node, &variable_scope) {
                    // the values are restored when the substitution produces an invalid value
                    let values: Vec<u32> = arena.tokens(node).into_iter().map(|t| arena.clone_node_deep(t, true, None)).collect();
                    let mut replaced_variables: Vec<(SharedStr, u32)> = Vec::new();
                    if replace(arena, node, &variable_scope, Some(&mut replaced_variables))
                        && has_invalid_color(arena, node, context.errors.as_mut(), _options)
                    {
                        // the substitution produces an invalid color: the declaration is kept as it is written
                        let substituted = arena.tokens(node);
                        arena.set_token_list(node, &values);
                        for token in substituted {
                            arena.release(Some(token), true);
                        }
                        // the declarations of the variables are still referenced, they are not removed
                        let mut scope = variable_scope.borrow_mut();
                        for (name, declaration) in replaced_variables {
                            if let Some(info) = scope.get_mut(&name).filter(|info| info.node == declaration) {
                                info.referenced = true;
                            }
                        }
                    } else {
                        for token in values {
                            arena.release(Some(token), true);
                        }
                    }
                } else {
                    replace(arena, node, &variable_scope, None);
                }
            }
            node = next;
        }
        FeatureResult::None
    }

    fn has_cleanup(&self) -> bool {
        true
    }

    fn cleanup(&mut self, arena: &AstArena, _ast: u32, _options: &ParserOptions, context: &mut MinifyContext, _mode: u32) {
        let Some(variable_scope) = context.get_mut::<VariableScope>("variableScope").cloned() else {
            return;
        };
        thread_local! {
            static OPTIONS: ParserOptions = ParserOptions { convert_color: Some(ConvertColor::Bool(false)), ..Default::default() };
        }
        for info in variable_scope.borrow().values() {
            // the declarations of the variables that are still referenced are kept. drop the declarations from :root{}
            if info.replaceable && !info.referenced && arena.parents.get(info.node) == info.parent {
                let mut text = format!("/* {}: ", arena.resolve_string(arena.name.get(info.node)));
                OPTIONS.with(|o| {
                    for &t in &info.values {
                        text.push_str(&render_value(arena, t, o));
                    }
                });
                text.push_str(" */");
                let comment = arena.create_comment(EnumToken::CommentTokenType, StrOrId::Str(&text));
                arena.replace_child(info.node, &[comment]);
                arena.detach(info.node);
            }
        }
    }
}
