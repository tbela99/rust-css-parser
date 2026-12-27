// Entry points shared by node.js and web.js (port of src/node.ts / src/web.ts and src/utils/sync.ts): the options
// are completed like the typescript entry points, the work is done by rust.

import { readAll, rt as defaultRuntime, runtimeOf } from "./core.js";
import { getStreamSize } from "./runtime.js";
import "./ast/arena.js";
import { ModuleScopeEnumOptions } from "./ast/types.js";
import { ResponseType } from "./enums-extra.js";
import { resolve } from "./fs/resolve.js";
import { formatStats, RenderResult, TransformResult } from "./printer/result.js";
import { renderResult } from "./printer/render.js";
import { resolveFeatures } from "./parser/feature-options.js";
import { rethrowParseError } from "./parser/parse.js";

export { readAll };

/**
 * the inputs accepted as css: a string or utf-8 bytes
 */
export function isCssInput(value) {
    return typeof value === "string" || value instanceof ArrayBuffer || ArrayBuffer.isView(value);
}

/**
 * true if an input source map is the path or the url of a `.map` file
 * @param map
 */
function isSourceMapFile(map) {
    return typeof map === "string" && map.endsWith(".map") && !map.startsWith("data:");
}

/**
 * the options of `transform()` with the file of the input source map:
 *
 * - `inputSourceMap: "style.css.map"`: the file is loaded, its path is relative to the working directory
 * - `sourceMappingURL=style.css.map`: the option `loadSourceMap` is the loader of the file, it returns the json of the
 *   map, or null
 *
 * an error is logged, the css is rendered without the file
 * @param options
 */
async function withSourceMap(options) {
    const isFile = isSourceMapFile(options.inputSourceMap);

    if (!options.sourcemap || (options.inputSourceMap != null && !isFile)) {
        return options;
    }

    const loadSourceMap = async (url) => {
        try {
            const map = await options.load(url, ".", ResponseType.JSON);

            // a custom loader may return the text of the file
            return typeof map === "string" ? map : JSON.stringify(map);
        } catch (error) {
            console.error({ error });
            return null;
        }
    };

    return isFile
        ? { ...options, inputSourceMap: (await loadSourceMap(resolve(options.inputSourceMap, options.cwd).absolute)) ?? undefined }
        : { ...options, loadSourceMap };
}

/**
 * the options of a synchronous function: the file of the input source map is ignored
 * @param options
 */
function withoutSourceMapFile(options) {
    return isSourceMapFile(options.inputSourceMap) ? { ...options, inputSourceMap: undefined } : options;
}

export function validateSyncArguments(options, prefix = "options.") {
    for (const [key, value] of Object.entries(options)) {
        if (
            value instanceof Promise ||
            (typeof value === "function" && Object.getPrototypeOf(value).constructor.name === "AsyncFunction")
        ) {
            throw new Error(`[${prefix + key}]: Async functions are not supported in sync mode. Use parse() or transform() instead.`);
        } else if (
            value != null &&
            typeof value === "object" &&
            (Array.isArray(value) || Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null)
        ) {
            validateSyncArguments(value, prefix + key + ".");
        }
    }
}

function isIcss(options) {
    return (
        (typeof options.module === "number" && options.module & ModuleScopeEnumOptions.ICSS) ||
        (typeof options.module === "object" && options.module != null && typeof options.module.scoped === "number" && options.module.scoped & ModuleScopeEnumOptions.ICSS)
    );
}

/**
 * a parse result: the durations of the statistics are formatted, see {@link formatStats}
 */
/**
 * `using result = parseSync(css)`: the arena is released at the end of the block, see Arena.dispose()
 */
function disposeResult() {
    this.arena?.dispose();
}

function parseResult(result) {
    formatStats(result.stats);

    if (typeof Symbol.dispose === "symbol") {
        // not enumerable: the result keeps its keys
        Object.defineProperty(result, Symbol.dispose, { value: disposeResult, configurable: true, writable: true });
    }

    return result;
}

function transformResult(result) {
    return new TransformResult(result.parse, renderResult(result.render), formatStats(result.stats));
}

function transformDefaults(options) {
    options = { ...options };
    // the fast mode sets the default value of minify (see fastModeOptions)
    if (!options.fastMode) {
        options.minify ??= true;
    }
    return options;
}

