//! Port of `src/parser/declaration/list.ts`.

use super::map::PropertyMap;
use super::set::PropertySet;
use super::{flatten, has_key, DeclEntry, JsMap};
use crate::ast::arena::{AstArena, TokenValue};
use crate::ast::cache::StructuralMemo;
use crate::ast::types::{EnumAstNodeStatus, EnumToken, Features};
use crate::options::{ParserOptions, RemoveDuplicateDeclarations};
use crate::parser::parse::parse_string;
use crate::parser::utils::config::{config_index, ConfigIndex};
use crate::parser::utils::text::{equals_ignore_case, lowercase};
use crate::validation::config::get_parsed_syntax;
use crate::validation::match_::{is_valid_declaration_value, Syntax};
use crate::validation::parser::typedef::ValidationSyntaxGroupEnum;
use serde_json::Value;
use std::cell::RefCell;
use crate::utils::fx::{HashMap, HashSet};
use std::borrow::Cow;
use std::rc::Rc;
use crate::ast::strings::{SharedStr, StringFlag};

/// the declarations computed by a shorthand from declarations with the same structure: None when the declarations are
/// kept as they are written. otherwise, for each declaration of the result: `-(index + 1)` for a declaration that is
/// kept (its index in the declarations), the id of a detached template for a new declaration (cloned for each use). the
/// node ids are positive
pub type ComputedDeclarations = Option<Vec<i64>>;

/// results shared by the property lists that use the same arena (a memo of the arena, see
/// [`ArenaMemos`](crate::ast::cache::ArenaMemos)): the keys of the declarations that are not merged by name (identical
/// declarations have the same key), the tokens of the default values (each value is parsed once, the tokens are
/// cloned) and the declarations computed by the shorthands
pub struct DeclarationMemo {
    /// key by structure. same equality as the structural signature
    keys: StructuralMemo<Rc<str>>,
    /// parsed values: detached tokens that are cloned, never attached to the tree
    parsed: HashMap<String, Vec<u32>>,
    /// exact structural slots (0 and -0 are distinct), see [`DeclarationMemo::shape`]
    shapes: StructuralMemo<bool>,
    /// the declarations computed by the shorthands, by shorthand and structure of the declarations, see
    /// [`DeclarationMemo::computed`]
    results: HashMap<String, ComputedDeclarations>,
}

impl Default for DeclarationMemo {
    fn default() -> Self {
        Self {
            keys: StructuralMemo::new(true),
            parsed: HashMap::default(),
            shapes: StructuralMemo::new(false),
            results: HashMap::default(),
        }
    }
}

impl DeclarationMemo {
    /// tokens of a value, parsed once: the tokens are shared, they are cloned when they are attached
    pub fn template(&mut self, arena: &AstArena, value: &str) -> Vec<u32> {
        self.parsed.entry(value.to_string()).or_insert_with(|| parse_string(arena, value)).clone()
    }

    /// tokens of a value: the value is parsed once, the tokens are cloned
    pub fn parse(&mut self, arena: &AstArena, value: &str) -> Vec<u32> {
        let template = self.parsed.entry(value.to_string()).or_insert_with(|| parse_string(arena, value));
        template.iter().map(|&t| arena.clone_node_deep(t, true, None)).collect()
    }

    /// the exact structural slot of a node (type, name, values, tokens and children): identical nodes have the same
    /// slot. unlike [`DeclarationMemo::key`], 0 and -0 are distinct
    pub fn shape(&mut self, arena: &AstArena, node: u32) -> usize {
        let slot = self.shapes.token(arena, node);
        self.shapes.set(slot, true);
        slot
    }

    /// the declarations computed from declarations with the same structure, see [`PropertyMap`]. `key`: the shorthand,
    /// its state and the shapes of the declarations
    pub fn computed(&self, key: &str) -> Option<&ComputedDeclarations> {
        self.results.get(key)
    }

    /// store the declarations computed by a shorthand, see [`DeclarationMemo::computed`]
    pub fn store(&mut self, key: String, result: ComputedDeclarations) {
        self.results.insert(key, result);
    }

    /// unique key of the structure of a node: identical nodes have the same key
    pub fn key(&mut self, arena: &AstArena, node: u32) -> Rc<str> {
        let slot = self.keys.token(arena, node);
        if let Some(key) = self.keys.get(slot) {
            return key.clone();
        }
        // not a property name
        let key: Rc<str> = Rc::from(format!("\0{}", slot));
        self.keys.set(slot, key.clone());
        key
    }
}

/// true if the value of a declaration contains var(), env(), if() or attr()
fn has_wild_card_function(arena: &AstArena, declaration: u32) -> bool {
    arena
        .tokens(declaration)
        .iter()
        // `light-dark()` of generic arguments is matched like var(): `light-dark(var(--a), var(--b))`
        .any(|&t| crate::syntax::constants::is_wild_card_type(arena.data_types.get(t)) || crate::syntax::constants::is_generic_light_dark(arena, t))
}

/// CSS-wide keywords
const CSS_WIDE_KEYWORDS: [&str; 5] = ["inherit", "initial", "unset", "revert", "revert-layer"];

