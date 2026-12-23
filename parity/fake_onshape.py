"""A small Onshape with history, for recording what the tools do.

It holds one document with a Part Studio ("ps"), an assembly ("asm") with a subassembly
("lid"), and a Variable Studio ("vs"). The hardware in the assembly comes from another
document. Every change makes a new state, as in Onshape.
"""

from __future__ import annotations

import base64
import copy
import json
import math
import re
from typing import Any, Callable, Dict, List
from urllib.parse import unquote

import httpx

MM = 0.001
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
# A one pixel PNG.
PICTURE = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
ENCODED = "%40scp=w6q%2BM3%2B;MajorDiameter=0.00635+meter;Pitch=0.00127+meter"
NUT_CONFIGURATION = base64.b64encode(ENCODED.encode()).decode().rstrip("=")


def mm(*values: float) -> List[float]:
    return [value * MM for value in values]


def point(values: List[float]) -> Dict[str, Any]:
    return {"btType": "BTVector3d-389", "x": values[0], "y": values[1], "z": values[2]}


def face(key: str, corners: List[List[float]], normal: List[float]) -> Dict[str, Any]:
    """A flat face with four corners, in millimeters."""
    facets = [
        {"vertices": [point(mm(*corners[i])) for i in triangle], "normal": point(normal)}
        for triangle in ((0, 1, 2), (0, 2, 3))
    ]
    return {"id": key, "facets": facets}


def box(
    key: str, low: List[float], high: List[float], inward: bool = False
) -> List[Dict[str, Any]]:
    faces = []
    for axis in range(3):
        for value, sign in ((low[axis], -1), (high[axis], 1)):
            u, v = (axis + 1) % 3, (axis + 2) % 3
            corners = []
            for a, b in ((0, 0), (1, 0), (1, 1), (0, 1)):
                corner = [0.0, 0.0, 0.0]
                corner[axis], corner[u], corner[v] = value, (low, high)[a][u], (low, high)[b][v]
                corners.append(corner)
            if (sign < 0) != inward:
                corners.reverse()
            normal = [0.0, 0.0, 0.0]
            normal[axis] = float(-sign if inward else sign)
            faces.append(face(f"{key}{len(faces)}", corners, normal))
    return faces


def tube(outer: float, inner: float, height: float, sides: int = 32) -> List[Dict[str, Any]]:
    """A tube standing on the origin, with lists instead of named coordinates."""
    angles = [2 * math.pi * i / sides for i in range(sides)] + [0.0]
    sides_, ends = {"out": [], "in": []}, {"top": [], "bottom": []}

    def at(radius: float, angle: float, z: float) -> List[float]:
        return mm(radius * math.cos(angle), radius * math.sin(angle), z)

    def add(facets: List[Any], a: Any, b: Any, c: Any, d: Any, normal: List[float]) -> None:
        facets.extend({"vertices": t, "normal": normal} for t in ([a, b, c], [a, c, d]))

    for a, b in zip(angles, angles[1:]):
        middle = (a + (b or 2 * math.pi)) / 2
        x, y = math.cos(middle), math.sin(middle)
        low, high = 0, height
        o = [at(outer, a, low), at(outer, b, low), at(outer, b, high), at(outer, a, high)]
        i = [at(inner, a, low), at(inner, b, low), at(inner, b, high), at(inner, a, high)]
        add(sides_["out"], *o, [x, y, 0])
        add(sides_["in"], i[1], i[0], i[3], i[2], [-x, -y, 0])
        add(ends["top"], i[3], o[3], o[2], i[2], [0, 0, 1])
        add(ends["bottom"], i[1], o[1], o[0], i[0], [0, 0, -1])
    return [{"id": key, "facets": facets} for key, facets in {**sides_, **ends}.items()]


def color(*rgb: int) -> Dict[str, Any]:
    return {"color": base64.b64encode(bytes(rgb)).decode(), "opacity": 255}


# Geometry by element and part ID.
BODIES: Dict[str, Dict[str, Dict[str, Any]]] = {
    "ps": {
        "T": {"bodyType": "SOLID", "appearance": color(200, 60, 40), "faces": tube(20, 18, 60)},
        "J/D+": {
            "bodyType": "solid",
            "appearance": color(40, 90, 200),
            "faces": box("L", [-20, -20, 0], [20, 20, 4]) + box("C", [-5, -5, 1], [5, 5, 3], True),
        },
        "S": {
            "bodyType": "SHEET",
            "faces": [
                face("sheet", [[30, 0, 0], [50, 0, 0], [50, 0, 30], [30, 0, 30]], [0, -1, 0])
            ],
        },
    },
    "hw": {
        "P": {"bodyType": "SOLID", "faces": box("H", [-1.5, -1.5, -10], [1.5, 1.5, 3])},
    },
    "nut": {
        "P": {"bodyType": "SOLID", "faces": box("N", [-5, -5, 0], [5, 5, 5])},
    },
    "washer": {
        "P": {"bodyType": "SOLID", "faces": box("W", [-4, -4, 0], [4, 4, 1])},
    },
}


