"""Tool for finding out what a feature actually does to the model.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
import base64
from typing import Any, Dict, List, Tuple

import httpx
import numpy as np
from mcp.types import ImageContent, TextContent, Tool

from ..analysis.explain import best_section, describe_change
from ..analysis.interference import METERS_TO_INCHES
from ..analysis.outline import referenced_features
from ..analysis.section import Plane, render_section, view_rotation
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager
from ..api.section import SectionManager

EXPLAIN_TOOLS: List[Tool] = [
    Tool(
        name="explain_feature",
        description=(
            "Explain what one Part Studio feature really does, e.g. what 'Extrude 7' is, by "
            "comparing the model just before and just after it: which parts it creates, cuts, "
            "adds to, moves or removes, how much and where, and the holes and faces it makes. "
            "Works for any feature type and doesn't move the rollback bar. For a quick look at "
            "every feature at once, use get_feature_outline first."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Part Studio element ID"},
                "featureId": {
                    "type": "string",
                    "description": "Feature ID, from get_feature_outline",
                },
                "sectionView": {
                    "type": "boolean",
                    "description": (
                        "Also return a picture of the finished parts, cut open where the feature "
                        "worked, with the faces it made in orange"
                    ),
                    "default": False,
                },
            },
            "required": ["documentId", "workspaceId", "elementId", "featureId"],
        },
    ),
]

EXPLAIN_TOOL_NAMES = {tool.name for tool in EXPLAIN_TOOLS}


async def call_explain_tool(
    name: str,
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    sections: SectionManager,
) -> List[TextContent | ImageContent]:
    """Run one of EXPLAIN_TOOLS, reporting failures as text like the other tools do."""
    try:
        return await _explain(arguments, organize, history, sections)
    except Exception as e:
        return [TextContent(type="text", text=f"Error in {name}: {_describe_error(e)}")]


def _describe_error(error: Exception) -> str:
    if isinstance(error, httpx.HTTPStatusError):
        wait = error.response.headers.get("Retry-After", "")
        if error.response.status_code == 429 and wait.isdigit():
            hours = int(wait) / 3600
            return f"Onshape's request limit is used up; it resets in about {hours:.1f} hours"
        return f"API returned {error.response.status_code}: {error.response.text[:300]}"
    return str(error) or type(error).__name__


async def _explain(
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    sections: SectionManager,
) -> List[TextContent | ImageContent]:
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    feature_id = arguments["featureId"]
    feature_list = await organize.get_features(*ids, "PARTSTUDIO")
    features = feature_list.get("features") or []
    index = next((i for i, f in enumerate(features) if f.get("featureId") == feature_id), None)
    if index is None:
        raise ValueError(f"no feature with ID {feature_id}")
    feature = features[index]

    before, after, names = await asyncio.gather(
        history.measure(*ids, [], index),
        history.measure(*ids, [feature_id], index + 1),
        history.get_part_names(*ids),
    )

    state = (feature_list.get("featureStates") or {}).get(feature_id, {}).get("featureStatus", "OK")
    lines = [f"{feature.get('name')} ({feature.get('featureType')}), feature {index + 1}"]
    if feature.get("suppressed"):
        lines.append("It is suppressed, so it does nothing.")
    elif state not in ("OK", "INFO"):
        lines.append(f"It has the state {state}, so it may not do what it was meant to.")
    changes = describe_change(before, after, feature_id, names)
    lines += ["", *(changes or ["It doesn't change any part directly."])]

    all_names = {f["featureId"]: f.get("name", "") for f in features if f.get("featureId")}
    uses = referenced_features(feature, all_names)
    used_by = [
        f.get("name", "")
        for f in features[index + 1 :]
        if referenced_features(f, {feature_id: feature.get("name", "")})
    ]
    if uses:
        lines.append(f"Uses: {', '.join(uses)}")
    if used_by:
        lines.append(f"Referenced by: {', '.join(used_by)}")

    content: List[TextContent | ImageContent] = []
    if arguments.get("sectionView"):
        try:
            image, note = await _picture(ids, feature_id, history, sections)
            content.append(image)
        except Exception as e:
            note = f"No picture: {_describe_error(e)}"
        lines += ["", note]
    return [TextContent(type="text", text="\n".join(lines)), *content]


async def _picture(
    ids: Tuple[str, str, str], feature_id: str, history: HistoryManager, sections: SectionManager
) -> Tuple[ImageContent, str]:
    # Onshape only sends drawable geometry for the finished model: its tessellation request
    # ignores rollbackBarIndex. Face IDs can change after the feature, so look them up again.
    faces = (await history.measure(*ids, [feature_id]))["created"][feature_id]
    if not faces:
        raise ValueError("none of this feature's faces are in the finished model")
    bodies = await sections.get_part_studio_bodies(
        *ids,
        part_ids=list(dict.fromkeys(face["body"] for face in faces)),
        highlight=[face["id"] for face in faces],
    )
    if not bodies:
        raise ValueError("there is no geometry to show")
    axis, position = best_section(faces)
    normal = np.eye(3)[axis]
    # Drawing takes a moment, so keep it off the event loop.
    image = await asyncio.to_thread(
        render_section, bodies, [Plane(normal * position, normal)], view_rotation("iso"), 800, 600
    )
    return (
        ImageContent(type="image", data=base64.b64encode(image).decode(), mimeType="image/png"),
        f"Picture: the finished parts, cut at {'XYZ'[axis]} = "
        f"{position * METERS_TO_INCHES:.3f} in. Faces this feature made are orange.",
    )
