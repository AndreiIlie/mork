import { useState } from "react";
import { countdown, dollars, plural } from "./format";
import { RefusalLine, useHandOffers } from "./offers";
import { EarlyReset } from "./EarlyReset";
import { effectiveReset, quotaReading } from "./quota";
import type { ClaudeAuth, DayBurn, PoolView, RecentBurn, ResetEntry, Screen, Share, Stance, VibeAuth } from "./types";
import { Button } from "./ui/Button";
import { ChartLayout } from "./ui/ChartLayout";
import { type Kpi, KpiStrip } from "./ui/Kpi";
import { List, Row } from "./ui/List";
import { ProgressBar } from "./ui/ProgressBar";
import { SectionHead } from "./ui/Section";
import { Segmented } from "./ui/Segmented";

const MONO = "font-mono text-label-12 tabular-nums";
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function money(cents: number, unknown: boolean): string {
  return `${dollars(cents)}${unknown ? " + ?" : ""}`;
}

function dayLabel(d: DayBurn, tzOffsetMin: number): string {
  const at = new Date(d.day_ms + tzOffsetMin * 60_000);
  return `${MONTHS[at.getUTCMonth()]} ${at.getUTCDate()}`;
}

function shortDayLabel(d: DayBurn, tzOffsetMin: number): string {
  const at = new Date(d.day_ms + tzOffsetMin * 60_000);
  const day = at.getUTCDate();
  return day === 1 ? `${at.getUTCMonth() + 1}/1` : String(day);
}

export function spendKpis(burn: RecentBurn | null): Kpi[] {
  return [
    { label: "7-Day Spend", value: burn === null ? "?" : money(burn.total_cents, burn.unknown), sub: "last 7 days, every seat" },
    {
      label: "Average / Card",
      value: burn?.average_cents !== undefined ? dollars(burn.average_cents) : "?",
      sub: burn === null ? "" : `over ${burn.ended_cards} ended ${plural(burn.ended_cards, "card", "cards")}`,
    },
  ];
}

function kpis(burn: RecentBurn | null, shares: Share[], nowMs: number): Kpi[] {
  const left = burn?.cards_left;
  const pool = left === undefined ? undefined : shares.find((s) => s.pool_id === left.pool_id && s.window === left.window);
  const deadline = pool && effectiveReset(pool, nowMs);
  const resets = deadline != null && deadline > nowMs ? ` · resets in ${countdown(deadline - nowMs)}` : "";
  return [
    ...spendKpis(burn),
    {
      label: "Cards Left",
      value: left !== undefined ? `~${left.cards}` : "?",
      sub: left !== undefined ? `on ${left.pool} ${left.window}${resets}` : "no estimate yet",
    },
  ];
}

