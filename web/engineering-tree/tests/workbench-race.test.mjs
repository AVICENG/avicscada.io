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
async function waitForCondition(predicate, message, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await delay(20);
  }
  throw new Error(message);
}
async function loginAndOpenProject(page, projectId) {
  await page.locator("#login-username").fill("test-engineer");
  await page.locator("#login-password").fill("test-password");
  await page.locator("#login-form button[type=submit]").click();
  await page.locator("#project-id").waitFor({ state: "visible" });
  await page.locator("#project-id").fill(projectId);
  await page.locator("#project-form button[type=submit]").click();
  await page.waitForFunction(
    id => document.querySelector("#status-message")?.textContent.includes(`Project ${id}`),
    projectId
  );
}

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
    if (url.pathname === "/api/v1/auth/login" && request.method === "POST") {
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ token_type: "Bearer", access_token: "test-access-token" }));
      return;
    }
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
    const moduleMatch = url.pathname.match(/^\/engineering-tree\/([a-z0-9-]+\.js)$/i);
    if (moduleMatch) {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8", "cache-control": "no-store" });
      response.end(await readFile(path.join(webRoot, moduleMatch[1])));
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
    await loginAndOpenProject(page, "alpha");

    const primaryValueProperties = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return [
        module.bacnetLearnPrimaryValuePropertyId(8),
        module.bacnetLearnPrimaryValuePropertyId(9),
        module.bacnetLearnPrimaryValuePropertyId(10),
        module.bacnetLearnPrimaryValuePropertyId(15),
        module.bacnetLearnPrimaryValuePropertyId(16),
        module.bacnetLearnPrimaryValuePropertyId(18),
        module.bacnetLearnPrimaryValuePropertyId(20),
        module.bacnetLearnPrimaryValuePropertyId(25),
        module.bacnetLearnPrimaryValuePropertyId(27),
        module.bacnetLearnPrimaryValuePropertyId(29),
        module.bacnetLearnPrimaryValuePropertyId(0),
      ];
    });
    assert.deepEqual(primaryValueProperties, [112,36,42,17,92,125,141,141,141,208,85],
      "Workbench Learn table must use Niagara's object-type-specific primary property IDs");
    const niagaraPointNames = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return {
        presentValue:module.bacnetLearnDefaultPointName(
          {object_type:0,object_instance:7},85,"presentValue",null,""
        ),
        description:module.bacnetLearnDefaultPointName(
          {object_type:0,object_instance:7},28,"description",null,""
        ),
        arrayElement:module.bacnetLearnDefaultPointName(
          {object_type:1,object_instance:12},87,"priorityArray",2,""
        ),
        namedObject:module.bacnetLearnDefaultPointName(
          {object_type:0,object_instance:7},85,"presentValue",null,"AHU/Zone 1"
        ),
        escapedLeadingDigit:module.bacnetLearnSlotPathEscape("1Pump")
      };
    });
    assert.deepEqual(niagaraPointNames,{
      presentValue:"analogInput$3a7",
      description:"analogInput$3a7$2ddescription",
      arrayElement:"analogOutput$3a12$2dpriorityArray_2",
      namedObject:"AHU$2eZone$201",
      escapedLeadingDigit:"$31Pump"
    },"PointLearn naming must use object identifier tags, property tags and SlotPath.escape");
    const niagaraTypeCandidates = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      const labels = (objectType,asnType,type="",index=null) =>
        module.bacnetLearnTypeCandidates(objectType,{asn_type:asnType,niagara_type:type},index)
          .map(item=>item.type);
      return {
        boolean:labels(0,1),
        unsigned:labels(0,2),
        binaryEnum:labels(4,9,"bacnet:BacnetBinaryPv"),
        arrayOutput:labels(1,-2,"",3),
        arrayAnalogValue:labels(2,-2,"",3),
        arrayBinaryOutput:labels(4,-2,"",3),
        arrayLoop:labels(14,-2,"",3),
        arrayReadOnly:labels(0,-2,"",3),
        arrayWithoutElement:labels(0,-2,"",null),
        constructed:labels(0,-1),
        list:labels(0,-3),
      };
    });
    assert.deepEqual(niagaraTypeCandidates, {
      boolean:["BBooleanPoint","BBooleanWritable","BStringPoint","BStringWritable"],
      unsigned:["BEnumPoint","BEnumWritable","BBooleanPoint","BBooleanWritable","BStringPoint","BStringWritable"],
      binaryEnum:["BBooleanWritable","BBooleanPoint","BEnumWritable","BEnumPoint","BStringPoint","BStringWritable"],
      arrayOutput:["BNumericWritable","BNumericPoint","BBooleanWritable","BBooleanPoint","BEnumWritable","BEnumPoint","BStringPoint","BStringWritable"],
      arrayAnalogValue:["BNumericWritable","BNumericPoint","BBooleanWritable","BBooleanPoint","BEnumWritable","BEnumPoint","BStringPoint","BStringWritable"],
      arrayBinaryOutput:["BBooleanWritable","BBooleanPoint","BEnumWritable","BEnumPoint","BNumericWritable","BNumericPoint","BStringPoint","BStringWritable"],
      arrayLoop:["BEnumWritable","BEnumPoint","BNumericWritable","BNumericPoint","BBooleanWritable","BBooleanPoint","BStringPoint","BStringWritable"],
      arrayReadOnly:["BNumericPoint","BNumericWritable","BBooleanPoint","BBooleanWritable","BEnumPoint","BEnumWritable","BStringPoint","BStringWritable"],
      arrayWithoutElement:[],
      constructed:[],
      list:[],
    },"Workbench must reproduce Niagara PointLearn.toTypes candidate order and early exits");
    const niagaraPointManagerColumns = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return module.bacnetPointManagerColumnIds();
    });
    assert.deepEqual(niagaraPointManagerColumns,[
      "path","name","type","out","enabled","object_id","property_id","array_index",
      "tuning_policy","data_type","read_status","write_status","device_facets","facets",
      "conversion","read_value","write_value","fault_cause"
    ],"Point Manager must expose all 18 Niagara data columns; row icon is separate");

    const niagaraTrendLogCandidates = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return module.bacnetTrendLogCandidates([
        {object_type:20,object_instance:7,name:{value:"AHU Supply Air"}},
        {object_type:27,object_instance:8,name:{value:"Energy Trend Multiple"}},
        {object_type:17,object_instance:9,name:{value:"Schedule"}},
        {object_type:20,object_instance:7,name:{value:"Duplicate Trend"}},
        {object_type:20,object_instance:4194303,name:{value:"Invalid Instance"}},
        {object_type:20,object_instance:-1,name:{value:"Negative Instance"}}
      ]);
    });
    assert.deepEqual(niagaraTrendLogCandidates,[
      {object_type:20,object_instance:7,name:"AHU Supply Air"},
      {object_type:27,object_instance:8,name:"Energy Trend Multiple"}
    ],"History Manager discovery must list unique, valid TrendLog and TrendLogMultiple objects only");

    const niagaraHistoryRecordTypes = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return [0,1,2,3,4,5,6,7,8,9,10].map(tag=>module.bacnetHistoryDatumLabel(tag));
    });
    assert.deepEqual(niagaraHistoryRecordTypes,[
      "Log Status","Boolean Trend Record","Numeric Trend Record","Enum Trend Record",
      "Unsigned Trend Record","Signed Trend Record","BitString Trend Record","Null Trend Record",
      "Failure Trend Record","Time Change Record","Any Trend Record"
    ],"History Manager must preserve the BACnet LogRecord CHOICE type for Niagara typed TrendRecords");

    const niagaraFacetRules = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      const facets = [
        {property_id:106,name:"resolution",status:"success",typed_value:{value:0.1}},
        {property_id:69,name:"min",status:"success",typed_value:{value:0}},
        {property_id:65,name:"max",status:"success",typed_value:{value:100}},
        {property_id:117,name:"units",status:"success",typed_value:{value:62}},
        {property_id:87,name:"priPV",status:"success",typed_value:{value:true}},
      ];
      const ids = control => module.bacnetLearnPropertyFacetRows(
        {facet_control:control},facets
      ).map(item=>item.property_id);
      return {no:ids("no"),units:ids("units"),all:ids("all"),enumeration:ids("enum")};
    });
    assert.deepEqual(niagaraFacetRules,{
      no:[],units:[117],all:[106,69,65,117],enumeration:[106,69,65,117]
    },"PointLearn must apply Niagara PropertyInfo.facetControl and keep priPV outside point facets");

    const importability = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      return {
        properties:module.bacnetLearnImportableProperties([
          {property_id:85,status:"read_error",property_metadata:{asn_type:4,is_array:false}},
          {property_id:87,status:"success"},
          {status:"success",property_metadata:{asn_type:4,is_array:false}},
        ]).map(row=>row.property_id),
        arrayIndices:module.bacnetLearnArrayIndices([
          {array_index:2,status:"read_error"},
          {array_index:0,status:"success"},
          {array_index:1,status:"success"},
          {array_index:2,status:"success"},
          {array_index:3,status:"read_error"},
          {array_index:0x100000000,status:"success"},
          {array_index:"4",status:"success"},
          {array_index:-1,status:"success"},
          {array_index:null,status:"success"},
        ]),
      };
    });
    assert.deepEqual(importability,{properties:[85],arrayIndices:[1,2,3]},
      "Niagara Learn keeps failed-read ARRAY elements importable, but excludes index 0, invalid uint32 values and duplicate slots");

    const existingPointMatches = await page.evaluate(async () => {
      const module = await import("/engineering-tree/tree.js");
      const existing = [
        {point_id:"scalar-point",object_type:0,object_instance:7,property_id:85,array_index:null},
        {point_id:"array-point-2",object_type:0,object_instance:7,property_id:87,array_index:2},
      ];
      const object = {object_type:0,object_instance:7};
      return [
        module.bacnetLearnExistingPoint(existing,object,85)?.point_id ?? null,
        module.bacnetLearnExistingPoint(existing,object,87,2)?.point_id ?? null,
        module.bacnetLearnExistingPoint(existing,object,87,3)?.point_id ?? null,
      ];
    });
    assert.deepEqual(existingPointMatches, ["scalar-point","array-point-2",null],
      "Workbench Learn existing-point matching must use Object ID + Property ID + Array Index");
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


