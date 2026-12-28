# Rigging: bones that move a skin

A machine needs no bones: parent its parts to each other with each origin at its joint (object.origin_set) and turn the objects. Bones are for what bends.

## A person
There is one ready, with eyes, teeth, fingers and weights:
```
kreate.ops.object.add_human(name="Ann", gender=0, age=34, height=1.68, weight=0.4, asian=1, european=0, african=0, nose_width=-0.3, hair_color=(0.02, 0.015, 0.01), skeleton=True, expressions=True)
kreate.ops.pose.point_at(object="Ann Skeleton", bone="UpperArm.L", direction=(0.3, 0, -1))
kreate.ops.object.shape_key_set(object="Ann", name="mouthSmileLeft", value=0.7)
kreate.ops.object.human_set(object="Ann", call="object.add_human(gender=0, age=60, skeleton=True, expressions=True)")
```
- gender, weight, muscle and proportions go from 0 to 1, age is in years, height in metres (0 for what comes with the rest). The face and the build have a hundred sliders more, mostly −1 to 1: list_operators tells them.
- model="scanned" is a finer adult measured from people, 18 or older: better in the face and the hands. individual=1, 2, 3, ... are different people of the same sliders, for a crowd that is not one face; difference=0 to 2 is how much they differ. It takes the same sliders, bones and expressions. The default, "drawn", is any age from 1.
- human_set changes the person that is there; its pose, its place and what was sculpted on it stay (another model keeps all but what was sculpted or painted). The line it takes is the whole one: get_scene gives it as made_by, and what is left out goes back to the default.
- It stands on the floor in a plain suit, faces −Y, arms out. The bones are the 19 below, and Toe, and Thumb1 to Thumb3, Index1 and so on, each with .L and .R. The expressions are the 52 of ARKit: jawOpen, eyeBlinkLeft, browInnerUp, ...
- It has no hair until object.add_hairstyle(object="Ann", style="bob"): guide("hair").
- modifier_add(object="Ann", kind="subdivide", levels=1) rounds it for a close picture. It walks and speaks: guide("motion").

## A figure of your own
The figure stands on the floor, faces −Y (its left is +X), arms out to the sides or hanging, one closed skin:
```
def limb(name, a, b, r):
    return kreate.ops.object.add_sweep(name=name, path=[a, b], radius=r)

parts = [kreate.ops.object.add_primitive(shape="uv_sphere", name="Head", dimensions=(19cm, 22cm, 24cm), location=(0, 0, 165cm)),
         limb("Neck", (0, 0, 1.4), (0, 0, 1.58), 6cm)]
for s in (1, -1):
    parts += [limb("Upper arm", (s * 14cm, 0, 1.42), (s * 45cm, 0, 1.42), 5cm),
              limb("Forearm", (s * 44cm, 0, 1.42), (s * 74cm, 0, 1.42), 4cm),
              limb("Leg", (s * 10cm, 0, 92cm), (s * 10cm, 0, 3cm), 7.5cm),
              kreate.ops.object.add_primitive(name="Foot", dimensions=(10cm, 26cm, 8cm), location=(s * 10cm, -7cm, 0), on_floor=True)]
kreate.ops.object.add_primitive(shape="uv_sphere", name="Figure", dimensions=(38cm, 24cm, 66cm), location=(0, 0, 1.16))
kreate.ops.object.join(objects=parts + ["Figure"])
kreate.ops.sculpt.voxel_remesh(object="Figure", voxel_size=1.5cm)
kreate.ops.object.add_humanoid_rig(object="Figure", name="Rig")
```
It is bound to it at once, with 19 bones: Hips, Spine, Chest, Neck, Head, and Shoulder, UpperArm, ForeArm, Hand, Thigh, Shin and Foot, each with .L and .R (fingers=True adds those).

## Posing
Say where a limb points, in the world; a parent before its child:
```
pose = {"UpperArm.R": (-0.3, 0, -1), "ForeArm.R": (-0.1, -0.4, -1), "UpperArm.L": (0.7, -0.3, 0.6), "ForeArm.L": (0.1, -0.2, 1), "Thigh.L": (0, -0.35, -1), "Shin.L": (0, 0.15, -1), "Thigh.R": (0, 0.2, -1), "Shin.R": (0, 0.5, -1)}
for bone, way in pose.items():
    kreate.ops.pose.point_at(object="Rig", bone=bone, direction=way)
kreate.ops.pose.point_at(object="Rig", bone="Head", direction=(0.15, 0, 1), twist=20deg)
```
- point_at(bone, at=(x, y, z)) points at a place instead; twist turns the bone about its own length. pose.set_bone(bone, location, rotation, scale) sets it in the bone's own axes, where Y is along the bone.
- pose.clear_transform(bones="*") goes back to rest; pose.paste(mirrored=True) puts a copied pose on the other side.
- get_scene(objects=["Rig"]) gives every bone's name and ends in the world, and where the pose has put them.

## A rig of your own
Keep the armature at (0, 0, 0). Bones are named, and hang from a parent; head and tail are places in the world:
```
kreate.ops.object.add_sweep(name="Tail", path=[(1.5, 0, z * 5cm) for z in range(21)], radius=6cm, resolution=1, scale_end=0.3)
kreate.ops.object.add_armature(name="Tail rig", location=(1.5, 0, 0), bone="Tail.1", tail=(0, 0, 20cm))
for i in range(2, 6):
    kreate.ops.armature.bone_add(name=f"Tail.{i}", parent=f"Tail.{i - 1}", connected=True, tail=(1.5, 0, i * 20cm))
kreate.ops.object.bind_armature(objects=["Tail", "Tail rig"])
for i in range(1, 6):
    kreate.ops.pose.point_at(object="Tail rig", bone=f"Tail.{i}", direction=(sin(i * 25deg), 0, cos(i * 25deg)))
```
- The mesh needs rings of vertices where it is to bend: sculpt.quad_remesh, or more path points.
- Build one side as Name.L, then armature.symmetrize(from="positive_x"). armature.bone_set changes a bone that is there.
- A stiff part - a sword, a helmet - needs no weights: object.parent_one(child="Sword", parent="Rig", bone="Hand.R").

## A hand or a foot that stays put (IK)
```
kreate.ops.armature.bone_add(object="Rig", name="Goal.L", head=(10cm, 0, 8cm), tail=(10cm, 15cm, 8cm), deform=False)
kreate.ops.pose.ik_add(object="Rig", bone="Shin.L", target="Goal.L", chain=2)
```
The end of the bone reaches for the goal's head and the bones above it bend. Move the goal, not the leg. pole="Knee.L" is a bone the knee turns towards. pose.constraint_add copies, tracks or limits: limit_rotation takes min and max in degrees.

## Checking the weights
check_rig(rig="Rig") turns every joint and tells which parts of the skin tear: stretch over 1.5, or a vertex that follows the wrong bone, with places in the world. Mend the worst and ask again:
```
kreate.ops.object.vertex_weights_smooth(object="Figure", group="UpperArm.L", iterations=5)
kreate.ops.object.vertex_weights_set(object="Figure", group="Head", from=(-15cm, -20cm, 1.58), to=(15cm, 20cm, 1.8), weight=1, exclusive=True)
```
vertex_weights_set takes the box of the world, with the mesh at rest; exclusive takes the vertices from every other bone. object.vertex_weights_mirror does the other side.

To make it move, guide("animation").
