import { countdown } from "./format";
import type { Share } from "./types";
import type { ProgressTone } from "./ui/ProgressBar";

// Window lengths match crates/engine/src/cli/limits.rs (`5h`, `week`, `fable` = 7 days).
const WINDOW_MS: Record<string, number> = {
  "5h": 5 * 3_600_000,
  week: 7 * 86_400_000,
  fable: 7 * 86_400_000,
};

export interface QuotaReading {
  stale: boolean;
  reached: boolean;
  percent: number | null;
  ends: number | null;
  hot: boolean;
  words: string;
  barPercent: number;
  tone: ProgressTone;
  tick: number | null;
  resetLeft: string | null;
}

// Matches crates/types/src/usage.rs prev_month_ms: one UTC calendar month before `resetMs`, clamping end-of-month days.
export function prevMonthMs(resetMs: number): number {
  const d = new Date(resetMs);
  const year = d.getUTCMonth() === 0 ? d.getUTCFullYear() - 1 : d.getUTCFullYear();
  const month = d.getUTCMonth() === 0 ? 11 : d.getUTCMonth() - 1;
  const daysInMonth = new Date(Date.UTC(year, month + 1, 0)).getUTCDate();
  const day = Math.min(d.getUTCDate(), daysInMonth);
  return Date.UTC(year, month, day, d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds());
}

// The provider's window start, from its reset and calendar or nominal length, and the effective reset it runs to.
function effectiveWindow(w: Share, nowMs: number): { start: number; end: number } | null {
  if (w.reset_ms == null) return null;
  const start = w.window === "month"
    ? prevMonthMs(w.reset_ms)
    : WINDOW_MS[w.window] !== undefined
      ? w.reset_ms - WINDOW_MS[w.window]
      : null;
  if (start === null) return null;
  return { start, end: effectiveReset(w, nowMs) ?? w.reset_ms };
}

/** The share gone of the window from the provider's start to the effective reset: live with the clock. */
export function elapsedPercent(w: Share, nowMs: number): number | null {
  const window = w.reset_ms != null && w.reset_ms > nowMs ? effectiveWindow(w, nowMs) : null;
  if (window === null) return null;
  const gone = nowMs - window.start;
  const span = window.end - window.start;
  return gone > 0 && gone < span ? (gone / span) * 100 : null;
}

export function effectiveReset(w: Share, nowMs: number): number | null {
  const reported = w.reset_ms;
  const early = w.early_reset_ms;
  if (early == null || early <= nowMs) return reported ?? null;
  return reported == null || reported <= nowMs ? early : Math.min(reported, early);
}

/** Shared pace, tone, tick, and reset reading for a quota window. */
export function quotaReading(w: Share, nowMs: number, signedOut = w.signed_out === true): QuotaReading {
  const stale = w.stale || (w.reset_ms != null && w.reset_ms <= nowMs);
  const reached = w.reached && !stale;
  const percent = stale || w.percent === null ? null : w.percent;
  const ends = stale ? null : (w.ends_percent ?? null);
  const hot = reached || (ends !== null && ends > 100);
  const words = stale ? "stale" : reached ? "reached" : percent !== null ? `${percent}%` : "?";
  const barPercent = reached ? 100 : (percent ?? 0);
  const tone: ProgressTone = hot ? "hot" : ends !== null && !signedOut ? "ok" : "neutral";
  const tick = stale ? null : elapsedPercent(w, nowMs);
  const reset = effectiveReset(w, nowMs);
  const showReset = w.window !== "fable" || (w.early_reset_ms != null && w.early_reset_ms > nowMs);
  const resetLeft = showReset && reset != null && reset > nowMs ? countdown(reset - nowMs) : null;
  return { stale, reached, percent, ends, hot, words, barPercent, tone, tick, resetLeft };
}

const WINDOW_WORDS: Record<string, string> = { "5h": "5h", week: "wk", fable: "fable", month: "mo" };

// A Claude pool goes by its whole label (`Claude max`), since several can run at once; others by their last word.
function poolLabel(w: Share): string {
  const words = w.cli.split(" ");
  const name = w.pool_id.startsWith("claude ") ? w.cli : (words[words.length - 1] ?? w.cli);
  return `${name.charAt(0).toUpperCase()}${name.slice(1)}`;
}

// When use reaches 100% at the projection's rate from now: a seeded 5h projection is not linear from its start.
function runsOutIn(w: Share, ends: number | null, nowMs: number): number | null {
  const window = effectiveWindow(w, nowMs);
  const used = w.percent ?? 0;
  if (ends === null || ends <= 100 || window === null || window.end <= nowMs) return null;
  return ((100 - used) / (ends - used)) * (window.end - nowMs);
}

/** Ranks up to three current windows by confirmed exhaustion, forecast exhaustion time, then projected usage. */
export function closestQuotas(shares: Share[], nowMs: number) {
  return shares
    .filter((w) => w.signed_out !== true && WINDOW_WORDS[w.window] !== undefined)
    .map((w) => ({ w, q: quotaReading(w, nowMs, false) }))
    .filter(({ q }) => !q.stale && q.words !== "?")
    .map((row) => ({ ...row, out: runsOutIn(row.w, row.q.ends, nowMs) }))
    .sort((a, b) =>
      Number(b.q.reached) - Number(a.q.reached) ||
      (a.out ?? Infinity) - (b.out ?? Infinity) ||
      (b.q.ends ?? b.q.barPercent) - (a.q.ends ?? a.q.barPercent))
    .slice(0, 3)
    .map(({ w, q }) => ({ key: `${w.pool_id}\0${w.window}`, label: `${poolLabel(w)} ${WINDOW_WORDS[w.window]}`, reading: q }));
}
