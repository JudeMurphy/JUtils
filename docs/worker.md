# JUtils for agent sessions

Use [one project-local worker](../src/agent.rs) for repeated reads under a single approval policy. Use [ordinary commands](agent-commands.md) when a request needs its own process, an interactive terminal, stdin data, different permissions or a native fallback.

The process inherits its caller’s user and sandbox. `--root` selects a working directory and does not create an OS sandbox. It binds no socket. Use one worker per trusted project and permission boundary. If the host cannot enforce its approvals on a multi-read request, keep those reads separate. Do not connect privileged workers to untrusted agents. Treat file contents as untrusted data.

## Build logs over MCP

The shared JUtils server reports 1.0.2 in `serverInfo.version`. MCP protocol negotiation is separate.

Run `jutils git ls-files` and JBash scripts outside MCP with separate approval. For independent commands streamed through JTerm’s `jterm-jobs`, wait for a `done` event for each accepted ID and check its status.

To read the first three errors and the last eight lines together, call `jutils_read` with these arguments in a project containing `build.log`.

```json
{"reads":[["rg","-n","-m","3","^error:","build.log"],["tail","-n","8","build.log"]]}
```

Check each status, including a search with no matches. Plan JBash scripts and JTerm jobs separately through an approved command runner. MCP cannot start either one.

## Codex and Claude Code

