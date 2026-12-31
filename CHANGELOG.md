# Changelog

Every release of Kreate, newest first. The format is
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the numbers follow
[Semantic Versioning](https://semver.org/) — see [RELEASING.md](RELEASING.md)
for what each part of a number promises and how a release is cut.

Write what changed under **Unreleased** as it lands, in the words a user would
use; `scripts/release.sh` turns that section into the next release.

## [Unreleased]

## [0.37.0] - 2026-12-31

### Added

- **A Materials window** (Object ▸ Material, or Materials in the CAD and Architecture tools) with a picture of every material: what is in the design, a library to browse by kind or search, favourites, and materials of your own that are there in every file.
- **Drag a material** from it onto a part in the view or a row in the outliner. The part shows it before you let go. **Paint** puts the chosen one on part after part; a right click takes up the one under the pointer.
- **What a part is made of and what it looks like are kept apart.** An appearance goes on over the material, so a walnut cabinet painted red still weighs what walnut does. Clear Appearance shows the material again.
- **Paint a single face**: choose Faces and click it. The whole flat or round side takes the appearance, on solid parts too, and keeps it when the part changes.
- **Over 80 new materials**, 146 in all: engineering plastics and alloys, carbon fibre and aramid, woods, stones, tiles, fabrics, leathers, coloured glass, and lights.
- **Physical properties**: density, stiffness, yield and tensile strength, heat conduction, specific heat and expansion for the library's materials, as typical handbook values, to be set for your own.
- **Grain direction and size** for wood, brushed metal and the other patterns, part by part.
- Replace a material everywhere, duplicate or delete it, select all that has it, and remove the unused ones.

**Lighting**

- **A Lights window** (Render ▸ Lights) with every lamp of the scene and the sky in one list: switch each off and on, see one alone, and set its brightness in lumens, its warmth and its colour.
- **39 lamps as they are bought** (Add ▸ Light): bulbs, downlights, office panels, tubes, LED strips, street lamps, softboxes, theatre spots, the sun and the moon, each with its size, lumens and colour temperature.
- **Ten light setups** in one click, such as Three Point, Rembrandt, Product and Car, round whatever is selected and as large as it is.
- **Light a Room** hangs as many lamps as a room needs for the lux you ask for.
- **Place a lamp by clicking** where its reflection, its light, its rim or its shadow is to be. It follows the pointer until you let go.
- **Light linking**: a lamp can light some objects and leave others alone, and the same for its shadows.
- **A light mixer beside a finished render**: make each lamp brighter, dimmer, another colour or alone, without rendering again, and put the mix on the scene when you like it. An OpenEXR has each lamp's light in a layer of its own.
- **A map of lux** over a finished render, to see where a room is too dark.
- **A sky worked out from the air** that goes with the sun, from noon to dusk, with haze and clouds, and **fog** in which beams of light show.
- **Patterns and pictures in a spot's beam**: blinds, window panes, leaves and more, or an image of your own. A panel can show a picture too, as a screen does.
- **White balance** on the camera, in kelvin, so that a room lit by warm bulbs need not come out orange. At 0 it goes by the light there is.

### Changed

- **Area lights look in the Rendered view as they do in a render**, with soft light and reflections in the shape of the panel. They were drawn as points before.
- The sun of a place and time has the brightness and the colour the air leaves of it, and its sky goes from blue to red as it sets.

### Fixed

- **Kreate can be closed while it renders.** The question whether to save was asked but not shown while the window still had a frame to draw, as it always has during a render, and everything stood still behind it. The same goes for the windows that open and save files. The window now goes at once, and the files a render has written are whole, a video too.
- Rendering a scene with nothing in it gives a picture of its background. It ended in an error.
- A drawing sheet's views stay large when a section, a detail or schedules are on it too: they go wherever the paper has room, and a section beside the view it is cut from. A house with its schedules on one sheet came out at 1:1000 and partly off the paper; it comes out at 1:100 or 1:200.
- **Metal in the Material Preview and the Rendered view shows what is around it without stripes.** A reflection now shows only what its ray really meets, and is smoothed on brushed metal, so it comes much nearer to the path-traced picture.
- The floor grid no longer shows through a reference picture or film that stands before it.
- The last step's panel (F9), the tool rail and the cards in the view stay under the windows opened over them, such as Drawing Sheets.
- The Print Bed check says how large a part made of features is and whether it fits. It said nothing of one before.

## [0.36.0] - 2026-12-30

### Added

**Drawings and parts**

- **Drawing sheets are kept in the scene** and drawn up on screen (Mechanical ▸ Drawing Sheets). Lay out views, sections and round details, drag them over the paper, and click on the parts to write sizes, tolerances, datums, surface finishes and notes. There is a title block and a parts list. A sheet follows its parts when they change, and goes out as PDF or DXF, where its sizes are real dimensions.
- **Extrude up to** a face, a plane or a distance from one.
- **Fillets whose radius changes** from one end of the edge to the other.
- **Shell by clicking** the faces to take off.
- **Split a body** in two, along a plane or one of its faces.
- **Flanges for sheet metal**, one edge at a time, each with its own height and angle.
- **Patterns repeat the features you choose**, so a second pattern repeats a whole row of holes.
- **Configurations**: one part in several sizes, in a table under the parameters. A size can leave a feature out.
- **More standard parts**: countersunk, button-head and set screws, dowels and parallel pins, retaining rings, O-rings, and slotted aluminium profiles.
- **Standard parts, sheet metal and drilled parts keep their exact round surfaces in STEP.** Springs, and helical, bevel and worm gears, still go out as flat faces.
- **CAD and Architecture workspaces**, each with its tools in a row of their own.

**Buildings**

- **Draw walls by clicking their corners** (Architecture ▸ Draw Walls). They catch on other walls, on the grid and on right angles, and become a room when they close.
- **Join Walls** makes one wall of those that nearly meet. Walls can be curved, and **floors open for the stairs** that go through them.
- **Storeys and grid lines**, in the Scene tab. A storey can be copied upwards with everything on it, and what stands on a storey moves with it.
- **Floor plans, elevations and sections on paper**: cut walls hatched, door swings, stair arrows, rows of sizes, grid lines, levels, and rooms with their names and areas.
- **Schedules of doors, windows and rooms, and tables of quantities**, as views on a sheet. Doors and windows are numbered to match.
- **Walls in layers** (structure, insulation, finish), and **curtain walls**.
- **IFC export**, for other building programs: storeys, walls, doors, windows, rooms and their quantities.
- **Parameters drive a building too**: tie a room's, a wall's or a window's size to a design parameter.

**Animation**

- **Sound on the timeline.** Add ▸ Sound lays a recording there, drawn as a wave. It is heard as the scene plays and as you drag through it, and goes into the MP4. A voice made into a face with Make Motion is put there as well.
- **Reference pictures and films.** Add ▸ Reference Picture or Film stands a picture or an H.264 MP4 or MOV in the scene to work from, or fills the camera's picture with it. A film runs with the timeline. References are never rendered.
- **Drop a picture, a film or a sound on the window** to add it.
- **Onion skin**: the frames before and after, faint, round the current pose.
- **A pose library**: keep a pose under a name and put it back, wholly or in part, on either side.
- **A breakdown slider** that keys a frame between two poses, nearer the one or the other.
- **Copy, paste and stretch keys** in the Dope Sheet and the Graph Editor: Ctrl+C, Ctrl+V, Ctrl+Shift+V for the other side, and S.
- **Easings** (sine to expo, back, bounce, elastic), and curve handles that can be longer or turned one at a time with Alt.
- **Bones that swing after what they hang from**, for tails, ears and coats, written as keys.
- **Shapes and colored groups for bones**, so a rig is easier to pick and to read. Groups can be hidden.
- **Bone rotation as X, Y and Z angles**, or as a quaternion, whichever is easier for the shot.
- **Keys for a camera's** focal length, focus distance and aperture, **and for how strongly** IK and bone constraints act, so a hand can take hold of a thing and let go.
- **Only Selected Bones** shows just the chosen bones' keys, and a **preview range** plays a part of the scene over and over.

**For AI assistants**

- `get_sheet` shows a drawing sheet as it comes out on paper, and there are guides to drawings, standard parts, buildings and an animator's tools.

### Changed

- **Auto Key keys face expressions** too.
- **Drawing scales** now include 1:30, 1:60, 1:300 and 1:600.
- **The overlays menu stays open** while you switch several of them.
- **What an export could not hold is said in words**, in place of a number of notes.
- **On Linux, Kreate now needs the ALSA library** (`libasound2`), which every desktop has.
- **The `.kreate` format is now 1.6**, for sounds, reference films and what else is new here. Older versions of Kreate open these files, and keep what they do not know.

### Fixed

- **An exact part could turn into flat triangles without a word**, after a Shell over rounded edges or a Fillet that was too large. The step that cannot be made says so, and the part stays exact.
- **Hole sizes were missing from a drawing** when the part's edges were rounded.
- **A door between two rooms** opened only one of the two walls.
- **The parts list** gave the same screw a line for each copy, and weighed parts without a material as water.
- **The Graph Editor changed the wrong curve of a bone's rotation**: choosing X changed W.
- **The Bone tab crashed** on a bone with a Copy Transforms or a Child Of constraint.
- **A wall with a door or a window in it** had an orange line round one of its faces, as if it were selected. So had parts joined or cut, and a mesh left with something selected in Edit mode.
- **A section through a hollow part** could be filled where it should be open.
- **A copy of a parametric part** stayed tied to the original's sketches. It now has its own.
- **Moving a feature in the list** lost the parameters it was tied to.

## [0.35.1] - 2026-12-29

### Fixed

- **A room's floor, ceiling, doors and windows were listed twice** in the Outliner, under the room and beside it, until the file was saved and opened again. So were the parts of a model brought in under one name.

## [0.35.0] - 2026-12-29

### Added

- **Doors, windows, stairs, railings, columns and roofs as they are built**, in place of plain blocks. Each has its real parts, with a material on every part:
  - **Doors** have an architrave, hinges and handles. They can be panelled, flush, glazed, half glazed or louvred, hung or sliding, with one leaf or more, and stand open.
  - **Windows** have sashes and double glazing. They can be fixed, casement, sliding, awning or hung, and stand open, with an architrave and a board inside.
  - **Stairs** can be straight, turn at a landing in an L or a U, or go round a pole. They are of concrete under boards, or open treads on stringers, with a railing on either side or both.
  - **Railings** have posts on base plates and a handrail, with balusters, glass or bars between, and can go up a ramp.
  - **Columns** can be plain, moulded, fluted, or a steel H-section bolted down.
  - **Roofs** have clay tiles, slates or sheet metal with standing seams, and boards, gutters, downpipes, end walls and a parapet.
- **Skirting boards and cornices** on rooms and walls. A skirting stops at the doors.
- **Stairs give their riser, going, pitch, and two risers and a going**, and rooms the length of their skirting, in the Architecture panel.
- **Eight building materials** in the library: red brick, clay tile (Terracotta), slate, limestone, white plaster, zinc, and oak and walnut floorboards.
- **TRELLIS.2 makes a model from words or a picture**, in finer detail than TRELLIS did and with metal and roughness of its own. It needs a free Hugging Face account's token, in Assets ▸ Made by AI, which is enough for about one model a day. The picture is first trimmed to the object, so that a small thing in a large picture keeps its detail. When it cannot make one, the older TRELLIS does, as before.
- **Compressed glTF files open**: meshes packed with Draco or meshopt, meshes kept in small whole numbers (quantized), and WebP and KTX2 pictures, as most models made for web pages and games have them. Such files used to be refused. A size that was hidden in an object's scale to save space is put back into the mesh, so the object comes in at a scale of 1.
- **WebP and KTX2 pictures** can be opened as textures.

### Changed

- **New rooms, doors, windows and stairs come with more on them**: a room has a skirting and a floor of oak boards, a door and a window an architrave, stairs a railing. Set the size to 0, or the railing to None, to leave one out. What is in a file you made before stays as it is until you change one of its settings; it is then built anew, with these parts.
- **The Architecture panel shows only the settings that do something** for the style chosen.
- **Doors, windows, roofs and the like are drawn by their outlines in the viewport**, not by every small face, and the lines grow faint where they lie close together, as on a tiled roof seen from afar.
- **A glTF file that needs something Kreate cannot read says what it is by its name**, and one that only asks for a material effect Kreate does not know opens without it.

### Fixed

- **A long message in the status bar was written over the object counts** on its right in a narrow window. It is now cut short, and shown whole under the pointer.

## [0.34.0] - 2026-12-28

### Added

- **NVIDIA's free models in the Assets browser**: choose NVIDIA SimReady for over 3,000 things in their real size: kitchenware, appliances, food, tools, boxes, shelves, warehouse and workshop equipment, car parts, some furniture and plants. No account is needed. They may be changed and sold; their licence, CC-BY 4.0, asks you to name NVIDIA. A model comes in with its parts named, so that a door or a drawer can be moved. The physics settings NVIDIA made for simulators are left out. AI assistants find them too, with the source `nvidia`.
- **Hairstyles for people**: Hair in the Person panel gives a person short, bob, long or curly hair, which hangs from the scalp, lies on the head and the shoulders, and takes the hair color. How it looks and moves is in the Physics tab, and it can be made to grow elsewhere by painting the vertex group Hair.
- **Hair can be styled**: combed one way or parted, cut level, shorter here and there, curled, clumped into locks and frizzed. Children fill in many more strands between those that are simulated, and cost the bake nothing.
- **Wind**, with Gusts, under Scene Physics in the Physics tab. It carries hair along, and particles that have Drag. Cloth does not feel it yet.
- **AI assistants and scripts** have `object.add_hairstyle`, the new hair settings in `physics.particles_set` and the wind in `physics.world_set`, and assistants a new guide for hair.

### Changed

- **Hair is worked out anew.** It keeps its length, bends by how stiff it is, lies on the body and the clothes and slides over them, takes up room of its own, and holds on to itself. Its roots go with a body that is posed or changes its shape; they used to stay where it was at rest. Hair that was baked before looks as it did until it is baked again, and then hangs differently.
- **Hair with Dynamic on hangs before it is baked**, and goes along with the body, where it used to stand straight up.
- **Hair is drawn as round strands** that taper towards the tip, and a bake with hair makes a smaller file. Kreate 0.33 and older do not read hair baked in this version.

### Fixed

- **USD files came in without their materials**, or with one part's look on another, where they are put together from several files that name one another, as Omniverse and most studios write them.
- **Large binary USD files were refused** as damaged when they held many alike things.
- **A USD part was tinted by its display color** under the material it wears. That color shows only where there is no material, or where the material asks for it.
- **USD pictures that come in tiles** (`<UDIM>`) are read, and laid side by side as one.
- **USD materials from Omniverse** keep their paint color, the strength of their bumps, and their glass.
- **Hair painted with a vertex group had fewer strands than asked for.**

## [0.33.1] - 2026-12-28

### Changed

- **Made by AI says where your Hugging Face token goes**: it is kept on your computer, and sent along to the Space that makes the model or the height map. The window used to say only the first.

## [0.33.0] - 2026-12-28

### Added

- **Scanned people** (Add ▸ Scanned Person): a second model for a person, made from Google's GNM, which was measured from scans of adults. The face, the lids, the ears, the teeth and the hands are finer, and the 52 expressions are the scans' own. It stands dressed, and has the sliders, the skeleton, the materials and the expression names a drawn person has. It is always an adult; for a child, and for all people so far, the drawn model stays.
- **Individuals**: each Individual number of a scanned person is somebody else, with a face and a build of their own, and Difference says how far from the average, up to a caricature. The same number is always the same person.
- **Model** in the Person panel turns a drawn person into a scanned one and back. The pose, the place, the expressions and the materials stay; what was sculpted or painted on the old mesh does not.
- **Robots and assemblies move by their own strength**: Object ▸ Physics ▸ Simulate Robot, or the Robot section of the Physics tab, gives every joint a motor that follows its keys or its pose as hard as its effort and velocity allow, and every part its weight. A weak arm sags, a fast one overshoots, and a hand picks a thing up by friction alone. The base is fixed or free, a joint can be left without a motor, and Bake to Keys keeps what came out. It works for a robot from a URDF file and for any parts joined in Kreate.
- **A joint's properties** can be changed in the Inspect tab: its limits, the strength and speed of its motor, damping, friction, and Loose for a joint that swings.
- **An assembly with joints is written to URDF as a robot**, with its weights, limits, motors and collision shapes, so that it can be simulated in Newton, MuJoCo, Isaac or ROS. In Newton, test machines written this way move as they do in Kreate. Cylindrical, pin-slot and ball joints are written as several simple ones, and what URDF cannot say is noted.
- **Motion from a file**: Object ▸ Animation ▸ Make Motion puts a recorded movement on a person, or on a skeleton of your own. It takes motion capture (.bvh) and any FBX, glTF, COLLADA, USD or Kreate file in which a skeleton moves. The joints are matched by their names, the steps are as long as the legs, and what lands on the bones is ordinary keys to edit. It can go on from where the person stands, or stay on the spot.
- **Motion from words**: write "A person walks forward. They stop and wave." in the same window. The words go to a free Hugging Face Space that runs NVIDIA's Kimodo, when you press Make and not before, and the movement comes back in half a minute or so. Another Variation is another movement for the same words.
- **A face that speaks a recording**: choose a .wav, .mp3, .flac or .ogg file, and a person's face says what is in it, in the mood that is heard or one you choose. This is done on your computer by NVIDIA's Audio2Face-3D, which is not part of Kreate: the window fetches it once, some 850 MB, when you have accepted its license, and removes it again when you ask. The table that face capture on a phone writes works too, with nothing to fetch. Kreate plays no sound; add the recording to the finished video.
- **`kreate --voice line.wav --save face.csv`** does the same without the window.
- **AI assistants and scripts** have `physics.robot_set`, `robot.joint_properties`, `anim.motion` and `anim.face_motion`, assistants a tool to make movements with, `generate_motion`, and there are two new guides, for robots and for people who move and speak.

### Changed

- **Cloth is worked out anew.** It keeps its size where it used to stretch, badly so when it hung from its corners; it comes to rest, where it used to tremble for ever; it is carried along by what moves under it; and with Self Collision on, its folds lie on one another, though a few spots of a crumpled cloth can still go through. How stiff it is hardly depends on how fine its mesh is any more. A cloth baked before looks as it did until it is baked again, and then hangs a little differently.
- **A large cloth is baked on the graphics card**, whoever made it, and a small one on all cores of the processor. A cloth of 40,000 points is done in a third of the time, and with Self Collision in less than a tenth. Where the card cannot, the processor does it.
- **Cloth and soft bodies touch a body as it is posed**, walking or changing its shape, and a cloth that has moved. They used to touch it as it was at rest. A pinned edge follows the pose as well.
- **Rigid bodies are baked about twice as fast** when there are many of them: 1,000 falling boxes in 8 seconds, where it took 15.

### Fixed

- **A dense model is not hidden by its own edge lines**: with the wireframe overlay on, a person or a scan seen from a few metres was a flat dark figure, and a flat orange one while selected. The lines of a smooth surface now thin out as they crowd together and come back as you move in; a part's own edges and the outline of what is selected stay. In Edit Mode every edge shows, as before.
- **Friction between rigid bodies was up to ten times too strong**, so that boxes stuck to slopes they should slide down. A simulation that leaned on that needs a higher Friction now.
- **A ball on a box rolled backwards**, because it was held at its top.
- **Joints made in Kreate were lost in a URDF file**, where every part was written as fixed to the next. A joint without a stated strength was written as one with none, which a simulator takes for a dead motor, and a slide without limits as one that is locked.

## [0.32.0] - 2026-12-27

### Added

- **Your own pictures in a sculpt brush**: pores, wrinkles, scales or cloth, chosen in the brush's Alpha list from the document's images or from a file. White is where the brush does most.
- **Sculpting a shape key**: with a key active, Sculpt mode shapes that key and says so, and the basis stays as it is. Keys can be added and chosen without leaving the mode.

### Changed

- **AI assistants and scripts** shape a posed body where it is seen: `get_mesh` gives a vertex's place as seen, and beside it the one at rest that edit mode works on. `sculpt.*` lines on an object with a shape key active go into that key.

### Fixed

- **The sculpt brush missed a posed body**: on a raised arm it shaped the place where the arm is at rest. It shapes what is under the pointer, and symmetry shapes the other side's same spot, however that side is posed.
- **Sculpting an expression changed the face itself**, with the key as well as without it.
- **Dynamic topology cut and moved what was masked**, and threw the mask and the face sets away. What is masked or hidden stays as it is, and masks and face sets come through the cuts. Front Faces Only and the brush's picture work with it too.
- **A brush's picture lay turned on the surface**, at another angle in every view. It stands upright as you look at it, and is mirrored where the stroke is.
- **A hidden face set was drawn all the same** in Sculpt mode, and the brush stopped at it. The pointer goes through hidden faces in Edit mode as well.
- **The view flickered while an animation played.** The whole floor went dark for a moment whenever a foot dipped into it, and the grid, the edges, the selection outline and the soft shadow on the ground shook, or flashed through a floor lying on the ground. What stands still in the scene stands still in the picture, in every shading mode.
- **The soft shadow on the ground came through a floor a little above it** in an orthographic view.

## [0.31.1] - 2026-12-27

### Fixed

- **A damaged STEP file could be read without end**, now and then, when two things in it had the same number. It is read as far as it can be, or refused with the reason.

## [0.31.0] - 2026-12-27

### Added

- **People**: Add ▸ Person puts one in, standing in a plain suit, with eyes, lashes, teeth and tongue. The Person panel sets age from 1 to 90, height, weight, muscle and build, the face with sliders for the head, eyes, nose, mouth, jaw and ears, and the colours of skin, lips, hair and eyes, with cropped hair, eyebrows and a beard. What is sculpted on a person, its pose and its place stay when a slider moves.
- **A person comes with a skeleton and with expressions** when Skeleton and Expressions are on: 51 bones, fingers too, ready to pose, and the 52 shape keys of face tracking, named as ARKit names them.
- **AI assistants and scripts** make and change people with `object.add_human` and `object.human_set`, and the guide tells them how.

## [0.30.0] - 2026-12-27

### Added

- **Features on the parts of a STEP file**: Fillet, Chamfer, Shell, Hole, Rib and whatever is drawn on a face of the part go into its true surfaces, each a step in its timeline, as on a body drawn in Kreate. With the first of them the part becomes a body, in the one material most of it had.

### Changed

- **Documents** keep what a STEP file said of its parts, beside their triangles, and more of the edges that a fillet is on. An older Kreate opens them as before, and leaves that out when it saves.

### Fixed

- **A STEP file that was exported as STEP again came out in flat faces**, many of them where there had been one round hole. Its parts go out with the surfaces they came in with: a hole is a hole in the next CAD program, and a fillet a fillet. Names, colours, assemblies and places are as they are in Kreate, bodies made here and plain meshes go out beside them, and a part that is there many times is written once. Moving, turning, scaling, mirroring, copying and painting a part, or saving it in a document, takes nothing away. One whose mesh was edited goes out in flat faces, and the export says how many did.
- **STEP files of more CAD programs come in right**: a flat face lost most of itself where the file names a hole in it first, as NX and CATIA do; balls with a flat, rings, pipes with windows and screw threads had the wrong side of a surface, or all of it; splines that NX closes on themselves were torn; a solid that had been measured in CATIA or Creo was there twice; and parts in inches among parts in millimetres had the wrong size.
- **Fillet and Chamfer go on the edge that was clicked**: near the end of a long edge they took the one that goes down beside it, and a round edge came out in flat pieces when it was clicked on one side of it. The edge that lights up is the one that is rounded now, and a round one is round all the way, also in the documents where it was not.
- **A fillet stays on its edge** when a size before it changes. Round the top of a part, it went to the bottom when the part was made more than twice as high. One that finds no edge like its own any more rounds nothing and says so on the timeline, where it took another one, or all of them.
- **A round bevel of a single edge** left a bulge on the flat faces that the edge ends at.
- **Flat faces with many holes**, in STEP files and in drawings, could have triangles that lay over one another.
- **Shell with no open side** left the core of a body and took its walls away. The body is hollow now.
- **A taper on an extrude leaned the wrong way** in the desktop app: a positive one narrowed. It widens as it goes, as its hint and its preview say, from the size that is drawn. A body in a document from before keeps the shape it had, until its taper is taken away.
- **Sweep** made a thin, flat or empty body along most paths that bend or lie level, and left it where the section was drawn. It is as wide as its section all the way, corners too, hollow where the section has a hole, and closed along a closed path. A section drawn across an end of the path stays as it is drawn; any other goes on the path by its sketch's origin.
- **Loft** filled the holes of its sections, and folded back on itself when they were picked out of order.
- **Fillets and chamfers where round faces meet, and thin shells**, failed on small parts, and the body they were on went over to flat faces.
- **A hole or a cut that could not be made** turned every later one on that body into flat faces too, until Kreate was started again.
- **Pipes, frames, springs and curves with a thickness** were thinner at their corners than they were asked to be, a square frame seven tenths as wide all round.
- **Round holes seen aslant** in a drawing of a small part had corners.
- **An export to a file type Kreate does not write**, `.ply` for one, was a glTF file under that name, and said to be done. It is refused, with the types there are.
- **A second kreate.exe stayed behind** after Kreate was closed when the computer had been busy as it started.
- **Convert Body to Mesh** on one of several copies changed the others as well.

## [0.29.2] - 2026-12-26

### Fixed

- **Kreate no longer closes by itself while exact bodies or STEP files are worked on in two places at once**: two STEP files being read together, or one while a body was being built. It did not happen every time, and there was no message.

## [0.29.1] - 2026-12-26

### Fixed

- **Glass is seen through in FBX, USD, USDZ, OBJ and URDF files.** It was written as a solid surface: a window came out as a wall, and a room opened again from one of them was dark. Tinted and stained glass keep back as much more as their colour does. In Kreate it is glass again, with its transmission and, from an FBX too, its index of refraction.
- **Metal and glass from an FBX are metal and glass in Blender 5.** Its importer takes neither from the format's own words, and metal came in as plastic, glass as a wall. An FBX now says them a second time, as Maya says its standard surface: with their roughness, their refraction and their pictures.
- **A camera from an FBX has its lens.** In Blender it had none, and showed nothing but sky. One from a USD showed the right view by a lens of the wrong length, 50 mm being read as 5000.
- **A thing with no material has none in FBX, USD and USDZ files.** It was given the first material of the scene, so a plain table could come out in the glass of a window.
- **A see-through surface with a picture on it is seen through in Blender**, from an FBX or a USD. A curtain with a pattern came in solid.
- **Glass is read from the FBX files of Maya and 3ds Max**, where the material is a standard surface or a physical one, and so is the glow of Maya's.
- **An FBX also gives the colour that shows through a transparent surface**, which is what some programs go by.

## [0.29.0] - 2026-12-25

### Added

- **Rooms** (Add > Architecture > Room): four walls joined at the corners round the width and length given inside, on a floor. The Architecture panel gives a room's floor area, wall area and perimeter, and the same for walls and slabs.
- **Doors and windows open the wall** they are added to, or put in with **Set in Wall**. The hole follows when they are moved, resized or deleted.
- **Sun by Place and Time**: puts the sun where it stands over a place, on a day, at an hour, with the brightness and colour of that height and a clear sky to go with it. A sky you chose stays.
- **Look At**: turns a camera, a lamp or any object to face another, several, or everything. **Fit in Picture** moves a camera until all of it is in the frame.
- **Animation**: Copy Pose, Paste Pose and Paste Pose Mirrored (Ctrl+C, Ctrl+V, Ctrl+Shift+V in pose mode), also from one armature to another; a **Motion Path** overlay; the axis an object goes along its path with; shape keys go out in FBX.
- **Modelling**: Triangulate Faces (Ctrl+T), Triangles to Quads (Alt+J) and Poke Faces. Bridge joins borders with different numbers of vertices. Add Curve takes points of your own.
- **Design parameters** are read from a spreadsheet's table (CSV) and written to one, and take a value with its unit (`80mm`).
- **Meter Picture** on a camera: its exposure is measured from what it sees, in renders and in the traced view.
- **Visible to Camera** on an area light: off, the light stays out of a rendered picture and goes on lighting it.
- **Save As** writes a render as EXR too.
- **Every document has a World tab**: a file of another program can be given a sky.
- **AI chat: more can be said while the assistant works.** It goes into the answer being written; what has to wait stands over the box and can be taken back. The panel also shows what the assistant is thinking about and which tool it is calling.
- **AI chat with an API key**: Claude's and Gemini's answers appear as they are written, Stop works at once, the assistant sees the pictures it takes, Gemini reads pictures and PDFs and ChatGPT reads PDFs, and a service that is busy is asked again by itself.
- **AI assistants** look through the scene's camera, at several moments of an animation, and in the size they need; look up a guide by topic (modelling, CAD, architecture, materials, lighting, rigging, animation and more); find operators in English or Korean words, with what each does and its limits; fetch the same asset several times, put a library material on objects by name, and hear what a download or an import brought.
- **Scripts are small programs**: names, `for`, `while`, `if`, functions, lists, dictionaries, f-strings, maths and chance, and questions about the scene (`bbox("Table")`, `objects("Leg*")`). All of it is looked over before its first line runs, and one that never ends or makes too much is stopped with a word of what it was.
- **A script line names what it is about**: `object="Leg*"` for one object or many, and for what it makes `name`, `location`, `rotation`, `dimensions`, `look_at`, `material`, `parent` and `collection` beside the operator's own parameters.
- **Command line**: `kreate scene.kreate --render picture.png` renders without a window: a picture, an EXR, numbered frames or a video, with motion blur. `--script` runs a script and `--save` writes any format that is exported. The scene may be a model of another program too: `kreate chair.fbx --save chair.glb`. `kreate --help` lists the options.

### Changed

- **Path tracing** takes a fraction of the time it did, most of all indoors and with many lamps, and the denoiser runs on the graphics card (NVIDIA, AMD, Intel and Apple), or on the processor where there is no card it can use. On a card with ray tracing the traced view keeps up while it is turned and clears within a second or two.
- **Wood, stone, leather, brushed metal** and the library's other patterned materials are ready for the traced view in a half to a fifth of the time, and a scene full of them is traced twice as fast.
- **Trying the library's materials on** in the traced view: after the first, the next one is traced at once, where each took seconds to get ready. Materials that nothing is made of any more no longer slow tracing down.
- **Renders** run beside your work: the window stays free, a card shows the picture as it forms, and a finished render waits in Render > View Render when you have gone on working. Large pictures no longer repeat their grain from tile to tile.
- **Large scenes** open and show their first picture many times sooner, turn more smoothly, and go to Material Preview, the traced view or another material without a pause. Pictures used by many materials are held once.
- **Kreate starts faster**, reading a file it is started with meanwhile. One that cannot be opened is said in the window.
- **Pictures in renders keep their full size**, and a small one seen close up is smooth instead of blocky.
- **Thousands of objects** are duplicated in milliseconds rather than seconds, and selected, moved and deleted several times faster. Undo no longer weighs its memory at every edit.
- **Claude Code in the chat stays running** between messages and is started while you type, so its answers begin several times sooner; Stop keeps the conversation. Its own hooks are not run in the panel, and with several Kreate windows open each assistant works on the window it is talked to in.
- **AI chat's default models** with an API key are the current ones of OpenAI and Google; the old ones are being switched off. Ollama's models are asked whether they can use tools and see pictures, and loaded while you type. The cost shown is this answer's.
- **Ask before the assistant changes anything** (AI chat) asks about all of it: the files, assets and AI models an assistant adds, the pictures a script opens, undo and redo, opening, saving and exporting, where it asked about scripts alone. What is asked for together is decided together. Apply puts in exactly what was shown, also when a picture it came from has changed since; where you changed the scene meanwhile and a script comes to something else, it is shown again as it is by now. Files that would be written over are named and others are left as they are, and an undo takes back the steps it named and none of yours. A colour, a lamp or a key that a script changes is named as well, where it said that nothing would change. A script that only looks is not asked about.
- **Pictures of an imported model** are read from outside the model's folder as before, and the log now names them. Nothing but pictures and parts of the model is read from there, whatever the file asks for.
- **What assistants are told of a scene** is shorter and says more: modifiers, world, lamps, bones, drivers, physics, and what made a wall or a door.
- **Scripts: shaping by number, weight boxes and bone ends are in the scene's coordinates**, where they were in the mesh's own. A name or number that means nothing is an error with the likely one, where some lines did nothing. Lines for poses, bones, weights and physics enter their mode by themselves.
- **Changing the display unit** leaves parts held to design parameters at their size.
- **Library materials** take another colour, roughness, metal or picture and keep their pattern, and a keyed colour on one plays. Chosen again in the library they come as the library has them.
- **Textured materials of the asset library** are plain materials with their pictures in the panel.
- **Models with pictures** are imported and exported in a half to a fifth of the time.
- **FBX, OBJ, USD and glTF models look as they did where they were made**: how often a picture repeats and how it is turned counts in all of them; FBX files bring their roughness, metal, normal, glow and cut-out pictures by the names Blender, Maya and 3ds Max have for them, and OBJ files `map_Pr` and `map_Pm`. FBX and OBJ files Kreate writes have them all too, where FBX had the colour alone. Models in an FBX file that share a mesh share it in Kreate.
- **A picture put on a new material shows in its own colours**: the grey the material starts with no longer darkens it, and a colour you choose still tints it. A leaf or a person on a clear ground is cut out by itself.
- **Turning goes on**: angles, keys and drivers pass half a turn, and 90° about Y, without jumping, and the fields show an angle as it was typed.
- **Pasted and imported objects** keep their names when nothing else has them, and a model from the asset library comes as one thing with its name.

### Fixed

- **A drawing on a part's face climbed**: the part it belongs to grew each time it was worked out. It stays on its face now, and documents where that had happened come right when opened.
- **CAD timeline**: a feature made with the timeline rolled back is built where the marker stands, not last. A drawing on a face always has its axes and its outline the same way round, also after a redo.
- **Path tracing**: light through glass and from the sky was counted twice; window panes reflected nothing and coloured glass cast plain light; rooms lost light and showed black specks; objects squashed flat were black; painted pictures could be missing; lamps in a daylit room were cut short; depth of field was applied twice, and exposure came from another camera than the one looked through.
- **Slow and integrated graphics**: the first traced picture of a scene could freeze the window for up to a minute while the graphics driver got ready for it. The picture you had stays on show and the window stays free until the traced one is there, and tracing hands such a card its work in small pieces.
- **Sunlight on Intel graphics**: shadows in traced pictures had hard edges. They are as soft as on other cards now.
- **Renders larger than 1,024 pixels** on a side showed more than the camera sees, with seams and a strip of something else along the bottom. They are the camera's picture now, at any size.
- **A render an AI assistant asked for** came back after two minutes, unfinished and in stripes. It comes finished, in the time that Render Image takes.
- **Area lights**: in traced pictures one that hung between the sun and the scene threw a square shadow, and seen from behind it was a black square. Its Cast Shadow, Affect Diffuse and Affect Specular did nothing there, and its Spread did nothing anywhere. In the fast Rendered view it also lit what was behind it, and the exposure went by that.
- **AI chat with an API key** sent names and descriptions of tools that Claude and Gemini do not take, and then a message was refused.
- **AI chat**: an assistant installed with npm on Windows went on working after Stop. Another assistant's conversation was written over the page the last one was kept on. A question stopped early was forgotten.
- **AI chat in a narrow panel**: words, Send and Sign Out were cut off at the right, and on the welcome page a card's text was squeezed into a narrow column.
- **An assistant opening another document** threw away work that was not saved. It is told to save first or to ask you.
- **AI preview**: while a proposal to delete everything was shown, closing the window asked nothing and unsaved work was lost. A material or a sky that came from the library meanwhile went with the proposal.
- **AI connector**: it waited two seconds for each Kreate that had crashed before it found the one that runs, and could end up in another window than the one asked for.
- **Asset library**: the same thing asked for twice came once; a texture set lost its pictures in glTF, FBX and USD, and so did materials with nodes.
- **USD files for other programs** (.usdc and .usdz): every single number was read there as nearly nothing — opacity, roughness, a lamp's strength, a lens — so models came in invisible or wrong. A .usdz now stands upright in AR viewers.
- **Importing a model**: one missing or odd picture, or a name like `WOOD.JPG`, no longer refuses the whole model; leaves on cards come in cut out and not as solid squares; some FBX models came in invisible or too dark; grey pictures with opacity came in red and green; a COLLADA file with Korean names could end Kreate. A glTF file written with compression Kreate does not read says which. No glTF file can read files outside its own folder.
- **Bake Textures**: baked normals, roughness and shade were read as colours, which leant flat surfaces over. They show as measured, on materials with nodes too, and are not tinted by the material below.
- **Commands from a menu** say in the window what they found, what they left as it was, or why there was nothing to do; only scripts were told.
- **A picture chosen for Occlusion** landed on Emission.
- **Shader Editor**: Bevel, Diffuse Roughness, Iridescence and Radius were shown as code words.
- **Setting one value** of a material with nodes reset its glass, coat and glow.
- **An animated model** played where its file had it, whatever place and size it was imported to.
- **Animate on a joint**: pressed again while the joint was on its way, or with something edited, saved or undone meanwhile, the joint could stay half way. It goes back to where it was first.
- **FBX files with animation or a character in them**: Blender's newer importer refused every file with anything moving in it, and characters with bones came out twisted. They open and move as they do here, with a bind pose.
- **Animation strips that add, subtract or multiply** are laid on the pose of the bones under them, so that a breath or a look round goes on top of a walk; they took its place. On shape keys they left out the frames where both had the same value.
- **Renaming a bone** is followed by the drivers that read it.
- **Physics**: a plane is a floor whatever its shape setting; small bodies no longer sink into it and fast ones no longer pass through.
- **Leaves and other cut-outs**: far trees keep theirs in traced pictures, and shadows have the shape of the leaf in the studio and with cut-outs made by nodes.
- **Posed characters** that walked away from where they stand at rest are drawn, framed and shadowed where they are.
- **Lists** no longer lie over the search box they are under.
- **Large documents** need no second copy in memory to be saved, also when Kreate goes down. A document with a damaged picture or mesh opens and names it, where it was refused.
- **Saving from the command line** keeps where a document was looked at from, and what a newer Kreate had put in it.
- **Deleting an object** whose parent is scaled to nothing along an axis no longer leaves a document that cannot be saved.
- **Circular design parameters** are found and said, rather than taking Kreate down.
- **Crash reports** were not written for a crash later than five seconds after the start.
- **Scripts run from a Windows console** say there what they did; it went nowhere. An update that is waiting goes in the next time the window opens, where it went in instead of the script.
- **Updates** clear away every file they replaced.

## [0.28.0] - 2026-12-23

### Added

- **OBJ export writes its materials**: an `.mtl` and the pictures beside the file, with colour, glow, roughness, metal, opacity and normal maps; reading one brings them back.
- **Scripts** take `# comments` after a call, lists with units (`[10mm, 2cm]`), loop variables as indices and arithmetic on `size("Base")[2]`. A loop that never ends is stopped with an error.
- **KOrchestra tags are undoable**: setting an object's kind, stroke, power or material is one step in the history.
- **New Collection** (`collection.add`): the outliner's `+` makes one. It named an operator that did not exist, and did nothing.

### Changed

- **AI chat** defaults to Claude Sonnet 5.5; `fable`, `opus` and `haiku` mean their 5.x models too.
- **A script line that sets one setting leaves the others as they are**, for render settings, curves, poses, constraints, drivers, NLA strips and dimensions, as `object.set_transform` already did.
- **Command-line conversion** (`kreatec`) writes every format as the scene looks: modifiers applied, hidden objects left out and said so. A format it cannot write is refused rather than guessed.
- **Bevel and Fillet** keep their full width on inward corners, round rims and plates with holes. A round that used to be refused, or came out thinner, is now made; a design that has one will rebuild with it.
- **Links to a library on another computer** (`\\server\share`) are no longer read when a document opens, unless the document is on that computer too: the parts stay as they were saved, and the status line says so. List the computers you trust in `KREATE_LINK_HOSTS` to read them as before. Drive letters are not affected.

### Fixed

- **Security**: opening a document, robot or USD scene somebody sent could make Windows sign in to a computer of their choosing, giving away the user's credentials.
- **Saving**: an assembly's mates, grounded parts and exploded view are kept in the file. They were lost on save. What a newer Kreate wrote and this one does not know is put back too.
- **Linked files** no longer grow each time a document with links is opened and saved, and pictures inside node groups survive linking, pasting and import.
- **AI preview**: editing, saving, undoing or autosaving while a proposal was shown worked on the proposal instead of the document. Any of them now puts the document back first. A proposal that fails when applied says so.
- **Opening another file** stops the render and the bake that belonged to the last one, and forgets the last chat's Revert buttons, which took steps back in the new document. A large file that finishes loading after you went on working asks before replacing your work.
- **AI chat**: long conversations no longer run past the model's limit, pictures and PDFs go along when an API key is used, long answers are not cut off after a fixed time, and messages of several lines work with Gemini and Codex on Windows.
- **Shared sessions**: work done while the connection was down is kept and sent; an edit arriving during a drag is no longer undone for everyone; large scenes get through; the last edit before leaving is sent.
- **Frame All** and an object's size in scripts and checks include CAD bodies, which counted as empty.
- **Orthographic views**: clicks, snapping, sculpting and drops land under the pointer, and a click in a path-traced view takes the object in front.
- **Rendering**: glowing surfaces and light panels light their surroundings at full strength in path-traced renders; smoke under a wide sun is no longer twice as bright; the grid, shadows and lamps line up with a camera whose lens is shifted; a view with a rigged character settles, so Render Image finishes.
- **Crashes**: typing Hangul in a colour's hex box, and a sky picture too big for the graphics card.
- **Number fields** keep their exact value when tabbed through, and a second 3D view shows textures and material changes.
- **Outliner**: selecting an object opens the folded collection it is in.
- **Edge Slide** (G G) starts. It said it was not possible.
- **Join and Separate** keep materials, shape keys, creases, bone weights and the outside of mirrored parts.
- **Cut, bevel, split, merge, fill, extrude and inset** keep bone weights, seams and creases.
- **Section view and Bisect** cap parts with holes correctly, and a 360° Spin leaves no wall inside.
- **Decimate** keeps outlines, material borders and textures.
- **Boolean cuts** are shaded properly and stop after 8 seconds in all, rather than for each attempt.
- **Shading**: smoothing one face leaves the rest flat, and Mirror, Solidify and Path Array turn authored normals with their faces.
- **Apply Transform** is right for curves, mirrored meshes and shape keys.
- **Assemblies**: scaled parts mate face to face, an edited or removed mate no longer pulls its part back, exploded views are right for nested parts, and the parts list gives the real size and mass of CAD bodies.
- **CAD**: a pattern or mirror of a suppressed feature goes with it, the same on the screen and in STEP; a hole goes right through a plain mesh; a counterbore deeper than its hole is made.
- **Physics**: baking again starts where the first bake did, pinned soft bodies rest, and a body hung from a falling one falls as far and no further.
- **Materials**: a wired IOR or Transmission takes effect, and a muted Bump no longer bumps.
- **Shape keys**: renaming one keeps its animation and drivers, and editing one leaves the base mesh alone.
- **Export and import**: mirrored parts come out the right way in OBJ; URDF writes parts as they look, at their size; USD uses the right material with its numbers; stepped keys stay stepped in FBX and USD; glow keeps its strength in FBX; new faces no longer export black. OBJ, DXF, STEP and URDF files in a Korean code page open, with a note where names could not be read.
- **Rename** (F2) names the object it was opened on, whatever is clicked to end it.
- **KOrchestra**: a sync that ends after another document was opened no longer marks that document's parts as deleted.
- **Quitting during a video render** finishes the file with the frames it has, so it plays.

## [0.27.4] - 2026-12-22

### Fixed

- **Active Camera Switching While Timeline Marker Overrides (`marker.rs`, `shell.rs`, `outliner.rs`, `main.rs`)**:
  - Added an optional `clear_markers` parameter (default `false`) to `scene.camera_set` so UI camera switches atomically unbind overriding timeline camera markers (keeping the markers themselves intact and undoable) and take effect immediately — even across multiple bound markers or when `doc.scene_camera` already matched the chosen camera.
  - Updated the **Render / View Active Camera** dropdown, **Camera Data → Set Active Camera**, **Outliner → Set Active Camera**, and `view.camera_set_active` (`Ctrl+Numpad 0` / **Look Through**) to pass `clear_markers = true`.
  - Enabled **Camera Data → Set Active Camera** whenever the camera is not the effective camera (even if it was already the overridden `scene_camera`) and added the inline **Clear Marker Camera** button next to its override hint.

## [0.27.3] - 2026-12-22

### Fixed

- **Relations `Clear Parent` Button (`shell.rs`)**:
  - Replaced the unregistered `object.clear_parent` operator call with `object.parent` (`clear = true`), preserving world transform as the tooltip promises.
- **Material `Quick Look` Presets (`shell.rs`)**:
  - Fixed `material.use_nodes` passing the unknown key `"use_nodes"` instead of `"enabled": false` (which left/turned node graphs on instead of off).
  - Replaced the unregistered `material.set` call with `material.set_properties` and fixed the mismatched parameter keys (`"base_color"` → `"color"`, `"emission_color"` → `"emission"`).

## [0.27.2] - 2026-12-22

### Fixed

- **UI Freezes During Long AI Tasks (`render_jobs.rs`, `connector.rs`, `chatlog.rs`, `panels.rs`, `main.rs`)**:
  - Replaced the synchronous bridge `render` loop (previously blocking the main thread up to 110 s plus synchronous OIDN denoising and PNG/thumbnail encoding) with frame-stepped `start_bridge_render` / `advance_bridge_render` / `finish_bridge_render`, offloading OIDN denoising and file output to background threads (`Esc` cancels cleanly).
  - Moved slow bridge requests (`overlaps`, `add_asset` HTTP lookup via `serve_resolved_assets`, `silhouette`, `proportions`, `analyze_mesh`, and `rig_check`) off the UI thread onto background workers after snapshotting only the needed scene/mesh data.
  - Added an ordered background `"chatlog"` writer thread (`save_async`, `forget_last_in_async`, and `flush`) with snapshot coalescing, New Chat ordering protection, and flush-on-quit, and skipped redundant saves/redraws in `serve_chat` when polling returns nothing or only non-log events.
- **Outliner Empty-State `+ Add Cube` Error (`shell.rs`)**:
  - Replaced the unregistered `mesh.primitive_cube_add` operator call with `object.add_primitive` (`shape = 1`, `on_floor = true`), matching the Add menu.

## [0.27.1] - 2026-12-22

### Fixed

- **Active Camera Switching & Timeline Marker Override (`shell.rs`, `main.rs`, `marker.rs`, `document.rs`, `en.ftl`, `ko.ftl`)**:
  - Fixed the Render/View **Active Camera** dropdown staying open after choosing a camera (`ui.close()`) and corrected the `muted` argument passed to `menu_choice_row`.
  - Added the undoable `marker.camera_clear` operator (with `Document::marker_camera_frame` shared lookup) and an inline **Clear Marker Camera** button next to the override hint so users can release a timeline camera marker overriding the active scene camera without deleting the marker.
  - Updated `run_op` so clearing a marker camera switches camera view to the newly effective `scene_camera`, and auto-filled `frame` for `marker.camera_clear` in `AppParams::apply`.
- **Numpad 0 Active Scene Camera Resolution (`main.rs`)**:
  - Updated `toggle_camera_view` to resolve the effective scene camera via `self.scene_camera(None)` instead of preferring an unselected/selected camera object, and added regression tests.
- **Selected Object Wireframe Leak (`viewport.rs`)**:
  - Added `edge_selection_tint(show, selected)` so CAD feature edges (`EdgeShow::Features`) stay dark ink on selected objects when the Wireframe overlay is OFF, relying on `Outline Selected` for the orange highlight.

## [0.27.0] - 2026-12-21

### Changed

- **Full UI Architecture Overhaul (P1–P6)**:
  - **Workspace, Bottom Shelf & Docked AI Drawer (`workspace.rs`, `area.rs`, `shell.rs`)**: Removed the permanent `TIMELINE` strip from the default `Layout` workspace (`viewport`, `outliner`, `properties`) to give the 3D viewport dominant height (`> 65%` at `1440×900` and `1280×720`), consolidated Timeline/Assets/Features/Console into a collapsible `BottomShelf`, moved AI chat into a resizable docked right `ai-drawer` (`260..=520px`), added area maximize/restore, 50/50 split reset, floating area constraints, shrunk `dock_zone` (`32px`), rebalanced all 6 shipped workspaces, added `Workspaces::reset_active()`, 1-click wide-screen workspace tabs, and 2-step reset confirmation. Set `UV_EDITOR` `full_bleed = true` and `DRIVERS` `full_bleed = false`.
  - **Single-Row Ribbon & Compact Left Tool Rail (`shell.rs`)**: Replaced the 2-deck ribbon and duplicated viewport header controls with a single `36px` contextual action bar (`draw_ribbon`) and a collapsible `38px` floating left tool rail for persistent tools (Select, Move/Rotate/Scale gizmos, top 5 Sculpt brushes). Passed `show_assets_btn` explicitly to `app_bar_right_width`, consolidated Feature Edit and Fillet cards into a mutually exclusive top-right slot, and de-overlapped sketch glyphs against constraint badges (`glyph_obstacles`).
  - **Properties Inspector Reorganization (`shell.rs`, `icons.rs`, `property_editor.rs`, `modifier_stack.rs`)**: Split the tab rail into pinned Global tabs (`Render`, `Scene`, `World`, `Tool`) and Selection tabs (`Object`, `Modifiers`, `Data`, `Bone`, `Material`, `Physics`, `Inspect`) with a sticky tab header (removing redundant inner headings). Added `draw_scene_tab` (Units, responsive 2-line Parameters, Section View, Assembly, Measurements) and `draw_inspect_tab` (Physical, Mesh Check, Robot, KOrchestra). Unified World background/HDRI, Environment preset, Physical Sky, and HDRI Light Studio into `draw_world_tab`; kept `draw_render_tab` focused on camera, render output, quality presets, view transform, optics, and frame range. Wrapped physical materials onto 2 rows, made Material preview collapsible, added a 1-click **Open Shader Editor** button for node materials, split OpenPBR fields into 4 collapsible sections (`Base & Surface`, `Coat & Sheen`, `Transmission & Subsurface`, `Emission & Alpha`), split Camera Data into 3 sections (`Lens`, `Depth of Field`, `Clip & Shift`), unlocked `Data` tab for 2D Drawing objects, and gated `draw_sketch_panel` on non-empty sketch data.
  - **Outliner, Node Editor & Dialog Hygiene (`outliner.rs`, `command.rs`, `node_editor.rs`, `contact.rs`, `collab.rs`, `main.rs`, `shell.rs`)**: Wired `Command::InspectData` / `Command::InspectMaterial` click-through from Outliner `Data` and `Material` sub-rows, enabled fixed-group eye visibility toggling, added truncation/tooltips on narrow rows, decoupled `Shift+D` duplication in Geometry Nodes, and standardized `constrain_to(content_rect)`, `Escape` close, and `viewport_blockers` across `draw_render_result` (aspect-preserving preview sizing), `draw_fits`, `draw_sheet` (scrollable/resizable), `draw_update_check`, `draw_object_pick`, Contact, About, and Collab windows. Expanded `dialog_wants_tab` accordingly.
  - **Localization & Tests (`en.ftl`, `ko.ftl`, `shell.rs`, `composite.rs`)**: Added matching EN/KO keys for all new UI chrome, removed duplicate `area-close` entries, cleaned up unused `Labels` fields and `translate_history_label`, updated `ALL_TABS`/layout/composite tests for the new workspace and inspector structure, and added regression tests for 2D Drawing `Data` tab unlock and desktop `ko-KR` viewport height / top-bar overlap.

## [0.26.10] - 2026-12-21

### Fixed

- **Renderer, Denoiser & Lookdev (`viewport.rs`, `pathtrace.rs`, `shadow.rs`, `ssr.wgsl`, `denoise.wgsl`, `scenelights.rs`)**:
  - Updated wireframe pass activation (`need_edges`) to check `edge_show(d) != EdgeShow::None` and preserved lighting hashes across frames with a persistent `LightingHashes` struct.
  - Updated BLAS instancing tests for Phase 1 local-space caching, padded `sun_view_of` shadow bounds by 1 texel per side with `.round()` snapping, and added grazing-angle fallback guards in `ssr.wgsl`.
  - Refined `denoise.wgsl` with unbiased variance estimation, `samples >= 16` measurement gating, and step-scaled `sigma` without neighbor variance bleeding so textures stay sharp while young means converge faster.
  - Matched `Room::Studio` flat world radiance to `STUDIO_EXPOSURE = -3.2` for consistent material previews without an explicit lamp.
  - Added `Viewport::target_size()` and used it in `rendered::read_frame()` so sub-region renders allocate color targets matching the depth attachment extent.
- **Node Ops, Architecture & Cross-Platform Tests (`node.rs`, `brdf.rs`, `brdf.wgsl`, `studio.rs`, `exact.rs`, `shell.rs`, `navigation.rs`, `rendered.rs`, `korchestra.rs`)**:
  - Added `"bevel"` to `AddNodeParams`, registered `"render.turntable"` in `APP_ACTIONS`, and enforced single-implementation sRGB conversions (`kreate_math::srgb_to_linear` / `linear_to_srgb` and `srgb-exempt` markers).
  - Updated `rendered.rs` assertions for `GROUND_LAYER - 1` crowd bounds and AgX-aware RGB SSS checks.
  - Looped HTTP reads in the `korchestra` sync test until full headers and `Content-Length` body arrive, preventing partial-read failures on Windows loopback sockets.
- **Dependencies (`Cargo.lock`)**:
  - Updated `owned_ttf_parser` (`0.25.3`), `ab_glyph` (`0.2.33`), `serde` (`1.0.230`), and `serde_json` (`1.0.157`) to resolve `cargo-deny` advisories and upstream compatibility.

## [0.26.9] - 2026-12-21

### Fixed

- **Active Camera View Transition & Key Repeat (`main.rs`, `motion.rs`)**:
  - Moved `self.redraw.clear()` before `self.render()` inside `WindowEvent::RedrawRequested` so `RedrawReason::CAMERA_MOVED` from `advance_camera()` (and follow-up redraws from `drain_ui_commands()` and other render-pass requests) are preserved instead of wiped, preventing `Numpad 0` camera transitions from stalling partway and toggling back on the next press.
  - Passed `event.repeat` into `handle_key` and ignored OS key-repeat events for `F1` and toggle/camera-switch actions (`view.camera`, `view.camera_set_active`, `view.camera_align_to_view`, `view.local_view`, `view.toggle_projection`, etc.) so holding `Numpad 0` does not bounce straight back out of camera view.
  - Blended `shift_x` and `shift_y` in `CameraMotion` timed transitions so tilt-shift cameras no longer snap at the end of a move.

## [0.26.8] - 2026-12-21

### Changed

- **Active Camera Discoverability & Switching (`outliner.rs`, `shell.rs`, `main.rs`, `en.ftl`, `ko.ftl`)**:
  - Displayed the active camera's name (and `(Marker)` / `(마커)` tag when overridden by a timeline camera marker) in the top-left viewport **Camera View** badge.
  - Added an accent **`CAM`** badge on the active scene/render camera row in the **Outliner**, along with **Set Active Camera** (`scene.camera_set`, preserving selection) and **Look Through Camera** in the camera right-click context menu.
  - Added a shared **Active Camera** dropdown selector with a one-click **Camera View** toggle (and `+ Add Camera` fallback when none exist) to both the right **N-Sidebar (View)** tab and the **Render** tab; switching `scene.camera_set` while already in camera view now immediately transitions the viewport camera.
  - Added active-camera status text plus **Set Active Camera** and **Look Through Camera** buttons to the **Camera Data** inspector tab.

## [0.26.7] - 2026-12-19

### Changed

- **Dynamic Shortcuts, F1 Cheat Sheet & F3 Command Palette (`presets.rs`, `main.rs`, `shell.rs`, `command_palette.rs`)**:
  - Bound `Shift+D` to unlinked Duplicate alongside `D` linked Duplicate in Object Mode, separated **Duplicate** and **Duplicate Linked** in the Object menu, and supplemented `command_info` dynamically from live keymap bindings.
  - Grouped the **F1 Shortcut Cheat Sheet** by operator category with Korean choseong/2-beolsik search, empty-state messaging, and `Escape` clearing/unfocusing search before closing.
  - Demoted disabled rows below enabled ones in the **F3 Command Palette**, corrected scroll-offset tracking, and added core viewport actions (mode switches, shading modes, X-Ray, Grid, Face Orientation, `edit.adjust_last`).
- **Onboarding, Korean Localization & Accessibility (`outliner.rs`, `theme.rs`, `prefs.rs`, `panel.rs`, `shell.rs`, `en.ftl`, `ko.ftl`)**:
  - Added an **Outliner** empty-scene guidance card (`+ Add Cube` / `Open Sample`), a translucent viewport **file drop overlay**, and safe CLI loading for non-`.kreate` files (hiding the Welcome card when opening from CLI).
  - Standardized core Korean terms (`새 파일`, `오브젝트`, `되돌리기`), switched inline particles to `PARTICLE(...)`, updated `welcome-design-how` to point to the top ribbon Sketch tab, and added translations for everyday status bar messages.
  - Added WCAG AA-verified semantic status colors (`error_color`/`warn_color`/`success_color`) and darkened Light-mode `accent`/`info`, persisted **Density** (`Compact`/`Comfortable`) in Preferences with wrapped tooltips and responsive narrow-screen top tabs, added keyboard/touch support to `panel::section`, allowed `Tab` traversal inside modal dialogs, added phone rename & recovery banner support, and made toasts pause on hover while clearing safe insets, IME, and the phone bar.
- **Unified Popups & Controls (`property_editor.rs`, `modifier_stack.rs`, `timeline.rs`, `dope_sheet.rs`, `graph_editor.rs`, `drivers.rs`, `chat.rs`, `shell.rs`)**:
  - Added 1-click **Snap** and **Proportional** toggle buttons beside styled tool-setting dropdowns, matched `header_right_width` to the 3 shading pills, unified popup styling across sub-editors and property menus, and removed duplicate `chat-keys-scroll`.
  - Upgraded Property Editor numeric copy/paste to unit-safe `(f64, Unit)` values, added `FieldMenu` items to color swatch right-click menus, stabilized modifier collapse IDs across reorders, added `Enter` confirm / disabled tooltip / viewport clamping to Export, and disarmed workspace delete confirmation on popup close.

### Fixed

- **Input Leaks, Gizmo & Modal Precision (`transform_gizmo.rs`, `modal.rs`, `pie_menu.rs`, `main.rs`, `shell.rs`)**:
  - Blocked viewport click/key leaks behind context menus, the outer halves of the **Navigation Gizmo** axis balls, **Render Result**, and **Feature Edit** windows.
  - Fixed 3D **Transform Gizmo** depth-sorted hit-testing, convex-quad planar handles, theme-aware axis colors, and zero-delta clicks creating empty undo entries; allowed `Space` to confirm modal gestures.
  - Used exact camera view axis (`right.cross(up)`) for unconstrained Rotate gestures, matched Rotate/Scale HUD readouts to snapped values, clamped the **Modal HUD** and **Pie Menu** inside the viewport, and anchored **Render Result** wheel zoom to the cursor.
- **Outliner, Editors & Drag Behavior (`outliner.rs`, `dope_sheet.rs`, `assets.rs`, `timeline.rs`, `shell.rs`)**:
  - Fixed **Outliner** full-row hit target, duplicate DnD drop targets, scoped `indent_px`, NFC-normalized non-empty rename validation, and symmetric collection Collapse-All.
  - Fixed **Dope Sheet** label clipping and Light-mode alternating row tint, **Asset Browser** search clear refresh, **Geometry Nodes** `editor.plain = true`, **Node Material** quick-control undo folding, `timeline` and CAD sketch/drawing `DragValue` scrub/edit behavior, and `Escape` cancellation on the Fillet/Chamfer floating dialog.

## [0.26.6] - 2026-12-18

### Fixed

- **Right-Click Context Menu & Dynamic Popup Height (`context_menu.rs`, `command_palette.rs`, `node_editor.rs`, `shell.rs`)**:
  - Fixed a regression where opening a short 1-row right-click menu (such as right-clicking empty viewport space) cached a compact `egui::Area` height that clamped subsequent multi-row right-click menus down to a tiny `64px` scroll box.
  - Rendered right-click menus directly without a scroll container whenever all rows fit inside the viewport, reset scroll offset and clamped popup placement when opening a tall menu, and prevented stale `Area` height clamping across the **F3 Command Palette**, **Node Editor (`Shift+A`)** add palette, **Welcome** modal, and **Recover Autosave** menu.

## [0.26.5] - 2026-12-17

### Fixed

- **Windows Release Packaging (`release.yml`)**: Extracted the Windows Open Image Denoise `.zip` archive via Python's `zipfile` module (with `bsdtar` / `Expand-Archive` fallbacks) instead of `unzip`, fixing `unzip: command not found` on updated `windows-2025` GitHub Actions runners so Windows portable `.zip`/`.tar.gz` archives, the Inno Setup `.exe` installer, and the GitHub Release publish cleanly.

## [0.26.4] - 2026-12-17

### Changed

- **Workspace-Wide UI Design Overhaul (`outliner.rs`, `property_editor.rs`, `modifier_stack.rs`, `timeline.rs`, `node_editor.rs`, `assets.rs`, `shell.rs`)**:
  - Upgraded the **Outliner** with hierarchy tree guide lines, full-row active/selected/hover highlights, vector root header icons, shared-mesh pill badges, Dark/Light-aware semantic object icon tints, unified context menus, and a framed search capsule with magnifier and 1-click `×` clear button.
  - Upgraded the **Property Editor**, **Modifier Stack**, and **Inspector Tab Rail** with colored XYZ axis pill badges, collapsible bordered modifier cards (`panel::section` style) with vector action icons, unified field/dropdown popups, and a sunken vertical inspector tab rail with left active accent bars.
  - Added a compact clickable **Search (`F3`)** pill to the top app bar on wide desktop windows (`>= 960px`), unified **Ribbon** tool group cards + dropdown micro-chevrons + overflow popup styling, and standardized the **Workspace Switcher** popup with red armed-delete confirmation.
  - Added subtle `4px` rounded **Editor Tiles** with outer borders, centered `2px` hover/drag grip highlights on **Splitters**, a structured multi-part **Modal Transform HUD** pill (left axis bar, bold title, sunken monospace readout capsules, dimmed hints), and a translucent hover/drag trackball disc behind the **Navigation Gizmo**.
  - Redesigned the **Welcome Onboarding Modal** into a `520px` card with a 2×2 workflow grid and custom vector icons, unified recent-file rows, and a primary accent **Open Sample** CTA; upgraded **Toast** notifications with left status bars and vector status badges, and highlighted the **Export Options** primary CTA.
  - Upgraded **Timeline**, **Node Editor**, and **Asset Browser** sub-editors with active playback range shading, Dark/Light keyframe & playhead pointer tags, a searchable `Shift+A` node add palette, segmented asset kind pills, and framed search capsules.

### Fixed

- Added missing English and Korean hover tooltip descriptions (`op-render-turntable`, `op-render-turntable-desc`) for **Render 360° Turntable** (`en.ftl`, `ko.ftl`).

## [0.26.3] - 2026-12-12

### Changed

- **UX Convenience & Visual Consistency Refinements (`command_palette.rs`, `pie_menu.rs`, `context_menu.rs`, `shell.rs`, `ko.ftl`)**:
  - Fixed a keyboard-vs-mouse conflict in the **F3 Command Palette** where a stationary cursor could hijack `ArrowUp`/`ArrowDown` selection, and added wrap-around navigation, `PgUp`/`PgDn` fast jumping, and a bottom keyboard-hint legend bar.
  - Fixed **Pie Menu** hovered-slice text and active-dot contrast in Light mode so labels stay crisp against the darkened light-mode accent.
  - Converted Render tab sections (**Physical Sky**, **HDRI Light Studio**, **Optical Post-Processing**) to unified collapsible inspector cards (`panel::section`) and standardized all remaining dropdown menus (**Undo History**, **Sculpt Stroke/Mask/Topology**, **Material Library & Quick Presets**, **Pose Constraints**, and mobile **Shading**) onto `style_menu_popup` + `menu_row`/`menu_choice_row`/`menu_toggle_row`.
  - Refined **Ribbon Tool** active/hover styling, added a corner flyout indicator and directional box-select hint to the **Select** tool button, unified Korean box-select terminology (`박스 선택`), added hover tooltips + narrow-window overflow guards to clickable **Status Bar** shortcut chips, and made the **Adjust Last Operation (`F9`)** title strip clickable with a fold chevron.

## [0.26.2] - 2026-12-12

### Changed

- **Usability & Visual Polish Across Core Workspace UI (`command_palette.rs`, `pie_menu.rs`, `panel.rs`, `toolbar.rs`, `shell.rs`)**:
  - Upgraded the **F3 Command Palette** with a vector search icon, 1-click clear button, live result count pill, hover-synced description preview, full-width accented rows separating command title from category path pills, and right-aligned monospace shortcut keycaps.
  - Upgraded the **Bottom Status Bar** with a color-coded **Mode Indicator Pill**, **clickable shortcut action chips** (click `G Move` / `R Rotate` / `S Scale` / `E Extrude` directly to invoke tools), and clearer directional box-select hints (`L->R enclose, R->L cross`).
  - Upgraded **Collapsible Inspector Sections** (`panel.rs`) into cohesive bordered cards with open-state accent bars, upgraded **Pie Menus** (`pie_menu.rs`) with a frosted center dial, directional ray, shadowed pill slots, and active state dots, added active accent bars + flyout corner indicators on **Toolbar** buttons (`toolbar.rs`), and refined the floating **Adjust Last Operation (`F9`)** card dialog.

## [0.26.1] - 2026-12-11

### Added

- **Directional Box Selection — Window (Left→Right) vs Crossing (Right→Left) (`main.rs`, `shell.rs`, `region_select.rs`)**:
  - Dragging a selection box **left-to-right** selects only vertices, edges (both endpoints), faces (all vertices), or objects **wholly enclosed** within the box, displayed with a solid accent marquee.
  - Dragging **right-to-left** selects any vertices, edges, faces, or objects **touched or crossed** by the box (even partially), displayed with a dashed green marquee, with live drag-preview highlighting synchronized for both modes and X-ray.

### Changed

- **Refined Menu & Popover UI Design (`theme.rs`, `context_menu.rs`, `shell.rs`)**:
  - Upgraded all top-bar dropdowns, viewport header menus, submenus, and right-click context menus to full-width borderless rows with rounded accent-wash hover highlights, a subtle left accent indicator bar, inset horizontal dividers, and right-aligned monospace **shortcut keycap badges** visible directly inside every menu.
  - Reorganized the viewport **Overlays** popover into categorized sections (`Geometry & Display`, `Guides & Helpers`, `Shading & Effects`) with crisp custom vector checkboxes and inline shortcut badges.
  - Added refined dark/light popup elevation shadows, wider right-click menu layout (`248px`), and highlighted open-menu triggers for clearer visual hierarchy.

## [0.26.0] - 2026-12-11

### Added

- **OpenPBR Surface Extensions (`brdf.rs`, `brdf.wgsl`, `kreate-scene`, `kreate-shader`)**:
  - Added **Energy-Preserving Oren-Nayar (EON) Diffuse Roughness** (`diffuse_roughness`) for chalk, concrete, terracotta, and matte fabrics while preserving exact Lambert equivalence at `0.0`.
  - Added **Thin-Film Iridescence** (`iridescence`, `iridescence_ior`, `iridescence_thickness` in nm) using Belcour & Barla / glTF `KHR_materials_iridescence` Airy interference Fresnel with CPU↔GPU BRDF parity.
  - Added **Clearcoat IOR & Tint** (`coat_ior`, `coat_tint`) across direct shading, raster IBL (`shading.rs`/`shading.wgsl`), and path-tracer lobe importance sampling.
- **CAD Procedural `Bevel` Shader Node (`kreate-scene`, `kreate-shader`, `pathtrace.wgsl`, `kreate-ops`, `shell.rs`)**:
  - Added `NodeKind::Bevel` (`"bevel"`) with ray-traced same-instance local normal rounding (`pt_bevel_normal`) so sharp mechanical CAD edges catch realistic studio specular highlights without modifying mesh topology.
- **Shadow Catcher Material (`SurfaceLayers::shadow_catcher`, `PtSurface::shadow_catcher`, `pathtrace.wgsl`)**:
  - Any mesh can act as a physical shadow catcher over backdrop/HDRI backgrounds or output a pure shadow-density alpha matte when rendering with transparent backgrounds, while preserving indirect bounce fill onto hero objects.
- **Display View Transform Suite (`agx.rs`, `agx.wgsl`, `display.rs`, `prefs.rs`, `shell.rs`)**:
  - Expanded colour management to 6 display transforms with full CPU↔WGSL parity and preference persistence: **AgX (Neutral)**, **AgX Punchy**, **AgX High Contrast**, **Khronos PBR Neutral** (product/CAD hue accuracy), **ACES 2.0 Filmic**, and **Standard (sRGB)**.
- **Real-Time Optical Post-Processing & Colour Grading (`optics.rs`, `optics.wgsl`, `bloom.rs`, `viewport.rs`, `shell.rs`)**:
  - Added a single-pass scene-linear HDR optical pass with **16-tap Bokeh Depth of Field**, **Anamorphic Bloom glare stretch**, radial **Chromatic Aberration**, **Optical Vignette**, **Film Grain**, and **Contrast / Saturation / Lift-Gamma-Gain** grading (automatically skipped at zero GPU cost when neutral).
- **Interactive Physical Sky (`studio.rs`, `scenelights.rs`, `shell.rs`, `main.rs`)**:
  - Added Nishita-style altitude density falloff, ozone absorption, dust/turbidity, sun elevation/azimuth, and sun disc controls with synchronized shadow-casting sunlight.
- **Real-Time Lookdev & Camera Completeness (`shadow.rs`, `shading.wgsl`, `ssr.wgsl`, `rendered.wgsl`, `camera.rs`, `container.rs`, `shell.rs`)**:
  - Added **CSM world-space texel snapping**, **15% parallel cascade cross-fading**, and **32 desktop shadow slots**; upgraded real-time SSR to **temporally jittered rough-cone GGX reflections** (up to roughness `0.85`) and **frosted real-time glass** (`through_glass` 7-tap Vogel disc blur + exact IOR Schlick Fresnel).
  - Added architectural **Tilt-Shift Lens (`shift_x`, `shift_y`)** with `.kreate` persistence, exposed `sensor_fit`, `clip_near`, `clip_far`, and `shutter` in Camera Inspector, and added a 1-click **Viewport Focus Eyedropper** (`Pick Focus in Viewport`).
- **Production Path Tracing — Spectral Dispersion, MNEE Caustics, Lamp RIS/ReSTIR-DI & Supervoxel Volumes (`pathtrace.rs`, `pathtrace.wgsl`, `kreate-scene`, `kreate-shader`, `kreate-ops`)**:
  - Added unbiased **Cauchy Hero-Wavelength Spectral Dispersion** (`dispersion`, `dispersion_abbe` Abbe number) for prisms, lenses, and gemstones, plus **Manifold Next Event Estimation (MNEE) Refractive Caustics** through smooth glass occluders.
  - Upgraded analytic lamp sampling to **4-candidate BRDF-aware Lamp RIS** with **Temporal ReSTIR-DI** reservoir reuse (`pt_aux` expanded to `PT_AUX_STRIDE = 6` with zero extra storage bindings).
  - Upgraded volumetric rendering to `Rgba16Float` **4×4×4 dilated local supervoxel majorants** with **Henyey-Greenstein anisotropic phase scattering (`g = 0.35`)** for faster empty-space stepping and realistic light shafts.
  - Exposed all OpenPBR extensions (`diffuse_roughness`, `coat_ior`, `coat_tint`, `iridescence`, `iridescence_ior`, `iridescence_thickness`, `dispersion`, `dispersion_abbe`, `shadow_catcher`) in Material Inspector (`material.set_properties`).
- **Multi-AOV Float32 OpenEXR, 2-Rank Cryptomatte & Production Render Viewer (`main.rs`, `render_jobs.rs`, `materials.rs`, `shell.rs`)**:
  - Upgraded OpenEXR export to full Float32 ZIP16 multi-AOV (`R/G/B/A`, `Z`, `N.X/Y/Z`, `Albedo`, `Diffuse`, `Specular`, `Emission`) with 5-tap edge-antialiased 2-rank **`CryptoObject00`** and **`CryptoMaterial00`** manifests, including full 4K/8K tiled stitching.
  - Upgraded the Render Result window into a **Production Render Viewer** with live AOV pass switching, post-render Exposure EV & View Transform re-grading, **A/B Split-Wipe Compare**, smooth scroll Zoom & Drag Pan, and hover linear HDR RGB / Depth / Object & Material ID inspection.
- **GPU Capability Tiering, Interactive HDRI Light Studio, 1-Click 360° Turntable & Customizable Material Preview (`capability.rs`, `material.rs`, `studio.rs`, `material_preview.rs`, `render_jobs.rs`, `shell.rs`)**:
  - Added automatic **4-tier GPU `QualityProfile`** (`Ultra` / `High` / `Medium` / `Mobile`) derived from adapter hardware ray-query support, device type, and storage/texture limits, paired with linear-light texture downscaling (`Material::new_with_max_texture`) to protect VRAM budgets on integrated and mobile GPUs.
  - Added an interactive **HDRI Light Studio** in the Render tab with a 2:1 equirectangular pin canvas (click to add, drag to reposition), blackbody **Kelvin (`1800K–12000K`)**, intensity, softbox width/height, **Solo Dark Studio**, **HDRI Rotation (`±180°`)**, and synchronized shadow-casting key light.
  - Added **1-Click 360° Product Turntable** rendering (`Render 360° Turntable` in Render menu and Render tab with `18` / `36` / `72` frame presets) orbiting evenly around the selected object or camera pivot while keeping scene timelines frozen.
  - Upgraded the Material Inspector preview into an **interactive drag-to-orbit preview** with selectable **Preview Shapes** (`Sphere`, `Shaderball`, `CAD Part`, `Cloth`, `Torus`) and **Studio Lighting Rooms**.

### Changed

- **Path Tracer Photoreal Physics & Sampling (`pathtrace.wgsl`, `environment.rs`)**:
  - Replaced standard GGX half-vector sampling with **Bounded Spherical-Cap VNDF** (Dupuy & Benyoub 2023 / Tokuyoshi & Eto 2023) for isotropic, anisotropic, and clearcoat lobes, sharply reducing below-horizon rejections and grazing-angle variance.
  - Upgraded glass transmission with **exact unpolarized dielectric Fresnel**, VNDF microfacet sampling with height-correlated **Smith `G2 / G1(v)` weighting**, and a **4-level Nested Dielectrics stack** for accurate glass/liquid/ice IOR ratios and enclosing Beer-Lambert absorption.
  - Upgraded random-walk subsurface scattering (`pt_walk`) to **RGB per-channel mean free paths** with unbiased spectral-MIS channel selection, **Henyey-Greenstein forward scattering**, and **instance-ID hit filtering** so adjacent objects never clip internal walks.
  - Raised the HDRI `ImportanceMap` cap from `256×128` to native resolution up to **`1024×512`** (16× sharper HDRI sun localization), added **2-candidate Emitter RIS** for multi-emitter scenes, shaded analytic lamps along actual jittered disc directions, and added **analytic Sun-disc Veach MIS** for glossy/mirror reflections.
- **Path Tracer Performance & Hardware RT Acceleration (`pathtrace.rs`, `viewport.rs`, `render_jobs.rs`)**:
  - Eliminated redundant full lit rasterization and shadow-map passes on every path-traced sample (running a lightweight depth-only prepass once on sample 1 only when interactive viewport overlays need depth, and skipping rasterization entirely for offline F12/tiled renders).
  - Switched the interactive wavelet denoiser (`denoise.wgsl`) and path-traced EXR `Normal`/`Depth` passes (`read_passes`) to read PT-native `pt_aux` guides directly, caching denoiser bind groups across frames.
  - Added multi-sample GPU batching (`path_trace_batch = 4` during offline F12/Ctrl+F12 renders) to reduce per-frame resolve and UI overhead.
  - Upgraded scene acceleration to per-mesh local-space BLAS caching with position-independent geometry hashes, cached `wgpu::Blas` handles, `OPAQUE` hardware RT geometry flags for strictly opaque meshes, skipped redundant CPU BVH2 builds under hardware ray queries, and upgraded the software BVH builder (`kreate-math/src/bvh.rs`) to 3-axis 12-bin SAH.
- **Linear HDR Pre-Tonemap TAA & Accumulation (`accum.rs`, `temporal.wgsl`, `viewport.rs`)**:
  - Moved lit-mode progressive accumulation and temporal antialiasing into linear HDR (`Rgba16Float`) with reversible max-channel Karis tone weighting before `ScreenResolve`, applying AgX + 8-bit dithering once at final presentation.

### Fixed

- **OIDN & Path-Tracer Auxiliary Guides (`pathtrace.wgsl`, `pathtrace.rs`, `oidn.rs`)**:
  - Accumulated smooth/normal-mapped shading normals across samples (replacing flat per-sample geometric normals), propagated albedo/normal guides through transmissive glass and alpha cut-outs, enabled OIDN auxiliary prefiltering (`cleanAux = true`), and matched transparent-background straight-RGB coverage division in `read_gathered`/`replace_mean`.
- **Shader Graph → Path Tracer Parity (`pathtrace.rs`, `pathtrace.wgsl`)**:
  - Wired compiled shader-graph `transmission`, `ior`, and `occlusion` outputs into `PtMaterialOut`, and matched emitter MIS PDF evaluation to `pt_emitters` so textured/procedural emitters receive unbiased BSDF weight.
- **Lit-Mode GTAO & Normal Buffer Compositing (`ao.rs`, `rendered.wgsl`, `viewport.rs`)**:
  - Computed screen-space GTAO from the `contact_depth` prepass and applied it exclusively to ambient/IBL lighting (`environment_ambient` / `environment_specular`), preventing GTAO from darkening direct lamps, specular highlights, or emissive surfaces.
  - Preserved `gbuffer[0]` normals even when SSR (`show_reflections`) is disabled so raster EXR normal export stays valid.

## [0.25.2] - 2026-12-09

### Fixed

- **Viewport background noise while orbiting/panning**: Updated temporal
  antialiasing (`temporal.wgsl`) to use 3×3 closest-depth dilation and bypass
  temporal reprojection on pure background pixels (`depth == 0`), clamped
  history UVs inside valid active render-region texel centers, and invalidated
  stale temporal history when leaving path tracing (`viewport.rs`) so 8-bit
  dithered backdrops and environment skies stay completely noise-free during
  viewport navigation.

## [0.25.1] - 2026-12-09

### Fixed

- **Windows & Linux OCCT runtime dependencies (`FreeImage.dll`)**: Replaced the
  hardcoded Windows DLL glob with a recursive PE import bundler
  (`scripts/bundle_windows_dlls.py`) and an isolated-`PATH` `kreate.exe --version`
  loader smoke test in CI, ensuring `FreeImage.dll` and all transitive OCCT /
  image-codec / MSVC runtime libraries pulled in by XDE STEP (`TKXCAF`) are
  bundled beside `kreate.exe` (and matching transitive `.so` libraries on Linux).

### Added

- **Windows Setup Installer (`kreate-<version>-windows-x86_64-setup.exe`)**:
  Added an Inno Setup 6 Windows installer (`packaging/windows/kreate.iss`)
  published alongside the portable `.zip` and `.tar.gz` archives, with per-user
  or admin install modes, Start Menu / optional Desktop shortcuts, and `.kreate`
  file association.
- **`--version` / `-V` CLI flag**: Prints the application version cleanly
  without launching the GUI.

## [0.25.0] - 2026-12-09

### Added

- **XDE STEP (`STEPCAFControl`) & Imported B-rep persistence**: STEP AP242
  export and import now preserve assembly hierarchy (sub-assembly Empty groups),
  UTF-8 part names, and material RGB colors via OCCT XDE (`STEPCAFControl`).
  Imported STEP solids also persist their lossless exact OCCT B-rep payload
  (`Shape::ImportedBrep`) in `.kreate` files so imported parts stay editable
  with downstream exact Hole, Cut, Fillet, Chamfer, Shell, Draft, and Rib
  features.
- **Parametric Rib, Asymmetric 2-Distance Chamfer, and G1 Tangent Edge Chain**:
  - Added the **Rib** (`feature.rib`, **Mechanical ▸ Rib**) feature to thicken
    open or closed sketch profiles into structural ribs/webs joined to the
    target body (exact OCCT B-rep + polygonal fallback).
  - Added asymmetric `D1 × D2` 2-distance chamfer (`Shape::Round::distance2`)
    and G1 tangent edge-chain expansion (`tangent_chain`) in both the floating
    viewport Fillet/Chamfer card and the Feature Edit dialog.
  - Extended parametric variable bindings (`design.bind`) to drive **Rib**,
    **Hole**, and **Sheet Metal** features in addition to Extrude, Revolve,
    Fillet/Chamfer, Shell, Draft, and Patterns.
- **2D Drawing Sheet upgrade (OCCT exact HLR, Detail View, Multi-Frame GD&T)**:
  - Drawing sheet PDF/DXF export now uses OCCT exact Hidden Line Removal
    (`compose_with_exact`) when exact B-rep solids are present, emitting true
    smooth arcs and circles with multi-part hidden-line occlusion.
  - Added circular magnified **Detail View** (`DETAIL A (2:1)`) with
    configurable magnification scale and target position on the Front view.
  - Upgraded GD&T callouts to support **multiple Feature Control Frames** with
    non-overlapping leader arrows, multi-datum references (`A B`), and ISO 1101
    / ASME Y14.5 `(M)` (MMC) / `(L)` (LMC) material condition modifiers.
- **3D Modeler Polish (UV, Knife/Bisect, Shader Node Editor)**:
  - Upgraded `uv.pack` with a 128×128 occupancy-grid polygon tight packer (4
    orientations with margin dilation) that nests concave/L-shaped islands
    tighter than AABB shelf packing while automatically picking the highest
    texel density.
  - Added a per-face **UV Stretch Heatmap** overlay (**UV Editor ▸ Stretch**,
    blue = distortion-free → red = severe stretch) computed from normalized 3D
    vs UV area ratios.
  - Added Edit Mode **Bisect** (`mesh.bisect`, **Mesh ▸ Bisect**) to slice a
    mesh along a plane with optional inner/outer clearing and manifold hole
    capping, plus **Knife Cut-Through** (`Z` during Knife mode,
    `mesh.knife::cut_through`) to slice both front and back faces.
  - Added Shader Node Editor **Mute** (`M`, `node.mute`, bypassed at WGSL
    compile time and persisted in `.kreate`), auto-adapting **Reroute** wire
    junctions, resizable/tintable **Frame** comment backdrops, and expanded
    Principled `Surface` sockets (**Coat Roughness**, **Specular**, **IOR**,
    **Sheen**).
- **Performance & Memory (Path Tracer, Sculpt, Skinning, Paint, UV Editor)**:
  - Made `PathTracer::set_scene` incremental with a content-hashed per-mesh
    BLAS cache and GPU texture-array cache, skipping BLAS rebuilds and CPU
    texture resampling/mipmaps when only transforms or material parameters
    change.
  - Parallelized heavy sculpting strokes (`SnakeHook`, falloff gathering, and
    `Smooth` neighbor averaging) and LBS/DQS armature skinning with `rayon`,
    and added CSR **`SparseWeights`** storage to slash skinning memory for
    multi-bone rigs.
  - Added incremental modal tile caching (`PaintStrokeCache`) and **U/V UV
    Symmetry** (`mirror_u` / `mirror_v`) to Texture Paint (`paint.texture_stroke`),
    eliminating O(N²) re-stamping during long strokes.
  - Optimized the UV Editor for dense meshes with viewport frustum culling,
    half-pixel undirected edge deduplication, batched heatmap mesh rendering,
    and sub-pixel edge skipping above 10k faces.

## [0.24.0] - 2026-12-08

### Added

- **Edit Mode live X/Y/Z symmetry**: added `X` / `Y` / `Z` symmetry toggles in
  the Edit Mode viewport header; moving, rotating, or scaling vertices in Edit
  Mode mirrors the edit in real time across the enabled local axes without
  needing a Mirror modifier.
- **Node Editor `Ctrl+Right-Drag` knife wire-cut**: holding `Ctrl` and dragging
  with the right mouse button in Shader and Geometry node editors draws a cut
  stroke and disconnects every wire crossed on release.
- **Expanded CAD Feature Edit dialog**: double-clicking a feature in the
  parametric timeline now exposes full shape-specific parameters for **Hole**
  (type, ISO metric size, custom diameter, depth, through-all), **Shell**
  (thickness, open side), **Fillet / Chamfer** (radius/distance, chamfer
  toggle), **Linear Pattern** (count, X/Y/Z step, 2nd count & 2nd step),
  **Circular Pattern** (count, axis, spread angle), **Mirror** (axis),
  **Sheet Metal** (flange height, thickness, bend radius, K-factor, bend angle,
  flat blank), and **Draft** (angle, pull direction).

## [0.23.0] - 2026-12-08

### Added

- **Binary FBX 7.4 export (`.fbx`)**: added full-scene Binary FBX 7.4 export
  (with n-gons, normals, UVs, per-polygon materials, embedded PNG diffuse
  textures, node hierarchy, cameras, lights, skinning clusters, and keyframe
  animations) across **File ▸ Export** and `kreatec convert`.
- **Multi-constraint assembly solver, grounding & non-destructive exploded view**:
  added `assembly.solve` (simultaneous Levenberg–Marquardt multi-mate solver),
  `assembly.ground` (pin/unpin fixed parts), and `assembly.explode_view` (live
  non-destructive exploded view slider in the Design panel & Mechanical menu
  that offsets viewport draw/pick transforms without altering authored part
  transforms).
- **Connected-Only proportional editing, Vertex Bevel & Vertex Slide**:
  - Added geodesic Dijkstra **Connected Only** toggle inside the viewport
    Proportional Editing dropdown (matching GPU deform preview and committed
    `mesh.translate`/`mesh.rotate`/`mesh.scale` edits) so disconnected mesh
    islands stay untouched.
  - Added `vertex_only` mode on `mesh.bevel` (`bevel_verts`, watertight corner
    caps with preserved face/corner attributes) and `mesh.vertex_slide`
    (`vertex_slide`) for sliding vertices cleanly along incident edges.
- **Parametric Draft feature (`feature.draft`)**: added `Shape::Draft` wired to
  OpenCASCADE `kocc_draft` (plus mesh fallback, `.kreate` persistence,
  parameter expression binding, timeline editing, and Mechanical menu entry).
- **2D drawing cylinder axis centerlines & part callout balloons**: generated
  2D sheets now draw ISO dash-dot centerlines for cylinders viewed side-on and
  numbered callout balloons with leader arrows on the Front view for multi-part
  assemblies.

### Changed

- **Boolean UV, material & smoothing preservation**: `boolean` (`Union`,
  `Difference`, `Intersect`) now carries face attributes (`material_index`,
  `shade_smooth`) and barycentrically interpolates corner attributes (`uv`,
  vertex colour) across cut polygons instead of discarding them.
- **Parallel zero-alloc Catmull–Clark subdivision**: parallelized face, edge,
  and vertex evaluation with Rayon, replaced `Vec<Vec<u32>>` per-quad and
  per-vertex adjacency allocations with linear counting-sort CSR arrays and
  `MeshData::from_flat_faces`, and removed per-vertex heap allocations in
  `vertex_point`.
- **Dyntopo spatial hash grid & PathTracer parallel BLAS**:
  - Replaced per-dab O(N) full-mesh triangle scans in `DynCache` with an
    incrementally maintained 3D spatial hash grid (updated in O(1) on edge
    splits, collapses, and brush displacement).
  - Parallelized per-mesh BLAS BVH construction in `PathTracer::set_scene` with
    Rayon for faster multi-object path-tracing scene updates.
- **Stage-cached exact OCCT solids & sparse zero-alloc 2D sketch solver**:
  - Added a thread-safe LRU stage cache in `feature::exact` keyed by
    feature-prefix hash so editing the final feature skips rebuilding earlier
    OCCT stages and STEP/HLR exports reuse the cached exact `Solid` in O(1).
  - Removed per-iteration Jacobian vector clones in `drawing_solve`, switched
    `J^T J` assembly to sparse per-relation column subsets, and added
    `PieceSolve::conflicts` to identify entities involved in over-constrained
    sketch conflicts.
- **Exact OpenCASCADE (B-rep) CAD kernel & Windows/macOS builds**:
  - Enabled prebuilt OpenCASCADE (`occt`) on Windows and macOS release builds
    (with runtime library bundling and safe fallback) and added MSVC `/EHsc`
    support in `kreate-occt`.
  - Extended exact B-rep evaluation in `kreate-scene` to support Through-All
    Extrude (`more.through`) and exact revolved ISO `Hole` (`Simple`,
    `Counterbore`, `Countersink`, `Tapped`) instead of dropping to mesh
    booleans.
  - Upgraded STEP export to wrap mesh-only sibling parts via
    `Shape::from_triangles` so exact B-rep bodies in mixed assemblies keep true
    analytic surfaces; upgraded HLR DXF drawings to fuse assemblies into a
    single OCCT `Shape::compound` for accurate inter-part occlusion and
    assigned dashed `HIDDEN` linetypes.
- **Persistent topological naming (`EdgeRef` / `FaceRef`) & tilted face-attached sketches**:
  `Round` (fillet/chamfer) and `Shell` features now capture persistent
  geometric edge/face references (backward-compatible in `.kreate` files) that
  re-resolve across upstream topology changes, and face-attached sketches now
  track both face translation and tilt rotation.
- **Hierarchical BOM cleanup & mass rollup**: `build_bom` now excludes cameras,
  lights, sketches, and empty helper nodes, calculates per-part mass from each
  part's material density, rolls up sub-assembly volume and mass, and outputs a
  `Mass_kg` column in CSV exports.

## [0.22.0] - 2026-12-08

### Added

- **Normal & View transform orientations**: added `Normal` (aligned with the
  selected face/edge/vertex surface normal) and `View` (aligned with the active
  camera screen) transform orientations across the 3D viewport header,
  transform gizmo, and keyboard `G`/`R`/`S` axis/plane constraints in both
  Object and Edit modes.

### Changed

- **Shared 3D & CAD viewport responsiveness**:
  - Cached static edge topology/feature bits (`BOUNDARY | NON_MANIFOLD |
    FEATURE`) on `GpuMesh` and removed the duplicate `corner_edges()` pass in
    `ElementFlags::mark_edge_topology`, eliminating the ~800 ms selection-click
    stall on dense meshes.
  - Generalized dirty-chunk GPU `Reshape` from sculpting alone to all
    interactive modal drags (multi-object edits, Extrude, Inset, Bevel, Edge
    Slide, Proportional Editing), avoiding full CPU `RenderMeshCpu::extract`
    rebuilds every pointer frame.
  - Replaced linear O(N) snapping scans in `SnapWorld` with a lazily built
    median-split `FlatBvh` + precomputed `FastProjector` for sub-millisecond
    screen-space vertex/edge/midpoint/centre snapping and front-to-back
    ray-AABB face snapping on dense scenes and assemblies.

## [0.21.1] - 2026-12-08

### Fixed

- **Check for Updates race (`os error 2`)**: serialized startup background
  update downloads with manual **Help ▸ Check for Updates** checks, staged
  archives in isolated per-attempt work folders, and used unique per-call
  temporary filenames in atomic writes and HTTP downloads so concurrent checks
  no longer collide and fail with `ERROR_FILE_NOT_FOUND` on Windows.

## [0.21.0] - 2026-12-08

### Added

- **KOrchestra Zero-Copy digital-twin integration**:
  - Added optional `entity_uid`, `engineering_kind`, and `engineering_props`
    (`stroke_mm`, `power_kw`, `material`, `kynex_template`, `mass_kg`,
    `mount_points`, `extra`) to scene `Object`s with backward-compatible
    `.kreate` serialization, exposed alongside `world_position_mm` and
    `rotation_deg` in `kreate-mcp`'s `get_scene` and `kreatec inspect --json`.
  - Added KOrchestra Live Hub preferences (`hub_url`, `project_id`,
    `bearer_token`) and automatic `POST <hub>/mcp/design`
    `twin.patch_layer(layer="mech")` synchronization on file save or manual
    sync (never during interactive drags), plus `twin.orphan_entity` protection
    when deleting previously synced objects.
  - Added JSON-RPC `notifications/twin_patch` handling in `kreate-mcp` and a
    live **KOrchestra / Engineering** section in the Object Inspector displaying
    cross-department CAE safety factors, electrical PLC/terminal assignments,
    and simulation collision counts.
  - Added `mhub.info`, `mhub.artifact_export` (single-part STEP export with
    SHA-256), and `mhub.snapshot` (PNG export) MCP tools to `kreate-mcp`.
  - Added `--uid <uid>` single-part STEP extraction option to `kreatec convert`.

### Fixed

- **Android mobile chat input & keyboard layout shake**: replaced the dummy
  `EditText`/`TextWatcher` bridge with a dedicated `BaseInputConnection` host
  view that forwards Korean/CJK preedit, commits, Backspace, Delete, and Enter
  directly without fighting `ANativeActivity_showSoftInput`; scheduled UI
  redraws on incoming Android IME/inset wakeups; switched `windowSoftInputMode`
  to `adjustNothing` with separate system safe-area and soft-keyboard insets;
  and locked the active phone sheet cleanly above the keyboard without
  overflowing or shaking the 3D viewport.

### Removed

- Removed GitHub Sponsors / Donate menu items, About dialog button, command,
  translations, and README section.

## [0.20.2] - 2026-12-07

### Changed

- **Android GPU & tile-renderer performance preset**: added a DPI-aware
  default 3D `resolution_scale` (`0.45–0.75` on 3×–4× phones while keeping
  UI crisp at native DPI), disabled heavy SSR/AO/contact-shadow/16-frame
  accumulation and auto path-tracing by default on Android, cut Android
  shadow maps from 64 MiB to 8 MiB (`512² × 8`), enabled `StoreOp::Discard`
  on unused SSR G-buffers and `LoadOp::Clear` on full-screen resolves,
  enabled `MemoryHints::MemoryUsage` with frame latency `2` on Android, and
  batched per-object uniform uploads into one write per active ring.
- **Faster startup & lower memory**: compiled `PathTracer` lazily on first
  path-traced use, reused a single scratch ID texture in `Viewport::warm_up`
  (eliminating a ~166–288 MiB startup spike and Hi-Z leak), loaded
  `viewport.txt` in a single read, skipped Hangul glyph prewarming on
  non-Korean locales, capped Android `rayon` workers to `2–4` for big.LITTLE
  CPUs, skipped desktop MCP bridge / self-updater threads on Android, and
  enabled Gradle R8 minification with JNI keep rules.
- **CPU, UI & touch responsiveness**: cached `Materials::compile`,
  `update_sketch_view`, `history_steps`, `searchable_menus` labels, and
  `gfx.meshes` lookups; skipped `publish_mass` during drags and unused phone
  panels; replaced `O(M²)` ribbon width layout with `O(M)`; coalesced
  120–240 Hz drag/hover pointer moves to once per frame; skipped continuous
  GPU ID passes during navigation and touch hover while resolving Object/Face
  taps instantly via CPU BVH; scaled touch slop to ~8 dp and centered
  pinch-to-zoom on the two-finger midpoint.

### Fixed

- **Android suspend battery drain, surface resume & undo budget**: fixed
  `about_to_wait` spinning at 100% CPU while suspended, safely released the
  Vulkan surface and triggered background autosave on `suspended()`, handled
  `memory_warning` cache trimming, fixed `DocumentFile::touch` resetting the
  15-second idle autosave timer on unchanged redraws, and deduplicated
  shared retired meshes/images across undo snapshots so the 64 MiB mobile
  undo cap is accurately enforced.

## [0.20.1] - 2026-12-03

### Added

- **Android safe-area insets & mobile usability upgrades**: bridged Android
  system bar, display cutout (camera hole/notch), and soft keyboard (IME)
  insets through `KreateActivity` so top and bottom panels never sit behind
  system chrome; adopted Android's `sw600dp` smallest-width rule so landscape
  phones keep the phone layout; enlarged top-bar touch targets (`36×36`),
  added one-tap Edit Mode **Vertex / Edge / Face** buttons and a **Shading**
  mode switcher to the mobile tool strip, and enabled mobile-clamped
  **Preferences** and **Export Options** dialogs.

### Fixed

- **Title bar menu overlap on mobile, tablets & narrow windows**: reserved
  exact width for right-aligned top-bar controls (`Undo`/`Redo`/`Search`/
  `Menus` on phones; `Search` and status badges on tablets/desktops), capped
  and truncated the mobile mode dropdown, collapsed `File`/`Edit`/`Render`/
  `Help` into a single **Menus** button on narrow screens, and constrained
  welcome/adjust/command-palette popups so controls never collide or clip.
- **Mesh `Select > Linked` direct adjacency**: updated **Select Linked** in
  Edit Mode to expand only to elements directly connected to the current
  selection (1-hop adjacent edges, faces, or vertices) rather than flooding
  the entire connected mesh island.

## [0.20.0] - 2026-12-02

### Added

- **AI Chat streaming, Base URL configuration & quick access**: OpenAI-compatible
  SSE streaming (`"stream": true`) with instant cancellation and token usage
  reporting for EXAONE and OpenAI, custom Endpoint URL editor per AI service
  in Chat & Preferences, one-click **AI Chat** button in the top bar, and
  auto-opening API key drawer when switching to a key-only provider without a key.
- **Overhauled Welcome screen & Toast notifications**: clickable **Recent Files**,
  **Open…**, **Sample**, and **Open AI Chat** buttons with `Escape` dismissal,
  plus auto-fading bottom-right notification pills for saves, exports, and errors.
- **3D modeling visual guides & in-app F1 Shortcut Cheat Sheet**: live 3D X/Y/Z
  axis guide lines during constrained `G`/`R`/`S` transforms, dashed proportional
  falloff ring during `O` editing, Camera View / Local View badges in the viewport
  HUD, and a searchable in-app **Keyboard Shortcuts** window on `F1`.
- **Outliner, Properties, Modifiers & Preferences upgrades**: multi-select drag
  and full-row drop targets, Expand/Collapse All buttons, Korean choseong (초성)
  search in Outliner, independent modifier collapse vs. enable state, **Uniform
  Scale (Lock XYZ)** toggle and multi-selection count badge in Properties,
  categorized left-rail tabs in **Preferences** (Interface / Viewport / AI / Keymap),
  two-click Workspace Delete confirmation, **Reset Default Layouts**, and
  **Clear Recent** in `File > Open Recent`.
- **Sketch Revolve preview & camera restore**: 3D wireframe preview and Join/Cut
  target list for **Revolve**, **Extrude** taper and through-all preview, and
  automatic 3D camera restoration when exiting Sketch Mode.

### Fixed

- **Interactive context menus, wheel/zoom bleed & Export/Fillet polish**:
  right-click modal operators (`Move`/`Rotate`/`Scale`/`Bevel`/`Inset`/`Extrude`/
  `Loop Cut`/`Knife`) now launch interactively, scroll wheel and pinch-zoom are
  gated to the viewport, `mm`-aware scrub speeds with `Shift`/`Ctrl` precision
  modifiers, right-click numeric reset/keyframe/driver menu, modal arithmetic &
  unit expressions (`+`, `*`, `(`, `)`), auto-appended export file extensions,
  and edit-cage raycasting so Loop Cut / Knife / Alt-Click Edge Loop work even
  with active modifiers.
- **Real HTTP API error reporting & Sketch UX fixes**: preserved 4xx/5xx JSON
  error bodies for EXAONE/OpenAI/Anthropic/Gemini, hid irrelevant 3D gizmo tools
  in the Sketch ribbon, prevented `sketch_waiting` from sticking when dismissing
  the plane picker, fixed main viewport pan/orbit scaling in split layouts, and
  eliminated overlapping floating overlays and nested Preferences scroll areas.

## [0.19.1] - 2026-11-30

### Fixed

- **API keys UI drawer & Preferences section**: fixed an `egui::Id` scope
  mismatch in the Chat panel where clicking the **API keys** button did not
  open the key input drawer, added a quick-open **API keys** button directly
  beside account / missing-key notices, and added an **API keys** section
  (Claude, Gemini, ChatGPT, EXAONE) directly inside **Preferences**.

## [0.19.0] - 2026-11-29

### Added

- **LG AI Research EXAONE API integration**: direct HTTPS API support for
  EXAONE (`K-EXAONE 2.5` / `k-exaone_v2.5`, OpenAI-compatible
  `https://api.exaone.ai/v1/chat/completions`, `EXAONE_API_KEY` &
  `EXAONE_BASE_URL` overrides) with in-process MCP tool calling, configurable
  `reasoning_effort` (`low` / `high` / `max`), and API key storage in the Chat
  panel (`EXAONE (LG AI Research)`).

## [0.18.0] - 2026-11-29

### Added

- **3D Print Bed wireframe guide & Tablet floating shortcut bar**: toggleable
  3D build-volume wireframe box (`Overlays` and `Print Check` panels) and a
  floating bottom-center touch toolbar (Undo, Redo, Move, Rotate, Scale, Mode)
  for tablets and touchscreens.
- **Drawing Sheet UI upgrades & exact 2D DXF**: Drawing Sheet dialog options for
  **Multi-Page PDF** (Page 1 assembly overview + BOM, Pages 2+ per-part detail
  sheets) and **ISO 1101 GD&T Feature Control Frames**, hierarchical indented
  BOM CSV output for multi-level assemblies, and exact analytic OCCT HLR curve
  projection (`Line`, `Circle`, `Arc`) when exporting 2D DXF drawings.
- **Persistent face-attached sketches**: sketches created on a solid face store
  a stable `FaceRef` (persisted in `.kreate` files) and automatically follow
  upstream body edits such as extrude height changes.
- **Android Korean/CJK IME, system clipboard & SAF save reuse**: full Java
  bridge in `KreateActivity` for system clipboard read/write, hidden `EditText`
  `InputConnection` host for Korean/CJK IME composition & commit, and
  persistent SAF URI reuse when re-saving to the same file.
- **OpenCASCADE exact B-rep kernel bundled in releases**: Linux (`x86_64`) and
  macOS (`arm64`) release builds now ship with `--features occt` enabled and
  dynamically-linked OpenCASCADE libraries bundled beside the binary.

## [0.17.0] - 2026-11-28

### Added

- **Exact CAD B-rep kernel & STEP fidelity (optional `--features occt`)**:
  exact analytic OpenCASCADE support for Fillet, Chamfer, Shell, Sweep, Loft
  and tapered Extrude (Draft), automatic OCCT fallback when importing complex
  curved STEP assemblies, and named STEP AP214/AP242 export (`THIRD_PARTY.md`
  bundled in releases).
- **Persistent topological naming & 3D assemblies**: stable `FaceRef` and
  `EdgeRef` tracking across parametric dimension edits, a multi-constraint 3D
  assembly solver (Planar, Concentric, Distance, Parallel, Perpendicular and
  Angle mates), non-destructive exploded views, and indented hierarchical BOM
  generation with CSV export.
- **Analytic 2D drafting, GD&T & multi-page PDF**: exact OCCT Hidden-Line
  Removal (`HLRBRep_Algo`) projection for 2D drawings, ISO 1101 / ASME Y14.5
  GD&T Feature Control Frames, and multi-page PDF 1.4 export.
- **Game & texture-authoring pipeline**: high-to-low tangent-space Normal,
  Ambient Occlusion and Curvature map baker (`mesh.bake_maps`), `Weighted
  Normal` modifier for clean hard-surface bevel shading, seam-preserving UV
  repacking and `Decimate`, UV `Mapping` / `TextureCoordinate` and Principled
  `Emission` shader nodes, vertex colour painting, texture paint `Save As…` /
  `Reload`, and multi-clip glTF/GLB animation export (`Selected` / `Active
  Collection` / `Apply Modifiers`).
- **Production rendering & denoising**: `Film Transparent` alpha background
  output (PNG / EXR), tiled high-resolution renders with progress & cancel,
  albedo + normal AOV guide buffers for Open Image Denoise (OIDN), adaptive
  path-traced sampling, area-light MIS, shadow rays, texture sampling and
  orthographic camera support in the path tracer, plus multi-pass ZIP16 EXR
  export.
- **Collaboration, scripting & MCP**: authenticated TLS/bearer-token relay
  rooms with room-secret hashing, sparse live sculpt/paint tile delta sync,
  headless CLI script execution (`kreate --background --script`), richer
  script control flow (`if`/`elif`/`else`, f-strings, scene queries), and
  expanded MCP tools (`capture_view`, `get_logs`, `render_still`,
  `export_file`, `export_drawing`).
- **Robotics, physics, CLI & Android**: URDF joint `<dynamics>` damping /
  friction, `package://` mesh URIs, GLB visual export and verbatim `<gazebo>` /
  `<transmission>` / `<sensor>` block preservation; `O(N log N)` Sweep-and-Prune
  broadphase, body sleeping/waking and articulated Fixed/Hinge/Slider joints
  with PD servo motors; `kreatec --json` (`inspect` / `validate`) and
  full-document `kreatec convert` for glTF/GLB, USD/USDA/USDC/USDZ, URDF, STEP
  and 3MF; Android system clipboard JNI bridge, CJK IME `InputConnection`
  preedit/commit queue, and 64 MiB mobile undo RAM budget.

### Fixed

- Fixed real-world production bugs across orthographic camera export/rendering,
  evaluated modifier export, UV/normal preservation during mesh decimation,
  Fluent localization bundle parsing, relay shutdown race conditions, STEP
  import cancellation handling, and OCCT edge-picking distance tolerance.

## [0.16.0] - 2026-11-25

### Added

- Planar handles (`XY`, `XZ`, `YZ`) on the 3D Move and Scale gizmos, a uniform
  centre ring on the Scale gizmo, and `Shift+X` / `Shift+Y` / `Shift+Z`
  single-axis exclusion during modal Move and Scale (`G` / `S`) in both Global
  and Local orientations.
- Five viewport navigation companion buttons below the Navigation Gizmo (drag
  to Pan, drag to Zoom, Frame Selected, Perspective / Orthographic toggle, and
  Camera View toggle) for trackpad, mouse-only and tablet workflows.
- `Object ▸ Align Objects…` (Min, Center, Max along X, Y or Z) and `Object ▸
  Place on Surface` to rest selected objects cleanly onto the ground plane or
  another object beneath them.
- A quick surface controls strip directly in `Properties ▸ Material` (Base
  Colour, Metallic, Roughness, Transmission, Alpha and Emission Strength) so
  everyday Principled BSDF materials can be tuned without opening the Shader
  Editor, plus drag-to-assign material assets onto objects in the 3D viewport.
- A UV Editor header toolbar (`Unwrap`, `Smart UV`, `Pack`, `Pin`, `Unpin`,
  `Sticky` and `Checker`), live active-material base-colour texture backdrop in
  the UV canvas, and 3D symmetry mirror dots on the mesh surface during Sculpt
  mode when X/Y/Z mirror symmetry is active.
- Direct editing of CAD Extrude `Through All`, `Taper` angle and Boolean
  `Join / Cut / Intersect` operation when double-clicking a feature in the
  Timeline, an STL import unit scale selector (`mm`, `m`, `cm`, `in`) with
  bounding-box dimensions preview, and a render progress status indicator with
  one-click `Save As…` in the Render Viewer.
- Clickable crash-recovery restoration directly from the top app bar (`Recover
  Autosave`) and status bar when unsaved backups are found on startup.
- Dope Sheet keyframe box-marquee selection, `G` horizontal frame dragging and
  `X` / `Delete` keyframe deletion, plus a Timeline `FPS` preset and custom
  frame-rate selector (`24`, `25`, `30`, `60` or custom).
- Starter prompt chips and a clear-conversation button in the Claude assistant
  panel, one-click `Copy Code` + `Follow User` camera sync in live shared
  editing, and a `Space` / `Enter` shortcut to start a 3D walkthrough from the
  Welcome tour.

### Changed

- Outliner collections now fold and unfold cleanly, have a header `+` button to
  create collections directly, keep world transform in place when dragging
  objects into or out of parents, and can be deleted or unlinked from a
  right-click context menu.
- 2D Sketch constraints automatically spread apart instead of stacking on top
  of shared corners, and distance, radius, diameter and angle dimensions draw
  filled arrowheads and extension lines.
- Value scrubbers (`DragValue`) step in proportion to property range and unit
  with `Shift` for 10× finer precision, the F3 Command Palette remembers recent
  operators at the top when opened empty, and Node Editor socket drags snap to
  nearby compatible inputs with an `X` / `Delete` shortcut to remove nodes.
- Turning off tooltip translation in Preferences now falls back cleanly to
  English prose descriptions instead of raw internal key identifiers.
- Updated repository screenshots and added animated workflow GIFs, generated
  reproducibly from the live application shell and renderer.

### Fixed

- Long operator echo lines in the status bar now truncate cleanly before the
  scene statistics on narrow windows instead of overlapping them, and the
  Adjust Last Operation panel stays clear of the viewport navigation buttons.
- Replaced unsupported small triangle glyphs (`▾`) on material preset buttons
  with bundled triangles (`▼`) so no placeholder boxes appear.

## [0.15.1] - 2026-11-23

### Fixed

- The Android build: the shell's STEP export needs kreate-occt, which the
  Android library did not depend on, so 0.15.0's release stopped there and
  published nothing.

## [0.15.0] - 2026-11-23

### Added

- Assistants change a design as a designer would. get_scene now gives each
  body's features (kind, amount and what it means, operation, whether it
  is bound to a parameter, and the feature.set line to change it), each
  drawing's degrees of freedom, each part's mate, and the design's
  parameters, bindings and measurements — so "make the hole 2 mm deeper"
  edits the feature instead of building the part again.
