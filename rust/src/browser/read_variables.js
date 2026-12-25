const [documentId, workspaceId, elementId] = arguments;
const path = location.pathname.split("/");
if (path[1] !== "documents" || path[2] !== documentId || path[3] !== "w" || path[4] !== workspaceId ||
    path[5] !== "e" || path[6] !== elementId) {
  return "Onshape opened a different Variable Studio";
}

const root = document.querySelector(".variable-studio-container");
const tables = [...(root?.querySelectorAll("os-table") || [])];
if (tables.length === 0) return null;
if (tables.length !== 1) return "The Variable Studio shows multiple tables. This lookup requires the API.";

const table = tables[0];
const columns = [...table.querySelectorAll(".os-th")].map((cell) => cell.textContent.trim());
const nameIndex = columns.indexOf("Name");
const valueIndex = columns.indexOf("Value");
const descriptionIndex = columns.indexOf("Description");
if ([nameIndex, valueIndex, descriptionIndex].includes(-1)) return null;
const body = table.querySelector(".os-tbody");
if (!body) return null;

const result = [];
for (const row of body.querySelectorAll(":scope > .os-tr[data-id]")) {
  const name = row.children[nameIndex]?.querySelector("input.os-param-text")?.value;
  // The box shows the rounded result of a formula, and the tooltip has the formula.
  const cell = row.children[valueIndex];
  const formula = cell?.querySelector(".os-td")?.getAttribute("data-bs-original-title");
  const expression = formula || cell?.querySelector("input.os-param-number, input.os-param-text, textarea")?.value;
  const description = row.children[descriptionIndex]?.querySelector("input.os-param-text, textarea")?.value;
  if (!name || expression == null || description == null) {
    return "Onshape did not expose the expression and description for every variable. This lookup requires the API.";
  }
  result.push({ name, expression, description });
}
return result;
