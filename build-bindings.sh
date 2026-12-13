#!/bin/sh
# build the extensions of the workspace: sh build-bindings.sh [napi] [napi-package] [napi-addon] [napi-musl]
# [napi-musl-package] [wasm] (napi wasm by default)
#  - napi: extensions/css-parser-napi/dist, the javascript modules and the N-API addon of the host (css_parser.node)
#  - napi-package: the N-API package without the addon: the javascript modules and the rust sources (rust/). the CI
#    adds the checksums of the prebuilt addons (dist/addons.json, see napi-addon), the install script downloads the
#    addon of the platform from the GitHub release, or builds it from rust/
#  - napi-addon: the prebuilt addon of the host, as it is published: target/addons/css_parser.<key>.node
#  - napi-musl: extensions/css-parser-napi-musl/dist, the N-API addon for musl libc (Alpine Linux), built on a musl
#    system
#  - napi-musl-package: the musl N-API package without the addon, like napi-package
#  - wasm: extensions/css-parser-wasm/dist, the javascript modules and the WebAssembly module (css_parser.wasm)
# the javascript modules are shared (bindings/), the backend (backend.js) is the one of the extension
set -eu
cd "$(dirname "$0")"
targets=${*:-napi wasm}

# the version of package.json, like the typescript build (src/version.ts): the javascript module, the crates and the
# packages of the extensions.
# without node (the manylinux container of the CI that builds the glibc addon: napi-addon), the versions are the
# committed ones
if command -v node > /dev/null 2>&1; then
    version=$(node -p 'require("./package.json").version')
    printf '/**\n * Version number\n */\nexport const version = "%s";\n' "$version" > bindings/version.js
    node -e '
const fs = require("fs");
const version = process.argv[1];
const toml = fs.readFileSync("Cargo.toml", "utf8");
// the version key of the [workspace.package] section
const updated = toml.replace(/(\[workspace\.package\][^\[]*?\nversion = ")[^"]*(")/, `$1${version}$2`);
if (updated !== toml) fs.writeFileSync("Cargo.toml", updated);
for (const name of ["napi", "napi-musl", "wasm"]) {
    // the npm package and the jsr package of the extension
    for (const manifest of ["package.json", "jsr.json"]) {
        const file = `extensions/css-parser-${name}/${manifest}`;
        const json = JSON.parse(fs.readFileSync(file, "utf8"));
        if (json.version !== version) {
            json.version = version;
            fs.writeFileSync(file, JSON.stringify(json, null, 2) + "\n");
        }
    }
}
' "$version"
fi

# the javascript modules, with the layout of the typescript build, and the backend of the extension
assemble() {
    dist="extensions/css-parser-$1/dist"
    rm -rf "$dist"
    mkdir -p "$dist"
    cp -R bindings/. "$dist/"
    cp "extensions/css-parser-$1/backend.js" "$dist/"
    # the declarations (bindings/index.d.ts, see scripts/gen-types.js): the examples import the package
    sed -e "s#from '@tbela99/css-parser'#from '@tbela99/rust-css-parser-$1'#g" \
        -e "s#from \"@tbela99/css-parser\"#from \"@tbela99/rust-css-parser-$1\"#g" \
        bindings/index.d.ts > "$dist/index.d.ts"
    # appended to bindings/index.d.ts by scripts/gen-types.js
    rm -f "$dist/index.extra.d.ts"
    # npm and jsr publish the license of the package directory
    cp LICENSE.md "extensions/css-parser-$1/LICENSE.md"
}

# the rust sources of the N-API addon, published in the package (rust/) of an N-API extension (napi, napi-musl): the
# install script builds the addon from them on request (`node install.js --build`), or when the platform has no
# prebuilt addon. a cargo workspace of the library and the N-API crate
# (extensions/css-parser-napi), without the binaries and the tests of the library
stage_napi_sources() {
    rust=extensions/css-parser-$1/rust
    rm -rf "$rust"
    mkdir -p "$rust/crates/css-parser" "$rust/extensions/css-parser-napi"
    cp crates/css-parser/Cargo.toml crates/css-parser/build.rs "$rust/crates/css-parser/"
    cp -R crates/css-parser/src "$rust/crates/css-parser/"
    rm -rf "$rust/crates/css-parser/src/bin"
    cp -R extensions/css-parser-napi/Cargo.toml extensions/css-parser-napi/build.rs extensions/css-parser-napi/src \
        "$rust/extensions/css-parser-napi/"
    # the workspace manifest without the wasm extension
    node -e '
const fs = require("fs");
const toml = fs.readFileSync("Cargo.toml", "utf8")
    .replace(/members = \[[^\]]*\]/, `members = [\n    "crates/css-parser",\n    "extensions/css-parser-napi",\n]`)
    .replace(/\n# the data generators[^\n]*\nexclude = \[[^\]]*\]\n/, "\n");
fs.writeFileSync(process.argv[1], toml);
' "$rust/Cargo.toml"
    if [ -f Cargo.lock ]; then cp Cargo.lock "$rust/"; fi
    # the library reads its version from the package.json two directories above it (crates/css-parser/build.rs)
    printf '{\n  "version": "%s"\n}\n' "$version" > "$rust/package.json"
}

# cargo of the stable toolchain when rustup is installed, the cargo of the PATH otherwise (a client machine)
cargo() {
    if command -v rustup > /dev/null 2>&1; then
        rustup run stable cargo "$@"
    else
        command cargo "$@"
    fi
}

# rustc of the stable toolchain when rustup is installed, the rustc of the PATH otherwise
rustc() {
    if command -v rustup > /dev/null 2>&1; then
        rustup run stable rustc "$@"
    else
        command rustc "$@"
    fi
}

# an N-API package without the addon: napi or napi-musl
napi_package() {
    assemble "$1"
    # the N-API addon has no browser entry point
    rm -f "extensions/css-parser-$1/dist/web.js"
    # the install script (it downloads the prebuilt addon) is the one of css-parser-napi
    if [ "$1" != napi ]; then
        cp extensions/css-parser-napi/install.js "extensions/css-parser-$1/install.js"
    fi
    stage_napi_sources "$1"
}

# the name of the prebuilt addon of a rust target, css_parser.<platform>-<arch>[-<libc>].node, the name backend.js
# loads: process.platform, process.arch, and the libc on linux
addon_name() {
    case "$1" in
        x86_64-*) arch=x64 ;;
        aarch64-*) arch=arm64 ;;
        *) echo "napi-addon: unsupported architecture: $1" >&2; exit 1 ;;
    esac
    case "$1" in
        *-linux-gnu*) echo "css_parser.linux-$arch-gnu.node" ;;
        *-linux-musl*) echo "css_parser.linux-$arch-musl.node" ;;
        *-apple-darwin) echo "css_parser.darwin-$arch.node" ;;
        *-windows-msvc) echo "css_parser.win32-$arch.node" ;;
        *) echo "napi-addon: unsupported target: $1" >&2; exit 1 ;;
    esac
}

