# What independent review caught after the tests were green

This page backs one claim in the [README](../README.md): when an agent builds a branch and runs its own tests, a fresh reviewer from another model family still finds real problems in close to half of the branches. It uses one data set only: the cards of this repository's own development (card ids `fac-N`), built with Mork by one person, me, between 2026-10-19 and 2026-11-29 UTC.

The numbers come from my local engine journal, which is not part of the repository. Nothing here is a benchmark and nobody else can rerun it without that journal. The method is listed at the end so the counting rules are checkable, and the caught bugs are cited by card, file and line so each can be read against the code.

## The headline

| | Count |
| --- | --- |
| Branches that went through review | 494 |
| Failed the first review round | 221 (44.7%) |
| Failed review in any round | 222 (44.9%) |
| Findings raised in all rounds | 788 |
| Findings per branch that failed in any round | 3.55 (788 over 222) |
| Findings fixed | 773 (98.1%) |
| Findings declined | 15 (1.9%) |
| Findings dropped, withdrawn or still open | 0 |

What each word means here:

- **Reviewed branch:** a card's branch review that returned at least one verdict. Two of 496 review cards are out: one still live, one closed before it returned a verdict.
- **Failed the first round:** the first verdict failed. One more branch passed rounds 1 and 2 and failed round 3, which is the 222nd.
- **After green tests:** on all 494, the builder had reported its work as built after running its own narrow tests. The engine's checks gate (rustfmt, comment rules, clippy, the crate audits, web checks) had passed before review on 390 of them, and on every branch since 2 November. Since the review and the full test suite became parallel, the suite runs beside the review instead of before it. Its result is journaled only for the newest 13 branches: all 13 passed, and 7 of them failed review anyway.
- **Finding:** one raised finding with a file, a line and a proof, counted once however many rounds listed it. A failed round also lists findings still open from an earlier round, so adding up every round's list counts those twice (856 listed findings over 222 branches would read 3.86, which is why this page does not use it).
- **Declined:** the foreman or the orchestrator closed the finding with a stated reason instead of fixing it.

## The model-tracked subset

The journal records which model ran a seat only from 2026-11-17 (card `fac-534`). The 199 branches reviewed from then on can be grouped by the model that built them.

| Builder family | Failed round 1 | Rate |
| --- | --- | --- |
| Claude | 17 of 33 | 51.5% |
| Codex (GPT) | 69 of 121 | 57.0% |
| Gemini (via Antigravity, `agy`) | 40 of 45 | 88.9% |
| All | 126 of 199 | 63.3% |

The 295 earlier branches, with no model recorded, failed round 1 in 95 cases (32.2%).

The family is the model of the card's foreman seat at its first recorded turn. Read these rows with the caveats below. They say nothing about which model is better.

## Caveats

- **Selection bias.** The tracked branches are 13 days of a 41-day record, and the families did not run over the same days or on the same work. 42 of the 45 Gemini branches ran between 21 and 25 November. The median diff was 15 files for Gemini, 12 for Codex and 5 for Claude. A third of the Claude branches (12 of 33) ran on 17 November alone, when the failure rate that day was 25%.
- **Review standards tightened.** The first-round failure rate was not stable over the weeks, and it rose sharply as the tracked period began.

  | ISO week (UTC) | Failed round 1 | Rate | Findings per branch that failed round 1 |
  | --- | --- | --- | --- |
  | 43 (19 Oct) | 39 of 93 | 41.9% | 2.15 |
  | 44 | 19 of 49 | 38.8% | 1.63 |
  | 45 | 20 of 64 | 31.2% | 2.45 |
  | 46 | 15 of 74 | 20.3% | 2.33 |
  | 47 | 44 of 84 | 52.4% | 4.45 |
  | 48 (to 29 Nov) | 84 of 130 | 64.6% | 4.67 |

  The rise is consistent with reviewers becoming stricter, but it is not proof of it: branch size and difficulty also vary by week, and the table cannot separate the two. It does show why 63.3% for the tracked subset and 44.7% for everything should not be compared with each other.
