"""Tests for the sectioned screenshot tool."""

import base64
import struct
import zlib
from unittest.mock import AsyncMock, patch

import httpx
import numpy as np
import pytest

from onshape_mcp.analysis.section import Plane, cut, render_section, view_rotation
from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.section import SectionManager, parse_bodies
from onshape_mcp.server import call_tool, list_tools
from onshape_mcp.tools.section import call_section_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
INCH = 0.0254
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
RED = base64.b64encode(bytes([255, 0, 0])).decode()


def box_faces(low, high, inward=False):
    """The faces of a box as Onshape sends them, or of a box-shaped hole if inward."""
    faces = []
    for axis in range(3):
        for value, sign in ((low[axis], -1), (high[axis], 1)):
            u, v = (axis + 1) % 3, (axis + 2) % 3
            corners = []
            for a, b in ((0, 0), (1, 0), (1, 1), (0, 1)):
                corner = [0.0, 0.0, 0.0]
                corner[axis] = value
                corner[u] = (low, high)[a][u]
                corner[v] = (low, high)[b][v]
                corners.append(corner)
            if (sign < 0) != inward:
                corners.reverse()
            normal = [0.0, 0.0, 0.0]
            normal[axis] = float(-sign if inward else sign)
            facets = [
                {"vertices": [point(corners[i]) for i in triangle], "normal": point(normal)}
                for triangle in ((0, 1, 2), (0, 2, 3))
            ]
            faces.append({"id": f"F{len(faces)}", "facets": facets})
    return faces


def point(values):
    return {"btType": "BTVector3d-389", "x": values[0], "y": values[1], "z": values[2]}


def hollow_box(part_id="JHD"):
    """A 2 inch red cube centered on the origin with a closed 1 inch cavity."""
    return {
        "id": part_id,
        "bodyType": "SOLID",
        "appearance": {"color": RED},
        "faces": box_faces([-INCH] * 3, [INCH] * 3)
        + box_faces([-INCH / 2] * 3, [INCH / 2] * 3, inward=True),
    }


def decode(png):
    """Decode the unfiltered RGB PNGs that render_section writes."""
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    position, data = 8, b""
    while position < len(png):
        (length,) = struct.unpack(">I", png[position : position + 4])
        kind = png[position + 4 : position + 8]
        body = png[position + 8 : position + 8 + length]
        if kind == b"IHDR":
            width, height = struct.unpack(">II", body[:8])
        elif kind == b"IDAT":
            data += body
        position += 12 + length
    rows = np.frombuffer(zlib.decompress(data), np.uint8).reshape(height, 1 + width * 3)
    return rows[:, 1:].reshape(height, width, 3).astype(int)


def is_red(pixel):
    return pixel[0] > pixel[1] + 40


class TestCut:
    def body(self):
        return parse_bodies({"bodies": [hollow_box()]})["JHD"]

    def test_removes_side_facing_viewer(self):
        plane = Plane(np.zeros(3), np.array([0, 0, 1.0]))
        below = cut(self.body(), plane, np.array([0, 0, 1.0]))
        above = cut(self.body(), plane, np.array([0, 0, -1.0]))
        assert below.triangles[..., 2].max() == pytest.approx(0)
        assert below.triangles[..., 2].min() == pytest.approx(-INCH)
        assert above.triangles[..., 2].min() == pytest.approx(0)
        assert len(below.triangles) == len(below.faces)

    def test_keeps_exact_surface_area(self):
        """Catches gaps, overlaps and flipped pieces where triangles are split."""
        half = cut(self.body(), Plane(np.zeros(3), np.array([0, 0, 1.0])), np.array([0, 0, 1.0]))
        a, b, c = np.moveaxis(half.triangles, 1, 0)
        area_vectors = np.cross(b - a, c - a) / 2
        area = np.linalg.norm(area_vectors, axis=1).sum()
        # Outside: base 4 + sides 4 * 2. Cavity: floor 1 + sides 4 * 0.5.
        assert area == pytest.approx(15 * INCH**2)
        # All that's missing is the opening: 4 - 1 square inches facing +Z.
        assert area_vectors.sum(axis=0) == pytest.approx([0, 0, -3 * INCH**2])


class TestViewRotation:
    @pytest.mark.parametrize(
        "view", ["front", "back", "left", "right", "top", "bottom", "iso", "Isometric"]
    )
    def test_named_views_are_rotations(self, view):
        rotation = view_rotation(view)
        assert rotation @ rotation.T == pytest.approx(np.eye(3))
        assert np.linalg.det(rotation) == pytest.approx(1)

    def test_raw_matrix(self):
        assert view_rotation("1,0,0,5,0,1,0,5,0,0,1,5") == pytest.approx(np.eye(3))

    @pytest.mark.parametrize("view", ["sideways", "1,2,3"])
    def test_rejects_unknown_view(self, view):
        with pytest.raises(ValueError, match="Unknown view"):
            view_rotation(view)


