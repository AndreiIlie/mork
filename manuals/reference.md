# The technical reference

Every command Mork takes, as the engine defines it.
Each command's signature is the engine's own catalog, shown under its heading; the text says what it does, what it answers, what refuses it and who may send it.
`mork ctl <command> --help` prints one command's section, `mork manual reference` all of them.

## How commands work

The `commands` skill says how a command's fields are filled, the JSON form, who a command counts as sent by, its answer and exit codes, and the error codes.

Boolean flags such as `status --jobs` take no value; JSON commands use `true` or `false`.
Arrays preserve spaces, commas and empty items: `mork ctl card.change ex-550 --labels '["Review, then merge","Ready"]'`.
An argument beginning with `[` is read as an array and rejected if malformed or containing non-string items.
The same field syntax works in the window's `/` commands.
A last required `true` or `false` takes one word, and a word after it is refused.

In the window, a `/` command whose first word is a card's ID acts on that card, and one without acts on the room it is typed in.
An ID typed exactly wins, then the one card that matches in any case; several such cards are named and nothing is sent.
A first word that looks like a card's ID but isn't one (`pr-`, `branch-` or `lookback-` with the rest wrong, or letters, a hyphen and a digit that don't form a valid card ID, as in `utf-8x` or `pr-bad`) is refused.
A valid `<letters>-<n>` form such as `utf-8` is read as a card ID, not refused as malformed.
To send either as text, name the field: `/say --text "utf-8 is wrong"`, `/close --why "utf-8x is fixed"`.

## Configuration

### project

In `mork.toml`, `[mork] project` is optional (the `[mork]` table itself stays required) and names the configured project that holds Mork's own repository.
When unset, no project is Mork's own: nothing self-builds on landing or from the base tip, and `build`, `pin` and every `reload` are refused.
Unset also switches off Mork project as a destination: closing turns ask `feedback` alone and refuse `mork_feedback`, cross-project `notes.add --project` is refused for every seat, finished reloads wake no orchestrator, `general` memory is written by the operator alone, and `orchestrator.review general` is refused without recording `reviewed_ms`.

### internals

In `mork.toml`, `[internals] hide` (default `false`) enables the outward provenance wording check across commit messages, branch names, pull request titles and descriptions, review comments and thread replies.
When `hide` is `true`, the engine refuses the configured `[internals] words` (with their defaults), generation markers (`Co-Authored-By:`, `Generated with`, the robot emoji), the whole word `mork` in any letter case and seat-name patterns.
When `hide` is `false`, none of those refuse anything; secret scanning and refusal of paths inside Mork's home stay on always.
A build submission checks the commit messages it adds against the same wording rule as a push.
A refusal goes to the card's builder before checks, verification or the next deliverable, and names every word it found with the commits that hold it.

### Project maintenance passes

Each pass has an optional table in `mork.toml`.
Omitted passes use `manual`.

```toml
[projects.factory.passes.pulse]
mode = "scheduled"
landings = 30
days = 7

[projects.factory.passes.dream]
mode = "auto"
```

Scheduled passes require at least one positive threshold.
Auto accepts only its mode.
See `lookback` for how each threshold is counted.
Every pass's foreman runs at its kind's fixed difficulty from the shipped score table, rated by nobody, and the engine chooses its model and effort (see `pick`).
Engine-started scheduled and auto passes ask nobody.
With no open candidate the foreman waits until one opens, on the triggering pool for an auto pass.
A pass table containing the retired `spare` key fails to load.
Remove the retired `budget` key from every `[projects.<name>.passes.dream]` table in `mork.toml` before loading the new build.

### Project board and forge

Each project requires a `[projects.<name>.board]` table with `kind = "markdown"` and `path` pointing to the folder that contains `backlog/`.
An absent `[projects.<name>.forge]` table selects `local`.
A forge with `kind = "bitbucket"` requires `workspace` and `slug` and accepts an optional `review_tag`.
Bitbucket keeps the review token, its `approver=` line and the separate operator merge token.
A forge with `kind = "github"` requires `owner`, `repo` and `token`, the absolute path to a file containing only its token.
The engine uses it for Git and all API calls.
Walls mask the configured file and logs redact the credential.
Both hosted forges accept `merge = "manual"` (the default) or `merge = "approval"`.
In manual mode the operator merges on the forge and the card lands when the poller reads the merge.
To keep automatic merging on approval, existing Bitbucket projects must explicitly select `approval`.
GitHub approval merges require `approver`, the operator’s login, and a token owned by a different account.
Manual mode permits the operator's own token.
GitHub also accepts `review_tag`.
GitHub PRs from forks appear in `prs` and are excluded from review and merge.

### checks and test

A project's `checks` and `test` commands are independently optional.
Omit `test` or set it to `""` or whitespace when the project has no verification suite: its review still runs without running a fake test, and the Suite row says `no suite configured`.
`test_file` keeps its behaviour for `mork test --file`.

Set `checks` to a plain shell command string (`checks = "cargo fmt --all --check && cargo clippy --all-targets -- -D warnings"`) or the legacy table `{ command, folder }`; a blank command in either form disables checks.
A plain `checks` command runs via `sh -c` with the exact configured text from the clone's root, with no appended arguments, no report file and no checks checkout mounted or read.
Exit 0 passes, any ordinary non-zero exit (including silent exits, 134 and 139) fails checks and returns the exit code and the masked last 60 lines of combined output to the builder or colleague review, and launch failures, signals, exits 126, 127, 129, 130, 131, 137, 143 and configured `infra_exits` hold behind a red `checks` ask for `/resume`, reporting the observed exit and diagnostics without asserting a cause.
An initial host plain check runs in the card's own clone and counts only when the clone is at the submitted commit and clean before it and at that commit with tracked files unchanged after it, otherwise returning to the builder to clean up.
Host integration candidates remove untracked files left by a plain check before any suite starts, populate `origin/<base>` (plus `origin/<dest>` when a PR's destination differs, and the local base branch except on review cards or when the branch shares its name) from the base commit with no Git remote set, and remake their clone when a held plain run resumes or a stale pass rechecks.
Legacy `checks = { command, folder }` keeps its `--base <fork> --json <report>` arguments, report validation and clean checks-folder rules through migration.

Every checks pass records its commit, base, command kind and text, legacy folder and folder commit, and container image; passes recorded before state version 86 carry no record and run once more.
A pass is reused only while every applicable field matches the current settings, folder commit and container image (and base when reusing the submitted head's pass).
A stale pass runs again before verification starts, when verification completes, at the front of the merge queue and before any unstarted local base move runs on retry or recovery (where the card keeps its queue place); published PRs are not rechecked for settings changes.
A held or slot-waiting checks run whose setting was removed moves on instead of holding.
`infra_exits` applies to the suite, `install` and plain `checks`.

### git_author

Set `git_author = "Alex Smith <alex@example.org>"` in `[projects.<name>]` to choose that project's Git identity.
The project's seats use it in their `.gitconfig`, and the merge queue uses it as both author and committer for merges it creates.
Projects that omit `git_author` and seats without a project use the required `[git] author`.

### backup

In `mork.toml`, `backup = "origin"` in a `[projects.<name>.forge]` table with `kind = "local"` names a remote in the project's `repo` for a project without pull requests.
After each local landing the engine pushes the current `refs/heads/<base>` to the same branch on that remote, never forced.
The local base stays the base of record; no PR, API or token is used.
Without `backup`, or on a hosted project, nothing changes.
In a project with a `container` section the push runs with the checkout's hooks off.

The push uses SSH's BatchMode and a two-minute time limit under the project's outward-action lock, so its next landing may wait for that attempt.
Failure leaves the card done and the queue free once the attempt ends, with a held action and a red ask carrying git's words; `action.retry` runs it again.
Scheduling another backup clears no failure; a successful push drops the same project's earlier held backups and closes their asks.
A push interrupted by a restart runs again.

### toolchains

In `mork.toml`, `[mork] toolchains` lists folders shown read-only in every wall; `[projects.<name>] toolchains` adds that project's folders after the global ones.
An entry has `path` and optional `bin`, a folder inside it added to `PATH`.
These entries also list ordinary folders inside the operator's otherwise hidden home.
For agy, put the executable in a dedicated directory and list that directory in the global `toolchains` with `bin = "."`.
A walled job showing its card's clone at `/work/<project>` refuses to start while a folder its wall binds, such as a toolchain or a legacy checks checkout, is at, inside or above that path, in the wall or through the host's links; its error names the folder.

An entry's optional `hide = ["ACCESS*", ".env"]` lists names shown empty and read-only beneath that folder, including every alias such as `/data`.
The default is no hidden names.
Names match whole, case-sensitive; `*` matches any run of characters.
Each wall's start scans below the listed folder without following links, skipping `node_modules`, `.git` and `target` folders.
Matching directories are emptied as a whole.

### domains and host_ports

In `mork.toml`, `[mork] domains` lists destinations for all walled agent turns.
A card also uses `[projects.<name>] domains`.
List exact host names such as `"registry.npmjs.org"` for port 443 or `"registry.example:8443"` for one other port.
Names are case-insensitive.
Enclose IPv6 literals in brackets.
Both lists default to empty.
Configure the hosts for the model APIs and package registries your seats use before starting their turns.
`domains` limits walled turns alone: a seat in a Docker container (`container`, below) reaches any site.

`[projects.<name>] host_ports` lists host loopback ports as numbers or inclusive ranges, for example `host_ports = [3306, "6300-6302"]`.
Each port must be at least 1024, including the first port in a range.
The list defaults to empty.
A card also gets its preview port.
The default `[mork] port_range` is `"26000-26999"`, outside Linux's default ephemeral range.
When assigning a preview port, Mork skips live cards' preview ports, the configured web port, every local tunnel port and ports it cannot bind on `127.0.0.1`.
With `web_port = 0` it skips the port assigned by the OS.
For a full card whose seats run in containers it also skips every port that any project lists in `host_ports`.
The bound web bridge port and every configured tunnel port are excluded even when listed.
Each bridged port appears at the same port on the turn's private loopback, alongside its own test servers.
A seat in a Docker container (`container`, below) gets the `host_ports` of its project too, by another path.
While the preview of a card in containers runs, nothing reaches its port through `host_ports`, from a wall or a container of any project, even when a list names it, a later edit included.
The protection lasts as long as the preview's own listener, with Mork away too; after that the port is a listed port like any other.
The card's other seats reach the preview at `127.0.0.1:<port>` in their own containers by a path of its own, so for them that port always means the preview, whatever `host_ports` lists.

The supervisor runs `mork wall-proxy <job folder>` for the lifetime of each walled turn with the lists saved in its job.
The proxy named by `HTTPS_PROXY` and `HTTP_PROXY` accepts CONNECT for a listed host and port.
It rejects other destinations before DNS and returns 403 for plain HTTP requests.
An address on the machine itself also requires a bridged port.
The proxy carries bytes in both directions once the tunnel is open.

### sandbox

In `mork.toml`, `[projects.<name>.sandbox]` runs the builder of each full card of that project in a Docker Sandbox, a local virtual machine kept for the card's whole run.
It is a pilot, for a disposable project of its own: nothing else of the project changes, nor any project without the section.

```toml
[projects.pilot.sandbox]
cpus = 4
memory = "4g"
```

Both keys are required: `cpus` is a whole number of at least 1, and `memory` a size such as `4g` or `512m`, at least `512m`.
Setting the section selects the pilot; `start` has no flag for it.
Reviewers, researchers, checks, verification and the merge queue stay on the host, as for any card.

**What it needs.**
Mork checks these before it makes a sandbox, and changes none of them:
- Docker Sandboxes 0.57, its daemon already running (`sbx daemon start`).
- Docker's experimental `feature.runtime-backend`, which is off by default.
  It is a setting of the whole machine, so it is the operator's to turn on.
- Docker signed in to Claude, with no other global secret (`sbx secret ls --global`), since every sandbox gets those.

One missing leaves the card at its start with a red ask that names it; `resume` tries again.
Docker's Claude sign-in must also be the account of the Claude pool the builder is given.
Mork compares the two before each turn, and a turn with another account, or none shown, fails without its task being sent.

**What the builder gets.**
The clone, at the card's starting commit with the base beside it, and every file and script of the builder's stay in the machine between turns.
Nothing of the host is writable from it, and it holds no login of Mork's or the operator's.
`mork ctl` and `mork manual` work inside through a host port kept for that sandbox alone and a key of its own.
From inside, `mork test`, `watch`, `preview`, `demo`, `build`, `pin`, `reload`, `door file.get` and a `say` with images are refused, each naming what to do instead.
Its prompt's own section says the rest.

**How its work reaches the host.**
After each build turn Mork reads the status and the new commits out of the machine.
An uncommitted file goes back to the builder in the usual words.
A new commit has the card's clone on the host made again at it and installed, and the checks start once it stands there; researchers' turns wait meanwhile.
A clone or an install that fails raises the red error ask, and `resume` makes the clone again.

**Limits of the pilot.**
- One sandbox exists at a time, across all projects and until it is removed: another card that needs one is refused at `start`.
- The builder runs Claude alone, sees no image and sends none.
  The card can't be visual.
- No newer base enters a sandbox.
  When a card needs one, a red ask holds it: close the card and start it again, and the new run goes on from the last captured commit.
- A turn that Docker can't finish is never repeated by itself: a red ask says what was lost and waits for `resume`.
- While a sandbox exists, `reload` is refused if `mork.toml` drops or changes its section, or if the target build doesn't take its relay's protocol.

**How it ends.**
When the card lands or is closed, Mork takes the last commits, lets the builder have its closing turn there, then removes the sandbox with its volumes and its port's rule.
First it copies the builder's handoff files into `records/<project>/handoffs/<card>-<run>/` under Mork home and files the usual handoff note.
Commits never captured go there as `sandbox/commits.bundle`, which Git can fetch from, and uncommitted changes as `sandbox/changes.patch`.
A failed copy leaves the sandbox untouched, and it or a failed removal is held with an ask.
`action.retry` tries again, and `action.drop` gives up, leaving in Docker whatever remains for the operator to remove with `sbx rm --force <name>`.
Never use `sbx rm --all`, which takes every sandbox on the machine.

**Running the pilot.**
1. Prepare what it needs, above, and a disposable project with a board, `checks` and the section.
   Then restart or reload Mork.
2. Start one small full card: `mork ctl start <card> --difficulty 2`.
   `sandbox.live` in `mork ctl history.journal <card>` shows that its sandbox is up and reached Mork.
3. Approve its outline and its plan.
   Have the builder leave a script running and read its log in the next turn, and leave a file uncommitted once.
4. Reload Mork during a turn: the turn goes on, and nothing it did is repeated.
5. When it is submitted, compare the head that `mork ctl card.show <card>` names with the commit checked and reviewed.
6. Close the card or let it land.
   `sandbox.removed` in the journal says what went, and `sbx ls` no longer lists the sandbox.
7. Turn `feature.runtime-backend` off again if nothing else uses it.

### container

In `mork.toml`, `[projects.<name>.container]` gives every seat of that project's report cards, full cards, and branch or PR reviews a Docker container of its own: the foreman or builder, its reviewers and researchers and their direct-message seats.
It is an early stage, for a disposable project: with live accounts two report cards have run, one on Claude and one on Codex.
Everything else has been shown only with made-up accounts at a stand-in provider, and full cards and standalone reviews only with stand-ins for both CLIs.
Nothing changes in a project without the section.

```toml
[projects.trial.container]
image = "trial-agents:1"
```

`image` is required: the name or ID of an image already on that Docker.
Mork never pulls one.
A project has either this section or `sandbox`, not both.

**What such a project can run.**
Report cards, look-backs, full cards with the reviews of their branches, and standalone branch or PR reviews (`review.branch`, `review`, `review.merge`, `rereview` of an ended PR review and automatic PR reviews).
A full card is planned, built and fixed in its containers, Mork takes its builder's commits, and its `install`, checks and suite run in its builder's container, but for a commit that Mork makes on its PR's head, as "A hosted full card's own candidates" below says.
Its review's foreman and reviewers have containers of their own.
A standalone branch or PR review has them too, and the project's commands run for it in a verification container that no seat has, as "A standalone review's verification" below says.
On the host Git alone works for these cards, in Mork's own repository, to prepare bundles, landings and pushes and to take in what a container made, plus the forge calls that open, update, read and merge a full card's PR, and forge reads, thread reads and posting for a PR review.
A report card's `start` is refused with nothing made in a project that lists `copy` files, and creates no host working clone, host `install` or host preview port.
A full card's `start` is refused with nothing made in a project that lists `copy` files.
It is refused too when a plain `checks` command names the project's host `repo` path, or when a legacy table's `checks.folder` is neither its `repo` nor a folder in it or `checks.command` names either host path: no container has those host folders, so run checks from paths inside the clone or image.
And it is refused while the Git config of the checkout at `repo` leaves a landed commit a way to have a command run there, as "Git in the operator's checkout" below says.
`review.branch`, `review`, `review.merge` and `rereview` of an ended PR review are refused with nothing made in a project that lists `copy` files or whose `checks` no container can run, as above; `review.branch` is also refused while a review of that branch that began on the host is live, and automatic PR reviews pass such a project over.
A full card runs `preview` and `demo` in its builder's container, as `### preview` says.
A look-back runs as a report card does and is refused with nothing made for the same `copy` files: scheduled and automatic look-backs pass such a project over.
Fork PRs stay excluded.
No seat of a container card runs on the host instead, and nothing of a container card does but Git and forge calls, even if the section is removed while the card lives.
In Mork's own project that holds for the build that a full card's landing owes: `### build` says how one without the section is refused.
A card already live when the section is added goes on as it was, and an adopted review never mixes host and container seats with its card.
Its seats run Claude, Codex, agy or Vibe, by the engine's choice or a `pick`.

**What it needs.**
Mork checks these before each use and changes none of them:
- Rootless Docker on cgroup 2 with the systemd driver, at a local `unix://` `DOCKER_HOST` or else at `docker.sock` in `XDG_RUNTIME_DIR`.
  Turn on lingering for its user (`loginctl enable-linger`), so that it outlives a logout.
- The user's systemd slice `agents.slice` with `MemoryHigh=16G`: all containers share that soft limit, and none has a limit of its own.
  As that user:
  ```sh
  mkdir -p ~/.config/systemd/user
  printf '[Slice]\nMemoryHigh=16G\n' > ~/.config/systemd/user/agents.slice
  systemctl --user daemon-reload
  ```
- An image with glibc 2.35 or newer and `libgcc_s`, since Mork's own build runs in it.
  For Mork builds with a weak dependency on `GLIBC_2.39`, use glibc 2.39 or newer to avoid a loader warning on stderr.
  Older compatible images still work, but combining that warning with stdout can make JSON output invalid.

A missing one holds the seat behind a red ask that names it; `resume` tries again.
The image also needs `claude`, `codex`, `agy` or `vibe-app-server` on the `PATH` of its own user, each at least where seats run it, and a home that user can write to: a turn without them fails with words that say so.
The engine gives seats any of the four whose pool has a price and is open, so an image needs each CLI that you price a pool for.
That user can't be root, since Claude refuses to run there without permission prompts as root.
To reach a real provider it needs a working bundle of system certificates, which Codex trusts and Debian's slim images lack: install `ca-certificates` there, and see that `docker run --rm <image> test -s /etc/ssl/certs/ca-certificates.crt` succeeds.
Another valid trust store is as good.
Mork doesn't check it, and never turns certificate checks off; without one Codex fails with "workspace routing discovery failed".
A small image to start from, with the Linux programs themselves beside its Dockerfile:

```dockerfile
FROM node:24-trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/*
COPY claude codex codex-code-mode-host agy /usr/local/bin/
RUN install -d -o node /work/<project>
USER node
WORKDIR /home/node
```

Leave out the programs of a CLI that you don't use: one CLI is enough, agy alone too.
Vibe is a Python program with its libraries, so it is installed instead of copied: `mork image build` does it for a recipe with `[clis.vibe]`, and in a Dockerfile of your own it is `pip install mistral-vibe==<version>` in an environment of its own, with its `vibe-app-server` linked into the `PATH`.
Vibe trusts certificates of its own, or the bundle that `SSL_CERT_FILE` names.

`docker run --rm <image> codex doctor --network-only` then checks, without a login, whether Codex reaches its provider from there over HTTPS.
Its exit code 0 doesn't show that a signed-in account's WebSocket works: without a login that check ends in a warning.
It exits with 1 whenever it doesn't, so a proxy, a firewall or DNS fails it as well as a missing bundle, and its detail tells them apart.

Every container card (report cards, full cards and branch or PR reviews) needs `git` and `tar` in the image, and the writable folder `/work/<project>`, which the image's user owns or can make.
The project's dependencies may already be in that folder, as long as the repository ignores them.
A Git repository of the image's own there, or a file that the repository neither tracks nor ignores, fails the clone with a red ask that names it.

The host needs the same CLIs, each Claude pool these seats use signed in with `mork login claude <pool>`, Codex signed in to ChatGPT with `mork login codex`, agy to a Google subscription with `mork login agy`, and Vibe to a Mistral Vibe Pro subscription with `mork login vibe`: Mork renews the logins there.
A Codex on the host with only an API key isn't used: the seat is held behind a red ask that names `mork login codex`.
A Docker that doesn't answer is given 30 seconds first.

Mork doesn't check these, and they are the operator's to see to before running agents there:
- **No cloud credentials within reach.**
  Mork doesn't block cloud metadata addresses, so agents may reach a metadata service and obtain credentials there where the deployment permits it.
  Prevent that access before running Mork in such a place.
- Rootless Docker's default setting that disables host loopback.
  With it changed (`DOCKERD_ROOTLESS_ROOTLESSKIT_DISABLE_HOST_LOOPBACK=false`), containers reach every service on the host's loopback, the web bridge's port included.
- A private network that doesn't use 198.18.0.0/15, where the containers' networks get their addresses.
- An image without Claude settings of its own in `/etc/claude-code`, or Codex ones in `/etc/codex`: Mork doesn't clear them, and they could send the CLI to another provider or login.
  agy's settings in the seat's home are Mork's to write, and it empties them before each turn.
  Vibe's state there is a folder of Mork's own, `~/.mork/vibe`, whose settings it writes before each turn: the image's `~/.vibe` and its `VIBE_*` and `MISTRAL_*` variables reach no turn.

**What a seat gets.**
Its container is made when its first turn is due, and kept through idle time, reloads and restarts of Mork.
It has a network of its own, Docker's default security profile and the image's own user.
Of the host it sees two read-only mounts: its request socket's folder at `/run/mork`, and a copy of the build at `/usr/local/bin/mork`.
A host process of its own, its Mini-Mork (`mork mini <folder>`), makes every Docker call for it.
It lives on through a reload, and Mork starts another when it ends.
Everything of a container on the host is in `containers/<name>/` under Mork home.
Vibe reads its login only from a file of its own user's, so for the length of a Vibe turn the container also holds a private copy of the handed login, at `~/.mork/vibe/oidc_tokens.json`.
It goes when the turn ends, also when the turn's process is killed or Docker stops the container, and before the container is stopped to be kept.
While Mork can't confirm that, no turn of any CLI starts in that container, and a red ask says why: put it right and `resume`, or `docker rm -f <name>` and `resume`, which loses the work that is only in there.
A container that Docker stopped between turns is started again, with its files, when its seat's next turn is due.
A live container that Docker no longer has raises a red ask, and only `resume` makes a new one: a message to the seat waits until then and leaves the ask open.
A stopped container of a completed standalone PR review that Docker no longer has is retired without an ask and recreated with a fresh session on the next commit.
The new one has a new clone for every container card's seat: at the original starting commit for a report card, at the last taken commit for a full card, and at the latest round's commit for a review.
A changed `image` counts for containers made after it.

**A report card's clones.**
Each seat of a container report card (the foreman, its direct-message seat, initial and late researchers, and any seat recreated after container loss) gets its own detached clone at `/work/<project>`, made from a Git bundle at the commit chosen when the report started, with no remote and no host working clone.
Later advances of the project's base do not update existing or newly created report clones.
Mork skips automatic `install` on container report clones; each seat's prompt names the project's configured `install`, `checks` and `test` commands so it can run setup inside its own container when needed.
What a seat writes there is scratch: Mork takes no commit and saves no `.git/mork/handoff/` files from it, and everything goes when the seat or report ends or Docker loses the container.

**A full card's clones.**
Each seat of a full card has a clone of its own at `/work/<project>` in its container, and the host has none.
Mork makes it from a Git bundle of its own repository, and the clone has no remote.
The builder in the card's room works on the card's branch.
Every other seat's clone has a detached head at the last commit Mork took from the builder, or at the base before there is one, and what it writes there is scratch.
Commits are made under the project's configured author.
A newer base comes into the builder's clone as `origin/<base>`, and a newer commit of the builder's into the others' as `origin/<branch>`.
The PR's pushed head that a hosted card's builder is asked to merge comes into its clone as `pr/<short commit>`, again when that clone is made anew.
No file or branch of a seat's own is moved, and the seat's prompt names the newer commit.

**A review's clones.**
Each seat of a full card's review, or of a standalone branch or PR review, has a clone of its own at the round's commit, on a detached head and with no remote.
`origin/<branch>` is that commit, `origin/<base>` (or `origin/<dest>` for a PR into another branch) the round's base, `refs/rounds/<n>` the round before, and `refs/rounds/<n>-on-base` that round as it would be on a base that moved since.
The foreman's is made when a round opens, and the round is asked once it is there.
A reviewer's is made when its next turn is due.
A later round makes the same clone again in place: `.git/mork/` and the files that Git ignores stay, and every other file, commit, branch, hook and setting of the seat's goes.
When files can't be cleaned away, or a script writes new ones meanwhile, a red ask names them and holds the seat until `resume`.
Mork takes the findings that its seat wrote from such a clone and nothing else: no commit, no other file, and nothing when its container goes.
It installs nothing there: the seat's prompt names the project's install, checks and test commands.

**A review's findings.**
Each finding is a folder that its author writes in its own clone, `.git/mork/findings/new/<name>/`, any short name.
Its `finding.md`, UTF-8 text of at most 64 KiB, has the lines `file: <path>`, `line: <a whole number from 1>` and `summary: <the problem>`, and then its proof.
A script that shows the finding is its `index.sh`, with whatever it needs beside it.
When a reviewer's or the foreman's turn ends in a verdict on the round under way, its folders go out with the reply: Mork numbers the new ones in the order of their names, and a changed one is a new version under its number.
They are plain files and folders with plain names, no links, and all that one turn brings out is at most 64 MiB in 1000 files and folders, 8 levels deep.
A folder that isn't so, whose `finding.md` lacks something, or that holds a secret Mork knows goes back to its author with the reply, for the turn's one correction, and nothing of either is recorded.
When the host can't take or keep them, the turn fails behind a red ask, and they stay in the clone.

From the next turns on a finding is `.git/mork/findings/existing/<n>/`, <n> its number, in its author's clone and in the foreman's, which has every one.
Only its author changes it, under the same number: Mork puts the other seats' copies back as they were before each of their turns.
The foreman's `review-fail` names those it accepts in `accepted`: `3` or `#3` for a number, `new/<name>` for a folder of its own in that same turn.
It goes back for correction when one of them doesn't exist, is settled, was changed in the foreman's clone, or was raised or revised by its author after the foreman's turn began.
The request to fix puts every accepted finding still open into the builder's clone, at the accepted version, and in the next round its author has that version too.
Each review numbers its own: when both its branch's and its PR's review ask a builder for fixes, its clone has the folders of the one that asked last.
Either runs its script from the clone's root, `sh .git/mork/findings/existing/<n>/index.sh`: Mork never does.
One that the verdict doesn't name stays with its author and the foreman, and can be accepted later; a settled one leaves every clone.
On the host each version is a folder in `findings/<review card>/` under Mork home, named by its content's hash, until the first daily clean-up after the review ended.
Those of a standalone branch or PR review stay while any of its findings is unsettled, one that no verdict accepted included, since its next review hands them to the seats, and a new finding is numbered past every one before.

Mork's own work on a clone runs in its container, never on the host: `mork container-work`, started like a turn, with no login and no input.
Such work and the seat's turns take turns, one at a time in each container.
After each turn of the builder's that may write, Mork reads the clone's status and takes its new commits as a bundle.
A clone that changes while it is read is read again, five times at most, and then the job fails with words that say so.
The bundle goes into Mork's own repository only if it is at most 512 MiB, holds exactly one ref at the commit its status named, passes Git's object checks and descends from the card's base.
Otherwise nothing there moves, and a red ask or a held action says why.

At the plan's approval the builder's checkout must be where Mork left it, with a clean tree.
If it isn't, the builder is asked to save its work as patches in `.git/mork/handoff/` and put the checkout back, and the request to build follows once Mork has read it so.

Before each turn every container card's seat (a report card, a full card, its review, or a standalone branch or PR review) is handed two read-only folders beside its login, a reviewer the first alone.
`/run/mork/skills` has the seats' skills, which Claude is pointed to and Codex, agy and Vibe find through links in `~/.agents/skills`.
`/run/mork/inputs` has a copy of the card's `work/` folder, of at most 5,000 files and 256 MiB.
Every seat with attachments on its card, a reviewer too, also has `/run/mork/attachments`, as `card.attach` says; none of those is ever left out, and one that can't be copied holds the turn.
Links and special files aren't copied into `inputs`, and the prompt names what was left out: 20 of them at most, and with more `/run/mork/inputs.left-out` lists them all.
A look-back's own inputs, `lookback.json` and for a Dream `corrections.json`, go in first and count once within those limits.
When one of them is missing, unreadable or past the limits, the seat's turn doesn't start: its error names the file and the reason.
Put a missing or unreadable file right and `resume` the seat; `close` a run whose inputs can't fit.

**A container card's candidates.**
Each commit that Mork makes itself for these cards, the submitted head merged with the base and with the PR's pushed head when it lacks that, is made by Git in a new container for that commit alone, never on the host nor in a seat's container.
So is a candidate that needs no merge, and one made again by `resume`.
The container is made from the project's image, on the Docker that `### container` asks for and under the same `agents.slice`, with no network.
Its one mount is a read-only folder with Mork's program, the order and bundles of the commits to merge: no checkout, seat's files, login, token or socket is there.
Its commits carry the project's configured author, and Git and its system settings are the image's.
Mork takes the result into its own repository by the rules of a builder's bundle above, but that a new commit must descend from every commit it was made of; its tree must be the one named, and a result without a bundle must name one of the commits handed in.
The container goes when the job ends, and what a stop, a kill or a restart left goes once the job has settled, at Mork's start or at its regular clean-up.
Until then its files are in `candidates/<job>/` under Mork home.
If Docker doesn't answer, isn't rootless or lacks the image, or the project's section is gone, a red ask says so and `resume` tries again: nothing falls back to the host.
The job of such a candidate has no `container` in its record, which only a seat's or a verification container's has, and `wall` is `none`: its command `container-candidate` and its environment's `MORK_CANDIDATE_IMAGE` tell it from work on the host.

**A full card's install, checks and suite.**
Mork runs them in the builder's container and clone, never on the host, as its other work there, but for the candidates that "A hosted full card's own candidates" below names.
The project's `install` runs once the clone is made and before the builder's first turn, again in a container that replaces a lost one, and again before each suite.
It may change only what the repository ignores: one that moves the commit, or leaves any other file changed or new, fails and names the paths.
An install that fails at the start holds the card behind a red ask until `resume`.
In a replaced container the builder's turns go on beside that ask, since only the builder can repair an install that its own commit broke.
Mork installs nothing in the other seats' clones.

After the last `built` any configured checks run on the commit Mork took, then, when a suite is configured, any configured install and the whole suite.
They wait for the builder's running turn, and its turns wait for them.
Mork reads HEAD and `git status` before and after each run.
A commit that moved, or a path that isn't clean, new files included, voids the result, and the card goes back to its builder with the paths named: the project must ignore what its tools write.
Its review's round, which starts beside the suite once the checks have passed, goes on then; one that had failed by then goes back in the same request.

Each result names that commit, the ID of the image the container was made from and the command, in the card's room and in the journal.
The checks stand only while the commit, command kind and text, and image all stay the same, and a suite that passed on the same tree counts again only for a container card on the same image.
The host's checks folder isn't read for a container card, and no dependency snapshot is used.
Plain checks fail on any ordinary non-zero exit (including silent runs, 134 and 139) and hold behind a red ask on launch failures, signals, exits 126, 127, 129, 130, 131, 137, 143 and `infra_exits`.
Legacy table checks that write no valid report also hold behind a red ask with the command's last lines, as do settings that no container can run them under any more.
A container made before plain checks were added runs an older `mork` binary that refuses a plain checks order, so replace that container before switching its project to a plain command.
`resume` tries again: they are never skipped and never run on the host.
A failed suite's whole log is copied to `.git/mork/suite-logs/` in the builder's clone, and the window shows no live counts for it.

Mork never merges a newer base into such a card before it is published: its builder gets a join, and the new commit is checked and tested from the start.
A container lost during a run raises its seat's red ask alone.
`resume` makes the container, the clone and the install again, and then runs again what was lost.
A run cut short otherwise, as when the machine goes down, isn't tried again by itself: a red ask says why, and `resume` runs it again.

These runs catch mistakes, not malice: a builder can change a tool or fake a result in its own container.
A process that a suite leaves in a process group of its own goes on after it.

**A hosted full card's own candidates.**
On Bitbucket and GitHub a full card is published, waits and merges as one on the host does.
Mork makes two kinds of commit itself, which its builder's clone never had: the approved head merged with a base that moved, and the PR's pushed head merged with a builder's head that lacks it, as after somebody else's push that the operator acknowledged.
Each is checked and tested in a verification container `<card>/verify` made for it alone, by the rules of "A standalone review's verification" below: no seat, login or forge token, a clone at that commit with `origin/<base>` beside it, and the same red asks and `resume`.
The builder's container has no part in it, and its turns go on meanwhile.
When the approved head passes there, nothing is pushed and the approval stands; when the pushed head's merge passes, with its review round, it is published to the same PR and waits for the operator as any new head does.
A failure goes back to the builder.
A failed install's or suite's whole log is put in the card's `work/` folder, so that the builder's next turn finds it at `/run/mork/inputs/suite-logs/<job>.out`, within that copy's limits.

**A standalone review's verification.**
Its candidate, the branch or PR with its destination merged in, is made as "A container card's candidates" above says.
Mork then makes another container for it from the project's image, with a clone at that commit on the branch and `origin/<base>` (or `origin/<dest>` for a PR into another branch) beside it.
No seat, login or turn is ever in it, nothing of the host's checkouts and clones is mounted there, and what a process in it asks of Mork is refused.
The project's `install` and checks run there, then its `install` and the suite, beside the review's round, waiting for test slots as on the host.
For a PR review, Mork reads open findings' threads from the forge on the host before each round, after the foreman's clone is made.
What they leave beside the tracked files is no fault, and a failed install's or suite's whole log stays in its job's folder on the host.
When a live full card of ours holds the reviewed PR, the log is also copied for its builder: to the card's `work/` folder, as a hosted full card's own is, or to `.git/mork/suite-logs/` in the clone of a card on the host.
The container goes once the checks and the suite are over, though the round goes on, and when the review is stopped, closed or asked again, or the candidate is made anew.
With no checks configured and a suite's pass remembered, none is made.

Results name the commit, the image's ID and the command, and say that they come from "its verification container".
A suite's pass is remembered for its tree, command and image; the checks run for every candidate.
A run that moves the commit or changes a tracked file, checks that can't be trusted, a container that Docker lost or couldn't make, and a run cut short hold the review behind a red ask.
`resume` runs it again in a new container at the same commit, never on the host.

A new commit or `review.branch` during a live review keeps the seats and their containers, and the new candidate gets a verification container of its own.
When a branch review ends, its seat containers go; a later review keeps its seats, their open findings and scripts, and starts new sessions in new containers.
When a standalone PR review finishes posting and any closing turns end, its seat containers are stopped without removing them, with no live turn, login or Mini-Mork, and kept while the PR stays open: a later commit, retarget or moved-destination run starts only the seats it needs again, and a stopped container removed from Docker meanwhile is recreated with a fresh session.
Once the forge reports the PR merged, declined or superseded, or Mork merges it, those stopped containers go.

**Git in the operator's checkout.**
In a project with this section, and for a container card that outlives it, Mork runs Git in the checkout at `repo` with its hooks and its file-system monitor off: a landing's fetch and merge, the backup push after it, their retries and the look after a crash.
A hook there can be a file that a landed commit brought, or a manager that runs what tracked files say.
The operator's own hooks there don't run for these steps either, so a project whose backup needs one, as Git LFS does, doesn't fit.
The backup remote's own hooks still run, and projects without the section keep theirs.
These steps are held like any failed landing or backup while the checkout's Git config is read from or includes a file of its work tree, there already or not, or while the repository's own config names a filter command.
Filter commands of the user's global Git config are allowed.
Any other command that the Git config takes from the work tree isn't detected.

**What it reaches.**
Every process in the container, a script between turns included, reaches the internet, the host's private network and the services the host offers on its address there.
There is no list of allowed sites and no approval: whatever a process there can read, it can send to any of them.
It resolves names with Docker's default DNS, which also answers for names only the host's own network knows.
It gets IPv4 only.
No port is published, and each container is alone on its Docker bridge network, so one agent can't connect to another's container, but for its own card's preview in the builder's container while it runs.
The Docker socket and the operator's socket aren't in it.
The network has the container's name and a /29 range from 198.18.0.0/15.
It is made before the container and removed after it.
One deleted while its container was stopped isn't made again: Docker refuses the start, and the seat waits behind a red ask.

**The project's host_ports.**
Each port in the project's `host_ports` opens on `127.0.0.1` at the same number in the container, and leads to that port on the host's own `127.0.0.1`, also for a service that listens only there.
It carries TCP alone, so a database's Unix socket on the host stays out of reach.
Use `127.0.0.1` rather than `localhost`, which some clients take for a Unix socket or for IPv6.
A port the container can't open stops it from starting, and the seat's red ask names the port.
Connections go through the request socket below to the Mini-Mork, which checks each new one: the caller is a process of its own container, the port is in the project's `host_ports` now, and Mork doesn't protect it at that moment.
The web bridge's port and every configured tunnel's are refused even when listed.
A refused connection is closed without a word.
A container has at most 256 of these connections open at once, apart from its requests.
They go on while Mork reloads or is away; when the Mini-Mork ends they end with it, and new ones work once Mork has started another.
Once Mork loads a change that takes a port away, each new connection to it is refused, from running containers too.
Connections already open to it stay until either side closes them.
A port added to `host_ports` appears only in containers made after that.

**How a CLI signs in.**
For each turn Mork writes one file into `/run/mork/login`, that the container can read and not change: `.credentials.json` for Claude, `auth.json` for Codex, `antigravity-oauth-token` for agy, `oidc_tokens.json` for Vibe.
Claude's holds the access token of the turn's pool, when that ends, its scopes and plan, and which job, pool and account it is for.
Codex's holds the access token, the account ID, when it was last renewed, and which job and account it is for.
Its refresh token is empty, and its identity token is one Mork makes, unsigned, with the user ID, the account ID and the plan alone: the real one can be traded for an API key.
agy's holds the access token, its type and when it ends, how it signed in, and which job and account it is for, the account as digests alone.
Vibe's holds the identity token, which is what Vibe signs its requests with, when that ends, the account, organization and workspace it is for, and which job it is for; a word stands in place of the access token.
It is the real identity token: what else Mistral accepts it for isn't known.
The refresh token, other pools, other sign-ins and the host's login folder never enter a container, and nothing a container writes comes back into a login.
The file goes when the turn ends; one left by a Mork that was killed goes once Mork runs again and its turn has ended.
Any process in the container can read the token while the turn runs, copy it and send it out, and removing the file doesn't revoke a copy: it works until it ends or the provider revokes it.

Mork renews a login on the host, before a container's turn starts and while one runs, by starting its CLI there without asking any model.
It runs as the engine's user, in no wall and no container, so it needs neither Bubblewrap nor Landlock.
It starts in `login-home/`, with an environment of its own and no settings of a project's.
Claude's and Vibe's are due with less than 5 minutes left.
Codex's is due with less than 30 minutes left, which Mork also sees after each of its minutely usage reads, and a turn waits for it only with less than 5 left or after the login was refused.
Mork renews Codex's only while no turn runs Codex on the host itself, outside containers: such a turn's own Codex renews the login at its next request once it was refused or has less than 5 minutes left, and two renewals at once would spend the same refresh token.
agy's is due before a turn alone, as the next part says.
A container's seat that needs the login meanwhile goes on once that turn has renewed it, or once it has ended and Mork has.
After 10 minutes it is held behind a red ask that names the seat on the host; `resume` starts the wait again, as a restart of Mork does.
A turn that would start Codex on the host waits in turn until a renewal by Mork has ended.
Mork has Codex renew a private copy of the login, and publishes it only while the shared login is still the one the renewal started from, so a sign-in made meanwhile stays.
Mork stopped by force in the moment between the two loses that login, and `mork login codex` brings it back.
Claude renews in its pool's own folder, where its lock also covers host turns.
Vibe renews a private copy of its login too, under the lock of `mork login vibe`, so an open sign-in or a usage read has the renewal wait.
While `mork login claude <pool>` runs, however long it is left open, Mork leaves that pool's login alone and counts no failed try, and a seat that needs the login waits for the sign-in to end.
Mork doesn't start Claude while the pool's folder holds a symbolic link; `logs/app.log` names the link.
A turn about to start also waits for a renewal of its login that is already running.
Running turns get the new access within a moment, but for agy's.
A try is cut after 45 seconds, Codex's after 60, and the next follows 30 seconds later, or 5 minutes later while the access still lasts longer than that.
Mork's own read of Codex's usage never renews the login, so a reload or a stop ends it without waiting and loses nothing, and it never runs beside a renewal by Mork.
After Mork starts, a container's Codex turn waits for the first such read, 20 seconds at most, which tells whether the login was refused.
Without Codex on the host that read fails at once, and the turn goes on with the login as it is.
After four failed tries a seat that waits for the login is held behind a red ask; `resume` tries again.
When Claude's provider refuses the renewal, Mork says so in `main`, and the pool stays closed until `mork login claude <pool>`: a seat whose pair the engine chose moves to another open pool, or waits if it has none.
A reload or a stop of Mork waits for a renewal under way.
When Claude's access is refused during a turn and the login is due, Mork waits for one renewal and then runs the turn again; otherwise the pool closes until its login changes, for host seats too.
When Codex's access is refused during a turn, the turn ends in a red ask that says so, and the seat's next turn starts with a renewal.
When Vibe's is refused, its pool closes until Mork has read its account and billing again, unless only the age of the turn's access was the reason: the seat's next turn then starts on the login that Mork renewed.

When a Claude pool, Codex or Vibe is signed in to another account, or Codex to another user, during a turn, that turn finishes on the account it started with and never gets the new one's access.
Mork says so once on the card and leaves the turn's later usage readings out.
If that turn is then refused, or reaches a limit, it ends in a red ask and isn't run again by itself; a Codex turn does so on any error.
The next turn uses the new account.

**agy's login.**
An agy without a refresh token reads its access once, and asks its model nothing more when 5 minutes of it are left.
So nothing is renewed for a running agy turn, and none gets new access.
With less than 30 minutes left, or a login that doesn't say when it ends, a turn waits for a renewal on the host first.
When that has just failed, the turn starts all the same on 6 minutes or more; with less, the seat is held behind a red ask after four failed tries.
Mork renews by running `agy usage --json` on a private copy of the login, and publishes what it left only when its tokens changed and the shared login is still the one the renewal started from.
It holds the lock of `mork login agy` meanwhile: an open sign-in or a usage read has the renewal wait.
A login that isn't there, or whose tokens aren't under `token` as agy keeps them, holds the seat before its turn starts, with an ask that names `mork login agy`.

When a turn's access ends before its reply, agy says so and stops, with what it did kept in its conversation.
Mork then has the seat go on in the same conversation, in a new turn that is told to look at what is done and to finish the rest: the first request is never sent again.
That takes all three: agy's own words for it, access that had at most 5 minutes and 10 seconds left when the turn ended, and a conversation that had begun.
Any other error of agy's, a refused login in the middle of a turn among them, is an ordinary failed turn.
The turn that goes on starts on 10 minutes of access or more.
If it stops for the same reason without having completed one answer or one tool call of its own, the seat is held behind a red ask, and nothing repeats by itself.
A closing turn that stops this way is given up.
A reply that agy had finished before a late command woke it again counts as the turn's.

A turn goes on only on the account it began on, which Mork checks on the host just before.
When both logins name an email, a digest of it decides.
Otherwise Mork goes by the refresh tokens that followed each other through its own renewals, which it keeps as digests in `logins/agy/line.json`; a sign-in begins anew.
Another account, or one that Mork can't tell, holds the seat behind a red ask with the unfinished turn still owed.
Signing in to the first account and `resume` go on; `resume --agent` for the seat goes on with whatever account is signed in then, and a message only has Mork check again.
`fresh`, or a `pick` of another CLI, begins a new session in place of the unfinished turn.

Messages sent during an agy turn wait for its next turn, as on the host.

Claude in the container signs in with that file alone.
Mork takes the image's own `ANTHROPIC_*` and `CLAUDE_*` variables from its environment, and its settings for the turn outrank keys, providers and logins named in the home.
Before the task is sent, Claude must show the account the login is of.
If it shows none within 20 seconds it is started again, three times in all.
A turn that shows none then, or shows another account, ends in a red ask with its task never sent.

Codex in the container signs in with its file alone too.
Its home there is `~/.mork/codex`, where its sessions stay; the image's `~/.codex` isn't read.
Before each turn Mork empties `config.toml` and `environments.toml` in it.
It takes the image's own `OPENAI_*` and `CODEX_*` variables from Codex's environment, and points Codex's own renewal at an address where nothing answers.
Codex is given its thread and its task only after it shows the user and account the login is of.
It is asked up to three times, 5 seconds apart; another account ends the turn at once.

agy in the container signs in with its file alone too, and shows no account before its task.
Before each turn Mork links `~/.gemini/antigravity-cli/antigravity-oauth-token` to the handed file, and writes an empty `settings.json` beside it, which could name another provider.
It takes the image's own `AGY_*`, `ANTIGRAVITY_*`, `GEMINI_*` and `GOOGLE_*` variables from agy's environment, so no API key is used, and gives it no session bus, where agy would look for a keyring.
An image without `agy` ends the turn in a red ask that says so.

**How a turn runs.**
Each seat's turns run in its own container, so several seats work at once.
Its CLI starts there in its clone at `/work/<project>`, as the image's user, with the container's environment, `MORK_AGENT`, `MORK_CARD`, `MORK_PROJECT`, `MORK_CLONE`, on a full card `MORK_PORT`, and Mork's settings for that CLI.
Mork writes the turn's job folder as for any seat, and the container's Mini-Mork runs it from there: it has Docker start one process, `mork container-hold`, that starts the CLI, gives it its task once its account is checked, and records its output and its end in `~/.mork/turns/<job>/` of the container.
A second process, `mork container-link`, brings that output to `out.jsonl` and `err.log` of the job folder and takes in what the Mini-Mork wrote to `in.jsonl`: the prompt, then each message delivered during the turn.
A lost link, Mini-Mork or engine loses nothing: another goes on from what those files hold, and the CLI is never given a task or a message twice.
Output the host hasn't taken yet waits in the container, up to 16 MiB of each stream; after that the CLI waits.

**When a turn can't go on.**
`stop`, and Claude's first usable reply, end the CLI alone: it is asked to end, and killed after 10 seconds.
Codex ends by itself after its reply, once its input is closed.
A script it left running with `setsid nohup` goes on in the container.
While Docker doesn't answer, the turn is neither settled nor run again.
Mork keeps trying, and after 30 seconds to a minute says so once on the card.
When Docker stopped the container, it is started again to read what was recorded there, and the seat's next turn is told that its scripts ended.
A reply recorded whole still counts.
A turn whose end nobody recorded is lost, as when its container stopped or was removed in the middle: that raises a red ask at once, and nothing more of the seat runs until `resume`, whatever message reaches it.
The ask closes at that `resume`.
In a new container the seat begins a new session.
A report card's seat gets a fresh detached clone at the report's original starting commit, even if the project's base has advanced.
A review's seat gets a clone at the latest round's commit, and what the old one kept in `.git/mork/` is gone.
A full card's builder gets a clone at the last commit Mork took, and is told that what it did since then went with the old container.
Once its last `built` was taken it is told nothing, and Mork runs again what was lost.

**How it reaches Mork.**
In a container, `mork ctl` and `mork manual` go through the one socket in `/run/mork` to its Mini-Mork, which passes their words to Mork with the text of any `--<name>-file` attachment (such as `--text-file` or `--task-file`), while bare `--file` citations travel as path words alone.
Every process of the container may use it, a script left running between turns included.
Mork runs each command as the container's own seat, with that seat's rights and no others.
The Mini-Mork answers only a process whose cgroup is its own container's.
A command that gets no answer is sent again under the same request ID, after 100 ms at first and up to 5 s apart, with one warning after 10 s, until Mork answers or refuses it.
What a command changed is saved with its answer, so a repeat gets that answer and changes nothing again.
The same ID with other words is refused.
A script's message to its own idle seat wakes it; one to its own stopped, paused or failed seat waits as news, and one to its own cut seat is read after `resume`.
A command and its attached files are at most 2 MiB, the command itself at most 1 MiB, and a container has at most 64 requests open at once: one more waits its turn by trying again.
From inside, `mork test`, `watch`, `build`, `pin`, `reload`, `door file.get` and a `say` with images are refused, each naming what to do instead.
The card's builder may restart its card's preview from there while it is on.

**How it ends.**
The container, its network, its Mini-Mork and its folder go when the seat or its card's run ends, once Mork has compared its label, its mount and its ID; a completed standalone PR review stops its seat containers instead and keeps them without a Mini-Mork until the PR merges or closes.
Before a full card's builder's goes, Mork saves what its clone still holds in the project's records, at `handoffs/<card>-<run>/`: its `.git/mork/handoff/`, the commits Mork hasn't taken and the uncommitted changes, up to 1 GiB, and files the usual handoff note when there was any of it.
If that can't be saved, the container stays and its removal is held.
Nothing can be saved from a container that Docker no longer has.
A failed removal is held with an ask: `action.retry` tries again, and `action.drop` gives up, leaving the container and its network for the operator to remove with `docker rm --force <name>` and `docker network rm <name>`.
While a container exists, `pin` and `reload` are refused for a build that doesn't speak its Mini-Mork's protocol, except for stopped seat containers of completed standalone PR reviews: an otherwise valid upgrade discards only those whose protocol the target build can't speak, when the target build starts, and preserves compatible ones, while live cards, running agents, closing turns and containers still stopping still block incompatible upgrades.
Upgrading a state from schema versions 76 through 88 is refused before writing or migrating while any container report card from an older build is still live or winding down (retiring seats, containers, unsettled jobs, owed work or pending cleanup actions), naming the affected reports so the operator can finish or close them on the previous build and let cleanup finish before retrying; on versions 76 through 88, unrelated cards, host reports and completed history with no pending cleanup do not block the upgrade (states from before version 76 still require everything live to drain, as `### reload` says).
Upgrading a state from schema versions 76 through 92 is refused before writing or migrating while a live full card has a mock that is open or approved, a card whose PR awaits its merge included, naming each so the operator can land or close it on the previous build; cards whose mock was skipped, that have none or that have ended do not block it.

Run `docs/container-agents-demo.sh` on a disposable host to see all of this on real Docker: with stand-in CLIs, or with the real `claude` and `codex`, made-up accounts and a stand-in provider.
`docs/container-agents.md` says what each run needs and shows, what to know before giving this a real account, how to pilot one full card with it, and what only a live account can show.

### web_port and web_assets

In `mork.toml`, `[mork] web_port` enables the localhost HTTP and WebSocket bridge, bound on `127.0.0.1`.
Without `web_port`, no bridge starts; `web_port = 0` lets the OS pick an ephemeral port for tests.
Both settings are read when the engine starts and take effect on the next start or reload.

The bridge serves a folder of built static web UI files without a key on every `GET` or `HEAD` path other than `/ws`.
`[mork] web_assets`, when set, names that folder, used as written even when it is missing.
Unset, the bridge serves the `web/dist` beside the running binary: a build's own `builds/<commit>/web/dist`, or a release bundle's, when its `index.html` reads with no symlink on its path.
A reload or a rollback therefore changes the engine and its pages together.
With no folder, or a missing one, every non-`/ws` path answers `404`; other HTTP methods answer `405`.
Files are served confined beneath that folder with no symlinks followed, `/` maps to `index.html`, and an extensionless path or a `/cards/<id>` path (dotted ids included) naming no existing file falls back to `index.html`.
The repository's web pages are built by `cargo xtask web` into its `web/dist`, which `web_assets` may name.

`/ws` belongs exclusively to the WebSocket relay, which opens one `mork.sock` connection per WebSocket and carries one protocol JSON line per text frame both ways, with the operator's authority.
Every upgrade must carry the 64-hex secret from `<home>/web.key` (created once at mode `0600`, masked in logs and outward checks, never written to any log) in `/ws?key=<hex>` or `Authorization: Bearer <hex>`, or it answers `401`.
An `Origin` header, when present, must be `http://` on `localhost`, `127.0.0.1` or `[::1]` (any port), else `403`; a non-GET method answers `405` and missing RFC 6455 upgrade headers answer `426`.

### MORK_ACCESS

`MORK_ACCESS` in the engine's environment names an access folder, through which members of one Linux group use a Mork that runs as another user.
Unset, only the engine's own user reaches it.
A member of the group is the operator: any process of that account can do what the operator can, and may send as `orchestrator:<project>`.
Anyone else but the engine's user is refused before Mork says hello.
The engine keeps `mork.sock`, a copy of each recent build at `builds/<commit>/mork` and the link `mork` to the running one there.
Its home stays private, with `mork.sock` a link to the access folder's, and every wall shows the access folder empty.
One access folder serves one engine.

The folder belongs to the engine's user, and its group is the one let in.
The engine refuses to start, and a reload is refused, when the folder is missing, lies under `/run`, contains the home or lies in it, or can be written by its group or others.
Every folder above it must belong to root or the engine's user, with the same limit on writing.
Start the engine from its own build, never from the copy in the access folder.

**Setting it up**, here with the user `mork`, the group `mork-operators` and the desktop user `alex`.
1. As root, create the group, add the desktop user and make the folder.
   The setgid bit in its mode gives the socket the group without `mork` belonging to it.
   ```sh
   groupadd mork-operators
   usermod -aG mork-operators alex
   install -d -o mork -g mork-operators -m 2750 /srv/mork
   ```
   Log `alex` out and in again: a process keeps the groups it started with.
2. Make Mork's home `0700` as `mork`, and `alex`'s home unreadable to `mork`: a wall hides only the home of the user the engine runs as.
   The checkouts named in `mork.toml` must belong to `mork`, since git refuses another user's.
3. Set `MORK_ACCESS=/srv/mork` in the engine's environment, stop the engine fully and start it.
   A reload keeps the environment the engine started with.
   Changing the folder's group later takes a full restart too, since a reload keeps the socket with its old group.
4. For `alex`, set `MORK_HOME=/srv/mork` for shells, the graphical session and every orchestrator, and link the command with `ln -sfn /srv/mork/mork ~/.local/bin/mork`.
   That link follows the running build, while a link to one build breaks when its copy is removed.
   `mork install` then adds the desktop entry.

**From the other account**, `mork ctl` works through the socket and hands over to the running build.
`mork` opens the running dashboard and never starts an engine, and `mork web` prints its link.
`mork status`, `mork build` and `mork pin` need the engine running.
`mork doctor`, `mork login`, `mork init` and `mork live-check` run only as the engine's user.
An orchestrator there uses `orchestrator_waits = true` and runs `wakes` again after each batch: `orchestrator_session` reaches only sessions of the engine's user.
The engine's desktop notifications don't reach that account.
`say --images` and an orchestrator's `door file.get` carry the file's bytes over the socket, as their entries say.

**Going back to a build without `MORK_ACCESS`** requires a full stop and start: `reload` refuses it while `MORK_ACCESS` is active, because an older build would keep the access socket open without hiding it from walls.
A full start of that build binds a private socket and shuts the group out until a newer build runs again.
To stop using it, unset the variable and restart the engine fully.

**Checking the accounts** takes a disposable machine with the engine's user, a user whose primary group is the operator group, one with it as a supplementary group and one outside it.
1. As each member, run `mork ctl status`, `mork` and `mork web`.
2. As the outsider, `mork ctl status` fails to connect.
   Run `chmod o+rx /srv/mork` and `chmod o+rw /srv/mork/mork.sock`, and it answers `Mork sent no hello`: the engine itself refuses.
   Then set both modes back with `chmod o= /srv/mork /srv/mork/mork.sock`.
3. As a member, leave `mork ctl --as orchestrator:<project> hook` and `wakes` running, reload to another build, and check that both reconnect and that `mork ctl --as orchestrator:<project> status` answers.
4. As a member with `MORK_HOME=/srv/mork`, run an older build's `mork ctl status`: it hands over to the running build.
5. As a member, try to remove or replace `/srv/mork/mork.sock`, `/srv/mork/mork` and the running copy: each is refused.
   Reading Mork's home, its `logins/`, `web.key` and the engine user's Docker socket is refused too.
6. In a walled seat's turn, `/srv/mork` is empty.
7. As a member, `mork ctl say <place> 'Look at this' --images <path>` with an image over 1 MiB that only that account can read, to a paused card's seat, then delete the image and resume the card: the seat sees it.
   With an unreadable path, or a file over 20 MiB, nothing is posted.
8. As a member, `file.get` a file over 1 MiB with `mork ctl --as orchestrator:<project> door`: the `file` it answers has the source's checksum and mode `0600`.
   `mork ctl door.file <action> 0` for that call is refused, and so is the same command as another project's orchestrator.

### context_cap

In `mork.toml`, `[mork] context_cap` sets the shared auto-compaction context cap in tokens for Claude, Codex, agy and Vibe seats, defaulting to `200000`.
Valid values are `0` (omits the compaction overrides) or `100000` through `1000000` inclusive.
When active, the cap is passed to Claude via `--autocompact`, to agy via `AGY_CLI_AUTO_COMPACT_OVERRIDE`, and to Vibe as `auto_compact_threshold` in the seat's `.vibe/config.toml`, or a container's `.mork/vibe/config.toml` (for models without a catalog threshold of their own).
For both Codex launch paths, it sets `model_auto_compact_token_limit` on the full active context (`model_auto_compact_token_limit_scope` set to `total`).
The raw `model_context_window` is the cap multiplied by `10/9` and rounded up because Codex limits the compaction threshold to 90% of the raw window.
Codex still enforces each model's maximum window.
Seat indicators, `/usage` contexts, prompt `Context size` lines and fresh-session rollover use the smaller of the reported window and the cap, or whichever is available when only one is known.

### fresh_context_percent

In `mork.toml`, `[mork] fresh_context_percent` accepts whole percentages from `0` through `100` and defaults to `70`.
A seat starts a fresh session at a boundary when its stored usage exceeds that percentage of the effective window shown under “Context size”.
A boundary is a full card’s builder taking a fix, “Join the base” or “Merge the PR's head” request, a review card's foreman taking its first turn of a round after the first, or a returning reviewer taking its first turn of such a round.
At 70% of 200,000 tokens, 140,000 keeps the current session and 140,001 starts a fresh one.
Zero disables the percentage trigger.
Reported compaction independently triggers a fresh session at the next boundary, even after intervening turns, as does a prompt cache already cold there (Claude 60 minutes, Codex 30, agy 20 after the session's last turn; Vibe treats its prompt cache as cold until measured, and a session with no recorded last turn counts as cold).
On a card of several deliverables, the builder's session also starts fresh at its first fix or join; a warm session past one keeps its later ones.
A `built` that finishes a deliverable another follows starts one whatever the percentage, as `start` says, and so do the outline's approve and `brief`.
Claude, agy, Vibe and Codex's app-server support the percentage check when both usage and window are known; `codex exec` reports no usage.
Claude, agy, Vibe and walled Codex report compaction.

### codex_resets_url

In `mork.toml`, `[mork] codex_resets_url` names the announced Codex resets feed, defaulting to `https://codex-resets.com/api/v1/status`.
A non-empty value must be an `http://` or `https://` URL with a host and no whitespace, and an empty string turns the polling off.
The engine reads the feed 5 seconds after start, then every 30 minutes, each read cut at 10 seconds.
A future `scheduled_for` on a `scheduled` `data.scheduled_reset` sets the `codex` pool's announced reset, kept apart from its manual prediction.
A null or missing `scheduled_reset`, another `status`, or a missing or passed `scheduled_for` clears it.
A failed read, a status other than 200 or a malformed answer is logged and leaves the announced reset as it was.
The announced reset expires at its deadline, and a start with the feed turned off clears it.

### update_check_url

In `mork.toml`, `[mork] update_check_url` defaults to `https://mork.sh/api/version` and accepts an `http://` or `https://` request URL.
An empty string or `MORK_NO_UPDATE_CHECK=1` in the engine's environment disables the request.
The engine sends a GET at startup and 24 hours after each attempt while it keeps running.
The schedule stays in memory, so a restart or reload starts a new one.
The `User-Agent` is `mork/<version>` with the release tag's leading `v` removed, or `mork/0.0.0-source` for source builds.
The request sends no install ID.
For tagged builds, a newer `latest` version and its `url` from the JSON response appear in Main once per release while the engine runs.
Source builds send the request and show no update notice.
A failed check is recorded in the app log.

### caches and cache_files

In `[mork]`, `caches` lists directories and `cache_files` lists individual files to share read-write across seat walls.
Both lists default to empty.
Each path is relative to HOME and consists of one or more normal path components.
Use a single type for each path.
A listed directory already includes its descendants.
Mork keeps the shared copies under its own `caches/` folder.
A missing entry starts empty.
For Cargo and npm, use `caches = [".cargo/registry", ".npm/_cacache"]` and `cache_files = [".cargo/.package-cache", ".cargo/.package-cache-mutate"]` so Cargo processes use the same locks.

### npm_ci

`[projects.<name>.npm_ci]` reuses one `node_modules` tree across a project's checkouts in place of running `npm ci` in each.
A project without the table installs as before.
`command` is the `npm ci` line with its flags and must begin with `npm ci`.
`inputs` lists further committed files the installation reads, such as a Puppeteer settings file or a script that `prepare` runs.
`after` is the command each checkout runs once its copy is in place, where `install` would have run.
`keep` is how many trees the project keeps, three by default; the least recently used go first.
The table needs the project's `install`, which still runs whenever no snapshot can be used.

```toml
[projects.shop]
install = "npm ci --no-audit --no-fund && bower install && npm run assets"

[projects.shop.npm_ci]
command = "npm ci --no-audit --no-fund"
inputs = [".puppeteerrc.cjs", "scripts/prepare.cjs"]
after = "node scripts/prepare.cjs && bower install && npm run assets"
```

A tree is keyed by the project, `command`, the committed `package.json`, `package-lock.json`, root `.npmrc` and each `inputs` file or its absence, the `node` and `npm` on the job's PATH, a digest of `[mork] env`, and the platform.
`node` counts by its resolved path, size and time, and `npm` by its own package's version and its `package.json`'s size and time, so an upgrade in place makes a new key.
On a miss the engine runs `command` in a job of its own, owned by `<project>/snapshot`, in a private folder that holds only those committed files, with a fresh HOME and with no card's clone, no shared cache and no telemetry credential.
Its network is the project's `install` job's: the ports in `[mork] ports` and the project's `ports`, never a seat's domain proxy, so a download `install` reaches, a browser's included, is reached the same way.
A candidate's commits pass the secret scan before a fill for its checks starts.
Root lifecycle scripts run there without `.git` and without the rest of the sources: declare what they read in `inputs` and repeat per-checkout steps, Git hooks among them, in `after`.
When it exits 0 the engine publishes its `node_modules` by one rename; the installs waiting for it then each copy the tree.
A card's clone, a review round's clone and each walled train run copy the tree into their own `node_modules`, replacing what was there, and run `after`.
No checkout writes a tree another restores.

The project's `install` runs instead when the commit has `workspaces`, a dependency linked to a local folder, a `file:` dependency that is no `inputs` entry, a committed `npm-shrinkwrap.json`, or no `package.json` or `package-lock.json`.
It also runs when the checkout's own keyed files differ from the committed ones, an untracked `npm-shrinkwrap.json` included, when `npm`'s package can't be found behind the `npm` on the PATH, when the copy fails or its entry goes meanwhile, on a host without a wall and in a train's run outside the wall.
A failed fill publishes nothing: the installs waiting for it run `install`, and the key is filled again by the first install that needs it ten minutes later.
A machine-wide npm configuration is not in the key: remove `<Mork home>/snapshots/<project>` after changing one, and the next install fills it again.

A job that had an entry prints `snapshot <key>: restored` or `snapshot <key>: fell back to the install: <why>` first in its output, in the job's folder under `<Mork home>/jobs/`; `mork ctl status --jobs --all --card <card>` gives the job's id.
The fill job's output ends with `snapshot <key>: published` or `snapshot <key>: not published: <why>`.
The app log says why a checkout had no key.

### skills

In `mork.toml`, `[mork] skills` names an optional absolute folder path (with no `.` or `..` component) whose regular files are merged with the built-in skills at startup into the same content-named folder mounted in every wall.
Symlinks and non-regular files inside it are skipped, and a missing folder uses the built-in skills alone.
At the top level, `.claude-plugin`, `hooks`, `commands`, `agents` and `.mcp.json` are reserved plugin paths.
Any other error opening the folder, a regular file or directory at a reserved path, or a file colliding with a built-in skill fails startup.

### tickets and review_tag

In `mork.toml`, `[projects.<name>.tickets]` with `kind = "azure-devops"` requires `api` (an HTTPS work-items API URL without a trailing slash), `page` (an HTTP or HTTPS ticket page URL prefix) and `token` (the absolute path to the token file).
Every wall masks all projects' ticket token files.
Log redaction and outward text checks use those same configured files.
Projects with `tickets` parse ticket numbers from card notes and PRs, format PR titles, branches, descriptions and room details from them, and require a `PR wording` note before publishing a PR with tickets.
`[projects.<name>.forge] review_tag` names a non-empty title substring that triggers automatic PR review into any destination branch on a hosted project with an eligible source branch.

### colleague_review

In `[projects.<name>]`, `colleague_review = "standard"` is the default for colleagues' PRs and branches.
For structured legacy reports it filters known ESLint style, copies and words findings, while an empty `findings` list passes through unchanged.
For plain `checks`, a failed run passes its exit code and bounded output through verbatim without inventing line numbers.
Set `colleague_review = "full"` to send every check finding.
Full reviews enforce the repository's AGENTS.md, architecture and test style.
The author and stakeholders decide product behavior.
Reviewers report broken behavior and regressions.
Under either bar, step 3 of the `reviewing-a-topic` skill says what is a finding and what stays a note.

### pools

In `mork.toml`, each `[pools.<name>]` entry configures one quota pool.
The built-in pools are `codex`, `"agy gemini"`, `"agy 3p"` and `vibe`, quoted when the name has a space: each takes `monthly`, its subscription price in whole dollars a month, and an optional `points_per_dollar` (still accepted and validated as a positive number on `vibe` for compatibility, but ignored there; and `five_hour_points_per_dollar` on every built-in pool except `vibe`, which has no five-hour window and refuses it).
Any other name is a Claude subscription, set with `cli = "claude"`, taking an optional `label`, `monthly`, `exclude_models`, `points_per_dollar`, `fable_points_per_dollar` and `five_hour_points_per_dollar`.
Its name uses `[A-Za-z0-9._-]`, not `.` or `..`, and its pool ID, as `mork ctl usage` lists it in `pools`, is `claude <name>`.
Its label, `claude <name>` by default, names it in Settings Usage, the sidebar and the dock's model picker: non-empty, unique, and neither a built-in pool's name nor another Claude pool's name or ID.
`points_per_dollar` is the pool's weekly quota points per API dollar (`fable_points_per_dollar` its Fable week's) on non-Vibe pools; on `vibe`, the monthly percentage points per API-equivalent USD are derived from the verified `vibe_budget.initial_budget` and `vibe_budget.currency` (`100 * units_per_usd / initial_budget`, using Mistral 5 Flash list-price ratios `1` for `USD` and `0.85` for `EUR`, with no conversion for other currencies), used directly for monthly reservations and spare and scaled once by `13/3` in weekly-basis ranking, while any configured `[pools.vibe].points_per_dollar` has no effect and never overrides provider billing or lets invalid billing pass.
`five_hour_points_per_dollar` is its five-hour window's, a positive number; when omitted, its weekly rate times a shipped multiple: 3.6 for Claude and Codex, 3.2 for `agy gemini` and 2.0 for `agy 3p` (not applicable to `vibe`).
Every configured Claude pool runs at once, each with its own login (see `mork login`), price, rates, limits, stance and reservations.
Use `exclude_models = ["claude-fable-5-2"]` to bar that model on one Claude pool.
Use distinct full Claude model IDs.
Omit the field or give it an empty list to allow every Claude model.
A Claude usage-credit rejection closes that model on its launch pool until the reported reset or a credential change, whichever comes first.
If Claude supplies no reset, the pair waits for a credential change.
Other models on the same pool can still run, and the closure survives a restart.
Setting `monthly` opts a pool into engine choices (see `pick`).
The amount never affects scoring, and a manual `pick` needs no `monthly`.
`init` writes none.
The score table the engine chooses from, its Elo and API dollars per task for each seat, topic and pair, its demand, caps and fixed difficulties, ships in Mork's code and changes only with a release.

### tunnels

In `mork.toml`, each `[tunnels.<name>]` entry configures an SSH web forward.
The engine validates the entries and reserves their local ports.
Settings > Tunnels lists the configured forwards in name order.
Open starts the connection.
Once SSH is ready, clicking the URL opens it in a new tab.
A failed or dropped connection shows its error and offers Retry and Close.
Each entry requires `alias` (an SSH alias, non-empty, not starting with `-`, with no whitespace), `port` (non-zero unique local port), `remote_port` (non-zero remote port) and `url` (`http://` or `https://` browser address).
Set `auto_open = true` to open the tunnel on a fresh startup.
It defaults to false.
Open requests are remembered across startup and reload, including failures and drops.
Close clears the request and preserves the boot setting.
The engine closes its forwards on exit and before a reload.

Edit changes the name, SSH alias, ports, URL and boot setting in `mork.toml`.
Save applies the change immediately.
Changing the alias or a port reconnects an open forward and interrupts its current connections.
Renaming a forward carries its open request to the new name.
The dashboard and live cards’ assigned preview ports are reserved.

## Commands

### search

Finds commands by their syntax and help text in this binary's reference.

Every query word must occur somewhere in the signature or full entry, in any order and regardless of case.
Give the words separately or as one quoted query.
Each result shows the exact signature and a short matching passage, in manual order.
A match in the signature or opening line shows the opening summary.
With `--json`, the same results form an array of objects with `signature` and `snippet` strings.
With no matches, plain text prints nothing and JSON prints `[]`.
An exact `--help` argument anywhere after `search` prints this entry.
Search runs locally, including inside a wall.

Example: `mork ctl search merge queue --json`

### watch

The views of places, as they change: a live stream, not a one-off read.

Answers `{"watch": {"places": [...]}}`, then one line per place, `{"event": {"view": <view>}}` (`{"event": {"screen": ...}}` for `screen`), sent again when what it says changed: a state change that leaves a place's view as it was, its `revision` apart, sends nothing.
A place is `main`, a card's room (`ex-550`), a DM (`ex-550/builder/dm`) or `screen`.
Archived spec rooms and challenge places can be read by their original names.
A seat watches only the places of its own card's project's cards; a seat of Mork's own project, an orchestrator or the operator any place.
Naming a place outside that reach, `main` and `screen` included, refuses the whole watch, as does a seat of no card.
Without `tail`, a view carries the place's whole conversation, within its line; with it, only its latest `tail` messages, and the earlier ones whose ask is still open (`pinned`).
By default a view is the conversation alone: `{"place", "revision", "messages", "earlier", "pinned"}`, with no header, agents, offers, plan, notes, sessions, outputs, `turns` or `lists`.
With `--full` (JSON: `"full": true`) it is the whole view, described below, which can be large.
The command line prints every line as it comes, reconnects when Mork restarts, and runs until stopped: each word is one place.
The web Card Room and Mork Console direct a typed `/watch` to `mork ctl watch` in a terminal so board and chat updates stay live.
Changes nothing.

With `--full`, each agent row of a card's room and DMs carries its `turn`: read for the views alone and kept in memory, never in the state, so no gate, job or turn waits on them.
`turn`: the agent's latest turn, its own job's only (a child's never shows in its parent's row), as its stream told it: its steps, each with the text and thinking given before it (thinking only where the stream gave nonempty thinking or reasoning; a subagent's marked `sub`), and `after`, the text no step followed; never the reply.
`turn.retry` carries the latest error while Codex retries the turn.
A view keeps only its agents' latest steps: `cut` says some went, and a text's own `cut` that it was cut.
The card header's `about.seat_costs` gives each seat's current-run `agent`, `cost_cents`, `unknown` flag and four `tokens` sums, including seats already gone.
Each agent row also carries an optional `cache` (`running`, or `idle` with `cold_at_ms`), and a card's room view carries `summaries` (its card's and each carried card's) and `findings` (its review card's raised findings with their states, without proofs).
Reply schemas from 7 use `hand.message` for the hand's text and `hand.ask` to flag it as a question; schema 8 added `review`, and schema 9 makes it the linked review card foreman's difficulty rating, a number such as `3.5`, or `null` outside a full build submission.
Schema 10 makes `review` a full card's builder's and adds its `next_difficulty` and `handoff`, set on a `built` that finishes a deliverable another follows and on the `brief-ready` that recaps the outline, and `null` otherwise.
Schema 11 keeps a seat's schema the same for its whole session: it offers every outcome of its role, the engine refusing one its turn couldn't end with at launch (a closing turn's outcome is ignored), and adds `feedback` and, when `[mork] project` is configured, `mork_feedback`, a closing turn's answers read from the seat's usual reply and `null` on every other turn.
Schema 12 adds a review card's foreman's `fix_difficulty`, its rating of the builder's fix per builder topic (`backend=3.5`, never one bare number), set on a `review-fail` that returns its round to a full card's builder and `null` otherwise; missing, malformed or misplaced, it is refused for one correction.
Schema 13 removes `next_difficulty` from a builder's reply, since `deliverables` carries each deliverable's rating; `handoff` remains set on the outline recap's `brief-ready` and on a `built` that finishes a deliverable another follows, and `null` otherwise.
Schema 14 adds `accepted` to the reply of the foreman of a container card's review alone: the findings its `review-fail` accepts, each by its number or as `new/<name>`, and an empty list on every other reply.
A message carrying an open ask names its ID in `open_ask`.
Each open hand links back through `seq` and `message_place` and carries the message's headline.
A `screen` event's `hands` carry `cold_at_ms` while their waiting seat's prompt cache is idle, `projects` carries each project's look-back state, and `top.resources` carries the machine's sampled CPU and RAM.

Example: `mork ctl watch main ex-550`, `mork ctl watch main --tail 50`; with turn traces, `mork ctl watch ex-550 --full`

### hook

A project's orchestrator's stream: what reaches the operator or `orchestrator` about that project's cards, and the other orchestrators' messages to it, as it happens.
Each configured project has its own orchestrator, `orchestrator:<project>` (`orchestrator:example.com`), and only it sends its project's hook, with `mork ctl --as orchestrator:<project> hook`, on `mork.sock`: the hook's project is the sender's.
`--as orchestrator:<project>` makes any command count as that orchestrator's, never as the operator's; it is refused on an agent's socket and for a project not configured.
An orchestrator may send what the operator may, on any project's cards, except what a command's own reference keeps for him alone.
What it does shows as `orchestrator:<project>`; its messages answer only asks given to it (those the engine gives as they open, as `give` says, or the operator's `give`).

Answers `{"hook": {"project": <project>, "from": <seq>}}`, then one line per event of that project's stream, `{"event": {"orchestrator": {"seq": ..., "time": ..., "project": ..., "event": ...}}}`, in order: `seq` is one numbering shared by every project's stream, so a project's lines skip the others'.
A line goes on the stream of its card's own project, a review card's included, whichever section the window groups it in: a message in a card's room or a DM of it, and every ask of the card.
A message to `orchestrator:<project>` goes on that project's stream, and an orchestrator's to `orchestrators` on every configured project's stream but its own; anything with no project goes on Mork project's stream when `[mork] project` is set and on no stream when it is unset; a `review` line goes on the stream of the project it names, and `general` memory's on Mork project's when configured.
The events: `message` for every message to the operator, `orchestrator`, `orchestrator:<project>` or `orchestrators` in any place (`place`, `card`, `from`, `text`, and `request: true` only for a request a seat, the engine or another orchestrator addresses to an orchestrator), never the rooms' chatter; `ask-opened` and `ask-closed` for every ask as it opens and closes (`ask`, `place`, `card`, `from` its agent, `kind`, `text`, and `answers`, its buttons' words and commands); `given` for an ask given to the orchestrators; `opinion` for advice on an ask (`ask`, the ask's details as on `ask-opened`, and `text`, telling the orchestrator to give the operator its opinion in its own chat and answer nothing to the seat); `review` for a project's part of a section the operator sent to review (`section`, `memories` or `notes`; `target`, the project or `general`, absent on a line kept from before targets, which was the whole section; and `text`, asking it to review that part alone, clean it up and report to him what matters).
Every event is kept until its project's hook was written it: a hook first sends every event of its project after the last one written to that project's hook, then the new ones as they come, so none is lost between two hooks or across restarts (one may come twice after a crash: its `seq` tells).
A project's very first hook starts from then, but keeps its `given` lines for asks still open and given, `opinion` lines for asks still open and not given, and every `review` line: these still arrive, first.
While it is open the project's orchestrator is hooked, and main says so when it hooks and unhooks.
A second hook of the same project replaces the first, which gets `{"event": {"orchestrator": "replaced"}}` and is closed; another project's hook is never touched.
The command line prints every line, reconnects when Mork restarts, and stops when replaced.

**Waking**

A project with waking enabled has a line Mork writes for each of these:

- each ask given to the orchestrators (`ask given to you: ex-550/answer/2`), by the engine as it opens or by the operator's `give`;
- each `opinion` (its whole text, ending `Ask in <place>.`);
- each `review` of its stream, a section the operator sent to review (its whole text);
- each request a seat or the engine sends `orchestrator` (`request from ex-550/builder in ex-550`: who and where, never its text; an update or a response wakes nobody);
- each message another project's orchestrator sends it or `orchestrators` in main, whatever its kind (`request from orchestrator:ex in main` for a request, `message from orchestrator:ex in main` for an update, a response or one with no kind: who and where, never its text);
- each of its cards whose run ends (`ex-550 is done`, `ex-550 is closed`), a review card's excepted, whose end wakes nobody.
  The line is held until the card settles: its seats' closing turns ended and its clone, or the container of a full card's builder, removed, its handoff copied first.
  A removal held on a failed copy keeps it waiting until it is retried and done, dropped or done by hand.
  The line then names the notes of the card still listed under the card's project, as `notes` lists them, by kind and count (`ex-550 is done, left a feedback and a handoff`, `ex-550 is closed, left 2 code smells`, lessons and proposals counted too), and is the plain line when there are none.
  Mork's notes a seat of another project's card filed are Mork's orchestrator's to find with `notes`, and wake no line.
  A card live again before it settles is not said to have ended.

When `[mork] project` is configured, its orchestrator alone is also woken by each finished reload, with the whole announcement the new build says in main once it is said there (`Reloaded to a09d55a (from 5bbc110). It brought:` and its list); a failed reload, or a reload with `[mork] project` unset, wakes nobody.
What was asked or said is read on the stream or with `history`.
Each entry is queued as its event is recorded or as its card settles.
Before handing a batch to a waker run or a `wakes` caller, Mork drops queued `given` and `opinion` lines whose ask has closed.
An older queued opinion with only a place and no ask ID stays in the queue.
The hook still reports the events in order.
`wakes.json` keeps the queues and the cards still settling across restarts and reloads.

A project's section in `mork.toml` can set `orchestrator_session = "<Claude Code session name>"` or `orchestrator_waits = true`.
The two keys cannot appear together, even with `orchestrator_waits = false`.
A project with neither key has no wakes.
`hook` keeps its stream and cursor in either mode.

With `orchestrator_session`, a one-turn haiku run (`claude-haiku-5-5`, low effort, no session kept, no place in the window) sends up to 50 queued entries to the named session with SendMessage.
One run per project starts at a time.
Entries arriving during it wait for the next run, and a failed run is logged without retry.
Every run, its entries and its transcript included, is kept in `logs/wakes.log`.
A reload waits for no run: each in flight is cut, logged in `wakes.log`, and its lines go back at the front of their queue for the next build.
The haiku runs in a home of its own, `waker-home` in Mork home, in no seat's wall, with no user, project or local settings, no hook and no CLAUDE.md read, and a Claude login of its own, which the operator makes once with `HOME=<mork home>/waker-home claude` and `/login`; its wall uses the waker's own login.
With no such login (`waker-home/.claude/.credentials.json`) no run starts, the engine log says so once until it appears, and the queued lines are dropped, as a failed run's are.

With `orchestrator_waits = true`, an Antigravity Desktop orchestrator runs `wakes` as its daemon command to wait for the next batch.
This uses the command's connection alone, without a haiku run or a `waker-home` login.

Example: `mork ctl --as orchestrator:example.com hook`

### wakes

Waits for the sending orchestrator's project to have entries queued under `orchestrator_waits = true` (see Waking under `hook`).
Once available, it answers with `{"wakes": [<entries>]}` and ends the connection.
The command prints the entries verbatim to stdout, each followed by a newline, and exits 0.
A reload announcement keeps its embedded newlines.
There is no limit on the number of entries queued or carried in the answer.

The batch stays queued until the entire answer is written to the socket.
A failed write leaves it queued for the next waiter.
If the engine stops after the write and before recording it, the batch can be sent again.
If the daemon exits after the reply reaches its socket and before it prints the entries, that batch is lost.
The command reconnects after a restart or reload and keeps trying through downtime.

A second `wakes` for the same project replaces a waiter whose answer has yet to be sent to the writer.
The first prints the replacement error on stderr and exits 1.
If a batch is already being written, the second waits for that write to settle.
It receives the batch if the write fails.

Example: `mork ctl --as orchestrator:mork wakes`

### history

A page of a place's messages, latest by default.
An archived card's spec room and challenge place remain readable at `<card>/spec` and `<card>/challenge`.

Answers `{"history": {"place", "messages": [...], "earlier": n}}`: up to `count` of the place's messages just before the one numbered `before`, oldest first, as a view shows them, and how many came before them.
Each message carries its stored `intent` (`request`, `update` or `response`) when its agent gave one, and none otherwise; `watch` and the window's messages carry it the same way.
Omit `before` for the latest page and `count` for up to 100 messages.
`--limit` is accepted for `--count`; given both, the later one wins.
An explicit `before` of `0` reads none.
A seat reads only the places of its own card's project's cards; a seat of Mork's own project, an orchestrator or the operator any place.
A place outside that reach, `main` included, is refused, as is a seat of no card.
Messages alone by default; with `--turns` (JSON: `"turns": true`) the page also carries its `turns`, each retained turn between its messages, as the window asks for them.
Compact by default: each message leaves out what only draws the window (`kind`, `pending`, `cut` when false, `number` and `hand` when null, `findings` when empty) and its hand's copies of the message's `headline` and `text`; its text stays whole.
With `--full` (JSON: `"full": true`) each message is whole, as the window asks for it.
A page past its line keeps the messages nearest `before` (`earlier` counts the rest), so asking again from its oldest reaches them; messages posted since move no page.
A read: allowed during a reload.
Changes nothing.

Examples: `mork ctl history main`, `mork ctl history main 4120 50`, `mork ctl history ex-550 4120 50 --turns --full`

### history.search

Finds the posted messages of cards' rooms and DMs and the cards' records containing any query word as a case-insensitive substring: those matching the most words first, then a card's text and notes, then the newest, at most 20.
A message is searched by its headline, its text, any ask options and recommendation and each of its findings' file, line, summary and proof.
A card's records are its title and text, each of its dated notes, and its journal events but its messages'; turns' transcripts are not searched.
A card on a board is read as the engine last read its file, writes made after it ended included, its notes told apart as `card.show` tells them; one on no board as it was stored.

Each hit names its `card` and `source`: `message` with its `place` and `seq` (`history <place> <seq + 1> 1` reads it), `note` with its `number` as `card.show` gives it, `card`, or `journal` with its `kind`; its `time` (none on a note or a card's text), its `author` (a note's signature, the engine's journal, none on a card's text) and an `excerpt` around its first match.
`marked` says only what the records say: `standing decision` or `withdrawn decision` on a marked decision note, `delegated answer to <ask>` on an orchestrator's message the engine marked as answering an ask on the operator's delegation; anything else, ordinary chat and agreements nobody recorded included, is unmarked.

A seat searches its own card's project; an orchestrator or the operator every project.
It reads the state on a connection of its own, holding up no other command.
Answers `{"history.search": {"hits": [{"card", "source", "time", "author", "marked", "excerpt", …}]}}`.
Refused for a seat of no card.
A read: allowed during a reload.
Changes nothing.

Example: `mork ctl history.search "preview port"`

### history.journal

Reads a card's journal around one event, as recorded, without rebuilding its state or reading job folders.
Name at most one of `--seq <seq>`, `--at <epoch milliseconds>` or `--before <seq>`, and a positive `count`; with none, it reads the newest `count` rows, `later` 0.
Journal seqs are insertion positions, distinct from message seqs; rows are always returned in seq order, oldest first, even when their times repeat or go backwards.

With `--seq`, up to half the count (rounded down) precedes that journal position and the rest starts there.
With `--at`, the position is the first matching row whose time is at least that time; if none matches, it follows the newest row.
`--before` returns up to `count` rows strictly before the position: repeat it with the oldest returned seq to page backwards.
`--kinds ask,reply` limits the rows and the page counts to those exact kinds; without it, all kinds match.
`--kinds seat.choice` reads the engine's choices of the card's seats' pairs: each seat's ratings, the deciding topic as given and capped, every candidate's score and the pair chosen, as docs/journal.md describes.

Answers `{"history.journal": {"card", "rows": [{"seq", "time", "kind", "data", "message"?}], "earlier", "later"}}`.
Each row keeps its journal data intact.
A `message` row's `message` is the stored message named by `data.seq`; a `reply` row's is the stored hand message named by `data.hand`, including its hand and findings.
A missing retained message leaves the attachment absent.
Attachments use history's text limits and carry `cut` when shortened.
The page has history's byte bound, retaining the rows nearest the position; `earlier` and `later` count all matching rows omitted on either side, including those left out to fit.
An indivisible row too large for a page is refused.
This is a count-limited page, never an unbounded journal dump.

Rows recorded without a card are included when they name the card's seats, places or exact stored job ids.
A `limits` row belongs to the card that owns the job named in `data.read.job`.
Closing memory edits appear under the issuing seat's card as `memory.write`, `memory.delete` or `memory.skipped`.
A `memory.staged` row carries only the seat and operation.
These kinds locate the recorded facts; their data records changes, not a reconstructed snapshot:

- `message` and `reply`: posted words, hands and accepted reply outcomes; `reply.refused`: a rejected reply's reason, without its rejected hand.
- `ask`: an ask's id, kind and open flag; `give` and `opinion`: delegation and consultation.
  These rows do not retain every field of the ask.
- `child.spawned`, `closing.owed`, `closing.answered`, `closing.resumed` and `closing.ended`: child and seat lifecycle marks; an accepted closing reply is a `closing.answered` row carrying `agent`, `feedback` and `mork_feedback` (booleans, never a `reply` row; `mork_feedback` is false when `[mork] project` is unset), and `closing.resumed` marks a closing superseded by a reopen.
- `job.intent`, `job.running` and `job.settled`: jobs prepared, started and settled; `deliver`, `interrupt` and `stop`: recorded delivery and interruption marks.
  Turns owed are not recorded.
- `cost`: a turn's `agent`, `session`, `cli`, `model`, `effort` and `at`; its dollar `delta` and session `total` in millionths of a dollar, or `unknown: true` and zero `delta` when dollars are unknown.
  When usage was reported, `tokens` holds the turn's disjoint `input` (uncached), `cache_read`, `cache_write` and `output` shares; output includes reasoning.
  Claude includes subagents.
  Codex app-server includes every reported thread, children priced at the turn's own model; `codex exec` reports only its parent thread.
  Codex, agy and Vibe dollars estimate standard API list prices.
  Subscription quota is reported separately.
  Older lines retain their dollars and contribute no tokens; a running session first seen by this accounting contributes its whole token total on that next line.
- `action`, `action.started`, `action.done` and `action.dropped`: outward work requested, started, completed or dropped; `card.stage`: stage and pause changes, checks included.
- `entry.entered`, `entry.moved`, `entry.finished`, `entry.conflict`, `merge.queued`, `merge.slot`, `merge.tested`, `merge.reverify`, `merge.left` and `merge.held`: candidate and queue work.
  A `merge.reverify` row carries `base_moved: true` when the new base changed approved contents and sent Land back to Verify.
  Check and suite job lifecycle marks appear among the job rows.

A seat reads cards of its own card's project; when `[mork] project` is set, a seat of a card of that project reads any project's cards.
The operator and the orchestrators read any.
A `card.attached` row of another project's card that had the same id is left out for a seat limited to its project.
Refused for a seat of no card, a card outside its reach or an unknown card.
The read runs on its own read-only connection and one transaction, ended cards included, holding up no other command.
Allowed during a reload.
Changes nothing.

Example: the newest rows, `mork ctl history.journal ex-550 40`; around an event, `mork ctl history.journal ex-550 40 --seq 12000`; by a message's `time_ms`: `mork ctl history.journal ex-550 40 --at 1794351522350 --kinds message,reply,ask,job.settled`; an older page: `mork ctl history.journal ex-550 40 --before 11980`

### status

The live cards, one line each; job records only when requested, the live ones by default.

Answers `{"status": {"lines": ["ex-550  brief  yellow  asks 1  Its title"], "revision": n}}`; a run that carries cards names them at its line's end (`  carries ex-551 ex-552`).
On the operator socket, `status.web` also gives `{"port": <bound port>}` when the bridge can serve the dashboard, or `{"unavailable": "<reason>"}`.
With `--jobs` (JSON: `{"status":{"jobs":true}}`), also includes `jobs`: a list of `{"id", "kind", "settled", "settled_ms", "outcome"}` records for the jobs not yet settled.
`outcome` is `applied`, `failed`, `cut` or `stopped` for a settled job, or `null` when no settlement is recorded.
`--all` adds the settled jobs whose folders are still kept, which build wait and `doctor` read.
`--card <card>` keeps the jobs of that card alone: a turn of its agents, or a work job (clone, install, bundle, check, candidate, train, suite) made for it; other cards' and Mork's own builds are left out.
Both need `--jobs`.
A read: allowed during a reload.

Example: `mork ctl status`; with job records, `mork ctl status --jobs`; one card's, `mork ctl status --jobs --card ex-550`

### config

Reads the settings the operator can edit in Projects, System and Tunnels.
Project sections follow file order.
Each field carries its current value and default.
A withheld field has a null value.
Mork withholds values containing known secrets and masks refusals.
A Checks command containing a credential known only from that command is visible.
The reply sets `stale` when the file differs from the configuration the engine loaded or last saved.
Reload to edit it again.
Only the operator may run this command.

### web.key

The key of the local dashboard, which `mork web` puts in its link when Mork runs as another user.

Answers `{"web.key": {"key": "<64 hex digits>"}}`.
Only the operator may run this command.
Never print the answer in a conversation or a log.
Refused when the key is missing or invalid.
A read: allowed during a reload.

Example: `mork ctl web.key`

### config.change

Saves changed fields from one Settings section.
Pass the `change` object with the section and project from `config`, and a `fields` object keyed by setting.
Each field has the value read and the proposed value.
Switching a pass to Auto clears its thresholds.
Manual keeps them.
For example, to change the global test limit from three to four:

```sh
mork ctl config.change '{"section":"limits","project":null,"fields":{"max_test_runs":{"read":{"text":"3"},"value":{"text":"4"}}}}'
```

Only the operator may save.
A conflict, a withheld field, a stale file or an invalid configuration refuses the whole change.
After a conflict, read the current value before retrying.
A save preserves the resolved file’s permissions.
A setting restored to its default is removed when omission has that effect.
Clearing global Ports writes an explicit empty list.
Project sections expose a single multiline-capable `checks` text field when checks are plain or unset, and keep `checks.command` and `checks.folder` for legacy tables so saving never converts a legacy table into a plain command.
Project passes, checks, slots, colleague review, wall reach and system limits apply on their next use.
Changing a project's checks command, mode or legacy folder invalidates earlier passes, so checks run again before verification, when verification completes and at the front of the merge queue (published PRs are not rechecked).
Existing walls keep their reach.
A port taken out of a project's `host_ports` is refused at once to new connections from its running containers.
Job resources apply at the next reload.
A tunnel section is named `tunnel.<name>` and has a null project.
It exposes `name`, `alias`, `port`, `remote_port`, `url` and `auto_open` as text fields.
Settings compares each edited tunnel field with the value shown when that edit began.
Save also checks the other readable fields from the opened tunnel to detect a changed definition.

### tunnel

Opens or closes one configured SSH web forward.
Only the operator may send it.
Pass its configured `name` and the boolean `open`.
The answer acknowledges the request.
The operator’s screen watch reports the connection state and any SSH error.

```sh
mork ctl --json '{"tunnel":{"name":"staging","open":true}}'
```

### quality

Reads the Settings Quality figures for all projects, or one with `--project <name>`.
Any seat can run `mork ctl quality`.
The answer contains `quality.builders`, `findings`, `spend` and `tools` for the last 30 days, grouped by project, role, launch model and effort.
First-pass rate counts runs first verified in the window once per builder model and effort.
Median rounds and average dollars use landed runs.
Finding Precision counts each kept finding raised in the window once per reviewer lens.
Fixed and declined percentages use decided findings.
Stalemate uses findings with recorded coverage.
Tool failure rate counts stream-marked failures among measured calls on cards.
Missing measurements are excluded.
`leaderboard` ranks model and effort pairs by fitted outcome estimates using up to 90 days of evidence and the benchmark index as prior.
Builder estimates include the first judged candidate's suite.
Reviewer ranks use catch rate times precision, with both estimates available overall and by review topic lens.
Each estimate has approximate 80% bounds and time-weighted evidence excluding the prior.
The latest 20 historical `route` entries in Recent Router Picks give the past recommendation and first pair that reached the model; new picks record no `route` rows.
`projects` names the available scopes.

### usage

Every CLI's usage-limit windows, each agent's context use, and the rolling 7-day burn summary.

Answers `{"usage": {"by_pool": ["codex week: 73% used, 85% of the week gone: ends near 86%"], "pools": [{"id", "name", "stance", "until_ms", "reset_ms", "early_reset_ms", "feed_reset": {"at_ms", "note", "url"}, "can_reset", "unread", "auth", "vibe_auth", "vibe_budget": {"amount", "currency", "points_per_dollar"}, "vibe_issue"}], "limits": [{"cli", "account", "bucket", "window", "name", "percent", "resets_at", "reached", "seen_ms", "length_ms", "source", "age_ms", "unknown"}], "contexts": [{"agent", "used", "window", "model"}], "recent_burn": {"since_ms", "total_cents", "unknown", "roles": [{"role", "cents", "unknown"}], "ended_cards", "average_cents", "cache_by_model": [{"cli", "model", "cache_hit_percent"}], "cards_left": {"pool_id", "pool", "window", "cards"}}}}`.
`unknown` says why a window has no share.
A `by_pool` line's elapsed share and projected use run at the reading's time, from the provider's window start to the earliest of its reset, the manual prediction and the announced reset; Settings Usage and the sidebar move their elapsed tick along the same window with the clock.
`pools` lists every pool Usage shows, then the configured Claude pools in `mork.toml` order and each catalog pool for other CLIs that gave no reading, flagged `unread`.
A Claude pool's `auth` is its sign-in: `ready`, `missing` (no usable login in its folder), `expired` (a turn's sign-in was refused, until its credentials change) or `duplicate` (the account an earlier pool in `mork.toml` holds).
Vibe's `vibe_auth` is `ready`, `missing`, `expired`, `unavailable`, `not-pro`, `payg-blocked` or `identity-changed`; `vibe_budget` holds the verified `amount`, optional three-letter `currency` and derived monthly `points_per_dollar` (when `currency` is `USD` or `EUR` and the rate is usable) only while `vibe_auth` is `ready` with a fresh, unexpired reading, and `vibe_issue` gives the reason no monthly rate is usable (absent when usable).
A pool is closed when its current window is reached, its five-hour use exceeds 88%, its stance is `skip`, it lacks a usable weekly reading without a `burn` stance, it is a Claude pool whose `auth` is not `ready`, or it is `vibe` without a verified `ready` Pro and PAYG-off status, a fresh unexpired monthly reading and (for automatic selection) a usable derived monthly rate (which `burn` never waives).
A signed-in Claude pool with a price treats an unread week or a missing Fable row as pace 1 with no spare for auto passes.
A recorded Fable row supplies the Fable week's quota gate and pace.
An agy turn stopped by its quota leaves a reached `limit` row for its bucket, closing that pool for every seat until the reset it reported; overlapping stops keep the latest reset, and one that reported no reset is lifted at the next poll.
A pool takes the highest pace across its weekly windows and its own five-hour window, bounded between 0.2 and 4.
Each window's pace is its burn rate divided by the rate its quota left after reservations allows until its deadline, never below its floor.
The floor is 1 while twice normal weekly pace could spend that quota left by the deadline; past that it is twice the time left over the quota left, both in weeks, so stranded quota ramps the pace toward 0.2.
The burn rate is the window's use since the provider's window start at the reading, with two hours at normal weekly pace (2/168 of the week) added to both use and time.
Without a provider window running at the decision that holds the reading, the burn rate is normal weekly pace.
A five-hour window's pace has no floor, so it only raises a pool's pace above what its weeks give.
Its normal weekly pace is the share of its window a week spent evenly burns in five hours: 5/168 times its five-hour points per dollar over its weekly ones, and its two hours' seed runs at that pace.
A five-hour reading past its reset counts as a fresh window, nothing used and five hours left; a Codex or agy one older than ten minutes, or one without a share, adds no pace.
An unread week counts as 1, and no quota left counts as 4.
A fresh, unreached Codex or agy week at 0% without an upcoming provider reset keeps 50 spare points in the normal stance.
Its pace is 1 unless a Codex prediction, manual or announced, supplies the deadline.
Its quota factor, which weights its estimated quota use in the engine's choice (see `pick`), is that pace adjusted for stance: `burn` sets it to a fixed 0.2 ignoring pace, and `save` doubles pace.
Reserved points multiply each live seat's expected unspent whole-seat dollars by its pool's weekly points per dollar (or monthly points per dollar on `vibe`), and against the five-hour window by its five-hour points per dollar, using the pair's journal estimate from completed single-pair runs, else the role's average, else zero.
`stance` is present while a stance is in force on the pool, and `until_ms` gives the deadline captured when an Until reset stance was set.
`reset_ms` is the earliest of the pool’s upcoming weekly reset (or monthly reset on `vibe`), its manual prediction and its announced reset.
Any of them can supply the deadline alone.
While the manual prediction is active, `early_reset_ms` identifies it even when another deadline comes first.
While the announced reset from `codex_resets_url` is active, `feed_reset` gives its deadline in `at_ms`, the feed's `note` and its source `url` when the feed gave one.
`can_reset` is true for the Claude and Codex pools `pool.reset` accepts, false for agy's and Vibe's.
The weekly pace calculation gives each applicable week, Claude’s Fable week included, its own deadline: the earliest of that window's reported reset, the manual prediction and the announced reset.
A Claude `account` holds its `id`, the pool's name in `[pools]`, and plan (`team` or `max`, empty when unknown).
A Vibe `account` holds its verified account, organization and workspace identity key as `id` and `pro` as `plan`.
It is null for Codex and agy.
`contexts` lists every seat in the state that has a reported context size (Claude, agy, Vibe and Codex through its app-server), taking its live stream context first and falling back to its stored context and effective window after a reload.
The same `context_cap` rule applies to live and stored windows.
`recent_burn` reads the journal only when `usage` is asked: rolling 7-day role burn (seat name with `/dm` and trailing `-<n>` dropped, largest first), whole-run average over runs ended in the period (with folded internal review cards counted inside their parent), prompt cache hit rates by CLI and launch model, and `cards_left` for the tightest live pool window, a week, a month or a five-hour window, named in its `window` (`week`, `month` or `5h`, a week or month winning a tie over `5h`), counting the cards with cost on the pool in that window against its use (matching agy cost lines by model bucket, skipping windows with no Mork cards, and reporting `0` when a window is reached or full); optional fields are omitted when unknown.

`cache_by_model` lists each recorded CLI and launch model pair in that order.
Each percentage divides the pair’s total cache reads by its total prompt tokens (uncached input, cache reads and cache writes), rounded to the nearest whole percent.
A pair with no measured prompt tokens omits `cache_hit_percent`.
A measured zero is `0`.

Claude readings appear in `by_pool`, the full `limits` fields and the window's Usage section only for a configured Claude pool.
Readings for a pool removed from `[pools]` stay stored and show again if it returns.

`by_pool` gives each pool's pace, one line each, above the full fields in `/usage` and first in the answer (its keys print sorted): Claude's week, Fable and any 5-hour pool for each account, Codex's week, agy's five-hour and weekly `agy gemini` (Gemini Models) and `agy 3p` (Claude and GPT models) pools, and Vibe's monthly `vibe` pool.
While agy's token file exists, the engine reads both groups every 60 seconds with `agy usage --json` on the host, skipping a minute when its login lock is held.
The read starts no conversation and spends no quota.
Each Claude pool shows under its label, in `mork.toml` order.
Usage measures the rate from the start of the provider window to the reading, then projects use at that rate until the effective reset and rounds to a whole percent.
A five-hour window projects at its seeded burn rate, the one its pool's pace uses, so a burst early in the window moves it little.
A missing share or provider reset leaves the projection unknown, and a passed provider reset shows as `stale`.
While a manual prediction is active, `by_pool` shows countdowns to both the prediction and the effective weekly reset.
While an announced reset is active, `by_pool` adds a line like `codex: announced reset in 2h, next weekly reset in 2h — banked: Limits reset`.
A Claude pool whose `auth` is not `ready` keeps its figures with `(read 2d ago)`, until a new turn on it reads them again.
In Settings under Usage, Account Quotas shows each pool’s used share, projected use and reset countdown.
Weekly countdowns use the earlier upcoming provider reset or prediction, even when only one is known.
The Fable row shows its own countdown while a prediction is active.
A pool with no reading shows `no reading`.
Under each pool's windows a stance row offers Burn, Normal, Save and Skip through `stance`.
Until reset ends the selected stance at the effective reset deadline (weekly, or monthly on Vibe) and is disabled while that deadline is unknown.
The pool's header shows the stance in force and when it ends.
While an announced reset is active, the header shows `announced reset in` its countdown, its local time and note on hover, and a `source` link when the feed gave one.
A Claude pool's header says what its sign-in needs: `not signed in: mork login claude <name>`, `sign-in expired: mork login claude <name>` or `same account as another pool`, with the age of its reading.

Example: `mork ctl usage`

### pool.reset

Sets or clears a predicted early quota reset for a Claude or Codex pool.

`mork ctl pool.reset <pool> <timestamp|clear>` takes the same pool ID or unique display name as `stance`, including a pool with no reading.
Supply a future RFC 3339 timestamp with `Z` or a numeric offset.
The operator and orchestrators can use this command.

In Settings › Usage, Early reset opens a popup at the pool’s button.
Set saves the local date and time, and Clear removes the prediction.
Cancel, Escape or an outside click discards edits.
The button shows the countdown while the prediction is active.

The manual prediction survives restart and expires at its deadline.
`pool.reset` changes only the manual prediction, never the announced reset `codex_resets_url` sets.
Clearing or replacing it before expiry cancels the previous retry time.
At expiry a turn waiting on that pool can retry against the provider.
On the named Claude account, fresh turns and Idle seats with an owed turn can also run past a quota rejection seen before the deadline.
This cutoff survives restart.
A rejection seen at or after the deadline blocks affected turns again.
The provider reports the actual usage and regular reset dates.

The answer echoes the pool selector in `pool.reset.pool`, identifies the source as `manual` and gives the deadline in epoch milliseconds in `at_ms`, or null after Clear.

Example: `mork ctl pool.reset codex 2026-12-03T08:30:00+02:00`

### stance

Sets or clears the operator's stance on one quota pool: `mork ctl stance <pool> <burn|normal|save|skip> [--until-reset]`.
The operator and the orchestrators may send it; every seat is refused.
`pool` takes a pool ID from `usage.pools` or a name shown in Settings Usage (`claude max`, `codex`, `agy gemini`, `agy 3p`, `vibe`).
Quote it when it has a space.
An exact ID takes precedence over a displayed name.
Each Claude pool holds its own stance, and one whose sign-in is not ready can hold one for when it is.

Normal clears the stance.
Burn sets the pool's quota factor to a fixed 0.2 (ignoring its windows' pace), sets its spare to 100 before the five-hour or Vibe monthly headroom cap for auto passes, and opens a pool with no usable weekly reading (subject to reached-window, five-hour ceiling and signed-in checks; Burn never waives Vibe eligibility or a missing, stale or expired Vibe monthly reading).
Save doubles the pool's quota factor, so its estimated quota use weighs double, and counts the pool's spare as 0 for auto passes, while leaving the pool open.
Skip closes the pool: the engine chooses no pair on it, and a manual `pick` on it waits.
No stance lifts a reached window, a five-hour share above 88%, a Claude pool whose sign-in is not ready, or a Vibe pool without a verified `ready` Pro and PAYG-off status and a fresh unexpired monthly reading.
It applies from the engine's next choice or auto pass evaluation: running turns keep their launched pair.

`--until-reset` ends the stance at the effective reset (weekly reset, or monthly reset on `vibe`), stored when the stance is set: afterward the pool counts as normal again.
Without it the stance holds until changed.
Refused when the pool has no weekly reset (or monthly reset on `vibe`) ahead; `normal` ignores it, as it clears the stance and has no end to set.
Stances are kept across restarts, one per pool.

Answers `{"stance": {"pool", "stance", "until_ms"}}`, `stance` being `null` once cleared and `until_ms` the end time when one was set.
Refused when `pool` matches no listed ID or unique display name, when `stance` is none of the four words, or for a seat.
Each set or clear writes one `stance` journal row with its sender.
The `usage` answer and Settings Usage show every pool with its stance.

Example: `mork ctl stance codex save --until-reset`

### projects

The configured projects, in the order their tables appear in `mork.toml`.

Each entry in `projects.projects` has `name`, `base`, `prefix` (the board's card ID prefix), `local` and `forge`.
The `passes` rows give each read's mode, last completion and running card.
Scheduled rows include thresholds.
Auto Pulse and Dream rows give the live `score` parts and `total`, and the current `bar`.
The bar uses the pools that the project's look-back foreman can run on, in its container for a project that has them, and is `null` when none of those gives a spare-quota value.
An eligible pool with zero spare still gives a numeric bar.
An auto Deep sweep row gives the completed `pulses` since its latest reset and the `target` of six.
A local project has `local: true` and `forge: {"kind":"local"}`.
A Bitbucket project has `local: false` and its `forge` holds `kind`, `workspace` and `slug`.
A GitHub project also has `local: false` and exposes `kind`, `owner` and `repo`.
A read.

Example: `mork ctl projects`

### lookback

`mork ctl lookback <project> [--read pulse|deep-sweep|dream]` starts a report.
The default read is `pulse`.
Its foreman runs at the read's fixed difficulty from the shipped score table, reading its `builder.reasoning` rows, and the engine chooses its model and effort at the command (see `pick`); the command names no model, effort or CLI.
Only the operator may start a pass by command.
The command refuses an unknown read or project, a project with a `container` section that lists `copy` files, a project with a live look-back, or a read for which the engine finds no open candidate, saying why and naming the pools without a price.

Answers `{"lookback": {"card"}}`.
The engine starts the report on a new card, `lookback-<project>-<n>`, with a fixed commit and a file of inputs named in its description.
In a project with a `container` section its seats run in containers, each with a clone of its own at that commit, as "A report card's clones" under `### container` says.
The engine writes its inputs once, before the first turn of any of its seats, into the card's `work/` folder, and every seat reads them under `/run/mork/inputs/`.
Pulse covers commits since its last run, ended cards since that run started, and the instructions and open cards touched by the landed changes.
With no saved commit, Pulse looks for the last recorded base tip before the seven-day cutoff; the skill gives the fallback if that tip is unavailable.
With no ended-card cursor, Pulse reads the past seven days of ends.
Deep Sweep reads the whole code at the fixed commit for dead code, dead tests, risks and wording.
Its input file includes reachable landings to trace proposals to the card that introduced the lines.
Both reads receive the open board cards and group their findings into proposal notes.
Dream verifies and consolidates project memory at the fixed commit and folds handled lesson notes.
Its input file names a corrections file outside the clone — in the card's work folder on the host, or `/run/mork/inputs/corrections.json` in a container — listing the operator's corrections on each card landed since the previous Dream started, or in the past seven days: withdrawn decisions, findings he declined in triage and his words in the card's room.

Scheduled passes start when any threshold is met.
Landings count landed cards, edits count committed project memory writes and deletes, and notes count outstanding project lessons filed since the baseline.
Days count from the last baseline.
On first configuration, counts start at the first check and days start from the last completed read if there is one.
Completion records the run's starting counts and the end time.
Dream excludes its own edits from the next trigger.
Ending an engine-started run early with `done` or `close` resets the thresholds the same way and preserves the previous completed read's date and range.

Auto Pulse scores landings since its baseline as `100 * x / (x + 20)` and requires at least 20 landings.
Landings count the engine's recorded card and PR landings.
Auto Dream uses `100 * x / (x + half)` for each signal and adds the parts, with halves of 20 memory edits and 5 lesson notes.
Dream requires at least five points.
Six completed Pulses in any mode unlock one auto Deep sweep for the project.
If a Deep sweep has completed before, at least seven days must have passed since that completion.
A completed sweep in any mode or an engine-started sweep ended early resets the Pulse count.

To check auto-pass quota, the engine inspects every open, priced pool that holds a `builder.reasoning` row of the shipped score table, the rows a look-back foreman reads, that the foreman's wall keeps (for a project with a `container` section, any pool: its containers take every CLI), computing each pool's spare (weekly spare, or monthly spare on `vibe`: percent projected unused at reset times the elapsed fraction of that window; 50 when Codex or agy freshly reads zero use with no future reset; 0 on an expired Claude weekly window until a new reading arrives, on a signed-in Claude pool with no weekly reading, and for a Fable candidate on a signed-in pool with no Fable row; 100 under `burn` and 0 under `save`).
Each configured Claude pool is inspected on its own.
In both the normal and Burn stances, spare is capped by the five-hour headroom after live reservations (or, on `vibe`, by the monthly headroom after live reservations: `100` minus current monthly use and reserved monthly points, rounded down within 0 through 100).
Subtract the current five-hour use and reserved points from 88, express what remains as a percentage of 88, and round down within 0 through 100.
A missing or expired five-hour reading counts as zero use.
A reached current window, a five-hour share above 88%, `skip` stance, a Claude pool whose sign-in is not ready, a `vibe` pool without verified `ready` Pro and PAYG-off status, a usable derived monthly rate from a verified allowance and supported currency (`USD` or `EUR`) and a fresh unexpired monthly reading (which `burn` never waives), or an unusable weekly reading outside `burn` (including Codex and agy weekly readings older than ten minutes) closes that pool.
An unread week or a missing Fable row on a signed-in Claude pool leaves that window open.
A missing five-hour share permits a run unless the limit is reached.
Using the highest spare among the open pools for its project, Pulse and Dream must reach their activity minimum and exceed the quota bar of `100` minus that spare when it exceeds the minimum.
The first eligible auto Deep sweep in project order starts before Pulse or Dream.
Among eligible Pulse and Dream passes, the one furthest above its effective target starts, with ties in project then pass order.
Each project can have one live look-back, and only one auto pass can be live across all projects.
An eligible auto pass can start and take turns while other cards have turns running or owed.
Scheduled and auto passes seat their foreman at the read's fixed difficulty and journal `card.start` with `trigger` (and the bar's `pool` and `spare` on auto passes, never a model pair).
The engine chooses the foreman's pair and keeps its first turn owed when no candidate is open, asking nobody.
For an auto pass, the engine chooses pairs for its foreman and researchers only on the pool whose spare set the bar, even if its stance changes.
Owed turns wait while that pool is closed.
The pass foreman rates any researcher it spawns, as `spawn` says.
A scheduled or auto run records its cursor and ends at `report-ready` once its questions are answered or withdrawn.

For a manually started pass, `done <card>` records the last run for its read once the report is ready, advancing its cursor to its fixed commit.
An earlier `done` or `close` ends the card without recording a run.
Each Project Look back row shows the pass name and mode, with the mode linking to the project's settings.
Idle rows show the last run's age (or `none yet`) and, when known, the number of commits since its fixed commit.
Idle auto rows also show progress against the target and a waiting reason, using completed Pulses for Deep sweep.
In a container project that lists `copy` files the reason is always that copy files can't go to containers.
Without a target, an idle auto row shows only its score and waiting reason below the last-run line.
During a run its row shows `running` and links to the card, and the other passes' buttons are hidden for that project.
Otherwise each Look back button starts its pass at once, and a refusal shows above the list.

Example: `mork ctl lookback mork` or `mork ctl lookback mork --read deep-sweep`

### build

Builds Mork's own binary from a commit of its repository: in a wall or, when Mork's project has a `container` section, in a new Docker container.

`commit` is anything git resolves (a hash, a branch, a tag).
The build runs as a job: `cargo build --release --locked`, then the binary and its manifest go to `builds/<commit>/`.
For a commit with `web/package.json`, the same job then runs `npm ci --prefer-offline` and `npm run build` in `web/`, and its `web/dist` goes to `builds/<commit>/web/dist`; the build fails without it, or when it holds a symlink, an entry neither a file nor a folder, or no `index.html`.
A build already installed is kept as it is.
It never reloads.

With the section every build runs that way, a landing's, a new tip's, `build` and `mork build` with no engine alike, and none falls back to the host.
The container is made for that build alone from the section's image, on the Docker that `### container` asks for and under the same `agents.slice`, with a network of its own and general outbound access.
It gets the commit's files, the commit's ID and whether it has web pages, and no mount, port, login, socket or variable of the host's.
Each build is cold: it downloads its crates and packages, and compiles everything.
The image needs Rust's toolchain, a C compiler, `tar`, and Node with npm for the web pages, all for its own user; `git` and the CLIs are for seats.
Only the binary, its manifest and its web pages come back, at most 10,000 files of 512 MiB together, and the container, its network and the commit's archive are then removed.
What Docker couldn't remove, Mork tries again after the next build, at its next start and daily.
The new binary runs in the container alone before it is installed.
The host reads which glibc versions it needs without running it, and refuses a build when a library beside the host's loader lacks one that isn't weak: use an image whose glibc is no newer than the host's.
It doesn't check other libraries or what the binary asks of the processor.

The build that a container card's landing owes runs only in a container, through a restart too.
If the section is gone by then, the commit still lands, that build is refused, and main says so; the pin and `~/.local/bin/mork` stay, and no later look at the base builds that commit on the host.
Put the section back and retry.
A `build` by hand follows the settings of its moment, so a retry without the section builds on the host.

A build of a commit on the base branch past the pin is pinned, checked as `pin` checks it, so an older build never moves the pin back.
A failed build is said to the operator in main.
When an engine is running, `mork build` exits 0 only if its own build job settles as `applied`, and exits 1 if that job fails or its outcome cannot be confirmed.
Answers `{"build": {"job", "commit"}}`, the commit resolved.
Refused when `[mork] project` is unset or not a configured project, the commit isn't one of its repository, or the source can't be extracted; with a `container` section also when the checkout's Git config could have a command run on the host, as "Git in the operator's checkout" there says.

For the orchestrators: Mork updates itself the same way: its base branch's tip, read in the operator's checkout every 20 s and at each start, is built when it is past the pin (with nothing pinned, past the running build), and the build pinned; a build made before its commit reached the base is pinned at the read that finds it there.
The top line says the update is ready, and its `reload` button, a `reload`, or a restart runs it.
A failed build, or a refused pin, is said in main, the pin left where it was, and waits for a retry: the top line's `retry`, or `build` or `pin` again.
A commit once pinned is never pinned by itself again, so a pin moved back by hand stays.

Daily upkeep keeps the running build, the pinned build and the two newest other complete builds by manifest build time, plus any build needed by an ongoing reload or unsettled job.
It also removes unused pre-rename `factory` builds without counting them toward those two newest complete builds.
It also keeps the two newest daily backups and prunes settled job folders older than three days, except one holding a file still needed: an image for a live seat's unread message, a turn that can run again or an open ask, or the commits of an unfinished take.
The daily sweep removes unused homes and seat I/O for ended, non-retiring seats, work folders of ended cards with settled jobs, and orphaned clones of ended cards with no live or retiring seat or unsettled job.
It keeps the home and seat I/O of each kept review foreman or reviewer whose started session still has a warm prompt cache, even when the completed review card is unloaded after restart.
It keeps review proof folders for later rounds and clones still needed by normal cleanup.

Example: `mork ctl build 3f2a9c1`

### pin

Moves the pin: the build Mork runs at its next start, or reloads to.

Answers `{"pin": {"commit"}}`.
The move is logged in `pins.log` with who made it; nothing reloads.
Refused when `[mork] project` is unset, there is no build of the commit, it isn't on Mork repository's base branch (a pin is a commit the operator merged), the build can't read the state's version, an unsettled job has a format or reply schema the build doesn't read, or a sandbox's relay or a container's Mini-Mork speaks a protocol the build doesn't take (stopped seat containers of completed standalone PR reviews excepted; the target build discards incompatible ones when it starts).
With a living sandbox or container, omitted protocols ask the target binary first; an explicit list stays final, and an unknown or mismatched answer refuses.

For the orchestrators: every pin, manual or automatic, also points `~/.local/bin/mork` at the pinned build.
A completed reload does the same for its target, so terminal commands follow the selected version without another `install --path`.
`mork install` writes the desktop launcher to use that same shortcut.
It keeps an existing working shortcut and uses the invoking build to create or repair a missing or dangling shortcut.
`mork install --help` and `mork live-check --help` print help and do nothing else, and any argument either doesn't take is refused before it acts.
As with installation, an existing file that is not a link to a Mork build is not replaced: the pin or reload is refused before anything moves.
The existing pin and reload records finish an interrupted shortcut update at the next start.

Example: `mork ctl pin 3f2a9c1`

### reload

Switches the running mork to another build without stopping it: the given `target`, or the pin.

Before the hold, the target build reads and validates the live `mork.toml` using its startup parser.
If the file fails validation or the check cannot run, including on older builds that lack it, `reload` returns the error and the current build keeps running.
An incompatible unsettled reply schema can refuse reload before the target's config check runs.
When that check runs, a target build of state version 76 or later refuses a state from before version 76 that still holds a live card, an open ask, a held triage or an unsettled job, naming each: that work is finished or closed on the running build first, and nothing in the state is changed.
Likewise, a target build of state version 89 or later refuses a state from versions 76 through 88 while any container report card is still live or winding down (retiring seats, containers, unsettled jobs, owed work or pending cleanup actions), leaving unrelated cards, host reports and completed history with no pending cleanup unblocked.
A target build of state version 93 or later also refuses a state from versions 76 through 92 while a live full card's mock is open or approved, naming each card: it lands or is closed on the running build first, since a failed landing still returns it to seats that need that mock.
A plain start of such a build on that state stops with the same reason and leaves the state untouched, until the previous build is pinned again and started.
A plain start of a build that doesn't speak a live or active container's Mini-Mork protocol also stops before touching the state or moving the pin, naming the containers and any installed builds that speak that protocol, until one of those builds is pinned again and started.
From Mork home, run `./builds/<commit>/mork pin <commit>` with the full commit of the build that wrote the state.
Its own executable can read live records that the new build no longer recognises.

After a short hold, and up to 10 s more for outward work in flight, the engine executes the target build in its place.
The new build keeps the sockets and takes over running turns.
It moves the pin to itself and says "Reloaded to … (from …)" and what it brought in main, the same text a wake line for Mork project's orchestrator when `[mork] project` is set (Waking, above).
It announces changes to the Mork manual and the reply contract in every place with a running session.
It addresses a role manual's change to that role in rooms and DMs with a running session of that role.
The announcements wake nobody and stay in room and DM history.

Only resumed seats of the matching role read a role manual announcement in their turn news, including a full card's builder waiting for fixes.
This also applies to unread announcements from earlier builds.
Manual changes arrive as a diff with context, or a short notice pointing to `mork manual <name>` when the previous text cannot be recovered.
The reply contract arrives whole.
New sessions receive the shared manual sections for their role and their role's manual.

A process restart or reload doesn't end agent sessions.
Answers `{"reload": {"target", "id"}}`.
Refused when a reload is already under way, nothing is pinned and no target is given, `[mork] project` is unset (with or without a target), or for any of `pin`'s reasons.
Also refused while a sandbox exists whose section `mork.toml` no longer has as it was (see `sandbox`, above), or while `MORK_ACCESS` is active and the target build lacks it.
A failed reload is said in main, and the old build carries on.

Example: `mork ctl reload`

### say.image

Sends the next bytes of an image that the same connection's `say` will name, from an account other than the one Mork runs as (`MORK_ACCESS`).
`mork ctl say --images` sends these itself.

`image` is the path exactly as the `say` names it, and `data` its next bytes in padded base64, at most 512 KiB a piece from `mork ctl`.
The engine holds them until that connection's next `say` or its end, at most 20 MiB per image and 50 MiB together.
A `say` from such an account that names an image without its bytes is refused.
Answers `{"say.image": {"size"}}`, the bytes held of that image so far.
Refused from the engine's own user, whose `say` names the path alone, and from every agent.

Example: `mork ctl say.image /home/alex/cart.png iVBORw0KGgo=`

### say

Posts a message in a place for its recipient to read during its current or next turn.
To answer an `answer` ask, include `--ask <id>` with the ID you read, for both written answers and numbered choices.

The place is `main`, a card's room `<card>` (one of its agents with `--to <name>`), or a DM `<card>/<name>/dm`.
A refusal for an unknown place lists these forms.
Archived spec rooms and challenge places are read-only.

The agent is `to` when given, else a leading `@name` in the text, else the place's own: a card's room addresses its own seat at every stage, a full card's builder or a report or review card's foreman.
A DM addresses its own seat.
In a child's DM, use its short name (`reviewer-1`) or full name (`<card>/reviewer-1`) with `--to` or a leading `@`.
With neither, the DM addresses the child by default.
Main has no agent of its own: the operator's or an orchestrator's words there with no `to` nor `@name` are posted and wake nobody (`{"say": {"seq", "to": null}}`).
In main, an orchestrator's `to` (or leading `@name`) `orchestrator:<project>`, another configured project's, reaches that project's orchestrator, and `orchestrators` every configured project's orchestrator but its own.
The message is posted once in main with that `to`, wakes no seat, and goes on each recipient's stream, whose line wakes each recipient with waking enabled whatever the message's `kind`, a `request` as a request (Waking, under `hook`); it answers `{"say": {"seq", "to"}}`.
Its own `orchestrator:<project>`, a project not configured, a bare `orchestrator`, `orchestrators` with no other project configured, an `ask`, a `choice` and any `delivery` are refused, nothing posted, as these names are from the operator or from an orchestrator anywhere but main; a seat reaches only its own card's orchestrator.
Builders and foremen raise work questions and blockers in a flagged hand for the project orchestrator.
Children raise them to their parent.
An agent's plain words in main, and a `to` or `@name` of `operator`, `room`, `runner` or `mork`, are refused, saying so.
The message is a request: the agent is owed a turn, an error or stopped agent is retried, and a paused card's agents wait for its `resume`.
An agent held by a red `cut` ask isn't retried: the message waits, the ask stays open, and the agent reads it after its or its card's `resume`, once its cut turn has run again.
Your images must be in your seat's `io/` folder (`MORK_IO`), as a reply's `images` must be: each is copied as you send the message, which carries that copy whatever the folder holds later, and one that can't be copied refuses it.
An agent's `say` is refused above 20 MiB per image or 50 MiB total, counting each source path once.
From an account other than the one Mork runs as (`MORK_ACCESS`), `mork ctl` reads the images itself and sends their bytes ahead of the message, within the same limits.
The engine keeps copies in its home for the delivery.
An image that can't be read exits 2, one that can't be sent exits 1, and no message is posted either way.
Only the operator or the orchestrator responsible for the ask can use `--ask`.
The ID must still name an open `answer` ask of the addressed seat that the sender can answer.
If it was replaced, closed or otherwise unavailable, Mork refuses the whole message without posting it, waking the seat or closing another ask.
Without `--ask` a message leaves every `answer` ask open, whatever its `kind`.
An operator message still closes the seat's `blocked` and `error` asks and its card's `stuck` ask.
An orchestrator message closes only those given to it.
From the operator, in its own room, a recap waiting from the agent holding the specification is withdrawn.
From the card's own project's orchestrator, in the specification holder's own room while that card's open outline ask (`approve-brief`) is given to it and it is not answering the holder's unanswered mechanical request, its message withdraws the waiting recap, closes the outline ask and is marked as answering it on the operator's delegation.
Any other orchestrator message leaves a standing recap as it was.
A message answers no engine question: words in a room, a plain yes included, never approve.
No outline or visual plan approves itself: every waiting outline and visual plan needs `approve`.
The operator may approve each; the card's project's orchestrator may approve only a non-visual outline whose open `approve-brief` ask is given to it.
`kind` is the message's, `request`, `response` or `update`, as a reply's message carries it: an agent's `say` must give it, and is buzzed without it; the operator's needs none.
It is kept with the message, whose news line says its verb.
`--text-file <path>` reads the message from a file, or from stdin for `-`, with trailing newlines trimmed.
Use it in place of positional text or `--text` in `mork ctl say`.
An unreadable file, blank text or a serialized request over 1 MiB exits 2 before sending.
`delivery` `now` (the window's Send now) cuts the agent's running turn: what it ran and edited stands, its reply is dropped, and once that turn has settled its session continues with the message, the prompt first saying the turn was interrupted and to check what already happened; the card and its other agents run on.
An agent with no turn running, or paused, has it as an ordinary message.
Add `--choice <n>` to `--ask <id>` to select an option by number, starting at 1.
Mork keeps the choice with the message and refuses a choice without an ID or a number the named ask does not offer.
The window's numbered buttons send the ask ID.
Routed options appear as numbered lines without buttons.
The operator can still reply in the composer, which remembers the displayed answer ask when a draft starts and sends its ID only to that seat.
If the ask changes, a refused draft keeps its text.
Review the new question before editing the draft to answer it.
Without `delivery`, a message from the operator, an orchestrator or the agent's parent reaches the running turn between tool calls, including a parent's reply message to its child.
Claude stages the message for its next model call and walled Codex steers the turn with it.
The engine's report of a child's ended turn (finished its task, passed or failed its topic, blocked, asking or a red hand) likewise reaches that child's parent's running turn, whatever it says.
A reviewer that has a container of its own is the exception: its passed or failed topic waits for its foreman's next turn, which starts with its findings' folders.
Messages a child writes to its parent in a reply or with `say` stay queued for the parent's next turn.
The turn's stream says whether the model read it: read by a turn whose reply applied, it is settled; otherwise (the turn ended first, or failed, was cut, or its reply was refused) the agent is woken, its next turn's news giving the message again, marked as perhaps already in its session; one held by a `cut` ask is woken only after its `resume`.
Messages to an agent with no turn running, a paused or retiring agent, an unwalled Codex turn or an agy turn wait for the agent's next turn, as `queued` does.
Other messages outside the live delivery cases wait too.
Only the operator, an orchestrator, or the agent's parent seat sends one now: another seat's is buzzed.
A child can address its parent from its own DM.
Its message posts in its parent's room and reaches that parent.

In a card's room, a `to` (or leading `@name`) naming one of the card's children (`researcher-1`, `reviewer-1`) posts in that child's DM, `<card>/<name>/dm`, and wakes it.
Refused when its `text` is empty or only whitespace and it carries no image, or when no such agent is in the place.
On a review card, also refused to a reviewer from a foreman's turn whose round was superseded, and to any seat of the card from a turn being stopped with its superseded round.

Example: `mork ctl say ex-550/researcher-1/dm --kind request Where is the empty cart tested?`

### message.send-now

Interrupts the recipient of an unread message so its session continues with the pending messages already posted.

Give the original message’s `place` and `seq`.
The operator, an orchestrator, or the recipient’s parent seat may interrupt it.
The command checks the recipient’s latest read receipt and refuses if the message has been read or the turn can no longer be interrupted.
It returns `{"message.send-now": {"seq", "to"}}` and keeps the original message in the conversation.

Example: `mork ctl message.send-now ex-550 412`

### dm

Opens a DM between the operator and a card's own seat: a full card's builder, or a report or review card's foreman.

The DM is a place of its own, `<card>/<role>/dm`, with an agent and a session of its own; nothing is posted and no one woken.
An open DM appears under its seat in the card room.
A newly opened DM (opened by `dm` or by `say`) copies its seat's rating and its pending or current pair, or receives the seat's first pair and rating when opened earlier unless a manual pick already set the DM directly.
A builder's rollover to its next deliverable, like the outline's approve, gives its DM the builder's new rating and pair.
A full card's builder's DM reads the clone read-only at every stage.
Answers `{"dm": {"place"}}`, the same for a DM already open.
Refused for other roles (a card's children have theirs from `spawn`), an unknown card, or a role the card has no agent in.

Example: `mork ctl dm ex-550 builder`

### spawn

Spawns a researcher or reviewer for a card's builder or foreman: a child, named, walled, in a DM of its own.

Every spawn requires `--difficulty`, how hard its parent rates the child's task, and names no model, effort or CLI: the engine chooses them at the command from that rating (see `pick`).
A researcher or reviewer is rated per topic, giving a rating for every topic its task has: `--difficulty code=4.3,web=2.5`.
Researcher topics are `code` and `web`; reviewer topics `correctness`, `design`, `integrity` and `performance`.
A rating is a number from 1.0 to 5.9 with at most one decimal: its whole number one of five steps, its decimal how far the task leans toward the next.
Whoever spawns a child rates it; the instance's guideline, a skill in the operator's configured skills folder, says how.
A malformed difficulty is refused, naming the seat's valid form: a bare number on a topic seat, topics on a bare seat, a topic outside the seat's, a topic rated twice, or a number out of range.
The engine leaves out every pair the seat's wall doesn't keep: `agy` and `vibe` require a walled seat (`wall != "none"`), unwalled `researcher` and outside `reviewer` seats run `claude` or `codex`, and unwalled inside `reviewer` seats run `claude` alone (because its deny list exists only in Claude Code).
A seat in a container runs `claude`, `codex`, `agy` or `vibe` whatever its `wall` is.
A spawn with no open candidate is refused, saying why and naming the pools without a price.
A researcher on an auto look-back is an exception when its triggering pool has a priced, scored and otherwise eligible pair closed only by the five-hour window.
The engine creates the child and keeps its first task owed until a pair on that pool opens.
A reviewer requires `--topic`, what it reviews in the foreman's own words.
Quote a topic of several words so it passes whole (`--topic 'money, permissions or data integrity'`).
The card room labels the seat with that topic; its `--difficulty` still names the reviewer topics above.
A researcher that names a `--topic` is refused.
A refusal creates no child and wakes nobody.

The child is `<card>/<role>-<n>` (`ex-550/researcher-2`), numbered after the last of its role, its parent the seat that spawned it.
Its parent posts `task` to the child’s DM, `<card>/<role>-<n>/dm`, as a request that wakes it.
It has a session of its own, which its later tasks resume: its parent's message to it by name (`researcher-1`), or the operator's in its DM.
The engine reports its `built`, `reported` or `blocked` to its parent in its parent's room, reaching its running turn between tool calls or waking it for its next turn.
A turn its provider refuses for a content policy raises no error ask.
The engine reports it to its parent there as a request, naming the CLI, the refusal's first line if available, and the next pair or why one could not be chosen.
A message to the child requests a retry, which waits for an eligible CLI if the engine could not replace the refused pair.
No child submits the card: a full card's builder submits it with its last deliverable's `built`, after merging `origin/<base>` in that turn.
Between its parent's turns, a question, `blocked`, or a red hand outside a reviewer's verdict wakes it at once.
A plain completion or a reviewer's verdict with `ask` false, reaching its parent between turns with no wake owed, while another numbered child is at work (its turn running, or one owed it that may start now: unpaused, any usage limit reset) is held: the held reports wake their parent once, carrying their round, when its last numbered child at work stops, and stay held until a turn reads them in its news.
A retry or correction keeps them.
A report reaching a parent held by a `cut` ask leaves it held.
Resuming the parent restores a wake that a stop dropped or a held cut kept, after the replay if one is owed.
A submitted head lacking the newest base tip the engine has seen gets a join request, the tip imported first, before the checks run in its clone.
A researcher works in a folder of its own, the clone read-only at `$MORK_CLONE`; in a container (on a report, full or review card), it has a scratch clone of its own instead.
A review card's reviewer (`pr-ex-12/reviewer-1`) is one of its blind reviewers, one per topic, with its topic in the first task in its DM.
Its `review-pass`, `review-fail` or `blocked` reports to the foreman with its findings and decides nothing.
A verdict the foreman gives for its round drops a wake caused only by queued reports, which stay in the room's history.
A report delivered into the foreman's running turn still wakes it if left unread.
The reviewer stays between rounds to verify its findings' fixes (`resolve`) and review changes since its own last reviewed round, including the files from skipped rounds and the merged base; in later rounds Mork tells it its own earlier verdicts, reported findings, and kept findings' statuses, plus unattributed summaries of other prior-round kept findings (open and resolved, under the current plan).
It traces those changes for its topic into affected callers and dependents, including unlisted files.
It stays idle until its topic applies or it has open findings to verify, and closes with the review card.
Answers `{"spawn": {"agent", "place"}}`.
The card's builder or foreman may spawn children.
Refused for a card that isn't live, a role other than `researcher` or `reviewer`, a reviewer on a card that isn't a review card, an empty task, a reviewer without a topic, or a researcher with one.
Also refused: a reviewer from a review foreman's turn whose round was superseded, until the next round is asked, and any child from a turn being stopped with its superseded round.

For a researcher, `mork ctl spawn ex-550 researcher "Find where the cart's totals are computed" --difficulty code=2.5`.
For a reviewer, `mork ctl spawn pr-ex-12 reviewer 'Correctness: ...' --topic correctness --difficulty correctness=4.0`.

`--task-file <path>`, in `mork ctl`'s words alone, reads the task from that file, or from stdin for `-`, so no shell quoting touches it: its text goes as `task` verbatim, its trailing newlines trimmed.
The build Mork runs reads it once, after any handover to that build.
Refused with exit 2 and a usage line, sending nothing: a task in words or `--task` beside it, no path, an unreadable file, an empty text, or a request over Mork's 1 MiB line.

Example: `mork ctl spawn ex-550 researcher --task-file "<Mork home>/work/ex-550/task.md" --difficulty code=3.0`, or from stdin: `mork ctl spawn pr-ex-12 reviewer --task-file - --topic correctness --difficulty correctness=4.0 < task.md`

### ack

Closes an open ask without acting on it.
Only the operator or the orchestrator that owns an `answer` ask may acknowledge it.
Only the operator or an orchestrator may acknowledge an alarm.

Agents cannot use `ack` on either kind, even on their own cards.
Any sender may acknowledge a `new-pr` ask or an error ask of a card that has ended (done or closed).
An alarm holding an action requires a retry or drop.

Answers `{"ack": {"ask"}}`.
Refused for another kind of ask, an alarm holding an action, or one not open.

Example: `mork ctl ack ex-550/answer/1`

### start

Starts a run of a board card: `full` (the default) or `report`.

Use `--fixes <card>` for a regression in a landed full card of this project.
The link identifies its landed run and feeds Quality's run outcomes with one failure on the builder and passing reviewers the landing evidence identifies.

Its earlier run's agents go; the card is fetched, cloned, installed (a container report skips host clone, branch and automatic install, giving each seat a detached clone at the starting commit), and its board status set to started.
Otherwise its first run's clone is on a new branch, the base's tip beside it as `origin/<base>` and the local `<base>`, which every import of the base moves too (a review round's clone has only `origin/<branch>`, and no local base beside a branch named like the base); a later run goes on with the card's branch at its head, its published head and PR kept, or from the base once an earlier run landed.
A full card's start seats its builder in the card room (`<card>/builder`).
Its first session checks the agreed specification on the card against the code, resolves any challenges with the project's orchestrator and records settled decisions.
That first session cuts and rates every deliverable with `deliverables` (`Title | Intent | Difficulty`) and recaps the outline with `brief-ready`, planning no deliverable, its checkout read-only.
That recap carries `handoff`, what the first deliverable's fresh session must know, with `review` null (missing or misplaced is refused for one correction).
The outline's approve releases the first session's researchers and starts a fresh session of the builder at the first deliverable's rating from `deliverables`, its pair chosen again, with "Plan the next deliverable", carrying that handoff; the card stays at brief, its checkout read-only.
That session writes the first deliverable's standalone plan in its `brief-ready` recap: on a non-visual card the engine records that plan under the outline's approval, releases its researchers and gives it the build in the same session, its checkout writable, with no further approve; on a visual card the operator approves the plan first.
A `built` that finishes a deliverable another follows carries `handoff` alone (what its work leaves the next: files changed, helpers, invariants and gotchas); it leaves `review` null and merges no base.
The builder's turns wait while its checkout is captured.
Once it is captured clean, the deliverable keeps that head and its handoff, the card returns to brief, and the builder starts a fresh session at that next deliverable's rating from `deliverables` with "Plan the next deliverable", carrying the deliverable's commit range and handoff.
The engine chooses the builder's pair again at that rating, unless the seat keeps a manual pick (the operator's or its owning project's orchestrator's).
The last deliverable's `built`, as each later fix's or join's, merges `origin/<base>` in that turn and submits the finished head, rating its linked review card foreman's difficulty in `review`, one bare number such as `3.5` (missing is refused for one correction); the engine chooses that foreman's pair, and with no open candidate it waits, asking nobody.
A report starts at its foreman's report request.
With `--visual`, a full card starts in visual mode, as `visual` sets it; a later full run keeps the mode its last run had, and a report run has none.
In a project with a `sandbox` section (above), a full card's builder runs in a Docker Sandbox made during the start.
Such a start is refused with `--visual`, while any sandbox still exists, or with no port of `port_range` free for it.
In a project with a `container` section (above), the card's seats each get a Docker container and private clone (a report card's detached at the starting commit, skipping host clone and automatic install, and refused when `copy` files are listed; a full card is refused where that section says so).
Answers `{"start": {"card"}}`.
Refused when no configured board holds it, `--visual` names a mode other than full, it is live, it is done on its board, its closed run's last head is still being kept (its final bundle, that head's import or its clone's removal is under way: start it again once the clone is removed), the mode is `light` or `review`, or, for full mode, the operator's review of its branch (`review.branch`) is under way: `done` it first.
With `--visual`, the operator's or an orchestrator's alone: any other seat's is buzzed.

Cards named after the first are carried by its run (JSON `carries`): `start ex-550 ex-551 ex-552 --difficulty 3.5` runs all three in ex-550's one plan, room, clone, branch, review and merge, and decisions stay on ex-550.
When the word after the card is a mode word, it fills the mode (`start ex-550 report --difficulty 3.5`); otherwise each word after the card is one carried card as typed, never split at commas nor read as a JSON list.
`--carries` takes a list (`ex-551,ex-552`, or a JSON array); an empty word, or a `--carries` naming no card or a blank one, is refused.
Only a full run carries.
Each carried card's board status is set to started with the run's own, the first turn waiting for every one of those writes, after a restart too, and to merged when the run lands, a merged PR included; those writes are held, retried and asked about in the run's room.
A carried card is its run's, so it can't start alone or be carried by another run: while the run is live; while it is closed with a head or publication that hasn't landed (its last bundle still saving included), until a read of the boards finds the run's card closed on its board, a release that a later read missing its file, or a restart, keeps; and while its merged write from the run's landing is still to be done.
A later run going on with work that hasn't landed must name the same carried cards; the Board's Start form fills them in.
Refused, with nothing made, when a carried card is on no configured board or another project, is done or merged on its board, is live, is named twice, is held by another run, or its own earlier run left work that hasn't landed; when a report start names one; when a later run names another set than its unlanded work carried; while the take keeping that closed run's last head is held, which `action.retry` resumes, the run going on from that head once it is kept; and, for the run's own card, while another run holds it.

`--difficulty` is required: how hard the card is for its seat, from 1.0 to 5.9, given by whoever starts it.
A report card's foreman takes one bare rating, `--difficulty 3.5`.
A full card's builder takes a rating per topic, naming each topic the work has among `ui`, `backend`, `data`, `text` and `reasoning` (`--difficulty reasoning=3.5,ui=4.0`), or one bare rating, which counts as its `reasoning` rating.
The engine chooses the seat's model and effort from it at the command (see `pick`); the command names none.
A start with no open candidate is refused, saying why and naming the pools without a price.
On the Board, cards start from the Start form (the card room's one-click start button is gone): its five Difficulty buttons, 1 to 5, send 1.5 to 5.5, and Start needs one.
The operator's unnamed words in the card room reach it at every stage.

### approve

Approves the offered outline (the single end-of-Spec Build gate on a non-visual card) or, on a visual card, a deliverable's offered plan.
In the first session and again after `brief`, the offer is the outline's: its Build gate lists only the ordered deliverables (title and intent) with a Build button.
Its approve adds the outline recap to the card's outline, releases the first session's researchers, and starts a fresh session of the builder, rated from the first deliverable's rating in `deliverables`, asked to plan the first deliverable, with the recap's `handoff`.
The card stays at brief, its checkout read-only.
On a non-visual card, each deliverable's fresh session writes its standalone plan in its `brief-ready` recap: the engine records that plan as approved under the outline's approval, releases its researchers, moves the card to build and asks the same session to build, with no further `approve` (including after rollovers and `brief`).
On a visual card, each deliverable's plan waits for the operator's `approve`, which records the plan, releases its researchers and moves the card from brief to build in the same session, its checkout writable.
Approval settles in-scope defaults that follow established practice and are stated in the recap, its sketch or the plan.
The room shows the recap's message without its sketch, and a deliverable plan's approval as one line naming who approved it; the sketch and the plan stay recorded on the card.
A proposed departure from the card or a standing decision requires a separate ask before the recap.
An approval button carries its displayed ask ID in `--ask`; a superseded offer is refused.
A typed `approve <card>` approves the current offer.
The builder publishes its tasks and builds the deliverable.
A changed cut withdraws an outstanding recap.

No outline or visual plan approves itself: once offered, its `approve-brief` ask opens (the outline's lists its ordered deliverables under "Approve the outline" with a Build button) and, on a non-visual card, the engine gives the outline's ask to the card's project's orchestrator as it opens, without a desktop notice.
A visual card's outline or deliverable plan is excepted: it waits for the operator's own approve, its `approve-brief` ask showing the outline's deliverable list or the deliverable plan's name and sketch, never given, and an `approve` of it from anyone else is refused.
Only the operator, or the card's own project's orchestrator while a non-visual outline's open `approve-brief` ask is given to it, may send `approve`.
The operator may still approve any given outline himself.
Approvals stay recorded under their sender.
The card's DMs receive the whole approved deliverable plan from its `brief-ready` recap.
Only the builder's fresh session receives the approved outline.
Words in the room never approve, a plain yes included.
After `brief`, the replacement outline's approve starts the fresh session that plans its first deliverable, and when that plan moves to build (immediately on `brief-ready` on a non-visual card, or on the operator's approve on a visual card) the engine asks the builder to continue the build from the new plan, naming the decisions recorded since; only a `built` from a turn that read that request submits.
Refused to a sender outside these rules (buzz), when no outline or plan is offered for approval at brief, or for an outline lacking a deliverable rating or `handoff`.

Example: `mork ctl approve ex-120`

### brief

Sends a full card with an approved outline back to brief in the same run, the optional words carried to its builder: the card is in Spec again, its outline and plans are agreed again, then the build continues from the new plan.

The card's whole submission is withdrawn, at build too: a `built` waiting on its bundle or take, its checks, its review round, its verification, its place in the merge queue and a PR's wait all count for nothing, and a fix request held for its import is dropped.
The review round is superseded, its report never sent, and no fix request is queued; the findings a failed round raised in a report not yet sent, waiting for its proofs' copy or held for the verification's suite, are withdrawn with it, and earlier rounds' findings, already sent, stay open.
A bundle, take or checks run of the withdrawn submission still under way ends counting for nothing: it takes no head, passes or fails nothing, raises no ask and isn't run again, and checks running are stopped.
A push or PR opening of its PR still under way is recorded if it succeeds, the branch's pushed commit or the PR's number kept; if it fails, or a restart finds it never ran, it is dropped with no fix request, ask or retry.
One a restart can't tell the outcome of is held for the operator, who marks it done or drops it: `action.retry` refuses it.
The clone and its commits stay as they are.
The card's attachments can change again until the new outline's approval.
While the replacement is being drafted, the previous outline and standalone plans are available as withdrawn in the builder’s context and under `previous_plan` in `card.show <card> --full`.
The card returns to brief to replace its outline; one in the merge queue leaves it, saying so in its room.
A running builder turn finishes.
Old-plan retries and corrections for the builder are dropped, including any owed when a running turn ends.
Pending requests and unread news stay available.
`built` is refused until the new plan is approved.
The builder's open asks stay open, answered or withdrawn as at any time.
The builder's session is replaced: it agrees the replacement outline in a fresh session, started at its next turn, once any running turn ends.
That session records the replacement outline and each deliverable's rating with `deliverables` and recaps it with `handoff`, its checkout read-only.
Only a recap from a turn that read that request counts.
Its approval starts the fresh session that plans the first deliverable, as `approve` says.
When that plan moves to build (immediately on `brief-ready` on a non-visual card, or on the operator's approve on a visual card), the engine asks the builder to continue the build from the new plan and the decisions recorded since, and only a `built` from a turn that read that request submits.
The card's review card reads the whole change again against the new plan, and each returning reviewer receives the replacement specification when it next works on the review.
The rounds before approve nothing more and count for no all-declined pass, and their findings and dispositions stay.
The strip shows `brief` again.
Answers `{"brief": {"card"}}`.
Refused for a card not in the state, not full, ended, without an approved outline (in Spec, or already back at brief), and once its final landing has started: a base move started, held or tried, or its PR's merge asked; accepted again once a failed landing leaves the queue.
A local base move still waiting for the card's running turns to end hasn't started: `brief` drops it.
The operator's, the card's own builder's or the card's project's orchestrator's (buzz); a waiting `triage` ask is withdrawn with the submission.

Example: `mork ctl brief ex-120 'The fix belongs in the parser, not the view.'`, or unquoted: every word after the card is the words.

### merge

Says where a card stands in verification or in its project's merge queue.
For a card still at `ready` whose head passed checks, it starts verification.
A landed card answers `landed`.
An unknown card is refused.

Only the operator may, on both kinds of project.
A full card starts verification automatically when its head's checks pass or when none are configured.
The review round runs alongside the whole suite when one is configured, then the card enters its project's merge queue at the back.
Only the front lands, as the `joins-and-the-train` skill says.
On a repository with PRs its project’s forge merge setting applies, as the `pull-requests` skill says.
Answers `{"merge": {"card", "landing", "ahead"}}`: its step (`none`; `queued`, `fetch`, `prepare` and `test` while it is being verified, `review` while its suite ended and its round runs; `passed`, verified and in the queue; `merge` landing; `published`, `approval` and `hand-merged` for its PR) and the cards of the merge queue before it, all of them while it is still being verified.
Refused when it has no head that passed its checks, isn't ready, or (buzz) from anyone but the operator.

Example: `mork ctl merge ex-120`

### stop

Stops a card, or one agent: exactly one of `card` and `agent`.

A card: it and its agents pause, every job of it is stopped, its pending actions are cancelled.
The head its builder's stopped turn leaves is still saved at once, but no checks, review or landing start before `resume`.
An agent (its key: `ex-120/builder`, `ex-120/builder/dm`; a card's child is `ex-120/researcher-2`, its place `ex-120/researcher-2/dm` not its key): its running turn is stopped and it pauses; one held by a `cut` ask stays cut until its `resume`.
A message it hasn't read still wakes it after `resume`.
A card is stopped only by the operator or an orchestrator, any orchestrator on any card; an agent only by the operator or the seat that spawned it.
Every other sender is buzzed: no seat stops a card, its own included, and an orchestrator never stops one agent.
Answers `{"stop": {"card"}}` or `{"stop": {"agent"}}`.
Refused when neither or both are given, for an unknown card or one that isn't live, or for an unknown agent.
A card is named with `--card`, an agent with `--agent` and its full key: a bare word fills the card, and a bare `researcher-2` is no agent.

Example: `mork ctl stop --card ex-120`; a builder stops its child with `mork ctl stop --agent ex-120/researcher-2`

### resume

Resumes a stopped card, or one agent: exactly one of `card` and `agent`.

A stopped or cut turn runs again with a note saying it was cut off before it finished (check whether its outward steps already happened), except a turn that served only a superseded review round, which is not run again; a failed one's agent is owed a fresh turn instead, as a message would give it: its prompt made from the card as it stands, with the failed turn's news and all since, each read once; a session's first turn run again in that session, as one after a usage limit, and each retry of that one, is asked only to go on with the prompt that began the session when that saved session holds it word for word since any compaction, with a foreman's or builder's standing sections, each unless that prompt sent it as it now stands and no later prompt may have sent it otherwise (all of them through `codex exec`), the reply's reminder and its images' paths, and is sent that whole prompt again otherwise, the reply contract's replacement added when it changed since, its images taken from the latest try holding them; a later turn run again is always sent whole; once any try of a request was cut, each later one keeps that note; cancelled actions run; the card's `error`, `cut`, `checks`, `stuck` and `blocked` asks close, each live seat whose open `blocked` ask closes is woken for a turn when none is already running or owed, and its failed job runs again: a held run of its verification or its merge queue is retried only this way.
An agent with news it hasn't read is woken for it, once any turn run again has ended.
A card at Checks runs its checks once, on its newest head, when none is running, owed or waiting: untrusted ones, and those its stop ended or kept from starting, after its failed job when that saves a head or installs what they need.
Only `resume` lifts a red `cut` ask's hold: a message never does, and the news that waited is read once, after the turn run again or in the fresh turn that takes its place.
Resuming one agent closes that agent's `cut` asks and its `error` asks that say its container can't be used, and no other agent's.
A card stopped while merging steps out while it is stopped, and is verified again.
A cut verification or merge-queue run resumes on the same candidate commit in a fresh clone.
A card is resumed only by the operator or an orchestrator, any orchestrator on any card; an agent only by the operator or the seat that spawned it.
Every other sender is buzzed: no seat resumes a card, its own included, and an orchestrator never resumes one agent.
Answers `{"resume": {"card"}}` or `{"resume": {"agent"}}`.
Refused when neither or both are given, for an unknown card or one that isn't live, or for an unknown agent.

Example: `mork ctl resume --card ex-120`

### fresh

Replaces an agent's session with a new one: its next turn starts afresh.

`agent` is a key (`ex-120/builder`, `ex-120/builder/dm`; a card's child is `ex-120/researcher-2`, its place `ex-120/researcher-2/dm` not its key), whoever sends it.
In the window, `/fresh builder` in a room names its card's builder, and `/fresh foreman` a report or review card's foreman.
The session ends: nothing resumes it again.
The agent's next turn starts a new session with the start's whole material, the news since its last turn, and one line naming the session it replaces and where its turns are (its place's conversation).
A turn running when it is sent finishes in the old session; the session is replaced as it ends.
It wakes nobody, and works on any seat, mid-card included: whoever sends it carries the new session's reading.
A retry or a correction owed for the old session becomes a fresh turn with its news given back.
The `fresh` command keeps the seat's selection.
A change of CLI or of Claude pool at a turn's launch also starts one fresh, its opening line naming the new CLI; a model change on the same CLI and pool keeps the session.
A turn whose CLI can't find its session raises an error ask saying so, offering `fresh` beside `resume`.
Answers `{"fresh": {"agent", "replaces", "pending"}}`, `pending` true while the old session's turn runs.
Refused for an unknown agent, or one with no session yet.

Example: `mork ctl fresh ex-120/builder`

### pick

Picks an agent's model and effort for its next turn, overriding the engine's choice.

The operator may send it on any seat (`mork ctl pick` or his window's picker), and a project's orchestrator may send it on its own project's seats (`mork ctl --as orchestrator:<project> pick`) without `--account`.
Every agent, legacy PA and engine sender is refused, and every orchestrator (Mork's own included) is refused cross-project, `main`, unowned and unknown targets.
`agent` is named as `fresh` names it.
The picker offers the catalog's models that a pick for the seat accepts, including each Claude model allowed by at least one configured pool: in a container those of every CLI, for a builder in a Docker Sandbox Claude's alone, and on the host those that the seat's wall allows.
The catalog lists Claude Sonnet 5.6, Opus 5.6, Sonnet 5.5, Opus 5.5, Haiku 5.5 and Fable 5.2, Codex GPT-6.2 Sol, GPT-6.1 Terra, GPT-6.3 Astra, GPT-6.2 Astra and GPT-6 Luna, agy Gemini 4 Neon, Carbon, Hydrogen and Gemini Helium plus Claude Opus 5.5 and Sonnet 5.5 (only Claude Code offers Opus 5.6 and Sonnet 5.6; agy keeps 5.5), and Vibe Mistral 5 Flash (`mistral-5-flash`, Max effort only).
Its efforts are `low`, `medium`, `high`, `xhigh` and `max`.
On agy, Gemini 4 Neon, Hydrogen and Gemini Helium offer `low`, `medium`, `high` and `xhigh`.
Gemini 4 Carbon, Claude Opus 5.5 and Claude Sonnet 5.5 offer `low`, `medium` and `high` on agy.
On Vibe, Mistral 5 Flash offers `max` alone.
A pair on a closed pool is accepted, and its turn waits for that pool.
The wall constraint still applies: `agy` and `vibe` require a walled seat, unwalled `foreman` and inside review seats run `claude` alone, and unwalled `builder`, `researcher` and outside review seats run `claude` or `codex`.
A seat in a container runs `claude`, `codex`, `agy` or `vibe` whatever its `wall` is.
Either model or effort may be named, or both (once the seat has a pair); what is omitted keeps its current or pending value.
`account` is operator-only (orchestrators are refused it); it names a Claude pool, by its name in `[pools]` or its label, and may be named alone to move the seat's Claude pair to that pool, and is refused with another CLI's model.
Without it, a Claude pick keeps the seat's configured Claude pool if it allows the selected model.
If that pool excludes the model, the operator must choose an eligible account explicitly (an orchestrator is refused without switching account).
A seat without a configured Claude pool defaults to the sole eligible account; when several allow the model, the operator must choose one (an orchestrator is refused without switching account).
An excluded pair is refused.
A config edit that excludes an existing manual pick holds the seat until a valid pick or configuration change.
A pick on a temporary credit closure waits for the pair to reopen or for a different pick.

**The engine's choice.**
Every other pair is the engine's: whoever starts or spawns a seat rates its difficulty (`start`, `spawn`, `deliverables`, the `built` reply's `review`, the `review-fail` reply's `fix_difficulty`, `review`, `review.merge`, `review.branch`, `rereview`), and look-back passes and automatic PR reviews run at their kind's fixed difficulty.
A full card's builder is rated per topic over `ui`, `backend`, `data`, `text` and `reasoning`, as `start` says: `start` rates its first session, and `deliverables` rates every deliverable per builder topic; a report or look-back foreman reads the table's `builder.reasoning` rows.
Each fix or join request on its last deliverable rates it again: at its last failed round's `fix_difficulty` until its next submission or a triage that declines every finding, else at the highest rating per topic its deliverables had.
A seat rated per topic is decided by its highest topic, each topic first held to its cap when the score table has one, ties going to the earlier topic in the seat's list.
The candidates are the shipped score table's rows for that seat and topic whose model the model catalog offers on its CLI, whose CLI takes the effort, whose CLI the seat's wall keeps, whose pool is open (as `usage` says) and whose pool has a `monthly` price in `[pools.<name>]`.
A Claude row is a candidate on each configured Claude pool where that model is allowed and has no current credit closure.
Of two tied pools the earlier in `mork.toml` runs.
An exclusion or credit rejection on an engine-chosen pair makes the engine choose again at the same rating.
Each scores its Elo less its penalty and less demand times price times quota factor, and the highest runs, a tie going to the earlier row of the table.
Demand is the Elo a weekly quota point must buy.
The engine interpolates the table's value toward the next step by the rating's decimal, stays flat from step 5 and multiplies by 3/13 for every pool.
Price is the estimated weekly quota points per task: the row's API dollars per task times the pool's weekly points per API dollar (or, on `vibe`, its monthly rate derived from the verified allowance and currency scaled once by `13/3` for weekly-basis ranking).
Claude Fable uses its own weekly rate.
The quota factor is the pool's (as `usage` says), set to a fixed 0.2 by `burn` (ignoring its windows' pace) and doubled by `save`.
The penalty is a reviewer's alone, by its model's maker (`claude-*`, `gpt-*`, `gemini-*` or `mistral-*`): 35 Elo when the reviewed card, our live card, has a builder that ran on a model of that maker, for any of its deliverables, and 15 Elo for each other live reviewer of that maker on the review card; every other seat's is 0.
A CLI whose provider refused one of a child's turns for a content policy is left out of that seat's engine choices from then on.
The engine tries to choose again at the same rating.
If no eligible CLI is open, a requested retry waits and the engine chooses once one opens.
A manual pick stays (the policy-refusal report names its picker).
Each choice journals `seat.choice` on the seat's card (see `history.journal` and docs/journal.md).
A seat with no open candidate is refused at the command, except for an auto look-back researcher waiting on its five-hour window as described under `spawn`.
An engine-started seat waits, asking nobody, and the engine chooses once a candidate opens.
Only the engine's choice is ever made again: when a turn reaches a usage limit, or a reached window closes its pool, the engine chooses again at the same rating, leaving out the pool that turn hit; with no other open candidate it waits for the reset.
A choice made before a session launched also moves when its pool's five-hour use exceeds 88% or its pool closes.
For an auto look-back, the triggering pool supplies all engine choices.
An engine-chosen seat on that run waits whenever the pool closes, including after its session has launched.
Other launched Claude seats stay on their pool across turns until that pool's window is reached, its sign-in fails or it leaves `[pools]`; launched engine-chosen Vibe seats also move if its derived monthly rate becomes unusable or Vibe eligibility breaks.
A turn whose Claude sign-in is refused marks its pool `expired` (see `usage`), posts one line in main naming `mork login claude <name>`, and the engine tries to choose another eligible pair for an engine-chosen seat.
A manual pick waits for that pool's credentials to change, and an engine-chosen seat waits until an eligible pair opens.
For a pinned auto-lookback seat, that pair must be on the triggering pool.
A manual pick, or a pair launched before the engine chose, is never moved: its turn waits on its pool's reset.
A reused seat keeping a manual pick takes a new rating without being refused.

A pick sets that agent's selection while its wall, tools, credentials and authority remain its seat's.
A running turn finishes with its launched selection.
A pick waits as pending across restarts and applies on its next turn.
`[seats.<name>]` configures only `tools`, `web`, `credentials`, `env`, `advisor` (used on Claude sessions alone) and `wall`.
It carries no CLI, model, effort or routing defaults; a retired `[seats.planner]` table is ignored once it decodes, so one holding a key no seat takes, such as `model`, is a config error like any seat's.

`model` is a full id, or the first word of a listed label (`sol`, in any case) when no id matches it; a refusal names each applicable full id once when several models share that word (bare `opus` and `sonnet` are refused when both 5.6 and 5.5 are offered, while `--cli agy` still picks agy's 5.5 model by first word).
`cli`, `claude`, `codex`, `agy` or `vibe`, goes with `model`: when the same model text occurs on more than one CLI and `--cli` is omitted, a known model takes its own CLI (`claude-opus-5-5` stays Claude), and `--cli` is required to pick another CLI (such as `--cli agy` for agy's Opus 5.5) or when the model has no default CLI.
Picking a card's builder or foreman whose DM is open also populates the DM when it had no pair of its own.
Picking what the session already runs records its picker (`operator` or `orchestrator:<project>`) on the launched selection and drops a pending pick; the latest manual pick wins, and `pick` and `pick.switch` journal rows carry `by` (the reply body does not).
A change of CLI or of Claude pool starts an ordinary fresh session on the next turn: the new session reads the card first, the room gets one line, and the earlier conversation stays.
A pick of model or effort on the same CLI and pool resumes the session, except on Vibe where any model or effort change starts a fresh session.

A place's view shows each agent's `setting` and `pending`, each with its Claude pool's `account`, its `choices`, `accounts` (the configured Claude pools by name and label, in `mork.toml` order, while it may pick Claude) and `efforts`.
Clicking its model and effort opens the window's picker, showing current and next selections and models by vendor, with a note on which changes start a fresh session (showing "Pick model and effort" when no pair has been picked yet).
While a Claude model is selected, an Account row lists the Claude pools by label, saying switching starts a fresh session while the seat runs Claude.
The trigger and the picker's summary name a Claude pair's pool after its effort (`Opus 5.5 · high · claude max`).
It sends `cli` with every model pick, and the row shows a pending pick as `→ <model> · <effort> next turn`.
Answers `{"pick": {"agent", "cli", "model", "effort", "account", "pending", "fresh"}}`, `account` present on a Claude pair, `fresh` true for a change of CLI or Claude pool (or of model or effort on Vibe) from the one the session runs next: its last turn's.
Refused for an agent, legacy PA or engine sender, an orchestrator targeting a seat outside its own project (including `main`, unowned, empty or unknown targets, even for Mork's own orchestrator) or passing `account`, an unknown agent, a model not offered or not kept by the seat's wall, an ambiguous model without `cli`, an effort the model doesn't take, an unknown CLI, `account` with another CLI's model or naming no configured Claude pool, a Claude pair with no `account` while several pools are configured and the seat has none (for an orchestrator, saying the operator must choose an account), a model of another CLI than Claude for a builder in a Docker Sandbox, or no model, effort or account named (or naming only one of model and effort when the seat has no pair yet).

Example: `mork ctl pick ex-120/builder --model claude-opus-5-5 --effort high` or `mork ctl --as orchestrator:ex pick ex-120/builder --model claude-opus-5-5 --effort high`

### close

Closes a live card's run, with why.
`--fault none|foreman|builder|review` attributes the close to the selected role for Settings Quality outcomes.
The default `none` leaves seat outcomes unchanged.

It is stopped, its asks close, its agents go (their sessions end), its head is kept and its clone removed; a PR stays as it is on its forge.
A landing step not yet started is dropped for good: no later run of the card brings it back.
A builder's Docker Sandbox goes too, once what it holds is copied out (see `sandbox`, above).
Its board isn't changed: `card.close` does that.
Answers `{"close": {"card"}}`.
Refused when the card isn't live.

Example: `mork ctl close ex-120 superseded by ex-131`

### done

Ends a live report card or review card: its clone goes.
A report card also closes as done on its board, with a closing note (`closed as done: report done`) signed by the sender and its file moved to `completed/`; no board write is made when there is no board file or its status is already the board's done status.
Completed reviews end automatically, PR reviews once their result comments finish posting; no `/done` or PR merge is waited for.
An eligible PR's card reopens on its next head or a new destination, or when its approved merge finds the destination moved, with its review history, open findings and reviewer seats.
Our card's branch gate ends with our card.

Answers `{"done": {"card"}}`.
Refused for other cards, and for our card's branch review card, which ends with our card.

Example: `mork ctl done pr-web-42`

### preview

Turns a full card's preview worker on, starting or restarting it, or with `stop` turns it off: the operator's call, `/preview` or `/preview stop` in the card's room; while it is on, its builder may restart it.

A project whose `mork.toml` section names a `preview` command serves a full card's clone once the operator turns its preview on, and only then: the engine runs `sh -c <preview>` in the clone, `MORK_PORT` the card's port, its output in `.git/mork-preview.log` in the clone.
With no `action` it starts the worker, or restarts it when it runs, so it serves the clone's current code; `start` starts a worker that is down, `restart` ends it and starts it again, and both turn it on as well; `stop` ends it and turns it off.
On is kept on the card: the app's start, a reload's included, starts again each worker turned on, until it is stopped or its card closes, lands or is done, which forgets it.
A worker that exits on its own stays down until started again.
Report and review cards serve none.

For a full card whose seats run in Docker containers, the command runs in the builder's container, in its clone at `/work/<project>`, and never on the host.
It gets the container's own environment with `MORK_PORT`, `MORK_CARD` and `MORK_PROJECT`, and may listen on the container's loopback alone.
Mork opens the port on the host's `127.0.0.1` and passes its connections on as they are, WebSockets included, up to 128 at once.
It takes no turn or slot, so it runs beside the builder's turns and Mork's checks in the same clone: have Git ignore what it writes, or their results count for nothing.
Stopping it ends only what the command started.
It is refused until the builder's container has its clone and its first install is done, when another program uses its port on the host, and while another command starts it; `stop` cancels that one.
A start that takes over 60 seconds fails.
It ends with Mork, or with the container's Mini-Mork, and starts again once both are back.
When it ends on its own, or its container stops, it stays down until started again, and Mork's log says why; a container that replaces a lost one gets it again by itself.

Each call that turns it on, and each restart by its builder, says so in the card's room and its DMs, with its link, as a Mork announcement.
Answers `{"preview": {"card", "on", "running", "url", "log"}}`, `url` being `http://<card>.localhost:<port>/`, the card's own host name, so its login cookie is its own.
Refused for a card whose project names no `preview`, one that isn't live, isn't full or is still starting, an action that isn't one of the three, or a worker that couldn't start, with why.
The operator's, but for the card's own builder's restart (no `action`, or `restart`) while its preview is on, refused while it is off; `start` and `stop` are buzzed to the builder, and every call to anyone else.

Example: `mork ctl preview ex-550`, `mork ctl preview ex-550 stop`

### demo

The operator's `/demo` in the card's room turns a full card's preview on and asks its builder for the changed page's direct link and a brief reminder of the change.

It does what `preview` with no action does, then wakes the builder to raise its hand with the link and reminder.
The builder creates data only when the change needs it and no existing data shows it, following the project's preview skill when one is among its skills.
Answers `{"demo": {"card", "on", "running", "url", "log"}}`.
Refused as `preview` is, and for a card at brief, with nothing built yet.
The operator's alone (buzz).

Example: `mork ctl demo ex-550`

### prs

Open PRs for a project with `forge.kind` set to `bitbucket` or `github`, as the poller last read them.

The poller reads each hosted project's open PRs each `poll_seconds` (a minute by default), so a PR opened since its last read may be missing.
The list includes GitHub fork PRs, which have no review card.
The `pull-requests` skill explains which PRs get a review card.
Answers `{"prs": {"project", "prs": [{"pr", "title", "author", "source", "destination", "updated", "link"}]}}`: `source` and `destination` are its branches, `updated` the time of its last update, `link` its forge page.
An empty list means none is open.
Refused for an unknown project, a project with a local forge, or one the poller hasn't read since Mork started.
A read.

Example: `mork ctl prs web`

### review

Opens a review card for an open PR on a hosted project, a colleague's or our own when no review of it is live: `pr-<project>-<n>`.

Its diff is against the PR's destination branch, its clone at the integrated candidate.
It is verified off the merge queue, its round alongside its suite when one is configured; on a colleague's PR its findings, or “No findings.”, and any failed suite or install comment are posted once the round and any suite ended (or only an install-failed comment if install fails before checks), while our own PR gets only “No findings.” when clean and its findings and failed run go to our card's builder alone, as the `pull-requests` and `review-cards` skills say.
Nothing merges from a review alone.
`--difficulty` is required: one bare rating from 1.0 to 5.9 of how hard the review is for its foreman, from which the engine chooses the review card foreman's model and effort at the command (see `pick`).
An automatic PR review's foreman runs at the shipped `pr-review` difficulty, rated by nobody, and waits, asking nobody, while no candidate is open.
Answers `{"review": {"card"}}`.
In a project with a `container` section its seats and the project's commands run in containers, as `container` above says.
Refused for a project with a local forge, one with a `container` section that lists `copy` files or whose `checks` no container can run, a PR not open as last read, a GitHub fork PR, a review card already live, a missing or malformed difficulty, or no open candidate for it.

Example: `mork ctl review web 42 --difficulty 3.5`

### review.merge

Only the operator can run `review.merge`, which opens a review card for an eligible PR as `review` does.

On projects with approval merging, this allows the operator's approval to merge the verified head into its destination after the review closes.
Manual projects wait for the operator to merge on the forge, as the `pull-requests` skill says.
Even a clean review leaves the merge to the operator.
A merge refused is held for the operator.
`--difficulty` applies the same rules and refusals as `review`.
Answers `{"review.merge": {"card"}}`.
Refused as `review` is, including for GitHub fork PRs.
An agent or orchestrator sending the command gets a buzz.

Example: `mork ctl review.merge web 42 --difficulty 4.0`

### review.branch

Opens a review card for a branch of a project's origin that has no PR: `branch-<project>-<branch>`, the branch's name made an id's.
Two branches whose names make the same id (`feature/reader` and `feature-reader`) share it, and the card is reused only for the branch it stores.

Its diff is against the project's base.
The review clone holds the candidate built from the fetched branch and base tips.
If the tips diverge, Mork merges the base into the branch for review.
A conflict stops the run before the round.
If either tip contains the other, the candidate is the branch tip.
It is verified as a PR's review card is.
Its round starts from changes since its last reviewed source head and traces fixes and merged base changes into affected callers and dependents.
Its verdict and findings are reported to the operator once its round and any configured suite ended; with no PR, nothing is posted.
Completed reviews close automatically, retaining open findings and reviewer seats for a later request.
It only reports: nothing lands the branch.
Asked again while the card is live, after a fix, the card repeats these steps with the newly fetched tips, its foreman, its reviewers and their open findings kept (the new rating is its review foreman's, from which the engine chooses again unless it keeps a manual pick); an ended card's next run carries its review only when it reviewed the same branch.
`--difficulty` is required, one bare rating, as `review` takes it.
Answers `{"review.branch": {"card"}}`.
In a project with a `container` section its seats and the project's commands run in containers, as `container` above says.
Refused for an unknown project, one with that section that lists `copy` files or whose `checks` no container can run, a live review of the branch that began on the host before the section was there (`done` it first), the base branch itself, a card stopped (`resume` it first) or landing, a live card of that id reviewing another branch (`done` it first), a branch our live card works on, one whose review card of ours is under way, a missing or malformed difficulty, or no open candidate for it; a card started over an ended one of ours carries none of its review; a branch origin doesn't have is said on the card.

Example: `mork ctl review.branch web feature/reader --difficulty 3.0`

### post

Posts a PR review card's findings as inline comments on its PR.
Only the operator or an orchestrator may send `post`.
Every agent is refused.

One comment per finding; one already made isn't made again.
Completed PR reviews post automatically; `post` can request any findings not yet posted.
Automatic closure waits for result posting to finish.
Answers `{"post": {"card", "comments"}}`, the new ones counted.
Refused for a card that isn't a PR's review card (a branch's has no PR).
A finding whose comment the outward check refused isn't posted again by `post`: its foreman rewords it with `reword`, which posts it.

Example: `mork ctl post pr-web-42`

### card.attach

Attaches files and folders to a board card, before or after it starts: they are part of its specification.

Every seat of the card, later and replacement ones too, and the foreman and reviewers of its linked branch or PR review read the same version of them, read-only, in `/run/mork/attachments/<card>/`: `files/` holds the tree as given and `list.txt` every path with its size.
A seat without a wall finds a copy of its own, made again before each turn, in `$MORK_ATTACHMENTS/<card>/`.
A run's carried cards bring theirs, each in a folder of its own.
A prompt and `card.show` carry only a short summary: the version, the number of files, their size, up to 10 top-level names and where the listing is.
Every later turn of a session, a retry too, gives the summary of the version that turn has.
A PR review under way keeps the files of a card that is closed meanwhile.

`mork ctl` reads each path itself, relative to where it runs, and sends the bytes, so Mork never needs to read them where they are: moving or editing the originals later changes nothing.
Each path is attached under its last name; one already attached under that name is replaced whole.
A path with a comma goes in the JSON form of `paths`.
It is all or nothing: a link, a special file, an unreadable file, or a name that isn't text or holds a control character refuses the command, named, and leaves the current set as it was.
An empty path is refused too.
A card holds at most 5,000 files and folders, every folder counted, and 256 MiB, each relative path at most 1,024 bytes.
The kept files lose their executable bit; Mork never runs or serves them, and nothing goes into a clone or a commit.
Every change makes a new numbered version, recorded with its sender and time.
Files are kept by project and card: when another project's card later has the same id, each keeps its own, and so does a review of either.
Attaching approves nothing.

**The freeze.**
A full card's attachments, and those of the cards it carries, are frozen from its outline's approval.
`brief <card>` reopens them, and the change then needs a new outline and a new review.
They are also frozen while a separate review of the card's PR is live.
Before that approval a change withdraws a waiting recap and asks the builder to read the new files: a recap from a turn begun earlier doesn't count.
A running report card's seats are told, and have the new files on their next turn.
A PR review that ended starts again when it reopens: its earlier rounds approve nothing.

**A held turn.**
Before each turn Mork compares its copy with the names, sizes and times it recorded, and checks that it can read every file.
A difference, an unreadable file, or a copy that fails holds the turn with an error naming the file: put right what it names or attach that item again, after `brief` when they are frozen, then `resume` the seat.
A closing turn is given none.
A wall or a container keeps a seat from changing Mork's copy.
Nothing keeps an unwalled process that runs as Mork's own user from finding and changing it: the comparison catches an ordinary edit, not one that also restores the file's size and time.

The files stay after the card ends, until they are detached.
Answers `{"card.attach": {"card", "version", "files", "bytes"}}`.
The operator's, or the card's own project's orchestrator's.
Refused for a card on no board, a card running in a sandbox, or frozen attachments; a full card with attachments doesn't start in a project whose builder runs in a sandbox.

Example: `mork ctl --as orchestrator:example.com card.attach ex-120 ./prototype notes/api.md`

### card.attach.file

Sends the next bytes of one file that the same connection's `card.attach` will attach.
`mork ctl card.attach` sends these itself.

`path` starts with the item's top-level name, an empty folder's ends in `/`, `data` is padded base64, at most 512 KiB a piece from `mork ctl`, and `last` true finishes the file.
Files come one after another; what a connection sent goes when it ends, or when a piece or a line Mork can't read is refused.
Answers `{"card.attach.file": {"size"}}`, the bytes held of that file so far.
Refused as `card.attach` is.

Example: `mork ctl card.attach.file ex-120 notes.md aGkK --last`

### card.detach

Removes attached files and folders from a card, by their top-level names, under `card.attach`'s rules and freeze.
One name the card doesn't have, an empty one too, refuses the whole command.
Answers `{"card.detach": {"card", "version", "files", "bytes"}}`.

Example: `mork ctl card.detach ex-120 prototype`

### card.files

Lists a card's attached files, a page at a time.

Answers `{"card.files": {"card", "project", "version", "count", "files": [{"path", "size"}], "next"}}`: at most 1,000 files a page, and `next`, when not `null`, is the `from` of the next page.
An empty folder's path ends in `/`.
`--project` names whose card it is when another project's has, or had, the same id, as a prompt's and `card.show`'s summary do.
Without it, Mork picks the card now on a board when you can read its project, and otherwise a kept set with that id in a project you can read.
The operator and the orchestrators read any card's.
A seat reads those of its own card's project; when `[mork] project` is set, a seat of a card of that project reads any project's.
Refused when the card has none.
A read.

Example: `mork ctl card.files ex-120`, then `mork ctl card.files ex-120 --project example.com --from 1000`

### findings

A review card's findings, named by the review card or by the card it reviews: every finding its rounds raised, oldest first.
A container card's review lists those that its verdicts accepted: one that none accepted yet has a number, and isn't listed.
Each has its number `n`, as `resolve` takes it, its `round`, who raised it (`by`), its `file`, `line` and `summary`, and its `state`: `dropped`, `declined`, `resolved` or `open`, the first that holds in that order.
Answers `{"findings": {"card", "of", "findings": [{"n", "round", "by", "file", "line", "summary", "state"}]}}`, `card` the review card and `of` the card it reviews, `null` for a PR's or a branch's own.
With `--full` (JSON: `"full": true`) each finding also carries its `proof`.
Anyone who may read `card.show` may read it.
For a known card without a review, answers with the requested card id, `of: null` and an empty findings list.
The CLI exits 0.
Refused for an unknown card.
A read.

Example: `mork ctl findings ex-550`, or `mork ctl findings pr-web-42 --full`

### triage

Answers an open findings `triage` ask for `card`, assigning every finding of the failed review round to `--fix`, `--decline` or `--builder`.
A `triage` ask opens only as a red escalation: at a stalemate, when two consecutive completed non-superseded rounds under the current plan both fail with findings, none of the prior round's unresolved findings were resolved and every one repeats unresolved; otherwise failed-round findings go straight to the builder as Builder decides.
A failed round with findings that is the 6th or later failed one in a row among the completed non-superseded rounds under the current plan (a passed round ends the run; a failed round with no findings counts in it but still goes straight to the builder) flags its review loop as not converging: it opens a red `triage` ask instead of going straight to the builder, the stalemate's wording taking precedence when both apply.
A red `triage` ask is given to the card's project's orchestrator as it opens, without a desktop notice, and that orchestrator or the operator answers it with `triage`; `brief` also withdraws it.

Each list holds finding numbers `#n` on the card's linked review card (comma-separated or a JSON array of strings).
Every finding of the triage ask must appear in exactly one list; a missing, doubled, unknown or non-numeric entry is refused with nothing applied, as is a paused card or a card with no open triage.
A finding already resolved by hand since the ask opened keeps its state and its choice is ignored.

The engine writes `declined` on each finding chosen `--decline` (as `resolve --declined`, journaling `review.resolved` and posting the decline reply on any PR comment thread), closes the triage ask, posts one summary line in the card's room, and journals `review.triaged`.
When every finding is declined and the candidate's suite passed, verification starts again on the same head without waking the builder (skipping checks that still stand).
Otherwise, one request is sent to the card's builder carrying only the `--fix` and `--builder` findings (marked `fix` and `yours to decide` with their original round positions and proofs), naming declined findings as closed, and carrying any suite failure from the same candidate.

The operator's; the card's project's orchestrator's only while the card's open `triage` ask is given to it.
Anyone else is buzzed.
Answers `{"triage": {"card", "round", "fix", "decline", "builder"}}`.

Example: `mork ctl triage ex-550 --fix 4,5 --decline 6 --builder 7`

### resolve

Marks finding `n` of a review card verified fixed, or with `--declined` ruled out by a decision on the card (the operator's or one recorded on the orchestrator's delegated answer), and resolves its comment's thread on its PR.

`n` is the finding's number as the card's round requests list it (`#3`), each with whoever raised it.
The raiser verifies and resolves its own finding.
For the branch foreman's exception, see `--dropped` below.
The operator or an orchestrator may resolve any finding at any time.
The builder of the card a linked review card reviews may resolve any of its findings with `--declined` only, at any time, when the finding reached it marked Builder decides (from triage or directly) or on the operator's word or the project's orchestrator's delegated answer.
Anyone else is buzzed.
An agent's resolve counts in a turn of the round under way, one begun after the round was asked, on its commit: between rounds, or from a turn begun before the round was asked, it is refused, and the finding stays open; the operator's, an orchestrator's, and the reviewed card's builder's `--declined` on a linked review card count at any time.
A finding posted on its PR has its comment's thread resolved by the review bot, at once or as soon as its comment is posted; a finding resolved `--declined` first gets the review bot's reply "This finding was declined.", and `--dropped` posts its reviewer’s own words before resolving the thread if needed.
Reviewers stay idle between rounds until their topic applies or they have open findings to verify.
They follow the normal closing-turn rules when the review card ends.
Answers `{"resolve": {"card", "n", "comment"}}`, `comment` whether a thread is resolved now; one already resolved answers `already`.
A finding raised again once resolved is a finding of its own, under a new number, its comment and thread new.
Each round's request lists the findings the operator resolved, those declined on a linked review card and those reviewers dropped, with their summaries, and tells its foreman not to raise them again.
A finding open asks a round of each run of its card, though nothing it has is left to review, as when its change was reverted: its raiser verifies it there, and the run isn't clean until it is verified.
A failed round of our card's branch card whose findings, each named by its verdict, are all declined counts as passed for the submitted head, base and contents it read: that head's checks lead to no new round, and its candidate is verified once any configured suite passes.
Refused for a card that isn't a review card, or a number it has no finding under.

Example: `mork ctl resolve pr-web-42 3`, or `mork ctl resolve pr-web-42 4 --declined`

`--dropped '<words>'` closes a finding with the caller's own one or two sentences.
On our card's branch review, the raiser may withdraw a mistaken finding.
On a branch review, its foreman may drop an open finding raised by one of its reviewers in an earlier round after reconsideration.
On a PR review, the raiser may withdraw a mistaken finding before anyone replies.
A PR drop by the operator or an orchestrator requires a person's reply read on the thread once its comment is posted.
An agent must act in a turn of the round under way, on its commit.
On a PR its reply posts once, then the thread is resolved if it was not already.
A PR finding whose comment was never posted closes at once with nothing posted, ending any wait for its reword; a comment of it still on its way has its thread resolved once posted.
A person resolving the thread alone closes no finding.
`--dropped` and `--declined` cannot be combined.
Words refused by the engine's outward check on a PR reply close no finding: reword the same reply.
Answers `{"resolve": {"card", "n", "action"}}` for a PR drop’s reply action, or `{"resolve": {"card", "n", "dropped": true}}` for a branch drop or a PR finding never posted.
Later rounds list the drop as settled, not to be raised again.

Example: `mork ctl resolve pr-web-42 3 --dropped 'The address has no account, so the history entry is not needed.'`

### answer

Posts the finding’s reviewer’s explanation of why a colleague’s reason on its thread does not hold, once per finding, leaving the finding open for the operator’s ruling.

`mork ctl answer <card> <n> '<words>'` keeps `resolve`’s sender and round-turn guards and requires a person’s reply read on the finding’s thread.
Its words are the reviewer’s own one or two sentences.
Words refused by the engine's outward check consume no answer: reword the same reply.
A second answer is refused; later replies are still read at each round and may justify a drop with `resolve --dropped`.
Resolving a thread alone closes nothing.
At the head where the reviewer answers, no additional “Still open at” reply is posted; on other heads where an earlier finding is raised again on an unresolved thread, the “Still open at <short commit>.” reply includes the finding’s updated summary and proof.
If the outward check refuses that updated explanation, the finding’s reviewer gets a request to reword it with `answer` even after the verdict.
This replacement stays on the same thread and head, requires no colleague reply, and does not count as the finding’s one answer.
Routine reminders are still suppressed on threads read as person-resolved or whose resolution could not be read.
The last successful thread read is retained when a later read fails.
Answers `{"answer": {"card", "n", "action"}}` for the reply’s action.
Refused for a resolved finding or one with no PR comment or head.

Example: `mork ctl answer pr-web-42 3 'This also affects recipients with accounts, whose delivery history is still required.'`

### reword

Rewords a PR review card's finding whose comment the engine's outward check refused, and posts its comment again.

`mork ctl reword <card> <n> [--summary '<words>'] [--proof '<words>']`, at least one of them given; the one left out keeps its words.
The comment keeps its file and line.
Its body joins the summary and proof with a blank line when there is a proof.
The engine runs the full outward check on that body before recording the change, including the stored summary or proof when its option is omitted.
It checks for secrets and paths inside Mork's home, and with `[internals] hide` on, its words, markers, `mork` and seat names.
A refusal uses code `leak` or `internals` and locates the hit in the summary, the proof, or the text spanning them.
When a finding's comment is refused, its foreman gets a "Reword a comment" request naming the finding's number and this command.
Run `mork ctl findings <card> --full` to read the stored summary and proof.
The review card stays open until each refused finding is reworded and posted, or resolved.
A finding raised again in a later round whose comment was never posted is posted with its current summary and proof.
The review card's own foreman's, the operator's or an orchestrator's: anyone else is buzzed.
Answers `{"reword": {"card", "n", "action"}}`, `action` the new comment's.
Refused for a card that isn't a PR's review card or isn't in review, a number it has no finding under, a resolved finding, one whose comment is posted or wasn't refused, neither option given, or an empty summary.

Before that, a PR review card's foreman's `review-fail` whose findings the hide list would refuse as PR comments is sent back once, naming each finding by its position, its file and line and what the check found; its corrected reply is accepted whatever it holds.
That check covers the hide list alone: a secret or a path inside Mork's home is caught when the comment posts, and goes to `reword`.
Branch reviews and reviews of our own card's PR post no findings and are never sent back.

Example: `mork ctl reword pr-web-42 3 --proof 'Run the proof saved with round 2.'`

### rereview

Reviews our card's PR again on its current head, nothing pushed, at a head no verification passed where its PR's review card reviews it: its last round failed, and a decision on the card (the operator's or one recorded on the orchestrator's delegated answer) rules out what is left of its findings, or its last run failed, a flaky test outside the card's files for one.

The PR's review card (`pr-<project>-<n>`) is verified again on the head it has, or, ended, reopens on the PR's head as the poller last read it, with its rounds, findings, threads and reviewers.
The failed round's files aren't approved, so its verification asks an ordinary round of them, which lists the card's standing decisions and its open findings, each for its raiser to verify, or to resolve `--declined` where a decision rules it out.
Where its rounds already approve the head, no round is asked: only the suite, when one is configured, runs again, on the same head merged with the current master.
A pass with no finding open makes the run clean, and the operator's approve ask comes as for any head.
The engine never runs it by itself; a `built` of the same head runs nothing.
Takes an optional `--difficulty`, one bare rating for the review card's foreman; without it the kept foreman's rating stands, and with neither it is refused.
The engine chooses the foreman's model and effort again at that rating (see `pick`), unless the seat keeps a manual pick, which governs and is never refused.
Answers `{"rereview": {"card", "review"}}`, `review` the PR's review card.
Refused for a card not in the state, a review card, a card with no PR or no review card of it, a review card stopped, one whose round or run is under way, one whose last round and last run didn't fail, an ended one whose PR isn't open as the poller last read it, an ended one in a project with `[projects.<name>.container]` that lists `copy` files or whose `checks` no container can run, a malformed difficulty, no rating given or kept, or no open candidate for the rating.
The card's own builder's on its own judgement, the operator's or an orchestrator's (buzz): anyone else's is buzzed.

Example: `mork ctl rereview ex-260` or `mork ctl rereview ex-260 --difficulty 4.0`

### deliverables

Records ordered deliverables.
On a full card its builder gives each as a quoted `Title | Intent | Difficulty` (rating every deliverable per builder topic, such as `reasoning=3.5,backend=4.0`, never one bare number), and includes shared or unresolved rough sketches in `--sketch`.
One deliverable is the default.
Split larger work by dependency or whole feature when size or the models needed justify it.
The names may be supplied as individual arguments, one per line or in a JSON array, with at most 30 distinct titles of up to 200 characters.
Changing the outline or any deliverable's rating withdraws a pending recap.
On a full card it is the first session's: from the outline's approve on it is refused, and `brief` sends the card back to replace its outline.
Other modes take plain names and retain the task lists and progress for matching names.
Comma-joined entries in a single string are refused.
Commas may appear inside a full card’s title, intent or topic ratings.
For a single plain name containing a comma, give it in a JSON array.
Its message is posted in the card's room; on a full card the builder's own is addressed to the builder, so the room folds it to one line.
Answers `{"deliverables": {"card", "deliverables", "seq"}}`.

Example: `mork ctl deliverables ex-550 'Invoice entry | Enter and save an invoice | backend=3.5,reasoning=3.5' 'Totals | Show totals from saved invoices | ui=2.5'`

### plan

Publishes the tasks of one of a card's deliverables, in order, shown with the card and posted to its builder or foreman.

`deliverable` is its name, exactly as the card's deliverables give it, or its number, from 1, as `card.show` lists them (digits alone are a number); on a card cut into none, `1` is the whole card, which the plan makes its one deliverable.
`tasks` takes a string with one task per line, in order, or a JSON array of strings (directly through `--json`, or encoded in a string); a leading list marker (`-`, `*`, `1.`) is dropped and a blank line or empty array item skipped.
The tasks replace that deliverable's earlier ones whole, its first task current, and on other modes it becomes the current deliverable; the other deliverables keep theirs.
The card’s Build stage shows its Plan, with the current deliverable expanded.
The plan is posted in the card's room to its builder or foreman, numbered and naming its deliverable.
An agent's plan is an update that wakes nobody.
The operator's or an orchestrator's plan is a request that wakes the card's seat.
Among agents, only the card's own builder or foreman publishes and marks them.
Earlier task lists stay in the conversation.
Answers `{"plan": {"card", "deliverable", "tasks", "seq"}}`, `tasks` counted, `seq` the message's.
Refused for a card that isn't live, a deliverable it doesn't have by that name or number, an agent other than the card's own seat, or a plan with no task, more than 100 tasks, or a task over 400 characters.

Example: `mork ctl plan ex-550 2 $'Read the reader\nWrite the failing test\nSkip the repeated header'`

### plan.task

Marks the task of one of a card's deliverables being worked on now.

`deliverable` is named as `plan` names it, and `task` is the task's number in its plan, from 1, or its text exactly (digits alone are a number); a text that two of its tasks share is refused, naming their numbers: the tasks before it show as done, those after it to come, and on other modes the deliverable becomes the current one.
It posts nothing and wakes nobody.
Answers `{"plan.task": {"card", "deliverable", "task", "of"}}`.
Refused for a card that isn't live, one with no plan, a deliverable it doesn't have or with no tasks, an agent other than the card's own seat, a number outside its tasks, or a text it has none or several of.

Example: `mork ctl plan.task ex-550 2 3`

### card.show

A card whole: its board file's text, notes and acceptance, its run, its open asks, its brief, its deliverables and its live seats.
Its notes are told apart by Mork's recorded writes to its file in whichever board folder it then was (`tasks/`, `completed/`, `archive/tasks/`), notes opening with the same line paired with those writes in order, the newest on top, so a closed card's older multi-line note stays whole.

Answers `{"card.show": {"card", "project", "title", "status", "description", "notes": [{"number", "text"}], "acceptance": [{"text", "done"}], "attachments", "run", "carries": [{"card", "title"}], "asks", "brief", "deliverables": [{"n", "name", "intent", "difficulty", "approved", "tasks", "task", "current"}], "seats": [{"name", "role", "place"}], "visual"}}`, leaving out the plan texts a seat's prompt carries: `brief` is its `state` alone and an `approved` deliverable's approval has no `text`.
`attachments` is `null`, or `{"version", "files", "bytes", "names", "more", "by", "at_ms", "folder", "unwalled_folder", "listing"}`: `names` are its first 10 top-level names and `more` how many others there are; `folder` is where a seat in a wall or a container has them, `unwalled_folder` where one without a wall does; `card.files` lists every path.
Each deliverable's `difficulty` is its builder topic rating string, or `null` on other modes or older records without a rating.
Both compact and full answers include it.
With `--full` (JSON: `"full": true`) `brief.message` carries the active draft or approved plan, each deliverable includes its `handoff`, and the card includes its `outline` and `previous_plan`.
Each deliverable's `approved` carries approval metadata.
An approval ask's `text` keeps its label, with the outline's or plan's sketch and text in `brief.message`.
`carries` lists the cards its run carries, titled as their boards hold them, empty when it carries none; `brief` says whether its draft waits for approval, or is approved, or an older build started it with nothing to clarify; `deliverables` are its run's in order, each with `n`, the number `plan` and `plan.task` take it by, its `tasks`, `task` the current one's number (`null` while it has none), `current` true for the one worked on now, and with `--full` its `handoff`, what a finished deliverable's `built` left the next (`null` until then); none before any plan; `seats` lists the card's recorded agents in the window's session order: its room's, its builder's or foreman's DM, then its children, each with its full agent `name`, `role` and message `place`, leaving out seats in their closing turn, an empty list when none are live; and `visual` its visual switch.
A read.

Example: `mork ctl card.show ex-120`, or `mork ctl card.show ex-120 --full`

### card.create

Writes a new card on a project's board, in Backlog.

`id` is the next free one unless given (`<letters>-<n>`).
The same request sent again gets the first one's answer.
Answers `{"card.create": {"project", "action"}}`, with `id` and `file` once written.
Refused for an unknown project, a title of more than one line, an id taken or malformed, or (`leak`) a secret in its text.

Example: `mork ctl card.create web "Fix login redirect" Users land on / after login`

### card.change

Changes a board card: any of its fields, and a dated note on top of its description.

`--note` adds a dated note signed with the sender; `--decision` does the same with its text prefixed `Decision: `.
Give one or the other, never both.
`--withdraw <n>` (`3` or `#3`) withdraws the marked decision that is note n: every note has a number, the oldest's #1, which a newer note never changes, shown in `card.show`'s notes (`{"number", "text"}`).
It adds a dated note `Withdrawn decision #<n> - <its words>` and the decision itself stays, so the history is kept.
The withdrawn decision leaves the specification the blind view and the review card get.
Give it alone; it is refused when note n doesn't exist, isn't a marked decision or was already withdrawn.
A note from before in either older form still withdraws the decision it took back when it was written, its card's notes told apart as they were then: `Withdrawn decision: <words>` the newest standing one under it with exactly those words, `Withdrawn decision #<n>: <words>` the one its number named.
Where a closed card's older notes were then cut at their first line, either is shown as `Withdrawn decision #<n>: <words>`, numbering that decision as its notes are numbered now.
The engine can't tell who asked for a withdrawal, so say in your reply which instruction of the operator's it follows.
Use `card.show` to read all notes and their numbers.
Marked decisions not withdrawn alone reach the blind view, newest first, under "The operator's later decisions", part of the specification.
Old notes stay unmarked.
Otherwise one write: `description` replaces the text under the notes, `labels` the whole list, `acceptance` adds criteria (one per line); `title`, `status`, `priority` and `parent` are set.
Agents of a live card get its new text (title, description under the notes, acceptance) by a Mork announcement: an edit is context, never an approval.
A new note reaches the card's own places as an update; a marked decision, or the withdrawal of one, also reaches its live branch or PR review card's room and agents.
Other notes stay out of the review.
Give each field with `--<field>`: extra plain words fill the optional text fields in order.
Answers `{"card.change": {"card", "action"}}`, with the write's `file`, `before` and `after` (the file's hashes) once written; a write the board refuses is refused with its words.
Refused when no board holds the card, nothing is given, a value is malformed, the description can't be replaced safely (a note may sit in what it would replace: add a `--note` or `--decision` instead), or (`leak`) a secret would be published.

Example: `mork ctl card.change ex-120 --note "waiting on the payments API"`

### card.close

Closes a card on its board, as `done` or `dropped`, with a note.

`done` sets its done status and moves its file to the board's completed folder; `dropped` archives it.
Mork's run of the card isn't touched: `close` or `done` does that.
Answers `{"card.close": {"card", "action"}}`, with the write's `file`, `before` and `after` (the file's hashes) once written; a write the board refuses is refused with its words.
Refused for another word than done or dropped, or a card on no board.

Example: `mork ctl card.close ex-120 done shipped in 2.3`

### actions

The outward actions not finished: pending, started or held, with how many were dropped.

Answers `{"actions": {"actions": [{"id", "kind", "status", "target", "card", "words", "ask", "attempts", "cancelled"}], "dropped": n}}`.
A read.

Example: `mork ctl actions`

### action.retry

Only the operator can retry a held action.

For a backup push, each attempt sends the current local base tip, including commits landed since the failed attempt.

Its asks close and it is pending again.
A door call is never run again (its requester asks again).
A merge's retry is a merge, and needs the operator's consent; a PR's checks again that his approval stands on its head.
A held PR opening takes its wording as it is now, checked again: on a project with `tickets.kind` set to `azure-devops`, from the card's newest `PR wording` note (first line `PR wording`, then `Title: <summary>`, then `<ticket number>: <note>` lines; see the pull-requests skill).
A card with tickets on such a project whose note lacks a summary or a ticket's note stays held, with what to write; no fallback is published.
Any other card's title is the board title in a few words.
A board note held with every attempt refused by its content check before anything was replaced is made again from the card's file as it is now, and written only over that content; any other board write keeps the content it was made from, and refuses again if the file changed, as does a note one of whose attempts may have written.
Answers `{"action.retry": {"action"}}`.
Refused when it isn't held, or for a push or PR opening of a submission `brief` withdrew.

Example: `mork ctl action.retry act-12`

### action.drop

Gives up a held action.
Only the operator can drop a held action.
A door call's requester is told.

Answers `{"action.drop": {"action"}}`.
Refused when it isn't held.

Example: `mork ctl action.drop act-12`

### action.done

Marks a held action done by hand, with a note: what follows it runs as if it had returned.

Only the operator can mark a held action done.
A door call must have run.
Answers `{"action.done": {"action"}}`.
Refused when it isn't held.

Example: `mork ctl action.done act-12 merged it by hand`

### test.lease

Asks for a test slot: what `mork test` sends.
Use `mork test` instead.
A researcher's run takes a project slot and a machine test run, but not its card's slot.

`kind` is `checks`, `run`, `file` or `suite`; `command` the paths given, which `checks` ignores, or the whole command.
A project with no checks needs no slot, and with no slot free the answer waits: the connection is first sent `{"waiting": {"id", "why"}}`, with no `id` of its own at the top, before the answer.
Answers `{"lease": {"id", "argv"}}`, and a `checks` answer adds `base`, the project's base branch, `fork`, the card's branch point for a clone with no `origin/<base>`, `internals`, and `checks` (null when none is configured).
For a plain `checks` command, `argv` is `["sh", "-c", <command>]` with no added arguments and `checks` holds `command`, `plain` (`true`) and `infra_exits`.
For a legacy table `checks`, `argv` runs the command with `--base {fork} --json {io}/checks.json` and `checks` holds `command`, `folder` and the folder's commit and state as Mork reads it (`at`: `commit`, `dirty`).
The slot is held while the connection stays open.
Refused with no clone to test in, a `file` on a project with no `test_file` or with no paths, and for a `suite`, with arguments or none: the suite's command is verification's and the merge queue's.
A `checks` lease is refused to reviewers because candidate checks already passed before their round.

Example: `mork ctl --json '{"test.lease": {"kind": "run", "command": ["true"]}}'`

### test.resume

Takes a lease back after a reconnect: `mork test` does it.

After a start or a reload, a lease not taken back within 30 s is freed.
Answers `{"lease": {"id"}}`.
Refused when the slot was lost, or isn't yours.
A `walls` run cannot resume: it stops and must be requested again.

Example: `mork ctl test.resume lease-1760600000000`

### test.done

Reports a run's exit and frees its slot: `mork test` does it.

No run is remembered as a pass: only verification's and the merge queue's are.
Answers `{"test.done": {"lease"}}`.
Refused as `test.resume` is, and for a `walls` run: the engine frees its slot once its job has ended.

Example: `mork ctl test.done lease-1760600000000 0`

### door

Runs an operation on a machine outside your wall, through the engine.
The engine reaches it over the operator's own access (his ssh alias, his account on the service) with the box's own tools, nothing of Mork's installed there, and reads the credentials itself: none is ever shown to you.

`op` is one of `sql.select {query}`, `mongo.find {collection, filter?, projection?, sort?, limit?}`, `http.get {endpoint, params?}`, `file.tail {log, lines?}`, `file.cat {root, path}`, `file.get {root, path}`, `sh.run {command, args?}`, `misc.run {argv}`; `mork ctl door --help` lists them, `mork ctl door --target <t> --help` describes a target.
A request is resolved against the target's allowlist; an allowed call runs when its target is free.
A `misc.run` becomes the operator's ask, answered with `door.once` or `door.no`.
It opens in your place.
A held call's ask opens in the same place.
News of an asked or held call's outcome reaches you in your place and wakes you; direct calls never post news when their caller disconnects, and a same-turn retry still gets a finished call's answer.
Any other call outside the allowlist is `not allowed`.
The same request in the same turn is the same call.
A read (every `op` but `sh.run` and `misc.run`) whose outcome turns out unclear, cut at its deadline, by an ssh drop or by a restart that finds it sent with no receipt, is not held: it answers `failed`, its `text` starting `cut, ask again`, and asking again runs it as a new call; an unclear `sh.run` or `misc.run` is `held` for the operator, never run again blind.
A `sql.select` whose server didn't take the kill of its query fails the same way, its `text` saying the query may still be running on its target, and the operator gets a note in main; until it has ended there, the same query from the same requester is `not allowed`, its `why` saying when it clears.
The answer is ok even when not allowed: `{"door": {"status", ...}}`, `status` one of `done`, `failed`, `ask raised`, `held`, `busy`, `not allowed`, `unsupported`, with the output (`rows`, `text` or `json`, `truncated`, `elapsed`, a database's `server_us`, a cut SQL answer's optional `server_us_why`, and a copied file's `file` and `size`).
Parameters of the wrong shape are `invalid`.
Invalid requests, unsupported operations and writes remain refusals.

Calls run one at a time per target, in ask order.
A queued request gets a waiting line on its connection, printed on stderr by `mork ctl`, and its window step says it waits.
The line names the running call's action id, requester, op, elapsed milliseconds and time limit, and how many calls wait ahead; never another requester's query or parameters.
Each request waits at most 60 seconds before its call starts, then answers `busy`: its `why` carries those same facts, says nothing ran and says to ask again.
Requests sharing a call each get their own waiting line and 60 seconds; the call is dropped unstarted when its last waiter times out.
A queued read (every op but `sh.run` and `misc.run`) is also dropped at once when its last caller disconnects (a restart included), with `stopped: its caller went away before it ran`.
A started call keeps running, except `sql.select`, which stops when its last caller disconnects.
A call dropped as busy or because its caller went answers no later request: asking again, in the same turn too, makes a new call.
A queued non-read call nobody waits on, including an approved `misc.run` or a `sh.run` pending across a restart, has no queue time limit and runs when its target is free.

Each operation keeps to its bounds: `sql.select` runs one read-only statement on any table the operator's login on the target may read, `information_schema` and the `sys` schema refused (appending `[targets.<id>.sql] schema_hint` when configured), a replica (`read_only = true` in its `[sql]`) with its own row cap and timeout; `mongo.find` only finds, its code-executing operators refused; `http.get` runs any GET path at the configured API origin; `file.get` copies one regular file under a named root into the asking seat's `io/` folder (`MORK_IO`), at most 20 MB.
For `http.get`, `[targets.<id>.http]` sets the HTTPS `origin` and the OAuth2 `client` credential reference.
The door obtains a token from `token_path` (default `/oauth2/token`) at that origin and uses it for the GET.
It sends `scope` only when configured.
Set `scope = "default"` if the service requires that literal value.
An orchestrator's `file.get` outside a turn copies to `<mork home>/door/files/<call id>-<file name>` (`<call id>` is the action id), private to the operator's user and outside every wall.
The answer's `file` gives the full path; the caller never chooses a destination.
From an account other than the one Mork runs as (`MORK_ACCESS`), `mork ctl` brings that copy over the socket and `file` names the caller's own: `$XDG_CACHE_HOME/mork/door/<call id>-<file name>`, or under `~/.cache`, private to that account.
Each such `file.get` removes copies there older than three days.
When the copy can't be brought whole, the answer is an error, and asking again fetches the file anew.
The daily sweep removes copies, call logs and local dispatcher receipts older than three days.
It preserves the receipts store identity and recovery records for calls still in progress.
`elapsed` is the dispatcher's milliseconds for the run, its ssh and the client's login included, not the engine's bookkeeping; `server_us` is the server's own time for the statement in microseconds, null when it can't be told, including a SQL client cut at the target's size cap: unknown, never cheap.
In that case, `server_us_why` says the answer was cut at that cap before the query's time could be read from its server; a completed read trimmed afterwards keeps its time.
The `the-door-and-databases` skill says what each reads and refuses and how to judge a query's timing; `door.help` says what a target allows.

Example:

```sh
mork ctl door --target staging --op sql.select --params "$(cat <<'JSON'
{"query": "SELECT id FROM app.users WHERE name = 'O''Neil'"}
JSON
)"
```

### door.file

A piece of the file that an orchestrator's `file.get` copied, for an account other than the one Mork runs as (`MORK_ACCESS`).
`mork ctl door` with `file.get` asks for these itself.

`action` is the `action` in the door's answer, and `offset` the byte to start from.
Answers `{"door.file": {"data", "size"}}`: up to 512 KiB in padded base64, and the whole file's size.
Refused to anyone but the orchestrator that asked for the file outside a turn, once the copy is gone, and from the engine's own user, who reads the path itself.
A read: allowed during a reload.

Example: `mork ctl --as orchestrator:example.com door.file act-12 0`

### door.once

The operator runs a door call waiting on his ask, once.

It runs only if its target and allowlist still resolve as they did when checked.
Answers `{"door.once": {"ask", "action"}}`, before it runs.
The operator's alone (buzz).

Example: `mork ctl door.once web-1/door/1`

### door.no

The operator refuses a door call waiting on his ask: its requester is told.

Answers `{"door.no": {"ask", "action"}}`.
The operator's alone (buzz).

Example: `mork ctl door.no web-1/door/1`

### door.help

The door's targets, as the engine describes them: their services, tables, logs, optional `schema_hint` and limits, never an alias, host, login or credential.

Answers `{"door.help": <target>}`, or every target.
Refused when `targets.toml` can't be read, or the target is unknown.
A read.

Example: `mork ctl door.help staging`

### give

Gives an open ask to its project's orchestrator to answer for the operator.

The engine gives these itself as they open, on every card, without a desktop notice (journaling `give`): each seat `answer` ask (design-tagged asks included), each `blocked` ask, each non-visual card's outline ask (`approve-brief`) and each red `triage` ask.
A seat identifies a departure from the agreed specification, a reversal or a choice needing the operator's own words.
The orchestrator leaves the ask open while consulting him in their conversation and can relay his confirmed decision.
Seats never send specification questions as direct messages to the orchestrator: every open question opens as a seat `answer` ask in the seat's room, and direct request messages to the orchestrator are for mechanical needs only.
Visual outlines and plans, merges, PR approvals, door calls and held actions stay with the operator and keep their desktop notices.
Neither `give` nor `opinion` accepts them.
Error, cut, stuck, checks and alarm asks stay with the operator unless he gives them to the orchestrator.
For actionable engine asks on a card, Mork also sends a separate request to the project's orchestrator with the ask's words and applicable commands.
The request itself changes no authority.
Held landing or door actions get no request.

The stream of the ask's card's project gets a `given` line for it, as the ask's `ask-opened` line has it: at once while that orchestrator is hooked, else with its next hook's catch-up.
The ask shows "Waiting for orchestrator" until it closes, with a line saying so when the project has no orchestrator wake configured; the operator may still answer it himself, and the click answers and approves nothing.
While an open outline ask (`approve-brief`) is given, that project's orchestrator may approve it with `approve`.
The operator may still approve it himself.
When the card's project's orchestrator writes to the specification holder in its room while that outline ask is open (and is not answering the holder's unanswered mechanical request), the waiting recap is withdrawn, the ask closes and the message is marked as on the operator's delegation.
An ask stays given until it closes.
Answers `{"give": {"ask"}}`.
Refused for an ask that isn't open, already given (one the engine gave included), one of the operator's alone above, or an ask that belongs to no project when `[mork] project` is unset.
The operator's alone (buzz).

For an open error ask still with the operator, use `mork ctl give ex-550/error/1`.

### opinion

Asks the ask's project's orchestrator for its opinion on an open ask, leaving the operator to decide.

The stream of the ask's card's project gets one `opinion` line: `ask` carries the ask's details as on `ask-opened`, and `text` tells the orchestrator to give the operator its opinion in its own chat and answer nothing to the seat.
It arrives live while hooked, else at its next hook; on its first hook ever it arrives only if the ask is still open and not given.
Nothing is posted in any place or saved on the ask: it stays open, the operator's, unchanged.
It may be sent again.
Answers `{"opinion": {"ask"}}`, journals `opinion`.
Refused for an ask that isn't open, is already given, is one `give` refuses as the operator's alone, or belongs to no project when `[mork] project` is unset.
The operator's alone (buzz): the orchestrators and every agent are refused.

For advice on an open error ask still with the operator, use `mork ctl opinion ex-550/error/1`.

### visual

Turns a live full card's visual mode on, or with `--off` off.

When visual mode changes on a live full card, the engine posts an update to the builder in its card room.
The seat reads it in its next turn's news.
An unchanged value posts no update.

Visual mode keeps a full card's outline and each deliverable's plan for the operator's own `approve`: their `approve-brief` asks are never given, and an `approve` of them from anyone else is refused.
The tracked checkout is read-only before a plan's approve, as on any full card.
Once its checks pass, or when none are configured, a visual card goes straight to `ready` and on to verification, then the merge queue or publication on a repository with PRs, like any other full card.
Turning visual mode on at brief withdraws any outstanding approval offer and asks the builder, with “Visual approval is on”, to recap again; a recap from a turn that began before that request isn't offered.
Turning it on during an approved build applies from the next plan, after a deliverable's rollover or on a return to brief.
Turning visual mode off at brief changes who approves what waits.
A waiting deliverable plan starts the build under the outline's approval if the builder has no open specification question.
Otherwise the builder recaps again after settling the question.
A waiting outline re-offers its Build gate, given to the project's orchestrator as any non-visual outline is.
`/preview` and `/demo` remain the operator's commands; nothing waits on them.

The design is agreed with the operator before the card starts, outside its build, and Mork makes and serves no mock of it.
An approved reference is attached with `card.attach` like any other file; none is required, and attaching one approves nothing and changes no visual switch.
After the outline's approval, changing it takes `brief`, a new outline approval and a new review.
The builder raises a departure from it, or a design choice it leaves open, as a design question, which the engine routes to the project's orchestrator.
The builder identifies any choice that needs the operator's own answer.

Older builds had a mock step in visual mode.
Before a card's clone is removed, a `.git/mork-mock/` an older build left in it is copied to `mocks/<card>/` in Mork's home, since the clone may hold its only copy; a failed copy holds the removal for `action.retry`, a retry of the same run's removal keeps the copy it already recorded whole, and a card whose clone removal is held can't start a new run.
A clone an older build failed to put the whole copy into leaves that copy as it is.
The copies stay in Mork's home, and no later run's clone gets one.
`[mork] vite` in mork.toml, which named the mock host's folder, is accepted and does nothing.
The retired `[seats.mocker]` is refused as a config error; the retired `[seats.baseline]` is ignored.

Kept on the card across restarts and its later full runs; `card.show` says `visual`.
Answers `{"visual": {"card", "visual"}}`.
Refused for a card not in the state, a card that is not full, a card whose builder runs in a Docker Sandbox, and a card that has ended.
The operator's alone (buzz): an orchestrator sets it only as it starts a card, with `start --visual`.

Example: `mork ctl visual ex-550`, `mork ctl visual ex-550 --off`

### memory.read

A memory file's text: the memory is `general` or a project's name, the file one of its names.
A Dream seat's read leaves the usage tallies unchanged.
Any other seat's read is counted, and is the file's last read; an orchestrator's or the operator's answers the text and counts nothing.

Answers `{"memory.read": {"memory", "name", "description", "writer", "origin", "written_ms", "text"}}`, `writer` being who wrote it last and `origin` who created it.
Refused for an unknown memory or file.

Example: `mork ctl memory.read mork merge-queue`

### memory.search

Finds up to 20 committed files containing any whole query word.
Words are lowercase runs of letters or digits, and repeated query words count once.
Files whose name and description match the duplicate-write rule rank first.
BM25 ranks hits within each group in the memories the sender can search.
Name occurrences weigh 3, description occurrences 2 and body occurrences 1.
Ties sort by memory, then file name.

A seat searches `general` and its card's project; an orchestrator or the operator every memory.
No read is counted.
Answers `{"memory.search": {"files": ["<memory>/<name>: <description>"]}}`, one line per file, as the opening prompt's memory index gives them.
With `--full` (JSON: `"full": true`) each file is `{"memory", "name", "description"}`.
Any sender.

Example: `mork ctl memory.search "door timing"`

### memory.write

Creates a memory file, or rewrites it: its `name` a slug of lowercase letters, digits and `-`, 64 at most, unique within its memory; its `description` one line of 160 characters at most; its `text` 4 KB at most.

A new name whose name and description words are close to an existing file in that memory is refused, naming that file.
Rewrite it under its existing name, or pass the optional boolean `--new` to create a separate file despite the match.
Rewrites of an existing name skip this check.

A rewrite keeps its reads counted and its `origin`, the label of whoever created the file; its `writer` becomes the rewriter.
Each applied write counts in the memory's `written`.
Answers `{"memory.write": {"memory", "name", "rewrote", "staged"?}}`.
A held write returns `staged: true`.

A live Dream foreman can edit its own project's memory immediately.
In its room it can do so until the report ends, between its turns too, as from a script in its container, and after `report-ready` while a manual run waits for `done`.
Its researchers and its direct-message seat can't.
The engine refuses a name another writer changed or deleted during the run.
Each applied edit records its previous and new contents in the card journal.

The operator can edit any memory.
An orchestrator can edit its project's memory.
The configured Mork project's orchestrator can also edit `general`.
Any card seat can edit its own project memory during its closing turn, until a new round supersedes that turn.
During active work, file a lesson with `notes.add lesson`.
While the card is live, it holds these edits.
A linked review holds them on the reviewed card.
After the holding card ends, closing edits apply immediately.
A seat can rewrite or delete a file it just staged.
Reads, rankings, counters and session indexes show only committed files.
At card end the engine applies held edits in order.
An intervening write or delete, including another card's commit, preserves the newer change and skips the conflicting held edit.
The card journal records applied edits with their before and after contents and skipped edits with the proposed contents and reason.
Undo a creation with `memory.delete`.
Restore a rewrite or deletion with `memory.write` using the previous description and text.
Use `--new` if a similar name prevents restoration.

Example: `mork ctl memory.write mork merge-queue --description "How a candidate enters the merge queue" --text "…"`

### memory.delete

Deletes a memory file: one you found wrong, or no longer worth keeping.
Answers `{"memory.delete": {"memory", "name", "staged"?}}`.
A held deletion returns `staged: true`.
The permissions, staging, conflict and journal rules of `memory.write` also apply to deletions.

Example: `mork ctl memory.delete mork merge-queue`

### memory.stats

The memories' counts and files, or one memory's.
Memories are listed with `general` first, then configured projects in their file order, then removed projects alphabetically.
Per memory, its files `written` (rewrites included), `read` and `deleted`, counted since its first write and kept when its files go, and `reviewed_ms`, the operator's last send to review in UTC milliseconds since the epoch, or null when none has been recorded.
Per file, one line, `<name>: <description>`; with `--full` (JSON: `"full": true`) `{"name", "description", "writer", "origin", "written_ms", "reads", "last_read_ms"}`.
Only new seat reads update the read counts and last-read times.
Earlier values carry forward.
Files stay until removed with `memory.delete`.
Answers `{"memory.stats": {"memories": [{"memory", "written", "read", "deleted", "reviewed_ms", "files"}]}}`.
A read.

Example: `mork ctl memory.stats general`, or `mork ctl memory.stats general --full`

### notes.add

Files a note to the project's orchestrator: `kind` is `feedback`, a bug, an issue or a suggestion about Mork or the project, `lesson`, what the sender learned that would save a later agent time on another card (a non-obvious how, a trap, a preference the operator stated, its text saying how it was checked), which its orchestrator triages into memory or a skill, `smell`, a code smell in code the sender's work doesn't change, or `proposal`, a grouped cleanup or bug suggestion ready to become a card.
The `text` may not be empty.
A smell also requires one `--file`, `--line` (from 1) and `--why` it matters, `text` being what is wrong.
A proposal requires a non-empty, one-line `--title` and takes an optional `--file <path>` per file, in order, preserving commas in paths.
In JSON, the `file` field takes an array of strings for a proposal and a single string for a smell.
Only a proposal takes `--title` or repeated `--file`.
Only a smell takes `--line` or `--why`.
Feedback and lessons take none of those fields.
Any seat may file one; it goes to its card's project, with its card and seat recorded.
When `[mork] project` is configured, a seat's feedback or lesson about Mork, or a lesson for `general`, goes to that project's notes from any project's card with `--project <Mork's project>`, its card and seat still recorded; a smell or proposal stays under the seat's own project.
When `[mork] project` is unset, a seat cannot file cross-project notes with `--project`: every seat note goes to its card's own project.
The operator or an orchestrator may file one outside a wall with `--project <project>`, required there; its card and seat are then null.
An unknown project is refused, and a seat cannot name any project but its own or, when `[mork] project` is configured, Mork project for feedback and a lesson.
Answers `{"notes.add": <note>}`.
Journaled as `note.added`.
A note moves nothing, is no review finding and requires no fix; it stays until deleted.

Examples:

- `mork ctl notes.add smell 'Two copies of the parser' --file src/parser.rs --line 42 --why 'They can disagree on valid input'`
- `mork ctl notes.add proposal 'Reuse the shared parser to keep inputs consistent' --title 'Use one parser' --file src/parser.rs --file src/import.rs`

### notes

Lists a project's notes, newest first.
Any sender may read them.
Answers `{"notes": {"project", "notes": [<note>]}}`, each note `{"id", "project", "card", "seat", "time", "kind", ...}`, time in milliseconds since the epoch, `card` and `seat` null where none filed it, and by `kind`: `feedback` (filed with `notes.add`, or by the engine from a seat's closing turn, with its seat), `lesson` (filed with `notes.add`) and `survey` carry `text` (`survey`, an answer of the sampled survey kept from before the closing turn replaced it, also `from`, its seat's role and card); `smell` carries `file`, `line`, `what` and `why`; `proposal` carries `title`, `text` and `files`, an array of paths.
The engine files a `handoff` note when it saves at least one regular file as it removes a clone, a builder's container or a sandbox.
The note gives the card's `run`, the folder `dir` in the project's records and the saved `files`, each `{"path", "bytes"}` with its path relative to `dir`.
The `skipped` list names links and anything else that was neither a folder nor a regular file.
Besides files from `.git/mork/handoff/`, a full card's builder in a container leaves `container/commits.bundle` for commits Mork hasn't taken and `container/changes.patch` for uncommitted changes.
Either file alone produces a note, even with no handoff folder.
If the handoff already uses `container`, Mork saves these files under `container.mork/`.
A sandbox uses `sandbox/` or `sandbox.mork/` in the same way.
A review card's handoff holds what its foreman left through every round; a report or review whose seats run in containers leaves none.
A note whose project nothing accounted for is listed under Mork project when `[mork] project` is configured, and under no project when it is unset.
An unknown project is refused.

Example: `mork ctl --as orchestrator:example.com notes example.com`

### notes.delete

Deletes for good only the named notes of the project.
The operator and orchestrators may delete notes.
A live Dream foreman may delete only its project's lesson notes, for as long as it may edit memory immediately (`memory.write`).
A mixed selection is refused in full.
`ids` is a non-empty list of ids as strings, separated by spaces or commas in the CLI.
An id the project doesn't hold refuses the whole deletion.
So does a handoff whose card id is cited as a whole word, in any letter case, in the title, description or notes of any live card in any project (its stage is neither `done` nor `closed`).
The refusal names the note, the handoff's card and every live card citing it; it applies to every sender, the operator included, with no override.
No note is deleted or file removed on refusal.
Once no live card cites it, a handoff's note takes its copied files with it.
Answers `{"notes.delete": {"project", "deleted"}}`, counting distinct ids deleted.
Journaled as `notes.deleted` with who sent it.
A Dream deletion also records each lesson's ID and text on its card.

Example: `mork ctl --as orchestrator:example.com notes.delete example.com 12 15`

### orchestrator.review

Asks a project’s orchestrator to review `memories` or `notes` for `target`, a configured project.
The older section names `surveys` and `smells` also select notes.
For shared memory, select `memories` and target `general` when `[mork] project` is configured.
A `target` that names no configured project, `general` with another section, or `general` when `[mork] project` is unset is refused without recording `reviewed_ms`.

The target project's stream gets a `review` line naming the section and the target, its `text` asking its orchestrator to review that part alone and report to the operator what matters: a memory by the orchestrators' skill section "A project's memory, notes and backlog", which holds the procedure, the project's notes read and cleaned up with `notes.delete`.
The line is read live while that orchestrator is hooked, else at its next hook's catch-up.
For `memories`, it records the target memory's `reviewed_ms`.
`memory.stats` reports the timestamp.
It posts nothing in any place.
Answers `{"orchestrator.review": {"section", "target"}}`, journals `orchestrator.review`.
Refused for any other section.
The operator's alone (buzz): the orchestrators and every agent are refused.

Example: `mork ctl orchestrator.review notes example.com`

## Helpers

### mork init

`mork init [<repo>] --image <image> [--name <project>] [--prefix <letters>] [--test <command>]` registers a local Git checkout with its Docker container image; reruns omit or ignore `--image`.
Run it outside a Mork job, with a repository path or from any directory in the checkout.
It runs without prompts or a running engine.
Every new registration requires `--image <image>`, on first setup and when adding another project, writing `[projects.<name>.container]` with `image` so new cards run in Docker containers (see `### container`).
The value follows the container rule: non-empty, no leading `-` and no whitespace (no trimming).
Missing or invalid `--image` exits with code 1 and guidance before init creates any folder, board or config.
Repeated `--image`, a missing value, a value starting with `--` or `--image=value` prints usage and exits with code 2, as the other flags do.
An already registered checkout prints its project name and exits 0 with or without `--image`, ignoring any passed image and never switching an existing project.
Init stays offline and non-interactive: it never pulls, builds, starts Docker, selects an image automatically or checks that the image exists.
Build a local image with `mork image build <recipe>`.

Init takes the checked-out branch as the base.
The branch needs a commit.
The project name defaults to the checkout directory’s name and accepts ASCII letters, digits, dots, underscores and dashes, excluding `.` and `..`.
The board prefix defaults to the first three ASCII letters in the name, lowercased.
Use `--name` or `--prefix` to choose an unused value.

The project uses the local forge.
Init chooses `cargo test` for a root `Cargo.toml`, then `npm test` for a root `package.json` with a test script.
Give `--test 'your test command'` to override detection.
If neither yields a test command, init exits before writing.
A root `package-lock.json` adds `install = "npm ci"`.
A Cargo manifest adds `index.crates.io` and `static.crates.io` to the project’s domains, and a package manifest adds `registry.npmjs.org`.

On first setup, init creates `~/.config/mork/mork.toml` (or `MORK_CONFIG`) with the checkout’s Git `user.name` and `user.email` as the author.
It needs both and at least one of `claude`, `codex`, `agy` and Vibe on PATH.
Vibe counts when both its programs are there: `vibe`, which signs in, and `vibe-app-server`, which runs its turns, renews its login and reads its usage.
It needs Python 3.12 or newer, and `uv tool install mistral-vibe==<version>` installs both; `uv tool update-shell` puts uv's folder of programs on PATH.
Container seats run Claude, Codex, agy or Vibe: one of them, signed in on the host and present in the image, is enough, and `init` checks neither.
Init writes no `[seats.*]` model defaults and no `[pools.*]`.
Each detected CLI adds its model and login domains.

Init detects Node, npm, npx, Cargo and the Rust proxies beside Cargo.
For tools in the operator’s home, it lists the program file or its individual npm package directory in `toolchains`.
For Vibe it lists the Python environment that holds it, and the Python that environment runs on when that is an installation of its own in the home, such as one of uv’s.
It lists no folder that holds Mork’s home or `~/.local/share`.
For executables outside the standard system bin directories, it adds links under `<Mork home>/tools/bin` to the wall’s PATH.
It sets `RUSTUP_HOME` when found and exposes the installed `toolchains`, `update-hashes` and `settings.toml` entries when inside the operator’s home.
Cargo and npm get their shared download caches.
The initial dashboard uses port 41900.
With a `web/dist` beside the binary, a release bundle's or a build's, init leaves `web_assets` unset, so the bridge serves each build's own pages.
Run from a source checkout's `target/` folder, it sets `web_assets` to that checkout's `web/dist`, and a set `web_assets` pins the pages across builds, reloads and rollbacks.

The markdown board lives at `<Mork home>/boards/<project>/backlog/`.
Init creates `tasks/`, `completed/`, `archive/tasks/` and `config.yml` with the statuses Backlog, In Progress and Done.
It keeps a pre-existing board config and uses its prefix, which must contain only ASCII letters and agree with any explicit prefix.
Agent clones and write destinations inside the registered checkout are refused.

For an existing config, init adds only the project table at the end.
It locks the Mork home and config directories, checks the resulting TOML and replaces the resolved config file atomically, preserving existing text, symlinks and permission bits.
A concurrent init holding either lock causes a refusal.
Restart a running Mork to load the added project.

Init prints the config, project, image and board details, the Docker seat prerequisites (rootless Docker on cgroup 2 with the systemd driver, `agents.slice`, a local image never pulled or checked by init, and Claude, Codex, agy or Vibe signed in on the host and present in the image), and, on first setup, the detected tools and sign-in commands.
Add a `[pools.<name>]` entry with `cli = "claude"` for each Claude subscription, then run `mork login <cli>` for each listed CLI (`mork login claude <pool>` for each Claude pool), price each pool in `[pools.<name>]` in `mork.toml` before starting a card, then run `mork`.
Invalid arguments exit with code 2.
A refused registration prints its reason and exits with code 1.

### mork image

`mork image build <recipe>` builds a local Docker agent image from a standalone trusted TOML recipe, placing project dependencies in cached layers below the agent CLI payloads.
Only a trusted operator may invoke this command, using trusted recipes and local CLI payloads, and no agent seat or container is ever given access to the Docker socket.
The command needs no running engine, no Mork home and no `mork.toml` change, and is refused inside a wall.
It never discovers a recipe or Dockerfile from an untrusted checkout and never pushes an image.

The command targets only the local Docker daemon and local `default` Buildx builder.
It refuses a non-local `DOCKER_HOST` (only a `unix:///` socket path is accepted), a non-default `DOCKER_CONTEXT` or `BUILDX_BUILDER`, `DOCKER_TLS_VERIFY`, `DOCKER_CERT_PATH` and `DOCKER_BUILDKIT=0`.
When `DOCKER_HOST` is unset it passes `--context default` and `DOCKER_CONTEXT=default`, inspects the `default` context endpoint to verify it is local, and always passes `--builder default`, `BUILDX_BUILDER=default`, `--load` and `--provenance=false` after verifying `buildx inspect default` reports the `docker` driver on a local endpoint.
A selected nonlocal context or remote Buildx builder therefore cannot receive CLI payloads, and disabling provenance attestations keeps repeated cached builds on the same digest.

The recipe is a standalone TOML file rejecting unknown keys:

- `project`: project name (1 to 64 ASCII letters, digits, `.`, `_` or `-`, starting and ending with a letter or digit, no consecutive separators), used for `/work/<project>` and the lowercased tag prefix `mork-agent-<project>`.
- `base_image`: single image reference for `FROM` with no whitespace or quotes.
- `project_dockerfile`: optional project-specific Dockerfile lines placed after `FROM` and before dependency installation; `FROM`, `ARG`, `COPY`, `ADD` and `RUN --mount` instructions are refused, and a trailing `\` line continuation is refused, so lower layers never depend on build arguments or CLI payloads.
- `source_dir`: operator-chosen source directory (resolved relative to the recipe file if relative) from which only `inputs` are staged; symlinks are refused.
- `inputs`: non-empty list of relative file paths inside `source_dir` (normal path components only, no duplicates or parent/child collisions); declare only credential-free files and never stage a `.npmrc` or other file containing registry tokens, logins or secrets into the build context or image.
- `deps_command`: single-line shell command run in `/work/<project>` to install dependencies.
- `deps_dir`: relative path inside `/work/<project>` (such as `node_modules`) verified to exist after `deps_command`.
- `[clis.<name>]`: at least one of `claude`, `codex`, `agy` and `vibe`.
  The first three each name its standalone regular executable in `binary` and any companion files one by one in `companions = [{ source = "...", dest = "..." }]` with normalized absolute container paths outside `/work/<project>`.
  `[clis.vibe]` has one key, `version`: one exact `mistral-vibe` release as three numbers, such as `"3.2.9"`, with no range or pre-release.

Staging creates a private `0700` temporary folder removed on exit, opens `inputs` beneath `source_dir` and CLI payloads without following symlinks, refuses symlinks and special files, stream-copies files while normalizing modes (`0644` or `0755`), and embeds no host path, state or credential in the context, Dockerfile, tag or output.
When an installed CLI path on the host is a symlink to a versioned executable, pass the resolved file path (for example from `readlink -f`).
For Codex, point `binary` at the native executable inside the package rather than its Node wrapper script.

The generated Dockerfile has no `ARG` instructions and uses this order.

1. `FROM <base_image>`
2. Optional `project_dockerfile`
3. `WORKDIR /work/<project>`
4. `RUN --mount=type=bind,source=inputs,target=/mnt/mork-inputs,readonly umask 022 && cp -R --remove-destination /mnt/mork-inputs/. .`
5. `RUN ( <deps_command> ) && test -d '/work/<project>/<deps_dir>'`
6. One `COPY` per CLI binary (to `/usr/local/bin/<name>`) and companion in `claude`, `codex`, `agy` order.

The recipe must make `/work/<project>` writable by the image user and provide a `cp` that supports `--remove-destination`.
The input step mounts only `inputs` read-only and copies its contents as the user set by `base_image` or `project_dockerfile`.
That user owns the copied files and every folder created for them.
The files keep their staged modes (`0644` or `0755`) even when they replace existing files.

With `[clis.vibe]`, `FROM` and `project_dockerfile` become a stage that two others start from.
One of them installs that Vibe release from PyPI with `uv`, as root, in a Python environment of its own at `/opt/mork-vibe`, and sees neither `inputs` nor the installed dependencies.
The other is the image: the same lines as above, then a copy of that environment and of its `vibe-app-server` to `/usr/local/bin`, and last a start of that program as the image's user, which fails the build when it can't run.
A companion can't take either place.
Because nothing below the CLI copies reads a CLI file or build argument and no undeclared source file is staged, updating only a CLI reuses the dependency layer, editing only an undeclared source file reuses every layer, and changing a lockfile or declared input reruns `deps_command`.
A new Vibe version reuses the dependency layer too, and only that version, `base_image` or `project_dockerfile` changing installs Vibe again.

A recipe with `[clis.vibe]` needs Python 3.12 or newer and `uv` in `base_image` or from `project_dockerfile`, where the image's user can run that Python: Mork doesn't let `uv` download one.
Without `[clis.vibe]` a recipe needs neither.
Use the version that the host runs.
Set no `PYTHONPATH` in the image, since Vibe would load modules from there.
A recipe for Vibe alone, on Debian's Python, with the user that seats run as:

```toml
project = "shop"
base_image = "node:24-trixie-slim"
project_dockerfile = """
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates python3 python3-venv && rm -rf /var/lib/apt/lists/*
RUN python3 -m venv /opt/uv && /opt/uv/bin/pip install --no-cache-dir uv && ln -s /opt/uv/bin/uv /usr/local/bin/uv
RUN install -d -o node /work/shop
USER node
"""
source_dir = "/home/operator/checkouts/shop"
inputs = ["package.json", "package-lock.json"]
deps_command = "npm ci --no-audit --no-fund"
deps_dir = "node_modules"

[clis.vibe]
version = "3.2.9"
```

The recipe accepts an operator-supplied Claude Code binary payload with no pinned worker version (the `2.1.0` path below is illustrative); Claude Code `2.1.354` is the tested host version supporting `claude-opus-5-6` and `claude-sonnet-5-6` across all five efforts.
The example's `project_dockerfile` installs `ca-certificates` because Debian's slim images have no system certificates, which Codex and git need for HTTPS.
Example recipe for a Node project using `npm ci` (a browser download configured under `node_modules` stays cached with the same layer, and `chown -R 1000:1000 node_modules` in the same `RUN` lets a UID 1000 builder write to its private copy):

```toml
project = "shop"
base_image = "node:24-trixie-slim"
project_dockerfile = """
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates && rm -rf /var/lib/apt/lists/*
ENV PLAYWRIGHT_BROWSERS_PATH=/work/shop/node_modules/.browsers
"""
source_dir = "/home/operator/checkouts/shop"
inputs = ["package.json", "package-lock.json"]
deps_command = "npm ci --no-audit --no-fund && chown -R 1000:1000 node_modules"
deps_dir = "node_modules"

[clis.claude]
binary = "/home/operator/.local/share/claude/versions/2.1.0"

[clis.codex]
binary = "/home/operator/.local/lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/codex/codex"

[clis.agy]
binary = "/home/operator/.local/share/agy/agy-bin"
```

Docker's build output streams to stderr, and on success `mork image build <recipe>` resolves the built image's local `sha256:<64-hex>` digest (from Buildx's metadata `containerimage.digest`, falling back to `--iidfile` on classic storage), tags it locally as `mork-agent-<project>:<first-16-hex-of-image-id>` (logged to stderr) and prints that immutable digest on stdout.
To rebuild safely after updating a CLI, a lockfile or even a mutable `base_image` tag, run `mork image build <recipe>` again: any change produces a new image ID and a new local tag without moving or deleting earlier tags, so running containers stay on their existing image.
Invalid arguments exit with code 2, and a missing `docker` binary, unreachable daemon, refused remote target, missing or invalid input or failed build prints a plain error on stderr and exits with code 1.

Dependencies live at `/work/<project>/<deps_dir>`, the path where a container mounts the checkout.
So a read-only checkout bind mount does not hide the installed dependencies, reviewers share one fresh, initially empty, read-only named volume per immutable image mounted at `/work/<project>/<deps_dir>` over a read-only checkout that holds an empty mount point; Docker populates the volume from the image once and refuses writes.
Create a new named volume for every new image and never reuse a stale volume after a dependency change.
A builder that needs writes uses a private writable checkout copy and a private writable copy or volume of `<deps_dir>`.
Docker's experimental `type=image` mount is an optional alternative on hosts that support it, never a requirement.
Run `docs/docker-image-demo.sh` on a Docker host to verify cache reuse, lockfile invalidation, source-only invariance, mutable base tag immutability, remote-target refusals and the reviewer/builder mount layout with safe offline fixtures.
With `DEMO_VIBE=1` it also installs Vibe from PyPI, without an account, and checks its recipe, caching and start.

### mork container

`mork container attach <container> [--logs] [--since <ts>] [--json]` and `mork container smoke [--image <local-image>]` provide trusted-operator access to Mork's local Docker Engine attach transport over the local Unix socket.
Only a trusted operator may invoke these commands, no agent seat or container is ever given access to the Docker socket, and both commands are refused inside a wall.
They need no running engine, no Mork home and no `mork.toml` change, and never pull images or expose generic container create or remove subcommands.

The transport targets only the local Docker Unix socket over HTTP/1.1 with API version negotiation via `GET /_ping`.
It refuses a non-local `DOCKER_HOST` (only a normalized `unix:///` socket path is accepted), a non-default `DOCKER_CONTEXT`, `DOCKER_TLS_VERIFY` and `DOCKER_CERT_PATH`.
When `DOCKER_HOST` is unset and the `docker` binary is on `PATH`, it inspects the `default` context endpoint to verify it is local and locate rootless sockets, falling back to `/var/run/docker.sock` when empty or when `docker` is absent.

Before upgrading to the hijacked attach stream, the transport inspects `GET /containers/{id}/json` and requires `Tty=false`, `OpenStdin=true` and `StdinOnce=false`.
Live stdout and stderr travel over Docker's 8-byte non-TTY multiplexed frame stream on a cloned Unix socket so raw stdin writes and demultiplexed reads run concurrently without deadlocking.
Detaching closes only the local attach socket without stopping the container, closing container stdin or sending any synthetic exit command, and reconnecting never replays previously sent input.
Because disconnect never closes container stdin, it cannot signal end-of-input for today's EOF-dependent agent turns until a later job-runner cutover defines an explicit finish strategy.

Live `/attach` alone cannot guarantee durable delivery across disconnects.
With `--logs` (or `--since <ts>`, an RFC 3339 time or Unix seconds, which implies `--logs`), `mork container attach` opens the live `/attach` stream first and then fetches retained container output separately via `GET /containers/{id}/logs`.
Output events distinguish retained frames from live traffic and always surface an explicit gap notice (`live_only`, `retained_catch_up` noting possible overlap or log-driver truncation, or `retained_unavailable` when the daemon's log driver returns HTTP 501 or another read error).
With `--json`, events print as newline-delimited JSON objects (`retained`, `gap`, `live`, `detached`, `exit`) on stdout instead of raw stdout and stderr streams.
When host stdin reaches EOF, `mork container attach` stops writing without closing the attach socket so final live frames drain until the container stream ends, then waits via `POST /containers/{id}/wait?condition=not-running` and exits with the container's real exit status.
Pressing Ctrl-C or sending `SIGTERM` detaches cleanly with exit code 0 while leaving the container running with stdin open.
Invalid arguments exit with code 2, and a refused environment, inside-wall invocation, unreachable daemon, incompatible container or transport failure prints a plain error on stderr and exits with code 1.

`mork container smoke [--image <local-image>]` exercises the same reusable transport end to end against a harmless POSIX `/bin/sh` fixture container on a preloaded local image (default `node:24-bookworm-slim`, never pulled), with networking disabled, no host binds and an RAII drop guard that force-removes only the container ID it created.
It verifies attach-before-start startup output, initial and follow-up input, fragmented writes, concurrent I/O, stdout/stderr separation, disconnect without restart or stdin EOF, output while disconnected, live-only gap and retained log catch-up reconnects, continued input, drained final live frames, real exit status and container cleanup.
Run `docs/docker-attach-demo.sh` on a Docker host to verify remote-target refusals, inside-wall refusals, `mork container smoke` and `mork container attach` end to end.

### mork login

`mork login claude <pool>|codex|agy|vibe` starts the CLI's own sign-in in this terminal, on the host and in no wall, whether or not Bubblewrap, Landlock, Docker or a running engine is there.
Each is one fixed command, run as the engine's user with `login-home/` as its home and working folder: `claude --setting-sources "" auth login`, `codex login`, `agy acp --login` or `vibe --setup`.
It gets the walls' `PATH` and `[mork] env`, the terminal's `TERM`, a temporary folder of its own under `login-runs/tmp/` that goes when it ends, and no way to the desktop's session bus.
Nothing else of the shell's environment, of the folder you start it in or of your own CLI settings reaches it.
It exits with the CLI's code, or 128 plus the signal's number when a signal ended the CLI.
A CLI that isn't on that `PATH` exits with code 127 and says so.
A sign-in has no time limit.
End it with Ctrl-C, by closing the terminal or with a `SIGTERM` to `mork login`: the CLI has a second to end by itself, then all it started gets `SIGTERM`, and what is left 5 seconds later `SIGKILL`.
A CLI with a full screen, such as Vibe's setup, may take Ctrl-C as a key of its own.
What the CLI leaves running when it is done ends with it.
The login's lock goes once all of them have ended, also when `mork login` itself was killed; one that you stop with Ctrl-Z keeps it.
When the CLI fails, or you end it before it is done, the shared login stays as it was.
None starts while the shared file it would replace is a symbolic link, which it names.
`<pool>` is a `[pools.<pool>]` entry with `cli = "claude"`; any other name is refused, listing the configured Claude pools.
`logins/claude/<pool>/` under Mork home keeps the pool's `.credentials.json` and `.claude.json`.
The Claude sign-in works in an empty `login-runs/claude/<pool>/` instead, which goes when it ends, with `CLAUDE_CONFIG_DIR` and `CLAUDE_SECURESTORAGE_CONFIG_DIR` set to it: a seat can write in the pool's folder, and Claude would run a program that its files there name.
It reads no user, project or local settings; those that an administrator manages for the whole machine still apply.
When it exits with code 0, Mork puts the two files in the pool's folder; one that left no usable login exits with code 1.
A sign-in to the account another configured Claude pool already holds exits with code 1, naming that pool.
The Claude sign-in holds the lock `logins/claude.<pool>.lock` for its whole run, after waiting for a renewal of that login by Mork, 45 seconds at most; other pools go on meanwhile.
Left open, it puts off Mork's renewal of that pool's login until it ends, and the container seats that need the login wait: end one that you don't finish.
Mork's own renewals and usage reads use the login home too, on the host and in no wall, whether or not Bubblewrap, Landlock or Docker is there.
They too are fixed commands: the renewals of Claude's, Codex's, agy's and Vibe's logins, and the usage reads of Codex, agy and Vibe.
Each gets the walls' `PATH` and `[mork] env`, a temporary folder of its own under `login-runs/tmp/` that goes when it ends, and no way to the desktop's session bus, where the operator's keyring is.
A usage reading is left out when the login was replaced during the read; one saved before stays until the next.
For seat turns, logins and limits reads, Mork sets `HOME` and clears `CLAUDE_CONFIG_DIR`, `CLAUDE_SECURESTORAGE_CONFIG_DIR` and `CODEX_HOME` after applying configured environment values.
A Claude turn's `CLAUDE_SECURESTORAGE_CONFIG_DIR` is then its pool's folder, a Claude sign-in's two folders are set as above, and the `CODEX_HOME` of Mork's own Codex runs is `login-runs/codex/`.
For a personal Google subscription, run `mork login agy`, open the printed sign-in link and paste the code or landing URL into the terminal.
The agy token is stored in `logins/agy/antigravity-oauth-token` under Mork home, which no wall shows.
`mork login agy`, the agy usage read and Mork's renewal for a container's turn each hold the lock `logins/agy/token.lock` for their whole run; the sign-in waits for it, a usage read that finds it taken skips that minute, and a renewal tries again.
Each starts by replacing whatever `login-home/` holds at `.gemini/antigravity-cli/antigravity-oauth-token` with a copy of the shared token, or by removing it when there is none, so a token left there by an earlier run or an older build is discarded, never published.
When agy ends, the copy replaces the shared token only if the run succeeded (the sign-in exited with code 0, or the usage answer parsed; after a renewal, however it exited, new tokens in the copy decide), the copy changed, the shared token is still what the run started from, and the copy is a JSON object with non-empty `access_token` and `refresh_token` strings, both at the top level or both under `token`; the copy is then removed.
A sign-in that exits with code 0 without leaving such a credential exits with code 1 and leaves the shared token unchanged.
When a usage read or a renewal brings another refresh token, `logins/agy/line.json` first notes, in digests, that it follows the one before.
Each agy turn on the host starts with a fresh copy of the shared token in its seat's home, whether agy left a link or a file there; a seat's own renewal stays in its home until its next turn and is never published.
A walled job of another CLI sees `.gemini/antigravity-cli` in its home empty and read-only.
For a Mistral Vibe Pro subscription, run `mork login vibe`, which runs `vibe --setup` with file-mode OIDC (`VIBE_TOKEN_STORE=file`, `VIBE_CLI_OIDC_ENABLED=1`, `VIBE_CLI_OIDC_FLOW=device`), stripped `MISTRAL_API_KEY` and `VIBE_*` overrides, no display, and lock `logins/vibe/token.lock`.
Its shared OIDC bundle lives at `logins/vibe/oidc_tokens.json`, which no wall shows.
While it exists, Mork polls Pro eligibility, explicit PAYG-off status and monthly allowance by running locked `vibe-app-server` (`account/read`) on the host to refresh OIDC tokens and verify tenant identity, then issuing two fixed HTTPS GETs to `api.mistral.ai` (`/v1/billing/subscription` and `/v1/billing/budget`) with redirects disabled.
Each Vibe turn runs isolated walled `vibe-app-server` over stdio JSON-RPC against a private identity-checked copy at `.vibe/oidc_tokens.json` with `.vibe/auth_mechanism.json` pinned to OIDC and `.vibe/.env` removed, asking the open session with `runtime/read` and verifying its session ID, `mistral-5-flash`/`mistral-5-0-flash` model and the picked effort before `turn/start`.
For a container's turn Mork renews the shared login on the host once less than 5 minutes of it are left, before the turn or during it, holding the same lock; the renewal asks for the account and no model, and one that leaves another account, organization or workspace is not kept.
The turn is handed the login without its refresh and access tokens, on the account whose Pro and PAYG-off status Mork verified; a login changed since then ends the turn before it begins, in an error.
A walled job of another CLI sees `.vibe` in its home empty and read-only.
Codex uses `logins/codex/auth.json`.
Mork's own Codex runs work on a copy of it in `login-runs/codex/`, with the `config.toml` of `login-home/.codex/` if there is one, and remove the copy when they end; only a renewal publishes it.
What a stop or a reload of Mork leaves in `login-runs/` is replaced by the next such run, and goes with it.
A Codex or Claude job's wall holds its own CLI's login folder writable, a Claude job's its pool's folder alone, so renewals reach the other seats on it.

### mork

Plain `mork` starts the engine following the usual build pin and opens the dashboard in the system browser.
If the engine is already running on this home, the command opens its dashboard and exits.
If the engine holds the lock and its socket is not listening yet, the command prints `Mork is still starting` and exits with code 1.
The address uses the bridge’s bound port and carries no key.
A browser new to that address prompts you to open the link from `mork web`.
If the bridge or dashboard files are unavailable, Mork prints the reason.

Use `mork --no-browser` to run the engine alone.
A reload also runs without opening a browser tab.
Closing a browser tab leaves Mork running.
Send SIGTERM to stop the engine cleanly.
On another account's Mork (`MORK_ACCESS`), `mork` only opens the running dashboard.

### mork web

`mork web` prints `http://127.0.0.1:<port>/#key=<hex>` on stdout using the existing key from `<home>/web.key`.
While Mork is running, the command reads the dashboard’s bound port from `status`, including the port assigned for `web_port = 0`.
If the dashboard is unavailable, the command reports the reason from `status`.
On another account's Mork (`MORK_ACCESS`), it asks the running engine for the key, and fails when none runs.
Otherwise, when Mork is stopped, the command reads the fixed `web_port` from `mork.toml`.
An unset or zero port in that file is an error while stopped.
The command also exits non-zero with one line on stderr inside a wall, during early startup, or if the key is missing or invalid.
The key must contain exactly 64 ASCII hex digits.

### mork test

Runs the tests of what you touched, in your clone, in a test slot: it waits for one.
Its first argument chooses what: `--run <program> [arguments…]`, `--file <path>…` or `--checks`, each below.
`mork test --help` prints this.

`--run` and `--checks` keep the command's whole output, stdout and stderr together, in a log in your seat's home, `~/mork-test/run.log` or `checks.log`, which the next run of the same form replaces, and print a summary with the log's path.
A leading `--full` (`mork test --full --run …`) passes the whole output through instead, keeping no log, as does a home where the log can't be made, which it says.
A researcher's run takes a project slot and a machine test run, but not its card's slot.

With none of them it is refused, with arguments or none.
It exits with the command's code (0 a pass), 2 when it can't run (no wall, no Mork running, no clone, a suite refused, `--run` with no command, `--file` with no paths or no one-file command), 3 when the slot was lost, 124 when `--run`'s command passed its 10-minute limit, 126 when `--run`'s first word is a file that isn't a program (it says to put the program first), 127 when the command couldn't be started.
With no slot free it says `mork test: waiting for a slot (<why>)` and waits; across a reload, a restart or a new build of Mork it waits for it and asks again, then runs when granted a slot, for `--run`, `--file` and `--checks`.
While Mork is recovering it waits, asking again.
`--run` and `--file` run where you start them: run them from the clone's root.
No form runs anything outside your wall.
The `testing-in-a-slot` skill says which to run when.

Example: `mork test --run npm test -- src/reader.test.js`

### mork test --checks

Runs the project's checks command on your clone as it stands, uncommitted changes and new files included, in a test slot: `mork test --checks`.
Reviewers are refused because candidate checks already passed before their round.
Reviewers use `mork test --run` for proofs and mutation checks.
A plain `checks` command runs from the clone's root via `sh -c` exactly as configured, with no added arguments, no report file and no checks folder; paths given on the command line are ignored, and it says so.
A legacy table `checks = { command, folder }` runs with the gate's `--base` (the branch point of HEAD with `origin/<base>`, or the card's fork) and `--json` report arguments, with its checks folder's checkout mounted read-only in the wall (the folder alone when it is in none).
The engine scans the submitted commits for known secrets when the card reaches checks.
When `[internals] hide` is on, a full card's run also checks the commit messages from that branch point to HEAD against the hide list, as the submission does, and prints each word found with the commits holding it; any hit makes it exit 1 even when the checks pass.
With a plain command and no merge base, the checks still run and the commit-message scan is skipped with a notice.

For a plain command it prints the command, its exit, the summary and log path (unless `--full`), and exits 0 on pass (1 if the hide list hits), 1 on a normal failure and 2 on an exit the gate would hold (126, 127, 129, 130, 131, 137, 143 or configured `infra_exits`).
For a legacy table it prints the checks folder's commit and clean state, the exit, the log's path and the report's findings (nothing is kept), exiting 0 on pass, 1 for findings and 2 for an untrusted run (missing or invalid report, status mismatch, unlocated finding, any other exit) or a checks folder with uncommitted changes, which isn't run.
When the project has no active checks command, the output says so and shows the configured test command verification runs, if any.
In that case it takes no test slot and exits 0 unless the commit-message scan fails.

Example: `mork test --checks`

### mork test --file

Runs the project's one-file command, `test_file` in mork.toml, a shell command the paths are appended to, in a test slot: `mork test --file <path>…`, from the clone's root.
Its output passes through, and it exits with the command's code; nothing is remembered, and verification never uses `test_file`.
A project with no `test_file` refuses it before taking a slot, and says to use `--run`.

Example: `mork test --file app/shared/bills/bill-add-directive.test.js`

### mork test --run

Runs a command of your own in a test slot, never the configured suite: `mork test --run <program> [arguments…]`.
Give the program and each argument as separate words, never the whole command as one quoted string (`"npx jest a.test.js"` is looked up as one program's name and not found), the program directly after `--run`, with no `--` before it; arguments after it pass through unchanged, a `--` among them included.
`{io}` in an argument becomes your seat's `io/` folder, the one `MORK_IO` names.

Its stdin passes through (a heredoc reaches the command), and it exits with the command's code; nothing is remembered: only verification's and the merge queue's passes are.
The command has 10 minutes from its launch, under `--full` too; the wait for a slot doesn't count, and a reconnect or a handover to a new build of Mork doesn't start the time again.
Past the limit it is stopped with everything it started, its slot is freed, and `mork test` prints the output's summary as for a failure, says on stderr that it timed out and exits 124; it is never run again by itself.
A command that exits 124 on its own gets no timeout message.
`--file`, `--checks` and the suite don't have this limit.
Its output goes to the log, and once the command ends it prints, on a failure, what failed (the failed tests with their panics and rustc's errors) and the output's last 30 lines; on a pass its last 5; then `The full log: <path>`.
After a handover to a new build of Mork, the resumed run prints the same.

Example: `mork test --run cargo test -p my-crate --test my_test`

### mork manual

Prints a manual of the running build: `mork manual <name>`, or the names alone.

`mork` is the Mork manual; `index` the API index; `reference` this whole reference; `contract` the reply contract; `foreman`, `builder`, `reviewer` and `researcher` each role's manual.
Every manual is open to every role.
It needs no running mork.

### mork ctl --help

Prints every command's signature; `mork ctl <command> --help` prints one command's signature and its reference.
