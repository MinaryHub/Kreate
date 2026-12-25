//! URDF: a robot as ROS describes it — links, the joints between them, and
//! the meshes and shapes each link looks like.
//!
//! # What a robot becomes
//!
//! A tree of empties, which is what a URDF is. Each link is an empty named
//! after it; each joint is an empty between its parent link and its child,
//! where the joint's origin puts it — **turned so that the joint's axis is
//! its local Z**. So a revolute joint moves by turning its empty about its
//! own Z, and a prismatic one by sliding it along its own Z: the robot is
//! posed in Kreate the way it moves, one rotation per joint, and the child
//! link sits back in the frame the file gave it. A fixed joint is an empty
//! that is never meant to move.
//!
//! A link's visuals are children of its empty, each where its own origin
//! says: a mesh file (STL, OBJ, COLLADA, glTF, PLY) read and put in place, or
//! a box, a cylinder or a sphere made here. A visual's material — a colour by
//! name or given in place — goes on a mesh that brings none of its own.
//!
//! URDF is Z up and in metres, as Kreate is, so nothing is converted; a mesh
//! file is read in its own axes and units where it says what they are (glTF,
//! COLLADA) and taken as metres and Z up where it does not (STL, OBJ), as ROS
//! takes them.
//!
//! # What else is kept
//!
//! Each joint's kind, limits, effort, velocity and the joint it mimics, and
//! each link's inertia, ride on their objects (`kreate_scene::robot`), so a
//! robot is posed within its limits and written back out whole. Collision
//! shapes come in as hidden meshes under their link, for the same reason.
//!
//! The `<gazebo>` and `<transmission>` blocks are not read, and said. A mesh
//! that cannot be found is a note, not a failure: the rest of the robot
//! still comes in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use kreate_math::{Quat, Vec3};

use crate::ir::{
    ImportMaterial, ImportMesh, ImportNode, ImportScene, ImportTransform, LossyNote, SourceMetadata,
};
use crate::xml::{self, Element};
use kreate_scene::robot::{Inertial, Joint, JointKind, Mimic, RobotPart};

/// Why a robot description could not be read at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrdfError(pub String);

impl std::fmt::Display for UrdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "URDF: {}", self.0)
    }
}

impl std::error::Error for UrdfError {}

/// Reads a mesh file a visual names, already resolved to a path: the part,
/// in Kreate's axes and metres.
pub type LoadPart<'a> = dyn Fn(&Path) -> Result<ImportScene, String> + 'a;