export function SpendChart({ days, tzOffsetMin }: { days: DayBurn[]; tzOffsetMin: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const shown = days[hover ?? days.length - 1];
  const max = Math.max(1, ...days.map((d) => d.cents));
  const top = Math.ceil(max / 1000) * 1000;
  const labels = days.map((d) => ({ full: dayLabel(d, tzOffsetMin), short: shortDayLabel(d, tzOffsetMin) }));

  return (
    <section className="border border-gray-400 px-edge py-3">
      <div className="mb-2 flex flex-wrap items-center gap-x-3 gap-y-1">
        <h2 className="text-heading-14 text-gray-1000">Daily Spend & Landed Cards</h2>
        <span className="text-label-12 text-gray-700">Last 14 days · bars are dollars, numbers are cards landed</span>
        {shown !== undefined && (
          <span className={`ml-auto ${MONO} text-gray-1000`}>
            {dayLabel(shown, tzOffsetMin)}: {money(shown.cents, shown.unknown)} · {shown.landed} landed
          </span>
        )}
      </div>
      <ChartLayout yLabels={[dollars(top), "$0"]} xLabels={labels} height={72} headroom xAlign="columns">
        <div className="flex h-full items-end" onMouseLeave={() => setHover(null)}>
          {days.map((d, i) => {
            const on = hover === null ? i === days.length - 1 : i === hover;
            return (
              <div
                key={d.day_ms}
                className="flex h-full min-w-0 flex-1 cursor-default flex-col items-center justify-end"
                onMouseEnter={() => setHover(i)}
              >
                <span className={`shrink-0 ${on ? "text-gray-1000" : "text-gray-700"}`}>{d.landed}</span>
                {d.cents > 0 && (
                  <div
                    className={`w-[64%] shrink-0 ${on ? "bg-gray-1000" : "bg-gray-500"}`}
                    style={{ height: `max(2px, ${(d.cents * 100) / top}%)` }}
                  />
                )}
              </div>
            );
          })}
        </div>
      </ChartLayout>
    </section>
  );
}

function PromptCacheHit({ burn }: { burn: RecentBurn | null }) {
  return (
    <section>
      <SectionHead title="Prompt Cache Hit" right={<span className="text-label-12 text-gray-700">Last 7 days</span>} />
      {burn === null || burn.cache_by_model.length === 0 ? (
        <p className="text-label-13 text-gray-700">{burn === null ? "Loading…" : "?"}</p>
      ) : (
        <List>
          {burn.cache_by_model.map(({ cli, model, cache_hit_percent }) => (
            <Row key={`${cli}\0${model}`}>
              <span className="shrink-0 text-gray-700">{cli}</span>
              <span className="min-w-0 flex-1 break-all">{model}</span>
              <span className={MONO}>{cache_hit_percent === undefined ? "?" : `${cache_hit_percent}%`}</span>
            </Row>
          ))}
        </List>
      )}
    </section>
  );
}

interface PoolGroup {
  id: string;
  name: string;
  readAgo: string | null;
  auth: ClaudeAuth | undefined;
  vibeAuth: VibeAuth | undefined;
  vibeIssue: string | undefined;
  windows: Share[];
}

// Pool sign-in and Vibe billing status from PoolView.
function groupPools(shares: Share[], views: PoolView[]): PoolGroup[] {
  const groups = new Map<string, PoolGroup>();
  const viewOf = (id: string) => views.find((v) => v.id === id);
  for (const share of shares) {
    const pool = groups.get(share.pool_id);
    if (pool !== undefined) {
      pool.windows.push(share);
    } else {
      const v = viewOf(share.pool_id);
      groups.set(share.pool_id, {
        id: share.pool_id,
        name: share.cli,
        readAgo: null,
        auth: v?.auth,
        vibeAuth: v?.vibe_auth,
        vibeIssue: v?.vibe_issue,
        windows: [share],
      });
    }
  }
  for (const g of groups.values()) {
    g.readAgo = g.windows.find((w) => w.read_ago != null)?.read_ago ?? null;
  }
  for (const pool of views.filter((v) => v.unread)) {
    if (!groups.has(pool.id)) {
      groups.set(pool.id, {
        id: pool.id,
        name: pool.name,
        readAgo: null,
        auth: pool.auth,
        vibeAuth: pool.vibe_auth,
        vibeIssue: pool.vibe_issue,
        windows: [],
      });
    }
  }
  return [...groups.values()];
}

function authOff(g: PoolGroup): boolean {
  return (g.auth !== undefined && g.auth !== "ready") || (g.vibeAuth !== undefined && g.vibeAuth !== "ready");
}

// What a Claude or Vibe pool's sign-in or billing needs, naming the command or reason.
export function poolStatusWords(g: Pick<PoolGroup, "id" | "auth" | "vibeAuth" | "vibeIssue">): string | null {
  const parts: string[] = [];
  if (g.auth !== undefined) {
    const login = `mork login claude ${g.id.replace(/^claude /, "")}`;
    if (g.auth === "missing") parts.push(`not signed in: ${login}`);
    else if (g.auth === "expired") parts.push(`sign-in expired: ${login}`);
    else if (g.auth === "duplicate") parts.push("same account as another pool");
  }
  if (g.vibeAuth !== undefined) {
    if (g.vibeAuth === "missing") parts.push("not signed in: mork login vibe");
    else if (g.vibeAuth === "expired") parts.push("sign-in expired: mork login vibe");
    else if (g.vibeAuth === "not-pro") parts.push("not on Vibe Pro");
    else if (g.vibeAuth === "payg-blocked") parts.push("PAYG on or unverified (turn PAYG off)");
    else if (g.vibeAuth === "identity-changed") parts.push("Vibe account changed; re-verifying");
    else if (g.vibeAuth === "unavailable") {
      parts.push("Vibe billing unavailable");
      if (g.vibeIssue !== undefined) parts.push(g.vibeIssue);
    } else if (g.vibeAuth === "ready" && g.vibeIssue !== undefined) {
      parts.push(g.vibeIssue);
    }
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

const STANCE_WORDS = ["Burn", "Normal", "Save", "Skip"] as const;
type StanceWord = (typeof STANCE_WORDS)[number];

interface Held {
  stance: Stance;
  untilMs: number | null;
}

function wordOf(stance: Stance | null): StanceWord {
  return stance === null ? "Normal" : stance === "burn" ? "Burn" : stance === "save" ? "Save" : "Skip";
}

// A stance past its expiry is normal again, though the screen that carried it may be older than the clock.
function heldOn(pool: PoolView | undefined, nowMs: number): Held | null {
  if (pool?.stance === undefined) return null;
  const untilMs = pool.until_ms ?? null;
  return untilMs !== null && untilMs <= nowMs ? null : { stance: pool.stance, untilMs };
}

function WindowRow({ w, signedOut, nowMs }: { w: Share; signedOut: boolean; nowMs: number }) {
  const q = quotaReading(w, nowMs, signedOut);
  return (
    <Row indent={1}>
      <span className={`w-12 shrink-0 ${MONO} text-gray-700`}>{w.window}</span>
      <span className="min-w-0 flex-1">
        <ProgressBar percent={q.barPercent} tone={q.tone} tick={q.tick} height={6} />
      </span>
      <span className={`w-[60px] shrink-0 text-right ${MONO} ${q.hot ? "text-amber-700" : signedOut || q.stale ? "text-gray-900" : "text-gray-1000"}`}>
        {q.words}
      </span>
      <span className={`w-[52px] shrink-0 text-right ${MONO} ${q.hot ? "text-amber-700" : "text-gray-700"}`}>
        {q.ends !== null ? `→${q.ends}%` : ""}
      </span>
      <span className={`hidden w-[136px] shrink-0 text-right sm:block ${MONO} text-gray-700`}>
        {q.resetLeft !== null ? `resets in ${q.resetLeft}` : ""}
      </span>
    </Row>
  );
}

function StanceStatus({ held, nowMs }: { held: Held; nowMs: number }) {
  return (
    <span className="text-label-12 text-gray-700">
      <span className="font-mono text-gray-1000">{held.stance}</span>
      {" · "}
      {held.untilMs !== null ? `until reset in ${countdown(held.untilMs - nowMs)}` : "until changed"}
    </span>
  );
}

function AnnouncedReset({ reset, nowMs }: { reset: ResetEntry; nowMs: number }) {
  const when = new Date(reset.at_ms).toLocaleString();
  return (
    <span className="text-label-12 text-gray-700" title={reset.note === undefined ? when : `${when} · ${reset.note}`}>
      announced reset in {countdown(reset.at_ms - nowMs)}
      {reset.url !== undefined && (
        <>
          {" · "}
          <a
            href={reset.url}
            target="_blank"
            rel="noreferrer"
            className="text-gray-1000 underline decoration-gray-500 underline-offset-2 hover:decoration-gray-1000"
          >
            source
          </a>
        </>
      )}
    </span>
  );
}

function StanceRow({ held, resetKnown, untilOn, off, onPick, onUntil }: {
  held: Held | null;
  resetKnown: boolean;
  untilOn: boolean;
  off: boolean;
  onPick: (word: StanceWord) => void;
  onUntil: () => void;
}) {
  return (
    <Row indent={1}>
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-2">
        <span className={`w-12 shrink-0 ${MONO} text-gray-700`}>stance</span>
        <Segmented compact options={STANCE_WORDS} value={wordOf(held?.stance ?? null)} onChange={onPick} disabled={() => off} />
        <Button
          tier="secondary"
          size="sm"
          pressed={untilOn}
          disabled={off || !resetKnown}
          title={resetKnown ? "End the stance at the pool's reset" : "No reset is known for this pool"}
          onClick={onUntil}
        >
          Until reset
        </Button>
      </div>
    </Row>
  );
}

function AccountQuotas({ shares, pools: held, nowMs, live }: { shares: Share[]; pools: PoolView[]; nowMs: number; live: boolean }) {
  const { pending, refusals, press } = useHandOffers();
  const [untilPref, setUntilPref] = useState<Record<string, boolean>>({});
  const pools = groupPools(shares, held);
  const busy = Object.keys(pending).length > 0;

  // Until reset is a choice made before a stance is held: it rides on the next pick, and is the held stance's own once set.
  const send = (g: PoolGroup, word: StanceWord, until: boolean) => {
    const stance = word.toLowerCase();
    const command = { stance: { pool: g.id, stance, "until-reset": until && stance !== "normal" } };
    press(`${g.id}\0stance`, { label: word, command });
  };

  return (
    <div className="min-w-0">
      <SectionHead title="Account Quotas" right={<span className="text-label-12 text-gray-700">tick = window elapsed</span>} />
      {pools.length === 0 ? (
        <p className="text-label-13 text-gray-700">No usage pools reported yet.</p>
      ) : (
        <List>
          {pools.map((p) => {
            const view = held.find((v) => v.id === p.id);
            const canReset = view?.can_reset === true;
            const stance = heldOn(view, nowMs);
            const announced = view?.feed_reset !== undefined && view.feed_reset.at_ms > nowMs ? view.feed_reset : null;
            // The engine's own weekly reset, so the button is offered for the pools the command accepts it for.
            const resetKnown = view?.reset_ms != null && view.reset_ms > nowMs;
            // Until reset counts only while a reset is ahead, so no pick sends one the engine would refuse.
            const untilOn = resetKnown && (stance !== null ? stance.untilMs !== null : untilPref[p.id] === true);
            const off = authOff(p);
            const auth = poolStatusWords(p);
            return (
              <div key={p.id} className="divide-y divide-gray-400">
                <Row
                  actions={canReset ? (
                    <EarlyReset name={p.name} deadline={view?.early_reset_ms} disabled={!live || busy}
                      nowMs={nowMs} save={(at) => press(`${p.id}\0reset`, {
                        label: at === null ? "Clear" : "Set",
                        command: { "pool.reset": { pool: p.id, timestamp: at === null ? "clear" : new Date(at).toISOString() } },
                      })} />
                  ) : undefined}
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-3">
                      <span className={`text-label-14 ${off ? "text-gray-900" : "text-gray-1000"}`}>{p.name}</span>
                      {auth !== null && <span className="text-label-12 text-gray-700">{auth}</span>}
                      {p.readAgo !== null && <span className="text-label-12 text-gray-700">read {p.readAgo} ago</span>}
                      {stance !== null && <StanceStatus held={stance} nowMs={nowMs} />}
                      {announced !== null && <AnnouncedReset reset={announced} nowMs={nowMs} />}
                    </div>
                    <RefusalLine refusal={refusals[`${p.id}\0reset`] ?? null} className="mt-1" />
                    <RefusalLine refusal={refusals[`${p.id}\0stance`] ?? null} className="mt-1" />
                  </div>
                </Row>
                {p.windows.length === 0 ? (
                  <Row indent={1}>
                    <span className="text-label-13 text-gray-700">no reading</span>
                  </Row>
                ) : (
                  p.windows.map((w) => <WindowRow key={w.window} w={w} signedOut={off} nowMs={nowMs} />)
                )}
                <StanceRow
                  held={stance}
                  resetKnown={resetKnown}
                  untilOn={untilOn}
                  off={!live || busy}
                  onPick={(word) => send(p, word, untilOn)}
                  onUntil={() =>
                    stance === null
                      ? setUntilPref((all) => ({ ...all, [p.id]: !untilOn }))
                      : send(p, wordOf(stance.stance), stance.untilMs === null)
                  }
                />
              </div>
            );
          })}
        </List>
      )}
      {pools.length > 0 && (
        <p className="mt-3 text-label-12 text-gray-700">
          Burn sets the pool&apos;s price weight to 0.2 (ignoring pace) and counts the pool as full for auto passes. Save doubles the pool&apos;s price weight and counts
          the pool as having no spare for auto passes. Skip closes the pool. Burn can open a Codex or agy pool without a weekly reading, subject to
          the other pool limits; a signed-in, priced Claude pool opens without one at normal pace. Vibe never opens without a verified, fresh Pro and PAYG-off monthly reading.
        </p>
      )}
    </div>
  );
}

function BurnByRole({ burn }: { burn: RecentBurn | null }) {
  return (
    <div className="min-w-0">
      <SectionHead title="Burn by Role" right={<span className="text-label-12 text-gray-700">Last 7 days</span>} />
      {burn === null ? (
        <p className="text-label-13 text-gray-700">Loading…</p>
      ) : burn.roles.length === 0 ? (
        <p className="text-label-13 text-gray-700">No burn recorded in the last 7 days.</p>
      ) : (
        <List>
          {burn.roles.map((r, i) => {
            const share = burn.total_cents > 0 ? Math.round((r.cents * 100) / burn.total_cents) : 0;
            return (
              <Row key={r.role}>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-3">
                    <span className="text-label-14 text-gray-1000">{r.role}</span>
                    <span className={`ml-auto ${MONO} text-gray-1000`}>{money(r.cents, r.unknown)}</span>
                    <span className={`w-9 text-right ${MONO} text-gray-700`}>{share}%</span>
                  </span>
                  <span className="mt-2 block">
                    <ProgressBar percent={share} tone={i === 0 ? "strong" : "neutral"} />
                  </span>
                </span>
              </Row>
            );
          })}
        </List>
      )}
    </div>
  );
}

export function Usage({
  screen,
  burn,
  burnError,
  nowMs,
  live,
}: {
  screen: Screen;
  burn: RecentBurn | null;
  burnError: string | null;
  nowMs: number;
  live: boolean;
}) {
  const days = burn?.daily ?? [];
  return (
    <>
      <RefusalLine refusal={burnError} className="mb-3" />
      <div className="flex flex-col gap-8">
        <KpiStrip items={kpis(burn, screen.top.usage, nowMs)} />
        <div className="grid grid-cols-1 gap-gutter xl:grid-cols-2">
          <AccountQuotas shares={screen.top.usage} pools={screen.top.pools ?? []} nowMs={nowMs} live={live} />
          <BurnByRole burn={burn} />
        </div>
        {days.length > 0 && <SpendChart days={days} tzOffsetMin={screen.tz_offset_min} />}
        <PromptCacheHit burn={burn} />
      </div>
    </>
  );
}
