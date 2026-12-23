"""Tests for the 'Needs attention' list at the end of the outlines."""

import pytest

from onshape_mcp.analysis.attention import (
    assembly_attention,
    feature_attention,
    part_attention,
)
from onshape_mcp.analysis.outline import format_assembly_outline, format_feature_outline


def features(*items, **states):
    return {
        "features": [
            {"featureId": f"f{i}", "name": name, "featureType": kind, **(extra[0] if extra else {})}
            for i, (name, kind, *extra) in enumerate(items)
        ],
        "featureStates": {key: {"featureStatus": status} for key, status in states.items()},
    }


@pytest.mark.parametrize(
    "name, kind, is_default",
    [
        ("Extrude 7", "extrude", True),
        ("Sketch 12", "newSketch", True),
        ("Linear pattern 1", "linearPattern", True),
        ("Mate connector 1", "mateConnector", True),
        ("Group 2", "mateGroup", True),
        ("Bolt 2", "extrude", False),
        ("Extrude", "extrude", False),
        ("Fastened 1", "mate", False),  # can't be renamed, so not worth pointing out
        ("#featureName", "hole", False),
    ],
)
def test_default_names(name, kind, is_default):
    lines = feature_attention(features((name, kind)))
    assert lines == (["", "Needs attention:", f"- Default names: {name}"] if is_default else [])


def test_other_feature_problems():
    found = features(
        ("Lid", "extrude"),
        ("Lid", "fillet"),
        ("Old", "extrude", {"suppressed": True}),
        ("Fine", "extrude"),
        ("###a = #value", "assignVariable"),
        ("###a = #value", "assignVariable"),
        f1="ERROR",
        f2="ERROR",
        f3="INFO",
    )
    assert format_feature_outline(found).endswith(
        "\n\nNeeds attention:\n- Same name more than once: Lid (x2)\n"
        "- Not working: Lid (ERROR)\n- Suppressed: Old"
    )


def test_parts():
    lines = part_attention(["Part 3", "Lid", "Lid", "Spare Part 3"])
    assert lines[2:] == ["- Default names: Part 3", "- Same name more than once: Lid (x2)"]
    assert part_attention(["Lid"]) == []


def test_ungrouped_hardware():
    def bolt(number, **extra):
        return {"id": f"b{number}", "name": f"M3 <{number}>", "isStandardContent": True, **extra}

    instances = [bolt(1), bolt(2), bolt(3), bolt(4, suppressed=True), {"id": "p", "name": "Lid"}]
    lines = assembly_attention(features(), instances, ["M3 <1>"])
    assert lines[2:] == ["- Hardware not in a group: M3 x2"]

    outline = format_assembly_outline({"rootAssembly": {"instances": instances}}, features())
    assert outline.endswith("- Hardware not in a group: M3 x3")
