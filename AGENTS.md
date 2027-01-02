# AGENTS.md

Instructions for anyone, human or agent, working in this repository. Instruction files here are `AGENTS.md`, never `CLAUDE.md`.

## What this is

Mork: one Rust app that runs the operator's cards.

## Who changes what

A card changes only what its agreed specification asks; this says, of each path, whether that change is the card's to make or a question to the operator first, even to loosen a limit.

| Path | Whose | Why |
|---|---|---|
| `crates/` | a card's | the code |
| `web/` | a card's | the web UI, designed to web/DESIGN.md |
| `docs/journal.md` | a card's, changed with the journal's code | read on demand through the pointer |
| `Cargo.toml`, `Cargo.lock`, `.cargo/`, `.gitignore` | a card's | the build |
| `manuals/reference.md` | a card's, changed with the commands it describes | compiled in: `mork manual reference` and the commands' help print it |
| `manuals/mork.md`, `roles/`, `skills/` | a card's, to keep their text true to what its agreed change does; a new rule or procedure only when the card agreed it with the operator | compiled in, every seat reads them |
| `orchestrator-skills/` | a card's, to keep their text true to what its agreed change does; a new rule or procedure only when the card agreed it with the operator | linked into orchestrator CLIs, never compiled in |
| `AGENTS.md`: "Build, test, run" | a card's, kept true to what it changes | how the code is built and tested |
| `AGENTS.md`: this table, "Tests", "Rules the code is held to", "Comments"; `clippy.toml`, `rustfmt.toml` | the operator's | the rules the code is held to |

## Build, test, run

```
cargo build --workspace
cargo test --locked -p mork-core -p mork-engine # test core decisions and engine approval, secret, Vibe, door SQL, PA room and state upgrade handling in memory
cargo xtask web-types      # regenerate web/src/types.ts from the Rust wire types
cargo xtask web            # install web/ when needed, run class checks, typecheck, and build web/dist
cargo xtask check          # generated web types, rustfmt, the comment rules, clippy -D warnings, the audits, and web/
cargo xtask checks         # all seven checks including doc paths at HEAD, with human-readable diagnostics (exit 0 or 1)
cargo xtask checks --base <b> --json <report> # legacy reporting form of the same seven checks with located JSON findings
cargo run -p mork-app -- --no-browser
MORK_WEB_PORT=<port> npm --prefix web run dev # web UI dev server by hand, proxying /ws to the bridge
```

Run commands directly in your container, from the clone's root. Keep long logs under `target/`.
CI runs the landing, permission, stop, message, quota, memory, look-back and PA room tests, the door's rules for reads and approvals, and the engine tests for reading Bitbucket and GitHub PR approvals, masking known secrets in CLI step text, door responses and patches, confirming Vibe sessions, the door's SQL script, errors and timing, the PA rooms, and the upgrade of an older stored state, alongside the checks. They leave out Docker, Git, forge calls, database files, the browser and how the engine identifies who is behind a connection.
The forge controls what happens between Mork's last read and the actual merge.
`cargo xtask test` and `cargo xtask hygiene` no longer exist and exit with the usage error.

Before handing on, run `cargo xtask checks`. It checks generated web types, rustfmt, comment rules, clippy, workspace audits, cited repository paths and `web/`.
The path check reads the manuals, roles, skills, `AGENTS.md`, `SECURITY.md`, `README.md` and the Markdown in `docs/` at HEAD, except `docs/review-evidence.md`, so commit doc edits before relying on its pass.
To try a change by hand without Docker, see `docs/trying-changes-without-docker.md`.

## Tests

Mork's tests run in memory with `cargo test --locked -p mork-core -p mork-engine`. Keep them passing. Tests that need real Docker are run by hand.

No other integration test is added: none for crash recovery, timing, or the window. When a test flakes, fix the source of nondeterminism or use a deterministic fixture that exercises the same behavior. Never mask a flake with sleeps or retries.

## Rules the code is held to

- `core` is pure: no clock, randomness, file, process, network or database.
- One module per outside world in `engine`; processes start only in `engine::jobs`; `unsafe` only in `sys`.
- No non-test Rust file over 500 lines and no non-test Rust function over 60 lines or over cognitive complexity 15 (Rust test files and `web/` TypeScript are exempt from size caps); no `unwrap`/`expect`/`panic!` outside tests, no unfinished-work markers but a TODO or FIXME carrying a card id, every `#[allow]` with a `// why:` line above it.
- The engine never runs git with an agent's clone as its repository.
- The engine makes, writes and moves paths inside an agent's clone, `.git/` included, only through `sys`'s `mkdir_beneath` (one level per call), `write_beneath`, `append_beneath` and `move_dir_beneath`, rooted at a path of its own (the clone folder, a home folder), as `runtime/handoff.rs`'s `put_back` does: a seat can plant a link anywhere in its clone, and `std::fs` follows it. Never `open_no_symlinks` or `open_beneath_no_symlinks` there: they refuse a link anywhere in the absolute path, so they fail on a home reached through a link, and are for configured paths.
- No backward-compatibility shims for older builds' live state: Mork is a single-user tool, so breaking live-state changes drain active cards before reloading (or run a one-shot migration removed afterward) instead of keeping retired variants and recovery paths in Rust code. Only completed historical cards' journal rendering stays readable.
- Each public release documents which versions users can upgrade from and when they must start fresh.

## Comments

Explain the reason or invariant in each new comment. A reader should understand it without opening a card. A run of consecutive standalone line comments may exceed 2 lines when its first line begins with `// SAFETY:` or `// INVARIANT:`. Keep all other comments to 2 lines and put longer explanations in the card note. If you need to explain what, change the code. Doc comments only on pub items, stating the contract. TODOs carry a card id. The checks enforce the length, placement and card ID rules.
