//! Port of `src/parser/utils/declaration.ts`.

use super::at_rule_generic::separate_operators;
use crate::ast::arena::{AstArena, StrOrId, TokenField, TokenValue};
use crate::ast::math::expression::build_expression;
use crate::ast::strings::StringFlag;
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken};
use crate::options::ParserOptions;
use crate::parser::utils::text::{equals_ignore_case, lowercase};
use crate::syntax::constants::{
    color_name_to_hex, is_function_def_type, is_substitution_type, non_standard_colors, tokens_func_def_map, tokens_map, trim_token_space,
    DEPRECATED_SYSTEM_COLORS, SYSTEM_COLORS,
};
use crate::syntax::color::utils::validate::{leaf_operand, math_type_at, ColorStatus, MathType};
use crate::syntax::color::utils::color_type::{alias_color_space, is_hdr_color};
use crate::syntax::syntax::{find_unknown_unit, get_color_status, is_color, is_color_name, is_hex_color, is_valid_color, is_white_space, parse_color, renamed_prefixed_properties, renamed_standard_properties};
use crate::types::ErrorDescription;
use crate::validation::config::{get_at_rule_syntax, get_parsed_syntax};
use crate::validation::match_::{match_declaration_syntax, token_location, trim_array, validation_cache, Syntax};
use crate::validation::parser::typedef::{ValidationSyntaxGroupEnum, ValidationTokenEnum};
use crate::validation::parser::types::{ValidationToken, VVal};
use crate::validation::utils::list::split_token_list;
use std::rc::Rc;
use crate::ast::strings::SharedStr;

/// the flags set by the check of the arguments of a color, see [`check_color`]
const COLOR_CHECK_FLAGS: u32 = EnumAstNodeStatus::LegacyColorSyntax | EnumAstNodeStatus::ModernColorSyntax | EnumAstNodeStatus::ValidationFailed;

/// the status of a color whose arguments are checked (see [`get_color_status`]), the flags the check sets on the color
/// and the message of the last error (`ColorCheck`)
#[derive(Clone)]
pub struct ColorCheck {
    /// the result of the check
    pub status: ColorStatus,
    /// the flags of the color node
    pub flags: u32,
    /// the reason why the color is not valid
    pub message: Option<Rc<str>>,
}

/// check a color and its arguments when it is parsed (`checkColor()`), see [`get_color_status`]. the check only depends
/// on the structure of the color (its tokens and the invalid colors it contains): identical colors are checked once per
/// arena (a memo of the validation cache of the arena, see `validation_cache`), the flags of the check are set on the
/// other occurrences. a color already checked (a flag of the check is set) is checked again
pub fn check_color(arena: &AstArena, token: u32) -> ColorCheck {
    let cache = if arena.flags.get(token) & COLOR_CHECK_FLAGS == 0 { validation_cache(arena, true) } else { None };
    let slot = cache.as_ref().map(|cache| cache.borrow_mut().colors.get_or_insert_with(Default::default).token(arena, token));
    if let (Some(cache), Some(slot)) = (&cache, slot) {
        let cached = cache.borrow().colors.as_ref().and_then(|memo| memo.get(slot)).cloned();
        if let Some(check) = cached {
            arena.flags.set(token, arena.flags.get(token) | check.flags);
            return check;
        }
    }
    let mut errors: Vec<ErrorDescription> = Vec::new();
    let status = get_color_status(arena, token, Some(&mut errors), true);
    let check = ColorCheck { status, flags: arena.flags.get(token) & COLOR_CHECK_FLAGS, message: errors.last().map(|e| Rc::from(e.message.as_str())) };
    if let (Some(cache), Some(slot)) = (cache, slot) {
        if let Some(memo) = cache.borrow_mut().colors.as_mut() {
            memo.set(slot, check.clone());
        }
    }
    check
}

/// normalize the whitespace and the dots of a grid template string
fn parse_grid_template(template: &str) -> String {
    let chars: Vec<char> = template.chars().collect();
    let ws = |c: char| is_white_space(c as u32);
    let mut result = String::new();
    let mut buffer = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if ws(c) {
            while i + 1 < chars.len() && ws(chars[i + 1]) {
                i += 1;
            }
            result.push_str(&buffer);
            result.push(' ');
            buffer.clear();
        } else if c == '.' {
            while i + 1 < chars.len() && chars[i + 1] == '.' {
                i += 1;
            }
            if result.chars().last().is_some_and(ws) {
                result.pop();
            }
            result.push_str(&buffer);
            result.push(c);
            buffer.clear();
        } else {
            buffer.push(c);
        }
        i += 1;
    }
    if buffer.is_empty() {
        result
    } else {
        result + &buffer
    }
}

/// parse the color of an identifier or a color token
/// the line names of a grid property: the identifiers between `[` and `]` are a line names token
/// (`EnumToken::LineNamesTokenType`), in the arguments of the functions too (`repeat(2, [a] 1fr)`)
///
/// returns the tokens, with the line names, or None when they are unchanged
fn parse_line_names(arena: &AstArena, tokens: &[u32]) -> Option<Vec<u32>> {
    let mut result: Option<Vec<u32>> = None;
    let mut i = 0;
    loop {
        let list: &[u32] = result.as_deref().unwrap_or(tokens);
        if i >= list.len() {
            break;
        }
        let token = list[i];
        if arena.data_types.get(token) == EnumToken::AttrStartTokenType {
            let mut j = i + 1;
            while j < list.len()
                && matches!(arena.data_types.get(list[j]), EnumToken::IdenTokenType | EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType)
            {
                j += 1;
            }
            if j == list.len() || arena.data_types.get(list[j]) != EnumToken::AttrEndTokenType {
                i += 1;
                continue;
            }
            let names_token = arena.create_token(EnumToken::LineNamesTokenType, TokenValue::None, None);
            arena.set_span(names_token, arena.get_source_id(token), arena.get_span_start(token), arena.get_span_end(list[j]));
            // the identifiers, separated by a whitespace: `[a b]`
            let mut names: Vec<u32> = Vec::new();
            for &k in &list[i + 1..j] {
                if arena.data_types.get(k) == EnumToken::IdenTokenType {
                    if !names.is_empty() {
                        names.push(arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None));
                    }
                    names.push(k);
                }
            }
            arena.set_token_list(names_token, &names);
            let mut values = result.take().unwrap_or_else(|| tokens.to_vec());
            values.splice(i..=j, [names_token]);
            result = Some(values);
            i += 1;
            continue;
        }
        if arena.first_token.get(token) != 0 && arena.data_types.get(token) != EnumToken::LineNamesTokenType {
            let children = arena.tokens(token);
            if let Some(values) = parse_line_names(arena, &children) {
                arena.set_token_list(token, &values);
            }
        }
        i += 1;
    }
    result
}

/// the kind of the arguments of `light-dark()`, see `light_dark_kind()`
#[derive(Clone, Copy, PartialEq, Eq)]
enum LightDarkKind {
    /// an argument is not an image: `light-dark(red, url(a.png))`
    NotImage,
    /// the arguments are generic values (`var()`, `env()`, `attr()`, `--fn()`): the context tells whether it is a color
    /// or an image: `light-dark(var(--a), var(--b))`
    Generic,
    /// the arguments are images (`<light-dark-image>`): `url()`, an image function, `none`, `light-dark()` of images, or
    /// a generic value: `light-dark(var(--a), url(a.png))`
    Image,
}

