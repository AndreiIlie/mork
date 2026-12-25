# Seats in Docker containers: the disposable run

In a project with `[projects.<name>.container]`, each seat of a report card runs in a rootless Docker container of its own.
The [reference](../manuals/reference.md) describes the setting and its behaviour under `### container`.
This page is about trying it: one script runs the whole path on a host you can throw away, with stand-ins for Claude and Codex.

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

- Rootless Docker's default setting that disables host loopback, and internet access.
- No cloud metadata service that containers could reach: Mork doesn't block one, and agents could obtain its credentials.
- `git`, `python3` and a `bwrap` that can make a user namespace.
  Mork makes the card's clone in one on the host.
- An image with Node, glibc 2.35 or newer, `libgcc_s` and a user `node`, already pulled: `docker pull node:24-bookworm-slim`.
- Two `mork` binaries of the commit to try, built on that host or on one with the same or an older glibc.
  The second is for the reload: the same source, built for the commit ID that the run's own repository gives it, always the same one.

The script checks these first, apart from the host loopback setting, internet access and a metadata service, and stops with a remedy when one is missing.
It changes none of them and never pulls an image.

For real work the image and the host both need `claude` and `codex`, each where seats run it, with every Claude pool and Codex signed in on the host: Mork renews the logins there.
The run brings stand-ins for both, on both sides.
An image's own settings in `/etc/claude-code` and `/etc/codex` are its owner's to keep out: Mork doesn't clear them.

## The run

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
| `BASE_IMAGE` | `node:24-bookworm-slim` | The local image the stand-ins are added to |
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
[run.py](container-agents-demo/run.py) sends those lines with `mork ctl`, changes the made-up logins, kills parts of the setup, and compares what Mork saved.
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

## What has been shown, and where

**In the build sandbox** there is no Docker daemon.
The built Mork ran against a stand-in for Docker's API whose containers are ordinary processes of the host, with the kernel's cgroup files and Mork's own sandboxing replaced.
Three scripts of 69, 39 and 48 checks, not kept in the repository, ran there beside this one.

**On a disposable host** the script of commit `c7929e91` passed, unmodified, on 2026-12-25: 128 passed, none failed, none skipped, and all 69 turns ran in containers.
It ran on Ubuntu 26.04.1 with kernel 7.0.0-48, rootless Docker 29.1.3 and `node:24-bookworm-slim`, with `DEMO_RESTART_DOCKER=1`.
The agents were the stand-ins there too, and so were the `claude` and `codex` that renewed logins on the host.
Three runs before it passed too: commit `8fe4bafe`, when containers ran only Claude, commit `71dff73e`, when containers were handed no login, and commit `3174b93d`, when they had no network.
An attempt at `c7929e91` just before it was interrupted from outside after 120 passed checks, and the script was started again from the beginning.
Four earlier runs ended early, and each led to a fix:
- Docker refused its own start time when Mork passed it back to read a container's log.
  Mork now converts it, and the stand-in refuses it too.
- The script's second build was a copy with its commit ID overwritten, and Mork's own check at the reload stopped it.
  The second build is now a real one.
- The script read a warning of Node's together with the result of a network check.
  Results now come from standard output alone.
- After its reload Mork looked for the host's `codex` beside the second build, where the script had put none, so no renewal worked.
  The stand-ins are now beside both builds.

| Behaviour | Build sandbox, stand-in Docker | Disposable host, real Docker |
|---|---|---|
| Two seats, each with its own container, files and Mini-Mork | shown | shown |
| Both containers under one `agents.slice` limited to 16 GiB | only that Mork checks it | shown |
| No limit of a container's own | no | shown |
| Read-only mounts, no host files or sockets inside | only what Mork asks Docker for | shown |
| Requests by root and by the image's user count as the container's seat | one user only | shown |
| A host process is refused on a seat's socket | shown | shown |
| A full card, a look-back and a researcher's `spawn` are refused | shown | shown |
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

## What neither shows

- A real Claude or Codex in a container, a real renewal, or any real account: the stand-ins follow what Claude Code 2.1.354 and Codex 0.177.3 did with made-up tokens and a provider on loopback.
- What a real Codex does with its login: any process in its container can read the access token, copy it and send it out, and a copy works until it ends or is revoked.
- The engine choosing Codex by itself: the script picks it.
- Claude's access refused during a turn, a renewal that fails or that a reload waits for, Mork's read of Codex's usage at the time of a renewal, and a turn refused after its pool was signed in to another account.
- A real database behind `host_ports`, a cloud metadata service, or a LAN that uses 198.18.0.0/15.
- The limit of 256 connections to host ports, two networks that want the same range, or a crash between making a network and its container.
- The slowdown at 16 GiB: the limit is read, never reached.
- A reboot of the host, or systemd stopping the service Mork itself runs in, which may end its Mini-Morks with it.
- Code of two different versions across a reload: the script's second build is the same source under another commit ID.
- Full cards, reviews and look-backs, which such a project refuses.
