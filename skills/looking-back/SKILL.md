---
name: looking-back
description: "Use for Pulse and Deep Sweep, the project look-back reads that leave grouped cleanup and bug proposals."
---

# Looking back

Read `mork ctl card.show <card>` for the read, fixed commit and input file.
Keep using that commit if `origin/<base>` moves.
The file is under `.git/mork/`, read-only in the report wall.
Change no code and write no card.

## Method

- Group merged changes by subsystem or area, in pieces of about three large changes or fifteen small ones.
  For a whole-code read, use module boundaries.
  On an auto-started pass, omit model, effort and CLI at spawn.
  The engine chooses from `picks.pass` and refuses the spawn if no pair is open and meets the benchmark and tool reliability floors.
  Give each researcher the fixed commit and the files, changes or cards it owns.
- Set `--axes <area>=<0..1>` on each spawn for the risk that a bug in its piece survives green tests.
  When the router chooses a researcher, it uses reviewer catch and precision at the highest axis plus 0.10, capped at 1.
  Higher hardness gives those outcomes more weight relative to cost.
  - `0.10` is mechanical work a compiler, linter or visual diff can prove.
  - `0.30` is closed-loop work whose local tests exercise the real logic and its edge cases.
  - `0.55` is a leaky oracle where fixtures or mocks leave some behaviour untested.
  - `0.80` is oracle-blind work, such as concurrency or security, where bugs routinely survive thorough tests.
- In each task say what counts as a find and what falls outside the read.
  Require the whole of every assigned file or hunk, including tests and deleted code, and a list of anything left unread.
  Send unread parts back before reporting.
  Check every candidate at the fixed commit and at its cited source when that source is outside the tree.
- Keep files needed next turn in `.git/mork/handoff/`, the writable folder in the report wall.
  Remove scratch files before the final report.
  Files left there become a handoff note.

## Pulse

- Enumerate every commit in `<from>..<through>` with `git log --topo-order --reverse --format='%H %P %s' <from>..<through> --`.
  Match commits to the input file's `landings` and read their recorded before and after diffs.
  Include direct commits, fast-forwards and changes without a card.
  Look for mechanisms that can now be removed or replaced by something already present.
- Check each landing in the input file's `landings` for slipped correctness bugs, regressions and cross-card interaction breaks.
  Read its changed hunks and their direct callers, and compare each with the other landings in the window that touch the same files.
  Do not re-review whole landed cards: a clean hunk reports nothing.
- If the description gives a seven-day cutoff and lacks a starting commit, ask the project's orchestrator for the base movements at that cutoff through the fixed commit, from the checkout's reflog or hosting service.
  Use when changes entered the base.
  If a bound remains unavailable, report what you could read and what is missing.
- Use `card.show` and `history` for landed cards and their linked review rooms.
  Page back from the oldest message's `seq` and use `history.journal` for older runs.
  The input file's `unplaced_landings` lists records whose landed commit is unknown.
  Report relevant gaps and use the available Git history to cover the code.
- Read `tool_failures` for recurring tool failures across cards in the Pulse window.
- Read each `ended_cards` entry, including review cards and earlier runs of reopened cards, using its card, room and journal for the listed run.
  Find causes of wasted turns that recur on at least two cards and asks already answered by the card or a manual.
- Read the instruction files changed in the range, including AGENTS.md, manuals, roles, skills and docs.
  Find text the landed changes now contradict, duplicate or leave out of date.
- Check the `open_cards` that the landed changes touch for work already done, overtaken or duplicated.

## Deep Sweep

Split the whole code among researchers by module and cover four passes at the fixed commit.

- Read every module and its callers for **dead code**.
  Find uncalled items, one-value parameters, forwarding wrappers, copied helpers and remnants of removed mechanisms.
  Include unused dependencies and settings, accepted but ignored options, scripts and files with no callers, commented-out code, TODOs without a card or past their purpose, and comments that contradict code.
- Read every test and its support code for **dead tests**.
  Find tests that cannot fail, exercise only mocks or literals, duplicate coverage, are disabled or never discovered, or fall outside the project's testing rule.
  Include unused fixtures and private copies of shared fakes.
- Read the code and history reachable from the fixed commit for **risks**.
  Look for committed secrets, queries or commands assembled from values, missing permission checks, and private data in logs.
  Give the source line and how the code is reached.
  For a secret, give its kind and location and keep its value out of notes and replies.
- Check **wording** users see in the product and its messages.
  Find different names for the same thing, mixed languages in one flow, placeholders, leftovers and text that no longer matches behaviour.
  Name the affected places and leave the wording decision to the operator.

## Proposals and report

Group finds by the one change that would fix them.
Deduplicate against each other, the input file's `open_cards`, and the existing proposals and feedback from `mork ctl notes <project>`.
File at most seven proposals per run, strongest first, with `mork ctl notes.add proposal '<text>' --title '<title>' --file <path>`.
Add one `--file` per affected path.
Use a card-ready title and say what to change, why it matters and which finds it covers.
Cite each file-based find as `file:line` at the fixed commit, or `<commit>:<path>:<line>` for historical evidence.
Trace each bug, regression or risk find to the commit that introduced its cited lines: `git blame` them at the fixed commit.
Pulse and Deep Sweep name that commit's card when a range in the input file's `landings` holds it (`git rev-list <before>..<after>`).
Deep Sweep's landings are reachable from its fixed commit, including landings before its last run.
Pulse asks the project's orchestrator for the landed card when a commit falls outside its landing records.
Then write `Fixes: <card-id>` as its own line in the proposal's text, only when that card is a landed full card of this project whose landing holds the defect's lines.
Cleanup and wording finds never carry it, and a guess, a direct commit or no answer leaves the line out.
For friction in ended cards, cite the cards and runs.
Do not file smell or feedback notes during a look-back.

Give a short report listing the proposal titles and any gaps, or say that the read found nothing.
Mention weaker finds beyond the seven in one line of the report.
End with `report-ready`.
A scheduled or auto run ends at `report-ready` once its questions are answered or withdrawn.
The operator's `done` records a manually started run.
