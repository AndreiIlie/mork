# Trying a change without Docker

How to run parts of Mork by hand where there is no Docker, as in a seat's own container.
These are trials, not tests: the repository's Tests rule in `AGENTS.md` says what may be added as a test.

## A scratch crate

In a seat's container, `mork` sends almost every command to the host, so `mork --check-config` and `mork mini` are refused there.
Call the same code from a small crate outside the repository instead:

```toml
[package]
name = "trial"
version = "0.0.0"
edition = "2024"

[workspace]

[dependencies]
mork-core = { path = "<clone>/crates/core" }
mork-engine = { path = "<clone>/crates/engine" }
mork-types = { path = "<clone>/crates/types" }
```

The empty `[workspace]` keeps it out of Mork's own.
Copy the clone's `Cargo.lock` beside it, set `CARGO_TARGET_DIR` to a scratch folder and run `cargo run --offline`.
Give each commit you compare a target folder of its own.

- **A config:** `mork_engine::config::read(path)` checks a file as `mork --check-config` does.
- **A decision:** build a `State` with `State::default()` and `commit(&[Change::…])`, then repeat `decide(&state, &event, ctx)` and `state.commit(&decision.changes)`.
  `Ctx` takes the config from `mork_engine::config::parse` and the scores from `mork_engine::choice::shipped()`.
  Send `Event::Tick` afterwards: some work is launched or retired only then.

## An upgrade of the stored state

A state written by hand can repeat the mistake of the upgrade step it is meant to check, so let the old code write it.

1. Unpack the commit before the change with `git archive` and point one scratch crate at it.
   It opens a new file with `Store::open` and writes its rows with `Store::commit`.
2. Point a second crate at your clone and open the same file with `Store::open`, which upgrades it.
3. Ended cards are not loaded at the start.
   Read them with `Store::cards_records` and `State::absorb`, or a row that no longer decodes goes unseen.

## Vibe's driver

`mork_engine::jobs::feed::Feed` speaks to Vibe with no Vibe there.
Give it a `JobDir` holding `stdin`, an empty `out.jsonl` and an `io/` folder, and a writer that keeps what it is given.
After each `step`, answer the new lines by appending replies to `out.jsonl`.

Vibe announces `runtime/updated` only when something changed, so a stand-in that always sends it hides a driver that waits for it.

## `mork container-work`

Mork's own work in a seat's container is an ordinary program: `mork container-work <job>` runs there without Docker.

- It reads `/run/mork/work/<job>/order.json` and the bundles beside it.
  `Order` in `crates/engine/src/jobs/container_work.rs` has the fields.
- In a seat's container that folder is read-only.
  A small `LD_PRELOAD` library can send its paths elsewhere; cover `open`, `stat` and `lstat`, their `64` forms and `access`, because Git reads the bundle too.
- Set `HOME` to a scratch folder and make `.mork/` in it first: a clone keeps its mark there.
- Keep the clone's folder outside any other Git repository.
  Git run where `.git` is empty or half made goes up to the parent's.

To check that an interrupted clone is made again cleanly, start it in a process group of its own, kill the group after a few milliseconds, several times over, then let it finish.
Compare `HEAD` and `git status` with an uninterrupted run.

## `mork mini`

From a scratch crate, `mork_engine::jobs::mini::serve::main(folder)` is `mork mini <folder>`.

- The folder is `<home>/containers/<name>`, with `host/`, `agent/` and `bin/` in it.
  `<home>` holds `wall-service-ports.json`, which can be `[]`, and an empty `wall-tunnel-ports.lock`.
- On `host/mini.sock`, send `Ask::Hello` and then `Ask::Serve` with a container ID, one JSON line each.
  Requests sent to `agent/mork.sock` then arrive on that connection.
- It answers only callers inside that container, by their `/proc/<pid>/cgroup`.
  The same kind of `LD_PRELOAD` library can point that path at a file holding `0::/docker-<id>.scope`.
- Run `ulimit -Sn 1024` first.
  Mork passes on the limit it was started with, often 1024 on a host, while a shell in a container may have far more and hide a leak.
- It detaches, so send `Ask::Leave` to end it.

## A web component

Vite can render a component to HTML with no browser, once `web/node_modules` is there:

```js
import { createRequire } from "node:module";

const web = "<clone>/web";
const load = createRequire(`${web}/package.json`);
const { createServer } = await import(`${web}/node_modules/vite/dist/node/index.js`);
const vite = await createServer({
  root: web,
  cacheDir: "<scratch>/vite",
  server: { middlewareMode: true },
  appType: "custom",
});
const { Markdown } = await vite.ssrLoadModule("/src/Markdown.tsx");
const { createElement } = load("react");
console.log(load("react-dom/server").renderToStaticMarkup(createElement(Markdown, { text: "**hi**" })));
await vite.close();
```

This shows text and classes, not layout.
An item squeezed to no width is still in the HTML, so whether something fits needs a browser.

## Whether a core test guards what it should

Break the guard in `crates/core/src/`, run the one test and undo the change.
Run the unbroken code first, and count only a `test result: FAILED`: a build error proves nothing.

- A guard whose loss no test notices may have a second copy.
  Merging a PR on approval has two, `own` and `colleague` in `crates/core/src/queue/approval.rs`.
- In the fixtures, a second `built` needs the builder to be owed a turn.
  A request after a failure does that; otherwise commit the agent with `owed` set to `Owed::Wake`.

## What a removal leaves unused

The compiler doesn't report an unused `pub` item that a library exports, so the checks pass with it there.

- List what the deleted files imported, then `git grep` each name for callers that remain.
- Or make a candidate private in a scratch copy and run `cargo check --workspace`.
- Look also for enum variants that nothing makes any more, as a `match` arm keeps them looking used, and for comments that name what was removed.
