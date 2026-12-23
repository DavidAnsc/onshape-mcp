"""Cut tessellated geometry with planes and draw what is left as a shaded PNG.

Onshape's `/shadedviews` endpoints have no way to apply a section, so sectioned
screenshots are drawn here from the triangles Onshape returns. No API calls.
"""

import struct
import zlib
from dataclasses import dataclass, field, replace
from typing import Dict, FrozenSet, List, Tuple

import numpy as np

# Each view is three unit rows: which way is right, up, and towards the viewer.
_VIEWS = {
    "front": ((1, 0, 0), (0, 0, 1), (0, -1, 0)),
    "back": ((-1, 0, 0), (0, 0, 1), (0, 1, 0)),
    "left": ((0, -1, 0), (0, 0, 1), (-1, 0, 0)),
    "right": ((0, 1, 0), (0, 0, 1), (1, 0, 0)),
    "top": ((1, 0, 0), (0, 1, 0), (0, 0, 1)),
    "bottom": ((1, 0, 0), (0, -1, 0), (0, 0, -1)),
    "iso": ((1, 1, 0), (-1, 1, 2), (1, -1, 1)),
    "isometric": ((1, 1, 0), (-1, 1, 2), (1, -1, 1)),
}

_LIGHT = np.array([-0.3, 0.5, 0.8]) / np.linalg.norm([-0.3, 0.5, 0.8])
_HIGHLIGHT_COLOR = (1.0, 0.5, 0.0)
_SUPERSAMPLE = 2
_MARGIN = 0.04
_MAX_FRAGMENTS = 2_000_000


@dataclass
class Body:
    """One part's triangles, in meters and world coordinates."""

    triangles: np.ndarray  # (n, 3, 3), counter-clockwise seen from outside
    faces: np.ndarray  # (n,) number of the face each triangle belongs to
    color: Tuple[float, float, float] = (0.7, 0.7, 0.7)
    solid: bool = True  # False for surfaces, which have no inside to fill
    highlighted: FrozenSet[int] = frozenset()  # face numbers to draw in the highlight color
    face_colors: Dict[int, Tuple[float, float, float]] = field(default_factory=dict)
    part_id: str = ""


@dataclass
class Plane:
    """A section plane through `point`, in meters."""

    point: np.ndarray
    normal: np.ndarray


def view_rotation(view: str) -> np.ndarray:
    """3x3 rotation from model to view axes, for the same views as the plain screenshots."""
    rows = _VIEWS.get(view.strip().lower())
    if rows is None:
        try:
            matrix = np.array([float(value) for value in view.split(",")]).reshape(3, 4)
        except ValueError:
            raise ValueError(
                f"Unknown view '{view}': use {', '.join(_VIEWS)}, or a 12-number view matrix"
            ) from None
        rows = matrix[:, :3]
    return _normalized(np.array(rows, dtype=float))


def _normalized(vectors: np.ndarray) -> np.ndarray:
    length = np.linalg.norm(vectors, axis=-1, keepdims=True)
    return vectors / np.where(length == 0, 1, length)


def cut(body: Body, plane: Plane, toward_viewer: np.ndarray) -> Body:
    """Remove the part of a body on the viewer's side of a plane."""
    normal = _normalized(np.asarray(plane.normal, dtype=float))
    if normal @ toward_viewer < -1e-9:
        normal = -normal
    triangles, faces = body.triangles, body.faces
    distance = (triangles - plane.point) @ normal
    kept = distance <= 0
    count = kept.sum(axis=1)

    pieces = [triangles[count == 3]]
    piece_faces = [faces[count == 3]]
    for corners_kept in (1, 2):
        rows = np.flatnonzero(count == corners_kept)
        if not len(rows):
            continue
        # Turn each triangle so the corner that is alone on its side comes first.
        alone = np.argmax(kept[rows] == (corners_kept == 1), axis=1)
        order = (alone[:, None] + np.arange(3)) % 3
        a, b, c = np.moveaxis(triangles[rows[:, None], order], 1, 0)
        da, db, dc = distance[rows[:, None], order].T
        ab = a + (b - a) * (da / (da - db))[:, None]
        ac = a + (c - a) * (da / (da - dc))[:, None]
        if corners_kept == 1:
            pieces.append(np.stack([a, ab, ac], axis=1))
            piece_faces.append(faces[rows])
        else:
            pieces += [np.stack([ab, b, c], axis=1), np.stack([ab, c, ac], axis=1)]
            piece_faces += [faces[rows], faces[rows]]
    return replace(body, triangles=np.concatenate(pieces), faces=np.concatenate(piece_faces))


