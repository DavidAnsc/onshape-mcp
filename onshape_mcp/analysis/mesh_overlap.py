"""Find where parts really overlap, by intersecting their meshes."""

from dataclasses import dataclass
from typing import Any, Dict, List, Tuple

import numpy as np

from .hole_fit import is_fastener
from .assembly_parts import PlacedPart
from .section import Body

# Meshes replace curves with flat pieces, so parts that only touch along a curve seem to
# overlap by a thin sliver. Overlaps thinner than this on average can't be told apart from that.
MIN_THICKNESS_MM = 0.05

_MAX_SHOWN = 50

_Path = Tuple[str, ...]


@dataclass
class Overlap:
    """Space that two parts both take up. Lengths are in millimeters."""

    first: PlacedPart
    second: PlacedPart
    volume: float
    thickness: float  # on average
    low: Tuple[float, ...]
    high: Tuple[float, ...]


def _solid(body: Body) -> Any:
    """Convert a part to a solid that can be intersected, or raise ValueError."""
    # Imported here so that the other tools work where this isn't installed.
    from manifold3d import Error, Manifold, Mesh64

    if not body.solid:
        raise ValueError("it is a surface, not a solid")
    corners = np.ascontiguousarray(body.triangles.reshape(-1, 3) * 1000)
    # Each face comes with corners of its own, so join those that are in the same place.
    corners, index = np.unique(np.round(corners, 6), axis=0, return_inverse=True)
    triangles = index.reshape(-1, 3).astype(np.uint64)
    distinct = (
        (triangles[:, 0] != triangles[:, 1])
        & (triangles[:, 1] != triangles[:, 2])
        & (triangles[:, 0] != triangles[:, 2])
    )
    mesh = Mesh64(np.ascontiguousarray(corners), np.ascontiguousarray(triangles[distinct]))
    mesh.merge()
    try:
        solid = Manifold(mesh)
    except Exception as e:  # newer versions raise instead of setting the status
        raise ValueError("its mesh isn't closed") from e
    if solid.status() != Error.NoError or solid.is_empty() or solid.volume() <= 0:
        raise ValueError("its mesh isn't closed")
    return solid


def find_overlaps(
    pairs: List[Tuple[PlacedPart, PlacedPart]], bodies: Dict[_Path, Body]
) -> Tuple[List[Overlap], int, Dict[str, str]]:
    """Intersect pairs of parts.

    Args:
        pairs: The pairs to check, whose bodies must all be in `bodies`
        bodies: Placed bodies by part path

    Returns:
        The overlaps, how many were too thin to be sure of, and the reason by name for parts
        that couldn't be checked
    """
    solids: Dict[_Path, Any] = {}
    problems: Dict[str, str] = {}
    for part in {part.path: part for pair in pairs for part in pair}.values():
        try:
            solids[part.path] = _solid(bodies[part.path])
        except ValueError as e:
            problems[part.name] = str(e)

    overlaps, slivers = [], 0
    for first, second in pairs:
        if first.path not in solids or second.path not in solids:
            continue
        shared = solids[first.path] ^ solids[second.path]
        volume = shared.volume()
        if shared.is_empty() or volume <= 0:
            continue
        thickness = 2 * volume / shared.surface_area()
        if thickness < MIN_THICKNESS_MM:
            slivers += 1
            continue
        box = shared.bounding_box()
        overlaps.append(Overlap(first, second, volume, thickness, box[:3], box[3:]))
    return sorted(overlaps, key=lambda o: o.volume, reverse=True), slivers, problems


def _describe(overlap: Overlap) -> str:
    place = ", ".join(
        f"{axis} {low / 25.4:.3f} to {high / 25.4:.3f}"
        for axis, low, high in zip("XYZ", overlap.low, overlap.high)
    )
    return (
        f"- {overlap.first.name} and {overlap.second.name}: {overlap.volume:.2f} cubic mm, "
        f"{overlap.thickness:.2f} mm thick on average\n  Where, in inches: {place}"
    )


def format_overlaps(
    overlaps: List[Overlap], slivers: int, checked: int, problems: Dict[str, str]
) -> str:
    """Describe true overlaps, with those of screws and nuts apart."""
    threads = [
        o for o in overlaps if is_fastener(o.first.instance) or is_fastener(o.second.instance)
    ]
    real = [o for o in overlaps if o not in threads]
    lines = [f"{len(real)} TRUE OVERLAP(S)." if real else "No parts truly overlap."]
    if problems:
        lines[0] += f" {len(problems)} part(s) NOT CHECKED."
    if threads:
        lines[0] += f" {len(threads)} more involve a screw or nut."
    lines.append(f"Intersected the meshes of {checked} pair(s) whose bounding boxes overlap.")
    for title, found in (
        ("Overlapping parts, largest first", real),
        (
            "Screws and nuts. Often just threads, but check_hole_fit shows if a hole is too small",
            threads,
        ),
    ):
        if found:
            lines += ["", f"{title}:", *map(_describe, found[:_MAX_SHOWN])]
            if len(found) > _MAX_SHOWN:
                lines.append(f"... and {len(found) - _MAX_SHOWN} smaller ones")
    if problems:
        lines += ["", "NOT CHECKED:", *(f"- {name}: {why}" for name, why in problems.items())]
    if slivers:
        lines += [
            "",
            f"Ignored {slivers} overlap(s) thinner than {MIN_THICKNESS_MM} mm on average. Curves "
            "are approximated, so parts that only touch can look like that.",
        ]
    return "\n".join(lines)