def cylinder(
    key: str,
    diameter: float,
    center: List[float],
    axis: List[float],
    length: float,
    concave: bool = True,
    **extra: Any,
) -> Dict[str, Any]:
    return {
        "id": key,
        "radius": diameter / 2 * MM,
        "origin": mm(*center),
        "axis": axis,
        "from": -length / 2 * MM,
        "to": length / 2 * MM,
        "round": True,
        "concave": concave,
        **extra,
    }


def radial(key: str, degrees: float, inward: bool = False, diameter: float = 3.4) -> Dict[str, Any]:
    """A hole through the 2 mm wall of the tube, halfway up."""
    x, y = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    axis = [-x, -y, 0] if inward else [x, y, 0]
    return cylinder(key, diameter, [19 * x, 19 * y, 30], axis, 2)


CYLINDERS: Dict[str, Dict[str, List[Dict[str, Any]]]] = {
    "ps": {
        "T": [
            radial("h0", 0),
            radial("h90", 90),
            radial("h180", 180, inward=True),
            radial("h45", 45),
            radial("wide", 270, diameter=5),
            cylinder("inside", 36, [0, 0, 30], [0, 0, 1], 60),
        ],
        "J/D+": [
            # A hole for the nut's bolt, split into two halves
            cylinder("half1", 6.35, [0, 0, 2], [0, 0, 1], 4, round=False),
            cylinder("half2", 6.35, [0, 0, 2], [0, 0, -1], 4, round=False),
            cylinder("corner", 2, [15, 15, 2], [0, 0, 1], 4, round=False),
        ],
    },
    "hw": {
        "P": [
            cylinder("shaft", 3, [0, 0, 0], [0, 0, 1], 10, concave=False),
            cylinder("head", 5.5, [0, 0, 6.5], [0, 0, 1], 3, concave=False),
        ]
    },
    "nut": {"P": [cylinder("thread", 6.35, [0, 0, 2.5], [0, 0, 1], 5)]},
    "washer": {"P": [cylinder("washer", 3.2, [0, 0, 0.5], [0, 0, 1], 1)]},
}


def limits(low: List[float], high: List[float]) -> List[float]:
    return mm(*low, *high)


BOXES: Dict[str, Dict[str, List[float]]] = {
    "ps": {"T": limits([-20, -20, 0], [20, 20, 60]), "J/D+": limits([-20, -20, 0], [20, 20, 4])},
    "hw": {"P": limits([-2.75, -2.75, -5], [2.75, 2.75, 8])},
    "nut": {"P": limits([-5, -5, 0], [5, 5, 5])},
    "washer": {"P": limits([-4, -4, 0], [4, 4, 1])},
}


def fs(value: Any) -> Any:
    """Wrap a value as FeatureScript results are."""
    if isinstance(value, dict):
        content = [{"key": fs(k), "value": fs(v)} for k, v in value.items()]
        return {"btType": "com.belmonttech.serialize.fsvalue.BTFSValueMap", "value": content}
    if isinstance(value, list):
        content = [fs(item) for item in value]
        return {"btType": "com.belmonttech.serialize.fsvalue.BTFSValueArray", "value": content}
    if value is None:
        return None
    kind = {bool: "Boolean", str: "String"}.get(type(value), "Number")
    return {"btType": f"com.belmonttech.serialize.fsvalue.BTFSValue{kind}", "value": value}


def quantity(key: str, expression: str) -> Dict[str, Any]:
    return {"btType": "BTMParameterQuantity-147", "parameterId": key, "expression": expression}


def feature(
    key: str, name: str, kind: str, *parameters: Dict[str, Any], **extra: Any
) -> Dict[str, Any]:
    return {
        "btType": "BTMFeature-134",
        "featureId": key,
        "name": name,
        "featureType": kind,
        "suppressed": False,
        "parameters": list(parameters),
        **extra,
    }


def uses(*keys: str) -> Dict[str, Any]:
    queries = [{"btType": "BTMIndividualSketchRegionQuery-140", "featureId": key} for key in keys]
    return {"btType": "BTMParameterQueryList-148", "parameterId": "entities", "queries": queries}


def enum(key: str, value: str) -> Dict[str, Any]:
    return {"btType": "BTMParameterEnum-145", "parameterId": key, "value": value}


def boolean(key: str, value: bool) -> Dict[str, Any]:
    return {"btType": "BTMParameterBoolean-144", "parameterId": key, "value": value}