/// A robot from its description. `base` is the folder the file is in, which
/// relative mesh paths and `package://` paths are found from; `load` reads a
/// mesh file.
pub fn parse_urdf(text: &str, base: &Path, load: &LoadPart<'_>) -> Result<ImportScene, UrdfError> {
    let root = xml::parse(text).map_err(|e| UrdfError(e.to_string()))?;
    if root.name != "robot" {
        return Err(UrdfError(format!(
            "the file is a `<{}>`, not a `<robot>`",
            root.name
        )));
    }
    let mut scene = ImportScene::new(SourceMetadata::new("urdf"));
    scene.source.generator = root.attr("name").map(|n| format!("robot `{n}`"));

    // Materials by name, as the robot declares them at its top.
    let mut named: HashMap<String, usize> = HashMap::new();
    for m in root.all("material") {
        if let Some(material) = material_of(m) {
            let name = material.name.clone();
            named.insert(name, scene.materials.len());
            scene.materials.push(material);
        }
    }

    let links: Vec<&Element> = root.all("link").collect();
    let joints: Vec<&Element> = root.all("joint").collect();
    if links.is_empty() {
        return Err(UrdfError("the robot has no links".into()));
    }
    // Which joint each link hangs from.
    let mut parent_joint: HashMap<&str, &Element> = HashMap::new();
    for j in &joints {
        if let Some(child) = j.child("child").and_then(|c| c.attr("link")) {
            parent_joint.insert(child, j);
        }
    }
    let by_name: HashMap<&str, &Element> = links
        .iter()
        .filter_map(|l| Some((l.attr("name")?, *l)))
        .collect();

    // Links placed from the roots down, so a parent is always made first.
    let mut link_node: HashMap<String, usize> = HashMap::new();
    let mut parts: HashMap<PathBuf, ImportScene> = HashMap::new();
    let mut queue: Vec<&str> = links
        .iter()
        .filter_map(|l| l.attr("name"))
        .filter(|n| !parent_joint.contains_key(n))
        .collect();
    if queue.is_empty() {
        return Err(UrdfError(
            "every link hangs from a joint: the tree has no root".into(),
        ));
    }
    let mut placed = 0;
    while let Some(name) = queue.pop() {
        if link_node.contains_key(name) || placed > links.len() {
            continue;
        }
        placed += 1;
        let Some(link) = by_name.get(name) else {
            scene.source.notes.push(LossyNote::Unsupported {
                what: format!("a joint names a link `{name}` the robot does not have"),
            });
            continue;
        };
        // The joint it hangs from, between its parent's empty and its own.
        let mut parent = None;
        let mut link_transform = ImportTransform::default();
        if let Some(j) = parent_joint.get(name) {
            let parent_link = j.child("parent").and_then(|p| p.attr("link")).unwrap_or("");
            let mut joint = ImportNode::new(j.attr("name").unwrap_or("joint"));
            joint.parent = link_node.get(parent_link).copied();
            let origin = origin_of(j);
            let kind = j.attr("type").unwrap_or("fixed");
            let moves = matches!(kind, "revolute" | "continuous" | "prismatic");
            let axis = j
                .child("axis")
                .and_then(|a| a.attr("xyz"))
                .map(vec3)
                .and_then(|a| a.try_normalize())
                .unwrap_or(Vec3::X);
            // The joint's axis turned onto its local Z, and turned back for
            // the link: rotating the joint about Z is moving the joint.
            let align = if moves {
                Quat::from_rotation_arc(Vec3::Z, axis)
            } else {
                Quat::IDENTITY
            };
            joint.transform = ImportTransform {
                translation: origin.translation,
                rotation: (origin.rotation * align).normalize(),
                scale: Vec3::ONE,
            };
            link_transform.rotation = align.inverse();
            if kind == "floating" || kind == "planar" {
                scene.source.notes.push(LossyNote::Unsupported {
                    what: format!(
                        "joint `{}` is {kind}: it is an empty to move by hand",
                        joint.name
                    ),
                });
            }
            let limit = j.child("limit");
            let attr = |name: &str| {
                limit
                    .and_then(|l| l.attr(name))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            let dynamics = j.child("dynamics");
            let dyn_attr = |name: &str| {
                dynamics
                    .and_then(|d| d.attr(name))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            joint.robot = Some(RobotPart::Joint(Joint {
                kind: JointKind::from_tag(kind).unwrap_or_default(),
                lower: attr("lower"),
                upper: attr("upper"),
                effort: attr("effort"),
                velocity: attr("velocity"),
                damping: dyn_attr("damping"),
                friction: dyn_attr("friction"),
                mimic: j.child("mimic").and_then(|m| {
                    Some(Mimic {
                        joint: m.attr("joint")?.to_string(),
                        multiplier: m
                            .attr("multiplier")
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(1.0),
                        offset: m
                            .attr("offset")
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0.0),
                    })
                }),
                ..Joint::default()
            }));
            parent = Some(scene.nodes.len());
            scene.nodes.push(joint);
        }
        let mut node = ImportNode::new(name);
        node.parent = parent;
        node.transform = link_transform;
        node.robot = Some(RobotPart::Link {
            inertial: link.child("inertial").map(|i| {
                let o = origin_of(i);
                let inertia = i.child("inertia");
                let get = |n: &str| {
                    inertia
                        .and_then(|x| x.attr(n))
                        .and_then(|v| v.trim().parse::<f64>().ok())
                        .unwrap_or(0.0)
                };
                Inertial {
                    origin: kreate_math::DTransform {
                        translation: o.translation.as_dvec3(),
                        rotation: o.rotation.as_dquat(),
                        scale: kreate_math::DVec3::ONE,
                    },
                    mass: i
                        .child("mass")
                        .and_then(|m| m.attr("value"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0.0),
                    inertia: [
                        get("ixx"),
                        get("ixy"),
                        get("ixz"),
                        get("iyy"),
                        get("iyz"),
                        get("izz"),
                    ],
                }
            }),
        });
        let at = scene.nodes.len();
        scene.nodes.push(node);
        link_node.insert(name.to_string(), at);

        for (k, visual) in link.all("visual").enumerate() {
            add_visual(
                &mut scene, visual, name, k, at, &named, base, load, &mut parts, false,
            );
        }
        for (k, collision) in link.all("collision").enumerate() {
            add_visual(
                &mut scene, collision, name, k, at, &named, base, load, &mut parts, true,
            );
        }
        // Its children next.
        for j in &joints {
            if j.child("parent").and_then(|p| p.attr("link")) == Some(name) {
                if let Some(child) = j.child("child").and_then(|c| c.attr("link")) {
                    queue.push(child);
                }
            }
        }
    }
    if root.child("transmission").is_some() || root.child("gazebo").is_some() {
        scene.source.notes.push(LossyNote::Unsupported {
            what: "transmissions and simulator settings are not read".into(),
        });
    }
    Ok(scene)
}

/// A file's robot, its meshes read from beside it.
pub fn parse_urdf_file(path: &Path, load: &LoadPart<'_>) -> Result<ImportScene, UrdfError> {
    let text = std::fs::read_to_string(path).map_err(|e| UrdfError(format!("cannot read: {e}")))?;
    let base = path.parent().unwrap_or(Path::new("."));
    parse_urdf(&text, base, load)
}

#[allow(clippy::too_many_arguments)]
fn add_visual(
    scene: &mut ImportScene,
    visual: &Element,
    link: &str,
    index: usize,
    under: usize,
    named: &HashMap<String, usize>,
    base: &Path,
    load: &LoadPart<'_>,
    parts: &mut HashMap<PathBuf, ImportScene>,
    collision: bool,
) {
    let Some(geometry) = visual.child("geometry") else {
        return;
    };
    let what = if collision { "collision" } else { "visual" };
    let mut node = ImportNode::new(visual.attr("name").map(str::to_string).unwrap_or_else(|| {
        if index == 0 {
            format!("{link}_{what}")
        } else {
            format!("{link}_{what}_{index}")
        }
    }));
    node.parent = Some(under);
    node.transform = origin_of(visual);
    if collision {
        node.robot = Some(RobotPart::Collision);
        node.hidden = true;
    }
    // Its material: one by name, or one given in place.
    let material = visual.child("material").and_then(|m| {
        if let Some(own) =
            material_of(m).filter(|_| m.child("color").is_some() || m.child("texture").is_some())
        {
            scene.materials.push(own);
            Some(scene.materials.len() - 1)
        } else {
            m.attr("name").and_then(|n| named.get(n).copied())
        }
    });
    let shape = |mesh: kreate_mesh::MeshData, name: &str| -> ImportScene {
        let mut part = ImportScene::new(SourceMetadata::new("urdf"));
        part.meshes.push(ImportMesh {
            name: name.to_string(),
            positions: mesh.positions().to_vec(),
            faces: mesh.faces().map(<[u32]>::to_vec).collect(),
            ..ImportMesh::default()
        });
        part
    };
    let part = if let Some(b) = geometry.child("box") {
        let size = b.attr("size").map(vec3).unwrap_or(Vec3::ONE);
        let mut m = kreate_mesh::primitives::cube(1.0);
        for p in m.positions_mut() {
            *p *= size;
        }
        Some(shape(m, "box"))
    } else if let Some(c) = geometry.child("cylinder") {
        let r = number(c.attr("radius"), 0.5);
        let l = number(c.attr("length"), 1.0);
        Some(shape(
            kreate_mesh::primitives::cylinder(r, l, 32),
            "cylinder",
        ))
    } else if let Some(s) = geometry.child("sphere") {
        let r = number(s.attr("radius"), 0.5);
        Some(shape(
            kreate_mesh::primitives::uv_sphere(r, 32, 16),
            "sphere",
        ))
    } else if let Some(m) = geometry.child("mesh") {
        let filename = m.attr("filename").unwrap_or("");
        if let Some(scale) = m.attr("scale") {
            node.transform.scale = vec3(scale);
        }
        match resolve(filename, base) {
            Some(path) => {
                let read = match parts.get(&path) {
                    Some(p) => Ok(p.clone()),
                    None => load(&path).inspect(|p| {
                        parts.insert(path.clone(), p.clone());
                    }),
                };
                match read {
                    Ok(p) => Some(p),
                    Err(why) => {
                        scene.source.notes.push(LossyNote::Unsupported {
                            what: format!("link `{link}`: `{filename}` could not be read: {why}"),
                        });
                        None
                    }
                }
            }
            None => {
                scene.source.notes.push(LossyNote::Unsupported {
                    what: format!("link `{link}`: `{filename}` was not found"),
                });
                None
            }
        }
    } else {
        None
    };
    let at = scene.nodes.len();
    scene.nodes.push(node);
    let Some(mut part) = part else { return };
    if collision {
        for n in &mut part.nodes {
            n.hidden = true;
        }
    }
    // The visual's colour, on what has none of its own.
    if let Some(material) = material {
        let local = part.materials.len();
        part.materials.push(scene.materials[material].clone());
        for mesh in &mut part.meshes {
            let bare = mesh
                .face_materials
                .as_ref()
                .is_none_or(|f| f.iter().all(|m| *m < 0));
            if bare {
                mesh.face_materials = Some(vec![local as i32; mesh.faces.len()]);
            }
        }
    }
    let tops = scene.graft(part, Some(at));
    if collision {
        // A part with no hierarchy got a node a mesh; hidden too.
        for t in tops {
            scene.nodes[t].hidden = true;
        }
    }
}

/// Where a mesh file is: beside the description, under a ROS package found
/// by walking up from it (or on `ROS_PACKAGE_PATH`), or a `file://` path.
pub fn resolve(filename: &str, base: &Path) -> Option<PathBuf> {
    // Looking is enough to be signed in to a share: see `scene_file::Named`.
    let bare = filename.strip_prefix("file://").unwrap_or(filename);
    if !crate::scene_file::stays_here(base, bare) {
        return None;
    }
    if let Some(path) = filename.strip_prefix("file://") {
        let p = PathBuf::from(path);
        return p.is_file().then_some(p);
    }
    if let Some(rest) = filename.strip_prefix("package://") {
        let (package, inside) = rest.split_once('/')?;
        // Each is joined to a folder below, which a share's path replaces.
        if ![package, inside]
            .iter()
            .all(|part| crate::scene_file::stays_here(base, part))
        {
            return None;
        }
        let mut roots: Vec<PathBuf> = base.ancestors().map(Path::to_path_buf).collect();
        if let Some(paths) = std::env::var_os("ROS_PACKAGE_PATH") {
            roots.extend(std::env::split_paths(&paths));
        }
        for root in roots {
            // The package as a folder here, or this folder the package.
            let candidates = [
                root.join(package).join(inside),
                root.file_name()
                    .filter(|n| n.to_string_lossy() == package)
                    .map(|_| root.join(inside))
                    .unwrap_or_default(),
            ];
            let here = |c: &Path| crate::scene_file::stays_here(&root, &c.to_string_lossy());
            if let Some(found) = candidates.into_iter().find(|c| here(c) && c.is_file()) {
                return Some(found);
            }
        }
        // A copy that kept the files and lost the package: beside the file.
        let beside = base.join(inside);
        return beside.is_file().then_some(beside);
    }
    let p = base.join(filename);
    if p.is_file() {
        return Some(p);
    }
    // Case differs on a case-sensitive disk: `pelvis.stl` for `pelvis.STL`.
    let dir = p.parent()?;
    let want = p.file_name()?.to_string_lossy().to_lowercase();
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|e| {
            e.file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase() == want)
        })
}

