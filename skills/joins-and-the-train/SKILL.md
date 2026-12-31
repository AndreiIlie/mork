---
name: joins-and-the-train
description: "Use when the base moved under a card (a join), or when a candidate is verified, waits in the merge queue or comes back: what its steps are, how a candidate is made and lands, how to merge the base in, and what comes back to the card's builder when a candidate fails, conflicts or can't be trusted."
---

# Joins, verification and the merge queue

**Its entries.**
Our card's branch enters verification once its head's checks pass or when none are configured.
The operator can request verification of an eligible PR or a branch with `review`, `review.merge` or `review.branch`.
No `/merge` is waited for.
Each entry goes straight to verification on its own candidate, in `merging`.
Suites and candidate checks need a test slot.
Only a PR review card running candidate checks without a suite is exempt.
This covers reviews of a colleague's PR and reviews of our card's PR at a head no verification passed.
A full card's own candidate checks still need a slot even when its PR is open.
A new head the poller reads on a pull request or branch under review starts verification again on the same card.
A running PR review keeps its round when the new head has the same diff against the same destination commit and produces the same candidate tree.
Our card's new head takes it out, and passing its checks puts it back.

**Verification, in order:** its destination merged into the branch (`Merge <base> into <branch>`), then the project's checks, unless a matching pass already stands for that commit, base, command and environment; then, on that same commit, its review card's round and, when one is configured, the whole suite side by side, neither waiting for the other.
The round starts from the files no passed round approved as it has them.
A pull request or branch starts from changes since its last reviewed source head, including failed rounds, rebases and reverts, with the whole change as context.
After a change of the attachments of the card whose pull request it is, its earlier rounds approve nothing and the round reads the whole pull request again.
Reviewers trace fixes and merged base changes into affected callers and dependents.
The suite is skipped when the project has no suite configured or the same tree already passed it under the same command (and the same container image for container cards and reviews).
Both results come back together once the round and any suite ended: a failed round never stops the suite, nor returns the card before it ends.

**A candidate** is made and run in a disposable clone from the mirror's commits: the card's branch never sees it, and its agents may work on (a new head takes the card out).
Its host clone carries `origin/<base>` (plus `origin/<dest>` when a PR targets another branch, and the local base branch except on review cards or when the branch shares its name) at the candidate's base commit with no Git remote set, so project checks can run `git merge-base HEAD origin/<base>`.
Its run is the project's install and its steps, the commit and its tracked files read before and after, a change discarding the run.
Untracked files left by a plain checks command on a host candidate are removed before any suite starts, and a held plain run or stale-pass recheck remakes its clone.

**A full card whose seats run in containers** is checked and tested in its builder's container and clone instead, on the commit Mork took there, with the builder's turns held meanwhile.
A commit that moved, or a path that isn't clean, new files included, voids the run and comes back to the builder with the paths named: stop the script that wrote there, and commit, remove or ignore what it left.
Its review's seats run in containers too, each with a clone of its own at that commit, and a finding goes from one to another, and to the builder, as a folder.
A moved base is never merged into it by the engine before it is published, at the queue's front neither: it comes back as a join, and the new commit is checked and tested from the start.
On a repository with pull requests the engine does make two commits itself: the approved head merged with a moved base, and the pull request's pushed head merged with a builder's head that lacks it.
It makes them in a container for that commit alone, as every candidate of a card whose seats run in containers, and never on the host.
Those are checked and tested in a verification container instead, as a standalone review's are, and a failure comes back to the builder.

**A standalone branch or PR review whose seats run in containers** has its candidate made in a container of its own too, then checked and tested in a verification container: made for that candidate alone, with a clone at its commit carrying `origin/<dest>` (`origin/<base>` when targeting the base) and no seat in it, and gone once the checks and any suite are over.
Its results name the commit, the image and the command, and a remembered suite pass counts only for the same tree, command and image.
A run that moved the commit or changed a tracked file, or a container that was lost, holds the review behind a red ask, and `resume` runs it again in a new one.

**The merge queue.**
On a project without pull requests, our verified card enters its project's merge queue at the back and waits there, its agents needed for nothing.
One card at a time lands, the front, in the order they entered.
With the base where its candidate was made, its verified candidate lands as it is, run again for nothing; with the base moved, the new tip is merged into it and its checks and any configured suite run again, no round: passed, it lands.
If the checks setting, legacy folder commit or container image changed after verification, a card at the queue's front remakes its candidate on the current base and runs checks again while keeping its queue place.
When that merge changes files its rounds approved, it leaves the queue to be verified again, its round and any configured suite, and enters again at its back.
The card's turns are held from its landing step until it lands, unless the queue waits on the operator.
With `forge.backup` configured, each local landing also queues a non-forced push of the current base to that remote; its attempt may delay the next landing for up to two minutes, and failure leaves the card done with a held backup action.

**On a repository with pull requests** our card is verified the same way before anything is published, then published as the `pull-requests` skill says.
A colleague's pull request and a branch review are verified the same way off the queue, on their destination's tip, and report once their round and any configured suite ended; a branch review only reports, and never lands.

