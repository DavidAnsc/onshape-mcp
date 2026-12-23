function(context is Context, queries) {
    var boxes = {};
    for (var body in evaluateQuery(context, qEverything(EntityType.BODY))) {
        try silent {
            var bounds = evBox3d(context, {"topology": body, "tight": true});
            boxes[transientQueriesToStrings(body)] = [
                bounds.minCorner[0] / meter, bounds.minCorner[1] / meter, bounds.minCorner[2] / meter,
                bounds.maxCorner[0] / meter, bounds.maxCorner[1] / meter, bounds.maxCorner[2] / meter
            ];
        }
    }
    return boxes;
}
