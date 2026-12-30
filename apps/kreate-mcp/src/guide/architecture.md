# Buildings and rooms

Real sizes, in metres: a storey 2.7, a door 0.9 x 2.1, a window's sill 0.9, a table 0.74 high, a seat 0.45, a worktop 0.9, a corridor 1.2 wide. Walls, doors, windows, stairs and slabs stand on their location, the middle of their foot, run along X and face −Y; rotation=(0, 0, 90deg) turns one to run along Y.

## A room with openings
```
kreate.ops.object.add_room(name="Living", width=5, length=4, height=2.7, thickness=0.2, floor=True, ceiling=False)
kreate.ops.object.add_door(object="Living", name="Door", in_wall=True, location=(1.5, -2, 0))
kreate.ops.object.add_window(object="Living", name="Window", in_wall=True, width=1.8, location=(-1, 2, 0))
kreate.ops.object.add_window(object="Living", name="Side window", in_wall=True, location=(-2.5, 0, 0))
```
in_wall=True sets a door or a window into the wall of the active room or wall that is nearest its location, turned to it, and cuts the opening. object.set_in_wall does so for one that is already there; moved, it takes its opening along.

- width and length are the inside; outline=[(x, y), ...] gives a room or a slab any plan, its corners in order.
- ceiling=False keeps a room open to look into; add the ceiling for a picture taken inside.
- add_wall(length, height, thickness) for one wall; add_slab(width, length, thickness, outline), its top at location.
- skirting and cornice, on a room or a wall, are heights; a room has a skirting of 8 cm, which stops at its doors.
- object.arch_set changes one that was made: list_operators(filter="object.arch_set").

## Doors, windows, stairs and the rest
Each comes whole, with its materials on its parts: frame, architrave, hinges and handles on a door, sashes and double glazing in a window, a railing on stairs. Build none of these by hand; choose:
```
kreate.ops.object.add_door(name="Double", style="glazed", leaves=2, width=1.6, open=0.4, location=(20, 0, 0))
kreate.ops.object.add_window(name="Sliding", style="sliding", sashes=2, width=2.4, height=2.1, sill_height=0, location=(23, 0, 0))
kreate.ops.object.add_stairs(name="Up", shape="u", solid=False, height=2.8, length=4.48, steps=16, railing="both", railing_style="glass", location=(27, 0, 0))
kreate.ops.object.add_railing(name="Balcony", style="bars", length=3, location=(31, 0, 0))
kreate.ops.object.add_column(name="Column", style="fluted", diameter=0.4, height=3, location=(34, 0, 0))
```
- Door: style panelled, flush, glazed, half_glazed, louvred; panels up and panel_columns across; leaves; sliding; open 0 to 1; swing in or out; handle lever, knob, pull, none; casing is the architrave's width, 0 for none.
- Window: style fixed, casement, sliding, awning, hung; sashes; columns and rows of panes; sheets of glass; open.
- Stairs climb toward +Y: shape straight, l, u, spiral, with turn left or right. Twice a step's height and its depth come to 0.60 to 0.65: 16 steps of 0.175 by 0.28, a length of 4.48, for 2.8 m. solid=False is open treads, on stringers sides, centre or none.
- Roof: its eaves at location, its ridge along Y; kind gable, hip, shed, flat; covering tiles, slates, metal, plain; gutters; downpipes is how far down they go, the walls' height; end_walls the thickness of the gables under it; parapet round a flat one.
- Railing: style balusters, glass, bars; rise for one beside a ramp. Column: style plain, moulded, fluted, steel.

## A small house
```
kreate.ops.object.add_slab(name="Ground slab", width=9, length=7, thickness=0.2, location=(12, 0, -0.02))
kreate.ops.object.add_room(name="House", outline=[(-4, -3), (4, -3), (4, 3), (0, 3), (0, 1), (-4, 1)], height=2.7, thickness=0.25, location=(12, 0, 0), material="plaster_white")
kreate.ops.object.add_door(object="House", name="Front door", in_wall=True, location=(12, -3, 0))
kreate.ops.object.add_stairs(name="Steps", width=1.2, height=0.45, length=0.9, steps=3, railing="none", location=(12, -5, -0.2))
kreate.ops.object.add_roof(name="Roof", kind="hip", covering="slates", width=8.5, length=6.5, rise=1.6, downpipes=2.7, location=(12, 0, 2.7))
```

The slab lies a little under the room's own floor: two surfaces at one height show through each other in spots.

Storeys, a grid, walls along a plan, and floor plans on paper: guide("building").

## Furnishing
Look for models first (guide("assets")): search_assets and add_asset with a location and a height. Built by hand, keep each piece under one parent with its name, stand it on the floor with on_floor=True, against a wall with object.align, and keep 0.6 m to walk past and 0.9 m in front of doors. check_overlaps before showing it.

## Light and pictures
light.sun_position(latitude=37.57deg, longitude=126.98deg, month=6, day=21, hour=15) sets the sun of a place and a time, and a clear sky to go with it unless one was chosen. Indoors by day, let the sun in through the windows and add lamps where lamps would be. A wide lens (20 to 24 mm) at eye height, 1.5, level, shows a room: guide("lighting"). capture_viewport(views=["top"]) is the plan; scene.section_set(enabled=True, axis="z", offset=1.2) cuts it open at 1.2 m.
