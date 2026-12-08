import type { Layer, Node as BoardNode } from "./types";

// Every position comes from the order of the layers and of each layer's nodes: nothing is stored or measured.
const NODE_H = 32;
const GAP = 16;
// A node's name is Geist Mono at 12px, 7.2px a character, inside 12px padding and a 1px border on each side.
const CHAR_W = 7.2;
// The board's top and bottom padding, and half the space between two lanes' boxes when few arrows run there.
const EDGE = 16;
// A track keeps this far from a box, so an arrowhead and a visible shaft fit between them.
const HEAD = 13;
const STEP = 6;

/** A node's box on the board, in whole pixels from the top left of the boxes' area. */
export interface Placed {
  layer: string;
  lane: number;
  index: number;
  node: BoardNode;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Layout {
  placed: Placed[];
  /** One right-angle path per arrow, keyed by its two nodes. */
  paths: Array<{ key: string; d: string }>;
  /** Each lane's boxes' top, and the hairline under each lane but the last. */
  boxTops: number[];
  borders: number[];
  width: number;
  height: number;
}

type Group = "upper" | "far" | "lower";
interface Route {
  from: Placed;
  to: Placed;
  bottom: boolean;
  exitGap: number;
  entryGap: number;
}

function widthOf(node: BoardNode): number {
  return Math.ceil(node.name.length * CHAR_W) + 26 + (node.url === undefined ? 0 : 18);
}

// The gap under a lane holds one horizontal track per target: arrows to one node share its track and merge.
class Gap {
  keys: Record<Group, string[]> = { upper: [], far: [], lower: [] };
  ask(group: Group, name: string) {
    if (!this.keys[group].includes(name)) this.keys[group].push(name);
  }
  get order(): string[] {
    return (["upper", "far", "lower"] as const).flatMap((g) => this.keys[g].map((name) => `${g}:${name}`));
  }
  height(last: boolean): number {
    const n = this.order.length;
    if (n === 0) return last ? EDGE : 2 * EDGE;
    return Math.max(2 * EDGE, 2 * HEAD + STEP * (n - 1));
  }
  at(group: Group, name: string, last: boolean): number {
    const n = this.order.length;
    const height = this.height(last);
    if (n === 1) return group === "lower" ? height - HEAD : HEAD;
    return HEAD + ((height - 2 * HEAD) / (n - 1)) * this.order.indexOf(`${group}:${name}`);
  }
  // The lane's border runs between two tracks, never along one.
  border(): number {
    const n = this.order.length;
    if (n < 2) return EDGE;
    const step = (this.height(false) - 2 * HEAD) / (n - 1);
    return HEAD + step * Math.floor((n - 1) / 2) + Math.round(step / 2);
  }
}

/** Lays a board out: lanes in board order, boxes left to right in node order, every coordinate a whole pixel. */
export function layersLayout(board: Layer[]): Layout {
  if (board.length === 0) return { placed: [], paths: [], boxTops: [], borders: [], width: 0, height: 0 };
  const placed: Placed[] = board.flatMap((layer, lane) =>
    layer.nodes.map((node, index) => ({ layer: layer.name, lane, index, node, x: 0, y: 0, w: widthOf(node), h: NODE_H })));
  const last = board.length - 1;
  const gaps = board.map(() => new Gap());
  const gutter: string[] = [];
  const straight: Array<[Placed, Placed]> = [];
  const routes: Route[] = [];
  for (const from of placed) {
    // A link named twice is one arrow; one to a missing node or to the node itself draws nothing.
    for (const name of new Set(from.node.links ?? [])) {
      const to = placed.find((p) => p.node.name === name);
      if (to === undefined || to === from) continue;
      if (to.lane === from.lane && to.index === from.index + 1) {
        straight.push([from, to]);
        continue;
      }
      const bottom = to.lane >= from.lane;
      const exitGap = bottom ? from.lane : from.lane - 1;
      const entryGap = to.lane > from.lane ? to.lane - 1 : to.lane;
      routes.push({ from, to, bottom, exitGap, entryGap });
      if (exitGap === entryGap) {
        gaps[exitGap].ask(to.lane === exitGap ? "upper" : "lower", name);
      } else {
        gaps[exitGap].ask("far", name);
        gaps[entryGap].ask(to.lane === entryGap ? "upper" : "lower", name);
        if (!gutter.includes(name)) gutter.push(name);
      }
    }
  }
  const boxTops: number[] = [];
  board.forEach((_, i) => boxTops.push(i === 0 ? EDGE : boxTops[i - 1] + NODE_H + gaps[i - 1].height(false)));
  const gapTop = (g: number) => boxTops[g] + NODE_H;
  const borders = board.slice(0, -1).map((_, g) => gapTop(g) + gaps[g].border());
  // Arrows between lanes that are not neighbours run down a gutter left of the boxes, one track per target.
  const left = gutter.length === 0 ? 0 : 4 + STEP * gutter.length + 6;
  const next = board.map(() => left);
  for (const p of placed) {
    p.x = next[p.lane];
    p.y = boxTops[p.lane];
    next[p.lane] += p.w + GAP;
  }
  const paths = straight.map(([from, to]) => ({ key: `${from.node.name}>${to.node.name}`, d: `M${from.x + from.w} ${from.y + NODE_H / 2}H${to.x - 1}` }));
  // One side's arrows leave in an order that keeps them from crossing each other: those turning left first, nearest track first.
  const centre = (p: Placed) => p.x + Math.round(p.w / 2);
  const depth = (r: Route) => {
    const at = gaps[r.exitGap].at(r.exitGap === r.entryGap ? (r.to.lane === r.exitGap ? "upper" : "lower") : "far", r.to.node.name, r.exitGap === last);
    return r.bottom ? at : -at;
  };
  const leftward = (r: Route) => r.exitGap !== r.entryGap || centre(r.to) - 6 < centre(r.from);
  const slots = new Map<Route, number>();
  for (const from of placed) {
    for (const bottom of [true, false]) {
      const side = routes.filter((r) => r.from === from && r.bottom === bottom);
      const lefts = side.filter(leftward).sort((a, b) => depth(a) - depth(b));
      const rights = side.filter((r) => !leftward(r)).sort((a, b) => depth(b) - depth(a));
      [...lefts, ...rights].forEach((r, slot) => slots.set(r, slot));
    }
  }
  for (const r of routes) {
    const { from, to, bottom, exitGap, entryGap } = r;
    const name = to.node.name;
    const exitX = centre(from) + 6 + 8 * (slots.get(r) ?? 0);
    const entryX = centre(to) - 6;
    const startY = bottom ? from.y + NODE_H : from.y;
    const endY = to.lane > from.lane ? to.y - 1 : to.y + NODE_H + 1;
    const entryGroup: Group = to.lane === entryGap ? "upper" : "lower";
    const entryY = gapTop(entryGap) + gaps[entryGap].at(entryGroup, name, entryGap === last);
    let d = `M${exitX} ${startY}`;
    if (exitGap !== entryGap) {
      d += `V${gapTop(exitGap) + gaps[exitGap].at("far", name, exitGap === last)}H${4 + STEP * gutter.indexOf(name)}`;
    }
    paths.push({ key: `${from.node.name}>${name}`, d: `${d}V${entryY}H${entryX}V${endY}` });
  }
  return {
    placed, paths, boxTops, borders,
    width: Math.max(...next) - GAP + 16,
    height: gapTop(last) + gaps[last].height(true),
  };
}
