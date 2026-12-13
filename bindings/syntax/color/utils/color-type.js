// the color types (src/syntax/color/utils/color-type.ts)

import { rt, runtimeOf } from "../../../core.js";
import "../../../ast/arena.js";

/**
 * the color type of a css name, null if the name is not the name of a color type
 */
export function colorTypeOf(name) {
    return rt.call("colorTypeOf", name);
}

/**
 * true if a token is an hdr color, or a color-mix() that mixes an hdr color
 */
export function isHdrColor(arena, token) {
    return runtimeOf(arena).call("isHdrColor", arena, token);
}

/**
 * replace the color space `xyz-d65` of a `color()` or a `color-mix()` with its alias `xyz`
 */
export function aliasColorSpace(arena, token) {
    runtimeOf(arena).call("aliasColorSpace", arena, token);
}
