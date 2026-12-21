//! Port of `src/printer/render.ts`.
//!
//! The rendered css is written to a utf-8 [`Writer`]. The typescript renderer memoizes identical declarations and
//! constructs (`RenderMemo`): the rendering only depends on the token structure, the port renders them each time
//! (same output).

use crate::ast::arena::{AstArena, TokenField, TokenValue};
use crate::ast::types::{ColorType, EnumAstNodeStatus, EnumToken};
use crate::fs::resolve::{dirname, resolve};
use crate::options::{ConvertColor, ParserOptions, SourceMapOption};
use crate::parser::feature_options::resolve_features;
use crate::ast::types::Features;
use crate::parser::source::SourceFile;
use crate::parser::utils::angle::to_degrees;
use crate::parser::utils::text::{equals_ignore_case, lowercase, strip_comments};
use crate::ast::strings::StringFlag;
use crate::printer::result::RenderResult;
use crate::printer::sourcemap::SourceMap;
use crate::printer::writer::{Writer, DEFAULT_CAPACITY};
use crate::syntax::color::color::{convert_color, get_angle};
use crate::syntax::color::hex::reduce_hex_value;
use crate::syntax::color::utils::validate::{has_wild_card, is_invalid_color};
use crate::syntax::constants::{anglePrecision, hdrConversionColorType, is_function_type, is_wild_card_type, url_token_matcher, PSEUDO_ELEMENTS};
use crate::syntax::color::utils::color_type::is_hdr_color;
use crate::parser::lowering::lower_color;
use crate::syntax::syntax::{
    is_color, minify_hdr_number, minify_number, minify_number_str, parse_color, reduce_color_stops, reduce_conic_color_stops,
    reducegradient_background_position, to_precision_angle, to_precision_value,
};
use crate::types::ErrorDescription;
use crate::utils::number::{js_number_to_string, js_parse_number, to_fixed};
use crate::utils::time::{now, Millis};
use crate::ast::cache::{ArenaMemos, StructuralMemo};
use std::cell::RefCell;
use crate::utils::fx::HashMap;
use std::rc::Rc;

/// render options (`RenderOptions`): the parser options hold the render options
pub type RenderOptions = ParserOptions;

/// css modules mapping of a render (`:export` / `:import()`)
#[derive(Clone, Debug, Default)]
pub struct RenderMapping {
    /// the names and their scoped names
    pub mapping: Vec<(String, String)>,
    /// the imported names, by file
    pub import_mapping: Option<Vec<(String, Vec<(String, String)>)>>,
}

/// rendered strings shared by everything that renders the tokens of an arena (`RenderMemo`, see [`render_memo`]):
/// identical declarations and identical constructs (colors, functions, parentheses, binary expressions, ...) are
/// rendered once. a memo is only shared by renders whose options render the same values. the source map locations are
/// not memoized: they are computed from the rendered string
#[derive(Default)]
pub struct RenderMemo {
    /// rendered declarations (`name:value`), by name and value tokens
    pub declarations: StructuralMemo<Rc<str>>,
    /// rendered constructs: colors and tokens with sub tokens
    pub constructs: StructuralMemo<Rc<str>>,
    /// location of the declarations in the render buffer, by declaration slot: writer id, start, end, extra
    locations: Vec<(u32, usize, usize, i64)>,
    /// rendered values of the declarations (without the name), by declaration slot
    values: Vec<Option<Rc<str>>>,
}

impl RenderMemo {
    /// record the location of a declaration in a render buffer
    fn locate(&mut self, slot: usize, writer: &Writer, start: usize, extra: i64) {
        if self.locations.len() <= slot {
            self.locations.resize(slot + 1, (0, 0, 0, 0));
        }
        self.locations[slot] = (writer.id, start, writer.length(), writer.extra - extra);
    }
}

/// render state shared by the nodes and the tokens of a render: the memo, valid for the options it was created for,
/// and the resolved source file names of the source map
pub struct RenderCache {
    paths: RefCell<HashMap<String, String>>,
    /// the rendered strings
    pub memo: Rc<RefCell<RenderMemo>>,
    /// the options the memo is valid for (identity, like `cache.options === options`)
    options: *const RenderOptions,
    /// the source of the stylesheet, and its input source map read by [`root_input_source_map`]: it is used instead
    /// of the input source map of the source file
    input_source: Option<(u32, Rc<SourceMap>)>,
}

impl RenderCache {
    /// a cache over the rendered strings of an arena
    pub fn new(memo: Rc<RefCell<RenderMemo>>, options: &RenderOptions) -> Self {
        Self { paths: RefCell::new(HashMap::default()), memo, options, input_source: None }
    }
}

/// true if an input source map is the path or the url of a `.map` file
pub fn is_source_map_file(map: &str) -> bool {
    map.ends_with(".map") && !map.starts_with("data:")
}

/// the url of the source map of the css: the comment that ends the stylesheet. None when there is none
pub fn source_mapping_url(arena: &AstArena, ast: u32) -> Option<String> {
    let token = arena.last_child.get(ast);
    if token == 0 || arena.data_types.get(token) != EnumToken::CommentTokenType || !arena.starts_with(token, "val", "/*# sourceMappingURL=") {
        return None;
    }
    let value = arena.resolve_string(arena.string_value.get(token));
    Some(value["/*# sourceMappingURL=".len()..].trim_end_matches("*/").trim().to_string())
}

/// read the input source map of the stylesheet (the first source of the arena): the option `inputSourceMap` (its json
/// or a `data:` url), or the `data:` url of the `sourceMappingURL` comment that ends the stylesheet. a `.map` file is not
/// loaded: `transform()` loads it and passes its content as the option. without them, the input source map of the
/// source file is used (an arena imported with its source maps)
fn root_input_source_map(arena: &AstArena, root: u32, options: &RenderOptions) -> Option<(u32, Rc<SourceMap>)> {
    let src_id = *arena.sources.borrow().first()?;
    let sources = options.sources_map.clone().unwrap_or_else(|| arena.source_files.clone());
    let source_id = sources.borrow().get(src_id)?.id;
    let map = match options.input_source_map.as_deref() {
        Some(map) if !is_source_map_file(map) => map.to_string(),
        // the file of the option is not loaded: the comment is read instead. the url of a file is loaded by transform()
        _ if arena.data_types.get(root) == EnumToken::StyleSheetNodeType => {
            source_mapping_url(arena, root).filter(|url| url.starts_with("data:"))?
        }
        _ => return None,
    };
    SourceMap::parse(&map).ok().map(|map| (source_id, Rc::new(map)))
}

/// the options that change the rendered value of a token (`renderSignature()`): the values rendered with options that
/// have the same signature are identical. the other options (indentation of the nodes, source maps, ...) only change
/// the rendering of the nodes. `minify_values` defaults to `minify`, `convert_color` to `true`
#[derive(PartialEq)]
pub struct RenderSignature {
    /// minify values, minify, remove comments, preserve license
    flags: u8,
    convert_color: ConvertColor,
    hdr_fallback: Option<u8>,
    indent: Box<str>,
}

impl RenderSignature {
    fn flags(options: &RenderOptions) -> u8 {
        (options.minify_values.or(options.minify) == Some(true)) as u8
            | ((options.minify == Some(true)) as u8) << 1
            | ((options.remove_comments == Some(true)) as u8) << 2
            | ((options.preserve_license == Some(true)) as u8) << 3
    }

    fn convert_color(options: &RenderOptions) -> ConvertColor {
        options.convert_color.unwrap_or(ConvertColor::Bool(true))
    }

    fn new(options: &RenderOptions) -> Self {
        Self { flags: Self::flags(options), convert_color: Self::convert_color(options), hdr_fallback: options.hdr_fallback, indent: options.indent.as_deref().unwrap_or("").into() }
    }

    /// the signature of the options: no string is created
    fn matches(&self, options: &RenderOptions) -> bool {
        self.flags == Self::flags(options)
            && self.convert_color == Self::convert_color(options)
            && self.hdr_fallback == options.hdr_fallback
            && *self.indent == *options.indent.as_deref().unwrap_or("")
    }
}

/// the rendered value of an hdr color that cannot be converted: the converted copy of the declaration is not rendered,
/// it would not be a fallback. the character cannot be part of the css: the memoized values keep it
const HDR_FALLBACK_FAILURE: char = '\u{0}';

/// the converted copy of a declaration that contains an hdr color (`EnumAstNodeStatus::HdrColor`), rendered before it
/// with `Features::LOWER_HDR_COLORS` (`renderHdrFallback()`): `name:value`, its hdr colors converted to `hdr_color_type`.
/// `None` when the feature is off, when the declaration has no hdr color or when one of its hdr colors cannot be
/// converted. the copy is not inserted in the ast: each render renders it once
fn render_hdr_fallback(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache) -> Option<String> {
    if arena.flags.get(node) & EnumAstNodeStatus::HdrColor == 0 || !options.has_feature(Features::LOWER_HDR_COLORS) {
        return None;
    }
    let fallback = RenderOptions { hdr_fallback: Some(options.hdr_color_type.unwrap_or(hdrConversionColorType)), ..options.clone() };
    let reducer = Reducer::new(&fallback, Some(cache));
    let rendered = render_declaration(arena, node, &fallback, cache, &reducer);
    if rendered.contains(HDR_FALLBACK_FAILURE) {
        None
    } else {
        Some(rendered.to_string())
    }
}

/// the memo of the values of an arena rendered with options (`renderMemo()`), shared by everything that renders the
/// tokens of the arena (the parser, the minifier, the shorthands and the renderer), see [`ArenaMemos`]. one memo per
/// signature of the options that change the rendered values (see [`RenderSignature`]): the options are not altered.
/// the typescript lookup remembers the last options object: an address can be reused by other options here, the
/// signature is compared instead
pub fn render_memo(arena: &AstArena, options: &RenderOptions) -> Rc<RefCell<RenderMemo>> {
    let mut memos = ArenaMemos::of(arena);
    if let Some((_, memo)) = memos.render.iter().find(|(signature, _)| signature.matches(options)) {
        return memo.clone();
    }
    let memo: Rc<RefCell<RenderMemo>> = Rc::default();
    memos.render.push((RenderSignature::new(options), memo.clone()));
    memo
}

/// render memo of the tokens (`getRenderMemo()`): the memo of the cache if the tokens are rendered with the options of
/// the cache, the memo of the arena otherwise (see [`render_memo`])
fn get_render_memo(arena: &AstArena, cache: Option<&RenderCache>, options: &RenderOptions) -> Rc<RefCell<RenderMemo>> {
    match cache {
        Some(c) if std::ptr::eq(c.options, options) => c.memo.clone(),
        _ => render_memo(arena, options),
    }
}

/// a rendered string: a memoized string is shared, not copied
pub enum Rendered {
    /// a string that is not memoized
    Owned(String),
    /// a memoized string
    Shared(Rc<str>),
}

impl std::ops::Deref for Rendered {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Rendered::Owned(s) => s,
            Rendered::Shared(s) => s,
        }
    }
}

impl std::fmt::Display for Rendered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}

impl From<Rendered> for String {
    fn from(r: Rendered) -> String {
        match r {
            Rendered::Owned(s) => s,
            Rendered::Shared(s) => s.to_string(),
        }
    }
}

/// source map records collected while rendering
#[derive(Default)]
struct SourceMapRecords {
    sources: Vec<u32>,
    /// `[position in the generated css, source id, original line, original column]`, see [`generated_positions`]
    maps: Vec<[i64; 4]>,
    /// the last position read by [`SourceMapRecords::follows_at`]: source id, utf-16 offset, byte offset
    cursor: (u32, usize, usize),
}

impl SourceMapRecords {
    /// true if the character before a position of the source is `@`
    fn follows_at(&mut self, source: &SourceFile, position: u32) -> bool {
        let Some(previous) = (position as usize).checked_sub(1) else {
            return false;
        };
        let content = source.content.borrow();
        if source.line_starts.borrow().utf8.is_some() {
            return content.as_bytes().get(previous) == Some(&b'@');
        }
        // utf-16 offsets: the content is read from the last position
        let (id, mut units, mut bytes) = self.cursor;
        if id != source.id || units > previous {
            (units, bytes) = (0, 0);
        }
        for c in content[bytes..].chars() {
            if units >= previous {
                break;
            }
            units += c.len_utf16();
            bytes += c.len_utf8();
        }
        self.cursor = (source.id, units, bytes);
        units == previous && content.as_bytes().get(bytes) == Some(&b'@')
    }
}

fn add_source(sourcemaps: &mut SourceMapRecords, src_id: u32) {
    if !sourcemaps.sources.contains(&src_id) {
        sourcemaps.sources.push(src_id);
    }
}

/// copy of the options with the defaults of the missing options. the warnings of the deprecated options are added to
/// `warnings`
pub fn resolve_render_options(options: &RenderOptions, warnings: Option<&mut Vec<ErrorDescription>>) -> RenderOptions {
    let minify = options.minify.unwrap_or(true);
    let beautify = options.beautify.unwrap_or(!minify);
    let mut o = options.clone();
    o.indent.get_or_insert_with(|| if beautify { " ".into() } else { String::new() });
    o.new_line.get_or_insert_with(|| if beautify { "\n".into() } else { String::new() });
    // the empty nodes are removed when the output is minified, unless the features are set
    o.features.get_or_insert(if minify { Features::DEFAULT } else { Features::DEFAULT & !Features::REMOVE_EMPTY_RULES });
    o.remove_comments.get_or_insert(minify);
    if minify && o.minify.is_none() {
        o.minify = Some(true);
    }
    o.minify_values.get_or_insert(true);
    o.sourcemap.get_or_insert(SourceMapOption::Off);
    o.convert_color.get_or_insert(ConvertColor::Bool(true));
    // the deprecated options `expandNestingRules` and `removeEmpty` set their flag, a warning is reported
    let deprecations = resolve_features(&mut o);
    if let Some(warnings) = warnings {
        warnings.extend(deprecations);
    }
    o.preserve_license.get_or_insert(false);
    o
}

/// token reducer: the comments are removed according to the options (`createReducer()`)
pub struct Reducer<'a> {
    /// the render options
    pub options: &'a RenderOptions,
    /// render state. the memo keys contain interned string ids: the memo is valid for one arena
    pub cache: Option<&'a RenderCache>,
}

impl<'a> Reducer<'a> {
    /// a reducer with the render options
    pub fn new(options: &'a RenderOptions, cache: Option<&'a RenderCache>) -> Self {
        Self { options, cache }
    }

    fn reduce(&self, arena: &AstArena, acc: &mut String, curr: u32) {
        let o = self.options;
        if arena.data_types.get(curr) == EnumToken::CommentTokenType && o.remove_comments == Some(true) {
            if o.preserve_license != Some(true) || !arena.string_starts_with(arena.string_value.get(curr), "/*!") {
                return;
            }
            acc.push_str(&arena.resolve_string(arena.string_value.get(curr)));
            return;
        }
        if !render_simple_into(arena, curr, acc) {
            acc.push_str(&render_value_with(arena, curr, o, self.cache, Some(self)));
        }
    }
}

