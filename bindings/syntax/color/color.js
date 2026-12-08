import { runtimeOf } from "../../core.js";
import "../../ast/arena.js";

export function convertColor(arena, token, to) {
    return runtimeOf(arena).call("convertColor", arena, token, to);
}

/**
 * the channels of a color in its color space: `{ type, values, alpha }`, null if they are not known
 */
export function colorValues(arena, token) {
    return runtimeOf(arena).call("colorValues", arena, token);
}

/**
 * the color of the channels of a color space
 */
export function valuesToken(arena, to, values, alpha, hdr = false) {
    return runtimeOf(arena).call("valuesToken", arena, to, values, alpha, hdr);
}
