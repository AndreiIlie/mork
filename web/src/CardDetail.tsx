import { useEffect, useState } from "react";
import { requestCommand } from "./bridge";
import { Markdown } from "./Markdown";
import type { CardHeader } from "./types";
import { Button } from "./ui/Button";
import { PaneList, Row } from "./ui/List";
import { RoomDialog } from "./ui/RoomDialog";

/** The fields the Card modal reads from `card.show`'s answer, which Rust leaves untyped; a missing one reads as empty. */
interface CardShow {
  description?: string;
  acceptance?: Array<{ text: string; done: boolean }>;
  notes?: Array<{ number: number; text: string }>;
  carries?: Array<{ card: string; title: string }>;
}

type Read = { show: CardShow } | { error: string } | null;

const HEAD = "px-gutter pb-2 pt-5 text-heading-14 text-gray-1000";

// Reads the card once when the modal opens: closing and opening it reads again.
function useCardShow(card: string): Read {
  const [read, setRead] = useState<Read>(null);
  useEffect(() => {
    let current = true;
    requestCommand({ "card.show": { card } })
      .then((answer) => current && setRead({ show: (answer as { "card.show"?: CardShow } | null)?.["card.show"] ?? {} }))
      .catch((e: unknown) => current && setRead({ error: e instanceof Error ? e.message : String(e) }));
    return () => {
      current = false;
    };
  }, [card]);
  return read;
}

function Body({ show }: { show: CardShow }) {
  const description = show.description?.trim() ?? "";
  const acceptance = show.acceptance ?? [];
  const notes = show.notes ?? [];
  const carries = show.carries ?? [];
  return (
    <>
      <h3 className={HEAD}>Description</h3>
      <div className="border-t border-gray-400 px-gutter py-4">
        {description === "" ? (
          <p className="text-copy-14 text-gray-700">This card has no description.</p>
        ) : (
          <Markdown text={description} className="max-w-[86ch] text-copy-14 text-gray-1000" />
        )}
      </div>
      {acceptance.length > 0 && (
        <>
          <h3 className={HEAD}>Acceptance criteria</h3>
          <div className="border-t border-gray-400">
            <PaneList>
              {acceptance.map((a, i) => (
                <Row key={i} pane>
                  <span className={`w-3 shrink-0 font-mono text-label-12 ${a.done ? "text-green-700" : "text-gray-700"}`}>{a.done ? "✓" : "·"}</span>
                  <span className="min-w-0 max-w-[86ch] flex-1 text-copy-14 text-gray-1000">{a.text}</span>
                </Row>
              ))}
            </PaneList>
          </div>
        </>
      )}
      {notes.length > 0 && (
        <>
          <h3 className={HEAD}>Notes</h3>
          <ol className="border-y border-gray-400 divide-y divide-gray-400">
            {notes.map((n) => (
              <li key={n.number} className="flex gap-3 px-gutter py-3 text-copy-14 text-gray-1000">
                <span className="w-5 shrink-0 font-mono text-label-12 tabular-nums leading-5 text-gray-700">{n.number}</span>
                <span className="min-w-0 max-w-[86ch]">{n.text}</span>
              </li>
            ))}
          </ol>
        </>
      )}
      {carries.length > 0 && (
        <>
          <h3 className={HEAD}>Carried cards</h3>
          <div className="border-t border-gray-400">
            <PaneList>
              {carries.map((c) => (
                <Row key={c.card} pane>
                  <span className="w-16 shrink-0 font-mono text-label-13 text-gray-900">{c.card}</span>
                  <span className="min-w-0 flex-1 truncate text-copy-14 text-gray-1000">{c.title}</span>
                </Row>
              ))}
            </PaneList>
          </div>
        </>
      )}
    </>
  );
}

/** The card itself, read-only, as a modal over the Card Room: its description, acceptance criteria, notes and carried cards. */
export function CardDetail({ card, onClose }: { card: CardHeader; onClose: () => void }) {
  const read = useCardShow(card.id);
  return (
    <RoomDialog label={`Card ${card.id}`} onClose={onClose}>
      {(close) => (
        <div className="flex h-full flex-col">
          <header className="flex shrink-0 items-center gap-3 border-b border-gray-400 bg-background-200 px-gutter py-3">
            <span className="font-mono text-label-13 text-gray-900">{card.id}</span>
            <h2 className="mr-auto min-w-0 truncate text-label-14 font-medium text-gray-1000" title={card.title}>{card.title}</h2>
            <Button tier="ghost" size="sm" square aria-label="Close card" title="Close card (Esc)" onClick={close}>
              <span className="text-heading-16">×</span>
            </Button>
          </header>
          <div className="min-h-0 flex-1 overflow-y-auto">
            {read === null && <p className="px-gutter py-5 text-copy-14 text-gray-700">Loading card…</p>}
            {read !== null && "error" in read && <p className="px-gutter py-5 text-copy-14 text-red-900">{read.error}</p>}
            {read !== null && "show" in read && <Body show={read.show} />}
          </div>
        </div>
      )}
    </RoomDialog>
  );
}
