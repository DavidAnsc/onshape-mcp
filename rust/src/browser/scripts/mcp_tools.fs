FeatureScript 3149;
import(path : "onshape/std/common.fs", version : "3149.0");
import(path : "onshape/std/boolean.fs", version : "3149.0");
import(path : "onshape/std/circularPattern.fs", version : "3149.0");
import(path : "onshape/std/extrude.fs", version : "3149.0");
import(path : "onshape/std/linearPattern.fs", version : "3149.0");
import(path : "onshape/std/mateConnector.fs", version : "3149.0");
import(path : "onshape/std/revolve.fs", version : "3149.0");
import(path : "onshape/std/thicken.fs", version : "3149.0");

// The tools of the Onshape MCP server. See "Custom features" in its README for how to install them.

function encode(value) returns string
{
    if (value is map)
    {
        var entries = [];
        for (var entry in value)
            entries = append(entries, "\"" ~ entry.key ~ "\":" ~ encode(entry.value));
        return "{" ~ join(entries, ",") ~ "}";
    }
    if (value is array)
    {
        var items = [];
        for (var item in value)
            items = append(items, encode(item));
        return "[" ~ join(items, ",") ~ "]";
    }
    // Only IDs, names of types and error messages, so what needs escaping can go
    if (value is string)
        return "\"" ~ replace(value, "[\"\\\\\n]", "'") ~ "\"";
    return value == undefined ? "null" : "" ~ value;
}

function meters(point is Vector) returns array
{
    return [point[0] / meter, point[1] / meter, point[2] / meter];
}

function limits(context is Context, entity is Query) returns array
{
    const bounds = evBox3d(context, { "topology" : entity, "tight" : true });
    return concatenateArrays([meters(bounds.minCorner), meters(bounds.maxCorner)]);
}

// Solids and surfaces, but not the regions of sketches or construction planes
function real(query is Query) returns Query
{
    return qConstructionFilter(qSketchFilter(qBodyType(query, [BodyType.SOLID, BodyType.SHEET]),
                SketchObject.NO), ConstructionObject.NO);
}

function describeSurface(context is Context, face is Query) returns map
{
    var entry = { "kind" : "OTHER" };
    try silent
    {
        const surface = evSurfaceDefinition(context, { "face" : face, "returnBSplinesAsOther" : true });
        entry.kind = toString(surface.surfaceType);
        if (surface is Plane)
        {
            entry.origin = meters(surface.origin);
            entry.normal = [surface.normal[0], surface.normal[1], surface.normal[2]];
        }
        else if (surface is Cylinder)
        {
            const origin = surface.coordSystem.origin;
            const axis = surface.coordSystem.zAxis;
            const middle = evFaceTangentPlane(context, { "face" : face, "parameter" : vector(0.5, 0.5) });
            entry.radius = surface.radius / meter;
            entry.origin = meters(origin);
            entry.axis = [axis[0], axis[1], axis[2]];
            entry.concave = dot(middle.normal, middle.origin - origin) < 0 * meter;
        }
    }
    return entry;
}

function describeEdge(context is Context, edge is Query) returns map
{
    const shape = readShape(context, edge);
    const ends = evEdgeTangentLines(context, { "edge" : edge, "parameters" : [0, 1] });
    var entry = { "id" : transientQueriesToStrings(edge), "kind" : shape.kind,
        "start" : meters(ends[0].origin), "end" : meters(ends[1].origin) };
    if (shape.radius != undefined)
    {
        entry.radius = shape.radius / meter;
        entry.center = meters(shape.center);
    }
    return entry;
}

