<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/logo-dark.svg">
    <img alt="css-parser" src="https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/logo.svg" width="420">
  </picture>
</p>

[![playground](https://img.shields.io/badge/playground-try%20it%20now-%230a7398
)](https://tbela99.github.io/css-parser/playground/)  [![npm](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Ftbela99%2Frust-css-parser%2Fmaster%2Fpackage.json&query=version&logo=npm&label=npm&link=https%3A%2F%2Fwww.npmjs.com%2Fpackage%2F%40tbela99%2Fcss-parser)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi) [![npm](https://img.shields.io/jsr/v/%40tbela99/css-parser?link=https%3A%2F%2Fjsr.io%2F%40tbela99%2Frust-css-parser-napi
)](https://jsr.io/@tbela99/rust-css-parser-napi) [![cov](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Ftbela99.github.io%2Fcss-parser%2Fcoverage%2Fcoverage-summary.json&query=total.branches.pct&suffix=%25&label=coverage)](https://github.com/tbela99/rust-css-parser-napi/actions) [![Doc](https://tbela99.github.io/css-parser/docs/coverage.svg)](https://tbela99.github.io/css-parser/docs) [![NPM Downloads](https://img.shields.io/npm/dm/%40tbela99%2Frust-css-parser-napi)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi) [![bundle size](https://img.shields.io/bundlejs/size/%40tbela99/rust-css-parser-napi
)](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi)

# @tbela99/rust-css-parser-napi

A fast CSS parser, validator, minifier and formatter for Node.js.

It is the Rust version of [@tbela99/css-parser](https://github.com/tbela99/css-parser) and has the same API.

## Install

```shell
npm install @tbela99/rust-css-parser-napi
```

Prebuilt binaries are available for these platforms, so you don't need to install Rust:

- Linux (glibc, and musl: Alpine Linux): x64, arm64
- macOS: x64 (Intel), arm64 (Apple Silicon)
- Windows: x64, arm64

npm 12 and pnpm may warn that the install script is blocked. You don't need to approve it: the binary is downloaded the
first time you import the package. To have it before the first import (for example, in a container image without network
access), run `npm install-scripts approve @tbela99/rust-css-parser-napi` once: the next `npm ci` downloads it.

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
