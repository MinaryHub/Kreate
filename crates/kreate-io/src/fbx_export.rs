//! Binary FBX 7.4 exporter for Unity, Unreal Engine, Maya, Blender, and 3ds Max.
//!
//! Writes a self-contained FBX 7400 binary file from an [`ExportScene`]:
//! - **Meshes** (`Geometry`): n-gons preserved natively in `PolygonVertexIndex`,
//!   per-corner normals (respecting `CUSTOM_NORMAL` and `SHADE_SMOOTH`), UVs
//!   (`LayerElementUV`), and per-polygon material indices (`LayerElementMaterial`).
//! - **Materials & Textures**: Phong/PBR material parameters, and their pictures
//!   as embedded PNGs (`Video` + `Texture`), each connected to the property that
//!   Blender has it at: `DiffuseColor`, `NormalMap`, `EmissiveColor`,
//!   `Shininess` for the roughness and `ReflectionFactor` for the metal, and
//!   `TransparentColor` for a colour cut to the shape of its opacity. FBX has
//!   no word of its own for metal, nor for glass, which is a surface that is
//!   hardly there. Both are written a second time as Maya writes its standard
//!   surface, for the programs that read it.
//! - **Hierarchy**: full parent-child `Model` tree (`Mesh`, `LimbNode`, `Camera`,
//!   `Light`, `Null`) with XYZ Euler rotations matching FBX `RotationOrder = 0`.
//! - **Skinning**: `Deformer` (`Skin` + `Cluster`) with vertex weights and bind
//!   matrices (`Transform`, `TransformLink`), and the `BindPose` they make.
//! - **Animation**: `AnimationStack` / `AnimationLayer` / `AnimationCurveNode` /
//!   `AnimationCurve` tracks in FBX ticks (`46_186_158_000` ticks/sec).

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use flate2::{write::ZlibEncoder, Compression};
use glam::{DMat4, DQuat, EulerRot, Vec3};
use kreate_mesh::{attribute::names, MeshData};

use crate::ir::{
    ExportNode, ExportScene, ImportImage, ImportLightKind, ImportMaterial, ImportNodeData,
    LossyNote,
};

/// FBX binary format version written (7.4 — 32-bit record offsets, universally
/// supported by Autodesk FBX SDK, Unity, Unreal, Maya, 3ds Max, and Blender).
const FBX_VERSION: u32 = 7400;

/// FBX binary header magic (23 bytes, followed by 4-byte version).
const FBX_MAGIC: &[u8; 23] = b"Kaydara FBX Binary  \x00\x1a\x00";

/// Standard FBX 7400 footer magic bytes.
const FBX_FOOTER_MAGIC: [u8; 16] = [
    0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b,
];

/// Standard FBX 7400 footer ID bytes (arbitrary constant 16-byte sentinel).
const FBX_FOOTER_ID: [u8; 16] = [
    0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e,
];

/// When the file was made, and the id that goes with it.
///
/// Autodesk's reader holds these two and [`FBX_FOOTER_ID`] to one another by
/// a sum it has told nobody. This time and these numbers are known to agree:
/// Blender and Assimp write them in every file, and so does this.
const FBX_CREATED: &str = "1970-01-01 10:00:00:000";
const FBX_FILE_ID: [u8; 16] = [
    0x28, 0xb3, 0x2a, 0xeb, 0xb6, 0x24, 0xcc, 0xc2, 0xbf, 0xc8, 0xb0, 0x2a, 0xa9, 0x2b, 0xfc, 0xf1,
];

/// Who writes it.
const CREATOR: &str = concat!("Kreate ", env!("CARGO_PKG_VERSION"));

/// What Maya knows its standard surface by, among its kinds of material.
const STANDARD_SURFACE: i32 = i32::from_be_bytes(*b"STDS");

/// The film a camera's lens is told on, in millimetres: an ordinary one, since
/// the scene that is written has an angle and no film. USD's says the same.
const FILM_MM: [f64; 2] = [36.0, 24.0];

/// The `ApertureMode` in which the angle is what the lens gives on the film.
const BY_THE_LENS: i32 = 3;

/// FBX clock ticks per second.
const TICKS: f64 = 46_186_158_000.0;

/// Minimum array length at which binary FBX arrays are zlib-compressed.
const COMPRESS_THRESHOLD: usize = 128;

// --- Low-level binary FBX AST & encoder --------------------------------------

#[derive(Clone, Debug)]
enum Prop {
    Bool(u8),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Str(String),
    Raw(Vec<u8>),
    I32Arr(Vec<i32>),
    I64Arr(Vec<i64>),
    F32Arr(Vec<f32>),
    F64Arr(Vec<f64>),
}

impl Prop {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Prop::Bool(v) => {
                out.push(b'C');
                out.push(*v);
            }
            Prop::I32(v) => {
                out.push(b'I');
                out.extend_from_slice(&v.to_le_bytes());
            }
            Prop::I64(v) => {
                out.push(b'L');
                out.extend_from_slice(&v.to_le_bytes());
            }
            Prop::F32(v) => {
                out.push(b'F');
                out.extend_from_slice(&v.to_le_bytes());
            }
            Prop::F64(v) => {
                out.push(b'D');
                out.extend_from_slice(&v.to_le_bytes());
            }
            Prop::Str(s) => {
                out.push(b'S');
                out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                out.extend_from_slice(s.as_bytes());
            }
            Prop::Raw(b) => {
                out.push(b'R');
                out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                out.extend_from_slice(b);
            }
            Prop::I32Arr(arr) => {
                let mut raw = Vec::with_capacity(arr.len() * 4);
                for &v in arr {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
                write_array(out, b'i', arr.len(), &raw);
            }
            Prop::I64Arr(arr) => {
                let mut raw = Vec::with_capacity(arr.len() * 8);
                for &v in arr {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
                write_array(out, b'l', arr.len(), &raw);
            }
            Prop::F32Arr(arr) => {
                let mut raw = Vec::with_capacity(arr.len() * 4);
                for &v in arr {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
                write_array(out, b'f', arr.len(), &raw);
            }
            Prop::F64Arr(arr) => {
                let mut raw = Vec::with_capacity(arr.len() * 8);
                for &v in arr {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
                write_array(out, b'd', arr.len(), &raw);
            }
        }
    }
}

fn write_array(out: &mut Vec<u8>, code: u8, count: usize, raw: &[u8]) {
    out.push(code);
    out.extend_from_slice(&(count as u32).to_le_bytes());
    if count >= COMPRESS_THRESHOLD {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        if enc.write_all(raw).is_ok() {
            if let Ok(compressed) = enc.finish() {
                if compressed.len() < raw.len() {
                    out.extend_from_slice(&1u32.to_le_bytes());
                    out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
                    out.extend_from_slice(&compressed);
                    return;
                }
            }
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out.extend_from_slice(raw);
}

#[derive(Clone, Debug)]
struct Rec {
    name: &'static str,
    props: Vec<Prop>,
    children: Vec<Rec>,
    /// Emit a trailing 13-byte null record even if `children` is empty (standard
    /// for container blocks such as `Objects`, `Connections`, `Properties70`).
    force_block: bool,
}

impl Rec {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            props: Vec::new(),
            children: Vec::new(),
            force_block: false,
        }
    }

    fn with_props(name: &'static str, props: Vec<Prop>) -> Self {
        Self {
            name,
            props,
            children: Vec::new(),
            force_block: false,
        }
    }

    fn block(name: &'static str) -> Self {
        Self {
            name,
            props: Vec::new(),
            children: Vec::new(),
            force_block: true,
        }
    }

    fn push(&mut self, child: Rec) {
        self.children.push(child);
    }

    fn write(&self, out: &mut Vec<u8>) {
        let header_pos = out.len();
        // Reserve 3 * u32 + u8 name_len = 13 bytes.
        out.extend_from_slice(&[0u8; 13]);
        out.extend_from_slice(self.name.as_bytes());
        let props_start = out.len();
        for p in &self.props {
            p.write(out);
        }
        let props_len = (out.len() - props_start) as u32;
        if !self.children.is_empty() || self.force_block {
            for c in &self.children {
                c.write(out);
            }
            // Null terminator record for nested list (13 zero bytes in FBX 7400).
            out.extend_from_slice(&[0u8; 13]);
        }
        let end_offset = out.len() as u32;
        out[header_pos..header_pos + 4].copy_from_slice(&end_offset.to_le_bytes());
        out[header_pos + 4..header_pos + 8]
            .copy_from_slice(&(self.props.len() as u32).to_le_bytes());
        out[header_pos + 8..header_pos + 12].copy_from_slice(&props_len.to_le_bytes());
        out[header_pos + 12] = self.name.len() as u8;
    }
}

fn encode_fbx(roots: &[Rec]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(FBX_MAGIC);
    out.extend_from_slice(&FBX_VERSION.to_le_bytes());
    for r in roots {
        r.write(&mut out);
    }
    // Root-level null terminator record (13 bytes).
    out.extend_from_slice(&[0u8; 13]);
    // Standard FBX 7400 footer for Autodesk FBX SDK / Unity / Unreal / Blender.
    out.extend_from_slice(&FBX_FOOTER_ID);
    out.extend_from_slice(&[0u8; 4]);
    let pad = (16 - (out.len() % 16)) % 16;
    out.resize(out.len() + pad, 0);
    out.extend_from_slice(&FBX_VERSION.to_le_bytes());
    out.resize(out.len() + 120, 0);
    out.extend_from_slice(&FBX_FOOTER_MAGIC);
    out
}

/// Property70 helper: `P: name, type1, type2, flags, values...`
fn p70(name: &str, ty1: &str, ty2: &str, flags: &str, mut vals: Vec<Prop>) -> Rec {
    let mut props = Vec::with_capacity(4 + vals.len());
    props.push(Prop::Str(name.to_string()));
    props.push(Prop::Str(ty1.to_string()));
    props.push(Prop::Str(ty2.to_string()));
    props.push(Prop::Str(flags.to_string()));
    props.append(&mut vals);
    Rec::with_props("P", props)
}

/// An `AnimationCurve` through `values` at `times`, straight from each key to
/// the next.
///
/// The last three records say how it goes between them, one word here for all
/// of its keys. They look like something to leave out, and a reader that goes
/// by them - ufbx, which Blender and Godot open an FBX with - then opens
/// nothing of the file at all.
fn curve(id: i64, times: Vec<i64>, values: Vec<f32>) -> Rec {
    // Straight lines, and tangents that look after themselves should anyone
    // round them: what Blender writes.
    const STRAIGHT: i32 = 1 << 2 | 1 << 8 | 1 << 13 | 1 << 14;
    // No slopes of its own, and for the weights of the two tangents a third
    // each, as two numbers of ten-thousandths in the place of one.
    let tangents = vec![0.0, 0.0, f32::from_bits(0x0d05_0d05), 0.0];
    let keys = times.len() as i32;
    let first = values.first().copied().unwrap_or(0.0);
    let mut curve = Rec::with_props(
        "AnimationCurve",
        vec![
            Prop::I64(id),
            Prop::Str(fbx_name("", "AnimCurve")),
            Prop::Str(String::new()),
        ],
    );
    for (name, value) in [
        ("Default", Prop::F64(first as f64)),
        ("KeyVer", Prop::I32(4008)),
        ("KeyTime", Prop::I64Arr(times)),
        ("KeyValueFloat", Prop::F32Arr(values)),
        ("KeyAttrFlags", Prop::I32Arr(vec![STRAIGHT])),
        ("KeyAttrDataFloat", Prop::F32Arr(tangents)),
        ("KeyAttrRefCount", Prop::I32Arr(vec![keys])),
    ] {
        curve.push(Rec::with_props(name, vec![value]));
    }
    curve
}

/// A connection from one object to another.
fn joined(child: i64, parent: i64) -> Rec {
    Rec::with_props(
        "C",
        vec![Prop::Str("OO".into()), Prop::I64(child), Prop::I64(parent)],
    )
}

/// A connection from one object to a property of another.
fn joined_at(child: i64, parent: i64, property: &str) -> Rec {
    Rec::with_props(
        "C",
        vec![
            Prop::Str("OP".into()),
            Prop::I64(child),
            Prop::I64(parent),
            Prop::Str(property.into()),
        ],
    )
}

fn fbx_name(name: &str, class: &str) -> String {
    format!("{name}\x00\x01{class}")
}

/// Converts a quaternion to FBX XYZ Euler degrees (`RotationOrder = 0`,
/// where FBX computes `Rz * Ry * Rx`).
fn quat_to_fbx_euler_deg(q: DQuat) -> [f64; 3] {
    let (rz, ry, rx) = q.normalize().to_euler(EulerRot::ZYX);
    [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]
}

/// FBX's number for a frame rate, and the rate for the one that is any other
/// (`14`, which reads it beside it; the rest leave it at -1).
fn time_mode(fps: f64) -> (i32, f64) {
    const NAMED: [(f64, i32); 13] = [
        (120.0, 1),
        (100.0, 2),
        (60.0, 3),
        (50.0, 4),
        (48.0, 5),
        (30.0, 6),
        (30_000.0 / 1001.0, 9),
        (25.0, 10),
        (24.0, 11),
        (24_000.0 / 1001.0, 13),
        (96.0, 15),
        (72.0, 16),
        (60_000.0 / 1001.0, 17),
    ];
    match NAMED.iter().find(|(f, _)| (f - fps).abs() < 5e-3) {
        Some((_, mode)) => (*mode, -1.0),
        None => (14, fps),
    }
}

/// Whether a material is one that FBX's own words cannot say: there is none
/// for metal, and what they have for a surface that is seen through is not
/// read by all. One that is cut to a shape is, by its picture.
fn wants_more_words(m: &ImportMaterial, metal: f32) -> bool {
    let veil = m.alpha_clip.is_none() && m.base_color[3] < 1.0;
    veil || metal > 0.0 || m.transmission > 0.0
}

/// A material a second time, as a standard surface and the way Maya writes
/// its own: the numbers, under Maya's names, for the material to have beside
/// FBX's; and the two objects that say what each of them is to a shader.
///
/// Blender's importer goes by these, and with FBX's words alone made plastic
/// of a chrome and a wall of a window. What it takes otherwise than Maya
/// means it, the weight of the highlight, is left at what both have by
/// themselves.
fn standard_surface(
    m: &ImportMaterial,
    [rough, metal]: [f32; 2],
    [shader, table]: [i64; 2],
) -> (Vec<Rec>, [Rec; 2]) {
    let [r, g, b, alpha] = m.base_color;
    let number = |v: f32| vec![Prop::F32(v)];
    let colour = |c: [f32; 3]| c.map(|c| Prop::F64(c.into())).to_vec();
    let said = [
        ("Maya|base", "base", number(1.0)),
        ("Maya|baseColor", "base_color", colour([r, g, b])),
        (
            "Maya|specularRoughness",
            "specular_roughness",
            number(rough),
        ),
        ("Maya|specularIOR", "specular_IOR", number(m.ior)),
        ("Maya|metalness", "metalness", number(metal)),
        ("Maya|transmission", "transmission", number(m.transmission)),
        (
            "Maya|transmissionColor",
            "transmission_color",
            colour([r, g, b]),
        ),
        ("Maya|emission", "emission", number(m.emissive_strength)),
        (
            "Maya|emissionColor",
            "emission_color",
            colour(m.emissive.to_array()),
        ),
        ("Maya|opacity", "opacity", colour([alpha; 3])),
        ("Maya|normalCamera", "normalCamera", colour([1.0; 3])),
    ];

    let object = |kind: &'static str, id: i64, name: &str, words: &[(&str, &str)]| {
        let mut made = Rec::with_props(
            kind,
            vec![
                Prop::I64(id),
                Prop::Str(fbx_name(name, kind)),
                Prop::Str(String::new()),
            ],
        );
        made.push(Rec::with_props("Version", vec![Prop::I32(100)]));
        let mut props = Rec::block("Properties70");
        for (name, word) in words {
            let word = vec![Prop::Str((*word).into())];
            props.push(p70(name, "KString", "", "", word));
        }
        made.push(props);
        made
    };
    let implementation = object(
        "Implementation",
        shader,
        &format!("{}_Implementation", m.name),
        &[
            ("ShaderLanguage", "StandardSSL"),
            ("ShaderLanguageVersion", "1.0.1"),
            ("RenderAPI", "OSL"),
            ("RootBindingName", "root"),
        ],
    );
    let mut bindings = object(
        "BindingTable",
        table,
        "root",
        &[("TargetName", "root"), ("TargetType", "shader")],
    );

    let whole = |name: &str, n: i32| p70(name, "int", "Integer", "", vec![Prop::I32(n)]);
    let mut props = vec![
        p70("Maya", "Compound", "", "", Vec::new()),
        whole("Maya|TypeId", STANDARD_SURFACE),
    ];
    for (name, parameter, value) in said {
        let entry = [name, "FbxPropertyEntry", parameter, "FbxSemanticEntry"];
        let entry = entry.map(|s| Prop::Str(s.into()));
        bindings.push(Rec::with_props("Entry", entry.into()));
        let (kind, class) = match value.len() {
            1 => ("float", ""),
            _ => ("Vector3D", "Vector"),
        };
        props.push(p70(name, kind, class, "", value));
    }
    if m.normal_texture.is_some() {
        // Of directions, and not of heights.
        props.push(whole("Maya|normalCameraUsedAs", 1));
        let strength = vec![Prop::F64(m.normal_scale.into())];
        props.push(p70(
            "Maya|normalCameraFactor",
            "double",
            "Number",
            "",
            strength,
        ));
    }
    (props, [implementation, bindings])
}

/// What a picture's file is called where a program writes it out beside the
/// scene: a name that every system takes, and no other picture has.
fn picture_file(name: &str, taken: &mut HashSet<String>) -> String {
    let plain = |c: char| match c.is_control() || r#"\/:*?"<>|"#.contains(c) {
        true => '_',
        false => c,
    };
    let base: String = name.chars().map(plain).collect();
    let mut made = format!("{base}.png");
    let mut n = 1;
    while !taken.insert(made.to_lowercase()) {
        n += 1;
        made = format!("{base}_{n}.png");
    }
    made
}

