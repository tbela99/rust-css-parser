//! Port of `doParse()` / `doParseSync()` of `src/parser/parse.ts`.
//!
//! One `async fn` serves both, with every feature: `do_parse_sync()` runs it to completion (a host that returns its
//! values synchronously resolves the `@import` rules, the css modules, ...). The restrictions of the typescript
//! `doParseSync()` (no import resolution, errors instead of loading css modules, `generateSyncScopedName()`) are kept by
//! the javascript bindings only, with `ParserOptions::sync_api_compat`.

use crate::ast::arena::{AstArena, TokenField};
use crate::ast::features::mixin::evaluate_mixins;
use crate::parser::feature_options::resolve_features;
use crate::ast::minify::{merge_rules, minify};
use crate::ast::types::{EnumAstNodeStatus, EnumToken, ModuleCaseTransformEnum as Case, ModuleScopeEnumOptions as Scope, WalkerEvent};
use crate::ast::walk::{NodeWalker, ValueWalker, WalkerValueOptions, WalkerValueResult};
use crate::fs::resolve::{dirname, resolve};
use crate::host::{resolve as await_host, Host, HostDef, HostError, HostValue};
use crate::ast::types::{Features, MergeRulesEnum};
use crate::options::{ModuleOption, ModuleScoped, ParserOptions, SourceMapOption};
use crate::parser::input::CssInput;
use crate::parser::parse::{
    allocate_token, allocate_whitespace, arena_capacity, drop_invalid_nodes, get_key_name, is_bad_token, is_custom_property_statement, is_definition_block, is_statement_end, parse_node, parse_string,
    recycle_statement_tokens, render_tokens, ParseResultStats,
};
use crate::parser::source::SourceFile;
use crate::parser::tokenize::{create_parse_info, StreamChunk, Tokenizer};
use crate::parser::utils::codes::CodeUnits;
use crate::parser::utils::hash::{hash, sync_hash, HASH_ALGORITHMS};
use crate::parser::utils::text::{camelize, equals_ignore_case};
use crate::plain::{Plain, PlainObject};
use crate::printer::render::render_value_default;
use crate::syntax::constants::is_function_def_type;
use crate::syntax::syntax::is_ident_color;
use crate::types::{ErrorDescription, ResponseType};
use crate::utils::time::{now, Millis};
use crate::validation::match_::{drop_error, match_selector_syntax, trim_array};
use std::cell::RefCell;
use crate::utils::fx::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

/// ordered string map (`Record<string, string>`)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrMap {
    entries: Vec<(String, String)>,
    index: HashMap<String, usize>,
}

impl StrMap {
    /// the value of a key
    pub fn get(&self, key: &str) -> Option<&str> {
        self.index.get(key).map(|&i| self.entries[i].1.as_str())
    }

    /// true if the map has the key
    pub fn has(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    /// set the value of a key: a new key is added at the end
    pub fn set(&mut self, key: &str, value: String) {
        match self.index.get(key) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), value));
            }
        }
    }

    /// the entries, in insertion order
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// number of entries
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// true if the map has no entry
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// `ParseResult`
#[derive(Clone)]
pub struct ParseResult {
    /// Parsed ast tree: the id of the stylesheet node in `ParseResult.arena`
    pub ast: u32,
    /// arena the ast nodes are stored in
    pub arena: Rc<AstArena>,
    /// Parse errors
    pub errors: Vec<ErrorDescription>,
    /// Parse stats
    pub stats: ParseResultStats,
    /// CSS module mapping
    pub mapping: Option<StrMap>,
    /// CSS module variables
    pub css_module_variables: Option<Vec<(String, u32)>>,
    /// css module import mapping
    pub import_mapping: Option<Vec<(String, StrMap)>>,
    /// CSS module reverse mapping
    pub rev_mapping: Option<StrMap>,
}

/// parse css synchronously: [`do_parse()`] run to completion. every feature is available; a host callback that
/// returns a pending promise is an error
pub fn do_parse_sync(tokenizer: Tokenizer, options: ParserOptions, arena: Option<Rc<AstArena>>, host: Rc<dyn Host>) -> Result<ParseResult, HostError> {
    crate::host::block_on(do_parse(tokenizer, options, arena, host))
}

/// boxed future (recursive parses)
pub type ParseFuture = Pin<Box<dyn Future<Output = Result<ParseResult, HostError>>>>;

/// parse css (`doParse()`). `arena`: the arena of the parent parse (nested parses share it)
pub fn do_parse(tokenizer: Tokenizer, options: ParserOptions, arena: Option<Rc<AstArena>>, host: Rc<dyn Host>) -> ParseFuture {
    Box::pin(do_parse_impl(tokenizer, options, arena, host))
}

/// the default options of `doParse()`, then the options of the caller
fn with_defaults(options: ParserOptions) -> ParserOptions {
    let mut o = options;
    // the fast mode settings (`fastModeOptions`), an option given explicitly takes precedence
    if o.fast_mode == Some(true) {
        o.minify.get_or_insert(false);
        // the rules are not merged: the merge costs more than the other fast mode optimizations
        o.merge_rules.get_or_insert(MergeRulesEnum::None);
    }
    o.src.get_or_insert_with(String::new);
    o.sourcemap.get_or_insert(SourceMapOption::Off);
    o.minify.get_or_insert(true);
    o.pass.get_or_insert(1);
    o.features.get_or_insert(Features::DEFAULT);
    o.parse_color.get_or_insert(true);
    o.resolve_import.get_or_insert(false);
    o.resolve_urls.get_or_insert(false);
    o.set_parent.get_or_insert(true);
    o.validation.get_or_insert(false);
    o.lenient.get_or_insert(true);
    o
}

fn module_is_set(module: &Option<ModuleOption>) -> bool {
    match module {
        None => false,
        Some(ModuleOption::Bool(b)) => *b,
        Some(ModuleOption::Flags(f)) => *f != 0,
        Some(ModuleOption::Options(_)) => true,
    }
}

/// read the next chunk of a stream (the `stream` callback of the options) and append it to the code units of the
/// tokenizer. the strings of the tokens are ranges of the code units read so far: the source text of the arena is set
/// again
async fn read_chunk(tokenizer: &mut Tokenizer, arena: &AstArena, source_index: usize, options: &ParserOptions, host: &Rc<dyn Host>) -> Result<(), HostError> {
    let callback = options.stream.ok_or_else(|| HostError("no stream reader".into()))?;
    let chunk = match await_host(host.call(callback, None, Vec::new())).await? {
        HostValue::Bytes(bytes) => Some(StreamChunk::Bytes(bytes)),
        HostValue::Str(text) => Some(StreamChunk::Text(text)),
        _ => None,
    };
    // the buffer of the tokenizer is written in place when the arena does not hold it
    arena.set_source_text(source_index, CodeUnits::Bytes(Rc::from(&[][..])), None);
    tokenizer.append(chunk);
    arena.set_source_text(source_index, tokenizer.codes().clone(), tokenizer.parse_info.utf8.clone());
    Ok(())
}

