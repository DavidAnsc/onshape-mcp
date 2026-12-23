"""Tests for changing many mates and groups at once, with automatic undo."""

import copy
from unittest.mock import AsyncMock, patch

import httpx
import pytest

from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.documents import DocumentManager
from onshape_mcp.server import call_tool
from onshape_mcp.tools.batch import call_batch_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]


def mate(feature_id, *instances, kind="FASTENED"):
    entities = [{"matedOccurrence": [i]} for i in instances]
    data = {"name": f"{feature_id} name", "mateType": kind, "matedEntities": entities}
    return {"id": feature_id, "featureType": "mate", "featureData": data}


def group(feature_id, *instances):
    data = {"name": f"{feature_id} name", "occurrences": [{"occurrence": [i]} for i in instances]}
    return {"id": feature_id, "featureType": "mateGroup", "featureData": data}


class FakeOnshape:
    """An assembly with history. Actions in `breaks` go wrong when applied."""

    def __init__(self):
        parts = ["tube", "nut", "lid"]
        source = {"documentId": "d", "documentMicroversion": "m", "fullConfiguration": "default"}
        sub = {"id": "sub", "name": "sub", "type": "Assembly", "elementId": "S", **source}
        self.states = {
            "s0": {
                "parts": {name: 0.0 for name in parts},
                "features": [mate("a", "tube", "nut"), mate("b", "tube", "lid", kind="SLIDER")],
                "broken": set(),
            }
        }
        self.instances = [
            {"id": n, "name": n, "type": "Part", "elementId": "ps", "partId": n, **source}
            for n in parts
        ] + [sub]
        self.subassemblies = [{"elementId": "S", **source, "features": [mate("inner", "x", "y")]}]
        self.order = ["s0"]
        self.breaks = {}
        self.restored = []

    @property
    def now(self):
        return self.order[-1]

    def edit(self, change, action=None):
        state = copy.deepcopy(self.states[self.now])
        change(state)
        effect = self.breaks.get(action)
        if effect == "move":
            state["parts"]["lid"] += 0.01
        elif effect == "mate":
            state["broken"].add("b")
        self.order.append(f"s{len(self.states)}")
        self.states[self.now] = state
        return {"sourceMicroversion": self.now}

    async def modify(self, d, w, e, delete=(), suppress=(), unsuppress=()):
        def change(state):
            if self.breaks.get("modify") == "ignored":
                return
            for i in (*delete, *suppress):
                state["parts"].pop(i)
                state["broken"] |= {
                    f["id"]
                    for f in state["features"]
                    for entity in f["featureData"].get("matedEntities", [])
                    if entity["matedOccurrence"] == [i]
                }
            state["gone"] = {*state.get("gone", ()), *delete}
            state["suppressed"] = {*state.get("suppressed", ()), *suppress} - {*unsuppress}
            for i in unsuppress:
                state["parts"][i] = 0.0

        self.edit(change, "modify")
        return {}  # Onshape's documentation doesn't say what this returns

    async def definition(self, d, w, e, params=None, microversion_id=None):
        state = self.states[microversion_id]
        return {
            "rootAssembly": {
                "instances": [
                    {**i, "suppressed": i["id"] in state.get("suppressed", ())}
                    for i in self.instances
                    if i["id"] not in state.get("gone", ())
                ],
                "features": state["features"],
                "occurrences": [
                    {"path": [n], "transform": [*IDENTITY[:3], x, *IDENTITY[4:]]}
                    for n, x in state["parts"].items()
                ],
            },
            "subAssemblies": self.subassemblies,
        }

    async def features(self, d, w, e, microversion_id=None):
        state = self.states[microversion_id]
        return {
            "features": [
                {"featureId": f["id"], "name": f["featureData"]["name"]} for f in state["features"]
            ],
            "featureStates": {i: {"featureStatus": "ERROR"} for i in state["broken"]},
        }

    async def delete(self, d, w, e, feature_id):
        effect = self.breaks.get(feature_id)
        if isinstance(effect, Exception):
            raise effect

        def change(state):
            state["features"] = [f for f in state["features"] if f["id"] != feature_id]

        response = self.edit(change, feature_id)
        if effect == "timeout":
            raise httpx.ReadTimeout("")
        return response

    async def create_group(self, d, w, e, name, instance_ids):
        response = self.edit(lambda s: s["features"].append(group(name, *instance_ids)), name)
        status = "ERROR" if self.breaks.get(name) == "status" else "OK"
        return {**response, "featureState": {"featureStatus": status}}

    async def history(self, d, w):
        return [{"microversionId": state} for state in reversed(self.order)]

    async def restore(self, d, w, e, state):
        self.restored.append(state)
        self.order.append(f"s{len(self.states)}")
        self.states[self.now] = self.states[state]

    async def run(self, **arguments):
        assemblies, organize, documents = AsyncMock(), AsyncMock(), AsyncMock()
        assemblies.get_assembly_definition = self.definition
        assemblies.get_features = self.features
        assemblies.delete_feature = self.delete
        assemblies.modify_instances = self.modify
        organize.create_group = self.create_group
        documents.get_current_microversion = AsyncMock(side_effect=lambda *_: self.now)
        documents.get_history = self.history
        documents.restore_element = self.restore
        [content] = await call_batch_tool(
            "apply_assembly_changes", {**IDS, **arguments}, assemblies, organize, documents
        )
        return content.text


