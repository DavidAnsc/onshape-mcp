"""Tests for renaming many things in a Part Studio at once."""

import copy
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from onshape_mcp.api.documents import DocumentManager, ElementInfo
from onshape_mcp.api.history import HistoryManager
from onshape_mcp.api.organize import OrganizeManager
from onshape_mcp.server import call_tool
from onshape_mcp.tools.organize import call_organize_tool
from onshape_mcp.tools.rename import call_rename_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}


def http_error(status, **headers):
    response = httpx.Response(status, headers=headers, text="no")
    return httpx.HTTPStatusError("x", request=httpx.Request("POST", "http://x"), response=response)


class Studio:
    """A Part Studio that remembers its names, standing in for Onshape."""

    def __init__(self, client):
        self.features = {"f1": "Extrude 1", "f2": "Extrude 2", "v": "###size = #value"}
        self.parts = {"P": "Part 1", "Q": "Part 2"}
        self.tab = "Part Studio 1"
        self.volume = 1.0
        self.states = {}
        self.writes = []
        self.on_write = lambda name: None  # may raise, before the name is saved
        self.after_write = lambda name: None

        self.organize = OrganizeManager(client)
        self.organize.get_features = AsyncMock(side_effect=self._features)
        self.organize.update_feature = AsyncMock(side_effect=self._update)
        self.organize.rename_element = AsyncMock(side_effect=self._rename)
        self.history = HistoryManager(client)
        self.history.get_part_names = AsyncMock(side_effect=lambda *a: dict(self.parts))
        self.history.measure = AsyncMock(side_effect=self._measure)
        self.documents = DocumentManager(client)
        self.documents.get_elements = AsyncMock(
            side_effect=lambda *a: [ElementInfo(id="e", name=self.tab, elementType="PARTSTUDIO")]
        )

    def _features(self, *args):
        return {
            "features": [
                {
                    "featureId": key,
                    "name": name,
                    "featureType": "assignVariable" if key == "v" else "extrude",
                }
                for key, name in self.features.items()
            ],
            "featureStates": copy.deepcopy(self.states),
        }

    def _measure(self, *args):
        body = {"faces": 6, "volume": self.volume, "limits": [0, 0, 0, 1, 1, 1]}
        return {"bodies": {"P": body}, "created": {}}

    def _write(self, name, save):
        self.on_write(name)
        self.writes.append(name)
        save()
        self.after_write(name)

    def _update(self, d, w, e, kind, feature, feature_list):
        key = feature["featureId"]
        self._write(feature["name"], lambda: self.features.update({key: feature["name"]}))
        return "OK"

    def _rename(self, d, w, e, name, part_id=None):
        if part_id:
            self._write(name, lambda: self.parts.update({part_id: name}))
        else:
            self._write(name, lambda: setattr(self, "tab", name))

    async def rename(self, features=None, parts=None, **arguments):
        arguments["features"] = [{"featureId": k, "name": n} for k, n in (features or {}).items()]
        arguments["parts"] = [{"partId": k, "name": n} for k, n in (parts or {}).items()]
        [content] = await call_rename_tool(
            "apply_renames", {**IDS, **arguments}, self.organize, self.history, self.documents
        )
        return content.text


@pytest.fixture
def studio(onshape_client):
    return Studio(onshape_client)


ALL = {"features": {"f1": "Lid", "f2": "Holes"}, "parts": {"P": "Lid"}, "tabName": "Case"}


@pytest.mark.asyncio
async def test_renames_everything(studio):
    text = await studio.rename(**ALL)
    assert text.startswith("Renamed 4. No part changed and no feature broke:")
    assert "- feature 'Extrude 1' -> 'Lid'" in text
    assert "Warnings" not in text  # a part and a feature may share a name
    assert (studio.features["f1"], studio.parts["P"], studio.tab) == ("Lid", "Lid", "Case")


@pytest.mark.asyncio
async def test_check_only(studio):
    text = await studio.rename({"f1": "Extrude 2"}, checkOnly=True)
    assert text.startswith("Would rename 1. Nothing was changed:")
    assert "2 features will be named 'Extrude 2'" in text
    assert studio.writes == []
    studio.history.measure.assert_not_called()


@pytest.mark.parametrize(
    "request_, reason",
    [
        ({"features": {"zz": "A", "f1": "B"}}, "no feature with ID zz"),
        ({"parts": {"zz": "A"}}, "no part with ID zz"),
        ({"features": {"v": "A"}}, "is a variable"),
        ({"features": {"f1": " "}}, "is blank"),
        ({"features": {"f1": "Extrude 1"}}, "nothing to rename"),
        ({"features": {str(i): "A" for i in range(41)}}, "more than the limit of 40"),
        ({}, "nothing to rename"),
    ],
)
@pytest.mark.asyncio
async def test_refuses_the_whole_request(studio, request_, reason):
    text = await studio.rename(**request_)
    assert "nothing was changed" in text and reason in text
    assert studio.writes == []


