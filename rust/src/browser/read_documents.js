// Lists the documents of a view, such as "Owned by me", in the order of the page.
const [view, most] = arguments;
const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));
const views = [...document.querySelectorAll(".document-filter-item")];
const wanted = views.find((item) => item.innerText.trim() === view);
if (!wanted) return `Onshape's page has no "${view}" list`;

return (async () => {
  if (!wanted.classList.contains("selected")) {
    // The page replaces its table for every view.
    wanted.click();
    return null;
  }
  const table = document.querySelector("[aria-rowcount]");
  const scroller = table?.querySelector(".ag-body-viewport");
  const count = () => Number(table.getAttribute("aria-rowcount")) - 1; // without the headings
  if (!scroller || count() < 0) return null;
  if (count() === 0) return table.querySelector(".ag-overlay")?.innerText.trim() ? [] : null;

  const rows = new Map();
  scroller.scrollTop = 0;
  while (true) {
    await pause(120);
    for (const part of table.querySelectorAll(".ag-row[row-id]")) {
      const id = part.getAttribute("row-id");
      const row = rows.get(id) || { id, index: Number(part.getAttribute("row-index")) };
      const link = part.querySelector("[col-id=name] a[href^='/documents/']");
      if (link) {
        row.name = link.textContent.trim();
        row.workspace = link.getAttribute("href").match(/\/w\/(\w+)/)?.[1] || "";
      }
      for (const column of ["modifiedAt", "modifiedBy"]) {
        const cell = part.querySelector(`[col-id=${column}]`);
        if (cell) row[column] = cell.innerText.trim();
      }
      rows.set(id, row);
    }
    if (rows.size >= Math.min(most, count())) break;
    const previous = scroller.scrollTop;
    scroller.scrollTop += Math.max(1, scroller.clientHeight * 0.8);
    if (scroller.scrollTop <= previous) return null;
  }
  const found = [...rows.values()].sort((a, b) => a.index - b.index).slice(0, most);
  return found.every((row) => row.name && row.modifiedAt) ? found : null;
})();
