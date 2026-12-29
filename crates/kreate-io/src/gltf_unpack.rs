//! A compressed glTF, made a plain one before it is read.
//!
//! What is made for a web page or a game is mostly compressed: its numbers by
//! Draco or meshopt, or simply kept in fewer bits, and its pictures as WebP or
//! KTX2. All of it is told in extensions, each beside the plain thing it
//! stands for, so it is undone here, in the file's own description of itself.
//! What is left is a glTF like any other, and [`crate::gltf_import`] reads it
//! without knowing.
//!
//! | extension | here |
//! |---|---|
//! | `KHR_draco_mesh_compression` | unpacked, each part of a mesh on its own |
//! | `EXT_`, `KHR_meshopt_compression` | unpacked, view by view |
//! | `KHR_mesh_quantization` | widened to the numbers a plain file has |
//! | `EXT_texture_webp`, `KHR_texture_basisu` | the picture found; `image_import` unpacks it |
//!
//! A few bytes can say that they are a billion numbers. So nothing is made
//! room for before what is there could fill it, and a whole file may not come
//! to more than [`File::room`].

mod draco;
mod meshopt;

use crate::gltf_export::NGON_EXTENSION;
use crate::gltf_import::{beside, parsed, GltfError};
use gltf::buffer::{Data, Source};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

const MESHOPT: [&str; 2] = ["KHR_meshopt_compression", "EXT_meshopt_compression"];
const DRACO: &str = "KHR_draco_mesh_compression";
const QUANTIZED: &str = "KHR_mesh_quantization";
/// Where a texture names a picture that is not a PNG or a JPEG, those that can
/// be read first.
const PICTURES: [&str; 3] = ["EXT_texture_webp", "KHR_texture_basisu", "EXT_texture_avif"];

/// glTF's number for a plain `f32`.
const FLOAT: usize = 5126;
/// Its names for so many numbers together. A matrix is nothing that is ever
/// unpacked here.
const TOGETHER: [&str; 4] = ["SCALAR", "VEC2", "VEC3", "VEC4"];

/// Whether something named so is undone here.
fn is_undone(name: &str) -> bool {
    MESHOPT.contains(&name) || PICTURES.contains(&name) || name == DRACO || name == QUANTIZED
}

/// Whether a file that says it needs this can be read without: how a surface
/// looks, of which the importer takes what it knows.
fn is_only_looks(name: &str) -> bool {
    name.starts_with("KHR_materials_")
}

/// What a file says of itself, before the rest of it is looked at.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    #[serde(default)]
    extensions_used: Vec<String>,
    #[serde(default)]
    extensions_required: Vec<String>,
}

/// The plain file in a compressed one, and its buffers. `None` for a file
/// that is plain already, or that is not one at all, which the library is
/// better at saying.
pub(crate) fn plain(
    bytes: &[u8],
    folder: Option<&Path>,
) -> Result<Option<(gltf::Document, Vec<Data>)>, GltfError> {
    let packed = gltf::binary::Glb::from_slice(bytes).ok();
    let json = packed.as_ref().map_or(bytes, |g| g.json.as_ref());
    let Ok(said) = serde_json::from_slice::<Said>(json) else {
        return Ok(None);
    };
    let used = said.extensions_used.iter().any(|n| is_undone(n));
    let mut needed = said.extensions_required.iter();
    if !used && !needed.any(|n| is_undone(n) || is_only_looks(n)) {
        return Ok(None);
    }
    let Ok(root) = serde_json::from_slice::<Value>(json) else {
        return Ok(None);
    };

    let blob = packed.as_ref().and_then(|g| g.bin.as_deref());
    let mut file = File {
        buffers: read_buffers(&root, blob.map(<[u8]>::to_vec), folder)?,
        room: bytes.len().saturating_mul(64).max(1 << 31),
        root,
    };
    file.unpack_views()?;
    file.unpack_meshes()?;
    file.widen()?;
    file.find_pictures();
    for key in ["extensionsUsed", "extensionsRequired"] {
        if let Some(names) = file.root.get_mut(key).and_then(Value::as_array_mut) {
            names.retain(|n| !n.as_str().is_some_and(|n| is_undone(n) || is_only_looks(n)));
        }
    }
    let json = serde_json::to_vec(&file.root).map_err(|e| broken(e.to_string()))?;
    let document = parsed(&json)?.document;
    Ok(Some((document, file.buffers)))
}

