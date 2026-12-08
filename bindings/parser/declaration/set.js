// PropertySet of src/parser/declaration/set.ts: the longhands of a shorthand whose values are a set (`margin`). the
// declarations are merged by rust when the set is iterated.

import { runtimeOf } from "../../core.js";
import "../../ast/arena.js";

export class PropertySet {
    #arena;
    #config;
    #declarations = [];
    #closed = false;

    /**
     * the declarations are minified, see remapUnits()
     */
    minify = false;

    constructor(arena, config) {
        this.#arena = arena;
        this.#config = config;
    }

    add(declaration) {
        this.#declarations.push(declaration);
        return this;
    }

    /**
     * close the shorthand: it is not constructed from the longhands
     */
    close() {
        this.#closed = true;
        return this;
    }

    isClosed() {
        return this.#closed;
    }

    [Symbol.iterator]() {
        return runtimeOf(this.#arena)
            .call("propertySet", this.#arena, this.#config.shorthand, this.#declarations, this.#closed, this.minify)
            [Symbol.iterator]();
    }
}
