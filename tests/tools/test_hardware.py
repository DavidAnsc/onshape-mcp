"""Tests for copying screws and nuts into other holes."""

import copy
import math
from unittest.mock import AsyncMock, patch

import httpx
import numpy as np
import pytest

from onshape_mcp.analysis.hardware import _turn
from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.server import call_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
MM = 0.001


def cylinder(key, diameter, center, axis, length, concave=True):
    """A cylinder around the middle of its axis, in millimeters."""
    return {
        "id": key,
        "radius": diameter / 2 * MM,
        "origin": [v * MM for v in center],
        "axis": list(axis),
        "from": -length / 2 * MM,
        "to": length / 2 * MM,
        "round": True,
        "concave": concave,
    }


def radial(key, degrees, inward=False):
    """A 3.4 mm hole through the 2 mm wall of a tube with a middle radius of 19 mm."""
    x, y = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    return cylinder(key, 3.4, (19 * x, 19 * y, 0), (-x, -y, 0) if inward else (x, y, 0), 2)


# The screw's own axis is Z with its head at the far end, placed along X in the tube.
SCREW = [cylinder("shaft", 3, (0, 0, 0), (0, 0, 1), 10, concave=False)]
ALONG_X = [0, 0, 1, 19 * MM, 0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 0, 1]


class FakeAssembly:
    def __init__(self):
        self.names = {"tube": "Tube", "s1": "M3 screw <1>"}
        self.where = {"tube": IDENTITY, "s1": ALONG_X}
        self.faces = {
            "tube": [radial("h0", 0), radial("h90", 90), radial("h180", 180, inward=True)],
            "s1": SCREW,
        }
        self.box = 20
        self.features = []
        self.states = {"s0": self.snapshot()}
        self.order = ["s0"]
        self.shift = 0.0
        self.group_status = "OK"
        self.insert_error = None
        self.restored = False

    def snapshot(self):
        return copy.deepcopy((self.names, self.where, self.features))

    def commit(self):
        self.order.append(f"s{len(self.order)}")
        self.states[self.order[-1]] = self.snapshot()

    async def definition(self, *_, params=None, microversion_id=None):
        names, where, _ = self.states[microversion_id]
        return {
            "rootAssembly": {
                "instances": [
                    {
                        "id": key,
                        "name": name,
                        "type": "Part",
                        "documentId": "d",
                        "elementId": "tube" if key == "tube" else "s1",
                        "partId": "P",
                    }
                    for key, name in names.items()
                ],
                "occurrences": [{"path": [key], "transform": t} for key, t in where.items()],
            }
        }

    async def feature_list(self, *_, microversion_id=None):
        features = self.states[microversion_id][2] if microversion_id else self.features
        return {"features": features}

    async def insert(self, d, w, e, instance, transforms):
        if self.insert_error:
            raise self.insert_error
        for transform in transforms:
            key = f"s{len(self.names)}"
            self.names[key] = f"M3 screw <{key[1:]}>"
            self.where[key] = [*transform[:3], transform[3] + self.shift, *transform[4:]]
        self.commit()
        return {}

    async def create_group(self, d, w, e, name, ids):
        self.features.append(group("new", name, *ids))
        self.commit()
        return {"featureState": {"featureStatus": self.group_status}}

    async def update_feature(self, d, w, e, kind, feature, feature_list):
        self.features = [
            feature if f["featureId"] == feature["featureId"] else f for f in self.features
        ]
        self.commit()
        return "OK"

    async def restore(self, *_):
        self.names, self.where, self.features = copy.deepcopy(self.states["s0"])
        self.restored = True
        self.commit()

    async def run(self, **arguments):
        assemblies, organize, documents, history, studios = (AsyncMock() for _ in range(5))
        assemblies.get_assembly_definition = self.definition
        assemblies.get_features = self.feature_list
        assemblies.insert_copies = self.insert
        organize.get_features = self.feature_list
        organize.create_group = self.create_group
        organize.update_feature = self.update_feature
        documents.get_current_microversion.side_effect = lambda *_: self.order[-1]
        documents.get_history.side_effect = lambda *_: [
            {"microversionId": s} for s in reversed(self.order)
        ]
        documents.restore_element = self.restore
        history.get_cylinders.side_effect = lambda source: {"P": self.faces[source.element_id]}
        size = self.box * MM
        box = {f"low{a}": -size for a in "XYZ"} | {f"high{a}": size for a in "XYZ"}
        studios.get_part_bounding_boxes.return_value = {"P": box}
        with (
            patch("onshape_mcp.server.assembly_manager", assemblies),
            patch("onshape_mcp.server.organize_manager", organize),
            patch("onshape_mcp.server.document_manager", documents),
            patch("onshape_mcp.server.history_manager", history),
            patch("onshape_mcp.server.partstudio_manager", studios),
        ):
            [content] = await call_tool(
                "insert_hardware", {**IDS, "copyInstanceId": "s1", **arguments}
            )
        return content.text

    def head(self, key):
        """Direction in the assembly of the screw's own Z axis, where its head is."""
        t = self.where[key]
        return [round(t[i], 6) for i in (2, 6, 10)]


def group(key, name, *ids):
    queries = [{"path": [i]} for i in ids]
    return {
        "featureId": key,
        "name": name,
        "btType": "BTMMateGroup-65",
        "parameters": [{"parameterId": "occurrencesQuery", "queries": queries}],
    }


def hole(*faces):
    return [{"partPath": "tube", "faceId": face} for face in faces]


@pytest.fixture
def fake():
    return FakeAssembly()