function measureBodies(context is Context, withSurfaces is boolean, withEdges is boolean) returns map
{
    var bodies = {};
    for (var body in evaluateQuery(context, real(qEverything(EntityType.BODY))))
    {
        const faces = evaluateQuery(context, qOwnedByBody(body, EntityType.FACE));
        const solid = !isQueryEmpty(context, qBodyType(body, BodyType.SOLID));
        var entry = { "faces" : size(faces), "type" : solid ? "solid" : "sheet" };
        try silent { entry.volume = evVolume(context, { "entities" : body }) / meter ^ 3; }
        try silent { entry.limits = limits(context, body); }
        if (withSurfaces)
        {
            entry.surfaces = [];
            for (var face in faces)
                entry.surfaces = append(entry.surfaces, mergeMaps(describeSurface(context, face),
                            { "id" : transientQueriesToStrings(face) }));
        }
        if (withEdges)
        {
            entry.edges = [];
            for (var edge in evaluateQuery(context, qOwnedByBody(body, EntityType.EDGE)))
                entry.edges = append(entry.edges, describeEdge(context, edge));
        }
        bodies[transientQueriesToStrings(body)] = entry;
    }
    return bodies;
}

function measureCreated(context is Context, featureId is string) returns array
{
    var faces = [];
    for (var face in evaluateQuery(context, real(qCreatedBy(makeId(featureId), EntityType.FACE))))
    {
        var entry = describeSurface(context, face);
        entry.id = transientQueriesToStrings(face);
        entry.body = transientQueriesToStrings(evaluateQuery(context, qOwnerBody(face))[0]);
        try silent { entry.limits = limits(context, face); }
        faces = append(faces, entry);
    }
    return faces;
}

// Changes nothing. Its preview prints what the request asks for, and then it is cancelled.
annotation { "Feature Type Name" : "MCP probe",
        "Feature Type Description" : "Measures the model for the Onshape MCP server. Do not insert it yourself." }
export const mcpProbe = defineFeature(function(context is Context, id is Id, definition is map)
    precondition
    {
        annotation { "Name" : "Request", "Default" : "" }
        definition.request is string;
    }
    {
        if (definition.request == "")
            return;
        const request = parseJson(definition.request);
        var created = {};
        for (var featureId in request.features)
            created[featureId] = measureCreated(context, featureId);
        const result = { "bodies" : measureBodies(context, request.surfaces, request.edges == true), "created" : created };
        println("MCP<" ~ request.id ~ "|" ~ encode(result) ~ "|" ~ request.id ~ ">MCP");
    });

// Where an edge, face or body is, and what it is like
function readShape(context is Context, entity is Query) returns map
{
    const bounds = evBox3d(context, { "topology" : entity, "tight" : true });
    var shape = { "entityType" : EntityType.BODY, "kind" : "BODY", "middle" : (bounds.minCorner + bounds.maxCorner) / 2 };
    if (!isQueryEmpty(context, qEntityFilter(entity, EntityType.EDGE)))
    {
        const curve = evCurveDefinition(context, { "edge" : entity, "returnBSplinesAsOther" : true });
        shape.entityType = EntityType.EDGE;
        shape.kind = curve is Line ? "LINE" : (curve is Circle ? "CIRCLE" : "OTHER");
        if (curve is Line)
            shape.direction = curve.direction;
        if (curve is Circle)
        {
            shape.direction = curve.coordSystem.zAxis;
            shape.center = curve.coordSystem.origin;
            shape.radius = curve.radius;
        }
    }
    else if (!isQueryEmpty(context, qEntityFilter(entity, EntityType.FACE)))
    {
        const surface = evSurfaceDefinition(context, { "face" : entity, "returnBSplinesAsOther" : true });
        shape.entityType = EntityType.FACE;
        shape.kind = toString(surface.surfaceType);
        if (surface is Plane)
            shape.direction = surface.normal;
        if (surface is Cylinder)
            shape.direction = surface.coordSystem.zAxis;
    }
    return shape;
}

// Inside a pattern that reapplies features, this is the copy of the feature
function madeBy(context is Context, id is Id, feature is string) returns Id
{
    const near = (resize(id, size(id) - 1) as Id) + feature;
    return isQueryEmpty(context, qCreatedBy(near)) ? makeId(feature) : near;
}