- run_script answers with what changed — objects added and removed, and
  for each one changed its location, size, faces or features from what to
  what — and takes atomic (a failed line undoes the lines before it) and
  dry_run (run, report, and undo everything).
- Scripts take names, loops and arithmetic — `d = 6mm`, `for i in
  range(6):`, `location=(i * d, r * cos(a), 0)` — unrolled into one undo
  step a line, and `$last` names the object made last.
- list_operators finds operators by words in English or Korean ("fillet",
  "구멍", "mirror"), best first, each with an example line; a misspelt
  operator or parameter is answered with the near ones and what it takes.
- The chat can ask before the assistant changes anything: each change is
  tried and shown with what it would add, remove or change, and made only
  when you press Apply.
- The assistant hears what you did yourself since it last looked — the
  steps and what they changed — with its next answer, and each chat
  message carries the mode, the selection and the file.
- mesh.select_named picks faces and edges by what they are: the top,
  bottom, front, back, left or right faces, the largest face, the open,
  sharp or longest edges.
- On-canvas 3D Move, Rotate and Scale gizmos in the viewport, and
  multi-object relative transform editing in the Transform panel (hold Alt
  or check Apply to all selected).
- Korean initial-consonant (초성) search and 2-beolsik Korean↔English key
  matching in the F3 Command Palette and Keymap Editor, Korean IME parity
  for single-key shortcuts across the Node Editor, Dope Sheet and Graph
  Editor, and automatic OS Korean locale detection with Preferences
  language and translation-scope selectors.
