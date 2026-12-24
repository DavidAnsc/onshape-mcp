# Example: Parametric Mounting Bracket

## Design Intent

Create a fully parametric L-shaped mounting bracket with:
- Adjustable dimensions
- Mounting holes with standard spacing
- Lightening pockets
- Corner fillets for strength
- All features driven by variables

## Design Requirements

### Dimensions
- Base plate: 100mm × 100mm
- Vertical plate: 100mm × 75mm
- Thickness: 5mm throughout
- Mounting holes: M6 clearance (Ø6.5mm)

### Features
- 4 mounting holes in base plate
- 2 mounting holes in vertical plate
- Weight reduction pockets
- R5mm corner fillets

### Manufacturing
- Material: Aluminum 6061
- Process: CNC machining or waterjet cutting + bending
- Finish: Anodized

## Variable Table

| Variable | Value | Purpose |
| --- | --- | --- |
| `base_length` | 100 mm | Base plate length |
| `base_width` | 100 mm | Base plate width |
| `vertical_height` | 75 mm | Vertical plate height |
| `plate_thickness` | 5 mm | Uniform thickness |
| `hole_diameter` | 6.5 mm | M6 clearance |
| `hole_edge_distance` | 10 mm | Edge margin |
| `hole_spacing` | 80 mm | Center-to-center spacing |
| `pocket_size` | 30 mm | Pocket width and length |
| `pocket_depth` | 3 mm | Leaves a 2 mm wall |
| `pocket_fillet` | 5 mm | Pocket corner radius |
| `corner_fillet` | 5 mm | External corner radius |
| `edge_chamfer` | 0.5 mm | Deburring chamfer |

## Feature Sequence

### 1. Create Variables

Search for “bracket project”, get its document summary, then find a Part Studio in the active workspace. Set the variables above with `set_variable` in the document’s Variable Studio.

### 2. Create Base Plate Profile

On the Front plane, use `create_sketch_rectangle` to make the Base Plate Profile. Start at the origin and drive the two sides with `base_width` and `base_length`.

### 3. Create L-Profile Sketch

On the Right plane, sketch a closed L profile through these points, using the variables as dimensions:

1. (0, 0)
2. (base_length, 0)
3. (base_length, vertical_height)
4. (base_length − plate_thickness, vertical_height)
5. (base_length − plate_thickness, plate_thickness)
6. (0, plate_thickness)

Return to the origin to close the profile.

### 4. Extrude L-Profile

Pass the L-profile sketch ID to `create_extrude`. Use `NEW` and drive the depth with `base_width`.

### 5. Create Mounting Hole Pattern (Base Plate)

Sketch a circle on the top of the base at an offset of `hole_edge_distance` from each edge. Set its radius to half of `hole_diameter`. Extrude with `REMOVE` through `plate_thickness`. Pattern the cut twice in each direction, using the corresponding base dimension minus twice the edge distance as the spacing.

### 6. Create Weight Reduction Pockets

Center a square on the base and drive both sides with `pocket_size`. Extrude it with `REMOVE` using `pocket_depth`, then fillet the pocket corners using `pocket_fillet`.

### 7. Add Corner Fillets

Select the external corner edge IDs and call `create_fillet` using `corner_fillet`.

### 8. Add Edge Chamfers (Deburring)

Select the edges to deburr and call `create_chamfer` using `edge_chamfer`.

## Design Validation

### Modify and Test

1. Change the length and width to 150 mm and check that the features update.
2. Change the thickness to 3 mm and check the profile, holes, and pockets.
3. Change the hole edge distance to 15 mm and check that the pattern moves.

## Manufacturing Notes

### CNC Machining
- Material: 6061 aluminum plate
- Stock size: 100mm × 100mm × 5mm
- Operations:
  1. Face milling (both sides)
  2. Contour milling (L-shape profile)
  3. Drilling (mounting holes Ø6.5mm)
  4. Pocket milling (weight reduction)
  5. Fillet milling (R5 ball end mill)
  6. Deburring

### Alternative: Sheet Metal + Bending
- Material: 5mm aluminum sheet
- Cut flat pattern with tabs
- Bend to 90° at bend line
- Drill holes after bending

### Post-Processing
- Deburr all edges
- Anodize (Type II or Type III)
- Color: Clear, black, or blue

## Design Variations

### Heavy Duty Version
Set `plate_thickness` and `corner_fillet` to 8 mm. Remove the weight reduction pockets.

### Compact Version
Set `base_length` and `base_width` to 75 mm, and `vertical_height` to 50 mm.

### Different Mounting Pattern
Set `hole_diameter` to 8.5 mm for M8 hardware and change `hole_spacing` to 100 mm.

## Key Takeaways

1. **Fully Parametric**: Every dimension is a variable
2. **Design Intent**: Variable names explain purpose
3. **Logical Sequence**: Features build logically
4. **Manufacturable**: Considers real machining processes
5. **Testable**: Easy to validate by changing variables
6. **Reusable**: Can create variations quickly

## Current Limitations

The following features are planned but not yet implemented in the MCP server:
- Custom sketch creation (beyond rectangles)
- Pattern features (linear, circular)
- Fillet features
- Chamfer features
- More complex sketch geometry

Once these are added, this complete bracket can be created programmatically!
