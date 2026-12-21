//! Port of the option interfaces of `src/@types/index.d.ts` (`ParserOptions`, `ParserSyncOptions`, `MinifyOptions`,
//! `ValidationOptions`, `RenderOptions`, `ModuleSyncOptions`, ...).
//!
//! The typescript options object is shared and mutated by the parser (`source`, `parseInfo`, `sourcesMap`, ...): the
//! port keeps a single struct passed by reference. Host callbacks (loaders, visitors, scoped name generators) are
//! defined in [`crate::host`].

use crate::ast::types::MergeRulesEnum;
use crate::parser::source::SourceFile;
use std::cell::RefCell;
use std::rc::Rc;

/// sources of a parse, by id, in insertion order (`Map` in typescript)
#[derive(Default, Debug)]
pub struct Sources {
    entries: Vec<(u32, Rc<SourceFile>)>,
}

impl Sources {
    /// a source file by id
    pub fn get(&self, id: u32) -> Option<Rc<SourceFile>> {
        self.entries.iter().find(|(k, _)| *k == id).map(|(_, v)| v.clone())
    }

    /// `map.set(id, source)`: replaced in place when the id exists
    pub fn insert(&mut self, id: u32, source: Rc<SourceFile>) {
        match self.entries.iter_mut().find(|(k, _)| *k == id) {
            Some(entry) => entry.1 = source,
            None => self.entries.push((id, source)),
        }
    }

    /// the source files, in insertion order
    pub fn iter(&self) -> impl Iterator<Item = &(u32, Rc<SourceFile>)> {
        self.entries.iter()
    }
}

/// sources of a parse: shared by the copies of the options
pub type SourcesMap = Rc<RefCell<Sources>>;

/// `removeDuplicateDeclarations?: boolean | string | string[]`
#[derive(Clone, Debug, PartialEq)]
pub enum RemoveDuplicateDeclarations {
    /// remove or keep every duplicate declaration
    Bool(bool),
    /// the properties whose duplicate declarations are kept
    Names(Vec<String>),
}

/// `sourcemap?: boolean | "inline"`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceMapOption {
    /// no source map
    Off,
    /// a source map object
    On,
    /// the source map is embedded in the css
    Inline,
}

/// `module?: boolean | ModuleCaseTransformEnum | ModuleScopeEnumOptions | ModuleSyncOptions`
#[derive(Clone, Debug, PartialEq)]
pub enum ModuleOption {
    /// enable or disable the css modules
    Bool(bool),
    /// the flags of `ModuleCaseTransformEnum` and `ModuleScopeEnumOptions`
    Flags(u32),
    /// the options of the css modules
    Options(ModuleOptions),
}

/// `scoped?: boolean | ModuleScopeEnumOptions`
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModuleScoped {
    /// use the local scope or the global scope
    Bool(bool),
    /// the flags of `ModuleScopeEnumOptions`
    Flags(u32),
}

/// `ModuleSyncOptions` / `ModuleAsyncOptions`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleOptions {
    /// use the local scope or the global scope
    pub scoped: Option<ModuleScoped>,
    /// path of the module, used to generate the scoped names. the default is the path of the css
    pub file_path: Option<String>,
    /// length of the hash of the scoped names. the default is 5
    pub hash_length: Option<u32>,
    /// pattern of the scoped names: `[name]`, `[hash]`, `[local]`, `[path]`, `[folder]`, `[ext]`
    pub pattern: Option<String>,
    /// case transformation of the names, see `ModuleCaseTransformEnum`
    pub naming: Option<u32>,
    /// host callback id of `generateScopedName`
    pub generate_scoped_name: Option<u32>,
}

/// `convertColor?: boolean | ColorType`
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConvertColor {
    /// `true`: convert the colors to hex, `false`: keep the colors
    Bool(bool),
    /// convert the colors to a color type, see `ColorType`
    Type(u8),
}

