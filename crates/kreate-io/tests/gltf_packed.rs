//! Compressed glTF: what each way of packing one comes out as, held against
//! the same file unpacked.

use glam::{Vec2, Vec3};
use kreate_io::gltf_import::{parse_gltf, GltfOptions};
use kreate_io::ir::ImportScene;
use serde_json::{json, Value};

/// A file being put together: its description, and the one buffer it has.
struct File {
    root: Value,
    bin: Vec<u8>,
}

impl File {
    /// Bytes at the end of the buffer, and the view they are in.
    fn view(&mut self, bytes: &[u8]) -> usize {
        let at = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len() });
        self.bin.extend(bytes);
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        self.push("bufferViews", at)
    }

    fn push(&mut self, list: &str, it: Value) -> usize {
        let list = self.root[list].as_array_mut().expect("a list");
        list.push(it);
        list.len() - 1
    }

    fn glb(&self) -> Vec<u8> {
        let mut root = self.root.clone();
        root["buffers"][0]["byteLength"] = json!(self.bin.len());
        let mut json = root.to_string().into_bytes();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut out = b"glTF".to_vec();
        let long = 12 + 8 + json.len() + 8 + self.bin.len();
        out.extend([2, long as u32].iter().flat_map(|n| n.to_le_bytes()));
        for (kind, part) in [(b"JSON", &json), (b"BIN\0", &self.bin)] {
            out.extend((part.len() as u32).to_le_bytes());
            out.extend(kind);
            out.extend(part);
        }
        out
    }

    fn read(&self) -> Result<ImportScene, String> {
        parse_gltf(&self.glb(), &GltfOptions::default()).map_err(|e| e.to_string())
    }
}

const ACROSS: usize = 12;

/// A sheet with a wave in it, by its points, where each is on a picture, and
/// its corners.
fn sheet() -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let each = || (0..ACROSS * ACROSS).map(|i| [i % ACROSS, i / ACROSS].map(|n| n as f32));
    let points = each().map(|[x, y]| [x, (x * 0.5).sin().round(), y]);
    let places = each().map(|at| at.map(|n| n / 16.0));
    let mut corners = Vec::new();
    for y in 0..ACROSS - 1 {
        for x in 0..ACROSS - 1 {
            let i = (y * ACROSS + x) as u32;
            let below = i + ACROSS as u32;
            corners.extend([i, below, i + 1, i + 1, below, below + 1]);
        }
    }
    (points.collect(), places.collect(), corners)
}

/// The sheet on one node, with nothing said yet of where its numbers are.
fn sheet_file(uses: &[&str]) -> File {
    let points = json!({ "componentType": 5126, "type": "VEC3", "count": ACROSS * ACROSS,
        "min": [0, -1, 0], "max": [11, 1, 11] });
    let places = json!({ "componentType": 5126, "type": "VEC2", "count": ACROSS * ACROSS });
    let corners = json!({ "componentType": 5125, "type": "SCALAR",
        "count": (ACROSS - 1) * (ACROSS - 1) * 6 });
    File {
        root: json!({
            "asset": { "version": "2.0" },
            "extensionsUsed": uses, "extensionsRequired": uses,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "mesh": 0 }],
            "meshes": [{ "primitives": [{
                "attributes": { "POSITION": 0, "TEXCOORD_0": 1 }, "indices": 2
            }] }],
            "accessors": [points, places, corners],
            "bufferViews": [], "buffers": [{}],
        }),
        bin: Vec::new(),
    }
}

fn plain() -> File {
    let (points, places, corners) = sheet();
    let mut file = sheet_file(&[]);
    let parts: [&[u8]; 3] = [
        bytemuck::cast_slice(&points),
        bytemuck::cast_slice(&places),
        bytemuck::cast_slice(&corners),
    ];
    for (accessor, bytes) in parts.into_iter().enumerate() {
        file.root["accessors"][accessor]["bufferView"] = json!(file.view(bytes));
    }
    file
}