/// the kind of the arguments of `light-dark()`
fn light_dark_kind(arena: &AstArena, token: u32) -> LightDarkKind {
    let mut count = 0;
    let mut image = false;
    let mut curr = arena.first_token.get(token);
    while curr != 0 {
        match arena.data_types.get(curr) {
            EnumToken::CommaTokenType | EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType => {
                curr = arena.next_sibling.get(curr);
                continue;
            }
            EnumToken::UrlFunctionTokenType | EnumToken::ImageFunctionTokenType | EnumToken::ImageTokenType => image = true,
            EnumToken::IdenTokenType => {
                if !arena.string_equals_ignore_case(arena.string_value.get(curr), "none") {
                    return LightDarkKind::NotImage;
                }
                image = true;
            }
            // `light-dark()` of images: `light-dark(light-dark(url(a.png), none), url(b.png))`
            EnumToken::ColorTokenType => {
                let kind = if arena.color_type.get(curr) == ColorType::LIGHT_DARK { light_dark_kind(arena, curr) } else { LightDarkKind::NotImage };
                if kind == LightDarkKind::NotImage {
                    return kind;
                }
                image |= kind == LightDarkKind::Image;
            }
            EnumToken::WildCardFunctionTokenType | EnumToken::AttrFunctionTokenType | EnumToken::CustomFunctionTokenType => {}
            _ => return LightDarkKind::NotImage,
        }
        count += 1;
        curr = arena.next_sibling.get(curr);
    }
    if count != 2 {
        LightDarkKind::NotImage
    } else if image {
        LightDarkKind::Image
    } else {
        LightDarkKind::Generic
    }
}

/// `light-dark()` is an image: its arguments are images, or generic values where the declaration accepts an image and
/// not a color, see `is_image_context()`
fn is_light_dark_image(arena: &AstArena, token: u32, lower_nam: &str, parent: Option<u32>, is_at_rule: bool, pn: Option<&str>) -> bool {
    let kind = light_dark_kind(arena, token);
    if kind != LightDarkKind::Generic {
        return kind == LightDarkKind::Image;
    }
    if lower_nam.starts_with("--") {
        return false;
    }
    get_declaration_syntax(arena, lower_nam, parent, is_at_rule, pn).is_some_and(|syntax| is_image_context(&syntax))
}

thread_local! {
    /// `none` is the alternative of `<image>` in the syntax of a declaration, by syntax, see `is_none_image_context()`
    static NONE_IMAGE_CONTEXTS: std::cell::RefCell<crate::utils::fx::HashMap<usize, bool>> = std::cell::RefCell::new(Default::default());
}

/// true if `none` is the alternative of `<image>` in the syntax of a declaration (`<bg-image> = <image> | none`), and
/// nowhere else: `background-image`, `mask-image`, `list-style-image`, `border-image-source`, `background`. `none` is a
/// constant that matches `<image>` there. `list-style: none` may be `list-style-type: none`, `content: none` is a keyword
fn is_none_image_context(syntax: &Rc<Vec<Syntax>>) -> bool {
    // the parsed syntaxes are cached: the address identifies the syntax
    let key = Rc::as_ptr(syntax) as usize;
    if let Some(result) = NONE_IMAGE_CONTEXTS.with(|c| c.borrow().get(&key).copied()) {
        return result;
    }
    struct Visitor {
        // `<image> | none` is found
        found: bool,
        // `none` is found elsewhere
        other: bool,
        // the types and the properties that are visited
        visited: std::collections::HashSet<(u8, Rc<str>)>,
    }
    fn visit(v: &mut Visitor, tokens: &[Syntax]) {
        for token in tokens {
            visit_token(v, token);
        }
    }
    fn visit_token(v: &mut Visitor, token: &ValidationToken) {
        if token.typ == ValidationTokenEnum::PipeToken {
            if let Some(alternatives) = &token.chi_list {
                // the alternatives that are a single token
                let single = || alternatives.iter().filter(|a| a.len() == 1).map(|a| &a[0]);
                if single().any(|t| t.typ == ValidationTokenEnum::PropertyType && t.val_str() == "image")
                    && single().any(|t| t.typ == ValidationTokenEnum::Keyword && t.val_str() == "none")
                {
                    v.found = true;
                    // the other alternatives
                    for alternative in alternatives {
                        if !(alternative.len() == 1 && alternative[0].typ == ValidationTokenEnum::Keyword) {
                            visit(v, alternative);
                        }
                    }
                    return;
                }
            }
        }
        if token.typ == ValidationTokenEnum::Keyword && token.val_str() == "none" {
            v.other = true;
            return;
        }
        if token.typ == ValidationTokenEnum::PropertyType || token.typ == ValidationTokenEnum::DeclarationType {
            if let VVal::Str(val) = &token.val {
                if &**val != "image" && v.visited.insert((token.typ, val.clone())) {
                    let group = if token.typ == ValidationTokenEnum::PropertyType { ValidationSyntaxGroupEnum::Syntaxes } else { ValidationSyntaxGroupEnum::Declarations };
                    if let Some(syntax) = get_parsed_syntax(group, val) {
                        visit(v, &syntax);
                    }
                }
            }
        }
        if let VVal::Token(t) = &token.val {
            visit_token(v, t);
        }
        for list in [&token.chi, &token.l, &token.r, &token.prelude].into_iter().flatten() {
            visit(v, list);
        }
        if let Some(lists) = &token.chi_list {
            for list in lists {
                visit(v, list);
            }
        }
    }
    let mut v = Visitor { found: false, other: false, visited: Default::default() };
    visit(&mut v, syntax);
    let result = v.found && !v.other;
    NONE_IMAGE_CONTEXTS.with(|c| c.borrow_mut().insert(key, result));
    result
}

thread_local! {
    /// the syntax of a declaration accepts `<image>` and does not accept `<color>`, by syntax, see `is_image_context()`
    static IMAGE_CONTEXTS: std::cell::RefCell<crate::utils::fx::HashMap<usize, bool>> = std::cell::RefCell::new(Default::default());
}

