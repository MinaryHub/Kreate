//! FBX, binary and ASCII: what most other tools and asset stores hand over.
//!
//! Autodesk publishes no specification, but the container is well understood:
//! a tree of named records, each with a list of typed values and children of
//! its own. Binary files store that tree with sizes and type codes, large
//! arrays optionally zlib-compressed; ASCII files write the same tree as
//! `Name: values { children }`. Both are read into one [`Node`] tree, and the
//! scene is taken from that.
//!
//! # What is read
//!
//! - **Meshes:** `Geometry` records — control points, polygons as written
//!   (n-gons kept), normals and the first UV set in any of FBX's mapping and
//!   reference modes, and per-polygon material indices.
//! - **Placement:** `Model` records and their parents, with translation,
//!   rotation (in its rotation order, with pre- and post-rotation) and scale.
//!   A geometric offset — a transform on a mesh that its children do not
//!   inherit — is applied to that mesh's points.
//! - **Materials:** colour, emission, opacity, roughness and metal, as FBX's
//!   own surfaces have them and as Maya's and 3ds Max's newer ones do; and
//!   the pictures of each, with a normal map, embedded or beside the file,
//!   repeated as the file repeats them.
//! - **Conventions:** `GlobalSettings` says which axis is up and how many
//!   centimetres a unit is, and both are applied.
//!
//! - **Skinning:** a `Skin` deformer's clusters — each a bone, the control
//!   points it moves and how much, and where bone and mesh stood at the bind
//!   — as the IR's skin and per-vertex weights, the four strongest a vertex.
//! - **Animation:** each `AnimationStack` — a take, as Mixamo or Maya write
//!   them — as a clip: every model's translation, rotation and scale curves,
//!   keyed where the curves are keyed and read straight between.
//! - **Blend shapes**, in-between ones with them, as morph targets.
//! - **Cameras and lights**, as the IR has them.
//!
//! Pivots are ignored, which is right for the many files whose pivots are
//! zero and an approximation for the rest.

use crate::ir::{
    ImportMaterial, ImportMesh, ImportNode, ImportNodeData, ImportScene, ImportTransform,
    LossyNote, SourceMetadata,
};
use ahash::AHashMap;
use glam::{Affine2, Mat4, Quat, Vec2, Vec3};
use kreate_math::{AxisConvention, Handedness, UpAxis};

#[derive(Debug, thiserror::Error)]
pub enum FbxError {
    #[error("not an FBX file")]
    NotFbx,
    #[error("the file ends inside a record at byte {0}")]
    Truncated(usize),
    #[error("a record at byte {at}: {what}")]
    Corrupt { at: usize, what: String },
    #[error("line {line}: {what}")]
    Ascii { line: usize, what: String },
}

/// One value of a record.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Ints(Vec<i64>),
    Floats(Vec<f64>),
}

impl Value {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    /// An array as numbers, whatever it was stored as.
    pub(crate) fn floats(&self) -> Vec<f64> {
        match self {
            Value::Floats(v) => v.clone(),
            Value::Ints(v) => v.iter().map(|i| *i as f64).collect(),
            Value::Int(i) => vec![*i as f64],
            Value::Float(f) => vec![*f],
            _ => Vec::new(),
        }
    }

    fn ints(&self) -> Vec<i64> {
        match self {
            Value::Ints(v) => v.clone(),
            Value::Floats(v) => v.iter().map(|f| *f as i64).collect(),
            Value::Int(i) => vec![*i],
            _ => Vec::new(),
        }
    }
}

/// One record: its name, its values and its children.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub values: Vec<Value>,
    pub children: Vec<Node>,
}

impl Node {
    pub(crate) fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub(crate) fn value(&self, i: usize) -> Option<&Value> {
        self.values.get(i)
    }

    /// A `Properties70` entry's values after its name and three type words —
    /// or, for an older file's `Properties60`, after its name and two.
    fn property(&self, key: &str) -> Option<&[Value]> {
        for (block, skip) in [("Properties70", 4), ("Properties60", 3)] {
            if let Some(found) = self.child(block).and_then(|props| {
                props
                    .children
                    .iter()
                    .find(|p| p.value(0).and_then(Value::as_str) == Some(key))
            }) {
                return Some(found.values.get(skip..).unwrap_or(&[]));
            }
        }
        None
    }

    fn property_vec3(&self, key: &str) -> Option<Vec3> {
        let v = self.property(key)?;
        Some(Vec3::new(
            v.first()?.as_f64()? as f32,
            v.get(1)?.as_f64()? as f32,
            v.get(2)?.as_f64()? as f32,
        ))
    }

    fn property_f64(&self, key: &str) -> Option<f64> {
        self.property(key)?.first()?.as_f64()
    }
}

// --- the container ----------------------------------------------------------

const MAGIC: &[u8] = b"Kaydara FBX Binary  \0";

/// The record tree of a file, binary or ASCII.
pub fn parse_tree(bytes: &[u8]) -> Result<Vec<Node>, FbxError> {
    if bytes.starts_with(MAGIC) {
        parse_binary(bytes)
    } else {
        // In whatever code page: only what its parts are called is in it.
        let text = crate::scene_file::text_of(bytes, &mut false);
        if !text.trim_start().starts_with(';') && !text.contains("FBXHeaderExtension") {
            return Err(FbxError::NotFbx);
        }
        parse_ascii(&text)
    }
}

fn parse_binary(bytes: &[u8]) -> Result<Vec<Node>, FbxError> {
    if bytes.len() < 27 {
        return Err(FbxError::Truncated(bytes.len()));
    }
    let version = u32::from_le_bytes([bytes[23], bytes[24], bytes[25], bytes[26]]);
    let wide = version >= 7500;
    let mut reader = Binary { bytes, wide };
    let mut at = 27;
    let mut nodes = Vec::new();
    while let Some((node, next)) = reader.node(at, 0)? {
        nodes.push(node);
        at = next;
    }
    Ok(nodes)
}

struct Binary<'a> {
    bytes: &'a [u8],
    wide: bool,
}

impl Binary<'_> {
    fn take(&self, at: usize, n: usize) -> Result<&[u8], FbxError> {
        self.bytes
            .get(at..at.checked_add(n).ok_or(FbxError::Truncated(at))?)
            .ok_or(FbxError::Truncated(at))
    }

    fn u32(&self, at: usize) -> Result<u32, FbxError> {
        let b = self.take(at, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&self, at: usize) -> Result<u64, FbxError> {
        let b = self.take(at, 8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    /// The record at `at`, and where the next one starts; `None` for the
    /// empty record that ends a list, or the end of the file.
    fn node(&mut self, at: usize, depth: usize) -> Result<Option<(Node, usize)>, FbxError> {
        if depth > 64 {
            return Err(FbxError::Corrupt {
                at,
                what: "records nested too deep".into(),
            });
        }
        let word = if self.wide { 8 } else { 4 };
        if at + 3 * word + 1 > self.bytes.len() {
            return Ok(None);
        }
        let read = |s: &Self, k: usize| -> Result<usize, FbxError> {
            Ok(if s.wide {
                s.u64(at + k * 8)? as usize
            } else {
                s.u32(at + k * 4)? as usize
            })
        };
        let end = read(self, 0)?;
        let count = read(self, 1)?;
        let _list_len = read(self, 2)?;
        let name_len = self.take(at + 3 * word, 1)?[0] as usize;
        if end == 0 {
            return Ok(None);
        }
        if end <= at || end > self.bytes.len() {
            return Err(FbxError::Corrupt {
                at,
                what: format!("it claims to end at byte {end}"),
            });
        }
        let mut cursor = at + 3 * word + 1;
        let name = String::from_utf8_lossy(self.take(cursor, name_len)?).into_owned();
        cursor += name_len;
        let mut values = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            let (value, next) = self.value(cursor)?;
            values.push(value);
            cursor = next;
        }
        let mut children = Vec::new();
        while cursor < end {
            match self.node(cursor, depth + 1)? {
                Some((child, next)) => {
                    children.push(child);
                    cursor = next;
                }
                None => break,
            }
        }
        Ok(Some((
            Node {
                name,
                values,
                children,
            },
            end,
        )))
    }

    fn value(&self, at: usize) -> Result<(Value, usize), FbxError> {
        let code = self.take(at, 1)?[0];
        let at = at + 1;
        let b = |n| self.take(at, n);
        Ok(match code {
            b'Y' => {
                let v = b(2)?;
                (Value::Int(i16::from_le_bytes([v[0], v[1]]) as i64), at + 2)
            }
            b'C' => (Value::Int(b(1)?[0] as i64), at + 1),
            b'I' => (Value::Int(self.u32(at)? as i32 as i64), at + 4),
            b'F' => (Value::Float(f32::from_bits(self.u32(at)?) as f64), at + 4),
            b'D' => (Value::Float(f64::from_bits(self.u64(at)?)), at + 8),
            b'L' => (Value::Int(self.u64(at)? as i64), at + 8),
            b'S' | b'R' => {
                let n = self.u32(at)? as usize;
                let raw = self.take(at + 4, n)?;
                let value = if code == b'S' {
                    Value::Text(String::from_utf8_lossy(raw).into_owned())
                } else {
                    Value::Bytes(raw.to_vec())
                };
                (value, at + 4 + n)
            }
            b'f' | b'd' | b'l' | b'i' | b'b' => {
                let count = self.u32(at)? as usize;
                let encoding = self.u32(at + 4)?;
                let stored = self.u32(at + 8)? as usize;
                let raw = self.take(at + 12, stored)?;
                let size = match code {
                    b'd' | b'l' => 8,
                    b'f' | b'i' => 4,
                    _ => 1,
                };
                let wanted = count.checked_mul(size).ok_or(FbxError::Corrupt {
                    at,
                    what: "an array too large".into(),
                })?;
                // Bounded by what the bytes can hold: a count from the file
                // does not size an allocation on its own say-so.
                if wanted > raw.len().saturating_mul(1032).max(1 << 20) {
                    return Err(FbxError::Corrupt {
                        at,
                        what: format!("an array of {count} claims more than its bytes hold"),
                    });
                }
                let data = if encoding == 1 {
                    use std::io::Read;
                    let mut out = Vec::with_capacity(wanted);
                    flate2::read::ZlibDecoder::new(raw)
                        .take(wanted as u64)
                        .read_to_end(&mut out)
                        .map_err(|e| FbxError::Corrupt {
                            at,
                            what: format!("a compressed array: {e}"),
                        })?;
                    out
                } else {
                    raw.to_vec()
                };
                if data.len() < wanted {
                    return Err(FbxError::Corrupt {
                        at,
                        what: "an array shorter than its count".into(),
                    });
                }
                let value = match code {
                    b'd' => Value::Floats(
                        data.as_chunks::<8>()
                            .0
                            .iter()
                            .take(count)
                            .map(|c| f64::from_le_bytes(*c))
                            .collect(),
                    ),
                    b'f' => Value::Floats(
                        data.as_chunks::<4>()
                            .0
                            .iter()
                            .take(count)
                            .map(|c| f32::from_le_bytes(*c) as f64)
                            .collect(),
                    ),
                    b'l' => Value::Ints(
                        data.as_chunks::<8>()
                            .0
                            .iter()
                            .take(count)
                            .map(|c| i64::from_le_bytes(*c))
                            .collect(),
                    ),
                    b'i' => Value::Ints(
                        data.as_chunks::<4>()
                            .0
                            .iter()
                            .take(count)
                            .map(|c| i32::from_le_bytes(*c) as i64)
                            .collect(),
                    ),
                    _ => Value::Ints(data.iter().take(count).map(|b| *b as i64).collect()),
                };
                (value, at + 12 + stored)
            }
            other => {
                return Err(FbxError::Corrupt {
                    at,
                    what: format!("an unknown value type `{}`", other as char),
                })
            }
        })
    }
}

/// The ASCII form: `Name: value, value { children }`, `;` comments, and
/// arrays as `*count { a: values }`.
fn parse_ascii(text: &str) -> Result<Vec<Node>, FbxError> {
    #[derive(Debug, PartialEq)]
    enum Token {
        Key(String),
        Text(String),
        Number(String),
        Open,
        Close,
    }
    let mut tokens: Vec<(usize, Token)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line_no = n + 1;
        let mut chars = line.char_indices().peekable();
        while let Some(&(i, c)) = chars.peek() {
            match c {
                ';' => break,
                ' ' | '\t' | ',' | '\r' => {
                    chars.next();
                }
                '{' => {
                    tokens.push((line_no, Token::Open));
                    chars.next();
                }
                '}' => {
                    tokens.push((line_no, Token::Close));
                    chars.next();
                }
                '"' => {
                    chars.next();
                    let start = i + 1;
                    let mut end = line.len();
                    for (j, d) in chars.by_ref() {
                        if d == '"' {
                            end = j;
                            break;
                        }
                    }
                    tokens.push((line_no, Token::Text(line[start..end].to_string())));
                }
                _ => {
                    let start = i;
                    let mut end = line.len();
                    while let Some(&(j, d)) = chars.peek() {
                        if matches!(d, ' ' | '\t' | ',' | '{' | '}' | '"' | '\r') {
                            end = j;
                            break;
                        }
                        chars.next();
                    }
                    let word = &line[start..end];
                    if let Some(key) = word.strip_suffix(':') {
                        tokens.push((line_no, Token::Key(key.to_string())));
                    } else if let Some(count) = word.strip_prefix('*') {
                        // An array's count: the values follow in `{ a: ... }`.
                        let _ = count;
                    } else if word.parse::<f64>().is_ok() {
                        tokens.push((line_no, Token::Number(word.to_string())));
                    } else {
                        tokens.push((line_no, Token::Text(word.to_string())));
                    }
                }
            }
        }
    }

    fn number(word: &str) -> Value {
        if !word.contains(['.', 'e', 'E']) {
            if let Ok(i) = word.parse::<i64>() {
                return Value::Int(i);
            }
        }
        Value::Float(word.parse().unwrap_or(0.0))
    }

    // A record: its key, then values up to the next key, `{` or `}`.
    fn record(tokens: &[(usize, Token)], at: &mut usize, depth: usize) -> Result<Node, FbxError> {
        let (line, Token::Key(name)) = &tokens[*at] else {
            return Err(FbxError::Ascii {
                line: tokens[*at].0,
                what: "expected a name".into(),
            });
        };
        if depth > 64 {
            return Err(FbxError::Ascii {
                line: *line,
                what: "records nested too deep".into(),
            });
        }
        *at += 1;
        let mut node = Node {
            name: name.clone(),
            ..Default::default()
        };
        while let Some((_, token)) = tokens.get(*at) {
            match token {
                Token::Number(w) => node.values.push(number(w)),
                Token::Text(t) => node.values.push(Value::Text(t.clone())),
                _ => break,
            }
            *at += 1;
        }
        if matches!(tokens.get(*at), Some((_, Token::Open))) {
            *at += 1;
            loop {
                match tokens.get(*at) {
                    Some((_, Token::Close)) => {
                        *at += 1;
                        break;
                    }
                    Some((_, Token::Key(_))) => node.children.push(record(tokens, at, depth + 1)?),
                    Some((l, _)) => {
                        return Err(FbxError::Ascii {
                            line: *l,
                            what: "a value where a name belongs".into(),
                        })
                    }
                    None => break,
                }
            }
        }
        // An array written `*n { a: ... }`: its values become the record's.
        if node.values.is_empty() && node.children.len() == 1 && node.children[0].name == "a" {
            let values = std::mem::take(&mut node.children[0].values);
            node.children.clear();
            let any_float = values.iter().any(|v| matches!(v, Value::Float(_)));
            node.values.push(if any_float {
                Value::Floats(values.iter().filter_map(Value::as_f64).collect())
            } else {
                Value::Ints(values.iter().filter_map(Value::as_i64).collect())
            });
        }
        Ok(node)
    }

    let mut nodes = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        match &tokens[at] {
            (_, Token::Key(_)) => nodes.push(record(&tokens, &mut at, 0)?),
            (line, _) => {
                return Err(FbxError::Ascii {
                    line: *line,
                    what: "a value outside any record".into(),
                })
            }
        }
    }
    Ok(nodes)
}

