# Security Model & Reporting

Mork runs autonomous coding CLIs with interactive permission prompts disabled. Every seat and every project command runs in a rootless Docker container. If Docker or the configured image is unavailable, the work waits or fails. There is no host fallback.

## What a container leaves exposed

- **The internet and the private network.** Mork places no outbound allowlist on a seat's network. Processes can reach services on the host's private address as well as other machines. Mork doesn't block cloud metadata addresses. Keep sensitive services, including those that issue cloud credentials, out of reach before running agents.
- **The turn's token.** Any process in the seat's container can read the turn's access token, or Vibe's identity token, and send it out. This includes a preview, a script left running between turns and a proof another seat wrote. Removing the file doesn't revoke a copy. See [what to do if a token may have leaked](docs/container-agents.md#when-a-token-may-have-leaked).
- **The image and the code you run.** Use a trusted local image and dependencies. Its programs can misreport an account, change a command or falsify a result. Its system settings, including `/etc/claude-code` and `/etc/codex`, can affect the CLI. Keep credentials out of the image. A script running in a seat's container can use that seat's Mork permissions.
- **Build output.** Mork builds itself in a fresh container with outbound access and no host mounts. The host checks the returned files, the reported commit and required glibc versions, then installs code it may run on the host. These checks cannot establish what that code will do. See [build installation](crates/engine/src/builds/mod.rs) and [the build job](crates/engine/src/jobs/container_build.rs).

## Where work runs

Mork checks for [rootless Docker with cgroup 2 and the systemd driver](crates/engine/src/jobs/docker_attach/rootless.rs). Containers share the soft memory limit of `agents.slice`. Each project must set `[projects.<name>.container]` with an image already available locally.

Each seat has its own home and Git clone inside its container. They persist across turns while Docker keeps that container. Mork requests two read-only host mounts, the seat's request directory at `/run/mork` and the Mork binary at `/usr/local/bin/mork`. It mounts neither the Docker socket nor the operator's socket or checkout. The request directory also carries files such as the skills, card attachments and login. See [container creation](crates/engine/src/jobs/docker_attach/owned.rs) and [turn preparation](crates/engine/src/runtime/container_turns.rs).

The builder's container runs the project's install and preview, and whatever the builder runs there. Each commit that Mork verifies has its install, checks and suite run in a separate verification container without a seat or a login, in a clone that no agent wrote to. The commit itself can still change what those commands do. Both kinds have network access. Git makes merge candidates in a separate disposable container with networking disabled.

Mork gives each seat a separate IPv4 bridge network and publishes no Docker ports. A host Mini-Mork checks the caller's container cgroup and relays commands as that seat, including between turns. For new TCP connections through `host_ports` it checks the port against the project's current list and reserved ports. The bridge, configured tunnels and active preview listeners are protected from that relay. Removing a port leaves existing connections open. A card's preview has its own route to the builder's container while the operator has it on.

**Host loopback isolation depends on Docker.** Mork assumes the rootless setting that disables direct host loopback access. It doesn't verify that setting. The relay's checks apply only to connections it forwards. See [callers](crates/engine/src/jobs/mini/callers.rs), [ports](crates/engine/src/jobs/mini/ports.rs) and [service reservations](crates/engine/src/jobs/service_ports.rs).

## Logins and host operations

The host handles sign-in and login renewal for Claude, Codex, agy and Vibe. It also runs the separate usage and billing reads for Codex, agy and Vibe. The host keeps the shared login files and refresh tokens. Mork hands the seat a reduced login under `/run/mork/login` for the turn.

| CLI | What the container receives |
| --- | --- |
| Claude Code | The selected pool's access token and associated metadata. |
| Codex | ChatGPT access and an unsigned identity record with account information. The original identity token stays on the host. |
| Antigravity (`agy`) | Access, token type and expiry. The CLI doesn't report an account for Mork to check before sending the task. |
| Mistral Vibe | The real identity token and account details. Vibe also needs a private copy owned by the image user. Until Mork confirms its removal, no further turn starts in that container. |

See [login selection](crates/engine/src/container_login.rs), [Vibe's reduced login](crates/engine/src/vibe_login.rs) and [cleanup](crates/engine/src/jobs/mini/note.rs). The [container guide](docs/container-agents.md#before-a-real-account) describes the account checks and the limits of the trials.

The host uses Git in Mork's mirrors and the operator's checkout. It never uses an agent's clone as its Git repository. The [checkout code](crates/engine/src/git/checkout.rs) disables hooks and the filesystem monitor for landings and backup pushes, and checks for configuration from the work tree and local filter commands. The operator's global Git configuration is trusted. The host still uses symlink-safe helpers for [proofs left by earlier host reviews](crates/engine/src/runtime/review_proofs.rs).

Forge calls and [door operations](crates/engine/src/door/) run on the host. The door uses its own credentials there, checks requests against `targets.toml`, runs permitted operations directly and refuses unsupported or disallowed requests. Eligible `misc.run` requests require the operator's approval. These limits apply to the door. A process in the container can also make its own network requests.

## Secrets and local access

For projects with checks configured, Mork scans the submitted commits and final diff for known secrets before running checks. It also scans integration candidates when their checks run. Finding folders are checked for known secrets, links and size. Mork doesn't verify the safety of a finding's script. Read it before running it.

Mork masks known secrets in displayed commands and in diagnostics it quotes from a CLI that ended without a result. Login-token digests help mask replaced tokens. Replies and narration are shown as written. Raw output stays in the job folder, normally for three days and longer if the job is still needed. Protect Mork's home and review logs before sharing them. See [masking limits](docs/container-agents.md#before-a-real-account).

The [web bridge](crates/engine/src/web/mod.rs) binds to `127.0.0.1`. WebSocket and image requests require the [bridge key](crates/engine/src/web/key.rs), created with mode `0600`. The bridge checks the [Origin header](crates/engine/src/web/http.rs) when supplied. Protect the sign-in link printed by `mork web`.

`cargo test --locked -p mork-core -p mork-engine` runs the in-memory tests. The `mork-core` tests cover landing, permission, stop, message and quota decisions and the door's rules for reads and approvals, taking the sender and approval as inputs; the `mork-engine` tests cover parsing Bitbucket and GitHub PR approval answers, masking known secrets in CLI labels and details, door responses and patches, and confirming Vibe's session, model and effort. They leave out how the engine identifies who is behind a connection, Docker, Git, forge calls, the database and the browser.
The forge controls what happens between Mork's last read and the actual merge.
The [disposable demos](docs/container-agents.md) describe how to exercise Docker by hand.

## Reporting a Vulnerability

Please report vulnerabilities privately through [GitHub Security Advisories](https://github.com/AndreiIlie/mork/security/advisories/new). Avoid public issues. Include the affected files, reproduction steps and, for container issues, the Docker and kernel versions. Remove secrets from examples and logs.
