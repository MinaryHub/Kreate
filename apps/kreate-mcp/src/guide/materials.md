# Materials, textures and UVs

## From the library
material="oak" on the line that makes an object, or on any object:
```
ball = kreate.ops.object.add_primitive(shape="uv_sphere", name="Ball", dimensions=(20cm, 20cm, 20cm), location=(0, 0, 0), on_floor=True, material="brass")
kreate.ops.object.shade_smooth(object=ball)
kreate.ops.material.apply_physical(object=ball, preset="car_paint_red")
```
Metals: steel stainless_steel brushed_steel aluminum aluminum_polished anodized_aluminum_black anodized_aluminum_red anodized_aluminum_blue anodized_aluminum_gold cast_iron chrome brass copper bronze gold titanium. Plastics: abs_white abs_black pla nylon polypropylene plastic_glossy_red plastic_glossy_black plastic_glossy_white plastic_matte_blue acrylic_clear polycarbonate_clear. Paint: car_paint_red car_paint_blue car_paint_black car_paint_white car_paint_silver powder_coat_black powder_coat_white. Wood: oak walnut maple pine cherry plywood mdf. Glass: glass_clear glass_frosted glass_tinted. Building: brick_red terracotta slate limestone plaster_white zinc oak_floor walnut_floor. Others: concrete marble_white granite ceramic_white rubber_black silicone leather_brown. They bring their pattern and, for measure, their weight.

A colour, a roughness or a picture set on one goes into its pattern: oak stained dark is still oak. All that wear it change; under a name of its own it is another one:
```
kreate.ops.object.add_primitive(name="Shelf", dimensions=(60cm, 20cm, 2cm), location=(0, 90cm, 0), on_floor=True)
kreate.ops.material.apply_physical(object="Shelf", preset="oak", name="Dark oak")
kreate.ops.material.set_properties(object="Shelf", color="#3B2416", roughness=0.35)
```

## Of your own
```
kreate.ops.material.new(object="Ball", name="Red lacquer", color="#8E1B1B", roughness=0.15)
kreate.ops.material.set_properties(object="Ball", coat=1.0, coat_roughness=0.05)
kreate.ops.object.add_primitive(name="Lamp glass", dimensions=(10cm, 10cm, 10cm), location=(40cm, 0, 0), on_floor=True)
kreate.ops.material.new(object="Lamp glass", name="Glow", color=(1, 0.9, 0.8), emission=(1, 0.75, 0.45), emission_strength=800)
kreate.ops.object.add_primitive(name="Third", dimensions=(10cm, 10cm, 10cm), location=(60cm, 0, 0), on_floor=True, material="Red lacquer")
```
- Colours are as a colour picker shows them. Real surfaces: nothing whiter than 0.9 or blacker than 0.03; metallic is 0 or 1; roughness 0.05 polished, 0.3 satin, 0.6 wood, 0.9 plaster.
- Clear glass: transmission=1, roughness=0, ior=1.5; thin=True for a pane without thickness. Skin, wax, milk: subsurface. Cloth: sheen.
- emission_strength is in nits: a screen 300, a lamp shade 1,000, a tube 10,000.
- One material on many objects: material="Name" when making them, or material.link(objects=[...], uid="Name"). Another for some faces: material.add_slot, select the faces, material.assign(slot=1), then set slot=1.

## Pictures and patterns
```
grain = kreate.ops.image.generate(kind="wood", output="color", size=1024, scale=3, color_a="#6B4423", color_b="#A9743F", name="Grain")
bumps = kreate.ops.image.generate(kind="noise", output="normal", size=1024, scale=12, strength=1.5, name="Bumps")
kreate.ops.object.add_primitive(name="Board", dimensions=(60cm, 20cm, 2cm), location=(0, 50cm, 0), on_floor=True)
kreate.ops.material.new(object="Board", name="Board wood", roughness=0.55)
kreate.ops.material.set_image(object="Board", map="base_color", uid=grain)
kreate.ops.material.set_image(object="Board", map="normal", uid=bumps)
kreate.ops.mesh.select(object="Board", action="all", mode="face")
kreate.ops.uv.project(mode="box", fit=False)
```
- kreate.ops.image.open(path="C:/pictures/tiles.png") reads a file, worth its uid. map= base_color, normal, roughness, metallic, occlusion, emission; metallic_roughness is one picture for both, as glTF packs them. A colour you give the material tints its picture; without one the picture shows as it is. A leaf or a person drawn on a clear ground is cut out by itself (alpha_clip=0 keeps the card).
- A folder of texture files, wood_color.jpg, wood_roughness.jpg, wood_normal.jpg: kreate.ops.material.open(path="C:/textures/wood", object="Board") makes the material and puts it on.
- image.generate: noise, voronoi, wood, marble, checker, bricks; every pattern tiles.
- UVs: uv.project(mode="box", fit=False) lays a picture on in metres, once every metre; fit=True fits it to the object; uv.smart_project or uv.unwrap (after mesh.mark_seam) for painting and characters; uv.transform(mode="scale", scale_u=3, scale_v=3) repeats it.
- Real surfaces with all their maps: search_assets(kind="material") and add_asset.
