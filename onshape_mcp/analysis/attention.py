"""Point out what most needs tidying in a Part Studio or assembly."""

import re
from collections import Counter
from typing import Any, Dict, Iterable, List

# Feature types whose default name isn't just the type, written without spaces.
_DEFAULT_NAMES = {
    "newSketch": "sketch",
    "cPlane": "plane",
    "booleanBodies": "boolean",
    "deleteBodies": "deletepart",
    "splitPart": "split",
    "importDerived": "derived",
    "mateGroup": "group",
}


def _is_default(name: str, kind: str) -> bool:
    """Whether a name is the one Onshape gave, such as 'Extrude 7' for an extrude."""
    words = re.fullmatch(r"(.+?) \d+", name)
    if not words:
        return False
    return words[1].replace(" ", "").lower() == _DEFAULT_NAMES.get(kind, kind).lower()


def _section(findings: Dict[str, Iterable[str]]) -> List[str]:
    lines = [f"- {title}: {', '.join(names)}" for title, names in findings.items() if names]
    return ["", "Needs attention:", *lines] if lines else []


def _duplicates(names: Iterable[str]) -> List[str]:
    return [f"{name} (x{count})" for name, count in Counter(names).items() if count > 1]


def _feature_findings(feature_list: Dict[str, Any]) -> Dict[str, List[str]]:
    features = feature_list.get("features", [])
    states = feature_list.get("featureStates") or {}
    # Onshape generates names with '#', and its API can't rename mates.
    renamable = [
        (f.get("name", ""), f.get("featureType", ""))
        for f in features
        if "#" not in f.get("name", "") and f.get("featureType") not in ("assignVariable", "mate")
    ]
    failed = []
    for feature in features:
        status = states.get(feature.get("featureId"), {}).get("featureStatus", "OK")
        if status not in ("OK", "INFO") and not feature.get("suppressed"):
            failed.append(f"{feature.get('name')} ({status})")
    return {
        "Default names": [name for name, kind in renamable if _is_default(name, kind)],
        "Same name more than once": _duplicates(name for name, _ in renamable),
        "Not working": failed,
        "Suppressed": [f.get("name", "") for f in features if f.get("suppressed")],
    }


def feature_attention(feature_list: Dict[str, Any]) -> List[str]:
    """Lines on the features that need tidying, or nothing if none do."""
    return _section(_feature_findings(feature_list))


def part_attention(names: Iterable[str]) -> List[str]:
    """Lines on the part names that need tidying, or nothing if none do."""
    names = list(names)
    return _section(
        {
            "Default names": [name for name in names if _is_default(name, "part")],
            "Same name more than once": _duplicates(names),
        }
    )


def assembly_attention(
    feature_list: Dict[str, Any], instances: List[Dict[str, Any]], grouped: Iterable[str]
) -> List[str]:
    """Lines on what needs tidying in an assembly, or nothing if nothing does.

    Args:
        feature_list: The assembly's get_features response
        instances: The assembly's top-level instances
        grouped: Names of the instances that are in a group
    """
    grouped = set(grouped)
    loose = Counter(
        re.sub(r" <\d+>$", "", i.get("name", i["id"]))
        for i in instances
        if i.get("isStandardContent")
        and not i.get("suppressed")
        and i.get("name", i["id"]) not in grouped
    )
    return _section(
        {
            **_feature_findings(feature_list),
            "Hardware not in a group": [f"{name} x{count}" for name, count in loose.items()],
        }
    )
