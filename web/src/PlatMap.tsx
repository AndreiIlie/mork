import { useEffect, useRef, useState } from "react";
import { requestCommand, sendCommand } from "./bridge";
import type { CardHeader, Command } from "./types";

/** A decision plat's embedded dock posts, in plat wait's field names; any field may be missing or malformed. */
export interface PlatDecision {
  decision?: unknown;
  plan?: unknown;
  deliverable?: unknown;
  comments?: unknown;
  node?: unknown;
}

/** The card's open asks the dock can answer: its plan's `approve-brief` and its `plat-mismatch`, each null when none waits. */
export interface MapAsks {
  approve: string | null;
  mismatch: string | null;
}

/** What the dock may show: Request changes and Flesh out while the card is live, Approve D<n> while the current deliverable's plan waits on its approve ask, Fix code and Accept & amend map while its mismatches wait on theirs. */
export function allowList(live: boolean, asks: MapAsks, current: number): string[] {
  return [
    ...(live ? ["request_changes", "flesh_out"] : []),
    ...(asks.approve === null ? [] : [`approve:${current}`]),
    ...(asks.mismatch === null ? [] : [`fix_code:${current}`, `accept_amend:${current}`]),
  ];
}

/** The operator's command a decision sends with the dock's line once it went, checked against what the dock was allowed and the asks it showed; or why it is refused. */
export function decisionCommand(card: string, d: PlatDecision, allowed: string[], asks: MapAsks):
  { command: Command; sent: string } | { refused: string } {
  if (d.decision === "request_changes" && allowed.includes("request_changes")) {
    if (typeof d.comments !== "string" || !d.comments.trim()) return { refused: "There are no comments to send." };
    const from = typeof d.deliverable === "number" ? `From the plat map, D${d.deliverable}:` : "From the plat map:";
    return { command: { say: { place: card, text: `${from}\n\n${d.comments}` } }, sent: `Sent your comments to ${card}'s room.` };
  }
  if (d.decision === "flesh_out" && allowed.includes("flesh_out")) {
    if (typeof d.node !== "string" || !d.node) return { refused: "The dock named no box to flesh out." };
    const text = `Flesh out the plat map's box \`${d.node}\`: plan its code items and rules.`;
    return { command: { say: { place: card, text } }, sent: `Asked in ${card}'s room for box ${d.node} to be fleshed out.` };
  }
  const n = typeof d.deliverable === "number" ? d.deliverable : null;
  if (d.decision === "approve" && n !== null && allowed.includes(`approve:${n}`) && asks.approve !== null) {
    return { command: { approve: { card, ask: asks.approve } }, sent: `Approved D${n}'s plan.` };
  }
  if (d.decision === "fix_code" && n !== null && allowed.includes(`fix_code:${n}`) && asks.mismatch !== null) {
    const command: Command = { "plat.mismatch": { card, ask: asks.mismatch, choice: "fix" } };
    return { command, sent: `Sent D${n}'s mismatches to ${card}'s builder to fix.` };
  }
  if (d.decision === "accept_amend" && n !== null && allowed.includes(`accept_amend:${n}`) && asks.mismatch !== null) {
    const command: Command = { "plat.mismatch": { card, ask: asks.mismatch, choice: "amend" } };
    return { command, sent: `Amending D${n}'s plat plan to the built code.` };
  }
  return { refused: `${typeof d.decision === "string" ? d.decision : "That decision"} isn't offered on this map now.` };
}

interface Served {
  port: number;
  plan: boolean;
  /** The served plan's sha256, as plat's `plat.ready` reports the plan it shows; null with no plan. */
  sha256: string | null;
}

/** What the dock may do for the plan it shows. */
export interface Shown {
  allowed: string[];
  asks: MapAsks;
}

const NOTHING: Shown = { allowed: [], asks: { approve: null, mismatch: null } };

/** What a frame showing plan `sha256` is allowed once ready: `wanted` when it shows the served copy the asks were read with, else a reload, and after one reload nothing an ask answers. */
export function readyStep(sha256: unknown, served: string | null, wanted: Shown, reloaded: boolean): Shown | "reload" {
  if ((sha256 ?? null) === served) return wanted;
  if (!reloaded) return "reload";
  return { allowed: wanted.allowed.filter((d) => !d.includes(":")), asks: NOTHING.asks };
}

const ENDED = ["done", "closed"];

