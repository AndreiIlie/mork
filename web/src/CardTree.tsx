import { useState, type ReactNode } from "react";
import { ChevronIcon, HandIcon } from "./icons";
import { ContextRing } from "./ContextRing";
import { FindingCount } from "./FindingCount";
import { PROGRESS_MARK, PROGRESS_TONE, highestRating, minutes, taskProgress } from "./format";
import { SeatDot } from "./SeatChat";
import { Dot } from "./ui/Dot";
import type { AgentRow, CardHeader, Color, DeliverableView, LiveRow, OverviewStage, PlaceView, PlanView, SessionPick } from "./types";

export interface StageNode {
  key: string;
  kind: string;
  label: string;
  at: OverviewStage["at"];
  note: string;
  stage?: OverviewStage;
  /** A deliverable's number in the outline, from 1. */
  n?: number;
}

// A seat under a stage: live with its row, or ended with its key alone.
interface SeatNode {
  agent: string;
  row?: AgentRow;
  depth: number;
}

// Every stage of the card in run order: those it visited, each with the engine's own summary, then those still to come.
// With an outline, its deliverables stand in for Build, each one builder session.
export function stageNodes(view: PlaceView, card: CardHeader): StageNode[] {
  const visited = view.overview?.stages ?? [];
  const nodes: StageNode[] = visited.map((st, i) => ({
    key: st.deliverable ? `deliverable:${st.deliverable.n}` : `${st.kind}:${i}`,
    kind: st.kind,
    label: st.label,
    at: st.at,
    note: st.summary ?? "",
    stage: st.at === "to-come" ? undefined : st,
    n: st.deliverable?.n,
  }));
  const listed = visited.some((st) => st.kind === "deliverable");
  const lastRound = Math.max(0, ...visited.map((st) => st.round?.n ?? 0));
  const inVerify = visited.some((st) => st.kind === "verify" && st.at === "current");
  const ended = !visited.some((st) => st.at === "current") && !card.pipeline.some((p) => p.at === "current");
  const last = ended ? visited.filter((st) => st.at !== "to-come").at(-1) : undefined;
  const stopped =
    last && (last.at === "closed" || (last.at === "failed" && last.kind !== "verify")) ? last.kind : undefined;
  const closedStep = stopped === "deliverable" || stopped === "fix" ? "build" : stopped;
  const passedRound = card.stage === "closed" && last?.at === "passed" && last.round ? last.kind : undefined;
  for (const p of card.pipeline) {
    if (p.at !== "to-come" && !(p.kind === "verify" && p.at === "current" && !inVerify)) continue;
    if ((listed && p.kind === "build") || p.kind === closedStep || p.kind === passedRound) continue;
    const label = p.kind === "verify" && lastRound > 0 ? `Verify · Round ${lastRound + 1}` : p.label;
    nodes.push({ key: `${p.kind}:next`, kind: p.kind, label, at: "to-come", note: "" });
  }
  return nodes;
}

// The started deliverable a live builder works on, or worked on last: the one whose pick is its seat's.
export function liveDeliverable(nodes: StageNode[]): StageNode | undefined {
  return nodes.filter((n) => n.kind === "deliverable" && n.at !== "to-come").at(-1);
}

// A deliverable's builder session pick: its finished row's, else the live builder seat's while it owns the session.
export function sessionPick(node: StageNode, nodes: StageNode[], builder?: AgentRow): SessionPick | undefined {
  const recorded = node.stage?.deliverable?.pick;
  if (recorded !== undefined || builder === undefined) return recorded;
  if (node.at !== "current" && (liveDeliverable(nodes)?.key !== node.key || nodes.some((n) => n.kind === "fix"))) {
    return undefined;
  }
  return { label: builder.label, effort: builder.effort, difficulty: builder.difficulty };
}

export function lastKey(nodes: StageNode[], kind: string, visitedOnly = false): string | undefined {
  const pool = visitedOnly ? nodes.filter((n) => n.at !== "to-come") : nodes;
  return [...pool].reverse().find((n) => n.kind === kind)?.key;
}

function StageMarkCell({ at, status }: { at: StageNode["at"]; status: Color }) {
  let mark: ReactNode = null;
  if (at === "passed") mark = <span className="text-green-700">✓</span>;
  else if (at === "failed") mark = <span className="text-red-700">✕</span>;
  else if (at === "current") mark = <Dot color={status} pulse={status === "green"} />;
  return <span className="flex w-3 shrink-0 items-center justify-center font-mono text-label-12">{mark}</span>;
}

