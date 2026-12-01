import { useState, type ReactNode } from "react";
import { ArenaCrumbs, Identity, elo, lines, money, readStatus, signed, topicStep, voteWords } from "./Arena";
import { ModelRows } from "./ArenaNew";
import { pairKey, samePair, useArena, useDiff, useMatch } from "./arena";
import { requestCommand } from "./bridge";
import { dollars, duration, modelTakesEffort, plural, shortAge } from "./format";
import { ChevronIcon } from "./icons";
import { RefusalLine } from "./offers";
import { matchPath, replaceRoute } from "./route";
import type { Checks, End, FileDiff, Judge, MatchView, ModelChoice, Effort, Pair, Reveal, SideView, Suite, Task, Vote } from "./types";
import { Button } from "./ui/Button";
import { Dot } from "./ui/Dot";
import { List, Row, type TableColumn } from "./ui/List";
import { PageHeader, PageScroll } from "./ui/Page";
import { SectionHead } from "./ui/Section";
import { Segmented } from "./ui/Segmented";
import { TextLink } from "./ui/TextLink";

type SideName = "a" | "b";
const SIDES: readonly SideName[] = ["a", "b"];
const whole = new Intl.NumberFormat("en-US");
const END_WORDS: Record<End, string> = { built: "Built", blocked: "Blocked", failed: "Failed" };

function sideWords(side: SideName): string {
  return side.toUpperCase();
}

/** One operator command about this match: pending while it runs, its refusal kept until the next. */
function useCommand(onDone: () => void) {
  const [pending, setPending] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const send = (name: string, command: unknown, then?: () => void) => {
    setPending(name);
    setRefusal(null);
    requestCommand(command)
      .then(() => {
        then?.();
        onDone();
      })
      .catch((e: unknown) => setRefusal(e instanceof Error ? e.message : String(e)))
      .finally(() => setPending(null));
  };
  return { pending, refusal, send };
}

// ---- Result: the reveal once the operator has judged.

const RESULT_COLUMNS: TableColumn[] = [
  { label: "Side" },
  { label: "Model / effort", kind: "identity" },
  { label: "Cost", kind: "number" },
  { label: "Time", kind: "number" },
  { label: "Elo", kind: "number" },
  { label: "Price / task", kind: "number" },
];

