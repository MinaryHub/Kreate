//! STEP (ISO 10303-21) read: the parts a CAD program sends, as meshes.
//!
//! A CAD file describes solids exactly — a hole is a cylinder, a fillet a
//! torus or a spline — and Kreate holds meshes, so every face is cut into
//! triangles here, finely enough that the facets stay within a small fraction
//! of the model's size of the true surface. What the file said of a solid is
//! kept beside its triangles ([`kreate_mesh::CadSource`]), for the file it is
//! written into again. What comes through:
//!
//! - **Solids and surfaces**: `MANIFOLD_SOLID_BREP`, `BREP_WITH_VOIDS`,
//!   `FACETED_BREP`, `SHELL_BASED_SURFACE_MODEL` — the forms AP203, AP214
//!   and AP242 write.
//! - **Surfaces**: planes, cylinders, cones, spheres, tori, B-splines
//!   (rational or not), surfaces of revolution and of extrusion, offsets, and
//!   any of them trimmed. A part with anything else in it is cut by the CAD
//!   kernel; where there is none, that face is drawn as a flat patch over its
//!   edges, and said.
//! - **Assemblies**: each part once, placed as often as the assembly places
//!   it, as a hierarchy of objects.
//! - **Colours**: a solid's or a face's colour becomes a material.
//! - **Units**: the file's length unit, whatever it is.
//!
//! The mesh is watertight where the solid is: an edge two faces share is cut
//! into the same points for both, so they meet without a crack, and each face
//! keeps its own normals, so its edges stay sharp and its curves smooth.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::rc::Rc;

use glam::{DAffine3, DQuat, DVec2, DVec3, Vec3};
use rayon::prelude::*;

use crate::ir::{
    ImportMaterial, ImportMesh, ImportNode, ImportNodeData, ImportScene, ImportTransform,
    LossyNote, SourceMetadata,
};
use crate::scene_file::{ReadProgress, ReadStage};

pub(crate) mod part;
mod trim;

#[derive(Debug, thiserror::Error)]
pub enum StepError {
    #[error("not a STEP file: it does not start with `ISO-10303-21`")]
    NotStep,
    #[error("the file has no entities Kreate can read")]
    Empty,
    #[error("the file holds no solid or surface Kreate can read")]
    NoGeometry,
    #[error("cancelled")]
    Cancelled,
}

/// Parses a STEP file into the IR: a node for each part as the assembly
/// places it, a mesh for each part.
pub fn parse_step(text: &str, name: &str) -> Result<ImportScene, StepError> {
    parse_step_with(text, name, &ReadProgress::default())
}

/// A STEP file as OpenCASCADE reads it, all of it: what [`parse_step`] falls
/// back on for a file it finds nothing in itself. `None` without the kernel.
///
/// Its parts come as bodies with the solid as their first feature, in the
/// assembly they are in and with their names and colours, as XDE has them.
pub fn parse_step_occt(text: &str, name: &str) -> Option<ImportScene> {
    if !kreate_occt::available() || !text.contains("ISO-10303-21") {
        return None;
    }
    let tmp = std::env::temp_dir().join(format!(
        "kreate-step-in-{}-{}.step",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, text.as_bytes()).ok()?;
    let xde_parts = kreate_occt::read_step_xde(&tmp);
    let fallback_shape = if xde_parts.is_none() {
        kreate_occt::read_step(&tmp)
    } else {
        None
    };
    let _ = std::fs::remove_file(&tmp);

    let stem = name
        .strip_suffix(".step")
        .or_else(|| name.strip_suffix(".stp"))
        .unwrap_or(name);

    let mut source = SourceMetadata::new("step");
    source.unit_scale = 1.0;
    let mut scene = ImportScene::new(source);

    let tessellate_solid = |solid: &kreate_occt::Shape,
                            part_name: String,
                            mat_idx: Option<i32>|
     -> Option<(ImportMesh, Option<Vec<u8>>)> {
        let (positions, triangles) = weld(&solid.mesh(1e-4, 0.2)?, 1.0);
        if triangles.is_empty() {
            return None;
        }
        let faces: Vec<Vec<u32>> = triangles.iter().map(|(t, _)| t.to_vec()).collect();
        let face_materials = mat_idx.map(|m| vec![m; faces.len()]);
        Some((
            ImportMesh {
                name: part_name,
                positions: positions.iter().map(|p| p.as_vec3()).collect(),
                faces,
                face_materials,
                ..ImportMesh::default()
            },
            solid.to_brep_bytes(),
        ))
    };

    if let Some(xde) = xde_parts {
        // Map XDE part indices -> scene.nodes indices so hierarchy stays intact.
        let mut node_map: Vec<Option<usize>> = vec![None; xde.len()];
        let mut color_mats: HashMap<[u32; 3], i32> = HashMap::new();
        for (idx, part) in xde.iter().enumerate() {
            let parent = part.parent.and_then(|p| node_map.get(p).copied().flatten());
            let node_name = if part.name.trim().is_empty() {
                if xde.len() == 1 {
                    stem.to_string()
                } else {
                    format!("{stem}_{:02}", idx + 1)
                }
            } else {
                part.name.clone()
            };
            if let Some(solid) = &part.shape {
                let mat_idx = part.color.map(|rgb| {
                    let key = [
                        (rgb[0].clamp(0.0, 1.0) * 1000.0).round() as u32,
                        (rgb[1].clamp(0.0, 1.0) * 1000.0).round() as u32,
                        (rgb[2].clamp(0.0, 1.0) * 1000.0).round() as u32,
                    ];
                    *color_mats.entry(key).or_insert_with(|| {
                        let m_id = scene.materials.len() as i32;
                        scene.materials.push(ImportMaterial {
                            name: format!("{node_name}_Mat"),
                            base_color: [rgb[0], rgb[1], rgb[2], 1.0],
                            metallic: 0.1,
                            roughness: 0.45,
                            ..ImportMaterial::default()
                        });
                        m_id
                    })
                });
                let Some((import_mesh, brep)) = tessellate_solid(solid, node_name.clone(), mat_idx)
                else {
                    continue;
                };
                let mesh_idx = scene.meshes.len();
                scene.meshes.push(import_mesh);
                scene.mesh_breps.push(brep);
                let n_idx = scene.nodes.len();
                scene.nodes.push(ImportNode {
                    parent,
                    data: ImportNodeData::Mesh(mesh_idx),
                    ..ImportNode::new(node_name)
                });
                node_map[idx] = Some(n_idx);
            } else {
                // Assembly group node (empty container preserving sub-assembly tree).
                let n_idx = scene.nodes.len();
                scene.nodes.push(ImportNode {
                    parent,
                    ..ImportNode::new(node_name)
                });
                node_map[idx] = Some(n_idx);
            }
        }
        if !scene.meshes.is_empty() {
            return Some(scene);
        }
    }

    let shape = fallback_shape?;
    let solids = shape.explode_solids();
    if solids.is_empty() {
        return None;
    }
    for (idx, solid) in solids.iter().enumerate() {
        let part_name = if solids.len() == 1 {
            stem.to_string()
        } else {
            format!("{stem}_{:02}", idx + 1)
        };
        let Some((import_mesh, brep)) = tessellate_solid(solid, part_name.clone(), None) else {
            continue;
        };
        let mesh_idx = scene.meshes.len();
        scene.meshes.push(import_mesh);
        scene.mesh_breps.push(brep);
        scene.nodes.push(ImportNode {
            data: ImportNodeData::Mesh(mesh_idx),
            ..ImportNode::new(part_name)
        });
    }
    (!scene.meshes.is_empty()).then_some(scene)
}

/// [`parse_step`], saying how far it has got and stopping when asked.
pub fn parse_step_with(
    text: &str,
    name: &str,
    progress: &ReadProgress,
) -> Result<ImportScene, StepError> {
    let model = match Model::parse(text, progress) {
        Ok(m) => m,
        Err(StepError::Cancelled) => return Err(StepError::Cancelled),
        Err(e) => {
            if let Some(occt_scene) = parse_step_occt(text, name) {
                return Ok(occt_scene);
            }
            return Err(e);
        }
    };
    let mut source = SourceMetadata::new("step");
    let length = match model.unit("LENGTH_UNIT") {
        Some(u) if u.is_normal() => u,
        _ => {
            source.notes.push(LossyNote::AssumedUnitScale {
                assumed: "millimetres (the file names no length unit)".into(),
            });
            1e-3
        }
    };
    source.unit_scale = length as f32;
    let angle = model.unit("PLANE_ANGLE_UNIT").unwrap_or(1.0);
    if model.skipped > 0 {
        source.notes.push(LossyNote::Unsupported {
            what: format!("{} STEP entities that could not be read", model.skipped),
        });
    }

    let mut reader = Reader::new(&model, length, angle, progress);
    let mut scene = ImportScene::new(source);
    if let Err(e) = reader.read_into(&mut scene, name) {
        if matches!(e, StepError::Cancelled) || progress.cancelled() {
            return Err(StepError::Cancelled);
        }
        if let Some(occt_scene) = parse_step_occt(text, name) {
            return Ok(occt_scene);
        }
        return Err(e);
    }
    if progress.cancelled() {
        return Err(StepError::Cancelled);
    }
    scene.source.notes.extend(reader.lost.notes());
    if model.ids.iter().any(|id| {
        model
            .get(*id)
            .is_some_and(|e| e.is("TESSELLATED_SHAPE_REPRESENTATION"))
    }) {
        scene.source.notes.push(LossyNote::Unsupported {
            what: "STEP tessellated (AP242 mesh) geometry".into(),
        });
    }
    Ok(scene)
}

// ---------------------------------------------------------------------------
// The file: entities by number.

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Ref(u32),
    Num(f64),
    Str(String),
    Enum(String),
    List(Vec<Value>),
    Typed(String, Vec<Value>),
    Unset,
}

impl Value {
    fn id(&self) -> Option<u32> {
        match self {
            Value::Ref(r) => Some(*r),
            _ => None,
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            Value::Typed(_, a) => a.first()?.num(),
            _ => None,
        }
    }
    fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
    fn text(&self) -> &str {
        match self {
            Value::Str(s) => s,
            _ => "",
        }
    }
    fn word(&self) -> &str {
        match self {
            Value::Enum(e) => e,
            _ => "",
        }
    }
    fn flag(&self) -> Option<bool> {
        match self.word() {
            "T" => Some(true),
            "F" => Some(false),
            _ => None,
        }
    }
}

fn num(args: &[Value], i: usize) -> f64 {
    args.get(i).and_then(Value::num).unwrap_or(0.0)
}

fn flag(args: &[Value], i: usize) -> bool {
    args.get(i).and_then(Value::flag).unwrap_or(true)
}

const UNSET: Value = Value::Unset;

fn arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&UNSET)
}

/// One instance: a simple entity is one part, a complex one several.
#[derive(Debug)]
struct Entity {
    parts: Vec<(String, Vec<Value>)>,
    /// Where in the file's text it starts, and where it ends.
    at: (usize, usize),
}

impl Entity {
    fn kind(&self) -> &str {
        &self.parts[0].0
    }
    fn args(&self) -> &[Value] {
        &self.parts[0].1
    }
    fn complex(&self) -> bool {
        self.parts.len() > 1
    }
    fn part(&self, name: &str) -> Option<&[Value]> {
        self.parts
            .iter()
            .find(|p| p.0 == name)
            .map(|p| p.1.as_slice())
    }
    fn is(&self, name: &str) -> bool {
        self.parts.iter().any(|p| p.0 == name)
    }
}

struct Model<'t> {
    text: &'t str,
    ents: HashMap<u32, Entity>,
    /// Every id, in order: what anything that walks the whole file walks, so
    /// a file reads the same way every time.
    ids: Vec<u32>,
    /// Entities that did not parse and were stepped over.
    skipped: usize,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

type Parse<T> = Result<T, ()>;