/// true if the value of a declaration is a CSS-wide keyword
fn is_css_wide_keyword(arena: &AstArena, declaration: u32) -> bool {
    let mut token = arena.first_token.get(declaration);
    while token != 0 && arena.data_types.get(token) == EnumToken::WhitespaceTokenType {
        token = arena.next_sibling.get(token);
    }
    if token == 0
        || arena.data_types.get(token) != EnumToken::IdenTokenType
        || !arena.string_flag(arena.string_value.get(token), StringFlag::CssWideKeyword, |value| CSS_WIDE_KEYWORDS.contains(&&*lowercase(value)))
    {
        return false;
    }
    // a well known value of a shorthand with an equivalent value (`mapping`): `flex: initial` is `flex: 0 auto`
    let name = arena.resolve_string(arena.lower_string_id(arena.name.get(declaration)));
    let value = arena.resolve_string(arena.lower_string_id(arena.string_value.get(token)));
    ConfigIndex::get(&config_index().map, &name)
        .get("mapping")
        .and_then(|mapping| mapping.get(&*value))
        .is_none()
}

/// the properties that are not reset by `all`: the custom properties, `direction` and `unicode-bidi`. `composes` is not
/// a property, it is used by CSS modules
///
/// https://drafts.csswg.org/css-cascade/#all-shorthand
const NOT_RESET_BY_ALL: [&str; 3] = ["direction", "unicode-bidi", "composes"];

/// the longhands set by a property: the longhands of a standard shorthand (see `longhands` in properties.json), or the
/// property. the names are lowercased, except the names of the custom properties
fn longhands_of(name: &str) -> Vec<Cow<'static, str>> {
    if name.starts_with("--") {
        return vec![Cow::Owned(name.to_string())];
    }
    let property = lowercase(name);
    match config_index().longhands.get(&*property) {
        Some(longhands) => longhands.iter().map(|&l| Cow::Borrowed(l)).collect(),
        None => vec![Cow::Owned(property.into_owned())],
    }
}

/// the group of declarations of a property: the shorthand of a set (`margin` for `margin-top`), the shorthand of a map
/// (`outline` for `outline-color`), or the parent shorthand of a shorthand that is merged into another one (`grid-area`
/// for `grid-row`). None when the property is not merged with other properties. `name`: the lowercase name of the
/// property
fn group_of(name: &str) -> Option<&'static str> {
    // computed once, see `ConfigIndex::groups`
    config_index().groups.get(name).copied()
}

thread_local! {
    /// the keys of the groups of `!important` declarations, by group: the groups are the names of the configuration
    static IMPORTANT_KEYS: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::default());
    /// the properties whose last valid declaration is found by [`PropertyList::remove_overridden`], see
    /// [`OverriddenStates`]: the buffers are not cleared between the calls
    static OVERRIDDEN: RefCell<OverriddenStates> = RefCell::new(OverriddenStates::default());
}

/// the properties whose last valid declaration is found by [`PropertyList::remove_overridden`], by lowercase name id
#[derive(Default)]
struct OverriddenStates {
    /// 1 if the declaration is not `!important`, 2 if it is `!important`. a state is set for the call whose generation
    /// is stored in `generations`
    states: Vec<u8>,
    /// the generation of the call that set the state of a property
    generations: Vec<u32>,
    /// the generation of the current call
    generation: u32,
}

/// the key of the group of the `!important` declarations of a group: `!` followed by the group. the keys are created
/// once, the groups are the names of the static configuration
fn important_key(group: &'static str) -> &'static str {
    IMPORTANT_KEYS.with(|keys| *keys.borrow_mut().entry(group).or_insert_with(|| Box::leak(format!("!{}", group).into_boxed_str())))
}

/// a list of declarations: computes the shorthands and removes the duplicate declarations
pub struct PropertyList<'o> {
    options: &'o ParserOptions,
    declarations: JsMap<DeclEntry>,
    memo: Rc<RefCell<DeclarationMemo>>,
    /// syntaxes of the descriptors of the at-rule that contains the declarations (`result` in `@function`)
    descriptors: Option<Rc<HashMap<String, Rc<Vec<Syntax>>>>>,
    /// the number of closed groups, by group key, see [`PropertyList::close`]. the group keys are static: the names of
    /// the configuration, see [`important_key`]
    generations: HashMap<&'static str, usize>,
    /// a group of `!important` declarations is created
    has_important: bool,
    /// the groups whose shorthand is closed by a declaration: the shorthand resets the property of the declaration
    /// without setting it, the groups that follow it are closed, see [`PropertyMap::close`]
    closed: Option<HashSet<&'static str>>,
    /// the positions of the closed groups and of the declarations that are not merged, by group key: they are
    /// overridden by the declarations of the group that follow them
    previous: HashMap<&'static str, Vec<SharedStr>>,
    /// the declarations are the properties of a style rule: `all` resets the properties of the declarations that
    /// precede it (see [`PropertyList::reset_all`]), an `!important` declaration overrides the declarations that follow
    /// it and set the same properties (see [`PropertyList::is_overridden_by_important`])
    style_declarations: bool,
    /// an `!important` `all` declaration is added: it overrides the declarations that follow it and are not
    /// `!important`, see [`PropertyList::is_reset_by_all`]
    important_all: bool,
    /// the longhands set by the `!important` declarations, see [`PropertyList::is_overridden_by_important`]
    important_longhands: Option<HashSet<Cow<'static, str>>>,
}

