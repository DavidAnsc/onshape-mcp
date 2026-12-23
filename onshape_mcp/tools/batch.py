"""Tool for changing many mates, groups and instances at once, with automatic undo.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from dataclasses import dataclass, field
from typing import Any, Dict, List, Set, Tuple

import httpx
from mcp.types import TextContent, Tool

from ..analysis.compare import AssemblyDifference, find_differences
from ..analysis.connections import (
    connected_instances,
    feature_name,
    group_warnings,
    lost_connections,
    related_features,
)
from ..api.assemblies import AssemblyManager
from ..api.documents import DocumentManager
from ..api.organize import OrganizeManager
from .errors import describe_error

# Onshape returns only the latest 50 history entries, which must cover the whole batch.
_MAX_CHANGES = 40


def _instance_ids(action: str) -> Dict[str, Any]:
    return {
        "type": "array",
        "items": {"type": "string"},
        "description": f"Top-level instance IDs to {action}",
    }


BATCH_TOOLS: List[Tool] = [
    Tool(
        name="apply_assembly_changes",
        description=(
            "Safely create groups, delete mates, connectors or groups, and delete, suppress or "
            "unsuppress instances (such as leftover nuts) in an assembly, all in one call. Use this instead of repeated create_group and delete_feature calls, e.g. "
            "to swap mates for groups. Also delete the mates between members of a new "
            "group, or Onshape gives the group an error, and the mates that hold an instance you "
            "delete. If a step fails, any other part moves, or another mate breaks, the assembly is put back as it was and the result says which "
            "step caused it. Set checkOnly to see the warnings without changing anything."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Assembly element ID"},
                "createGroups": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string", "minLength": 1},
                            "instanceIds": {
                                "type": "array",
                                "items": {"type": "string"},
                                "minItems": 1,
                                "description": "Top-level instance IDs to lock together",
                            },
                        },
                        "required": ["name", "instanceIds"],
                    },
                    "description": "Groups to create",
                },
                "deleteFeatureIds": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "IDs of mates, mate connectors or groups to delete",
                },
                "deleteInstanceIds": _instance_ids("delete"),
                "suppressInstanceIds": _instance_ids("suppress"),
                "unsuppressInstanceIds": _instance_ids("unsuppress"),
                "checkOnly": {
                    "type": "boolean",
                    "description": "Only check the request and report warnings",
                    "default": False,
                },
            },
            "required": ["documentId", "workspaceId", "elementId"],
        },
    ),
]

BATCH_TOOL_NAMES = {tool.name for tool in BATCH_TOOLS}


@dataclass
class Step:
    description: str
    instance_ids: List[str]  # to group; empty for a deletion
    target: str  # new group's name, or ID of the feature to delete
    changes: Dict[str, List[str]] = field(default_factory=dict)  # instances, by what to do


class StepFailed(Exception):
    pass


async def call_batch_tool(
    name: str,
    arguments: Dict[str, Any],
    assemblies: AssemblyManager,
    organize: OrganizeManager,
    documents: DocumentManager,
) -> List[TextContent]:
    """Run one of BATCH_TOOLS, reporting failures as text like the other tools do."""
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    try:
        text = await Batch(ids, assemblies, organize, documents).run(arguments)
    except Exception as e:
        text = f"Error in {name}, nothing was changed: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


def _bullets(title: str, lines: List[str]) -> List[str]:
    return ["", f"{title}:", *(f"- {line}" for line in lines)] if lines else []


def _problems(difference: AssemblyDifference) -> List[str]:
    return [
        *difference.moved,
        *(f"{name}: part disappeared" for name in difference.removed),
        *(f"{name}: part appeared" for name in difference.added),
        *difference.new_problems,
    ]


def _without(definition: Dict[str, Any], instance_ids: Set[str]) -> Dict[str, Any]:
    """The same assembly, leaving out where some of its top-level instances are."""
    root = definition["rootAssembly"]
    kept = [
        o for o in root.get("occurrences") or [] if (o.get("path") or [""])[0] not in instance_ids
    ]
    return {**definition, "rootAssembly": {**root, "occurrences": kept}}


async def others_edited(
    documents: DocumentManager,
    ids: Tuple[str, str, str],
    start: str,
    states: List[str],
    unanswered: bool,
) -> bool:
    """Whether the document has edits since `start` other than those that led to `states`.

    Args:
        documents: Document manager
        ids: Document, workspace and element IDs
        start: State ID before this request's edits
        states: State ID after each of this request's edits
        unanswered: Whether the last request failed without saying whether it was applied
    """
    since = []
    for entry in await documents.get_history(*ids[:2]):
        if entry.get("microversionId") == start:
            break
        since.append(entry.get("microversionId"))
    else:
        return True  # too much has happened to tell
    unknown = [state for state in since if state not in states]
    # A request that was never answered may still have been applied, as the newest edit.
    if unanswered and unknown == since[:1]:
        return False
    return bool(unknown)


class Batch:
    """One request, from checking it to undoing it if needed."""

    def __init__(
        self,
        ids: Tuple[str, str, str],
        assemblies: AssemblyManager,
        organize: OrganizeManager,
        documents: DocumentManager,
    ):
        self.ids = ids
        self.assemblies = assemblies
        self.organize = organize
        self.documents = documents
        self.start = ""
        self.deleted: Set[str] = set()
        self.before: Tuple[Dict[str, Any], Dict[str, Any]] = ({}, {})
        self.states: List[str] = []  # state ID after each finished step
        self.changes: Dict[str, List[str]] = {}  # instances, by what to do
        self.unanswered = False  # a request failed without saying whether it was applied

    async def _read(self, state: str) -> Tuple[Dict[str, Any], Dict[str, Any]]:
        params = {"includeMateFeatures": "true", "includeNonSolids": "true"}
        definition, features = await asyncio.gather(
            self.assemblies.get_assembly_definition(
                *self.ids, params=params, microversion_id=state
            ),
            self.assemblies.get_features(*self.ids, microversion_id=state),
        )
        return definition, features

    async def _problems_at(self, state: str, undone: bool = False) -> List[str]:
        """List unwanted differences from before, or after an undo, any difference."""
        definition, features = await self._read(state)
        before = self.before[0]
        if not undone:
            requested = {i for ids in self.changes.values() for i in ids}
            before, definition = _without(before, requested), _without(definition, requested)
            # Mates of a suppressed instance stop working on purpose, until it is unsuppressed.
            paused = set(self._holding(self.changes.get("suppress", [])))
            states = features.get("featureStates") or {}
            features = {
                **features,
                "featureStates": {k: v for k, v in states.items() if k not in paused},
            }
        return _problems(find_differences(before, definition, self.before[1], features))

    def _holding(self, instance_ids: List[str]) -> Dict[str, str]:
        """Names by ID of the mates and groups that hold any of these instances."""
        return {
            f["id"]: feature_name(f)
            for f in self.before[0]["rootAssembly"].get("features") or []
            if set(connected_instances(f)) & set(instance_ids)
        }

    async def _not_done(self) -> List[str]:
        """Instance changes that Onshape accepted but didn't make."""
        if not self.changes:
            return []
        definition, _ = await self._read(self.states[-1])
        now = {i["id"]: i for i in definition["rootAssembly"].get("instances") or []}
        left = [i for i in self.changes.get("delete", []) if i in now]
        for action, wanted in (("suppress", True), ("unsuppress", False)):
            for i in self.changes.get(action, []):
                if i not in now or bool(now[i].get("suppressed")) != wanted:
                    left.append(i)
        return [
            f"{now.get(i, {}).get('name', i)}: the requested change didn't happen" for i in left
        ]

    async def run(self, arguments: Dict[str, Any]) -> str:
        """Check the request, then apply it. Raises only if nothing has been changed yet."""
        self.start = await self.documents.get_current_microversion(*self.ids[:2])
        self.before = await self._read(self.start)
        steps, deleted = self._plan(arguments)
        self.deleted = deleted

        definition = self.before[0]
        groups = [step for step in steps if step.instance_ids]
        warnings = [
            line
            for step in groups
            for line in group_warnings(definition, step.target, step.instance_ids, deleted)
        ]
        for action in ("delete", "suppress"):
            changed = self.changes.get(action, [])
            holding = [n for i, n in self._holding(changed).items() if i not in deleted]
            if holding:
                effect = (
                    "will probably break; delete them too or remove the instance from the group"
                    if action == "delete"
                    else "will stop working until it is unsuppressed"
                )
                warnings.append(f"To {action}: these hold it and {effect}: {', '.join(holding)}")
        # A mate to a part that is deleted as well leaves nothing loose.
        gone = set(self.changes.get("delete", []))
        moot = {
            f["id"]
            for f in definition["rootAssembly"].get("features") or []
            if len(connected_instances(f)) <= 2 and set(connected_instances(f)) & gone
        }
        loose = lost_connections(definition, deleted - moot, [step.instance_ids for step in groups])
        notes = [
            *_bullets("Warnings", warnings),
            *_bullets("Nothing will hold these together any more", loose),
        ]
        if arguments.get("checkOnly"):
            summary = f"Checked {len(steps)} change(s). Nothing was changed."
            return "\n".join([summary, *(notes or ["No conflicts predicted."])])

        step = steps[0]
        try:
            for step in steps:
                await self._apply(step)
            problems = [*await self._not_done(), *await self._problems_at(self.states[-1])]
        except Exception as e:
            failure = f"{step.description}: {describe_error(e)}"
            return "\n".join(
                [*await self._undo(), "", f"Failed at: {failure}", *notes, *self._why(step)]
            )

        if problems:
            lines = await self._undo()
            return "\n".join([*lines, *await self._explain(steps, problems), *notes])
        return "\n".join(
            [
                f"Applied all {len(steps)} change(s). No other part moved and no other mate broke.",
                *(f"- {step.description}" for step in steps),
                *notes,
                "",
                f"State ID before the changes, for compare_assembly: {self.start}",
            ]
        )

    def _plan(self, arguments: Dict[str, Any]) -> Tuple[List[Step], Set[str]]:
        """Turn the request into ordered steps, refusing it if any ID is wrong."""
        names = {
            f["featureId"]: f.get("name") or f["featureId"]
            for f in self.before[1].get("features") or []
        }
        instances = {i["id"]: i for i in self.before[0]["rootAssembly"].get("instances") or []}
        steps, wrong = [], []
        # Delete first: Onshape gives a new group an error while the mates it replaces still
        # hold the same parts. Parts stay where they are until something else moves them.
        deleted = list(dict.fromkeys(arguments.get("deleteFeatureIds") or []))
        for feature_id in deleted:
            if feature_id not in names:
                wrong.append(f"no mate, connector or group with ID {feature_id}")
            steps.append(Step(f"delete '{names.get(feature_id)}'", [], feature_id))
        self.changes = self._plan_instances(arguments, instances, wrong)
        if self.changes:
            actions = [
                f"{action} {', '.join(instances.get(i, {}).get('name', i) for i in ids)}"
                for action, ids in self.changes.items()
            ]
            steps.append(Step("; ".join(actions), [], "", self.changes))
        gone = {i for a in ("delete", "suppress") for i in self.changes.get(a, [])}
        for group in arguments.get("createGroups") or []:
            members = list(dict.fromkeys(group["instanceIds"]))
            for member in members:
                if member not in instances:
                    wrong.append(f"no top-level instance with ID {member}")
                elif member in gone:
                    wrong.append(f"{instances[member].get('name')} can't be removed and grouped")
                elif instances[member].get("suppressed") and member not in self.changes.get(
                    "unsuppress", []
                ):
                    wrong.append(f"{instances[member].get('name')} is suppressed")
            if not members:
                wrong.append(f"group '{group['name']}' has no instances")
            steps.append(Step(f"create group '{group['name']}'", members, group["name"]))
        if not steps:
            wrong.append("give createGroups, deleteFeatureIds or instances to change")
        if len(steps) > _MAX_CHANGES:
            wrong.append(f"{len(steps)} changes is more than the limit of {_MAX_CHANGES}")
        if wrong:
            raise ValueError("; ".join(wrong))
        return steps, set(deleted)

    def _plan_instances(
        self, arguments: Dict[str, Any], instances: Dict[str, Any], wrong: List[str]
    ) -> Dict[str, List[str]]:
        changes = {}
        seen: Set[str] = set()
        for action in ("delete", "suppress", "unsuppress"):
            ids = list(dict.fromkeys(arguments.get(f"{action}InstanceIds") or []))
            for i in ids:
                if i not in instances:
                    wrong.append(f"no top-level instance with ID {i}")
                elif i in seen:
                    wrong.append(f"{instances[i].get('name')} is listed for more than one change")
                elif action != "delete" and bool(instances[i].get("suppressed")) == (
                    action == "suppress"
                ):
                    wrong.append(f"{instances[i].get('name')} is already {action}ed")
            seen.update(ids)
            if ids:
                changes[action] = ids
        return changes

    async def _state_now(self) -> str:
        """Get the state after an edit whose response doesn't say which one it led to.

        The state may include someone else's edit, but undoing checks for that separately.
        """
        self.unanswered = True  # until this request succeeds, the edit isn't in self.states
        state = await self.documents.get_current_microversion(*self.ids[:2])
        self.unanswered = False
        return state

    async def _apply(self, step: Step) -> None:
        try:
            if step.changes:
                await self.assemblies.modify_instances(*self.ids, **step.changes)
                response = {"sourceMicroversion": await self._state_now()}
            elif step.instance_ids:
                response = await self.organize.create_group(
                    *self.ids, step.target, step.instance_ids
                )
            else:
                response = await self.assemblies.delete_feature(*self.ids, step.target)
            # Onshape returns the state that the change resulted in.
            self.states.append(response["sourceMicroversion"])
        except Exception as e:
            refused = isinstance(e, httpx.HTTPStatusError) and e.response.status_code < 500
            self.unanswered = self.unanswered or not refused
            raise
        status = (response.get("featureState") or {}).get("featureStatus", "OK")
        if status not in ("OK", "INFO"):
            raise StepFailed(f"Onshape reports {status}")

    async def _undo(self) -> List[str]:
        """Restore the assembly, unless that would also undo someone else's edits."""
        by_hand = (
            "THE ASSEMBLY IS STILL CHANGED. To undo it, restore the entry from before these "
            f"changes in Onshape's version history (state ID {self.start})."
        )
        try:
            if not self.states and not self.unanswered:
                return ["Nothing was changed."]
            if await others_edited(
                self.documents, self.ids, self.start, self.states, self.unanswered
            ):
                return [f"NOT UNDONE: the document was also edited by someone else. {by_hand}"]
            await self.documents.restore_element(*self.ids, self.start)
            left = await self._problems_at(
                await self.documents.get_current_microversion(*self.ids[:2]), undone=True
            )
        except Exception as e:
            return [f"UNDO FAILED OR UNCONFIRMED: {describe_error(e)}. {by_hand}"]
        if left:
            return ["Undone, but the assembly still differs from before:", *left, by_hand]
        return ["UNDONE: the assembly is back as it was, with every part in its old position."]

    async def _explain(self, steps: List[Step], problems: List[str]) -> List[str]:
        """Find the step that went wrong, by looking back at the state after each one."""
        lines = _bullets("What went wrong", problems)
        try:
            good, bad = -1, len(self.states) - 1
            while bad - good > 1:
                middle = (good + bad) // 2
                if await self._problems_at(self.states[middle]):
                    bad = middle
                else:
                    good = middle
        except Exception as e:
            return [*lines, "", f"Couldn't find which step caused it: {describe_error(e)}"]
        return [*lines, "", f"Caused by: {steps[bad].description}", *self._why(steps[bad])]

    def _why(self, step: Step) -> List[str]:
        """List what else holds the same instances, since Onshape gives no reason."""
        changed = [i for ids in step.changes.values() for i in ids]
        instance_ids = [*step.instance_ids, *changed] or [
            instance_id
            for feature in self.before[0]["rootAssembly"].get("features") or []
            if feature.get("id") == step.target
            for instance_id in connected_instances(feature)
        ]
        related = related_features(self.before[0], instance_ids, self.deleted)
        return _bullets("Onshape gives no reason. These also hold the same parts", related)
