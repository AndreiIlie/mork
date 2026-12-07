---
name: joins-and-the-train
description: "Use when the base moved under a card (a join), or when a candidate is verified, waits in the merge queue or comes back: what its steps are, how a candidate is made and lands, how to merge the base in, and what comes back to the card's builder when a candidate fails, conflicts or can't be trusted."
---

# Joins, verification and the merge queue

**Its entries.**
Our card's branch enters verification once its head's checks pass or when none are configured.
The operator can request verification of an eligible PR or a branch with `review`, `review.merge` or `review.branch`.
No `/merge` is waited for.
Each is verified on a candidate of its own as it comes, `merging` while it runs, none waiting for another: only its suite waits for a test slot.
A new head the poller reads on a pull request or branch under review starts verification again on the same card.
A running PR review keeps its round when the new head has the same diff against the same destination commit and produces the same candidate tree.
Our card's new head takes it out, and passing its checks puts it back.

**Verification, in order:** its destination merged into the branch (`Merge <base> into <branch>`), then the project's checks, unless they passed on that commit; then, on that same commit, its review card's round and the whole suite side by side, neither waiting for the other.
On a plat card with an in-repo map, `plat apply` folds its plan into `.plat/map.json` as one more commit after that merge, before the checks; a refused apply returns the card to its builder with plat's lines.
The round starts from the files no passed round approved as it has them.
A pull request or branch starts from changes since its last reviewed source head, including failed rounds, rebases and reverts, with the whole change as context.
Reviewers trace fixes and merged base changes into affected callers and dependents.
The suite is skipped when the project has no suite configured or the same tree already passed it under the same command.
Both results come back together once both ended: a failed round never stops the suite, nor returns the card before it ends.

**A candidate** is made and run in a disposable clone from the mirror's commits: the card's branch never sees it, and its agents may work on (a new head takes the card out).
Its run is the project's install and its steps, the commit and its tracked files read before and after, a change discarding the run.

**The merge queue.**
On a project without pull requests, our verified card enters its project's merge queue at the back and waits there, its agents needed for nothing.
One card at a time lands, the front, in the order they entered.
With the base where its candidate was made, its verified candidate lands as it is, run again for nothing; with the base moved, the new tip is merged into it and its checks and its suite run again, no round: passed, it lands.
When that merge changes files its rounds approved, an in-repo plat map's `.plat/map.json` aside, it leaves the queue to be verified again, its round and its suite, and enters again at its back.
The card's turns are held from its landing step until it lands, unless the queue waits on the operator.
With `forge.backup` configured, each local landing also queues a non-forced push of the current base to that remote; its attempt may delay the next landing for up to two minutes, and failure leaves the card done with a held backup action.

**On a repository with pull requests** our card is verified the same way before anything is published, then published as the `pull-requests` skill says.
A colleague's pull request and a branch review are verified the same way off the queue, on their destination's tip, and report once their round and their suite both ended; a branch review only reports, and never lands.
On the configured Mork project, their suite runs its walled phase alone, its wall tests skipped and never run outside every wall; our own pull request's review runs both phases.

**A join.**
"Join the base" reaches the card's builder before the checks when its submitted head lacks the newest base tip the engine has seen, whatever files it changes.
It also comes when a peer lands on the card's files, the merge queue's merge of the base conflicts, or the card's pull request conflicts with the base, in its run, on a moved base while waiting, or in the operator's approved merge.
Use `git merge <base tip>` with the message `Merge <base> into <branch>`, resolve the conflicts, commit, then run the checks and the tests of what the join touched (until the merge is committed, the checks read the old branch point, so the base's changes look like the card's), end `built`.
To check a join, compare per file `git diff -U0 <old base> <old head>` with `git diff -U0 <incoming base> <merge head>`: every remaining difference is a conflict resolution to inspect.
With several merge bases `A...B` picks one and the base's changes look new: diff named commits, `<previously reviewed head> <candidate>`, the head found from the merge's real parents.
The base's tip is in the clone as `origin/<base>` once the engine imported it, and as the local `<base>` beside it, which each import moves with it, so `git log <base>..HEAD` and `git diff <base>...HEAD` read what the gate reads (a review round's clone has neither, nor a local `<base>` beside a branch named so; a later round's clone holds the round before it under `refs/rounds/`, as step 8 of the `reviewing-a-topic` skill says); a join request that names a tip the clone doesn't have is the engine's gap: send your project's orchestrator a request.

**What comes back.**
A failed suite with no failed review round, failed checks, or a failed round with no findings returns straight to the card's builder, fixed at once at every delegation level; a conflict of its candidate returns as a join; the engine resolves none.
The same goes for a failure or a conflict at the queue's front.
Fixed and through its gates again, the card is verified again and enters the queue at its back.
A colleague's pull request's results are posted as the `pull-requests` skill says, a conflict as soon as it is known.

