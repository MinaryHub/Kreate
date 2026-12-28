# Hair, fur and grass

Hair grows on a mesh. Each strand hangs, bends and lies on things by itself; between those that do, more are only drawn.

## A person's
```
kreate.ops.object.add_human(name="Ann", gender=0, height=1.68, hair_color=(0.02, 0.015, 0.01), skeleton=True)
kreate.ops.object.add_hairstyle(object="Ann", style="long")
kreate.ops.physics.particles_set(object="Ann", hair_curl=8mm, hair_frizz=0.2)
```
style is short, bob, long, curly, or none to take it off; length= says how long in metres. It grows on the scalp, takes the person's hair color, lies on the head and the shoulders, and goes along when the person is posed. Another style takes the place of the one there. It grows where the vertex group "Hair" is painted: object.vertex_weights_set changes that.

## Fur, grass, a brush
```
kreate.ops.object.add_primitive(shape="uv_sphere", name="Pet", dimensions=(40cm, 40cm, 40cm), location=(1.5, 0, 30cm))
kreate.ops.physics.particles_add(object="Pet", kind="hair")
kreate.ops.physics.particles_set(object="Pet", name="Fur", count=1500, hair_length=6cm, size=0.4mm, hair_children=8, hair_dynamic=True, hair_stiffness=0.4, hair_comb=(0, 1, -0.5), hair_clump=0.5, hair_random=0.3)
```
- Without hair_dynamic it stands as it is combed: grass, a brush. With it, it hangs.
- hair_stiffness: 0 is a thread, 0.25 long hair, 0.5 just about stands, 1 is a bristle. hair_hold keeps it as combed near the roots, as spray does; hair_volume is how much room it takes, hair_friction how much it holds on to itself.
- hair_comb is the way it is laid, in the object's own axes: (0, 1, 0) halfway over towards +Y. hair_part combs it away from the middle to both sides. hair_level cuts the ends level.
- size is how thick a strand is: 0.1mm a person's, more where few are to cover much.
- Thin hair wants more hair_children before a higher count: they cost the bake nothing.

## Making it move
```
kreate.ops.physics.world_set(wind=(3, 0, 0), gusts=0.5, frame_start=1, frame_end=8)
kreate.ops.physics.bake(only="particles")
```
- Until it is baked, hair with hair_dynamic only goes along with what it grows on. The bake makes it swing, blow and slide.
- What it is to lie on - a coat, a chair, a floor - needs physics.collision_set. What it grows on needs nothing.
- The wind takes hair, and particles with drag; not cloth.
- After a bake hair_children, hair_curl, hair_clump, hair_frizz and size change what is seen at once. The count, the length, the segments and everything about how it moves want another bake.
- A file for another program (FBX, glTF) does not carry the hair of a person with a skeleton.
