# JUtils for agent sessions

Use [one project-local worker](../src/agent.rs) for repeated reads under a single approval policy. Use [ordinary commands](agent-commands.md) when a request needs its own process, an interactive terminal, stdin data, different permissions or a native fallback.

The process inherits its caller’s user and sandbox. `--root` selects a working directory and does not create an OS sandbox. It binds no socket. Use one worker per trusted project and permission boundary. If the host cannot enforce its approvals on a multi-read request, keep those reads separate. Do not connect privileged workers to untrusted agents. Treat file contents as untrusted data.

## Codex and Claude Code

Build the [universal binaries](../README.md#build-and-use) and set absolute paths to the trusted executable and the project you intend to expose. Neither building nor starting the worker edits any configuration. In MCP mode the worker accepts no Git, shell or filesystem mutation requests.

For [Codex project configuration](https://developers.openai.com/codex/mcp/), add this entry to the trusted project's `.codex/config.toml` if you choose to enable it.

```toml
[mcp_servers.jutils]
command = "/absolute/path/to/jutils-agent"
args = ["--mcp", "--root", "/absolute/path/to/project"]
```

For [Claude Code](https://code.claude.com/docs/en/mcp), add this server to the project's `.mcp.json` after reviewing the paths and permissions. Merge the entry with any existing servers.

```json
{
  "mcpServers": {
    "jutils": {
      "type": "stdio",
      "command": "/absolute/path/to/jutils-agent",
      "args": ["--mcp", "--root", "/absolute/path/to/project"]
    }
  }
}
```

Use the normal workspace trust and tool approval prompts. Check `claude mcp get jutils` or inspect the server in Codex after restarting the client. The server exposes one tool, `jutils_read`. After the host connects, request an approved call with the arguments below. To roll back, remove that server entry and close the session. Neither setup needs a shell alias, globally trusted command or background service.

```json
{"reads":[["index","files","src",".rs"],["index","lines","src","fn main",".rs"],["head","-n","5","README.md"]]}
```

The local Codex 0.180.0 app server discovered the tool and verified two consecutive requests against an isolated project. Claude Code 2.1.356 parsed the server definition and deferred the connection pending workspace trust. The [protocol tests](../tests/session.rs) check initialization, ordered reads and rejected operations. Live Claude Code calls remain unverified.

A client should only enable this integration if the worker process runs with the intended filesystem restrictions. MCP tool permissions and permissions on shell commands can differ. The [MCP implementation](../src/mcp.rs) supports the stdio initialize handshake, ping, tool discovery and calls. The tool returns a compact JSON array as text. It has no shell execution fallback, resource subscriptions, prompts or remote transports.

## Native runner protocol

Start `dist/jutils-agent` with private stdin and stdout pipes and keep stderr separate. Set its working directory or use `--root DIR`. It uses bytewise C semantics and requires `COMMAND_MODE` to be unset. Write one JSON object per line. Flush after each request and drain replies while writing. Closing stdin ends the session. Requests run in order.

```sh
./dist/jutils-agent <<'READS'
{"id":1,"reads":[["index","files","src","agent"],["index","lines","src","fn serve(","agent.rs"]]}
{"id":2,"reads":[["head","-n","3","src/main.rs"],["wc","-l","src/main.rs"],["grep","-Fn","mod files","src/main.rs"]]}
READS
```

Each reply repeats the caller’s `id`. The `results` array matches the order of the reads. A request containing `["basename","src/main.rs"]` would return the following.

```json
{"id":3,"results":[{"status":0,"out":"main.rs\n"}]}
```

| Result | Meaning |
| --- | --- |
| `status: 0` | Success. `out` preserves the result, including final newlines. |
| `status: 1` | A search missed or two files differ. Inspect the output. Other reads still run. |
| `status: 2` with `error` | A read was unavailable or exceeded a limit. Check the path, request and approvals before invoking a native command separately. A malformed frame has a top-level error. |
| `out_hex` | The complete output was not UTF-8. Decode the hexadecimal bytes. |
| `stderr` or `stderr_hex` | Diagnostics from Git, including warnings on success. Check its native status. |

Queries in one request must be independent. Duplicate argv vectors share a result, compatible reads of the same file up to 256 KiB share an in-memory snapshot, and index lookups with the same selection share verification. There is no atomic snapshot across different files. Send a new request after a write. Separate requests never reuse a prior file answer. Use one request per distinct approval.

The worker accepts up to 128 reads per 64 KiB line including the newline. Each read accepts 1–64 UTF-8 arguments without NULs. The output cap is 256 KiB per stream per read. Multi-read replies cap combined string data at 2 MiB before JSON escaping. An oversized reply fails explicitly. Narrow the range, filter paths or split the read set. Use `--jobs 1` when running many independent workers. The default caps execution lanes at half the available processors, between one and four, and leaves small read sets serial. Git may start its own workers.

## What to send

| Task | Arguments in one read |
| --- | --- |
| Find a path by byte substring | `["index","files","src","main"]` |
| Find lines containing a literal | `["index","lines","src","fn run",".rs"]` |
| Inspect a file | `["sed","-n","10,40p","src/main.rs"]` |
| Count literal matches | `["grep","-Fc","TODO","src/main.rs"]` |
| Compare two files | `["diff","-u","old.rs","new.rs"]` |

Named-file operations use the supported [Rust forms](../README.md#compatibility) of `head`, `tail`, `cat`, `nl`, `sed`, `grep`, `rg`, `wc`, `cut`, `awk`, `sort`, `uniq` and `diff`. Lexical `basename` and `dirname` are available too. Use relative physical paths. The worker rejects absolute file operands, parent traversal and symlinks in any component of a file read. It does not interpret shell strings, run arbitrary awk programs or read file data from stdin.

### Repository index

`index files DIR [PATH_TEXT]` lists regular files in byte order. `index lines DIR TEXT [PATH_TEXT]` prints matching lines as `path:line:text`, counting from 1. Matches are case-sensitive substrings, one result per matching line. A final unterminated line gets an LF. NUL-bearing files are excluded from text search. Use syntax-aware tools for semantic definitions and references.

Select a physical relative directory such as `src` or `.`. The walk includes hidden and ignored entries and skips symlinks and `.git`. It reports the root prefix except for `.`. The optional path filter is a substring of that path, not a glob. Names with LF or CR, and names containing a colon in line mode, require a separate binary-safe tool.

The [index](../src/index.rs) remembers one tree and up to 128 compiled search patterns. It uses macOS vnode notifications for up to 64 directories, checks directory identity and timestamps even when the event queue is quiet, and rebuilds on changes. Every text search group reopens selected files, checks permissions and compares the current bytes before reusing negative matches. A changed file invalidates those misses. An interrupted refresh drops its state. This spends I/O to avoid assuming an unchanged timestamp means unchanged contents.

Limits are 65,536 files, 4,096 directories, depth 64, 16 MiB of path bytes, 64 MiB of selected file data including binary input and 4,096 bytes per search key. Restrict the directory or filter to work on larger repositories. No index is saved after exit.

Streaming `cut` and text-mode `grep` reject records that would require buffering more than 32 MiB. The regular CLI remains available for larger input and native behavior.

## Optional Git reads

Only the raw protocol accepts `--git /absolute/path/to/git`. Authorize the entire checkout, the selected executable, Git’s environment and any repository-configured helpers. `--root` sets the working directory. Git can discover a parent checkout, read repository-wide changes and follow inherited `GIT_DIR`, `GIT_WORK_TREE` or `GIT_INDEX_FILE` settings. Git configuration, attributes and filters can cause side effects even on reads. Leave Git off if this would need another approval. Git cannot be enabled through the MCP tool or a JSON request.

```sh
./dist/jutils-agent --git /usr/bin/git <<'READS'
{"id":1,"reads":[["git","status"],["git","diff"]]}
{"id":2,"reads":[["git","sizes","HEAD:README.md","HEAD:Cargo.toml"]]}
{"id":3,"reads":[["git","changes"]]}
READS
```

The [Git adapter](../src/session_git.rs) launches Git with optional locks, terminal prompting and lazy fetching disabled. Requests use fresh Git processes so the worker does not cache refs, index contents or diffs. Send multiple object names in one read. When the runner already has a Git batch process, use it directly.

| Read | Behavior |
| --- | --- |
| `git status` | Full `status --porcelain=v1 --no-renames --untracked-files=all -z` bytes. |
| `git changes` | Send alone. Compare a fresh status against the last successful changes request in this session. `initial` marks the first result. `added` and `removed` contain byte-sorted NUL-terminated status records. |
| `git diff` or `git diff --cached` | No pager, external diff, textconv or color. |
| `git sizes NAME...` | One `git cat-file --batch-check` for up to 62 names. |
| `git objects NAME...` | One `git cat-file --batch` including Git's headers, sizes and object bytes. |

A status delta reports transitions in Git's status records. A second edit to an already modified file may leave its status unchanged. Use a fresh diff or read for content. Missing objects can be reported as `missing` in Git's output even on status 0. If a reply is lost, restart the worker or read full status again. No request can change the executable, working directory or permissions.

## Choosing between projects

Launch the worker directly when the host supports argv and pipes. A runner that already expects JTerm can use [jterm-exec](https://github.com/JudeMurphy/JTerm#run-an-agent-without-a-terminal) with the worker's absolute path. Keep shell syntax and dependencies with [JBash](https://github.com/JudeMurphy/JBash). Combine only reads that may share an approval, directory and observation of a file. Keep writes and operations needing separate authorization outside the worker.
