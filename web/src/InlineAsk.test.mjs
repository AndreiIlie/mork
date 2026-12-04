import assert from "node:assert/strict";
import { test } from "node:test";
import { importWebModule } from "../test-import.mjs";

const { keepLines } = await importWebModule(new URL("./InlineAsk.tsx", import.meta.url));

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