/**
 * the arguments `(input, options)` or `({ input, ...options })`
 */
function splitArguments(args, stream) {
    if (isCssInput(args[0]) || (stream && typeof ReadableStream !== "undefined" && args[0] instanceof ReadableStream)) {
        return [args[0], args[1], null];
    }

    const { file, input, ...options } = args[0] ?? {};
    return [input, options, file];
}

/**
 * the arguments of an async parse: a stream is read by rust while the css is parsed, chunk by chunk. the `stream`
 * option is the reader of the chunks: it returns the next chunk (bytes or text), `null` at the end of the stream
 * @param input the css: a string, an ArrayBuffer, a view of an ArrayBuffer or a stream
 * @param options
 */
function streamArguments(input, options) {
    if (typeof ReadableStream === "undefined" || !(input instanceof ReadableStream)) {
        return [input, options];
    }

    const reader = input.getReader();

    return [
        null,
        {
            ...options,
            // the size of the css when it is known: rust allocates the code units and the arena once
            streamSize: getStreamSize(input),
            stream: async function stream() {
                const { done, value } = await reader.read();

                // the signal is checked after the stream chunks are read: the parsing is stopped, the promise is
                // rejected with the reason of the signal
                if (options.signal?.aborted) {
                    reader.releaseLock();
                    throw options.signal.reason;
                }

                if (done) {
                    reader.releaseLock();
                    return null;
                }

                return value;
            },
        },
    ];
}

/**
 * the first input of an array, and the inputs merged into its stylesheet: `[{stream, src}]`
 * @param input
 * @param src the file of the inputs
 */
function splitInputs(input, src) {
    if (!Array.isArray(input)) {
        return [input, undefined];
    }

    return [input[0] ?? "", input.slice(1).map((stream) => ({ stream, src: src ?? "" }))];
}

/**
 * the inputs merged into the stylesheet are read by rust as a whole: a stream is read first
 * @param inputs
 */
async function readInputs(inputs) {
    return inputs == null
        ? inputs
        : Promise.all(
              inputs.map(async ({ stream, src }) => ({
                  stream: typeof ReadableStream !== "undefined" && stream instanceof ReadableStream ? await new Response(stream).arrayBuffer() : stream,
                  src,
              })),
          );
}

/**
 * @param host `{ load, cwd(), runtime }`: the default loader, the current directory of the platform and the runtime of
 * the backend (the default runtime when it is not set)
 */
