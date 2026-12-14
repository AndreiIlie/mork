import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { importWebModule } from "../test-import.mjs";

const { InlineAsk, keepLines } = await importWebModule(new URL("./InlineAsk.tsx", import.meta.url));

test("keepLines preserves fenced code lines verbatim while breaking prose lines", () => {
  const input = [
    "Run this:",
    "First line",
    "```sh",
    "cmd \\",
    "  --flag",
    "- not a list",
    "plain",
    "```",
    "After",
    "Next",
  ].join("\n");

  const expected = [
    "Run this:  ",
    "First line",
    "```sh",
    "cmd \\",
    "  --flag",
    "- not a list",
    "plain",
    "```",
    "After  ",
    "Next",
  ].join("\n");

  assert.equal(keepLines(input), expected);
});

test("keepLines respects fence character and length", () => {
  const input = ["````md", "```", "line 1", "line 2", "````", "~~~", "a \\", "b", "~~~"].join("\n");
  assert.equal(keepLines(input), input);
});

test("keepLines preserves fenced code inside blockquotes and nested lists", () => {
  const quoted = ["> ```sh", "> cmd \\", ">   --flag", "> ```", "", "After", "Next"].join("\n");
  assert.equal(
    keepLines(quoted),
    ["> ```sh", "> cmd \\", ">   --flag", "> ```", "", "After  ", "Next"].join("\n"),
  );

  const nested = ["1. Outer", "   1. Inner", "      ```sh", "      cmd \\", "        --flag", "      ```"].join("\n");
  assert.equal(
    keepLines(nested),
    ["1. Outer", "   1. Inner", "", "      ```sh", "      cmd \\", "        --flag", "      ```"].join("\n"),
  );
});

test("keepLines leaves indented code verbatim at top level, in a list and in a quote", () => {
  const top = ["Run:", "", "    npm test \\", "    - a", "    b", "", "After", "Next"].join("\n");
  assert.equal(keepLines(top), ["Run:", "", "    npm test \\", "    - a", "    b", "", "After  ", "Next"].join("\n"));

  const listed = ["- Item", "", "      npm test \\", "      --flag", "", "  After", "  Next"].join("\n");
  assert.equal(keepLines(listed), ["- Item", "", "      npm test \\", "      --flag", "", "  After  ", "  Next"].join("\n"));

  const quoted = ["> Run:", ">", ">     npm test \\", ">     --flag", ">", "> After", "> Next"].join("\n");
  assert.equal(
    keepLines(quoted),
    ["> Run:  ", ">", ">     npm test \\", ">     --flag", ">  ", "> After  ", "> Next"].join("\n"),
  );
});

test("keepLines keeps indented backticks inside a fence from closing it", () => {
  const input = ["```sh", "cat <<EOF", "    ```", "    - a", "    b", "EOF", "```", "After", "Next"].join("\n");
  assert.equal(keepLines(input), ["```sh", "cat <<EOF", "    ```", "    - a", "    b", "EOF", "```", "After  ", "Next"].join("\n"));
});

test("keepLines preserves indented code created by a list separator", () => {
  const item = "- Here is a Markdown example:";
  const code = ["      ```sh", "      npm test \\", "        --watch", "      - a", "      b", "      ```"];
  const after = "Can we use it?";
  assert.equal(keepLines([item, ...code, after].join("\n")), [item, "", ...code, after].join("\n"));
});

test("keepLines leaves lines starting with > inside a fence as written", () => {
  const code = ["```text", "> ```", "> quoted \\", ">   deeper", "plain", "```"];
  const input = [...code, "After", "Next"].join("\n");
  assert.equal(keepLines(input), [...code, "After  ", "Next"].join("\n"));
});

test("keepLines preserves GFM pipe tables verbatim while breaking surrounding prose", () => {
  const input = [
    "Compare:",
    "First line",
    "",
    "| Name | Value |",
    "| --- | ---: |",
    "| alpha | 1 |",
    "| beta | 2 |",
    "",
    "After",
    "Next",
  ].join("\n");

  const expected = [
    "Compare:  ",
    "First line",
    "",
    "| Name | Value |",
    "| --- | ---: |",
    "| alpha | 1 |",
    "| beta | 2 |",
    "",
    "After  ",
    "Next",
  ].join("\n");

  assert.equal(keepLines(input), expected);
});

