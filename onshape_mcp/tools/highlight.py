"""Tool for seeing which parts and features are which in a Part Studio.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
import base64
from dataclasses import replace
from typing import Any, Dict, List

from mcp.types import ImageContent, TextContent, Tool

from ..analysis.section import Plane, render_section, view_rotation
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager
from ..api.section import Color, SectionManager
from .errors import describe_error
from .section import _PLANE_AXES, _default_plane

_PALETTE: Dict[str, Color] = {
    "red": (0.90, 0.15, 0.15),
    "blue": (0.15, 0.35, 0.95),
    "green": (0.10, 0.70, 0.20),
    "yellow": (1.00, 0.85, 0.10),
    "purple": (0.55, 0.20, 0.80),
    "orange": (1.00, 0.50, 0.00),
    "cyan": (0.10, 0.80, 0.90),
    "pink": (1.00, 0.50, 0.75),
}
_OTHERS: Color = (0.85, 0.85, 0.85)

HIGHLIGHT_TOOLS: List[Tool] = [
    Tool(
        name="capture_highlighted_screenshot",
        description=(
            "Screenshot of a Part Studio with chosen parts and features each in their own color "
            "and everything else light gray, plus a legend. Use it to see what several unclear "
            "parts or features are before naming them. A feature is shown by the faces it made. "
            "Give a plane to cut the model open and see inside. Doesn't change the model. Drawn "
            "by this server, so shading differs slightly from the other screenshot tools."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Part Studio element ID"},
                "itemIds": {
                    "type": "array",
                    "items": {"type": "string"},
                    "minItems": 1,
                    "maxItems": len(_PALETTE),
                    "description": (
                        "IDs of the parts and features to color, from get_part_outline or "
                        "get_feature_outline"
                    ),
                },
                "view": {
                    "type": "string",
                    "description": (
                        "iso/isometric, front/back/left/right/top/bottom, or a raw 12-number view "
                        "matrix"
                    ),
                    "default": "iso",
                },
                "plane": {
                    "type": "string",
                    "enum": list(_PLANE_AXES),
                    "description": "Cut the model open parallel to this default plane",
                },
                "position": {
                    "type": "number",
                    "description": (
                        "Where to cut, in inches: the X coordinate for Right, Y for Front, Z for "
                        "Top. Leave out to cut through the middle of the model"
                    ),
                },
            },
            "required": ["documentId", "workspaceId", "elementId", "itemIds"],
        },
    ),
]

HIGHLIGHT_TOOL_NAMES = {tool.name for tool in HIGHLIGHT_TOOLS}


async def call_highlight_tool(
    name: str,
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    sections: SectionManager,
) -> List[TextContent | ImageContent]:
    """Run one of HIGHLIGHT_TOOLS, reporting failures as text like the other tools do."""
    try:
        return await _capture(arguments, organize, history, sections)
    except Exception as e:
        return [TextContent(type="text", text=f"Error in {name}: {describe_error(e)}")]


async def _capture(
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    sections: SectionManager,
) -> List[TextContent | ImageContent]:
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    items = list(dict.fromkeys(arguments["itemIds"]))
    if not 1 <= len(items) <= len(_PALETTE):
        raise ValueError(f"give 1 to {len(_PALETTE)} itemIds")
    if arguments.get("position") is not None and not arguments.get("plane"):
        raise ValueError("'position' needs 'plane' as well")
    rotation = view_rotation(arguments.get("view") or "iso")

    feature_list, parts = await asyncio.gather(
        organize.get_features(*ids, "PARTSTUDIO"), history.get_part_names(*ids)
    )
    features = {f["featureId"]: f.get("name", "") for f in feature_list.get("features", [])}
    unknown = [item for item in items if item not in parts and item not in features]
    if unknown:
        raise ValueError(f"no part or feature with ID {', '.join(unknown)}")

    chosen = [item for item in items if item not in parts]
    made = (await history.measure(*ids, chosen))["created"] if chosen else {}
    color_names = dict(zip(items, _PALETTE))
    face_colors = {
        face["id"]: _PALETTE[color_names[item]] for item in chosen for face in made[item]
    }
    bodies = await sections.get_part_studio_bodies(*ids, face_colors=face_colors)
    if not bodies:
        raise ValueError("there is no geometry to show")
    bodies = [
        replace(
            body,
            color=_PALETTE[color_names[body.part_id]] if body.part_id in color_names else _OTHERS,
        )
        for body in bodies
    ]

    drawn = {body.part_id for body in bodies}
    legend, absent = [], []
    for item in items:
        kind, label = ("part", parts[item]) if item in parts else ("feature", features[item])
        if item in drawn or made.get(item):
            legend.append(f"- {color_names[item]}: {kind} '{label}' ID: {item}")
        else:
            absent.append(f"- {kind} '{label}' ID: {item}")
    lines = ["Colors, with everything else light gray:", *legend] if legend else []
    if absent:
        lines += ["Not shown, because the finished model has no faces of theirs:", *absent]

    planes: List[Plane] = []
    if arguments.get("plane"):
        plane, note = _default_plane(arguments["plane"], arguments.get("position"), bodies)
        planes.append(plane)
        lines.append(note)
    if legend:
        lines.append("If a color is missing, it is hidden: try another view, or cut with 'plane'.")

    # Drawing takes a moment, so keep it off the event loop.
    image = await asyncio.to_thread(render_section, bodies, planes, rotation, 800, 600)
    return [
        ImageContent(type="image", data=base64.b64encode(image).decode(), mimeType="image/png"),
        TextContent(type="text", text="\n".join(lines)),
    ]
