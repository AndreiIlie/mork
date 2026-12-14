import { Button } from "./ui/Button";
import { fromMarkdown } from "mdast-util-from-markdown";
import { gfmTableFromMarkdown } from "mdast-util-gfm-table";
import { gfmTable } from "micromark-extension-gfm-table";
import { useState } from "react";
import { Markdown } from "./Markdown";
import { TriagePanel } from "./Triage";
import { sendCommand } from "./bridge";
import { ago, coldMinutes } from "./format";
import { ChevronIcon, Cold } from "./icons";
import { OfferButtons, RefusalLine, useHandOffers } from "./offers";
import type { BriefView, DoorCommand, HandView, TriageView } from "./types";

export function AskLabel({ hand, nowMs }: { hand: HandView; nowMs: number }) {
  const cold = coldMinutes(hand.cold_at_ms, nowMs);
  const pill = hand.given ? "bg-gray-500" : hand.color === "red" ? "bg-red-700" : "bg-amber-700";
  return (
    <>
      <span className={`flex h-5 items-center px-2 text-label-12 font-medium text-background-100 ${pill}`}>Raised Hand</span>
      {hand.design && <span className="text-label-13 text-gray-900">design</span>}
      {hand.given && <span className="text-label-13 text-gray-900">Waiting for orchestrator</span>}
      {cold !== null && <Cold minutes={cold} />}
      <span className="font-mono text-label-12 tabular-nums text-gray-700">{ago(nowMs - hand.raised_ms)}</span>
    </>
  );
}

export function InlineAsk({ hand, triage, live }: { hand: HandView; triage?: TriageView; live: boolean }) {
  const { pending, refusals, press } = useHandOffers();
  const busy = pending[hand.ask] ?? null;
  const refusal = refusals[hand.ask] ?? null;
  const [answering, setAnswering] = useState<string | null>(null);
  const [answerError, setAnswerError] = useState<string | null>(null);
  // Options and the seat's pick come typed from its hand; an ask without them is plain prose.
  const choices = hand.kind === "answer" ? hand.choices : undefined;
  const options = (choices?.options ?? []).map((text, i) => ({ n: String(i + 1), text }));
  const pick = choices?.pick !== undefined ? String(choices.pick) : undefined;
  const why = choices?.reason ?? "";

  const choose = (n: string) => {
    if (!live || answering !== null || busy !== null) return;
    setAnswering(n);
    setAnswerError(null);
    sendCommand({ say: { place: hand.message_place, text: n, choice: Number(n) } })
      .catch((e: unknown) => setAnswerError(e instanceof Error ? e.message : String(e)))
      .finally(() => setAnswering(null));
  };

  const warning = hand.given && hand.unnotified && <p className="mt-2 text-label-13 text-gray-900">Automatic notifications are off. The orchestrator must check Mork manually.</p>;
  if (hand.kind === "triage" && triage?.ask === hand.ask && hand.card !== null) {
    return <>{warning}<TriagePanel cardId={hand.card} hand={hand} triage={triage} live={live}
      pending={busy} refusal={refusal} onPress={(offer) => press(hand.ask, offer)} /></>;
  }
  return (
    <div className="mt-2 max-w-[86ch]">
      {(hand.kind === "approve-brief" || hand.kind === "mock") && (
        <ApproveBody words={hand.words} brief={hand.brief} decisions={hand.decisions ?? []} />
      )}
      {options.length > 0 && (
        <div className="my-3 flex flex-col gap-2">
          {options.map((o) => (
            <label key={o.n} className={`flex w-fit max-w-full items-start gap-3 text-label-14 text-gray-1000 ${hand.given ? "" : "cursor-pointer"}`}>
              {hand.given ? <span className="flex h-7 w-7 shrink-0 items-center justify-center font-mono text-label-13 tabular-nums text-gray-900">{o.n}</span> : <Button
                tier="secondary"
                square
                size="sm"
                aria-label={`Choose ${o.n}. ${o.text}`}
                disabled={!live || answering !== null || busy !== null}
                onClick={() => choose(o.n)}
              >
                {o.n}
              </Button>}
              <span className="min-w-0 flex-1 py-1">
                {o.text}
                {o.n === pick && (
                  <span className="mt-0.5 block text-label-13 text-gray-900">
                    {hand.role ?? "seat"}&apos;s pick{why !== "" ? `: ${why}` : ""}
                  </span>
                )}
              </span>
            </label>
          ))}
        </div>
      )}
      {hand.kind === "door" && hand.door !== undefined && hand.door.argv.length > 0 && <DoorCommandBlock door={hand.door} />}
      {warning}
      <OfferButtons offers={hand.offers} pending={busy} live={live && answering === null}
        onPress={(offer) => press(hand.ask, offer)} className="mt-2 flex flex-wrap items-center gap-2" />
      <RefusalLine refusal={answerError ?? refusal} className="mt-2" />
    </div>
  );
}