test("keepLines preserves GFM tables inside blockquotes, lists, and without leading pipes", () => {
  const quoted = ["> | A | B |", "> | --- | --- |", "> | 1 | 2 |", "", "After", "Next"].join("\n");
  assert.equal(keepLines(quoted), ["> | A | B |", "> | --- | --- |", "> | 1 | 2 |", "", "After  ", "Next"].join("\n"));

  const afterList = ["- Item", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n");
  assert.equal(keepLines(afterList), ["- Item", "", "| A | B |", "| --- | --- |", "| 1 | 2 |"].join("\n"));

  const listHeader = ["- Plan | Cost", "  --- | ---", "  Basic | 5"].join("\n");
  assert.equal(keepLines(listHeader), listHeader);

  const noLeadingPipe = ["Col A | Col B", "--- | ---", "alpha | - item", "beta | 2"].join("\n");
  assert.equal(keepLines(noLeadingPipe), noLeadingPipe);

  const pipedDashCell = ["| Col A | Col B |", "| --- | --- |", "| - foo | bar |", "| plain | baz |"].join("\n");
  assert.equal(keepLines(pipedDashCell), pipedDashCell);
});

test("a plan approval folds the long plan under Full plan when it has a sketch and keeps it open without one", () => {
  const approve = (brief) =>
    renderToStaticMarkup(
      createElement(InlineAsk, {
        live: true,
        hand: { ask: "ex-1/approve-brief/1", kind: "approve-brief", words: "", offers: [], brief },
      }),
    );

  const folded = approve({ detail: "The long plan.", changes: ["A row folds."] });
  assert.match(folded, /Full plan/);
  assert.doesNotMatch(folded, /The long plan\./);

  const open = approve({ detail: "The long plan." });
  assert.match(open, /The long plan\./);
  assert.doesNotMatch(open, /Full plan/);
});

test("the outline Build gate renders only the ordered deliverable list, optional mock link, and primary Build button", () => {
  const html = renderToStaticMarkup(
    createElement(InlineAsk, {
      live: true,
      hand: {
        ask: "fac-974/approve-brief/1",
        kind: "approve-brief",
        words: "Approve the outline",
        decisions: ["Should not appear on outline gate"],
        offers: [{ label: "Build", command: { approve: { card: "fac-974", ask: "fac-974/approve-brief/1" } } }],
        brief: {
          deliverables: [
            { name: "Ordered Layers board", intent: "Keep layers top-down on write and read." },
            { name: "Single Build gate", intent: "Approve once after Spec." },
          ],
          changes: ["Hidden sketch change"],
          code_shape: ["Hidden code shape"],
          detail: "Hidden prose recap.",
        },
      },
    }),
  );

  assert.match(html, /1\./);
  assert.match(html, /Ordered Layers board/);
  assert.match(html, /Keep layers top-down on write and read\./);
  assert.match(html, /2\./);
  assert.match(html, /Single Build gate/);
  assert.match(html, /Approve once after Spec\./);
  assert.match(html, /bg-gray-1000[^>]*>Build</);
  assert.doesNotMatch(html, /What changes|Code shape|Decisions|Full plan|Hidden prose recap|Should not appear/);

  const visualHtml = renderToStaticMarkup(
    createElement(InlineAsk, {
      live: true,
      hand: {
        ask: "fac-974/approve-brief/2",
        kind: "approve-brief",
        words: "Approve the outline",
        offers: [{ label: "Build", command: { approve: { card: "fac-974", ask: "fac-974/approve-brief/2" } } }],
        brief: {
          deliverables: [{ name: "Screens", intent: "Update the card room." }],
          mock: "http://fac-974.localhost:41001/",
        },
      },
    }),
  );
  assert.match(visualHtml, /Screens/);
  assert.match(visualHtml, /http:\/\/fac-974\.localhost:41001\//);
});

test("numbered choices remain enabled on a live operator hand and read-only when given", () => {
  const hand = { ask: "ex-1/answer/2", kind: "answer", message_place: "ex-1", offers: [],
    choices: { options: ["Keep", "Remove"] } };
  const render = (given) => renderToStaticMarkup(createElement(InlineAsk, { live: true, hand: { ...hand, given } }));
  const html = render(false);
  assert.match(html, /aria-label="Choose 1. Keep"/);
  assert.match(html, /aria-label="Choose 2. Remove"/);
  assert.doesNotMatch(html, / disabled=""/);
  assert.doesNotMatch(render(true), /<button/);
});
