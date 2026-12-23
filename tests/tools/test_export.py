"""Tests for saving a finished export to a file."""

from unittest.mock import AsyncMock, MagicMock, patch

import httpx
import pytest

from onshape_mcp.api.export import ExportManager
from onshape_mcp.server import call_tool

DONE = {"requestState": "DONE", "documentId": "d", "resultExternalDataIds": ["f"]}
ACTIVE = {"requestState": "ACTIVE"}


@pytest.fixture
def run(onshape_client):
    async def _run(path, *statuses, content=b"solid"):
        onshape_client.get = AsyncMock(side_effect=statuses)
        onshape_client.get_bytes = AsyncMock(return_value=content)
        with (
            patch("onshape_mcp.server.export_manager", ExportManager(onshape_client)),
            patch("onshape_mcp.tools.export.asyncio.sleep", AsyncMock()) as sleep,
        ):
            [result] = await call_tool(
                "download_export", {"translationId": "t", "outputPath": str(path)}
            )
        _run.waits = [call.args[0] for call in sleep.call_args_list]
        return result.text

    return _run


@pytest.mark.asyncio
async def test_waits_then_saves(run, onshape_client, tmp_path):
    text = await run(tmp_path / "lid.stl", ACTIVE, ACTIVE, DONE)
    assert text.startswith("Saved ") and "ZIP" not in text
    assert (tmp_path / "lid.stl").read_bytes() == b"solid"
    assert run.waits == [1, 2]
    onshape_client.get_bytes.assert_called_once_with("/api/v6/documents/d/d/externaldata/f")


@pytest.mark.asyncio
async def test_gives_up_but_can_be_repeated(run, tmp_path):
    text = await run(tmp_path / "lid.stl", *[ACTIVE] * 7)
    assert text.startswith("NOT SAVED") and "translationId (t)" in text
    assert not list(tmp_path.iterdir())


@pytest.mark.asyncio
async def test_never_overwrites(run, onshape_client, tmp_path):
    (tmp_path / "lid.stl").write_text("mine")
    assert "already exists" in await run(tmp_path / "lid.stl", DONE)
    assert (tmp_path / "lid.stl").read_text() == "mine"
    onshape_client.get.assert_not_called()


@pytest.mark.asyncio
async def test_several_files_and_archives(run, tmp_path):
    two = {**DONE, "resultExternalDataIds": ["f", "g"]}
    text = await run(tmp_path / "lid.stl", two, content=b"PK\x03\x04...")
    assert (tmp_path / "lid 2.stl").exists()
    assert text.count("ZIP archive") == 2


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "path, status, problem",
    [
        ("lid.stl", DONE, "must be an absolute path"),
        ("{tmp}/none/lid.stl", DONE, "doesn't exist"),
        ("{tmp}/lid.stl", {"requestState": "FAILED", "failureReason": "no parts"}, "no parts"),
        ("{tmp}/lid.stl", {"requestState": "DONE"}, "gave no file"),
    ],
)
async def test_problems(run, tmp_path, path, status, problem):
    text = await run(path.format(tmp=tmp_path), status)
    assert text.startswith("Error in download_export") and problem in text
    assert not list(tmp_path.iterdir())


@pytest.mark.asyncio
async def test_client_returns_bytes(onshape_client):
    response = MagicMock(spec=httpx.Response, content=b"\x00\x01")
    onshape_client._client = AsyncMock()
    onshape_client._client.get.return_value = response
    assert await onshape_client.get_bytes("/api/x") == b"\x00\x01"
    response.raise_for_status.assert_called_once()