/// an input merged into the stylesheet (`MergedInput`)
#[derive(Clone, Debug)]
pub struct MergedInput {
    /// the css
    pub input: crate::parser::input::CssInput,
    /// the file of the css, resolved against the current directory
    pub src: String,
}

/// parser, validation and minification options
#[derive(Clone, Default)]
pub struct ParserOptions {
    // MinifyOptions
    /// enable the minification
    pub minify: Option<bool>,
    /// deprecated: `Features::MINIFY_AST`, see `resolve_features()`
    pub minify_ast: Option<bool>,
    /// parse the color tokens
    pub parse_color: Option<bool>,
    /// deprecated: the inverse of `Features::EXPAND_NESTING_RULES`, see `resolve_features()`
    pub nesting_rules: Option<bool>,
    /// the boolean values are deprecated: `Features::REMOVE_DUPLICATE_DECLARATIONS`, see `resolve_features()`. the
    /// names are the properties whose duplicate declarations are kept
    pub remove_duplicate_declarations: Option<RemoveDuplicateDeclarations>,
    /// the properties whose duplicate declarations are kept when `Features::REMOVE_DUPLICATE_DECLARATIONS` is enabled
    pub preserve_declarations: Option<Vec<String>>,
    /// deprecated: `Features::COMPUTE_SHORTHAND`, see `resolve_features()`
    pub compute_shorthand: Option<bool>,
    /// deprecated: `Features::COMPUTE_TRANSFORM`, see `resolve_features()`
    pub compute_transform: Option<bool>,
    /// deprecated: `Features::COMPUTE_CALC_EXPRESSION`, see `resolve_features()`
    pub compute_calc_expression: Option<bool>,
    /// deprecated: `Features::INLINE_CSS_VARIABLES`, see `resolve_features()`
    pub inline_css_variables: Option<bool>,
    /// deprecated: `Features::MIXINS`, see `resolve_features()`
    pub evaluate_mixins: Option<bool>,
    /// deprecated: `Features::KEEP_MIXINS`, see `resolve_features()`
    pub keep_mixins: Option<bool>,
    /// deprecated: `Features::REMOVE_EMPTY_RULES`, see `resolve_features()`
    pub remove_empty: Option<bool>,
    /// deprecated: `Features::REMOVE_PREFIXES`, see `resolve_features()`
    pub remove_prefix: Option<bool>,
    /// deprecated: `Features::OPTIMIZE_SELECTORS`, see `resolve_features()`
    pub optimize_selectors: Option<bool>,
    /// `mergeRules?: boolean | MergeRulesEnum`: a `MergeRulesEnum` value (`true` is `All`, `false` is `None`). `None`
    /// (unset): `All` when the ast is minified, no merge otherwise
    pub merge_rules: Option<u32>,
    /// the inexpensive minifications only: sets the default value of the fast mode settings (see `with_defaults()`)
    pub fast_mode: Option<bool>,
    /// number of passes of the minifier
    pub pass: Option<u32>,
    // ParserSourceMapOptions
    /// generate a source map
    pub sourcemap: Option<SourceMapOption>,
    /// input source map of the css: its json, or a `data:` url
    pub input_source_map: Option<String>,
    // ValidationOptions
    /// the css is the content of a rule
    pub nested_rule: Option<bool>,
    /// validate the declarations against their syntax
    pub validation: Option<bool>,
    /// keep the unknown nodes
    pub lenient: Option<bool>,
    /// the restrictions of the typescript `parseSync()` / `transformSync()`, set by the javascript bindings only: the
    /// `@import` rules are not resolved, the visitor results are not awaited, a css variable import or a `composes`
    /// from a file is an error, the scoped names are generated by `generateSyncScopedName()`. the rust api has no
    /// restriction: `do_parse()` and `do_parse_sync()` provide every feature
    pub sync_api_compat: bool,
    /// the syntax being matched is optional
    pub is_optional: Option<bool>,
    /// the syntax being matched may be repeated
    pub is_repeatable: Option<bool>,
    /// the syntax being matched is a comma separated list
    pub is_list: Option<bool>,
    /// the syntax being matched has a number of occurrences
    pub occurrence: Option<bool>,
    /// the syntax being matched matches at least once
    pub at_least_once: Option<bool>,
    // ParseSourceOptions
    /// the source files, by id
    pub sources_map: Option<SourcesMap>,
    /// the source file being parsed
    pub source: Option<Rc<SourceFile>>,
    /// the inputs that follow the first input: they are parsed in order and merged into the stylesheet (`inputs`).
    /// set by the javascript bindings and the rust api, not by `from_host()`
    pub inputs: Option<Vec<MergedInput>>,
    /// the files being imported, from the stylesheet to the file being parsed: they detect the circular imports
    /// (`importChain`)
    pub import_chain: Option<Vec<String>>,
    /// the last node of the stylesheet before the input being parsed: the inputs of an array are parsed into the same
    /// stylesheet, an `@import` is checked against the beginning of its input (`inputStart`)
    pub input_start: Option<u32>,
    // ParserSyncOptions
    /// file name of the css, used by the source maps and to resolve the urls
    pub src: Option<String>,
    /// deprecated: `Features::REMOVE_CHARSET`, see `resolve_features()`
    pub remove_charset: Option<bool>,
    /// current working directory
    pub cwd: Option<String>,
    /// deprecated: `Features::EXPAND_NESTING_RULES`, see `resolve_features()`
    pub expand_nesting_rules: Option<bool>,
    /// deprecated: `Features::EXPAND_IF_SYNTAX`, see `resolve_features()`
    pub expand_if_syntax: Option<bool>,
    /// resolve the urls
    pub resolve_urls: Option<bool>,
    /// set the parent of the nodes
    pub set_parent: Option<bool>,
    /// options of the css modules
    pub module: Option<ModuleOption>,
    // ParserOptions
    /// replace the `@import` rules with the content of the files
    pub resolve_import: Option<bool>,
    /// visitor maps (`visitor`), with the functions replaced by host callback ids
    pub visitor: Option<Rc<crate::host::HostDef>>,
    /// host callback id of `load`
    pub load: Option<u32>,
    /// host callback id of the loader of the input source map file: the url of the file, the json of the map or null
    pub load_source_map: Option<u32>,
    /// host callback id of the reader of a stream input: it returns the next chunk (bytes or text), `null` at the end
    /// of the stream. the bindings set it when the input is a `ReadableStream`
    pub stream: Option<u32>,
    /// the size of the css of the stream, in bytes, when it is known (a file, a response with a content length): the
    /// code units and the arena are allocated once. 0: not known
    pub stream_size: Option<usize>,
    // RenderOptions
    /// minify the values
    pub minify_values: Option<bool>,
    /// pretty print the css
    pub beautify: Option<bool>,
    /// keep the license comments: `/*! ... */`
    pub preserve_license: Option<bool>,
    /// indentation string
    pub indent: Option<String>,
    /// new line string
    pub new_line: Option<String>,
    /// remove the comments
    pub remove_comments: Option<bool>,
    /// convert the colors
    pub convert_color: Option<ConvertColor>,
    /// render the node along with its parents
    pub with_parents: Option<bool>,
    /// output file, used to resolve the urls
    pub output: Option<String>,
    /// `features?: Features`: the flags of the features, `Features::DEFAULT` when it is not set. the deprecated
    /// boolean options set or clear their flag, see `resolve_features()`
    pub features: Option<u32>,
    /// `hdrColorType?: ColorType`: the color type the hdr colors are converted to (`Features::LOWER_HDR_COLORS`)
    pub hdr_color_type: Option<u8>,
    /// the color space the hdr colors are converted to: the converted copy of a declaration is being rendered, see
    /// `Features::LOWER_HDR_COLORS` (`hdrFallback`)
    pub hdr_fallback: Option<u8>,
}

