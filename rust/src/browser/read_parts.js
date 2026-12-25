const list = document.querySelector("#part-list");
if (!list?.clientHeight) return null;

const nextFrame = () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

return (async () => {
  const original = list.scrollTop;
  const found = new Map();
  const counts = new Map();
  try {
    list.scrollTop = 0;
    while (true) {
      await nextFrame();
      for (const row of list.querySelectorAll(".os-parts-heading-item[data-id]")) {
        const count = row.querySelector(".os-part-list-name")?.textContent.match(/\((\d+)\)\s*$/)?.[1];
        if (count == null) return null;
        counts.set(row.dataset.id, Number(count));
      }
      for (const row of list.querySelectorAll(".os-list-item[data-id]:not(.os-parts-heading-item)")) {
        const name = row.querySelector(".os-part-list-name")?.textContent.trim();
        if (name && row.dataset.id) found.set(row.dataset.id, {name, partId: row.dataset.id});
      }
      const previous = list.scrollTop;
      list.scrollTop += Math.max(1, Math.floor(list.clientHeight * 0.8));
      if (list.scrollTop <= previous) break;
    }
  } finally {
    list.scrollTop = original;
  }

  if (counts.size === 0) return null;
  const expected = [...counts.values()].reduce((total, count) => total + count, 0);
  if (found.size !== expected) {
    return "Onshape did not expose every part named by the Parts list. This lookup requires an expanded Parts list or API access.";
  }
  return [...found.values()];
})();
