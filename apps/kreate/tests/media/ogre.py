# The character of the sculpting picture: a Scanned Person made into an ogre,
# by its sliders first and then by brush strokes, each side at once.
kreate.ops.object.add_human(name="Ogre", model="scanned", gender=1, age=45, height=1.95, weight=0.65, muscle=1.0, african=0.2, asian=0.3, european=0.5, skin_color=(0.13, 0.20, 0.085), lip_color=(0.12, 0.10, 0.06), hair_color=(0.02, 0.02, 0.02), eye_color=(0.55, 0.28, 0.04), ear_point=1.3, ear_size=0.9, ear_out=1.0, jaw_width=1.0, jaw_depth=0.5, chin_width=1.2, chin_height=0.2, cheekbones=1.2, neck_width=1.0, neck_length=0.1, shoulder_width=1.2, v_shape=0.8, lower_lip_volume=0.7, face_age=0.5, eyebrows=1.0, skeleton=False)
kreate.ops.sculpt.deform_region(object="Ogre", action="push", center=(3.2cm, -12.8cm, 186.2cm), radius=2.8cm, amount=9mm, mirror_x=True)
kreate.ops.sculpt.deform_region(object="Ogre", action="push", center=(0, -13.4cm, 186cm), radius=1.8cm, amount=5mm)
kreate.ops.sculpt.deform_region(object="Ogre", action="move", center=(4.9cm, -9.4cm, 190.5cm), radius=2.4cm, offset=(1.2cm, -1.4cm, 2.6cm), mirror_x=True)
kreate.ops.sculpt.deform_region(object="Ogre", action="move", center=(6.1cm, -10.8cm, 193.1cm), radius=1.5cm, offset=(0.9cm, -0.2cm, 2.6cm), mirror_x=True)
kreate.ops.sculpt.deform_region(object="Ogre", action="move", center=(7cm, -11cm, 195.7cm), radius=1cm, offset=(0.4cm, 0.5cm, 1.8cm), mirror_x=True)
kreate.ops.sculpt.crease_path(object="Ogre", points=[(-3cm, -12.2cm, 188.6cm), (0, -12.4cm, 188.2cm), (3cm, -12.2cm, 188.6cm)], radius=9mm, depth=3mm)
kreate.ops.sculpt.crease_path(object="Ogre", points=[(-2.4cm, -11.6cm, 190cm), (0, -11.9cm, 189.7cm), (2.4cm, -11.6cm, 190cm)], radius=9mm, depth=3mm)
kreate.ops.sculpt.crease_path(object="Ogre", points=[(-1cm, -13.2cm, 187.4cm), (-0.8cm, -13.4cm, 185.6cm)], radius=6mm, depth=3mm)
kreate.ops.sculpt.crease_path(object="Ogre", points=[(1cm, -13.2cm, 187.4cm), (0.8cm, -13.4cm, 185.6cm)], radius=6mm, depth=3mm)
kreate.ops.sculpt.deform_region(object="Ogre", action="inflate", center=(4.8cm, -11.8cm, 179.6cm), radius=2.2cm, amount=4mm, mirror_x=True)