/// Computes per-corner normals for a mesh, honouring `CUSTOM_NORMAL` when
/// present and `SHADE_SMOOTH` per face otherwise.
fn corner_normals(mesh: &MeshData) -> Vec<Vec3> {
    let nc = mesh.num_corners() as usize;
    if let Some(custom) = mesh.attributes().get_f32x3(names::CUSTOM_NORMAL) {
        if custom.len() == nc {
            // Resolved: a corner nobody gave one is stored as zero, and was
            // written as that, which is black.
            return mesh
                .resolved_corner_normals(crate::gltf_export::DEFAULT_AUTO_SMOOTH)
                .into_owned();
        }
    }
    let positions = mesh.positions();
    let nf = mesh.num_faces() as usize;
    let smooth = mesh.attributes().get_bool(names::SHADE_SMOOTH);
    let mut face_normals = Vec::with_capacity(nf);
    let mut vert_normals = vec![Vec3::ZERO; mesh.num_verts() as usize];
    for f in 0..nf {
        let ring = mesh.face_verts(f as u32);
        let mut n = Vec3::ZERO;
        for i in 0..ring.len() {
            let p = positions[ring[i] as usize];
            let q = positions[ring[(i + 1) % ring.len()] as usize];
            n += Vec3::new(
                (p.y - q.y) * (p.z + q.z),
                (p.z - q.z) * (p.x + q.x),
                (p.x - q.x) * (p.y + q.y),
            );
        }
        let n = n.normalize_or(Vec3::Z);
        face_normals.push(n);
        if smooth.and_then(|s| s.get(f)).copied().unwrap_or(false) {
            for &v in ring {
                vert_normals[v as usize] += n;
            }
        }
    }
    for vn in &mut vert_normals {
        *vn = vn.normalize_or(Vec3::Z);
    }
    let mut out = Vec::with_capacity(nc);
    for (f, &fnrm) in face_normals.iter().enumerate() {
        let is_smooth = smooth.and_then(|s| s.get(f)).copied().unwrap_or(false);
        for &v in mesh.face_verts(f as u32) {
            out.push(if is_smooth {
                vert_normals[v as usize]
            } else {
                fnrm
            });
        }
    }
    out
}

/// Computes world-space 4x4 matrices for every node in `nodes` (in Kreate space).
fn world_matrices(nodes: &[ExportNode]) -> Vec<DMat4> {
    let mut out = vec![DMat4::IDENTITY; nodes.len()];
    for (i, slot) in out.iter_mut().enumerate() {
        let mut m = DMat4::IDENTITY;
        let mut cur = Some(i);
        for _ in 0..=nodes.len() {
            let Some(idx) = cur else { break };
            let t = &nodes[idx].transform;
            let local = DMat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation);
            m = local * m;
            cur = nodes[idx].parent;
        }
        *slot = m;
    }
    out
}