// --- the scene ----------------------------------------------------------------

/// An object's name without its class: binary files write `Name\0\x01Class`,
/// ASCII files `Class::Name`. A class with no name is called by its class.
fn clean_name(raw: &str) -> String {
    let (name, class) = match raw.split_once("\u{0}\u{1}") {
        Some((name, class)) => (name, class),
        None => raw
            .split_once("::")
            .map_or((raw, ""), |(class, name)| (name, class)),
    };
    if name.is_empty() && !class.is_empty() {
        class.to_string()
    } else {
        name.to_string()
    }
}

/// Euler angles in degrees, in FBX's rotation order (`0` is XYZ: X turns
/// first), as one rotation.
///
/// The order is `Lcl Rotation`'s alone: a model's `PreRotation` and
/// `PostRotation` turn XYZ whatever it says.
fn euler(degrees: Vec3, order: i64) -> Quat {
    let r = degrees * (std::f32::consts::PI / 180.0);
    let (x, y, z) = (
        Quat::from_rotation_x(r.x),
        Quat::from_rotation_y(r.y),
        Quat::from_rotation_z(r.z),
    );
    match order {
        1 => y * z * x, // XZY
        2 => x * z * y, // YZX
        3 => z * x * y, // YXZ
        4 => y * x * z, // ZXY
        5 => x * y * z, // ZYX
        _ => z * y * x, // XYZ
    }
}

/// A layer of per-corner values — normals, UVs — read once: how its values
/// are laid on the mesh, and the values and their indices.
struct Layer {
    mapping: String,
    direct: bool,
    data: Vec<f64>,
    index: Vec<i64>,
    stride: usize,
}

impl Layer {
    fn read(layer: &Node, data: &str, index: &str, stride: usize) -> Self {
        let word = |key: &str, default: &str| {
            layer
                .child(key)
                .and_then(|n| n.value(0))
                .and_then(Value::as_str)
                .unwrap_or(default)
                .to_string()
        };
        Self {
            mapping: word("MappingInformationType", "ByPolygonVertex"),
            direct: word("ReferenceInformationType", "Direct") == "Direct",
            data: layer
                .child(data)
                .and_then(|n| n.value(0))
                .map(Value::floats)
                .unwrap_or_default(),
            index: layer
                .child(index)
                .and_then(|n| n.value(0))
                .map(Value::ints)
                .unwrap_or_default(),
            stride,
        }
    }

    /// The value at a corner of a polygon, on a vertex.
    fn at(&self, polygon: usize, corner: usize, vertex: usize) -> Option<&[f64]> {
        let at = match self.mapping.as_str() {
            "ByPolygonVertex" => corner,
            "ByVertex" | "ByVertice" | "ByControlPoint" => vertex,
            "ByPolygon" => polygon,
            _ => 0,
        };
        let at = if self.direct {
            at
        } else {
            usize::try_from(*self.index.get(at)?).ok()?
        };
        // Checked: an index from a broken file can be anything, and past
        // the end is `None`, not an overflow.
        let start = at.checked_mul(self.stride)?;
        let end = start.checked_add(self.stride)?;
        self.data.get(start..end)
    }
}

/// A camera attribute as the IR has it: its vertical angle from the lens and
/// film when the file gives them, its field of view otherwise.
fn camera_of(attribute: &Node, name: String) -> crate::ir::ImportCamera {
    let focal = attribute.property_f64("FocalLength");
    // Inches, as FBX keeps film backs.
    let film = attribute.property_f64("FilmHeight");
    let fov_y = match (focal, film) {
        (Some(f), Some(h)) if f > 0.0 && h > 0.0 => 2.0 * ((h * 25.4 / 2.0) / f).atan(),
        _ => attribute
            .property_f64("FieldOfViewY")
            .or_else(|| attribute.property_f64("FieldOfView"))
            .unwrap_or(40.0)
            .to_radians(),
    };
    let ortho = attribute.property_f64("CameraProjectionType") == Some(1.0);
    crate::ir::ImportCamera {
        name,
        fov_y: (!ortho).then_some(fov_y as f32),
        ortho_width: ortho.then(|| attribute.property_f64("OrthoZoom").unwrap_or(1.0) as f32),
        clip_near: attribute.property_f64("NearPlane").unwrap_or(10.0) as f32,
        clip_far: attribute.property_f64("FarPlane").map(|f| f as f32),
    }
}

/// A light attribute as the IR has it: point, sun or spot, its colour, and
/// an amount read from FBX's unitless intensity.
fn light_of(attribute: &Node, name: String) -> Option<crate::ir::ImportLight> {
    use crate::ir::ImportLightKind;
    let colour = attribute.property_vec3("Color").unwrap_or(Vec3::ONE);
    let amount = attribute.property_f64("Intensity").unwrap_or(100.0) as f32;
    let kind = match attribute.property_f64("LightType").unwrap_or(0.0) as i64 {
        1 => ImportLightKind::Directional,
        2 => {
            let outer = attribute
                .property_f64("OuterAngle")
                .or_else(|| attribute.property_f64("Cone angle"))
                .unwrap_or(45.0)
                .to_radians() as f32
                * 0.5;
            let inner = attribute
                .property_f64("InnerAngle")
                .map_or(outer * 0.8, |a| a.to_radians() as f32 * 0.5)
                .min(outer);
            ImportLightKind::Spot { inner, outer }
        }
        // A point, and an area light that a point stands in for.
        _ => ImportLightKind::Point,
    };
    let intensity = match kind {
        ImportLightKind::Directional => amount * 10.0,
        _ => amount,
    };
    Some(crate::ir::ImportLight {
        name,
        kind,
        color: [colour.x, colour.y, colour.z],
        intensity,
        range: None,
    })
}

/// A link: a child, its parent, and the parent's property that it drives.
type Link = (i64, i64, Option<String>);

/// How a model wears a mesh: which, its materials in the model's order, and
/// what is done to its points.
type Wear = (usize, Vec<usize>, [u32; 16]);

fn id_of(n: &Node) -> Option<i64> {
    n.value(0).and_then(Value::as_i64)
}

/// A file's records by their ids and its links by either end, each in the
/// file's order: a building has tens of thousands of both, and every part of
/// it asks for its own.
struct Web<'a> {
    links: Vec<Link>,
    by_child: AHashMap<i64, Vec<usize>>,
    by_parent: AHashMap<i64, Vec<usize>>,
    records: AHashMap<i64, &'a Node>,
}

impl<'a> Web<'a> {
    fn new(objects: &'a Node, connections: Option<&Node>) -> Self {
        let mut web = Web {
            links: Vec::new(),
            by_child: AHashMap::new(),
            by_parent: AHashMap::new(),
            records: AHashMap::new(),
        };
        for c in connections
            .into_iter()
            .flat_map(|c| &c.children)
            .filter(|c| c.name == "C")
        {
            let end = |i: usize| c.value(i).and_then(Value::as_i64);
            let (Some(child), Some(parent)) = (end(1), end(2)) else {
                continue;
            };
            let at = web.links.len();
            web.by_child.entry(child).or_default().push(at);
            web.by_parent.entry(parent).or_default().push(at);
            let property = c.value(3).and_then(Value::as_str).map(str::to_string);
            web.links.push((child, parent, property));
        }
        for record in &objects.children {
            if let Some(id) = id_of(record) {
                web.records.entry(id).or_insert(record);
            }
        }
        web
    }

    /// The links up from `id`: what it is part of.
    fn up(&self, id: i64) -> impl Iterator<Item = &Link> + '_ {
        let at = self.by_child.get(&id).into_iter().flatten();
        at.map(|i| &self.links[*i])
    }

    /// The links down from `id`: what is part of it.
    fn down(&self, id: i64) -> impl Iterator<Item = &Link> + '_ {
        let at = self.by_parent.get(&id).into_iter().flatten();
        at.map(|i| &self.links[*i])
    }

    fn record(&self, id: i64) -> Option<&'a Node> {
        self.records.get(&id).copied()
    }
}

// Which picture is a surface's what, by the last word of the property it is
// connected to, small letters: FBX's own names; Maya's Standard Surface
// (`Maya|baseColor`) and its Stingray shader (`Maya|TEX_color_map`); 3ds Max's
// physical materials (`3dsMax|Parameters|base_color_map`) and V-Ray's
// (`3dsMax|maps|texmap_diffuse`).
const COLOUR_MAPS: &[&str] = &[
    "diffusecolor",
    "diffuse",
    "basecolor",
    "tex_color_map",
    "base_color_map",
    "texmap_diffuse",
];
const BUMP_MAPS: &[&str] = &[
    "normalmap",
    "normalcamera",
    "tex_normal_map",
    "norm_map",
    "bump",
    "bump_map",
    "texmap_bump",
];
const GLOW_MAPS: &[&str] = &[
    "emissivecolor",
    "emissioncolor",
    "tex_emissive_map",
    "emit_color_map",
    "texmap_self_illumination",
];
const ROUGH_MAPS: &[&str] = &["specularroughness", "tex_roughness_map", "roughness_map"];
const SHINE_MAPS: &[&str] = &[
    "shininessexponent",
    "shininess",
    "texmap_reflectionglossiness",
];
const METAL_MAPS: &[&str] = &[
    "metalness",
    "tex_metallic_map",
    "metalness_map",
    "texmap_metalness",
];
const OPACITY_MAPS: &[&str] = &[
    "transparentcolor",
    "transparencyfactor",
    "opacity",
    "cutout_map",
    "opacity_map",
    "texmap_opacity",
];

// The same surfaces' plain numbers.
const COLOURS: &[&str] = &[
    "Maya|baseColor",
    "Maya|base_color",
    "3dsMax|Parameters|base_color",
    "3dsMax|main|basecolor",
    "DiffuseColor",
    "Diffuse",
];
const ROUGHNESSES: &[&str] = &[
    "Maya|specularRoughness",
    "Maya|roughness",
    "3dsMax|Parameters|roughness",
    "3dsMax|main|roughness",
];
const METALS: &[&str] = &[
    "Maya|metalness",
    "Maya|metallic",
    "3dsMax|Parameters|metalness",
    "3dsMax|main|metalness",
];
// What only they have words for: how much of a surface is glass, the colour of
// what goes through it, and how far that is bent.
const GLASSES: &[&str] = &["Maya|transmission", "3dsMax|Parameters|transparency"];
const GLASS_COLOURS: &[&str] = &["Maya|transmissionColor", "3dsMax|Parameters|trans_color"];
const BENDS: &[&str] = &["Maya|specularIOR", "3dsMax|Parameters|trans_ior"];