class TestRender:
    def render(self, bodies, point=(0, 0, 0), view="top"):
        planes = [Plane(np.array(point, dtype=float), np.array([0, 0, 1.0]))]
        return decode(render_section(bodies, planes, view_rotation(view), 200, 200))

    def test_cut_material_is_hatched_and_cavity_is_not(self):
        image = self.render([parse_bodies({"bodies": [hollow_box()]})["JHD"]])
        wall = image[100, 20:45]
        cavity = image[95:105, 95:105].reshape(-1, 3)
        assert len(np.unique(wall, axis=0)) > 1
        assert len(np.unique(cavity, axis=0)) == 1
        assert is_red(cavity[0])
        assert (image[1, 1] == 255).all()

    def test_surface_is_not_filled(self):
        body = parse_bodies({"bodies": [{**hollow_box(), "bodyType": "SHEET"}]})["JHD"]
        wall = self.render([body])[100, 20:45]
        assert len(np.unique(wall, axis=0)) == 1

    def test_touching_part_does_not_hide_the_cut(self):
        """A pin filling the cavity shows as cut material, not as the cavity floor."""
        pin = {"id": "PIN", "faces": box_faces([-INCH / 2] * 3, [INCH / 2] * 3)}
        bodies = parse_bodies({"bodies": [hollow_box(), pin]})
        center = self.render(list(bodies.values()))[80:120, 80:120].reshape(-1, 3)
        assert not any(is_red(pixel) for pixel in center)
        assert len(np.unique(center, axis=0)) > 1

    def test_batches_do_not_change_the_image(self):
        bodies = [parse_bodies({"bodies": [hollow_box()]})["JHD"]]
        expected = self.render(bodies, view="iso")
        with patch("onshape_mcp.analysis.section._MAX_FRAGMENTS", 500):
            assert (self.render(bodies, view="iso") == expected).all()

    def test_nothing_left(self):
        body = parse_bodies({"bodies": [hollow_box()]})["JHD"]
        with pytest.raises(ValueError, match="removes everything"):
            self.render([body], point=(0, 0, -1))


class TestParseBodies:
    def test_fixes_winding_from_normals(self):
        body = hollow_box()
        expected = parse_bodies({"bodies": [body]})["JHD"].triangles
        for face in body["faces"]:
            for facet in face["facets"]:
                facet["vertices"].reverse()
        assert parse_bodies({"bodies": [body]})["JHD"].triangles == pytest.approx(expected)

    @pytest.mark.parametrize(
        "color, expected",
        [
            (RED, (1, 0, 0)),
            ([-1, 0, 0], (1, 0, 0)),
            (None, (0.7, 0.7, 0.7)),
            (["?", "?", "?"], (0.7, 0.7, 0.7)),
        ],
    )
    def test_color(self, color, expected):
        body = {**hollow_box(), "appearance": {"color": color}}
        assert parse_bodies({"bodies": [body]})["JHD"].color == pytest.approx(expected)

    def test_skips_empty_bodies(self):
        assert parse_bodies({"bodies": [{"id": "A", "faces": []}]}) == {}


def instance(instance_id, part_id="JHD", **extra):
    return {
        "id": instance_id,
        "type": "Part",
        "partId": part_id,
        "documentId": "d",
        "documentMicroversion": "mv",
        "elementId": "ps",
        "configuration": "default",
        **extra,
    }


def occurrence(*path, x=0.0, hidden=False):
    transform = list(IDENTITY)
    transform[3] = x
    return {"path": list(path), "transform": transform, "hidden": hidden}