impl Parser<'_> {
    fn skip(&mut self) {
        loop {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.s[self.i.min(self.s.len())..].starts_with(b"/*") {
                match find(&self.s[self.i + 2..], b"*/") {
                    Some(k) => self.i += k + 4,
                    None => self.i = self.s.len(),
                }
            } else {
                break;
            }
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.s.get(self.i).copied()
    }
    fn expect(&mut self, c: u8) -> Parse<()> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(())
        }
    }
    /// Past the next `;` outside a string.
    fn skip_statement(&mut self) {
        while let Some(&c) = self.s.get(self.i) {
            self.i += 1;
            match c {
                b';' => return,
                b'\'' => {
                    while let Some(&c) = self.s.get(self.i) {
                        self.i += 1;
                        if c == b'\'' {
                            if self.s.get(self.i) == Some(&b'\'') {
                                self.i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                }
                b'/' if self.s.get(self.i) == Some(&b'*') => match find(&self.s[self.i..], b"*/") {
                    Some(k) => self.i += k + 2,
                    None => self.i = self.s.len(),
                },
                _ => {}
            }
        }
    }
    fn keyword(&mut self) -> Parse<String> {
        self.skip();
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || matches!(self.s[self.i], b'_' | b'!'))
        {
            self.i += 1;
        }
        if start == self.i {
            return Err(());
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).to_ascii_uppercase())
    }
    fn integer(&mut self) -> Parse<u32> {
        let start = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()
            .and_then(|t| t.parse().ok())
            .ok_or(())
    }
    fn args(&mut self) -> Parse<Vec<Value>> {
        self.expect(b'(')?;
        let mut out = Vec::new();
        if self.peek() == Some(b')') {
            self.i += 1;
            return Ok(out);
        }
        loop {
            out.push(self.value()?);
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b')') => {
                    self.i += 1;
                    return Ok(out);
                }
                _ => return Err(()),
            }
        }
    }
    fn value(&mut self) -> Parse<Value> {
        match self.peek() {
            Some(b'#') => {
                self.i += 1;
                Ok(Value::Ref(self.integer()?))
            }
            Some(b'\'') => self.string(),
            Some(b'"') => {
                self.i += 1;
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'"' {
                    self.i += 1;
                }
                let t = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                self.i += 1;
                Ok(Value::Str(t))
            }
            Some(b'.') => {
                self.i += 1;
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'.' {
                    self.i += 1;
                }
                let w = String::from_utf8_lossy(&self.s[start..self.i]).to_ascii_uppercase();
                self.i += 1;
                Ok(Value::Enum(w))
            }
            Some(b'$') | Some(b'*') => {
                self.i += 1;
                Ok(Value::Unset)
            }
            Some(b'(') => Ok(Value::List(self.args()?)),
            Some(c) if c == b'-' || c == b'+' || c.is_ascii_digit() => {
                let start = self.i;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                    )
                {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[start..self.i])
                    .ok()
                    .and_then(|t| t.parse::<f64>().ok())
                    .map(Value::Num)
                    .ok_or(())
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let k = self.keyword()?;
                let a = self.args()?;
                Ok(Value::Typed(k, a))
            }
            _ => Err(()),
        }
    }
    fn string(&mut self) -> Parse<Value> {
        self.i += 1;
        let mut raw = Vec::new();
        loop {
            match self.s.get(self.i) {
                None => return Err(()),
                Some(b'\'') => {
                    if self.s.get(self.i + 1) == Some(&b'\'') {
                        raw.push(b'\'');
                        self.i += 2;
                    } else {
                        self.i += 1;
                        break;
                    }
                }
                Some(&c) => {
                    raw.push(c);
                    self.i += 1;
                }
            }
        }
        Ok(Value::Str(decode(&raw)))
    }
    /// `#12=NAME(...);` or `#12=(A(...)B(...));`
    fn statement(&mut self) -> Parse<(u32, Entity)> {
        let start = self.i;
        self.expect(b'#')?;
        let id = self.integer()?;
        self.expect(b'=')?;
        let mut parts = Vec::new();
        if self.peek() == Some(b'(') {
            self.i += 1;
            loop {
                if self.peek() == Some(b')') {
                    self.i += 1;
                    break;
                }
                let k = self.keyword()?;
                let a = self.args()?;
                parts.push((k, a));
            }
        } else {
            let k = self.keyword()?;
            let a = self.args()?;
            parts.push((k, a));
        }
        self.expect(b';')?;
        if parts.is_empty() {
            return Err(());
        }
        let at = (start, self.i);
        Ok((id, Entity { parts, at }))
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A string's escapes: `\X2\…\X0\` (UTF-16), `\X4\…\X0\`, `\X\hh`, `\S\c`.
fn decode(raw: &[u8]) -> String {
    let mut out = String::new();
    let mut plain: Vec<u8> = Vec::new();
    let flush = |plain: &mut Vec<u8>, out: &mut String| {
        out.push_str(&String::from_utf8_lossy(plain));
        plain.clear();
    };
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        if rest.starts_with(b"\\X2\\") || rest.starts_with(b"\\X4\\") {
            flush(&mut plain, &mut out);
            let width = if rest[2] == b'2' { 4 } else { 8 };
            let mut j = i + 4;
            let mut units = Vec::new();
            while j + width <= raw.len() && raw[j] != b'\\' {
                if let Some(v) = std::str::from_utf8(&raw[j..j + width])
                    .ok()
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                {
                    units.push(v);
                }
                j += width;
            }
            if width == 4 {
                let u16s: Vec<u16> = units.iter().map(|u| *u as u16).collect();
                out.push_str(&String::from_utf16_lossy(&u16s));
            } else {
                out.extend(units.iter().filter_map(|u| char::from_u32(*u)));
            }
            if raw[j..].starts_with(b"\\X0\\") {
                j += 4;
            }
            i = j;
            continue;
        }
        if rest.starts_with(b"\\X\\") && rest.len() >= 5 {
            if let Some(v) = std::str::from_utf8(&rest[3..5])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                flush(&mut plain, &mut out);
                out.push(v as char);
                i += 5;
                continue;
            }
        }
        if rest.starts_with(b"\\S\\") && rest.len() >= 4 {
            flush(&mut plain, &mut out);
            out.push((rest[3] as u32 + 128).try_into().unwrap_or('?'));
            i += 4;
            continue;
        }
        if rest.starts_with(b"\\\\") {
            plain.push(b'\\');
            i += 2;
            continue;
        }
        if rest.starts_with(b"\\P") && rest.len() >= 4 && rest[3] == b'\\' {
            i += 4;
            continue;
        }
        plain.push(raw[i]);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

impl<'t> Model<'t> {
    fn parse(text: &'t str, progress: &ReadProgress) -> Result<Self, StepError> {
        let head = text.trim_start_matches('\u{feff}').trim_start();
        if !head.starts_with("ISO-10303-21") {
            return Err(StepError::NotStep);
        }
        let mut p = Parser {
            s: text.as_bytes(),
            i: 0,
        };
        let mut ents = HashMap::new();
        let mut skipped = 0;
        progress.start(ReadStage::Parsing, text.len() as u64);
        let mut count = 0u32;
        loop {
            count = count.wrapping_add(1);
            if count.is_multiple_of(4096) {
                progress.advance(p.i as u64);
                if progress.cancelled() {
                    return Err(StepError::Cancelled);
                }
            }
            match p.peek() {
                None => break,
                Some(b'#') => {
                    let start = p.i;
                    match p.statement() {
                        Ok((id, e)) => {
                            ents.insert(id, e);
                        }
                        Err(()) => {
                            // One bad instance costs itself, not the file.
                            p.i = start;
                            p.skip_statement();
                            skipped += 1;
                        }
                    }
                }
                // The header, and the section markers.
                Some(_) => p.skip_statement(),
            }
        }
        if ents.is_empty() {
            return Err(StepError::Empty);
        }
        let mut ids: Vec<u32> = ents.keys().copied().collect();
        ids.sort_unstable();
        Ok(Self {
            text,
            ents,
            ids,
            skipped,
        })
    }

    fn get(&self, id: u32) -> Option<&Entity> {
        self.ents.get(&id)
    }
    /// An entity's words in the file, from its number to its semicolon.
    fn statement(&self, id: u32) -> Option<&'t str> {
        let (start, end) = self.get(id)?.at;
        self.text.get(start..end)
    }
    fn at(&self, v: &Value) -> Option<&Entity> {
        self.get(v.id()?)
    }
    fn part(&self, v: &Value, name: &str) -> Option<&[Value]> {
        self.at(v)?.part(name)
    }
    fn point(&self, v: &Value) -> Option<DVec3> {
        let a = self.part(v, "CARTESIAN_POINT")?;
        let c = arg(a, 1).list();
        if c.is_empty() {
            return None;
        }
        Some(DVec3::new(num(c, 0), num(c, 1), num(c, 2)))
    }
    fn direction(&self, v: &Value) -> Option<DVec3> {
        let a = self.part(v, "DIRECTION")?;
        let c = arg(a, 1).list();
        DVec3::new(num(c, 0), num(c, 1), num(c, 2)).try_normalize()
    }
    fn vector(&self, v: &Value) -> Option<DVec3> {
        let a = self.part(v, "VECTOR")?;
        Some(self.direction(arg(a, 1))? * num(a, 2))
    }
    fn vertex(&self, v: &Value) -> Option<DVec3> {
        let a = self.part(v, "VERTEX_POINT")?;
        self.point(arg(a, 1))
    }
    /// A placement as a frame; the world's when there is none.
    fn frame(&self, v: &Value) -> Frame {
        let identity = Frame::new(DVec3::ZERO, DVec3::Z, None);
        let Some(e) = self.at(v) else {
            return identity;
        };
        if let Some(a) = e.part("AXIS2_PLACEMENT_3D") {
            let o = self.point(arg(a, 1)).unwrap_or(DVec3::ZERO);
            let z = self.direction(arg(a, 2)).unwrap_or(DVec3::Z);
            return Frame::new(o, z, self.direction(arg(a, 3)));
        }
        if let Some(a) = e.part("AXIS2_PLACEMENT_2D") {
            let o = self.point(arg(a, 1)).unwrap_or(DVec3::ZERO);
            return Frame::new(o, DVec3::Z, self.direction(arg(a, 2)));
        }
        if let Some(a) = e.part("AXIS1_PLACEMENT") {
            let o = self.point(arg(a, 1)).unwrap_or(DVec3::ZERO);
            let z = self.direction(arg(a, 2)).unwrap_or(DVec3::Z);
            return Frame::new(o, z, None);
        }
        if let Some(a) = e.part("CARTESIAN_TRANSFORMATION_OPERATOR_3D") {
            // (name, description, axis1, axis2, local_origin, scale, axis3)
            let o = self.point(arg(a, 4)).unwrap_or(DVec3::ZERO);
            let x = self.direction(arg(a, 2));
            let z = self.direction(arg(a, 6)).unwrap_or(DVec3::Z);
            return Frame::new(o, z, x);
        }
        identity
    }

    /// Metres (or radians) per unit of the kind the file assigns first: the
    /// one it is all in, but for a representation that says it is in another.
    fn unit(&self, kind: &str) -> Option<f64> {
        let mut contexts = self.ids.iter().filter_map(|id| self.get(*id));
        contexts.find_map(|e| self.unit_in(e, kind))
    }
    /// The same of one context.
    fn unit_in(&self, context: &Entity, kind: &str) -> Option<f64> {
        let assigned = context.part("GLOBAL_UNIT_ASSIGNED_CONTEXT")?;
        let mut units = arg(assigned, 0).list().iter();
        units.find_map(|u| self.unit_factor(u, kind, 0))
    }
    /// What a representation's numbers are measured in.
    fn context(&self, representation: &Entity) -> Option<&Entity> {
        let args = representation
            .part("REPRESENTATION")
            .unwrap_or(representation.args());
        self.at(arg(args, 2))
    }
    /// Every face of a part's solids and surfaces, in the file's order:
    /// whether it is turned over, and what it is in, from the solid to the
    /// face itself.
    ///
    /// A shell counts once. Two solids of one part that have the same one are
    /// the same solid, said twice.
    fn each_face(&self, solids: &[Value], found: &mut dyn FnMut(u32, bool, &[u32])) {
        let mut shells = HashSet::new();
        for solid in solids {
            self.faces_in(solid, false, &mut Vec::new(), &mut shells, found);
        }
    }
    fn faces_in(
        &self,
        v: &Value,
        flip: bool,
        within: &mut Vec<u32>,
        shells: &mut HashSet<u32>,
        found: &mut dyn FnMut(u32, bool, &[u32]),
    ) {
        let (Some(id), Some(e), true) = (v.id(), self.at(v), within.len() < 12) else {
            return;
        };
        let a = e.args();
        within.push(id);
        match e.kind() {
            "MANIFOLD_SOLID_BREP" | "FACETED_BREP" => {
                self.faces_in(arg(a, 1), flip, within, shells, found);
            }
            "BREP_WITH_VOIDS" => {
                for shell in std::iter::once(arg(a, 1)).chain(arg(a, 2).list()) {
                    self.faces_in(shell, flip, within, shells, found);
                }
            }
            "SHELL_BASED_SURFACE_MODEL"
            | "FACE_BASED_SURFACE_MODEL"
            | "CLOSED_SHELL"
            | "OPEN_SHELL"
            | "CONNECTED_FACE_SET"
                if shells.insert(id) =>
            {
                for x in arg(a, 1).list() {
                    self.faces_in(x, flip, within, shells, found);
                }
            }
            "ORIENTED_CLOSED_SHELL" | "ORIENTED_OPEN_SHELL" | "ORIENTED_FACE" => {
                self.faces_in(arg(a, 2), flip ^ !flag(a, 3), within, shells, found);
            }
            "ADVANCED_FACE" | "FACE_SURFACE" | "FACE" => found(id, flip, within),
            _ => {}
        }
        within.pop();
    }
    fn unit_factor(&self, v: &Value, kind: &str, depth: u32) -> Option<f64> {
        let e = self.at(v)?;
        if depth > 4 || !e.is(kind) {
            return None;
        }
        if let Some(si) = e.part("SI_UNIT") {
            return Some(si_prefix(arg(si, 0).word()));
        }
        if let Some(c) = e.part("CONVERSION_BASED_UNIT") {
            let m = self.at(arg(c, 1))?;
            let a = [
                "MEASURE_WITH_UNIT",
                "LENGTH_MEASURE_WITH_UNIT",
                "PLANE_ANGLE_MEASURE_WITH_UNIT",
            ]
            .iter()
            .filter_map(|k| m.part(k))
            .find(|a| a.len() >= 2)?;
            let value = arg(a, 0).num()?;
            let base = self.unit_factor(arg(a, 1), kind, depth + 1)?;
            return Some(value * base);
        }
        None
    }
}

