import { runtimeOf } from "../core.js";
import "./arena.js";

export function minify(arena, ast, options = {}, recursive = false, errors, nestingContent) {
    const result = runtimeOf(arena).call("minify", arena, ast, options, recursive, errors, nestingContent);

    if (Array.isArray(errors)) {
        errors.push(...result.errors);
    }

    return result.ast;
}
