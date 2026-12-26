<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./files/assets/logo-dark.svg">
    <img alt="css-parser" src="./files/assets/logo.svg" width="420">
  </picture>
</p>

[![playground](https://img.shields.io/badge/playground-try%20it%20now-%230a7398
)](https://tbela99.github.io/css-parser/playground/)  [![npm](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Ftbela99%2Frust-css-parser%2Fmaster%2Fpackage.json&query=version&logo=npm&label=npm&link=https%3A%2F%2Fwww.npmjs.com%2Fpackage%2F%40tbela99%2Fcss-parser)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi) [![npm](https://img.shields.io/jsr/v/%40tbela99/css-parser?link=https%3A%2F%2Fjsr.io%2F%40tbela99%2Frust-css-parser-napi
)](https://jsr.io/@tbela99/rust-css-parser-napi) [![cov](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Ftbela99.github.io%2Fcss-parser%2Fcoverage%2Fcoverage-summary.json&query=total.branches.pct&suffix=%25&label=coverage)](https://github.com/tbela99/rust-css-parser-napi/actions) [![Doc](https://tbela99.github.io/css-parser/docs/coverage.svg)](https://tbela99.github.io/css-parser/docs) [![NPM Downloads](https://img.shields.io/npm/dm/%40tbela99%2Frust-css-parser-napi)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi) [![bundle size](https://img.shields.io/bundlejs/size/%40tbela99/rust-css-parser-napi
)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi)

# CSS parser — Rust port

