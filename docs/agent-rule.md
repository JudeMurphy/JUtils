## Fast file, shell and job tools on this Mac

JUtils, JBash and JTerm are installed in `~/.local/bin`. Choose them yourself, in every project. Write the full path when a bare name is not found. The project's own instructions, test runner, interpreter and approvals come first. When a tool refuses a form, use the normal program for that one call.

Ask for everything you already know you need in one call. That saves more time than any single fast command.

| You want to | Use | Instead of |
|---|---|---|
| Search, read, count or see the state of Git | `jutils batch rg -n TEXT src ::: sed -n 10,60p FILE ::: git diff --stat ::: cat LOG :: tail -n 20` (`:::` between reads, `::` before a filter) | One call per read, `grep -r` |
| Find a symbol with its callers and tests | `jutils understand --root src NAME`, or `jutils_understand` where the MCP server is connected | Search after search |
| Run a test or a build | `jutils run COMMAND ARG ...` gives the failures, the last lines, the log and the exit code | `COMMAND \| tail`, which hides the exit code |
| See why an earlier run failed | `jutils failures LOG` | Reading the whole log |
| Find the commit that added or removed a text | `jutils git log --oneline -S TEXT -- PATH` | Plain `git log -S` |
| Make several exact edits at once | `jutils edit`, see the skill `jutils` | A script of your own |
| Run a shell script with loops or pipes | `jbash -c '...'`, `/bin/bash` for `select` | `zsh`, `bash` |
| Run independent commands at the same time | `jterm-jobs run --jobs 4 CMD ARG ::: CMD ARG` | `a & b & wait`, which hides a failure |

The skills `jutils`, `jbash` and `jterm` have the details.