def _nearest_triangles(
    corners: np.ndarray, depth_bias: np.ndarray, width: int, height: int
) -> np.ndarray:
    """Index of the triangle nearest the viewer at each pixel, or -1 for background.

    `corners` is (n, 3, 3) with x and y in pixels and z growing towards the viewer.
    """
    depth = np.full(width * height, -np.inf)
    nearest = np.full(width * height, -1)

    x, y, z = np.moveaxis(corners, 2, 0)
    area = (x[:, 1] - x[:, 0]) * (y[:, 2] - y[:, 0]) - (x[:, 2] - x[:, 0]) * (y[:, 1] - y[:, 0])
    visible = np.abs(area) > 1e-12
    safe_area = np.where(visible, area, 1)
    slope_x = (
        (z[:, 1] - z[:, 0]) * (y[:, 2] - y[:, 0]) - (z[:, 2] - z[:, 0]) * (y[:, 1] - y[:, 0])
    ) / safe_area
    slope_y = (
        (z[:, 2] - z[:, 0]) * (x[:, 1] - x[:, 0]) - (z[:, 1] - z[:, 0]) * (x[:, 2] - x[:, 0])
    ) / safe_area

    # Split triangles into pixel rows, then rows into pixels. Pixel centers are at +0.5.
    first_row = np.clip(np.ceil(y.min(axis=1) - 0.5), 0, height).astype(int)
    last_row = np.clip(np.floor(y.max(axis=1) - 0.5), -1, height - 1).astype(int)
    row_count = np.where(visible, np.maximum(last_row - first_row + 1, 0), 0)

    for start, stop in _batches(row_count):
        triangle, step = _expand(row_count[start:stop])
        triangle += start
        row = first_row[triangle] + step
        center_y = row + 0.5
        left = np.full(len(row), -np.inf)
        right = np.full(len(row), np.inf)
        for i in range(3):
            j = (i + 1) % 3
            sign = np.sign(area[triangle])
            # Inside this edge when slope * x + offset >= 0.
            slope = -(y[triangle, j] - y[triangle, i]) * sign
            offset = (x[triangle, j] - x[triangle, i]) * sign * (
                center_y - y[triangle, i]
            ) - slope * x[triangle, i]
            crossing = -offset / np.where(slope == 0, 1, slope)
            left = np.where(slope > 0, np.maximum(left, crossing), left)
            right = np.where(slope < 0, np.minimum(right, crossing), right)
        first = np.clip(np.ceil(left - 0.5), 0, width).astype(int)
        last = np.clip(np.floor(right - 0.5), -1, width - 1).astype(int)
        pixel_count = np.maximum(last - first + 1, 0)

        for lo, hi in _batches(pixel_count):
            span, step = _expand(pixel_count[lo:hi])
            span += lo
            owner = triangle[span]
            column = first[span] + step
            pixel = row[span] * width + column
            pixel_depth = (
                z[owner, 0]
                + slope_x[owner] * (column + 0.5 - x[owner, 0])
                + slope_y[owner] * (center_y[span] - y[owner, 0])
                + depth_bias[owner]
            )
            closer = np.flatnonzero(pixel_depth > depth[pixel])
            # Assign far to near, so the nearest one is what stays.
            closer = closer[np.argsort(pixel_depth[closer], kind="stable")]
            depth[pixel[closer]] = pixel_depth[closer]
            nearest[pixel[closer]] = owner[closer]
    return nearest.reshape(height, width)


def _expand(counts: np.ndarray) -> Tuple[np.ndarray, np.ndarray]:
    """For counts [2, 3] return owners [0, 0, 1, 1, 1] and steps [0, 1, 0, 1, 2]."""
    owner = np.repeat(np.arange(len(counts)), counts)
    starts = np.cumsum(counts) - counts
    return owner, np.arange(len(owner)) - starts[owner]


def _batches(counts: np.ndarray) -> List[Tuple[int, int]]:
    """Split items into ranges of about _MAX_FRAGMENTS each, to limit memory use."""
    if not len(counts):
        return []
    group = np.cumsum(counts) // _MAX_FRAGMENTS
    edges = np.flatnonzero(np.diff(group)) + 1
    bounds = [0, *edges.tolist(), len(counts)]
    return list(zip(bounds[:-1], bounds[1:]))