/// `isFused()`: true if the characters around an offset belong to the same token when the css is parsed: two names
/// (`red` and `solid`), a number and a name or a number (`2` and `auto`, `2` and `.5`)
pub fn is_fused(value: &str, offset: usize) -> bool {
    let bytes = value.as_bytes();
    if offset == 0 || offset >= bytes.len() {
        return false;
    }
    // a letter, a digit, `-`, `_` or a non ascii character
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || byte >= 0x80;
    let (a, b) = (bytes[offset - 1], bytes[offset]);
    // `a/**/(b)` is not the function `a(b)`
    is_name(a) && (is_name(b) || matches!(b, b'\\' | b'(') || (a.is_ascii_digit() && b == b'.'))
}

/// `appendToken()`: append a rendered token to a value. a token that is not preceded by a whitespace may be merged with
/// the token that precedes it, when a function is rendered as a name or a number, or when a comment is removed: they
/// are separated by a whitespace. `rgb(255 0 0)solid` is `red solid`
fn append_token(arena: &AstArena, value: &mut String, token: u32, append: impl FnOnce(&mut String)) {
    append_token_after(arena, value, arena.previous_sibling.get(token), append);
}

/// `separateToken()`: see [`append_token`]. `previous` is the token that precedes the appended token, or 0
fn append_token_after(arena: &AstArena, value: &mut String, previous: u32, append: impl FnOnce(&mut String)) {
    let offset = value.len();
    append(value);
    // most of the tokens are preceded by a whitespace or a comma: the characters are not read
    if previous != 0
        && !matches!(arena.data_types.get(previous), EnumToken::WhitespaceTokenType | EnumToken::CommaTokenType)
        && is_fused(value, offset)
    {
        value.insert(offset, ' ');
    }
}

/// append a token without children that renders its value as is (idents, strings, literals, separators, numbers): the
/// value is written to the output, no string is created. false for the other tokens (see `render_token()`)
fn render_simple_into(arena: &AstArena, token: u32, out: &mut String) -> bool {
    if arena.first_token.get(token) != 0 || arena.first_child.get(token) != 0 {
        return false;
    }
    match arena.data_types.get(token) {
        EnumToken::CssTypeTokenType
        | EnumToken::UrlTokenTokenType
        | EnumToken::HashTokenType
        | EnumToken::IdenTokenType
        | EnumToken::StringTokenType
        | EnumToken::LiteralTokenType
        | EnumToken::UniCodeRange
        | EnumToken::DashedIdenTokenType
        | EnumToken::PseudoPageTokenType
        | EnumToken::ClassSelectorTokenType => arena.with_string(arena.string_value.get(token), |v| out.push_str(v)),
        EnumToken::NestingSelectorTokenType => out.push('&'),
        EnumToken::DescendantCombinatorTokenType | EnumToken::WhitespaceTokenType => out.push(' '),
        EnumToken::ColonTokenType => out.push(':'),
        EnumToken::SemiColonTokenType => out.push(';'),
        EnumToken::CommaTokenType => out.push(','),
        // no fraction: no child. NaN and the infinities are calculations, see render_non_finite()
        EnumToken::NumberTokenType if !arena.numeric_value.get(token).is_finite() => out.push_str(&render_non_finite(arena, token, "")),
        // in a calculation, the sign of zero is significant: `calc(1px / -0)`
        EnumToken::NumberTokenType if is_negative_zero(arena.numeric_value.get(token)) => {
            out.push_str(if calculation_context(arena, token) == CalculationContext::None { "0" } else { "-0" })
        }
        EnumToken::NumberTokenType => crate::syntax::syntax::with_minified_number(arena.numeric_value.get(token), |v| out.push_str(v)),
        _ => return false,
    }
    true
}

/// renders nodes with the same options (`NodeRenderer`): the size of the rendered node
pub struct NodeRenderer {
    options: RenderOptions,
    /// resolved options: boxed, the cache refers to them
    resolved: Box<RenderOptions>,
    /// render state: the memo of the arena (see [`ArenaMemos`])
    cache: RenderCache,
    /// arena the cache is valid for
    arena: *const AstArena,
    /// the string ids the cache is valid for, see [`Arena::string_epoch`](crate::ast::arena::Arena::string_epoch). the
    /// epochs are never reused: an arena allocated at the address of a dropped one has another epoch
    epoch: u64,
    direct: bool,
    /// output buffer, reused by the renders: only the size of the output is read
    writer: Writer,
    indents: Vec<String>,
}

impl NodeRenderer {
    /// a renderer with options
    pub fn new(options: &RenderOptions) -> Self {
        let resolved = Box::new(resolve_render_options(options, None));
        let direct = !resolved.has_feature(Features::EXPAND_NESTING_RULES)
            && resolved.with_parents != Some(true)
            && matches!(resolved.sourcemap, None | Some(SourceMapOption::Off))
            && resolved.output.is_none();
        // replaced by the memo of the arena on first use, see size()
        let cache = RenderCache::new(Rc::default(), &resolved);
        Self { options: options.clone(), resolved, cache, arena: std::ptr::null(), epoch: 0, direct, writer: Writer::new(DEFAULT_CAPACITY), indents: Vec::new() }
    }

    /// rendered size of a node, in utf-16 code units
    pub fn size(&mut self, arena: &AstArena, node: u32) -> usize {
        if !std::ptr::eq(self.arena, arena) || self.epoch != arena.string_epoch() {
            // the memo of the arena (see ArenaMemos): replaced when the strings of the arena are renumbered
            self.cache = RenderCache::new(render_memo(arena, &self.resolved), &self.resolved);
            self.arena = arena;
            self.epoch = arena.string_epoch();
        }
        if !self.direct {
            return do_render_with(arena, node, &self.options, None, Some(self.cache.memo.clone())).code_length;
        }
        let reducer = Reducer::new(&self.resolved, Some(&self.cache));
        // the size is computed from the sizes of the parts: the node is not rendered
        let (size, _) = node_size(arena, node, &self.resolved, &reducer, &self.cache, 0);
        if size_check() {
            self.writer.reset();
            render_ast_node(arena, node, &self.resolved, None, &reducer, &self.cache, &mut self.writer, 0, &mut self.indents);
            assert_eq!(size, self.writer.code_length(), "computed size of node {} differs from its rendered size", node);
        }
        size
    }
}

/// `CSS_PARSER_CHECK_SIZE`: the computed sizes are checked against the rendered sizes (tests)
fn size_check() -> bool {
    use std::sync::OnceLock;
    static CHECK: OnceLock<bool> = OnceLock::new();
    *CHECK.get_or_init(|| std::env::var_os("CSS_PARSER_CHECK_SIZE").is_some())
}

const OUTPUT_PADDING: usize = 1 << 12;

/// capacity of the buffer a node is rendered to
pub fn output_capacity(arena: &AstArena, node: u32) -> usize {
    let length = if arena.data_types.get(node) == EnumToken::StyleSheetNodeType {
        arena.input_lengths.borrow().get(&node).copied().unwrap_or(0) as usize
    } else if arena.flags.get(node) & EnumAstNodeStatus::HasLocation != 0 {
        (arena.get_span_end(node) - arena.get_span_start(node)) as usize
    } else {
        0
    };
    if length > 0 {
        length + OUTPUT_PADDING
    } else {
        DEFAULT_CAPACITY
    }
}

/// render an ast (`doRender()`)
pub fn do_render(arena: &AstArena, data: u32, options: &RenderOptions, mapping: Option<&RenderMapping>) -> RenderResult {
    do_render_with(arena, data, options, mapping, None)
}

/// render an ast with the rendered values of a memo (see [`NodeRenderer`]). without a memo, the memo of the arena is
/// used (see [`render_memo`])
pub fn do_render_with(arena: &AstArena, data: u32, options: &RenderOptions, mapping: Option<&RenderMapping>, memo: Option<Rc<RefCell<RenderMemo>>>) -> RenderResult {
    // the warnings of the deprecated options, reported in the errors of the result
    let mut deprecations: Vec<ErrorDescription> = Vec::new();
    let mut options = resolve_render_options(options, Some(&mut deprecations));
    let capacity = output_capacity(arena, data);
    // the stylesheet of the node: its last comment may be the url of the input source map
    let mut root = data;
    while arena.parents.get(root) != 0 {
        root = arena.parents.get(root);
    }
    let mut data = data;
    let expand_nesting = options.has_feature(Features::EXPAND_NESTING_RULES)
        && matches!(arena.data_types.get(data), EnumToken::StyleSheetNodeType | EnumToken::AtRuleNodeType | EnumToken::RuleNodeType)
        && arena.flags.get(data) & EnumAstNodeStatus::HasChildren != 0;
    let mut sheet = 0u32;
    if options.with_parents == Some(true) || expand_nesting {
        let mut parent = arena.parents.get(data);
        sheet = arena.create_style_sheet();
        data = arena.clone_node_deep(data, true, None);
        if options.with_parents == Some(true) {
            while parent != 0 {
                let clone = arena.clone_node_deep(parent, false, None);
                arena.append_child(clone, data);
                data = clone;
                parent = arena.parents.get(parent);
            }
        }
        arena.append_child(sheet, data);
        if expand_nesting {
            data = arena.expand(data);
        }
    }
    let start_time = now();
    let with_map = !matches!(options.sourcemap, None | Some(SourceMapOption::Off));
    let mut sourcemaps = if with_map { Some(SourceMapRecords::default()) } else { None };
    let mut writer = Writer::new(capacity);
    let indent = options.indent.clone().unwrap_or_default();
    let new_line = options.new_line.clone().unwrap_or_default();
    let cwd = options.cwd.clone().unwrap_or_default();
    if let Some(mapping) = mapping {
        let mut code = String::new();
        if let Some(import_mapping) = &mapping.import_mapping {
            let base = match &options.output {
                Some(output) => dirname(output),
                None => dirname(options.src.as_deref().unwrap_or("")),
            };
            let absolute_path = resolve(&base, &cwd, None).absolute;
            for (key, value) in import_mapping {
                let mut key = resolve(&resolve(key, &cwd, None).absolute, &absolute_path, None).relative;
                if !key.starts_with('/') && !key.starts_with('.') {
                    key = format!("./{}", key);
                }
                let body = value.iter().map(|(k, v)| format!("{}{}:{}{};", indent, v, indent, k)).collect::<Vec<_>>().join(&new_line);
                code.push_str(&format!(":import(\"{}\"){}{{{}{}{}}}{}", key, indent, new_line, body, new_line, new_line));
            }
        }
        let body = mapping.mapping.iter().map(|(k, v)| format!("{}{}:{}{};", indent, k, indent, v)).collect::<Vec<_>>().join(&new_line);
        code.push_str(&format!(":export{}{{{}{}{}}}{}", indent, new_line, body, new_line, new_line));
        writer.write(&code);
    }
    if let Some(output) = &options.output {
        options.output = Some(resolve(output, &cwd, None).absolute);
    }
    // identical values are rendered once. the memo is valid for these options only: by default, the memo of the arena
    // shared by the parser, the minifier and the renderer (see ArenaMemos)
    let mut cache = RenderCache::new(memo.unwrap_or_else(|| render_memo(arena, &options)), &options);
    if with_map {
        cache.input_source = root_input_source_map(arena, root, &options);
    }
    let reducer = Reducer::new(&options, Some(&cache));
    let mut indents: Vec<String> = Vec::new();
    render_ast_node(
        arena,
        data,
        &options,
        sourcemaps.as_mut(),
        &reducer,
        &cache,
        &mut writer,
        0,
        &mut indents,
    );
    let total = Millis(now() - start_time);
    if sheet != 0 {
        arena.detach(data);
    }
    let mut map: Option<SourceMap> = None;
    if let Some(records) = sourcemaps {
        let mut sourcemap = SourceMap::new();
        // the sources of the parse, or the source files of the arena
        let sources = options.sources_map.clone().unwrap_or_else(|| arena.source_files.clone());
        for &source_id in &records.sources {
            if let Some(source) = sources.borrow().get(source_id) {
                let content = source.content.borrow().clone();
                sourcemap.add_source_content(source.id as i64, source.file.as_deref(), Some(&content));
            }
        }
        let _ = sourcemap.add(&generated_positions(&writer, &records.maps));
        if options.sourcemap == Some(SourceMapOption::Inline) {
            writer.write(&format!("\n/*# sourceMappingURL={} */", sourcemap.to_url()));
        }
        map = Some(sourcemap);
    }
    let code_length = writer.code_length();
    RenderResult { bytes: writer.into_bytes(), errors: deprecations, total, map, code_length }
}

/// update the source map with the location of a node
///
/// - `offset`: position of the node in the generated css, in UTF-16 code units
#[allow(clippy::too_many_arguments)]
fn update_source_map(
    arena: &AstArena,
    node: u32,
    options: &RenderOptions,
    cache: &RenderCache,
    sourcemaps: &mut SourceMapRecords,
    offset: usize,
) {
    if arena.flags.get(node) & EnumAstNodeStatus::HasLocation != 0 {
        let mut src_id = arena.get_source(node);
        // the sources of the parse, or the source files of the arena
        let sources = options.sources_map.clone().unwrap_or_else(|| arena.source_files.clone());
        let Some(source) = sources.borrow().get(src_id) else {
            return;
        };
        let input_source_map = match &cache.input_source {
            Some((id, map)) if *id == src_id => Some(map.clone()),
            _ => source.get_input_source_map(),
        };
        let mut start = arena.get_span_start(node);
        // the location of an at-rule follows `@`
        if matches!(arena.data_types.get(node), EnumToken::AtRuleNodeType | EnumToken::KeyframesAtRuleNodeType)
            && sourcemaps.follows_at(&source, start)
        {
            start -= 1;
        }
        let (mut line, mut column) = source.line_starts.borrow().get_offsets(start);
        let records = input_source_map.and_then(|m| {
            let mut m = (*m).clone();
            m.find(line as i64, column as i64)
        });
        if let Some(records) = records {
            for (file, l, c, content) in records {
                let mut new_id: Option<u32> = None;
                let mut source_file_name: Option<String> = file.as_deref().filter(|f| !f.is_empty()).map(String::from);
                line = l as u32;
                column = c as u32;
                let source_content: Option<String> = content.as_deref().filter(|c| !c.is_empty()).map(String::from);
                if let (Some(name), Some(output)) = (source_file_name.clone(), options.output.as_ref()) {
                    if !name.starts_with("data:") {
                        let cached = cache.paths.borrow().get(&name).cloned();
                        let resolved = match cached {
                            Some(p) => p,
                            None => {
                                let cwd = options.cwd.clone().unwrap_or_default();
                                let absolute = resolve(&dirname(output), &cwd, None).absolute;
                                let absolute_source_path = resolve(&dirname(options.src.as_deref().unwrap_or("")), &cwd, None).absolute;
                                let absolute_source_file_name = resolve(&name, &absolute_source_path, None).absolute;
                                let p = resolve(&absolute_source_file_name, &absolute, None).relative;
                                cache.paths.borrow_mut().insert(name.clone(), p.clone());
                                p
                            }
                        };
                        source_file_name = Some(resolved);
                    }
                }
                for (id, f) in sources.borrow().iter() {
                    if f.file.as_deref() == source_file_name.as_deref() {
                        new_id = Some(*id);
                        break;
                    }
                    if source_file_name.is_none() && Some(&**f.content.borrow()) == source_content.as_deref() {
                        new_id = Some(*id);
                        break;
                    }
                }
                let new_id = match new_id {
                    Some(id) => id,
                    None => {
                        let s = SourceFile::new(Rc::from(source_content.as_deref().unwrap_or("")), Vec::new(), source_file_name.as_deref().map(Rc::from));
                        sources.borrow_mut().insert(s.id, s.clone());
                        s.id
                    }
                };
                src_id = new_id;
                add_source(sourcemaps, src_id);
                sourcemaps.maps.push([offset as i64, src_id as i64, line as i64, column as i64]);
            }
        } else {
            add_source(sourcemaps, src_id);
            sourcemaps.maps.push([offset as i64, src_id as i64, line as i64, column as i64]);
        }
    }
}

