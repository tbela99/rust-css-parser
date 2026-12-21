//! Rust port of `@tbela99/css-parser`. The module tree mirrors `src/*` of the typescript project.
#![doc(html_logo_url = "https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/logo-mark.svg", html_favicon_url = "https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/favicon.svg")]
#![allow(clippy::too_many_arguments, clippy::new_without_default, non_upper_case_globals, non_snake_case)]

/// version of the package (`version` of package.json, set by build.rs)
pub const VERSION: &str = env!("CSS_PARSER_VERSION");

/// the arena of the nodes, the minifier and the walkers
pub mod ast;
/// path and url resolution
pub mod fs;
pub mod host;
pub mod options;
/// the tokenizer and the parser
pub mod parser;
pub mod plain;
/// the renderer and the source maps
pub mod printer;
/// the css syntax: the names, the units, the constants and the colors
pub mod syntax;
pub mod types;
/// validation of the values, the selectors and the preludes
pub mod validation;
/// shared helpers: the hasher, the clock, the pools
pub mod utils;
pub mod bindings;
