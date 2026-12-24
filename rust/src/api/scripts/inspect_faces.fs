function(context is Context, queries) {
  const bodies = qConstructionFilter(qSketchFilter(
      qBodyType(qEverything(EntityType.BODY), [BodyType.SOLID, BodyType.SHEET]),
      SketchObject.NO), ConstructionObject.NO);
  for (var body in evaluateQuery(context, bodies)) {
    if (transientQueriesToStrings(body) != SELECTED_PART_ID)
      continue;
    var faces = {};
    for (var face in evaluateQuery(context, qOwnedByBody(body, EntityType.FACE))) {
      const id = transientQueriesToStrings(face);
      var entry = {"kind": "unavailable"};
      try silent {
        const surface = evSurfaceDefinition(context, {"face": face,
            "returnBSplinesAsOther": true});
        entry = {"kind": toString(surface.surfaceType)};
        if (surface is Plane) {
          const o = surface.origin;
          const n = surface.normal;
          entry = {"kind": "PLANE", "origin": [o[0] / meter, o[1] / meter, o[2] / meter],
              "direction": [n[0], n[1], n[2]]};
        } else if (surface is Cylinder) {
          const o = surface.coordSystem.origin;
          const z = surface.coordSystem.zAxis;
          entry = {"kind": "CYLINDER", "origin": [o[0] / meter, o[1] / meter, o[2] / meter],
              "direction": [z[0], z[1], z[2]], "radius": surface.radius / meter};
        }
      }
      faces[id] = entry;
    }
    return {"found": true, "faces": faces};
  }
  return {"found": false};
}