FEATURES = [
    feature("var", "###wall = #value", "assignVariable", quantity("value", "2 mm")),
    feature("SK1", "Sketch 1", "newSketch"),
    feature(
        "E/1",
        "Extrude 1",
        "extrude",
        enum("bodyType", "SOLID"),
        enum("operationType", "NEW"),
        uses("SK1"),
        quantity("depth", "60 mm"),
        quantity("thickness", "1 mm"),
        boolean("hasDraft", False),
        quantity("draftAngle", "3 deg"),
    ),
    feature(
        "H1",
        "Hole 1",
        "hole",
        {"btType": "BTMParameterString-149", "parameterId": "note", "value": "drill"},
        quantity("holeDiameterV2", "3 mm"),
        quantity("holeDiameterV3", "3.4 mm"),
        quantity("tapClearance", "9 mm"),
        {
            "btType": "BTMParameterQueryList-148",
            "parameterId": "scope",
            "queries": [{"queryString": 'query=qCreatedBy(makeId("E/1"), EntityType.BODY);'}],
        },
    ),
    feature("PL", "Lid plate", "extrude", enum("operationType", "NEW"), quantity("depth", "4 mm")),
    feature("F1", "Fillet 1", "fillet", quantity("radius", "0.5 mm"), suppressed=True),
    feature("SK2", "Unused sketch", "newSketch"),
]


def flat(key: str, body: str, low: List[float], high: List[float]) -> Dict[str, Any]:
    return {"id": key, "body": body, "limits": limits(low, high), "kind": "PLANE"}


def round_face(key: str, body: str, x: float, radius: float, concave: bool) -> Dict[str, Any]:
    return {
        "id": key,
        "body": body,
        "limits": limits([x - radius, -radius, 0], [x + radius, radius, 60]),
        "kind": "CYLINDER",
        "radius": radius * MM,
        "origin": mm(x, 0, 0),
        "axis": [0.0, 0.0, 1.0],
        "concave": concave,
    }


CREATED: Dict[str, List[Dict[str, Any]]] = {
    "E/1": [
        round_face("out", "T", 0, 20, False),
        round_face("in", "T", 0, 18, True),
        flat("top", "T", [-20, -20, 60], [20, 20, 60]),
        flat("bottom", "T", [-20, -20, 0], [20, 20, 0]),
    ],
    "H1": [round_face("h1", "T", 15, 1.7, True), round_face("h2", "T", -15, 1.7, True)],
    "PL": [flat(f"L{i}", "J/D+", [-20, -20, 4], [20, 20, 4]) for i in range(6)]
    + [{"id": "odd", "body": "J/D+", "limits": limits([0, 0, 0], [1, 1, 1])}],
}


def instance(
    key: str, name: str, element: str = "ps", part: str = "T", **extra: Any
) -> Dict[str, Any]:
    return {
        "id": key,
        "name": name,
        "type": "Part",
        "documentId": "d",
        "documentMicroversion": "mv",
        "elementId": element,
        "partId": part,
        "fullConfiguration": "default",
        "configuration": "default",
        "suppressed": False,
        **extra,
    }


def standard(key: str, name: str, element: str, **extra: Any) -> Dict[str, Any]:
    extra = {"documentId": "std", "documentVersion": "v9", "isStandardContent": True, **extra}
    return instance(key, name, element, "P", **extra)


def mate(
    key: str, name: str, *members: str, kind: str = "FASTENED", **extra: Any
) -> Dict[str, Any]:
    data = {
        "name": name,
        "mateType": kind,
        "matedEntities": [{"matedOccurrence": [m]} for m in members],
    }
    return {"id": key, "featureType": "mate", "featureData": data, "suppressed": False, **extra}


def group(key: str, name: str, *members: str, **extra: Any) -> Dict[str, Any]:
    data = {"name": name, "occurrences": [{"occurrence": [m]} for m in members]}
    return {
        "id": key,
        "featureType": "mateGroup",
        "featureData": data,
        "suppressed": False,
        **extra,
    }


def listed(definition: Dict[str, Any]) -> Dict[str, Any]:
    """The same mate or group as it is in the feature list."""
    data = definition["featureData"]
    shared = {
        "featureId": definition["id"],
        "featureType": definition["featureType"],
        "name": data["name"],
        "suppressed": definition["suppressed"],
    }
    if definition["featureType"] == "mateGroup":
        queries = [
            {"btType": "BTMIndividualOccurrenceQuery-626", "path": item["occurrence"]}
            for item in data["occurrences"]
        ]
        parameter = {
            "btType": "BTMParameterQueryWithOccurrenceList-67",
            "parameterId": "occurrencesQuery",
            "queries": queries,
        }
        return {"btType": "BTMMateGroup-65", **shared, "parameters": [parameter]}
    return {
        "btType": "BTMMate-64",
        "typeName": "mate",
        **shared,
        "parameters": [enum("mateType", data["mateType"]), quantity("limit", "5 mm")],
    }


def moved(x: float = 0, y: float = 0, z: float = 0, turn: float = 0.0) -> List[float]:
    c, s = math.cos(math.radians(turn)), math.sin(math.radians(turn))
    return [c, -s, 0, x * MM, s, c, 0, y * MM, 0, 0, 1, z * MM, 0, 0, 0, 1]


