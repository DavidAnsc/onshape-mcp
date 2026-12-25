# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `get_feature_outline` and `get_assembly_outline`: compact lists for planning a tidy-up,
  including which parts each mate connects.
- `rename_features` (Part Studio features, mate connectors, groups) and `rename_item`
  (documents, tabs, parts). Mates with built-in connectors are refused: Onshape's API gives
  those connectors new IDs on every write, which breaks the mate.
- `edit_feature`: change dimensions and options of an existing feature.
- `create_group` and `update_group`: named Group mates. Instance and feature folders are not
  offered because Onshape's API has no working way to create them.
- `capture_section_screenshot`: screenshot of a Part Studio or Assembly with a section applied,
  using either a default plane or a section saved in a named view. Onshape's screenshot API
  can't apply sections, so the image is drawn locally, which adds `numpy` as a dependency.
- `compare_assembly`: compares every part's position and rotation, and every top-level mate's
  state, between two moments in a document's history.
- `apply_assembly_changes`: creates groups and deletes mates in one call, and puts the assembly
  back if a step fails, a part moves or another mate breaks.
- `explain_feature`: compares a Part Studio just before and after a feature to say which parts it
  changes, by how much and where, with an optional section picture. `get_feature_outline` now also
  shows which holes and faces each feature made on which part.
- `apply_renames`: renames features, parts and the tab of a Part Studio in one call, checks that
  nothing else changed, and puts the old names back if a step fails. `rename_features` now refuses
  variables and stops when Onshape's request limit is reached.
- `get_part_outline`: lists a Part Studio's parts with size, holes and faces, the features that
  shaped each one, and where assemblies in the document use it.
- `capture_highlighted_screenshot`: shows up to 8 parts or features of a Part Studio in different
  colors, with a legend, optionally cut open.
- The feature, part and assembly outlines end with what needs attention: default and duplicate
  names, features that fail or are suppressed, and hardware that isn't in a group.
- The server now sends agents instructions for tidying up models: the order of work, when to use
  each batch tool, and a naming convention (in `onshape_mcp/instructions.py`).
- `create_version`: saves a named version of a document, to compare with or return to.
- `get_assembly_positions` also gives each part's rotation in degrees.
- `capture_section_screenshot` can hide parts with `hide`, with or without a section.
- Tools that report a failing mate, group or feature now say what probably clashes with it.
  Onshape gives no reason for assembly errors, so this lists what else holds the same parts.
- `apply_assembly_changes` can also delete, suppress and unsuppress instances.
- `delete_features`: deletes several Part Studio features in one call. Refuses if a remaining
  feature uses them, and puts them back if something breaks.
- `get_mass_properties`: mass and center of gravity of an assembly or Part Studio. Names the
  parts without a material and marks the result as incomplete.
- `check_hole_fit`: compares every screw, bolt and nut with the holes it sits in, using ISO 273
  clearance holes and coarse thread tap drills.
- `check_assembly_interference` can find true overlaps with `exact`, by intersecting the parts'
  meshes. This adds `manifold3d` as a dependency.
- `insert_hardware`: copies a correctly placed screw or nut into other holes like the one it is
  in, and locks each copy to its part with a group.
- `download_export`: waits for an export and saves it to a file.
- A Rust version of the server in `rust/`, with the same tools and results. It serves stdio and
  streamable HTTP itself, never logs response bodies, reads geometry while it downloads, and
  shares one mesh between copies of a part.
- `get_folders` and `apply_folders`, only in the Rust version: folders for Part Studio features,
  assembly instances and mate features. Onshape's API can't make them, so the server uses a
  headless Chrome through ChromeDriver, which signs in by itself and stays below 4 GB of memory.

### Changed

- The server works through Onshape's web page by default and makes no API-key calls. Set
  `ONSHAPE_API_ENABLED=1` to use the REST API instead. The README lists what works differently.
  `get_mass_properties`, `get_face_coordinate_system` and `eval_featurescript` still need the API.
- The Python version is frozen. It stays as a fallback and as the reference for the Rust tests.

### Fixed

- `get_assembly_positions` and `check_assembly_interference` silently left out parts inside
  subassemblies and parts from other documents, such as standard hardware. Both now cover them,
  and name any part that couldn't be read.
- `export_part_studio` sent `partId`, which isn't in Onshape's API, so it could export every
  part. It now sends `partIds`.
- STL exports ask for millimeters, which 3D printing software assumes.

## [0.4.0] - 2026-09-10

Every feature-creation tool had been rejected by the Onshape API since mid-2026, and a fresh
install had been broken by `mcp` 2.x. This release makes the server work again. All seven
builders, the new extrude option, and both pattern tools were verified live against
cad.onshape.com on 2026-09-10.

### Fixed

