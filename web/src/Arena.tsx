import { useState } from "react";
import { pairKey, scoresOf, startMatch, topicWords, useArena } from "./arena";
import { shortAge } from "./format";
import { RefusalLine } from "./offers";
import { PageLink, matchPath, navigate } from "./route";
import type { ArenaView, Color, MatchRow, Pair, Status, Topic, Vote } from "./types";
import { Button } from "./ui/Button";
import { Dot } from "./ui/Dot";
import { List, Row, type TableColumn } from "./ui/List";
import { PageHeader, PageScroll } from "./ui/Page";
import { SectionHead } from "./ui/Section";
import { Segmented } from "./ui/Segmented";

const whole = new Intl.NumberFormat("en-US");

export function elo(n: number): string {
  return whole.format(Math.round(n));
}

/** A signed whole number with a real minus sign. */
export function signed(n: number): string {
  const r = Math.round(n);
  return r > 0 ? `+${r}` : r < 0 ? `−${-r}` : "0";
}

export function money(dollars: number): string {
  return `$${dollars.toFixed(2)}`;
}

export function lines(added: number, removed: number): string {
  return `+${added} −${removed}`;
}

export function voteWords(vote: Vote): string {
  return vote === "tie" ? "Tie" : vote.toUpperCase();
}

export function topicStep(topic: Topic, rating: number): string {
  return `${topicWords(topic)} · step ${Math.floor(rating)}`;
}

/** Where loading stands while a read has no answer yet. */
export function readStatus(live: boolean, error: string | null): string {
  return !live ? "Offline" : error !== null ? "Unavailable" : "Loading…";
}

/** The leaderboard's model cell: model id with its effort, the CLI below, and an optional rank in front. */
export function Identity({ pair, rank }: { pair: Pair; rank?: number }) {
  return (
    <span className="inline-flex items-center gap-3">
      {rank !== undefined && <span className="w-4 text-right font-mono text-label-12 tabular-nums text-gray-700">{rank}</span>}
      <span>
        <span className="block text-gray-1000">
          {pair.model}<span className="ml-2 font-mono text-label-12 text-gray-900">{pair.effort}</span>
        </span>
        <span className="block text-label-12 text-gray-700">{pair.cli}</span>
      </span>
    </span>
  );
}

export function ArenaCrumbs({ here, mono = false }: { here: string; mono?: boolean }) {
  return (
    <>
      <PageLink to="/arena" className="text-gray-900 transition-colors hover:text-gray-1000">Arena</PageLink>
      <span className="text-gray-700">/</span>
      <span className={mono ? "font-mono" : undefined}>{here}</span>
    </>
  );
}

export function statusOf(status: Status, submitted: number, verdict: Vote | null): { color: Color; pulse: boolean; open: boolean; words: string } {
  if (status === "building") return { color: "green", pulse: true, open: true, words: `Building · ${submitted} of 2 submitted` };
  if (status === "checking") return { color: "green", pulse: true, open: true, words: `Checking · ${submitted} of 2 submitted` };
  if (status === "to-judge") return { color: "yellow", pulse: false, open: true, words: "To judge" };
  if (status === "cancelled") return { color: "grey", pulse: false, open: false, words: "Cancelled" };
  return { color: "grey", pulse: false, open: false, words: verdict === null || verdict === "tie" ? "Tie" : `${voteWords(verdict)} won` };
}