// Everything like a shape that a feature made. Each entry says how far along the others it is, from 0 to 1.
function findSimilar(context is Context, made is Query, like is map) returns array
{
    var found = [];
    for (var entity in evaluateQuery(context, real(made)))
    {
        const shape = readShape(context, entity);
        if (shape.kind == like.kind && (like.direction == undefined ||
                    abs(dot(shape.direction, vector(like.direction))) > 0.99999))
            found = append(found, { "entity" : entity, "middle" : shape.middle, "at" : [0.5, 0.5, 0.5] });
    }
    for (var axis in [0, 1, 2])
    {
        const places = mapArray(found, entry => entry.middle[axis]);
        if (places == [] || max(places) - min(places) < 1e-7 * meter)
            continue;
        for (var i = 0; i < size(found); i += 1)
            found[i].at[axis] = (places[i] - min(places)) / (max(places) - min(places));
    }
    return found;
}

// IDs change when the model does, so a step remembers entities by the feature that made them, their direction
// and where they are among similar ones. That stays true when a dimension changes.
function remember(context is Context, name is string) returns map
{
    const entity = makeQuery({ "queryType" : QueryType.TRANSIENT, "transientId" : name });
    var missing = true;
    try silent { missing = isQueryEmpty(context, entity); }
    if (missing)
        throw regenError("There is no edge, face or part with the ID " ~ name);
    const shape = readShape(context, entity);
    var reference = { "entityType" : toString(shape.entityType), "kind" : shape.kind,
        "feature" : lastModifyingOperationId(context, entity)[0] };
    if (shape.direction != undefined)
        reference.direction = [shape.direction[0], shape.direction[1], shape.direction[2]];
    for (var made in [qCreatedBy(makeId(reference.feature), shape.entityType), qEverything(shape.entityType)])
    {
        const similar = findSimilar(context, made, reference);
        for (var entry in similar)
        {
            if (transientQueriesToStrings(entry.entity) != name)
                continue;
            reference.at = mapArray(entry.at, part => round(part * 1e6) / 1e6);
            reference.of = size(similar);
            return reference;
        }
        reference.feature = undefined;
    }
    throw regenError(name ~ " can't be used, because it belongs to a sketch or construction geometry");
}

function recall(context is Context, id is Id, reference is map) returns Query
{
    const entityType = EntityType[reference.entityType];
    const made = reference.feature == undefined ? qEverything(entityType) :
        qCreatedBy(madeBy(context, id, reference.feature), entityType);
    const similar = findSimilar(context, made, reference);
    if (size(similar) != reference.of)
        throw regenError("The edges, faces or parts that this step used have changed. Create it again.");
    var nearest = similar[0];
    for (var entry in similar)
    {
        if (norm(vector(entry.at) - vector(reference.at)) < norm(vector(nearest.at) - vector(reference.at)))
            nearest = entry;
    }
    return nearest.entity;
}

function recallAll(context is Context, id is Id, references is array) returns Query
{
    const found = mapArray(references, reference => recall(context, id, reference));
    if (size(evaluateQuery(context, qUnion(found))) != size(references))
        throw regenError("Two of the edges, faces or parts that this step used are now the same one.");
    return qUnion(found);
}

function regions(context is Context, id is Id, feature is string) returns Query
{
    const made = madeBy(context, id, feature);
    const own = qSketchRegion(made + "sketch", true);
    return isQueryEmpty(context, own) ? qSketchRegion(made, true) : own;
}

function defaultPlane(name is string) returns Query
{
    return qCreatedBy(makeId(name), EntityType.FACE);
}

// Onshape has no origin axis to select, so this draws a line, and the step deletes it at the end.
// Front has x = X and y = Z, and Top has x = X and y = Y.
function drawAxis(context is Context, id is Id, axis is string) returns Query
{
    const end = (axis == "X" ? vector(1, 0) : vector(0, 1)) * inch;
    const sketch = newSketch(context, id, { "sketchPlane" : defaultPlane(axis == "Z" ? "Front" : "Top") });
    skLineSegment(sketch, "line", { "start" : -end, "end" : end, "construction" : true });
    skSolve(sketch);
    return qCreatedBy(id, EntityType.EDGE);
}

