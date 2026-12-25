// Lists the features, instances and mates of the open tab, with its folders unfolded.
// Long lists only draw the rows in view, so this scrolls through them.
const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));
// Mate connectors of a part only show while its instance is unfolded, so they are left out.
const skipped = ["ns-rollbackbar-holder", "is-part-studio-mate-connector"];
const drawn = () => [...box.querySelectorAll(".os-list-item")].filter((row) =>
  row.classList.contains("ns-user-feature") && !skipped.some((name) => row.classList.contains(name)));
const id = (row) => row.getAttribute("feature-id") || row.getAttribute("data-id");
const icons = (row) => [...row.querySelectorAll("use")].flatMap((use) => {
  const icon = use.getAttribute("href") || use.getAttribute("xlink:href");
  return icon ? [icon] : [];
});
const isFolder = (row) => row.classList.contains("is-folder") || icons(row).includes("#svg-icon-folder");

const walk = async (visit) => {
  box.scrollTop = 0;
  while (true) {
    await pause(120);
    await visit();
    if (box.scrollTop + box.clientHeight >= box.scrollHeight - 2) return;
    box.scrollTop += box.clientHeight * 0.8;
  }
};

const unfolded = new Set();
const unfold = async () => {
  while (true) {
    const folder = drawn().find((row) =>
      isFolder(row) && !unfolded.has(id(row)) && !row.querySelector(".node-expander .expanded"));
    if (!folder) return;
    unfolded.add(id(folder));
    const press = new MouseEvent("mousedown", { bubbles: true, button: 0 });
    folder.querySelector(".node-expander")?.dispatchEvent(press);
    await pause(150);
  }
};

const kind = (row) => {
  if (row.classList.contains("is-mate-item")) return "mate";
  if (row.getAttribute("data-id") === "rootMateItem") return "mates";
  if (row.classList.contains("is-instance")) return "instance";
  return document.querySelector(".os-list-item.is-instance") ? "other" : "feature";
};

// What Onshape calls the type of a feature. Mates only show it as their icon.
const type = (row) => {
  if (!row.classList.contains("is-mate-item")) return row.getAttribute("feature-type") || "";
  const states = ["leaf", "collapsed", "expanded", "folder"];
  const names = icons(row).map((icon) => icon.replace("#svg-icon-", ""));
  return names.find((name) => !states.includes(name) && !name.includes("error")) || "";
};

return (async () => {
  await walk(unfold);
  const rows = new Map();
  await walk(async () => {
    for (const row of drawn()) {
      const indent = row.querySelector(".node-indent")?.style.width;
      if (!indent || !id(row)) continue; // the assembly itself has no indent
      rows.set(id(row), {
        id: id(row),
        name: row.querySelector(".os-list-item-name")?.innerText.trim() ?? row.innerText.trim(),
        kind: kind(row),
        type: isFolder(row) ? "" : type(row),
        folder: isFolder(row),
        depth: parseFloat(indent),
        top: row.getBoundingClientRect().top + box.scrollTop,
        suppressed: row.classList.contains("suppressed"),
        broken: row.classList.contains("ns-list-item-error")
          || icons(row).some((icon) => icon.includes("error")),
      });
    }
  });
  return [...rows.values()].sort((a, b) => a.top - b.top);
})();
