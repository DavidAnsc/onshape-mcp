function(context is Context, queries) {
    var parts = {};
    for (var body in evaluateQuery(context, qBodyType(qEverything(EntityType.BODY),
            BodyType.SOLID))) {
        var faces = [];
        for (var face in evaluateQuery(context, qOwnedByBody(body, EntityType.FACE))) {
            try silent {
                const surface = evSurfaceDefinition(context, {"face": face});
                if (surface.surfaceType == SurfaceType.CYLINDER) {
                    const o = surface.coordSystem.origin;
                    const z = surface.coordSystem.zAxis;
                    const r = surface.radius;
                    // Measured along the cylinder's own axis, so that slanted ones are right too
                    const b = evBox3d(context,
                            {"topology": face, "tight": true, "cSys": surface.coordSystem});
                    const extent = b.maxCorner - b.minCorner;
                    const middle = evFaceTangentPlane(context,
                            {"face": face, "parameter": vector(0.5, 0.5)});
                    faces = append(faces, {"id": transientQueriesToStrings(face),
                            "radius": r / meter,
                            "origin": [o[0] / meter, o[1] / meter, o[2] / meter],
                            "axis": [z[0], z[1], z[2]],
                            "from": b.minCorner[2] / meter, "to": b.maxCorner[2] / meter,
                            "round": extent[0] > 1.98 * r && extent[1] > 1.98 * r,
                            "concave": dot(middle.normal, middle.origin - o) < 0 * meter});
                }
            }
        }
        parts[transientQueriesToStrings(body)] = faces;
    }
    return parts;
}
