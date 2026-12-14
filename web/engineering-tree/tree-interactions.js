// Navigator context-menu and clipboard behavior. Selection and tree mutations are injected by tree.js.
import { getWorkbenchLanguage } from "./shell.js";
export function createTreeContextMenu({
  getElement,
  state,
  nodePath,
  selectNode,
  toggleNode,
  setStatus,
  discoverDriver
}) {
  function hideContextMenu() {
    const menu = getElement("tree-context-menu");
    menu.hidden = true;
    menu.replaceChildren();
  }

  async function copyText(value) {
    try {
      await navigator.clipboard.writeText(value);
      setStatus("Скопировано в буфер обмена");
    } catch (_) {
      const field = document.createElement("textarea");
      field.value = value;
      field.style.position = "fixed";
      field.style.opacity = "0";
      document.body.append(field);
      field.select();
      const copied = document.execCommand("copy");
      field.remove();
      setStatus(copied ? "Скопировано в буфер обмена" : "Браузер запретил копирование");
    }
  }

  function showContextMenu(node, row, x, y) {
    const menu = getElement("tree-context-menu");
    menu.replaceChildren();
    const english = getWorkbenchLanguage() === "en";
    const addAction = (label, run) => {
      const button = document.createElement("button");
      button.type = "button";
      button.setAttribute("role", "menuitem");
      button.textContent = label;
      button.addEventListener("click", async () => {
        hideContextMenu();
        await run();
      });
      menu.append(button);
    };

    addAction(english ? "Open Property Sheet" : "Открыть Property Sheet", () => selectNode(node, row));
    const managerOperations = Array.isArray(node.avic_manager_operations)
      ? node.avic_manager_operations : [];
    if (managerOperations.includes("discover")
      && /\/networks\/network\/[^/]+\/driver\/[^/]+$/.test(node.node_id)) {
      addAction(
        english ? "Discover Devices" : "Обнаружить устройства",
        async () => {
          selectNode(node, row);
          try {
            setStatus(english ? "Discovery running through Rust Manager → Supervisor → C Worker…" : "Discovery: Rust Manager → Supervisor → C Worker…");
            await discoverDriver(node);
          } catch (error) {
            setStatus((english ? "Discovery failed: " : "Ошибка Discovery: ") + error.message);
          }
        }
      );
    }
    const managerCount = Array.isArray(node.niagara_extensions) ? node.niagara_extensions.length : 0;
    if (managerCount > 0) {
      addAction(
        english ? `Niagara manager registrations (${managerCount})` : `Менеджеры Niagara (${managerCount})`,
        () => {
          selectNode(node, row);
          requestAnimationFrame(() => {
            document.getElementById("niagara-manager-registrations")?.scrollIntoView({ block: "nearest", behavior: "smooth" });
          });
        }
      );
    }
    const avicManagers = Array.isArray(node.avic_manager_ids) ? node.avic_manager_ids : [];
    if (avicManagers.length > 0) {
      addAction(
        english ? `AVIC Rust managers (${avicManagers.length})` : `Менеджеры AVIC на Rust (${avicManagers.length})`,
        () => {
          selectNode(node, row);
          setStatus((english ? "AVIC Rust managers: " : "Менеджеры AVIC на Rust: ") + avicManagers.join(", "));
        }
      );
    }
    if (node.has_children) {
      addAction(
        state.expanded.has(node.node_id)
          ? (english ? "Collapse" : "Свернуть")
          : (english ? "Expand" : "Раскрыть"),
        () => toggleNode(node, row.parentElement, row, row.querySelector(".twisty"))
      );
    }
    const separator = document.createElement("div");
    separator.className = "menu-separator";
    menu.append(separator);
    addAction(english ? "Copy Node ID" : "Копировать Node ID", () => copyText(node.node_id));
    addAction(english ? "Copy Object Path" : "Копировать путь объекта", () => copyText(nodePath(node, state.nodes)));

    menu.hidden = false;
    const bounds = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(6, Math.min(x || 8, window.innerWidth - bounds.width - 6))}px`;
    menu.style.top = `${Math.max(6, Math.min(y || 8, window.innerHeight - bounds.height - 6))}px`;
    menu.querySelector("button")?.focus();
  }

  return { hideContextMenu, showContextMenu };
}
