# Things that exist already: models, materials, skies, files

Full of detail and with no measures to keep (a plant, food, an animal, a car, an old chair): look for it before building it. With measures to keep (a room, a shelf, a machine part): build it, that is quicker and right.

## Finding
search_assets(kind="model", query="wooden chair", thumbnails=true) shows the first six: choose by the picture. Nothing that fits? Fewer, plainer words ("chair"), then another source:
- polyhaven: the best there is, but few. ambientcg: materials and skies.
- nvidia: three thousand good ones in their real size: kitchenware, appliances, food, tools, boxes, crates, pallets, shelves, car parts, hospital and workshop machines, some furniture and plants. No people, no animals.
- objaverse: nearly everything, good and bad; people, animals, vehicles.
- polypizza: simple and light, many that move (animated=true). local: the user's own folders.

## Fetching
- A model: add_asset(kind="model", id=..., source=..., name="Chair", location=[1, 0, 0], height=0.9, wait=true). location is the middle of its foot. Files come in any size, so always say the height; except nvidia's, which come right. However many parts it has, it moves as one by its name. Look at it before going on: it may face another way.
- Several: leave wait out for all but the last; they are fetched side by side, and an answer after that tells what came. One more of the same is a duplicate, not another fetch.
- A material: add_asset(kind="material", id=..., objects=["Floor", "Wall*"], wait=true); then uv.project(mode="box", fit=False) on what you built, so that it lies in its real size: guide("materials"). For more things later: material.link(objects=[...], uid="its name").
- A sky: add_asset(kind="hdri", id=..., wait=true) lights everything, with its own sun: take yours out. It is weak beside lamps of your own, about 1 nit where it is white: world.set_properties(strength=...) raises it.
- credit_owed in an answer is what the licence asks to have said: pass it on to the user.

## Setting things out
Alike for what was fetched and what was built; here with stand-ins:
```
kreate.ops.object.add_primitive(name="Table", dimensions=(1.6, 90cm, 74cm), location=(0, 0, 0), on_floor=True, material="oak")
kreate.ops.object.add_primitive(name="Chair", dimensions=(45cm, 50cm, 90cm), location=(3, 0, 0), on_floor=True)
kreate.ops.object.add_lathe(name="Plate", points=[(0, 0), (8cm, 0), (13cm, 2cm), (12.6cm, 2.3cm), (7.8cm, 5mm), (0, 5mm)], segments=48, location=(3, 1, 0), material="ceramic_white")
for i, (x, side) in enumerate([(-40cm, -1), (40cm, -1), (-40cm, 1), (40cm, 1)]):
    facing = (0 if side > 0 else 180deg) + uniform(-6deg, 6deg)
    kreate.ops.object.duplicate(object="Chair", linked=True, children=True, name=f"Chair {i + 1}", location=(x, side * 75cm, pos("Chair").z), rotation=(0, 0, facing))
    kreate.ops.object.duplicate(object="Plate", linked=True, name=f"Plate {i + 1}", location=(x, side * 28cm, 0))
    kreate.ops.object.place_on(target="Table")
kreate.ops.object.delete(objects=["Chair", "Plate"])
```
- duplicate(linked=True, children=True) copies a thing with its parts and shares their meshes: a hundred cost what one does. place_on(target=...) stands the selected on top of a thing, or on the floor without one.
- What people set out is never quite even: turn each by a few degrees, leave a gap, vary the heights of plants.
- check_overlaps finds what stands in something else.

## What nobody has
- generate_model(prompt="a carved wooden owl", height=0.3), or image="C:/pictures/owl.png" with one object on a plain ground: made by AI in a minute or two, and an answer after that says it has come. Look at it from all sides.
- generate_height_map(prompt="oak bark") draws the relief of a surface: guide("sculpting").

## Files
- import_file(path, name, location, height) puts a file into the scene as add_asset does a model: glTF, FBX, OBJ, STL, USD, STEP, DXF and others.
- open_file closes the document that is open: only when the user asks for it.
- export_file(path) writes by the ending: .glb for the web and games, .usdz for phones, .fbx for other 3D programs, .step for CAD, .ifc for BIM, .stl or .3mf for printing. Glass is glass in .glb and .fbx; .usdz and .obj say how far it is seen through.
- A picture is no scene: kreate.ops.image.open(path=...), guide("materials"). To model or animate from one, or from a film: reference.add, guide("posing").
