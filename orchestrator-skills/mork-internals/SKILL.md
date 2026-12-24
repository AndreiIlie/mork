---
name: mork-internals
description: "Use when you run the Mork instance itself, as Mork project's orchestrator or the operator: before changing mork.toml or targets.toml, building, pinning or reloading, switching or renewing a Claude account, upgrading a seat CLI, changing a project's checks, dropping a project, checking machine load, or cleaning up Mork's disk. Driving cards is the mork-cards skill."
---

# Running Mork

When `mork.toml`'s `[mork] project` names the project holding Mork's own repository, its orchestrator runs Mork itself, and other projects' orchestrators ask it for changes here.
When it is unset, the operator does, and `build`, `pin` and every `reload` are refused: a config change takes a restart.
For a command's syntax and who may send it, run `mork ctl search <query>` or `mork ctl <command> --help`; the configuration keys are under Configuration in `mork manual reference`.

Mork's home is `$MORK_HOME`, else `$XDG_DATA_HOME/mork`, else `~/.local/share/mork`.
It holds `state.db` (read it, never write it), `jobs/`, `clones/<card>/`, `mirrors/`, `records/`, `builds/`, `logins/`, `login-home/`, `homes/` (each seat's home), `targets.toml` and `logs/app.log`.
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
  A seat's pool is the engine's choice or the operator's `pick --account`: never pick one, nor offer to.
- **Seat CLIs:** `claude`, `codex` and `agy`.
  After a CLI upgrade, run a turn of a seat on it and check that it ends and `mork ctl usage` still reads its pool.
- **Machine load:** every job runs in `mork_work.slice`, its CPU and IO weights and `memory_high` set in `[slice]`.
  Check a project's `test` command before blaming the machine.
- **A project's checks:** `checks = { command, folder }` runs `command` from the card's clone root, with `--base <fork> --json <report>`.
  `folder`'s git checkout is mounted read-only in its wall, its commit and whether it is clean reported; a checkout with uncommitted changes isn't run.
  To ship a change to a checks tool kept in its own checkout, make a new checkout of the new commit, point `folder` and any path in `command` at it (backing up `mork.toml` first) and reload.
- **Dropping a project:** delete its memory and notes while it is still configured (`memory.delete` and `notes.delete` refuse a project that isn't).
  Then remove its `[projects.<name>]` section, and delete `mirrors/<name>` and `records/<name>`.
  Remove a config key a card retires before that card lands.

## Builds, pins and reloads

- Never reload or restart Mork without the operator's explicit word: tell him a build is ready instead.
- Mork builds its base branch's new tip by itself and pins it; `build <commit>` builds one by hand, into `builds/<commit>/`.
  Every pin and every completed reload points `~/.local/bin/mork` at its build.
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
  Delete only finished job folders (those holding `exit.json`) and bundles older than 120 minutes (`find <mork home>/jobs/.bundles -maxdepth 1 -name '*.bundle' -mmin +120 -delete`).
