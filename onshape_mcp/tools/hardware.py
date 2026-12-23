"""Tool for putting copies of a screw or nut into other holes, with automatic undo.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

from typing import Any, Dict, List, Tuple

import httpx
import numpy as np
from mcp.types import TextContent, Tool

from ..analysis.assembly_parts import PlacedPart, measure_parts, placed_parts
from ..analysis.compare import movement
from ..analysis.hardware import Spot, find_spots, holes_around
from ..analysis.hole_fit import Cylinder, Size, is_fastener, judge, thread_size
from ..analysis.interference import METERS_TO_INCHES
from ..api.assemblies import AssemblyManager
from ..api.documents import DocumentManager
from ..api.history import HistoryManager
from ..api.organize import OrganizeManager, change_group_members, group_members
from ..api.partstudio import PartStudioManager
from .batch import Batch, Step, StepFailed
from .errors import describe_error
from .hole_fit import read_cylinders

_MAX_HOLES = 100

HARDWARE_TOOLS: List[Tool] = [
    Tool(
        name="insert_hardware",
        description=(
            "Copy a screw, bolt or nut that is already placed correctly in an assembly into other "
            "holes like the one it is in. Leave out holes to list the empty ones with the same "
            "diameter and depth, without changing anything. Copies sit the same way as the "
            "original and are locked to their part with a group. If another part moves or "
            "something breaks, the assembly is put back as it was. It can't insert a new kind of "
            "hardware, so the user has to insert the first one of each size and length in Onshape."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "documentId": {"type": "string", "description": "Document ID"},
                "workspaceId": {"type": "string", "description": "Workspace ID"},
                "elementId": {"type": "string", "description": "Assembly element ID"},
                "copyInstanceId": {
                    "type": "string",
                    "description": "Top-level instance ID of the screw or nut to copy",
                },
                "holes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "partPath": {
                                "type": "string",
                                "description": "Part with the hole, exactly as this tool lists it",
                            },
                            "faceId": {"type": "string", "description": "Hole's face ID"},
                        },
                        "required": ["partPath", "faceId"],
                    },
                    "minItems": 1,
                    "description": "Holes to fill. Leave out to only list them",
                },
                "flip": {
                    "type": "boolean",
                    "description": "Turn the copies around, if they would go in backwards",
                    "default": False,
                },
            },
            "required": ["documentId", "workspaceId", "elementId", "copyInstanceId"],
        },
    ),
]

HARDWARE_TOOL_NAMES = {tool.name for tool in HARDWARE_TOOLS}


async def call_hardware_tool(
    name: str,
    arguments: Dict[str, Any],
    assemblies: AssemblyManager,
    organize: OrganizeManager,
    documents: DocumentManager,
    history: HistoryManager,
    partstudios: PartStudioManager,
) -> List[TextContent]:
    """Run one of HARDWARE_TOOLS, reporting failures as text like the other tools do."""
    ids = (arguments["documentId"], arguments["workspaceId"], arguments["elementId"])
    try:
        insertion = _Insertion(ids, assemblies, organize, documents)
        text = await insertion.insert(arguments, history, partstudios)
    except Exception as e:
        text = f"Error in {name}, nothing was changed: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


def _path(part: PlacedPart) -> str:
    return " > ".join(part.path)


def _describe_hole(part: PlacedPart, hole: Cylinder) -> str:
    x, y, z = hole.center * METERS_TO_INCHES
    return (
        f'- {part.name} at X={x:.3f}", Y={y:.3f}", Z={z:.3f}" '
        f"(partPath: {_path(part)}, faceId: {hole.face_id})"
    )


class _Insertion(Batch):
    """One request. Shares its reading, checking and undoing with apply_assembly_changes."""

    spots: List[Spot]
    original: PlacedPart

    async def insert(
        self, arguments: Dict[str, Any], history: HistoryManager, partstudios: PartStudioManager
    ) -> str:
        """List the holes, or fill them. Raises only if nothing has been changed yet."""
        self.start = await self.documents.get_current_microversion(*self.ids[:2])
        self.before = await self._read(self.start)
        parts = placed_parts(self.before[0])
        self.original, size = self._find_original(parts, arguments["copyInstanceId"])
        name = self.original.name

        cylinders, unread = await read_cylinders(self.ids, parts, history)
        if not cylinders.get(self.original.path):
            reason = unread.get(self.original.path, "it has no round faces")
            raise ValueError(f"{name} can't be measured: {reason}")
        references = holes_around(self.original, size, parts, cylinders)
        if not references:
            raise ValueError(f"{name} isn't in a hole, so there is no position to copy")
        radii = {hole.radius for _, hole in references}
        relevant = [
            part
            for part in parts
            if any(
                c.concave and abs(c.radius - r) < 1e-5
                for r in radii
                for c in cylinders.get(part.path, [])
            )
        ]
        centers = await self._centers(relevant, partstudios)
        flip = bool(arguments.get("flip"))
        spots, unclear = find_spots(self.original, size, parts, cylinders, centers, flip)

        fits = [
            f"{size.name} in a {hole.radius * 2000:.2f} mm hole: {judge(size, hole.radius * 2000)[1]}"
            for hole in {round(h.radius, 6): h for _, h in references}.values()
        ]
        skipped = [f"- {part.name}: {unread[part.path]}" for part in parts if part.path in unread]
        notes = [*fits, *(["Parts that couldn't be read:", *skipped] if skipped else [])]
        if not arguments.get("holes"):
            return self._list(spots, unclear, notes)
        self.spots = self._choose(spots, arguments["holes"])
        return await self._fill(notes)

    def _find_original(self, parts: List[PlacedPart], instance_id: str) -> Tuple[PlacedPart, Size]:
        original = next((part for part in parts if part.path == (instance_id,)), None)
        if original is None:
            raise ValueError(f"no unsuppressed top-level part with instance ID {instance_id}")
        if not is_fastener(original.instance):
            raise ValueError(f"{original.name} isn't called a screw, bolt or nut")
        size = thread_size(original.instance)
        if size is None:
            raise ValueError(f"the size of {original.name} isn't in its name or settings")
        return original, size

    async def _centers(
        self, parts: List[PlacedPart], partstudios: PartStudioManager
    ) -> Dict[Tuple[str, ...], np.ndarray]:
        boxes, _ = await measure_parts(partstudios, *self.ids[:2], parts)
        centers = {}
        for part in parts:
            if part.path in boxes:
                box = boxes[part.path]
                middle = [
                    (box.low_x + box.high_x) / 2,
                    (box.low_y + box.high_y) / 2,
                    (box.low_z + box.high_z) / 2,
                    1.0,
                ]
                centers[part.path] = (np.reshape(part.transform, (4, 4)) @ middle)[:3]
        return centers

    def _list(
        self, spots: List[Spot], unclear: List[Tuple[PlacedPart, Cylinder]], notes: List[str]
    ) -> str:
        lines = [f"{len(spots)} empty hole(s) like the one {self.original.name} is in:"]
        lines += [_describe_hole(spot.part, spot.hole) for spot in spots]
        if unclear:
            lines += ["", "Can't tell which way round it goes in these, so fill them by hand:"]
            lines += [_describe_hole(part, hole) for part, hole in unclear]
        return "\n".join([*lines, "", *notes, "", "Nothing was changed."])

    def _choose(self, spots: List[Spot], wanted: List[Dict[str, str]]) -> List[Spot]:
        by_key = {(_path(spot.part), spot.hole.face_id): spot for spot in spots}
        keys = list(dict.fromkeys((hole["partPath"], hole["faceId"]) for hole in wanted))
        wrong = [f"{face} in {path}" for path, face in keys if (path, face) not in by_key]
        if wrong:
            raise ValueError(
                f"not an empty hole like the original's: {', '.join(wrong)}. Leave out holes to "
                "list the ones that are"
            )
        if len(keys) > _MAX_HOLES:
            raise ValueError(f"{len(keys)} holes is more than the limit of {_MAX_HOLES}")
        return [by_key[key] for key in keys]

    async def _fill(self, notes: List[str]) -> str:
        name = self.original.name
        steps = [Step(f"insert {len(self.spots)} of {name}", [], "insert")]
        for host in dict.fromkeys(spot.part.path[0] for spot in self.spots):
            part = next(s.part for s in self.spots if s.part.path[0] == host)
            steps.append(Step(f"lock them to {part.name.split(' / ')[0]}", [host], host))

        step = steps[0]
        try:
            for step in steps:
                await self._apply(step)
            problems = [*await self._misplaced(), *await self._problems_at(self.states[-1])]
        except Exception as e:
            failure = f"Failed at: {step.description}: {describe_error(e)}"
            return "\n".join([*await self._undo(), "", failure, *self._why(step)])
        if problems:
            return "\n".join([*await self._undo(), *await self._explain(steps, problems)])
        return "\n".join(
            [
                f"Inserted {len(self.spots)} of {name}. No other part moved and nothing broke.",
                *(
                    f"{_describe_hole(spot.part, spot.hole)}: instance {i}"
                    for spot, i in zip(self.spots, self.changes["insert"])
                ),
                "Each is locked to its part with a group.",
                "",
                *notes,
                "Check on a screenshot that they face the right way. If not, take them out of the "
                "group with update_group, delete them with apply_assembly_changes, and use flip.",
                "",
                f"State ID before the changes, for compare_assembly: {self.start}",
            ]
        )

    async def _apply(self, step: Step) -> None:
        try:
            if step.target == "insert":
                await self.assemblies.insert_copies(
                    *self.ids, self.original.instance, [spot.transform for spot in self.spots]
                )
                self.states.append(await self._state_now())
                self.changes = {"insert": await self._match_new()}
                return
            status = await self._lock(step.target)
            self.states.append(await self._state_now())
        except Exception as e:
            refused = isinstance(e, httpx.HTTPStatusError) and e.response.status_code < 500
            self.unanswered = self.unanswered or not (refused or isinstance(e, StepFailed))
            raise
        if status not in ("OK", "INFO"):
            raise StepFailed(f"Onshape reports {status}")

    async def _positions(self) -> Dict[str, List[float]]:
        """Where the instances are that weren't there before, by ID."""
        definition, _ = await self._read(self.states[-1])
        old = {i["id"] for i in self.before[0]["rootAssembly"].get("instances") or []}
        return {
            part.path[0]: part.transform
            for part in placed_parts(definition)
            if part.path[0] not in old
        }

    async def _match_new(self) -> List[str]:
        """Find the new instance in each hole, in the order of self.spots."""
        new = await self._positions()
        matched = []
        for spot in self.spots:
            near = [i for i, where in new.items() if _is_at(where, spot.transform)]
            if not near:
                raise StepFailed("Onshape didn't put every copy where it was asked to")
            matched.append(near[0])
            del new[near[0]]
        if new:
            raise StepFailed("more parts appeared than were asked for")
        return matched

    async def _misplaced(self) -> List[str]:
        now = await self._positions()
        return [
            f"{self.original.name} copy for {spot.part.name}: moved out of its hole"
            for spot, i in zip(self.spots, self.changes["insert"])
            if i not in now or not _is_at(now[i], spot.transform)
        ]

    async def _lock(self, host: str) -> str:
        """Group the copies with the part they are in, and return the group's status."""
        copies = [
            i for spot, i in zip(self.spots, self.changes["insert"]) if spot.part.path[0] == host
        ]
        features = await self.organize.get_features(*self.ids, "ASSEMBLY")
        for feature in features.get("features") or []:
            is_group = feature.get("btType") == "BTMMateGroup-65" and not feature.get("suppressed")
            # A part in two groups can clash, so extend the one it's already in.
            if is_group and [host] in group_members(feature):
                change_group_members(feature, copies, [])
                return await self.organize.update_feature(*self.ids, "ASSEMBLY", feature, features)
        instances = self.before[0]["rootAssembly"]["instances"]
        part = next(i.get("name", host) for i in instances if i["id"] == host)
        response = await self.organize.create_group(
            *self.ids, f"{part} – hardware", [host, *copies]
        )
        return (response.get("featureState") or {}).get("featureStatus", "OK")


def _is_at(transform: List[float], wanted: List[float]) -> bool:
    shift, angle = movement(wanted, transform)
    return max(map(abs, shift)) < 0.001 and angle < 0.01
