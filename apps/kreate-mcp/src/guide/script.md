# Scripts

One run_script holds a whole step of the work: up to 5,000 operator lines, each a step the user can undo. The language is a small Python; every operator is `kreate.ops.<family>.<name>(name=value, ...)`.

```
TOP, LEG = 0.74, 45mm

def leg(x, y):
    return kreate.ops.object.add_primitive(shape="cylinder", name="Leg", dimensions=(LEG, LEG, TOP - 3cm), location=(x, y, 0), on_floor=True, material="steel")

table = kreate.ops.object.add_primitive(name="Table", dimensions=(1.4, 0.7, 3cm), location=(0, 0, TOP - 1.5cm), material="oak")
for x in (-0.62, 0.62):
    for y in (-0.28, 0.28):
        kreate.ops.object.parent_one(child=leg(x, y), parent=table)
print(size(table), bbox(table).max.z, objects("Leg*"))
```

## Values
- Numbers are metres and radians. A unit converts: 20mm, 2cm, 0.5in, 2ft, 45deg.
- (x, y, z) for a place, a size or a turn. A colour is (r, g, b) from 0 to 1 as a colour picker shows it, or "#C04020". A choice is its name: shape="cylinder". A list of coordinates may be flat or nested: points=[(0, 0), (1, 2)].
- True, False, "text". A parameter given None is left out.

## The language
Names, for, while, if/elif/else, def with defaults and return, comprehensions, lists, dicts, slices, f-strings, +=, sorted, enumerate, zip, range, min, max, sum, len, abs, round, any, all, str, math functions with or without `math.`, clamp, lerp, dist. Chance: uniform, randint, choice, gauss, shuffle, sample; seed(1) gives the same every time. vec(x, y, z) adds, scales and has .x .y .z. There are no classes, files or try.

An operator line is worth the name of the object it made or acted on; image.open and image.generate give the image's uid. "$last" in a line is the object made last.

## What a line acts on, and what it makes
- object="Name" or objects=["A", "B"] on any line: what it acts on, the last one the active one. No select lines are needed. Leave it out and the line acts on what is active, which after a line that makes something is what it made.
- A line that makes an object also takes: name, location, rotation, scale, dimensions, look_at (an object's name, several, "*" for everything, or a place), material (one in the document, or of the library: guide("materials")), parent, collection.
- Names are unique: a second "Leg" becomes "Leg.001". Use what the line returns, or objects("Leg*").
- mesh.* and uv.* lines work on the selected elements in edit mode, armature.* lines on a rig's bones and pose.* lines on how they stand: each enters its mode by itself, and an object.* line leaves it.
- An operator that sets something already there (set_transform, material.set_properties, light.set_properties, camera.set_properties, curve.set, ...) keeps what is not named. Any other takes its defaults.

## Questions about the scene
Answered when the line is reached, in world metres: bbox("Table") with .min and .max, size("Table"), center("Table"), pos("Table"), rot("Table"), exists("Table"), objects(), objects("Leg*"), selected(), active(), param("width"), material("Oak") and image("oak.jpg") for their uids. print(...) puts a value in the answer.

```
for n in objects("Leg*"):
    kreate.ops.object.set_dimensions(object=n, dimensions=(50mm, 50mm, size(n).z))
vase = kreate.ops.object.add_primitive(shape="cone", name="Vase", dimensions=(12cm, 12cm, 25cm), location=(0, 0, bbox("Table").max.z), on_floor=True)
```
(on_floor=True stands a primitive on its location instead of round it.)

## When something is wrong
The whole script is looked over before any of it runs: a name, an operator or a parameter that does not exist is told for every line at once, and nothing has happened. A line that fails while it runs stops the script there. Either way send only `fix=[{"line": 7, "text": "..."}]` with the lines as they should be: they are put in, what ran is undone and it runs again from its start.
- "cancelled" or "nothing changed" means the line had nothing to work on: most often the wrong object, or no face selected.
- atomic=true undoes everything if a line fails. dry_run=true tries, reports and undoes.
