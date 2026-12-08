
// ---- declarations of the bindings: appended by scripts/gen-types.js (merged with the declarations above) ------------

interface Arena {
    /**
     * Release the memory of the arena now instead of when the arena is garbage collected: the next arenas reuse it.
     * The arena, its nodes and its column views can no longer be used: a call throws `the arena was disposed`.
     * Disposing an arena twice does nothing. See [Disposing an arena](../files/arena.md#disposing-an-arena)
     *
     * ```ts
     * const result = await transform(css);
     *
     * // ... read result.code, walk result.arena
     * result.arena.dispose();
     * ```
     */
    dispose(): void;
    /**
     * same as {@link Arena.dispose}: `using arena = new AstArena()` disposes the arena at the end of the block
     */
    [Symbol.dispose](): void;
}

export declare interface ParseResult {
    /**
     * dispose {@link ParseResult.arena}: `using result = parseSync(css)` disposes the arena at the end of the block,
     * see {@link Arena.dispose}
     */
    [Symbol.dispose](): void;
}

interface TransformResult {
    /**
     * dispose {@link TransformResult.arena}: `using result = transformSync(css)` disposes the arena at the end of the
     * block, see {@link Arena.dispose}
     *
     * ```ts
     * {
     *     using result = transformSync(css);
     *
     *     console.log(result.code);
     * } // result.arena is disposed here
     * ```
     */
    [Symbol.dispose](): void;
}
