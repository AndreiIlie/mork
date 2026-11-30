import { useState } from "react";
import { LaunchPicker, NewCard, StartStrip, pairKey } from "./BoardForms";
import { cardTarget, duration, plural, shortAge } from "./format";
import { ChevronIcon } from "./icons";
import { RefusalLine, useHandOffers } from "./offers";
import { PageLink, cardPath, settingsProjectPath } from "./route";
import type { AutoView, BoardGroup, BoardRow, BoardView, LookbackRead, MenuPair, MergeQueue, PlaceView, ProjectView, ReadView } from "./types";
import { Button } from "./ui/Button";
import { List, Row } from "./ui/List";
import { PageHeader, PageScroll } from "./ui/Page";
import { ProgressBar } from "./ui/ProgressBar";
import { SectionHead } from "./ui/Section";
import { Segmented } from "./ui/Segmented";
const ID = "min-w-[76px] max-w-[220px] shrink-0 truncate font-mono text-label-13 font-medium text-gray-1000";
const MONO = "font-mono text-label-12 tabular-nums";
const READ_LABEL: Record<LookbackRead, string> = { dream: "Dream", pulse: "Pulse", "deep-sweep": "Deep sweep" };

function MergeQueueSection({ queue, nowMs }: { queue: MergeQueue; nowMs: number }) {
  const place = `w-[76px] shrink-0 whitespace-nowrap ${MONO}`;
  return (
    <section>
      <SectionHead
        title="Merge Queue"
        note={`→ ${queue.base}`}
        right={<span className={`${MONO} text-gray-700`}>{queue.slot !== null ? "1 in slot" : "slot free"} · {queue.in_line} in line</span>}
      />
      <List>
        {queue.slot !== null ? (
          <Row to={cardPath(cardTarget(queue.slot[0]))}>
            <span className={`${place} text-gray-1000`}>In slot</span>
            <span title={queue.slot[0].id} className={ID}>{queue.slot[0].id}</span>
            <span className="min-w-0 flex-1 truncate text-label-14 text-gray-1000">{queue.slot[0].title}</span>
            <span className={`shrink-0 ${MONO} text-gray-900`}>{queue.slot[1]}</span>
          </Row>
        ) : (
          <Row>
            <span className={`${place} text-gray-1000`}>In slot</span>
            <span className="text-label-13 text-gray-700">Nobody in the slot</span>
          </Row>
        )}
        {queue.waiting.map(([r, at], i) => (
          <Row key={r.id} to={cardPath(cardTarget(r))}>
            <span className={`${place} text-gray-700`}>#{i + 1} in line</span>
            <span title={r.id} className={ID}>{r.id}</span>
            <span className="min-w-0 flex-1 truncate text-label-14 text-gray-900">{r.title}</span>
            <span className={`shrink-0 ${MONO} text-gray-900`}>waiting {duration(nowMs - at)}</span>
          </Row>
        ))}
      </List>
    </section>
  );
}

function lastRunText(row: ReadView, nowMs: number): string {
  if (row.last === null) return "none yet";
  const age = shortAge(nowMs - row.last.ended_ms);
  if (row.last.commits === null) return age;
  return `${age}, ${row.last.commits} ${plural(row.last.commits, "commit", "commits")} since`;
}

function autoPercent(auto: AutoView): number {
  if (auto.target === null) return 0;
  return Math.min(100, (auto.score * 100) / auto.target);
}

