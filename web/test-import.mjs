import { fileURLToPath } from "node:url";
import { runnerImport } from "vite";

export async function importWebModule(url) {
  const { module } = await runnerImport(fileURLToPath(url), { root: import.meta.dirname });
  return module;
}
