"""What to record: calls of every tool, with the document or answers changed for some."""

from __future__ import annotations

import copy
import math
import random
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List

from fake_onshape import (
    cylinder,
    BOXES,
    MM,
    FakeOnshape,
    SCREW,
    Refused,
    feature,
    fs,
    group,
    instance,
    listed,
    mass,
    mate,
    moved,
    quantity,
    standard,
    uses,
)

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from tests.tools.test_exact_interference import tube  # noqa: E402
from tests.tools.test_section import box_faces, hollow_box  # noqa: E402

PS = {"documentId": "d", "workspaceId": "w", "elementId": "ps"}
ASM = {**PS, "elementId": "asm"}
TABS = {"documentId": "d", "workspaceId": "w"}


@dataclass
class Scenario:
    tool: str
    name: str
    arguments: Dict[str, Any]
    onshape: Dict[str, Any] = field(default_factory=dict)  # for FakeOnshape
    faults: bool = False  # also record it with each request failing in turn
    existing: Dict[str, str] = field(default_factory=dict)  # files that are already there


SCENARIOS: List[Scenario] = []


def case(
    tool: str,
    name: str,
    ids: Dict[str, Any],
    /,
    *,
    faults: bool = False,
    existing: Dict[str, str] | None = None,
    onshape: Dict[str, Any] | None = None,
    **arguments: Any,
) -> None:
    scenario = Scenario(tool, name, {**ids, **arguments}, onshape or {}, faults, existing or {})
    SCENARIOS.append(scenario)


def answers(**by_text: Any) -> Dict[str, Any]:
    return {"answers": by_text}


# Documents

case("list_documents", "normal", {}, faults=True)
for kind in ("all", "owned", "created", "shared"):
    case(
        "list_documents",
        f"filter {kind}",
        {},
        filterType=kind,
        sortBy="name",
        sortOrder="asc",
        limit=3,
    )
case("list_documents", "none", {}, onshape={"answers": {"/documents": {"items": []}}})
case("list_documents", "no items", {}, onshape={"answers": {"/documents": {}}})
case("list_documents", "wrong type", {}, limit="many")
case("list_documents", "wrong enum", {}, filterType="mine")
case("search_documents", "normal", {}, query="case & lid", faults=True)
case("search_documents", "limit", {}, query="ünï", limit=2)
case("search_documents", "none", {}, query="zz", onshape={"answers": {"/documents": {"items": []}}})
case("get_document", "normal", {"documentId": "d"}, faults=True)
case(
    "get_document",
    "no owner",
    {"documentId": "d"},
    onshape={
        "answers": {
            "/documents/d": {
                "id": "d",
                "name": "N",
                "createdAt": "2025-01-02T03:04:05Z",
                "modifiedAt": "2025-01-02T03:04:05Z",
                "public": True,
            }
        }
    },
)
case("get_document_summary", "normal", {"documentId": "d"}, faults=True)
case(
    "get_document_summary",
    "no workspaces",
    {"documentId": "d"},
    onshape={"answers": {"/workspaces": []}},
)
case("find_part_studios", "normal", TABS, faults=True)
case("find_part_studios", "pattern", TABS, namePattern="parts")
case("find_part_studios", "no match", TABS, namePattern="Zzz")
case("find_part_studios", "none", TABS, onshape={"answers": {"/elements": []}})
case("get_elements", "normal", TABS, faults=True)
case("get_elements", "type", TABS, elementType="ASSEMBLY")
case("get_elements", "type with a space", TABS, elementType="part studio")
case("get_elements", "none", TABS, elementType="DRAWING")
case("get_elements", "none at all", {**TABS, "workspaceId": "w2"})
case("create_document", "normal", {}, name="New", faults=True)
case("create_document", "options", {}, name="New", description="", isPublic=False)
case("create_document", "described", {}, name="Ünï", description='A "thing"', isPublic=True)

# Variables

case("create_variable_studio", "normal", TABS, name="Sizes", faults=True)
case(
    "create_variable_studio",
    "no ID",
    TABS,
    name="Sizes",
    onshape={"answers": {"/variablestudio": {}}},
)
case("get_variables", "normal", {**PS, "elementId": "vs"}, faults=True)
case(
    "get_variables",
    "none",
    {**PS, "elementId": "vs"},
    onshape={"answers": {"/variables": [{"variables": []}]}},
)
case(
    "set_variable",
    "new",
    {**PS, "elementId": "vs"},
    name="depth",
    expression="0.75 in",
    faults=True,
)
case(
    "set_variable",
    "changed",
    {**PS, "elementId": "vs"},
    name="width",
    expression="#angle*2",
    description="Now",
)
for expression in ("3 MM", "2 cm", "1 ft", "9 deg ", "1 rad", "5 m", "min", "7"):
    case(
        "set_variable",
        f"kind of {expression}",
        {**PS, "elementId": "vs"},
        name="v",
        expression=expression,
    )

# Sketches

RECTANGLE = {"corner1": [0, 0], "corner2": [2, 1.5]}
case("create_sketch_rectangle", "normal", PS, **RECTANGLE, faults=True)
case(
    "create_sketch_rectangle",
    "options",
    PS,
    name="Base",
    plane="Top",
    corner1=[-1.25, 3],
    corner2=[0.1, -0.2],
    variableWidth="width",
    variableHeight="height",
)
case("create_sketch_rectangle", "one variable", PS, plane="Right", **RECTANGLE, variableHeight="h")
case("create_sketch_rectangle", "wrong plane", PS, plane="Side", **RECTANGLE)
case("create_sketch_rectangle", "short corner", PS, corner1=[0], corner2=[1, 1])
case("create_sketch_rectangle", "no ID", PS, **RECTANGLE, onshape={"answers": {"/features": {}}})
case("create_sketch_circle", "normal", PS, radius=0.5, faults=True)
case(
    "create_sketch_circle",
    "options",
    PS,
    name="C",
    plane="Right",
    centerX=1,
    centerY=-2.5,
    radius=3,
)
case("create_sketch_line", "normal", PS, startPoint=[0, 0], endPoint=[3, 4], faults=True)
case(
    "create_sketch_line",
    "options",
    PS,
    name="L",
    plane="Top",
    startPoint=[1.1, 2],
    endPoint=[-0.3, 0.7],
)
case("create_sketch_line", "no length", PS, startPoint=[1, 1], endPoint=[1, 1])
case("create_sketch_line", "short point", PS, startPoint=[1], endPoint=[1, 1])
case("create_sketch_arc", "normal", PS, radius=1, faults=True)
case(
    "create_sketch_arc",
    "options",
    PS,
    name="A",
    plane="Top",
    centerX=0.5,
    centerY=1,
    radius=2.25,
    startAngle=30,
    endAngle=275.5,
)

# Features

case("create_extrude", "normal", PS, sketchFeatureId="SK1", depth=0.5, faults=True)
for operation in ("NEW", "ADD", "REMOVE", "INTERSECT"):
    case(
        "create_extrude",
        operation,
        PS,
        sketchFeatureId="SK1",
        depth=2,
        operationType=operation,
        name="Block",
        variableDepth="depth",
        oppositeDirection=True,
    )