def render_section(
    bodies: List[Body], planes: List[Plane], rotation: np.ndarray, width: int, height: int
) -> bytes:
    """Draw bodies cut by planes, scaled to fit the image.

    The side of each plane facing the viewer is removed, so the cut is always visible.
    Cut material is hatched.

    Returns:
        PNG image bytes
    """
    for plane in planes:
        bodies = [cut(body, plane, rotation[2]) for body in bodies]
    triangles = np.concatenate([body.triangles for body in bodies]) @ rotation.T
    if not len(triangles):
        raise ValueError("The section removes everything: move the plane or change the view")

    sizes = [len(body.triangles) for body in bodies]
    body_index = np.repeat(np.arange(len(bodies)), sizes)
    face_offsets = np.cumsum([0] + [int(b.faces.max(initial=-1)) + 1 for b in bodies[:-1]])
    face_index = np.concatenate([b.faces for b in bodies]) + face_offsets[body_index]
    colors = np.array([body.color for body in bodies])[body_index]
    highlighted = np.concatenate([np.isin(b.faces, list(b.highlighted)) for b in bodies])
    face_colors = np.where(highlighted[:, None], _HIGHLIGHT_COLOR, colors)
    for index, body in enumerate(bodies):
        for number, color in body.face_colors.items():
            face_colors[(body_index == index) & (face_index == face_offsets[index] + number)] = (
                color
            )
    solid = np.array([body.solid for body in bodies])[body_index]

    wide, high = width * _SUPERSAMPLE, height * _SUPERSAMPLE
    low, top = triangles.min(axis=(0, 1)), triangles.max(axis=(0, 1))
    extent = np.maximum(top - low, 1e-9)
    scale = (1 - 2 * _MARGIN) * min(wide / extent[0], high / extent[1])
    corners = (triangles - (low + top) / 2) * scale
    corners[..., 0] += wide / 2
    corners[..., 1] = high / 2 - corners[..., 1]

    normals = _normalized(
        np.cross(triangles[:, 1] - triangles[:, 0], triangles[:, 2] - triangles[:, 0])
    )
    # Looking into a solid through its cut, the first thing met is the back of one of its
    # walls. So wherever that happens, the pixel shows cut material. The small bias settles
    # ties between parts that touch.
    cut_open = solid & (normals[:, 2] < 0)
    bias = np.where(cut_open, 1e-5 * scale * np.linalg.norm(extent), 0)
    nearest = _nearest_triangles(corners, bias, wide, high)

    light = 0.45 + 0.55 * np.abs(normals @ _LIGHT)
    shades = face_colors * light[:, None]
    image = np.where((nearest >= 0)[..., None], shades[nearest], 1.0)

    is_cut = (nearest >= 0) & cut_open[nearest]
    rows, columns = np.nonzero(is_cut)
    owner = body_index[nearest[is_cut]]
    # Neighboring parts usually differ in number, so alternate the hatch direction.
    direction = np.where(owner % 2, 1, -1)
    period = 8 * _SUPERSAMPLE
    line = (columns + direction * rows) % period < _SUPERSAMPLE
    fill = 0.5 + 0.5 * colors[nearest[is_cut]]
    image[is_cut] = np.where(line[:, None], fill * 0.5, fill)

    # Outline wherever neighboring pixels show different faces, cuts or background.
    region = np.where(nearest >= 0, face_index[nearest], -1)
    region[is_cut] = -2 - owner
    outline = np.zeros_like(is_cut)
    across = region[:, 1:] != region[:, :-1]
    down = region[1:] != region[:-1]
    outline[:, 1:] |= across
    outline[:, :-1] |= across
    outline[1:] |= down
    outline[:-1] |= down
    image[outline] = 0.1

    image = image.reshape(height, _SUPERSAMPLE, width, _SUPERSAMPLE, 3).mean(axis=(1, 3))
    return _encode_png((np.clip(image, 0, 1) * 255).round().astype(np.uint8))


def _encode_png(pixels: np.ndarray) -> bytes:
    height, width, _ = pixels.shape
    # Every row starts with a filter byte; 0 means unfiltered.
    raw = np.zeros((height, 1 + width * 3), dtype=np.uint8)
    raw[:, 1:] = pixels.reshape(height, -1)

    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw.tobytes()))
        + chunk(b"IEND", b"")
    )
