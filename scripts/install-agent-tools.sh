#!/bin/sh
# Installs or updates JUtils, JBash and the JTerm helpers with their agent skills for the current user.
# Safe to run again. macOS only: on other systems agents use the normal tools.
set -eu
[ "$(uname -s)" = Darwin ] || { echo 'macOS only. Use the normal shell tools here.'; exit 0; }
xcode-select -p >/dev/null 2>&1 || { echo 'Missing: Xcode Command Line Tools. Run: xcode-select --install' >&2; exit 1; }
PATH="$HOME/.local/bin:${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"; export PATH
for tool in git cargo rustup; do
    command -v "$tool" >/dev/null || { echo "Missing: $tool. Install rustup from https://rustup.rs and run this again." >&2; exit 1; }
done
base="$HOME/.local/share/jude-tools"
bin="$HOME/.local/bin"
mkdir -p "$base" "$bin"
for repo in JUtils JBash JTerm; do
    if [ -d "$base/$repo/.git" ]; then
        git -C "$base/$repo" pull --quiet --ff-only
    else
        git clone --quiet "https://github.com/JudeMurphy/$repo.git" "$base/$repo"
    fi
done
# JBash builds against the JUtils checkout beside it.
for repo in JUtils JBash; do (cd "$base/$repo" && CARGO_TARGET_DIR=target cargo build --release --locked); done
(cd "$base/JTerm" && rustup target add aarch64-apple-darwin x86_64-apple-darwin && make agent jobs)
# Replace in one step, so a running agent never sees half a program.
for name in jutils jutils-agent; do
    cp "$base/JUtils/target/release/$name" "$bin/$name.new"
    mv -f "$bin/$name.new" "$bin/$name"
done
ln -sfn "$base/JBash/target/release/jbash" "$bin/jbash"
for name in jterm-jobs jterm-exec; do ln -sfn "$base/JTerm/.build/$name" "$bin/$name"; done
for home in "$HOME/.claude" "$HOME/.codex"; do
    [ -d "$home" ] || continue
    mkdir -p "$home/skills"
    ln -sfn "$base/JUtils/.agents/skills/jutils" "$home/skills/jutils"
    ln -sfn "$base/JBash/.agents/skills/jbash" "$home/skills/jbash"
    ln -sfn "$base/JTerm/.agents/skills/jterm" "$home/skills/jterm"
done
printf 'a\nb\n' | "$bin/jutils" grep -c b >/dev/null
[ "$("$bin/jbash" -c 'printf ok')" = ok ]
[ -x "$bin/jterm-jobs" ] && [ -x "$bin/jterm-exec" ]
echo "Installed in $bin: jutils, jutils-agent, jbash, jterm-jobs, jterm-exec"