const STAGE_TONE: Record<StageNode["at"], string> = {
  passed: "text-gray-950",
  failed: "text-gray-950",
  "base-moved": "text-gray-950",
  closed: "text-gray-950",
  current: "font-medium text-gray-1000",
  "to-come": "text-gray-600",
};

interface TreeProps {
  nodes: StageNode[];
  seats: AgentRow[];
  card: CardHeader;
  plan?: PlanView;
  review?: string;
  steps: LiveRow[];
  status: Color;
  selected: string;
  nowMs: number;
  pick: (selection: string) => void;
  seatName: (key: string) => string;
  markOf: (key: string) => string | undefined;
}

// A seat the card spawned sits under the stage it was spawned in, live or ended, beneath the builder where it sits too.
// The current deliverable's row is the builder; else it sits under Fix, Spec, or Build, never inside Verify or Land.
function stageSeats(nodes: StageNode[], seats: AgentRow[], card: CardHeader, review?: string) {
  const groups: Record<string, SeatNode[]> = {};
  const working = nodes.find((n) => n.kind === "deliverable" && n.at === "current");
  const fixing = nodes.find((n) => n.kind === "fix" && n.at === "current");
  const latest = nodes.filter((n) => n.at !== "to-come").at(-1);
  const listed = nodes.some((n) => n.kind === "deliverable");
  const build =
    working?.key ??
    fixing?.key ??
    (latest?.kind === "spec" || latest?.kind === "build"
      ? latest.key
      : listed
        ? undefined
        : (lastKey(nodes, "build", true) ?? lastKey(nodes, "spec")));
  const own = card.mode === "report" ? lastKey(nodes, "report") : card.mode === "review" ? lastKey(nodes, "review") : build;
  const verify = lastKey(nodes, "verify", true) ?? lastKey(nodes, "verify");
  const builder = `${card.id}/builder`;
  const hidden = working !== undefined;
  const claimed = new Map<string, string>();
  for (const n of nodes) for (const s of n.stage?.seats ?? []) claimed.set(s, n.key);
  const byId = new Map(seats.map((s) => [s.agent, s]));
  const children = new Map<string, string[]>();
  const nest = (parent: string, agent: string) => children.set(parent, [...(children.get(parent) ?? []), agent]);
  const roots: [string | undefined, string][] = [];
  // Only the builder spawns on a full card: its seats nest under its row when it sits in their stage.
  for (const [agent, stage] of claimed) {
    if (!hidden && byId.has(builder) && stage === own) nest(builder, agent);
    else roots.push([stage, agent]);
  }
  for (const row of seats) {
    if ((hidden && row.agent === builder) || claimed.has(row.agent)) continue;
    const dmOf = row.agent.endsWith("/dm") ? row.agent.slice(0, -3) : undefined;
    const parent = dmOf ?? row.parent;
    const folded = review && row.agent.startsWith(review + "/");
    if (parent && !(hidden && parent === builder) && byId.has(parent)) nest(parent, row.agent);
    else roots.push([folded ? verify : own, row.agent]);
  }
  const append = (stage: string, agent: string, depth: number) => {
    (groups[stage] ??= []).push({ agent, row: byId.get(agent), depth });
    for (const child of children.get(agent) ?? []) append(stage, child, depth + 1);
  };
  for (const [stage, agent] of roots) if (stage) append(stage, agent, 1);
  return groups;
}

const DEPTH = ["", "pl-[44px]", "pl-[64px]", "pl-[84px]"];

interface SeatProps {
  row: AgentRow;
  depth: number;
  on: boolean;
  name: string;
  mark?: string;
  count?: ReactNode;
  pick: () => void;
}

// Researchers show by name: their topic is the title of the chat a click opens.
function SeatButton({ row, depth, on, name, mark, count, pick }: SeatProps) {
  const lit = row.light !== "idle";
  const named = row.role === "reviewer" ? row.topic || name : name;
  return (
    <button
      type="button"
      onClick={pick}
      className={`flex min-h-7 w-full cursor-pointer flex-wrap items-center gap-x-2 py-1 pr-edge text-left text-label-12 transition-colors ${DEPTH[Math.min(depth, 3)]} ${on ? "bg-gray-200" : "hover:bg-gray-100"}`}
    >
      <span className="flex min-w-0 max-w-full items-center gap-2">
        <SeatDot light={row.light} />
        <span className="min-w-0 [overflow-wrap:anywhere]">
          <span className={`${row.role === "reviewer" && row.topic ? "font-sans" : "font-mono"} ${on || lit ? "font-medium text-gray-1000" : "text-gray-900"}`}>{named}</span>
          {count}
        </span>
        {mark !== undefined && (
          <span aria-label="Raised Hand" className={mark}>
            <HandIcon className="h-3 w-3" />
          </span>
        )}
      </span>
      <span className="ml-auto flex min-w-0 max-w-full items-center gap-2 text-right text-gray-700">
        {row.difficulty !== undefined && <span title="Difficulty" className="font-mono tabular-nums">{highestRating(row.difficulty)}</span>}
        <span className="min-w-0 [overflow-wrap:anywhere]">
          {row.label}
          {row.effort && ` · ${row.effort}`}
        </span>
        <ContextRing context={row.context} />
      </span>
    </button>
  );
}