impl ParserOptions {
    #[inline]
    /// true if an option is set to `true`
    pub fn is(&self, value: Option<bool>) -> bool {
        value == Some(true)
    }

    /// `options.validation` is truthy
    pub fn validation(&self) -> bool {
        self.validation == Some(true)
    }

    /// `(options.features ?? Features.DEFAULT) & flag`
    #[inline]
    pub fn has_feature(&self, flag: u32) -> bool {
        self.features.unwrap_or(crate::ast::types::Features::DEFAULT) & flag != 0
    }
}

use crate::host::HostDef;

/// truthiness of a javascript value (`!!value`)
fn truthy(def: &HostDef) -> bool {
    match def {
        HostDef::Null => false,
        HostDef::Bool(b) => *b,
        HostDef::Number(n) => *n != 0.0 && !n.is_nan(),
        HostDef::Str(s) => !s.is_empty(),
        _ => true,
    }
}

impl ParserOptions {
    /// the options of a javascript options object. the keys are the typescript option names; `undefined` and `null`
    /// values are absent options. the functions are host callbacks
    pub fn from_host(def: &HostDef) -> ParserOptions {
        let mut o = ParserOptions::default();
        for (key, value) in def.entries() {
            if matches!(value, HostDef::Null) {
                continue;
            }
            let b = || Some(truthy(&value));
            let s = || match &value {
                HostDef::Str(s) => Some(s.to_string()),
                HostDef::Number(n) => Some(crate::utils::number::js_number_to_string(*n)),
                _ => None,
            };
            let n = || match &value {
                HostDef::Number(n) => Some(*n),
                _ => None,
            };
            match &*key {
                "minify" => o.minify = b(),
                "minifyAST" => o.minify_ast = b(),
                "parseColor" => o.parse_color = b(),
                "nestingRules" => o.nesting_rules = b(),
                "preserveDeclarations" => {
                    o.preserve_declarations = match &value {
                        HostDef::Str(s) => Some(vec![s.to_string()]),
                        HostDef::Array(items) => Some(
                            items.iter().filter_map(|i| if let HostDef::Str(s) = i { Some(s.to_string()) } else { None }).collect(),
                        ),
                        _ => None,
                    }
                }
                "removeDuplicateDeclarations" => {
                    o.remove_duplicate_declarations = Some(match &value {
                        HostDef::Str(s) => RemoveDuplicateDeclarations::Names(vec![s.to_string()]),
                        HostDef::Array(items) => RemoveDuplicateDeclarations::Names(
                            items.iter().filter_map(|i| if let HostDef::Str(s) = i { Some(s.to_string()) } else { None }).collect(),
                        ),
                        other => RemoveDuplicateDeclarations::Bool(truthy(other)),
                    })
                }
                "computeShorthand" => o.compute_shorthand = b(),
                "computeTransform" => o.compute_transform = b(),
                "computeCalcExpression" => o.compute_calc_expression = b(),
                "inlineCssVariables" => o.inline_css_variables = b(),
                "evaluateMixins" => o.evaluate_mixins = b(),
                "keepMixins" => o.keep_mixins = b(),
                "removeEmpty" => o.remove_empty = b(),
                "removePrefix" => o.remove_prefix = b(),
                "optimizeSelectors" => o.optimize_selectors = b(),
                "mergeRules" => {
                    // `boolean | MergeRulesEnum`: `true` is `All`, `false` is `None`
                    o.merge_rules = Some(match n() {
                        Some(n) => n as u32,
                        None if truthy(&value) => MergeRulesEnum::All,
                        None => MergeRulesEnum::None,
                    })
                }
                "fastMode" => o.fast_mode = b(),
                "pass" => o.pass = n().map(|n| n as u32),
                "sourcemap" => {
                    o.sourcemap = Some(match &value {
                        HostDef::Str(s) if &**s == "inline" => SourceMapOption::Inline,
                        other if truthy(other) => SourceMapOption::On,
                        _ => SourceMapOption::Off,
                    })
                }
                "inputSourceMap" => {
                    o.input_source_map = match &value {
                        HostDef::Str(s) => Some(s.to_string()),
                        other => Some(crate::plain::Plain::from_host_def(other).to_json()),
                    }
                }
                "nestedRule" => o.nested_rule = b(),
                "validation" => o.validation = b(),
                "lenient" => o.lenient = b(),
                "isOptional" => o.is_optional = b(),
                "isRepeatable" => o.is_repeatable = b(),
                "isList" => o.is_list = b(),
                "occurrence" => o.occurrence = b(),
                "atLeastOnce" => o.at_least_once = b(),
                "src" => o.src = s(),
                "removeCharset" => o.remove_charset = b(),
                "cwd" => o.cwd = s(),
                "expandNestingRules" => o.expand_nesting_rules = b(),
                "expandIfSyntax" => o.expand_if_syntax = b(),
                "resolveUrls" => o.resolve_urls = b(),
                "setParent" => o.set_parent = b(),
                "module" => {
                    o.module = Some(match &value {
                        HostDef::Number(n) => ModuleOption::Flags(*n as u32),
                        HostDef::Object(_) => {
                            let mut m = ModuleOptions::default();
                            for (k, v) in value.entries() {
                                match (&*k, &v) {
                                    ("scoped", HostDef::Number(n)) => m.scoped = Some(ModuleScoped::Flags(*n as u32)),
                                    ("scoped", HostDef::Null) => {}
                                    ("scoped", other) => m.scoped = Some(ModuleScoped::Bool(truthy(other))),
                                    ("filePath", HostDef::Str(s)) => m.file_path = Some(s.to_string()),
                                    ("hashLength", HostDef::Number(n)) => m.hash_length = Some(*n as u32),
                                    ("pattern", HostDef::Str(s)) => m.pattern = Some(s.to_string()),
                                    ("naming", HostDef::Number(n)) => m.naming = Some(*n as u32),
                                    ("generateScopedName", HostDef::Fn { id, .. }) => m.generate_scoped_name = Some(*id),
                                    _ => {}
                                }
                            }
                            ModuleOption::Options(m)
                        }
                        other => ModuleOption::Bool(truthy(other)),
                    })
                }
                "resolveImport" => o.resolve_import = b(),
                "visitor" => o.visitor = Some(Rc::new(value.clone())),
                "loadSourceMap" => {
                    if let HostDef::Fn { id, .. } = &value {
                        o.load_source_map = Some(*id)
                    }
                }
                "load" => {
                    if let HostDef::Fn { id, .. } = &value {
                        o.load = Some(*id)
                    }
                }
                "stream" => {
                    if let HostDef::Fn { id, .. } = &value {
                        o.stream = Some(*id)
                    }
                }
                "streamSize" => o.stream_size = n().filter(|n| *n > 0.0).map(|n| n as usize),
                "minifyValues" => o.minify_values = b(),
                "beautify" => o.beautify = b(),
                "preserveLicense" => o.preserve_license = b(),
                "indent" => o.indent = s(),
                "newLine" => o.new_line = s(),
                "removeComments" => o.remove_comments = b(),
                "convertColor" => {
                    o.convert_color = Some(match &value {
                        HostDef::Number(n) => ConvertColor::Type(*n as u8),
                        HostDef::Str(name) => ConvertColor::Type(
                            crate::syntax::color::utils::color_type::color_type_of(name).unwrap_or(crate::ast::types::ColorType::HEX),
                        ),
                        other => ConvertColor::Bool(truthy(other)),
                    })
                }
                "withParents" => o.with_parents = b(),
                "features" => o.features = n().map(|n| n as u32),
                "hdrColorType" => o.hdr_color_type = n().map(|n| n as u8),
                "output" => o.output = s(),
                _ => {}
            }
        }
        o
    }
}