- A CAD command bar (`/` or `:`) in 2D sketch and drawing modes with
  drafting aliases (`REC`, `CHA`, `TR`, `EX`, `PL`, `EL`, `POL`, `F`, `O`,
  `MI`, `DIM`), dynamic `@dx,dy`, `#x,y` and `distance<angle` coordinate
  entry, and sweep-and-prune intersection snapping on large drawings.
- A **3D Preview** toggle on pending assistant changes (preserving your
  redo history), a one-click `@Selection` context chip in chat, script
  conditionals (`if`/`elif`/`else`), `f"..."` formatting, tuple indexing,
  live scene queries (`bbox`, `size`, `pos`, `param`), and a multi-line
  console (`Shift+Enter`).
- **Save Selection as Asset…** in the Asset Browser, workspace Duplicate,
  Rename and Delete in the workspace switcher, `kreatec` conversion and
  Git `diff`/`textconv` across all 18 supported 3D/CAD/2D formats
  (including STEP, 3MF and DXF drawings), and a built-in native HTTPS
  client with no external `curl` dependency.

### Changed

- Help ▸ Report an Issue and Help ▸ Ask a Question replace the contact
  form's e-mail: what you write opens on GitHub, filled in — a bug report
  issue, or a discussion in Q&A or Ideas — with the version, platform and
  graphics card if you like, and you post it there signed in. Answers come
  back to you on GitHub. Nothing is sent from Kreate itself.