fn si_prefix(word: &str) -> f64 {
    match word {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------
// Geometry.

#[derive(Clone, Copy, Debug)]
struct Frame {
    o: DVec3,
    x: DVec3,
    y: DVec3,
    z: DVec3,
}

impl Frame {
    fn new(o: DVec3, z: DVec3, x: Option<DVec3>) -> Self {
        let z = z.try_normalize().unwrap_or(DVec3::Z);
        // Across from the axis; where the file does not say, along X as far
        // as that is across, and along Y where X is the axis itself.
        let across = |x: DVec3| {
            let x = x - z * x.dot(z);
            (x.length_squared() > 1e-12).then(|| x.normalize())
        };
        let x = x.and_then(across).or_else(|| across(DVec3::X));
        let x = x.unwrap_or_else(|| (DVec3::Y - z * z.y).normalize());
        Self {
            o,
            x,
            y: z.cross(x),
            z,
        }
    }
    fn local(&self, p: DVec3) -> DVec3 {
        let d = p - self.o;
        DVec3::new(d.dot(self.x), d.dot(self.y), d.dot(self.z))
    }
    fn at(&self, l: DVec3) -> DVec3 {
        self.o + self.x * l.x + self.y * l.y + self.z * l.z
    }
    fn matrix(&self) -> DAffine3 {
        DAffine3::from_cols(self.x, self.y, self.z, self.o)
    }
}

/// A non-uniform rational B-spline: a curve when `n_v` is one.
#[derive(Clone, Debug)]
struct Nurbs {
    pu: usize,
    pv: usize,
    ku: Vec<f64>,
    kv: Vec<f64>,
    nu: usize,
    nv: usize,
    /// Row-major, `nu` rows of `nv`.
    ctrl: Vec<DVec3>,
    w: Vec<f64>,
    closed: [bool; 2],
}

fn find_span(n: usize, p: usize, t: f64, k: &[f64]) -> usize {
    if t >= k[n] {
        let mut s = n - 1;
        while s > p && k[s] >= k[n] {
            s -= 1;
        }
        return s;
    }
    if t <= k[p] {
        let mut s = p;
        while s + 1 < n && k[s + 1] <= t {
            s += 1;
        }
        return s;
    }
    let (mut lo, mut hi) = (p, n);
    let mut mid = (lo + hi) / 2;
    while t < k[mid] || t >= k[mid + 1] {
        if t < k[mid] {
            hi = mid;
        } else {
            lo = mid;
        }
        mid = (lo + hi) / 2;
    }
    mid
}

/// The `p + 1` basis functions that are not zero at `t` (The NURBS Book, A2.2).
fn basis(span: usize, t: f64, p: usize, k: &[f64], n: &mut [f64; 16]) {
    let mut left = [0.0; 16];
    let mut right = [0.0; 16];
    n[0] = 1.0;
    for j in 1..=p {
        left[j] = t - k[span + 1 - j];
        right[j] = k[span + j] - t;
        let mut saved = 0.0;
        for r in 0..j {
            let den = right[r + 1] + left[j - r];
            let temp = if den.abs() > 0.0 { n[r] / den } else { 0.0 };
            n[r] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        n[j] = saved;
    }
}

impl Nurbs {
    // Every field once, checked against the others: a struct literal would
    // skip the checks.
    #[allow(clippy::too_many_arguments)]
    fn new(
        pu: usize,
        pv: usize,
        ku: Vec<f64>,
        kv: Vec<f64>,
        nu: usize,
        nv: usize,
        ctrl: Vec<DVec3>,
        w: Vec<f64>,
    ) -> Option<Self> {
        if pu > 15
            || pv > 15
            || nu <= pu
            || nv <= pv
            || ctrl.len() != nu * nv
            || w.len() != ctrl.len()
        {
            return None;
        }
        if ku.len() != nu + pu + 1 || kv.len() != nv + pv + 1 {
            return None;
        }
        if ku[nu] <= ku[pu] || kv[nv] <= kv[pv] {
            return None;
        }
        Some(Self {
            pu,
            pv,
            ku,
            kv,
            nu,
            nv,
            ctrl,
            w,
            closed: [false; 2],
        })
    }
    /// Where the `i`th control point of line `j` along an axis is.
    fn index(&self, axis: usize, i: usize, j: usize) -> usize {
        if axis == 0 {
            i * self.nv + j
        } else {
            j * self.nv + i
        }
    }
    /// The point at `t` of the spline that line `j` of the control points
    /// along an axis makes.
    fn line(&self, axis: usize, j: usize, t: f64) -> DVec3 {
        let (n, p, k) = if axis == 0 {
            (self.nu, self.pu, &self.ku)
        } else {
            (self.nv, self.pv, &self.kv)
        };
        let span = find_span(n, p, t, k);
        let mut b = [0.0; 16];
        basis(span, t, p, k, &mut b);
        let (mut sum, mut wsum) = (DVec3::ZERO, 0.0);
        for (i, b) in b.iter().enumerate().take(p + 1) {
            let at = self.index(axis, span - p + i, j);
            sum += self.ctrl[at] * *b * self.w[at];
            wsum += b * self.w[at];
        }
        if wsum.abs() > 0.0 {
            sum / wsum
        } else {
            sum
        }
    }
    fn domain(&self, axis: usize) -> (f64, f64) {
        if axis == 0 {
            (self.ku[self.pu], self.ku[self.nu])
        } else {
            (self.kv[self.pv], self.kv[self.nv])
        }
    }
    /// The pieces it is made of along an axis, each one polynomial.
    fn pieces(&self, axis: usize) -> usize {
        if axis == 0 {
            self.nu - self.pu
        } else {
            self.nv - self.pv
        }
    }
    /// See [`Surface::grain`].
    fn grain(&self, axis: usize) -> f64 {
        let (lo, hi) = self.domain(axis);
        let degree = [self.pu, self.pv][axis];
        (hi - lo) / (self.pieces(axis) * degree.saturating_sub(1).max(1)) as f64
    }
    fn fold(&self, axis: usize, t: f64) -> f64 {
        let (lo, hi) = self.domain(axis);
        if self.closed[axis] {
            lo + (t - lo).rem_euclid(hi - lo)
        } else {
            t.clamp(lo, hi)
        }
    }
    fn eval(&self, u: f64, v: f64) -> DVec3 {
        let u = self.fold(0, u);
        let v = self.fold(1, v);
        let su = find_span(self.nu, self.pu, u, &self.ku);
        let sv = find_span(self.nv, self.pv, v, &self.kv);
        let mut bu = [0.0; 16];
        let mut bv = [0.0; 16];
        basis(su, u, self.pu, &self.ku, &mut bu);
        basis(sv, v, self.pv, &self.kv, &mut bv);
        let mut sum = DVec3::ZERO;
        let mut wsum = 0.0;
        for (i, bu) in bu.iter().enumerate().take(self.pu + 1) {
            let row = (su - self.pu + i) * self.nv;
            for (j, bv) in bv.iter().enumerate().take(self.pv + 1) {
                let k = row + sv - self.pv + j;
                let b = bu * bv * self.w[k];
                sum += self.ctrl[k] * b;
                wsum += b;
            }
        }
        if wsum.abs() > 0.0 {
            sum / wsum
        } else {
            sum
        }
    }
}

fn expand_knots(mults: &[Value], knots: &[Value]) -> Vec<f64> {
    let mut out = Vec::new();
    for (m, k) in mults.iter().zip(knots) {
        let m = m.num().unwrap_or(1.0).max(0.0) as usize;
        let k = k.num().unwrap_or(0.0);
        out.extend(std::iter::repeat_n(k, m.min(64)));
    }
    out
}

/// The highest spline degree read, as `Nurbs::new` allows: checked before a
/// knot vector is sized from a degree the file chose.
const MAX_STEP_DEGREE: usize = 15;

/// A knot vector for a spline that does not write one.
fn made_knots(kind: &str, n: usize, p: usize) -> Vec<f64> {
    match kind {
        "UNIFORM" => (0..n + p + 1).map(|i| i as f64).collect(),
        "BEZIER" if p > 0 && (n - 1).is_multiple_of(p) => {
            let segments = (n - 1) / p;
            let mut k = vec![0.0; p + 1];
            for s in 1..segments {
                k.extend(std::iter::repeat_n(s as f64, p));
            }
            k.extend(std::iter::repeat_n(segments as f64, p + 1));
            k
        }
        _ => {
            // Clamped and uniform inside.
            let inner = n.saturating_sub(p + 1);
            let mut k = vec![0.0; p + 1];
            for i in 1..=inner {
                k.push(i as f64 / (inner + 1) as f64);
            }
            k.extend(std::iter::repeat_n(1.0, p + 1));
            k
        }
    }
}

fn spline_kind(e: &Entity) -> &'static str {
    if e.is("BEZIER_CURVE") || e.is("BEZIER_SURFACE") {
        "BEZIER"
    } else if e.is("UNIFORM_CURVE") || e.is("UNIFORM_SURFACE") {
        "UNIFORM"
    } else {
        "QUASI_UNIFORM"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Conic {
    Ellipse,
    Parabola,
    Hyperbola,
}

impl Conic {
    /// How much of its two axes a point of it is.
    fn at(self, t: f64) -> (f64, f64) {
        match self {
            Conic::Ellipse => (t.cos(), t.sin()),
            Conic::Parabola => (t * t, 2.0 * t),
            Conic::Hyperbola => (t.cosh(), t.sinh()),
        }
    }
    /// The parameter of the point that is this much of the axes.
    fn parameter(self, x: f64, y: f64) -> f64 {
        match self {
            Conic::Ellipse => y.atan2(x),
            Conic::Parabola => y * 0.5,
            Conic::Hyperbola => y.asinh(),
        }
    }
}

#[derive(Clone, Debug)]
enum Curve {
    Line {
        p: DVec3,
        d: DVec3,
    },
    /// About `o`, its axes `x` and `y` as long as it is: square to each other,
    /// except in one that [`Curve::seen_along`] a slant.
    Conic {
        kind: Conic,
        o: DVec3,
        x: DVec3,
        y: DVec3,
    },
    Spline(Nurbs),
    Polyline(Vec<DVec3>),
    /// One that is not known here, by what the file calls it: nothing where
    /// it has none.
    Unknown(String),
}

impl Curve {
    fn eval(&self, t: f64) -> DVec3 {
        match self {
            Curve::Line { p, d } => *p + *d * t,
            Curve::Conic { kind, o, x, y } => {
                let (a, b) = kind.at(t);
                *o + *x * a + *y * b
            }
            Curve::Spline(s) => s.eval(t, 0.0),
            Curve::Polyline(pts) => {
                let last = pts.len().saturating_sub(1);
                let t = t.clamp(0.0, last as f64);
                let i = (t.floor() as usize).min(last.saturating_sub(1));
                let f = t - i as f64;
                pts[i].lerp(pts[(i + 1).min(last)], f)
            }
            Curve::Unknown(_) => DVec3::ZERO,
        }
    }
    fn domain(&self) -> Option<(f64, f64)> {
        match self {
            Curve::Spline(s) => Some(s.domain(0)),
            Curve::Conic {
                kind: Conic::Ellipse,
                ..
            } => Some((0.0, TAU)),
            Curve::Polyline(p) => Some((0.0, p.len().saturating_sub(1) as f64)),
            _ => None,
        }
    }
    fn periodic(&self) -> Option<f64> {
        match self {
            Curve::Conic {
                kind: Conic::Ellipse,
                ..
            } => Some(TAU),
            Curve::Spline(s) if s.closed[0] => {
                let (lo, hi) = s.domain(0);
                Some(hi - lo)
            }
            _ => None,
        }
    }
    /// See [`Surface::grain`].
    fn grain(&self) -> f64 {
        match self {
            Curve::Line { .. } | Curve::Unknown(_) => f64::INFINITY,
            Curve::Conic {
                kind: Conic::Ellipse,
                ..
            } => PI / 2.0,
            Curve::Conic { .. } | Curve::Polyline(_) => 1.0,
            Curve::Spline(s) => s.grain(0),
        }
    }
    /// The curve as it looks along `dir`: drawn on a plane across it, each
    /// point at the parameter it had.
    fn seen_along(&self, dir: DVec3) -> Curve {
        let along = dir.normalize_or_zero();
        let drawn = |p: DVec3| p - along * p.dot(along);
        match self {
            Curve::Line { p, d } => Curve::Line {
                p: drawn(*p),
                d: drawn(*d),
            },
            Curve::Conic { kind, o, x, y } => Curve::Conic {
                kind: *kind,
                o: drawn(*o),
                x: drawn(*x),
                y: drawn(*y),
            },
            Curve::Spline(s) => {
                let mut s = s.clone();
                s.ctrl.iter_mut().for_each(|p| *p = drawn(*p));
                Curve::Spline(s)
            }
            Curve::Polyline(pts) => Curve::Polyline(pts.iter().map(|p| drawn(*p)).collect()),
            Curve::Unknown(kind) => Curve::Unknown(kind.clone()),
        }
    }
    /// The parameters that an edge from the first of `ends` to the other runs
    /// between: backwards unless it runs the `same` way, and all the way round
    /// where the two are one. That they are near does not make them one: an
    /// arc can be as short as that.
    fn between(&self, ends: [DVec3; 2], same: bool) -> (f64, f64) {
        let closed = ends[0].distance(ends[1]) <= 1e-7 * self.size();
        let [t1, mut t2] = ends.map(|p| self.closest(p, None));
        match (self.periodic(), self.domain()) {
            (Some(period), _) if closed => t2 = t1 + if same { period } else { -period },
            (Some(period), _) => {
                while same && t2 <= t1 {
                    t2 += period;
                }
                while !same && t2 >= t1 {
                    t2 -= period;
                }
            }
            (None, Some((lo, hi))) if closed => return if same { (lo, hi) } else { (hi, lo) },
            _ => {}
        }
        (t1, t2)
    }
    /// The parameter of the point nearest `p`.
    fn closest(&self, p: DVec3, hint: Option<f64>) -> f64 {
        match self {
            Curve::Line { p: o, d } => (p - *o).dot(*d) / d.length_squared().max(1e-300),
            Curve::Conic { kind, o, x, y } => {
                let d = p - *o;
                let (xx, xy, yy) = (x.length_squared(), x.dot(*y), y.length_squared());
                let (dx, dy) = (d.dot(*x), d.dot(*y));
                let det = xx * yy - xy * xy;
                if det > xx * yy * 1e-12 {
                    kind.parameter((dx * yy - dy * xy) / det, (dy * xx - dx * xy) / det)
                } else {
                    // Seen from its side.
                    0.0
                }
            }
            Curve::Polyline(pts) => {
                let mut best = (f64::MAX, 0.0);
                for i in 0..pts.len().saturating_sub(1) {
                    let (a, b) = (pts[i], pts[i + 1]);
                    let d = b - a;
                    let t = ((p - a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0);
                    let dist = (a + d * t).distance_squared(p);
                    if dist < best.0 {
                        best = (dist, i as f64 + t);
                    }
                }
                best.1
            }
            Curve::Spline(s) => least(
                |t| s.eval(t, 0.0).distance_squared(p),
                s.domain(0),
                self.looks(),
                hint.map(|h| s.fold(0, h)),
            ),
            Curve::Unknown(_) => 0.0,
        }
    }
    fn size(&self) -> f64 {
        let along = |p: &[DVec3]| p.windows(2).map(|w| w[0].distance(w[1])).sum();
        match self {
            Curve::Conic { x, y, .. } => x.length().max(y.length()),
            Curve::Spline(s) => along(&s.ctrl),
            Curve::Polyline(p) => along(p),
            Curve::Line { .. } | Curve::Unknown(_) => 0.0,
        }
    }
    /// How many looks along it find the part of it nearest something.
    fn looks(&self) -> usize {
        match self {
            Curve::Spline(s) => (s.nu * 8).clamp(16, 512),
            Curve::Polyline(p) => (p.len() * 4).clamp(16, 512),
            _ => 64,
        }
    }
}

/// Where `f` is least on `[lo, hi]`: near the best of `n` looks and `hint`.
fn least(f: impl Fn(f64) -> f64, (lo, hi): (f64, f64), n: usize, hint: Option<f64>) -> f64 {
    let step = (hi - lo) / n as f64;
    let best = (0..=n)
        .map(|i| lo + step * i as f64)
        .chain(hint)
        .map(|t| (f(t), t))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(lo, |x| x.1);
    golden(f, best - step, best + step, lo, hi)
}

/// The minimum of `f` on `[a, b]` (inside `[lo, hi]`), by golden section.
fn golden(f: impl Fn(f64) -> f64, a: f64, b: f64, lo: f64, hi: f64) -> f64 {
    let (mut a, mut b) = (a.max(lo), b.min(hi));
    let g = 0.618_033_988_749_895;
    let mut c = b - (b - a) * g;
    let mut d = a + (b - a) * g;
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..60 {
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - (b - a) * g;
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + (b - a) * g;
            fd = f(d);
        }
    }
    (a + b) * 0.5
}

#[derive(Debug)]
enum Surface {
    Plane(Frame),
    Cylinder(Frame, f64),
    /// Radius at the frame, and the tangent of the half angle.
    Cone(Frame, f64, f64),
    Sphere(Frame, f64),
    /// A sphere spread on a plane from the point opposite the frame's z: it
    /// has all of itself but that point on it once.
    Ball(Frame, f64),
    Torus(Frame, f64, f64),
    Spline(Box<Nurbs>, Vec<(DVec2, DVec3)>),
    /// The curve turned about the axis, `e` the direction the curve lies in
    /// if it and the axis lie in one plane.
    Revolution {
        curve: Rc<Curve>,
        o: DVec3,
        axis: DVec3,
        e: Option<DVec3>,
    },
    /// The curve carried along `dir`, `seen` what it looks like that way.
    Extrusion {
        curve: Rc<Curve>,
        dir: DVec3,
        seen: Curve,
    },
    Offset(Rc<Surface>, f64),
    /// See [`Curve::Unknown`].
    Unknown(String),
}

impl Surface {
    fn eval(&self, q: DVec2) -> DVec3 {
        let (u, v) = (q.x, q.y);
        match self {
            Surface::Plane(f) => f.at(DVec3::new(u, v, 0.0)),
            Surface::Cylinder(f, r) => f.at(DVec3::new(r * u.cos(), r * u.sin(), v)),
            Surface::Cone(f, r, t) => {
                let rr = r + v * t;
                f.at(DVec3::new(rr * u.cos(), rr * u.sin(), v))
            }
            Surface::Sphere(f, r) => f.at(DVec3::new(
                r * v.cos() * u.cos(),
                r * v.cos() * u.sin(),
                r * v.sin(),
            )),
            Surface::Ball(f, r) => {
                let d = 1.0 + q.length_squared();
                f.at(DVec3::new(2.0 * u, 2.0 * v, 2.0 - d) * (r / d))
            }
            Surface::Torus(f, big, small) => {
                let rr = big + small * v.cos();
                f.at(DVec3::new(rr * u.cos(), rr * u.sin(), small * v.sin()))
            }
            Surface::Spline(s, _) => s.eval(u, v),
            Surface::Revolution { curve, o, axis, .. } => {
                DQuat::from_axis_angle(*axis, u) * (curve.eval(v) - *o) + *o
            }
            Surface::Extrusion { curve, dir, .. } => curve.eval(u) + *dir * v,
            Surface::Offset(b, d) => b.eval(q) + b.normal(q) * *d,
            Surface::Unknown(_) => DVec3::ZERO,
        }
    }

    /// The unit normal, `∂u × ∂v` — the direction STEP's own normal points.
    fn normal(&self, q: DVec2) -> DVec3 {
        let (u, v) = (q.x, q.y);
        match self {
            Surface::Plane(f) => f.z,
            Surface::Cylinder(f, _) => f.x * u.cos() + f.y * u.sin(),
            Surface::Cone(f, r, t) => {
                let n = (f.x * u.cos() + f.y * u.sin() - f.z * *t).normalize();
                if r + v * t < 0.0 {
                    -n
                } else {
                    n
                }
            }
            Surface::Sphere(f, _) | Surface::Torus(f, _, _) => {
                f.x * (v.cos() * u.cos()) + f.y * (v.cos() * u.sin()) + f.z * v.sin()
            }
            Surface::Ball(f, _) => {
                let d = 1.0 + q.length_squared();
                (f.x * (2.0 * u) + f.y * (2.0 * v) + f.z * (2.0 - d)) / d
            }
            Surface::Offset(b, _) => b.normal(q),
            _ => self.fd_normal(q),
        }
    }

    fn spans(&self) -> DVec2 {
        match self {
            Surface::Spline(s, _) => {
                let (a, b) = s.domain(0);
                let (c, d) = s.domain(1);
                DVec2::new(b - a, d - c)
            }
            Surface::Revolution { curve, .. } => {
                DVec2::new(TAU, curve.domain().map(|(a, b)| b - a).unwrap_or(1.0))
            }
            Surface::Extrusion { curve, .. } => {
                DVec2::new(curve.domain().map(|(a, b)| b - a).unwrap_or(1.0), 1.0)
            }
            Surface::Offset(b, _) => b.spans(),
            _ => DVec2::ONE,
        }
    }

    /// How far along each parameter the surface bends no more than one look
    /// at the middle tells.
    fn grain(&self) -> DVec2 {
        let quarter = PI / 2.0;
        match self {
            Surface::Cylinder(..) | Surface::Cone(..) => DVec2::new(quarter, f64::INFINITY),
            Surface::Sphere(..) | Surface::Torus(..) => DVec2::splat(quarter),
            Surface::Spline(s, _) => DVec2::new(s.grain(0), s.grain(1)),
            Surface::Revolution { curve, .. } => DVec2::new(quarter, curve.grain()),
            Surface::Extrusion { curve, .. } => DVec2::new(curve.grain(), f64::INFINITY),
            Surface::Offset(b, _) => b.grain(),
            Surface::Plane(_) | Surface::Ball(..) | Surface::Unknown(_) => {
                DVec2::splat(f64::INFINITY)
            }
        }
    }

    fn fd_normal(&self, q: DVec2) -> DVec3 {
        let span = self.spans();
        let h = span * 1e-6;
        let mut q = q;
        for _ in 0..4 {
            let du = self.eval(q + DVec2::new(h.x, 0.0)) - self.eval(q - DVec2::new(h.x, 0.0));
            let dv = self.eval(q + DVec2::new(0.0, h.y)) - self.eval(q - DVec2::new(0.0, h.y));
            let n = du.cross(dv);
            if n.length() > 1e-9 * du.length() * dv.length() && n.length() > 0.0 {
                return n.normalize();
            }
            // A degenerate point — a pole: look from a little way in.
            q += span * 1e-3;
        }
        DVec3::Z
    }

    /// Where on the surface `p` is, near `hint` when there is one.
    fn invert(&self, p: DVec3, hint: Option<DVec2>) -> DVec2 {
        match self {
            Surface::Plane(f) => {
                let l = f.local(p);
                DVec2::new(l.x, l.y)
            }
            Surface::Cylinder(f, _) | Surface::Cone(f, _, _) => {
                let l = f.local(p);
                DVec2::new(l.y.atan2(l.x), l.z)
            }
            Surface::Sphere(f, _) => {
                let l = f.local(p);
                DVec2::new(l.y.atan2(l.x), l.z.atan2(l.x.hypot(l.y)))
            }
            Surface::Ball(f, _) => {
                let l = f.local(p);
                DVec2::new(l.x, l.y) / (l.length() + l.z)
            }
            Surface::Torus(f, big, _) => {
                let l = f.local(p);
                DVec2::new(l.y.atan2(l.x), l.z.atan2(l.x.hypot(l.y) - big))
            }
            Surface::Spline(s, grid) => invert_spline(s, grid, p, hint),
            Surface::Revolution { curve, o, axis, e } => {
                // How far along the axis and which way from it a point is.
                let place = |p: DVec3| {
                    let h = (p - *o).dot(*axis);
                    (h, p - *o - *axis * h)
                };
                let (h, out) = place(p);
                let r = out.length();
                let hint = hint.map(|x| x.y);
                let (v, from) = match (e, curve.domain()) {
                    (Some(e), _) => (curve.closest(*o + *axis * h + *e * r, hint), *e),
                    (None, Some(domain)) => {
                        // Each point of the curve goes round at its own angle.
                        let off = |t: f64| {
                            let (at, side) = place(curve.eval(t));
                            (at - h).powi(2) + (side.length() - r).powi(2)
                        };
                        let v = least(off, domain, curve.looks(), hint);
                        (v, place(curve.eval(v)).1)
                    }
                    (None, None) => {
                        // A line beside the axis, or a curve like one.
                        let (h0, h1) = (place(curve.eval(0.0)).0, place(curve.eval(1.0)).0);
                        let v = if h1 == h0 { 0.0 } else { (h - h0) / (h1 - h0) };
                        (v, place(curve.eval(v)).1)
                    }
                };
                let u = from.cross(out).dot(*axis).atan2(from.dot(out));
                DVec2::new(u, v)
            }
            Surface::Extrusion { curve, dir, seen } => {
                let along = dir.normalize();
                let u = seen.closest(p - along * p.dot(along), hint.map(|x| x.x));
                let v = (p - curve.eval(u)).dot(*dir) / dir.length_squared();
                DVec2::new(u, v)
            }
            Surface::Offset(b, _) => b.invert(p, hint),
            Surface::Unknown(_) => DVec2::ZERO,
        }
    }

    /// The period along each parameter, for a surface that closes on itself.
    fn periods(&self) -> [Option<f64>; 2] {
        match self {
            Surface::Cylinder(..) | Surface::Cone(..) | Surface::Sphere(..) => [Some(TAU), None],
            Surface::Torus(..) => [Some(TAU), Some(TAU)],
            Surface::Spline(s, _) => {
                let p = |a: usize| {
                    s.closed[a].then(|| {
                        let (lo, hi) = s.domain(a);
                        hi - lo
                    })
                };
                [p(0), p(1)]
            }
            Surface::Revolution { curve, .. } => [Some(TAU), curve.periodic()],
            Surface::Extrusion { curve, .. } => [curve.periodic(), None],
            Surface::Offset(b, _) => b.periods(),
            _ => [None, None],
        }
    }

    /// The ends of a parameter's range, where a face that winds once around
    /// the surface is closed off — a sphere's poles, a cone's apex.
    fn limits(&self, axis: usize) -> (Option<f64>, Option<f64>) {
        match (self, axis) {
            (Surface::Sphere(..), 1) => (Some(-PI / 2.0), Some(PI / 2.0)),
            (Surface::Cone(_, r, t), 1) if t.abs() > 1e-12 => {
                let apex = -r / t;
                if *t > 0.0 {
                    (Some(apex), None)
                } else {
                    (None, Some(apex))
                }
            }
            (Surface::Spline(s, _), a) => {
                let (lo, hi) = s.domain(a);
                (Some(lo), Some(hi))
            }
            (
                Surface::Revolution {
                    curve, o, axis: ax, ..
                },
                1,
            ) => match &**curve {
                Curve::Line { p, d } => {
                    // Where the line meets the axis, if it does.
                    let r0 = (*p - *o) - *ax * (*p - *o).dot(*ax);
                    let rd = *d - *ax * d.dot(*ax);
                    if rd.length_squared() <= 1e-24 * d.length_squared() {
                        return (None, None);
                    }
                    let t = -r0.dot(rd) / rd.length_squared();
                    let meets = (r0 + rd * t).length_squared() <= 1e-12 * r0.length_squared();
                    let t = meets.then_some(t);
                    (t, t)
                }
                c => c.domain().map_or((None, None), |(a, b)| (Some(a), Some(b))),
            },
            (Surface::Offset(b, _), a) => b.limits(a),
            _ => (None, None),
        }
    }

    /// The parameter that means nothing at `p` (at `q`): the angle on a
    /// sphere's or a cone's axis, or either parameter along a side of a
    /// spline that is drawn together into one point.
    fn singular(&self, p: DVec3, q: DVec2, eps: f64) -> Option<usize> {
        match self {
            Surface::Cone(f, _, _) | Surface::Sphere(f, _) => {
                let l = f.local(p);
                (l.x.hypot(l.y) < eps).then_some(0)
            }
            Surface::Revolution { o, axis, .. } => {
                let d = p - *o;
                ((d - *axis * d.dot(*axis)).length() < eps).then_some(0)
            }
            Surface::Spline(n, _) => (0..2).find(|a| {
                let (lo, hi) = n.domain(*a);
                let at = |t: f64| {
                    if *a == 0 {
                        n.eval(t, q.y)
                    } else {
                        n.eval(q.x, t)
                    }
                };
                let first = at(lo);
                (1..=4).all(|k| at(lo + (hi - lo) * k as f64 / 4.0).distance(first) < eps)
            }),
            Surface::Offset(b, _) => b.singular(p, q, eps),
            _ => None,
        }
    }
}

fn invert_spline(s: &Nurbs, grid: &[(DVec2, DVec3)], p: DVec3, hint: Option<DVec2>) -> DVec2 {
    let (ulo, uhi) = s.domain(0);
    let (vlo, vhi) = s.domain(1);
    let span = DVec2::new(uhi - ulo, vhi - vlo);
    let newton = |mut q: DVec2| -> (f64, DVec2) {
        let h = span * 1e-6;
        for _ in 0..30 {
            let r = s.eval(q.x, q.y) - p;
            let su = (s.eval(q.x + h.x, q.y) - s.eval(q.x - h.x, q.y)) / (2.0 * h.x);
            let sv = (s.eval(q.x, q.y + h.y) - s.eval(q.x, q.y - h.y)) / (2.0 * h.y);
            let (a11, a12, a22) = (su.dot(su), su.dot(sv), sv.dot(sv));
            let (b1, b2) = (-r.dot(su), -r.dot(sv));
            let det = a11 * a22 - a12 * a12;
            if det.abs() < 1e-300 {
                break;
            }
            let d = DVec2::new((b1 * a22 - b2 * a12) / det, (a11 * b2 - a12 * b1) / det);
            // A step no larger than a quarter of the domain: Newton far from
            // the answer overshoots.
            let d = d.clamp(-span * 0.25, span * 0.25);
            q += d;
            if !s.closed[0] {
                q.x = q.x.clamp(ulo, uhi);
            }
            if !s.closed[1] {
                q.y = q.y.clamp(vlo, vhi);
            }
            if d.abs().x < span.x * 1e-12 && d.abs().y < span.y * 1e-12 {
                break;
            }
        }
        let q = DVec2::new(s.fold(0, q.x), s.fold(1, q.y));
        (s.eval(q.x, q.y).distance_squared(p), q)
    };
    // Try the continuity hint first: consecutive points along a trim curve lie
    // right beside the previous answer, so converging near `p` skips scanning
    // the whole grid and running Newton a second time.
    if let Some(h) = hint {
        let tried = newton(DVec2::new(s.fold(0, h.x), s.fold(1, h.y)));
        if tried.0 <= 1e-14 {
            return tried.1;
        }
        let start = grid
            .iter()
            .min_by(|a, b| a.1.distance_squared(p).total_cmp(&b.1.distance_squared(p)))
            .map(|g| g.0)
            .unwrap_or(DVec2::new(ulo, vlo));
        let best = newton(start);
        return if tried.0 <= best.0 * (1.0 + 1e-9) {
            tried.1
        } else {
            best.1
        };
    }
    let start = grid
        .iter()
        .min_by(|a, b| a.1.distance_squared(p).total_cmp(&b.1.distance_squared(p)))
        .map(|g| g.0)
        .unwrap_or(DVec2::new(ulo, vlo));
    newton(start).1
}

// ---------------------------------------------------------------------------
// Reading: geometry into meshes, representations into a hierarchy.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Vertex(u32),
    Point(u32),
    Edge(u32, u32),
}

/// An edge's vertices and points, from its first vertex to its second.
type SampledEdge = Rc<(Vec<u32>, Vec<DVec3>)>;

/// What of a part is not drawn as its file has it.
#[derive(Debug, Default, PartialEq)]
struct Lost {
    /// Faces that could not be cut out of their surface or have not all of
    /// their bounds.
    faces: usize,
    /// The kinds that are not known here, of surfaces, whose faces are drawn
    /// flat over their edges, and of curves, drawn straight from end to end.
    surfaces: BTreeSet<String>,
    curves: BTreeSet<String>,
}

impl Lost {
    fn add(&mut self, other: Lost) {
        self.faces += other.faces;
        self.surfaces.extend(other.surfaces);
        self.curves.extend(other.curves);
    }
    /// For whoever opened the file.
    fn notes(&self) -> Vec<LossyNote> {
        let mut said = Vec::new();
        if self.faces > 0 {
            said.push(format!(
                "{} STEP faces that could not be followed exactly (drawn flat over their edges)",
                self.faces
            ));
        }
        let all = |kinds: &BTreeSet<String>| kinds.iter().cloned().collect::<Vec<_>>().join(", ");
        if !self.surfaces.is_empty() {
            said.push(format!("STEP surfaces of kind {}", all(&self.surfaces)));
        }
        if !self.curves.is_empty() {
            said.push(format!(
                "STEP curves of kind {} (drawn straight from end to end)",
                all(&self.curves)
            ));
        }
        let note = |what| LossyNote::Unsupported { what };
        said.into_iter().map(note).collect()
    }
}

#[derive(Default)]
struct MeshBuilder {
    positions: Vec<DVec3>,
    keys: HashMap<Key, u32>,
    edges: HashMap<u32, SampledEdge>,
    /// The surfaces each edge bounds whose parameters are not simply related
    /// to distance, for the edge to be cut finely enough for them.
    edge_surfaces: HashMap<u32, Vec<Rc<Surface>>>,
    /// The part's corners, for its size.
    lo: Option<(DVec3, DVec3)>,
    tris: Vec<[u32; 3]>,
    normals: Vec<[DVec3; 3]>,
    mats: Vec<i32>,
    /// How many of the triangles each of the part's faces is, in the order
    /// [`Model::each_face`] has them; none where that is not known.
    cut: Vec<u32>,
    lost: Lost,
}

impl MeshBuilder {
    fn grow(&mut self, p: DVec3) {
        self.lo = Some(match self.lo {
            Some((lo, hi)) => (lo.min(p), hi.max(p)),
            None => (p, p),
        });
    }
    fn key(&mut self, k: Key, at: DVec3) -> u32 {
        if let Some(id) = self.keys.get(&k) {
            return *id;
        }
        let id = self.vertex(at);
        self.keys.insert(k, id);
        id
    }
    fn vertex(&mut self, at: DVec3) -> u32 {
        self.positions.push(at);
        (self.positions.len() - 1) as u32
    }
    /// How long the edges are together that have a triangle on one side only.
    fn border(&self) -> f64 {
        let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &self.tris {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *sides.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        let long =
            |(a, b): (u32, u32)| self.positions[a as usize].distance(self.positions[b as usize]);
        let open = sides.into_iter().filter(|(_, n)| *n != 0);
        open.map(|(edge, _)| long(edge)).sum()
    }
    /// Lets go of the points no triangle has, such as those along the seam of
    /// a ball.
    fn drop_unused(&mut self) {
        let mut place = vec![u32::MAX; self.positions.len()];
        for i in self.tris.iter().flatten() {
            place[*i as usize] = 0;
        }
        let mut n = 0;
        for (i, at) in place.iter_mut().enumerate() {
            if *at == 0 {
                *at = n as u32;
                self.positions[n] = self.positions[i];
                n += 1;
            }
        }
        self.positions.truncate(n);
        for i in self.tris.iter_mut().flatten() {
            *i = place[*i as usize];
        }
    }
}

/// A face's boundary: its points in order, and each one's vertex.
struct Loop {
    ids: Vec<u32>,
    pts: Vec<DVec3>,
    /// The bound's orientation: whether the loop runs as the face's.
    orient: bool,
}

const GEOMETRY: &[&str] = &[
    "MANIFOLD_SOLID_BREP",
    "BREP_WITH_VOIDS",
    "FACETED_BREP",
    "SHELL_BASED_SURFACE_MODEL",
    "FACE_BASED_SURFACE_MODEL",
    "CLOSED_SHELL",
    "OPEN_SHELL",
];

struct Reader<'m> {
    m: &'m Model<'m>,
    progress: &'m ReadProgress,
    /// Faces cut so far, for the progress bar.
    faces_done: u64,
    /// How far a facet may stray from the true surface, in file units.
    tol: f64,
    /// Metres per length unit.
    length: f64,
    /// Radians per angle unit of the part being read.
    angle: f64,
    colours: HashMap<u32, [f64; 3]>,
    materials: Vec<ImportMaterial>,
    material_of: HashMap<[u32; 3], i32>,
    surfaces: HashMap<u32, Rc<Surface>>,
    curves: HashMap<u32, Rc<Curve>>,
    mesh: MeshBuilder,
    /// What the file says of each mesh's part, as a file of its own, with
    /// the mesh's place among the scene's and see [`MeshBuilder::cut`].
    parts: Vec<(usize, String, Vec<u32>)>,
    /// What is not drawn as the file has it, in all of its parts.
    lost: Lost,
}

impl<'m> Reader<'m> {
    fn new(m: &'m Model<'m>, length: f64, angle: f64, progress: &'m ReadProgress) -> Self {
        // The tolerance from the model's size: a part a few millimetres
        // across and a building get the same look.
        let mut lo = DVec3::splat(f64::MAX);
        let mut hi = DVec3::splat(f64::MIN);
        for e in m.ents.values() {
            if let Some(a) = e.part("CARTESIAN_POINT") {
                let c = arg(a, 1).list();
                if c.len() == 3 {
                    let p = DVec3::new(num(c, 0), num(c, 1), num(c, 2));
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        let diag = if hi.x >= lo.x {
            (hi - lo).length()
        } else {
            1.0
        };
        let tol = (diag * 4e-4).max(1e-9);
        let mut reader = Self {
            m,
            progress,
            faces_done: 0,
            tol,
            length,
            angle,
            colours: HashMap::new(),
            materials: Vec::new(),
            material_of: HashMap::new(),
            surfaces: HashMap::new(),
            curves: HashMap::new(),
            mesh: MeshBuilder::default(),
            parts: Vec::new(),
            lost: Lost::default(),
        };
        reader.find_colours();
        reader
    }

    // -- colours -----------------------------------------------------------

    fn find_colours(&mut self) {
        let m = self.m;
        for pass in ["STYLED_ITEM", "OVER_RIDING_STYLED_ITEM"] {
            for id in &m.ids {
                let Some(a) = m.get(*id).and_then(|e| e.part(pass)) else {
                    continue;
                };
                let (Some(item), Some(c)) = (arg(a, 2).id(), self.colour_in(arg(a, 1), 0)) else {
                    continue;
                };
                self.colours.insert(item, c);
            }
        }
    }

    fn colour_in(&self, v: &Value, depth: u32) -> Option<[f64; 3]> {
        if depth > 12 {
            return None;
        }
        match v {
            Value::List(l) => l.iter().find_map(|x| self.colour_in(x, depth + 1)),
            Value::Ref(_) => {
                let e = self.m.at(v)?;
                if let Some(a) = e.part("COLOUR_RGB") {
                    return Some([num(a, 1), num(a, 2), num(a, 3)]);
                }
                if let Some(a) = e.part("DRAUGHTING_PRE_DEFINED_COLOUR") {
                    return named_colour(arg(a, 0).text());
                }
                let k = e.kind();
                if e.is("CURVE_STYLE") || e.is("POINT_STYLE") || k.contains("HATCHING") {
                    return None;
                }
                if !(k.contains("STYLE") || k.contains("COLOUR") || k.starts_with("PRESENTATION")) {
                    return None;
                }
                e.parts
                    .iter()
                    .flat_map(|p| p.1.iter())
                    .find_map(|x| self.colour_in(x, depth + 1))
            }
            _ => None,
        }
    }

    fn material(&mut self, colour: Option<[f64; 3]>) -> i32 {
        let Some(c) = colour else {
            return -1;
        };
        let key = c.map(|x| (x.clamp(0.0, 1.0) * 1000.0).round() as u32);
        if let Some(i) = self.material_of.get(&key) {
            return *i;
        }
        let hex: String = c
            .iter()
            .map(|x| format!("{:02X}", (x.clamp(0.0, 1.0) * 255.0).round() as u8))
            .collect();
        let linear = c.map(|x| kreate_math::srgb_to_linear(x.clamp(0.0, 1.0) as f32));
        self.materials.push(ImportMaterial {
            name: format!("Colour {hex}"),
            base_color: [linear[0], linear[1], linear[2], 1.0],
            ..ImportMaterial::default()
        });
        let i = (self.materials.len() - 1) as i32;
        self.material_of.insert(key, i);
        i
    }

    // -- curves and surfaces -------------------------------------------------

    fn curve(&mut self, v: &Value) -> Rc<Curve> {
        let Some(id) = v.id() else {
            return Rc::new(Curve::Unknown(String::new()));
        };
        if let Some(c) = self.curves.get(&id) {
            return c.clone();
        }
        let c = Rc::new(self.make_curve(id, 0));
        self.curves.insert(id, c.clone());
        c
    }

    fn make_curve(&mut self, id: u32, depth: u32) -> Curve {
        let m = self.m;
        let none = Curve::Unknown(String::new());
        let Some(e) = m.get(id) else {
            return none;
        };
        if depth > 8 {
            return none;
        }
        if let Some(s) = self.spline(e, false) {
            return Curve::Spline(s);
        }
        let a = e.args();
        match e.kind() {
            "LINE" => match (m.point(arg(a, 1)), m.vector(arg(a, 2))) {
                (Some(p), Some(d)) if d.length_squared() > 0.0 => Curve::Line { p, d },
                _ => none,
            },
            "CIRCLE" | "ELLIPSE" | "PARABOLA" | "HYPERBOLA" => {
                let f = m.frame(arg(a, 1));
                let size = num(a, 2);
                let (kind, other) = match e.kind() {
                    "CIRCLE" => (Conic::Ellipse, size),
                    "PARABOLA" => (Conic::Parabola, size),
                    "ELLIPSE" => (Conic::Ellipse, num(a, 3)),
                    _ => (Conic::Hyperbola, num(a, 3)),
                };
                Curve::Conic {
                    kind,
                    o: f.o,
                    x: f.x * size,
                    y: f.y * other,
                }
            }
            "POLYLINE" => {
                let pts: Vec<DVec3> = arg(a, 1).list().iter().filter_map(|p| m.point(p)).collect();
                if pts.len() >= 2 {
                    Curve::Polyline(pts)
                } else {
                    none
                }
            }
            "SURFACE_CURVE"
            | "SEAM_CURVE"
            | "BOUNDED_SURFACE_CURVE"
            | "INTERSECTION_CURVE"
            | "TRIMMED_CURVE" => match arg(a, 1).id() {
                Some(c) => self.make_curve(c, depth + 1),
                None => none,
            },
            other => Curve::Unknown(other.to_string()),
        }
    }

    /// A B-spline curve or surface, simple or complex, rational or not.
    fn spline(&self, e: &Entity, surface: bool) -> Option<Nurbs> {
        let m = self.m;
        let (head, knots_part, rational) = if surface {
            (
                "B_SPLINE_SURFACE",
                "B_SPLINE_SURFACE_WITH_KNOTS",
                "RATIONAL_B_SPLINE_SURFACE",
            )
        } else {
            (
                "B_SPLINE_CURVE",
                "B_SPLINE_CURVE_WITH_KNOTS",
                "RATIONAL_B_SPLINE_CURVE",
            )
        };
        let simple_kinds: &[&str] = if surface {
            &[
                "B_SPLINE_SURFACE_WITH_KNOTS",
                "BEZIER_SURFACE",
                "UNIFORM_SURFACE",
                "QUASI_UNIFORM_SURFACE",
                "B_SPLINE_SURFACE",
            ]
        } else {
            &[
                "B_SPLINE_CURVE_WITH_KNOTS",
                "BEZIER_CURVE",
                "UNIFORM_CURVE",
                "QUASI_UNIFORM_CURVE",
                "B_SPLINE_CURVE",
            ]
        };
        // The head's fields (degree(s), points, form, closed…) and the knots.
        let (fields, knots, weights): (&[Value], Option<&[Value]>, Option<&[Value]>) =
            if !e.complex() {
                if !simple_kinds.contains(&e.kind()) {
                    return None;
                }
                let a = e.args();
                let n = if surface { 8 } else { 6 };
                let knots = (e.kind() == knots_part && a.len() > n).then(|| &a[n..]);
                (a.get(1..).unwrap_or(&[]), knots, None)
            } else {
                let head = e.part(head)?;
                (head, e.part(knots_part), e.part(rational))
            };
        let kind = spline_kind(e);
        if surface {
            let pu = num(fields, 0) as usize;
            let pv = num(fields, 1) as usize;
            let rows = arg(fields, 2).list();
            let nu = rows.len();
            let nv = rows.first().map(|r| r.list().len()).unwrap_or(0);
            // Checked before anything is sized by them: the degrees come from
            // the file, and a knot vector is allocated from them below.
            if nu == 0 || nv == 0 || pu > MAX_STEP_DEGREE || pv > MAX_STEP_DEGREE {
                return None;
            }
            let mut ctrl = Vec::with_capacity(nu * nv);
            for r in rows {
                if r.list().len() != nv {
                    return None;
                }
                for p in r.list() {
                    ctrl.push(m.point(p)?);
                }
            }
            let w: Vec<f64> = match weights {
                Some(w) => arg(w, 0)
                    .list()
                    .iter()
                    .flat_map(|r| r.list().iter().map(|x| x.num().unwrap_or(1.0)))
                    .collect(),
                None => vec![1.0; ctrl.len()],
            };
            let (ku, kv) = match knots {
                Some(k) => (
                    expand_knots(arg(k, 0).list(), arg(k, 2).list()),
                    expand_knots(arg(k, 1).list(), arg(k, 3).list()),
                ),
                None => (made_knots(kind, nu, pu), made_knots(kind, nv, pv)),
            };
            let mut s = Nurbs::new(pu, pv, ku, kv, nu, nv, ctrl, w)?;
            s.closed = [0, 1].map(|axis| self.comes_round(&s, axis));
            Some(s)
        } else {
            let p = num(fields, 0) as usize;
            let ctrl: Vec<DVec3> = arg(fields, 1)
                .list()
                .iter()
                .map(|x| m.point(x))
                .collect::<Option<_>>()?;
            let n = ctrl.len();
            if n == 0 || p > MAX_STEP_DEGREE {
                return None;
            }
            let w = match weights {
                Some(w) => arg(w, 0)
                    .list()
                    .iter()
                    .map(|x| x.num().unwrap_or(1.0))
                    .collect(),
                None => vec![1.0; n],
            };
            let ku = match knots {
                Some(k) => expand_knots(arg(k, 0).list(), arg(k, 1).list()),
                None => made_knots(kind, n, p),
            };
            let mut s = Nurbs::new(p, 0, ku, vec![0.0, 1.0], n, 1, ctrl, w)?;
            s.closed[0] = self.comes_round(&s, 0);
            Some(s)
        }
    }

    /// Whether a spline ends where it begins along an axis: not just near
    /// there, as one across a narrow strip does, but near for how far it
    /// goes. Its points need not say so: those of NX go on past the end.
    fn comes_round(&self, s: &Nurbs, axis: usize) -> bool {
        let (n, lines) = if axis == 0 {
            (s.nu, s.nv)
        } else {
            (s.nv, s.nu)
        };
        let far = |j: usize| {
            (1..n)
                .map(|i| s.ctrl[s.index(axis, i - 1, j)].distance(s.ctrl[s.index(axis, i, j)]))
                .sum::<f64>()
        };
        let long = (0..lines).map(far).fold(0.0, f64::max);
        let near = self.tol.min(long * 1e-2);
        let (lo, hi) = s.domain(axis);
        long > 0.0 && (0..lines).all(|j| s.line(axis, j, lo).distance(s.line(axis, j, hi)) < near)
    }

    fn surface(&mut self, v: &Value) -> Rc<Surface> {
        let Some(id) = v.id() else {
            return Rc::new(Surface::Unknown(String::new()));
        };
        if let Some(s) = self.surfaces.get(&id) {
            return s.clone();
        }
        let s = Rc::new(self.make_surface(id, 0));
        self.surfaces.insert(id, s.clone());
        s
    }

    fn make_surface(&mut self, id: u32, depth: u32) -> Surface {
        let m = self.m;
        let none = Surface::Unknown(String::new());
        let Some(e) = m.get(id) else {
            return none;
        };
        if depth > 6 {
            return none;
        }
        // One made from a curve that is not known is not known either.
        let made_of = |curve: &Curve| match curve {
            Curve::Unknown(kind) => Some(Surface::Unknown(format!("{} of {kind}", e.kind()))),
            _ => None,
        };
        if let Some(s) = self.spline(e, true) {
            let (ulo, uhi) = s.domain(0);
            let (vlo, vhi) = s.domain(1);
            // As fine as the surface is: one wound up like a thread has turns
            // that lie closer together than a fixed number of points would.
            let [mut nu, mut nv] = [0, 1].map(|a| (s.pieces(a) * 3).clamp(24, 1200));
            while (nu + 1) * (nv + 1) > 40_000 {
                if nu > nv {
                    nu = (nu * 3 / 4).max(24);
                } else {
                    nv = (nv * 3 / 4).max(24);
                }
            }
            let mut grid = Vec::with_capacity((nu + 1) * (nv + 1));
            for i in 0..=nu {
                for j in 0..=nv {
                    let q = DVec2::new(
                        ulo + (uhi - ulo) * i as f64 / nu as f64,
                        vlo + (vhi - vlo) * j as f64 / nv as f64,
                    );
                    grid.push((q, s.eval(q.x, q.y)));
                }
            }
            return Surface::Spline(Box::new(s), grid);
        }
        let a = e.args();
        match e.kind() {
            "PLANE" => Surface::Plane(m.frame(arg(a, 1))),
            "CYLINDRICAL_SURFACE" => Surface::Cylinder(m.frame(arg(a, 1)), num(a, 2)),
            "CONICAL_SURFACE" => {
                let mut half = num(a, 3) * self.angle;
                // Some writers give degrees whatever their unit says.
                if half.abs() >= PI / 2.0 {
                    half = half.to_radians() / self.angle;
                }
                Surface::Cone(m.frame(arg(a, 1)), num(a, 2), half.tan())
            }
            "SPHERICAL_SURFACE" => Surface::Sphere(m.frame(arg(a, 1)), num(a, 2)),
            "TOROIDAL_SURFACE" | "DEGENERATE_TOROIDAL_SURFACE" => {
                Surface::Torus(m.frame(arg(a, 1)), num(a, 2), num(a, 3))
            }
            "SURFACE_OF_REVOLUTION" => {
                let curve = self.curve(arg(a, 1));
                if let Some(unknown) = made_of(&curve) {
                    return unknown;
                }
                let ax = m.frame(arg(a, 2));
                let (o, axis) = (ax.o, ax.z);
                // The side of the axis the profile lies on.
                let samples: Vec<DVec3> = match curve.domain() {
                    Some((lo, hi)) => (0..=32)
                        .map(|i| lo + (hi - lo) * f64::from(i) / 32.0)
                        .collect(),
                    None => vec![0.0, 1.0, -1.0],
                }
                .into_iter()
                .map(|t| {
                    let d = curve.eval(t) - o;
                    d - axis * d.dot(axis)
                })
                .collect();
                let far = samples
                    .iter()
                    .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
                    .copied()
                    .unwrap_or_default();
                let e = far
                    .try_normalize()
                    .unwrap_or_else(|| Frame::new(o, axis, None).x);
                // It need not lie in a plane with the axis.
                let across = axis.cross(e);
                let flat = samples
                    .iter()
                    .all(|d| d.dot(across).abs() <= 1e-6 * far.length());
                let e = flat.then_some(e);
                Surface::Revolution { curve, o, axis, e }
            }
            "SURFACE_OF_LINEAR_EXTRUSION" => match m.vector(arg(a, 2)) {
                Some(dir) if dir.length_squared() > 0.0 => {
                    let curve = self.curve(arg(a, 1));
                    if let Some(unknown) = made_of(&curve) {
                        return unknown;
                    }
                    let seen = curve.seen_along(dir);
                    Surface::Extrusion { curve, dir, seen }
                }
                _ => none,
            },
            "OFFSET_SURFACE" => match arg(a, 1).id().map(|b| self.make_surface(b, depth + 1)) {
                Some(Surface::Unknown(kind)) => Surface::Unknown(kind),
                Some(base) => Surface::Offset(Rc::new(base), num(a, 2)),
                None => none,
            },
            "RECTANGULAR_TRIMMED_SURFACE" | "CURVE_BOUNDED_SURFACE" => match arg(a, 1).id() {
                Some(b) => self.make_surface(b, depth + 1),
                None => none,
            },
            other => Surface::Unknown(other.to_string()),
        }
    }

    // -- edges and loops -----------------------------------------------------

    fn segments(&self, radius: f64, sweep: f64) -> usize {
        if radius <= 0.0 {
            return 1;
        }
        let step = if self.tol < radius {
            2.0 * (1.0 - self.tol / radius).acos()
        } else {
            PI / 2.0
        };
        let step = step.clamp(2f64.to_radians(), 12f64.to_radians());
        ((sweep.abs() / step).ceil() as usize).clamp(1, 2000)
    }

    /// Points along `f` from `a` to `b`, closer together where it bends.
    fn adapt(
        &self,
        f: &dyn Fn(f64) -> DVec3,
        a: f64,
        b: f64,
        n0: usize,
        out: &mut Vec<(f64, DVec3)>,
    ) {
        #[allow(clippy::too_many_arguments)]
        fn go(
            f: &dyn Fn(f64) -> DVec3,
            tol: f64,
            a: f64,
            pa: DVec3,
            b: f64,
            pb: DVec3,
            depth: u32,
            out: &mut Vec<(f64, DVec3)>,
        ) {
            let m = (a + b) * 0.5;
            let pm = f(m);
            if depth < 10 && pm.distance((pa + pb) * 0.5) > tol {
                go(f, tol, a, pa, m, pm, depth + 1, out);
                go(f, tol, m, pm, b, pb, depth + 1, out);
            } else {
                out.push((b, pb));
            }
        }
        let n0 = n0.max(1);
        let mut prev = (a, f(a));
        out.push(prev);
        for i in 1..=n0 {
            let t = a + (b - a) * i as f64 / n0 as f64;
            let p = f(t);
            go(f, self.tol, prev.0, prev.1, t, p, 0, out);
            prev = (t, p);
        }
    }

    /// An edge's points from its first vertex to its second, both included.
    fn sample_edge(&mut self, a: &[Value]) -> Option<Vec<DVec3>> {
        let m = self.m;
        let p1 = m.vertex(arg(a, 1))?;
        let p2 = m.vertex(arg(a, 2))?;
        let same = flag(a, 4);
        let curve = self.curve(arg(a, 3));
        let (t1, t2) = curve.between([p1, p2], same);
        let mut pts = match &*curve {
            Curve::Conic {
                kind: Conic::Ellipse,
                x,
                y,
                ..
            } => {
                let n = self.segments(x.length().max(y.length()), t2 - t1);
                (0..=n)
                    .map(|i| curve.eval(t1 + (t2 - t1) * i as f64 / n as f64))
                    .collect()
            }
            Curve::Conic { .. } | Curve::Spline(_) => {
                let n0 = match &*curve {
                    Curve::Spline(s) => {
                        let (lo, hi) = s.domain(0);
                        let share = ((t2 - t1).abs() / (hi - lo)).clamp(0.0, 1.0);
                        (s.nu as f64 * 2.0 * share).ceil() as usize
                    }
                    _ => 2,
                };
                let mut out = Vec::new();
                self.adapt(&|t| curve.eval(t), t1, t2, n0.max(2), &mut out);
                out.into_iter().map(|x| x.1).collect()
            }
            Curve::Polyline(_) => {
                let mut out = vec![curve.eval(t1)];
                let (lo, hi) = (t1.min(t2), t1.max(t2));
                let mut inner: Vec<f64> = (lo.floor() as i64 + 1..=hi.ceil() as i64 - 1)
                    .map(|i| i as f64)
                    .filter(|t| *t > lo && *t < hi)
                    .collect();
                if t2 < t1 {
                    inner.reverse();
                }
                out.extend(inner.iter().map(|t| curve.eval(*t)));
                out.push(curve.eval(t2));
                out
            }
            Curve::Unknown(kind) if !kind.is_empty() => {
                self.mesh.lost.curves.insert(kind.clone());
                vec![p1, p2]
            }
            _ => vec![p1, p2],
        };
        if pts.len() < 2 {
            pts = vec![p1, p2];
        }
        pts[0] = p1;
        let last = pts.len() - 1;
        pts[last] = p2;
        Some(pts)
    }

    fn edge(&mut self, id: u32) -> Option<SampledEdge> {
        if let Some(c) = self.mesh.edges.get(&id) {
            return Some(c.clone());
        }
        let m = self.m;
        let a = m.get(id)?.part("EDGE_CURVE")?;
        let pts = self.sample_edge(a)?;
        let pts = self.densify(id, pts);
        let (v1, v2) = (arg(a, 1).id()?, arg(a, 2).id()?);
        let last = pts.len() - 1;
        let ids: Vec<u32> = pts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let key = if i == 0 {
                    Key::Vertex(v1)
                } else if i == last {
                    Key::Vertex(v2)
                } else {
                    Key::Edge(id, i as u32)
                };
                self.mesh.key(key, *p)
            })
            .collect();
        let c = Rc::new((ids, pts));
        self.mesh.edges.insert(id, c.clone());
        Some(c)
    }

    /// More points along an edge where a surface it bounds would see a
    /// straight step between two of them as a curve. A spline's parameters
    /// can run fast in one place and slow in another, so a segment that is
    /// straight in space may be bent on the surface's parameters, and a face
    /// triangulated there would never meet its own boundary. Both faces of
    /// the edge share what this adds, so they still meet without a crack.
    fn densify(&self, edge: u32, pts: Vec<DVec3>) -> Vec<DVec3> {
        let Some(surfaces) = self.mesh.edge_surfaces.get(&edge) else {
            return pts;
        };
        let mut out = Vec::with_capacity(pts.len());
        let bent = |a: DVec3, b: DVec3, ua: &[DVec2]| -> Option<Vec<DVec2>> {
            let mid = (a + b) * 0.5;
            let mut ubs = Vec::with_capacity(surfaces.len());
            let mut bad = false;
            for (s, ua) in surfaces.iter().zip(ua) {
                let mut ub = s.invert(b, Some(*ua));
                for (k, period) in s.periods().iter().enumerate() {
                    if let Some(p) = period {
                        ub[k] -= p * ((ub[k] - ua[k]) / p).round();
                    }
                }
                if s.eval((*ua + ub) * 0.5).distance(mid) > 2.0 * self.tol {
                    bad = true;
                }
                ubs.push(ub);
            }
            (!bad).then_some(ubs)
        };
        let first: Vec<DVec2> = surfaces.iter().map(|s| s.invert(pts[0], None)).collect();
        out.push(pts[0]);
        let mut ua = first;
        for w in pts.windows(2) {
            // A stack of the segment's pieces, nearest first.
            let mut todo = vec![(w[1], 0u32)];
            let mut a = w[0];
            while let Some((b, depth)) = todo.pop() {
                let check = (depth < 8 && a.distance(b) > self.tol).then(|| bent(a, b, &ua));
                match check {
                    Some(None) => {
                        todo.push((b, depth + 1));
                        todo.push(((a + b) * 0.5, depth + 1));
                    }
                    Some(Some(ub)) => {
                        out.push(b);
                        ua = ub;
                        a = b;
                    }
                    None => {
                        out.push(b);
                        ua = surfaces
                            .iter()
                            .zip(&ua)
                            .map(|(s, u)| s.invert(b, Some(*u)))
                            .collect();
                        a = b;
                    }
                }
            }
        }
        out
    }

    /// Grows the part's box by a face, and notes, for each edge it has, its
    /// surface, if that is one [`Reader::densify`] must look at.
    fn gather(&mut self, face: u32) {
        let m = self.m;
        let Some(e) = m.get(face) else {
            return;
        };
        let a = e.args();
        let s = (e.kind() != "FACE").then(|| self.surface(arg(a, 2)));
        let mut bounded = false;
        let bent = s.as_deref().is_some_and(|s| {
            matches!(
                s,
                Surface::Spline(..)
                    | Surface::Revolution { .. }
                    | Surface::Extrusion { .. }
                    | Surface::Offset(..)
            )
        });
        for b in arg(a, 1).list() {
            let Some(bound) = m
                .part(b, "FACE_OUTER_BOUND")
                .or_else(|| m.part(b, "FACE_BOUND"))
            else {
                continue;
            };
            if let Some(poly) = m.part(arg(bound, 1), "POLY_LOOP") {
                bounded = true;
                for p in arg(poly, 1).list() {
                    if let Some(p) = m.point(p) {
                        self.mesh.grow(p);
                    }
                }
                continue;
            }
            let Some(edges) = m.part(arg(bound, 1), "EDGE_LOOP") else {
                continue;
            };
            bounded = true;
            for oe in arg(edges, 1).list() {
                let Some(edge) = m.part(oe, "ORIENTED_EDGE").and_then(|o| arg(o, 3).id()) else {
                    continue;
                };
                if let Some(ec) = m.get(edge).and_then(|e| e.part("EDGE_CURVE")) {
                    self.reach(ec);
                }
                if let (true, Some(s)) = (bent, &s) {
                    let list = self.mesh.edge_surfaces.entry(edge).or_default();
                    if !list.iter().any(|x| Rc::ptr_eq(x, s)) {
                        list.push(s.clone());
                    }
                }
            }
        }
        // All of a ball or a ring, which no edge gives the size of.
        let whole = match s.as_deref() {
            Some(Surface::Sphere(f, r)) => Some((f.o, *r)),
            Some(Surface::Torus(f, big, small)) => Some((f.o, big + small)),
            _ => None,
        };
        if let (false, Some((middle, r))) = (bounded, whole) {
            self.mesh.grow(middle - DVec3::splat(r));
            self.mesh.grow(middle + DVec3::splat(r));
        }
    }

    /// Grows the part's box by an edge: by its ends, and by what is between
    /// them where that is round. A circle has the one vertex, and a part whose
    /// edges all are circles would be no larger than its axis.
    fn reach(&mut self, edge: &[Value]) {
        let m = self.m;
        let (Some(p1), Some(p2)) = (m.vertex(arg(edge, 1)), m.vertex(arg(edge, 2))) else {
            return;
        };
        self.mesh.grow(p1);
        self.mesh.grow(p2);
        let curve = self.curve(arg(edge, 3));
        match &*curve {
            Curve::Conic { .. } => {
                let (t1, t2) = curve.between([p1, p2], flag(edge, 4));
                for i in 1..8 {
                    self.mesh
                        .grow(curve.eval(t1 + (t2 - t1) * f64::from(i) / 8.0));
                }
            }
            Curve::Spline(s) if p1 == p2 => s.ctrl.iter().for_each(|p| self.mesh.grow(*p)),
            _ => {}
        }
    }

    /// A bound's points. `None` where the file has not all of what they are
    /// made of.
    fn loop_points(&mut self, v: &Value, orient: bool) -> Option<Loop> {
        let m = self.m;
        let e = m.at(v)?;
        let a = e.args();
        let mut ids = Vec::new();
        let mut pts = Vec::new();
        match e.kind() {
            "EDGE_LOOP" => {
                for oe in arg(a, 1).list() {
                    let o = m.part(oe, "ORIENTED_EDGE")?;
                    let forward = flag(o, 4);
                    let edge = self.edge(arg(o, 3).id()?)?;
                    let n = edge.0.len();
                    for k in 0..n - 1 {
                        let i = if forward { k } else { n - 1 - k };
                        ids.push(edge.0[i]);
                        pts.push(edge.1[i]);
                    }
                }
            }
            "POLY_LOOP" => {
                for p in arg(a, 1).list() {
                    let at = m.point(p)?;
                    ids.push(self.mesh.key(Key::Point(p.id()?), at));
                    pts.push(at);
                }
                // A closing point repeating the first.
                if pts.len() > 1 && ids.first() == ids.last() {
                    ids.pop();
                    pts.pop();
                }
            }
            // A point, which bounds nothing.
            "VERTEX_LOOP" => {}
            _ => return None,
        }
        Some(Loop { ids, pts, orient })
    }

    // -- faces -----------------------------------------------------------------

    /// Cuts one of the part's faces, which is `within` other things, into
    /// triangles. The colour of the innermost that has one is its.
    fn face(&mut self, id: u32, flip: bool, within: &[u32]) {
        let m = self.m;
        let Some(e) = m.get(id) else {
            return;
        };
        self.faces_done += 1;
        if self.faces_done.is_multiple_of(64) {
            self.progress.advance(self.faces_done);
        }
        if self.progress.cancelled() {
            return;
        }
        self.mesh.cut.push(0);
        let colour = within.iter().rev().find_map(|id| self.colours.get(id));
        let colour = colour.copied();
        let a = e.args();
        let bounds = arg(a, 1).list();
        let (surface, same) = match e.kind() {
            "FACE" => (None, true),
            _ => (Some(arg(a, 2)), flag(a, 3)),
        };
        let mut loops: Vec<Loop> = Vec::new();
        // Whether all it is bounded by is a point, if anything.
        let mut whole = true;
        for b in bounds {
            let bound = m.at(b).and_then(|e| {
                let args = e.part("FACE_OUTER_BOUND").or(e.part("FACE_BOUND"))?;
                Some((e.is("FACE_OUTER_BOUND"), args))
            });
            let Some((outer, ba)) = bound else {
                self.mesh.lost.faces += 1;
                whole = false;
                continue;
            };
            whole &= m.part(arg(ba, 1), "VERTEX_LOOP").is_some();
            match self.loop_points(arg(ba, 1), flag(ba, 2)) {
                Some(l) if l.pts.len() < 3 => {}
                Some(l) if outer => loops.insert(0, l),
                Some(l) => loops.push(l),
                None => self.mesh.lost.faces += 1,
            }
        }
        if loops.is_empty() {
            // It is all of its surface.
            if let (Some(s), true) = (surface, whole) {
                let s = self.surface(s);
                let mat = self.material(colour);
                self.cut_out(&s, &[], same, flip, mat);
            }
            return;
        }
        // The outside of a flat face is its largest loop. A file need not say
        // which that is: NX and CATIA call each of them no more than a bound.
        let outer = (0..loops.len())
            .rev()
            .max_by(|a, b| {
                let size = |i: usize| newell(&loops[i].pts).length_squared();
                size(*a).total_cmp(&size(*b))
            })
            .unwrap_or(0);
        let mat = self.material(colour);
        let surface = surface.map(|s| self.surface(s));
        let done = match surface.as_deref() {
            Some(Surface::Plane(f)) => {
                let sign = if same != flip { 1.0 } else { -1.0 };
                self.planar(*f, sign, &loops, outer, mat);
                true
            }
            None => false,
            Some(s) => self.cut_out(s, &loops, same, flip, mat),
        };
        if !done {
            // Flat over the edges, facing the way the outer loop runs.
            let round = &loops[outer];
            let mut n = newell(&round.pts);
            if !round.orient {
                n = -n;
            }
            if flip {
                n = -n;
            }
            if let Some(n) = n.try_normalize() {
                let plane = Frame::new(round.pts[0], n, None);
                self.planar(plane, 1.0, &loops, outer, mat);
            }
        }
    }

    /// Cuts a face out of its surface, which is not a plane, or notes that it
    /// could not be.
    fn cut_out(&mut self, s: &Surface, loops: &[Loop], same: bool, flip: bool, mat: i32) -> bool {
        if let Surface::Unknown(kind) = s {
            if kind.is_empty() {
                self.mesh.lost.faces += 1;
            } else {
                self.mesh.lost.surfaces.insert(kind.clone());
            }
            return false;
        }
        let cut = self.curved(s, loops, same, flip, mat).is_ok();
        self.mesh.lost.faces += usize::from(!cut);
        cut
    }

    fn push_tri(&mut self, ids: [u32; 3], normals: [DVec3; 3], mat: i32) {
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            return;
        }
        self.mesh.tris.push(ids);
        self.mesh.normals.push(normals);
        self.mesh.mats.push(mat);
        if let Some(cut) = self.mesh.cut.last_mut() {
            *cut += 1;
        }
    }

    /// A flat face: its loops in the plane, triangulated, `outer` the one
    /// round the others. `sign` turns the plane's normal to the face's.
    fn planar(&mut self, f: Frame, sign: f64, loops: &[Loop], outer: usize, mat: i32) {
        let mut loops: Vec<&Loop> = loops.iter().collect();
        loops.swap(0, outer);
        let rings: Vec<Vec<DVec2>> = loops
            .iter()
            .map(|l| {
                l.pts
                    .iter()
                    .map(|p| {
                        let q = f.local(*p);
                        DVec2::new(q.x, q.y)
                    })
                    .collect()
            })
            .collect();
        let ids: Vec<u32> = loops.iter().flat_map(|l| l.ids.iter().copied()).collect();
        let n = f.z * sign;
        for t in triangulate(&rings) {
            let mut c = t.map(|i| ids[i]);
            if sign < 0.0 {
                c.swap(1, 2);
            }
            self.push_tri(c, [n; 3], mat);
        }
    }

    // -- the hierarchy -----------------------------------------------------------

    fn read_into(&mut self, scene: &mut ImportScene, file_name: &str) -> Result<(), StepError> {
        let m = self.m;
        // Representations, and which are the same shape.
        let mut reps: Vec<u32> = Vec::new();
        for id in &m.ids {
            if rep_items(m.get(*id).expect("listed")).is_some() {
                reps.push(*id);
            }
        }
        let index: HashMap<u32, usize> = reps.iter().enumerate().map(|(i, r)| (*r, i)).collect();
        let mut parent: Vec<usize> = (0..reps.len()).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }

        // Each is measured in what its own context says: an assembly can have
        // parts in inches among others in millimetres.
        let (length, angle) = (self.length, self.angle);
        let measures = |rep: u32| m.measures(m.get(rep).expect("listed"), length, angle);
        // One of its placements, in the unit the scene is in.
        let placement = |v: &Value, rep: u32| {
            let mut frame = m.frame(v);
            frame.o *= measures(rep).length / length;
            frame.matrix()
        };

        // Product definitions and their representations, for names and to
        // tell an assembly's parent from its child.
        let mut pd_rep: HashMap<u32, u32> = HashMap::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        for id in &m.ids {
            let e = m.get(*id).expect("listed");
            let Some(a) = e.part("SHAPE_DEFINITION_REPRESENTATION") else {
                continue;
            };
            let Some(rep) = arg(a, 1).id() else { continue };
            let Some(pds) = m.part(arg(a, 0), "PRODUCT_DEFINITION_SHAPE") else {
                continue;
            };
            if let Some(pd) = arg(pds, 2).id() {
                pd_rep.insert(pd, rep);
                if let Some(n) = self.product_name(pd) {
                    names.entry(rep).or_insert(n);
                }
            }
        }

        // Links: a child shape placed in a parent.
        struct Link {
            child: u32,
            parent: u32,
            t: DAffine3,
        }
        let mut links: Vec<Link> = Vec::new();
        let mut placed_by: HashMap<u32, (u32, u32)> = HashMap::new(); // relationship → (parent pd, child pd)
        for id in &m.ids {
            let e = m.get(*id).expect("listed");
            if let Some(a) = e.part("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION") {
                let (Some(rel), Some(pds)) = (
                    arg(a, 0).id(),
                    m.part(arg(a, 1), "PRODUCT_DEFINITION_SHAPE"),
                ) else {
                    continue;
                };
                if let Some(nauo) = m.at(arg(pds, 2)).and_then(|n| {
                    n.parts
                        .iter()
                        .find(|p| p.0.ends_with("USAGE_OCCURRENCE"))
                        .map(|p| p.1.as_slice())
                }) {
                    if let (Some(pp), Some(cp)) = (arg(nauo, 3).id(), arg(nauo, 4).id()) {
                        placed_by.insert(rel, (pp, cp));
                    }
                }
            }
        }
        for id in &m.ids {
            let e = m.get(*id).expect("listed");
            let rr = e
                .part("REPRESENTATION_RELATIONSHIP")
                .or(e.part("SHAPE_REPRESENTATION_RELATIONSHIP"));
            let Some(rr) = rr else { continue };
            let (Some(r1), Some(r2)) = (arg(rr, 2).id(), arg(rr, 3).id()) else {
                continue;
            };
            if !index.contains_key(&r1) || !index.contains_key(&r2) {
                continue;
            }
            match e.part("REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION") {
                Some(t) => {
                    let Some(idt) = m.part(arg(t, 0), "ITEM_DEFINED_TRANSFORMATION") else {
                        continue;
                    };
                    // Takes the first item's frame, in rep 1, onto the
                    // second's, in rep 2.
                    let mut tr = placement(arg(idt, 3), r2) * placement(arg(idt, 2), r1).inverse();
                    let (mut child, mut par) = (r1, r2);
                    // The assembly's own record of which is which, when it
                    // says the other way.
                    if let Some((pp, cp)) = placed_by.get(id) {
                        let mut same = |a: u32, b: Option<&u32>| match b.and_then(|b| index.get(b))
                        {
                            Some(&j) => root(&mut parent, index[&a]) == root(&mut parent, j),
                            None => false,
                        };
                        if same(r2, pd_rep.get(cp)) || same(r1, pd_rep.get(pp)) {
                            (child, par) = (r2, r1);
                            tr = tr.inverse();
                        }
                    }
                    links.push(Link {
                        child,
                        parent: par,
                        t: tr,
                    });
                }
                None => {
                    let (x, y) = (root(&mut parent, index[&r1]), root(&mut parent, index[&r2]));
                    parent[x] = y;
                }
            }
        }

        // Groups: representations that are one shape.
        let mut group_of: Vec<usize> = (0..reps.len()).map(|i| root(&mut parent, i)).collect();
        let mut group_ids: HashMap<usize, usize> = HashMap::new();
        for g in &mut group_of {
            let n = group_ids.len();
            *g = *group_ids.entry(*g).or_insert(n);
        }
        let groups = group_ids.len();
        let mut items: Vec<Vec<Value>> = vec![Vec::new(); groups];
        let mut measured: Vec<Option<part::Measures>> = vec![None; groups];
        let mut name: Vec<Option<String>> = vec![None; groups];
        let mut children: Vec<Vec<(usize, DAffine3)>> = vec![Vec::new(); groups];
        let mut is_child = vec![false; groups];
        for (i, r) in reps.iter().enumerate() {
            let g = group_of[i];
            let e = m.get(*r).expect("listed");
            if name[g].is_none() {
                name[g] = names.get(r).cloned();
            }
            for item in rep_items(e).unwrap_or(&[]) {
                let Some(ie) = m.at(item) else { continue };
                if GEOMETRY.contains(&ie.kind()) {
                    items[g].push(item.clone());
                    measured[g].get_or_insert_with(|| measures(*r));
                    if name[g].is_none() {
                        let n = arg(ie.args(), 0).text();
                        if !n.is_empty() {
                            name[g] = Some(n.to_string());
                        }
                    }
                } else if let Some(mi) = ie.part("MAPPED_ITEM") {
                    let Some(map) = m.part(arg(mi, 1), "REPRESENTATION_MAP") else {
                        continue;
                    };
                    let Some(mapped) = arg(map, 1).id() else {
                        continue;
                    };
                    let Some(child) = index.get(&mapped) else {
                        continue;
                    };
                    let t = placement(arg(mi, 2), *r) * placement(arg(map, 0), mapped).inverse();
                    let c = group_of[*child];
                    if c != g {
                        children[g].push((c, t));
                        is_child[c] = true;
                    }
                }
            }
            if name[g].is_none() {
                let n = arg(e.args(), 0).text();
                if !n.is_empty() && !e.complex() {
                    name[g] = Some(n.to_string());
                }
            }
        }
        for l in &links {
            let (c, p) = (group_of[index[&l.child]], group_of[index[&l.parent]]);
            if c != p {
                children[p].push((c, l.t));
                is_child[c] = true;
            }
        }

        // A solid can be named again beside the product it belongs to, to hang
        // the volume its maker measured on (CATIA, Creo). That is no second
        // part lying over the first.
        let mut of_product = vec![false; groups];
        for rep in pd_rep.values() {
            if let Some(i) = index.get(rep) {
                of_product[group_of[*i]] = true;
            }
        }
        let placed: HashSet<u32> = (0..groups)
            .filter(|g| of_product[*g])
            .flat_map(|g| items[g].iter().filter_map(Value::id))
            .collect();
        for g in 0..groups {
            if !of_product[g] && !is_child[g] {
                items[g].retain(|item| !item.id().is_some_and(|id| placed.contains(&id)));
            }
        }

        // What a group holds, all the way down: a root with nothing under it
        // is a context, not a part.
        let mut holds = vec![None; groups];
        fn holds_any(
            g: usize,
            items: &[Vec<Value>],
            children: &[Vec<(usize, DAffine3)>],
            memo: &mut [Option<bool>],
            depth: u32,
        ) -> bool {
            if let Some(h) = memo[g] {
                return h;
            }
            if depth > 64 {
                return false;
            }
            memo[g] = Some(false);
            let h = !items[g].is_empty()
                || children[g]
                    .iter()
                    .any(|(c, _)| holds_any(*c, items, children, memo, depth + 1));
            memo[g] = Some(h);
            h
        }
        let roots: Vec<usize> = (0..groups)
            .filter(|g| !is_child[*g] && holds_any(*g, &items, &children, &mut holds, 0))
            .collect();

        // Every face once, which is what is cut: a part placed twice is
        // shaped once.
        let faces = m
            .ids
            .iter()
            .filter(|id| {
                matches!(
                    m.get(**id).map(Entity::kind),
                    Some("ADVANCED_FACE" | "FACE_SURFACE" | "FACE")
                )
            })
            .count();
        self.progress.start(ReadStage::Shaping, faces as u64);
        let mut meshes: Vec<Option<Option<usize>>> = vec![None; groups];
        let fallback = file_name.to_string();
        let mut stack: Vec<(usize, Option<usize>, DAffine3, u32)> = roots
            .iter()
            .rev()
            .map(|g| (*g, None, DAffine3::IDENTITY, 0))
            .collect();
        while let Some((g, up, t, depth)) = stack.pop() {
            if self.progress.cancelled() {
                return Err(StepError::Cancelled);
            }
            if depth > 32 {
                continue;
            }
            let mesh = match meshes[g] {
                Some(made) => made,
                None => {
                    let name = name[g].as_deref().unwrap_or(&fallback);
                    let made = measured[g]
                        .as_ref()
                        .and_then(|measures| self.build(&items[g], measures, name, scene));
                    meshes[g] = Some(made);
                    made
                }
            };
            let node = scene.nodes.len();
            let mut n = ImportNode::new(name[g].clone().unwrap_or_else(|| fallback.clone()));
            n.parent = up;
            n.transform = import_transform(&t);
            n.exactly = Some(DAffine3 {
                translation: t.translation * length,
                ..t
            });
            n.data = match mesh {
                Some(i) => ImportNodeData::Mesh(i),
                None => ImportNodeData::Empty,
            };
            scene.nodes.push(n);
            for (c, ct) in children[g].iter().rev() {
                stack.push((*c, Some(node), *ct, depth + 1));
            }
        }

        // A file whose solids no representation names: every solid, as one part.
        if scene.meshes.is_empty() {
            let loose: Vec<Value> = m
                .ids
                .iter()
                .filter(|id| {
                    let k = m.get(**id).expect("listed").kind();
                    matches!(
                        k,
                        "MANIFOLD_SOLID_BREP"
                            | "BREP_WITH_VOIDS"
                            | "FACETED_BREP"
                            | "SHELL_BASED_SURFACE_MODEL"
                    )
                })
                .map(|id| Value::Ref(*id))
                .collect();
            scene.nodes.clear();
            let measures = part::Measures {
                length,
                angle,
                uncertainty: None,
            };
            if let Some(i) = self.build(&loose, &measures, file_name, scene) {
                let mut n = ImportNode::new(file_name);
                n.data = ImportNodeData::Mesh(i);
                scene.nodes.push(n);
            }
        }
        if scene.meshes.is_empty() {
            return Err(StepError::NoGeometry);
        }
        scene.materials = std::mem::take(&mut self.materials);
        let parts: Vec<_> = std::mem::take(&mut self.parts)
            .into_par_iter()
            .map(|(mesh, text, faces)| (mesh, part::pack(&text), faces))
            .collect();
        for (mesh, file, faces) in parts {
            scene.meshes[mesh].cad_source = file.map(|file| kreate_mesh::CadSolid {
                file,
                faces: faces.into(),
            });
        }
        Ok(())
    }

    fn product_name(&self, pd: u32) -> Option<String> {
        let m = self.m;
        let pda = m.get(pd)?.part("PRODUCT_DEFINITION")?;
        let fe = m.at(arg(pda, 2))?;
        let fa = fe
            .part("PRODUCT_DEFINITION_FORMATION")
            .or(fe.part("PRODUCT_DEFINITION_FORMATION_WITH_SPECIFIED_SOURCE"))?;
        let product = m.part(arg(fa, 2), "PRODUCT")?;
        [arg(product, 1).text(), arg(product, 0).text()]
            .into_iter()
            .find(|n| !n.trim().is_empty())
            .map(|n| n.trim().to_string())
    }

    /// A part as the CAD kernel cuts it, from the part's own file: for one
    /// that has what is not followed here, of which `own` was made instead.
    /// It has the colour that most of that has.
    ///
    /// `None` where that is not all of the part: the kernel leaves out a face
    /// it does not know, and says nothing. Nor where it is somewhere else: it
    /// takes how far an offset curve is off for metres, whatever the unit of
    /// the file, `length` metres.
    fn by_kernel(
        &self,
        file: &str,
        own: &MeshBuilder,
        length: f64,
        solid: bool,
    ) -> Option<MeshBuilder> {
        let near = (self.tol * length).max(1e-7);
        let cut = kreate_occt::read_step_text(file)?.mesh(near, 0.2)?;
        let mut much: HashMap<i32, f64> = HashMap::new();
        for (t, mat) in own.tris.iter().zip(&own.mats) {
            let [a, b, c] = t.map(|i| own.positions[i as usize]);
            *much.entry(*mat).or_default() += (b - a).cross(c - a).length();
        }
        let mat = much
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
            .map_or(-1, |x| x.0);

        let mut mesh = MeshBuilder::default();
        let (positions, triangles) = weld(&cut, length);
        positions.iter().for_each(|p| mesh.grow(*p));
        mesh.positions = positions;
        // Smooth over each face, as the surface under it is, and sharp from
        // one to the next.
        let mut normals: HashMap<(u32, u32), DVec3> = HashMap::new();
        for (t, face) in &triangles {
            let at = t.map(|i| mesh.positions[i as usize]);
            let n = (at[1] - at[0]).cross(at[2] - at[0]).normalize_or_zero();
            for k in 0..3 {
                let (to, from) = (at[(k + 1) % 3] - at[k], at[(k + 2) % 3] - at[k]);
                *normals.entry((*face, t[k])).or_default() += n * to.angle_between(from);
            }
        }
        for (t, face) in &triangles {
            mesh.tris.push(*t);
            mesh.mats.push(mat);
            mesh.normals
                .push(t.map(|i| normals[&(*face, i)].normalize_or(DVec3::Z)));
        }

        let (ours, theirs) = (own.lo?, mesh.lo?);
        let size = ours.0.distance(ours.1);
        let off = (ours.0 - theirs.0).abs().max((ours.1 - theirs.1).abs());
        let whole = if solid {
            mesh.border() <= size * 0.01
        } else {
            let cut: HashSet<u32> = triangles.iter().map(|(_, face)| *face).collect();
            cut.len() >= own.cut.len()
        };
        (whole && off.max_element() <= size * 0.5).then_some(mesh)
    }

    /// One mesh from a part's solids, or `None` when they make no triangles.
    fn build(
        &mut self,
        items: &[Value],
        measures: &part::Measures,
        name: &str,
        scene: &mut ImportScene,
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }
        let m = self.m;
        self.angle = measures.angle;
        self.mesh = MeshBuilder::default();
        m.each_face(items, &mut |id, _, _| self.gather(id));
        // The tolerance from the part's size: a screw and a building get the
        // same look.
        if let Some((lo, hi)) = self.mesh.lo {
            let diag = (hi - lo).length();
            if diag > 0.0 {
                self.tol = diag * 4e-4;
            }
        }
        m.each_face(items, &mut |id, flip, within| self.face(id, flip, within));
        let mut mesh = std::mem::take(&mut self.mesh);
        mesh.drop_unused();
        let lost = std::mem::take(&mut mesh.lost);
        let followed = lost == Lost::default() && !mesh.tris.is_empty();
        // A part of flat triangles is as well off without.
        let triangles = if followed {
            mesh.tris.len()
        } else {
            usize::MAX
        };
        let file = part::write(m, items, measures, triangles);
        if !followed {
            let solid = items.iter().all(|i| {
                let kind = m.at(i).map(Entity::kind);
                matches!(
                    kind,
                    Some(
                        "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" | "FACETED_BREP" | "CLOSED_SHELL"
                    )
                )
            });
            let better = file.as_deref();
            match better.and_then(|f| self.by_kernel(f, &mesh, measures.length, solid)) {
                Some(better) => mesh = better,
                None => self.lost.add(lost),
            }
        }
        if mesh.tris.is_empty() {
            return None;
        }
        let coloured = mesh.mats.iter().any(|m| *m >= 0);
        let mut mats = mesh.mats;
        if coloured && mats.iter().any(|m| *m < 0) {
            let plain = self.material(Some([0.8, 0.8, 0.8]));
            for m in &mut mats {
                if *m < 0 {
                    *m = plain;
                }
            }
        }
        let scale = measures.length / self.length;
        let positions = mesh.positions.iter();
        scene.meshes.push(ImportMesh {
            name: name.to_string(),
            positions: positions.map(|p| (*p * scale).as_vec3()).collect(),
            faces: mesh.tris.iter().map(|t| t.to_vec()).collect(),
            corner_uvs: None,
            corner_normals: Some(
                mesh.normals
                    .iter()
                    .flat_map(|n| n.iter().map(|x| x.as_vec3()))
                    .collect::<Vec<Vec3>>(),
            ),
            corner_colors: None,
            face_materials: coloured.then_some(mats),
            smoothing_groups: None,
            cad_source: None,
        });
        let made = scene.meshes.len() - 1;
        self.parts.extend(file.map(|file| (made, file, mesh.cut)));
        Some(made)
    }
}

/// The points of what the kernel cut, in units of so many metres, and its
/// triangles by their points, each with the face it is on. The kernel cuts
/// each face for itself, along the same points where two of them meet: here
/// those are one.
fn weld(cut: &kreate_occt::Mesh, metres: f64) -> (Vec<DVec3>, Vec<([u32; 3], u32)>) {
    let mut place: HashMap<[u32; 3], u32> = HashMap::new();
    let mut positions: Vec<DVec3> = Vec::new();
    let ids: Vec<u32> = cut
        .positions
        .iter()
        .map(|p| {
            let p = DVec3::from(*p) / metres;
            // With nought added to it, nought is only one number.
            let key = p.as_vec3().to_array().map(|c| (c + 0.0).to_bits());
            *place.entry(key).or_insert_with(|| {
                positions.push(p);
                positions.len() as u32 - 1
            })
        })
        .collect();
    let triangles = cut
        .triangles
        .iter()
        .zip(&cut.faces)
        .map(|(t, face)| (t.map(|i| ids[i as usize]), *face))
        .filter(|([a, b, c], _)| a != b && b != c && a != c)
        .collect();
    (positions, triangles)
}

/// A representation's items, for an entity that is one.
fn rep_items(e: &Entity) -> Option<&[Value]> {
    if e.complex() {
        return e.part("REPRESENTATION").map(|a| arg(a, 1).list());
    }
    let k = e.kind();
    let excluded = k.contains("RELATIONSHIP")
        || k.starts_with("SHAPE_DEFINITION")
        || k.starts_with("PROPERTY_DEFINITION")
        || k.starts_with("CONTEXT_DEPENDENT");
    (k.ends_with("REPRESENTATION") && !excluded).then(|| arg(e.args(), 1).list())
}

fn import_transform(t: &DAffine3) -> ImportTransform {
    let (scale, rotation, translation) = t.to_scale_rotation_translation();
    ImportTransform {
        translation: translation.as_vec3(),
        rotation: rotation.as_quat(),
        scale: scale.as_vec3(),
    }
}

fn named_colour(name: &str) -> Option<[f64; 3]> {
    Some(match name.to_ascii_lowercase().as_str() {
        "red" => [1.0, 0.0, 0.0],
        "green" => [0.0, 1.0, 0.0],
        "blue" => [0.0, 0.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0],
        "magenta" => [1.0, 0.0, 1.0],
        "cyan" => [0.0, 1.0, 1.0],
        "black" => [0.0, 0.0, 0.0],
        "white" => [1.0, 1.0, 1.0],
        _ => return None,
    })
}

fn newell(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        n += DVec3::new(
            (a.y - b.y) * (a.z + b.z),
            (a.z - b.z) * (a.x + b.x),
            (a.x - b.x) * (a.y + b.y),
        );
    }
    n
}

