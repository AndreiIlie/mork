import { PROGRESS_MARK, PROGRESS_TONE, plural } from "./format";
import type { ListStep, StepStatus } from "./types";

// Few rows show: finished steps at the start fold into a count, and steps past the rows are counted.
const ROWS_SHOWN = 7;

const LOOK: Record<StepStatus, { mark: string; tone: string }> = {
  completed: { mark: PROGRESS_MARK.done, tone: PROGRESS_TONE.done },
  "in-progress": { mark: PROGRESS_MARK.current, tone: PROGRESS_TONE.current },
  pending: { mark: PROGRESS_MARK["to-come"], tone: PROGRESS_TONE["to-come"] },
  skipped: { mark: "–", tone: "text-gray-700" },
  failed: { mark: "✕", tone: "text-gray-1000" },
};

const finished = (s: ListStep) => s.status === "completed" || s.status === "skipped";

/** A running seat's own task list above its composer: how many are done, then its steps in the order the seat made them. */
export function TaskList({ steps }: { steps: ListStep[] }) {
  let first = 0;
  while (steps.length - first > ROWS_SHOWN && finished(steps[first]!)) first += 1;
  const shown = steps.slice(first, first + ROWS_SHOWN);
  const more = steps.length - first - shown.length;
  const done = steps.filter((s) => s.status === "completed").length;
  return (
    <section aria-label="Task list" className="shrink-0 border-t border-gray-400 px-gutter py-3 text-label-12">
      <h3 className="flex items-baseline gap-3 text-gray-900">
        <span>Tasks</span>
        <span className="font-mono tabular-nums text-gray-700">
          {done}/{steps.length}
        </span>
      </h3>
      <ol className="mt-2">
        {first > 0 && (
          <li className="py-0.5 text-gray-700">
            {first} earlier {plural(first, "step", "steps")} finished
          </li>
        )}
        {shown.map((s) => (
          <li key={s.id} className={`flex items-baseline gap-2 py-0.5 ${LOOK[s.status].tone}`}>
            <span className="w-3 shrink-0 text-center font-mono">{LOOK[s.status].mark}</span>
            <span className="min-w-0 flex-1 truncate" title={s.words}>
              {s.words}
            </span>
          </li>
        ))}
        {more > 0 && <li className="py-0.5 text-gray-700">{more} more</li>}
      </ol>
    </section>
  );
}
