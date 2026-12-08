import { useState } from "react";
import { Markdown } from "./Markdown";
import { layersLayout, type Placed } from "./layersLayout";
import type { Layer } from "./types";
import { Button } from "./ui/Button";
import { PaneList, Row } from "./ui/List";
import { PaneHeading } from "./ui/PaneSection";
import { RoomDialog } from "./ui/RoomDialog";

function NodeDetail({ at, placed, onClose }: { at: Placed; placed: Placed[]; onClose: () => void }) {
  const to = (at.node.links ?? []).flatMap((name) => placed.filter((p) => p.node.name === name));
  const from = placed.filter((p) => p.node.links?.includes(at.node.name));
  const rows = (title: string, list: Placed[]) => list.length > 0 && (
    <>
      <PaneHeading>{title}</PaneHeading>
      <div className="border-t border-gray-400">
        <PaneList>
          {list.map((p) => (
            <Row key={`${p.layer}/${p.node.name}`} pane>
              <span className="w-40 shrink-0 truncate text-label-13 text-gray-900">{p.layer}</span>
              <span className="min-w-0 flex-1 truncate font-mono text-label-13 text-gray-1000">{p.node.name}</span>
            </Row>
          ))}
        </PaneList>
      </div>
    </>
  );
  return (
    <RoomDialog label={`Node ${at.node.name}`} onClose={onClose}>
      {(close) => (
        <div className="flex h-full flex-col">
          <header className="flex shrink-0 items-center gap-3 border-b border-gray-400 bg-background-200 px-gutter py-3">
            <span className="text-label-13 text-gray-900">{at.layer}</span>
            <h2 className="mr-auto min-w-0 truncate font-mono text-label-14 font-medium text-gray-1000">{at.node.name}</h2>
            <Button tier="ghost" size="sm" square aria-label="Close node" title="Close node (Esc)" onClick={close}>
              <span className="text-heading-16">×</span>
            </Button>
          </header>
          <div className="min-h-0 flex-1 overflow-y-auto">
            {at.node.text !== undefined && (
              <div className="px-gutter py-4">
                <Markdown text={at.node.text} className="max-w-[86ch] text-copy-14 text-gray-1000" />
              </div>
            )}
            {rows("Arrows to", to)}
            {rows("Arrows from", from)}
          </div>
        </div>
      )}
    </RoomDialog>
  );
}

const BOX = "absolute flex items-center gap-2 whitespace-nowrap border border-gray-400 bg-background-100 px-3 text-left font-mono text-label-12 text-gray-1000 hover:border-gray-500 hover:bg-gray-100";

/** A card's or a deliverable's Layers board, read-only: a band of lanes above the chat or a stage's detail. */
export function LayersBoard({ board }: { board: Layer[] }) {
  const { placed, paths, boxTops, borders, width, height } = layersLayout(board);
  const [picked, setPicked] = useState<string | null>(null);
  const at = placed.find((p) => p.node.name === picked);
  return (
    <section aria-label="Layers" className="max-h-[50%] shrink-0 overflow-auto border-b border-gray-400 bg-background-100">
      <div className="relative flex w-max min-w-full" style={{ height }}>
        {borders.map((top) => <div key={top} className="absolute left-0 right-0 border-t border-gray-400" style={{ top }} />)}
        <div className="shrink-0">
          {board.map((layer, i) => {
            const top = i === 0 ? 0 : borders[i - 1];
            return (
              <div key={layer.name} style={{ height: (borders[i] ?? height) - top, paddingTop: boxTops[i] - top }}>
                <div className="flex h-8 items-center whitespace-nowrap pl-gutter pr-4 text-label-13 text-gray-900">{layer.name}</div>
              </div>
            );
          })}
        </div>
        <div className="relative shrink-0" style={{ width, height }}>
          <svg className="pointer-events-none absolute left-0 top-0 text-gray-900" width={width} height={height} fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true">
            <defs>
              <marker id="layers-arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" orient="auto-start-reverse">
                <path d="M0.5 0.5L7.5 4L0.5 7.5Z" fill="currentColor" stroke="none" shapeRendering="crispEdges" />
              </marker>
            </defs>
            {/* Half a pixel off the grid, so a 1px stroke on whole coordinates fills one row of pixels. */}
            <g transform="translate(0.5 0.5)">
              {paths.map(({ key, d }) => <path key={key} d={d} markerEnd="url(#layers-arrow)" />)}
            </g>
          </svg>
          {placed.map((p) => {
            const style = { left: p.x, top: p.y, width: p.w, height: p.h };
            const key = `${p.layer}/${p.node.name}`;
            return p.node.url !== undefined ? (
              <a key={key} href={p.node.url} target="_blank" rel="noreferrer" title={p.node.url} className={BOX} style={style}>
                <span>{p.node.name}</span>
                <span className="text-gray-700">↗</span>
              </a>
            ) : (
              <button key={key} type="button" aria-haspopup="dialog" className={BOX} style={style} onClick={() => setPicked(p.node.name)}>
                {p.node.name}
              </button>
            );
          })}
        </div>
      </div>
      {at && <NodeDetail at={at} placed={placed} onClose={() => setPicked(null)} />}
    </section>
  );
}
