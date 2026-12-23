"""Tool for renaming many things in a Part Studio at once, with automatic undo.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from collections import Counter
from dataclasses import dataclass
from typing import Any, Dict, List, Tuple

from mcp.types import TextContent, Tool

from ..api.documents import DocumentManager
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager, find_feature
from .errors import describe_error, is_rate_limited

_MAX_RENAMES = 40
_TOLERANCE = 1e-7  # meters
_VOLUME_TOLERANCE = 1e-6  # fraction of the part


def _renames(id_name: str, description: str) -> Dict[str, Any]:
    return {
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                id_name: {"type": "string"},
                "name": {"type": "string", "minLength": 1},
            },
            "required": [id_name, "name"],
        },
        "description": description,
    }


RENAME_TOOLS: List[Tool] = [
    Tool(
        name="apply_renames",
        description=(
            "Safely rename features, parts and the tab itself in one Part Studio, all in one "
            f"call (up to {_MAX_RENAMES} names). Use this instead of repeated rename_features and "
            "rename_item calls. Refuses the whole call if any ID is wrong. Afterwards it checks "
            "that no part changed and no feature broke, and puts the old names back if a step "
            "fails. Use checkOnly first to get the old -> new list and warnings about duplicate "
            "names without changing anything. Variables can't be renamed."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Part Studio element ID"},
                "features": _renames("featureId", "Features to rename, by feature ID"),
                "parts": _renames(
                    "partId",
                    "Parts to rename, by part ID. Also renames their instances in assemblies in "
                    "the same document",
                ),
                "tabName": {
                    "type": "string",
                    "minLength": 1,
                    "description": "New name for the Part Studio's tab",
                },
                "checkOnly": {
                    "type": "boolean",
                    "description": "Only check the request and show what would change",
                    "default": False,
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

RENAME_TOOL_NAMES = {tool.name for tool in RENAME_TOOLS}

_Key = Tuple[str, str]  # "feature", "part" or "tab", then its ID


@dataclass
class _Rename:
    key: _Key
    old: str
    new: str

    def __str__(self) -> str:
        return f"{self.key[0]} '{self.old}' -> '{self.new}'"


async def call_rename_tool(
    name: str,
    arguments: Dict[str, Any],
    organize: OrganizeManager,
    history: HistoryManager,
    documents: DocumentManager,
) -> List[TextContent]:
    """Run one of RENAME_TOOLS, reporting failures as text like the other tools do."""
    try:
        ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
        text = await _Batch(ids, organize, history, documents).run(arguments)
    except Exception as e:
        text = f"Error in {name}, nothing was changed: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


def _bullets(title: str, lines: List[Any]) -> List[str]:
    return ["", f"{title}:", *(f"- {line}" for line in lines)] if lines else []


def broken_features(feature_list: Dict[str, Any]) -> Dict[str, str]:
    """State of every feature that isn't fine, by ID."""
    states = feature_list.get("featureStates") or {}
    found = {key: state.get("featureStatus", "OK") for key, state in states.items()}
    return {key: status for key, status in found.items() if status not in ("OK", "INFO")}


def changed_parts(
    before: Dict[str, Any], after: Dict[str, Any], names: Dict[str, str]
) -> List[str]:
    """Parts that differ between two HistoryManager.measure results."""
    old, new = before["bodies"], after["bodies"]
    lines = []
    for part_id in dict.fromkeys([*old, *new]):
        name = names.get(part_id, part_id)
        if part_id not in new or part_id not in old:
            lines.append(f"{name}: part {'appeared' if part_id in new else 'disappeared'}")
            continue
        a, b = old[part_id], new[part_id]
        volumes = a.get("volume", 0), b.get("volume", 0)
        limits = zip(a.get("limits", []), b.get("limits", []))
        if (
            a.get("faces") != b.get("faces")
            or abs(volumes[0] - volumes[1]) > _VOLUME_TOLERANCE * max(volumes)
            or any(abs(x - y) > _TOLERANCE for x, y in limits)
        ):
            lines.append(f"{name}: shape or position changed")
    return lines


