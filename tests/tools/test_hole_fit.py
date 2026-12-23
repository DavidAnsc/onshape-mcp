"""Tests for checking screws and nuts against the holes they sit in."""

import base64
from unittest.mock import AsyncMock, patch

import pytest

from onshape_mcp.analysis.hole_fit import (
    encoded_configuration,
    is_washer,
    judge,
    place_cylinders,
    read_configuration,
    thread_size,
)
from onshape_mcp.server import call_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
MM = 0.001
# A configuration as Onshape sends it, for a 1/4-20 nut.
ENCODED = "%40scp=w6q%2BM3%2B;MajorDiameter=0.00635+meter;Pitch=0.00127+meter"
NUT_CONFIGURATION = base64.b64encode(ENCODED.encode()).decode().rstrip("=")


def cylinder(diameter, start, end, x=0.0, concave=False, **extra):
    """A cylinder along Z, in millimeters."""
    return {
        "id": f"{diameter}@{x}",
        "radius": diameter / 2 * MM,
        "origin": [x * MM, 0, 0],
        "axis": [0, 0, 1],
        "from": start * MM,
        "to": end * MM,
        "round": True,
        "concave": concave,
        **extra,
    }


def instance(key, name, **extra):
    return {
        "id": key,
        "name": name,
        "type": "Part",
        "elementId": key,
        "partId": "P",
        "documentId": "d",
        **extra,
    }


SCREW = [cylinder(3, 0, 10), cylinder(5.5, 10, 13)]


class TestSize:
    def test_from_configuration(self):
        nut = {"name": "Heavy hex jam nut 1/4-20 <1>", "fullConfiguration": NUT_CONFIGURATION}
        assert read_configuration(nut)["MajorDiameter"] == "0.00635 meter"
        assert encoded_configuration(nut) == ENCODED
        size = thread_size(nut)
        assert (size.name, size.diameter, size.pitch) == ("1/4-20", 6.35, 1.27)

    @pytest.mark.parametrize(
        "name, diameter",
        [
            ("Socket head cap screw M3 x 8 <2>", 3),
            ("M2.5x6 screw", 2.5),
            ("Pan head screw #6-32 <1>", 3.505),
            ("Bolt 1/4-20 <1>", 6.35),
        ],
    )
    def test_from_name(self, name, diameter):
        instance = {"name": name, "fullConfiguration": "default"}
        assert thread_size(instance).diameter == pytest.approx(diameter, abs=0.001)

    def test_unknown(self):
        assert thread_size({"name": "Screw <1>", "fullConfiguration": "default"}) is None

    def test_washers_are_not_fasteners(self):
        assert is_washer("Plain washer M3") and not is_washer("Hex nut with washer face")


@pytest.mark.parametrize(
    "hole, fine, reason",
    [
        (2.3, False, "TOO SMALL"),
        (2.5, True, "cutting a thread"),
        (2.9, False, "TOO SMALL"),
        (3.0, False, "TIGHT"),
        (3.2, True, "good"),
        (3.6, True, "good"),
        (4.2, True, "insert"),
    ],
)
def test_judges_m3(hole, fine, reason):
    ok, text = judge(thread_size({"name": "M3 screw"}), hole)
    assert ok == fine and reason in text


class TestPlaceCylinders:
    def test_joins_halves_and_drops_grooves(self):
        halves = [cylinder(4, 0, 5, round=False), cylinder(4, 0, 5, round=False, axis=[0, 0, -1])]
        halves[1].update({"from": -5 * MM, "to": 0})
        groove = cylinder(9, 0, 5, x=20, round=False)
        [found] = place_cylinders([*halves, groove], [*IDENTITY[:3], 1, *IDENTITY[4:]])
        assert found.length == pytest.approx(5 * MM)
        assert list(found.center) == pytest.approx([1, 0, 2.5 * MM])


@pytest.fixture
def run():
    async def _run(parts, extra=()):
        """Parts are (key, name, faces), all placed at the origin."""
        definition = {
            "rootAssembly": {
                "instances": [instance(key, name) for key, name, _ in parts],
                "occurrences": [{"path": [key], "transform": IDENTITY} for key, _, _ in parts],
            }
        }
        faces = {key: value for key, _, value in parts}

        async def get_cylinders(source):
            value = faces[source.element_id]
            if isinstance(value, Exception):
                raise value
            return {"P": value}

        assemblies, history = AsyncMock(), AsyncMock()
        assemblies.get_assembly_definition.return_value = definition
        history.get_cylinders = get_cylinders
        with (
            patch("onshape_mcp.server.assembly_manager", assemblies),
            patch("onshape_mcp.server.history_manager", history),
        ):
            [content] = await call_tool("check_hole_fit", IDS)
        return content.text

    return _run


class TestCheck:
    @pytest.mark.asyncio
    async def test_catches_the_hole_that_is_too_small(self, run):
        holes = [cylinder(2.9, 2, 8, concave=True), cylinder(3.4, 2, 8, x=30, concave=True)]
        text = await run([("s", "M3 screw <1>", SCREW), ("t", "Tube", holes)])
        assert text.startswith("1 PROBLEM(S). Checked 1 fastener(s).")
        assert "M3 in a 2.90 mm hole in Tube: TOO SMALL" in text
        assert "3.40" not in text

    @pytest.mark.asyncio
    async def test_recess_around_the_head_is_not_the_hole(self, run):
        holes = [cylinder(3.4, 2, 10, concave=True), cylinder(6, 10, 14, concave=True)]
        text = await run([("s", "M3 screw <1>", SCREW), ("t", "Lid", holes)])
        assert text.startswith("No size problems found")
        assert "3.40 mm hole in Lid: good" in text

    @pytest.mark.asyncio
    async def test_nut_touching_a_plate(self, run):
        nut = [cylinder(2.5, 0, 2, concave=True)]
        plate = [cylinder(3, 2, 6, concave=True)]
        text = await run([("n", "Hex nut M3 <1>", nut), ("t", "Plate", plate)])
        assert "M3 in a 3.00 mm hole in Plate: TIGHT" in text

    @pytest.mark.asyncio
    async def test_off_center(self, run):
        holes = [cylinder(3.4, 2, 8, x=1, concave=True)]
        text = await run([("s", "M3 screw <1>", SCREW), ("t", "Tube", holes)])
        assert "1.00 mm off center" in text and text.startswith("1 PROBLEM")

    @pytest.mark.asyncio
    async def test_nothing_is_skipped_silently(self, run):
        text = await run(
            [
                ("a", "Screw <1>", SCREW),
                ("b", "M3 screw <1>", SCREW),
                ("c", "Board", RuntimeError("no access")),
            ]
        )
        assert "No hole found around these:\n- M3 screw <1> (M3)" in text
        assert "- Screw <1>: its size isn't in its name" in text
        assert "- Board: no access" in text

    @pytest.mark.asyncio
    async def test_no_fasteners(self, run):
        assert "no screws" in await run([("t", "Tube", [])])
