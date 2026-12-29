//! The pictures a glTF comes with: found beside it whatever they are called,
//! never looked for elsewhere, and laid on the model where the file lays them.
//! A model without one of them is still a model.

use glam::Vec2;
use kreate_io::gltf_import::{parse_gltf_file, GltfOptions};
use kreate_io::ir::{ImportScene, LossyNote};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A folder of its own for one test, gone with it.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kreate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("in")).expect("made");
        Folder(path)
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).expect("written");
    }

    /// Reads the file from the folder in the folder.
    fn read(&self, root: &Value) -> Result<ImportScene, String> {
        self.put("in/model.gltf", root.to_string().as_bytes());
        let path = self.0.join("in/model.gltf");
        parse_gltf_file(Path::new(&path), &GltfOptions::default()).map_err(|e| e.to_string())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A square with two sets of coordinates, the second half the size of the
/// first, in a material whose colour is the picture at `uri`. Its numbers are
/// in `square.bin`, beside it.
fn square(uri: &str) -> Value {
    json!({
        "asset": { "version": "2.0" },
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "TEXCOORD_0": 1, "TEXCOORD_1": 2 },
            "indices": 3,
            "material": 0
        }] }],
        "materials": [{
            "name": "Wood",
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } }
        }],
        "textures": [{ "source": 0 }],
        "images": [{ "uri": uri }],
        "buffers": [{ "uri": "square.bin", "byteLength": 124 }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 48 },
            { "buffer": 0, "byteOffset": 48, "byteLength": 32 },
            { "buffer": 0, "byteOffset": 80, "byteLength": 32 },
            { "buffer": 0, "byteOffset": 112, "byteLength": 12 }
        ],
        "accessors": [
            {
                "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 0.0, 1.0]
            },
            { "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2" },
            { "bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC2" },
            { "bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR" }
        ]
    })
}

fn numbers() -> Vec<u8> {
    let corners = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let points = corners.iter().flat_map(|[x, z]| [*x, 0.0, *z]);
    let first = corners.iter().flatten().copied();
    let second = corners.iter().flatten().map(|c| c * 0.5);
    let floats = points.chain(first).chain(second);
    let indices = [0u16, 1, 2, 0, 2, 3];
    floats
        .flat_map(f32::to_le_bytes)
        .chain(indices.into_iter().flat_map(u16::to_le_bytes))
        .collect()
}

