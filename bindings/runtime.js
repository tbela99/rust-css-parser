// Runtime shared by the N-API and the WASM backends: the value encoding (see src/bindings/value.rs), the calls to
// rust, the javascript callbacks called by rust and the async calls driven by javascript.
//
// A backend provides:
// - exchange(capacity): Uint8Array view of the exchange buffer, at least `capacity` bytes
// - invoke(length): run the call encoded in the exchange buffer, return the result length
// - column(handle, index, Type): typed array view of an arena column
// - generation(handle): Uint32Array view of the generation counter of an arena
// - direct(method, arena, a, b): run a method whose arguments are numbers, nothing is encoded (see
//   src/bindings/direct.rs). returns a number >= 0: a small result, a string, or -length: the result is in the exchange
//   buffer
// - reclaim(): optional, release the arenas that are no longer used before a call when they hold too much memory
// - setHost(fn, direct): the functions rust calls to run a callback: (length) => responseLength, and
//   (callback, arena, a, b) => result for the callbacks that receive node ids

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * the longest string read and written without the text encoder and decoder when it is ascii: their fixed cost is higher
 * than the copy of a few bytes (the keys of the results and of the options, the statistics)
 */
const SHORT_STRING = 32;

/**
 * the short ascii strings read, by hash of their bytes (one per hash): the keys of the results and the names are read
 * again by every call, they are not created again. the cache is cleared when it is full
 */
const shortStrings = new Map();

/**
 * a short string of utf-8 bytes, see {@link SHORT_STRING}: an ascii string is taken from the cache of the short strings
 * or created from its bytes
 * @param bytes
 * @param start
 * @param length
 */
function shortString(bytes, start, length) {
    const end = start + length;
    let hash = length;

    for (let i = start; i < end; i++) {
        const code = bytes[i];

        if (code >= 0x80) {
            return decoder.decode(bytes.subarray(start, end));
        }

        hash = (Math.imul(hash, 31) + code) | 0;
    }

    const cached = shortStrings.get(hash);

    if (cached !== undefined && cached.length === length) {
        let i = 0;

        while (i < length && cached.charCodeAt(i) === bytes[start + i]) {
            i++;
        }

        if (i === length) {
            return cached;
        }
    }

    const s = String.fromCharCode.apply(null, bytes.subarray(start, end));

    if (shortStrings.size >= 4096) {
        shortStrings.clear();
    }

    shortStrings.set(hash, s);
    return s;
}

/**
 * read an unsigned 32 bits integer of a value, see {@link Runtime.decode}
 * @param state
 */
function readU32(state) {
    const v = state.view.getUint32(state.pos, true);

    state.pos += 4;
    return v;
}

/**
 * read a string of a value, see {@link Runtime.decode}
 * @param bytes
 * @param state
 */
function readString(bytes, state) {
    const length = readU32(state);
    const start = state.pos;

    state.pos += length;
    return length <= SHORT_STRING ? shortString(bytes, start, length) : decoder.decode(bytes.subarray(start, start + length));
}

const ARENAID = Symbol.for("@tbela99/css-parser/ARENAID");
const ARENA = Symbol.for("@tbela99/css-parser/ARENA");

const TAG = {
    undefined: 0,
    null: 1,
    false: 2,
    true: 3,
    number: 4,
    string: 5,
    bytes: 6,
    array: 7,
    object: 8,
    function: 9,
    arena: 10,
    node: 11,
    promise: 12,
    error: 13,
    output: 14,
    plainNode: 15,
    integer: 16,
    location: 17,
};

/**
 * the values of the results of the direct calls lower than 4, see src/bindings/direct.rs
 */
const scalars = [undefined, null, false, true];

/**
 * constructor of the plain nodes (toPlainObject()): the engine reserves the space of the properties added later in the
 * objects created by a constructor. the prototype is `Object.prototype`: they are plain objects
 */
function PlainNode(typ) {
    this.typ = typ;
}

PlainNode.prototype = Object.prototype;

/**
 * the integers returned as a number by the direct callbacks
 */
const MAX_INTEGER = 2 ** 52;

/**
 * growable output buffer of the encoder
 */
class Output {
    bytes = new Uint8Array(1 << 12);
    view = new DataView(this.bytes.buffer);
    length = 0;

    reserve(size) {
        if (this.length + size > this.bytes.length) {
            let capacity = this.bytes.length * 2;

            while (capacity < this.length + size) {
                capacity *= 2;
            }

            const bytes = new Uint8Array(capacity);

            bytes.set(this.bytes.subarray(0, this.length));
            this.bytes = bytes;
            this.view = new DataView(bytes.buffer);
        }
    }

    u8(v) {
        this.reserve(1);
        this.bytes[this.length++] = v;
    }

