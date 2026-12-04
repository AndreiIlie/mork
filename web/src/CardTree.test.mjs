import assert from "node:assert/strict";
import { test } from "node:test";
import { importWebModule } from "../test-import.mjs";

const { stageNodes, sessionPick } = await importWebModule(new URL("./CardTree.tsx", import.meta.url));

test("stageNodes lists a closed Spec once", () => {
  const view = {
    overview: {
      stages: [{ kind: "spec", label: "Spec", at: "closed", start_ms: 1 }],
    },
  };
  const card = {
    stage: "closed",
    pipeline: [{ kind: "spec", label: "Spec", at: "to-come" }],
  };

  const specs = stageNodes(view, card).filter(({ kind }) => kind === "spec");
  assert.deepEqual(specs.map(({ label, at }) => ({ label, at })), [{ label: "Spec", at: "closed" }]);
});

test("sessionPick keeps the recorded pick after a Fix starts", () => {
  const pick = { label: "Build model", effort: "medium", difficulty: "2.0" };
  const builder = { label: "Fix model", effort: "high", difficulty: "3.0" };
  const view = {
    overview: {
      stages: [
        { kind: "deliverable", label: "Build", at: "passed", start_ms: 1, deliverable: { n: 1, pick } },
        { kind: "fix", label: "Fix", at: "current", start_ms: 2 },
      ],
    },
  };
  const nodes = stageNodes(view, { stage: "build", pipeline: [] });
  const deliverable = nodes.find(({ kind }) => kind === "deliverable");
  assert.deepEqual(sessionPick(deliverable, nodes, builder), pick);
});
