import { useState } from "react";
import { shortAge } from "./format";
import type { Arm, QualityInterval, QualityLeaderboard, QualityPick } from "./types";
import { List, Row, type TableColumn } from "./ui/List";
import { SectionHead } from "./ui/Section";
import { Segmented } from "./ui/Segmented";

const seats = ["Foreman", "Builder", "Reviewer"] as const;
const modelColumn = { label: "Model / effort", kind: "identity" } as const;
const pickColumns: TableColumn[] = [
  { label: "Card / seat", kind: "identity" }, { label: "When" }, { label: "Mode" },
  { label: "Router pick" }, { label: "Launched" },
];

type Seat = typeof seats[number];

function capitalize(word: string): string {
  return word.charAt(0).toUpperCase() + word.slice(1);
}

function Identity({ arm, rank }: { arm: Arm; rank?: number }) {
  return (
    <span className="inline-flex items-center gap-3">
      {rank !== undefined && <span className="w-4 text-right font-mono text-label-12 tabular-nums text-gray-700">{rank}</span>}
      <span>
        <span className="block text-gray-1000">
          {arm.model}<span className="ml-2 font-mono text-label-12 text-gray-900">{arm.effort}</span>
        </span>
        <span className="block text-label-12 text-gray-700">{arm.cli}</span>
      </span>
    </span>
  );
}

function Interval({ estimate }: { estimate: QualityInterval }) {
  const { mean, low, high } = estimate;
  const value = Math.round(mean * 100);
  const lower = Math.round(low * 100);
  const upper = Math.round(high * 100);
  return (
    <div role="img" className="min-w-[180px] max-w-[280px]"
      aria-label={`${value}% estimate, 80% interval ${lower}% to ${upper}%`}>
      <div aria-hidden="true" className="flex items-baseline justify-between gap-2 font-mono text-label-12 tabular-nums">
        <span className="font-medium text-gray-1000">{value}%</span>
        <span className="text-gray-700">{lower}–{upper}%</span>
      </div>
      <div aria-hidden="true" className="relative mt-1.5 h-3">
        <div className="absolute inset-x-0 top-1/2 h-px bg-gray-400" />
        <div className="absolute inset-y-0 left-0 w-px bg-gray-400" />
        <div className="absolute inset-y-0 left-1/2 w-px bg-gray-400" />
        <div className="absolute inset-y-0 right-0 w-px bg-gray-400" />
        <div
          className="absolute top-1/2 h-px border-x border-gray-950 bg-gray-900"
          style={{ left: `${low * 100}%`, right: `${(1 - high) * 100}%` }}
        />
        <div
          className="absolute top-px h-[11px] w-px bg-gray-1000"
          style={{ left: `min(${mean * 100}%, 100% - 1px)` }}
        />
      </div>
    </div>
  );
}

const metricNote: Record<Seat, string> = {
  Foreman: "Estimates assume average difficulty. The foreman gets credit for the card’s clean review.",
  Builder: "Estimates assume average difficulty and include the first judged candidate’s test suite.",
  Reviewer: "Ranked by catch rate × precision. Catch rate compares reviewers on shared rounds. Precision estimates the share of decided findings fixed.",
};

export function Leaderboard({ data, status }: { data?: QualityLeaderboard; status: string }) {
  const [seat, setSeat] = useState<Seat>("Foreman");
  const [lens, setLens] = useState("");
  const reviewing = seat === "Reviewer";
  const lenses = data?.reviewers.map(slice => slice.lens ?? "") ?? [""];
  const columns: TableColumn[] = reviewing ? [
    modelColumn, { label: "Catch rate" }, { label: "Catch weight", kind: "number" },
    { label: "Precision" }, { label: "Precision weight", kind: "number" },
  ] : [
    modelColumn, { label: seat === "Builder" ? "Clean completion" : "Clean review" },
    { label: "Weight", kind: "number" },
  ];
  const fits = seat === "Foreman" ? data?.foremen : data?.builders;
  const rows = reviewing
    ? data?.reviewers.find(slice => (slice.lens ?? "") === lens)?.rows.map(row => ({
      arm: row.arm, metrics: [row.catch_rate, row.precision],
    }))
    : fits?.map(row => ({ arm: row.arm, metrics: [row.rate] }));

  return (
    <section className="mb-8" aria-label="Model Leaderboard">
      <SectionHead title="Model Leaderboard" note="90 days of journal evidence" />
      <div className="mb-3 flex flex-wrap items-center gap-x-4 gap-y-2">
        <div role="group" aria-label="Seat"><Segmented options={seats} value={seat} onChange={setSeat} /></div>
        {reviewing && data && (
          <div className="flex flex-wrap items-center gap-2" role="group" aria-label="Review lens">
            <span className="text-label-12 text-gray-700">Review lens</span>
            <Segmented compact options={lenses} value={lens} onChange={setLens}
              label={name => name ? capitalize(name) : "All lenses"} />
          </div>
        )}
      </div>
      {rows?.length ? <>
        <List table={{ label: "Model Leaderboard", columns }}>
          {rows.map(({ arm, metrics }, i) => (
            <Row key={`${arm.cli}/${arm.model}/${arm.effort}`} columns={columns} cells={[
              <Identity arm={arm} rank={i + 1} />,
              ...metrics.flatMap(estimate => [<Interval estimate={estimate} />, estimate.weight.toFixed(1)]),
            ]} />
          ))}
        </List>
        <p className="mt-2 text-label-12 text-gray-700">
          Bars show approximate 80% intervals. Weight counts recent evidence more and excludes priors.
        </p>
        <p className="mt-1 text-label-12 text-gray-700">{metricNote[seat]}</p>
      </> : <p className="text-label-13 text-gray-700">{data ? "No ranking evidence for this selection." : status}</p>}
    </section>
  );
}

export function RouterPicks({ picks, status, nowMs }: { picks?: QualityPick[]; status: string; nowMs: number }) {
  return (
    <section className="mb-8">
      <SectionHead title="Recent Router Picks" note="Latest 20" />
      {picks?.length ? (
        <List table={{ label: "Recent Router Picks", columns: pickColumns }}>
          {picks.map(({ seq, time_ms, agent, mode, pick, launched }) => (
            <Row key={seq} columns={pickColumns} cells={[
              <span className="font-mono text-label-12">{agent}</span>,
              <span className="font-mono text-label-12 tabular-nums text-gray-700">{shortAge(nowMs - time_ms)}</span>,
              <span className="text-gray-900">{capitalize(mode)}</span>,
              pick ? <Identity arm={pick} /> : <span className="text-gray-700">No eligible pick</span>,
              launched ? <Identity arm={launched} /> : <span className="text-gray-700">No launch recorded</span>,
            ]} />
          ))}
        </List>
      ) : <p className="text-label-13 text-gray-700">{picks ? "No router picks for this selection." : status}</p>}
    </section>
  );
}
