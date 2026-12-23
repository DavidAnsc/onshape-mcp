"""The exact mode of check_assembly_interference, which intersects real shapes.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List

from mcp.types import TextContent

from ..analysis.assembly_parts import measure_parts, placed_parts
from ..analysis.interference import check_overlap, get_world_aabb
from ..analysis.mesh_overlap import find_overlaps, format_overlaps
from ..api.assemblies import AssemblyManager
from ..api.partstudio import PartStudioManager
from ..api.section import SectionManager
from .errors import describe_error


async def call_exact_interference(
    arguments: Dict[str, Any],
    assemblies: AssemblyManager,
    partstudios: PartStudioManager,
    sections: SectionManager,
) -> List[TextContent]:
    """Find true overlaps, reporting failures as text like the other tools do."""
    try:
        text = await _check(arguments, assemblies, partstudios, sections)
    except ImportError:
        text = "Error checking interference: exact needs the manifold3d package (pip install -e .)"
    except Exception as e:
        text = f"Error checking interference: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


async def _check(
    arguments: Dict[str, Any],
    assemblies: AssemblyManager,
    partstudios: PartStudioManager,
    sections: SectionManager,
) -> str:
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    parts = placed_parts(await assemblies.get_assembly_definition(*ids))
    boxes, unmeasured = await measure_parts(partstudios, *ids[:2], parts)
    problems = {part.name: unmeasured[part.path] for part in parts if part.path in unmeasured}

    # Bounding boxes are quick to compare, and parts whose boxes are apart can't overlap.
    placed = [(p, get_world_aabb(boxes[p.path], p.transform)) for p in parts if p.path in boxes]
    pairs = [
        (first, second)
        for index, (first, first_box) in enumerate(placed)
        for second, second_box in placed[index + 1 :]
        if check_overlap(first_box, second_box)
    ]
    needed = list({part.path: part for pair in pairs for part in pair}.values())
    bodies, unread = await sections.get_placed_bodies(ids[0], needed)
    for part in needed:
        if part.path in unread:
            error = unread[part.path]
            problems[part.name] = describe_error(error) if error else "Onshape sent no geometry"
    pairs = [(a, b) for a, b in pairs if a.path in bodies and b.path in bodies]

    # Intersecting takes a while, so keep it off the event loop.
    overlaps, slivers, bad_meshes = await asyncio.to_thread(find_overlaps, pairs, bodies)
    return format_overlaps(overlaps, slivers, len(pairs), {**problems, **bad_meshes})
