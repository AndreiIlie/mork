---
name: mork-internals
description: "Use when you run the Mork instance itself, as Mork project's orchestrator or the operator: before changing mork.toml or targets.toml, building, pinning or reloading, switching or renewing a Claude account, upgrading a seat CLI, changing a project's checks, dropping a project, checking machine load, or cleaning up Mork's disk. Driving cards is the mork-cards skill."
---

# Running Mork

When `mork.toml`'s `[mork] project` names the project holding Mork's own repository, its orchestrator runs Mork itself, and other projects' orchestrators ask it for changes here.
When it is unset, the operator does, and `build`, `pin` and every `reload` are refused: a config change takes a restart.
For a command's syntax and who may send it, run `mork ctl search <query>` or `mork ctl <command> --help`; the configuration keys are under Configuration in `mork manual reference`.

Mork's home is `$MORK_HOME`, else `$XDG_DATA_HOME/mork`, else `~/.local/share/mork`.
It holds `state.db` (read it, never write it), `jobs/`, `clones/<card>/`, `mirrors/`, `records/`, `builds/`, `logins/`, `login-home/`, `login-runs/` (what sign-ins and Mork's own renewals and usage reads work in), `homes/` (each seat's home), `targets.toml` and `logs/app.log`.
When Mork runs as another user, `$MORK_HOME` names its access folder instead (`MORK_ACCESS` in the reference): this home, `mork.toml` and `mork login` are reached only as that user.

## Config and accounts (never print a secret)

- **`mork.toml`** (`$MORK_CONFIG`, else `~/.config/mork/mork.toml`) is the live truth for `[mork]`, `[seats.*]`, `[projects.*]`, `[slice]`, `[pools.*]` and `[tunnels.*]`.
  Read it live rather than trusting prose.
  Back it up before every change (`cp -a mork.toml mork.toml.bak-<date>-<what>`).
  An unknown or retired key fails startup and reload.
  Never print `web.key` or the keyed URL `mork web` prints.
- **`targets.toml`**, in Mork's home, holds the door's targets: never read or print a credential's value.
- **Claude pools:** each `[pools.<name>]` with `cli = "claude"` is a subscription the engine runs at once with the others; its login is `logins/claude/<name>/` (`.credentials.json` and `.claude.json`).
  A pool signs in, or in again once its sign-in expired, with `mork login claude <name>`, interactive: ask the operator to run it when Usage or main says a pool needs it.
  While it is open Mork doesn't renew that pool's login, so one left unfinished is ended with Ctrl-C.
  A seat's pool is the engine's choice or the operator's `pick --account`: never pick one, nor offer to.
- **Seat CLIs:** `claude`, `codex`, `agy` and `vibe`.
  After a CLI upgrade, run a turn of a seat on it and check that it ends and `mork ctl usage` still reads its pool.
- **Machine load:** every job runs in `mork_work.slice`, its CPU and IO weights and `memory_high` set in `[slice]`.
  Check a project's `test` command before blaming the machine.
- **A project's checks and test:** `checks` and `test` are independently optional; omit either or set its command to `""` to disable it without running a fake test.
  Prefer a plain shell command (`checks = "cargo xtask checks"` for Mork itself): it runs via `sh -c` from the clone's root with no added arguments, no report file and no checks checkout, and exits 0 to pass or any ordinary non-zero exit (including silent runs, 134 and 139) to fail, while launch failures, signals, exits 126, 127, 129, 130, 131, 137, 143 and `infra_exits` hold for `/resume`.
  Legacy `checks = { command, folder }` stays readable and working through migration (`--base <fork> --json <report>`, `folder` mounted read-only and required clean); to update a legacy checkout-backed tool, back up `mork.toml` first, point `folder` and any path in `command` at the new checkout and reload.
