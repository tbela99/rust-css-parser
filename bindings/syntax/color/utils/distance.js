import { runtimeOf } from "../../../core.js";
import "../../../ast/arena.js";

export function okLabDistance(arena, color1, color2) {
    return runtimeOf(arena).call("okLabDistance", arena, color1, color2);
}

export function isOkLabClose(arena, color1, color2, threshold) {
    return runtimeOf(arena).call("isOkLabClose", arena, color1, color2, threshold);
}

export function hdr1ColorDistance(arena, color1, color2) {
    return runtimeOf(arena).call("hdr1ColorDistance", arena, color1, color2);
}

export function isHDR1ColorClose(arena, color1, color2, threshold) {
    return runtimeOf(arena).call("isHDR1ColorClose", arena, color1, color2, threshold);
}