/// true if the syntax of a declaration accepts `<image>` and does not accept `<color>`: `background-image`,
/// `mask-image`, `list-style-image`. `light-dark(var(--a), var(--b))` is an image there. `background` accepts both: it
/// is a color
fn is_image_context(syntax: &Rc<Vec<Syntax>>) -> bool {
    // the parsed syntaxes are cached: the address identifies the syntax
    let key = Rc::as_ptr(syntax) as usize;
    if let Some(result) = IMAGE_CONTEXTS.with(|c| c.borrow().get(&key).copied()) {
        return result;
    }
    struct Visitor {
        image: bool,
        color: bool,
        // the types and the properties that are visited
        visited: std::collections::HashSet<(u8, Rc<str>)>,
    }
    fn visit(v: &mut Visitor, tokens: &[Syntax]) {
        for token in tokens {
            visit_token(v, token);
        }
    }
    fn visit_token(v: &mut Visitor, token: &ValidationToken) {
        if token.typ == ValidationTokenEnum::PropertyType || token.typ == ValidationTokenEnum::DeclarationType {
            if let VVal::Str(val) = &token.val {
                if token.typ == ValidationTokenEnum::PropertyType && &**val == "image" {
                    v.image = true;
                } else if token.typ == ValidationTokenEnum::PropertyType && &**val == "color" {
                    v.color = true;
                } else if v.visited.insert((token.typ, val.clone())) {
                    let group = if token.typ == ValidationTokenEnum::PropertyType { ValidationSyntaxGroupEnum::Syntaxes } else { ValidationSyntaxGroupEnum::Declarations };
                    if let Some(syntax) = get_parsed_syntax(group, val) {
                        visit(v, &syntax);
                    }
                }
            }
        }
        if let VVal::Token(t) = &token.val {
            visit_token(v, t);
        }
        for list in [&token.chi, &token.l, &token.r, &token.prelude].into_iter().flatten() {
            visit(v, list);
        }
        if let Some(lists) = &token.chi_list {
            for list in lists {
                visit(v, list);
            }
        }
    }
    let mut v = Visitor { image: false, color: false, visited: Default::default() };
    visit(&mut v, syntax);
    let result = v.image && !v.color;
    IMAGE_CONTEXTS.with(|c| c.borrow_mut().insert(key, result));
    result
}

fn parse_color_token(arena: &AstArena, value: u32) {
    let t = arena.data_types.get(value);
    if t == EnumToken::IdenTokenType && is_color(arena, value, None) {
        parse_color(arena, value);
    } else if t == EnumToken::ColorTokenType {
        // a valid color that cannot be converted is parsed: rgb(var(--a) 0 0)
        if is_valid_color(arena, value, None) {
            parse_color(arena, value);
        }
    }
}

/// parse the color of an identifier. `has_hdr_color`: the value visited contains an hdr color, see
/// `EnumAstNodeStatus::HdrColor`
fn parse_color_ident(arena: &AstArena, value: u32, has_hdr_color: &mut bool) {
    if arena.data_types.get(value) == EnumToken::IdenTokenType && is_color(arena, value, None) {
        parse_color(arena, value);
    } else if !*has_hdr_color && is_hdr_color(arena, value) && is_color(arena, value, None) {
        // the hdr colors are validated like the other colors: the colors that have a valid syntax are lowered
        *has_hdr_color = true;
    }
}

fn create_declaration_node(arena: &AstArena, name: u32, tokens: &[u32], state: u32, errors: Option<Vec<ErrorDescription>>) -> u32 {
    let node = arena.create_declaration(EnumToken::DeclarationNodeType, StrOrId::Id(arena.string_value.get(name)), Some(tokens), state, errors);
    arena.copy_location(node, name);
    node
}

fn location_error(arena: &AstArena, message: &str, node: u32, options: &ParserOptions) -> ErrorDescription {
    let mut error = ErrorDescription::drop(message).with_node(node);
    error.location = token_location(arena, node, options);
    error
}

/// the token that makes an invalid color invalid (see [`get_color_status`]), the color when it is valid. the color is
/// checked again: the check of a color marked as invalid stops at its flag, the flags are restored. a color that
/// contains an invalid color points to the token that makes that color invalid
pub fn color_error_node(arena: &AstArena, mut color: u32) -> u32 {
    while arena.data_types.get(color) == EnumToken::ColorTokenType
        && arena.flags.get(color) & EnumAstNodeStatus::ValidationFailed != 0
    {
        let flags = arena.flags.get(color);
        let mut errors: Vec<ErrorDescription> = Vec::new();
        arena.flags.set(color, flags & !EnumAstNodeStatus::ValidationFailed);
        get_color_status(arena, color, Some(&mut errors), true);
        arena.flags.set(color, flags);
        match errors.last().and_then(|error| error.node) {
            Some(node) if node != color && node != 0 => color = node,
            _ => break,
        }
    }
    color
}

/// the token an error points to (`ErrorDescription::node`): the token of an invalid color that makes it invalid (see
/// [`color_error_node`]), the operand of a math function whose operands have incompatible types: `2deg` in
/// `min(1px, 2deg)`. other tokens are returned as they are
pub fn error_node(arena: &AstArena, node: u32) -> u32 {
    if node == 0 {
        return node;
    }
    if arena.data_types.get(node) == EnumToken::ColorTokenType
        && arena.flags.get(node) & EnumAstNodeStatus::ValidationFailed != 0
    {
        return color_error_node(arena, node);
    }
    if arena.data_types.get(node) == EnumToken::MathFunctionTokenType {
        let error = std::cell::Cell::new(0u32);
        if math_type_at(arena, node, None, Some(&error)) == MathType::INVALID && error.get() != 0 {
            return leaf_operand(arena, error.get());
        }
    }
    node
}

/// the location of an error: the location of the token, of the closest of its parents that has one when it has none.
/// `None` when there is no source
pub fn error_location(arena: &AstArena, options: &ParserOptions, mut node: u32) -> Option<(Option<Rc<str>>, u32, u32)> {
    while node != 0 && arena.flags.get(node) & EnumAstNodeStatus::HasLocation == 0 {
        node = arena.parents.get(node);
    }
    if node == 0 {
        return None;
    }
    token_location(arena, node, options)
}

/// point an error of the validation to the token that is not valid, with its location, see [`error_node`]. an error
/// without a token (a value that ends before a mandatory syntax) is located at the last token of the value
pub fn precise_error(arena: &AstArena, options: &ParserOptions, error: &mut ErrorDescription, tokens: &[u32]) {
    let node = error.node.filter(|&node| node != 0).map(|node| error_node(arena, node));
    match node {
        Some(node) if Some(node) != error.node => {
            error.node = Some(node);
            if let Some(location) = error_location(arena, options, node) {
                error.location = Some(location);
            }
        }
        _ if error.location.is_none() => {
            error.location = error_location(arena, options, node.or(tokens.last().copied()).unwrap_or(0));
        }
        _ => {}
    }
}

