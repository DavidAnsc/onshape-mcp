"""Tests for explaining what a feature does, and for the 'made' lines in the feature outline."""

from unittest.mock import AsyncMock, patch

import httpx
import numpy as np
import pytest

from onshape_mcp.analysis.explain import best_section, describe_change, describe_faces
from onshape_mcp.analysis.section import Body, Plane, render_section, view_rotation
from onshape_mcp.api.history import HistoryManager, decode_value
from onshape_mcp.api.organize import OrganizeManager
from onshape_mcp.api.section import SectionManager, parse_bodies
from onshape_mcp.server import call_tool
from onshape_mcp.tools.explain import call_explain_tool
from onshape_mcp.tools.organize import call_organize_tool
from tests.tools.test_section import decode, hollow_box

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
INCH = 0.0254


def inches(*values):
    return [value * INCH for value in values]


def cylinder(x=0.0, y=0.0, radius=0.125, concave=True, low=None, high=None, body="P", **extra):
    """A one inch tall vertical cylinder face; low and high override the box in inches."""
    low = low or (x - radius, y - radius, 0)
    high = high or (x + radius, y + radius, 1)
    return {
        "id": f"F{x}{y}",
        "body": body,
        "kind": "CYLINDER",
        "radius": radius * INCH,
        "concave": concave,
        "axis": [0.0, 0.0, 1.0],
        "origin": inches(x, y, 0),
        "limits": inches(*low, *high),
        **extra,
    }


def flat(body="P"):
    return {"id": "T", "body": body, "kind": "PLANE", "limits": inches(0, 0, 1, 1, 1, 1)}


def part(volume=1.0, box=(0, 0, 0, 4, 4, 1), faces=6.0):
    return {"volume": volume * INCH**3, "limits": inches(*box), "faces": faces}


class TestDescribeFaces:
    def test_same_holes_are_counted_together(self):
        text = describe_faces([cylinder(1), cylinder(2), flat()])
        assert text == '2 holes, 0.250" (6.35 mm) diameter; 1 flat face'

    def test_hole_split_into_two_faces_is_one_hole(self):
        left = cylinder(1, high=(1, 0.125, 1))
        right = cylinder(1, low=(1, -0.125, 0), axis=[0.0, 0.0, -1.0])
        assert describe_faces([left, right]).startswith("1 hole,")

    def test_groove_is_not_a_hole(self):
        assert describe_faces([cylinder(high=(0.125, 0, 1))]).startswith("1 inside curve, 0.125")

    def test_outside_and_unusual_faces(self):
        text = describe_faces([cylinder(concave=False), {"id": "x", "body": "P"}])
        assert text.startswith("1 round outside,") and text.endswith("1 curved face")

    def test_slanted_hole(self):
        slant = 0.5**0.5
        box = (-0.6, -0.125, -0.6, 0.6, 0.125, 0.6)
        face = cylinder(low=box[:3], high=box[3:], axis=[slant, 0.0, slant])
        assert describe_faces([face]).startswith("1 hole,")


def change(before, after, *faces):
    return "\n".join(
        describe_change(
            {"bodies": before}, {"bodies": after, "created": {"f": list(faces)}}, "f", {"P": "Lid"}
        )
    )


class TestDescribeChange:
    def test_cut(self):
        text = change({"P": part(2)}, {"P": part(1.5), "Q": part()}, cylinder(3.5, 3.5))
        assert "- Lid: Removes 0.5000 cubic inches (25.0% of the part)" in text
        assert "1 hole" in text
        assert "X 3.375 to 3.625" in text and "near the right, back of the part" in text

    def test_new_and_removed_parts(self):
        text = change({"Q": part()}, {"P": part()}, flat())
        assert '- Lid: Creates this part, 4.000" x 4.000" x 1.000"' in text
        assert "- part Q (not in the finished model): Removes this part" in text

    def test_added_material(self):
        assert "Lid: Adds 1.0000" in change({"P": part(1)}, {"P": part(2)})

    @pytest.mark.parametrize(
        "box, expected",
        [((1, 0, 0, 5, 4, 1), 'Moves the part by X +1.000"'), ((0, 0, 0, 1, 4, 4), "Turns")],
    )
    def test_moved_parts(self, box, expected):
        assert expected in change({"P": part()}, {"P": part(box=box)})

    def test_unaffected_parts_are_left_out(self):
        assert change({"P": part()}, {"P": part()}) == ""


def test_section_goes_along_the_holes():
    assert best_section([cylinder(1, 2), cylinder(3, 2)]) == (1, pytest.approx(2 * INCH))


def test_decode_value():
    def typed(kind, value):
        return {"btType": f"com.belmonttech.serialize.fsvalue.BTFSValue{kind}", "value": value}

    entry = {"key": typed("String", "a"), "value": typed("Array", [typed("Number", 1.5)])}
    assert decode_value(typed("Map", [entry])) == {"a": [1.5]}


def test_highlighted_faces_are_orange():
    box = parse_bodies({"bodies": [hollow_box()]}, highlight=["F5"])["JHD"]
    assert box.highlighted == {5, 11}  # the outer and inner boxes reuse face IDs
    plane = Plane(np.zeros(3), np.array([0, 1.0, 0]))
    pixels = decode(render_section([box], [plane], view_rotation("top"), 60, 60))
    red, green, blue = pixels[30, 30]
    assert red > green > blue + 40
    assert Body(box.triangles, box.faces).highlighted == frozenset()


