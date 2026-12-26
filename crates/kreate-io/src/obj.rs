//! Wavefront OBJ import and export.
//!
//! Written in-house rather than taken from a crate. The mature OBJ crates
//! (`tobj`, `obj-rs`) triangulate on load and flatten groups — which discards
//! precisely the things a polygon modeller cares about: n-gons, `s` smoothing
//! groups, and object/group structure. A parser that throws away the user's quads
//! is not a shortcut, it is a different product.
//!
//! # What is supported
//!
//! `v`, `vt`, `vn`, `f`, `o`, `g`, `s`, `usemtl`, `mtllib`; 1-based and negative
//! indices; all four `f` index forms; n-gons of any size. The materials of the
//! `.mtl` it names, where a caller can say how to read it: see [`crate::mtl`].
//!
//! # What OBJ does not tell us
//!
//! OBJ declares neither units nor axis convention. Both are therefore options
//! with a recorded assumption ([`LossyNote::AssumedAxisConvention`],
//! [`LossyNote::AssumedUnitScale`]) rather than a silent guess. The default is
//! Y-up and metres, matching what almost every OBJ in the wild actually is.

use std::fmt::Write as _;

use ahash::AHashMap;
use glam::{Affine2, Vec2, Vec3};
use kreate_math::AxisConvention;
use kreate_mesh::attribute::names;
use kreate_mesh::MeshData;

use crate::ir::{ImportMesh, ImportScene, LossyNote, SourceMetadata, UvOrigin};

#[derive(Debug, thiserror::Error)]
pub enum ObjError {
    #[error("line {line}: {msg}")]
    Parse { line: usize, msg: String },
    #[error("cancelled")]
    Cancelled,
}

fn err<T>(line: usize, msg: impl Into<String>) -> Result<T, ObjError> {
    Err(ObjError::Parse {
        line,
        msg: msg.into(),
    })
}

/// How to interpret the things OBJ leaves unstated.
#[derive(Clone, Copy, Debug)]
pub struct ObjOptions {
    /// Assumed source axis convention. OBJ files are overwhelmingly Y-up.
    pub axis: AxisConvention,
    /// Assumed metres per source unit.
    pub unit_scale: f32,
}

impl Default for ObjOptions {
    fn default() -> Self {
        Self {
            axis: AxisConvention::GLTF,
            unit_scale: 1.0,
        }
    }
}

/// One `f` corner: indices into the file-global v / vt / vn arrays, already
/// resolved to 0-based.
#[derive(Clone, Copy, Debug)]
struct Corner {
    v: u32,
    vt: Option<u32>,
    vn: Option<u32>,
}

#[derive(Default)]
struct GroupBuilder {
    name: String,
    faces: Vec<Vec<Corner>>,
    materials: Vec<i32>,
    smoothing: Vec<u32>,
}

/// Resolves an OBJ index against the current length of its array.
///
/// OBJ indices are 1-based, and negative indices count back from the end *as it
/// stands at that point in the file* — which is why this needs `len` rather than
/// the final count.
fn resolve_index(raw: i64, len: usize, line: usize, what: &str) -> Result<u32, ObjError> {
    let idx = if raw > 0 {
        raw - 1
    } else if raw < 0 {
        len as i64 + raw
    } else {
        return err(
            line,
            format!("{what} index 0 is not valid in OBJ (indices are 1-based)"),
        );
    };
    if idx < 0 || idx as usize >= len {
        return err(
            line,
            format!("{what} index {raw} out of range (have {len})"),
        );
    }
    Ok(idx as u32)
}

/// Parses OBJ text into the neutral IR.
pub fn parse_obj(text: &str, opts: ObjOptions) -> Result<ImportScene, ObjError> {
    parse_obj_with(text, opts, &crate::scene_file::ReadProgress::default())
}

/// Parses OBJ text while reporting byte progress and honouring cancellation.
pub fn parse_obj_with(
    text: &str,
    opts: ObjOptions,
    progress: &crate::scene_file::ReadProgress,
) -> Result<ImportScene, ObjError> {
    parse_obj_beside(text, opts, progress, &|_| None)
}

