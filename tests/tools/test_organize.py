"""Tests for the organizing tools (outlines, renaming, editing, grouping)."""

from unittest.mock import AsyncMock

import httpx
import pytest

from onshape_mcp.api.assemblies import AssemblyManager
from onshape_mcp.api.organize import NAME_PROPERTY_ID, OrganizeManager
from onshape_mcp.server import list_tools
from onshape_mcp.tools.organize import ORGANIZE_TOOL_NAMES, call_organize_tool

IDS = {"documentId": "d", "workspaceId": "w", "elementId": "e"}


def quantity(parameter_id, expression):
    return {
        "btType": "BTMParameterQuantity-147",
        "parameterId": parameter_id,
        "expression": expression,
    }


def occurrence(instance_id):
    return {"btType": "BTMIndividualOccurrenceQuery-626", "path": [instance_id]}


@pytest.fixture
def part_studio():
    return {
        "serializationVersion": "1.2",
        "sourceMicroversion": "mv",
        "libraryVersion": 7,
        "featureStates": {"E/1": {"featureStatus": "OK"}, "H1": {"featureStatus": "ERROR"}},
        "features": [
            {"featureId": "SK1", "name": "Sketch 1", "featureType": "newSketch"},
            {
                "featureId": "E/1",
                "name": "Extrude 1",
                "featureType": "extrude",
                "parameters": [
                    {
                        "btType": "BTMParameterEnum-145",
                        "parameterId": "operationType",
                        "value": "NEW",
                    },
                    {
                        "btType": "BTMParameterQueryList-148",
                        "parameterId": "entities",
                        "queries": [{"featureId": "SK1"}],
                    },
                    quantity("depth", "5 mm"),
                    {
                        "btType": "BTMParameterBoolean-144",
                        "parameterId": "hasDraft",
                        "value": False,
                    },
                    quantity("draftAngle", "3 deg"),
                ],
            },
            {
                "featureId": "H1",
                "name": "#featureName",
                "featureType": "hole",
                "suppressed": True,
                "parameters": [
                    quantity("holeDiameter", "1 mm"),
                    quantity("holeDiameterV2", "2 mm"),
                    quantity("holeDiameterV3", "3 mm"),
                    quantity("holeDiameterToleranceBoundLower", "4 mm"),
                ],
            },
        ],
    }


@pytest.fixture
def assembly():
    return {
        "featureStates": {},
        "features": [
            {
                "btType": "BTMMateGroup-65",
                "featureId": "G1",
                "name": "bolts",
                "featureType": "mateGroup",
                "parameters": [
                    {
                        "parameterId": "occurrencesQuery",
                        "queries": [occurrence("I1"), occurrence("I2")],
                    }
                ],
            },
            {
                "btType": "BTMMate-64",
                "featureId": "M1",
                "name": "Fastened 1",
                "featureType": "mate",
                "parameters": [{"parameterId": "mateType", "value": "FASTENED"}],
            },
        ],
    }


@pytest.fixture
def run(onshape_client):
    async def _run(tool, /, **arguments):
        result = await call_organize_tool(
            tool, arguments, OrganizeManager(onshape_client), AssemblyManager(onshape_client)
        )
        return result[0].text

    onshape_client.post = AsyncMock(return_value={"featureState": {"featureStatus": "OK"}})
    return _run


@pytest.mark.asyncio
async def test_tools_are_registered_once():
    names = [tool.name for tool in await list_tools()]
    assert ORGANIZE_TOOL_NAMES <= set(names)
    assert len(names) == len(set(names)) == 55


@pytest.mark.asyncio
async def test_feature_outline(run, onshape_client, part_studio):
    onshape_client.get = AsyncMock(return_value=part_studio)
    text = await run("get_feature_outline", **IDS)
    assert (
        "2. Extrude 1 (extrude) ID: E/1\n   operationType=NEW, depth=5 mm\n   uses: Sketch 1"
        in text
    )
    assert "[ERROR, suppressed]\n   holeDiameterV3=3 mm" in text
    assert "draftAngle" not in text and "Tolerance" not in text


@pytest.mark.asyncio
async def test_assembly_outline(run, onshape_client, assembly):
    definition = {
        "rootAssembly": {
            "instances": [
                {"id": "I1", "name": "M3 nut <1>", "isStandardContent": True},
                {"id": "I2", "name": "M3 nut <2>", "isStandardContent": True},
                {"id": "P1", "name": "plate <1>"},
            ],
            "features": [
                {
                    "id": "M1",
                    "featureData": {
                        "matedEntities": [
                            {"matedOccurrence": ["I1"]},
                            {"matedOccurrence": ["P1", "nested"]},
                        ]
                    },
                }
            ],
        }
    }
    onshape_client.get = AsyncMock(side_effect=[definition, assembly])
    text = await run("get_assembly_outline", **IDS)
    assert onshape_client.get.call_args_list[0].kwargs["params"] == {"includeMateFeatures": "true"}
    assert text.index("plate x1") < text.index("Hardware:") < text.index("- M3 nut x2")
    assert "M3 nut <1> ID: I1 | group: bolts" in text
    assert "Fastened 1 (FASTENED mate) ID: M1\n   between: M3 nut <1>, plate <1>" in text


@pytest.mark.asyncio
async def test_rename_changes_only_the_name(run, onshape_client, part_studio):
    onshape_client.get = AsyncMock(return_value=part_studio)
    text = await run("rename_features", **IDS, renames=[{"featureId": "E/1", "name": "plate"}])
    assert text == "Renamed 1 of 1 features:\n- Extrude 1 -> plate (OK)"
    call = onshape_client.post.call_args
    assert call.args[0] == "/api/v9/partstudios/d/d/w/w/e/e/features/featureid/E%2F1"
    assert call.kwargs["data"]["sourceMicroversion"] == "mv"
    assert call.kwargs["data"]["feature"] == {**part_studio["features"][1], "name": "plate"}


