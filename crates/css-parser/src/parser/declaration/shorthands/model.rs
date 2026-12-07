//! Port of `src/parser/declaration/shorthands/model.ts`.
//!
//! `ModelMap extends PropertyMap`: a [`PropertyMap`] with a [`ShorthandModel`] (`PropertyMap::model`) adds and iterates
//! its declarations with the methods of this module.

use super::grammar::Grammar;
use crate::ast::arena::{AstArena, StrOrId, TokenValue};
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::parser::declaration::list::DeclarationMemo;
use crate::parser::declaration::map::{rendered_length, PropertyMap};
use crate::parser::declaration::{flatten, DeclEntry};
use crate::parser::parse::parse_string;
use crate::parser::utils::text::lowercase;
use crate::printer::render::render_value;
use std::cell::RefCell;
use std::rc::Rc;

/// the values of the longhands of an item of a shorthand: the tokens of each longhand, without the whitespace and the
/// comments. insertion ordered, like the typescript object
#[derive(Clone, Default, Debug)]
pub struct Item(Vec<(&'static str, Vec<u32>)>);

impl Item {
    pub fn get(&self, name: &str) -> Option<&Vec<u32>> {
        self.0.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Vec<u32>> {
        self.0.iter_mut().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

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

    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|(k, _)| *k)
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
/// longhands are serialized into the shortest value of the shorthand. built by `grammar::model_of()`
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
    /// the longhands that are required to merge the longhands into the shorthand, the others are their initial value
    /// (`font-size` and `font-family` in `font`). every longhand when None
    pub required: Option<Vec<&'static str>>,
    /// the shorthands of some longhands (`grid-row` and `grid-column` in `grid-area`), with their grammar
    pub sides: Vec<(&'static str, Grammar)>,
    /// the keywords of the shorthand: a value that is a single keyword is kept as it is written (`animation: none`)
    pub keywords: Vec<&'static str>,
    /// the initial values of the longhands
    pub initial: Vec<(&'static str, &'static str)>,
    /// the value of an item whose values are the initial values
    pub empty: &'static str,
    /// the keywords that a value of a longhand declaration contains to be merged into the shorthand, by longhand: the
    /// browsers add `fill` to the slice of `-webkit-mask-box-image` (`-webkit-mask-box-image: url(a.png) 30` is
    /// `-webkit-mask-box-image-slice: 30 fill`), the browsers that do not implement `font-synthesis-position` ignore a
    /// value of `font-synthesis` that contains `position`
    pub requires: Vec<(&'static str, Vec<&'static str>)>,
    pub(super) grammar: Grammar,
}

impl ShorthandModel {
    fn side(&self, name: &str) -> Option<&Grammar> {
        self.sides.iter().find(|(side, _)| *side == name).map(|(_, grammar)| grammar)
    }

    /// the longhands of a side
    fn side_longhands(&self, name: &str) -> Option<&[&'static str]> {
        self.side(name).map(|grammar| grammar.pattern.as_slice())
    }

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
        let grammar = self.side(side)?;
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
        let grammar = self.side(side)?;
        let tokens = grammar.serialize(context, item, None, true)?;
        // every value is the initial value
        Some(if tokens.is_empty() { context.template(grammar.empty()) } else { tokens })
    }

    /// the minified value of an item of a longhand declaration. `tokens`: the tokens of the item, without the
    /// whitespace and the comments. None to keep the value
    pub fn minify(&self, context: &ModelContext, longhand: &str, tokens: &[u32]) -> Option<Vec<u32>> {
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
}

/// the helpers of the models
pub struct ModelContext<'a> {
    pub arena: &'a AstArena,
    pub memo: Option<Rc<RefCell<DeclarationMemo>>>,
}

impl<'a> ModelContext<'a> {
    pub fn new(arena: &'a AstArena, memo: Option<Rc<RefCell<DeclarationMemo>>>) -> Self {
        Self { arena, memo }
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
        if self.arena.data_types.get(token) != EnumToken::IdenTokenType {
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
    /// see [`PropertyMap::model_declaration`]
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

    /// a new number, percentage or dimension token: `0`, `50%`, `10px`
    pub fn numeric(&self, value: &str) -> u32 {
        self.template(value)[0]
    }

    /// join parts: the tokens are separated by a space, except around the commas and the `/`. the whitespace of the
    /// parts is replaced
    pub fn join(&self, parts: &[Vec<u32>]) -> Vec<u32> {
        let arena = self.arena;
        let tight = |token: u32| arena.data_types.get(token) == EnumToken::CommaTokenType || self.is_slash(Some(token));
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

    /// a slash token
    pub fn slash(&self) -> u32 {
        self.arena.create_token(EnumToken::LiteralTokenType, TokenValue::Str("/"), None)
    }

    /// a comma token
    pub fn comma(&self) -> u32 {
        self.arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None)
    }
}

/// true if a declaration contains var(), env(), if() or attr(): its value is computed when it is used
fn is_computed_later(arena: &AstArena, declaration: u32) -> bool {
    arena.token_iter(declaration).any(|token| {
        let typ = arena.data_types.get(token);
        crate::syntax::constants::is_wild_card_type(typ) || typ == EnumToken::ImportantTokenType
    })
}

/// the lowercase name of a declaration
fn name_of(arena: &AstArena, declaration: u32) -> String {
    arena.with_string(arena.name.get(declaration), |s| lowercase(s).into_owned())
}

/// The declarations of a shorthand and of its longhands, merged into the shortest declarations with the grammar of the
/// shorthand (`ModelMap`), see [`ShorthandModel`]:
///
/// - the shorthand overrides the declarations that precede it, a longhand overrides the longhand with the same name
/// - the longhands are merged into the shorthand when every longhand is set, or the longhands required by the model
///   (the others are their initial value). they are not merged when a declaration that precedes them sets a property
///   that the shorthand resets (`PropertyMap::reset`)
/// - the items of the lists are repeated or truncated to the number of items of the coordinating longhand. the lists
///   that have another number of items are not merged
/// - the shorthand is minified, in the order it is written, or in the canonical order when it is merged with longhands
/// - the declarations are kept as they are written when a value contains `var()`, `env()` or `if()`, when a value is not
///   parsed, or when they are not longer
impl PropertyMap {
    /// add a declaration: the shorthand overrides the declarations that precede it, a side overrides the declarations of
    /// its longhands, a longhand overrides the declaration with the same name
    pub(crate) fn model_add(&mut self, arena: &AstArena, model: &ShorthandModel, declaration: u32) {
        let name = name_of(arena, declaration);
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
        self.declarations.set(name, DeclEntry::Node(declaration));
    }

    /// `[Symbol.iterator]()`
    pub(crate) fn model_iterate(&mut self, arena: &AstArena, model: &ShorthandModel) -> Vec<u32> {
        let declarations: Vec<u32> = flatten(arena, self.declarations.values());
        let context = ModelContext::new(arena, self.memo.clone());
        match self.model_compute(&context, model, &declarations) {
            Some(result) if rendered_length(arena, &result) < rendered_length(arena, &declarations) => result,
            _ => declarations,
        }
    }

    /// the minified declarations. None when the declarations are kept as they are written
    fn model_compute(&self, context: &ModelContext, model: &ShorthandModel, declarations: &[u32]) -> Option<Vec<u32>> {
        let arena = context.arena;
        // the items of the values of the longhands
        let mut state: Vec<(String, Vec<Vec<u32>>)> = Vec::new();
        // the longhands set by a longhand declaration, or by a side, in their order
        let mut set: Vec<&str> = Vec::new();
        let mut shorthand: Option<Vec<Parsed>> = None;
        let state_set = |state: &mut Vec<(String, Vec<Vec<u32>>)>, name: &str, value: Vec<Vec<u32>>| match state
            .iter_mut()
            .find(|(k, _)| *k == name)
        {
            Some((_, v)) => *v = value,
            None => state.push((name.to_string(), value)),
        };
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
                if declarations.len() == 1
                    && significant.len() == 1
                    && model.keywords.contains(&context.keyword(Some(significant[0])).unwrap_or_default().as_str())
                {
                    return None;
                }
                let items: Vec<Vec<u32>> = if model.coordinator.is_none() { vec![tokens] } else { context.items(&tokens) };
                let mut parsed: Vec<Parsed> = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    parsed.push(model.parse(context, item, i == items.len() - 1)?);
                }
                for &longhand in &model.longhands {
                    let value_of = |value: &Parsed| value.values.get(longhand).cloned().unwrap_or_else(|| context.template(model.initial(longhand)));
                    let values = if model.last.contains(&longhand) {
                        vec![value_of(parsed.last().unwrap())]
                    } else {
                        parsed.iter().map(value_of).collect()
                    };
                    state_set(&mut state, longhand, values);
                }
                shorthand = Some(parsed);
                continue;
            }
            if let Some(longhands) = model.side_longhands(&name) {
                let values = model.parse_side(context, &name, &tokens)?;
                for &longhand in longhands {
                    state_set(&mut state, longhand, vec![values.get(longhand).cloned().unwrap_or_default()]);
                    set.push(longhand);
                }
                continue;
            }
            let items: Vec<Vec<u32>> =
                if model.coordinator.is_none() || model.last.contains(&name.as_str()) { vec![tokens] } else { context.items(&tokens) };
            state_set(&mut state, &name, items.iter().map(|item| context.significant(item)).collect());
            if let Some(&longhand) = model.longhands.iter().find(|l| **l == name) {
                set.push(longhand);
            }
        }
        let alone = declarations.len() == 1 && shorthand.is_some();
        let merged =
            if Self::implies(context, model, &state, &set) { self.model_merge(context, model, &state, shorthand.as_deref(), alone) } else { None };
        if let Some(merged) = merged {
            return Some(vec![merged]);
        }
        // the shorthand is not merged: the shorthand is written as it is
        if shorthand.is_some() {
            return None;
        }
        Some(self.model_split(context, model, declarations, &state))
    }

    /// true if the values of the longhand declarations contain the keywords they require to be merged into the
    /// shorthand (`requires`): `-webkit-mask-box-image-slice: 30` is not merged into `-webkit-mask-box-image: 30`,
    /// which is `30 fill`, `font-synthesis-position: auto` is not merged into `font-synthesis: position`, which is
    /// ignored by the browsers that do not implement `font-synthesis-position`. `state`: the items of the values of the
    /// longhands, `set`: the longhands set by a longhand declaration
    fn implies(context: &ModelContext, model: &ShorthandModel, state: &[(String, Vec<Vec<u32>>)], set: &[&str]) -> bool {
        for longhand in set {
            let Some((_, keywords)) = model.requires.iter().find(|(name, _)| name == longhand) else {
                continue;
            };
            let items = state.iter().find(|(name, _)| name == longhand).map_or(&[][..], |(_, items)| items.as_slice());
            if !items.iter().all(|item| {
                keywords.iter().all(|keyword| item.iter().any(|&token| context.keyword(Some(token)).as_deref() == Some(*keyword)))
            }) {
                return false;
            }
        }
        true
    }

    /// the shorthand that sets the values of the longhands. `shorthand`: the values of the shorthand, None when the
    /// declarations are longhands. `alone`: the shorthand is the only declaration, it is minified in the order it is
    /// written
    fn model_merge(
        &self,
        context: &ModelContext,
        model: &ShorthandModel,
        state: &[(String, Vec<Vec<u32>>)],
        shorthand: Option<&[Parsed]>,
        alone: bool,
    ) -> Option<u32> {
        let get = |name: &str| state.iter().find(|(k, _)| *k == name).map(|(_, v)| v);
        if shorthand.is_none() {
            // a declaration that precedes the longhands sets a property that the shorthand resets
            if self.reset {
                return None;
            }
            let required: &[&'static str] = match &model.required {
                Some(required) if !self.complete => required,
                _ => &model.longhands,
            };
            if required.iter().any(|longhand| get(longhand).is_none()) {
                return None;
            }
        }
        // the number of items
        let count = match model.coordinator {
            None => 1,
            Some(coordinator) => get(coordinator).map_or(1, |v| v.len()),
        };
        let mut items: Vec<Item> = vec![Item::default(); count];
        for &longhand in &model.longhands {
            let initial;
            let values: &Vec<Vec<u32>> = match get(longhand) {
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
        Some(self.model_declaration(context.arena, model.shorthand, &context.join(&parts)))
    }

    /// the declarations of the longhands that are not merged into the shorthand: the sides whose longhands are set, the
    /// minified longhands
    fn model_split(
        &self,
        context: &ModelContext,
        model: &ShorthandModel,
        declarations: &[u32],
        state: &[(String, Vec<Vec<u32>>)],
    ) -> Vec<u32> {
        let arena = context.arena;
        let get = |name: &str| state.iter().find(|(k, _)| *k == name).map(|(_, v)| v);
        let mut result: Vec<u32> = Vec::new();
        let mut done: Vec<&'static str> = Vec::new();
        for &declaration in declarations {
            let name = name_of(arena, declaration);
            let side = model.sides.iter().find(|(side, grammar)| *side == name || grammar.pattern.iter().any(|l| *l == name));
            if let Some(&(side, ref grammar)) = side {
                if done.contains(&side) {
                    continue;
                }
                let longhands = &grammar.pattern;
                // the longhands of the side are set: the side
                if longhands.iter().all(|longhand| get(longhand).is_some()) {
                    let mut item = Item::default();
                    for &longhand in longhands {
                        item.set(longhand, get(longhand).unwrap()[0].clone());
                    }
                    if let Some(tokens) = model.serialize_side(context, side, &item) {
                        done.push(side);
                        result.push(self.model_declaration(arena, side, &tokens));
                        continue;
                    }
                }
            }
            let items: &[Vec<u32>] = get(&name).map_or(&[], |v| v.as_slice());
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
            result.push(self.model_declaration(arena, &name, &context.join(&parts)));
        }
        result
    }

    /// a declaration. the tokens are cloned: they are the tokens of the declarations, which are kept when they are not
    /// longer, or shared templates
    fn model_declaration(&self, arena: &AstArena, name: &str, tokens: &[u32]) -> u32 {
        let tokens: Vec<u32> = tokens.iter().map(|&t| arena.clone_node_deep(t, true, None)).collect();
        arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(name), Some(&tokens), 0, None)
    }
}
