//! Port of `src/parser/declaration/map.ts`.

use super::list::DeclarationMemo;
use super::remap::remap_units;
use super::set::PropertySet;
use super::{flatten, str_list, DeclEntry, JsMap};
use crate::ast::arena::{AstArena, StrOrId, TokenValue};
use crate::ast::strings::SharedStr;
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::parser::parse::parse_string;
use crate::parser::utils::config::{config_index, get_config, ConfigIndex};
use crate::parser::utils::text::lowercase;
use crate::parser::utils::type_::match_type;
use crate::printer::render::render_value;
use crate::utils::fx::HashSet;
use crate::validation::calc_type::{matches_calc_type, CalcTokens};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// the values of the longhands of an item of a shorthand, by longhand name: the tokens matched by each longhand of the
/// pattern, without the whitespace and the comments (`font-weight` => \[700\], `font-size` => \[12px\]). a longhand that is
/// not matched has no entry, a longhand whose prefix is not followed by a value has no tokens. insertion ordered, like
/// the typescript `Map`
#[derive(Clone, Default, Debug)]
pub struct Item(Vec<(&'static str, Vec<u32>)>);

impl Item {
    /// the tokens of a longhand
    pub fn get(&self, name: &str) -> Option<&Vec<u32>> {
        self.0.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    /// the tokens of a longhand, mutable
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Vec<u32>> {
        self.0.iter_mut().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    /// true if the longhand has an entry
    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// set a value: an existing key keeps its position
    pub fn set(&mut self, name: &'static str, value: Vec<u32>) {
        match self.get_mut(name) {
            Some(v) => *v = value,
            None => self.0.push((name, value)),
        }
    }

    /// remove a longhand
    pub fn delete(&mut self, name: &str) {
        self.0.retain(|(k, _)| *k != name);
    }

    /// the longhands, in insertion order
    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|(k, _)| *k)
    }

    /// the entries, in insertion order
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &Vec<u32>)> + '_ {
        self.0.iter().map(|(k, v)| (*k, v))
    }
}

/// the values set by a value of a shorthand, or by an item of a list
#[derive(Clone, Debug)]
pub struct Parsed {
    /// the values of the longhands that are set, the omitted longhands are not set
    pub values: Item,
    /// the parts of the value, in the order they are written: the value is minified in this order, see
    /// [`ShorthandModel::serialize`]
    pub order: Vec<&'static str>,
}

/// the grammar of a shorthand: the values of the shorthand are parsed into the values of its longhands, and the
/// longhands are serialized into the shortest value of the shorthand. built by [`model_of`]
pub struct ShorthandModel {
    /// the name of the shorthand
    pub shorthand: &'static str,
    /// the longhands set by the shorthand
    pub longhands: Vec<&'static str>,
    /// the value is a comma separated list: the longhand whose number of items is the number of items of the shorthand
    /// (coordinated value lists)
    pub coordinator: Option<&'static str>,
    /// the longhands of a list that are not lists: they are a value of the last item (`background-color`)
    pub last: Vec<&'static str>,
    /// the shorthands of some longhands (`grid-row` and `grid-column` in `grid-area`), with their longhands
    pub sides: Vec<(&'static str, Vec<&'static str>)>,
    /// the keywords of the shorthand: a value that is a single keyword is kept as it is written (`animation: none`)
    pub keywords: Vec<&'static str>,
    /// the values of the shorthand that set the initial values of every longhand, the shortest first (`default`)
    pub defaults: Vec<&'static str>,
    /// the well known values of the shorthand and their equivalent values (`mapping`)
    pub mapping: Option<&'static serde_json::Map<String, Value>>,
    /// the initial values of the longhands
    pub initial: Vec<(&'static str, &'static str)>,
    /// the value of an item whose values are the initial values
    pub empty: &'static str,
    /// the keywords that a value of a longhand declaration contains to be merged into the shorthand, by longhand: the
    /// browsers add `fill` to the slice of `-webkit-mask-box-image` (`-webkit-mask-box-image: url(a.png) 30` is
    /// `-webkit-mask-box-image-slice: 30 fill`), the browsers that do not implement `font-synthesis-position` ignore a
    /// value of `font-synthesis` that contains `position`
    pub requires: Vec<(&'static str, Vec<&'static str>)>,
    /// the grammar of the shorthand
    grammar: Grammar,
    /// the grammars of the sides that have a definition (`grid-row`)
    side_grammars: Vec<(&'static str, Grammar)>,
    /// the sides that have the syntax of the shorthand (`border-top`): the longhand of the pattern of each of their
    /// properties (`border-top-width` => `border-width`)
    derived: Vec<(&'static str, Vec<(&'static str, &'static str)>)>,
}

impl ShorthandModel {
    /// the longhands of a side
    pub fn side_longhands(&self, name: &str) -> Option<&[&'static str]> {
        self.sides.iter().find(|(side, _)| *side == name).map(|(_, longhands)| longhands.as_slice())
    }

    fn side_grammar(&self, name: &str) -> Option<&Grammar> {
        self.side_grammars.iter().find(|(side, _)| *side == name).map(|(_, grammar)| grammar)
    }

    fn derived(&self, name: &str) -> Option<&[(&'static str, &'static str)]> {
        self.derived.iter().find(|(side, _)| *side == name).map(|(_, properties)| properties.as_slice())
    }

    /// the initial values of the longhands
    pub fn initial(&self, longhand: &str) -> &'static str {
        self.initial.iter().find(|(name, _)| *name == longhand).map_or("", |(_, value)| value)
    }

    /// the values set by a value of the shorthand or by an item of a list. `tokens`: the tokens of the value, with the
    /// whitespace. None if the value is not parsed: the declarations are kept as they are written
    pub fn parse(&self, context: &ModelContext, tokens: &[u32], _last: bool) -> Option<Parsed> {
        self.grammar.parse(context, tokens)
    }

    /// the minified value of an item of the shorthand. `order`: the order of the parts of the value as it is written,
    /// None for the canonical order. returns the tokens, an empty list when every value is omitted, None if the values
    /// are not a value of the shorthand
    pub fn serialize(&self, context: &ModelContext, item: &Item, order: Option<&[&'static str]>, last: bool) -> Option<Vec<u32>> {
        self.grammar.serialize(context, item, order, last)
    }

    /// the values set by a side (`grid-row`)
    pub fn parse_side(&self, context: &ModelContext, side: &str, tokens: &[u32]) -> Option<Item> {
        if let Some(derived) = self.derived(side) {
            let parsed = self.grammar.parse(context, tokens)?.values;
            let mut result = Item::default();
            for &(property, longhand) in derived {
                result.set(property, parsed.get(longhand).cloned().unwrap_or_else(|| context.template(self.grammar.default_of(longhand))));
            }
            return Some(result);
        }
        let grammar = self.side_grammar(side)?;
        let mut values = grammar.parse(context, tokens)?.values;
        for &name in &grammar.pattern {
            if !values.has(name) {
                values.set(name, context.template(grammar.default_of(name)));
            }
        }
        Some(values)
    }

    /// the minified value of a side. `item`: the values of the longhands of the side
    pub fn serialize_side(&self, context: &ModelContext, side: &str, item: &Item) -> Option<Vec<u32>> {
        if let Some(derived) = self.derived(side) {
            let mut values = Item::default();
            for &(property, longhand) in derived {
                values.set(longhand, item.get(property).cloned().unwrap_or_default());
            }
            let tokens = self.grammar.serialize(context, &values, None, true)?;
            return Some(if tokens.is_empty() { context.template(self.grammar.empty()) } else { tokens });
        }
        let grammar = self.side_grammar(side)?;
        let tokens = grammar.serialize(context, item, None, true)?;
        // every value is the initial value
        Some(if tokens.is_empty() { context.template(grammar.empty()) } else { tokens })
    }

    /// the minified value of an item of a longhand declaration. `tokens`: the tokens of the item, without the
    /// whitespace and the comments. None to keep the value
    pub fn minify(&self, context: &ModelContext, longhand: &str, tokens: &[u32]) -> Option<Vec<u32>> {
        // the longhands of the sets are minified by their sets
        self.grammar.config["properties"].get(longhand)?;
        let result = self.grammar.minify(context, longhand, tokens.to_vec());
        if utf16_len(&context.render_all(&result)) < utf16_len(&context.render_all(tokens)) {
            Some(result)
        } else {
            None
        }
    }
}

/// the length of a string, in UTF-16 code units like the typescript string length
fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

thread_local! {
    static RENDER_OPTIONS: ParserOptions = ParserOptions { minify: Some(true), ..Default::default() };
    /// the options of a value whose zero keeps its unit
    static KEEP_UNIT: ParserOptions = ParserOptions { minify: Some(true), minify_values: Some(false), ..Default::default() };
}

/// the helpers of the models
pub struct ModelContext<'a> {
    /// the arena of the tokens
    pub arena: &'a AstArena,
    /// results shared by the lists of a minification: the default values are parsed once
    pub memo: Option<Rc<RefCell<DeclarationMemo>>>,
    /// the tokens that are not separated from the tokens that surround them: the interleaved values (`'a'10px'b'`)
    pub tight: Rc<RefCell<HashSet<u32>>>,
}

impl<'a> ModelContext<'a> {
    /// a context over an arena
    pub fn new(arena: &'a AstArena, memo: Option<Rc<RefCell<DeclarationMemo>>>, tight: Rc<RefCell<HashSet<u32>>>) -> Self {
        Self { arena, memo, tight }
    }

    /// the minified value of a token, lowercase
    pub fn render(&self, token: u32) -> String {
        let rendered = RENDER_OPTIONS.with(|options| render_value(self.arena, token, options));
        lowercase(&rendered).into_owned()
    }

