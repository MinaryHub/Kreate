# An animator's tools

Keys, curves and a walk are in guide("animation"), bones in guide("rigging"). This is what makes the work on them quick; "Rig" is the figure made there.

## Poses kept and mixed
```
def pose(ways):
    for bone, way in ways.items():
        kreate.ops.pose.point_at(object="Rig", bone=bone, direction=way)

pose({"UpperArm.L": (0.4, 0, -1), "ForeArm.L": (0.3, -0.2, -1), "UpperArm.R": (-0.4, 0, -1), "ForeArm.R": (-0.3, -0.2, -1)})
kreate.ops.pose.library_add(object="Rig", name="Rest")
pose({"UpperArm.R": (-0.8, 0, 0.6), "ForeArm.R": (-0.1, -0.2, 1)})
kreate.ops.pose.library_add(object="Rig", name="Greet", bones="UpperArm.R, ForeArm.R")
for frame, name in [(1, "Rest"), (24, "Greet"), (48, "Rest")]:
    kreate.ops.pose.library_apply(object="Rig", name=name)
    kreate.ops.anim.keyframe_insert(object="Rig", frame=frame, bones="*", what="rotation")
kreate.ops.anim.tween(object="Rig", frame=16, factor=0.2)
```
- library_apply(blend=0.5) goes half the way there from how the bones are now; mirrored=True puts it on the other side.
- anim.tween keys a frame between two keys: factor 0 is the one before, 1 the one after, 0.2 hangs back, 1.1 goes past. mode="relax" goes towards what it would be with no key there, "push" away from it.

## What swings after
A tail, an ear, long sleeves: key what carries them, then let them come after.
```
kreate.ops.object.add_armature(name="Tail rig", location=(1.5, 0, 0), bone="Tail.1", tail=(0, 0, 20cm))
for i in range(2, 6):
    kreate.ops.armature.bone_add(object="Tail rig", name=f"Tail.{i}", parent=f"Tail.{i - 1}", connected=True, tail=(1.5, 0, i * 20cm))
kreate.ops.anim.keys_set(target="Tail rig/location/x", frames=[1, 12, 60], values=[1.5, 2.5, 2.5])
kreate.ops.pose.bake_spring(object="Tail rig", bones="Tail*", start=1, end=60, frequency=2, damping=0.3)
```
It writes keys. frequency is how stiff, damping how soon it rests, gravity=0.3 lets it sag, cyclic=True is for a walk that repeats. Other numbers: undo, and run it again.

## Timing
```
kreate.ops.anim.keys_select_all(object="Rig")
kreate.ops.anim.keys_scale(object="Rig", frame=1, time=1.5)
kreate.ops.anim.keys_interpolation(object="Rig", interpolation="back", easing="out")
kreate.ops.scene.set_preview_range(start=10, end=40)
```
- They act on the selected keys. keys_scale: time=2 is half as fast, size=0.5 half the movement.
- interpolation takes constant, linear and bezier, or an easing: sine, quad, cubic, quart, quint, expo, circ, back, bounce, elastic, with easing= in, out or in_out.
- set_preview_range plays that stretch over and over; the video is the whole range still. on=False ends it.

## Bones that read well
```
kreate.ops.pose.rotation_mode(object="Rig", bones="Head", mode="euler")
kreate.ops.armature.bone_shape(object="Rig", bones="Hips", shape="circle", size=2)
kreate.ops.armature.group_add(object="Rig", name="Left", bones="*.L", color=(0.1, 0.4, 1))
```
"euler" keys a bone's turn as angles about X, Y and Z; "quaternion", as they come, goes the short way. armature.group_set(name="Left", visible=False) hides its bones.

## Sound
sound.add(path="C:/…/line.wav", frame=1) lays a .wav, .mp3, .flac, .ogg, .m4a or the sound of an .mp4 on the timeline; sound.set(sound="line", start=12, skip=0.5, length=3, volume=0.8, mute=False) changes it. It is heard as the scene plays and goes into the video. Which frame is a moment: 1 + seconds * fps.

## Working from a film
reference.add(path="C:/…/walk.mp4", location=(1, 0, 0), height=1.8, frame=1) stands a picture (.png, .jpg, .webp) or an H.264 film (.mp4, .mov) in the scene, facing the front, for the viewport only; it runs with the timeline. in_camera=True fills the scene camera's picture with it, to match a shot. reference.set(object="walk", opacity=0.5, depth="behind", speed=0.5) changes it. A phone's H.265 film has to be saved as H.264 first. Look at it with capture_viewport(frames=[1, 8, 16, 24]) and pose to what is seen.