/// Every triangle by where its corners are and where those are on a picture,
/// whichever comes first, of the triangles and of the corners in one.
fn triangles(scene: &ImportScene) -> Vec<[(Vec3, Vec2); 3]> {
    let mesh = &scene.meshes[0];
    let places = mesh.corner_uvs.as_ref().expect("places on a picture");
    let mut out = Vec::new();
    for (f, face) in mesh.faces.iter().enumerate() {
        let corner = |k: usize| (mesh.positions[face[k] as usize], places[3 * f + k]);
        let all = [corner(0), corner(1), corner(2)];
        let key = |c: &(Vec3, Vec2)| (c.0.z.round() as i32, c.0.x.round() as i32);
        let first = (0..3).min_by_key(|k| key(&all[*k])).expect("three");
        out.push([0, 1, 2].map(|k| all[(first + k) % 3]));
    }
    out.sort_by_key(|t| t.map(|(p, _)| (p.z.round() as i32, p.x.round() as i32)));
    out
}

fn assert_alike(got: &ImportScene, expected: &ImportScene, within: f32) {
    let (got, expected) = (triangles(got), triangles(expected));
    assert_eq!(got.len(), expected.len());
    for (a, b) in got.iter().flatten().zip(expected.iter().flatten()) {
        let near = (a.0 - b.0).length() <= within && (a.1 - b.1).length() <= within;
        assert!(near, "{a:?}, not {b:?}");
    }
}

fn whole<const N: usize>(all: &[[f32; N]], times: f32, wide: usize) -> Vec<u8> {
    let each = |v: &[f32; N]| {
        let numbers = v.iter().flat_map(|n| ((n * times) as i16).to_le_bytes());
        let mut bytes: Vec<u8> = numbers.collect();
        bytes.resize(wide, 0);
        bytes
    };
    all.iter().flat_map(each).collect()
}

/// In whole numbers a thousandth of the size: the points from a view with
/// room after each, as every one of these is written.
fn quantized() -> File {
    let (points, places, corners) = sheet();
    let mut file = sheet_file(&["KHR_mesh_quantization"]);
    let view = file.view(&whole(&points, 1000.0, 8));
    file.root["bufferViews"][view]["byteStride"] = json!(8);
    file.root["accessors"][0]["bufferView"] = json!(view);
    file.root["accessors"][0]["componentType"] = json!(5122);
    let view = file.view(&whole(&places, 16.0, 4));
    file.root["accessors"][1]["bufferView"] = json!(view);
    file.root["accessors"][1]["componentType"] = json!(5123);
    let view = file.view(bytemuck::cast_slice(&corners));
    file.root["accessors"][2]["bufferView"] = json!(view);
    file.root["nodes"][0]["scale"] = json!([0.001, 0.001, 0.001]);
    file
}

#[test]
fn whole_numbers_are_the_sizes_they_stand_for() {
    let plain = plain().read().expect("read");
    let mut scene = quantized().read().expect("read");
    // Where on the picture is as told, sixteen times over: what undoes that
    // is said with the picture.
    for place in scene.meshes[0].corner_uvs.iter_mut().flatten() {
        *place /= 16.0;
    }
    assert_alike(&scene, &plain, 1e-4);
    // The scale was there for the numbers, not for the sheet.
    assert_eq!(scene.nodes[0].transform.scale, Vec3::ONE);

    // Two of it, one twice as large: each keeps what it says.
    let mut two = quantized();
    let larger = json!({ "mesh": 0, "scale": [0.002, 0.002, 0.002] });
    two.push("nodes", larger);
    let scene = two.read().expect("read");
    let scales = [0, 1].map(|n| scene.nodes[n].transform.scale.x);
    assert_eq!(scales, [0.001, 0.002]);
    assert_eq!(scene.meshes[0].positions[1], Vec3::X * 1000.0);

    // And one whose scale moves.
    let mut moved = quantized();
    let data: Vec<f32> = vec![0.0, 1.0, 0.001, 0.001, 0.001, 0.002, 0.002, 0.002];
    let view = moved.view(bytemuck::cast_slice(&data));
    let times = json!({ "bufferView": view, "componentType": 5126, "type": "SCALAR", "count": 2,
        "min": [0], "max": [1] });
    let sizes = json!({ "bufferView": view, "byteOffset": 8, "componentType": 5126,
        "type": "VEC3", "count": 2 });
    let (times, sizes) = (
        moved.push("accessors", times),
        moved.push("accessors", sizes),
    );
    moved.root["animations"] = json!([{
        "samplers": [{ "input": times, "output": sizes }],
        "channels": [{ "sampler": 0, "target": { "node": 0, "path": "scale" } }],
    }]);
    let scene = moved.read().expect("read");
    assert_eq!(scene.nodes[0].transform.scale, Vec3::splat(0.001));
    assert_eq!(scene.animations.len(), 1);
}

