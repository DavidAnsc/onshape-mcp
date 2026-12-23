"""Fetch what a sectioned screenshot needs: tessellated geometry and saved section views."""

import asyncio
import base64
from typing import Any, Collection, Dict, List, Mapping, Tuple

import numpy as np

from ..analysis.assembly_parts import PartSource, PlacedPart, part_source, placed_parts
from ..analysis.section import Body, Plane
from .client import OnshapeClient

_DEFAULT_COLOR = (0.7, 0.7, 0.7)

Color = Tuple[float, float, float]


def _vector(value: Any) -> List[float]:
    """Onshape sends vectors as either {x, y, z} or [x, y, z]."""
    return [value["x"], value["y"], value["z"]] if isinstance(value, dict) else list(value)


def _parse_color(appearance: Any) -> Tuple[float, float, float]:
    color = (appearance or {}).get("color")
    if isinstance(color, str):
        color = list(base64.b64decode(color))
    if not color or len(color) < 3 or not all(isinstance(value, int) for value in color):
        return _DEFAULT_COLOR
    red, green, blue = (value % 256 / 255 for value in color[:3])  # bytes may be signed
    return (red, green, blue)


def parse_bodies(
    response: Dict[str, Any],
    highlight: Collection[str] = (),
    face_colors: Mapping[str, Color] | None = None,
) -> Dict[str, Body]:
    """Convert a `/tessellatedfaces` response to bodies by part ID.

    Args:
        response: The API response
        highlight: IDs of faces to draw in the highlight color
        face_colors: Colors for particular faces, by face ID
    """
    face_colors = face_colors or {}
    bodies = {}
    for body in response.get("bodies") or []:
        triangles, normals, faces = [], [], []
        for number, face in enumerate(body.get("faces") or []):
            for facet in face.get("facets") or []:
                triangles.append([_vector(vertex) for vertex in facet["vertices"]])
                normals.append(_vector(facet["normal"]))
                faces.append(number)
        if not triangles:
            continue
        corners = np.array(triangles, dtype=float)
        winding = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
        inward = np.sum(winding * np.array(normals, dtype=float), axis=1) < 0
        corners[inward] = corners[inward][:, ::-1]
        bodies[body["id"]] = Body(
            triangles=corners,
            faces=np.array(faces),
            color=_parse_color(body.get("appearance")),
            solid=str(body.get("bodyType", "SOLID")).upper() == "SOLID",
            highlighted=frozenset(
                number
                for number, face in enumerate(body.get("faces") or [])
                if face.get("id") in highlight
            ),
            face_colors={
                number: face_colors[face["id"]]
                for number, face in enumerate(body.get("faces") or [])
                if face.get("id") in face_colors
            },
            part_id=body["id"],
        )
    return bodies


def _place(body: Body, transform: List[float]) -> Body:
    matrix = np.array(transform, dtype=float).reshape(4, 4)
    moved = body.triangles @ matrix[:3, :3].T + matrix[:3, 3]
    return Body(moved, body.faces, body.color, body.solid)