# The screw's own axis is Z, with its head at the far end. This lays it along X in the tube.
SCREW = [0, 0, 1, 19 * MM, 0, 1, 0, 0, -1, 0, 0, 30 * MM, 0, 0, 0, 1]


def start() -> Dict[str, Any]:
    """The document before any change."""
    definitions = [
        mate("m1", "Fastened 1", "tube", "lid"),
        mate("m2", "Slider 1", "washer", "tube", kind="SLIDER"),
        mate("m3", "Loose", "nut", kind="REVOLUTE"),
        group("g1", "Tube stuff", "tube", "s1"),
    ]
    return {
        "names": {"document": "Case", "ps": "Case parts", "T": "Tube", "J/D+": "Lid", "S": "Sheet"},
        "features": copy.deepcopy(FEATURES),
        "states": {"SK2": {"featureStatus": "WARNING"}},
        "instances": [
            instance("tube", "Tube <1>"),
            instance("lid", "Lid <1>", "lid", None, type="Assembly"),
            standard(
                "s1",
                "Socket screw M3x10 <1>",
                "hw",
                configuration="len=10+mm;x=1",
                fullConfiguration="len=10+mm;x=1",
            ),
            standard("nut", "Hex nut 1/4-20 <1>", "nut", fullConfiguration=NUT_CONFIGURATION),
            standard("washer", "Plain washer M3 <1>", "washer"),
            instance("off", "Tube <2>", suppressed=True),
        ],
        "occurrences": [
            {"path": ["tube"], "transform": IDENTITY, "fixed": True, "hidden": False},
            {"path": ["lid"], "transform": moved(z=58)},
            {"path": ["lid", "1"], "transform": moved(z=58, turn=30)},
            {"path": ["lid", "2"], "transform": moved(100, 5, 58), "hidden": True},
            {"path": ["s1"], "transform": SCREW},
            {"path": ["nut"], "transform": moved(1, 0, 60)},
            {"path": ["washer"], "transform": moved(60, 0, 0, 90)},
            {"path": ["off"], "transform": moved(200)},
        ],
        "definitions": definitions,
        "mates": [listed(item) for item in definitions],
        "mate_states": {key: {"featureStatus": "OK"} for key in ("m1", "m2", "m3", "g1")},
        "connectors": [],
    }


SUBASSEMBLY = {
    "documentId": "d",
    "documentMicroversion": "mv",
    "elementId": "lid",
    "fullConfiguration": "default",
    "instances": [
        instance("1", "Lid plate <1>", part="J/D+"),
        instance("2", "Spare <1>", part="J/D+"),
    ],
    "features": [mate("in", "Inner mate", "1", "2")],
}

ELEMENTS = [
    {"id": "ps", "name": "Case parts", "type": "Part Studio", "dataType": "onshape/partstudio"},
    {"id": "ps2", "name": "Other PARTS", "type": "PARTSTUDIO"},
    {"id": "asm", "name": "Case", "type": "Assembly", "dataType": "onshape/assembly"},
    {"id": "lid", "name": "Case", "type": "ASSEMBLY"},
    {"id": "pdf", "name": "Notes", "type": "BLOB", "dataType": "application/pdf"},
    {"id": "vs", "name": "Sizes", "type": "VARIABLESTUDIO"},
]


def document(key: str = "d", **extra: Any) -> Dict[str, Any]:
    return {
        "id": key,
        "name": "Case",
        "createdAt": "2025-01-02T03:04:05.678+00:00",
        "modifiedAt": "2026-02-03T04:05:06Z",
        "owner": {"id": "o1", "name": "Ann"},
        "public": False,
        "thumbnail": {"href": "http://x/y"},
        **extra,
    }


VARIABLES = [
    {
        "variableStudioReference": None,
        "variables": [
            {"name": "width", "expression": "10 in", "type": "LENGTH", "description": "Of the lid"},
            {"name": "angle", "expression": "45 deg"},
        ],
    },
    {"variableStudioReference": "x"},
]


def surface(kind: str, **extra: Any) -> Dict[str, Any]:
    return {"type": kind, **extra}


def plane(key: str, normal: List[float], origin: List[float]) -> Dict[str, Any]:
    return {"id": key, "surface": surface("PLANE", normal=point(normal), origin=point(origin))}


BODY_DETAILS = {
    "bodies": [
        {
            "id": "J/D+",
            "type": "solid",
            "faces": [
                plane("fx", [1, 0, 0], [0.02, 0, 0]),
                plane("fy", [0, 1, 0], [0, 0.03, 0]),
                plane("fz", [0, 0, 1], [0, 0, 0.004]),
                plane("bx", [-1, 0, 0], [-0.02, 0, 0]),
                plane("by", [0, -1, 0], [0, -0.03, 0]),
                plane("bz", [0, 0, -1], [0, 0, 0]),
                {"id": "hole", "surface": surface("CYLINDER", radius=0.0017)},
            ],
        },
        {
            "id": "T",
            "type": "solid",
            "faces": [
                plane("top", [0, 0, 1], [0, 0, 0.06]),
                plane("slant", [0.6, 0, 0.8], [0.0012345678, -0.5, 1e-9]),
                {"id": "out", "surface": surface("CYLINDER", radius=0.02)},
                {"id": "odd", "surface": surface("SPLINE")},
                {"id": "none"},
            ],
        },
        {"id": "empty"},
    ]
}

