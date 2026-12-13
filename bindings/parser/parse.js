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

// `parseString(arena, src, options?, errors?)` and `parseString(src, options?, errors?)`: the tokens are allocated in a
// new arena. returns `{arena, tokens}`, the parse errors are added to `errors`
export function parseString(...args) {
    const offset = typeof args[0] === "string" ? 0 : 1;
    const arena = offset === 0 ? null : args[0];
    const [src, options, errors] = args.slice(offset);
    const result = runtimeOf(arena).call("parseString", arena, src, options ?? null);

    if (errors != null) {
        errors.push(...result.errors);
    }

    return { arena: result.arena, tokens: result.tokens };
}