case("create_extrude", "wrong operation", PS, sketchFeatureId="SK1", depth=2, operationType="CUT")
case("create_extrude", "no depth", PS, sketchFeatureId="SK1")
case("create_extrude", "null", PS, sketchFeatureId="SK1", depth=None)
case(
    "create_extrude",
    "flat response",
    PS,
    sketchFeatureId="SK1",
    depth=1,
    onshape={"answers": {"/features": {"featureId": "q"}}},
)
case(
    "create_extrude",
    "empty response",
    PS,
    sketchFeatureId="SK1",
    depth=1,
    onshape={"answers": {"/features": {}}},
)
case("create_thicken", "normal", PS, sketchFeatureId="SK1", thickness=0.1, faults=True)
case(
    "create_thicken",
    "options",
    PS,
    sketchFeatureId="SK1",
    thickness=3,
    name="Wall",
    variableThickness="t",
    operationType="REMOVE",
    midplane=True,
    oppositeDirection=True,
)
case("create_fillet", "normal", PS, radius=0.1, edgeIds=["JHK"], faults=True)
case(
    "create_fillet",
    "options",
    PS,
    radius=1,
    edgeIds=["JHK", "JHL"],
    name="Round",
    variableRadius="r",
)
case("create_fillet", "no edges", PS, radius=1, edgeIds=[])
case("create_chamfer", "normal", PS, distance=0.1, edgeIds=["JHK"], faults=True)
case(
    "create_chamfer",
    "options",
    PS,
    distance=2,
    edgeIds=["JHK", "JHL"],
    name="Bevel",
    variableDistance="c",
)
case("create_chamfer", "no edges", PS, distance=1, edgeIds=[])
case("create_revolve", "normal", PS, sketchFeatureId="SK1", faults=True)
for axis in "XYZ":
    case(
        "create_revolve",
        f"around {axis}",
        PS,
        sketchFeatureId="SK1",
        axis=axis,
        angle=90,
        operationType="ADD",
        name="R",
    )
case(
    "create_revolve",
    "partly around",
    PS,
    sketchFeatureId="SK1",
    angle=359.5,
    operationType="REMOVE",
)
case(
    "create_revolve",
    "no edge",
    PS,
    sketchFeatureId="SK1",
    onshape={"answers": {"/featurescript": {"result": fs([])}}},
)
case("create_linear_pattern", "normal", PS, featureIds=["E/1"], distance=1, faults=True)
for axis in "XYZ":
    case(
        "create_linear_pattern",
        f"along {axis}",
        PS,
        featureIds=["E/1", "H1"],
        distance=0.25,
        count=5,
        direction=axis,
        reapplyFeatures=True,
        name="Row",
    )
case("create_linear_pattern", "no features", PS, featureIds=[], distance=1)
case("create_circular_pattern", "normal", PS, featureIds=["E/1"], count=4, faults=True)
for axis in "XYZ":
    case(
        "create_circular_pattern",
        f"around {axis}",
        PS,
        featureIds=["E/1"],
        count=3,
        angle=90.5,
        axis=axis,
        reapplyFeatures=True,
        name="Ring",
    )
case("create_circular_pattern", "no features", PS, featureIds=[], count=4)
case("create_boolean", "normal", PS, booleanType="UNION", toolBodyIds=["T", "J/D+"], faults=True)
case(
    "create_boolean",
    "subtract",
    PS,
    booleanType="SUBTRACT",
    toolBodyIds=["T"],
    targetBodyIds=["J/D+"],
    name="Cut",
)
case("create_boolean", "intersect", PS, booleanType="INTERSECT", toolBodyIds=["T", "S"])
case("create_boolean", "no target", PS, booleanType="SUBTRACT", toolBodyIds=["T"])
case("create_boolean", "no tools", PS, booleanType="UNION", toolBodyIds=[])
case("create_boolean", "wrong type", PS, booleanType="ADD", toolBodyIds=["T"])
case("delete_feature", "normal", PS, featureId="E1", faults=True)
case("delete_feature", "assembly", ASM, featureId="m1", elementType="ASSEMBLY", faults=True)
case("delete_feature", "odd ID", ASM, featureId="a/b+c d", elementType="ASSEMBLY")

# Part Studios

case("create_part_studio", "normal", TABS, name="Parts", faults=True)
case("get_features", "normal", PS, faults=True)
case("get_parts", "normal", PS, faults=True)
case("get_parts", "none", PS, onshape={"answers": {"/parts/": []}})
case("get_parts", "unnamed", PS, onshape={"answers": {"/parts/": [{}, {"partId": None}]}})
case("get_body_details", "normal", PS, faults=True)
case("get_body_details", "none", PS, onshape={"answers": {"/bodydetails": {"bodies": []}}})
case(
    "eval_featurescript",
    "normal",
    PS,
    script="function(context is Context, queries) { return 1; }",
    faults=True,
)
case(
    "eval_featurescript",
    "error",
    PS,
    script="x",
    onshape={"answers": {"/featurescript": {"result": None, "notices": [{"message": "Bad é"}]}}},
)
case("get_bounding_box", "normal", PS, faults=True)

# Assemblies

case("create_assembly", "normal", TABS, name="Whole", faults=True)
case("get_assembly", "normal", ASM, faults=True)
case(
    "get_assembly",
    "none",
    ASM,
    onshape={"answers": {"/assemblies/": {"rootAssembly": {"instances": []}}}},
)
case(
    "get_assembly",
    "sparse",
    ASM,
    onshape={"answers": {"/assemblies/": {"rootAssembly": {"instances": [{}]}}}},
)
case("add_assembly_instance", "normal", ASM, partStudioElementId="ps", partId="T", faults=True)
case("add_assembly_instance", "whole Part Studio", ASM, partStudioElementId="ps")
case("add_assembly_instance", "assembly", ASM, partStudioElementId="lid", isAssembly=True)
case(
    "add_assembly_instance",
    "empty response",
    ASM,
    partStudioElementId="ps",
    onshape={"answers": {"/instances": None}},
)
case(
    "transform_instance",
    "normal",
    ASM,
    instanceId="lid",
    translateX=1,
    translateY=-2.5,
    translateZ=0.125,
    faults=True,
)
case("transform_instance", "nothing", ASM, instanceId="lid")
case(
    "transform_instance",
    "turned",
    ASM,
    instanceId="lid",
    rotateX=30,
    rotateY=-45.5,
    rotateZ=90,
    translateZ=3,
)
case("get_assembly_positions", "normal", ASM, faults=True)
case("set_instance_position", "normal", ASM, instanceId="lid", x=1, y=-2.25, z=1e-3, faults=True)
case("set_instance_position", "no z", ASM, instanceId="lid", x=1, y=2)
for side in ("front", "back", "left", "right", "top", "bottom"):
    case(
        "align_instance_to_face",
        side,
        ASM,
        sourceInstanceId="washer",
        targetInstanceId="tube",
        face=side,
        faults=side == "top",
    )
case(
    "align_instance_to_face",
    "wrong face",
    ASM,
    sourceInstanceId="washer",
    targetInstanceId="tube",
    face="inside",
)
case(
    "align_instance_to_face",
    "no source",
    ASM,
    sourceInstanceId="zz",
    targetInstanceId="tube",
    face="top",
)
case(
    "align_instance_to_face",
    "no target",
    ASM,
    sourceInstanceId="tube",
    targetInstanceId="zz",
    face="top",
)
case(
    "align_instance_to_face",
    "turned",
    ASM,
    sourceInstanceId="tube",
    targetInstanceId="washer",
    face="left",
)
case("get_assembly_features", "normal", ASM, faults=True)
case("get_assembly_features", "none", ASM, onshape={"answers": {"/features": {"features": []}}})


def broken(*keys: str) -> Any:
    def change(now: Dict[str, Any]) -> None:
        for key in keys:
            now["mate_states"][key] = {"featureStatus": "ERROR"}

    return change


case(
    "get_assembly_features", "broken", ASM, onshape={"setup": broken("m1", "m3", "g1")}, faults=True
)
case("get_face_coordinate_system", "normal", ASM, instanceId="tube", faceId="top", faults=True)
case(
    "get_face_coordinate_system",
    "no ID",
    ASM,
    instanceId="tube",
    faceId="top",
    onshape={"answers": {"POST /api/v9/assemblies/d/d/w/w/e/asm/features": {"feature": {}}}},
)
case(
    "get_face_coordinate_system",
    "not found",
    ASM,
    instanceId="tube",
    faceId="top",
    onshape={
        "answers": {"GET /api/v9/assemblies/d/d/w/w/e/asm": {"rootAssembly": {"features": []}}}
    },
)