@pytest.mark.asyncio
async def test_rename_keeps_going_after_a_failure(run, onshape_client, assembly):
    onshape_client.get = AsyncMock(return_value=assembly)
    response = httpx.Response(400, text="nope", request=httpx.Request("POST", "http://x"))
    onshape_client.post.side_effect = [
        httpx.HTTPStatusError("bad", request=response.request, response=response),
        {"featureState": {"featureStatus": "OK"}},
    ]
    renames = [
        {"featureId": "G1", "name": "a"},
        {"featureId": "missing", "name": "b"},
        {"featureId": "M1", "name": "c"},
    ]
    text = await run("rename_features", **IDS, elementType="ASSEMBLY", renames=renames)
    assert text.startswith("Renamed 1 of 3")
    assert "FAILED bolts: API returned 400: nope" in text
    assert "FAILED missing: no feature" in text
    assert "/assemblies/" in onshape_client.post.call_args.args[0]


@pytest.mark.asyncio
async def test_mates_with_built_in_connectors_are_never_written(run, onshape_client, assembly):
    assembly["features"][1]["mateConnectors"] = [{"featureId": "MC1"}]
    onshape_client.get = AsyncMock(return_value=assembly)
    mate = {"elementType": "ASSEMBLY", **IDS}
    renames = [{"featureId": "M1", "name": "x"}]
    assert "left alone" in await run("rename_features", **mate, renames=renames)
    changes = {"mateType": "SLIDER"}
    assembly["features"][1]["parameters"][0]["btType"] = "BTMParameterEnum-145"
    assert "left alone" in await run("edit_feature", **mate, featureId="M1", parameters=changes)
    onshape_client.post.assert_not_called()


@pytest.mark.asyncio
async def test_edit_feature(run, onshape_client, part_studio):
    onshape_client.get = AsyncMock(return_value=part_studio)
    changes = {"depth": "12 mm", "hasDraft": True, "operationType": "ADD"}
    text = await run("edit_feature", **IDS, featureId="E/1", parameters=changes)
    assert "depth: 5 mm -> 12 mm" in text
    sent = onshape_client.post.call_args.kwargs["data"]["feature"]["parameters"]
    assert (sent[0]["value"], sent[2]["expression"], sent[3]["value"]) == ("ADD", "12 mm", True)


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "changes,message",
    [
        ({"nope": "1"}, "no parameter 'nope'"),
        ({"entities": "x"}, "selects geometry"),
        ({"hasDraft": "yes"}, "true or false"),
    ],
)
async def test_edit_feature_rejects(run, onshape_client, part_studio, changes, message):
    onshape_client.get = AsyncMock(return_value=part_studio)
    assert message in await run("edit_feature", **IDS, featureId="E/1", parameters=changes)
    onshape_client.post.assert_not_called()


@pytest.mark.asyncio
async def test_rename_item(run, onshape_client):
    await run("rename_item", itemType="PART", **IDS, partId="J/D", name="lid")
    call = onshape_client.post.call_args
    assert call.args[0] == "/api/v9/metadata/d/d/w/w/e/e/p/J%2FD"
    assert call.kwargs["data"] == {"properties": [{"propertyId": NAME_PROPERTY_ID, "value": "lid"}]}

    await run("rename_item", itemType="TAB", **IDS, partId="J/D", name="lid")
    assert onshape_client.post.call_args.args[0] == "/api/v9/metadata/d/d/w/w/e/e"

    await run("rename_item", itemType="DOCUMENT", documentId="d", name="lid")
    assert onshape_client.post.call_args.args[0] == "/api/v10/documents/d"


@pytest.mark.asyncio
async def test_rename_item_failures(run, onshape_client):
    # A forgotten partId must not rename the whole tab.
    text = await run("rename_item", itemType="PART", **IDS, name="lid")
    assert "also needs partId" in text
    onshape_client.post.assert_not_called()

    failed = {"properties": [{"status": "FAILED", "errorMessage": "locked"}]}
    onshape_client.post.return_value = failed
    assert "locked" in await run("rename_item", itemType="TAB", **IDS, name="lid")


@pytest.mark.asyncio
async def test_create_group(run, onshape_client):
    onshape_client.post.return_value = {
        "feature": {"featureId": "G9"},
        "featureState": {"featureStatus": "OK"},
    }
    text = await run("create_group", **IDS, name="M3", instanceIds=["I1", "I2", "I1"])
    assert "2 instances" in text and "G9" in text
    feature = onshape_client.post.call_args.kwargs["data"]["feature"]
    assert feature["parameters"][0]["queries"] == [occurrence("I1"), occurrence("I2")]


@pytest.mark.asyncio
async def test_update_group(run, onshape_client, assembly):
    onshape_client.get = AsyncMock(return_value=assembly)
    text = await run("update_group", **IDS, groupId="G1", add=["I3", "I2"], remove=["I1"])
    assert "now has 2 instances" in text
    feature = onshape_client.post.call_args.kwargs["data"]["feature"]
    assert feature["parameters"][0]["queries"] == [occurrence("I2"), occurrence("I3")]


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "arguments,message",
    [
        ({"groupId": "G1", "remove": ["I1", "I2"]}, "cannot be empty"),
        ({"groupId": "G1", "remove": ["I7"]}, "not in the group: I7"),
        ({"groupId": "M1", "add": ["I7"]}, "is not a group"),
    ],
)
async def test_update_group_rejects(run, onshape_client, assembly, arguments, message):
    onshape_client.get = AsyncMock(return_value=assembly)
    assert message in await run("update_group", **IDS, **arguments)
    onshape_client.post.assert_not_called()