/** A door hand's command as `once` would run it: its route, then each argument by index, JSON-quoted so no boundary hides. */
export function DoorCommandBlock({ door, className = "" }: { door: DoorCommand; className?: string }) {
  const n = door.argv.length;
  return (
    <div className={className}>
      <div className="flex flex-wrap items-center gap-x-2 font-mono text-label-12 tabular-nums text-gray-700">
        <span>via {door.via}</span>
        <span>{n} {n === 1 ? "arg" : "args"}</span>
      </div>
      <ol className="mt-1 divide-y divide-gray-400 border border-gray-400 bg-background-200">
        {door.argv.map((arg, i) => (
          <li key={i} className="flex items-start gap-3 px-3 py-1">
            <span className="w-6 shrink-0 font-mono text-label-12 tabular-nums text-gray-700">{i}</span>
            {/* Kept as written: runs of spaces are part of an argument. */}
            <span className="min-w-0 flex-1 whitespace-pre-wrap break-all font-mono text-label-12 text-gray-1000">{JSON.stringify(arg)}</span>
          </li>
        ))}
      </ol>
    </div>
  );
}

const bullets = (lines: string[]) => lines.map((l) => `- ${l}`).join("\n");

// One row of the plan's approve that stays closed until clicked, so the sketch above it is what he reads first.
function Fold({ label, count, text }: { label: string; count?: number; text: string }) {
  const [open, setOpen] = useState(false);
  return (
    <section data-unfold-row>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        className="flex cursor-pointer items-center gap-2 text-label-13 text-gray-900 hover:text-gray-1000"
      >
        <ChevronIcon open={open} className="text-gray-700" />
        <span>{label}</span>
        {count !== undefined && <span className="font-mono text-label-12 tabular-nums text-gray-700">{count}</span>}
      </button>
      {open && <Markdown text={text} className="mt-1 pl-5 text-gray-900" />}
    </section>
  );
}