/// the line and the column of the generated positions: `[line, column, source, original line, original column]`. the
/// positions are in ascending order
fn generated_positions(writer: &Writer, maps: &[[i64; 4]]) -> Vec<[i64; 5]> {
    let mut result = Vec::with_capacity(maps.len());
    let buffer = &writer.buffer;
    let mut line = 1;
    // the position of the byte, and the start of the line, in UTF-16 code units
    let mut position = 0;
    let mut line_start = 0;
    let mut index = 0;
    for (i, &byte) in buffer.iter().enumerate() {
        // continuation byte
        if byte & 0xc0 == 0x80 {
            continue;
        }
        while index < maps.len() && maps[index][0] <= position {
            let [_, src_id, ln, col] = maps[index];
            result.push([line, position - line_start + 1, src_id, ln, col]);
            index += 1;
        }
        if index == maps.len() {
            break;
        }
        // a character encoded with 4 bytes is a surrogate pair
        position += if byte >= 0xf0 { 2 } else { 1 };
        // \n \r \r\n
        if byte == 0xa || (byte == 0xd && buffer.get(i + 1) != Some(&0xa)) {
            line += 1;
            line_start = position;
        }
    }
    result
}

/// write an interned string (copied from the string table when ascii)
fn write_string(arena: &AstArena, id: u32, writer: &mut Writer) {
    if arena.string_length(id) == 0 {
        return;
    }
    if arena.copy_string_ascii(id, &mut writer.buffer) < 0 {
        writer.write(&arena.resolve_string(id));
    }
}

/// a selector or the prelude of an at-rule without the comments that are removed, see [`strip_comments`]. none when
/// there is nothing to remove: the string is not created
fn without_comments(arena: &AstArena, id: u32, options: &RenderOptions, selector: bool) -> Option<String> {
    // computed once per string
    if options.remove_comments != Some(true) || !arena.string_flag(id, StringFlag::Comment, |value| value.contains("/*")) {
        return None;
    }
    Some(arena.with_string(id, |value| strip_comments(value, options.preserve_license == Some(true), selector)))
}

/// write a selector or the prelude of an at-rule
fn write_prelude(arena: &AstArena, id: u32, options: &RenderOptions, selector: bool, writer: &mut Writer) {
    let length = writer.length();
    let extra = writer.extra;
    let separator = options.indent.as_deref().filter(|indent| !indent.is_empty()).unwrap_or(" ");
    if !selector && arena.string_length(id) > 0 {
        writer.write(separator);
    }
    let start = writer.length();
    write_string(arena, id, writer);
    // the comments are looked up in the bytes that are written: the string is not created
    if options.remove_comments != Some(true) || !writer.buffer[start..].windows(2).any(|w| w == b"/*") {
        return;
    }
    let value = arena.with_string(id, |value| strip_comments(value, options.preserve_license == Some(true), selector));
    writer.truncate(length, extra);
    // the prelude of an at-rule is separated from its name, unless it only contained comments
    if !value.is_empty() {
        if !selector {
            writer.write(separator);
        }
        writer.write(&value);
    }
}

/// the length of a selector or of the prelude of an at-rule with its separator, see [`write_prelude`]
fn prelude_length(arena: &AstArena, id: u32, options: &RenderOptions, selector: bool) -> usize {
    let length = without_comments(arena, id, options, selector).map_or_else(|| arena.string_length(id), |value| units(&value));
    if selector || length == 0 {
        length
    } else {
        length + options.indent.as_deref().filter(|indent| !indent.is_empty()).map_or(1, units)
    }
}

/// render an ast node to the writer
#[allow(clippy::too_many_arguments)]
fn render_ast_node(
    arena: &AstArena,
    data: u32,
    options: &RenderOptions,
    mut sourcemaps: Option<&mut SourceMapRecords>,
    reducer: &Reducer,
    cache: &RenderCache,
    writer: &mut Writer,
    level: usize,
    indents: &mut Vec<String>,
) {
    let opt_indent = options.indent.clone().unwrap_or_default();
    if indents.len() < level + 1 {
        indents.push(opt_indent.repeat(level));
    }
    if indents.len() < level + 2 {
        indents.push(opt_indent.repeat(level + 1));
    }
    let indent = indents[level].clone();
    let typ = arena.data_types.get(data);
    let new_line = options.new_line.clone().unwrap_or_default();
    match typ {
        EnumToken::DeclarationNodeType => {
            // the converted copy of a declaration that contains an hdr color is rendered before it
            if arena.flags.get(data) & EnumAstNodeStatus::HdrColor != 0 {
                if let Some(fallback) = render_hdr_fallback(arena, data, options, cache) {
                    writer.write(&format!("{fallback};{new_line}{indent}"));
                }
            }
            write_string(arena, arena.name.get(data), writer);
            writer.write_byte(0x3a);
            writer.write(&opt_indent);
            writer.write(&render_declaration_value(arena, data, options.minify_values == Some(true), reducer, beautifies(options)));
        }
        EnumToken::CommentNodeType | EnumToken::CDOCOMMNodeType => {
            let id = arena.string_value.get(data);
            if arena.string_starts_with(id, "/*# sourceMappingURL=") {
                return;
            }
            if options.remove_comments != Some(true) || (options.preserve_license == Some(true) && arena.string_starts_with(id, "/*!")) {
                write_string(arena, id, writer);
            }
        }
        EnumToken::StyleSheetNodeType => {
            let mut empty = true;
            let mut node = arena.first_child.get(data);
            while node != 0 {
                let mark = writer.length();
                let mark_extra = writer.extra;
                if !empty && !new_line.is_empty() {
                    writer.write(&new_line);
                }
                let start = writer.length();
                render_ast_node(arena, node, options, sourcemaps.as_deref_mut(), reducer, cache, writer, level, indents);
                if writer.length() == start {
                    writer.truncate(mark, mark_extra);
                    node = arena.next_sibling.get(node);
                    continue;
                }
                empty = false;
                node = arena.next_sibling.get(node);
            }
        }
        EnumToken::AtRuleNodeType | EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType | EnumToken::KeyframesAtRuleNodeType => {
            let is_at_rule = typ == EnumToken::AtRuleNodeType || typ == EnumToken::KeyframesAtRuleNodeType;
            let name_id = arena.name.get(data);
            let value_id = arena.string_value.get(data);
            let start = writer.length();
            let start_extra = writer.extra;
            let mappings = sourcemaps.as_ref().map_or(0, |sm| sm.maps.len());
            if !indent.is_empty() && !new_line.is_empty() {
                writer.write(&new_line);
            }
            if !indent.is_empty() {
                writer.write(&indent);
            }
            if let Some(sm) = sourcemaps.as_deref_mut() {
                update_source_map(arena, data, options, cache, sm, writer.code_length());
            }
            if is_at_rule {
                writer.write_byte(0x40);
                write_string(arena, name_id, writer);
                write_prelude(arena, value_id, options, false, writer);
                if arena.flags.get(data) & EnumAstNodeStatus::HasChildren == 0 {
                    writer.write_byte(0x3b);
                    return;
                }
            } else {
                write_prelude(arena, name_id, options, true, writer);
            }
            if !opt_indent.is_empty() {
                writer.write(&opt_indent);
            }
            writer.write_byte(0x7b);
            let indent_sub = indents[level + 1].clone();
            let body = writer.length();
            let record_declaration_source_map = typ == EnumToken::AtRuleNodeType;
            let mut semicolon = false;
            let mut node = arena.first_child.get(data);
            while node != 0 {
                let next = arena.next_sibling.get(node);
                let node_type = arena.data_types.get(node);
                if node_type == EnumToken::DeclarationNodeType && sourcemaps.is_none() {
                    if semicolon {
                        writer.write_byte(0x3b);
                    }
                    if !new_line.is_empty() {
                        writer.write(&new_line);
                    }
                    if !indent_sub.is_empty() {
                        writer.write(&indent_sub);
                    }
                    // the converted copy of a declaration that contains an hdr color is written before it
                    if arena.flags.get(node) & EnumAstNodeStatus::HdrColor != 0 {
                        if let Some(fallback) = render_hdr_fallback(arena, node, options, cache) {
                            writer.write(&format!("{fallback};{new_line}{indent_sub}"));
                        }
                    }
                    write_declaration(arena, node, options, cache, reducer, writer);
                    semicolon = true;
                    node = next;
                    continue;
                }
                let str: String;
                if node_type == EnumToken::CommentNodeType {
                    let comment_id = arena.string_value.get(node);
                    if options.remove_comments == Some(true) && (options.preserve_license != Some(true) || !arena.string_starts_with(comment_id, "/*!")) {
                        node = next;
                        continue;
                    }
                    str = arena.resolve_string(comment_id).to_string();
                } else if node_type == EnumToken::DeclarationNodeType {
                    let rendered: String = render_declaration(arena, node, options, cache, reducer).into();
                    // the converted copy of a declaration that contains an hdr color is rendered before it
                    str = match if arena.flags.get(node) & EnumAstNodeStatus::HdrColor != 0 { render_hdr_fallback(arena, node, options, cache) } else { None } {
                        Some(fallback) => format!("{fallback};{new_line}{indent_sub}{rendered}"),
                        None => rendered,
                    };
                } else {
                    let mark = writer.length();
                    if semicolon {
                        writer.write_byte(0x3b);
                    }
                    let child_start = writer.length();
                    render_ast_node(arena, node, options, sourcemaps.as_deref_mut(), reducer, cache, writer, level + 1, indents);
                    if writer.length() == child_start {
                        writer.buffer.truncate(mark);
                        node = next;
                        continue;
                    }
                    semicolon = ends_with_semicolon(arena, node, writer);
                    if semicolon {
                        writer.buffer.pop();
                    }
                    node = next;
                    continue;
                }
                if str.is_empty() {
                    node = next;
                    continue;
                }
                if semicolon {
                    writer.write_byte(0x3b);
                }
                if !new_line.is_empty() {
                    writer.write(&new_line);
                }
                if !indent_sub.is_empty() {
                    writer.write(&indent_sub);
                }
                if let Some(sm) = sourcemaps.as_deref_mut() {
                    if node_type == EnumToken::DeclarationNodeType && record_declaration_source_map {
                        update_source_map(arena, node, options, cache, sm, writer.code_length());
                    }
                }
                writer.write(&str);
                if node_type == EnumToken::DeclarationNodeType {
                    semicolon = true;
                } else {
                    semicolon = writer.last_byte() == 0x3b;
                    if semicolon {
                        writer.buffer.pop();
                    }
                }
                node = next;
            }
            if options.has_feature(Features::REMOVE_EMPTY_RULES)
                && writer.length() == body
                && !(typ == EnumToken::AtRuleNodeType
                    && (arena.string_equals(name_id, "apply") || arena.string_equals(name_id, "mixin") || arena.string_equals(name_id, "function")))
            {
                if let Some(sm) = sourcemaps {
                    sm.maps.truncate(mappings);
                }
                writer.truncate(start, start_extra);
                return;
            }
            if !new_line.is_empty() {
                writer.write(&new_line);
            }
            if !indent.is_empty() {
                writer.write(&indent);
            }
            writer.write_byte(0x7d);
        }
        _ => {}
    }
}

/// true if a rendered child node ends with a semicolon
fn ends_with_semicolon(arena: &AstArena, node: u32, writer: &Writer) -> bool {
    match arena.data_types.get(node) {
        EnumToken::AtRuleNodeType | EnumToken::KeyframesAtRuleNodeType => arena.flags.get(node) & EnumAstNodeStatus::HasChildren == 0,
        EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType => false,
        _ => writer.last_byte() == 0x3b,
    }
}

/// the values of the custom properties and of `initial-value` are not minified
fn is_unminified_declaration(arena: &AstArena, node: u32) -> bool {
    arena.starts_with(node, "nam", "--") || arena.string_equals(arena.name.get(node), "initial-value")
}

/// render a declaration: `name:value`, without the semicolon
/// the math functions that are not a calculation context: their arguments are not calculations (`minmax(NaN*1px, 1fr)`
/// is invalid)
const NOT_CALCULATION_FUNCTIONS: [&str; 3] = ["minmax", "repeat", "fit-content"];

/// where a token is rendered, see [`render_non_finite`]
#[derive(PartialEq)]
enum CalculationContext {
    /// not in a calculation: `calc()` is added
    None,
    /// an argument of a math function: `calc(NaN*1px)`, `min(1px, NaN*1px)`
    Argument,
    /// an operand of an operator: `calc(2 / (NaN*1px))`
    Operand,
}

/// the calculation context of a token: the math function or the operator that contains it
fn calculation_context(arena: &AstArena, token: u32) -> CalculationContext {
    let mut parent = arena.get_parent(token);
    while parent != 0 {
        match arena.data_types.get(parent) {
            EnumToken::ListTokenType => parent = arena.get_parent(parent),
            EnumToken::BinaryExpressionTokenType => return CalculationContext::Operand,
            EnumToken::MathFunctionTokenType => {
                let name = arena.resolve_string(arena.lower_string_id(arena.string_value.get(parent)));
                return if NOT_CALCULATION_FUNCTIONS.contains(&name.as_str()) { CalculationContext::None } else { CalculationContext::Argument };
            }
            _ => return CalculationContext::None,
        }
    }
    CalculationContext::None
}

/// render a number, a percentage or a dimension that is NaN or infinite: a calculation (`NaN*1px`, `1/0*1rad`), in
/// `calc()` outside of a math function. `NaNpx` and `NaN` are identifiers, not numbers
fn render_non_finite(arena: &AstArena, token: u32, unit: &str) -> String {
    let value = arena.numeric_value.get(token);
    let number = if value.is_nan() { "NaN" } else if value > 0.0 { "1/0" } else { "-1/0" };
    let result = if unit.is_empty() { number.to_string() } else { format!("{number}*1{unit}") };
    match calculation_context(arena, token) {
        CalculationContext::Argument => result,
        CalculationContext::Operand if unit.is_empty() && number == "NaN" => result,
        CalculationContext::Operand => format!("({result})"),
        CalculationContext::None => format!("calc({result})"),
    }
}

