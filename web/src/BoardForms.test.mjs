import assert from "node:assert/strict";
import test from "node:test";
import { importWebModule } from "../test-import.mjs";

const { levelFlags } = await importWebModule(new URL("./BoardForms.tsx", import.meta.url));

const [off, delegated, selfSustained] = [{ off: true }, { delegated: true }, { "self-sustained": true }];

test("a start names no level when the chosen one is the level the card takes anyway", () => {
  for (const level of [0, 1, 2]) assert.deepEqual(levelFlags(level, level), {});
});

test("a start names the chosen level over a different last run's or project auto's", () => {
  assert.deepEqual(levelFlags(0, 1), off);
  assert.deepEqual(levelFlags(0, 2), off);
  assert.deepEqual(levelFlags(1, 0), delegated);
  assert.deepEqual(levelFlags(1, 2), delegated);
  assert.deepEqual(levelFlags(2, 0), selfSustained);
  assert.deepEqual(levelFlags(2, 1), selfSustained);
});
