# Does code context save a Codex turn?

On this M4 MacBook Air, both modes proposed all four expected edits. Requiring `jutils_understand` took **25.7% longer overall** on these small fixtures. It used 7 calls in total versus 6 for the shell. Use a direct read when the relevant files are already known.

| Task | Shell reads | With JUtils | Successful context calls |
| --- | ---: | ---: | ---: |
| Find an expiry bug | 8.215 s | 11.242 s | 1 |
| Implement a backoff limit | 9.602 s | 11.373 s | 1 |
| Review a quota diff | 8.141 s | 12.524 s | 1 |
| Fix a failing credit test | 11.449 s | 11.899 s | 2 |
| **Total** | **37.407 s** | **47.038 s** | **5** |

[Recorded trials](../bench/m4-tasks.csv) used individual `jutils_understand` calls on macOS 26.6.2, Codex CLI 0.180.0 with `gpt-6.3-astra` configured at low effort. The CLI reported 126,581 input tokens (105,611 cached) and 541 output tokens for the baseline. Assisted runs used 179,755 input tokens (157,327 cached) and 616 output tokens. Cached tokens are included in input totals. Local builds were running during the trial.

## Reproduce

Use an already trusted checkout, an authenticated Codex CLI and the [release build](../README.md#build-and-use) at `dist/jutils-agent`. From the repository root run the offline tests first. The second command starts eight live sessions on your account and may incur charges.

```sh
cargo test --locked --example agent_tasks
cargo run --locked --example agent_tasks -- --live > target/tasks.csv
```

The [runner](../examples/agent_tasks.rs) alternates which mode goes first. Each session gets a new private copy of five synthetic Rust files and a diff under `target/`. Codex runs read-only and ephemeral. Per-process options disable the JUtils server for baseline and root it at the fixture for assisted. The assisted prompt requests a context call and allows supplemental shell reads. The runner retains only counters and exact-match scores. It compares the proposed file, helper and corrected expression against fixed answers without applying or executing generated code. Equivalent rewrites can fail strict scoring.

Wall time includes CLI startup, model service, tool calls and shutdown. Each task ran once per mode. Model choice, service latency, caching and tool discovery vary. These tiny tasks do not establish a general speedup or predict edit-and-test time on a full repository.