function Suggested({ view, status, live }: { view: ArenaView | null; status: string; live: boolean }) {
  const [pending, setPending] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const suggestion = view?.suggestion ?? null;
  const start = () => {
    setPending(true);
    setRefusal(null);
    startMatch({})
      .then((id) => navigate(matchPath(id)))
      .catch((e: unknown) => setRefusal(e instanceof Error ? e.message : String(e)))
      .finally(() => setPending(false));
  };
  const empty = view === null ? status
    : view.tasks.length === 0 ? "Nothing to suggest yet: no landed card has a rated builder."
    : "No unreplayed task sits at a step where two models trade places.";
  return (
    <section className="mb-8">
      <SectionHead title="Suggested Match" note="task and models stay hidden" />
      <List>
        <Row
          actions={
            <span className="flex shrink-0 items-center gap-2">
              <Button tier="secondary" size="sm" onClick={() => navigate("/arena/new")}>Set by hand</Button>
              {suggestion !== null && <Button tier="primary" size="sm" disabled={!live || pending} onClick={start}>Start match</Button>}
            </span>
          }
        >
          {suggestion === null ? (
            <span className="min-w-0 flex-1 text-label-13 text-gray-700">{empty}</span>
          ) : (
            <span className="min-w-0 flex-1">
              <span className="block text-label-14 text-gray-1000">Builder · {topicWords(suggestion.topic)} · step {suggestion.step}</span>
              <span className="mt-0.5 block text-label-12 text-gray-700">
                Two models close on {topicWords(suggestion.topic)}, at least one short on matches, at the step where the engine's choice between them flips.
              </span>
            </span>
          )}
        </Row>
      </List>
      <RefusalLine refusal={refusal} />
    </section>
  );
}

// From `xl` the row keeps one line of five columns; narrower, topic and status move under the task so it keeps its width.
function MatchLine({ m, nowMs }: { m: MatchRow; nowMs: number }) {
  const status = statusOf(m.status, m.submitted, m.verdict);
  return (
    <Row to={matchPath(m.id)}>
      <span className="grid min-w-0 flex-1 grid-cols-[96px_minmax(0,1fr)_72px] items-center gap-x-3 gap-y-1 xl:grid-cols-[96px_minmax(0,1fr)_140px_220px_72px]">
        <span className="font-mono text-label-13 font-medium text-gray-1000">{m.id}</span>
        <span className="min-w-0 truncate">
          <span className="font-mono text-label-13 text-gray-900">{m.card}</span>
          <span className="text-gray-700"> · </span>
          <span className="text-gray-1000">{m.name}</span>
        </span>
        <span className="col-start-2 flex min-w-0 items-center gap-3 xl:contents">
          <span className="shrink-0 text-label-13 text-gray-900">{topicStep(m.topic, m.rating)}</span>
          <span className="flex min-w-0 items-center gap-2">
            <Dot color={status.color} pulse={status.pulse} />
            <span className={`truncate font-mono text-label-12 ${status.open ? "text-gray-1000" : "text-gray-900"}`}>{status.words}</span>
          </span>
        </span>
        <span className="col-start-3 row-start-1 text-right font-mono text-label-12 tabular-nums text-gray-700 xl:col-start-5">{shortAge(nowMs - m.started_ms)}</span>
      </span>
    </Row>
  );
}

function Matches({ view, status, nowMs }: { view: ArenaView | null; status: string; nowMs: number }) {
  const matches = view?.matches ?? [];
  return (
    <section className="mb-8">
      <SectionHead title="Matches" note={view === null ? undefined : String(matches.length)} />
      {matches.length === 0 ? <p className="text-label-13 text-gray-700">{view === null ? status : "No matches yet."}</p> : (
        <List>{matches.map((m) => <MatchLine key={m.id} m={m} nowMs={nowMs} />)}</List>
      )}
    </section>
  );
}

const VENDORS = [
  { vendor: "anthropic", words: "Anthropic", fill: "bg-vendor-anthropic" },
  { vendor: "openai", words: "OpenAI", fill: "bg-vendor-openai" },
  { vendor: "google", words: "Google", fill: "bg-vendor-google" },
] as const;

function vendorFill(vendor: string | null): string {
  return VENDORS.find((v) => v.vendor === vendor)?.fill ?? "bg-gray-900";
}

