# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

# Onshape MCP Server

Rust MCP server that exposes Onshape as CAD modeling tools, through its web page by default or its REST API. The crate and tool manifest live in `rust/`.

## Commands

Run these from the repository root:

```bash
make test
make check-all
make test-cov
cargo run --locked --manifest-path rust/Cargo.toml -- --http --port 3000
```

The browser signs in with `ONSHAPE_EMAIL` and `ONSHAPE_PASSWORD`. REST needs `ONSHAPE_API_ENABLED=1`, `ONSHAPE_ACCESS_KEY` and `ONSHAPE_SECRET_KEY`. All can be in a `.env` in the working directory. Tests use mock responses and need no Onshape credentials. See [the testing guide](docs/TESTING.md) for fixture recording and benchmarks.

## Project Conventions

- **PRs target `develop`**. `main` is for releases.
- CI runs Rust formatting, lint, build, and test checks on macOS and Linux, with a line coverage gate on Linux.

## Architecture

The schemas are in `rust/tools.json`, and `rust/src/server.rs` serves them over MCP. Handlers in `rust/src/tools/` use the REST wrappers in `api/`, feature builders in `builders/`, and geometry routines in `analysis/`.

**Adding a tool**: add its schema to `rust/tools.json`, a handler in `rust/src/tools/`, and a branch in `call` in `rust/src/tools/mod.rs`. If it works without REST, also add it to `has_browser_route` there. `tests/replay.rs` fails for a tool without cases, so write some by hand in `parity/cases/<tool>.json`, in the same format as the recorded ones. Handlers return errors as text rather than failing.

**Browser** (`rust/src/browser/`): with REST off, the tools drive Onshape's web page through ChromeDriver. Folders always do, since the API can't make them. Everything that depends on the page is in `rust/src/browser/`: `page.rs` has the shared clicking and typing, and the other files and scripts each cover one list or dialog. In a Part Studio, Onshape also takes every feature between the first and last selected one.

**Measuring** (`rust/src/browser/probe.rs`): the "MCP probe" custom feature in `rust/src/browser/scripts/mcp_tools.fs` prints measurements from its dialog, which is always cancelled. Onshape runs the installed copy, so after changing the script, update it in Onshape and create a new version.

**Modeling** (`rust/src/browser/step.rs`): without REST, the sketch and feature tools and `edit_feature` use the "MCP step" custom feature from the same script. Its dialog takes one map of FeatureScript expressions, written in `rust/src/tools/step.rs`, and is only accepted if the preview worked. A new kind of step needs its values in `shape` there, and a branch in `takeStep` in the script.

**Changing** (`rust/src/browser/edit.rs`, `assembly.rs`, `variables.rs`): without REST, renames, deletes, groups, mates and positions use the page's lists, menus and dialogs. `rust/src/tools/edit.rs` records the tab before a change, compares it afterwards, and undoes it with Onshape's Undo, which only holds this visit's changes because the tab is loaded again first. `rust/src/tools/place.rs` moves an instance with a temporary mate.

**Exporting** (`rust/src/browser/export.rs`): without REST, positions, screenshots and interference come from a glTF export. `rust/src/analysis/exported.rs` turns it into the same assembly definition and meshes that the REST route uses, and `rust/src/tools/model.rs` remembers the last ones by state ID.

**Units**: tool inputs and outputs are inches and degrees, while Onshape's transforms and geometry are in meters. Transforms are 16-element row-major matrices.

**Feature JSON pitfalls**:
- Never emit `"libraryRelationType": "NONE"`; Onshape rejects it with a 400. Omit the field.
- Onshape has no queryable origin axis, so revolves and circular patterns first add a construction-line sketch before creating the feature.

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
- `rust/src/pyfmt.rs` — Number and JSON formatting for compatible tool output
- `knowledge_base/assembly_workflow_guide.md` — Full assembly methodology
- `knowledge_base/cad/cad_best_practices.md` — CAD design principles
- `examples/cabinet_assembly.md` — Complete cabinet assembly walkthrough