/// How a texture lies on what wears it: its `Scaling` times over, turned, and
/// moved, or by the `ModelUV…` records of an older file.
fn lie_of(texture: &Node) -> Affine2 {
    let pair = |key: &str| {
        let node = texture.child(key)?;
        let at = |i: usize| Some(node.value(i)?.as_f64()? as f32);
        Some(Vec2::new(at(0)?, at(1)?))
    };
    let given = |key: &str| texture.property_vec3(key).map(Vec3::truncate);
    let scale = given("Scaling").or_else(|| pair("ModelUVScaling"));
    let moved = given("Translation").or_else(|| pair("ModelUVTranslation"));
    let turn = texture.property_vec3("Rotation").map_or(0.0, |r| r.z);
    let lie = Affine2::from_scale(scale.unwrap_or(Vec2::ONE))
        * Affine2::from_angle(turn.to_radians())
        * Affine2::from_translation(-moved.unwrap_or(Vec2::ZERO));
    match lie.is_finite() && lie.matrix2.determinant() != 0.0 {
        true => lie,
        false => Affine2::IDENTITY,
    }
}

/// Puts on a mesh what the model wearing it has: the scene's materials for
/// the model's own numbers of them, and its geometric offset.
fn dress(target: &mut ImportMesh, own: &[usize], offset: Mat4) {
    if offset != Mat4::IDENTITY {
        let normal = Mat4::from_mat3(glam::Mat3::from_mat4(offset).inverse().transpose());
        for p in &mut target.positions {
            *p = offset.transform_point3(*p);
        }
        for n in target.corner_normals.iter_mut().flatten() {
            *n = normal.transform_vector3(*n).normalize_or_zero();
        }
    }
    match (&mut target.face_materials, own) {
        (list, []) => *list = None,
        (Some(list), own) => {
            for m in list.iter_mut() {
                let named = usize::try_from(*m).ok().and_then(|m| own.get(m));
                *m = named.map_or(-1, |i| *i as i32);
            }
        }
        (list, [first, ..]) => *list = Some(vec![*first as i32; target.faces.len()]),
    }
}

/// Reads an FBX file into the IR.
///
/// `file` finds a texture the file names but does not carry: its path as the
/// file wrote it, to the bytes, or `None`.
pub fn parse_fbx(
    bytes: &[u8],
    file: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<ImportScene, FbxError> {
    let tree = parse_tree(bytes)?;
    let top = |name: &str| tree.iter().find(|n| n.name == name);
    let mut source = SourceMetadata::new("fbx");

    let empty = Node::default();
    let objects = top("Objects").unwrap_or(&empty);
    // Which axis is up, and how big a unit is: at the top of the file, or —
    // as FBX 7.0 wrote it — among the objects.
    let settings = top("GlobalSettings").or_else(|| objects.child("GlobalSettings"));
    let setting = |key: &str| settings.and_then(|s| s.property_f64(key));
    let up = setting("UpAxis").unwrap_or(1.0) as i64;
    source.axis = AxisConvention {
        up: if up == 2 { UpAxis::ZUp } else { UpAxis::YUp },
        handedness: Handedness::Right,
    };
    if settings.is_none() {
        source.notes.push(LossyNote::AssumedAxisConvention {
            assumed: "Y up (the file has no GlobalSettings)".into(),
        });
    } else if up == 0 || setting("UpAxisSign").is_some_and(|s| s < 0.0) {
        source.notes.push(LossyNote::AssumedAxisConvention {
            assumed: "Y up (the file's up axis is one Kreate does not convert)".into(),
        });
    }
    source.unit_scale = (setting("UnitScaleFactor").unwrap_or(1.0) * 0.01) as f32;
    source.generator = top("FBXHeaderExtension")
        .and_then(|h| h.child("Creator"))
        .and_then(|c| c.value(0))
        .and_then(Value::as_str)
        .map(str::to_string);

    let web = Web::new(objects, top("Connections"));
    // Whose reading of FBX the file is by. Its materials are older than the
    // surfaces of today, and each program puts those in its own way.
    let by = |who: &str| {
        let said = source.generator.as_deref();
        said.is_some_and(|g| g.to_lowercase().starts_with(who))
    };
    let (ours, blenders) = (by("kreate"), by("blender"));

    let mut scene = ImportScene::new(source);

    // Textures: each `Texture` record's image and how it lies, by the
    // texture's id. Found one after another, an image that many of them name
    // once, and unpacked all at once.
    let mut textures: Vec<(i64, Affine2, usize)> = Vec::new();
    let mut packed: Vec<(String, Vec<u8>)> = Vec::new();
    let mut known: AHashMap<String, usize> = AHashMap::new();
    for texture in objects.children_named("Texture") {
        let Some(id) = id_of(texture) else { continue };
        // Embedded, in a `Video` the texture is connected from; else beside
        // the file, by the names it gives.
        let video = web
            .down(id)
            .find(|l| web.record(l.0).is_some_and(|o| o.name == "Video"));
        let embedded = video.and_then(|l| {
            let content = web.record(l.0)?.child("Content")?;
            match content.value(0)? {
                Value::Bytes(b) if !b.is_empty() => Some((format!("#{}", l.0), b)),
                _ => None,
            }
        });
        let named = ["RelativeFilename", "FileName", "Filename"]
            .iter()
            .filter_map(|k| {
                texture
                    .child(k)
                    .and_then(|n| n.value(0))
                    .and_then(Value::as_str)
            })
            .map(str::to_string)
            .collect::<Vec<_>>();
        let name = clean_name(
            texture
                .value(1)
                .and_then(Value::as_str)
                .unwrap_or("Texture"),
        );
        let lie = lie_of(texture);
        let names = embedded.iter().map(|(video, _)| video).chain(&named);
        if let Some(at) = names.into_iter().find_map(|n| known.get(n)) {
            textures.push((id, lie, *at));
            continue;
        }
        let found = match embedded {
            Some((video, bytes)) => Some((video, bytes.clone())),
            None => named
                .into_iter()
                .find_map(|n| file(&n).map(|bytes| (n, bytes))),
        };
        let Some((which, bytes)) = found else {
            scene.source.notes.push(LossyNote::Unsupported {
                what: format!("the texture {name}: its image was not found"),
            });
            continue;
        };
        known.insert(which, packed.len());
        textures.push((id, lie, packed.len()));
        packed.push((name, bytes));
    }
    let names: Vec<String> = packed.iter().map(|(name, _)| name.clone()).collect();
    let unpacked = crate::image_import::unpack_all(packed);
    let images: Vec<Option<usize>> = names
        .into_iter()
        .zip(unpacked)
        .map(|(name, image)| match image {
            Some(image) => {
                scene.images.push(image);
                Some(scene.images.len() - 1)
            }
            None => {
                scene.source.notes.push(LossyNote::Unsupported {
                    what: format!("the texture {name}: an image Kreate cannot read"),
                });
                None
            }
        })
        .collect();
    let picture_of: AHashMap<i64, (Affine2, usize)> = textures
        .into_iter()
        .filter_map(|(id, lie, at)| Some((id, (lie, images[at]?))))
        .collect();

    // Materials, by id.
    let mut material_of: AHashMap<i64, usize> = AHashMap::new();
    let mut lies: Vec<Affine2> = Vec::new();
    for m in objects.children_named("Material") {
        let Some(id) = id_of(m) else { continue };
        let name = clean_name(m.value(1).and_then(Value::as_str).unwrap_or("Material"));
        let colour = |names: &[&str]| names.iter().find_map(|n| m.property_vec3(n));
        let number = |names: &[&str]| {
            let found = names.iter().find_map(|n| m.property_f64(n));
            found.map(|v| v as f32)
        };
        // The pictures connected to it, by the last word of the property each
        // drives, straight or as the first layer of several.
        let maps: Vec<(String, (Affine2, usize))> = web
            .down(id)
            .filter_map(|l| {
                let word = l.2.as_deref()?.rsplit('|').next()?.to_lowercase();
                let layers = || web.down(l.0).find_map(|l| picture_of.get(&l.0));
                Some((word, *picture_of.get(&l.0).or_else(layers)?))
            })
            .collect();
        let map = |words: &[&str]| {
            let found = words
                .iter()
                .find_map(|w| maps.iter().find(|(own, _)| own == w));
            found.map(|(_, picture)| *picture)
        };

        // A picture is in place of the plain colour, and what is left there
        // is a grey that nobody sees. Kreate multiplies the two.
        let base_map = map(COLOUR_MAPS);
        let base = match base_map.is_some() && !ours {
            true => Vec3::ONE,
            false => colour(COLOURS).unwrap_or(Vec3::splat(0.8)),
        } * number(&["Maya|base", "DiffuseFactor"]).unwrap_or(1.0);
        // Of glass, the colour is that of what goes through.
        let glass = number(GLASSES).unwrap_or(0.0).clamp(0.0, 1.0);
        let base = match colour(GLASS_COLOURS).filter(|_| base_map.is_none()) {
            Some(through) => base.lerp(through, glass),
            None => base,
        };
        // A standard surface says how solid it is, and one that is glass is
        // there all the same. In FBX's own words there are three properties
        // for it, and programs that mean the same fill them in with
        // opposites. Between none and all, the factor is meant; at either end
        // of it, the others say which. A colour left at white does not:
        // nobody makes a thing to be nowhere.
        let opacity_map = map(OPACITY_MAPS);
        let solid = colour(&["Maya|opacity"]).map(|c| c.element_sum() / 3.0);
        let solid = solid.or((glass > 0.0).then_some(1.0));
        let clear = number(&["TransparencyFactor"]);
        let opacity = match (opacity_map, solid, clear) {
            (Some(_), ..) if !ours => 1.0,
            (_, Some(solid), _) => solid,
            (.., Some(clear)) if clear > 0.0 && clear < 1.0 => 1.0 - clear,
            _ => number(&["Opacity"]).unwrap_or_else(|| {
                let colour = colour(&["TransparentColor"]).map_or(0.0, |c| c.x);
                let clear = colour * clear.unwrap_or(1.0);
                1.0 - if clear < 1.0 { clear } else { 0.0 }
            }),
        };

        let glow_map = map(GLOW_MAPS);
        let glow = match glow_map.is_some() && !ours {
            true => Vec3::ONE,
            false => colour(&["EmissiveColor", "Maya|emissionColor"]).unwrap_or(Vec3::ZERO),
        } * number(&["EmissiveFactor", "Maya|emission"]).unwrap_or(1.0);

        let mut bumps = map(BUMP_MAPS);
        if let Some((_, i)) = bumps {
            if crate::image_import::is_grey(&scene.images[i]) {
                scene.source.notes.push(LossyNote::Unsupported {
                    what: format!(
                        "{name}: {} is a height map, which is not read",
                        scene.images[i].name
                    ),
                });
                bumps = None;
            }
        }
        // How strong a normal map is, where that is what the number says: to
        // others it is the depth of a height map.
        let normal_scale = match ours || blenders {
            true => number(&["BumpFactor"]).unwrap_or(1.0),
            false => 1.0,
        };

        // Blender's reading of a Phong exponent as a roughness.
        let phong = |n: f32| 1.0 - n.clamp(0.0, 100.0).sqrt() / 10.0;
        let roughness = number(ROUGHNESSES)
            .or_else(|| number(&["ShininessExponent", "Shininess"]).map(phong))
            .unwrap_or(0.5);
        let mut metallic = number(METALS).unwrap_or(0.0);
        let rough_map = map(ROUGH_MAPS);
        let mut shine_map = map(SHINE_MAPS).filter(|_| rough_map.is_none());
        let mut rough_map = rough_map;
        let mut metal_map = map(METAL_MAPS);
        if ours || blenders {
            // Blender has a surface's roughness and metal in the places FBX
            // keeps for its shine and its reflection, and Kreate after it.
            rough_map = rough_map.or(shine_map.take());
            metal_map = metal_map.or_else(|| map(&["reflectionfactor"]));
            metallic = number(&["ReflectionFactor"]).unwrap_or(metallic);
        }
        let maps = [
            ("colour", base_map, true),
            ("normal", bumps, true),
            ("roughness", rough_map.or(shine_map), true),
            ("metal", metal_map, true),
            ("emission", glow_map, false),
        ];
        let (lie, maps) = crate::ir::laid_alike(&name, maps, &mut scene.source.notes);
        let [base_color_texture, normal_texture, rough_map, metal_map, emissive_texture] = maps;
        lies.push(lie.unwrap_or(Affine2::IDENTITY));
        let glow = match glow_map.is_some() && emissive_texture.is_none() {
            true => Vec3::ZERO,
            false => glow,
        };

        // Past one is brightness, which is kept beside the colour.
        let emissive_strength = glow.max_element().max(1.0);
        let mut made = ImportMaterial {
            name,
            base_color: [base.x, base.y, base.z, opacity.clamp(0.0, 1.0)],
            roughness: roughness.clamp(0.0, 1.0),
            metallic: metallic.clamp(0.0, 1.0),
            emissive: glow / emissive_strength,
            emissive_strength,
            base_color_texture,
            normal_texture,
            normal_scale,
            emissive_texture,
            transmission: glass,
            ior: number(BENDS).filter(|n| *n >= 1.0).unwrap_or(1.5),
            ..Default::default()
        };
        let channel = |i: Option<usize>| i.map(|i| (i, 0));
        made.wear_metal_and_rough(channel(metal_map), channel(rough_map), &mut scene.images);
        if shine_map.is_some() && made.metallic_roughness_texture.is_some() {
            // How smooth it is, and not how rough.
            let both = scene.images.last_mut().map(|i| &mut i.pixels);
            for texel in both.map_or(&mut [][..], |p| p.as_chunks_mut::<4>().0) {
                texel[1] = 255 - texel[1];
            }
        }
        if let Some((_, mask)) = opacity_map {
            crate::mtl::cut_out(&mut made, mask, &mut scene.images, &mut scene.source.notes);
        }
        scene.materials.push(made);
        material_of.entry(id).or_insert(scene.materials.len() - 1);
    }

    // Meshes, by geometry id.
    let mut mesh_of: AHashMap<i64, usize> = AHashMap::new();
    for g in objects.children_named("Geometry") {
        if g.value(2).and_then(Value::as_str) != Some("Mesh") {
            continue;
        }
        let Some(id) = id_of(g) else { continue };
        let name = clean_name(g.value(1).and_then(Value::as_str).unwrap_or("Mesh"));
        let points = g
            .child("Vertices")
            .and_then(|v| v.value(0))
            .map(Value::floats);
        let indices = g
            .child("PolygonVertexIndex")
            .and_then(|v| v.value(0))
            .map(Value::ints);
        let (Some(points), Some(indices)) = (points, indices) else {
            continue;
        };
        let positions: Vec<Vec3> = points
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32))
            .collect();
        // A negative index ends a polygon: its vertex is the bits inverted.
        let mut polygons: Vec<Vec<(usize, usize)>> = Vec::new();
        let mut current = Vec::new();
        for (corner, i) in indices.iter().enumerate() {
            let (vertex, last) = if *i < 0 { (!*i, true) } else { (*i, false) };
            current.push((vertex.max(0) as usize, corner));
            if last {
                polygons.push(std::mem::take(&mut current));
            }
        }
        let normals_layer = g
            .child("LayerElementNormal")
            .map(|l| Layer::read(l, "Normals", "NormalsIndex", 3));
        let uv_layer = g
            .child("LayerElementUV")
            .map(|l| Layer::read(l, "UV", "UVIndex", 2));
        // The array is the indices themselves, whatever the reference type
        // says: one for all, or one a polygon.
        let material_layer = g
            .child("LayerElementMaterial")
            .map(|l| Layer::read(l, "", "Materials", 1));
        let mut faces = Vec::with_capacity(polygons.len());
        let mut normals = Vec::new();
        let mut uvs = Vec::new();
        let mut materials = Vec::new();
        let mut notes = Vec::new();
        for (p, polygon) in polygons.iter().enumerate() {
            if polygon.iter().any(|(v, _)| *v >= positions.len()) {
                notes.push(LossyNote::OutOfRangeIndex {
                    mesh: name.clone(),
                    face: p,
                });
                continue;
            }
            if polygon.len() < 3 {
                notes.push(LossyNote::DroppedDegenerateFace {
                    mesh: name.clone(),
                    face: p,
                });
                continue;
            }
            faces.push(polygon.iter().map(|(v, _)| *v as u32).collect::<Vec<_>>());
            for (v, corner) in polygon {
                if let Some(layer) = &normals_layer {
                    let n = layer.at(p, *corner, *v).unwrap_or(&[0.0, 0.0, 1.0]);
                    normals.push(Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32));
                }
                if let Some(layer) = &uv_layer {
                    let t = layer.at(p, *corner, *v).unwrap_or(&[0.0, 0.0]);
                    uvs.push(Vec2::new(t[0] as f32, t[1] as f32));
                }
            }
            if let Some(layer) = &material_layer {
                // The array is the indices themselves, whatever the
                // reference type says: one for all, or one a polygon.
                let m = if layer.mapping == "ByPolygon" {
                    layer.index.get(p)
                } else {
                    layer.index.first()
                };
                materials.push(m.copied().unwrap_or(0) as i32);
            }
        }
        scene.source.notes.extend(notes);
        scene.meshes.push(ImportMesh {
            name,
            positions,
            faces,
            corner_uvs: (!uvs.is_empty()).then_some(uvs),
            corner_normals: (!normals.is_empty()).then_some(normals),
            corner_colors: None,
            // Indices into the model's own material list for now; made the
            // scene's once the model is known.
            face_materials: (!materials.is_empty()).then_some(materials),
            smoothing_groups: None,
            cad_source: None,
        });
        mesh_of.entry(id).or_insert(scene.meshes.len() - 1);
    }

    // Models, placed, their parents found afterwards: a parent may come
    // after its child.
    let mut lights_assumed = false;
    // The meshes that some model wears; and those that several do, as the file
    // has them, for one that wears its own another way.
    let mut taken = vec![false; scene.meshes.len()];
    let mut pristine: AHashMap<usize, ImportMesh> = AHashMap::new();
    let mut worn: AHashMap<Wear, usize> = AHashMap::new();
    let mut node_of: AHashMap<i64, usize> = AHashMap::new();
    for model in objects.children_named("Model") {
        let Some(id) = id_of(model) else { continue };
        let order = model.property_f64("RotationOrder").unwrap_or(0.0) as i64;
        let rotation = euler(model.property_vec3("PreRotation").unwrap_or(Vec3::ZERO), 0)
            * euler(
                model.property_vec3("Lcl Rotation").unwrap_or(Vec3::ZERO),
                order,
            )
            * euler(model.property_vec3("PostRotation").unwrap_or(Vec3::ZERO), 0).inverse();
        let mut node = ImportNode::new(clean_name(
            model.value(1).and_then(Value::as_str).unwrap_or("Model"),
        ));
        node.transform = ImportTransform {
            translation: model.property_vec3("Lcl Translation").unwrap_or(Vec3::ZERO),
            rotation,
            scale: model.property_vec3("Lcl Scaling").unwrap_or(Vec3::ONE),
        };
        // The mesh it wears, with the model's materials in its order.
        let below = || web.down(id).filter(|l| l.2.is_none());
        let geometry = below().find_map(|l| Some((l.0, *mesh_of.get(&l.0)?)));
        if let Some((geometry, first)) = geometry {
            let materials = web.down(id).filter_map(|l| material_of.get(&l.0));
            let own: Vec<usize> = materials.copied().collect();
            let offset = Mat4::from_scale_rotation_translation(
                model.property_vec3("GeometricScaling").unwrap_or(Vec3::ONE),
                euler(
                    model
                        .property_vec3("GeometricRotation")
                        .unwrap_or(Vec3::ZERO),
                    0,
                ),
                model
                    .property_vec3("GeometricTranslation")
                    .unwrap_or(Vec3::ZERO),
            );
            // One mesh for all that wear it alike, a row of chairs; a copy
            // for one with other materials or its points moved.
            let wear: Wear = (first, own, offset.to_cols_array().map(f32::to_bits));
            let mesh = match worn.get(&wear) {
                Some(mesh) => *mesh,
                None => {
                    let mesh = if std::mem::replace(&mut taken[first], true) {
                        let file = pristine.get(&first).unwrap_or(&scene.meshes[first]);
                        let copy = file.clone();
                        scene.meshes.push(copy);
                        scene.meshes.len() - 1
                    } else {
                        if web.up(geometry).nth(1).is_some() {
                            pristine.insert(first, scene.meshes[first].clone());
                        }
                        first
                    };
                    dress(&mut scene.meshes[mesh], &wear.1, offset);
                    worn.insert(wear, mesh);
                    mesh
                }
            };
            node.data = ImportNodeData::Mesh(mesh);
        } else if let Some(attribute) = below()
            .filter_map(|l| web.record(l.0))
            .find(|o| o.name == "NodeAttribute")
        {
            // A camera or a light: FBX's look along +X and shine along -Y
            // in their own space, where the IR's, as glTF's, face -Z. Turned
            // here, after the model's own rotation, so the rest is the same
            // placement every format arrives with.
            let name = node.name.clone();
            match attribute.value(2).and_then(Value::as_str) {
                Some("Camera") => {
                    scene.cameras.push(camera_of(attribute, name));
                    node.data = ImportNodeData::Camera(scene.cameras.len() - 1);
                    node.transform.rotation *= Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2);
                }
                Some("Light") => {
                    if let Some(light) = light_of(attribute, name) {
                        scene.lights.push(light);
                        node.data = ImportNodeData::Light(scene.lights.len() - 1);
                        node.transform.rotation *=
                            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                        lights_assumed = true;
                    }
                }
                _ => {}
            }
        }
        scene.nodes.push(node);
        node_of.entry(id).or_insert(scene.nodes.len() - 1);
    }
    for (id, node) in &node_of {
        scene.nodes[*node].parent = web.up(*id).find_map(|l| node_of.get(&l.1).copied());
    }
    read_skins(objects, &web, &node_of, &mesh_of, &mut scene);
    read_takes(objects, &web, &node_of, &mut scene);
    read_blend_shapes(objects, &web, &node_of, &mesh_of, &mut scene);
    scene.lay_pictures(&lies);
    scene.cut_out_cards();
    if lights_assumed {
        scene.source.notes.push(LossyNote::Unsupported {
            what: "FBX lights have no physical unit: an intensity of 100 was taken as \
                   100 candela (a bright bulb), and a directional one's as 1000 lux"
                .into(),
        });
    }
    Ok(scene)
}

