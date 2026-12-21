import assert from "node:assert/strict";
import test from "node:test";
import { importWebModule } from "../test-import.mjs";

const { closestQuotas, elapsedPercent, prevMonthMs, quotaReading } = await importWebModule(new URL("./quota.ts", import.meta.url));
const { poolStatusWords } = await importWebModule(new URL("./Usage.tsx", import.meta.url));

test("prevMonthMs uses UTC calendar months with end-of-month clamping", () => {
  assert.equal(prevMonthMs(Date.UTC(2027, 2, 31, 12, 0, 0)), Date.UTC(2027, 1, 28, 12, 0, 0));
  assert.equal(prevMonthMs(Date.UTC(2028, 2, 31, 12, 0, 0)), Date.UTC(2028, 1, 29, 12, 0, 0));
  assert.equal(prevMonthMs(Date.UTC(2027, 0, 15, 0, 0, 0)), Date.UTC(2026, 11, 15, 0, 0, 0));
});

test("month quota readings and sidebar closestQuotas handle Vibe monthly windows", () => {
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
  };
  assert.equal(Math.round(elapsedPercent(share, nowMs)), 50);
  const reading = quotaReading(share, nowMs, false);
  assert.equal(reading.words, "40%");
  assert.equal(reading.tone, "ok");
  const closest = closestQuotas([share], nowMs);
  assert.equal(closest.length, 1);
  assert.equal(closest[0].label, "Vibe mo");
});

test("poolStatusWords reports Vibe auth and calibration recovery actions", () => {
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "missing", uncalibrated: true }),
    "not signed in: mork login vibe · uncalibrated: set [pools.vibe].points_per_dollar");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "expired", uncalibrated: false }),
    "sign-in expired: mork login vibe");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "not-pro", uncalibrated: false }),
    "not on Vibe Pro");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "payg-blocked", uncalibrated: false }),
    "PAYG on or unverified (turn PAYG off)");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "ready", uncalibrated: true }),
    "uncalibrated: set [pools.vibe].points_per_dollar");
  assert.equal(poolStatusWords({ id: "vibe", auth: undefined, vibeAuth: "ready", uncalibrated: false }), null);
});