// A seat whose session has ended: its name alone, its chat still there to read.
function EndedSeat({ depth, on, name, pick }: { depth: number; on: boolean; name: string; pick: () => void }) {
  return (
    <button
      type="button"
      onClick={pick}
      className={`flex min-h-7 w-full cursor-pointer items-center gap-2 py-1 pr-edge text-left text-label-12 transition-colors ${DEPTH[Math.min(depth, 3)]} ${on ? "bg-gray-200" : "hover:bg-gray-100"}`}
    >
      <SeatDot light="idle" />
      <span className={`font-mono ${on ? "font-medium text-gray-1000" : "text-gray-900"}`}>{name}</span>
    </button>
  );
}

function TaskLines({ d, current }: { d: DeliverableView; current: boolean }) {
  return (
    <ol className="flex flex-col gap-1 pb-1">
      {d.tasks.map((task, t) => {
        const at = taskProgress(d, t, current);
        return (
          <li key={task} className={`flex gap-2 text-label-12 ${PROGRESS_TONE[at]}`}>
            <span className="w-3 shrink-0 font-mono">{PROGRESS_MARK[at]}</span>
            <span className="min-w-0">{task}</span>
          </li>
        );
      })}
    </ol>
  );
}

interface DeliverableProps {
  node: StageNode;
  plan?: PlanView;
  session?: SessionPick;
  live?: AgentRow;
  mark?: string;
  status: Color;
  on: boolean;
  open: boolean;
  nowMs: number;
  toggle: () => void;
  pick: () => void;
  children: ReactNode;
}

// One deliverable is one builder session: its pick, its time, its tasks; folded to a checked row once finished.
function DeliverableRow({ node, plan, session: pickOf, live, mark, status, on, open, nowMs, toggle, pick, children }: DeliverableProps) {
  const d = plan?.deliverables[(node.n ?? 0) - 1];
  const current = node.at === "current";
  const ahead = node.at === "to-come";
  const seat = current ? live : undefined;
  const tasks = d?.tasks.length ?? 0;
  // An untimed deliverable (an older journal's) has no start.
  const time = node.stage && node.stage.start_ms > 0 ? minutes((node.stage.end_ms ?? nowMs) - node.stage.start_ms) : "";
  const foldable = !ahead && (tasks > 0 || children !== null);
  return (
    <div className="border-b border-gray-400">
      <div className={`flex w-full transition-colors ${on ? "bg-gray-200" : "hover:bg-gray-100"}`}>
        <button type="button" onClick={pick} className="flex min-w-0 flex-1 cursor-pointer flex-col gap-1 py-2.5 pl-gutter text-left">
          <span className="flex w-full items-center gap-2 text-label-13">
            <StageMarkCell at={node.at} status={status} />
            <span className="w-3 shrink-0 text-center font-mono text-label-12 tabular-nums text-gray-700">{node.n}</span>
            <span className={`min-w-0 truncate ${on && !ahead ? "font-medium text-gray-1000" : STAGE_TONE[node.at]}`}>{node.label}</span>
            {mark !== undefined && (
              <span aria-label="Raised Hand" className={`shrink-0 ${mark}`}>
                <HandIcon className="h-3 w-3" />
              </span>
            )}
          </span>
          {!ahead && (
            <span className="flex w-full items-center gap-2 pl-10 font-mono text-label-12 tabular-nums text-gray-700">
              {pickOf?.difficulty !== undefined && <span title="Difficulty">{highestRating(pickOf.difficulty)}</span>}
              {pickOf && (
                <span className="truncate font-sans">
                  {pickOf.label} · {pickOf.effort}
                </span>
              )}
              {seat && <ContextRing context={seat.context} />}
              <span className="ml-auto shrink-0">{[node.note, time].filter(Boolean).join(" · ")}</span>
            </span>
          )}
        </button>
        {foldable ? (
          <button type="button" aria-label={open ? "Fold" : "Unfold"} aria-expanded={open} onClick={toggle} className="flex w-10 shrink-0 cursor-pointer items-start justify-center pt-3 text-gray-700 hover:text-gray-1000">
            <ChevronIcon open={open} />
          </button>
        ) : (
          <span className="w-10 shrink-0" />
        )}
      </div>
      {open && foldable && (
        <div className="pb-2">
          {d && tasks > 0 && (
            <div className="pl-[64px] pr-edge">
              <TaskLines d={d} current={current} />
            </div>
          )}
          {children}
        </div>
      )}
    </div>
  );
}