/// An element's `<origin xyz rpy>`: roll, pitch and yaw about the fixed X,
/// Y and Z axes, in that order.
fn origin_of(e: &Element) -> ImportTransform {
    let Some(o) = e.child("origin") else {
        return ImportTransform::default();
    };
    let xyz = o.attr("xyz").map(vec3).unwrap_or(Vec3::ZERO);
    let rpy = o.attr("rpy").map(vec3).unwrap_or(Vec3::ZERO);
    ImportTransform {
        translation: xyz,
        rotation: Quat::from_euler(kreate_math::glam::EulerRot::ZYX, rpy.z, rpy.y, rpy.x),
        scale: Vec3::ONE,
    }
}

fn material_of(m: &Element) -> Option<ImportMaterial> {
    let mut out = ImportMaterial {
        name: m.attr("name").unwrap_or("material").to_string(),
        ..ImportMaterial::default()
    };
    if let Some(rgba) = m.child("color").and_then(|c| c.attr("rgba")) {
        let v = xml::numbers(rgba);
        if v.len() >= 3 {
            out.base_color = [
                v[0] as f32,
                v[1] as f32,
                v[2] as f32,
                v.get(3).copied().unwrap_or(1.0) as f32,
            ];
        }
    }
    Some(out)
}

fn vec3(text: &str) -> Vec3 {
    let v = xml::numbers(text);
    Vec3::new(
        v.first().copied().unwrap_or(0.0) as f32,
        v.get(1).copied().unwrap_or(0.0) as f32,
        v.get(2).copied().unwrap_or(0.0) as f32,
    )
}

fn number(text: Option<&str>, default: f32) -> f32 {
    text.and_then(|t| t.trim().parse().ok()).unwrap_or(default)
}

// --- writing ---------------------------------------------------------------------

/// A robot written out: the description, and its mesh files by the path
/// the description names them by (`meshes/…stl`, beside it).
pub struct WrittenRobot {
    pub urdf: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub notes: Vec<LossyNote>,
}

/// Options controlling URDF export (`package://` URIs, GLB visual meshes, and
/// verbatim `<gazebo>`/`<transmission>`/`<sensor>` blocks).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrdfExportOptions {
    /// When set (e.g. `"my_robot_description"`), mesh filenames are written as
    /// `package://<prefix>/meshes/...` instead of relative `meshes/...`.
    pub package_prefix: Option<String>,
    /// Export visual meshes as `.glb` (preserving materials/UVs) while keeping
    /// collision meshes as lightweight `.stl`.
    pub visual_as_glb: bool,
    /// Raw XML extension blocks (`<gazebo>`, `<transmission>`, `<sensor>`) to
    /// preserve verbatim inside `<robot>` on round-trip.
    pub extra_xml: Vec<String>,
}

/// Extracts top-level `<gazebo>`, `<transmission>`, and `<sensor>` blocks from
/// a URDF document verbatim so they can be re-emitted on export without loss.
pub fn extract_urdf_extras(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tag in ["gazebo", "transmission", "sensor"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut cursor = 0usize;
        while let Some(rel) = text[cursor..].find(&open) {
            let start = cursor + rel;
            let after_open = start + open.len();
            // Ensure tag name boundary (whitespace, '>', or '/').
            let boundary = text
                .as_bytes()
                .get(after_open)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
            if !boundary {
                cursor = after_open;
                continue;
            }
            if let Some(gt) = text[after_open..].find('>') {
                let open_end = after_open + gt + 1;
                if text[..open_end].ends_with("/>") {
                    out.push(text[start..open_end].trim().to_string());
                    cursor = open_end;
                    continue;
                }
                if let Some(cl) = text[open_end..].find(&close) {
                    let block_end = open_end + cl + close.len();
                    out.push(text[start..block_end].trim().to_string());
                    cursor = block_end;
                    continue;
                }
            }
            break;
        }
    }
    out
}

/// The document as a robot description.
///
/// A robot that came in from one goes back out as it was — its links, its
/// joints with their limits, dynamics, and mimic links, its links' inertia,
/// visual and collision meshes with their colours — at rest, whatever pose
/// it is in now. A document that is not a robot is written as one: every
/// object a link, fixed to its parent, under one `base_link`.
pub fn write_urdf(doc: &kreate_scene::Document, robot_name: &str) -> WrittenRobot {
    write_urdf_with_options(doc, robot_name, &UrdfExportOptions::default())
}

