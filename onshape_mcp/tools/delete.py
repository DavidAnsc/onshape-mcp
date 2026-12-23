"""Tool for deleting many Part Studio features at once, with automatic undo.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from typing import Any, Dict, List, Tuple

import httpx
from mcp.types import TextContent, Tool

from ..analysis.outline import referenced_features
from ..api.documents import DocumentManager
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager
from ..api.partstudio import PartStudioManager
from .batch import others_edited
from .errors import describe_error
from .rename import broken_features, changed_parts

# Onshape returns only the latest 50 history entries, which must cover every deletion.
_MAX_FEATURES = 40

DELETE_TOOLS: List[Tool] = [
    Tool(
        name="delete_features",
        description=(
            "Safely delete several features from a Part Studio in one call (up to "
            f"{_MAX_FEATURES}). Refuses if a feature that stays uses one of them. If a deletion "
            "fails or a remaining feature breaks, the Part Studio is put back as it was. Says "
            "which parts changed or disappeared. Use checkOnly to see what depends on them "
            "without changing anything. In an assembly, use apply_assembly_changes instead."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Part Studio element ID"},
                "featureIds": {
                    "type": "array",
                    "items": {"type": "string"},
                    "minItems": 1,
                    "description": "IDs of the features to delete, from get_feature_outline",
                },
                "checkOnly": {
                    "type": "boolean",
                    "description": "Only check the request and show what would be deleted",
                    "default": False,
                },
            },
            "required": ["documentId", "workspaceId", "elementId", "featureIds"],
        },
    ),
]

DELETE_TOOL_NAMES = {tool.name for tool in DELETE_TOOLS}

_Ids = Tuple[str, str, str]


async def call_delete_tool(
    name: str,
    arguments: Dict[str, Any],
    partstudios: PartStudioManager,
    organize: OrganizeManager,
    history: HistoryManager,
    documents: DocumentManager,
) -> List[TextContent]:
    """Run one of DELETE_TOOLS, reporting failures as text like the other tools do."""
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    try:
        text = await _delete(ids, arguments, partstudios, organize, history, documents)
    except Exception as e:
        text = f"Error in {name}, nothing was changed: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


def _plan(feature_list: Dict[str, Any], wanted: List[str]) -> List[Dict[str, Any]]:
    """The features to delete, last first, refusing the request if anything still needs them."""
    features = feature_list.get("features", [])
    names = {f["featureId"]: f.get("name") or f["featureId"] for f in features}
    wrong = [f"no feature with ID {i}" for i in wanted if i not in names]
    if not wanted:
        wrong.append("give featureIds")
    if len(wanted) > _MAX_FEATURES:
        wrong.append(f"{len(wanted)} features is more than the limit of {_MAX_FEATURES}")
    targets = {i: names[i] for i in wanted if i in names}
    for feature in features:
        uses = referenced_features(feature, targets)
        if feature["featureId"] not in targets and uses:
            wrong.append(
                f"'{names[feature['featureId']]}' (ID: {feature['featureId']}) uses "
                f"{', '.join(uses)}, so delete it too or leave those"
            )
    if wrong:
        raise ValueError("; ".join(wrong))
    return [f for f in reversed(features) if f["featureId"] in targets]


async def _delete(
    ids: _Ids,
    arguments: Dict[str, Any],
    partstudios: PartStudioManager,
    organize: OrganizeManager,
    history: HistoryManager,
    documents: DocumentManager,
) -> str:
    # Read first, so that an edit made meanwhile counts as someone else's.
    start = await documents.get_current_microversion(*ids[:2])
    feature_list = await organize.get_features(*ids, "PARTSTUDIO")
    targets = _plan(feature_list, list(dict.fromkeys(arguments["featureIds"])))
    listed = [f"- {f.get('name')} ({f.get('featureType')})" for f in targets]
    if arguments.get("checkOnly"):
        return "\n".join(
            [f"Would delete {len(targets)}. No other feature refers to them:", *listed]
        )
    before, names = await asyncio.gather(history.measure(*ids, []), history.get_part_names(*ids))

    states: List[str] = []
    unanswered = False
    failure = ""
    try:
        for feature in targets:
            failure = f"Failed at '{feature.get('name')}'"
            try:
                response = await partstudios.delete_feature(*ids, feature["featureId"])
            except Exception as e:
                refused = isinstance(e, httpx.HTTPStatusError) and e.response.status_code < 500
                unanswered = not refused
                raise
            state = response.get("sourceMicroversion")
            if not state:
                unanswered = True  # until this succeeds, the deletion isn't in states
                state = await documents.get_current_microversion(*ids[:2])
                unanswered = False
            states.append(state)
        failure = "Couldn't check the result"
        after_list, after = await asyncio.gather(
            organize.get_features(*ids, "PARTSTUDIO"), history.measure(*ids, [])
        )
        was_broken = broken_features(feature_list)
        after_names = {f["featureId"]: f.get("name", "") for f in after_list.get("features", [])}
        problems = [
            f"{after_names.get(key, key)}: now has the state {status}"
            for key, status in broken_features(after_list).items()
            if was_broken.get(key) != status
        ]
        failure = f"What went wrong: {'; '.join(problems)}" if problems else ""
    except Exception as e:
        failure = f"{failure}: {describe_error(e)}"
    if failure:
        undone = await _undo(ids, documents, start, states, unanswered)
        return f"{undone}\n\n{failure}"

    changes = changed_parts(before, after, names)
    return "\n".join(
        [
            f"Deleted {len(targets)}. No remaining feature broke:",
            *listed,
            "",
            *(
                ["Parts affected:", *(f"- {c}" for c in changes)]
                if changes
                else ["No part changed."]
            ),
            "",
            f"State ID before the changes: {start}",
        ]
    )


async def _undo(
    ids: _Ids, documents: DocumentManager, start: str, states: List[str], unanswered: bool
) -> str:
    """Restore the Part Studio, unless that would also undo someone else's edits."""
    by_hand = (
        "THE PART STUDIO IS STILL CHANGED. To undo it, restore the entry from before these "
        f"deletions in Onshape's version history (state ID {start})."
    )
    if not states and not unanswered:
        return "Nothing was changed."
    try:
        if await others_edited(documents, ids, start, states, unanswered):
            return f"NOT UNDONE: the document was also edited by someone else. {by_hand}"
        await documents.restore_element(*ids, start)
    except Exception as e:
        return f"UNDO FAILED OR UNCONFIRMED: {describe_error(e)}. {by_hand}"
    return "UNDONE: the deleted features are back."
