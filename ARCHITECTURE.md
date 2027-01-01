# Mork Architecture

Mork is a local Linux orchestrator (about 104.0k lines of Rust, in 6 crates, and 8.0k lines of hand-written React/TypeScript) built around one design rule: **separate pure orchestration logic from impure OS/CLI boundaries, and enforce that separation in CI (`cargo xtask check`).**

Line counts use `wc -l` over tracked files, including blank lines and comments. The Rust figure covers all six crates, including tests. The TypeScript figure excludes `web/src/types.ts`, generated from the Rust wire types (9.7k lines with it).

## 1. Crate Dependency Graph

`crates/xtask/src/graph.rs` enforces the workspace dependency DAG and capability boundaries at check time:

```text
mork-app      → mork-engine, mork-core, mork-types, mork-sys
mork-engine   → mork-core, mork-types, mork-sys
mork-core     → mork-types
```

Enforced workspace invariants (`Cargo.toml` + `crates/xtask/`):
- `crates/core` has zero clock, filesystem, network, process, or SQLite calls, and zero vendor-specific forge/tracker imports.
- All `unsafe` blocks are confined to `crates/sys` (process and socket operations and `openat`-based file helpers).
- Process spawning is confined to `crates/engine/src/jobs/`.
- Production Rust denies `unwrap_used`, `expect_used`, `panic`, `todo`, and `undocumented_unsafe_blocks`.
- Non-test Rust files are capped at 500 lines and functions at 60 lines (cognitive complexity <= 15).

## 2. Pure State Machine (`core::decide`)

Every lifecycle transition (card start, spec brief, approval, deliverable rollover, build submission, review round dispatch, finding triage, stalemate detection, merge-queue verification, and landing) runs through a pure reducer in `crates/core/src/decide.rs`:

```text
(State, Event) -> (NewState, Vec<Effect>)
```

Because `core` has no I/O, decisions execute purely in memory without Git, SQLite or subprocesses. `crates/engine/src/runtime/` persists events to the SQLite journal (`crates/engine/src/store/`), executes the returned effects, and feeds completion events back into `decide`.

## 3. Card Lifecycle & Cross-Vendor Separation

```text
Card
  └──► Builder (card room: specification, raised hands, build, submission)
        ├── Researcher (bounded scout, private scratch clone)
        ├── Spec: agree the outline, checkout read-only
        ├── Deliverable: fresh session plans it read-only, then builds it writable
        └── Next deliverable: fresh session from the handoff
                              │
                   Secret scan and checks
                              │
                   Review Foreman (separate review card)
                     └── Parallel blind reviewers
                              │
          Fixes to Builder ◄──┴──► Verified candidate
                                          │
                                 Serialized merge queue
                                          │
                                         main
```

Key properties:
- **Full-card seat:** One builder owns the specification, the build and the submission. Its first session, the card's Spec, agrees the outline and plans no deliverable. The builder leaves its clone untouched during planning. At plan approval the engine checks the branch, head and clean tree before asking it to build. A deliverable another follows ends with a handoff, and the builder plans and builds the next in a fresh session. Writable turns hold the checkout through head capture.
- **Card as memory:** Agreed specification decisions are recorded directly on the card (`card.change --decision`). When any CLI compacts context, the prompt builder automatically prepends the verbatim specification and standing decisions on the next turn.
- **Modular providers (`crates/engine/src/{board,forge,tickets}.rs`):** Read and write traits (`BoardRead`/`BoardWrite`, `ForgeRead`/`ForgeWrite`, `TicketsRead`) isolate markdown boards, local/hosted forges, and external issue trackers from `core`.
- **Raised Hands:** Agents stay silent during normal execution and surface a structured ask (`answer`, `approve-brief`, `triage`, `blocked`) only when human judgment is needed.

## 4. Turns and CLI adapters

Each project configures a local image in `[projects.<name>.container]`. The engine creates a rootless Docker container for each seat. A host process called Mini-Mork manages it through the Docker Engine API (`crates/engine/src/jobs/mini/`). In the container, `mork container-hold` starts the CLI and records its input, output and exit under `~/.mork/turns/<job>/`. A separate `mork container-link` carries input and output between that process and Mini-Mork.

On the host, `crates/engine/src/runtime/container_turns.rs` prepares a turn and `crates/engine/src/jobs/mini/turn.rs` follows it. The job folder (`crates/engine/src/jobs/folder.rs`) includes