**A failed round with findings.**
When our card's review card fails a round with findings and delegation is off, the engine wakes no builder: it raises a `triage` ask in the card's room listing the findings with a desktop notice.
From the 6th failed round in a row among the completed rounds since the plan's approval, a passed round ending the run, the ask is red and says the review loop isn't converging.
If the suite also failed on that candidate, the suite failure waits with the findings and travels in the one request after triage.
The operator, or the orchestrator when he explicitly gives it the ask, answers with `triage`, choosing Fix, Decline or Builder decides for each finding.
The engine writes `declined` on each Decline finding, so no reviewer raises it again.
When every finding is declined and the suite passed, verification starts again on the same head with no builder turn; otherwise one request reaches the builder carrying only the Fix and Builder decides findings plus any suite failure.
On a delegated or self-sustained card, a failed round with findings opens no triage ask and wakes no orchestrator: once any candidate suite finishes, one request goes straight to the card's builder with every finding marked Builder decides plus any suite failure, unless two consecutive completed non-superseded rounds under the current plan both failed with findings, none of the prior round's unresolved findings were resolved and every one repeats unresolved in the new round, in which case the engine detects a stalemate, or unless the round is the 6th or a later failed one in a row since the plan's approval, a loop not converging; either opens a red `triage` ask given to the card's project's orchestrator automatically, with no desktop notice (waking no builder, carrying any suite failure).
Turning delegation on while an ungiven unflagged triage ask waits on the operator closes it and sends its findings straight to the builder as Builder decides; a red triage ask is given to the orchestrator, and one already given stays open.
A builder raises no ask to weigh a failed round's findings, fixes none before the request arrives, fixes each Fix finding, and for a Builder decides finding either fixes it or closes it itself with `resolve --declined`, saying in its reply which it did and why.
A fix stays inside the approved plan: one that needs a mechanism, a state or a rule the plan lacks is a specification ask before it is built, and fixes that would need several or rework agreed rules send the card back to brief.
A round failed with no findings still goes straight to the builder.
The operator is told from the third round.
A failed round's findings each carry their place in the round and their number on the review card.
A round whose findings are all declined counts as passed for the head, base and contents it read.
A PR review entry's failed round still returns directly to the builder without engine triage.

**Fixing a round's findings.**
The request names each finding to address by its place in the round (its proofs' `<i>-`), its number `#n` on the review card, and its mark (`fix` or `yours to decide`), and names findings already declined and closed by the engine.
Fix every finding marked `fix` and any suite failure or checks findings at once.
A finding marked `yours to decide` (Builder decides) is the builder's to weigh alone: fix it or close it with `mork ctl resolve <review card> <#n> --declined`, without raising an ask, and say in the reply which and why.
Decline one that is an edge case without real damage in normal use, as step 3 of the `reviewing-a-topic` skill defines it.
Decline no other finding on your own: the Mork manual's "Who may do what" says when a builder may close one with `--declined`.
A fix stays inside the approved plan and the card's decisions.
When fixing a finding, a Fix finding included, would add a mechanism, a state or stored field, a guard, an alarm, a retry or a module they don't have, or change a rule they agreed, build none of it: raise it as a specification ask, one decision at a time, and leave that finding open until it is answered.
When fixing the round's findings would need such additions in several places, or rework rules the plan agreed, stop fixing them one at a time: send the card back to brief (`mork ctl brief <card> --words '<why>'`) and redraft those rules as one plan.
A review card's finding, or a PR's, names the problem and its proof, no fix.
The failed round's own executable proofs are copied into the card's clone at `.git/mork/review-proofs/round-<n>/`, a file whose name starts with `<i>-` proving finding <i> of that round, and the request says whether they were copied, none were saved, or the copy failed and why.
A proof is written to fail on the bug and pass once fixed: run it from the clone's root against the fix, repointing a path in it that names the review clone, and prove the fix with the tests that cover it.
Before ending `built` on a review round's findings, read every caller of the code each fix changed, and check the fix breaks none of them.
Search the repository for its siblings, the same pattern, rule or wording in code, manuals, roles, skills and prompt strings, and fix the same defect wherever it recurs.

**What can't be trusted holds the card:** a suite that couldn't run (exit 126 or 127, a signal, an exit the project's `infra_exits` lists, such as a test database down), an interrupted run, a checkout that changed under it, checks that can't be trusted.
The card keeps its place, the queue's front holding the queue, a red ask says why, and only the operator's or an orchestrator's `resume` runs it again.
A stopped card steps out until its `resume`, which verifies it again.