/// FBX's clock: ticks a second.
const TICKS: f64 = 46_186_158_000.0;

/// A matrix of sixteen numbers, as FBX writes them: column by column.
fn matrix(node: &Node, name: &str) -> Option<Mat4> {
    let v = node.child(name)?.value(0)?.floats();
    (v.len() == 16).then(|| {
        let a: [f32; 16] = std::array::from_fn(|i| v[i] as f32);
        Mat4::from_cols_array(&a)
    })
}

/// A node's placement in the file's space: its parents' and its own.
fn file_world(scene: &ImportScene, node: usize) -> Mat4 {
    let mut out = Mat4::IDENTITY;
    let mut at = Some(node);
    for _ in 0..=scene.nodes.len() {
        let Some(n) = at.and_then(|i| scene.nodes.get(i)) else {
            break;
        };
        let t = &n.transform;
        out = Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation) * out;
        at = n.parent;
    }
    out
}

/// Every `Skin` deformer as the IR's skin of the models that wear its
/// geometry, and its clusters' weights as their meshes' vertex skins.
fn read_skins(
    objects: &Node,
    web: &Web<'_>,
    node_of: &AHashMap<i64, usize>,
    mesh_of: &AHashMap<i64, usize>,
    scene: &mut ImportScene,
) {
    let deformer = |kind: &'static str| {
        objects
            .children_named("Deformer")
            .filter(move |d| d.value(2).and_then(Value::as_str) == Some(kind))
    };
    let clusters: Vec<&Node> = deformer("Cluster").collect();
    for skin in deformer("Skin") {
        let Some(skin_id) = id_of(skin) else { continue };
        // The geometry it deforms, and the models wearing it.
        let geometry = web.up(skin_id).find(|l| mesh_of.contains_key(&l.1));
        let Some(geometry) = geometry.map(|l| l.1) else {
            continue;
        };
        let wearers: Vec<usize> = web
            .up(geometry)
            .filter_map(|l| node_of.get(&l.1).copied())
            .collect();
        // Where the mesh is, in the file's space, as its models place it.
        // A cluster's own `Transform` is meant to say so, but what writers
        // put there differs — Mixamo writes the bone's bind undone instead —
        // and the models do not lie.
        let mesh_world = wearers
            .first()
            .map(|n| file_world(scene, *n))
            .unwrap_or(Mat4::IDENTITY);
        // Its clusters, each with the bone that moves it.
        let mut joints = Vec::new();
        let mut binds = Vec::new();
        let mut weights: Vec<(Vec<i64>, Vec<f64>)> = Vec::new();
        for cluster in &clusters {
            let Some(cluster_id) = id_of(cluster) else {
                continue;
            };
            if !web.up(cluster_id).any(|l| l.1 == skin_id) {
                continue;
            }
            let bone = web
                .down(cluster_id)
                .find_map(|l| node_of.get(&l.0).copied());
            let Some(bone) = bone else {
                continue;
            };
            joints.push(bone);
            // From the mesh to the bone, at the bind: the bone's placement
            // then (`TransformLink`, which every writer agrees on) undone
            // after the mesh's.
            binds.push(matrix(cluster, "TransformLink").map(|link| link.inverse() * mesh_world));
            weights.push((
                cluster
                    .child("Indexes")
                    .and_then(|v| v.value(0))
                    .map(Value::ints)
                    .unwrap_or_default(),
                cluster
                    .child("Weights")
                    .and_then(|v| v.value(0))
                    .map(Value::floats)
                    .unwrap_or_default(),
            ));
        }
        if joints.is_empty() || joints.len() > usize::from(u16::MAX) {
            continue;
        }
        // One skeleton, one skin: Mixamo binds a body and its joints as two
        // meshes to one set of bones, and a bone can belong to one armature.
        // A skin that shares a bone with one read before joins it, its
        // clusters renumbered into the first's joints.
        let s = match scene
            .skins
            .iter()
            .position(|k| k.joints.iter().any(|j| joints.contains(j)))
        {
            Some(s) => {
                let first = &mut scene.skins[s];
                let mut renumbered = Vec::with_capacity(joints.len());
                for (j, bind) in joints.iter().zip(&binds) {
                    let at = match first.joints.iter().position(|k| k == j) {
                        Some(at) => at,
                        None => {
                            first.joints.push(*j);
                            match (&mut first.inverse_bind, bind) {
                                (Some(list), Some(m)) => list.push(*m),
                                _ => first.inverse_bind = None,
                            }
                            first.joints.len() - 1
                        }
                    };
                    renumbered.push(at);
                }
                // The weights now count the first skin's joints.
                weights = renumbered.iter().zip(weights).fold(
                    vec![(Vec::new(), Vec::new()); scene.skins[s].joints.len()],
                    |mut out, (at, (i, w))| {
                        out[*at].0.extend(i);
                        out[*at].1.extend(w);
                        out
                    },
                );
                s
            }
            None => {
                // Named as Blender names it, not after the deformer: a skin
                // is called after its mesh, and the mesh keeps that name.
                scene.skins.push(crate::ir::ImportSkin {
                    name: "Armature".into(),
                    joints,
                    inverse_bind: binds.into_iter().collect(),
                });
                weights.resize(
                    scene.skins.last().map_or(0, |k| k.joints.len()),
                    (Vec::new(), Vec::new()),
                );
                scene.skins.len() - 1
            }
        };
        for node in wearers {
            let ImportNodeData::Mesh(m) = scene.nodes[node].data else {
                continue;
            };
            scene.nodes[node].skin = Some(s);
            let count = scene.meshes[m].positions.len();
            let mut each: Vec<Vec<(u16, f32)>> = vec![Vec::new(); count];
            for (k, (indexes, ws)) in weights.iter().enumerate() {
                for (i, w) in indexes.iter().zip(ws) {
                    if let Some(slot) = usize::try_from(*i).ok().and_then(|i| each.get_mut(i)) {
                        if *w > 0.0 {
                            slot.push((k as u16, *w as f32));
                        }
                    }
                }
            }
            // The four that move it most, summing to one.
            let mut vertex = crate::ir::VertexSkin::default();
            for mut slot in each {
                slot.sort_by(|a, b| b.1.total_cmp(&a.1));
                slot.truncate(4);
                let total: f32 = slot.iter().map(|(_, w)| w).sum();
                let mut j = [0u16; 4];
                let mut w = [0.0f32; 4];
                for (i, (joint, weight)) in slot.iter().enumerate() {
                    j[i] = *joint;
                    w[i] = if total > 0.0 { weight / total } else { 0.0 };
                }
                vertex.joints.push(j);
                vertex.weights.push(w);
            }
            if scene.vertex_skins.len() <= m {
                scene.vertex_skins.resize(m + 1, None);
            }
            scene.vertex_skins[m] = Some(vertex);
        }
    }
    // The bones no vertex follows — a finger's tip, an eye, the top of the
    // head — are still bones: their parent's bind carried down by their own
    // placement. Left out, each became an empty hung from a joint.
    let is_limb = |id: i64| {
        web.record(id).is_some_and(|m| {
            m.name == "Model" && m.value(2).and_then(Value::as_str) == Some("LimbNode")
        })
    };
    let limbs = node_of.iter().filter(|(id, _)| is_limb(**id));
    let mut limbs: Vec<usize> = limbs.map(|(_, n)| *n).collect();
    limbs.sort_unstable();
    let local = |n: &ImportNode| {
        Mat4::from_scale_rotation_translation(
            n.transform.scale,
            n.transform.rotation,
            n.transform.translation,
        )
    };
    for skin in &mut scene.skins {
        loop {
            let mut grew = false;
            for &limb in &limbs {
                if skin.joints.contains(&limb) {
                    continue;
                }
                let Some(parent) = scene.nodes[limb].parent else {
                    continue;
                };
                let Some(k) = skin.joints.iter().position(|j| *j == parent) else {
                    continue;
                };
                skin.joints.push(limb);
                if let Some(list) = &mut skin.inverse_bind {
                    // From the mesh to the child: its parent's, then its own
                    // placement undone.
                    let bind = local(&scene.nodes[limb]).inverse() * list[k];
                    list.push(bind);
                }
                grew = true;
            }
            if !grew {
                break;
            }
        }
    }
}

