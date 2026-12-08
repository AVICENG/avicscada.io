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

function node(projectId, hasChildren = false) {
  return {
    node_id: `application/${projectId}-app`,
    parent_id: `project/${projectId}`,
    kind: "application",
    display_name: projectId === "alpha" ? "Alpha Application" : "Beta Application",
    has_children: hasChildren,
    object_revision: 1,
    project_revision: 1,
    config_state: "valid",
    capabilities: [],
  };
}

test("Workbench rejects stale Project/search responses and serializes lazy expansion", async () => {
  const requests = { betaChildren: 0 };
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
    if (match) {
      const projectId = match[1];
      const parentId = url.searchParams.get("parent_id");
      let nodes;
      if (parentId === `project/${projectId}`) {
        await delay(projectId === "alpha" ? 500 : 20);
        nodes = [node(projectId, projectId === "beta")];
      } else if (projectId === "beta" && parentId === "application/beta-app") {
        requests.betaChildren += 1;
        await delay(60);
        nodes = [{
          node_id: "application/beta-app/station/station-1",
          parent_id: "application/beta-app",
          kind: "station",
          display_name: "Beta Station",
          has_children: false,
          object_revision: 1,
          project_revision: 1,
          config_state: "valid",
          capabilities: [],
        }];
      } else {
        nodes = [];
      }
      if (response.destroyed) return;
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ nodes, total: nodes.length, offset: 0, limit: 100 }));
      return;
    }

    const searchMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tree\/search$/);
    if (searchMatch) {
      const query = url.searchParams.get("q");
      await delay(query === "slow" ? 500 : 20);
      if (response.destroyed) return;
      const label = query === "slow" ? "Slow Search Result" : "Fast Search Result";
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify([{
        node_id: `search/${query}`,
        parent_id: `project/${searchMatch[1]}`,
        kind: "point",
        display_name: label,
        has_children: false,
        object_revision: 1,
        project_revision: 1,
        config_state: "valid",
        capabilities: [],
      }]));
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

    let visibleTree = await page.locator("#tree-root").innerText();
    assert.match(visibleTree, /Beta Application/);
    assert.doesNotMatch(visibleTree, /Alpha Application/);

    const appRow = page.locator(".tree-row").filter({ hasText: "Beta Application" });
    await appRow.click();
    await appRow.click();
    await page.waitForFunction(() => document.querySelector("#tree-root")?.textContent.includes("Beta Station"));
    assert.equal(requests.betaChildren, 1, "double activation must not issue duplicate child-page requests");

    const search = page.locator("#quick-search");
    await search.fill("slow");
    await search.press("Enter");
    await search.fill("fast");
    await search.press("Enter");
    await page.waitForFunction(() => document.querySelector("#status-message")?.textContent.includes("Найдено объектов: 1"));
    await delay(650);

    visibleTree = await page.locator("#tree-root").innerText();
    assert.match(visibleTree, /Fast Search Result/);
    assert.doesNotMatch(visibleTree, /Slow Search Result/);

    await page.locator("#language-toggle").click();
    assert.equal(await page.locator("html").getAttribute("lang"), "en");
    assert.equal(await page.locator('label[for="project-id"]').innerText(), "Project ID");
    await page.locator("#language-toggle").click();
    assert.equal(await page.locator("html").getAttribute("lang"), "ru");

    const navWidthBefore = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--nav-width").trim());
    const splitter = await page.locator("#nav-resize-handle").boundingBox();
    await page.mouse.move(splitter.x + splitter.width / 2, splitter.y + splitter.height / 2);
    await page.mouse.down();
    await page.mouse.move(splitter.x + splitter.width / 2 + 48, splitter.y + splitter.height / 2, { steps: 4 });
    await page.mouse.up();
    const navWidthAfter = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--nav-width").trim());
    assert.notEqual(navWidthAfter, navWidthBefore, "navigation splitter must resize the tree dock");

    const inspectorBefore = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--inspector-width").trim());
    const inspectorSplitter = await page.locator("#inspector-resize-handle").boundingBox();
    await page.mouse.move(inspectorSplitter.x + inspectorSplitter.width / 2, inspectorSplitter.y + inspectorSplitter.height / 2);
    await page.mouse.down();
    await page.mouse.move(inspectorSplitter.x + inspectorSplitter.width / 2 - 36, inspectorSplitter.y + inspectorSplitter.height / 2, { steps: 4 });
    await page.mouse.up();
    const inspectorAfter = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--inspector-width").trim());
    assert.notEqual(inspectorAfter, inspectorBefore, "inspector splitter must resize the inspector dock");

    const bottomBefore = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--bottom-height").trim());
    const bottomSplitter = await page.locator("#bottom-resize-handle").boundingBox();
    await page.mouse.move(bottomSplitter.x + bottomSplitter.width / 2, bottomSplitter.y + bottomSplitter.height / 2);
    await page.mouse.down();
    await page.mouse.move(bottomSplitter.x + bottomSplitter.width / 2, bottomSplitter.y + bottomSplitter.height / 2 - 28, { steps: 4 });
    await page.mouse.up();
    const bottomAfter = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--bottom-height").trim());
    assert.notEqual(bottomAfter, bottomBefore, "bottom splitter must resize the lower dock");

    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
});