/// Writes an [`ExportScene`] as a self-contained Binary FBX 7.4 (`.fbx`) file.
pub fn write_fbx(scene: &ExportScene<'_>) -> (Vec<u8>, Vec<LossyNote>) {
    let mut notes = Vec::new();
    let mut next_id: i64 = 1000;
    let mut alloc_id = || -> i64 {
        let id = next_id;
        next_id += 1;
        id
    };

    // Synthesize root nodes when caller passed a bare mesh list with no node hierarchy.
    let synth_nodes: Vec<ExportNode>;
    let nodes: &[ExportNode] = if scene.nodes.is_empty() && !scene.meshes.is_empty() {
        synth_nodes = scene
            .meshes
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                let mut n = ExportNode::new(name.clone());
                n.data = ImportNodeData::Mesh(i);
                n
            })
            .collect();
        &synth_nodes
    } else {
        &scene.nodes
    };

    // Identify joint nodes referenced by skins so they are emitted as `LimbNode`.
    let mut is_joint = vec![false; nodes.len()];
    for skin in &scene.skins {
        for &j in &skin.joints {
            if let Some(slot) = is_joint.get_mut(j) {
                *slot = true;
            }
        }
    }

    let mut objects = Rec::block("Objects");
    let mut connections = Rec::block("Connections");
    let mut counts = ObjectCounts::default();

    // --- 1. Embedded Textures & Materials ----------------------------------
    // The scene's pictures, and after them the roughness and the metal of
    // each that packs the two.
    let (amounts, greys) =
        crate::image_import::rough_and_metal(scene.materials.iter(), &scene.images);
    let images: Vec<&ImportImage> = scene.images.iter().chain(&greys).collect();
    let maps = scene.materials.iter().zip(&amounts);
    let maps: Vec<[(&str, Option<usize>); 14]> = maps
        .map(|(m, [rough, metal])| {
            let cut_out = m.base_color_texture.filter(|_| m.alpha_clip.is_some());
            let more = wants_more_words(m, metal.0);
            let again = |image: Option<usize>| image.filter(|_| more);
            let stain = m.base_color_texture.filter(|_| m.transmission > 0.0);
            [
                ("DiffuseColor", m.base_color_texture),
                ("TransparentColor", cut_out),
                ("NormalMap", m.normal_texture),
                ("EmissiveColor", m.emissive_texture),
                ("Shininess", rough.1),
                ("ShininessExponent", rough.1),
                ("ReflectionFactor", metal.1),
                // The same ones, for the standard surface.
                ("Maya|baseColor", again(m.base_color_texture)),
                ("Maya|transmissionColor", again(stain)),
                ("Maya|normalCamera", again(m.normal_texture)),
                ("Maya|emissionColor", again(m.emissive_texture)),
                ("Maya|specularRoughness", again(rough.1)),
                ("Maya|metalness", again(metal.1)),
                ("Maya|opacity", again(cut_out)),
            ]
        })
        .collect();
    let used = maps.iter().flatten().filter_map(|(_, image)| *image);
    let mut pngs = crate::image_import::pngs_of(&images, used);
    // Material index -> FBX Material ID.
    let mut mat_ids: Vec<i64> = Vec::with_capacity(scene.materials.len());
    // Image index -> Texture ID, once a material has had it.
    let mut image_tex_ids: Vec<Option<i64>> = vec![None; images.len()];
    let mut files: HashSet<String> = HashSet::new();

    for ((mat, [rough, metal]), maps) in scene.materials.iter().zip(&amounts).zip(&maps) {
        let mat_id = alloc_id();
        mat_ids.push(mat_id);
        counts.material += 1;

        let (opacity, through) = mat.solidity(&scene.images);
        let opacity = opacity as f64;
        // Exact inverse of `fbx::parse_fbx` roughness formula:
        // roughness = 1 - sqrt(shininess) / 10  =>  shininess = ((1 - roughness) * 10)^2
        let shininess = ((1.0 - rough.0.clamp(0.0, 1.0) as f64) * 10.0).powi(2);

        let mut props = Rec::block("Properties70");
        props.push(p70(
            "DiffuseColor",
            "Color",
            "",
            "A",
            vec![
                Prop::F64(mat.base_color[0] as f64),
                Prop::F64(mat.base_color[1] as f64),
                Prop::F64(mat.base_color[2] as f64),
            ],
        ));
        props.push(p70(
            "DiffuseFactor",
            "Number",
            "",
            "A",
            vec![Prop::F64(1.0)],
        ));
        props.push(p70("Opacity", "Number", "", "A", vec![Prop::F64(opacity)]));
        props.push(p70(
            "TransparencyFactor",
            "Number",
            "",
            "A",
            vec![Prop::F64(1.0 - opacity)],
        ));
        // Some programs go by this colour times the number above, and where
        // it is not said it is black: solid, whatever the number.
        if opacity < 1.0 && mat.alpha_clip.is_none() {
            let through = through.to_array().map(|c| Prop::F64(c as f64));
            props.push(p70("TransparentColor", "Color", "", "A", through.into()));
        }
        props.push(p70(
            "EmissiveColor",
            "Color",
            "",
            "A",
            vec![
                Prop::F64(mat.emissive.x as f64),
                Prop::F64(mat.emissive.y as f64),
                Prop::F64(mat.emissive.z as f64),
            ],
        ));
        props.push(p70(
            "EmissiveFactor",
            "Number",
            "",
            "A",
            vec![Prop::F64(mat.emissive_strength as f64)],
        ));
        props.push(p70(
            "ShininessExponent",
            "Number",
            "",
            "A",
            vec![Prop::F64(shininess)],
        ));
        props.push(p70(
            "Shininess",
            "Number",
            "",
            "A",
            vec![Prop::F64(shininess)],
        ));
        props.push(p70(
            "ReflectionFactor",
            "Number",
            "",
            "A",
            vec![Prop::F64(metal.0.clamp(0.0, 1.0) as f64)],
        ));
        if mat.normal_texture.is_some() {
            props.push(p70(
                "BumpFactor",
                "double",
                "Number",
                "",
                vec![Prop::F64(mat.normal_scale as f64)],
            ));
        }
        if mat.occlusion_texture.is_some() {
            notes.push(LossyNote::Unsupported {
                what: format!("{}: FBX has nowhere for an occlusion picture", mat.name),
            });
        }
        let shader = wants_more_words(mat, metal.0).then(|| {
            let ids = [alloc_id(), alloc_id()];
            counts.shader += 1;
            connections.push(joined(mat_id, ids[0]));
            connections.push(joined(ids[1], ids[0]));
            let (more, objects) = standard_surface(mat, [rough.0, metal.0], ids);
            props.children.extend(more);
            objects
        });

        let mut mrec = Rec::with_props(
            "Material",
            vec![
                Prop::I64(mat_id),
                Prop::Str(fbx_name(&mat.name, "Material")),
                Prop::Str(String::new()),
            ],
        );
        mrec.push(Rec::with_props("Version", vec![Prop::I32(102)]));
        mrec.push(Rec::with_props(
            "ShadingModel",
            vec![Prop::Str("Phong".into())],
        ));
        mrec.push(Rec::with_props("MultiLayer", vec![Prop::I32(0)]));
        mrec.push(props);
        objects.push(mrec);
        objects.children.extend(shader.into_iter().flatten());

        for (property, image) in maps {
            let Some(i) = image.filter(|i| *i < images.len()) else {
                continue;
            };
            if let Some(png) = pngs[i].take() {
                let vid_id = alloc_id();
                let tid = alloc_id();
                counts.video += 1;
                counts.texture += 1;
                let name = &images[i].name;
                let filename = picture_file(name, &mut files);

                let mut vrec = Rec::with_props(
                    "Video",
                    vec![
                        Prop::I64(vid_id),
                        Prop::Str(fbx_name(name, "Video")),
                        Prop::Str("Clip".into()),
                    ],
                );
                vrec.push(Rec::with_props("Type", vec![Prop::Str("Clip".into())]));
                vrec.push(Rec::with_props("UseMipMap", vec![Prop::I32(0)]));
                vrec.push(Rec::with_props(
                    "Filename",
                    vec![Prop::Str(filename.clone())],
                ));
                vrec.push(Rec::with_props(
                    "RelativeFilename",
                    vec![Prop::Str(filename.clone())],
                ));
                vrec.push(Rec::with_props("Content", vec![Prop::Raw(png)]));
                objects.push(vrec);

                let mut trec = Rec::with_props(
                    "Texture",
                    vec![
                        Prop::I64(tid),
                        Prop::Str(fbx_name(name, "Texture")),
                        Prop::Str(String::new()),
                    ],
                );
                trec.push(Rec::with_props(
                    "Type",
                    vec![Prop::Str("TextureVideoClip".into())],
                ));
                trec.push(Rec::with_props("Version", vec![Prop::I32(202)]));
                trec.push(Rec::with_props(
                    "TextureName",
                    vec![Prop::Str(fbx_name(name, "Texture"))],
                ));
                trec.push(Rec::with_props(
                    "FileName",
                    vec![Prop::Str(filename.clone())],
                ));
                trec.push(Rec::with_props(
                    "RelativeFilename",
                    vec![Prop::Str(filename)],
                ));
                objects.push(trec);

                connections.push(Rec::with_props(
                    "C",
                    vec![Prop::Str("OO".into()), Prop::I64(vid_id), Prop::I64(tid)],
                ));
                image_tex_ids[i] = Some(tid);
            }
            if let Some(tid) = image_tex_ids[i] {
                connections.push(Rec::with_props(
                    "C",
                    vec![
                        Prop::Str("OP".into()),
                        Prop::I64(tid),
                        Prop::I64(mat_id),
                        Prop::Str((*property).into()),
                    ],
                ));
            }
        }
    }

    // --- 2. Geometries (one per ExportScene::meshes entry) -----------------
    // Per mesh: (Geometry ID, ordered list of scene material indices attached to models wearing this mesh).
    let mut geom_ids: Vec<(i64, Vec<usize>)> = Vec::with_capacity(scene.meshes.len());
    for (mesh_idx, (mesh_name, mesh)) in scene.meshes.iter().enumerate() {
        let gid = alloc_id();
        counts.geometry += 1;

        let mut verts = Vec::with_capacity(mesh.num_verts() as usize * 3);
        for p in mesh.positions() {
            verts.push(p.x as f64);
            verts.push(p.y as f64);
            verts.push(p.z as f64);
        }

        let nf = mesh.num_faces() as usize;
        let mut poly_indices = Vec::with_capacity(mesh.num_corners() as usize);
        for f in 0..nf {
            let ring = mesh.face_verts(f as u32);
            if ring.len() < 3 {
                continue;
            }
            for (k, &v) in ring.iter().enumerate() {
                let idx = v as i32;
                poly_indices.push(if k + 1 == ring.len() { !idx } else { idx });
            }
        }

        let mut grec = Rec::with_props(
            "Geometry",
            vec![
                Prop::I64(gid),
                Prop::Str(fbx_name(mesh_name, "Geometry")),
                Prop::Str("Mesh".into()),
            ],
        );
        grec.push(Rec::with_props("Vertices", vec![Prop::F64Arr(verts)]));
        grec.push(Rec::with_props(
            "PolygonVertexIndex",
            vec![Prop::I32Arr(poly_indices)],
        ));
        grec.push(Rec::with_props("GeometryVersion", vec![Prop::I32(124)]));

        // Normals (ByPolygonVertex / Direct).
        let normals = corner_normals(mesh);
        let mut n_flat = Vec::with_capacity(normals.len() * 3);
        for n in &normals {
            n_flat.push(n.x as f64);
            n_flat.push(n.y as f64);
            n_flat.push(n.z as f64);
        }
        let mut le_normal = Rec::with_props("LayerElementNormal", vec![Prop::I32(0)]);
        le_normal.push(Rec::with_props("Version", vec![Prop::I32(101)]));
        le_normal.push(Rec::with_props("Name", vec![Prop::Str(String::new())]));
        le_normal.push(Rec::with_props(
            "MappingInformationType",
            vec![Prop::Str("ByPolygonVertex".into())],
        ));
        le_normal.push(Rec::with_props(
            "ReferenceInformationType",
            vec![Prop::Str("Direct".into())],
        ));
        le_normal.push(Rec::with_props("Normals", vec![Prop::F64Arr(n_flat)]));
        grec.push(le_normal);

        // UVs (ByPolygonVertex / Direct) if present.
        let has_uv = mesh
            .attributes()
            .get_f32x2(names::UV)
            .is_some_and(|u| u.len() == mesh.num_corners() as usize && !u.is_empty());
        if let Some(uvs) = mesh.attributes().get_f32x2(names::UV).filter(|_| has_uv) {
            let mut uv_flat = Vec::with_capacity(uvs.len() * 2);
            for uv in uvs {
                uv_flat.push(uv.x as f64);
                uv_flat.push(uv.y as f64);
            }
            let mut le_uv = Rec::with_props("LayerElementUV", vec![Prop::I32(0)]);
            le_uv.push(Rec::with_props("Version", vec![Prop::I32(101)]));
            le_uv.push(Rec::with_props("Name", vec![Prop::Str("UVMap".into())]));
            le_uv.push(Rec::with_props(
                "MappingInformationType",
                vec![Prop::Str("ByPolygonVertex".into())],
            ));
            le_uv.push(Rec::with_props(
                "ReferenceInformationType",
                vec![Prop::Str("Direct".into())],
            ));
            le_uv.push(Rec::with_props("UV", vec![Prop::F64Arr(uv_flat)]));
            grec.push(le_uv);
        }

        // Per-polygon materials mapped to a compact list of unique scene materials
        // attached to the wearing Model(s).
        let mut attached_mats: Vec<usize> = Vec::new();
        let mut face_mat_local: Vec<i32> = Vec::with_capacity(nf);
        let face_slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        for f in 0..nf {
            if mesh.face_verts(f as u32).len() < 3 {
                continue;
            }
            let slot = face_slots.and_then(|s| s.get(f)).copied().unwrap_or(0);
            if let Some(mat_idx) = scene.material_of(mesh_idx, slot) {
                if mat_idx < mat_ids.len() {
                    let local = match attached_mats.iter().position(|&m| m == mat_idx) {
                        Some(pos) => pos as i32,
                        None => {
                            attached_mats.push(mat_idx);
                            (attached_mats.len() - 1) as i32
                        }
                    };
                    face_mat_local.push(local);
                } else {
                    face_mat_local.push(0);
                }
            } else {
                face_mat_local.push(0);
            }
        }
        let has_mat = !attached_mats.is_empty();
        if has_mat {
            let mut le_mat = Rec::with_props("LayerElementMaterial", vec![Prop::I32(0)]);
            le_mat.push(Rec::with_props("Version", vec![Prop::I32(101)]));
            le_mat.push(Rec::with_props("Name", vec![Prop::Str(String::new())]));
            le_mat.push(Rec::with_props(
                "MappingInformationType",
                vec![Prop::Str("ByPolygon".into())],
            ));
            le_mat.push(Rec::with_props(
                "ReferenceInformationType",
                vec![Prop::Str("IndexToDirect".into())],
            ));
            le_mat.push(Rec::with_props(
                "Materials",
                vec![Prop::I32Arr(face_mat_local)],
            ));
            grec.push(le_mat);
        }

        // Layer 0 descriptor referencing active layer elements.
        let mut layer = Rec::with_props("Layer", vec![Prop::I32(0)]);
        layer.push(Rec::with_props("Version", vec![Prop::I32(100)]));
        for (ty, active) in [
            ("LayerElementNormal", true),
            ("LayerElementUV", has_uv),
            ("LayerElementMaterial", has_mat),
        ] {
            if active {
                let mut le = Rec::new("LayerElement");
                le.push(Rec::with_props("Type", vec![Prop::Str(ty.into())]));
                le.push(Rec::with_props("TypedIndex", vec![Prop::I32(0)]));
                layer.push(le);
            }
        }
        grec.push(layer);

        objects.push(grec);
        geom_ids.push((gid, attached_mats));
    }

    // --- 3. Models, Cameras, Lights, Joints --------------------------------
    let mut model_ids: Vec<i64> = Vec::with_capacity(nodes.len());
    for (node_idx, node) in nodes.iter().enumerate() {
        let mid = alloc_id();
        model_ids.push(mid);
        counts.model += 1;

        let subclass = match node.data {
            ImportNodeData::Mesh(_) => "Mesh",
            ImportNodeData::Camera(_) => "Camera",
            ImportNodeData::Light(_) => "Light",
            ImportNodeData::Empty if is_joint[node_idx] => "LimbNode",
            ImportNodeData::Empty => "Null",
        };

        // Compensate FBX camera (+X) and light (-Y) local aim axes relative to
        // Kreate/glTF (-Z) so external FBX viewers and parse_fbx both match.
        let rot = match node.data {
            ImportNodeData::Camera(_) => {
                node.transform.rotation * DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)
            }
            ImportNodeData::Light(_) => {
                node.transform.rotation * DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2)
            }
            _ => node.transform.rotation,
        };
        let euler_deg = quat_to_fbx_euler_deg(rot);
        let t = node.transform.translation;
        let s = node.transform.scale;

        let mut props = Rec::block("Properties70");
        props.push(p70(
            "Lcl Translation",
            "Lcl Translation",
            "",
            "A",
            vec![Prop::F64(t.x), Prop::F64(t.y), Prop::F64(t.z)],
        ));
        props.push(p70(
            "Lcl Rotation",
            "Lcl Rotation",
            "",
            "A",
            vec![
                Prop::F64(euler_deg[0]),
                Prop::F64(euler_deg[1]),
                Prop::F64(euler_deg[2]),
            ],
        ));
        props.push(p70(
            "Lcl Scaling",
            "Lcl Scaling",
            "",
            "A",
            vec![Prop::F64(s.x), Prop::F64(s.y), Prop::F64(s.z)],
        ));
        props.push(p70("RotationOrder", "enum", "", "", vec![Prop::I32(0)]));

        let mut mrec = Rec::with_props(
            "Model",
            vec![
                Prop::I64(mid),
                Prop::Str(fbx_name(&node.name, "Model")),
                Prop::Str(subclass.into()),
            ],
        );
        mrec.push(Rec::with_props("Version", vec![Prop::I32(232)]));
        mrec.push(props);
        mrec.push(Rec::with_props("Shading", vec![Prop::Bool(1)]));
        mrec.push(Rec::with_props(
            "Culling",
            vec![Prop::Str("CullingOff".into())],
        ));
        objects.push(mrec);

        match node.data {
            ImportNodeData::Mesh(mesh_idx) => {
                if let Some((gid, attached_mats)) = geom_ids.get(mesh_idx) {
                    connections.push(Rec::with_props(
                        "C",
                        vec![Prop::Str("OO".into()), Prop::I64(*gid), Prop::I64(mid)],
                    ));
                    for &mat_idx in attached_mats {
                        if let Some(&mat_id) = mat_ids.get(mat_idx) {
                            connections.push(Rec::with_props(
                                "C",
                                vec![Prop::Str("OO".into()), Prop::I64(mat_id), Prop::I64(mid)],
                            ));
                        }
                    }
                }
            }
            ImportNodeData::Camera(cam_idx) => {
                if let Some(cam) = scene.cameras.get(cam_idx) {
                    let attr_id = alloc_id();
                    counts.node_attribute += 1;
                    let mut cprops = Rec::block("Properties70");
                    let is_ortho = cam.fov_y.is_none();
                    cprops.push(p70(
                        "CameraProjectionType",
                        "enum",
                        "",
                        "",
                        vec![Prop::I32(if is_ortho { 1 } else { 0 })],
                    ));
                    if let Some(fov) = cam.fov_y {
                        cprops.push(p70(
                            "FieldOfViewY",
                            "FieldOfViewY",
                            "",
                            "A",
                            vec![Prop::F64((fov as f64).to_degrees())],
                        ));
                    }
                    // The same angle as a lens before a film, which is what
                    // most programs take: Blender had a lens of nothing, and
                    // saw only sky. An orthographic camera has no angle, and
                    // gets an ordinary lens for a program that keeps one.
                    let [wide, high] = FILM_MM;
                    let lens = cam
                        .fov_y
                        .map_or(50.0, |fov| high * 0.5 / (fov as f64 * 0.5).tan());
                    let film = |name: &str, mm: f64| {
                        p70(name, "double", "Number", "", vec![Prop::F64(mm / 25.4)])
                    };
                    cprops.push(film("FilmWidth", wide));
                    cprops.push(film("FilmHeight", high));
                    cprops.push(p70(
                        "FilmAspectRatio",
                        "double",
                        "Number",
                        "",
                        vec![Prop::F64(wide / high)],
                    ));
                    cprops.push(p70(
                        "ApertureMode",
                        "enum",
                        "",
                        "",
                        vec![Prop::I32(BY_THE_LENS)],
                    ));
                    cprops.push(p70("FocalLength", "Number", "", "A", vec![Prop::F64(lens)]));
                    if let Some(w) = cam.ortho_width {
                        cprops.push(p70(
                            "OrthoZoom",
                            "double",
                            "Number",
                            "",
                            vec![Prop::F64(w as f64)],
                        ));
                    }
                    cprops.push(p70(
                        "NearPlane",
                        "double",
                        "Number",
                        "",
                        vec![Prop::F64(cam.clip_near as f64)],
                    ));
                    if let Some(far) = cam.clip_far {
                        cprops.push(p70(
                            "FarPlane",
                            "double",
                            "Number",
                            "",
                            vec![Prop::F64(far as f64)],
                        ));
                    }
                    let mut arec = Rec::with_props(
                        "NodeAttribute",
                        vec![
                            Prop::I64(attr_id),
                            Prop::Str(fbx_name(&cam.name, "NodeAttribute")),
                            Prop::Str("Camera".into()),
                        ],
                    );
                    arec.push(cprops);
                    arec.push(Rec::with_props(
                        "TypeFlags",
                        vec![Prop::Str("Camera".into())],
                    ));
                    objects.push(arec);
                    connections.push(Rec::with_props(
                        "C",
                        vec![Prop::Str("OO".into()), Prop::I64(attr_id), Prop::I64(mid)],
                    ));
                }
            }
            ImportNodeData::Light(light_idx) => {
                if let Some(light) = scene.lights.get(light_idx) {
                    let attr_id = alloc_id();
                    counts.node_attribute += 1;
                    let mut lprops = Rec::block("Properties70");
                    let (lt, intensity) = match light.kind {
                        ImportLightKind::Directional => (1, (light.intensity as f64) * 0.1),
                        ImportLightKind::Spot { .. } => (2, light.intensity as f64),
                        ImportLightKind::Point => (0, light.intensity as f64),
                        ImportLightKind::Area { .. } => (3, light.intensity as f64),
                    };
                    lprops.push(p70("LightType", "enum", "", "", vec![Prop::I32(lt)]));
                    lprops.push(p70(
                        "Color",
                        "Color",
                        "",
                        "A",
                        vec![
                            Prop::F64(light.color[0] as f64),
                            Prop::F64(light.color[1] as f64),
                            Prop::F64(light.color[2] as f64),
                        ],
                    ));
                    lprops.push(p70(
                        "Intensity",
                        "Number",
                        "",
                        "A",
                        vec![Prop::F64(intensity)],
                    ));
                    if let ImportLightKind::Spot { inner, outer } = light.kind {
                        lprops.push(p70(
                            "InnerAngle",
                            "Number",
                            "",
                            "A",
                            vec![Prop::F64((inner as f64 * 2.0).to_degrees())],
                        ));
                        lprops.push(p70(
                            "OuterAngle",
                            "Number",
                            "",
                            "A",
                            vec![Prop::F64((outer as f64 * 2.0).to_degrees())],
                        ));
                    }
                    let mut arec = Rec::with_props(
                        "NodeAttribute",
                        vec![
                            Prop::I64(attr_id),
                            Prop::Str(fbx_name(&light.name, "NodeAttribute")),
                            Prop::Str("Light".into()),
                        ],
                    );
                    arec.push(lprops);
                    arec.push(Rec::with_props(
                        "TypeFlags",
                        vec![Prop::Str("Light".into())],
                    ));
                    objects.push(arec);
                    connections.push(Rec::with_props(
                        "C",
                        vec![Prop::Str("OO".into()), Prop::I64(attr_id), Prop::I64(mid)],
                    ));
                }
            }
            ImportNodeData::Empty if is_joint[node_idx] => {
                let attr_id = alloc_id();
                counts.node_attribute += 1;
                let mut arec = Rec::with_props(
                    "NodeAttribute",
                    vec![
                        Prop::I64(attr_id),
                        Prop::Str(fbx_name(&node.name, "NodeAttribute")),
                        Prop::Str("LimbNode".into()),
                    ],
                );
                arec.push(Rec::with_props(
                    "TypeFlags",
                    vec![Prop::Str("Skeleton".into())],
                ));
                objects.push(arec);
                connections.push(Rec::with_props(
                    "C",
                    vec![Prop::Str("OO".into()), Prop::I64(attr_id), Prop::I64(mid)],
                ));
            }
            ImportNodeData::Empty => {}
        }
    }

    // Parent-child model connections (roots attach to Scene Root = 0).
    for (idx, node) in nodes.iter().enumerate() {
        let parent_id = node
            .parent
            .and_then(|p| model_ids.get(p).copied())
            .unwrap_or(0);
        connections.push(Rec::with_props(
            "C",
            vec![
                Prop::Str("OO".into()),
                Prop::I64(model_ids[idx]),
                Prop::I64(parent_id),
            ],
        ));
    }

    // --- 4. Skinning Deformers (Skin + Cluster) ----------------------------
    let world = world_matrices(nodes);
    let mut skinned_geoms = Vec::new();
    // Where the skinned meshes and their bones were when they were bound.
    let mut bound: BTreeMap<usize, DMat4> = BTreeMap::new();
    for (node_idx, node) in nodes.iter().enumerate() {
        let (ImportNodeData::Mesh(mesh_idx), Some(skin_idx)) = (node.data, node.skin) else {
            continue;
        };
        if skinned_geoms.contains(&mesh_idx) {
            continue;
        }
        let (Some((gid, _)), Some((_, mesh)), Some(skin)) = (
            geom_ids.get(mesh_idx),
            scene.meshes.get(mesh_idx),
            scene.skins.get(skin_idx),
        ) else {
            continue;
        };
        skinned_geoms.push(mesh_idx);

        let skin_id = alloc_id();
        counts.deformer += 1;
        let mut srec = Rec::with_props(
            "Deformer",
            vec![
                Prop::I64(skin_id),
                Prop::Str(fbx_name(&skin.name, "Deformer")),
                Prop::Str("Skin".into()),
            ],
        );
        srec.push(Rec::with_props("Version", vec![Prop::I32(101)]));
        srec.push(Rec::with_props("Link_DeformAcuracy", vec![Prop::F64(50.0)]));
        objects.push(srec);
        connections.push(Rec::with_props(
            "C",
            vec![Prop::Str("OO".into()), Prop::I64(skin_id), Prop::I64(*gid)],
        ));

        let mesh_world = world[node_idx];
        bound.insert(node_idx, mesh_world);
        // What the bones hang from: the armature.
        let mut rig = skin.joints.first().copied();
        while let Some(joint) = rig.filter(|j| is_joint.get(*j) == Some(&true)) {
            rig = nodes[joint].parent;
        }
        let rig_world = rig.and_then(|r| world.get(r)).copied().unwrap_or_default();
        for (j_pos, (&joint_node, joint_name)) in
            skin.joints.iter().zip(&skin.joint_names).enumerate()
        {
            let Some(&bone_mid) = model_ids.get(joint_node) else {
                continue;
            };
            let layer_name = format!("weight:{joint_name}");
            let mut indexes = Vec::new();
            let mut weights = Vec::new();
            if let Some(ws) = mesh.attributes().get_f32(&layer_name) {
                for (vi, &w) in ws.iter().enumerate() {
                    if w > 1e-6 {
                        indexes.push(vi as i32);
                        weights.push(w as f64);
                    }
                }
            }
            let cluster_id = alloc_id();
            counts.deformer += 1;

            // `parse_fbx` computes `inverse_bind = TransformLink.inverse() * mesh_world`,
            // so `TransformLink = mesh_world * inverse_bind.inverse()`.
            let inv_bind = skin
                .inverse_bind
                .get(j_pos)
                .map(|a| DMat4::from(*a))
                .unwrap_or_else(|| world[joint_node].inverse() * mesh_world);
            let link_world = mesh_world * inv_bind.inverse();
            bound.entry(joint_node).or_insert(link_world);

            let mut crec = Rec::with_props(
                "Deformer",
                vec![
                    Prop::I64(cluster_id),
                    Prop::Str(fbx_name(joint_name, "SubDeformer")),
                    Prop::Str("Cluster".into()),
                ],
            );
            crec.push(Rec::with_props("Version", vec![Prop::I32(100)]));
            crec.push(Rec::with_props(
                "UserData",
                vec![Prop::Str(String::new()), Prop::Str(String::new())],
            ));
            if !indexes.is_empty() {
                crec.push(Rec::with_props("Indexes", vec![Prop::I32Arr(indexes)]));
                crec.push(Rec::with_props("Weights", vec![Prop::F64Arr(weights)]));
            }
            // The mesh as the bone has it, and not as the world does, whatever
            // the SDK's `GetTransformMatrix` says of it: read as the world's,
            // Blender twisted every character by its own bones.
            crec.push(Rec::with_props(
                "Transform",
                vec![Prop::F64Arr(inv_bind.to_cols_array().to_vec())],
            ));
            crec.push(Rec::with_props(
                "TransformLink",
                vec![Prop::F64Arr(link_world.to_cols_array().to_vec())],
            ));
            // Blender's older importer asks where the armature was, too: a
            // character that had been moved or scaled came in without it.
            crec.push(Rec::with_props(
                "TransformAssociateModel",
                vec![Prop::F64Arr(rig_world.to_cols_array().to_vec())],
            ));
            objects.push(crec);

            connections.push(Rec::with_props(
                "C",
                vec![
                    Prop::Str("OO".into()),
                    Prop::I64(cluster_id),
                    Prop::I64(skin_id),
                ],
            ));
            connections.push(Rec::with_props(
                "C",
                vec![
                    Prop::Str("OO".into()),
                    Prop::I64(bone_mid),
                    Prop::I64(cluster_id),
                ],
            ));
        }
    }

    // The same in one place, with all that the bones and the meshes hang from:
    // what Maya and 3ds Max go back to as the bind pose.
    for mut above in bound.keys().copied().collect::<Vec<_>>() {
        while let Some(parent) = nodes[above].parent.filter(|p| !bound.contains_key(p)) {
            let Some(at) = world.get(parent) else { break };
            bound.insert(parent, *at);
            above = parent;
        }
    }
    if !bound.is_empty() {
        counts.pose += 1;
        let mut pose = Rec::with_props(
            "Pose",
            vec![
                Prop::I64(alloc_id()),
                Prop::Str(fbx_name("BindPose", "Pose")),
                Prop::Str("BindPose".into()),
            ],
        );
        pose.push(Rec::with_props("Type", vec![Prop::Str("BindPose".into())]));
        pose.push(Rec::with_props("Version", vec![Prop::I32(100)]));
        let count = bound.len() as i32;
        pose.push(Rec::with_props("NbPoseNodes", vec![Prop::I32(count)]));
        for (node, at) in &bound {
            let mut one = Rec::new("PoseNode");
            one.push(Rec::with_props("Node", vec![Prop::I64(model_ids[*node])]));
            let at = at.to_cols_array().to_vec();
            one.push(Rec::with_props("Matrix", vec![Prop::F64Arr(at)]));
            pose.push(one);
        }
        objects.push(pose);
    }

    // --- 4b. Shape keys (BlendShape + BlendShapeChannel + Shape) -----------
    // Per node: its mesh's channels, in the order its weights are.
    let mut shape_channels: Vec<Vec<i64>> = vec![Vec::new(); nodes.len()];
    for (mesh_idx, targets) in scene.morph_targets.iter().enumerate() {
        let (Some((gid, _)), Some((mesh_name, mesh))) =
            (geom_ids.get(mesh_idx), scene.meshes.get(mesh_idx))
        else {
            continue;
        };
        if targets.is_empty() {
            continue;
        }
        let wearers: Vec<usize> = (0..nodes.len())
            .filter(|i| matches!(nodes[*i].data, ImportNodeData::Mesh(m) if m == mesh_idx))
            .collect();
        // The weights are the mesh's here, not each object's: what the first
        // one has them at is what they all get.
        let weights = wearers
            .first()
            .map(|i| nodes[*i].morph_weights.clone())
            .unwrap_or_default();
        if wearers.iter().any(|i| nodes[*i].morph_weights != weights) {
            notes.push(LossyNote::Unsupported {
                what: format!(
                    "FBX keeps shape keys' values with the mesh: every object sharing \"{mesh_name}\" gets the first one's"
                ),
            });
        }
        let blend_id = alloc_id();
        counts.deformer += 1;
        let mut blend = Rec::with_props(
            "Deformer",
            vec![
                Prop::I64(blend_id),
                Prop::Str(fbx_name(mesh_name, "Deformer")),
                Prop::Str("BlendShape".into()),
            ],
        );
        blend.push(Rec::with_props("Version", vec![Prop::I32(100)]));
        objects.push(blend);
        connections.push(joined(blend_id, *gid));

        let mut channels = Vec::with_capacity(targets.len());
        for (n, target) in targets.iter().enumerate() {
            let percent = weights.get(n).copied().unwrap_or(0.0) as f64 * 100.0;
            let (channel_id, shape_id) = (alloc_id(), alloc_id());
            counts.deformer += 1;
            counts.geometry += 1;
            let mut props = Rec::block("Properties70");
            props.push(p70(
                "DeformPercent",
                "Number",
                "",
                "A",
                vec![Prop::F64(percent)],
            ));
            let mut channel = Rec::with_props(
                "Deformer",
                vec![
                    Prop::I64(channel_id),
                    Prop::Str(fbx_name(target, "SubDeformer")),
                    Prop::Str("BlendShapeChannel".into()),
                ],
            );
            channel.push(Rec::with_props("Version", vec![Prop::I32(100)]));
            channel.push(Rec::with_props("DeformPercent", vec![Prop::F64(percent)]));
            channel.push(Rec::with_props(
                "FullWeights",
                vec![Prop::F64Arr(vec![100.0])],
            ));
            channel.push(props);
            objects.push(channel);
            connections.push(joined(channel_id, blend_id));

            // Only the points the shape moves.
            let layer = mesh
                .attributes()
                .get_f32x3(&kreate_scene::shape::layer(target));
            let mut indexes = Vec::new();
            let mut offsets = Vec::new();
            for (i, o) in layer.into_iter().flatten().enumerate() {
                if o.length_squared() > 1e-14 {
                    indexes.push(i as i32);
                    offsets.extend(o.to_array().map(f64::from));
                }
            }
            // A shape of no points is refused by some readers, Blender's
            // among them.
            if indexes.is_empty() {
                indexes.push(0);
                offsets.extend([0.0; 3]);
            }
            let mut shape = Rec::with_props(
                "Geometry",
                vec![
                    Prop::I64(shape_id),
                    Prop::Str(fbx_name(target, "Geometry")),
                    Prop::Str("Shape".into()),
                ],
            );
            shape.push(Rec::with_props("Version", vec![Prop::I32(100)]));
            shape.push(Rec::with_props("Indexes", vec![Prop::I32Arr(indexes)]));
            shape.push(Rec::with_props("Vertices", vec![Prop::F64Arr(offsets)]));
            objects.push(shape);
            connections.push(joined(shape_id, channel_id));
            channels.push(channel_id);
        }
        // The keys too come from the first wearer.
        if let Some(first) = wearers.first() {
            shape_channels[*first] = channels;
        }
    }

    // --- 5. Animations (AnimationStack / Layer / CurveNode / Curve) --------
    for anim in &scene.animations {
        if anim.tracks.is_empty() && anim.weights.is_empty() {
            continue;
        }
        let stack_id = alloc_id();
        let layer_id = alloc_id();
        counts.anim_stack += 1;
        counts.anim_layer += 1;

        let max_t = anim
            .tracks
            .iter()
            .filter_map(|tr| tr.times.last().copied())
            .chain(anim.weights.iter().filter_map(|w| w.times.last().copied()))
            .fold(0.0f32, f32::max);
        let stop_ticks = (max_t as f64 * TICKS).round() as i64;

        let mut sprops = Rec::block("Properties70");
        sprops.push(p70("LocalStart", "KTime", "Time", "", vec![Prop::I64(0)]));
        sprops.push(p70(
            "LocalStop",
            "KTime",
            "Time",
            "",
            vec![Prop::I64(stop_ticks)],
        ));
        let mut stack_rec = Rec::with_props(
            "AnimationStack",
            vec![
                Prop::I64(stack_id),
                Prop::Str(fbx_name(&anim.name, "AnimStack")),
                Prop::Str(String::new()),
            ],
        );
        stack_rec.push(sprops);
        objects.push(stack_rec);

        let layer_rec = Rec::with_props(
            "AnimationLayer",
            vec![
                Prop::I64(layer_id),
                Prop::Str(fbx_name("BaseLayer", "AnimLayer")),
                Prop::Str(String::new()),
            ],
        );
        objects.push(layer_rec);
        connections.push(Rec::with_props(
            "C",
            vec![
                Prop::Str("OO".into()),
                Prop::I64(layer_id),
                Prop::I64(stack_id),
            ],
        ));

        for track in &anim.tracks {
            let Some(&mid) = model_ids.get(track.node) else {
                continue;
            };
            // Every curve goes in straight lines, so a held key is two.
            let keys = track.held();
            if keys.is_empty() {
                continue;
            }
            let key_times: Vec<i64> = keys
                .iter()
                .map(|(t, _)| (*t as f64 * TICKS).round() as i64)
                .collect();

            let mut emit_vec3_channel =
                |cn_name: &str, prop_name: &str, values: [[f32; 3]; 1], series: Vec<[f32; 3]>| {
                    let cn_id = alloc_id();
                    counts.anim_curve_node += 1;
                    let mut cn_props = Rec::block("Properties70");
                    cn_props.push(p70(
                        "d|X",
                        "Number",
                        "",
                        "A",
                        vec![Prop::F64(values[0][0] as f64)],
                    ));
                    cn_props.push(p70(
                        "d|Y",
                        "Number",
                        "",
                        "A",
                        vec![Prop::F64(values[0][1] as f64)],
                    ));
                    cn_props.push(p70(
                        "d|Z",
                        "Number",
                        "",
                        "A",
                        vec![Prop::F64(values[0][2] as f64)],
                    ));
                    let mut cn = Rec::with_props(
                        "AnimationCurveNode",
                        vec![
                            Prop::I64(cn_id),
                            Prop::Str(fbx_name(cn_name, "AnimCurveNode")),
                            Prop::Str(String::new()),
                        ],
                    );
                    cn.push(cn_props);
                    objects.push(cn);
                    connections.push(Rec::with_props(
                        "C",
                        vec![
                            Prop::Str("OO".into()),
                            Prop::I64(cn_id),
                            Prop::I64(layer_id),
                        ],
                    ));
                    connections.push(Rec::with_props(
                        "C",
                        vec![
                            Prop::Str("OP".into()),
                            Prop::I64(cn_id),
                            Prop::I64(mid),
                            Prop::Str(prop_name.into()),
                        ],
                    ));

                    for (axis, axis_prop) in [(0, "d|X"), (1, "d|Y"), (2, "d|Z")] {
                        let cid = alloc_id();
                        counts.anim_curve += 1;
                        let vals: Vec<f32> = series.iter().map(|v| v[axis]).collect();
                        objects.push(curve(cid, key_times.clone(), vals));
                        connections.push(Rec::with_props(
                            "C",
                            vec![
                                Prop::Str("OP".into()),
                                Prop::I64(cid),
                                Prop::I64(cn_id),
                                Prop::Str(axis_prop.into()),
                            ],
                        ));
                    }
                };

            if track.translation {
                let series: Vec<[f32; 3]> = keys
                    .iter()
                    .map(|(_, tr)| {
                        [
                            tr.translation.x as f32,
                            tr.translation.y as f32,
                            tr.translation.z as f32,
                        ]
                    })
                    .collect();
                let d = series[0];
                emit_vec3_channel("T", "Lcl Translation", [d], series);
            }
            if track.rotation {
                let is_cam = matches!(nodes[track.node].data, ImportNodeData::Camera(_));
                let is_light = matches!(nodes[track.node].data, ImportNodeData::Light(_));
                // Each on the last one's side: the curves run straight between
                // numbers, and a turn past half a circle written as a jump
                // from 180 to -180 would spin back through all of it.
                let mut last = None;
                let series: Vec<[f32; 3]> = keys
                    .iter()
                    .map(|(_, tr)| {
                        let q = if is_cam {
                            tr.rotation * DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2)
                        } else if is_light {
                            tr.rotation * DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2)
                        } else {
                            tr.rotation
                        };
                        let e = crate::build::continuous_euler(q.normalize(), last);
                        last = Some(e);
                        [e.x, e.y, e.z].map(|a| a.to_degrees() as f32)
                    })
                    .collect();
                let d = series[0];
                emit_vec3_channel("R", "Lcl Rotation", [d], series);
            }
            if track.scale {
                let series: Vec<[f32; 3]> = keys
                    .iter()
                    .map(|(_, tr)| [tr.scale.x as f32, tr.scale.y as f32, tr.scale.z as f32])
                    .collect();
                let d = series[0];
                emit_vec3_channel("S", "Lcl Scaling", [d], series);
            }
        }

        for track in &anim.weights {
            let Some(channels) = shape_channels.get(track.node) else {
                continue;
            };
            let key_times: Vec<i64> = track
                .times
                .iter()
                .map(|t| (*t as f64 * TICKS).round() as i64)
                .collect();
            for (n, channel_id) in channels.iter().enumerate() {
                let percents: Vec<f32> = track
                    .values
                    .iter()
                    .take(key_times.len())
                    .map(|at| at.get(n).copied().unwrap_or(0.0) * 100.0)
                    .collect();
                let Some(first) = percents.first().copied() else {
                    continue;
                };
                let (node_id, curve_id) = (alloc_id(), alloc_id());
                counts.anim_curve_node += 1;
                counts.anim_curve += 1;
                let mut props = Rec::block("Properties70");
                props.push(p70(
                    "d|DeformPercent",
                    "Number",
                    "",
                    "A",
                    vec![Prop::F64(first as f64)],
                ));
                let mut node = Rec::with_props(
                    "AnimationCurveNode",
                    vec![
                        Prop::I64(node_id),
                        Prop::Str(fbx_name("DeformPercent", "AnimCurveNode")),
                        Prop::Str(String::new()),
                    ],
                );
                node.push(props);
                objects.push(node);
                connections.push(joined(node_id, layer_id));
                connections.push(joined_at(node_id, *channel_id, "DeformPercent"));
                let times = key_times[..percents.len()].to_vec();
                objects.push(curve(curve_id, times, percents));
                connections.push(joined_at(curve_id, node_id, "d|DeformPercent"));
            }
        }
    }

    // --- Assemble top-level FBX document -----------------------------------
    let text = |name, value: &str| Rec::with_props(name, vec![Prop::Str(value.into())]);
    let number = |name, value: i32| Rec::with_props(name, vec![Prop::I32(value)]);
    let mut header = Rec::new("FBXHeaderExtension");
    header.push(number("FBXHeaderVersion", 1003));
    header.push(number("FBXVersion", FBX_VERSION as i32));
    header.push(number("EncryptionType", 0));
    // [`FBX_CREATED`] once more.
    let mut created = Rec::new("CreationTimeStamp");
    created.push(number("Version", 1000));
    for (part, value) in [
        ("Year", 1970),
        ("Month", 1),
        ("Day", 1),
        ("Hour", 10),
        ("Minute", 0),
        ("Second", 0),
        ("Millisecond", 0),
    ] {
        created.push(number(part, value));
    }
    header.push(created);
    header.push(text("Creator", CREATOR));
    let mut info = Rec::with_props(
        "SceneInfo",
        vec![
            Prop::Str(fbx_name("GlobalInfo", "SceneInfo")),
            Prop::Str("UserData".into()),
        ],
    );
    info.push(text("Type", "UserData"));
    info.push(number("Version", 100));
    let mut meta = Rec::new("MetaData");
    meta.push(number("Version", 100));
    for part in [
        "Title", "Subject", "Author", "Keywords", "Revision", "Comment",
    ] {
        meta.push(text(part, ""));
    }
    info.push(meta);
    header.push(info);

    let mut gs_props = Rec::block("Properties70");
    gs_props.push(p70("UpAxis", "int", "Integer", "", vec![Prop::I32(2)]));
    gs_props.push(p70("UpAxisSign", "int", "Integer", "", vec![Prop::I32(1)]));
    gs_props.push(p70("FrontAxis", "int", "Integer", "", vec![Prop::I32(1)]));
    gs_props.push(p70(
        "FrontAxisSign",
        "int",
        "Integer",
        "",
        vec![Prop::I32(-1)],
    ));
    gs_props.push(p70("CoordAxis", "int", "Integer", "", vec![Prop::I32(0)]));
    gs_props.push(p70(
        "CoordAxisSign",
        "int",
        "Integer",
        "",
        vec![Prop::I32(1)],
    ));
    gs_props.push(p70(
        "OriginalUpAxis",
        "int",
        "Integer",
        "",
        vec![Prop::I32(2)],
    ));
    gs_props.push(p70(
        "OriginalUpAxisSign",
        "int",
        "Integer",
        "",
        vec![Prop::I32(1)],
    ));
    gs_props.push(p70(
        "UnitScaleFactor",
        "double",
        "Number",
        "",
        vec![Prop::F64(100.0)],
    ));
    gs_props.push(p70(
        "OriginalUnitScaleFactor",
        "double",
        "Number",
        "",
        vec![Prop::F64(100.0)],
    ));
    let (mode, rate) = time_mode(scene.frame_rate.unwrap_or(30.0));
    gs_props.push(p70("TimeMode", "enum", "", "", vec![Prop::I32(mode)]));
    gs_props.push(p70(
        "CustomFrameRate",
        "double",
        "Number",
        "",
        vec![Prop::F64(rate)],
    ));
    let mut global_settings = Rec::new("GlobalSettings");
    global_settings.push(Rec::with_props("Version", vec![Prop::I32(1000)]));
    global_settings.push(gs_props);

    let mut doc_rec = Rec::with_props(
        "Document",
        vec![
            Prop::I64(100),
            Prop::Str("Scene".into()),
            Prop::Str("Scene".into()),
        ],
    );
    doc_rec.push(Rec::with_props("RootNode", vec![Prop::I64(0)]));
    let mut documents = Rec::new("Documents");
    documents.push(Rec::with_props("Count", vec![Prop::I32(1)]));
    documents.push(doc_rec);

    let references = Rec::block("References");
    let definitions = counts.into_definitions();

    let bytes = encode_fbx(&[
        header,
        Rec::with_props("FileId", vec![Prop::Raw(FBX_FILE_ID.to_vec())]),
        text("CreationTime", FBX_CREATED),
        text("Creator", CREATOR),
        global_settings,
        documents,
        references,
        definitions,
        objects,
        connections,
    ]);
    (bytes, notes)
}