class SectionManager:
    """Manager for the geometry and named views behind sectioned screenshots."""

    def __init__(self, client: OnshapeClient):
        self.client = client

    async def get_named_view(
        self, document_id: str, element_id: str, element_type: str, name: str
    ) -> Tuple[List[Plane], np.ndarray]:
        """Get the section planes and view rotation saved in a named view."""
        kind = "assemblies" if element_type == "ASSEMBLY" else "partstudios"
        response = await self.client.get(
            f"/api/v10/{kind}/d/{document_id}/e/{element_id}/namedViews",
            params={"includeSectionCutViews": "true", "skipPerspective": "false"},
        )
        views = response.get("namedViews") or {}
        sectioned = [key for key, view in views.items() if view.get("sectionPlanes")]
        if name not in sectioned:
            problem = "has no section applied" if name in views else "was not found"
            raise ValueError(
                f"Named view '{name}' {problem}. Named views with a section: "
                f"{', '.join(sectioned) or 'none'}"
            )
        planes = [
            Plane(np.array(_vector(plane["center"])), np.array(_vector(plane["normal"])))
            for plane in views[name]["sectionPlanes"]
        ]
        camera = np.array(views[name]["viewMatrix"], dtype=float).reshape(4, 4)
        # Camera axes are the columns of a row-major frame, whose last row is 0, 0, 0, 1.
        # If the position is in the last row instead, the frame is column-major.
        axes = camera[:3, :3] if np.any(camera[3, :3]) else camera[:3, :3].T
        return planes, axes / np.linalg.norm(axes, axis=1, keepdims=True)

    async def get_part_studio_bodies(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        part_ids: List[str] | None = None,
        highlight: Collection[str] = (),
        face_colors: Mapping[str, Color] | None = None,
    ) -> List[Body]:
        """Get the bodies in a Part Studio.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Part Studio element ID
            part_ids: Parts to get, if not all of them
            highlight: IDs of faces to draw in the highlight color
            face_colors: Colors for particular faces, by face ID
        """
        response = await self.client.get(
            f"/api/v10/partstudios/d/{document_id}/w/{workspace_id}/e/{element_id}"
            "/tessellatedfaces",
            params={"partId": part_ids} if part_ids else None,
        )
        return list(parse_bodies(response, highlight, face_colors).values())

    async def get_assembly_bodies(
        self,
        document_id: str,
        definition: Dict[str, Any],
        show_all_parts: bool,
        leave_out: Collection[Tuple[str, ...]] = (),
    ) -> Tuple[List[Body], int]:
        """Get every part in an assembly, placed where the assembly has it.

        Args:
            document_id: Document containing the assembly
            definition: The assembly definition
            show_all_parts: Whether to include hidden instances
            leave_out: Paths of parts or subassemblies not to get

        Returns:
            The bodies, and how many parts were left out because their geometry couldn't be read
        """
        placed = [
            part
            for part in placed_parts(definition, include_hidden=show_all_parts)
            if not any(part.path[: len(path)] == path for path in leave_out)
        ]
        bodies, problems = await self.get_placed_bodies(document_id, placed)
        errors = [problem for problem in problems.values() if isinstance(problem, BaseException)]
        if errors and not bodies:
            raise errors[0]
        return list(bodies.values()), len(placed) - len(bodies)

    async def get_placed_bodies(
        self, document_id: str, placed: List[PlacedPart]
    ) -> Tuple[Dict[Tuple[str, ...], Body], Dict[Tuple[str, ...], BaseException | None]]:
        """Get the geometry of parts, placed where the assembly has them.

        Copies share a source, so each source is fetched once, for just the parts used.

        Returns:
            Bodies by part path, and for the parts whose geometry couldn't be read, the error
            by part path, or None if Onshape didn't send any geometry
        """
        needed: Dict[PartSource, List[PlacedPart]] = {}
        problems: Dict[Tuple[str, ...], BaseException | None] = {}
        for part in placed:
            if part.instance.get("elementId") and part.instance.get("partId"):
                source = part_source(document_id, "", part.instance)
                needed.setdefault(source, []).append(part)
            else:
                problems[part.path] = None
        responses = await asyncio.gather(
            *(
                self._get_source(source, list(dict.fromkeys(p.instance["partId"] for p in parts)))
                for source, parts in needed.items()
            ),
            return_exceptions=True,
        )
        bodies = {}
        for parts, response in zip(needed.values(), responses):
            for part in parts:
                if isinstance(response, BaseException):
                    problems[part.path] = response
                elif part.instance["partId"] in response:
                    body = response[part.instance["partId"]]
                    bodies[part.path] = _place(body, part.transform)
                else:
                    problems[part.path] = None
        return {p.path: bodies[p.path] for p in placed if p.path in bodies}, problems

    async def _get_source(self, source: PartSource, part_ids: List[str]) -> Dict[str, Body]:
        path = f"/api/v10/partstudios/d/{source.document_id}/{source.state}/e/{source.element_id}"
        params: Dict[str, Any] = {"partId": part_ids}
        if source.configuration:
            params["configuration"] = source.configuration
        if source.link_document_id:
            params["linkDocumentId"] = source.link_document_id
        return parse_bodies(await self.client.get(f"{path}/tessellatedfaces", params=params))