    u32(v) {
        this.reserve(4);
        this.view.setUint32(this.length, v, true);
        this.length += 4;
    }

    f64(v) {
        this.reserve(8);
        this.view.setFloat64(this.length, v, true);
        this.length += 8;
    }

    string(s) {
        const length = s.length;
        // at most 3 bytes per utf-16 code unit
        this.reserve(4 + length * 3);

        // a short ascii string (the keys of the options, the names) is written directly: encodeInto() has a fixed cost
        // higher than the copy of a few bytes
        if (length <= SHORT_STRING) {
            const bytes = this.bytes;
            const offset = this.length + 4;
            let i = 0;

            for (; i < length; i++) {
                const code = s.charCodeAt(i);

                if (code >= 0x80) {
                    break;
                }

                bytes[offset + i] = code;
            }

            if (i === length) {
                this.view.setUint32(this.length, length, true);
                this.length = offset + length;
                return;
            }
        }

        const { written } = encoder.encodeInto(s, this.bytes.subarray(this.length + 4));
        this.view.setUint32(this.length, written, true);
        this.length += 4 + written;
    }

    raw(bytes) {
        this.u32(bytes.byteLength);
        this.reserve(bytes.byteLength);
        this.bytes.set(bytes, this.length);
        this.length += bytes.byteLength;
    }
}

/**
 * the content of a stream: the resolved values of the callbacks (load()) are read before they are sent to rust
 */
export async function readAll(value) {
    if (typeof ReadableStream === "undefined" || !(value instanceof ReadableStream)) {
        return value;
    }

    const chunks = [];
    let length = 0;
    let text = false;

    for await (const chunk of value) {
        if (typeof chunk === "string") {
            text = true;
        }

        chunks.push(chunk);
        length += chunk.length;
    }

    if (text) {
        return chunks.map((chunk) => (typeof chunk === "string" ? chunk : decoder.decode(chunk))).join("");
    }

    const result = new Uint8Array(length);
    let offset = 0;

    for (const chunk of chunks) {
        result.set(chunk, offset);
        offset += chunk.length;
    }

    return result;
}

export class Runtime {
    /**
     * the arena wrappers by handle: an arena returned twice is the same object
     */
    arenas = new Map();
    /**
     * the callbacks passed to rust, by id
     */
    callbacks = new Map();
    callbackIds = new WeakMap();
    nextCallback = 1;
    /**
     * the promises returned by the callbacks, by id
     */
    promises = new Map();
    nextPromise = 1;
    output = new Output();
    depth = 0;
    touched = null;
    /**
     * the codes of the methods of the direct calls, by name
     */
    methods = new Map();
    /**
     * the keys of the plain nodes, by index
     */
    plainKeys = null;
    /**
     * the view of the exchange buffer used by read()
     */
    view = new DataView(new ArrayBuffer(0));

    /**
     * @param backend
     * @param classes the classes created from the values: { wrapArena(handle), AstArenaNode, isArena(value), handleOf(arena) }
     */
    constructor(backend, classes) {
        this.backend = backend;
        this.classes = classes;
        backend.setHost(
            (length) => this.host(length),
            (callback, arena, a, b) => this.hostDirect(callback, arena, a, b),
        );
    }

    touch(arena) {
        if (this.touched != null && this.classes.isExported(arena) && !this.touched.includes(arena)) {
            this.touched.push(arena);
        }
    }

    /**
     * the id of a callback
     */
    callbackId(callback) {
        let id = this.callbackIds.get(callback);

        if (id === undefined) {
            id = this.nextCallback++;
            this.callbackIds.set(callback, id);
            this.callbacks.set(id, callback);
        }

        return id;
    }

