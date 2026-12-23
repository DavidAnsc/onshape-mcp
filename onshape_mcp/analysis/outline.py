"""Compact, readable outlines of feature lists and assemblies.

The raw API responses are far too long to plan a tidy-up from. These keep only what is
needed to choose good names and groups: names, IDs, key dimensions and what refers to what.
"""

import re
from typing import Any, Dict, Iterator, List

from .attention import assembly_attention, feature_attention


def _walk(value: Any) -> Iterator[Dict[str, Any]]:
    """Yield every dict nested anywhere inside value."""
    if isinstance(value, dict):
        yield value
        for child in value.values():
            yield from _walk(child)
    elif isinstance(value, list):
        for child in value:
            yield from _walk(child)


def _state(feature_list: Dict[str, Any], feature: Dict[str, Any]) -> str:
    flags = []
    status = (
        feature_list.get("featureStates", {})
        .get(feature.get("featureId"), {})
        .get("featureStatus", "OK")
    )
    if status != "OK":
        flags.append(status)
    if feature.get("suppressed"):
        flags.append("suppressed")
    return f" [{', '.join(flags)}]" if flags else ""


def referenced_features(feature: Dict[str, Any], names: Dict[str, str]) -> List[str]:
    """Names of the other features this one points at, such as an extrude's sketch."""
    found: Dict[str, None] = {}
    for node in _walk(feature.get("parameters", [])):
        text = f"{node.get('featureId', '')} {node.get('queryString', '')}"
        for feature_id, name in names.items():
            if feature_id != feature.get("featureId") and feature_id in text:
                found[name] = None
    return list(found)


# Dimensions that only matter when the option in front of them is switched on.
_OPTIONAL_DIMENSIONS = {
    "hasDraft": ("draftAngle",),
    "hasOffset": ("offsetDistance",),
    "startOffset": ("startOffsetDistance",),
    "hasSecondDirection": (
        "secondDirectionDepth",
        "secondDirectionOffsetDistance",
        "secondDirectionDraftAngle",
    ),
}
_NOISE = re.compile(r"Tolerance|Computed|Signature|tapClearance", re.IGNORECASE)


def _settings(feature: Dict[str, Any]) -> List[str]:
    """The dimensions worth showing, as "parameterId=expression".

    Onshape returns every parameter a feature could have, including unused options,
    tolerances and superseded versions (holeDiameter, holeDiameterV2, holeDiameterV3).
    """
    parameters = {p.get("parameterId", ""): p for p in feature.get("parameters", [])}
    hidden = set()
    for option, dimensions in _OPTIONAL_DIMENSIONS.items():
        if option in parameters and parameters[option].get("value") is False:
            hidden.update(dimensions)
    if parameters.get("bodyType", {}).get("value") == "SOLID":
        hidden.update(("thickness", "thickness1", "thickness2"))
    for parameter_id in parameters:
        base = re.sub(r"V3$", "", parameter_id)
        if base != parameter_id:
            hidden.update((base, f"{base}V2"))

    settings = []
    for parameter_id, parameter in parameters.items():
        if parameter_id in hidden or _NOISE.search(parameter_id):
            continue
        if parameter_id == "operationType":
            settings.append(f"operationType={parameter.get('value')}")
        elif parameter.get("btType", "").startswith("BTMParameterQuantity-"):
            if parameter.get("expression"):
                settings.append(f"{parameter_id}={parameter['expression']}")
    return settings


def format_feature_outline(feature_list: Dict[str, Any], made: Dict[str, str] | None = None) -> str:
    """Format a Part Studio's features, one per line, in tree order.

    Args:
        feature_list: The Part Studio's get_features response
        made: What each feature made in the finished model, by feature ID
    """
    features = feature_list.get("features", [])
    names = {f["featureId"]: f.get("name", "") for f in features if f.get("featureId")}
    lines = [f"Features ({len(features)}), in tree order:"]
    for index, feature in enumerate(features, 1):
        line = (
            f"{index}. {feature.get('name')} ({feature.get('featureType')}) "
            f"ID: {feature.get('featureId')}{_state(feature_list, feature)}"
        )
        settings = _settings(feature)
        if settings:
            line += f"\n   {', '.join(settings)}"
        uses = referenced_features(feature, names)
        if uses:
            line += f"\n   uses: {', '.join(uses)}"
        if made and made.get(feature.get("featureId", "")):
            line += f"\n   made: {made[feature['featureId']]}"
        lines.append(line)
    return "\n".join([*lines, *feature_attention(feature_list)])


def _instances_of(
    feature: Dict[str, Any], mated: Dict[str, List[List[str]]], names: Dict[str, str]
) -> List[str]:
    """Top-level instance names a mate, connector or group touches."""
    paths = mated.get(feature.get("featureId", "")) or [
        node["path"]
        for node in _walk([feature.get("parameters", []), feature.get("subFeatures", [])])
        if isinstance(node.get("path"), list)
    ]
    return list(dict.fromkeys(names.get(path[0], path[0]) for path in paths if path))


def format_assembly_outline(definition: Dict[str, Any], feature_list: Dict[str, Any]) -> str:
    """Format an assembly's instances and its mates and groups.

    Copies of the same part are listed together, with standard hardware kept apart
    from the user's own parts.

    Args:
        definition: Assembly definition fetched with includeMateFeatures, which is the
            only response that says which parts a mate connects
        feature_list: The assembly's get_features response
    """
    root = definition.get("rootAssembly", {})
    instances = root.get("instances", [])
    names = {i["id"]: i.get("name", i["id"]) for i in instances}
    features = feature_list.get("features", [])
    mated = {
        f["id"]: [
            entity.get("matedOccurrence", [])
            for entity in f.get("featureData", {}).get("matedEntities", [])
        ]
        for f in root.get("features", [])
    }

    membership: Dict[str, List[str]] = {}
    for feature in features:
        if feature.get("btType") == "BTMMateGroup-65":
            for member in _instances_of(feature, mated, names):
                membership.setdefault(member, []).append(feature.get("name", ""))

    sections: Dict[str, Dict[str, List[str]]] = {"Parts and subassemblies": {}, "Hardware": {}}
    for instance in instances:
        name = names[instance["id"]]
        entry = f"   {name} ID: {instance['id']}"
        if instance.get("suppressed"):
            entry += " [suppressed]"
        if name in membership:
            entry += f" | group: {', '.join(membership[name])}"
        section = "Hardware" if instance.get("isStandardContent") else "Parts and subassemblies"
        base = re.sub(r" <\d+>$", "", name)
        sections[section].setdefault(base, []).append(entry)

    lines = [f"Instances ({len(instances)}):"]
    for title, parts in sections.items():
        if parts:
            lines.append(f"\n{title}:")
            for base, entries in parts.items():
                lines.append(f"- {base} x{len(entries)}")
                lines.extend(entries)

    lines.append(f"\nMates, connectors and groups ({len(features)}):")
    for index, feature in enumerate(features, 1):
        kind = feature.get("featureType", "")
        for parameter in feature.get("parameters", []):
            if parameter.get("parameterId") == "mateType":
                kind = f"{parameter.get('value')} mate"
        line = (
            f"{index}. {feature.get('name')} ({kind}) "
            f"ID: {feature.get('featureId')}{_state(feature_list, feature)}"
        )
        touched = _instances_of(feature, mated, names)
        if touched:
            line += f"\n   between: {', '.join(touched)}"
        lines.append(line)
    return "\n".join([*lines, *assembly_attention(feature_list, instances, membership)])
