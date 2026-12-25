//! Glass, through the formats that have no word for it. FBX, USD, OBJ and URDF
//! have one number for how solid a surface is, which glass once left at one: a
//! window came out as a wall, and a room opened again from such a file was dark.
//!
//! Two claims for each. Another program sees through the glass, by whichever of
//! the numbers it goes by; and in Kreate it is glass again. And for an FBX one
//! more, metal having no word there either: that both are told again as Maya
//! tells its standard surface, which is what Blender's importer goes by.

use std::collections::HashMap;

use kreate_io::fbx::{self, Node, Value};
use kreate_io::ir::ImportScene;
use kreate_io::obj::{parse_obj_beside, write_obj_package, ObjOptions, ObjPart};
use kreate_math::SceneRgb;
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::{ColorSpace, Document, Material};

/// How solid each is to look, by name: what its glass keeps back of what is
/// behind it, by the scale of the eye.
const SOLID: [(&str, f32); 9] = [
    ("Clear", 0.1),
    ("Tinted", 0.477),
    ("Stained", 0.671),
    ("Faint", 0.03),
    ("Leaf", 1.0),
    ("Veil", 0.3),
    ("Wall", 1.0),
    ("Chrome", 1.0),
    ("Inlay", 1.0),
];

/// A cube of each.
fn cubes() -> Document {
    let mut doc = Document::new();
    let pixels = [200, 40, 40, 255, 40, 40, 200, 255];
    let stain = kreate_io::image_import::image_from_rgba8("Stain", 2, 1, &pixels, ColorSpace::Srgb);
    let stain = doc.add_image(stain.expect("an image"));
    // Rough and no metal, and the other way round.
    let worn = [255, 200, 0, 255, 255, 50, 255, 255];
    let worn = kreate_io::image_import::image_from_rgba8("Worn", 2, 1, &worn, ColorSpace::Raw);
    let worn = doc.add_image(worn.expect("an image"));
    let white = SceneRgb::new(1.0, 1.0, 1.0);
    let glass = |name: &str| Material {
        name: name.into(),
        base_color: white,
        roughness: 0.0,
        transmission: 1.0,
        ior: 1.33,
        ..Default::default()
    };
    let materials = [
        glass("Clear"),
        Material {
            base_color: SceneRgb::new(0.21, 0.37, 0.32),
            ..glass("Tinted")
        },
        Material {
            base_color_image: Some(stain),
            ..glass("Stained")
        },
        // As a glTF's blended part arrives.
        Material {
            alpha: 0.3,
            ..glass("Faint")
        },
        // Its number is what its picture is cut by.
        Material {
            base_color_image: Some(stain),
            alpha_clip: Some(0.5),
            ..glass("Leaf")
        },
        Material {
            name: "Veil".into(),
            alpha: 0.3,
            ..Default::default()
        },
        Material {
            name: "Wall".into(),
            ..Default::default()
        },
        Material {
            name: "Chrome".into(),
            metallic: 1.0,
            roughness: 0.125,
            ..Default::default()
        },
        Material {
            name: "Inlay".into(),
            base_color_image: Some(stain),
            metallic_roughness_image: Some(worn),
            metallic: 1.0,
            roughness: 1.0,
            emission: SceneRgb::new(1.0, 0.5, 0.25),
            emission_strength: 3.0,
            ..Default::default()
        },
    ];
    for m in materials {
        let name = m.name.clone();
        let m = doc.add_material(m);
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        doc.set_mesh_slots(mesh, vec![Some(m)]);
        doc.add_object(Object::new(&name, ObjectData::Mesh(mesh)));
    }
    doc
}

fn read_usd(name: &str, bytes: &[u8], files: &[(String, Vec<u8>)]) -> ImportScene {
    let dir = std::env::temp_dir().join(format!("kreate-glass-{}-{name}", std::process::id()));
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    std::fs::write(dir.join(name), bytes).unwrap();
    let read = kreate_io::usd_read::parse_usd_file(&dir.join(name));
    let _ = std::fs::remove_dir_all(&dir);
    read.expect("reads")
}

