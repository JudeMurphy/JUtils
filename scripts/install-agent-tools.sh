#!/bin/sh
# Set up JUtils, JBash and JTerm's job runner for the agents of this account, from trusted sibling checkouts on macOS.
set -eu
usage="Usage: $0 [--plan | --check | --undo] [--update] [--project DIR] [--yes]
  (nothing)      build and install the programs, link their skills, then ask before any settings file of an agent changes
  --plan         only show what is missing, what would be installed and which files would change
  --project DIR  also connect the read-only MCP server to this one project
  --yes          change the settings files without asking. Only after the person has seen the plan and agreed
  --update       bring the three checkouts up to date first
  --check        test the installed programs
  --undo         remove programs, skill links and settings again. With --project only the connection of that project"
fail() { echo "$*" >&2; exit 1; }
mode=install update='' yes='' project=''
while [ "$#" -gt 0 ]; do
    case $1 in
        --plan|--check|--undo) [ "$mode" = install ] || fail "$usage"; mode=${1#--} ;;
        --update) update=1 ;;
        --yes) yes=1 ;;
        --project) [ "$#" -ge 2 ] && [ -n "$2" ] || fail "$usage"; project=$2; shift ;;
        -h|--help) echo "$usage"; exit ;;
        *) fail "$usage" ;;
    esac
    shift
done
[ "$(uname -s)" = Darwin ] || fail 'JUtils, JBash and JTerm only work on macOS. Nothing was changed. Use the usual tools of this system.'
here=$(cd "$(dirname "$0")" && pwd -P)
base="$HOME/.local/share/jude-tools"
bin="$HOME/.local/bin"
connect() { # MODE: the settings files of the agents
    if [ -n "$project" ]; then set -- "$1" --project "$project"; fi
    python3 -IB "$here/connect-agent-tools.py" "$@"
}
if [ "$mode" = check ]; then
    python3 -IB "$here/check-agent-tools.py"
    exec python3 -IB "$here/connect-agent-tools.py" plan
fi

# Name everything that is missing at once, before anything is downloaded or changed.
missing=''
need() { missing="$missing
- $1"; }
PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH:/opt/homebrew/opt/rustup/bin:/usr/local/opt/rustup/bin"; export PATH
# dist/install always uses the account home. Never split an installation across homes.
[ "$(id -u)" -ne 0 ] && [ "$HOME" = "$(id -P | cut -d: -f9)" ] || need 'Your normal account with its own home folder, without sudo.'
version=$(sw_vers -productVersion)
[ "${version%%.*}" -ge 11 ] || need "macOS 11 or later. This Mac has $version."
# Without the command line tools, git and python3 are stubs that open a window.
if xcode-select -p >/dev/null 2>&1; then
    command -v git >/dev/null || need 'git. It comes with the Xcode Command Line Tools: xcode-select --install'
    python3 -IBc 'import sys; sys.exit(sys.version_info < (3, 9))' 2>/dev/null ||
        need 'Python 3.9 or later. It comes with current Xcode Command Line Tools, or from https://www.python.org.'
else
    need 'Xcode Command Line Tools: xcode-select --install. A window of macOS opens, and the person at the Mac confirms it there.'
fi
if [ "$mode" != undo ]; then
    command -v rustup >/dev/null && command -v cargo >/dev/null ||
        need 'rustup, which brings the Rust compiler. Follow https://rustup.rs, or with Homebrew: brew install rustup'
    [ "$(df -Pk "$HOME" | awk 'END {print $4}')" -ge 3000000 ] || need '3 GB of free space for the build.'
fi
if [ -n "$missing" ]; then
    echo "Missing on this Mac:$missing
Nothing was changed. Ask the person before you install any of it, then run this again." >&2
    exit 1
fi

confirm() { # QUESTION
    [ -z "$yes" ] || return 0
    if [ ! -t 0 ]; then
        echo "These changes wait for a yes. Show them to the person. When they agree, run the same command with --yes."
        return 1
    fi
    printf '%s [y/N] ' "$1"
    read -r answer
    case $answer in y|Y|yes|Yes) ;; *) echo 'Left as it was.'; return 1 ;; esac
}

# Use the shared agent skill directory on fresh Macs. Keep earlier Codex links in place.
codex=${CODEX_HOME:-$HOME/.agents}
if [ -z "${CODEX_HOME:-}" ] && [ -e "$HOME/.codex/skills/jutils" ]; then
    codex="$HOME/.codex"
