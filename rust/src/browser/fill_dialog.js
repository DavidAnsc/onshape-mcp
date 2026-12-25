// Sets parameters of the open feature dialog, and returns null or what went wrong. A value that
// is true or false is for a box to tick, and a text is typed, or chosen from a list.
const [values] = arguments;
const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));
const until = async (find) => {
  for (let tries = 0; tries < 40; tries += 1) {
    const found = find();
    if (found) return found;
    await pause(100);
  }
  return null;
};
const shown = (item) => item.getClientRects().length;

return (async () => {
  for (const [id, value] of values) {
    // Some only appear once the one before them is set.
    const parameter = await until(() =>
      [...document.querySelectorAll(`#feature-dialog [data-parameter-id=${id}]`)].find(shown));
    if (!parameter) return `Onshape's dialog has no ${id}`;
    if (typeof value === "boolean") {
      const box = parameter.querySelector("input.os-param-checkbox-input");
      if (box.checked !== value) box.click();
      if (!await until(() => box.checked === value)) return `${id} couldn't be changed`;
    } else if (parameter.querySelector("input.os-param-number")) {
      const box = parameter.querySelector("input.os-param-number");
      box.focus();
      await pause(100);
      box.select();
      document.execCommand("insertText", false, value);
      if (box.value !== value) return `${id} couldn't be typed`;
      box.blur();
      await pause(400);
      if (parameter.querySelector(".os-invalid-textbox")) return `Onshape refused ${value} for ${id}`;
    } else {
      parameter.querySelector(".osx-select-toggle").click();
      const option = await until(() => [...document.querySelectorAll("[id^=osx-select-choices-row]")]
        .find((row) => shown(row) && row.innerText.trim() === value));
      if (!option) return `Onshape's ${id} has no '${value}'`;
      (option.querySelector("a, span") || option).click();
      if (!await until(() => parameter.innerText.includes(value))) return `${id} couldn't be changed`;
    }
    await pause(200);
  }
  return null;
})();
