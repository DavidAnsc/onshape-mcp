"""Tests for the screenshot with several parts and features in different colors."""

import base64
from unittest.mock import AsyncMock, patch

import pytest

from onshape_mcp.server import call_tool
from onshape_mcp.tools.highlight import call_highlight_tool
from tests.tools.test_explain import IDS, managers  # noqa: F401
from tests.tools.test_section import INCH, box_faces, decode


@pytest.fixture
def studio(managers, onshape_client):  # noqa: F811
    """Three cubes in a row along X. Extrude 7 made the top of the middle one."""
    organize, history, sections = managers
    bodies = []
    for number, part_id in enumerate(("L", "M", "R")):
        x = (number - 1) * 3 * INCH
        faces = box_faces([x - INCH, -INCH, -INCH], [x + INCH, INCH, INCH])
        for face in faces:
            face["id"] = f"{part_id}{face['id']}"
        bodies.append({"id": part_id, "bodyType": "SOLID", "faces": faces})
    onshape_client.get = AsyncMock(return_value={"bodies": bodies})
    del sections.get_part_studio_bodies  # use the real one
    history.get_part_names = AsyncMock(return_value={"L": "Left", "M": "Middle", "R": "Right"})

    async def measure(d, w, e, feature_ids):
        made = {"f": [{"id": "MF5", "body": "M"}]}
        return {"bodies": {}, "created": {i: made.get(i, []) for i in feature_ids}}

    history.measure = AsyncMock(side_effect=measure)
    return managers


async def capture(studio, *items, **arguments):
    return await call_highlight_tool(
        "capture_highlighted_screenshot", {**IDS, "itemIds": list(items), **arguments}, *studio
    )


def colors_at(image, *columns):
    pixels = decode(base64.b64decode(image.data))
    return [tuple(pixels[300, column]) for column in columns]


@pytest.mark.asyncio
async def test_each_item_has_its_own_color(studio):
    image, text = await capture(studio, "L", "f", view="top")
    left, middle, right = colors_at(image, 130, 400, 670)
    assert left[0] > 2 * left[2]  # red
    assert middle[2] > 2 * middle[0]  # blue
    assert right[0] == right[1] == right[2]  # gray
    assert "- red: part 'Left' ID: L" in text.text
    assert "- blue: feature 'Extrude 7' ID: f" in text.text


@pytest.mark.asyncio
async def test_feature_colors_only_its_own_faces(studio):
    image, _ = await capture(studio, "f", view="front")
    [middle] = colors_at(image, 400)
    assert middle[0] == middle[1] == middle[2]


@pytest.mark.asyncio
async def test_cut(studio):
    image, text = await capture(studio, "M", view="front", plane="Front", position=0.5)
    assert "Cut at Y = 0.500 in" in text.text
    middle, right = colors_at(image, 405, 675)
    assert middle[0] > middle[1] + 20  # the cut keeps the part's color
    assert right[0] == right[1] == right[2]


@pytest.mark.asyncio
async def test_lists_features_without_faces(studio):
    _, text = await capture(studio, "L", "sk")
    assert "no faces of theirs:\n- feature 'Sketch 1' ID: sk" in text.text


@pytest.mark.parametrize(
    "items, arguments, reason",
    [
        (["zz"], {}, "no part or feature with ID zz"),
        ([], {}, "give 1 to 8 itemIds"),
        ([str(i) for i in range(9)], {}, "give 1 to 8 itemIds"),
        (["L"], {"position": 1}, "'position' needs 'plane'"),
        (["L"], {"view": "sideways"}, "Unknown view"),
        (["L"], {"plane": "Top", "position": 9}, "doesn't cut the model"),
    ],
)
@pytest.mark.asyncio
async def test_errors(studio, items, arguments, reason):
    [content] = await capture(studio, *items, **arguments)
    assert content.text.startswith("Error in capture_highlighted_screenshot:")
    assert reason in content.text


@pytest.mark.asyncio
async def test_registered_in_server(studio):
    names = ("organize_manager", "history_manager", "section_manager")
    patches = [patch(f"onshape_mcp.server.{n}", m) for n, m in zip(names, studio)]
    with patches[0], patches[1], patches[2]:
        image, _ = await call_tool("capture_highlighted_screenshot", {**IDS, "itemIds": ["L"]})
    assert image.mimeType == "image/png"
