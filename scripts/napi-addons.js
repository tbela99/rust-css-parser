// the prebuilt N-API addons, attached to the GitHub release of the version and downloaded by the install script of
// the N-API packages (extensions/css-parser-napi/install.js)
// usage:
// - node scripts/napi-addons.js sums <dir>: checks that <dir> has every addon (css_parser.<key>.node, see
//   build-bindings.sh napi-addon), writes <dir>/SHA256SUMS
// - node scripts/napi-addons.js manifest <SHA256SUMS>: writes dist/addons.json, the checksums of its addons, to each
//   N-API package (the install script verifies the downloaded addon)

import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * the addons of each N-API package: <platform>-<arch>[-<libc>], process.platform and process.arch
 */
export const packages = {
    "css-parser-napi": [
        "linux-x64-gnu",
        "linux-arm64-gnu",
        "linux-x64-musl",
        "linux-arm64-musl",
        "darwin-x64",
        "darwin-arm64",
        "win32-x64",
        "win32-arm64",
    ],
};

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const file = (key) => `css_parser.${key}.node`;
const all = Object.values(packages).flat();

const [command, path] = process.argv.slice(2);

if (command === "sums" && path != null) {
    const lines = all.map((key) => {
        let bytes;

        try {
            bytes = readFileSync(join(path, file(key)));
        } catch (error) {
            console.error(`the addon ${file(key)} is missing in ${path}`);
            process.exit(1);
        }

        return `${createHash("sha256").update(bytes).digest("hex")}  ${file(key)}`;
    });

    writeFileSync(join(path, "SHA256SUMS"), lines.join("\n") + "\n");
    console.log(lines.join("\n"));
} else if (command === "manifest" && path != null) {
    const sums = new Map(
        readFileSync(path, "utf8")
            .split("\n")
            .filter(Boolean)
            .map((line) => {
                const [sha256, name] = line.trim().split(/\s+\*?/);
                return [name, sha256];
            }),
    );
    const version = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;

    for (const [name, keys] of Object.entries(packages)) {
        const addons = {};

        for (const key of keys) {
            const sha256 = sums.get(file(key));

            if (sha256 == null) {
                console.error(`${path} has no checksum for ${file(key)}`);
                process.exit(1);
            }

            addons[key] = { file: file(key), sha256 };
        }

        const manifest = join(root, "extensions", name, "dist", "addons.json");
        writeFileSync(manifest, JSON.stringify({ version, addons }, null, 2) + "\n");
        console.log(`${manifest}: ${keys.join(", ")}`);
    }
} else {
    console.error("usage: node scripts/napi-addons.js sums <dir> | manifest <SHA256SUMS>");
    process.exit(1);
}