@pytest.fixture
def onshape():
    return FakeOnshape()


SWAP = {"deleteFeatureIds": ["a"], "createGroups": [{"name": "g", "instanceIds": ["tube", "nut"]}]}


class TestSuccess:
    @pytest.mark.asyncio
    async def test_deletes_before_grouping(self, onshape):
        text = await onshape.run(**SWAP)
        assert text.startswith("Applied all 2 change(s)")
        assert text.index("delete 'a name'") < text.index("create group 'g'")
        assert "for compare_assembly: s0" in text
        assert "hold these together" not in text
        assert onshape.restored == []

    @pytest.mark.asyncio
    async def test_reports_parts_left_loose(self, onshape):
        text = await onshape.run(deleteFeatureIds=["a"])
        assert "- tube and nut (was a name)" in text


class TestChecks:
    @pytest.mark.asyncio
    async def test_check_only_changes_nothing(self, onshape):
        groups = [{"name": "g", "instanceIds": ["tube", "lid", "sub"]}]
        text = await onshape.run(createGroups=groups, checkOnly=True)
        assert "Nothing was changed" in text
        assert "both ends of the SLIDER mate 'b name'" in text
        assert "sub has 1 mate(s) inside it (inner name)" in text
        assert onshape.order == ["s0"]

    @pytest.mark.asyncio
    async def test_warns_about_existing_group(self, onshape):
        onshape.states["s0"]["features"].append(group("old", "tube"))
        assert "tube already in group 'old name'" in await onshape.run(**SWAP, checkOnly=True)

    @pytest.mark.asyncio
    @pytest.mark.parametrize(
        "arguments, problem",
        [
            ({}, "give createGroups"),
            ({"deleteFeatureIds": ["a", "zz"]}, "no mate, connector or group with ID zz"),
            ({"createGroups": [{"name": "g", "instanceIds": ["zz"]}]}, "no top-level instance"),
            ({"createGroups": [{"name": "g", "instanceIds": []}]}, "has no instances"),
            ({"deleteFeatureIds": [str(i) for i in range(41)]}, "limit of 40"),
        ],
    )
    async def test_bad_requests_change_nothing(self, onshape, arguments, problem):
        text = await onshape.run(**arguments)
        assert "nothing was changed" in text and problem in text
        assert onshape.order == ["s0"]


class TestInstances:
    @pytest.mark.asyncio
    async def test_deletes_leftover_part_with_its_mate(self, onshape):
        text = await onshape.run(deleteInstanceIds=["nut"], deleteFeatureIds=["a"])
        assert text.startswith("Applied all 2 change(s). No other part moved")
        assert "- delete nut" in text
        assert "will probably break" not in text
        assert "hold these together" not in text

    @pytest.mark.asyncio
    async def test_undoes_if_a_mate_is_left_dangling(self, onshape):
        text = await onshape.run(deleteInstanceIds=["nut"])
        assert text.startswith("UNDONE")
        assert "a name: OK -> ERROR" in text
        assert "Caused by: delete nut" in text
        assert "these hold it and will probably break" in text

    @pytest.mark.asyncio
    async def test_undoes_if_another_part_moves(self, onshape):
        onshape.breaks["modify"] = "move"
        text = await onshape.run(deleteInstanceIds=["nut"], deleteFeatureIds=["a"])
        assert text.startswith("UNDONE")
        assert "lid: moved" in text

    @pytest.mark.asyncio
    async def test_suppress_pauses_mates_and_unsuppress_brings_parts_back(self, onshape):
        text = await onshape.run(suppressInstanceIds=["nut"])
        assert text.startswith("Applied all 1 change(s)")
        assert "stop working until it is unsuppressed: a name" in text
        assert "nut" not in onshape.states[onshape.now]["parts"]
        text = await onshape.run(unsuppressInstanceIds=["nut"])
        assert text.startswith("Applied all 1 change(s)")

    @pytest.mark.asyncio
    async def test_notices_when_nothing_happened(self, onshape):
        onshape.breaks["modify"] = "ignored"
        text = await onshape.run(deleteInstanceIds=["nut"], deleteFeatureIds=["a"])
        assert "nut: the requested change didn't happen" in text

    @pytest.mark.asyncio
    async def test_check_only_lists_what_uses_the_part(self, onshape):
        text = await onshape.run(deleteInstanceIds=["lid"], checkOnly=True)
        assert "Nothing was changed" in text and "b name" in text
        assert onshape.order == ["s0"]

    @pytest.mark.asyncio
    @pytest.mark.parametrize(
        "arguments, problem",
        [
            ({"deleteInstanceIds": ["zz"]}, "no top-level instance with ID zz"),
            ({"unsuppressInstanceIds": ["nut"]}, "nut is already unsuppressed"),
            (
                {"deleteInstanceIds": ["nut"], "suppressInstanceIds": ["nut"]},
                "listed for more than one change",
            ),
            (
                {
                    "deleteInstanceIds": ["nut"],
                    "createGroups": [{"name": "g", "instanceIds": ["nut", "lid"]}],
                },
                "can't be removed and grouped",
            ),
        ],
    )
    async def test_bad_requests(self, onshape, arguments, problem):
        text = await onshape.run(**arguments)
        assert "nothing was changed" in text and problem in text

    @pytest.mark.asyncio
    async def test_request(self, onshape_client):
        onshape_client.post = AsyncMock(return_value={})
        await AssemblyManager(onshape_client).modify_instances("d", "w", "e", suppress=["nut"])
        assert onshape_client.post.call_args.args == ("/api/v9/assemblies/d/d/w/w/e/e/modify",)
        data = onshape_client.post.call_args.kwargs["data"]
        assert data["suppressInstances"] == ["nut"] and data["deleteInstances"] == []


