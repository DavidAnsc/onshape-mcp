"""Renaming, editing and grouping of things that already exist in Onshape."""

import copy
from typing import Any, Dict, List
from urllib.parse import quote

from .client import OnshapeClient

# Onshape's built-in "Name" metadata property. The ID is the same in every document.
NAME_PROPERTY_ID = "57f3fb8efa3416c06701d60d"

_ELEMENT_PATHS = {"PARTSTUDIO": "partstudios", "ASSEMBLY": "assemblies"}


class OrganizeManager:
    """Manager for tidying up existing Part Studios and Assemblies."""

    def __init__(self, client: OnshapeClient):
        """Initialize the Organize manager.

        Args:
            client: Onshape API client
        """
        self.client = client

    @staticmethod
    def _features_path(
        document_id: str, workspace_id: str, element_id: str, element_type: str
    ) -> str:
        kind = _ELEMENT_PATHS[element_type]
        return f"/api/v9/{kind}/d/{document_id}/w/{workspace_id}/e/{element_id}/features"

    async def get_features(
        self, document_id: str, workspace_id: str, element_id: str, element_type: str
    ) -> Dict[str, Any]:
        """Get the raw feature list of a Part Studio or Assembly."""
        return await self.client.get(
            self._features_path(document_id, workspace_id, element_id, element_type)
        )

    async def update_feature(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        element_type: str,
        feature: Dict[str, Any],
        feature_list: Dict[str, Any],
    ) -> str:
        """Replace one feature with an edited copy of itself.

        Args:
            feature: The complete feature definition, including its featureId
            feature_list: The get_features response the definition was read from.
                Its microversion tells Onshape how to interpret geometry IDs.

        Returns:
            The feature's status after the update (e.g. "OK" or "ERROR")

        Raises:
            ValueError: If Onshape would break the feature by saving it back
        """
        # Onshape gives a mate's built-in connectors new IDs on every write, but leaves the
        # mate pointing at the old ones, so even an unchanged mate comes back broken.
        if feature.get("mateConnectors"):
            raise ValueError(
                "left alone, because Onshape's API breaks this kind of mate when it is changed; "
                "change it in Onshape itself"
            )
        path = self._features_path(document_id, workspace_id, element_id, element_type)
        call: Dict[str, Any] = {"btType": "BTFeatureDefinitionCall-1406", "feature": feature}
        for key in ("serializationVersion", "sourceMicroversion", "libraryVersion"):
            if key in feature_list:
                call[key] = feature_list[key]
        response = await self.client.post(
            f"{path}/featureid/{quote(feature['featureId'], safe='')}", data=call
        )
        return (response.get("featureState") or {}).get("featureStatus", "UNKNOWN")

    async def create_group(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        name: str,
        instance_ids: List[str],
    ) -> Dict[str, Any]:
        """Create a named group (mateGroup feature) of top-level assembly instances.

        Returns:
            API response containing the new feature and its state
        """
        feature = {
            "btType": "BTMMateGroup-65",
            "featureType": "mateGroup",
            "name": name,
            "suppressed": False,
            "parameters": [
                {
                    "btType": "BTMParameterQueryWithOccurrenceList-67",
                    "parameterId": "occurrencesQuery",
                    "queries": [_occurrence_query(i) for i in instance_ids],
                }
            ],
        }
        path = self._features_path(document_id, workspace_id, element_id, "ASSEMBLY")
        return await self.client.post(
            path, data={"btType": "BTFeatureDefinitionCall-1406", "feature": feature}
        )

    async def rename_document(self, document_id: str, name: str) -> None:
        """Rename a document."""
        await self.client.post(f"/api/v10/documents/{document_id}", data={"name": name})

    async def rename_element(
        self,
        document_id: str,
        workspace_id: str,
        element_id: str,
        name: str,
        part_id: str | None = None,
    ) -> None:
        """Rename a tab, or a part inside a Part Studio when part_id is given.

        Raises:
            RuntimeError: If Onshape accepts the request but rejects the new name
        """
        path = f"/api/v9/metadata/d/{document_id}/w/{workspace_id}/e/{element_id}"
        if part_id:
            path += f"/p/{quote(part_id, safe='')}"
        response = await self.client.post(
            path, data={"properties": [{"propertyId": NAME_PROPERTY_ID, "value": name}]}
        )
        for prop in response.get("properties", []):
            if prop.get("status", "SUCCEEDED") != "SUCCEEDED":
                raise RuntimeError(prop.get("errorMessage") or "Onshape rejected the new name")


