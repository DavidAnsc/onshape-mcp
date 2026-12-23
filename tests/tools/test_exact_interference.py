"""Tests for finding true overlaps from the parts' real shapes."""

import math
import sys
from unittest.mock import AsyncMock, patch

import numpy as np
import pytest

from onshape_mcp.api.section import SectionManager
from onshape_mcp.server import call_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
MM = 0.001


def point(values):
    return [float(v) * MM for v in values]


def quad(a, b, c, d):
    normal = np.cross(np.subtract(b, a), np.subtract(d, a))
    normal = list(normal / np.linalg.norm(normal))
    facets = [{"vertices": [point(p) for p in t], "normal": normal} for t in ((a, b, c), (a, c, d))]
    return {"id": "F", "facets": facets}


def tube(outer, inner, height, sides=32, turn=0.0):
    """A hollow cylinder around Z, as Onshape would mesh it. Solid if inner is 0."""
    angles = [2 * math.pi * i / sides + turn for i in range(sides + 1)]
    angles[-1] = angles[0]

    def at(radius, angle, z):
        return (radius * math.cos(angle), radius * math.sin(angle), z)

    faces = []
    for a, b in zip(angles, angles[1:]):
        faces.append(
            quad(at(outer, a, 0), at(outer, b, 0), at(outer, b, height), at(outer, a, height))
        )
        if inner:
            faces.append(
                quad(at(inner, b, 0), at(inner, a, 0), at(inner, a, height), at(inner, b, height))
            )
        low = inner or outer / 2
        faces.append(
            quad(at(low, a, height), at(outer, a, height), at(outer, b, height), at(low, b, height))
        )
        faces.append(quad(at(low, b, 0), at(outer, b, 0), at(outer, a, 0), at(low, a, 0)))
        if not inner:
            for z, first, second in ((height, a, b), (0, b, a)):
                vertices = [(0, 0, z), at(low, first, z), at(low, second, z)]
                facet = {"vertices": [point(v) for v in vertices], "normal": [0, 0, 1 if z else -1]}
                faces.append({"id": "F", "facets": [facet]})
    return faces


@pytest.fixture
def run(onshape_client):
    async def _run(parts):
        """Parts are (name, faces, x in mm)."""
        definition = {
            "rootAssembly": {
                "instances": [
                    {
                        "id": n,
                        "name": n,
                        "type": "Part",
                        "documentId": "d",
                        "documentMicroversion": "m",
                        "elementId": n,
                        "partId": "P",
                    }
                    for n, _, _ in parts
                ],
                "occurrences": [
                    {
                        "path": [n],
                        "transform": [1, 0, 0, x * MM, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1],
                    }
                    for n, _, x in parts
                ],
            }
        }
        faces = {n: f for n, f, _ in parts}

        async def get(path, params=None):
            return {
                "bodies": [{"id": "P", "bodyType": "SOLID", "faces": faces[path.split("/")[-2]]}]
            }

        async def boxes(document_id, state, element_id, **_):
            corners = np.array(
                [v for f in faces[element_id] for t in f["facets"] for v in t["vertices"]]
            )
            low, high = corners.min(axis=0), corners.max(axis=0)
            keys = ("lowX", "lowY", "lowZ", "highX", "highY", "highZ")
            return {"P": dict(zip(keys, [*low, *high]))}

        assemblies, partstudios = AsyncMock(), AsyncMock()
        assemblies.get_assembly_definition.return_value = definition
        partstudios.get_part_bounding_boxes = boxes
        onshape_client.get = AsyncMock(side_effect=get)
        with (
            patch("onshape_mcp.server.assembly_manager", assemblies),
            patch("onshape_mcp.server.partstudio_manager", partstudios),
            patch("onshape_mcp.server.section_manager", SectionManager(onshape_client)),
        ):
            [content] = await call_tool("check_assembly_interference", {**IDS, "exact": True})
        return content.text

    return _run


@pytest.mark.asyncio
async def test_part_inside_a_tube_does_not_overlap(run):
    text = await run([("tube", tube(20, 18, 50), 0), ("rod", tube(5, 0, 50), 0)])
    assert text.startswith("No parts truly overlap.")
    assert "meshes of 1 pair(s)" in text


@pytest.mark.asyncio
async def test_measures_an_overlap(run):
    text = await run([("a", tube(5, 0, 10), 0), ("b", tube(3, 0, 10), 0)])
    assert text.startswith("1 TRUE OVERLAP(S).")
    # A 32-sided prism with a radius of 3 mm and a height of 10 mm.
    volume = 32 / 2 * 9 * math.sin(2 * math.pi / 32) * 10
    assert f"a and b: {volume:.2f} cubic mm" in text
    assert "Z 0.000 to 0.394" in text


@pytest.mark.asyncio
async def test_touching_curves_are_not_an_overlap(run):
    """The flat pieces of two tubes that fit exactly cut into each other a little."""
    parts = [("outer", tube(20, 18, 50), 0), ("inner", tube(18, 16, 50, turn=0.1), 0)]
    text = await run(parts)
    assert text.startswith("No parts truly overlap.")
    assert "Ignored 1 overlap(s)" in text


@pytest.mark.asyncio
async def test_screws_are_listed_apart(run):
    text = await run([("plate", tube(20, 2.5, 5), 0), ("M3 screw", tube(3, 0, 10), 0)])
    assert text.startswith("No parts truly overlap. 1 more involve a screw or nut.")
    assert "check_hole_fit" in text


@pytest.mark.asyncio
async def test_open_mesh_is_named(run):
    text = await run([("a", tube(5, 0, 10)[:-3], 0), ("b", tube(3, 0, 10), 0)])
    assert "1 part(s) NOT CHECKED" in text and "- a: its mesh isn't closed" in text


@pytest.mark.asyncio
async def test_parts_far_apart_need_no_geometry(run, onshape_client):
    text = await run([("a", tube(5, 0, 10), 0), ("b", tube(3, 0, 10), 100)])
    assert "meshes of 0 pair(s)" in text
    onshape_client.get.assert_not_called()


@pytest.mark.asyncio
async def test_missing_package(run):
    with patch.dict(sys.modules, {"manifold3d": None}):
        text = await run([("a", tube(5, 0, 10), 0), ("b", tube(3, 0, 10), 0)])
    assert "needs the manifold3d package" in text
