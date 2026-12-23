---
name: picking-models
description: "Use before rating a seat with `--difficulty`, a full card’s deliverables with `deliverables`, its review foreman with `review` or a returned fix with `fix_difficulty`. Covers builders, foremen, reviewers and researchers, the 1.0 to 5.9 scale and each topic’s ladder."
---

# Rating difficulty

When you start a seat you say how hard its task is.
The engine picks the model and effort from that.

## Start low

- Start at step 1.
  Move up a row only while the task fits that row's words better than the row below.
  When two rows fit, take the lower.
- Most tasks are step 1 or 2.
  Step 3 is a feature with decisions of its own.
  Steps 4 and 5 are rare.
- A step-2 rating already gets a strong model at moderate effort.
  A higher step buys more effort at a higher quota price, and buys nothing a task doesn't need.
- These never raise a rating: the task's importance, the domain it lives in, its size alone, how long its discussion took, a wish for a safer model or reviewer, and questions the plan leaves open (fix the plan first).

## The number

- Write `x.y`, from 1.0 to 5.9, for every topic the task has.
- `x` is the step: the row of the seat's ladder that fits the task.
- `y` is how far the task leans toward the next step: `.0` barely in its step, `.9` almost the next one.
  Always write it.
- Write `.0` to `.4` unless one of these pushes it higher, and you can name which: more parts touched, thinner tests around the change, a mistake that would be harder to spot.
- Rate how capable a model the task needs, not how big it is.
  The same edit in 200 files is step 2.
  One line in the order two locks are taken is step 5.
- Rate the difficulty of the actual edit, not the domain it lives in: a simple, directly tested fix inside auth, payments, or a sandbox wall is still step 1 to 2, not step 5.
- The hardest topic alone decides the pick.
  Rate each other topic for what it holds itself.
  Split along a chain of work or by feature, never by layer: two halves of one feature stay with one builder.
- A builder never gets a task whose right result is undecided.
  That is a gap in the plan, and the plan is fixed first.

## Builder

Whoever starts a full card rates the first session's specification check with `start --difficulty`.
A bare number there rates `reasoning`, or supply builder topic ratings.
That first session rates every deliverable in `deliverables`, one `Title | Intent | Difficulty` row for each.
Give every relevant builder topic, for example `backend=3.5,reasoning=3.0`.
A bare number is refused here.
Outline approval and each rollover use the recorded rating.
The outline recap and intermediate `built` pass a handoff without rating the next session.
The review foreman rates a fix in `fix_difficulty` on a `review-fail` that returns a round to our card's builder.
Report and look-back foremen use the `Reasoning` column as a bare rating.

| Step | Reasoning | Backend | UI | Data | Text |
| --- | --- | --- | --- | --- | --- |
| 1 | Names the change and its place, or behaviour already written down. One deliverable, nothing to decide | One known spot: a rename, a constant, a fix whose place is given, a field beside its like | A label, a colour, a token, or a control moved within its screen | A read or write through a query that exists, or a column like those beside it | A line, or a paragraph rewritten from known facts |
| 2 | A few deliverables that follow patterns that exist, or one small decision to agree | One more of a family that exists, or the same decided change in many places | One more control or screen of a kind that exists | A query or index like those beside it | A section rewritten from known facts |
| 3 | A feature with decisions to agree. Several deliverables inside one part | A new feature with a few decisions of its own, inside one part | A new screen or form with its own layout and states | A new table with its queries, or a schema change with a simple backfill | A new page, its facts gathered from a few places |
| 4 | Work across several parts: the order of deliverables matters and the card leaves gaps the specification must close | A restructure with behaviour kept, or a feature across several parts | Many states, responsive layout, keyboard and screen-reader support, or several linked screens | A migration that is backfilled and verified, or a heavy query that must stay fast on a large table | A document whose many facts must be gathered, ordered and explained |
| 5 | The right result has to be worked out: an open design, rules that pull against each other, or a change to what other parts stand on | The result is known and a mistake hides even after tests run: concurrency, crash recovery, or a subtle bypass across a security boundary (not a simple, directly tested fix inside one) | An exact picture to match across screens, or behaviour a screenshot does not show: focus, timing, animation | Live data changed in place, with no downtime and a way back | Text where a wrong word costs: a rule agents obey, a message to people outside |

## A review card's foreman

Rated by the card's builder when it submits the final build.

| Step | The build |
| --- | --- |
| 1 | A small change, or a pattern followed in a few spots. One topic |
| 2 | A pattern followed widely, or a small feature with its tests. Correctness and at most one more topic |
| 3 | A feature's worth of change, with decisions to check against the plan |
| 4 | Spread across several parts. Findings will have to be weighed against each other, and a second round is likely |
| 5 | A mistake would hide in it, or the plan itself has to be questioned |

## Reviewer

After selecting required topics and identifying kept reviewers, the review card's foreman rates every needed new reviewer independently from the diff, per topic, before spawning any of them.
Issue their spawn commands one at a time in descending numeric difficulty, waiting only for each command to return and never for a review to finish, with ties in either order.
Existing kept reviewers are neither re-rated nor replaced; this applies to our branch and PR reviews and to colleague PR and branch reviews, including new topics in later rounds.

| Step | Correctness | Design and simplicity | Money, permissions or data integrity | Performance |
| --- | --- | --- | --- | --- |
| 1 | A few lines or a pattern followed, the behaviour plain from the diff and its tests | Nothing structural changes, or one function in a shape that exists | Reads only, or a write through a path that is already guarded | No loop or query changes, or a query like its neighbours |
| 2 | New behaviour inside one part, with tests that show it | A new component or module in a shape that exists | A new write or check beside guarded ones, in their shape | A loop or query on a small table, or new work off the hot path |
| 3 | New behaviour with branches and edge cases to trace | A new module or a new abstraction | A new query, column or permission check | A new query on a large table, or new work on every request |
| 4 | Behaviour spread across parts, with state handed between them | A restructure: boundaries move | A migration, or a new path for money or permissions | A hot path restructured |
| 5 | A mistake would not show when run once: timing, recovery, order | A new foundation other parts will sit on | Live data changed in place, or a security boundary moved | Not used |

## Researcher

| Step | Code | Web |
| --- | --- | --- |
| 1 | One lookup, or one flow traced through a few files | One fact from a known page, or a documented how-to from official pages |
| 2 | Several flows traced, or how one feature works inside a part | Two or three options compared from official pages |
| 3 | How a feature works across a part | A few options compared from several sources |
| 4 | A question across the whole repository or its history | A survey where sources are thin or disagree |
| 5 | The cause of behaviour nobody can explain | A judgement on unreliable or conflicting sources that a design will rest on |

## Caps and fixed difficulties

- Reviewer, performance: capped at 3.9.
- Foreman of a look-back pass: Pulse 2.5, Deep Sweep 3.5, Dream 2.5.
- Foreman of an automatic PR review: 3.0.
