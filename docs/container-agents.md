# Seats in Docker containers: the disposable run

In a project with `[projects.<name>.container]`, each seat of a report or full card runs in a rootless Docker container of its own.
The [reference](../manuals/reference.md) describes the setting and its behaviour under `### container`.
This page is about trying it, and about what to know before giving it a real account.
One script runs it on a host you can throw away, in one of three ways: a report card with stand-ins for Claude and Codex, a full card's builder with the same stand-ins, or a report card with the real CLIs, made-up accounts and a stand-in for their providers.
[Before a real account](#before-a-real-account) is for whoever would run it for real, and [the live check](#the-live-check) is the least that shows it with one.

## What the host needs

- Linux with cgroup 2 and systemd, and a user of its own that runs everything below.
- Rootless Docker for that user, on the systemd cgroup driver: `docker info` lists `name=rootless`, cgroup version 2 and driver `systemd`.
- Lingering for that user (`loginctl enable-linger <user>`), or a login that stays open.
- `agents.slice` with the shared limit:

  ```sh
  mkdir -p ~/.config/systemd/user
  printf '[Slice]\nMemoryHigh=16G\n' > ~/.config/systemd/user/agents.slice
  systemctl --user daemon-reload
  ```

- Rootless Docker's default setting that disables host loopback, and internet access for the run with stand-ins.
  The run with the real CLIs needs a host without it.
- No cloud metadata service that containers could reach: Mork doesn't block one, and agents could obtain its credentials.
- `git`, `tar`, `python3` and a `bwrap` that can make a user namespace.
  Mork makes a report card's clone in one on the host.
- An image with Node, glibc 2.35 or newer, `libgcc_s` and a user `node`, already pulled: `docker pull node:24-bookworm-slim`.
  The builder's run needs one with Git too: `docker pull node:24-bookworm`.
- Two `mork` binaries of the commit to try, built on that host or on one with the same or an older glibc.
  The second is for the reload: the same source, built for the commit ID that the run's own repository gives it, always the same one.
  The builder's run doesn't reload and needs the first alone.

The script checks these first, apart from the host loopback setting, the stand-ins' internet access and a metadata service, and stops with a remedy when one is missing.
It changes none of them and never pulls an image.

For real work the image and the host both need `claude` and `codex`, each where seats run it, with every Claude pool and Codex signed in on the host: Mork renews the logins there.
The script puts either stand-ins or the real programs it is given in the image and on the host's side, so its base image needs neither.

## The run with stand-ins

```sh
mkdir -p target/demo
cargo build --release -p mork-app
cp target/release/mork target/demo/mork
MORK_BUILD_COMMIT=15b1fb4358c61595c31e55878cd4f280716bf450 cargo build --release -p mork-app
cp target/release/mork target/demo/mork-other
MORK_BIN=target/demo/mork OTHER_MORK_BIN=target/demo/mork-other DEMO_RESTART_DOCKER=1 docs/container-agents-demo.sh
```

| Variable | Default | Meaning |
|---|---|---|
| `MORK_BIN` | `mork` | The build to try |
| `OTHER_MORK_BIN` | none, required | The second build, which the run reloads to |
| `REAL_CLIS` | unset | A folder with the real `claude` and `codex`: chooses the run [with them](#the-run-with-the-real-clis) |
| `DEMO_BUILDER` | unset | `1` chooses [the builder's run](#the-builders-run) |
| `BASE_IMAGE` | `node:24-bookworm-slim`, or `node:24-bookworm` for the builder's run | The local image the stand-ins are added to |
| `DEMO_RESTART_DOCKER` | unset | `1` also restarts this user's Docker during a turn, unless another container runs there |
| `DOCKER_HOST` | `docker.sock` in `XDG_RUNTIME_DIR` | A local `unix://` socket |

It takes a few minutes.
Each check prints `PASS` or `FAIL` with what it saw, and the last line counts passed, failed and skipped.
A seat that Mork holds behind a red ask ends the run at once, with the ask's words.
The exit code is 1 when a check failed.

**What runs.**
A real Mork, with its own home, configuration, board, repository and logins with made-up tokens in `/tmp/mork-demo.*`.
It starts one report card, whose foreman spawns a researcher.
`claude` and `codex` in their containers are small Node programs, [one](container-agents-demo/claude) speaking Claude's stream format and [one](container-agents-demo/codex) Codex's app-server requests.
Each shows the account of the login it was handed and does what `@demo` lines in its messages say.
[run.py](container-agents-demo/run.py), with the helpers in [common.py](container-agents-demo/common.py), sends those lines with `mork ctl`, changes the made-up logins, kills parts of the setup, and compares what Mork saved.
It also writes the small programs that Mork finds as `claude` and `codex` on the host, which only put new made-up access in their logins.

**What it contacts.**
The containers ask `https://example.com` and `https://www.iana.org` for their front pages.
They also try dummy listeners that run.py opens on free ports of the host: on its loopback, and one on its private address when it has one.
No database, metadata service or provider is contacted, and no real credential is used: every token is made up, and Mork finds no real CLI on the host.

**What it leaves alone.**
It ends only processes and removes only containers and networks of its own folder.

At the end its containers, networks, processes and image are gone.
After a failure the folder stays, with Mork's log, its state, and the home of each container still running, as `left/<id>/home.tar`.
A container that has stopped can't give its files, and the run says so.

## The builder's run

```sh
DEMO_BUILDER=1 MORK_BIN=target/demo/mork docs/container-agents-demo.sh
```

It takes less than a minute, and its host, its stand-ins, its folder and its clean-up are those of the run above.
Nothing in it needs the internet.
The image also gets the folder `/work/demo`, owned by its user, with a made-up dependency that the repository ignores.
The repository brings an install, checks and a suite of its own: shell scripts of a few lines that note in the container's home which commit they ran on.

[builder.py](container-agents-demo/builder.py) takes one full card of two deliverables from its start to the red ask that ends what containers can do for it today:

- A visual card is refused, and the full card gets its one clone in its builder's container, where the project's install runs before the first turn.
- A commit and a change made before the plan's approval hold the request to build back until the builder has put its checkout back.
- `built` with an uncommitted file is sent back, and a clean commit is taken into Mork's own repository, where the script compares it with the container's.
- A researcher gets a clone of its own, with nothing installed in it, and its commit goes nowhere.
- A newer base comes in beside the builder's work, and a second card's container comes and goes.
- The builder's container is removed behind Mork's back, and `resume` makes one with a clone at the last commit taken and the install run again.
- After the last deliverable the checks, the install and the suite run in the builder's clone, on the commit Mork took.
  The suite leaves a file that Git doesn't ignore, so its result counts for nothing and the card goes back to its builder.
- The base moves during the next checks, and the builder is asked to merge it: Mork merges nothing in the clone.
- The merged commit passes, while a message to the builder waits for the suite's end.
  A red ask names that commit and the image's ID, and no review starts, in the container or on the host.
- The card is closed with a commit, a loose file and a handoff in the clone, and the script finds them in the project's records.

The clone's own Git hooks and settings, which the builder plants on the way, would leave a file on the host if Mork ever ran them there, and so would the project's commands.

## The run with the real CLIs

It needs the same host and the same two builds, and also `openssl`.
`REAL_CLIS` names a folder with the Linux programs themselves, not links to them: `claude`, `codex` and, beside it, `codex-code-mode-host`.
npm keeps the last two in `vendor/x86_64-unknown-linux-musl/bin` of the package `@openai/codex-linux-x64`.
The script downloads nothing.

Put everything in place, take the host offline, and start it:

```sh
REAL_CLIS=$HOME/real-clis MORK_BIN=target/demo/mork OTHER_MORK_BIN=target/demo/mork-other docs/container-agents-demo.sh
```

It takes about 13 minutes.
It stops before anything of Mork's runs when the host or a container can open a connection to a provider: `api.anthropic.com`, `platform.claude.com`, `chatgpt.com` or `auth.openai.com`.

**What runs.**
The same real Mork, card and two seats, with the real CLIs both in the containers and on the host, where Mork renews logins and reads Codex's usage through them.
[provider.py](container-agents-demo/provider.py) answers for both providers on the host's loopback, at one port for the containers, which reach it through `host_ports`, and at one for the host, so each request shows where it came from.
The CLIs reach it as a proxy, by `HTTPS_PROXY`, and trust the certificates it makes for the run by `NODE_EXTRA_CA_CERTS` and `SSL_CERT_FILE`.
It forwards nothing.
Its model does what `@demo` lines say, with the CLI's own shell, and it keeps what each request asked for: account, model, effort, and which access it came with.
It is as strict as a provider could be: a refresh token works once, and a renewal ends the account's earlier access at once.
[real.py](container-agents-demo/real.py) signs the made-up accounts in and out, has renewals fail or take long, has access refused, reloads and stops Mork, and compares what the provider saw with what Mork saved.

After a failure `provider.json` in the folder that stays holds all requests.

## What has been shown, and where

**In the build sandbox** there is no Docker daemon.
The built Mork ran against a stand-in for Docker's API whose containers are ordinary processes of the host, with the kernel's cgroup files and Mork's own sandboxing replaced.
Three scripts of 69, 39 and 48 checks, not kept in the repository, ran there beside this one.
The builder's run passes there with all 37 checks, and so do 61 other cases, refusals and faults for the most part, each in a run of its own that isn't kept either.

**On a disposable host** the script of commit `60377c09` passed all three ways, unmodified, on 2026-12-26, on Ubuntu 26.04.1 with kernel 7.0.0-48 and rootless Docker 29.1.3:

- **The builder's run**, on `node:24-bookworm`: 29 passed, none failed, none skipped, and all 43 jobs until the card was closed, turns or not, ran in containers.
  One check showed less than it said: that `built` with an uncommitted file is sent back could pass on an earlier message about another file.
  A copy of the script that waits for the new refusal, and looks for the file, then passed all 29 there with the same builds.
  The script has since changed: it does the same in its own words, and it has an install, checks and a suite, with all that this page says of them.
  In that form it has run in the build sandbox alone.
- **With stand-ins** and `DEMO_RESTART_DOCKER=1`, on `node:24-bookworm-slim`: 128 passed, none failed, none skipped, and all 70 turns ran in containers.
  The `claude` and `codex` that renewed logins on the host were stand-ins too.
- **With the real CLIs**, Claude Code 2.1.354 and Codex 0.177.3, on the same image and with the host taken offline: 75 passed, none failed, none skipped, and all 64 turns ran in containers.
  The accounts were made up and the providers were the script's own.

The script of commit `0ea884a4` passed the last two ways before, with as many checks.
So did that of commit `1c45a5a7`, when three of its checks could pass without showing what they said: the search for tokens in the containers' homes, the look for API keys, and the error of a Codex turn whose login was replaced.
Four runs with stand-ins passed before that: commit `c7929e91`, before the real CLIs ran, commit `8fe4bafe`, when containers ran only Claude, commit `71dff73e`, when containers were handed no login, and commit `3174b93d`, when they had no network.
Four earlier runs ended early, and each led to a fix:
- Docker refused its own start time when Mork passed it back to read a container's log.
  Mork now converts it, and the stand-in refuses it too.
- The script's second build was a copy with its commit ID overwritten, and Mork's own check at the reload stopped it.
  The second build is now a real one.
- The script read a warning of Node's together with the result of a network check.
  Results now come from standard output alone.
- After its reload Mork looked for the host's `codex` beside the second build, where the script had put none, so no renewal worked.
  The stand-ins are now beside both builds.

### A full card's builder

What the list under [The builder's run](#the-builders-run) says was shown in both places, but for the install, the checks, the suite and the base that moves during them, which the build sandbox alone has shown.
Only the disposable host shows the rest with real mounts, with the image's own user as the owner of the clone, and with real containers being lost and removed.

Only the build sandbox shows these:

- `start` refuses each kind of full card that can't run in containers yet, and nothing is made.
- An image without Git, with a repository of its own, with files that the project neither tracks nor ignores, or with a folder of another user ends in an ask that names the cause.
- A clone that was cut short is made again, and Mork restarted during a clone or a capture runs it once.
- A checkout that keeps changing is not captured.
- A container lost during its clone, a capture or the look before a build waits for `resume`.
- A bundle with another ref, another tip, a foreign history, a bad object or too much in it is refused, and so is output that isn't Mork's.
- A failed save holds the container's removal until `retry` or `drop`.
- Codex builds in such a clone too, as a stand-in.
- An install that fails, moves the commit or leaves a file that Git sees is a red ask with its words or the paths, and the next try starts from a clean clone.
  In a container that replaces a lost one, the builder's turns go on beside that ask.
- Findings of the checks and a failed suite go back to the builder.
  The suite's whole log is in its clone, and the host keeps the last 64 MiB of a longer one.
- Checks without a valid report, settings that no container can run them under, and an exit that the project counts as the machine's fault wait behind a red ask, and nothing runs on the host in their place.
- A run that changes a tracked file or moves the commit counts for nothing, like one that leaves a new file.
- A container lost during the install, the checks or the suite, or while the card waits before its review, is one red ask, and `resume` runs again what was lost.
  When the new container is from another image, the checks and the suite run again in it.
- Mork restarted during a run, or away at its end, takes its result once.
  One that went down with every process of the machine, all of them killed at once, waits for `resume`.
- A suite that passed on a tree is remembered for its image alone.
- A known secret in the commit stops the submission before the checks can print it.
- The checks wait for a running turn of the builder.

Git in the project's checkout on the host was tried in the build sandbox too, with a hook and a file-system monitor that leave a file, and a local bare repository as the backup.
Neither ran at a landing, at the backup push after it, at a failed push's retry, or after a crash on either side of the merge, while a second project without the section ran its own, and the backups' own hooks ran.
No container card can land yet, so these were cards on the host that had passed their verification before their project got the section.
`start` was refused, and a landing held, while the checkout's Git config was read from its work tree, included a file of it or named a filter command.

### With stand-ins

| Behaviour | Build sandbox, stand-in Docker | Disposable host, real Docker |
|---|---|---|
| Two seats, each with its own container, files and Mini-Mork | shown | shown |
| Both containers under one `agents.slice` limited to 16 GiB | only that Mork checks it | shown |
| No limit of a container's own | no | shown |
| Read-only mounts, no host files or sockets inside | only what Mork asks Docker for | shown |
| Requests by root and by the image's user count as the container's seat | one user only | shown |
| A host process is refused on a seat's socket | shown | shown |
| A full card of Mork's own project, a look-back and a researcher's `spawn` are refused | shown | shown |
| One request ID in two seats, a lost reply, a changed body | shown | shown |
| A check outlives its turn and a reload, and wakes its seat once | shown | shown |
| Two seats writing at the same time, each record once | shown | shown |
| A turn's login: its fields, read-only, gone after the turn and after Mork was killed during it, no token in Mork's records or Docker's | no | shown |
| New access of the same account reaches two running turns; another account is told once and changes neither | no | shown |
| A login about to end is renewed on the host, before a turn and during one | no | shown |
| A Claude that signs in to another account is never given its task; one that shows none is started again | no | shown |
| A picked Codex starts and resumes a thread with its model and effort, on its handed file alone, without the image's variables or the home's settings | no | shown |
| Codex access with 20 minutes left is renewed on the host and reaches two running turns; another user is told once and changes neither | no | shown |
| A Codex turn whose login was replaced and that ends in an error raises an ask and isn't run again | no | shown |
| A Codex that shows another user is never given its task; one that shows none is asked again; one with only an API key on the host isn't started | no | shown |
| Codex's access refused during a turn raises an ask, and the seat's next turn starts on renewed access | no | shown |
| Messages steer a running Codex turn; its Mini-Mork killed before the thread, after the task and after a message, each is sent once | no | shown |
| A reload to another build, and the refusal of another protocol | shown | shown |
| Main or a Mini-Mork killed during a turn: one launch, each record once | shown | shown |
| Docker starts one process ID only once | no | shown |
| A killed holder, a stopped container: the turn is lost, and waits for `resume` | shown | shown |
| Docker restarted during a turn | shown, by restarting the stand-in | shown |
| Nothing left after `done`, networks included | shown, before containers had networks | shown |
| A network for each container, with no published port and no way between the two seats | no | shown |
| Both seats reach public sites at once, from a script between turns, and after a Docker restart | no | shown |
| A service on the host's private address is reached, one on its loopback outside `host_ports` isn't | no | shown |
| `host_ports` on the container's loopback, with 80 connections open, through a reload, with Main away and after a new Mini-Mork | no | shown |
| A tunnel's port refused though listed; a port taken out refused at once, its open connection kept | no | shown |
| Random kills under load; output waiting at 16 MiB; Docker silent or frozen; each missing prerequisite; crashes at each step of making a container | shown | not in this script |

### With the real CLIs, at a stand-in provider

All of this was shown on the disposable host:

- Both CLIs start, complete and resume turns, asked for the model and effort that Mork recorded, and their usage counts for the right seat and login.
- A message sent during a turn is handled in that turn, by each.
- Turns of both go on through a reload to another build, each command run once.
  A script that a turn left goes on afterwards and wakes its seat once.
- A Codex turn is picked up after its Mini-Mork was killed.
- Both renew on the host, once for two running seats, which get the same new access while their earlier access is refused.
  All 19 renewals came from the host, and none spent a refresh token twice.
- Claude's access refused during a turn: with a renewal due the turn runs again on new access, and with none due its pool closes and the engine gives the seat Codex.
- Codex's access refused during a turn raises an ask, and the next turn starts once the login has been renewed.
- Four failed renewals end in an ask, and `resume` tries again.
  A reload and a stop of Mork wait for a renewal under way.
- Mork's read of Codex's usage and a renewal of its login wait for each other.
- After an account change the running turn finishes on its first account.
  For Claude, its later readings are left out, and a refusal then ends in an ask without another run.
- A CLI whose access is another account's is never given its task.
- No API key was sent, though the image names one for each CLI.
- No token was left in Mork's records, in what Docker tells or in the arguments of processes, apart from one that a command was told to print.
  Mork masked that one in what it showed of the running turn.
  The containers' homes were searched four times after turns of either CLI, before that command, and held none.

The CLIs also asked their providers for things that the stand-in doesn't know, such as settings and event logs, and one on the host asked for `github.com`: none of it was answered.

## What the real CLIs do

Claude Code 2.1.354 and Codex 0.177.3 behave in these ways, which Mork counts on or works around:

- **Claude gives up a renewal when its input ends.**
  It leaves within seconds, even while the provider still answers, and the new tokens are lost with the refresh token already spent.
  Mork keeps its input open until the login file has the new access, for 40 seconds at most: Claude itself waits about 30 for the provider.
  A renewal that the provider refuses quickly therefore still takes those 40 seconds.
- **Codex renews by itself when its access was refused or has less than 5 minutes left, and can answer first.**
  Told to renew then, it does so twice, and one that is ended at its answer loses the second result, and the login with it.
  Mork therefore asks it for its account first, and tells it to renew only when that alone brought no new access.
  Mork's minutely read of the usage is refused with the same access, so it too leaves Codex running until the login file has the new one.
  No turn starts on a login while its renewal runs.
  One gap remains: a reload or a stop of Mork ends a usage read without waiting, unlike a renewal of its own.
  If that read is just renewing a refused or ending login, the new tokens can be lost, and Codex has to be signed in again with `mork login codex`.
  No run has tried this.
- **Codex asks again after 20 seconds without an answer, with the same refresh token.**
  If a provider renews on the first request and answers late, the login can be lost, as it can for Codex used by hand: sign in again.
- **Codex shows the user that its identity token names.**
  In a container that token is Mork's own, so Codex's account is proven by the provider there, and its user isn't.
  A login that the provider doesn't know under that account ends in an ask that says Codex didn't show its account.

## Before a real account

**Any process in a container can take the turn's access token.**
It can read the file, copy the token and send it anywhere: outbound access is open.
Mork removes the file after the turn, and a copy goes on working until it ends or the provider revokes it.
Treat everything that runs there as able to act as that account: what the agents run, what the repository's scripts and packages do, and what the image brings.
What a turn's commands print stays in Mork's job folder as it was printed, and with Codex in those of the seat's later turns too: it tells a resumed thread's past again.
A token that an agent prints is masked in what Mork shows, and not in that folder.

- **The image.**
  Use one whose contents you know, built from a base you trust, and name it by its ID when it must not change.
  Keep `/etc/claude-code` and `/etc/codex` out of it: they are settings of the image's owner that Mork neither clears nor reads, and can change what a CLI does.
  Put no credentials in it.
- **The project.**
  Use a disposable one, with a repository that you would show to anyone.
- **The host.**
  Keep cloud credentials and metadata services out of its reach, and private services too: containers reach the private network.
- **The accounts.**
  Prefer ones that nothing else depends on.

**When a token may have leaked:**

1. Stop the card: `mork ctl done <card>` removes its containers.
2. End the account's sessions at its provider, in the account's own settings.
   Signing in again on the host isn't enough: it doesn't end what was copied.
3. Sign in again with `mork login claude <pool>` or `mork login codex`.
4. Look at the account's use at its provider since the turn began, and discard the image and the repository's clone if you can't tell what took the token.

## The live check

Nobody has run this.
It uses real accounts and their quota.

**First read what the providers allow**, and don't go on until you have decided that this use is within it for your accounts: [Anthropic's page on legal and compliance matters](https://code.claude.com/docs/en/legal-and-compliance), which speaks of who may hold and pass on credentials of Claude subscriptions, and [OpenAI's terms and policies](https://openai.com/policies/).
Mork hands a subscription's access token to a CLI in a container, and only the providers can say whether that is allowed.

Use a disposable project with `[projects.trial.container]` and one card, `trial-1`, that says: "Ask one researcher which operating system its container has, and report the answer."
The image and the host have both CLIs, and `mork login claude <pool>` and `mork login codex` were done on the host.
Never edit, copy or move a real login file for this check.

1. **Start.**
   `mork ctl start trial-1 --mode report --difficulty 2.0`, then, once the researcher is there, `mork ctl pick trial-1/researcher-1 --model <a Codex model> --effort low`.
   `docker ps --filter label=mork.container` shows two containers, and `mork ctl card.show trial-1` both seats.
   If the engine gave the foreman Codex, pick a Claude model for it.
2. **The login file, by the names of its fields.**
   While a turn runs, for the container of its seat:

   ```sh
   names='import json, sys
   def show(v, at):
       for k in v: show(v[k], f"{at}.{k}") if isinstance(v[k], dict) else print(f"{at}.{k}")
   show(json.load(sys.stdin), "")'
   docker exec <container> cat /run/mork/login/.credentials.json | python3 -Ic "$names"
   ```

   It prints names alone: `.claudeAiOauth.accessToken`, others of `.claudeAiOauth`, and `.mork.job`, `.mork.pool` and `.mork.account`, with no `refreshToken`.
   For Codex the file is `auth.json`, and its `.tokens.refresh_token` is there and empty.
   Never print the file itself.
3. **A message during a turn.**
   `mork ctl say trial-1 --to foreman --text "Also say which shell it has."` while the foreman works.
   Its report answers that too, and no further turn was needed for it.
4. **Resume.**
   When both seats are idle, ask each for something that only its earlier turn knows, such as "Repeat your last answer in one word."
   The foreman is asked in `trial-1`, the researcher in `trial-1/researcher-1/dm`.
   Both know it, and `docker ps` shows the same containers.
5. **One renewal.**
   Leave the card open until a login comes due by itself, with less than 5 minutes left, which can take hours, and then send its seat a short message.
   `logs/app.log` in Mork's home says "the login of … was renewed for a container's turn", and the turn runs.
   Then start the same CLI from the host as usual: it is still signed in.
6. **Clean-up.**
   `mork ctl done trial-1`.
   `docker ps -a --filter label=mork.container` and `docker network ls --filter label=mork.container` list nothing of it.

Stop at the first step that goes otherwise, and keep `logs/app.log`: it holds no tokens.

## What only a live account can show

- Whether a renewal ends the access from before at once, or lets it run out.
- Whether OpenAI's services accept the identity token that Mork makes for a container.
- Whether the providers limit or refuse this use.

## What no run shows

- A real database behind `host_ports`, a cloud metadata service, or a LAN that uses 198.18.0.0/15.
- The limit of 256 connections to host ports, two networks that want the same range, or a crash between making a network and its container.
- The slowdown at 16 GiB: the limit is read, never reached.
- A reboot of the host, or systemd stopping the service Mork itself runs in, which may end its Mini-Morks with it.
- Code of two different versions across a reload: the script's second build is the same source under another commit ID.
- A Mork that restarts between a refused Codex turn and the next one: it has forgotten the refusal, so that next turn is refused once more before the login is renewed.
- A full card's review and landing, which don't run in containers yet, and reviews and look-backs, which such a project refuses.
- The checks and the suite of a real project in its image: the script's own are a few lines of shell.
- A real CLI that builds in its container's clone: the builder's run has stand-ins alone.
