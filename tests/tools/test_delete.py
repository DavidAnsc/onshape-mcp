"""Tests for deleting many Part Studio features at once, with automatic undo."""

from unittest.mock import AsyncMock, patch

import httpx
import pytest

from onshape_mcp.server import call_tool
from onshape_mcp.tools.delete import call_delete_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}


def feature(key, *uses):
    parameters = [{"featureId": i} for i in uses]
    return {"featureId": key, "name": f"{key} name", "featureType": "x", "parameters": parameters}


class FakeStudio:
    """Sketch S1 makes extrude E1. S2 is unused, and H relies on S2 without saying so."""

    def __init__(self):
        self.features = [feature("S1"), feature("E1", "S1"), feature("S2"), feature("H")]
        self.original = list(self.features)
        self.order = ["s0"]
        self.failing = None
        self.breaks = False

    async def delete(self, d, w, e, feature_id):
        if self.failing and feature_id == self.failing[0]:
            raise self.failing[1]
        self.features = [f for f in self.features if f["featureId"] != feature_id]
        self.order.append(f"s{len(self.order)}")
        return {"sourceMicroversion": self.order[-1]}

    async def feature_list(self, *_):
        broken = self.breaks and len(self.features) < len(self.original)
        states = {"H": {"featureStatus": "ERROR"}} if broken else {}
        return {"features": self.features, "featureStates": states}

    async def measure(self, *_):
        solid = any(f["featureId"] == "E1" for f in self.features)
        bodies = {"P": {"faces": 6, "volume": 1, "limits": [0, 0, 0, 1, 1, 1]}} if solid else {}
        return {"bodies": bodies, "created": {}}

    async def restore(self, *_):
        self.features = self.original

    async def run(self, *feature_ids, **extra):
        partstudios, organize, history, self.documents = (AsyncMock() for _ in range(4))
        partstudios.delete_feature = self.delete
        organize.get_features = self.feature_list
        history.measure = self.measure
        history.get_part_names.return_value = {"P": "Lid"}
        self.documents.get_current_microversion.return_value = "s0"
        self.documents.get_history.side_effect = lambda *_: [
            {"microversionId": s} for s in reversed(self.order)
        ]
        self.documents.restore_element.side_effect = self.restore
        [content] = await call_delete_tool(
            "delete_features",
            {**IDS, "featureIds": list(feature_ids), **extra},
            partstudios,
            organize,
            history,
            self.documents,
        )
        return content.text

    @property
    def left(self):
        return [f["featureId"] for f in self.features]


@pytest.fixture
def studio():
    return FakeStudio()


@pytest.mark.asyncio
async def test_deletes_last_first_and_reports_parts(studio):
    text = await studio.run("S1", "E1")
    assert text.startswith("Deleted 2. No remaining feature broke")
    assert text.index("E1 name") < text.index("S1 name")
    assert "Lid: part disappeared" in text
    assert studio.left == ["S2", "H"]


@pytest.mark.asyncio
async def test_no_part_changed(studio):
    assert "No part changed." in await studio.run("S2")


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "ids, problem",
    [
        (["S1"], "'E1 name' (ID: E1) uses S1 name"),
        (["nope"], "no feature with ID nope"),
        ([], "give featureIds"),
        ([str(i) for i in range(41)], "limit of 40"),
    ],
)
async def test_refusals_change_nothing(studio, ids, problem):
    text = await studio.run(*ids)
    assert "nothing was changed" in text and problem in text
    assert studio.order == ["s0"]


@pytest.mark.asyncio
async def test_check_only(studio):
    assert "Would delete 1" in await studio.run("S2", checkOnly=True)
    assert studio.order == ["s0"]


@pytest.mark.asyncio
async def test_undoes_when_another_feature_breaks(studio):
    studio.breaks = True
    text = await studio.run("S2")
    assert text.startswith("UNDONE")
    assert "H name: now has the state ERROR" in text
    studio.documents.restore_element.assert_called_once_with("d", "w", "e", "s0")


@pytest.mark.asyncio
async def test_undoes_when_a_step_fails(studio):
    studio.failing = ("S1", httpx.ReadTimeout("slow"))
    text = await studio.run("S1", "E1")
    assert text.startswith("UNDONE")
    assert "Failed at 'S1 name': slow" in text


@pytest.mark.asyncio
async def test_refused_first_step_needs_no_undo(studio):
    response = httpx.Response(400, text="bad", request=httpx.Request("DELETE", "http://x"))
    error = httpx.HTTPStatusError("", request=response.request, response=response)
    studio.failing = ("S2", error)
    assert (await studio.run("S2")).startswith("Nothing was changed.")


@pytest.mark.asyncio
async def test_keeps_someone_elses_edits(studio):
    studio.breaks = True
    studio.order.append("theirs")
    assert (await studio.run("S2")).startswith("NOT UNDONE")
    studio.documents.restore_element.assert_not_called()


@pytest.mark.asyncio
async def test_registered_in_server():
    documents = AsyncMock()
    documents.get_current_microversion.side_effect = RuntimeError("offline")
    with patch("onshape_mcp.server.document_manager", documents):
        [content] = await call_tool("delete_features", {**IDS, "featureIds": ["x"]})
    assert content.text == "Error in delete_features, nothing was changed: offline"


@pytest.mark.asyncio
async def test_never_claims_nothing_changed_when_the_state_is_unknown(studio):
    """A deletion that went through, followed by a refused request for the new state."""

    async def delete(d, w, e, feature_id):
        await FakeStudio.delete(studio, d, w, e, feature_id)
        response = httpx.Response(429, request=httpx.Request("GET", "http://x"))
        studio.documents.get_current_microversion.side_effect = httpx.HTTPStatusError(
            "", request=response.request, response=response
        )
        return {}

    studio.delete = delete
    text = await studio.run("S2")
    assert text.startswith("UNDONE")
    assert studio.left == ["S1", "E1", "S2", "H"]