async fn do_parse_impl(tokenizer: Tokenizer, options: ParserOptions, arena: Option<Rc<AstArena>>, host: Rc<dyn Host>) -> Result<ParseResult, HostError> {
    let mut options = with_defaults(options);
    // the restrictions of the typescript sync api (bindings only)
    let is_sync = options.sync_api_compat;
    // the deprecated syntax lowering options set the flags of features, a warning is reported for each of them
    let deprecations = resolve_features(&mut options);
    if module_is_set(&options.module) {
        options.features = Some(options.features.unwrap_or(Features::DEFAULT) | Features::EXPAND_NESTING_RULES);
    }
    if !is_sync && options.resolve_import == Some(true) {
        options.resolve_urls = Some(true);
    }
    let start_time = now();
    let mut errors: Vec<ErrorDescription> = deprecations;
    let mut stats = ParseResultStats::new(options.src.as_deref().unwrap_or(""));
    let mut invalid_nodes: Vec<u32> = Vec::new();
    let mut error_start;
    let mut invalid_start;
    let mut tokenizer = tokenizer;
    let arena = arena.unwrap_or_else(|| AstArena::shared(arena_capacity(&tokenizer)));
    AstArena::register(&arena);
    let mut ast = if arena.current() == 1 { arena.root } else { arena.create_style_sheet() };
    arena.set_location(ast, Some(tokenizer.source_id()), Some(0), Some(0));
    let first_source_index = arena.source_index(tokenizer.source_id());
    let a = &*arena;
    let t = |x: u32| a.data_types.get(x);
    // the inputs of an array are parsed in order into the stylesheet, each one with its own source
    let inputs: Vec<crate::options::MergedInput> = options.inputs.clone().unwrap_or_default();
    let first_source = options.source.clone();
    let first_src = options.src.clone();
    // the length of the inputs that follow the first one: in bytes and in utf-16 code units
    let mut merged_length: u64 = 0;
    let mut merged_bytes_in: u64 = 0;
    for input_index in 0..=inputs.len() {
        let input_start_time = now();
        if input_index > 0 {
            let input = &inputs[input_index - 1];
            let text: Rc<str> = match &input.input {
                CssInput::Str(s) => s.clone(),
                CssInput::Bytes(_) => Rc::from(""),
            };
            let source = SourceFile::new(text, Vec::new(), Some(Rc::from(input.src.as_str())));
            if let Some(map) = &options.sources_map {
                map.borrow_mut().insert(source.id, source.clone());
            }
            tokenizer = Tokenizer::new(create_parse_info(Some(&input.input), source.clone()));
            // the urls, the imports and the errors of the input are located in the input
            options.source = Some(source);
            options.src = Some(input.src.clone());
            // an @import is checked against the beginning of its input
            options.input_start = Some(a.last_child.get(ast));
        }
        let mut input_stats = ParseResultStats::new(options.src.as_deref().unwrap_or(""));
        let mut stack: Vec<u32> = Vec::new();
        let mut statement: Vec<u32> = Vec::new();
        let mut tokens: Vec<u32> = Vec::new();
        let mut imports: Vec<u32> = Vec::new();
        let mut context = ast;
        // first error / invalid node of the current statement
        error_start = errors.len();
        invalid_start = invalid_nodes.len();
        let mut parens_match = 0i32;
        let mut curly_bracket_match = 0i32;
        let mut parens_block_match = 0i32;
        // '{' opened in the value of a custom property and not closed yet: `--a: {b: c}`. their '{', ';' and '}' do
        // not end the statement
        let mut value_block_match = 0i32;
        let source_index = arena.source_index(tokenizer.source_id());
        // the source maps of the nodes are rendered from the source files of the arena
        a.source_files.borrow_mut().insert(tokenizer.source_id(), tokenizer.parse_info.source.clone());
        arena.set_source_text(source_index as usize, tokenizer.codes().clone(), tokenizer.parse_info.utf8.clone());
        // whitespace outside of parentheses, at the start of a statement or before ';', '{' and '}' is not
        // significant: it is not allocated. the whitespace that follows a token is allocated when the next token is
        // read
        let mut whitespace: Option<(u32, u32)> = None;
        while tokenizer.typ != Some(EnumToken::EOF) {
            tokenizer.next();
            // a stream: the token may continue in the next chunk, the chunk is read and the token is read again
            if tokenizer.waiting {
                read_chunk(&mut tokenizer, a, source_index as usize, &options, &host).await?;
                continue;
            }
            let mut item_type = tokenizer.typ.unwrap_or(0);
            input_stats.bytes_in = tokenizer.bytes_in.unwrap_or(0) as u64;
            input_stats.tokens_count += 1;
            if parens_match == 0 {
                if item_type == EnumToken::WhitespaceTokenType {
                    if !tokens.is_empty() {
                        whitespace = Some((tokenizer.sta.unwrap_or(0) as u32, tokenizer.end.unwrap_or(0) as u32));
                    }
                    continue;
                }
                if let Some((start, end)) = whitespace.take() {
                    if !is_statement_end(item_type) {
                        let ws = allocate_whitespace(a, source_index as u32, start, end);
                        tokens.push(ws);
                        statement.push(ws);
                    }
                }
            }
            let mut item = allocate_token(a, &mut tokenizer, source_index as i32);
            if is_bad_token(item_type) {
                tokens.push(item);
                statement.push(item);
                errors.push(drop_error(a, "Bad token".into(), item, &options));
                continue;
            }
            if item_type == EnumToken::StartParensTokenType || is_function_def_type(item_type) {
                parens_match += 1;
            } else if item_type == EnumToken::EndParensTokenType && parens_match > 0 {
                parens_match -= 1;
                if parens_match == 0 {
                    parens_block_match = 0;
                }
            }
            let mut parens_block = false;
            if parens_match > 0 && item_type == EnumToken::BlockStartTokenType {
                parens_block_match += 1;
                parens_block = true;
            } else if parens_match > 0 && parens_block_match > 0 && item_type == EnumToken::BlockEndTokenType {
                parens_block_match -= 1;
                parens_block = true;
            } else if item_type == EnumToken::BlockStartTokenType && (value_block_match > 0 || is_custom_property_statement(a, &tokens, context)) {
                // the value of a custom property may contain blocks: `--a: {b: c}` is a declaration, not a rule
                value_block_match += 1;
                parens_block = true;
            } else if value_block_match > 0 && item_type == EnumToken::BlockEndTokenType {
                value_block_match -= 1;
                parens_block = true;
            } else if item_type == EnumToken::BlockStartTokenType {
                curly_bracket_match += 1;
            } else if item_type == EnumToken::BlockEndTokenType && curly_bracket_match > 0 {
                curly_bracket_match -= 1;
            }
            tokens.push(item);
            statement.push(item);
            if parens_match == 0
                && value_block_match == 0
                && !parens_block
                && matches!(item_type, EnumToken::SemiColonTokenType | EnumToken::BlockStartTokenType | EnumToken::EOFTokenType)
            {
                let node = parse_node(a, &mut tokens, context, &options, &mut errors, &mut input_stats, &mut invalid_nodes, parens_match);
                if let Some(node) = node {
                    if a.flags.get(node) & EnumAstNodeStatus::HasChildren != 0 {
                        stack.push(node);
                        context = node;
                    } else if t(node) == EnumToken::AtRuleNodeType && a.string_equals(a.name.get(node), "import") {
                        imports.push(node);
                    }
                } else if item_type == EnumToken::BlockStartTokenType {
                    let mut in_block = 1;
                    tokens.clear();
                    tokens.push(item);
                    loop {
                        tokenizer.next();
                        if tokenizer.waiting {
                            read_chunk(&mut tokenizer, a, source_index as usize, &options, &host).await?;
                            continue;
                        }
                        item = allocate_token(a, &mut tokenizer, source_index as i32);
                        item_type = tokenizer.typ.unwrap_or(0);
                        tokens.push(item);
                        statement.push(item);
                        if item_type == EnumToken::BlockStartTokenType {
                            in_block += 1;
                        } else if item_type == EnumToken::BlockEndTokenType {
                            in_block -= 1;
                        }
                        if !(in_block != 0 && tokenizer.typ != Some(EnumToken::EOF)) {
                            break;
                        }
                    }
                    if !tokens.is_empty() {
                        let mut error = ErrorDescription::drop("invalid block");
                        error.location = crate::validation::match_::token_location(a, tokens[0], &options);
                        errors.push(error);
                    }
                }
                recycle_statement_tokens(a, &statement, &errors, error_start, &invalid_nodes, invalid_start);
                statement.clear();
                tokens.clear();
                error_start = errors.len();
                invalid_start = invalid_nodes.len();
            } else if !parens_block && (parens_match == 0 || curly_bracket_match == 0) && item_type == EnumToken::BlockEndTokenType {
                parse_node(a, &mut tokens, context, &options, &mut errors, &mut input_stats, &mut invalid_nodes, parens_match);
                a.set_span(context, a.get_source_id(context), a.get_span_start(context), a.get_span_end(item));
                let previous_node = stack.pop();
                context = stack.last().copied().unwrap_or(ast);
                if options.has_feature(Features::REMOVE_EMPTY_RULES) {
                    if let Some(previous) = previous_node {
                        if a.first_child.get(previous) == 0 && !is_definition_block(a, previous) && a.last_child.get(context) == previous {
                            a.detach(previous);
                        }
                    }
                }
                recycle_statement_tokens(a, &statement, &errors, error_start, &invalid_nodes, invalid_start);
                statement.clear();
                tokens.clear();
                error_start = errors.len();
                invalid_start = invalid_nodes.len();
                parens_match = 0;
                parens_block_match = 0;
                value_block_match = 0;
                curly_bracket_match = 0;
            }
        }
        if !tokens.is_empty() {
            if let Some(node) = parse_node(a, &mut tokens, context, &options, &mut errors, &mut input_stats, &mut invalid_nodes, parens_match) {
                if t(node) == EnumToken::AtRuleNodeType && a.string_equals(a.name.get(node), "import") {
                    imports.push(node);
                }
                if a.flags.get(node) & EnumAstNodeStatus::HasChildren != 0 {
                    stack.push(node);
                }
            }
        }
        if !is_sync && !imports.is_empty() && options.resolve_import == Some(true) {
            resolve_imports(&arena, &imports, &options, &host, &mut input_stats, &mut errors).await?;
        }
        if input_index == 0 {
            stats = input_stats;
            if !inputs.is_empty() {
                stats.inputs = Some(Vec::new());
            }
        } else {
            // the inputs that follow the first one: their imports that are not resolved are dropped
            if is_sync || options.resolve_import != Some(true) {
                drop_input_imports(a, &imports, options.source.as_ref(), &mut errors);
            }
            let length = input_stats.bytes_in + input_stats.imported_bytes_in;
            // utf-8 css: the offsets are byte offsets, the length of the css is reported in utf-16 code units
            input_stats.bytes_in = a.utf16_offset(source_index as usize, input_stats.bytes_in as usize) as u64 + input_stats.imported_bytes_in;
            // the source is no longer tokenized: the code units are not kept
            a.release_source_codes(source_index as usize);
            merged_length += length;
            merged_bytes_in += input_stats.bytes_in;
            stats.nodes_count += input_stats.nodes_count;
            stats.tokens_count += input_stats.tokens_count;
            input_stats.parse = Millis(now() - input_start_time);
            input_stats.total = input_stats.parse;
            stats.inputs.get_or_insert_with(Vec::new).push(input_stats);
        }
    }
    // the options of the first input
    options.source = first_source;
    options.src = first_src;
    options.input_start = None;
    let end_parse_time = now();
    let minify_options = if options.has_feature(Features::MIXINS) {
        ParserOptions { features: Some(options.features.unwrap_or(Features::DEFAULT) & !Features::MIXINS), ..options.clone() }
    } else {
        options.clone()
    };
    if options.has_feature(Features::MIXINS) {
        drop_invalid_nodes(a, &invalid_nodes, &options);
        evaluate_mixins(a, ast, &options);
    }
    if options.has_feature(Features::EXPAND_NESTING_RULES) {
        ast = a.expand(ast);
    }
    if let Some(visitor) = options.visitor.clone() {
        apply_visitors(&arena, ast, &visitor, &mut errors, &host, is_sync).await?;
    }
    drop_invalid_nodes(a, &invalid_nodes, &options);
    // the ast is minified with Features::MINIFY_AST, only when the output is minified
    if options.minify == Some(true) && options.has_feature(Features::MINIFY_AST) {
        if a.first_child.get(ast) != 0 {
            for _ in 0..options.pass.unwrap_or(1) {
                minify(a, ast, &minify_options, true, Some(&mut errors), false);
            }
        }
    } else if matches!(options.merge_rules, Some(m) if m != MergeRulesEnum::None) && a.first_child.get(ast) != 0 {
        // the ast is not minified: the adjacent rules are merged
        merge_rules(a, ast, &minify_options);
    }
    // the render buffer is allocated from the input length, in bytes
    a.input_lengths.borrow_mut().insert(ast, (stats.bytes_in + stats.imported_bytes_in + merged_length) as u32);
    // utf-8 css: the offsets are byte offsets, the length of the css is reported in utf-16 code units
    stats.bytes_in = a.utf16_offset(first_source_index as usize, stats.bytes_in as usize) as u64 + stats.imported_bytes_in + merged_bytes_in;
    a.release_source_codes(first_source_index as usize);
    let mut end_time = now();
    stats.parse = Millis(end_parse_time - start_time);
    stats.minify = Millis(end_time - end_parse_time);
    stats.total = Millis(end_time - start_time);
    let mut result = ParseResult {
        ast,
        arena: arena.clone(),
        errors,
        stats,
        mapping: None,
        css_module_variables: None,
        import_mapping: None,
        rev_mapping: None,
    };
    if module_is_set(&options.module) {
        let parse_module_time = now();
        process_module(&mut result, &options, &host, is_sync).await?;
        end_time = now();
        result.stats.module = Some(Millis(end_time - parse_module_time));
        result.stats.total = Millis(end_time - start_time);
    }
    Ok(result)
}