    encode(value, out) {
        switch (typeof value) {
            case "undefined":
                out.u8(TAG.undefined);
                return;
            case "boolean":
                out.u8(value ? TAG.true : TAG.false);
                return;
            case "number":
                out.u8(TAG.number);
                out.f64(value);
                return;
            case "bigint":
                out.u8(TAG.number);
                out.f64(Number(value));
                return;
            case "string":
                out.u8(TAG.string);
                out.string(value);
                return;
            case "function": {
                out.u8(TAG.function);
                out.u32(this.callbackId(value));
                out.string(value.name ?? "");
                return;
            }
            case "symbol":
                out.u8(TAG.undefined);
                return;
        }

        if (value === null) {
            out.u8(TAG.null);
            return;
        }

        if (value instanceof Uint8Array) {
            out.u8(TAG.bytes);
            out.raw(value);
            return;
        }

        if (value instanceof ArrayBuffer) {
            out.u8(TAG.bytes);
            out.raw(new Uint8Array(value));
            return;
        }

        if (ArrayBuffer.isView(value)) {
            out.u8(TAG.bytes);
            out.raw(new Uint8Array(value.buffer, value.byteOffset, value.byteLength));
            return;
        }

        if (Array.isArray(value)) {
            out.u8(TAG.array);
            out.u32(value.length);

            for (const item of value) {
                this.encode(item, out);
            }

            return;
        }

        if (this.classes.isArena(value)) {
            this.touch(value);
            out.u8(TAG.arena);
            out.u32(this.classes.handleOf(value, this));
            return;
        }

        if (value instanceof this.classes.AstArenaNode) {
            this.touch(value[ARENA]);
            out.u8(TAG.node);
            out.u32(this.classes.handleOf(value[ARENA], this));
            out.u32(value[ARENAID]);
            return;
        }

        if (typeof value.then === "function") {
            const id = this.nextPromise++;

            this.promises.set(id, value);
            // a promise that rust does not wait for: the error is logged. the promises awaited by run() are removed from the map before they are settled
            value.then(undefined, (error) => {
                if (this.promises.delete(id)) {
                    console.error({ error });
                }
            });
            out.u8(TAG.promise);
            out.u32(id);
            return;
        }

        if (value instanceof Map || value instanceof Set || value instanceof WeakMap) {
            out.u8(TAG.undefined);
            return;
        }

        // a class instance that knows its encoding (SourceMap, ...)
        if (typeof value.toJSON === "function" && Object.getPrototypeOf(value) !== Object.prototype) {
            this.encode(value.toJSON(), out);
            return;
        }

        const keys = Object.keys(value);

        out.u8(TAG.object);
        out.u32(keys.length);

        for (const key of keys) {
            out.string(key);
            this.encode(value[key], out);
        }
    }

    decode(bytes, state) {
        const tag = bytes[state.pos++];

        switch (tag) {
            case TAG.undefined:
                return undefined;
            case TAG.null:
                return null;
            case TAG.false:
                return false;
            case TAG.true:
                return true;
            case TAG.number: {
                const v = state.view.getFloat64(state.pos, true);
                state.pos += 8;
                return v;
            }
            case TAG.string:
                return readString(bytes, state);
            case TAG.bytes: {
                const length = readU32(state);
                // a copy: the exchange buffer is reused by the next call
                const result = bytes.slice(state.pos, state.pos + length);
                state.pos += length;
                return result;
            }
            case TAG.array: {
                const n = readU32(state);
                const result = new Array(n);

                for (let i = 0; i < n; i++) {
                    result[i] = this.decode(bytes, state);
                }

                return result;
            }
            case TAG.object: {
                const n = readU32(state);
                const result = {};

                for (let i = 0; i < n; i++) {
                    const key = readString(bytes, state);
                    result[key] = this.decode(bytes, state);
                }

                return result;
            }
            case TAG.function: {
                const id = readU32(state);
                readString(bytes, state);
                return this.callbacks.get(id);
            }
            case TAG.arena:
                return this.classes.wrapArena(readU32(state), this);
            case TAG.node: {
                const arena = this.classes.wrapArena(readU32(state), this);
                return new this.classes.AstArenaNode(arena, readU32(state));
            }
            case TAG.promise:
                return this.promises.get(readU32(state));
            case TAG.output: {
                const id = readU32(state);
                const length = readU32(state);
                return new Uint8Array(this.backend.output(id), 0, length);
            }
            case TAG.plainNode: {
                // the most frequent value of toPlainObject(): its keys are indexes
                const result = new PlainNode(bytes[state.pos]);
                const keys = this.plainKeys;
                let n = bytes[state.pos + 1];

                state.pos += 2;

                while (n-- > 0) {
                    const key = keys[bytes[state.pos++]];

                    result[key] = this.decode(bytes, state);
                }

                return result;
            }
            case TAG.integer:
                return readU32(state);
            case TAG.location:
                return { sta: readU32(state), end: readU32(state), srcId: readU32(state) };
            case TAG.error: {
                const error = new Error(readString(bytes, state));

                error.fromRust = true;
                return error;
            }
        }

        throw new Error(`invalid value tag ${tag}`);
    }

    /**
     * write a value in the exchange buffer. returns the length
     */
    write(value) {
        const out = this.output;

        out.length = 0;
        this.encode(value, out);

        const target = this.backend.exchange(out.length);

        target.set(out.bytes.subarray(0, out.length));
        return out.length;
    }

    read(length) {
        const bytes = this.backend.exchange(length);
        let view = this.view;

        if (view.buffer !== bytes.buffer || view.byteOffset !== bytes.byteOffset || view.byteLength !== bytes.byteLength) {
            view = this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        }

        return this.decode(bytes, { pos: 0, view });
    }