/// the syntax of a declaration: the syntax of the property, or of the descriptor of the at-rule that contains it. None
/// when the property or the descriptor is not known. `lower_nam`: the lowercase name of the declaration, `parent`: the
/// node that contains the declaration, `is_at_rule`: the declaration is in the block of an at-rule, `pn`: the name of the at-rule
fn get_declaration_syntax(arena: &AstArena, lower_nam: &str, parent: Option<u32>, is_at_rule: bool, pn: Option<&str>) -> Option<Rc<Vec<Syntax>>> {
    let mut syntax_rules: Option<Rc<Vec<Syntax>>> = None;
    if is_at_rule && pn != Some("import") && pn != Some("supports") && pn != Some("media") {
        if let Some(rules) = parent.and_then(|p| get_at_rule_syntax(arena, arena.name.get(p))) {
            syntax_rules = match rules.get_property_descriptors() {
                Some(descriptors) => descriptors.get(lower_nam).cloned(),
                None => {
                    if rules.accept_any_declaration && rules.accept_any_rule {
                        get_parsed_syntax(ValidationSyntaxGroupEnum::Declarations, lower_nam)
                    } else {
                        rules.get_block_rules()
                    }
                }
            };
        }
    } else {
        syntax_rules = get_parsed_syntax(ValidationSyntaxGroupEnum::Declarations, lower_nam);
    }
    // <declaration-list>, <declaration-rule-list> or <block-contents>
    let generic = syntax_rules.as_ref().is_none_or(|s| {
        s.len() == 1
            && s[0].typ == ValidationTokenEnum::PropertyType
            && matches!(s[0].val_str(), "declaration-list" | "declaration-rule-list" | "block-contents")
    });
    if generic {
        syntax_rules = if is_at_rule && matches!(pn, Some("swash" | "annotation" | "ornaments" | "stylistic" | "historical-forms")) {
            get_parsed_syntax(ValidationSyntaxGroupEnum::Syntaxes, "font-feature-custom-ident")
        } else if is_at_rule && pn == Some("styleset") {
            get_parsed_syntax(ValidationSyntaxGroupEnum::Syntaxes, "font-feature-custom-ident-list")
        } else if is_at_rule && pn == Some("character-variant") {
            get_parsed_syntax(ValidationSyntaxGroupEnum::Syntaxes, "font-feature-custom-ident-character-variant")
        } else {
            get_parsed_syntax(ValidationSyntaxGroupEnum::Declarations, lower_nam)
        };
    }
    syntax_rules
}

/// the text of a token in an error message: `solid`, `5px`, `rgb()`
fn unexpected_token_text(arena: &AstArena, token: u32) -> String {
    let mut text = crate::printer::render::render_value_default(arena, token);
    if is_function_def_type(arena.data_types.get(token)) {
        text.push(')');
    }
    text
}

/// `isVendorPrefixed()`: true if a value token is vendor prefixed: an identifier or a function whose name starts with a
/// vendor prefix, `-webkit-box`, `-moz-calc()`
fn is_vendor_prefixed(arena: &AstArena, token: u32) -> bool {
    let typ = arena.data_types.get(token);
    if typ != EnumToken::IdenTokenType && !crate::syntax::constants::is_function_type(typ) && !is_function_def_type(typ) {
        return false;
    }
    arena.with_string(arena.string_value.get(token), |value| {
        let bytes = value.as_bytes();
        bytes.first() == Some(&b'-') && bytes.get(1) != Some(&b'-') && value.get(2..).is_some_and(|rest| rest.contains('-'))
    })
}

/// `!important` may contain whitespace and comments: `top: 0 ! important`. the tokens are replaced by a single token
fn join_important(arena: &AstArena, tokens: &mut Vec<u32>) {
    let t = |x: u32| arena.data_types.get(x);
    let Some(&last) = tokens.last() else { return };
    if tokens.len() < 2 || t(last) != EnumToken::IdenTokenType || !arena.string_equals_ignore_case(arena.string_value.get(last), "important") {
        return;
    }
    let mut i = tokens.len() - 2;
    while i > 0 && matches!(t(tokens[i]), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
        i -= 1;
    }
    let token = tokens[i];
    if t(token) != EnumToken::LiteralTokenType || !arena.string_equals(arena.string_value.get(token), "!") {
        return;
    }
    arena.data_types.set(token, EnumToken::ImportantTokenType);
    arena.string_value.set(token, arena.intern_string("!important"));
    arena.span_location(token, token, last);
    tokens.truncate(i + 1);
}

/// the hash tokens whose name starts with an escaped digit are colors: `#\31 23` is `#123`
fn parse_escaped_colors(arena: &AstArena, tokens: &[u32]) {
    for &token in tokens {
        if arena.data_types.get(token) != EnumToken::HashTokenType {
            continue;
        }
        let value = arena.resolve_string(arena.string_value.get(token));
        // the name is normalized: an escaped digit is `\3` and the digit, and a space when a hexadecimal digit follows it
        let Some(rest) = value.strip_prefix("#\\3") else { continue };
        let value = format!("#{}", rest.replacen(' ', "", 1));
        if is_hex_color(&value) {
            arena.data_types.set(token, EnumToken::ColorTokenType);
            arena.color_type.set(token, ColorType::HEX);
            arena.string_value.set(token, arena.intern_string(&value));
        }
    }
}