#[derive(Default)]
struct ObjectCounts {
    model: i32,
    geometry: i32,
    material: i32,
    /// Standard surfaces, each an `Implementation` and its `BindingTable`.
    shader: i32,
    texture: i32,
    video: i32,
    node_attribute: i32,
    deformer: i32,
    pose: i32,
    anim_stack: i32,
    anim_layer: i32,
    anim_curve_node: i32,
    anim_curve: i32,
}

impl ObjectCounts {
    fn into_definitions(self) -> Rec {
        let mut defs = Rec::new("Definitions");
        defs.push(Rec::with_props("Version", vec![Prop::I32(100)]));
        let total = 1
            + self.model
            + self.geometry
            + self.material
            + 2 * self.shader
            + self.texture
            + self.video
            + self.node_attribute
            + self.deformer
            + self.pose
            + self.anim_stack
            + self.anim_layer
            + self.anim_curve_node
            + self.anim_curve;
        defs.push(Rec::with_props("Count", vec![Prop::I32(total)]));

        let entries = [
            ("GlobalSettings", 1),
            ("Model", self.model),
            ("Geometry", self.geometry),
            ("Material", self.material),
            ("Implementation", self.shader),
            ("BindingTable", self.shader),
            ("Texture", self.texture),
            ("Video", self.video),
            ("NodeAttribute", self.node_attribute),
            ("Deformer", self.deformer),
            ("Pose", self.pose),
            ("AnimationStack", self.anim_stack),
            ("AnimationLayer", self.anim_layer),
            ("AnimationCurveNode", self.anim_curve_node),
            ("AnimationCurve", self.anim_curve),
        ];
        for (name, count) in entries {
            if count > 0 {
                let mut ot = Rec::with_props("ObjectType", vec![Prop::Str(name.into())]);
                ot.push(Rec::with_props("Count", vec![Prop::I32(count)]));
                defs.push(ot);
            }
        }
        defs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fbx::parse_fbx;
    use crate::ir::{
        ExportAnimation, ExportSkin, ExportTrack, ImportCamera, ImportLight, ImportMaterial,
        ImportScene,
    };
    use glam::DVec3;
    use kreate_math::{DAffine3, DTransform};
    use kreate_mesh::{
        attribute::{AttrData, Domain},
        primitives,
    };
    use std::sync::Arc;

    #[test]
    fn fbx_export_roundtrips_meshes_uvs_materials_textures_and_hierarchy() {
        let mut cube = primitives::cube(2.0);
        let nf = cube.num_faces() as usize;
        cube.attributes_mut().insert(
            names::MATERIAL_INDEX,
            Domain::Face,
            AttrData::I32(Arc::new(
                (0..nf).map(|i| if i % 2 == 0 { 0 } else { 1 }).collect(),
            )),
        );

        let mut scene = ExportScene::new(vec![("CubeMesh".into(), &cube)]);
        // 2x2 red PNG texture.
        scene.images.push(ImportImage {
            name: "Albedo".into(),
            width: 2,
            height: 2,
            pixels: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
            ],
        });
        scene.materials.push(ImportMaterial {
            name: "RedTex".into(),
            base_color: [0.9, 0.2, 0.1, 1.0],
            roughness: 0.35,
            base_color_texture: Some(0),
            ..Default::default()
        });
        scene.materials.push(ImportMaterial {
            name: "BlueSmooth".into(),
            base_color: [0.1, 0.3, 0.85, 0.8],
            roughness: 0.2,
            ..Default::default()
        });
        scene.cameras.push(ImportCamera {
            name: "MainCam".into(),
            fov_y: Some(0.8),
            ortho_width: None,
            clip_near: 0.1,
            clip_far: 500.0.into(),
        });
        scene.lights.push(ImportLight {
            name: "Sun".into(),
            kind: ImportLightKind::Directional,
            color: [1.0, 0.95, 0.8],
            intensity: 400.0,
            range: None,
        });

        let mut root = ExportNode::new("Root");
        root.transform.translation = DVec3::new(1.0, 2.0, 3.0);
        let mut child = ExportNode::new("CubeObj");
        child.parent = Some(0);
        child.data = ImportNodeData::Mesh(0);
        child.transform.rotation = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4);
        let mut cam_node = ExportNode::new("MainCam");
        cam_node.data = ImportNodeData::Camera(0);
        let mut light_node = ExportNode::new("Sun");
        light_node.data = ImportNodeData::Light(0);
        scene.nodes = vec![root, child, cam_node, light_node];

