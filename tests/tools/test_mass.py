"""Tests for reading mass and center of gravity."""

from unittest.mock import AsyncMock, patch

import pytest

from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.history import HistoryManager
from onshape_mcp.api.mass import MassManager
from onshape_mcp.server import call_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]


def mass(kilograms, x=0.0):
    """Onshape sends the calculated, lowest and highest value of everything."""
    return {
        "hasMass": True,
        "mass": [kilograms, kilograms * 0.9, kilograms * 1.1],
        "centroid": [x, 0, 0.0254, 9, 9, 9, 9, 9, 9],
    }


NO_MASS = {"hasMass": False, "mass": [0, 0, 0], "centroid": [0] * 9, "massMissingCount": 1}


def instance(key, part_id, **extra):
    return {
        "id": key,
        "name": f"{key} <1>",
        "type": "Part",
        "elementId": "ps",
        "partId": part_id,
        "documentId": "d",
        "documentMicroversion": "m",
        **extra,
    }


DEFINITION = {
    "rootAssembly": {
        "instances": [
            instance("tube", "T"),
            instance("nut", "N", documentId="std", documentVersion="v", elementId="hw"),
        ],
        "occurrences": [{"path": [i], "transform": IDENTITY} for i in ("tube", "nut")],
    }
}


@pytest.fixture
def run(onshape_client):
    async def _run(answers, **arguments):
        async def get(path, params=None):
            answer = next(value for key, value in answers.items() if key in path)
            if isinstance(answer, Exception):
                raise answer
            return answer

        onshape_client.get = AsyncMock(side_effect=get)
        with (
            patch("onshape_mcp.server.mass_manager", MassManager(onshape_client)),
            patch("onshape_mcp.server.assembly_manager", AssemblyManager(onshape_client)),
            patch("onshape_mcp.server.history_manager", HistoryManager(onshape_client)),
        ):
            [content] = await call_tool("get_mass_properties", {**IDS, **arguments})
        return content.text

    return _run


class TestAssembly:
    @pytest.mark.asyncio
    async def test_complete(self, run, onshape_client):
        text = await run({"assemblies/d/d/w/w/e/e/mass": mass(0.25, 0.0508), "": DEFINITION})
        assert text.startswith("Mass: 250.00 g")
        assert 'X=2.000", Y=0.000", Z=1.000" (X=50.80, Y=0.00, Z=25.40 mm)' in text
        assert onshape_client.get.call_count == 2

    @pytest.mark.asyncio
    async def test_names_parts_without_a_material(self, run):
        text = await run(
            {
                "assemblies/d/d/w/w/e/e/mass": {**mass(0.1), "massMissingCount": 1},
                "partstudios/d/d/m/m/e/ps": {"bodies": {"T": NO_MASS}},
                "partstudios/d/std/v/v/e/hw": {"bodies": {"N": mass(0.001)}},
                "": DEFINITION,
            }
        )
        assert text.startswith("INCOMPLETE: 1 part(s)")
        assert "- tube <1> (no material)" in text
        assert "nut" not in text

    @pytest.mark.asyncio
    async def test_a_part_that_cannot_be_checked_is_named(self, run):
        text = await run(
            {
                "assemblies/d/d/w/w/e/e/mass": {**mass(0.1), "massMissingCount": 1},
                "partstudios/d/d/m/m/e/ps": {"bodies": {"T": mass(0.1)}},
                "partstudios/d/std": RuntimeError("no access"),
                "": DEFINITION,
            }
        )
        assert "nut <1> (couldn't be checked: no access)" in text

    @pytest.mark.asyncio
    async def test_nothing_has_a_material(self, run):
        text = await run(
            {"assemblies/d/d/w/w/e/e/mass": NO_MASS, "partstudios": {"bodies": {}}, "": DEFINITION}
        )
        assert "no mass to report" in text and "- nut <1> (no material)" in text


class TestPartStudio:
    NAMES = [{"partId": "A", "name": "Fin"}, {"partId": "B", "name": "Cone"}]

    @pytest.mark.asyncio
    async def test_weighs_centers_by_mass(self, run):
        bodies = {"A": mass(0.3, 0.0), "B": mass(0.1, 0.1016)}
        text = await run(
            {"massproperties": {"bodies": bodies}, "/parts/": self.NAMES}, elementType="PARTSTUDIO"
        )
        assert "Mass: 400.00 g" in text
        assert 'X=1.000"' in text
        assert "- Cone: 100.00 g" in text

    @pytest.mark.asyncio
    async def test_missing_material(self, run):
        bodies = {"A": mass(0.3), "B": NO_MASS}
        text = await run(
            {"massproperties": {"bodies": bodies}, "/parts/": self.NAMES}, elementType="PARTSTUDIO"
        )
        assert text.startswith("INCOMPLETE") and "- Cone (no material)" in text

    @pytest.mark.asyncio
    async def test_errors_are_text(self, run):
        text = await run({"": RuntimeError("offline")})
        assert text == "Error in get_mass_properties: offline"