fn broken(what: impl Into<String>) -> GltfError {
    GltfError::Broken(what.into())
}

fn too_large() -> GltfError {
    broken("it would not fit in memory unpacked")
}

/// The buffers a file has, those left out that only stand in for what is
/// compressed.
fn read_buffers(
    root: &Value,
    mut blob: Option<Vec<u8>>,
    folder: Option<&Path>,
) -> Result<Vec<Data>, GltfError> {
    let read = |(index, buffer): (usize, &Value)| {
        let stands_in = MESHOPT.iter().any(|name| {
            let how = extension(buffer, name);
            how.and_then(|e| e.get("fallback")) == Some(&Value::Bool(true))
        });
        if stands_in {
            return Ok(Data(Vec::new()));
        }
        let source = match buffer.get("uri").and_then(Value::as_str) {
            Some(uri) if folder.is_some() && !beside(uri) => {
                return Err(GltfError::Outside(uri.to_string()));
            }
            Some(uri) => Source::Uri(uri),
            None => Source::Bin,
        };
        let data = Data::from_source_and_blob(source, folder, &mut blob)?;
        let expected = number(buffer, "byteLength").unwrap_or(0);
        if data.len() < expected {
            return Err(GltfError::Parse(gltf::Error::BufferLength {
                buffer: index,
                expected,
                actual: data.len(),
            }));
        }
        Ok(data)
    };
    list(root, "buffers").iter().enumerate().map(read).collect()
}

/// One of a file's lists. Empty where it has none.
fn list<'a>(of: &'a Value, key: &str) -> &'a [Value] {
    let list = of.get(key).and_then(Value::as_array);
    list.map_or(&[], Vec::as_slice)
}

fn extension<'a>(of: &'a Value, name: &str) -> Option<&'a Value> {
    of.get("extensions")?.get(name)
}

fn number(of: &Value, key: &str) -> Option<usize> {
    usize::try_from(of.get(key)?.as_u64()?).ok()
}

/// The same where leaving it out means `or`.
fn number_or(of: &Value, key: &str, or: usize) -> Option<usize> {
    match of.get(key) {
        None => Some(or),
        Some(_) => number(of, key),
    }
}

/// How many numbers there are together in an accessor.
fn together(accessor: &Value) -> Option<usize> {
    let kind = accessor.get("type")?.as_str()?;
    TOGETHER.iter().position(|k| *k == kind).map(|i| i + 1)
}

fn bytes_in(component: usize) -> Option<usize> {
    match component {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | FLOAT => Some(4),
        _ => None,
    }
}

struct File {
    root: Value,
    buffers: Vec<Data>,
    /// How many more bytes may come out of it.
    room: usize,
}

/// A view as meshopt packed it.
struct Packed<'a> {
    view: usize,
    data: &'a [u8],
    count: usize,
    stride: usize,
    mode: &'a str,
    filter: &'a str,
}

impl Packed<'_> {
    fn unpacked(&self) -> Option<Vec<u8>> {
        let numbers = match self.mode {
            "ATTRIBUTES" => {
                let mut out = meshopt::attributes(self.data, self.count, self.stride)?;
                meshopt::unfilter(self.filter, &mut out, self.stride)?;
                return Some(out);
            }
            "TRIANGLES" => meshopt::triangles(self.data, self.count)?,
            "INDICES" => meshopt::indices(self.data, self.count)?,
            _ => return None,
        };
        let mut out = Vec::with_capacity(numbers.len() * self.stride);
        for n in numbers {
            match self.stride {
                2 => out.extend(u16::try_from(n).ok()?.to_le_bytes()),
                4 => out.extend(n.to_le_bytes()),
                _ => return None,
            }
        }
        Some(out)
    }
}