async function expectText(locator, pattern) {
  await locator.evaluate(async (element, source) => {
    const expression = new RegExp(source);
    for (let attempt = 0; attempt < 30; attempt += 1) {
      if (expression.test(element.innerText)) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(`Expected text matching ${source}, received: ${element.innerText}`);
  }, pattern.source);
}


test("BACnet Device Manager reuses the authenticated Rust discovery inbox route", async () => {
  const applicationId = "application/app-1";
  const stationId = `${applicationId}/station/station-1`;
  const networksFolderId = `${stationId}/networks`;
  const networkId = `${networksFolderId}/network/network-1`;
  const driverId = `${networkId}/driver/bacnet-1`;
  const applicationsFolderId = "project/site-a/applications";
  const manager = {
    node_id: driverId + "/manager/bacnet-device-manager",
    parent_id: driverId,
    kind: "bacnet_manager",
    display_name: "Device Manager",
    has_children: false,
    object_revision: 3,
    project_revision: 7,
    config_state: "structural",
    capabilities: ["select", "inspect"],
  };
  let discoveryRequests = 0;
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1");
    if (url.pathname === "/api/v1/auth/login" && request.method === "POST") {
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ token_type: "Bearer", access_token: "test-access-token" }));
      return;
    }
    const send = (status, body) => {
      response.writeHead(status, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify(body));
    };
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
    const moduleMatch = url.pathname.match(/^\/engineering-tree\/([a-z0-9-]+\.js)$/i);
    if (moduleMatch) {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8", "cache-control": "no-store" });
      response.end(await readFile(path.join(webRoot, moduleMatch[1])));
      return;
    }
    if (url.pathname === "/api/v1/projects/site-a/tree/children") {
      const parentId = url.searchParams.get("parent_id");
      let nodes = [];
      if (parentId === "project/site-a") {
        nodes = [{ node_id: applicationsFolderId, parent_id: parentId, kind: "applications_folder", display_name: "Applications", has_children: true, object_revision: 1, project_revision: 7, config_state: "valid", capabilities: [] }];
      } else if (parentId === applicationsFolderId) {
        nodes = [{ node_id: applicationId, parent_id: applicationsFolderId, kind: "application", display_name: "Application", has_children: true, object_revision: 1, project_revision: 7, config_state: "valid", capabilities: [] }];
      } else if (parentId === applicationId) {
        nodes = [{ node_id: stationId, parent_id: applicationId, kind: "station", display_name: "Station", has_children: true, object_revision: 1, project_revision: 7, config_state: "valid", capabilities: [] }];
      } else if (parentId === stationId) {
        nodes = [{ node_id: networksFolderId, parent_id: stationId, kind: "networks_folder", display_name: "Networks", has_children: true, object_revision: 1, project_revision: 7, config_state: "valid", capabilities: [] }];
      } else if (parentId === networksFolderId) {
        nodes = [{ node_id: networkId, parent_id: networksFolderId, kind: "network", display_name: "BACnet Network", has_children: true, object_revision: 2, project_revision: 7, config_state: "configured", capabilities: ["select", "inspect", "open"] }];
      } else if (parentId === networkId) {
        nodes = [{
          node_id: driverId,
          parent_id: networkId,
          kind: "driver_instance",
          display_name: "BACnet/IP",
          has_children: true,
          object_revision: 2,
          project_revision: 7,
          config_state: "configured",
          capabilities: ["select", "inspect", "open"],
        }];
      } else if (parentId === driverId) {
        nodes = [manager];
      }
      send(200, { parent_id: parentId, offset: 0, limit: 100, total: nodes.length, nodes });
      return;
    }
    if (url.pathname === "/api/v1/projects/site-a/applications/app-1/stations/station-1/networks/network-1/drivers/bacnet-1") {
      send(200, {
        network_id: "network-1",
        network_name: "BACnet Network",
        manifest: { protocol: "bacnet" },
        driver: { id: "bacnet-1", transport: { kind: "ip" } },
      });
      return;
    }
    if (url.pathname === "/api/v1/projects/site-a/applications/app-1/stations/station-1/drivers/bacnet-1/discovery/inbox" && request.method === "POST") {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      discoveryRequests += 1;
      assert.deepEqual(body.probe, {
        low_device_instance: 0,
        high_device_instance: 4194302,
        timeout_ms: 10000,
        max_devices: 128,
      });
      send(200, {
        accepted: discoveryRequests,
        observation_ids: ["observation-" + discoveryRequests],
        generation: "generation-12",
        application_revision: 7,
        document_revision: 5,
        station_revision: 3,
      });
      return;
    }
    if (url.pathname.endsWith("/tree/breadcrumbs")) {
      send(200, []);
      return;
    }
    send(404, { error: "not_found", path: url.pathname });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage();
    const pageErrors = [];
    page.on("pageerror", error => pageErrors.push(error.message));
    await page.goto(`http://127.0.0.1:${address.port}/engineering-tree/?project=site-a`);
    await loginAndOpenProject(page, "site-a");
    const revealManager = async () => {
      for (const label of ["Applications", "Application", "Station", "Networks", "BACnet Network", "BACnet/IP"]) {
        // Match the dedicated name node exactly. A substring match for
        // "Application" also selects "Applications" and collapses its folder.
        const name = page.locator(".node-name").getByText(label, { exact: true });
        await name.waitFor({ state: "visible" });
        await name.locator("xpath=..").click();
      }
    };
    await revealManager();
    const row = page.locator(".tree-row").filter({ hasText: "Device Manager" });
    await row.waitFor();
    await row.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Обнаружить BACnet устройства" }).click();
    await page.waitForFunction(() => document.querySelector("#status-message")?.textContent.includes("BACnet Discovery завершён"));
    assert.equal(discoveryRequests, 1, "context menu action must use the existing discovery inbox endpoint");

    await page.reload();
    await loginAndOpenProject(page, "site-a");
    await revealManager();
    const refreshedRow = page.locator(".tree-row").filter({ hasText: "Device Manager" });
    await refreshedRow.waitFor();
    await refreshedRow.click();
    const secondDiscovery = page.waitForResponse(response =>
      response.url().includes("/discovery/inbox") && response.request().method() === "POST"
    );
    await page.getByRole("button", { name: "Обнаружить BACnet устройства" }).click();
    await secondDiscovery;
    assert.equal(discoveryRequests, 2, "manager Property Sheet action must use the same discovery endpoint");
    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});
