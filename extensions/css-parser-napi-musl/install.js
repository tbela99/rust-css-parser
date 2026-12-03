// Builds the N-API addon on a Linux system that uses musl libc (Alpine Linux), on the client machine (the `install`
// script of the package): the Rust sources shipped in rust/ are compiled by cargo, the library is copied to
// dist/css_parser.node, then the build directory is removed.
//
// The musl targets of rustup link the C runtime statically by default, which does not produce a shared library: the
// addon is built with `-C target-feature=-crt-static`, it links the musl libc of the system dynamically, like node.
//
// Requires the Rust toolchain (https://rustup.rs, or `apk add rust cargo`) and a C linker (`apk add build-base`).
// Environment:
// - CARGO: the cargo executable (default: cargo)
// - RUSTC: the rustc executable (default: rustc)
// - CSS_PARSER_NAPI_SKIP_BUILD=1: do not build (the addon is provided some other way)

import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const name = "@tbela99/rust-css-parser-napi-musl";
const here = dirname(fileURLToPath(import.meta.url));
const rust = join(here, "rust");
const addon = join(here, "dist", "css_parser.node");

// in the monorepo, `npm run build:napi-musl` builds the addon
const monorepo = existsSync(join(here, "..", "..", "crates", "css-parser", "Cargo.toml"));

if (monorepo || process.env.CSS_PARSER_NAPI_SKIP_BUILD) {
    process.exit(0);
}

// node runs on musl: its report has no glibc version
const musl = process.platform === "linux" && process.report?.getReport().header.glibcVersionRuntime === undefined;

if (!musl) {
    console.error(
        `${name}: this package is for Linux systems that use musl libc (Alpine Linux). Use ` +
            "@tbela99/rust-css-parser-napi on the other systems.",
    );
    process.exit(1);
}

// the rust sources and dist/ are staged by the build (npm publish) or by the prepare script (an install from git)
if (!existsSync(join(rust, "Cargo.toml")) || !existsSync(join(here, "dist"))) {
    console.error(
        `${name}: the package was not prepared (rust/ or dist/ is missing). An install from git needs a commit that ` +
            "has the prepare script of the package, and the build scripts of the package must be allowed (pnpm: " +
            "allowBuilds in pnpm-workspace.yaml, or --config.dangerouslyAllowAllBuilds=true).",
    );
    process.exit(1);
}

const cargo = process.env.CARGO ?? "cargo";
const rustc = process.env.RUSTC ?? "rustc";

if (spawnSync(cargo, ["--version"], { stdio: "ignore" }).status !== 0) {
    console.error(
        `${name}: cargo is missing. The N-API addon is built on install: install the Rust toolchain ` +
            "(https://rustup.rs, or `apk add rust cargo build-base`), then reinstall the package. Or use " +
            "@tbela99/rust-css-parser-wasm.",
    );
    process.exit(1);
}

// the toolchain builds for the system: its host target is a musl target (x86_64-unknown-linux-musl with rustup,
// x86_64-alpine-linux-musl with the toolchain of Alpine Linux)
const host = /^host: (.+)$/m.exec(spawnSync(rustc, ["-vV"], { encoding: "utf8" }).stdout ?? "")?.[1];

if (host != null && !host.endsWith("-musl")) {
    console.error(`${name}: the Rust toolchain builds for ${host}, not for musl libc: install a musl toolchain.`);
    process.exit(1);
}

const target = join(rust, "target");
// the versions of the dependencies are the ones of rust/Cargo.lock (no --locked: the lock file of the monorepo also
// lists the WebAssembly extension, cargo prunes it)
const args = ["build", "--release", "-p", "css-parser-napi", "--manifest-path", join(rust, "Cargo.toml")];
// a shared library: the C runtime is linked dynamically
const rustflags = [process.env.RUSTFLAGS, "-C target-feature=-crt-static"].filter(Boolean).join(" ");

console.log(`${name}: building the N-API addon (cargo build --release)`);

const build = spawnSync(cargo, args, {
    stdio: "inherit",
    env: { ...process.env, CARGO_TARGET_DIR: target, RUSTFLAGS: rustflags },
});

if (build.status !== 0) {
    console.error(`${name}: the build of the N-API addon failed`);
    process.exit(build.status ?? 1);
}

copyFileSync(join(target, "release", "libcss_parser_napi.so"), addon);
rmSync(target, { recursive: true, force: true });