    /// the minified value of tokens, lowercase, separated by a space
    pub fn render_all(&self, tokens: &[u32]) -> String {
        let mut result = String::new();
        for (i, &token) in tokens.iter().enumerate() {
            if i > 0 {
                result.push(' ');
            }
            result.push_str(&self.render(token));
        }
        result
    }

    /// the keyword of an identifier, lowercase. None if the token is not an identifier
    pub fn keyword(&self, token: Option<u32>) -> Option<String> {
        let token = token?;
        // `none` is a constant that matches `<image>`: `background: none`
        if self.arena.data_types.get(token) != EnumToken::IdenTokenType && !crate::syntax::constants::is_image_constant(self.arena, token) {
            return None;
        }
        Some(self.arena.with_string(self.arena.string_value.get(token), |s| lowercase(s).into_owned()))
    }

    /// true if a token is the literal `/`
    pub fn is_slash(&self, token: Option<u32>) -> bool {
        let Some(token) = token else {
            return false;
        };
        let typ = self.arena.data_types.get(token);
        typ == EnumToken::Div || (typ == EnumToken::LiteralTokenType && self.arena.string_equals(self.arena.string_value.get(token), "/"))
    }

    /// the tokens of a value, without the whitespace. the tokens are shared: they are cloned when they are attached,
    /// see `PropertyMap::declaration`
    pub fn template(&self, value: &str) -> Vec<u32> {
        let tokens = match &self.memo {
            None => parse_string(self.arena, value),
            Some(memo) => memo.borrow_mut().template(self.arena, value),
        };
        self.significant(&tokens)
    }

    /// the tokens without the whitespace and the comments
    pub fn significant(&self, tokens: &[u32]) -> Vec<u32> {
        tokens
            .iter()
            .copied()
            .filter(|&t| !matches!(self.arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
            .collect()
    }

    /// the items of a comma separated list, with their whitespace
    pub fn items(&self, tokens: &[u32]) -> Vec<Vec<u32>> {
        let mut result: Vec<Vec<u32>> = vec![Vec::new()];
        for &token in tokens {
            if self.arena.data_types.get(token) == EnumToken::CommaTokenType {
                result.push(Vec::new());
            } else {
                result.last_mut().unwrap().push(token);
            }
        }
        result
    }

    /// a detached token
    pub fn token(&self, typ: u8, value: Option<&str>) -> u32 {
        self.arena.create_token(typ, value.map_or(TokenValue::None, TokenValue::Str), None)
    }

    /// join parts: the tokens are separated by a space, except around the commas and the `/`. the whitespace of the
    /// parts is replaced
    pub fn join(&self, parts: &[Vec<u32>]) -> Vec<u32> {
        let arena = self.arena;
        let tight_set = self.tight.borrow();
        // the interleaved values are not separated: `'a'10px[b]'c'`, see `ModelContext::tight`
        let tight =
            |token: u32| arena.data_types.get(token) == EnumToken::CommaTokenType || self.is_slash(Some(token)) || tight_set.contains(&token);
        let mut result: Vec<u32> = Vec::new();
        for part in parts {
            for &token in part {
                if arena.data_types.get(token) == EnumToken::WhitespaceTokenType {
                    continue;
                }
                if let Some(&previous) = result.last() {
                    if !tight(token) && !tight(previous) {
                        result.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                    }
                }
                result.push(token);
            }
        }
        result
    }

    /// a comma token
    pub fn comma(&self) -> u32 {
        self.arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None)
    }
}

/// true if a declaration contains var(), env(), if() or attr(), or `light-dark()` of generic arguments (see
/// `is_generic_light_dark()`): its value is computed when it is used
fn is_computed_later(arena: &AstArena, declaration: u32) -> bool {
    arena.token_iter(declaration).any(|token| {
        let typ = arena.data_types.get(token);
        crate::syntax::constants::is_wild_card_type(typ) || typ == EnumToken::ImportantTokenType || crate::syntax::constants::is_generic_light_dark(arena, token)
    })
}

/// the lowercase name of a declaration
fn name_of(arena: &AstArena, declaration: u32) -> String {
    arena.with_string(arena.name.get(declaration), |s| lowercase(s).into_owned())
}

/// the rendered length of declarations, in UTF-16 code units like the typescript string length (`PropertyMap.length()`)
pub(crate) fn rendered_length(arena: &AstArena, declarations: &[u32]) -> usize {
    declarations.iter().map(|&d| RENDER_OPTIONS.with(|o| render_value(arena, d, o)).encode_utf16().count() + 1).sum()
}

/// `value != null`
fn non_null(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

/// `box != null && box !== false`
fn is_box(property: &Value) -> bool {
    !matches!(non_null(property.get("box")), None | Some(Value::Bool(false)))
}

/// the definition of a property in a set (`properties` in properties.json)
fn set_definition(name: &str) -> Option<&'static Value> {
    config_index().properties.get(name).copied().filter(|v| !v.is_null())
}

/// the items of the values of the longhands, by name: insertion ordered
type State = JsMap<Vec<Vec<u32>>>;

/// The declarations of a shorthand and of its longhands, merged into the shortest declarations with the grammar of the
/// shorthand, see [`ShorthandModel`]:
///
/// - the shorthand overrides the declarations that precede it, a longhand overrides the longhand with the same name
/// - the longhands are merged into the shorthand when every longhand is set: the default values are applied when the
///   shorthand is expanded, never when there are only longhands. they are not merged when a declaration that precedes
///   them sets a property that the shorthand resets ([`PropertyMap::close`])
/// - the items of the lists are repeated or truncated to the number of items of the coordinating longhand. the lists
///   that have another number of items are not merged
/// - the shorthand is minified, in the order it is written, or in the canonical order when it is merged with longhands
/// - the declarations are kept as they are written when a value contains `var()`, `env()` or `if()`, when a value is not
///   parsed, or when they are not longer
pub struct PropertyMap {
    /// the declarations of the group, by name: the longhands defined by a set are wrapped into the set
    pub declarations: JsMap<DeclEntry>,
    /// the definition of the shorthand (`map` in properties.json)
    config: &'static Value,
    /// results shared by the lists of a minification: the default values are parsed once
    memo: Option<Rc<RefCell<DeclarationMemo>>>,
    /// a declaration that precedes the group sets a property that the shorthand resets without setting it, see
    /// [`PropertyMap::close`]
    closed: bool,
    /// the declarations are minified: the values are replaced by their equivalent values of another token type when
    /// they are not longer, see [`remap_units`]
    pub minify: bool,
    /// the grammar of the shorthand, from its definition
    model: Rc<ShorthandModel>,
    /// see [`ModelContext::tight`]
    tight: Rc<RefCell<HashSet<u32>>>,
}

impl PropertyMap {
    /// `config`: the definition of the shorthand
    pub fn new(config: &'static Value, memo: Option<Rc<RefCell<DeclarationMemo>>>) -> Self {
        let model = model_of(config["shorthand"].as_str().unwrap_or(""));
        Self { declarations: JsMap::new(), config, memo, closed: false, minify: false, model, tight: Rc::default() }
    }

    fn context<'a>(&self, arena: &'a AstArena) -> ModelContext<'a> {
        ModelContext::new(arena, self.memo.clone(), self.tight.clone())
    }

