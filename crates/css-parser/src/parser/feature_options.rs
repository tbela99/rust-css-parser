//! Port of `src/parser/feature-options.ts`: the options of the syntax lowering, see `Features`. the deprecated options
//! set the flags.

use crate::ast::types::Features;
use crate::options::{ParserOptions, RemoveDuplicateDeclarations};
use crate::types::{ErrorAction, ErrorDescription};

/// the deprecated boolean options of the features, replaced by the flags of `features`: the value of the option, taken
/// from the options
type DeprecatedOption = fn(&mut ParserOptions) -> Option<bool>;

/// the names of the deprecated options, in the order of [`DEPRECATED_OPTIONS`]
pub const DEPRECATED_OPTION_NAMES: [&str; 15] = [
    "expandNestingRules",
    "expandIfSyntax",
    "evaluateMixins",
    "removePrefix",
    "computeCalcExpression",
    "computeShorthand",
    "computeTransform",
    "inlineCssVariables",
    "optimizeSelectors",
    "nestingRules",
    "minifyAST",
    "removeEmpty",
    "removeCharset",
    "removeDuplicateDeclarations",
    "keepMixins",
];

/// the deprecated syntax lowering options, the flag that replaces them and whether the option is the inverse of the flag
/// (`nestingRules: false` sets `Features::EXPAND_NESTING_RULES`), see [`resolve_features`]
const DEPRECATED_OPTIONS: [(&str, DeprecatedOption, u32, &str, bool); 15] = [
    ("expandNestingRules", |o| o.expand_nesting_rules.take(), Features::EXPAND_NESTING_RULES, "EXPAND_NESTING_RULES", false),
    ("expandIfSyntax", |o| o.expand_if_syntax.take(), Features::EXPAND_IF_SYNTAX, "EXPAND_IF_SYNTAX", false),
    ("evaluateMixins", |o| o.evaluate_mixins.take(), Features::MIXINS, "MIXINS", false),
    ("removePrefix", |o| o.remove_prefix.take(), Features::REMOVE_PREFIXES, "REMOVE_PREFIXES", false),
    ("computeCalcExpression", |o| o.compute_calc_expression.take(), Features::COMPUTE_CALC_EXPRESSION, "COMPUTE_CALC_EXPRESSION", false),
    ("computeShorthand", |o| o.compute_shorthand.take(), Features::COMPUTE_SHORTHAND, "COMPUTE_SHORTHAND", false),
    ("computeTransform", |o| o.compute_transform.take(), Features::COMPUTE_TRANSFORM, "COMPUTE_TRANSFORM", false),
    ("inlineCssVariables", |o| o.inline_css_variables.take(), Features::INLINE_CSS_VARIABLES, "INLINE_CSS_VARIABLES", false),
    ("optimizeSelectors", |o| o.optimize_selectors.take(), Features::OPTIMIZE_SELECTORS, "OPTIMIZE_SELECTORS", false),
    ("nestingRules", |o| o.nesting_rules.take(), Features::EXPAND_NESTING_RULES, "EXPAND_NESTING_RULES", true),
    ("minifyAST", |o| o.minify_ast.take(), Features::MINIFY_AST, "MINIFY_AST", false),
    ("removeEmpty", |o| o.remove_empty.take(), Features::REMOVE_EMPTY_RULES, "REMOVE_EMPTY_RULES", false),
    ("removeCharset", |o| o.remove_charset.take(), Features::REMOVE_CHARSET, "REMOVE_CHARSET", false),
    // only the boolean values are deprecated: a string or an array lists the properties whose duplicates are kept
    (
        "removeDuplicateDeclarations",
        |o| match o.remove_duplicate_declarations {
            Some(RemoveDuplicateDeclarations::Bool(value)) => {
                o.remove_duplicate_declarations = None;
                Some(value)
            }
            _ => None,
        },
        Features::REMOVE_DUPLICATE_DECLARATIONS,
        "REMOVE_DUPLICATE_DECLARATIONS",
        false,
    ),
    ("keepMixins", |o| o.keep_mixins.take(), Features::KEEP_MIXINS, "KEEP_MIXINS", false),
];

/// the flags of `features`, `Features::DEFAULT` when it is not set: a deprecated option (see
/// [`DEPRECATED_OPTION_NAMES`]) that is set, `true` or `false`, sets or clears its flag (`nestingRules` is the inverse:
/// `false` sets `Features::EXPAND_NESTING_RULES`, `true` clears it) and a warning with the fix is returned. a string or
/// an array of `removeDuplicateDeclarations` is not deprecated, it is kept. the deprecated options are then removed: the
/// library reads the flags, the options of a nested parse (an imported stylesheet) are not reported again. returns the
/// deprecation warnings
pub fn resolve_features(options: &mut ParserOptions) -> Vec<ErrorDescription> {
    let mut warnings = Vec::new();
    let mut flags = options.features.unwrap_or(Features::DEFAULT);
    for (option, field, flag, name, inverse) in DEPRECATED_OPTIONS {
        let Some(value) = field(options) else {
            continue;
        };
        let set = value != inverse;
        flags = if set { flags | flag } else { flags & !flag };
        warnings.push(ErrorDescription::new(
            ErrorAction::Ignore,
            if set {
                format!("deprecated option '{option}': add the flag to 'features' instead: 'features: Features.DEFAULT | Features.{name}'")
            } else {
                format!("deprecated option '{option}': remove the flag from 'features' instead: 'features: Features.DEFAULT & ~Features.{name}'")
            },
        ));
    }
    options.features = Some(flags);
    warnings
}

/// the options of the rendering of an ast parsed with `options` (`transform()`): the deprecated options are removed,
/// they are reported by the parser. the nested rules are not expanded again, the parser expanded them
pub fn render_features(options: &ParserOptions) -> ParserOptions {
    let mut render_options = options.clone();
    resolve_features(&mut render_options);
    render_options.features = Some(render_options.features.unwrap_or(Features::DEFAULT) & !Features::EXPAND_NESTING_RULES);
    render_options
}
