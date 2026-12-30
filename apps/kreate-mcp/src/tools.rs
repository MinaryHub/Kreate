//! The tools, as an assistant is told of them.
//!
//! A description is read before every choice, so it says what the tool gives
//! and when it is the one to use. How a kind of work is done is in the guide,
//! and what the operators take is asked for by name.

use serde_json::{json, Value};

/// Those that nearly every task uses. A client that looks its tools up when
/// they are wanted has these at hand from the start.
const ALWAYS: [&str; 5] = [
    "get_scene",
    "list_operators",
    "run_script",
    "capture_viewport",
    "guide",
];

/// Every tool, with the schema of its arguments. What the schema names is what
/// reaches Kreate, and nothing else.
pub fn tools() -> Value {
    let mut tools = json!([
        {
            "name": "get_scene",
            "description": "What is in the open document: the unit to speak to the user in (display_length); every object with its place, size, materials and what else it has - its modifiers, a body's features in order, a light's or a camera's settings, a rig's bones, keys, drivers, physics - by the names a script sets them with; the materials, images and world; the file, the frame, the mode and what is selected.\n\nWhat goes without saying is left out: a thing is visible, not turned, of scale 1 and has no parent unless it says so, and a setting not told is as it comes. location is from the parent, dimensions and bounds are in the world, all in metres; rotation_degrees is what rotation= takes, as 45deg.\n\nPast 120 objects each is one short row: objects=[\"Chair*\", \"Lamp\"], prefix= or selected=true give some of them in full.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "Only these, by name; * stands for any letters: \"Leg*\"." },
                    "prefix": { "type": "string", "description": "Only those whose name starts so." },
                    "selected": { "type": "boolean", "description": "Only what is selected." },
                    "limit": { "type": "integer", "minimum": 1, "description": "At most this many objects." },
                    "compact": { "type": "boolean", "description": "true: a short row for each; false: every field of each, with nothing left out." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "list_operators",
            "description": "The exact calls run_script takes. Ask before using an operator for the first time: names and parameters are not Blender's.\n\nsearch=\"round edges\" finds them by words, in English or Korean: the best few in full, more as one call each. filter=\"object.add_\" lists a family; a whole id, filter=\"object.add_sweep\", gives that one in full with what it does; neither gives every id there is.\n\nIn a call, a|b|c are the choices, the first one what it is when left out; =0.5 is what it is when left out; a parameter without a value keeps what the thing has now.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "search": { "type": "string", "description": "What it is to do, in a few words: \"round edges\", \"make a hole\", \"구멍\"." },
                    "filter": { "type": "string", "description": "What the id contains, or all of it: \"mesh.\", \"object.add_\", \"feature.extrude\"." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "run_script",
            "description": "Does the work: runs a script of operator calls, kreate.ops.<id>(name=value, ...), each a step the user can undo. The language is a small Python: names, for, while, if, def, lists, comprehensions, f-strings, math, random, print; no classes, files or try. Put a whole step of the work into one script.\n\nH = 74cm\ndef leg(x, y):\n    return kreate.ops.object.add_primitive(shape=\"cylinder\", name=\"Leg\", dimensions=(4cm, 4cm, H), location=(x, y, 0), on_floor=True, material=\"steel\")\ntop = kreate.ops.object.add_primitive(name=\"Top\", dimensions=(1.4, 70cm, 3cm), location=(0, 0, H), on_floor=True, material=\"oak\")\nlegs = [leg(x, y) for x in (-64cm, 64cm) for y in (-29cm, 29cm)]\nkreate.ops.object.modifier_add(object=top, kind=\"bevel\", width=4mm, segments=3)\n\n- Numbers are metres and radians, or carry a unit: 20mm, 0.5in, 45deg.\n- A line is worth the name of what it made. On any line object=\"Top\" or objects=[\"Leg*\"] says what it acts on.\n- A line that makes an object also takes name, location, rotation, scale, dimensions, material (the document's, or the library's: oak, steel, glass_clear, ...), parent, look_at, collection.\n- bbox(\"Top\").max.z, size(), center(), pos(), exists(), objects(\"Leg*\") ask about the scene as it is by then.\n\nThe whole script is looked over first, and every mistake in it is told before anything is done. The answer is what changed, and only those lines that have something to say. After a mistake send fix instead of the script. More: guide(\"script\").",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": { "type": "string", "description": "The script. Not with fix." },
                    "fix": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "line": { "type": "integer", "minimum": 1 },
                                "text": { "type": "string", "description": "What stands there instead: a line, several, or nothing." }
                            },
                            "required": ["line", "text"]
                        },
                        "description": "Mends the last script instead of sending it again: these lines are put in, what had run of it is undone, and it runs from its start."
                    },
                    "look": { "type": "array", "items": { "type": "string" }, "description": "Pictures in the same answer, once it has run: user, front, back, left, right, top, bottom, camera, or a camera's name." },
                    "only": { "type": "array", "items": { "type": "string" }, "description": "With look: show only these objects, large. * stands for any letters." },
                    "frames": { "type": "array", "items": { "type": "number" }, "description": "With look: at these frames of the animation." },
                    "size": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "With look: a picture's longer side in pixels." },
                    "atomic": { "type": "boolean", "description": "If a line fails, undo the lines before it too." },
                    "dry_run": { "type": "boolean", "description": "Run it, say what would change, and undo it all." }
                }
            }
        },
        {
            "name": "capture_viewport",
            "description": "Pictures of the scene as it is now, to judge a shape or a composition by; run_script's look gives the same after a script without another call. views: user is what the user sees; front, right, top and the others are square on, framed on what shows; camera is the shot through the scene's camera. Several at once are cheaper than one after another, and only=[\"Chair*\"] shows a part of the scene large. frames=[1, 24, 48] looks at an animation. The user's own view stays as it is.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "views": { "type": "array", "items": { "type": "string" }, "description": "user (when left out), front, back, left, right, top, bottom, camera, or a camera's name." },
                    "only": { "type": "array", "items": { "type": "string" }, "description": "Show only these objects. * stands for any letters: \"Leg*\"." },
                    "frames": { "type": "array", "items": { "type": "number" }, "description": "At each of these frames, not the one shown now." },
                    "size": { "type": "integer", "minimum": 64, "maximum": 4096, "description": "A picture's longer side in pixels: 1024 for one and 768 for several when left out. Smaller costs less to look at." },
                    "camera": { "type": ["boolean", "string"], "description": "true, or a camera's name: the same as views=[\"camera\"]." },
                    "path": { "type": "string", "description": "Also write the PNG here, in full size: an absolute path." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "guide",
            "description": "How a kind of work is done well in Kreate, with scripts that run as they stand. Read the topic before the first script of its kind; it saves more calls than it costs. Topics: script (the language), modelling (furniture, products, props), cad (parts to measure, drawings, features), architecture (rooms, walls, openings, stairs), materials (library, textures, UVs), lighting (lamps, sun, camera, rendering), sculpting (creatures, cloth, rocks), rigging (bones, posing, weights), animation (keys, drivers, physics), motion (people who move and speak: words, motion capture, a voice), hair (a person's, fur, wind), robots (joints, motors, simulators), assets (free models, AI models, files).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "description": "One, or several: \"cad\", \"rigging, animation\"." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_context",
            "description": "What the user is at, in a few words: the mode, the active and the selected objects (in edit mode, how many vertices, edges and faces), the 3D cursor, where the view looks from, the shading, the frame and the last thing done. Ask first when they say \"this\", \"here\" or \"the selected one\".",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "render_image",
            "description": "Renders the finished, path-traced picture through a scene camera to a file, and answers with a small copy to check it by. .png, or .exr with all of the light. 128 samples are clean; 32 do for a trial. It stops at time_limit with what it has (finished=false). With no lamp and no sky picture the studio of the environment tool lights the scene. To check the framing, look=[\"camera\"] is quicker.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The file to write: an absolute path." },
                    "camera": { "type": "string", "description": "A camera's name. Left out: the scene's." },
                    "width": { "type": "integer", "minimum": 16, "maximum": 8192, "default": 1920 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 8192, "default": 1080 },
                    "samples": { "type": "integer", "minimum": 1, "maximum": 512, "default": 128 },
                    "time_limit": { "type": "integer", "minimum": 1, "maximum": 110, "default": 110, "description": "In seconds." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "undo",
            "description": "Undoes the last steps, as Ctrl+Z does. A script is as many steps as it had lines that changed something; get_history shows them.",
            "inputSchema": {
                "type": "object",
                "properties": { "steps": { "type": "integer", "minimum": 1, "default": 1 } }
            }
        },
        {
            "name": "redo",
            "description": "Does again what was undone.",
            "inputSchema": {
                "type": "object",
                "properties": { "steps": { "type": "integer", "minimum": 1, "default": 1 } }
            }
        },
        {
            "name": "get_history",
            "description": "The document's steps, numbered, as the script lines they were, the latest last, and those undone that wait to be redone: what was done, and how far to undo.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "default": 20, "description": "How many of the latest." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_mesh",
            "description": "The vertices of a mesh object, each its index and position, and with faces=true its faces: index, vertices, normal and centre. Of a posed body, or one with shape keys on, position is where it is seen, for sculpt lines, and rest where mesh lines find it. mesh.select_set takes the indices; but mesh.select_where (by direction and box) and mesh.select_named (top, front, largest, sharp, ...) mostly do without them. selected=true gives what is selected in edit mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object": { "type": "string", "description": "Its name. Left out: the active one." },
                    "space": { "type": "string", "enum": ["world", "local"], "default": "world" },
                    "faces": { "type": "boolean", "default": false },
                    "selected": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "default": 400, "description": "At most this many; the answer says how many more there are." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "measure",
            "description": "Of one or two mesh objects, in the world: volume, mass, surface area, centre of mass, bounds and size. Of two also how far apart their surfaces are (0 when they touch or overlap) and the gap between their boxes along each axis: a clearance, a wall's thickness, what a part weighs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "objects": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 2, "description": "Their names. Left out: what is selected." },
                    "density": { "type": "number", "minimum": 0, "description": "kg/m3 for the mass, instead of the scene's: PLA 1240, aluminium 2700, steel 7850." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "check_overlaps",
            "description": "Which visible meshes run into each other, by their surfaces: those that cross, with the volume they share in cubic metres and how deep, those that are wholly inside another, and apart from these those that only touch. A thing and what hangs from it are not compared. In a big scene name some of them; unchecked_pairs says what there was no time for.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "Only among these." },
                    "selected": { "type": "boolean", "description": "Only among what is selected." },
                    "tolerance": { "type": "number", "minimum": 0, "default": 0.001, "description": "Metres of overlap not worth telling." },
                    "exact": { "type": "boolean", "default": true, "description": "false compares boxes only: quicker and cruder." },
                    "time_limit": { "type": "integer", "minimum": 1, "maximum": 110, "default": 60, "description": "In seconds." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_drawing",
            "description": "A 2D drawing: its plane in the world; its entities by id, with their exact geometry in metres on the plane; its constraints and dimensions, written as draft.constrain and draft.dimension take them; how many ways each piece can still move (0 is held fast); and the regions it closes, each with a seed point for feature.extrude.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object": { "type": "string", "description": "Its name. Left out: the active drawing." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_sheet",
            "description": "A drawing sheet as it comes out on paper: a picture of it, and what is on it - its views and what is written there - by the numbers sheet.set, sheet.move and sheet.remove take, with where each is in millimetres from the paper's lower left corner. sheet.new makes one, sheet.add_view and sheet.add_size put things on it: guide(\"drawings\"). Look at it after changing it: words must not lie over lines or over one another.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sheet": { "type": "string", "description": "Its name or its drawing number. Left out: the last one made." },
                    "view": { "type": "integer", "minimum": 0, "description": "A picture of this view alone, by its number, larger." },
                    "size": { "type": "integer", "minimum": 256, "maximum": 4096, "default": 1600, "description": "The picture's longer side, in pixels." },
                    "picture": { "type": "boolean", "default": true, "description": "false leaves the picture out." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "get_sketch",
            "description": "A sketch of an older file (new ones are drawings: get_drawing): its plane, points, lines, constraints and closed regions, by the indices sketch.move, sketch.delete, sketch.constrain and sketch.constraint_remove take.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object": { "type": "string", "description": "Its name. Left out: the active sketch." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "timeline",
            "description": "The clock, and what moves: the frame, the range, frames a second, and each animated object with the first and the last of its keys and its NLA strips, and the sounds on it. frame= goes to a frame, play= starts or stops; object=, strip= and mute= switch one of its takes off or on. To see an animation, capture_viewport(frames=[...]).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "frame": { "type": "number", "description": "Go to this frame." },
                    "play": { "type": "boolean" },
                    "object": { "type": "string", "description": "Whose strip to switch." },
                    "strip": { "type": "integer", "minimum": 0, "description": "Which, by its index." },
                    "mute": { "type": "boolean", "description": "true switches it off." }
                }
            }
        },
        {
            "name": "analyze_mesh",
            "description": "What is wrong with a mesh, and where in the world: holes, edges with more than two faces, faces without area, slivers, places that stick out of the surface round them, and for a mesh about X = 0 how far the two sides differ. For sculpted and generated meshes, before and after smoothing.",
            "inputSchema": {
                "type": "object",
                "properties": { "object": { "type": "string", "description": "Its name. Left out: the active one." } }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "check_proportions",
            "description": "A standing figure's proportions against a real adult's: how many heads tall, the legs' share, the span of the arms, chest and hips, each with the usual range and whether it is under, in or over it.",
            "inputSchema": {
                "type": "object",
                "properties": { "objects": { "type": "array", "items": { "type": "string" }, "description": "Only these. Left out: every visible mesh." } }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "compare_silhouette",
            "description": "The model's outline from one side against a picture's (concept art, a photo: one figure on a plain ground), both brought to the same height: how far they agree, 0 to 1, where they differ most, in the world and by how much, and a picture of the two, what the model has too much in red and too little in blue. Ask again after each change.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reference": { "type": "string", "description": "The picture: an absolute path (PNG, JPEG, WebP)." },
                    "view": { "type": "string", "enum": ["front", "back", "left", "right", "side", "top"], "description": "Which side it shows. Left out: front." },
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "Only these. Left out: every visible mesh." }
                },
                "required": ["reference"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "check_rig",
            "description": "Bends every bone of a rig in turn and measures the skin, changing nothing: the bones, worst first, with how far an edge is stretched (over 1.5 it is torn) and where; those that move nothing; vertices no bone holds. Ask after binding and after each mending of weights.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rig": { "type": "string", "description": "The armature's name. Left out: the active one, or the first." },
                    "angle": { "type": "number", "description": "How far to bend, in degrees. Left out: 45." }
                }
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "search_assets",
            "description": "Free models, materials (with all their maps) and skies (HDRIs), and the user's own folders: up to limit finds, each with the id add_asset takes, its source and its licence. Sources: polyhaven (the best, not many), ambientcg (materials and skies), nvidia (3,000 things in their real size: kitchen, food, tools, boxes, shelves, warehouse, workshop), objaverse (people, animals, props of every kind), polypizza (low-poly, many animated; needs the user's key), sketchfab (needs the user's token), local (their folders).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["model", "material", "hdri"] },
                    "query": { "type": "string", "description": "One or two plain English words: \"wooden floor\"." },
                    "source": { "type": "string", "enum": ["polyhaven", "ambientcg", "nvidia", "objaverse", "sketchfab", "polypizza", "local"], "description": "Left out: polyhaven." },
                    "animated": { "type": "boolean", "description": "Only models that move." },
                    "thumbnails": { "type": "boolean", "description": "With pictures of the first six, to choose by looking." },
                    "limit": { "type": "integer", "description": "Left out: 20." }
                },
                "required": ["kind"]
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "add_asset",
            "description": "Fetches what search_assets found: a model into the scene as one thing, a material onto the objects named, a sky as the world's light. wait=true answers when it is there, with its name and size; without it several are fetched side by side, and what came is told with a later answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["model", "material", "hdri"] },
                    "source": { "type": "string", "enum": ["polyhaven", "ambientcg", "nvidia", "objaverse", "sketchfab", "polypizza", "local"], "description": "As search_assets gave it. Left out: polyhaven." },
                    "name": { "type": "string", "description": "A model: what it is called in the scene. Left out: as it was found." },
                    "location": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "A model: where the middle of its foot stands, in metres. Left out: beside what is there." },
                    "height": { "type": "number", "description": "A model: how tall it is to be, in metres. Files come in any size, so say it; not for nvidia's, which are their real size." },
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "A material: the names of what it goes on, * for any letters. Left out: the active object." },
                    "resolution": { "type": "string", "enum": ["1k", "2k", "4k"], "description": "Of the pictures. Left out: 1k." },
                    "wait": { "type": "boolean", "description": "Answer when it has come, two minutes at most." }
                },
                "required": ["id", "kind"]
            }
        },
        {
            "name": "generate_model",
            "description": "Makes a model of one object with AI, from words or from a picture of it on a plain ground, and puts it in the scene. It takes a minute or two and goes on by itself; an answer after that says it has come. For things grown or worn that are hard to build; what has sizes is better built. Runs on Hugging Face's free computers, which may ask for the user's token.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "One object: \"a red fire hydrant\"." },
                    "image": { "type": "string", "description": "Or a picture of it: an absolute path (PNG, JPEG)." },
                    "name": { "type": "string", "description": "What it is called in the scene." },
                    "location": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Where the middle of its foot stands, in metres. Left out: beside what is there." },
                    "height": { "type": "number", "description": "How tall it is to be, in metres." }
                }
            }
        },
        {
            "name": "generate_height_map",
            "description": "Draws a seamless height map of a surface, \"reptile scales\", \"oak bark\", in some ten seconds and gives its file: then image.open(path=..., color=False) and sculpt.displace_image raise the surface with it. The mesh needs the vertices to carry it.",
            "inputSchema": {
                "type": "object",
                "properties": { "prompt": { "type": "string", "description": "The surface, in a few words." } },
                "required": ["prompt"]
            }
        },
        {
            "name": "generate_motion",
            "description": "Makes a movement for a person and gives its file; it changes nothing by itself. prompt: a body's, out of words, in half a minute or so, by NVIDIA's Kimodo on Hugging Face's free computers, for anim.motion(object=..., path=...). voice: the face that says what is in a recording, worked out on this computer in about the time it lasts, for anim.face_motion(object=..., path=...); the user has to have installed that once. Told that it is still being made, ask again with the same arguments. guide(\"motion\") has more.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "In English, a sentence for each thing done, six at most: \"A person walks forward. They stop and wave.\"" },
                    "seconds": { "type": "number", "minimum": 1, "maximum": 10, "description": "How long each sentence takes. Left out: 5." },
                    "seed": { "type": "integer", "description": "Another number, another movement for the same words." },
                    "voice": { "type": "string", "description": "Or a recording of speech: an absolute path (.wav, .mp3, .flac, .ogg, .m4a, .mp4)." },
                    "speaker": { "type": "string", "enum": ["Claire", "James", "Mark"], "description": "Whose way of speaking." },
                    "mood": { "type": "string", "enum": ["amazement", "anger", "cheekiness", "disgust", "fear", "grief", "joy", "outofbreath", "pain", "sadness"], "description": "Left out: what is in the voice." }
                }
            }
        },
        {
            "name": "environment",
            "description": "The studio that lights and backs the preview, the rendered view and render_image while the scene has no lamp and no sky picture of its own: studio (softboxes, light grey), bright (near white), grey_room (soft, mid grey), outdoor (sun and sky), sunset. Without a name it says which it is. It is the user's setting and not part of the document.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "enum": ["studio", "bright", "grey_room", "outdoor", "sunset"], "description": "The one to change to." }
                }
            }
        },
        {
            "name": "import_file",
            "description": "Adds a file to the open document, as one step, and answers with what came: glTF (.gltf, .glb), FBX, OBJ, STL, PLY, 3MF, OFF, USD (.usd, .usda, .usdc, .usdz), COLLADA (.dae), STEP (parts that keep their exact surfaces until their mesh is edited), DXF (as a drawing), URDF, .kreate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "An absolute path." },
                    "name": { "type": "string", "description": "What it is called, as one thing that moves as one. Left out: its parts by the names in the file." },
                    "location": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Where the middle of its foot stands, in metres. Left out: beside what is there." },
                    "height": { "type": "number", "description": "How tall it is to be, in metres. Left out: as the file has it." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "open_file",
            "description": "Opens a .kreate document, or one of the files import_file takes, IN PLACE of what is open; refused while that has changes that are not saved. To add a file to what is open, import_file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "An absolute path." },
                    "discard_unsaved": { "type": "boolean", "description": "true: the user said the changes not saved may be lost." }
                },
                "required": ["path"]
            },
            "annotations": { "destructiveHint": true }
        },
        {
            "name": "save_file",
            "description": "Saves the document, over its own file or, with a path, as that one from now on.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "An absolute path ending in .kreate." } }
            }
        },
        {
            "name": "export_file",
            "description": "Writes the scene in the format the ending names: .glb or .gltf (materials, lights, cameras, animation), .usdz, .usda or .usdc, .fbx, .step (bodies and parts of STEP files exactly, other meshes as flat faces), .ifc (a building as its elements, for BIM programs), .3mf, .obj, .stl (the shape only), .urdf (a robot), .pdf (the drawing sheets, a page each), .dxf (the selected 2D drawing, or else the last drawing sheet), .csv (a list of the parts). The document keeps its own file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "An absolute path." },
                    "sheet": { "type": "string", "description": "For .pdf and .dxf: this drawing sheet alone, by its name or its number." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "mhub.info",
            "description": "MinaryHub KOrchestra common profile: reports app name, version, open document path, busy state, and supported Zero-Copy capabilities.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "mhub.artifact_export",
            "description": "MinaryHub KOrchestra common profile: exports a single object (by numeric uid or entity_uid) or the full scene to STEP (or another CAD/mesh format) at out_path and returns the artifact URI, SHA-256 checksum, and geometry metrics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "format": { "type": "string", "default": "step", "description": "Output format, for an out_path whose ending names none (default: \"step\")." },
                    "out_path": { "type": "string", "description": "Absolute destination file path." },
                    "object_uid": {
                        "type": ["integer", "string"],
                        "description": "Optional single object identifier (numeric uid, entity_uid such as \"ent:cyl_stopper_01\", or object name)."
                    }
                },
                "required": ["out_path"]
            }
        },
        {
            "name": "mhub.snapshot",
            "description": "MinaryHub KOrchestra common profile: captures the current 3D viewport (or a named orthographic view) as a PNG at out_path and returns image_uri and SHA-256 checksum.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "out_path": { "type": "string", "description": "Absolute destination PNG file path." },
                    "view": {
                        "type": "string",
                        "enum": ["user", "front", "back", "left", "right", "top", "bottom"],
                        "default": "user",
                        "description": "Viewport angle to capture."
                    }
                },
                "required": ["out_path"]
            },
            "annotations": { "readOnlyHint": true }
        }
    ]);
    for tool in tools.as_array_mut().into_iter().flatten() {
        if ALWAYS.iter().any(|name| tool["name"] == *name) {
            tool["_meta"] = json!({ "anthropic/alwaysLoad": true });
        }
    }
    tools
}