export function createApi(host) {
    const { load } = host;
    const rt = host.runtime ?? defaultRuntime;

    function render(arena, data, options = {}, mapping) {
        return renderResult(runtimeOf(arena).call("render", arena, data, { ...options, cwd: options.cwd ?? host.cwd() }, mapping ?? null, false));
    }

    function parseSync(...args) {
        if (args[0] instanceof Promise || args[0]?.input != null) {
            // a promise is not a css input
            validateSyncArguments({ input: args[0].input ?? args[0] });
        }

        const [input, options] = splitArguments(args, false);

        options?.signal?.throwIfAborted();

        if (options != null) {
            validateSyncArguments(options);
        }

        // the inputs of an array are merged into the stylesheet of the first input
        const [stream, inputs] = splitInputs(input, options?.src);
        const opts = { ...options, inputs, cwd: options?.cwd ?? host.cwd() };

        // the input source map is read by render()
        return registerAppender(parseResult(rt.call("parseSync", stream, opts)), opts);
    }

    function transformSync(...args) {
        if (args[0] instanceof Promise || args[0]?.input != null) {
            // a promise is not a css input
            validateSyncArguments({ input: args[0].input ?? args[0] });
        }

        const [input, opts] = splitArguments(args, false);

        opts?.signal?.throwIfAborted();

        if (opts != null) {
            validateSyncArguments(opts);
        }

        const options = transformDefaults(opts);
        // the inputs of an array are merged into the stylesheet of the first input
        const [stream, inputs] = splitInputs(input, options.src);

        options.inputs = inputs;
        options.cwd ??= host.cwd();

        const result = transformResult(rt.call("transformSync", stream, withoutSourceMapFile(options)));

        registerAppender(result, options);
        return result;
    }

    function loadFile(file, options) {
        return Promise.resolve(
            options.load != null
                ? options.load(file, "", options.asStream ?? false)
                : load(file, "", options.asStream ? ResponseType.ReadableStream : ResponseType.ArrayBuffer),
        );
    }

    /**
     * the files of an array are loaded concurrently: the first file and the files merged into its stylesheet
     * @param file
     * @param options
     */
    async function loadFiles(file, options) {
        const files = Array.isArray(file) ? file : [file];
        const streams = await Promise.all(files.map((file) => loadFile(file, options)));

        return [streams[0] ?? "", files[0], streams.slice(1).map((stream, index) => ({ stream, src: files[index + 1] }))];
    }

    async function parse(...args) {
        const [input, options = {}, file] = splitArguments(args, true);

        options.signal?.throwIfAborted();

        if (file != null) {
            const [stream, src, inputs] = await loadFiles(file, options);

            return parse(stream, { src, ...options, inputs });
        }

        // the inputs of an array are merged into the stylesheet of the first input
        const [stream, inputs] = Array.isArray(input) ? splitInputs(input, options.src) : [input, options.inputs];
        const opts = { ...options, inputs: await readInputs(inputs), load: options.load ?? load, cwd: options.cwd ?? host.cwd() };

        return registerAppender(await parseInput(stream, opts), opts);
    }

    /**
     * parse a css input, see {@link parse}
     * @param stream
     * @param options
     */
    async function parseInput(stream, options) {
        // the arenas that are no longer used are released when the memory is limited (WebAssembly)
        await rt.backend.reclaim?.();

        // the input source map is read by render()
        const result = await rt.run(rt.call("parse", ...streamArguments(stream, options))).catch(rethrowParseError);

        // the signal is checked before the result is returned
        options.signal?.throwIfAborted();

        return parseResult(result);
    }

    /**
     * register the parser of `arena.appendText()` and `arena.appendFile()`: the css is parsed with the options of
     * the stylesheet, and its nodes are appended to the stylesheet. the arena keeps a copy of the options
     * @param result the stylesheet
     * @param options the options of the stylesheet
     */
    function registerAppender(result, options) {
        const stored = { ...options, inputs: undefined };
        // the deprecated options are resolved once: their warnings are not reported again
        resolveFeatures(stored);

        const append = (stream, src) =>
            parseInput(stream, {
                ...stored,
                load: stored.load ?? load,
                src: src ?? stored.src,
                arena: result.arena,
                // the nodes are appended to the stylesheet, its imports that are not resolved are dropped
                appendTo: result.ast,
            });

        result.arena.appender = {
            text: (input) => append(input, undefined),
            file: (file) => loadFile(file, stored).then((stream) => append(stream, file)),
        };

        return result;
    }

    async function transform(...args) {
        const [input, opts = {}, file] = splitArguments(args, true);

        opts.signal?.throwIfAborted();

        if (file != null) {
            const [stream, src, inputs] = await loadFiles(file, opts);

            return transform(stream, { src, ...opts, inputs });
        }

        const options = transformDefaults(opts);
        // the inputs of an array are merged into the stylesheet of the first input
        const [stream, inputs] = Array.isArray(input) ? splitInputs(input, options.src) : [input, options.inputs];

        options.inputs = await readInputs(inputs);
        options.load ??= load;
        options.cwd ??= host.cwd();

        // the arenas that are no longer used are released when the memory is limited (WebAssembly)
        await rt.backend.reclaim?.();

        const result = await rt.run(rt.call("transform", ...streamArguments(stream, await withSourceMap(options)))).catch(rethrowParseError);

        // the signal is checked before the result is returned
        options.signal?.throwIfAborted();

        const transformed = transformResult(result);

        registerAppender(transformed, options);
        return transformed;
    }

    /**
     * bundle css files: the files are merged into one stylesheet and the imports are resolved
     * (`options.resolveImport ?? true`), see transform()
     * @param input a file, an array of files, or the options of transform() (`{file}` or `{input}`). a string or an array
     * is a list of files, never css: css text is passed with `{input}`
     * @param options
     */
    async function bundle(input, options = {}) {
        const args = typeof input === "string" || Array.isArray(input) ? { file: input, ...options } : { ...input, ...options };

        return transform({ ...args, resolveImport: args.resolveImport ?? true });
    }

    return { render, parse, parseSync, transform, transformSync, bundle };
}

export { isIcss, RenderResult, TransformResult };
