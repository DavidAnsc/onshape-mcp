"""Check the HTTP server: several sessions at once, and what it refuses.

Usage: python parity/http_sessions.py PROGRAM
"""

import asyncio
import os
import subprocess
import sys

import httpx
from mcp import ClientSession
from mcp.client.streamable_http import streamablehttp_client

PORT = 8002
PATH = "/test-secret/mcp"
URL = f"http://127.0.0.1:{PORT}{PATH}"


def resident(pid: int) -> float:
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)])) / 1024


async def use_session(ready: asyncio.Event, stop: asyncio.Event) -> None:
    async with (
        streamablehttp_client(URL) as (read, write, _),
        ClientSession(read, write) as session,
    ):
        info = await session.initialize()
        assert info.serverInfo.name == "onshape-mcp" and info.instructions
        assert len((await session.list_tools()).tools) == 68
        result = await session.call_tool("list_documents", {"limit": "x"})
        assert result.isError and "Input validation error" in result.content[0].text
        ready.set()
        await stop.wait()


async def main() -> None:
    environment = {**os.environ, "ONSHAPE_MCP_PATH": PATH, "ONSHAPE_MCP_ALLOWED_HOSTS": "a.example"}
    server = subprocess.Popen([sys.argv[1], "--http", "--port", str(PORT)], env=environment)
    try:
        await asyncio.sleep(0.5)
        print(f"idle: {resident(server.pid):.1f} MB")
        stop, tasks = asyncio.Event(), []
        for count in range(1, 11):
            ready = asyncio.Event()
            tasks.append(asyncio.create_task(use_session(ready, stop)))
            waiting = asyncio.create_task(ready.wait())
            await asyncio.wait({waiting, tasks[-1]}, return_when=asyncio.FIRST_COMPLETED)
            if tasks[-1].done():
                tasks[-1].result()
            if count in (1, 3, 10):
                print(f"{count} session(s): {resident(server.pid):.1f} MB")
        stop.set()
        await asyncio.gather(*tasks)
        async with httpx.AsyncClient() as client:
            for url, host in (
                (f"http://127.0.0.1:{PORT}/mcp", None),
                (URL, "evil.example"),
                (URL, "a.example"),
            ):
                headers = {"Accept": "application/json, text/event-stream"}
                if host:
                    headers["Host"] = host
                response = await client.post(url, json={}, headers=headers)
                print(f"POST to {url} as {host or 'localhost'}: {response.status_code}")
    finally:
        server.terminate()
        print(f"stopped with code {server.wait(timeout=10)}")


asyncio.run(main())
