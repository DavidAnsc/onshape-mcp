// Chooses what to insert into the assembly. Returns true once it did, null while the dialog isn't
// ready, or what is wrong.
const [elementId, part, isAssembly] = arguments;
const shown = (item) => item.getClientRects().length;
const dialog = [...document.querySelectorAll(".assembly-insert-dialog-wrapper")].find(shown);
if (!dialog) return null;

const tap = (item) => {
  for (const type of ["mousedown", "mouseup", "click"]) {
    item.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0, view: window }));
  }
};
const later = () => {
  self.insertSince ??= Date.now();
  if (Date.now() - self.insertSince < 15000) return null;
  self.insertSince = undefined;
  return "Onshape's insert dialog doesn't show it. It may be empty, or in another workspace";
};

const tab = [...dialog.querySelectorAll(".os-dialog-tab.insert-filter")]
  .find((tab) => tab.innerText.trim() === (isAssembly ? "Assemblies" : "Part Studios"));
if (!tab) return later();
if (self.insertTab !== dialog) {
  self.insertTab = dialog;
  tap(tab);
  return null;
}

const items = [...dialog.querySelectorAll(".select-item-dialog-item.parent-item")].filter(shown);
let found = items.filter((item) => item.querySelector("img")?.src.includes(`/e/${elementId}/`));
if (!found.length) {
  // A new tab has no picture yet.
  const name = document.querySelector(`.os-tab-bar-tab[data-id="${elementId}"] [data-automation=tab-name]`)
    ?.textContent.trim();
  found = items.filter((item) => item.dataset.bsOriginalTitle === name);
}
if (!found.length) return later();
if (found.length > 1) return "several tabs have this name, so rename one of them first";
self.insertSince = undefined;
if (part === null) {
  tap(found[0]);
  return true;
}
const group = found[0].closest(".select-item-parent-group");
const parts = [...group.querySelectorAll(".child-item")].filter(shown);
if (!parts.length) {
  if (self.insertOpened !== dialog) {
    self.insertOpened = dialog;
    tap(group.querySelector(".ns-select-item-dialog-item-expand-collapse"));
  }
  return later();
}
const same = parts.filter((item) => item.dataset.bsOriginalTitle === part);
if (same.length !== 1) return `the dialog has ${same.length} parts called '${part}'`;
tap(same[0]);
return true;