/// The same, with the files it names read by `file`: the `.mtl` of its
/// materials, and the pictures that names in turn.
pub fn parse_obj_beside(
    text: &str,
    opts: ObjOptions,
    progress: &crate::scene_file::ReadProgress,
    file: &crate::mtl::Beside<'_>,
) -> Result<ImportScene, ObjError> {
    progress.start(crate::scene_file::ReadStage::Parsing, text.len() as u64);
    let mut positions: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<Vec2> = Vec::new();
    let mut normals: Vec<Vec3> = Vec::new();
    // A colour per vertex, where the line gave one.
    let mut colors: Vec<Option<glam::Vec4>> = Vec::new();

    let mut groups: Vec<GroupBuilder> = Vec::new();
    let mut materials: Vec<String> = Vec::new();
    let mut cur_material: i32 = -1;
    let mut cur_smoothing: u32 = 0;
    let mut mtllibs: Vec<String> = Vec::new();

    // Faces before any `o`/`g` belong to an implicit default group. It is only
    // materialised if something actually lands in it, so a well-formed file with
    // an explicit `o` on line 1 does not gain a stray empty mesh.
    let ensure_group = |groups: &mut Vec<GroupBuilder>| -> usize {
        if groups.is_empty() {
            groups.push(GroupBuilder {
                name: "default".into(),
                ..Default::default()
            });
        }
        groups.len() - 1
    };

    let mut seen_bytes = 0u64;
    for (lineno, raw_line) in text.lines().enumerate() {
        seen_bytes += raw_line.len() as u64 + 1;
        if lineno & 4095 == 0 {
            if progress.cancelled() {
                return Err(ObjError::Cancelled);
            }
            progress.advance(seen_bytes);
        }
        let line = lineno + 1;
        // A backslash line continuation is legal in OBJ but vanishingly rare;
        // comments and blank lines are not.
        let content = raw_line.split('#').next().unwrap_or("").trim();
        if content.is_empty() {
            continue;
        }
        let mut it = content.split_whitespace();
        let Some(keyword) = it.next() else { continue };
        // A name is the rest of its line, a `#` in it included: "Part #2".
        let named = || {
            let line = raw_line.trim();
            line.get(keyword.len()..).unwrap_or("").trim()
        };

        match keyword {
            "v" => {
                let c: Vec<&str> = it.collect();
                if c.len() < 3 {
                    return err(line, "v needs at least 3 coordinates");
                }
                positions.push(Vec3::new(
                    parse_f32(c[0], line, "v")?,
                    parse_f32(c[1], line, "v")?,
                    parse_f32(c[2], line, "v")?,
                ));
                // Six numbers are a position and a colour — MeshLab's and
                // ZBrush's extension, fractions as a display shows them; four
                // are a position and a weight, which is not represented.
                colors.push(if c.len() >= 6 {
                    let linear = |s: &str| -> Result<f32, ObjError> {
                        let v = parse_f32(s, line, "v")?.clamp(0.0, 1.0);
                        Ok(kreate_math::srgb_to_linear(v))
                    };
                    Some(glam::Vec4::new(
                        linear(c[3])?,
                        linear(c[4])?,
                        linear(c[5])?,
                        1.0,
                    ))
                } else {
                    None
                });
            }
            "vt" => {
                let c: Vec<&str> = it.collect();
                if c.is_empty() {
                    return err(line, "vt needs at least 1 coordinate");
                }
                let u = parse_f32(c[0], line, "vt")?;
                let v = if c.len() > 1 {
                    parse_f32(c[1], line, "vt")?
                } else {
                    0.0
                };
                uvs.push(Vec2::new(u, v));
            }
            "vn" => {
                let c: Vec<&str> = it.collect();
                if c.len() < 3 {
                    return err(line, "vn needs 3 components");
                }
                normals.push(Vec3::new(
                    parse_f32(c[0], line, "vn")?,
                    parse_f32(c[1], line, "vn")?,
                    parse_f32(c[2], line, "vn")?,
                ));
            }
            "f" => {
                let mut face = Vec::new();
                for tok in it {
                    face.push(parse_corner(
                        tok,
                        positions.len(),
                        uvs.len(),
                        normals.len(),
                        line,
                    )?);
                }
                if face.len() < 3 {
                    return err(
                        line,
                        format!("f needs at least 3 corners, got {}", face.len()),
                    );
                }
                let g = ensure_group(&mut groups);
                groups[g].faces.push(face);
                groups[g].materials.push(cur_material);
                groups[g].smoothing.push(cur_smoothing);
            }
            "o" | "g" => {
                let name = named().to_string();
                let name = if name.is_empty() {
                    format!("{keyword}_{line}")
                } else {
                    name
                };
                // `g` with no faces yet just renames the pending group rather
                // than creating an empty one.
                match groups.last_mut() {
                    Some(last) if last.faces.is_empty() => last.name = name,
                    _ => groups.push(GroupBuilder {
                        name,
                        ..Default::default()
                    }),
                }
            }
            "s" => {
                let arg = it.next().unwrap_or("off");
                cur_smoothing = match arg {
                    "off" | "0" => 0,
                    other => other.parse::<u32>().map_err(|_| ObjError::Parse {
                        line,
                        msg: format!("bad smoothing group '{other}'"),
                    })?,
                };
            }
            "usemtl" => {
                let name = named().to_string();
                // `(null)`: no material, as some exporters (and this one)
                // write to end a run of one.
                cur_material = match materials.iter().position(|m| *m == name) {
                    _ if name.is_empty() || name == "(null)" => -1,
                    Some(i) => i as i32,
                    None => {
                        materials.push(name);
                        materials.len() as i32 - 1
                    }
                };
            }
            "mtllib" => {
                mtllibs.push(named().to_string());
            }
            // Free-form geometry (curves, surfaces) and the rest of the OBJ spec
            // are recognised and skipped rather than treated as errors — a file
            // that mostly parses is more useful than a hard failure.
            _ => {}
        }
    }

    let mut source = SourceMetadata::new("obj");
    source.axis = opts.axis;
    source.unit_scale = opts.unit_scale;
    source.uv_origin = UvOrigin::BottomLeft; // OBJ's native origin
    source.notes.push(LossyNote::AssumedAxisConvention {
        assumed: format!("{:?}", opts.axis),
    });
    source.notes.push(LossyNote::AssumedUnitScale {
        assumed: format!("{} m per unit", opts.unit_scale),
    });
    let mut pictures = crate::mtl::Pictures::default();
    let mut library = std::collections::HashMap::new();
    for names in &mtllibs {
        // One file whose name has spaces, as most mean it; or several, as the
        // format has it.
        let whole = file(names).map(|bytes| vec![(names.as_str(), Some(bytes))]);
        let files =
            whole.unwrap_or_else(|| names.split_whitespace().map(|n| (n, file(n))).collect());
        for (name, bytes) in files {
            match bytes {
                Some(bytes) => crate::mtl::read(
                    &crate::scene_file::text_of(&bytes, &mut false),
                    file,
                    &mut pictures,
                    &mut library,
                ),
                None => source.notes.push(LossyNote::Unsupported {
                    what: format!("mtllib not read: {name}"),
                }),
            }
        }
    }
    source.notes.append(&mut pictures.notes);

    let mut scene = ImportScene::new(source);
    let mut lies = Vec::with_capacity(materials.len());
    for name in materials {
        let (material, lie) = library.get(&name).cloned().unwrap_or_else(|| {
            let plain = crate::ir::ImportMaterial {
                name,
                ..Default::default()
            };
            (plain, Affine2::IDENTITY)
        });
        scene.materials.push(material);
        lies.push(lie);
    }
    scene.images = pictures.images;
    for g in groups {
        if g.faces.is_empty() {
            continue;
        }
        scene
            .meshes
            .push(build_mesh(g, &positions, &uvs, &normals, &colors));
    }
    scene.lay_pictures(&lies);
    scene.cut_out_cards();
    Ok(scene)
}