class TestAssemblyBodies:
    @pytest.fixture
    def sections(self, onshape_client):
        onshape_client.get = AsyncMock(return_value={"bodies": [hollow_box()]})
        return SectionManager(onshape_client)

    @pytest.mark.asyncio
    async def test_places_copies_and_fetches_once(self, sections, onshape_client):
        definition = {
            "rootAssembly": {
                "instances": [instance("A"), {"id": "S", "type": "Assembly"}],
                "occurrences": [occurrence("A"), occurrence("S"), occurrence("S", "B", x=1.0)],
            },
            "subAssemblies": [{"instances": [instance("B")]}],
        }
        bodies, missing = await sections.get_assembly_bodies("d", definition, True)
        assert missing == 0
        assert [b.triangles[..., 0].mean() for b in bodies] == pytest.approx([0, 1])
        onshape_client.get.assert_called_once_with(
            "/api/v10/partstudios/d/d/m/mv/e/ps/tessellatedfaces", params={"partId": ["JHD"]}
        )

    @pytest.mark.asyncio
    async def test_hidden_and_suppressed(self, sections):
        definition = {
            "rootAssembly": {
                "instances": [instance("A"), instance("X", suppressed=True)],
                "occurrences": [
                    occurrence("A"),
                    occurrence("X"),
                    occurrence("S", hidden=True),
                    occurrence("S", "B"),
                ],
            },
            "subAssemblies": [{"instances": [instance("B")]}],
        }
        assert len((await sections.get_assembly_bodies("d", definition, True))[0]) == 2
        assert len((await sections.get_assembly_bodies("d", definition, False))[0]) == 1

    @pytest.mark.asyncio
    async def test_linked_document(self, sections, onshape_client):
        linked = instance("A", documentId="d2", documentVersion="v2", fullConfiguration="size=M5")
        definition = {
            "rootAssembly": {"instances": [linked], "occurrences": [occurrence("A")]},
        }
        await sections.get_assembly_bodies("d", definition, True)
        onshape_client.get.assert_called_once_with(
            "/api/v10/partstudios/d/d2/v/v2/e/ps/tessellatedfaces",
            params={"partId": ["JHD"], "configuration": "size=M5", "linkDocumentId": "d"},
        )

    @pytest.mark.asyncio
    async def test_unreadable_parts(self, sections, onshape_client):
        definition = {
            "rootAssembly": {
                "instances": [instance("A"), instance("B", elementId="other")],
                "occurrences": [occurrence("A"), occurrence("B")],
            },
        }
        good = {"bodies": [hollow_box()]}
        onshape_client.get = AsyncMock(side_effect=[good, RuntimeError("no access")])
        bodies, missing = await sections.get_assembly_bodies("d", definition, True)
        assert (len(bodies), missing) == (1, 1)

        onshape_client.get = AsyncMock(side_effect=RuntimeError("no access"))
        with pytest.raises(RuntimeError, match="no access"):
            await sections.get_assembly_bodies("d", definition, True)


def named_view(rotation, planes, column_major=False):
    frame = np.eye(4)
    frame[:3, :3] = rotation.T
    frame[:3, 3] = [1, 2, 3]
    matrix = frame.T if column_major else frame
    return {"viewMatrix": matrix.ravel().tolist(), "sectionPlanes": planes}


@pytest.fixture
def run(onshape_client):
    async def run_tool(**arguments):
        return await call_section_tool(
            "capture_section_screenshot",
            {**IDS, "outputWidth": 200, "outputHeight": 150, **arguments},
            SectionManager(onshape_client),
            AssemblyManager(onshape_client),
        )

    onshape_client.get = AsyncMock(return_value={"bodies": [hollow_box()]})
    return run_tool