#[test]
fn parts_of_one_are_what_part_they_are() {
    // From -1 to 1 in eight bits, one point of it changed afterwards.
    let mut file = sheet_file(&["KHR_mesh_quantization"]);
    let (_, places, corners) = sheet();
    let bytes: Vec<u8> = (0..ACROSS * ACROSS)
        .flat_map(|i| [(i % 128) as u8, 0x81, 0x80, 0])
        .collect();
    let view = file.view(&bytes);
    file.root["bufferViews"][view]["byteStride"] = json!(4);
    let index = file.view(&[7]);
    let value = file.view(&[127, 127, 0]);
    file.root["accessors"][0] = json!({
        "bufferView": view, "componentType": 5120, "normalized": true, "type": "VEC3",
        "count": ACROSS * ACROSS, "min": [0, -127, -128], "max": [127, 127, 0],
        "sparse": { "count": 1,
            "indices": { "bufferView": index, "componentType": 5121 },
            "values": { "bufferView": value } },
    });
    for (accessor, bytes) in [
        (1, bytemuck::cast_slice(&places)),
        (2, bytemuck::cast_slice(&corners)),
    ] {
        file.root["accessors"][accessor]["bufferView"] = json!(file.view(bytes));
    }
    let options = GltfOptions {
        weld: false,
        ..Default::default()
    };
    let scene = parse_gltf(&file.glb(), &options).expect("read");
    let points = &scene.meshes[0].positions;
    assert_eq!(points[127], Vec3::new(1.0, -1.0, -1.0));
    assert_eq!(points[7], Vec3::new(1.0, 1.0, 0.0));
}

fn by_meshopt(name: &str) -> File {
    let (points, places, corners) = sheet();
    let mut file = sheet_file(&[name]);
    let packed = [
        (
            meshopt::encode_vertex_buffer(&points),
            "ATTRIBUTES",
            12,
            points.len(),
        ),
        (
            meshopt::encode_vertex_buffer(&places),
            "ATTRIBUTES",
            8,
            places.len(),
        ),
        (
            meshopt::encode_index_buffer(&corners, points.len()),
            "TRIANGLES",
            4,
            corners.len(),
        ),
    ];
    // Where they would be for a program that does not know of any of it.
    file.push(
        "buffers",
        json!({ "byteLength": 9999, "extensions": { name: { "fallback": true } } }),
    );
    for (accessor, (bytes, mode, stride, count)) in packed.into_iter().enumerate() {
        let bytes = bytes.expect("packed");
        let start = file.bin.len();
        file.view(&bytes);
        let views = file.root["bufferViews"].as_array_mut().expect("a list");
        *views.last_mut().expect("one") = json!({
            "buffer": 1, "byteLength": stride * count,
            "extensions": { name: {
                "buffer": 0, "byteOffset": start, "byteLength": bytes.len(),
                "byteStride": stride, "count": count, "mode": mode,
            } },
        });
        file.root["accessors"][accessor]["bufferView"] = json!(accessor);
    }
    file
}

#[test]
fn what_meshopt_packed_comes_out_as_it_was() {
    let plain = plain().read().expect("read");
    for name in ["EXT_meshopt_compression", "KHR_meshopt_compression"] {
        let scene = by_meshopt(name).read().expect("read");
        assert_alike(&scene, &plain, 0.0);
    }
}

