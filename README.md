# Onshape MCP Server

Enhanced Model Context Protocol (MCP) server for programmatic CAD modeling with Onshape.

## Features

This MCP server works through Onshape's web page by default, so it doesn't use up the yearly API calls. It can use Onshape's REST API instead if you [turn that on](#install-from-source). It enables:

### Core Capabilities

- **Document Discovery** - Search and list projects, find Part Studios, navigate workspaces
- **Parametric Sketches** - Rectangles, circles, lines, and arcs on standard planes
- **Feature Management** - Extrude, revolve, thicken, fillet, chamfer, boolean, and pattern features
- **Assembly Management** - Create assemblies, add instances, position parts, create mates (fastened, slider, revolute, cylindrical)
- **Assembly Analysis** - Interference checking, position verification, face coordinate systems, body details
- **Variable Tables** - Read and write Onshape variable tables for parametric designs
- **FeatureScript** - Evaluate FeatureScript expressions, get bounding boxes
- **Organizing** - Outline a feature tree or assembly, rename features, parts and tabs, edit existing dimensions, and group instances
- **Section Screenshots** - See inside a Part Studio or Assembly cut by a plane or by a section saved in a named view
- **Export** - Export Part Studios and Assemblies to STL, STEP, PARASOLID, GLTF, OBJ
- **Part Studio Management** - Create and manage Part Studios programmatically

## Installation

### Prerequisites

- macOS or Linux
- Rust 1.88 or newer, Cargo, CMake, and a C++ build toolchain
- Chrome or Chromium, matching ChromeDriver, and an Onshape sign-in
- Onshape API keys, only for REST

### Install from source

```bash
git clone https://github.com/DavidAnsc/onshape-mcp.git
cd onshape-mcp
cargo install --locked --path rust
```

Cargo installs `onshape-mcp` in `~/.cargo/bin` by default. To upgrade, check out the desired release tag, then rerun the install command. To build without installing, run `cargo build --locked --release --manifest-path rust/Cargo.toml` and use `rust/target/release/onshape-mcp`.

The server makes zero API-key calls by default, including when keys are present. To enable REST workflows, set `ONSHAPE_API_ENABLED=1` along with both API keys in the server's environment or `.env` file. This permits key-authenticated calls from tools on that server.

It reads these settings from the environment, or from a `.env` file in the folder it starts in:

| Setting | Meaning |
|---|---|
| `ONSHAPE_API_ENABLED` | `1` to permit REST requests. Defaults to `0` |
| `ONSHAPE_ACCESS_KEY`, `ONSHAPE_SECRET_KEY` | Onshape API keys |
| `ONSHAPE_MCP_PATH` | Path for HTTP, `/mcp` by default. Anyone who knows it can use the server |
| `ONSHAPE_MCP_ALLOWED_HOSTS` | Host names to accept besides localhost, separated by commas |
| `ONSHAPE_EMAIL`, `ONSHAPE_PASSWORD` | Onshape sign-in for browser workflows. Put them in single quotes |
| `CHROMEDRIVER`, `CHROME_BINARY` | Paths of ChromeDriver and Chrome, if they aren't found by themselves |
| `ONSHAPE_BROWSER_PROFILE` | Folder that keeps the browser signed in, `~/.onshape-mcp-browser` by default |
| `ONSHAPE_BROWSER_MAX_MB` | Most memory for the browser, RAM and swap together: 3500 by default, 3900 at most |

HTTP has no sign-in of its own, and sessions close after 15 idle minutes.

#### Browser workflows

Onshape's [terms of use](https://www.onshape.com/en/legal/terms-of-use) don't allow automated access to its web page, so using the browser is at your own risk. A tool never switches to REST by itself.

`find_part_studios` reads names and IDs from the Onshape tab bar when browser sign-in is configured. It uses REST when only the API is configured. It traverses tab folders through the tab strip and reports an error if it cannot verify a complete list. With REST disabled, `get_elements` uses the same traversal for all tabs or one type (Part Studio, Assembly, Variable Studio or Feature Studio). Data-type metadata uses REST.

With REST disabled, `list_documents`, `search_documents`, `get_document` and `get_document_summary` read the lists of documents you own and documents shared with you. Search covers names only, and documents inside folders may be missing. Sorting by creation date, and details such as the owner and description, use REST.

