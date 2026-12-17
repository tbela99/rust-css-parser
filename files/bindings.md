---
title: Bindings
description: "The N-API and WebAssembly bindings of the Rust CSS parser: how to build them, run the tests and the coverage, and how they work."
group: Documents
category: Guides
---

# Bindings: N-API and WebAssembly

The bindings are two packages, built from the extensions of the workspace. Their JavaScript modules (`dist/`) have
the layout of the TypeScript build (`dist/node.js`, `dist/web.js`, `dist/...`) and the same exports. The work is done
by Rust: the N-API addon (`css_parser.node`, crate `extensions/css-parser-napi`) or the WebAssembly module
(`css_parser.wasm`, crate `extensions/css-parser-wasm`). Both crates depend on the library (`crates/css-parser`),
which provides the call interface (`src/bindings/`).

| Package | Entry point | Backend |
|---------|-------------|---------|
| `css-parser-napi` | `dist/node.js` | N-API, Node.js |
| `css-parser-wasm` | `dist/node.js` | WebAssembly, Node.js |
| `css-parser-wasm` | `dist/web.js` | WebAssembly, the browsers |

The JavaScript modules (`bindings/`) are shared; `bindings/core.js` loads the backend of the package (`backend.js` of
the extension directory).

## Build

```shell
$ rustup target add --toolchain stable wasm32-unknown-unknown
$ npm run build        # or npm run build:napi, npm run build:wasm
```

`npm run build` (`build-bindings.sh`) builds the addon and the WebAssembly module, optimizes the WebAssembly module with
`wasm-opt -O3` (binaryen, a dev dependency installed by `npm install`: 16% smaller, 2 to 5% faster), then copies the
JavaScript modules of `bindings/` and the `backend.js` of the extension into `extensions/css-parser-napi/dist/` and
`extensions/css-parser-wasm/dist/`.

## Tests

The specs of the TypeScript project run against both packages (they import `#dist/...`, mapped by the `napi` and
`wasm` conditions of the root package.json):

```shell
$ npm run test:napi   # css-parser-napi in Node.js
$ npm run test:wasm   # css-parser-wasm in Node.js
$ npm run test:web    # css-parser-wasm in Chromium, Firefox and WebKit
$ npm run test:rust   # cargo test --release --workspace
```

## Coverage

The Rust code is mostly tested by the specs, through the N-API addon. `scripts/coverage.sh` builds the addon with
the coverage instrumentation of [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov), runs `cargo test` and
the specs against it, and merges their profiles into one report:

```shell
$ rustup component add llvm-tools-preview --toolchain stable
$ cargo install cargo-llvm-cov --locked

$ npm run coverage        # summary by file in the terminal
$ npm run coverage:html   # + target/coverage/html/index.html and target/coverage/coverage-summary.json
```

- The instrumented build is in `target/coverage`: the release build and `extensions/css-parser-napi/dist` are not
  modified. The specs load the instrumented addon through the `coverage` condition of the root package.json.
- Options of the script: `--html`, `--lcov` (`target/coverage/lcov.info`, for Codecov, Coveralls or an IDE),
  `--json` (`target/coverage/coverage-summary.json`, the totals), `--fail-under-lines N`.
- The WebAssembly extension and the binaries of the library (data generators) are not part of the report. Branch
  coverage requires the nightly toolchain: the report has the lines, the functions and the regions.
- The CI runs the script on every pull request: it fails below 85% of the lines, writes the totals to the summary of
  the job and uploads the report (`rust-coverage` artifact).

## How it works

```mermaid
flowchart TB
    js["JavaScript API<br/>dist/node.js, dist/web.js"] -- "call: [method, ...arguments]" --> buffer[("exchange buffer")]
    buffer --> rust["Rust<br/>crates/css-parser/src/bindings/api.rs"]
    rust -- "callbacks: visitors, load()" --> js
    js -. "typed arrays over the Rust memory" .-> columns[("arena columns")]
    rust --- columns
```

- **One call interface**: a call (`[method, ...arguments]`) is encoded in an exchange buffer shared by JavaScript and
  Rust (`bindings/runtime.js`, `src/bindings/value.rs`). The same Rust code (`src/bindings/api.rs`) serves the
  N-API addon and the WebAssembly module.
- **Direct calls**: the calls and the callbacks whose arguments are node ids (the visitors, `arena.getName(id)`,
  `arena.tokens(id)`, the properties of `arena.toObject(id)`) do not use the exchange buffer: the ids are passed as
  numbers (`src/bindings/direct.rs`).
- **No copy of the nodes**: the columns of an arena (`arena.dataTypes`, `arena.firstChild`, ...) are typed arrays over
  the Rust memory. They are created again when the arena grows or when the WebAssembly memory grows.
- **No copy of the output**: with N-API, `result.write` is an external `ArrayBuffer` that owns the Rust buffer. The
  WebAssembly memory cannot be given away: the output is copied once.
- **Lazy evaluation**: `result.code` is decoded when it is read, `AstArenaNode` properties are read from the arena when
  they are accessed.
- **Walkers**: `arena.walk()` and `arena.walkValues()` read the columns (`bindings/ast/walk.js`): Rust is not called for
  the nodes nor for the filters.
- **Objects**: `arena.toObject(id)` is a JavaScript object that holds the arena and the node id, it is not a reference to
  a Rust object. `arena.toPlainObject(id)` is a copy written by Rust in one call.
- **Callbacks**: the visitors, `load()` and `generateScopedName` are JavaScript functions called by Rust. The promises they return are awaited by JavaScript: `parse()` and `transform()` drive the Rust task until
  it completes.
- **Streams**: a `ReadableStream` input is not read to its end by JavaScript: Rust calls a reader of the stream
  when the tokenizer reaches the end of the CSS received so far, and parses the next chunk when it arrives.
- **Arenas**: an arena created by Rust and returned twice is the same JavaScript object. The Rust arena is released when
  the JavaScript object is garbage collected, or at once by `arena.dispose()` and by `using result = transform(...)`
  (see [Disposing an arena](./arena.md#disposing-an-arena)). The column memory of a released arena is reused by the
  next arenas. The N-API addon reports the memory of the arenas to V8
  (`napi_adjust_external_memory`): V8 collects the results that are no longer referenced according to their size.
- **Transferable arenas**: `AstArena.toTransferableArenaObject()` copies the columns into JavaScript buffers that can be
  transferred to a worker. An arena that uses JavaScript buffers copies them into Rust around the calls that receive
  it, until it grows.

------
[← Migration to 2.0](./migration.md) | [Rust API →](./rust.md)