impl<'o> PropertyList<'o> {
    /// `style_declarations`: the declarations are the properties of a style rule: `all` discards the declarations that
    /// precede it, an `!important` declaration discards the declarations that follow it and set the same properties.
    /// false for the descriptors of an at-rule (`@font-face`, `@page`) and the keyframes
    pub fn new(
        options: &'o ParserOptions,
        memo: Option<Rc<RefCell<DeclarationMemo>>>,
        descriptors: Option<Rc<HashMap<String, Rc<Vec<Syntax>>>>>,
        style_declarations: bool,
    ) -> Self {
        Self {
            options,
            declarations: JsMap::new(),
            memo: memo.unwrap_or_default(),
            descriptors,
            generations: HashMap::default(),
            has_important: false,
            closed: None,
            previous: HashMap::default(),
            style_declarations,
            important_all: false,
            important_longhands: None,
        }
    }

    /// close the group of a declaration that is not merged (a declaration that is not valid, or whose duplicates are
    /// preserved): the declarations of the group that follow it are not merged with the declarations that precede it,
    /// they are not moved before it. `transition: opacity 1s; transition: foo(1) 2s; transition: color 3s` was
    /// `transition: color 3s; transition: foo(1) 2s`, the declaration that is not valid for the validator was last
    fn close_group_of(&mut self, name: &str) {
        let Some(group) = group_of(&lowercase(name)) else {
            return;
        };
        self.close(group);
        if self.has_important {
            self.close(important_key(group));
        }
    }

    /// close a group of declarations: the declarations that follow are not merged with the declarations that precede.
    /// the declarations of the closed group are still merged together, at their position
    ///
    /// `border-block-end-color: red; border: 0; border-block-end-width: 1px`: `border-block-end-width` is not moved
    /// before `border`, `border` would override it
    fn close(&mut self, key: &'static str) {
        let position = self.position(key);
        if !self.declarations.has(&position) {
            return;
        }
        // the group keeps its position, the declarations that follow are merged into a new group
        *self.generations.entry(key).or_insert(0) += 1;
        self.set_previous(key, position);
    }

    /// the position of the open group with a key: the key, followed by the number of closed groups with the key
    fn position(&self, key: &'static str) -> SharedStr {
        match self.generations.get(key) {
            None => SharedStr::from_static(key),
            Some(generation) => SharedStr::from(format!("{}\x01{}", key, generation)),
        }
    }

    /// save the position of a closed group or of a declaration that is not merged
    fn set_previous(&mut self, key: &'static str, position: SharedStr) {
        self.previous.entry(key).or_default().push(position);
    }

    /// remove the declarations that are overridden by a declaration of a group: the declarations with the same name, or
    /// every declaration when the declaration is the shorthand of the group
    fn override_previous(&mut self, arena: &AstArena, key: &str, name: &str, shorthand: bool) {
        let Some(positions) = self.previous.get(key) else {
            return;
        };
        for position in positions {
            let Some(value) = self.declarations.get(position) else {
                continue;
            };
            match value {
                DeclEntry::Node(node) => {
                    if shorthand || arena.with_string(arena.name.get(*node), |n| n == name) {
                        self.declarations.delete(position);
                    }
                }
                _ if shorthand => {
                    self.declarations.delete(position);
                }
                DeclEntry::Set(set) => {
                    set.borrow_mut().declarations.delete(name);
                }
                DeclEntry::Map(map) => {
                    let mut map = map.borrow_mut();
                    if matches!(map.declarations.get(name), Some(DeclEntry::Node(_))) {
                        map.declarations.delete(name);
                    }
                }
            }
        }
        if shorthand {
            self.previous.remove(key);
        }
    }

    fn key(&self, arena: &AstArena, node: u32) -> Rc<str> {
        self.memo.borrow_mut().key(arena, node)
    }

    /// the duplicate declarations are removed: `Features::REMOVE_DUPLICATE_DECLARATIONS`, the deprecated boolean value
    /// of the option `removeDuplicateDeclarations` is read when it is set
    fn removes_duplicates(&self) -> bool {
        match &self.options.remove_duplicate_declarations {
            Some(RemoveDuplicateDeclarations::Bool(value)) => *value,
            _ => self.options.has_feature(Features::REMOVE_DUPLICATE_DECLARATIONS),
        }
    }

    /// the duplicate declarations of the property are kept: the duplicates are not removed, or the property is listed
    /// in the option `preserveDeclarations` or `removeDuplicateDeclarations` (a string or an array of strings)
    fn preserves_duplicates(&self, name: &str) -> bool {
        if !self.removes_duplicates() {
            return true;
        }
        if self.options.preserve_declarations.as_ref().is_some_and(|names| names.iter().any(|n| n == name)) {
            return true;
        }
        match &self.options.remove_duplicate_declarations {
            Some(RemoveDuplicateDeclarations::Names(names)) => names.iter().any(|n| n == name),
            _ => false,
        }
    }

