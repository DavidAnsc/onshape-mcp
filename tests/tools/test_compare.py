"""Tests for the shared assembly reader and the comparison tool built on it."""

import math
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from onshape_mcp.analysis.assembly_parts import placed_parts
from onshape_mcp.analysis.interference import (
    check_assembly_interference,
    format_interference_result,
)
from onshape_mcp.analysis.positioning import get_assembly_positions
from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.documents import DocumentManager
from onshape_mcp.api.partstudio import PartStudioManager
from onshape_mcp.server import call_tool
from onshape_mcp.tools.compare import call_compare_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
INCH = 0.0254
BOX = {"lowX": 0, "lowY": 0, "lowZ": 0, "highX": INCH, "highY": INCH, "highZ": INCH}
# A one inch box for parts P and S, as Onshape returns a FeatureScript map.
MEASURED = {
    "result": {
        "value": [
            {
                "key": {"value": part_id},
                "value": {"value": [{"value": n} for n in BOX.values()]},
            }
            for part_id in ("P", "S")
        ]
    }
}


def part(instance_id, name, part_id="P", **extra):
    return {
        "id": instance_id,
        "name": name,
        "type": "Part",
        "documentId": "d",
        "documentMicroversion": "mv",
        "elementId": "ps",
        "partId": part_id,
        "fullConfiguration": "default",
        **extra,
    }


def sub(instance_id, name, element_id, **extra):
    return part(instance_id, name, type="Assembly", elementId=element_id, **extra)


def subassembly(element_id, *instances):
    return {
        "documentId": "d",
        "documentMicroversion": "mv",
        "elementId": element_id,
        "fullConfiguration": "default",
        "instances": list(instances),
    }