/// One curve: its keys in seconds and its values.
struct Curve {
    times: Vec<f64>,
    values: Vec<f64>,
}

impl Curve {
    /// The value at `t`, straight between keys and held past either end.
    fn at(&self, t: f64) -> Option<f64> {
        let n = self.times.len().min(self.values.len());
        if n == 0 {
            return None;
        }
        let i = self.times[..n].partition_point(|k| *k <= t);
        Some(match i {
            0 => self.values[0],
            i if i >= n => self.values[n - 1],
            i => {
                let (t0, t1) = (self.times[i - 1], self.times[i]);
                let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
                self.values[i - 1] + (self.values[i] - self.values[i - 1]) * f
            }
        })
    }
}

/// One blend-shape channel as read: the weight range each of its targets
/// covers, its percent, its keys, and the curve node keying it.
type ShapeChannel = (Vec<(f32, f32)>, f32, Option<Curve>, Option<i64>);

/// Every `BlendShape` deformer as its mesh's morph targets: each channel a
/// target — or, with in-between shapes (`FullWeights`), a run of them, one
/// from each shape to the next, turned up over its stretch of the channel's
/// percent — its `DeformPercent` the models' weight, and its keys a morph
/// channel in the take they are keyed in.
fn read_blend_shapes(
    objects: &Node,
    web: &Web<'_>,
    node_of: &AHashMap<i64, usize>,
    mesh_of: &AHashMap<i64, usize>,
    scene: &mut ImportScene,
) {
    let children = |id: i64, kind: &'static str| -> Vec<&Node> {
        web.down(id)
            .filter_map(|l| web.record(l.0))
            .filter(|n| n.value(2).and_then(Value::as_str) == Some(kind))
            .collect()
    };
    for deformer in objects
        .children_named("Deformer")
        .filter(|d| d.value(2).and_then(Value::as_str) == Some("BlendShape"))
    {
        let Some(deformer_id) = id_of(deformer) else {
            continue;
        };
        let geometry = web.up(deformer_id).find(|l| mesh_of.contains_key(&l.1));
        let Some(geometry) = geometry.map(|l| l.1) else {
            continue;
        };
        let mesh = mesh_of[&geometry];
        let count = scene.meshes[mesh].positions.len();
        let wearers: Vec<usize> = web
            .up(geometry)
            .filter_map(|l| node_of.get(&l.1).copied())
            .collect();
        let mut targets: Vec<(String, Vec<Vec3>)> = Vec::new();
        // Per channel: its weight ranges, its percent and its keys.
        let mut channels: Vec<ShapeChannel> = Vec::new();
        for channel in children(deformer_id, "BlendShapeChannel") {
            let Some(channel_id) = id_of(channel) else {
                continue;
            };
            let name = clean_name(channel.value(1).and_then(Value::as_str).unwrap_or("Shape"));
            let shapes = children(channel_id, "Shape");
            if shapes.is_empty() {
                continue;
            }
            let full_weights: Vec<f64> = channel
                .child("FullWeights")
                .and_then(|v| v.value(0))
                .map(Value::floats)
                .unwrap_or_default();
            // Each shape, its offsets spread to every point, at its weight.
            let mut stops: Vec<(f32, Vec<Vec3>)> = shapes
                .iter()
                .enumerate()
                .map(|(k, shape)| {
                    let indexes = shape
                        .child("Indexes")
                        .and_then(|v| v.value(0))
                        .map(Value::ints)
                        .unwrap_or_default();
                    let offsets = shape
                        .child("Vertices")
                        .and_then(|v| v.value(0))
                        .map(Value::floats)
                        .unwrap_or_default();
                    let mut full = vec![Vec3::ZERO; count];
                    for (i, o) in indexes.iter().zip(offsets.as_chunks::<3>().0) {
                        if let Some(slot) = full.get_mut(*i as usize) {
                            *slot = Vec3::new(o[0] as f32, o[1] as f32, o[2] as f32);
                        }
                    }
                    let weight = full_weights.get(k).map_or(1.0, |w| (*w / 100.0) as f32);
                    (weight, full)
                })
                .collect();
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut ranges = Vec::new();
            let (mut low, mut before) = (0.0f32, vec![Vec3::ZERO; count]);
            for (k, (w, at)) in stops.iter().enumerate() {
                let step: Vec<Vec3> = at.iter().zip(&before).map(|(a, b)| *a - *b).collect();
                let key = if k + 1 == stops.len() {
                    name.clone()
                } else {
                    format!("{name}_inbetween{}", k + 1)
                };
                targets.push((key, step));
                ranges.push((low, *w));
                low = *w;
                before = at.clone();
            }
            let percent = channel.property_f64("DeformPercent").unwrap_or(0.0) as f32;
            // Its keys: a curve node on its DeformPercent, and the curve
            // under it — and the take that node's layer is in.
            let keyed = web
                .down(channel_id)
                .filter(|l| l.2.as_deref() == Some("DeformPercent"))
                .find_map(|l| {
                    let node = web.record(l.0)?;
                    (node.name == "AnimationCurveNode").then_some((l.0, node))
                });
            let curve = keyed.and_then(|(node_id, _)| {
                web.down(node_id)
                    .filter_map(|l| web.record(l.0))
                    .find(|n| n.name == "AnimationCurve")
                    .and_then(|c| {
                        let times: Vec<f64> = c
                            .child("KeyTime")
                            .and_then(|v| v.value(0))
                            .map(Value::ints)
                            .unwrap_or_default()
                            .iter()
                            .map(|t| *t as f64 / TICKS)
                            .collect();
                        let values = c
                            .child("KeyValueFloat")
                            .and_then(|v| v.value(0))
                            .map(Value::floats)
                            .unwrap_or_default();
                        (!times.is_empty() && !values.is_empty()).then_some(Curve { times, values })
                    })
            });
            channels.push((ranges, percent, curve, keyed.map(|(id, _)| id)));
        }
        if targets.is_empty() {
            continue;
        }
        // A channel's percent as its targets' weights.
        let spread = |ranges: &[(f32, f32)], percent: f32, out: &mut Vec<f32>| {
            let w = percent / 100.0;
            if ranges.len() == 1 {
                out.push(w);
            } else {
                for (low, high) in ranges {
                    out.push(((w - low) / (high - low).max(1e-6)).clamp(0.0, 1.0));
                }
            }
        };
        let mut rest = Vec::new();
        for (ranges, percent, _, _) in &channels {
            spread(ranges, *percent, &mut rest);
        }
        if scene.vertex_morphs.len() < scene.meshes.len() {
            scene.vertex_morphs.resize(scene.meshes.len(), Vec::new());
        }
        // On its mesh and on every copy of it, for one that wears its own
        // materials.
        for node in &wearers {
            if let ImportNodeData::Mesh(m) = scene.nodes[*node].data {
                if m != mesh {
                    scene.vertex_morphs[m] = targets.clone();
                }
            }
        }
        scene.vertex_morphs[mesh] = targets;
        for node in &wearers {
            if scene.node_weights.len() <= *node {
                scene.node_weights.resize(node + 1, Vec::new());
            }
            scene.node_weights[*node] = rest.clone();
        }
        // The keys, from the take's start: what any channel is keyed at.
        if channels.iter().all(|c| c.2.is_none()) {
            continue;
        }
        let mut times: Vec<f64> = channels
            .iter()
            .filter_map(|c| c.2.as_ref())
            .flat_map(|c| c.times.iter().copied())
            .collect();
        times.sort_by(f64::total_cmp);
        times.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
        // The take: the stack above the keyed node's layer, and its start.
        let stack = channels
            .iter()
            .find_map(|c| c.3)
            .and_then(|node| web.up(node).next().map(|l| l.1))
            .and_then(|layer| web.up(layer).next().map(|l| l.1))
            .and_then(|stack| web.record(stack));
        let first = times.first().copied().unwrap_or(0.0);
        let start = stack
            .and_then(|s| s.property_f64("LocalStart"))
            .map(|t| t / TICKS)
            .filter(|t| *t <= first)
            .unwrap_or(first);
        let name = stack
            .and_then(|s| s.value(1).and_then(Value::as_str))
            .map(clean_name)
            .unwrap_or_else(|| "Take".into());
        let mut values = Vec::with_capacity(times.len() * rest.len());
        for t in &times {
            for (ranges, percent, curve, _) in &channels {
                let p = curve
                    .as_ref()
                    .and_then(|c| c.at(*t))
                    .map_or(*percent, |v| v as f32);
                spread(ranges, p, &mut values);
            }
        }
        for node in wearers {
            scene.morph_channels.push(crate::ir::ImportMorphChannel {
                animation: name.clone(),
                node,
                interpolation: crate::ir::ChannelInterpolation::Linear,
                times: times.iter().map(|t| (t - start) as f32).collect(),
                values: values.clone(),
            });
        }
    }
}