/// The cubes as an OBJ, whose library is as `library` leaves it.
fn obj(doc: &Document, library: impl Fn(String) -> String) -> ImportScene {
    let (scene, _) = kreate_io::scene_from_document(doc);
    let parts: Vec<ObjPart> = scene
        .meshes
        .iter()
        .enumerate()
        .map(|(i, (name, mesh))| ObjPart {
            name: name.clone(),
            mesh,
            world: glam::DAffine3::IDENTITY,
            slots: vec![Some(i)],
        })
        .collect();
    let options = ObjOptions::default();
    let package = write_obj_package(&parts, &scene.materials, &scene.images, "cubes", options);
    parse_obj_beside(&package.text, options, &Default::default(), &|name| {
        let (_, bytes) = package.files.iter().find(|(n, _)| n == name)?;
        match name.ends_with(".mtl") {
            true => Some(library(String::from_utf8(bytes.clone()).unwrap()).into_bytes()),
            false => Some(bytes.clone()),
        }
    })
    .expect("reads")
}

fn without(text: &str, word: &str) -> String {
    let lines = text.lines().filter(|l| !l.trim_start().starts_with(word));
    lines.map(|l| format!("{l}\n")).collect()
}

#[test]
fn glass_is_glass_again_in_kreate() {
    let doc = cubes();
    let (scene, _) = kreate_io::scene_from_document(&doc);
    let stage = kreate_io::usd::write_usd(&scene);
    let layer = kreate_io::usd::write_usd_binary(&scene);
    let (packed, _) = kreate_io::usd::write_usdz(&scene);
    let (fbx, _) = kreate_io::fbx_export::write_fbx(&scene);
    for (format, read) in [
        ("fbx", fbx::parse_fbx(&fbx, &|_| None).expect("reads")),
        (
            "usda",
            read_usd("a.usda", stage.text.as_bytes(), &stage.files),
        ),
        ("usdc", read_usd("a.usdc", &layer.text, &layer.files)),
        ("usdz", read_usd("a.usdz", &packed, &[])),
        ("obj", obj(&doc, |library| library)),
    ] {
        for (_, was) in doc.materials() {
            let named = |m: &&kreate_io::ir::ImportMaterial| m.name == was.name;
            let m = read.materials.iter().find(named).expect("there");
            assert_eq!(m.transmission, was.transmission, "{format}: {}", was.name);
            assert_eq!(m.base_color[3], was.alpha, "{format}: {}", was.name);
            if was.transmission > 0.0 {
                assert_eq!(m.ior, was.ior, "{format}: {}", was.name);
            }
        }
    }
}