        let (bytes, notes) = write_fbx(&scene);
        assert!(notes.is_empty(), "unexpected notes: {notes:?}");
        assert!(bytes.starts_with(FBX_MAGIC));

        let imported = parse_fbx(&bytes, &|_| None).expect("parse exported FBX");
        assert_eq!(imported.source.axis.up, kreate_math::UpAxis::ZUp);
        assert!((imported.source.unit_scale - 1.0).abs() < 1e-5);
        assert_eq!(imported.meshes.len(), 1);
        assert_eq!(imported.meshes[0].positions.len(), 8);
        assert_eq!(imported.meshes[0].faces.len(), 6);
        assert!(imported.meshes[0].faces.iter().all(|f| f.len() == 4));
        assert!(imported.meshes[0].corner_uvs.is_some());
        assert!(imported.meshes[0].corner_normals.is_some());
        assert_eq!(imported.materials.len(), 2);
        assert_eq!(imported.images.len(), 1);
        assert_eq!(imported.materials[0].base_color_texture, Some(0));
        assert!((imported.materials[0].roughness - 0.35).abs() < 1e-3);
        assert!((imported.materials[1].base_color[3] - 0.8).abs() < 1e-3);
        assert_eq!(imported.cameras.len(), 1);
        assert_eq!(imported.lights.len(), 1);