fn area(pts: &[DVec2]) -> f64 {
    let mut s = 0.0;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        s += a.perp_dot(b);
    }
    s * 0.5
}

fn edge_key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

// ---------------------------------------------------------------------------
// Triangulation: a polygon with holes, then refined until it follows the
// surface.

fn triangulate(rings: &[Vec<DVec2>]) -> Vec<[usize; 3]> {
    kreate_mesh::earcut::triangulate(rings)
}

fn orient(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

/// Splits triangles until they lie within the tolerance of the surface. The
/// boundary is never split — its points are shared with the neighbouring
/// faces — so every new point is inside the face.
struct Refiner<'s> {
    s: &'s Surface,
    uv: Vec<DVec2>,
    /// Where each point is on the surface. The boundary's own points can be a
    /// little off it, by however far the file's edges are from its surfaces;
    /// the bending is judged on this, or one of those would look like a bend
    /// that splitting never straightens.
    on: Vec<DVec3>,
    tris: Vec<[usize; 3]>,
    edges: HashMap<(usize, usize), Vec<usize>>,
    fixed: HashSet<(usize, usize)>,
    tol: f64,
    /// Lengths per unit of each parameter: where the shape of a triangle is
    /// judged.
    scale: DVec2,
    /// See [`Surface::grain`].
    grain: DVec2,
    /// The shortest edge worth a split, on the parameters as `scale` has them.
    least: f64,
    /// How far the surface is from each boundary edge that is not within the
    /// tolerance of it.
    loose: HashMap<(usize, usize), f64>,
}

