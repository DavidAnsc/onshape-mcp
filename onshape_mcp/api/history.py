"""Measure a Part Studio as it was at any point in its feature list."""

import json
from typing import Any, Dict, List

from ..analysis.assembly_parts import PartSource
from .client import OnshapeClient

# "box" and "type" are reserved words in FeatureScript.
_MEASURE_SCRIPT = """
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
}"""


_CYLINDERS_SCRIPT = """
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
}"""

_ERROR_SCRIPT = """
function(context is Context, queries) {
    var error = undefined;
    try silent { error = getFeatureError(context, makeId(FEATURE_ID)); }
    return error == undefined ? "" : toString(error);
}"""


def decode_value(value: Any) -> Any:
    """Turn Onshape's typed FeatureScript result into plain dicts, lists and values."""
    if not isinstance(value, dict):
        return value
    content = value.get("value")
    kind = value.get("btType", "")
    if kind.endswith("BTFSValueMap"):
        return {decode_value(entry["key"]): decode_value(entry["value"]) for entry in content}
    if kind.endswith("BTFSValueArray"):
        return [decode_value(entry) for entry in content]
    return content


class HistoryManager:
    """Manager for reading a Part Studio at any point in its feature list."""

    def __init__(self, client: OnshapeClient):
        self.client = client

    async def measure(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        feature_ids: List[str],
        rollback_index: int = -1,
    ) -> Dict[str, Any]:
        """Measure every part, and the faces that some features made, with one request.

        Doesn't move the rollback bar the user sees.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Part Studio element ID
            feature_ids: Features whose faces to list. Only faces that still exist at that
                point are found
            rollback_index: How many features to apply, or -1 for all of them

        Returns:
            "bodies": faces, volume and limits by part ID, and "created": faces by feature ID.
            Lengths are in meters; limits are low x, y, z then high x, y, z

        Raises:
            RuntimeError: If Onshape can't run the script
        """
        response = await self.client.post(
            f"/api/v8/partstudios/d/{document_id}/w/{workspace_id}/e/{element_id}/featurescript",
            data={
                "script": _MEASURE_SCRIPT.strip().replace("FEATURE_IDS", json.dumps(feature_ids))
            },
            params={"rollbackBarIndex": rollback_index},
        )
        return self._result(response)

    @staticmethod
    def _result(response: Dict[str, Any]) -> Any:
        if not response.get("result"):
            messages = [notice.get("message") or "" for notice in response.get("notices") or []]
            raise RuntimeError(f"Onshape couldn't measure the model: {'; '.join(messages)[:300]}")
        return decode_value(response["result"])

    async def get_cylinders(self, source: PartSource) -> Dict[str, List[Dict[str, Any]]]:
        """List the cylinder faces, such as holes and shafts, of every solid part.

        Args:
            source: The Part Studio, which may be a version of another document

        Returns:
            Faces by part ID. Lengths are in meters and in the Part Studio's coordinates;
            "from" and "to" are positions along the axis, measured from the origin

        Raises:
            RuntimeError: If Onshape can't run the script
        """
        params: Dict[str, Any] = {"rollbackBarIndex": -1}
        if source.configuration:
            params["configuration"] = source.configuration
        if source.link_document_id:
            params["linkDocumentId"] = source.link_document_id
        response = await self.client.post(
            f"/api/v8/partstudios/d/{source.document_id}/{source.state}/e/{source.element_id}"
            "/featurescript",
            data={"script": _CYLINDERS_SCRIPT.strip()},
            params=params,
        )
        return self._result(response)

    async def get_feature_error(
        self, document_id: str, workspace_id: str, element_id: str, feature_id: str
    ) -> str:
        """Get Onshape's error code for a feature, or nothing if it doesn't have one."""
        response = await self.client.post(
            f"/api/v8/partstudios/d/{document_id}/w/{workspace_id}/e/{element_id}/featurescript",
            data={"script": _ERROR_SCRIPT.strip().replace("FEATURE_ID", json.dumps(feature_id))},
        )
        return str(decode_value(response.get("result")) or "")

    async def get_part_names(
        self, document_id: str, workspace_id: str, element_id: str
    ) -> Dict[str, str]:
        """Get the name of every part in the finished model by part ID."""
        parts = await self.client.get(
            f"/api/v9/parts/d/{document_id}/w/{workspace_id}/e/{element_id}"
        )
        return {part["partId"]: part.get("name", part["partId"]) for part in parts}
