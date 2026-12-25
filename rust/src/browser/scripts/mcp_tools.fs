FeatureScript 3149;
import(path : "onshape/std/common.fs", version : "3149.0");

// The tools of the Onshape MCP server. See "Measuring" in its README for how to install them.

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
    // Only IDs and names of surface types, which have nothing to escape
    if (value is string)
        return "\"" ~ value ~ "\"";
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

function measureBodies(context is Context, withSurfaces is boolean) returns map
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
        const result = { "bodies" : measureBodies(context, request.surfaces), "created" : created };
        println("MCP<" ~ request.id ~ "|" ~ encode(result) ~ "|" ~ request.id ~ ">MCP");
    });