**A join.**
"Join the base" reaches the card's builder before the checks when its submitted head lacks the newest base tip the engine has seen, whatever files it changes.
It also comes when a peer lands on the card's files, the merge queue's merge of the base conflicts, or the card's pull request conflicts with the base, in its run, on a moved base while waiting, or in the operator's approved merge.
Use `git merge <base tip>` with the message `Merge <base> into <branch>`, resolve the conflicts, commit, then run the checks and the tests of what the join touched (until the merge is committed, the checks read the old branch point, so the base's changes look like the card's), end `built`.
To check a join, compare per file `git diff -U0 <old base> <old head>` with `git diff -U0 <incoming base> <merge head>`: every remaining difference is a conflict resolution to inspect.
With several merge bases `A...B` picks one and the base's changes look new: diff named commits, `<previously reviewed head> <candidate>`, the head found from the merge's real parents.
The base's tip is in the clone as `origin/<base>` once the engine imported it, and as the local `<base>` beside it, which each import moves with it, so `git log <base>..HEAD` and `git diff <base>...HEAD` read what the gate reads (a review round's clone has neither, nor a local `<base>` beside a branch named so; a later round's clone holds the round before it under `refs/rounds/`, as step 8 of the `reviewing-a-topic` skill says); a join request that names a tip the clone doesn't have is the engine's gap: send your project's orchestrator a request.

**"Merge the PR's head"** reaches the card's builder when its head conflicts with the commit pushed last to its pull request, as after an outside push that the operator acknowledged, whether or not the head holds the base.
The engine has brought that very commit into the clone as `pr/<its first characters>`, and `origin/<base>` stays the base's tip.
Use `git merge <the commit named>`, resolve the conflicts, commit, run the checks and the tests of what the merge touched, and end `built`.
Never rewrite or leave out the outside commits: a push is never forced, so a head without them conflicts again.
The new head passes its checks, its review round and any suite before it is published, and waits for the operator again.

**What comes back.**
Failed checks, a failed suite with no failed review round and a failed round without findings return directly to the builder for an immediate fix.
A candidate's conflict with the base returns as a join, and one with the pull request's head as "Merge the PR's head".
The engine resolves none.
The same goes for a failure or a conflict at the queue's front.
Fixed and through its gates again, the card is verified again and enters the queue at its back.
A colleague's pull request's results are posted as the `pull-requests` skill says, a conflict as soon as it is known.

**A failed round with findings.**
Once any candidate suite finishes, the engine ordinarily sends our linked branch review's findings straight to the builder, each marked Builder decides, with any suite failure in the same request.
Only two conditions hold a round with findings for a red `triage` ask.
Count completed, non-superseded rounds under the current plan.

- **Stalemate.**
  Two consecutive rounds failed with findings.
  None of the previous round's findings were resolved and every one repeats unresolved in the new round, even if it also has new findings.
- **Loop not converging.**
  This is the sixth or later consecutive failed round.
  A pass ends the run.
  Failures with no findings count in the run but always return directly to the builder.
  Stalemate takes precedence when both conditions apply.

The engine routes the red ask to the project's orchestrator without a desktop notice.
The builder waits and any suite failure waits with the findings.
The orchestrator or the operator answers with `triage`, choosing Fix, Decline or Builder decides for every finding.
The engine closes declined findings.
If none remain and the suite passed, verification resumes on the same head without a builder turn.
Otherwise one request carries the remaining Fix and Builder decides findings and any suite failure.
Never ask anyone to weigh a finding marked Builder decides.
Wait for the request before fixing findings.
Raise unresolved specification questions during fixes in your flagged hand for the project's orchestrator.
The operator is told from the third fix request.
A failed round's findings each carry their place in the round and their number on the review card.
A round whose findings are all declined counts as passed for the head, base and contents it read.
A failed review of our card's PR at a head no verification passed still returns directly to its builder without engine triage.
Outside reviews keep their own reporting paths.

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
A review in containers puts each finding's folder in your clone instead, as its reviewer has it: `.git/mork/findings/existing/<n>/`, <n> its number, with the proof in `finding.md` and, where running something shows the finding, the script `index.sh`.
Read that script first, as it is another seat's program and would run as you, then run it from your clone's root: `sh .git/mork/findings/existing/<n>/index.sh`.
A finding without one ends its proof with the behaviour or fact that your fix must establish.
Mork puts these folders back as they were before each of your turns: keep work of your own elsewhere.
A proof is written to fail on the bug and pass once fixed: run it from the clone's root against the fix, repointing a path in it that names the review clone, and prove the fix with the tests that cover it.
Before ending `built` on a review round's findings, read every caller of the code each fix changed, and check the fix breaks none of them.
Search the repository for its siblings, the same pattern, rule or wording in code, manuals, roles, skills and prompt strings, and fix the same defect wherever it recurs.

**What can't be trusted holds the card:** a suite or install that couldn't run (exit 126 or 127, a signal, an exit the project's `infra_exits` lists, such as a test database down), plain checks that failed to launch or ended with a signal, exit 126, 127, 129, 130, 131, 137, 143 or `infra_exits` (reporting the observed exit without asserting a cause), legacy checks without a valid report, an interrupted run, or a checkout that changed under it.
The card keeps its place, the queue's front holding the queue, a red ask says why, and only the operator's or an orchestrator's `resume` runs it again.
A stopped card steps out until its `resume`, which verifies it again.