@pytest.mark.asyncio
async def test_lists_empty_holes_without_changing_anything(fake):
    fake.faces["tube"].append(cylinder("big", 5, (0, 0, 9), (0, 0, 1), 2))
    text = await fake.run()
    assert text.startswith("2 empty hole(s)")
    assert "faceId: h90" in text and "faceId: h180" in text
    assert "faceId: h0)" not in text and "big" not in text
    assert "M3 in a 3.40 mm hole: good" in text
    assert fake.order == ["s0"]


@pytest.mark.asyncio
async def test_heads_face_out_of_the_tube(fake):
    text = await fake.run(holes=hole("h90", "h180"))
    assert text.startswith("Inserted 2 of M3 screw <1>. No other part moved")
    assert fake.head("s2") == [0, 1, 0]
    assert fake.head("s3") == [-1, 0, 0]
    assert fake.where["s2"][7] == pytest.approx(19 * MM)
    [made] = fake.features
    assert made["name"] == "Tube – hardware"
    assert [q["path"] for q in made["parameters"][0]["queries"]] == [["tube"], ["s2"], ["s3"]]


@pytest.mark.asyncio
async def test_flip(fake):
    await fake.run(holes=hole("h90"), flip=True)
    assert fake.head("s2") == [0, -1, 0]


@pytest.mark.asyncio
async def test_plate_copies_face_the_same_way(fake):
    fake.faces["tube"] = [
        cylinder("a", 3.4, (0, 0, 0), (0, 0, 1), 4),
        cylinder("b", 3.4, (15, 0, 0), (0, 0, -1), 4),
        cylinder("c", 3.4, (0, 15, 0), (0, 1, 0), 4),
    ]
    fake.where["s1"] = IDENTITY
    fake.states["s0"] = fake.snapshot()
    listed = await fake.run()
    assert "Can't tell which way round" in listed and "faceId: c" in listed
    await fake.run(holes=hole("b"))
    assert fake.head("s2") == [0, 0, 1]


@pytest.mark.asyncio
async def test_extends_the_group_the_part_is_in(fake):
    fake.features = [group("g", "Bay", "tube", "s1")]
    fake.states["s0"] = fake.snapshot()
    assert (await fake.run(holes=hole("h90"))).startswith("Inserted 1")
    [only] = fake.features
    assert [q["path"] for q in only["parameters"][0]["queries"]] == [["tube"], ["s1"], ["s2"]]


@pytest.mark.asyncio
async def test_undoes_if_a_copy_is_in_the_wrong_place(fake):
    fake.shift = 0.01
    text = await fake.run(holes=hole("h90"))
    assert text.startswith("UNDONE") and fake.restored
    assert "didn't put every copy where it was asked to" in text


@pytest.mark.asyncio
async def test_undoes_if_the_group_fails(fake):
    fake.group_status = "ERROR"
    text = await fake.run(holes=hole("h90"))
    assert text.startswith("UNDONE") and "lock them to Tube: Onshape reports ERROR" in text


@pytest.mark.asyncio
async def test_refused_insert_changes_nothing(fake):
    response = httpx.Response(400, request=httpx.Request("POST", "http://x"))
    fake.insert_error = httpx.HTTPStatusError("", request=response.request, response=response)
    assert (await fake.run(holes=hole("h90"))).startswith("Nothing was changed.")


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "arguments, problem",
    [
        ({"holes": hole("h0")}, "not an empty hole like the original's: h0 in tube"),
        ({"copyInstanceId": "zz"}, "no unsuppressed top-level part"),
        ({"copyInstanceId": "tube"}, "isn't called a screw"),
    ],
)
async def test_bad_requests(fake, arguments, problem):
    text = await fake.run(**arguments)
    assert "nothing was changed" in text and problem in text
    assert fake.order == ["s0"]


@pytest.mark.asyncio
async def test_original_must_be_in_a_hole(fake):
    fake.where["s1"] = IDENTITY
    fake.states["s0"] = fake.snapshot()
    assert "isn't in a hole" in await fake.run()


@pytest.mark.parametrize("end", [(0, 0, 1), (0, 0, -1), (0.6, 0.8, 0)])
def test_turn_is_a_rotation(end):
    turn = _turn(np.array([0.0, 0.0, 1.0]), np.array(end, float))
    assert turn @ [0, 0, 1] == pytest.approx(end)
    assert np.linalg.det(turn) == pytest.approx(1)
    assert turn @ turn.T == pytest.approx(np.eye(3))


class TestRequest:
    @pytest.mark.asyncio
    async def test_copies_standard_hardware(self, onshape_client):
        onshape_client.post = AsyncMock(return_value={})
        instance = {
            "documentId": "std",
            "documentVersion": "v",
            "elementId": "hw",
            "partId": "N",
            "fullConfiguration": "U2l6ZT1NMw==",
        }
        await AssemblyManager(onshape_client).insert_copies("d", "w", "e", instance, [IDENTITY])
        [placed] = onshape_client.post.call_args.kwargs["data"]["transformGroups"]
        assert placed["transform"] == IDENTITY
        [part] = placed["instances"]
        assert (part["versionId"], part["configuration"]) == ("v", "Size=M3")

    @pytest.mark.asyncio
    async def test_other_document_needs_a_version(self, onshape_client):
        instance = {"documentId": "other", "elementId": "e", "partId": "P"}
        with pytest.raises(ValueError, match="no version"):
            await AssemblyManager(onshape_client).insert_copies("d", "w", "e", instance, [])
