//! Port of `src/parser/feature-options.ts`: the options of the syntax lowering, see `Features`. the deprecated options
//! set the flags.

use crate::ast::types::Features;
use crate::options::ParserOptions;
use crate::types::{ErrorAction, ErrorDescription};

/// the deprecated boolean options of the features, replaced by the flags of `features`
type DeprecatedOption = fn(&mut ParserOptions) -> &mut Option<bool>;

/// the deprecated syntax lowering options and the flag that replaces them, see [`resolve_features`]
const DEPRECATED_OPTIONS: [(&str, DeprecatedOption, u32, &str); 9] = [
    ("expandNestingRules", |o| &mut o.expand_nesting_rules, Features::EXPAND_NESTING_RULES, "EXPAND_NESTING_RULES"),
    ("expandIfSyntax", |o| &mut o.expand_if_syntax, Features::IF_SYNTAX, "IF_SYNTAX"),
    ("evaluateMixins", |o| &mut o.evaluate_mixins, Features::MIXINS, "MIXINS"),
    ("removePrefix", |o| &mut o.remove_prefix, Features::REMOVE_PREFIXES, "REMOVE_PREFIXES"),
    ("computeCalcExpression", |o| &mut o.compute_calc_expression, Features::COMPUTE_CALC_EXPRESSION, "COMPUTE_CALC_EXPRESSION"),
    ("computeShorthand", |o| &mut o.compute_shorthand, Features::COMPUTE_SHORTHAND, "COMPUTE_SHORTHAND"),
    ("computeTransform", |o| &mut o.compute_transform, Features::COMPUTE_TRANSFORM, "COMPUTE_TRANSFORM"),
    ("inlineCssVariables", |o| &mut o.inline_css_variables, Features::INLINE_CSS_VARIABLES, "INLINE_CSS_VARIABLES"),
    ("optimizeSelectors", |o| &mut o.optimize_selectors, Features::OPTIMIZE_SELECTORS, "OPTIMIZE_SELECTORS"),
];

/// the flags of `features`, `Features::DEFAULT` when it is not set: a deprecated option (`expandNestingRules`,
/// `expandIfSyntax`, `evaluateMixins`, `removePrefix`, `computeCalcExpression`, `computeShorthand`, `computeTransform`,
/// `inlineCssVariables`, `optimizeSelectors`) that is set, `true` or `false`, sets or clears its flag and a warning with the fix is returned.
/// the deprecated options are then removed: the library reads the flags, the options of a nested parse (an imported
/// stylesheet) are not reported again. returns the deprecation warnings
pub fn resolve_features(options: &mut ParserOptions) -> Vec<ErrorDescription> {
    let mut warnings = Vec::new();
    let mut flags = options.features.unwrap_or(Features::DEFAULT);
    for (option, field, flag, name) in DEPRECATED_OPTIONS {
        let Some(value) = field(options).take() else {
            continue;
        };
        flags = if value { flags | flag } else { flags & !flag };
        warnings.push(ErrorDescription::new(
            ErrorAction::Ignore,
            if value {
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