# Interference


def overlapping(now: Dict[str, Any]) -> None:
    """A lid pushed into the tube, a part that touches it, and one that can't be measured."""
    for item in now["occurrences"]:
        if item["path"] == ["lid", "1"]:
            item["transform"] = moved(z=56, turn=30)
    now["instances"] += [
        instance("odd", "Unknown <1>", part=""),
        instance("gone", "Deleted part <1>", part="zz"),
        instance("copy", "Tube <3>"),
    ]
    now["occurrences"] += [
        {"path": ["odd"], "transform": moved(1)},
        {"path": ["gone"], "transform": moved(2)},
        {"path": ["copy"], "transform": moved(38)},
    ]


for exact in (False, True):
    kind = "exact " if exact else ""
    case("check_assembly_interference", f"{kind}normal", ASM, exact=exact, faults=True)
    case(
        "check_assembly_interference",
        f"{kind}overlap",
        ASM,
        exact=exact,
        onshape={"setup": overlapping},
    )
    case(
        "check_assembly_interference",
        f"{kind}one part",
        ASM,
        exact=exact,
        onshape={"setup": lambda now: now.update(occurrences=now["occurrences"][:1])},
    )
    case(
        "check_assembly_interference",
        f"{kind}empty",
        ASM,
        exact=exact,
        onshape={"answers": {"/assemblies/": {}}},
    )
case("get_assembly_positions", "problems", ASM, onshape={"setup": overlapping})
case("get_assembly_positions", "none", ASM, onshape={"answers": {"/assemblies/": {}}})

# Mates

FACES = {
    "firstInstanceId": "tube",
    "secondInstanceId": "lid",
    "firstFaceId": "top",
    "secondFaceId": "L0",
}
for kind in ("fastened", "revolute", "slider", "cylindrical"):
    tool = f"create_{kind}_mate"
    limits = {} if kind == "fastened" else {"minLimit": -0.5, "maxLimit": 30}
    case(tool, "normal", ASM, **FACES, faults=True)
    case(
        tool,
        "options",
        ASM,
        **FACES,
        name="Lid on",
        firstOffsetX=1,
        firstOffsetZ=-0.25,
        secondOffsetY=0.5,
        **limits,
    )
    case(tool, "zero offsets", ASM, **FACES, firstOffsetX=0, secondOffsetZ=0.0, **limits)
    case(tool, "one limit", ASM, **FACES, minLimit=0)
    case(
        tool,
        "error",
        ASM,
        **FACES,
        onshape={
            "answers": {
                "POST /api/v9/assemblies/d/d/w/w/e/asm/features": {
                    "feature": {"featureId": "X"},
                    "featureState": {"featureStatus": "ERROR"},
                }
            }
        },
    )
case("create_mate_connector", "normal", ASM, instanceId="tube", faceId="top", faults=True)
case(
    "create_mate_connector",
    "options",
    ASM,
    instanceId="tube",
    faceId="top",
    name="MC",
    flipPrimary=True,
    secondaryAxisType="MINUS_Y",
    offsetX=1,
    offsetY=-1.5,
    offsetZ=0.1,
)
case(
    "create_mate_connector",
    "wrong axis",
    ASM,
    instanceId="tube",
    faceId="top",
    secondaryAxisType="UP",
)

# Exports and screenshots

case("export_part_studio", "normal", PS, faults=True)
case("export_part_studio", "options", PS, format="STEP", partId="T")
case("export_assembly", "normal", ASM, faults=True)
case("export_assembly", "options", ASM, format="GLTF")
case("export_assembly", "empty response", ASM, onshape={"answers": {"/translations": None}})

SAVE = {"translationId": "t1", "outputPath": "{tmp}/lid.stl"}
ACTIVE = {"requestState": "ACTIVE"}


def waiting(count: int) -> Dict[str, Any]:
    left = [count]

    def status(onshape: FakeOnshape, body: Any) -> Any:
        left[0] -= 1
        return ACTIVE if left[0] >= 0 else onshape.translation("", None, "t1")

    return {"answers": {"/translations/t1": status}}


def finished(**status: Any) -> Dict[str, Any]:
    done = {"requestState": "DONE", "documentId": "d", "resultExternalDataIds": ["f1"], **status}
    return {
        "answers": {"/translations/t1": done, "/externaldata/": b"PK\x03\x04rest of the archive"}
    }


case("download_export", "normal", {}, **SAVE, faults=True)
case("download_export", "after waiting", {}, **SAVE, onshape=lambda: waiting(2), faults=True)
case("download_export", "never done", {}, **SAVE, onshape=lambda: waiting(9))
case("download_export", "archive", {}, **SAVE, onshape=finished())
case(
    "download_export",
    "called an archive",
    {},
    translationId="t1",
    outputPath="{tmp}/lid.ZIP",
    onshape=finished(),
)
case(
    "download_export",
    "several files",
    {},
    **SAVE,
    onshape=finished(resultExternalDataIds=["f1", "f2", "f3"]),
)
case(
    "download_export",
    "no extension",
    {},
    translationId="t1",
    outputPath="{tmp}/.hidden",
    onshape=finished(resultExternalDataIds=["f1", "f2"]),
)
case(
    "download_export",
    "failed",
    {},
    **SAVE,
    onshape=finished(requestState="FAILED", failureReason="no parts"),
)
case("download_export", "failed silently", {}, **SAVE, onshape=finished(requestState="FAILED"))
case("download_export", "no files", {}, **SAVE, onshape=finished(resultExternalDataIds=None))
case("download_export", "exists", {}, **SAVE, existing={"lid.stl": "mine"})
case(
    "download_export",
    "second exists",
    {},
    **SAVE,
    existing={"lid 2.stl": "mine"},
    onshape=finished(resultExternalDataIds=["f1", "f2"]),
)
case("download_export", "relative", {}, translationId="t1", outputPath="lid.stl")
case("download_export", "no folder", {}, translationId="t1", outputPath="{tmp}/none/lid.stl")
case("download_export", "untidy path", {}, translationId="t1", outputPath="{tmp}/.//lid.stl")

for tool, ids in (("capture_part_studio_screenshot", PS), ("capture_assembly_screenshot", ASM)):
    case(tool, "normal", ids, faults=True)
    case(
        tool,
        "options",
        ids,
        view="Top",
        outputWidth=320,
        outputHeight=200,
        showAllParts=False,
        outputPath="{tmp}/new/picture.png",
    )
    case(tool, "matrix", ids, view="1,0,0,0,0,1,0,0,0,0,1,0")
    case(tool, "isometric", ids, view="Isometric")
    case(tool, "folder is a file", ids, outputPath="{tmp}/file/picture.png", existing={"file": "x"})
    case(tool, "file is a folder", ids, outputPath="{tmp}")
    case(tool, "nothing", ids, onshape={"answers": {"/shadedviews": {"images": []}}})
    case(
        tool,
        "nested",
        ids,
        onshape={"answers": {"/shadedviews": {"images": [[""], ["iVBORw0KGgo="]]}}},
    )

SMALL = {"outputWidth": 320, "outputHeight": 240}
SECTION = "capture_section_screenshot"
case(SECTION, "normal", PS, plane="Front", faults=True, **SMALL)
for plane, position in (("Right", 0.5), ("Front", -0.1), ("Top", 0.08)):
    case(
        SECTION, f"{plane} at {position}", PS, plane=plane, position=position, view="front", **SMALL
    )
for view in (
    "top",
    "bottom",
    "front",
    "back",
    "left",
    "right",
    "iso",
    "ISOMETRIC",
    "sideways",
    "1,0,0,0,0,1,0,0,0,0,1,0",
):
    case(SECTION, f"view {view[:9]}", PS, plane="Right", view=view, **SMALL)