/// drop the `@import` rules of an input that follows the first one, when the imports are not resolved: an `@import` is
/// only valid in the first input. the `@import` rules that are not at the beginning of their input are already invalid
fn drop_input_imports(arena: &AstArena, imports: &[u32], source: Option<&Rc<SourceFile>>, errors: &mut Vec<ErrorDescription>) {
    for &node in imports {
        if arena.parents.get(node) != 0 && (arena.flags.get(node) & EnumAstNodeStatus::StateMask) == EnumAstNodeStatus::Validated {
            let mut error = ErrorDescription::drop("@import is only valid in the first input: set resolveImport: true to resolve it".to_string());
            error.location = source.map(|source| {
                let (line, column) = source.line_starts.borrow().get_offsets(arena.get_span_start(node));
                (source.file.clone(), line, column)
            });
            errors.push(error);
            arena.release(Some(node), true);
        }
    }
}

/// drop the `@import` rules of a stylesheet that is merged into another stylesheet: they would follow the rules of the
/// stylesheet, an `@import` is only valid in the first input. the imports that are resolved (`resolveImport`) are
/// already replaced with the imported stylesheet
pub fn drop_merged_imports(arena: &AstArena, ast: u32, source: Option<&Rc<SourceFile>>, errors: &mut Vec<ErrorDescription>) {
    let mut node = arena.first_child.get(ast);
    while node != 0 {
        let next = arena.next_sibling.get(node);
        if arena.data_types.get(node) == EnumToken::AtRuleNodeType && arena.string_equals_ignore_case(arena.name.get(node), "import") {
            let mut error = ErrorDescription::drop("@import is only valid in the first input: set resolveImport: true to resolve it".to_string());
            error.location = source.map(|source| {
                let (line, column) = source.line_starts.borrow().get_offsets(arena.get_span_start(node));
                (source.file.clone(), line, column)
            });
            errors.push(error);
            arena.release(Some(node), true);
        }
        node = next;
    }
}

/// load a file with the host loader: the source file and the input
async fn load_source(host: &Rc<dyn Host>, options: &ParserOptions, absolute: &str, relative: &str, current: &str, file: &str) -> Result<(Rc<SourceFile>, CssInput), HostError> {
    let load = options.load.ok_or_else(|| HostError("no loader".into()))?;
    let mut src = PlainObject::new();
    src.set("absolute", absolute);
    src.set("relative", relative);
    let result = await_host(host.call(load, None, vec![HostValue::Plain(Plain::Object(src)), HostValue::Str(Rc::from(current)), HostValue::Number(ResponseType::ArrayBuffer as f64)])).await?;
    let (input, text) = match result {
        HostValue::Str(s) => (CssInput::Str(s.clone()), s),
        HostValue::Bytes(b) => (CssInput::Bytes(b), Rc::from("")),
        other => return Err(HostError(format!("unexpected load result {:?}", other))),
    };
    let source = SourceFile::new(text, Vec::new(), Some(Rc::from(file)));
    if let Some(map) = &options.sources_map {
        map.borrow_mut().insert(source.id, source.clone());
    }
    Ok((source, input))
}

/// resolve the `@import` rules: the imported stylesheets are parsed in the same arena (concurrently, like
/// `Promise.all()`)
async fn resolve_imports(arena: &Rc<AstArena>, imports: &[u32], options: &ParserOptions, host: &Rc<dyn Host>, stats: &mut ParseResultStats, errors: &mut Vec<ErrorDescription>) -> Result<(), HostError> {
    let a = &**arena;
    let mut tasks: Vec<Pin<Box<dyn Future<Output = (u32, Result<ParseResult, HostError>)>>>> = Vec::new();
    for &node in imports {
        if a.flags.get(node) & EnumAstNodeStatus::StateMask != EnumAstNodeStatus::Validated {
            continue;
        }
        let token = a.first_token.get(node);
        let value = a.resolve_string(a.string_value.get(token));
        let url: String = if a.data_types.get(token) == EnumToken::StringTokenType {
            let chars: Vec<char> = value.chars().collect();
            if chars.len() >= 2 { chars[1..chars.len() - 1].iter().collect() } else { String::new() }
        } else {
            value.to_string()
        };
        let options = options.clone();
        let host = host.clone();
        let arena = arena.clone();
        tasks.push(Box::pin(async move {
            let base = match options.src.as_deref() {
                Some(s) if !s.is_empty() => dirname(s),
                _ => options.cwd.clone().unwrap_or_default(),
            };
            let src = resolve(&url, &base, None);
            let result = async {
                // the files being imported, from the stylesheet to the file of the @import: a file that imports one of
                // them is a circular import. the paths are normalized by resolve()
                let mut chain: Vec<String> = options
                    .import_chain
                    .clone()
                    .unwrap_or_else(|| options.src.iter().filter(|s| !s.is_empty()).cloned().collect());
                if chain.contains(&src.absolute) {
                    chain.push(src.absolute.clone());
                    return Err(HostError(format!("{}{}", CIRCULAR_IMPORT, chain.join(" -> "))));
                }
                let (source, input) = load_source(&host, &options, &src.absolute, &src.relative, ".", &src.absolute).await?;
                let parse_info = create_parse_info(Some(&input), source);
                chain.push(src.absolute.clone());
                let child_options = ParserOptions {
                    minify: Some(false),
                    set_parent: Some(false),
                    features: Some(options.features.unwrap_or(Features::DEFAULT) & !Features::MIXINS),
                    // the file that is loaded: its imports are resolved against its directory
                    src: Some(src.absolute.clone()),
                    import_chain: Some(chain),
                    source: None,
                    // the inputs of an array are merged into the stylesheet, not into the imported file
                    inputs: None,
                    input_start: None,
                    ..options.clone()
                };
                do_parse(Tokenizer::new(parse_info), child_options, Some(arena), host.clone()).await
            }
            .await;
            (node, result)
        }));
    }
    for (node, result) in join_all(tasks).await {
        match result {
            Ok(root) => {
                stats.imported_bytes_in += root.stats.bytes_in;
                stats.nodes_count += root.stats.nodes_count;
                stats.tokens_count += root.stats.tokens_count;
                stats.imports.push(root.stats.clone());
                if a.parents.get(node) != 0 {
                    a.move_children(root.ast, a.parents.get(node), node);
                    a.detach(node);
                }
                errors.extend(root.errors);
            }
            // a circular import is not recoverable: the parse is rejected
            Err(error) if error.0.starts_with(CIRCULAR_IMPORT) => return Err(error),
            Err(error) => {
                let mut e = ErrorDescription::ignore(format!("doParse: {}", error.0));
                e.error = Some(error.0);
                errors.push(e);
            }
        }
    }
    Ok(())
}

/// the message of a circular import (`CircularImportError`): a file imports a file that is being imported. the parse
/// is rejected
pub const CIRCULAR_IMPORT: &str = "circular @import: ";