With REST disabled, `get_variables` can read names, expressions, and descriptions from a standalone Variable Studio table. The REST route covers other tab types and tables whose values the browser cannot verify. `get_features` and `get_feature_outline` can read the feature tree, folders, names, types, IDs, and visible states. The REST route adds feature parameters, references, and created geometry. `get_assembly_features` and `get_assembly_outline` read the visible instance and mate tree, with mate types, in browser mode. The REST route adds mate endpoints, hardware details, and group membership. `get_parts` reads part names and IDs when the browser can verify the complete Parts list. The REST route adds body type and state.

With REST disabled, `get_body_details`, `get_bounding_box`, `get_part_outline` and `explain_feature` measure the model with a custom feature. See [Custom features](#custom-features) for its one-time setup. `get_body_details` can also list edges with `includeEdges`. `get_part_outline` leaves out which assemblies use each part. `explain_feature` only describes the faces a feature made that are still in the finished model. `eval_featurescript` always uses REST.

With REST disabled, `export_part_studio` and `export_assembly` use the page's export dialog, and `download_export` saves the file. The server keeps the last five exports until they are saved or it restarts.

With REST disabled, these tools export the tab as glTF and work on that file: `get_assembly`, `get_assembly_positions`, `check_assembly_interference`, `check_hole_fit`, `compare_assembly`, `inspect_assembly_occurrence`, `measure_occurrence_faces` and the `capture_*` tools. The differences from REST are:

- Every call exports again, which can take over a minute for a large assembly. The occurrence tools reuse the last export if they get its `assembly.state` as `assemblyState`.
- Onshape limits how many exports you can make in a short time. After too many, it hides **Export…** from the menus for a while. These tools, the export tools and changes to assemblies then fail until it is back. Changing an assembly takes two or three exports.
- Sizes and gaps come from a fine mesh. Planes and cylinders are recognized in it, so their measurements are close to exact.
- `compare_assembly` can only compare states that this server exported. Call it without `before` first to get one.
- Face IDs from `inspect_assembly_occurrence` only work in the occurrence tools, with the same state. Mates aren't included.
- Named views, versions, configurations and `get_face_coordinate_system` need REST.

`get_folders` and `apply_folders` always use the Onshape page. With REST disabled, `apply_folders` also checks and undoes its changes there.

- The browser signs in by itself, and again whenever Onshape ends the session. If a sign-in fails,
  it isn't tried again until the server restarts, so that the account can't get locked. It can't
  get past a CAPTCHA, two-factor sign-in or an emailed code.
- The password gives full access to the account, unlike API keys. Make sure that only you can read
  the `.env` file (`chmod 600 .env`).
- The browser closes 30 seconds after the last call. If it reaches its memory limit, it is stopped,
  and the tab is put back as it was.
- It won't start if less memory is free than `ONSHAPE_BROWSER_MAX_MB`.

With REST disabled, the sketch and feature tools add steps with the custom feature "MCP step", and `edit_feature` changes them. The differences from REST are:

- New features show up as "MCP step" features, not as Onshape's own sketches and extrudes. You can't drag them or draw in them. To change one by hand, edit the text in its dialog.
- A step is only added if its preview works. If it fails, the model stays as it was.
- Steps remember edges and parts by the feature that made them, their direction and their place among similar ones. They follow changed dimensions. If the number of similar edges changes, the step shows an error instead of picking another edge.
- `edit_feature` only works on these steps. Their values are named like the arguments of the tool that made them, and can use variables, such as `#width / 2`. It says which later features broke, but doesn't undo the change.

With REST disabled, the tools that create documents, tabs, versions and variables, and those that rename, delete, group, insert, move and mate, also work through the page. The differences from REST are:

- Tools that delete, group or change several things at once check the list, the parts' positions or the model's shape afterwards. If something else broke or moved, they undo the change with Onshape's Undo and check that too. A checked change to an assembly takes 30 seconds to 2 minutes.
- The page doesn't show what each mate holds. `checkOnly` can't warn about conflicts or parts that would come loose, and `delete_feature` can't list what uses a feature beforehand.
- A mate adds its two mate connectors as "MCP step" features to the Part Studios that the parts come from, so every instance of those parts has them. The Part Studio must be in the same workspace. The same goes for `create_mate_connector`.
- `transform_instance`, `set_instance_position` and `align_instance_to_face` move a part with a temporary mate, which they delete afterwards. Parts that are mated or grouped to it move along, and are listed.
- `insert_hardware` copies and pastes the fastener, moves each copy into its hole, and groups it with the part.
- `create_document` makes a document with your plan's default visibility. `create_version` can't return the version's ID.
- `get_mass_properties`, `get_face_coordinate_system`, `eval_featurescript` and `edit_feature` in assemblies need REST.

#### Custom features

The measuring tools open the custom feature "MCP probe", read what its preview prints, and cancel it, so nothing is added to your model. The modeling tools and mates add "MCP step". Both need permission to edit the document, and the rollback bar at the end of the feature list. To install them with the account that the server signs in with:

1. In a new Onshape document, create a Feature Studio. Replace its contents with [`mcp_tools.fs`](rust/src/browser/scripts/mcp_tools.fs) and click **Commit**.
2. Create a version of that document.
3. Open any Part Studio, and choose **Add custom features** in the toolbar's custom features menu. Under **Other documents**, paste the document's URL, search, open the result and click **MCP probe** and **MCP step**.

After `mcp_tools.fs` changes, replace the Feature Studio's contents, commit, and create another version. Then right-click **MCP probe** in the custom features menu and choose the update for that document. Steps that are already in a model keep the version they were made with.

## Getting Onshape API Keys

1. Go to [Onshape Developer Portal](https://dev-portal.onshape.com/)
2. Sign in with your Onshape account
3. Create a new API key
4. Copy the Access Key and Secret Key

## Usage

### Running the Server

```bash
onshape-mcp                         # stdio
onshape-mcp --http --port 3000      # Streamable HTTP at http://127.0.0.1:3000/mcp
```

If your old HTTP setup used `--sse` or `MCP_TRANSPORT=sse`, start the Rust server with `--http`. Set the port with `--port` in place of `MCP_PORT`. Change the client transport to Streamable HTTP and point it to `http://127.0.0.1:3000/mcp`, using your configured port and `ONSHAPE_MCP_PATH` if applicable. Existing stdio clients should point their command to the installed binary and remove the old launcher arguments.

### Configuring with Claude Code

In the project where you use Claude Code, set the browser sign-in or explicitly enable REST in Claude Code's environment or the project's `.env` file. Register the installed binary and check the connection.

```bash
claude mcp add --transport stdio onshape -- "$(command -v onshape-mcp)"
claude mcp get onshape
```

For an HTTP server already listening on port 3000, register the `/mcp` URL with `claude mcp add --transport http onshape http://127.0.0.1:3000/mcp`. See the [Claude Code MCP guide](https://code.claude.com/docs/en/mcp) for configuration scopes.

## Available Tools

### Document & Navigation Tools

| Tool | Description |
|------|-------------|
| `list_documents` | List documents with filtering and sorting |
| `search_documents` | Search documents by name or description |
| `get_document` | Get detailed document information |
| `get_document_summary` | Get comprehensive summary with workspaces and elements |
| `find_part_studios` | Find Part Studios with optional name filtering |
| `get_elements` | Get all elements (Part Studios, Assemblies, BOMs) in a workspace |
| `get_parts` | Get all parts from a Part Studio |
| `create_document` | Create a new Onshape document |
| `create_part_studio` | Create a new Part Studio in a document |
| `create_version` | Save a named version of a document, to compare with or return to |

### Assembly Tools

| Tool | Description |
|------|-------------|
| `create_assembly` | Create a new Assembly in a document |
| `add_assembly_instance` | Add a part or sub-assembly instance to an assembly |
| `get_assembly` | Get assembly structure with instances and occurrences |
| `transform_instance` | Apply a relative transform (inches/degrees). Fails on fixed instances. |
| `set_instance_position` | Set absolute position (resets rotation). Fails on fixed instances. |
| `align_instance_to_face` | Align one instance flush against a face of another |
| `create_mate_connector` | Create an explicit mate connector on a face with offsets |
| `create_fastened_mate` | Create a rigid (fastened) mate between two instances |
| `create_slider_mate` | Create a linear motion mate. First instance slides relative to second. |
| `create_revolute_mate` | Create a rotational mate. First instance rotates relative to second. |
| `create_cylindrical_mate` | Create a slide+rotate mate. First instance moves relative to second. |
| `delete_feature` | Delete a feature (mate, mate connector, etc.) from an assembly or Part Studio |
| `insert_hardware` | Copy a correctly placed screw or nut into other holes like the one it is in |

### Assembly Analysis Tools

| Tool | Description |
|------|-------------|
| `get_assembly_positions` | Get positions, rotations, sizes, and bounds of every part, including in subassemblies (in inches) |
| `get_assembly_features` | Get all features with their state (OK/ERROR/SUPPRESSED), and what may clash with failing ones |
| `get_body_details` | Get face IDs, surface types, normals, and origins for all parts |
| `get_face_coordinate_system` | Query the outward-facing coordinate system for a specific face |
| `check_assembly_interference` | Check for overlapping/interfering parts using bounding boxes, or their real shapes with `exact` |
| `check_hole_fit` | Check every screw, bolt and nut against the holes it sits in |
| `get_mass_properties` | Get the mass and center of gravity of an assembly or Part Studio |
| `compare_assembly` | Prove what moved, appeared, disappeared or broke between two moments |
| `apply_assembly_changes` | Create groups, delete mates, and delete or suppress parts in one call, undone automatically if anything moves or breaks |
| `explain_feature` | Explain what a Part Studio feature does: parts changed, amount, place, holes and faces |
| `apply_renames` | Rename features, parts and the tab of a Part Studio in one call, undone automatically if anything breaks |
| `get_folders` | List the folders of a Part Studio or assembly with their members |
| `apply_folders` | Create, rename, fill and unpack folders in one call, undone automatically if anything breaks |
| `get_part_outline` | List parts with size, holes, the features that shaped them and where they are used |
| `capture_highlighted_screenshot` | Show several parts or features in different colors, with a legend |

### Sketch Tools

| Tool | Description |
|------|-------------|
| `create_sketch_rectangle` | Rectangle with optional variable references for width/height |
| `create_sketch_circle` | Circle with center point and radius |
| `create_sketch_line` | Line from start point to end point |
| `create_sketch_arc` | Arc with center, radius, start angle, and end angle |

All sketch tools support `plane` (Front/Top/Right) and `name` parameters. Dimensions are in inches.

### Feature Tools

| Tool | Description |
|------|-------------|
| `create_extrude` | Extrude a sketch with depth, optional variable reference, and operation type |
| `create_thicken` | Thicken a sketch into a solid with optional midplane/opposite direction |
| `create_revolve` | Revolve a sketch around an axis (X/Y/Z) with angle and operation type |
| `create_fillet` | Round edges by edge IDs with radius (supports variable references) |
| `create_chamfer` | Bevel edges by edge IDs with distance (supports variable references) |
| `create_linear_pattern` | Repeat features along an axis (X/Y/Z) with distance and count |
| `create_circular_pattern` | Repeat features around an axis with count and angle spread |
| `create_boolean` | Union, subtract, or intersect bodies by deterministic IDs |

### Variable & Feature Tools

| Tool | Description |
|------|-------------|
| `get_variables` | Get all variables from a Part Studio variable table |
| `set_variable` | Set or update a variable (e.g., `"0.75 in"`) |
| `get_features` | Get all features from a Part Studio |
| `delete_features` | Delete several Part Studio features in one call, undone automatically if anything breaks |

### FeatureScript Tools

| Tool | Description |
|------|-------------|
| `eval_featurescript` | Evaluate a FeatureScript lambda expression (read-only) |
| `get_bounding_box` | Get the tight bounding box of all parts in a Part Studio |

### Export Tools

| Tool | Description |
|------|-------------|
| `export_part_studio` | Export to STL, STEP, PARASOLID, GLTF, or OBJ (optional `partId` filter) |
| `export_assembly` | Export to STL, STEP, or GLTF |
| `download_export` | Save a finished export to a file |

## Architecture

- `rust/src/main.rs` starts the server over stdio or Streamable HTTP.
- `rust/src/server.rs` loads the tool schemas from `rust/tools.json` and handles MCP requests.
- `rust/src/tools/` implements the tool handlers.
- `rust/src/api/` wraps Onshape REST calls. `rust/src/builders/` builds feature JSON, and `rust/src/analysis/` computes model geometry and relationships.
- `rust/src/browser/` drives Chrome to read, measure, export and organize without REST.
- `parity/cases/` holds tool calls and mock Onshape responses for regression testing.

## Examples

### Finding and Working on a Project

Call `search_documents` with `query: "robot arm"` and `limit: 5`. Use the matching document ID in `get_document_summary`. Then use `find_part_studios` to locate a Part Studio in the document's workspace.

### Creating a Parametric Cabinet

Use `set_variable` to define the width, depth, height, and wall thickness in the Variable Studio. Create a side panel with `create_sketch_rectangle` using those dimensions, then pass the resulting sketch ID to `create_extrude`.

## Development

```bash
make test
make check-all
make test-cov
```

See the [testing guide](docs/TESTING.md) for coverage, fixture recording, and memory benchmarks.

## Documentation

### Getting Started
- **[docs/QUICK_START.md](docs/QUICK_START.md)** - Quick start guide for Claude Code users
- **[docs/DEV_SETUP.md](docs/DEV_SETUP.md)** - Development environment setup and credential launcher

### Development & Testing
- **[docs/TESTING.md](docs/TESTING.md)** - Testing guide and best practices
- **[docs/FEATURE_SUMMARY.md](docs/FEATURE_SUMMARY.md)** - Implementation details and statistics

### API & Implementation
- **[docs/ONSHAPE_API_IMPROVEMENTS.md](docs/ONSHAPE_API_IMPROVEMENTS.md)** - API format fixes and BTMSketch-151 implementation
- **[docs/SKETCH_PLANE_REFERENCE_GUIDE.md](docs/SKETCH_PLANE_REFERENCE_GUIDE.md)** - Advanced: Geometry-referenced sketch planes
- **[docs/NEXT_STEPS_GEOMETRY_REFERENCES.md](docs/NEXT_STEPS_GEOMETRY_REFERENCES.md)** - Roadmap for geometry reference implementation
- **[docs/DOCUMENT_DISCOVERY.md](docs/DOCUMENT_DISCOVERY.md)** - Complete guide to document discovery features
- **[docs/PARTS_ASSEMBLY_TOOLS.md](docs/PARTS_ASSEMBLY_TOOLS.md)** - Parts and assembly tool documentation

### Project Analysis & Research
- **[docs/CARPENTRY_PRINCIPLES_FOR_CAD.md](docs/CARPENTRY_PRINCIPLES_FOR_CAD.md)** - How to think like a carpenter in CAD
- **[docs/LEARNING_SUMMARY.md](docs/LEARNING_SUMMARY.md)** - Summary of side panel analysis and learnings
- **[docs/DISPLAY_CABINETS_ANALYSIS_SUMMARY.md](docs/DISPLAY_CABINETS_ANALYSIS_SUMMARY.md)** - Analysis of display cabinets project
- **[docs/AGENT_CREATION_GUIDE.md](docs/AGENT_CREATION_GUIDE.md)** - Guide for creating CAD agents
- **[docs/CREATING_CAD_EXPERT_AGENT.md](docs/CREATING_CAD_EXPERT_AGENT.md)** - Creating specialized CAD expert agents

### Knowledge Base & Examples

- **[knowledge_base/assembly_workflow_guide.md](knowledge_base/assembly_workflow_guide.md)** - Comprehensive assembly methodology (positioning, mates, solver behavior)
- **[examples/cabinet_assembly.md](examples/cabinet_assembly.md)** - Complete worked example: cabinet with sliding drawers
- **[knowledge_base/](knowledge_base/)** - Onshape feature examples and research

## Roadmap

### Current Status

- Document discovery and navigation (10 tools)
- Sketch creation with rectangles, circles, lines, and arcs
- Feature tools: extrude, revolve, thicken, fillet, chamfer, boolean, patterns
- Full assembly management: fastened, slider, revolute, and cylindrical mates with face-based mate connectors
- Assembly analysis: interference checking, position verification, face coordinate systems
- Variable table management
- FeatureScript evaluation and bounding box queries
- Export to STL, STEP, PARASOLID, GLTF, OBJ
- 2,694 replay cases, plus Rust unit and MCP protocol tests
- Live-tested on multi-part assemblies (25-instance cabinet with 66 features)

### In Research

- **Geometry-referenced sketch planes** - Create sketches on faces from existing features (see [docs/SKETCH_PLANE_REFERENCE_GUIDE.md](docs/SKETCH_PLANE_REFERENCE_GUIDE.md))
- Query API investigation - How to programmatically reference geometry
- Entity ID mapping - Understanding Onshape's internal ID system

### Near-Term Priorities

- [ ] Implement `create_sketch_on_geometry()` for carpentry-correct cabinet assembly
- [ ] Sketch constraints (coincident, parallel, tangent, etc.)
- [ ] Pocket cuts and profiles for joinery (dados, rabbets)

### Long-Term Goals

- [ ] Drawing creation
- [ ] Bill of Materials (BOM) generation
- [ ] Advanced constraints and relations
- [ ] Configuration parameter support

### Woodworking-Specific Features

- [ ] Joinery library (dado, rabbet, mortise & tenon, dovetail)
- [ ] Standard hardware patterns (shelf pins, drawer slides)
- [ ] Cut list generation
- [ ] Material optimization (sheet layout)
- [ ] Assembly instructions generation

## Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

## License

MIT License

## Acknowledgments

- Inspired by [OnPy](https://github.com/kyle-tennison/onpy)
- Built on the [Model Context Protocol](https://modelcontextprotocol.io/)
- Onshape API documentation: https://onshape-public.github.io/docs/

## Support

For issues and questions:
- GitHub Issues: https://github.com/hedless/onshape-mcp/issues
- Onshape API Forum: https://forum.onshape.com/
