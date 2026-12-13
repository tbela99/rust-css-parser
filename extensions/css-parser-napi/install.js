// Downloads the prebuilt N-API addon of the platform to dist/css_parser.node (the `install` script of the package,
// also run by dist/backend.js when the addon is missing: JSR and the npm versions that block install scripts do not
// run it). The addons are attached to the GitHub release of the version by the CI; the checksums of the addons of
// the package are in dist/addons.json, the downloaded addon is verified.
//
// The addon can also be built from the Rust sources of the package (rust/), with the Rust toolchain
// (https://rustup.rs; on Alpine Linux, `apk add build-base` as well): `node install.js --build`, or
// CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1 when the package is installed. The install script builds it as well when the
// platform has no prebuilt addon and cargo is installed.
//
// The same script is used by @tbela99/rust-css-parser-napi (glibc linux, macOS, windows) and by
// @tbela99/rust-css-parser-napi-musl (musl linux, Alpine Linux): x64 and arm64.
//
// Environment:
// - CSS_PARSER_NAPI_BINARY_PATH: the path of an addon to use instead (not verified)
// - CSS_PARSER_NAPI_MIRROR: the URL, or the directory, of the addons instead of the GitHub release (verified)
// - CSS_PARSER_NAPI_SKIP_DOWNLOAD=1: do not download (the addon is provided some other way)
// - CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1: build the addon from rust/ instead of downloading it
// - CARGO: the cargo executable of the build (default: cargo)

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const addon = join(here, "dist", "css_parser.node");
const { name, version } = JSON.parse(readFileSync(join(here, "package.json"), "utf8"));
const release = `https://github.com/tbela99/rust-css-parser/releases/download/v${version}`;

/**
 * the addon of the platform: <platform>-<arch>[-<libc>]
 */
export function addonKey() {
    const { platform, arch } = process;

    if (platform === "linux") {
        // node runs on glibc: its report has the glibc version
        const glibc = process.report?.getReport().header.glibcVersionRuntime;
        return `linux-${arch}-${glibc ? "gnu" : "musl"}`;
    }

    return `${platform}-${arch}`;
}

const cargo = process.env.CARGO ?? "cargo";
const hasCargo = () => spawnSync(cargo, ["--version"], { stdio: "ignore" }).status === 0;
const hasSources = () => existsSync(join(here, "rust", "Cargo.toml"));

/**
 * builds dist/css_parser.node from the rust sources of the package (rust/) with cargo
 */
export function buildAddon() {
    const rust = join(here, "rust");

    if (!hasSources()) {
        throw new Error(`${name}: the rust sources of the package (rust/) are missing`);
    }

    if (!hasCargo()) {
        throw new Error(`${name}: cargo is missing: install the Rust toolchain (https://rustup.rs) to build the addon`);
    }

    const target = join(rust, "target");
    // the library built by cargo: windows, macOS, the other unix systems (linux, freebsd, ...)
    const library =
        process.platform === "win32"
            ? "css_parser_napi.dll"
            : process.platform === "darwin"
              ? "libcss_parser_napi.dylib"
              : "libcss_parser_napi.so";
    // musl: a shared library, the C runtime is linked dynamically. windows: the C runtime is linked statically
    const flag = addonKey().endsWith("-musl")
        ? "-C target-feature=-crt-static"
        : process.platform === "win32"
          ? "-C target-feature=+crt-static"
          : null;
    const rustflags = [process.env.RUSTFLAGS, flag].filter(Boolean).join(" ");
    // the versions of the dependencies are the ones of rust/Cargo.lock (no --locked: the lock file of the monorepo
    // also lists the WebAssembly extension, cargo prunes it)
    const args = ["build", "--release", "-p", "css-parser-napi", "--manifest-path", join(rust, "Cargo.toml")];

    console.log(`${name}: building the N-API addon from rust/ (cargo build --release)`);

    const build = spawnSync(cargo, args, {
        stdio: "inherit",
        env: { ...process.env, CARGO_TARGET_DIR: target, ...(rustflags ? { RUSTFLAGS: rustflags } : {}) },
    });

    if (build.status !== 0) {
        throw new Error(`${name}: the build of the N-API addon failed`);
    }

    copyFileSync(join(target, "release", library), addon);
    rmSync(target, { recursive: true, force: true });
}