- **The family is the foreman seat's.** On 55 of the 199 branches the foreman handed implementation to a builder child, and on 50 of those the child ran on another family. Crediting the builder child instead gives Claude 39 of 60, Codex 48 of 95 and Gemini 39 of 44.
- **Reviewer families are not in these figures.** The configuration pairs a builder with reviewers of another family, but I did not count how often that held for the 494. The first-round rate measures independent blind review, not cross-family review alone.
- **A finding is not a proven defect.** Each finding carries a proof the reviewer ran or traced, and 98.1% were fixed, but the count says nothing about how many would have reached a user.
- **One author, one repository, one stretch of weeks.**

## Bugs it caught

Each case: the green state the builder reached, what the reviewer wrote, and what the fix was. Quotes are from the review card's findings, trimmed only where marked. Builder and reviewer families are named, since they differ in every case below.

### Early `done` restarted a paid pass (fac-789)

Card: scheduled and automatic maintenance passes. Builder: Codex. Reviewers: Claude, three of four found it independently. Round 1 failed with 6 findings, round 2 passed.

- Finding at `crates/core/src/lifecycle/stops.rs:305`: "An early `done` on an engine-started (scheduled or auto) pass writes no baseline, so the trigger starts the same pass again at the next tick. Each early done spends another unattended run's quota, and a scheduled pass can't be dismissed with done."
- Why the tests missed it: they covered `close` on such a pass and never `done`. The reviewer's proof was a test that sent `done` and ticked, and it failed with a second pass live.
- Fix: both ways of ending a pass now reset the baseline. A production defect: each early `done` would have spent quota again.

### A test that passed with its filter deleted (fac-789)

Finding at `crates/core/tests/project_passes.rs:202`: the account-switch quota test "still passes when the gate ignores the Claude account entirely". The two fake accounts were named "old" and "live", and `live` sorts before `old` in the sorted map, so the lookup found the right row with or without the filter. The reviewer replaced the filter with `true` in a scratch copy and the test still passed. Fixed by testing with the old account alone. The production filter was correct at that head: the finding is that no test would have noticed it breaking.

### A secret test that never exercised the escaped case (fac-792)

Card: editing the configuration file from the web settings page. Builder: Codex. Reviewers: Claude. Three rounds, 10 findings, all fixed.

- Finding at `crates/engine/src/runtime/settings.rs:63`: the new test "still passes with invalid_config_command's input redaction disabled". It put the secret in a map key, where the parser prints it raw, so the final mask caught it either way. "No test sends a secret where serde escapes it, so removing the redaction would go unnoticed and an escaped secret would reach the browser."
- With the redaction disabled in a scratch copy, the same secret sent as a value reached the browser unmasked. The production code was correct, and the fix added the value case to the test.

### Clicking Auto then Manual deleted saved settings (fac-792)

Finding at `web/src/settings/Projects.tsx:21`: "Clicking Auto on a pass and then Manual deletes the pass's hidden thresholds when the section is saved." The page cleared the four thresholds on the click, in the browser, instead of in the engine as the plan said. Two reviewers found it, one by driving the built page in a headless browser over a fake bridge. Fixed by moving the clearing into the engine. A production defect: silent loss of saved configuration.

### The proof slot shifted by one (fac-705)

Card: review triage fixes. Builder: Gemini. Reviewers: Codex, all three blind reviewers found the first two. Four rounds, 9 findings, all fixed.

- Finding at `crates/core/src/reviews/triage.rs:41`: removing a duplicated finding number from a verdict moved finding 3 to position 2, so the fixer was told to read proof file `2-*` while the copied file was `3-*`. The builder's own new test asserted the shifted position, so the bug was written into the test.
- Fix: keep the verdict's original positions beside the deduplicated list. A production defect: the fixer would have been pointed at the wrong proof.

### Adopted PR reviews treated as local ones (fac-705)

Finding at `crates/core/src/reviews/responses.rs:26`: "Adopted PR reviews bypass PR thread-reply checks and forge actions on resolve --dropped". An adopted PR review has both a parent card and a PR, and the code read a parent card as meaning no PR. A reviewer could drop a finding locally while the PR thread stayed open on the forge. The plan carried the same wrong assumption, and no test combined the two properties. Fixed with a gate that checks both.

### A fix that lost data on upgrade, then a shim (fac-705)

