---
name: rendering-pages
description: "Use when rendering a web page in a seat's container, including a Mork page from its components with fixture props."
---

# Rendering pages

## Headless Chromium

Use the browser provided by the project image when it has one.
For headless Chromium, use a private `--user-data-dir` under `/tmp` and `--dump-dom` to inspect a page you serve yourself.
Give a library such as Puppeteer the installed binary as its `executablePath`, never its own download.
Describe the result in words.
Seats can't send images.
Render when seeing the page settles something reading its code leaves open.
Compare the render with the card's design reference where the tools in the image allow it.
A project may say more on what a render loads in a preview skill of its own among your skills.

## Mork web pages

Rendering one needs `web/node_modules` in the clone, made by the project's `install`; when it is missing, raise it in your flagged hand message.
Render a Mork page, and any Card Room header a change touches, at 850px wide as well as 1280px: 850px is the narrowest desktop width `web/DESIGN.md` supports.
To show a page without a running Mork, import its workspace components (`Sidebar`, `Console`, `Project`, `Settings`, `CardRoom`) and mount them with fixture props, the props their callers in `web/src` pass (`App.tsx` mounts the pages, and `Console.tsx` passes props to `RaisedHands`; `CardRoom` needs a `views` map holding its card's `PlaceView` beside the `Screen`, or it shows only its loading screen), never `web/src/main.tsx`, which dials the bridge and shows "Not connected" without one.
Give the page's `index.html` the `<body>` classes of `web/index.html`, because `web/src/index.css` does not set `font-sans` on `body`.
