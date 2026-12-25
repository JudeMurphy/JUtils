#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
# Keep paths with spaces intact when forwarding individual flags to rustc.
sep=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="-C${sep}link-arg=-Wl,-no_adhoc_codesign${sep}--remap-path-prefix=$PWD=.${sep}--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
mkdir -p dist
for arch in aarch64 x86_64; do
    target="$arch-apple-darwin"
    cargo build --release --bin jutils --locked --target "$target"
    cp "${CARGO_TARGET_DIR:-target}/$target/release/jutils" "dist/jutils-$arch"
    python3 scripts/build_id.py "dist/jutils-$arch"
    codesign --force --sign - --timestamp=none --identifier local.jutils "dist/jutils-$arch"
done
cd dist
lipo -create jutils-aarch64 jutils-x86_64 -output jutils
lipo jutils -verify_arch arm64 x86_64
for bin in jutils jutils-aarch64 jutils-x86_64; do
    codesign --verify --strict --all-architectures "$bin"
done
shasum -a 256 jutils jutils-aarch64 jutils-x86_64 > SHA256SUMS
shasum -a 256 -c SHA256SUMS
./jutils --version
