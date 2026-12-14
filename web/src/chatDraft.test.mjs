import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { importWebModule } from "../test-import.mjs";

const { displayedQuestion, editDraft } = await importWebModule(new URL("./chatDraft.ts", import.meta.url));
const { Composer } = await importWebModule(new URL("./ui/Composer.tsx", import.meta.url));

test("a hand binds only after its question is in the chat or pinned above it", () => {
  const view = { place: "ex-1", messages: [{ seq: 1 }] };
  const hand = { kind: "answer", message_place: view.place, ask: "ex-1/answer/2", seq: 2 };
  assert.equal(displayedQuestion(view, [hand]), undefined);
  const pinned = { ...view, pinned: [{ seq: 2 }] };
  assert.equal(displayedQuestion(pinned, [hand]), hand.ask);
  assert.equal(displayedQuestion(pinned, [{ ...hand, message_place: "ex-1/builder/dm" }]), undefined);
  assert.equal(displayedQuestion({ ...view, messages: pinned.pinned }, [hand]), hand.ask);
});

test("an edit keeps the original ask or its absence until an answer is refused", () => {
  const empty = { text: "", images: [] };
  for (const ask of [undefined, "old"]) {
    const draft = editDraft(empty, ask, { text: "Y" });
    assert.equal(editDraft(draft, "new", { text: "Yes" }).ask, ask);
  }
  const pasted = editDraft(empty, "old", { images: [{}] });
  assert.equal(editDraft({ ...pasted, error: "upload failed" }, "new", { text: "Yes" }).ask, "old");
  const refused = { text: "Yes", images: [], ask: "old", refused: true, error: "ask closed" };
  const html = renderToStaticMarkup(createElement(Composer, {
    value: refused.text, error: refused.error, placeholder: "Answer builder…",
    onSubmit() {}, onChange() {}, onSendNow() {},
  }));
  assert.match(html, /<textarea[^>]*>Yes<\/textarea>/);
  assert.match(html, /role="alert"[^>]*>ask closed/);
  assert.match(html, />Send now</);
  assert.match(html, />Send</);
  assert.doesNotMatch(html, / disabled=""/);
  const edited = editDraft(refused, "new", { text: "Yes, keep it" });
  assert.equal(edited.ask, "new");
  assert.equal(edited.error, undefined);
});
