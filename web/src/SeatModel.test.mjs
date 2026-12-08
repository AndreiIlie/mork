import assert from "node:assert/strict";
import test from "node:test";
import { importWebModule } from "../test-import.mjs";

const { draftAccount, eligibleAccounts } = await importWebModule(new URL("./SeatModel.tsx", import.meta.url));

const fable = { cli: "claude", model: "claude-fable-5-2", label: "Fable 5.2" };
const max = { name: "max", label: "Claude Max", exclude_models: [] };
const team = { name: "team", label: "Claude Team", exclude_models: [fable.model] };
const accounts = [team, max];

test("the Account row offers only pools allowing the selected Claude model", () => {
  assert.deepEqual(eligibleAccounts(fable, accounts), [max]);
  assert.deepEqual(eligibleAccounts({ ...fable, model: "claude-opus-5-5" }, accounts), accounts);
});

test("switching from an excluded account waits for an explicit account choice", () => {
  const draft = { model: fable, effort: null, account: null };
  assert.equal(draftAccount(draft, { account: team }, accounts), null);
  assert.equal(draftAccount({ ...draft, account: max.name }, { account: team }, accounts), max.name);
  assert.equal(draftAccount({ ...draft, account: team.name }, { account: max }, accounts), null);
  assert.equal(draftAccount(draft, { account: max }, accounts), max.name);
  assert.equal(draftAccount(draft, undefined, accounts), max.name);
});
