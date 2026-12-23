"""Tool for checking screws and nuts against the holes they sit in.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List, Tuple

from mcp.types import TextContent, Tool

from ..analysis.assembly_parts import PartSource, PlacedPart, part_source, placed_parts
from ..analysis.hole_fit import (
    Cylinder,
    format_hole_fit,
    is_fastener,
    is_washer,
    main_cylinder,
    matching_holes,
    offset,
    place_cylinders,
    thread_size,
)
from ..api.assemblies import AssemblyManager
from ..api.history import HistoryManager
from .errors import describe_error

_MAX_REQUESTS = 8

HOLE_FIT_TOOLS: List[Tool] = [
    Tool(
        name="check_hole_fit",
        description=(
            "Compare every screw, bolt and nut in an assembly, including subassemblies, with the "
            "holes it sits in. Finds holes too small for the screw to pass through, such as "
            "2.9 mm for M3, tight or off-center ones, and fasteners with no hole. Sizes are "
            "judged by ISO 273 for M1.6 to M12, and approximately for others. Makes one request "
            "per Part Studio. Doesn't change the model."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Assembly element ID"},
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

HOLE_FIT_TOOL_NAMES = {tool.name for tool in HOLE_FIT_TOOLS}

_Path = Tuple[str, ...]


async def call_hole_fit_tool(
    name: str, arguments: Dict[str, Any], assemblies: AssemblyManager, history: HistoryManager
) -> List[TextContent]:
    """Run one of HOLE_FIT_TOOLS, reporting failures as text like the other tools do."""
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    try:
        definition = await assemblies.get_assembly_definition(*ids)
        text = await _check(ids, definition, history)
    except Exception as e:
        text = f"Error in {name}: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


async def read_cylinders(
    ids: Tuple[str, str, str], parts: List[PlacedPart], history: HistoryManager
) -> Tuple[Dict[_Path, List[Cylinder]], Dict[_Path, str]]:
    """Get every part's cylinders, placed in the assembly.

    Returns:
        Cylinders by part path, and the reason by part path for those that couldn't be read
    """
    needed: Dict[PartSource, List[PlacedPart]] = {}
    problems: Dict[_Path, str] = {}
    for part in parts:
        if part.instance.get("elementId") and part.instance.get("partId"):
            needed.setdefault(part_source(ids[0], ids[1], part.instance), []).append(part)
        else:
            problems[part.path] = "Onshape didn't say which part this is"
    limit = asyncio.Semaphore(_MAX_REQUESTS)

    async def read(source: PartSource) -> Dict[str, List[Dict[str, Any]]]:
        async with limit:
            return await history.get_cylinders(source)

    results = await asyncio.gather(*(read(source) for source in needed), return_exceptions=True)
    cylinders: Dict[_Path, List[Cylinder]] = {}
    for members, result in zip(needed.values(), results):
        for part in members:
            if isinstance(result, BaseException):
                problems[part.path] = describe_error(result)
            elif part.instance["partId"] not in result:
                problems[part.path] = "not a solid part in its Part Studio"
            else:
                cylinders[part.path] = place_cylinders(
                    result[part.instance["partId"]], part.transform
                )
    return cylinders, problems


async def _check(
    ids: Tuple[str, str, str], definition: Dict[str, Any], history: HistoryManager
) -> str:
    parts = placed_parts(definition)
    fasteners = [part for part in parts if is_fastener(part.instance)]
    if not fasteners:
        return "There are no screws, bolts or nuts in this assembly."
    cylinders, problems = await read_cylinders(ids, parts, history)
    unchecked = [f"{p.name}: {problems[p.path]}" for p in parts if p.path in problems]
    others = [
        part
        for part in parts
        if part.path in cylinders
        and not is_fastener(part.instance)
        and not is_washer(part.instance.get("name", ""))
    ]

    results = []
    for fastener in fasteners:
        if fastener.path in problems:
            continue
        size, own = thread_size(fastener.instance), cylinders[fastener.path]
        if size is None or not own:
            reason = "its size isn't in its name or settings" if own else "it has no round faces"
            unchecked.append(f"{fastener.name}: {reason}")
            continue
        holes = []
        for part in others:
            found = matching_holes(own, cylinders[part.path], size)
            if found:
                holes.append((part, found[0], offset(found[0], main_cylinder(own))))
        results.append((fastener, size, holes))
    return format_hole_fit(results, unchecked)
