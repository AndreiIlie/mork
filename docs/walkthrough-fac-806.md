# One card from spec to merge: fac-806

This follows a single card through Mork, with the real timestamps and the real objections, to show what the process does. I picked fac-806 because its plan was challenged hard, its code was reviewed by another model family, and it landed in one afternoon without anyone stepping in. For the counts across all my cards, see [what independent review caught](review-evidence.md).

All times are UTC on 2026-11-28. Quotes are from the card's rooms and review findings.

> Historical note: fac-806 ran under Mork's earlier separate planner and second-model plan-challenge flow (since simplified to a single builder holding brief and build), and built an earlier Bayesian auto-router (`routing/choose.rs`, since replaced by the Elo and quota-priced scorer in [`crates/core/src/agents/choice.rs`](../crates/core/src/agents/choice.rs)).

## The card

fac-806 is the first stage of contextual auto-routing: a router core with a hardness input, live quota reservations, safe exploration of untried models and clean outcome records. It changes how Mork picks a model and effort for each seat: choose the cheapest pair likely to finish cleanly, price the subscription quota each choice would burn, and learn from review and test outcomes. The earlier router treated every card as equally hard, priced a pool at its floor whenever it had spare weekly quota, cut a pool off abruptly at 60% of its five-hour window, and ignored seats already running when pricing a new launch.

It landed as 6 commits, 54 files, +1,902 and -262 lines, with four new modules in `crates/core`.

## Who played which seat

| Seat | Family | Model and effort |
| --- | --- | --- |
| Planner | Claude | claude-fable-5-2, high |
| Scouts (3 researchers) | Codex | gpt-6.2-sol, xhigh |
| Foreman and builder | Codex | gpt-6.2-astra, xhigh |
| Review foreman and 4 blind reviewers | Claude | claude-opus-5-5, xhigh |

The planner and the foreman were different families, and so were the builder and the review panel. The router this card builds ran in shadow mode, scoring silently, so these seats came from the configuration.

## 1. The specification (18:25 to 18:58)

The card started at 18:25:18. The planner spent its first 16 minutes on scouting: three Codex researchers read, in parallel, the start and close commands and the journal's run facts, the quota readings and pool code, and the outcome and attribution rules. Their reports found, among other things, that Claude Max exposed no five-hour reading, that Codex's five-hour value was a placeholder, and that nothing inside the wall could give a measured dollars-per-quota-point figure. The planner asked the project's orchestrator (the session I run outside Mork) for those rough ratios, and used the answer to seed the cold-start price table in `crates/types/src/config/bench.rs`.

No specification question reached me. Every recap opened with "Nothing asked.", and the card holds no decisions of mine. I switched the card to delegated while the challenge ran. The orchestrator approved the brief on that delegation fifty seconds after the last recap.

The plan's first design choice, from the approved recap: "hardness comes from the axes given at start, nothing is inferred from text. Planner and builder quality moves from Beta counts to a small logit fit, because family sharing, the project offset, hardness and reviewer strictness are four additive effects on one outcome and counts cannot separate them."

## 2. The challenge (18:41 to 18:58)

Before approval, the foreman (Codex) reads each recap with the card and the code and sends the planner every objection it holds. The planner either takes it or escalates. This card had six recaps: five drew objections and the sixth drew none. The foreman raised 15 objections (6, 4, 2, 2 and 1, the last with two linked parts), and the planner took every one without escalating. The whole exchange took 16 minutes and wrote no code.

The five that caught the most, as the foreman wrote them:

**1. The ranking reversed at a gate boundary** (round 1). "Neon beats Sol at hardness 0.51 by 0.00057. At 0.52 Sonnet drops out, the cost denominator changes, and Sol beats the stronger Neon by 0.00148." The plan divided each cost by the mean over the arms still eligible, so an arm leaving the gate moved everyone else's score. Found by recomputing with the plan's own constants. Change: divide by the role's pooled usual cost, one number for every candidate, and add a test across the boundary with the same random draw.

**2. Reservations did nothing at either end of the real quota curve** (round 1). "The scout found Codex at zero weekly spare with an unknown 5h reading. Any reservation still gives 0.10. At the other end, moving weekly spare from 100 to 95 leaves the price at 0.02." So two simultaneous launches would price identically and stampede one pool. Change: a separate reserved part of the price that sits outside the weekly clamp.

**3. The rework term flipped the ranking on hard cards** (round 2). "Fable's score lead is 0.01289 at hardness 0.75 and falls to -0.01790 at 1.00. As both arms approach certain failure, the difference in their expected rework shrinks." The planner's tabulation script used a cost denominator of 40 and the plan said 15. Change: weight the log of the clean-finish chance by the priced review round, giving `score = (1 + 2R/usual) * ln(clean) + synergy - 2*own/usual`, under which the stronger arm's lead grows with hardness (checked at 0.5, 0.75 and 1.0).

**4. A gate that let an unreliable builder back in as cards got harder** (round 3). "At hardness 0.5 their combined lower bounds differ by 0.520 logits, outside the 0.500 margin. At hardness 1.0 they differ by only 0.201, inside the 0.284 margin. The less reliable builder can therefore win on price only after the card gets harder." Change: compare lower bounds at one fixed neutral hardness, and let only the margin narrow with the card's hardness.

