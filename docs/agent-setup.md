# Set up JUtils, JBash and JTerm

This page is for an AI agent whose user wants one of these tools or all of them, in whatever words, and for people who do it by hand. There is one installer for the three. JBash is built with JUtils, so they come together, with JTerm's job runner and without its [window](https://github.com/JudeMurphy/JTerm#get-the-mac-app).

They work on macOS 11 or later, on Apple silicon and Intel. **On any other system stop here and say so.**

## 1. Look

This gets the source of JUtils and shows what the Mac is missing, what would be installed and which settings files would change. It installs nothing.

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
if [ "$(uname)" != Darwin ]; then echo 'These tools only work on macOS.'
elif ! xcode-select -p; then echo 'First run xcode-select --install and confirm the window that opens.'
elif if [ -d "$dir" ]; then git -C "$dir" pull --ff-only; else git clone https://github.com/JudeMurphy/JUtils.git "$dir"; fi
then sh "$dir/scripts/install-agent-tools.sh" --plan; fi
```

Add `--project "/path/to/project"` to the last command when the user works in one project. It also connects the read-only MCP server to that folder and to no other.

| Missing | What it is |
| --- | --- |
| Xcode Command Line Tools | Apple's compiler, Git and Python. `xcode-select --install` opens a window that a person has to confirm |
| rustup | Brings the Rust compiler. The way to install it is on [rustup.rs](https://rustup.rs/), or `brew install rustup` |
| Space | 3 GB. The build takes 1 GB, the Rust compiler 0.7 GB |

The installer names everything that is missing at once and installs none of it. Ask the user before you do. Homebrew and ripgrep are not needed.

## 2. Ask, then install

Show the user the plan. When they agree:

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" --update --yes --project "/path/to/project"
```

- `--yes` stands for the user's yes to the settings files. Without it the installer asks at a terminal, and for an agent it leaves these files alone and says so.
- Leave out `--project` when there is no single project. Every command works in every folder without the MCP server.
- The build takes some minutes: two and a half on a busy Mac Studio with an M3 Ultra, with the packages there already, and more on a smaller Mac. Nothing is installed unless all of it was built. Run the same command again after a problem.
- It ends with a test of the installed programs.

| What it changes | Where |
| --- | --- |
| Five programs | `jutils`, `jutils-agent`, `jbash`, `jterm-jobs` and `jterm-exec` in `~/.local/bin`, `libjcore.dylib` in `~/.local/lib` |
| Three skills, as links | `~/.claude/skills` and `~/.agents/skills`, or `~/.codex/skills` if they are there already |
| After a yes: [a short rule](agent-rule.md) in a marked block | `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and `~/.gemini/GEMINI.md`, only for agents that are in use |
| After a yes: the MCP server of the named project | Claude Code's local settings for that project, and `.codex/config.toml` in the project |

It leaves the login shell, `PATH`, permissions and every other setting alone. `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are honored. The `.codex/config.toml` holds paths of this Mac, so keep it out of commits. Codex reads it once the user trusts the project.

**Other agents**, such as Cursor: put the text of [the rule](agent-rule.md) into the instructions that they read in every project. If they support MCP servers over stdio, register `~/.local/bin/jutils-agent` with the arguments `--mcp`, `--root` and the path of one project, all as absolute paths.

## 3. Start a new session

An agent reads skills, rules and MCP servers when it starts. Until then use the programs by their full path, such as `~/.local/bin/jutils`. In the new session the agent picks the right tool by itself. `claude mcp get jutils` or `codex mcp get jutils`, run in the project, shows the connection.

## Later

| You want to | Run `install-agent-tools.sh` with |
| --- | --- |
| Update all three | `--update` |
| Connect one more project | `--project DIR`, no new build |
| Test the installed programs | `--check` |
| Disconnect one project | `--undo --project DIR` |
| Remove programs, skills, rule and connections | `--undo`, which shows the list and asks first |

An installer from before 2027 does not know these options, and a very old one ignores them and installs. The `git pull` in step 1 brings the current one. The checkouts must be on a clean `main`. Stop on a conflict and keep local changes.

## If something is not right

- **`command not found`**: `~/.local/bin` is not on the `PATH` of the agent. Use the full path.
- **`rg` not found inside JBash**: plain `rg` needs ripgrep. `jutils rg` does not.
- **JCore is missing**: check the owner and the rights of `~/.local/lib/libjcore.dylib` and its folders. Never load a library that a project brings along.
- **Reads inside the shell are slow**: leave `COMMAND_MODE` unset or `unix2003`.
- **Old MCP tool descriptions**: reconnect the server or start a new session.
- **Git questions over MCP**: only a server started with `--trusted-git` answers them. Add that by hand, for a repository that the user trusts. The command `jutils git` needs no such server.
