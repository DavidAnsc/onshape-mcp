"""Read the mass and center of gravity Onshape calculates."""

from typing import Any, Dict, List

from ..analysis.assembly_parts import PartSource
from .client import OnshapeClient


class MassManager:
    """Manager for mass properties. Masses are in kilograms and lengths in meters."""

    def __init__(self, client: OnshapeClient):
        self.client = client

    async def get_assembly(
        self, document_id: str, workspace_id: str, element_id: str
    ) -> Dict[str, Any]:
        """Get the mass properties of a whole assembly."""
        response = await self.client.get(
            f"/api/v10/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}/massproperties"
        )
        return (response.get("bodies") or {}).get("-all-", response)

    async def get_parts(
        self, source: PartSource, part_ids: List[str] | None = None
    ) -> Dict[str, Dict[str, Any]]:
        """Get the mass properties of each part in a Part Studio by part ID.

        Args:
            source: The Part Studio, which may be a version of another document
            part_ids: Parts to get, if not all of them
        """
        params: Dict[str, Any] = {"massAsGroup": "false"}
        if part_ids:
            params["partId"] = part_ids
        if source.configuration:
            params["configuration"] = source.configuration
        if source.link_document_id:
            params["linkDocumentId"] = source.link_document_id
        response = await self.client.get(
            f"/api/v10/partstudios/d/{source.document_id}/{source.state}/e/{source.element_id}"
            "/massproperties",
            params=params,
        )
        return response.get("bodies") or {}
