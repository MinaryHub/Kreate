# Kreate

A 3D modelling, sculpting, parametric CAD, PBR rendering and animation
application written from scratch in Rust (`wgpu` + `egui`), with a built-in AI
assistant (Claude, Gemini, ChatGPT, EXAONE & Ollama) and MCP connector.

![Kreate parametric 2D sketch to 3D CAD workflow](screenshots/kreate-overview.gif)

## What it does

- **Model & Parametric CAD** — mesh editing (extrude, bevel, inset, loop cut,
  UV unwrapping & packing), parametric 2D sketching with dimensions and
  constraints, solid features (extrude up to a face, revolve, fillet, chamfer,
  shell, split, sheet metal with flanges), configurations of one part in
  several sizes, mechanical part generators (gears, bearings, shafts, ISO
  fasteners, pins, retaining rings, springs), non-destructive modifiers, and
  full undo history.
- **Engineering & 3D Printing** — drawing sheets kept in the scene and drawn up
  on screen, with third/first-angle views, sections, details, sizes, ISO 1101
  GD&T frames, a title block and a parts list, that follow their parts and go
  out as PDF or DXF; plus 3D print-bed volume checks and manifold mesh repair.
- **Architecture** — walls drawn by clicking their corners, in layers if wanted,
  that open for the doors and windows set in them; stairs, railings, columns,
  roofs and curtain walls, each with its real parts and materials. Storeys and
  grid lines, floor plans, elevations and sections on paper, schedules, and IFC
  for other building programs. The sun stands where it does at a place, a day
  and an hour.
- **Sculpt** — a full brush set (Clay Strips, Crease, Flatten, Snake Hook,
  Mask, Face Sets …), live 3D X-symmetry mirror preview, pen pressure, Voxel
  Remesh and dynamic topology.
- **People** — a person from the Add menu, drawn or made from scans of adults,
  with sliders for age, height and build, hairstyles that hang and move, ready
  to sculpt, to pose on a 51-bone skeleton and to animate with the 52
  expressions of face tracking. They move from motion capture files or from
  words, and speak a recording with an optional download.
- **Shade & Path-Traced Render** — a library of 146 materials with their
  pictures, weights and strengths, dragged onto parts or painted on single
  faces, where the look is kept apart from what a part is made of; procedural
  shader node graphs, real-time studio HDRI reflections, and a GPU compute path
  tracer with denoising that runs the exact same node graphs as the viewport.
- **Light** — lamps as they are bought, with their lumens and warmth, light
  setups in one click, and a window with all of them; lamps placed by clicking
  where the reflection goes, light linking, patterns in a beam, a physical sky,
  fog and white balance; and after a render a light mixer and a map of lux.
- **Rig & Animate** — armatures, IK, bone constraints, bone shapes and groups, a
  pose library, onion skin, breakdowns, Dope Sheet and Graph Editor with
  easings, sound on the timeline and in the video, reference films to work
  from, tails that swing after, and physics for rigid bodies, cloth, hair in
  the wind and fluids. Robots from URDF, and assemblies with joints, are posed with an
  armature, simulated with their motors, and written to URDF for robot
  simulators.
- **Built-in AI Assistant & MCP** — chat directly inside Kreate with **Claude**,
  **Gemini**, **ChatGPT**, **EXAONE**, or local **Ollama** (with in-UI API key
  management, tool-call traces, `@Selection` context, and one-click turn undo),
  or drive Kreate externally through `kreate-mcp`. Every AI edit runs through
  the same undoable operator pipeline as manual tools.
- **Files & Assets** — glTF (Draco and meshopt too), FBX and USD (rigged and
  animated), OBJ, COLLADA, STL, 3MF, PLY, OFF, STEP, URDF and DXF in; glTF, FBX,
  USD, USDZ, OBJ, STL, 3MF, STEP, IFC, URDF, PDF and DXF out; a STEP part keeps its
  exact surfaces from the one CAD program to the next; versioned `.kreate`
  project files; local folders, free assets from Poly Haven, ambientCG, NVIDIA
  and Objaverse, and models made from words or a picture with TRELLIS.2.
- **Shared Editing** — real-time collaborative scene editing through a built-in
  relay or standalone `kreate-relay`.

## Motion & Screenshots

| A House Drawn by Its Walls | A Roof, One Setting after Another |
|---|---|
| ![Walls clicked along the grid, then doors, windows and the roof](screenshots/draw-walls.gif) | ![A house whose roof changes its rise, its shape and its covering](screenshots/roof-settings.gif) |
| **One Part, a Table of Its Sizes** | **Meshing Helical Gearbox** |
| ![A pipe flange switched between three sizes](screenshots/part-sizes.gif) | ![Meshing helical gear train](screenshots/gears-motion.gif) |
| **A Person Walking, in Pose Mode** | **Long Hair in the Wind** |
| ![A walk cycle on a scanned person's skeleton](screenshots/person-walk.gif) | ![A person's long hair blown by gusts of wind](screenshots/hair-wind.gif) |

