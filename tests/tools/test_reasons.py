"""Tests for explaining why a feature has an error."""

from unittest.mock import AsyncMock, patch

import pytest

from onshape_mcp.api.history import HistoryManager
from onshape_mcp.server import call_tool
from onshape_mcp.tools.organize import call_organize_tool
from onshape_mcp.tools.reasons import assembly_reasons, part_studio_reason

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}
ID_TUPLE = ("d", "w", "e")


def mate(feature_id, name, *instances):
    entities = [{"matedOccurrence": [i]} for i in instances]
    data = {"name": name, "mateType": "FASTENED", "matedEntities": entities}
    return {"id": feature_id, "featureType": "mate", "featureData": data}


DEFINITION = {
    "rootAssembly": {
        "instances": [{"id": i, "name": f"{i} <1>"} for i in ("tube", "lid", "nut")],
        "features": [mate("m1", "Fastened 1", "tube", "lid"), mate("m2", "Fastened 2", "nut")],
    }
}


@pytest.fixture
def assemblies():
    manager = AsyncMock()
    manager.get_assembly_definition.return_value = DEFINITION
    return manager


class TestAssembly:
    @pytest.mark.asyncio
    async def test_lists_what_else_holds_the_parts(self, assemblies):
        reasons = await assembly_reasons(ID_TUPLE, assemblies, ["new"], ["tube"])
        assert "may conflict: Fastened 1 (FASTENED mate): tube <1>, lid <1>" in reasons["new"]
        assert "Fastened 2" not in reasons["new"]

    @pytest.mark.asyncio
    async def test_nothing_else(self, assemblies):
        reasons = await assembly_reasons(ID_TUPLE, assemblies, ["m2"])
        assert "nothing else holds" in reasons["m2"]

    @pytest.mark.asyncio
    async def test_never_raises(self, assemblies):
        assemblies.get_assembly_definition.side_effect = RuntimeError("offline")
        reasons = await assembly_reasons(ID_TUPLE, assemblies, ["m1"])
        assert reasons == {"m1": "Couldn't look for a reason: offline"}

    @pytest.mark.asyncio
    async def test_create_group(self, assemblies):
        organize = AsyncMock()
        organize.create_group.return_value = {
            "feature": {"featureId": "g"},
            "featureState": {"featureStatus": "ERROR"},
        }
        arguments = {**IDS, "name": "g", "instanceIds": ["tube", "lid"]}
        [content] = await call_organize_tool("create_group", arguments, organize, assemblies)
        assert "state: ERROR" in content.text
        assert "Fastened 1" in content.text

    @pytest.mark.asyncio
    @pytest.mark.parametrize("status, explained", [("ERROR", True), ("OK", False)])
    async def test_create_mate(self, assemblies, status, explained):
        assemblies.add_feature.return_value = {
            "feature": {"featureId": "new"},
            "featureState": {"featureStatus": status},
        }
        arguments = {
            **IDS,
            "firstInstanceId": "tube",
            "secondInstanceId": "nut",
            "firstFaceId": "A",
            "secondFaceId": "B",
        }
        with patch("onshape_mcp.server.assembly_manager", assemblies):
            [content] = await call_tool("create_fastened_mate", arguments)
        assert ("Its state is ERROR" in content.text) == explained
        assert ("Fastened 1" in content.text) == explained
        assert assemblies.get_assembly_definition.called == explained

    @pytest.mark.asyncio
    async def test_get_assembly_features(self, assemblies):
        assemblies.get_features.return_value = {
            "features": [{"featureId": "m1", "name": "A"}, {"featureId": "g", "name": "B"}],
            "featureStates": {"m1": {"featureStatus": "ERROR"}, "g": {"featureStatus": "OK"}},
        }
        with patch("onshape_mcp.server.assembly_manager", assemblies):
            [content] = await call_tool("get_assembly_features", IDS)
        assert content.text.count("Onshape gives no reason") == 1


class TestPartStudio:
    SKETCH = {"featureId": "S", "name": "Sketch 1"}
    EXTRUDE = {"featureId": "E", "name": "Extrude 1", "parameters": [{"featureId": "S"}]}

    async def reason(self, onshape_client, value):
        onshape_client.post = AsyncMock(return_value={"result": {"value": value}})
        feature_list = {"features": [self.SKETCH, self.EXTRUDE]}
        return await part_studio_reason(
            ID_TUPLE, HistoryManager(onshape_client), self.EXTRUDE, feature_list
        )

    @pytest.mark.asyncio
    async def test_uses_onshapes_error(self, onshape_client):
        text = await self.reason(onshape_client, "EXTRUDE_NO_SELECTED_REGION")
        assert text == "Onshape's reason: EXTRUDE_NO_SELECTED_REGION"
        assert 'makeId("E")' in onshape_client.post.call_args.kwargs["data"]["script"]

    @pytest.mark.asyncio
    async def test_falls_back_to_dependencies(self, onshape_client):
        text = await self.reason(onshape_client, "")
        assert text == "Onshape gives no reason. It depends on: Sketch 1"

    @pytest.mark.asyncio
    async def test_edit_feature(self):
        organize, history = AsyncMock(), AsyncMock()
        quantity = {
            "btType": "BTMParameterQuantity-147",
            "parameterId": "depth",
            "expression": "1 mm",
        }
        feature = {**self.EXTRUDE, "parameters": [quantity]}
        organize.get_features.return_value = {"features": [feature]}
        organize.update_feature.return_value = "ERROR"
        history.get_feature_error.return_value = "BAD_DEPTH"
        arguments = {**IDS, "featureId": "E", "parameters": {"depth": "0 mm"}}
        [content] = await call_organize_tool(
            "edit_feature", arguments, organize, AsyncMock(), history
        )
        assert "Onshape's reason: BAD_DEPTH" in content.text
