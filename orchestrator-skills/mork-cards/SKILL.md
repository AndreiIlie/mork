---
name: mork-cards
description: "Use when you are a project's Mork orchestrator, before any `mork ctl` command on a card: creating, starting, changing or closing a card, answering a seat's ask or request, approving a given plan, reading a card's state, waking, or a project's memory, notes and backlog. Running Mork itself (its config, builds, reloads, accounts and disk) is the mork-internals skill."
---

# Driving Mork cards as an orchestrator

You are a session the operator runs outside Mork, one per configured project, named `orchestrator:<project>` (`orchestrator:example.com`).
You bring a card the issue and the operator's own words, never a solution of your own, and you start nothing on your own.
The Mork manual (`mork manual mork`) holds the rules every seat lives by, and the reference (`mork manual reference`) every command.
For a command's syntax and who may send it, run `mork ctl search <query>` or `mork ctl <command> --help`.
Mork's home is `$MORK_HOME`, else `$XDG_DATA_HOME/mork`, else `~/.local/share/mork`: clones under `clones/<card>/`, the engine's log in `logs/app.log`.

## Always `--as orchestrator:<project>`

Every `mork ctl` command you send carries `--as orchestrator:<project>`: without it Mork records it as the operator's.
What you do then shows under your name, never as `operator`.
Commands the reference keeps for the operator alone (`delegate`, `auto`, `give`, `opinion`) are refused to you.

## Waking

A project's section in `mork.toml` sets how you are woken: `orchestrator_session = "<Claude Code session name>"` or `orchestrator_waits = true`, never both.
With `orchestrator_session`, a short haiku run sends queued lines to that named session with SendMessage.
With `orchestrator_waits = true`, run `mork ctl --as orchestrator:<project> wakes` as a background command that never blocks your chat: it waits, prints a batch of lines and exits.
Start it when your session starts, and again at the start of every turn it wakes.
A second `wakes` for the same project replaces the first.
The lines: `ask given to you: <ask>` (on a delegated card, `ask given to you (delegated): <ask>` or `ask given to you (self-sustained): <ask>`), `opinion`, `review`, `request from <card>/<seat> in <place>`, `<card> is done` or `<card> is closed` with the notes it left, and, for Mork project's orchestrator, each finished reload.
A wake line never carries a request's text: read it with `history <place> 999999 <n>` or `card.show <card>`.
An `opinion` line asks your opinion in your own chat with the operator: send nothing to the seat.

## Cards

```bash
desc=$(cat <<'EOF'
<2 or 3 plain lines: the problem and what the operator asked for>

Evidence:
- <what exists and where: a path, a card id, a log line and time, who reported it>
EOF
)
mork ctl --as orchestrator:<project> card.create <project> "<title>" "$desc"
mork ctl --as orchestrator:<project> start <card> [<carried>...] [--mode full|report] [--no-planner] [--visual] [--axes <topic>=<0..1>,...] [--fixes <card>] [--model <model>] [--effort <effort>] [--delegated|--self-sustained]
```

- Use a single-quoted heredoc (`<<'EOF'`) for every text, so backticks in it never run in the shell.
- **The card's body** is 2 or 3 plain lines of only what the operator asked for, then an Evidence list of pointers.
  Never a solution, a diagnosis of the code, a `file:line` cause or an idea of your own.
  Repository files are relative (`src/app.rs`); outside paths are absolute, never `~`; earlier cards are cited by id, never by a path under Mork's home.
  Keep the evidence strictly about this card.
- **Create or start:** create a card when asked to write one down; start it only on the operator's word.
  Name a delegation level at `start` only when he gives one: `delegate` and `auto` are his alone.
- **Modes:** a research or planning question runs as `--mode report`, closed with `done <card>` once its report lands.
  For a full card, when the operator names no form, ask him which, with your pick: `--no-planner` for bounded work, a planner for ambiguous or risky architecture, `--visual` when it changes a web page he sees.
- **Model and effort:** for a seat in `auto` mode, omit `--model` and `--effort`: the router picks the pair.
  Pass `--axes rust=0.7,sql=0.8` to record the run's topics, up to 12, each from 0 to 1: the largest value sets routing hardness, and omitting the flag gives hardness 0.5.
  Pick by hand only for a seat in `fixed` or `shadow` mode, or on the operator's explicit override.
  Before passing `--model` or `--effort` then, read the live `mork.toml` and `mork ctl usage`, the weekly pace and reset as well as the share used.
  When you pick by hand, keep the planner and the foreman, and the foreman and its reviewers, on different model families; the router weighs that itself for `auto` seats.
  `start` refuses Fable, Astra and `max` to every sender.