case(SECTION, "misses", PS, plane="Right", position=30, **SMALL)
case(SECTION, "nothing asked", PS, **SMALL)
case(SECTION, "both", PS, plane="Right", namedView="Cut", **SMALL)
case(SECTION, "only a position", PS, position=1, hide=["T"], **SMALL)
case(SECTION, "named view", PS, namedView="Cut", faults=True, **SMALL)
case(SECTION, "named view from the top", PS, namedView="Corner", view="top", **SMALL)
case(SECTION, "corner", PS, namedView="Corner", **SMALL)
case(SECTION, "plain view", PS, namedView="Plain", **SMALL)
case(SECTION, "unknown view", PS, namedView="Zz", **SMALL)
case(SECTION, "no views", PS, namedView="Zz", onshape={"answers": {"/namedViews": {}}}, **SMALL)
case(SECTION, "hide", PS, hide=["T", "T"], **SMALL)
case(SECTION, "hide unknown", PS, hide=["zz", "aa"], plane="Top", **SMALL)
case(SECTION, "hide all", PS, hide=["T", "J/D+", "S"], **SMALL)
case(SECTION, "nothing", PS, plane="Top", onshape={"answers": {"/tessellatedfaces": {}}}, **SMALL)
case(SECTION, "saved", PS, plane="Top", outputPath="{tmp}/a/b.png", **SMALL)
case(SECTION, "assembly", ASM, elementType="ASSEMBLY", plane="Front", faults=True, **SMALL)
case(
    SECTION,
    "assembly without hidden parts",
    ASM,
    elementType="ASSEMBLY",
    plane="Right",
    showAllParts=False,
    **SMALL,
)
case(SECTION, "assembly named view", ASM, elementType="ASSEMBLY", namedView="Cut", **SMALL)
case(SECTION, "assembly hide", ASM, elementType="ASSEMBLY", hide=["lid > 2", "washer"], **SMALL)
case(SECTION, "assembly hide unknown", ASM, elementType="ASSEMBLY", hide=["lid > 3"], **SMALL)
case(
    SECTION,
    "assembly problems",
    ASM,
    elementType="ASSEMBLY",
    plane="Front",
    onshape={"setup": overlapping},
    **SMALL,
)

HIGHLIGHT = "capture_highlighted_screenshot"
case(HIGHLIGHT, "normal", PS, itemIds=["T", "PL"], faults=True)
case(HIGHLIGHT, "parts only", PS, itemIds=["J/D+", "T", "J/D+"], view="top")
case(HIGHLIGHT, "cut", PS, itemIds=["H1", "J/D+", "SK1"], plane="Front", position=0.1, view="front")
case(HIGHLIGHT, "cut in the middle", PS, itemIds=["S"], plane="Right")
case(HIGHLIGHT, "nothing to see", PS, itemIds=["SK1"])
case(HIGHLIGHT, "none", PS, itemIds=[])
case(HIGHLIGHT, "too many", PS, itemIds=[str(i) for i in range(9)])
case(HIGHLIGHT, "unknown", PS, itemIds=["T", "zz", "yy"])
case(HIGHLIGHT, "only a position", PS, itemIds=["T"], position=1)
case(HIGHLIGHT, "misses", PS, itemIds=["T"], plane="Top", position=99)
case(HIGHLIGHT, "wrong view", PS, itemIds=["T"], view="inside")
case(
    HIGHLIGHT,
    "nothing",
    PS,
    itemIds=["T"],
    onshape={"answers": {"/tessellatedfaces": {"bodies": []}}},
)

# Outlines and names

case("get_feature_outline", "normal", PS, faults=True)
case(
    "get_feature_outline",
    "none",
    PS,
    onshape={"answers": {"/partstudios/d/d/w/w/e/ps/features": {"features": []}}},
)
case(
    "get_feature_outline",
    "not measured",
    PS,
    onshape={
        "answers": {"/featurescript": {"result": None, "notices": [{"message": "Too slow"}, {}]}}
    },
)


def troubled(now: Dict[str, Any]) -> None:
    now["states"].update({"E/1": {"featureStatus": "ERROR"}, "H1": {"featureStatus": "INFO"}})
    now["features"].append(feature("H2", "Hole 1", "hole", uses("E/1"), quantity("depth", "")))


case("get_feature_outline", "problems", PS, onshape={"setup": troubled})


def crowded(now: Dict[str, Any]) -> None:
    added = [
        group("g2", "Second", "tube", "nut", suppressed=True),
        group("g3", "Third", "tube", "washer"),
        mate("m4", "", "off", "gone"),
    ]
    now["definitions"] += added
    now["mates"] += [listed(item) for item in added]
    now["mate_states"].update(
        {"m1": {"featureStatus": "ERROR"}, "g3": {"featureStatus": "WARNING"}}
    )


case("get_assembly_outline", "normal", ASM, faults=True)
case("get_assembly_outline", "problems", ASM, onshape={"setup": crowded})
case("get_assembly_outline", "empty", ASM, onshape={"answers": {"/assemblies/": {}}})

RENAMES = [{"featureId": "SK1", "name": "Profile"}, {"featureId": "E/1", "name": "Tube body"}]
case("rename_features", "normal", PS, renames=RENAMES, faults=True)
case(
    "rename_features",
    "problems",
    PS,
    renames=[{"featureId": "var", "name": "x"}, {"featureId": "zz", "name": "y"}, *RENAMES],
)
case(
    "rename_features",
    "assembly",
    ASM,
    elementType="ASSEMBLY",
    renames=[{"featureId": "m1", "name": "Lid on"}],
)
case("rename_features", "none", PS, renames=[])
case(
    "rename_features",
    "in-context mate",
    ASM,
    elementType="ASSEMBLY",
    renames=[{"featureId": "m1", "name": "Lid on"}],
    onshape={"setup": lambda now: now["mates"][0].update(mateConnectors=[1])},
)

EDIT = {"featureId": "E/1", "parameters": {"depth": "55 mm"}}
case("edit_feature", "normal", PS, **EDIT, faults=True)
case(
    "edit_feature",
    "several",
    PS,
    featureId="E/1",
    parameters={"depth": 5, "hasDraft": True, "operationType": "ADD", "draftAngle": 2.0},
)
case("edit_feature", "text", PS, featureId="H1", parameters={"note": "ream"})
case(
    "edit_feature",
    "assembly",
    ASM,
    featureId="m1",
    elementType="ASSEMBLY",
    parameters={"limit": "2 in"},
)
case("edit_feature", "unknown feature", PS, featureId="zz", parameters={"depth": "1 mm"})
case("edit_feature", "unknown parameter", PS, featureId="E/1", parameters={"deep": "1 mm"})
case("edit_feature", "needs true or false", PS, featureId="E/1", parameters={"hasDraft": "yes"})
case("edit_feature", "geometry", PS, featureId="E/1", parameters={"entities": "SK2"})


def failing(key: str, reason: str = "") -> Any:
    def change(now: Dict[str, Any]) -> None:
        now["states"][key] = {"featureStatus": "ERROR"}
        now["reason"] = reason

    return change


case(
    "edit_feature",
    "error without a reason",
    PS,
    **EDIT,
    onshape={"after": {"featureid/E/1": failing("E/1")}},
    faults=True,
)
case(
    "edit_feature",
    "error with a reason",
    PS,
    **EDIT,
    onshape={"after": {"featureid/E/1": failing("E/1", "Too deep")}},
)
case(
    "edit_feature",
    "error alone",
    PS,
    featureId="PL",
    parameters={"depth": "0 mm"},
    onshape={"after": {"featureid/PL": failing("PL")}},
)
case(
    "edit_feature",
    "mate error",
    ASM,
    featureId="m1",
    elementType="ASSEMBLY",
    parameters={"limit": "2 in"},
    onshape={"after": {"featureid/m1": broken("m1")}},
    faults=True,
)

