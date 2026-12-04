import type { ReactNode } from "react";

/** A pane section's heading, above its rows, on the pane's gutter. */
export function PaneHeading({ children }: { children: ReactNode }) {
  return <h3 className="px-gutter pb-2 pt-5 text-heading-14 text-gray-1000">{children}</h3>;
}

/** Full-bleed numbered rows for a pane: each number's column, then its text, which keeps its own line breaks. */
export function NumberedRows({ items }: { items: Array<{ number: number; text: string }> }) {
  return (
    <ol className="border-y border-gray-400 divide-y divide-gray-400">
      {items.map(({ number, text }) => (
        <li key={number} className="flex gap-3 px-gutter py-3 text-copy-14 text-gray-1000">
          <span className="w-5 shrink-0 font-mono text-label-12 tabular-nums leading-5 text-gray-700">{number}</span>
          <span className="min-w-0 max-w-[86ch] whitespace-pre-line">{text}</span>
        </li>
      ))}
    </ol>
  );
}
