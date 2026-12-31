---
name: testing-in-a-slot
description: "Use before running a project's checks, its linter or its tests from a wall: mork test and its forms, the slot it waits for, what is refused, where to log a long run, and what verification runs instead."
---

# Testing in a slot

Tests and checks run in a slot the engine hands out, so that cards don't starve each other's machine.
A researcher's run takes a project slot and a machine test run, but not its card's slot.
In a Docker container none of these forms works: run the project's checks directly there, as your prompt says, and only the tests of what you touched or need to prove, with the project's own test runner, and a review finding's script too (`sh .git/mork/findings/existing/<n>/index.sh`, from the clone's root).
Mork runs any configured checks and suite itself after the last `built`: in the builder's clone, where they count only while Git finds nothing changed or new, or, for a commit that Mork made on the head of the card's pull request, in a verification container of its own.

- **The project's tests of what you touched:** `mork test --run <program> [arguments…]`, the exact command you want as separate words, never one quoted string, for a narrow crate, test or filter (`mork test --run cargo test -p my-crate --test my_test`).
  Run it from the clone's root: it waits for a slot, then runs in your wall where you started it.
  Queued, it prints `mork test: waiting for a slot (…)` and says nothing more until it runs: that is a queue, not a hang, and it keeps waiting across a reload of Mork, `--run`, `--file` and `--checks` alike.
  A `--run` command, `--full` or not, has 10 minutes from its launch, the queue not counted and a reload of Mork not starting it again: past that it is stopped with everything it started and `mork test` exits 124, saying it timed out.
  A timeout is no pass: read the output for a test that failed but left something running, or narrow the command, before running it again.
- **One file's tests:** `mork test --file <path>…`, where the project has a one-file command.
- **JavaScript tests:** set `TMPDIR` to a private folder under `/tmp` (`export TMPDIR=$(mktemp -d /tmp/proof.XXXXXXXX)`) and keep test copies and worktrees there.
  Jest skips `.git/` and Vite refuses to serve files from it.
  Run a JavaScript proof saved under `.git/` from the clone's root with plain `node`, using `node:test` or `assert`: `mork test --run node .git/mork/review-proofs/round-<n>/<proof>.js`.
  A test run counts as proof only if its output shows the named tests ran.
- **A Rust proof kept under `.git/`** runs from the clone's root with `TMPDIR` set to the absolute path of a scratch folder of your own in the clone: `TMPDIR=<your scratch folder> mork test --run sh .git/mork/review-proofs/round-<n>/<proof>.sh`.
  Step 7 of the `reviewing-a-topic` skill says how it builds.
- **Each deliverable’s `built`:** on the committed change run the checks and tests covering the files it touched.
  Report the commit, commands and results in that reply.
- **The checks gate, before you hand on:** `mork test --checks`, the project's checks command on your clone as it stands, uncommitted changes and new files included, so you can run it before you commit.
  Plain `checks` commands run as configured via `sh -c` with no added arguments or report (exiting 0 on pass, 1 on failure and 2 on an exit the gate would hold, and running without a merge base while skipping the commit-message scan); legacy table checks still pass `--base` and `--json` and validate their report.
  The engine also scans committed history for known secrets when it checks the submission.
  Where the checks verify the repository paths manuals, roles and skills cite (Mork's do), they read them at HEAD: commit doc edits before relying on a pass.
  A review card's reviewer is refused `--checks`: its candidate's checks passed before the round, so it proves findings and runs mutation checks with `--run`.
- **The project's linter:** use `mork test --checks` where checks are configured.
  For Mork, `cargo xtask checks` checks that `web/src/types.ts` matches the Rust wire types and runs rustfmt, the comment rules, clippy, the audits, cited doc paths at HEAD and `web/` (class checks, typecheck and build).
  A bare linter command (`npx eslint`) may pick up a global one with no config, and there is no `--lint` form.
- **Not the suite:** only verification runs a project's whole suite, once the card's gates pass, and the merge queue again when the base moved: in a clone of its own, or for a container card where the lines above say.
  Never run the suite's command yourself, through `--run` or directly in a container: the one a container's prompt names is Mork's to run, and only Mork's run counts.
- **What it prints:** `--run` and `--checks` keep the whole output in `~/mork-test/` (`run.log`, `checks.log`, each replaced by the next run of its form) and print a summary: what failed, the last lines and the log's path.
  Read more of the log with `grep` or `sed -n`; a leading `--full` (`mork test --full --run …`) passes the whole output through instead.
- **Any other long run's log** goes under your working folder where git doesn't see it (`target/`, or `.git/`), never `/tmp`, which is emptied after every turn.
- **Read the project's AGENTS.md** for how its tests are run from a wall: the features a build needs, the settings a test wants, the tests that skip themselves inside a wall and why.
- **A failing test you didn't touch:** check whether it fails on the base too before changing anything; say what you found in your hand.
- **Before adding a test,** read the repository's "Tests" rules: add one only where they call for it.