/// Every `AnimationStack` — a take — as a clip of the IR: each model's
/// moving parts as channels, keyed where any of its curves is keyed.
fn read_takes(
    objects: &Node,
    web: &Web<'_>,
    node_of: &AHashMap<i64, usize>,
    scene: &mut ImportScene,
) {
    use crate::ir::{ChannelInterpolation, ChannelValues, ImportAnimation, ImportChannel};
    for stack in objects.children_named("AnimationStack") {
        let Some(stack_id) = id_of(stack) else {
            continue;
        };
        let layers: Vec<i64> = web
            .down(stack_id)
            .filter(|l| web.record(l.0).is_some_and(|o| o.name == "AnimationLayer"))
            .map(|l| l.0)
            .collect();
        // Model id, then what it animates and its three curves.
        let mut moving: Vec<(i64, &str, [Option<Curve>; 3], Vec3)> = Vec::new();
        for link in web.links.iter().filter(|l| layers.contains(&l.1)) {
            let node = web.record(link.0);
            let Some(node) = node.filter(|o| o.name == "AnimationCurveNode") else {
                continue;
            };
            let Some((model, part)) = web.up(link.0).find_map(|l| {
                let part = l.2.as_deref()?;
                matches!(part, "Lcl Translation" | "Lcl Rotation" | "Lcl Scaling")
                    .then_some((l.1, part))
            }) else {
                continue;
            };
            let defaults = Vec3::new(
                node.property_f64("d|X").unwrap_or(0.0) as f32,
                node.property_f64("d|Y").unwrap_or(0.0) as f32,
                node.property_f64("d|Z").unwrap_or(0.0) as f32,
            );
            let mut curves: [Option<Curve>; 3] = [None, None, None];
            for l in web.down(link.0) {
                let axis = match l.2.as_deref() {
                    Some("d|X") => 0,
                    Some("d|Y") => 1,
                    Some("d|Z") => 2,
                    _ => continue,
                };
                let curve = web.record(l.0);
                let Some(curve) = curve.filter(|o| o.name == "AnimationCurve") else {
                    continue;
                };
                let times: Vec<f64> = curve
                    .child("KeyTime")
                    .and_then(|v| v.value(0))
                    .map(Value::ints)
                    .unwrap_or_default()
                    .iter()
                    .map(|t| *t as f64 / TICKS)
                    .collect();
                let values = curve
                    .child("KeyValueFloat")
                    .and_then(|v| v.value(0))
                    .map(Value::floats)
                    .unwrap_or_default();
                if !times.is_empty() && !values.is_empty() {
                    curves[axis] = Some(Curve { times, values });
                }
            }
            if curves.iter().any(Option::is_some) {
                moving.push((model, part, curves, defaults));
            }
        }
        if moving.is_empty() {
            continue;
        }
        // From the take's start, or its first key.
        let first = moving
            .iter()
            .flat_map(|(_, _, c, _)| c.iter().flatten())
            .filter_map(|c| c.times.first().copied())
            .fold(f64::INFINITY, f64::min);
        let start = stack
            .property_f64("LocalStart")
            .map(|t| t / TICKS)
            .filter(|t| *t <= first)
            .unwrap_or(first);
        let mut clip = ImportAnimation {
            name: clean_name(stack.value(1).and_then(Value::as_str).unwrap_or("Take")),
            channels: Vec::new(),
        };
        moving.sort_by_key(|m| m.0);
        for parts in moving.chunk_by(|a, b| a.0 == b.0) {
            let model_id = parts[0].0;
            let model = web.record(model_id).filter(|m| m.name == "Model");
            let (Some(node), Some(model)) = (node_of.get(&model_id).copied(), model) else {
                continue;
            };
            let mut times: Vec<f64> = parts
                .iter()
                .flat_map(|(_, _, c, _)| c.iter().flatten())
                .flat_map(|c| c.times.iter().copied())
                .collect();
            times.sort_by(f64::total_cmp);
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
            let order = model.property_f64("RotationOrder").unwrap_or(0.0) as i64;
            let pre = euler(model.property_vec3("PreRotation").unwrap_or(Vec3::ZERO), 0);
            let post = euler(model.property_vec3("PostRotation").unwrap_or(Vec3::ZERO), 0);
            // A camera or light was turned to face the IR's way; its
            // keys are turned the same.
            let turn = match scene.nodes[node].data {
                ImportNodeData::Camera(_) => Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
                ImportNodeData::Light(_) => Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                _ => Quat::IDENTITY,
            };
            let seconds: Vec<f32> = times.iter().map(|t| (t - start) as f32).collect();
            for (_, part, curves, defaults) in parts {
                let value = |t: f64, still: Vec3| {
                    Vec3::new(
                        curves[0].as_ref().and_then(|c| c.at(t)).map_or(
                            if curves[0].is_none() {
                                still.x
                            } else {
                                defaults.x
                            },
                            |v| v as f32,
                        ),
                        curves[1].as_ref().and_then(|c| c.at(t)).map_or(
                            if curves[1].is_none() {
                                still.y
                            } else {
                                defaults.y
                            },
                            |v| v as f32,
                        ),
                        curves[2].as_ref().and_then(|c| c.at(t)).map_or(
                            if curves[2].is_none() {
                                still.z
                            } else {
                                defaults.z
                            },
                            |v| v as f32,
                        ),
                    )
                };
                let values = match *part {
                    "Lcl Translation" => {
                        let still = model.property_vec3("Lcl Translation").unwrap_or(*defaults);
                        ChannelValues::Translation(times.iter().map(|t| value(*t, still)).collect())
                    }
                    "Lcl Rotation" => {
                        let still = model.property_vec3("Lcl Rotation").unwrap_or(*defaults);
                        ChannelValues::Rotation(
                            times
                                .iter()
                                .map(|t| {
                                    pre * euler(value(*t, still), order) * post.inverse() * turn
                                })
                                .collect(),
                        )
                    }
                    _ => {
                        let still = model.property_vec3("Lcl Scaling").unwrap_or(Vec3::ONE);
                        ChannelValues::Scale(times.iter().map(|t| value(*t, still)).collect())
                    }
                };
                clip.channels.push(ImportChannel {
                    node,
                    interpolation: ChannelInterpolation::Linear,
                    times: seconds.clone(),
                    values,
                });
            }
        }
        if !clip.channels.is_empty() {
            scene.animations.push(clip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quad and a triangle, Y up, in metres (100 cm a unit), one model
    /// under another with a material each face: what a small export looks
    /// like in ASCII.
    const ASCII: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	Creator: "Test"
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",100
	}
}
Objects:  {
	Geometry: 100, "Geometry::Shape", "Mesh" {
		Vertices: *15 {
			a: 0,0,0,1,0,0,1,1,0,0,1,0,0.5,2,0
		}
		PolygonVertexIndex: *7 {
			a: 0,1,2,-4,3,2,-5
		}
		LayerElementNormal: 0 {
			MappingInformationType: "ByVertice"
			ReferenceInformationType: "Direct"
			Normals: *15 {
				a: 0,0,1,0,0,1,0,0,1,0,0,1,0,0,1
			}
		}
		LayerElementUV: 0 {
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "IndexToDirect"
			UV: *4 {
				a: 0,0,1,1
			}
			UVIndex: *7 {
				a: 0,1,1,0,0,1,1
			}
		}
		LayerElementMaterial: 0 {
			MappingInformationType: "ByPolygon"
			ReferenceInformationType: "IndexToDirect"
			Materials: *2 {
				a: 1,0
			}
		}
	}
	Model: 200, "Model::Root", "Null" {
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",1,2,3
		}
	}
	Model: 300, "Model::Shape", "Mesh" {
		Properties70:  {
			P: "Lcl Rotation", "Lcl Rotation", "", "A",0,0,90
			P: "Lcl Scaling", "Lcl Scaling", "", "A",2,2,2
		}
	}
	Material: 400, "Material::Red", "" {
		Properties70:  {
			P: "DiffuseColor", "Color", "", "A",1,0,0
		}
	}
	Material: 500, "Material::Blue", "" {
		Properties70:  {
			P: "DiffuseColor", "Color", "", "A",0,0,1
			P: "ShininessExponent", "Number", "", "A",100
		}
	}
	AnimationStack: 600, "AnimStack::Take", "" {
	}
}
Connections:  {
	C: "OO",300,200
	C: "OO",200,0
	C: "OO",100,300
	C: "OO",400,300
	C: "OO",500,300
}
"#;

    fn none(_: &str) -> Option<Vec<u8>> {
        None
    }

    #[test]
    fn an_ascii_file_comes_through_with_its_hierarchy_and_materials() {
        let scene = parse_fbx(ASCII.as_bytes(), &none).expect("reads");
        assert_eq!(scene.source.generator.as_deref(), Some("Test"));
        assert_eq!(scene.source.axis.up, UpAxis::YUp);
        assert!(
            (scene.source.unit_scale - 1.0).abs() < 1e-6,
            "100 cm a unit"
        );
        let mesh = &scene.meshes[0];
        assert_eq!(mesh.faces, vec![vec![0, 1, 2, 3], vec![3, 2, 4]]);
        assert_eq!(mesh.corner_normals.as_ref().map(Vec::len), Some(7));
        assert_eq!(
            mesh.corner_uvs.as_ref().map(|u| u[1]),
            Some(Vec2::new(1.0, 1.0))
        );
        // The model's materials in its order: Red then Blue, so the quad's
        // index one is Blue.
        assert_eq!(scene.materials[0].name, "Red");
        assert_eq!(mesh.face_materials, Some(vec![1, 0]));
        assert!(scene.materials[1].roughness < 0.01);
        // Shape under Root, turned and scaled.
        assert_eq!(scene.nodes.len(), 2);
        assert_eq!(scene.nodes[0].name, "Root");
        assert_eq!(
            scene.nodes[0].transform.translation,
            Vec3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(scene.nodes[1].parent, Some(0));
        assert_eq!(scene.nodes[1].data, ImportNodeData::Mesh(0));
        let turned = scene.nodes[1].transform.rotation * Vec3::X;
        assert!((turned - Vec3::Y).length() < 1e-5, "{turned}");
        assert_eq!(scene.nodes[1].transform.scale, Vec3::splat(2.0));
        assert!(scene.animations.is_empty(), "an empty take is no clip");
    }

    /// A square, four models that wear it, two materials and a picture: what
    /// each test needs said beside them, it gives. `by` is whose file it is.
    fn furnished(by: &str, material: &str, texture: &str, links: &str) -> ImportScene {
        let model = |id: u32, own: &str| {
            format!(
                "\tModel: {id}, \"Model::Chair{id}\", \"Mesh\" {{\n\t\tProperties70: {{\n{own}\n\t\t}}\n\t}}\n"
            )
        };
        let text = format!(
            r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {{
	Creator: "{by}"
}}
GlobalSettings:  {{
	Properties70:  {{
		P: "UpAxis", "int", "Integer", "",2
		P: "UnitScaleFactor", "double", "Number", "",100
	}}
}}
Objects:  {{
	Geometry: 1, "Geometry::Seat", "Mesh" {{
		Vertices: *12 {{
			a: 0,0,0,1,0,0,1,1,0,0,1,0
		}}
		PolygonVertexIndex: *4 {{
			a: 0,1,2,-4
		}}
		LayerElementUV: 0 {{
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "Direct"
			UV: *8 {{
				a: 0,0,1,0,1,1,0,1
			}}
		}}
	}}
{}{}{}{}	Material: 20, "Material::Wood", "" {{
		Properties70:  {{
{material}
		}}
	}}
	Material: 21, "Material::Steel", "" {{
	}}
	Texture: 30, "Texture::grain", "" {{
		RelativeFilename: "grain.png"
{texture}
	}}
}}
Connections:  {{
	C: "OO",1,10
	C: "OO",1,11
	C: "OO",1,12
	C: "OO",1,13
	C: "OO",20,10
	C: "OO",20,11
	C: "OO",21,12
	C: "OO",20,13
{links}
}}
"#,
            model(10, ""),
            model(11, "\t\t\tP: \"Lcl Translation\", \"\", \"\", \"A\",5,0,0"),
            model(12, ""),
            model(
                13,
                "\t\t\tP: \"GeometricTranslation\", \"\", \"\", \"\",0,0,3"
            ),
        );
        let mut png = Vec::new();
        image::RgbaImage::from_raw(2, 1, vec![200, 50, 100, 255, 20, 250, 100, 255])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        parse_fbx(text.as_bytes(), &|n| {
            (n == "grain.png").then(|| png.clone())
        })
        .unwrap()
    }

    #[test]
    fn a_row_of_chairs_is_one_mesh() {
        let scene = furnished("Test", "", "", "");
        let mesh_of = |n: usize| match scene.nodes[n].data {
            ImportNodeData::Mesh(m) => m,
            _ => panic!("chair {n} wears nothing"),
        };
        assert_eq!(mesh_of(0), mesh_of(1), "two alike");
        // One in another material and one whose points are moved: their own.
        assert_eq!(scene.meshes.len(), 3);
        let worn = |n: usize| scene.meshes[mesh_of(n)].face_materials.clone();
        assert_eq!(worn(0), Some(vec![0]));
        assert_eq!(worn(2), Some(vec![1]));
        assert_eq!(worn(3), Some(vec![0]));
        let height = |n: usize| scene.meshes[mesh_of(n)].positions[0].z;
        assert_eq!((height(0), height(2), height(3)), (0.0, 0.0, 3.0));
    }

    #[test]
    fn a_picture_is_in_place_of_the_colour_it_is_connected_to() {
        let grey = "\t\t\tP: \"DiffuseColor\", \"Color\", \"\", \"A\",0.5,0.25,0.5";
        let link = "\tC: \"OP\",30,20, \"DiffuseColor\"";
        for (by, expected) in [
            ("FBX SDK/FBX Plugins version 2020.3", [1.0, 1.0, 1.0, 1.0]),
            // What Kreate writes there is what the picture is multiplied by.
            ("Kreate 1.0", [0.5, 0.25, 0.5, 1.0]),
        ] {
            let scene = furnished(by, grey, "", link);
            assert_eq!(scene.materials[0].base_color_texture, Some(0), "{by}");
            assert_eq!(scene.materials[0].base_color, expected, "{by}");
        }
        // And no picture, no less than the colour.
        let scene = furnished("Test", grey, "", "");
        assert_eq!(scene.materials[0].base_color, [0.5, 0.25, 0.5, 1.0]);
    }

    #[test]
    fn a_map_is_known_by_what_each_program_calls_it() {
        let blender = "Blender (stable FBX IO) - 4.2.0 - 5.12.5";
        for (by, property, kind) in [
            ("Test", "DiffuseColor", "colour"),
            ("Test", "Maya|baseColor", "colour"),
            ("Test", "Maya|TEX_color_map", "colour"),
            ("Test", "3dsMax|Parameters|base_color_map", "colour"),
            ("Test", "3dsMax|maps|texmap_diffuse", "colour"),
            ("Test", "NormalMap", "normal"),
            ("Test", "Bump", "normal"),
            ("Test", "Maya|normalCamera", "normal"),
            ("Test", "3dsMax|Parameters|bump_map", "normal"),
            ("Test", "EmissiveColor", "glow"),
            ("Test", "Maya|emissionColor", "glow"),
            ("Test", "Maya|specularRoughness", "rough"),
            ("Test", "3dsMax|Parameters|roughness_map", "rough"),
            ("Test", "ShininessExponent", "smooth"),
            (blender, "Shininess", "rough"),
            ("Test", "Maya|metalness", "metal"),
            ("Test", "ReflectionFactor", "nothing"),
            (blender, "ReflectionFactor", "metal"),
        ] {
            let link = format!("\tC: \"OP\",30,20, \"{property}\"");
            let scene = furnished(by, "", "", &link);
            let m = &scene.materials[0];
            let both = m.metallic_roughness_texture;
            let texel = both.map(|i| &scene.images[i].pixels[..4]);
            let found = match m {
                _ if m.base_color_texture.is_some() => "colour",
                _ if m.normal_texture.is_some() => "normal",
                _ if m.emissive_texture.is_some() => "glow",
                // Red is 200 at the first texel: in the green for a
                // roughness, turned about for a shine, in the blue for metal.
                _ if texel == Some(&[255, 200, 255, 255]) => "rough",
                _ if texel == Some(&[255, 55, 255, 255]) => "smooth",
                _ if texel == Some(&[255, 255, 200, 255]) => "metal",
                _ => "nothing",
            };
            assert_eq!(found, kind, "{property} of {by}: {m:?}");
            let glows = m.emissive == Vec3::ONE;
            assert_eq!(glows, kind == "glow", "{property}");
        }
    }

    #[test]
    fn a_picture_repeats_as_the_file_repeats_it() {
        let own = |texture: &str, link: &str| {
            let scene = furnished("Test", "", texture, link);
            let ImportNodeData::Mesh(m) = scene.nodes[0].data else {
                panic!("no mesh");
            };
            scene.meshes[m].corner_uvs.clone().unwrap()
        };
        let plain = "\tC: \"OP\",30,20, \"DiffuseColor\"";
        assert_eq!(own("", plain)[2], Vec2::ONE);
        let scaled = "\t\tProperties70:  {
\t\t\tP: \"Scaling\", \"Vector\", \"\", \"A\",4,2,1
\t\t\tP: \"Translation\", \"Vector\", \"\", \"A\",0.5,0,0
\t\t}";
        let uvs = own(scaled, plain);
        assert_eq!(uvs[0], Vec2::new(-2.0, 0.0));
        assert_eq!(uvs[2], Vec2::new(2.0, 2.0));
        // As an older file says it, and through a layered texture.
        let older =
            "\t\tModelUVScaling: 3,3\n\t}\n\tLayeredTexture: 31, \"LayeredTexture::l\", \"\" {";
        let layered = "\tC: \"OO\",30,31\n\tC: \"OP\",31,20, \"DiffuseColor\"";
        assert_eq!(own(older, layered)[2], Vec2::splat(3.0));
        // What nothing wears the picture on is left as it is.
        let scene = furnished("Test", "", scaled, plain);
        let steel = scene
            .meshes
            .iter()
            .find(|m| m.face_materials == Some(vec![1]));
        assert_eq!(steel.unwrap().corner_uvs.as_ref().unwrap()[2], Vec2::ONE);
    }

    #[test]
    fn how_solid_a_surface_is_is_read_from_what_each_program_fills_in() {
        for (said, solid) in [
            (&[][..], 1.0),
            (&[("TransparencyFactor", 0.25)], 0.75),
            (&[("Opacity", 0.4)], 0.4),
            (&[("TransparencyFactor", 0.25), ("Opacity", 0.75)], 0.75),
            // All of nothing: black is what lets through none of the light.
            (&[("TransparencyFactor", 1.0)], 1.0),
            (
                &[("TransparencyFactor", 1.0), ("TransparentColor", 0.0)],
                1.0,
            ),
            (
                &[("TransparencyFactor", 1.0), ("TransparentColor", 0.75)],
                0.25,
            ),
            // None of all, with and without a word on the whole.
            (
                &[("TransparencyFactor", 0.0), ("TransparentColor", 1.0)],
                1.0,
            ),
            (
                &[
                    ("TransparentColor", 1.0),
                    ("Opacity", 1.0),
                    ("TransparencyFactor", 0.0),
                ],
                1.0,
            ),
            (&[("TransparentColor", 1.0)], 1.0),
            (&[("Opacity", 0.0), ("TransparencyFactor", 1.0)], 0.0),
        ] {
            let lines: Vec<String> = said
                .iter()
                .map(|(name, v)| match *name {
                    "TransparentColor" => {
                        format!("\t\t\tP: \"{name}\", \"Color\", \"\", \"A\",{v},{v},{v}")
                    }
                    _ => format!("\t\t\tP: \"{name}\", \"Number\", \"\", \"A\",{v}"),
                })
                .collect();
            let scene = furnished("Test", &lines.join("\n"), "", "");
            let got = scene.materials[0].base_color[3];
            assert!((got - solid).abs() < 1e-6, "{said:?} is {got}, not {solid}");
        }
    }

    /// As Maya and 3ds Max say it of their own materials, which have words
    /// for it. In FBX's words the same glass is hardly there.
    #[test]
    fn glass_is_glass_where_its_program_has_a_word_for_it() {
        let read = |said: &[(&str, &[f64])]| {
            let lines = said.iter().map(|(name, v)| {
                let v: Vec<String> = v.iter().map(f64::to_string).collect();
                format!("\t\t\tP: \"{name}\", \"\", \"\", \"\",{}", v.join(","))
            });
            let lines: Vec<String> = lines.collect();
            furnished("Test", &lines.join("\n"), "", "").materials[0].clone()
        };
        let maya = read(&[
            ("Maya|baseColor", &[0.8, 0.8, 0.8]),
            ("Maya|transmission", &[1.0]),
            ("Maya|transmissionColor", &[0.25, 0.75, 0.5]),
            ("Maya|specularIOR", &[1.33]),
            ("Maya|emission", &[2.0]),
            ("Maya|emissionColor", &[1.0, 0.5, 0.25]),
            ("Maya|opacity", &[1.0, 1.0, 1.0]),
            ("Opacity", &[0.1]),
        ]);
        assert_eq!((maya.transmission, maya.ior), (1.0, 1.33));
        assert_eq!(maya.base_color, [0.25, 0.75, 0.5, 1.0], "of its glass");
        let glow = maya.emissive * maya.emissive_strength;
        assert!((glow - Vec3::new(2.0, 1.0, 0.5)).length() < 1e-6, "{glow}");

        // Half of it glass, and its colour between the two.
        let max = read(&[
            ("3dsMax|Parameters|base_color", &[1.0, 0.0, 0.0, 1.0]),
            ("3dsMax|Parameters|transparency", &[0.5]),
            ("3dsMax|Parameters|trans_color", &[0.0, 0.0, 1.0, 1.0]),
            ("3dsMax|Parameters|trans_ior", &[1.6]),
            ("TransparencyFactor", &[0.5]),
        ]);
        assert_eq!((max.transmission, max.ior), (0.5, 1.6));
        assert_eq!(max.base_color, [0.5, 0.0, 0.5, 1.0]);

        // A veil is there in part, and no glass at all.
        let veil = read(&[("Maya|transmission", &[0.0]), ("Maya|opacity", &[0.25; 3])]);
        assert_eq!((veil.transmission, veil.base_color[3]), (0.0, 0.25));
    }

    #[test]
    fn an_import_lands_in_the_document_z_up_and_in_metres() {
        // Y up in the file, so the root's (1, 2, 3) is (1, -3, 2) here; a
        // hundred centimetres a unit, so metres as written.
        let scene = parse_fbx(ASCII.as_bytes(), &none).expect("reads");
        let mut doc = kreate_scene::Document::new();
        let (made, _) = crate::build_into(&scene, &mut doc);
        assert_eq!(made.len(), 2);
        let root = doc
            .objects()
            .find(|(_, o)| o.name == "Root")
            .map(|(id, _)| id)
            .expect("the root");
        let at = doc.world_transform(root).translation;
        assert!(
            (at - kreate_math::DVec3::new(1.0, -3.0, 2.0)).length() < 1e-5,
            "{at}"
        );
        let shape = doc
            .objects()
            .find(|(_, o)| o.name == "Shape")
            .map(|(id, _)| id)
            .expect("the shape");
        assert_eq!(doc.object(shape).and_then(|o| o.parent), Some(root));
    }

    #[test]
    fn a_camera_and_a_light_arrive_facing_where_fbx_faced_them() {
        // FBX's camera looks along its +X and its light shines along -Y; at
        // rest, in a Y-up file, that is along +X and straight down.
        let text = ASCII.replace(
            "\tAnimationStack: 600",
            r#"	NodeAttribute: 700, "NodeAttribute::Cam", "Camera" {
		Properties70:  {
			P: "FocalLength", "Number", "", "A",50
			P: "FilmHeight", "Number", "", "A",0.945
		}
	}
	Model: 710, "Model::Cam", "Camera" {
	}
	NodeAttribute: 800, "NodeAttribute::Sun", "Light" {
		Properties70:  {
			P: "LightType", "enum", "", "",1
			P: "Intensity", "Number", "", "A",50
		}
	}
	Model: 810, "Model::Sun", "Light" {
	}
	AnimationStack: 600"#,
        )
        .replace(
            "\tC: \"OO\",500,300\n",
            "\tC: \"OO\",500,300\n\tC: \"OO\",700,710\n\tC: \"OO\",710,0\n\tC: \"OO\",800,810\n\tC: \"OO\",810,0\n",
        );
        let scene = parse_fbx(text.as_bytes(), &none).expect("reads");
        assert_eq!(scene.cameras.len(), 1);
        let fov = scene.cameras[0].fov_y.expect("perspective");
        // A 50 mm lens on a 24 mm film back: about 27 degrees.
        assert!(
            (fov.to_degrees() - 27.0).abs() < 1.0,
            "{}",
            fov.to_degrees()
        );
        assert_eq!(scene.lights.len(), 1);
        assert!(matches!(
            scene.lights[0].kind,
            crate::ir::ImportLightKind::Directional
        ));
        assert_eq!(scene.lights[0].intensity, 500.0);
        let mut doc = kreate_scene::Document::new();
        crate::build_into(&scene, &mut doc);
        let facing = |name: &str| {
            let (id, _) = doc.objects().find(|(_, o)| o.name == name).expect("there");
            doc.world_transform(id).matrix3 * kreate_math::DVec3::NEG_Z
        };
        let cam = facing("Cam");
        assert!(
            (cam - kreate_math::DVec3::X).length() < 1e-4,
            "the camera looks {cam}"
        );
        let sun = facing("Sun");
        assert!(
            (sun - kreate_math::DVec3::NEG_Z).length() < 1e-4,
            "the sun shines {sun}"
        );
    }

    /// Writes a record tree as binary FBX, as a writer of the given version
    /// would — arrays compressed or not.
    fn write_binary(nodes: &[Node], version: u32, compress: bool) -> Vec<u8> {
        fn value(out: &mut Vec<u8>, v: &Value, compress: bool) {
            match v {
                Value::Int(i) => {
                    out.push(b'L');
                    out.extend(i.to_le_bytes());
                }
                Value::Float(f) => {
                    out.push(b'D');
                    out.extend(f.to_le_bytes());
                }
                Value::Text(s) => {
                    out.push(b'S');
                    out.extend((s.len() as u32).to_le_bytes());
                    out.extend(s.as_bytes());
                }
                Value::Bytes(b) => {
                    out.push(b'R');
                    out.extend((b.len() as u32).to_le_bytes());
                    out.extend(b);
                }
                Value::Ints(v) => {
                    let raw: Vec<u8> = v.iter().flat_map(|i| (*i as i32).to_le_bytes()).collect();
                    array(out, b'i', v.len(), &raw, compress);
                }
                Value::Floats(v) => {
                    let raw: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
                    array(out, b'd', v.len(), &raw, compress);
                }
            }
        }
        fn array(out: &mut Vec<u8>, code: u8, count: usize, raw: &[u8], compress: bool) {
            out.push(code);
            out.extend((count as u32).to_le_bytes());
            let data = if compress {
                use std::io::Write;
                let mut e =
                    flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(raw).expect("compressed");
                e.finish().expect("compressed")
            } else {
                raw.to_vec()
            };
            out.extend((compress as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(data);
        }
        fn node(out: &mut Vec<u8>, n: &Node, wide: bool, compress: bool) {
            let word = if wide { 8 } else { 4 };
            let start = out.len();
            out.extend(vec![0u8; 3 * word]);
            out.push(n.name.len() as u8);
            out.extend(n.name.as_bytes());
            let values_start = out.len();
            for v in &n.values {
                value(out, v, compress);
            }
            let values_len = out.len() - values_start;
            if !n.children.is_empty() {
                for c in &n.children {
                    node(out, c, wide, compress);
                }
                out.extend(vec![0u8; 3 * word + 1]);
            }
            let end = out.len();
            let put = |out: &mut Vec<u8>, k: usize, v: usize| {
                if wide {
                    out[start + k * 8..start + k * 8 + 8]
                        .copy_from_slice(&(v as u64).to_le_bytes());
                } else {
                    out[start + k * 4..start + k * 4 + 4]
                        .copy_from_slice(&(v as u32).to_le_bytes());
                }
            };
            put(out, 0, end);
            put(out, 1, n.values.len());
            put(out, 2, values_len);
        }
        let wide = version >= 7500;
        let mut out = MAGIC.to_vec();
        out.extend([0x1a, 0x00]);
        out.extend(version.to_le_bytes());
        for n in nodes {
            node(&mut out, n, wide, compress);
        }
        out.extend(vec![0u8; if wide { 25 } else { 13 }]);
        out
    }

    /// Two bones, a strip skinned to them — the bottom to the root, the top
    /// to the tip — and a take that turns the tip a quarter about Z in a
    /// second. The clusters' `Transform` is Mixamo's: the bone's bind undone,
    /// not the mesh's placement.
    const SKINNED: &str = r#"; FBX 7.4.0 project file
GlobalSettings:  {
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",100
	}
}
Objects:  {
	Geometry: 100, "Geometry::Strip", "Mesh" {
		Vertices: *12 {
			a: 0,0,0,1,0,0,0,2,0,1,2,0
		}
		PolygonVertexIndex: *4 {
			a: 0,1,3,-3
		}
	}
	Model: 110, "Model::Body", "Mesh" {
	}
	Deformer: 120, "Deformer::Skin Body", "Skin" {
	}
	Deformer: 130, "SubDeformer::Cluster Root", "Cluster" {
		Indexes: *2 {
			a: 0,1
		}
		Weights: *2 {
			a: 1,1
		}
		Transform: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1
		}
		TransformLink: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1
		}
	}
	Deformer: 140, "SubDeformer::Cluster Tip", "Cluster" {
		Indexes: *2 {
			a: 2,3
		}
		Weights: *2 {
			a: 1,1
		}
		Transform: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,-1,0,1
		}
		TransformLink: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,1,0,1
		}
	}
	Model: 150, "Model::Root", "LimbNode" {
	}
	Model: 160, "Model::Tip", "LimbNode" {
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,1,0
		}
	}
	Model: 170, "Model::Tip_End", "LimbNode" {
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,1,0
		}
	}
	AnimationStack: 900, "AnimStack::Wave", "" {
	}
	AnimationLayer: 901, "AnimLayer::Base", "" {
	}
	AnimationCurveNode: 902, "AnimCurveNode::R", "" {
		Properties70:  {
			P: "d|X", "Number", "", "A",0
			P: "d|Y", "Number", "", "A",0
			P: "d|Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 903, "AnimCurve::", "" {
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,90
		}
	}
}
Connections:  {
	C: "OO",100,110
	C: "OO",110,0
	C: "OO",120,100
	C: "OO",130,120
	C: "OO",140,120
	C: "OO",150,130
	C: "OO",160,140
	C: "OO",150,0
	C: "OO",160,150
	C: "OO",170,160
	C: "OO",901,900
	C: "OO",902,901
	C: "OP",902,160,"Lcl Rotation"
	C: "OP",903,902,"d|Z"
}
"#;

    const SHAPED: &str = r#"; FBX 7.4.0 project file