case("rename_item", "document", {}, itemType="DOCUMENT", documentId="d", name="Box", faults=True)
case("rename_item", "tab", PS, itemType="TAB", name="Box parts", faults=True)
case("rename_item", "part", PS, itemType="PART", partId="J/D+", name="Cover", faults=True)
case("rename_item", "tab without IDs", {}, itemType="TAB", documentId="d", name="Box")
case("rename_item", "part without an ID", PS, itemType="PART", name="Box")
case(
    "rename_item",
    "refused",
    PS,
    itemType="TAB",
    name="Box",
    onshape={
        "answers": {
            "/metadata/": {"properties": [{"status": "FAILED", "errorMessage": "Read only"}]}
        }
    },
)
case(
    "rename_item",
    "refused silently",
    PS,
    itemType="TAB",
    name="Box",
    onshape={"answers": {"/metadata/": {"properties": [{"status": "FAILED"}]}}},
)


def bad_groups(now: Dict[str, Any]) -> None:
    for item in now["definitions"]:
        if item["featureType"] == "mateGroup":
            now["mate_states"][item["id"]] = {"featureStatus": "ERROR"}
    now["mate_states"]["new4"] = {"featureStatus": "ERROR"}


def error_group(onshape: FakeOnshape, body: Any) -> Any:
    made = onshape.add_mate("", body, "d", "w", "asm")
    return {**made, "featureState": {"featureStatus": "ERROR"}}


MATES = "POST /api/v9/assemblies/d/d/w/w/e/asm/features"
case("create_group", "normal", ASM, name="All", instanceIds=["tube", "lid", "tube"], faults=True)
case(
    "create_group",
    "error",
    ASM,
    name="All",
    instanceIds=["tube", "lid"],
    onshape={"answers": {MATES: error_group}},
    faults=True,
)
case(
    "create_group",
    "error alone",
    ASM,
    name="All",
    instanceIds=["off", "spare"],
    onshape={"answers": {MATES: error_group}},
)
case(
    "create_group",
    "empty response",
    ASM,
    name="All",
    instanceIds=["off", "spare"],
    onshape={"answers": {MATES: {}}},
)
case("update_group", "normal", ASM, groupId="g1", add=["nut", "tube"], remove=["s1"], faults=True)
case(
    "update_group",
    "error",
    ASM,
    groupId="g1",
    add=["nut"],
    onshape={"after": {"featureid/g1": bad_groups}},
    faults=True,
)
case("update_group", "not in the group", ASM, groupId="g1", remove=["nut", "zz"])
case("update_group", "emptied", ASM, groupId="g1", remove=["tube", "s1"])
case("update_group", "not a group", ASM, groupId="m1", add=["nut"])
case("update_group", "unknown", ASM, groupId="zz", add=["nut"])

# Versions and comparing

case("create_version", "normal", TABS, name="V1", faults=True)
case("create_version", "described", TABS, name="V1", description="First")
case("create_version", "no state", TABS, name="V1", onshape={"answers": {"/versions": {"id": "v"}}})


def with_past(change: Any) -> Any:
    """Start with a change already made after state s0."""

    def setup(onshape: FakeOnshape) -> None:
        change(onshape.now)
        onshape.commit("earlier")

    return {"prepare": setup}


def shuffled(now: Dict[str, Any]) -> None:
    crowded(now)
    now["instances"] = [i for i in now["instances"] if i["id"] != "washer"] + [
        instance("extra", "Tube <4>")
    ]
    now["occurrences"] = [o for o in now["occurrences"] if o["path"] != ["washer"]]
    now["occurrences"].append({"path": ["extra"], "transform": moved(9)})
    for item in now["occurrences"]:
        if item["path"] == ["nut"]:
            item["transform"] = moved(1, 2.5, 60, 15)
        if item["path"][0] == "lid":
            item["transform"] = [
                *item["transform"][:11],
                item["transform"][11] + 0.001,
                *item["transform"][12:],
            ]


case("compare_assembly", "list", ASM, onshape=with_past(shuffled), faults=True)
case(
    "compare_assembly",
    "list many",
    ASM,
    onshape={"history": lambda states: [f"x{i}" for i in range(20)] + states},
)
case("compare_assembly", "only after", ASM, after="s0")
case("compare_assembly", "same", ASM, before="s0", faults=True)
case("compare_assembly", "changed", ASM, before="s0", onshape=with_past(shuffled), faults=True)
case("compare_assembly", "backwards", ASM, before="s1", after="s0", onshape=with_past(shuffled))

# Explaining

EXPLAIN = "explain_feature"
case(EXPLAIN, "normal", PS, featureId="E/1", faults=True)
case(EXPLAIN, "picture", PS, featureId="H1", sectionView=True, faults=True)
case(EXPLAIN, "picture of flat faces", PS, featureId="PL", sectionView=True)
case(EXPLAIN, "no picture", PS, featureId="SK1", sectionView=True)
case(
    EXPLAIN,
    "empty picture",
    PS,
    featureId="H1",
    sectionView=True,
    onshape={"answers": {"/tessellatedfaces": {}}},
)
for key in ("var", "SK1", "PL", "F1", "SK2"):
    case(EXPLAIN, key, PS, featureId=key)
case(EXPLAIN, "broken", PS, featureId="H1", onshape={"setup": troubled})
case(EXPLAIN, "unknown", PS, featureId="zz")

# Part outlines

case("get_part_outline", "normal", PS, faults=True)
case("get_part_outline", "without assemblies", PS, includeAssemblies=False, faults=True)
case("get_part_outline", "problems", PS, onshape={"setup": troubled})
case("get_part_outline", "crowded", PS, onshape={"setup": crowded})
case("get_part_outline", "no assemblies", PS, onshape={"answers": {"/elements": []}})
case(
    "get_part_outline",
    "no parts",
    PS,
    onshape={
        "answers": {"/parts/": [], "/featurescript": {"result": fs({"bodies": {}, "created": {}})}}
    },
)

# Mass

case("get_mass_properties", "assembly", ASM, faults=True)
WHOLE = "/assemblies/d/d/w/w/e/asm/massproperties"
case(
    "get_mass_properties",
    "complete",
    ASM,
    onshape={"answers": {WHOLE: mass(1.5, 25.4, -50.8, 0)}},
    faults=True,
)
case("get_mass_properties", "nothing has a mass", ASM, onshape={"answers": {WHOLE: {"bodies": {}}}})
case(
    "get_mass_properties",
    "unnamed",
    ASM,
    onshape={
        "answers": {
            WHOLE: {**mass(1), "massMissingCount": 2},
            "/massproperties": {"bodies": {key: mass(1) for key in ("T", "J/D+", "P")}},
        }
    },
)
case("get_mass_properties", "odd parts", ASM, onshape={"setup": overlapping})
case("get_mass_properties", "part studio", PS, elementType="PARTSTUDIO", faults=True)
case(
    "get_mass_properties",
    "no materials",
    PS,
    elementType="PARTSTUDIO",
    onshape={"answers": {"/massproperties": {}}},
)
case(
    "get_mass_properties",
    "no parts",
    PS,
    elementType="PARTSTUDIO",
    onshape={"answers": {"/parts/": []}},
)

# Fasteners


def fasteners(now: Dict[str, Any]) -> None:
    """Screws of many sizes in the same hole, and some that can't be checked."""
    names = [
        "M4 bolt <1>",
        "Screw M2.5 <1>",
        "Pan head screw #6-32 <1>",
        "Bolt 1/4-20 <2>",
        "Screw <1>",
        "M7 stud <1>",
        "M3.4 screw",
    ]
    for index, name in enumerate(names):
        now["instances"].append(standard(f"b{index}", name, "hw"))
        now["occurrences"].append({"path": [f"b{index}"], "transform": SCREW})
    now["instances"].append(instance("round", "Cube nut M5 <1>", "blank", "P"))
    now["occurrences"].append({"path": ["round"], "transform": moved()})
    overlapping(now)