/// A part of a mesh as Draco packed it.
struct Part<'a> {
    mesh: usize,
    primitive: usize,
    data: &'a [u8],
    names: Vec<&'a str>,
    /// What Draco knows each of them by.
    ids: Vec<u32>,
}

impl File {
    /// Another entry in one of the file's lists, and which it is there.
    fn push(&mut self, key: &str, it: Value) -> usize {
        if !self.root.get(key).is_some_and(Value::is_array) {
            self.root[key] = json!([]);
        }
        let list = self.root[key].as_array_mut().expect("made just now");
        list.push(it);
        list.len() - 1
    }

    fn add_buffer(&mut self, data: Vec<u8>) -> usize {
        self.buffers.push(Data(data));
        let long = self.buffers[self.buffers.len() - 1].len();
        self.push("buffers", json!({ "byteLength": long }))
    }

    /// New numbers as a part of the file, and the view they are in.
    fn add(&mut self, data: Vec<u8>) -> usize {
        let long = data.len();
        let buffer = self.add_buffer(data);
        self.push(
            "bufferViews",
            json!({ "buffer": buffer, "byteLength": long }),
        )
    }

    /// The bytes of a view, and how far apart its elements are if it says.
    fn view(&self, index: usize) -> Option<(&[u8], Option<usize>)> {
        let view = list(&self.root, "bufferViews").get(index)?;
        let stride = match view.get("byteStride") {
            Some(_) => Some(number(view, "byteStride")?),
            None => None,
        };
        Some((self.slice(view)?, stride))
    }

    /// The bytes that something names by a buffer, a place in it and a length.
    fn slice(&self, by: &Value) -> Option<&[u8]> {
        let buffer = self.buffers.get(number(by, "buffer")?)?;
        let start = number_or(by, "byteOffset", 0)?;
        buffer.get(start..start.checked_add(number(by, "byteLength")?)?)
    }

    /// Undoes meshopt's compression.
    fn unpack_views(&mut self) -> Result<(), GltfError> {
        let wrong = |view| broken(format!("the compressed view {view} is damaged"));
        let mut packed = Vec::new();
        for (index, view) in list(&self.root, "bufferViews").iter().enumerate() {
            let Some(how) = MESHOPT.iter().find_map(|n| extension(view, n)) else {
                continue;
            };
            let text = |key| how.get(key).and_then(Value::as_str);
            let read = || {
                Some(Packed {
                    view: index,
                    data: self.slice(how)?,
                    count: number(how, "count")?,
                    stride: number(how, "byteStride")?,
                    mode: text("mode")?,
                    filter: text("filter").unwrap_or("NONE"),
                })
            };
            packed.push(read().ok_or_else(|| wrong(index))?);
        }
        let mut sizes = packed.iter().map(|p| p.count.checked_mul(p.stride));
        let size = sizes.try_fold(0usize, |sum, size| sum.checked_add(size?));
        let left = size.and_then(|size| self.room.checked_sub(size));
        let left = left.ok_or_else(too_large)?;
        let unpacked = packed
            .into_par_iter()
            .map(|p| Ok((p.view, p.unpacked().ok_or_else(|| wrong(p.view))?)))
            .collect::<Result<Vec<_>, GltfError>>()?;
        self.room = left;

        for (index, data) in unpacked {
            let long = data.len();
            let buffer = self.add_buffer(data);
            let view = &mut self.root["bufferViews"][index];
            view["buffer"] = json!(buffer);
            view["byteOffset"] = json!(0);
            view["byteLength"] = json!(long);
        }
        Ok(())
    }