function drawSketch(context is Context, id is Id, request is map)
{
    const sketch = newSketch(context, id, { "sketchPlane" : defaultPlane(request.plane) });
    if (request.tool == "sketch_rectangle")
    {
        const start = vector(request.corner1);
        var across = vector(request.corner2) - start;
        if (request.width != undefined)
            across[0] = across[0] < 0 * meter ? -request.width : request.width;
        if (request.height != undefined)
            across[1] = across[1] < 0 * meter ? -request.height : request.height;
        skRectangle(sketch, "shape", { "firstCorner" : start, "secondCorner" : start + across });
    }
    else if (request.tool == "sketch_circle")
        skCircle(sketch, "shape", { "center" : vector(request.centerX, request.centerY), "radius" : request.radius });
    else if (request.tool == "sketch_line")
        skLineSegment(sketch, "shape", { "start" : vector(request.startPoint), "end" : vector(request.endPoint) });
    else
    {
        const last = request.endAngle > request.startAngle ? request.endAngle : request.endAngle + 360 * degree;
        const at = angle => vector(request.centerX + request.radius * cos(angle),
                request.centerY + request.radius * sin(angle));
        skArc(sketch, "shape", { "start" : at(request.startAngle),
                    "mid" : at((request.startAngle + last) / 2), "end" : at(last) });
    }
    skSolve(sketch);
}

function takeStep(context is Context, id is Id, request is map, features is FeatureList)
{
    const tool = request.tool;
    if (match(tool, "sketch_.*").hasMatch)
        drawSketch(context, id + "sketch", request);
    else if (tool == "extrude")
        extrude(context, id + "step", {
                    "bodyType" : ExtendedToolBodyType.SOLID,
                    "operationType" : NewBodyOperationType[request.operationType],
                    "entities" : regions(context, id, request.sketchFeatureId),
                    "endBound" : BoundingType.BLIND,
                    "depth" : request.depth,
                    "oppositeDirection" : request.oppositeDirection,
                    "defaultScope" : true });
    else if (tool == "thicken")
        thicken(context, id + "step", {
                    "operationType" : NewBodyOperationType[request.operationType],
                    "entities" : regions(context, id, request.sketchFeatureId),
                    "midplane" : request.midplane,
                    "thickness" : request.thickness,
                    "thickness1" : request.thickness,
                    "thickness2" : 0 * inch,
                    "oppositeDirection" : request.oppositeDirection,
                    "keepTools" : false,
                    "defaultScope" : true });
    else if (tool == "revolve")
        revolve(context, id + "step", {
                    "bodyType" : ExtendedToolBodyType.SOLID,
                    "operationType" : NewBodyOperationType[request.operationType],
                    "entities" : regions(context, id, request.sketchFeatureId),
                    "axis" : drawAxis(context, id + "axis", request.axis),
                    "fullRevolve" : request.angle > 359.999999 * degree,
                    "endBound" : RevolveBoundingType.BLIND,
                    "angle" : request.angle,
                    "oppositeDirection" : false,
                    "defaultScope" : true });
    else if (tool == "fillet")
        opFillet(context, id + "step", {
                    "entities" : recallAll(context, id, request.edgeIds),
                    "radius" : request.radius,
                    "tangentPropagation" : true });
    else if (tool == "chamfer")
        opChamfer(context, id + "step", {
                    "entities" : recallAll(context, id, request.edgeIds),
                    "chamferType" : ChamferType.EQUAL_OFFSETS,
                    "width" : request.distance,
                    "tangentPropagation" : true });
    else if (tool == "linear_pattern")
        linearPattern(context, id + "step", {
                    "patternType" : PatternType.FEATURE,
                    "instanceFunction" : features,
                    "directionOne" : defaultPlane({ "X" : "Right", "Y" : "Front", "Z" : "Top" }[request.direction]),
                    // Front faces the other way.
                    "oppositeDirection" : request.direction == "Y",
                    "distance" : request.distance,
                    "instanceCount" : request.count,
                    "fullFeaturePattern" : request.reapplyFeatures });
    else if (tool == "circular_pattern")
        circularPattern(context, id + "step", {
                    "patternType" : PatternType.FEATURE,
                    "instanceFunction" : features,
                    "axis" : drawAxis(context, id + "axis", request.axis),
                    "angle" : request.angle,
                    "instanceCount" : request.count,
                    "equalSpace" : true,
                    "fullFeaturePattern" : request.reapplyFeatures });
    else if (tool == "boolean")
        booleanBodies(context, id + "step", {
                    "operationType" : { "UNION" : BooleanOperationType.UNION,
                            "SUBTRACT" : BooleanOperationType.SUBTRACTION,
                            "INTERSECT" : BooleanOperationType.INTERSECTION }[request.booleanType],
                    "tools" : recallAll(context, id, request.toolBodyIds),
                    "targets" : recallAll(context, id, request.targetBodyIds),
                    "keepTools" : false });
    else if (tool == "mate_connector")
    {
        const face = recallAll(context, id, request.faceIds);
        mateConnector(context, id + "step", {
                    "originType" : OriginCreationType.ON_ENTITY,
                    "originQuery" : face,
                    "entityInferenceType" : EntityInferenceType.CENTROID,
                    "flipPrimary" : request.flipPrimary,
                    "secondaryAxisType" : MateConnectorAxisType[request.secondaryAxisType],
                    "transform" : true,
                    "translationX" : request.offsetX,
                    "translationY" : request.offsetY,
                    "translationZ" : request.offsetZ,
                    "rotationType" : RotationType.ABOUT_Z,
                    "rotation" : 0 * degree,
                    "requireOwnerPart" : true,
                    "ownerPart" : qOwnerBody(face) });
    }
    else
        throw regenError("This version of MCP step can't do " ~ tool);
    if (!isQueryEmpty(context, qCreatedBy(id + "axis", EntityType.BODY)))
        opDeleteBodies(context, id + "clean", { "entities" : qCreatedBy(id + "axis", EntityType.BODY) });
}