/// parse a declaration: the name token followed by the colon and the value tokens
pub fn parse_declaration(arena: &AstArena, tokens: &mut Vec<u32>, parent: Option<u32>, options: &ParserOptions, errors: &mut Vec<ErrorDescription>) -> u32 {
    let t = |x: u32| arena.data_types.get(x);
    let ty = |v: &Vec<u32>, i: isize| if i < 0 { None } else { v.get(i as usize).map(|&x| t(x)) };
    let name = tokens.remove(0);
    // the names of the properties are rendered in lowercase, the custom properties keep their case
    if t(name) == EnumToken::IdenTokenType {
        let lowered = arena.lower_string_id(arena.string_value.get(name));
        if arena.string_value.get(name) != lowered {
            arena.string_value.set(name, lowered);
        }
    }
    // the interned string, shared: no copy
    let mut nam: SharedStr = arena.resolve_string(arena.string_value.get(name));
    let is_at_rule = parent.is_some_and(|p| t(p) == EnumToken::AtRuleNodeType);
    let parent_nam: Option<String> = if is_at_rule { Some(arena.get_name(parent.unwrap()).to_string()) } else { None };
    let pn = parent_nam.as_deref();
    let mut syntax_rules: Option<Rc<Vec<Syntax>>> = None;
    let mut success = true;
    // the value contains a color whose arguments are invalid: the declaration is invalid
    let mut invalid_value = false;
    // the value contains a malformed calc() expression: the declaration is malformed, it is always dropped, whatever the
    // values of `validation` and `lenient`, a custom property included
    let mut malformed_value = false;
    let mut has_important_flag = false;
    let validate = options.validation == Some(true);
    if let Some(renamed) = renamed_standard_properties(&nam) {
        nam = SharedStr::from(renamed);
        arena.string_value.set(name, arena.intern_string(&nam));
    }
    let mut i = 0usize;
    while i < tokens.len() && matches!(t(tokens[i]), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType | EnumToken::BadCdoTokenType) {
        i += 1;
    }
    if (t(name) != EnumToken::IdenTokenType && t(name) != EnumToken::DashedIdenTokenType) || ty(tokens, i as isize) != Some(EnumToken::ColonTokenType) {
        if let Some(&last) = tokens.last() {
            arena.span_location(name, name, last);
        }
        let node = arena.create_declaration(EnumToken::RawNodeTokenType, StrOrId::Str(""), Some(tokens), 0, None);
        arena.copy_location(node, name);
        return node;
    }
    let mut start = i + 1;
    let mut end = tokens.len();
    while start < end && t(tokens[start]) == EnumToken::WhitespaceTokenType {
        start += 1;
    }
    while end > start && t(tokens[end - 1]) == EnumToken::WhitespaceTokenType {
        end -= 1;
    }
    // the value tokens, trimmed in place: the buffer of the caller is reused for the next statement
    tokens.truncate(end);
    tokens.drain(..start.min(end));
    join_important(arena, tokens);
    if arena.has_escaped_hash.get() {
        parse_escaped_colors(arena, tokens);
    }
    // an Internet Explorer 10 flexbox property is renamed when its value does not contain a vendor prefixed value:
    // `-ms-flex-pack: justify` is `justify-content: space-between`. it precedes the standard property, it is dropped as
    // a duplicate. with the validation, the renamed value matches the syntax of the standard property
    let prefixed = if nam.starts_with('-') { renamed_prefixed_properties(&nam) } else { None }
        .filter(|_| !tokens.iter().any(|&token| is_vendor_prefixed(arena, token)));
    if let (Some((standard, values)), Some(&first)) = (prefixed, tokens.first()) {
        let value = arena.string_value.get(first);
        if t(first) == EnumToken::IdenTokenType {
            if let Some(renamed) = values(&lowercase(&arena.resolve_string(value))) {
                arena.string_value.set(first, arena.intern_string(renamed));
            }
        }
        let matched = !validate
            || get_declaration_syntax(arena, standard, parent, is_at_rule, pn)
                .is_some_and(|rules| crate::validation::match_::match_declaration_syntax(arena, &rules, tokens, options).success);
        if matched {
            nam = SharedStr::from(standard);
            arena.string_value.set(name, arena.intern_string(&nam));
        } else {
            arena.string_value.set(first, value);
        }
    }
    let lower_nam = lowercase(&nam);
    // a dimension whose unit is not known: the declaration is unknown, like a rule that contains an unknown pseudo
    // (`width: 10foo`). it is preserved in lenient mode, rejected otherwise, whatever the value of `validation`: its
    // syntax is not matched. the value of a custom property is any value
    let unknown_unit: u32 = if t(name) == EnumToken::IdenTokenType && !equals_ignore_case("composes", &nam) {
        find_unknown_unit(arena, tokens)
    } else {
        0
    };
    // `composes` is a declaration of the CSS modules, it is parsed below: it is not validated
    if validate && t(name) == EnumToken::IdenTokenType && !equals_ignore_case("composes", &nam) {
        syntax_rules = get_declaration_syntax(arena, &lower_nam, parent, is_at_rule, pn);
    }
    if tokens.is_empty()
        && t(name) != EnumToken::DashedIdenTokenType
        && !(pn == Some("function") && arena.string_equals_ignore_case(arena.string_value.get(name), "result"))
    {
        let error = location_error(arena, "declaration value missing", name, options);
        errors.push(error.clone());
        return create_declaration_node(arena, name, &tokens, EnumAstNodeStatus::Invalid, Some(vec![error]));
    }
    let mut stack = crate::utils::pool::PooledVec::new();
    // the state of the open calc() expression, reset when the outermost calc() is open: malformed (an operator without
    // an operand, operands without an operator), or containing a substitution function that may complete it:
    // `calc(1px var(--op) 2px)`
    let mut calc_malformed = false;
    let mut calc_substitution = false;
    // the errors of the validation of the value: they are removed when the value is malformed, the malformed expression
    // is reported
    let validation_start = errors.len();
    let mut validation_end = validation_start;
    let mut result_errors: Option<Vec<ErrorDescription>> = None;
    let mut has_result = false;
    // `result?.success === true`
    let mut result_success = false;
    if let Some(rules) = syntax_rules.as_ref().filter(|_| unknown_unit == 0) {
        let do_not_validate = options.validation == Some(false);
        if do_not_validate {
            arena.visit_values(&tokens, |_, v| parse_color_token(arena, v));
        } else {
            let mut result = match_declaration_syntax(arena, rules, &tokens, options);
            has_result = true;
            success = result.success;
            result_success = result.success;
            if success {
                arena.visit_values(&tokens, |_, v| parse_color_token(arena, v));
            } else {
                // the errors are shared by the properties that have the same syntax: the property is added here
                for error in result.errors.iter_mut() {
                    if let (Some(node), "unexpected token") = (error.node, error.message.as_str()) {
                        error.message = format!("unexpected token '{}' in '{}'", unexpected_token_text(arena, node), &*nam);
                    }
                }
                errors.extend(result.errors.iter().cloned());
                validation_end = errors.len();
            }
            result_errors = Some(result.errors);
        }
    }
    let mut i: isize = 0;
    while (i as usize) < tokens.len() {
        let token = tokens[i as usize];
        let tt = t(token);
        // the top of the stack is a calc() expression, an expression in parentheses or an operator of the expression:
        // the operators are checked. an operator is on the stack until the next operator or `)`, like `(` until `)`
        let mut expression = !stack.is_empty()
            && (matches!(
                tt,
                EnumToken::EndParensTokenType
                    | EnumToken::Literal
                    | EnumToken::Plus
                    | EnumToken::Star
                    | EnumToken::Add
                    | EnumToken::Sub
                    | EnumToken::Mul
                    | EnumToken::Div
                    | EnumToken::MathFunctionTokenDefType
            ) || is_substitution_type(tt))
            && {
                let top = *stack.last().unwrap();
                matches!(t(top), EnumToken::StartParensTokenType | EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div)
                    || (t(top) == EnumToken::MathFunctionTokenDefType && arena.string_equals_ignore_case(arena.string_value.get(top), "calc"))
            };
        if is_function_def_type(tt) || tt == EnumToken::StartParensTokenType || tt == EnumToken::BlockStartTokenType {
            // a substitution function may complete the calc() expression: `calc(1px var(--op) 2px)`
            if expression && is_substitution_type(tt) {
                calc_substitution = true;
            }
            // the outermost calc() expression
            else if !expression && tt == EnumToken::MathFunctionTokenDefType && arena.string_equals_ignore_case(arena.string_value.get(token), "calc") {
                calc_malformed = false;
                calc_substitution = false;
            }
            stack.push(token);
            i += 1;
            continue;
        }
        // a colon that is not in a function is not balanced: the declaration is invalid. the value of a custom property
        // is any value: `--a: b:c`
        if tt == EnumToken::ColonTokenType && stack.is_empty() && t(name) != EnumToken::DashedIdenTokenType {
            stack.push(token);
            i += 1;
            continue;
        }
        let top = stack.last().map(|&s| t(s));
        match tt {
            EnumToken::Literal => {
                if expression || top == Some(EnumToken::MathFunctionTokenDefType) {
                    if arena.string_equals(arena.string_value.get(token), "/") {
                        arena.data_types.set(token, EnumToken::Div);
                    } else if arena.string_equals(arena.string_value.get(token), "-") {
                        arena.data_types.set(token, EnumToken::Sub);
                    }
                }
            }
            EnumToken::Star | EnumToken::Plus => arena.data_types.set(token, tokens_map(tt).unwrap_or(0)),
            EnumToken::BlockEndTokenType => {
                if top == Some(EnumToken::BlockStartTokenType) {
                    let open = *stack.last().unwrap();
                    let index = tokens.iter().position(|&x| x == open).unwrap();
                    tokens.remove(i as usize);
                    arena.data_types.set(tokens[index], EnumToken::WrappedValuesTokenType);
                    let mut inner: Vec<u32> = tokens.drain(index + 1..i as usize).collect();
                    trim_array(arena, &mut inner);
                    arena.set_token_list(tokens[index], &inner);
                    i = index as isize;
                    stack.pop();
                }
            }
            EnumToken::EndParensTokenType => {
                // the end of a calc() expression or of its parentheses: one value follows the operator on the stack, or
                // the start of the expression, and the operator is closed: `calc(1px +)`, `calc()`, `calc(1px 2px)` are
                // malformed
                let mut top = top;
                if expression {
                    let open = *stack.last().unwrap();
                    let mut values = 0;
                    let mut index = i - 1;
                    while tokens[index as usize] != open {
                        if !matches!(t(tokens[index as usize]), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
                            values += 1;
                        }
                        index -= 1;
                    }
                    if values != 1 {
                        calc_malformed = true;
                    }
                    if matches!(t(open), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div) {
                        stack.pop();
                        top = stack.last().map(|&s| t(s));
                    }
                    // the calc() expression is closed, not the parentheses
                    expression = top == Some(EnumToken::MathFunctionTokenDefType);
                }
                if top.is_some_and(|s| s == EnumToken::StartParensTokenType || is_function_def_type(s)) {
                    let open = *stack.last().unwrap();
                    let index = tokens.iter().position(|&x| x == open).unwrap();
                    tokens.remove(i as usize);
                    let func = tokens[index];
                    arena.data_types.set(
                        func,
                        if top == Some(EnumToken::StartParensTokenType) { EnumToken::ParensTokenType } else { tokens_func_def_map(top.unwrap()).unwrap_or(0) },
                    );
                    // the trimmed range is read in place, then the tokens are removed
                    let range = &tokens[index + 1..i as usize];
                    let ws = |x: &u32| t(*x) == EnumToken::WhitespaceTokenType;
                    let start = range.iter().position(|x| !ws(x)).unwrap_or(range.len());
                    let end = range.iter().rposition(|x| !ws(x)).map_or(start, |e| e + 1);
                    arena.set_token_list(func, &range[start..end]);
                    tokens.drain(index + 1..i as usize);
                    if t(func) == EnumToken::ColorTokenType {
                        alias_color_space(arena, func);
                    }
                    if t(func) == EnumToken::WildCardFunctionTokenType && arena.string_equals_ignore_case(arena.string_value.get(func), "if") {
                        build_if_function(arena, func);
                    } else if t(func) == EnumToken::UrlFunctionTokenType {
                        if let Some(url) = arena.find_token(func, |a, x| a.data_types.get(x) == EnumToken::StringTokenType) {
                            let value = arena.resolve_string(arena.string_value.get(url));
                            let inner: String = {
                                let chars: Vec<char> = value.chars().collect();
                                if chars.len() >= 2 { chars[1..chars.len() - 1].iter().collect() } else { String::new() }
                            };
                            if !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-')) {
                                arena.data_types.set(url, EnumToken::UrlTokenTokenType);
                                arena.string_value.set(url, arena.intern_string(&inner));
                            }
                        }
                    }
                    i = index as isize;
                    if expression {
                        // the expression is checked while its tokens are read
                        if !calc_malformed {
                            let expression = build_expression(arena, &arena.tokens(func));
                            arena.set_token_list(func, &[expression]);
                        }
                        // a substituted function may complete the expression: `calc(1px var(--op) 2px)`. the
                        // expression is kept as it is, it is not evaluated
                        else if calc_substitution {
                            arena.flags.set(func, arena.flags.get(func) | EnumAstNodeStatus::Malformed);
                            calc_malformed = false;
                        }
                        // a malformed expression: `calc(1px +)`, `calc( / 1px)`, `calc( + )`. the declaration is
                        // malformed, a custom property included
                        else {
                            // the errors of the validation are not reported: the value is malformed
                            if !malformed_value && validation_end > validation_start {
                                errors.drain(validation_start..validation_end);
                            }
                            malformed_value = true;
                            // the expressions that contain the expression are not reported
                            calc_malformed = false;
                            errors.push(location_error(arena, "malformed calc() expression", func, options));
                        }
                    } else if t(func) == EnumToken::ColorTokenType {
                        // the color type is set from the name of the function
                        let unit = arena.unit.get(func);
                        // a valid color may not be converted: `rgb(var(--a) 0 0)`, `rgb(from currentcolor r g b)`
                        let check = check_color(arena, func);
                        let status = check.status;
                        parse_color(arena, func);
                        // the arguments of the color are invalid (see check_color_arguments()): `rgb(300 0 0 / 2 3)`.
                        // the color is kept, it is not converted. the declaration is invalid, except a custom
                        // property: its value is any value, it is validated where it is used
                        if status == ColorStatus::Invalid {
                            if t(name) != EnumToken::DashedIdenTokenType {
                                invalid_value = true;
                                let message = check.message.as_deref().unwrap_or("invalid color");
                                // the token that makes the color invalid: `50%` in
                                // `hsl(from red h s l / max(alpha, 50%))`, located at the color when it has no location
                                let node = color_error_node(arena, func);
                                let mut error = location_error(arena, message, node, options);
                                error.location = error_location(arena, options, node);
                                errors.push(error);
                            }
                        }
                        // `light-dark()` whose arguments are images is an image: `light-dark(url(a.png), none)`.
                        // a query of the images retrieves it, a query of the colors does not
                        // the arguments are generic values: the syntax of the declaration tells whether it is a color or
                        // an image. `background-image: light-dark(var(--a), var(--b))` is an image
                        else if status != ColorStatus::Invalid && arena.color_type.get(func) == ColorType::LIGHT_DARK && is_light_dark_image(arena, func, &lower_nam, parent, is_at_rule, pn) {
                            arena.color_type.set(func, ColorType::NONE);
                            arena.unit.set(func, unit);
                            arena.data_types.set(func, EnumToken::ImageFunctionTokenType);
                            // `none` is a constant that matches `<image>` (`image(transparent)`), it is not a function, like
                            // a named color is a color: `light-dark(none, url(a.png))`
                            let mut curr = arena.first_token.get(func);
                            while curr != 0 {
                                if t(curr) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(curr), "none") {
                                    arena.string_value.set(curr, arena.lower_string_id(arena.string_value.get(curr)));
                                    arena.data_types.set(curr, EnumToken::ImageTokenType);
                                }
                                curr = arena.next_sibling.get(curr);
                            }
                        }
                        // `light-dark()` is a color or an image, it is validated with its definition
                        // (`light-dark() = <light-dark-color> | <light-dark-image>`): `light-dark(url(a.png), var(--a))`
                        else if status == ColorStatus::NotColor && !(t(func) == EnumToken::ColorTokenType && arena.color_type.get(func) == ColorType::LIGHT_DARK) {
                            arena.color_type.set(func, ColorType::NONE);
                            arena.unit.set(func, unit);
                            arena.data_types.set(func, EnumToken::FunctionTokenType);
                            // a legacy Microsoft filter named like a color function (`name=value` arguments) is a value
                            // of the syntax of the declaration: `filter: alpha(opacity=50)`
                            // (`<-ms-filter-function-legacy>`). the other functions are invalid colors
                            if !result_success || arena.find_token(func, |arena, t| arena.data_types.get(t) == EnumToken::DelimTokenType).is_none() {
                                success = false;
                                errors.push(location_error(arena, "invalid color", func, options));
                            }
                        }
                    }
                    stack.pop();
                }
            }
            EnumToken::IdenTokenType => {
                if arena.string_flag(arena.string_value.get(token), StringFlag::Color, is_color_name) {
                    let val = lowercase(&arena.resolve_string(arena.string_value.get(token))).into_owned();
                    if color_name_to_hex(&val).is_some() || val == "currentcolor" {
                        arena.string_value.set(token, arena.lower_string_id(arena.string_value.get(token)));
                        arena.data_types.set(token, EnumToken::ColorTokenType);
                        arena.color_type.set(token, ColorType::LIT);
                    } else if non_standard_colors().contains(&val) {
                        arena.data_types.set(token, EnumToken::ColorTokenType);
                        arena.color_type.set(token, ColorType::NON_STD);
                    } else if SYSTEM_COLORS.contains(&val.as_str()) {
                        arena.data_types.set(token, EnumToken::ColorTokenType);
                        arena.color_type.set(token, ColorType::SYS);
                    } else if DEPRECATED_SYSTEM_COLORS.contains(&val.as_str()) {
                        arena.data_types.set(token, EnumToken::ColorTokenType);
                        arena.color_type.set(token, ColorType::DPSYS);
                    }
                }
            }
            EnumToken::ImportantTokenType => has_important_flag = true,
            // a string that contains a newline: `content: "a`. the error is reported by the parser. an invalid url is
            // rendered as `url()`
            EnumToken::BadStringTokenType => {
                if !malformed_value && validation_end > validation_start {
                    errors.drain(validation_start..validation_end);
                }
                malformed_value = true;
            }
            _ => {}
        }
        // an operator of the calc() expression: one value follows the operator on the stack, or the start of the
        // expression, and the operator is closed. the operator is on the stack until the next operator or `)`, like `(`
        // until `)`: `calc( + 1px)`, `calc(1px + * 2px)`, `calc(1px 2px + 3px)` are malformed. the operator is read again
        // when the whitespace that follows it is removed
        if expression
            && stack.last() != Some(&token)
            && matches!(t(token), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div)
        {
            let open = *stack.last().unwrap();
            let mut values = 0;
            let mut index = i - 1;
            while tokens[index as usize] != open {
                if !matches!(t(tokens[index as usize]), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
                    values += 1;
                }
                index -= 1;
            }
            if values != 1 {
                calc_malformed = true;
            }
            if matches!(t(open), EnumToken::Add | EnumToken::Sub | EnumToken::Mul | EnumToken::Div) {
                stack.pop();
            }
            stack.push(token);
        }
        if (i as usize) < tokens.len() && trim_token_space(t(tokens[i as usize])) {
            if ty(&tokens, i + 1) == Some(EnumToken::WhitespaceTokenType) {
                tokens.remove(i as usize + 1);
                // `i--; continue`: the token is checked again
                continue;
            }
            if ty(&tokens, i - 1) == Some(EnumToken::WhitespaceTokenType) {
                tokens.remove(i as usize - 1);
                i -= 1;
            }
        }
        i += 1;
    }
    // the errors of the validation point to the token that is not valid, now that the math functions are parsed and the
    // colors are checked: the operand of a math function, the token that makes a color invalid
    if !result_success {
        if let Some(result_errors) = result_errors.as_mut() {
            for error in result_errors.iter_mut() {
                precise_error(arena, options, error, &tokens);
            }
            // the errors reported for the declaration are copies of the errors of the validation
            if !malformed_value && validation_end <= errors.len() && validation_end - validation_start == result_errors.len() {
                errors[validation_start..validation_end].clone_from_slice(result_errors);
            }
        }
    }
    if let Some(&top) = stack.last() {
        errors.push(location_error(arena, "unbalanced token", top, options));
        if let Some(&last) = tokens.last() {
            arena.span_location(name, name, last);
        }
        return create_declaration_node(arena, name, &tokens, EnumAstNodeStatus::Invalid, result_errors);
    }
    // the value contains an hdr color, see EnumAstNodeStatus::HdrColor
    let mut hdr_color = false;
    arena.visit_values(&tokens, |_, v| parse_color_ident(arena, v, &mut hdr_color));
    // `none` is the alternative of `<image>` (`<image> | none`): it is a constant that matches `<image>`, like in
    // `light-dark(none, url(a.png))`. `background-image: none`, `mask-image: none`. `content: none` and
    // `list-style: none` (`list-style-type: none`) are keywords
    if t(name) == EnumToken::IdenTokenType {
        let mut syntax: Option<Option<Rc<Vec<Syntax>>>> = None;
        for &token in tokens.iter() {
            if t(token) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), "none") {
                let syntax = syntax.get_or_insert_with(|| get_declaration_syntax(arena, &lower_nam, parent, is_at_rule, pn));
                if !syntax.as_ref().is_some_and(is_none_image_context) {
                    break;
                }
                arena.string_value.set(token, arena.lower_string_id(arena.string_value.get(token)));
                arena.data_types.set(token, EnumToken::ImageTokenType);
            }
        }
    }
    if matches!(&*nam, "grid" | "grid-template-areas" | "grid-template-rows" | "grid-template-columns") {
        let mut i = 0;
        while i < tokens.len() {
            if t(tokens[i]) == EnumToken::StringTokenType {
                let s = arena.resolve_string(arena.string_value.get(tokens[i]));
                if s.chars().any(|c| c == '.' || crate::ast::arena::is_js_whitespace(c)) {
                    arena.string_value.set(tokens[i], arena.intern_string(&parse_grid_template(&s)));
                }
                if ty(&tokens, i as isize + 1) == Some(EnumToken::WhitespaceTokenType) && ty(&tokens, i as isize + 2) == Some(EnumToken::StringTokenType) {
                    tokens.remove(i + 1);
                }
            }
            i += 1;
        }
    }
    // the line names of the grid properties: `[a b]` is `'[' <custom-ident>* ']'`, see
    // `EnumToken::LineNamesTokenType`, matched by the type `<line-names>` of the validation
    if nam.starts_with("grid") {
        if let Some(values) = parse_line_names(arena, &tokens) {
            *tokens = values;
        }
    }
    // an unknown declaration: the property, or the descriptor of the at-rule, has no syntax definition. it is looked up
    // when the declarations are validated, or when the unknown declarations are rejected (`lenient: false`). it is
    // preserved in lenient mode. `composes` is a declaration of the CSS modules
    if t(name) == EnumToken::IdenTokenType
        && !equals_ignore_case("composes", &nam)
        && if validate {
            syntax_rules.is_none()
        } else {
            options.lenient == Some(false) && get_declaration_syntax(arena, &lower_nam, parent, is_at_rule, pn).is_none()
        }
    {
        if let Some(&last) = tokens.last() {
            arena.span_location(name, name, last);
        }
        // the declaration that was not validated keeps the error
        let mut error: Option<ErrorDescription> = None;
        if options.lenient == Some(false) && (result_errors.is_none() || (!invalid_value && !malformed_value)) {
            let e = location_error(arena, "unknown declaration", name, options);
            errors.push(e.clone());
            error = Some(e);
        }
        let result_errors = result_errors.or_else(|| error.map(|e| vec![e]));
        let state = if malformed_value {
            EnumAstNodeStatus::Malformed
        } else if invalid_value {
            // lenient mode: the declaration is preserved
            if options.lenient == Some(true) { EnumAstNodeStatus::ValidationFailed } else { EnumAstNodeStatus::Invalid }
        } else {
            EnumAstNodeStatus::Unknown
        }
            | if has_important_flag { EnumAstNodeStatus::ImportantDeclaration } else { 0 };
        return create_declaration_node(arena, name, &tokens, state, result_errors);
    }
    // a dimension whose unit is not known, see above. an invalid or a malformed value is not unknown
    if unknown_unit != 0 && !invalid_value && !malformed_value {
        if let Some(&last) = tokens.last() {
            arena.span_location(name, name, last);
        }
        let mut error = location_error(arena, "unknown unit", unknown_unit, options);
        if options.lenient != Some(false) {
            error.action = crate::types::ErrorAction::Ignore;
        } else {
            errors.push(error.clone());
        }
        let state = EnumAstNodeStatus::Unknown | if has_important_flag { EnumAstNodeStatus::ImportantDeclaration } else { 0 };
        return create_declaration_node(arena, name, &tokens, state, Some(vec![error]));
    }
    if equals_ignore_case("composes", &nam) {
        let index = tokens
            .iter()
            .position(|&x| t(x) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(x), "from"));
        let first = tokens.first().copied();
        let mut left: Vec<u32> = match index {
            None => tokens.clone(),
            Some(index) => tokens[..index].to_vec(),
        };
        trim_array(arena, &mut left);
        let right: Option<Vec<u32>> = index.map(|index| {
            let mut r = tokens[index + 1..].to_vec();
            trim_array(arena, &mut r);
            r
        });
        let composes = arena.create_token(EnumToken::ComposesSelectorNodeType, TokenValue::None, None);
        let last = match &right {
            Some(r) if !r.is_empty() => r.last().copied(),
            _ => left.last().copied(),
        };
        arena.set_token_list(arena.field_list(composes, TokenField::L), &left);
        if let Some(r) = right.as_ref().filter(|r| !r.is_empty()) {
            arena.set_token_list(arena.field_list(composes, TokenField::R), &[r[0]]);
        }
        if let (Some(first), Some(last)) = (first, last) {
            arena.span_location(composes, first, last);
        }
        tokens.clear();
        tokens.push(composes);
    }
    if let Some(&last) = tokens.last() {
        arena.span_location(name, name, last);
    }
    let mut state = if malformed_value {
        EnumAstNodeStatus::Malformed
    } else if invalid_value {
        // lenient mode: the declaration is preserved
        if options.lenient == Some(true) { EnumAstNodeStatus::ValidationFailed } else { EnumAstNodeStatus::Invalid }
    } else if success {
        if has_result { EnumAstNodeStatus::Validated } else { EnumAstNodeStatus::Unvalidated }
    } else if validate && options.lenient != Some(true) {
        // a declaration that does not match its syntax is invalid when the declarations are validated (`validation:
        // true`) and lenient is false: it is dropped, like the error says. a visitor may preserve it with the state `ValidationFailed`
        EnumAstNodeStatus::Invalid
    } else {
        EnumAstNodeStatus::ValidationFailed
    };
    // a value that is the equivalent value of another token type is replaced when it is not longer (`remapUnits`):
    // `opacity: 50%` is `opacity: .5`. the values that do not match the syntax are kept
    if options.minify == Some(true) && (state == EnumAstNodeStatus::Validated || state == EnumAstNodeStatus::Unvalidated) {
        crate::parser::declaration::remap::remap_units(
            arena,
            tokens.iter().copied(),
            crate::parser::declaration::remap::remap_units_of(&lowercase(&nam)),
        );
    }
    // the hdr colors of a valid declaration are lowered, see Features::LOWER_HDR_COLORS
    let lowers_hdr_color = hdr_color && (state == EnumAstNodeStatus::Validated || state == EnumAstNodeStatus::Unvalidated);
    if has_important_flag {
        state |= EnumAstNodeStatus::ImportantDeclaration;
    }
    let node = create_declaration_node(arena, name, &tokens, state, result_errors);
    // the flag is not a state: it is set on the node
    if lowers_hdr_color {
        arena.flags.set(node, arena.flags.get(node) | EnumAstNodeStatus::HdrColor);
    }
    node
}

