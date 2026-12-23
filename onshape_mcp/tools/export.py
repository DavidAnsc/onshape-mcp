"""Tool for saving a finished export to a file.

Kept out of server.py so that merging changes from the upstream project stays easy.
"""

import asyncio
from pathlib import Path
from typing import Any, Dict, List

from mcp.types import TextContent, Tool

from ..api.export import ExportManager
from .errors import describe_error

# Seconds between checks. Adds up to about a minute, with few requests.
_DELAYS = (1, 2, 4, 8, 15, 30)

EXPORT_TOOLS: List[Tool] = [
    Tool(
        name="download_export",
        description=(
            "Save the file from export_part_studio or export_assembly, e.g. for a 3D printer. "
            "Waits up to a minute for the export to finish; if it needs longer, call this again "
            "with the same translationId. Never overwrites a file. The file is saved on the "
            "computer this server runs on."
        ),
        inputSchema={
            "type": "object",
            "properties": {
                "translationId": {
                    "type": "string",
                    "description": "Translation ID that the export tool returned",
                },
                "outputPath": {
                    "type": "string",
                    "description": (
                        "Absolute path to save to, including the file name, e.g. "
                        "~/Downloads/lid.stl. Its folder must exist"
                    ),
                },
            },
            "required": ["translationId", "outputPath"],
        },
    ),
]

EXPORT_TOOL_NAMES = {tool.name for tool in EXPORT_TOOLS}


async def call_export_tool(
    name: str, arguments: Dict[str, Any], exports: ExportManager
) -> List[TextContent]:
    """Run one of EXPORT_TOOLS, reporting failures as text like the other tools do."""
    try:
        text = await _download(arguments["translationId"], arguments["outputPath"], exports)
    except Exception as e:
        text = f"Error in {name}: {describe_error(e)}"
    return [TextContent(type="text", text=text)]


async def _download(translation_id: str, output: str, exports: ExportManager) -> str:
    path = Path(output).expanduser()
    if not path.is_absolute():
        raise ValueError(f"outputPath must be an absolute path, not {output}")
    if not path.parent.is_dir():
        raise ValueError(f"the folder {path.parent} doesn't exist")
    if path.exists():
        raise ValueError(f"{path} already exists, so nothing was downloaded")

    status = await exports.get_translation_status(translation_id)
    for delay in _DELAYS:
        if status.get("requestState") != "ACTIVE":
            break
        await asyncio.sleep(delay)
        status = await exports.get_translation_status(translation_id)
    state = status.get("requestState")
    if state == "ACTIVE":
        return (
            "NOT SAVED: Onshape is still working on this export. Call download_export again "
            f"later with the same translationId ({translation_id})."
        )
    if state != "DONE":
        raise RuntimeError(f"the export failed: {status.get('failureReason') or state}")
    file_ids = status.get("resultExternalDataIds") or []
    if not file_ids:
        raise RuntimeError("the export finished, but Onshape gave no file to download")

    saved = []
    for number, file_id in enumerate(file_ids, 1):
        target = path if number == 1 else path.with_stem(f"{path.stem} {number}")
        content = await exports.download(status["documentId"], file_id)
        with open(target, "xb") as file:  # fails rather than overwriting
            file.write(content)
        note = ""
        if content[:4] == b"PK\x03\x04" and target.suffix.lower() not in (".zip", ".3mf"):
            note = ". It is a ZIP archive, so rename it to end in .zip and open it"
        saved.append(f"Saved {target} ({len(content) / 1024:.1f} KB){note}")
    return "\n".join(saved)
