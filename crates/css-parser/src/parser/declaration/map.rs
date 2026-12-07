//! Port of `src/parser/declaration/map.ts`.

use super::list::DeclarationMemo;
use super::set::PropertySet;
use super::shorthands::model::ShorthandModel;
use super::{config_token, config_type, flatten, has_key, match_config_token, str_list, DeclEntry, JsMap};
use crate::ast::arena::{AstArena, StrOrId, TokenValue};
use crate::ast::types::EnumToken;
use crate::options::ParserOptions;
use crate::parser::parse::parse_string;
use crate::parser::utils::config::{config_index, get_config, ConfigIndex};
use crate::parser::utils::eq::eq_token;
use crate::parser::utils::type_::match_type;
use crate::printer::render::render_value;
use serde_json::Value;
use std::cell::RefCell;
use crate::utils::fx::{HashMap, HashSet};
use crate::ast::strings::SharedStr;
use std::rc::Rc;

/// tokens of a longhand and their rendered values (`TokenMap`)
struct TokenMap {
    t: Vec<u32>,
    value: Vec<String>,
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn non_null(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null())
}

thread_local! {
    /// the required count and the pattern of each map configuration, by configuration address: the configuration is
    /// static, they are computed once
    static MAP_SETTINGS: RefCell<HashMap<usize, MapSettings>> = RefCell::new(HashMap::default());
}

