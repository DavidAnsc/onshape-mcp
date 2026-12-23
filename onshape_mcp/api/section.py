"""Fetch what a sectioned screenshot needs: tessellated geometry and saved section views."""

import asyncio
import base64
from typing import Any, Dict, List, Tuple

import numpy as np

from ..analysis.section import Body, Plane
from .client import OnshapeClient

_DEFAULT_COLOR = (0.7, 0.7, 0.7)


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


def parse_bodies(response: Dict[str, Any]) -> Dict[str, Body]:
    """Convert a `/tessellatedfaces` response to bodies by part ID."""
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
        self, document_id: str, workspace_id: str, element_id: str
    ) -> List[Body]:
        """Get every body in a Part Studio."""
        response = await self.client.get(
            f"/api/v10/partstudios/d/{document_id}/w/{workspace_id}/e/{element_id}/tessellatedfaces"
        )
        return list(parse_bodies(response).values())

    async def get_assembly_bodies(
        self, document_id: str, definition: Dict[str, Any], show_all_parts: bool
    ) -> Tuple[List[Body], int]:
        """Get every part in an assembly, placed where the assembly has it.

        Returns:
            The bodies, and how many parts were left out because their geometry couldn't be read
        """
        root = definition.get("rootAssembly") or {}
        assemblies = [root, *(definition.get("subAssemblies") or [])]
        instances = {
            instance["id"]: instance
            for assembly in assemblies
            for instance in assembly.get("instances") or []
        }
        occurrences = root.get("occurrences") or []
        hidden = {tuple(item["path"]) for item in occurrences if item.get("hidden")}

        parts = []
        for item in occurrences:
            path = tuple(item["path"])
            instance = instances.get(path[-1]) or {}
            if instance.get("type") != "Part" or instance.get("suppressed"):
                continue
            if not show_all_parts and any(path[:i] in hidden for i in range(1, len(path) + 1)):
                continue
            source = self._source(document_id, instance)
            parts.append((source, instance["partId"], item["transform"]))

        # Copies share a source, so fetch each source once, for just the parts used.
        needed: Dict[Tuple[str, str, str], List[str]] = {}
        for source, part_id, _ in parts:
            ids = needed.setdefault(source, [])
            if part_id not in ids:
                ids.append(part_id)
        responses = await asyncio.gather(
            *(self._get_source(source, ids) for source, ids in needed.items()),
            return_exceptions=True,
        )
        errors = [r for r in responses if isinstance(r, BaseException)]
        if errors and len(errors) == len(responses):
            raise errors[0]
        fetched = {
            source: {} if isinstance(response, BaseException) else response
            for source, response in zip(needed, responses)
        }

        bodies = [
            _place(fetched[source][part_id], transform)
            for source, part_id, transform in parts
            if part_id in fetched[source]
        ]
        return bodies, len(parts) - len(bodies)

    @staticmethod
    def _source(document_id: str, instance: Dict[str, Any]) -> Tuple[str, str, str]:
        """Path, configuration and linking document for an instance's Part Studio."""
        source_document = instance.get("documentId") or document_id
        if instance.get("documentVersion"):
            state = f"v/{instance['documentVersion']}"
        else:
            state = f"m/{instance['documentMicroversion']}"
        path = f"/api/v10/partstudios/d/{source_document}/{state}/e/{instance['elementId']}"
        configuration = instance.get("fullConfiguration") or instance.get("configuration") or ""
        if configuration == "default":
            configuration = ""
        link = document_id if source_document != document_id else ""
        return path, configuration, link

    async def _get_source(
        self, source: Tuple[str, str, str], part_ids: List[str]
    ) -> Dict[str, Body]:
        path, configuration, link = source
        params: Dict[str, Any] = {"partId": part_ids}
        if configuration:
            params["configuration"] = configuration
        if link:
            params["linkDocumentId"] = link
        return parse_bodies(await self.client.get(f"{path}/tessellatedfaces", params=params))