// One modeling step. The request is a map, whose values can be expressions with variables. The answer is printed.
annotation { "Feature Type Name" : "MCP step",
        "Feature Name Template" : "#name",
        "Feature Type Description" : "A sketch, extrude or other step that the Onshape MCP server added. Do not insert it yourself." }
export const mcpStep = defineFeature(function(context is Context, id is Id, definition is map)
    precondition
    {
        annotation { "Name" : "Request" }
        isAnything(definition.request);
        annotation { "Name" : "Features to pattern" }
        definition.features is FeatureList;
    }
    {
        var request = definition.request;
        if (!(request is map))
            return;
        setFeatureComputedParameter(context, id, { "name" : "name", "value" : request.name });
        var answer = { "references" : {}, "features" : mapArray(keys(definition.features), key => key[0]) };
        var problem;
        try
        {
            for (var list in ["edgeIds", "faceIds", "toolBodyIds", "targetBodyIds"])
            {
                if (request[list] == undefined || request[list] == [] || !(request[list][0] is string))
                    continue;
                request[list] = mapArray(request[list], name => remember(context, name));
                answer.references[list] = request[list];
            }
            takeStep(context, id, request, definition.features);
            const status = getFeatureStatus(context, id + "step");
            if (toString(status.statusType) != "OK")
                answer.note = toString(status.statusMsg == undefined ? status.statusEnum : status.statusMsg);
            if (request.tool == "mate_connector")
            {
                const frame = evMateConnector(context, { "mateConnector" : qCreatedBy(id + "step", EntityType.BODY) });
                answer.frame = { "origin" : meters(frame.origin),
                        "x" : [frame.xAxis[0], frame.xAxis[1], frame.xAxis[2]],
                        "z" : [frame.zAxis[0], frame.zAxis[1], frame.zAxis[2]] };
            }
        }
        catch (error)
        {
            problem = error;
            answer.problem = toString(error is map ?
                    (error.customMessage == undefined ? error.message : error.customMessage) : error);
        }
        println("MCP<" ~ request.id ~ "|" ~ encode(answer) ~ "|" ~ request.id ~ ">MCP");
        if (problem != undefined)
            throw problem;
    });