Rust port of [@tbela99/css-parser](https://github.com/tbela99/css-parser) 2.2.0: a fault-tolerant CSS parser,
validator, minifier and renderer, for Node.js (N-API) and the browsers (WebAssembly), with the same JavaScript API as
the TypeScript library.

The crate is a port of the TypeScript sources (see [PORTING.md](PORTING.md)). The specs of the TypeScript
project run unchanged against the Rust builds.

## Layout

The repository is a monorepo: a Cargo workspace and an npm workspace.

| Directory | Cargo crate | npm package | |
|-----------|-------------|-------------|---|
| `crates/css-parser` | `rust-css-parser` (rlib) | | the library: parser, validator, minifier, renderer, the call interface of the bindings |
| `extensions/css-parser-napi` | `css-parser-napi` (cdylib) | `css-parser-napi` | Node.js, N-API addon (`css_parser.node`) |
| `extensions/css-parser-wasm` | `css-parser-wasm` (cdylib) | `css-parser-wasm` | Node.js and the browsers, WebAssembly module (`css_parser.wasm`) |
| `bindings/` | | | the JavaScript modules shared by both packages; each package adds its `backend.js` |

## Installation

### From NPM

```shell
npm install @tbela99/rust-css-parser-wasm   # Node.js and the browsers
npm install @tbela99/rust-css-parser-napi   # Node.js, macOS, Linux (glibc and musl) and Windows
```

`@tbela99/rust-css-parser-napi` downloads the prebuilt addon of the platform when it is installed, from the [GitHub release](https://github.com/tbela99/rust-css-parser/releases) of the
version (verified with the checksums of the package): Linux (glibc 2.28 or later, or musl libc), macOS (11 or later)
and Windows, x64 and arm64. When the install script did not run (JSR, npm versions that block install scripts), the
addon is downloaded the first time the package is imported.

npm 12 and pnpm block the install scripts by default: npm prints a warning. **No approval is needed**, the addon is
downloaded on the first import. Approve the script only when the addon must be there before the first import (no network
access at run time, a read-only `node_modules`):

```shell
npm install-scripts approve @tbela99/rust-css-parser-napi
```

The approval is saved in `package.json` for the installed version: the next clean installs (`npm ci`) download the
addon. With pnpm, add the package to `allowBuilds` in `pnpm-workspace.yaml`.

No Rust toolchain is needed, but the addon can still be built from the Rust sources of the package (`rust/`), with
the [Rust toolchain](https://rustup.rs): `node install.js --build` in the package directory, or
`CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1` on install.

### From JSR

```shell
deno add jsr:@tbela99/rust-css-parser-wasm
npx jsr add @tbela99/rust-css-parser-wasm
npx jsr add @tbela99/rust-css-parser-napi
```

With npm 12 or later, `npx jsr add` needs
`npm_config_allow_remote=all` (npm refuses the JSR tarballs, served from another host, by default).

From Deno, the WebAssembly module is fetched from jsr.io when the package is imported: allow it with
`deno run --allow-net=jsr.io`.

### From crates.io

```shell
cargo add rust-css-parser
```

## Build

```shell
rustup target add --toolchain stable wasm32-unknown-unknown
npm install
npm run build          # both extensions
npm run build:napi     # css-parser-napi only
npm run build:wasm     # css-parser-wasm only
```

`npm run build` writes `extensions/css-parser-napi/dist/` (the JavaScript modules and the N-API addon) and
`extensions/css-parser-wasm/dist/` (the JavaScript modules and the WebAssembly module, optimized by `wasm-opt`).

## Usage

```js
import { transform, ColorType } from "@tbela99/rust-css-parser-napi"; // or "@tbela99/rust-css-parser-wasm"

const result = await transform(`.a { color: rgb(255 0 0); width: calc(1px + 2px) }`, {
    beautify: true,
    convertColor: ColorType.SRGB,
});

console.log(result.code);
```

- `@tbela99/rust-css-parser-napi` (`dist/node.js`): Node.js, N-API.
- `@tbela99/rust-css-parser-wasm`: Node.js (`@tbela99/rust-css-parser-wasm/node`, `dist/node.js`) and the browsers (`@tbela99/rust-css-parser-wasm/web`,
  `dist/web.js`), WebAssembly.

The API is the API of the TypeScript library: see the [guides](files/index.md) and the
[JavaScript API reference](https://tbela99.github.io/css-parser/docs/modules/node.html). The crate can be used from
Rust: see [Rust API](files/rust.md).

## Large files

The library handles stylesheets of tens of megabytes. On `larger.css.txt` (23.5 MB) and `full.css.txt` (3.2 MB),
median time of `transformSync()` (Apple M2, Node.js 27):

| Build | larger.css.txt | fastMode | full.css.txt | fastMode |
|-------|---------------:|---------:|-------------:|---------:|
| N-API | 1,237 ms | 508 ms | 116 ms | 59 ms |
| WebAssembly | 1,612 ms | 647 ms | 144 ms | 71 ms |
| TypeScript ([@tbela99/css-parser](https://github.com/tbela99/css-parser)) | 2,088 ms | 1,149 ms | 262 ms | 135 ms |

The default settings shrink `larger.css.txt` to 8.9 MB (-62.1%) and `full.css.txt` by 14.0%. `fastMode: true` halves
the time, with a smaller reduction: 0.8% on `larger.css.txt` and 11.6% on `full.css.txt`.

For large files, prefer the N-API build and pass the CSS as UTF-8 bytes (tokenized without copy or decoding). Call
`result.arena.dispose()` once the result is read: the Rust memory is released at once instead of when the garbage
collector runs. See [Arena memory](files/arena.md) and the
[large files benchmark](https://tbela99.github.io/css-parser/benchmark/results/benchmark.html#large).

## Documentation

- [files/](files/index.md): the guides (markdown)
- `npm run doc`: the guides converted to html and the Rust API reference (`cargo doc`), in `docs/`

## Tests

```shell
npm run test:rust    # cargo test --release --workspace
npm run test:napi    # the TypeScript specs against css-parser-napi
npm run test:wasm    # the TypeScript specs against css-parser-wasm in Node.js
npm run test:node    # test:napi, then test:wasm
npm run test:web     # the TypeScript specs against css-parser-wasm in Chromium, Firefox and WebKit (npx playwright install)
```

The specs import `#dist/...` (the `imports` of the root package.json): the `napi` and `wasm` conditions (set by
`test:napi` and `test:wasm`) select the package, the browsers get `css-parser-wasm`.

### CI

- `.github/workflows/ci.yml` (push, pull request): the Rust tests and the specs; `addons`: the prebuilt N-API addons
  (`npm run build:napi-addon` on each platform: glibc Linux in manylinux_2_28, musl Linux in Alpine, macOS, Windows,
  x64 and arm64); `napi-install`, `napi-musl-install`: the N-API package is packed, installed outside of the
  repository on each platform (the install script downloads the addon of the run and verifies it), then smoke tested.
- `.github/workflows/publish.yml` (a pull request merged into master): when the version of package.json is not
  published yet, runs the CI on the merged commit, builds once, creates the GitHub release `v<version>` with the prebuilt N-API addons, the WebAssembly module
  (`css_parser.wasm`) and their checksums (`SHA256SUMS`), then publishes the packages to npm (with provenance)
  and to JSR, and the library (`rust-css-parser`) to crates.io. A version that is already published is skipped:
  bump the version in the pull request to release it. Authentication: npm trusted publishing or an `NPM_TOKEN` secret; JSR: link the
  repository in the settings of each package on jsr.io; crates.io: trusted publishing or a `CARGO_REGISTRY_TOKEN`
  secret.
- crates.io by hand: `npm run publish:crate` (the Rust tests, then `cargo publish -p rust-css-parser`; `cargo login`
  first). `npm run publish:dry-run` also packages the crate and builds it from the package.

## Data

| Command | Output |
|---------|--------|
| `npm run syntax-update` | `crates/css-parser/src/data/validation.json`: the syntaxes of the validation, from [@webref/css](https://github.com/w3c/webref/tree/main/packages/css) |
| `npm run config-update` | `crates/css-parser/src/data/properties.json`: the shorthand properties |

## License

[MIT](LICENSE.md)
