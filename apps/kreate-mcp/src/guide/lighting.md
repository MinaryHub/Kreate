# Light, camera and pictures

Light is physical and the camera's exposure follows it, so give each lamp what the real one gives and let the exposure be. With no lamp and no sky picture, the scene stands in the studio chosen by the environment tool, which is right for a single product.

## Lamps
```
kreate.ops.object.add_primitive(name="Subject", dimensions=(1, 1, 1), location=(0, 0, 0), on_floor=True, material="oak")
kreate.ops.object.add_primitive(shape="plane", name="Floor", dimensions=(12, 12, 0), location=(0, 0, 0), material="concrete")
kreate.ops.object.add_light(kind="area", name="Key", location=(-2.5, -2.5, 3), look_at="Subject", intensity=3000)
kreate.ops.light.set_properties(object="Key", shape="rectangle", width=1.5, height=1.5)
kreate.ops.object.add_light(kind="area", name="Fill", location=(3, -2, 1.5), look_at="Subject", intensity=600)
kreate.ops.object.add_light(kind="spot", name="Rim", location=(1.5, 3, 3), look_at="Subject", intensity=2000, color=(1, 0.85, 0.7))
```
- intensity by kind: point and spot in candela (a 60 W bulb 70, a spot 500 to 5,000); area in nits (a soft panel 1,000 to 10,000; a bigger one gives more light and softer shadows); sun in lux (100,000 at noon, 10,000 low or hazy). 0 takes a usual value.
- An area light shines only the way it faces and blocks no other light. spread=60deg keeps it together like a softbox's grid (180deg is every way it faces). A rendered picture shows its panel when the camera looks at its front: visible_to_camera=False hides it and keeps its light. affect_specular=False takes it out of reflections.
- Three-point light: a key from the side and above, a fill of a fifth of it from the other side, a rim from behind.
- Sun and clear sky of a real place and time (a sky that was chosen stays):
```
kreate.ops.light.sun_position(latitude=37.57deg, longitude=126.98deg, month=10, day=3, hour=16, utc_offset=9)
```
- A sky of one colour: world.set_properties(color=(0.72, 0.82, 1), strength=7000), strength in nits: thousands beside a sun, a few indoors. A real sky: search_assets(kind="hdri") and add_asset; world.set_properties(rotation=90deg) turns it.

## Camera
```
kreate.ops.object.add_camera(name="Shot", focal_length_mm=50, location=(3.5, -4.5, 2.2), look_at="Subject", fit=True)
kreate.ops.scene.camera_set(camera="Shot")
kreate.ops.camera.set_properties(object="Shot", f_stop=4, focus_distance=dist(pos("Shot"), center("Subject")))
```
- fit=True moves it back or forth until all of the subject (and what hangs from it) is in a 16:9 picture; look_at="*" takes in everything there is, look_at=["Table", "Chair*"] those. 85 mm for products and portraits, 35 to 50 for scenes, 20 to 24 inside rooms, from 1.5 m up.
- f_stop=0 keeps everything sharp. exposure_compensation=1 is one stop brighter; auto_exposure=False uses f_stop, shutter and iso as on a real camera. orthographic=True, ortho_scale=3 for a drawing's view.

## Looking and rendering
- run_script(look=["camera"]) or capture_viewport(views=["camera"]) shows the shot in a second or two; look at that until it is right.
- render_image(path="C:/out/shot.png", camera="Shot", samples=128) writes the finished, path-traced picture: 128 samples are clean with the denoiser, 32 for a trial. .exr keeps all of the light. render.set_settings(width, height, samples, bounces, transparent_background, denoise) are the scene's own, which the user's Render button takes.
- Too dark or too bright means a lamp far from its real strength, or a sky of a few nits beside a sun. Everything grey: only the studio is lighting it; add a key light.
