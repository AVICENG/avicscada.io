import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createConnection } from "node:net";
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
    if (url.pathname.endsWith("/favicon.ico")) {
      response.writeHead(204);
      response.end();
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
    if (url.pathname === "/engineering-tree/shell.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "shell.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-model.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-model.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-api.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-api.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/inspector.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "inspector.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-renderer.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-renderer.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/menus.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "menus.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/property-sheet.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "property-sheet.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/view-manager.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "view-manager.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/fbd-editor.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "fbd-editor.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/presentation.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "presentation.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/workspace.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "workspace.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-interactions.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-interactions.js")));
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

    if (url.pathname.endsWith("/tree/breadcrumbs")) {
      const nodeId=url.searchParams.get("node_id")||"";
      const path=nodeId.startsWith("search/")?[{display_name:"Alpha Project"},{display_name:"Fast Search Result"}]:[];
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify(path));
      return;
    }
    const searchMatch = url.pathname.match(/^\/api\/v1\/projects\/([^/]+)\/tree\/search$/);
    if (searchMatch) {
      const query = url.searchParams.get("q");
      await delay(query === "slow" ? 500 : 20);
      if (response.destroyed) return;
      const label = query === "slow" ? "Slow Search Result" : "Fast Search Result";
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      const results=[{
        node_id: `search/${query}`,
        parent_id: `project/${searchMatch[1]}`,
        kind: "point",
        display_name: label,
        has_children: false,
        object_revision: 1,
        project_revision: 1,
        config_state: "valid",
        capabilities: [],
      }];
      if(query==="Quick UI Search")results.push({
        node_id:`search/${query}/second`,
        parent_id:`project/${searchMatch[1]}`,
        kind:"point",
        display_name:"Second Search Result",
        has_children:false,
        object_revision:1,
        project_revision:1,
        config_state:"valid",
        capabilities:[]
      });
      response.end(JSON.stringify(results));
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
    page.on("console", (message) => { if (message.type() === "error") pageErrors.push(message.text()); });

    await page.goto(`http://127.0.0.1:${address.port}/engineering-tree/?project=alpha`);
    await page.waitForFunction(() => document.querySelectorAll("#tree-root .tree-row").length > 0 || /ошибка|HTTP/i.test(document.querySelector("#status-message")?.textContent || ""), null, { timeout: 5000 }).catch(async () => { assert.fail(`Project root did not load; status=${await page.locator("#status-message").innerText()}; errors=${pageErrors.join(" | ")}`); });
    assert.ok(await page.locator("#tree-root .tree-row").count(), `Alpha root must load; status=${await page.locator("#status-message").innerText()}; errors=${pageErrors.join(" | ")}`);

    // The module catalog is directly reachable from the Workbench toolbar and remains available in View.
    await page.locator("#open-module-catalog").click();
    await expectText(page.locator("#detail-content"), /FBD \/ Wire Sheet/);
    assert.equal(await page.locator("#detail-content .module-card").count(), 51, "all 51 registered Workbench modules must be visible in the shared catalog");
    await expectText(page.locator("#detail-content"), /Graphics \/ Mnemoschemes/);
    await expectText(page.locator("#detail-content"), /Users \/ Roles/);
    await expectText(page.locator("#detail-content"), /Licensing/);
    await page.locator('[data-menu="view"]').click();
    await expectText(page.locator(".menu-popup:not([hidden])"), /Все модули AVIC SCADA/);
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: "Все модули AVIC SCADA" }).click();
    await expectText(page.locator("#detail-content"), /Program Editor/);
    await expectText(page.locator("#detail-content"), /Query \/ Data Explorer/);
    await expectText(page.locator("#detail-content"), /QueryEngine/);
    await expectText(page.locator("#detail-content"), /Query Table/);
    await expectText(page.locator("#detail-content"), /Smart Table Framework/);
    await expectText(page.locator("#detail-content"), /smartTableHx-wb/);
    await expectText(page.locator("#detail-content"), /Field Sheet/);
    await expectText(page.locator("#detail-content"), /CSV\/PDF/);
    await expectText(page.locator("#detail-content"), /Raster Images/);
    await expectText(page.locator("#detail-content"), /Search \/ Поиск/);
    await expectText(page.locator("#detail-content"), /SearchService/);
    await expectText(page.locator("#detail-content"), /FxQuickSearch/);
    await expectText(page.locator("#detail-content"), /SearchSideBar/);
    await expectText(page.locator("#detail-content"), /Modbus Core — Client \/ Server/);
    await expectText(page.locator("#detail-content"), /Modbus TCP Driver/);
    await expectText(page.locator("#detail-content"), /modbusTcp-rt/);
    await expectText(page.locator("#detail-content"), /ModbusTcpNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusTcpDeviceFolder/);
    await expectText(page.locator("#detail-content"), /ModbusTcpGateway/);
    await expectText(page.locator("#detail-content"), /ModbusTcpGatewayDevice/);
    await expectText(page.locator("#detail-content"), /ModbusTcpGatewayDeviceFolder/);
    await expectText(page.locator("#detail-content"), /SocketStatusEnum/);
    await expectText(page.locator("#detail-content"), /Modbus Slave Driver/);
    await expectText(page.locator("#detail-content"), /modbusSlave-rt/);
    await expectText(page.locator("#detail-content"), /ModbusSlaveNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusSlaveDevice/);
    await expectText(page.locator("#detail-content"), /ModbusSlaveDeviceFolder/);
    await expectText(page.locator("#detail-content"), /modbusSlave-wb/);
    await expectText(page.locator("#detail-content"), /ModbusSlaveDeviceManager/);
    await expectText(page.locator("#detail-content"), /requiredPermissions=r/);
    await expectText(page.locator("#detail-content"), /modbusCore-wb/);
    await expectText(page.locator("#detail-content"), /modbusCore-rt/);
    await expectText(page.locator("#detail-content"), /ModbusClientNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusClientPollGroup/);
    await expectText(page.locator("#detail-content"), /DevicePollConfigTable/);
    await expectText(page.locator("#detail-content"), /ModbusServerNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusRegisterRangeTable/);
    await expectText(page.locator("#detail-content"), /ModbusClientNumericProxyExt/);
    await expectText(page.locator("#detail-content"), /ModbusServerNumericProxyExt/);
    await expectText(page.locator("#detail-content"), /modbusCore-wb/);
    await expectText(page.locator("#detail-content"), /FlexAddressFE/);
    await expectText(page.locator("#detail-content"), /ModbusDeviceManager/);
    await expectText(page.locator("#detail-content"), /ModbusPointManager/);
    await expectText(page.locator("#detail-content"), /ModbusClientPointManager/);
    await expectText(page.locator("#detail-content"), /ModbusClientPointDeviceExt/);
    await expectText(page.locator("#detail-content"), /ModbusClientPointFolder/);
    await expectText(page.locator("#detail-content"), /ModbusServerPointManager/);
    await expectText(page.locator("#detail-content"), /ModbusServerPointDeviceExt/);
    await expectText(page.locator("#detail-content"), /ModbusServerPointFolder/);
    await expectText(page.locator("#detail-content"), /Modbus Async Driver/);
    await expectText(page.locator("#detail-content"), /modbusAsync-rt/);
    await expectText(page.locator("#detail-content"), /ModbusAsyncNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusAsyncDeviceFolder/);
    await expectText(page.locator("#detail-content"), /modbusAsync-wb/);
    await expectText(page.locator("#detail-content"), /ModbusAsyncDeviceManager/);
    await expectText(page.locator("#detail-content"), /requiredPermissions=r/);
    await expectText(page.locator("#detail-content"), /modbusCore-wb/);
    await expectText(page.locator("#detail-content"), /wiresheet-wb/);
    await expectText(page.locator("#detail-content"), /pxEditor-wb/);
    await expectText(page.locator("#detail-content"), /modbusCore-rt/);
    await expectText(page.locator("#detail-content"), /basicDriver-rt/);
    await expectText(page.locator("#detail-content"), /ModbusTcpSlaveDeviceManager/);
    await expectText(page.locator("#detail-content"), /ModbusTcpSlaveDeviceFolder/);
    await expectText(page.locator("#detail-content"), /requiredPermissions/);
    await expectText(page.locator("#detail-content"), /modbusCore-wb/);
    await expectText(page.locator("#detail-content"), /smartTableHx-wb/);
    await expectText(page.locator("#detail-content"), /Batch Jobs \/ Device Network Jobs/);
    await expectText(page.locator("#detail-content"), /batchJob-rt/);
    await expectText(page.locator("#detail-content"), /BatchJobService/);
    await expectText(page.locator("#detail-content"), /ForEachDeviceStage/);
    await expectText(page.locator("#detail-content"), /NetworkBatchAgent/);
    await expectText(page.locator("#detail-content"), /IPrivilegedDeviceJobStep/);
    await expectText(page.locator("#detail-content"), /ThreadPoolJobQueue/);
    await expectText(page.locator("#detail-content"), /HistoryJobSummaryManager/);
    await expectText(page.locator("#detail-content"), /DeviceNetworkJobHistoryRecord/);
    await expectText(page.locator("#detail-content"), /KeepNPerDeviceRetentionPolicy/);
    await expectText(page.locator("#detail-content"), /driver:DeviceNetwork/);
    await expectText(page.locator("#detail-content"), /KeepNExecutionsRetentionPolicy/);
    await expectText(page.locator("#detail-content"), /batchJob-wb/);
    await expectText(page.locator("#detail-content"), /BatchJobList/);
    await expectText(page.locator("#detail-content"), /BatchJobLogFileView/);
    await expectText(page.locator("#detail-content"), /BatchJobStepLogFileView/);
    await expectText(page.locator("#detail-content"), /DeviceStepDetailsView/);
    await expectText(page.locator("#detail-content"), /DeviceNodeEvent/);
    await expectText(page.locator("#detail-content"), /RetentionPolicyFE/);
    await expectText(page.locator("#detail-content"), /PermanentRetentionPolicyFE/);
    await expectText(page.locator("#detail-content"), /PrototypeJobList/);
    await expectText(page.locator("#detail-content"), /JobStageBuilder/);
    await expectText(page.locator("#detail-content"), /DeviceNetworkJobView/);
    await expectText(page.locator("#detail-content"), /DeviceTree/);
    await expectText(page.locator("#detail-content"), /BatchJobLogFileView/);
    await expectText(page.locator("#detail-content"), /KeepNExecutionsRetentionPolicyFE/);
    await expectText(page.locator("#detail-content"), /KeepNPerDeviceRetentionPolicy/);
    await expectText(page.locator("#detail-content"), /System Database/);
    await expectText(page.locator("#detail-content"), /systemDb-rt/);
    await expectText(page.locator("#detail-content"), /SystemDbService/);
    await expectText(page.locator("#detail-content"), /InactiveSystemDb/);
    await expectText(page.locator("#detail-content"), /SystemDbPingMonitor/);
    await expectText(page.locator("#detail-content"), /SystemDbDeleteJob/);
    await expectText(page.locator("#detail-content"), /SystemDbUnresolvedVirtualHandler/);
    await expectText(page.locator("#detail-content"), /NIAGARA_SYSTEM_INDEX/);
    await expectText(page.locator("#detail-content"), /SYSTEM_DB_MODIFY/);
    await expectText(page.locator("#detail-content"), /System Index Service/);
    await expectText(page.locator("#detail-content"), /systemIndex-rt/);
    await expectText(page.locator("#detail-content"), /IIndexQueryProvider/);
    await expectText(page.locator("#detail-content"), /System Monitor Service/);
    await expectText(page.locator("#detail-content"), /systemMonitor-rt/);
    await expectText(page.locator("#detail-content"), /HeapMemoryMonitor/);
    await expectText(page.locator("#detail-content"), /SocketStateMonitor/);
    await expectText(page.locator("#detail-content"), /systemMonitor-wb/);
    await expectText(page.locator("#detail-content"), /chart\/history\/alarm/);
    await expectText(page.locator("#detail-content"), /не объявляет собственных типов/);
    await expectText(page.locator("#detail-content"), /Tag Dictionary \/ Semantic Model/);
    await expectText(page.locator("#detail-content"), /tagdictionary-rt/);
    await expectText(page.locator("#detail-content"), /SmartTagDictionary/);
    await expectText(page.locator("#detail-content"), /ChildPointRelation/);
    await expectText(page.locator("#detail-content"), /TagRuleCondition/);
    await expectText(page.locator("#detail-content"), /tagdictionary-wb/);
    await expectText(page.locator("#detail-content"), /TagDictionaryManager/);
    await expectText(page.locator("#detail-content"), /SelectFromListDialog/);
    await expectText(page.locator("#detail-content"), /SelectTagGroupDialog/);
    await expectText(page.locator("#detail-content"), /requiredPermissions=W/);
    await expectText(page.locator("#detail-content"), /Templates \/ Application Templates/);
    await expectText(page.locator("#detail-content"), /template-rt/);
    await expectText(page.locator("#detail-content"), /PasswordBinding/);
    await expectText(page.locator("#detail-content"), /InstallApplicationTemplateJob/);
    await expectText(page.locator("#detail-content"), /SecretStore/);
    await expectText(page.locator("#detail-content"), /template-wb/);
    await expectText(page.locator("#detail-content"), /TemplateSideBarNavTree/);
    await expectText(page.locator("#detail-content"), /TemplateBogEditor/);
    await expectText(page.locator("#detail-content"), /TemplateConfigEditor/);
    await expectText(page.locator("#detail-content"), /TemplateRelationEditor/);
    await expectText(page.locator("#detail-content"), /TemplateIOEditor/);
    await expectText(page.locator("#detail-content"), /TemplatePxEditor/);
    await expectText(page.locator("#detail-content"), /TemplateDeployProgressDialog/);
    await expectText(page.locator("#detail-content"), /WbDeployableNtplFile/);
    await expectText(page.locator("#detail-content"), /\.ntpl/);
    await expectText(page.locator("#detail-content"), /\.napl/);
    await expectText(page.locator("#detail-content"), /TemplateManager.*requiredPermissions/);
    await expectText(page.locator("#detail-content"), /Частично подключено/);
    await expectText(page.locator("#detail-content"), /Graphics \/ Mnemoschemes/);
    await expectText(page.locator("#detail-content"), /Trends \/ History/);
    await expectText(page.locator("#detail-content"), /Alarms \/ Events/);
    await expectText(page.locator("#detail-content"), /Ожидает/);
    await expectText(page.locator("#detail-content"), /Подключено/);
    // Every top-level Workbench menu must render its populated, bilingual command catalog.
    await page.locator('[data-menu="tools"]').click();
    let toolsMenu = page.locator('.menu-popup:not([hidden])');
    await expectText(toolsMenu, /Обнаружить устройства/);
    await expectText(toolsMenu, /BACnet MS\/TP/);
    await expectText(toolsMenu, /Modbus RTU/);
    await expectText(toolsMenu, /Служба последовательных портов/);
    await expectText(toolsMenu, /Пакетные задания \/ Batch Jobs/);
    await expectText(toolsMenu, /FBD \/ Wire Sheet/);
    await expectText(toolsMenu, /Program Editor/);
    await expectText(toolsMenu, /Graphics \/ Mnemoschemes/);
    await expectText(toolsMenu, /Query \/ Data Explorer/);
    await expectText(toolsMenu, /Query Table/);
    await expectText(toolsMenu, /Smart Table \/ CSV \/ PDF/);
    await expectText(toolsMenu, /System Database/);
    await expectText(toolsMenu, /System Index Service/);
    await expectText(toolsMenu, /Монитор системы/);
    await expectText(toolsMenu, /Словарь тегов/);
    await expectText(toolsMenu, /Шаблоны \/ Установка приложения/);
    await toolsMenu.locator(".menu-command").filter({hasText:"Шаблоны \/ Установка приложения"}).click();
    await expectText(page.locator("#detail-content"), /template-rt/);
    await expectText(page.locator("#detail-content"), /PasswordBinding/);
    await expectText(page.locator("#detail-content"), /SecretStore/);
    await expectText(page.locator("#detail-content"), /TemplateSideBar/);
    await expectText(page.locator("#detail-content"), /TemplateHistoryDialog/);
    await expectText(page.locator("#detail-content"), /TagTable/);
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await toolsMenu.locator(".menu-command").filter({hasText:"Пакетные задания / Batch Jobs"}).click();
    await expectText(page.locator("#detail-content"), /batchJob-rt/);
    await expectText(page.locator("#detail-content"), /ThreadPoolJobQueue/);
    await expectText(page.locator("#detail-content"), /DeviceNetworkJob/);
    await expectText(page.locator("#detail-content"), /BatchJobHistoryRecord/);
    await expectText(page.locator("#detail-content"), /JobStageBuilder/);
    await expectText(page.locator("#detail-content"), /DeviceNetworkJobView/);
    await expectText(page.locator("#detail-content"), /BatchJobStepLogFileView/);
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await toolsMenu.locator(".menu-command").filter({hasText:"Словарь тегов"}).click();
    await expectText(page.locator("#detail-content"), /tagdictionary-wb/);
    await expectText(page.locator("#detail-content"), /TagDictionaryManager/);
    await expectText(page.locator("#detail-content"), /Security Core/);
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await expectText(toolsMenu, /Raster Images/);
    await expectText(toolsMenu, /Поиск/);
    await expectText(toolsMenu, /Поиск/);
    await toolsMenu.locator(".menu-command").filter({hasText:"Служба последовательных портов"}).click();
    await expectText(page.locator("#detail-content"), /serial service/i);
    await expectText(page.locator("#detail-content"), /Rust Supervisor/);
    await expectText(page.locator("#detail-content"), /BACnet MS\/TP и Modbus RTU/);
    await expectText(page.locator("#detail-content"), /FlowControlModeFE/);
    await expectText(page.locator("#detail-content"), /SerialFlowControlMode/);
    await expectText(page.locator("#detail-content"), /Property Sheet/);
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await toolsMenu.locator(".menu-command").filter({hasText:"Query / Data Explorer"}).click();
    await expectText(page.locator("#detail-content"), /типизированный контракт Niagara query-rt/);
    await expectText(page.locator("#detail-content"), /Rust Query Engine/);
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await toolsMenu.locator(".menu-command").filter({hasText:"BQL / Query Language"}).click();
    await expectText(page.locator("#detail-content"), /bql-rt/);
    await expectText(page.locator("#detail-content"), /BqlEngine/);
    await expectText(page.locator("#detail-content"), /DynamicTimeRange/);
    await expectText(page.locator("#detail-content"), /typed Rust query-rt AST/);
    await expectText(page.locator("#detail-content"), /bql-ux/);
    await expectText(page.locator("#detail-content"), /FilterSetEditor/);
    await expectText(page.locator("#detail-content"), /DynamicTimeRangeEditor/);

    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Query Table"}).click();
    await expectText(page.locator("#detail-content"), /queryTable-wb/);
    await expectText(page.locator("#detail-content"), /пакетное редактирование/);
    await expectText(page.locator("#detail-content"), /Rust Query Engine/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Smart Table / CSV / PDF"}).click();
    await expectText(page.locator("#detail-content"), /smartTableHx-wb/);
    await expectText(page.locator("#detail-content"), /HxFieldSheet/);
    await expectText(page.locator("#detail-content"), /permission-checked field editing/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"System Index Service"}).click();
    await expectText(page.locator("#detail-content"), /systemIndex-rt/);
    await expectText(page.locator("#detail-content"), /canonical engineering model/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Словарь тегов"}).click();
    await expectText(page.locator("#detail-content"), /tagdictionary-rt/);
    await expectText(page.locator("#detail-content"), /canonical engineering model/);
    await expectText(page.locator("#detail-content"), /TagRule/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Монитор системы"}).click();
    await expectText(page.locator("#detail-content"), /systemMonitor-rt/);
    await expectText(page.locator("#detail-content"), /Station Health Monitor/);
    await expectText(page.locator("#detail-content"), /JVM-specific/);
    await expectText(page.locator("#detail-content"), /systemMonitor-wb/);
    await expectText(page.locator("#detail-content"), /HTML5/);
    await expectText(page.locator("#detail-content"), /no own types or modulePart/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Raster Images"}).click();
    await expectText(page.locator("#detail-content"), /raster-wb/);
    await expectText(page.locator("#detail-content"), /PNG\/GIF\/JPEG\/SVG/);
    await expectText(page.locator("#detail-content"), /Rust Host/);
    await page.locator('[data-menu="search"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Открыть рабочую область поиска"}).click();
    await expectText(page.locator("#detail-content"), /Поисковый запрос/);
    await expectText(page.locator("#detail-content"), /SearchService/);
    await page.locator(".search-workspace input[name='query']").fill("Quick UI Search");
    await page.locator(".search-workspace button[type='submit']").click();
    await expectText(page.locator("#tree-root"), /Fast Search Result/);
    await expectText(page.locator("#search-results-list"), /Fast Search Result/);
    await expectText(page.locator("#detail-content .search-workspace"), /Поиск/);
    assert.equal(await page.locator("#search-results-count").innerText(), "2", "SearchSideBar must show the current result count");
    await page.locator("#search-results-list .search-result-item").first().click();
    assert.equal(await page.locator("#tree-root .tree-row.selected").getAttribute("data-node-id"), "search/Quick UI Search", "SearchSideBar selection must select the same Navigator object");
    await expectText(page.locator("#search-results-list .search-result-meta").first(), /Alpha Project \/ Fast Search Result/);
    await page.locator('[data-menu="search"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Следующий результат"}).click();
    assert.equal(await page.locator("#tree-root .tree-row.selected").getAttribute("data-node-id"), "search/Quick UI Search/second", "Next Result must select the next Navigator result");
    await page.locator('[data-menu="search"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Предыдущий результат"}).click();
    assert.equal(await page.locator("#tree-root .tree-row.selected").getAttribute("data-node-id"), "search/Quick UI Search", "Previous Result must select the previous Navigator result");
    await page.locator('[data-menu="search"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Очистить поиск"}).click();
    await expectText(page.locator("#tree-root"), /Alpha Application/);
    assert.equal(await page.locator("#search-results-count").innerText(), "0", "Clear Search must clear the docked result list");
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"Поиск"}).click();
    assert.equal(await page.evaluate(() => document.activeElement?.id), "quick-search", "Tools > Search must focus the existing Quick Search input");
    await expectText(page.locator("#status-message"), /Quick Search|поиск доступен/i);
    await expectText(page.locator("#detail-content"), /SearchService/);
    await expectText(page.locator("#detail-content"), /только провайдер дерева Project/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator('[data-menu="help"]').click();
    await expectText(page.locator('.menu-popup:not([hidden])'), /Состояние подключения/);
    await page.locator("#language-toggle").click();
    await page.waitForFunction(() => document.documentElement.lang === "en");
    const menuLabels = page.locator(".menubar .menu-label");
    assert.deepEqual(await menuLabels.allTextContents(), ["File","Edit","View","Search","Bookmarks","Tools","Window","Help"]);
    assert.equal(await page.locator("#toolbar-network").innerText(), "My Network");
    assert.match(await page.locator('[data-inspector-tab="search"]').innerText(), /^Search\s*0$/, "SearchSideBar tab must localize while preserving the cleared result count");
    assert.equal(await page.locator("#search-sidebar-title").innerText(), "Search Results");
    assert.equal(await page.locator("#current-path").innerText(), "Project");
    assert.equal(await page.locator("#view-mode-label").innerText(), "AVIC · Engineering");
    assert.equal(await page.locator("#palette-components-label").innerText(), "Components");
    assert.equal(await page.locator("#run-quick-search").getAttribute("aria-label"), "Search", "Quick Search submit control must be localized");
    assert.equal(await page.locator("#clear-quick-search").getAttribute("aria-label"), "Clear search", "Quick Search clear control must be localized");
    assert.equal(await page.locator("#run-quick-search").isEnabled(), true, "Quick Search submit must be enabled after Project load");
    assert.equal(await page.locator("#footer-contract").innerText(), "Rust owns model & runtime · HTML5 client · read-only");
    assert.equal(await page.locator("#palette-note").count(), 1, "Palette must have one clear integration note");
    await page.locator("#quick-search").fill("Fast");
    await page.locator("#run-quick-search").click();
    await expectText(page.locator("#tree-root"), /Fast Search Result/);
    await page.locator("#clear-quick-search").click();
    await expectText(page.locator("#tree-root"), /Alpha Application/);
    await page.keyboard.press("Control+k");
    assert.equal(await page.evaluate(() => document.activeElement?.id), "quick-search", "Ctrl+K must focus global search");
    await page.keyboard.press("Control+Shift+m");
    await expectText(page.locator("#detail-content"), /AVIC Engineering Environment/);
    await page.locator('[data-menu="view"]').click();
    await expectText(page.locator(".menu-popup:not([hidden])"), /All AVIC SCADA Modules/);
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: "All AVIC SCADA Modules" }).click();
    await expectText(page.locator("#detail-content"), /AVIC Engineering Environment/);
    await expectText(page.locator("#detail-content"), /Reads canonical Project/);
    const basicDriverCard = page.locator(".module-card").filter({hasText:"Niagara Basic Driver Framework (Deprecated)"});
    await expectText(basicDriverCard, /deprecated/);
    await expectText(basicDriverCard, /BasicCoalescingWorker/);
    await expectText(basicDriverCard, /BasicPollScheduler/);
    await expectText(basicDriverCard, /SerialComm/);
    await basicDriverCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /BasicUnsolicitedReceive/);
    await expectText(page.locator("#detail-content"), /must not port this deprecated framework/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bajaScriptCard = page.locator(".module-card").filter({hasText:"BajaScript UX Type Extension"});
    await expectText(bajaScriptCard, /IBajaScriptTypeExt/);
    await expectText(bajaScriptCard, /noRunningStation=true/);
    await bajaScriptCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /does not reveal its API, editor, script model, sandbox/i);
    await expectText(page.locator("#detail-content"), /automation logic.*Rust Station Runtime/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bajauxRuntimeCard = page.locator(".module-card").filter({hasText:"Bajaux Web UI Architecture Runtime"});
    await expectText(bajauxRuntimeCard, /WbOrdTargetResolver/);
    await expectText(bajauxRuntimeCard, /bajaux-ux/);
    await bajauxRuntimeCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /typed Object Reference Resolver/i);
    await expectText(page.locator("#detail-content"), /does not disclose the resolver algorithm/i);
    await expectText(page.locator("#detail-content"), /WbWebWidgetServlet/);
    await expectText(page.locator("#detail-content"), /\/webwidget\/\*/);
    await expectText(page.locator("#detail-content"), /same-origin Rust Host/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bajauxUxCard = page.locator(".module-card").filter({hasText:"Bajaux Web UI Architecture UX"});
    await expectText(bajauxUxCard, /noRunningStation=true/);
    await expectText(bajauxUxCard, /history-rt/);
    await expectText(bajauxUxCard, /alarm-rt/);
    await expectText(bajauxUxCard, /query-rt/);
    await expectText(bajauxUxCard, /declares no own.*types/i);
    await bajauxUxCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /broad integration context/i);
    await expectText(page.locator("#detail-content"), /does not prove that every capability appears/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const rtspCard = page.locator(".module-card").filter({hasText:"RTSP Basic Support"});
    await expectText(rtspCard, /Basic RTSP Support Functions/);
    await expectText(rtspCard, /no own.*types/i);
    await rtspCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /does not confirm an RTSP client\/player/i);
    await expectText(page.locator("#detail-content"), /Do not port Niagara Java permissions/i);
    await expectText(page.locator("#detail-content"), /SSRF/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bajaUiCard = page.locator(".module-card").filter({hasText:"Niagara UI Framework"});
    await expectText(bajaUiCard, /MenuBar/);
    await expectText(bajaUiCard, /ResponsivePane/);
    await expectText(bajaUiCard, /TreeTable/);
    await expectText(bajaUiCard, /ValueBinding/);
    await bajaUiCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /native HTML\/CSS\/JavaScript/i);
    await expectText(page.locator("#detail-content"), /do not port Niagara Java\/Swing\/JavaFX/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bajaCard = page.locator(".module-card").filter({hasText:"Niagara Platform Foundation"});
    await expectText(bajaCard, /NavRoot/);
    await expectText(bajaCard, /JobService/);
    await expectText(bajaCard, /AuthenticationService/);
    await expectText(bajaCard, /UserService/);
    await expectText(bajaCard, /ScopedFileSpace/);
    await bajaCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /Rust canonical engineering model/);
    await expectText(page.locator("#detail-content"), /baja 4.7.110.32/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bacnetAlarmRouterCard = page.locator(".module-card").filter({hasText:"BACnet Alarm Router"});
    await expectText(bacnetAlarmRouterCard, /BacnetAlarmClassReassigner/);
    await expectText(bacnetAlarmRouterCard, /CustomBacnetEventProcessor/);
    await expectText(bacnetAlarmRouterCard, /RoundRobinCollector/);
    await bacnetAlarmRouterCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /NCAlarmClassReassign/);
    await expectText(page.locator("#detail-content"), /LOGGING/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bacnetCoreCard = page.locator(".module-card").filter({hasText:"BACnet Core Driver"});
    await expectText(bacnetCoreCard, /BacnetConfigManager/);
    await expectText(bacnetCoreCard, /BacnetPointManager/);
    await expectText(bacnetCoreCard, /BdtManager/);
    await expectText(bacnetCoreCard, /BacnetHistoryImportManager/);
    await expectText(bacnetCoreCard, /BacnetScheduleImportManager/);
    await bacnetCoreCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /BacnetDeviceUxManager/);
    await expectText(page.locator("#detail-content"), /BacnetTrendMultipleView/);
    await expectText(page.locator("#detail-content"), /BacnetHexFileEditor/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bacnetUtilCard = page.locator(".module-card").filter({hasText:"BACnet Utilities"});
    await expectText(bacnetUtilCard, /ApduSizeOverride/);
    await expectText(bacnetUtilCard, /AverageLatency/);
    await bacnetUtilCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /ForwardingWiretap/);
    await expectText(page.locator("#detail-content"), /PooledWorkerPoint/);
    await expectText(page.locator("#detail-content"), /SegmentationOverride/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    await expectText(bacnetCoreCard, /BacnetIpLinkLayer/);
    await expectText(bacnetCoreCard, /BacnetDiscoverDevicesJob/);
    await bacnetCoreCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /BacnetStack/);
    await expectText(page.locator("#detail-content"), /BacnetMstpLinkLayer/);
    await expectText(page.locator("#detail-content"), /BacnetCovWorker/);
    await expectText(page.locator("#detail-content"), /BacnetTrendLogRemoteExt/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const bacnetAwsCard = page.locator(".module-card").filter({hasText:"BACnet AWS Driver"});
    await expectText(bacnetAwsCard, /BacnetAwsDiscoverTrendLogsJob/);
    await bacnetAwsCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /bacnetAws-rt/);
    await expectText(page.locator("#detail-content"), /BackupJob/);
    await expectText(page.locator("#detail-content"), /BacnetAwsServlet/);
    await expectText(page.locator("#detail-content"), /100 MiB per file/);
    await expectText(page.locator("#detail-content"), /CSRF/);
    await expectText(page.locator("#detail-content"), /BacnetAwsDeviceUxManager/);
    await expectText(page.locator("#detail-content"), /BacnetAwsNetwork/);
    await expectText(page.locator("#detail-content"), /BacnetAwsJsBuild/);
    await expectText(page.locator("#detail-content"), /BacnetAwsConfigManager/);
    await expectText(page.locator("#detail-content"), /BacnetAwsHistoryImportManager/);
    await expectText(page.locator("#detail-content"), /BacnetAwsDeviceManager/);
    await expectText(page.locator("#detail-content"), /requiredPermissions=W/);
    await expectText(page.locator("#detail-content"), /BacnetAwsHistoryDeviceExt/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const owsCard = page.locator(".module-card").filter({hasText:"BACnet OWS Driver"});
    await expectText(owsCard, /GetEnrollmentSummaryJob/);
    await owsCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /BacnetOwsNetwork/);
    await expectText(page.locator("#detail-content"), /GetEventInformationJob/);
    await expectText(page.locator("#detail-content"), /BacnetThreadPoolWorker/);
    await expectText(page.locator("#detail-content"), /BacnetOwsDeviceUxManager/);
    await expectText(page.locator("#detail-content"), /BacnetOwsJsBuild/);
    await expectText(page.locator("#detail-content"), /BacnetOwsDeviceFolder/);
    await expectText(page.locator("#detail-content"), /BacnetOwsDeviceManager/);
    await expectText(page.locator("#detail-content"), /requiredPermissions=W/);

    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const migrationCard = page.locator(".module-card").filter({hasText:"BACnet Migration"});
    await expectText(migrationCard, /BacnetWsToAwsConverter/);
    await migrationCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /BacnetLinkLayerConverter/);
    await expectText(page.locator("#detail-content"), /BacnetTrendLogAlarmSourceExtConverter/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const snmpCard = page.locator(".module-card").filter({hasText:"SNMP Driver"});
    await expectText(snmpCard, /SnmpNetwork/);
    await expectText(snmpCard, /SnmpAgent/);
    await snmpCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /SnmpPollScheduler/);
    await expectText(page.locator("#detail-content"), /SnmpWalkMibJob/);
    await expectText(page.locator("#detail-content"), /SnmpAlarmDeviceExt/);
    await expectText(page.locator("#detail-content"), /SnmpExportFolder/);
    await expectText(page.locator("#detail-content"), /SNMPv3|SecretStore/);
    await expectText(page.locator("#detail-content"), /SnmpDeviceManager/);
    await expectText(page.locator("#detail-content"), /SnmpPointManager/);
    await expectText(page.locator("#detail-content"), /SnmpObjectManager/);
    await expectText(page.locator("#detail-content"), /SnmpTableManager/);
    await expectText(page.locator("#detail-content"), /SnmpAgentPointManager/);
    await expectText(page.locator("#detail-content"), /SnmpTrapManager/);
    await expectText(page.locator("#detail-content"), /SnmpExportManager/);
    await expectText(page.locator("#detail-content"), /MibListDialog/);
    await expectText(page.locator("#detail-content"), /SnmpAutoMibOptions/);
    await expectText(page.locator("#detail-content"), /requiredPermissions/);
    await expectText(page.locator("#detail-content"), /SnmpNetworkConverter|SNMP Network Migration/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const modbusTcpCard = page.locator(".module-card").filter({hasText:"Modbus TCP Driver"});
    await expectText(modbusTcpCard, /ModbusTcpDeviceManager/);
    await expectText(modbusTcpCard, /ModbusTcpGatewayDeviceManager/);
    await modbusTcpCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /ModbusTcpNetwork/);
    await expectText(page.locator("#detail-content"), /ModbusTcpDeviceFolder/);
    await expectText(page.locator("#detail-content"), /ModbusTcpGateway/);
    await expectText(page.locator("#detail-content"), /ModbusTcpGatewayDeviceFolder/);
    await expectText(page.locator("#detail-content"), /requiredPermissions/);
    await expectText(page.locator("#detail-content"), /modbusCore-wb/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const modbusTcpSlaveCard = page.locator(".module-card").filter({hasText:"Modbus TCP Slave Driver"});
    await expectText(modbusTcpSlaveCard, /ModbusTcpSlaveNetwork/);
    await modbusTcpSlaveCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /modbusTcpSlave-rt/);
    await expectText(page.locator("#detail-content"), /ModbusTcpSlaveDeviceFolder/);
    await expectText(page.locator("#detail-content"), /basicDriver-rt/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const modbusMigrationCard = page.locator(".module-card").filter({hasText:"Modbus TCP Slave Migration"});
    await expectText(modbusMigrationCard, /ModbusTcpSlaveConverter/);
    await modbusMigrationCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /modbusTcpSlaveMigrator-wb/);
    await expectText(page.locator("#detail-content"), /ModbusTcpSlaveConverter/);
    await expectText(page.locator("#detail-content"), /migration-rt/);
    await expectText(page.locator("#detail-content"), /staging|миграц/i);
    await expectText(page.locator("#detail-content"), /staging|миграц/i);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    const ccnCard = page.locator(".module-card").filter({hasText:"CCN Driver"});
    await expectText(ccnCard, /CcnLearnDevicesJob/);
    await ccnCard.locator(".module-open").click();
    await expectText(page.locator("#detail-content"), /ccn-rt/);
    await expectText(page.locator("#detail-content"), /CcnLearnPICPointsJob/);
    await expectText(page.locator("#detail-content"), /CcnNetworkView/);
    await expectText(page.locator("#detail-content"), /CcnDeviceManager/);
    await expectText(page.locator("#detail-content"), /CcnDataPointsListManager/);
    await expectText(page.locator("#detail-content"), /CcnFidPointListManager/);
    await expectText(page.locator("#detail-content"), /CcnAlarmHistoryManager/);
    await expectText(page.locator("#detail-content"), /CcnTimeScheduleManager/);
    await page.locator(".view-tab-select").filter({hasText:"SCADA Modules"}).click();
    await page.locator('[data-menu="help"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({hasText:"BOX Analyzer / Sessions"}).click();
    await expectText(page.locator("#detail-content"), /BoxAnalyzerViewExporter/);
    await expectText(page.locator("#detail-content"), /read-only|только для чтения/i);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: "Program Editor" }).click();
    await expectText(page.locator("#detail-content"), /ProgramService/);
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: "FBD / Wire Sheet" }).click();
    await expectText(page.locator("#detail-content"), /Wire Sheet ready/);
    await expectText(page.locator("#detail-content"), /Rust Component Registry/);
    assert.equal(await page.locator("#fbd-add-point").isDisabled(), true);
    await expectText(page.locator("#view-tab-list"), /FBD \/ Wire Sheet/);
    await page.locator("#view-tab-list .view-tab-select").filter({ hasText: "SCADA Modules" }).click();
    await expectText(page.locator("#detail-content"), /AVIC Engineering Environment/);
    await page.locator("#view-tab-list .view-tab-select").filter({ hasText: "FBD / Wire Sheet" }).click();
    await page.locator("#view-tab-list .view-tab").filter({ hasText: "FBD / Wire Sheet" }).locator(".view-tab-close").click();
    await page.locator('[data-menu="tools"]').click();
    toolsMenu = page.locator('.menu-popup:not([hidden])');
    await expectText(toolsMenu, /Discover Devices/);
    await expectText(toolsMenu, /BACnet MS\/TP/);
    await expectText(toolsMenu, /Graphics \/ Mnemoschemes/);
    await page.locator("#language-toggle").click();
    await page.waitForFunction(() => document.documentElement.lang === "ru");
    assert.equal(await page.locator("#toolbar-network").innerText(), "Моя сеть");
    assert.equal(await page.locator("#current-path").innerText(), "Проект");
    assert.equal(await page.locator("#view-mode-label").innerText(), "AVIC · Инженерная среда");
    assert.equal(await page.locator("#palette-components-label").innerText(), "Компоненты");

    // Navigator context actions must follow the active RU/EN Workbench language.
    const alphaRow = page.locator(".tree-row").filter({ hasText: "Alpha Application" });
    await alphaRow.waitFor({ state: "visible" });
    await alphaRow.click();
    await expectText(page.locator("#view-tab-list"), /Property Sheet/);
    await alphaRow.click({ button: "right" });
    const contextMenu = page.locator("#tree-context-menu");
    await expectText(contextMenu, /Открыть Property Sheet/);
    await expectText(contextMenu, /Копировать Node ID/);
    await page.keyboard.press("Escape");
    await page.locator("#language-toggle").click();
    await page.waitForFunction(() => document.documentElement.lang === "en");
    await alphaRow.click({ button: "right" });
    await expectText(contextMenu, /Open Property Sheet/);
    await expectText(contextMenu, /Copy Node ID/);
    await page.keyboard.press("Escape");
    await page.locator("#language-toggle").click();
    await page.waitForFunction(() => document.documentElement.lang === "ru");

    await page.locator("#project-id").fill("beta");
    await page.locator("#project-form button[type=submit]").click();
    await page.waitForFunction(() => document.querySelector("#status-message")?.textContent.includes("Project beta"));
    await delay(650);

    let visibleTree = await page.locator("#tree-root").innerText();
    assert.match(visibleTree, /Beta Application/);
    assert.doesNotMatch(visibleTree, /Alpha Application/);

    const appRow = page.locator(".tree-row").filter({ hasText: "Beta Application" });
    await appRow.click();
    // Row activation selects the object; expansion is a separate Workbench
    // disclosure action and must not be coupled to selection.
    if (await appRow.getAttribute("aria-expanded") !== "true") {
      await appRow.locator(".twisty").click();
    }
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

    await page.setViewportSize({ width: 800, height: 900 });
    assert.equal(await page.locator(".inspector-dock").isVisible(), false, "Inspector must collapse cleanly at tablet width");
    const tabletCenter = await page.locator(".center-dock").boundingBox();
    assert.ok(tabletCenter.width >= 260, "central Workbench must retain its minimum width at tablet size");
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await page.locator("#nav-resize-handle").isVisible(), false, "mobile layout must not leave an empty splitter column");
    const mobileNav = await page.locator(".nav-dock").boundingBox();
    const mobileCenter = await page.locator(".center-dock").boundingBox();
    assert.ok(mobileCenter.y > mobileNav.y + mobileNav.height - 2, "mobile Navigator must stack above the central workspace");

    assert.deepEqual(pageErrors, []);
  } finally {
    await browser.close();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  }
});