/// `if()`: the conditions are split by semicolons into `IfConditionTokenType` / `IfElseConditionTokenType` tokens
fn build_if_function(arena: &AstArena, func: u32) {
    let t = |x: u32| arena.data_types.get(x);
    let last = arena.last_token.get(func);
    if last != 0 && t(last) == EnumToken::SemiColonTokenType {
        arena.detach(last);
    }
    let mut found_else = false;
    let mut acc: Vec<u32> = Vec::new();
    for curr in split_token_list(arena, &arena.tokens(func), &[EnumToken::SemiColonTokenType], true) {
        if found_else {
            continue;
        }
        let mut index = 0usize;
        while index < curr.len() {
            if t(curr[index]) == EnumToken::IdenTokenType && arena.string_equals_ignore_case(arena.string_value.get(curr[index]), "else") {
                found_else = true;
            }
            if t(curr[index]) == EnumToken::ColonTokenType {
                break;
            }
            index += 1;
        }
        let condition = arena.create_token(EnumToken::IfConditionTokenType, TokenValue::None, None);
        let mut left: Vec<u32> = curr[..index.min(curr.len())].to_vec();
        trim_array(arena, &mut left);
        separate_operators(arena, &mut left);
        arena.set_token_list(arena.field_list(condition, TokenField::L), &left);
        let right_end = if found_else && !acc.is_empty() && curr.last().is_some_and(|&x| t(x) == EnumToken::SemiColonTokenType) {
            curr.len() - 1
        } else {
            curr.len()
        };
        let mut right: Vec<u32> = if index + 1 <= right_end { curr[index + 1..right_end].to_vec() } else { Vec::new() };
        trim_array(arena, &mut right);
        arena.set_token_list(arena.field_list(condition, TokenField::R), &right);
        if found_else && !acc.is_empty() {
            let if_else = arena.create_token(EnumToken::IfElseConditionTokenType, TokenValue::None, None);
            let previous = *acc.last().unwrap();
            arena.set_token_list(arena.field_list(if_else, TokenField::L), &[previous]);
            arena.set_token_list(arena.field_list(if_else, TokenField::R), &[condition]);
            *acc.last_mut().unwrap() = if_else;
        } else {
            acc.push(condition);
        }
    }
    arena.set_token_list(func, &acc);
}