    /// add a declaration
    pub fn add_declaration(&mut self, arena: &AstArena, declaration: u32) -> &mut Self {
        if arena.data_types.get(declaration) != EnumToken::DeclarationNodeType {
            let key = self.key(arena, declaration);
            self.declarations.set(key, DeclEntry::Node(declaration));
            return self;
        }
        // the interned name, shared: no copy
        let name: SharedStr = arena.resolve_string(arena.name.get(declaration));
        let index = config_index();
        let important = arena.flags.get(declaration) & EnumAstNodeStatus::ImportantDeclaration != 0;
        // the overridden declarations are removed: without Features::REMOVE_DUPLICATE_DECLARATIONS every declaration is
        // preserved
        let removes_overridden = self.style_declarations && self.removes_duplicates();
        // an `!important` `all` overrides the declarations that follow it and are not `!important`, the declarations
        // preserved by the option `removeDuplicateDeclarations` included: `all: unset !important; color: red` is
        // `all: unset!important`
        if removes_overridden && self.important_all && !important && self.is_reset_by_all(arena, declaration, &name, true) {
            return self;
        }
        // the declaration sets or resets the longhands of groups: the declarations that follow it are not merged with
        // the declarations that precede it. `border-block-end-color: red; border: 0; border-block-end-width: 1px`
        if let Some(groups) = index.closed_by.get(&*lowercase(&name)) {
            for &group in groups {
                self.close(group);
                if self.has_important {
                    self.close(important_key(group));
                }
            }
            // the declaration closes the shorthand of groups: the shorthand is not constructed from the longhands that
            // follow it, it would reset the declaration. `border-image: url(a.png); border-width: 1px; border-style:
            // solid; border-color: red` is not `border-image: url(a.png); border: 1px solid red`. the properties that
            // close a shorthand set or reset a longhand of its group: they are looked up when the declaration closes
            // groups, the other declarations are not looked up
            if let Some(closes) = index.resets.get(&*lowercase(&name)) {
                for &group in closes {
                    self.closed.get_or_insert_with(HashSet::default).insert(group);
                }
            }
        }
        let flags = arena.flags.get(declaration);
        // @function / result
        if flags & EnumAstNodeStatus::Unknown != 0 && equals_ignore_case("result", &name) {
            self.declarations.set(name, DeclEntry::Node(declaration));
            return self;
        }
        // `all` resets every property, except the custom properties, `direction` and `unicode-bidi`: the declarations
        // that precede it are discarded, the declarations preserved by the option `removeDuplicateDeclarations`
        // included. `color: red; margin: 0; all: unset; width: 1px` is `all: unset; width: 1px`
        if removes_overridden
            && equals_ignore_case("all", &name)
            && flags & (EnumAstNodeStatus::Invalid | EnumAstNodeStatus::Unknown | EnumAstNodeStatus::ValidationFailed) == 0
            && self.validate(arena, declaration, &name)
        {
            self.reset_all(arena, declaration);
        }
        let flags = arena.flags.get(declaration);
        let keep_duplicates = self.preserves_duplicates(&name);
        if flags & (EnumAstNodeStatus::Invalid | EnumAstNodeStatus::Unknown | EnumAstNodeStatus::ValidationFailed) != 0
            || equals_ignore_case("composes", &name)
            // a preserved declaration is not removed: the declarations inserted by the syntax lowering
            || flags & EnumAstNodeStatus::Preserve != 0
            || keep_duplicates
        {
            let key = self.key(arena, declaration);
            self.declarations.delete(&key);
            self.close_group_of(&name);
            self.declarations.set(key, DeclEntry::Node(declaration));
            return self;
        }
        // the deprecated option computeShorthand is read when the flags are not set
        if match self.options.features {
            None => self.options.compute_shorthand == Some(false),
            Some(features) => features & crate::ast::types::Features::COMPUTE_SHORTHAND == 0,
        } {
            self.declarations.delete(&name);
            self.declarations.set(name, DeclEntry::Node(declaration));
            return self;
        }
        // do not compute shorthand for invalid declarations
        if !self.validate(arena, declaration, &name) {
            self.close_group_of(&name);
            self.set_by_key_no_delete(arena, declaration);
            return self;
        }
        // a declaration is overridden by the `!important` declarations that precede it when they set every property it
        // sets: `margin: 0 !important; margin-top: 1px` is `margin: 0!important`
        if removes_overridden {
            if important {
                self.important_longhands.get_or_insert_with(HashSet::default).extend(longhands_of(&name));
            } else if self.is_overridden_by_important(&name) {
                return self;
            }
        }
        let property_name = name.clone();
        // the definition of the property in a set (`margin-top`, `border-top-width`), or in a map (`outline-color`)
        let definition: Option<&'static Value> = index.properties.get(&*property_name).copied().filter(|v| !v.is_null());
        let mapping: Option<&'static Value> = if definition.is_none() { index.map.get(&*property_name).copied().filter(|v| !v.is_null()) } else { None };
        let (short_hand_type, shorthand): (&str, Option<&'static Value>) = if let Some(p) = definition {
            if has_key(p, "map") {
                ("map", p.get("map"))
            } else {
                ("set", p.get("shorthand"))
            }
        } else if let Some(m) = mapping {
            ("map", m.get("shorthand"))
        } else if let Some(p) = index.property.get(&*property_name) {
            ("single", Some(*p))
        } else {
            ("", None)
        };
        let merged = short_hand_type == "map" || short_hand_type == "set";
        let shorthand_name: Option<&'static str> = if merged { shorthand.and_then(|s| s.as_str()) } else { None };
        if let Some(shorthand_name) = shorthand_name {
            // the parent shorthand of a shorthand that is merged into another one: `grid-row` is merged into `grid-area`
            let map_name: Option<&'static str> = mapping.and_then(|m| m.get("map")).and_then(|m| m.as_str()).filter(|m| *m != shorthand_name);
            // the group of the declaration. the !important declarations are merged together
            let group: &'static str = map_name.unwrap_or(shorthand_name);
            let base: &'static str = if important { important_key(group) } else { group };
            // the position of the open group
            let key = self.position(base);
            // a declaration that is not !important is overridden by an !important declaration with the same name
            if !important && self.has_important {
                let overridden = match self.declarations.get(&self.position(important_key(group))) {
                    Some(DeclEntry::Set(set)) => set.borrow().declarations.has(&name),
                    Some(DeclEntry::Map(map)) => matches!(map.borrow().declarations.get(&name), Some(DeclEntry::Node(_))),
                    _ => false,
                };
                if overridden {
                    return self;
                }
            }
            // the declarations of the closed groups and the declarations that are not merged are overridden
            self.override_previous(arena, base, &name, *name == *group);
            // a shorthand of the properties of the group, with the syntax of the shorthand of the group:
            // `border-block-start` in `border-block`
            let side = *name != *group
                && mapping.and_then(|m| m.get("shorthand")).and_then(|s| s.as_str()) == Some(group)
                && !has_key(&ConfigIndex::get(&index.map, group)["properties"], &name);
            // a CSS-wide keyword, or a shorthand that contains var(), env() or if(), is not merged: the declarations that
            // follow it are not merged with the declarations that precede it. `background: var(--bg); background-clip: text`
            if ((shorthand_name == &*name || side) && has_wild_card_function(arena, declaration)) || is_css_wide_keyword(arena, declaration) {
                if *name == *group {
                    // the shorthand overrides the declarations of the group
                    self.declarations.delete(&key);
                } else {
                    self.close(base);
                }
                let memo_key = self.key(arena, declaration);
                self.declarations.delete(&memo_key);
                self.declarations.set(memo_key.clone(), DeclEntry::Node(declaration));
                self.set_previous(base, SharedStr::from(memo_key));
                return self;
            }
            if important {
                self.has_important = true;
                // merged without !important, see iterate()
                let mut tokens: Vec<u32> = arena.tokens(declaration).into_iter().filter(|&t| arena.data_types.get(t) != EnumToken::ImportantTokenType).collect();
                while tokens.last().is_some_and(|&t| arena.data_types.get(t) == EnumToken::WhitespaceTokenType) {
                    tokens.pop();
                }
                arena.set_token_list(declaration, &tokens);
                arena.flags.set(declaration, arena.flags.get(declaration) & !EnumAstNodeStatus::ImportantDeclaration);
            }
            if short_hand_type == "map" {
                if !self.declarations.has(&key) {
                    let definition = ConfigIndex::get(&index.map, group);
                    // the shorthand is computed with the grammar of its definition, see PropertyMap
                    let mut map = PropertyMap::new(definition, Some(self.memo.clone()));
                    map.minify = self.options.minify == Some(true);
                    // a declaration that precedes the group sets a property that the shorthand resets without setting it:
                    // `font-kerning: none; font-size: 12px; font-family: serif` is not `font-kerning: none; font: 12px serif`
                    if self.closed.as_ref().is_some_and(|closed| closed.contains(group)) {
                        map.close();
                    }
                    self.declarations.set(key.clone(), DeclEntry::Map(Rc::new(RefCell::new(map))));
                }
                if let Some(DeclEntry::Map(target)) = self.declarations.get(&key).cloned() {
                    // the shorthands merged into the group are added by the group: `grid-row` in `grid-area`
                    target.borrow_mut().add(arena, declaration);
                }
            } else {
                if !self.declarations.has(&key) {
                    let mut set = PropertySet::new(ConfigIndex::get(&index.properties, shorthand_name));
                    set.minify = self.options.minify == Some(true);
                    // a declaration that precedes the group sets a property that the shorthand resets without setting it
                    if self.closed.as_ref().is_some_and(|closed| closed.contains(group)) {
                        set.close();
                    }
                    self.declarations.set(key.clone(), DeclEntry::Set(Rc::new(RefCell::new(set))));
                }
                if let Some(DeclEntry::Set(set)) = self.declarations.get(&key).cloned() {
                    set.borrow_mut().add(arena, declaration);
                }
            }
            return self;
        }
        if let Some(mapping) = shorthand.filter(|s| !s.is_null() && short_hand_type == "single") {
            self.map_values(arena, declaration, mapping);
        }
        // a previous declaration with the same name takes precedence when it is !important and the new one is not
        if let Some(DeclEntry::Node(existing)) = self.declarations.get(&*property_name) {
            if arena.flags.get(*existing) & EnumAstNodeStatus::ImportantDeclaration != 0 && !important {
                return self;
            }
        }
        // the declaration that overrides a declaration with the same name takes its place:
        // `color: red; all: unset; color: blue` the last `color` is not moved before `all`
        self.declarations.delete(&property_name);
        self.declarations.set(property_name, DeclEntry::Node(declaration));
        self
    }

