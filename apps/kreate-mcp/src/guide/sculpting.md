# Sculpting: characters, creatures, soft shapes

Sculpting by number: a line says where, how far and how much. Go from big to small - blocks, one skin, the large forms, creases, then the surface - and look from the front and the side after each step (look=["front", "right"]). A figure faces −Y; its left is +X.

For a person start from object.add_human (guide("rigging")): its sliders set the build and the face, and a sculpted detail stays when they change.

## Blocks, then one skin
```
def blob(name, size, at, turn=0):
    return kreate.ops.object.add_primitive(shape="uv_sphere", name=name, dimensions=size, location=at, rotation=(0, turn, 0))

parts = [blob("Head", (30cm, 27cm, 27cm), (0, -2cm, 72cm)), blob("Muzzle", (13cm, 12cm, 10cm), (0, -15cm, 68cm))]
for s in (-1, 1):
    parts += [blob("Ear", (11cm, 6cm, 11cm), (s * 11cm, 0, 85cm)),
              blob("Arm", (11cm, 12cm, 32cm), (s * 18cm, -3cm, 46cm), s * -35deg),
              blob("Leg", (15cm, 16cm, 28cm), (s * 9cm, 0, 13cm))]
blob("Bear", (36cm, 30cm, 46cm), (0, 0, 38cm))
kreate.ops.object.join(objects=parts + ["Bear"])
kreate.ops.object.origin_set(object="Bear", kind="origin_to_bottom")
kreate.ops.sculpt.voxel_remesh(object="Bear", voxel_size=8mm)
```
Let the blocks run into each other well: voxel_remesh makes one closed skin of what overlaps. The voxel is about the length of an edge afterwards: 8 mm for a toy of 80 cm, half that for a face. It loses UVs and materials' places, so it comes first.

## Forms
```
kreate.ops.sculpt.deform_region(object="Bear", action="smooth", center=(0, 0, 60cm), radius=22cm, amount=0.8)
kreate.ops.sculpt.deform_region(action="inflate", center=(0, -14cm, 36cm), radius=16cm, amount=2.5cm)
kreate.ops.sculpt.deform_region(action="push", center=(5.5cm, -14cm, 75cm), radius=4cm, amount=-1.2cm, mirror_x=True)
kreate.ops.sculpt.deform_region(action="move", center=(11cm, 0, 88cm), radius=8cm, offset=(2cm, 0, 2cm), mirror_x=True)
kreate.ops.sculpt.crease_path(points=[(-4cm, -20.5cm, 66cm), (0, -21cm, 64.5cm), (4cm, -20.5cm, 66cm)], radius=1.2cm, depth=5mm)
kreate.ops.object.shade_smooth(object="Bear")
```
- center, points and offset are places in the world, as bbox(), get_mesh, analyze_mesh and compare_silhouette give them. A line that misses the surface says where the nearest of it is.
- deform_region: push (along the surface; negative goes in), inflate (every vertex along its own normal), move (offset), scale (amount is the factor), flatten, smooth (0 to 1). It fades to the rim of `radius`; stretch=(1, 1, 3) makes the region a tall egg for a limb; mirror_x=True does the other side as well.
- crease_path carves lines - a mouth, folds, panel gaps - and a negative depth raises a ridge.
- Small steps: an amount up to a third of the radius. Several weak lines give a better surface than a strong one.
- A body in a pose is shaped where it is seen, raised arm and all, and mirror_x=True does the other arm wherever that is. get_mesh gives such a body's vertices as seen (`position`) and at rest (`rest`, for mesh.* lines).
- With a shape key active every sculpt line goes into that key alone, shown fully on: object.shape_key_add(name="Smile"), shape, then object.shape_key_set_active(name="") for the basis. The face without the key stays as it was. Remeshing waits for the basis.

## The surface
```
pores = kreate.ops.image.generate(kind="noise", output="height", size=1024, scale=24, name="Fur bumps")
kreate.ops.sculpt.displace_image(object="Bear", image=pores, strength=2mm, tiles_per_metre=4)
```
The mesh must be finer than the detail. generate_height_map(prompt="reptile scales") draws one from words; open it with image.open(path=..., color=False). center= and radius= keep it to one place. For fine grain a normal map is lighter: guide("materials").

## Toward a picture
1. compare_silhouette(reference="C:/ref/front.png", view="front") gives the agreement and the places where the model has too much or too little, in the world.
2. Correct the largest with deform_region there, from the side as well if there is a side picture.
3. analyze_mesh finds what got bumpy and how unequal the halves are; smooth there. Compare again, and stop when the agreement stops rising.
check_proportions measures a standing person: heads tall, legs, arm span, shoulders and hips.

## Afterwards
sculpt.quad_remesh(faces=8000) rebuilds it in even squares that bend well, for rigging or a smaller file. Then uv.smart_project and materials; to make it move, guide("rigging").