fn parse_f32(s: &str, line: usize, what: &str) -> Result<f32, ObjError> {
    s.parse::<f32>().map_err(|_| ObjError::Parse {
        line,
        msg: format!("bad {what} number '{s}'"),
    })
}

/// Parses one `v`, `v/vt`, `v//vn`, or `v/vt/vn` token.
fn parse_corner(
    tok: &str,
    nv: usize,
    nvt: usize,
    nvn: usize,
    line: usize,
) -> Result<Corner, ObjError> {
    let mut parts = tok.split('/');
    let v_str = parts.next().unwrap_or("");
    let v_raw: i64 = v_str.parse().map_err(|_| ObjError::Parse {
        line,
        msg: format!("bad vertex index '{v_str}'"),
    })?;
    let v = resolve_index(v_raw, nv, line, "vertex")?;

    let read = |part: Option<&str>, len: usize, what: &str| -> Result<Option<u32>, ObjError> {
        match part {
            None | Some("") => Ok(None),
            Some(s) => {
                let raw: i64 = s.parse().map_err(|_| ObjError::Parse {
                    line,
                    msg: format!("bad {what} index '{s}'"),
                })?;
                Ok(Some(resolve_index(raw, len, line, what)?))
            }
        }
    };
    let vt = read(parts.next(), nvt, "texcoord")?;
    let vn = read(parts.next(), nvn, "normal")?;
    Ok(Corner { v, vt, vn })
}

/// Compacts one group's vertices and lifts its per-corner data into the IR.
///
/// This is where OBJ's three parallel index streams collapse. Because UVs and
/// normals live in the Corner domain, a vertex used with two different UVs does
/// **not** need to be split into two vertices — which is what every triangulating
/// importer does, and what leaves users with a mesh that falls apart the moment
/// they move a vertex.
fn build_mesh(
    g: GroupBuilder,
    positions: &[Vec3],
    uvs: &[Vec2],
    normals: &[Vec3],
    colors: &[Option<glam::Vec4>],
) -> ImportMesh {
    // Compact in *ascending source order*, not first-encounter order. Both are
    // deterministic, but ascending order also means a file Kreate wrote reads
    // back with identical vertex numbering — first-encounter order would permute
    // the vertices of any mesh whose first face is not wound 0,1,2,..., which
    // silently breaks index-stable round trips.
    let mut used: Vec<u32> = g.faces.iter().flatten().map(|c| c.v).collect();
    used.sort_unstable();
    used.dedup();
    let remap: AHashMap<u32, u32> = used
        .iter()
        .enumerate()
        .map(|(i, &v)| (v, i as u32))
        .collect();
    let local_positions: Vec<Vec3> = used.iter().map(|&v| positions[v as usize]).collect();

    let faces: Vec<Vec<u32>> = g
        .faces
        .iter()
        .map(|face| face.iter().map(|c| remap[&c.v]).collect())
        .collect();

    let all_corners = g.faces.iter().flat_map(|f| f.iter());
    let has_uv = !uvs.is_empty() && g.faces.iter().flatten().any(|c| c.vt.is_some());
    let has_normals = !normals.is_empty() && g.faces.iter().flatten().any(|c| c.vn.is_some());

    let corner_uvs = has_uv.then(|| {
        all_corners
            .clone()
            .map(|c| c.vt.map(|i| uvs[i as usize]).unwrap_or(Vec2::ZERO))
            .collect()
    });
    let has_colors = g
        .faces
        .iter()
        .flatten()
        .any(|c| colors.get(c.v as usize).is_some_and(|c| c.is_some()));
    let corner_colors = has_colors.then(|| {
        all_corners
            .clone()
            .map(|c| {
                colors
                    .get(c.v as usize)
                    .copied()
                    .flatten()
                    .unwrap_or(glam::Vec4::ONE)
            })
            .collect()
    });
    let corner_normals = has_normals.then(|| {
        all_corners
            .map(|c| c.vn.map(|i| normals[i as usize]).unwrap_or(Vec3::ZERO))
            .collect()
    });

    ImportMesh {
        name: g.name,
        positions: local_positions,
        faces,
        corner_uvs,
        corner_normals,
        corner_colors,
        face_materials: g.materials.iter().any(|&m| m >= 0).then_some(g.materials),
        smoothing_groups: Some(g.smoothing),
        cad_source: None,
    }
}

// --- export -----------------------------------------------------------------

/// Writes meshes as OBJ text.
///
/// N-gons are written as n-gons. `sharp_edge`/`shade_smooth` are collapsed back
/// into `s` groups only at the coarse level — a face is `s 1` if it is smooth and
/// `s off` otherwise. Reconstructing true per-region smoothing groups needs a
/// graph colouring over face adjacency, which is a real algorithm and is not done
/// here; the coarse form round-trips flat-versus-smooth correctly and is what
/// most consumers actually read.
pub fn write_obj(meshes: &[(String, &MeshData)], opts: ObjOptions) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Written by Kreate");
    write_meshes(&mut out, meshes, opts, &|_, slot| {
        slot.filter(|s| *s >= 0).map(|s| format!("material{s}"))
    });
    out
}

/// One part of an OBJ written with [`write_obj_package`].
#[derive(Clone, Debug)]
pub struct ObjPart<'a> {
    pub name: String,
    pub mesh: &'a MeshData,
    /// Where it stands: OBJ has no transforms, so it is written there.
    pub world: glam::DAffine3,
    /// The material of each of the slots its faces name, by its place in the
    /// materials written with it.
    pub slots: Vec<Option<usize>>,
}

