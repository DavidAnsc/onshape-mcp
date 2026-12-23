"""Describe in words what a feature did to a Part Studio's geometry."""

from collections import Counter
from typing import Any, Dict, Iterable, List, Tuple

from .interference import METERS_TO_INCHES

_TOLERANCE = 1e-7  # meters
_VOLUME_TOLERANCE = 1e-6  # fraction of the part
_KINDS = {
    "PLANE": "flat face",
    "CONE": "cone face (such as a chamfered or countersunk hole)",
    "SPHERE": "sphere face",
    "TORUS": "torus face",
}
_SIDES = (("left", "right"), ("front", "back"), ("bottom", "top"))

Face = Dict[str, Any]


def _length(meters: float) -> str:
    return f'{meters * METERS_TO_INCHES:.3f}" ({meters * 1000:.2f} mm)'


def _union(boxes: Iterable[List[float]]) -> List[float]:
    columns = list(zip(*boxes))
    return [min(c) for c in columns[:3]] + [max(c) for c in columns[3:]]


def _size(box: List[float]) -> List[float]:
    return [box[i + 3] - box[i] for i in range(3)]


def _axis_key(face: Face) -> Tuple[float, ...]:
    """The same for all faces around one axis line, whichever way it points."""
    axis, origin = face["axis"], face["origin"]
    largest = max(range(3), key=lambda i: abs(axis[i]))
    if axis[largest] < 0:
        axis = [-value for value in axis]
    along = sum(a * o for a, o in zip(axis, origin))
    nearest = [o - along * a for a, o in zip(axis, origin)]
    # Adding zero turns -0.0 into 0.0
    return tuple(round(v, 5) + 0.0 for v in (*axis, *nearest))


def _goes_all_round(faces: List[Face]) -> bool:
    """Whether cylinder faces around one axis form a full circle rather than a groove."""
    size = _size(_union(face["limits"] for face in faces))
    axis, radius = faces[0]["axis"], faces[0]["radius"]
    across = [i for i in range(3) if abs(axis[i]) < 0.9]
    return all(size[i] >= 1.98 * radius * (1 - axis[i] ** 2) ** 0.5 for i in across)


def describe_faces(faces: List[Face]) -> str:
    """Summarize faces, e.g. '2 holes 0.250" (6.35 mm) diameter, 1 flat face'."""
    cylinders: Dict[Tuple[Any, ...], List[Face]] = {}
    counts: Counter[str] = Counter()
    for face in faces:
        if "concave" in face and "limits" in face:
            key = (round(face["radius"], 7), face["concave"], _axis_key(face))
            cylinders.setdefault(key, []).append(face)
        else:
            counts[_KINDS.get(face.get("kind", ""), "curved face")] += 1

    round_shapes: Counter[str] = Counter()
    for (_, concave, _), group in cylinders.items():
        radius = group[0]["radius"]
        if not _goes_all_round(group):
            curve = "inside curve" if concave else "outside curve"
            round_shapes[f"{curve}|, {_length(radius)} radius"] += 1
        else:
            shape = "hole" if concave else "round outside"
            round_shapes[f"{shape}|, {_length(2 * radius)} diameter"] += 1

    parts = []
    for text, count in [*round_shapes.items(), *counts.items()]:
        name, _, detail = text.partition("|")
        noun, bracket, rest = name.partition(" (")
        plural = "s" if count > 1 else ""
        parts.append(f"{count} {noun}{plural}{bracket}{rest}{detail}")
    return "; ".join(parts)


def _where(region: List[float], part: List[float]) -> str:
    """Say which end or side of a part a region is at, e.g. 'near the top, right'."""
    places = []
    region_size, part_size = _size(region), _size(part)
    for i in (2, 0, 1):
        if part_size[i] < _TOLERANCE or region_size[i] > part_size[i] / 2:
            continue
        position = ((region[i] + region[i + 3]) / 2 - part[i]) / part_size[i]
        if position < 1 / 3 or position > 2 / 3:
            places.append(_SIDES[i][position > 0.5])
    return f"near the {', '.join(places)} of the part" if places else ""


def _span(box: List[float]) -> str:
    return ", ".join(
        f"{letter} {box[i] * METERS_TO_INCHES:.3f} to {box[i + 3] * METERS_TO_INCHES:.3f}"
        for i, letter in enumerate("XYZ")
    )