FEATURES = {
    "features": [
        {"featureId": "sk", "name": "Sketch 1", "featureType": "newSketch"},
        {
            "featureId": "f",
            "name": "Extrude 7",
            "featureType": "extrude",
            "parameters": [{"queries": [{"featureId": "sk"}]}],
        },
        {
            "featureId": "later",
            "name": "Fillet 1",
            "featureType": "fillet",
            "parameters": [{"queries": [{"queryString": 'makeId("f")'}]}],
        },
    ],
    "featureStates": {"later": {"featureStatus": "ERROR"}},
}


@pytest.fixture
def managers(onshape_client):
    """Organize, history and section managers for a lid that Extrude 7 puts a hole in."""
    organize = OrganizeManager(onshape_client)
    organize.get_features = AsyncMock(return_value=FEATURES)
    history = HistoryManager(onshape_client)
    history.get_part_names = AsyncMock(return_value={"P": "Lid"})

    async def measure(d, w, e, feature_ids, rollback_index=-1):
        bodies = {"P": part(2 if rollback_index in (0, 1) else 1)}
        created = {i: [cylinder(3.5, 2)] if i == "f" else [] for i in feature_ids}
        return {"bodies": bodies, "created": created}

    history.measure = AsyncMock(side_effect=measure)
    sections = SectionManager(onshape_client)
    sections.get_part_studio_bodies = AsyncMock(
        return_value=list(parse_bodies({"bodies": [hollow_box()]}).values())
    )
    return organize, history, sections


async def explain(managers, feature_id="f", **arguments):
    return await call_explain_tool(
        "explain_feature", {**IDS, "featureId": feature_id, **arguments}, *managers
    )


class TestExplainFeature:
    @pytest.mark.asyncio
    async def test_explains_a_cut(self, managers):
        [content] = await explain(managers)
        assert content.text.startswith("Extrude 7 (extrude), feature 2")
        assert "- Lid: Removes 1.0000 cubic inches" in content.text
        assert "Uses: Sketch 1" in content.text
        assert "Referenced by: Fillet 1" in content.text
        assert [call.args[4] for call in managers[1].measure.call_args_list] == [1, 2]

    @pytest.mark.asyncio
    async def test_feature_that_changes_nothing(self, managers):
        [content] = await explain(managers, "later")
        assert "state ERROR" in content.text
        assert "doesn't change any part directly" in content.text

    @pytest.mark.asyncio
    async def test_picture(self, managers):
        with patch(
            "onshape_mcp.tools.explain.best_section", return_value=(1, 0.0)
        ):  # hollow_box is centered on the origin
            text, image = await explain(managers, sectionView=True)
        assert image.mimeType == "image/png"
        assert "Faces this feature made are orange" in text.text
        kwargs = managers[2].get_part_studio_bodies.call_args.kwargs
        assert kwargs == {"part_ids": ["P"], "highlight": ["F3.52"]}

    @pytest.mark.asyncio
    async def test_explanation_survives_without_a_picture(self, managers):
        [content] = await explain(managers, "sk", sectionView=True)
        assert "No picture: none of this feature's faces" in content.text

    @pytest.mark.asyncio
    async def test_unknown_feature(self, managers):
        [content] = await explain(managers, "zz")
        assert content.text == "Error in explain_feature: no feature with ID zz"

    @pytest.mark.asyncio
    async def test_says_when_onshape_accepts_requests_again(self, managers):
        response = httpx.Response(429, headers={"Retry-After": "5400"}, text="Too many")
        managers[1].measure.side_effect = httpx.HTTPStatusError(
            "x", request=httpx.Request("POST", "http://x"), response=response
        )
        [content] = await explain(managers)
        assert "request limit is used up; it resets in about 1.5 hours" in content.text

    @pytest.mark.asyncio
    async def test_registered_in_server(self, managers):
        with (
            patch("onshape_mcp.server.organize_manager", managers[0]),
            patch("onshape_mcp.server.history_manager", managers[1]),
        ):
            [content] = await call_tool("explain_feature", {**IDS, "featureId": "f"})
        assert "Lid: Removes" in content.text


class TestOutline:
    async def outline(self, managers):
        organize, history, _ = managers
        [content] = await call_organize_tool(
            "get_feature_outline", IDS, organize, AsyncMock(), history
        )
        return content.text

    @pytest.mark.asyncio
    async def test_says_what_each_feature_made(self, managers):
        text = await self.outline(managers)
        assert 'made: Lid: 1 hole, 0.250" (6.35 mm) diameter' in text
        assert text.count("made:") == 1

    @pytest.mark.asyncio
    async def test_still_works_if_measuring_fails(self, managers):
        managers[1].measure.side_effect = RuntimeError("too slow")
        text = await self.outline(managers)
        assert "Extrude 7" in text
        assert "Couldn't read what each feature made: too slow" in text


class TestHistoryManager:
    @pytest.mark.asyncio
    async def test_measure_request(self, onshape_client):
        onshape_client.post = AsyncMock(return_value={"result": {"value": 1}})
        await HistoryManager(onshape_client).measure("d", "w", "e", ["a", "b"], 3)
        kwargs = onshape_client.post.call_args.kwargs
        assert kwargs["params"] == {"rollbackBarIndex": 3}
        assert 'in ["a", "b"])' in kwargs["data"]["script"]

    @pytest.mark.asyncio
    async def test_script_errors_are_passed_on(self, onshape_client):
        notices = [{"message": "bad input"}]
        onshape_client.post = AsyncMock(return_value={"result": None, "notices": notices})
        with pytest.raises(RuntimeError, match="bad input"):
            await HistoryManager(onshape_client).measure("d", "w", "e", [])

    @pytest.mark.asyncio
    async def test_part_names(self, onshape_client):
        onshape_client.get = AsyncMock(return_value=[{"partId": "P", "name": "Lid"}])
        assert await HistoryManager(onshape_client).get_part_names("d", "w", "e") == {"P": "Lid"}
