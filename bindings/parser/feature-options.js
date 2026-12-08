// the options of the syntax lowering (src/parser/feature-options.ts), see Features: the deprecated options set the
// flags. the flags are resolved by rust

import { rt } from "../core.js";
import { Features } from "../ast/types.js";

/**
 * the flags of `options.features`, Features.DEFAULT when it is not set: a deprecated option that is set sets or clears
 * its flag and a warning with the fix is returned. the deprecated options are then removed
 */
export function resolveFeatures(options) {
    const { features, removed, warnings } = rt.call("resolveFeatures", options);

    for (const option of removed) {
        delete options[option];
    }

    options.features = features;

    return warnings;
}

/**
 * the options of the rendering of an ast parsed with `options` (`transform()`): the deprecated options are removed,
 * they are reported by the parser. the nested rules are not expanded again, the parser expanded them
 */
export function renderFeatures(options) {
    const renderOptions = { ...options };

    resolveFeatures(renderOptions);
    renderOptions.features &= ~Features.EXPAND_NESTING_RULES;

    return renderOptions;
}
