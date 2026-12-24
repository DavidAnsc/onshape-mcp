# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# Onshape MCP Server

MCP server that exposes Onshape's REST API as CAD modeling tools. There are two versions with the same 68 tools:

- `rust/` is the current one. New work goes here. It has two more tools, for folders.
- `onshape_mcp/` is the Python original. It is **frozen**: a fallback, and the reference for the Rust tests. Upstream changes must be ported to Rust by hand.

## Commands

The virtualenv is `venv/` (not `.venv`); activate it with `source venv/bin/activate`.

```bash
pip install -e ".[dev]"                                 # install with dev dependencies
pytest                                                  # all tests, with coverage
pytest tests/api/test_client.py --no-cov                # one file
pytest tests/test_server.py::TestExtractOffsets --no-cov  # one class (append ::test_name for one test)
ruff check onshape_mcp tests                            # lint, same scope as CI
python -m onshape_mcp.server                            # run over stdio
python -m onshape_mcp.server --sse --port 3000 --reload # run over SSE with auto-reload
```

Credentials come from `ONSHAPE_ACCESS_KEY` / `ONSHAPE_SECRET_KEY`, or a `.env` in the repo root. Tests mock HTTP and need no credentials.

### Rust

Run these in `rust/`:

```bash
cargo test                          # includes the comparison with Python, about 30 s
CASE="mass / normal" cargo test --test replay  # only cases whose name contains this
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo run -- --http --port 3000     # without --http it uses stdio
```

`parity/cases/` holds calls recorded from the Python version: arguments, the requests sent to Onshape, its answers, and the result. `tests/replay.rs` repeats them. After adding to `parity/scenarios.py`, record again with `venv/bin/python parity/record.py` from the repo root.

## Project Conventions

- **PRs target `develop`**, never `main`. `main` is only for releases.
- All tests must pass, and CI fails below 80% coverage.
- Style: `ruff check` and `ruff format --check`.
- `origin` is a fork of `upstream` (`hedless/onshape-mcp`). Fork-specific tools live outside `server.py` so upstream merges stay easy.

## Architecture

`rust/src/` has the same folders and file names as `onshape_mcp/`, except that every tool has a handler in `tools/`, and the schemas are in `rust/tools.json`. The Python layers:

1. **`server.py`** holds the `Tool` schemas (`list_tools`) and one long `if/elif` dispatcher (`call_tool`). The client and managers are module-level singletons, which server tests patch by name.
2. **`builders/`** are pure, chainable classes whose `build()` returns Onshape feature JSON (`btType` dicts). They make no API calls.
3. **`api/`** managers wrap REST endpoints around a shared `OnshapeClient` (`api/client.py`, Basic auth, raises on HTTP errors). Builder output goes to `PartStudioManager.add_feature` or its `AssemblyManager` equivalent.
4. **`analysis/`** computes positions, interference, face coordinate systems and outlines from API responses.

**Adding a tool**: add its schema to `rust/tools.json`, a handler in `rust/src/tools/`, and a branch in `call` in `rust/src/tools/mod.rs`. `tests/replay.rs` fails for a tool without cases, so write some by hand in `parity/cases/<tool>.json`, in the same format as the recorded ones. Handlers return errors as text rather than failing.

**Folders** (`rust/src/browser/`, Rust only): Onshape's API can't make them, so these tools drive its web page through ChromeDriver. Everything that depends on the page is in `browser/folders.rs`, `browser/sign_in.rs` and the scripts next to them. In a Part Studio, Onshape also takes every feature between the first and last selected one.

**Units**: tool inputs and outputs are inches and degrees, while Onshape's transforms and geometry are in meters. Transforms are 16-element row-major matrices.

**Feature JSON pitfalls**:
- Never emit `"libraryRelationType": "NONE"`; Onshape rejects it with a 400. Omit the field.
- Onshape has no queryable origin axis, so revolves and circular patterns first add a construction-line sketch (`_create_axis_edge` in `server.py`, `builders/axis_helper.py`).

## Assembly Workflow (5-Step Methodology)

When building assemblies, follow this order:

1. **Ground a reference part** — First instance is grounded by default. All positions are relative to this part.
2. **Get face IDs** — Use `get_body_details` on the Part Studio. Face IDs are reusable across all instances of the same part.
3. **Create mates in batches** — Do 3-5 at a time, verify between batches with `get_assembly_features` (all OK?) and `get_assembly_positions` (positions correct?).
4. **Verify positions relative to the reference part** — Always compute `instance_pos - reference_pos` since the reference may not be at origin.
5. **Test motion mates** — Create slider/revolute mates without limits first. Verify direction and animation before adding limits.

See `knowledge_base/assembly_workflow_guide.md` for the full guide and `examples/cabinet_assembly.md` for a worked example.

## Critical Assembly Gotchas

- **Instance order = direction**: For slider/revolute/cylindrical mates, the first instance moves relative to the second. Swap the order to reverse the direction.
- **Limits can break the solver**: API-set limits trigger a full re-solve that may flip parts. Create mates without limits first, add limits in the Onshape UI.
- **Fixed instances can't be moved**: `transform_instance` and `set_instance_position` fail on grounded parts (API 400 error).
- **Absolute positions need reference offset**: If the reference part is at (100, 200, 300), a part at relative (5, 10, 0) needs absolute (105, 210, 300).
- **MC offsets are in local coords**: Flipping the Z-axis changes all axes (right-hand rule), which changes how X/Y offsets map to world space.

## Key File Paths

- `rust/src/tools/mod.rs` — Rust dispatcher for all tools
- `rust/src/browser/mod.rs` — Headless browser: start, memory limit, closing when idle
- `rust/src/pyfmt.rs` — Python-style number and JSON text, so results match
- `onshape_mcp/server.py` — MCP server and most tool definitions
- `onshape_mcp/tools/organize.py` — Outline, rename, edit and grouping tools
- `onshape_mcp/builders/mate.py` — MateConnectorBuilder, MateBuilder
- `onshape_mcp/api/assemblies.py` — Assembly API operations
- `knowledge_base/assembly_workflow_guide.md` — Full assembly methodology
- `knowledge_base/cad/cad_best_practices.md` — CAD design principles
- `examples/cabinet_assembly.md` — Complete cabinet assembly walkthrough
