"""Outline a Part Studio part by part: what each one is, what shaped it and where it is used."""

from collections import Counter
from typing import Any, Dict, List

from .attention import part_attention
from .connections import connected_instances, feature_name
from .explain import describe_faces
from .interference import METERS_TO_INCHES


def find_uses(
    definition: Dict[str, Any], document_id: str, element_id: str
) -> Dict[str, List[str]]:
    """Describe how an assembly uses the parts of one Part Studio, by part ID.

    Only looks at the assembly's own instances: subassemblies are tabs of their own.

    Args:
        definition: Assembly definition fetched with includeMateFeatures
        document_id: Document containing the Part Studio
        element_id: The Part Studio
    """
    root = definition.get("rootAssembly") or {}
    instances = {i["id"]: i for i in root.get("instances") or [] if not i.get("suppressed")}
    copies: Dict[str, List[str]] = {}
    for key, instance in instances.items():
        same_document = instance.get("documentId", document_id) == document_id
        if same_document and instance.get("elementId") == element_id and instance.get("partId"):
            copies.setdefault(instance["partId"], []).append(key)

    uses = {}
    for part_id, own in copies.items():
        links: Counter[str] = Counter()
        for feature in root.get("features") or []:
            connected = connected_instances(feature)
            if feature.get("suppressed") or not set(connected) & set(own):
                continue
            if feature.get("featureType") == "mateGroup":
                links[f"in group '{feature_name(feature)}'"] += 1
                continue
            mate_type = (feature.get("featureData") or {}).get("mateType")
            if not mate_type:
                continue
            others = [i for i in connected if i not in own]
            names = [instances.get(i, {}).get("name", i).rsplit(" <", 1)[0] for i in others]
            target = " and ".join(names) or ("another copy" if len(connected) > 1 else "the origin")
            links[f"{mate_type.lower()} mate to {target}"] += 1
        uses[part_id] = [
            f"x{len(own)}",
            *(text + (f" x{count}" if count > 1 else "") for text, count in links.items()),
        ]
    return uses


def format_part_outline(
    measured: Dict[str, Any],
    names: Dict[str, str],
    feature_list: Dict[str, Any],
    uses: Dict[str, Dict[str, List[str]]] | None = None,
) -> str:
    """Format a Part Studio's parts, with what is needed to choose a name for each.

    Args:
        measured: HistoryManager.measure result listing the faces every feature made
        names: Part names by ID
        feature_list: The Part Studio's get_features response
        uses: find_uses results by assembly name, or None if assemblies weren't read
    """
    lines = [f"Parts ({len(names)}):"]
    for number, (part_id, name) in enumerate(names.items(), 1):
        lines.append(f"{number}. {name} ID: {part_id}")
        body = measured["bodies"].get(part_id, {})
        if "limits" in body:
            low, high = body["limits"][:3], body["limits"][3:]
            size = " x ".join(f'{(b - a) * METERS_TO_INCHES:.3f}"' for a, b in zip(low, high))
            volume = body.get("volume", 0) * METERS_TO_INCHES**3
            lines.append(f"   size: {size} (X x Y x Z), {volume:.4f} cubic inches")

        faces, shaped_by = [], []
        for feature in feature_list.get("features", []):
            made = measured["created"].get(feature.get("featureId"), [])
            own = [face for face in made if face["body"] == part_id]
            if own:
                faces += own
                shaped_by.append(feature.get("name", ""))
        if faces:
            lines.append(f"   has: {describe_faces(faces)}")
            lines.append(f"   shaped by: {', '.join(shaped_by)}")

        used = [(tab, found[part_id]) for tab, found in (uses or {}).items() if part_id in found]
        lines += [f"   used in {tab}: {', '.join(found)}" for tab, found in used]
        if uses is not None and not used:
            lines.append("   not used directly in any assembly that was read")
    return "\n".join([*lines, *part_attention(names.values())])