/**
 * installs dist/css_parser.node, if it is missing: downloads the prebuilt addon of the platform, or builds it from
 * the rust sources (build: true, CSS_PARSER_NAPI_BUILD_FROM_SOURCE, or no prebuilt addon and cargo is installed;
 * never when the addon is installed on first use: lazy: true). throws when the addon cannot be installed
 */
export async function installAddon({ build = false, lazy = false } = {}) {
    if (existsSync(addon) && !build) {
        return;
    }

    const binary = process.env.CSS_PARSER_NAPI_BINARY_PATH;

    if (binary) {
        copyFileSync(binary, addon);
        return;
    }

    if (build || process.env.CSS_PARSER_NAPI_BUILD_FROM_SOURCE) {
        buildAddon();
        return;
    }

    const key = addonKey();
    const manifest = join(here, "dist", "addons.json");
    const { addons = {} } = existsSync(manifest) ? JSON.parse(readFileSync(manifest, "utf8")) : {};
    const entry = addons[key];

    // no prebuilt addon for the platform (or a package that was not built by the CI): built from the sources
    if (entry == null && !lazy && hasSources() && hasCargo()) {
        buildAddon();
        return;
    }

    if (!existsSync(manifest)) {
        throw new Error(
            `${name}: dist/addons.json is missing: the package was not built by the CI. Build the addon from the ` +
                "sources: `node install.js --build` in the package directory (the Rust toolchain is required)",
        );
    }

    if (entry == null) {
        const other = key.endsWith("-musl")
            ? " Use @tbela99/rust-css-parser-napi-musl on musl libc (Alpine Linux)."
            : name.endsWith("-musl")
              ? " Use @tbela99/rust-css-parser-napi on this system."
              : "";
        throw new Error(
            `${name}: there is no prebuilt addon for ${key} (${Object.keys(addons).join(", ")}).${other} Build it ` +
                "from the sources (`node install.js --build`, the Rust toolchain is required), or use " +
                "@tbela99/rust-css-parser-wasm.",
        );
    }

    const mirror = process.env.CSS_PARSER_NAPI_MIRROR || release;
    let bytes;

    if (/^https?:\/\//.test(mirror)) {
        const url = `${mirror.replace(/\/+$/, "")}/${entry.file}`;
        const response = await fetch(url);

        if (!response.ok) {
            throw new Error(`${name}: the download of ${url} failed: ${response.status} ${response.statusText}`);
        }

        bytes = Buffer.from(await response.arrayBuffer());
    } else {
        bytes = readFileSync(resolve(mirror, entry.file));
    }

    const sha256 = createHash("sha256").update(bytes).digest("hex");

    if (sha256 !== entry.sha256) {
        throw new Error(`${name}: the checksum of ${entry.file} is ${sha256}, ${entry.sha256} was expected`);
    }

    // written then renamed: a process that loads the addon never sees a partial file
    const temporary = `${addon}.${process.pid}.tmp`;

    try {
        writeFileSync(temporary, bytes, { mode: 0o755 });
        renameSync(temporary, addon);
    } finally {
        rmSync(temporary, { force: true });
    }
}

// the install script of the package
if (process.argv[1] != null && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
    // in the monorepo, `npm run build:napi` builds the addon. an install from git builds it as well (the prepare
    // script). `node install.js --build` builds it from rust/ in any case
    const monorepo = existsSync(join(here, "..", "..", "crates", "css-parser", "Cargo.toml"));

    const build = process.argv.includes("--build");

    if (build || (!monorepo && !process.env.CSS_PARSER_NAPI_SKIP_DOWNLOAD)) {
        try {
            await installAddon({ build });
        } catch (error) {
            console.error(error.message);
            process.exit(1);
        }
    }
}