// The outline's Build gate shows only its ordered deliverables (plus a visual card's mock link).
// A visual plan's approve points at its board in the Layers band and folds the board's text; no sketch and no board, plain prose.
function ApproveBody({ words, brief, decisions }: { words: string; brief?: BriefView; decisions: string[] }) {
  const deliverables = brief?.deliverables ?? [];
  if (deliverables.length > 0) {
    return (
      <div className="flex flex-col gap-2 text-copy-14 text-gray-1000">
        <ol className="space-y-2">
          {deliverables.map((d, i) => (
            <li key={i} className="flex gap-2.5">
              <span className="shrink-0 font-mono text-label-12 tabular-nums leading-5 text-gray-700">{i + 1}.</span>
              <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                <span className="text-label-14 font-medium text-gray-1000">{d.name}</span>
                {d.intent !== undefined && d.intent !== "" && <span className="text-copy-14 text-gray-900">{d.intent}</span>}
              </span>
            </li>
          ))}
        </ol>
        {brief?.mock !== undefined && <Markdown text={`mock: ${brief.mock}`} className="text-gray-1000" />}
      </div>
    );
  }
  const changes = brief?.changes ?? [];
  const code = brief?.code_shape ?? [];
  // With no sketch above it and no board to point at, the text is all the ask shows, so it stays open.
  const folded = changes.length > 0 || code.length > 0 || brief?.board === true;
  const head = "mb-1 text-label-13 font-medium text-gray-1000";
  return (
    <div className="flex flex-col gap-3 text-copy-14 text-gray-1000">
      {brief?.deliverable && <h3 className={head}>{brief.deliverable}</h3>}
      {brief?.board && <p>The plan is this deliverable&apos;s board in the Layers band: each box opens its node.</p>}
      {brief === undefined && <Markdown text={keepLines(words)} className="text-gray-1000" />}
      {changes.length > 0 && (
        <section>
          <h3 className={head}>What changes</h3>
          <Markdown text={bullets(changes)} className="text-gray-1000" />
        </section>
      )}
      {decisions.length > 0 && (
        <section>
          <h3 className={head}>Decisions</h3>
          <ol className="list-decimal space-y-1 pl-5">
            {decisions.map((d, i) => (
              <li key={i}>{d}</li>
            ))}
          </ol>
        </section>
      )}
      {code.length > 0 && <Fold label="Code shape" count={code.length} text={bullets(code)} />}
      {brief?.detail && folded && <Fold label="Full plan" text={brief.detail} />}
      {brief?.detail && !folded && <Markdown text={brief.detail} className="text-gray-1000" />}
      {brief?.mock !== undefined && <Markdown text={`mock: ${brief.mock}`} className="text-gray-1000" />}
    </div>
  );
}

interface MdNode {
  type: string;
  children?: MdNode[];
  position?: { start: { line: number }; end: { line: number } };
}

const GFM_TABLE_OPTS = { extensions: [gfmTable()], mdastExtensions: [gfmTableFromMarkdown()] };
const TABLE_ONLY = new Set(["table"]);
const VERBATIM_TYPES = new Set(["code", "table"]);

// Match the renderer's interpretation of fences, indentation, and GFM tables, including inside lists and quotes.
function linesOf(text: string, types: Set<string>): Set<number> {
  const found = new Set<number>();
  const walk = (node: MdNode) => {
    if (types.has(node.type) && node.position !== undefined) {
      for (let n = node.position.start.line; n <= node.position.end.line; n++) found.add(n - 1);
    }
    node.children?.forEach(walk);
  };
  walk(fromMarkdown(text, GFM_TABLE_OPTS));
  return found;
}

// An ask's lines stay apart: a list ends at a plain line, plain lines break where the seat broke them, and code or tables stay verbatim.
export function keepLines(text: string): string {
  const isItem = (l: string) => /^\s*(\d+\.|[-*])\s+/.test(l);
  const lines = text.split("\n");
  // Check tables before inserting list separators so a table starting on a list item line is not split by a blank line.
  const tables = linesOf(text, TABLE_ONLY);
  const separated = lines.flatMap((line, i) => {
    if (i > 0 && !tables.has(i - 1) && isItem(lines[i - 1]) && line.trim() !== "" && !isItem(line)) {
      return [null, line];
    }
    return [line];
  });
  // A list separator can start an indented code block. Check before adding hard breaks.
  const verbatim = linesOf(separated.join("\n"), VERBATIM_TYPES);
  return separated
    .map((line, i) => {
      if (i === 0) return line;
      // A literal list marker inside code or a table cannot introduce a separator.
      if (line === null) return verbatim.has(i - 1) ? "" : "\n";
      const prev = separated[i - 1];
      if (verbatim.has(i) || verbatim.has(i - 1) || prev === null || prev.trim() === "" || line.trim() === "") {
        return `\n${line}`;
      }
      return isItem(prev) || isItem(line) ? `\n${line}` : `  \n${line}`;
    })
    .join("");
}