**5. Blaming the wrong builder for a regression** (rounds 3 to 5). The card also adds `--fixes <card>`, which penalizes the original builder and reviewers when a later card fixes a bug they let through. Reading the landing code, the foreman found three stacked cases: a PR merged by hand under a foreign head still journals the card's own submitted head, so the wrong builder is blamed; one head reviewed twice on different bases blames both panels; and a row with no attribution keys cannot be told apart from an old one. "A reviewer can pass commit A, the round can be superseded, and A can later land by hand." Change: every new landing row writes explicit nullable `submitted` and `round` fields, and the older rows are matched by commit only when both keys are absent and a passing verdict backs the match.

## 3. The build (18:58 to 19:17)

The foreman cut four deliverables, each with two tasks: inputs and journal facts, learning, quota, picks and explanation. It built them in one 18.8-minute turn as four commits. The foreman's own checks run failed twice on the way, then passed. It reported 95 targeted tests passing, and the engine's checks gate then passed in 29 seconds. The full test suite then ran beside the review: 77 seconds, green.

## 4. The review, round 1 (19:18 to 19:48)

The review foreman, a seat with no builder history, split the card into four topics and gave each to a blind reviewer on a clean read-only clone. The change was 2,016 lines over 54 files, tagged as touching a schema, so it ran the thorough tier.

- **Correctness and tests:** failed, first with two findings, then five.
- **Design and simplicity:** failed with five findings.
- **Data integrity:** passed.
- **Performance:** passed, after timing the journal queries on a scratch database of about a million events: no change.

The findings, 10 in all:

| # | Where | What |
| --- | --- | --- |
| 1 | `routing/observe.rs:98` | Planner learning rows dropped on verified runs with no matched builder. |
| 2 | `routing/choose.rs:111` | No test for a closed pool setting the safety gate. |
| 3 | `routing/fit.rs:59` | No test that a gated-out arm stays out as hardness rises. |
| 4 | `routing/observe.rs:46` | Dead counts still written beside the new fit. |
| 5 | `observe/outcomes.rs:8` | A duplicated hardness function and repeated literals. |
| 6 | `agents/pools.rs:173` | A named price constant replaced by four bare literals. |
| 7 | `agents/pools.rs:68` | A `Deref` kept only so old field reads compiled. |
| 8 | `routing/choose.rs:147` | Two-element arrays standing in for named fields. |
| 9 | `docs/journal.md:16` | The journal doc described fields the code did not write. |
| 10 | `docs/journal.md:20` | The `card.base` row documented wrongly. |

Findings 1, 2 and 3 each came with an executable proof script. Findings 2 and 3 are the ones green tests could not show: the reviewer changed one line of the code in a scratch copy and the whole `mork-core` suite still passed. Finding 1 was a real shape from the journal that the code mishandled. The foreman ran all three scripts against its fix.

Findings 1, 9 and 10 began as non-blocking notes. The review foreman reread the notes against the plan's exact words and sent one back: "Two points I'd weigh as blocking where your report did not; one reply on each, then a revised topic verdict." The reviewer then counted on the project's journal: 3 of 11 recent verified planner runs would have lost their planner row. It rewrote its verdict with all three as blocking.

## 5. The fix and round 2 (19:48 to 20:01)

The foreman started a fresh session, so it carried only the card, the plan and the findings, and fixed all ten in two commits in 8.0 minutes. It ran 44 targeted tests and the three proof scripts. Three of the four reviewers returned, resolved their findings and passed. The reviewer who had written the proofs reran all three against the new head. Performance was not rerun, because the fixes added no query or loop. The suite ran beside the review again: 73 seconds.

## 6. The merge (20:01)

Review round 2 passed at 20:01:08, the suite was already green, and the card entered an empty merge queue. The queue fast-forwarded `main` to `6bfa49b` at 20:01:09. No join with the base was needed.

From card start to landing: 1 hour 35 minutes 51 seconds, 37 agent turns (three of them closing turns).

| Phase | Time |
| --- | --- |
| Scouting and the first recap | 16.4 min |
| Plan challenge, six recaps | 16.2 min |
| Delegated approval | 50 s |
| Build, four commits | 18.8 min |
| Checks, suite and review round 1 | 30.2 min |
| Fix, two commits | 8.0 min |
| Checks, suite and review round 2 | 5.4 min |
| Merge queue and landing | under 1 s |

## What I take from it

- **Make the second model attack the plan in numbers.** Most of the flaws above came as counterexamples small enough for the planner to rerun in seconds. The same inversions would otherwise have surfaced, if at all, after 1,900 lines were written.
- **Green tests show what the builder chose to assert.** The suite passed in 77 seconds on a head with two untested invariants. Changing a line and watching nothing fail is a check that does not depend on trusting anyone's intent.
- **Reread the reviewer's soft notes against the spec.** The reviewer had rated the planner-row loss "small". The count on the real journal said otherwise, and it was one query away.