class TestCaptureSectionScreenshot:
    @pytest.mark.asyncio
    async def test_plane_through_middle_by_default(self, run, tmp_path):
        path = tmp_path / "new" / "cut.png"
        image, text = await run(plane="Front", outputPath=str(path))
        png = base64.b64decode(image.data)
        assert decode(png).shape == (150, 200, 3)
        assert path.read_bytes() == png
        assert "Y = 0.000 in" in text.text
        assert "-1.000 to 1.000" in text.text

    @pytest.mark.asyncio
    async def test_position_in_inches(self, run):
        """Below the cavity the cut is solid; through it there is a hole."""
        shallow, _ = await run(plane="Top", position=-0.75, view="top")
        middle, _ = await run(plane="Top", position=0, view="top")
        centers = [
            decode(base64.b64decode(image.data))[65:85, 90:110].reshape(-1, 3)
            for image in (shallow, middle)
        ]
        assert len(np.unique(centers[0], axis=0)) > 1
        assert len(np.unique(centers[1], axis=0)) == 1

    @pytest.mark.asyncio
    async def test_position_outside_model(self, run):
        (result,) = await run(plane="Right", position=5)
        assert "X = 5.000 in doesn't cut the model" in result.text

    @pytest.mark.asyncio
    @pytest.mark.parametrize("arguments", [{}, {"plane": "Top", "namedView": "Cut"}])
    async def test_needs_one_kind_of_section(self, run, arguments):
        (result,) = await run(**arguments)
        assert "Give either plane or namedView" in result.text

    @pytest.mark.asyncio
    @pytest.mark.parametrize("column_major", [False, True])
    async def test_named_view_uses_saved_section_and_camera(
        self, run, onshape_client, column_major
    ):
        plane = {"center": [0, 0, 0], "normal": [1, 0, 0]}
        views = {"namedViews": {"Cut": named_view(view_rotation("right"), [plane], column_major)}}
        geometry = {"bodies": [hollow_box()]}
        onshape_client.get = AsyncMock(side_effect=[views, geometry])
        (image,) = await run(namedView="Cut")
        assert "/partstudios/d/d/e/e/namedViews" in onshape_client.get.call_args_list[0][0][0]

        onshape_client.get = AsyncMock(return_value=geometry)
        expected, _ = await run(plane="Right", view="right")
        assert image.data == expected.data

    @pytest.mark.asyncio
    async def test_named_view_problems(self, run, onshape_client):
        plane = {"center": [0, 0, 0], "normal": [1, 0, 0]}
        rotation = view_rotation("iso")
        onshape_client.get = AsyncMock(
            return_value={
                "namedViews": {
                    "Cut": named_view(rotation, [plane]),
                    "Plain": named_view(rotation, []),
                }
            }
        )
        (plain,) = await run(namedView="Plain")
        (missing,) = await run(namedView="Nope")
        assert "'Plain' has no section applied" in plain.text
        assert "'Nope' was not found. Named views with a section: Cut" in missing.text

    @pytest.mark.asyncio
    async def test_assembly(self, run, onshape_client):
        definition = {
            "rootAssembly": {
                "instances": [instance("A"), instance("B", part_id="GONE")],
                "occurrences": [occurrence("A"), occurrence("B")],
            }
        }
        onshape_client.get = AsyncMock(side_effect=[definition, {"bodies": [hollow_box()]}])
        image, text = await run(elementType="ASSEMBLY", plane="Top")
        assert image.type == "image"
        assert "Left out 1 part(s)" in text.text

    @pytest.mark.asyncio
    async def test_empty_and_api_errors(self, run, onshape_client):
        onshape_client.get = AsyncMock(return_value={"bodies": []})
        (empty,) = await run(plane="Top")
        assert "no geometry" in empty.text

        request = httpx.Request("GET", "https://x")
        response = httpx.Response(403, text="Forbidden", request=request)
        onshape_client.get = AsyncMock(
            side_effect=httpx.HTTPStatusError("bad", request=request, response=response)
        )
        (failed,) = await run(plane="Top")
        assert "API returned 403: Forbidden" in failed.text

    @pytest.mark.asyncio
    async def test_registered_in_server(self):
        assert "capture_section_screenshot" in {tool.name for tool in await list_tools()}
        with patch("onshape_mcp.server.section_manager") as sections:
            sections.get_part_studio_bodies = AsyncMock(
                return_value=list(parse_bodies({"bodies": [hollow_box()]}).values())
            )
            result = await call_tool("capture_section_screenshot", {**IDS, "plane": "Top"})
        assert result[0].type == "image"


class TestHide:
    @pytest.fixture
    def tube_and_nut(self, onshape_client):
        definition = {
            "rootAssembly": {
                "instances": [instance("tube"), instance("nut", part_id="NUT")],
                "occurrences": [occurrence("tube"), occurrence("nut")],
            }
        }
        small = {**hollow_box("NUT"), "faces": box_faces([0] * 3, [INCH / 4] * 3)}

        async def get(path, params=None):
            if "tessellatedfaces" not in path:
                return definition
            wanted = params["partId"]
            return {"bodies": [b for b in (hollow_box(), small) if b["id"] in wanted]}

        onshape_client.get = AsyncMock(side_effect=get)
        return definition

    @pytest.mark.asyncio
    async def test_hides_an_instance_without_a_section(self, run, onshape_client, tube_and_nut):
        image, text = await run(elementType="ASSEMBLY", hide=["tube"])
        assert image.type == "image"
        assert text.text == "Hidden: tube"
        assert onshape_client.get.call_args.kwargs["params"]["partId"] == ["NUT"]

    @pytest.mark.asyncio
    async def test_with_a_section(self, run, tube_and_nut):
        _, text = await run(elementType="ASSEMBLY", hide=["tube"], plane="Top")
        assert "spans Z = 0.000 to 0.250" in text.text

    @pytest.mark.asyncio
    async def test_hiding_a_subassembly_hides_what_is_in_it(self, onshape_client, tube_and_nut):
        occurrences = tube_and_nut["rootAssembly"]["occurrences"]
        occurrences[0]["path"] = ["sub", "tube"]
        sections = SectionManager(onshape_client)
        bodies, _ = await sections.get_assembly_bodies("d", tube_and_nut, True, [("sub",)])
        assert [body.triangles.max() for body in bodies] == [pytest.approx(INCH / 4)]

    @pytest.mark.asyncio
    async def test_part_studio(self, run, onshape_client):
        bodies = {"bodies": [hollow_box(), hollow_box("LID")]}
        onshape_client.get = AsyncMock(return_value=bodies)
        image, text = await run(hide=["LID"])
        assert text.text == "Hidden: LID"
        (nothing,) = await run(hide=["LID", "JHD"])
        assert "no geometry" in nothing.text

    @pytest.mark.asyncio
    async def test_unknown_ids_are_refused(self, run, tube_and_nut):
        (result,) = await run(elementType="ASSEMBLY", hide=["tube", "nope"])
        assert "Can't hide nope" in result.text