        let cube_node = imported
            .nodes
            .iter()
            .find(|n| n.name == "CubeObj")
            .expect("CubeObj node");
        assert_eq!(
            cube_node.parent.map(|p| imported.nodes[p].name.as_str()),
            Some("Root")
        );
        let root_node = imported
            .nodes
            .iter()
            .find(|n| n.name == "Root")
            .expect("Root node");
        assert!((root_node.transform.translation - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4);
    }

    /// Blender takes a camera from its lens and its film. With neither said,
    /// its lens was nothing at all and the room in front of it only sky.
    #[test]
    fn a_camera_says_its_lens_and_its_film() {
        let mut scene = ExportScene::new(Vec::new());
        let angle = 2.0 * (12.0f32 / 85.0).atan();
        for (name, fov_y, ortho_width) in
            [("Portrait", Some(angle), None), ("Plan", None, Some(4.0))]
        {
            let mut node = ExportNode::new(name);
            node.data = ImportNodeData::Camera(scene.cameras.len());
            scene.nodes.push(node);
            scene.cameras.push(ImportCamera {
                name: name.into(),
                fov_y,
                ortho_width,
                clip_near: 0.1,
                clip_far: Some(100.0),
            });
        }
        let (bytes, _) = write_fbx(&scene);
        let tree = crate::fbx::parse_tree(&bytes).unwrap();
        let objects = tree.iter().find(|n| n.name == "Objects").unwrap();
        let cameras = objects
            .children
            .iter()
            .filter(|o| o.name == "NodeAttribute");
        for (camera, lens) in cameras.zip([85.0, 50.0]) {
            let said = &camera.child("Properties70").unwrap().children;
            let number = |key: &str| {
                let one = said
                    .iter()
                    .find(|p| p.value(0).unwrap().as_str() == Some(key));
                one.unwrap().value(4).unwrap().floats()[0]
            };
            assert!((number("FocalLength") - lens).abs() < 1e-4);
            assert!((number("FilmWidth") * 25.4 - 36.0).abs() < 1e-9);
            assert!((number("FilmHeight") * 25.4 - 24.0).abs() < 1e-9);
            assert_eq!(number("ApertureMode"), 3.0, "by the lens");
        }
        let back = parse_fbx(&bytes, &|_| None).unwrap();
        assert!((back.cameras[0].fov_y.unwrap() - angle).abs() < 1e-6);
        assert_eq!(back.cameras[1].fov_y, None);
        assert_eq!(back.cameras[1].ortho_width, Some(4.0));
    }

