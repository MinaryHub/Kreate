# Light, camera and pictures

Light is physical and the camera's exposure follows it, so give each lamp what the real one gives and let the exposure be. With no lamp and no sky picture, the scene stands in the studio chosen by the environment tool, which is right for a single product.

## Lamps
Lamps as they are bought, with their size, lumens and colour, and whole setups:
```
kreate.ops.object.add_primitive(name="Subject", dimensions=(1, 1, 1), location=(0, 0, 0), on_floor=True, material="oak")
kreate.ops.object.add_primitive(shape="plane", name="Floor", dimensions=(12, 12, 0), location=(0, 0, 0), material="concrete")
kreate.ops.light.setup(kind="three_point", target="Subject", lux=1500)
kreate.ops.light.add_fixture(fixture="track_spot", name="Accent", location=(2, -1, 2.8), target=(0, 0, 0.5))
kreate.ops.light.set_power(lights="Accent", lumens=1200)
kreate.ops.light.set_pattern(object="Accent", pattern="blinds", count=10)
kreate.ops.light.link(lights="Accent", objects="Subject", what="light", reach="only")
```
- setup kinds: three_point, product, rembrandt, butterfly, split, high_key, low_key, car, light_tent, warm_and_cold. The next one takes the place of the last.
- fixtures: bulb_60w, candle, globe_pendant, led_strip, downlight, gu10, track_spot, wall_washer, led_panel_60, led_panel_120, tube_t8, high_bay, street_led, softbox_90, strip_box, beauty_dish, fresnel, sun_noon, sun_golden, overcast, moon and more: one that is not there is answered with all of them.
- light.fill_room(target="Room", fixture="led_panel_60", lux=500) hangs as many as a room needs: 500 lux for an office, 300 a classroom, 100 a corridor.
- light.aim(mode="reflection", at=(..), normal=(..), eye=pos("Shot")) moves the active lamp until its reflection is at that place; mode light, rim or shadow (with shadow=(..)) the same.
- Your own: object.add_light(kind="area", name="Key", location=(..), look_at="Subject", intensity=3000), then light.set_properties(object="Key", width=1.5, height=1.5, temperature=4000). Point and spot are in candela, area in nits (a soft panel 1,000 to 10,000), sun in lux (100,000 at noon). temperature is in kelvin: 2700 a warm bulb, 4000 an office, 6500 daylight; 0 leaves the colour alone.
- An area light shines only the way it faces. spread=60deg keeps it together like a softbox's grid. visible_to_camera=False hides its panel and keeps its light; affect_specular=False takes it out of reflections.
- light.link with reach="only" has a lamp light those objects alone; what="shadow", reach="all_but" keeps an object's shadow out of its light; reach="all" undoes it.
- A spot throws a pattern: blinds, window, leaves, stripes, dots and others. light.set_picture(object="Accent", uid="Slide") has it throw an image, and a panel show one.
- light.mix(levels="Key = 1.5; Fill = 0.4 #ffd0a0; World = 0") sets many at once, by how many times as bright.

## Sun, sky and fog
```
kreate.ops.light.sun_position(latitude=37.57deg, longitude=126.98deg, month=10, day=3, hour=16, utc_offset=9)
kreate.ops.world.set_sky(elevation=-4deg, azimuth=250deg, haze=2, clouds=0.3, sun=True)
kreate.ops.world.set_fog(on=True, visibility=60)
```
- The first is the sun and the clear sky of a real place and time; a sky that was chosen stays. The second is a sky without a place, as bright as the real one: indoor lamps are lost beside it by day and tell at dusk.
- One colour: world.set_properties(color=(0.72, 0.82, 1), strength=7000), in nits: thousands beside a sun, a few indoors. A photographed sky: search_assets(kind="hdri") and add_asset; world.set_properties(rotation=90deg) turns it.
- Fog lets beams and shafts of light be seen: 100 m is a room's haze, 50 m thick fog; on=False clears it.

## Camera
```
kreate.ops.object.add_camera(name="Shot", focal_length_mm=50, location=(3.5, -4.5, 2.2), look_at="Subject", fit=True)
kreate.ops.scene.camera_set(camera="Shot")
kreate.ops.camera.set_properties(object="Shot", f_stop=4, focus_distance=dist(pos("Shot"), center("Subject")))
```
- fit=True moves it back or forth until all of the subject (and what hangs from it) is in a 16:9 picture; look_at="*" takes in everything there is, look_at=["Table", "Chair*"] those. 85 mm for products and portraits, 35 to 50 for scenes, 20 to 24 inside rooms, from 1.5 m up.
- f_stop=0 keeps everything sharp. exposure_compensation=1 is one stop brighter; white_balance=3000 makes a room lit by 3000 K lamps white rather than orange (6500 leaves it, 0 goes by the light there is); auto_exposure=False uses f_stop, shutter and iso as on a real camera. orthographic=True, ortho_scale=3 for a drawing's view.

## Looking and rendering
- run_script(look=["camera"]) or capture_viewport(views=["camera"]) shows the shot in a second or two; look at that until it is right.
- render_image(path="C:/out/shot.png", camera="Shot", samples=128) writes the finished, path-traced picture: 128 samples are clean with the denoiser, 32 for a trial. .exr keeps all of the light. render.set_settings(width, height, samples, bounces, transparent_background, denoise) are the scene's own, which the user's Render button takes.
- Too dark or too bright means a lamp far from its real strength, or a sky of a few nits beside a sun. Everything grey: only the studio is lighting it; add a key light.
