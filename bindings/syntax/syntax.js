import { runtimeOf } from "../core.js";
import "../ast/arena.js";

/**
 * call a color predicate, the errors it reports are appended to `errors`
 */
function colorPredicate(name, arena, token, errors) {
    const result = runtimeOf(arena).call(name, arena, token, Array.isArray(errors));

    if (Array.isArray(errors)) {
        errors.push(...result.errors);
    }

    return result.result;
}

export function isColor(arena, token, errors) {
    return colorPredicate("isColor", arena, token, errors);
}

export function isValidColor(arena, token, errors) {
    return colorPredicate("isValidColor", arena, token, errors);
}