def _occurrence_query(instance_id: str) -> Dict[str, Any]:
    return {"btType": "BTMIndividualOccurrenceQuery-626", "path": [instance_id]}


def find_feature(feature_list: Dict[str, Any], feature_id: str) -> Dict[str, Any]:
    """Return a copy of a feature from a get_features response, safe to edit.

    Raises:
        ValueError: If there is no feature with that ID
    """
    for feature in feature_list.get("features", []):
        if feature.get("featureId") == feature_id:
            return copy.deepcopy(feature)
    raise ValueError(f"no feature with ID {feature_id}")


def group_members(group: Dict[str, Any]) -> List[List[str]]:
    """Return the occurrence paths in a mateGroup feature."""
    return [q["path"] for q in _group_queries(group) if q.get("path")]


def change_group_members(group: Dict[str, Any], add: List[str], remove: List[str]) -> None:
    """Add and remove top-level instances in a mateGroup feature, in place.

    Raises:
        ValueError: If the feature is not a group, an instance to remove is not in it,
            or the change would leave it empty
    """
    if group.get("btType") != "BTMMateGroup-65":
        raise ValueError(f"'{group.get('name')}' is not a group")
    queries = _group_queries(group)
    present = {q["path"][0] for q in queries if len(q.get("path") or []) == 1}
    missing = [i for i in remove if i not in present]
    if missing:
        raise ValueError(f"not in the group: {', '.join(missing)}")
    kept = [q for q in queries if not (len(q.get("path") or []) == 1 and q["path"][0] in remove)]
    kept += [_occurrence_query(i) for i in dict.fromkeys(add) if i not in present]
    if not kept:
        raise ValueError("a group cannot be empty; use delete_feature to remove it")
    queries[:] = kept


def _group_queries(group: Dict[str, Any]) -> List[Dict[str, Any]]:
    for parameter in group.get("parameters", []):
        if parameter.get("parameterId") == "occurrencesQuery":
            return parameter.setdefault("queries", [])
    return []


def set_parameters(feature: Dict[str, Any], changes: Dict[str, Any]) -> List[str]:
    """Change quantity, enum, boolean and text parameters of a feature, in place.

    Args:
        feature: Feature definition to edit
        changes: New values keyed by parameterId

    Returns:
        One "parameterId: old -> new" line per change

    Raises:
        ValueError: If a parameter doesn't exist or can't be set to a plain value
    """
    parameters = {p.get("parameterId"): p for p in feature.get("parameters", [])}
    lines = []
    for parameter_id, value in changes.items():
        parameter = parameters.get(parameter_id)
        if parameter is None:
            raise ValueError(f"'{feature.get('name')}' has no parameter '{parameter_id}'")
        bt_type = parameter.get("btType", "")
        if bt_type.startswith("BTMParameterQuantity-"):
            key, value = "expression", str(value)
        elif bt_type.startswith("BTMParameterBoolean-"):
            if not isinstance(value, bool):
                raise ValueError(f"'{parameter_id}' needs true or false")
            key = "value"
        elif bt_type.startswith(("BTMParameterEnum-", "BTMParameterString-")):
            key, value = "value", str(value)
        else:
            raise ValueError(f"'{parameter_id}' selects geometry and can't be set this way")
        lines.append(f"{parameter_id}: {parameter.get(key)} -> {value}")
        parameter[key] = value
    return lines
