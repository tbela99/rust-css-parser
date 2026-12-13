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
