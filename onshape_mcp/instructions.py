"""Guidance that the server sends to every agent that connects to it."""

INSTRUCTIONS = """\
Onshape CAD tools. Inputs and outputs are in inches and degrees unless they say otherwise.

Renaming and grouping an existing model:
1. Outline it: get_part_outline and get_feature_outline for a Part Studio, get_assembly_outline \
for an assembly. Each ends with what needs attention.
2. Look closer at anything still unclear: capture_highlighted_screenshot for several parts or \
features at once, explain_feature for one feature. Don't guess a name from a default name.
3. Check the changes with checkOnly, then show the user the old and new names or groups before \
applying them, unless they already told you to go ahead.
4. Apply them in one call: apply_renames for a Part Studio, apply_assembly_changes for groups \
and mates in an assembly. Both check the result and undo it if something breaks. For assembly \
groups and mate connectors, use rename_features.
5. Read the result. If it says anything was not undone or not checked, tell the user.

Names, unless the user prefers another convention:
- Say what it does or is, not how it was made: "Lid – screw holes", not "Extrude 7".
- Put the part first, so that related features read as a set: "Lid – body", "Lid – screw holes".
- Use sentence case, and leave out dimensions, which go out of date.
- Keep names the user chose. Only replace default, duplicate or misleading ones.

Limits:
- A group in an assembly locks its members together. Never group parts that move against each \
other.
- Feature folders and instance folders can't be created. Use name prefixes instead.
- Most mates and all variables can't be renamed.
- Onshape limits the number of requests. Prefer one batch call to many small ones, and don't \
repeat outlines you already have. If the limit is reached, stop and tell the user.
"""
