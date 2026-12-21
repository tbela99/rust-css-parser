//! Port of `src/ast/features/inlinecssvariables.ts`.

use super::r#type::FeatureWalkMode;
use super::{FeatureResult, MinifyFeature, SharedFeature};
use crate::ast::arena::{AstArena, StrOrId, TokenField, TokenValue};
use crate::ast::strings::SharedStr;
use crate::ast::minify::{split_rule, MinifyContext};
use crate::ast::mixins::utils::is_in_template;
use crate::ast::types::{EnumAstNodeStatus, EnumToken, Features};
use crate::ast::walk::{ValueWalker, WalkerValueOptions};
use crate::options::{ConvertColor, ParserOptions};
use crate::printer::render::render_value;
use crate::syntax::color::utils::validate::ColorStatus;
use crate::syntax::constants::MATH_FUNCS;
use crate::syntax::syntax::get_color_status;
use crate::types::ErrorDescription;
use crate::validation::match_::token_location;
use crate::parser::parse::parse_at_rule_prelude;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// a custom property that may be inlined (`VariableScopeInfo`)
pub struct VariableScopeInfo {
    /// Replaceable
    pub replaceable: bool,
    /// the rule that declares the property
    pub parent: u32,
    /// Declaration node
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

/// the token that follows a token, whitespace and comments skipped
fn next_significant_token(arena: &AstArena, mut token: u32) -> u32 {
    while token != 0 && matches!(arena.data_types.get(token), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
        token = arena.next_sibling.get(token);
    }
    token
}

/// the name of the variable of `var(--a)` or `var(--a, fallback)`
fn get_variable_name(arena: &AstArena, value: u32) -> Option<SharedStr> {
    let typ = arena.data_types.get(value);
    if typ == EnumToken::MathFunctionTokenType || (typ == EnumToken::WildCardFunctionTokenType && arena.string_equals(arena.string_value.get(value), "var")) {
        let first = next_significant_token(arena, arena.first_token.get(value));
        let next = if first == 0 { 0 } else { next_significant_token(arena, arena.next_sibling.get(first)) };
        // var(--a) or var(--a, fallback)
        if first != 0 && arena.data_types.get(first) == EnumToken::DashedIdenTokenType && (next == 0 || arena.data_types.get(next) == EnumToken::CommaTokenType) {
            return Some(arena.resolve_string(arena.string_value.get(first)));
        }
    }
    None
}

/// the variable replaced with its value: `var(--a)` or `var(--a, fallback)` whose value is defined in a replaceable
/// declaration. the fallback is not used: the value of a declaration of `:root` is never the guaranteed-invalid value.
/// returns the name of the variable and its declaration
fn get_replaceable_variable(arena: &AstArena, value: u32, variable_scope: &VariableScope) -> Option<(SharedStr, u32)> {
    let name = get_variable_name(arena, value)?;
    let scope = variable_scope.borrow();
    // the variable declaration may have been released
    if let Some(info) = scope.get(&name) {
        if info.replaceable && arena.name.get(info.node) != 0 && arena.parents.get(value) != 0 {
            return Some((name, info.node));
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

/// replace the variables that are declared after the declaration of the variable that references them:
/// `--a: var(--b); --b: red`. a circular reference is not replaced. `stack`: the declarations of the variables that are
/// being resolved
fn resolve_variable(arena: &AstArena, node: u32, variable_scope: &VariableScope, stack: &mut Vec<u32>) {
    if !stack.contains(&node) && has_replaceable_variable(arena, node, variable_scope) {
        stack.push(node);
        replace(arena, node, variable_scope, None, stack);
        stack.pop();
    }
}

/// the declaration of a variable is important
fn is_important(arena: &AstArena, node: u32) -> bool {
    let mut token = arena.last_token.get(node);
    while token != 0 {
        if arena.data_types.get(token) == EnumToken::ImportantTokenType {
            return true;
        }
        token = arena.previous_sibling.get(token);
    }
    false
}

/// a copy of the value of a variable. `!important` applies to the declaration of the variable, it is not a part of its
/// value: `--a: red !important` is `red`
fn clone_variable_value(arena: &AstArena, node: u32) -> Vec<u32> {
    let mut tokens = arena.tokens(node);
    if is_important(arena, node) {
        while tokens.last().is_some_and(|&t| matches!(arena.data_types.get(t), EnumToken::ImportantTokenType | EnumToken::WhitespaceTokenType)) {
            tokens.pop();
        }
    }
    tokens.into_iter().map(|t| arena.clone_node_deep(t, true, None)).collect()
}

/// replace the variables of a declaration with their values. `replaced_variables` records the variables that are
/// replaced (their name and their declaration). returns true if a variable is replaced
fn replace(arena: &AstArena, node: u32, variable_scope: &VariableScope, mut replaced_variables: Option<&mut Vec<(SharedStr, u32)>>, stack: &mut Vec<u32>) -> bool {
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
        if let Some((name, declaration)) = get_replaceable_variable(arena, value, variable_scope).filter(|(_, d)| *d != node) {
            resolve_variable(arena, declaration, variable_scope, stack);
            let tokens = clone_variable_value(arena, declaration);
            arena.replace_token(value, &tokens);
            // the value of the variable contains an hdr color: the declaration is lowered, see Features::LOWER_HDR_COLORS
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

/// a custom media query defined with `@custom-media --name <media-query-list>`, see `Features::INLINE_CUSTOM_MEDIA`
pub struct CustomMediaDefinition {
    /// the `@custom-media` at-rule
    pub node: u32,
    /// the name of the custom media query
    pub name: String,
    /// the media queries of the definition, as they are written
    pub queries: Vec<String>,
    /// the definition is replaced in a scope: it is replaced with a comment when it is not used
    pub resolvable: Cell<bool>,
    /// the definition is part of a circular chain of references in a scope: it is invalid in that scope, and it is kept
    pub circular: Cell<bool>,
    /// the definition is used by an at-rule that is not inlined: it is kept
    pub referenced: Cell<bool>,
}

/// the custom media queries in scope at a position of the stylesheet: a definition is in scope until a new definition
/// with the same name replaces it
#[derive(Default)]
pub struct CustomMediaScope {
    /// the definitions in scope: the index of the definition in the registry, by name
    pub definitions: HashMap<String, usize>,
    /// the media queries of the definitions with the custom media queries they use replaced. `None` when they cannot
    /// be replaced
    pub resolved: RefCell<HashMap<usize, Option<Vec<String>>>>,
    /// the definitions that are part of a circular chain of references in this scope. the scopes before are not updated
    pub circular: RefCell<HashSet<usize>>,
}

/// the custom media queries of a stylesheet (`context.customMedia`)
#[derive(Default)]
pub struct CustomMediaRegistry {
    /// the definitions in document order
    pub definitions: Vec<CustomMediaDefinition>,
    /// the custom media queries in scope at each `@media` rule
    pub scopes: HashMap<u32, Rc<CustomMediaScope>>,
}

/// `[a-zA-Z0-9_-]|[^\x00-\x7f]`
fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte >= 0x80
}

/// the end of the custom media query name that starts at `start` (`--(?:[a-zA-Z0-9_-]|[^\x00-\x7f]|\\.)+`)
fn custom_media_name_end(text: &[u8], start: usize) -> Option<usize> {
    if !text[start..].starts_with(b"--") {
        return None;
    }
    let mut i = start + 2;
    while i < text.len() {
        if text[i] == b'\\' && i + 1 < text.len() {
            i += 2;
        } else if is_ident_byte(text[i]) {
            i += 1;
        } else {
            break;
        }
    }
    if i == start + 2 {
        None
    } else {
        Some(i)
    }
}

/// a custom media query in parens: `(--name)`. the start and the end of the parens, and the name
struct CustomMediaMatch {
    start: usize,
    end: usize,
    name: String,
}

/// the first custom media query of a media query. the arguments of a function are ignored: `(width: var(--a))`
fn find_custom_media(query: &str) -> Option<CustomMediaMatch> {
    let text = query.as_bytes();
    for start in 0..text.len() {
        if text[start] != b'(' || (start > 0 && (is_ident_byte(text[start - 1]) || text[start - 1] == b'\\')) {
            continue;
        }
        let mut i = start + 1;
        while i < text.len() && text[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(name_end) = custom_media_name_end(text, i) else {
            continue;
        };
        let mut end = name_end;
        while end < text.len() && text[end].is_ascii_whitespace() {
            end += 1;
        }
        if end < text.len() && text[end] == b')' {
            return Some(CustomMediaMatch { start, end: end + 1, name: query[i..name_end].to_string() });
        }
    }
    None
}

/// split a media query list at its top level commas
fn split_media_query_list(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut result = Vec::new();
    let mut depth: i32 = 0;
    let mut quote: u8 = 0;
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let char = bytes[i];
        if char == b'\\' {
            i += 1;
        } else if quote != 0 {
            if char == quote {
                quote = 0;
            }
        } else if char == b'"' || char == b'\'' {
            quote = char;
        } else if char == b'(' || char == b'[' {
            depth += 1;
        } else if char == b')' || char == b']' {
            depth -= 1;
        } else if char == b',' && depth == 0 {
            result.push(text[start..i].trim().to_string());
            start = i + 1;
        }
        i += 1;
    }
    result.push(text[start.min(text.len())..].trim().to_string());
    result
}

/// the text that follows a keyword, case ignored
fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    match text.get(..keyword.len()) {
        Some(prefix) if prefix.eq_ignore_ascii_case(keyword) => Some(&text[keyword.len()..]),
        _ => None,
    }
}

/// the media query is a media condition: `(color)`, `not (color)`, `(color) and (hover)`
fn is_media_condition(query: &str) -> bool {
    query.starts_with('(') || strip_keyword(query, "not").is_some_and(|rest| rest.trim_start().starts_with('('))
}

/// the media condition in parens: `(color)` is kept, `(color) and (hover)` is `((color) and (hover))`
fn wrap_media_condition(condition: &str) -> String {
    if condition.starts_with('(') {
        let bytes = condition.as_bytes();
        let mut depth = 0;
        let mut i = 0;
        while i < bytes.len() {
            let char = bytes[i];
            if char == b'\\' {
                i += 1;
            } else if char == b'(' {
                depth += 1;
            } else if char == b')' {
                depth -= 1;
                if depth == 0 {
                    // the first parens span the condition
                    if i == bytes.len() - 1 {
                        return condition.to_string();
                    }
                    break;
                }
            }
            i += 1;
        }
    }
    format!("({})", condition)
}

/// replace a custom media query of a media query with its definition. `None` when the custom media query cannot be
/// replaced
fn replace_custom_media(query: &str, found: &CustomMediaMatch, definition: &[String]) -> Option<Vec<String>> {
    // '(--modern)': the media queries of the definition
    if found.end - found.start == query.len() {
        return Some(definition.to_vec());
    }
    let before = &query[..found.start];
    let after = &query[found.end..];
    // 'not (--modern)'
    if after.is_empty()
        && strip_keyword(before, "not").is_some_and(|rest| rest.trim().is_empty())
        && definition.len() == 1
        && !is_media_condition(&definition[0])
    {
        // 'not screen' is 'screen'
        if let Some(rest) = strip_keyword(&definition[0], "not") {
            if rest.starts_with(|c: char| c.is_whitespace()) {
                return Some(vec![rest.trim_start().to_string()]);
            }
        }
        if strip_keyword(&definition[0], "only").is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace())) {
            return None;
        }
        return Some(vec![format!("not {}", definition[0])]);
    }
    // a media type cannot be used in a media condition
    if !definition.iter().all(|d| is_media_condition(d)) {
        return None;
    }
    // ',' is 'or'
    let condition = if definition.len() == 1 {
        wrap_media_condition(&definition[0])
    } else {
        format!("({})", definition.iter().map(|d| wrap_media_condition(d)).collect::<Vec<_>>().join(" or "))
    };
    Some(vec![format!("{}{}{}", before, condition, after)])
}

/// replace the custom media queries of a media query list. `lookup`: the media queries of a custom media query,
/// `None` when it cannot be replaced. `names`: the names of the custom media queries that are used. `None` when a
/// custom media query cannot be replaced
fn replace_custom_media_list(
    queries: &[String],
    lookup: &mut dyn FnMut(&str) -> Option<Vec<String>>,
    mut names: Option<&mut Vec<String>>,
) -> Option<Vec<String>> {
    let mut result = Vec::new();
    // the queries that contain custom media queries are processed again
    let mut stack: Vec<String> = queries.iter().rev().cloned().collect();
    let mut failed = false;
    while let Some(query) = stack.pop() {
        let Some(found) = find_custom_media(&query) else {
            result.push(query);
            continue;
        };
        if let Some(names) = names.as_deref_mut() {
            if !names.contains(&found.name) {
                names.push(found.name.clone());
            }
        }
        let replaced = lookup(&found.name).and_then(|definition| replace_custom_media(&query, &found, &definition));
        let Some(replaced) = replaced else {
            failed = true;
            // the other custom media queries are recorded
            if names.is_none() {
                break;
            }
            stack.push(query[found.end..].to_string());
            continue;
        };
        for item in replaced.into_iter().rev() {
            stack.push(item);
        }
    }
    if failed {
        None
    } else {
        Some(result)
    }
}

/// the media queries of a custom media query with the custom media queries it uses replaced. `stack`: the definitions
/// being resolved, used to detect circular chains of references. `None` when the custom media query is not defined,
/// when it is part of a circular chain of references, or when a custom media query cannot be replaced
fn resolve_custom_media(
    definitions: &[CustomMediaDefinition],
    scope: &CustomMediaScope,
    name: &str,
    stack: &mut Vec<usize>,
) -> Option<Vec<String>> {
    let index = *scope.definitions.get(name)?;
    if let Some(position) = stack.iter().position(|&d| d == index) {
        // the definitions of the loop are invalid
        for &d in &stack[position..] {
            definitions[d].circular.set(true);
            scope.circular.borrow_mut().insert(d);
        }
        return None;
    }
    let cached = scope.resolved.borrow().contains_key(&index);
    if !cached {
        stack.push(index);
        let resolved = replace_custom_media_list(
            &definitions[index].queries,
            &mut |name: &str| resolve_custom_media(definitions, scope, name, stack),
            None,
        );
        stack.pop();
        let circular = scope.circular.borrow().contains(&index);
        if resolved.is_some() && !circular {
            definitions[index].resolvable.set(true);
        }
        scope.resolved.borrow_mut().insert(index, if circular { None } else { resolved });
    }
    if scope.circular.borrow().contains(&index) {
        return None;
    }
    scope.resolved.borrow().get(&index).cloned().flatten()
}

/// the custom media queries are used by an at-rule that is not inlined: they are kept, and so are the custom media
/// queries they use
fn keep_custom_media(definitions: &[CustomMediaDefinition], scope: &CustomMediaScope, names: &[String]) {
    for name in names {
        let Some(&index) = scope.definitions.get(name) else {
            continue;
        };
        let definition = &definitions[index];
        if definition.referenced.get() {
            continue;
        }
        definition.referenced.set(true);
        let mut used = Vec::new();
        replace_custom_media_list(&definition.queries, &mut |_| None, Some(&mut used));
        keep_custom_media(definitions, scope, &used);
    }
}

/// the definition of a valid `@custom-media` at-rule
fn create_custom_media(arena: &AstArena, node: u32) -> Option<CustomMediaDefinition> {
    // an invalid custom media query is not inlined
    if arena.flags.get(node) & EnumAstNodeStatus::StateMask != EnumAstNodeStatus::Validated {
        return None;
    }
    let text = arena.resolve_string(arena.string_value.get(node)).to_string();
    let name_end = custom_media_name_end(text.as_bytes(), 0)?;
    let rest = text[name_end..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let value = rest.trim().to_lowercase();
    Some(CustomMediaDefinition {
        node,
        name: text[..name_end].to_string(),
        // 'true' matches all media, 'false' matches no media
        queries: if value == "true" {
            vec!["all".to_string()]
        } else if value == "false" {
            vec!["not all".to_string()]
        } else {
            split_media_query_list(rest)
        },
        resolvable: Cell::new(false),
        circular: Cell::new(false),
        referenced: Cell::new(false),
    })
}

/// collect the custom media queries of a node in document order. `@custom-media` has no body: the scope of a
/// definition is its first ancestor at-rule or the stylesheet. it is used by the `@media` rules that follow it in that
/// scope, until a new definition with the same name replaces it. returns the custom media queries in scope after the
/// children of the node
fn collect_custom_media(arena: &AstArena, parent: u32, registry: &mut CustomMediaRegistry, mut scope: Rc<CustomMediaScope>) -> Rc<CustomMediaScope> {
    let mut node = arena.first_child.get(parent);
    while node != 0 {
        let typ = arena.data_types.get(node);
        if typ == EnumToken::RuleNodeType {
            // a style rule is not a scope: its definitions are in scope after it
            if arena.flags.get(node) & EnumAstNodeStatus::HasChildren != 0 {
                scope = collect_custom_media(arena, node, registry, scope);
            }
        } else if typ == EnumToken::AtRuleNodeType {
            if arena.string_equals_ignore_case(arena.name.get(node), "custom-media") {
                if let Some(definition) = create_custom_media(arena, node) {
                    let mut definitions = scope.definitions.clone();
                    // the new definition replaces the previous one. the scopes before are not updated
                    definitions.insert(definition.name.clone(), registry.definitions.len());
                    registry.definitions.push(definition);
                    scope = Rc::new(CustomMediaScope { definitions, ..Default::default() });
                    // the circular chains of references are detected in every scope
                    let names: Vec<String> = scope.definitions.keys().cloned().collect();
                    for name in names {
                        resolve_custom_media(&registry.definitions, &scope, &name, &mut Vec::new());
                    }
                }
            } else {
                if arena.string_equals_ignore_case(arena.name.get(node), "media") {
                    registry.scopes.insert(node, scope.clone());
                }
                // an at-rule is a scope: its definitions are not used after it
                if arena.flags.get(node) & EnumAstNodeStatus::HasChildren != 0 {
                    collect_custom_media(arena, node, registry, scope.clone());
                }
            }
        }
        node = arena.next_sibling.get(node);
    }
    scope
}

/// the custom media queries of the stylesheet. the circular chains of references are reported
fn get_custom_media(arena: &AstArena, ast: u32, options: &ParserOptions, errors: Option<&mut Vec<ErrorDescription>>) -> CustomMediaRegistry {
    let mut registry = CustomMediaRegistry::default();
    let mut root = ast;
    while arena.parents.get(root) != 0 && arena.data_types.get(root) != EnumToken::StyleSheetNodeType {
        root = arena.parents.get(root);
    }
    collect_custom_media(arena, root, &mut registry, Rc::new(CustomMediaScope::default()));
    let mut errors = errors;
    for definition in &registry.definitions {
        if definition.circular.get() {
            // a circular chain of references invalidates the custom media queries involved
            arena.flags.set(
                definition.node,
                (arena.flags.get(definition.node) & !EnumAstNodeStatus::StateMask) | EnumAstNodeStatus::ValidationFailed,
            );
            if let Some(errors) = errors.as_deref_mut() {
                let mut error = ErrorDescription::ignore(format!("circular custom media reference: {}", definition.name)).with_node(definition.node);
                error.location = token_location(arena, definition.node, options);
                errors.push(error);
            }
        }
    }
    registry
}

/// the custom media queries of the stylesheet, built once (`context.customMedia`)
fn custom_media_registry(arena: &AstArena, ast: u32, options: &ParserOptions, context: &mut MinifyContext) -> Rc<CustomMediaRegistry> {
    if context.get_mut::<Rc<CustomMediaRegistry>>("customMedia").is_none() {
        let registry = Rc::new(get_custom_media(arena, ast, options, context.errors.as_mut()));
        context.get_or_insert_with("customMedia", || registry);
    }
    context.get_mut::<Rc<CustomMediaRegistry>>("customMedia").cloned().unwrap_or_default()
}

/// replace the custom media queries of a `@media` rule with the definitions in scope. the rule is unchanged when a
/// custom media query cannot be replaced, or when the media query list is invalid
fn inline_custom_media(arena: &AstArena, ast: u32, options: &ParserOptions, context: &mut MinifyContext) {
    let registry = custom_media_registry(arena, ast, options, context);
    let Some(scope) = registry.scopes.get(&ast) else {
        return;
    };
    let prelude = arena.resolve_string(arena.string_value.get(ast)).to_string();
    if scope.definitions.is_empty() || find_custom_media(&prelude).is_none() {
        return;
    }
    let definitions = &registry.definitions;
    let queries = replace_custom_media_list(
        &split_media_query_list(&prelude),
        &mut |name: &str| resolve_custom_media(definitions, scope, name, &mut Vec::new()),
        None,
    );
    let node = queries.and_then(|queries| {
        let name = arena.resolve_string(arena.name.get(ast)).to_string();
        parse_at_rule_prelude(arena, &name, &queries.join(","), arena.parents.get(ast), options, &mut Vec::new())
    });
    let valid = node.is_some_and(|node| arena.flags.get(node) & EnumAstNodeStatus::StateMask == EnumAstNodeStatus::Validated);
    if !valid {
        let mut names = Vec::new();
        replace_custom_media_list(&split_media_query_list(&prelude), &mut |_| None, Some(&mut names));
        keep_custom_media(definitions, scope, &names);
        if let Some(node) = node {
            arena.release(Some(node), true);
        }
        return;
    }
    let node = node.unwrap();
    let tokens = arena.tokens(node);
    let replaced = arena.tokens(ast);
    arena.set_token_list(node, &[]);
    arena.set_token_list(ast, &tokens);
    arena.string_value.set(ast, arena.string_value.get(node));
    for token in replaced {
        arena.release(Some(token), true);
    }
    arena.release(Some(node), true);
}

/// `features`: the enabled features, `Features::INLINE_CSS_VARIABLES` and `Features::INLINE_CUSTOM_MEDIA`
pub struct InlineCssVariablesFeature {
    /// the enabled features: `Features.INLINE_CSS_VARIABLES` and `Features.INLINE_CUSTOM_MEDIA`
    pub features: u32,
}

const ACCEPT: [u8; 2] = [EnumToken::RuleNodeType, EnumToken::AtRuleNodeType];

impl InlineCssVariablesFeature {
    /// add the feature to the list when it is enabled by the options
    pub fn register(options: &ParserOptions, features: &mut Vec<SharedFeature>) {
        let flags = options.features.unwrap_or(Features::DEFAULT) & (Features::INLINE_CSS_VARIABLES | Features::INLINE_CUSTOM_MEDIA);
        if flags != 0 {
            features.push(Rc::new(RefCell::new(InlineCssVariablesFeature { features: flags })));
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
        if self.features & Features::INLINE_CUSTOM_MEDIA != 0
            && arena.data_types.get(ast) == EnumToken::AtRuleNodeType
            && arena.string_equals_ignore_case(arena.name.get(ast), "media")
        {
            inline_custom_media(arena, ast, _options, context);
        }
        // the variables of a mixin or a custom function body are private variables
        if self.features & Features::INLINE_CSS_VARIABLES == 0
            || arena.flags.get(ast) & EnumAstNodeStatus::HasChildren == 0
            || is_in_template(arena, ast)
        {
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
                    // an important declaration is not overridden: `:root{--a:red!important}:root{--a:blue}`
                    let previous = variable_scope.borrow().get(&name).filter(|info| info.replaceable).map(|info| info.node);
                    if is_root
                        && previous.is_some_and(|p| arena.name.get(p) != 0 && is_important(arena, p))
                        && !is_important(arena, node)
                    {
                        node = next;
                        continue;
                    }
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
                    if recursive && replace(arena, node, &variable_scope, None, &mut Vec::new()) {
                        has_invalid_color(arena, node, None, _options);
                    }
                } else if has_replaceable_variable(arena, node, &variable_scope) {
                    // the values are restored when the substitution produces an invalid value
                    let values: Vec<u32> = arena.tokens(node).into_iter().map(|t| arena.clone_node_deep(t, true, None)).collect();
                    let mut replaced_variables: Vec<(SharedStr, u32)> = Vec::new();
                    if replace(arena, node, &variable_scope, Some(&mut replaced_variables), &mut Vec::new())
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
                    replace(arena, node, &variable_scope, None, &mut Vec::new());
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
        // the custom media queries are replaced with a comment, even when they are not used
        if self.features & Features::INLINE_CUSTOM_MEDIA != 0 {
            let registry = custom_media_registry(arena, _ast, _options, context);
            for definition in &registry.definitions {
                // the definitions that are invalid, never replaced, or still used, are kept
                if definition.circular.get() || !definition.resolvable.get() || definition.referenced.get() || arena.parents.get(definition.node) == 0 {
                    continue;
                }
                let text = format!("/* @custom-media {} */", arena.resolve_string(arena.string_value.get(definition.node)));
                let comment = arena.create_comment(EnumToken::CommentTokenType, StrOrId::Str(&text));
                arena.replace_child(definition.node, &[comment]);
                arena.detach(definition.node);
            }
        }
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