def blank(onshape: FakeOnshape, body: Any) -> Any:
    return {"result": fs({"P": []})}


case("check_hole_fit", "normal", ASM, faults=True)
case(
    "check_hole_fit",
    "many sizes",
    ASM,
    onshape={"setup": fasteners, "answers": {"/e/blank/featurescript": blank}},
)
case("check_hole_fit", "none", ASM, onshape={"answers": {"/assemblies/": {}}})


def off_center(now: Dict[str, Any]) -> None:
    for item in now["occurrences"]:
        if item["path"] == ["s1"]:
            item["transform"] = [0, 0, 1, 0.019, 0, 1, 0, 0.0009, -1, 0, 0, 0.030, 0, 0, 0, 1]


case("check_hole_fit", "off center", ASM, onshape={"setup": off_center})

HARDWARE = "insert_hardware"
HOLES = [{"partPath": "tube", "faceId": "h90"}, {"partPath": "tube", "faceId": "h180"}]
case(HARDWARE, "list", ASM, copyInstanceId="s1", faults=True)
case(HARDWARE, "list flipped", ASM, copyInstanceId="s1", flip=True, onshape={"setup": overlapping})
case(HARDWARE, "nut", ASM, copyInstanceId="nut")
case(HARDWARE, "insert", ASM, copyInstanceId="s1", holes=HOLES, faults=True)
case(HARDWARE, "flip", ASM, copyInstanceId="s1", holes=[HOLES[0], HOLES[0]], flip=True)
case(
    HARDWARE,
    "not empty",
    ASM,
    copyInstanceId="s1",
    holes=[{"partPath": "tube", "faceId": "h0"}, *HOLES],
)
case(
    HARDWARE,
    "too many",
    ASM,
    copyInstanceId="s1",
    holes=[{"partPath": "tube", "faceId": f"h{i}"} for i in range(101)],
)
case(HARDWARE, "not a fastener", ASM, copyInstanceId="tube", holes=HOLES)
case(HARDWARE, "unknown", ASM, copyInstanceId="zz")
case(
    HARDWARE,
    "no size",
    ASM,
    copyInstanceId="b4",
    onshape={"setup": fasteners, "answers": {"/e/blank/featurescript": blank}},
)
case(
    HARDWARE,
    "no round faces",
    ASM,
    copyInstanceId="round",
    onshape={"setup": fasteners, "answers": {"/e/blank/featurescript": blank}},
)
case(
    HARDWARE,
    "not in a hole",
    ASM,
    copyInstanceId="s1",
    onshape={"setup": lambda now: now["occurrences"][4].update(transform=moved(200))},
)


def without_groups(now: Dict[str, Any]) -> None:
    now["definitions"] = [d for d in now["definitions"] if d["id"] != "g1"]
    now["mates"] = [m for m in now["mates"] if m["featureId"] != "g1"]


case(
    HARDWARE,
    "new group",
    ASM,
    copyInstanceId="s1",
    holes=HOLES,
    onshape={"setup": without_groups},
    faults=True,
)
case(
    HARDWARE,
    "group error",
    ASM,
    copyInstanceId="s1",
    holes=HOLES,
    onshape={"after": {"featureid/g1": bad_groups}},
    faults=True,
)


def shift(now: Dict[str, Any]) -> None:
    now["shift"] = 0.001


def move_copies(now: Dict[str, Any]) -> None:
    for item in now["occurrences"]:
        if item["path"][0].startswith("i"):
            item["transform"] = moved(5)


def move_lid(now: Dict[str, Any]) -> None:
    for item in now["occurrences"]:
        if item["path"][0] == "lid":
            item["transform"] = moved(3, 0, 58)


def extra_part(now: Dict[str, Any]) -> None:
    now["instances"].append(instance("ghost", "Ghost <1>"))
    now["occurrences"].append({"path": ["ghost"], "transform": moved(7)})


COPIES = "/transformedinstances"
case(HARDWARE, "misplaced", ASM, copyInstanceId="s1", holes=HOLES, onshape={"setup": shift})
case(
    HARDWARE,
    "too many appear",
    ASM,
    copyInstanceId="s1",
    holes=HOLES,
    onshape={"after": {COPIES: extra_part}},
)
case(
    HARDWARE,
    "moved when locked",
    ASM,
    copyInstanceId="s1",
    holes=HOLES,
    onshape={"after": {"featureid/g1": move_copies}},
)
case(
    HARDWARE,
    "something else moved",
    ASM,
    copyInstanceId="s1",
    holes=HOLES,
    onshape={"after": {"featureid/g1": move_lid}},
    faults=True,
)

# Many assembly changes

BATCH = "apply_assembly_changes"
SWAP = {
    "deleteFeatureIds": ["m1"],
    "createGroups": [{"name": "Lid", "instanceIds": ["tube", "lid"]}],
}


def after(text: str, change: Any) -> Dict[str, Any]:
    return {"after": {text: change}}


def theirs(states: List[str]) -> List[str]:
    return ["theirs", *states]


def keep_everything(onshape: FakeOnshape, body: Any) -> Any:
    onshape.commit("nothing")
    return {}


case(BATCH, "swap", ASM, **SWAP, faults=True)
case(BATCH, "check only", ASM, **SWAP, checkOnly=True, faults=True)
case(BATCH, "loose parts", ASM, deleteFeatureIds=["m1", "m2", "m3", "g1"])
case(
    BATCH,
    "delete a part with its mate",
    ASM,
    deleteInstanceIds=["washer"],
    deleteFeatureIds=["m2"],
    faults=True,
)
case(BATCH, "delete only a part", ASM, deleteInstanceIds=["washer"], faults=True)
case(
    BATCH,
    "suppress",
    ASM,
    suppressInstanceIds=["nut", "washer"],
    unsuppressInstanceIds=["off"],
    faults=True,
)
case(
    BATCH,
    "all kinds",
    ASM,
    deleteFeatureIds=["m3"],
    deleteInstanceIds=["nut"],
    suppressInstanceIds=["washer"],
    unsuppressInstanceIds=["off"],
    createGroups=[
        {"name": "A", "instanceIds": ["off", "tube"]},
        {"name": "B", "instanceIds": ["lid", "s1"]},
    ],
)
case(
    BATCH,
    "all kinds checked",
    ASM,
    deleteFeatureIds=["m3"],
    deleteInstanceIds=["nut", "s1"],
    suppressInstanceIds=["washer"],
    createGroups=[{"name": "A", "instanceIds": ["tube", "lid"]}],
    checkOnly=True,
    onshape={"setup": crowded},
)
case(BATCH, "nothing", ASM)
case(
    BATCH,
    "wrong",
    ASM,
    deleteFeatureIds=["zz"],
    deleteInstanceIds=["yy", "nut"],
    suppressInstanceIds=["nut", "off"],
    unsuppressInstanceIds=["tube"],
    createGroups=[
        {"name": "A", "instanceIds": ["xx", "nut", "off"]},
        {"name": "B", "instanceIds": ["washer", "nut"]},
    ],
)
case(BATCH, "too many", ASM, deleteFeatureIds=[str(i) for i in range(41)])
case(BATCH, "part moves", ASM, **SWAP, onshape=after("featureid/m1", move_lid), faults=True)
case(
    BATCH,
    "part moves later",
    ASM,
    deleteFeatureIds=["m1", "m2", "m3"],
    createGroups=SWAP["createGroups"],
    onshape=after("POST", move_lid),
    faults=True,
)
case(BATCH, "mate breaks", ASM, **SWAP, onshape=after("DELETE", broken("m2")))
case(BATCH, "part appears", ASM, **SWAP, onshape=after("DELETE", extra_part))
case(BATCH, "group error", ASM, **SWAP, onshape={"answers": {MATES: error_group}}, faults=True)
case(BATCH, "someone else", ASM, **SWAP, onshape={**after("DELETE", move_lid), "history": theirs})
case(
    BATCH,
    "no history",
    ASM,
    **SWAP,
    onshape={**after("DELETE", move_lid), "history": lambda states: []},
)
case(
    BATCH,
    "undo does not work",
    ASM,
    **SWAP,
    onshape={"after": {"DELETE": move_lid, "/restore/": move_lid}},
)
case(
    BATCH,
    "nothing happens",
    ASM,
    deleteInstanceIds=["washer"],
    suppressInstanceIds=["nut"],
    unsuppressInstanceIds=["off"],
    onshape={"answers": {"/modify": keep_everything}},
)
case(BATCH, "empty assembly", ASM, **SWAP, onshape={"answers": {"/assemblies/": {}}})

