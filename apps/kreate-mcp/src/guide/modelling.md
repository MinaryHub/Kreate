# Modelling with meshes

Pick the maker that is nearest the shape, then refine: a primitive, a lathe for what is round, a sweep for what follows a path, an outline pulled up for what is flat (guide("cad")), text. Give real sizes, stand things on what carries them, bevel the edges a hand would touch, and look from two sides.

## Makers
```
kreate.ops.object.add_primitive(shape="cube", name="Block", dimensions=(40cm, 30cm, 5cm), location=(0, 0, 0), on_floor=True)
kreate.ops.object.add_lathe(name="Cup", points=[(0, 0), (3cm, 0), (4cm, 9cm), (3.7cm, 9cm), (2.7cm, 4mm), (0, 4mm)], segments=64, location=(0, 0, 5cm), material="ceramic_white")
kreate.ops.object.add_sweep(name="Handle", path=[(3.8cm, 0, 7.5cm), (6.5cm, 0, 7cm), (6.2cm, 0, 3.5cm), (3.4cm, 0, 2.5cm)], radius=4mm, location=(0, 0, 5cm), material="ceramic_white")
kreate.ops.object.add_text(name="Label", text="KREATE", size=4cm, depth=3mm, align="center", rotation=(90deg, 0, 0), location=(0, -15cm, 1cm))
```
- add_primitive: cube, uv_sphere, ico_sphere, cylinder, cone, torus, plane, ... `dimensions` per axis; location is its middle, or with on_floor=True the middle of its foot.
- add_lathe: (radius, height) points from one end to the other, straight between them; resolution=8 curves through them. For a wall go up outside and back down inside.
- add_sweep: a circle of `radius`, or a `profile` of (x, y) points, along (x, y, z) points. resolution=1 keeps corners; scale_end narrows it; closed=True makes a ring; curve="Name" follows a curve object. curve.path3d(points=..., bend=2cm) is a line with rounded corners to follow.
- add_text lies on the floor, reading along X from its own location; rotation=(90deg, 0, 0) stands it up to be read from the front.

## Modifiers: changes that stay adjustable
The line that adds one takes its settings; they work from the top of the stack down.
```
kreate.ops.object.modifier_add(object="Block", kind="bevel", width=4mm, segments=3)
kreate.ops.object.modifier_add(object="Block", kind="array", count=3, relative=(0, 0, 0), constant=(50cm, 0, 0))
```
mirror (x=True; about the object's own origin) · subdivide (levels) · array (count, relative, constant) · path_array (target="Rail", count) · solidify (thickness) · bevel (width, segments, angle) · boolean (target="Cutter", operation) · displace (strength, noise, scale) · simple_deform (mode="bend", amount=30deg) · screw · shrinkwrap (target=) · decimate (ratio) · weld · weighted_normal. modifier_set_<kind>(object=, index=) changes one, modifier_apply(index=0) makes it part of the mesh.

## Cutting and joining
The active object, the last of objects=, is the one that is cut.
```
kreate.ops.object.add_primitive(shape="cylinder", name="Cutter", dimensions=(6cm, 6cm, 20cm), location=(-14cm, 0, 0))
kreate.ops.object.boolean(objects=["Cutter", "Block"], operation="difference", apply=True)
```
operation: difference, union, intersect. Without apply=True the cut stays a modifier and the cutter stays in the scene as a wire. object.join(objects=[...]) only puts meshes into one object.

## Placing
```
kreate.ops.object.add_primitive(name="Box", dimensions=(6cm, 6cm, 6cm), location=(10cm, 0, 0))
kreate.ops.object.place_on(object="Box", target="Block")
kreate.ops.object.align(object="Box", target="Block", axis="x", side="max", to="max", offset=-1cm)
copy = kreate.ops.object.duplicate(object="Box", linked=True, name="Box B", location=(4cm, 5cm, pos("Box").z))
kreate.ops.object.add_empty(name="Set", location=(0, 0, 0))
for n in ["Block", "Cup", "Handle", "Box", copy]:
    kreate.ops.object.parent_one(child=n, parent="Set")
```
parent_one keeps a thing where it is; moving the parent then moves all of it. A linked duplicate shares its mesh: a hundred cost what one does. check_overlaps finds parts that run into each other.

## Editing a mesh
Select by what faces are, not by their numbers; then act on the selection.
```
kreate.ops.object.add_primitive(name="Drawer", dimensions=(40cm, 40cm, 15cm), location=(1, 0, 0), on_floor=True)
kreate.ops.mesh.select_named(object="Drawer", which="top")
kreate.ops.mesh.inset(thickness=12mm)
kreate.ops.mesh.extrude_region(offset=-14cm)
kreate.ops.mesh.select_named(which="front")
kreate.ops.mesh.inset(thickness=2cm, depth=-3mm)
kreate.ops.object.shade_smooth(object="Drawer", angle=35deg)
```
- select_named: top, bottom, front, back, left, right, largest, boundary, sharp, longest. select_where(mode="face", normal=(0, 0, 1), min=..., max=...) takes a direction and a box in the world, generous rather than tight. select_set(mode="face", elements=[...]) takes the numbers get_mesh(faces=true) gives.
- extrude_region(offset=), extrude_move(translation=), inset(thickness=, depth=), bevel(width=, segments=), loop_cut(cuts=), bridge() between two open borders, fill(), subdivide(iterations=), merge(distance=1mm) joins what is that near, delete(mode="faces"), crease(value=1) keeps an edge sharp under subdivide.
- Move, turn or size the selection: mesh.translate, mesh.rotate(angle=, axis="z"), mesh.scale.

## At the end
object.shade_smooth(angle=35deg) on what is round. analyze_mesh finds holes and bumps; measure gives volume, mass and gaps. object.origin_set(kind="origin_to_bottom") gives a thing its foot as its location.