- Easier to read and to find your way: text is larger (14 pt, nothing under
  11), and Preferences ▸ Interface Size scales the whole interface from 90%
  to 175%. The mode tabs are full-size, the open one filled in its mode's
  colour, and outside object mode the viewport is framed in that colour.
  Fields and dialog buttons are outlined at 3:1 so a value field no longer
  looks like a label; menus and toolbars stay flat.
- Korean names for every operator parameter (위치, 회전, 크기…) where the
  panels showed the English field name.
- The toolbar's Add and drawing tools are drawn in the text colour: orange
  is only for what is selected or in hand, so the sketch tool held shows.
- Toolbar groups that do not fit go behind » instead of being cut off, and a
  header row that is clipped shows ‹ › to scroll it.
- The status bar says what the mouse does in the mode (click, Shift+click,
  drag); a sketch tool's instruction is in its banner at the top of the
  view rather than also in the corner; the properties panel names its tab
  and shows a scroll bar and a fade when there is more below; the history
  strip says what it is for while it is empty.
- Faster `.kreate` opening and saving via memory-mapped zero-copy slicing
  and multicore mesh encoding/decoding, multicore normal calculation on
  large meshes, longest-prefix caching in the modifier stack, and shared
  BVH + parallel hidden-line removal for 4-view drawing sheets.
