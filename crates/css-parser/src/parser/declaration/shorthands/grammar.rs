//! Port of `src/parser/declaration/shorthands/grammar.ts`.

use super::model::{Item, ModelContext, Parsed, ShorthandModel};
use crate::ast::types::EnumToken;
use crate::parser::declaration::str_list;
use crate::parser::utils::config::get_config;
use crate::parser::utils::type_::match_type;
use crate::validation::calc_type::{matches_calc_type, CalcTokens};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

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

/// `value != null`
fn non_null(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

/// `EnumToken[config.typ]`
fn token_type(config: &Value) -> u8 {
    config.get("typ").and_then(|t| t.as_str()).and_then(EnumToken::value).unwrap_or(0)
}

/// the first initial value of a configuration (`default?.[0] ?? ""`)
fn first_default(config: &'static Value) -> &'static str {
    config.get("default").and_then(|d| d.get(0)).and_then(|d| d.as_str()).unwrap_or("")
}

/// the grammar of a shorthand, from its configuration in properties.json (see scripts/shorthand):
///
/// - `pattern`: the longhands, in the order the values are matched
/// - the order of `properties`: the order of the values when the longhands are merged
/// - `separator`: a comma separates the items of a list, `coordinator` (the first longhand of the pattern by default)
///   sets the number of items
/// - `keywords`: a value that is a single keyword of the shorthand is kept as it is written
/// - `default`: the value of an item whose values are the initial values, the shortest first
/// - `set`: the longhands set by another longhand when they are omitted (`background-origin` sets `background-clip`)
/// - `spans`: the start and the end lines of a grid placement, see [`Grammar::spans`]
/// - the properties: `types` and `keywords` match the values, `default` are the initial values (the shortest first),
///   `mapping` folds the values (`repeat no-repeat` is `repeat-x`), `prefix` and `previous` (the value follows `/`),
///   `multiple` (several values), `separator` (a comma separated list of values), `required` and `keepDefault` (the
///   value is written when it is the initial value), `implied` (the value of an omitted value is the value of another
///   longhand when it is a custom identifier), `impliedValue` (the value of an omitted value is the modifier of the
///   `implied` longhand followed by this value), `modifiers` (the keywords that precede a value and are a part of it),
///   `requires` (the keywords a value of a longhand declaration contains to be merged, see `ModelMap`), `reset`
///   (the longhand is reset by the shorthand, its values are not values of the shorthand), `exclusive` (the keywords
///   that are the whole value), `flag` (a keyword that sets the first keyword of the longhand), `before` and `after`
///   (the order of the values), `final` (a value of the last item), `box` (the values of the sides)
/// the configuration of a longhand, read once from the json configuration: the grammar reads it for each token
#[derive(Default)]
struct Longhand {
    keywords: Vec<&'static str>,
    types: Vec<&'static str>,
    modifiers: Option<Vec<&'static str>>,
    exclusive: Option<Vec<&'static str>>,
    prefix: Option<&'static Value>,
    previous: Option<&'static str>,
    flag: Option<&'static str>,
    before: Option<&'static str>,
    after: Option<&'static str>,
    implied: Option<&'static str>,
    implied_value: Option<&'static str>,
    multiple: bool,
    reset: bool,
    is_final: bool,
    required: bool,
    keep_default: bool,
    /// `separator != null`
    separator: bool,
}

impl Longhand {
    fn new(property: &'static Value) -> Self {
        let string = |key: &str| non_null(property.get(key)).and_then(|v| v.as_str());
        let boolean = |key: &str| property.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        Self {
            keywords: str_list(&property["keywords"]),
            types: str_list(&property["types"]),
            modifiers: non_null(property.get("modifiers")).map(str_list),
            exclusive: non_null(property.get("exclusive")).map(str_list),
            prefix: non_null(property.get("prefix")),
            previous: string("previous"),
            flag: string("flag"),
            before: string("before"),
            after: string("after"),
            implied: string("implied"),
            implied_value: string("impliedValue"),
            multiple: boolean("multiple"),
            reset: boolean("reset"),
            is_final: boolean("final"),
            required: boolean("required"),
            keep_default: boolean("keepDefault"),
            separator: non_null(property.get("separator")).is_some(),
        }
    }
}

/// the configuration of a name that is not a longhand of the grammar
static NO_LONGHAND: std::sync::LazyLock<Longhand> = std::sync::LazyLock::new(Longhand::default);

pub struct Grammar {
    pub config: &'static Value,
    /// the configuration of the longhands of the pattern, in the order of the pattern
    longhands: Vec<Longhand>,
    pub pattern: Vec<&'static str>,
    /// the order of the values when the longhands are merged
    pub order: Vec<&'static str>,
    pub list: bool,
    /// the properties that match the values by type only (`{ ...property, keywords: [] }`): boxed, their address is
    /// the key of the cache of `match_type()`
    typed: HashMap<&'static str, Box<Value>>,
    /// the minified initial values, by longhand
    defaults: RefCell<HashMap<&'static str, Rc<[String]>>>,
}

impl Grammar {
    pub fn new(config: &'static Value) -> Self {
        let pattern: Vec<&'static str> = config["pattern"].as_str().unwrap_or("").split(' ').collect();
        let properties = config["properties"].as_object();
        let mut order: Vec<&'static str> =
            properties.into_iter().flatten().map(|(k, _)| k.as_str()).filter(|k| pattern.contains(k)).collect();
        order.extend(pattern.iter().copied().filter(|p| !properties.is_some_and(|o| o.contains_key(*p))));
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
        let longhands = pattern.iter().map(|&name| Longhand::new(&config["properties"][name])).collect();
        Self { config, longhands, pattern, order, list, typed, defaults: RefCell::new(HashMap::new()) }
    }

    /// the configuration of a longhand, read once
    fn longhand(&self, name: &str) -> &Longhand {
        match self.pattern.iter().position(|p| *p == name) {
            Some(index) => &self.longhands[index],
            None => &NO_LONGHAND,
        }
    }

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

    fn flag(&self, name: &str, key: &str) -> bool {
        let longhand = self.longhand(name);
        match key {
            "multiple" => longhand.multiple,
            "reset" => longhand.reset,
            "final" => longhand.is_final,
            "required" => longhand.required,
            "keepDefault" => longhand.keep_default,
            _ => self.property(name).get(key).and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }

    /// a string of the configuration of a longhand (`property.flag`, `property.before`)
    fn str_of(&self, name: &str, key: &str) -> Option<&'static str> {
        let longhand = self.longhand(name);
        match key {
            "flag" => longhand.flag,
            "before" => longhand.before,
            "after" => longhand.after,
            "implied" => longhand.implied,
            "impliedValue" => longhand.implied_value,
            _ => non_null(self.property(name).get(key)).and_then(|v| v.as_str()),
        }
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
        match self.str_of(name, "flag") {
            None => self.keyword(context, name, token),
            Some(flag) => context.keyword(Some(token)).as_deref() == Some(flag),
        }
    }

    /// true if a longhand may match a value once the values of an item are matched: the values of a `reset` longhand
    /// are not values of the shorthand, a value precedes the value of `before` and follows the value of `after`
    fn available(&self, name: &str, values: &Item) -> bool {
        !self.flag(name, "reset")
            && self.str_of(name, "before").is_none_or(|before| !values.has(before))
            && self.str_of(name, "after").is_none_or(|after| values.has(after))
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
        match non_null(property.get("box")) {
            None | Some(Value::Bool(false)) => result,
            Some(_) => self.box_(context, name, result),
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
                    .map(|value| context.render_all(&self.minify(context, name, context.template(value))))
                    .collect();
                let key = self.pattern.iter().copied().find(|p| *p == name).unwrap_or("");
                self.defaults.borrow_mut().insert(key, defaults.clone());
                defaults
            }
        };
        let value = context.render_all(&self.minify(context, name, tokens.to_vec()));
        defaults.contains(&value)
    }

    /// the value of an omitted value: the value of the `implied` longhand when it is a custom identifier, or the
    /// modifier of the `implied` longhand followed by `impliedValue` (`animation-range: entry` is `animation-range:
    /// entry entry 100%`), the initial value otherwise
    fn omitted(&self, context: &ModelContext, name: &str, values: &Item) -> Vec<u32> {
        let implied = self.str_of(name, "implied");
        let source = implied.and_then(|implied| values.get(implied));
        if let Some(implied_value) = self.str_of(name, "impliedValue") {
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
            return context.render_all(&self.minify(context, name, tokens.to_vec()))
                == context.render_all(&self.minify(context, name, self.omitted(context, name, values)));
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

    /// the values of the longhands set by a value of the shorthand, or by an item of a list: a value follows a prefix
    /// (`/`), or is matched with the first longhand of the pattern that is not set and accepts it as a keyword, or by
    /// its type. a longhand of several values accepts the values that follow it. the value of an item whose values are
    /// the initial values (`default`) sets the initial values. None if a value is not matched
    pub fn parse(&self, context: &ModelContext, tokens: &[u32]) -> Option<Parsed> {
        let arena = context.arena;
        let significant = context.significant(tokens);
        let mut values = Item::default();
        let mut order: Vec<&'static str> = Vec::new();
        // the longhands that are omitted between two prefixes: `30 // 1px`
        let mut skipped: Vec<&'static str> = Vec::new();
        let unset = |values: &Item, skipped: &[&'static str], name: &str| !values.has(name) && !skipped.contains(&name);
        // the longhand may match the value
        let free = |values: &Item, skipped: &[&'static str], name: &str| unset(values, skipped, name) && self.available(name, values);
        // the longhand that accepts the values that follow
        let mut open: Option<&'static str> = None;

        // `font-synthesis: none`
        if significant.len() == 1
            && self.config.get("default").and_then(|d| d.get(0)).and_then(|d| d.as_str()).is_some_and(|d| context.render(significant[0]) == d)
        {
            return Some(self.complete(context, values, order));
        }

        for (i, &token) in significant.iter().enumerate() {
            let prefixed = self.pattern.iter().copied().find(|&name| {
                free(&values, &skipped, name)
                    && self.is_prefix(context, name, Some(token))
                    && self.previous(name).is_none_or(|previous| !unset(&values, &skipped, previous))
            });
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
                    Some(name) if non_null(self.property(name).get("separator")).and_then(|s| s.get("typ")).and_then(|t| t.as_str()) == Some("Comma") => {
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
                    || (self.flag(name, "multiple")
                        && !self.pattern.iter().any(|&other| {
                            other != name && free(&values, &skipped, other) && self.prefix(other).is_none() && self.matches(context, other, token)
                        })))
                    && self.accepts(context, name, token)
                {
                    values.get_mut(name).unwrap().push(token);
                    continue;
                }
            }
            open = None;
            let name = self
                .pattern
                .iter()
                .copied()
                .find(|&name| free(&values, &skipped, name) && self.prefix(name).is_none() && self.matches(context, name, token))
                .or_else(|| {
                    self.pattern.iter().copied().find(|&name| {
                        free(&values, &skipped, name)
                            && self.prefix(name).is_none()
                            && self.str_of(name, "flag").is_none()
                            && self.type_(context, name, token)
                    })
                })?;
            let flag = self.str_of(name, "flag");
            // the keyword of a flag sets the first keyword of the longhand: `weight` is `auto`
            values.set(name, if flag.is_none() { vec![token] } else { context.template(self.first_keyword(name)) });
            order.push(name);
            if flag.is_some() {
                continue;
            }
            if self.flag(name, "multiple") || self.longhand(name).separator || self.modifier(context, name, token) {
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
        self.apply_set(&mut values);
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

    fn apply_set(&self, values: &mut Item) {
        for (name, others) in self.set_entries() {
            for other in others {
                if !values.has(other) {
                    if let Some(value) = values.get(name).cloned() {
                        values.set(other, value);
                    }
                }
            }
        }
    }

    /// removeDefaults(): the values of an item without the initial values. the value of a longhand is written when it
    /// is required, when the value that follows a prefix is written (the value of `previous`), when another longhand
    /// would match the value that follows it (the duration of `transition` precedes a delay), or when a longhand of
    /// `set` is not its value. `order`: the order of the values as they are written, None for the order of the
    /// properties. `last`: the item is the last item of the list. returns the tokens, an empty list when every value is
    /// omitted, None if the values are not a value of the shorthand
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
        let item = self.spans(context, item);
        for &name in &self.pattern {
            let property = self.property(name);
            if self.flag(name, "final") && !last {
                if item.has(name) {
                    return None;
                }
                continue;
            }
            let value = self.minify(context, name, item.get(name).cloned().unwrap_or_default());
            // a value of the longhand that is not a value of the shorthand: `font-width: 80%`
            let has_separator = non_null(property.get("separator")).is_some();
            if !value.iter().all(|&token| {
                self.accepts(context, name, token) || (context.arena.data_types.get(token) == EnumToken::CommaTokenType && has_separator)
            }) {
                return None;
            }
            if self.flag(name, "required") || self.flag(name, "keepDefault") || !self.is_omitted(context, name, &value, &item) {
                // the value of a reset longhand is not a value of the shorthand. a flag is the first keyword of the
                // longhand: `font-synthesis-style: oblique-only` is not a value of `font-synthesis`
                if self.flag(name, "reset") || (self.str_of(name, "flag").is_some() && context.render_all(&value) != self.first_keyword(name)) {
                    return None;
                }
                add(&mut written, name);
            }
            values.set(name, value);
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
                let after = self.str_of(name, "after");
                // a longhand that is not matched once the value of `before` is matched does not match the value
                let preceded = |written: &[&'static str], other: &str| {
                    self.str_of(other, "before").is_some_and(|before| written.contains(&before) || Some(before) == after)
                };
                let mut others: Vec<&'static str> = if self.str_of(name, "flag").is_some() {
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
                                                        && self.str_of(other, "flag").is_none()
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
        let sequence: &[&'static str] = match order {
            Some(order) if written.iter().all(|name| order.contains(name)) => order,
            _ => &self.order,
        };
        let mut parts: Vec<Vec<u32>> = Vec::new();
        for &name in sequence {
            if written.contains(&name) {
                // the keyword of a flag: `weight`
                let value = match self.str_of(name, "flag") {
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
        let tokens = context.join(&parts);
        // the minified value sets the same values
        if !tokens.is_empty() {
            let parsed = self.parse(context, &tokens)?;
            for name in values.keys() {
                let value = parsed.values.get(name).cloned().unwrap_or_else(|| self.omitted(context, name, &parsed.values));
                let expected = values.get(name).unwrap();
                if context.render_all(&self.minify(context, name, value.clone())) != context.render_all(expected)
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
pub fn model_of(shorthand: &'static str) -> Rc<ShorthandModel> {
    if let Some(model) = CACHE.with(|c| c.borrow().get(shorthand).cloned()) {
        return model;
    }
    let map = &get_config()["map"];
    let grammar = Grammar::new(&map[shorthand]);
    let mut sides: Vec<(&'static str, Grammar)> = Vec::new();
    for (name, definition) in map.as_object().into_iter().flatten() {
        if name != shorthand
            && definition.get("map").and_then(|m| m.as_str()) == Some(shorthand)
            && non_null(definition.get("pattern")).is_some()
        {
            sides.push((name.as_str(), Grammar::new(definition)));
        }
    }
    let longhands = grammar.pattern.clone();
    let required: Vec<&'static str> = longhands.iter().copied().filter(|name| grammar.flag(name, "required")).collect();
    let coordinator = if grammar.list {
        Some(grammar.config.get("coordinator").and_then(|c| c.as_str()).unwrap_or(longhands[0]))
    } else {
        None
    };
    let model = Rc::new(ShorthandModel {
        shorthand,
        coordinator,
        last: longhands.iter().copied().filter(|name| grammar.flag(name, "final")).collect(),
        required: if required.is_empty() { None } else { Some(required) },
        keywords: str_list(&grammar.config["keywords"]),
        initial: longhands.iter().map(|&name| (name, grammar.default_of(name))).collect(),
        requires: longhands
            .iter()
            .copied()
            .filter_map(|name| non_null(grammar.property(name).get("requires")).map(|requires| (name, str_list(requires))))
            .collect(),
        empty: grammar.empty(),
        sides,
        longhands,
        grammar,
    });
    CACHE.with(|c| c.borrow_mut().insert(shorthand, model.clone()));
    model
}