test("Workbench displays a live value read from the native Modbus TCP simulator", async () => {
  // This smoke test proves the simulator -> browser value path. It deliberately
  // probes the simulator directly; C Worker -> Rust Runtime admission remains a
  // separate integration gate and is not implied by this browser test.
  const simulatorPath = process.env.AVIC_MODBUS_TCP_SIMULATOR_PATH;
  assert.ok(simulatorPath, "AVIC_MODBUS_TCP_SIMULATOR_PATH must point to the built native simulator");
  const simulator = spawn(simulatorPath, ["15020"], { stdio: ["ignore", "pipe", "pipe"] });
  let simulatorOutput = "";
  let simulatorExitCode = null;
  const ready = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("Modbus simulator did not become ready: " + simulatorOutput)), 5000);
    simulator.stdout.on("data", chunk => {
      simulatorOutput += chunk.toString();
      if (simulatorOutput.includes("AVIC Modbus TCP simulator READY")) {
        clearTimeout(timer);
        resolve();
      }
    });
    simulator.stderr.on("data", chunk => { simulatorOutput += chunk.toString(); });
    simulator.once("error", error => { clearTimeout(timer); reject(error); });
    simulator.once("exit", code => {
      simulatorExitCode = code;
      clearTimeout(timer);
      if (!simulatorOutput.includes("AVIC Modbus TCP simulator READY")) {
        reject(new Error("Modbus simulator exited before readiness, code=" + code + ": " + simulatorOutput));
      }
    });
  });
  await ready;
  const registerValue = await new Promise((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port: 15020 });
    let receivedResponse = false;
    const timer = setTimeout(() => { socket.destroy(); reject(new Error("Modbus TCP read timed out")); }, 3000);
    socket.once("connect", () => socket.write(Buffer.from([
      0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x07, 0x03, 0x00, 0x00, 0x00, 0x01,
    ])));
    socket.once("data", data => {
      clearTimeout(timer);
      receivedResponse = true;
      try {
        assert.equal(data.readUInt16BE(0), 1, "Modbus transaction ID");
        assert.equal(data[6], 7, "Modbus Unit ID");
        assert.equal(data[7], 3, "Modbus function code");
        assert.equal(data[8], 2, "holding-register payload length");
        socket.end();
        resolve(data.readUInt16BE(9));
      } catch (error) { socket.destroy(); reject(error); }
    });
    socket.once("error", error => { clearTimeout(timer); reject(error); });
    socket.once("close", () => {
      if (!receivedResponse) {
        clearTimeout(timer);
        reject(new Error("Modbus TCP simulator closed without a response: " + simulatorOutput));
      }
    });
  });
  assert.equal(registerValue, 215, "holding register 40001 must return 215 (21.5 °C × 10)");

  const app = "application/sim-app";
  const station = `${app}/station/sim-station`;
  const network = `${station}/networks/network/sim-network`;
  const driver = `${network}/driver/sim-driver`;
  const device = `${driver}/device/sim-device`;
  const discoveryInbox = `${station}/discovery-inbox`;
  const observation = `${discoveryInbox}/observation/sim-discovery-1`;
  const acceptedDevice = `${driver}/device/accepted-device`;
  const pointId = "point/sim-app/sim-station/modbus.holding.40001";
  let discoveryAccepted = false;
  let deviceAdded = false;
  let discoveryPosts = 0;
  let discoveryProbe = null;
  let acceptancePayload = null;
  const makeNode = (node_id, parent_id, kind, display_name, has_children) => ({
    node_id, parent_id, kind, display_name, has_children,
    object_revision: 1, project_revision: 1, config_state: "configured", capabilities: [],
  });
  const children = new Map([
    ["project/sim", [makeNode("project/sim/applications", "project/sim", "applications_folder", "Applications", true)]],
    ["project/sim/applications", [makeNode(app, "project/sim/applications", "application", "Simulation App", true)]],
    [app, [makeNode(station, app, "station", "Modbus Simulator Station", true)]],
    [station, [makeNode(`${station}/networks`, station, "networks_folder", "Networks", true)]],
    [`${station}/networks`, [makeNode(network, `${station}/networks`, "network", "Modbus TCP Network", true)]],
    [network, [makeNode(driver, network, "driver_instance", "Modbus TCP C Worker", true)]],
    [driver, [makeNode(device, driver, "device", "AVIC Modbus Simulator · Unit 7", true)]],
    [device, [makeNode(pointId, device, "point", "Supply Air Temperature · 40001", false)]],
  ]);
  let runtimeReads = 0;
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1");
    if (url.pathname === "/engineering-tree/" || url.pathname === "/engineering-tree/index.html") {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "index.html")));
      return;
    }
    if (url.pathname.endsWith("/favicon.ico")) {
      response.writeHead(204);
      response.end();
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
    if (url.pathname === "/engineering-tree/shell.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "shell.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-model.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-model.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-api.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-api.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/inspector.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "inspector.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-renderer.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-renderer.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/menus.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "menus.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/property-sheet.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "property-sheet.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/tree-interactions.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "tree-interactions.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/workspace.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "workspace.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/view-manager.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "view-manager.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/fbd-editor.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "fbd-editor.js")));
      return;
    }
    if (url.pathname === "/engineering-tree/presentation.js") {
      response.writeHead(200, { "content-type": "text/javascript; charset=utf-8" });
      response.end(await readFile(path.join(webRoot, "presentation.js")));
      return;
    }
    if (url.pathname.endsWith("/tree/children")) {
      const parent = url.searchParams.get("parent_id");
      let nodes = children.get(parent) || [];
      if(parent === station && discoveryAccepted && !deviceAdded) {
        nodes = [...nodes, makeNode(discoveryInbox, station, "discovery_inbox_folder", "Discovery Inbox", true)];
      }
      if(parent === discoveryInbox && discoveryAccepted && !deviceAdded) {
        nodes = [makeNode(observation, discoveryInbox, "discovery_observation", "modbus · 127.0.0.1:15020/unit/7", false)];
      }
      if(parent === driver && deviceAdded) {
        nodes = [...nodes, makeNode(acceptedDevice, driver, "device", "modbus · 127.0.0.1:15020/unit/7", false)];
      }
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ parent_id: parent, offset: 0, limit: 100, total: nodes.length, nodes }));
      return;
    }
    if (url.pathname.endsWith("/tree/breadcrumbs")) {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify([]));
      return;
    }
    if (url.pathname === "/api/v1/projects/sim/applications/sim-app/stations/sim-station/networks/sim-network/drivers/sim-driver") {
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({
        network_name: "Modbus TCP Network", network_id: "sim-network",
        network_revision: 1, application_revision: 1, station_revision: 1,
        network_kind: "ip",
        manager_target_component_types: ["modbusTcp:ModbusTcpNetwork"],
        manager_operations: ["discover"],
        manifest: { protocol: "modbus", supported_transports: ["ip"] },
        driver: {
          id: "sim-driver", manifest_id: "modbus-tcp", manifest_version: 1, revision: 1,
          transport: { kind: "ip", host: "127.0.0.1", port: 15020 }, devices: [],
        },
        points: [],
      }));
      return;
    }
    if (url.pathname.endsWith("/supervisor/workers")) {
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({ runtime_state: "empty", workers: [] }));
      return;
    }
    if (url.pathname.endsWith("/discovery/inbox") && request.method === "POST") {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      discoveryProbe = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      discoveryAccepted = true;
      discoveryPosts += 1;
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({
        accepted: 1, persisted: true, generation: "generation-5",
        application_revision: 1, document_revision: 2, station_revision: 2,
        observation_ids: ["sim-discovery-1"],
      }));
      return;
    }
    if (url.pathname.endsWith("/discovery/sim-discovery-1/accept") && request.method === "POST") {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      acceptancePayload = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      deviceAdded = true;
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({
        accepted: true, device_id: acceptancePayload.device_id,
        generation: "generation-6", identity_verified: false,
      }));
      return;
    }
    if (url.pathname.endsWith("/runtime/points")) {
      runtimeReads += 1;
      response.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
      response.end(JSON.stringify({
        runtime_state: "running", generation: 4, application_revision: 1, station_revision: 1,
        points: [{ point_id: "modbus.holding.40001", value: { value: registerValue / 10, quality: "good", generation: 4, sequence: 1 } }],
      }));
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
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
    await page.goto(`http://127.0.0.1:${address.port}/engineering-tree/?project=sim`);
    await page.waitForFunction(() => document.querySelectorAll("#tree-root .tree-row").length > 0 || /ошибка|HTTP/i.test(document.querySelector("#status-message")?.textContent || ""), null, { timeout: 5000 }).catch(async () => { assert.fail(`Simulator root did not load; status=${await page.locator("#status-message").innerText()}; errors=${errors.join(" | ")}`); });
    assert.ok(await page.locator("#tree-root .tree-row").count(), `Simulator project root must load; status=${await page.locator("#status-message").innerText()}; errors=${errors.join(" | ")}`);
    const expand = async (label) => {
      const row = page.locator(".tree-row").filter({ hasText: label }).first();
      await row.waitFor({ state: "visible" });
      // Expansion is idempotent: a refresh may preserve an already-open
      // branch, so never toggle it closed merely to "re-expand" it.
      if (await row.getAttribute("aria-expanded") !== "true") {
        await row.locator(".twisty").click();
      }
    };
    await expand("Applications");
    await expand("Simulation App");
    await expand("Modbus Simulator Station");
    // Selecting a Station triggers its Runtime snapshot; opening its branch
    // alone must not silently change the current selection.
    await page.locator(".tree-row").filter({ hasText: "Modbus Simulator Station" }).first().click();
    await page.waitForFunction(() => document.querySelector("#status-message")?.textContent.includes("Runtime snapshot получен"));
    assert.equal(runtimeReads, 1, "selecting a Station must load its Runtime snapshot automatically");
    await expand("Networks");
    await expand("Modbus TCP Network");
    await expand("Modbus TCP C Worker");
    await expand("AVIC Modbus Simulator");
    const pointRow = page.locator(`.tree-row[data-node-id="${pointId}"]`);
    await pointRow.waitFor({ state: "visible" });
    await expectText(pointRow, /21\.5 good/);
    await pointRow.click();
    await page.locator('[data-menu="tools"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: "FBD / Wire Sheet" }).click();
    await expectText(page.locator("#detail-content"), /Рабочий лист готов|Wire Sheet ready/);
    assert.equal(await page.locator("#fbd-add-point").isEnabled(), true, "selected Navigator Point must be available to the FBD sheet");
    await page.locator("#fbd-add-point").click();
    await expectText(page.locator("#detail-content"), /Supply Air Temperature/);
    await expectText(page.locator("#inspector-content"), /Node ID/);
    assert.equal(await page.locator(".fbd-point-node").count(), 1, "FBD sheet must add one point reference from Navigator");

    // The HTTP fixture models a candidate persisted by Rust Engineering API.
    // Simulator -> C Worker transport is covered separately by the native CTest.
    // Verify that the Workbench discovery action reveals the persisted Inbox row.
    await page.locator(".tree-row").filter({ hasText: "Modbus TCP C Worker" }).first().click();
    const discoverButton = page.locator(".discovery-action");
    await discoverButton.waitFor({ state: "visible" });
    await discoverButton.click();
    await page.waitForFunction(() => Array.from(document.querySelectorAll(".tree-row")).some(row => row.textContent.includes("127.0.0.1:15020/unit/7")));
    assert.equal(discoveryPosts, 1, "Workbench must submit one scoped discovery command");
    assert.equal(discoveryProbe.probe.protocol, "modbus-tcp");
    assert.equal(discoveryProbe.probe.function, 3);
    const visibleTree = await page.locator("#tree-root").innerText();
    assert.match(visibleTree, /Discovery Inbox/);
    assert.match(visibleTree, /127\.0\.0\.1:15020\/unit\/7/);

    await page.locator(".tree-row").filter({ hasText: "127.0.0.1:15020/unit/7" }).click();
    const addDeviceButton = page.locator(".accept-discovery-action");
    await addDeviceButton.waitFor({ state: "visible" });
    await addDeviceButton.click();
    await page.waitForFunction(() => Array.from(document.querySelectorAll(".tree-row")).some(row => row.dataset.nodeId.endsWith("/device/accepted-device")));
    assert.equal(deviceAdded, true, "Workbench must submit Match/Add and refresh the canonical Driver branch");
    assert.equal(acceptancePayload.expected_generation, "generation-5");
    assert.equal(acceptancePayload.expected_application_revision, 1);
    assert.equal(acceptancePayload.expected_document_revision, 2);
    assert.equal(acceptancePayload.expected_station_revision, 2);
    assert.match(acceptancePayload.device_id, /^device-/);
    assert.equal(acceptancePayload.device_name, "modbus · 127.0.0.1:15020/unit/7");

    // Accepting discovery refreshes the Driver branch. Refresh can collapse
    // the ancestor path, so reopen Network -> Driver -> simulator device before
    // reusing its Point row in the Page Builder selection flow.
    await expand("Modbus TCP Network");
    await expand("Modbus TCP C Worker");
    await expand("AVIC Modbus Simulator");
    await pointRow.waitFor({ state: "visible" });

    // End-user page presentation is a first-class Workbench view.
    await page.locator('[data-menu="view"]').click();
    await page.locator(".menu-popup:not([hidden]) .menu-command").filter({ hasText: /Редактор и публикация страниц|Page Editor & Presentation Runtime/ }).click();
    await expectText(page.locator("#detail-content"), /Страницы конечного пользователя|End-user pages/);
    await expectText(page.locator("#detail-content"), /Просмотр пользователя|End-user view/);
    await expectText(page.locator("#detail-content"), /Новая страница|New page/);
    await page.locator("#detail-content .presentation-actions button").filter({ hasText: /Значение точки|Point value/ }).click();
    await expectText(page.locator("#detail-content"), /Выберите точку в Navigator|Select a point in Navigator/);
    // Opening a separate Workbench view must not make a previously loaded
    // Station branch inaccessible. Reconcile the full path idempotently before
    // binding the selected point by its canonical node ID.
    for (const label of [
      "Applications",
      "Simulation App",
      "Modbus Simulator Station",
      "Networks",
      "Modbus TCP Network",
      "Modbus TCP C Worker",
      "AVIC Modbus Simulator",
    ]) {
      await expand(label);
    }
    await pointRow.waitFor({ state: "visible" });
    await pointRow.click();
    await expectText(page.locator("#detail-content"), /Supply Air Temperature/);
    await expectText(page.locator("#detail-content"), /point\/sim-app\/sim-station\/modbus\.holding\.40001/);
    await expectText(page.locator("#detail-content"), /Rust Point ID:\s+modbus\.holding\.40001/);
    await page.locator("#detail-content .presentation-actions button").filter({ hasText: /Просмотр пользователя|End-user view/ }).click();
    await expectText(page.locator("#detail-content"), /Нет опубликованной страницы|No published page is available/);
    assert.equal(await page.locator("#detail-content .presentation-actions button").filter({ hasText: /Опубликовать|Publish/ }).isDisabled(), true,
      "Publish must remain disabled until the Rust page store, RBAC and Published Runtime are connected.");
    assert.doesNotMatch(await page.locator("#detail-content").innerText(), /18\.6 °C|1 284 kWh|DEMO|demo\.operator/,
      "The end-user page must not display fabricated equipment values or demo identities.");

    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
    await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
    if (simulatorExitCode === null) {
      simulator.kill("SIGTERM");
      await new Promise(resolve => simulator.once("exit", resolve));
    }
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