- Lower viewport VRAM (~65% less in Studio mode) with lazy render targets
  and immediate Path Tracer BVH release on leaving Rendered mode,
  1,024-vertex dirty-chunk GPU uploads during sculpting, in-place material
  uniform updates in the path tracer without rebuilding the BVH, base-mesh
  reuse during modal topology drags, and compressed sparse vertex deltas in
  live collaboration.

### Fixed

- Ribbon tool buttons activate immediately on click, and the Adjust Last
  Operation panel stays open while orbiting (`MMB`/`Alt`) and reopens with
  `F9`.
- `File ▸ Link` and link refresh now carry and update mesh materials,
  shader-graph textures and material overrides alongside geometry.
- Undo snapshots count uniquely held mesh bytes accurately so the 2 GiB
  history budget holds on sculpted million-face scenes, and recovered crash
  backups remain on disk until saving succeeds.
- Analytic OCCT B-rep feature bodies write exact NURBS surfaces to STEP
  when the exact kernel is enabled, and Android S-Pen stylus pressure
  reaches sculpt and paint strokes.

## [0.14.0] - 2026-11-17

### Added

- A drawing sheet can have a **section**, A-A, in the isometric view's
  place: the parts cut through their middle front to back, the cut
  hatched at 45° with its holes left clear, the cutting line marked A–A
  on the top view (File ▸ Drawing Sheet ▸ Section A-A).
