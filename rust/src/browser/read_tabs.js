const [documentId, workspaceId, folder, elementIcon] = arguments;
const path = location.pathname.split("/");
if (path[1] !== "documents" || path[2] !== documentId || path[3] !== "w" || path[4] !== workspaceId) {
  return "Onshape opened a different document or workspace";
}

const bar = document.querySelector(".os-tab-bar-content");
const list = bar?.querySelector(".os-tab-bar-tablist");
if (!list) return null;

const root = bar.classList.contains("is-on-root");
const current = [...bar.querySelectorAll(".os-tab-bar-breadcrumb")].at(-1);
if (folder === "" && !root) return null;
if (folder && (root || current?.getAttribute("data-bs-original-title") !== folder.name)) {
  return null;
}

// Horizontal overflow clips the tab strip while leaving the rows in the DOM.
const tabs = [...list.querySelectorAll("tab-list-item.os-tab-bar-tab:not(.hidden)")];
const elements = [];
const folders = [];
for (const tab of tabs) {
  const { id, iconSrc } = tab.dataset;
  if (folder?.id === id) return null;
  const isFolder = tab.classList.contains("os-tab-bar-tab-group");
  if (!isFolder && !iconSrc) return null;
  if (!isFolder && elementIcon && iconSrc !== elementIcon) continue;
  const name = tab.querySelector('[data-automation="tab-name"]')?.textContent.trim();
  if (!id || !name) return null;
  (isFolder ? folders : elements).push({ id, name, icon: iconSrc || "" });
}
return { root, elements, folders };