| Walls on a Grid, Storey by Storey | Floor Plan, Elevations & Schedules |
|---|---|
| ![A wall being drawn in plan, beside the storeys and the grid of the building](screenshots/15-draw-walls.png) | ![A sheet with a dimensioned floor plan, two elevations and the door and window schedules](screenshots/16-floor-plan.png) |
| **Architecture with Its Real Parts** | **An Interior, Path-Traced by Sun and Sky** |
| ![A garden house and the settings of its tiled roof](screenshots/10-architecture.png) | ![A living room lit by the afternoon sun, and the settings of its window](screenshots/11-interior.png) |
| **Engineering Drawing with Tolerances** | **Parameters & Configurations** |
| ![A sheet with a flange, its section, a detail, a datum and tolerances](screenshots/13-drawing-sheet.png) | ![A flange, its parameters and the table of its sizes](screenshots/14-configurations.png) |
| **Parts to Standards** | **Parametric 2D Sketch & Solid Features** |
| ![Frame profiles, a shaft with its key and bearing, screws, pins and rings](screenshots/18-standard-parts.png) | ![Parametric sketch and Extrude feature edit](screenshots/06-sketch-cad.png) |
| **Materials to Drag onto a Part** | **Lamps with Real Lumens & Warmth** |
| ![A table radio and the Materials window with the library](screenshots/19-materials.png) | ![A living room at dusk with its lamps on, and the Lights window](screenshots/20-lighting.png) |
| **Mechanical CAD & Studio Reflections** | **3D Print Bed Check** |
| ![Precision helical gearbox assembly](screenshots/01-mechanical.png) | ![A flange in the build volume of a printer and what the check says of it](screenshots/07-print-bed.png) |
| **Pose Library, Onion Skin & Sound** | **Animating beside a Film** |
| ![A walk in Pose Mode with the poses before and after it, and a voice on the timeline](screenshots/08-pose.png) | ![A walk keyed next to the reference film it follows](screenshots/17-reference.png) |
| **People from Scans, with Hairstyles** | **Hair & Wind** |
| ![Three people and the Person panel](screenshots/09-people.png) | ![Long hair in the wind and its settings in the Physics tab](screenshots/12-hair-wind.png) |
| **3D Sculpting with Live X-Symmetry** | **Path-Traced PBR & Shader Nodes** |
| ![An ogre sculpted from a scanned person, both sides at once](screenshots/05-sculpt.png) | ![Path-traced ceramics and Shader Editor](screenshots/02-rendered.png) |
| **Built-in AI Assistant (EXAONE / Claude / …)** | **Hard-Surface Edit Mode & UV Editor** |
| ![Built-in AI Chat and live script console](screenshots/03-ai-assistant.png) | ![Edit Mode and UV Editing workspace](screenshots/04-edit-mode.png) |

## Without a window

Kreate also renders, runs scripts and converts from a command line, for a
queue of jobs or a computer nobody sits at:

```sh
kreate scene.kreate --render picture.png --size 1920x1080 --samples 128
kreate scene.kreate --render shot.mp4 --frames 1-120
kreate scene.kreate --script changes.txt --save result.glb
kreate --voice line.wav --save face.csv    # a face that says it
kreate --help                      # every option
```

A render goes through the scene's camera and needs a graphics card, as the
window does. `kreatec` converts and checks files without one.

On Linux, Kreate needs the ALSA library to start. Every desktop has it; on a
server it may have to be installed: `sudo apt install libasound2t64` (Debian 12
and Ubuntu 22.04: `libasound2`).

## Layout

| Path | What it is |
|---|---|
| `apps/kreate` | The desktop application |
| `apps/kreatec` | Command-line companion: convert, inspect and check files without a GPU |
| `apps/kreate-mcp` | MCP server that lets AI clients drive a running Kreate |
| `apps/kreate-relay` | Standalone relay for shared editing |
| `crates/*` | Math, mesh, scene, operators, renderer, shaders, I/O, UI, collaboration … |

## Building

Requires Rust 1.94 or newer. On Linux, also the headers of ALSA:
`sudo apt install libasound2-dev`.

```sh
cargo run -p kreate --release      # the application
cargo run -p kreatec -- --help     # the command-line tool
cargo test --workspace
```

## Releases

Every change is recorded in [CHANGELOG.md](CHANGELOG.md); how versions are
numbered and cut is in [RELEASING.md](RELEASING.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
