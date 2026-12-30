# Bought parts, versions of a part, sheet metal

What goes with guide("cad"): the parts a workshop orders, and what a designed part has beyond its drawings.

## Standard parts
Each is its standard's size, named as it is ordered, and exact in a STEP file. With a location= it stands there, its length along Z.
- object.add_fastener(kind, size="M6", length, thread): cap_screw, hex_bolt, countersunk_screw, button_screw, set_screw_flat, set_screw_cone, set_screw_dog, set_screw_cup, nut, washer. thread=False for an assembly: a modelled thread is heavy, and only for a part to be printed.
- object.add_pin(kind="dowel" | "parallel", size, length), object.add_retaining_ring(kind="shaft", shaft="20") or (kind="bore", bore="47"), object.add_o_ring(inside, thickness), object.add_frame_profile(size="40x40 slot 8", length).
- object.add_bearing(size="6204"), add_shaft (keyway, with_key, groove_at for its rings), add_gear (module, teeth, mate_teeth for its pair), add_pulley, add_sprocket, add_spring, add_sheet_metal (a bracket, flat=True for its blank).
- object.hole cuts a screw's hole into any mesh, target= by name, down the Z of rotation= from location=. A designed body gets feature.hole.
```
kreate.ops.scene.units_set(length="mm")
kreate.ops.object.add_shaft(diameter=20mm, length=120mm, groove_at=8mm, location=(0, 0, 0))
kreate.ops.object.add_bearing(size="6204", location=(0, 0, 20mm))
kreate.ops.object.add_retaining_ring(kind="shaft", shaft="20", location=(0, 0, 111mm))
kreate.ops.object.add_frame_profile(size="40x40 slot 8", length=300mm, location=(200mm, 0, 0))
kreate.ops.object.add_fastener(kind="button_screw", size="M8", length=16mm, thread=False, location=(260mm, 0, 0))
```

## Up to something, split, more than one radius
- extrude(to_face=(x, y, z), target=) goes up to the flat face that point is on, to_plane="Plane" up to a construction plane (datum.plane). It follows when that moves.
- feature.split(body, plane= | face= | axis=, offset=; keep="both" | "front" | "back").
- round(radius=2mm, radius2=6mm, edges=[...]) goes from one radius to the other along each edge.
- pattern(axis, count, spacing, axis2, count2, spacing2) is a grid; features=[1, 2] repeats those and not the last.
```
kreate.ops.draft.new(plane="xy", name="Plate outline", location=(0, 200mm, 0))
kreate.ops.draft.rectangle(a=(0, 0, 0), b=(40mm, 25mm, 0), centred=True)
kreate.ops.feature.extrude(name="Plate", distance=10mm)
kreate.ops.draft.new(plane="face", object="Plate", at=(-30mm, 180mm, 10mm), name="Hole")
kreate.ops.draft.circle(centre=(0, 0, 0), radius=3mm)
kreate.ops.feature.extrude(distance=-1mm, operation="cut", target="Plate", through=True)
```

## Versions of one part
A design has parameters (guide("cad")). A configuration is one set of their values, and of the features that are in it: the same bracket for M6 and for M8.
```
kreate.ops.design.parameter_set(name="tall", expression="10mm")
kreate.ops.design.bind(kind="feature", object="Plate", index=1, expression="tall")
kreate.ops.design.config_add(name="Low")
kreate.ops.design.config_add(name="High")
kreate.ops.design.config_set(name="High", parameter="tall", value="25mm")
kreate.ops.design.config_use(name="High")
print(size("Plate"))
kreate.ops.design.config_use(name="Low")
```
config_feature(name=, body=, index=, present=False) leaves a feature out of one. Whatever is changed while a configuration is in use is changed in it alone.

## Sheet metal
feature.sheet_metal makes a sheet of the active drawing's outline, with thickness, bend_radius, k_factor and a flange height all round; feature.flange(body=, edges=[x, y, z, ...], height=, angle=) turns up the edges that those points are by, each to its own height and angle. The blank to be cut, unfolded, with its bend lines, is an export: .dxf.