- **Dropping a project:** delete its memory and notes while it is still configured (`memory.delete` and `notes.delete` refuse a project that isn't).
  Then remove its `[projects.<name>]` section, and delete `mirrors/<name>` and `records/<name>`.
  Remove a config key a card retires before that card lands.

## Builds, pins and reloads

- Never reload or restart Mork without the operator's explicit word: tell him a build is ready instead.
- Mork builds its base branch's new tip by itself and pins it; `build <commit>` builds one by hand, into `builds/<commit>/`.
  Every pin and every completed reload points `~/.local/bin/mork` at its build.
- When Mork's project has a `container` section, each of these builds runs cold in a new Docker container, and its image needs what `mork ctl build --help` lists.
  If the section went before a container card's build began, put it back before you retry: `build` without it builds on the host.
- The running build is the `runs <commit>` of the last start line in `logs/app.log` (`tail -10`), never the `~/.local/bin/mork` link, which follows the pin.
- **Upgrading state versions 55 through 75 to 76.**
  On the previous build, finish or explicitly close live runs, resolve all open asks and held triage, and let every job settle.
  An incompatible reply schema on an unsettled turn can stop reload first.
  If the target's config check runs, it lists remaining work and refuses the switch.
  The running build continues with its state intact.
  A plain start on the new build also stops if work remains, including after an automatic pin.
  With `[mork] project` set, pin the previous build offline from Mork home with `./builds/<commit>/mork pin <commit>` and start it again on the operator's word.
  Use the full commit of the build that wrote the state.
  Use its executable for offline `status` and `doctor` too, since the new one may fail to decode retired records.
  Finish that work there before retrying the upgrade.
  Completed history stays readable.
  A state already at 76 can reload with live work.
- **Upgrading to state version 82.**
  Remove any `[seats.echo]` table from `mork.toml` first: no seat has that name any more.
  Reload when no run of the Mork project's suite and no `mork test --walls` run is under way; other live work may go on.
  Older builds can't open the state afterwards.
- **Upgrading to state version 86.**
  Checks passes recorded before version 86 lack the typed pass stamp, so live cards run their checks once more after reload.
  A container made before this build holds an older `mork` binary that refuses a plain `checks` order: replace such containers before switching their project to a plain `checks` command.
- **Upgrading to state version 87.**
  Nothing recorded is rewritten, and live work may go on (note: this build also raises Mini-Mork's protocol to 5, so live containers from protocol 4 block reload until their cards end).
  A project with a `container` section takes standalone branch and PR reviews (`review.branch`, `review`, `review.merge`, `rereview` of an ended PR review and automatic PR reviews) from then on, each with a verification container of its own; completed standalone PR reviews keep their seat containers stopped until the PR merges or closes, and an otherwise valid upgrade discards only incompatible stopped ones when the target build starts.
  A branch or PR review that began on the host ends there; `done` a live host branch review before asking for one in containers.
  Older builds can't open the state afterwards.
- **Upgrading to state version 88.**
  Older builds can't open the state afterwards: they would build on the host what a container card's landing owes to a container.
- **Upgrading to state version 90.**
  Nothing recorded is rewritten, and live work may go on.
  Look-backs of a project with a `container` section run in containers from then on, scheduled and automatic ones too, unless it lists `copy` files.
  Older builds can't open the state afterwards: they would run such a look-back without its inputs.
- With `[mork] project` set, apply a config change or a new build with `mork ctl --as orchestrator:<project> reload [--target <commit>]`, then wait until commands stop answering `reloading`.
  With `orchestrator_waits = true`, a pending `wakes` reconnects automatically after reload. Start the next wait after it prints its batch and exits.
- When a finished reload's wake line brings a change that breaks how orchestrators use commands or skills, tell the others what changed and what to do now: `mork ctl --as orchestrator:<project> say main --to orchestrators --kind update "<text>"`.
- When a card changing `web/` lands and `[mork] web_assets` names the operator's checkout's `web/dist`, rebuild it there with `cargo xtask web`.

## Notes, manuals and disk

- **Notes:** check Mork project's notes (`notes <project>`) against the current code, as the mork-cards skill says, deleting each once handled.
- **A manuals pass** (on the operator's word, cuts only): run a `report` card auditing `manuals/`, `roles/`, `skills/` and the session-start prompts against the code (rules the engine already refuses, duplicates, lines about a single incident).
  Bring him every candidate cut one at a time, then land the approved cuts in a normal card.
  Never run it while another card rewrites those files.
- **Disk cleanup** (on the operator's word): measure first (`du -sh <mork home>/*`).
  Delete only the job folders that `mork doctor` lists as settled over 3 days ago, which leaves out those still needed, and bundles older than 120 minutes (`find <mork home>/jobs/.bundles -maxdepth 1 -name '*.bundle' -mmin +120 -delete`).