    /// Undoes Draco's compression.
    fn unpack_meshes(&mut self) -> Result<(), GltfError> {
        let wrong = |mesh: usize, primitive: usize, why: &str| {
            broken(format!(
                "part {primitive} of the compressed mesh {mesh}: {why}"
            ))
        };
        let mut parts = Vec::new();
        for (mesh, of) in list(&self.root, "meshes").iter().enumerate() {
            for (primitive, of) in list(of, "primitives").iter().enumerate() {
                let Some(how) = extension(of, DRACO) else {
                    continue;
                };
                let read = || {
                    let named = how.get("attributes")?.as_object()?.iter();
                    let named = named.map(|(name, id)| {
                        let id = u32::try_from(id.as_u64()?).ok()?;
                        Some((name.as_str(), id))
                    });
                    let (names, ids) = named.collect::<Option<Vec<_>>>()?.into_iter().unzip();
                    Some(Part {
                        mesh,
                        primitive,
                        data: self.view(number(how, "bufferView")?)?.0,
                        names,
                        ids,
                    })
                };
                let part = read().ok_or_else(|| wrong(mesh, primitive, "it is not there"))?;
                parts.push(part);
            }
        }
        // Side by side, each in as much room as such a part takes, set aside
        // before: together they are never more than there is.
        let room = Mutex::new(self.room);
        let left = || room.lock().unwrap_or_else(PoisonError::into_inner);
        let done: Vec<Option<draco::Unpacked>> = parts
            .par_iter()
            .map(|p| {
                let aside = p.data.len().saturating_mul(32).saturating_add(1 << 24);
                {
                    let mut left = left();
                    *left = left.checked_sub(aside)?;
                }
                let done = draco::unpack(p.data, &p.ids, aside).ok();
                *left() += aside - done.as_ref().map_or(0, draco::Unpacked::size);
                done
            })
            .collect();
        let mut room = *left();
        let mut unpacked = Vec::with_capacity(parts.len());
        for (p, done) in parts.into_iter().zip(done) {
            // One that takes more is unpacked by itself. A flat sheet of a
            // million squares packs into next to nothing; a few bytes that say
            // they are a billion do not.
            let done = match done {
                Some(done) => done,
                None => {
                    let most = p.data.len().saturating_mul(4096).saturating_add(1 << 27);
                    let done = draco::unpack(p.data, &p.ids, most.min(room))
                        .map_err(|why| wrong(p.mesh, p.primitive, &why))?;
                    room -= done.size();
                    done
                }
            };
            let names: Vec<String> = p.names.iter().map(|n| n.to_string()).collect();
            unpacked.push((p.mesh, p.primitive, names, done));
        }
        self.room = room;

        // The accessors in a file so packed say what its numbers are and not
        // where. Those are what is filled in, each once: the library refuses a
        // file with one left empty.
        let mut filled = HashSet::new();
        for (mesh, primitive, names, done) in unpacked {
            let corners = done.corners.len();
            let bytes = done.corners.iter().flat_map(|c| c.to_le_bytes()).collect();
            let view = self.add(bytes);
            let was = number(
                &self.root["meshes"][mesh]["primitives"][primitive],
                "indices",
            );
            let corners = json!({ "bufferView": view, "componentType": 5125, "type": "SCALAR",
                "count": corners });
            let corners = self.fill(was, corners, &mut filled);
            let mut attributes = Map::new();
            for (name, numbers) in names.into_iter().zip(done.attributes) {
                let of = &self.root["meshes"][mesh]["primitives"][primitive];
                let was = of.get("attributes").and_then(|a| number(a, &name));
                let said = was.and_then(|i| list(&self.root, "accessors").get(i));
                // What is said of it stays, whole ones that stand for a part
                // of one above all.
                let mut accessor = said.cloned().unwrap_or_else(|| json!({}));
                let kind = TOGETHER.get(numbers.each.wrapping_sub(1));
                let each = together(&accessor).unwrap_or(numbers.each);
                let kind = kind.filter(|_| each == numbers.each);
                let kind = kind
                    .ok_or_else(|| wrong(mesh, primitive, "it is not what the file says it is"))?;
                accessor["type"] = json!(kind);
                accessor["componentType"] = json!(numbers.component);
                accessor["count"] = json!(done.points);
                accessor["byteOffset"] = json!(0);
                accessor["bufferView"] = json!(self.add(numbers.bytes));
                if let Some(accessor) = accessor.as_object_mut() {
                    accessor.remove("sparse");
                }
                let accessor = self.fill(was, accessor, &mut filled);
                attributes.insert(name, json!(accessor));
            }
            let of = &mut self.root["meshes"][mesh]["primitives"][primitive];
            of["indices"] = json!(corners);
            // Draco knows triangles alone, whatever they were before.
            of["mode"] = json!(4);
            if !of["attributes"].is_object() {
                of["attributes"] = json!({});
            }
            for (name, accessor) in attributes {
                of["attributes"][name] = accessor;
            }
            // Its points are in another order now, and these name them by it.
            if let Some(extensions) = of["extensions"].as_object_mut() {
                extensions.remove(NGON_EXTENSION);
            }
        }
        Ok(())
    }

