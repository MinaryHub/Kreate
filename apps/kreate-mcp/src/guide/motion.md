# People who walk, act and speak

A person made with object.add_human, or any skeleton whose bones have ordinary names, takes a movement out of a file. Keys land on the bones or the expressions, to be edited, undone and laid over one another as any others.

## A movement out of words
generate_motion(prompt="A person walks forward. They stop and wave with the right hand.", seconds=4) makes it and gives a file; then
`kreate.ops.anim.motion(object="Ann", path="…", start=1)`
- One sentence for each thing done, six at most, in English, each `seconds` long (1 to 10). Say what the body does and not why: "A person sits down on a chair, then crosses the arms", not "Ann is bored".
- seed=2, 3, ... is another movement for the same words: look at it, and take another when it is not right.
- It knows bodies and no things. Put the chair where the person sits down afterwards: bbox("Ann") at that frame.
- The words go to a free Space on Hugging Face, and nothing else does. It lends each computer a little time a day. When it lends no more, try later, or let the user make the movement on the Space's own page and take the .bvh it gives.

## A movement out of a file
path= takes motion capture (.bvh) and any .fbx, .glb, .dae, .usd or .kreate in which a skeleton moves: Mixamo, the CMU recordings, a game's library.
- Joints are matched by their names, whoever gave them; the steps are as long as the legs here, so the feet do not slide on a taller or a shorter body.
- place="here" (the default) goes on from where the person stands and the way they look, "recorded" is where the file has it, "on_the_spot" gets nowhere: for a walk that repeats, with object.follow_path to carry it.
- skip= and seconds= take a piece of it, speed=1.2 hurries it, blend=12 goes over from the pose before it in 12 frames.
- One after another: put the second at the frame the first ends in, with place="here" and blend=8.

copy_from= takes another skeleton's movement, whatever its size:
```
kreate.ops.object.add_human(name="Ann", gender=0, skeleton=True, expressions=True)
rig = "Ann Skeleton"
down, up, out = (-0.4, 0, -1), (-0.2, -0.3, 1), (-0.7, -0.3, 1)
for f, arm, hand in [(1, down, down), (13, (-1, -0.3, 0), up), (19, (-1, -0.3, 0), out), (25, (-1, -0.3, 0), up), (37, down, down)]:
    kreate.ops.pose.point_at(object=rig, bone="UpperArm.L", direction=(0.4, 0, -1))
    kreate.ops.pose.point_at(object=rig, bone="UpperArm.R", direction=arm)
    kreate.ops.pose.point_at(object=rig, bone="ForeArm.R", direction=hand)
    kreate.ops.anim.keyframe_insert(object=rig, frame=f, bones="*", what="rotation")
kreate.ops.object.add_human(name="Ben", gender=1, height=1.9, skeleton=True, location=(1.4, 0, 0))
kreate.ops.anim.motion(object="Ben", copy_from="Ann", start=9)
```

## A face that speaks
generate_motion(voice="C:/…/line.wav") hears a recording (.wav, .mp3, .flac, .ogg, .m4a, .mp4) and gives the face that says it; then
`kreate.ops.anim.face_motion(object="Ann", path="…", start=1)`
- mood= joy, anger, sadness, fear, disgust, amazement, cheekiness, grief, pain or outofbreath, or nothing for what is in the voice. speaker= Claire, James or Mark: whose way of speaking.
- It works on this computer, in about the time the recording takes, with a network of NVIDIA's that the user installs once: Object, Animation, Make Motion. Only they can say yes to its licence; ask them.
- path= also takes the table (.csv) that face capture on a phone writes. The face needs expressions of the ARKit names; add_human makes them. strength=0.8 is a quieter face.
- The voice goes on the timeline with it: kreate.ops.sound.add(path="C:/…/line.wav", frame=1), the frame the face starts at. It is heard as the scene plays and goes into the video.

Words and a voice go together: anim.motion moves the bones, anim.face_motion the expressions, each from its own start.

## Looking at it
A face is seen from near: object.add_camera(name="Close", location=(0, -0.9, 1.6), look_at=(0, 0, 1.6), focal_length_mm=85), then capture_viewport(camera=True, frames=[…]) at three or four moments. A body: frames at the first, the last and between, from the front and the side; feet on the floor, hands not in the body.
