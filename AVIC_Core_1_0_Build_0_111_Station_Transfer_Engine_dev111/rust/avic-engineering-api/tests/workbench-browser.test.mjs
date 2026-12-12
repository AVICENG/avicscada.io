import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdir, readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { chromium } from "playwright";

const here = dirname(fileURLToPath(import.meta.url));
const htmlPath = resolve(here, "../ui/workbench.html");
const screenshotPath = resolve(process.cwd(), "test-results/avic-rust-workbench.png");

test("Rust-hosted Workbench renders and its core shell interactions work in Chromium", async () => {
  const html = await readFile(htmlPath, "utf8");
  assert.match(html, /event\.key===\"ArrowDown\"\|\|event\.key===\"ArrowUp\"/);
  assert.match(html, /event\.key===\"ArrowRight\"/);
  assert.match(html, /event\.key===\"ArrowLeft\"/);
  assert.match(html, /const iconPaths=\{/);
  assert.match(html, /function nodeIcon\(kind\)/);
  assert.match(html, /data-kind="\x27\+esc\(node\.kind\)\+\x27"/);
  assert.match(html, /\.tree-row \.glyph svg\{/);
  assert.doesNotMatch(html, /const icons=\{project:/);
  assert.match(html, /<details class="wb-menu"><summary>Файл<\/summary>/);
  assert.match(html, /<summary>Поиск<\/summary>/);
  assert.match(html, /<summary>Окно<\/summary>/);
  assert.match(html, /<div class="shell">/);
  assert.match(html, /data-menu-action="open-project"/);
  assert.match(html, /id="navPaletteSplitter" role="separator"/);
  assert.match(html, /data-dock="inspector"/);
  assert.match(html, /function switchDock\(tab\)/);
  assert.match(html, /avic-nav-palette-splitter/);
  assert.match(html, /class="property-sheet-view"/);
  assert.match(html, /class AvicWidget/);
  assert.match(html, /initialize\(host\)/);
  assert.match(html, /doInitialize\(_host\)/);
  assert.match(html, /doLoad\(value\)/);
  assert.match(html, /doRead\(\)/);
  assert.match(html, /doSave\(_value\)/);
  assert.match(html, /doDestroy\(\)/);
  assert.match(html, /class AvicPropertySheetWidget extends AvicWidget/);
  assert.match(html, /data-widget-role","property-sheet"/);
  assert.match(html, /new AvicPropertySheetWidget\(\)\.initialize\(host\)\.load\(node\)/);
  assert.match(html, /No write command is registered for this read-only view/);
  assert.match(html, /property-sheet-table/);
  assert.match(html, /Показаны только поля, подтверждённые Rust Engineering API/);
  assert.match(html, /ArrowUp.*ArrowDown/);
  assert.match(html, /api\/v1\/fbd\/types/);
  assert.match(html, /api\/v1\/projects\/current/);
  assert.match(html, /id="themeToggle"/);
  assert.match(html, /body\[data-theme="dark"\]/);
  assert.match(html, /const applyTheme=theme=>/);
  assert.match(html, /\.workspace-tabs\{/);
  assert.match(html, /\.tree-row\.selected\{/);
  assert.match(html, /grid-template-rows:25px 30px 22px minmax\(0,1fr\) 22px/);
  assert.match(html, /body\[data-theme="dark"\] \.canvas/);
  assert.match(html, /class="home-workspace"/);
  assert.match(html, /class="home-project"/);
  assert.match(html, /class="home-tools"/);
  assert.match(html, /Откройте инженерный проект/);
  assert.doesNotMatch(html, /class="right-pane"|id="rightMenu"|class="right-menu"/);
  const server = createServer((request, response) => {
    if (request.url === "/workbench") {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(html);
      return;
    }
    response.writeHead(404);
    response.end("Not found");
  });

  await new Promise((resolveListen, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolveListen);
  });

  const address = server.address();
  assert.ok(address && typeof address === "object");
  const browser = await chromium.launch({ headless: true });
  const pageErrors = [];

  try {
    const page = await browser.newPage({
      viewport: { width: 1600, height: 1000 },
      deviceScaleFactor: 1,
    });
    page.on("pageerror", (error) => pageErrors.push(error.message));
    await page.route("**/api/v1/projects/current", async (route) => {
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ available: true, project_id: "site-a", project_name: "Site A" }) });
    });
    await page.route("**/api/v1/fbd/types", async (route) => {
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify([
        { type_id: "avic.logic.and", version: 1, stateful: false, ports: [
          { id: "A", direction: "Input", value_type: { scalar: "Bool", unit: "None" }, cardinality: "RequiredSingle" },
          { id: "B", direction: "Input", value_type: { scalar: "Bool", unit: "None" }, cardinality: "RequiredSingle" },
          { id: "OUT", direction: "Output", value_type: { scalar: "Bool", unit: "None" }, cardinality: null }
        ] }
      ]) });
    });
    await page.route("**/api/v1/projects/site-a/tree/children?*", async (route) => {
      const parent = new URL(route.request().url()).searchParams.get("parent_id");
      const nodes = parent === "project/site-a"
        ? [{ node_id: "application/scada-app", parent_id: "project/site-a", kind: "application", display_name: "SCADA", has_children: true, config_state: "structural", object_revision: 1, project_revision: 1, capabilities: [] }]
        : parent === "application/scada-app"
          ? [{ node_id: "station/main", parent_id: "application/scada-app", kind: "station", display_name: "Main Station", has_children: true, config_state: "structural", object_revision: 1, project_revision: 1, capabilities: [] }]
          : [];
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ total: nodes.length, nodes }) });
    });
    await page.goto(`http://127.0.0.1:${address.port}/workbench`, {
      waitUntil: "domcontentloaded",
    });
    await page.locator(".shell").waitFor();
    await page.locator(".home-workspace").waitFor();
    await page.locator("#projectId").waitFor();
    await page.locator("#tree .tree-row").filter({ hasText: "SCADA" }).waitFor();
    await page.locator(".palette-type").filter({ hasText: "avic.logic.and" }).waitFor();
    assert.equal(await page.locator("#projectId").inputValue(), "site-a");
    assert.match(await page.locator("#paletteStatus").innerText(), /1 из 1/);
    assert.equal(await page.locator(".home-tool").count(), 5);
    assert.equal(await page.locator(".right-pane, #rightMenu, .right-menu").count(), 0);
    const homeRadius = await page.locator(".home-tool").first().evaluate((element) => getComputedStyle(element).borderRadius);
    assert.equal(homeRadius, "0px");
    await page.locator(".wb-menu summary").first().click();
    await page.locator("[data-menu-action=\"open-project\"]").click();
    assert.equal(await page.locator("#projectId").evaluate((element) => element === document.activeElement), true);

    for (const selector of [
      ".menus",
      ".left-pane",
      "#tree",
      "#canvas",
      "#bottomDock",
      "#contextMenu",
      "#languageToggle",
      "#themeToggle",
    ]) {
      await page.locator(selector).waitFor({ state: "attached" });
    }

    await mkdir(dirname(screenshotPath), { recursive: true });
    await page.screenshot({ path: screenshotPath, fullPage: true });

    const menuRadius = await page.locator(".menus button").first().evaluate(
      (element) => getComputedStyle(element).borderRadius,
    );
    const projectInputRadius = await page.locator("#projectId").evaluate(
      (element) => getComputedStyle(element).borderRadius,
    );
    assert.equal(menuRadius, "0px");
    assert.equal(projectInputRadius, "0px");

    const lightCanvas = await page.locator("body").evaluate((element) => getComputedStyle(element).backgroundColor);
    await page.locator("#themeToggle").click();
    assert.equal(await page.locator("body").getAttribute("data-theme"), "dark");
    const darkCanvas = await page.locator("body").evaluate((element) => getComputedStyle(element).backgroundColor);
    assert.notEqual(darkCanvas, lightCanvas);
    const darkTree = await page.locator("#tree").evaluate((element) => getComputedStyle(element).backgroundColor);
    assert.notEqual(darkTree, "rgb(255, 255, 255)");
    const darkDock = await page.locator("#bottomDock").evaluate((element) => getComputedStyle(element).backgroundColor);
    assert.notEqual(darkDock, "rgb(255, 255, 255)");
    await page.locator("#themeToggle").click();
    assert.equal(await page.locator("body").getAttribute("data-theme"), "light");

    await page.locator("#languageToggle").click();
    assert.equal(await page.locator("#languageToggle").textContent(), "RU");
    assert.equal(await page.locator("html").getAttribute("lang"), "en");
    await page.locator("#languageToggle").click();
    assert.equal(await page.locator("html").getAttribute("lang"), "ru");

    const appRow = page.locator("#tree .tree-row").filter({ hasText: "SCADA" });
    await appRow.click();
    assert.equal(await appRow.locator("xpath=..").locator(":scope > .tree-children").count(), 0);
    await appRow.locator(".toggle").click();
    const stationRow = page.locator("#tree .tree-row").filter({ hasText: "Main Station" });
    await stationRow.waitFor();
    await appRow.focus();
    await page.keyboard.press("ArrowDown");
    assert.equal(await stationRow.getAttribute("tabindex"), "0");
    assert.equal(await stationRow.evaluate((element) => element.classList.contains("selected")), true);
    await page.locator("#refresh").click();
    await page.locator("#tree .tree-row").filter({ hasText: "Main Station" }).waitFor();
    await page.locator('[data-dock="inspector"]').click();
    assert.equal(await page.locator("#dockContent #inspector").count(), 1);
    assert.equal(await page.locator("#canvas #inspector").count(), 0);

    await page.locator('[data-dock="watch"]').click();
    assert.match(await page.locator("#dockContent").innerText(), /Выберите станцию/);

    await page.locator('[data-view="logic"]').first().click();
    assert.equal((await page.locator("#activeTab").innerText()).trim(), "FBD / Logic");
    assert.match(await page.locator("#canvas").innerText(), /До подключения соответствующего API/);

    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
    await new Promise((resolveClose, reject) => {
      server.close((error) => (error ? reject(error) : resolveClose()));
    });
  }
});