def at(*path, x=0.0, degrees=0.0, **extra):
    c, s = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    transform = [c, -s, 0, x * INCH, s, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    return {"path": list(path), "transform": transform, **extra}


def assembly(screw_x=5.0, screw_degrees=0.0):
    """A tube, and a lid subassembly holding a screw from another document.

    The tube and the screw have the same instance ID, which Onshape allows.
    """
    screw = part("1", "Screw <1>", "S", documentId="std", documentVersion="v9", elementId="hw")
    return {
        "rootAssembly": {
            "instances": [part("1", "Tube <1>"), sub("L", "Lid <1>", "lid")],
            "occurrences": [
                at("1"),
                at("L", x=5),
                at("L", "1", x=screw_x, degrees=screw_degrees),
            ],
        },
        "subAssemblies": [subassembly("lid", screw)],
    }


def features(**states):
    return {
        "features": [{"featureId": key, "name": f"{key} mate"} for key in states],
        "featureStates": {key: {"featureStatus": state} for key, state in states.items()},
    }


class TestPlacedParts:
    def test_instance_ids_are_looked_up_level_by_level(self):
        assert [p.name for p in placed_parts(assembly())] == ["Tube <1>", "Lid <1> / Screw <1>"]

    def test_everything_in_a_suppressed_subassembly_is_skipped(self):
        definition = assembly()
        definition["rootAssembly"]["instances"][1]["suppressed"] = True
        assert [p.name for p in placed_parts(definition)] == ["Tube <1>"]

    def test_hidden(self):
        definition = assembly()
        definition["rootAssembly"]["occurrences"][1]["hidden"] = True
        assert len(placed_parts(definition)) == 2
        assert len(placed_parts(definition, include_hidden=False)) == 1

    def test_undescribed_instance_is_kept(self):
        definition = assembly()
        definition["rootAssembly"]["occurrences"].append(at("ghost"))
        assert placed_parts(definition)[-1].name == "ghost"


@pytest.fixture
def managers(onshape_client):
    """Managers whose client serves assembly() and a one inch box for every part."""

    onshape_client.get = AsyncMock(return_value=assembly())
    onshape_client.post = AsyncMock(return_value=MEASURED)
    return AssemblyManager(onshape_client), PartStudioManager(onshape_client)


class TestCompleteReading:
    @pytest.mark.asyncio
    async def test_positions_include_subassemblies_and_linked_documents(
        self, managers, onshape_client
    ):
        text = await get_assembly_positions(*managers, "d", "w", "e")
        assert "Found 2 instance(s)" in text
        assert "**Lid <1> / Screw <1>** (ID: L > 1)" in text
        assert "the first ID" in text
        assert onshape_client.post.call_count == 2
        call = onshape_client.post.call_args
        assert call.args == ("/api/v8/partstudios/d/std/v/v9/e/hw/featurescript",)
        assert call.kwargs["params"] == {"rollbackBarIndex": -1, "linkDocumentId": "d"}

    @pytest.mark.asyncio
    @pytest.mark.parametrize(
        "response, problem",
        [
            ({"result": {"value": []}}, "not found in its Part Studio"),
            ({"result": None}, "couldn't measure this Part Studio"),
        ],
    )
    async def test_unmeasurable_parts_are_reported(
        self, managers, onshape_client, response, problem
    ):
        onshape_client.post = AsyncMock(return_value=response)
        text = await get_assembly_positions(*managers, "d", "w", "e")
        assert "Found 2 instance(s)" in text
        assert text.count(problem) == 2

    @pytest.mark.asyncio
    async def test_unreadable_parts_are_reported(self, managers):
        response = httpx.Response(
            429, headers={"Retry-After": "60"}, request=httpx.Request("GET", "http://x")
        )
        error = httpx.HTTPStatusError("no", request=response.request, response=response)
        assemblies = managers[0]
        studios = AsyncMock()
        studios.get_part_bounding_boxes.side_effect = [{"P": BOX}, error]
        text = await get_assembly_positions(assemblies, studios, "d", "w", "e")
        assert "Found 2 instance(s)" in text
        assert "X=5.000" in text
        assert "Size unknown: API returned 429, retry after 60 seconds" in text

        studios.get_part_bounding_boxes.side_effect = [{"P": BOX}, error]
        result = await check_assembly_interference(assemblies, studios, "d", "w", "e")
        text = format_interference_result(result)
        assert "NOT CHECKED: Lid <1> / Screw <1> (API returned 429, retry after 60 seconds)" in text
        assert "All parts are properly spaced" not in text

    @pytest.mark.asyncio
    async def test_interference_reaches_into_subassemblies(self, managers, onshape_client):
        onshape_client.get = AsyncMock(return_value=assembly(screw_x=0.5))
        result = await check_assembly_interference(*managers, "d", "w", "e")
        assert [o.instance_b_name for o in result.overlaps] == ["Lid <1> / Screw <1>"]


async def compare(before, after, old_features=None, new_features=None):
    assemblies = AsyncMock()
    assemblies.get_assembly_definition.side_effect = [before, after]
    assemblies.get_features.side_effect = [old_features or {}, new_features or {}]
    arguments = {**IDS, "before": "old"}
    [content] = await call_compare_tool("compare_assembly", arguments, assemblies, AsyncMock())
    return content.text


class TestCompare:
    @pytest.mark.asyncio
    async def test_nothing_moved(self):
        text = await compare(assembly(), assembly(screw_x=5.00001))
        assert text.startswith("NOTHING MOVED: all 2 parts")

    @pytest.mark.asyncio
    async def test_movement_inside_a_subassembly(self):
        text = await compare(assembly(), assembly(screw_x=5.25))
        assert text.startswith("1 of the 2 parts in both states MOVED")
        assert 'Lid <1> / Screw <1>: moved 0.2500" (X +0.2500' in text

    @pytest.mark.asyncio
    @pytest.mark.parametrize("degrees", [0.01, 90, 180])
    async def test_rotation_in_place(self, degrees):
        text = await compare(assembly(), assembly(screw_degrees=degrees))
        assert f"rotated {degrees:.3f} degrees" in text
        assert "NOTHING MOVED" not in text

    @pytest.mark.asyncio
    async def test_added_removed_and_replaced(self):
        after = assembly()
        after["rootAssembly"]["instances"][0]["partId"] = "Other"
        after["rootAssembly"]["instances"].append(part("N", "Nut <1>"))
        after["rootAssembly"]["occurrences"][2] = at("N")
        after["rootAssembly"]["occurrences"].pop(1)
        text = await compare(assembly(), after)
        assert "NOTHING MOVED" not in text
        assert "Parts removed (1):\n- Lid <1> / Screw <1>" in text
        assert "Parts added (1):\n- Nut <1>" in text
        assert "version or configuration (1):\n- Tube <1>" in text

    @pytest.mark.asyncio
    async def test_mates(self):
        text = await compare(
            assembly(),
            assembly(),
            features(a="OK", b="ERROR", gone="OK"),
            features(a="ERROR", b="ERROR", group="OK"),
        )
        assert "with a new problem (1):\n- a mate: OK -> ERROR" in text
        assert "groups removed (1):\n- gone mate" in text
        assert "groups added (1):\n- group mate" in text

    @pytest.mark.asyncio
    async def test_empty_assembly_proves_nothing(self):
        assert (await compare({}, {})).startswith("There are no parts")

    @pytest.mark.asyncio
    async def test_reads_the_requested_states(self, onshape_client):
        onshape_client.get = AsyncMock(return_value={})
        await call_compare_tool(
            "compare_assembly",
            {**IDS, "before": "old"},
            AssemblyManager(onshape_client),
            DocumentManager(onshape_client),
        )
        assert {call.args[0] for call in onshape_client.get.call_args_list} == {
            "/api/v9/assemblies/d/d/m/old/e/e",
            "/api/v9/assemblies/d/d/w/w/e/e",
            "/api/v9/assemblies/d/d/m/old/e/e/features",
            "/api/v9/assemblies/d/d/w/w/e/e/features",
        }

    @pytest.mark.asyncio
    async def test_lists_states_without_before(self, onshape_client):
        history = [
            {"date": "2026-01-01", "description": "Older", "microversionId": "m1"},
            {"date": "2026-01-02", "description": "Newer", "microversionId": "m2"},
        ]
        onshape_client.get = AsyncMock(side_effect=[{"microversion": "m2"}, history])
        with patch("onshape_mcp.server.document_manager", DocumentManager(onshape_client)):
            [content] = await call_tool("compare_assembly", IDS)
        assert "Current state ID: m2" in content.text
        assert content.text.index("Newer") < content.text.index("Older")

    @pytest.mark.asyncio
    async def test_errors_are_returned_as_text(self):
        [content] = await call_compare_tool(
            "compare_assembly", {**IDS, "after": "x"}, AsyncMock(), AsyncMock()
        )
        assert "needs 'before'" in content.text


class TestCreateVersion:
    @pytest.mark.asyncio
    async def test_returns_ids(self, onshape_client):
        onshape_client.post = AsyncMock(
            return_value={"id": "v1", "name": "Before", "microversion": "m9"}
        )
        with patch("onshape_mcp.server.document_manager", DocumentManager(onshape_client)):
            [content] = await call_tool(
                "create_version", {"documentId": "d", "workspaceId": "w", "name": "Before"}
            )
        assert "Version ID: v1" in content.text
        assert "compare_assembly: m9" in content.text
        assert onshape_client.post.call_args.args == ("/api/v6/documents/d/d/versions",)
        assert onshape_client.post.call_args.kwargs["data"]["workspaceId"] == "w"

    @pytest.mark.asyncio
    async def test_failure_is_text(self):
        documents = AsyncMock()
        documents.create_version.side_effect = RuntimeError("no")
        [content] = await call_compare_tool(
            "create_version", {**IDS, "name": "x"}, AsyncMock(), documents
        )
        assert content.text == "Error in create_version: no"