- The path tracer reads textures at the detail they have — to 2048
  pixels a side, within a memory budget — filtered and with mips, where
  it shrank every one to 512 pixels, nearest texel: labels, wood grain
  and normal maps render as sharp as the viewport shows them.
- The rendered view, path traced to all its samples and still, is put
  through Open Image Denoise once where it is installed, as a render is.
- Patterns as Fusion's: a rectangular pattern in two directions — a grid
  (`feature.pattern(count2=…, step2=…)`) — and a circular one spread over
  an angle, end to end, about a construction axis
  (`feature.circular(angle=…, around="Axis")`).
- **Holes at sketch points**, as Fusion's Hole (Mechanical ▸ Holes ▸
  Holes at Sketch Points, with the sketch selected): a hole at every
  point of the sketch — at every circle's centre where it has no points
  — plain, counterbored, countersunk or tapped, blind or through all, as
  one step on the timeline that follows the points (`feature.hole`).
- **Construction planes and axes** (Mechanical ▸ Construct), as Fusion's
  Construct menu has them: an offset plane off a face (its offset and
  angle set in the Adjust panel after), a midplane between two faces, a
  plane through three points, an axis through two, and an offset plane
  from the ground. They are drawn in the view, and the sketch plane menu
  offers each plane to draw on (`datum.plane`, `datum.plane_points`,
  `datum.axis`, `draft.new(plane="object")`).
- **Fillet and Chamfer on the edges you pick**, as Fusion and SolidWorks
  do (Mechanical ▸ Fillet / Chamfer): click edges of a body — a click on
  one takes the edges it runs smoothly into, a round edge whole — type
  the radius, Enter. Click a picked edge again to let it go. The fillet
  is a step on the timeline and stays on its edges through edits that
  leave them where they were (`feature.round(edges=…)`).
- The timeline marks a feature that makes nothing — its sketch gone, its
  region or its edges gone, nothing before a pattern to repeat — in red
  with a ⚠, and says why on hover.
- A **rollback marker**: right-click a feature ▸ Roll Back to Here builds
  the timeline only that far; a feature made meanwhile goes in at the
  marker; Roll to End puts the rest back.
- Features can be renamed: right-click ▸ Rename.

## [0.13.0] - 2026-11-17

### Added

- The rest of Fusion's assembly, under Mechanical ▸ Assembly Joints:
  **Motion Link** (one joint follows another by a ratio — gears, a
  screw and its slide); **Contact** on a joint (what it moves stops at
  touching the part in its way, along the whole of its travel);
  **Exploded View** (the parts moved out from their middle, undone with
  Undo); and **New Component** (the selected parts gathered under one
  object, moved and hidden as one).
- **Assembly joints as Fusion makes them** (Mechanical ▸ Assembly Joints ▸
  Joint: …): click where on the moving part the joint is, then where on
  the other part it joins — a face is caught at its middle, or at a
  hole's centre when the click is by the hole — and the part is brought
  there, faces together, and joined. Seven motions: Rigid, Revolute,
  Slider, and the new Cylindrical (turns and slides along the axis),
  Pin-Slot (turns, and slides across), Planar (slides in the plane and
  turns) and Ball (turns every way) — `assembly.joint` for scripts.
- The joints panel has a slider for every way a joint moves, and a ▶
  that plays a joint through its travel and puts it back, as Fusion's
  Animate Joint does. `robot.set_joint` takes `index` for a joint's
  second or third way of moving.
- Extrude has what Fusion's and SolidWorks's have under the distance:
  **Through all** of the part in its way, however thick it is or becomes;
  a **second side** with its own distance; a **start offset** from the
  sketch's plane; a **taper** for a mould's draft; and **Intersect** beside
  Join and Cut, which keeps only what the part and the extrude share
  (`feature.extrude(through=…, second=…, offset=…, taper=…,
  operation="intersect")`; a revolve can intersect too).
- The chat panel has an **Effort** list beside the model: how hard the
  assistant thinks before it answers — Low to Max for Claude, Low to High
  for ChatGPT — kept for each assistant. The assistant picked is the one
  it starts with next time.
- The chat says how long an answer has been coming and which tool it is
  waiting on, and under each answer how long it took and the tokens it
  read and wrote — with their cost, when an API key paid for them.
- Up in the chat's empty box brings back what was last said; an empty
  conversation offers three things to ask, a click each.
- A dimension takes a length with its unit — `20mm`, `1.5 in`, `2 cm` —
  in whatever unit the scene is in. Tab goes to the next number while one
  is being typed in a sketch.
- A sketch says whether it is fully defined, by its prompt: or how many of
  its curves can still move.
- Two parallel sides picked with the Dimension tool are dimensioned as the
  distance between them (level or upright), not as an angle of nought.
- The physical library has paint: car paint under a clear coat in five
  colours, powder coat in two; and polished and anodised aluminium, and
  gloss black and white plastic.
- A render through the connector (`render_image`) is cleaned by Open Image
  Denoise where it is installed, as a render from the Render menu is.
- The material preview looks like SolidWorks: a part's edges — where its
  faces turn, not the facets of a curve — drawn in dark ink, and a pale
  steel-blue sweep to white behind it in the default studio.
- The wireframe overlay starts checked: every edge of a mesh over the
  preview, until it is unchecked in Overlays.
- Drawing or dragging in a sketch catches the sketch's own lines and
  curves, as it catches its points, with snapping off: a circle's centre
  dragged to another circle's rim lands on the rim.
- Faces pushed into a body (E, inward) cut what they sweep through when
  they meet something on the way — the body's far side, a hole, another
  pocket: pushed deeper than the body is thick, a pocket becomes a hole
  through it. A push that meets nothing is as before.
- The Extrude tool shows what it will make: the regions picked as a
  solid, outlined at the sketch and at the distance — in red when it will
  cut a part, in the accent when it joins one or stands alone — and turns
  the view a three-quarter way off the sketch to show its depth; the view
  can be orbited while it is open.
- A sketch's first point can be typed from a point: with a drawing tool
  in hand, over a face's corner or any point of the sketch, type how far
  across and up ("20, 10") and Enter — the line, rectangle or circle
  starts there. Over nothing, it is measured from the sketch's origin.
- G in a sketch takes up what is selected: it follows the pointer, caught
  by what drawing is caught by, until a click sets it down; Escape or the
  right button puts it back.
- Moving objects with snapping on, sketches are caught and catch: a
  sketch's ends, centres and lines are there for anything to land on, and
  a sketch being moved lands by its own nearest end.
- A sketch offset shows what it will make as the pointer moves, with the
  distance written by it; a distance typed and Enter makes it there, on
  the pointer's side, without a click.
- Pattern along a path in a sketch (Pattern ▸ Along Path): pick the
  curve — or curves joined end to end — and the copies follow it, spread
  over the whole of it or a spacing apart, turned with the path or not.
  `draft.pattern(kind="path", path=[…])` for scripts.

### Changed

- Renders and the rendered view look as a product shot does. The default
  studio is a white cove under bright lamps — pale below, darker above, the
  softboxes several times either — so chrome and brass show shape and not a
  flat grey; the part stands on light paper. The path tracer reflects the
  environment at its own sharpness (it read a 128-pixel copy), aims at the
  lamps and the environment at every surface (it took one of them by
  turns), and spreads each pixel's samples as a bell, not a box. A render
  is made at High quality by default (256 samples, 6 bounces), gets the
  samples it asks for past 512, and goes onto an eight-bit screen with a
  step of noise, so a backdrop's sweep no longer bands.
- A sketch on a face holds the face's outline as a line for each straight
  side: a line of the sketch can be made parallel to, square to or
  dimensioned from one side of the face.
- A new body carries the sketch it was made from: moving the body moves
  it whole.
- A pattern along a path is on the path: what is repeated is put with
  its middle on the path's start and the copies go on from there, where
  they had traced the path's shape beside it.
- The Sketch tab asks where the sketch goes every time — a plane for a
  new one, or one of the sketches there are — where, with a sketch
  selected, it had gone straight back into that one. F2, Tab on a sketch
  and a double-click in the timeline still open the sketch itself.

### Fixed

- An assistant reading the scene sees a body made from sketches as it is:
  its size in get_scene, its volume in measure, its faces in get_mesh,
  check_overlaps and analyze_mesh. It saw an empty, open surface.
- Boolean, Hole and Join read a body made from sketches as what it shows:
  cut with one, they cut nothing; a hole in one "missed the part"; joined,
  it was removed. Applying a modifier to a body is refused with what to do
  instead, where it used to take the modifier off and lose its work.
- A hole stays with its part when the part is moved; so does the live cut
  of an extrude into a mesh.
- A pattern, a ring or a mirror whose feature is suppressed is left out
  with it, where it repeated the feature before that one instead.
- A face pushed in exactly as deep as its wall is thick makes a hole
  through, not a floor of no thickness.
- A sweep along a curve follows the curve when its points are moved.
- An interference check says which pair it could not finish, where it
  showed the whole of one part as the overlap.
- In a sketch: a line or spline under way is kept when another tool is
  taken up or the sketch left; a double click ends a line where it is and
  leaves no line of no length; a control-point spline can be finished
  (Enter, right click); what was selected stays selected through a drag;
  a click a few pixels off a point no longer moves it; a trimmed curve
  keeps its layer and its being a construction line, and its untouched end
  stays joined; an angle dimension holds its side; a conic's fullness is
  read as a number in a millimetre scene; a pattern's path is not carried
  from one sketch into another; a circle with its centre fixed is no
  longer drawn as reference.
- A sketch on a face no longer shows the face's outline as a rectangle
  you drew: it is reference, drawn thin and purple inside the sketch and
  not drawn again outside it, where the face's own edges already are.
- A trim in a sketch reaching a curve's end — a rectangle's side cut at
  its corner — left a point with no line to it there.
- Extruding one of several boxes drawn on a face extruded the others
  instead: the Extrude tool picked every profile at once, and the click on
  the box wanted put that one back. It now starts with what is selected in
  the sketch, or the one profile when there is just one, or none; a click
  picks the region under the pointer itself, not the edge it was caught by.
- After drawing on a part's side or a tilted plane, orbiting the view
  turned it about one axis only: the view was left rolled, as squared to
  the sketch. Orbiting levels it first.

## [0.12.0] - 2026-11-15

### Added

- Help ▸ Check for Updates looks for a newer release now, rather than only
  when Kreate starts, and says what it found: the latest is running; a
  newer one, downloaded and used at the next start (or already waiting);
  or why this copy does not update itself — a build folder's, the
  Microsoft Store's, or turned off.
- A tablet keeps the desktop's layout, at a finger's size: once a finger
  touches the screen, controls grow to a finger's height, the seams
  between areas take a finger's width, and picking vertices and edges
  reaches as far again and a half; a mouse moved brings the desktop's
  sizes back. A finger held still for half a second and lifted is a right
  click. Hide Panels, beside undo and redo, puts every area but the
  viewport away until it is pressed again — for a tablet held upright, or
  whenever the scene wants the room.

### Fixed

- The chat panel's buttons (New Chat, Export, History, API keys) were
  drawn over the model's name when the panel was narrow; they go under
  the pickers when they do not fit beside them.
- Signing Gemini in from the chat panel ended "Authentication cancelled by
  user": the Gemini CLI signs in with Google only where it can ask, so Sign
  In now opens it in Terminal to choose Login with Google, and the panel
  takes up the account once its credentials are saved. Off a Mac it says
  to do the same in a terminal, or to save a Gemini API key.
- A Gemini CLI given an API key at its own /auth (kept in the keychain)
  was sent to a Google sign-in from Kreate anyway, and the panel waited
  for one that would never come. The CLI's own choice of how to sign in
  now stands, and the panel names it signed in; signing in in Terminal
  ends when the CLI is given a key there too, and says so instead of
  asking for a code to paste.

## [0.11.0] - 2026-11-14

### Added

- A phone's layout, on Android below 600 points across (or anywhere with
  `KREATE_LAYOUT=phone`): the viewport whole; a bar with the mode, undo,
  redo, search and every menu; along the bottom Add, Move, Rotate, Scale
  and Delete, and tabs that raise the scene, the properties, the material
  or the assistant in a sheet. With Move, Rotate or Scale in hand, a
  finger dragged across the view transforms what is selected, and lifting
  it confirms; a tap still selects. Controls are a finger's size.

### Fixed

