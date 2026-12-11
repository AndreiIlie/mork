import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { importWebModule } from "../test-import.mjs";

const { Markdown } = await importWebModule(new URL("./Markdown.tsx", import.meta.url));

function render(text, props = {}) {
  return renderToStaticMarkup(createElement(Markdown, { text, ...props }));
}

test("renders GFM pipe tables with design tokens, scroll wrapper, and column alignment", () => {
  const md = [
    "| Name | Status | Count |",
    "| :--- | :---: | ---: |",
    "| Alpha | Ready | 12 |",
    "| Beta | Wait | 3 |",
  ].join("\n");

  const html = render(md);
  assert.match(html, /<div class="mb-2 overflow-x-auto border border-gray-400 last:mb-0"><table class="w-full border-collapse text-left text-copy-13">/);
  assert.match(html, /<thead class="bg-gray-100">/);
  assert.match(html, /<tbody class="divide-y divide-gray-400 border-t border-gray-400">/);
  assert.match(html, /<th scope="col" class="[^"]*text-left[^"]*">Name<\/th>/);
  assert.match(html, /<th scope="col" class="[^"]*text-center[^"]*">Status<\/th>/);
  assert.match(html, /<th scope="col" class="[^"]*text-right[^"]*">Count<\/th>/);
  assert.match(html, /<td class="[^"]*text-left[^"]*">Alpha<\/td>/);
  assert.match(html, /<td class="[^"]*text-center[^"]*">Ready<\/td>/);
  assert.match(html, /<td class="[^"]*text-right[^"]*">12<\/td>/);
  assert.doesNotMatch(html, /<(?:th|td)[^>]*\balign="/);
});

test("uses background-100 header fill on elevated tables and transparent inline code in thead", () => {
  const md = ["| `Key` | Value |", "| --- | --- |", "| `a` | 1 |"].join("\n");

  const normal = render(md);
  assert.match(normal, /<thead class="bg-gray-100">/);
  assert.match(normal, /\[thead_&amp;\]:bg-transparent \[thead_&amp;\]:px-0/);

  const elevated = render(md, { elevated: true });
  assert.match(elevated, /<thead class="bg-background-100">/);
});

test("autolinks bare http(s) URLs inside table cells without enabling other GFM extensions", () => {
  const md = [
    "| Ref | Note |",
    "| --- | --- |",
    "| https://example.com/docs. | ~~plain~~ www.example.com |",
  ].join("\n");

  const html = render(md);
  assert.match(
    html,
    /<td class="[^"]*"><a href="https:\/\/example\.com\/docs"[^>]*>https:\/\/example\.com\/docs<\/a>\.<\/td>/,
  );
  assert.doesNotMatch(html, /<del>/);
  assert.match(html, /<td class="[^"]*">~~plain~~ www\.example\.com<\/td>/);
});

test("preserves code blocks and escapes raw HTML in prose and table cells", () => {
  const md = [
    "Prose <b>raw</b> text",
    "",
    "| Kind | Sample |",
    "| --- | --- |",
    "| Html | <script>alert(1)</script> |",
    "| Code | `inline` |",
    "",
    "```ts",
    "const x = 1;",
    "```",
  ].join("\n");

  const html = render(md);
  assert.doesNotMatch(html, /<b>/);
  assert.match(html, /<p class="[^"]*">Prose &lt;b&gt;raw&lt;\/b&gt; text<\/p>/);
  assert.doesNotMatch(html, /<script>/);
  assert.match(html, /<td class="[^"]*">&lt;script&gt;alert\(1\)&lt;\/script&gt;<\/td>/);
  assert.match(html, /<td class="[^"]*"><code class="[^"]*">inline<\/code><\/td>/);
  assert.match(html, /<pre class="overflow-x-auto border border-gray-400 bg-gray-100[^"]*">/);
  assert.match(html, /const x = 1;/);
});