/// [`write_urdf`] with full ROS/Gazebo export options (`package://` URIs, GLB
/// visual meshes, and preserved `<gazebo>`/`<transmission>`/`<sensor>` XML).
pub fn write_urdf_with_options(
    doc: &kreate_scene::Document,
    robot_name: &str,
    opts: &UrdfExportOptions,
) -> WrittenRobot {
    use kreate_scene::document::{ObjectData, ObjectId};
    use kreate_scene::robot::RobotPart;
    use std::fmt::Write as _;

    let mut notes = Vec::new();
    let objects: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
    let part = |id: ObjectId| doc.object(id).and_then(|o| o.robot.clone());
    // Where an object would be with every joint at rest.
    let rest_world = |id: ObjectId| -> kreate_math::DAffine3 {
        let mut chain = Vec::new();
        let mut at = Some(id);
        while let Some(i) = at {
            if chain.len() > objects.len() {
                break;
            }
            chain.push(i);
            at = doc.object(i).and_then(|o| o.parent);
        }
        let mut world = kreate_math::DAffine3::IDENTITY;
        for i in chain.into_iter().rev() {
            let Some(o) = doc.object(i) else { continue };
            let local = match &o.robot {
                Some(RobotPart::Joint(j)) => j.rest,
                _ => o.transform,
            };
            world = world * o.parent_inverse * local.to_affine();
        }
        world
    };
    // A link's or a joint's frame: where it is and how it is turned. URDF has
    // nowhere to put a scale but on a mesh, so a link's own is left out of its
    // frame and lands there.
    let rest_frame = |id: ObjectId| -> kreate_math::DAffine3 {
        let (_, rotation, translation) = rest_world(id).to_scale_rotation_translation();
        kreate_math::DAffine3::from_rotation_translation(rotation, translation)
    };
    let robot_doc = objects
        .iter()
        .any(|id| matches!(part(*id), Some(RobotPart::Link { .. })));
    // The links, and each object's link: the nearest link at or above it.
    let is_link = |id: ObjectId| {
        if robot_doc {
            matches!(part(id), Some(RobotPart::Link { .. }))
        } else {
            !matches!(
                doc.object(id).map(|o| &o.data),
                Some(ObjectData::Light(_) | ObjectData::Camera(_))
            )
        }
    };
    let link_of = |id: ObjectId| -> Option<ObjectId> {
        let mut at = Some(id);
        for _ in 0..=objects.len() {
            let i = at?;
            if is_link(i) {
                return Some(i);
            }
            at = doc.object(i).and_then(|o| o.parent);
        }
        None
    };
    let links: Vec<ObjectId> = objects.iter().copied().filter(|id| is_link(*id)).collect();
    // Names, unique: a URDF names links and joints, and two the same is an
    // error to every reader.
    let mut taken = std::collections::HashSet::new();
    let mut unique = |name: &str| -> String {
        let base: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let base = if base.is_empty() {
            "part".to_string()
        } else {
            base
        };
        let mut n = base.clone();
        let mut k = 1;
        while !taken.insert(n.clone()) {
            k += 1;
            n = format!("{base}_{k}");
        }
        n
    };
    let link_name: std::collections::HashMap<ObjectId, String> = links
        .iter()
        .map(|id| {
            (
                *id,
                unique(&doc.object(*id).map(|o| o.name.clone()).unwrap_or_default()),
            )
        })
        .collect();
    let parent_link = |id: ObjectId| doc.object(id).and_then(|o| o.parent).and_then(link_of);
    let roots: Vec<ObjectId> = links
        .iter()
        .copied()
        .filter(|l| parent_link(*l).is_none())
        .collect();
    let base = if roots.len() == 1 {
        None
    } else {
        Some(unique("base_link"))
    };
    // The joint object between a link and the one above it, if the robot has
    // one.
    let joint_of = |link: ObjectId| -> Option<ObjectId> {
        let parent = parent_link(link);
        let mut at = doc.object(link).and_then(|o| o.parent);
        while let Some(i) = at.filter(|i| Some(*i) != parent) {
            if matches!(part(i), Some(RobotPart::Joint(_))) {
                return Some(i);
            }
            at = doc.object(i).and_then(|o| o.parent);
        }
        None
    };
    // Every joint named before any is written: one may follow a joint that
    // comes after it, by the name it goes out under.
    let joint_name: std::collections::HashMap<ObjectId, String> = links
        .iter()
        .filter(|link| parent_link(**link).is_some() || base.is_some())
        .filter_map(|link| joint_of(*link))
        .map(|id| {
            (
                id,
                unique(&doc.object(id).map(|o| o.name.clone()).unwrap_or_default()),
            )
        })
        .collect();

    // A link's mass, centre of mass and inertia about it in the link's
    // frame, from the closed visual meshes it holds and their densities:
    // each one's about its own centre, moved to the whole's (the parallel
    // axis theorem). `None` when it holds no closed mesh.
    let measured_inertial = |link: ObjectId,
                             to_link: kreate_math::DAffine3|
     -> Option<(f64, kreate_math::DVec3, [f64; 6])> {
        let mut pieces = Vec::new();
        for &id in &objects {
            let Some(o) = doc.object(id) else { continue };
            let ObjectData::Mesh(mesh) = o.data else {
                continue;
            };
            if link_of(id) != Some(link) || (robot_doc && is_link(id) && id != link) {
                continue;
            }
            let mut at = Some(id);
            let mut collision = false;
            while let Some(i) = at.filter(|i| *i != link) {
                collision |= matches!(part(i), Some(RobotPart::Collision));
                at = doc.object(i).and_then(|o| o.parent);
            }
            let Some(data) = doc.mesh(mesh) else { continue };
            if collision {
                continue;
            }
            let into = to_link * rest_world(id);
            let mut m = kreate_mesh::measure::mass_properties(data, |p| into.transform_point3(p));
            // A mirrored part is wound inside out and measures a volume
            // below nothing: it weighs what it weighs all the same.
            m.volume = m.volume.abs();
            if m.closed && m.volume > 0.0 {
                pieces.push((m, doc.density_of(id)));
            }
        }
        let mass: f64 = pieces.iter().map(|(m, d)| m.volume * d).sum();
        if pieces.is_empty() || mass.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return None;
        }
        let centre = pieces
            .iter()
            .map(|(m, d)| m.centroid * (m.volume * d))
            .sum::<kreate_math::DVec3>()
            / mass;
        let mut i = [0.0f64; 6];
        for (m, d) in &pieces {
            let w = m.volume * d;
            let r = m.centroid - centre;
            let shift = [
                w * (r.y * r.y + r.z * r.z),
                w * (r.x * r.x + r.z * r.z),
                w * (r.x * r.x + r.y * r.y),
                -w * r.x * r.y,
                -w * r.x * r.z,
                -w * r.y * r.z,
            ];
            for k in 0..6 {
                i[k] += m.inertia[k] * d + shift[k];
            }
        }
        Some((mass, centre, i))
    };

    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\"?>");
    let _ = writeln!(out, "<!-- Written by Kreate -->");
    let _ = writeln!(out, "<robot name=\"{}\">", escape(robot_name));
    let fmt3 = |v: kreate_math::DVec3| format!("{} {} {}", tidy(v.x), tidy(v.y), tidy(v.z));
    let origin = |t: &kreate_math::DAffine3| -> String {
        let (_, rotation, translation) = t.to_scale_rotation_translation();
        let (yaw, pitch, roll) = rotation.to_euler(kreate_math::glam::EulerRot::ZYX);
        // Angles under a micro-radian are rounding, not a turn.
        let rpy =
            kreate_math::DVec3::new(roll, pitch, yaw).map(|a| if a.abs() < 1e-6 { 0.0 } else { a });
        format!(
            "<origin xyz=\"{}\" rpy=\"{}\"/>",
            fmt3(translation),
            fmt3(rpy)
        )
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut mesh_file: std::collections::HashMap<kreate_scene::MeshId, String> =
        std::collections::HashMap::new();
    let mut materials_written = std::collections::HashSet::new();
    if let Some(b) = &base {
        let _ = writeln!(out, "  <link name=\"{}\"/>", escape(b));
    }
    for &link in &links {
        let name = &link_name[&link];
        let inverse = rest_frame(link).inverse();
        let _ = writeln!(out, "  <link name=\"{}\">", escape(name));
        if let Some(RobotPart::Link { inertial: Some(i) }) = part(link) {
            let mut t = i.origin.to_affine();
            // Given in the link's space, scale and all.
            t.translation *= rest_world(link).to_scale_rotation_translation().0;
            let [ixx, ixy, ixz, iyy, iyz, izz] = i.inertia.map(tidy);
            let _ = writeln!(out, "    <inertial>");
            let _ = writeln!(out, "      {}", origin(&t));
            let _ = writeln!(out, "      <mass value=\"{}\"/>", tidy(i.mass));
            let _ = writeln!(
                out,
                "      <inertia ixx=\"{ixx}\" ixy=\"{ixy}\" ixz=\"{ixz}\" iyy=\"{iyy}\" iyz=\"{iyz}\" izz=\"{izz}\"/>"
            );
            let _ = writeln!(out, "    </inertial>");
        } else if let Some((mass, centre, i)) = measured_inertial(link, inverse) {
            // None given: measured from its closed meshes and what they are
            // made of, so a simulator has a body to move.
            // In full: a part of a few millimetres has moments of 1e-10,
            // which rounded as a pose is were written as zero beside a mass
            // that was not — a body a simulator refuses, or throws.
            // Rounding let go beside the largest of them, not beside one.
            let largest = i.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let full = |v: f64| {
                if v.abs() <= largest * 1e-9 {
                    "0".to_string()
                } else {
                    format!("{}", v as f32)
                }
            };
            let [ixx, iyy, izz, ixy, ixz, iyz] = i.map(full);
            let _ = writeln!(out, "    <inertial>");
            let _ = writeln!(
                out,
                "      <origin xyz=\"{}\" rpy=\"0 0 0\"/>",
                fmt3(centre)
            );
            let _ = writeln!(out, "      <mass value=\"{}\"/>", mass as f32);
            let _ = writeln!(
                out,
                "      <inertia ixx=\"{ixx}\" ixy=\"{ixy}\" ixz=\"{ixz}\" iyy=\"{iyy}\" iyz=\"{iyz}\" izz=\"{izz}\"/>"
            );
            let _ = writeln!(out, "    </inertial>");
        }
        // Its meshes: visual, or under a collision shape.
        for &id in &objects {
            let Some(o) = doc.object(id) else { continue };
            let ObjectData::Mesh(mesh) = o.data else {
                continue;
            };
            if link_of(id) != Some(link) || (robot_doc && is_link(id) && id != link) {
                continue;
            }
            // Under a collision shape?
            let mut collision = false;
            let mut at = Some(id);
            while let Some(i) = at.filter(|i| *i != link) {
                if matches!(part(i), Some(RobotPart::Collision)) {
                    collision = true;
                    break;
                }
                at = doc.object(i).and_then(|o| o.parent);
            }
            if !collision && !o.visible && robot_doc {
                continue;
            }
            let Some(data) = doc.mesh(mesh) else { continue };
            let use_glb = opts.visual_as_glb && !collision;
            let file = mesh_file
                .entry(mesh)
                .or_insert_with(|| {
                    let tag = if collision { "collision" } else { "visual" };
                    let (rel_path, bytes) = if use_glb {
                        let p = format!("meshes/{}.glb", unique(&format!("{name}_{tag}")));
                        let (b, more) = crate::gltf_export::write_gltf(
                            &[(name.clone(), data)],
                            &[],
                            &crate::gltf_export::GltfExportOptions {
                                binary: true,
                                ..Default::default()
                            },
                        );
                        notes.extend(more);
                        (p, b)
                    } else {
                        let p = format!("meshes/{}.stl", unique(&format!("{name}_{tag}")));
                        let (b, more) = crate::stl::write_stl(
                            data,
                            &crate::stl::StlOptions {
                                unit_scale: 1.0,
                                ..Default::default()
                            },
                        );
                        notes.extend(more);
                        (p, b)
                    };
                    files.push((rel_path.clone(), bytes));
                    match &opts.package_prefix {
                        Some(pkg) if !pkg.is_empty() => {
                            format!("package://{}/{rel_path}", pkg.trim_matches('/'))
                        }
                        _ => rel_path,
                    }
                })
                .clone();
            let relative = inverse * rest_world(id);
            let (scale, _, _) = relative.to_scale_rotation_translation();
            let tag = if collision { "collision" } else { "visual" };
            let _ = writeln!(out, "    <{tag}>");
            let _ = writeln!(out, "      {}", origin(&relative));
            let _ = writeln!(out, "      <geometry>");
            let scale_attr = if (scale - kreate_math::DVec3::ONE).abs().max_element() > 1e-9 {
                format!(" scale=\"{}\"", fmt3(scale))
            } else {
                String::new()
            };
            let _ = writeln!(out, "        <mesh filename=\"{file}\"{scale_attr}/>");
            let _ = writeln!(out, "      </geometry>");
            if !collision {
                if let Some(m) = doc.material_at(id, 0) {
                    let c = m.base_color;
                    let colour = Vec3::new(c.r, c.g, c.b);
                    let (solid, _) = crate::ir::solidity(colour, m.alpha, m.transmission);
                    let mat_name = escape(&m.name);
                    if materials_written.insert(mat_name.clone()) {
                        let _ = writeln!(
                            out,
                            "      <material name=\"{mat_name}\"><color rgba=\"{} {} {} {}\"/></material>",
                            tidy(c.r as f64),
                            tidy(c.g as f64),
                            tidy(c.b as f64),
                            tidy(solid as f64)
                        );
                    } else {
                        let _ = writeln!(out, "      <material name=\"{mat_name}\"/>");
                    }
                }
            }
            let _ = writeln!(out, "    </{tag}>");
        }
        let _ = writeln!(out, "  </link>");
    }
    // The joints: between each link and the one above it.
    for &link in &links {
        let parent = parent_link(link).or(None);
        let parent_name = match (parent, &base) {
            (Some(p), _) => link_name[&p].clone(),
            (None, Some(b)) => b.clone(),
            (None, None) => continue,
        };
        let joint_obj = joint_of(link).and_then(|i| match part(i) {
            Some(RobotPart::Joint(j)) => Some((i, j)),
            _ => None,
        });
        let parent_frame = parent
            .map(rest_frame)
            .unwrap_or(kreate_math::DAffine3::IDENTITY);
        let child_frame = rest_frame(link);
        let relative = parent_frame.inverse() * child_frame;
        let (name, kind, joint) = match &joint_obj {
            Some((i, j)) => (
                joint_name.get(i).cloned().unwrap_or_default(),
                j.kind.urdf_tag(),
                Some(j.clone()),
            ),
            None => (
                unique(&format!("{parent_name}_to_{}", link_name[&link])),
                "fixed",
                None,
            ),
        };
        let _ = writeln!(out, "  <joint name=\"{}\" type=\"{kind}\">", escape(&name));
        let _ = writeln!(out, "    <parent link=\"{}\"/>", escape(&parent_name));
        let _ = writeln!(out, "    <child link=\"{}\"/>", escape(&link_name[&link]));
        let _ = writeln!(out, "    {}", origin(&relative));
        if let (Some((i, _)), Some(j)) = (&joint_obj, &joint) {
            if j.kind != kreate_scene::robot::JointKind::Fixed {
                // The joint's Z, in the child link's frame.
                let along = rest_world(*i).matrix3 * kreate_math::DVec3::Z;
                let axis = (child_frame.matrix3.inverse() * along).normalize_or_zero();
                // A unit axis with single precision's dust swept off it.
                let axis = axis
                    .map(|c| if c.abs() < 1e-6 { 0.0 } else { c })
                    .normalize_or_zero();
                let _ = writeln!(out, "    <axis xyz=\"{}\"/>", fmt3(axis));
            }
            if j.kind.limited() || j.effort != 0.0 || j.velocity != 0.0 {
                let _ = writeln!(
                    out,
                    "    <limit lower=\"{}\" upper=\"{}\" effort=\"{}\" velocity=\"{}\"/>",
                    tidy(j.lower),
                    tidy(j.upper),
                    tidy(j.effort),
                    tidy(j.velocity)
                );
            }
            if j.damping != 0.0 || j.friction != 0.0 {
                let _ = writeln!(
                    out,
                    "    <dynamics damping=\"{}\" friction=\"{}\"/>",
                    tidy(j.damping),
                    tidy(j.friction)
                );
            }
            if let Some(m) = &j.mimic {
                let follows = joint_name
                    .iter()
                    .find(|(id, _)| doc.object(**id).is_some_and(|o| o.name == m.joint))
                    .map_or(m.joint.as_str(), |(_, name)| name.as_str());
                let _ = writeln!(
                    out,
                    "    <mimic joint=\"{}\" multiplier=\"{}\" offset=\"{}\"/>",
                    escape(follows),
                    tidy(m.multiplier),
                    tidy(m.offset)
                );
            }
        }
        let _ = writeln!(out, "  </joint>");
    }
    for block in &opts.extra_xml {
        let trimmed = block.trim();
        if !trimmed.is_empty() {
            let _ = writeln!(out, "  {trimmed}");
        }
    }
    let _ = writeln!(out, "</robot>");
    if !robot_doc {
        notes.push(LossyNote::Unsupported {
            what: "the document is not a robot: every object was written as a link fixed to its parent".into(),
        });
    }
    WrittenRobot {
        urdf: out,
        files,
        notes,
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A number as short as single precision reads it back — what the robot's
/// numbers went through on the way in — with a rounding error near zero let
/// go.
fn tidy(v: f64) -> String {
    if v.abs() < 1e-9 {
        "0".into()
    } else {
        format!("{}", v as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARM: &str = r#"<robot name="arm">
      <material name="blue"><color rgba="0 0 1 1"/></material>
      <link name="base">
        <visual><geometry><box size="1 2 0.5"/></geometry><material name="blue"/></visual>
      </link>
      <link name="upper">
        <visual>
          <origin xyz="0 0 0.5"/>
          <geometry><cylinder radius="0.1" length="1"/></geometry>
          <material name="red"><color rgba="1 0 0 1"/></material>
        </visual>
        <collision><geometry><cylinder radius="0.1" length="1"/></geometry></collision>
      </link>
      <link name="hand"><visual><geometry><mesh filename="package://arm_pkg/meshes/hand.stl" scale="0.001 0.001 0.001"/></geometry></visual></link>
      <joint name="shoulder" type="revolute">
        <parent link="base"/><child link="upper"/>
        <origin xyz="0 0 0.25" rpy="0 0 1.5707963"/>
        <axis xyz="0 1 0"/>
        <limit lower="-1" upper="1" effort="10" velocity="1"/>
      </joint>
      <joint name="wrist" type="fixed">
        <parent link="upper"/><child link="hand"/>
        <origin xyz="0 0 1"/>
      </joint>
    </robot>"#;

    fn world(scene: &ImportScene, name: &str) -> kreate_math::DAffine3 {
        let at = scene.nodes.iter().position(|n| n.name == name).unwrap();
        scene.world_transform(at).unwrap()
    }

    #[test]
    fn links_hang_from_joints_whose_z_is_their_axis() {
        let dir = std::env::temp_dir().join(format!("kreate-urdf-{}", std::process::id()));
        let meshes = dir.join("arm_pkg").join("meshes");
        std::fs::create_dir_all(&meshes).unwrap();
        std::fs::write(meshes.join("hand.stl"), b"solid x\nendsolid x\n").unwrap();
        let base = dir.join("arm_pkg").join("urdf");
        std::fs::create_dir_all(&base).unwrap();
        let asked = std::cell::RefCell::new(Vec::new());
        let load = |p: &Path| -> Result<ImportScene, String> {
            asked.borrow_mut().push(p.to_path_buf());
            let mut part = ImportScene::new(SourceMetadata::new("stl"));
            part.meshes.push(ImportMesh {
                name: "hand".into(),
                positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
                faces: vec![vec![0, 1, 2]],
                ..ImportMesh::default()
            });
            Ok(part)
        };
        let scene = parse_urdf(ARM, &base, &load).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            asked.borrow().len(),
            1,
            "the package was found by walking up"
        );

        // The shoulder's local Z is its axis (the file's Y, turned 90° about
        // Z by its rpy: world -X).
        let shoulder = world(&scene, "shoulder");
        let z = shoulder.transform_vector3(kreate_math::DVec3::Z);
        assert!(
            (z - kreate_math::DVec3::new(-1.0, 0.0, 0.0)).length() < 1e-5,
            "{z}"
        );
        assert!((shoulder.translation.z - 0.25).abs() < 1e-6);
        // And the link below it is back in the frame the file gave it.
        let upper = world(&scene, "upper");
        let x = upper.transform_vector3(kreate_math::DVec3::X);
        assert!((x - kreate_math::DVec3::Y).length() < 1e-5, "{x}");
        // The hand a metre up the arm, its mesh at a thousandth.
        let hand = world(&scene, "hand");
        assert!((hand.translation.z - 1.25).abs() < 1e-5);
        let visual = world(&scene, "hand_visual");
        assert!((visual.transform_vector3(kreate_math::DVec3::X).length() - 0.001).abs() < 1e-7);

        // Shapes and colours.
        assert_eq!(scene.meshes.len(), 4, "three visuals and a collision shape");
        let blue = scene
            .materials
            .iter()
            .position(|m| m.name == "blue")
            .unwrap() as i32;
        let box_mesh = scene.meshes.iter().find(|m| m.name == "box").unwrap();
        assert!(box_mesh
            .face_materials
            .as_ref()
            .unwrap()
            .iter()
            .all(|f| scene.materials[*f as usize].base_color
                == scene.materials[blue as usize].base_color));
        let extent = box_mesh
            .positions
            .iter()
            .fold(Vec3::ZERO, |a, p| a.max(p.abs()));
        assert!((extent - Vec3::new(0.5, 1.0, 0.25)).length() < 1e-6);
        assert!(scene
            .materials
            .iter()
            .any(|m| m.name == "red" && m.base_color == [1.0, 0.0, 0.0, 1.0]));
        let shoulder = scene.nodes.iter().find(|n| n.name == "shoulder").unwrap();
        match &shoulder.robot {
            Some(RobotPart::Joint(j)) => {
                assert_eq!(j.kind, JointKind::Revolute);
                assert_eq!(
                    (j.lower, j.upper, j.effort, j.velocity),
                    (-1.0, 1.0, 10.0, 1.0)
                );
            }
            other => panic!("{other:?}"),
        }
        // The collision cylinder, hidden, and the mesh under it.
        let at = scene
            .nodes
            .iter()
            .position(|n| n.name == "upper_collision")
            .unwrap();
        assert!(scene.nodes[at].hidden);
        assert_eq!(scene.nodes[at].robot, Some(RobotPart::Collision));
        assert!(scene
            .nodes
            .iter()
            .filter(|n| n.parent == Some(at))
            .all(|n| n.hidden));
    }

    /// A link with no inertial given is written with one measured from
    /// its mesh: a 100 mm steel-free cube of the scene's density weighs
    /// its volume times that, centred where it is, with the textbook
    /// inertia.
    #[test]
    fn a_link_with_no_inertial_is_given_its_measured_one() {
        let mut doc = kreate_scene::Document::new();
        let mut cube = kreate_mesh::primitives::cube(1.0);
        for p in cube.positions_mut() {
            *p = *p * 0.1 + kreate_math::Vec3::new(0.0, 0.0, 0.05);
        }
        doc.add_mesh_object("Block", cube);
        let rho = doc.design.density;
        let written = write_urdf(&doc, "block");
        let mass = 0.001 * rho;
        let i = mass * (0.01 + 0.01) / 12.0;
        assert!(
            written
                .urdf
                .contains(&format!("<mass value=\"{}\"/>", tidy(mass))),
            "{}",
            written.urdf
        );
        assert!(written
            .urdf
            .contains("<origin xyz=\"0 0 0.05\" rpy=\"0 0 0\"/>"));
        let ixx: f64 = written.urdf.split("ixx=\"").nth(1).unwrap()[..20]
            .split('"')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!((ixx - i).abs() < i * 1e-6, "{ixx} against {i}");
    }

    #[test]
    fn a_scaled_object_is_written_at_its_size_and_its_child_where_it_is() {
        let mut doc = kreate_scene::Document::new();
        let big = doc.add_mesh_object("Big", kreate_mesh::primitives::cube(1.0));
        let small = doc.add_mesh_object("Small", kreate_mesh::primitives::cube(1.0));
        doc.set_parent(small, Some(big)).unwrap();
        if let Some(o) = doc.object_mut(big) {
            o.transform.scale = kreate_math::DVec3::splat(2.0);
        }
        if let Some(o) = doc.object_mut(small) {
            o.transform.translation.x = 3.0;
        }
        let written = write_urdf(&doc, "two");
        let link = |name: &str| {
            let from = written
                .urdf
                .find(&format!("<link name=\"{name}\">"))
                .unwrap();
            let end = written.urdf[from..].find("</link>").unwrap();
            written.urdf[from..from + end].to_string()
        };
        for name in ["Big", "Small"] {
            assert!(link(name).contains("scale=\"2 2 2\""), "{}", written.urdf);
            let mass = format!("<mass value=\"{}\"/>", tidy(8.0 * doc.design.density));
            assert!(link(name).contains(&mass), "{}", written.urdf);
        }
        // Three along in a parent twice the size is six in the world.
        assert!(
            written
                .urdf
                .contains("<origin xyz=\"6 0 0\" rpy=\"0 0 0\"/>"),
            "{}",
            written.urdf
        );
    }

    #[test]
    fn a_joint_that_follows_another_names_it_as_it_is_written() {
        let xml = r#"<robot name="hand">
          <link name="palm"/><link name="a"/><link name="b"/>
          <joint name="b joint" type="revolute"><parent link="palm"/><child link="b"/>
            <limit lower="0" upper="1" effort="1" velocity="1"/>
            <mimic joint="a joint" multiplier="1" offset="0"/></joint>
          <joint name="a joint" type="revolute"><parent link="palm"/><child link="a"/>
            <limit lower="0" upper="1" effort="1" velocity="1"/></joint>
        </robot>"#;
        let none = |_: &Path| -> Result<ImportScene, String> { Err("none".into()) };
        let scene = parse_urdf(xml, Path::new("."), &none).unwrap();
        let mut doc = kreate_scene::Document::new();
        crate::build::build_into(&scene, &mut doc);
        let written = write_urdf(&doc, "hand").urdf;
        assert!(written.contains("<joint name=\"a_joint\""), "{written}");
        assert!(written.contains("<mimic joint=\"a_joint\""), "{written}");
    }

    #[test]
    fn what_is_not_a_robot_is_said() {
        let load = |_: &Path| -> Result<ImportScene, String> { Err("no".into()) };
        assert!(parse_urdf("<model/>", Path::new("."), &load).is_err());
        assert!(parse_urdf("<robot name='x'/>", Path::new("."), &load).is_err());
        // A missing mesh is a note; the robot still comes.
        let scene = parse_urdf(
            r#"<robot name="r"><link name="a"><visual><geometry><mesh filename="gone.stl"/></geometry></visual></link></robot>"#,
            Path::new("/nonexistent"),
            &load,
        )
        .unwrap();
        assert_eq!(scene.nodes.len(), 2);
        assert!(scene
            .source
            .notes
            .iter()
            .any(|n| matches!(n, LossyNote::Unsupported { what } if what.contains("not found"))));
    }

    #[test]
    fn a_robot_written_out_reads_back_at_rest_whatever_its_pose() {
        let dir = std::env::temp_dir().join(format!("kreate-urdf-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stl = |p: &Path| -> Result<ImportScene, String> {
            crate::stl::parse_stl(
                &std::fs::read(p).map_err(|e| e.to_string())?,
                &crate::stl::StlOptions {
                    unit_scale: 1.0,
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())
        };
        let none = |_: &Path| -> Result<ImportScene, String> { Err("none".into()) };
        let arm = ARM.replace(r#"<link name="hand"><visual><geometry><mesh filename="package://arm_pkg/meshes/hand.stl" scale="0.001 0.001 0.001"/></geometry></visual></link>"#, r#"<link name="hand"><inertial><origin xyz="0 0 0.1"/><mass value="2"/><inertia ixx="1" ixy="0" ixz="0" iyy="2" iyz="0" izz="3"/></inertial></link>"#);
        let scene = parse_urdf(&arm, &dir, &none).unwrap();
        let mut doc = kreate_scene::Document::new();
        crate::build::build_into(&scene, &mut doc);
        // Pose it: the shoulder turned. What goes out is still the rest.
        let shoulder = doc
            .objects()
            .find(|(_, o)| o.name == "shoulder")
            .map(|(id, _)| id)
            .unwrap();
        if let Some(o) = doc.object_mut(shoulder) {
            if let Some(RobotPart::Joint(j)) = &o.robot {
                o.transform = j.place(0.8);
            }
        }
        let written = write_urdf(&doc, "arm");
        for (path, bytes) in &written.files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let again = parse_urdf(&written.urdf, &dir, &stl).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let mut back = kreate_scene::Document::new();
        crate::build::build_into(&again, &mut back);
        // Every mesh's corners where they were at rest.
        let corners = |d: &kreate_scene::Document| -> Vec<[i64; 3]> {
            let mut out: Vec<[i64; 3]> = d
                .objects()
                .filter(|(_, o)| o.visible)
                .filter_map(|(id, o)| match o.data {
                    kreate_scene::ObjectData::Mesh(m) => Some((id, d.mesh(m)?)),
                    _ => None,
                })
                .flat_map(|(id, m)| {
                    let w = d.world_transform(id);
                    m.positions()
                        .iter()
                        .map(move |p| {
                            let q = w.transform_point3(p.as_dvec3());
                            [
                                (q.x * 1e4).round() as i64,
                                (q.y * 1e4).round() as i64,
                                (q.z * 1e4).round() as i64,
                            ]
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            out.sort();
            out
        };
        let mut rest = kreate_scene::Document::new();
        crate::build::build_into(&scene, &mut rest);
        assert_eq!(corners(&rest), corners(&back));
        // Limits, the hidden collision cylinder and the hand's inertia.
        let joint = back
            .objects()
            .find_map(|(_, o)| match (&o.robot, o.name.as_str()) {
                (Some(RobotPart::Joint(j)), "shoulder") => Some(j.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            (joint.kind, joint.lower, joint.upper),
            (JointKind::Revolute, -1.0, 1.0)
        );
        assert!(back
            .objects()
            .any(|(_, o)| o.robot == Some(RobotPart::Collision) && !o.visible));
        let hand = back
            .objects()
            .find(|(_, o)| o.name == "hand")
            .map(|(_, o)| o.robot.clone())
            .unwrap();
        match hand {
            Some(RobotPart::Link { inertial: Some(i) }) => {
                assert_eq!(i.mass, 2.0);
                assert_eq!(i.inertia, [1.0, 0.0, 0.0, 2.0, 0.0, 3.0]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn urdf_preserves_dynamics_package_uri_glb_visuals_and_extra_xml() {
        let xml = r#"<robot name="bot">
          <link name="base">
            <visual><geometry><box size="0.4 0.4 0.2"/></geometry></visual>
            <collision><geometry><box size="0.4 0.4 0.2"/></geometry></collision>
          </link>
          <link name="arm">
            <visual><geometry><cylinder radius="0.05" length="0.6"/></geometry></visual>
          </link>
          <joint name="elbow" type="revolute">
            <parent link="base"/><child link="arm"/>
            <origin xyz="0 0 0.1" rpy="0 0 0"/>
            <axis xyz="0 1 0"/>
            <limit lower="-1.5" upper="1.5" effort="20" velocity="2"/>
            <dynamics damping="0.7" friction="0.15"/>
          </joint>
          <gazebo reference="base"><material>Gazebo/Grey</material></gazebo>
          <transmission name="elbow_trans"><type>transmission_interface/SimpleTransmission</type></transmission>
          <sensor name="imu" type="imu"><update_rate>100</update_rate></sensor>
        </robot>"#;

        let extras = extract_urdf_extras(xml);
        assert_eq!(
            extras.len(),
            3,
            "expected gazebo, transmission, sensor blocks: {extras:?}"
        );
        assert!(extras[0].starts_with("<gazebo"));
        assert!(extras[1].starts_with("<transmission"));
        assert!(extras[2].starts_with("<sensor"));

        let none = |_: &Path| -> Result<ImportScene, String> { Err("none".into()) };
        let scene = parse_urdf(xml, Path::new("."), &none).unwrap();
        let mut doc = kreate_scene::Document::new();
        crate::build::build_into(&scene, &mut doc);

        // Verify dynamics survived import into Document.
        let elbow = doc
            .objects()
            .find_map(|(_, o)| match (&o.robot, o.name.as_str()) {
                (Some(RobotPart::Joint(j)), "elbow") => Some(j.clone()),
                _ => None,
            })
            .expect("elbow joint present");
        assert!(
            (elbow.damping - 0.7).abs() < 1e-6,
            "damping={}",
            elbow.damping
        );
        assert!(
            (elbow.friction - 0.15).abs() < 1e-6,
            "friction={}",
            elbow.friction
        );

        // Export with package:// URI prefix, GLB visuals, and preserved extra XML.
        let opts = UrdfExportOptions {
            package_prefix: Some("my_bot_description".into()),
            visual_as_glb: true,
            extra_xml: extras,
        };
        let written = write_urdf_with_options(&doc, "bot", &opts);
        assert!(
            written
                .urdf
                .contains("package://my_bot_description/meshes/"),
            "{}",
            written.urdf
        );
        assert!(
            written
                .urdf
                .contains("<dynamics damping=\"0.7\" friction=\"0.15\"/>"),
            "{}",
            written.urdf
        );
        assert!(
            written.urdf.contains("<gazebo reference=\"base\">"),
            "{}",
            written.urdf
        );
        assert!(
            written.urdf.contains("<transmission name=\"elbow_trans\">"),
            "{}",
            written.urdf
        );
        assert!(
            written.urdf.contains("<sensor name=\"imu\""),
            "{}",
            written.urdf
        );
        // Visuals exported as .glb, collisions as .stl.
        assert!(
            written
                .files
                .iter()
                .any(|(p, b)| p.ends_with(".glb") && b.starts_with(b"glTF")),
            "expected valid GLB visual mesh in {:?}",
            written.files.iter().map(|(p, _)| p).collect::<Vec<_>>()
        );
        assert!(
            written.files.iter().any(|(p, _)| p.ends_with(".stl")),
            "expected STL collision mesh"
        );
    }

    /// A package's path is joined to a folder, and one that begins with two
    /// slashes takes the folder's place: the way out to another computer.
    #[test]
    fn a_package_does_not_lead_to_another_computer() {
        let dir = std::env::temp_dir().join(format!("kreate-urdf-away-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("arm")).unwrap();
        std::fs::write(dir.join("arm/link.stl"), b"solid").unwrap();
        assert!(resolve("package://arm/link.stl", &dir).is_some());
        // Where two slashes are one, this names the file that is there.
        let there = dir.join("arm/link.stl").display().to_string();
        let there = there.trim_start_matches('/');
        assert_eq!(resolve(&format!("package://arm///{there}"), &dir), None);
        assert_eq!(
            resolve(r"package://arm/\\stranger.invalid\s\a.stl", &dir),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
