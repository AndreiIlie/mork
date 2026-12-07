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

/** What the dock may show: Request changes and Flesh out while the card is live, Approve D<n> while the current deliverable's plan waits on its approve ask. */
export function allowList(live: boolean, approveAsk: string | null, current: number): string[] {
  return [...(live ? ["request_changes", "flesh_out"] : []), ...(approveAsk === null ? [] : [`approve:${current}`])];
}

/** The operator's command a decision sends with the dock's line once it went, checked against what the dock was allowed and the ask it showed; or why it is refused. */
export function decisionCommand(card: string, d: PlatDecision, allowed: string[], ask: string | null):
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
  if (d.decision === "approve" && n !== null && allowed.includes(`approve:${n}`) && ask !== null) {
    return { command: { approve: { card, ask } }, sent: `Approved D${n}'s plan.` };
  }
  return { refused: `${typeof d.decision === "string" ? d.decision : "That decision"} isn't offered on this map now.` };
}

interface Served {
  port: number;
  plan: boolean;
}

const ENDED = ["done", "closed"];

function words(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** A plat card's map: plat's own viewer and dock in a frame, served by the card's walled plat serve while it is open. */
export function PlatMap({ card, approveAsk, current, live }: {
  card: CardHeader;
  /** The card's open `approve-brief` ask, if any. */
  approveAsk: string | null;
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
  const allowed = allowList(!ENDED.includes(card.stage), approveAsk, current);
  const latest = useRef({ allowed, approveAsk });
  latest.current = { allowed, approveAsk };
  // What the dock was last allowed, and the plan offer open then: an Approve approves only that offer.
  const ready = useRef<{ allowed: string[]; approveAsk: string | null }>({ allowed: [], approveAsk: null });
  const origin = served && `http://127.0.0.1:${served.port}`;

  // Opened, and opened again to refetch whenever the plan offer, the stage or the head moves, or the link comes back.
  useEffect(() => {
    if (!live) return;
    let gone = false;
    requestCommand({ "plat.map": { card: card.id, open: true } }).then((answer) => {
      if (gone) return;
      const next = (answer as { "plat.map": Served })["plat.map"];
      const was = shownServed.current;
      setError(null);
      if (was?.port === next.port && was.plan === next.plan) {
        frame.current?.contentWindow?.postMessage({ type: "plat.reload" }, `http://127.0.0.1:${next.port}`);
      } else setServed({ port: next.port, plan: next.plan });
    }, (e: unknown) => {
      if (gone) return;
      setError(words(e));
      setServed(null);
    });
    return () => {
      gone = true;
    };
  }, [card.id, live, approveAsk, card.stage, head]);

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
        ready.current = latest.current;
        post({ type: "plat.allow", decisions: ready.current.allowed });
      } else if (data?.type === "plat.decision" && typeof data.decision === "object" && data.decision !== null) {
        const made = decisionCommand(card.id, data.decision, ready.current.allowed, ready.current.approveAsk);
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
