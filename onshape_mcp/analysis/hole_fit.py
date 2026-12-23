"""Match screws and nuts to the holes they sit in, and judge whether the sizes suit."""

import base64
import binascii
import re
from dataclasses import dataclass
from typing import Any, Dict, List, Sequence, Tuple
from urllib.parse import unquote_plus

import numpy as np

from .assembly_parts import PlacedPart

# ISO 273 clearance holes (fine, medium and coarse series) by nominal size, in mm.
_CLEARANCE = {
    1.6: (1.7, 1.8, 2.0),
    2.0: (2.2, 2.4, 2.6),
    2.5: (2.7, 2.9, 3.1),
    3.0: (3.2, 3.4, 3.6),
    4.0: (4.3, 4.5, 4.8),
    5.0: (5.3, 5.5, 5.8),
    6.0: (6.4, 6.6, 7.0),
    8.0: (8.4, 9.0, 10.0),
    10.0: (10.5, 11.0, 12.0),
    12.0: (13.0, 13.5, 14.5),
}
# Coarse thread pitches in mm.
_PITCH = {
    1.6: 0.35,
    2.0: 0.4,
    2.5: 0.45,
    3.0: 0.5,
    4.0: 0.7,
    5.0: 0.8,
    6.0: 1.0,
    8.0: 1.25,
    10.0: 1.5,
    12.0: 1.75,
}
# Close to ISO 273 in proportion, for sizes that aren't in it.
_APPROXIMATE_CLEARANCE = (1.06, 1.12, 1.2)

_FASTENER = re.compile(r"\b(screw|bolt|nut|stud)s?\b", re.IGNORECASE)

_ROUNDING = 0.02  # mm
_TAP_TOLERANCE = 0.15  # mm
_MAX_ANGLE = np.cos(np.radians(1))
_TOUCHING = 1e-4  # meters


@dataclass(frozen=True)
class Size:
    """A thread size, in mm."""

    name: str
    diameter: float
    pitch: float  # 0 if unknown


@dataclass
class Cylinder:
    """A cylindrical face, or several around the same axis, in meters and world coordinates."""

    face_id: str
    radius: float
    center: np.ndarray  # middle of the axis
    axis: np.ndarray  # unit vector
    length: float
    concave: bool


def encoded_configuration(instance: Dict[str, Any]) -> str:
    """The URL-encoded configuration that Onshape takes when inserting an instance."""
    text = instance.get("fullConfiguration") or instance.get("configuration") or ""
    if text == "default":
        return ""
    try:
        return base64.b64decode(text + "=" * (-len(text) % 4), validate=True).decode()
    except (binascii.Error, ValueError):
        return text


def read_configuration(instance: Dict[str, Any]) -> Dict[str, str]:
    """Decode the configuration of an instance, such as {"MajorDiameter": "0.003 meter"}."""
    pairs = (i.split("=", 1) for i in encoded_configuration(instance).split(";") if "=" in i)
    return {unquote_plus(key): unquote_plus(value) for key, value in pairs}


def _millimeters(expression: str) -> float:
    number = re.match(r"\s*([\d.]+(?:e-?\d+)?)\s*\*?\s*(\w*)", expression, re.IGNORECASE)
    if not number:
        return 0.0
    unit = {"mm": 1, "millimeter": 1, "in": 25.4, "inch": 25.4}.get(number[2].lower(), 1000)
    return float(number[1]) * unit