function nameList(names: string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** The judges' votes grouped in the order they first appear: who picked which side, who called a tie. */
function judgesLine(judges: Judge[]): string | null {
  const groups = new Map<Vote, string[]>();
  for (const j of judges) {
    if (j.state.state !== "voted") continue;
    groups.set(j.state.vote, [...(groups.get(j.state.vote) ?? []), `${j.pair.model} ${j.pair.effort}`]);
  }
  if (groups.size === 0) return null;
  const parts = [...groups].map(([vote, names]) => `${nameList(names)} ${vote === "tie" ? "called it a tie" : `picked ${voteWords(vote)}`}`);
  return `Judges: ${parts.join("; ")}.`;
}

function revealCells(side: SideName, r: Reveal, won: boolean): ReactNode[] {
  const { before, after } = r.moved;
  return [
    <span><span className="font-mono text-gray-1000">{sideWords(side)}</span>{won && <span className="text-gray-900"> · won</span>}</span>,
    <Identity pair={r.pair} />,
    dollars(Math.round(r.cost_micros / 10_000)) + (r.cost_unknown ? " + ?" : ""),
    duration(r.ms),
    <span>{elo(before.elo)} → {elo(after.elo)}<span className="ml-2 text-gray-700">{signed(after.elo - before.elo)}</span></span>,
    `${money(before.price)} → ${money(after.price)}`,
  ];
}

function Result({ match, nowMs }: { match: MatchView; nowMs: number }) {
  const { verdict, a, b } = match;
  if (verdict === null || a?.revealed == null || b?.revealed == null) return null;
  const revealed = { a: a.revealed, b: b.revealed };
  const age = shortAge(nowMs - verdict.at_ms);
  const judges = judgesLine(match.judges);
  return (
    <section className="mb-8">
      <SectionHead title="Result" note={verdict.vote === "tie" ? `you called it a tie · ${age}` : `you picked ${voteWords(verdict.vote)} · ${age}`} />
      <List table={{ label: "Result", columns: RESULT_COLUMNS }}>
        {SIDES.map((side) => <Row key={side} columns={RESULT_COLUMNS} cells={revealCells(side, revealed[side], verdict.vote === side)} />)}
      </List>
      {judges !== null && <p className="mt-2 text-label-12 text-gray-700">{judges}</p>}
    </section>
  );
}

// ---- Task and sides.

function TaskSection({ task }: { task: Task }) {
  return (
    <section className="mb-8">
      <SectionHead title="Task" />
      <List>
        <Row>
          <div className="grid min-w-0 flex-1 grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-3 gap-y-2">
            <span className="font-mono text-label-13 font-medium text-gray-1000">{task.card}</span>
            <span className="text-label-14 text-gray-1000">{task.title}</span>
            <ol className="col-start-2 flex flex-col gap-1 text-label-13 text-gray-900">
              {task.tasks.map((t, i) => (
                <li key={i} className="flex gap-2">
                  <span className="w-4 shrink-0 font-mono tabular-nums text-gray-700">{i + 1}.</span>
                  <span className="min-w-0">{t}</span>
                </li>
              ))}
            </ol>
          </div>
        </Row>
      </List>
    </section>
  );
}

const SIDE_COLUMNS: TableColumn[] = [
  { label: "Side" },
  { label: "Ended" },
  { label: "Files", kind: "number" },
  { label: "Lines", kind: "number" },
  { label: "Checks" },
  { label: "Suite" },
];

function Quiet({ children }: { children: string }) {
  return <span className="text-gray-900">{children}</span>;
}

function checksCell(side: SideView): ReactNode {
  const checks = side.checks;
  if (!side.committed) return <Quiet>nothing committed</Quiet>;
  if (checks === null) return "";
  if (checks.run === "unrun") return <Quiet>couldn't run</Quiet>;
  if (checks.passed) return <Quiet>Passed</Quiet>;
  const n = checks.findings.length;
  return <span className="text-gray-1000">{n === 0 ? "Failed" : `${n} ${plural(n, "finding", "findings")}`}</span>;
}

function suiteCell(side: SideView): ReactNode {
  const suite = side.suite;
  if (!side.committed) return <Quiet>nothing committed</Quiet>;
  if (suite === null) return "";
  if (suite.run === "unrun") return <Quiet>couldn't run</Quiet>;
  if (suite.passed) return <Quiet>Passed</Quiet>;
  const n = suite.failures.length;
  return <span className="text-gray-1000">{n === 0 ? "Failed" : `${n} failed`}</span>;
}

const WAITING: Partial<Record<MatchView["status"], string>> = { building: "Building", checking: "Checking", cancelled: "Cancelled" };

function waitingWords(match: MatchView): string {
  if (match.status !== "cancelled") {
    return "Changes, checks, suites, judges and your verdict open once both sides' checks and suites have ended. Which side finished first stays hidden.";
  }
  return match.submitted < 2
    ? "Cancelled before both sides submitted: no Elo or price moved, and the sides stay hidden."
    : "Cancelled before both sides' checks and suites ended: no Elo or price moved, and the sides stay hidden.";
}

function Waiting({ match }: { match: MatchView }) {
  const cancelled = match.status === "cancelled";
  return (
    <List>
      <Row>
        <Dot color={cancelled ? "grey" : "green"} pulse={!cancelled} />
        <span className="min-w-0 flex-1">
          <span className="block text-label-14 text-gray-1000">
            {WAITING[match.status]} · {match.submitted} of 2 sides submitted
          </span>
          <span className="mt-0.5 block text-label-12 text-gray-700">{waitingWords(match)}</span>
        </span>
      </Row>
    </List>
  );
}

function SidesSection({ match }: { match: MatchView }) {
  const { a, b } = match;
  const note = match.verdict !== null ? "revealed above"
    : match.status === "cancelled" ? "names, cost and time stay hidden: the match was cancelled"
    : "names, cost and time stay hidden until you judge";
  return (
    <section className="mb-8">
      <SectionHead title="Sides" note={note} />
      {a === null || b === null ? <Waiting match={match} /> : (
        <List table={{ label: "Sides", columns: SIDE_COLUMNS }}>
          {SIDES.map((name) => {
            const s = name === "a" ? a : b;
            return (
              <Row key={name} columns={SIDE_COLUMNS} cells={[
                <span className="font-mono text-gray-1000">{sideWords(name)}</span>,
                <span className="text-gray-1000">{END_WORDS[s.end]}</span>,
                s.files,
                lines(s.added, s.removed),
                checksCell(s),
                suiteCell(s),
              ]} />
            );
          })}
        </List>
      )}
    </section>
  );
}

// ---- One side's changes, checks and suite.

function tone(line: string): string {
  if (line.startsWith("@@")) return "text-gray-700";
  if (line.startsWith("+")) return "text-gray-1000";
  if (line.startsWith("-")) return "text-gray-700";
  return "text-gray-900";
}

function Diff({ text }: { text: string }) {
  return (
    <pre className="overflow-x-auto border-t border-gray-400 bg-background-200 px-edge py-3 font-mono text-label-12">
      {text.split("\n").map((line, i) => (
        <span key={i} className={`block ${tone(line)}`}>{line === "" ? " " : line}</span>
      ))}
    </pre>
  );
}

function Files({ files }: { files: FileDiff[] }) {
  const [open, setOpen] = useState<Record<string, boolean>>(() => (files.length > 0 ? { [files[0].path]: true } : {}));
  return (
    <List>
      {files.map((f) => {
        const shown = open[f.path] ?? false;
        return (
          <div key={f.path}>
            <Row onClick={() => setOpen((p) => ({ ...p, [f.path]: !shown }))} expanded={shown}>
              <ChevronIcon open={shown} className="text-gray-700" />
              <span className="min-w-0 flex-1 truncate font-mono text-label-13 text-gray-1000">{f.path}</span>
              <span className="shrink-0 font-mono text-label-12 tabular-nums text-gray-900">{lines(f.added, f.removed)}</span>
            </Row>
            {shown && <Diff text={f.patch} />}
          </div>
        );
      })}
    </List>
  );
}

function Nothing() {
  return <List><Row><span className="text-label-14 text-gray-1000">Nothing committed.</span></Row></List>;
}

function Changes({ match, side, detail, live, onSide }: { match: MatchView; side: SideName; detail: SideView; live: boolean; onSide: (side: SideName) => void }) {
  const diff = useDiff(live, match.id, side, detail.committed);
  return (
    <section className="mb-8">
      <SectionHead
        title="Changes"
        right={<div role="group" aria-label="Side"><Segmented compact options={SIDES} value={side} onChange={onSide} label={(s) => `Side ${sideWords(s)}`} /></div>}
      />
      {!detail.committed ? <Nothing /> : diff.files !== null ? <Files key={side} files={diff.files} /> : diff.error !== null ? (
        <p role="alert" className="text-label-13 text-red-900">{diff.error}</p>
      ) : <p className="text-label-13 text-gray-700">{readStatus(live, null)}</p>}
    </section>
  );
}

/** A section of located rows: a check finding's place and words, or a failed test's row alone. */
function Rows({ title, note, rows }: { title: string; note: string; rows: ReactNode[] }) {
  return (
    <section className="mb-8">
      <SectionHead title={title} note={note} />
      {rows.length > 0 && <List>{rows.map((r, i) => <Row key={i}>{r}</Row>)}</List>}
    </section>
  );
}

function checksRows(checks: Checks | null): { note: string; rows: ReactNode[] } {
  if (checks === null) return { note: "", rows: [] };
  if (checks.run === "unrun") return { note: `couldn't run: ${checks.why}`, rows: [] };
  if (checks.passed) return { note: "passed", rows: [<span className="text-label-14 text-gray-1000">Passed</span>] };
  const n = checks.findings.length;
  const width = Math.max(0, ...checks.findings.map((f) => f.at.length));
  return {
    note: n === 0 ? "failed" : `${n} ${plural(n, "finding", "findings")}`,
    rows: checks.findings.map((f) => (
      <span className="flex min-w-0 flex-1 items-baseline gap-3">
        <span className="shrink-0 font-mono text-label-13 text-gray-1000" style={{ minWidth: `${width}ch` }}>{f.at}</span>
        <span className="min-w-0 flex-1 text-label-13 text-gray-900">{f.words}</span>
      </span>
    )),
  };
}

function suiteRows(suite: Suite | null): { note: string; rows: ReactNode[] } {
  if (suite === null) return { note: "", rows: [] };
  if (suite.run === "unrun") return { note: `couldn't run: ${suite.why}`, rows: [] };
  const of = suite.tests === null ? "" : whole.format(suite.tests);
  if (suite.passed) {
    return { note: of === "" ? "passed" : `passed · ${of} tests`, rows: [<span className="text-label-14 text-gray-1000">Passed</span>] };
  }
  const n = suite.failures.length;
  const failed = n === 0 ? "failed" : of === "" ? `${n} failed` : `${n} failed of ${of}`;
  const shown = n > 0 ? suite.failures : (suite.tail ?? []);
  return {
    note: failed,
    rows: shown.map((line) => <span className="min-w-0 flex-1 whitespace-pre-wrap break-words font-mono text-label-13 text-gray-1000">{line}</span>),
  };
}

function SideDetail({ match, side, detail, live, onSide }: { match: MatchView; side: SideName; detail: SideView; live: boolean; onSide: (side: SideName) => void }) {
  const checks = checksRows(detail.checks);
  const suite = suiteRows(detail.suite);
  return (
    <>
      <Changes match={match} side={side} detail={detail} live={live} onSide={onSide} />
      {detail.committed ? (
        <>
          <Rows title="Checks" note={checks.note} rows={checks.rows} />
          <Rows title="Test Suite" note={suite.note} rows={suite.rows} />
        </>
      ) : (
        <>
          <section className="mb-8"><SectionHead title="Checks" note="nothing committed" /><Nothing /></section>
          <section className="mb-8"><SectionHead title="Test Suite" note="nothing committed" /><Nothing /></section>
        </>
      )}
    </>
  );
}

// ---- Judges and the verdict.

function JudgeState({ judge }: { judge: Judge }) {
  const s = judge.state;
  if (s.state === "voted") {
    return (
      <>
        <span className="w-[56px] shrink-0 font-mono text-label-13 text-gray-1000">{voteWords(s.vote)}</span>
        <span className="min-w-0 flex-1 text-label-13 text-gray-900">{s.reason}</span>
      </>
    );
  }
  const judging = s.state === "judging";
  return (
    <span className="flex items-center gap-2" title={s.state === "failed" ? s.why : undefined}>
      <Dot color={judging ? "green" : "grey"} pulse={judging} />
      <span className="font-mono text-label-12 text-gray-900">{s.state}</span>
    </span>
  );
}

// The judge picker starts on the catalog's first model at xhigh, or the highest effort it takes below that.
function firstPick(choices: ModelChoice[], efforts: Effort[]): Pair | undefined {
  const c = choices[0];
  if (c === undefined) return undefined;
  const taken = efforts.filter((e) => modelTakesEffort(c.cli, c.model, e) && e !== "max");
  const effort = taken.includes("xhigh") ? "xhigh" : taken[taken.length - 1];
  return effort === undefined ? undefined : { cli: c.cli, model: c.model, effort };
}

function InviteRow({ match, live, onInvited, onClose }: { match: MatchView; live: boolean; onInvited: () => void; onClose: () => void }) {
  const { data } = useArena(live, 0);
  const [picked, setPick] = useState<Pair | undefined>(undefined);
  const command = useCommand(onInvited);
  const choices = data?.choices ?? [];
  const efforts = data?.efforts ?? [];
  const pick = picked ?? firstPick(choices, efforts);
  const taken = pick !== undefined && match.judges.some((j) => samePair(j.pair, pick));
  const invite = () => {
    if (pick === undefined) return;
    command.send("invite", { "arena.judge": { match: match.id, cli: pick.cli, model: pick.model, effort: pick.effort } }, onClose);
  };
  return (
    <Row>
      <div className="flex min-w-0 flex-1 flex-col gap-3">
        {data === null ? <span className="text-label-13 text-gray-700">{readStatus(live, null)}</span> : (
          <ModelRows pick={pick} onPick={setPick} choices={choices} efforts={efforts} />
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Button tier="primary" size="sm" disabled={!live || pick === undefined || taken || command.pending !== null} onClick={invite}>Invite</Button>
          <Button tier="ghost" size="sm" onClick={onClose}>Cancel</Button>
          {taken && <span className="text-label-12 text-gray-700">{pick.model} {pick.effort} already judges this match.</span>}
        </div>
        <RefusalLine refusal={command.refusal} className="" />
      </div>
    </Row>
  );
}

function Judges({ match, invite, live, onInvite, onChanged }: {
  match: MatchView; invite: boolean; live: boolean; onInvite: (open: boolean) => void; onChanged: () => void;
}) {
  const canInvite = match.status === "to-judge";
  const picking = canInvite && invite;
  if (match.judges.length === 0 && !canInvite) return null;
  return (
    <section className="mb-8">
      <SectionHead
        title="Judges"
        note="advice only: your click decides"
        right={canInvite ? <Button tier="secondary" size="sm" pressed={invite} onClick={() => onInvite(!invite)}>Invite judge</Button> : undefined}
      />
      {(match.judges.length > 0 || picking) && (
        <List>
          {match.judges.map((j) => (
            <Row key={pairKey(j.pair)}>
              <span className="w-[260px] shrink-0 text-label-13"><Identity pair={j.pair} /></span>
              <JudgeState judge={j} />
            </Row>
          ))}
          {picking && <InviteRow match={match} live={live} onInvited={onChanged} onClose={() => onInvite(false)} />}
        </List>
      )}
    </section>
  );
}

function YourVerdict({ match, live, onChanged }: { match: MatchView; live: boolean; onChanged: () => void }) {
  const command = useCommand(onChanged);
  const give = (verdict: Vote) => command.send(verdict, { "arena.verdict": { match: match.id, verdict } });
  const disabled = !live || command.pending !== null;
  return (
    <section className="mb-8">
      <SectionHead title="Your Verdict" note="moves both Elo by K=32 and blends a built side's cost into its price when every turn's cost is known" />
      <div className="flex flex-wrap items-center gap-2">
        <Button tier="secondary" disabled={disabled} onClick={() => give("a")}>A is better</Button>
        <Button tier="secondary" disabled={disabled} onClick={() => give("tie")}>Tie</Button>
        <Button tier="secondary" disabled={disabled} onClick={() => give("b")}>B is better</Button>
      </div>
      <RefusalLine refusal={command.refusal} className="mt-2" />
    </section>
  );
}

function Missing({ children }: { children: ReactNode }) {
  return (
    <main className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3">
      {children}
      <TextLink to="/arena">Back to Arena</TextLink>
    </main>
  );
}

/** One match: its result once judged, its task, its sides, their changes, checks and suites, its judges and your verdict. */
export function ArenaMatch({ id, side, invite, live, nowMs, stamp }: {
  id: string; side: SideName; invite: boolean; live: boolean; nowMs: number; stamp: number;
}) {
  const { data: match, error, reload } = useMatch(live, id, stamp);
  const cancel = useCommand(reload);
  if (match === null) {
    if (error !== null) return <Missing><p role="alert" className="text-label-13 text-red-900">{error}</p></Missing>;
    return <Missing><p className="text-label-13 text-gray-700">{readStatus(live, null)}</p></Missing>;
  }
  const { task, a, b } = match;
  const open = match.status === "building" || match.status === "checking" || match.status === "to-judge";
  const onSide = (s: SideName) => replaceRoute(matchPath(match.id, s, invite));
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <PageHeader
        crumbs={<ArenaCrumbs here={match.id} mono />}
        title={task.name}
        description={`Builder · ${topicStep(task.topic, task.rating)} · replays ${task.card}'s deliverable from ${task.start.slice(0, 7)}`}
        right={open ? (
          <Button tier="secondary" size="sm" disabled={!live || cancel.pending !== null}
            onClick={() => cancel.send("cancel", { "arena.cancel": { match: match.id } })}>Cancel match</Button>
        ) : undefined}
      />
      <PageScroll>
        <RefusalLine refusal={cancel.refusal ?? error} className="mb-3" />
        <Result match={match} nowMs={nowMs} />
        <TaskSection task={task} />
        <SidesSection match={match} />
        {a !== null && b !== null && (
          <>
            <SideDetail match={match} side={side} detail={side === "a" ? a : b} live={live} onSide={onSide} />
            <Judges match={match} invite={invite} live={live} onChanged={reload}
              onInvite={(on) => replaceRoute(matchPath(match.id, side, on))} />
          </>
        )}
        {match.status === "to-judge" && <YourVerdict match={match} live={live} onChanged={reload} />}
      </PageScroll>
    </main>
  );
}