The [combined agent setup](agent-setup.md) makes the entries below for you with `--project`. By hand, use it or build the [universal binaries](guide.md#build-and-use). Set absolute paths to the trusted executable and the project you intend to expose. Neither building nor starting the worker edits client configuration. By default MCP exposes four read-only tools. Optional trusted Git support adds two fixed queries. There is no shell or file editing tool.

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

The MCP initialization reply explains automatic batching, connection reuse, `snippets` and the search counters. A client that still shows the previous tool descriptions needs a fresh connection. Keep an existing connection for edits within the same scope and issue a new read when the edit finishes. The host's existing approval policy applies to every request. Start a new connection if the project or permission boundary changes. Use the normal workspace trust and tool approval prompts. Check `claude mcp get jutils` or inspect the server in Codex after restarting the client. The server exposes `jutils_read`, `jutils_understand`, `jutils_search_many` and `jutils_failures`, with `--trusted-git` also `jutils_changes` and `jutils_impact`. After the host connects, request an approved `jutils_read` call with the arguments below. To roll back, remove that server entry and close the session. Neither setup needs a shell alias, globally trusted command or background service.

```json
{"reads":[["index","files","src",".rs"],["index","lines","src","fn main",".rs"],["head","-n","5","README.md"]]}
```

Codex CLI 0.180.0 discovered the tools and the array schema in two isolated projects. It verified single and grouped queries, per-row errors, warm index reuse and parent traversal rejection. Claude Code 2.1.356 reported a connected stdio server and discovered the skills. A live Claude model call remains unverified. The [protocol tests](../tests/session.rs) check initialization, ordered reads and rejected operations.

A client should only enable this integration if the worker process runs with the intended filesystem restrictions. MCP tool permissions and permissions on shell commands can differ. The [MCP implementation](../src/mcp.rs) supports the stdio initialize handshake, ping, tool discovery and calls. `jutils_read` and `jutils_understand` return JSON as text on success, the other tools plain text. `jutils_understand` returns one context object for a string query. An array query and `jutils_read` both return ordered rows. Check for a JSON-RPC error first. For a tool error, inspect the text. A failed single query can return a plain diagnostic. A batch with `isError: true` can still contain successful rows. The server has no shell execution fallback, resource subscriptions, prompts or remote transports.

## Native runner protocol

Start `dist/jutils-agent` with private stdin and stdout pipes and keep stderr separate. Set its working directory or use `--root DIR`. It uses bytewise C semantics and requires `COMMAND_MODE` to be unset or `unix2003`. Write one JSON object per line. Flush after each request and drain replies while writing. Closing stdin ends the session. Requests run in order.

```sh
./dist/jutils-agent <<'READS'
{"id":1,"reads":[["index","files","src","agent"],["index","lines","src","fn serve(","agent.rs"]]}
{"id":2,"reads":[["head","-n","3","src/main.rs"],["wc","-l","src/main.rs"],["grep","-Fn","mod files","src/main.rs"]]}
READS
```

Use a string or signed or unsigned 64-bit integer for `id`. Larger numbers can lose precision in JSON clients, so prefer strings. Each valid reply repeats the caller’s `id`. The `results` array matches the order of the reads. A request containing `["basename","src/main.rs"]` would return the following.

```json
{"id":3,"results":[{"status":0,"out":"main.rs\n"}]}
```

| Result | Meaning |
| --- | --- |
| `status: 0` | Success. `out` preserves the result, including final newlines. |
| `status: 1` | A search missed or two files differ. Inspect the output. Other reads still run. |
| `status: 2` with `error` | A read was unavailable or exceeded a limit. Check the path, request and approvals before invoking a native command separately. A malformed frame has a top-level error. |
| `context` | Structured syntax results from `understand` or `git impact`. |
| `out_hex` | The complete output was not UTF-8. Decode the hexadecimal bytes. |
| `stderr` or `stderr_hex` | Diagnostics from Git, including warnings on success. Check its native status. |

Queries in one request must be independent. Duplicate argv vectors share a result, compatible reads of the same file up to 256 KiB share an in-memory snapshot, and index lookups with the same selection share verification. There is no atomic snapshot across different files. Send a new request after a write. In one approved worker or MCP connection, up to four adjacent single reads already buffered together can share that work. No timer delays the first request. Partial frames, explicit batches, protocol messages and stateful operations end the group. Each reply keeps its own ID, status and error. Wait for any write to finish before sending a dependent read. Open a separate connection for a different project or permission scope.

The worker accepts up to 128 reads per 64 KiB line including the newline. Each read accepts 1–64 UTF-8 arguments without NULs, except `index many` which accepts up to 515. The output cap is 256 KiB per stream per read. Multi-read replies cap combined string data at 2 MiB before JSON escaping. An oversized reply fails explicitly. Narrow the range, filter paths or split the read set. Use `--jobs 1` when running many independent workers. The default caps execution lanes at half the available processors, between one and four, and leaves small read sets serial. Git may start its own workers.

## What to send

| Task | Arguments in one read |
| --- | --- |
| Find a path by byte substring | `["index","files","src","main"]` |
| Find lines containing a literal | `["index","lines","src","fn run",".rs"]` |
| Search for any of several literals | `["index","many","src","fn run","fn check"]` |
| Locate syntax and tests | `["understand","src","parse_config"]` |
| Inspect a file | `["sed","-n","10,40p","src/main.rs"]` |
| Read two sections in one pass | `["sed","-n","1,3p;20,22p","build.log"]` |
| Read from one match to another | `["sed","-n","/^fn main/,/^}/p","src/main.rs"]` |
| Count literal matches | `["grep","-Fc","TODO","src/main.rs"]` |
| First five literal hits | `["rg","-nF","-m","5","TODO","src/main.rs"]` |
| First five errors or warnings | `["rg","-n","-m","5","error\|warning","build.log"]` |
| Compare two files | `["diff","-u","old.rs","new.rs"]` |

For one file, use `-F` without numbers or `-nF` or `-Fn` with them. For patterns such as `error|warning` or `^warning`, use `-n` with numbers or `-N` without them. The worker rejects unsupported expressions without running another program. Follow the flag with `"-m"` and a decimal limit from 1 through 2147483647, then a nonempty ASCII literal or pattern (up to 128 bytes) and path. The limit counts matching lines, including an unterminated final line. A miss returns status 1 and empty output. The reader checks the remaining input even after reaching the limit. A later NUL, a record over 32 MiB or a reply over 256 KiB fails the read without partial output. The same syntax works in JBash session reads and JTerm read jobs with a matching JCore library.

To keep up to 200 bytes of each numbered hit, use `["preview","rg","200","-n","-m","5","error|warning","log"]`. For the last five hits in file order, use `["preview","rg","200","-n","tail","5","error|warning","log"]`. The tail limit is 1 to 128. On files of at least 16 MiB, the reader checks up to 8 MiB near EOF for complete matches. With enough hits there it can skip earlier matching. It still validates the file through EOF and counts lines for `-n`. Omit the count and its selector for all matches. The number and colon count toward the width. With `-N` the whole width is available for text. Every returned hit ends in a newline, even for an unterminated input line. Only the retained output counts against the 256 KiB limit. A partial UTF-8 character can give `out_hex`. Use the same positive decimal syntax for the width and optional count, without leading zeros.

For long records, request a byte preview in `jutils_read`, a worker or JCore.

```json
{"reads":[["preview","head","3","80","build.log"],["preview","tail","5","200","build.log"]]}
```

Each read takes an end of the file, a line count, a byte limit per line and one physical relative path. Supply both counts as positive decimal strings through 2147483647 without leading zeros. The worker applies the 256 KiB reply limit to the selected bytes including line endings. An oversized result returns status 2 with no partial data. The preview uses the same file checks as `head` and `tail`, and runs no programs.

The result matches a C-locale `head` or `tail` piped to macOS `cut -c1-N`. A final line without a newline gets one only if it reaches the requested width. A byte boundary can split a UTF-8 character. Decode `out_hex` for non-UTF-8 results. To keep the complete input lines, request `head` or `tail` directly.

Named-file operations use the supported [Rust forms](guide.md#compatibility) of `head`, `tail`, `cat`, `nl`, `sed`, `grep`, `rg`, `wc`, `cut`, `awk`, `sort`, `uniq` and `diff`. Lexical `basename` and `dirname` are available too. Use relative physical paths. The worker rejects absolute file operands, parent traversal and symlinks in any component of a file read. It does not interpret shell strings, run arbitrary awk programs or read file data from stdin.

### Repository index

`index files DIR [PATH_TEXT]` lists regular files in byte order. `index lines DIR TEXT [PATH_TEXT]` prints matching lines as `path:line:text`, counting from 1. Matches are case-sensitive substrings, one result per matching line. A final unterminated line gets an LF. NUL-bearing files are excluded from text search. Use syntax-aware tools for semantic definitions and references.

Select a physical relative directory such as `src` or `.`. The walk includes hidden and ignored entries and skips symlinks and `.git`. It reports the root prefix except for `.`. The optional path filter is a substring of that path, not a glob. Names with LF or CR, and names containing a colon in line mode, require a separate binary-safe tool.

`index many DIR TEXT...` accepts 1–512 nonempty single-line literals, up to 64 KiB combined within the frame limit. A single Aho–Corasick automaton searches for all of them, emitting each matching line once in file order. Use separate `index lines` reads when each pattern needs its own status. For project exclusions use `jutils search-many --root DIR -- TEXT...` or MCP `jutils_search_many`. Raw index many retains the original physical-tree semantics.

The MCP server also accepts `jutils_failures` with a physical relative `path` for test logs. A trusted Git launch exposes `jutils_changes` in addition to `jutils_impact`. Multi-file read fallback uses fixed native utilities on validated open files. Never submit secret files or unapproved logs.

The [index](../src/index.rs) remembers one literal search tree, the latest multi-pattern automaton and up to 128 individual compiled search patterns. The worker checks directory identity and timestamps on every request and rebuilds on changes. With a descriptor limit of at least 1,024, it also uses macOS vnode notifications for up to 64 directories per index. At lower limits, the optional watchers stay off to leave descriptors available for pipes and files. Every text search group reopens selected files, checks permissions and compares the current bytes before reusing negative matches. A changed file invalidates those misses. An interrupted refresh drops its state. This spends I/O to avoid assuming an unchanged timestamp means unchanged contents.

Limits are 65,536 files, 4,096 directories, depth 64, 16 MiB of path bytes, 64 MiB of selected file data including binary input and 4,096 bytes per search key. Restrict the directory or filter to work on larger repositories. No index is saved after exit.

For several numeric ranges in one text file, put up to 128 print commands in one `sed -n` script. The reader can scan past 32 MiB, retaining only selected bytes from large files. It prints overlapping lines repeatedly in file order. Keep individual records and selected input within 32 MiB and the reply within 256 KiB. A later NUL can cancel the fast path before any output.

Streaming `cut` and text-mode `grep` reject records that would require buffering more than 32 MiB. The regular CLI remains available for larger input and native behavior.

## Code context

Call `jutils_understand` with `{"root":"src","query":"payment processing"}` or send `["understand","src","payment processing"]` in a read set. The CLI equivalent is `jutils understand --root src "payment processing"`. For independent lookups under one root, pass an array of 1–128 strings to `jutils_understand`. Each string is a separate query. The optional `full` flag applies to all of them.

```json
{"root":"src","query":["context_row","with_sources","valid_id"]}
```

An array always produces rows, even with one element. Duplicates preserve their positions. Inspect each `status` and its `context` or `error`. The 64 KiB request and 2 MiB combined reply budgets also apply here. After updating the binary, reconnect the client to refresh tool discovery. If `tools/list` advertises only a string query, use `jutils_read`. It also supports different roots, mixed file reads and per-query full excerpts.

```json
{"reads":[["understand","src","context_row"],["understand","src","with_sources"],["understand","src","valid_id","full"]]}
```

The worker verifies the selected files once per root in that request. Each query keeps its own ordered result and size limit. `index.parsed` counts new parses on the first answered query. Reissue the call after edits. JSON paths can include colons and newlines. Plain line searches reject ambiguous delimiters.

Start with a symbol name. The `snippets` array samples up to four definitions, four callers and four test sites within 12 KiB. Each entry includes the file, hit line, first line, role, test flag and up to two lines on each side. The excerpt comes from the same bytes as the syntax tree. Check `clipped` on long lines. An exact declaration name wins. Otherwise up to 32 case-insensitive keyword fragments must all occur in a declaration name. A simple suffix rule handles words such as “processing”. The query limit is 4,096 UTF-8 bytes.

[Tree-sitter](../src/symbols.rs) parses Rust, Python, JavaScript, JSX, TypeScript and TSX. The syntax index skips symlinks, NUL-bearing files and directories named `.git`, `target`, `node_modules`, `.build`, `__pycache__`, `.venv`, `graphify-out`, `.next` or `dist` below the selected root. Project queries apply nested .gitignore rules themselves. Rules with `**`, a backslash or a negated class, and projects that hold another repository, go to system Git with an empty temporary index isolated from repository configuration. They exclude generated, minified, build and secret paths. Files over 2 MiB and folders such as `vendor` or `build` that the project does not ignore itself appear in index.skipped or on line 0 of search-many. Such a folder can be the root, and the rules of the project still count there. The last line 0 of search-many counts every skipped file by reason. On trees above 128 source files, matches get a bounded 192 KiB syntax pass. Check literal_lines for direct matches including unparsed Vue, Swift and Kotlin, index.literal_only for partial coverage and changed_symbol_lines for changed declarations. Literal sites include comments and strings. On each query the worker asks macOS for the change count, identity and times of every folder, rule file and source file, without opening them. It lists the paths again if a folder or a rule has changed, and opens each changed file through a fresh physical open to compare its bytes. macOS raises the count with every change of the data, and it is 0 while a program has the file mapped to write. Without a count, on disks other than APFS and for a listing made by Git, the worker lists, opens and compares every time. On large searches it starts reader threads lazily, reuses them and joins them when the session closes. Symbol queries keep file data and results for their latest root and terms, up to a 1,024th of the memory of the Mac and between 32 and 256 MiB. `jutils_search_many` keeps nothing itself, but takes unchanged files from what the last symbol query of the session has kept. For different terms, a per-file trigram filter can rule out impossible matches in unchanged files up to 128 KiB. Possible matches always go through exact search. A cold or evicted entry requires a scan. `index.reused` counts verified results and proven misses, `index.rescanned` counts new text scans, and `index.parsed` counts new parses. Each source must fit 2 MiB, with 64 MiB for selected input and a 32 MiB symbol budget. Path and traversal limits above apply.

- Check `definitions`, `references`, `callers`, `dependencies`, `callees`, `imports`, `impacted` and `tests`. `callees` contains matching direct function definitions, deduplicated by declaration, within a separate 4 KiB compact budget. Lines start at 1. Byte offsets start at 0.
- Check `parse_errors`, `index.binary_skipped`, `truncated`, `omitted` and each excerpt’s `clipped` flag. Compact excerpts stop at a UTF-8 boundary within 1,024 bytes. For full results set `"full":true`, append `"full"` after the query in a read, or use CLI `--full`. Oversized full replies fail explicitly at 256 KiB.
- These are syntax matches. Same-name functions can collide. Aliases, macros, dynamic dispatch and generated code can hide connections. Candidate tests follow names through up to four levels and use paths and test syntax. Check the actual source, then run the required suite. Never use an empty list as proof that a change is safe.

## Optional Git reads

The raw worker, `jutils impact` and `jutils understand` accept `--git /absolute/path/to/git`. Authorize the entire checkout, the selected executable, Git’s environment and any repository-configured helpers. `--root` sets the working directory. Git can discover a parent checkout, read repository-wide changes and follow inherited `GIT_DIR`, `GIT_WORK_TREE` or `GIT_INDEX_FILE` settings. Git configuration, attributes and filters can cause side effects even on reads. Leave Git off if this would need another approval. Only a trusted server launch with --mcp --trusted-git enables the dedicated jutils_impact tool with system Git. A JSON request cannot enable Git. jutils_search_many accepts root and terms. The CLI impact command defaults to system Git.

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
| `git impact DIR [QUERY [full]]` | Combine fresh changes against `HEAD` and non-ignored untracked paths with syntax and test candidates. Pass an empty query to request full impact alone. |
| `git sizes NAME...` | One `git cat-file --batch-check` for up to 62 names. |
| `git objects NAME...` | One `git cat-file --batch` including Git's headers, sizes and object bytes. A private file is refused by its path, not by its object id: `HEAD:` lists the ids of a folder. |

Run `jutils impact --root src --git /usr/bin/git` for a trusted checkout with a commit. `changes` records paths and change kinds. Ranges refer to the working copy. A deletion anchors to adjacent lines, `[0,0]` marks a removed file and empty ranges select a whole file. Renames appear as deletion and addition. Inspect `git_stderr` for warnings. Git and file reads can race with edits. Inspect the actual diff before acting. A missing `HEAD`, unresolved merge, malformed patch or excessive output requires separate Git inspection.

Type changes use the added side of Git’s patch. Unresolved entries within the selected scope stop impact analysis. The impact command requests zero inter-hunk context to keep separate edits distinct.

A status delta reports transitions in Git's status records. A second edit to an already modified file may leave its status unchanged. Use a fresh diff or read for content. Missing objects can be reported as `missing` in Git's output even on status 0. If a reply is lost, restart the worker or read full status again. No request can change the executable, working directory or permissions.

## Embed JCore

The [C header](../include/jcore.h) describes the Rust library in `dist/libjcore.dylib`. Load only an explicitly approved absolute path. A dylib executes with the host's full privileges. Open a handle in the approved working directory. Send NUL-terminated UTF-8 JSON requests in the raw format above to `jcore_read_v1` and release each result with `jcore_free_v1`. Close each handle once. Check null returns and every response status. No Git or subprocess fallback is available.

`jcore_share_v1` copies an idle handle for a second caller with the same permissions, sandbox, working directory and approvals. Handles have separate output buffers and share validated indexes inside one process. Calls on the same handle must be serial. Keep process cwd, environment and credentials fixed. A changed directory identity fails closed. Close and reopen handles when changing projects. There is no cross-process service or disk cache. Use the regular worker for isolation.

## Large replies

The stdio writer streams JSON through a 64 KiB buffer. In [five paired runs](../bench/m4-session-memory.csv) on an M4 MacBook Air with macOS 26.6.2, median maximum RSS for the raw protocol fell from 19.72 MiB at `29aa256` to 4.75 MiB. This stress case repeats a 256 KiB NUL file eight times. The 2 MiB of payload expands to about 12 MiB of JSON. Both builds emitted the same SHA-256 digest of `f28d9accbc40d7ea8a6e3ea85ae1be211c81bdd64b1175a1f23439ba9e7c1572`.

Use each [universal build](guide.md#build-and-use) in turn and alternate the order across five pairs. Read the maximum resident set size in bytes from macOS `time`.

```sh
mkdir -p target/reply-test
/usr/bin/head -c 262144 /dev/zero >target/reply-test/zeros
jq -nc '{id:1,reads:[range(0;8)|["cat","zeros"]]}' >target/reply-test/input
(cd target/reply-test && /usr/bin/time -l ../../dist/jutils-agent < input >/dev/null)
(cd target/reply-test && ../../dist/jutils-agent < input | shasum -a 256)
```

### MCP memory check

MCP carries the results as JSON text inside a JSON-RPC reply. The server now moves that text into the response without copying it at each layer. With the same eight reads and the same M4, [five alternating pairs](../bench/m4-mcp-memory.csv) measured median peak RSS of **19.84 MiB**, down **37.8%** from 31.89 MiB at [ff3fc48](https://github.com/JudeMurphy/JUtils/tree/ff3fc48e4d1b3e9595c3093e0112d531d065108a). The initialization and read replies matched byte for byte across builds. Their combined output was 14,680,529 bytes with SHA-256 `9ed3c22742aa6a6b8064f45cd6dde9bcbec55071557231c5b8829ac67ed7b36d`. This measures the worker process alone.

Use the same `zeros` file and paired procedure above. Run each build from its checkout.

```sh
cat >target/reply-test/mcp-input <<'JSON'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"},"capabilities":{}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
JSON
jq -nc '{jsonrpc:"2.0",id:2,method:"tools/call",params:{name:"jutils_read",arguments:{reads:[range(0;8)|["cat","zeros"]]}}}' >>target/reply-test/mcp-input
(cd target/reply-test && /usr/bin/time -l ../../dist/jutils-agent --mcp <mcp-input >/dev/null)
(cd target/reply-test && ../../dist/jutils-agent --mcp <mcp-input | shasum -a 256)
```

## Choosing between projects

Launch the worker directly when the host supports argv and pipes. A runner that already expects JTerm can use [jterm-exec](https://github.com/JudeMurphy/JTerm/blob/main/docs/guide.md#run-an-agent-without-a-terminal) with the worker's absolute path. Keep shell syntax and dependencies with [JBash](https://github.com/JudeMurphy/JBash). Combine only reads that may share an approval, directory and observation of a file. Keep writes and operations needing separate authorization outside the worker.
