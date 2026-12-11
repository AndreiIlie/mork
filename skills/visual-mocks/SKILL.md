---
name: visual-mocks
description: "Use on any visual card's mock (Mork web pages included), or to render a web page with the wall's headless Chromium: how the browser is launched, visual mode's mock folder and host, how a mock is made, agreed and reopened, and how a Mork web page's mock imports React and compiles its CSS."
---

# Visual mocks

## Headless Chromium

A headless Chromium is installed outside seat homes, in Mork's `browsers` folder, read-only in every wall and found by `PLAYWRIGHT_BROWSERS_PATH`: launch `$PLAYWRIGHT_BROWSERS_PATH/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell` with `--no-sandbox --disable-gpu` (the wall is the sandbox) and a `--user-data-dir` under `/tmp`, and render a page you serve yourself (`--dump-dom`, or `--screenshot=<file>.png --window-size=1280,800 <url>`).
The wall also shows the system Chrome, including its target outside `/usr`; give it a `--user-data-dir` under `/tmp` too.
Give a library such as Puppeteer the installed binary as its `executablePath`, with `--no-sandbox`, never its own download.
A screenshot meant for your reply goes in your seat's `io/` folder (`MORK_IO`).
Render a mock before each recap or offer of it when a current mock link is given, and during review when the round requests it.
Otherwise, render when seeing the page settles something reading its code leaves open.
A project may say more on what a render loads in a preview skill of its own among your skills.

## Visual mode

Build one shared mock and keep it for the whole card.
In Spec, draft only the card-wide rough screens the outline needs: the outline's approve, the operator's alone, leaves the mock open.
At each deliverable, its session changes the screens it touches and has the operator approve those changes with its plan.
Once the clone is made, the card's builder receives “Agree the specification” with the mock open in the clone's `.git/mork-mock/`, untracked and never committed, and its link.
The builder makes the mock itself.
Its host reads the clone and writes only `.git/mork-mock-host/`, its log in `host.log` there.
When the mock has a link, the engine serves it from the mock's opening and gives each new turn the current link (which can move if a port collides at startup); no seat starts or stops its host.
When no link is available, nothing serves the mock: the specification holder raises that in its flagged hand message.
Follow the project's written rules for its look (`web/DESIGN.md` for Mork web pages), and keep any mock already in the folder, an earlier deliverable's or run's included: reproduce only the pages it lacks.
A mock sets no `<base>`; a project file's address is written in full, starting `/@fs/work/<project>/`, where the mock host shows the clone, whatever path your own wall shows it at.

The builder holds the visual brief in three steps.

1. **Settle the technical questions first**

   Agree the outline and the plan's technical questions before touching the mock.
   With delegation off, the technical questions are the sparring's layers below the screens.

2. **Reproduce today's pages and read the card against them**

   Reproduce each page the card changes that the folder lacks, as it stands today.
   Then render and inspect, once before changing it, every page the card changes, those you reproduced and those the folder already held.
   When the card specifies the design, go straight to the first draft.
   Ask about direction, information hierarchy or concrete changes only for a real tradeoff or proposed departure.
   Attach that page's screenshot to the design ask.
   Use an ASCII layout sketch in the conversation when it helps.
   Record decisions on the card as they settle.
   When a design ask is needed, wait for its answer before drafting the change in `.git/mork-mock/`.
   With delegation off or on a delegated card, the operator answers the design ask in your room.
   On a self-sustained card, mark the ask as needing his own answer so the orchestrator brings it to him.
   With delegation off, the design is the sparring's UI layer: open it with those pages' screenshots, and change the mock only from his attempt at it or his `propose`.
   A design the card specifies is the card's proposal (`agreeing-a-specification`, step 2): judge it in that layer's ask, never draw it as his attempt.

3. **Make the first draft**

   Apply the specified design and any answered decisions together in the first draft.
   Show convention-following details in the recap with the mock for plan approval.
   Record decisions settled by answers as the mock is refined.