def _volume(cubic_meters: float) -> str:
    return f"{cubic_meters * METERS_TO_INCHES**3:.4f} cubic inches"


def _change(before: Dict[str, Any], after: Dict[str, Any]) -> str:
    """What happened to one part that exists on both sides of a feature, or nothing."""
    old, new = before.get("volume", 0), after.get("volume", 0)
    if abs(new - old) > _VOLUME_TOLERANCE * max(old, new):
        verb = "Adds" if new > old else "Removes"
        share = f" ({abs(new - old) / old:.1%} of the part)" if old else ""
        return f"{verb} {_volume(abs(new - old))}{share}"
    if "limits" in before and "limits" in after:
        shift = [b - a for a, b in zip(before["limits"], after["limits"])]
        if max(map(abs, shift)) > _TOLERANCE:
            if max(abs(shift[i] - shift[i + 3]) for i in range(3)) > _TOLERANCE:
                return "Turns or reshapes the part without changing its volume"
            x, y, z = (value * METERS_TO_INCHES for value in shift[:3])
            return f'Moves the part by X {x:+.3f}", Y {y:+.3f}", Z {z:+.3f}"'
    return "" if before.get("faces") == after.get("faces") else "Changes the part's faces"


def describe_change(
    before: Dict[str, Any], after: Dict[str, Any], feature_id: str, names: Dict[str, str]
) -> List[str]:
    """Describe what one feature did, from measurements just before and just after it.

    Args:
        before: HistoryManager.measure result just before the feature
        after: The same just after it, listing the faces the feature made
        feature_id: The feature
        names: Part names by ID in the finished model
    """
    old, new = before["bodies"], after["bodies"]
    made: Dict[str, List[Face]] = {}
    for face in after["created"].get(feature_id, []):
        made.setdefault(face["body"], []).append(face)

    def name(part_id: str) -> str:
        return names.get(part_id) or f"part {part_id} (not in the finished model)"

    lines = []
    for part_id in [*new, *(gone for gone in old if gone not in new)]:
        if part_id not in new:
            lines.append(f"- {name(part_id)}: Removes this part, or merges it into another")
            continue
        body, faces = new[part_id], made.get(part_id, [])
        if part_id not in old:
            size = " x ".join(f'{s * METERS_TO_INCHES:.3f}"' for s in _size(body["limits"]))
            effect = f"Creates this part, {size} (X x Y x Z), {_volume(body.get('volume', 0))}"
        else:
            effect = _change(old[part_id], body)
        if not effect and not faces:
            continue
        lines.append(f"- {name(part_id)}: {effect or 'Makes new faces'}")
        if faces:
            lines.append(f"  New faces: {describe_faces(faces)}")
        boxes = [face["limits"] for face in faces if "limits" in face]
        if boxes and part_id in old:
            region = _union(boxes)
            where = _where(region, body["limits"]) if "limits" in body else ""
            lines.append(f"  Where, in inches: {_span(region)}{'; ' + where if where else ''}")
    return lines


def summarize_created(faces: List[Face], names: Dict[str, str]) -> str:
    """One line on the faces a feature made, by part."""
    by_part: Dict[str, List[Face]] = {}
    for face in faces:
        by_part.setdefault(face["body"], []).append(face)
    return " | ".join(
        f"{names.get(part_id, part_id)}: {describe_faces(group)}"
        for part_id, group in by_part.items()
    )


def best_section(faces: List[Face]) -> Tuple[int, float]:
    """Choose the axis and position (meters) of a cut through as many of the faces as possible.

    Cutting across a hole only shows a circle, so cuts along its axis are preferred.
    """
    boxes = [face for face in faces if "limits" in face]
    best, best_count = (1, 0.0), -1
    for axis in (1, 0, 2):
        for candidate in boxes:
            position = (candidate["limits"][axis] + candidate["limits"][axis + 3]) / 2
            count = sum(
                face["limits"][axis] + _TOLERANCE < position < face["limits"][axis + 3] - _TOLERANCE
                and abs(face.get("axis", (0, 0, 0))[axis]) < 0.9
                for face in boxes
            )
            if count > best_count:
                best, best_count = (axis, position), count
    return best