# Many renames

MANY = "apply_renames"
ALL = {
    "features": [{"featureId": "SK1", "name": "Profile"}, {"featureId": "E/1", "name": " Body "}],
    "parts": [{"partId": "J/D+", "name": "Cover"}],
    "tabName": "Box parts",
}
case(MANY, "normal", PS, **ALL, faults=True)
case(MANY, "check only", PS, **ALL, checkOnly=True, faults=True)
case(
    MANY,
    "same names",
    PS,
    features=[{"featureId": "SK1", "name": "Hole 1"}, {"featureId": "E/1", "name": "Hole 1"}],
    parts=[{"partId": "T", "name": "Lid"}],
)
case(
    MANY,
    "wrong",
    PS,
    features=[
        {"featureId": "zz", "name": "A"},
        {"featureId": "var", "name": "B"},
        {"featureId": "SK1", "name": " "},
        {"featureId": "SK1", "name": "C"},
    ],
    parts=[{"partId": "yy", "name": "D"}],
)
case(MANY, "nothing", PS)
case(MANY, "already so", PS, tabName="Case parts")
case(MANY, "too many", PS, features=[{"featureId": str(i), "name": "A"} for i in range(41)])


def lid_shrinks(now: Dict[str, Any]) -> None:
    now["lid_box"] = [*BOXES["ps"]["J/D+"][:5], 0.003]


def forgets(now: Dict[str, Any]) -> None:
    now["names"]["J/D+"] = "Lid"


case(MANY, "part changes", PS, **ALL, onshape=after("/p/J/D+", lid_shrinks), faults=True)
case(MANY, "feature breaks", PS, **ALL, onshape=after("featureid/E/1", failing("H1")))
case(MANY, "name does not stay", PS, **ALL, onshape=after("/metadata/", forgets))
case(
    MANY,
    "cannot be undone",
    PS,
    **ALL,
    onshape={
        **after("/p/J/D+", lid_shrinks),
        "answers": {
            "/metadata/d/d/w/w/e/ps/p/": lambda onshape, body: (
                onshape.rename("/p/J/D+", body, "d", "w", "ps", "J/D+")
                if body["properties"][0]["value"] == "Cover"
                else Refused(400, {"message": "no"})
            )
        },
    },
)

# Many deletions

DELETE = "delete_features"
case(DELETE, "normal", PS, featureIds=["H1", "E/1", "SK1", "H1"], faults=True)
case(DELETE, "unused", PS, featureIds=["SK2"])
case(DELETE, "check only", PS, featureIds=["SK2", "F1"], checkOnly=True, faults=True)
case(DELETE, "needed", PS, featureIds=["SK1", "E/1", "zz"])
case(DELETE, "nothing", PS, featureIds=[])
case(DELETE, "too many", PS, featureIds=[str(i) for i in range(41)])
case(
    DELETE,
    "breaks another",
    PS,
    featureIds=["SK2", "F1"],
    onshape=after("DELETE", failing("PL")),
    faults=True,
)
case(
    DELETE,
    "someone else",
    PS,
    featureIds=["SK2"],
    onshape={**after("DELETE", failing("PL")), "history": theirs},
)
case(
    DELETE,
    "no state in the answer",
    PS,
    featureIds=["SK2", "F1"],
    onshape={"answers": {"DELETE": lambda onshape, body: onshape.commit("DELETE") and {}}},
    faults=True,
)

# Shapes and numbers, from the unit tests of the Python version

INCH = 0.0254


def shapes(*bodies: Dict[str, Any]) -> Dict[str, Any]:
    return {"answers": {"/tessellatedfaces": {"bodies": list(bodies)}}}


def reversed_box() -> Dict[str, Any]:
    body = copy.deepcopy(hollow_box())
    for face_ in body["faces"]:
        for facet in face_["facets"]:
            facet["vertices"].reverse()
    return body


CUBE = {"plane": "Top", "view": "top", "outputWidth": 200, "outputHeight": 200}
PIN = {"id": "PIN", "faces": box_faces([-INCH / 2] * 3, [INCH / 2] * 3)}
case(SECTION, "hatched with a cavity", PS, **CUBE, onshape=shapes(hollow_box()))
case(SECTION, "below the cavity", PS, **CUBE, position=-0.75, onshape=shapes(hollow_box()))
case(SECTION, "wrong winding", PS, **CUBE, onshape=shapes(reversed_box()))
case(SECTION, "surface", PS, **CUBE, onshape=shapes({**hollow_box(), "bodyType": "SHEET"}))
case(SECTION, "pin in the cavity", PS, **CUBE, onshape=shapes(hollow_box(), PIN))
for index, shade in enumerate(([-1, 0, 0], None, ["?", "?", "?"], [1, 2], "", [300, 20, 5, 9])):
    body = {**hollow_box(), "appearance": {"color": shade}}
    case(SECTION, f"color {index}", PS, **CUBE, onshape=shapes(body))


def random_turn(numbers: random.Random) -> List[List[float]]:
    a, b, c = (numbers.uniform(0, 2 * math.pi) for _ in range(3))
    ca, sa, cb, sb, cc, sc = (f(v) for v in (a, b, c) for f in (math.cos, math.sin))
    return [
        [cb * cc, sa * sb * cc - ca * sc, ca * sb * cc + sa * sc],
        [cb * sc, sa * sb * sc + ca * cc, ca * sb * sc - sa * cc],
        [-sb, sa * cb, ca * cb],
    ]


def random_transform(numbers: random.Random, reach: float) -> List[float]:
    rows = [[*row, numbers.uniform(-reach, reach) * MM] for row in random_turn(numbers)]
    return [value for row in rows for value in row] + [0, 0, 0, 1]


def scattered(seed: int, reach: float) -> Any:
    """Place everything at random, always in the same way for a seed."""

    def change(now: Dict[str, Any]) -> None:
        numbers = random.Random(seed)
        now["instances"].append(instance("copy", "Tube <3>"))
        now["occurrences"].append({"path": ["copy"]})
        for item in now["occurrences"]:
            item["transform"] = random_transform(numbers, reach)

    return {"setup": change}


for seed in range(12):
    case("get_assembly_positions", f"scattered {seed}", ASM, onshape=scattered(seed, 80))
    case("check_assembly_interference", f"scattered {seed}", ASM, onshape=scattered(seed, 40))
    case(
        "check_assembly_interference",
        f"exact scattered {seed}",
        ASM,
        exact=True,
        onshape=scattered(seed, 25),
    )
    case(
        "align_instance_to_face",
        f"scattered {seed}",
        ASM,
        sourceInstanceId="nut",
        targetInstanceId="tube",
        face=("front", "back", "left", "right", "top", "bottom")[seed % 6],
        onshape=scattered(seed, 80),
    )
