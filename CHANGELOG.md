# Changelog

The changes of the port. The changes of the parser itself are in the changelog of
[@tbela99/css-parser](https://github.com/tbela99/css-parser/blob/master/CHANGELOG.md): the port follows its versions.

# v2.7.0

## Fix

- [x] WebAssembly: a loop of `await transform()` with large files ended with `RuntimeError: unreachable`: the memory of the arenas that are no longer used was not released, the module reached its limit of 4 GB. they are released when the arenas hold more than 1 GB
- [x] WebAssembly: the error of a call that fails is explicit (memory full, internal error) instead of `unreachable`

# v2.6.0

## Performance

Medians with tailwind 2.0.4 (3.6 MB) on an Apple M2, Node.js 27 (`npm run api` in the `benchmark/` folder of
[@tbela99/css-parser](https://github.com/tbela99/css-parser)).

- [x] bindings: `arena.walk()` and `arena.walkValues()` read the columns of the arena, Rust is not called for every node and every filter:

| walker | N-API before | N-API after | WebAssembly before | WebAssembly after |
| --- | --: | --: | --: | --: |
| `walk()` | 28 ms | 0.8 ms | 31.7 ms | 0.9 ms |
| `walk()`, empty filter | 60.5 ms | 1.2 ms | 64 ms | 1.2 ms |
| `walk({attributes: true})` | 109.5 ms | 6.0 ms | 142.4 ms | 6.6 ms |
| `walkValues()` of every declaration | 102.3 ms | 6.2 ms | 117 ms | 6.6 ms |
| `walkValues()` of every declaration, empty filter | 181.6 ms | 6.3 ms | 199 ms | 6.6 ms |

- [x] bindings: the node ids are passed to the visitors, and to the methods of the arenas that receive one or two numbers, without the exchange buffer. the time added to `parseSync()` by a visitor:

| visitor | N-API before | N-API after | WebAssembly before | WebAssembly after |
| --- | --: | --: | --: | --: |
| `Declaration`, empty | 27 ms | 8 ms | 24 ms | 2 ms |
| `Declaration`, reads the name | 52 ms | 12 ms | 50 ms | 10 ms |
| `Rule`, reads the selector | 42 ms | 8 ms | 37 ms | 12 ms |
| `All`, every node and token | 146 ms | 38 ms | 116 ms | 19 ms |

- [x] bindings: `arena.toPlainObject()` is encoded from the arena, without intermediate objects: 4 to 6 times faster
- [x] visitors: the handlers are collected once per node type, the name of a declaration is only read by the handlers by name

## Fix

- [x] bindings: an error thrown by a filter of `arena.walk()` or `arena.walkValues()` was ignored. it is thrown by the walk
- [x] bindings: a walk started by the filter of another walk, and continued after the filter returned, ended early
- [x] options: `preserveDeclarations` was ignored: `transformSync('.a{color:red;color:blue}', {preserveDeclarations: 'color'})` dropped `color:red`
- [x] source maps: with `sourcemap: true`, an input css that refers to a missing source map file (`/*# sourceMappingURL=missing.css.map */`) ended the process with an unhandled rejection. the error is logged, like the TypeScript library
- [x] bindings: `arena.setErrors()` was missing: it was documented and typed, the call threw an error
- [x] bindings: `arena.compact(errors)` and `arena.trim(errors)` did not update the `node` of the errors, nor of the errors stored by the arena
- [x] bindings: the strings of an arena parsed from a css that is not ascii were corrupted by `AstArena.fromTransferableArenaObjects()`: `color` was `or:re`

# v2.5.0

## Packages

- [x] `@tbela99/rust-css-parser-napi`: prebuilt N-API addons instead of a build on the client machine. the CI builds the addon of each platform (`npm run build:napi-addon`: glibc Linux in manylinux_2_28, musl Linux in Alpine, macOS 11, Windows with the static C runtime, x64 and arm64) and attaches them to the GitHub release `v<version>` with their checksums (`SHA256SUMS`). the install script downloads the addon of the platform (`css_parser.<platform>-<arch>[-<libc>].node`) to `dist/css_parser.node` and verifies it with the checksums of the package (`dist/addons.json`). when the install script did not run (JSR, npm versions that block install scripts), the addon is downloaded the first time the package is imported. `CSS_PARSER_NAPI_BINARY_PATH`, `CSS_PARSER_NAPI_MIRROR` and `CSS_PARSER_NAPI_SKIP_DOWNLOAD` override the download. the Rust sources are still in the package (`rust/`): `node install.js --build` or `CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1` builds the addon with the Rust toolchain, and the install script builds it when the platform has no prebuilt addon and cargo is installed. the N-API package is published by the CI only (the `publish:napi*` scripts are removed). the WebAssembly module (`css_parser.wasm`) is attached to the release as well

# v2.4.0

## Packages

- [x] `@tbela99/rust-css-parser-napi` on Linux systems that use musl libc (Alpine Linux): the prebuilt musl addons (x64, arm64) are in the package, there is no separate musl package. a build from the sources on a musl system links the musl libc dynamically (`-C target-feature=-crt-static`: the musl targets of rustup link the C runtime statically by default, which produces no shared library). the `napi-musl` job of the CI runs the specs in Alpine Linux

## Performance

- [x] shorthands: the group keys of the property lists are the static names of the configuration (the keys of the `!important` groups are created once), the properties of a map configuration, its pattern and the shorthands of its sides are computed once by configuration, the longhand names of the matched values are not copied, the configuration is read from the indexed groups. `transformSync()` is as fast as before the shorthands of the border-block properties (it was 5 to 13% slower)

- [x] tokenizer: a UTF-8 input that is not ASCII is tokenized from its bytes, like an ASCII input: it is not copied to UTF-16 code units, the copy is not kept by the arena. the positions of the tokens are byte offsets, the locations of the nodes, the columns of the errors and of the source maps, and `stats.bytesIn` are still UTF-16 offsets. the input that is not valid UTF-8, that contains U+2028, U+2029 or U+212A, or that is mostly not ASCII, and the streams, are decoded to UTF-16 code units as before. the non-ASCII stylesheets are parsed 2 to 6% faster with N-API, 5 to 10% faster with WebAssembly (test/files/css/larger.css: 509 ms to 481 ms with N-API, 648 ms to 597 ms with WebAssembly)
- [x] bindings: `arena.setSourceText()` with UTF-8 bytes that are not ASCII reads the source from its bytes (the offsets are byte offsets), like the TypeScript library. a string table imported with a UTF-8 source computes the positions of its non-ASCII characters again

# v2.3.2

## Performance

- [x] tokenizer: the numbers of 15 digits or less without exponent are read without the float parser (the digits divided by a power of ten: the same correctly rounded value)
- [x] `toFixed()`: the numbers that are not close to a tie are rounded without the exact decimal expansion (rendering of the angles)
- [x] input: the utf-16 code units of a non ascii input are written to a buffer allocated once
- [x] `ReadableStream` input: the chunks are read by rust while the css is parsed (a `stream` callback), instead of being read to the end by javascript first. the code units are appended to a buffer that doubles when it is full
- [x] `ReadableStream` input: the size of the stream when it is known (`streamSize`, recorded by the loader for a file or an uncompressed response, 0 when unknown): the code units and the arena are allocated once
- [x] arena growth: the columns are reallocated with zeroed memory (the free slots are not written: their pages are not resident), the previous buffers are freed when javascript has no view of the columns (they were kept until the arena was dropped)

# v2.3.1

- [x] fix deno install
- [x] document native and wasm builds

# v2.3.0

## Bugs

- [x] syntax: @webref/css 8.7.10. `<marker-ref>` (removed upstream, still referenced by `marker`, `marker-start`, `marker-mid`, `marker-end`) is defined by the local patch. an at-rule defined with several forms (`@property … { … } | @property … ;`) keeps the form with a block: `@property` rules were dropped. the generated syntax file is identical to the typescript one
- [x] wasm: the pointers and the lengths returned by the WebAssembly module are read as unsigned numbers: the memory above 2 GB was read at a negative offset (`RangeError: Start offset … is outside the bounds of the buffer`) when a large stylesheet was parsed
- [x] selectors: the error list of the parser was copied for each valid selector, the time was quadratic with the number of errors: test/files/css/larger.css (23 MB, 1,100 errors) was parsed in 3.8 s, it is parsed in 0.63 s (N-API)

## Performance

- [x] validation: the syntaxes of the declarations, the types and the functions are compiled at build time into a static table of nodes (`npm run syntax-compile`, `scripts/compile_syntax.rs`, `crates/css-parser/src/validation/compiled`) matched without allocating. a value accepted by a compiled matcher is valid, the other values are validated by the interpreter, which reports the errors. the values that contain `var()` or a custom function call are validated by the interpreter. the test `compiled_syntax` checks the compiled matchers against the interpreter
- [x] copies removed (allocations halved, 9.4 M to 4.6 M for tailwind, bootstrap 5 and larger.css):
  - the arguments of a function syntax are borrowed from the shared parsed syntax instead of being copied for each validation
  - the syntaxes of the functions and of the selector functions are looked up once per name: the names (`name()`, `@name`) are not formatted for each lookup
  - the validation contexts copy their tokens once
  - the selectors and the declarations use pooled buffers, the tokens of the nested lists are read in place before they are removed
  - the selectors moved by the minifier are not cloned
  - the identifiers, strings, literals, separators and numbers are written to the output when they are rendered: no string is created per token
  - the strings of a source that is not ascii are decoded into a reused buffer when they are read
  - the token lists that are only read are iterated in place instead of being copied

## Feature

- [x] syntax: `npm run syntax-update` compiles the syntaxes (`npm run syntax-compile`). a type that is referenced but neither defined nor built in fails the build: a definition renamed or removed upstream is reported (`crates/css-parser/src/data/syntax-report.json`)
- [x] tests: test/files/css/larger.css is parsed and minified (`tests/larger.rs`)