    /// `declarations.set(memo.key(declaration), declaration)`
    fn set_by_key_no_delete(&mut self, arena: &AstArena, declaration: u32) {
        let key = self.key(arena, declaration);
        self.declarations.set(key, DeclEntry::Node(declaration));
    }

    /// map the values of a single property (`mapValues()`)
    fn map_values(&mut self, arena: &AstArena, declaration: u32, mapping: &Value) {
        let declaration_values = arena.tokens(declaration);
        let mut values: Option<Vec<u32>> = None;
        if let Some(patterns_list) = mapping.get("pattern").and_then(|p| p.as_array()) {
            for patterns in patterns_list {
                // insertion ordered set
                let mut set: Vec<u32> = declaration_values
                    .iter()
                    .copied()
                    .filter(|&v| !matches!(arena.data_types.get(v), EnumToken::CommentTokenType | EnumToken::WhitespaceTokenType))
                    .collect();
                let mut val: Vec<u32> = Vec::new();
                for pattern in super::str_list(patterns) {
                    if pattern == "<length>" {
                        // falls through to the default case
                        set.retain(|&v| {
                            let matched = arena.data_types.get(v) == EnumToken::LengthTokenType
                                || (arena.data_types.get(v) == EnumToken::NumberTokenType && arena.numeric_value.get(v) == 0.0);
                            if matched {
                                val.push(v);
                            }
                            !matched
                        });
                    }
                    set.retain(|&v| {
                        if arena.data_types.get(v) != EnumToken::IdenTokenType {
                            return true;
                        }
                        let value = arena.resolve_string(arena.lower_string_id(arena.string_value.get(v)));
                        let matched = value == pattern || delimited_match(&value, pattern);
                        if matched {
                            val.push(v);
                        }
                        !matched
                    });
                }
                if set.is_empty() {
                    let mut list: Vec<u32> = Vec::new();
                    for curr in val {
                        if !list.is_empty() {
                            list.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                        }
                        list.push(curr);
                    }
                    values = Some(list);
                    break;
                }
            }
        }
        for &val in &declaration_values {
            if arena.data_types.get(val) == EnumToken::IdenTokenType {
                let name = arena.resolve_string(arena.lower_string_id(arena.string_value.get(val)));
                if let Some(m) = mapping.get("mapping").and_then(|m| m.get(&*name)).filter(|m| !m.is_null()) {
                    let typ = m.get("typ").and_then(|t| t.as_str()).and_then(EnumToken::value).unwrap_or(0);
                    let v = m.get("val");
                    let value = match v {
                        Some(Value::String(s)) => TokenValue::Str(s),
                        Some(Value::Number(n)) => TokenValue::Num(n.as_f64().unwrap_or(0.0)),
                        _ => TokenValue::None,
                    };
                    arena.reset_token(val, typ, value, None);
                }
            } else if arena.data_types.get(val) == EnumToken::LengthTokenType {
                // a length whose unit has the meaning of another type: `stroke-width: 2px` is `stroke-width: 2`
                if let Some(units) = mapping.get("units").filter(|u| !u.is_null()) {
                    let unit = arena.resolve_string(arena.lower_string_id(arena.unit.get(val)));
                    if let Some(typ) = units.get(&*unit).filter(|u| !u.is_null()).and_then(|u| u.get("typ")).and_then(|t| t.as_str()).and_then(EnumToken::value) {
                        arena.reset_token(val, typ, TokenValue::Num(arena.numeric_value.get(val)), None);
                    }
                }
            }
        }
        if let Some(values) = values {
            arena.set_token_list(declaration, &values);
        }
    }

