import { runtimeOf } from "../core.js";
import "../ast/arena.js";

let parseDeclarationsWarned = false;

export function parseDeclarations(arena, declaration) {
    // `parseDeclarations(declaration)` and the deprecated `parseDeclarations(declaration, arena)`: the declaration first
    if (typeof arena === "string") {
        if (arguments.length > 1 && !parseDeclarationsWarned) {
            parseDeclarationsWarned = true;
            console.warn(
                "parseDeclarations(declaration, arena) is deprecated: use parseDeclarations(arena, declaration), or parseDeclarations(declaration) for a new arena",
            );
        }

        [arena, declaration] = [declaration, arena];
    }

    return runtimeOf(arena).call("parseDeclarations", arena, declaration);
}

export function parseString(arena, src, options = { parseColor: true }, errors) {
    return runtimeOf(arena).call("parseString", arena, src, options);
}
