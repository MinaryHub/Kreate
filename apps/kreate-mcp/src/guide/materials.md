# Materials, textures and UVs

## From the library
material="oak" on the line that makes an object, or on any object:
```
ball = kreate.ops.object.add_primitive(shape="uv_sphere", name="Ball", dimensions=(20cm, 20cm, 20cm), location=(0, 0, 0), on_floor=True, material="brass")
kreate.ops.object.shade_smooth(object=ball)
kreate.ops.material.apply_physical(object=ball, preset="car_paint_red")
```
- Metal: steel stainless_steel stainless_steel_316 brushed_steel steel_4140 steel_black steel_galvanized steel_weathering aluminum aluminum_brushed aluminum_polished aluminum_7075 anodized_aluminum_black (_red _blue _gold) cast_iron chrome brass copper bronze gold silver titanium titanium_6al4v magnesium nickel zinc lead.
- Plastic: abs_white abs_black abs_gray pla petg nylon polypropylene hdpe pvc pom_white pom_black ptfe peek resin_gray plastic_glossy_red (_black _white _blue _green _yellow _orange) plastic_matte_blue (_green _yellow _red) acrylic_clear acrylic_red acrylic_blue acrylic_frosted polycarbonate_clear polycarbonate_smoke. Composite: carbon_fiber carbon_fiber_matte fiberglass aramid.
- Paint: car_paint_red (_blue _black _white _silver _green _orange _yellow _gray) powder_coat_black (_white _gray _red _blue _yellow).
- Wood: oak walnut maple pine cherry ash beech birch teak mahogany ebony bamboo cork plywood mdf oak_floor walnut_floor. Glass: glass_clear glass_frosted glass_tinted glass_green glass_blue glass_amber glass_smoked mirror.
- Stone and building: concrete marble_white marble_black marble_green granite limestone travertine sandstone slate terrazzo asphalt ceramic_white ceramic_black tiles_white tiles_gray brick_red brick_white terracotta plaster_white.
- Soft: rubber_black rubber_red silicone tpu foam_gray leather_brown (_black _tan _white) fabric_linen fabric_white (_gray _navy _red) fabric_velvet denim felt. Light, to look like only: led_white led_warm led_red led_green led_blue screen_white.

They bring their pattern, their weight and their strength. A colour or a roughness set on one goes into its pattern, for all that wear it; under a name of its own it is another one:
```
kreate.ops.object.add_primitive(name="Shelf", dimensions=(60cm, 20cm, 2cm), location=(0, 90cm, 0), on_floor=True)
kreate.ops.material.apply_physical(object="Shelf", preset="oak", name="Dark oak")
kreate.ops.material.set_properties(object="Shelf", color="#3B2416", roughness=0.35)
```

## Made of one thing, looking like another
A part weighs what it is made of, however it is painted:
```
kreate.ops.object.add_primitive(name="Cover", dimensions=(20cm, 12cm, 4cm), location=(0, 130cm, 2cm), material="aluminum")
kreate.ops.material.apply_appearance(object="Cover", material="powder_coat_black")
kreate.ops.material.apply_appearance(object="Cover", material="brass", faces=[0, 130cm, 4cm])
kreate.ops.material.set_grain(object="Shelf", axis="y", scale=1.5)
kreate.ops.material.set_physical(material="Dark oak", density=720)
```
- faces= is a point on each face to paint, x, y, z after each other in the world: the whole flat or round side there is painted. material.clear_appearance takes looks off.
- set_grain turns wood and brushed metal along the part's x, y or z; else the grain runs along its length.
- set_physical: density in kg/m³, youngs_modulus in GPa, yield_strength and tensile_strength in MPa, poisson_ratio, thermal_conductivity, specific_heat, thermal_expansion in µm/(m·K). get_scene(compact=false) tells them.
- material.replace(material="Oak", with="walnut") changes it everywhere; material.select_objects(material="Oak") finds where it is; material.set_properties(material="Oak", ...) needs no part.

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
- emission_strength in nits: a screen 300, a shade 1000, a tube 10000.
- On many objects: material="Name" when making them, or material.link(objects=[...], uid="Name"). Another for some faces: material.add_slot, select the faces, material.assign(slot=1), then set slot=1.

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
- kreate.ops.image.open(path="C:/pictures/tiles.png") reads a file, worth its uid. map= base_color, normal, roughness, metallic, occlusion, emission; metallic_roughness is one picture for both, as glTF packs them. A colour you give the material tints its picture; else it shows as it is. A picture with a clear ground is cut out (alpha_clip=0 keeps the card).
- A folder of wood_color.jpg, wood_roughness.jpg, wood_normal.jpg: kreate.ops.material.open(path="C:/textures/wood", object="Board") makes the material and puts it on.
- image.generate: noise, voronoi, wood, marble, checker, bricks; all tile.
- UVs: uv.project(mode="box", fit=False) lays a picture on in metres, once every metre; fit=True fits it to the object; uv.smart_project or uv.unwrap (after mesh.mark_seam) for painting; uv.transform(mode="scale", scale_u=3, scale_v=3) repeats it.
- Real surfaces with all maps: search_assets(kind="material"), add_asset.