```text
jobs/<job-id>/
  ├── job.json          # immutable launch spec
  ├── stdin             # opening prompt
  ├── input/<seq>.json  # mid-turn messages delivered while the turn runs
  ├── in.jsonl          # input recorded before sending
  ├── out.jsonl         # raw CLI stream output
  ├── out.stamps        # read watermarks
  └── exit.json         # final exit code and status
```

Mini-Mork feeds each CLI through `crates/engine/src/jobs/feed.rs` and the drivers in `crates/engine/src/cli/`.
- **Claude Code:** stages mid-turn messages on live `stream-json` stdin with `shouldQuery: false`, fail-closed `PreToolUse` hooks (`onFailure: "block"`), and `CLAUDE_CODE_DISABLE_DEFERRED_TOOL_RESUME=1`.
- **Codex:** steers active turns over the Codex app-server JSON-RPC stream.
- **Antigravity (`agy`):** queues messages for the next turn while parsing the structured event stream.
- **Mistral Vibe (`vibe`):** drives `vibe-app-server` turns over stdio JSON-RPC with pre-turn OIDC, session, model and explicit `max` reasoning verification, live `turn/steer`, and JSON Patch stream projection (`crates/engine/src/cli/vibe_stream.rs`).

Mini-Mork can outlive an engine restart. If a link or Mini-Mork dies, its replacement can reconnect to the holder using the recorded input and output offsets. A container that stopped can still have a complete reply. If the end of the turn was lost, Mork raises a `cut` ask and waits for `resume`. Reload checks the target's Mini-Mork protocols against the containers it must keep.

## 5. Clones, verification and the host

Each seat starts at `/work/<project>` in its own container. Git creates the clone there from bundles, without a remote (`crates/engine/src/jobs/container_clone.rs`). The host runs Git against its own mirrors and the operator's checkout. It transfers commits by bundle and never uses an agent's clone as a host Git repository.

| Work | Where it runs |
| --- | --- |
| Reports and look-backs | Each seat has a detached scratch clone at the report's starting commit. |
| Full cards | Mork takes commits only from the room builder. Its container runs the install, checks, suite, preview and demo. Other seats get captured heads as refs in their own clones. |
| Review rounds | Each seat gets its own clone at the round's commit. Mork transfers finding folders between reviewers, the foreman and the builder. |
| Making merge candidates | Git runs in a disposable container with no network. |
| Verifying standalone reviews and merges made on a full card's PR head | A separate container at the candidate commit runs the project's commands without a seat or a login. |
| Building Mork | A fresh container from the configured Mork project's image receives the source archive and returns the program, manifest and any web assets. |

`crates/core/src/container/clones.rs` selects where work runs and `crates/engine/src/runtime/container_work.rs` prepares it. The host supervisor in `crates/engine/src/jobs/supervisor.rs` starts the Docker clients for candidates and builds. Project commands have no host fallback.

The host handles forge requests, sign-in, login renewal and usage reads. `crates/engine/src/container_login.rs` prepares a turn's credentials. Mini-Mork relays commands from the container as its seat, including between turns. The engine records an outward command's outcome with its effects so that the same request can be answered again after a reload.

The door (`crates/engine/src/door/`) uses host credentials to run permitted operations against configured targets. `misc.run` requires operator approval. See [SECURITY.md](SECURITY.md) for what processes can reach directly and what they can read in a container.

## 6. Checks & Automated Tests

Run `cargo test --locked -p mork-core -p mork-engine` for the landing, permission, stop, message and quota tests, the door's rules for reads and approvals, and the engine tests for PR approval parsing, secret masking, Vibe confirmation and the door's SQL script, errors and timing. CI runs them alongside the checks. Two library test binaries contain them: [`crates/core/src/tests/`](crates/core/src/tests/), whose shared helper supplies time and outside results to `decide` and applies each decision with `State::commit` in memory, and [`crates/engine/src/tests/`](crates/engine/src/tests/), which tests pure parsing, masking, confirmation and door SQL functions in memory.

The tests leave out Docker, Git, forge calls, SQLite, the browser and how the engine identifies who is behind a connection.
The forge controls what happens between Mork's last read and the actual merge.

`cargo xtask test` and `cargo xtask hygiene` exit with the usage error.

Builders run `cargo xtask checks` directly in the clone. It checks generated web types, doc paths at `HEAD`, `rustfmt`, comment rules, `clippy`, workspace audits and `web/` (class checks, typecheck and build).

Only the engine runs a project's configured full suite. Project `slots` and `[mork] max_test_runs` limit concurrent engine checks and suite runs, except PR review checks run without a suite in the same job. Agents' focused tests and checks take no slot.