    /// Puts an accessor where the one was that it stands for, or beside it if
    /// another has been put there; and which it is.
    fn fill(&mut self, was: Option<usize>, new: Value, filled: &mut HashSet<usize>) -> usize {
        let accessors = self.root.get_mut("accessors").and_then(Value::as_array_mut);
        let slot = was.and_then(|was| Some((was, accessors?.get_mut(was)?)));
        match slot.filter(|(was, _)| filled.insert(*was)) {
            Some((was, slot)) => {
                *slot = new;
                was
            }
            None => self.push("accessors", new),
        }
    }

    /// Makes plain numbers of those kept in fewer bits, where the importer
    /// knows only plain ones.
    fn widen(&mut self) -> Result<(), GltfError> {
        let scales = self.scales();
        for node in self
            .root
            .get_mut("nodes")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let scale = number(node, "mesh").and_then(|m| scales.get(m));
            if scale.is_some_and(|s| *s != 1.0) {
                node["scale"] = json!([1, 1, 1]);
            }
        }
        // As many points as could be in the file, before any are added here.
        let there = self.buffers.iter().map(|b| b.len()).sum();
        // By the accessor it was, and what it was taken times.
        let mut made: HashMap<(usize, u32), usize> = HashMap::new();
        let mut meshes = self.root.get_mut("meshes").map(Value::take);
        let each_mesh = meshes.as_mut().and_then(Value::as_array_mut);
        for (mesh, scale) in each_mesh.into_iter().flatten().zip(scales) {
            let primitives = mesh.get_mut("primitives").and_then(Value::as_array_mut);
            for primitive in primitives.into_iter().flatten() {
                let Some(primitive) = primitive.as_object_mut() else {
                    continue;
                };
                let mut lists: Vec<&mut Value> = Vec::new();
                for (key, value) in primitive.iter_mut() {
                    match (key.as_str(), value) {
                        ("attributes", value) => lists.push(value),
                        ("targets", Value::Array(targets)) => lists.extend(targets),
                        _ => {}
                    }
                }
                for list in lists {
                    let attributes = list.as_object_mut().into_iter().flatten();
                    for (name, accessor) in attributes {
                        let Some(index) = accessor.as_u64().map(|i| i as usize) else {
                            continue;
                        };
                        let times = if name == "POSITION" { scale } else { 1.0 };
                        if times == 1.0 && !self.is_narrow(name, index) {
                            continue;
                        }
                        let new = match made.get(&(index, times.to_bits())) {
                            Some(new) => *new,
                            None => self.widened(index, times, there)?,
                        };
                        made.insert((index, times.to_bits()), new);
                        *accessor = json!(new);
                    }
                }
            }
        }
        if let Some(meshes) = meshes {
            self.root["meshes"] = meshes;
        }
        Ok(())
    }

    /// Whether an accessor is kept in a way that the importer cannot read for
    /// what it is used as.
    fn is_narrow(&self, name: &str, accessor: usize) -> bool {
        let Some(accessor) = list(&self.root, "accessors").get(accessor) else {
            return false;
        };
        let component = number(accessor, "componentType").unwrap_or(FLOAT);
        let part_of_one = accessor.get("normalized") == Some(&Value::Bool(true));
        match name {
            "POSITION" | "NORMAL" | "TANGENT" => component != FLOAT,
            _ if name.starts_with("TEXCOORD_") => {
                component != FLOAT && !(part_of_one && matches!(component, 5121 | 5123))
            }
            _ => false,
        }
    }

    /// What each mesh's points are to be taken times. Whole numbers for points
    /// come with a scale on what the mesh hangs on, which is no scale the
    /// thing has: put into the points, where nothing else needs it, a chair is
    /// a metre high at a scale of one.
    fn scales(&self) -> Vec<f32> {
        let targets = list(&self.root, "animations").iter();
        let targets = targets.flat_map(|a| list(a, "channels"));
        let moved: HashSet<usize> = targets
            .filter_map(|c| number(c.get("target")?, "node"))
            .collect();
        let meshes = list(&self.root, "meshes");
        let mut scales: Vec<Option<f32>> = vec![None; meshes.len()];
        for (index, node) in list(&self.root, "nodes").iter().enumerate() {
            let slot = number(node, "mesh").and_then(|m| scales.get_mut(m));
            let Some(slot) = slot else { continue };
            let own = || {
                let ties = ["skin", "extensions"]
                    .iter()
                    .any(|k| node.get(*k).is_some());
                if ties || moved.contains(&index) || !list(node, "children").is_empty() {
                    return None;
                }
                let scale = node.get("scale")?.as_array()?;
                let scale: Vec<f32> = scale
                    .iter()
                    .filter_map(|n| Some(n.as_f64()? as f32))
                    .collect();
                let alike = scale.len() == 3 && scale.iter().all(|s| *s == scale[0]);
                (alike && scale[0].is_normal() && scale[0] > 0.0).then(|| scale[0])
            };
            let own = own().unwrap_or(1.0);
            // As all that wear it say, or not at all.
            *slot = Some(if slot.is_none_or(|s| s == own) {
                own
            } else {
                1.0
            });
        }
        let is_whole = |mesh: &Value| {
            let mut points = list(mesh, "primitives")
                .iter()
                .map(|p| number(p.get("attributes")?, "POSITION"));
            points.all(|p| p.is_some_and(|p| self.is_narrow("POSITION", p)))
        };
        let settled = scales.into_iter().zip(meshes);
        settled
            .map(|(scale, mesh)| scale.filter(|_| is_whole(mesh)).unwrap_or(1.0))
            .collect()
    }

    /// An accessor's numbers as plain ones taken `times`, in an accessor of
    /// their own. `there` is how many points the file could have.
    fn widened(&mut self, index: usize, times: f32, there: usize) -> Result<usize, GltfError> {
        let wrong = || broken(format!("the numbers of accessor {index} are not all there"));
        let accessor = list(&self.root, "accessors").get(index).ok_or_else(wrong)?;
        let each = together(accessor).ok_or_else(wrong)?;
        let count = number(accessor, "count").ok_or_else(wrong)?;
        let size = count.checked_mul(each * 4);
        let left = size.and_then(|size| self.room.checked_sub(size));
        let left = left.ok_or_else(too_large)?;
        // One that names no bytes is all noughts, or all but a few: a shape
        // key's, as many as the points of its mesh, which are in the file.
        if accessor.get("bufferView").is_none() && count > there {
            return Err(too_large());
        }
        let mut numbers = self.numbers(accessor, count, each).ok_or_else(wrong)?;
        self.room = left;
        for n in &mut numbers {
            *n *= times;
        }
        let mut new = json!({ "componentType": FLOAT, "type": TOGETHER[each - 1], "count": count });
        if each == 3 {
            // Which the format asks of points.
            let (points, _) = numbers.as_chunks::<3>();
            let outer = |of: fn(f32, f32) -> f32| {
                let outer = points.iter().copied();
                let outer = outer.reduce(|a, b| [of(a[0], b[0]), of(a[1], b[1]), of(a[2], b[2])]);
                json!(outer.unwrap_or_default())
            };
            new["min"] = outer(f32::min);
            new["max"] = outer(f32::max);
        }
        let bytes = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        new["bufferView"] = json!(self.add(bytes));
        Ok(self.push("accessors", new))
    }

    fn numbers(&self, accessor: &Value, count: usize, each: usize) -> Option<Vec<f32>> {
        let component = number(accessor, "componentType")?;
        let part_of_one = accessor.get("normalized") == Some(&Value::Bool(true));
        let one = bytes_in(component)?;
        let read = |bytes: &[u8], into: &mut [f32]| {
            for (n, bytes) in into.iter_mut().zip(bytes.chunks_exact(one)) {
                *n = plain_number(bytes, component, part_of_one);
            }
        };
        let mut out = Vec::new();
        if accessor.get("bufferView").is_some() {
            let elements = self.elements(accessor, count, one * each)?;
            out.resize(count * each, 0.0);
            for (into, bytes) in out.chunks_exact_mut(each).zip(elements) {
                read(bytes, into);
            }
        } else {
            out.resize(count * each, 0.0);
        }
        if let Some(sparse) = accessor.get("sparse") {
            let count = number(sparse, "count")?;
            let (places, values) = (sparse.get("indices")?, sparse.get("values")?);
            let wide = bytes_in(number(places, "componentType")?)?;
            let places = self.elements(places, count, wide)?;
            let values = self.elements(values, count, one * each)?;
            for (place, value) in places.zip(values) {
                let mut index = [0; 4];
                index[..wide].copy_from_slice(place);
                let start = (u32::from_le_bytes(index) as usize).checked_mul(each)?;
                read(value, out.get_mut(start..start.checked_add(each)?)?);
            }
        }
        Some(out)
    }

    /// `count` elements of `size` bytes, from where something names a view and
    /// a place in it. `None` where they are not all there.
    fn elements(
        &self,
        of: &Value,
        count: usize,
        size: usize,
    ) -> Option<impl Iterator<Item = &[u8]>> {
        let (bytes, stride) = self.view(number(of, "bufferView")?)?;
        let stride = stride.unwrap_or(size);
        if stride < size {
            return None;
        }
        let bytes = bytes.get(number_or(of, "byteOffset", 0)?..)?;
        if let Some(last) = count.checked_sub(1) {
            let end = last.checked_mul(stride)?.checked_add(size)?;
            bytes.get(..end)?;
        }
        Some((0..count).map(move |i| &bytes[i * stride..][..size]))
    }

    /// Gives each texture a picture it has only in an extension.
    fn find_pictures(&mut self) {
        let textures = self.root.get_mut("textures").and_then(Value::as_array_mut);
        for texture in textures.into_iter().flatten() {
            if texture.get("source").is_some() {
                continue;
            }
            let named = texture.get("extensions").and_then(Value::as_object);
            let Some(named) = named else { continue };
            let known = PICTURES.iter().find_map(|n| named.get(*n)?.get("source"));
            let source = known.or_else(|| named.values().find_map(|e| e.get("source")));
            if let Some(source) = source.cloned() {
                texture["source"] = source;
            }
        }
    }
}

/// What a number kept as `component` is, or what part of one it stands for.
fn plain_number(bytes: &[u8], component: usize, part_of_one: bool) -> f32 {
    let (value, most) = match (component, bytes) {
        (5120, &[a]) => (f32::from(a as i8), 127.0),
        (5121, &[a]) => (f32::from(a), 255.0),
        (5122, &[a, b]) => (f32::from(i16::from_le_bytes([a, b])), 32767.0),
        (5123, &[a, b]) => (f32::from(u16::from_le_bytes([a, b])), 65535.0),
        (5125, &[a, b, c, d]) => (u32::from_le_bytes([a, b, c, d]) as f32, u32::MAX as f32),
        (_, &[a, b, c, d]) => return f32::from_le_bytes([a, b, c, d]),
        _ => return 0.0,
    };
    match part_of_one {
        true => (value / most).max(-1.0),
        false => value,
    }
}
