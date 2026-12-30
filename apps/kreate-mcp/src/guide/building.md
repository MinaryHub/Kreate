# A whole building: storeys, grid, walls and its drawings

guide("architecture") has the rooms, doors, windows, stairs and roofs. This is what holds them together from floor to floor, and puts them on paper.

## Storeys and grid
```
kreate.ops.building.storey_add(name="1F", height=3, at_level=True, level=0)
kreate.ops.building.storey_add(name="2F", height=2.8)
kreate.ops.building.grid_add(axis="x", at=0, spacing=4, count=3)
kreate.ops.building.grid_add(axis="y", at=0, spacing=6, count=2)
```
- A storey is a name, a floor's level and a height, floor to floor. get_scene gives them as `storeys`, and the lines as `grid`. Lines across X are 1, 2, 3; across Y they are A, B, C.
- building.storeys_find() makes the list from the walls and rooms that are there already.
- building.storey_set(storey="1F", property="height", value="3.2") moves the storeys over it and what stands on them; building.storey_copy(storey="2F", count=3) makes more of it with all that is in it.

## Walls along a plan
A wall goes along the middle of its corners; one line for a whole outline, and one for each wall inside, on the floor of its storey:
```
kreate.ops.object.add_wall(name="Outside", path=[(0, 0), (8, 0), (8, 6), (0, 6)], closed=True, height=2.8, thickness=0.25)
kreate.ops.object.add_wall(name="Middle", path=[(4, 0.3), (4, 5.8)], height=2.8, thickness=0.12)
kreate.ops.object.add_wall(name="Bay", length=2.4, bow=0.5, height=2.8, thickness=0.2, location=(2, -2, 0))
kreate.ops.object.join_walls(objects=["Outside", "Middle"], reach=0.5)
kreate.ops.object.add_slab(name="Floor", outline=[(0, 0), (8, 0), (8, 6), (0, 6)], thickness=0.2, location=(0, 0, 0))
kreate.ops.object.add_door(object="Outside", name="Entrance", in_wall=True, location=(2, 0, 0))
kreate.ops.object.add_door(object="Middle", name="Between", in_wall=True, location=(4, 3, 0))
kreate.ops.object.add_window(object="Outside", name="South window", in_wall=True, width=1.8, location=(6, 0, 0))
```
- join_walls makes walls longer by up to `reach` so that they meet: a corner is mitred, and an end near the side of another wall stops at its face. Doors and windows stay where they are.
- bow bends a wall: how far its middle stands out from the straight line between its ends.
- layers= says what a wall or a room's walls are built of, from the outside in, in millimetres; they are then as thick as that, and plans, tables and IFC show each layer.
```
kreate.ops.object.add_wall(name="Shed wall", length=3, height=2.6, layers="Brick 102, Cavity 50, Insulation 100, Block 100, Plaster 13", location=(12, 0, 0))
kreate.ops.object.add_curtain_wall(name="Glass front", length=6, height=3, pane_width=1.2, foot_panel=0.6, location=(12, 6, 0))
```

## A stair through a floor
```
kreate.ops.object.add_slab(name="Upper floor", outline=[(0, 0), (8, 0), (8, 6), (0, 6)], thickness=0.2, location=(0, 0, 3))
kreate.ops.object.add_stairs(name="Up", shape="u", height=3, length=2.8, steps=17, location=(6, 3, 0))
```
A stair under a floor or a ceiling opens it by itself where there is no head room, and the opening goes along when the stair is moved.

## Sizes that follow a parameter
```
kreate.ops.design.parameter_set(name="storey_height", expression="3000")
kreate.ops.design.bind(kind="element", object="Up", parameter="height", expression="storey_height")
kreate.ops.design.bind(kind="element", object="Glass front", parameter="height", expression="storey_height - 200")
```
Any number of a wall, room, door, window, stair, slab or roof can be held like this, by the name it has in its add_ line. Expressions are in the scene's length unit (here mm) and in degrees. Changed by parameter_set, everything held is made again, doors and floors with it; design.unbind lets one go.

## Plans, elevations and sections
```
kreate.ops.sheet.new(name="Plans", paper="A2", views="plan 1F, plan 2F", scale="1:100", title="Floor plans", number="A-101")
kreate.ops.sheet.new(name="Elevations", paper="A2", views="front, right, section right 4", scale="1:100", title="Elevations", number="A-201")
```
- `plan 1F` is cut 1.2 m over that floor: walls filled where they are cut, doors with their swing, stairs with an arrow up, the grid with its circles, and the openings' sizes. `plan 1.2` is cut at a height of its own. `section right 4` is cut at X = 4 and seen from the right; its levels are written beside it.
- sheet.new() with a building in the scene and no views= makes a plan of every storey, two elevations and a section.
- Tables are views too: views="doors, windows, rooms, walls, quantities" is a sheet of schedules, counted from the scene. With one of them there, the plans mark each door and window D1, W1 as the table has it.
- Notes, more sizes, the title block, PDF and DXF: guide("drawings"). Look with get_sheet(sheet="Plans").

export_file to .ifc writes the building for Revit, Archicad and other BIM programs: storeys, grid, walls with their layers and openings, doors, windows, slabs, stairs, roofs, rooms and their quantities. Other objects go as plain shapes.
