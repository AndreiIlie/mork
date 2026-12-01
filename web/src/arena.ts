import { useEffect, useState } from "react";
import { requestCommand } from "./bridge";
import type { ArenaAnswer, ArenaView, DiffAnswer, FileDiff, MatchAnswer, MatchView, Pair, ScoreView, Topic } from "./types";

const POLL_MS = 60_000;

/** One Arena read, polled while the link is live and read again at once when `stamp` moves or `reload` is called. */
function usePoll<T>(live: boolean, key: string | null, stamp: number, read: (key: string) => Promise<T>) {
  const [snapshot, setSnapshot] = useState<{ key: string; data: T } | null>(null);
  const [failure, setFailure] = useState<{ key: string; error: string } | null>(null);
  const [asked, setAsked] = useState(0);

  useEffect(() => {
    if (!live || key === null) return;
    let active = true;
    let pending = false;
    async function load(at: string) {
      if (pending) return;
      pending = true;
      try {
        const data = await read(at);
        if (active) {
          setSnapshot({ key: at, data });
          setFailure(null);
        }
      } catch (e) {
        if (active) setFailure({ key: at, error: e instanceof Error ? e.message : String(e) });
      } finally {
        pending = false;
      }
    }
    void load(key);
    const timer = window.setInterval(() => void load(key), POLL_MS);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
    // why: `read` turns the key into its command, so the key alone names what is read.
  }, [live, key, stamp, asked]);

  return {
    data: snapshot !== null && snapshot.key === key ? snapshot.data : null,
    error: failure !== null && failure.key === key ? failure.error : null,
    reload: () => setAsked((n) => n + 1),
  };
}

async function readOverview(): Promise<ArenaView> {
  const raw = (await requestCommand({ arena: {} })) as ArenaAnswer | null;
  if (!raw?.arena) throw new Error("The Arena returned nothing.");
  return raw.arena;
}

async function readMatch(id: string): Promise<MatchView> {
  const raw = (await requestCommand({ arena: { match: id } })) as MatchAnswer | null;
  if (!raw?.match) throw new Error(`The Arena returned no ${id}.`);
  return raw.match;
}

/** The Arena's suggestion, matches, scores, tasks and picker choices. */
export function useArena(live: boolean, stamp: number) {
  return usePoll(live, "arena", stamp, readOverview);
}

/** One match as the operator may see it now. */
export function useMatch(live: boolean, id: string, stamp: number) {
  return usePoll(live, id, stamp, readMatch);
}

/** A side's changes, read once its results are in; they no longer change after that. */
export function useDiff(live: boolean, id: string, side: "a" | "b", ready: boolean) {
  const key = `${id}/${side}`;
  const [read, setRead] = useState<{ key: string; files: FileDiff[] | null; error: string | null } | null>(null);
  const have = read !== null && read.key === key && read.files !== null;
  useEffect(() => {
    if (!live || !ready || have) return;
    let active = true;
    requestCommand({ "arena.diff": { match: id, side } })
      .then((raw) => {
        const files = (raw as DiffAnswer | null)?.diff;
        if (!Array.isArray(files)) throw new Error("The Arena returned no changes.");
        if (active) setRead({ key, files, error: null });
      })
      .catch((e: unknown) => {
        if (active) setRead({ key, files: null, error: e instanceof Error ? e.message : String(e) });
      });
    return () => {
      active = false;
    };
  }, [live, ready, have, id, side, key]);
  return read !== null && read.key === key ? read : { key, files: null, error: null };
}

/** The match id `arena.start` answers with. */
export async function startMatch(fields: { card?: string; deliverable?: number; pairs?: string[] }): Promise<string> {
  const raw = (await requestCommand({ "arena.start": fields })) as { "arena.start"?: { match?: string } } | null;
  const id = raw?.["arena.start"]?.match;
  if (typeof id !== "string") throw new Error("The Arena started no match.");
  return id;
}

export const TOPIC_WORDS: Partial<Record<Topic, string>> = { ui: "UI", backend: "Backend", data: "Data", text: "Text" };

export function topicWords(topic: Topic): string {
  return TOPIC_WORDS[topic] ?? topic;
}

export function samePair(x: Pair, y: Pair): boolean {
  return x.cli === y.cli && x.model === y.model && x.effort === y.effort;
}

export function pairKey(pair: Pair): string {
  return `${pair.cli}/${pair.model}/${pair.effort}`;
}

/** A pair as `arena.start --pairs` names it: its CLI, model and effort. */
export function pairWords(pair: Pair): string {
  return `${pair.cli} ${pair.model} ${pair.effort}`;
}

/** A topic's scored pairs, highest Elo first; none for a topic without scores. */
export function scoresOf(view: ArenaView | null, topic: Topic): ScoreView[] {
  return view?.scores.find((t) => t.topic === topic)?.rows ?? [];
}