- All seven feature builders (extrude, revolve, fillet, chamfer, linear pattern, circular
  pattern, boolean) send payloads the current Onshape API accepts: the invalid
  `libraryRelationType: "NONE"` field is gone; revolve uses `fullRevolve`/`angle` with an
  explicit `bodyType`; feature patterns use `instanceFunction`, `directionOne` and `axis`;
  boolean is `booleanBodies` with `operationType` values `UNION`/`SUBTRACTION`/`INTERSECTION`
  and `keepTools`. (#25 by @LT-SpArK, fixing #18 reported by @candera; also #19, #20, #24)
- `create_thicken` wraps its payload in `BTFeatureDefinitionCall-1406` like every other
  builder, so it no longer fails with "Could not resolve type id 'BTMFeature-134'". (#25, #24)
- `create_extrude` and `create_thicken` report the real feature ID instead of `unknown`. (#25)
- World Y and Z were swapped in the new revolve/pattern axis helper: a Y axis line was drawn
  on the Front plane (whose vertical is world Z) and the linear-pattern direction faces were
  crossed. (#25 follow-up)
- `create_document` defaults to a public document. Free Onshape accounts reject private ones
  with HTTP 409 "Free accounts only allow access to public documents", so creation had never
  worked on a free account.
- Shaded-view screenshots decode the flat `images` list the API actually returns (the
  OpenAPI schema says list-of-lists) and scale the model to fit the image (`pixelSize=0`). (#30)
- `get_variables` and `set_variable` work against Variable Studios: the API returns
  variable-table groups (each with a `variables` array) rather than a flat list, and
  `setVariables` requires a `type` per entry and replaces the whole table. `set_variable` now
  merges into the existing variables and infers `LENGTH`/`ANGLE`/`ANY` from the expression's
  units. (resolves the defect behind #22 by @candera)

### Added

- `oppositeDirection` on `create_extrude`, mirroring thicken. (#23 by @candera)
- `capture_part_studio_screenshot` and `capture_assembly_screenshot`: render the current
  geometry to PNG, returned inline as an image and optionally saved to disk. Accepts the six
  named views, `iso`, or a raw 12-number view matrix. (#30, originally #27 by @WoodlandTools)
- `reapplyFeatures` on `create_linear_pattern` and `create_circular_pattern` (Onshape's
  "Reapply features"), for when the patterned body was modified by a later fillet, chamfer or
  boolean and the pattern fails with `PATTERN_SWITCH_TO_PER_INSTANCE`.
- Regression test asserting no builder emits `libraryRelationType: "NONE"`. (#29, from #19
  by @candera)
- `create_variable_studio`: create a Variable Studio, whose variables are shared across the
  document and referenced as `#name`.
- `scripts/run-with-creds.sh`: launch the server with credentials decrypted from a gpg file,
  for editor integrations where environment variables are awkward. (from #22 by @candera)

### Changed

- Revolve and circular pattern create a construction-line sketch (`_Axis X`/`Y`/`Z`) through
  the origin and use its edge as the axis, because Onshape exposes no queryable origin axis.
  This adds two API calls per revolve or circular pattern. (#25)
- `mcp` is pinned to `>=1.2,<2`; 2.x removed the low-level server decorators this project
  is built on. Fixes #21. (#28)
- Lint rules are pinned explicitly to `E4, E7, E9, F` so CI no longer changes with each ruff
  release. (#28)
- `uv.lock` refreshed (it had been missing `loguru`); code formatted with `ruff format`;
  `coverage.json` no longer tracked.

### Known gaps

- The batch FeatureScript builders and the constrained-polygon sketch tool on
  `feature/batch-featurescript` are not part of this release.

## [0.3.0] - 2026-03-02

### Added

- Slider and cylindrical mates, mate connectors, and motion limits for revolute, slider and
  cylindrical mates.
- Mate connectors rewritten to use face-based geometry queries.
- `get_body_details` (face IDs, surface types, normals), `get_assembly_features`, and
  `elementId` on `get_assembly`.
- Offset support on the mate tools.
- Assembly workflow guide and cabinet assembly example.

### Fixed

- Limit parameter IDs for slider and revolute mates.
- Body-details case bug.

## [0.2.0] - 2026-02-24

### Added

- Assembly management tools: `create_assembly`, `add_assembly_instance`, `transform_instance`,
  `create_fastened_mate`, `create_revolute_mate`.
- Assembly positioning tools and interference detection.
- Expanded sketch geometry tools: `create_sketch_circle`, `create_sketch_line`,
  `create_sketch_arc`.
- Part Studio feature tools: `create_fillet`, `create_chamfer`, `create_revolve`,
  `create_linear_pattern`, `create_circular_pattern`, `create_boolean`, `delete_feature`.
- FeatureScript tools: `eval_featurescript`, `get_bounding_box`.
- Export tools: `export_part_studio`, `export_assembly`.
- API modules: `AssemblyManager`, `ExportManager`, `FeatureScriptManager`.
- Builders: `BooleanBuilder`, `ChamferBuilder`, `FilletBuilder`, `MateConnectorBuilder`,
  `MateBuilder`, `LinearPatternBuilder`, `CircularPatternBuilder`, `RevolveBuilder`.
- Knowledge base example: parametric bracket walkthrough.

### Fixed

- Occurrence transform API format; full circles drawn as two semicircular arcs; live-testing
  bugs in variables, sketches, search, and POST handling.

## [0.1.0] - 2026-02-20

### Added

- Onshape API client with OAuth and API key authentication
- Document management tools: `list_documents`, `get_document`, `create_document`
- Part Studio tools: `list_part_studios`, `create_part_studio`, `get_features`, `add_feature`
- Assembly tools: `list_assemblies`, `get_assembly_definition`, `add_assembly_instance`, `add_mate_connector`, `add_assembly_mate`
- Auto-load `.env` from package directory
- CI pipeline with multi-OS/Python matrix testing
- 80%+ test coverage requirement

[Unreleased]: https://github.com/hedless/onshape-mcp/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/hedless/onshape-mcp/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/hedless/onshape-mcp/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/hedless/onshape-mcp/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/hedless/onshape-mcp/releases/tag/v0.1.0