function LookBack({ project, rows, menu, nowMs, live }: { project: string; rows: ReadView[]; menu: MenuPair[]; nowMs: number; live: boolean }) {
  const { pending, refusals, press } = useHandOffers();
  const running = rows.some((r) => r.running !== null);
  const [selected, select] = useState<LookbackRead | null>(null);
  const [pair, setPair] = useState("");
  const chosen = menu.find((p) => pairKey(p) === pair);
  const start = () => {
    if (!selected || running || !chosen) return;
    const lookback = { project, read: selected, model: chosen.model, effort: chosen.effort, cli: chosen.cli };
    press(project, { label: READ_LABEL[selected], command: { lookback } }, () => select(null));
  };
  return (
    <section className="mt-gutter">
      <SectionHead title="Look back" />
      <RefusalLine refusal={refusals[project] ?? null} className="mb-2" />
      <List>
        {rows.map((r) => {
          const label = READ_LABEL[r.read];
          const auto = r.mode === "auto" && r.running === null ? r.auto ?? null : null;
          return (
            <Row
              key={r.read}
              actions={
                r.running !== null ? (
                  <PageLink to={cardPath(r.running)} className="font-mono text-label-12 text-gray-1000 hover:underline">{r.running}</PageLink>
                ) : running ? undefined : (
                  <Button tier="secondary" size="sm" disabled={!live || pending[project] !== undefined} title={`Look back: ${project} ${label.toLowerCase()}`}
                    pressed={selected === r.read} onClick={() => { select(selected === r.read ? null : r.read); setPair(""); }}>
                    {pending[project] === label ? `${label}…` : label}
                  </Button>
                )
              }
            >
              <span className="w-[112px] shrink-0 text-label-14 text-gray-1000">{label}</span>
              <PageLink
                to={settingsProjectPath(project)}
                className={`w-[88px] shrink-0 ${MONO} text-gray-700 underline-offset-[3px] hover:text-gray-1000 hover:underline`}
              >
                {r.mode}
              </PageLink>
              {r.running !== null ? (
                <span className="min-w-0 flex-1 truncate text-label-12 text-gray-700">running</span>
              ) : auto !== null ? (
                <div className="flex min-w-0 flex-1 flex-col gap-1.5">
                  <span className="truncate text-label-12 text-gray-700">last run {lastRunText(r, nowMs)}</span>
                  <div className="flex min-w-0 items-center gap-2.5">
                    {auto.target !== null && (
                      <span className="w-[104px] shrink-0">
                        <ProgressBar
                          percent={autoPercent(auto)}
                          tone={auto.active && auto.score >= auto.target && auto.waiting !== "below target" ? "strong" : "neutral"}
                          height={4}
                        />
                      </span>
                    )}
                    <span className={`min-w-0 truncate ${MONO} text-gray-900`}>
                      {auto.target !== null ? `${auto.score} / ${auto.target}` : `score ${auto.score}`}
                      {r.read === "deep-sweep" && " Pulses"}
                      {auto.waiting !== null && <span className="text-gray-700"> · {auto.waiting}</span>}
                    </span>
                  </div>
                </div>
              ) : (
                <span className="min-w-0 flex-1 truncate text-label-12 text-gray-700">last run {lastRunText(r, nowMs)}</span>
              )}
            </Row>
          );
        })}
      </List>
      {selected !== null && !running && <div className="flex flex-wrap items-center gap-3 bg-background-200 px-edge py-3">
        <LaunchPicker menu={menu} value={chosen ? pair : ""} onChange={setPair} disabled={!live || !!pending[project]} />
        <Button tier="ghost" disabled={!!pending[project]} onClick={() => select(null)}>Cancel</Button>
        <Button tier="primary" disabled={!live || !chosen || !!pending[project]} onClick={start}>Run {READ_LABEL[selected]}</Button>
      </div>}
    </section>
  );
}

interface StartSelection {
  id: string | null;
  view?: PlaceView;
  menu: MenuPair[];
  select: (id: string | null) => void;
}

