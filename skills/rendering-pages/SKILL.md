---
name: rendering-pages
description: "Use to render a web page with the wall's headless Chromium: how the browser is launched, where a screenshot for a reply goes, when a render is worth making, and how a Mork web page is rendered from its own components with fixture props."
---

# Rendering pages

## Headless Chromium

A headless Chromium is installed outside seat homes, in Mork's `browsers` folder, read-only in every wall and found by `PLAYWRIGHT_BROWSERS_PATH`: launch `$PLAYWRIGHT_BROWSERS_PATH/chromium_headless_shell-*/chrome-headless-shell-linux64/chrome-headless-shell` with `--no-sandbox --disable-gpu` (the wall is the sandbox) and a `--user-data-dir` under `/tmp`, and render a page you serve yourself (`--dump-dom`, or `--screenshot=<file>.png --window-size=1280,800 <url>`).
The wall also shows the system Chrome, including its target outside `/usr`; give it a `--user-data-dir` under `/tmp` too.
Give a library such as Puppeteer the installed binary as its `executablePath`, with `--no-sandbox`, never its own download.
A screenshot meant for your reply goes in your seat's `io/` folder (`MORK_IO`).
Render when seeing the page settles something reading its code leaves open.
When a card's attachments hold a design reference, compare your render with it.
A project may say more on what a render loads in a preview skill of its own among your skills.

## Mork web pages

Rendering one needs `web/node_modules` in the clone, made by the project's `install`; when it is missing, raise it in your flagged hand message.
Render a Mork page, and any Card Room header a change touches, at 850px wide as well as 1280px: 850px is the narrowest desktop width `web/DESIGN.md` supports.
To show a page without a running Mork, import its workspace components (`Sidebar`, `Console`, `Project`, `Settings`, `CardRoom`) and mount them with fixture props, the props their callers in `web/src` pass (`App.tsx` mounts the pages, and `Console.tsx` passes props to `RaisedHands`; `CardRoom` needs a `views` map holding its card's `PlaceView` beside the `Screen`, or it shows only its loading screen), never `web/src/main.tsx`, which dials the bridge and shows "Not connected" without one.
Give the page's `index.html` the `<body>` classes of `web/index.html`, because `web/src/index.css` does not set `font-sans` on `body`.
