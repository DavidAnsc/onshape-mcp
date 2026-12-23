"""Tool for looking at a Part Studio part by part.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List, Tuple

from mcp.types import TextContent, Tool

from ..analysis.part_outline import find_uses, format_part_outline
from ..api.assemblies import AssemblyManager
from ..api.documents import DocumentManager
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager
from .errors import describe_error

_MAX_REQUESTS = 8

PARTS_TOOLS: List[Tool] = [
    Tool(
        name="get_part_outline",
        description=(
            "Readable list of a Part Studio's parts, to work out what each one is before naming "
            "it: size, volume, holes and faces, the features that shaped it, and which "
            "assemblies in the document use it, how many copies and what it is mated or grouped "
            "with. Features that leave no faces of their own, such as moves, aren't listed; use "
            "explain_feature for those. Makes one request per assembly in the document."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Part Studio element ID"},
                "includeAssemblies": {
                    "type": "boolean",
                    "description": "Also say where each part is used. Turn off to save requests",
                    "default": True,
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

PARTS_TOOL_NAMES = {tool.name for tool in PARTS_TOOLS}


async def call_parts_tool(
    name: str,
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    documents: DocumentManager,
    assemblies: AssemblyManager,
) -> List[TextContent]:
    """Run one of PARTS_TOOLS, reporting failures as text like the other tools do."""
    try:
        ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
        feature_list = await organize.get_features(*ids, "PARTSTUDIO")
        feature_ids = [f["featureId"] for f in feature_list.get("features", [])]
        measured, names = await asyncio.gather(
            history.measure(*ids, feature_ids), history.get_part_names(*ids)
        )
        uses, notes = None, []
        if arguments.get("includeAssemblies", True):
            try:
                uses, notes = await _read_uses(ids, documents, assemblies)
            except Exception as e:
                notes = [f"Couldn't list the document's assemblies: {describe_error(e)}"]
        text = "\n".join([format_part_outline(measured, names, feature_list, uses), *notes])
    except Exception as e:
        text = f"Error in {name}: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


async def _read_uses(
    ids: Tuple[str, str, str], documents: DocumentManager, assemblies: AssemblyManager
) -> Tuple[Dict[str, Dict[str, List[str]]], List[str]]:
    """Find where the parts are used, and name every assembly that couldn't be read."""
    document_id, workspace_id, element_id = ids
    tabs = await documents.get_elements(document_id, workspace_id, element_type="ASSEMBLY")
    limit = asyncio.Semaphore(_MAX_REQUESTS)

    async def read(tab_id: str) -> Dict[str, List[str]]:
        async with limit:
            definition = await assemblies.get_assembly_definition(
                document_id, workspace_id, tab_id, params={"includeMateFeatures": "true"}
            )
        return find_uses(definition, document_id, element_id)

    results = await asyncio.gather(*(read(tab.id) for tab in tabs), return_exceptions=True)
    uses: Dict[str, Dict[str, List[str]]] = {}
    notes = []
    for tab, result in zip(tabs, results):
        if isinstance(result, BaseException):
            notes.append(f"\nCouldn't read assembly '{tab.name}': {describe_error(result)}")
        else:
            # Two tabs can have the same name.
            uses[tab.name if tab.name not in uses else f"{tab.name} ({tab.id})"] = result
    return uses, notes