/// The request each tool becomes. The guide needs no Kreate.
pub fn method_of(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "get_scene" => "scene",
        "list_operators" => "operators",
        "run_script" => "run",
        "capture_viewport" => "capture",
        "get_context" => "context",
        "check_overlaps" => "overlaps",
        "get_mesh" => "mesh",
        "render_image" => "render",
        "timeline" => "timeline",
        "undo" => "undo",
        "redo" => "redo",
        "open_file" => "open",
        "import_file" => "import",
        "search_assets" => "assets",
        "add_asset" => "add_asset",
        "save_file" => "save",
        "export_file" => "export",
        "get_sketch" => "sketch",
        "get_drawing" => "drawing",
        "get_sheet" => "sheet",
        "measure" => "measure",
        "get_history" => "history",
        "environment" => "environment",
        "check_proportions" => "proportions",
        "compare_silhouette" => "silhouette",
        "analyze_mesh" => "analyze_mesh",
        "generate_height_map" => "height_map",
        "generate_motion" => "motion",
        "check_rig" => "rig_check",
        "generate_model" => "generate",
        "mhub.info" => "mhub_info",
        "mhub.artifact_export" => "mhub_artifact_export",
        "mhub.snapshot" => "mhub_snapshot",
        _ => return None,
    })
}
