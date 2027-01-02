---
name: testing-in-a-container
description: "Use before running a project's checks, linter or tests in your clone. Covers focused tests, finding scripts and what verification runs."
---

# Testing in a container

Read the project's `AGENTS.md` for its test runner, required features and settings.
Run commands directly from your clone's root.
An agent's own run takes no test slot.
**Never run the full suite yourself.**
The command in your prompt identifies the project's runner.
Only Mork runs the suite during verification and only its run counts.

- **Focused tests.**
  With the project's own runner, select a narrow crate, test or filter covering what you touched or need to prove.
  A reviewer runs a test only to prove a finding or check a mutation, as steps 4 and 6 of `reviewing-a-topic` say.
  A test run counts as proof only when the output shows the named tests ran.
  A timeout is no pass.
  Check for a failure that left something running or narrow the command before running it again.
- **Checks and linting.**
  Use the project's configured checks command when it has one.
  A bare linter command such as `npx eslint` may find a global one with no config.
  For Mork run `cargo xtask checks`.
  The check of repository paths cited by manuals, roles and skills reads HEAD, so commit doc edits before relying on its pass.
- **Each deliverable's `built`.**
  On the committed change run the checks and the tests covering what you touched.
  Report the commit, commands and results in that reply.
- **Finding scripts.**
  Read the script first, then run `sh .git/mork/findings/existing/<n>/index.sh`.
  Set `TMPDIR` to the absolute path of a private scratch folder in your clone for Rust proofs.
  For JavaScript tests use `export TMPDIR=$(mktemp -d /tmp/proof.XXXXXXXX)` and keep test copies and worktrees there.
  Jest skips `.git/` and Vite refuses to serve files from it.
  For a JavaScript proof under `.git/` have `index.sh` run plain `node` with `node:test` or `assert`.
  Step 7 of `reviewing-a-topic` covers proof files.
- **Long runs.**
  Keep logs where Git ignores them, under `target/` or `.git/` in your working folder.
- **A failing test you didn't touch.**
  Check whether it fails on the base too before changing anything and say what you found in your hand.
- **Before adding a test**, read the repository's Tests rules.
  Add one only where they call for it.

After the last `built` Mork runs the configured gates itself.
With checks configured it scans committed history and the final diff for known secrets.
Plain checks run as written via `sh -c`.
Legacy table checks take `--base` and `--json` and must write a valid report.
They run in a verification container, in a clean clone of the commit: only what is committed counts, and a run that changes a tracked file fails.
The `joins-and-the-train` skill explains the order, slots and reuse of passes.
