"""Tool for reading mass and center of gravity.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from collections import Counter
from typing import Any, Dict, List, Tuple

from mcp.types import TextContent, Tool

from ..analysis.assembly_parts import PartSource, part_source, placed_parts
from ..analysis.interference import METERS_TO_INCHES
from ..api.assemblies import AssemblyManager
from ..api.history import HistoryManager
from ..api.mass import MassManager
from .errors import describe_error

_MAX_REQUESTS = 8

MASS_TOOLS: List[Tool] = [
    Tool(
        name="get_mass_properties",
        description=(
            "Mass and center of gravity of an Assembly or Part Studio, e.g. for a rocket's "
            "stability check. Every part needs a material set in Onshape first: parts without "
            "one are named, and the result is then marked INCOMPLETE and must not be relied on. "
            "Positions are measured from the assembly's or Part Studio's origin."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {
                    "type": "string",
                    "description": "Assembly or Part Studio element ID",
                },
                "elementType": {
                    "type": "string",
                    "enum": ["ASSEMBLY", "PARTSTUDIO"],
                    "description": "Type of element to measure",
                    "default": "ASSEMBLY",
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

MASS_TOOL_NAMES = {tool.name for tool in MASS_TOOLS}

_Ids = Tuple[str, str, str]


async def call_mass_tool(
    name: str,
    arguments: Dict[str, Any],
    masses: MassManager,
    assemblies: AssemblyManager,
    history: HistoryManager,
) -> List[TextContent]:
    """Run one of MASS_TOOLS, reporting failures as text like the other tools do."""
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    try:
        if arguments.get("elementType", "ASSEMBLY") == "ASSEMBLY":
            text = await _measure_assembly(ids, masses, assemblies)
        else:
            text = await _measure_part_studio(ids, masses, history)
    except Exception as e:
        text = f"Error in {name}: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


def _has_mass(properties: Dict[str, Any]) -> bool:
    return bool(properties.get("hasMass")) and bool(properties.get("mass"))


def _grams(properties: Dict[str, Any]) -> float:
    # Three values: calculated, then the lowest and highest possible.
    return properties["mass"][0] * 1000


def _format(grams: float, centroid: List[float], missing: List[str]) -> List[str]:
    lines = []
    if missing:
        lines += [
            f"INCOMPLETE: {len(missing)} part(s) couldn't be counted, so the real mass is higher "
            "and the center of gravity may be elsewhere. Set their materials in Onshape:",
            *(f"- {name}" for name in missing),
            "",
        ]
    inches = ", ".join(f'{a}={v * METERS_TO_INCHES:.3f}"' for a, v in zip("XYZ", centroid))
    millimeters = ", ".join(f"{a}={v * 1000:.2f}" for a, v in zip("XYZ", centroid))
    return [
        *lines,
        f"Mass: {grams:.2f} g",
        f"Center of gravity: {inches} ({millimeters} mm)",
    ]


async def _measure_part_studio(ids: _Ids, masses: MassManager, history: HistoryManager) -> str:
    source = PartSource(ids[0], f"w/{ids[1]}", ids[2], "", "")
    parts, names = await asyncio.gather(masses.get_parts(source), history.get_part_names(*ids))
    if not names:
        return "There are no parts in this Part Studio."
    known = {i: parts[i] for i in names if _has_mass(parts.get(i, {}))}
    missing = [f"{name} (no material)" for i, name in names.items() if i not in known]
    if not known:
        return "No part has a material, so there is no mass to report. Set materials in Onshape."
    total = sum(_grams(p) for p in known.values())
    centroid = [
        sum(_grams(p) * p["centroid"][axis] for p in known.values()) / total for axis in range(3)
    ]
    return "\n".join(
        [
            *_format(total, centroid, missing),
            "",
            "By part:",
            *(f"- {names[i]}: {_grams(p):.2f} g" for i, p in known.items()),
        ]
    )


async def _measure_assembly(ids: _Ids, masses: MassManager, assemblies: AssemblyManager) -> str:
    total, definition = await asyncio.gather(
        masses.get_assembly(*ids), assemblies.get_assembly_definition(*ids)
    )
    missing: List[str] = []
    # Onshape only counts the parts without mass, so look them up when there are any.
    if total.get("massMissingCount") or not _has_mass(total):
        missing = await _without_mass(ids, definition, masses)
        if not missing:
            count = total.get("massMissingCount") or "some"
            missing = [f"{count} part(s) that Onshape doesn't name"]
    if not _has_mass(total):
        return "\n".join(
            ["No part has a material, so there is no mass to report. Without mass:"]
            + [f"- {name}" for name in missing]
        )
    return "\n".join(_format(_grams(total), total["centroid"][:3], missing))


async def _without_mass(ids: _Ids, definition: Dict[str, Any], masses: MassManager) -> List[str]:
    """Name every part whose material isn't set, or couldn't be read."""
    needed: Dict[PartSource, Dict[str, List[str]]] = {}
    unknown = []
    for part in placed_parts(definition):
        if not part.instance.get("elementId") or not part.instance.get("partId"):
            unknown.append(f"{part.name} (Onshape didn't say which part this is)")
            continue
        source = part_source(ids[0], ids[1], part.instance)
        needed.setdefault(source, {}).setdefault(part.instance["partId"], []).append(part.name)

    limit = asyncio.Semaphore(_MAX_REQUESTS)

    async def read(source: PartSource, part_ids: List[str]) -> Dict[str, Dict[str, Any]]:
        async with limit:
            return await masses.get_parts(source, part_ids)

    results = await asyncio.gather(
        *(read(source, list(parts)) for source, parts in needed.items()), return_exceptions=True
    )
    missing: Counter[str] = Counter()
    for parts, result in zip(needed.values(), results):
        for part_id, names in parts.items():
            if isinstance(result, BaseException):
                reason = f"couldn't be checked: {describe_error(result)}"
            elif _has_mass(result.get(part_id, {})):
                continue
            else:
                reason = "no material"
            for name in names:
                missing[f"{name} ({reason})"] += 1
    return [*missing, *unknown]
