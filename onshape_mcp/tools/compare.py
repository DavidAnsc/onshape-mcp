"""Tools for marking a moment in a document and proving what moved in an assembly since.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List

from mcp.types import TextContent, Tool

from ..analysis.compare import compare_assemblies
from ..api.assemblies import AssemblyManager
from ..api.documents import DocumentManager
from .errors import describe_error

_HISTORY_LENGTH = 15

COMPARE_TOOLS: List[Tool] = [
    Tool(
        name="compare_assembly",
        description=(
            "Prove what moved in an assembly between two moments: compares the position and "
            "rotation of every part, including those in subassemblies, and lists parts added or "
            "removed and mates that newly broke. Call it without 'before' ahead of an edit to get "
            "the current state's ID, then again with that ID afterwards. If you didn't, the same "
            "call lists recent edits, and Onshape can still compare against any of them. "
            "Doesn't change the model."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Assembly element ID"},
                "before": {
                    "type": "string",
                    "description": "State ID (microversion) to compare from. Leave out to get IDs",
                },
                "after": {
                    "type": "string",
                    "description": "State ID to compare to. Defaults to the assembly as it is now",
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
    Tool(
        name="create_version",
        description=(
            "Save the whole document as a named version, a restore point to make before big edits. "
            "The user can restore it from Onshape's version history. Also returns the state ID to "
            "pass to compare_assembly as 'before'. Versions are permanent: Onshape can't delete "
            "them, so make one per piece of work, not per edit."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "name": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Version name, e.g. 'Before replacing mates'",
                },
                "description": {"type": "string", "description": "Optional longer note"},
            },
            "required": ["documentId", "workspaceId", "name"],
        },
    ),
]

COMPARE_TOOL_NAMES = {tool.name for tool in COMPARE_TOOLS}


async def call_compare_tool(
    name: str,
    arguments: Dict[str, Any],
    assemblies: AssemblyManager,
    documents: DocumentManager,
) -> List[TextContent]:
    """Run one of COMPARE_TOOLS, reporting failures as text like the other tools do."""
    try:
        if name == "create_version":
            text = await _create_version(arguments, documents)
        elif arguments.get("before"):
            text = await _compare(arguments, assemblies)
        elif arguments.get("after"):
            raise ValueError("'after' needs 'before' as well")
        else:
            text = await _list_states(arguments, documents)
    except Exception as e:
        text = f"Error in {name}: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


async def _create_version(arguments: Dict[str, Any], documents: DocumentManager) -> str:
    version = await documents.create_version(
        arguments["documentId"],
        arguments["workspaceId"],
        arguments["name"],
        arguments.get("description", ""),
    )
    lines = [f"Created version '{version.get('name')}'. Version ID: {version.get('id')}"]
    if version.get("microversion"):
        lines.append(f"State ID, for compare_assembly: {version['microversion']}")
    return "\n".join(lines)


async def _compare(arguments: Dict[str, Any], assemblies: AssemblyManager) -> str:
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    before = arguments["before"]
    after = arguments.get("after")
    # Surfaces and other non-solid parts are left out unless asked for.
    params = {"includeNonSolids": "true"}
    return compare_assemblies(
        *await asyncio.gather(
            assemblies.get_assembly_definition(*ids, params=params, microversion_id=before),
            assemblies.get_assembly_definition(*ids, params=params, microversion_id=after),
            assemblies.get_features(*ids, microversion_id=before),
            assemblies.get_features(*ids, microversion_id=after),
        )
    )


async def _list_states(arguments: Dict[str, Any], documents: DocumentManager) -> str:
    ids = (arguments["documentId"], arguments["workspaceId"])
    current, history = await asyncio.gather(
        documents.get_current_microversion(*ids), documents.get_history(*ids)
    )
    recent = sorted(history, key=lambda entry: entry.get("date") or "", reverse=True)
    lines = [
        f"Current state ID: {current}",
        "Pass it as 'before' after your edits to see what moved.",
        "",
        f"Latest {min(len(recent), _HISTORY_LENGTH)} of {len(recent)} edits to this document, "
        "newest first. Each ID is the state just after that edit:",
    ]
    for entry in recent[:_HISTORY_LENGTH]:
        lines.append(
            f"- {entry.get('date')} {entry.get('description') or '(no description)'} "
            f"ID: {entry.get('microversionId')}"
        )
    return "\n".join(lines)