class TestUndo:
    @pytest.mark.asyncio
    @pytest.mark.parametrize("effect, problem", [("move", "lid: moved"), ("mate", "OK -> ERROR")])
    async def test_finds_the_step_that_did_damage(self, onshape, effect, problem):
        extra = [mate(f"m{i}", "nut", "lid") for i in range(6)]
        onshape.states["s0"]["features"] += extra
        onshape.breaks["m3"] = effect
        text = await onshape.run(deleteFeatureIds=[f"m{i}" for i in range(6)])
        assert text.startswith("UNDONE")
        assert problem in text
        assert "Caused by: delete 'm3 name'" in text
        assert "b name (SLIDER mate): tube, lid" in text
        assert onshape.restored == ["s0"]

    @pytest.mark.asyncio
    async def test_group_with_error(self, onshape):
        onshape.breaks["g"] = "status"
        text = await onshape.run(**SWAP)
        assert text.startswith("UNDONE")
        assert "Failed at: create group 'g': Onshape reports ERROR" in text

    @pytest.mark.asyncio
    async def test_refused_first_step_needs_no_undo(self, onshape):
        response = httpx.Response(400, text="bad", request=httpx.Request("DELETE", "http://x"))
        onshape.breaks["a"] = httpx.HTTPStatusError("", request=response.request, response=response)
        assert (await onshape.run(**SWAP)).startswith("Nothing was changed.")
        assert onshape.restored == []

    @pytest.mark.asyncio
    async def test_unanswered_step_is_undone(self, onshape):
        onshape.breaks["a"] = "timeout"
        assert (await onshape.run(**SWAP)).startswith("UNDONE")
        assert onshape.restored == ["s0"]

    @pytest.mark.asyncio
    async def test_keeps_someone_elses_edits(self, onshape):
        original = onshape.create_group

        async def interrupted(*args):
            onshape.edit(lambda state: None)
            return await original(*args)

        onshape.create_group = interrupted
        onshape.breaks["g"] = "status"
        text = await onshape.run(**SWAP)
        assert text.startswith("NOT UNDONE")
        assert "state ID s0" in text
        assert onshape.restored == []

    @pytest.mark.asyncio
    async def test_failed_undo_is_reported(self, onshape):
        onshape.breaks["g"] = "status"
        onshape.restore = AsyncMock(side_effect=RuntimeError("offline"))
        text = await onshape.run(**SWAP)
        assert text.startswith("UNDO FAILED OR UNCONFIRMED: offline")
        assert "STILL CHANGED" in text


@pytest.mark.asyncio
async def test_restore_only_touches_one_tab(onshape_client):
    onshape_client.post = AsyncMock(return_value={})
    await DocumentManager(onshape_client).restore_element("d", "w", "e", "s0")
    onshape_client.post.assert_called_once_with(
        "/api/v6/documents/d/w/w/restore/m/s0",
        data={"defaultRestoreStrategy": "KEEP", "elementIdToStrategyOverride": {"e": "REPLACE"}},
    )


@pytest.mark.asyncio
async def test_registered_in_server():
    documents = AsyncMock()
    documents.get_current_microversion.side_effect = RuntimeError("offline")
    with patch("onshape_mcp.server.document_manager", documents):
        [content] = await call_tool("apply_assembly_changes", IDS)
    assert content.text == "Error in apply_assembly_changes, nothing was changed: offline"
