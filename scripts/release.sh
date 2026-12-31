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
# KNOWN in src/collate.rs is a checksum of this table. With another one, sort and ls are right but slower.
case "$(shasum -a 256 /usr/share/locale/en_US.UTF-8/LC_COLLATE)" in
    a129940a7c64d4b46fb739dbc12c2f225f46e12953dbad9056e8b3fb93f4b936*) ;;
    *) echo "WARNING: this macOS has a new text order. Compare it with PLAIN in src/collate.rs, then change KNOWN." >&2 ;;
esac
mkdir -p dist
binaries="jutils jutils-aarch64 jutils-x86_64 jutils-agent jutils-agent-aarch64 jutils-agent-x86_64 libjcore.dylib libjcore-aarch64.dylib libjcore-x86_64.dylib"
for file in $binaries install SHA256SUMS; do
    if [ -d "dist/$file" ]; then
        echo "dist/$file is a directory" >&2
        exit 1
    fi
done
work=$(mktemp -d "$PWD/dist/.release.XXXXXX")
trap 'rm -rf "$work"' EXIT
for name in jutils jutils-agent libjcore install; do
    ext=""
    if [ "$name" = libjcore ]; then ext=.dylib; fi
    for arch in aarch64 x86_64; do
        target="$arch-apple-darwin"
        if [ "$name" = install ]; then
            rustc --edition 2024 --target "$target" -C opt-level=s -C strip=symbols \
                -C link-arg=-Wl,-no_adhoc_codesign --remap-path-prefix="$PWD=." \
                scripts/install.rs -o "$work/$name-$arch"
        else
            cp "$target_dir/$target/release/$name$ext" "$work/$name-$arch$ext"
        fi
        "$helper" "$work/$name-$arch$ext"
        # Read-only loader memory: a harder target, and about 34 page faults fewer per start. A library takes no entitlements.
        if [ "$name" = libjcore ]; then set --; else set -- --entitlements scripts/dyld-ro.plist; fi
        codesign --force --sign - --timestamp=none --identifier "local.$name" "$@" "$work/$name-$arch$ext"
    done
    lipo -create "$work/$name-aarch64$ext" "$work/$name-x86_64$ext" -output "$work/$name$ext"
    case "$(lipo -archs "$work/$name$ext")" in
        "arm64 x86_64"|"x86_64 arm64") ;;
        *) echo "Expected universal $name$ext" >&2; exit 1 ;;
    esac
    if [ "$name" = libjcore ]; then
        for arch in arm64 x86_64; do
            nm -arch "$arch" -gjU "$work/libjcore.dylib" > "$work/exports"
            for op in open read free close share; do
                grep -qx "_jcore_${op}_v1" "$work/exports"
            done
        done
        # Bind release identity into the installer, never read pins from its neighbours.
        pin() {
            hash=$(shasum -a 256 "$work/$1") || return 1
            printf '%s' "${hash%% *}"
        }
        CLI_DIGEST=$(pin jutils)
        AGENT_DIGEST=$(pin jutils-agent)
        CORE_DIGEST=$(pin libjcore.dylib)
        export CLI_DIGEST AGENT_DIGEST CORE_DIGEST
        rustc --edition 2024 --test scripts/install.rs -o "$work/test-install"
        (umask 0177 && cd "$work" && ./test-install)
    fi
done
binaries="$binaries install"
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
