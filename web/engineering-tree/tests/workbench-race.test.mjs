import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { chromium } from "playwright";

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, "..");
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function node(projectId) {
  return {
    node_id: `application/${projectId}-app`,
    parent_id: `project/${projectId}`,
    kind: "application",
    display_name: projectId === "alpha" ? "Alpha Application" : "Beta Application",
    has_children: false,
    object_revision: 1,
    project_revision: 1,
    config_state: "valid",
    capabilities: [],
  };
}

test("switching Project prevents a delayed old tree response from replacing the current view", async () => {
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1");
    if (url.pathname === "/engineering-tree/" || url.pathname === "/engineering-tree/index.html") {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "index.html")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree.css") {
      response.writeHead(200, { "content-type": "text/css; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree.css")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree.js")));
      return;
    }
    const match = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tree\/children$/);
    if (match && url.searchParams.get("parent_id") === `project/${match[1]}`) {
      const projectId = match[1];
      await delay(projectId === "alpha" ? 500 : 20);
      if (response.destroyed) return;
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ nodes: [node(projectId)], total: 1, offset: 0, limit: 100 }));
      return;
    }
    response.writeHead(404, { "content-type": "application/json" });
    response.end(JSON.stringify({ error: "not_found" }));
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage();
    const pageErrors = [];
    page.on("pageerror", (error) => pageErrors.push(error.message));
    await page.goto(`http://127.0.0.1:${address.port}/engineering-tree/?project=alpha`);
    await page.locator("#project-id").fill("beta");
    await page.locator("#project-form button[type=submit]").click();
    await page.waitForFunction(() => document.querySelector("#status-message")?.textContent.includes("Project beta"));
    await delay(650);

    const visibleTree = await page.locator("#tree-root").innerText();
    assert.match(visibleTree, /Beta Application/);
    assert.doesNotMatch(visibleTree, /Alpha Application/);
    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
});