    /// the remapped units of a longhand (`config.properties[name]?.remapUnits`)
    fn remap_units_of(&self, name: &str) -> Option<&'static Value> {
        non_null(self.config["properties"].get(name).and_then(|p| p.get("remapUnits")))
    }

    /// a declaration that precedes the group sets a property that the shorthand resets without setting it: the shorthand
    /// is not constructed from the longhands, it would reset the property. `font-kerning: none; font-size: 12px;
    /// font-family: serif` is not `font-kerning: none; font: 12px serif`. a shorthand that is written is kept
    pub fn close(&mut self) -> &mut Self {
        self.closed = true;
        self
    }

    /// true if the shorthand is not constructed from the longhands, see [`PropertyMap::close`]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// add a declaration: the shorthand overrides the declarations that precede it, a side overrides the declarations of
    /// its longhands, a longhand overrides the declaration with the same name
    pub fn add(&mut self, arena: &AstArena, declaration: u32) -> &mut Self {
        let name = name_of(arena, declaration);
        // the values of a longhand are remapped by its definition. the values of the shorthand are matched by the grammar
        if self.minify {
            remap_units(arena, arena.tokens(declaration), self.remap_units_of(&name));
        }
        let model = self.model.clone();
        if name == model.shorthand {
            self.declarations.clear();
        } else {
            // a side overrides its longhands
            for longhand in model.side_longhands(&name).unwrap_or(&[]) {
                self.declarations.delete(longhand);
            }
            // the declaration takes the place of the declaration it overrides
            self.declarations.delete(&name);
        }
        // a longhand defined by a set and its longhands are wrapped into the set, like border-width in border: the set
        // expands, reduces and reconstructs the values, `view-timeline-inset: 10px 10px` is `view-timeline-inset: 10px`
        let shorthand = self.config["shorthand"].as_str();
        match set_definition(&name).filter(|d| d.get("map").and_then(|m| m.as_str()) == shorthand) {
            Some(definition) => {
                let set_name: &'static str = definition["shorthand"].as_str().unwrap_or("");
                match self.declarations.get(set_name) {
                    Some(DeclEntry::Set(set)) => {
                        set.borrow_mut().add(arena, declaration);
                    }
                    _ => {
                        let mut set = PropertySet::new(ConfigIndex::get(&config_index().properties, set_name));
                        set.minify = self.minify;
                        set.add(arena, declaration);
                        self.declarations.set(SharedStr::from_static(set_name), DeclEntry::Set(Rc::new(RefCell::new(set))));
                    }
                }
            }
            None => self.declarations.set(name, DeclEntry::Node(declaration)),
        }
        self
    }

    /// `[Symbol.iterator]()`
    pub fn iterate(&mut self, arena: &AstArena) -> Vec<u32> {
        // the values of a longhand defined by a set are reduced by the set
        let declarations: Vec<u32> = flatten(arena, self.declarations.values());
        self.computed(arena, declarations)
    }

    /// the minified declarations, or the declarations as they are written. the declarations computed from declarations
    /// with the same structure are reused (see [`DeclarationMemo::computed`]): the kept declarations are taken by
    /// position, the new declarations are cloned. the result is not stored when the computation changed the tokens of
    /// the declarations (a remapped value): the reused result would not change them
    fn computed(&self, arena: &AstArena, declarations: Vec<u32>) -> Vec<u32> {
        let memo = self.memo.clone();
        let mut lookup: Option<(String, Vec<usize>)> = None;
        if let Some(memo) = &memo {
            let shapes: Vec<usize> = {
                let mut m = memo.borrow_mut();
                declarations.iter().map(|&d| m.shape(arena, d)).collect()
            };
            let key = format!(
                "{}\0{}{}\0{}",
                self.model.shorthand,
                self.closed as u8,
                self.minify as u8,
                shapes.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(",")
            );
            let cached = memo.borrow().computed(&key).cloned();
            if let Some(cached) = cached {
                return match cached {
                    None => declarations,
                    Some(entries) => entries
                        .iter()
                        .map(|&entry| if entry < 0 { declarations[(-entry - 1) as usize] } else { arena.clone_node_deep(entry as u32, true, None) })
                        .collect(),
                };
            }
            lookup = Some((key, shapes));
        }
        let mut result = self.compute(arena, &declarations);
        if let Some(r) = &result {
            if rendered_length(arena, r) >= rendered_length(arena, &declarations) {
                result = None;
            }
        }
        if let (Some(memo), Some((key, shapes))) = (&memo, lookup) {
            let unchanged = {
                let mut m = memo.borrow_mut();
                declarations.iter().zip(&shapes).all(|(&d, &s)| m.shape(arena, d) == s)
            };
            if unchanged {
                let entries = result.as_ref().map(|r| {
                    r.iter()
                        .map(|&d| match declarations.iter().position(|&x| x == d) {
                            Some(index) => -(index as i64) - 1,
                            None => arena.clone_node_deep(d, true, None) as i64,
                        })
                        .collect()
                });
                memo.borrow_mut().store(key, entries);
            }
        }
        result.unwrap_or(declarations)
    }

    /// the minified declarations. None when the declarations are kept as they are written
    fn compute(&self, arena: &AstArena, declarations: &[u32]) -> Option<Vec<u32>> {
        let context = self.context(arena);
        let context = &context;
        let model: &ShorthandModel = &self.model;
        // the items of the values of the longhands
        let mut state: State = JsMap::new();
        // the longhands set by a longhand declaration, or by a side, in their order
        let mut set: Vec<String> = Vec::new();
        let mut shorthand: Option<Vec<Parsed>> = None;
        for &declaration in declarations {
            if is_computed_later(arena, declaration) {
                return None;
            }
            let name = name_of(arena, declaration);
            let tokens = arena.tokens(declaration);
            if name == model.shorthand {
                let significant = context.significant(&tokens);
                // a single keyword of the shorthand is kept as it is written: `animation: none`. the values of a
                // longhand that follows it are matched with the longhands
                if declarations.len() == 1 && significant.len() == 1 {
                    let keyword = context.keyword(Some(significant[0]));
                    let keyword = keyword.as_deref().unwrap_or("");
                    if model.keywords.contains(&keyword)
                        // a well known value with a shorter equivalent value: `flex: initial` is `flex: 0 auto`, a
                        // value that sets the initial values: `background: none` is `background: 0 0`
                        && model.mapping.is_none_or(|mapping| mapping.get(keyword).is_none())
                        && !model.defaults.contains(&keyword)
                    {
                        return None;
                    }
                }
                let items: Vec<Vec<u32>> = if model.coordinator.is_none() { vec![tokens] } else { context.items(&tokens) };
                let mut parsed: Vec<Parsed> = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let value = model.parse(context, item, i == items.len() - 1)?;
                    // the values of the shorthand are remapped by the longhand that matched them
                    if self.minify {
                        for (longhand, tokens) in value.values.iter() {
                            remap_units(arena, tokens.iter().copied(), self.remap_units_of(longhand));
                        }
                    }
                    parsed.push(value);
                }
                for &longhand in &model.longhands {
                    // the value of an omitted value is not known (no `default`): the longhands that follow the
                    // shorthand are not merged into it, `flex: 1; flex-grow: 2`
                    if model.initial(longhand).is_empty() && parsed.iter().any(|value| !value.values.has(longhand)) && declarations.len() > 1 {
                        return None;
                    }
                    let value_of = |value: &Parsed| value.values.get(longhand).cloned().unwrap_or_else(|| context.template(model.initial(longhand)));
                    let values = if model.last.contains(&longhand) {
                        vec![value_of(parsed.last().unwrap())]
                    } else {
                        parsed.iter().map(value_of).collect()
                    };
                    state.set(SharedStr::from_static(longhand), values);
                }
                shorthand = Some(parsed);
                continue;
            }
            if let Some(longhands) = model.side_longhands(&name) {
                let values = model.parse_side(context, &name, &tokens)?;
                for &longhand in longhands {
                    state.set(SharedStr::from_static(longhand), vec![values.get(longhand).cloned().unwrap_or_default()]);
                    set.push(longhand.to_string());
                }
                continue;
            }
            // a set whose longhands are set by the sides: the set overrides the values of its longhands,
            // `border-block-start: 1px solid; border-block-width: 2px` sets `border-block-start-width: 2px`
            if let Some(members) = self.members(context, &name, &tokens, &state) {
                for (member, value) in members.iter() {
                    state.set(SharedStr::from_static(member), vec![value.clone()]);
                    set.push(member.to_string());
                }
                continue;
            }
            let items: Vec<Vec<u32>> =
                if model.coordinator.is_none() || model.last.contains(&name.as_str()) { vec![tokens] } else { context.items(&tokens) };
            state.set(name.clone(), items.iter().map(|item| context.significant(item)).collect());
            set.push(name);
        }
        // the longhands of the sets are combined into the values of the sets to be merged into the shorthand. the
        // declarations that are not merged are written with the values of the longhands
        let mut combined: State = state.clone();
        let mut longhands: Vec<String> = set.clone();
        self.combine(context, &mut combined, &mut longhands);
        let alone = declarations.len() == 1 && shorthand.is_some();
        let merged =
            if self.implies(context, &combined, &longhands) { self.merge(context, &combined, shorthand.as_deref(), alone) } else { None };
        if let Some(merged) = merged {
            return Some(vec![merged]);
        }
        // the shorthand is not merged: the shorthand is written as it is
        if shorthand.is_some() {
            return None;
        }
        Some(self.split(context, declarations, &state))
    }

    /// the values of the longhands of a set (`border-block-width`) whose longhands are set by a side
    /// (`border-block-start-width`): the values of the sides, `2px` is `2px 2px`, `1px 2px 3px` is `1px 2px 3px 2px`.
    /// `state`: the items of the values of the longhands. None when the declaration is not a set, or its longhands are
    /// not set
    fn members(&self, context: &ModelContext, name: &str, tokens: &[u32], state: &State) -> Option<Item> {
        let definition = set_definition(name)?;
        let properties = non_null(definition.get("properties"))?;
        let members = str_list(properties);
        if definition.get("shorthand").and_then(|s| s.as_str()) != Some(name)
            || non_null(definition.get("separator")).is_some()
            || !members.iter().any(|member| state.has(member))
        {
            return None;
        }
        let values = context.significant(tokens);
        if values.is_empty() || values.len() > members.len() {
            return None;
        }
        let mut result = Item::default();
        for (index, member) in members.iter().enumerate() {
            // the opposite side repeats the side: top and bottom, right and left
            let mut position = index;
            while position >= values.len() {
                position -= if position >= 2 { 2 } else { 1 };
            }
            result.set(member, vec![values[position]]);
        }
        Some(result)
    }

    /// the longhands of a set are combined into the value of the set: `border: 1px solid red; border-top-color: blue`
    /// sets `border-color: blue red red red`, `border-top-color: red; border-right-color: red; ...` sets `border-color:
    /// red`. the values are not combined when the set does not reduce them into the value of the set. `state`: the items
    /// of the values of the longhands, `set`: the longhands set by a longhand declaration, in their order
    fn combine(&self, context: &ModelContext, state: &mut State, set: &mut Vec<String>) {
        let arena = context.arena;
        for &longhand in &self.model.longhands {
            let Some(definition) = set_definition(longhand) else {
                continue;
            };
            let Some(properties) = non_null(definition.get("properties")) else {
                continue;
            };
            let all = str_list(properties);
            let members: Vec<&'static str> = all.iter().copied().filter(|name| state.has(name)).collect();
            if members.is_empty() || (!state.has(longhand) && members.len() < all.len()) {
                continue;
            }
            let mut property = PropertySet::new(definition);
            property.minify = self.minify;
            for name in std::iter::once(longhand).chain(members.iter().copied()) {
                let Some(items) = state.get(name) else {
                    continue;
                };
                if items.len() != 1 {
                    return;
                }
                let declaration = self.declaration(arena, name, &context.join(&[items[0].clone()]));
                property.add(arena, declaration);
            }
            let result = property.iterate(arena);
            if result.len() != 1 || name_of(arena, result[0]) != longhand {
                continue;
            }
            state.set(SharedStr::from_static(longhand), vec![context.significant(&arena.tokens(result[0]))]);
            for name in &members {
                state.delete(name);
            }
            if !set.iter().any(|s| s == longhand) {
                set.push(longhand.to_string());
            }
        }
    }

    /// true if the values of the longhand declarations contain the keywords they require to be merged into the
    /// shorthand (`requires`): `-webkit-mask-box-image-slice: 30` is not merged into `-webkit-mask-box-image: 30`,
    /// which is `30 fill`, `font-synthesis-position: auto` is not merged into `font-synthesis: position`, which is
    /// ignored by the browsers that do not implement `font-synthesis-position`. `state`: the items of the values of the
    /// longhands, `set`: the longhands set by a longhand declaration
    fn implies(&self, context: &ModelContext, state: &State, set: &[String]) -> bool {
        for longhand in set {
            let Some((_, keywords)) = self.model.requires.iter().find(|(name, _)| name == longhand) else {
                continue;
            };
            let items = state.get(longhand).map_or(&[][..], |items| items.as_slice());
            if !items.iter().all(|item| {
                keywords.iter().all(|keyword| item.iter().any(|&token| context.keyword(Some(token)).as_deref() == Some(*keyword)))
            }) {
                return false;
            }
        }
        true
    }

    /// the shorthand that sets the values of the longhands. `state`: the items of the values of the longhands,
    /// `shorthand`: the values of the shorthand, None when the declarations are longhands. `alone`: the shorthand is the
    /// only declaration, it is minified in the order it is written
    fn merge(&self, context: &ModelContext, state: &State, shorthand: Option<&[Parsed]>, alone: bool) -> Option<u32> {
        let model: &ShorthandModel = &self.model;
        // a value of a property that is not a longhand of the shorthand: the longhands of a set that are not combined
        if state.keys().any(|name| !model.longhands.contains(&name)) {
            return None;
        }
        if shorthand.is_none() {
            // a declaration that precedes the longhands sets a property that the shorthand resets without setting it
            // (`font-kerning: none; font-size: 12px; font-family: serif`), see PropertyMap::close()
            if self.is_closed() {
                return None;
            }
            // the default values are applied when the shorthand is expanded, never when there are only longhands:
            // every longhand is set. `font-size: 12px; font-family: serif` is kept
            if model.longhands.iter().any(|longhand| !state.has(longhand)) {
                return None;
            }
        }
        // the number of items
        let count = match model.coordinator {
            None => 1,
            Some(coordinator) => state.get(coordinator).map_or(1, |v| v.len()),
        };
        let mut items: Vec<Item> = vec![Item::default(); count];
        for &longhand in &model.longhands {
            let initial;
            let values: &Vec<Vec<u32>> = match state.get(longhand) {
                Some(values) => values,
                None => {
                    initial = vec![context.template(model.initial(longhand))];
                    &initial
                }
            };
            if model.last.contains(&longhand) {
                items[count - 1].set(longhand, values[0].clone());
                continue;
            }
            // a list with another number of items is not merged: the extra items would be dropped
            if values.len() != 1 && values.len() != count {
                return None;
            }
            for (i, item) in items.iter_mut().enumerate() {
                item.set(longhand, values[i % values.len()].clone());
            }
        }
        let mut parts: Vec<Vec<u32>> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let order = match shorthand {
                Some(shorthand) if alone => Some(shorthand[i].order.as_slice()),
                _ => None,
            };
            let tokens = model.serialize(context, item, order, i == count - 1)?;
            if i > 0 {
                parts.push(vec![context.comma()]);
            }
            parts.push(if tokens.is_empty() { context.template(model.empty) } else { tokens });
        }
        Some(self.declaration(context.arena, model.shorthand, &context.join(&parts)))
    }

    /// the declarations of the longhands that are not merged into the shorthand: the sides whose longhands are set, the
    /// minified longhands
    fn split(&self, context: &ModelContext, declarations: &[u32], state: &State) -> Vec<u32> {
        let arena = context.arena;
        let model: &ShorthandModel = &self.model;
        let mut result: Vec<u32> = Vec::new();
        let mut done: Vec<&'static str> = Vec::new();
        // the longhands written by the sides
        let mut consumed: Vec<&'static str> = Vec::new();
        for &declaration in declarations {
            let name = name_of(arena, declaration);
            let side = model.sides.iter().find(|(side, longhands)| *side == name || longhands.iter().any(|l| *l == name));
            if let Some((side, longhands)) = side {
                let side: &'static str = side;
                if done.contains(&side) {
                    continue;
                }
                // the longhands of the side are set: the side
                if longhands.iter().all(|longhand| state.has(longhand)) {
                    let mut item = Item::default();
                    for &longhand in longhands {
                        item.set(longhand, state.get(longhand).unwrap()[0].clone());
                    }
                    if let Some(tokens) = model.serialize_side(context, side, &item) {
                        done.push(side);
                        consumed.extend(longhands.iter().copied());
                        result.push(self.declaration(arena, side, &tokens));
                        continue;
                    }
                }
            }
            // a set whose longhands are written by the sides
            let members: Option<Vec<&'static str>> = set_definition(&name)
                .filter(|d| d.get("shorthand").and_then(|s| s.as_str()) == Some(name.as_str()))
                .and_then(|d| non_null(d.get("properties")))
                .map(str_list);
            if members.is_some_and(|members| !state.has(&name) && members.iter().all(|member| consumed.contains(member))) {
                continue;
            }
            let items: &[Vec<u32>] = state.get(&name).map_or(&[], |v| v.as_slice());
            if items.is_empty() {
                result.push(declaration);
                continue;
            }
            let mut parts: Vec<Vec<u32>> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    parts.push(vec![context.comma()]);
                }
                parts.push(model.minify(context, &name, item).unwrap_or_else(|| item.clone()));
            }
            result.push(self.declaration(arena, &name, &context.join(&parts)));
        }
        result
    }

    /// a declaration. the tokens are cloned: they are the tokens of the declarations, which are kept when they are not
    /// longer, or shared templates
    fn declaration(&self, arena: &AstArena, name: &str, tokens: &[u32]) -> u32 {
        let tokens: Vec<u32> = tokens.iter().map(|&t| arena.clone_node_deep(t, true, None)).collect();
        arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(name), Some(&tokens), 0, None)
    }
}