NAMED_VIEWS = {
    "namedViews": {
        "Cut": {
            "sectionPlanes": [{"center": point([0, 0, 0.03]), "normal": point([0, 0, 1])}],
            "viewMatrix": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0.5, 1],
        },
        "Corner": {
            "sectionPlanes": [
                {"center": [0, 0, 0.03], "normal": [0, 0, 1]},
                {"center": [0, 0, 0], "normal": [0, 1, 0]},
            ],
            "viewMatrix": [0.6, -0.8, 0, 1, 0.8, 0.6, 0, 2, 0, 0, 1, 3, 0, 0, 0, 1],
        },
        "Plain": {"sectionPlanes": [], "viewMatrix": IDENTITY},
    }
}


def mass(kilograms: float, *center: float) -> Dict[str, Any]:
    return {
        "hasMass": True,
        "mass": [kilograms, kilograms * 0.9, kilograms * 1.1],
        "centroid": [*mm(*center), 9, 9, 9, 9, 9, 9],
        "massMissingCount": 0,
    }


NO_MASS = {"hasMass": False, "mass": [0, 0, 0], "centroid": [0] * 9, "massMissingCount": 1}


class Refused(Exception):
    def __init__(self, status: int, body: Any = None, **headers: str):
        self.status, self.body, self.headers = status, body, headers


Hook = Callable[[Dict[str, Any]], None]


