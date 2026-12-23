"""Work out where copies of a screw or nut belong, from how the original sits in its hole."""

import re
from dataclasses import dataclass
from typing import Dict, List, Sequence, Tuple

import numpy as np

from .assembly_parts import PlacedPart
from .hole_fit import Cylinder, Size, is_fastener, is_washer, main_cylinder, matching_holes

_SAME = 1e-5  # meters

_Path = Tuple[str, ...]


@dataclass
class Spot:
    """An empty hole like the original's, and where a copy would go."""

    part: PlacedPart
    hole: Cylinder
    transform: List[float]  # 16-element row-major matrix, in meters


def _is_nut(name: str) -> bool:
    return bool(re.search(r"\bnuts?\b", name, re.IGNORECASE))


def holes_around(
    fastener: PlacedPart, size: Size, parts: Sequence[PlacedPart], cylinders: Dict[_Path, list]
) -> List[Tuple[PlacedPart, Cylinder]]:
    """The smallest hole that a fastener sits in, for each part it goes through or touches."""
    found = []
    for part in parts:
        if is_fastener(part.instance) or is_washer(part.instance.get("name", "")):
            continue
        holes = matching_holes(cylinders[fastener.path], cylinders.get(part.path, []), size)
        if holes:
            found.append((part, holes[0]))
    return found


def _outward(part: PlacedPart, hole: Cylinder, centers: Dict[_Path, np.ndarray]) -> float:
    """+1 or -1 if the hole's axis points out of or into the part, or 0 if that's unclear."""
    if part.path not in centers:
        return 0.0
    distance = float((hole.center - centers[part.path]) @ hole.axis)
    return float(np.sign(distance)) if abs(distance) > hole.length / 2 else 0.0


def _turn(start: np.ndarray, end: np.ndarray) -> np.ndarray:
    """The smallest rotation that turns one unit vector into another."""
    cosine = float(start @ end)
    if cosine < -1 + 1e-9:  # half a turn, around any axis at a right angle
        side = np.cross(start, np.eye(3)[int(np.argmin(np.abs(start)))])
        side /= np.linalg.norm(side)
        return 2 * np.outer(side, side) - np.eye(3)
    x, y, z = np.cross(start, end)
    skew = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    return np.eye(3) + skew + skew @ skew / (1 + cosine)


def find_spots(
    original: PlacedPart,
    size: Size,
    parts: Sequence[PlacedPart],
    cylinders: Dict[_Path, List[Cylinder]],
    centers: Dict[_Path, np.ndarray],
    flip: bool = False,
) -> Tuple[List[Spot], List[Tuple[PlacedPart, Cylinder]]]:
    """Find empty holes with the same diameter and depth as the ones the original is in.

    A copy sits in its hole as the original does, with the same end facing out of the part.

    Args:
        original: The correctly placed fastener
        size: Its thread size
        parts: Every part in the assembly
        cylinders: Every readable part's cylinders by path
        centers: The middle of each part's bounding box by path, in assembly coordinates
        flip: Turn the copies around

    Returns:
        The holes with where copies go, and holes where the direction can't be worked out
    """
    references = holes_around(original, size, parts, cylinders)
    taken = set()
    for fastener in parts:
        own = cylinders.get(fastener.path)
        # A nut at the other end of a hole doesn't stop a screw from going in.
        if not own or not is_fastener(fastener.instance):
            continue
        if _is_nut(fastener.name) != _is_nut(original.name):
            continue
        around = Size("", main_cylinder(own).radius * 2000, 0.0)
        for part in parts:
            taken.update(
                (part.path, h.face_id)
                for h in matching_holes(own, cylinders.get(part.path, []), around)
            )

    pose = np.array(original.transform, dtype=float).reshape(4, 4)
    spots: List[Spot] = []
    unclear = []
    for part in parts:
        if is_fastener(part.instance) or is_washer(part.instance.get("name", "")):
            continue
        for hole in cylinders.get(part.path, []):
            alike = [
                reference
                for reference in references
                if abs(reference[1].radius - hole.radius) < _SAME
                and abs(reference[1].length - hole.length) < _SAME
            ]
            if not hole.concave or not alike or (part.path, hole.face_id) in taken:
                continue
            # A hole in the same part is the best guide, if the original goes through several.
            from_part, from_hole = max(alike, key=lambda r: r[0].path == part.path)
            sign = _outward(from_part, from_hole, centers) * _outward(part, hole, centers)
            if not sign:
                cosine = float(from_hole.axis @ hole.axis)
                if abs(cosine) < 1 - 1e-6:
                    unclear.append((part, hole))
                    continue
                sign = np.sign(cosine)
            turn = _turn(from_hole.axis, hole.axis * sign * (-1 if flip else 1))
            placed = np.eye(4)
            placed[:3, :3] = turn @ pose[:3, :3]
            placed[:3, 3] = turn @ (pose[:3, 3] - from_hole.center) + hole.center
            # Holes that line up through several parts are one place for a screw.
            if all(np.abs(placed - np.reshape(s.transform, (4, 4))).max() > 1e-4 for s in spots):
                spots.append(Spot(part, hole, [float(v) for v in placed.ravel()]))
    return spots, unclear
