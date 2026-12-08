import assert from "node:assert/strict";
import { test } from "node:test";
import { importWebModule } from "../test-import.mjs";

const { layersLayout } = await importWebModule(new URL("./layersLayout.ts", import.meta.url));

const node = (name, links = [], url) => ({ name, links, ...(url === undefined ? {} : { url }) });
// Three lanes: neighbours, a pair that is not, a next-in-lane link, and several arrows meeting in one gap.
const BOARD = [
  { name: "UI", nodes: [node("Button", ["Band"]), node("Band", ["Details", "Layout", "View", "Field"]), node("Details"), node("Mock", [], "http://x.localhost/")] },
  { name: "Service", nodes: [node("Write", ["Field"]), node("Delete", ["Field"]), node("View", ["Field"]), node("Layout")] },
  { name: "Storage", nodes: [node("Field", ["Button"])] },
];
const numbers = (d) => d.match(/-?\d+(\.\d+)?/g).map(Number);
const path = (layout, key) => layout.paths.find((p) => p.key === key).d;

test("every box and every arrow sits on whole pixels", () => {
  const layout = layersLayout(BOARD);
  const all = [layout.width, layout.height, ...layout.boxTops, ...layout.borders,
    ...layout.placed.flatMap((p) => [p.x, p.y, p.w, p.h]), ...layout.paths.flatMap((p) => numbers(p.d))];
  assert.deepEqual(all.filter((n) => !Number.isInteger(n)), []);
  assert.equal(layout.paths.length, 9);
});

test("a box is as wide as its name, a URL node wider by its mark, in node order", () => {
  const { placed } = layersLayout([{ name: "UI", nodes: [node("Band"), node("Mock", [], "http://x.localhost/"), node("Layers button")] }]);
  assert.deepEqual(placed.map((p) => p.w), [Math.ceil(4 * 7.2) + 26, Math.ceil(4 * 7.2) + 26 + 18, Math.ceil(13 * 7.2) + 26]);
  assert.deepEqual(placed.map((p) => p.x), [0, placed[0].w + 16, placed[0].w + placed[1].w + 32]);
  assert.ok(placed.every((p) => p.y === placed[0].y && p.lane === 0));
});

test("arrows to one node share a track in a gap, and each other target keeps its own", () => {
  const layout = layersLayout(BOARD);
  // The second vertical of a route between neighbours ends on its track; a far route's last one does.
  const track = (key) => numbers(path(layout, key)).at(-3);
  const toField = ["Write>Field", "Delete>Field", "View>Field", "Band>Field"].map(track);
  assert.equal(new Set(toField).size, 1);
  const upperGap = ["Band>Layout", "Band>View"].map(track);
  const farTrack = numbers(path(layout, "Band>Field"))[2];
  assert.equal(new Set([...upperGap, farTrack]).size, 3);
  const [, serviceTop, storageTop] = layout.boxTops;
  assert.ok([...upperGap, farTrack].every((y) => y > layout.boxTops[0] + 32 && y < serviceTop));
  assert.ok(toField.every((y) => y > serviceTop + 32 && y < storageTop));
});

test("a link to the next node of its lane is one straight segment", () => {
  const layout = layersLayout(BOARD);
  const [button, band] = layout.placed;
  assert.equal(path(layout, "Button>Band"), `M${button.x + button.w} ${button.y + 16}H${band.x - 1}`);
});

test("a link to a missing node, to the node itself or named twice draws nothing more", () => {
  const board = [{ name: "UI", nodes: [node("Band", ["Later", "Band", "Details", "Details"]), node("Details")] }];
  assert.deepEqual(layersLayout(board).paths.map((p) => p.key), ["Band>Details"]);
  assert.deepEqual(layersLayout([]), { placed: [], paths: [], boxTops: [], borders: [], width: 0, height: 0 });
});
