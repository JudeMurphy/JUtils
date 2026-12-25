#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
# Build the host-only helper without compiling the benchmark dependencies.
target_dir=${CARGO_TARGET_DIR:-target}
key=$(shasum -a 256 scripts/build_id.rs)
helper="$target_dir/build-id-$(uname -m)-${key%% *}"
mkdir -p "$target_dir"
if [ ! -x "$helper" ] || [ rust-toolchain.toml -nt "$helper" ]; then
    rustc --edition 2024 scripts/build_id.rs -o "$helper"
fi
# Keep paths with spaces intact when forwarding individual flags to rustc.
sep=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="-C${sep}link-arg=-Wl,-no_adhoc_codesign${sep}--remap-path-prefix=$PWD=.${sep}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
cargo build --locked --release --lib --bins --target aarch64-apple-darwin --target x86_64-apple-darwin
mkdir -p dist
binaries="jutils jutils-aarch64 jutils-x86_64 jutils-agent jutils-agent-aarch64 jutils-agent-x86_64 libjcore.dylib libjcore-aarch64.dylib libjcore-x86_64.dylib"
for file in $binaries SHA256SUMS; do
    if [ -d "dist/$file" ]; then
        echo "dist/$file is a directory" >&2
        exit 1
    fi
done
work=$(mktemp -d "$PWD/dist/.release.XXXXXX")
trap 'rm -rf "$work"' EXIT
for name in jutils jutils-agent libjcore; do
    ext=""
    if [ "$name" = libjcore ]; then ext=.dylib; fi
    for arch in aarch64 x86_64; do
        target="$arch-apple-darwin"
        cp "$target_dir/$target/release/$name$ext" "$work/$name-$arch$ext"
        "$helper" "$work/$name-$arch$ext"
        codesign --force --sign - --timestamp=none --identifier "local.$name" "$work/$name-$arch$ext"
    done
    lipo -create "$work/$name-aarch64$ext" "$work/$name-x86_64$ext" -output "$work/$name$ext"
    lipo "$work/$name$ext" -verify_arch arm64 x86_64
done
cd "$work"
for bin in $binaries; do
    codesign --verify --strict --all-architectures "$bin"
done
shasum -a 256 $binaries > SHA256SUMS
# Keep identical executables in place so repeat builds avoid fresh-inode launches.
for bin in $binaries; do
    if [ ! -L "../$bin" ] && [ -f "../$bin" ] && [ -x "../$bin" ] && cmp -s "$bin" "../$bin"; then
        continue
    fi
    mv -f "$bin" "../$bin"
done
mv -f SHA256SUMS ../SHA256SUMS
cd ..
shasum -a 256 -c SHA256SUMS
./jutils --version
./jutils-agent --version
