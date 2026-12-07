import assert from "node:assert/strict";
import { test } from "node:test";
import { importWebModule } from "../test-import.mjs";

const { allowList, decisionCommand } = await importWebModule(new URL("./PlatMap.tsx", import.meta.url));

test("allowList offers comments while the card is live and Approve only on its open plan offer", () => {
  assert.deepEqual(allowList(true, null, 2), ["request_changes", "flesh_out"]);
  assert.deepEqual(allowList(true, "fac-1/approve-brief/3", 2), ["request_changes", "flesh_out", "approve:2"]);
  assert.deepEqual(allowList(false, null, 1), []);
});

test("decisionCommand sends the dock's comments and box as the operator's room message", () => {
  const allowed = allowList(true, null, 1);
  const comments = "@box web.map\nKeep the frame";
  assert.deepEqual(decisionCommand("fac-1", { decision: "request_changes", plan: "fac-1", deliverable: 1, comments }, allowed, null), {
    command: { say: { place: "fac-1", text: "From the plat map, D1:\n\n@box web.map\nKeep the frame" } },
    sent: "Sent your comments to fac-1's room.",
  });
  const plain = decisionCommand("fac-1", { decision: "request_changes", plan: "fac-1", deliverable: null, comments }, allowed, null);
  assert.equal(plain.command.say.text, "From the plat map:\n\n@box web.map\nKeep the frame");
  assert.ok("refused" in decisionCommand("fac-1", { decision: "request_changes", comments: "  " }, allowed, null));
  assert.deepEqual(decisionCommand("fac-1", { decision: "flesh_out", plan: "fac-1", node: "web.map" }, allowed, null).command, {
    say: { place: "fac-1", text: "Flesh out the plat map's box `web.map`: plan its code items and rules." },
  });
});

test("decisionCommand approves only the offer remembered when the map loaded", () => {
  const ask = "fac-1/approve-brief/3";
  const approve = { decision: "approve", plan: "fac-1", deliverable: 2, sha256: "ab" };
  assert.deepEqual(decisionCommand("fac-1", approve, allowList(true, ask, 2), ask), {
    command: { approve: { card: "fac-1", ask } },
    sent: "Approved D2's plan.",
  });
  assert.ok("refused" in decisionCommand("fac-1", approve, allowList(true, null, 2), null), "no offer was open");
  assert.ok("refused" in decisionCommand("fac-1", { ...approve, deliverable: 1 }, allowList(true, ask, 2), ask));
  assert.ok("refused" in decisionCommand("fac-1", { decision: "flesh_out", node: "a" }, allowList(false, null, 1), null));
  assert.ok("refused" in decisionCommand("fac-1", { decision: "fix_code", plan: "fac-1", deliverable: 2 }, allowList(true, ask, 2), ask));
});
