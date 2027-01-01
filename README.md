<p align="left">
  <img src="docs/logo.svg" alt="Mork logo" width="44" height="44" />
</p>

# Mork

[![CI](https://github.com/AndreiIlie/mork/actions/workflows/ci.yml/badge.svg)](https://github.com/AndreiIlie/mork/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

Website: [https://mork.sh](https://mork.sh) · [Architecture](ARCHITECTURE.md) · [Security Model](SECURITY.md) · [What review caught](docs/review-evidence.md) · [One card from spec to merge](docs/walkthrough-fac-806.md)

When a coding agent builds a change and its own tests pass, a second agent reading the same change cold still finds real problems in close to half of them. In Mork's own development, 221 of 494 reviewed branches (44.7%) failed their first independent review round after the builder's tests were green.

Mork is a local Linux app that runs coding CLIs (Claude Code, Codex, Antigravity and Mistral Vibe) so that every change gets that review. Each piece of work is a card on a project's board. A builder writes the change and fresh reviewers check it, each in a private Git clone in a rootless Docker container. After checks and tests pass, the change lands through a merge queue or goes to GitHub or Bitbucket as a pull request. A deterministic Rust state machine moves each card from stage to stage. Mork is about 104.3k lines of Rust, in 6 crates, and 8.0k lines of hand-written React/TypeScript, and the numbers below come from its own cards.

> This repository is published primarily as working documentation of my own workflow, not as a supported product. You are welcome to read through the design, lift ideas, fork it, or try it as-is on Linux.

![Mork Console](docs/screenshots/console.png)

## How it works

### Models and quotas

A seat is one agent session in one role on a card: a builder, a reviewer or a researcher. The CLIs run on subscriptions, and each separately tracked quota (a subscription, or a separate bucket within one) is a pool, so each launch spends part of a pool's five-hour or weekly quota. Whoever starts a seat rates how hard its task is (1.0 to 5.9, see [skills/picking-models/SKILL.md](skills/picking-models/SKILL.md)), and Mork's engine picks the model and effort (`crates/core/src/agents/choice.rs`) from a shipped score table (`crates/engine/src/choice/scores.json`), each model's price and how fast each pool's five-hour and weekly quotas are going. Running seats hold live quota reservations against their pool (`crates/core/src/routing/reservations.rs`), and a pool's effective price drops only when quota would otherwise go stranded at reset, or when the operator sets its stance to Burn, which fixes its quota factor at 0.2 whatever its pace (`crates/core/src/agents/pools.rs`). Agents cannot pick a model, effort or CLI, and built-in subagent tools are blocked on Claude and Codex so child seats go through `mork ctl spawn` and count against quota; only the operator, or a seat's owning project's orchestrator (without `--account`), can override a pick.

### Blind code review

A builder's session is anchored on its own assumptions, so review is a separate card. Each reviewer gets a clone at the round's commit with the specification and code, without the builder's chat. Reviewers leave tracked files untouched. They save findings and any executable proofs in folders that Mork delivers to the foreman and, for accepted findings, to the builder. Every finding carries a file, a line, a failure path and a proof, which may be the source alone, and any new test must fail with its fix disabled (`skills/reviewing-a-topic/SKILL.md`). After a base merge, the previous round is projected onto the new base (`crates/engine/src/jobs/work.rs`, prompted in `crates/core/src/reviews/rounds.rs`) so a returning reviewer whose last read was that round sees only the card's own diff since; one that skipped rounds gets the base's move as a separate diff and rereads the listed files against the current base.

A failed round's findings are marked Fix, Decline or Builder decides. With delegation off, the operator marks them. On a delegated or self-sustained card they go straight to the builder as Builder decides, unless a stalemate or non-converging loop stops it and asks the operator, or on a self-sustained card the orchestrator (`crates/core/src/messages/delegate.rs`).

### Containers and the door

Every project needs a local Docker image. Each seat has a container of its own, with a home and clone that stay between turns. Project commands run in containers too, including installs, checks, suites, previews and Mork's own builds. If Docker is unavailable, the work waits or fails.

**Trust the image and the code you run.** CLIs run with permission prompts off. Processes in a seat's container can reach the internet and private network, read the turn's login token and send it elsewhere. Read the [security model](SECURITY.md) before using a real account. The [container guide](docs/container-agents.md) includes disposable runs with stand-ins.

On the host, Mork runs Git in its own mirrors and the operator's checkout, handles forge calls and manages CLI sign-in, renewals and usage reads. A host process called Mini-Mork manages each seat's container and relays its commands. The door runs configured operations on the host using credentials kept there. Eligible `misc.run` requests require the operator's approval.

### Asks and delegation

Seats raise a hand only when a decision needs a person: a specification choice, plan approval or triage of a failed round. Each card has a delegation level:

- **off**: every ask goes to the operator, and at brief he designs each layer of the change himself while the builder reviews it.
- **delegated**: asks still go to the operator, but the builder proposes the design and a failed review round goes straight back to the builder.
- **self-sustained**: seat questions and non-visual plan approvals go to the project's orchestrator, a session the operator runs outside Mork. It answers what the operator's words already cover and leaves him the rest.

Visual outlines and plans are always approved by the operator. Settled decisions go on the card, so a restarted session and the reviewers see them. [fac-806](docs/walkthrough-fac-806.md) landed in 96 minutes without a specification question reaching the operator.

### Other pieces worth looking at

- **Deliverable rollover and re-rating** (`crates/core/src/lifecycle/handoff.rs`, `crates/core/src/lifecycle/fix_rating.rs`): a card's first session agrees its ordered outline and hands the first deliverable to a fresh session rated for it; after each deliverable is committed, the builder ends its session with a short handoff and a fresh builder starts for the next one, re-rated for that deliverable's own difficulty (fix rounds are re-rated independently too).
- **Look-backs on spare quota** (`crates/core/src/lifecycle/lookback.rs`, `crates/core/src/lifecycle/trigger.rs`, `skills/looking-back/SKILL.md`, `skills/dream/SKILL.md`): when pools have spare weekly quota headroom, Mork automatically runs periodic look-back cards, **Pulse** (reviewing recent landings), **Deep Sweep** (wider invariant audits), and **Dream** (consolidating project memory), and files concrete follow-up proposals as notes.
- **Per-file approval ledger** (`crates/types/src/review.rs`, `crates/core/src/reviews/gate.rs`, `crates/core/src/reviews/findings.rs`): passing rounds record each file's blob hash, so later rounds only re-review files whose contents changed. A finding closes when its reviewer verifies the fix or withdraws it, when triage marks it Decline, when a branch review's foreman drops it, or when the operator or an orchestrator resolves it. The reviewed card's builder may also decline a linked review finding that reached them marked Builder decides or that the operator or project's orchestrator authorized them to decline, with the orchestrator acting on delegation.
- **Finding admission and fix bounds** (`skills/reviewing-a-topic/SKILL.md`, `skills/review-cards/SKILL.md`): separates blocking findings from off-topic notes, requires a proof on every finding (the source, a reproduction or a timing), and forbids fix rounds from adding unagreed mechanisms without returning to the spec.
- **Cache-aware session renewal** (`crates/core/src/agents/fresh.rs`): at boundary wakes (fixes, joins, later review rounds), starts a fresh session once a seat's prompt cache has gone cold instead of paying full input cost to replay a stale transcript.
- **Operational guards and feedback** (`crates/core/src/queue/runs.rs`, `crates/core/src/agents/closing.rs`): infrastructure failures (exit 126/127, signals or configured `infra_exits`) hold the card instead of sending the builder to fix working code; `start --fixes <card>` attributes regressions to the prior builder and passing reviewers; warm-cache seats get a closing turn to file notes before ending.
- **Vocabulary:** **seat** (one agent session in one role on a card), **hand** (a seat's status signal, raised when a decision needs a person), **door** (the host service for operations on configured targets), **train** (the serialized merge queue).

### What we tried and dropped

- **Separate planner, second-model plan challenge, and numbered builders:** Dropped in favor of one builder holding brief and build (rolling over to a fresh session per deliverable). Multi-tier handoffs between planner, foreman, and numbered builders added latency and context loss, while independent blind code review already caught the real defects.
- **Online Bayesian auto-router:** Replaced with static public-benchmark Elo scores plus live quota-pace pricing (`crates/core/src/agents/choice.rs`, `crates/engine/src/choice/scores.json`). Stronger models were systematically given harder cards, so internal pass rates suffered heavy selection bias and per-(model, effort) counts were too sparse to out-predict public benchmarks before new models shipped.
- **Head-to-head model Arena (replay matches):** Dropped after a short trial. Replaying finished cards across models and judging diffs burned too much quota for noisy signal while frontier model releases turned over every few weeks.

![Mork Card Room](docs/screenshots/card-room.png)
![Mork Usage and Quotas](docs/screenshots/usage.png)

## Evidence from Mork's own cards

Over 41 days (2026-10-19 to 2026-11-29), 494 branches of this repository went through blind review after the builder's own tests passed. **221 of them (44.7%) failed the first round.** Each counted branch is one card's change whose review card returned at least one verdict; report cards, colleague reviews, cards that never reached review, and 13 early cards whose reviews stored no findings are left out. Reviewers raised 788 findings (3.55 per branch that failed any round); 773 (98.1%) were fixed before merge and 15 were declined.

These figures come from my local journal: a report, not a benchmark. [What review caught](docs/review-evidence.md) has the counting rules, the caveats, a split by builder family and the bugs found. [One card from spec to merge](docs/walkthrough-fac-806.md) follows one card through five rounds of plan objections, ten review findings and its landing.

## Architecture

`cargo xtask check` enforces the crate graph and boundary rules (`crates/xtask/src/graph.rs`). [ARCHITECTURE.md](ARCHITECTURE.md) has the design.

Line counts use `wc -l` over tracked files, including blank lines and comments. The Rust figure covers all six crates, including tests. The TypeScript figure excludes `web/src/types.ts`, generated from the Rust wire types (9.7k lines with it).

| Path | Role |
| --- | --- |
| `crates/types/` | Wire types, view models, config schema and identifiers. |
| `crates/core/` | The pure state machine: card lifecycle, review rounds, triage, merge queue and door rules. No I/O. |
| `crates/engine/` | Runtime loop, SQLite journal, Docker containers, CLI drivers, board and forge adapters, and web bridge. |
| `crates/sys/` | Low-level process, socket and symlink-safe file helpers. The only crate allowed `unsafe`. |
| `crates/app/` | The `mork` binary, `mork ctl`, and the embedded manuals, roles and skills. |
| `crates/xtask/` | The checks, web build and wire-type generator. |
| `web/` | The web UI (React 19, TypeScript, Tailwind CSS v4, Vite). |
| `manuals/`, `roles/`, `skills/` | What agent seats read. |
| `orchestrator-skills/` | Skills for your orchestrator sessions: link each folder into your CLI's skills folder (`~/.claude/skills/`, `~/.agents/skills/`). |

## Quick Start (Linux)

### Prerequisites

- Git, and a checkout with a committed branch and a Git `user.name` and `user.email`
- At least one of `claude`, `codex`, `agy` or Vibe on your PATH (Vibe needs Python 3.12+: `uv tool install mistral-vibe` installs its `vibe` and `vibe-app-server`)
- Rootless Docker on Linux with cgroup 2, the systemd driver and `agents.slice` configured as in [the host requirements](docs/container-agents.md#what-the-host-needs)
- A trusted local image per project with Git, `tar`, the project's tools and each CLI your seats use. Its user needs a writable home and must own or be able to create `/work/<project>`. `mork image build <recipe>` can build the image.

### Install a prebuilt release (x86_64 Linux)

Each release has the `mork` binary (built on Ubuntu 24.04), the dashboard in `web/dist` and an example config. Its release notes say which versions it upgrades from. [GitHub Releases](https://github.com/AndreiIlie/mork/releases)

```bash
tag="v0.3.0"
bundle="mork-${tag}-linux-x86_64"
curl -fLO "https://github.com/AndreiIlie/mork/releases/download/$tag/$bundle.tar.gz"
mkdir -p ~/.local/opt
tar -xzf "$bundle.tar.gz" -C ~/.local/opt
cd ~/.local/opt/"$bundle"
./mork init /path/to/repo --image <image>
# For Claude, first add a [pools.<name>] entry with cli = "claude" to mork.toml
./mork login codex  # Repeat for each CLI that init lists; Claude takes the pool: ./mork login claude <name>
```

Init writes `~/.config/mork/mork.toml` with the project's `[projects.<name>.container]` section (`image = "<image>"`) and creates its board. It never pulls, builds or checks Docker; container seats run Claude, Codex, agy or Vibe, signed in on the host and present in the image (see [docs/container-agents.md](docs/container-agents.md)). It uses `cargo test` or an npm test script; pass `--test 'your test command'` otherwise, and set `install` for dependencies (init sets `npm ci` for a root `package-lock.json`). Before starting Mork, give each pool its price as `monthly` in `[pools.<name>]`: the engine never chooses a pool without one, and init writes none. See `mork.example.toml` and `./mork manual reference`.

Run `./mork` to start the engine and open the dashboard. On your first visit, run `./mork web` in a second terminal and open the link it prints. `./mork --no-browser` starts the engine alone.

### Build from source

This also needs the Rust toolchain and Node.js 22.12+.

```bash
git clone https://github.com/AndreiIlie/mork.git
cd mork
cargo xtask web
cargo build --release -p mork-app
./target/release/mork init /path/to/repo --image <image>
# For Claude, first add a [pools.<name>] entry with cli = "claude" to mork.toml
./target/release/mork login codex  # Use each CLI name printed by init; Claude takes the pool: login claude <name>
# Set the pool prices in mork.toml as above before starting Mork
./target/release/mork
```

Connect as above, with `./target/release/mork web`. Cards can also be driven from the CLI:

```bash
./target/release/mork ctl card.create my-app "Short title" "Problem statement and evidence"
./target/release/mork ctl start <card-id> --difficulty 3.5
./target/release/mork ctl search <query>
./target/release/mork status
```

### Update checks

At startup and every 24 hours while running, Mork sends a GET to `https://mork.sh/api/version`. The `User-Agent` gives only Mork's release version (`mork/<version>`, or `mork/0.0.0-source` for source builds). Mork sends no install ID and stores no check timestamp. Tagged builds show a link in Main when a newer release is available.

To disable the request, set `update_check_url = ""` under `[mork]` in `mork.toml` or start Mork with `MORK_NO_UPDATE_CHECK=1`.

## Development Checks

```bash
cargo xtask web        # web UI: install, class checks, typecheck and production build
cargo xtask check      # generated web types, rustfmt, comments, clippy, crate graph, size caps and web checks
cargo test --locked -p mork-core -p mork-engine
```

The [core tests](crates/core/src/tests/) exercise what Mork requires before it moves the base branch, publishes a PR or requests a merge, who may send the reserved commands covered there, the door's rules for reads and approvals, and how stops, cuts, failures, messages and quota limits keep work and messages from being lost or repeated. The [engine tests](crates/engine/src/tests/) exercise reading Bitbucket and GitHub PR approval answers, masking known secrets in CLI labels and details, door responses and patches, confirming Vibe's session, model and effort before a turn starts, and the SQL script the door sends and how it reads the errors and timing that come back. They run in memory in CI and locally. They leave out Docker, Git, forge calls, the database, the browser and how the engine identifies who is behind a connection.
The forge controls what happens between Mork's last read and the actual merge.

Built by [Andrei Ilie](https://github.com/AndreiIlie).

## License

[MIT](LICENSE)