/// run futures concurrently: the results are returned in the completion order (`Promise.all()` callbacks)
async fn join_all<T>(mut futures: Vec<Pin<Box<dyn Future<Output = T>>>>) -> Vec<T> {
    let mut results: Vec<T> = Vec::new();
    std::future::poll_fn(move |cx| {
        let mut i = 0;
        while i < futures.len() {
            match futures[i].as_mut().poll(cx) {
                std::task::Poll::Ready(v) => {
                    results.push(v);
                    // the future is complete
                    drop(futures.remove(i));
                }
                std::task::Poll::Pending => i += 1,
            }
        }
        if futures.is_empty() {
            std::task::Poll::Ready(std::mem::take(&mut results))
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

// ---------------------------------------------------------------------------------------------------------------------
// visitors
// ---------------------------------------------------------------------------------------------------------------------

/// key of a handler map: a generic node name (`Declaration`, `Rule`, ...) or a token type
#[derive(Clone, Debug, PartialEq)]
enum MapKey {
    Name(&'static str),
    Token(u8),
}

type HandlerMap = Vec<(MapKey, Vec<HostDef>)>;

fn map_push(map: &mut HandlerMap, key: MapKey, value: HostDef) {
    match map.iter_mut().find(|(k, _)| *k == key) {
        Some((_, list)) => list.push(value),
        None => map.push((key, vec![value])),
    }
}

/// `ParsedVisitorHandlers`
struct ParsedVisitors {
    all_handlers: Vec<HandlerMap>,
    include_tokens: bool,
    all: Vec<HostDef>,
    pre_all: Vec<HostDef>,
    post_all: Vec<HostDef>,
    /// `Value`: the tokens of the values, not the nodes
    value: Vec<HostDef>,
    pre_value: Vec<HostDef>,
    post_value: Vec<HostDef>,
}

/// `typeof value.type == "number" && (value.type & (WalkerEvent.Enter | WalkerEvent.Leave)) != 0`: the events are flags
fn walker_event(value: &HostDef) -> Option<u32> {
    match value {
        HostDef::Number(n) => {
            let n = *n as i64 as u32;
            (n & (WalkerEvent::Enter | WalkerEvent::Leave) != 0).then_some(n)
        }
        _ => None,
    }
}

fn set_add(set: &mut Vec<HostDef>, value: HostDef) {
    let id = |d: &HostDef| if let HostDef::Fn { id, .. } = d { Some(*id) } else { None };
    if !set.iter().any(|x| id(x).is_some() && id(x) == id(&value)) {
        set.push(value);
    }
}

const GENERIC_KEYS: [&str; 5] = ["Declaration", "Rule", "AtRule", "KeyframesRule", "KeyframesAtRule"];

fn parse_visitors(def: &HostDef, errors: &mut Vec<ErrorDescription>) -> ParsedVisitors {
    let mut visitors: Vec<(Rc<str>, HostDef)> = if def.is_fn() { vec![(Rc::from("0"), def.clone())] } else { def.entries() };
    let mut all: Vec<HostDef> = Vec::new();
    let mut pre_all: Vec<HostDef> = Vec::new();
    let mut post_all: Vec<HostDef> = Vec::new();
    let mut value_handlers: Vec<HostDef> = Vec::new();
    let mut pre_value: Vec<HostDef> = Vec::new();
    let mut post_value: Vec<HostDef> = Vec::new();
    let mut values: HandlerMap = Vec::new();
    let mut pre_values: HandlerMap = Vec::new();
    let mut post_values: HandlerMap = Vec::new();
    let mut visitors_map: HandlerMap = Vec::new();
    let mut pre_visitors_map: HandlerMap = Vec::new();
    let mut post_visitors_map: HandlerMap = Vec::new();
    let mut i = 0;
    while i < visitors.len() {
        let (mut key, value) = visitors[i].clone();
        i += 1;
        if key.parse::<f64>().is_ok_and(|n| n.fract() == 0.0) {
            match &value {
                HostDef::Fn { name, .. } => key = name.clone(),
                v if v.is_object() => {
                    visitors.extend(v.entries());
                    continue;
                }
                _ => {}
            }
        }
        // several handlers for a key: `{ Declaration: [handler, { type: WalkerEvent.Enter, handler }] }`
        if let HostDef::Array(items) = &value {
            visitors.extend(items.iter().map(|item| (key.clone(), item.clone())));
            continue;
        }
        let invalid = |errors: &mut Vec<ErrorDescription>| errors.push(ErrorDescription::ignore(format!("doParse: visitor.{} is not a valid key name", key)));
        if let Some(token) = EnumToken::value(&key) {
            match &value {
                HostDef::Fn { .. } => map_push(&mut values, MapKey::Token(token), value.clone()),
                v if v.is_object() => {
                    let event = v.get("type").and_then(walker_event);
                    if let (Some(event), Some(handler)) = (event.filter(|_| v.get("handler").is_some()), v.get("handler")) {
                        if event & WalkerEvent::Enter != 0 {
                            map_push(&mut pre_values, MapKey::Token(token), handler.clone());
                        }
                        if event & WalkerEvent::Leave != 0 {
                            map_push(&mut post_values, MapKey::Token(token), handler.clone());
                        }
                    } else {
                        visitors.extend(v.entries());
                    }
                }
                _ => invalid(errors),
            }
        } else if let Some(&generic) = GENERIC_KEYS.iter().find(|k| **k == &*key) {
            match &value {
                HostDef::Fn { .. } => map_push(&mut visitors_map, MapKey::Name(generic), value.clone()),
                v if v.is_object() => {
                    let event = v.get("type").and_then(walker_event);
                    if let (Some(event), Some(handler)) = (event.filter(|_| v.get("handler").is_some()), v.get("handler")) {
                        if event & WalkerEvent::Enter != 0 {
                            map_push(&mut pre_visitors_map, MapKey::Name(generic), handler.clone());
                        }
                        if event & WalkerEvent::Leave != 0 {
                            map_push(&mut post_visitors_map, MapKey::Name(generic), handler.clone());
                        }
                    } else {
                        map_push(&mut visitors_map, MapKey::Name(generic), value.clone());
                    }
                }
                _ => invalid(errors),
            }
        } else if &*key == "All" || &*key == "visitor" || &*key == "Value" {
            // `Value` visits the tokens of the values, `All` and `visitor` every node and token
            let (handlers, pre, post) = if &*key == "Value" {
                (&mut value_handlers, &mut pre_value, &mut post_value)
            } else {
                (&mut all, &mut pre_all, &mut post_all)
            };
            match &value {
                HostDef::Fn { .. } => set_add(handlers, value.clone()),
                v if v.is_object() => {
                    let event = v.get("type").and_then(walker_event);
                    if let (Some(event), Some(handler)) = (event.filter(|_| v.get("handler").is_some()), v.get("handler")) {
                        if event & WalkerEvent::Enter != 0 {
                            set_add(pre, handler.clone());
                        }
                        if event & WalkerEvent::Leave != 0 {
                            set_add(post, handler.clone());
                        }
                    }
                }
                _ => invalid(errors),
            }
        } else {
            invalid(errors);
        }
    }
    let include_tokens = !pre_values.is_empty() || !values.is_empty() || !post_values.is_empty() || !all.is_empty() || !pre_all.is_empty() || !post_all.is_empty() || !value_handlers.is_empty() || !pre_value.is_empty() || !post_value.is_empty();
    let all_handlers: Vec<HandlerMap> = [pre_visitors_map, pre_values, visitors_map, values, post_visitors_map, post_values]
        .into_iter()
        .filter(|m| !m.is_empty())
        .collect();
    ParsedVisitors { all_handlers, include_tokens, all, pre_all, post_all, value: value_handlers, pre_value, post_value }
}

/// convert a visitor result to node ids
fn visitor_result(arena: &AstArena, host: &Rc<dyn Host>, replacement: &HostValue) -> Option<Vec<u32>> {
    let one = |v: &HostValue| -> Option<u32> {
        match v {
            HostValue::Number(n) => Some(*n as u32),
            HostValue::ForeignNode(handle, id) => {
                let other = host.arena(*handle)?;
                Some(arena.import(&other, *id, true))
            }
            HostValue::Plain(p) if p.as_object().is_some() => Some(arena.from_object(p)),
            _ => None,
        }
    };
    match replacement {
        HostValue::Array(items) => items.iter().map(|i| if matches!(i, HostValue::Number(_)) { one(i) } else { one(i) }).collect(),
        other => one(other).map(|id| vec![id]),
    }
}

/// a handler of the nodes of a type
enum VisitorStep<'a> {
    /// the id of a callback
    Fn(u32),
    /// the callbacks of a declaration or an at-rule by camelized name
    ByName(&'a HostDef),
}

/// the handlers of the nodes of a type, in the order of their calls. `is_value`: the node is a token of a value
fn visitor_steps(visitors: &ParsedVisitors, node_type: u8, is_value: bool) -> Vec<VisitorStep<'_>> {
    let mut steps = Vec::new();
    let push_fn = |steps: &mut Vec<VisitorStep>, handler: &HostDef| {
        if let HostDef::Fn { id, .. } = handler {
            steps.push(VisitorStep::Fn(*id));
        }
    };
    let generic_key: Option<&'static str> = match node_type {
        EnumToken::DeclarationNodeType => Some("Declaration"),
        EnumToken::AtRuleNodeType => Some("AtRule"),
        EnumToken::KeyframesAtRuleNodeType => Some("KeyframesAtRule"),
        EnumToken::KeyframesRuleNodeType => Some("KeyframesRule"),
        EnumToken::RuleNodeType => Some("Rule"),
        _ => None,
    };
    let has_name = matches!(node_type, EnumToken::DeclarationNodeType | EnumToken::AtRuleNodeType | EnumToken::KeyframesAtRuleNodeType);
    for handler in &visitors.pre_all {
        push_fn(&mut steps, handler);
    }
    if is_value {
        for handler in &visitors.pre_value {
            push_fn(&mut steps, handler);
        }
    }
    for handler in &visitors.all {
        push_fn(&mut steps, handler);
    }
    if is_value {
        for handler in &visitors.value {
            push_fn(&mut steps, handler);
        }
    }
    for map in &visitors.all_handlers {
        if let Some((_, list)) = generic_key.and_then(|generic| map.iter().find(|(k, _)| *k == MapKey::Name(generic))) {
            for handler in list {
                if handler.is_fn() {
                    push_fn(&mut steps, handler);
                } else if has_name {
                    steps.push(VisitorStep::ByName(handler));
                }
            }
        }
        // parse_visitors() only records functions for the token types
        if let Some((_, list)) = map.iter().find(|(k, _)| *k == MapKey::Token(node_type)) {
            for handler in list {
                push_fn(&mut steps, handler);
            }
        }
    }
    if is_value {
        for handler in &visitors.post_value {
            push_fn(&mut steps, handler);
        }
    }
    for handler in &visitors.post_all {
        push_fn(&mut steps, handler);
    }
    steps
}

async fn apply_visitors(arena: &Rc<AstArena>, ast: u32, visitor: &HostDef, errors: &mut Vec<ErrorDescription>, host: &Rc<dyn Host>, is_sync: bool) -> Result<(), HostError> {
    let a = &**arena;
    let visitors = parse_visitors(visitor, errors);
    // the nodes to visit, and true for the tokens of the values: a comment token and a comment node have the same type
    let mut nodes: Vec<(u32, bool)> = vec![(ast, false)];
    let enqueue = |node: u32, nodes: &mut Vec<(u32, bool)>| {
        if a.flags.get(node) & EnumAstNodeStatus::HasChildren != 0 {
            let mut child = a.last_child.get(node);
            while child != 0 {
                nodes.push((child, false));
                child = a.previous_sibling.get(child);
            }
        }
        if visitors.include_tokens && !matches!(a.data_types.get(node), EnumToken::RuleNodeType | EnumToken::KeyframesRuleNodeType) {
            let values = a.sub_tokens(node);
            nodes.extend(values.iter().rev().map(|&token| (token, true)));
        }
    };
    // the handlers of a node type do not change: they are collected for the first node of the type, for the nodes and
    // for the tokens of the values
    let mut steps_by_type: Vec<Option<Vec<VisitorStep>>> = (0..512).map(|_| None).collect();
    let mut handlers: Vec<u32> = Vec::new();
    while let Some((node, is_value)) = nodes.pop() {
        let node_type = a.data_types.get(node);
        let steps = steps_by_type[node_type as usize + if is_value { 256 } else { 0 }]
            .get_or_insert_with(|| visitor_steps(&visitors, node_type, is_value));
        handlers.clear();
        // the camelized name of the node: only read by the maps of handlers by name
        let mut key_name: Option<String> = None;
        for step in steps.iter() {
            match step {
                VisitorStep::Fn(id) => handlers.push(*id),
                VisitorStep::ByName(map) => {
                    let key = key_name.get_or_insert_with(|| match node_type {
                        EnumToken::KeyframesAtRuleNodeType => camelize(&a.get_value(node)),
                        _ => camelize(&a.get_name(node)),
                    });
                    if let Some(HostDef::Fn { id, .. }) = map.get(key) {
                        handlers.push(*id);
                    }
                }
            }
        }
        let mut replacement = HostValue::Null;
        let mut replaced: Option<Vec<u32>> = None;
        if !handlers.is_empty() {
            for &callable in &handlers {
                let result = host.call_node(callable, arena, node);
                replacement = if is_sync { result? } else { await_host(result).await? };
                if replacement.is_nullish() {
                    continue;
                }
                if matches!(replacement, HostValue::Number(n) if n as u32 == node) {
                    continue;
                }
                if matches!(replacement, HostValue::Array(_)) {
                    break;
                }
            }
            let same = matches!(replacement, HostValue::Number(n) if n as u32 == node);
            if !replacement.is_nullish() && !same {
                match visitor_result(a, host, &replacement) {
                    Some(ids) if ids.len() == 1 && ids[0] == node && !matches!(replacement, HostValue::Array(_)) => {}
                    Some(ids) => {
                        if a.flags.get(node) & (EnumAstNodeStatus::HasChildren | EnumAstNodeStatus::HasValues) != 0 {
                            a.replace_child(node, &ids);
                        } else {
                            a.replace_token(node, &ids);
                        }
                        replaced = Some(ids);
                    }
                    None => {
                        errors.push(
                            ErrorDescription::ignore("doParse: visitor must return node ids, objects or arrays of node ids and objects").with_node(node),
                        );
                    }
                }
            }
        }
        match replaced {
            None => enqueue(node, &mut nodes),
            Some(ids) => {
                for &id in ids.iter().rev() {
                    enqueue(id, &mut nodes);
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// css modules
// ---------------------------------------------------------------------------------------------------------------------

thread_local! {
    static SCOPED_NAMES: RefCell<HashMap<(String, String, String, u32, bool), Result<String, String>>> = RefCell::new(HashMap::default());
    static SHORT_NAMES: RefCell<(u64, HashMap<(String, String, String, u32), String>)> = RefCell::new((0, HashMap::default()));
}

/// `getShortNameGenerator`: a short name per distinct arguments
fn short_name(local: &str, file_path: &str, pattern: &str, hash_length: u32) -> String {
    SHORT_NAMES.with(|s| {
        let mut s = s.borrow_mut();
        let key = (local.to_string(), file_path.to_string(), pattern.to_string(), hash_length);
        if let Some(v) = s.1.get(&key) {
            return v.clone();
        }
        let to36 = |mut n: u64| {
            if n == 0 {
                return "0".to_string();
            }
            let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
            let mut out = Vec::new();
            while n > 0 {
                out.push(digits[(n % 36) as usize]);
                n /= 36;
            }
            out.reverse();
            String::from_utf8(out).unwrap()
        };
        let mut value = to36(s.0);
        s.0 += 1;
        while value.as_bytes()[0].is_ascii_digit() {
            value = to36(s.0);
            s.0 += 1;
        }
        s.1.insert(key, value.clone());
        value
    })
}

/// `generateScopedName()` (async: the sha hashes are allowed) and `generateSyncScopedName()`
pub fn generate_scoped_name(local_name: &str, file_path: &str, pattern: &str, hash_length: u32, sync: bool) -> Result<String, String> {
    let key = (local_name.to_string(), file_path.to_string(), pattern.to_string(), hash_length, sync);
    if let Some(v) = SCOPED_NAMES.with(|c| c.borrow().get(&key).cloned()) {
        return v;
    }
    let result = generate_scoped_name_uncached(local_name, file_path, pattern, hash_length, sync);
    SCOPED_NAMES.with(|c| c.borrow_mut().insert(key, result.clone()));
    result
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

fn generate_scoped_name_uncached(local_name: &str, file_path: &str, pattern: &str, hash_length: u32, sync: bool) -> Result<String, String> {
    let local_name = local_name.strip_prefix("--").unwrap_or(local_name);
    // `/.*?(([^/]+)\/)?([^/\\]*?)(\.([^?/]+))?([?].*)?$/`
    let (folder, file_base, ext) = split_file_path(file_path);
    let folder = sanitize(&folder);
    let path = sanitize(file_path);
    let safe_local = sanitize(local_name);
    let hash_string = format!("{}::{}", local_name, file_path);
    let mut result = String::new();
    let mut in_parens = 0;
    let mut key = String::new();
    let mut position = 0usize;
    for c in pattern.chars() {
        position += c.len_utf16();
        if c == '[' {
            in_parens += 1;
            if in_parens != 1 {
                return Err(format!("Unexpected character: '{} at position {}' in pattern '{}'", c, position - 1, pattern));
            }
            continue;
        }
        if c == ']' {
            in_parens -= 1;
            if in_parens != 0 {
                return Err(format!("Unexpected character: '{}:{}'", c, position - 1));
            }
            let mut hash_algo: Option<String> = None;
            let mut length: Option<String> = None;
            if key.contains(':') {
                let parts: Vec<String> = key.split(':').map(String::from).collect();
                if parts.len() == 2 {
                    key = parts[0].clone();
                    length = Some(parts[1].clone());
                    if key == "hash" && HASH_ALGORITHMS.contains(&parts[1].as_str()) {
                        hash_algo = length.take();
                        if sync && hash_algo.as_deref().is_some_and(|h| h.starts_with("sha")) {
                            return Err(format!(
                                "Unsupported hash algorithm: '{}'. Not supported by parseSync() or transformSync(). Use parse() or transform().",
                                hash_algo.unwrap()
                            ));
                        }
                    }
                }
                if parts.len() == 3 {
                    key = parts[0].clone();
                    hash_algo = Some(parts[1].clone());
                    length = Some(parts[2].clone());
                }
                if let Some(l) = &length {
                    let n = crate::utils::number::js_parse_number(l);
                    if !(n.is_finite() && n.fract() == 0.0) {
                        return Err(format!("Unsupported hash length: '{}'. expecting format [hash:length] or [hash:hash-algo:length]", l));
                    }
                }
            }
            let length_n: Option<usize> = length.as_deref().map(|l| crate::utils::number::js_parse_number(l) as usize);
            // `length !== fileBase.length` compares a string with a number: always true when a length is given
            let slice = length.is_some();
            let take = |s: &str| -> String {
                match length_n {
                    Some(n) if slice => s.chars().take(n).collect(),
                    _ => s.to_string(),
                }
            };
            match key.as_str() {
                "hash" => {
                    let len = length_n.unwrap_or(hash_length as usize);
                    let h = if sync { sync_hash(&hash_string, len, hash_algo.as_deref()) } else { hash(&hash_string, len, hash_algo.as_deref()) };
                    result.push_str(&h?);
                }
                "name" => result.push_str(&take(&file_base)),
                "local" => result.push_str(&if slice { take(&safe_local) } else { local_name.to_string() }),
                "ext" => result.push_str(&take(&ext)),
                "path" => result.push_str(&take(&path)),
                "folder" => result.push_str(&take(&folder)),
                _ => return Err(format!("Unsupported key: '{}'", key)),
            }
            key.clear();
            continue;
        }
        if in_parens > 0 {
            key.push(c);
        } else {
            result.push(c);
        }
    }
    Ok(format!("{}{}", if result.starts_with(|c: char| c.is_ascii_digit()) { "_" } else { "" }, result))
}

/// folder, file base and extension of a path (the groups 2, 3 and 5 of the typescript regular expression)
fn split_file_path(file_path: &str) -> (String, String, String) {
    // drop the query (`([?].*)?$`)
    let without_query = match file_path.find('?') {
        Some(i) => &file_path[..i],
        None => file_path,
    };
    let (dir, file) = match without_query.rfind('/') {
        Some(i) => (&without_query[..i], &without_query[i + 1..]),
        None => ("", without_query),
    };
    let folder = match dir.rfind('/') {
        Some(i) => &dir[i + 1..],
        None => dir,
    };
    // `([^/\\]*?)(\.([^?/]+))?`: the base stops at the first dot, the extension is the rest
    let (base, ext) = match file.find('.') {
        Some(i) if i + 1 < file.len() => (&file[..i], &file[i + 1..]),
        _ => (file, ""),
    };
    (folder.to_string(), base.to_string(), ext.to_string())
}

/// the scoped name generator of the module settings
#[derive(Clone)]
enum Generator {
    Default,
    Sync,
    Short,
    Host(u32),
}

struct ModuleSettings {
    hash_length: u32,
    file_path: String,
    scoped: u32,
    naming: u32,
    pattern: String,
    generator: Generator,
}

impl ModuleSettings {
    async fn scoped_name(&self, host: &Rc<dyn Host>, local: &str, file_path: &str) -> Result<String, HostError> {
        if self.scoped & Scope::Global != 0 {
            return Ok(local.to_string());
        }
        match self.generator {
            Generator::Default => Ok(generate_scoped_name(local, file_path, &self.pattern, self.hash_length, false)?),
            Generator::Sync => Ok(generate_scoped_name(local, file_path, &self.pattern, self.hash_length, true)?),
            Generator::Short => Ok(short_name(local, file_path, &self.pattern, self.hash_length)),
            Generator::Host(id) => {
                let args = vec![
                    HostValue::Str(Rc::from(local)),
                    HostValue::Str(Rc::from(file_path)),
                    HostValue::Str(Rc::from(self.pattern.as_str())),
                    HostValue::Number(self.hash_length as f64),
                ];
                match await_host(host.call(id, None, args)).await? {
                    HostValue::Str(s) => Ok(s.to_string()),
                    other => Ok(format!("{:?}", other)),
                }
            }
        }
    }

    /// `naming & (DashCaseOnly | CamelCaseOnly) ? getKeyName(value, naming) : value`
    fn name(&self, value: String) -> String {
        if self.naming & Case::DashCaseOnly != 0 || self.naming & Case::CamelCaseOnly != 0 {
            get_key_name(&value, self.naming)
        } else {
            value
        }
    }
}

fn unquote(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() >= 2 {
        chars[1..chars.len() - 1].iter().collect()
    } else {
        String::new()
    }
}

/// the names of `composes: <name>+ [from <file> | global]`. the other tokens are not class names: the whitespace, the
/// comments, the commas, `!important`, the numbers, the strings, ...
fn composed_names(arena: &AstArena, composes: u32) -> Vec<u32> {
    arena
        .field_tokens(composes, TokenField::L)
        .into_iter()
        .filter(|&x| matches!(arena.data_types.get(x), EnumToken::IdenTokenType | EnumToken::DashedIdenTokenType) || is_ident_color(arena, x))
        .collect()
}

/// `[...new Set([...a.split(" "), ...b])].join(" ")`
fn merge_names(current: &str, more: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    for n in current.split(' ').map(String::from).chain(more.iter().cloned()) {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out.join(" ")
}

const ANIMATION_KEYWORDS: [&str; 27] = [
    "none", "infinite", "normal", "reverse", "alternate", "alternate-reverse", "forwards", "backwards", "both", "running", "paused",
    "linear", "ease", "ease-in", "ease-out", "ease-in-out", "step-start", "step-end", "jump-start", "jump-end", "jump-none",
    "jump-both", "start", "end", "inherit", "initial", "unset",
];

const GRID_PROPERTIES: [&str; 11] = [
    "grid-column",
    "grid-column-start",
    "grid-column-end",
    "grid-row",
    "grid-row-start",
    "grid-row-end",
    "grid",
    "grid-area",
    "grid-template",
    "grid-template-columns",
    "grid-template-rows",
];

/// the grid properties that contain the names of the areas, in strings
const GRID_AREAS_PROPERTIES: [&str; 3] = ["grid", "grid-template", "grid-template-areas"];

/// the keywords of the grid properties that are not scoped by the css modules: they are not the name of an area or a line
const GRID_KEYWORDS: [&str; 15] = [
    "auto", "auto-fill", "auto-fit", "auto-flow", "dense", "max-content", "min-content", "none", "span", "subgrid", "inherit",
    "initial", "revert", "revert-layer", "unset",
];

async fn process_module(result: &mut ParseResult, options: &ParserOptions, host: &Rc<dyn Host>, is_sync: bool) -> Result<(), HostError> {
    let arena = result.arena.clone();
    let a = &*arena;
    let t = |x: u32| a.data_types.get(x);
    let s = |id: u32| a.resolve_string(id).to_string();
    let module_options = match &options.module {
        Some(ModuleOption::Options(o)) => Some(o.clone()),
        _ => None,
    };
    let mut settings = ModuleSettings {
        hash_length: module_options.as_ref().and_then(|o| o.hash_length).unwrap_or(5),
        file_path: module_options.as_ref().and_then(|o| o.file_path.clone()).unwrap_or_default(),
        scoped: Scope::Local,
        naming: module_options.as_ref().and_then(|o| o.naming).unwrap_or(Case::IgnoreCase),
        pattern: module_options.as_ref().and_then(|o| o.pattern.clone()).unwrap_or_default(),
        generator: match module_options.as_ref().and_then(|o| o.generate_scoped_name) {
            Some(id) => Generator::Host(id),
            None => {
                if is_sync {
                    Generator::Sync
                } else {
                    Generator::Default
                }
            }
        },
    };
    if let Some(scoped) = module_options.as_ref().and_then(|o| o.scoped) {
        settings.scoped = match scoped {
            ModuleScoped::Bool(b) => {
                if b {
                    Scope::Local
                } else {
                    Scope::Global
                }
            }
            ModuleScoped::Flags(f) => f,
        };
    }
    let pattern: Option<String> = match &options.module {
        Some(ModuleOption::Bool(_)) => None,
        _ => Some(settings.pattern.clone()),
    };
    let src = options.src.clone().unwrap_or_default();
    let cwd = options.cwd.clone().unwrap_or_default();
    let mut file_path = match &options.module {
        Some(ModuleOption::Bool(_)) => src.clone(),
        _ => module_options.as_ref().and_then(|o| o.file_path.clone()).unwrap_or_else(|| src.clone()),
    };
    file_path = if file_path.is_empty() { resolve(&src, &cwd, None).relative } else { resolve(&file_path, &dirname(&src), Some(&cwd)).relative };
    if let Some(ModuleOption::Flags(m)) = &options.module {
        let m = *m;
        if m & Case::CamelCase != 0 {
            settings.naming = Case::CamelCase;
        } else if m & Case::CamelCaseOnly != 0 {
            settings.naming = Case::CamelCaseOnly;
        } else if m & Case::DashCase != 0 {
            settings.naming = Case::DashCase;
        } else if m & Case::DashCaseOnly != 0 {
            settings.naming = Case::DashCaseOnly;
        }
        if m & Scope::Global != 0 {
            settings.scoped = Scope::Global;
        }
        if m & Scope::Pure != 0 {
            settings.scoped |= Scope::Pure;
        }
        if m & Scope::Shortest != 0 {
            settings.scoped |= Scope::Shortest;
        }
        if m & Scope::ICSS != 0 {
            settings.scoped |= Scope::ICSS;
        }
    }
    if settings.scoped & Scope::Shortest != 0 {
        settings.generator = Generator::Short;
    }
    settings.file_path = file_path.clone();
    settings.pattern = match pattern.filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => {
            if file_path.is_empty() {
                "[local]_[hash]".into()
            } else {
                "[local]_[hash]_[name]".into()
            }
        }
    };
    let mut global: crate::utils::fx::HashSet<u32> = std::collections::HashSet::default();
    let mut global_rules: crate::utils::fx::HashSet<u32> = std::collections::HashSet::default();
    // not needed: the walker visits a token once
    // let mut processed: crate::utils::fx::HashSet<u32> = std::collections::HashSet::default();
    let mut import_mapping: Vec<(String, StrMap)> = Vec::new();
    let mut css_variables_map: HashMap<String, Vec<(String, u32)>> = HashMap::default();
    let mut imported_css_variables: Vec<(String, u32)> = Vec::new();
    let mut mapping = StrMap::default();
    let mut rev_mapping = StrMap::default();
    let ast = result.ast;
    let mut walker = NodeWalker::new(ast, None, false);
    while let Some(node) = walker.next(a) {
        let parent = a.parents.get(node);
        let node_type = t(node);
        if node_type == EnumToken::CssVariableImportTokenType {
            if is_sync {
                let (line, column) = options.source.as_ref().map_or((0, 0), |s| s.line_starts.borrow().get_offsets(a.get_span_start(node)));
                let file = options.source.as_ref().and_then(|s| s.file.clone()).map_or(String::new(), |f| f.to_string());
                return Err(HostError(format!(
                    "css variable import not supported by parseSync() or transformSync(). use parse() or transform() instead.\nat {}:{}:{}",
                    file, line, column
                )));
            }
            let string_token = a.find_token(node, |ar, x| ar.data_types.get(x) == EnumToken::StringTokenType).unwrap_or(0);
            let url = unquote(&s(a.string_value.get(string_token)));
            let resolved = resolve(&url, &dirname(&src), Some(&cwd));
            let (source, input) = load_source(host, options, &resolved.absolute, &resolved.relative, "", &resolved.relative).await?;
            let parse_info = create_parse_info(Some(&input), source.clone());
            let child_options = ParserOptions {
                source: Some(source),
                minify: Some(false),
                set_parent: Some(false),
                features: Some(options.features.unwrap_or(Features::DEFAULT) & !Features::MIXINS),
                src: Some(resolved.relative.clone()),
                ..options.clone()
            };
            let root = do_parse(Tokenizer::new(parse_info), child_options, Some(arena.clone()), host.clone()).await?;
            css_variables_map.insert(s(a.name.get(node)), root.css_module_variables.unwrap_or_default());
            a.detach(node);
            continue;
        }
        if node_type == EnumToken::CssVariableDeclarationMapTokenType {
            let from_token = a.field_tokens(node, TokenField::L).into_iter().find(|&x| t(x) == EnumToken::IdenTokenType || is_ident_color(a, x)).unwrap_or(0);
            let from = s(a.string_value.get(from_token));
            match css_variables_map.get(&from) {
                None => {
                    result.errors.push(ErrorDescription::drop(format!("could not resolve @value import from '{}'", from)).with_node(node));
                }
                Some(vars) => {
                    for token in a.token_iter(node) {
                        if t(token) == EnumToken::IdenTokenType || is_ident_color(a, token) {
                            let name = s(a.string_value.get(token));
                            match vars.iter().find(|(k, _)| *k == name) {
                                None => {
                                    result.errors.push(ErrorDescription::drop(format!("value '{}' is not exported from '{}'", name, from)).with_node(node));
                                }
                                Some((_, v)) => {
                                    let v = *v;
                                    let list = result.css_module_variables.get_or_insert_with(Vec::new);
                                    set_pair(list, &name, v);
                                    set_pair(&mut imported_css_variables, &name, v);
                                }
                            }
                        }
                    }
                }
            }
            a.detach(node);
            continue;
        }
        if node_type == EnumToken::CssVariableTokenType {
            if parent != 0 && t(parent) == EnumToken::StyleSheetNodeType {
                let list = result.css_module_variables.get_or_insert_with(Vec::new);
                set_pair(list, &s(a.name.get(node)), node);
            }
            a.detach(node);
            continue;
        }
        if node_type == EnumToken::DeclarationNodeType {
            let name = s(a.name.get(node));
            if name.starts_with("--") {
                let value = settings.scoped_name(host, &name, &settings.file_path).await?;
                mapping.set(&name, format!("--{}", settings.name(value)));
                rev_mapping.set(&name, name.clone());
                a.name.set(node, a.intern_string(mapping.get(&name).unwrap()));
            }
            let name = s(a.name.get(node));
            if equals_ignore_case("composes", &name) {
                let compose_selectors: Vec<u32> =
                    a.token_iter(node).filter(|&x| t(x) == EnumToken::ComposesSelectorNodeType && !composed_names(a, x).is_empty()).collect();
                let mut parent_rule = parent;
                while parent_rule != 0 && t(parent_rule) != EnumToken::RuleNodeType {
                    parent_rule = a.parents.get(parent_rule);
                }
                if compose_selectors.is_empty() {
                    result.errors.push(ErrorDescription::drop("composes is empty").with_node(node));
                    a.detach(node);
                    continue;
                }
                let resolved_src = resolve(&src, &cwd, None);
                for token in compose_selectors {
                    if !a.has_field(token, TokenField::R) {
                        for rule in composed_names(a, token) {
                            let rv = s(a.string_value.get(rule));
                            if !mapping.has(&rv) {
                                let value = settings.scoped_name(host, &rv, &settings.file_path).await?;
                                let prefix = if t(rule) == EnumToken::DashedIdenTokenType { "--" } else { "" };
                                mapping.set(&rv, format!("{}{}", prefix, settings.name(value)));
                                let mapped = mapping.get(&rv).unwrap().to_string();
                                rev_mapping.set(&mapped, rv.clone());
                            }
                            if parent_rule != 0 {
                                for tk in a.token_iter(parent_rule) {
                                    if t(tk) == EnumToken::ClassSelectorTokenType {
                                        let val: String = s(a.string_value.get(tk)).chars().skip(1).collect();
                                        if let Some(key) = rev_mapping.get(&val).map(String::from) {
                                            let merged = merge_names(mapping.get(&key).unwrap_or(""), &[mapping.get(&rv).unwrap_or("").to_string()]);
                                            mapping.set(&key, merged);
                                        }
                                    }
                                }
                            }
                        }
                    } else if t(a.field(token, TokenField::R)) == EnumToken::StringTokenType {
                        if is_sync {
                            let (line, column) = options.source.as_ref().map_or((0, 0), |s| s.line_starts.borrow().get_offsets(a.get_span_start(node)));
                            let file = options.source.as_ref().and_then(|s| s.file.clone()).map_or(String::new(), |f| f.to_string());
                            return Err(HostError(format!(
                                "composes from file is not supported using parseSync() or transformSync(). Use parse() or transform() instead.\nat {}:{}:{}",
                                file, line, column
                            )));
                        }
                        let url = unquote(&s(a.string_value.get(a.field(token, TokenField::R))));
                        let resolved = resolve(&url, &dirname(&src), Some(&cwd));
                        let (source, input) = load_source(host, options, &resolved.absolute, &resolved.relative, "", &resolved.relative).await?;
                        let child_source = SourceFile::new(Rc::from(""), Vec::new(), Some(Rc::from(resolved.relative.as_str())));
                        let _ = source;
                        let parse_info = create_parse_info(Some(&input), child_source);
                        let child_options = ParserOptions {
                            minify: Some(false),
                            set_parent: Some(false),
                            features: Some(options.features.unwrap_or(Features::DEFAULT) & !Features::MIXINS),
                            src: Some(resolved.relative.clone()),
                            ..options.clone()
                        };
                        let mut root = do_parse(Tokenizer::new(parse_info), child_options, Some(arena.clone()), host.clone()).await?;
                        let mut src_index = resolve(&resolved.absolute, &resolved_src.absolute, None).relative;
                        if !src_index.starts_with('/') && !src_index.starts_with("../") {
                            src_index = format!("./{}", src_index);
                        }
                        let mut root_mapping = root.mapping.take().unwrap_or_default();
                        let mut root_rev = root.rev_mapping.take().unwrap_or_default();
                        if !root_mapping.is_empty() && !import_mapping.iter().any(|(k, _)| *k == src_index) {
                            import_mapping.push((src_index.clone(), StrMap::default()));
                        }
                        if parent_rule != 0 {
                            for tk in a.token_iter(parent_rule) {
                                if t(tk) == EnumToken::ClassSelectorTokenType {
                                    let val: String = s(a.string_value.get(tk)).chars().skip(1).collect();
                                    if let Some(key) = rev_mapping.get(&val).map(String::from) {
                                        let mut values: Vec<String> = Vec::new();
                                        for iden in composed_names(a, token) {
                                            let iv = s(a.string_value.get(iden));
                                            if !root_mapping.has(&iv) {
                                                let value = settings.scoped_name(host, &iv, &src_index).await?;
                                                root_mapping.set(&iv, settings.name(value));
                                                let mapped = root_mapping.get(&iv).unwrap().to_string();
                                                root_rev.set(&mapped, iv.clone());
                                            }
                                            let mapped = root_mapping.get(&iv).unwrap().to_string();
                                            match import_mapping.iter_mut().find(|(k, _)| *k == src_index) {
                                                Some(entry) => entry.1.set(&iv, mapped.clone()),
                                                // the file may not contain a class name
                                                None => {
                                                    let mut entry = StrMap::default();
                                                    entry.set(&iv, mapped.clone());
                                                    import_mapping.push((src_index.clone(), entry));
                                                }
                                            }
                                            values.push(mapped);
                                        }
                                        let merged = merge_names(mapping.get(&key).unwrap_or(""), &values);
                                        mapping.set(&key, merged);
                                    }
                                }
                            }
                        }
                    } else if parent_rule != 0 {
                        let from = a.field(token, TokenField::R);
                        if t(from) == EnumToken::IdenTokenType && equals_ignore_case("global", &s(a.string_value.get(from))) {
                            for tk in a.token_iter(parent_rule) {
                                if t(tk) == EnumToken::ClassSelectorTokenType {
                                    let val: String = s(a.string_value.get(tk)).chars().skip(1).collect();
                                    if let Some(key) = rev_mapping.get(&val).map(String::from) {
                                        let composed: Vec<String> = composed_names(a, token).into_iter().map(|c| s(a.string_value.get(c))).collect();
                                        let merged = merge_names(mapping.get(&key).unwrap_or(""), &composed);
                                        mapping.set(&key, merged);
                                    }
                                }
                            }
                        } else {
                            result.errors.push(ErrorDescription::drop(format!("composes '{}' is not supported", render_value_default(a, from))).with_node(node));
                        }
                    }
                }
                a.detach(node);
            }
            let name = s(a.name.get(node));
            if GRID_PROPERTIES.contains(&name.as_str()) {
                let mut values = ValueWalker::of_node(a, node, WalkerValueOptions::default(), false);
                while let Some(value) = values.next(a) {
                    if t(value) != EnumToken::IdenTokenType || GRID_KEYWORDS.contains(&s(a.lower_string_id(a.string_value.get(value))).as_str()) {
                        continue;
                    }
                    let mut iden = s(a.string_value.get(value));
                    let mut suffix = "";
                    if let Some(rest) = iden.strip_suffix("-start") {
                        suffix = "-start";
                        iden = rest.to_string();
                    } else if let Some(rest) = iden.strip_suffix("-end") {
                        suffix = "-end";
                        iden = rest.to_string();
                    }
                    if !mapping.has(&iden) {
                        let generated = settings.scoped_name(host, &iden, &settings.file_path).await?;
                        mapping.set(&iden, generated.clone());
                        rev_mapping.set(&generated, iden.clone());
                    }
                    // the lines `foo-start` and `foo-end` are named after the area `foo`
                    let scoped_name = format!("{}{}", mapping.get(&iden).unwrap_or("undefined"), suffix);
                    if !suffix.is_empty() {
                        iden.push_str(suffix);
                        if !mapping.has(&iden) {
                            mapping.set(&iden, scoped_name.clone());
                            rev_mapping.set(&scoped_name, iden);
                        }
                    }
                    a.string_value.set(value, a.intern_string(&scoped_name));
                }
            }
            if GRID_AREAS_PROPERTIES.contains(&name.as_str()) {
                for token in a.token_iter(node) {
                    if t(token) == EnumToken::StringTokenType {
                        let str = s(a.string_value.get(token));
                        let tokens = parse_string(a, &unquote(&str));
                        let mut values = ValueWalker::of_tokens(&tokens, WalkerValueOptions::default(), false);
                        while let Some(value) = values.next(a) {
                            if matches!(t(value), EnumToken::IdenTokenType | EnumToken::DashedIdenTokenType) {
                                let v = s(a.string_value.get(value));
                                if let Some(m) = mapping.get(&v).map(String::from) {
                                    a.string_value.set(value, a.intern_string(&m));
                                } else {
                                    let generated = settings.scoped_name(host, &v, &settings.file_path).await?;
                                    mapping.set(&v, generated.clone());
                                    rev_mapping.set(&generated, v.clone());
                                    a.string_value.set(value, a.intern_string(&generated));
                                }
                            }
                        }
                        let first = str.chars().next().map(String::from).unwrap_or_default();
                        let last = str.chars().last().map(String::from).unwrap_or_default();
                        let rendered = format!("{}{}{}", first, render_tokens(a, &tokens, None), last);
                        a.string_value.set(token, a.intern_string(&rendered));
                    }
                }
            } else if name == "animation" || name == "animation-name" {
                let mut values = ValueWalker::of_node(a, node, WalkerValueOptions::default(), false);
                while let Some(value) = values.next(a) {
                    let v = s(a.string_value.get(value));
                    if t(value) == EnumToken::IdenTokenType && !ANIMATION_KEYWORDS.contains(&v.as_str()) {
                        if !mapping.has(&v) {
                            let generated = settings.scoped_name(host, &v, &settings.file_path).await?;
                            mapping.set(&v, generated.clone());
                            rev_mapping.set(&generated, v.clone());
                        }
                        a.string_value.set(value, a.intern_string(mapping.get(&v).unwrap()));
                    }
                }
            }
            let mut values = ValueWalker::of_node(a, node, WalkerValueOptions::default(), false);
            while let Some(value) = values.next(a) {
                if t(value) == EnumToken::DashedIdenTokenType {
                    if let Some(mapped) = mapping.get(&s(a.string_value.get(value))).map(String::from) {
                        a.string_value.set(value, a.intern_string(&mapped));
                    }
                } else if t(value) == EnumToken::IdenTokenType || is_ident_color(a, value) {
                    let v = s(a.string_value.get(value));
                    if let Some(&(_, var)) = imported_css_variables.iter().find(|(k, _)| *k == v) {
                        let copies: Vec<u32> = a.tokens(var).into_iter().map(|tk| a.clone_node_deep(tk, true, None)).collect();
                        a.replace_token(value, &copies);
                    }
                }
            }
        } else if node_type == EnumToken::RuleNodeType || is_scope_at_rule(a, node) {
            if node_type == EnumToken::RuleNodeType {
                let mut tokens = parse_string(a, &s(a.name.get(node)));
                let mut ignored = Vec::new();
                match_selector_syntax(a, &mut tokens, &mut ignored, options, true);
                trim_array(a, &mut tokens);
                a.set_token_list(node, &tokens);
                collect_global_tokens(a, node, &tokens, &mut global, &mut global_rules);
            } else {
                set_scope_tokens(a, node, options, &mut global, &mut global_rules);
            }
            let mut has_id_or_class = false;
            let mut values = ValueWalker::of_node(
                a,
                node,
                WalkerValueOptions {
                    fn_: Some(Box::new(|ar, value, _| {
                        let tv = ar.data_types.get(value);
                        if tv == EnumToken::PseudoClassTokenType || tv == EnumToken::PseudoElementTokenType {
                            let val = ar.resolve_string(ar.lower_string_id(ar.string_value.get(value)));
                            if val == ":local" || val == ":global" {
                                let next = ar.next_sibling.get(value);
                                ar.detach(value);
                                if next != 0 && matches!(ar.data_types.get(next), EnumToken::WhitespaceTokenType | EnumToken::DescendantCombinatorTokenType) {
                                    ar.detach(next);
                                }
                            }
                        } else if tv == EnumToken::PseudoClassFuncTokenType {
                            let val = ar.resolve_string(ar.lower_string_id(ar.string_value.get(value)));
                            if val == ":global" || val == ":local" {
                                let children = ar.tokens(value);
                                set_global_tokens(a, &children, &mut global, val == ":global");
                                a.replace_child(value, &children);
                                return WalkerValueResult::Tokens(children);
                            }
                        }
                        WalkerValueResult::None
                    })),
                    ..Default::default()
                },
                false,
            );
            let mut visited: Vec<u32> = Vec::new();
            while let Some(value) = values.next(a) {
                visited.push(value);
            }
            drop(values);
            for value in visited {
                // an id is parsed as a color: `#abc`, see parse_selector()
                if t(value) == EnumToken::ColorTokenType && a.resolve_string(a.string_value.get(value)).starts_with('#') {
                    a.data_types.set(value, EnumToken::HashTokenType);
                }
                if matches!(t(value), EnumToken::HashTokenType | EnumToken::ClassSelectorTokenType) {
                    has_id_or_class = true;
                }
                // not reachable: the walker visits a token once
                // if !processed.insert(value) {
                //     continue;
                // }
                if matches!(t(value), EnumToken::PseudoClassTokenType | EnumToken::PseudoElementTokenType | EnumToken::PseudoClassFuncTokenType) {
                    continue;
                }
                if global.contains(&value) {
                    continue;
                }
                if t(value) == EnumToken::ClassSelectorTokenType {
                    let val: String = s(a.string_value.get(value)).chars().skip(1).collect();
                    if !mapping.has(&val) {
                        let generated = settings.scoped_name(host, &val, &settings.file_path).await?;
                        mapping.set(&val, settings.name(generated));
                        let mapped = mapping.get(&val).unwrap().to_string();
                        rev_mapping.set(&mapped, val.clone());
                    }
                    a.string_value.set(value, a.intern_string(&format!(".{}", mapping.get(&val).unwrap())));
                }
            }
            if node_type != EnumToken::RuleNodeType {
                let rendered = render_tokens(a, &a.tokens(node), Some(options));
                a.string_value.set(node, a.intern_string(&rendered));
                continue;
            }
            if settings.scoped & Scope::Pure != 0 && !has_id_or_class {
                let (line, column) = options.source.as_ref().map_or((0, 0), |s| s.line_starts.borrow().get_offsets(a.get_span_start(node)));
                return Err(HostError(format!("pure module: No id or class found in selector '{}' at '{}:{}'", s(a.name.get(node)), line, column)));
            }
            let selector: String = a.tokens(node).iter().map(|&tk| render_value_default(a, tk)).collect();
            a.name.set(node, a.intern_string(&selector));
        } else if node_type == EnumToken::AtRuleNodeType || node_type == EnumToken::KeyframesAtRuleNodeType {
            let val = a.resolve_string(a.lower_string_id(a.name.get(node)));
            if a.first_token.get(node) == 0 {
                let tokens = parse_string(a, &s(a.string_value.get(node)));
                a.set_token_list(node, &tokens);
            }
            if val == "property" || val == "keyframes" {
                let prefix = if val == "property" { "--" } else { "" };
                for value in a.tokens(node) {
                    let matches_type = (prefix == "--" && t(value) == EnumToken::DashedIdenTokenType) || (prefix.is_empty() && t(value) == EnumToken::IdenTokenType);
                    if matches_type {
                        let v = s(a.string_value.get(value));
                        if !mapping.has(&v) {
                            let generated = settings.scoped_name(host, &v, &settings.file_path).await?;
                            mapping.set(&v, format!("{}{}", prefix, settings.name(generated)));
                            let mapped = mapping.get(&v).unwrap().to_string();
                            rev_mapping.set(&mapped, v.clone());
                        }
                        a.string_value.set(value, a.intern_string(mapping.get(&v).unwrap()));
                    }
                }
                let rendered = render_tokens(a, &a.tokens(node), None);
                a.string_value.set(node, a.intern_string(&rendered));
            }
        }
    }
    if settings.naming & Case::IgnoreCase == 0 {
        let mut renamed = StrMap::default();
        rev_mapping = StrMap::default();
        for (key, value) in mapping.entries() {
            let key_name = get_key_name(key, settings.naming);
            renamed.set(&key_name, value.clone());
            rev_mapping.set(value, key_name);
        }
        mapping = renamed;
    }
    result.mapping = Some(mapping);
    result.rev_mapping = Some(rev_mapping);
    if settings.scoped & Scope::ICSS != 0 && !import_mapping.is_empty() {
        result.import_mapping = Some(import_mapping);
    }
    Ok(())
}

fn set_pair(list: &mut Vec<(String, u32)>, key: &str, value: u32) {
    match list.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value,
        None => list.push((key.to_string(), value)),
    }
}

/// record that the tokens and their children are global, or local: the names of the global selectors are not scoped
fn set_global_tokens(arena: &AstArena, tokens: &[u32], global: &mut crate::utils::fx::HashSet<u32>, is_global: bool) {
    for &token in tokens {
        if is_global {
            global.insert(token);
        } else {
            global.remove(&token);
        }
        if arena.first_token.get(token) != 0 {
            set_global_tokens(arena, &arena.tokens(token), global, is_global);
        }
    }
}

/// true if the node is `@scope`: its prelude contains selectors
fn is_scope_at_rule(arena: &AstArena, node: u32) -> bool {
    arena.data_types.get(node) == EnumToken::AtRuleNodeType && arena.string_equals_ignore_case(arena.name.get(node), "scope")
}

/// parse the prelude of `@scope`: the tokens are parsed from its value because `&` was replaced when the nested rules
/// were expanded. the parentheses and the selectors are siblings, see parse_scope_selector()
///
/// - `global`: the global tokens
/// - `global_rules`: the rules whose selectors end in the global scope
fn set_scope_tokens(arena: &AstArena, node: u32, options: &ParserOptions, global: &mut crate::utils::fx::HashSet<u32>, global_rules: &mut crate::utils::fx::HashSet<u32>) {
    let mut tokens = Vec::new();
    let value = arena.resolve_string(arena.string_value.get(node)).to_string();
    for token in parse_string(arena, &value) {
        if arena.data_types.get(token) != EnumToken::ParensTokenType {
            tokens.push(token);
            continue;
        }
        let mut selector = arena.tokens(token);
        let mut ignored = Vec::new();
        match_selector_syntax(arena, &mut selector, &mut ignored, options, true);
        trim_array(arena, &mut selector);
        collect_global_tokens(arena, node, &selector, global, global_rules);
        tokens.push(arena.create_token(EnumToken::StartParensTokenType, crate::ast::arena::TokenValue::None, None));
        tokens.extend(selector);
        tokens.push(arena.create_token(EnumToken::EndParensTokenType, crate::ast::arena::TokenValue::None, None));
    }
    arena.set_token_list(node, &tokens);
}

/// record the tokens that follow the keyword `:global` in the selectors of a rule, until `:local` or the end of the
/// selector: `:global .a :local .b`. the rules nested in a rule whose selectors end in the global scope are global:
/// `:global { .a {} }`
///
/// - `global`: the global tokens
/// - `global_rules`: the rules whose selectors end in the global scope
fn collect_global_tokens(arena: &AstArena, rule: u32, tokens: &[u32], global: &mut crate::utils::fx::HashSet<u32>, global_rules: &mut crate::utils::fx::HashSet<u32>) {
    let mut parent = arena.parents.get(rule);
    while parent != 0 && arena.data_types.get(parent) != EnumToken::RuleNodeType {
        parent = arena.parents.get(parent);
    }
    let inherited = global_rules.contains(&parent);
    // every selector ends in the global scope
    let mut global_rule = true;
    let mut is_global = inherited;
    for &token in tokens {
        let typ = arena.data_types.get(token);
        if typ == EnumToken::CommaTokenType {
            global_rule &= is_global;
            is_global = inherited;
        } else if typ == EnumToken::PseudoClassTokenType || typ == EnumToken::PseudoElementTokenType {
            if arena.string_equals_ignore_case(arena.string_value.get(token), ":global") {
                is_global = true;
            } else if arena.string_equals_ignore_case(arena.string_value.get(token), ":local") {
                is_global = false;
            }
        } else if is_global {
            set_global_tokens(arena, &[token], global, true);
        }
    }
    if global_rule && is_global {
        global_rules.insert(rule);
    }
}