    /// the declarations of the list, the shorthands computed (`[Symbol.iterator]()`). `none` is minified into `0` in the
    /// declarations of a style rule, see [`PropertyList::minify_none`]
    pub fn iterate(&mut self, arena: &AstArena) -> Vec<u32> {
        let nodes = self.values(arena);
        if self.style_declarations {
            self.minify_none(arena, &nodes);
        }
        nodes
    }

    /// minify `none` into `0` in the shorthands of a width, a style and a color (`border-top: none` is
    /// `border-top: 0`): the shorthand accepts `none` and its width accepts `0`, a border, an outline or a column rule
    /// whose style is `none` is not drawn. `none` is kept when a declaration that sets the style overrides it: a
    /// declaration that follows it, or an `!important` declaration that precedes it when it is not `!important`. the
    /// width would be used: `border-style: solid !important; border: none` has a medium border, `border: 0` has none
    fn minify_none(&self, arena: &AstArena, nodes: &[u32]) {
        let zero = &config_index().zero;
        for (i, &node) in nodes.iter().enumerate() {
            if arena.data_types.get(node) != EnumToken::DeclarationNodeType {
                continue;
            }
            let Some(setters) = arena.with_string(arena.name.get(node), |name| zero.get(&*lowercase(name))) else {
                continue;
            };
            // the value is `none`
            let mut none = 0u32;
            for token in arena.tokens(node) {
                let typ = arena.data_types.get(token);
                if typ == EnumToken::WhitespaceTokenType || typ == EnumToken::ImportantTokenType {
                    continue;
                }
                // `none` is an identifier, or a constant that matches `<image>`: `background: none`
                if none != 0
                    || (typ != EnumToken::IdenTokenType && !crate::syntax::constants::is_image_constant(arena, token))
                    || !arena.string_equals_ignore_case(arena.string_value.get(token), "none")
                {
                    none = 0;
                    break;
                }
                none = token;
            }
            if none == 0 {
                continue;
            }
            let important = arena.flags.get(node) & EnumAstNodeStatus::ImportantDeclaration != 0;
            let overridden = nodes.iter().enumerate().any(|(j, &other)| {
                j != i
                    && arena.data_types.get(other) == EnumToken::DeclarationNodeType
                    // a declaration that follows it, an !important declaration that precedes it
                    && (if arena.flags.get(other) & EnumAstNodeStatus::ImportantDeclaration != 0 { !important || j > i } else { !important && j > i })
                    && arena.with_string(arena.name.get(other), |name| setters.contains(&&*lowercase(name)))
            });
            if !overridden {
                let tokens = self.memo.borrow_mut().parse(arena, "0");
                arena.replace_token(none, &tokens);
            }
        }
    }