/// `shown`'s meshes as the objects of `doc` wear them, their materials by
/// their place in the document: the order of `scene_from_document`'s.
pub fn parts_of<'a>(
    doc: &kreate_scene::Document,
    shown: &'a [(kreate_scene::ObjectId, std::sync::Arc<MeshData>)],
) -> Vec<ObjPart<'a>> {
    let place: AHashMap<kreate_scene::MaterialId, usize> = doc
        .materials()
        .enumerate()
        .map(|(i, (id, _))| (id, i))
        .collect();
    shown
        .iter()
        .filter_map(|(id, mesh)| {
            let slots = mesh
                .attributes()
                .get_i32(names::MATERIAL_INDEX)
                .and_then(|m| m.iter().max().copied())
                .unwrap_or(0)
                .max(0) as usize
                + 1;
            Some(ObjPart {
                name: doc.object(*id)?.name.clone(),
                mesh,
                world: doc.world_transform(*id),
                // As far as faces name them, but not as far as a damaged
                // one says.
                slots: (0..slots.min(1 << 16))
                    .map(|slot| {
                        doc.material_id_at(*id, slot)
                            .and_then(|m| place.get(&m).copied())
                    })
                    .collect(),
            })
        })
        .collect()
}

/// An OBJ, and what goes beside it.
#[derive(Clone, Debug, Default)]
pub struct ObjPackage {
    pub text: String,
    /// The `.mtl` and its pictures, by path from the OBJ's folder.
    pub files: Vec<(String, Vec<u8>)>,
    pub notes: Vec<LossyNote>,
}

