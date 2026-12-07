import assert from "node:assert/strict";
import { test } from "node:test";
import { importWebModule } from "../test-import.mjs";

const { allowList, decisionCommand, readyStep } = await importWebModule(new URL("./PlatMap.tsx", import.meta.url));

const none = { approve: null, mismatch: null };

test("allowList offers comments while the card is live and Approve only on its open plan offer", () => {
  assert.deepEqual(allowList(true, none, 2), ["request_changes", "flesh_out"]);
  assert.deepEqual(allowList(true, { ...none, approve: "fac-1/approve-brief/3" }, 2), ["request_changes", "flesh_out", "approve:2"]);
  assert.deepEqual(allowList(false, none, 1), []);
});

test("decisionCommand sends the dock's comments and box as the operator's room message", () => {
  const allowed = allowList(true, none, 1);
  const comments = "@box web.map\nKeep the frame";
  assert.deepEqual(decisionCommand("fac-1", { decision: "request_changes", plan: "fac-1", deliverable: 1, comments }, allowed, none), {
    command: { say: { place: "fac-1", text: "From the plat map, D1:\n\n@box web.map\nKeep the frame" } },
    sent: "Sent your comments to fac-1's room.",
  });
  const plain = decisionCommand("fac-1", { decision: "request_changes", plan: "fac-1", deliverable: null, comments }, allowed, none);
  assert.equal(plain.command.say.text, "From the plat map:\n\n@box web.map\nKeep the frame");
  assert.ok("refused" in decisionCommand("fac-1", { decision: "request_changes", comments: "  " }, allowed, none));
  assert.deepEqual(decisionCommand("fac-1", { decision: "flesh_out", plan: "fac-1", node: "web.map" }, allowed, none).command, {
    say: { place: "fac-1", text: "Flesh out the plat map's box `web.map`: plan its code items and rules." },
  });
});

test("decisionCommand approves only the offer remembered when the map loaded", () => {
  const ask = "fac-1/approve-brief/3";
  const asks = { ...none, approve: ask };
  const approve = { decision: "approve", plan: "fac-1", deliverable: 2, sha256: "ab" };
  assert.deepEqual(decisionCommand("fac-1", approve, allowList(true, asks, 2), asks), {
    command: { approve: { card: "fac-1", ask } },
    sent: "Approved D2's plan.",
  });
  assert.ok("refused" in decisionCommand("fac-1", approve, allowList(true, none, 2), none), "no offer was open");
  assert.ok("refused" in decisionCommand("fac-1", { ...approve, deliverable: 1 }, allowList(true, asks, 2), asks));
  assert.ok("refused" in decisionCommand("fac-1", { decision: "flesh_out", node: "a" }, allowList(false, none, 1), none));
  assert.ok("refused" in decisionCommand("fac-1", { decision: "fix_code", plan: "fac-1", deliverable: 2 }, allowList(true, asks, 2), asks));
});

test("the mismatch ask offers Fix code and Accept & amend map, each answering the ask remembered when the map loaded", () => {
  const ask = "fac-1/plat-mismatch/2";
  const asks = { ...none, mismatch: ask };
  const allowed = allowList(true, asks, 2);
  assert.deepEqual(allowed, ["request_changes", "flesh_out", "fix_code:2", "accept_amend:2"]);
  assert.deepEqual(decisionCommand("fac-1", { decision: "fix_code", plan: "fac-1", deliverable: 2 }, allowed, asks), {
    command: { "plat.mismatch": { card: "fac-1", ask, choice: "fix" } },
    sent: "Sent D2's mismatches to fac-1's builder to fix.",
  });
  assert.deepEqual(decisionCommand("fac-1", { decision: "accept_amend", plan: "fac-1", deliverable: 2 }, allowed, asks), {
    command: { "plat.mismatch": { card: "fac-1", ask, choice: "amend" } },
    sent: "Amending D2's plat plan to the built code.",
  });
  assert.ok("refused" in decisionCommand("fac-1", { decision: "fix_code", plan: "fac-1", deliverable: null }, allowed, asks), "no tab");
  assert.ok("refused" in decisionCommand("fac-1", { decision: "accept_amend", plan: "fac-1", deliverable: 1 }, allowed, asks));
  assert.ok("refused" in decisionCommand("fac-1", { decision: "accept_amend", plan: "fac-1", deliverable: 2 }, allowList(true, none, 2), none));
});

test("readyStep allows an ask's decisions only on the served copy they were read with", () => {
  const asks = { ...none, approve: "fac-1/approve-brief/4" };
  const wanted = { allowed: allowList(true, asks, 1), asks };
  assert.equal(readyStep("new", "new", wanted, false), wanted);
  assert.equal(readyStep(null, null, wanted, false), wanted, "no plan served, and none shown");
  assert.equal(readyStep("old", "new", wanted, false), "reload", "the frame loaded before the copy was rewritten");
  assert.deepEqual(readyStep("old", "new", wanted, true), { allowed: ["request_changes", "flesh_out"], asks: none });
});