    /// true if a declaration is overridden by an `all` declaration: every declaration, except the custom properties,
    /// `direction`, `unicode-bidi`, and the `!important` declarations when `all` is not `!important`. the declarations
    /// preserved by the option `removeDuplicateDeclarations` are overridden
    fn is_reset_by_all(&self, arena: &AstArena, declaration: u32, name: &str, important: bool) -> bool {
        if !important && arena.flags.get(declaration) & EnumAstNodeStatus::ImportantDeclaration != 0 {
            return false;
        }
        let property = lowercase(name);
        !property.starts_with("--") && !NOT_RESET_BY_ALL.contains(&&*property)
    }

    /// true if the `!important` declarations that precede a declaration set every property it sets, see
    /// [`longhands_of`]: `margin: 0 !important; margin-top: 1px`, `border-block: 1px solid !important;
    /// border-block-color: red`
    fn is_overridden_by_important(&self, name: &str) -> bool {
        let Some(important_longhands) = &self.important_longhands else {
            return false;
        };
        longhands_of(name).iter().all(|longhand| important_longhands.contains(longhand))
    }

    /// remove the declarations that are overridden by a valid declaration of the same property that follows them: a
    /// declaration that fails the validation never replaces a valid declaration, a valid declaration replaces every
    /// declaration that precedes it.
    ///
    /// the declarations are visited from the last to the first: the last valid declaration of a property is found
    /// lazily, the declarations that precede it are removed without being validated. the declarations that follow it
    /// are kept, they failed the validation:
    ///
    /// ```css
    /// width: 2px; width: foo(1); width: 1vh; width: bar
    /// ```
    ///
    /// is
    ///
    /// ```css
    /// width: 1vh; width: bar
    /// ```
    ///
    /// an `!important` declaration is removed by a valid `!important` declaration only. an unknown declaration (an
    /// unknown property, an unknown unit) is removed by a valid declaration that follows it, it does not replace the
    /// declarations that precede it. the custom properties (any value is valid) and the properties preserved by the
    /// option `removeDuplicateDeclarations` are not removed
    /// `nodes`: the nodes of a segment of the declarations, in order. the removed declarations are replaced by 0
    pub fn remove_overridden(&self, arena: &AstArena, nodes: &mut [u32]) {
        if !self.style_declarations || !self.removes_duplicates() || nodes.len() < 2 {
            return;
        }

        OVERRIDDEN.with(|cell| {
            let mut overridden = cell.borrow_mut();

            // the states of the previous calls are ignored
            if overridden.generation == u32::MAX {
                // the generations start again
                overridden.generations.fill(0);
                overridden.generation = 0;
            }

            overridden.generation += 1;

            let generation = overridden.generation;

            for i in (0..nodes.len()).rev() {
                let node = nodes[i];
                let flags = arena.flags.get(node);

                // the converted copy of a declaration that contains an hdr color is not removed, it does not override the
                // declarations that precede it, see Features::LOWER_HDR_COLORS
                if arena.data_types.get(node) != EnumToken::DeclarationNodeType || flags & (EnumAstNodeStatus::Invalid | EnumAstNodeStatus::Preserve) != 0 {
                    continue;
                }

                // the name is not created: the lowercase name id is cached
                let id = arena.lower_string_id(arena.name.get(node));

                // a custom property: any value is valid
                if arena.string_code_at(id, 0) == 0x2d && arena.string_code_at(id, 1) == 0x2d {
                    continue;
                }

                let index = id as usize;

                if index >= overridden.states.len() {
                    let size = (index + 1).max(overridden.states.len() * 2).max(1024);

                    overridden.states.resize(size, 0);
                    overridden.generations.resize(size, 0);
                }

                let important = flags & EnumAstNodeStatus::ImportantDeclaration != 0;
                let state = if overridden.generations[index] == generation { overridden.states[index] } else { 0 };

                // overridden: the declaration is not validated
                if state == 2 || (state == 1 && !important) {
                    nodes[i] = 0;
                    continue;
                }

                // an unknown declaration (an unknown property, an unknown unit: `width: 10foo`) is removed by a valid
                // declaration that follows it, it does not replace the declarations that precede it. `composes` (CSS
                // modules) is not validated
                if flags & EnumAstNodeStatus::Unknown != 0 || arena.string_equals(id, "composes") {
                    continue;
                }

                let name = arena.resolve_string(id);

                // the properties preserved by the option are not removed
                if self.preserves_duplicates(&name) {
                    continue;
                }

                // the declarations validated by the parser or by a previous list are not validated again. the result
                // of the validation is kept by the declaration: the list does not validate it again
                if flags & EnumAstNodeStatus::Validated != 0
                    || (flags & EnumAstNodeStatus::ValidationFailed == 0 && self.validate(arena, node, &name))
                {
                    overridden.states[index] = if important { 2 } else { 1 };
                    overridden.generations[index] = generation;
                }
            }
        });
    }

