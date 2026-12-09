# @tbela99/rust-css-parser-napi

CSS parser, validator, minifier and renderer for Node.js, with a native N-API addon: the Rust port of
[@tbela99/css-parser](https://github.com/tbela99/css-parser), with the same JavaScript API.

```shell
npm install @tbela99/rust-css-parser-napi
# or
npx jsr add @tbela99/rust-css-parser-napi
```

The prebuilt addon of the platform is downloaded on install from the
[GitHub release](https://github.com/tbela99/rust-css-parser/releases) of the version, and verified with the checksums
of the package: Linux (glibc 2.28 or later), macOS (11 or later) and Windows, x64 and arm64. On Linux with musl libc
(Alpine Linux), use [@tbela99/rust-css-parser-napi-musl](https://www.npmjs.com/package/@tbela99/rust-css-parser-napi-musl).

When the install script did not run (JSR, npm versions that block install scripts), the addon is downloaded the first
time the package is imported. Environment:

- `CSS_PARSER_NAPI_BINARY_PATH`: the path of an addon to use instead of the download
- `CSS_PARSER_NAPI_MIRROR`: the URL, or the directory, of the addons (`css_parser.<platform>-<arch>.node`) instead of
  the GitHub release
- `CSS_PARSER_NAPI_SKIP_DOWNLOAD=1`: never download
- `CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1`: build the addon from the Rust sources of the package instead of downloading it

To build the addon from the Rust sources of the package instead (`rust/`), with the
[Rust toolchain](https://rustup.rs): `node install.js --build` in the package directory, or
`CSS_PARSER_NAPI_BUILD_FROM_SOURCE=1` when the package is installed. The install script also builds it when the
platform has no prebuilt addon and cargo is installed.

The addon can also be downloaded by hand: `node install.js` in the package directory. Without network access to
GitHub, or a Rust toolchain, use [@tbela99/rust-css-parser-wasm](https://www.npmjs.com/package/@tbela99/rust-css-parser-wasm).

```js
import { transform, ColorType } from "@tbela99/rust-css-parser-napi";

const result = await transform(".a { color: rgb(255 0 0); width: calc(1px + 2px) }", {
    beautify: true,
    convertColor: ColorType.SRGB,
});

console.log(result.code);
```

See the [guides](https://tbela99.github.io/css-parser/docs/documents/Guide.Native_build_(N-API).html) for the API.

## License

[MIT](LICENSE.md)
