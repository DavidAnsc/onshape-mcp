// Turns sending and drawing 3D models into nothing. Folders don't need the picture, and it takes
// most of the time and much of the memory without a graphics card.
for (const context of [self.WebGLRenderingContext, self.WebGL2RenderingContext]) {
  if (!context) continue;
  const functions = context.prototype;
  for (const name of [
    "drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced",
    "drawRangeElements", "bufferSubData", "texSubImage2D",
  ]) {
    if (functions[name]) functions[name] = function () {};
  }
  const bufferData = functions.bufferData;
  functions.bufferData = function (target, data, usage) {
    return bufferData.call(this, target, 4, usage);
  };
}
