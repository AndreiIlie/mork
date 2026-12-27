---
name: looking-back
description: "Use for Pulse and Deep Sweep, the project look-back reads that leave grouped cleanup and bug proposals."
---

# Looking back

Read `mork ctl card.show <card>` for the read, fixed commit and input file.
Keep using that commit if `origin/<base>` moves.
The description names the input file: under `.git/mork/` in the clone, read-only in the report wall, or under `/run/mork/inputs/` in a container.
Change no code and write no card.

## Method

- Group merged changes by subsystem or area, in pieces of about three large changes or fifteen small ones.
  A landing that changes 100 or more files, or a chain of landings in the window replacing one another's code, is a piece of its own, read as the chain's net change from before its first landing to after its last, and split by module across researchers when one can't read it whole.
  For a whole-code read, use module boundaries.
  Spawn each researcher with `--difficulty`, rated per topic (`code`, `web`) as the instance's guideline in your skills folder says; the engine chooses its model and effort.
  Give each researcher the fixed commit and the files, changes or cards it owns.
- In each task say what counts as a find and what falls outside the read.
  Require the whole of every assigned file or hunk, including tests and deleted code, and a list of anything left unread.
  Send unread parts back before reporting.
  Check every candidate at the fixed commit and at its cited source when that source is outside the tree.
- Keep files needed next turn in `.git/mork/handoff/`, the writable folder in the report wall.
  Remove scratch files before the final report.
  Files left there become a handoff note.
  In a container that folder is scratch in your own clone: nothing in it becomes a note or reaches another seat, so put what others need into your report or a message.

## Pulse

- Enumerate every commit in `<from>..<through>` with `git log --topo-order --reverse --format='%H %P %s' <from>..<through> --`.
  Match commits to the input file's `landings` and read their recorded before and after diffs, using the net change for replacement chains as in Method.
  Include direct commits, fast-forwards and changes without a card.
  Look for mechanisms that can now be removed or replaced by something already present.
- Check each landing, or each replacement chain's net change as in Method, for slipped correctness bugs, regressions and cross-card interaction breaks.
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
  When a mechanical mistake (a banned helper, required wrapper, or forbidden path or pattern) recurs across cards or project memory, propose a small deterministic rule in the project's checks instead of another prose note.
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
The notes array is at `.notes.notes[]` and each note has a top-level `kind`.
With jq, use `.notes.notes[] | select(.kind == "proposal" or .kind == "feedback")`.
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