class FakeOnshape:
    """Answers requests, and remembers what they change.

    `answers` replaces the answer to requests whose method and path contain a text. `after` changes
    the document along with the edits whose method and path contain a text, to break something.
    """

    def __init__(
        self,
        setup: Hook | None = None,
        answers: Dict[str, Any] | None = None,
        after: Dict[str, Hook] | None = None,
        history: Callable[[List[str]], List[str]] = lambda states: states,
    ):
        self.now = start()
        if setup:
            setup(self.now)
        self.answers = answers or {}
        self.after = after or {}
        self.history = history
        self.states = {"s0": copy.deepcopy(self.now)}
        self.order = ["s0"]

    def commit(self, call: str) -> str:
        for text, change in self.after.items():
            if text in call:
                change(self.now)
        self.order.append(f"s{len(self.order)}")
        self.states[self.order[-1]] = copy.deepcopy(self.now)
        return self.order[-1]

    def answer(self, request: httpx.Request) -> Any:
        path = unquote(request.url.raw_path.decode().split("?")[0])
        call = f"{request.method} {path}"
        body = json.loads(request.content) if request.content else None
        self.rollback = int(request.url.params.get("rollbackBarIndex", -1))
        for text, answer in self.answers.items():
            if text in call:
                if callable(answer):
                    answer = answer(self, body)
                if isinstance(answer, Exception):
                    raise answer
                return answer
        for pattern, method in self.ROUTES:
            match = re.fullmatch(pattern, call)
            if match:
                return method(self, call, body, *match.groups())
        raise Refused(404, {"message": "Not found.", "status": 404})

    # Documents

    def documents(self, call: str, body: Any) -> Any:
        items = [
            document(),
            document("d2", name="Ünïcode ✓", owner={"id": "o2"}, description="Two\nlines"),
            document("d3", name="No owner", owner={}, createdAt="2025-06-07T08:09:10.123456-04:00"),
            {"id": "broken", "name": None},
        ]
        return {"items": items}

    def get_document(self, call: str, body: Any, did: str) -> Any:
        return document(did, name=self.now["names"]["document"], description="A case")

    def rename_document(self, call: str, body: Any, did: str) -> Any:
        self.now["names"]["document"] = body["name"]
        self.commit(call)
        return {}

    def create_document(self, call: str, body: Any) -> Any:
        return document("new", name=body["name"], description=body.get("description"))

    def workspaces(self, call: str, body: Any, did: str) -> Any:
        return [{"id": "w", "name": "Main", "isMain": True}, {"id": "w2", "name": "Try"}]

    def elements(self, call: str, body: Any, did: str, wid: str) -> Any:
        if wid == "w2":
            return []
        names = self.now["names"]
        return [{**item, "name": names.get(item["id"], item["name"])} for item in ELEMENTS]

    def microversion(self, call: str, body: Any, did: str, wid: str) -> Any:
        return {"microversion": self.order[-1]}

    def get_history(self, call: str, body: Any, did: str, wid: str) -> Any:
        states = self.history(list(reversed(self.order)))
        return [
            {
                "microversionId": state,
                "date": f"2026-01-{len(states) - i:02}T00:00:00Z",
                "description": "" if state == "s0" else f"Edit {state}",
            }
            for i, state in enumerate(states)
        ]

    def restore(self, call: str, body: Any, did: str, wid: str, state: str) -> Any:
        self.now = copy.deepcopy(self.states[state])
        self.commit(call)
        return {}

    def create_version(self, call: str, body: Any, did: str) -> Any:
        return {"id": "v1", "name": body["name"], "microversion": self.order[-1]}

    def create_tab(self, call: str, body: Any, did: str, wid: str) -> Any:
        return {"id": "tab1", "name": body["name"]}

    # Variables

    def variables(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        return VARIABLES

    def set_variables(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        return None

    # Part Studios

    def features(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        return {
            "btType": "BTFeatureListResponse-2457",
            "features": self.now["features"],
            "featureStates": self.now["states"],
            "serializationVersion": "1.2.5",
            "sourceMicroversion": self.order[-1],
            "libraryVersion": 2500,
        }

    def add_feature(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        made = body.get("feature", body)
        key = f"new{len(self.now['features'])}"
        self.now["features"].append({**made, "featureId": key})
        state = {"featureStatus": "OK"}
        answer = {"feature": {**made, "featureId": key}, "featureState": state}
        return {**answer, "sourceMicroversion": self.commit(call)}

    def update_feature(self, call: str, body: Any, did: str, wid: str, eid: str, key: str) -> Any:
        features = self.now["features"]
        features[:] = [body["feature"] if f["featureId"] == key else f for f in features]
        self.commit(call)
        return {"featureState": self.now["states"].get(key, {"featureStatus": "OK"})}

    def delete_feature(self, call: str, body: Any, did: str, wid: str, eid: str, key: str) -> Any:
        features = self.now["features"]
        features[:] = [f for f in features if f["featureId"] != key]
        return {"sourceMicroversion": self.commit(call)}

    def parts(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        names = self.now["names"]
        return [
            {"partId": "T", "name": names["T"], "bodyType": "solid", "state": "IN_PROGRESS"},
            {"partId": "J/D+", "name": names["J/D+"], "bodyType": "solid"},
            {"partId": "S", "name": names["S"], "bodyType": "sheet"},
        ]

    def bounding_box(self, call: str, body: Any, did: str, wid: str, eid: str, part: str) -> Any:
        keys = ("lowX", "lowY", "lowZ", "highX", "highY", "highZ")
        return dict(zip(keys, BOXES[eid][part]))

    def body_details(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        return BODY_DETAILS

    def tessellated(self, call: str, body: Any, did: str, state: str, eid: str) -> Any:
        return {"bodies": [{"id": key, **found} for key, found in BODIES[eid].items()]}

    def measure(self, script: str) -> Any:
        ids = json.loads(re.search(r"for \(var featureId in (\[.*?\])\)", script)[1])
        made = {f["featureId"] for f in self.now["features"]}
        bodies = {}
        if "E/1" in made and self.rollback != 0:
            volume = 1e-5 * (1 if self.rollback in (1, 2, 3) else 0.98)
            faces = 4 if self.rollback in (1, 2, 3) else 8
            bodies["T"] = {"faces": faces, "volume": volume, "limits": BOXES["ps"]["T"]}
        if "PL" in made and self.rollback in (-1, 5, 6, 7):
            box_ = self.now.get("lid_box", BOXES["ps"]["J/D+"])
            bodies["J/D+"] = {"faces": 12, "volume": 6.2e-6, "limits": box_}
        if self.rollback in (1, 2):
            bodies = {}
        bodies["S"] = {"faces": 1}
        return {"bodies": bodies, "created": {key: CREATED.get(key, []) for key in ids}}

    def featurescript(self, call: str, body: Any, did: str, state: str, eid: str) -> Any:
        script = body["script"]
        if "featureId in" in script:
            found = self.measure(script)
        elif "getFeatureError" in script:
            found = self.now.get("reason", "")
        elif "var parts = {}" in script:
            found = CYLINDERS[eid]
        elif "var boxes = {}" in script:
            return {"result": fs(BOXES[eid])}
        elif "EntityType.EDGE" in script:
            found = ["JHe"]
        else:
            found = {
                "number": 1.0,
                "small": 1e-7,
                "big": 1e16,
                "text": 'é "quoted"',
                "list": [1, None],
            }
        return {"btType": "BTFeatureScriptEvalResponse-1859", "result": fs(found), "notices": []}

    def part_mass(self, call: str, body: Any, did: str, state: str, eid: str) -> Any:
        known = {"T": mass(0.0123, 0, 0, 30), "J/D+": mass(0.007, 1, 2, 2), "S": NO_MASS}
        return {"bodies": known if eid == "ps" else {"P": NO_MASS}}

    def views(self, call: str, body: Any, kind: str, did: str, eid: str) -> Any:
        return NAMED_VIEWS

    def shaded(self, call: str, body: Any, kind: str, did: str, wid: str, eid: str) -> Any:
        return {"images": [PICTURE]}

    # Assemblies

    def definition(self, call: str, body: Any, did: str, state: str, eid: str) -> Any:
        now = self.states[state[2:]] if state.startswith("m/") else self.now
        root = {
            "instances": now["instances"],
            "occurrences": now["occurrences"],
            "features": now["definitions"],
            "mateConnectors": now["connectors"],
        }
        if eid == "lid":
            root = {"instances": SUBASSEMBLY["instances"], "features": [], "occurrences": []}
            return {"rootAssembly": root}
        return {"rootAssembly": root, "subAssemblies": [SUBASSEMBLY], "parts": []}

    def mates(self, call: str, body: Any, did: str, state: str, eid: str) -> Any:
        now = self.states[state[2:]] if state.startswith("m/") else self.now
        return {
            "features": now["mates"],
            "featureStates": now["mate_states"],
            "serializationVersion": "1.2.5",
            "sourceMicroversion": self.order[-1],
            "libraryVersion": 2500,
        }

    def add_mate(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        made = body.get("feature", body)
        key = f"new{len(self.now['mates'])}"
        made = {**made, "featureId": key}
        if made.get("btType") == "BTMMateGroup-65":
            members = [q["path"][0] for q in made["parameters"][0]["queries"]]
            self.now["definitions"].append(group(key, made["name"], *members))
        elif made.get("featureType") == "mateConnector":
            system = {
                "origin": [0.0254, 0, 0.0127],
                "xAxis": [0, 1, 0],
                "yAxis": [0, 0, 1],
                "zAxis": [1, 0, 0],
            }
            data = {"name": made["name"], "mateConnectorCS": system}
            self.now["definitions"].append(
                {"id": key, "featureType": "mateConnector", "featureData": data}
            )
        self.now["mates"].append(made)
        self.now["mate_states"][key] = {"featureStatus": "OK"}
        state = self.commit(call)
        answer = {"feature": made, "featureState": self.now["mate_states"][key]}
        return {**answer, "sourceMicroversion": state}

    def update_mate(self, call: str, body: Any, did: str, wid: str, eid: str, key: str) -> Any:
        changed = body["feature"]
        self.now["mates"][:] = [changed if m["featureId"] == key else m for m in self.now["mates"]]
        if changed["btType"] == "BTMMateGroup-65":
            members = [q["path"][0] for q in changed["parameters"][0]["queries"]]
            self.now["definitions"][:] = [
                group(key, changed["name"], *members) if d["id"] == key else d
                for d in self.now["definitions"]
            ]
        self.commit(call)
        return {"featureState": self.now["mate_states"].get(key)}

    def delete_mate(self, call: str, body: Any, did: str, wid: str, eid: str, key: str) -> Any:
        self.now["mates"][:] = [m for m in self.now["mates"] if m["featureId"] != key]
        self.now["definitions"][:] = [d for d in self.now["definitions"] if d["id"] != key]
        self.now["mate_states"].pop(key, None)
        return {"sourceMicroversion": self.commit(call)}

    def add_instance(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        self.commit(call)
        return {"id": "added", "name": "Tube <3>"}

    def modify(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        now, gone = self.now, body["deleteInstances"]
        now["instances"] = [i for i in now["instances"] if i["id"] not in gone]
        now["occurrences"] = [o for o in now["occurrences"] if o["path"][0] not in gone]
        for item in now["instances"]:
            if item["id"] in body["suppressInstances"] + body["unsuppressInstances"]:
                item["suppressed"] = item["id"] in body["suppressInstances"]
        for item in now["definitions"]:
            members = [
                e["matedOccurrence"][0] for e in item["featureData"].get("matedEntities", [])
            ]
            if set(members) & {*gone, *body["suppressInstances"]}:
                now["mate_states"][item["id"]] = {"featureStatus": "ERROR"}
        self.commit(call)
        return {}

    def insert_copies(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        for item in body["transformGroups"]:
            key = f"i{len(self.now['instances'])}"
            made = standard(key, f"Socket screw M3x10 <{key}>", "hw")
            self.now["instances"].append(made)
            shift = self.now.get("shift", 0.0)
            placed = list(item["transform"])
            placed[3] += shift
            self.now["occurrences"].append({"path": [key], "transform": placed})
        self.commit(call)
        return {}

    def transform(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        self.commit(call)
        return {}

    def assembly_mass(self, call: str, body: Any, did: str, wid: str, eid: str) -> Any:
        return {"bodies": {"-all-": {**mass(0.0193, 1, 2, 30), "massMissingCount": 3}}}

    # Everything else

    def rename(self, call: str, body: Any, did: str, wid: str, eid: str, part: str | None) -> Any:
        self.now["names"][part or eid] = body["properties"][0]["value"]
        self.commit(call)
        return {"properties": [{"propertyId": "x", "status": "SUCCEEDED"}]}

    def translate(self, call: str, body: Any, kind: str, did: str, wid: str, eid: str) -> Any:
        return {"id": "t1", "requestState": "ACTIVE"}

    def translation(self, call: str, body: Any, key: str) -> Any:
        return {"requestState": "DONE", "documentId": "d", "resultExternalDataIds": ["f1"]}

    def file(self, call: str, body: Any, did: str, key: str) -> Any:
        return b"solid lid\nendsolid lid\n"

    DWE = r"d/([^/]+)/w/([^/]+)/e/([^/]+)"
    ANY = r"d/([^/]+)/([wmv]/[^/]*)/e/([^/]+)"
    ROUTES = [
        (r"GET /api/v6/documents", documents),
        (r"GET /api/v6/documents/([^/]+)", get_document),
        (r"POST /api/v10/documents/([^/]+)", rename_document),
        (r"POST /api/v10/documents", create_document),
        (r"GET /api/v6/documents/d/([^/]+)/workspaces", workspaces),
        (r"GET /api/v6/documents/d/([^/]+)/w/([^/]+)/elements", elements),
        (r"GET /api/v6/documents/d/([^/]+)/w/([^/]+)/currentmicroversion", microversion),
        (r"GET /api/v6/documents/d/([^/]+)/w/([^/]+)/documenthistory", get_history),
        (r"POST /api/v6/documents/([^/]+)/w/([^/]+)/restore/m/([^/]+)", restore),
        (r"POST /api/v6/documents/d/([^/]+)/versions", create_version),
        (r"GET /api/v6/documents/d/([^/]+)/externaldata/([^/]+)", file),
        (r"POST /api/v9/(?:partstudios|assemblies)/d/([^/]+)/w/([^/]+)", create_tab),
        (r"POST /api/variables/d/([^/]+)/w/([^/]+)/variablestudio", create_tab),
        (rf"GET /api/variables/{DWE}/variables", variables),
        (rf"POST /api/variables/{DWE}/variables", set_variables),
        (rf"GET /api/v9/partstudios/{DWE}/features", features),
        (rf"POST /api/v9/partstudios/{DWE}/features", add_feature),
        (rf"POST /api/v9/partstudios/{DWE}/features/featureid/(.+)", update_feature),
        (rf"DELETE /api/v9/partstudios/{DWE}/features/featureid/(.+)", delete_feature),
        (rf"GET /api/v9/parts/{DWE}", parts),
        (rf"GET /api/v6/parts/{DWE}/partid/(.+)/boundingboxes", bounding_box),
        (rf"GET /api/v9/partstudios/{DWE}/bodydetails", body_details),
        (rf"GET /api/v10/partstudios/{ANY}/tessellatedfaces", tessellated),
        (rf"POST /api/v8/partstudios/{ANY}/featurescript", featurescript),
        (rf"GET /api/v10/partstudios/{ANY}/massproperties", part_mass),
        (r"GET /api/v10/(\w+)/d/([^/]+)/e/([^/]+)/namedViews", views),
        (rf"GET /api/v10/(\w+)/{DWE}/shadedviews", shaded),
        (rf"GET /api/v9/assemblies/{ANY}", definition),
        (rf"GET /api/v9/assemblies/{ANY}/features", mates),
        (rf"POST /api/v9/assemblies/{DWE}/features", add_mate),
        (rf"POST /api/v9/assemblies/{DWE}/features/featureid/(.+)", update_mate),
        (rf"DELETE /api/v9/assemblies/{DWE}/features/featureid/(.+)", delete_mate),
        (rf"POST /api/v9/assemblies/{DWE}/instances", add_instance),
        (rf"POST /api/v9/assemblies/{DWE}/modify", modify),
        (rf"POST /api/v9/assemblies/{DWE}/transformedinstances", insert_copies),
        (rf"POST /api/v9/assemblies/{DWE}/occurrencetransforms", transform),
        (rf"GET /api/v10/assemblies/{DWE}/massproperties", assembly_mass),
        (rf"POST /api/v9/metadata/{DWE}(?:/p/(.+))?", rename),
        (rf"POST /api/v11/(\w+)/{DWE}/translations", translate),
        (r"GET /api/v6/translations/([^/]+)", translation),
    ]

    def handle(self, request: httpx.Request) -> httpx.Response:
        try:
            answer = self.answer(request)
        except Refused as refusal:
            body = (
                refusal.body
                if refusal.body is not None
                else {"message": "Refused", "status": refusal.status}
            )
            return httpx.Response(refusal.status, json=body, headers=refusal.headers)
        if answer is None:
            return httpx.Response(200)
        if isinstance(answer, bytes):
            return httpx.Response(200, content=answer)
        return httpx.Response(200, json=answer)
