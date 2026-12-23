"""Work out which instances an assembly's mates and groups hold together."""

from typing import Any, Dict, Iterator, List, Set, Tuple

from .assembly_parts import definition_key

_GROUND = ""


def feature_name(feature: Dict[str, Any]) -> str:
    return (feature.get("featureData") or {}).get("name") or feature.get("id", "")


def connected_instances(feature: Dict[str, Any]) -> List[str]:
    """Top-level instance IDs a mate or group in an assembly definition connects."""
    data = feature.get("featureData") or {}
    paths = [entity.get("matedOccurrence") for entity in data.get("matedEntities") or []]
    paths += [entity.get("occurrence") for entity in data.get("occurrences") or []]
    return list(dict.fromkeys(path[0] for path in paths if path))


def _active(definition: Dict[str, Any]) -> List[Dict[str, Any]]:
    root = definition.get("rootAssembly") or {}
    return [f for f in root.get("features") or [] if not f.get("suppressed")]


def _mates_inside(
    definition: Dict[str, Any], instance: Dict[str, Any], name: str
) -> Iterator[Tuple[str, str]]:
    """Subassembly name and mate name for every mate inside an instance, at any depth."""
    if instance.get("type") != "Assembly":
        return
    for assembly in definition.get("subAssemblies") or []:
        if definition_key(assembly) != definition_key(instance):
            continue
        for feature in assembly.get("features") or []:
            if feature.get("featureType") == "mate" and not feature.get("suppressed"):
                yield name, feature_name(feature)
        for child in assembly.get("instances") or []:
            yield from _mates_inside(definition, child, f"{name} / {child.get('name')}")
        return


def related_features(
    definition: Dict[str, Any], instance_ids: List[str], ignore: Set[str]
) -> List[str]:
    """Describe the mates and groups that hold any of these instances.

    Args:
        definition: Assembly definition fetched with includeMateFeatures
        instance_ids: Top-level instances to look for
        ignore: IDs of features to leave out
    """
    instances = {i["id"]: i for i in definition["rootAssembly"].get("instances") or []}
    lines = []
    for feature in _active(definition):
        connected = connected_instances(feature)
        if feature.get("id") in ignore or not set(connected) & set(instance_ids):
            continue
        names = ", ".join(instances.get(i, {}).get("name", i) for i in connected)
        kind = "group" if feature.get("featureType") == "mateGroup" else _kind(feature)
        lines.append(f"{feature_name(feature)} ({kind}): {names}")
    for instance_id in instance_ids:
        instance = instances.get(instance_id, {})
        for place, mate in _mates_inside(definition, instance, instance.get("name", "")):
            lines.append(f"{mate} (mate inside {place})")
    return lines


def _kind(feature: Dict[str, Any]) -> str:
    mate_type = (feature.get("featureData") or {}).get("mateType")
    return f"{mate_type} mate" if mate_type else feature.get("featureType", "")


def group_warnings(
    definition: Dict[str, Any], name: str, instance_ids: List[str], deleted: Set[str]
) -> List[str]:
    """Predict what might clash with a new group."""
    instances = {i["id"]: i for i in definition["rootAssembly"].get("instances") or []}
    warnings = []
    for feature in _active(definition):
        shared = set(connected_instances(feature)) & set(instance_ids)
        if feature.get("id") in deleted or not shared:
            continue
        if feature.get("featureType") == "mateGroup":
            names = ", ".join(instances[i].get("name", i) for i in instance_ids if i in shared)
            warnings.append(f"{name}: {names} already in group '{feature_name(feature)}'")
        elif feature.get("featureType") == "mate" and len(shared) > 1:
            warnings.append(
                f"{name}: contains both ends of the {_kind(feature)} '{feature_name(feature)}'. "
                "Onshape usually gives the group an error unless that mate is deleted too"
            )
    for instance_id in instance_ids:
        instance = instances[instance_id]
        inside = list(_mates_inside(definition, instance, instance.get("name", "")))
        if inside:
            mates = ", ".join(mate for _, mate in inside[:5]) + (", ..." if inside[5:] else "")
            warnings.append(
                f"{name}: {instance.get('name')} has {len(inside)} mate(s) inside it ({mates}), "
                "which a group can clash with"
            )
    return warnings


def lost_connections(
    definition: Dict[str, Any], deleted: Set[str], new_groups: List[List[str]]
) -> List[str]:
    """Find instances that deleted mates held together and nothing will afterwards.

    Such parts stay where they are at first, so comparing positions doesn't reveal them.
    """
    root = definition.get("rootAssembly") or {}
    names = {i["id"]: i.get("name", i["id"]) for i in root.get("instances") or []}
    names[_GROUND] = "the fixed parts or origin"
    parent: Dict[str, str] = {}

    def find(item: str) -> str:
        while parent.get(item, item) != item:
            item = parent[item]
        return item

    def members(feature: Dict[str, Any]) -> List[str]:
        connected = connected_instances(feature)
        # A mate with only one instance holds it to the assembly's origin.
        alone = feature.get("featureType") == "mate" and len(connected) == 1
        return [*connected, _GROUND] if alone else connected

    fixed = [
        o["path"][0]
        for o in root.get("occurrences") or []
        if o.get("fixed") and len(o.get("path") or []) == 1
    ]
    active = _active(definition)
    kept = [members(f) for f in active if f.get("id") not in deleted]
    for linked in [[_GROUND, *fixed], *kept, *new_groups]:
        for item in linked[1:]:
            parent[find(item)] = find(linked[0])

    lines = []
    for feature in active:
        linked = members(feature)
        if feature.get("id") in deleted and len({find(item) for item in linked}) > 1:
            joined = " and ".join(names.get(item, item) for item in linked)
            lines.append(f"{joined} (was {feature_name(feature)})")
    return lines
