# Robots and machines: joints, motors, weight, files for simulators

A robot is parts held by joints, each joint hanging from the part before it. It comes in from a .urdf file with import_file, or is put together here. Its limits, motors and weights are its own, so the same machine is posed by hand, moved by keys, simulated and written to a file for a robot simulator.

## Putting one together
Select the part it hangs from, then the part that moves (it is the last), and add the joint where it turns:
```
def join(name, on, part, at, axis, low, high, kind="revolute"):
    kreate.ops.object.select(name=[on, part])
    kreate.ops.object.add_joint(kind=kind, origin=at, axis=axis, lower=low, upper=high)
    kreate.ops.object.rename(name=name)
kreate.ops.object.add_primitive(shape="plane", name="Floor", size=6)
kreate.ops.object.add_primitive(shape="cylinder", name="Base", dimensions=(30cm, 30cm, 12cm), location=(0, 0, 6cm))
kreate.ops.object.add_primitive(shape="cube", name="Upper", dimensions=(9cm, 8cm, 50cm), location=(0, 0, 37cm))
kreate.ops.object.add_primitive(shape="cube", name="Fore", dimensions=(7cm, 7cm, 44cm), location=(0, 0, 84cm))
join("Shoulder", "Base", "Upper", (0, 0, 14cm), (0, 1, 0), -110deg, 110deg)
join("Elbow", "Upper", "Fore", (0, 0, 62cm), (0, 1, 0), -140deg, 140deg)
kreate.ops.robot.joint_properties(joint="Shoulder", effort=120, velocity=3)
kreate.ops.robot.joint_properties(joint="Elbow", effort=60, velocity=3)
```
- kind: revolute (between limits), continuous (a wheel), prismatic (slides, metres), cylindrical, pin_slot, planar, ball, fixed.
- effort is the most its motor pushes, N·m or N for a slide; velocity the fastest it goes, rad/s or m/s; 0 is as much as it takes. damping and friction hold it back. loose=True has no motor: a castor, a chain, a hinge.
- assembly.motion_link makes one joint follow another, as gears do.

## Moving it
robot.set_joint(joint=, position=) stands it anywhere between its limits; robot.reset_pose puts it back. Keys on the joints make it move:
```
for frame, shoulder, elbow in [(1, 0, 0), (30, 70deg, 60deg), (60, 20deg, 100deg)]:
    kreate.ops.robot.set_joint(joint="Shoulder", position=shoulder)
    kreate.ops.robot.set_joint(joint="Elbow", position=elbow)
    kreate.ops.anim.keyframe_insert(object="Shoulder", frame=frame)
    kreate.ops.anim.keyframe_insert(object="Elbow", frame=frame)
```
robot.rig gives it an armature instead: a bone for each joint and a target at the end of each arm, to pull its hand somewhere.

## With weight and motors
The motors go where the keys say, as hard as they can and no harder: a weak one sags, a fast swing overshoots. What it meets it pushes, carries or drops, by friction.
```
kreate.ops.physics.rigid_body_set(object="Floor", kind="passive", friction=0.8)
kreate.ops.physics.robot_set(object="Base", base="fixed")
kreate.ops.physics.world_set(frame_start=1, frame_end=72)
kreate.ops.physics.bake()
```
- base="free" lets the whole of it stand, drive or fall over; motors=False lets every joint swing.
- Weight is what the file says, or volume times the material's density; rigid_body_set(object="Fore", mass=2) gives a part its own.
- Things to be gripped are rigid bodies (kind="active") with friction 0.8 or so on both sides; close the fingers a little further than the thing is wide.
- Slides are stiff and small parts light: if something shakes, physics.world_set(substeps=20).
- physics.bake_to_keys turns what came out into keys; bake again after a change.

## Into a robot simulator
export_file to .urdf writes the robot, or any assembly with joints, with its weights, inertias, limits, motors and collision shapes, for Newton, MuJoCo, Isaac or ROS. The answer notes what a URDF cannot say (a loose joint, a guessed weight). A chain that closes on itself (a four-bar linkage) is not held together, here or there.
