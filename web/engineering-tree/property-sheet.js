import { getWorkbenchLanguage } from "./shell.js";
// Property Sheet presentation boundary. Data and asynchronous actions remain owned by tree.js.
export function createPropertySheetRenderer({
  state,
  getElement,
  iconFor,
  labelFor,
  stationKey,
  loadDriverInterface,
  renderDiscoveryObservation
}) {
  function addMeta(container, entries) {
    const dl = document.createElement("dl");
    dl.className = "meta-grid";
    for (const [key, value] of entries) {
      const dt = document.createElement("dt");
      dt.textContent = key;
      const dd = document.createElement("dd");
      dd.textContent = value === null || value === undefined ? "—" : String(value);
      dl.append(dt, dd);
    }
    container.append(dl);
  }

  function renderRuntime(host, snapshot) {
    const title = document.createElement("h3");
    title.className = "section-title";
    title.textContent = "Live Runtime Overlay";
    host.append(title);
    const info = document.createElement("p");
    info.className = "notice";
    info.textContent = `State: ${snapshot.runtime_state} · Generation: ${snapshot.generation ?? "—"} · Config revision: ${snapshot.application_revision}/${snapshot.station_revision}`;
    host.append(info);
    const table = document.createElement("table");
    table.className = "runtime-table";
    const thead = document.createElement("thead");
    const tr = document.createElement("tr");
    for (const text of ["Point ID", "Value", "Quality", "Sequence"]) {
      const th = document.createElement("th");
      th.textContent = text;
      tr.append(th);
    }
    thead.append(tr);
    table.append(thead);
    const tbody = document.createElement("tbody");
    for (const point of snapshot.points || []) {
      const row = document.createElement("tr");
      const id = document.createElement("td");
      id.textContent = point.point_id;
      const value = document.createElement("td");
      value.textContent = point.value?.value === null || point.value?.value === undefined
        ? "—"
        : String(point.value.value);
      const quality = document.createElement("td");
      const badge = document.createElement("span");
      badge.className = `quality ${point.value?.quality || ""}`;
      badge.textContent = point.value?.quality || "no sample";
      quality.append(badge);
      const seq = document.createElement("td");
      seq.textContent = point.value?.sequence === undefined ? "—" : String(point.value.sequence);
      row.append(id, value, quality, seq);
      tbody.append(row);
    }
    table.append(tbody);
    host.append(table);
  }

  function renderNodeDetails(node) {
    const host = getElement("detail-content");
    host.replaceChildren();
    const heading = document.createElement("div");
    heading.className = "object-heading";
    const icon = document.createElement("span");
    icon.className = "object-icon";
    icon.textContent = iconFor(node.kind);
    const titles = document.createElement("div");
    const h = document.createElement("h2");
    h.textContent = node.display_name;
    const p = document.createElement("p");
    p.textContent = labelFor(node.kind);
    titles.append(h, p);
    heading.append(icon, titles);
    host.append(heading);
    addMeta(host, [
      ["Node ID", node.node_id],
      ["Parent ID", node.parent_id],
      ["Kind", node.kind],
      ["Object revision", node.object_revision],
      ["Project revision", node.project_revision],
      ["Configuration", node.config_state],
      ["Device origin", node.device_origin],
      ["Capabilities", (node.capabilities || []).join(", ")]
    ]);

    // Source-declared Niagara manager candidates are metadata, not executable AVIC commands.
    const managers = Array.isArray(node.niagara_extensions) ? node.niagara_extensions : [];
    if (managers.length > 0) {
      const section = document.createElement("section");
      section.className = "inspector-section manager-registration-section";
      section.id = "niagara-manager-registrations";
      const title = document.createElement("h3");
      title.className = "section-title";
      title.textContent = getWorkbenchLanguage() === "en" ? "Niagara Manager Registrations" : "Регистрации менеджеров Niagara";
      section.append(title);
      const note = document.createElement("p");
      note.className = "notice";
      note.textContent = getWorkbenchLanguage() === "en"
        ? "Source-declared candidates for this exact component type. Execution requires an AVIC command adapter, RBAC decision and audit record."
        : "Регистрации для точного типа компонента. Для выполнения нужны адаптер команд AVIC, проверка RBAC и запись аудита.";
      section.append(note);
      const table = document.createElement("table");
      table.className = "runtime-table";
      const head = document.createElement("thead");
      const header = document.createElement("tr");
      const labels = getWorkbenchLanguage() === "en"
        ? ["Manager", "Module", "Class / source", "Niagara permission"]
        : ["Менеджер", "Модуль", "Класс / источник", "Право Niagara"];
      for (const label of labels) {
        const th = document.createElement("th");
        th.textContent = label;
        header.append(th);
      }
      head.append(header);
      table.append(head);
      const body = document.createElement("tbody");
      for (const manager of managers) {
        const row = document.createElement("tr");
        const values = [
          manager.manager_name,
          [manager.module_id, manager.module_version].filter(Boolean).join(" · "),
          [manager.class_name, manager.source_path].filter(Boolean).join(" · "),
          manager.required_permissions || "—"
        ];
        for (const value of values) {
          const cell = document.createElement("td");
          cell.textContent = value || "—";
          row.append(cell);
        }
        body.append(row);
      }
      table.append(body);
      section.append(table);
      host.append(section);
    }
    if (node.kind === "station") {
      const key = stationKey(node.node_id);
      const cached = key ? state.runtimeByStation.get(key) : null;
      if (cached) renderRuntime(host, cached);
      else {
        const note = document.createElement("p");
        note.className = "notice";
        note.textContent = "Runtime ещё не запрошен. Нажмите «Обновить Runtime». Для чтения необходимы engineering.tree.read и engineering.runtime.read.";
        host.append(note);
      }
    }
    if (node.kind === "driver_instance") {
      const title = document.createElement("h3");
      title.className = "section-title";
      title.textContent = "Driver Interface";
      host.append(title);
      const note = document.createElement("p");
      note.className = "notice";
      note.textContent = "Загрузка канонической конфигурации драйвера из Rust Engineering API…";
      host.append(note);
      loadDriverInterface(node, host, note);
    }
    if (node.kind === "network") {
      const title = document.createElement("h3");
      title.className = "section-title";
      title.textContent = "Network Interface";
      host.append(title);
      const note = document.createElement("p");
      note.className = "notice";
      note.textContent = "Драйверы и устройства отображаются только если они сохранены в Station-модели. Параметры транспорта и состояние канала показываются после подключения соответствующего Rust API.";
      host.append(note);
    }
    if (node.kind === "discovery_observation") renderDiscoveryObservation(node, host);
    if (node.kind === "point") {
      const match = node.node_id.match(/^point\/([^/]+)\/([^/]+)\/(.+)$/);
      if (match) addMeta(host, [["Rust Point ID", match[3]]]);
      const runtime = match ? state.runtimeByStation.get(`${match[1]}::${match[2]}`) : null;
      const entry = runtime?.points?.find(point => point.point_id === match[3]);
      const note = document.createElement("p");
      note.className = "notice";
      if (entry?.value) {
        note.textContent = `Runtime: ${entry.value.value ?? "нет значения"} · Quality: ${entry.value.quality} · Generation: ${entry.value.generation} · Sequence: ${entry.value.sequence}`;
      } else {
        note.textContent = "Live snapshot отсутствует или ещё не запрошен. Выберите родительскую Station и обновите Runtime.";
      }
      host.append(note);
    }
  }

  return { renderNodeDetails };
}
