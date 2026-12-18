import { runtimeOf } from "../core.js";
import "../ast/arena.js";

/**
 * a file imports a file that is being imported: `a.css` imports `b.css` that imports `a.css`. the parse is rejected
 */
export class CircularImportError extends Error {
    /**
     * the error code: `ERR_CIRCULAR_IMPORT`
     */
    code = "ERR_CIRCULAR_IMPORT";

    /**
     * @param files the files being imported, from the stylesheet to the file imported again
     */
    constructor(files) {
        super(`circular @import: ${files.join(" -> ")}`);

        this.name = "CircularImportError";
        this.files = files;
    }
}

/**
 * the message of the circular import error of the parser
 */
const CIRCULAR_IMPORT = "circular @import: ";

/**
 * the circular import error of the parser is rethrown as a {@link CircularImportError}
 * @param error
 */
export function rethrowParseError(error) {
    const index = typeof error?.message === "string" ? error.message.indexOf(CIRCULAR_IMPORT) : -1;

    if (index >= 0 && !(error instanceof CircularImportError)) {
        throw new CircularImportError(error.message.slice(index + CIRCULAR_IMPORT.length).split(" -> "));
    }

    throw error;
}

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