#[test]
fn another_program_sees_through_glass_and_not_through_a_wall() {
    let doc = cubes();
    let (scene, _) = kreate_io::scene_from_document(&doc);
    // What Kreate says for itself taken out, line by line; and of the FBX who
    // wrote it and all but the format's own words, in as many letters.
    let stage = kreate_io::usd::write_usd(&scene);
    let text = without(&stage.text, "custom float kreate:");
    let (mut fbx, _) = kreate_io::fbx_export::write_fbx(&scene);
    for (word, other) in [(b"Kreate ", b"Others "), (b"\0\0\0Maya", b"\0\0\0Noes")] {
        for at in 0..fbx.len() - word.len() {
            if fbx[at..].starts_with(word) {
                fbx[at..at + word.len()].copy_from_slice(other);
            }
        }
    }
    for (format, read) in [
        ("fbx", fbx::parse_fbx(&fbx, &|_| None).expect("reads")),
        ("usd", read_usd("b.usda", text.as_bytes(), &stage.files)),
        ("obj", obj(&doc, |library| without(&library, "Pt "))),
    ] {
        for (name, solid) in SOLID {
            let m = read.materials.iter().find(|m| m.name == name).unwrap();
            let got = m.base_color[3];
            assert!((got - solid).abs() < 2e-3, "{format}: {name} is {got}");
            assert_eq!(m.transmission, 0.0, "{format}: {name}");
        }
    }

    // And a robot, whose parts are a colour and that number.
    let robot = kreate_io::urdf::write_urdf(&doc, "cubes").urdf;
    assert!(robot.contains(r#"<color rgba="1 1 1 0.1"/>"#), "{robot}");
}

/// The three numbers FBX has for it, which programs go by in ways of their
/// own: the factor where it is between none and all, the word itself, or the
/// factor times the colour, black when it is not said.
#[test]
fn every_number_an_fbx_has_for_it_says_the_same() {
    let doc = cubes();
    let (scene, _) = kreate_io::scene_from_document(&doc);
    let (bytes, _) = kreate_io::fbx_export::write_fbx(&scene);
    let tree = fbx::parse_tree(&bytes).expect("a tree");
    let named = |nodes: &[Node], name: &str| -> Vec<Node> {
        nodes.iter().filter(|n| n.name == name).cloned().collect()
    };
    let materials = named(&named(&tree, "Objects")[0].children, "Material");
    assert_eq!(materials.len(), SOLID.len());
    let text = |v: Option<&Value>| match v {
        Some(Value::Text(t)) => t.clone(),
        _ => String::new(),
    };
    for (material, (name, solid)) in materials.iter().zip(SOLID) {
        assert!(text(material.values.get(1)).starts_with(name));
        let properties = named(&named(&material.children, "Properties70")[0].children, "P");
        let number = |name: &str| -> Option<Vec<f32>> {
            let found = properties.iter().find(|p| text(p.values.first()) == name)?;
            let values = found.values.iter().skip(4).filter_map(|v| match v {
                Value::Float(f) => Some(*f as f32),
                _ => None,
            });
            Some(values.collect())
        };
        let factor = number("TransparencyFactor").expect("a factor")[0];
        let word = number("Opacity").expect("an opacity")[0];
        let colour = number("TransparentColor").unwrap_or(vec![0.0; 3]);
        assert!((1.0 - factor - solid).abs() < 2e-3, "{name}: {factor}");
        assert!((word - solid).abs() < 2e-3, "{name}: {word}");
        // Nearly the same: of a strong colour the most is white, no more.
        let through = factor * colour.iter().sum::<f32>() / 3.0;
        assert!((1.0 - through - solid).abs() < 0.07, "{name}: {colour:?}");
        assert!(colour.iter().all(|c| (0.0..=1.0).contains(c)), "{name}");
    }
}

/// A picture that is there all over goes out without the alpha nobody gave
/// it: Blender takes a picture's where it has one, and a curtain with a
/// pattern was a wall. One with holes in it keeps them.
#[test]
fn a_patterned_curtain_is_seen_through_and_a_fence_is_cut() {
    let mut doc = Document::new();
    for (name, last, alpha, alpha_clip) in
        [("Curtain", 255, 0.4, None), ("Fence", 0, 1.0, Some(0.5))]
    {
        let pixels = [200, 40, 40, 255, 40, 40, 200, last];
        let picture =
            kreate_io::image_import::image_from_rgba8(name, 2, 1, &pixels, ColorSpace::Srgb);
        let picture = doc.add_image(picture.expect("an image"));
        let material = doc.add_material(Material {
            name: name.into(),
            base_color_image: Some(picture),
            alpha,
            alpha_clip,
            ..Default::default()
        });
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        doc.set_mesh_slots(mesh, vec![Some(material)]);
        doc.add_object(Object::new(name, ObjectData::Mesh(mesh)));
    }
    let (scene, _) = kreate_io::scene_from_document(&doc);
    // What a PNG says of itself: 2 is three numbers a texel, 6 is four.
    let kind = |png: &[u8]| png[25];

    let (bytes, _) = kreate_io::fbx_export::write_fbx(&scene);
    let tree = fbx::parse_tree(&bytes).expect("a tree");
    let objects = tree.iter().find(|n| n.name == "Objects").unwrap();
    let videos = objects.children.iter().filter(|o| o.name == "Video");
    let kinds = videos.map(|v| {
        let content = v.children.iter().find(|c| c.name == "Content").unwrap();
        match content.values.first() {
            Some(Value::Bytes(png)) => kind(png),
            other => panic!("no picture: {other:?}"),
        }
    });
    assert_eq!(kinds.collect::<Vec<_>>(), [2, 6]);
    let read = fbx::parse_fbx(&bytes, &|_| None).expect("reads");
    let solid = |i: usize| {
        (
            read.materials[i].base_color[3],
            read.materials[i].alpha_clip,
        )
    };
    assert_eq!([solid(0), solid(1)], [(0.4, None), (1.0, Some(0.5))]);

    let stage = kreate_io::usd::write_usd(&scene);
    let kinds = stage.files.iter().map(|(_, png)| kind(png));
    assert_eq!(kinds.collect::<Vec<_>>(), [2, 6]);
    assert!(stage.text.contains("float inputs:opacity = 0.4\n"));
    let by_picture = stage.text.matches("inputs:opacity.connect").count();
    assert_eq!(by_picture, 1, "the fence's");
}

/// A thing that has no material keeps to none. Its faces name no slot, and
/// that was taken for the first material there is: a table came out in the
/// glass of the window beside it.
#[test]
fn a_thing_with_no_material_is_not_given_the_glass() {
    let mut doc = Document::new();
    let pane = doc.add_material(Material {
        name: "Pane".into(),
        transmission: 1.0,
        ..Default::default()
    });
    for (name, slots) in [("Window", vec![Some(pane)]), ("Table", Vec::new())] {
        let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
        doc.set_mesh_slots(mesh, slots);
        doc.add_object(Object::new(name, ObjectData::Mesh(mesh)));
    }
    let (scene, _) = kreate_io::scene_from_document(&doc);
    let stage = kreate_io::usd::write_usd(&scene);
    let (packed, _) = kreate_io::usd::write_usdz(&scene);
    let (fbx, _) = kreate_io::fbx_export::write_fbx(&scene);
    let (glb, _) = kreate_io::write_gltf_scene(&scene, &Default::default());
    for (format, read) in [
        ("fbx", fbx::parse_fbx(&fbx, &|_| None).expect("reads")),
        ("usda", read_usd("c.usda", stage.text.as_bytes(), &[])),
        ("usdz", read_usd("c.usdz", &packed, &[])),
        (
            "glb",
            kreate_io::parse_gltf(&glb, &Default::default()).expect("reads"),
        ),
    ] {
        let mut back = Document::new();
        kreate_io::build_into(&read, &mut back);
        let mut worn: Vec<(String, Vec<String>)> = Vec::new();
        for (_, object) in back.objects() {
            let ObjectData::Mesh(mesh) = object.data else {
                continue;
            };
            let slots = back.mesh_slots(mesh).iter().flatten();
            let names = slots.map(|m| back.material(*m).unwrap().name.clone());
            worn.push((object.name[..5].to_string(), names.collect()));
        }
        worn.sort();
        let wanted = [
            ("Table".to_string(), vec![]),
            ("Windo".to_string(), vec!["Pane".to_string()]),
        ];
        assert_eq!(worn, wanted, "{format}");
    }
}

/// What a program finds that goes by the shader of a material: what is said
/// of each of its parameters, and whether a picture is there for it.
type Shader = HashMap<String, (Vec<f32>, bool)>;

/// The materials of an FBX by name, each with its shader, found as ufbx finds
/// it, the reader in Blender and in Godot.
fn shaders(bytes: &[u8]) -> HashMap<String, Option<Shader>> {
    let tree = fbx::parse_tree(bytes).expect("a tree");
    let part = |name: &str| tree.iter().find(|n| n.name == name).expect("a part");
    let id = |v: Option<&Value>| match v {
        Some(Value::Int(i)) => *i,
        other => panic!("no id: {other:?}"),
    };
    let text = |v: Option<&Value>| match v {
        Some(Value::Text(t)) => t.clone(),
        other => panic!("no text: {other:?}"),
    };
    let objects = &part("Objects").children;
    let links: Vec<(String, i64, i64, String)> = part("Connections")
        .children
        .iter()
        .map(|c| {
            let at = c.values.get(3).map_or(String::new(), |v| text(Some(v)));
            (
                text(c.values.first()),
                id(c.values.get(1)),
                id(c.values.get(2)),
                at,
            )
        })
        .collect();
    let of_kind = |kind: &'static str| objects.iter().filter(move |o| o.name == kind);
    let properties = |o: &Node| -> Vec<Node> {
        let block = o.children.iter().find(|c| c.name == "Properties70");
        block.expect("properties").children.clone()
    };
    // As many as are said to be.
    for kind in &part("Definitions").children {
        if kind.name == "ObjectType" && text(kind.values.first()) != "GlobalSettings" {
            let name = text(kind.values.first());
            let there = objects.iter().filter(|o| o.name == name).count();
            assert_eq!(
                id(kind.children[0].values.first()) as usize,
                there,
                "{name}"
            );
        }
    }
    of_kind("Material")
        .map(|m| {
            let own = id(m.values.first());
            let shader = of_kind("Implementation").find(|s| {
                let s = id(s.values.first());
                links.iter().any(|l| l.0 == "OO" && (l.1, l.2) == (own, s))
            });
            let name = text(m.values.get(1));
            let name = name.split('\0').next().unwrap_or_default().to_string();
            let Some(shader) = shader else {
                return (name, None);
            };
            let api = properties(shader);
            let api = api.iter().find(|p| text(p.values.first()) == "RenderAPI");
            assert_eq!(text(api.and_then(|p| p.values.get(4))), "OSL");
            let shader = id(shader.values.first());
            let table = of_kind("BindingTable").find(|t| {
                let t = id(t.values.first());
                links
                    .iter()
                    .any(|l| l.0 == "OO" && (l.1, l.2) == (t, shader))
            });
            let entries = table.expect("a table").children.iter();
            let said = properties(m);
            let found = entries.filter(|e| e.name == "Entry").map(|e| {
                let property = text(e.values.first());
                let value = said.iter().find(|p| text(p.values.first()) == property);
                let value = value.unwrap_or_else(|| panic!("{name}: no {property}"));
                let numbers = value.values.iter().skip(4).filter_map(|v| match v {
                    Value::Float(f) => Some(*f as f32),
                    _ => None,
                });
                let picture = links.iter().any(|l| l.2 == own && l.3 == property);
                (text(e.values.get(2)), (numbers.collect(), picture))
            });
            (name.clone(), Some(found.collect()))
        })
        .collect()
}

#[test]
fn metal_and_glass_are_told_again_as_a_standard_surface() {
    let doc = cubes();
    let (scene, _) = kreate_io::scene_from_document(&doc);
    let (bytes, _) = kreate_io::fbx_export::write_fbx(&scene);
    let shaders = shaders(&bytes);
    // What FBX has words for is left at that.
    assert!(shaders["Wall"].is_none());

    let one = |name: &str, parameter: &str| shaders[name].as_ref().unwrap()[parameter].0.clone();
    for (name, m) in doc.materials().map(|(_, m)| (m.name.as_str(), m)) {
        if name == "Wall" {
            continue;
        }
        assert_eq!(one(name, "transmission"), [m.transmission], "{name}");
        assert_eq!(one(name, "metalness"), [m.metallic], "{name}");
        assert_eq!(one(name, "specular_roughness"), [m.roughness], "{name}");
        assert_eq!(one(name, "specular_IOR"), [m.ior], "{name}");
        // How solid it is beside its glass, and not both in one.
        assert_eq!(one(name, "opacity"), [m.alpha; 3], "{name}");
        let colour = [m.base_color.r, m.base_color.g, m.base_color.b];
        assert_eq!(one(name, "base_color"), colour, "{name}");
        assert_eq!(one(name, "transmission_color"), colour, "{name}");
    }
    assert_eq!(one("Inlay", "emission_color"), [1.0, 0.5, 0.25]);
    assert_eq!(one("Inlay", "emission"), [3.0]);

    let pictures = |name: &str| {
        let all = shaders[name].as_ref().unwrap().iter();
        let mut with: Vec<&str> = all.filter(|s| s.1 .1).map(|s| s.0.as_str()).collect();
        with.sort_unstable();
        with
    };
    assert_eq!(pictures("Chrome"), [""; 0]);
    assert_eq!(pictures("Stained"), ["base_color", "transmission_color"]);
    assert_eq!(
        pictures("Leaf"),
        ["base_color", "opacity", "transmission_color"]
    );
    assert_eq!(
        pictures("Inlay"),
        ["base_color", "metalness", "specular_roughness"]
    );
}