fn png(pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_raw(pixels.len() as u32, 1, pixels.concat())
        .unwrap()
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn said(scene: &ImportScene, words: &str) -> bool {
    let notes = &scene.source.notes;
    notes
        .iter()
        .any(|n| matches!(n, LossyNote::Unsupported { what } if what.contains(words)))
}

#[test]
fn a_picture_is_known_by_what_is_in_it() {
    let folder = Folder::new("named");
    folder.put("in/square.bin", &numbers());
    folder.put("in/WOOD.PNG", &png(&[[1, 2, 3, 255]]));
    folder.put("in/my wood.tex", &png(&[[4, 5, 6, 255]]));
    // An ending in capitals, one that says nothing, and a space both ways.
    for (uri, first) in [
        ("WOOD.PNG", [1, 2, 3, 255]),
        ("my%20wood.tex", [4, 5, 6, 255]),
        ("my wood.tex", [4, 5, 6, 255]),
    ] {
        let scene = folder.read(&square(uri)).expect("read");
        assert_eq!(scene.images[0].pixels, first, "{uri}");
        assert!(scene.source.notes.is_empty(), "{:?}", scene.source.notes);
    }
}

#[test]
fn a_model_without_one_of_its_pictures_is_still_a_model() {
    let folder = Folder::new("missing");
    folder.put("in/square.bin", &numbers());
    folder.put("in/broken.png", b"not a picture");
    for uri in ["gone.png", "broken.png", "data:image/png;base64,AAAA"] {
        let scene = folder.read(&square(uri)).expect("read without it");
        assert!(said(&scene, "was not found or not read"), "{uri}");
        // And in a document: the square, in its material, with no picture.
        let mut doc = kreate_scene::Document::new();
        kreate_io::build::build_into(&scene, &mut doc);
        assert_eq!(doc.objects().count(), 1);
        let (_, wood) = doc.materials().next().expect("its material");
        assert_eq!((wood.name.as_str(), wood.base_color_image), ("Wood", None));
    }
}

#[test]
fn nothing_outside_the_folder_is_read() {
    let folder = Folder::new("outside");
    folder.put("in/square.bin", &numbers());
    folder.put("square.bin", &numbers());
    folder.put("secret.png", &png(&[[7, 7, 7, 255]]));
    for up in ["../", "..%2F", "%2e%2e/", "..%5C"] {
        let mut root = square("none.png");
        root["buffers"][0]["uri"] = json!(format!("{up}square.bin"));
        let refused = folder.read(&root).expect_err("a buffer outside");
        assert!(refused.contains("not a file beside it"), "{refused}");
        let scene = folder.read(&square(&format!("{up}secret.png"))).unwrap();
        assert!(scene.images[0].pixels.is_empty(), "{up} was read");
        assert!(said(&scene, "was not found or not read"));
    }
    // One of that name beside it is the one that was meant: a file that was
    // packed up for somebody else still names where it was.
    folder.put("in/secret.png", &png(&[[8, 8, 8, 255]]));
    for uri in [
        "../secret.png",
        "C:/Users/me/secret.png",
        "file:///secret.png",
    ] {
        let scene = folder.read(&square(uri)).unwrap();
        assert_eq!(scene.images[0].pixels, [8, 8, 8, 255], "{uri}");
    }
}

#[test]
fn a_grey_picture_with_an_opacity_keeps_both() {
    let folder = Folder::new("grey");
    folder.put("in/square.bin", &numbers());
    let mut grey = Vec::new();
    image::GrayAlphaImage::from_raw(2, 1, vec![200, 255, 40, 10])
        .unwrap()
        .write_to(
            &mut std::io::Cursor::new(&mut grey),
            image::ImageFormat::Png,
        )
        .unwrap();
    folder.put("in/grey.png", &grey);
    let scene = folder.read(&square("grey.png")).expect("read");
    assert_eq!(scene.images[0].pixels, [200, 200, 200, 255, 40, 40, 40, 10]);
}

/// The square's coordinates, by which corner of it they are at: along x, and
/// along z.
fn laid(scene: &ImportScene) -> [Vec2; 3] {
    let mesh = &scene.meshes[0];
    let uvs = mesh.corner_uvs.as_ref().expect("coordinates");
    let corners = mesh.faces.iter().flatten();
    [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].map(|[x, z]| {
        let is_at = |v: &u32| {
            let p = mesh.positions[*v as usize];
            (p.x, p.z) == (x, z)
        };
        uvs[corners.clone().position(is_at).expect("a corner there")]
    })
}

#[test]
fn a_picture_lies_as_the_file_lays_it() {
    let folder = Folder::new("laid");
    folder.put("in/square.bin", &numbers());
    folder.put("in/a.png", &png(&[[1, 2, 3, 255]]));
    let near = |got: [Vec2; 3], expected: [[f32; 2]; 3]| {
        let same = got
            .iter()
            .zip(expected)
            .all(|(g, e)| (*g - Vec2::from(e)).length() < 1e-5);
        assert!(same, "{got:?}, not {expected:?}");
    };
    let with = |info: Value| {
        let mut root = square("a.png");
        root["extensionsUsed"] = json!(["KHR_texture_transform"]);
        root["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = info;
        laid(&folder.read(&root).expect("read"))
    };
    near(
        with(json!({ "index": 0 })),
        [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
    );
    // By the second set, half the size.
    let second = json!({ "index": 0, "texCoord": 1 });
    near(with(second), [[0.0, 0.0], [0.5, 0.0], [0.0, 0.5]]);
    // Thirty times over, and along.
    let moved = json!({ "index": 0, "extensions": { "KHR_texture_transform": {
        "scale": [30.0, 20.0], "offset": [0.25, 0.5]
    } } });
    near(with(moved), [[0.25, 0.5], [30.25, 0.5], [0.25, 20.5]]);
    // A quarter turn counter-clockwise, the picture's down being along z; and
    // the extension's own set in place of the map's.
    let turned = json!({ "index": 0, "extensions": { "KHR_texture_transform": {
        "rotation": std::f32::consts::FRAC_PI_2, "texCoord": 1
    } } });
    near(with(turned), [[0.0, 0.0], [0.0, -0.5], [0.5, 0.0]]);
}

#[test]
fn maps_that_lie_another_way_are_laid_alike_or_left_out() {
    let folder = Folder::new("alike");
    folder.put("in/square.bin", &numbers());
    folder.put("in/a.png", &png(&[[128, 128, 255, 255]]));
    let mut root = square("a.png");
    let thirty = json!({ "KHR_texture_transform": { "scale": [30.0, 30.0] } });
    root["extensionsUsed"] = json!(["KHR_texture_transform"]);
    root["materials"][0]["normalTexture"] = json!({ "index": 0, "extensions": thirty });
    root["materials"][0]["emissiveTexture"] = json!({ "index": 0, "texCoord": 1 });
    root["materials"][0]["emissiveFactor"] = json!([1.0, 1.0, 1.0]);
    let scene = folder.read(&root).expect("read");
    let m = &scene.materials[0];
    // The grain is another size, which is said; what glows is not somewhere
    // else on it, nor is all of it.
    assert_eq!(m.normal_texture, Some(0));
    assert!(said(&scene, "normal map lies"));
    assert_eq!((m.emissive_texture, m.emissive), (None, glam::Vec3::ZERO));
    assert!(said(&scene, "emission map lies"));
    assert_eq!(laid(&scene)[1], Vec2::X, "as the colour lies");
}

#[test]
fn a_file_that_needs_what_nothing_here_reads_says_what() {
    let mut root = square("a.png");
    root["extensionsUsed"] = json!([
        "KHR_mesh_quantization",
        "EXT_mesh_gpu_instancing",
        "ACME_smoke"
    ]);
    root["extensionsRequired"] = root["extensionsUsed"].clone();
    let folder = Folder::new("needs");
    folder.put("in/square.bin", &numbers());
    let why = folder.read(&root).expect_err("not read");
    let named = "written with EXT_mesh_gpu_instancing and ACME_smoke,";
    assert!(why.contains(named), "{why}");
    // How a surface looks is no reason not to have the model.
    root["extensionsRequired"] = json!(["KHR_materials_volume"]);
    folder.read(&root).expect("read");
}