/// render a declaration without memoization: `name:value`, without the semicolon
fn render_declaration_string(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache, reducer: &Reducer) -> String {
    let unminified;
    let own_reducer;
    let (options, reducer) = if options.minify_values == Some(true) && is_unminified_declaration(arena, node) {
        // the values of the custom properties are not minified
        unminified = RenderOptions { minify_values: Some(false), ..options.clone() };
        own_reducer = Reducer::new(&unminified, Some(cache));
        (&unminified, &own_reducer)
    } else {
        (options, reducer)
    };
    format!(
        "{}:{}{}",
        arena.resolve_string(arena.name.get(node)),
        options.indent.as_deref().unwrap_or(""),
        render_declaration_value(arena, node, options.minify_values == Some(true), reducer, beautifies(options)).trim_end()
    )
}

/// render a declaration of a block: `name:value`, without the semicolon. identical declarations (same name, same
/// value tokens) are rendered once per render
fn render_declaration(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache, reducer: &Reducer) -> Rendered {
    let memo = get_render_memo(arena, Some(cache), options);
    // the name is part of the key
    let slot = memo.borrow_mut().declarations.list(arena, arena.first_token.get(node), arena.name.get(node) as i32);
    if let Some(rendered) = memo.borrow().declarations.get(slot) {
        return Rendered::Shared(rendered.clone());
    }
    let rendered: Rc<str> = Rc::from(render_declaration_string(arena, node, options, cache, reducer));
    memo.borrow_mut().declarations.set(slot, rendered.clone());
    Rendered::Shared(rendered)
}

/// write a declaration of a block: `name:value`, without the semicolon. identical declarations are rendered and
/// encoded once per render: the bytes written first are copied
/// the rendered value of a declaration (without the name): rendered once per structure, see [`RenderMemo`]. returns
/// the memo slot (`usize::MAX` without memo) and the value
fn declaration_value(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache, reducer: &Reducer) -> (usize, Rc<str>) {
    declaration_value_at(arena, node, options, cache, reducer, None)
}

/// see [`declaration_value`]: `slot` is the memo slot of the declaration when it has been looked up (one lookup per
/// declaration)
fn declaration_value_at(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache, reducer: &Reducer, slot: Option<usize>) -> (usize, Rc<str>) {
    let memo = get_render_memo(arena, Some(cache), options);
    // the name is part of the key
    let slot = match slot {
        Some(slot) => slot,
        None => memo.borrow_mut().declarations.list(arena, arena.first_token.get(node), arena.name.get(node) as i32),
    };
    if let Some(value) = memo.borrow().values.get(slot).cloned().flatten() {
        return (slot, value);
    }
    let value = if options.minify_values == Some(true) && is_unminified_declaration(arena, node) {
        let unminified = RenderOptions { minify_values: Some(false), ..options.clone() };
        let own = Reducer::new(&unminified, Some(cache));
        render_declaration_value(arena, node, false, &own, beautifies(options))
    } else {
        render_declaration_value(arena, node, options.minify_values == Some(true), reducer, beautifies(options))
    };
    let value: Rc<str> = Rc::from(value.trim_end());
    let mut m = memo.borrow_mut();
    if m.values.len() <= slot {
        m.values.resize(slot + 1, None);
    }
    m.values[slot] = Some(value.clone());
    (slot, value)
}

fn write_declaration(arena: &AstArena, node: u32, options: &RenderOptions, cache: &RenderCache, reducer: &Reducer, writer: &mut Writer) {
    let memo = get_render_memo(arena, Some(cache), options);
    // the name is part of the key
    let slot = memo.borrow_mut().declarations.list(arena, arena.first_token.get(node), arena.name.get(node) as i32);
    // an identical declaration is already written to the buffer: its bytes are copied
    let location = memo.borrow().locations.get(slot).copied();
    if let Some((id, start, end, extra)) = location {
        if id == writer.id {
            writer.copy(start, end, extra);
            return;
        }
    }
    let start = writer.length();
    let extra = writer.extra;
    let (slot, value) = declaration_value_at(arena, node, options, cache, reducer, Some(slot));
    // the parts are written directly: the name is copied from the string table
    write_string(arena, arena.name.get(node), writer);
    writer.write_byte(0x3a);
    if let Some(indent) = options.indent.as_deref().filter(|i| !i.is_empty()) {
        writer.write(indent);
    }
    writer.write(&value);
    memo.borrow_mut().locate(slot, writer, start, extra);
}