function words(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** A plat card's map: plat's own viewer and dock in a frame, served by the card's walled plat serve while it is open. */
export function PlatMap({ card, approveAsk, mismatchAsk, current, live }: {
  card: CardHeader;
  /** The card's open `approve-brief` ask, if any. */
  approveAsk: string | null;
  /** The card's open `plat-mismatch` ask, if any. */
  mismatchAsk: string | null;
  /** The current deliverable's number, from 1. */
  current: number;
  /** Whether the window's link to Mork is up. */
  live: boolean;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [served, setServed] = useState<Served | null>(null);
  const [error, setError] = useState<string | null>(null);
  const shownServed = useRef(served);
  shownServed.current = served;
  const head = card.facts.flatMap((f) => (f.fact === "head" ? [f.head] : []))[0] ?? null;
  const asks: MapAsks = { approve: approveAsk, mismatch: mismatchAsk };
  const allowed = allowList(!ENDED.includes(card.stage), asks, current);
  const latest = useRef<Shown>({ allowed, asks });
  latest.current = { allowed, asks };
  // The copy the last open wrote and what the dock may do for it, and whether a frame showing another was told to reload.
  const wanted = useRef<{ sha256: string | null; shown: Shown; reloaded: boolean }>({ sha256: null, shown: NOTHING, reloaded: false });
  // What the dock was last allowed, and the asks open then: a click answers only the ask the map showed.
  const ready = useRef<Shown>(NOTHING);
  const origin = served && `http://127.0.0.1:${served.port}`;

  // The pending stamp keeps the draft on screen. Refetch when the stamp replaces it with the approved plan.
  useEffect(() => {
    if (!live) return;
    let gone = false;
    const shown = latest.current;
    requestCommand({ "plat.map": { card: card.id, open: true } }).then((answer) => {
      if (gone) return;
      const next = (answer as { "plat.map": Served })["plat.map"];
      const was = shownServed.current;
      wanted.current = { sha256: next.sha256, shown, reloaded: false };
      setError(null);
      if (was?.port === next.port && was.plan === next.plan) {
        frame.current?.contentWindow?.postMessage({ type: "plat.reload" }, `http://127.0.0.1:${next.port}`);
      } else setServed(next);
    }, (e: unknown) => {
      if (gone) return;
      setError(words(e));
      setServed(null);
    });
    return () => {
      gone = true;
    };
  }, [card.id, live, approveAsk, mismatchAsk, card.stage, card.plat_stamp_pending, head, current]);

  useEffect(() => () => {
    sendCommand({ "plat.map": { card: card.id, open: false } }).catch(() => undefined);
  }, [card.id]);

  // Only the frame this map made, at its own origin, is heard.
  useEffect(() => {
    if (origin === null) return;
    const post = (message: unknown) => frame.current?.contentWindow?.postMessage(message, origin);
    const onMessage = (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow || event.origin !== origin) return;
      const data = event.data as { type?: unknown; decision?: PlatDecision } | null;
      if (data?.type === "plat.ready") {
        // A frame that loaded before the copy was rewritten shows an older plan: it reloads before anything is allowed.
        const step = readyStep((data as { sha256?: unknown }).sha256, wanted.current.sha256, wanted.current.shown, wanted.current.reloaded);
        if (step === "reload") {
          wanted.current.reloaded = true;
          post({ type: "plat.reload" });
          return;
        }
        ready.current = step;
        post({ type: "plat.allow", decisions: step.allowed });
      } else if (data?.type === "plat.decision" && typeof data.decision === "object" && data.decision !== null) {
        const made = decisionCommand(card.id, data.decision, ready.current.allowed, ready.current.asks);
        if ("refused" in made) post({ type: "plat.status", ok: false, lines: [made.refused] });
        else sendCommand(made.command).then(
          () => post({ type: "plat.status", ok: true, lines: [made.sent] }),
          (e: unknown) => post({ type: "plat.status", ok: false, lines: [words(e)] }),
        );
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [origin, card.id]);

  if (error !== null || served === null) {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center p-8">
        {error !== null
          ? <p role="alert" className="max-w-[640px] whitespace-pre-wrap text-copy-14 text-red-900">{error}</p>
          : <p className="text-copy-14 text-gray-900">Starting the map…</p>}
      </div>
    );
  }
  const query = new URLSearchParams({ ...(served.plan ? { plan: card.id } : {}), parent: window.location.origin });
  return <iframe ref={frame} title={`${card.id}'s plat map`} src={`${origin}/?${query}`} className="min-h-0 w-full flex-1 border-0 bg-background-100" />;
}