The round 2 fix added a field to a stored record with a default and migrated nothing. Finding at `crates/core/src/reviews/verdict.rs:149`: after an upgrade, an interrupted proof copy would recover with an empty list and "loses the round's findings from triage", leaving them open and blocking later passes. The round 3 fix added a fallback, and the next finding at `verdict.rs:150` called that "a permanent backward-compatibility shim", which the repository's rules forbid. Round 4 stored the extra positions only when deduplication changed something, with no fallback. Each of the last two rounds corrected the fix from the round before.

### A regression test that passed on the unfixed code (fac-803)

Card: fix the router's partner-synergy bias. Builder: Codex. Reviewers: Claude. Round 1 failed with this one finding, round 2 passed.

Finding at `crates/core/tests/routing.rs:223`: the proof "still passes with the fix disabled". The test compared two snapshots' partner maps, then routed on hand-set outcomes, so the eight added wins never reached the code under test. The reviewer checked out the unfixed base's source onto the candidate and the test passed. The fix routes on both full snapshots, and the reviewer confirmed the new test fails against the unfixed code. The fix itself was sound; the guard meant to protect it could not have caught its reversal.

### Dropping the planner's learning rows (fac-806)

Card: an earlier contextual auto-routing core (since replaced by the Elo and quota-priced scorer in `crates/core/src/agents/choice.rs`), which picked each seat's model and effort from quota price and past outcomes. Builder: Codex. Reviewers: Claude. Two rounds, 10 findings, all fixed.

- Finding at `crates/core/src/routing/observe.rs:98`: the builder wrapped planner learning in a builder-match guard, so "Verified runs with an approved planner but no matched builder lose their planner row, which the base kept."
- Why the tests missed it: the suite had no case for a verified run without a matched builder, which is what a visual card's baseline, a resubmission before round 1 or a superseded round produces. The reviewer counted it on the real journal: 3 of the 11 verified planner runs from card 736 to 804 would have lost their row. It began as a reviewer's non-blocking note, and the review foreman sent it back for a count against the plan's exact words.
- Fix: planner learning no longer depends on the builder match, with a regression test for that shape. A production defect: 3 of 11 recent planner runs would have taught the router nothing.

### A gate no test could fail (fac-806)

Same card, builder and reviewers.

- Finding at `crates/core/src/routing/choose.rs:111`: letting closed-pool candidates set the safety gate's best lower bound "passes every mork-core test". The reviewer proved it by mutation in a scratch copy: with the filter removed, a closed top-rated pool could rule out every open model and leave a seat with no pick.
- Why the tests missed it: the test that closes a pool asserted prices only, and the test that gates an arm never closed one.
- Fix: a test where a closed candidate must leave the winner unchanged. The code was correct at that head, so this one is a missing guard, not a live defect. Both fac-806 cases are told in the [walkthrough](walkthrough-fac-806.md).

## Method

These are the reads I used, in order. All are `mork ctl` commands on my local engine, and the figures are a snapshot taken on 2026-11-29 UTC before card fac-794's first verdict (09:32). Cards still open then (fac-794 and this card's own fac-813) are not counted.

1. Enumerate cards `fac-1` to `fac-812` with `card.show fac-N`. Keep each card that has a review card named `branch-factory-fac-N`: 496 of them. Thirteen older cards (`fac-92` to `fac-115`) used `review-fac-N` cards, which stored no findings and are left out.
2. For each of the 496, read its journal with `history.journal branch-factory-fac-N 200 --kinds review.verdict,review.resolved,review.asked,review.superseded,review.ended,card.start`, paging back until nothing is left.
3. Count a reviewed branch as a review card with at least one `review.verdict` row. That removes two of the 496 (fac-794, still open, and fac-805, closed before any verdict) and leaves 494. Count it as failing round 1 when its first verdict row has `passed` false.
4. For those 494, count findings from `findings fac-N`, one per raised finding, and match each to its `review.resolved` row: fixed when neither `declined` nor `dropped`, declined when `declined`.
5. For the tracked subset, read `history.journal fac-N 200 --kinds cost` and take the model of the first cost row whose seat is `fac-N/foreman`. Map it to a family by the model name: Claude, GPT (Codex), Gemini.
6. For the weekly table, group the first verdict's time by ISO week in UTC.
