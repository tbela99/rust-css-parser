// Port of src/printer/result.ts: the code is decoded from the utf-8 output when it is read.

const decoder = new TextDecoder();

/**
 * the durations of the statistics are sent by rust as numbers of milliseconds: they are formatted like the typescript
 * library (`${ms.toFixed(2)}ms`), in place. the statistics of the imported files too
 * @param stats
 */
export function formatStats(stats) {
    if (stats != null) {
        for (const key of ["parse", "minify", "module", "total", "render"]) {
            if (typeof stats[key] === "number") {
                stats[key] = `${stats[key].toFixed(2)}ms`;
            }
        }

        if (Array.isArray(stats.imports)) {
            for (const imported of stats.imports) {
                formatStats(imported);
            }
        }

        // the stats of the inputs merged into the stylesheet
        if (Array.isArray(stats.inputs)) {
            for (const input of stats.inputs) {
                formatStats(input);
            }
        }
    }

    return stats;
}

export class RenderResult {
    write;
    errors;
    stats;
    map;
    #code = null;
    #codeLength;

    constructor(write, errors, stats, map, codeLength = -1) {
        this.write = write;
        this.errors = errors;
        this.stats = stats;
        this.map = map;
        this.#codeLength = codeLength;
    }

    static codeLength(result) {
        return result.#codeLength >= 0 ? result.#codeLength : result.code.length;
    }

    get code() {
        if (this.#code === null) {
            this.#code = decoder.decode(this.write);
        }

        return this.#code;
    }

    toJSON() {
        const { write, ...json } = this;
        json.code = this.code;
        return json;
    }
}

export class TransformResult extends RenderResult {
    ast;
    arena;

    constructor(parseResult, renderResult, stats) {
        super(renderResult.write, parseResult.errors.concat(renderResult.errors), stats, renderResult.map, RenderResult.codeLength(renderResult));
        this.ast = parseResult.ast;
        this.arena = parseResult.arena;

        if (parseResult.mapping !== undefined) {
            this.mapping = parseResult.mapping;
        }

        if (parseResult.cssModuleVariables !== undefined) {
            this.cssModuleVariables = parseResult.cssModuleVariables;
        }

        if (parseResult.importMapping !== undefined) {
            this.importMapping = parseResult.importMapping;
        }

        if (parseResult.revMapping !== undefined) {
            this.revMapping = parseResult.revMapping;
        }
    }
}

RenderResult.shape = new RenderResult(new Uint8Array(0), [], { total: "0ms" });

if (typeof Symbol.dispose === "symbol") {
    // `using result = transformSync(css)`: the arena is released at the end of the block, see Arena.dispose()
    TransformResult.prototype[Symbol.dispose] = function () {
        this.arena?.dispose();
    };
}
