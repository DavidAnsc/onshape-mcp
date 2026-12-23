"""Explain why a feature has an error, as far as Onshape makes that possible.

For assemblies Onshape's API only says that something is wrong, so these list what else holds
the same parts. For Part Studios it can sometimes name the error.
"""

from typing import Any, Dict, List, Tuple

from ..analysis.connections import connected_instances, related_features
from ..analysis.outline import referenced_features
from ..api.assemblies import AssemblyManager
from ..api.history import HistoryManager
from .errors import describe_error

_Ids = Tuple[str, str, str]

_LIKELY = "Onshape gives no reason. These also hold the same parts, so one may conflict"


def is_problem(status: str) -> bool:
    return status not in ("OK", "INFO")


async def assembly_reasons(
    ids: _Ids,
    assemblies: AssemblyManager,
    feature_ids: List[str],
    instance_ids: List[str] | None = None,
) -> Dict[str, str]:
    """Say what might conflict with mates or groups that have an error, by feature ID.

    Never raises, because this only adds to a result that is already known.

    Args:
        ids: Document, workspace and assembly element IDs
        assemblies: Assembly manager
        feature_ids: The features with an error
        instance_ids: Top-level instances they hold, if known. Otherwise read from the assembly
    """
    try:
        definition = await assemblies.get_assembly_definition(
            *ids, params={"includeMateFeatures": "true"}
        )
        held = {
            feature.get("id"): connected_instances(feature)
            for feature in definition["rootAssembly"].get("features") or []
        }
        reasons = {}
        for feature_id in feature_ids:
            instances = instance_ids or held.get(feature_id) or []
            related = related_features(definition, instances, {feature_id})
            reasons[feature_id] = (
                f"{_LIKELY}: {'; '.join(related)}"
                if related
                else "Onshape gives no reason, and nothing else holds the same parts"
            )
        return reasons
    except Exception as e:
        return {key: f"Couldn't look for a reason: {describe_error(e)}" for key in feature_ids}


async def part_studio_reason(
    ids: _Ids, history: HistoryManager, feature: Dict[str, Any], feature_list: Dict[str, Any]
) -> str:
    """Say why a Part Studio feature has an error, or what it depends on. Never raises."""
    try:
        error = await history.get_feature_error(*ids, feature["featureId"])
    except Exception as e:
        return f"Couldn't look for a reason: {describe_error(e)}"
    if error:
        return f"Onshape's reason: {error}"
    names = {f["featureId"]: f.get("name", "") for f in feature_list.get("features", [])}
    uses = referenced_features(feature, names)
    return "Onshape gives no reason" + (f". It depends on: {', '.join(uses)}" if uses else "")