/// length of a string in utf-16 code units (`string.length`)
fn units(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

/// the size of a rendered node, computed without rendering it: the declarations are measured from their rendered
/// values (rendered once per structure, see [`declaration_value`]), the layout follows [`render_ast_node`] (no source
/// map). returns the size in utf-16 code units (0 when the node renders nothing) and whether the output ends with a
/// semicolon
fn node_size(arena: &AstArena, data: u32, options: &RenderOptions, reducer: &Reducer, cache: &RenderCache, level: usize) -> (usize, bool) {
    let opt_indent = options.indent.as_deref().unwrap_or("");
    let new_line = options.new_line.as_deref().unwrap_or("");
    let indent_len = units(opt_indent) * level;
    let new_line_len = units(new_line);
    let typ = arena.data_types.get(data);
    match typ {
        EnumToken::DeclarationNodeType => {
            let (_, value) = declaration_value(arena, data, options, cache, reducer);
            // the converted copy of a declaration that contains an hdr color is rendered before it
            let fallback = if arena.flags.get(data) & EnumAstNodeStatus::HdrColor != 0 { render_hdr_fallback(arena, data, options, cache) } else { None };
            let fallback_len = fallback.map_or(0, |fallback| units(&fallback) + 1 + new_line_len + indent_len);
            let size = fallback_len + arena.string_length(arena.name.get(data)) + 1 + units(opt_indent) + units(&value);
            (size, value.ends_with(';'))
        }
        EnumToken::CommentNodeType | EnumToken::CDOCOMMNodeType => {
            let id = arena.string_value.get(data);
            if arena.string_starts_with(id, "/*# sourceMappingURL=") {
                return (0, false);
            }
            if options.remove_comments != Some(true) || (options.preserve_license == Some(true) && arena.string_starts_with(id, "/*!")) {
                let length = arena.string_length(id);
                return (length, length > 0 && arena.with_string(id, |s| s.ends_with(';')));
            }
            (0, false)
        }
        EnumToken::StyleSheetNodeType => {
            let mut size = 0;
            let mut empty = true;
            let mut last_semicolon = false;
            let mut node = arena.first_child.get(data);
            while node != 0 {
                let (child, semicolon) = node_size(arena, node, options, reducer, cache, level);
                if child > 0 {
                    if !empty {
                        size += new_line_len;
                    }
                    size += child;
                    empty = false;
                    last_semicolon = semicolon;
                }
                node = arena.next_sibling.get(node);
            }
            (size, last_semicolon)
        }
        EnumToken::AtRuleNodeType | EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType | EnumToken::KeyframesAtRuleNodeType => {
            let is_at_rule = typ == EnumToken::AtRuleNodeType || typ == EnumToken::KeyframesAtRuleNodeType;
            let name_id = arena.name.get(data);
            let value_id = arena.string_value.get(data);
            let mut size = 0;
            if indent_len > 0 && new_line_len > 0 {
                size += new_line_len;
            }
            size += indent_len;
            if is_at_rule {
                size += 1 + arena.string_length(name_id) + prelude_length(arena, value_id, options, false);
                if arena.flags.get(data) & EnumAstNodeStatus::HasChildren == 0 {
                    return (size + 1, true);
                }
            } else {
                size += prelude_length(arena, name_id, options, true);
            }
            size += units(opt_indent) + 1;
            let indent_sub_len = units(opt_indent) * (level + 1);
            let mut body = 0;
            let mut semicolon = false;
            let mut node = arena.first_child.get(data);
            while node != 0 {
                let next = arena.next_sibling.get(node);
                let node_type = arena.data_types.get(node);
                if node_type == EnumToken::DeclarationNodeType {
                    let (declaration, _) = node_size(arena, node, options, reducer, cache, level + 1);
                    body += semicolon as usize + new_line_len + indent_sub_len + declaration;
                    semicolon = true;
                } else if node_type == EnumToken::CommentNodeType {
                    let comment_id = arena.string_value.get(node);
                    if !(options.remove_comments == Some(true) && (options.preserve_license != Some(true) || !arena.string_starts_with(comment_id, "/*!"))) {
                        let length = arena.string_length(comment_id);
                        if length > 0 {
                            body += semicolon as usize + new_line_len + indent_sub_len + length;
                            // a trailing semicolon is removed: it is written before the next node
                            semicolon = arena.with_string(comment_id, |s| s.ends_with(';'));
                            if semicolon {
                                body -= 1;
                            }
                        }
                    }
                } else {
                    let (child, ends_with) = node_size(arena, node, options, reducer, cache, level + 1);
                    if child > 0 {
                        body += semicolon as usize + child;
                        semicolon = match node_type {
                            EnumToken::AtRuleNodeType | EnumToken::KeyframesAtRuleNodeType => arena.flags.get(node) & EnumAstNodeStatus::HasChildren == 0,
                            EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType => false,
                            _ => ends_with,
                        };
                        if semicolon {
                            body -= 1;
                        }
                    }
                }
                node = next;
            }
            if options.has_feature(Features::REMOVE_EMPTY_RULES)
                && body == 0
                && !(typ == EnumToken::AtRuleNodeType
                    && (arena.string_equals(name_id, "apply") || arena.string_equals(name_id, "mixin") || arena.string_equals(name_id, "function")))
            {
                return (0, false);
            }
            (size + body + new_line_len + indent_len + 1, false)
        }
        _ => (0, false),
    }
}

thread_local! {
    /// number of declaration values rendered, see [`declaration_renders`]
    static DECLARATION_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// number of declaration values rendered on this thread: an identical declaration is rendered once per render
pub fn declaration_renders() -> usize {
    DECLARATION_RENDERS.with(|c| c.get())
}

/// render the value tokens of a declaration with the reducer. with `minify_values`, the whitespace before
/// `!important` and after a function is dropped
/// `!!options.indent`: the output is beautified, the values keep the whitespace after a function
fn beautifies(options: &RenderOptions) -> bool {
    options.indent.as_deref().is_some_and(|indent| !indent.is_empty())
}

/// `beautify`: the whitespace after a function is kept: `url(a.png) no-repeat`
pub fn render_declaration_value(arena: &AstArena, node: u32, minify_values: bool, reducer: &Reducer, beautify: bool) -> String {
    DECLARATION_RENDERS.with(|c| c.set(c.get() + 1));
    let mut rendered = String::new();
    let mut token = arena.first_token.get(node);
    if !minify_values {
        while token != 0 {
            append_token(arena, &mut rendered, token, |rendered| reducer.reduce(arena, rendered, token));
            token = arena.next_sibling.get(token);
        }
        return rendered;
    }
    let t = |x: u32| arena.data_types.get(x);
    let mut pending = 0u32;
    let mut check = true;
    let mut drop_whitespace = false;
    // the pending token is a function followed by a whitespace: the whitespace is dropped when the function is rendered
    // with its parentheses. `rgb(255 0 0) solid` is `red solid`, `url(a.png) no-repeat` is `url(a.png)no-repeat`
    let mut after_function = false;
    // - custom: the value of a custom property is kept as it is written
    // - ratio: a ratio whose denominator is 1 is a number: `aspect-ratio: 3/1` is `aspect-ratio: 3`
    let (custom, ratio, font_family) = arena.with_string(arena.name.get(node), |name| {
        (name.starts_with("--"), name.eq_ignore_ascii_case("aspect-ratio"), name.eq_ignore_ascii_case("font-family"))
    });
    // the denominator that is skipped, see ratio
    let mut skip_until = 0u32;
    // the font family names that are rendered without quotes: `font-family: "Segoe UI"`
    let unquoted: Option<HashMap<u32, String>> = if font_family { unquoted_font_families(arena, node) } else { None };
    let reduce = |rendered: &mut String, curr: u32| match unquoted.as_ref().and_then(|families| families.get(&curr)) {
        Some(family) => append_token(arena, rendered, curr, |rendered| rendered.push_str(family)),
        None => append_token(arena, rendered, curr, |rendered| reducer.reduce(arena, rendered, curr)),
    };
    while token != 0 {
        let typ = t(token);
        if skip_until != 0 {
            if token == skip_until {
                skip_until = 0;
            }
            token = arena.next_sibling.get(token);
            continue;
        }
        if drop_whitespace {
            drop_whitespace = false;
            if typ == EnumToken::WhitespaceTokenType {
                token = arena.next_sibling.get(token);
                continue;
            }
        }
        if after_function {
            after_function = false;
            // the function is rendered before the whitespace is dropped: a color function may be rendered as a name or
            // a hex color, a math function as a number
            reduce(&mut rendered, pending);
            pending = 0;
            if rendered.ends_with(')') {
                token = arena.next_sibling.get(token);
                continue;
            }
        }
        // the whitespace around a `/` separator is dropped: `aspect-ratio: 16/9`, `font: 12px/1.5 serif`
        if !custom && is_slash(arena, token) {
            if pending != 0 && t(pending) == EnumToken::WhitespaceTokenType {
                pending = 0;
            }
            if ratio {
                let mut denominator = arena.next_sibling.get(token);
                while denominator != 0 && t(denominator) == EnumToken::WhitespaceTokenType {
                    denominator = arena.next_sibling.get(denominator);
                }
                // `3/1` is `3`: the separator and the denominator are skipped
                if denominator != 0
                    && t(denominator) == EnumToken::NumberTokenType
                    && !arena.has_fraction(denominator)
                    && arena.numeric_value.get(denominator) == 1.0
                {
                    skip_until = denominator;
                    token = arena.next_sibling.get(token);
                    continue;
                }
            }
            if pending != 0 {
                reduce(&mut rendered, pending);
            }
            pending = token;
            drop_whitespace = true;
            token = arena.next_sibling.get(token);
            continue;
        }
        if !check {
            check = true;
        } else if typ == EnumToken::ImportantTokenType && pending != 0 && t(pending) == EnumToken::WhitespaceTokenType {
            pending = 0;
            check = false;
        } else if !beautify
            && is_function_type(typ)
            && (typ != EnumToken::ColorTokenType || arena.first_token.get(token) != 0)
            && !is_wild_card_type(typ)
            // `light-dark()` of generic arguments is matched like var(): `light-dark(var(--a), var(--b)) none`
            && !crate::syntax::constants::is_generic_light_dark(arena, token)
            && arena.next_sibling.get(token) != 0
            && t(arena.next_sibling.get(token)) == EnumToken::WhitespaceTokenType
        {
            after_function = true;
        }
        if pending != 0 {
            reduce(&mut rendered, pending);
        }
        pending = token;
        token = arena.next_sibling.get(token);
    }
    if pending != 0 {
        reduce(&mut rendered, pending);
    }
    rendered
}

/// the keywords that a font family name made of identifiers cannot contain: the css-wide keywords and `default`, the
/// quotes of `"inherit Foo"` are kept
const RESERVED_FONT_FAMILY_WORDS: [&str; 6] = ["default", "inherit", "initial", "revert", "revert-layer", "unset"];

/// the generic families: a font family name that is a generic family is quoted, `"serif"` is not `serif`
const GENERIC_FONT_FAMILIES: [&str; 13] = [
    "cursive",
    "emoji",
    "fangsong",
    "fantasy",
    "math",
    "monospace",
    "sans-serif",
    "serif",
    "system-ui",
    "ui-monospace",
    "ui-rounded",
    "ui-sans-serif",
    "ui-serif",
];

/// `isUnquotedFontFamily()`: true if the quotes of a font family name can be removed: the name is made of identifiers
/// separated by a single space, it is not a generic family and it does not contain an escape or a css-wide keyword
fn is_unquoted_font_family(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next();
    chars.next_back();
    let name = chars.as_str();
    !name.is_empty()
        && !name.contains(['\\', '"', '\''])
        && !GENERIC_FONT_FAMILIES.contains(&lowercase(name).as_ref())
        && name
            .split(' ')
            .all(|word| crate::syntax::syntax::is_ident(word) && !RESERVED_FONT_FAMILY_WORDS.contains(&lowercase(word).as_ref()))
}

/// `unquotedFontFamilies()`: the font family names of a `font-family` declaration whose quotes are removed, by token:
/// `"Segoe UI"` is `Segoe UI`. a name is unquoted when it is a family by itself (between commas) made of identifiers
/// separated by a single space. the names that contain an escape, a generic family (`"serif"`), a css-wide keyword
/// (`"inherit Foo"`) or a word that is not an identifier (`"Font 3"`) are kept quoted. None when no name is unquoted
fn unquoted_font_families(arena: &AstArena, node: u32) -> Option<HashMap<u32, String>> {
    let t = |x: u32| arena.data_types.get(x);
    let mut result: Option<HashMap<u32, String>> = None;
    // the previous significant token is a comma, or the string is the first token
    let mut separated = true;
    let mut token = arena.first_token.get(node);
    while token != 0 {
        let typ = t(token);
        if matches!(typ, EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
            token = arena.next_sibling.get(token);
            continue;
        }
        if typ == EnumToken::StringTokenType && separated {
            let mut next = arena.next_sibling.get(token);
            while next != 0 && matches!(t(next), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType) {
                next = arena.next_sibling.get(next);
            }
            if (next == 0 || t(next) == EnumToken::CommaTokenType)
                // computed once per string
                && arena.string_flag(arena.string_value.get(token), StringFlag::UnquotedFontFamily, is_unquoted_font_family)
            {
                let value = arena.resolve_string(arena.string_value.get(token));
                let mut chars = value.chars();
                chars.next();
                chars.next_back();
                result.get_or_insert_with(HashMap::default).insert(token, chars.as_str().to_string());
            }
        }
        separated = typ == EnumToken::CommaTokenType;
        token = arena.next_sibling.get(token);
    }
    result
}

/// render the tokens of a linked list with the reducer, or with the comment rules of the options
fn render_reduced(arena: &AstArena, first: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    let mut result = String::new();
    let mut token = first;
    while token != 0 {
        if let Some(reducer) = reducer {
            append_token(arena, &mut result, token, |result| reducer.reduce(arena, result, token));
        } else if arena.data_types.get(token) == EnumToken::CommentTokenType && options.remove_comments == Some(true) {
            if options.preserve_license == Some(true) && arena.string_starts_with(arena.string_value.get(token), "/*!") {
                result.push_str(&arena.resolve_string(arena.string_value.get(token)));
            }
        } else {
            append_token(arena, &mut result, token, |result| {
                if !render_simple_into(arena, token, result) {
                    result.push_str(&render_value_with(arena, token, options, cache, None));
                }
            });
        }
        token = arena.next_sibling.get(token);
    }
    result
}

/// render the tokens of a linked list
/// `image(transparent)`, the value of `none` in `light-dark()` of images. the tokens are created when they are rendered,
/// like the converted colors
fn render_transparent_image(arena: &AstArena, options: &RenderOptions, cache: Option<&RenderCache>) -> String {
    let image = arena.create_token(EnumToken::ImageFunctionTokenType, TokenValue::Str("image"), None);
    let transparent = arena.create_token(EnumToken::ColorTokenType, TokenValue::Str("transparent"), None);
    arena.color_type.set(transparent, ColorType::LIT);
    arena.append_token(image, transparent);
    render_value_with(arena, image, options, cache, None).into()
}

fn render_list(arena: &AstArena, first: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    let mut result = String::new();
    let mut token = first;
    while token != 0 {
        append_token(arena, &mut result, token, |result| {
            if !render_simple_into(arena, token, result) {
                result.push_str(&render_value_with(arena, token, options, cache, reducer));
            }
        });
        token = arena.next_sibling.get(token);
    }
    result
}

/// render the tokens of a field of a structured token
fn render_field(arena: &AstArena, token: u32, field: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    match arena.get_child_at(token, field) {
        None => String::new(),
        Some(list) => render_list(arena, arena.first_token.get(list), options, cache, reducer),
    }
}

/// the media features whose value is a ratio
const RATIO_FEATURES: [&str; 6] =
    ["aspect-ratio", "min-aspect-ratio", "max-aspect-ratio", "device-aspect-ratio", "min-device-aspect-ratio", "max-device-aspect-ratio"];

/// true if a token is a media feature whose value is a ratio (`aspect-ratio`, `device-aspect-ratio`)
fn is_ratio_feature(arena: &AstArena, token: u32) -> bool {
    token != 0
        && matches!(arena.data_types.get(token), EnumToken::MediaFeatureTokenType | EnumToken::IdenTokenType)
        && arena.with_string(arena.string_value.get(token), |name| RATIO_FEATURES.iter().any(|f| f.eq_ignore_ascii_case(name)))
}

/// the tokens of a ratio without the denominators that are 1: `3/1` is `3`, `3 / 1` is `3`
fn without_unit_denominator(arena: &AstArena, tokens: &[u32]) -> Vec<u32> {
    let t = |x: u32| arena.data_types.get(x);
    let mut result: Vec<u32> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if is_slash(arena, tokens[i]) {
            let mut next = i + 1;
            while next < tokens.len() && t(tokens[next]) == EnumToken::WhitespaceTokenType {
                next += 1;
            }
            let previous = result.iter().rposition(|&x| t(x) != EnumToken::WhitespaceTokenType);
            if let Some(previous) = previous {
                if next < tokens.len()
                    && t(result[previous]) == EnumToken::NumberTokenType
                    && t(tokens[next]) == EnumToken::NumberTokenType
                    && !arena.has_fraction(tokens[next])
                    && arena.numeric_value.get(tokens[next]) == 1.0
                {
                    // the whitespace before the separator, the separator and the denominator are dropped
                    result.truncate(previous + 1);
                    i = next + 1;
                    continue;
                }
            }
        }
        result.push(tokens[i]);
        i += 1;
    }
    result
}

/// render tokens with the reducer
fn render_tokens(arena: &AstArena, tokens: &[u32], options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    let own_reducer;
    let reducer: &Reducer = match reducer {
        Some(r) => r,
        None => {
            own_reducer = Reducer::new(options, cache);
            &own_reducer
        }
    };
    let mut result = String::new();
    let mut previous = 0;
    for &token in tokens {
        append_token_after(arena, &mut result, previous, |result| reducer.reduce(arena, result, token));
        previous = token;
    }
    result
}

/// render a field that is a ratio, without its denominator when it is 1, see [`without_unit_denominator`]
fn render_ratio_field(arena: &AstArena, token: u32, field: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    match arena.get_child_at(token, field) {
        None => String::new(),
        Some(list) => render_tokens(arena, &without_unit_denominator(arena, &arena.tokens(list)), options, cache, reducer),
    }
}

fn is_legacy_color_function(name: &str) -> bool {
    matches!(name, "rgb" | "rgba" | "hsl" | "hsla")
}

fn is_alpha_color_function(name: &str) -> bool {
    matches!(name, "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "oklab" | "oklch" | "lab" | "lch")
}

/// `/[,/]\s*$/`
fn has_trailing_separator(s: &str) -> bool {
    s.trim_end_matches(crate::ast::arena::is_js_whitespace).ends_with([',', '/'])
}

/// the color type a color is converted to
fn convert_target(options: &RenderOptions) -> u8 {
    match options.convert_color {
        Some(ConvertColor::Type(t)) if ColorType::name(t).is_some() => t,
        _ => ColorType::HEX,
    }
}

/// true if the arguments of a color that contains a wildcard function are known: they are not comma separated, or each
/// comma separated value is a single token and the 3 channels and the alpha are present (a wildcard function may be
/// replaced with several comma separated values). `rgba(var(--rgb), .5)` and `rgb(var(--a), 0, 0)` have unknown
/// arguments
fn has_known_arguments(arena: &AstArena, token: u32) -> bool {
    let mut values = 1;
    let mut tokens = 0;
    let mut commas = 0;
    for child in arena.token_iter(token) {
        let typ = arena.data_types.get(child);
        if typ == EnumToken::CommaTokenType {
            if tokens != 1 {
                return false;
            }
            commas += 1;
            values += 1;
            tokens = 0;
        } else if typ != EnumToken::WhitespaceTokenType && typ != EnumToken::CommentTokenType {
            tokens += 1;
        }
    }
    commas == 0 || (tokens == 1 && values == 4)
}

/// render a color token
fn render_color(arena: &AstArena, token: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    let mut token = token;
    // the colors converted from the hdr colors are not converted again, see Features::LOWER_HDR_COLORS
    if options.convert_color != Some(ConvertColor::Bool(false)) && arena.flags.get(token) & EnumAstNodeStatus::ColorFallback == 0 {
        if let Some(value) = convert_color(arena, token, convert_target(options)) {
            token = value;
        }
        if matches!(arena.color_type.get(token), ColorType::HEX | ColorType::LIT) {
            return reduce_hex_value(&arena.resolve_string(arena.string_value.get(token)));
        }
    }
    let kin = arena.color_type.get(token);
    if matches!(kin, ColorType::SYS | ColorType::DPSYS | ColorType::NON_STD | ColorType::HEX | ColorType::LIT) {
        return arena.resolve_string(arena.string_value.get(token)).to_string();
    }
    if arena.first_token.get(token) == 0 {
        return format!("{}({})", arena.resolve_string(arena.string_value.get(token)), render_reduced(arena, 0, options, cache, reducer));
    }
    // the comma separated arguments of a color that contains a wildcard function are kept when the number of values
    // of `var()` is not known: `rgba(var(--rgb), .5)` is not `rgb(var(--rgb) .5)`. `rgba(0, 0, 0, var(--a))` is
    // `rgb(0 0 0/var(--a))`
    let wild_card = has_wild_card(arena, token);
    if wild_card && !has_known_arguments(arena, token) {
        return format!(
            "{}({})",
            arena.resolve_string(arena.string_value.get(token)),
            render_reduced(arena, arena.first_token.get(token), options, cache, reducer)
        );
    }
    let fn_name = arena.resolve_string(arena.string_value.get(token));
    let count = arena.token_count(token) as usize;
    let is_legacy = is_legacy_color_function(&fn_name);
    let has_alpha = is_alpha_color_function(&fn_name);
    // the alpha follows the last comma (`rgba(0, 0, 0, var(--a))` is `rgb(0 0 0/var(--a))`), the colors created by
    // the library write the alpha after the channels, without a `/`. the number of values of a substitution function
    // is not known: `rgb(var(--a) 0 0 0)` is not `rgb(var(--a) 0 0/0)`
    let use_alpha = if wild_card {
        has_alpha
            && is_legacy
            && count == 7
            && arena.data_types.get(arena.first_token.get(token)) != EnumToken::CommaTokenType
            && arena.find_token(token, |arena, t| arena.data_types.get(t) == EnumToken::CommaTokenType).is_some()
    } else {
        (has_alpha && count == if is_legacy { 7 } else { 4 }) || (fn_name == "color" && count == 5)
    };
    let mut result = String::new();
    let t = |x: u32| arena.data_types.get(x);
    for (index, curr) in arena.token_iter(token).enumerate() {
        if has_trailing_separator(&result) {
            if t(curr) == EnumToken::WhitespaceTokenType {
                result = result.trim_end().to_string();
                continue;
            }
            result = format!("{}{}", result.trim_start(), render_value_with(arena, curr, options, cache, None));
            continue;
        }
        if (is_legacy && t(curr) == EnumToken::CommaTokenType) || t(curr) == EnumToken::WhitespaceTokenType {
            result = format!("{} ", result.trim_end());
        } else if t(curr) == EnumToken::CommaTokenType || (t(curr) == EnumToken::LiteralTokenType && arena.string_equals(arena.string_value.get(curr), "/")) {
            result = format!("{}{}", result.trim_end(), if t(curr) == EnumToken::CommaTokenType { "," } else { "/" });
        } else {
            let sep = if use_alpha && index == count - 1 { "/" } else { " " };
            result = format!("{}{}{}", result.trim_end(), sep, render_value_with(arena, curr, options, cache, None));
        }
    }
    let name = if has_alpha && fn_name.ends_with('a') { &fn_name[..fn_name.len() - 1] } else { fn_name.as_str() };
    format!("{}({})", name, result.trim_start())
}

/// the functions whose angles may be a unitless zero (`<zero>`, CSS Values 4, or `<number>`): the transform functions,
/// `hue-rotate()`, the gradients whose direction or color stops are angles, the hue of a color
const UNITLESS_ZERO_ANGLE_FUNCTIONS: [&str; 18] = [
    "rotate",
    "rotatex",
    "rotatey",
    "rotatez",
    "rotate3d",
    "skew",
    "skewx",
    "skewy",
    "hue-rotate",
    "linear-gradient",
    "repeating-linear-gradient",
    "conic-gradient",
    "repeating-conic-gradient",
    // `<hue>` is `<number> | <angle>`
    "hsl",
    "hsla",
    "hwb",
    "lch",
    "oklch",
];

/// true if the name of a function is one of [`UNITLESS_ZERO_ANGLE_FUNCTIONS`], ignoring the case
fn is_unitless_zero_angle_function(arena: &AstArena, token: u32) -> bool {
    arena.with_string(arena.string_value.get(token), |name| UNITLESS_ZERO_ANGLE_FUNCTIONS.iter().any(|f| f.eq_ignore_ascii_case(name)))
}

/// the zero angles of the arguments of a gradient (`slice`) are unitless zeros when the gradient accepts `<zero>`: the
/// name of the function is only compared when the arguments contain a zero angle
#[inline(never)]
fn unitless_zero_gradient_angles(arena: &AstArena, token: u32, slice: &mut [u32]) {
    let zero = |tk: u32| arena.data_types.get(tk) == EnumToken::AngleTokenType && arena.numeric_value.get(tk) == 0.0;
    if !slice.iter().any(|&tk| zero(tk)) || !is_unitless_zero_angle_function(arena, token) {
        return;
    }
    for tk in slice.iter_mut() {
        if zero(*tk) {
            *tk = arena.create_token(EnumToken::NumberTokenType, TokenValue::Num(0.0), None);
        }
    }
}

/// true if a zero angle may be a unitless zero: it is an argument of a function that accepts `<zero>` for an angle.
/// `rotate: 0deg`, `offset-rotate: auto 0deg`, `font-style: oblique 0deg` and `ray(0deg)` keep the unit, `rotate(0)`,
/// `hue-rotate(0)` and `linear-gradient(0, red, blue)` are valid
#[inline(never)]
fn is_unitless_zero_angle(arena: &AstArena, token: u32) -> bool {
    let mut parent = arena.get_parent(token);
    while parent != 0 && arena.data_types.get(parent) == EnumToken::ListTokenType {
        parent = arena.get_parent(parent);
    }
    parent != 0 && is_function_type(arena.data_types.get(parent)) && is_unitless_zero_angle_function(arena, parent)
}

/// true if a zero length or percentage is the basis of `flex` and keeps its unit: a unitless zero that is not preceded
/// by two flex factors is a flex factor (`flex: 1 0%` is not `flex: 1 0`, which sets `flex-shrink: 0`), a percentage
/// is not a length (`flex: 1 1 0%` is not `flex: 1 1 0`)
/// true if the zero of a token keeps its unit in the value of its declaration, see `keeps_zero_unit`
fn keeps_zero_unit_of(arena: &AstArena, token: u32) -> bool {
    let parent = arena.get_parent(token);
    arena.data_types.get(parent) == EnumToken::DeclarationNodeType
        && crate::parser::declaration::remap::keeps_zero_unit(
            &arena.resolve_string(arena.lower_string_id(arena.name.get(parent))),
            arena.data_types.get(token),
        )
}

fn is_flex_basis(arena: &AstArena, token: u32, percentage: bool) -> bool {
    let parent = arena.get_parent(token);
    if arena.data_types.get(parent) != EnumToken::DeclarationNodeType || !arena.with_string(arena.name.get(parent), |name| name.eq_ignore_ascii_case("flex")) {
        return false;
    }
    let mut numbers = 0;
    let mut t = arena.first_token.get(parent);
    while t != 0 && t != token {
        if arena.data_types.get(t) == EnumToken::NumberTokenType {
            numbers += 1;
        }
        t = arena.next_sibling.get(t);
    }
    percentage || numbers < 2
}

/// true for -0
fn is_negative_zero(value: f64) -> bool {
    value == 0.0 && value.is_sign_negative()
}

/// `0` or `-0`: the sign of a zero in a calculation
fn signed_zero(arena: &AstArena, token: u32) -> &'static str {
    if is_negative_zero(arena.numeric_value.get(token)) { "-0" } else { "0" }
}

/// render a token with the options (`renderValue()`)
pub fn render_value(arena: &AstArena, token: u32, options: &RenderOptions) -> String {
    render_value_with(arena, token, options, None, None).into()
}

/// render a token with the default options
pub fn render_value_default(arena: &AstArena, token: u32) -> String {
    thread_local! {
        static DEFAULT: RenderOptions = RenderOptions::default();
    }
    DEFAULT.with(|options| render_value_with(arena, token, options, None, None).into())
}

/// render a token. identical constructs (colors and tokens with sub tokens: functions, parentheses, binary
/// expressions, ...) are rendered once per render, see [`RenderMemo`]
pub fn render_value_with(arena: &AstArena, token: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> Rendered {
    if arena.data_types.get(token) == EnumToken::ColorTokenType || arena.first_token.get(token) != 0 || arena.first_child.get(token) != 0 {
        let memo = get_render_memo(arena, cache, options);
        let slot = memo.borrow_mut().constructs.token(arena, token);
        if let Some(rendered) = memo.borrow().constructs.get(slot) {
            return Rendered::Shared(rendered.clone());
        }
        let rendered: Rc<str> = Rc::from(render_token(arena, token, options, cache, reducer));
        memo.borrow_mut().constructs.set(slot, rendered.clone());
        return Rendered::Shared(rendered);
    }
    Rendered::Owned(render_token(arena, token, options, cache, reducer))
}

/// `minifyNumber(String(n))`
fn minify_str(v: &str) -> String {
    minify_number_str(v)
}

fn is_ws_or_comment(arena: &AstArena, t: Option<u32>) -> bool {
    t.is_some_and(|t| matches!(arena.data_types.get(t), EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType))
}

fn str_eq(arena: &AstArena, t: Option<u32>, s: &str) -> bool {
    t.is_some_and(|t| arena.with_string(arena.string_value.get(t), |v| equals_ignore_case(v, s)))
}

fn typ_of(arena: &AstArena, t: Option<u32>) -> u8 {
    t.map_or(0, |t| arena.data_types.get(t))
}

/// minify the arguments of a gradient (`linear-gradient`, `radial-gradient`, `conic-gradient`)
fn minify_gradient(arena: &AstArena, token: u32, slice: &mut Vec<u32>) {
    let name = arena.resolve_string(arena.string_value.get(token));
    let at = |slice: &Vec<u32>, i: usize| slice.get(i).copied();
    let ws = |_: u32| arena.create_token(EnumToken::WhitespaceTokenType, TokenValue::None, None);
    match &*name {
        "linear-gradient" | "repeating-linear-gradient" => {
            let mut i: isize = 0;
            while (i as usize) < slice.len() {
                let iu = i as usize;
                let ti = typ_of(arena, at(slice, iu));
                if ti == EnumToken::ColorTokenType || ti == EnumToken::CommaTokenType {
                    break;
                }
                if ti == EnumToken::IdenTokenType && str_eq(arena, at(slice, iu), "to") {
                    let mut k = iu + 1;
                    while k < slice.len() && is_ws_or_comment(arena, at(slice, k)) {
                        k += 1;
                    }
                    if k < slice.len() && typ_of(arena, at(slice, k)) == EnumToken::IdenTokenType {
                        let key = arena.resolve_string(arena.lower_string_id(arena.string_value.get(slice[k])));
                        match key.as_str() {
                            "right" => {
                                let angle = arena.create_token(EnumToken::AngleTokenType, TokenValue::Num(90.0), Some("deg"));
                                slice.splice(iu..k + 1, [angle]);
                            }
                            "left" => {
                                let angle = arena.create_token(EnumToken::AngleTokenType, TokenValue::Num(270.0), Some("deg"));
                                slice.splice(iu..k + 1, [angle]);
                            }
                            "top" | "bottom" => 'sw: {
                                let mut j = k + 1;
                                while j < slice.len() && is_ws_or_comment(arena, at(slice, j)) {
                                    j += 1;
                                }
                                if j < slice.len() && typ_of(arena, at(slice, j)) != EnumToken::CommaTokenType {
                                    i = j as isize - 1;
                                    break 'sw;
                                }
                                if key == "bottom" {
                                    while k < slice.len() && typ_of(arena, at(slice, k)) != EnumToken::CommaTokenType {
                                        k += 1;
                                    }
                                    let end = (k + 1).min(slice.len());
                                    slice.drain(iu..end);
                                    i -= 1;
                                    break 'sw;
                                }
                                let angle = arena.create_token(EnumToken::AngleTokenType, TokenValue::Num(if key == "top" { 0.0 } else { 180.0 }), Some("deg"));
                                slice.splice(iu..k + 1, [angle]);
                                i -= 1;
                            }
                            _ => {}
                        }
                    }
                } else if ti == EnumToken::AngleTokenType {
                    let degrees = arena.numeric_value.get(to_degrees(arena, slice[iu]));
                    if (180.0 - degrees) % 360.0 == 0.0 {
                        let k = iu + 1;
                        let end = (k + 1).min(slice.len());
                        slice.drain(iu..end);
                    }
                }
                i += 1;
            }
            let mut i = i.max(0) as usize;
            if typ_of(arena, at(slice, i)) == EnumToken::CommaTokenType {
                i += 1;
            }
            if typ_of(arena, at(slice, i)) == EnumToken::ColorTokenType {
                let mut stops: Vec<u32> = slice.drain(i..).collect();
                reduce_color_stops(arena, &mut stops);
                slice.extend(stops);
            }
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            let mut i = 0usize;
            let mut positions: Vec<u32> = Vec::new();
            let mut form: Vec<u32> = Vec::new();
            let mut size: Vec<u32> = Vec::new();
            let mut color_space_def: Vec<u32> = Vec::new();
            for _ in 0..2 {
                if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType {
                    let tk = at(slice, i);
                    if str_eq(arena, tk, "farthest-corner") || str_eq(arena, tk, "ellipse") {
                        i += 1;
                    } else if str_eq(arena, tk, "closest-side") || str_eq(arena, tk, "closest-corner") || str_eq(arena, tk, "farthest-side") {
                        size.push(slice[i]);
                        i += 1;
                    } else if str_eq(arena, tk, "circle") {
                        form.push(slice[i]);
                        i += 1;
                    }
                    while is_ws_or_comment(arena, at(slice, i)) {
                        i += 1;
                    }
                }
            }
            if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType && str_eq(arena, at(slice, i), "at") {
                i += 1;
            }
            while is_ws_or_comment(arena, at(slice, i)) {
                i += 1;
            }
            let tk = at(slice, i);
            let tt = typ_of(arena, tk);
            if tt == EnumToken::PercentageTokenType
                || (tt == EnumToken::NumberTokenType && arena.numeric_value.get(tk.unwrap()) == 0.0)
                || (tt == EnumToken::IdenTokenType && ["center", "top", "bottom", "left", "right"].iter().any(|k| str_eq(arena, tk, k)))
            {
                loop {
                    if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType && at(slice, i).is_some_and(|x| arena.string_equals(arena.string_value.get(x), "in")) {
                        break;
                    }
                    if let Some(&x) = slice.get(i) {
                        positions.push(x);
                    }
                    i += 1;
                    if !(i < slice.len() && typ_of(arena, at(slice, i)) != EnumToken::CommaTokenType) {
                        break;
                    }
                }
            }
            while i < slice.len() && typ_of(arena, at(slice, i)) != EnumToken::CommaTokenType {
                color_space_def.push(slice[i]);
                i += 1;
            }
            if typ_of(arena, at(slice, i)) == EnumToken::CommaTokenType {
                i += 1;
            }
            if !positions.is_empty() {
                let mut position1 = String::new();
                let mut position2 = String::new();
                let mut k = 0usize;
                while k < positions.len() {
                    let p = positions[k];
                    let pt = arena.data_types.get(p);
                    if pt == EnumToken::IdenTokenType {
                        let v = arena.resolve_string(arena.string_value.get(p)).to_string();
                        if position1.is_empty() {
                            position1 = v;
                        } else {
                            position2 = v;
                        }
                    } else if pt == EnumToken::PercentageTokenType || pt == EnumToken::NumberTokenType {
                        let v = format!("{}%", js_number_to_string(arena.numeric_value.get(p)));
                        if position1.is_empty() {
                            position1 = v;
                        } else {
                            position2 = v;
                        }
                    }
                    if !position2.is_empty() {
                        break;
                    }
                    k += 1;
                }
                if !position1.is_empty() {
                    let key = format!("{} {}", position1, position2).trim().to_string();
                    let pc = |v: f64| arena.create_token(EnumToken::PercentageTokenType, TokenValue::Num(v), None);
                    let iden = |v: &str| arena.create_token(EnumToken::IdenTokenType, TokenValue::Str(v), None);
                    match key.as_str() {
                        "50% 50%" | "center center" | "50%" | "center" => positions.clear(),
                        // a single value is centered vertically: both values are kept
                        "0% 0%" | "0 0" | "top left" | "left top" => positions = vec![pc(0.0), ws(0), pc(0.0)],
                        "50% 0%" | "50% 0" | "center top" | "top center" => positions = vec![iden("top")],
                        "top right" | "right top" => positions = vec![pc(100.0), ws(0), pc(0.0)],
                        "0 50%" | "0% 50%" | "left center" | "center left" => positions = vec![iden("left")],
                        "100% 50%" | "right center" | "center right" => positions = vec![iden("right")],
                        "0 100%" | "0% 100%" | "left bottom" | "bottom left" => positions = vec![pc(0.0), ws(0), pc(100.0)],
                        "50% 100%" | "center bottom" | "bottom center" => positions = vec![iden("bottom")],
                        "100% 100%" | "right bottom" | "bottom right" => positions = vec![pc(100.0), ws(0), pc(100.0)],
                        _ => {}
                    }
                }
            }
            let mut result: Vec<u32> = Vec::new();
            result.extend(form);
            if !size.is_empty() {
                if !result.is_empty() {
                    result.push(ws(0));
                }
                result.extend(size);
            }
            if !positions.is_empty() {
                if !result.is_empty() {
                    result.push(ws(0));
                }
                result.push(arena.create_token(EnumToken::IdenTokenType, TokenValue::Str("at"), None));
                result.push(ws(0));
                result.extend(positions);
            }
            if !color_space_def.is_empty() {
                if !result.is_empty() {
                    result.push(ws(0));
                }
                result.extend(color_space_def);
            }
            if !result.is_empty() {
                result.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
            }
            let mut stops: Vec<u32> = slice.get(i..).map_or_else(Vec::new, |s| s.to_vec());
            reduce_color_stops(arena, &mut stops);
            result.extend(stops);
            *slice = result;
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            let mut i = 0usize;
            let mut angles: Vec<u32> = Vec::new();
            let mut positions: Vec<u32> = Vec::new();
            let mut color_space_def: Vec<u32> = Vec::new();
            if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType && str_eq(arena, at(slice, i), "from") {
                angles.push(slice[i]);
                i += 1;
                while i < slice.len() && is_ws_or_comment(arena, at(slice, i)) {
                    angles.push(slice[i]);
                    i += 1;
                }
                let tt = typ_of(arena, at(slice, i));
                if (tt == EnumToken::NumberTokenType || tt == EnumToken::AngleTokenType) && arena.numeric_value.get(to_degrees(arena, slice[i])) == 0.0 {
                    angles.clear();
                    i += 1;
                } else if tt != EnumToken::CommaTokenType && tt != EnumToken::IdenTokenType {
                    if let Some(&x) = slice.get(i) {
                        angles.push(x);
                    }
                    i += 1;
                }
                while i < slice.len() && is_ws_or_comment(arena, at(slice, i)) {
                    i += 1;
                }
            }
            if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType && str_eq(arena, at(slice, i), "at") {
                i += 1;
                while i < slice.len() && is_ws_or_comment(arena, at(slice, i)) {
                    i += 1;
                }
                let mut position1 = String::new();
                let mut position2 = String::new();
                for pos in 0..2 {
                    let tk = at(slice, i);
                    let tt = typ_of(arena, tk);
                    let value = if tt == EnumToken::IdenTokenType && !str_eq(arena, tk, "in") {
                        Some(arena.resolve_string(arena.string_value.get(tk.unwrap())).to_string())
                    } else if tt == EnumToken::PercentageTokenType || tt == EnumToken::NumberTokenType {
                        Some(format!("{}%", js_number_to_string(arena.numeric_value.get(tk.unwrap()))))
                    } else {
                        None
                    };
                    if let Some(v) = value {
                        if pos == 0 {
                            position1 = v;
                        } else {
                            position2 = v;
                        }
                        positions.push(slice[i]);
                        i += 1;
                    }
                    while i < slice.len() && is_ws_or_comment(arena, at(slice, i)) {
                        if pos == 0 {
                            positions.push(slice[i]);
                        }
                        i += 1;
                    }
                }
                if !position1.is_empty() {
                    let key = format!("{} {}", position1, position2).trim().to_string();
                    reducegradient_background_position(arena, &mut positions, &key);
                }
            }
            while i < slice.len() && is_ws_or_comment(arena, at(slice, i)) {
                i += 1;
            }
            if typ_of(arena, at(slice, i)) == EnumToken::IdenTokenType && str_eq(arena, at(slice, i), "in") {
                while i < slice.len() && typ_of(arena, at(slice, i)) != EnumToken::CommaTokenType {
                    color_space_def.push(slice[i]);
                    i += 1;
                }
            }
            if typ_of(arena, at(slice, i)) == EnumToken::CommaTokenType {
                i += 1;
            }
            let mut result: Vec<u32> = Vec::new();
            if !positions.is_empty() {
                if !angles.is_empty() {
                    angles.push(ws(0));
                }
                angles.push(arena.create_token(EnumToken::IdenTokenType, TokenValue::Str("at"), None));
                angles.push(ws(0));
                angles.extend(positions);
            }
            if !angles.is_empty() {
                result.extend(angles);
                result.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
            }
            if !color_space_def.is_empty() {
                if !result.is_empty() {
                    result.push(ws(0));
                }
                result.extend(color_space_def);
                result.push(arena.create_token(EnumToken::CommaTokenType, TokenValue::None, None));
            }
            let mut stops: Vec<u32> = slice.get(i..).map_or_else(Vec::new, |s| s.to_vec());
            reduce_conic_color_stops(arena, &mut stops);
            result.extend(stops);
            *slice = result;
        }
        _ => {}
    }
}

/// render a token (`renderToken()`)
fn render_token(arena: &AstArena, token: u32, options: &RenderOptions, cache: Option<&RenderCache>, reducer: Option<&Reducer>) -> String {
    let t = |x: u32| arena.data_types.get(x);
    let typ = t(token);
    let supports_options;
    let (options, reducer) = if typ == EnumToken::WhenElseFunctionTokenType && arena.string_equals_ignore_case(arena.string_value.get(token), "supports") {
        supports_options = RenderOptions { minify_values: Some(false), minify: Some(false), convert_color: Some(ConvertColor::Bool(false)), ..options.clone() };
        (&supports_options, None)
    } else {
        (options, reducer)
    };
    // `options.minifyValues ??= options.minify`
    let minify_values = options.minify_values.or(options.minify) == Some(true);
    let effective;
    let options = if options.minify_values.is_none() && options.minify.is_some() {
        effective = RenderOptions { minify_values: options.minify, ..options.clone() };
        &effective
    } else {
        options
    };
    let s = |id: u32| arena.resolve_string(id);
    let own_reducer;
    match typ {
        EnumToken::UrlFunctionTokenDefType
        | EnumToken::FunctionTokenDefType
        | EnumToken::MathFunctionTokenDefType
        | EnumToken::ImageFunctionTokenDefType
        | EnumToken::ColorFunctionTokenDefType
        | EnumToken::TimingFunctionTokenDefType
        | EnumToken::WhenElseFunctionTokenDefType
        | EnumToken::SupportsFunctionTokenDefType
        | EnumToken::TimelineFunctionTokenDefType
        | EnumToken::GridTemplateFuncTokenDefType
        | EnumToken::TransformFunctionTokenDefType
        | EnumToken::ContainerFunctionTokenDefType
        | EnumToken::PseudoClassFunctionTokenDefType
        | EnumToken::GeneralEnclosedFunctionTokenDefType
        | EnumToken::CustomFunctionTokenDefType
        | EnumToken::WildCardFunctionTokenDefType
        | EnumToken::AttrFunctionTokenDefType => format!("{}(", s(arena.string_value.get(token))),
        EnumToken::ListToken => render_list(arena, arena.first_token.get(token), options, cache, None),
        EnumToken::BinaryExpressionTokenType => {
            let op = arena.numeric_value.get(token) as u8;
            let l = arena.get_child_at(token, TokenField::L).map_or(0, |_| arena.field(token, TokenField::L));
            let r = arena.get_child_at(token, TokenField::R).map_or(0, |_| arena.field(token, TokenField::R));
            let needs_parens = |x: u32| t(x) == EnumToken::BinaryExpressionTokenType && matches!(arena.numeric_value.get(x) as u8, EnumToken::Add | EnumToken::Sub);
            if op == EnumToken::Mul || op == EnumToken::Div {
                let mut result = if needs_parens(l) {
                    format!("({})", render_value_with(arena, l, options, cache, None))
                } else {
                    render_value_with(arena, l, options, cache, None).into()
                };
                result.push(if op == EnumToken::Mul { '*' } else { '/' });
                // the right operand is in parentheses when it is a sum, or a product or a fraction divided:
                // `a / (b * c)`, `a / (10 / 3)`
                if needs_parens(r)
                    || (op == EnumToken::Div
                        && ((t(r) == EnumToken::BinaryExpressionTokenType) || t(r) == EnumToken::FractionTokenType || arena.has_fraction(r)))
                {
                    result.push_str(&format!("({})", render_value_with(arena, r, options, cache, None)));
                } else {
                    result.push_str(&render_value_with(arena, r, options, cache, None));
                }
                return result;
            }
            // a sum subtracted is in parentheses: `a - (b + c)`
            let right = if op == EnumToken::Sub && needs_parens(r) {
                format!("({})", render_value_with(arena, r, options, cache, None))
            } else {
                render_value_with(arena, r, options, cache, None).into()
            };
            format!("{}{}{}", render_value_with(arena, l, options, cache, None), if op == EnumToken::Add { " + " } else { " - " }, right)
        }
        EnumToken::FractionTokenType => {
            let numerator = arena.first_child.get(token);
            let denominator = arena.last_child.get(token);
            let fraction = format!("{}/{}", render_value_default(arena, numerator), render_value_default(arena, denominator));
            if arena.numeric_value.get(denominator) != 0.0 {
                let quotient = arena.numeric_value.get(numerator) / arena.numeric_value.get(denominator);
                let value = minify_number(quotient);
                // the fraction is not rounded: 1/8 is rendered .125, 1/3 is kept
                if value.parse::<f64>().ok() == Some(quotient) && value.len() <= fraction.len() {
                    return value;
                }
            }
            fraction
        }
        EnumToken::Add => " + ".into(),
        EnumToken::Sub => " - ".into(),
        EnumToken::UniversalSelectorTokenType | EnumToken::Star | EnumToken::Mul => "*".into(),
        EnumToken::Div => "/".into(),
        EnumToken::WrappedValuesTokenType => format!("{{{}}}", render_list(arena, arena.first_token.get(token), options, cache, None)),
        EnumToken::ColorTokenType | EnumToken::ImageFunctionTokenType
            if typ == EnumToken::ColorTokenType || arena.string_equals_ignore_case(arena.string_value.get(token), "light-dark") =>
        {
            let is_color_token = typ == EnumToken::ColorTokenType;
            // the converted copy of a declaration is rendered: its hdr colors are converted, see Features::LOWER_HDR_COLORS
            if let Some(to) = options.hdr_fallback {
                if is_color_token && is_hdr_color(arena, token) {
                    let Some(converted) = lower_color(arena, token, to) else {
                        return HDR_FALLBACK_FAILURE.to_string();
                    };
                    // the converted color is not converted again
                    arena.flags.set(converted, arena.flags.get(converted) | EnumAstNodeStatus::ColorFallback);
                    return render_value_with(arena, converted, options, cache, reducer).into();
                }
            }
            // `light-dark()` of images is an image
            let is_light_dark = !is_color_token || arena.color_type.get(token) == ColorType::LIGHT_DARK;
            // the arguments of the color do not match its syntax: it is rendered as written, it is not converted nor
            // minified. `rgb(300 0 0 / 2 3)` is not `#12c0000`. the colors it contains are not converted either: the
            // origin of `lch(from red l c min(h, 10deg))` is `red`. the reducer renders with its own options: the
            // arguments are rendered without it, the comments are handled the same way, see render_reduced()
            if is_color_token && is_invalid_color(arena, token) {
                let arguments = if options.convert_color == Some(ConvertColor::Bool(false)) {
                    render_reduced(arena, arena.first_token.get(token), options, cache, reducer)
                } else {
                    let options = RenderOptions { convert_color: Some(ConvertColor::Bool(false)), ..options.clone() };
                    render_reduced(arena, arena.first_token.get(token), &options, cache, None)
                };
                return format!("{}({})", s(arena.string_value.get(token)), arguments);
            }
            if is_light_dark
                || (arena.first_token.get(token) != 0 && options.convert_color == Some(ConvertColor::Bool(false)) && arena.token_count(token) == 2)
            {
                let mut result = String::new();
                // the rendered arguments
                let mut values: Vec<String> = Vec::new();
                // the arguments can replace light-dark(), see below
                let mut replaceable = true;
                let minify_values = options.minify_values == Some(true);
                for curr in arena.token_iter(token) {
                    if t(curr) == EnumToken::IdenTokenType {
                        parse_color(arena, curr);
                    }
                    let value: String = render_value_with(arena, curr, options, cache, None).into();
                    match t(curr) {
                        EnumToken::CommaTokenType | EnumToken::WhitespaceTokenType | EnumToken::CommentTokenType => {}
                        EnumToken::ColorTokenType => {
                            // a color, when the colors are converted. `light-dark()` of images is an image
                            values.push(value.clone());
                            replaceable &= if is_color(arena, curr, None) { options.convert_color != Some(ConvertColor::Bool(false)) } else { minify_values };
                        }
                        // `none` is `image(transparent)`: `light-dark(none, none)` is `image(#0000)`
                        EnumToken::ImageTokenType if minify_values => {
                            values.push(render_transparent_image(arena, options, cache));
                        }
                        EnumToken::UrlFunctionTokenType
                        | EnumToken::ImageFunctionTokenType
                        | EnumToken::ImageTokenType
                        | EnumToken::WildCardFunctionTokenType
                        | EnumToken::AttrFunctionTokenType
                        | EnumToken::CustomFunctionTokenType => {
                            // an image or a generic value (`var()`, `env()`, `if()`, `attr()`, `--fn()`), when the
                            // values are minified
                            values.push(value.clone());
                            replaceable &= minify_values;
                        }
                        // `none` is `image(transparent)`: `light-dark(none, none)` is `image(#0000)`
                        EnumToken::IdenTokenType if minify_values && equals_ignore_case(&value, "none") => {
                            values.push(render_transparent_image(arena, options, cache));
                        }
                        _ => {
                            values.push(value.clone());
                            replaceable = false;
                        }
                    }
                    append_token(arena, &mut result, curr, |result| result.push_str(&value));
                }
                // the arguments of light-dark() resolve to the same value: light-dark() is its first argument.
                // `light-dark(red, #f00)` is `red`, `light-dark(url(a.png), url('a.png'))` is `url(a.png)`,
                // `light-dark(var(--a), var(--a))` is `var(--a)`. the values are not minified in the conditions of
                // `@supports` and `supports()`: `light-dark()` is kept
                if is_light_dark && replaceable && values.len() == 2 && values[0] == values[1] {
                    return values.swap_remove(0);
                }
                return format!("{}({})", s(arena.string_value.get(token)), result);
            }
            render_color(arena, token, options, cache, reducer)
        }
        EnumToken::UrlFunctionTokenType
        | EnumToken::ParensTokenType
        | EnumToken::FunctionTokenType
        | EnumToken::MathFunctionTokenType
        | EnumToken::ImageFunctionTokenType
        | EnumToken::TimingFunctionTokenType
        | EnumToken::PseudoClassFuncTokenType
        | EnumToken::WhenElseFunctionTokenType
        | EnumToken::TimelineFunctionTokenType
        | EnumToken::GridTemplateFuncTokenType
        | EnumToken::SupportsFunctionTokenType
        | EnumToken::ContainerFunctionTokenType
        | EnumToken::TransformFunctionTokenType
        | EnumToken::GeneralEnclosedFunctionTokenType
        | EnumToken::CustomFunctionTokenType
        | EnumToken::WildCardFunctionTokenType
        | EnumToken::AttrFunctionTokenType => {
            if typ == EnumToken::UrlFunctionTokenType && minify_values {
                if t(arena.first_token.get(token)) == EnumToken::BadUrlTokenType {
                    return "url()".into();
                }
                for child in arena.token_iter(token) {
                    if t(child) == EnumToken::StringTokenType {
                        let val = s(arena.string_value.get(child));
                        let inner: String = val.chars().skip(1).take(4).collect();
                        if inner != "data:" && url_token_matcher(&val) {
                            arena.data_types.set(child, EnumToken::UrlTokenTokenType);
                            let unquoted: String = {
                                let c: Vec<char> = val.chars().collect();
                                c[1..c.len() - 1].iter().collect()
                            };
                            arena.string_value.set(child, arena.intern_string(&unquoted));
                        }
                        break;
                    }
                }
            }
            if typ == EnumToken::ImageFunctionTokenType && minify_values {
                let mut slice = arena.tokens(token);
                minify_gradient(arena, token, &mut slice);
                // the angles of the gradients may be a unitless zero: the direction and the color stops are created by
                // the minification, they are not attached to the gradient, see is_unitless_zero_angle()
                unitless_zero_gradient_angles(arena, token, &mut slice);
                let reducer_ref: &Reducer = match reducer {
                    Some(r) => r,
                    None => {
                        own_reducer = Reducer::new(options, cache);
                        &own_reducer
                    }
                };
                let mut result = String::new();
                // the tokens may not be siblings: the arguments of a gradient are moved when they are minified
                let mut previous = 0;
                for &tk in &slice {
                    append_token_after(arena, &mut result, previous, |result| reducer_ref.reduce(arena, result, tk));
                    previous = tk;
                }
                return format!("{}({})", s(arena.string_value.get(token)), result);
            }
            if typ == EnumToken::MathFunctionTokenType && arena.token_count(token) == 1 {
                let first = arena.first_token.get(token);
                let first_type = t(first);
                if first_type != EnumToken::BinaryExpressionTokenType
                    && first_type != EnumToken::FractionTokenType
                    && first_type != EnumToken::IdenTokenType
                    && !arena.has_fraction(first)
                {
                    let reducer_ref: &Reducer = match reducer {
                        Some(r) => r,
                        None => {
                            own_reducer = Reducer::new(options, cache);
                            &own_reducer
                        }
                    };
                    return format!("{}({})", s(arena.string_value.get(token)), render_value_with(arena, first, options, cache, Some(reducer_ref)));
                }
            }
            // a media range of a ratio: `(1/1 < aspect-ratio < 3/1)` is `(1 < aspect-ratio < 3)`
            if typ == EnumToken::ParensTokenType && arena.tokens(token).iter().any(|&child| is_ratio_feature(arena, child)) {
                return format!("({})", render_tokens(arena, &without_unit_denominator(arena, &arena.tokens(token)), options, cache, reducer));
            }
            format!("{}({})", s(arena.string_value.get(token)), render_reduced(arena, arena.first_token.get(token), options, cache, reducer))
        }
        EnumToken::BlockStartTokenType => "{".into(),
        EnumToken::BlockEndTokenType => "}".into(),
        EnumToken::StartParensTokenType => "(".into(),
        EnumToken::DelimTokenType | EnumToken::EqualMatchTokenType => "=".into(),
        EnumToken::IncludeMatchTokenType => "~=".into(),
        EnumToken::DashMatchTokenType => "|=".into(),
        EnumToken::StartMatchTokenType => "^=".into(),
        EnumToken::EndMatchTokenType => "$=".into(),
        EnumToken::ContainMatchTokenType => "*=".into(),
        EnumToken::LtTokenType => "<".into(),
        EnumToken::LteTokenType => "<=".into(),
        EnumToken::Tilda | EnumToken::SubsequentSiblingCombinatorTokenType => "~".into(),
        EnumToken::Plus | EnumToken::NextSiblingCombinatorTokenType => "+".into(),
        EnumToken::GtTokenType | EnumToken::ChildCombinatorTokenType => ">".into(),
        EnumToken::GteTokenType => ">=".into(),
        EnumToken::ColumnCombinatorTokenType => "||".into(),
        EnumToken::EndParensTokenType => ")".into(),
        EnumToken::AttrStartTokenType => "[".into(),
        EnumToken::AttrEndTokenType => "]".into(),
        EnumToken::DescendantCombinatorTokenType | EnumToken::WhitespaceTokenType => " ".into(),
        EnumToken::ColonTokenType => ":".into(),
        EnumToken::DoubleColonTokenType => "::".into(),
        EnumToken::SemiColonTokenType => ";".into(),
        EnumToken::CommaTokenType => ",".into(),
        EnumToken::ImportantTokenType => "!important".into(),
        EnumToken::PipeTokenType => "|".into(),
        // the brackets of the line names are not tokens: `[a b]`
        // a constant that matches `<image>`: `none` in `light-dark(none, url(a.png))`, `background-image: none`
        EnumToken::ImageTokenType => s(arena.string_value.get(token)).to_string(),
        EnumToken::AttrTokenType | EnumToken::IdenListTokenType | EnumToken::LineNamesTokenType => format!("[{}]", render_reduced(arena, arena.first_token.get(token), options, cache, reducer)),
        EnumToken::TimeTokenType
        | EnumToken::AngleTokenType
        | EnumToken::LengthTokenType
        | EnumToken::DimensionTokenType
        | EnumToken::FrequencyTokenType
        | EnumToken::ResolutionTokenType
        | EnumToken::UserDefinedDimensionTokenType => render_dimension(arena, token, options, cache, minify_values),
        EnumToken::FlexTokenType | EnumToken::PercentageTokenType => {
            let uni = if typ == EnumToken::PercentageTokenType { "%" } else { "fr" };
            if !arena.has_fraction(token) && !arena.numeric_value.get(token).is_finite() {
                return render_non_finite(arena, token, uni).into();
            }
            let perc = if arena.has_fraction(token) {
                String::from(render_value_with(arena, arena.get_fraction(token), options, cache, None))
            } else {
                minify_number(arena.numeric_value.get(token))
            };
            if perc == "0" && calculation_context(arena, token) != CalculationContext::None {
                format!("{}{}", signed_zero(arena, token), uni)
            } else if minify_values && perc == "0" && !keeps_zero_unit_of(arena, token) {
                "0".into()
            } else if perc.contains('/') {
                perc.replacen('/', &format!("{}/", uni), 1)
            } else {
                format!("{}{}", perc, uni)
            }
        }
        EnumToken::NumberTokenType => {
            if !arena.has_fraction(token) && !arena.numeric_value.get(token).is_finite() {
                render_non_finite(arena, token, "").into()
            } else if !arena.has_fraction(token) && is_negative_zero(arena.numeric_value.get(token)) {
                if calculation_context(arena, token) == CalculationContext::None { "0" } else { "-0" }.into()
            } else if arena.has_fraction(token) {
                String::from(render_value_with(arena, arena.get_fraction(token), options, cache, None))
            } else if arena.flags.get(token) & EnumAstNodeStatus::HdrPrecision != 0 {
                minify_hdr_number(arena.numeric_value.get(token))
            } else {
                minify_number(arena.numeric_value.get(token))
            }
        }
        EnumToken::InfinityTokenType => "1/0".into(),
        EnumToken::NegativeInfinityTokenType => "-1/0".into(),
        EnumToken::NaNTokenType => "NaN".into(),
        EnumToken::AtRuleTokenType => format!("@{}", s(arena.name.get(token))),
        EnumToken::CommentTokenType | EnumToken::CDOCOMMNodeType => {
            if options.remove_comments == Some(true)
                && (options.preserve_license != Some(true) || !arena.string_starts_with(arena.string_value.get(token), "/*!"))
            {
                return String::new();
            }
            s(arena.string_value.get(token)).to_string()
        }
        EnumToken::PseudoClassTokenType | EnumToken::PseudoElementTokenType => {
            let v = s(arena.string_value.get(token));
            if typ == EnumToken::PseudoElementTokenType {
                let rest: String = v.chars().skip(1).collect();
                if PSEUDO_ELEMENTS.contains(&rest.as_str()) {
                    return rest;
                }
            }
            v.to_string()
        }
        EnumToken::CssTypeTokenType
        | EnumToken::UrlTokenTokenType
        | EnumToken::HashTokenType
        | EnumToken::IdenTokenType
        | EnumToken::StringTokenType
        | EnumToken::LiteralTokenType
        | EnumToken::UniCodeRange
        | EnumToken::DashedIdenTokenType
        | EnumToken::PseudoPageTokenType
        | EnumToken::ClassSelectorTokenType => s(arena.string_value.get(token)).to_string(),
        EnumToken::NestingSelectorTokenType => "&".into(),
        EnumToken::SupportsQueryUnaryConditionTokenType | EnumToken::WhenElseUnaryConditionTokenType | EnumToken::MediaQueryUnaryFeatureTokenType => {
            format!(
                "{} {}",
                render_value_with(arena, arena.field(token, TokenField::L), options, cache, reducer),
                render_field(arena, token, TokenField::R, options, cache, reducer)
            )
        }
        EnumToken::SupportsQueryConditionTokenType | EnumToken::WhenElseQueryConditionTokenType => format!(
            "{} {} {}",
            render_field(arena, token, TokenField::L, options, cache, reducer),
            render_value_with(arena, arena.field(token, TokenField::Op), options, cache, reducer),
            render_field(arena, token, TokenField::R, options, cache, reducer)
        ),
        EnumToken::IfConditionTokenType => {
            if !arena.has_field(token, TokenField::L) {
                return String::new();
            }
            format!(
                "{}:{}{}",
                render_field(arena, token, TokenField::L, options, cache, reducer),
                options.indent.as_deref().unwrap_or(""),
                render_field(arena, token, TokenField::R, options, cache, reducer)
            )
        }
        EnumToken::IfElseConditionTokenType => format!(
            "{}{}{}",
            render_value_with(arena, arena.field(token, TokenField::L), options, cache, reducer),
            options.indent.as_deref().unwrap_or(""),
            render_value_with(arena, arena.field(token, TokenField::R), options, cache, reducer)
        ),
        EnumToken::DeclarationNodeType => {
            let own = Reducer::new(options, cache);
            format!("{}:{}", s(arena.name.get(token)), render_declaration_value(arena, token, minify_values, reducer.unwrap_or(&own), beautifies(options)))
        }
        EnumToken::MediaQueryConditionTokenType => {
            let op = arena.field(token, TokenField::Op);
            let indent = if matches!(
                t(op),
                EnumToken::LtTokenType | EnumToken::GtTokenType | EnumToken::ColonTokenType | EnumToken::DelimTokenType | EnumToken::LteTokenType | EnumToken::GteTokenType
            ) {
                ""
            } else {
                " "
            };
            // a ratio whose denominator is 1 is a number: `(aspect-ratio: 3/1)` is `(aspect-ratio:3)`
            let ratio = is_ratio_feature(arena, arena.field(token, TokenField::L));
            format!(
                "{}{}{}{}{}",
                render_field(arena, token, TokenField::L, options, cache, reducer),
                indent,
                render_value_with(arena, op, options, cache, reducer),
                indent,
                if ratio {
                    render_ratio_field(arena, token, TokenField::R, options, cache, reducer)
                } else {
                    render_field(arena, token, TokenField::R, options, cache, reducer)
                }
            )
        }
        EnumToken::MediaRangeQueryTokenType => {
            // a ratio whose denominator is 1 is a number: `(1/1<aspect-ratio<3/1)` is `(1<aspect-ratio<3)`
            let ratio = is_ratio_feature(arena, arena.field(token, TokenField::Val));
            let bound = |field: u32| {
                if ratio {
                    render_ratio_field(arena, token, field, options, cache, reducer)
                } else {
                    render_field(arena, token, field, options, cache, reducer)
                }
            };
            format!(
                "{}{}{}{}{}",
                bound(TokenField::L),
                render_value_with(arena, arena.field(token, TokenField::Op), options, cache, reducer),
                render_field(arena, token, TokenField::Val, options, cache, reducer),
                render_value_with(arena, arena.field(token, TokenField::Op2), options, cache, reducer),
                bound(TokenField::R)
            )
        }
        EnumToken::MediaFeatureTokenType => s(arena.string_value.get(token)).to_string(),
        EnumToken::NotTokenType => "not".into(),
        EnumToken::OnlyTokenType => "only".into(),
        EnumToken::AndTokenType => "and".into(),
        EnumToken::OrTokenType => "or".into(),
        EnumToken::BadCommentTokenType | EnumToken::BadCdoTokenType | EnumToken::BadStringTokenType | EnumToken::BadUrlTokenType | EnumToken::EOFTokenType => {
            String::new()
        }
        EnumToken::ComposesSelectorNodeType => format!(
            "{}{}",
            render_field(arena, token, TokenField::L, options, cache, reducer),
            if !arena.has_field(token, TokenField::R) {
                String::new()
            } else {
                format!(" from {}", render_value_with(arena, arena.field(token, TokenField::R), options, cache, reducer))
            }
        ),
        // typescript throws `Unsupported token type`
        _ => String::new(),
    }
}

/// render a dimension: the angles are rendered in the shortest unit, the zero dimensions without unit
fn render_dimension(arena: &AstArena, token: u32, options: &RenderOptions, cache: Option<&RenderCache>, minify_values: bool) -> String {
    let typ = arena.data_types.get(token);
    if !arena.has_fraction(token) && !arena.numeric_value.get(token).is_finite() {
        return arena.with_string(arena.unit.get(token), |unit| render_non_finite(arena, token, unit));
    }
    let mut val = if arena.has_fraction(token) {
        String::from(render_value_with(arena, arena.get_fraction(token), options, cache, None))
    } else {
        minify_number(arena.numeric_value.get(token))
    };
    let mut unit = arena.resolve_string(arena.unit.get(token)).to_string();
    if typ == EnumToken::AngleTokenType && !val.contains('/') {
        let angle = get_angle(arena, token);
        let mut value = format!("{}{}", val, unit);
        let original_unit = unit.clone();
        for u in ["deg", "turn", "rad", "grad"] {
            if original_unit == u {
                continue;
            }
            let (factor, extra) = match u {
                "deg" => (360.0, 3),
                "turn" => (1.0, 4),
                "rad" => (2.0 * std::f64::consts::PI, 3),
                _ => (400.0, 4),
            };
            let v = minify_str(&to_fixed(to_precision_angle(angle * factor, anglePrecision, false), anglePrecision as usize));
            if v.len() + extra < value.len() {
                val = v.clone();
                unit = u.to_string();
                value = format!("{}{}", v, u);
            }
        }
    }
    if val == "0" {
        // in a calculation, the unit and the sign of zero are significant: `calc(0px / 0)`, `calc(1px / -0)`
        if calculation_context(arena, token) != CalculationContext::None {
            return format!("{}{}", signed_zero(arena, token), unit);
        }
        return match typ {
            EnumToken::TimeTokenType => "0s".into(),
            EnumToken::FrequencyTokenType => "0Hz".into(),
            EnumToken::ResolutionTokenType => "0x".into(),
            // a zero angle is not a number, except in some functions: `rotate: 0deg` is not `rotate: 0`
            EnumToken::AngleTokenType if !is_unitless_zero_angle(arena, token) => {
                if minify_values {
                    "0deg".into()
                } else {
                    format!("0{}", unit)
                }
            }
            _ => {
                if minify_values && !is_flex_basis(arena, token, false) {
                    "0".into()
                } else {
                    format!("0{}", unit)
                }
            }
        };
    }
    if typ == EnumToken::TimeTokenType {
        if unit == "ms" {
            let v = minify_number(js_parse_number(&val) / 1000.0);
            if v.len() < val.len() {
                return format!("{}s", v);
            }
            return format!("{}ms", val);
        }
        return format!("{}s", val);
    }
    // the shortest unit of a resolution: `192dpi` is `2x`, `dppx` is `x`
    if typ == EnumToken::ResolutionTokenType && !val.contains('/') {
        use crate::ast::math::expression::{convert_value, RESOLUTION_RENDER_UNITS};
        let from = lowercase(&unit).into_owned();
        let mut length = val.len() + if from == "dppx" { 1 } else { unit.len() };
        if from == "dppx" {
            unit = "x".into();
        }
        for u in RESOLUTION_RENDER_UNITS {
            if u == from {
                continue;
            }
            if let Some(converted) = convert_value(typ, &from, arena.numeric_value.get(token), u) {
                let v = minify_number(converted);
                if v.len() + u.len() < length {
                    length = v.len() + u.len();
                    val = v;
                    unit = u.into();
                }
            }
        }
    }
    if val.contains('/') {
        val.replacen('/', &format!("{}/", unit), 1)
    } else {
        format!("{}{}", minify_number(to_precision_value(js_parse_number(&val), crate::syntax::constants::colorPrecision)), unit)
    }
}

/// remove the whitespace that is not needed: before `!important`, after a function
/// true if a token is the `/` separator: `16 / 9`, `12px / 1.5`, `rgb(0 0 0 / 50%)`
fn is_slash(arena: &AstArena, token: u32) -> bool {
    arena.data_types.get(token) == EnumToken::LiteralTokenType && arena.with_string(arena.string_value.get(token), |s| s == "/")
}

/// Remove whitespace tokens that are not needed
pub fn filter_values(arena: &AstArena, values: &mut Vec<u32>) {
    let t = |x: u32| arena.data_types.get(x);
    let mut i = 0usize;
    while i < values.len() {
        // the whitespace around a `/` separator is dropped
        if is_slash(arena, values[i]) {
            if i > 0 && t(values[i - 1]) == EnumToken::WhitespaceTokenType {
                values.remove(i - 1);
                i -= 1;
            }
            if values.get(i + 1).is_some_and(|&n| t(n) == EnumToken::WhitespaceTokenType) {
                values.remove(i + 1);
            }
            i += 1;
            continue;
        }
        if t(values[i]) == EnumToken::ImportantTokenType && i > 0 && t(values[i - 1]) == EnumToken::WhitespaceTokenType {
            values.remove(i - 1);
        } else if is_function_type(t(values[i]))
            && (t(values[i]) != EnumToken::ColorTokenType || arena.first_token.get(values[i]) != 0)
            && !is_wild_card_type(t(values[i]))
            // `light-dark()` of generic arguments is matched like var(): `light-dark(var(--a), var(--b)) none`
            && !crate::syntax::constants::is_generic_light_dark(arena, values[i])
            && values.get(i + 1).is_some_and(|&n| t(n) == EnumToken::WhitespaceTokenType)
        {
            values.remove(i + 1);
        }
        i += 1;
    }
}
