import { Button } from "./ui/Button";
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
      {hand.given && <span className="text-label-13 text-gray-900">sent to orchestrator</span>}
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

  if (hand.kind === "triage" && triage?.ask === hand.ask && hand.card !== null) {
    return <TriagePanel cardId={hand.card} hand={hand} triage={triage} live={live}
      pending={busy} refusal={refusal} onPress={(offer) => press(hand.ask, offer)} />;
  }
  return (
    <div className="mt-2 max-w-[86ch]">
      {(hand.kind === "approve-brief" || hand.kind === "mock") && (
        <ApproveBody words={hand.words} brief={hand.brief} decisions={hand.decisions ?? []} />
      )}
      {options.length > 0 && (
        <div className="my-3 flex flex-col gap-2">
          {options.map((o) => (
            <label key={o.n} className="flex w-fit max-w-full cursor-pointer items-start gap-3 text-label-14 text-gray-1000">
              <Button
                tier="secondary"
                square
                size="sm"
                aria-label={`Choose ${o.n}. ${o.text}`}
                disabled={!live || answering !== null || busy !== null}
                onClick={() => choose(o.n)}
              >
                {o.n}
              </Button>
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

// The plan's approve: its typed sketch's changes and the card's decisions; its code shape folds.
// A recap without the typed sketch shows its words as plain prose, the decisions still under them.
function ApproveBody({ words, brief, decisions }: { words: string; brief?: BriefView; decisions: string[] }) {
  const [open, setOpen] = useState(false);
  const changes = brief?.changes ?? [];
  const code = brief?.code_shape ?? [];
  const head = "mb-1 text-label-13 font-medium text-gray-1000";
  return (
    <div className="flex flex-col gap-3 text-copy-14 text-gray-1000">
      {brief?.deliverable && <h3 className={head}>{brief.deliverable}</h3>}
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
      {code.length > 0 && (
        <section data-unfold-row>
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
            className="flex cursor-pointer items-center gap-2 text-label-13 text-gray-900 hover:text-gray-1000"
          >
            <ChevronIcon open={open} className="text-gray-700" />
            <span>Code shape</span>
            <span className="font-mono text-label-12 tabular-nums text-gray-700">{code.length}</span>
          </button>
          {open && <Markdown text={bullets(code)} className="mt-1 pl-5 text-gray-900" />}
        </section>
      )}
      {brief?.detail && <Markdown text={brief.detail} className="text-gray-1000" />}
      {brief?.mock !== undefined && <Markdown text={`mock: ${brief.mock}`} className="text-gray-1000" />}
    </div>
  );
}

interface Fence {
  ch: string;
  len: number;
  quoteDepth: number;
}

function countQuotes(line: string): number {
  const m = /^(?:[ \t]*>)+/.exec(line);
  return m === null ? 0 : (m[0].match(/>/g) ?? []).length;
}

function fenceOpen(line: string): Fence | null {
  const body = line.replace(/^(?:[ \t]*(?:>|(?:\d+\.|[-*+])[ \t]+))*[ \t]*/, "");
  const m = /^(`{3,}|~{3,})(.*)$/.exec(body);
  if (m === null) return null;
  if (m[1][0] === "`" && m[2].includes("`")) return null;
  return { ch: m[1][0], len: m[1].length, quoteDepth: countQuotes(line) };
}

function fenceClose(line: string, open: Fence): boolean {
  const body = line.replace(/^(?:[ \t]*>)*[ \t]*/, "");
  const m = /^(`{3,}|~{3,})[ \t]*$/.exec(body);
  return m !== null && m[1][0] === open.ch && m[1].length >= open.len;
}

// An ask's lines stay apart: a list ends at a plain line, plain lines break where the seat broke them, and fenced code stays verbatim.
export function keepLines(text: string): string {
  const isItem = (l: string) => /^\s*(\d+\.|[-*])\s+/.test(l);
  const lines = text.split("\n");
  let open: Fence | null = null;
  let prevWasClose = false;
  return lines
    .map((l, i) => {
      if (open !== null && countQuotes(l) < open.quoteDepth) {
        open = null;
        prevWasClose = false;
      }
      if (open !== null) {
        if (fenceClose(l, open)) {
          open = null;
          prevWasClose = true;
        }
        return `\n${l}`;
      }
      const nextOpen = fenceOpen(l);
      let out: string;
      if (i === 0) {
        out = l;
      } else {
        const prev = lines[i - 1];
        if (prevWasClose || prev.trim() === "" || l.trim() === "") out = `\n${l}`;
        else if (isItem(prev) && !isItem(l)) out = `\n\n${l}`;
        else if (nextOpen !== null) out = `\n${l}`;
        else if (!isItem(prev) && !isItem(l)) out = `  \n${l}`;
        else out = `\n${l}`;
      }
      prevWasClose = false;
      if (nextOpen !== null) open = nextOpen;
      return out;
    })
    .join("");
}
