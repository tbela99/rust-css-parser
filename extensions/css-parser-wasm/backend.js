// WASM backend of the runtime (see runtime.js): the WebAssembly module css_parser.wasm, in node and in the browsers

import { columnTypes } from "./columns.js";

/**
 * the backend of this package
 */
export const backendName = "wasm";

/**
 * the memory held by the arenas, in bytes, from which the arenas that are no longer used are released, see `reclaim()`
 */
const RECLAIM_SIZE = 2 ** 30;

/**
 * the memory from which an error is reported as a lack of memory: the linear memory is limited to 4 GB
 */
const FULL_SIZE = 3.5 * 2 ** 30;

/**
 * the WASM backend: the exchange buffer and the columns are views of the linear memory
 */
export async function createBackend() {
    const url = new URL("./css_parser.wasm", import.meta.url);
    let bytes;

    // the module is read from the disk when the package is a local file (node, bun, deno with npm packages), fetched
    // otherwise: the browsers, and deno with the jsr package, whose modules are urls of jsr.io
    if (url.protocol === "file:") {
        const { readFile } = await import("node:fs/promises");
        bytes = await readFile(url);
    } else {
        bytes = await fetch(url).then((response) => {
            if (!response.ok) {
                throw new Error(`could not load ${url}: ${response.status}`);
            }

            return response.arrayBuffer();
        });
    }

    let host = null;
    let hostDirect = null;
    const { instance } = await WebAssembly.instantiate(bytes, {
        env: {
            css_now: () => performance.now(),
            css_host: (length) => host(length),
            css_host_direct: (callback, arena, a, b) => hostDirect(callback, arena, a, b),
        },
    });
    const exports = instance.exports;
    const memory = exports.memory;
    // the pointers and the lengths are i32 values: the addresses above 2 GB of the linear memory (up to 4 GB) are
    // negative numbers, they are read as unsigned
    const u32 = (value) => value >>> 0;

    exports.css_init();

    /**
     * the error of a trap. the module is stopped in the middle of a call: the message tells why
     * @param error
     */
    function trap(error) {
        if (!(error instanceof WebAssembly.RuntimeError)) {
            return error;
        }

        if (memory.buffer.byteLength >= FULL_SIZE) {
            return new Error(
                "the WebAssembly memory is full: release the arenas that are no longer used with arena.dispose(), the garbage collector does not release them in a synchronous loop",
                { cause: error },
            );
        }

        const length = u32(exports.css_panic_len());
        const message = new TextDecoder().decode(new Uint8Array(memory.buffer, u32(exports.css_panic_ptr()), length));

        return new Error(`internal error: ${message || error.message}`, { cause: error });
    }

    // the memory from which the next reclaim() runs
    let reclaimSize = RECLAIM_SIZE;

    // the view of the exchange buffer, created again when the buffer moves or when the memory grows
    let buffer = new Uint8Array(0);

    return {
        exchange(capacity) {
            const ptr = u32(exports.css_buffer(capacity));

            if (buffer.buffer !== memory.buffer || buffer.byteOffset !== ptr || buffer.length < capacity) {
                buffer = new Uint8Array(memory.buffer, ptr, Math.max(capacity, 1 << 16));
            }

            return buffer;
        },
        invoke(length) {
            try {
                return exports.css_call(length);
            } catch (error) {
                throw trap(error);
            }
        },
        direct(method, arena, a, b) {
            try {
                return exports.css_direct(method, arena, a, b);
            } catch (error) {
                throw trap(error);
            }
        },
        /**
         * release the arenas that are no longer used when the arenas hold too much memory: the garbage collector does not
         * know the size of the linear memory, and its callbacks only run between the tasks of the event loop. a loop of
         * `await transform()` fills the memory otherwise
         * @returns a promise, undefined when there is nothing to do
         */
        reclaim() {
            if (exports.css_arena_memory() < reclaimSize) {
                return;
            }

            return (async () => {
                for (let i = 0; i < 4 && exports.css_arena_memory() >= RECLAIM_SIZE; i++) {
                    // the garbage collector is scheduled according to the size of the buffers: this one is never used
                    new ArrayBuffer(2 ** 28);
                    await new Promise((resolve) => setTimeout(resolve, 0));
                }

                // the arenas still in use are not checked again before the memory grows
                reclaimSize = Math.max(RECLAIM_SIZE, exports.css_arena_memory() * 1.25);
            })();
        },
        setHost(fn, direct) {
            host = fn;
            hostDirect = direct;
        },
        column(handle, index) {
            const Type = columnTypes[index];
            const length = u32(exports.css_column_len(handle, index));

            if (length === 0) {
                return new Type(0);
            }

            return new Type(memory.buffer, u32(exports.css_column_ptr(handle, index)), length);
        },
        generation(handle) {
            return new Uint32Array(memory.buffer, u32(exports.css_generation_ptr(handle)), 1);
        },
        output(id) {
            // the linear memory cannot be given away: one copy
            const length = u32(exports.css_output_take(id));
            const buffer = new ArrayBuffer(length);

            new Uint8Array(buffer).set(new Uint8Array(memory.buffer, u32(exports.css_output_ptr()), length));
            exports.css_output_free();
            return buffer;
        },
    };
}