/// Positive when `d` is inside the circle through the anticlockwise `a b c`.
fn incircle(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> f64 {
    let (a, b, c) = (a - d, b - d, c - d);
    let (la, lb, lc) = (a.length_squared(), b.length_squared(), c.length_squared());
    a.x * (b.y * lc - lb * c.y) - a.y * (b.x * lc - lb * c.x) + la * (b.x * c.y - b.y * c.x)
}

impl<'s> Refiner<'s> {
    fn new(
        s: &'s Surface,
        uv: Vec<DVec2>,
        tris: Vec<[usize; 3]>,
        fixed: HashSet<(usize, usize)>,
        tol: f64,
        scale: DVec2,
    ) -> Self {
        let (lo, hi) = uv.iter().fold((DVec2::MAX, DVec2::MIN), |(lo, hi), q| {
            (lo.min(*q), hi.max(*q))
        });
        let on: Vec<DVec3> = uv.iter().map(|q| s.eval(*q)).collect();
        let loose = fixed
            .iter()
            .map(|(a, b)| {
                let middle = s.eval((uv[*a] + uv[*b]) * 0.5);
                ((*a, *b), middle.distance((on[*a] + on[*b]) * 0.5))
            })
            .filter(|(_, off)| *off > tol)
            .collect();
        Self {
            on,
            loose,
            grain: s.grain(),
            least: ((hi - lo) * scale).length() * 1e-5,
            s,
            uv,
            tris,
            edges: HashMap::new(),
            fixed,
            tol,
            scale,
        }
    }

    fn xy(&self, i: usize) -> DVec2 {
        self.uv[i] * self.scale
    }

    /// The triangle turned so it starts with the edge `a b` either way, or
    /// `None` when it does not have that edge.
    fn turned(tri: [usize; 3], a: usize, b: usize) -> Option<[usize; 3]> {
        (0..3)
            .find(|k| edge_key(tri[*k], tri[(k + 1) % 3]) == edge_key(a, b))
            .map(|k| [tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]])
    }

    /// Flips the inside edges until every pair of triangles is Delaunay on
    /// the parameters: no slivers between the points of a long boundary,
    /// and none left flat on a straight one. The edges that makes go into
    /// `made`.
    fn flip(&mut self, mut stack: Vec<(usize, usize)>, made: &mut Vec<(usize, usize)>) {
        // Lawson's flips can take the square of the triangles: an ear-clipped
        // fan turned into a strip does.
        let n = self.tris.len() + 32;
        let mut budget = (n * n).min(8_000_000);
        while let Some(e) = stack.pop() {
            if budget == 0 {
                return;
            }
            budget -= 1;
            if self.fixed.contains(&e) {
                continue;
            }
            let Some(l) = self.edges.get(&e) else {
                continue;
            };
            if l.len() != 2 {
                continue;
            }
            let (t1, t2) = (l[0], l[1]);
            let (Some([x, y, c]), Some([y2, x2, d])) = (
                Self::turned(self.tris[t1], e.0, e.1),
                Self::turned(self.tris[t2], e.0, e.1),
            ) else {
                continue;
            };
            if y2 != y || x2 != x || c == d {
                continue;
            }
            let (px, py, pc, pd) = (self.xy(x), self.xy(y), self.xy(c), self.xy(d));
            let size = (px - py).length_squared().max(1e-300);
            let valid = orient(px, pd, pc) > 1e-12 * size && orient(py, pc, pd) > 1e-12 * size;
            if !valid {
                continue;
            }
            let flat = orient(px, py, pc) <= 1e-12 * size || orient(py, px, pd) <= 1e-12 * size;
            if !flat && incircle(px, py, pc, pd) <= 0.0 {
                continue;
            }
            self.tris[t1] = [x, d, c];
            self.tris[t2] = [y, c, d];
            self.edges.remove(&e);
            self.edges.insert(edge_key(c, d), vec![t1, t2]);
            made.push(edge_key(c, d));
            for (edge, from, to) in [((y, c), t1, t2), ((x, d), t2, t1)] {
                if let Some(l) = self.edges.get_mut(&edge_key(edge.0, edge.1)) {
                    for t in l.iter_mut() {
                        if *t == from {
                            *t = to;
                        }
                    }
                }
            }
            for (a, b) in [(x, c), (y, c), (x, d), (y, d)] {
                stack.push(edge_key(a, b));
            }
        }
    }

    fn point(&mut self, q: DVec2) -> usize {
        let at = self.s.eval(q);
        self.uv.push(q);
        self.on.push(at);
        self.uv.len() - 1
    }

    /// Whether a triangle is as near a boundary edge as the surface along
    /// that is itself. The edge stays as it is, and to follow the surface up
    /// to it would take ever smaller triangles without end.
    fn settled(&self, t: usize) -> bool {
        let tri = self.tris[t];
        (0..3).any(|k| {
            let (a, b, c) = (tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]);
            self.loose.get(&edge_key(a, b)).is_some_and(|off| {
                let (a, b, c) = (self.on[a], self.on[b], self.on[c]);
                let t = (c - a).dot(b - a) / (b - a).length_squared().max(1e-300);
                c.distance(a.lerp(b, t.clamp(0.0, 1.0))) < off * 1.5
            })
        })
    }

    fn needs(&self, a: usize, b: usize) -> bool {
        let edge = edge_key(a, b);
        if self.fixed.contains(&edge) || self.xy(a).distance(self.xy(b)) < self.least {
            return false;
        }
        if !self.loose.is_empty()
            && self
                .edges
                .get(&edge)
                .is_some_and(|l| l.iter().any(|t| self.settled(*t)))
        {
            return false;
        }
        let (pa, pb) = (self.on[a], self.on[b]);
        let (qa, qb) = (self.uv[a], self.uv[b]);
        let at = |t: f64| self.s.eval(qa.lerp(qb, t));
        // How far off the straight line a point is, and how far along it.
        let way = pb - pa;
        let off = |p: DVec3| {
            let t = (p - pa).dot(way) / way.length_squared().max(1e-300);
            let t = t.clamp(0.0, 1.0);
            (p.distance(pa + way * t), t)
        };
        let middle = at(0.5);
        let (far, t) = off(middle);
        // The middle on the parameters can be nearer one end, and there a bend
        // is less far off than it is halfway.
        if far > self.tol * 4.0 * (t * (1.0 - t)).max(0.04) {
            return true;
        }
        // Too long for one look: a turn of a thread on, the middle can lie on
        // the straight line again.
        let long = ((qb - qa).abs() / self.grain).max_element();
        let mut seen = vec![pa];
        if long > 1.0 {
            let n = (long.min(15.0).ceil() as usize + 1).next_multiple_of(2);
            for i in 1..n {
                let p = if i * 2 == n {
                    middle
                } else {
                    at(i as f64 / n as f64)
                };
                if off(p).0 > self.tol {
                    return true;
                }
                seen.push(p);
            }
        } else {
            seen.push(middle);
        }
        seen.push(pb);
        // Within the tolerance it may still be a pipe finer than that, which
        // is not to fall flat: no edge goes round more than an eighth of it.
        let way: f64 = seen.windows(2).map(|w| w[0].distance(w[1])).sum();
        let steps = (seen.len() - 1) as f64;
        way > self.tol * 0.05 && trim::bend(&seen) * steps / (steps - 1.0) > PI / 4.0
    }

    fn split(&mut self, a: usize, b: usize, out: &mut Vec<(usize, usize)>) {
        let Some(list) = self.edges.remove(&edge_key(a, b)) else {
            return;
        };
        let m = self.point((self.uv[a] + self.uv[b]) * 0.5);
        out.push((a, m));
        out.push((m, b));
        for t in list {
            let tri = self.tris[t];
            let Some(k) = (0..3).find(|k| edge_key(tri[*k], tri[(k + 1) % 3]) == edge_key(a, b))
            else {
                continue;
            };
            let (x, y, c) = (tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]);
            self.tris[t] = [x, m, c];
            let t2 = self.tris.len();
            self.tris.push([m, y, c]);
            if let Some(l) = self.edges.get_mut(&edge_key(y, c)) {
                for e in l.iter_mut() {
                    if *e == t {
                        *e = t2;
                    }
                }
            }
            self.edges.entry(edge_key(x, m)).or_default().push(t);
            self.edges.entry(edge_key(m, y)).or_default().push(t2);
            let mc = self.edges.entry(edge_key(m, c)).or_default();
            mc.push(t);
            mc.push(t2);
            out.push((m, c));
        }
    }

    fn split_centre(&mut self, t: usize) {
        let [a, b, c] = self.tris[t];
        let m = self.point((self.uv[a] + self.uv[b] + self.uv[c]) / 3.0);
        self.tris[t] = [a, b, m];
        let t2 = self.tris.len();
        self.tris.push([b, c, m]);
        let t3 = self.tris.len();
        self.tris.push([c, a, m]);
        for (e, to) in [((b, c), t2), ((c, a), t3)] {
            if let Some(l) = self.edges.get_mut(&edge_key(e.0, e.1)) {
                for x in l.iter_mut() {
                    if *x == t {
                        *x = to;
                    }
                }
            }
        }
        self.edges.insert(edge_key(a, m), vec![t, t3]);
        self.edges.insert(edge_key(b, m), vec![t, t2]);
        self.edges.insert(edge_key(c, m), vec![t2, t3]);
    }

    fn run(&mut self, max: usize) {
        for (t, tri) in self.tris.iter().enumerate() {
            for k in 0..3 {
                self.edges
                    .entry(edge_key(tri[k], tri[(k + 1) % 3]))
                    .or_default()
                    .push(t);
            }
        }
        for _ in 0..6 {
            let mut all: Vec<(usize, usize)> = self.edges.keys().copied().collect();
            all.sort_unstable();
            self.flip(all, &mut Vec::new());
            // Longest first, so a long edge is cut before the short ones
            // beside it, and the triangles stay shapely.
            let mut stack: Vec<(usize, usize)> = self.edges.keys().copied().collect();
            stack.sort_unstable();
            let mut fresh = Vec::new();
            let mut flips = Vec::new();
            while let Some((a, b)) = stack.pop() {
                if self.tris.len() > max {
                    return;
                }
                if self.edges.contains_key(&edge_key(a, b)) && self.needs(a, b) {
                    fresh.clear();
                    self.split(a, b, &mut fresh);
                    flips.clear();
                    for (x, y) in &fresh {
                        flips.push(edge_key(*x, *y));
                    }
                    // The edges around the new point, kept Delaunay.
                    let m = self.uv.len() - 1;
                    let around: Vec<usize> = [edge_key(a, m), edge_key(m, b)]
                        .iter()
                        .filter_map(|k| self.edges.get(k))
                        .flatten()
                        .copied()
                        .collect();
                    for t in around {
                        let [p, q, r] = self.tris[t];
                        for (u, v) in [(p, q), (q, r), (r, p)] {
                            if u != m && v != m {
                                flips.push(edge_key(u, v));
                            }
                        }
                    }
                    self.flip(std::mem::take(&mut flips), &mut fresh);
                    stack.extend(fresh.iter().map(|(x, y)| edge_key(*x, *y)));
                }
            }
            // A triangle whose edges all lie on the surface can still bulge
            // away from it in the middle.
            let mut any = false;
            for t in 0..self.tris.len() {
                if self.tris.len() > max {
                    return;
                }
                let [a, b, c] = self.tris[t];
                let (pa, pb, pc) = (self.on[a], self.on[b], self.on[c]);
                let n = (pb - pa).cross(pc - pa);
                if n.length() < self.tol * self.tol || (!self.loose.is_empty() && self.settled(t)) {
                    continue;
                }
                let mid = self.s.eval((self.uv[a] + self.uv[b] + self.uv[c]) / 3.0);
                // On a ball it is a third farther there than at the middle of
                // an edge, which alone is no bulge.
                if (mid - pa).dot(n.normalize()).abs() > self.tol * 1.5 {
                    self.split_centre(t);
                    any = true;
                }
            }
            if !any {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_NAME('t','',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,0.,0.));
#2=DIRECTION('',(0.,0.,1.));
#3=DIRECTION('',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=CARTESIAN_POINT('',(0.,0.,20.));
#6=AXIS2_PLACEMENT_3D('',#5,#2,#3);
#7=( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );
#8=( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) );
#9=( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#7,#8)) REPRESENTATION_CONTEXT('','') );
#20=CIRCLE('',#4,10.);
#21=CIRCLE('',#6,10.);
#22=CARTESIAN_POINT('',(10.,0.,0.));
#23=CARTESIAN_POINT('',(10.,0.,20.));
#24=VERTEX_POINT('',#22);
#25=VERTEX_POINT('',#23);
#26=VECTOR('',#2,1.);
#27=LINE('',#22,#26);
#30=EDGE_CURVE('',#24,#24,#20,.T.);
#31=EDGE_CURVE('',#25,#25,#21,.T.);
#32=EDGE_CURVE('',#24,#25,#27,.T.);
#11=PLANE('',#4);
#12=PLANE('',#6);
#50=ORIENTED_EDGE('',*,*,#30,.F.);
#51=EDGE_LOOP('',(#50));
#52=FACE_OUTER_BOUND('',#51,.T.);
#53=ADVANCED_FACE('',(#52),#11,.F.);
";

    const TAIL: &str = "ENDSEC;
END-ISO-10303-21;
";

    /// A cylinder 10 mm in radius and 20 tall: two discs and a side.
    fn cylinder() -> String {
        format!(
            "{HEAD}#10=CYLINDRICAL_SURFACE('',#4,10.);
#40=ORIENTED_EDGE('',*,*,#30,.T.);
#41=ORIENTED_EDGE('',*,*,#32,.T.);
#42=ORIENTED_EDGE('',*,*,#31,.F.);
#43=ORIENTED_EDGE('',*,*,#32,.F.);
#44=EDGE_LOOP('',(#40,#41,#42,#43));
#45=FACE_OUTER_BOUND('',#44,.T.);
#46=ADVANCED_FACE('',(#45),#10,.T.);
#54=ORIENTED_EDGE('',*,*,#31,.T.);
#55=EDGE_LOOP('',(#54));
#56=FACE_OUTER_BOUND('',#55,.T.);
#57=ADVANCED_FACE('',(#56),#12,.T.);
#60=CLOSED_SHELL('',(#46,#53,#57));
#61=MANIFOLD_SOLID_BREP('Cylinder',#60);
#62=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#61,#4),#9);
#70=APPLICATION_CONTEXT('');
#71=PRODUCT_CONTEXT('',#70,'');
#72=PRODUCT('Can','Can','',(#71));
#73=PRODUCT_DEFINITION_FORMATION('','',#72);
#74=PRODUCT_DEFINITION_CONTEXT('',#70,'');
#75=PRODUCT_DEFINITION('','',#73,#74);
#76=PRODUCT_DEFINITION_SHAPE('','',#75);
#77=SHAPE_DEFINITION_REPRESENTATION(#76,#62);
{TAIL}"
        )
    }

    fn volume(mesh: &ImportMesh) -> f64 {
        mesh.faces
            .iter()
            .map(|f| {
                let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[f[k] as usize].as_dvec3());
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    /// Every edge between exactly two triangles, running opposite ways.
    fn watertight(mesh: &ImportMesh) -> bool {
        let mut seen: HashMap<(u32, u32), i32> = HashMap::new();
        for f in &mesh.faces {
            for k in 0..3 {
                let (a, b) = (f[k], f[(k + 1) % 3]);
                *seen.entry((a, b)).or_default() += 1;
            }
        }
        seen.iter()
            .all(|((a, b), n)| *n == 1 && seen.get(&(*b, *a)) == Some(&1))
    }

    #[test]
    fn a_cylinder_reads_closed_round_and_in_millimetres() {
        let scene = parse_step(&cylinder(), "file").expect("reads");
        assert_eq!(scene.source.unit_scale, 1e-3);
        assert_eq!(scene.meshes.len(), 1);
        assert_eq!(scene.nodes.len(), 1);
        assert_eq!(scene.nodes[0].name, "Can");
        let mesh = &scene.meshes[0];
        assert!(watertight(mesh), "the faces meet without a crack");
        assert!(
            mesh.faces.len() < 2000,
            "not more than it needs: {}",
            mesh.faces.len()
        );
        let v = volume(mesh);
        let exact = PI * 100.0 * 20.0;
        assert!(
            (v - exact).abs() < exact * 0.01,
            "volume {v} against {exact}"
        );
        // Every point on the cylinder.
        for p in &mesh.positions {
            let r = p.x.hypot(p.y) as f64;
            assert!(r <= 10.0 + 1e-3 && (p.z >= -1e-4 && p.z <= 20.0 + 1e-4));
        }
        // The side's normals point out, the caps' up and down.
        let normals = mesh.corner_normals.as_ref().unwrap();
        for (f, face) in mesh.faces.iter().enumerate() {
            for k in 0..3 {
                let p = mesh.positions[face[k] as usize];
                let n = normals[f * 3 + k];
                let out = (p.z.abs() < 1e-4 && n.z < -0.5)
                    || ((p.z - 20.0).abs() < 1e-4 && n.z > 0.5)
                    || Vec3::new(p.x, p.y, 0.0).dot(n) > 0.0;
                assert!(out, "{p:?} faces {n:?}");
            }
        }
    }

    #[test]
    fn a_hemisphere_closes_at_its_pole() {
        let text = format!(
            "{HEAD}#10=SPHERICAL_SURFACE('',#4,10.);
#40=ORIENTED_EDGE('',*,*,#30,.T.);
#44=EDGE_LOOP('',(#40));
#45=FACE_OUTER_BOUND('',#44,.T.);
#46=ADVANCED_FACE('',(#45),#10,.T.);
#60=CLOSED_SHELL('',(#46,#53));
#61=MANIFOLD_SOLID_BREP('Dome',#60);
#62=ADVANCED_BREP_SHAPE_REPRESENTATION('Dome',(#61,#4),#9);
{TAIL}"
        );
        let scene = parse_step(&text, "file").expect("reads");
        let mesh = &scene.meshes[0];
        assert!(watertight(mesh));
        let v = volume(mesh);
        let exact = 2.0 / 3.0 * PI * 1000.0;
        assert!(
            (v - exact).abs() < exact * 0.01,
            "volume {v} against {exact}"
        );
        let top = mesh.positions.iter().map(|p| p.z).fold(f32::MIN, f32::max);
        assert!((top - 10.0).abs() < 1e-3, "reaches the pole: {top}");
    }

    #[test]
    fn an_assembly_places_one_part_twice() {
        let text = cylinder().replace(
            TAIL,
            "#100=SHAPE_REPRESENTATION('Assembly',(#4),#9);
#101=CARTESIAN_POINT('',(50.,0.,0.));
#102=AXIS2_PLACEMENT_3D('',#101,#2,#3);
#103=ITEM_DEFINED_TRANSFORMATION('','',#4,#4);
#104=ITEM_DEFINED_TRANSFORMATION('','',#4,#102);
#105=( REPRESENTATION_RELATIONSHIP('','',#62,#100) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#103) SHAPE_REPRESENTATION_RELATIONSHIP() );
#106=( REPRESENTATION_RELATIONSHIP('','',#62,#100) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#104) SHAPE_REPRESENTATION_RELATIONSHIP() );
ENDSEC;
END-ISO-10303-21;
",
        );
        let scene = parse_step(&text, "file").expect("reads");
        assert_eq!(scene.meshes.len(), 1, "the part once");
        assert_eq!(scene.nodes.len(), 3, "an assembly and two placements");
        assert_eq!(scene.nodes[0].name, "Assembly");
        let placed: Vec<f32> = scene.nodes[1..]
            .iter()
            .map(|n| {
                assert_eq!(n.parent, Some(0));
                assert!(matches!(n.data, ImportNodeData::Mesh(0)));
                n.transform.translation.x
            })
            .collect();
        assert_eq!(placed, vec![0.0, 50.0]);
    }

    /// The cylinder with its upper rim drawn by a curve that is not known
    /// here.
    fn strange_rim() -> String {
        cylinder().replace(
            "#21=CIRCLE('',#6,10.);",
            "#21=OFFSET_CURVE_3D('',#28,2.,.F.,#2);
#28=CIRCLE('',#6,12.);",
        )
    }

    /// Where a part has what is not followed here, the CAD kernel cuts it,
    /// and where there is no kernel it is said.
    #[test]
    fn a_part_not_followed_is_the_kernels() {
        let text = strange_rim().replace(".MILLI.", "$");
        let scene = parse_step(&text, "file").expect("reads");
        let mesh = &scene.meshes[0];
        assert_eq!(mesh.name, "Can");
        if !kreate_occt::available() {
            let said = format!("{:?}", scene.source.notes);
            assert!(said.contains("curves of kind OFFSET_CURVE_3D"), "{said}");
            return;
        }
        assert_eq!(scene.source.notes, []);
        assert!(watertight(mesh));
        let (v, exact) = (volume(mesh), PI * 100.0 * 20.0);
        assert!((v - exact).abs() < exact * 0.01, "{v} against {exact}");
        // Its normals follow the round side and do not go round its edges.
        let normals = mesh.corner_normals.as_ref().unwrap();
        for (f, face) in mesh.faces.iter().enumerate() {
            for k in 0..3 {
                let (p, n) = (mesh.positions[face[k] as usize], normals[f * 3 + k]);
                let out = Vec3::new(p.x, p.y, 0.0).normalize_or_zero();
                assert!(n.z.abs() > 0.999 || out.dot(n) > 0.99, "{p:?} faces {n:?}");
            }
        }
        assert!(mesh.cad_source.is_some());
    }

    /// What the kernel reads wrongly stays what was made of it here, and is
    /// said: a curve it takes a thousand times too far off in a file in
    /// millimetres, and a side it leaves out.
    #[test]
    fn a_part_the_kernel_misreads_is_not_taken_from_it() {
        let copied = cylinder().replace(
            "#10=CYLINDRICAL_SURFACE('',#4,10.);",
            "#10=SURFACE_REPLICA('',#28,#29);
#28=CYLINDRICAL_SURFACE('',#4,10.);
#29=CARTESIAN_TRANSFORMATION_OPERATOR_3D('',$,$,#1,1.,$);",
        );
        for (text, kind) in [
            (strange_rim(), "curves of kind OFFSET_CURVE_3D"),
            (copied, "surfaces of kind SURFACE_REPLICA"),
        ] {
            let scene = parse_step(&text, "file").expect("reads");
            let mesh = &scene.meshes[0];
            let far = mesh.positions.iter().map(|p| p.abs().max_element());
            assert!(far.fold(0.0, f32::max) < 25.0, "{kind}");
            // A kernel that has learnt it is as good.
            let right = (volume(mesh) - PI * 2000.0).abs() < 60.0 && watertight(mesh);
            let said = format!("{:?}", scene.source.notes);
            assert!(right || said.contains(kind), "{said}");
        }
    }

    #[test]
    fn a_colour_becomes_a_material() {
        let text = cylinder().replace(
            TAIL,
            "#200=COLOUR_RGB('',1.,0.5,0.);
#201=FILL_AREA_STYLE_COLOUR('',#200);
#202=FILL_AREA_STYLE('',(#201));
#203=SURFACE_STYLE_FILL_AREA(#202);
#204=SURFACE_SIDE_STYLE('',(#203));
#205=SURFACE_STYLE_USAGE(.BOTH.,#204);
#206=PRESENTATION_STYLE_ASSIGNMENT((#205));
#207=STYLED_ITEM('',(#206),#61);
ENDSEC;
END-ISO-10303-21;
",
        );
        let scene = parse_step(&text, "file").expect("reads");
        assert_eq!(scene.materials.len(), 1);
        let c = scene.materials[0].base_color;
        assert!((c[0] - 1.0).abs() < 1e-6 && (c[1] - 0.214).abs() < 0.01 && c[2] == 0.0);
        assert!(scene.meshes[0]
            .face_materials
            .as_ref()
            .unwrap()
            .iter()
            .all(|m| *m == 0));
    }

    #[test]
    fn a_spline_patch_follows_its_curve() {
        // A quarter cylinder as a degree-2 rational spline in u, straight in v.
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let text = format!(
            "{HEAD}#300=CARTESIAN_POINT('',(10.,0.,0.));
#301=CARTESIAN_POINT('',(10.,10.,0.));
#302=CARTESIAN_POINT('',(0.,10.,0.));
#303=CARTESIAN_POINT('',(10.,0.,20.));
#304=CARTESIAN_POINT('',(10.,10.,20.));
#305=CARTESIAN_POINT('',(0.,10.,20.));
#306=( BOUNDED_SURFACE() B_SPLINE_SURFACE(2,1,((#300,#303),(#301,#304),(#302,#305)),.UNSPECIFIED.,.F.,.F.,.F.) B_SPLINE_SURFACE_WITH_KNOTS((3,3),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.) GEOMETRIC_REPRESENTATION_ITEM() RATIONAL_B_SPLINE_SURFACE(((1.,1.),({w},{w}),(1.,1.))) REPRESENTATION_ITEM('') SURFACE() );
#310=VERTEX_POINT('',#300);
#311=VERTEX_POINT('',#302);
#312=VERTEX_POINT('',#305);
#313=VERTEX_POINT('',#303);
#320=EDGE_CURVE('',#310,#311,#20,.T.);
#321=CARTESIAN_POINT('',(0.,10.,0.));
#322=LINE('',#321,#26);
#323=EDGE_CURVE('',#311,#312,#322,.T.);
#324=EDGE_CURVE('',#313,#312,#21,.T.);
#325=EDGE_CURVE('',#310,#313,#27,.T.);
#330=EDGE_LOOP('',(#331,#332,#333,#334));
#331=ORIENTED_EDGE('',*,*,#320,.T.);
#332=ORIENTED_EDGE('',*,*,#323,.T.);
#333=ORIENTED_EDGE('',*,*,#324,.F.);
#334=ORIENTED_EDGE('',*,*,#325,.F.);
#335=FACE_OUTER_BOUND('',#330,.T.);
#336=ADVANCED_FACE('',(#335),#306,.T.);
#340=OPEN_SHELL('',(#336));
#341=SHELL_BASED_SURFACE_MODEL('',(#340));
#342=MANIFOLD_SURFACE_SHAPE_REPRESENTATION('Quarter',(#341),#9);
{TAIL}"
        );
        let scene = parse_step(&text, "file").expect("reads");
        let mesh = &scene.meshes[0];
        assert!(mesh.faces.len() > 8, "curved, so more than two triangles");
        for p in &mesh.positions {
            let r = p.x.hypot(p.y);
            assert!((r - 10.0).abs() < 0.05, "on the cylinder: {p:?}");
        }
        let area: f64 = mesh
            .faces
            .iter()
            .map(|f| {
                let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[f[k] as usize].as_dvec3());
                (b - a).cross(c - a).length() / 2.0
            })
            .sum();
        let exact = PI / 2.0 * 10.0 * 20.0;
        assert!(
            (area - exact).abs() < exact * 0.01,
            "area {area} against {exact}"
        );
    }

    #[test]
    fn a_whole_sphere_bounded_by_its_seam_is_whole() {
        // The seam from pole to pole, used both ways: the whole sphere.
        let text = format!(
            "{HEAD}#10=SPHERICAL_SURFACE('',#4,10.);
#400=CARTESIAN_POINT('',(0.,0.,-10.));
#401=CARTESIAN_POINT('',(0.,0.,10.));
#402=VERTEX_POINT('',#400);
#403=VERTEX_POINT('',#401);
#404=DIRECTION('',(0.,-1.,0.));
#405=AXIS2_PLACEMENT_3D('',#1,#404,#3);
#406=CIRCLE('',#405,10.);
#407=EDGE_CURVE('',#402,#403,#406,.T.);
#408=ORIENTED_EDGE('',*,*,#407,.T.);
#409=ORIENTED_EDGE('',*,*,#407,.F.);
#410=EDGE_LOOP('',(#408,#409));
#411=FACE_OUTER_BOUND('',#410,.T.);
#412=ADVANCED_FACE('',(#411),#10,.T.);
#413=CLOSED_SHELL('',(#412));
#414=MANIFOLD_SOLID_BREP('Ball',#413);
#415=ADVANCED_BREP_SHAPE_REPRESENTATION('Ball',(#414),#9);
{TAIL}"
        );
        let scene = parse_step(&text, "file").expect("reads");
        let mesh = &scene.meshes[0];
        let v = volume(mesh).abs();
        let exact = 4.0 / 3.0 * PI * 1000.0;
        assert!(
            (v - exact).abs() < exact * 0.01,
            "volume {v} against {exact}"
        );
        assert!(watertight(mesh));
    }

    #[test]
    fn a_read_says_how_far_it_got_and_stops_when_asked() {
        let progress = ReadProgress::default();
        parse_step_with(&cylinder(), "file", &progress).expect("reads");
        let (stage, fraction) = progress.get();
        assert_eq!(stage, ReadStage::Shaping);
        assert!(fraction.is_some());
        let stopped = ReadProgress::default();
        stopped.cancel();
        assert!(matches!(
            parse_step_with(&cylinder(), "file", &stopped),
            Err(StepError::Cancelled)
        ));
    }

    #[test]
    fn kreates_own_step_comes_back() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let text = crate::step::write_step("t", &[("Box".into(), &cube, DAffine3::IDENTITY)], 1.0);
        let scene = parse_step(&text, "t").expect("reads");
        assert_eq!(scene.source.unit_scale, 1.0);
        let mesh = &scene.meshes[0];
        assert_eq!(mesh.positions.len(), 8, "corners shared");
        assert_eq!(mesh.faces.len(), 12);
        assert!(watertight(mesh));
        assert!((volume(mesh) - 8.0).abs() < 1e-6);
        assert_eq!(scene.nodes[0].name, "Box");
    }

    #[test]
    fn strings_decode_and_a_bad_entity_is_stepped_over() {
        assert_eq!(decode(b"caf\\X\\E9"), "caf\u{e9}");
        assert_eq!(decode(b"\\X2\\D55CAE00\\X0\\"), "\u{d55c}\u{ae00}");
        let text = cylinder().replace(
            "#71=PRODUCT_CONTEXT('',#70,'');",
            "#71=PRODUCT_CONTEXT('',#70,'';\n#999=JUNK(((;",
        );
        let scene = parse_step(&text, "file").expect("reads past it");
        assert_eq!(scene.meshes.len(), 1);
        assert!(matches!(
            parse_step("solid x", "f"),
            Err(StepError::NotStep)
        ));
    }
}

/// Reads the files `KREATE_STEP_FILES` names (separated by `;`) and reports
/// what came of each: for trying the reader on real CAD output.
#[cfg(test)]
#[test]
#[ignore]
fn read_real_files() {
    let Ok(list) = std::env::var("KREATE_STEP_FILES") else {
        return;
    };
    for path in list.split(';').filter(|p| !p.is_empty()) {
        let t = std::time::Instant::now();
        let bytes = std::fs::read(path).expect("readable");
        let text = String::from_utf8_lossy(&bytes);
        match parse_step(&text, "f") {
            Ok(scene) => {
                let tris: usize = scene.meshes.iter().map(|m| m.faces.len()).sum();
                eprintln!(
                    "{path}: {:.1} MB, {} ms, {} meshes, {} nodes, {} tris, {} materials, unit {}, notes {:?}",
                    bytes.len() as f64 / 1e6,
                    t.elapsed().as_millis(),
                    scene.meshes.len(),
                    scene.nodes.len(),
                    tris,
                    scene.materials.len(),
                    scene.source.unit_scale,
                    scene.source.notes
                );
            }
            Err(e) => eprintln!("{path}: error {e}"),
        }
    }
}