def thread_size(instance: Dict[str, Any]) -> Size | None:
    """Work out a fastener's thread size from its configuration, or else from its name."""
    name = re.sub(r" <\d+>$", "", instance.get("name", ""))
    configuration = read_configuration(instance)
    metric = re.search(r"(?<![A-Za-z0-9])M(\d+(?:\.\d+)?)(?![\d.])", name) or re.search(
        r"(?<![A-Za-z0-9])M(\d+(?:\.\d+)?)(?![\d.])",
        " ".join(value for key, value in configuration.items() if not key.startswith("@")),
    )
    diameter = _millimeters(configuration.get("MajorDiameter", ""))
    pitch = _millimeters(configuration.get("Pitch", ""))
    if metric:
        nominal = float(metric[1])
        return Size(f"M{metric[1]}", nominal, pitch or _PITCH.get(nominal, 0.0))
    inch = re.search(r"(?<![\d/])(?:(\d+)/(\d+)|#(\d+))-(\d+)", name)
    if inch:
        label = inch[0]
        # Numbered sizes start at 0.060 inches and go up by 0.013.
        nominal = float(inch[1]) / float(inch[2]) if inch[1] else 0.060 + 0.013 * float(inch[3])
        return Size(label, diameter or nominal * 25.4, 25.4 / float(inch[4]))
    if diameter:
        return Size(f"{diameter:.2f} mm", diameter, pitch)
    return None


def is_washer(name: str) -> bool:
    return "washer" in name.lower() and not _FASTENER.search(name)


def is_fastener(instance: Dict[str, Any]) -> bool:
    """Whether an instance is a screw, bolt or nut, from Onshape's hardware or home-made."""
    return bool(_FASTENER.search(instance.get("name", "")))


def judge(size: Size, hole: float) -> Tuple[bool, str]:
    """Say whether a hole suits a thread size.

    Args:
        size: Thread size
        hole: Hole diameter in mm

    Returns:
        Whether it is fine, and why
    """
    low, medium, high = _CLEARANCE.get(
        size.diameter, tuple(size.diameter * factor for factor in _APPROXIMATE_CLEARANCE)
    )
    advice = f"a clearance hole should be {low:.1f} to {high:.1f} mm, ideally {medium:.1f}"
    tap = size.diameter - size.pitch if size.pitch else 0.0
    if hole >= size.diameter - _ROUNDING:
        if hole < low - _ROUNDING:
            return False, f"TIGHT: hardly any clearance; {advice}"
        if hole > high + _ROUNDING:
            return True, f"loose for a clearance hole; fine for an insert or a recess ({advice})"
        return True, "good clearance hole"
    if tap and abs(hole - tap) <= _TAP_TOLERANCE:
        return True, "right for cutting a thread, but the screw can't pass through freely"
    cut = f", and to cut a thread it should be {tap:.2f} mm" if tap else ""
    return False, f"TOO SMALL for the screw to pass through: {advice}{cut}"


def place_cylinders(faces: Sequence[Dict[str, Any]], transform: List[float]) -> List[Cylinder]:
    """Combine a part's cylinder faces into whole cylinders, placed in the assembly.

    A single face that only goes part of the way round, such as a groove or a rounded
    corner, is left out.

    Args:
        faces: The part's faces from HistoryManager.get_cylinders
        transform: Where the assembly has the part
    """
    matrix = np.array(transform, dtype=float).reshape(4, 4)
    groups: List[List[Tuple[Dict[str, Any], np.ndarray, np.ndarray]]] = []
    for face in faces:
        origin, axis = np.array(face["origin"], float), np.array(face["axis"], float)
        for group in groups:
            other, other_origin, other_axis = group[0]
            apart = origin - other_origin
            if (
                abs(face["radius"] - other["radius"]) < 1e-7
                and face["concave"] == other["concave"]
                and abs(axis @ other_axis) > 1 - 1e-9
                and np.linalg.norm(apart - (apart @ other_axis) * other_axis) < 1e-7
                and not (face["round"] or other["round"])
            ):
                group.append((face, origin, axis))
                break
        else:
            groups.append([(face, origin, axis)])

    cylinders = []
    for group in groups:
        first, origin, axis = group[0]
        if len(group) == 1 and not first["round"]:
            continue
        ends = [
            (face_origin + end * face_axis - origin) @ axis
            for face, face_origin, face_axis in group
            for end in (face["from"], face["to"])
        ]
        middle = origin + (min(ends) + max(ends)) / 2 * axis
        cylinders.append(
            Cylinder(
                face_id=first["id"],
                radius=first["radius"],
                center=matrix[:3, :3] @ middle + matrix[:3, 3],
                axis=matrix[:3, :3] @ axis,
                length=max(ends) - min(ends),
                concave=first["concave"],
            )
        )
    return cylinders


