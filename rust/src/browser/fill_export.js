// Fills in the export dialog. The dialog loads its last settings late and replaces what was
// entered, so this returns true once everything has stayed right for a while, and null until then.
const [name, format, hidden] = arguments;
const shown = (selector, inside) => [...inside.querySelectorAll(selector)]
  .filter((item) => item.getClientRects().length);
const [dialog] = shown(".export-dialog", document);
if (!dialog || !dialog.querySelector("#export-format-dropdown")?.options.length) return null;

let ready = true;
const enter = (item, value) => {
  if (item.value === value) return;
  ready = false;
  item.value = value;
  for (const type of ["input", "change"]) item.dispatchEvent(new Event(type, { bubbles: true }));
};
const tick = (id, wanted) => {
  for (const box of shown(id, dialog)) {
    if (box.checked === wanted) continue;
    ready = false;
    box.click();
  }
};

const choices = [
  ["#export-format-dropdown", format],
  ["select[ng-model=exportResolution]", "Fine"],
  ["select[ng-model=exportMode]", "Binary"],
  ["select[ng-model='currentUnits.length']", "Millimeter"],
  ["#export-options-dropdown", "Download"],
];
for (const [selector, text] of choices) {
  for (const list of shown(selector, dialog)) {
    const option = [...list.options].find((option) => option.text.trim() === text);
    if (!option) return { problem: `Onshape's export has no '${text}' here` };
    enter(list, option.value);
  }
}
tick("#axis-checkbox", false);
tick("#compression-checkbox", false);
tick("[ng-model='download.shouldExportPartsAsIndividualFiles']", false);
tick("#export-hidden-entities-checkbox", hidden);
for (const box of shown("#export-filename-input", dialog)) enter(box, name);
if (!ready || self.exportDialog !== dialog) {
  self.exportDialog = dialog;
  self.exportReady = Date.now();
}
return Date.now() - self.exportReady > 2000 || null;