    /// validate a declaration that is not validated by the parser, with the syntax of the property or of the
    /// descriptor. true if the declaration is valid
    fn validate(&self, arena: &AstArena, declaration: u32, name: &str) -> bool {
        if arena.flags.get(declaration) & EnumAstNodeStatus::Unvalidated != 0 {
            let lower = lowercase(name);
            let syntax_rules: Option<Rc<Vec<Syntax>>> =
                self.descriptors.as_ref().and_then(|d| d.get(&*lower).cloned()).or_else(|| get_parsed_syntax(ValidationSyntaxGroupEnum::Declarations, &lower));
            if let Some(rules) = syntax_rules {
                let state = if is_valid_declaration_value(arena, &rules, declaration, self.options) {
                    EnumAstNodeStatus::Validated
                } else {
                    EnumAstNodeStatus::ValidationFailed
                };
                // the state replaces `Unvalidated`: `ValidationFailed`, not `Unvalidated | ValidationFailed`
                arena.flags.set(declaration, (arena.flags.get(declaration) & !EnumAstNodeStatus::Unvalidated) | state);
            }
        }
        arena.flags.get(declaration) & EnumAstNodeStatus::Validated != 0
    }

    /// discard the declarations that are overridden by an `all` declaration, see [`PropertyList::is_reset_by_all`]. the
    /// comments are kept. the groups of declarations that are discarded keep their state: the declarations that follow
    /// `all` are merged as they are when the groups are closed by `all`
    fn reset_all(&mut self, arena: &AstArena, declaration: u32) {
        let important = arena.flags.get(declaration) & EnumAstNodeStatus::ImportantDeclaration != 0;
        let discarded: Vec<SharedStr> = self
            .declarations
            .entries()
            .filter(|(key, value)| match value {
                DeclEntry::Node(node) => {
                    arena.data_types.get(*node) == EnumToken::DeclarationNodeType
                        && self.is_reset_by_all(arena, *node, &arena.resolve_string(arena.name.get(*node)), important)
                }
                // the keys of the groups of `!important` declarations start with `!`, see important_key()
                _ => important || !key.starts_with('!'),
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in &discarded {
            self.declarations.delete(key);
        }
        if important {
            self.important_all = true;
        }
    }

    /// the declarations of the list, the shorthands are expanded into their declarations (`values()`). the
    /// declarations of a group of `!important` declarations are rendered with `!important`
    fn values(&mut self, arena: &AstArena) -> Vec<u32> {
        let mut result: Vec<u32> = Vec::with_capacity(self.declarations.len());
        for (key, entry) in self.declarations.iter() {
            if let DeclEntry::Node(node) = entry {
                result.push(*node);
                continue;
            }
            let important = key.contains('!');
            for declaration in flatten(arena, std::slice::from_ref(entry)) {
                if important && arena.flags.get(declaration) & EnumAstNodeStatus::ImportantDeclaration == 0 {
                    arena.append_token(declaration, arena.create_token(EnumToken::ImportantTokenType, TokenValue::None, None));
                    arena.flags.set(declaration, arena.flags.get(declaration) | EnumAstNodeStatus::ImportantDeclaration);
                }
                result.push(declaration);
            }
        }
        result
    }
}

/// `new RegExp("(^|\\|)" + pattern + "(\\||$)").test(value)`. the pattern is not grouped: `a|b|c` is the alternation
/// of `(^|\|)a`, `b` and `c(\||$)`
fn delimited_match(value: &str, pattern: &str) -> bool {
    let alternatives: Vec<&str> = pattern.split('|').collect();
    let last = alternatives.len() - 1;
    alternatives.iter().enumerate().any(|(i, alt)| {
        let starts = i == 0;
        let ends = i == last;
        value.match_indices(alt).any(|(at, _)| {
            let end = at + alt.len();
            let before = !starts || at == 0 || value.as_bytes()[at - 1] == b'|';
            let after = !ends || end == value.len() || value.as_bytes()[end] == b'|';
            before && after
        }) || (alt.is_empty() && (!starts || !ends || value.is_empty() || value.contains('|')))
    })
}
