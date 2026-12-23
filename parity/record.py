"""Record what the Python tools send to Onshape and return, for the Rust tests to repeat.

Usage: venv/bin/python parity/record.py   (from the repository root)

Writes parity/cases/TOOL.json. Long values are stored once, in "values", and cases refer to them
by {"$": number}.
"""

from __future__ import annotations

import asyncio
import base64
import copy
import json
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List

import httpx
import mcp.types as types
from loguru import logger

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from fake_onshape import FakeOnshape  # noqa: E402
from scenarios import SCENARIOS, Scenario  # noqa: E402

from onshape_mcp import server  # noqa: E402

CASES = Path(__file__).parent / "cases"
SHORT = 120
# How each request fails in turn: the status, or None if Onshape doesn't answer in time.
FAULTS: Dict[str, Any] = {
    "400": (400, {"message": 'Bad é "request"', "status": 400}, {}),
    "404": (404, None, {}),
    "429": (429, {"message": "Slow down"}, {"Retry-After": "7201"}),
    "500": (500, {"message": "x" * 700}, {}),
    "timeout": None,
}
_sleep = asyncio.sleep


class Recorder:
    """Passes requests to the fake Onshape, and makes one of them fail."""

    def __init__(self, onshape: FakeOnshape, fail_at: int | None, fault: str):
        self.onshape, self.fail_at, self.fault = onshape, fail_at, fault
        self.exchanges: List[Dict[str, Any]] = []

    async def __call__(self, request: httpx.Request) -> httpx.Response:
        exchange: Dict[str, Any] = {
            "method": request.method,
            "path": request.url.raw_path.decode().split("?")[0],
            "query": [list(pair) for pair in request.url.params.multi_items()],
        }
        if request.content:
            exchange["body"] = json.loads(request.content)
        self.exchanges.append(exchange)
        if len(self.exchanges) - 1 == self.fail_at:
            fault = FAULTS[self.fault]
            if fault is None:
                exchange["status"] = 0
                raise httpx.ReadTimeout("", request=request)
            status, body, headers = fault
            response = (
                httpx.Response(status, json=body, headers=headers)
                if body
                else httpx.Response(status)
            )
        else:
            response = self.onshape.handle(request)
        exchange["status"] = response.status_code
        if "Retry-After" in response.headers:
            exchange["retryAfter"] = response.headers["Retry-After"]
        try:
            exchange["json"] = json.loads(response.content)
        except ValueError:
            exchange["base64"] = base64.b64encode(response.content).decode()
        return response


def make_onshape(options: Any) -> FakeOnshape:
    options = dict(options() if callable(options) else options)
    prepare = options.pop("prepare", None)
    onshape = FakeOnshape(**options)
    if prepare:
        prepare(onshape)
    return onshape


async def run(scenario: Scenario, fail_at: int | None = None, fault: str = "") -> Dict[str, Any]:
    recorder = Recorder(make_onshape(scenario.onshape), fail_at, fault)
    server.client._client = httpx.AsyncClient(transport=httpx.MockTransport(recorder))
    with tempfile.TemporaryDirectory() as folder:
        folder = str(Path(folder).resolve())
        for name, text in scenario.existing.items():
            (Path(folder) / name).write_text(text)
        arguments = json.loads(json.dumps(scenario.arguments).replace("{tmp}", folder))
        request = types.CallToolRequest(
            method="tools/call",
            params=types.CallToolRequestParams(name=scenario.tool, arguments=arguments),
        )
        answer = await server.app.request_handlers[types.CallToolRequest](request)
        others = asyncio.all_tasks() - {asyncio.current_task()}
        if others:
            await asyncio.wait(others)
        content = [
            {"image": item.data}
            if item.type == "image"
            else {"text": item.text.replace(folder, "{tmp}")}
            for item in answer.root.content
        ]
        files = {
            str(path.relative_to(folder)): base64.b64encode(path.read_bytes()).decode()
            for path in sorted(Path(folder).rglob("*"))
            if path.is_file()
        }
    name = scenario.name if fail_at is None else f"{scenario.name}, request {fail_at + 1} {fault}"
    case: Dict[str, Any] = {"name": name, "arguments": scenario.arguments}
    if scenario.existing:
        case["existing"] = scenario.existing
    case["exchanges"] = recorder.exchanges
    case["result"] = {"isError": bool(answer.root.isError), "content": content}
    if files:
        case["files"] = files
    return case


class Values:
    """Stores each long value once."""

    def __init__(self) -> None:
        self.values: List[Any] = []
        self.numbers: Dict[str, int] = {}

    def shorten(self, value: Any) -> Any:
        text = json.dumps(value)
        if len(text) < SHORT:
            return value
        if text not in self.numbers:
            self.numbers[text] = len(self.values)
            self.values.append(value)
        return {"$": self.numbers[text]}

    def shorten_case(self, case: Dict[str, Any]) -> Dict[str, Any]:
        case = copy.copy(case)
        for exchange in case["exchanges"]:
            for key in ("body", "json", "base64"):
                if key in exchange:
                    exchange[key] = self.shorten(exchange[key])
        for item in case["result"]["content"]:
            for key in item:
                item[key] = self.shorten(item[key])
        if "files" in case:
            case["files"] = {name: self.shorten(data) for name, data in case["files"].items()}
        return case


async def main() -> None:
    async def no_sleep(delay: float, *_: Any) -> None:
        await _sleep(0)

    asyncio.sleep = no_sleep
    logger.remove()
    by_tool: Dict[str, List[Dict[str, Any]]] = {tool.name: [] for tool in await server.list_tools()}
    for tool, cases in by_tool.items():
        missing = Scenario(tool, "missing arguments", {})
        cases.append(await run(missing))
    for scenario in SCENARIOS:
        case = await run(scenario)
        names = [item["name"] for item in by_tool[scenario.tool]]
        assert scenario.name not in names, (scenario.tool, scenario.name)
        by_tool[scenario.tool].append(case)
        if scenario.faults:
            for index in range(len(case["exchanges"])):
                for fault in FAULTS:
                    by_tool[scenario.tool].append(await run(scenario, index, fault))
    CASES.mkdir(exist_ok=True)
    for tool, cases in by_tool.items():
        values = Values()
        lines = [json.dumps(values.shorten_case(case), ensure_ascii=False) for case in cases]
        shared = ",\n".join(json.dumps(value, ensure_ascii=False) for value in values.values)
        text = '{"values": [\n%s\n], "cases": [\n%s\n]}\n' % (shared, ",\n".join(lines))
        (CASES / f"{tool}.json").write_text(text)
    print(f"{sum(map(len, by_tool.values()))} cases of {len(by_tool)} tools")


if __name__ == "__main__":
    asyncio.run(main())