for target in $targets; do
    case "$target" in
        napi)
            # the library built by cargo: windows (git bash, msys2, cygwin), macOS, the other unix systems
            case "$(uname -s)" in
                MINGW* | MSYS* | CYGWIN* | Windows_NT) library=css_parser_napi.dll ;;
                Darwin) library=libcss_parser_napi.dylib ;;
                *) library=libcss_parser_napi.so ;;
            esac
            cargo build --release -p css-parser-napi
            napi_package napi
            cp "target/release/$library" extensions/css-parser-napi/dist/css_parser.node
            ;;
        napi-package)
            napi_package napi
            ;;
        napi-addon)
            # the prebuilt addon of the host, published in the N-API packages: target/addons/css_parser.<key>.node
            # (see addon_name). the glibc addon is built on the oldest glibc it supports (the CI builds it in
            # manylinux_2_28, the glibc that node 22 requires), the musl addon on a musl system
            host=$(rustc -vV | sed -n 's/^host: //p')
            name=$(addon_name "$host")
            flags=
            case "$host" in
                # a shared library: the musl C runtime is linked dynamically, like node
                *-musl) flags="-C target-feature=-crt-static" ;;
                # the C runtime is linked statically: the client machine may not have the Visual C++ runtime
                *-windows-msvc) flags="-C target-feature=+crt-static" ;;
            esac
            RUSTFLAGS="${RUSTFLAGS:-} $flags" CARGO_TARGET_DIR=target/napi-addon CARGO_PROFILE_RELEASE_STRIP=symbols \
                cargo build --release -p css-parser-napi
            case "$host" in
                *-windows-msvc) library=css_parser_napi.dll ;;
                *-apple-darwin) library=libcss_parser_napi.dylib ;;
                *) library=libcss_parser_napi.so ;;
            esac
            mkdir -p target/addons
            cp "target/napi-addon/release/$library" "target/addons/$name"
            echo "target/addons/$name"
            ;;
        napi-musl)
            # the addon links the musl libc of the system: it is built on a musl system (Alpine Linux)
            host=$(rustc -vV | sed -n 's/^host: //p')
            case "$host" in
                *-musl) ;;
                *) echo "napi-musl: the rust toolchain builds for $host, not for musl libc: build on a musl system (Alpine Linux), or use napi-musl-package" >&2; exit 1 ;;
            esac
            # the musl targets link the C runtime statically by default, which does not produce a shared library. a
            # target directory of its own: the flags of the other builds are not invalidated
            RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=-crt-static" CARGO_TARGET_DIR=target/napi-musl \
                cargo build --release -p css-parser-napi
            napi_package napi-musl
            cp target/napi-musl/release/libcss_parser_napi.so extensions/css-parser-napi-musl/dist/css_parser.node
            ;;
        napi-musl-package)
            napi_package napi-musl
            ;;
        wasm)
            if command -v rustup > /dev/null 2>&1 && ! rustup target list --installed --toolchain stable | grep -qx wasm32-unknown-unknown; then
                echo 'the WebAssembly target is missing: rustup target add --toolchain stable wasm32-unknown-unknown' >&2
                exit 1
            fi
            cargo build --release -p css-parser-wasm --target wasm32-unknown-unknown
            assemble wasm
            # the WASM module is optimized by wasm-opt: binaryen, a dev dependency (npm install), or the version of
            # package.json fetched by npx when the dev dependencies are not installed (a package installed from git)
            output=extensions/css-parser-wasm/dist/css_parser.wasm
            input=target/wasm32-unknown-unknown/release/css_parser_wasm.wasm
            if [ -x node_modules/.bin/wasm-opt ]; then
                node_modules/.bin/wasm-opt -O3 "$input" -o "$output"
            else
                binaryen=$(node -p 'require("./package.json").devDependencies.binaryen')
                npx --yes -p "binaryen@$binaryen" wasm-opt -O3 "$input" -o "$output"
            fi
            ;;
        *) echo "unknown extension: $target (napi, napi-package, napi-addon, napi-musl, napi-musl-package or wasm)" >&2; exit 1 ;;
    esac
done
