# Parts to be made: drawings, features, parameters, assemblies

A designed part is a drawing (2D outlines) and features made of it. It stays a design: change a parameter, a dimension or a feature and the solid follows. Do not make its shape again to change it.

## A part
```
kreate.ops.scene.units_set(length="mm")
kreate.ops.design.parameters_import(table="width, 80mm\nthick, 10mm\nwall, width / 20")
kreate.ops.draft.new(plane="xy", name="Base outline")
kreate.ops.draft.rectangle(a=(0, 0, 0), b=(40mm, 25mm, 0), centred=True, dimensioned=True)
kreate.ops.feature.extrude(name="Base", distance=10mm)
kreate.ops.design.bind(kind="drawing", object="Base outline", index=5, expression="width")
kreate.ops.design.bind(kind="feature", object="Base", index=1, expression="thick")
kreate.ops.draft.new(plane="face", object="Base", at=(0, 0, 10mm), name="Boss outline")
kreate.ops.draft.circle(centre=(0, 0, 0), radius=12mm)
kreate.ops.feature.extrude(distance=15mm, operation="join", target="Base")
kreate.ops.draft.new(plane="face", object="Base", at=(0, 0, 25mm), name="Bore outline")
kreate.ops.draft.circle(centre=(0, 0, 0), radius=6mm)
kreate.ops.feature.extrude(distance=-1mm, operation="cut", target="Base", through=True)
kreate.ops.draft.new(plane="face", object="Base", at=(30mm, 15mm, 10mm), name="Bolts")
for x in (0, -60mm):
    for y in (0, -30mm):
        kreate.ops.draft.point(at=(x, y, 0))
kreate.ops.feature.hole(size="M5", kind="counterbore", target="Base")
kreate.ops.feature.round(body="Base", radius=1mm)
print(size("Base"))
```

## Drawings
- draft.new(plane="xy" | "xz" | "yz") on a main plane, or plane="face", object=, at=(a point on the face, in the world): `at` becomes the drawing's origin and the face's outline comes in, fixed: bottom, right, top, left. x and y of every draft.* line are on that plane: on a top they run as the world's, on a wall x runs level and y up.
- line(points=[...], closed=True), rectangle, circle, arc(start, through, end), polygon, slot, ellipse, spline; sketch.text writes letters. What begins where something ends is joined to it.
- Each thing gets the next number: a first rectangle is the lines 1 to 4 (bottom, right, top, left as drawn), and with dimensioned=True the dimensions 5 and 6. get_drawing lists them, with every closed region's `seed`.
- Edit: trim(id, at), fillet(a, b, radius), chamfer, offset(id, distance), mirror(ids, axis), pattern(ids, ...), move(ids, offset), delete(ids).
- Hold: constrain(kind="tangent", refs="3 5"), dimension(kind="aligned", refs="1", value=80mm), refs as "3", "3.start 5.end", "2.center". dimension_set(id, value) changes one.

## Features
extrude (distance; negative the other way; symmetric; second=; taper=, wider as it goes when positive; through=True), revolve(axis=[line id] or about="sketch_y"), sweep and loft (of the drawings in objects=), hole (one at every point of the active drawing), round (radius; chamfer=True; edges=[(x, y, z), ...] a point on each edge, none = all sharp ones), shell (thickness, open="+z"), pattern and circular (repeat the body's last feature), mirror, rib, draft.
- sweep(objects=["Section", "Path"]): a section drawn across an end of the path stays as it is drawn; any other goes on the path's start by its origin, its x up. loft goes through its sections as they are named.
- They go on a part of an imported STEP file too, into its true surfaces: round(body="Bracket", radius=2mm, edges=[...]), or a drawing on its face and extrude(..., operation="cut", target="Bracket"). A part whose mesh was edited is a mesh like any other.
- operation: new_body, join, cut, intersect, into `target`. seeds=[(x, y)] picks regions by a point in each; without it every closed outline counts, holes left out.
- get_scene lists a body's features: feature.set(body="Base", index=0, amount=12mm) changes one, feature.suppress and feature.remove take one out, feature.rollback(order=n) builds up to one (order=-1: all).
```
kreate.ops.design.parameter_set(name="width", expression="100mm")
kreate.ops.feature.set(body="Base", index=1, amount=20mm)
print(size("Base"))
```
Expressions are in the scene's unit and in degrees, or with units of their own.

## Standard parts
add_gear (module, teeth, mate_teeth for its pair), add_fastener (cap_screw, hex_bolt, nut, washer), add_bearing, add_shaft, add_spring, add_pulley, add_sprocket, add_sheet_metal (flat=True for its blank); object.hole cuts a screw's hole into any mesh. With a location= they stand there.
```
kreate.ops.object.add_gear(name="Gear", module="1", teeth=20, mate_teeth=40, width=8mm, bore=6mm, location=(0.2, 0, 0))
kreate.ops.object.add_fastener(kind="cap_screw", size="M5", length=16mm, thread=False, location=(30mm, 15mm, 30mm))
```

## Assemblies
assembly.joint puts a point of one part onto a point of another and holds it there: kind rigid, revolute, slider, cylindrical, planar, ball; from/from_normal on the part that moves (uid= its name), to/to_normal on target.
```
kreate.ops.object.add_primitive(shape="cylinder", name="Axle", dimensions=(12mm, 12mm, 60mm), location=(0.4, 0, 0), material="steel")
kreate.ops.assembly.joint(uid="Axle", target="Base", kind="revolute", from=(0.4, 0, -30mm), from_normal=(0, 0, -1), to=(0, 0, 0), to_normal=(0, 0, 1))
```
robot.set_joint(joint=, position=) moves it within lower and upper; assembly.motion_link couples two; object.check_interference and check_overlaps find collisions; assembly.explode_view(factor=0.5) spreads the parts for a look. An assembly moves with weight and motors as a robot does: guide("robots").

## Checks and files
measure gives volume, mass (scene.density_set or the material), gaps and wall thickness. export_file writes .step for machining (bodies and STEP parts exactly, other meshes as flat faces), .3mf or .stl for printing, .dxf for a drawing. Printing: walls of 1.2 mm or more, 0.2 to 0.3 mm of play between parts that move.