Before each recap, render the mock once from the current mock link exactly as given, with nothing added.
Leave the served mock untouched while a recap waits for approve; edit it only once his comment withdrew the recap, then recap again.
The link keeps showing what he was shown.
After the first draft, apply each agreed refinement in place in the turn it is recorded.
Put any new or alternative draft at a sub-path linked from it.
A deliverable's recap offers its plan, the board, and the mock; a screen's node carries the mock's link in `--url`.
That approve is the operator's alone at every delegation level, never given; it ends the mock and asks the builder for the build.
Once a deliverable another follows is captured clean, the next deliverable’s planning opens the shared mock again.

Turning visual mode on at brief withdraws any waiting recap and opens the mock; a recap from a turn begun before it isn't offered.
Update the shared mock for the current deliverable, reproducing today's pages first when it lacks them.
Turning visual mode off at brief ends the open mock.
A waiting deliverable plan starts the build under the outline's approval if the builder has no open specification question.
Otherwise the builder recaps again after settling the question.
A waiting outline re-offers its Build gate without the mock link.
Turning it on during an approved build takes effect when planning next begins.

The operator's `mock <card>` reopens an approved mock in the same run until the card's final landing starts.
The card's whole submission is withdrawn and it returns to build.
Running turns finish.
The builder makes and offers the reopened mock in the card's room.
It records the operator's decisions and edits only the mock folder.

No `brief` is sent while the reopened mock is open.
It offers the ready mock with its link in its hand's message, asking nothing, ending a clear `brief-ready`: that opens a `mock` ask in its room with an approve button, the operator's alone.
Plain words never approve it.
The offer and its approve ask close whenever a turn of the mock holder starts.
Its next clear `brief-ready` raises a new ask and notifies the operator again, unless a message to it was left unread: that message already owes it another turn.
Approve is refused while the offer is down.
Every reply then names the current mock link first, when one is available.
On every card the approve asks the builder to "Continue the build", naming the decisions recorded since the reopen, and only a `built` from a turn that read that request submits.
Before a card's clone is removed, its mock is kept in Mork's home.
The card's next run gets it back in its new clone, for its builder to keep and carry on from at brief; its link may change.

A project may add its own mock rules in a preview skill of its own among your skills.

## Mork web pages

A Mork web page mock needs `web/node_modules` in the clone, made by the project's `install`; when it is missing, raise it in your flagged hand message.
Follow `web/DESIGN.md` for tokens, type scale and where colour is allowed.
Render a Mork page's mock, and any Card Room header a change touches, at 850px wide as well as 1280px: 850px is the narrowest desktop width `web/DESIGN.md` supports.
To show a page as it stands, import its workspace components (`Sidebar`, `Console`, `Project`, `Settings`, `CardRoom`) by their `/@fs/` address and mount them with fixture props written in the mock, the props their callers in `web/src` pass (`App.tsx` mounts the pages, and `Console.tsx` passes props to `RaisedHands`; `CardRoom` needs a `views` map holding its card's `PlaceView` beside the `Screen`, or it shows only its loading screen), never `/@fs/work/<project>/web/src/main.tsx`, which dials the bridge and shows "Not connected" on the mock host.
Give the mock's `index.html` the `<body>` classes of `web/index.html`, because `web/src/index.css` does not set `font-sans` on `body`.
Write mock `.tsx` files as `web/src`'s are, importing `react` and `react-dom/client` by their bare names: the host resolves them to the clone's `web/node_modules`, so the mock and the workspace components share one React.
Add `mock.css` in the mock folder with `@import "../../web/src/index.css";` followed by `@source ".";`, and link it from `index.html`: the host compiles it with the workspace's Tailwind on every change.
A `postcss.config.*` of the mock's own, in the mock folder, replaces that Tailwind, and the host restarts whenever one is created, changed or removed there.
