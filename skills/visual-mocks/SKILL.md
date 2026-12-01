---
name: visual-mocks
description: "Use on any visual card's mock (Mork web pages included), or to render a web page with the wall's headless Chromium: how the browser is launched, visual mode's baseline, mock folder and host, how a mock is agreed and reopened, and how a Mork web page's mock imports React and compiles its CSS."
---

# Visual mocks

## Headless Chromium

A headless Chromium is installed outside seat homes, in Mork's `browsers` folder, read-only in every wall and found by `PLAYWRIGHT_BROWSERS_PATH`: launch `$PLAYWRIGHT_BROWSERS_PATH/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell` with `--no-sandbox --disable-gpu` (the wall is the sandbox) and a `--user-data-dir` in a folder you may write, and render a page you serve yourself (`--dump-dom`, or `--screenshot=<file>.png --window-size=1280,800 <url>`).
The wall also shows the system Chrome, including its target outside `/usr`; use a writable `--user-data-dir` for it too.
Give a library such as Puppeteer the installed binary as its `executablePath`, with `--no-sandbox`, never its own download.
A screenshot meant for your reply goes in your seat's `io/` folder (`MORK_IO`).
Render the baseline at the start of the visual brief when there is a page to reproduce.
Render a mock before each recap or offer of it when the request gives a link, and during review when the round requests it.
Otherwise, render when seeing the page settles something reading its code leaves open.
A project may say more on what a render loads in a preview skill of its own among your skills.

## Visual mode

Build one shared mock from the baseline.
At each deliverable, change the screens it touches and have the operator approve those changes with its plan.
Once the clone is made, the foreman receives “Build the baseline.”
The foreman reads the card and the code, names the pages the card changes and spawns its baseline seat (`mork ctl spawn <card> baseline '<task>' --difficulty <rating>`, one number rated as the instance's guideline says, its task the pages to reproduce, the mock's link, and "keep what the folder holds, fill what it lacks"), which reproduces each as it stands today in the clone's `.git/mork-mock/`, untracked and never committed; the foreman writes nothing there during the baseline step.
With no existing page to reproduce, the foreman spawns nothing and ends `built` at once, saying so.
After the baseline seat reports, the foreman's built ends the step and releases the seat.
The foreman then holds the mock and settles the specification.
Its host reads the clone and writes only `.git/mork-mock-host/`, its log in `host.log` there.
When the request gives a link, the engine serves it there from the step's opening; no seat starts or stops its host.
When it gives none, nothing serves the mock: the specification holder raises that in its flagged hand message.
Follow the project's written rules for its look (`web/DESIGN.md` for Mork web pages), and keep any mock already in the folder, an earlier run's included: a baseline fills only the surfaces it lacks.
A mock sets no `<base>`; a project file's address is written in full, starting `/@fs/<the clone's path>/`.

The baseline seat renders each page it reproduced once at its path under the mock link before it reports.
Once the baseline ends, the foreman holds the visual brief in two steps.

1. **Read the card against the baseline**

   Render and inspect the existing baseline.
   When the card specifies the design, go straight to the first draft.
   Ask about direction, information hierarchy or concrete changes only for a real tradeoff or proposed departure.
   Attach the baseline screenshot to that design ask.
   Use an ASCII layout sketch in the conversation when it helps.
   Record decisions on the card as they settle.
   When a design ask is needed, wait for its answer before editing `.git/mork-mock/`.
   With delegation off, the operator answers the design ask in your room.
   On a delegated card, mark the ask as needing his own answer so the orchestrator brings it to him.
   On a self-sustained card, the orchestrator answers it.

2. **Make the first draft**

   Apply the specified design and any answered decisions together in the first draft.
   Show convention-following details in the recap with the mock for plan approval.
   Record decisions settled by answers as the mock is refined.

Before each recap, render the mock once from the link exactly as the request gives it, with nothing added.
Leave the served mock untouched while a recap is under challenge or waits for approve; edit it only once his comment withdrew the recap or its builder’s objections arrived, then recap again.
The link keeps showing what he was shown.
After the first draft, apply each agreed refinement in place in the turn it is recorded.
Put any new or alternative draft at a sub-path linked from it.
A recap includes the plan and mock.
Each builder challenges its deliverable and receives the mock's link when it is served.
That approve is the operator's alone at every delegation level, never given; it ends the mock and asks the foreman for the build.
After a verified handoff, the next deliverable’s planning opens the shared mock again.

Turning visual mode on at brief withdraws any waiting recap.
Update the shared mock for the current deliverable, building its baseline first if missing or skipped.
The builder challenges the revised plan before the operator approves it with the mock.
Turning visual mode off at brief ends the open mock and releases the baseline seat.
Turning it on during an approved build takes effect when planning next begins.

The operator's `mock <card>` reopens an approved mock in the same run until the card's final landing starts.
The card's whole submission is withdrawn and it returns to build.
Running turns finish.
The foreman makes and offers the reopened mock in the card's room.
It records the operator's decisions and edits only the mock folder.

No `brief` is sent while the reopened mock is open.
It offers the ready mock with its link in its hand's message, asking nothing, ending a clear `brief-ready`: that opens a `mock` ask in its room with an approve button, the operator's alone.
Plain words never approve it.
The offer and its approve ask close whenever a turn of the mock holder starts.
Its next clear `brief-ready` raises a new ask and notifies the operator again, unless a message to it was left unread: that message already owes it another turn.
Approve is refused while the offer is down.
Every reply then names the mock's link first, when the request gave one.
Builder turns wait for the new approval.
On every card the approve asks the foreman to "Continue the build", naming the decisions recorded since the reopen, and only a `built` from a turn that read that request submits.
Before a card's clone is removed, its mock is kept in Mork's home.
The card's next run gets it back in its new clone, for its baseline seat to keep and its specification holder to carry on from at brief; its link may change.

A project may add its own mock rules in a preview skill of its own among your skills.

## Mork web pages

A Mork web page mock needs `web/node_modules` in the clone, made by the project's `install`; when it is missing, raise it in your flagged hand message.
Follow `web/DESIGN.md` for tokens, type scale and where colour is allowed.
To show a page as it stands, import its workspace components (`Sidebar`, `Console`, `Project`, `Settings`, `CardRoom`) by their `/@fs/` address and mount them with fixture props written in the mock, the props their callers in `web/src` pass (`App.tsx` mounts the pages, and `Console.tsx` passes props to `RaisedHands`; `CardRoom` needs a `views` map holding its card's `PlaceView` beside the `Screen`, or it shows only its loading screen), never `/@fs/<the clone's path>/web/src/main.tsx`, which dials the bridge and shows "Not connected" on the mock host.
Give the mock's `index.html` the `<body>` classes of `web/index.html`, because `web/src/index.css` does not set `font-sans` on `body`.
Write mock `.tsx` files as `web/src`'s are, importing `react` and `react-dom/client` by their bare names: the host resolves them to the clone's `web/node_modules`, so the mock and the workspace components share one React.
Add `mock.css` in the mock folder with `@import "../../web/src/index.css";` followed by `@source ".";`, and link it from `index.html`: the host compiles it with the workspace's Tailwind on every change.
A `postcss.config.*` of the mock's own, in the mock folder, replaces that Tailwind, and the host restarts whenever one is created, changed or removed there.