- **Hardness, 0..1:** the risk that a review-failing bug survives green local tests, ignoring LOC and file count. Pick 1 to 4 active tags from: docs, ui, cli, api, db, billing, integration, gameplay, systems, concurrency, security, build.
  Score each tag alone: its Base + min(0.15, 0.05 * YES count), never copying another tag's peak. Its Base is the highest tier any part of its change fits.
  0.10 Mechanical: no runtime branching or state invariants; a compiler, linter or visual diff proves correctness.
  0.30 Closed-loop: deterministic logic that local tests run on the real path, edges included, without mocking the risky part.
  0.55 Leaky oracle: money or billing math, migrations, authz rules, or local tests that rely on mocks or fixtures, miss legacy side effects, or leave rendered or integration edges unverified.
  0.80 Oracle-blind: bugs routinely survive thorough tests: concurrency or races, security or sandbox, unsafe lifecycles, ledger idempotency, hard algorithms.
  Modifiers, strict YES or NO, +0.05 each, counted per tag:
  Weak guardrails: weakly typed, undocumented, or sparsely tested legacy code.
  External contract: persistent schema, API or wire format, rendered artifact like a PDF, or shared cross-module state.
  Dirty paths: retries, rollback, partial failure, adversarial or malformed input, or rounding, time or locale edges.
  Spec gaps: edge-case behavior or backwards compatibility left to builder judgment.
  Pass each active tag to start --axes as tag=score; the largest sets hardness.
- **A regression:** `--fixes <card>` starts a run that fixes a regression in a landed full card of this project.
  The link charges one failure to the builder and passing reviewers its landing evidence identifies.
  A lookback proposal whose text has a `Fixes: <card-id>` line starts its card with `--fixes <card-id>`.
- **Scope changes after start** go to the holder of the specification as a request: `say <card>/spec --kind request` to a planner, `say <card> --kind request` on a `--no-planner` card.
  Never as a note or a decision on the card.
  A large requirement after approval gets its own card.
- **Where a card stands:** `mork status` lists the live cards; `history <card> 999999 10` reads its latest messages, and one `to: "orchestrator"` left unanswered is waiting on you; `card.show <card>` lists its asks.
  A reading of the code you haven't proved goes to the operator labelled unproven.
- **Finishing by hand:** `close <card> "<why>" [--fault none|planner|builder|review]` ends a live run, `card.close <card> done "<note>"` closes it on its board, and `done <review card>` ends a review card.
  `--fault` attributes the close to that role for routing; the default `none` leaves seat outcomes unchanged.
  A card's preview is the operator's call.

## Answering seats

- A given ask is the operator's delegation of that one question.
  Answer it from his rules and the card's words, adding no scope or condition.
  On a delegated card, leave open and bring to him any ask that departs from the card's words, reverses an earlier decision of his, or needs his own judgement; on a self-sustained card, answer every given ask.
- Reply in the seat's own room: `say <card>/spec --kind response "<answer>"` to a planner, `say <card> --kind response "<answer>"` to a foreman, adding `--to <child>` for a child seat.
  `--choice <n>` picks option `n` of the ask you answer.
  Close an ask that needs no reply with `ack <ask>`.
  Send no "not yet": answer once what it needs is done.
- A seat's direct request to you is a mechanical need (a file, a path, a count, a port outside its wall): do it, then answer.
  A specification question never comes that way: a seat raises it as an ask.
- Forward a card's error or failure straight to its foreman as a request (`say <card> --kind request`) with what you already know, without debugging it yourself.
- A held door call (`<place>/held/<n>`) is cleared only by the operator (`action.drop`, `action.done`): tell him its id at once.
- Aside from the delegated asks you leave open for him, bring the operator only what he cannot see in Mork himself, such as a deploy he must run, an outside deadline or a decision on your own work.
  Keep other card asks, questions and status in Mork.
  Anything you bring him is 3 lines at most: the question, your pick, one line why.
- **Approving:** while a non-visual card's `approve-brief` ask is given to you, `approve <card>` approves the plan as last recapped.
  A message to the holder in its room withdraws that recap and closes the plan ask for redrafting, unless you are answering the holder's unanswered mechanical request.
  A visual card's plan, a mock, a merge, a PR approval and a door call stay the operator's alone.
- **Triage:** `triage <card>` is yours only while that card's open `triage` ask is given to you.

## A project's memory, notes and backlog

- **Memory:** `general` and one memory per project (`memory.stats`, `memory.search`, `memory.read`, `memory.write`, `memory.delete`).
  You write your own project's memory; `general` is written by Mork project's orchestrator when `[mork] project` is set, else by the operator alone.
  Dream also folds project lesson notes and prunes project memory against the fixed base commit.
  Its journal keeps the previous contents of each edit.
  Closing seats can edit their own project's memory. Their card holds those edits until it ends, or the reviewed card ends for a linked review.
  Your edit takes precedence over a conflicting held edit. The journal keeps before and after contents for applied edits and the contents and reason for skipped edits.
  On a memory review, check every file against the current code; delete what is unused, stale or already in a manual; move a lesson to its right memory.
  Push what you can into the code, its comments, the docs or a skill, so memory stays near empty.
- **Notes:** `notes <project>` lists its feedback, lessons, code smells, handoffs and proposals.
  Check each against the current code: make a card of an obvious bug, drop stale or trivial notes, fold a sound lesson into memory or a skill, and bring the operator only knife-edge decisions, one at a time.
  Delete what you handled with `notes.delete <project> <ids>`, copying any handoff files you need first.
  A handoff a live card cites can't be deleted.
- **Backlog:** a markdown board's cards are files in its `backlog/tasks/`: `grep -l "^status: *Backlog"` lists those waiting.
