"""Read every part in an assembly, at any depth and from any document.

Everything that needs a complete list of parts should start here, so that no part is
left out without being reported.
"""

import asyncio
from dataclasses import dataclass
from typing import Any, Dict, List, Tuple

import httpx

_IDENTITY: List[float] = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
_MAX_REQUESTS = 8


@dataclass
class BoundingBox:
    """Axis-aligned bounding box in meters."""

    low_x: float
    low_y: float
    low_z: float
    high_x: float
    high_y: float
    high_z: float

    @classmethod
    def from_api_response(cls, data: Dict[str, Any]) -> "BoundingBox":
        """Create from Onshape API response dict."""
        return cls(
            low_x=data["lowX"],
            low_y=data["lowY"],
            low_z=data["lowZ"],
            high_x=data["highX"],
            high_y=data["highY"],
            high_z=data["highZ"],
        )


@dataclass
class PlacedPart:
    """One part, placed where the root assembly has it."""

    path: Tuple[str, ...]  # instance IDs from the root assembly down to the part
    name: str  # includes the subassemblies it is in, e.g. "Lid <1> / Screw <2>"
    transform: List[float]  # 16-element row-major matrix, in meters
    instance: Dict[str, Any]  # empty if Onshape didn't describe the instance


@dataclass(frozen=True)
class PartSource:
    """Where a part's geometry is stored, which may be a version of another document."""

    document_id: str
    state: str  # "w/...", "v/..." or "m/..."
    element_id: str
    configuration: str  # empty for the default
    link_document_id: str  # empty unless the part comes from another document


def _definition_key(item: Dict[str, Any]) -> Tuple[Any, ...]:
    return tuple(
        item.get(key)
        for key in ("documentId", "elementId", "documentMicroversion", "fullConfiguration")
    )


def placed_parts(definition: Dict[str, Any], include_hidden: bool = True) -> List[PlacedPart]:
    """List every unsuppressed part in an assembly definition, including subassemblies.

    Instances that Onshape places but doesn't describe are kept, with an empty `instance`.
    """
    root = definition.get("rootAssembly") or {}
    subassemblies = definition.get("subAssemblies") or []
    # Instance IDs are only unique within one assembly, so look them up level by level.
    # The combined lookup is for subassemblies that can't be matched to their definition.
    levels = {
        _definition_key(assembly): {i["id"]: i for i in assembly.get("instances") or []}
        for assembly in subassemblies
    }
    anywhere = {i["id"]: i for a in [root, *subassemblies] for i in a.get("instances") or []}
    top_level = {i["id"]: i for i in root.get("instances") or []}

    occurrences = root.get("occurrences") or []
    hidden = {tuple(item["path"]) for item in occurrences if item.get("hidden")}
    parents = {tuple(item["path"][:-1]) for item in occurrences if item.get("path")}

    parts = []
    for item in occurrences:
        path = tuple(item.get("path") or ())
        if not path or path in parents:
            continue
        if not include_hidden and any(path[:i] in hidden for i in range(1, len(path) + 1)):
            continue
        level, chain = top_level, []
        for instance_id in path:
            instance = level.get(instance_id) or anywhere.get(instance_id) or {}
            chain.append(instance)
            level = levels.get(_definition_key(instance), {})
        if any(instance.get("suppressed") for instance in chain):
            continue
        if chain[-1] and chain[-1].get("type") != "Part":
            continue
        parts.append(
            PlacedPart(
                path=path,
                name=" / ".join(i.get("name") or key for i, key in zip(chain, path)),
                transform=item.get("transform") or _IDENTITY,
                instance=chain[-1],
            )
        )
    return parts


def part_source(document_id: str, workspace_id: str, instance: Dict[str, Any]) -> PartSource:
    """Find where an instance's geometry is stored.

    Args:
        document_id: Document containing the assembly
        workspace_id: Workspace containing the assembly
        instance: Part instance from the assembly definition
    """
    source_document = instance.get("documentId") or document_id
    if instance.get("documentVersion"):
        state = f"v/{instance['documentVersion']}"
    elif instance.get("documentMicroversion"):
        state = f"m/{instance['documentMicroversion']}"
    else:
        state = f"w/{workspace_id}"
    configuration = instance.get("fullConfiguration") or instance.get("configuration") or ""
    return PartSource(
        document_id=source_document,
        state=state,
        element_id=instance["elementId"],
        configuration="" if configuration == "default" else configuration,
        link_document_id=document_id if source_document != document_id else "",
    )


async def measure_parts(
    partstudio_manager: Any, document_id: str, workspace_id: str, parts: List[PlacedPart]
) -> Tuple[Dict[Tuple[str, ...], BoundingBox], Dict[Tuple[str, ...], str]]:
    """Get each part's bounding box, in the part's own coordinates.

    Makes one request per Part Studio, however many parts or copies come from it.

    Returns:
        Bounding boxes by part path, and the reason by part path for those that couldn't be read
    """
    boxes: Dict[Tuple[str, ...], BoundingBox] = {}
    problems: Dict[Tuple[str, ...], str] = {}
    needed: Dict[PartSource, List[PlacedPart]] = {}
    for part in parts:
        if not part.instance.get("elementId") or not part.instance.get("partId"):
            problems[part.path] = "Onshape didn't say which part this is"
            continue
        needed.setdefault(part_source(document_id, workspace_id, part.instance), []).append(part)

    limit = asyncio.Semaphore(_MAX_REQUESTS)

    async def fetch(source: PartSource) -> Dict[str, Dict[str, float]]:
        async with limit:
            return await partstudio_manager.get_part_bounding_boxes(
                source.document_id,
                source.state,
                source.element_id,
                configuration=source.configuration,
                link_document_id=source.link_document_id,
            )

    results = await asyncio.gather(*(fetch(source) for source in needed), return_exceptions=True)
    for members, result in zip(needed.values(), results):
        if isinstance(result, BaseException) and not isinstance(result, Exception):
            raise result
        for part in members:
            if isinstance(result, Exception):
                problems[part.path] = _describe(result)
            elif part.instance["partId"] in result:
                boxes[part.path] = BoundingBox.from_api_response(result[part.instance["partId"]])
            else:
                problems[part.path] = "not found in its Part Studio"
    return boxes, problems


def _describe(error: Exception) -> str:
    if not isinstance(error, httpx.HTTPStatusError):
        return str(error) or type(error).__name__
    text = f"API returned {error.response.status_code}"
    wait = error.response.headers.get("Retry-After")
    return f"{text}, retry after {wait} seconds" if wait else text