/// Writes parts where they stand, with the materials they wear in an `.mtl`
/// beside: `stem` is the OBJ's own name, which its files are named by.
pub fn write_obj_package(
    parts: &[ObjPart<'_>],
    materials: &[crate::ir::ImportMaterial],
    images: &[crate::ir::ImportImage],
    stem: &str,
    opts: ObjOptions,
) -> ObjPackage {
    let mut package = ObjPackage::default();
    let mut worn: Vec<usize> = parts
        .iter()
        .flat_map(|p| p.slots.iter().flatten().copied())
        .filter(|m| *m < materials.len())
        .collect();
    worn.sort_unstable();
    worn.dedup();

    let mut taken = std::collections::HashSet::new();
    let mut unique = |name: &str| {
        let base = crate::mtl::plain_name(name);
        let mut made = base.clone();
        let mut n = 1;
        // Without regard to case: a picture's name is a file's too.
        while !taken.insert(made.to_lowercase()) {
            n += 1;
            made = format!("{base}_{n}");
        }
        made
    };
    let material_names: AHashMap<usize, String> = worn
        .iter()
        .map(|m| (*m, unique(&materials[*m].name)))
        .collect();

    // Each picture they use, once: the ones there are, and after them the
    // roughness and the metal of each that packs the two.
    let wearing = || worn.iter().map(|m| &materials[*m]);
    let (amounts, greys) = crate::image_import::rough_and_metal(wearing(), images);
    let solid: Vec<f32> = wearing().map(|m| m.solidity(images).0).collect();
    let images: Vec<&crate::ir::ImportImage> = images.iter().chain(&greys).collect();
    let used: Vec<usize> = wearing()
        .zip(&amounts)
        .flat_map(|(m, [rough, metal])| {
            let its = [m.base_color_texture, m.emissive_texture, m.normal_texture];
            its.into_iter().chain([rough.1, metal.1])
        })
        .flatten()
        .collect();
    let mut pngs = crate::image_import::pngs_of(&images, used.iter().copied());
    let mut paths: Vec<Option<String>> = vec![None; images.len()];
    for i in used {
        let Some(png) = pngs.get_mut(i).and_then(Option::take) else {
            continue;
        };
        let file: String = unique(&images[i].name)
            .chars()
            .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
            .collect();
        let path = format!("{stem}_textures/{file}.png");
        package.files.push((path.clone(), png));
        paths[i] = Some(path);
    }
    let _ = writeln!(package.text, "# Written by Kreate");
    if !worn.is_empty() {
        let mut mtl = String::from("# Written by Kreate\n");
        for ((m, amounts), solid) in worn.iter().zip(&amounts).zip(solid) {
            crate::mtl::write(
                &mut mtl,
                &material_names[m],
                &materials[*m],
                solid,
                *amounts,
                &paths,
                &mut package.notes,
            );
        }
        let _ = writeln!(package.text, "mtllib {stem}.mtl");
        package
            .files
            .push((format!("{stem}.mtl"), mtl.into_bytes()));
    }

    let placed: Vec<MeshData> = parts
        .iter()
        .map(|p| crate::evaluate::placed(p.mesh, p.world))
        .collect();
    let meshes: Vec<(String, &MeshData)> = parts
        .iter()
        .zip(&placed)
        .map(|(p, mesh)| (p.name.clone(), mesh))
        .collect();
    write_meshes(&mut package.text, &meshes, opts, &|part, slot| {
        let slots = &parts[part].slots;
        if slots.iter().all(Option::is_none) {
            // No materials, only which faces go together: kept as names of
            // nothing, as `write_obj` keeps it.
            return slot.filter(|s| *s >= 0).map(|s| format!("slot{s}"));
        }
        let material = (*slots.get(usize::try_from(slot.unwrap_or(0)).ok()?)?)?;
        material_names.get(&material).cloned()
    });
    package
}

/// Every mesh, one after another, each face's material named by
/// `material(mesh, slot)`: no slot, for a mesh whose faces name none.
fn write_meshes(
    out: &mut String,
    meshes: &[(String, &MeshData)],
    opts: ObjOptions,
    material: &dyn Fn(usize, Option<i32>) -> Option<String>,
) {
    let inv =
        opts.axis.from_kreate() * glam::Mat3::from_diagonal(Vec3::splat(1.0 / opts.unit_scale));

    // OBJ indices are file-global and 1-based, so every mesh's indices are
    // offset by everything written before it.
    let mut v_base = 1usize;
    let mut vt_base = 1usize;

    // `usemtl` holds until the next, over an `o` as well.
    let mut worn = false;
    for (index, (name, mesh)) in meshes.iter().enumerate() {
        let _ = writeln!(out, "o {}", name.replace(['\r', '\n'], " "));
        for p in mesh.positions() {
            let p = inv * *p;
            let _ = writeln!(out, "v {} {} {}", fnum(p.x), fnum(p.y), fnum(p.z));
        }

        let uvs = mesh.attributes().get_f32x2(names::UV);
        if let Some(uvs) = uvs {
            for uv in uvs {
                let uv = UvOrigin::BottomLeft.from_kreate(*uv);
                let _ = writeln!(out, "vt {} {}", fnum(uv.x), fnum(uv.y));
            }
        }

        let smooth = mesh.attributes().get_bool(names::SHADE_SMOOTH);
        let mut last_smooth: Option<bool> = None;
        // Written even with no `.mtl` beside it. The names dangle, and every OBJ
        // reader copes with that; what would not be recoverable is the partition
        // itself, which is authored data. `usemtl` is also how the reader here
        // rebuilds `material_index`, so omitting it made export the one direction
        // that dropped materials.
        let materials = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        let mut last_slot: Option<Option<i32>> = None;
        for f in 0..mesh.num_faces() {
            let is_smooth = smooth.map(|s| s[f as usize]).unwrap_or(false);
            if last_smooth != Some(is_smooth) {
                let _ = writeln!(out, "s {}", if is_smooth { "1" } else { "off" });
                last_smooth = Some(is_smooth);
            }
            let slot = materials.map(|m| m[f as usize]);
            if last_slot != Some(slot) {
                last_slot = Some(slot);
                match material(index, slot) {
                    Some(name) => {
                        let _ = writeln!(out, "usemtl {name}");
                        worn = true;
                    }
                    // No material after one: said so, or the reader carries
                    // the one before over this face too.
                    None if worn => {
                        let _ = writeln!(out, "usemtl (null)");
                        worn = false;
                    }
                    None => {}
                }
            }
            out.push('f');
            let range = mesh.face_corner_range(f);
            for (k, &v) in mesh.face_verts(f).iter().enumerate() {
                if uvs.is_some() {
                    let _ = write!(
                        out,
                        " {}/{}",
                        v as usize + v_base,
                        range.start + k + vt_base
                    );
                } else {
                    let _ = write!(out, " {}", v as usize + v_base);
                }
            }
            out.push('\n');
        }

        v_base += mesh.num_verts() as usize;
        if let Some(uvs) = uvs {
            vt_base += uvs.len();
        }
    }
}

/// Formats a float compactly but losslessly enough for a round trip.
///
/// `{}` on an `f32` already round-trips through `parse::<f32>()`, and it avoids
/// the trailing-zero noise that a fixed precision would add to every coordinate
/// of a large file.
fn fnum(x: f32) -> String {
    if x == 0.0 {
        // Normalise -0.0, which would otherwise make byte-identical writes of
        // equal meshes differ.
        "0".to_string()
    } else {
        format!("{x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> ImportScene {
        parse_obj(text, ObjOptions::default()).expect("should parse")
    }

    /// Parses with no axis change, so tests can assert on raw coordinates.
    fn identity_opts() -> ObjOptions {
        ObjOptions {
            axis: AxisConvention::KREATE,
            unit_scale: 1.0,
        }
    }

    const QUAD: &str = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
f 1 2 3 4
";

    #[test]
    fn quad_stays_a_quad() {
        let scene = parse(QUAD);
        assert_eq!(scene.meshes.len(), 1);
        assert_eq!(scene.meshes[0].faces, vec![vec![0, 1, 2, 3]]);
    }

    #[test]
    fn ngon_is_not_triangulated() {
        let mut text = String::new();
        for i in 0..7 {
            let _ = writeln!(text, "v {i} 0 0");
        }
        text.push_str("f 1 2 3 4 5 6 7\n");
        let scene = parse(&text);
        assert_eq!(scene.meshes[0].faces[0].len(), 7);
    }

    #[test]
    fn all_four_index_forms_parse() {
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
vt 0 0
vt 1 0
vt 1 1
vn 0 0 1
f 1 2 3
f 1/1 2/2 3/3
f 1//1 2//1 3//1
f 1/1/1 2/2/1 3/3/1
";
        let scene = parse(text);
        assert_eq!(scene.meshes[0].faces.len(), 4);
        assert_eq!(scene.meshes[0].corner_uvs.as_ref().unwrap().len(), 12);
        assert_eq!(scene.meshes[0].corner_normals.as_ref().unwrap().len(), 12);
    }

    #[test]
    fn negative_indices_count_back_from_the_current_end() {
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
f -3 -2 -1
";
        assert_eq!(parse(text).meshes[0].faces, vec![vec![0, 1, 2]]);
    }

    #[test]
    fn objects_become_separate_meshes_with_compacted_vertices() {
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 5 0 0
v 6 0 0
v 6 1 0
o first
f 1 2 3
o second
f 4 5 6
";
        let scene = parse(text);
        assert_eq!(scene.meshes.len(), 2);
        assert_eq!(scene.meshes[0].name, "first");
        assert_eq!(scene.meshes[1].name, "second");
        // Each mesh keeps only its own vertices, renumbered from zero.
        assert_eq!(scene.meshes[1].positions.len(), 3);
        assert_eq!(scene.meshes[1].faces, vec![vec![0, 1, 2]]);
        assert_eq!(scene.meshes[1].positions[0], Vec3::new(5.0, 0.0, 0.0));
    }

    #[test]
    fn a_vertex_used_with_two_uvs_is_not_split() {
        // The whole point of the Corner domain. A triangulating importer would
        // duplicate vertex 1 here.
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 1
f 1/1 2/1 3/1
f 1/2 3/2 4/2
";
        let scene = parse(text);
        assert_eq!(scene.meshes[0].positions.len(), 4, "no vertex splitting");
        assert_eq!(scene.meshes[0].corner_uvs.as_ref().unwrap().len(), 6);
    }

    #[test]
    fn smoothing_groups_are_recorded_per_face() {
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
s 1
f 1 2 3
s off
f 1 3 4
";
        assert_eq!(parse(text).meshes[0].smoothing_groups, Some(vec![1, 0]));
    }

    #[test]
    fn a_face_with_no_material_after_one_with_a_material_stays_without() {
        let mut m = MeshData::from_faces(
            vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y],
            &[vec![0, 1, 2], vec![0, 2, 3]],
        );
        m.attributes_mut().insert(
            names::MATERIAL_INDEX,
            kreate_mesh::attribute::Domain::Face,
            kreate_mesh::attribute::AttrData::I32(std::sync::Arc::new(vec![0, -1])),
        );
        let text = write_obj(&[("m".into(), &m)], identity_opts());
        let scene = parse(&text);
        assert_eq!(scene.meshes[0].face_materials, Some(vec![0, -1]));
    }

    #[test]
    fn usemtl_assigns_face_materials() {
        let text = "\
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
usemtl red
f 1 2 3
usemtl blue
f 1 3 4
usemtl red
f 2 3 4
";
        let scene = parse(text);
        assert_eq!(scene.materials.len(), 2);
        assert_eq!(scene.materials[0].name, "red");
        assert_eq!(scene.meshes[0].face_materials, Some(vec![0, 1, 0]));
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let text = "\
# a comment
v 0 0 0   # trailing comment

v 1 0 0
v 1 1 0
f 1 2 3
";
        assert_eq!(parse(text).meshes[0].positions.len(), 3);
    }

    #[test]
    fn unknown_keywords_do_not_fail_the_parse() {
        let text = "\
mtllib scene.mtl
cstype bezier
deg 3
v 0 0 0
v 1 0 0
v 1 1 0
f 1 2 3
";
        let scene = parse(text);
        assert_eq!(scene.meshes[0].faces.len(), 1);
        assert!(scene
            .source
            .notes
            .iter()
            .any(|n| matches!(n, LossyNote::Unsupported { what } if what.contains("scene.mtl"))));
    }

    #[test]
    fn out_of_range_index_is_an_error_not_a_panic() {
        let text = "v 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 99\n";
        assert!(parse_obj(text, ObjOptions::default()).is_err());
    }

    #[test]
    fn zero_index_is_rejected() {
        let text = "v 0 0 0\nv 1 0 0\nv 1 1 0\nf 0 1 2\n";
        let e = parse_obj(text, ObjOptions::default()).unwrap_err();
        assert!(format!("{e}").contains("1-based"));
    }

    #[test]
    fn assumptions_are_recorded() {
        let scene = parse(QUAD);
        assert!(scene
            .source
            .notes
            .iter()
            .any(|n| matches!(n, LossyNote::AssumedAxisConvention { .. })));
        assert!(scene
            .source
            .notes
            .iter()
            .any(|n| matches!(n, LossyNote::AssumedUnitScale { .. })));
    }

    #[test]
    fn default_options_treat_obj_as_y_up() {
        // A vertex at the source's "up" must arrive at Kreate's +Z.
        let scene = parse("v 0 1 0\nv 1 1 0\nv 1 2 0\nf 1 2 3\n");
        let (meshes, _) = scene.into_mesh_data();
        assert!((meshes[0].1.positions()[0] - Vec3::Z).length() < 1e-6);
    }

    // --- round trip ---------------------------------------------------------

    fn roundtrip(mesh: &MeshData) -> MeshData {
        let text = write_obj(&[("m".into(), mesh)], identity_opts());
        let scene = parse_obj(&text, identity_opts()).expect("written OBJ should re-parse");
        let (out, _) = scene.into_mesh_data();
        out.into_iter().next().unwrap().1
    }

    #[test]
    fn cube_survives_a_round_trip_as_quads() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let back = roundtrip(&cube);
        back.assert_valid();
        assert_eq!(back.num_verts(), cube.num_verts());
        assert_eq!(back.num_faces(), cube.num_faces());
        assert_eq!(back.num_edges(), cube.num_edges());
        for f in 0..cube.num_faces() {
            assert_eq!(back.face_verts(f), cube.face_verts(f), "face {f}");
        }
        for (a, b) in back.positions().iter().zip(cube.positions()) {
            assert!((*a - *b).length() < 1e-5);
        }
    }

    #[test]
    fn ngon_caps_survive_a_round_trip() {
        let cyl = kreate_mesh::primitives::cylinder(1.0, 2.0, 16);
        let back = roundtrip(&cyl);
        back.assert_valid();
        assert_eq!(back.num_faces(), cyl.num_faces());
        assert_eq!(
            back.face_len(16),
            16,
            "cap must not be triangulated by the round trip"
        );
    }

    #[test]
    fn multiple_meshes_get_correct_global_index_offsets() {
        let a = kreate_mesh::primitives::cube(1.0);
        let b = kreate_mesh::primitives::plane(1.0);
        let text = write_obj(&[("a".into(), &a), ("b".into(), &b)], identity_opts());
        let scene = parse_obj(&text, identity_opts()).expect("re-parse");
        let (out, _) = scene.into_mesh_data();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].1.num_faces(), 6);
        assert_eq!(out[1].1.num_faces(), 1);
        // If the offset were wrong, `b` would reference `a`'s vertices and land
        // in the wrong place.
        assert!(out[1].1.bounds().size().length() < 2.0);
    }

    #[test]
    fn writing_is_deterministic() {
        let m = kreate_mesh::primitives::uv_sphere(1.0, 8, 4);
        let a = write_obj(&[("m".into(), &m)], identity_opts());
        let b = write_obj(&[("m".into(), &m)], identity_opts());
        assert_eq!(a, b, "identical meshes must produce byte-identical files");
    }

    #[test]
    fn axis_conversion_roundtrips_through_the_file() {
        // Import assumes Y-up and export must undo it, or every save-load cycle
        // would rotate the model.
        let m = kreate_mesh::primitives::cube(2.0);
        let opts = ObjOptions::default(); // Y-up
        let text = write_obj(&[("m".into(), &m)], opts);
        let (out, _) = parse_obj(&text, opts).unwrap().into_mesh_data();
        for (a, b) in out[0].1.positions().iter().zip(m.positions()) {
            assert!((*a - *b).length() < 1e-5, "{a} != {b}");
        }
    }

    #[test]
    fn vertex_colours_on_v_lines_are_read_as_display_colour() {
        let scene = parse("v 0 0 0 1 0 0\nv 1 0 0 0 1 0\nv 1 1 0 0.5 0.5 0.5\nf 1 2 3\n");
        let colours = scene.meshes[0].corner_colors.as_ref().expect("colours");
        assert_eq!(colours[0], glam::Vec4::new(1.0, 0.0, 0.0, 1.0));
        assert_eq!(colours[1], glam::Vec4::new(0.0, 1.0, 0.0, 1.0));
        assert!((colours[2].x - 0.214).abs() < 0.01, "{}", colours[2]);
        // And none where the file gives none.
        assert!(parse("v 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\n").meshes[0]
            .corner_colors
            .is_none());
    }

    /// Twice the volume a closed mesh holds: below nothing when it is inside
    /// out.
    fn volume(mesh: &MeshData) -> f32 {
        let p = mesh.positions();
        (0..mesh.num_faces())
            .flat_map(|f| {
                let ring = mesh.face_verts(f).to_vec();
                (1..ring.len() - 1)
                    .map(move |i| [ring[0], ring[i], ring[i + 1]])
                    .collect::<Vec<_>>()
            })
            .map(|[a, b, c]| p[a as usize].dot(p[b as usize].cross(p[c as usize])))
            .sum()
    }

    #[test]
    fn a_mirrored_part_is_written_the_right_way_out() {
        let cube = kreate_mesh::primitives::cube(2.0);
        let part = ObjPart {
            name: "Left".into(),
            mesh: &cube,
            world: glam::DAffine3::from_scale(glam::DVec3::new(-1.0, 1.0, 1.0)),
            slots: Vec::new(),
        };
        let package = write_obj_package(&[part], &[], &[], "left", identity_opts());
        assert!(package.files.is_empty(), "no materials, so no .mtl");
        let read = parse_obj(&package.text, identity_opts()).unwrap();
        let (meshes, _) = read.into_mesh_data();
        assert!(volume(&cube) > 0.0);
        assert!(
            volume(&meshes[0].1) > 0.0,
            "the mirrored cube is inside out"
        );
    }

    #[test]
    fn materials_and_their_pictures_come_back_from_beside_the_file() {
        let cube = kreate_mesh::primitives::cube(1.0);
        let picture = crate::ir::ImportImage {
            name: "bark #1".into(),
            width: 2,
            height: 1,
            pixels: vec![200, 100, 50, 255, 10, 20, 30, 0],
        };
        let materials = [
            crate::ir::ImportMaterial {
                name: "Unused".into(),
                ..Default::default()
            },
            crate::ir::ImportMaterial {
                name: "Oak bark".into(),
                base_color: [1.0, 1.0, 1.0, 1.0],
                base_color_texture: Some(0),
                alpha_clip: Some(0.5),
                metallic: 0.25,
                roughness: 0.75,
                emissive: Vec3::new(0.5, 1.0, 0.0),
                emissive_strength: 3.0,
                ior: 1.33,
                ..Default::default()
            },
        ];
        let part = ObjPart {
            name: "Trunk".into(),
            mesh: &cube,
            world: glam::DAffine3::IDENTITY,
            slots: vec![Some(1)],
        };
        let package = write_obj_package(&[part], &materials, &[picture], "tree", identity_opts());
        assert!(package.text.contains("mtllib tree.mtl"), "{}", package.text);
        let files: std::collections::HashMap<String, Vec<u8>> = package.files.into_iter().collect();
        assert_eq!(files.len(), 2, "{:?}", files.keys());
        let read = parse_obj_beside(&package.text, identity_opts(), &Default::default(), &|n| {
            files.get(n).cloned()
        })
        .unwrap();
        assert!(!read
            .source
            .notes
            .iter()
            .any(|n| matches!(n, LossyNote::Unsupported { .. })));
        assert_eq!(read.materials.len(), 1, "{:?}", read.materials);
        let m = &read.materials[0];
        assert_eq!(m.name, "Oak_bark");
        assert_eq!((m.metallic, m.roughness, m.ior), (0.25, 0.75, 1.33));
        assert_eq!(m.alpha_clip, Some(0.5));
        assert!((m.emissive * m.emissive_strength - Vec3::new(1.5, 3.0, 0.0)).length() < 1e-5);
        let image = &read.images[m.base_color_texture.expect("its picture")];
        assert_eq!(image.pixels, [200, 100, 50, 255, 10, 20, 30, 0]);
    }

    fn png(pixels: &[[u8; 4]]) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_raw(pixels.len() as u32, 1, pixels.concat())
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn roughness_and_metal_have_a_picture_each() {
        let cube = kreate_mesh::primitives::cube(1.0);
        let packed = crate::ir::ImportImage {
            name: "steel".into(),
            width: 2,
            height: 1,
            pixels: vec![0, 200, 255, 255, 0, 100, 0, 255],
        };
        let material = crate::ir::ImportMaterial {
            name: "Steel".into(),
            roughness: 0.5,
            metallic: 1.0,
            metallic_roughness_texture: Some(0),
            ..Default::default()
        };
        let part = ObjPart {
            name: "Bar".into(),
            mesh: &cube,
            world: glam::DAffine3::IDENTITY,
            slots: vec![Some(0)],
        };
        let package = write_obj_package(&[part], &[material], &[packed], "bar", identity_opts());
        assert!(package.notes.is_empty(), "{:?}", package.notes);
        let files: std::collections::HashMap<String, Vec<u8>> = package.files.into_iter().collect();
        let mtl = String::from_utf8(files["bar.mtl"].clone()).unwrap();
        assert!(
            mtl.contains("map_Pr bar_textures/steel_roughness.png"),
            "{mtl}"
        );
        assert!(mtl.contains("map_Pm bar_textures/steel_metal.png"), "{mtl}");
        let read = parse_obj_beside(&package.text, identity_opts(), &Default::default(), &|n| {
            files.get(n).cloned()
        })
        .unwrap();
        let m = &read.materials[0];
        assert_eq!((m.roughness, m.metallic), (1.0, 1.0));
        let both = &read.images[m.metallic_roughness_texture.expect("both")];
        assert_eq!(both.pixels, [255, 100, 255, 255, 255, 50, 0, 255]);
    }

    #[test]
    fn a_library_s_pictures_lie_and_are_cut_as_it_means_them() {
        // Three by two times over the square, and a leaf on a card whose
        // shape is only in its picture's opacity.
        let library = "newmtl Tiles\nmap_Kd -s 3 2 1 -o 0.5 0 0 tiles.png\nKe 0 0 0\n\
                       newmtl Leaf\nmap_Kd leaf.png\nmap_Ke -s 9 9 9 glow.png\n";
        let square = |name: &str| format!("usemtl {name}\nf 1/1 2/2 3/3 4/4\n");
        let text = format!(
            "mtllib m.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n{}{}",
            square("Tiles"),
            square("Leaf")
        );
        let (solid, clear) = ([9, 8, 7, 255], [0, 0, 0, 0]);
        let read = parse_obj_beside(&text, identity_opts(), &Default::default(), &|n| match n {
            "m.mtl" => Some(library.into()),
            "tiles.png" => Some(png(&[solid, solid])),
            "leaf.png" => Some(png(&[solid, clear])),
            "glow.png" => Some(png(&[[255; 4]])),
            _ => None,
        })
        .unwrap();
        let uvs = read.meshes[0].corner_uvs.as_ref().unwrap();
        assert_eq!(uvs[0], Vec2::new(0.5, 0.0));
        assert_eq!(uvs[2], Vec2::new(3.5, 2.0));
        assert_eq!(uvs[6], Vec2::ONE, "the leaf's own");
        let find = |name: &str| read.materials.iter().find(|m| m.name == name).unwrap();
        assert_eq!(find("Tiles").alpha_clip, None);
        assert_eq!(find("Leaf").alpha_clip, Some(0.5));
        // A glow that lies another way than the leaf would light the wrong
        // places: left out, and said.
        assert_eq!(find("Leaf").emissive_texture, None);
        assert_eq!(find("Leaf").emissive, Vec3::ZERO);
        let said = |n: &LossyNote| {
            matches!(n, LossyNote::Unsupported { what }
            if what.contains("emission map lies"))
        };
        assert!(
            read.source.notes.iter().any(said),
            "{:?}",
            read.source.notes
        );
    }

    /// A library as another program writes it.
    const LIBRARY: &str = "\
newmtl Steel #2
Kd 0.2 0.4 0.6
Ns 250
d 0.5
newmtl Leaf
Kd 0 0 0
map_Kd -s 1 1 1 my leaf.png
map_d mask.png
map_Bump -bm 0.3 bumps.png
";

    #[test]
    fn a_library_of_another_program_is_read() {
        let text = "mtllib my parts.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nusemtl Steel #2\nf 1 2 3\nusemtl Leaf\nf 3 2 1\n";
        let read = parse_obj_beside(text, identity_opts(), &Default::default(), &|n| match n {
            "my parts.mtl" => Some(LIBRARY.into()),
            "my leaf.png" => Some(png(&[[9, 8, 7, 255], [6, 5, 4, 255]])),
            "mask.png" => Some(png(&[[255, 255, 255, 255], [0, 0, 0, 255]])),
            "bumps.png" => Some(png(&[[10, 10, 10, 255], [90, 90, 90, 255]])),
            _ => None,
        })
        .unwrap();
        let find = |name: &str| read.materials.iter().find(|m| m.name == name).unwrap();
        let steel = find("Steel #2");
        assert_eq!(steel.base_color, [0.2, 0.4, 0.6, 0.5]);
        assert!((steel.roughness - 0.5).abs() < 1e-6);
        // The picture in place of the black, and the mask in its alpha.
        let leaf = find("Leaf");
        assert_eq!(leaf.base_color, [1.0; 4]);
        assert_eq!(leaf.alpha_clip, Some(0.5));
        let image = &read.images[leaf.base_color_texture.unwrap()];
        assert_eq!(image.pixels, [9, 8, 7, 255, 6, 5, 4, 0]);
        // A height map is not a map of directions: said, and left.
        assert_eq!(leaf.normal_texture, None);
        assert!(
            read.source.notes.iter().any(|n| matches!(n,
                LossyNote::Unsupported { what } if what.contains("height map"))),
            "{:?}",
            read.source.notes
        );
    }
}
