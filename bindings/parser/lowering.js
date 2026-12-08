// the syntax lowering (src/parser/lowering.ts), see Features

import { runtimeOf } from "../core.js";
import "../ast/arena.js";

/**
 * insert a converted copy before each declaration that contains an hdr color, see Features.HDR_COLORS
 */
export function lowerHdrColors(arena, root, to) {
    runtimeOf(arena).call("lowerHdrColors", arena, root, to);
}
