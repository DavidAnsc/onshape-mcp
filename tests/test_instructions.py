"""Tests for the guidance sent to agents."""

import re

import pytest

from onshape_mcp.instructions import INSTRUCTIONS
from onshape_mcp.server import app, list_tools


def test_sent_when_an_agent_connects():
    assert app.create_initialization_options().instructions == INSTRUCTIONS


@pytest.mark.asyncio
async def test_only_mentions_tools_that_exist():
    mentioned = set(re.findall(r"\b[a-z]+(?:_[a-z]+)+\b", INSTRUCTIONS))
    assert len(mentioned) > 5
    assert mentioned <= {tool.name for tool in await list_tools()}