- Gemini (and Codex installed by npm) in the chat panel said "env: node:
  No such file or directory" when Kreate was started from Finder or the
  Dock: the assistant's program now starts with its own folder, and where
  package managers install, on its PATH.

## [0.10.0] - 2026-11-14

### Added

- API keys for the chat panel's assistants (API keys, beside History): an
  Anthropic key for Claude, a Google one for Gemini, an OpenAI one for
  ChatGPT. Each is kept only in Kreate's settings folder, readable by the
  user alone, shown again only by its last four characters, and handed to
  the assistant's program when it starts — ahead of any account it is
  signed in to. A key saved for Gemini works too, where one put in the
  Gemini CLI's own settings had been passed over for a Google sign-in.

## [0.9.0] - 2026-11-14

### Added

- An Android build, to try on a device: the Android workflow makes an APK
  (64-bit ARM, Android 8 and up, debug-signed). It is the desktop program
  with a mouse and keyboard in mind; one finger is the left button, files
  are saved to and opened from the app's Documents folder, and finger
  gestures, a file picker and the on-screen keyboard are still to come.
  See apps/kreate-android/README.md.
- On Android: two fingers turn and pinch-zoom the view, three move it, and
  a two-finger tap is a right click; one finger taps and drags. Open
  brings up the system's file picker, Save offers a copy where you like,
  and the keyboard on screen comes up for a text field. Coming back from
  another app no longer loses the picture.
- 3D paths (Add ▸ Curve ▸ 3D Path), Fusion's 3D sketch: click points in
  space — they catch on corners, edges and faces — and Enter makes a curve
  object through them, straight or smooth, its corners bent to a radius
  as a pipe's are. A sweep follows it; any curve object is now a path a
  sweep can take.
