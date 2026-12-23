"""Assembly management for Onshape."""

from typing import Any, Dict, List, Sequence
from urllib.parse import quote
from ..analysis.hole_fit import encoded_configuration
from .client import OnshapeClient


class AssemblyManager:
    """Manager for Onshape Assemblies."""

    def __init__(self, client: OnshapeClient):
        """Initialize the Assembly manager.

        Args:
            client: Onshape API client
        """
        self.client = client

    async def get_assembly_definition(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        params: Dict[str, Any] | None = None,
        microversion_id: str | None = None,
    ) -> Dict[str, Any]:
        """Get the definition of an assembly.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            params: Optional query parameters (e.g. includeMateFeatures)
            microversion_id: Past state to read, instead of the workspace as it is now

        Returns:
            Assembly definition data
        """
        state = f"m/{microversion_id}" if microversion_id else f"w/{workspace_id}"
        path = f"/api/v9/assemblies/d/{document_id}/{state}/e/{element_id}"
        return await self.client.get(path, params=params)

    async def create_assembly(
        self, document_id: str, workspace_id: str, name: str
    ) -> Dict[str, Any]:
        """Create a new Assembly in a document.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            name: Name for the new Assembly

        Returns:
            API response with new Assembly info
        """
        path = f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}"
        data = {"name": name}
        return await self.client.post(path, data=data)

    async def add_instance(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        part_studio_element_id: str,
        part_id: str | None = None,
        is_assembly: bool = False,
    ) -> Dict[str, Any]:
        """Add an instance to an assembly.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            part_studio_element_id: Element ID of the Part Studio or Assembly to insert
            part_id: Part ID to insert (None for whole Part Studio)
            is_assembly: Whether the instance is an assembly

        Returns:
            API response
        """
        path = f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}/instances"
        if is_assembly:
            data: Dict[str, Any] = {
                "documentId": document_id,
                "elementId": part_studio_element_id,
                "isAssembly": True,
            }
        else:
            data = {
                "documentId": document_id,
                "elementId": part_studio_element_id,
                "partId": part_id,
                "isAssembly": False,
                "isWholePartStudio": part_id is None,
            }
        return await self.client.post(path, data=data)

    async def insert_copies(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        instance: Dict[str, Any],
        transforms: List[List[float]],
    ) -> Dict[str, Any]:
        """Insert more instances of the part that an instance shows, as one history entry.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            instance: Part instance from the assembly definition. Its part may come from
                another document, such as Onshape's standard hardware
            transforms: Where to put each copy: 16-element row-major matrices, in meters

        Returns:
            API response

        Raises:
            ValueError: If the part is in another document that Onshape gives no version of
        """
        source = instance.get("documentId") or document_id
        part: Dict[str, Any] = {
            "documentId": source,
            "elementId": instance["elementId"],
            "partId": instance["partId"],
            "isAssembly": False,
            "isWholePartStudio": False,
        }
        if instance.get("documentVersion"):
            part["versionId"] = instance["documentVersion"]
        elif source != document_id:
            raise ValueError("the part is in another document, and Onshape gave no version of it")
        configuration = encoded_configuration(instance)
        if configuration:
            part["configuration"] = configuration
        return await self.client.post(
            f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}"
            "/transformedinstances",
            data={"transformGroups": [{"instances": [part], "transform": t} for t in transforms]},
        )

    async def delete_instance(
        self, document_id: str, workspace_id: str, element_id: str, node_id: str
    ) -> Dict[str, Any]:
        """Delete an instance from an assembly.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            node_id: Node ID of the instance to delete

        Returns:
            API response
        """
        path = (
            f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}"
            f"/instance/nodeid/{node_id}"
        )
        return await self.client.delete(path)

    async def modify_instances(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        delete: Sequence[str] = (),
        suppress: Sequence[str] = (),
        unsuppress: Sequence[str] = (),
    ) -> Dict[str, Any]:
        """Delete, suppress and unsuppress top-level instances as one history entry.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            delete: IDs of the instances to delete
            suppress: IDs of the instances to suppress
            unsuppress: IDs of the instances to unsuppress

        Returns:
            API response
        """
        return await self.client.post(
            f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}/modify",
            data={
                "deleteInstances": list(delete),
                "suppressInstances": list(suppress),
                "unsuppressInstances": list(unsuppress),
                "editDescription": "Delete or suppress parts",
            },
        )

    async def transform_occurrences(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        occurrences: List[Dict[str, Any]],
        is_relative: bool = True,
    ) -> Dict[str, Any]:
        """Apply transforms to assembly occurrences.

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            occurrences: List of occurrence transforms, each with "path"
                (list of instance IDs) and "transform" (16-element 4x4 matrix)
            is_relative: If True (default), transform is applied relative to
                current position. If False, transform sets absolute position.

        Returns:
            API response
        """
        path = (
            f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}"
            f"/occurrencetransforms"
        )
        data = {
            "isRelative": is_relative,
            "occurrences": [{"path": occ["path"]} for occ in occurrences],
            "transform": occurrences[0]["transform"],
        }
        return await self.client.post(path, data=data)

    async def add_feature(
        self, document_id: str, workspace_id: str, element_id: str, feature_data: Dict[str, Any]
    ) -> Dict[str, Any]:
        """Add a feature to an assembly (mates, mate connectors, etc.).

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            feature_data: Feature definition JSON

        Returns:
            API response
        """
        path = f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}/features"
        return await self.client.post(path, data=feature_data)

    async def delete_feature(
        self, document_id: str, workspace_id: str, element_id: str, feature_id: str
    ) -> Dict[str, Any]:
        """Delete a feature from an assembly (mates, mate connectors, etc.).

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            feature_id: Feature ID to delete

        Returns:
            API response
        """
        encoded_fid = quote(feature_id, safe="")
        path = (
            f"/api/v9/assemblies/d/{document_id}/w/{workspace_id}/e/{element_id}"
            f"/features/featureid/{encoded_fid}"
        )
        return await self.client.delete(path)

    async def get_features(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        microversion_id: str | None = None,
    ) -> Dict[str, Any]:
        """Get all features from an assembly (mates, mate connectors, etc.).

        Args:
            document_id: Document ID
            workspace_id: Workspace ID
            element_id: Assembly element ID
            microversion_id: Past state to read, instead of the workspace as it is now

        Returns:
            Features data including feature list with states
        """
        state = f"m/{microversion_id}" if microversion_id else f"w/{workspace_id}"
        path = f"/api/v9/assemblies/d/{document_id}/{state}/e/{element_id}/features"
        return await self.client.get(path)
