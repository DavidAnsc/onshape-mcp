"""Tests for the part by part outline."""

from unittest.mock import AsyncMock, patch

import httpx
import pytest

from onshape_mcp.analysis.part_outline import find_uses
from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.documents import DocumentManager, ElementInfo
from onshape_mcp.server import call_tool
from onshape_mcp.tools.parts import call_parts_tool
from tests.tools.test_batch import group, mate
from tests.tools.test_explain import IDS, cylinder, flat, managers, part  # noqa: F401


def instance(key, part_id, name, **extra):
    return {
        "id": key,
        "name": name,
        "type": "Part",
        "documentId": "d",
        "elementId": "e",
        "partId": part_id,
        **extra,
    }


ASSEMBLY = {
    "rootAssembly": {
        "instances": [
            instance("i1", "P", "Lid <1>"),
            instance("i2", "P", "Lid <2>"),
            instance("i3", "P", "Lid <3>", suppressed=True),
            instance("t1", "T", "Tube <1>", elementId="other"),
            instance("x1", "P", "Same IDs elsewhere <1>", documentId="other"),
        ],
        "features": [
            mate("a", "i1", "t1"),
            mate("b", "i2", "t1"),
            mate("c", "i1", kind="SLIDER"),
            mate("d", "i1", "i2", kind="REVOLUTE"),
            {**mate("off", "i1", "x1"), "suppressed": True},
            mate("unrelated", "t1", "x1"),
            group("g", "i1", "t1"),
        ],
    }
}


def test_find_uses():
    assert find_uses(ASSEMBLY, "d", "e") == {
        "P": [
            "x2",
            "fastened mate to Tube x2",
            "slider mate to the origin",
            "revolute mate to another copy",
            "in group 'g name'",
        ]
    }


@pytest.fixture
def outline(managers, onshape_client):  # noqa: F811
    organize, history, _ = managers
    history.get_part_names = AsyncMock(return_value={"P": "Part 1", "Q": "Part 2"})
    history.measure = AsyncMock(
        return_value={
            "bodies": {"P": part(2), "Q": part()},
            "created": {"f": [cylinder(1), flat()], "later": [cylinder(2), flat("Q")]},
        }
    )
    documents = DocumentManager(onshape_client)
    documents.get_elements = AsyncMock(
        return_value=[
            ElementInfo(id=key, name=name, elementType="ASSEMBLY")
            for key, name in (("a1", "Case"), ("a2", "Case"), ("a3", "Broken"))
        ]
    )
    assemblies = AssemblyManager(onshape_client)

    async def definition(d, w, e, params=None):
        if e == "a3":
            raise httpx.HTTPStatusError(
                "x",
                request=httpx.Request("GET", "http://x"),
                response=httpx.Response(500, text="no"),
            )
        return ASSEMBLY

    assemblies.get_assembly_definition = AsyncMock(side_effect=definition)

    async def run(**arguments):
        [content] = await call_parts_tool(
            "get_part_outline", {**IDS, **arguments}, organize, history, documents, assemblies
        )
        return content.text

    run.managers = organize, history, documents, assemblies
    return run


@pytest.mark.asyncio
async def test_outline(outline):
    text = await outline()
    first, second = text.split("2. Part 2 ID: Q")
    assert first.startswith("Parts (2):\n1. Part 1 ID: P")
    assert 'size: 4.000" x 4.000" x 1.000" (X x Y x Z), 2.0000 cubic inches' in first
    assert 'has: 2 holes, 0.250" (6.35 mm) diameter; 1 flat face' in first
    assert "shaped by: Extrude 7, Fillet 1" in first
    assert "used in Case: x2, fastened mate to Tube x2" in first
    assert "used in Case (a2): x2" in first
    assert "shaped by: Fillet 1" in second
    assert "not used directly in any assembly that was read" in second
    assert "Couldn't read assembly 'Broken': API returned 500: no" in second


@pytest.mark.asyncio
async def test_without_assemblies(outline):
    text = await outline(includeAssemblies=False)
    assert "used" not in text and "shaped by" in text
    outline.managers[2].get_elements.assert_not_called()


@pytest.mark.asyncio
async def test_parts_are_still_listed_if_assemblies_cant_be(outline):
    outline.managers[2].get_elements.side_effect = RuntimeError("offline")
    text = await outline()
    assert "Part 1" in text and "Couldn't list the document's assemblies: offline" in text


@pytest.mark.asyncio
async def test_reports_errors(outline):
    outline.managers[1].measure.side_effect = RuntimeError("bad script")
    assert await outline() == "Error in get_part_outline: bad script"


@pytest.mark.asyncio
async def test_registered_in_server(outline):
    names = ("organize_manager", "history_manager", "document_manager", "assembly_manager")
    patches = [patch(f"onshape_mcp.server.{n}", m) for n, m in zip(names, outline.managers)]
    with patches[0], patches[1], patches[2], patches[3]:
        [content] = await call_tool("get_part_outline", IDS)
    assert content.text.startswith("Parts (2):")