for seed in range(4):
    case(
        SECTION,
        f"scattered {seed}",
        ASM,
        elementType="ASSEMBLY",
        plane=("Front", "Top", "Right")[seed % 3],
        onshape=scattered(seed, 30),
        **SMALL,
    )
for turn in ([90, 0, 0], [0, 90, 0], [0, -90, 0], [0, 90, 35], [180, 0, 180], [10, 20, 30]):
    angles = dict(zip(("rotateX", "rotateY", "rotateZ"), turn))
    case("transform_instance", f"turned {turn}", ASM, instanceId="lid", **angles)


def pair(first: Any, second: Any, x: float = 0, names: Any = ("a", "b")) -> Dict[str, Any]:
    """Only two parts, with these faces."""
    faces = dict(zip(("one", "two"), (first, second)))

    def change(now: Dict[str, Any]) -> None:
        now["instances"] = [
            instance(key, name, key, "P") for key, name in zip(("one", "two"), names)
        ]
        now["occurrences"] = [
            {"path": ["one"], "transform": moved()},
            {"path": ["two"], "transform": moved(x)},
        ]

    def boxes(key: str) -> Any:
        points = [v for f in faces[key] for t in f["facets"] for v in t["vertices"]]
        ends = [f(p[axis] for p in points) for f in (min, max) for axis in range(3)]
        return {"result": fs({"P": ends})}

    found: Dict[str, Any] = {}
    for key in faces:
        found[f"/e/{key}/featurescript"] = boxes(key)
        found[f"/e/{key}/tessellatedfaces"] = {
            "bodies": [{"id": "P", "bodyType": "SOLID", "faces": faces[key]}]
        }
    return {"setup": change, "answers": found}


for name, parts in {
    "rod in a tube": pair(tube(20, 18, 50), tube(5, 0, 50)),
    "rod in a rod": pair(tube(5, 0, 10), tube(3, 0, 10)),
    "tubes that touch": pair(tube(20, 18, 50), tube(18, 16, 50, turn=0.1)),
    "screw": pair(tube(20, 2.5, 5), tube(3, 0, 10), names=("plate", "M3 screw")),
    "open mesh": pair(tube(5, 0, 10)[:-3], tube(3, 0, 10)),
    "far apart": pair(tube(5, 0, 10), tube(3, 0, 10), x=100),
    "fine rods": pair(tube(20, 0, 50, sides=200), tube(12, 9, 60, sides=150), x=15),
}.items():
    case("check_assembly_interference", f"exact {name}", ASM, exact=True, onshape=parts)


def round_parts(name: str, *holes: Dict[str, Any]) -> Dict[str, Any]:
    """A screw or nut standing on the origin, in a plate with these holes."""

    def change(now: Dict[str, Any]) -> None:
        now["instances"] = [
            instance("one", name, "one", "P"),
            instance("two", "Plate", "two", "P"),
        ]
        now["occurrences"] = [
            {"path": [key], "transform": moved(4, 5, 6)} for key in ("one", "two")
        ]

    screw = [
        cylinder("shaft", 3, [0, 0, 5], [0, 0, 1], 10, False),
        cylinder("head", 5.5, [0, 0, 11.5], [0, 0, 1], 3, False),
    ]
    found = {
        "/e/one/featurescript": {"result": fs({"P": screw})},
        "/e/two/featurescript": {"result": fs({"P": list(holes)})},
    }
    return {"setup": change, "answers": found}


def bore(diameter: float, start_: float, end: float, x: float = 0, **extra: Any) -> Dict[str, Any]:
    middle = [x, 0, (start_ + end) / 2]
    return cylinder(f"{diameter}@{x}", diameter, middle, [0, 0, 1], end - start_, **extra)


for diameter in (2.3, 2.5, 2.9, 3.0, 3.2, 3.6, 4.2):
    case(
        "check_hole_fit",
        f"{diameter} mm",
        ASM,
        onshape=round_parts("M3 screw <1>", bore(diameter, 2, 8)),
    )
half = bore(4, 0, 5, round=False)
for name, parts in {
    "recess": round_parts("M3 screw", bore(3.4, 2, 10), bore(6, 10, 14)),
    "touching": round_parts("Hex nut M3 <1>", bore(3, 13, 16)),
    "beside": round_parts("M3 screw", bore(3.4, 2, 8, x=1)),
    "halves": round_parts("M4 x 5 bolt", half, {**half, "axis": [0, 0, -1]}, bore(9, 0, 5, 20)),
    "groove": round_parts("M4 bolt", half),
    "number size": round_parts("Pan head screw #6-32 <1>", bore(3.7, 2, 8)),
    "odd size": round_parts("M4.5 stud", bore(5, 2, 8)),
    "no size": round_parts("Studs", bore(5, 2, 8)),
}.items():
    case("check_hole_fit", name, ASM, onshape=parts)


def made(before: Dict[str, Any], after_: Dict[str, Any], *faces: Dict[str, Any]) -> Dict[str, Any]:
    """A feature that turned some parts into others and made some faces."""

    def measure(onshape: FakeOnshape, body: Any) -> Any:
        bodies = before if onshape.rollback == 2 else after_
        return {"result": fs({"bodies": bodies, "created": {"E/1": list(faces)}})}

    return {"answers": {"/featurescript": measure}}


def solid(volume: float = 1.0, box_: Any = (0, 0, 0, 4, 4, 1), faces: int = 6) -> Dict[str, Any]:
    return {"volume": volume * INCH**3, "limits": [v * INCH for v in box_], "faces": faces}


def hole(x: float = 0, y: float = 0, radius: float = 0.125, **extra: Any) -> Dict[str, Any]:
    """A vertical cylinder one inch tall, in inches."""
    limits_ = (x - radius, y - radius, 0, x + radius, y + radius, 1)
    return {
        "id": f"F{x}{y}",
        "body": "T",
        "kind": "CYLINDER",
        "radius": radius * INCH,
        "concave": True,
        "axis": [0.0, 0.0, 1.0],
        "origin": [x * INCH, y * INCH, 0],
        "limits": [v * INCH for v in extra.pop("box", limits_)],
        **extra,
    }


FLAT = {"id": "T", "body": "T", "kind": "PLANE", "limits": [0, 0, INCH, INCH, INCH, INCH]}
SLANT = 0.5**0.5
for name, change_ in {
    "same holes": made({}, {"T": solid()}, hole(1), hole(2), FLAT),
    "split hole": made(
        {},
        {"T": solid()},
        hole(1, box=(0.875, -0.125, 0, 1, 0.125, 1)),
        hole(1, box=(1, -0.125, 0, 1.125, 0.125, 1), axis=[0.0, 0.0, -1.0]),
    ),
    "groove": made({}, {"T": solid()}, hole(box=(-0.125, -0.125, 0, 0.125, 0, 1))),
    "outside": made({}, {"T": solid()}, hole(concave=False), {"id": "x", "body": "T"}),
    "slanted hole": made(
        {},
        {"T": solid()},
        hole(box=(-0.6, -0.125, -0.6, 0.6, 0.125, 0.6), axis=[SLANT, 0.0, SLANT]),
    ),
    "corner cut": made({"T": solid(2)}, {"T": solid(1.5), "Q": solid()}, hole(3.5, 3.5)),
    "replaced part": made({"Q": solid()}, {"T": solid()}, FLAT),
    "added material": made({"T": solid(1)}, {"T": solid(2)}),
    "moved": made({"T": solid()}, {"T": solid(box_=(1, 0, 0, 5, 4, 1))}),
    "turned": made({"T": solid()}, {"T": solid(box_=(0, 0, 0, 1, 4, 4))}),
    "other faces": made({"T": solid()}, {"T": solid(faces=9)}),
    "unaffected": made({"T": solid()}, {"T": solid()}),
}.items():
    case(EXPLAIN, name, PS, featureId="E/1", onshape=change_)
