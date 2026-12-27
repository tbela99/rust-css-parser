//! Port of `src/parser/declaration/set.ts`.

use super::{str_list, JsMap};
use crate::ast::arena::{is_numeric_token_type, AstArena, StrOrId, TokenValue};
use crate::ast::types::{EnumAstNodeStatus, EnumToken};
use crate::parser::utils::eq::eq_token;
use crate::syntax::color::color::convert_color;
use crate::syntax::color::oklab::get_oklab_components;
use crate::syntax::color::utils::distance::is_ok_lab_close;
use crate::syntax::syntax::is_length;
use crate::ast::types::ColorType;
use crate::parser::utils::text::lowercase;
use crate::printer::render::{render_value, RenderOptions};
use serde_json::Value;
use super::remap::remap_units;

/// `value != null`
fn non_null_value(value: Option<&'static Value>) -> Option<&'static Value> {
    value.filter(|v| !v.is_null())
}

/// the alpha of a color
fn alpha(arena: &AstArena, color: u32) -> f64 {
    convert_color(arena, color, ColorType::OKLAB).and_then(|oklab| get_oklab_components(arena, oklab)).and_then(|c| c.get(3).copied()).unwrap_or(1.0)
}

/// true if two values are equal: the same token, or two colors with the same value and the same alpha (`#00f` and
/// `blue`, `is_ok_lab_close()` does not compare the alpha)
fn eq_value(arena: &AstArena, a: u32, b: u32) -> bool {
    eq_token(arena, a, b)
        || (arena.data_types.get(a) == EnumToken::ColorTokenType
            && arena.data_types.get(b) == EnumToken::ColorTokenType
            && is_ok_lab_close(arena, a, b)
            && alpha(arena, a) == alpha(arena, b))
}

/// true if two values of the sides are equal: the same value, or two zeros when one of them is a length (`0` and `0px`)
fn is_same_value(arena: &AstArena, t: u32, k: u32) -> bool {
    if is_numeric_token_type(arena.data_types.get(t))
        && is_numeric_token_type(arena.data_types.get(k))
        && arena.numeric_value.get(t) == 0.0
        && arena.numeric_value.get(k) == 0.0
        && !arena.has_fraction(t)
        && !arena.has_fraction(k)
        && (is_length(arena, k) || is_length(arena, t))
    {
        return true;
    }
    eq_value(arena, t, k)
}

/// the index of the value of a side: the values of the omitted sides are the values of the opposite sides (`margin: 1px
/// 2px` is `margin: 1px 2px 1px 2px`)
fn side_index(mut index: usize, count: usize) -> usize {
    while index > 0 && index >= count {
        if index > 1 {
            index %= 2;
        } else {
            index = 0;
            break;
        }
    }
    index
}

fn dedup(arena: &AstArena, values: &mut [Vec<u32>]) {
    for value in values.iter_mut() {
        let mut i = value.len();
        while i > 1 {
            i -= 1;
            if is_same_value(arena, value[i], value[if i == 1 { 0 } else { i % 2 }]) {
                value.remove(i);
                continue;
            }
            break;
        }
    }
}

/// the values of the sides that repeat the opposite sides are omitted, see [`dedup`]. a value is a list of tokens:
/// `auto 100px auto 100px` is `auto 100px`
fn dedup_components(arena: &AstArena, values: &mut Vec<Vec<u32>>) {
    let mut i = values.len();
    while i > 1 {
        i -= 1;
        let a = &values[i];
        let b = &values[if i == 1 { 0 } else { i % 2 }];
        if a.len() == b.len() && a.iter().zip(b).all(|(&t, &k)| is_same_value(arena, t, k)) {
            values.remove(i);
            continue;
        }
        break;
    }
}

/// true if a value contains var(), env(), if() or attr(), at any depth: the value is computed when it is used. the longhands
/// are merged when their values are identical, an invalid value would invalidate the other values of the shorthand
/// (`contain-intrinsic-width: var(--a); contain-intrinsic-height: 100px` is kept)
fn is_computed_later(arena: &AstArena, tokens: &[u32]) -> bool {
    tokens.iter().any(|&token| {
        let typ = arena.data_types.get(token);
        crate::syntax::constants::is_wild_card_type(typ)
            // `light-dark()` of generic arguments is matched like var(): `light-dark(var(--a), var(--b))`
            || crate::syntax::constants::is_generic_light_dark(arena, token)
            || (arena.first_token.get(token) != 0 && is_computed_later(arena, &arena.tokens(token)))
    })
}

/// the tokens separated by a whitespace
fn spaced(arena: &AstArena, tokens: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut result = Vec::new();
    for token in tokens {
        if !result.is_empty() {
            result.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
        }
        result.push(token);
    }
    result
}

/// the tokens without the whitespace and the comments
fn significant(arena: &AstArena, tokens: Vec<u32>) -> Vec<u32> {
    tokens.into_iter().filter(|&c| !matches!(arena.data_types.get(c), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)).collect()
}

/// set of declarations that can be merged into a single shorthand declaration
pub struct PropertySet {
    config: &'static Value,
    /// the declarations, by property name
    pub declarations: JsMap<u32>,
    /// a declaration that precedes the set sets a property that the shorthand resets without setting it, see
    /// [`PropertySet::close`]
    closed: bool,
    /// the declarations are minified: the values of the shorthand and its longhands are replaced by their equivalent
    /// values of another token type when they are not longer, see [`remap_units`]
    pub minify: bool,
}

impl PropertySet {
    /// an empty set for a shorthand
    pub fn new(config: &'static Value) -> Self {
        Self { config, declarations: JsMap::new(), closed: false, minify: false }
    }

    /// close the shorthand: a declaration that precedes the set sets a property that the shorthand resets without
    /// setting it. the shorthand is not constructed from the longhands, it would reset the declaration. a shorthand
    /// that is written is kept, see the `resets` of the configuration (scripts/shorthand) and `PropertyList::add`
    pub fn close(&mut self) -> &mut Self {
        self.closed = true;
        self
    }

    /// true if the shorthand is not constructed from the longhands, see [`PropertySet::close`]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn shorthand(&self) -> &'static str {
        self.config["shorthand"].as_str().unwrap_or("")
    }

    /// the values of the shorthand are a comma separated list: the items are expanded and merged separately
    fn is_list(&self) -> bool {
        self.config.get("multiple").and_then(|v| v.as_bool()) == Some(true)
            && self.config.get("separator").and_then(|s| s.get("typ")).and_then(|v| v.as_str()) == Some("Comma")
    }

    /// add a declaration: a shorthand is split into its longhands
    pub fn add(&mut self, arena: &AstArena, declaration: u32) -> &mut Self {
        let nam = arena.resolve_string(arena.name.get(declaration));
        // the longhands of a set have the same syntax: the values of the shorthand are remapped like their values
        if self.minify {
            remap_units(arena, arena.tokens(declaration), non_null_value(self.config.get("remapUnits")));
        }
        let shorthand = self.shorthand();
        if nam == shorthand {
            self.declarations = JsMap::new();
        } else if self.declarations.has(shorthand) && (self.declarations.len() > 1 || is_computed_later(arena, &arena.tokens(declaration))) {
            // the shorthand is not expanded when a value that follows it contains var(), env() or if(): the
            // declarations are kept as they are written. `margin: 1px; margin-top: var(--a)` is kept
            self.declarations.set(nam, declaration);
            return self;
        } else if self.declarations.has(shorthand) && self.has_modifiers() {
            // expand the shorthand
            self.expand(arena);
            self.declarations.set(nam, declaration);
            return self;
        } else if let Some(&existing) = self.declarations.get(shorthand) {
            // expand the shorthand
            let types = str_list(&self.config["types"]);
            let keywords = str_list(&self.config["keywords"]);
            let separator = self.config.get("separator").and_then(|s| s.get("val")).and_then(|v| v.as_str());
            let mut is_valid = true;
            let mut tokens: Vec<Vec<u32>> = Vec::new();
            for token in arena.token_iter(existing) {
                let typ = arena.data_types.get(token);
                if types.iter().any(|t| EnumToken::value(t) == Some(typ))
                    || (typ == EnumToken::NumberTokenType
                        && arena.numeric_value.get(token) == 0.0
                        && (types.contains(&"Length") || types.contains(&"Angle") || types.contains(&"Dimension")))
                {
                    if tokens.is_empty() {
                        tokens.push(Vec::new());
                    }
                    tokens.last_mut().unwrap().push(token);
                    continue;
                }
                if typ != EnumToken::WhitespaceTokenType && typ != EnumToken::CommentTokenType {
                    if typ == EnumToken::IdenTokenType && keywords.contains(&&*arena.resolve_string(arena.string_value.get(token))) {
                        if tokens.is_empty() {
                            tokens.push(Vec::new());
                        }
                        tokens.last_mut().unwrap().push(token);
                        // the keyword is a value: `margin-inline: auto` is expanded
                        continue;
                    }
                    if (typ == EnumToken::LiteralTokenType && separator.is_some_and(|s| arena.string_equals(arena.string_value.get(token), s)))
                        || (typ == EnumToken::CommaTokenType && self.is_list())
                    {
                        tokens.push(Vec::new());
                        continue;
                    }
                    is_valid = false;
                    break;
                }
            }
            if is_valid && !tokens.is_empty() {
                self.declarations.delete(shorthand);
                let properties = str_list(&self.config["properties"]);
                for values in &tokens {
                    for (index, property) in properties.iter().enumerate() {
                        if !self.declarations.has(property) {
                            let node = arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(property), Some(&[]), 0, None);
                            self.declarations.set(*property, node);
                        }
                        let index = side_index(index, values.len());
                        let node = *self.declarations.get(property).unwrap();
                        if arena.first_token.get(node) != 0 {
                            // the items of a list are separated by commas: `view-timeline-inset: 1px 2px, 3px`
                            // is `view-timeline-inset-start: 1px, 3px; view-timeline-inset-end: 2px, 3px`
                            let typ = if self.is_list() { EnumToken::CommaTokenType } else { EnumToken::WhitespaceTokenType };
                            arena.append_token(node, arena.create_token(typ, TokenValue::None, None));
                        }
                        // typescript: `values[index]` may be undefined
                        if let Some(&value) = values.get(index) {
                            arena.append_token(node, arena.clone_node_deep(value, true, None));
                        }
                    }
                }
            }
            self.declarations.set(nam, declaration);
            return self;
        }
        self.declarations.set(nam, declaration);
        self
    }

    /// `config.modifiers != null`
    fn has_modifiers(&self) -> bool {
        self.config.get("modifiers").is_some_and(|m| !m.is_null())
    }

    /// true if a token is a value of the properties: a type or a keyword of the configuration
    fn accepts(&self, arena: &AstArena, token: u32) -> bool {
        let typ = arena.data_types.get(token);
        let types = str_list(&self.config["types"]);
        types.iter().any(|t| EnumToken::value(t) == Some(typ))
            || (typ == EnumToken::NumberTokenType
                && arena.numeric_value.get(token) == 0.0
                && (types.contains(&"Length") || types.contains(&"Angle") || types.contains(&"Dimension")))
            || (typ == EnumToken::IdenTokenType
                && arena.with_string(arena.string_value.get(token), |s| str_list(&self.config["keywords"]).contains(&&*lowercase(s))))
    }

    /// the values of the properties of a set with `modifiers`: a value is a modifier followed by a value, or a value.
    /// `auto 100px none` is `auto 100px` and `none`. `validate`: the values are a type or a keyword of the
    /// configuration. None if a modifier is not followed by a value, or if a value is not valid
    fn components(&self, arena: &AstArena, tokens: &[u32], validate: bool) -> Option<Vec<Vec<u32>>> {
        let modifiers = str_list(&self.config["modifiers"]);
        let mut result: Vec<Vec<u32>> = Vec::new();
        let mut modifier: Option<u32> = None;
        for &token in tokens {
            let typ = arena.data_types.get(token);
            if typ == EnumToken::WhitespaceTokenType || typ == EnumToken::CommentTokenType {
                continue;
            }
            if typ == EnumToken::IdenTokenType && arena.with_string(arena.string_value.get(token), |s| modifiers.contains(&&*lowercase(s))) {
                if modifier.is_some() {
                    return None;
                }
                modifier = Some(token);
                continue;
            }
            if validate && !self.accepts(arena, token) {
                return None;
            }
            result.push(match modifier.take() {
                None => vec![token],
                Some(m) => vec![m, token],
            });
        }
        if modifier.is_none() { Some(result) } else { None }
    }

    /// the shorthand of a set with `modifiers` is expanded into its properties: `contain-intrinsic-size: auto 100px`
    /// is `contain-intrinsic-width: auto 100px; contain-intrinsic-height: auto 100px`. the shorthand is kept when a
    /// value is not valid
    fn expand(&mut self, arena: &AstArena) {
        let shorthand = self.shorthand();
        let Some(&existing) = self.declarations.get(shorthand) else {
            return;
        };
        let properties = str_list(&self.config["properties"]);
        let Some(values) = self.components(arena, &arena.tokens(existing), true) else {
            return;
        };
        if values.is_empty() || values.len() > properties.len() {
            return;
        }
        self.declarations.delete(shorthand);
        for (index, property) in properties.iter().enumerate() {
            let tokens = spaced(arena, values[side_index(index, values.len())].iter().map(|&t| arena.clone_node_deep(t, true, None)));
            let node = arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(property), Some(&tokens), 0, None);
            self.declarations.set(*property, node);
        }
    }

    /// true if the declarations can be written as the shorthand
    pub fn is_shorthand(&self) -> bool {
        if self.declarations.has(self.shorthand()) {
            return self.declarations.len() == 1;
        }
        self.config["properties"].as_array().map_or(0, |a| a.len()) == self.declarations.len()
    }

    /// the declarations: the merged shorthand when the set is complete (`[Symbol.iterator]()`)
    pub fn iterate(&mut self, arena: &AstArena) -> Vec<u32> {
        let values: Vec<u32> = self.declarations.values().copied().collect();
        let properties = str_list(&self.config["properties"]);
        // the shorthand is not constructed from the longhands: it would reset a declaration that precedes them
        if self.closed && !self.declarations.has(self.shorthand()) {
            return values;
        }
        // the !important declarations are not merged
        if !self.declarations.has(self.shorthand()) && values.iter().any(|&d| arena.flags.get(d) & EnumAstNodeStatus::ImportantDeclaration != 0) {
            return values;
        }
        // the shorthand is not expanded (a value is not a length, a percentage or a keyword): the declarations are
        // rendered as they are written
        if self.declarations.has(self.shorthand()) && self.declarations.len() > 1 {
            return values;
        }
        if self.declarations.len() < properties.len() {
            if self.is_shorthand() {
                let mut val: Vec<u32> = arena
                    .tokens(values[0])
                    .into_iter()
                    .filter(|&c| !matches!(arena.data_types.get(c), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
                    .collect();
                // the values that can be computed from the previous ones are omitted: `margin: 1px 1px` is `margin: 1px`,
                // `border-color: red #f00` is `border-color: red`
                if self.has_modifiers() {
                    // a value is a modifier and the value that follows it: `auto 100px auto 100px` is `auto 100px`
                    if let Some(mut components) = self.components(arena, &val, false) {
                        dedup_components(arena, &mut components);
                        val = components.concat();
                    }
                } else if self.config.get("separator").is_none_or(|v| v.is_null()) || self.is_list() {
                    // each item of a list is minified: `view-timeline-inset: 10px 10px, auto auto` is `10px, auto`
                    let mut items: Vec<Vec<u32>> = vec![Vec::new()];
                    for &token in &val {
                        if arena.data_types.get(token) == EnumToken::CommaTokenType {
                            items.push(Vec::new());
                        } else {
                            items.last_mut().unwrap().push(token);
                        }
                    }
                    dedup(arena, &mut items);
                    val.clear();
                    for item in items {
                        if !val.is_empty() {
                            val.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
                        }
                        val.extend(item);
                    }
                }
                let mut list: Vec<u32> = Vec::new();
                for curr in val {
                    if !list.is_empty() {
                        list.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                    }
                    list.push(curr);
                }
                arena.set_token_list(values[0], &list);
            }
            return values;
        }
        let property_tokens = |property: &str| self.declarations.get(property).map_or_else(Vec::new, |&id| arena.tokens(id));
        if properties.iter().any(|property| is_computed_later(arena, &property_tokens(property))) {
            // a value contains var(), env() or if(): the properties are merged when their values are identical.
            // `margin-top: var(--a); margin-right: var(--a); margin-bottom: var(--a); margin-left: var(--a)` is
            // `margin: var(--a)`, `margin-top: var(--a); margin-right: 1px; ...` is kept. the values of a set whose
            // properties have several values (`border-radius`) are kept: `var(--a)` may be one or two values of a corner
            if self.config.get("separator").is_some_and(|v| !v.is_null()) {
                return values;
            }
            thread_local! {
                static OPTIONS: RenderOptions = RenderOptions { minify: Some(true), ..RenderOptions::default() };
            }
            let groups: Vec<Vec<u32>> = properties.iter().map(|property| significant(arena, property_tokens(property))).collect();
            let render = |tokens: &[u32]| OPTIONS.with(|options| tokens.iter().map(|&t| render_value(arena, t, options)).collect::<Vec<_>>().join(" "));
            let value = render(&groups[0]);
            if !groups.iter().all(|tokens| render(tokens) == value) {
                return values;
            }
            let tokens = spaced(arena, groups[0].iter().map(|&t| arena.clone_node_deep(t, true, None)));
            return vec![arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(self.shorthand()), Some(&tokens), 0, None)];
        }
        if self.has_modifiers() {
            // the value of each property is a modifier and a value, or a value: `contain-intrinsic-width: auto 100px;
            // contain-intrinsic-height: none` is `contain-intrinsic-size: auto 100px none`
            let mut groups: Vec<Vec<u32>> = Vec::new();
            for property in &properties {
                match self.components(arena, &property_tokens(property), false) {
                    Some(mut components) if components.len() == 1 => groups.push(components.pop().unwrap()),
                    _ => return values,
                }
            }
            dedup_components(arena, &mut groups);
            // tokens are shared with the original declarations
            let tokens = spaced(arena, groups.concat().into_iter().map(|t| if arena.parents.get(t) != 0 { arena.clone_node_deep(t, true, None) } else { t }));
            return vec![arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(self.shorthand()), Some(&tokens), 0, None)];
        }
        let mut groups: Vec<Vec<u32>> = Vec::new();
        for property in &properties {
            let mut index = 0;
            let tokens = self.declarations.get(property).map_or_else(Vec::new, |&id| arena.tokens(id));
            for token in tokens {
                // the items of a list are separated by commas
                if arena.data_types.get(token) == EnumToken::WhitespaceTokenType
                    || (arena.data_types.get(token) == EnumToken::CommaTokenType && self.is_list())
                {
                    continue;
                }
                if groups.len() == index {
                    groups.push(Vec::new());
                }
                groups[index].push(token);
                index += 1;
            }
        }
        if self.config.get("valueSeparator").is_none_or(|v| v.is_null()) {
            dedup(arena, &mut groups);
        }
        let separator = self.config.get("separator").and_then(|s| s.get("val")).and_then(|v| v.as_str());
        let mut acc: Vec<u32> = Vec::new();
        for mut curr in groups {
            if curr.len() > 1 {
                let k = curr.len() * 2 - 1;
                let mut i = 1;
                while i < k {
                    curr.insert(i, arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                    i += 2;
                }
            }
            if !acc.is_empty() {
                acc.push(if self.is_list() {
                    arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None)
                } else {
                    arena.create_token(EnumToken::LiteralTokenType, separator.map_or(TokenValue::None, TokenValue::Str), None)
                });
            }
            for token in curr {
                // tokens are shared with the original declarations
                acc.push(if arena.parents.get(token) != 0 { arena.clone_node_deep(token, true, None) } else { token });
            }
        }
        vec![arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(self.shorthand()), Some(&acc), 0, None)]
    }
}
