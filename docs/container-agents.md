# Seats in Docker containers: the disposable run

In a project with `[projects.<name>.container]`, each seat of a report card or look-back, of a full card and its review, or of a standalone branch or PR review, runs in a rootless Docker container of its own.
The [reference](../manuals/reference.md) describes the setting and its behaviour under `### container`.
This page is about trying it, and about what to know before giving it a real account.
One script runs it on a host you can throw away, in one of eleven ways: a report card with stand-ins for Claude and Codex, a full card from its start to its landing, a full card with a preview, a branch's reviews, pull request reviews, full cards through their pull requests, the look-backs or Mork's builds of itself with the same stand-ins, or a report card with the real CLIs, made-up accounts and a stand-in for their providers: Claude and Codex, agy alone, or Vibe alone.
[Before a real account](#before-a-real-account) is for whoever would run it for real, and [a live trial](#a-live-trial) says what has run with one.
[The live check](#the-live-check) is the least that shows a report card whole, and [a full card's pilot](#a-full-cards-pilot) takes one from its start to its landing.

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
  Mork uses `bwrap` for host-mode cards and reports alone, such as the host project in the real-CLI, builder and look-back runs.
- A local base image with Node, Git, `tar`, glibc 2.35 or newer, `libgcc_s` and a user `node`.
  Use `docker pull node:24-trixie` for the report, builder, preview, branch review, PR review and look-back runs (every container card now needs Git and `/work/<project>`).
  Without CLIs and system certificates this base alone is [no image for live agents](#an-image-for-live-agents).
  The builder's, the PR review's and the look-backs' runs also run that image's Node on the host, which needs `libstdc++6` there.
  For both demos and live agents, use glibc 2.39 or newer to avoid a loader warning on Mork builds with a weak dependency on `GLIBC_2.39`.
  Older compatible images still work, but the warning on stderr can break JSON parsing when combined with stdout.
- Two `mork` binaries of the commit to try, built on that host or on one with the same or an older glibc.
  The second is for the reload: the same source, built for the commit ID that the run's own repository gives it, always the same one.
  The run with the real Vibe needs one build of its own, from such a copy too, as [its section](#the-run-with-the-real-vibe) says.
  The preview's run needs both; the builder's run, the branch review's, the look-backs' and the self-build's need the first alone; the PR review's run needs a third build with a bumped Mini-Mork protocol from a temporary patched copy of the source, as [The PR review's run](#the-pr-reviews-run) says.

The script checks these first, apart from the host loopback setting, the stand-ins' internet access and a metadata service, and stops with a remedy when one is missing.
It changes none of them and never pulls an image.

For real work the image and the host both need `claude`, `codex`, `agy` or `vibe-app-server`, each where seats run it, with every Claude pool, Codex, agy and Vibe signed in on the host: Mork renews the logins there.
One of the four is enough.
The script puts either stand-ins or the real programs it is given in the image and on the host's side, and with the real ones also the certificate they trust, so its base image needs none of them.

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
| `REAL_CLIS` | unset | A folder with the real `claude` and `codex`: chooses the run [with them](#the-run-with-the-real-clis), or the one with agy or Vibe |
| `DEMO_AGY` | unset | `1` chooses [the run with the real agy](#the-run-with-the-real-agy), whose folder `REAL_CLIS` names |
| `DEMO_VIBE` | unset | `1` chooses [the run with the real Vibe](#the-run-with-the-real-vibe), whose programs' folder `REAL_CLIS` names |
| `DEMO_BUILDER` | unset | `1` chooses [the builder's run](#the-builders-run) |
| `DEMO_PREVIEW` | unset | `1` chooses [the preview's run](#the-previews-run) |
| `DEMO_REVIEW` | unset | `1` chooses [the branch review's run](#the-branch-reviews-run) |
| `DEMO_PR` | unset | `1` chooses [the PR review's run](#the-pr-reviews-run) |
| `DEMO_HOSTED` | unset | `1` chooses [the hosted full cards' run](#the-hosted-full-cards-run) |
| `INCOMPAT_MORK_BIN` | none, required for `DEMO_PR=1` | The third build with another Mini-Mork protocol, for the upgrade exception |
| `DEMO_LOOKBACK` | unset | `1` chooses [the look-backs' run](#the-look-backs-run) |
| `DEMO_SELF_BUILD` | unset | `1` chooses [the self-build's run](#the-self-builds-run) |
| `DEMO_SOURCE` | the script's own checkout | The checkout whose last commit the self-build's run builds |
| `BASE_IMAGE` | `node:24-trixie`; none for the self-build's, required | The local image the script builds on |
| `DEMO_RESTART_DOCKER` | unset | `1` also restarts this user's Docker during a turn, a build or the making of a candidate, unless another container runs there |
| `DOCKER_HOST` | `docker.sock` in `XDG_RUNTIME_DIR` | A local `unix://` socket |

It takes a few minutes.
Each check prints `PASS` or `FAIL` with what it saw, and the last line counts passed, failed and skipped.
A seat that Mork holds behind a red ask ends the run at once, with the ask's words.
The exit code is 1 when a check failed.

**What runs.**
A real Mork, with its own home, configuration, board, repository and logins with made-up tokens in `/tmp/mork-demo.*`.
It verifies that a container project listing `copy` files refuses a look-back and a report start, then starts a report card whose foreman spawns initial and late researchers and runs a direct-message seat, each with its own detached container clone at `/work/demo` fixed to the starting commit (no host working clone or automatic install, skills and inputs delivered, scratch and `.git/mork/handoff/` isolated, pinned commit preserved across base advance and container-loss recovery, and cleaned up on `done` and `close`).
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

It takes one or two minutes, and its host, its stand-ins, its folder and its clean-up are those of the run above.
Nothing in it needs the internet.
The image also gets the folder `/work/demo`, owned by its user, with a made-up dependency that the repository ignores.
The repository brings an install, checks and a suite of its own: shell scripts of a few lines that note in the container's home which commit they ran on.

[builder.py](container-agents-demo/builder.py) takes one full card of two deliverables from its start to its landing:

- The full card gets its one clone in its builder's container, where the project's install runs before the first turn.
- A commit and a change made before the plan's approval hold the request to build back until the builder has put its checkout back.
- `built` with an uncommitted file is sent back, and a clean commit is taken into Mork's own repository, where the script compares it with the container's.
- A researcher gets a clone of its own, with nothing installed in it, and its commit goes nowhere.
- A newer base comes in beside the builder's work, and a second card's container comes and goes.
- The builder's container is removed behind Mork's back, and `resume` makes one with a clone at the last commit taken and the install run again.
- After the last deliverable the checks, the install and the suite run in the builder's clone, on the commit Mork took.
  The suite leaves a file that Git doesn't ignore, so its result counts for nothing and the card goes back to its builder.
  The review's first round, asked beside the suite, stays open.
- The builder's Mini-Mork is killed during the next checks, which run once and count once.
  The base moves meanwhile, and the builder is asked to merge it: Mork merges nothing in the clone.
- The merged commit passes the checks and the suite, while a message to the builder waits for the suite's end.
  Mork itself is killed during that suite and started again after its end: the suite ran once and counts once, and no round is asked twice.
  The journal names that commit, the image's ID and the commands.
- Meanwhile the review's foreman is asked for the next round, in a container and clone of its own at that commit, and has two reviewers in others.
- Each reviewer fails the commit with a finding, which is a folder in its clone: one with a script that shows it, one that reading settles.
  Mork is killed again before the first of them ends its turn, and started after it: one launch, and one finding with one number.
  Mork numbers them and puts both in the foreman's clone, and the commit that a reviewer makes goes nowhere.
- The foreman accepts the first after changing its own copy of it, and its verdict comes back.
  It asks that finding's reviewer instead, who completes it under the same number, and then accepts that version and a finding of its own.
  The builder gets these two, as text and as folders, and not the one left out.
- The builder runs the reviewer's script, which fails, corrects its work, and runs it again.
  The next round finds the review's clones made again at the new commit, where that reviewer runs the same script and resolves its finding.
  What Git ignores is still there, and the reviewer's commit, files, hooks and settings are gone.
- The round passes, and the commit lands in the project's checkout.
  It brings Git hooks among its files, and the checkout is set to run them, with a file-system monitor of its own.
  The backup, a bare repository beside it, refuses the first push: a red ask names it, and `action.retry` brings the commit there.
- The builder's clone holds a commit, a loose file and a handoff by then, and the script finds them in the project's records.

- A second project without the section has a card too, whose two seats run on the host with the same stand-in and no wall.
  Its commit brings the same hooks, and its landing and its backup push set them off and the checkout's file-system monitor, as they always did.
- A third full card, started with `--visual` and an attached reference, verifies read-only attachment delivery to the builder, operator-only outline and plan approvals with orchestrator `approve` refused, attachment freeze after outline approval, `brief` withdrawal and reattachment, live `visual --off` and `visual` switches, the updated attachment in the linked review foreman's container, and inherited visual mode on rerun.

The Git hooks and settings that the builder and the reviewer plant in their clones would leave a file on the host if Mork ever ran them there, and so would the project's commands and the hooks that the landed commit brings.
None does, at the refused push and its retry either.
The four candidates of the three cards are each made in a container of their own, and nothing of those is left.

## The preview's run

```sh
DEMO_PREVIEW=1 MORK_BIN=target/demo/mork OTHER_MORK_BIN=target/demo/mork-other docs/container-agents-demo.sh
```

Both builds are those of [the run with stand-ins](#the-run-with-stand-ins), and so are its host, its folder and its clean-up.
It needs no internet and takes one or two minutes.
The page it serves is a small Node server in the scratch repository, which listens on its container's loopback alone and leaves a process in a session of its own.

[preview.py](container-agents-demo/preview.py) takes one full card from its start to its landing, beside another project in containers:

- The card's port passes over those that the other project's `host_ports` lists.
  A preview before the clone is ready, a demo at the brief and a builder that turns the preview on are refused.
- The operator's `preview` answers once the command runs in the builder's container, in its clone.
  A page and a WebSocket come through at the link, and the host listens on 127.0.0.1 alone.
- The page is served while the builder's turn runs, and the builder's restart from its container serves text not committed yet.
  Its `start` and `stop`, and every command of another seat, are refused.
- The card's researcher gets the page at the same number on its own loopback.
- The other project comes to list the port by a change in Settings, and the preview's own project by an edit of `mork.toml` with Mork away.
  Containers made after that, of either project, get nothing on that port, though they listen on it, and neither does the host's side of a wall.
  The script hands that program a listener as a wall does: no seat of the run has a wall.
- A `stop` ends all that the preview started, and a process that the seat left running goes on.
  A service of the host then takes the port: the project that lists it reaches it, the card's researcher doesn't, and a start of the preview is refused without cutting the service's connection.
- The preview runs again by itself after Mork's absence, a reload to the other build and the loss of its Mini-Mork, each time once.
  One that ends by itself stays down, and Mork's log says so.
- Docker loses the builder's container, and the one after it serves the page again, to the researcher too.
- The card is built with its preview on, and `demo` asks the builder for the link and the reminder.
  The linked review's seat gets nothing on the port and can't restart the preview.
- The card lands, and no container, port or process of the preview is left.

## The branch review's run

```sh
DEMO_REVIEW=1 MORK_BIN=target/demo/mork docs/container-agents-demo.sh
```

It takes about a minute, with the image, the stand-ins and the clean-up of the builder's run, and needs no internet either.
Each of the project's commands waits until the script lets it go on, so that it can look into a container before anything there ends.

[review.py](container-agents-demo/review.py) has one branch reviewed again and again:

- A project that lists `copy` files is refused, and nothing is made.
- The branch, merged with a base that moved, is installed, checked and tested in a container that no seat has.
  Its clone is at that commit, it has no login and no mount of a checkout, and what it asks of Mork is refused.
  Its Mini-Mork is killed during the checks and Mork itself during the suite, and each command counts once.
  The container goes with the suite's end, while the round is still open in the foreman's own.
- A reviewer and the foreman fail the round with a finding each.
  Every container goes, and the findings' folders stay on the host through the daily clean-up.
- The corrected branch is reviewed again: checks that change a tracked file, and a container removed behind Mork's back during the suite, each hold the review behind a red ask, and `resume` runs them again in a new container at the same commit.
  The same seats, in new containers and sessions, have their findings as they were written, and the reviewer runs its script on the fix.
- A new commit during that review has a verification container of its own, and the seats keep theirs.
  Its round's new finding is numbered past all the others.
- The last correction passes, every finding is settled, and the clean-up takes their folders.
- The same commit reviewed once more has its checks run again and its suite remembered.
  Once the image's name stands for another image, the suite runs again too.
- In a project without checks, a branch whose suite is remembered gets no container at all.
- `close` during an install leaves nothing.
- A branch that conflicts with the base ends its review with the path and both commits named, and gets no container for the project's commands.
- Without the project's image, a candidate isn't made and a red ask says so.
  `resume` makes it in a new container, whose Git is held meanwhile: it has one read-only folder with Mork's program, the order and the commits, no network and nothing of Mork's in its environment.
  Its process on the host is killed: the container and its folder go, and `resume` makes the candidate again.
  With `DEMO_RESTART_DOCKER=1` Docker is also stopped meanwhile, unless another container runs there: a `resume` without it is refused in words that name Docker, and one after its return goes through.

The host runs nothing for the review, and nothing is left of the containers that made its candidates.
Mork records those as no seat's, so a job of theirs has no `container` and its `wall` is `none`: the run knows it by its command, `container-candidate`, and by `MORK_CANDIDATE_IMAGE` in its environment.

## The PR review's run

Mork fixes its GitHub and Bitbucket addresses in the code, so that no setting can ever send a real token elsewhere.
This run therefore uses three binaries built from a temporary patched copy of the source.
The copy reads `DEMO_GITHUB_API`, `DEMO_GITHUB_GIT_DIR`, `DEMO_BITBUCKET_API` and `DEMO_BITBUCKET_GIT_DIR`, and the third build has `PROTOCOL = 9` in `crates/types/src/mini.rs` as the incompatible one.
[The hosted full cards' run](#the-hosted-full-cards-run) needs the first of them alone.

```sh
mkdir -p target/demo
src="$(mktemp -d)"
git archive HEAD | tar -x -C "$src"
python3 - "$src" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1]) / "crates/engine/src"

def patch(file, *changes):
    text = (root / file).read_text()
    for old, new in changes:
        if text.count(old) != 1:
            sys.exit(f"{file} no longer has once: {old}")
        text = text.replace(old, new)
    (root / file).write_text(text)

def address(kind, variable, real):
    return f'{kind} -> String {{ std::env::var("{variable}").unwrap_or_else(|_| "{real}".to_owned()) }}'

def folder(variable, owner, repo):
    return f'if let Ok(dir) = std::env::var("{variable}") {{ return Ok((format!("{{dir}}/{{{owner}}}/{{{repo}}}.git"), Vec::new())); }}\n    '

patch(
    "github/client.rs",
    ('pub(super) const API: &str = "https://api.github.com/";',
     address("pub(super) fn api()", "DEMO_GITHUB_API", "https://api.github.com/")),
    ('format!("{API}repos/{}/{}{path}", self.owner, self.repo)', 'format!("{}repos/{}/{}{path}", api(), self.owner, self.repo)'),
    ("if !url.starts_with(API) {", "if !url.starts_with(&api()) {"),
    ('format!("{API}user")', 'format!("{}user", api())'),
)
patch(
    "github/threads.rs",
    ("client::{API, failed},", "client::{api, failed},"),
    ('format!("{API}graphql")', 'format!("{}graphql", api())'),
)
github = 'Ok((format!("https://github.com/{owner}/{repo}.git"), crate::git::token_env(&git_header(&token))))'
patch("github/token.rs", (github, folder("DEMO_GITHUB_GIT_DIR", "owner", "repo") + github))
patch(
    "bitbucket/client.rs",
    ('const API_ORIGIN: &str = "https://api.bitbucket.org";',
     address("fn api_origin()", "DEMO_BITBUCKET_API", "https://api.bitbucket.org")),
    ('format!("{API_ORIGIN}{link}")', 'format!("{}{link}", api_origin())'),
    ('format!("{API_ORIGIN}/2.0/repositories/{}/{}{path}", self.workspace, self.slug)',
     'format!("{}/2.0/repositories/{}/{}{path}", api_origin(), self.workspace, self.slug)'),
    ('format!("{API_ORIGIN}/2.0/user")', 'format!("{}/2.0/user", api_origin())'),
)
bitbucket = 'Ok((format!("https://bitbucket.org/{workspace}/{slug}.git"), crate::git::token_env(&token::read()?.git_header())))'
patch("bitbucket/mod.rs", (bitbucket, folder("DEMO_BITBUCKET_GIT_DIR", "workspace", "slug") + bitbucket))
PY
MORK_BUILD_COMMIT="$(git rev-parse HEAD)" CARGO_TARGET_DIR="$PWD/target/demo-pr-target" \
  cargo build --release --manifest-path "$src/Cargo.toml" -p mork-app
cp target/demo-pr-target/release/mork target/demo/mork-pr
MORK_BUILD_COMMIT=15b1fb4358c61595c31e55878cd4f280716bf450 CARGO_TARGET_DIR="$PWD/target/demo-pr-target" \
  cargo build --release --manifest-path "$src/Cargo.toml" -p mork-app
cp target/demo-pr-target/release/mork target/demo/mork-pr-other
python3 - "$src/crates/types/src/mini.rs" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
p.write_text(p.read_text().replace("pub const PROTOCOL: u32 = 8;", "pub const PROTOCOL: u32 = 9;", 1))
PY
MORK_BUILD_COMMIT=f5b21f97ef7f4e43a080ba4deed5d9aad1af48e8 CARGO_TARGET_DIR="$PWD/target/demo-pr-target" \
  cargo build --release --manifest-path "$src/Cargo.toml" -p mork-app
cp target/demo-pr-target/release/mork target/demo/mork-pr-incompat
rm -rf "$src"

DEMO_PR=1 MORK_BIN=target/demo/mork-pr \
  OTHER_MORK_BIN=target/demo/mork-pr-other \
  INCOMPAT_MORK_BIN=target/demo/mork-pr-incompat \
  docs/container-agents-demo.sh
```

It takes one to two minutes, with the image, the stand-ins and the clean-up of the branch review's run, and needs no internet.

[pr.py](container-agents-demo/pr.py) runs a local simulated GitHub REST and GraphQL server backed by bare Git repositories and covers:

- Refusals and exclusions: fork PRs, `copy` projects and unfit `checks` projects are skipped automatically and refused manually; a `lookback` of a `copy` project is refused.
- Automatic base PR review with a moved base merged in: isolated verification container (no agent, no login, `mork ctl` refused, no host checkout mount), parallel suite and round, verification container removed while the round stays open, clean inline comments and a failed-suite comment posted.
- Stopped seat containers: after posting, the foreman and both reviewers stop in Docker with no login and no Mini-Mork while findings stay on the host.
- Colleague thread replies, retry and selective restart: a new commit reads colleague replies on the host before round 2, a tracked-file mutation holds the verification run behind a red ask and `resume` runs in a new container, the foreman and `reviewer-1` restart in their same container IDs while `reviewer-2` stays stopped, `reviewer-1` runs its kept script and resolves thread #1, `reviewer-2` restarts and drops #2, and a clean round posts `No findings.` and stops all three containers again.
- Compatible reload, `rereview` and external removal: reloading to `OTHER_MORK_BIN` preserves all three stopped container IDs; `rereview` reopens an ended host PR review of a hosted full card in containers while the full card stays on the host, imports the open host finding, its proof script and its sibling fixture under `#1` so it can be re-raised and copied into the host builder's clone under `.git/mork/findings/existing/1/`, then resolves `#1` on a follow-up `rereview`; deleting `reviewer-1`'s stopped container with `docker rm -f` recreates it cleanly with a fresh session, its original task and finding #3 on the next commit without a red ask.
- Plain manual `review`, `reword` and `answer`: an untagged non-base PR starts on `review`, a finding hitting `[internals] words` is returned once, refused on post and posted cleanly after `mork ctl reword`, and a second manual `review` restarts its stopped container, reads a colleague reply and answers it with `mork ctl answer`.
- Tagged non-base PR (`origin/release`) and the upgrade exception: `pin`, `reload` and a plain start of `INCOMPAT_MORK_BIN` are refused while a PR review is live; `pin` and `reload` succeed once only stopped completed-PR containers remain, discard those four incompatible containers directly on startup, and recreate fresh protocol-9 containers preserving finding #3, its script and the recreated reviewer's original task on the next commit.
- Manual `review.merge` (approval merging) and external PR closure remove all stopped containers, networks and folders, with nothing run on the host for container reviews: Git makes their candidates in containers of their own.

## The hosted full cards' run

```sh
DEMO_HOSTED=1 MORK_BIN=target/demo/mork-pr docs/container-agents-demo.sh
```

`MORK_BIN` is the first build of [the PR review's run](#the-pr-reviews-run): the block there makes it, and this run needs neither of the other two.
Its image, its stand-ins, its folder and its clean-up are those of the builder's run, and it needs no internet.
[forges.py](container-agents-demo/forges.py) has the simulated Bitbucket and GitHub: servers on the host's loopback whose branches are bare Git repositories in the scratch folder.
Each repository writes down every update of a branch, so that the script can tell what was pushed, and how often.

[hosted.py](container-agents-demo/hosted.py) takes four full cards from their start to a merged PR, one on the host and three in containers:

- On the host, with Bitbucket: somebody replaces the PR's branch by a commit that conflicts, while the card's head holds the base already.
  Once the alarm is acknowledged the builder is asked to merge the PR's head, which its clone has under a name of its own, and `origin/master` stays.
  The merged commit updates the same PR and merges on approval.
- A project with `copy` files and one with checks that no container can run are refused, and nothing is made.
  The first card runs in visual mode, refusing orchestrator `approve` and waiting for operator `approve` on both its outline and its deliverable plan.
- With Bitbucket, a first commit fails its suite and gets a reviewer's finding, and the forge has no branch, push or PR.
  The corrected commit passes.
  Mork is killed once the forge took its push and again once it made the PR, and goes on with both: one push and one PR, at the commit that passed the checks, the suite and the review.
- Nothing merges that PR before the operator approves it.
  The base moves first, so the approved head merged with it is checked in a verification container without a login, a forge token or a checkout of the host's.
  The builder answers a message meanwhile.
  Docker loses that container, and the card waits behind a red ask.
  With the project's section taken out, `resume` is held again and the host runs nothing in its place.
  With it back, a new container has the same commit.
  Its pass pushes nothing, and the approved head merges.
- A second card there gets two pushes from somebody else.
  The first merges without a conflict: acknowledging it publishes nothing, its merge fails the suite in a verification container, the builder reads that suite's whole log in its own container, and with the builder's fix the next one passes there and updates the same PR.
  Docker loses the idle builder's container during that first run, and the next one gets the project's install while the run goes on.
  The PR's own review, which the outside push starts, fails its suite and has a finding: the builder has that log and that finding's folder in its container too.
  An approval given to the outside commit doesn't count for the merge that is published, and the operator is asked again.
  The second push conflicts, and goes as it did on the host.
  Docker loses the idle builder's container after the request to merge that commit, and the next one's clone has it again.
- With GitHub, and shorter: Mork is killed before the forge made the PR, and then makes one.
  The project merges by hand, so an approval merges nothing.
  An outside push is verified and published as on Bitbucket.
  Another is under verification, and the builder in a turn, when the PR is merged by hand: the card lands, and both end.
- At the end no container, network or clone is left.
  For the cards in containers the host ran nothing: Git made their candidates in containers of their own.
  Each commit that Mork pushed was pushed once, after its review passed.

The host's card comes first for a reason: a Mork from before `96bea253` leaves its builder without that request, so the run stops there.

## The look-backs' run

```sh
DEMO_LOOKBACK=1 MORK_BIN=target/demo/mork docs/container-agents-demo.sh
```

Its host, its stand-ins, its folder and its clean-up are those of the runs above, and it needs no internet.
One more project runs its seats on the host, with the same stand-in, and another lists `copy` files.
The landings, the failed tools and the quota stances that the look-backs read are made up in the scratch folder.

[lookback.py](container-agents-demo/lookback.py) covers:

- A look-back of the project with `copy` files is refused, and nothing is made.
- Deep Sweep, started by command: the foreman, its researchers and its direct-message seat each have a detached clone at the commit it started on, and the same read-only `lookback.json`.
  The host has no clone, port, clone job or install of it.
- A proposal that cites three files of 800 KiB is filed with their names, while a text or a task given in a file or on standard input still arrives.
- A newer base, a late researcher, a killed Mork and a container lost behind its back change neither the commit nor the inputs.
- With 5,001 optional files the look-back's own input stays and the seat is told what was left out.
  While that input is missing or over 256 MiB no turn starts, the seat's status says which file and what to do, and `resume` goes on once it is right again.
- `done` records the commit that was read, not the newer base.
- A scheduled Pulse starts by its threshold and reads from the last landing of more than a week ago, with the ended cards and the failed tools since.
  An open question holds its end, and it records itself once that is answered.
- Dream reads the operator's words on the card that landed.
  Its foreman edits the project's memory and deletes lessons at once, in its turns, between them and after `report-ready`, and a script it left running is refused while its container stays live past manual `done` or automatic completion.
  Its researcher and its foreman's direct-message seat are refused both.
- A look-back of the project on the host has its clone, its port and its inputs there, as before.
- An auto Dream starts by the spare quota of the pools its own foreman can run on: agy's lowers the bar on the host and in containers, and starts the host's, Claude's starts the one in containers, and the project with `copy` files neither starts nor holds the others back.
- After the daily clean-up no clone, inputs or container folder of a look-back is left.

## The self-build's run

```sh
docker build -t mork-build:1 - <<'EOF'
FROM rust:1.97-trixie AS rust
FROM node:24-trixie
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=rust /usr/local/rustup /usr/local/rustup
ENV CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
RUN chmod -R a+rwX /usr/local/cargo
EOF
DEMO_SELF_BUILD=1 BASE_IMAGE=mork-build:1 MORK_BIN=target/demo/mork docs/container-agents-demo.sh
```

When Mork's own project has the section, Mork builds itself in a new container for each release, as the [reference](../manuals/reference.md) says under `### build`.
This run shows that, on the host of the runs above, with an image that has Rust and a C compiler beside Node.
Build `MORK_BIN` from a commit, not from a changed checkout.
`DEMO_SOURCE` names the checkout whose last commit the last scene builds: this one unless it is set.
That scene needs the internet for crates.io and npm.

In [selfbuild.py](container-agents-demo/selfbuild.py) Mork's own project is first a small crate.
[Its linker](container-agents-demo/selfbuild/cc.sh) puts out the real Mork under the ID of the commit that is built, so each build takes seconds, and what is installed, pinned and reloaded to is a real Mork.

- A build by hand and one of a new commit on the base run in containers, with web pages and without, and are installed and pinned.
- A build's container has no mount, port, login, socket or variable of the host's, and two builds of one commit are apart.
- A build with a compile error, a link among its web pages, a glibc newer than the host's or an image that isn't there fails, and so does one whose container dies while its results come out.
  None installs anything or moves the pin or the shortcut.
- A build whose client is killed or that is stopped leaves nothing, one goes on while Mork is killed and started again, and one that ends without Mork is installed at its next start.
  With `DEMO_RESTART_DOCKER=1` Docker is also stopped during one, unless another container runs there.
- A full card of Mork's own project lands, and its landing owes a build in a container.
  Its seat is refused `build`, `pin` and `reload`.
- The section is removed before another card lands: the commit lands, its build is refused, and neither the look at the base nor a restart builds it on the host.
  With the section back a retry builds it in a container.
- `mork build` works so with no Mork running.
- The real source is built cold, and the program that comes of it starts on the host.

After each of these no container, network or folder of a build is left.

## The run with the real CLIs

It needs the same host and the same two builds, and also `openssl`.
`REAL_CLIS` names a folder with the Linux programs themselves, not links to them: `claude`, `codex` and, beside it, `codex-code-mode-host`.
npm keeps the last two in `vendor/x86_64-unknown-linux-musl/bin` of the package `@openai/codex-linux-x64`.
The script downloads nothing.

Put everything in place, take the host offline, and start it:

```sh
REAL_CLIS=$HOME/real-clis MORK_BIN=target/demo/mork OTHER_MORK_BIN=target/demo/mork-other docs/container-agents-demo.sh
```

It takes about half an hour, 10 minutes of which are one wait that Mork cuts off.
It stops before anything of Mork's runs when the host or a container can open a connection to a provider: `api.anthropic.com`, `platform.claude.com`, `chatgpt.com` or `auth.openai.com`.

**What runs.**
The same real Mork, card and two seats, with the real CLIs both in the containers and on the host, where Mork renews logins and reads Codex's usage through them.
A second project without containers has a card too, whose two seats run on the host itself, without a wall, on the same logins.
[provider.py](container-agents-demo/provider.py) answers for both providers on the host's loopback, at one port for the containers, which reach it through `host_ports`, and at one for the host, so each request shows where it came from.
The CLIs reach it as a proxy, by `HTTPS_PROXY`.
In the containers they trust the certificate made for the run through the image's system bundle, which the script puts it in; Claude's `NODE_EXTRA_CA_CERTS` names that same file.
On the host `NODE_EXTRA_CA_CERTS` and `SSL_CERT_FILE` name it, so that the host's own bundle stays as it is.
It forwards nothing.
Its model does what `@demo` lines say, with the CLI's own shell, and it keeps what each request asked for: account, model, effort, and which access it came with.
It is as strict as a provider could be: a refresh token works once, and a renewal ends the account's earlier access at once.
[real.py](container-agents-demo/real.py) signs the made-up accounts in and out, has renewals fail or take long, has access refused, reloads and stops Mork, and compares what the provider saw with what Mork saved.

After a failure `provider.json` in the folder that stays holds all requests.

## The run with the real agy

```sh
REAL_CLIS=$HOME/real-agy DEMO_AGY=1 MORK_BIN=target/demo/mork docs/container-agents-demo.sh
```

It needs the host of the run above, taken offline, `openssl`, and a folder with the Linux program `agy` itself; it needs no second build.
agy is the only CLI on the host and in the image, and the only priced pool is `agy gemini`.
It takes about 15 minutes, most of them spent waiting: Mork starts no agy turn on less than 6 minutes of access and agy stops with 5 left, so each turn that its access cuts short takes a minute and a half, and the one that is cut twice takes over 7.

[google.py](container-agents-demo/google.py) answers for Google as [provider.py](container-agents-demo/provider.py) does for the others, and forwards nothing.
Its model has no memory: it does the first command that the conversation doesn't show as done.
A command that ran twice would therefore show a conversation that was lost.
The image names an API key in its environment and an API key's provider in agy's settings.

[agy.py](container-agents-demo/agy.py) has one report card with a foreman and two researchers, and a second card for the end:

- The engine chooses Gemini for all three, each turn runs on the recorded model and effort, and its usage is recorded under them, for a Gemini model and for a third-party one.
  The conversation goes on through changes of the model, a message waits for the next turn, and the operator's style and Mork's skills reach agy.
- The handed login has access and nothing to renew it with, and the container can't change it.
- Access with 20 minutes left is renewed on the host, with the refresh token kept and with it replaced.
  A refused renewal lets the turn start on what is left; with 3 minutes left the seat is held until `resume`.
- Access ends during a turn, after either kind of renewal: one new turn goes on in the same conversation, isn't sent the request again, and doesn't repeat the finished command.
- A reply that was there before a late command woke agy again counts, though the access had ended by then.
- A turn that went on and was cut again with nothing done holds the seat, and `resume` finishes it.
- Without the record of the refresh tokens' line, or after another sign-in without an email, the seat is held with its turn still owed; a message changes nothing and `resume` goes on.
- After a sign-in under another email the seat is held and never gets that access; signed in under the first one again, a message is enough.
- Without a login, with one whose tokens are at the top level, and without `agy` in the container, no task is sent and the ask says why.
- No token is left in the containers between turns, none is in Mork's home outside its logins, no request had an API key, and every renewal came from the host.
- `done`, and `close` during a turn, leave nothing in Docker.

## The run with the real Vibe

Mork fixes the address of Mistral's billing in its code too, and trusts no certificate of the script's there.
This run therefore uses a build from a temporary patched copy of the source, whose billing reads go to `DEMO_MISTRAL_API`, over plain HTTP on this host.
Everything else of it is as released: the client itself reaches the stand-in through the proxy that Mork's settings name.

```sh
python3 -m venv ~/real-vibe && ~/real-vibe/bin/pip install mistral-vibe==3.2.9
docker build -t mork-demo-vibe:3.2.9 -f docs/container-agents-demo/vibe.Dockerfile docs/container-agents-demo

mkdir -p target/demo
src="$(mktemp -d)"
git archive HEAD | tar -x -C "$src"
python3 - "$src/crates/engine/src/vibe_billing.rs" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
text, old = p.read_text(), "fetch_from(API_BASE, "
if text.count(old) != 1:
    sys.exit(f"vibe_billing.rs no longer has once: {old}")
new = 'fetch_from(&std::env::var("DEMO_MISTRAL_API").unwrap_or_else(|_| API_BASE.to_owned()), '
p.write_text(text.replace(old, new))
PY
MORK_BUILD_COMMIT="$(git rev-parse HEAD)" CARGO_TARGET_DIR="$PWD/target/demo-vibe-target" \
  cargo build --release --manifest-path "$src/Cargo.toml" -p mork-app
cp target/demo-vibe-target/release/mork target/demo/mork-vibe
rm -rf "$src"

REAL_CLIS=$HOME/real-vibe/bin DEMO_VIBE=1 DEMO_RESTART_DOCKER=1 MORK_BIN=target/demo/mork-vibe docs/container-agents-demo.sh
```

The first two commands and the build need the internet; then take the host offline, as for the runs above.
Vibe is the only CLI on the host and in the image, and the only priced pool is `vibe`.
The image names an API key in its environment and in `~/.vibe/.env`, and another state folder.

[mistral.py](container-agents-demo/mistral.py) answers for Mistral as [google.py](container-agents-demo/google.py) does for Google: it signs identity tokens, renews them, answers the billing reads, and forwards nothing.

[vibe.py](container-agents-demo/vibe.py) has one report card with a foreman and a researcher, and a second card for the end:

- The engine chooses Vibe for both, each turn runs on Mistral 5 Flash at max for the account's organization and workspace, and its usage is recorded.
  A picked turn goes on in the same conversation, a message reaches a running turn, and the operator's style and Mork's skills reach Vibe.
- The handed login has the identity token alone, the container can't change it, and Vibe's copy is readable by its user only.
- A login with 3 minutes left is renewed on the host before a turn; one that is due during a turn is renewed there, and the turn goes on with it.
  After 4 refused renewals the seat is held until `resume`.
- With another workspace than the sign-in's, a plan that isn't Pro, PAYG turned on, billing that can't be read or a spent month, no turn starts.
- A quota refused during a turn ends it, and nothing else is asked instead.
  So does refused access when the host can't renew the login; once the host has handed a newer one, the turn goes on with that.
  Another account's sign-in never reaches a running turn, and no turn begins on an account before its billing was read.
  A conversation that goes on with another account is on the chosen model and effort before it gets its task.
- The holder of a turn is killed, its container is killed by Docker, and with `DEMO_RESTART_DOCKER=1` Docker is restarted: each time the copy of the login is gone before any other turn runs there.
- When the copy can't be removed, no turn starts in that container, of Vibe or of Claude, and the ask says why.
  `resume` goes on once the folder is right, or in a new container after `docker rm`.
- No token is left in the containers between turns, none is in Mork's home outside its logins, no request had an API key, and every renewal came from the host.
- `done`, and `close` during a turn, leave nothing in Docker.

## What has been shown, and where

**In the build sandbox** there is no Docker daemon.
The built Mork ran against a stand-in for Docker's API whose containers are ordinary processes of the host, with the kernel's cgroup files and Mork's own sandboxing replaced.
Three scripts of 69, 39 and 48 checks, not kept in the repository, ran there beside this one.
At `b867f47a`, 124 other cases passed there, mostly refusals and faults.
At `1538f328`, the builder's run passed all 64 checks twice, and 31 targeted cases passed all 126 checks.
An earlier simulation exposed a race when the landing removed the foreman's container before the script read its log.
The script now checks the foreman's resolution in the journal.

**On a disposable host** the unmodified script at `1538f328` passed all three ways on 2026-12-26, on Ubuntu 26.04.1 with kernel 7.0.0-48 and rootless Docker 29.1.3.

- **With stand-ins** and `DEMO_RESTART_DOCKER=1`, 135 checks passed on `node:24-bookworm-slim`, with no failures or skips.
  All 69 turns ran in containers.
  The `claude` and `codex` that renewed logins on the host were stand-ins too.
- **With the real CLIs**, Claude Code 2.1.354 and Codex 0.177.3, 106 checks passed on the same image with the host offline, with no failures or skips.
  All 81 turns of the report card in the container project ran in containers.
  The accounts were made up and the providers were the script's own.
- **The builder's run** passed all 64 checks twice in a row on `node:24-bookworm`, with no failures or skips.
  All turns of the three cards in the container project ran in containers, 51 in the first run and 49 in the second.
  The cards had 103 jobs in the first run and 100 in the second.
  In each run the host ran only the four Git jobs that made the candidates.
  The commit that was checked, tested and reviewed is the one that landed and reached the backup.

[The pilot's image](#the-image) was built there earlier, at commit `65dd1cd8`, from `node:24-bookworm-slim` with the same two CLIs, and its two checks exited with 0.
The pilot's project, settings and card went from their start to the backup in the build sandbox alone, with stand-ins, without `mork init` and the `docker` commands.

Six runs ended early or with failures, and each led to a fix:
- Docker refused its own start time when Mork passed it back to read a container's log.
  Mork now converts it, and the stand-in refuses it too.
- The script's second build was a copy with its commit ID overwritten, and Mork's own check at the reload stopped it.
  The second build is now a real one.
- The script read a warning of Node's together with the result of a network check.
  Results now come from standard output alone.
- After its reload Mork looked for the host's `codex` beside the second build, where the script had put none, so no renewal worked.
  The stand-ins are now beside both builds.
- The script stumbled over a button's command while it looked for a turn's, and started a card before Mork had seen a new sign-in, so 6 checks of commit `8ae2a6e0` failed.
  It now reads past the buttons, and tries the start again until Mork has seen it.
- The script counted the start of the turn before with those of the turn whose CLI shows no account, so 1 check of commit `e4beef64` failed.
  It now waits until every seat is idle, and finds the turn by the step it did.

### A full card's builder

What the list under [The builder's run](#the-builders-run) says was shown in both places.
Only the disposable host shows it with real mounts, with the image's own user as the owner of the clone, and with real containers being lost and removed.

Only the build sandbox shows these:

- `start` refuses each kind of full card that can't run in containers yet, and nothing is made.
- An image without Git, with a repository of its own, with files that the project neither tracks nor ignores, or with a folder of another user ends in an ask that names the cause.
- A clone interrupted just after creating an empty `.git` is made again, while an image that brings an empty `.git` is refused.
  Mork restarted during a clone or a capture runs it once.
- A checkout that keeps changing is not captured.
- A container lost during its clone, a capture or the look before a build waits for `resume`.
- A bundle with another ref, another tip, a foreign history, a bad object or too much in it is refused, and so is output that isn't Mork's.
- A failed save holds the container's removal until `retry` or `drop`.
- If a closed card starts again as a report during the builder's closing turn, the original run keeps its handoff files, uncaptured commits and uncommitted changes.
- Codex builds in such a clone too, as a stand-in.
- An install that fails, moves the commit or leaves a file that Git sees is a red ask with its words or the paths, and the next try starts from a clean clone.
  In a container that replaces a lost one, the builder's turns go on beside that ask.
- Findings of the checks and a failed suite go back to the builder.
  The suite's whole log is in its clone, and the host keeps the last 64 MiB of a longer one.
- Checks without a valid report, settings that no container can run them under, and an exit that the project counts as the machine's fault wait behind a red ask, and nothing runs on the host in their place.
- A run that changes a tracked file or moves the commit counts for nothing, like one that leaves a new file.
- A container lost during the install, the checks, the suite or the review is one red ask, and `resume` runs again what was lost.
  Even when Mork first learns of the loss from the job's exit file after a restart, `resume --agent` alone repeats the lost clone, install, checks or suite once.
  When the new container is from another image, the checks and the suite run again in it before the card lands.
- Mork restarted during an install or the checks takes their result once, as it does the suite's.
  One that went down with every process of the machine, all of them killed at once, waits for `resume`.
- A suite that passed on a tree is remembered for its image alone.
- A known secret in the commit stops the submission before the checks can print it.
- The checks wait for a running turn of the builder.
- A round that is replaced before it was asked is asked for the newer commit alone, and a new round on the same commit has its clone made again like any other.
- After a base that moved, the review's clone shows the round before as it would be on the new base, so that comparing the two gives the card's own change alone.
- A failed round and a failed suite reach the builder in one request.
- A review clone whose repository is broken beyond reading is made again.
  Files that can't be cleaned away hold the seat behind an ask that names them, and the round goes on without it.
- Mork restarted while a review clone is made, or away at its end, has it once, and a container that dies meanwhile is one red ask.
- A foreman whose container can't be made or is lost before its round is asked, and a reviewer whose container is lost during a turn or between two, wait for `resume`, which makes a clone at the latest round's commit.
- A foreman that was stopped, or whose turn failed, is started again by the next round.
- A finding's folder that lacks something, is too large, holds a link or a secret that Mork knows goes back with the reply, everything wrong with it named, and nothing of either is recorded.
- A verdict that accepts a settled finding, or one its author revised after the foreman's turn began, comes back too, and the correction starts with the author's latest version.
- Findings are taken once though a Mini-Mork or the link in the container is killed while they are on their way, or Mork while it keeps them.
  A turn that loses its container then is lost, and nothing of it is recorded.
- A stopped turn, and a verdict on a round that is over, bring nothing out: the folders wait in the clone for the seat's next verdict.
- A host that can't keep a finding, or no longer has it whole, is a red ask before anything goes on, and nobody's reply is blamed.
- Links and files that a seat puts in place of Mork's own folders of findings are replaced, and none is followed.
- A reviewer, a foreman and a builder whose container was replaced have their findings again, and a review's folders go from the host with the first daily clean-up after it ended.
- A card closed during a round leaves no container, and nothing of its review's clones is kept.

Two more things about Git in the project's checkout on the host were tried in the build sandbox alone:

- A Mork that crashed on either side of a landing's merge finished the landing and its backup once, and no hook and no file-system monitor of the checkout ran.
  That was a card on the host that had passed its verification before its project got the section.
- `start` was refused, and a landing held, while the checkout's Git config was read from its work tree, included a file of it or named a filter command.

### A full card's preview

Nothing of [the preview's run](#the-previews-run) has been shown on real Docker yet.
In the build sandbox it ran against another stand-in for Docker's API, not kept in the repository, whose containers are ordinary processes with folders and a loopback address of their own.
There 52 of its 53 checks passed.
The one that failed looks for a single listener on the preview's port, and can't pass there: the host and the containers share one network, so it also saw the page's own server.
For the same reason that run says nothing of a real container's network, mounts, users or cgroup, by which Mork knows a container's own processes.

Another script there passed its 15 checks: 100 requests at once, a command and a restart with 200 idle connections open, six restarts at once, a start against a stop, and 52 restarts in a row that each left one preview.
The run found that the guard of a preview's command could end before a process that Node had left in a session of its own.
The guard now waits until a process with more than one thread has ended whole.

### A branch's review

**On a disposable host** [its run](#the-branch-reviews-run) passed all 45 checks twice in a row at `9fc0a169`, again after PR reviews were added at `0f6a7835`, at `9e0d167b`, and again at `2d3e7d54` on 2026-12-27, with no failures or skips, on Ubuntu 26.04.1 with kernel 7.0.0-48, rootless Docker 29.1.3 and `node:24-trixie`.
In each run the host ran only the Git jobs that made the candidates, of 67 jobs in all, and no container, network, image or folder was left.
The builder's run passed its 64 checks there too at `f64c3d16`, `0f6a7835`, `9e0d167b` and `2d3e7d54` (98 jobs, all 48 builder-card turns in containers, only the 4 Git candidate jobs on the host), with unmodified release binaries.

Only the build sandbox shows these, without Docker or with a stand-in that refuses to make a container:

- A branch review is refused, and nothing is made, when no container can run the project's checks, and while a review of the branch that began on the host is live.
  Once that one is ended, the next runs in containers.
- `lookback` was refused with nothing made, as it was in every project with containers until look-backs ran in them.
- Docker that can't name the image, or can't make the container, holds the review behind a red ask.
  `resume` tries again, and `close` leaves nothing.
- In a clone made for verification alone, an install, checks or a suite that fail give their results, a file that Git doesn't track is no fault, and a changed tracked file or a moved commit is.

### A pull request's review

**On the same disposable host** [its run](#the-pr-reviews-run) passed all 61 checks on 2026-12-27 at `2d3e7d54`, with no failures or skips, using three temporary patched release binaries built with the command block above against the local simulated GitHub server and stand-in CLIs.
Of all 89 `demo` PR review jobs, the host ran only the Git jobs that made the candidates; no container, network, Mini-Mork, image or container folder was left, and `clones/pr-legacy-1` kept only its retained host proof files `.git/mork/proofs/round-1/1-check.sh` and `wanted`.
Standalone probes on the same host also passed: at `9e0d167b`, a completed host `review.merge` reloaded with containers and reopened contained when its destination branch moved (5 checks); at `2d3e7d54`, a 65 MiB failed verification suite log kept both markers and all 68,157,468 bytes after container removal, two host runs at the same head ran failing checks twice while keeping one review, and a PR review with an open finding whose suite exited 127 ran both checks and suite on a replacement image after `resume` before simulated approval and merge (5 checks).

Not shown in that run: a real forge (GitHub or Bitbucket), Bitbucket's PR endpoints (a simulated Bitbucket answers them in [the hosted full cards' run](#hosted-full-cards)), `stop` during a verification run, and slot contention between verification containers.

At `f91f4e62` and `d5ebbac7` it passed again on 2026-12-28, 59 checks each time with no failures or skips, reloads to both other builds included.
The two checks fewer are its refusals of a full card of Mork's own project and of one on a hosted forge: both may start since.

### Hosted full cards

**On a disposable host** of the same kind, taken offline, [their run](#the-hosted-full-cards-run) passed all 54 checks twice in a row on 2026-12-28 at `d5ebbac7`, with no failures or skips, in 98 and 95 seconds, on Ubuntu 26.04.1 with kernel 7.0.0-48, rootless Docker 29.1.3 and `node:24-trixie`.
The binary was the first build of the PR review's block, made in a Cargo target folder that no other commit had used.
In each run all 55 turns of the cards in containers ran there, and for those cards the host ran only the Git jobs that make candidates.
Each of the 8 commits that Mork pushed was pushed once, after its review had passed.
No container, network, volume, Mini-Mork or clone was left.

On the same commit and host the builder's run passed its 64 checks and the branch review's run its 45, both with unpatched release builds, and the PR review's run its 59.

The same script ran once with a build of `d1ad8e91`, from before these cards could start, and stopped where it was expected to.
The host card's PR had got a conflicting push from outside while the card's head held the base: once the alarm was acknowledged, nobody was asked for anything and the card stayed at `build`.
1 check passed and 2 failed there.
Later builds ask the builder to merge the PR's head, on the host and in containers alike.

At `f91f4e62` it had passed twice in a row too, with 50 checks.
The 4 added since are those of the PR's own review and of the builder's lost containers.

Four earlier runs failed.
Three of them by the script's own fault:

- At `067f0e94`, 47 checks passed and 1 failed.
  The script counted the host card's suites with those of the commit it asked about.
  That run also showed a fault of Mork's that no check looked for: after a suite failed in a verification container, the builder was given the log's path on the host, which its container doesn't have.
  Mork now puts that log in the card's `work/` folder, whose copy the builder's next turn gets, and the script reads it there.
- At `66bf5114`, 49 checks passed and 1 failed.
  The script looked for a new verification container before Mork had cleared the record of the lost one.
  It now waits for that first.
- At `d528b5d0`, 38 checks passed and 1 failed, after a run there that passed all 54.
  The script removed the builder's container while a turn ran in it, and sent `resume` 4 ms before Mork knew that the container was gone, so Mork asked for another `resume`.
  The script now waits for the end of that turn.

One by a fault of Mork's, at `5083ac4a`, with 22 checks passed and 2 failed:

- Mork was killed while a Mini-Mork removed a container for it.
  The next Mork asked for the same removal, but that Mini-Mork ended once it was done and didn't answer, so the removal was held for good.
  Mork now asks a second time, of a new Mini-Mork.

Not shown: that second try.
Whether a restart meets a removal under way is a matter of milliseconds, and the script doesn't force it.
At `d528b5d0` one removal was cut by a restart and then finished, but its records don't say which try did it, and in the runs at `d5ebbac7` none was cut.
The script replaces a builder's container only while the builder is idle, and has no check of one lost during its turn.

Not shown either: a real forge or a real CLI, Bitbucket's lists of more than one page, and a merge that Bitbucket accepts (202) and finishes later.
The simulated forges answer as Mork's code expects of the real ones, so a wrong expectation there wouldn't show.

### The look-backs

**On the same disposable host**, taken offline, [their run](#the-look-backs-run) passed all 59 checks on 2026-12-27 at `31dba82d`, with no failures or skips, in 1 minute and 1 second, on Ubuntu 26.04.1 with kernel 7.0.0-48, rootless Docker 29.1.3 and `node:24-trixie`.
Its binary was built at `306c0afe`, from which only the demo scripts, manuals, docs and a comment differ.
No container, network or volume was left.

The first run, at `306c0afe`, passed 27 checks and stopped in the scheduled Pulse by the script's own fault: it answered the open question with a plain message, which doesn't close one, and the Pulse went on waiting.
The script now names the question in its answer.

The run with stand-ins passed its 154 checks at `306c0afe` too, with `DEMO_RESTART_DOCKER=1` and all 78 turns of its first card in containers.

### Mork's builds of itself

**On the same disposable host**, with 6 processors, 5.8 GiB of memory, 6 GiB of swap and glibc 2.43, [its run](#the-self-builds-run) passed all 40 checks on 2026-12-27 at `42d9c9be`, with `DEMO_RESTART_DOCKER=1`, no failures or skips and nobody helping it, in 3 minutes and 49 seconds.
The image was the one built with the commands above.
Mork's real source at that commit, with its web pages, took 88 seconds from an empty container to the installed build.
The installed program started on that host, named its commit and answered as a Mork of its own.
No container or network of a build was left.
That was before the branch and PR reviews in containers were merged into the same code, and it hasn't run since.

The first run, at `c814788b`, failed in two places, both the script's own:
- It paused the program that reads a build's results and waited for `docker kill` before it let that go on, while Docker waited for the reader.
  It now lets the reader go on as soon as the container is dead.
- Its small project didn't ignore the image's `node_modules`, so the full card's clone was refused.

A copy of that script with the second fault corrected then ran without the scenes of failed and cut builds, and passed its 22 checks: the real source took 86 seconds there.

The builder's run passed its 64 checks at `c814788b` too, and the run with stand-ins its 134.

Not shown in any run:
- That weak glibc versions alone don't refuse a build: that host has every version that the program names, weak ones among them.
- A host that lacks another library of the program's, or an instruction its processor would need: Mork checks neither before it installs a build.
- A registry that is down or slow during a build: the build fails or takes longer, and nobody retries it but the operator or an orchestrator.
- Real CLIs in a card of Mork's own project.

### With stand-ins

| Behaviour | Build sandbox, stand-in Docker | Disposable host, real Docker |
|---|---|---|
| Two seats, each with its own container, files and Mini-Mork | shown | shown |
| Both containers under one `agents.slice` limited to 16 GiB | only that Mork checks it | shown |
| No limit of a container's own | no | shown |
| Read-only mounts, no host files or sockets inside | only what Mork asks Docker for | shown |
| Requests by root and by the image's user count as the container's seat | one user only | shown |
| A host process is refused on a seat's socket | shown | shown |
| A look-back, which every such project refused then, and a researcher's `spawn` are refused | shown | shown |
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
| A CLI that ends without a result after new access and a reload: its last words are in the seat's error, its access masked | no | shown |
| The models offered to both seats are Claude's and Codex's, as a pick takes them, with `wall = "none"` for the host too | no | shown |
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
  None of the last run's 29 renewals spent a refresh token twice, and the 26 whose sender the script looks at all came from the host.
- Claude's access refused during a turn: with a renewal due the turn runs again on new access, and with none due its pool closes and the engine gives the seat Codex.
- Codex's access refused during a turn raises an ask, and the next turn starts once the login has been renewed.
- Four failed renewals end in an ask, and `resume` tries again.
  A reload and a stop of Mork wait for a renewal under way.
- A failed renewal of Codex's login leaves its file as it was, and the next try has the waiting turn start.
- Mork's read of Codex's usage and a renewal of its login wait for each other.
- While a turn of Codex on the host is silent and its access refused, a seat in a container waits and nothing is renewed.
  A reload and a stop each cut a usage read then, and the login file stayed as it was.
  The seat went on after a single renewal each time: by the host's turn at its next request, and by Mork once that turn was stopped.
- After 10 minutes of such a wait the seat is held, and its ask names the seat on the host.
  A reload that cut a usage read during the wait began the 10 minutes again.
  Once the host's turn had renewed, `resume` had it go on.
- After an account change the running turn finishes on its first account.
  For Claude, its later readings are left out, and a refusal then ends in an ask without another run.
- A CLI whose access is another account's is never given its task.
- No API key was sent, though the image names one for each CLI.
- No token was left in Mork's records, in what Docker tells or in the arguments of processes, apart from one that a command was told to print.
  Mork masked that one in what it showed of the turn: while it ran, after new access, another account and a reload, and after its end and a new start of Mork, in a container and on the host.
  The containers' homes were searched four times after turns of either CLI, before that command, and held none.
- A Claude killed in the middle of a command: its last words are in the seat's error, with its replaced access masked, in a container and on the host.
- The models offered to seats in containers and on the host are of the CLIs that a pick takes there.
- With the certificate in the image's system bundle both checks of [the image](#an-image-for-live-agents) pass, and without a bundle both fail.

The CLIs also asked their providers for things that the stand-in doesn't know, such as settings and event logs, and one on the host asked for `github.com`: none of it was answered.

### With the real agy, at a stand-in for Google

**On the same disposable host**, offline and with made-up accounts, [its run](#the-run-with-the-real-agy) passed all 79 checks on 2026-12-30 with agy 1.6.6 on `node:24-trixie`, with no failures or skips.
Mork was built at `7f3229bc` and the script was that of `6206b32c`.
Everything in the run's list was shown, and all 15 renewals came from the host.

The other runs passed there with the same build of Mork, each by itself and with no failures or skips:

| Run | Checks passed |
|---|---|
| With stand-ins and `DEMO_RESTART_DOCKER=1` | 154 |
| With Claude Code 2.1.358 and Codex 0.177.3 | 106 |
| The PR reviews, with stand-ins | 60 |
| The look-backs, with stand-ins | 59 |

The full card's builder, its preview, a branch's reviews, the hosted full cards and Mork's builds of itself weren't run again.

Five earlier runs of it ended early or with a failure, each by a fault of the script's own.
The look-backs' first run had one failure, "Resource temporarily unavailable", while other runs were busy on the host, and it didn't come back when they ran alone.

### With the real Vibe, at a stand-in for Mistral

**On the same disposable host**, offline and with made-up accounts, [its run](#the-run-with-the-real-vibe) passed all 91 checks on 2026-12-30 with Vibe 3.2.9 and `DEMO_RESTART_DOCKER=1`, on the image of its own Dockerfile, with no failures or skips.
Mork was built at `9fba2d61`, with the patched billing address, and the script was that of `4735f342`.
Everything in the run's list was shown, and all 8 renewals came from the host.

The other runs passed there too, with no failures or skips, on earlier builds of the same change:

| Run | Mork built at | Checks passed |
|---|---|---|
| With stand-ins and `DEMO_RESTART_DOCKER=1` | `003a778c` | 154 |
| With agy 1.6.6 | `003a778c` | 79 |
| With Claude Code 2.1.358 and Codex 0.177.3 | `003a778c` | 106 |
| The PR reviews, with stand-ins and the script of `70b26a39` | `003a778c` | 60 |

What changed in Mork after `003a778c` concerns Vibe's turns and the removal of its login's copy, and ran in the run with Vibe alone.
The look-backs, the full card's builder, its preview, a branch's reviews, the hosted full cards and Mork's builds of itself weren't run again.

Five earlier runs with Vibe had failures.
They showed three faults of Mork's, since put right: a message during a turn was given twice, a copy of the login that was left behind couldn't be confirmed as removed, and a conversation resumed on another account lost its model.
The other failures were the script's own.

No real account was used: how long Mistral's identity tokens last, how it words a real refusal for quota, and turns on a real subscription are still to be seen.

## What the real CLIs do

Claude Code 2.1.354 and Codex 0.177.3 behave in these ways, which Mork counts on or works around:

- **Claude gives up a renewal when its input ends.**
  It leaves within seconds, even while the provider still answers, and the new tokens are lost with the refresh token already spent.
  Mork keeps its input open until the login file has the new access, for 40 seconds at most: Claude itself waits about 30 for the provider.
  A renewal that the provider refuses quickly therefore still takes those 40 seconds.
- **Codex renews by itself when its access was refused or has less than 5 minutes left, and can answer first.**
  Told to renew then, it does so twice, and one that is ended at its answer loses the second result, and the login with it.
  Mork therefore asks it for its account first, and tells it to renew only when that alone brought no new access.
- **Codex has no lock against two renewals at once.**
  Both send the same refresh token, and the later one is refused: a turn that loses this way ends with "Please log out and sign in again", though the login file is fine.
  So one side at a time renews the login.
  While a turn runs Codex on the host itself, its own Codex does, at its next request; while none runs, Mork does.
  A seat in a container that needs the login meanwhile waits for that turn's next request or its end, 10 minutes at most, and is then held behind a red ask that names the seat on the host.
  Two turns of Codex on the host can still renew at the same moment, as they always could.
- **Codex renews nothing when it is told to do so at an address where nobody answers.**
  Mork's minutely read of the usage gets such an address, `CODEX_REFRESH_TOKEN_URL_OVERRIDE`, as Codex in a container does.
  A reload, a stop or a crash of Mork can therefore end that read at any moment, and the login stays whole.
  When the read finds the login refused or ending, Mork renews it afterwards, in a run of its own that a reload and a stop wait for.
- **Codex asks again after 20 seconds without an answer, with the same refresh token.**
  If a provider renews on the first request and answers late, the login can be lost, as it can for Codex used by hand: sign in again.
- **Codex shows the user that its identity token names.**
  In a container that token is Mork's own, so Codex's account is proven by the provider there, and its user isn't.
  A login that the provider doesn't know under that account ends in an ask that says Codex didn't show its account.

agy 1.6.6 behaves in these ways, tried at the stand-in alone:

- **agy renews by itself once 5 minutes of its access are left, and without a refresh token it stops there.**
  It says `oauth2: token expired and refresh token is not set` when it next asks its model, and keeps the conversation with all that was done.
  Mork goes on in that conversation, in a new turn.
- **agy reads its login once.**
  A file put in its place during a turn changes nothing for that turn.
- **`agy usage --json` renews an ended login and asks no model.**
  It can end with an error after it has stored the new tokens, so Mork goes by the file.
- **A failed result of a resumed conversation can repeat the reply of the turn before.**
  Mork takes a reply beside that error only when the turn itself had just finished with one.
- **agy waits for a command it left running, and asks its model once more when that ends**, after its reply too.
- **A settings file in its home that names an API key's provider can't be undone from the command line.**
  Mork writes an empty one before each turn.
- **agy reads a user's plugins and skills only when Google turns that on for the account.**
  Without it a container's agy works without the operator's output style and Mork's skills, as on the host.

Vibe 3.2.9 behaves in these ways, tried at the stand-in alone:

- **Vibe reads its login only from a regular file of its own user's.**
  It refuses a link, and a file handed in from the host is another user's there, so Mork makes a private copy for the length of the turn.
  It goes on with what it has read until 30 seconds before that ends, and then reads the file again, as it does when Mistral refuses its access.
- **Vibe signs its requests with the identity token.**
  It wants the access token filled in, and never sends it: Mork hands it a word in its place.
- **The answer that opens a session leaves out its model and effort, and one that finds a cached model list never announces them.**
  Mork waits until the session is ready and asks it with `runtime/read`.
  It sends the task only once the answer names the ones it wants, and ends the turn if none does within 30 seconds.
- **A resumed session loses its model and effort when Vibe has no list of the account's models yet, as after a change of account.**
  It names its default model first, then the session's own model at a lower effort, and would ask Mistral for that.
  Mork asks once more for the ones it wants, for that session alone, and reads what it runs again before the task.
- **A message during a turn is read when `turn/started` comes again and names it, or one after it.**
  The answer to `turn/steer` says only that Vibe took it in, and `turn/steered` never came, even when asked for.
- **Vibe stops 30 seconds before its access ends, and without a refresh token it asks for a new sign-in.**
- **`account/read` renews a login that is marked as ended, and asks no model.**
  Mork marks a copy so on the host, and keeps the result only when it is still the same account's, in the same organization and workspace.

## Before a real account

**Any process in a container can take the turn's access token.**
With Vibe that is the account's identity token.
What else Mistral accepts it for, such as making an API key, isn't known: find out before a Vibe seat gets a real account.
It can read the file, copy the token and send it anywhere: outbound access is open.
Mork removes the file after the turn, and a copy goes on working until it ends or the provider revokes it.
Treat everything that runs there as able to act as that account: what the agents run, what the repository's scripts and packages do, and what the image brings.
What a turn's commands print stays in Mork's job folder as it was printed, normally for three days and longer while something still needs a file from that job, and with Codex in those of the seat's later turns too: it tells a resumed thread's past again.

**A review finding's script runs in other seats' containers.**
A reviewer writes it, and the foreman and the builder that fixes the finding run it as themselves, each in its own container, where its own access token can be read.
Mork checks what it carries between them for secrets it knows, for links and for size, never for what a script does, and runs none itself.
The seats are told to read such a script first.

**What Mork masks, and what it doesn't.**
In a turn's steps Mork shows its commands, never their output, and masks the logins' tokens and the other secrets it knows in them.
It masks them too in what it quotes when a CLI ends without a result: its error output and its last lines, which go into the seat's error and its red ask.
An agent's replies and narration are shown as written.
Beside a turn's output Mork keeps a digest of each login token that it knew while the turn ran, from which the token can't be read.
With these a replaced token stays masked when the turn is read again: after a renewal, a change of account or a reload.
Three things stay open:
- A turn that ran on a Mork from before this has no digests.
- When a turn's output ends in the middle of a line, `logs/app.log` quotes the start of that line, with only the secrets masked that Mork knows at that moment.
- Other secrets have no digests, such as a forge's token or a value of a copied file: a short one could be guessed from its digest.
  Once such a value is changed, an old command can show the earlier one.

- **The image.**
  Use one whose contents you know, built from a base you trust, and name it by its ID when it must not change.
  Keep `/etc/claude-code` and `/etc/codex` out of it: they are settings of the image's owner that Mork neither clears nor reads, and can change what a CLI does.
  Put no credentials in it.
  It needs [more than the script's base image](#an-image-for-live-agents).
- **The project.**
  Use a disposable one, with a repository that you would show to anyone.
- **The host.**
  Keep cloud credentials and metadata services out of its reach, and private services too: containers reach the private network.
- **The accounts.**
  Prefer ones that nothing else depends on.

### An image for live agents

Beside what the reference asks of an image, one that runs agents with a real account needs a working bundle of system certificates.
Codex trusts what that bundle holds: without one its first request ends in "workspace routing discovery failed", which doesn't name the cause.
Install `ca-certificates` to provide that bundle on Debian's slim images.

```dockerfile
FROM node:24-trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/*
COPY claude codex codex-code-mode-host /usr/local/bin/
RUN install -d -o node /work/<project>
USER node
WORKDIR /home/node
```

The three programs are the Linux ones themselves, as [for the run with the real CLIs](#the-run-with-the-real-clis).
Put `agy` beside them for its seats, or alone: an image with agy as its only CLI is enough.
Vibe needs Python and is installed instead, for its seats or alone: `mork image build` does it for a recipe with `[clis.vibe]`, on a base with Python 3.12 or newer and `uv`, as `mork manual reference` says under `mork image`.
In a Dockerfile of your own, do it as [the demo's own image](container-agents-demo/vibe.Dockerfile) does.
The host needs Vibe too, to sign in and renew the login: `uv tool install mistral-vibe==<version>`, with the image's version.

Check the image before you use it:

```sh
docker run --rm <image> test -s /etc/ssl/certs/ca-certificates.crt && echo "the bundle is there"
docker run --rm <image> codex doctor --network-only
```

The first looks for the file where Debian keeps it.
The second needs no login, and asks whether Codex reaches its provider from there.
Exit code 0 says that it does over HTTPS, and no more.
Without a login the check of the WebSocket that Codex prefers is refused with `401 Unauthorized`, which it shows as a warning and "degraded", still with exit code 0.
Whether that connection works for a signed-in account only a real turn shows.
It exits with 1 whenever it doesn't, so a failure isn't always the bundle's: a proxy, a firewall or DNS fails it too.
Its detail tells them apart: "TLS handshake or certificate validation failed" speaks of the certificates, "connect failed" of the way there.
Node brings certificates of its own, so a request by Node shows nothing about the bundle.

An image that keeps its certificates elsewhere, or adds a company's own authority, is as good if the CLIs find them there.
Mork doesn't check any of this.
Never turn certificate checks off instead: whoever sits between then reads the access token.

### When a token may have leaked


1. Stop the card: `mork ctl done <card>` removes its containers.
2. End the account's sessions at its provider, in the account's own settings.
   Signing in again on the host isn't enough: it doesn't end what was copied.
3. Sign in again with `mork login claude <pool>`, `mork login codex`, `mork login agy` or `mork login vibe`.
4. Look at the account's use at its provider since the turn began, and discard the image and the repository's clone if you can't tell what took the token.

## A live trial

On 2026-12-26 two separate report cards ran with live accounts, at commit `22ac27b5`, in an isolated trial: a service user of its own, rootless Docker 29.1.3, cgroup 2 with systemd, and `agents.slice` at `MemoryHigh=16G`.
The [live image](#an-image-for-live-agents) used `node:24-bookworm-slim` for that trial, with Claude Code 2.1.354 and Codex 0.177.3.
Before `ca-certificates` was added, it had no `/etc/ssl/certs/ca-certificates.crt`, and Codex's `account/read` failed with "workspace routing discovery failed".
The offline runs had set `SSL_CERT_FILE` and so never used the system's bundle.

- On the first card a Claude foreman and a Claude researcher ran in containers of their own.
  The report completed with Opus 5.6, and a follow-up on Sonnet 5.6.
- On the second a Codex report completed on `gpt-6.3-astra` at low effort, and so did a resumed Codex turn.
  OpenAI accepted the identity token that Mork makes.
- `/run/mork/login` was absent between Claude's turns.
  After `done` on the second card no container and no network with the label `mork.container` was left.

It didn't show one card with both CLIs, the fields of a live login file, a message during a turn, what a resumed seat remembered or whether it kept its container, a login that ends or is renewed, what was billed, or any provider's approval.

## The live check

Nobody has run the whole of this: the trial above covers parts of it.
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
   Leave the card open until a login comes due by itself, Claude's with less than 5 minutes left and Codex's with less than 30, which can take hours, and then send its seat a short message.
   `logs/app.log` in Mork's home says "the login of … was renewed", and the turn runs.
   For Codex let no turn run it on the host meanwhile: its own Codex would renew the login, and nothing would say so.
   Then start the same CLI from the host as usual: it is still signed in.
6. **Clean-up.**
   `mork ctl done trial-1`.
   `docker ps -a --filter label=mork.container` and `docker network ls --filter label=mork.container` list nothing of it.

Stop at the first step that goes otherwise, and keep `logs/app.log`.
Tokens are masked there, but for [one case](#before-a-real-account): the start of an unfinished line can show one that was replaced before, so look through the file before you hand it on.

## A full card's pilot

This takes one small full card through its whole life with real accounts: planning, build, checks and suite, review, one correction, landing and backup.
Nobody has run it.
The builder's run above shows each of these steps with stand-ins, so the pilot would be the first to show real CLIs building and reviewing in a clone of their container's.
It uses more quota than the live check: at least three seats, and the builder in several sessions.

### Settle first

- What [the live check](#the-live-check) says about the providers, and all of [before a real account](#before-a-real-account): any script that runs in a seat's container can read that turn's access token, a reviewer's finding in the builder's container among them.
- That the live check has passed on this host, at least its steps 1, 2 and 6.
- Which Mork runs it.
  Use one of its own, under a user of its own with its own Docker, as in [the live trial](#a-live-trial), and all of [what the host needs](#what-the-host-needs) but the script's base image.
  In a Mork that already runs other work, a reload to this build is refused while a container of an older build exists, so end those cards first.
  Once this build has opened Mork's state, no older build opens it again.

What such a project can't have: `copy` files.
If it is Mork's own project, its image must also be able to [build Mork](#the-self-builds-run).

### The image

Put the Linux programs `claude`, `codex` and `codex-code-mode-host` beside this Dockerfile:

```dockerfile
FROM node:24-trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/*
COPY claude codex codex-code-mode-host /usr/local/bin/
RUN install -d -o node /work/pilot
USER node
WORKDIR /home/node
```

```sh
docker build -t pilot-agents:1 .
docker run --rm pilot-agents:1 sh -ec '
  test -s /etc/ssl/certs/ca-certificates.crt
  test -O /work/pilot && test -w "$HOME"
  for tool in git tar claude codex; do "$tool" --version; done'
docker run --rm pilot-agents:1 codex doctor --network-only
```

The second command prints four versions and exits with 0, and the third says whether Codex reaches its provider over HTTPS.
That one warns about the WebSocket and calls itself degraded, since it has no login: [what it does and doesn't show](#an-image-for-live-agents).
The folder is named after the project, and its user owns it.
A real project's image also has that project's tools, since its checks and suite run there.

### The project

Its install, checks and suite are part of the repository, because the host's files aren't in the container.
Everything they write must be ignored by Git: a file that isn't voids the result.

```sh
git init -b main ~/pilot && cd ~/pilot && mkdir tools
echo 'node_modules/' > .gitignore
echo '{"name":"pilot","version":"1.0.0","private":true}' > package.json
echo '{"name":"pilot","version":"1.0.0","lockfileVersion":3,"requires":true,"packages":{"":{"name":"pilot","version":"1.0.0"}}}' > package-lock.json
cat > greet.js <<'END'
exports.greet = (name) => `Hello, ${name}!`
END
cat > greet.test.js <<'END'
const test = require('node:test')
const assert = require('node:assert')
const { greet } = require('./greet.js')

test('greets by name', () => assert.strictEqual(greet('Ada'), 'Hello, Ada!'))
END
cat > tools/checks.js <<'END'
// Plain checks run as written with no added arguments: exit 0 passes, any ordinary non-zero exit fails.
const { execFileSync, spawnSync } = require('node:child_process')
if (process.argv.length > 2) {
  console.error('Expected no arguments, got:', process.argv.slice(2).join(' '))
  process.exit(1)
}
const files = execFileSync('git', ['ls-files', '*.js'], { encoding: 'utf8' }).split('\n').filter(Boolean)
let failed = false
for (const file of files) {
  const run = spawnSync(process.execPath, ['--check', file], { encoding: 'utf8' })
  if (run.status !== 0) {
    console.error(`${file}: ${run.stderr.trim()}`)
    failed = true
  }
}
process.exit(failed ? 1 : 0)
END
git add -A && git commit -m 'Start'
git init --bare ~/pilot-backup.git
git remote add backup ~/pilot-backup.git
mork init ~/pilot --name pilot --prefix pilot --test 'node --test' --image pilot-agents:1
```

`mork init` registers the project, writes its `[projects.pilot.container]` section with `pilot-agents:1`, sets `install = "npm ci"` and `domains = ["registry.npmjs.org"]`, and makes its board.
It never pulls or checks Docker; container seats need rootless Docker, `agents.slice`, and `claude`, `codex`, `agy` or `vibe-app-server` signed in on the host and present in the image.
Then add `checks` and `forge = { kind = "local", backup = "backup" }` to its section in `mork.toml`, keeping the container section `init` wrote, with your user's name in the paths:

```toml
[projects.pilot]
repo = "/home/<user>/pilot"
base = "main"
install = "npm ci"
checks = "node tools/checks.js"
test = "node --test"
domains = ["registry.npmjs.org"]
board = { kind = "markdown", path = "<the path that init wrote>" }
forge = { kind = "local", backup = "backup" }

[projects.pilot.container]
image = "pilot-agents:1"
```

- `checks` names no path of the host's.
- The Git config of `~/pilot` names no filter command and includes no file of its work tree: `git -C ~/pilot config --list --show-origin --local` shows it.
- Mork lands the card in `~/pilot`.
  Leave it on `main` with a clean tree, and expect none of its hooks to run there.

Leave the sentence about spaces out of the card on purpose: step 5 uses it.

```sh
mork ctl card.create pilot 'Say goodbye' 'Add farewell(name) to greet.js, exported like greet, which returns "Goodbye, <name>!". Test it in greet.test.js. One deliverable is enough.'
```

### The run

`mork status` shows where the card stands and how many asks are open, and Mork's window shows their words.
Stop at the first step that goes otherwise, as [below](#when-something-goes-wrong).

1. **Start.**
   `mork ctl start pilot-1 --difficulty 2.0`.
   This lists each container with its seat, here the builder's alone:

   ```sh
   docker ps --filter label=mork.container --format '{{.Names}} {{.Label "mork.agent"}}'
   ```

   `docker exec <container> git -C /work/pilot status -sb` shows the card's branch and nothing else, and `clones/` in Mork's home has no `pilot-1`.
2. **Outline.**
   Answer the builder's questions in the window or with `mork ctl say pilot-1 --to builder --text '…'`.
   Once it offers its outline, read it and `mork ctl approve pilot-1`.
   It then plans and builds in one more session, without another approval.
3. **A stop of Mork during a turn.**
   While the builder works, end Mork's main process with `kill <its process ID>`, leaving its `mork mini` processes alone, and start it again.
   The same turn goes on, and `docker ps` shows the same container.
4. **Checks and suite.**
   They run once the builder has ended its build, on the commit Mork took.

   ```sh
   mork ctl history.journal pilot-1 200 --kinds checks.result,suite.result
   docker image inspect --format '{{.Id}}' pilot-agents:1
   ```

   Both results name one commit (`head`), that image's ID and the command of `mork.toml`.
5. **Review and one correction.**
   The review is a card of its own, which `mork status` names, and its foreman gets a container beside the suite; its reviewers get theirs as it tasks them.
   A change this small may well pass, so ask for a finding as soon as the review card is there:

   ```sh
   mork ctl say <review card> --to foreman --text 'I also want spaces around the name removed: farewell(" Ada ") must return "Goodbye, Ada!". Have a reviewer raise this in round 1 as a finding with an index.sh that shows it, and accept it.'
   ```

   The round fails, and `mork ctl findings pilot-1 --full` shows the finding with its number and author.
   `docker exec <the builder's container> ls /work/pilot/.git/mork/findings/existing` shows that number, and the builder's next commit corrects it.
   If the first round has passed before your message arrived, the pilot has shown no correction: say so in your notes, or run a second card.
6. **The second round.**
   Checks and suite run again on the new commit.
   The review's containers are the same ones, `docker exec <the reviewer's container> git -C /work/pilot rev-parse HEAD` is the new commit, and the finding's own reviewer resolves it.
7. **Landing and backup.**
   A passed round and suite land the card without a further question.

   ```sh
   git -C ~/pilot log -1 --format=%H main
   git -C ~/pilot-backup.git log -1 --format=%H main
   ```

   Both are the `head` of the last `suite.result`.
   `docker ps -a --filter label=mork.container` and `docker network ls --filter label=mork.container` list nothing of the card, once the seats' closing turns are over.
   When the builder left a handoff file, a commit Mork never took or a loose file in its clone, `records/pilot/handoffs/` in Mork's home has it.

### When something goes wrong

| What you see | What it means, and what to do |
|---|---|
| A red ask that names what the image lacks | Build the image again with it. `resume` keeps the container and so its old image: `mork ctl close pilot-1 'the image'`, then start the card again |
| A container is gone from Docker | Its ask names the commit that a new clone starts at. Work after it is lost. `mork ctl resume --agent <seat>` |
| "The result counts for nothing" | A run left files that Git sees, or the commit moved. The builder is told and corrects it; have the repository ignore what the tools write |
| "Join the base" | `main` moved. The builder merges it, and checks, suite and review start again on the new commit |
| Checks wait behind a red ask | The command couldn't run, ended on a held exit or signal, wrote no valid legacy report, or named the host. Set it right, then `mork ctl resume --card pilot-1` |
| The backup push is held | The card has landed. Set the remote right, then `mork ctl action.retry <action>`, by the number in `mork ctl actions` |
| The landing is held | The ask says what is wrong with `~/pilot`. Set it right, then `action.retry` too |
| A turn was lost | `mork ctl resume --agent <seat>`: its container and files are still there |
| A token may have leaked | [Do this](#when-a-token-may-have-leaked), with `mork ctl close` in place of `done` |

Never repair a card by hand in its container, with `docker rm`, or in Mork's state: that hides what the pilot is to show.

To end it early, `mork ctl close pilot-1 'the pilot is over'`.
Mork first saves the builder's handoff files, the commits it never took and the uncommitted changes in `records/pilot/handoffs/`, and holds the removal behind an ask if it can't.
Nothing is saved from a researcher's or a reviewer's container.
Then the containers and networks go, as in step 7.

Keep `logs/app.log`, the journal and what each step showed.
To remove the project, delete its section from `mork.toml` once no container is left, and then `~/pilot`, `~/pilot-backup.git` and the image.

## What only a live account can show

- Whether a renewal ends the access from before at once, or lets it run out.
- Whether the providers limit or refuse this use.
- For Vibe, all of it: no container has run it with a live account.
  What its identity token authorizes beside the model, how long it lasts, and how a real quota stop reads there.
  Mork starts no turn on less than 5 minutes of it, so tokens that last no longer would hold every Vibe seat.
- For agy, all of it: no container has run it with a live account.
  How long Google's access lasts, whether the access from before survives a renewal, whether a real sign-in stores an email, what its real usage answer and its account's switches look like, and how a real quota stop reads there.

## What no run shows

- A real database behind `host_ports`, a cloud metadata service, or a LAN that uses 198.18.0.0/15.
- The limit of 256 connections to host ports, two networks that want the same range, or a crash between making a network and its container.
- The slowdown at 16 GiB: the limit is read, never reached.
- A reboot of the host, or systemd stopping the service Mork itself runs in, which may end its Mini-Morks with it.
- Code of two different versions across a reload: the script's second build is the same source under another commit ID.
- A Mork that restarts after Codex's access was refused, while its first usage read gets no answer: it finds a refusal it has forgotten by that read, for which a Codex turn in a container waits 20 seconds at most, and without an answer that turn is refused once more.
- A container's Codex turn beside one on the host that makes no request through the last 5 minutes of the access: nobody renews it in time, and the container's turn can end in the ask about a refused login.
- A look-back by a real CLI, and an automatic pass held back or started by Vibe's spare: [the look-backs' run](#the-look-backs-run) has stand-ins and made-up quota stances alone.
- Vibe's access running out by its own clock during a turn, with no renewal in time: [its run](#the-run-with-the-real-vibe) has it refused instead.
- The checks and the suite of a real project in its image: the script's own are a few lines of shell.
- A real CLI that builds or reviews in its container's clone: the builder's and the hosted full cards' runs have stand-ins alone, and [the pilot](#a-full-cards-pilot) would be the first.

## Checking attachments in a real container

Attach a small folder to a pilot card before its start: `mork ctl card.attach pilot-1 ./sample`.
While its builder's container and later its reviewer's run, `docker exec <container> cat /run/mork/attachments/pilot-1/list.txt` lists the same files in both, and `docker exec <container> touch /run/mork/attachments/pilot-1/files/x` fails, the mount being read-only.
