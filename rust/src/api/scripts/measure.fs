function(context is Context, queries) {
    const limits = function(entity) {
        const b = evBox3d(context, {"topology": entity, "tight": true});
        return [b.minCorner[0] / meter, b.minCorner[1] / meter, b.minCorner[2] / meter,
                b.maxCorner[0] / meter, b.maxCorner[1] / meter, b.maxCorner[2] / meter];
    };
    // Solids and surfaces, but not the regions of sketches or construction planes
    const real = function(query) {
        return qConstructionFilter(qSketchFilter(
                qBodyType(query, [BodyType.SOLID, BodyType.SHEET]), SketchObject.NO),
                ConstructionObject.NO);
    };
    var bodies = {};
    for (var body in evaluateQuery(context, real(qEverything(EntityType.BODY)))) {
        var entry = {"faces": size(evaluateQuery(context, qOwnedByBody(body, EntityType.FACE)))};
        try silent { entry["volume"] = evVolume(context, {"entities": body}) / meter ^ 3; }
        try silent { entry["limits"] = limits(body); }
        bodies[transientQueriesToStrings(body)] = entry;
    }
    var created = {};
    for (var featureId in FEATURE_IDS) {
        var faces = [];
        const made = qCreatedBy(makeId(featureId), EntityType.FACE);
        for (var face in evaluateQuery(context, real(made))) {
            const owner = evaluateQuery(context, qOwnerBody(face))[0];
            var entry = {"id": transientQueriesToStrings(face),
                         "body": transientQueriesToStrings(owner)};
            try silent { entry["limits"] = limits(face); }
            try silent {
                const surface = evSurfaceDefinition(context, {"face": face});
                entry["kind"] = toString(surface.surfaceType);
                if (surface.surfaceType == SurfaceType.CYLINDER) {
                    const o = surface.coordSystem.origin;
                    const z = surface.coordSystem.zAxis;
                    const middle = evFaceTangentPlane(context,
                            {"face": face, "parameter": vector(0.5, 0.5)});
                    entry["radius"] = surface.radius / meter;
                    entry["origin"] = [o[0] / meter, o[1] / meter, o[2] / meter];
                    entry["axis"] = [z[0], z[1], z[2]];
                    entry["concave"] = dot(middle.normal, middle.origin - o) < 0 * meter;
                }
            }
            faces = append(faces, entry);
        }
        created[featureId] = faces;
    }
    return {"bodies": bodies, "created": created};
}
