"""Tool for proving what did or didn't move in an assembly.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List

import httpx
from mcp.types import TextContent, Tool

from ..analysis.compare import compare_assemblies
from ..api.assemblies import AssemblyManager
from ..api.documents import DocumentManager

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
        if arguments.get("before"):
            text = await _compare(arguments, assemblies)
        elif arguments.get("after"):
            raise ValueError("'after' needs 'before' as well")
        else:
            text = await _list_states(arguments, documents)
    except httpx.HTTPStatusError as e:
        text = f"Error in {name}: API returned {e.response.status_code}: {e.response.text[:300]}"
    except Exception as e:
        text = f"Error in {name}: {str(e) or type(e).__name__}"
    return [TextContent(type="text", text=text)]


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