fn by_draco() -> File {
    use draco_core::{
        DataType, EncoderOptions, GeometryAttributeType, Mesh, MeshEncoder, PointAttribute,
    };
    let (points, places, corners) = sheet();
    let mut mesh = Mesh::new();
    mesh.set_num_points(points.len());
    mesh.set_num_faces(corners.len() / 3);
    mesh.set_faces_from_flat_indices(&corners);
    let parts: [(_, u8, &[u8]); 2] = [
        (
            GeometryAttributeType::Position,
            3,
            bytemuck::cast_slice(&points),
        ),
        (
            GeometryAttributeType::TexCoord,
            2,
            bytemuck::cast_slice(&places),
        ),
    ];
    let mut options = EncoderOptions::new();
    let mut ids = Vec::new();
    for (kind, each, bytes) in parts {
        let (count, bytes) = (points.len(), bytes.to_vec());
        let part =
            PointAttribute::from_packed_bytes(kind, each, DataType::Float32, false, count, bytes);
        let id = mesh.add_attribute(part.expect("made"));
        options.set_attribute_quantization(id, 14);
        ids.push(id);
    }
    let packed = MeshEncoder::encode_to_vec(mesh, &options).expect("packed");
    let mut file = sheet_file(&["KHR_draco_mesh_compression"]);
    let view = file.view(&packed);
    let part = &mut file.root["meshes"][0]["primitives"][0];
    part["extensions"] = json!({ "KHR_draco_mesh_compression": {
        "bufferView": view, "attributes": { "POSITION": ids[0], "TEXCOORD_0": ids[1] }
    } });
    file
}

#[test]
fn what_draco_packed_comes_out_as_near_as_it_keeps_it() {
    let scene = by_draco().read().expect("read");
    assert_alike(&scene, &plain().read().expect("read"), 2e-3);
}

/// Four by four of one colour in KTX2, which is one block of sixteen bytes.
fn ktx2([r, g, b, a]: [u8; 4]) -> Vec<u8> {
    let mut out = b"\xabKTX 20\xbb\r\n\x1a\n".to_vec();
    let mut put = |numbers: &[u32]| out.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
    // No format of a graphics card's own; 4 by 4; one face, one level.
    put(&[0, 1, 4, 4, 0, 0, 1, 1, 0]);
    // Where it is described, and nothing else is.
    put(&[104, 44, 0, 0, 0, 0, 0, 0]);
    // The level: where, how long, and how long unpacked.
    put(&[160, 0, 16, 0, 16, 0]);
    // The description: UASTC, in sRGB, blocks of four by four, solid.
    put(&[44, 0, 2 | 40 << 16, 166 | 1 << 8 | 2 << 16]);
    put(&[3 | 3 << 8, 16, 0, 127 << 16 | 3 << 24, 0, 0, u32::MAX]);
    out.resize(160, 0);
    let mut block = 23u128;
    for (i, channel) in [r, g, b, a].into_iter().enumerate() {
        block |= u128::from(channel) << (5 + 8 * i);
    }
    out.extend(block.to_le_bytes());
    out
}

fn webp(colour: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(&colour, 1, 1, image::ExtendedColorType::Rgba8)
        .expect("written");
    out
}

/// The sheet with pictures, each in a texture that has it in an extension.
fn with_pictures(pictures: &[(&str, Vec<u8>)]) -> File {
    let mut file = plain();
    let names: Vec<&str> = pictures.iter().map(|p| p.0).collect();
    for list in ["images", "textures", "materials"] {
        file.root[list] = json!([]);
    }
    for (name, bytes) in pictures {
        let view = file.view(bytes);
        let kind = if name.contains("webp") {
            "image/webp"
        } else {
            "image/ktx2"
        };
        let image = file.push("images", json!({ "bufferView": view, "mimeType": kind }));
        let texture = json!({ "extensions": { *name: { "source": image } } });
        let texture = file.push("textures", texture);
        file.push(
            "materials",
            json!({ "pbrMetallicRoughness": { "baseColorTexture": { "index": texture } } }),
        );
    }
    file.root["extensionsUsed"] = json!(names);
    file.root["extensionsRequired"] = json!(names);
    file
}

