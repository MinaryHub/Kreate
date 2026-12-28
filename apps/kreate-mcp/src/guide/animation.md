# Animation and simulation

Time is counted in frames; scene.set_frame_range says which are played, and how many a second.

## Keys, a whole curve in one line
```
kreate.ops.scene.set_frame_range(start=1, end=96, fps=24)
kreate.ops.object.add_primitive(shape="plane", name="Floor", dimensions=(14, 14, 0))
kreate.ops.object.add_primitive(shape="uv_sphere", name="Ball", dimensions=(30cm, 30cm, 30cm), location=(-2, 0, 15cm))
frames = range(1, 97, 2)
kreate.ops.anim.keys_set(target="Ball/location/z", frames=frames, values=[15cm + 1.2 * abs(cos(f * 10deg)) * exp(-f / 40) for f in frames], interpolation="linear")
kreate.ops.anim.keys_set(target="Ball/location/x", frames=[1, 96], values=[-2, 2], interpolation="linear")
kreate.ops.object.add_light(kind="point", name="Lamp", location=(0, -1, 2.5))
kreate.ops.anim.keys_set(target="Lamp/intensity", frames=[1, 48, 49], values=[800, 800, 0], interpolation="constant")
```
- target is "Thing/property/axis"; without an axis a frame takes three values. Properties: location, rotation, scale; a light's intensity, exposure, color; a material's "Oak/base_color", "Oak/roughness"; "Face/shape:Smile"; a bone's "Rig/Hand.L/rotation".
- interpolation: bezier eases in and out (as when none is given), linear goes at an even pace, constant jumps. extrapolation, past the last key: constant stays, linear goes on, cyclic begins again.
- It takes the place of the curve's keys; keep=True adds to them.
- Angles go on past 360deg. They turn about the world's x, then y, then z: a wheel stood up with rotation=(90deg, 0, 0) rolls about y.
- anim.keyframe_insert(object="Cup", frame=24, what="location") keys a thing as it is now.

## One thing that follows another
What is fixed to something is parented to it (object.parent_one) and moves along. What is worked out from it has a driver, an expression with what its names read:
```
kreate.ops.object.add_primitive(shape="cylinder", name="Wheel", dimensions=(60cm, 60cm, 10cm), location=(-2, 1.5, 30cm), rotation=(90deg, 0, 0))
kreate.ops.anim.keys_set(target="Wheel/location/x", frames=[1, 96], values=[-2, 2])
kreate.ops.anim.driver_add(target="Wheel/rotation/y", expression="x / 0.3", variables="x = Wheel/location/x")
```
Metres and radians, numbers without units; sin, cos, abs, min, max, clamp, lerp, radians, pi, and frame for the time. Gears: object.gear_link.

## Along a path, or round a thing
```
kreate.ops.object.add_curve(name="Flight", points=[(-3, -2, 1), (0, -3, 2), (3, -2, 1.5), (0, 2, 2.5)], closed=True)
kreate.ops.object.add_primitive(shape="cone", name="Bird", dimensions=(15cm, 15cm, 40cm))
kreate.ops.object.follow_path(object="Bird", curve="Flight", start=1, frames=96, cyclic=True, forward="z")
kreate.ops.object.add_empty(name="Pivot", location=(0, 0, 1))
kreate.ops.object.add_camera(name="Round", location=(0, -7, 3), look_at=(0, 0, 1))
kreate.ops.object.parent_one(child="Round", parent="Pivot")
kreate.ops.anim.keys_set(target="Pivot/rotation/z", frames=[1, 97], values=[0, 360deg], interpolation="linear")
```
forward is the follower's axis that leads: "-y" for a model that looks at the front view, "z" for one that points up. A turn that is to repeat ends one frame after the last, or it stands still for a frame.

## A walk
One cycle on "Rig", which guide("rigging") puts in a figure of your own and which faces −Y. Angles forward for thigh and arm; the knee bends while its leg comes forward:
```
def down(angle, out=0):
    return (out, -sin(angle), -cos(angle))

for f in range(0, 25, 3):
    for s, side in [(1, "L"), (-1, "R")]:
        swing, lift = s * sin(f * 15deg), max(0, s * cos(f * 15deg))
        for bone, way in [("Thigh", down(28deg * swing)), ("Shin", down(28deg * swing - 60deg * lift - 5deg)),
                          ("UpperArm", down(-22deg * swing, s * 0.15)), ("ForeArm", down(-22deg * swing + 25deg, s * 0.05))]:
            kreate.ops.pose.point_at(object="Rig", bone=f"{bone}.{side}", direction=way)
    kreate.ops.anim.keyframe_insert(object="Rig", frame=1 + f, bones="*", what="rotation")
kreate.ops.anim.keys_extrapolation(object="Rig", extrapolation="cyclic")
kreate.ops.anim.keys_set(target="Rig/location/y", frames=[1, 25], values=[0, -1.5], interpolation="linear", extrapolation="linear")
steps = range(0, 25, 3)
kreate.ops.anim.keys_set(target="Rig/location/z", frames=[1 + f for f in steps], values=[-0.86 * (1 - cos(28deg * sin(f * 15deg))) for f in steps], extrapolation="cyclic")
```
The way in a cycle is what the planted foot goes back, or the feet slide; the body sinks as the legs (0.86 m) part, or they float.

One take on another, a look round while walking: anim.nla_push_down(object="Rig") makes a strip of the action, which plays on, and what is keyed next is an action of its own. Pushed down too, anim.nla_strip_set(object="Rig", index=1, blend="add") lays it on the one below. A strip plays its keys' stretch, repeat= times.

## Simulation
```
kreate.ops.object.add_primitive(name="Table", dimensions=(80cm, 80cm, 5cm), location=(2, 2.5, 70cm))
kreate.ops.object.add_primitive(shape="grid", name="Cloth", dimensions=(1.4, 1.4, 0), segments=32, rings=32, location=(2, 2.5, 90cm))
kreate.ops.physics.collision_set(objects=["Table", "Floor"])
kreate.ops.physics.soft_set(object="Cloth", kind="cloth", mass=0.3)
kreate.ops.physics.rigid_body_set(object="Floor", kind="passive")
for i in range(5):
    kreate.ops.object.add_primitive(name=f"Brick {i}", dimensions=(20cm, 10cm, 6cm), location=(-2 + i * 3cm, 3, 1 + i * 12cm), rotation=(0, 0, i * 20deg))
    kreate.ops.physics.rigid_body_set(object=f"Brick {i}", mass=2.5)
kreate.ops.physics.world_set(frame_start=1, frame_end=96)
kreate.ops.physics.bake()
```
What a body falls into (a bowl, a room, terrain) needs shape="mesh", or its hollow is filled. Bake once everything is set, and again after a change. physics.bake_to_keys turns bodies into keys; physics.fluid_set makes liquid, smoke and fire, physics.particles_add sparks. Hair, fur and wind: guide("hair"). Machines with motors: guide("robots").

## Looking at it
run_script(…, look=["user"], frames=[1, 24, 48]) and capture_viewport(frames=…) show several moments at once: the first, the middle, the extremes. timeline(frame=24) goes to a frame, timeline(play=True) plays it for the user, who makes the film with Render > Render Animation.