@pytest.mark.asyncio
async def test_refuses_an_id_listed_twice(studio):
    twice = [{"featureId": "f1", "name": "A"}, {"featureId": "f1", "name": "B"}]
    [content] = await call_rename_tool(
        "apply_renames",
        {**IDS, "features": twice},
        studio.organize,
        studio.history,
        studio.documents,
    )
    assert "feature f1 is listed 2 times" in content.text


def fail_on(name, error):
    def check(written):
        if written == name:
            raise error

    return check


@pytest.mark.asyncio
async def test_failure_puts_names_back(studio):
    studio.on_write = fail_on("Holes", http_error(400))
    text = await studio.rename(**ALL)
    assert text.startswith("UNDONE")
    assert "Failed at feature 'Extrude 2' -> 'Holes': API returned 400" in text
    assert studio.writes == ["Lid", "Extrude 1"]


@pytest.mark.asyncio
async def test_undoes_a_rename_that_was_saved_but_never_answered(studio):
    studio.after_write = fail_on("Holes", httpx.ReadTimeout("timed out"))
    text = await studio.rename(**ALL)
    assert text.startswith("UNDONE")
    assert studio.features["f2"] == "Extrude 2"


@pytest.mark.asyncio
async def test_request_limit_stops_without_undoing(studio):
    studio.on_write = fail_on("Holes", http_error(429, **{"Retry-After": "7200"}))
    text = await studio.rename(**ALL)
    assert text.startswith("STOPPED, NOT UNDONE")
    assert "resets in about 2.0 hours" in text
    renamed, not_renamed = text.split("Not renamed:")
    assert "Renamed:\n- feature 'Extrude 1' -> 'Lid'" in renamed
    assert not_renamed.count("->") == 3
    assert studio.writes == ["Lid"]


@pytest.mark.parametrize(
    "change, reason",
    [
        ({"volume": 2.0}, "Part 1: shape or position changed"),
        ({"states": {"f2": {"featureStatus": "ERROR"}}}, "Extrude 2: now has the state ERROR"),
    ],
)
@pytest.mark.asyncio
async def test_undoes_if_the_model_changed(studio, change, reason):
    studio.after_write = lambda name: studio.__dict__.update(change)
    text = await studio.rename({"f1": "Lid"})
    assert text.startswith("UNDONE") and reason in text
    assert studio.features["f1"] == "Extrude 1"


@pytest.mark.asyncio
async def test_features_that_were_already_broken_dont_matter(studio):
    studio.states = {"f2": {"featureStatus": "ERROR"}}
    assert (await studio.rename({"f1": "Lid"})).startswith("Renamed 1.")


@pytest.mark.asyncio
async def test_says_if_the_result_cant_be_checked(studio):
    studio.history.measure.side_effect = [studio._measure(), http_error(500)]
    text = await studio.rename({"f1": "Lid"})
    assert "COULDN'T CHECK the result (API returned 500" in text
    assert studio.features["f1"] == "Lid"


@pytest.mark.asyncio
async def test_says_if_undo_fails(studio):
    def fail(name):
        if name in ("Holes", "Extrude 1"):
            raise http_error(500)

    studio.on_write = fail
    text = await studio.rename(**ALL)
    assert text.startswith("UNDO INCOMPLETE. Still renamed:\n- feature 'Extrude 1' -> 'Lid'")


@pytest.mark.asyncio
async def test_says_if_undo_cant_be_confirmed(studio):
    studio.on_write = fail_on("Holes", http_error(400))
    studio.history.get_part_names.side_effect = [studio.parts, http_error(500)]
    assert (await studio.rename(**ALL)).startswith("UNDO UNCONFIRMED")


@pytest.mark.asyncio
async def test_registered_in_server(studio):
    with (
        patch("onshape_mcp.server.organize_manager", studio.organize),
        patch("onshape_mcp.server.history_manager", studio.history),
        patch("onshape_mcp.server.document_manager", studio.documents),
    ):
        [content] = await call_tool("apply_renames", {**IDS, "tabName": "Case", "checkOnly": True})
    assert "tab 'Part Studio 1' -> 'Case'" in content.text


class TestRenameFeatures:
    async def rename(self, studio, *feature_ids):
        renames = [{"featureId": i, "name": f"new {i}"} for i in feature_ids]
        [content] = await call_organize_tool(
            "rename_features", {**IDS, "renames": renames}, studio.organize, AsyncMock()
        )
        return content.text

    @pytest.mark.asyncio
    async def test_refuses_variables(self, studio):
        text = await self.rename(studio, "v", "f1")
        assert "Renamed 1 of 2" in text and "FAILED ###size" in text

    @pytest.mark.asyncio
    async def test_stops_at_the_request_limit(self, studio):
        studio.on_write = fail_on("new f1", http_error(429))
        text = await self.rename(studio, "f1", "f2")
        assert "STOPPED at Extrude 1, 2 left" in text
        assert studio.organize.update_feature.call_count == 1