    /// A picture of two texels.
    fn picture(name: &str, a: [u8; 4], b: [u8; 4]) -> ImportImage {
        ImportImage {
            name: name.into(),
            width: 2,
            height: 1,
            pixels: [a, b].concat(),
        }
    }

    #[test]
    fn every_picture_of_a_material_goes_out_and_comes_back() {
        let cube = primitives::cube(1.0);
        let mut scene = ExportScene::new(vec![("Cube".into(), &cube)]);
        scene.images = vec![
            picture("wood", [200, 100, 50, 255], [90, 80, 70, 0]),
            picture("wood", [128, 128, 255, 255], [200, 128, 200, 255]),
            // Rough in its green, no metal anywhere in its blue.
            picture("a/b", [0, 200, 0, 255], [0, 100, 0, 255]),
            picture("lit", [255, 0, 0, 255], [0, 255, 0, 255]),
        ];
        scene.materials.push(ImportMaterial {
            name: "Leaf".into(),
            base_color: [0.5, 1.0, 1.0, 1.0],
            roughness: 0.5,
            metallic: 1.0,
            emissive: Vec3::new(1.0, 0.5, 0.0),
            emissive_strength: 3.0,
            base_color_texture: Some(0),
            normal_texture: Some(1),
            normal_scale: 0.4,
            metallic_roughness_texture: Some(2),
            emissive_texture: Some(3),
            alpha_clip: Some(0.5),
            ..Default::default()
        });
        let (bytes, notes) = write_fbx(&scene);
        assert!(notes.is_empty(), "{notes:?}");

        // What another program finds: each at its property, and each in a
        // file of its own name, which a folder can have.
        let tree = crate::fbx::parse_tree(&bytes).unwrap();
        let top = |name: &str| tree.iter().find(|n| n.name == name).unwrap();
        let text = |v: Option<&crate::fbx::Value>| match v? {
            crate::fbx::Value::Text(s) => Some(s.clone()),
            _ => None,
        };
        let links = &top("Connections").children;
        let mut at: Vec<String> = links.iter().filter_map(|c| text(c.values.get(3))).collect();
        at.sort();
        let expected = [
            "DiffuseColor",
            "EmissiveColor",
            "NormalMap",
            "Shininess",
            "ShininessExponent",
            "TransparentColor",
        ];
        assert_eq!(at, expected);
        let videos = top("Objects").children.iter().filter(|o| o.name == "Video");
        let files: Vec<String> = videos
            .filter_map(|v| {
                text(
                    v.children
                        .iter()
                        .find(|c| c.name == "Filename")?
                        .values
                        .first(),
                )
            })
            .collect();
        assert_eq!(
            files,
            ["wood.png", "wood_2.png", "lit.png", "a_b roughness.png"]
        );

        let back = parse_fbx(&bytes, &|_| None).unwrap();
        let m = &back.materials[0];
        let pixels = |i: Option<usize>| back.images[i.expect("its picture")].pixels.clone();
        assert_eq!(pixels(m.base_color_texture), scene.images[0].pixels);
        assert_eq!(pixels(m.normal_texture), scene.images[1].pixels);
        assert_eq!(pixels(m.emissive_texture), scene.images[3].pixels);
        assert!((m.normal_scale - 0.4).abs() < 1e-6);
        assert_eq!(m.base_color, [0.5, 1.0, 1.0, 1.0]);
        assert_eq!(m.alpha_clip, Some(0.5), "still cut to its shape");
        assert!((m.emissive * m.emissive_strength - Vec3::new(3.0, 1.5, 0.0)).length() < 1e-5);
        // Half of the roughness the picture had, now all in the picture; and
        // no metal, as a number.
        let both = pixels(m.metallic_roughness_texture);
        assert_eq!([both[1], both[5]], [100, 50]);
        assert_eq!((m.roughness, m.metallic), (1.0, 0.0));
    }