    /**
     * call a rust function
     */
    call(method, ...args) {
        // the arenas whose columns are javascript buffers (transferred arenas) and that are arguments of the outermost
        // call are synchronized with rust around it
        const outer = this.depth === 0;
        const touched = outer ? (this.touched = []) : null;
        const out = this.output;

        out.length = 0;

        try {
            this.encode([method, ...args], out);
        } finally {
            this.touched = null;
        }

        let request = out.bytes.subarray(0, out.length);

        if (touched !== null && touched.length > 0) {
            // the synchronization calls reuse the output buffer
            request = request.slice();
            this.depth++;

            try {
                this.classes.beforeCall(touched);
            } finally {
                this.depth--;
            }
        }

        this.backend.exchange(request.length).set(request);
        this.depth++;

        let result;

        try {
            result = this.read(this.backend.invoke(request.length));
        } finally {
            this.depth--;

            if (touched !== null && touched.length > 0) {
                this.classes.afterCall(touched);
            }
        }

        if (result instanceof Error && result.fromRust) {
            delete result.fromRust;
            throw result;
        }

        return result;
    }

    /**
     * the code of a method of the direct calls
     */
    method(name) {
        let code = this.methods.get(name);

        if (code === undefined) {
            this.plainKeys ??= this.call("plainKeys");
            code = this.call("directMethod", name);
            this.methods.set(name, code);
        }

        return code;
    }

    /**
     * call a rust function with the handle of an arena and at most two numbers (NaN: no argument): nothing is encoded
     */
    direct(name, arena, a, b) {
        const method = this.method(name);
        let result;

        this.depth++;

        try {
            result = this.backend.direct(method, arena, a, b);
        } finally {
            this.depth--;
        }

        if (typeof result === "string") {
            return result;
        }

        if (result >= 4) {
            return result - 4;
        }

        if (result >= 0) {
            return scalars[result];
        }

        const value = this.read(-result);

        if (value instanceof Error && value.fromRust) {
            delete value.fromRust;
            throw value;
        }

        return value;
    }

    /**
     * run a callback that receives an arena (0: none) and node ids for rust. returns a number, see direct()
     */
    hostDirect(id, handle, a, b) {
        let result;

        try {
            const callback = this.callbacks.get(id);

            if (handle === 0) {
                result = callback(a);
            } else {
                const arena = this.classes.wrapArena(handle, this);

                result = b === 0 ? callback(arena, a) : callback(arena, a, b);
            }
        } catch (error) {
            return -this.writeError(error);
        }

        if (result === undefined) {
            return 0;
        }

        if (typeof result === "number" && result >= 0 && result < MAX_INTEGER && Number.isInteger(result)) {
            return result + 4;
        }

        if (result === null) {
            return 1;
        }

        if (typeof result === "boolean") {
            return result ? 3 : 2;
        }

        return -this.write(result);
    }

    /**
     * run a callback for rust: the request is `[callback, arena, ...args]`
     */
    host(length) {
        let result;

        try {
            const [id, arena, ...args] = this.read(length);
            const callback = this.callbacks.get(id);

            result = arena === undefined ? callback(...args) : callback(arena, ...args);
        } catch (error) {
            return this.writeError(error);
        }

        return this.write(result);
    }

    writeError(error) {
        const out = this.output;

        out.length = 0;
        out.u8(TAG.error);
        out.string(error?.message ?? String(error));

        const target = this.backend.exchange(out.length);

        target.set(out.bytes.subarray(0, out.length));
        return out.length;
    }

    /**
     * drive an async rust call (parse(), transform()) until it completes
     */
    async run(task) {
        for (;;) {
            const state = this.call("poll", task);

            if (state.done) {
                return state.value;
            }

            await Promise.all(
                state.pending.map(async (id) => {
                    const promise = this.promises.get(id);

                    this.promises.delete(id);

                    try {
                        this.call("settle", id, true, await readAll(await promise));
                    } catch (error) {
                        this.call("settle", id, false, error?.message ?? String(error));
                    }
                }),
            );
        }
    }
}

/**
 * the size of the css of the streams, in bytes, when it is known (a file, a response with a content length)
 */
const streamSizes = new WeakMap();

/**
 * record the size of the css of a stream, in bytes: rust allocates the code units and the arena once, like for an
 * ArrayBuffer, instead of growing them as the stream is read. 0: the size is not known
 */
export function setStreamSize(stream, size) {
    if (size > 0) {
        streamSizes.set(stream, size);
    }

    return stream;
}

/**
 * the size of the css of a stream, in bytes, see setStreamSize(). 0: the size is not known
 */
export function getStreamSize(stream) {
    return stream == null ? 0 : (streamSizes.get(stream) ?? 0);
}

/**
 * the size of the body of a response: its content length, 0 when it is not known or when the body is compressed
 */
export function responseSize(response) {
    if (response.headers.get("content-encoding") != null) {
        return 0;
    }

    const length = Number(response.headers.get("content-length"));

    return Number.isFinite(length) && length > 0 ? length : 0;
}
