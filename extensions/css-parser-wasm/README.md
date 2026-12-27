<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/logo-dark.svg">
    <img alt="css-parser" src="https://raw.githubusercontent.com/tbela99/rust-css-parser/master/files/assets/logo.svg" width="420">
  </picture>
</p>

[![playground](https://img.shields.io/badge/playground-try%20it%20now-%230a7398
)](https://tbela99.github.io/css-parser/playground/)  [![npm](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Ftbela99%2Frust-css-parser%2Fmaster%2Fpackage.json&query=version&logo=npm&label=npm&link=https%3A%2F%2Fwww.npmjs.com%2Fpackage%2F%40tbela99%2Fcss-parser)](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm) [![npm](https://img.shields.io/jsr/v/%40tbela99/css-parser?link=https%3A%2F%2Fjsr.io%2F%40tbela99%2Frust-css-parser-wasm
)](https://jsr.io/@tbela99/rust-css-parser-wasm) [![cov](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Ftbela99.github.io%2Fcss-parser%2Fcoverage%2Fcoverage-summary.json&query=total.branches.pct&suffix=%25&label=coverage)](https://github.com/tbela99/rust-css-parser-wasm/actions) [![Doc](https://tbela99.github.io/css-parser/docs/coverage.svg)](https://tbela99.github.io/css-parser/docs) [![NPM Downloads](https://img.shields.io/npm/dm/%40tbela99%2Frust-css-parser-wasm)](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm) [![bundle size](https://img.shields.io/bundlejs/size/%40tbela99/rust-css-parser-wasm
)](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm)

<!-- [![napi](https://data.jsdelivr.com/v1/package/npm/@tbela99/rust-css-parser-napi/badge)](https://www.jsdelivr.com/package/npm/@tbela99/rust-css-parser-napi) 

[![wasm](https://data.jsdelivr.com/v1/package/npm/@tbela99/rust-css-parser-wasm/badge)](https://www.jsdelivr.com/package/npm/@tbela99/rust-css-parser-wasm)  -->

# @tbela99/rust-css-parser-wasm

A fast CSS parser, validator, minifier and formatter for Node.js, Deno, Bun and the browser.

It is the Rust version of [@tbela99/css-parser](https://github.com/tbela99/css-parser) and has the same API.

## Install

```shell
npm install @tbela99/rust-css-parser-wasm
```

Everything is included in the package, so you don't need to install Rust.

## Usage

```js
import { transform } from "@tbela99/rust-css-parser-wasm";

const result = await transform(".a { color: rgb(255 0 0); width: calc(1px + 2px) }", {
    beautify: true,
});

console.log(result.code);
```

In the browser, import from `@tbela99/rust-css-parser-wasm/web` instead.

See the [documentation](https://tbela99.github.io/css-parser/docs/documents/Guide.WebAssembly_build.html) for all the
options.

## License

[MIT](LICENSE.md)
