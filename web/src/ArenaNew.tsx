import { useState } from "react";
import { ArenaCrumbs, elo, money, readStatus } from "./Arena";
import { LEFT, SEGMENTS, Segment, VENDOR } from "./SeatModel";
import { pairWords, samePair, scoresOf, startMatch, topicWords, useArena } from "./arena";
import { modelTakesEffort, plural, shortAge } from "./format";
import { RefusalLine } from "./offers";
import { matchPath, navigate } from "./route";
import type { Effort, ModelChoice, Pair, ScoreView, Task } from "./types";
import { Button } from "./ui/Button";
import { List, Row } from "./ui/List";
import { PageHeader, PageScroll } from "./ui/Page";
import { SectionHead } from "./ui/Section";

export interface ModelRowsProps {
  pick: Pair | undefined;
  onPick: (pair: Pair) => void;
  choices: ModelChoice[];
  efforts: Effort[];
  /** Offers only these pairs when given, the rest disabled with `shut` as their reason. */
  scored?: ScoreView[];
  shut?: string;
}

/** A CLI row of models and an effort row; a model that can't take the chosen effort moves it to its highest open one. */
export function ModelRows({ pick, onPick, choices, efforts, scored, shut }: ModelRowsProps) {
  const open = (pair: Pair) =>
    modelTakesEffort(pair.cli, pair.model, pair.effort) && (scored === undefined || scored.some((r) => samePair(r.pair, pair)));
  const openEfforts = (c: ModelChoice) => efforts.filter((effort) => open({ cli: c.cli, model: c.model, effort }));
  const choose = (c: ModelChoice) => {
    const valid = openEfforts(c);
    const effort = pick !== undefined && valid.includes(pick.effort) ? pick.effort : valid[valid.length - 1];
    if (effort !== undefined) onPick({ cli: c.cli, model: c.model, effort });
  };
  const clis = [...new Set(choices.map((c) => c.cli))];
  const shown = pick === undefined ? [] : efforts.filter((e) => modelTakesEffort(pick.cli, pick.model, e));
  return (
    <div className="flex flex-col gap-2">
      {clis.map((cli) => (
        <div key={cli} className="flex flex-wrap items-center gap-3">
          <span className={LEFT}>{VENDOR[cli] ?? cli}</span>
          <div className={SEGMENTS}>
            {choices.filter((c) => c.cli === cli).map((c) => {
              const off = openEfforts(c).length === 0;
              return (
                <Segment key={`${c.cli}:${c.model}`} label={c.label} on={pick?.cli === c.cli && pick.model === c.model}
                  disabled={off} title={off ? shut : undefined} onPick={() => choose(c)} />
              );
            })}
          </div>
        </div>
      ))}
      {pick !== undefined && (
        <div className="flex flex-wrap items-center gap-3">
          <span className={LEFT}>Effort</span>
          <div className={SEGMENTS}>
            {shown.map((e) => {
              const off = !open({ ...pick, effort: e });
              return (
                <Segment key={e} label={e} on={e === pick.effort}
                  disabled={off} title={off ? shut : undefined} onPick={() => onPick({ ...pick, effort: e })} />
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

function scoreWords(pair: Pair | undefined, rows: ScoreView[]): string {
  if (pair === undefined) return "No pair is scored for this topic.";
  const row = rows.find((r) => samePair(r.pair, pair));
  const name = `${pair.model} ${pair.effort} on ${pair.cli}`;
  if (row === undefined) return name;
  return `${name} · Elo ${elo(row.elo)} · ${money(row.price)} a task · ${row.matches} ${plural(row.matches, "match", "matches")}`;
}

interface PickerProps {
  label: string;
  pick: Pair | undefined;
  onPick: (pair: Pair) => void;
  rows: ScoreView[];
  topic: string;
  choices: ModelChoice[];
  efforts: Effort[];
}

function Picker({ label, pick, onPick, rows, topic, choices, efforts }: PickerProps) {
  return (
    <div role="group" aria-label={label} className="min-w-0 flex-auto border border-gray-400 px-edge py-3">
      <div className="mb-3 text-label-13 text-gray-1000">{label}</div>
      <ModelRows pick={pick} onPick={onPick} choices={choices} efforts={efforts} scored={rows} shut={`no builder ${topic} score`} />
      <p className="mt-3 text-label-12 text-gray-900">{scoreWords(pick, rows)}</p>
    </div>
  );
}

function taskKey(t: Task): string {
  return `${t.card}/${t.deliverable}`;
}

function TaskList({ tasks, chosen, onChoose, nowMs }: { tasks: Task[]; chosen: Task | undefined; onChoose: (key: string) => void; nowMs: number }) {
  return (
    <List>
      {tasks.map((d) => (
        <Row key={taskKey(d)} onClick={() => onChoose(taskKey(d))} active={chosen !== undefined && taskKey(d) === taskKey(chosen)}>
          <span className="grid min-w-0 flex-1 grid-cols-[76px_minmax(0,1fr)] items-baseline gap-x-3">
            <span className="font-mono text-label-13 font-medium text-gray-1000">{d.card}</span>
            <span className="truncate text-label-14 text-gray-1000">{d.title}</span>
            <span className="col-start-2 mt-0.5 flex flex-wrap gap-x-2 text-label-12">
              <span className="text-gray-900">{d.name}</span>
              <span className="font-mono tabular-nums text-gray-700">{topicWords(d.topic)} {d.rating.toFixed(1)} · landed {shortAge(nowMs - d.landed_ms)}</span>
            </span>
          </span>
        </Row>
      ))}
    </List>
  );
}

// The scored pairs the pickers can show: a model the catalog still offers, at an effort it takes there.
function offered(rows: ScoreView[], choices: ModelChoice[], efforts: Effort[]): ScoreView[] {
  return rows.filter(({ pair: p }) =>
    choices.some((c) => c.cli === p.cli && c.model === p.model) && efforts.includes(p.effort) && modelTakesEffort(p.cli, p.model, p.effort));
}

// A picker keeps its pair while the task's topic scores it; otherwise it takes the highest-Elo pair the other doesn't hold.
function picks(rows: ScoreView[], chosen: { first?: Pair; second?: Pair }): [Pair | undefined, Pair | undefined] {
  const keep = (p: Pair | undefined) => (p !== undefined && rows.some((r) => samePair(r.pair, p)) ? p : undefined);
  const other = (p: Pair | undefined) => rows.find((r) => p === undefined || !samePair(r.pair, p))?.pair;
  const keptSecond = keep(chosen.second);
  const first = keep(chosen.first) ?? other(keptSecond);
  return [first, keptSecond ?? other(first)];
}

/** Set a match by hand: a landed deliverable and two pairs scored for its topic. */
export function ArenaNew({ live, nowMs, stamp }: { live: boolean; nowMs: number; stamp: number }) {
  const { data, error } = useArena(live, stamp);
  const [key, setKey] = useState<string | null>(null);
  const [chosen, setChosen] = useState<{ first?: Pair; second?: Pair }>({});
  const [pending, setPending] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const tasks = data?.tasks ?? [];
  const task = tasks.find((t) => taskKey(t) === key) ?? tasks[0];
  const topic = task?.topic ?? data?.scores[0]?.topic;
  const choices = data?.choices ?? [];
  const efforts = data?.efforts ?? [];
  const rows = topic === undefined ? [] : offered(scoresOf(data, topic), choices, efforts);
  const [first, second] = picks(rows, chosen);
  const same = first !== undefined && second !== undefined && samePair(first, second);
  const ready = task !== undefined && first !== undefined && second !== undefined && !same;
  const start = () => {
    if (!ready) return;
    setPending(true);
    setRefusal(null);
    startMatch({ card: task.card, deliverable: task.deliverable, pairs: [pairWords(first), pairWords(second)] })
      .then((id) => navigate(matchPath(id)))
      .catch((e: unknown) => setRefusal(e instanceof Error ? e.message : String(e)))
      .finally(() => setPending(false));
  };
  const words = topic === undefined ? "" : topicWords(topic);
  const pickerProps = { rows, topic: words, choices, efforts };
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <PageHeader
        crumbs={<ArenaCrumbs here="New match" />}
        title="Set a match by hand"
        description="You pick the task and both models. Which one is A and which is B stays hidden until you judge."
      />
      <PageScroll>
        {error !== null && <p role="alert" className="mb-3 text-label-13 text-red-900">{error}</p>}
        <section className="mb-8">
          <SectionHead title="Task" note="builder deliverables of landed cards" />
          {tasks.length === 0 ? (
            <p className="text-label-13 text-gray-700">{data === null ? readStatus(live, error) : "No landed deliverable to replay yet."}</p>
          ) : <TaskList tasks={tasks} chosen={task} onChoose={setKey} nowMs={nowMs} />}
        </section>
        {data !== null && (
          <section className="mb-8">
            <SectionHead title="Models" note={`pairs scored for builder ${words}`} />
            {/* Side by side once both fit at their widest row (agy's), stacked below that. */}
            <div className="flex flex-wrap gap-4">
              <Picker label="First model" pick={first} onPick={(p) => setChosen({ first: p, second })} {...pickerProps} />
              <Picker label="Second model" pick={second} onPick={(p) => setChosen({ first, second: p })} {...pickerProps} />
            </div>
          </section>
        )}
        <div className="flex flex-wrap items-center gap-3">
          <Button tier="primary" disabled={!live || pending || !ready} title={same ? "Pick two different models" : undefined} onClick={start}>
            Start match
          </Button>
          <Button tier="ghost" onClick={() => navigate("/arena")}>Cancel</Button>
          {task !== undefined && (
            <span className="text-label-12 text-gray-700">
              {same ? "Both pickers hold the same model and effort: change one." : `Both sides replay ${task.card}'s ${task.name} from ${task.start.slice(0, 7)}, each in a clone of its own.`}
            </span>
          )}
        </div>
        <RefusalLine refusal={refusal} className="mt-2" />
      </PageScroll>
    </main>
  );
}