export function CardTree({ nodes, card, plan, seats, review, steps, status, selected, nowMs, pick, seatName, markOf }: TreeProps) {
  const under = stageSeats(nodes, seats, card, review);
  const builder = seats.find((s) => s.agent === `${card.id}/builder`);
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  const seatButton = ({ agent, row, depth }: SeatNode, round: OverviewStage["round"]) => {
    const name = seatName(agent);
    const on = selected === `seat ${agent}`;
    if (row === undefined) return <EndedSeat key={agent} depth={depth} on={on} name={name} pick={() => pick(`seat ${agent}`)} />;
    const count = row.role === "reviewer" ? round?.reviewers?.[name] : undefined;
    return (
      <SeatButton key={agent} row={row} depth={depth} on={on} name={name} mark={markOf(agent)}
        count={count && round && <>{" "}<FindingCount count={count} verdict={round.verdict} /></>} pick={() => pick(`seat ${agent}`)} />
    );
  };
  return (
    <nav aria-label="Card Tree" className="w-[360px] shrink-0 overflow-y-auto border-r border-gray-400">
      {nodes.map((n) => {
        if (n.kind === "deliverable") {
          const current = n.at === "current";
          const rows = under[n.key] ?? [];
          // A toggle holds while the row stands where it did: finishing, or a replacement outline's row, folds anew.
          const fold = `${n.key}:${n.stage?.start_ms ?? 0}:${n.at}`;
          const open = folds[fold] ?? current;
          const target = current && builder ? `seat ${builder.agent}` : `stage ${n.key}`;
          return (
            <DeliverableRow key={n.key} node={n} plan={plan} session={sessionPick(n, nodes, builder)} live={builder}
              mark={current ? markOf(`${card.id}/builder`) : undefined} status={status} nowMs={nowMs}
              on={selected === target} open={open} toggle={() => setFolds((p) => ({ ...p, [fold]: !open }))} pick={() => pick(target)}>
              {rows.length > 0 ? rows.map((seat) => seatButton({ ...seat, depth: seat.depth + 1 }, undefined)) : null}
            </DeliverableRow>
          );
        }
        const on = selected === `stage ${n.key}`;
        const round = n.stage?.round;
        return (
          <div key={n.key} className="border-b border-gray-400">
            <button
              type="button"
              onClick={() => pick(`stage ${n.key}`)}
              className={`flex h-9 w-full cursor-pointer items-center gap-2 pl-gutter pr-edge text-left text-label-13 transition-colors ${on ? "bg-gray-200" : "hover:bg-gray-100"}`}
            >
              <StageMarkCell at={n.at} status={status} />
              <span className={`shrink-0 ${on && n.at !== "to-come" ? "font-medium text-gray-1000" : STAGE_TONE[n.at]}`}>{n.label}</span>
              <span className="ml-auto min-w-0 truncate font-mono text-label-12 tabular-nums text-gray-700">{n.note}</span>
            </button>
            {n.at === "current" && n.kind === "verify" &&
              steps.map((s) => (
                <button
                  key={s.name}
                  type="button"
                  onClick={() => pick(`stage ${n.key}`)}
                  className="flex h-7 w-full cursor-pointer items-center gap-2 pl-[44px] pr-edge text-left text-label-12 transition-colors hover:bg-gray-100"
                >
                  <span className="flex w-2 shrink-0 justify-center">{s.working === true && <Dot color="green" pulse />}</span>
                  <span className="text-gray-900">{s.name === "Suite" ? "Test Suite" : s.name}</span>
                  <span className="ml-auto shrink-0 font-mono tabular-nums text-gray-700">
                    {s.progress?.total !== undefined && s.progress.total > 0
                      ? `${Math.floor(((s.progress.passed + s.progress.failed) * 100) / s.progress.total)}%`
                      : s.words.toLowerCase()}
                  </span>
                </button>
              ))}
            {(under[n.key] ?? []).map((seat) => seatButton(seat, round))}
          </div>
        );
      })}
    </nav>
  );
}