class _Batch:
    """One request, from checking it to undoing it if needed."""

    def __init__(
        self,
        ids: Tuple[str, str, str],
        organize: OrganizeManager,
        history: HistoryManager,
        documents: DocumentManager,
    ):
        self.ids = ids
        self.organize = organize
        self.history = history
        self.documents = documents

    async def _read(self) -> Tuple[Dict[str, Any], Dict[_Key, str]]:
        """Get the feature list, and the current name of everything that can be renamed."""
        feature_list, parts, tabs = await asyncio.gather(
            self.organize.get_features(*self.ids, "PARTSTUDIO"),
            self.history.get_part_names(*self.ids),
            self.documents.get_elements(*self.ids[:2]),
        )
        names = {
            ("feature", f["featureId"]): f.get("name", "") for f in feature_list.get("features", [])
        }
        names |= {("part", part_id): name for part_id, name in parts.items()}
        names |= {("tab", tab.id): tab.name for tab in tabs if tab.id == self.ids[2]}
        return feature_list, names

    async def run(self, arguments: Dict[str, Any]) -> str:
        """Check the request, then apply it. Raises only if nothing has been changed yet."""
        feature_list, names = await self._read()
        renames = self._plan(arguments, feature_list, names)
        notes = _bullets("Warnings", _duplicates(renames, names))
        if arguments.get("checkOnly"):
            title = f"Would rename {len(renames)}. Nothing was changed"
            return "\n".join([*_bullets(title, renames)[1:], *notes])
        before = await self.history.measure(*self.ids, [])

        for done, rename in enumerate(renames):
            try:
                await self._apply(rename, rename.new, feature_list)
            except Exception as e:
                failure = f"Failed at {rename}: {describe_error(e)}"
                if is_rate_limited(e):
                    # Undoing takes requests too, so it would fail the same way.
                    return "\n".join(
                        [
                            f"STOPPED, NOT UNDONE. {failure}",
                            *_bullets("Renamed", renames[:done]),
                            *_bullets("Not renamed", renames[done:]),
                        ]
                    )
                return "\n".join([*await self._undo(renames), "", failure])

        try:
            problems = await self._problems(renames, before, feature_list, names)
        except Exception as e:
            title = f"Renamed {len(renames)}, but COULDN'T CHECK the result ({describe_error(e)})"
            return "\n".join([*_bullets(title, renames)[1:], *notes])
        if problems:
            return "\n".join([*await self._undo(renames), *_bullets("What went wrong", problems)])
        title = f"Renamed {len(renames)}. No part changed and no feature broke"
        return "\n".join([*_bullets(title, renames)[1:], *notes])

    def _plan(
        self, arguments: Dict[str, Any], feature_list: Dict[str, Any], names: Dict[_Key, str]
    ) -> List[_Rename]:
        """List the renames, refusing the request if any of them is wrong."""
        wanted: List[Tuple[_Key, str]] = [
            *((("feature", i["featureId"]), i["name"]) for i in arguments.get("features") or []),
            *((("part", i["partId"]), i["name"]) for i in arguments.get("parts") or []),
        ]
        if arguments.get("tabName"):
            wanted.append((("tab", self.ids[2]), arguments["tabName"]))
        variables = {
            f["featureId"]
            for f in feature_list.get("features", [])
            if f.get("featureType") == "assignVariable"
        }

        wrong = [
            f"{kind} {item_id} is listed {count} times"
            for (kind, item_id), count in Counter(key for key, _ in wanted).items()
            if count > 1
        ]
        for key, new in wanted:
            if key not in names:
                wrong.append(f"no {key[0]} with ID {key[1]}")
            elif key[0] == "feature" and key[1] in variables:
                wrong.append(f"'{names[key]}' is a variable, whose name Onshape generates")
            if not new.strip():
                wrong.append(f"the new name for {key[0]} {key[1]} is blank")
        if len(wanted) > _MAX_RENAMES:
            wrong.append(f"{len(wanted)} renames is more than the limit of {_MAX_RENAMES}")
        if wrong:
            raise ValueError("; ".join(wrong))

        renames = [_Rename(key, names[key], new.strip()) for key, new in wanted]
        renames = [rename for rename in renames if rename.old != rename.new]
        if not renames:
            raise ValueError("there is nothing to rename: give features, parts or tabName")
        return renames

    async def _apply(self, rename: _Rename, name: str, feature_list: Dict[str, Any]) -> None:
        kind, item_id = rename.key
        if kind == "feature":
            feature = find_feature(feature_list, item_id)
            feature["name"] = name
            await self.organize.update_feature(*self.ids, "PARTSTUDIO", feature, feature_list)
        else:
            part_id = item_id if kind == "part" else None
            await self.organize.rename_element(*self.ids, name, part_id=part_id)

    async def _problems(
        self,
        renames: List[_Rename],
        before: Dict[str, Any],
        feature_list: Dict[str, Any],
        old_names: Dict[_Key, str],
    ) -> List[str]:
        after, (new_list, names) = await asyncio.gather(
            self.history.measure(*self.ids, []), self._read()
        )
        part_names = {
            item_id: name for (kind, item_id), name in old_names.items() if kind == "part"
        }
        was_broken = broken_features(feature_list)
        return [
            *(f"{r} didn't take effect" for r in renames if names.get(r.key) != r.new),
            *changed_parts(before, after, part_names),
            *(
                f"{names.get(('feature', key), key)}: now has the state {status}"
                for key, status in broken_features(new_list).items()
                if was_broken.get(key) != status
            ),
        ]

    async def _undo(self, renames: List[_Rename]) -> List[str]:
        """Put the old names back, touching only names this request set."""
        failed: Dict[_Key, str] = {}
        try:
            # Read again, because a request that failed may still have been applied, and so
            # that edits someone else made to these features meanwhile are kept.
            feature_list, names = await self._read()
            for rename in reversed(renames):
                if names.get(rename.key) == rename.new:
                    try:
                        await self._apply(rename, rename.old, feature_list)
                    except Exception as e:
                        failed[rename.key] = describe_error(e)
                        if is_rate_limited(e):
                            break
            _, names = await self._read()
        except Exception as e:
            title = f"UNDO UNCONFIRMED ({describe_error(e)}). Check these names in Onshape"
            return _bullets(title, renames)[1:]
        left = [
            f"{rename}" + (f": {failed[rename.key]}" if rename.key in failed else "")
            for rename in renames
            if names.get(rename.key) == rename.new
        ]
        if left:
            return _bullets("UNDO INCOMPLETE. Still renamed", left)[1:]
        return ["UNDONE: the old names are back."]


def _duplicates(renames: List[_Rename], names: Dict[_Key, str]) -> List[str]:
    """Warn about new names that something else of the same kind will also have."""
    final = names | {rename.key: rename.new for rename in renames}
    counts = Counter((kind, name) for (kind, _), name in final.items())
    clashes = dict.fromkeys((r.key[0], r.new) for r in renames if counts[r.key[0], r.new] > 1)
    return [f"{counts[key]} {key[0]}s will be named '{key[1]}'" for key in clashes]
