"""Tool for taking a screenshot with a section applied.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
import base64
from pathlib import Path
from typing import Any, Dict, Iterable, List

import numpy as np
from mcp.types import ImageContent, TextContent, Tool

from ..analysis.assembly_parts import placed_parts
from ..analysis.section import Body, Plane, render_section, view_rotation
from ..api.assemblies import AssemblyManager
from ..api.section import SectionManager
from .errors import describe_error

_METERS_PER_INCH = 0.0254

# World axis perpendicular to each of Onshape's default planes.
_PLANE_AXES = {"Right": 0, "Front": 1, "Top": 2}

SECTION_TOOLS: List[Tool] = [
    Tool(
        name="capture_section_screenshot",
        description=(
            "Screenshot of a Part Studio or Assembly cut open by a section, or with some parts "
            "hidden, to see or check what is inside. To hide parts, e.g. the tube around an "
            "assembly, give hide, alone or with a section. For a section, either give a plane, or give namedView to use a section the user applied "
            "in Onshape: a section on their screen can only be read once it is saved as a named "
            "view, so ask them to do that. The side facing the viewer is removed and cut material "
            "is hatched. Doesn't change the model. Drawn by this server, so shading differs "
            "slightly from the other screenshot tools."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {
                    "type": "string",
                    "description": "Part Studio or Assembly element ID",
                },
                "elementType": {
                    "type": "string",
                    "enum": ["PARTSTUDIO", "ASSEMBLY"],
                    "description": "Type of element to capture",
                    "default": "PARTSTUDIO",
                },
                "plane": {
                    "type": "string",
                    "enum": list(_PLANE_AXES),
                    "description": "Cut parallel to this default plane. Not used with namedView",
                },
                "position": {
                    "type": "number",
                    "description": (
                        "Where to cut, in inches: the X coordinate for Right, Y for Front, Z for "
                        "Top. Leave out to cut through the middle of the model"
                    ),
                },
                "namedView": {
                    "type": "string",
                    "description": "Name of a saved view with a section applied",
                },
                "hide": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": (
                        "Parts to leave out of the picture: part IDs in a Part Studio, or instance "
                        "IDs in an Assembly. For a part inside a subassembly, give the whole ID "
                        "from get_assembly_positions, e.g. 'M1 > M2'"
                    ),
                },
                "view": {
                    "type": "string",
                    "description": (
                        "iso/isometric, front/back/left/right/top/bottom, or a raw 12-number view "
                        "matrix. Defaults to the saved camera direction with namedView, else iso"
                    ),
                },
                "outputWidth": {
                    "type": "integer",
                    "description": "Image width in pixels",
                    "default": 800,
                    "minimum": 1,
                    "maximum": 2000,
                },
                "outputHeight": {
                    "type": "integer",
                    "description": "Image height in pixels",
                    "default": 600,
                    "minimum": 1,
                    "maximum": 2000,
                },
                "showAllParts": {
                    "type": "boolean",
                    "description": "Show assembly instances even if they are hidden",
                    "default": True,
                },
                "outputPath": {
                    "type": "string",
                    "description": "Optional local file path to also save the PNG to",
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

SECTION_TOOL_NAMES = {tool.name for tool in SECTION_TOOLS}


async def call_section_tool(
    name: str,
    arguments: Dict[str, Any],
    sections: SectionManager,
    assemblies: AssemblyManager,
) -> List[TextContent | ImageContent]:
    """Run one of SECTION_TOOLS, reporting failures as text like the other tools do."""
    try:
        return await _capture(arguments, sections, assemblies)
    except Exception as e:
        return [TextContent(type="text", text=f"Error in {name}: {describe_error(e)}")]


async def _capture(
    arguments: Dict[str, Any], sections: SectionManager, assemblies: AssemblyManager
) -> List[TextContent | ImageContent]:
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    element_type = arguments.get("elementType", "PARTSTUDIO")
    named_view = arguments.get("namedView")
    hide = list(dict.fromkeys(arguments.get("hide") or []))
    plane_name = arguments.get("plane")
    if (named_view and plane_name) or not (named_view or plane_name or hide):
        raise ValueError("Give either plane or namedView, or hide to only leave parts out")
    if arguments.get("position") is not None and not (plane_name or named_view):
        raise ValueError("'position' needs 'plane' as well")

    # Checked before fetching geometry, which can be slow.
    rotation = view_rotation(arguments.get("view") or "iso")
    planes: List[Plane] = []
    if named_view:
        planes, saved_rotation = await sections.get_named_view(
            ids[0], ids[2], element_type, named_view
        )
        if not arguments.get("view"):
            rotation = saved_rotation

    missing = 0
    if element_type == "ASSEMBLY":
        definition = await assemblies.get_assembly_definition(*ids)
        paths = [tuple(part.strip() for part in item.split(">")) for item in hide]
        parts = placed_parts(definition)
        _refuse_unknown(
            item
            for item, path in zip(hide, paths)
            if not any(part.path[: len(path)] == path for part in parts)
        )
        bodies, missing = await sections.get_assembly_bodies(
            ids[0], definition, arguments.get("showAllParts", True), leave_out=paths
        )
    else:
        bodies = await sections.get_part_studio_bodies(*ids)
        _refuse_unknown(set(hide) - {body.part_id for body in bodies})
        bodies = [body for body in bodies if body.part_id not in hide]
    if not bodies:
        raise ValueError("There is no geometry to show")

    notes = []
    if hide:
        notes.append(f"Hidden: {', '.join(hide)}")
    if plane_name:
        plane, note = _default_plane(plane_name, arguments.get("position"), bodies)
        planes = [plane]
        notes.append(note)
    if missing:
        notes.append(f"Left out {missing} part(s) whose geometry couldn't be read.")

    # Drawing takes a moment, so keep it off the event loop.
    image = await asyncio.to_thread(
        render_section,
        bodies,
        planes,
        rotation,
        arguments.get("outputWidth", 800),
        arguments.get("outputHeight", 600),
    )
    if arguments.get("outputPath"):
        path = Path(arguments["outputPath"])
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(image)
        notes.append(f"Saved to {path}")

    content: List[TextContent | ImageContent] = [
        ImageContent(type="image", data=base64.b64encode(image).decode(), mimeType="image/png")
    ]
    if notes:
        content.append(TextContent(type="text", text="\n".join(notes)))
    return content


def _refuse_unknown(ids: Iterable[str]) -> None:
    unknown = sorted(ids)
    if unknown:
        raise ValueError(f"Can't hide {', '.join(unknown)}: no such part or instance ID")


def _default_plane(name: str, position: float | None, bodies: List[Body]) -> tuple[Plane, str]:
    axis = _PLANE_AXES[name]
    low = min(body.triangles[..., axis].min() for body in bodies) / _METERS_PER_INCH
    high = max(body.triangles[..., axis].max() for body in bodies) / _METERS_PER_INCH
    if position is None:
        position = (low + high) / 2
    letter = "XYZ"[axis]
    span = f"the model spans {letter} = {low:.3f} to {high:.3f} in"
    if not low < position < high:
        raise ValueError(f"{letter} = {position:.3f} in doesn't cut the model: {span}")
    normal = np.eye(3)[axis]
    return Plane(normal * position * _METERS_PER_INCH, normal), (
        f"Cut at {letter} = {position:.3f} in; {span}."
    )
