# Drawing sheets: the parts on paper

A sheet shows the parts as they are: views, sections and details at a standard scale, with a title block and a parts list. It is saved with the scene and follows the parts when they change. (A 2D drawing a part is made from is another thing: guide("cad").)

## A sheet
```
kreate.ops.scene.units_set(length="mm")
kreate.ops.object.add_primitive(name="Plate", shape="cube", dimensions=(80mm, 50mm, 10mm), location=(0, 0, 5mm), material="aluminum")
kreate.ops.object.hole(target="Plate", size="M5", kind="counterbore", through=True, location=(30mm, 15mm, 10mm))
kreate.ops.object.hole(target="Plate", size="M5", kind="counterbore", through=True, location=(-30mm, 15mm, 10mm))
kreate.ops.sheet.new(name="Plate", paper="A3", landscape=True, projection="third", views="front, top, right, iso, section right 30mm", title="Plate", number="KR-001", material="6061-T6", general="ISO 2768-mK")
```
Then get_sheet(sheet="Plate"): the picture, and the number of each view and of each thing written. Views get 1, 2, 3 ... in the order they are named, and what is written goes on from there.

- views: front, back, left, right, top, bottom, iso; `section right 20mm` is cut at X = 20 mm and seen from the right, `section front` through the middle. A building's plans, and its door, window, room and quantity tables: guide("building"). Empty for what suits the scene.
- The views' overall sizes, and the holes with what they are (Ø5.5 THRU, ⌴ Ø10 ↧5.4) and where, are written without being asked for. sheet.set(id=2, property="sizes", value="false") leaves them out on a view.
- scale empty: the largest standard one that fits. objects="Plate, Bolt" draws those alone. sheet.each_part makes a sheet of each part in the parts list.

## Written on it
Points are in the world, on the parts: a corner, the middle of a hole, a point of an edge. What is tied to a hole or a corner goes with it. x and y are millimetres of paper from there to where the words go. view= is the view's number.
```
kreate.ops.sheet.add_size(view=5, kind="vertical", points=[(30mm, 25mm, 0), (30mm, 20mm, 4.6mm)], x=12, tolerance="±0.1")
kreate.ops.sheet.add_size(view=2, kind="horizontal", points=[(-30mm, 15mm, 10mm), (30mm, 15mm, 10mm)], y=30, text="<> CRS")
kreate.ops.sheet.add_datum(view=1, point=(10mm, -25mm, 0), y=-12, letter="A")
kreate.ops.sheet.add_tolerance(view=1, what="flatness", tolerance=0.05mm, point=(20mm, -25mm, 10mm), x=12, y=16)
kreate.ops.sheet.add_finish(view=1, ra=1.6, point=(-10mm, -25mm, 10mm))
kreate.ops.sheet.add_note(view=2, text="BREAK EDGES 0.3", arrow=True, point=(40mm, -25mm, 10mm), x=12, y=-10)
kreate.ops.sheet.add_detail(of=5, point=(30mm, 15mm, 8mm), radius=8mm)
```
- add_size: horizontal, vertical, aligned between two points; diameter and radius take the middle and a point of the circle; angle its corner and a point each way. `<>` in text= is the number. tolerance: `±0.1`, `+0.2 -0.1`, `10.2/9.9`, `H7`.
- add_tolerance: straightness, flatness, roundness, cylindricity, line_profile, surface_profile, parallelism, perpendicularity, angularity, position, concentricity, symmetry, runout, total_runout; round=True for a round zone, condition="most" for (M), datums="A, B".

## Changing it
```
kreate.ops.sheet.set(property="revision", value="B")
kreate.ops.sheet.set(property="scale", value="1:1")
kreate.ops.sheet.move(id=6, x=4, y=0)
kreate.ops.sheet.set(id=7, property="tolerance", value="+0.2 -0")
kreate.ops.sheet.remove(id=11)
```
sheet= names the sheet, the last one without it. sheet.set takes what list_operators(search="sheet.set") names; at= "120, 80" puts a view's middle there and "auto" back in line. After changes look again with get_sheet: words over lines or over each other are moved, and what is `lost` in it lost its part and is made anew.

export_file(path) to .pdf writes every sheet, a page each; to .dxf, or with sheet=, one of them, its sizes as real dimensions.