GlobalSettings:  {
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",2
		P: "UnitScaleFactor", "double", "Number", "",100
	}
}
Objects:  {
	Geometry: 100, "Geometry::Face", "Mesh" {
		Vertices: *9 {
			a: 0,0,0,1,0,0,0,1,0
		}
		PolygonVertexIndex: *3 {
			a: 0,1,-3
		}
	}
	Model: 110, "Model::Face", "Mesh" {
	}
	Deformer: 120, "Deformer::Morphs", "BlendShape" {
	}
	Deformer: 130, "SubDeformer::Smile", "BlendShapeChannel" {
		DeformPercent: 25
		FullWeights: *2 {
			a: 50,100
		}
		Properties70:  {
			P: "DeformPercent", "Number", "", "A",25
		}
	}
	Geometry: 140, "Geometry::Smile_half", "Shape" {
		Indexes: *1 {
			a: 2
		}
		Vertices: *3 {
			a: 0,0,0.4
		}
	}
	Geometry: 150, "Geometry::Smile", "Shape" {
		Indexes: *1 {
			a: 2
		}
		Vertices: *3 {
			a: 0,0,0.5
		}
	}
	AnimationStack: 900, "AnimStack::Grin", "" {
	}
	AnimationLayer: 901, "AnimLayer::Base", "" {
	}
	AnimationCurveNode: 902, "AnimCurveNode::DeformPercent", "" {
	}
	AnimationCurve: 903, "AnimCurve::", "" {
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,75
		}
	}
}
Connections:  {
	C: "OO",100,110
	C: "OO",110,0
	C: "OO",120,100
	C: "OO",130,120
	C: "OO",140,130
	C: "OO",150,130
	C: "OO",901,900
	C: "OO",902,901
	C: "OP",902,130,"DeformPercent"
	C: "OP",903,902,"d|DeformPercent"
}
"#;

    #[test]
    fn blend_shapes_come_in_with_their_in_betweens_and_keys() {
        let scene = parse_fbx(SHAPED.as_bytes(), &none).expect("reads");
        let targets = &scene.vertex_morphs[0];
        let names: Vec<&str> = targets.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["Smile_inbetween1", "Smile"]);
        assert_eq!(targets[0].1[2], Vec3::new(0.0, 0.0, 0.4));
        assert!((targets[1].1[2].z - 0.1).abs() < 1e-6);
        // 25% is halfway to the in-between at 50%.
        let face = scene.nodes.iter().position(|n| n.name == "Face").unwrap();
        assert_eq!(scene.node_weights[face], vec![0.5, 0.0]);
        // Keyed from 0% to 75%: at the end, the in-between whole and half
        // the rest.
        let keyed = &scene.morph_channels[0];
        assert_eq!(keyed.times.len(), 2);
        assert_eq!(&keyed.values[2..], &[1.0, 0.5]);
        let mut doc = kreate_scene::Document::new();
        crate::build_into(&scene, &mut doc);
        assert!(doc.objects().any(|(_, o)| o.shape_keys.len() == 2));
    }

    #[test]
    fn a_skinned_take_plays_its_bones_and_moves_the_mesh_with_them() {
        use kreate_scene::document::ObjectData;
        use kreate_scene::modifier::EvalCtx;
        let scene = parse_fbx(SKINNED.as_bytes(), &none).expect("reads");
        assert_eq!(scene.skins.len(), 1);
        assert_eq!(scene.animations.len(), 1);
        assert_eq!(scene.animations[0].name, "Wave");
        let mut doc = kreate_scene::Document::new();
        crate::build_into(&scene, &mut doc);
        let (_, rig) = doc
            .objects()
            .find(|(_, o)| matches!(o.data, ObjectData::Armature(_)))
            .expect("a rig");
        let (_, armature) = doc
            .armature_of(
                doc.objects()
                    .find(|(_, o)| matches!(o.data, ObjectData::Armature(_)))
                    .map(|(id, _)| id)
                    .expect("rig"),
            )
            .expect("bones");
        // The tip's end, weighted by nothing, is a bone too, not an empty.
        assert_eq!(armature.bones.len(), 3, "root, tip and its end");
        assert!(rig.action.is_some(), "the take plays");
        assert!(
            !doc.objects()
                .any(|(_, o)| matches!(o.data, ObjectData::Empty)),
            "no joint left over as an empty"
        );
        let body = doc
            .objects()
            .find(|(_, o)| o.name == "Body")
            .map(|(id, _)| id)
            .expect("the body");
        let top = |doc: &mut kreate_scene::Document, frame: f64| -> Vec<kreate_math::DVec3> {
            doc.animate(frame);
            let mesh = kreate_scene::ModifierCache::new()
                .evaluated(doc, body, &EvalCtx::still())
                .expect("a mesh");
            let world = doc.world_transform(body);
            let mut out: Vec<_> = mesh
                .positions()
                .iter()
                .map(|p| world.transform_point3(p.as_dvec3()))
                .filter(|p| p.z > 0.5)
                .collect();
            // By height, then across: the order the expected points are in.
            out.sort_by(|a, b| {
                (a.z * 1e3)
                    .round()
                    .total_cmp(&(b.z * 1e3).round())
                    .then(a.x.total_cmp(&b.x))
            });
            out
        };
        // Z up here: the file's (x, y, z) is (x, -z, y).
        let start = doc.playback.start as f64;
        let near = |a: &[kreate_math::DVec3], b: &[[f64; 3]]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(p, q)| (*p - kreate_math::DVec3::from_array(*q)).length() < 1e-3)
        };
        let rest = top(&mut doc, start);
        assert!(near(&rest, &[[0.0, 0.0, 2.0], [1.0, 0.0, 2.0]]), "{rest:?}");
        // A second on, the top has swung a quarter about the tip, to its left.
        let end = start + doc.playback.fps;
        let swung = top(&mut doc, end);
        assert!(
            near(&swung, &[[-1.0, 0.0, 1.0], [-1.0, 0.0, 2.0]]),
            "{swung:?}"
        );
    }

    #[test]
    fn binary_files_old_and_new_compressed_or_not_read_as_the_ascii_does() {
        let tree = parse_ascii(ASCII).expect("parses");
        let from_ascii = parse_fbx(ASCII.as_bytes(), &none).expect("reads");
        for (version, compress) in [(7400, false), (7400, true), (7500, true)] {
            let bytes = write_binary(&tree, version, compress);
            assert_eq!(
                parse_tree(&bytes).expect("parses"),
                tree,
                "{version} {compress}"
            );
            let scene = parse_fbx(&bytes, &none).expect("reads");
            assert_eq!(scene.meshes[0].faces, from_ascii.meshes[0].faces);
            assert_eq!(scene.nodes.len(), 2);
        }
    }

    #[test]
    fn damage_is_an_error_not_a_hang_or_a_huge_allocation() {
        let tree = parse_ascii(ASCII).expect("parses");
        let bytes = write_binary(&tree, 7400, true);
        for cut in [30, 100, bytes.len() / 2] {
            let _ = parse_fbx(&bytes[..cut], &none);
        }
        // An array claiming four billion entries in a few bytes.
        let mut bad = MAGIC.to_vec();
        bad.extend([0x1a, 0x00]);
        bad.extend(7400u32.to_le_bytes());
        let mut record = vec![0u8; 12];
        record.push(1);
        record.push(b'X');
        record.push(b'd');
        record.extend(u32::MAX.to_le_bytes());
        record.extend(0u32.to_le_bytes());
        record.extend(8u32.to_le_bytes());
        record.extend([0u8; 8]);
        let end = (bad.len() + record.len()) as u32;
        record[0..4].copy_from_slice(&end.to_le_bytes());
        record[4..8].copy_from_slice(&1u32.to_le_bytes());
        bad.extend(record);
        assert!(parse_fbx(&bad, &none).is_err());
        assert!(matches!(parse_fbx(b"hello", &none), Err(FbxError::NotFbx)));
    }

    #[test]
    fn a_rotation_order_is_the_animated_turn_s_alone() {
        let scene = parse_fbx(
            br#"; FBX 7.4.0 project file
GlobalSettings:  {
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",2
		P: "UnitScaleFactor", "double", "Number", "",100
	}
}
Objects:  {
	Model: 150, "Model::Hip", "Null" {
		Properties70:  {
			P: "RotationOrder", "enum", "", "",5
			P: "PreRotation", "Vector3D", "Vector", "",90,0,90
		}
	}
}
Connections:  {
	C: "OO",150,0
}
"#,
            &|_| None,
        )
        .expect("reads");
        let hip = scene.nodes.iter().find(|n| n.name == "Hip").expect("there");
        // X first, then Z: the joint's own Y ends up pointing up.
        let y = hip.transform.rotation * Vec3::Y;
        assert!((y - Vec3::Z).length() < 1e-5, "{y}");
    }
}