/// the settings of a map configuration, computed once: the configuration is static
#[derive(Clone)]
struct MapSettings {
    /// the number of required properties
    required_count: usize,
    /// the properties of the pattern
    pattern: Rc<[&'static str]>,
    /// the properties of the configuration, in their order
    mapping: Rc<[(&'static str, &'static Value)]>,
}

/// the number of required properties, the pattern and the properties of a map configuration
fn map_settings(config: &'static Value) -> MapSettings {
    let key = config as *const Value as usize;
    if let Some(settings) = MAP_SETTINGS.with(|m| m.borrow().get(&key).cloned()) {
        return settings;
    }
    let pattern: Rc<[&'static str]> = config["pattern"].as_str().unwrap_or("").split(' ').collect();
    // the properties of the pattern: the properties of the longhands of the sides are not values of the shorthand
    let values: Vec<&Value> = pattern.iter().map(|p| &config["properties"][&**p]).collect();
    let required = values.iter().filter(|v| truthy(v.get("required"))).count();
    let required_count = if required == 0 { values.len() } else { required };
    let mapping: Rc<[(&'static str, &'static Value)]> =
        config["properties"].as_object().map(|o| o.iter().map(|(k, v)| (k.as_str(), v)).collect()).unwrap_or_default();
    let settings = MapSettings { required_count, pattern, mapping };
    MAP_SETTINGS.with(|m| m.borrow_mut().insert(key, settings.clone()));
    settings
}

/// map of declarations that can be merged into a single shorthand declaration
pub struct PropertyMap {
    pub declarations: JsMap<DeclEntry>,
    pub config: &'static Value,
    required_count: usize,
    pattern: Rc<[&'static str]>,
    /// the properties of the configuration, in their order
    mapping: Rc<[(&'static str, &'static Value)]>,
    /// the shorthands of the sides, see [`PropertyMap::sides`]
    sides: Rc<Vec<(&'static str, Vec<&'static str>)>>,
    /// longhand property name of the matched tokens
    pub property_names: HashMap<u32, &'static str>,
    /// results shared by the lists of a minification: the default values are parsed once
    pub(crate) memo: Option<Rc<RefCell<DeclarationMemo>>>,
    /// the last shorthand declaration, as it is written
    shorthand_declaration: u32,
    /// the properties set by the declarations that follow the shorthand
    touched: Option<HashSet<SharedStr>>,
    /// the declarations as they are written, since the last shorthand
    originals: Vec<u32>,
    /// a declaration is expanded into its longhands: the shorthand, or a side (`border-block-start`)
    expanded: bool,
    /// another declaration sets the properties of the shorthand: a declaration that follows it, or an `!important`
    /// declaration. the value of the shorthand is not `0` when every value is the initial value (`border: none` is not
    /// `border: 0`, which sets `border-width: 0`)
    pub exact: bool,
    /// the shorthand is computed when every property is set: the omitted properties are set to their initial value,
    /// another declaration sets them (the shorthand is `!important`, or a declaration that precedes it sets them)
    pub complete: bool,
    /// the grammar of the shorthand (`ModelMap extends PropertyMap`): the shorthands whose values are lists or
    /// positional are computed with their grammar, see [`super::shorthands::model`]
    pub model: Option<Rc<ShorthandModel>>,
    /// a declaration that precedes the declarations sets a property that the shorthand resets (`font-kerning: none;
    /// font-size: 12px; font-family: serif`): the longhands are not merged into the shorthand (`ModelMap.reset`)
    pub reset: bool,
}

thread_local! {
    /// the shorthands of the properties that have the syntax of the shorthand, by configuration address, see
    /// [`PropertyMap::sides`]
    static SIDES: RefCell<HashMap<usize, Rc<Vec<(&'static str, Vec<&'static str>)>>>> = RefCell::new(HashMap::default());
}

/// the rendered length of declarations, in UTF-16 code units like the typescript string length
pub(crate) fn rendered_length(arena: &AstArena, declarations: &[u32]) -> usize {
    declarations.iter().map(|&d| render_value_minified(arena, d).encode_utf16().count() + 1).sum()
}


/// the shorthands of the properties of a map configuration that have the syntax of the shorthand, computed once by
/// configuration, see [`PropertyMap::sides`]
fn sides(config: &'static Value) -> Rc<Vec<(&'static str, Vec<&'static str>)>> {
    let key = config as *const Value as usize;
    if let Some(sides) = SIDES.with(|m| m.borrow().get(&key).cloned()) {
        return sides;
    }
    let map = &get_config()["map"];
    let mut sides: Vec<(&'static str, Vec<&'static str>)> = Vec::new();
    for (property, definition) in config["properties"].as_object().into_iter().flatten() {
        let Some(shorthand) = non_null(definition.get("shorthand")).and_then(|s| s.as_str()) else {
            continue;
        };
        if non_null(map.get(shorthand).and_then(|m| m.get("pattern"))).is_none() {
            match sides.iter_mut().find(|(side, _)| *side == shorthand) {
                Some((_, longhands)) => longhands.push(property.as_str()),
                None => sides.push((shorthand, vec![property.as_str()])),
            }
        }
    }
    let sides = Rc::new(sides);
    SIDES.with(|m| m.borrow_mut().insert(key, sides.clone()));
    sides
}

impl PropertyMap {
    pub fn new(config: &'static Value, memo: Option<Rc<RefCell<DeclarationMemo>>>) -> Self {
        let MapSettings { required_count, pattern, mapping } = map_settings(config);
        Self {
            declarations: JsMap::new(),
            config,
            required_count,
            pattern,
            mapping,
            sides: sides(config),
            property_names: HashMap::default(),
            memo,
            shorthand_declaration: 0,
            touched: None,
            originals: Vec::new(),
            expanded: false,
            exact: false,
            complete: false,
            model: None,
            reset: false,
        }
    }

    /// a map computed with the grammar of the shorthand (`new ModelMap()`)
    pub fn with_model(config: &'static Value, memo: Option<Rc<RefCell<DeclarationMemo>>>, model: Rc<ShorthandModel>) -> Self {
        Self { model: Some(model), ..Self::new(config, memo) }
    }

    /// the shorthands of the properties of the shorthand that have no definition, with their longhands: they have the
    /// syntax of the shorthand. `border-block-start` is `border-block-start-color`, `border-block-start-style` and
    /// `border-block-start-width` in `border-block`. a shorthand with its own definition (`grid-row` in `grid-area`)
    /// is merged by its definition
    fn sides(&self) -> Rc<Vec<(&'static str, Vec<&'static str>)>> {
        self.sides.clone()
    }

    fn shorthand(&self) -> &'static str {
        self.config["shorthand"].as_str().unwrap_or("")
    }

    fn props(&self, property: &str) -> &'static Value {
        &self.config["properties"][property]
    }

    /// tokens of a value: parsed once when a memo is shared
    fn parse(&self, arena: &AstArena, value: &str) -> Vec<u32> {
        match &self.memo {
            None => parse_string(arena, value),
            Some(memo) => memo.borrow_mut().parse(arena, value),
        }
    }

    pub fn add(&mut self, arena: &AstArena, declaration: u32) -> &mut Self {
        if let Some(model) = self.model.clone() {
            self.model_add(arena, &model, declaration);
            return self;
        }
        let nam = arena.resolve_string(arena.name.get(declaration));
        let shorthand = self.shorthand();
        // a shorthand of the properties of this shorthand, with the syntax of this shorthand: border-block-start and
        // border-block-end in border-block, see PropertyMap::sides()
        let sides = self.sides.clone();
        if let Some((_, longhands)) = sides.iter().find(|(side, _)| **side == *nam) {
            let count = self.originals.len();
            // the values of the expanded shorthand are the values of its longhands, the omitted values are the
            // initial values. `border-block-start: 1px` is `border-block-start-width: 1px; border-block-start-style:
            // none; border-block-start-color: currentcolor`
            self.match_types(arena, declaration);
            let index = config_index();
            for &longhand in longhands {
                // the property of this shorthand that sets the longhand: `border-block-color`
                let property: &str = non_null(index.properties.get(longhand).and_then(|p| p.get("shorthand"))).and_then(|s| s.as_str()).unwrap_or(longhand);
                let mut values: Vec<u32> = Vec::new();
                for token in arena.tokens(declaration) {
                    if self.property_names.get(&token).copied() == Some(property) {
                        if !values.is_empty() {
                            values.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                        }
                        values.push(arena.clone_node_deep(token, true, None));
                    }
                }
                if values.is_empty() {
                    let default = self.config["properties"][property]["default"][0].as_str().unwrap_or("");
                    values = self.parse(arena, default);
                }
                let node = arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(longhand), Some(&values), 0, None);
                self.add(arena, node);
            }
            self.originals.truncate(count);
            self.originals.push(declaration);
            self.expanded = true;
            return self;
        }
        // a shorthand merged into this shorthand, and its longhands: `grid-row` and `grid-row-start` in `grid-area`
        let index = config_index();
        if let Some(parent) = non_null(index.map.get(&*nam).copied()) {
            let parent_map = non_null(parent.get("map")).and_then(|m| m.as_str());
            let parent_shorthand = parent["shorthand"].as_str().unwrap_or("");
            if parent_map == Some(shorthand) && parent_shorthand != shorthand {
                if !self.declarations.has(parent_shorthand) {
                    let child = PropertyMap::new(ConfigIndex::get(&index.map, parent_shorthand), self.memo.clone());
                    self.declarations.set(SharedStr::from_static(parent_shorthand), DeclEntry::Map(Rc::new(RefCell::new(child))));
                }
                if let Some(DeclEntry::Map(child)) = self.declarations.get(parent_shorthand).cloned() {
                    child.borrow_mut().add(arena, declaration);
                }
                self.originals.push(declaration);
                return self;
            }
        }
        if nam == shorthand {
            self.shorthand_declaration = declaration;
            self.originals = vec![declaration];
            self.expanded = true;
            self.touched = None;
            self.declarations.clear();
            self.declarations.set(nam, DeclEntry::Node(declaration));
            self.match_types(arena, declaration);
            return self;
        }
        if self.shorthand_declaration != 0 {
            let property = match non_null(index.properties.get(&*nam).and_then(|p| p.get("shorthand"))).and_then(|s| s.as_str()) {
                Some(property) => SharedStr::from_static(property),
                None => nam.clone(),
            };
            self.touched.get_or_insert_with(HashSet::default).insert(property);
        }
        self.originals.push(declaration);
        let separator = non_null(self.config.get("separator"));
        // expand the shorthand
        if let Some(DeclEntry::Node(existing)) = self.declarations.get(shorthand).cloned() {
            let mut tokens: JsMap<Vec<Vec<u32>>> = JsMap::new();
            let mut values: Vec<u32> = Vec::new();
            let mut val: Vec<Vec<u32>> = vec![Vec::new()];
            for curr in arena.token_iter(existing) {
                if match_config_token(arena, curr, separator) {
                    val.push(Vec::new());
                    continue;
                }
                val.last_mut().unwrap().push(curr);
            }
            for current in 0..val.len() {
                let mut acc = std::mem::take(&mut val[current]);
                for property in self.pattern.clone().iter() {
                    self.expand_property(arena, &mut acc, &property, current, &mut tokens);
                }
                values.extend(acc);
            }
            if values.is_empty() {
                let mut declarations: JsMap<DeclEntry> = JsMap::new();
                for (name, groups) in tokens.iter() {
                    let mut list: Vec<u32> = Vec::new();
                    for group in groups {
                        if !list.is_empty() {
                            list.push(config_token(arena, separator));
                        }
                        for &token in group {
                            list.push(self.take(arena, token));
                        }
                    }
                    let node = arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(name), Some(&list), 0, None);
                    declarations.set(name, DeclEntry::Node(node));
                }
                self.declarations = declarations;
            }
        }
        match non_null(index.properties.get(&*nam).copied()) {
            Some(config) => {
                let property: &'static str = config["shorthand"].as_str().unwrap_or("");
                let value = self.declarations.get(property).cloned();
                let set = match value {
                    Some(DeclEntry::Set(set)) => set,
                    other => {
                        let set = Rc::new(RefCell::new(PropertySet::new(ConfigIndex::get(&index.properties, property))));
                        self.declarations.set(SharedStr::from_static(property), DeclEntry::Set(set.clone()));
                        if let Some(DeclEntry::Node(v)) = other {
                            set.borrow_mut().add(arena, v);
                        }
                        set
                    }
                };
                set.borrow_mut().add(arena, declaration);
            }
            None => self.declarations.set(nam, DeclEntry::Node(declaration)),
        }
        self
    }

    /// match the tokens of a value group with a property of the pattern (the `pattern.reduce()` callback)
    fn expand_property(&mut self, arena: &AstArena, acc: &mut Vec<u32>, property: &str, current: usize, tokens: &mut JsMap<Vec<Vec<u32>>>) {
        let props = self.props(property);
        let has_prefix = has_key(props, "prefix");
        let filled = |tokens: &JsMap<Vec<Vec<u32>>>| tokens.get(property).is_some_and(|t| t.len() > current);
        let mut i: isize = 0;
        while (i as usize) < acc.len() {
            let token = acc[i as usize];
            if matches!(arena.data_types.get(token), EnumToken::CommentTokenType | EnumToken::WhitespaceTokenType) {
                acc.remove(i as usize);
                continue;
            }
            if self.property_names.get(&token).copied() == Some(property) || match_type(arena, token, props) {
                if has_prefix {
                    if let Some(previous) = non_null(props.get("previous")).and_then(|p| p.as_str()) {
                        if !tokens.has(previous) {
                            return;
                        }
                    }
                }
                match tokens.get_mut(property) {
                    None => tokens.set(property, vec![vec![token]]),
                    Some(t) => {
                        if current == t.len() {
                            t.push(vec![token]);
                        } else if let Some(group) = t.get_mut(current) {
                            group.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                            group.push(token);
                        }
                    }
                }
                acc.remove(i as usize);
                i -= 1;
                if has_prefix && i >= 0 && match_config_token(arena, acc[i as usize], props.get("prefix")) {
                    acc.remove(i as usize);
                    i -= 1;
                }
                if truthy(props.get("multiple")) {
                    i += 1;
                    continue;
                }
                return;
            } else if filled(tokens) {
                return;
            }
            i += 1;
        }
        if filled(tokens) {
            return;
        }
        // default
        let defaults = str_list(&props["default"]);
        if let Some(default) = defaults.first() {
            let parsed = self.parse(arena, default);
            match tokens.get_mut(property) {
                None => tokens.set(property, vec![parsed]),
                Some(t) => {
                    if current == t.len() {
                        t.push(parsed);
                    } else if let Some(group) = t.get_mut(current) {
                        group.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                        group.extend(parsed);
                    }
                }
            }
        }
    }

    /// the declarations: the merged shorthand when the map is complete, the declarations as they are written when they
    /// are not longer (`[Symbol.iterator]()`)
    pub fn iterate(&mut self, arena: &AstArena) -> Vec<u32> {
        if let Some(model) = self.model.clone() {
            return self.model_iterate(arena, &model);
        }
        // the shorthands merged into this shorthand (`grid-row` in `grid-area`) follow the shorthand that sets their
        // properties
        for value in self.declarations.values() {
            if let DeclEntry::Map(child) = value {
                let mut child = child.borrow_mut();
                child.exact |= self.exact;
                child.complete |= self.complete || self.shorthand_declaration != 0;
            }
        }
        if !self.expanded {
            return self.computed(arena);
        }
        let mut declarations = self.computed(arena);
        // the shorthand
        if declarations.len() == 1 && arena.with_string(arena.name.get(declarations[0]), |name| name == self.shorthand()) {
            return declarations;
        }
        // a shorthand that is not computed from its expanded values is rendered as it is written, followed by the
        // properties set after it: the omitted values of the shorthand are kept (`flex: 1` sets `flex-basis: 0%`,
        // `border` resets `border-image`)
        if self.shorthand_declaration != 0 {
            declarations = vec![self.shorthand_declaration];
            let entries: Vec<(SharedStr, DeclEntry)> = self.declarations.entries().map(|(k, v)| (k.clone(), v.clone())).collect();
            for (property, value) in entries {
                match value {
                    DeclEntry::Map(child) => declarations.extend(child.borrow_mut().iterate(arena)),
                    _ if self.touched.as_ref().is_some_and(|t| t.contains(&*property)) => declarations.extend(flatten(arena, &[value])),
                    _ => {}
                }
            }
        }
        // the shorthands of the sides, when they are shorter: `border-block-start: blue solid 2px;
        // border-block-end: solid 2px`
        if !self.sides().is_empty() {
            if let Some(sides) = self.by_side(arena, &declarations) {
                if rendered_length(arena, &sides) < rendered_length(arena, &declarations) {
                    declarations = sides;
                }
            }
        }
        // the declarations as they are written, when they are not longer
        if rendered_length(arena, &self.originals) <= rendered_length(arena, &declarations) {
            self.originals.clone()
        } else {
            declarations
        }
    }

    /// the declarations of the properties of the shorthand rendered with the shorthands of the sides, see
    /// [`PropertyMap::sides`]: a side is rendered with its shorthand when every longhand is set, with its longhands
    /// otherwise. None if a declaration is not a property of the shorthand
    fn by_side(&self, arena: &AstArena, declarations: &[u32]) -> Option<Vec<u32>> {
        let global_properties = &get_config()["properties"];
        let mut values: JsMap<Vec<u32>> = JsMap::new();
        for &declaration in declarations {
            let name = arena.resolve_string(arena.name.get(declaration));
            let tokens: Vec<u32> = arena
                .tokens(declaration)
                .into_iter()
                .filter(|&t| !matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
                .collect();
            let longhands = non_null(global_properties.get(&*name).and_then(|p| p.get("properties"))).map(str_list);
            let in_pattern = self.pattern.iter().any(|p| **p == *name);
            match longhands {
                Some(longhands) if in_pattern && tokens.len() <= longhands.len() => {
                    // a value by longhand, the first value sets the longhands that are omitted: `border-block-width: 1px`
                    for (index, longhand) in longhands.iter().enumerate() {
                        values.set(*longhand, tokens.get(index).or(tokens.first()).copied().into_iter().collect());
                    }
                }
                _ if has_key(&self.config["properties"], &name) && !in_pattern => values.set(name.to_string(), tokens),
                _ => return None,
            }
        }
        let mut result: Vec<u32> = Vec::new();
        for (side, longhands) in self.sides().iter() {
            // a value that contains var(), env(), if() or attr() is not a value of the shorthand of the side
            let complete = longhands.iter().all(|longhand| {
                values.get(longhand).is_some_and(|value| {
                    value.iter().all(|&t| !crate::syntax::constants::is_wild_card_type(arena.data_types.get(t)))
                })
            });
            if !complete {
                for &longhand in longhands {
                    if let Some(value) = values.get(longhand) {
                        let taken: Vec<u32> = value.iter().map(|&t| arena.take(t)).collect();
                        result.push(arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(longhand), Some(&taken), 0, None));
                    }
                }
                continue;
            }
            // the values that are not the initial value
            let mut tokens: Vec<u32> = Vec::new();
            for &longhand in longhands {
                let value = values.get(longhand).cloned().unwrap_or_default();
                if value.len() == 1 && str_list(&self.config["properties"][longhand]["default"]).contains(&render_value_minified(arena, value[0]).to_lowercase().as_str()) {
                    continue;
                }
                for t in value {
                    if !tokens.is_empty() {
                        tokens.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                    }
                    tokens.push(arena.take(t));
                }
            }
            // every value is the initial value: the exact initial values (`none`)
            if tokens.is_empty() {
                let initial = str_list(&self.config["default"]).into_iter().find(|v| *v != "0").unwrap_or("none");
                tokens = parse_string(arena, initial);
            }
            result.push(arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(side), Some(&tokens), 0, None));
        }
        Some(result)
    }

    /// the value of the shorthand when every value is the initial value
    fn initial(&self) -> &'static str {
        let defaults = str_list(&self.config["default"]);
        if self.exact {
            defaults.into_iter().find(|v| *v != "0").unwrap_or("")
        } else {
            defaults.first().copied().unwrap_or("")
        }
    }

    /// the declarations: the shorthand when the declarations are merged
    fn computed(&mut self, arena: &AstArena) -> Vec<u32> {
        let properties_mapping = &self.config["properties"];
        let mapping_entries = self.mapping.clone();
        let patterns = self.pattern.clone();
        let shorthand = self.shorthand();
        let has_mapping = self.declarations.values().any(|v| matches!(v, DeclEntry::Map(_)));
        let mut declarations: JsMap<DeclEntry> = self.declarations.clone();
        if has_mapping {
            let mut mapped: JsMap<DeclEntry> = JsMap::new();
            for value in self.declarations.values().cloned().collect::<Vec<_>>() {
                match value {
                    DeclEntry::Map(m) => {
                        let (entries, m_shorthand, m_config) = {
                            let mb = m.borrow();
                            (mb.declarations.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Vec<_>>(), mb.shorthand(), mb.config)
                        };
                        for (k, v) in entries {
                            if k == m_shorthand {
                                let DeclEntry::Node(v) = v else {
                                    continue;
                                };
                                let values = arena.tokens(v);
                                let keys: Vec<&str> = m_config["properties"].as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
                                for key in keys {
                                    let clone = arena.clone_node_deep(v, false, None);
                                    mapped.set(key, DeclEntry::Node(clone));
                                    let mut mapped_values: Vec<u32> = Vec::new();
                                    for &value in &values {
                                        let is_key = m.borrow().property_names.get(&value).copied() == Some(key);
                                        if is_key {
                                            if !mapped_values.is_empty() {
                                                mapped_values.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                                            }
                                            let taken = m.borrow_mut().take(arena, value);
                                            mapped_values.push(taken);
                                        }
                                    }
                                    if mapped_values.is_empty() {
                                        let default = m_config["properties"][key]["default"][0].as_str().unwrap_or("");
                                        mapped_values.extend(self.parse(arena, default));
                                    }
                                    arena.set_token_list(clone, &mapped_values);
                                }
                            } else {
                                mapped.set(k, v);
                            }
                        }
                    }
                    // a property set has no name
                    DeclEntry::Set(_) => mapped.set("undefined", value),
                    DeclEntry::Node(n) => mapped.set(arena.resolve_string(arena.name.get(n)).to_string(), value),
                }
            }
            if patterns.len() == mapped.len() {
                declarations = JsMap::new();
                for key in patterns.iter() {
                    if let Some(v) = mapped.get(key) {
                        declarations.set(*key, v.clone());
                    }
                }
            }
        }
        // the loop variable is read after the loop (`this.propertyNames.get(val) === property`)
        let mut property: Option<&str> = None;
        let mut required_count = 0usize;
        let mut is_shorthand = true;
        for &(key, cfg) in mapping_entries.iter() {
            property = Some(key);
            let val = declarations.get(key);
            // a set that does not set every property is not a value of the shorthand: `border-top-width: 1px` is not
            // merged into `border`
            if let Some(DeclEntry::Set(s)) = val {
                if !s.borrow().is_shorthand() {
                    is_shorthand = false;
                    break;
                }
            }
            if truthy(cfg.get("required")) {
                if val.is_none() {
                    is_shorthand = false;
                    break;
                }
                required_count += 1;
            }
        }
        if required_count == 0 {
            required_count = declarations.len();
        }
        // the omitted properties of a shorthand are set to their initial value: the shorthand is not computed when
        // another declaration sets them (an `!important` shorthand overrides the declarations that are not important)
        if self.complete && self.shorthand_declaration == 0 && !patterns.iter().all(|p| declarations.has(p)) {
            is_shorthand = false;
        }
        let entries: Vec<DeclEntry> = declarations.values().cloned().collect();
        if !is_shorthand || required_count < self.required_count {
            if is_shorthand && declarations.has(shorthand) {
                let mut cache: HashMap<u32, String> = HashMap::default();
                let values = flatten(arena, &entries);
                let mut is_important = false;
                let mut filtered: Vec<u32> = Vec::new();
                for &declaration in &values {
                    // the initial values of the shorthand are removed, not the values of the declarations that follow
                    // it. the initial values are kept when they are set exactly: `0` is not the initial value of
                    // `border-width`
                    let dec = if self.exact || !arena.with_string(arena.name.get(declaration), |name| name == shorthand) {
                        declaration
                    } else {
                        // the declaration as it is written is kept when other declarations follow it, see iterate()
                        let target = if values.len() == 1 { declaration } else { arena.clone_node_deep(declaration, true, None) };
                        self.remove_defaults_of(arena, target, &mut cache)
                    };
                    let mut empty = true;
                    for t in arena.token_iter(dec) {
                        let typ = arena.data_types.get(t);
                        if typ == EnumToken::ImportantTokenType {
                            is_important = true;
                        } else if typ != EnumToken::WhitespaceTokenType {
                            empty = false;
                        }
                    }
                    // every declaration that has a value: `grid-area: 1/2/3/4; grid-row-start: 5`
                    if !empty {
                        filtered.push(dec);
                    }
                }
                let defaults = str_list(&self.config["default"]);
                if filtered.is_empty() && !defaults.is_empty() {
                    let parsed = self.parse(arena, self.initial());
                    filtered.push(arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(shorthand), Some(&parsed), 0, None));
                    if is_important {
                        arena.append_token(filtered[0], arena.create_token(EnumToken::ImportantTokenType, TokenValue::None, None));
                    }
                }
                return if filtered.is_empty() { values } else { filtered };
            }
            for entry in &entries {
                let DeclEntry::Node(declaration) = entry else {
                    continue;
                };
                let nam = arena.resolve_string(arena.name.get(*declaration));
                let config = if nam == shorthand { self.config } else { non_null(properties_mapping.get(&*nam)).unwrap_or(self.config) };
                let Some(mapping) = config.get("mapping") else {
                    continue;
                };
                let declaration_values = arena.tokens(*declaration);
                for (key, val) in mapping.as_object().into_iter().flatten() {
                    let keys = self.parse(arena, key);
                    if keys.len() != declaration_values.len() {
                        continue;
                    }
                    if keys.iter().zip(&declaration_values).all(|(&k, &v)| eq_token(arena, k, v)) {
                        let parsed = self.parse(arena, val.as_str().unwrap_or(""));
                        arena.set_token_list(*declaration, &parsed);
                        break;
                    }
                }
            }
            return flatten(arena, &entries);
        }
        let mut count = 0usize;
        let separator = non_null(self.config.get("separator"));
        let mut tokens: JsMap<Vec<Vec<u32>>> = JsMap::new();
        for &(name, props) in mapping_entries.iter() {
            let Some(entry) = declarations.get(name).cloned() else {
                continue;
            };
            let mut current = 0usize;
            let is_set = matches!(entry, DeclEntry::Set(_));
            let decls = flatten(arena, &[entry]);
            for declaration in decls {
                for val in arena.token_iter(declaration) {
                    if match_config_token(arena, val, separator) {
                        current += 1;
                        if let Some(t) = tokens.get_mut(name) {
                            if t.len() == current {
                                t.push(Vec::new());
                            }
                        }
                        continue;
                    }
                    let val_type = arena.data_types.get(val);
                    if val_type == EnumToken::WhitespaceTokenType || val_type == EnumToken::CommentTokenType {
                        continue;
                    }
                    if truthy(props.get("multiple")) {
                        if let Some(sep) = non_null(props.get("separator")) {
                            if config_type(sep) == val_type
                                && (val_type == EnumToken::CommaTokenType
                                    || sep.get("val").and_then(|v| v.as_str()).is_some_and(|v| arena.string_equals(arena.string_value.get(val), v)))
                            {
                                continue;
                            }
                        }
                    }
                    let matched = match_type(arena, val, props);
                    if is_shorthand {
                        // a property that is not multiple has a single value: the values by side of a set
                        // (`border-width: 1px 2px`) are not a value of `border`
                        is_shorthand = matched
                            && (truthy(props.get("multiple"))
                                || !is_set
                                || !tokens.get(name).and_then(|t| t.get(current)).is_some_and(|g| !g.is_empty()));
                    }
                    if self.property_names.get(&val).copied() == property || matched {
                        if !tokens.has(name) {
                            tokens.set(name, vec![Vec::new()]);
                        }
                        // is default value
                        if let Some(group) = tokens.get_mut(name).unwrap().get_mut(current) {
                            group.push(val);
                        }
                    } else {
                        break;
                    }
                }
            }
            if count == 0 {
                count = current;
            }
        }
        // grid-template
        if shorthand == "grid-template" && patterns.len() == tokens.len() {
            let first = |p: &str| tokens.get(p).and_then(|t| t.first()).cloned().unwrap_or_default();
            let (t0, t1, t2) = (first(patterns[0]), first(patterns[1]), first(patterns.get(2).copied().unwrap_or("")));
            let (k, l) = (t0.len(), t1.len());
            let j = k.min(l);
            let mut result: Vec<u32> = Vec::new();
            for i in 0..j {
                result.push(t0[i]);
                result.push(t1[i]);
            }
            result.extend_from_slice(&t0[j..]);
            result.extend_from_slice(&t1[j..]);
            let prefix = non_null(self.config["properties"].get(patterns.get(2).copied().unwrap_or("")).and_then(|p| p.get("prefix")));
            result.push(config_token(arena, prefix));
            for (index, &t) in t2.iter().enumerate() {
                if index > 0 {
                    result.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                }
                result.push(t);
            }
            let Some(DeclEntry::Node(source)) = declarations.get(patterns[0]).cloned() else {
                return flatten(arena, &entries);
            };
            let declaration = arena.clone_node_deep(source, false, None);
            arena.name.set(declaration, arena.intern_string(shorthand));
            let taken: Vec<u32> = result.into_iter().map(|t| self.take(arena, t)).collect();
            arena.set_token_list(declaration, &taken);
            return vec![declaration];
        }
        count += 1;
        let missing_required = mapping_entries.iter().any(|(name, cfg)| truthy(cfg.get("required")) && !tokens.has(name));
        let counts_differ = !tokens.values().all(|v| {
            v.iter().filter(|t| t.len() != 1 || arena.data_types.get(t[0]) != EnumToken::CommentTokenType).count() == count
        });
        if !is_shorthand || missing_required || counts_differ {
            return flatten(arena, &entries);
        }
        if has_mapping {
            if patterns.len() == tokens.len() {
                let Some(DeclEntry::Node(source)) = declarations.get(patterns[0]).cloned() else {
                    return flatten(arena, &entries);
                };
                let declaration = arena.clone_node_deep(source, false, None);
                let mut declaration_values = arena.tokens(declaration);
                arena.name.set(declaration, arena.intern_string(shorthand));
                for pattern in patterns.iter() {
                    if !declaration_values.is_empty() {
                        declaration_values.push(config_token(arena, separator));
                    }
                    let groups = tokens.get(pattern).cloned().unwrap_or_default();
                    for (gi, group) in groups.iter().enumerate() {
                        if gi > 0 {
                            declaration_values.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                        }
                        for (ti, &t) in group.iter().enumerate() {
                            if ti > 0 {
                                declaration_values.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                            }
                            declaration_values.push(self.take(arena, t));
                        }
                    }
                }
                arena.set_token_list(declaration, &declaration_values);
                return vec![declaration];
            }
            return flatten(arena, &entries);
        }
        let values = self.shorthand_values(arena, &tokens, required_count, separator);
        vec![arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Str(shorthand), Some(&values), 0, None)]
    }

    /// the value tokens of the shorthand: the default values are removed
    fn shorthand_values(&mut self, arena: &AstArena, tokens: &JsMap<Vec<Vec<u32>>>, required_count: usize, separator: Option<&Value>) -> Vec<u32> {
        let properties_mapping = &self.config["properties"];
        let global_properties = &get_config()["properties"];
        let ws = |arena: &AstArena| arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None);
        let mut acc: Vec<Vec<u32>> = Vec::new();
        for (name, groups) in tokens.iter() {
            let props = &properties_mapping[name];
            let defaults = str_list(&props["default"]);
            let required = truthy(props.get("required"));
            for (i, group) in groups.iter().enumerate() {
                if acc.len() == i {
                    acc.push(Vec::new());
                }
                let mut values: Vec<u32> = group.clone();
                let rendered = group.iter().map(|&t| render_value_plain(arena, t) + " ").collect::<String>();
                if defaults.contains(&rendered.trim_end()) && !required {
                    continue;
                }
                // remove default values
                let mut do_filter_default = true;
                if has_key(global_properties, name) {
                    for &v in &values {
                        let typ = arena.data_types.get(v);
                        if !matches!(typ, EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType | EnumToken::IdenTokenType)
                            || (typ == EnumToken::IdenTokenType && !defaults.contains(&&*arena.resolve_string(arena.string_value.get(v))))
                        {
                            do_filter_default = false;
                            break;
                        }
                    }
                }
                let filtered: Vec<u32> = values
                    .iter()
                    .copied()
                    .filter(|&val| {
                        let typ = arena.data_types.get(val);
                        if typ == EnumToken::WhitespaceTokenType || typ == EnumToken::CommentTokenType {
                            return false;
                        }
                        !do_filter_default || !(typ == EnumToken::IdenTokenType && defaults.contains(&&*arena.resolve_string(arena.string_value.get(val))))
                    })
                    .collect();
                if !filtered.is_empty() || !(self.required_count == required_count && required) {
                    values = filtered;
                }
                if values.is_empty() {
                    continue;
                }
                if let Some(mapping) = props.get("mapping") {
                    let constraints = props.get("constraints");
                    let within = match constraints {
                        None => true,
                        Some(c) if !has_key(c, "max") => true,
                        Some(c) => c["mapping"]["max"].as_f64().is_some_and(|max| (values.len() as f64) <= max),
                    };
                    if within {
                        let mut k = values.len();
                        while k > 0 {
                            k -= 1;
                            if arena.data_types.get(values[k]) == EnumToken::IdenTokenType {
                                let key = arena.resolve_string(arena.string_value.get(values[k]));
                                if let Some(replacement) = mapping.get(&*key) {
                                    let parsed = self.parse(arena, replacement.as_str().unwrap_or(""));
                                    values.splice(k..k + 1, parsed);
                                }
                            }
                        }
                    }
                }
                if has_key(props, "prefix") {
                    acc[i].push(config_token(arena, props.get("prefix")));
                } else if !acc[i].is_empty() {
                    acc[i].push(ws(arena));
                }
                let value_separator = non_null(props.get("separator"));
                for (index, &v) in values.iter().enumerate() {
                    if index > 0 {
                        acc[i].push(config_token(arena, value_separator));
                    }
                    let taken = self.take(arena, v);
                    acc[i].push(taken);
                }
            }
        }
        let defaults = str_list(&self.config["default"]);
        let mut values: Vec<u32> = Vec::new();
        for mut curr in acc {
            if !values.is_empty() {
                values.push(config_token(arena, separator));
            }
            if curr.is_empty() && !defaults.is_empty() {
                for (index, t) in self.parse(arena, self.initial()).into_iter().enumerate() {
                    if index > 0 {
                        curr.push(ws(arena));
                    }
                    curr.push(t);
                }
            }
            values.extend(curr);
        }
        if let Some(mapping) = non_null(self.config.get("mapping")) {
            thread_local! {
                static OPTIONS: ParserOptions = ParserOptions { remove_comments: Some(true), minify: Some(true), ..Default::default() };
            }
            let val: String = OPTIONS.with(|o| values.iter().map(|&t| render_value(arena, t, o)).collect());
            if let Some(replacement) = mapping.get(&val) {
                let typ = if val.starts_with('"') || val.starts_with('\'') { EnumToken::StringTokenType } else { EnumToken::IdenTokenType };
                values = vec![arena.create_token(typ, TokenValue::Str(replacement.as_str().unwrap_or("")), None)];
            }
        }
        if !self.exact && values.len() == 1 && arena.string_value.get(values[0]) != 0 {
            let lower = arena.resolve_string(arena.lower_string_id(arena.string_value.get(values[0])));
            if defaults.contains(&lower.as_str()) && self.initial() != &*lower {
                values = self.parse(arena, self.initial());
            }
        }
        values
    }

    /// detach a token from its declaration: tokens are cloned when they are still attached to a declaration
    pub fn take(&mut self, arena: &AstArena, token: u32) -> u32 {
        if arena.parents.get(token) == 0 {
            return token;
        }
        let clone = arena.clone_node_deep(token, true, None);
        if let Some(name) = self.property_names.get(&token).cloned() {
            self.property_names.insert(clone, name);
        }
        clone
    }

    fn match_types(&mut self, arena: &AstArena, declaration: u32) {
        let patterns = self.pattern.clone();
        let mut declaration_values = arena.tokens(declaration);
        let mut values = declaration_values.clone();
        // insertion ordered: the remaining count of each pattern
        let mut map: JsMap<f64> = JsMap::new();
        for pattern in patterns.iter() {
            let mut j: isize = 0;
            while (j as usize) < values.len() {
                if !map.has(pattern) {
                    let max = self.config["properties"].get(&**pattern).and_then(|p| p.get("constraints")).and_then(|c| c.get("mapping")).and_then(|m| m.get("max"));
                    map.set(SharedStr::from_static(pattern), non_null(max).and_then(|m| m.as_f64()).unwrap_or(1.0));
                }
                let count = *map.get(pattern).unwrap();
                if count > 0.0 && match_type(arena, values[j as usize], self.props(pattern)) {
                    self.property_names.insert(values[j as usize], *pattern);
                    map.set(SharedStr::from_static(pattern), count - 1.0);
                    values.remove(j as usize);
                    j -= 1;
                }
                j += 1;
            }
        }
        if let Some(set) = non_null(self.config.get("set")).and_then(|s| s.as_object()) {
            let mut modified = false;
            for (key, val) in set {
                if !map.has(key) {
                    continue;
                }
                for v in str_list(val) {
                    // missing
                    if map.get(v) == Some(&1.0) {
                        let mut i = declaration_values.len();
                        while i > 0 {
                            i -= 1;
                            if self.property_names.get(&declaration_values[i]).copied() == Some(key.as_str()) {
                                let clone = arena.clone_node_deep(declaration_values[i], true, None);
                                self.property_names.insert(clone, v);
                                declaration_values.splice(i..i, [clone, arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None)]);
                                modified = true;
                            }
                        }
                    }
                }
            }
            if modified {
                arena.set_token_list(declaration, &declaration_values);
            }
        }
    }

    /// remove the default values of a shorthand declaration (the `removeDefaults()` closure of the iterator)
    fn remove_defaults_of(&mut self, arena: &AstArena, declaration: u32, cache: &mut HashMap<u32, String>) -> u32 {
        let sep = non_null(self.config.get("separator"));
        let typ = match sep {
            None => EnumToken::CommaTokenType,
            Some(s) => config_type(s),
        };
        let separator: &str = match sep {
            None => ",",
            Some(s) => s.get("val").and_then(|v| v.as_str()).unwrap_or(""),
        };
        self.match_types(arena, declaration);
        let mut map: JsMap<TokenMap> = JsMap::new();
        let mut value: Vec<u32> = Vec::new();
        let mut values: Vec<Vec<u32>> = Vec::new();
        for t in arena.token_iter(declaration) {
            let rendered = cache.entry(t).or_insert_with(|| render_value_minified(arena, t)).clone();
            if arena.data_types.get(t) == typ && separator == rendered {
                self.remove_defaults(arena, &map, &mut value);
                values.push(std::mem::take(&mut value));
                map.clear();
                continue;
            }
            value.push(t);
            if let Some(property_name) = self.property_names.get(&t).cloned() {
                match map.get_mut(&property_name) {
                    None => map.set(property_name, TokenMap { t: vec![t], value: vec![rendered] }),
                    Some(v) => {
                        v.t.push(t);
                        v.value.push(rendered);
                    }
                }
            }
        }
        self.remove_defaults(arena, &map, &mut value);
        values.push(value);
        let mut result: Vec<u32> = Vec::new();
        for curr in values {
            if sep.is_some() && !result.is_empty() {
                result.push(config_token(arena, sep));
            }
            for cr in curr {
                if arena.data_types.get(cr) == EnumToken::WhitespaceTokenType && result.last().is_some_and(|&l| arena.data_types.get(l) == EnumToken::WhitespaceTokenType) {
                    continue;
                }
                result.push(cr);
            }
        }
        while result.last().is_some_and(|&l| arena.data_types.get(l) == EnumToken::WhitespaceTokenType) {
            result.pop();
        }
        while result.first().is_some_and(|&f| arena.data_types.get(f) == EnumToken::WhitespaceTokenType) {
            result.remove(0);
        }
        arena.set_token_list(declaration, &result);
        declaration
    }

    fn remove_defaults(&self, arena: &AstArena, map: &JsMap<TokenMap>, value: &mut Vec<u32>) {
        let shorthand_defaults = str_list(&self.config["default"]);
        for (key, val) in map.iter() {
            let Some(config) = non_null(self.config["properties"].get(key)) else {
                continue;
            };
            let v = val.value.join(" ");
            let defaults = str_list(&config["default"]);
            if !(defaults.contains(&v.as_str()) || (value.len() == 1 && shorthand_defaults.contains(&v.as_str()))) {
                continue;
            }
            let prefix = non_null(config.get("prefix"));
            // `for (const token of value)` while the array is modified: the iterator index moves on
            let mut idx = 0usize;
            while idx < value.len() {
                let token = value[idx];
                if val.t.contains(&token) {
                    let mut index = value.iter().position(|&x| x == token).unwrap();
                    value.remove(index);
                    if prefix.is_some() {
                        while index > 0 {
                            index -= 1;
                            if arena.data_types.get(value[index]) == EnumToken::WhitespaceTokenType {
                                continue;
                            }
                            if match_config_token(arena, value[index], prefix) {
                                value.remove(index);
                                break;
                            }
                        }
                    }
                }
                idx += 1;
            }
        }
    }
}

/// `renderValue(arena, token)` with the default options
fn render_value_plain(arena: &AstArena, token: u32) -> String {
    crate::printer::render::render_value_default(arena, token)
}

/// `renderValue(arena, token, { minify: true })`
fn render_value_minified(arena: &AstArena, token: u32) -> String {
    thread_local! {
        static OPTIONS: ParserOptions = ParserOptions { minify: Some(true), ..Default::default() };
    }
    OPTIONS.with(|o| render_value(arena, token, o))
}