def offset(hole: Cylinder, fastener: Cylinder) -> float:
    """Distance in meters between a hole's middle and a fastener's axis."""
    apart = hole.center - fastener.center
    return float(np.linalg.norm(apart - (apart @ fastener.axis) * fastener.axis))


def _reach(fastener: List[Cylinder], main: Cylinder) -> Tuple[float, float]:
    """How far a fastener extends along its axis, either way from the middle of `main`."""
    ends = [
        (c.center - main.center) @ main.axis + side * c.length / 2
        for c in fastener
        if abs(c.axis @ main.axis) > _MAX_ANGLE
        for side in (-1, 1)
    ]
    return min(ends), max(ends)


def main_cylinder(fastener: List[Cylinder]) -> Cylinder:
    """The cylinder that best shows where a fastener's axis is."""
    return max(fastener, key=lambda c: c.radius * c.length)


def matching_holes(fastener: List[Cylinder], part: List[Cylinder], size: Size) -> List[Cylinder]:
    """Holes in a part that a fastener goes through or sits against, smallest first."""
    main = main_cylinder(fastener)
    low, high = _reach(fastener, main)
    found = []
    for hole in part:
        if not hole.concave or abs(hole.axis @ main.axis) < _MAX_ANGLE:
            continue
        along = (hole.center - main.center) @ main.axis
        near = low - _TOUCHING <= along + hole.length / 2 and along - hole.length / 2 <= (
            high + _TOUCHING
        )
        if near and offset(hole, main) * 1000 <= size.diameter / 2:
            found.append(hole)
    return sorted(found, key=lambda hole: hole.radius)


def format_hole_fit(
    results: List[Tuple[PlacedPart, Size, List[Tuple[PlacedPart, Cylinder, float]]]],
    unchecked: List[str],
) -> str:
    """Describe how every fastener fits, problems first.

    Args:
        results: Each fastener with its size, and the smallest hole it matches in each part
            with how far off center it is in meters
        unchecked: Fasteners and parts that couldn't be checked, with the reason
    """
    bad: Dict[str, List[str]] = {}
    good: Dict[str, List[str]] = {}
    alone = []
    for fastener, size, holes in results:
        if not holes:
            alone.append(f"{fastener.name} ({size.name})")
        for part, hole, apart in holes:
            diameter = hole.radius * 2000
            fine, reason = judge(size, diameter)
            room = max(diameter - size.diameter, 0) / 2
            if apart * 1000 > room + 0.05:
                fine = False
                reason += f". It is also {apart * 1000:.2f} mm off center"
            text = f"{size.name} in a {diameter:.2f} mm hole in {part.name}: {reason}"
            (good if fine else bad).setdefault(text, []).append(fastener.name)

    def section(title: str, lines: List[str]) -> List[str]:
        return ["", f"{title}:", *(f"- {line}" for line in lines)] if lines else []

    def grouped(found: Dict[str, List[str]]) -> List[str]:
        return [f"{text}\n  Fasteners: {', '.join(names)}" for text, names in found.items()]

    problems = sum(len(names) for names in bad.values())
    verdict = f"{problems} PROBLEM(S)" if bad else "No size problems found"
    lines = [f"{verdict}. Checked {len(results)} fastener(s)."]
    lines += section("Problems", grouped(bad))
    lines += section("Fine", grouped(good))
    lines += section("No hole found around these", alone)
    lines += section("NOT CHECKED", unchecked)
    if results:
        lines += ["", "Printed holes usually come out slightly smaller than drawn."]
    return "\n".join(lines)