function VendorLegend() {
  return (
    <div className="mb-3 flex items-center gap-5 text-label-12 text-gray-900" aria-label="Bar colour by vendor">
      {VENDORS.map((v) => (
        <span key={v.vendor} className="inline-flex items-center gap-2">
          <span aria-hidden="true" className={`inline-block size-2 ${v.fill}`} />
          {v.words}
        </span>
      ))}
    </div>
  );
}

/** One pair's Elo as a bar from 0 to the topic's top Elo, its number beside it in text ink. */
function EloBar({ value, top, vendor }: { value: number; top: number; vendor: string | null }) {
  const words = VENDORS.find((v) => v.vendor === vendor)?.words;
  return (
    <span className="flex w-[440px] items-center gap-3" title={`${words === undefined ? "" : `${words} · `}Elo ${elo(value)}`}>
      <span className="relative h-1.5 flex-1 bg-gray-200">
        <span className={`absolute inset-y-0 left-0 ${vendorFill(vendor)}`} style={{ width: `${top > 0 ? Math.max(0, (value / top) * 100) : 0}%` }} />
      </span>
      <span className="w-12 text-right font-mono tabular-nums text-gray-1000">{elo(value)}</span>
    </span>
  );
}

function scoreColumns(top: number): TableColumn[] {
  return [
    { label: "Model / effort", kind: "identity" },
    { label: `Elo · 0 to ${elo(top)}` },
    { label: "Since shipped", kind: "number" },
    { label: "Price / task", kind: "number" },
    { label: "Matches", kind: "number" },
  ];
}

function Scores({ view, status }: { view: ArenaView | null; status: string }) {
  const topics = view?.scores.map((t) => t.topic) ?? [];
  const [picked, setPicked] = useState<Topic | null>(null);
  const topic = picked !== null && topics.includes(picked) ? picked : topics[0];
  const rows = topic === undefined ? [] : scoresOf(view, topic);
  const top = Math.max(0, ...rows.map((r) => r.elo));
  const columns = scoreColumns(top);
  return (
    <section className="mb-8">
      <SectionHead
        title="Model Scores"
        note="Elo and API price per task"
        right={topic === undefined ? undefined : (
          <div role="group" aria-label="Builder topic">
            <Segmented compact options={topics} value={topic} onChange={setPicked} label={topicWords} />
          </div>
        )}
      />
      {rows.length === 0 ? <p className="text-label-13 text-gray-700">{view === null ? status : "No scored pairs."}</p> : (
        <>
          <VendorLegend />
          <List table={{ label: "Model Scores", columns }}>
            {rows.map((r, i) => (
              <Row key={pairKey(r.pair)} columns={columns} cells={[
                <Identity pair={r.pair} rank={i + 1} />,
                <EloBar value={r.elo} top={top} vendor={r.vendor} />,
                r.matches === 0 || r.shipped === null ? "" : <span className="text-gray-900">{signed(r.elo - r.shipped)}</span>,
                money(r.price),
                <span className={r.matches === 0 ? "text-gray-700" : "text-gray-1000"}>{r.matches}</span>,
              ]} />
            ))}
          </List>
          <p className="mt-2 text-label-12 text-gray-700">
            Rows with matches are this install's own and no release overwrites them; the rest are Mork's shipped starting table.
          </p>
        </>
      )}
    </section>
  );
}

/** The Arena's front page: the suggested match, every match, and this install's model scores. */
export function Arena({ live, nowMs, stamp }: { live: boolean; nowMs: number; stamp: number }) {
  const { data, error } = useArena(live, stamp);
  const status = readStatus(live, error);
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <PageHeader crumbs={<span>Workspace</span>} title="Arena" description="Blind builder matches you judge, and this install's model scores." />
      <PageScroll>
        {error !== null && <p role="alert" className="mb-3 text-label-13 text-red-900">{error}</p>}
        <Suggested view={data} status={status} live={live} />
        <Matches view={data} status={status} nowMs={nowMs} />
        <Scores view={data} status={status} />
      </PageScroll>
    </main>
  );
}
