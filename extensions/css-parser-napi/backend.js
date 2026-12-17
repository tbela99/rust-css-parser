// N-API backend of the runtime (see runtime.js): the native addon css_parser.node

import { columnTypes } from "./columns.js";

/**
 * the backend of this package
 */
export const backendName = "napi";

/**
 * the N-API backend: the exchange buffer and the columns are external array buffers over the rust memory
 */
export async function createBackend() {
    const { createRequire } = await import("node:module");
    const { existsSync } = await import("node:fs");
    const addon = new URL("./css_parser.node", import.meta.url);
    let native;

    try {
        // the prebuilt addon of the platform is downloaded by the install script of the package (install.js). JSR
        // and the npm versions that block install scripts do not run it: it is downloaded on first use
        if (!existsSync(addon) && !process.env.CSS_PARSER_NAPI_SKIP_DOWNLOAD) {
            const { installAddon } = await import("../install.js");
            await installAddon({ lazy: true });
        }

        native = createRequire(import.meta.url)("./css_parser.node");
    } catch (error) {
        throw new Error(
            "@tbela99/rust-css-parser-napi: the N-API addon (css_parser.node) could not be loaded: " +
                error.message +
                ". It is downloaded from the GitHub release of the version: run `node install.js` in the package directory, " +
                "build it from the sources (`node install.js --build`), or set CSS_PARSER_NAPI_BINARY_PATH to an addon. Or use @tbela99/rust-css-parser-wasm",
            { cause: error },
        );
    }
    let buffer = new Uint8Array(native.buffer(0));

    const refresh = (capacity) => {
        buffer = new Uint8Array(native.buffer(capacity));
        return buffer;
    };

    return {
        exchange(capacity) {
            return capacity <= buffer.byteLength ? buffer : refresh(capacity);
        },
        invoke(length) {
            const result = native.call(length);

            if (result < 0) {
                refresh(0);
                return -result - 1;
            }

            return result;
        },
        direct(method, arena, a, b) {
            const result = native.direct(method, arena, a, b);

            if (typeof result === "string" || result >= 0) {
                return result;
            }

            if (result % 2 !== 0) {
                // the exchange buffer moved
                refresh(0);
            }

            return Math.ceil(result / 2);
        },
        setHost(host, direct) {
            native.setHost((length, changed) => {
                if (changed) {
                    refresh(0);
                }

                return host(length);
            }, direct);
        },
        column(handle, index) {
            return new columnTypes[index](native.column(handle, index));
        },
        generation(handle) {
            return new Uint32Array(native.generation(handle));
        },
        output(id) {
            return native.output(id);
        },
    };
}
