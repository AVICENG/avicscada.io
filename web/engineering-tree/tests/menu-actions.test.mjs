import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = await readFile(path.join(here, "../menus.js"), "utf8");

test("every module catalog action has a runMenuAction switch handler", () => {
  const catalogBlock = source.match(/const catalog=\\{([\\s\\S]*?)\\n\\s*\\};\\s*const v=catalog\\[action\\]/);
  assert.ok(catalogBlock, "module catalog action map must be present and parseable");
  const catalogActions = [...catalogBlock[1].matchAll(/^\\s*"([^"]+)":\\[/gm)].map((match) => match[1]);
  const switchActions = new Set([...source.matchAll(/case "([^"]+)"/g)].map((match) => match[1]));
  assert.ok(catalogActions.length > 0, "module catalog must contain actions");
  const missing = catalogActions.filter((action) => !switchActions.has(action));
  assert.deepEqual(missing, [], "catalog actions without handlers would create dead menu paths");
});
