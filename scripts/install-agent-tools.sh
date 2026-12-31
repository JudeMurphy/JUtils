#!/bin/sh
# Build the three agent tools from trusted sibling checkouts on macOS.
set -eu
fail() { echo "$*" >&2; exit 1; }
case ${1-} in
    ''|--update|--check) ;;
    *) fail "Usage: $0 [--check | --update]" ;;
esac
[ "$#" -le 1 ] || fail "Usage: $0 [--check | --update]"
[ "$(uname -s)" = Darwin ] || fail 'Requires macOS. Use the native tools on this system.'
base="$HOME/.local/share/jude-tools"
bin="$HOME/.local/bin"
if [ "${1-}" = --check ]; then
    exec python3 -I "$(dirname "$0")/check-agent-tools.py"
fi

# dist/install always uses the account home. Never split an installation across homes.
[ "$(id -u)" -ne 0 ] && [ "$HOME" = "$(id -P | cut -d: -f9)" ] ||
    fail 'Use your normal account home without sudo.'
xcode-select -p >/dev/null 2>&1 || fail 'Install Xcode Command Line Tools with xcode-select --install.'
PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"; export PATH
for tool in git cargo rustup python3; do
    command -v "$tool" >/dev/null || fail "Missing $tool. Check the setup guide."
done
mkdir -p "$base" "$bin"
for repo in JUtils JBash JTerm; do
    dir="$base/$repo"
    url="https://github.com/JudeMurphy/$repo.git"
    if [ ! -e "$dir" ]; then
        git clone --quiet --branch main "$url" "$dir"
        continue
    fi
    [ -d "$dir/.git" ] && [ ! -L "$dir" ] || fail "Expected a checkout at $dir"
    origin=$(git -C "$dir" remote get-url origin)
    case ${origin%.git} in
        "https://github.com/JudeMurphy/$repo"|"git@github.com:JudeMurphy/$repo") ;;
        *) fail "Check the origin of $dir before installing." ;;
    esac
    changes=$(git -C "$dir" status --porcelain)
    [ -z "$changes" ] && [ "$(git -C "$dir" branch --show-current)" = main ] ||
        fail "Expected a clean main checkout at $dir. No changes were discarded."
done

# Use the shared agent skill directory on fresh Macs. Keep earlier Codex links in place.
codex=${CODEX_HOME:-$HOME/.agents}
if [ -z "${CODEX_HOME:-}" ] && [ -e "$HOME/.codex/skills/jutils" ]; then
    codex="$HOME/.codex"
fi
skills() {
    for home in "$codex" "${CLAUDE_CONFIG_DIR:-$HOME/.claude}"; do
        for repo in JBash JUtils JTerm; do
            name=$(printf '%s' "$repo" | tr '[:upper:]' '[:lower:]')
            src="$base/$repo/.agents/skills/$name"
            dest="$home/skills/$name"
            [ -f "$src/SKILL.md" ] || fail "Missing $src/SKILL.md"
            if [ -L "$dest" ] || [ -e "$dest" ]; then
                [ "$dest" -ef "$src" ] || fail "Preserving existing skill at $dest. Resolve the conflict first."
            elif [ "$1" = link ]; then
                mkdir -p "$home/skills"
                ln -s "$src" "$dest"
            fi
        done
    done
}
skills check
if [ "${1-}" = --update ]; then
    for repo in JUtils JBash JTerm; do
        git -C "$base/$repo" pull --ff-only origin main
    done
fi

# The release installer pins and verifies both commands and the JCore library.
(cd "$base/JUtils" && rustup target add aarch64-apple-darwin x86_64-apple-darwin && ./scripts/release.sh)
(cd "$base/JBash" && CARGO_TARGET_DIR=target cargo build --release --locked && rm -f target/jbash &&
    cp target/release/jbash target/jbash &&
    codesign --force --sign - --timestamp=none --identifier local.jbash --entitlements scripts/dyld-ro.plist target/jbash)
(cd "$base/JTerm" && rustup target add aarch64-apple-darwin x86_64-apple-darwin && make agent jobs)
(cd "$base/JUtils" && ./dist/install)
for src in "$base/JBash/target/jbash" "$base/JTerm/.build/jterm-jobs" "$base/JTerm/.build/jterm-exec"; do
    dest="$bin/${src##*/}"
    [ ! -d "$dest" ] || fail "Unexpected directory at $dest"
    [ "$src" -ef "$dest" ] || /usr/bin/install -SC -m 700 "$src" "$dest"
done
skills link
exec python3 -I "$base/JUtils/scripts/check-agent-tools.py"
