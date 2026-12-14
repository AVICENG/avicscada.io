/* Property Inspector renderer. Receives its host explicitly; no global app state. */
import { getWorkbenchLanguage } from "./shell.js";
export function renderInspector(host, node, actions = {}) {
  host.replaceChildren();
  const dl = document.createElement("dl");
  dl.className = "meta-grid";
  const entries = [
    ["Name", node.display_name],
    ["Type", node.kind],
    ["Node ID", node.node_id],
    ["Parent", node.parent_id],
    ["Revision", node.object_revision],
    ["State", node.config_state],
    ["Device origin", node.device_origin],
    ["Niagara component types", Array.isArray(node.niagara_component_type_ids) && node.niagara_component_type_ids.length
      ? node.niagara_component_type_ids.join(", ")
      : node.niagara_component_type_id]
  ];
  for (const [key, value] of entries) {
    const term = document.createElement("dt");
    term.textContent = key;
    const description = document.createElement("dd");
    description.textContent = value === null || value === undefined ? "—" : String(value);
    dl.append(term, description);
  }
  host.append(dl);

  if (Array.isArray(node.avic_manager_ids) && node.avic_manager_ids.length > 0) {
    const english = getWorkbenchLanguage() === "en";
    const section = document.createElement("section");
    section.className = "inspector-section";
    const heading = document.createElement("h3");
    heading.textContent = english ? "AVIC Rust managers" : "Менеджеры AVIC на Rust";
    section.append(heading);
    const note = document.createElement("p");
    note.className = "inspector-note";
    note.textContent = english
      ? "Native AVIC manager contracts resolved for this component type; this registry does not imply that every operation is implemented."
      : "Собственные Rust-контракты менеджеров AVIC для данного типа объекта; регистрация не означает, что все операции уже реализованы.";
    section.append(note);
    const list = document.createElement("ul");
    for (const managerId of node.avic_manager_ids) {
      const item = document.createElement("li");
      item.textContent = managerId;
      list.append(item);
    }
    section.append(list);
    host.append(section);
  }

  const managerOperations = Array.isArray(node.avic_manager_operations)
    ? node.avic_manager_operations : [];
  if (managerOperations.length > 0) {
    const english = getWorkbenchLanguage() === "en";
    const section = document.createElement("section");
    section.className = "inspector-section";
    const heading = document.createElement("h3");
    heading.textContent = english ? "Available AVIC manager operations" : "Доступные операции менеджеров AVIC";
    section.append(heading);
    const list = document.createElement("ul");
    for (const operation of managerOperations) {
      const item = document.createElement("li");
      item.textContent = operation;
      list.append(item);
    }
    section.append(list);
    if (node.kind === "driver" && /\/networks\/network\/[^/]+\/driver\/[^/]+$/.test(node.node_id)
      && managerOperations.includes("discover") && typeof actions.onDiscover === "function") {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "discovery-action";
      button.textContent = english ? "Discover devices" : "Обнаружить устройства";
      button.addEventListener("click", async () => {
        button.disabled = true;
        try {
          await actions.onDiscover();
        } catch (error) {
          const note = document.createElement("p");
          note.className = "inspector-note";
          note.textContent = (english ? "Discovery failed: " : "Ошибка Discovery: ") + error.message;
          section.append(note);
        } finally {
          button.disabled = false;
        }
      });
      section.append(button);
    }
    host.append(section);
  }

  if (Array.isArray(node.niagara_extensions) && node.niagara_extensions.length > 0) {
    const english = getWorkbenchLanguage() === "en";
    const section = document.createElement("section");
    section.className = "inspector-section";
    const heading = document.createElement("h3");
    heading.textContent = english ? "Niagara manager registrations" : "Регистрации менеджеров Niagara";
    section.append(heading);
    const note = document.createElement("p");
    note.className = "inspector-note";
    note.textContent = english
      ? "XML-verified type registrations. These are manager registration records, not implemented AVIC actions or authorization grants."
      : "Подтверждённые XML-привязки типов. Это сведения о регистрации менеджеров, не готовые AVIC-действия и не разрешения.";
    section.append(note);
    const list = document.createElement("ul");
    for (const extension of node.niagara_extensions) {
      const item = document.createElement("li");
      const title = document.createElement("strong");
      title.textContent = extension.manager_name;
      const details = document.createElement("span");
      const version = extension.module_version ? " · " + extension.module_version : "";
      const permission = extension.required_permissions
        ? (english ? " · Niagara permission " : " · право Niagara ") + extension.required_permissions
        : "";
      details.textContent = extension.module_id + version + permission;
      item.append(title, document.createTextNode(" — "), details);
      if (extension.source_path) {
        const source = document.createElement("small");
        source.textContent = extension.source_path;
        item.append(document.createElement("br"), source);
      }
      list.append(item);
    }
    section.append(list);
    host.append(section);
  }
}
