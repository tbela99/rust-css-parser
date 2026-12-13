# @tbela99/rust-css-parser-napi

A fast CSS parser, validator, minifier and formatter for Node.js.

It is the Rust version of [@tbela99/css-parser](https://github.com/tbela99/css-parser) and has the same API.

## Install

```shell
npm install @tbela99/rust-css-parser-napi
```

Prebuilt binaries are available for these platforms, so you don't need to install Rust:

- Linux: x64, arm64
- macOS: x64 (Intel), arm64 (Apple Silicon)
- Windows: x64, arm64

On Alpine Linux, use [@tbela99/rust-css-parser-napi-musl](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi-musl).

## Usage

```js
import { transform } from "@tbela99/rust-css-parser-napi";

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
- build it yourself: install [Rust](https://rustup.rs), then run `node install.js --build` in the package folder.

## License

[MIT](LICENSE.md)