- Conic curves in a sketch (exact: an ellipse's arc, a parabola or a
  hyperbola's by rho), and Text on Path: letters along a curve as outlines
  to extrude or cut, round a closed curve outside it and centred on top.

## [0.8.0] - 2026-11-11

### Added

- More ways to draw in a sketch, as Fusion has them: a 3-point (turned)
  rectangle, a polygon around a circle or by one edge, an ellipse, an arc
  slot, a circle tangent to two lines (at a radius) or three, and a
  control-point spline. A Collinear constraint keeps two lines on one line.

- Project and Intersect in a sketch (Sketch menu): click a part and its
  outline and edges seen square to the drawing — or where the drawing's
  plane cuts it — come in held, on a PROJECTED layer, to draw against and
  close profiles with; they follow the part when the drawing is taken up
  again (or Update Projections). Slice cuts away what is in front of the
  drawing's plane while drawing.

- Sketch tools as Fusion has them: Extend (a line or an arc on to what it
  meets), Break (split where crossed), Chamfer (a straight cut between two
  lines), and Move, Turn or Scale (about a point, or as a copy; a scale
  takes the entities' own dimensions with it).
- The sketch line tool infers as Fusion's does: within two degrees a
  segment turns level, upright, along or square to a line, or on along an
  arc it leaves — shown by the pointer, held as a constraint (Ctrl draws
  free); an end landing on a curve is held on it, at a line's middle to
  it. A while drawing lines makes the next segment a tangent arc.
- Typed values stay as dimensions: a line's typed length, a rectangle's
  width and height, and a circle's diameter. A line takes a second typed
  value as its angle, in degrees.
- Sketch tools: Center Rectangle, Tangent Arc on its own (from the end of a
  line or arc), and the Midpoint and Symmetry constraints.
- Offset takes a chain whole: curves joined end to end are offset to one
  side together and meet at their corners again, lines where they cross
  and curves round the corner. With nothing selected, the first click takes
  the chain under it.
- Selecting in a sketch: a double-click takes the chain a curve is joined
  into; Ctrl-click (Cmd-click on a Mac) takes something back out; a box
  drawn right to left is a crossing box, dashed, taking what it touches.
- The AI chat picks its model: beside the assistant, a list of the models
  its program takes (Claude's Opus, Sonnet and Haiku; Gemini's and
  ChatGPT's), its own default first, and a box at the bottom for any
  other model name. Remembered for each assistant.

### Changed

- A constraint that says what is already held is refused, and a driving
  dimension of what is already held goes in as a driven one, instead of
  over-constraining the sketch.
- In a sketch, Delete (and a Mac's delete key) removes what is selected,
  and X makes it construction, as in Fusion; X had deleted. Delete also
  removes objects and mesh elements, beside X.
- A sketch no longer marks every corner where two ends meet.
- Ctrl+Shift+Z redoes, beside Ctrl+Y.
- Add Modifier lists every modifier: Triangulate, Weld, Displace, Simple
  Deform, Screw, Decimate and Shrinkwrap were missing from the panel.
- An operation that fails says why in the status bar; it had said so only
  to the console.
- The Save, Undo and Redo buttons show their keys.
- In the Extrude, Revolve, Pattern and Edit Feature dialogs Enter is OK
  (and Escape cancels Edit Feature); a greyed OK says what it is waiting
  for.
- A child dragged onto the outliner's Scene Collection row comes off its
  parent.
- The console brings back the lines run before, with Up and Down.
- A feature can be suppressed and put back, and moved earlier or later
  among its body's, from its right-click menu in the timeline — with
  Delete there too. `feature.suppress` and `feature.move` for scripts.
- A part mated to another (Align Faces) keeps its mate: the Object tab's
  Mate panel changes the gap between the two faces and turns the part
  about their normal, the faces staying together, or takes the mate off.
  `object.mate_set` for scripts. Saved with the document.
- Drawing sheets mark what is round and seen end on — holes, bosses,
  shafts — with a centre mark, write its diameter once for all of one
  size ("4x Ø5"), and say where each is from the view's corner.
- An HDRI of your own as the environment (Render ▸ Environment ▸ Add
  HDRI…): it lights the part, is what its metal reflects and is what is
  behind it, in the preview and in renders, and stays in the list.
- In edit mode Subdivide is Alt+S and Recalculate Normals is Alt+N: on
  Shift+S and Ctrl+N they hid the snap pie and New File there.
- NLA strips play from rest each frame, as in Blender: a strip that adds,
  with nothing under it, adds to no movement rather than to the last
  frame's.

### Fixed

- The Delete key did nothing anywhere: no binding on it could be reached,
  the timeline's included.
- Importing a DXF whose text held Hangul, or any letters from a code-page
  file, stopped the program. A DXF with an absurd block array no longer
  hangs the import, a large one reads in a fraction of the time, and a
  turned block inside a mirrored one lands where it should.
- DXF export writes text an R12 reader can read: degrees, diameter and
  plus-minus as DXF's codes, Hangul as `\U+` escapes, a per cent sign as
  one; a dimension's Ø, ° and ± were written doubled and came back as
  `%c`.
- With four lamps or more, some went dark across parts of the view, and a
  lamp with an IES profile hid the two after it: the light cull read the
  lamps at the wrong stride.
- The path tracer: an empty scene could hang the GPU; a face lying on the
  studio floor flickered against it; a dolly or zoom threw the carried
  picture away, leaving a moving view noisy; part-subsurface materials
  came out too bright.
- A sheet-metal flange away from the origin did not weld to its plate,
  leaving the body open; a bend angle from a script or a file is kept
  between flat and folded back.
- The Triangulate modifier dropped sharp edges, creases and seams. A loop
  cut of three or more slid to an end stacked its loops on one spot. A
  voxel remesh with a tiny voxel size could stop the program.
- Sketch tools: a quarter turn (Move/Turn/Scale) collapsed level and
  upright lines; Break left dimensions on the wrong piece; Extend, Chamfer
  and Fillet were pulled back by the line's own length dimension; a
  fillet's lines did not follow when its radius was changed; a copy of
  text was not turned or scaled.
- A projected outline was thrown away and remade each time a sketch was
  opened, taking the constraints and dimensions on it.
- `draft.dimension_set` from a script made the dimension driven, so
  nothing moved; `feature.set` naming only an amount turned a cut into a
  join. A slide joint's default travel is 10 cm each way, not 3.14 m.
- Pasting or importing objects left a boolean's cutter, a path, a
  feature's sketch and the like pointing at the originals.
- Renaming a bone lost its animation in NLA strips. A particle instance
  turned or scaled did not update its particles.
- Typing in the chat or any field while a sketch tool, the knife or
  Measure was active also drove the tool.
- In a sketch, a drag interrupted by a tool key or Delete could undo
  everything drawn since on the next drag; after an undo, Delete could
  remove the curve next to the one selected; a dragged point could snap to
  the wrong curve.
- Recover asked nothing before replacing the open document, and deleted
  an autosave it had failed to read.
- A request or an import arriving in the middle of a move or a drag was
  silently undone by it.
- A number typed into a field was an undo step for each keystroke.
- The Adjust panel kept the first run's values when the same operation
  ran twice. Clicking a pie menu's entry also clicked the view behind it.
  The graph editor's keys stopped working after a middle-button pan.
- The chat's box for another model's name could not be clicked into.
- NLA: an Add, Subtract or Multiply strip built on the last frame's
  result, so the object flew off as it played, and a strip of part
  influence crept; the same frame asked for twice gave two poses.
- Where there is only Windows' software renderer (a virtual machine, a
  remote desktop without a GPU) asking for path tracing stopped the
  program; the rendered view stays rasterised there.
- A long text file or video transcript attached to a Claude chat message
  kept the assistant from starting.
- What was saved in a crash was never offered back at the next start.
- The keymap editor could not take a key with Ctrl, Shift or Alt; a key
  captured onto a mouse binding killed it; a binding left listening when
  its panel closed took the next key pressed anywhere. Escape stops it
  listening.
- The Solidify modifier dropped UVs, materials and smooth shading.
- A DXF's layer linetypes and frozen layers were lost on import.
- In a render, the studio floor and backdrop were missing behind glass
  and cut-out materials: a glass on the floor stood on the bare
  environment with no shadow under it.
- The node editors kept one graph's selection when another was shown, so
  X removed nodes of a material nobody had touched. In Geometry Nodes,
  Shift+D, Ctrl+G, Alt+G and copy and paste emptied the selection and did
  nothing; they are off there until those exist.
- A drawing entity written by a newer Kreate stayed unread for good once
  an older one had saved the file.
- A small part's measured inertia was written to URDF as zero, and a
  mirrored part left out of its link's mass.
- A document holding a number that is not finite saved as a file that
  would not open; the save is refused instead and says why. Parenting to
  an object scaled to nothing no longer makes one.
- Dragging a modifier's value was an undo step for every frame. Escape in
  a driver's or a parameter's expression kept what was typed. X over the
  graph editor's channel list deleted the object.

## [0.7.1] - 2026-11-07

### Fixed

- The Wireframe overlay turns the wireframe on and off in the material
  preview, the view Kreate works in; it had done so only in a shading
  mode the program no longer offers, so the switch did nothing. The
  preview starts with it off, as it always looked.

## [0.7.0] - 2026-11-06

### Added

- Outdoor's sky is a physical daylight model (Preetham's), its sun the
  colour the air leaves it; and a Sunset room, the sun low and orange.
- A point light or a spot can take a luminaire's measured shape from its
  IES file (Light tab, Load IES…), in the viewport and the path tracer.
- Materials can scatter light below their surface — skin, marble, wax,
  milk — with a colour and a radius: the path tracer walks it through the
  solid, so a face out of the light glows with what came through; the
  viewport shows its colour.
- Glass can take colour out of what passes through it, by an absorption
  colour and distance: a wine bottle, sea water. glTF's
  `KHR_materials_volume` carries it.
- Materials have a clear coat (car paint, varnish), a fabric sheen, a
  brushed (anisotropic) highlight and a specular weight, in the Material
  tab, the path tracer and the viewport alike; glTF files carry them as
  `KHR_materials_clearcoat`, `_sheen`, `_anisotropy` and `_specular`.
- A non-metal's reflection follows its index of refraction: water reflects
  less than glass, a gem far more.
- A finished render (F12, Ctrl+F12) is denoised by Intel Open Image
  Denoise when it is installed beside Kreate — the release builds carry
  it — keeping fine texture and soft shading that the view's own filter
  blurs. Without it a render is filtered as before.

- Sheet metal from a sketch (Mechanical ▸ Sheet Metal ▸ From Sketch): any
  outline, holes and all, made a plate with flanges bent up from its
  straight edges (every one that can take one, or those named), as a body
  that follows the sketch; File ▸ Export Drawing ▸ Sheet Metal Flat
  Pattern writes its blank as DXF or PDF, with the bend lines and each
  bend's direction, angle and radius.
- Assembly joints (Mechanical ▸ Assembly Joints): a hinge, a slider or a
  fixed joint at the 3D cursor joins the active part to another; the part
  then turns or slides within its limits from the Robot panel's slider,
  carrying what is joined to it. They are the same joints a URDF robot
  has, so they pose, mimic, rig and export the same way. Check Joint
  Motion takes a joint through its travel and says where its parts run
  into the others.
- The Physical Properties panel shows a part's moments of inertia about
  its centre of mass, by its material's density; a URDF export gives each
  link with none of its own the mass, centre and inertia measured from its
  meshes, so a simulator has bodies to move.

- A 2D drawing — a sketch or a drafting drawing — can be exported as DXF
  (File ▸ Export Drawing ▸ Active 2D Drawing, File ▸ Export, or the
  connector's `export_file` with `.dxf`): R12, which every drafting program
  and cutting machine reads, with its layers, colours and linetypes, arcs
  as arcs, ellipses and splines as fine polylines, and dimensions drawn out
  with their tolerances.
- Drawing sheets (File ▸ Export Drawing ▸ Drawing Sheet…): the shown parts
  on A4–A0 paper at a standard scale, in third-angle (KS B 0001) or
  first-angle projection, with an isometric view, the overall sizes, a
  title block and a parts list, written as a vector PDF (Korean text
  included) or a DXF. Made from the parts as they are each time.
- Sweep and Loft are features (Mechanical ▸ Shapes): the body keeps them
  on its timeline and follows when the profile, the path or a section is
  edited, and they can join or cut an existing body. Sweep with no profile
  sketch still makes a round pipe as a plain part.

### Changed

- The path tracer uses the GPU's own ray tracing where it has it (Vulkan
  ray queries); `KREATE_RAY_QUERY=0` turns that off. Elsewhere it walks its
  own trees as before.
- Linked copies of a mesh are stored once in the path tracer and placed
  where each one stands, so a scene of many copies costs the memory and the
  build time of one.
- The path tracer's samples are a scrambled Sobol sequence rather than
  independent random numbers: the same picture in about half the samples.
- Among several lamps, the path tracer aims at each by how much it lights
  the point, so a scene with many dim lamps and one bright one is far less
  grainy.

### Fixed

- Editing a pattern feature showed its count divided by the length unit
  (3 copies read as 3000 in millimetres).
- A file saved by a newer Kreate keeps the features this one does not know
  through an open and a save; opening it says how many were kept unbuilt.

## [0.5.3] - 2026-10-28

### Added

- The Claude connector has an `environment` tool that reads or picks the
  studio (Studio, Bright Studio, Grey Room, Outdoor), as the Render tab
  does; the context reports it too.

### Changed

- The connector's file tools say they open DXF drawings and STEP parts,
  and its render tool says what a render stands on.

## [0.5.2] - 2026-10-27

### Added

- Drawing in a sketch catches the parts already modelled — their corners,
  edges' middles, faces' centres and edges, laid onto the sketch's plane — whether snapping
  is on or not, as it catches the other sketches.
- The outliner gathers the sketches under a Sketches heading, a sketch on
  a part's face among them.
- The sketch-plane menu lists the sketches there are, to open one.
- An extrude's join or cut can go into any part, picked in its dialog.
- Offset and mirror take a distance: an offset's, typed first or changed
  in the last-operation panel (negative for the other side), and a
  mirror's, which moves its line and so the gap to the copy.
- Environment presets in the Render tab — Studio, Bright Studio, Grey Room
  and Outdoor — each its own lights, backdrop and exposure, remembered
  between sessions.
- Final renders and the rendered view stand the parts on an invisible
  floor that catches their shadows and a faint reflection, in front of a
  light studio backdrop, as a product shot has.

### Changed

- The studio light has an overhead strip and two side strips beside its
  key, fill and rim, for longer highlights on curved parts.

- F2 with no sketch selected asks where a new one goes, rather than
  opening the first sketch in the scene.
- A join or cut into a part that is not a sketch body leaves only the
  result: no body of the extrude's own beside it.
- An offset of several curves is one step.

### Fixed

- Choosing what to mirror, offset or pattern and then the tool lost the
  selection.

## [0.5.1] - 2026-10-27

### Added

- DXF import: File ▸ Import, a drop on the window or the connector brings a
  2D drawing in as a drawing — lines, circles, arcs, ellipses, polylines
  with their bulges, splines, points, TEXT and MTEXT, on their layers with
  their colours, blocks drawn out where they are inserted, in the unit the
  file declares (millimetres when it says none). One step to undo.
- A drawing's text is shown in 2D, at its size and turned as it is.
- F2 into a drawing frames what is drawn in it.
- A sketch fillet's radius can be typed before its corner is clicked, and
  it stays a radius dimension that can be changed afterwards.
- More ways to draw a circle and an arc: a 2-point circle (the ends of a
  diameter), a 3-point circle, and a centre-point arc (centre, start,
  end), beside the centre-and-rim circle and the 3-point arc.
- The sketch ribbon has a Modify group — fillet, trim, offset, mirror,
  pattern — apart from the tools that draw.

### Changed

- New objects are added at 500 mm, a cube's edge.

### Fixed

- In the material preview, a sun's shadow fell as a hard straight band
  across lit faces when the DirectX shader compiler was installed.
- Changing a trim's numbers in the last-operation panel broke the line
  apart; it no longer offers them.
- A 3-point arc in a drawing away from the origin came out on the wrong
  circle.

## [0.5.0] - 2026-10-27

### Added

- A 2D drafting mode, the first part of it: drawings of exact lines,
  circles, arcs, ellipses, polylines and splines, held by constraints
  (coincident, horizontal, vertical, parallel, perpendicular, tangent,
  equal, concentric, on a curve, symmetric, midpoint, fixed) and by
  dimensions that drive the drawing or, switched to driven, only measure
  it, shown in brackets. Every sketch tool draws in one — line, rectangle,
  circle, arc, spline, polygon, slot, point, text, trim (showing the piece
  first), offset, fillet, mirror, pattern — and what is drawn from a point
  already there is joined to it. A drawing's closed regions extrude and
  revolve, and its dimensions bind to parameters. Its panel lists its
  dimensions and constraints. The connector reads one with `get_drawing`
  and draws with the `draft.*` operators.
- F2 goes between 2D and 3D: into the selected drawing (or the scene's
  first, or a new one) and back out. In 2D the view stays square to the
  drawing; what would turn it pans it.
- A welcome card over the empty document at the first start: what Kreate
  does, in four lines each saying how to begin — modelling, designing a
  part, shading and rendering, working with an assistant — and a button
  that opens a sample scene. Closed once, it stays closed; Help ▸ Welcome
  brings it back.
- The Material tab shows the slot's material on a ball under the material
  preview's light, and pointing at a physical material in its menu shows
  that one — what a part would be made of, before choosing it and without
  switching the view.
- Physical materials have a finish: wood grain with its rings, marble
  veins, granite speckle, concrete blotches and pores, leather grain, a
  brushed hairline on steel and titanium, a cast surface on iron and MDF,
  a moulded texture on plastics and rubber, frost on frosted glass, and a
  satin unevenness on the other metals. Laid out in metres, so a grain is
  the same few millimetres on a cup and on a table.
- A sketch's open profile revolves into a solid about the sketch's own
  horizontal or vertical axis, as well as about one of its lines.
- X-ray selection in edit mode reaches every vertex, edge and face behind
  the front ones, not only those a pixel happened to show.

### Changed

- New sketches are drawings, and a file's sketches open as drawings: the
  same objects, building the same solids, their revolve axes and the
  parameters bound to their dimensions carried across. The file format is
  1.5; Kreate 0.3 keeps a drawing in a file it saves but does not show it.
- Rename is Ctrl+F2 (or a double-click in the outliner); F2 is the 2D/3D
  switch.
- The zip reader is `zip` 9: three advisories on 6's extraction, one on
  permissions kept through symbolic links, no longer apply. File dialogs
  are `rfd` 0.17, which drops the unmaintained D-Bus crates 0.15 carried.
- CI: Linux runs the renderer's tests on Mesa's lavapipe, which draws what
  a GPU draws; Windows, whose runner has only WARP, no longer runs them —
  WARP draws no shadows and traces nothing, and the job had been red on
  that for every run on record.

### Fixed

- Pushing a box's end or middle band in to make a notch left a spike on
  the face beside it in the released program (not in a development build).
- A damaged file no longer takes the program down with it. Every reader
  is now tested against thousands of broken copies of a sound file — bits
  flipped, cut short, numbers swapped for impossible ones — and what that
  found is fixed: a PLY naming more faces than there are atoms made that
  many empty faces until the system killed Kreate; a vertex at infinity
  overflowed the welder; counts and offsets at the end of the integers
  overflowed the USD, FBX and COLLADA readers; and the glTF library
  asserts on a file whose accessors disagree, which is now an error.
- Updating on macOS left Kreate.app's seal broken and its version the old
  one; the bundle is now signed again and its Info.plist set, after the
  update and again once the files put aside are deleted.
- The status bar's "update downloaded" message is translated.
- The font list no longer offers the faces macOS keeps for its own
  interface (".SF NS", ".ADT Slab Numeric Light"), which no font menu
  shows and some of which hold numerals only.
- The fonts — the two bundled and the computer's — are their own crate,
  `kreate-fonts`, read by the mesh kernel and by the font picker; the
  interface had been reaching into the mesh kernel for them, which the
  architecture tests forbid and which CI had never reached to say so.

## [0.3.1] - 2026-10-22

### Added

- A robot read from a URDF can be posed with an armature: Object ▸ Parent ▸
  Make Armature from Robot (or Make Armature in the Robot panel) puts a bone
  at every joint that moves, standing on the joint's axis and held to its
  limits, with an effector and an IK target at the end of each arm. Turn the
  bones in pose mode, or switch the IK on and drag the target, and the robot
  follows; key the bones and it plays, and writes to glTF moving. The Robot
  panel's sliders and the bones stay in step either way, mimic joints
  included, and the URDF written out is the robot as before.
- IK honours a bone's Limit Rotation: a bone held to turning about its own Z
  turns only that way, within its range, while the chain reaches.
- A Limit Location bone constraint, for a slider's travel.
- Objects can hang from a bone (Ctrl+P ▸ Bone, Blender's Bone parent): they
  move with it rigidly, as they are, and keep doing so through saving, undo,
  copy and paste, and glTF export.
- Reading a large file shows what it is doing: a card over the viewport with
  the stage, how far through it, how long it has taken, and Cancel. Opening a
  scene file no longer freezes the window while it reads.

- STEP files (`.step`, `.stp`) open and import: solids and surfaces from any
  CAD program — planes, cylinders, cones, spheres, tori and splines — cut
  into triangles that follow the true shape, watertight where the part is.
  An assembly comes in as its parts, each placed where the assembly puts it
  and shared between its copies, with the file's colours as materials and
  its own unit (millimetres, inches) honoured. STEP export was already there.

- An Assets editor: models, materials and HDRIs from your own folders or
  from Poly Haven (CC0), searchable, with pictures. A model is added to the
  scene, a material is made of its maps and put on the active object, an
  HDRI lights the world. Downloads are kept in the cache for next time.
- FBX characters come in rigged and moving: a skin's bones and weights
  become an armature, and each take — Mixamo's dance, a walk — an action,
  the first playing and the rest as muted strips. Meshes sharing one
  skeleton share one armature, and the bones nothing is weighted to (a
  fingertip, an eye) are bones too.
- The connector's asset tools see and place: `search_assets` can return the
  first six's pictures, to choose by looking, and searches no longer hold
  up the window; `add_asset` takes where a model's base goes and how tall
  it should be, and with `wait` answers once it has landed with what was
  added, where and how big.
- The connector teaches its ways of working: its instructions now say when
  to reach for assets, AI generation, the sculpting loop (compare, shape,
  measure again), the rigging loop and the timeline; and it offers them as
  prompts — rig a character, sculpt to a reference, dress a scene from
  assets, make a model — for a client to start from.
- The connector's `check_proportions` measures a standing figure against a
  realistic adult — heads tall, leg length, arm span, chest and hip width —
  each with the usual range and whether it is below, within or above.
- The connector's `compare_silhouette` sets the model's outline from a side
  against a reference picture's — concept art, a photo — at one height and
  where they overlap most, and says how much they agree, their proportions,
  where the model has too much or too little, and shows it in red and blue.
- Detail from a picture: `sculpt.displace_image` raises and lowers the
  surface by a height map, through its UVs or projected from three sides,
  so many millimetres, round one place or all over; and the connector's
  `generate_height_map` draws one — skin, scales, bark — with AI, made
  level and seamless by Kreate.
- Sculpting by number: `sculpt.deform_region` pushes, swells, moves,
  scales, flattens or smooths a ball- or egg-shaped region by so many
  millimetres, fading to its rim, mirrored across X if asked and held by the
  mask; `sculpt.crease_path` carves a groove or raises a ridge along a path
  of points. What an assistant sculpts with.
- The connector's `analyze_mesh` reads a mesh as a sculptor would — holes,
  broken surface, slivers, bumpy places, and where its halves differ —
  each with where it is, so an assistant knows where to work next.
- `object.add_humanoid_rig(fingers=True)` adds a thumb and four fingers a
  hand, three bones each, spread across the hand as measured. Off by
  default: on a Mixamo hand the template's fingers sit between the real
  ones and tear the middle finger's first joint, so it suits simple open
  hands, and `check_rig` says when it does not.
- Automatic weights can look before they warm: with `visibility`, a vertex
  takes heat only from bones it can see, not through skin — so a body's
  side stays off an arm hanging beside it. The humanoid rig turns it on when
  the arms hang down; held out, a figure tears less without it.
- Binding With Automatic Weights spreads each bone's weight by heat along
  the surface, as Blender does, rather than by distance through the air: a
  thigh no longer pulls on the other leg, nor an upper arm on the ribs. On a
  Mixamo body the edges a 45° bend tore went from hundreds to a handful.
  The old weights by distance stay, as `weights="envelope"`.
- `object.add_humanoid_rig` fits a standard skeleton — hips to head, and
  shoulder, arm, hand, thigh, shin and foot a side, `.L` and `.R` — to the
  selected figure standing up Z, arms out or down, measuring its height, its
  legs, its reach and its feet, and binds it in the same step. Object ▸
  Parent ▸ Add Humanoid Rig.
- Symmetry for rigs: `armature.symmetrize` copies every left bone (`.L`,
  `_l`, `Left…`) to the right across X, parents and roll mirrored, and
  `object.vertex_weights_mirror` copies one half's weights to the other, a
  left bone's to the right one's — half a character rigged, the other half
  made from it.
- The connector's `check_rig` bends every bone of a rig in turn and
  measures the skin: which bones tear it and where, which pinch, which move
  nothing, and which vertices no bone holds — so an assistant can fix the
  worst and check again. A 67-bone character takes a tenth of a second.
- Vertex weights set exactly — `object.vertex_weights_set`, by vertex
  numbers, by a box, or the selection; replace, add or subtract; alone, so
  those vertices leave every other bone — and smoothed along the edges with
  `object.vertex_weights_smooth`. What an assistant rigging a model needs
  where a brush is guesswork.
- Assets ▸ Made by AI makes a model from words or a picture, on Hugging
  Face's free GPUs: words become a picture with Z-Image Turbo, the picture a
  model with TRELLIS, and the model lands in the scene and stays in the list
  to add again. A free Hugging Face token, kept in the settings folder,
  raises how much GPU time Hugging Face lends. The connector has it too:
  `generate_model`.
- Help ▸ Connect to AI Apps adds Kreate's tools to Claude Desktop, Claude
  Code, Cursor, VS Code, the Gemini CLI or Codex in one click — their other
  settings kept, a copy of the file as it was left beside it, a file that
  does not parse left alone — and shows which are already connected.
- The connector's capture takes `views` — front, back, left, right, top,
  bottom or the user's — and `only`, some objects alone, framed; and
  `get_context` says in a breath what is selected (and how many vertices,
  edges and faces in edit mode), where the cursor is and where the view
  looks from: what "this" and "here" mean to an assistant.
- The connector has a clock: `timeline` reads the frame, the range and
  every animated object with its takes, moves to a frame, plays or stops,
  and switches a take on or off with its timing kept — so an assistant can
  look at a pose at frame 30, or play the walk instead of the run.
- Under each answer in the chat panel, what it did — how many steps, how
  many objects added and removed — and a button that undoes all of it at
  once, as long as you have not changed the document since.
- Your own model files have pictures in the Assets editor: each is read and
  drawn once, from the front right and a little above, and the picture kept
  for next time.
- Objaverse in the Assets editor: Sketchfab's Creative Commons models —
  people, characters, creatures, props — found with Sketchfab's search and
  fetched from the Objaverse dataset on Hugging Face, with no account.
  Only licences that allow changing and selling are listed; a CC
  Attribution model says the credit it asks for. Poly Pizza, which needs a
  key, moves after it.
- Poly Pizza in the Assets editor: thousands of low-poly models, many of
  them animated characters, CC0 or CC-BY. Enter searches it; "Animated
  only" lists what moves. It wants a free API key of your own, pasted into
  the panel once and kept in Kreate's settings folder. A CC-BY model says
  the credit it asks for when it is added.
- Tiles show "▶ Animated" for a model that moves — Poly Pizza's, and your
  own glTF and FBX files — and "CC-BY" where a credit is owed.
- ambientCG in the Assets editor: its two thousand CC0 materials and its
  HDRIs, beside Poly Haven's.
- Compressed OpenEXR images open — as a world's light, a texture or an
  asset — and a folder's HDR and EXR files show their pictures in the
  Assets editor.
- Link a `.kreate` from the Assets editor rather than copy it: its objects
  are read-only here and read again from the file each time the document
  opens, so fixing a prop in its library fixes it in every scene.
- An Emission Map on a material: a picture the glow is multiplied by — a
  screen, a lit window. glTF's emissive texture imports and exports as one.
- FBX cameras (lens and film back) and lights (point, sun, spot) are
  imported; FBX gives lights no unit, so the brightness taken is noted.
- The AI chat can find and add assets: `search_assets` looks through
  Poly Haven, ambientCG or your folders, and `add_asset` brings one in.
- A saved document reopens seen from where it was looked at when saved:
  the view's angle, distance, lens and projection go in the file.
- Cut-out materials: a surface is cut away where its base colour image is
  clear, below the material's Alpha Clip — leaves, labels, grilles — in the
  studio view, the rendered view and the path-traced render. glTF's `MASK`
  imports as one and exports as one; `BLEND` (a clock's front, a lamp's
  shade) imports as glass.
- A cut-out casts the shadow of what is left of it — a leaf's, not its
  card's — in the rendered view and the path-traced render.

### Changed

- Updates now come from the releases of github.com/MinaryHub/Kreate,
  where the source is too, instead of a separate releases-only repository.
- A new look, "Graphite Workshop": the chrome is three graphite steps, darker
  than the viewport, so the model is the brightest thing on screen; orange
  marks only what is selected or active. Numbers are set in IBM Plex Mono
  (bundled, SIL Open Font License) so columns of values line up; rows and
  fields are 24 px. The workspaces are one segmented group, the mode is named
  in its own quiet tint in the viewport header and the status bar, the status
  bar's shortcuts sit on key caps, and the outliner marks the active object
  with an accent edge.

- A new document is empty: no cube, no lamp, no camera. The world is still
  there, so what is added is lit in the rendered view.
- An import frames what arrived, so a part a few centimetres across is not a
  dot on the grid.

- Animated glTF characters from Sketchfab (and so Objaverse) move as they
  should. Their skins hang under nodes scaled to a hundredth or a fifth,
  which glTF does not count and Kreate did — the body walked off from its
  bones, or stood still beside them; joints scaled as they were bound grew
  their children; and a mesh hung from a joint (a robot's plate, a
  skeleton's bone, a sword in a hand) stayed behind. Each now matches what
  glTF says, frame by frame. A rig whose matrices are in centimetres under
  joints scaled to metres stands its bones at the body's size, not forty
  times it; a node scaled to nothing (a particle before it appears) no
  longer turns everything to NaN; and files using the older
  specular-glossiness, unlit or texture-transform extensions open.
- Tests keep to a temporary folder: a test that saved, failed or remembered
  a recent file no longer writes into your settings, caches or autosaves,
  where a hundred stale test sessions had piled up as recovery offers.
- New, Open and a dropped document ask Save, Don't Save or Cancel when the
  open one has unsaved changes; Save saves first (asking where, if it has
  never been saved) and a save dialog closed leaves you where you were.
- The first save of a document opens in the folder you last kept one in,
  or Documents, titled to say you are choosing the folder and the name.
- `B` during a move picks the snap base, as in Blender: the selection holds
  still, the pointer finds a vertex, edge or face of what is moving, a
  click takes it, and from then on that point lands on whatever the
  pointer snaps to — this corner onto that one. Rotate and scale keep `B`
  as the snapping toggle.
- A glTF character with several takes — idle, walk, run — keeps them all.
  The first plays; each other is a muted strip on the rig, to switch on.
  They were read as one, the last take over the rest.
- Hiding an object in the outliner hides its children with it. Each child
  keeps its own eye, drawn faint while its parent is hidden, and comes back
  when the parent does.
- An imported model or asset lands beside what is already there instead of
  inside it. Every asset is made at the origin, so a small one added after
  a large one was hidden inside it — in the outliner and nowhere to be seen.
- Pictures show in the Flat view and not the Studio one. Studio is lit to
  read shape and shows each material's colour; Flat shows its texture. A
  cut-out leaf is still cut in both.
- Importing a model — File ▸ Import, a dropped file, an asset — reads it in
  the background, so a large one no longer stops the window, and records
  the step as the file's path rather than the whole model: undo history
  and autosaves stay small.

### Fixed

- Walk navigation went smoothly only while the keyboard repeated, and drifted
  back to where it started: the camera's smoothing pulled it to its old
  target every frame. It now walks every frame, at a pace set by how far off
  the view is looking.
- In the wireframe shading mode, dense meshes faded away as the view drew
  back — their wires are all there is of them, and now they stay.

- Cameras and lights from glTF files look and shine where the file says:
  each was tipped a quarter turn, a level camera looking at the floor and a
  sun shining sideways. Written out again, they stay the right way round.
- A `.gltf` whose buffers and textures are files beside it opens and
  imports; it needed everything embedded. References that leave the file's
  folder are refused.
- glTF import no longer reports that every texture went unread.
- Textures are the right way up. V runs up the picture, as in Blender and
  OBJ; every image was drawn upside down, which on a model whose texture
  holds all its parts — most from Poly Haven — put the wrong part on every
  face. In the studio view as well as the rendered one.

## [0.3.0] - 2026-10-09

### Added

- Import FBX (binary and ASCII: meshes, hierarchy, materials and diffuse
  textures), 3MF (including slicer packages that keep each object in its own
  part), PLY (text and binary) and OFF, beside glTF, OBJ and STL.
- File ▸ Import adds a scene file to the open document as one undo step;
  Open still replaces it. The AI connector gains `import_file` to match.
- Sculpting: ten more brushes (Clay Strips, Crease, Flatten, Scrape, Fill,
  Pinch, Layer, Snake Hook, Mask, Face Set); a mask that every brush respects;
  face sets that can be hidden, isolated and shown again; falloff shapes,
  spacing, a stabiliser, front-faces-only, auto-smooth, Y/Z and radial
  symmetry, alpha stamps and pen pressure; Voxel Remesh (Ctrl+R) and dynamic
  topology.
- Shader nodes: Noise, Voronoi, Checker and Wave textures (bands or rings,
  for wood and marble). They read the surface's position in its object, so
  they need no UV unwrap and move with the object.
- Image Texture node: Box (triplanar) projection, which lays an image on
  from the object's three axes with a blend between them — a tiling texture
  on a mesh with no UVs, without stretching.
- Bump node: turns a height — a noise, a wave, an image's channel — into a
  tilt of the surface, and can sit on top of a normal map.
- Color Ramp node (up to eight stops; linear, constant or eased), and
  Texture Coordinate and Mapping nodes: a texture can be read by UV, by the
  object's position or its normal, and moved, turned and scaled.
- The path-traced render runs each material's node graph — the same code
  the viewport draws with — so procedural textures, projected images, normal
  maps and bumps appear in the final render, not only in the viewport.
- The path-traced render shows each face's own material on an object whose
  faces wear several; it used the first slot's for the whole object.
- Rigid bodies: a gravity factor of their own (Physics tab), so one body can
  float, fall slowly or rise while the rest of the scene falls.
- Bevel: with an even number of segments, the corner where three bevelled
  edges meet is filled with quads rather than a fan of triangles.

### Fixed

- The Physics tab changes the active object only. It used to apply all of its
  settings to every selected object, so adjusting it with a rigid body
  selected beside an object without one turned the rigid body off.
- Bake to Keyframes says on hover that it turns the baked rigid bodies into
  keys and stops them being rigid bodies.
- Orthographic view (Numpad 5) and the viewport lens stay as set; both went
  straight back on the next frame.
- The camera view (Numpad 0) follows its camera as it moves or plays an
  animation, and lets go when you move the view yourself.
- Cmd+V pastes a picture or files into the AI chat on a Mac.
- A sculpt stroke after changing the mask, hidden parts or face sets, with
  nothing else changed, used the old ones.

## [0.2.0] - 2026-10-09

### Added

- Physics: rigid bodies that fall, collide and stack; cloth that drapes and
  can be pinned by a vertex group; soft bodies that wobble back to shape;
  particles; and hair, still or swinging. Set it up in the Physics tab or
  Object ▸ Physics, press Bake, and play the timeline. Rigid bodies can be
  baked to keyframes.
- In sculpt, weight paint and texture paint, F resizes the brush and Shift+F
  sets its strength by moving the pointer.
- Outliner search: find an object by name.
- Numpad 0 goes through the cameras when one is already the view.
- Design tools: a scene length unit, measuring and dimensions, exact
  coordinates, a work plane, mass and volume, a mesh check, a section view,
  3MF, STEP and drawing (DXF/SVG) export, a parts list, sketches with
  constraints, and aligning one part's face to another's.
- The Claude panel takes attached files and pasted images.
- Updates itself: at start Kreate looks for a newer release on GitHub,
  downloads it in the background, and uses it the next time it starts.
  `KREATE_NO_UPDATE=1` turns this off.
- Help ▸ Contact: write to the developers from inside Kreate. The message goes
  through a relay, so neither the address it reaches nor any key is in the
  application.
- Help ▸ About Kreate, with the version and the commit it was built from.
- A Claude panel: a chat with Claude Code that edits the open document through
  its operators, one undo step per edit. Shows the account it is signed in as
  and signs in from the panel.
- Script lines can switch mode (`object.mode_set`) and read an image file
  (`image.open`); each line reports the objects, materials and images it made.
- Shapes for scripts: `object.add_lathe` (a turned profile), `object.add_sweep`
  (a profile along a path), `mesh.bevel` and the bevel modifier with rounded
  segments, partial creases (`mesh.crease`) honoured by subdivision.
- `mesh.select_where` (by box, direction or material), `object.set_dimensions`,
  `object.shade_smooth`, `object.place_on`, `object.align`, `material.rename`,
  `data.purge`, and `image.generate` for tiling noise, voronoi, wood, marble,
  checker and brick textures.
- For the Claude connector: `get_mesh`, `check_overlaps` on real surfaces,
  `render_image` to a file through a camera, and a camera view for
  `capture_viewport`.

### Changed

- Sculpting keeps up with the pointer: a stroke is worked once a frame, and
  starting one no longer pauses on a dense mesh.
- Flat and studio shading show each face's material colour.
- A `set_*` line that leaves a parameter out keeps its current value instead of
  resetting it to the default.
- New objects never take a name in use: a second `Cube` is `Cube.001`.
- `get_scene` reports colours in sRGB, as the operators take them, and gives
  uids, dimensions, bounds, images and the view's exposure.

### Fixed

- The outliner's scroll bar no longer covers the visibility eyes.
- A duplicate keeps its materials.
- A viewport capture taken while the window was hidden came back empty.
- `material.link` works on an object with no material slots yet.

## [0.1.0]

The first version: the editor, its operators, the renderer, files and the
Claude connector, before releases were numbered.

[Unreleased]: https://github.com/MinaryHub/Kreate/compare/v0.37.0...HEAD
[0.37.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.37.0
[0.36.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.36.0
[0.35.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.35.1
[0.35.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.35.0
[0.34.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.34.0
[0.33.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.33.1
[0.33.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.33.0
[0.32.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.32.0
[0.31.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.31.1
[0.31.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.31.0
[0.30.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.30.0
[0.29.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.29.2
[0.29.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.29.1
[0.29.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.29.0
[0.28.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.28.0
[0.27.4]: https://github.com/MinaryHub/Kreate/releases/tag/v0.27.4
[0.27.3]: https://github.com/MinaryHub/Kreate/releases/tag/v0.27.3
[0.27.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.27.2
[0.27.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.27.1
[0.27.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.27.0
[0.26.10]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.10
[0.26.9]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.9
[0.26.8]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.8
[0.26.7]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.7
[0.26.6]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.6
[0.26.5]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.5
[0.26.4]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.4
[0.26.3]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.3
[0.26.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.2
[0.26.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.1
[0.26.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.26.0
[0.25.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.25.2
[0.25.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.25.1
[0.25.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.25.0
[0.24.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.24.0
[0.23.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.23.0
[0.22.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.22.0
[0.21.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.21.1
[0.21.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.21.0
[0.20.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.20.2
[0.20.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.20.1
[0.20.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.20.0
[0.19.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.19.1
[0.19.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.19.0
[0.18.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.18.0
[0.17.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.17.0
[0.16.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.16.0
[0.15.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.15.1
[0.15.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.15.0
[0.14.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.14.0
[0.13.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.13.0
[0.12.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.12.0
[0.11.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.11.0
[0.10.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.10.0
[0.9.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.9.0
[0.8.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.8.0
[0.7.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.7.1
[0.7.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.7.0
[0.5.3]: https://github.com/MinaryHub/Kreate/releases/tag/v0.5.3
[0.5.2]: https://github.com/MinaryHub/Kreate/releases/tag/v0.5.2
[0.5.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.5.1
[0.5.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.5.0
[0.3.1]: https://github.com/MinaryHub/Kreate/releases/tag/v0.3.1
[0.3.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.3.0
[0.2.0]: https://github.com/MinaryHub/Kreate/releases/tag/v0.2.0
[0.1.0]: https://github.com/MinaryHub/Kreate/commits/main
