"""Compare two states of an assembly to show what moved."""

import math
from typing import Any, Dict, List, Tuple

from .assembly_parts import PlacedPart, placed_parts
from .interference import METERS_TO_INCHES

# Differences below these are rounding, not movement.
_DISTANCE_TOLERANCE_INCHES = 0.0001
_ANGLE_TOLERANCE_DEGREES = 0.001

_SOURCE_KEYS = ("documentId", "documentVersion", "elementId", "partId", "fullConfiguration")


def _movement(before: List[float], after: List[float]) -> Tuple[List[float], float]:
    """Translation in inches and rotation in degrees between two transforms."""
    shift = [(after[i] - before[i]) * METERS_TO_INCHES for i in (3, 7, 11)]
    difference = math.sqrt(sum((after[i] - before[i]) ** 2 for i in (0, 1, 2, 4, 5, 6, 8, 9, 10)))
    # Unlike acos of the trace, this stays accurate for tiny rotations.
    angle = 2 * math.asin(min(1.0, difference / (2 * math.sqrt(2))))
    return shift, math.degrees(angle)


def _source(part: PlacedPart) -> Tuple[Any, ...]:
    return tuple(part.instance.get(key) for key in _SOURCE_KEYS)


def _feature_states(feature_list: Dict[str, Any]) -> Dict[str, Tuple[str, str]]:
    """Name and state of every mate, group and connector by feature ID."""
    states = feature_list.get("featureStates") or {}
    result = {}
    for feature in feature_list.get("features") or []:
        feature_id = feature.get("featureId", "")
        state = (states.get(feature_id) or {}).get("featureStatus", "OK")
        if feature.get("suppressed"):
            state = "suppressed"
        result[feature_id] = (feature.get("name") or feature_id, state)
    return result


def _section(title: str, lines: List[str]) -> List[str]:
    return ["", f"{title} ({len(lines)}):", *(f"- {line}" for line in lines)] if lines else []


def compare_assemblies(
    before: Dict[str, Any],
    after: Dict[str, Any],
    before_features: Dict[str, Any],
    after_features: Dict[str, Any],
) -> str:
    """Describe what moved, appeared, disappeared or broke between two assembly states.

    Args:
        before: Earlier assembly definition
        after: Later assembly definition
        before_features: Earlier get_features response
        after_features: Later get_features response
    """
    old = {part.path: part for part in placed_parts(before)}
    new = {part.path: part for part in placed_parts(after)}
    shared = [path for path in new if path in old]

    moved, replaced = [], []
    for path in shared:
        shift, angle = _movement(old[path].transform, new[path].transform)
        distance = math.hypot(*shift)
        changes = []
        if distance > _DISTANCE_TOLERANCE_INCHES:
            x, y, z = shift
            changes.append(f'moved {distance:.4f}" (X {x:+.4f}, Y {y:+.4f}, Z {z:+.4f})')
        if angle > _ANGLE_TOLERANCE_DEGREES:
            changes.append(f"rotated {angle:.3f} degrees")
        if changes:
            moved.append(f"{new[path].name}: {', '.join(changes)}")
        if _source(old[path]) != _source(new[path]):
            replaced.append(new[path].name)
    removed = [part.name for path, part in old.items() if path not in new]
    added = [part.name for path, part in new.items() if path not in old]

    if not old and not new:
        verdict = "There are no parts to compare in either state."
    elif moved:
        verdict = f"{len(moved)} of the {len(shared)} parts in both states MOVED."
    elif removed or added:
        verdict = f"None of the {len(shared)} parts in both states moved, but the parts differ."
    else:
        verdict = f"NOTHING MOVED: all {len(shared)} parts have the same position and rotation."

    old_features = _feature_states(before_features)
    new_features = _feature_states(after_features)
    worse = [
        f"{name}: {old_features[key][1] if key in old_features else 'new'} -> {state}"
        for key, (name, state) in new_features.items()
        if state not in ("OK", "INFO")
        and (key not in old_features or old_features[key][1] != state)
    ]

    lines = [
        verdict,
        f"Parts before: {len(old)}, after: {len(new)}, including those in subassemblies.",
        *_section("Moved", moved),
        *_section("Parts removed", removed),
        *_section("Parts added", added),
        *_section("Now a different part, version or configuration", replaced),
        *_section("Mates and groups with a new problem", worse),
        *_section(
            "Mates and groups removed",
            [name for key, (name, _) in old_features.items() if key not in new_features],
        ),
        *_section(
            "Mates and groups added",
            [name for key, (name, _) in new_features.items() if key not in old_features],
        ),
        "",
        f'Ignores movement up to {_DISTANCE_TOLERANCE_INCHES}" and {_ANGLE_TOLERANCE_DEGREES} '
        "degrees. Doesn't check whether a part's own shape was edited, or mates inside "
        "subassemblies.",
    ]
    return "\n".join(lines)