    #[test]
    fn shape_keys_come_back_with_their_values_and_keys() {
        let mut cube = primitives::cube(2.0);
        let nv = cube.num_verts() as usize;
        let moved = |which: usize, by: Vec3| -> Vec<Vec3> {
            (0..nv)
                .map(|i| if i == which { by } else { Vec3::ZERO })
                .collect()
        };
        for (name, offsets) in [
            ("Smile", moved(2, Vec3::new(0.1, 0.2, 0.3))),
            ("Nothing", vec![Vec3::ZERO; nv]),
        ] {
            cube.attributes_mut().insert(
                &kreate_scene::shape::layer(name),
                Domain::Point,
                AttrData::F32x3(Arc::new(offsets)),
            );
        }
        let mut scene = ExportScene::new(vec![("Face".into(), &cube)]);
        scene.morph_targets = vec![vec!["Smile".into(), "Nothing".into()]];
        let mut node = ExportNode::new("Head");
        node.data = ImportNodeData::Mesh(0);
        node.morph_weights = vec![0.25, 0.0];
        scene.nodes = vec![node];
        scene.animations.push(ExportAnimation {
            name: "Talk".into(),
            tracks: Vec::new(),
            weights: vec![crate::ir::ExportWeights {
                node: 0,
                times: vec![0.0, 0.5, 2.0],
                values: vec![vec![0.0, 0.0], vec![1.0, 0.0], vec![0.5, 0.0]],
            }],
        });
        let (bytes, notes) = write_fbx(&scene);
        assert!(notes.is_empty(), "{notes:?}");
        let back = parse_fbx(&bytes, &|_| None).unwrap();
        assert_eq!(back.meshes.len(), 1, "a shape is not a mesh");
        let targets = &back.vertex_morphs[0];
        let names: Vec<&str> = targets.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["Smile", "Nothing"]);
        assert!((targets[0].1[2] - Vec3::new(0.1, 0.2, 0.3)).length() < 1e-6);
        assert_eq!(targets[0].1[1], Vec3::ZERO);
        let head = back.nodes.iter().position(|n| n.name == "Head").unwrap();
        assert_eq!(back.node_weights[head], vec![0.25, 0.0]);
        let keyed = &back.morph_channels[0];
        assert_eq!((keyed.animation.as_str(), keyed.node), ("Talk", head));
        assert_eq!(keyed.times, vec![0.0, 0.5, 2.0]);
        assert_eq!(keyed.values, vec![0.0, 0.0, 1.0, 0.0, 0.5, 0.0]);
    }

    #[test]
    fn fbx_export_roundtrips_skinning_and_animation() {
        let mut cube = primitives::cube(2.0);
        let nv = cube.num_verts() as usize;
        let w0: Vec<f32> = (0..nv).map(|i| if i < 4 { 1.0 } else { 0.0 }).collect();
        let w1: Vec<f32> = (0..nv).map(|i| if i >= 4 { 1.0 } else { 0.0 }).collect();
        cube.attributes_mut()
            .insert("weight:Bone0", Domain::Point, AttrData::F32(Arc::new(w0)));
        cube.attributes_mut()
            .insert("weight:Bone1", Domain::Point, AttrData::F32(Arc::new(w1)));

        let mut scene = ExportScene::new(vec![("RiggedMesh".into(), &cube)]);
        let mut bone0 = ExportNode::new("Bone0");
        bone0.transform.translation = DVec3::new(0.0, 0.0, 0.0);
        let mut bone1 = ExportNode::new("Bone1");
        bone1.parent = Some(0);
        bone1.transform.translation = DVec3::new(0.0, 0.0, 1.0);
        let mut mesh_node = ExportNode::new("Rigged");
        mesh_node.data = ImportNodeData::Mesh(0);
        mesh_node.skin = Some(0);
        scene.nodes = vec![bone0, bone1, mesh_node];
        scene.skins.push(ExportSkin {
            name: "Armature".into(),
            joints: vec![0, 1],
            joint_names: vec!["Bone0".into(), "Bone1".into()],
            inverse_bind: vec![
                DAffine3::IDENTITY,
                DAffine3::from_translation(DVec3::new(0.0, 0.0, -1.0)),
            ],
        });
        scene.animations.push(ExportAnimation {
            name: "Walk".into(),
            tracks: vec![ExportTrack {
                node: 1,
                times: vec![0.0, 1.0],
                transforms: vec![
                    DTransform::from_translation(DVec3::new(0.0, 0.0, 1.0)),
                    DTransform::from_translation(DVec3::new(0.0, 0.0, 2.5)),
                ],
                step: false,
                translation: true,
                rotation: false,
                scale: false,
            }],
            weights: Vec::new(),
        });

        let (bytes, _) = write_fbx(&scene);
        let imported = parse_fbx(&bytes, &|_| None).expect("parse rigged FBX");
        assert_eq!(imported.skins.len(), 1);
        assert_eq!(imported.skins[0].joints.len(), 2);
        assert!(imported.vertex_skins[0].is_some());
        assert_eq!(imported.animations.len(), 1);
        assert_eq!(imported.animations[0].name, "Walk");
        assert!(!imported.animations[0].channels.is_empty());
    }

    /// What a cluster says of its mesh is where the bone has it. Written as
    /// where the world has it, Kreate read its own file well - it asks the
    /// models - and Blender set each vertex off by the bone's own place.
    #[test]
    fn a_skin_says_where_each_bone_has_its_mesh() {
        let mut cube = primitives::cube(2.0);
        let all = vec![1.0; cube.num_verts() as usize];
        cube.attributes_mut()
            .insert("weight:Hand", Domain::Point, AttrData::F32(Arc::new(all)));
        let mut scene = ExportScene::new(vec![("Glove".into(), &cube)]);
        let mut rig = ExportNode::new("Rig");
        rig.transform.translation = DVec3::new(5.0, 0.0, 0.0);
        let mut hand = ExportNode::new("Hand");
        hand.parent = Some(0);
        // Posed since it was bound, two metres up.
        hand.transform.translation = DVec3::new(0.0, 0.0, 9.0);
        let mut glove = ExportNode::new("Glove");
        glove.parent = Some(0);
        glove.data = ImportNodeData::Mesh(0);
        glove.skin = Some(0);
        scene.nodes = vec![rig, hand, glove];
        let undone = DAffine3::from_rotation_translation(
            DQuat::from_rotation_x(0.5),
            DVec3::new(0.0, 0.0, -2.0),
        );
        scene.skins.push(ExportSkin {
            name: "Armature".into(),
            joints: vec![1],
            joint_names: vec!["Hand".into()],
            inverse_bind: vec![undone],
        });
        let (bytes, _) = write_fbx(&scene);
        let tree = crate::fbx::parse_tree(&bytes).expect("a readable file");
        let objects = tree.iter().find(|n| n.name == "Objects").unwrap();
        let named = |id: &str| {
            let mut all = objects.children.iter();
            all.find(|o| o.value(2).and_then(|v| v.as_str()) == Some(id))
                .unwrap_or_else(|| panic!("no {id}"))
        };
        let read = |node: &crate::fbx::Node, name: &str| {
            let floats = node.child(name).unwrap().value(0).unwrap().floats();
            DMat4::from_cols_slice(&floats)
        };
        let (cluster, mesh) = (named("Cluster"), DVec3::new(5.0, 0.0, 0.0));
        let (of_bone, link) = (read(cluster, "Transform"), read(cluster, "TransformLink"));
        assert!(of_bone.abs_diff_eq(DMat4::from(undone), 1e-9), "{of_bone}");
        let rig = read(cluster, "TransformAssociateModel");
        assert!(rig.abs_diff_eq(DMat4::from_translation(mesh), 1e-9));
        // The two of them are the mesh's own place.
        let place = DMat4::from_translation(mesh);
        assert!((link * of_bone).abs_diff_eq(place, 1e-9), "{link}");
        // And the bind pose has the bone there, the mesh, and the rig.
        let pose = named("BindPose");
        let at: Vec<DMat4> = pose
            .children
            .iter()
            .filter(|c| c.name == "PoseNode")
            .map(|n| read(n, "Matrix"))
            .collect();
        assert_eq!(at.len(), 3);
        assert!(at[0].abs_diff_eq(place, 1e-9) && at[2].abs_diff_eq(place, 1e-9));
        assert!(at[1].abs_diff_eq(link, 1e-9), "{at:?}");
    }

    fn empties(track: ExportTrack, fps: Option<f64>) -> ImportScene {
        let mut scene = ExportScene::new(Vec::new());
        scene.nodes = vec![ExportNode::new("Door")];
        scene.frame_rate = fps;
        scene.animations.push(ExportAnimation {
            name: "Swing".into(),
            tracks: vec![track],
            weights: Vec::new(),
        });
        parse_fbx(&write_fbx(&scene).0, &|_| None).expect("reads back")
    }

    /// What Blender and Assimp write before anything of the scene.
    #[test]
    fn the_file_says_what_it_is() {
        let (bytes, _) = write_fbx(&ExportScene::new(Vec::new()));
        let tree = crate::fbx::parse_tree(&bytes).expect("a readable file");
        let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            names[..5],
            [
                "FBXHeaderExtension",
                "FileId",
                "CreationTime",
                "Creator",
                "GlobalSettings"
            ]
        );
        assert!(tree[0].child("SceneInfo").is_some());
        let made = tree[2].value(0).and_then(|v| v.as_str());
        assert_eq!(made, Some("1970-01-01 10:00:00:000"));
        // And after it all, the id that goes with that time.
        assert!(bytes.windows(16).any(|w| w == FBX_FOOTER_ID));
        assert!(bytes.windows(16).any(|w| w == FBX_FILE_ID));
    }

    /// Left out, the last three were missed by nobody but the readers that
    /// go by them, and those opened nothing of the file.
    #[test]
    fn a_curve_says_how_it_goes_from_key_to_key() {
        let mut scene = ExportScene::new(Vec::new());
        scene.nodes.push(ExportNode::new("Lift"));
        let at = |z| DTransform::from_translation(DVec3::new(0.0, 0.0, z));
        scene.animations.push(ExportAnimation {
            name: "Up".into(),
            tracks: vec![ExportTrack {
                node: 0,
                times: vec![0.0, 1.0, 2.0],
                transforms: vec![at(1.0), at(2.0), at(5.0)],
                step: false,
                translation: true,
                rotation: false,
                scale: false,
            }],
            weights: Vec::new(),
        });
        let (bytes, _) = write_fbx(&scene);
        let tree = crate::fbx::parse_tree(&bytes).expect("a readable file");
        let objects = tree.iter().find(|n| n.name == "Objects").unwrap();
        let all = objects.children.iter();
        let curves: Vec<_> = all.filter(|o| o.name == "AnimationCurve").collect();
        assert_eq!(curves.len(), 3);
        for curve in curves {
            let list = |name: &str| curve.child(name).unwrap().value(0).unwrap().floats();
            assert_eq!(list("KeyTime").len(), 3);
            assert_eq!(list("KeyValueFloat").len(), 3);
            // One word on how they go, for all three.
            assert_eq!(list("KeyAttrRefCount"), [3.0]);
            assert_eq!(list("KeyAttrFlags").len(), 1);
            assert_eq!(list("KeyAttrDataFloat").len(), 4);
        }
    }

    #[test]
    fn a_held_key_is_held_until_the_next() {
        let at = |x: f64| DTransform::from_translation(DVec3::new(x, 0.0, 0.0));
        let scene = empties(
            ExportTrack {
                node: 0,
                times: vec![0.0, 1.0],
                transforms: vec![at(1.0), at(5.0)],
                step: true,
                translation: true,
                rotation: false,
                scale: false,
            },
            None,
        );
        let channel = &scene.animations[0].channels[0];
        let x = |t: f32| channel.vec3_at(t).unwrap().x;
        assert!((x(0.9) - 1.0).abs() < 1e-3, "slid to {} early", x(0.9));
        assert!((x(1.0) - 5.0).abs() < 1e-3);
    }

    #[test]
    fn a_turn_past_half_a_circle_goes_on_round() {
        // 170 degrees to 190, which alone would be written as -170.
        let turned = |d: f64| DTransform::from_affine(DAffine3::from_rotation_z(d.to_radians()));
        let track = ExportTrack {
            node: 0,
            times: vec![0.0, 1.0],
            transforms: vec![turned(170.0), turned(190.0)],
            step: false,
            translation: false,
            rotation: true,
            scale: false,
        };
        let mut scene = ExportScene::new(Vec::new());
        scene.nodes = vec![ExportNode::new("Door")];
        scene.animations.push(ExportAnimation {
            name: "Swing".into(),
            tracks: vec![track],
            weights: Vec::new(),
        });
        let (bytes, _) = write_fbx(&scene);
        // The Z curve's two values, as they stand in the file.
        let wanted: Vec<u8> = [170.0f32, 190.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert!(
            bytes
                .windows(8)
                .any(|w| w.chunks(4).zip(wanted.chunks(4)).all(|(a, b)| {
                    let f = |c: &[u8]| f32::from_le_bytes(c.try_into().unwrap());
                    (f(a) - f(b)).abs() < 1e-2
                })),
            "the turn jumps back"
        );
    }

    #[test]
    fn a_glow_keeps_how_bright_it_is() {
        let mut scene = ExportScene::new(Vec::new());
        scene.materials.push(ImportMaterial {
            name: "Lamp".into(),
            emissive: Vec3::new(1.0, 0.5, 0.0),
            emissive_strength: 40.0,
            ..Default::default()
        });
        let read = parse_fbx(&write_fbx(&scene).0, &|_| None).unwrap();
        let m = &read.materials[0];
        assert_eq!(m.emissive, Vec3::new(1.0, 0.5, 0.0));
        assert_eq!(m.emissive_strength, 40.0);
    }

    #[test]
    fn a_frame_rate_is_said_by_number_or_as_itself() {
        assert_eq!(time_mode(24.0), (11, -1.0));
        assert_eq!(time_mode(23.976), (13, -1.0));
        assert_eq!(time_mode(12.0), (14, 12.0));
    }
}