#[test]
fn pictures_made_for_the_web_and_for_games() {
    let (red, blue) = ([200, 30, 20, 255], [10, 60, 220, 128]);
    let file = with_pictures(&[
        ("EXT_texture_webp", webp(red)),
        ("KHR_texture_basisu", ktx2(blue)),
    ]);
    let scene = file.read().expect("read");
    let shown = |m: usize| {
        let picture = scene.materials[m].base_color_texture.expect("a picture");
        &scene.images[picture]
    };
    assert_eq!(shown(0).pixels, red);
    assert_eq!((shown(1).width, shown(1).height), (4, 4));
    assert_eq!(shown(1).pixels, blue.repeat(16));
    assert!(scene.source.notes.is_empty(), "{:?}", scene.source.notes);

    // On its own as well, as a picture somebody opens.
    let space = kreate_scene::ColorSpace::Srgb;
    let image = kreate_io::load_image(&ktx2(blue), "tile", space).expect("read");
    assert_eq!((image.width(), image.height()), (4, 4));
    assert!(kreate_io::load_image(&ktx2(blue)[..90], "tile", space).is_err());
}

#[test]
fn a_picture_that_cannot_be_read_costs_the_picture_alone() {
    let file = with_pictures(&[
        ("EXT_texture_avif", b"not a picture at all".to_vec()),
        ("KHR_texture_basisu", ktx2([1; 4])[..120].to_vec()),
    ]);
    let scene = file.read().expect("read");
    assert_eq!(scene.meshes[0].faces.len(), 242);
    assert_eq!(scene.source.notes.len(), 2, "{:?}", scene.source.notes);
}

#[test]
fn a_few_bytes_are_not_a_billion_numbers() {
    let refused = |file: File| {
        let why = file.read().expect_err("not read");
        assert!(why.contains("not a readable glTF"), "{why}");
    };
    let how = "/bufferViews/0/extensions/EXT_meshopt_compression";
    for count in [1u64 << 28, 1 << 40, u64::MAX] {
        let mut file = by_meshopt("EXT_meshopt_compression");
        file.root.pointer_mut(how).expect("there")["count"] = json!(count);
        refused(file);
        let mut file = quantized();
        file.root["accessors"][0]["count"] = json!(count);
        refused(file);
    }
    // Noughts that are nowhere in the file, though they would fit in memory.
    let mut file = quantized();
    let accessor = file.root["accessors"][0].as_object_mut().expect("one");
    accessor.remove("bufferView");
    accessor.insert("count".into(), json!(1 << 26));
    refused(file);
    // Nor may one lot of them make room for a larger one.
    let mut file = quantized();
    for (index, times) in [(0, 1), (1, 2)] {
        let count = json!(file.bin.len() * times);
        let accessor = file.root["accessors"][index].as_object_mut().expect("one");
        accessor.remove("bufferView");
        accessor.insert("count".into(), count);
    }
    let why = file.read().expect_err("not read");
    assert!(why.contains("would not fit in memory"), "{why}");
    // One that is nowhere in the buffer.
    let mut file = by_meshopt("EXT_meshopt_compression");
    file.root.pointer_mut(how).expect("there")["byteOffset"] = json!(u64::MAX);
    refused(file);
    let mut file = by_draco();
    file.root["bufferViews"][0]["byteLength"] = json!(12);
    refused(file);
}

#[test]
fn a_damaged_file_is_read_or_refused() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut roll = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % most as u64) as usize
    };
    for file in [
        by_draco(),
        by_meshopt("KHR_meshopt_compression"),
        quantized(),
    ] {
        let good = file.glb();
        let json = good.len() - file.bin.len() - 8;
        for _ in 0..400 {
            let mut bad = good.clone();
            for _ in 0..1 + roll(3) {
                // In what is packed more than in what is said of it.
                let at = match roll(4) {
                    0 => 20 + roll(json - 20),
                    _ => json + 8 + roll(file.bin.len()),
                };
                bad[at] = match at < json {
                    true => b"0123456789 ,"[roll(12)],
                    false => roll(256) as u8,
                };
            }
            let _ = parse_gltf(&bad, &GltfOptions::default());
        }
    }
}
