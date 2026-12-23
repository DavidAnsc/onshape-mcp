"""Compare the memory both versions need for a section screenshot of a large made-up model.

Usage: python parity/memory.py [python|rust] TRIANGLES   (run from the repository root)
"""

import asyncio
import base64
import http.server
import json
import math
import os
import re
import subprocess
import sys
import threading
import time

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

ARGUMENTS = {"documentId": "d", "workspaceId": "w", "elementId": "e", "plane": "Right"}
PYTHON = "import sys, onshape_mcp.server as s; s.client.base_url = sys.argv[1]; s.main()"


def sphere(triangles: int) -> bytes:
    steps = int(math.sqrt(triangles / 2))
    faces = []

    def point(i: int, j: int) -> dict[str, float]:
        a, b = 2 * math.pi * i / steps, 0.01 + (math.pi - 0.02) * j / steps
        return {
            "x": 0.05 * math.cos(a) * math.sin(b),
            "y": 0.05 * math.sin(a) * math.sin(b),
            "z": 0.05 * math.cos(b),
        }

    for i in range(steps):
        facets = []
        for j in range(steps):
            a, b, c, d = point(i, j), point(i + 1, j), point(i + 1, j + 1), point(i, j + 1)
            for corners in ((a, c, b), (a, d, c)):
                normal = {axis: sum(p[axis] for p in corners) * 6.6 for axis in "xyz"}
                facets.append({"normal": normal, "vertices": corners})
        faces.append({"id": f"F{i}", "facets": facets})
    return json.dumps({"bodies": [{"id": "P1", "bodyType": "solid", "faces": faces}]}).encode()


def serve(body: bytes) -> str:
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_: object) -> None:
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def resident(pid: int) -> float:
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)])) / 1024


async def main(version: str, triangles: int) -> None:
    url = serve(sphere(triangles))
    # macOS only reports the peak of a finished program, through `time`.
    timing = ["/usr/bin/time", "-l"] if sys.platform == "darwin" else []
    command = {
        "python": [sys.executable, "-c", PYTHON, url],
        "rust": [os.environ.get("ONSHAPE_RUST", "rust/target/release/onshape-mcp")],
    }[version]
    log = open(f"/tmp/onshape-memory-{version}-{triangles}.log", "w+")
    server = StdioServerParameters(
        command=[*timing, *command][0],
        args=[*timing, *command][1:],
        env={**os.environ, "ONSHAPE_BASE_URL": url, "PYTHONDONTWRITEBYTECODE": "1"},
    )
    async with stdio_client(server, errlog=log) as streams, ClientSession(*streams) as session:
        await session.initialize()
        await session.list_tools()
        # Match the program's exact name: other command lines can contain "onshape-mcp" too.
        search = ["-f", "onshape_mcp.server as s"] if version == "python" else ["-x", "onshape-mcp"]
        found = subprocess.run(["pgrep", *search], capture_output=True, text=True).stdout
        pid = min(
            (int(p) for p in found.split() if resident(int(p)) > 3 and int(p) != os.getpid()),
            key=lambda p: -resident(p),
        )
        idle = resident(pid)
        start = time.time()
        result = await session.call_tool("capture_section_screenshot", ARGUMENTS)
        seconds = time.time() - start
        after = resident(pid)
        status = open(f"/proc/{pid}/status").read() if not timing else ""
        for item in result.content:
            if item.type == "image":
                with open(f"/tmp/onshape-memory-{version}-{triangles}.png", "wb") as image:
                    image.write(base64.b64decode(item.data))
            else:
                print(item.text)
    log.seek(0)
    mac = re.search(r"(\d+)\s+maximum resident", log.read())
    linux = re.search(r"VmHWM:\s+(\d+)", status)
    peak = int(mac[1]) / 2**20 if mac else int(linux[1]) / 1024 if linux else float("nan")
    print(
        f"{version}, {triangles} triangles: idle {idle:.0f} MB, peak {peak:.0f} MB, "
        f"after {after:.0f} MB, {seconds:.1f} s"
    )


asyncio.run(main(sys.argv[1], int(sys.argv[2])))