function AreaRows({ group, startable, start, live }: { group: BoardGroup; startable: boolean; start: StartSelection; live: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Row onClick={() => setOpen((v) => !v)} expanded={open}>
        <ChevronIcon open={open} className="text-gray-900" />
        <span className="text-label-14 text-gray-1000">{group.name}</span>
        <span className={`ml-auto ${MONO} text-gray-900`}>{group.count}</span>
      </Row>
      {open &&
        group.cards.map((r: BoardRow) => (
          <div key={r.id}>
            <Row
              indent={1}
              to={r.ran ? cardPath(cardTarget(r)) : undefined}
              actions={
                startable && !r.room ? (
                  <Button tier="secondary" size="sm" pressed={start.id === r.id} disabled={!live} onClick={() => start.select(start.id === r.id ? null : r.id)}>
                    Start
                  </Button>
                ) : undefined
              }
            >
              <span title={r.id} className="min-w-[76px] max-w-[220px] shrink-0 truncate font-mono text-label-13 text-gray-900">
                {r.id}
              </span>
              <span className="min-w-0 flex-1 truncate text-label-14 text-gray-1000">{r.title}</span>
              {r.status !== undefined && <span className={`shrink-0 ${MONO} text-gray-700`}>{r.status}</span>}
            </Row>
            {startable && !r.room && start.id === r.id && <StartStrip card={r} view={start.view} menu={start.menu} live={live} onDone={() => start.select(null)} />}
          </div>
        ))}
    </>
  );
}

export function AutoDelegation({ project, auto, live, offers, compact }: {
  project: string; auto: boolean | undefined; live: boolean; offers: ReturnType<typeof useHandOffers>; compact?: boolean;
}) {
  return <Segmented compact={compact} options={["Off", "On"] as const} value={auto ? "On" : "Off"}
    disabled={() => !live || auto === undefined || !!offers.pending[project]}
    onChange={v => {
      const on = v === "On";
      if (on !== auto) offers.press(project, { label: "Auto delegation", command: { auto: { project, off: !on } } });
    }} />;
}

export function Project({ board, lookback, menu, views, nowMs, live }: {
  board: BoardView;
  lookback: ProjectView | undefined;
  menu: MenuPair[];
  views: Record<string, PlaceView>;
  nowMs: number;
  live: boolean;
}) {
  const [creating, setCreating] = useState(false);
  const autoOffers = useHandOffers();
  const [starting, setStarting] = useState<string | null>(null);
  const backlog = board.areas.reduce((n, g) => n + g.count, 0);
  const groups = [...board.areas, board.done].filter((g) => g.count > 0);
  const start = { id: starting, select: setStarting, menu, view: starting ? views[starting] : undefined };
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <PageHeader
        crumbs={<span>Project</span>}
        title={board.project}
        right={
          <>
            <span className="flex items-center gap-2">
              <span className="text-label-12 text-gray-700">Auto delegation</span>
              <AutoDelegation project={board.project} auto={board.auto} live={live} offers={autoOffers} />
            </span>
            <Button tier="primary" size="md" disabled={!live} pressed={creating} onClick={() => setCreating((v) => !v)}>New card</Button>
          </>
        }
      />
      <PageScroll>
        <RefusalLine refusal={autoOffers.refusals[board.project] ?? null} className="mb-2" />
        {creating && <NewCard live={live} project={board.project} onDone={() => setCreating(false)} />}
        <MergeQueueSection queue={board.merge} nowMs={nowMs} />
        {lookback !== undefined && lookback.rows.length > 0 && <LookBack project={board.project} rows={lookback.rows} menu={menu} nowMs={nowMs} live={live} />}
        <section className="mt-gutter">
          <SectionHead
            title="Backlog"
            note={`${backlog} backlog · ${board.done.count} ${board.done.name.toLowerCase()}`}
            right={<span className="text-label-12 text-gray-700">Areas sorted alphabetically</span>}
          />
          {groups.length > 0 ? (
            <List>
              {groups.map((g) => (
                <AreaRows key={g.name} group={g} start={start} live={live} startable={board.areas.includes(g)} />
              ))}
            </List>
          ) : (
            <p className="text-label-13 text-gray-700">Nothing on this board yet.</p>
          )}
        </section>
      </PageScroll>
    </main>
  );
}
