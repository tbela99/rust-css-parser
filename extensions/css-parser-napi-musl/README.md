# @tbela99/rust-css-parser-napi-musl

A fast CSS parser, validator, minifier and formatter for Node.js on Alpine Linux and other Linux systems that use musl.

It is the Rust version of [@tbela99/css-parser](https://github.com/tbela99/css-parser) and has the same API.

## Install

```shell
npm install @tbela99/rust-css-parser-napi-musl
```

Prebuilt binaries are available for these platforms, so you don't need to install Rust:

- Linux (musl, e.g. Alpine Linux): x64, arm64

This package is for Linux only. On Windows, macOS and other Linux systems, use
[@tbela99/rust-css-parser-napi](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi).

## Usage

```js
import { transform } from "@tbela99/rust-css-parser-napi-musl";

const result = await transform(".a { color: rgb(255 0 0); width: calc(1px + 2px) }", {
    beautify: true,
});

console.log(result.code);
```

See the [documentation](https://tbela99.github.io/css-parser/docs/documents/Guide.Native_build_(N-API).html) for all
the options.

## Troubleshooting

If the install can't download the binary (for example, with no internet access), you can:

- use [@tbela99/rust-css-parser-wasm](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm) instead, or
- build it yourself: install [Rust](https://rustup.rs) and `build-base` (`apk add build-base`), then run
  `node install.js --build` in the package folder.

## License

[MIT](LICENSE.md)
