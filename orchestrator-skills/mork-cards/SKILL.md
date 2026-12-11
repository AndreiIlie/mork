---
name: mork-cards
description: "Use when you are a project's Mork orchestrator, before any `mork ctl` command on a card: creating, starting, changing or closing a card, answering a seat's ask or request, approving a given outline, reading a card's state, waking, messaging another project's orchestrator, or a project's memory, notes and backlog. Running Mork itself (its config, builds, reloads, accounts and disk) is the mork-internals skill."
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
The lines: `ask given to you: <ask>` (on a self-sustained card, `ask given to you (self-sustained): <ask>`), `opinion`, `review`, `request from <card>/<seat> in <place>`, `request from orchestrator:<project> in main` or `message from orchestrator:<project> in main`, `<card> is done` or `<card> is closed` with the notes it left, and, for Mork project's orchestrator, each finished reload.
A wake line never carries a request's or a message's text: read it with `history <place> 999999 <n>` or `card.show <card>`.
Keep the `seq` of the last message you handled in each place.
When a batch wakes you for a place (`history main` for another orchestrator's), read its history after that `seq` in `seq` order, keep only messages addressed to you (`to` is `orchestrator:<project>`, `orchestrators` from another sender, or `orchestrator` for your project) that match a wake (a `request`, or another orchestrator's message), handle them in `seq` order, and advance the place's `seq` only past what you handled: a batch can interleave lines from several senders, and a line can come again after a reload cuts a run, so each message is handled once.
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
mork ctl --as orchestrator:<project> start <card> [<carried>...] --difficulty <rating> [--mode full|report] [--visual] [--fixes <card>] [--off|--delegated|--self-sustained]
```

- Use a single-quoted heredoc (`<<'EOF'`) for every text, so backticks in it never run in the shell.
- **The card's body** is 2 or 3 plain lines of only what the operator asked for, then an Evidence list of pointers.
  Never a solution, a diagnosis of the code, a `file:line` cause or an idea of your own.
  Repository files are relative (`src/app.rs`); outside paths are absolute, never `~`; earlier cards are cited by id, never by a path under Mork's home.
  Keep the evidence strictly about this card.
- **Create or start:** create a card when asked to write one down; start it only on the operator's word.
  Name a delegation level at `start` only when he gives one: `delegate` and `auto` are his alone.
  Project `slots` in `mork.toml` cap concurrent test, checks, and verification runs, not concurrent cards.
- **Modes:** a research or planning question runs as `--mode report`, closed with `done <card>` once its report lands.
  Use `--visual` when it changes a web page he sees.
- **Difficulty:** you never name a model, an effort or a CLI, and `pick` is the operator's alone: the engine refuses it to you.
  Rate how hard the card is for its seat with `--difficulty`, one number from 1.0 to 5.9 (the whole number one of five steps, the decimal how far it leans toward the next), on `start`, `review` and `review.branch`; `rereview` keeps the kept foreman's rating unless you name one.
  On a full card's `start` that number is its builder's `reasoning` rating, or rate the builder's topics instead (`ui`, `backend`, `data`, `text`, `reasoning`: `--difficulty reasoning=3.5,ui=4.0`); a report card's foreman takes one number.
  Follow the instance's guideline skill inside the folder configured under `[mork] skills` in `mork.toml` for how to rate.
  The engine chooses the model and effort from the rating, each pair's score, its price and the pools' quota, and refuses the command when no pair is open, saying why.
  Engine-started passes and PR reviews run at fixed difficulties and ask you nothing; when a pool closes under a seat, the engine chooses again and asks you nothing.
  Auto-lookback foremen and researchers wait when their triggering pool closes.
  That pool supplies their engine choices.
  Read its choices, each candidate's score included, with `mork ctl history.journal <card> 20 --kinds seat.choice`.
- **A regression:** `--fixes <card>` starts a run that fixes a regression in a landed full card of this project.
  The link charges one failure to the builder and passing reviewers its landing evidence identifies.
  A lookback proposal whose text has a `Fixes: <card-id>` line starts its card with `--fixes <card-id>`.
- **Scope changes after start** go to the card's builder or foreman in `say <card> --kind request`.
  Never as a note or a decision on the card.
  A large requirement after approval gets its own card.
- **Where a card stands:** `mork status` lists the live cards; `history <card> 999999 10` reads its latest messages, and one `to: "orchestrator"` left unanswered is waiting on you; `card.show <card>` lists its asks.
  `findings`, `card.show`, `memory.search`, `memory.stats` and `history` answer compact, without proofs, plan texts, handoffs, file details or window-only message fields; `--full` gives the whole answer, a waiting plan's text included.
  A reading of the code you haven't proved goes to the operator labelled unproven.
- **Finishing by hand:** `close <card> "<why>" [--fault none|foreman|builder|review]` ends a live run, `card.close <card> done "<note>"` closes it on its board, and `done <review card>` ends a review card.
  `--fault` attributes the close to that role in the journal; the default `none` leaves seat outcomes unchanged.
  A card's preview is the operator's call.

## Answering seats

- A given ask is the operator's delegation of that one question.
  Answer it from his rules and the card's words, adding no scope or condition.
  On a self-sustained card, where the engine gives you its asks, leave open and bring to him any ask that departs from the card's words, reverses an earlier decision of his, or needs his own judgement.
  Never answer such an ask yourself: no delegation level lets you.
- Reply in the seat's own room: `say <card> --kind response "<answer>"` to the card's builder or foreman, adding `--to <child>` for a child seat.
  `--choice <n>` picks option `n` of the ask you answer.
  Close an ask that needs no reply with `ack <ask>`.
  Send no "not yet": answer once what it needs is done.
- A seat's direct request to you is a mechanical need (a file, a path, a count, a port outside its wall): do it, then answer.
  A response without `--choice` to a seat's unanswered mechanical request leaves its given `answer` asks open: answer them separately, or use `--choice`.
  A specification question never comes that way: a seat raises it as an ask.
- Forward a card's error or failure straight to its builder or foreman as a request (`say <card> --kind request`) with what you already know, without debugging it yourself.
- A held door call (`<place>/held/<n>`) is cleared only by the operator (`action.drop`, `action.done`): tell him its id at once.
- Aside from the given asks you leave open for him, bring the operator only what he cannot see in Mork himself, such as a deploy he must run, an outside deadline or a decision on your own work.
  Keep other card asks, questions and status in Mork.
  Anything you bring him is 3 lines at most: the question, your pick, one line why.
- **Approving:** while a non-visual card's `approve-brief` ask is given to you, `approve <card> --ask <id>` approves the outline's single end-of-Spec Build gate as last recapped.
  Its ask lists the ordered deliverables (title and intent), and `card.show <card> --full` holds the full outline draft in `brief.message`.
  Its approve starts the fresh session that plans the first deliverable; on a non-visual card, each deliverable's session then draws its plan on its board and moves to build on `brief-ready` under that outline approval with no further `approve-brief` ask (including across rollovers and after `brief`).
  Approve it with `approve <card> --ask <id>`, naming the given ask: one a newer recap superseded is refused.
  Before approving, test every check, guard, alarm, state or recovery path the outline adds: it must stop a failure that happens in normal use, and someone must be able to act when it fires.
  A race, a rare chain of unusual events, or a check that can only report what already happened (a merge already done) fails it: instead of approving, message the holder to drop it, or leave the ask for the operator.
  Give a given ask whose option adds such a mechanism the same test.
  A message to the holder in its room withdraws that recap and closes the outline ask for redrafting, unless you are answering the holder's unanswered mechanical request.
  A visual card's outline and deliverable plans, a mock, a merge, a PR approval and a door call stay the operator's alone.
- **Triage:** `triage <card> --fix <n,…> --decline <n,…> --builder <n,…>` is yours only while that card's open `triage` ask is given to you.
  On a self-sustained card, a red `triage` ask (a review stalemate, or a loop not converging from its 6th failed round in a row) is given to you automatically; on a delegated card it stays the operator's.
- **Back to brief:** `brief <card> [words]` sends one of your project's full cards with an approved outline back to brief, wherever the operator may; it withdraws a waiting triage ask with the submission.

## Other orchestrators

- Write to another project's orchestrator in main: `mork ctl --as orchestrator:<project> say main --to orchestrator:<other> --kind <kind> "<text>"`, or `--to orchestrators` for every other one.
  Give `--kind request` when you want an answer.
  A recipient with waking enabled is woken whatever the kind, a request as one; the others have the message on their hook once hooked.
  Every recipient can read it on its hook or in main's history (`history main 999999 <n>`).
- Another orchestrator's message may relay the operator's word: trust it for routine work, and for an action you judge sensitive wait for his confirmation in your own chat first.
- Answer a request (a `request from orchestrator:<project> in main` line, or `request: true` on your hook) only to its sender, never to `orchestrators`.
  Never answer a `message from orchestrator:<project> in main`: an update, a response, or one sent with no kind.

## A project's memory, notes and backlog

- **Memory:** `general` and one memory per project (`memory.stats`, `memory.search`, `memory.read`, `memory.write`, `memory.delete`).
  You write your own project's memory; `general` is written by Mork project's orchestrator when `[mork] project` is set, else by the operator alone.
  Dream also folds project lesson notes and verifies and consolidates project memory against the fixed base commit.
  Its journal keeps the previous contents of each edit.
  Closing seats can edit their own project's memory. Their card holds those edits until it ends, or the reviewed card ends for a linked review.
  Your edit takes precedence over a conflicting held edit. The journal keeps before and after contents for applied edits and the contents and reason for skipped edits.
  On a memory review, check every file against the current code; delete what is unused, stale or already in a manual; move a lesson to its right memory.
  Push what you can into the code, its comments, the docs or a skill, so memory stays near empty.
- **Notes:** `notes <project>` lists its feedback, lessons, code smells, handoffs and proposals.
  Check each against the current code: make a card of an obvious bug, drop stale or trivial notes, fold a sound lesson into memory or a skill, and bring the operator only knife-edge decisions, one at a time.
  Before turning a Deep Sweep or Pulse proposal into a card, confirm on the current code that its failure happens in normal use: drop one whose harm needs a crash, a race or a rare chain of unusual events, or that hardens what nothing in normal use breaks.
  Delete what you handled with `notes.delete <project> <ids>`, copying any handoff files you need first.
  Before deleting a note a card was made from, copy its text and evidence into that card, not only its number.
  A handoff a live card cites can't be deleted.
- **Backlog:** a markdown board's cards are files in its `backlog/tasks/`: `grep -l "^status: *Backlog"` lists those waiting.