fi
skills() { # check | link | unlink
    for home in "$codex" "${CLAUDE_CONFIG_DIR:-$HOME/.claude}"; do
        for repo in JBash JUtils JTerm; do
            name=$(printf '%s' "$repo" | tr '[:upper:]' '[:lower:]')
            src="$base/$repo/.agents/skills/$name"
            dest="$home/skills/$name"
            if [ "$1" = unlink ]; then
                if [ -L "$dest" ] && [ "$dest" -ef "$src" ]; then rm "$dest"; fi
                continue
            fi
            if [ -L "$dest" ] || [ -e "$dest" ]; then
                [ "$dest" -ef "$src" ] || fail "Preserving existing skill at $dest. Resolve the conflict first."
            elif [ "$1" = link ]; then
                [ -f "$src/SKILL.md" ] || fail "Missing $src/SKILL.md"
                mkdir -p "$home/skills"
                ln -s "$src" "$dest"
            fi
        done
    done
}

if [ "$mode" = undo ]; then
    if [ -z "$yes" ]; then
        connect plan-undo
        [ -n "$project" ] || echo "- Remove the links of the three skills, and the programs from $bin and $HOME/.local/lib"
    fi
    confirm 'Remove this?' || exit 0
    connect undo
    [ -z "$project" ] || exit 0
    skills unlink
    for src in "$base/JUtils/dist/jutils" "$base/JUtils/dist/jutils-agent" "$base/JUtils/dist/libjcore.dylib" \
        "$base/JBash/target/jbash" "$base/JTerm/.build/jterm-jobs" "$base/JTerm/.build/jterm-exec"; do
        dest="$bin/${src##*/}"
        case $dest in *.dylib) dest="$HOME/.local/lib/${src##*/}" ;; esac
        [ -e "$dest" ] || continue
        if cmp -s "$src" "$dest"; then rm "$dest"; else echo "$dest is not the program of this checkout and stays."; fi
    done
    rm -f "$base/.installed"
    echo "Done. The checkouts stay in $base. Delete that folder if you no longer want them."
    exit
fi
if [ "$mode" = plan ]; then
    skills check
    settings=$(connect plan)
    echo "This Mac has everything that the setup needs. It would do this:
- Get or reuse the source of JUtils, JBash and JTerm from https://github.com/JudeMurphy in $base
- Download the Rust version named in rust-toolchain.toml and the locked packages from crates.io, if they are not here yet
- Build them, which takes some minutes, and put jutils, jutils-agent, jbash, jterm-jobs and jterm-exec into $bin and libjcore.dylib into $HOME/.local/lib
- Link the skills jutils, jbash and jterm into $codex/skills and ${CLAUDE_CONFIG_DIR:-$HOME/.claude}/skills
Settings files, changed only after a yes:
$settings

Nothing was changed. Show this to the person. To install, run the same command without --plan, and with --yes when they agree to the settings too."
    exit
fi
connect plan >/dev/null # Stops here, before the build, when a settings file cannot be changed.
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

skills check
if [ -n "$update" ]; then
    for repo in JUtils JBash JTerm; do
        git -C "$base/$repo" pull --ff-only origin main
    done
fi

# A second project or a new settings file needs no second build.
revision=$(uname -m; for repo in JUtils JBash JTerm; do git -C "$base/$repo" rev-parse HEAD; done)
current() {
    for name in jutils jutils-agent jbash jterm-jobs jterm-exec; do [ -x "$bin/$name" ] || return 1; done
    [ -f "$HOME/.local/lib/libjcore.dylib" ] && [ "$(cat "$base/.installed" 2>/dev/null)" = "$revision" ]
}
if current; then
    echo 'The programs are up to date.'
else
    # The release installer pins and verifies both commands and the JCore library.
    (cd "$base/JUtils" && rustup target add aarch64-apple-darwin x86_64-apple-darwin && ./scripts/release.sh) &&
    (cd "$base/JBash" && CARGO_TARGET_DIR=target cargo build --release --locked && rm -f target/jbash &&
        cp target/release/jbash target/jbash &&
        codesign --force --sign - --timestamp=none --identifier local.jbash --entitlements scripts/dyld-ro.plist target/jbash) &&
    (cd "$base/JTerm" && rustup target add aarch64-apple-darwin x86_64-apple-darwin && make agent jobs) ||
        fail 'The build stopped. No program was installed or replaced. Once the cause above is gone, run the same command again.'
    (cd "$base/JUtils" && ./dist/install)
    for src in "$base/JBash/target/jbash" "$base/JTerm/.build/jterm-jobs" "$base/JTerm/.build/jterm-exec"; do
        dest="$bin/${src##*/}"
        [ ! -d "$dest" ] || fail "Unexpected directory at $dest"
        [ "$src" -ef "$dest" ] || /usr/bin/install -SC -m 700 "$src" "$dest"
    done
    printf '%s\n' "$revision" > "$base/.installed"
fi
skills link
python3 -IB "$base/JUtils/scripts/check-agent-tools.py"
pending=0
connect pending || pending=$?
case $pending in
    0) ;;
    3) echo 'The settings files of your agents need no change.'; exit ;;
    *) exit "$pending" ;;
esac
[ -n "$yes" ] || connect plan
if confirm 'Change these files?'; then
    connect apply
    echo 'Start a new session of the agent. It reads skills, rules and MCP servers when it starts.'
fi
