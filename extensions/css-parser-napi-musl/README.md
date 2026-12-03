# @tbela99/rust-css-parser-napi-musl

CSS parser, validator, minifier and renderer for Node.js on Linux systems that use musl libc (Alpine Linux), with a
native N-API addon: the Rust port of [@tbela99/css-parser](https://github.com/tbela99/css-parser), with the same
JavaScript API. On the other systems (glibc Linux, macOS, Windows), use
[@tbela99/rust-css-parser-napi](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi).

```shell
npm install @tbela99/rust-css-parser-napi-musl
# or
npx jsr add @tbela99/rust-css-parser-napi-musl
```

The addon is built on install from the Rust sources of the package, linked dynamically to the musl libc of the
system: it requires the Rust toolchain (cargo) and a C linker. On Alpine Linux:

```shell
apk add build-base rust cargo
# or the toolchain of rustup (https://rustup.rs), with build-base
```

The build takes about a minute. npm versions that block install scripts need an approval first:

```shell
npm install-scripts approve @tbela99/rust-css-parser-napi-musl
npm rebuild @tbela99/rust-css-parser-napi-musl
```

JSR does not run install scripts: after `npx jsr add`, build the addon with
`node node_modules/@tbela99/rust-css-parser-napi-musl/install.js`.

The addon can also be built by hand: `node install.js` in the package directory. Without a Rust toolchain, use
[@tbela99/rust-css-parser-wasm](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm).

```js
import { transform, ColorType } from "@tbela99/rust-css-parser-napi-musl";

const result = await transform(".a { color: rgb(255 0 0); width: calc(1px + 2px) }", {
    beautify: true,
    convertColor: ColorType.SRGB,
});

console.log(result.code);
```

See the [guides](https://tbela99.github.io/css-parser/docs/documents/Guide.Native_build_(N-API).html) for the API.

## License

[MIT](LICENSE.md)