/// the types of the configuration that a math function has, by type of its result
fn calc_type(typ: &str) -> Option<&'static str> {
    Some(match typ {
        "Length" => "length",
        "Perc" => "percentage",
        "Angle" => "angle",
        "Time" => "time",
        "Frequency" => "frequency",
        "Resolution" => "resolution",
        "Number" => "number",
        "Flex" => "flex",
        _ => return None,
    })
}

/// `EnumToken[config.typ]`
fn token_type(config: &Value) -> u8 {
    config.get("typ").and_then(|t| t.as_str()).and_then(EnumToken::value).unwrap_or(0)
}

/// the first initial value of a configuration (`default?.[0] ?? ""`)
fn first_default(config: &'static Value) -> &'static str {
    config.get("default").and_then(|d| d.get(0)).and_then(|d| d.as_str()).unwrap_or("")
}

/// the configuration of a longhand, read once from the json configuration: the grammar reads it for each token
#[derive(Default)]
struct Longhand {
    keywords: Vec<&'static str>,
    types: Vec<&'static str>,
    modifiers: Option<Vec<&'static str>>,
    exclusive: Option<Vec<&'static str>>,
    /// the token types of `keepZeroUnit`
    keep_zero_unit: Option<Vec<u8>>,
    prefix: Option<&'static Value>,
    previous: Option<&'static str>,
    flag: Option<&'static str>,
    before: Option<&'static str>,
    after: Option<&'static str>,
    implied: Option<&'static str>,
    implied_value: Option<&'static str>,
    /// `interleave.with`
    interleave_with: Option<&'static str>,
    /// `interleave.exclude`
    interleave_exclude: Vec<&'static str>,
    /// `interleave !== undefined`
    interleave: bool,
    multiple: bool,
    reset: bool,
    is_final: bool,
    required: bool,
    keep_default: bool,
    /// `separator != null`
    separator: bool,
    /// `box != null && box !== false`
    is_box: bool,
}

impl Longhand {
    fn new(property: &'static Value) -> Self {
        let string = |key: &str| non_null(property.get(key)).and_then(|v| v.as_str());
        let boolean = |key: &str| property.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        let interleave = non_null(property.get("interleave"));
        Self {
            keywords: str_list(&property["keywords"]),
            types: str_list(&property["types"]),
            modifiers: non_null(property.get("modifiers")).map(str_list),
            exclusive: non_null(property.get("exclusive")).map(str_list),
            keep_zero_unit: non_null(property.get("keepZeroUnit"))
                .map(|types| str_list(types).into_iter().map(|typ| EnumToken::value(typ).unwrap_or(0)).collect()),
            prefix: non_null(property.get("prefix")),
            previous: string("previous"),
            flag: string("flag"),
            before: string("before"),
            after: string("after"),
            implied: string("implied"),
            implied_value: string("impliedValue"),
            interleave_with: interleave.and_then(|i| i.get("with")).and_then(|w| w.as_str()),
            interleave_exclude: interleave.map(|i| str_list(&i["exclude"])).unwrap_or_default(),
            interleave: interleave.is_some(),
            multiple: boolean("multiple"),
            reset: boolean("reset"),
            is_final: boolean("final"),
            required: boolean("required"),
            keep_default: boolean("keepDefault"),
            separator: non_null(property.get("separator")).is_some(),
            is_box: is_box(property),
        }
    }
}

/// the configuration of a name that is not a longhand of the grammar
static NO_LONGHAND: std::sync::LazyLock<Longhand> = std::sync::LazyLock::new(Longhand::default);

/// the grammar of a shorthand, from its configuration in properties.json (see scripts/shorthand):
///
/// - `pattern`: the longhands, in the order the values are matched
/// - the order of `properties`: the order of the values when the longhands are merged
/// - `separator`: a comma separates the items of a list, `coordinator` (the first longhand of the pattern by default)
///   sets the number of items
/// - `keywords`: a value that is a single keyword of the shorthand is kept as it is written
/// - `default`: the value of an item whose values are the initial values, the shortest first
/// - `set`: the longhands set by another longhand when they are omitted (`background-origin` sets `background-clip`)
/// - `spans`: the start and the end lines of a grid placement, see `Grammar::spans`
/// - the properties: `types` and `keywords` match the values, `default` are the initial values (the shortest first),
///   `mapping` folds the values (`repeat no-repeat` is `repeat-x`), `prefix` and `previous` (the value follows `/`),
///   `multiple` (several values), `separator` (a comma separated list of values), `required` and `keepDefault` (the
///   value is written when it is the initial value), `implied` (the value of an omitted value is the value of another
///   longhand when it is a custom identifier), `impliedValue` (the value of an omitted value is the modifier of the
///   `implied` longhand followed by this value), `modifiers` (the keywords that precede a value and are a part of it),
///   `requires` (the keywords a value of a longhand declaration contains to be merged, see [`PropertyMap`]), `reset`
///   (the longhand is reset by the shorthand, its values are not values of the shorthand), `exclusive` (the keywords
///   that are the whole value), `flag` (a keyword that sets the first keyword of the longhand), `before` and `after`
///   (the order of the values), `final` (a value of the last item), `box` (the values of the sides)
pub struct Grammar {
    /// the configuration of the shorthand
    pub config: &'static Value,
    /// the configuration of the longhands of the pattern, in the order of the pattern
    longhands: Vec<Longhand>,
    /// the longhands, in the order of their values
    pub pattern: Vec<&'static str>,
    /// the order of the values when the longhands are merged
    pub order: Vec<&'static str>,
    /// the value is a comma separated list
    pub list: bool,
    /// the properties that match the values by type only (`{ ...property, keywords: [] }`): boxed, their address is
    /// the key of the cache of `match_type()`
    typed: HashMap<&'static str, Box<Value>>,
    /// the minified initial values, by longhand
    defaults: RefCell<HashMap<&'static str, Rc<[String]>>>,
    /// the longhands that match a keyword, in the order of the pattern: the keywords of the longhands, the keyword of a
    /// `flag`, see [`Grammar::matches`]
    keywords: HashMap<&'static str, Vec<&'static str>>,
    /// the longhands whose value follows a prefix, by token type of the prefix, in the order of the pattern
    prefixes: HashMap<u8, Vec<&'static str>>,
    /// the longhands that match a value by its type, in the order of the pattern: the longhands without a prefix and
    /// without a flag. the type of a value depends on the value (a zero is a length), it is not indexed
    typed_longhands: Vec<&'static str>,
}

impl Grammar {
    /// the grammar of a shorthand
    pub fn new(config: &'static Value) -> Self {
        let pattern: Vec<&'static str> = config["pattern"].as_str().unwrap_or("").split(' ').collect();
        let order = pattern.clone();
        let list = non_null(config.get("separator")).and_then(|s| s.get("typ")).and_then(|t| t.as_str()) == Some("Comma");
        let typed = pattern
            .iter()
            .map(|&name| {
                let mut value = config["properties"][name].clone();
                if let Value::Object(object) = &mut value {
                    object.insert("keywords".into(), Value::Array(Vec::new()));
                }
                (name, Box::new(value))
            })
            .collect();
        let longhands: Vec<Longhand> = pattern.iter().map(|&name| Longhand::new(&config["properties"][name])).collect();
        let mut keywords: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
        let mut prefixes: HashMap<u8, Vec<&'static str>> = HashMap::new();
        let mut typed_longhands: Vec<&'static str> = Vec::new();
        for (index, &name) in pattern.iter().enumerate() {
            let property = &longhands[index];
            if let Some(prefix) = property.prefix {
                prefixes.entry(token_type(prefix)).or_default().push(name);
                continue;
            }
            let list: Vec<&'static str> = match property.flag {
                None => property.keywords.clone(),
                Some(flag) => vec![flag],
            };
            let mut seen: Vec<&'static str> = Vec::new();
            for keyword in list {
                if seen.contains(&keyword) {
                    continue;
                }
                seen.push(keyword);
                keywords.entry(keyword).or_default().push(name);
            }
            if property.flag.is_none() {
                typed_longhands.push(name);
            }
        }
        Self { config, longhands, pattern, order, list, typed, defaults: RefCell::new(HashMap::new()), keywords, prefixes, typed_longhands }
    }

    /// the configuration of a longhand, read once
    fn longhand(&self, name: &str) -> &Longhand {
        match self.pattern.iter().position(|p| *p == name) {
            Some(index) => &self.longhands[index],
            None => &NO_LONGHAND,
        }
    }

    /// the longhands without a prefix that match a keyword, in the order of the pattern, see [`Grammar::matches`]
    fn matching(&self, context: &ModelContext, token: u32) -> &[&'static str] {
        match context.keyword(Some(token)) {
            None => &[],
            Some(keyword) => self.keywords.get(keyword.as_str()).map_or(&[], |v| v.as_slice()),
        }
    }

    /// the configuration of a longhand
    pub fn property(&self, name: &str) -> &'static Value {
        &self.config["properties"][name]
    }

    /// the first initial value of a longhand
    pub fn default_of(&self, name: &str) -> &'static str {
        first_default(self.property(name))
    }

    /// the value of an item whose values are the initial values
    pub fn empty(&self) -> &'static str {
        first_default(self.config)
    }

    fn prefix(&self, name: &str) -> Option<&'static Value> {
        self.longhand(name).prefix
    }

    /// the longhand that precedes a value that follows a prefix: `previous`, or the longhand that precedes it in the
    /// pattern (`grid-area: 1 / 2`)
    fn previous(&self, name: &str) -> Option<&'static str> {
        self.prefix(name)?;
        if let Some(previous) = self.longhand(name).previous {
            return Some(previous);
        }
        let index = self.pattern.iter().position(|p| *p == name)?;
        index.checked_sub(1).map(|i| self.pattern[i])
    }

    /// the minified value of a longhand, lowercase: the zero of the token types of `keepZeroUnit` keeps its unit
    /// (`flex-basis: 0%` is not `0`). the tokens of the templates have no declaration that tells their property
    fn text(&self, context: &ModelContext, name: &str, tokens: &[u32]) -> String {
        let Some(keep) = &self.longhand(name).keep_zero_unit else {
            return context.render_all(tokens);
        };
        let mut result = String::new();
        for (i, &token) in tokens.iter().enumerate() {
            let kept = context.arena.numeric_value.get(token) == 0.0 && keep.contains(&context.arena.data_types.get(token));
            if i > 0 {
                result.push(' ');
            }
            if kept {
                let rendered = KEEP_UNIT.with(|options| render_value(context.arena, token, options));
                result.push_str(&lowercase(&rendered));
            } else {
                result.push_str(&context.render(token));
            }
        }
        result
    }

    /// true if a token is a keyword of a longhand
    fn keyword(&self, context: &ModelContext, name: &str, token: u32) -> bool {
        context.keyword(Some(token)).is_some_and(|keyword| self.longhand(name).keywords.contains(&keyword.as_str()))
    }

    /// true if a token has a type of a longhand. the type of a math function is the type of its result:
    /// `clamp(12px, 1vw, 20px)` is a length, it is not a value of `font-weight`
    fn type_(&self, context: &ModelContext, name: &str, token: u32) -> bool {
        if context.arena.data_types.get(token) == EnumToken::MathFunctionTokenType {
            let types = &self.longhand(name).types;
            return types.iter().any(|typ| {
                calc_type(typ).is_some_and(|calc| {
                    matches_calc_type(context.arena, CalcTokens::Token(token), calc)
                        || (types.contains(&"Perc") && matches_calc_type(context.arena, CalcTokens::Token(token), &format!("{}-percentage", calc)))
                })
            });
        }
        match self.typed.get(name) {
            Some(typed) => match_type(context.arena, token, typed),
            None => false,
        }
    }

    fn accepts(&self, context: &ModelContext, name: &str, token: u32) -> bool {
        self.keyword(context, name, token) || self.type_(context, name, token)
    }

    /// true if a token is a modifier of a longhand: a keyword that precedes a value and is a part of it (`entry` in
    /// `animation-range: entry 10%`)
    fn modifier(&self, context: &ModelContext, name: &str, token: u32) -> bool {
        match &self.longhand(name).modifiers {
            None => false,
            Some(modifiers) => modifiers.contains(&context.keyword(Some(token)).unwrap_or_default().as_str()),
        }
    }

    /// true if a token is the value that follows the modifiers of a value: `10%` in `animation-range: entry 10%`. the
    /// value is a value of the types of the longhand
    fn follows(&self, context: &ModelContext, name: &str, tokens: &[u32], token: u32) -> bool {
        !tokens.is_empty()
            && tokens.iter().all(|&value| self.modifier(context, name, value))
            && !self.keyword(context, name, token)
            && self.type_(context, name, token)
    }

    /// true if a token of the shorthand is a keyword of a longhand: the keyword of a `flag` (`weight` in
    /// `font-synthesis: weight`), or a keyword of the longhand
    fn matches(&self, context: &ModelContext, name: &str, token: u32) -> bool {
        match self.longhand(name).flag {
            None => self.keyword(context, name, token),
            Some(flag) => context.keyword(Some(token)).as_deref() == Some(flag),
        }
    }

    /// true if a longhand may match a value once the values of an item are matched: the values of a `reset` longhand
    /// are not values of the shorthand, a value precedes the value of `before` and follows the value of `after`
    fn available(&self, name: &str, values: &Item) -> bool {
        let property = self.longhand(name);
        !property.reset && property.before.is_none_or(|before| !values.has(before)) && property.after.is_none_or(|after| values.has(after))
    }

    /// true if a value contains a keyword that is the whole value of the shorthand (`none` in `font-variant: none`)
    fn exclusive(&self, context: &ModelContext, name: &str, tokens: &[u32]) -> bool {
        match &self.longhand(name).exclusive {
            None => false,
            Some(exclusive) => {
                tokens.iter().any(|&token| exclusive.contains(&context.keyword(Some(token)).unwrap_or_default().as_str()))
            }
        }
    }

    /// the first keyword of a longhand (`(property.keywords as string[])[0]`)
    fn first_keyword(&self, name: &str) -> &'static str {
        self.longhand(name).keywords.first().copied().unwrap_or("undefined")
    }

    /// true if a token is the prefix of a longhand
    fn is_prefix(&self, context: &ModelContext, name: &str, token: Option<u32>) -> bool {
        let (Some(prefix), Some(token)) = (self.prefix(name), token) else {
            return false;
        };
        context.arena.data_types.get(token) == token_type(prefix)
            && non_null(prefix.get("val")).is_none_or(|val| val.as_str().is_some_and(|val| context.render(token) == val))
    }

    /// the folded value: the `mapping` of the whole value, then of each value. the values of the sides of a `box` that
    /// repeat the other sides are omitted
    pub fn minify(&self, context: &ModelContext, name: &str, tokens: Vec<u32>) -> Vec<u32> {
        let property = self.property(name);
        let mut result = tokens;
        if let Some(mapping) = non_null(property.get("mapping")).and_then(|m| m.as_object()) {
            let whole = |tokens: &[u32]| -> Option<Vec<u32>> {
                mapping.get(&context.render_all(tokens)).and_then(|v| v.as_str()).map(|v| context.template(v))
            };
            match whole(&result) {
                Some(mapped) => result = mapped,
                // the values are mapped one by one when there are not more values than `constraints.mapping.max`
                None => {
                    let max = property.get("constraints").and_then(|c| c.get("mapping")).and_then(|m| m.get("max")).and_then(|m| m.as_f64());
                    if max.is_none_or(|max| result.len() as f64 <= max) {
                        result = result
                            .iter()
                            .map(|&token| {
                                match mapping.get(&context.render(token)).and_then(|v| v.as_str()).map(|v| context.template(v)) {
                                    Some(mapped) if mapped.len() == 1 => mapped[0],
                                    _ => token,
                                }
                            })
                            .collect();
                        if let Some(mapped) = whole(&result) {
                            result = mapped;
                        }
                    }
                }
            }
        }
        if is_box(property) {
            self.box_(context, name, result)
        } else {
            result
        }
    }

    /// the values of the sides that repeat the other sides are omitted: `30 30 30 30` is `30`, `1 2 1 2` is `1 2`. the
    /// keywords listed by `box` are not sides (`fill`)
    fn box_(&self, context: &ModelContext, name: &str, tokens: Vec<u32>) -> Vec<u32> {
        let flags = str_list(&self.property(name)["box"]);
        let flag = |token: u32| flags.contains(&context.keyword(Some(token)).unwrap_or_default().as_str());
        let mut sides: Vec<u32> = tokens.iter().copied().filter(|&t| !flag(t)).collect();
        let keywords: Vec<u32> = tokens.iter().copied().filter(|&t| flag(t)).collect();
        let same = |sides: &[u32], a: usize, b: usize| context.render(sides[a]) == context.render(sides[b]);
        if sides.len() == 4 && same(&sides, 3, 1) {
            sides.pop();
        }
        if sides.len() == 3 && same(&sides, 2, 0) {
            sides.pop();
        }
        if sides.len() == 2 && same(&sides, 1, 0) {
            sides.pop();
        }
        sides.extend(keywords);
        sides
    }

    /// true if a value is an initial value
    fn is_default(&self, context: &ModelContext, name: &str, tokens: &[u32]) -> bool {
        let cached = self.defaults.borrow().get(name).cloned();
        let defaults = match cached {
            Some(defaults) => defaults,
            None => {
                let defaults: Rc<[String]> = str_list(&self.property(name)["default"])
                    .iter()
                    .map(|value| self.text(context, name, &self.minify(context, name, context.template(value))))
                    .collect();
                if let Some(key) = self.pattern.iter().copied().find(|p| *p == name) {
                    self.defaults.borrow_mut().insert(key, defaults.clone());
                }
                defaults
            }
        };
        let value = self.text(context, name, &self.minify(context, name, tokens.to_vec()));
        defaults.contains(&value)
    }

    /// the values of a longhand written after the values of another longhand, one after each value (`interleave`):
    /// `'a' 'b'` and `10px [x] 20px` are `'a' 10px [x] 'b' 20px`. the line names are written where they are, the values
    /// without a value follow. `items`: the values of the other longhand, `name`: the longhand, `values`: the values of
    /// the longhands. None when a value is not a value of an item: there are more values than items, or an excluded
    /// function
    fn interleave(&self, context: &ModelContext, items: &[u32], name: &str, values: &Item) -> Option<Vec<u32>> {
        let exclude = &self.longhand(name).interleave_exclude;
        let mut result: Vec<u32> = Vec::new();
        let mut index = 0;
        for &token in values.get(name).map_or(&[][..], |v| v.as_slice()) {
            if context.arena.data_types.get(token) == EnumToken::LineNamesTokenType {
                result.push(token);
                continue;
            }
            if index >= items.len() || exclude.iter().any(|function| context.render(token).starts_with(&format!("{}(", function))) {
                return None;
            }
            result.push(items[index]);
            result.push(token);
            index += 1;
        }
        result.extend_from_slice(&items[index.min(items.len())..]);
        let mut tight = context.tight.borrow_mut();
        for &token in &result {
            tight.insert(token);
        }
        Some(result)
    }

    /// true if the values of a longhand are interleaved with the values of another longhand, see
    /// [`Grammar::interleave`]
    fn interleaves(&self, name: &str) -> bool {
        self.longhand(name).interleave || self.pattern.iter().any(|other| self.longhand(other).interleave_with == Some(name))
    }

    /// the value of an omitted value: the value of the `implied` longhand when it is a custom identifier, or the
    /// modifier of the `implied` longhand followed by `impliedValue` (`animation-range: entry` is `animation-range:
    /// entry entry 100%`), the initial value otherwise
    fn omitted(&self, context: &ModelContext, name: &str, values: &Item) -> Vec<u32> {
        let implied = self.longhand(name).implied;
        let source = implied.and_then(|implied| values.get(implied));
        if let Some(implied_value) = self.longhand(name).implied_value {
            if let (Some(implied), Some(source)) = (implied, source) {
                if !source.is_empty() && self.modifier(context, implied, source[0]) {
                    let mut result = vec![source[0]];
                    result.extend(context.template(implied_value));
                    return result;
                }
            }
        } else if let (Some(implied), Some(source)) = (implied, source) {
            if source.len() == 1 && context.keyword(Some(source[0])).is_some() && !self.keyword(context, implied, source[0]) {
                return source.clone();
            }
        }
        context.template(self.default_of(name))
    }

    /// true if a value is the value of the omitted value
    fn is_omitted(&self, context: &ModelContext, name: &str, tokens: &[u32], values: &Item) -> bool {
        if self.longhand(name).implied.is_some() {
            return self.text(context, name, &self.minify(context, name, tokens.to_vec()))
                == self.text(context, name, &self.minify(context, name, self.omitted(context, name, values)));
        }
        self.is_default(context, name, tokens)
    }

    /// the lines of a grid placement, for each pair of start and end lines of `spans` (CSS Grid, grid placement
    /// conflict handling): an end line `span 1` is `auto`, whatever the start line is (`2 / span 1` is `2`, `span 2 /
    /// span 1` is `span 2`, the end span is ignored). the other spans are kept: another declaration may set the other
    /// line, `grid-column: span 6 / span 6` is combined with `grid-column-start: 2`
    fn spans(&self, context: &ModelContext, item: &Item) -> Item {
        let mut result = item.clone();
        for pair in self.config.get("spans").and_then(|s| s.as_array()).into_iter().flatten() {
            let Some(end) = pair.get(1).and_then(|e| e.as_str()) else {
                continue;
            };
            let replace = result.get(end).is_some_and(|tokens| {
                tokens.len() == 2
                    && tokens.iter().any(|&t| context.keyword(Some(t)).as_deref() == Some("span"))
                    && tokens.iter().any(|&t| context.render(t) == "1")
            });
            if replace {
                result.set(end, context.template("auto"));
            }
        }
        result
    }

    /// the default values of the shorthand (`default`)
    fn shorthand_defaults(&self) -> Vec<&'static str> {
        str_list(&self.config["default"])
    }

    /// the mapping of the shorthand (`mapping`)
    fn mapping(&self) -> Option<&'static serde_json::Map<String, Value>> {
        non_null(self.config.get("mapping")).and_then(|m| m.as_object())
    }

    /// the values of the longhands set by a value of the shorthand, or by an item of a list: a value follows a prefix
    /// (`/`), or is matched with the first longhand of the pattern that is not set and accepts it as a keyword, or by
    /// its type. a longhand of several values accepts the values that follow it. the value of an item whose values are
    /// the initial values (`default`) sets the initial values. None if a value is not matched
    pub fn parse(&self, context: &ModelContext, tokens: &[u32]) -> Option<Parsed> {
        let significant = context.significant(tokens);
        let mut parsed = self.match_(context, &significant);
        // a well known value of the shorthand (`mapping`) that is not a value of the longhands: the values of its
        // equivalent value (`flex: initial` is `flex: 0 auto`), or the values it folds (`flex: none` is `flex: 0 0 auto`)
        if parsed.is_none() {
            if let Some(mapping) = self.mapping() {
                let key = context.render_all(&significant);
                let equivalent: Option<&str> = mapping
                    .get(&key)
                    .and_then(|v| v.as_str())
                    .or_else(|| mapping.iter().find(|(_, value)| value.as_str() == Some(key.as_str())).map(|(k, _)| k.as_str()));
                if let Some(equivalent) = equivalent.filter(|e| *e != key) {
                    parsed = self.match_(context, &context.template(equivalent));
                }
            }
        }
        // the value of an item whose values are the initial values, when it is not a value of a longhand:
        // `font-synthesis: none`
        if parsed.is_none() && self.shorthand_defaults().contains(&context.render_all(&significant).as_str()) {
            return Some(self.complete(context, Item::default(), Vec::new()));
        }
        parsed
    }

    /// the values of the longhands matched by the values of an item, see [`Grammar::parse`]. `significant`: the tokens
    /// without the whitespace and the comments
    fn match_(&self, context: &ModelContext, significant: &[u32]) -> Option<Parsed> {
        let arena = context.arena;
        let mut values = Item::default();
        let mut order: Vec<&'static str> = Vec::new();
        // the longhands that are omitted between two prefixes: `30 // 1px`
        let mut skipped: Vec<&'static str> = Vec::new();
        let unset = |values: &Item, skipped: &[&'static str], name: &str| !values.has(name) && !skipped.contains(&name);
        // the longhand may match the value
        let free = |values: &Item, skipped: &[&'static str], name: &str| unset(values, skipped, name) && self.available(name, values);
        // the longhand that accepts the values that follow
        let mut open: Option<&'static str> = None;
        for (i, &token) in significant.iter().enumerate() {
            let candidates: &[&'static str] = self.prefixes.get(&arena.data_types.get(token)).map_or(&[], |v| v.as_slice());
            let mut prefixed = candidates.iter().copied().find(|&name| {
                free(&values, &skipped, name)
                    && self.is_prefix(context, name, Some(token))
                    && self.previous(name).is_none_or(|previous| !unset(&values, &skipped, previous))
            });
            // the value that precedes the prefix is the value of `previous` when it is matched by a longhand that
            // precedes it: `none` is the areas of `grid-template: none`, the rows of `grid-template: none / 1fr`
            if prefixed.is_none() && !order.is_empty() {
                let last = *order.last().unwrap();
                let tokens = values.get(last).cloned();
                prefixed = candidates.iter().copied().find(|&name| {
                    let Some(previous) = self.previous(name) else {
                        return false;
                    };
                    previous != last
                        && free(&values, &skipped, name)
                        && free(&values, &skipped, previous)
                        && self.is_prefix(context, name, Some(token))
                        && tokens.as_ref().is_some_and(|tokens| tokens.len() == 1 && self.accepts(context, previous, tokens[0]))
                });
                if let Some(prefixed) = prefixed {
                    let previous = self.previous(prefixed).unwrap();
                    values.delete(last);
                    values.set(previous, tokens.unwrap_or_default());
                    *order.last_mut().unwrap() = previous;
                }
            }
            if let Some(prefixed) = prefixed {
                order.push(prefixed);
                open = None;
                if self.is_prefix(context, prefixed, significant.get(i + 1).copied()) {
                    skipped.push(prefixed);
                } else {
                    values.set(prefixed, Vec::new());
                    open = Some(prefixed);
                }
                continue;
            }
            if arena.data_types.get(token) == EnumToken::CommaTokenType {
                // a list of values: `font-family`
                match open {
                    Some(name)
                        if non_null(self.property(name).get("separator")).and_then(|s| s.get("typ")).and_then(|t| t.as_str()) == Some("Comma") =>
                    {
                        values.get_mut(name).unwrap().push(token);
                        continue;
                    }
                    _ => return None,
                }
            }
            // the value that follows a modifier: `entry 10%`
            if let Some(name) = open {
                if self.follows(context, name, values.get(name).map_or(&[][..], |v| v.as_slice()), token) {
                    values.get_mut(name).unwrap().push(token);
                    continue;
                }
            }
            // a keyword of another longhand is a value of this longhand: `font: italic normal`
            if let Some(name) = open {
                let current = values.get(name).map_or(0, |v| v.len());
                if (current == 0
                    || (self.longhand(name).multiple
                        && !self.matching(context, token).iter().any(|&other| other != name && free(&values, &skipped, other))))
                    && self.accepts(context, name, token)
                {
                    values.get_mut(name).unwrap().push(token);
                    continue;
                }
            }
            open = None;
            let name = self
                .matching(context, token)
                .iter()
                .copied()
                .find(|&name| free(&values, &skipped, name))
                .or_else(|| self.typed_longhands.iter().copied().find(|&name| free(&values, &skipped, name) && self.type_(context, name, token)));
            let Some(name) = name else {
                // a value of a longhand whose values are interleaved: `'a' 10px 'b'`
                let other = self
                    .pattern
                    .iter()
                    .copied()
                    .find(|&other| values.has(other) && self.interleaves(other) && self.accepts(context, other, token))?;
                values.get_mut(other).unwrap().push(token);
                open = Some(other);
                continue;
            };
            let flag = self.longhand(name).flag;
            // the keyword of a flag sets the first keyword of the longhand: `weight` is `auto`
            values.set(name, if flag.is_none() { vec![token] } else { context.template(self.first_keyword(name)) });
            order.push(name);
            if flag.is_some() {
                continue;
            }
            if self.longhand(name).multiple || self.longhand(name).separator || self.modifier(context, name, token) {
                open = Some(name);
            }
        }
        // a keyword that is the whole value is followed by another value: `font-variant: none small-caps`
        if order.iter().any(|name| {
            values.get(name).is_some_and(|v| v.is_empty())
                || (significant.len() > 1 && self.exclusive(context, name, values.get(name).map_or(&[][..], |v| v.as_slice())))
        }) {
            return None;
        }
        Some(self.complete(context, values, order))
    }

    /// the values of the omitted longhands that are set by the values of the item: `implied` and `set`
    fn complete(&self, context: &ModelContext, mut values: Item, order: Vec<&'static str>) -> Parsed {
        for &name in &self.pattern {
            if !values.has(name) && self.longhand(name).implied.is_some() {
                let omitted = self.omitted(context, name, &values);
                values.set(name, omitted);
            }
        }
        for (name, others) in self.set_entries() {
            for other in others {
                if values.has(name) && !values.has(other) {
                    let value = values.get(name).cloned().unwrap();
                    values.set(other, value);
                }
            }
        }
        Parsed { values, order }
    }

    /// the entries of `set`: the longhands set by another longhand when they are omitted
    fn set_entries(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        self.config
            .get("set")
            .and_then(|s| s.as_object())
            .into_iter()
            .flatten()
            .map(|(name, others)| (name.as_str(), str_list(others)))
            .collect()
    }

    /// removeDefaults(): the values of an item without the initial values. the value of a longhand is written when it
    /// is required, when the value that follows a prefix is written (the value of `previous`), when another longhand
    /// would match the value that follows it (the duration of `transition` precedes a delay), when a longhand of `set`
    /// is not its value, or when it is the value of `after` of a value that is written (`offset: none 10px`). the
    /// values of the `reset` longhands are the initial values, a flag is written with its keyword. `order`: the order
    /// of the values as they are written, None for the order of the properties. `last`: the item is the last item of
    /// the list. returns the tokens, an empty list when every value is omitted, None if the values are not a value of
    /// the shorthand
    pub fn serialize(&self, context: &ModelContext, item: &Item, order: Option<&[&'static str]>, last: bool) -> Option<Vec<u32>> {
        let mut values = Item::default();
        // insertion ordered set
        let mut written: Vec<&'static str> = Vec::new();
        let add = |written: &mut Vec<&'static str>, name: &'static str| -> bool {
            if written.contains(&name) {
                false
            } else {
                written.push(name);
                true
            }
        };
        let defaults = self.shorthand_defaults();
        // every value is the initial value: the value is the default value of the shorthand, the values that the
        // syntax requires (`keepDefault`) are not written. a required value is written, a shorthand without a default
        // value is written with its values
        if !defaults.is_empty()
            && !self.pattern.iter().any(|name| self.longhand(name).required)
            && self.pattern.iter().all(|&name| {
                (self.longhand(name).is_final && !last)
                    || item.get(name).is_some_and(|value| self.longhand(name).flag.is_none() && self.is_default(context, name, value))
            })
        {
            return Some(Vec::new());
        }
        let item = self.spans(context, item);
        for &name in &self.pattern {
            let property = self.longhand(name);
            if property.is_final && !last {
                if item.has(name) {
                    return None;
                }
                continue;
            }
            let value = self.minify(context, name, item.get(name).cloned().unwrap_or_default());
            // a value of the longhand that is not a value of the shorthand: `font-width: 80%`, several values of a
            // longhand of a single value (`border-width: 1px 2px`). the initial value of a longhand is omitted, it is
            // not matched: `grid-auto-rows: auto` in `grid: 1fr / 2fr` (`auto` is a track size of the template)
            if !(!property.required
                && !property.keep_default
                && item.has(name)
                && self.is_default(context, name, item.get(name).map(|v| v.as_slice()).unwrap_or(&[]))
                && self.is_omitted(context, name, &value, &item))
                && ((value.len() > 1 && !property.multiple && !property.separator && property.modifiers.is_none() && !property.is_box)
                    || !value.iter().all(|&token| {
                        self.accepts(context, name, token) || (context.arena.data_types.get(token) == EnumToken::CommaTokenType && property.separator)
                    }))
            {
                return None;
            }
            values.set(name, value.clone());
            if property.required || property.keep_default || !self.is_omitted(context, name, &value, &item) {
                // the value of a reset longhand is not a value of the shorthand. a flag is the first keyword of the
                // longhand: `font-synthesis-style: oblique-only` is not a value of `font-synthesis`
                if property.reset || (property.flag.is_some() && context.render_all(&value) != self.first_keyword(name)) {
                    return None;
                }
                add(&mut written, name);
            }
        }
        // the value of `set` is written when it is not the value of the longhand that sets it
        for (name, others) in self.set_entries() {
            for other in others {
                if written.contains(&name) || written.contains(&other) {
                    add(&mut written, name);
                    let a = values.get(name).map(|v| context.render_all(v)).unwrap_or_default();
                    let b = values.get(other).map(|v| context.render_all(v)).unwrap_or_default();
                    if a == b {
                        written.retain(|w| *w != other);
                    } else {
                        add(&mut written, other);
                    }
                }
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            let mut i = 0;
            // the longhands added while the set is iterated are visited
            while i < written.len() {
                let name = written[i];
                i += 1;
                let after = self.longhand(name).after;
                // a longhand that is not matched once the value of `before` is matched does not match the value
                let preceded = |written: &[&'static str], other: &str| {
                    self.longhand(other).before.is_some_and(|before| written.contains(&before) || Some(before) == after)
                };
                let mut others: Vec<&'static str> = if self.longhand(name).flag.is_some() {
                    // the keyword of a flag is matched with its longhand
                    Vec::new()
                } else {
                    match self.previous(name) {
                        // the longhands that precede it in the pattern and would match its value: they have its keyword
                        // (`animation-range: normal exit`), or its type
                        None => {
                            let index = self.pattern.iter().position(|p| *p == name).unwrap_or(0);
                            let first = values.get(name).and_then(|v| v.first().copied());
                            self.pattern[..index]
                                .iter()
                                .copied()
                                .filter(|&other| {
                                    self.prefix(other).is_none()
                                        && values.has(other)
                                        && first.is_some_and(|first| {
                                            !preceded(&written, other)
                                                && (self.matches(context, other, first)
                                                    || (!self.matches(context, name, first)
                                                        && self.longhand(other).flag.is_none()
                                                        && self.type_(context, other, first)))
                                        })
                                })
                                .collect()
                        }
                        Some(previous) => vec![previous],
                    }
                };
                // the value follows the value of `after`: `offset: none 10px`
                if let Some(after) = after {
                    others.push(after);
                }
                for other in others {
                    if add(&mut written, other) {
                        changed = true;
                    }
                }
            }
        }
        // a keyword that is the whole value is written with another value: `font-variant: none small-caps`
        if written.len() > 1 && written.iter().any(|name| self.exclusive(context, name, values.get(name).map_or(&[][..], |v| v.as_slice()))) {
            return None;
        }
        // the values written after the values of another longhand (`interleave`), by the other longhand: the size of a
        // row follows its string. the other longhand is omitted when it is its initial value: `none 10px / 1fr` is
        // `10px / 1fr`
        let mut interleaved: Vec<(&'static str, &'static str)> = Vec::new();
        for &name in &self.pattern {
            if !self.longhand(name).interleave {
                continue;
            }
            let Some(with) = self.longhand(name).interleave_with else {
                continue;
            };
            let (Some(value), Some(other)) = (values.get(name), values.get(with)) else {
                continue;
            };
            if self.is_default(context, with, other) {
                written.retain(|w| *w != with);
                continue;
            }
            if written.contains(&with) {
                // the initial value is not a value of an item: the items without a value are `auto`
                if self.is_default(context, name, value) {
                    return None;
                }
                add(&mut written, name);
                match interleaved.iter_mut().find(|(k, _)| *k == with) {
                    Some(entry) => entry.1 = name,
                    None => interleaved.push((with, name)),
                }
            }
        }
        let sequence: &[&'static str] = match order {
            Some(order) if written.iter().all(|name| order.contains(name)) => order,
            _ => &self.order,
        };
        let mut parts: Vec<Vec<u32>> = Vec::new();
        for &name in sequence {
            if interleaved.iter().any(|(_, v)| *v == name) {
                continue;
            }
            if let Some(&(_, other)) = interleaved.iter().find(|(k, _)| *k == name) {
                let tokens = self.interleave(context, values.get(name).map_or(&[][..], |v| v.as_slice()), other, &values)?;
                parts.push(tokens);
                continue;
            }
            if written.contains(&name) {
                // the keyword of a flag: `weight`
                let value = match self.longhand(name).flag {
                    None => values.get(name).cloned().unwrap_or_default(),
                    Some(flag) => vec![context.token(EnumToken::IdenTokenType, Some(flag))],
                };
                parts.push(match self.prefix(name) {
                    None => value,
                    Some(prefix) => {
                        let mut part = vec![context.token(token_type(prefix), non_null(prefix.get("val")).and_then(|v| v.as_str()))];
                        part.extend(value);
                        part
                    }
                });
            }
        }
        let mut tokens = context.join(&parts);
        // a value of the shorthand whose values are the initial values (`default`) is the first value, the shortest:
        // `columns: auto auto` is `columns: auto`
        if !tokens.is_empty() && defaults.contains(&context.render_all(&context.significant(&tokens)).as_str()) {
            return Some(Vec::new());
        }
        // the values folded by the shorthand (`mapping`): `flex: 1 1 auto` is `flex: auto`
        if let Some(mapping) = self.mapping() {
            let key = self
                .pattern
                .iter()
                .map(|&name| self.text(context, name, values.get(name).map_or(&[][..], |v| v.as_slice())))
                .collect::<Vec<String>>()
                .join(" ");
            if let Some(mapped) = mapping.get(&key).and_then(|v| v.as_str()) {
                if utf16_len(mapped) < utf16_len(&context.render_all(&context.significant(&tokens))) {
                    tokens = context.template(mapped);
                }
            }
        }
        // the minified value sets the same values
        if !tokens.is_empty() {
            let parsed = self.parse(context, &tokens)?;
            for name in values.keys() {
                let value = parsed.values.get(name).cloned().unwrap_or_else(|| self.omitted(context, name, &parsed.values));
                let expected = values.get(name).unwrap();
                if self.text(context, name, &self.minify(context, name, value.clone())) != self.text(context, name, expected)
                    && !(self.is_default(context, name, &value) && self.is_default(context, name, expected))
                {
                    return None;
                }
            }
        }
        Some(tokens)
    }
}

thread_local! {
    /// the models of the shorthands, by name
    static CACHE: RefCell<HashMap<&'static str, Rc<ShorthandModel>>> = RefCell::new(HashMap::new());
}

/// the grammar of a shorthand and of its sides (`grid-row` in `grid-area`), from the configuration
pub fn model_of(shorthand: &str) -> Rc<ShorthandModel> {
    if let Some(model) = CACHE.with(|c| c.borrow().get(shorthand).cloned()) {
        return model;
    }
    let map = &get_config()["map"];
    let (shorthand, definition): (&'static str, &'static Value) =
        map.as_object().and_then(|o| o.get_key_value(shorthand)).map_or(("", &map[shorthand]), |(k, v)| (k.as_str(), v));
    let grammar = Grammar::new(definition);
    let mut side_grammars: Vec<(&'static str, Grammar)> = Vec::new();
    for (name, definition) in map.as_object().into_iter().flatten() {
        if name != shorthand && definition.get("map").and_then(|m| m.as_str()) == Some(shorthand) && non_null(definition.get("pattern")).is_some() {
            side_grammars.push((name.as_str(), Grammar::new(definition)));
        }
    }
    // the shorthands of the properties of the shorthand that have no definition have the syntax of the shorthand:
    // `border-top` is `border-top-width`, `border-top-style` and `border-top-color`, each of them a longhand of a
    // property of the pattern (`border-top-width` is a longhand of the set `border-width`)
    let mut derived: Vec<(&'static str, Vec<(&'static str, &'static str)>)> = Vec::new();
    for (property, definition) in grammar.config["properties"].as_object().into_iter().flatten() {
        let side = non_null(definition.get("shorthand")).and_then(|s| s.as_str());
        let longhand = set_definition(property).and_then(|d| d.get("shorthand")).and_then(|s| s.as_str());
        let (Some(side), Some(longhand)) = (side, longhand) else {
            continue;
        };
        if non_null(map.get(side).and_then(|m| m.get("pattern"))).is_some() || !grammar.pattern.contains(&longhand) {
            continue;
        }
        match derived.iter_mut().find(|(name, _)| *name == side) {
            Some((_, properties)) => match properties.iter_mut().find(|(p, _)| *p == property.as_str()) {
                Some(entry) => entry.1 = longhand,
                None => properties.push((property.as_str(), longhand)),
            },
            None => derived.push((side, vec![(property.as_str(), longhand)])),
        }
    }
    let longhands = grammar.pattern.clone();
    let coordinator =
        if grammar.list { Some(grammar.config.get("coordinator").and_then(|c| c.as_str()).unwrap_or(longhands[0])) } else { None };
    let mut sides: Vec<(&'static str, Vec<&'static str>)> = side_grammars.iter().map(|(name, side)| (*name, side.pattern.clone())).collect();
    for (name, properties) in &derived {
        let longhands: Vec<&'static str> = properties.iter().map(|(property, _)| *property).collect();
        match sides.iter_mut().find(|(side, _)| side == name) {
            Some(entry) => entry.1 = longhands,
            None => sides.push((name, longhands)),
        }
    }
    let model = Rc::new(ShorthandModel {
        shorthand,
        coordinator,
        last: longhands.iter().copied().filter(|&name| grammar.longhand(name).is_final).collect(),
        sides,
        keywords: str_list(&grammar.config["keywords"]),
        mapping: grammar.mapping(),
        defaults: grammar.shorthand_defaults(),
        initial: longhands.iter().map(|&name| (name, grammar.default_of(name))).collect(),
        requires: longhands
            .iter()
            .copied()
            .filter_map(|name| non_null(grammar.property(name).get("requires")).map(|requires| (name, str_list(requires))))
            .collect(),
        empty: grammar.empty(),
        longhands,
        grammar,
        side_grammars,
        derived,
    });
    CACHE.with(|c| c.borrow_mut().insert(shorthand, model.clone()));
    model
}
