import assert from "node:assert/strict";
import test from "node:test";
import { importWebModule } from "../test-import.mjs";

const { closestQuotas, elapsedPercent, quotaReading } = await importWebModule(new URL("./quota.ts", import.meta.url));
const { poolStatusWords } = await importWebModule(new URL("./Usage.tsx", import.meta.url));

test("month quota readings and sidebar closestQuotas use server-computed length_ms", () => {
  const resetMs = Date.UTC(2027, 3, 1, 0, 0, 0); // 31-day March
  const nowMs = Date.UTC(2027, 2, 16, 12, 0, 0); // exactly half of March
  const share = {
    pool_id: "vibe",
    cli: "vibe",
    window: "month",
    percent: 40,
    ends_percent: 80,
    reached: false,
    stale: false,
    reset_ms: resetMs,
    length_ms: 31 * 86_400_000,
  };
  assert.equal(Math.round(elapsedPercent(share, nowMs)), 50);
  const reading = quotaReading(share, nowMs, false);
  assert.equal(reading.words, "40%");
  assert.equal(reading.tone, "ok");
  const closest = closestQuotas([share], nowMs);
  assert.equal(closest.length, 1);
  assert.equal(closest[0].label, "Vibe mo");
  // Missing length_ms on month fails cleanly to null elapsed tick instead of guessing a constant length.
  assert.equal(elapsedPercent({ ...share, length_ms: undefined }, nowMs), null);
});

test("poolStatusWords reports Vibe auth and billing issue only for ready or unavailable", () => {
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "missing", vibeIssue: "ignored" }),
    "not signed in: mork login vibe");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "expired", vibeIssue: "ignored" }),
    "sign-in expired: mork login vibe");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "not-pro", vibeIssue: "ignored" }),
    "not on Vibe Pro");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "payg-blocked", vibeIssue: "ignored" }),
    "PAYG on or unverified (turn PAYG off)");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "identity-changed", vibeIssue: "ignored" }),
    "Vibe account changed; re-verifying");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "unavailable", vibeIssue: undefined }),
    "Vibe billing unavailable");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "unavailable", vibeIssue: "invalid Vibe initial_budget" }),
    "Vibe billing unavailable · invalid Vibe initial_budget");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "ready", vibeIssue: "Vibe billing currency is missing" }),
    "Vibe billing currency is missing");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "ready", vibeIssue: undefined }), null);
});
