<p align="left">
  <img src="docs/logo.svg" alt="Mork logo" width="44" height="44" />
</p>

# Mork

[![CI](https://github.com/AndreiIlie/mork/actions/workflows/ci.yml/badge.svg)](https://github.com/AndreiIlie/mork/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

Website: [https://mork.sh](https://mork.sh) · [Architecture](ARCHITECTURE.md) · [Security Model](SECURITY.md) · [What review caught](docs/review-evidence.md) · [One card from spec to merge](docs/walkthrough-fac-806.md)

Mork drives the coding CLIs (Claude Code, OpenAI Codex, Gemini) through a deterministic Rust state machine: about 85k lines of non-test Rust across 7 crates, and about 7k lines of React/TypeScript. Each work card runs in its own git clone inside a Linux sandbox. Fresh read-only reviewers audit it, from a different model family when one is eligible. It lands through a serialized merge queue after checks and tests pass. The cards behind the numbers below are Mork's own development.

![Mork Board](docs/screenshots/board.png)

## How it works

### Routing and quotas

The CLIs run on subscriptions, so a launch costs a share of a weekly or five-hour window, and the same work costs more in a nearly spent pool. The router (`crates/core/src/routing/choose.rs`, `crates/core/src/agents/pools.rs`) prices each pool from its measured spare weekly quota, its five-hour pace and reset horizon, and the expected burn of seats already running. That burn is reserved at launch, so concurrent starts spread out and do not stampede one pool.

For foreman and builder seats, the router scores each model and effort as `(1 + 2R/usual) * ln(clean) - 2 * own/usual`. `clean` is the chance of a clean finish. `R` is the quota price of one more review round, and `usual` is the role's usual cost. `own` is the pair's own priced cost. A candidate stays eligible only while its upper estimate reaches within a fitted margin of the best eligible candidate's neutral estimate (`fit::margin` in `fit.rs`). That margin narrows as a card's hardness rises. In `auto` mode each launch states its reason in one line (`mork ctl routing`, the card room). In `shadow` mode the router scores silently and records the pick it would have made.

Researchers and other seats scored on tool reliability must also clear a benchmark-index floor and a tool reliability of 0.90. The index floor is 40, rising with hardness for researchers (`index_floor` in `choose.rs`, constants in `crates/types/src/config/bench.rs`).

### Blind code review

A builder's own session stays anchored on its own assumptions, so review is a separate card. One reviewer per topic reads a clean read-only clone with the specification and the code, and none of the builder's chat or the room's discussion. Seats are configured per role in `mork.toml`. In `auto` routing, the router prefers a model from a different family than its partner's whenever an eligible one exists (`prefer_other_family` in `choose.rs`).

Every finding carries a file, a line, a failure path and a proof. A proof is often a test that still passes after one line of the code is changed. A foreman that disputes a finding gets one reply from its reviewer before it decides whether to drop it. A failed round's findings are marked Fix, Decline or Foreman decides. With delegation off, the operator makes that triage. On a delegated card they go to the foreman marked Foreman decides, unless two failed rounds in a row stall and the operator is asked. The results and their caveats are under [Evidence](#evidence-from-morks-own-cards).

### Sandboxing and the door

Seats run with permission prompts off so they never stall, so the boundary is enforced outside the model. A walled turn runs under Bubblewrap with Landlock and a seccomp-bpf filter (`crates/engine/src/jobs/wall.rs`, `wall_exec.rs`, `crates/sys/src/{landlock,seccomp}.rs`). The host is read-only. Network goes only through a host proxy that checks an allowlist before DNS, plus the local ports a project, a card's preview or a mock is given. The writable places are the card's clone, the seat's own home, scratch folders, and the shared CLI logins and caches listed in `mork.toml`. Reviewers and researchers get the clone read-only. A seat can also be configured to run without a wall.

Every seat gets its own writable home (`crates/engine/src/seat_homes.rs`), so a builder cannot plant instructions, hooks or history that a blind reviewer later reads. On the host side, the engine never runs git with an agent's clone as its repository. It writes into a clone only through `openat`-rooted helpers, because a seat can plant a symlink anywhere in its tree. What a seat needs from outside goes through the door (`crates/engine/src/door/`), a Unix socket that knows which turn is calling. Requests inside a target's allowlist run directly, and anything outside it is refused. `misc.run`, where a target permits it, waits for the operator's approval. The door's own credentials stay on the host. See the [Security Model](SECURITY.md) for the limits.

### Async asks and delegation

Seats stay quiet while they work and raise a hand only when a decision needs a person: a specification choice, plan approval, mock approval or failed-round triage. Each card has a delegation level. At **off**, every ask goes to the operator. At **delegated**, the engine hands each seat's answer ask and each non-visual plan-approval ask to the project's orchestrator session, which runs outside Mork. That orchestrator answers what the operator's own words already cover and leaves for him anything that departs from them. At **self-sustained**, it answers all of them, departures included. Visual plan and mock approvals stay with the operator at every level.

A settled decision goes on the card as a marked note, so a session that compacts or restarts rereads the specification, and a reviewer sees what was decided. [fac-806](docs/walkthrough-fac-806.md) ran this way: no specification question reached the operator, and the card landed in 96 minutes.

![Mork Card Room](docs/screenshots/card-room.png)
![Mork Usage and Quotas](docs/screenshots/usage.png)

## Evidence from Mork's own cards

Over 41 days (2026-10-19 to 2026-11-29), 494 branches of this repository went through blind review after the builder's own tests were green. **221 of them (44.7%) failed the first round.** Reviewers raised 788 findings, 3.55 per branch that failed in any round, and 773 (98.1%) were fixed before merge. 15 were declined.

These figures come from my local journal, so read them as a report and not a benchmark. [What review caught](docs/review-evidence.md) gives the counting rules, the selection-bias and tightening-standards caveats, a split by builder family, and the bugs behind the numbers. [One card from spec to merge](docs/walkthrough-fac-806.md) follows a router card through five rounds of plan objections, ten review findings and its landing.

## Architecture

Mork is a 7-crate Rust workspace with a dependency graph and boundary rules enforced by `cargo xtask check` (`crates/xtask/src/graph.rs`):

| Path | Role |
| --- | --- |
| `crates/types/` | Wire protocol, view models, modular provider config schema (`board`, `forge`, `tickets`), and domain identifiers (`CardId`, `AskId`, `JobId`). |
| `crates/core/` | Pure deterministic state machine: card lifecycle, review rounds, triage, merge queue, SQL/file door rules, and view builders (zero I/O). |
| `crates/engine/` | Runtime loop, SQLite event journal (`store/`), Bubblewrap + Landlock + seccomp-bpf sandboxing (`jobs/`), per-seat homes (`seat_homes.rs`), modular `board`/`forge`/`tickets` traits, CLI drivers (`cli/`), live test-suite watcher, Vite visual mock host, and keyed localhost web bridge (`web/`). |
| `crates/sys/` | Isolated OS primitives (Landlock and seccomp-bpf syscall bindings and `openat`-rooted symlink-safe file helpers; the only crate permitted to use `unsafe`). |
| `crates/app/` | Main binary (`mork`), CLI control client (`mork ctl`, `mork ctl search`), and embedded roles/manuals/skills. |
| `crates/fakes/` | Fake CLI/forge harnesses used by integration tests. |
| `crates/xtask/` | Workspace verification: rustfmt, comments, clippy, crate-graph and capability audits, file/function size caps, test-assertion diff checks, web Tailwind/TS checks, and parallel test runner. |
| `web/` | Local web UI (React 19, TypeScript, Tailwind CSS v4, Vite). |
| `manuals/`, `roles/`, `skills/` | Operating manuals and on-demand skills loaded into agent seats. |
| `orchestrator-skills/` | Skills for the orchestrator sessions you run outside Mork: link each skill folder into your CLI's skills folder (`~/.claude/skills/`, `~/.agents/skills/`). |

## Security Model and Current Limitations

- **Filesystem, syscall, and per-seat isolation:** File isolation is enforced by Bubblewrap mounts (`--ro-bind / /`, tmpfs over host home directories, read-write only inside the card's clone and scratch paths) with `--unshare-user/pid/ipc`, `--cap-drop ALL`, a minimal seccomp-bpf filter denying x32 ABI, `io_uring_setup`, `userfaultfd`, and `ptrace`, and private per-seat home directories (`homes/`).
- **Network egress:** Walled agent turns run with `--unshare-net` and private loopback. Configure `domains` for the model APIs and registries your seats use. A host-side CONNECT proxy checks the requested host and port before DNS. Project `host_ports` and card preview and mock ports are bridged, excluding the web bridge and SSH tunnels.
- **Autonomous CLI execution:** Inside the sandbox, seats run with CLI permission prompts disabled so work does not stall waiting on interactive shell prompts. The sandbox wall, fail-closed `PreToolUse` hooks, and door allowlists are the enforcement boundary.
- **Hosted forge support:** Local git merge-queue landings work with any git repository. Mork supports hosted pull request automation on Bitbucket and GitHub through the `ForgeRead` and `ForgeWrite` traits.

## Quick Start (Linux)

### Prerequisites

- **Linux** with user namespaces enabled, `bwrap` (Bubblewrap), and Landlock ABI 6+
- **Git** for managing project repositories
- At least one of `claude`, `codex` or `agy` on your PATH
- A checkout with a committed branch and a Git `user.name` and `user.email`

### Install a prebuilt release (x86_64 Linux)

Each release includes the `mork` executable built on Ubuntu 24.04, the dashboard in `web/dist`, and a matching example config. Choose a version and check its release notes for supported upgrades and when to start fresh. [GitHub Releases](https://github.com/AndreiIlie/mork/releases)

```bash
tag="RELEASE_TAG"  # Use a release that includes mork init
bundle="mork-${tag}-linux-x86_64"
curl -fLO "https://github.com/AndreiIlie/mork/releases/download/$tag/$bundle.tar.gz"
mkdir -p ~/.local/opt
tar -xzf "$bundle.tar.gz" -C ~/.local/opt
cd ~/.local/opt/"$bundle"
./mork init /path/to/repo
./mork login codex  # Repeat for each CLI that init lists, using its name
```

Init writes `~/.config/mork/mork.toml` and creates the project’s board under Mork’s data directory. It detects `cargo test` or an npm test script. For other projects, pass `--test 'your test command'`. For tests that need dependencies, set `install`. Init sets it to `npm ci` for a root `package-lock.json`. See `mork.example.toml` for the configuration examples and `mork manual reference` for the keys.

Run `./mork` in the extracted directory to start the engine and open the dashboard in your browser. On your first visit, run `./mork web` in a second terminal and open the printed link to connect. Use `./mork --no-browser` to start the engine alone.

### Build and run from source

Building from source also requires the Rust toolchain (`cargo`, `rustc`) and Node.js 22+.

```bash
# 1. Clone the repository
git clone https://github.com/AndreiIlie/mork.git
cd mork

# 2. Build the web UI
cargo xtask web

# 3. Build the engine and register the checkout you want to work on
cargo build --release -p mork-app
./target/release/mork init /path/to/repo
./target/release/mork login codex  # Use each CLI name printed by init
./target/release/mork
```

The engine opens the dashboard in your browser. On your first visit, open the link printed by `./target/release/mork web` in a second terminal. You can also control cards from the CLI.

```bash
mork ctl card.create my-app "Short title" "Problem statement and evidence"
mork ctl start <card-id>
mork ctl search <query>
mork status
```

## Development Checks

```bash
cargo xtask web        # Tailwind class audit, TypeScript typecheck, and Vite production build
cargo xtask check      # rustfmt, comments, clippy, crate graph, size caps, and web checks
cargo xtask test       # Parallel workspace test runner (set MORK_UNWALLED=1 inside containers without bwrap)
```

## License

[MIT](LICENSE)
