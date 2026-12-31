//! `.kreate` — the document container.
//!
//! A zip64 archive of named entries. Zip rather than a bespoke container for
//! reasons that are all about the day something goes wrong: universal tooling,
//! random access to a single mesh without reading the rest, append-friendly,
//! and recoverable with `unzip` at two in the morning.
//!
//! ```text
//! manifest.json        format, version, generator, units, up axis
//! scene.json           objects, transforms, hierarchy, references by key
//! meshes/<key>.kmesh   binary, STORED so it can be memory mapped
//! images/<key>.ktile   binary, STORED, the resident tiles of one image
//! (anything else)      preserved verbatim
//! ```
//!
//! # Three decisions that cannot be revisited later
//!
//! **Binary entries are STORED, never deflated.** A compressed entry cannot be
//! memory mapped, and the whole point of [`crate::kmesh`] is that loading a mesh
//! is a cast rather than a parse. Compressing them would save disk and give back
//! the load time the format exists to buy. The text entries are deflated, where
//! it costs nothing.
//!
//! **The bytes are deterministic.** Entries are written in a fixed order, and
//! every timestamp is zeroed — a zip's per-entry modification time is otherwise
//! filled from the clock, so two saves of an unchanged document would differ in
//! every entry and version control would store a whole new copy each time.
//!
//! **Unknown entries survive.** An archive written by a newer build, opened and
//! saved here, keeps every entry this build did not recognise. Without it, one
//! save in an older version silently discards whatever the newer one stored, and
//! the user is told nothing.
//!
//! # Why the file has its own record types
//!
//! The document's structs are not serialised directly. The plan rejects that
//! explicitly — deriving a format from in-memory layout welds the two together
//! forever, and then a field cannot be renamed without breaking every file ever
//! written. So [`ObjectRecord`] and friends are the *format*, converted to and
//! from the document at the boundary, and each carries an `extra` map so a field
//! added by a newer build comes back out untouched.

use kreate_math::DTransform;
use kreate_mesh::MeshData;
use kreate_scene::document::{Document, Linkage, Object, ObjectData};
use kreate_scene::{MeshId, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};

/// What this build writes.
pub const FORMAT: &str = "kreate";
pub const VERSION_MAJOR: u32 = 1;
/// Bumped for an addition an older reader can ignore.
///
/// 1: datablock identities (`ObjectRecord::uid`, `SceneFile::mesh_uids`). A
/// reader that does not know them puts them in its `extra` map and writes them
/// back, so a round trip through an older build does not lose a scene's
/// animation targets.
///
/// 2: lights and the world (`SceneFile::lights`, `SceneFile::worlds`,
/// `ObjectRecord::light`). A version-1 reader loses an object's *link* to its
/// light — the object comes back as an empty and the light records travel in
/// its `extra` map — which is the honest limit of forwards compatibility for
/// something that changes what an object *is*. Nothing is discarded.
///
/// 3: materials (`SceneFile::materials`, `SceneFile::mesh_slots`,
/// `ObjectRecord::material_overrides`). An older reader keeps all three in its
/// `extra` maps and writes them back, so a scene round-tripped through one
/// keeps its materials — unlike a light, a material does not change what an
/// object *is*, so nothing about the object record has to be understood for
/// the link to survive.
///
/// 4: images (`SceneFile::images`, `images/<key>.ktile`). An older reader keeps
/// the records in its `extra` map and the tile files as unknown entries, and
/// writes both back — so an HDRI survives a round trip through a build that has
/// never heard of one. What such a reader cannot do is *resolve* a world's
/// background to it, and that was already true: `WorldRecord::image_uid` has
/// been written since minor 2 against exactly this day.
///
/// 5: drawings (`ObjectRecord::drawing`): curves, points, text and
/// dimensions on layers, held by constraints — the 2D drafting mode's, and
/// what a sketch becomes. An older reader keeps the record in its `extra`
/// map and does not draw it.
///
/// 6: sounds and references (`SceneFile::sounds`, `ObjectRecord::reference`,
/// `sounds/`, `references/`), drawing sheets, storeys and configurations. An
/// older reader keeps the records in its `extra` maps and the files as unknown
/// entries, and a reference is an empty to it.
///
/// 7: looks (`ObjectRecord::looks`): how a part looks where that is not what
/// it is made of; and what an engineer asks of a material, and how its grain
/// lies (`MaterialRecord::engineering`, `MaterialRecord::grain`); a lamp's
/// colour temperature, its picture, its channel in the mixer and what it is
/// told to leave alone (`ObjectRecord::light_links`); a sky and fog
/// (`WorldRecord::sky`, `WorldRecord::fog`). An older reader keeps them in its
/// `extra` maps, shows the stuff itself, and has a colour for a sky.
pub const VERSION_MINOR: u32 = 7;

const MANIFEST: &str = "manifest.json";
const SCENE: &str = "scene.json";
const MESH_DIR: &str = "meshes/";
const IMAGE_DIR: &str = "images/";
const SOUND_DIR: &str = "sounds/";
const REFERENCE_DIR: &str = "references/";
/// The physics bake, when there is one. See `kbake`.
const PHYSICS_BAKE: &str = "physics/bake.kbake";

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error("not a kreate document: {0}")]
    NotAKreateDocument(String),
    #[error("document needs a reader of major version {needed}, this is {VERSION_MAJOR}")]
    TooNew { needed: u32 },
    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{entry} is not valid json: {source}")]
    Json {
        entry: String,
        source: serde_json::Error,
    },
    #[error("mesh {key}: {source}")]
    Mesh {
        key: String,
        source: crate::kmesh::KmeshError,
    },
    #[error("image {key}: {source}")]
    Image {
        key: String,
        source: crate::ktile::KtileError,
    },
    #[error("object {object} references mesh {key}, which the archive does not contain")]
    MissingMesh { object: String, key: String },
    #[error("object {object} cannot be parented: {reason}")]
    BadHierarchy { object: String, reason: String },
}

/// The archive's own description of itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version_major: u32,
    pub version_minor: u32,
    /// The oldest major version that can still read this document correctly.
    pub min_reader_major: u32,
    pub generator: String,
    /// Metres per Kreate unit.
    pub unit_scale: f64,
    /// Always `Z` for a file this build writes; recorded so a future convention
    /// change is a stated fact in the file rather than an assumption.
    pub up_axis: String,
    /// Anything a newer build added.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            format: FORMAT.to_string(),
            version_major: VERSION_MAJOR,
            version_minor: VERSION_MINOR,
            min_reader_major: 1,
            generator: format!("kreate {}", env!("CARGO_PKG_VERSION")),
            unit_scale: 1.0,
            up_axis: "Z".to_string(),
            extra: BTreeMap::new(),
        }
    }
}

/// One object, as the file describes it.
/// A link's inertia, as a file keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InertialRecord {
    pub translation: [f64; 3],
    /// `xyzw`.
    pub rotation: [f64; 4],
    pub mass: f64,
    pub inertia: [f64; 6],
}

/// What an object is to a robot, as a file keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum RobotRecord {
    Link {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inertial: Option<InertialRecord>,
    },
    Joint {
        kind: String,
        rest_translation: [f64; 3],
        /// `xyzw`.
        rest_rotation: [f64; 4],
        lower: f64,
        upper: f64,
        #[serde(default)]
        effort: f64,
        #[serde(default)]
        velocity: f64,
        /// The joint followed, its multiplier and its offset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mimic: Option<(String, f64, f64)>,
        /// The second way it moves' limits: a cylindrical joint's slide.
        #[serde(default, skip_serializing_if = "is_zero_f64")]
        lower2: f64,
        #[serde(default, skip_serializing_if = "is_zero_f64")]
        upper2: f64,
        /// Stopped by the parts it would go into.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        contact: bool,
        #[serde(default, skip_serializing_if = "is_zero_f64")]
        damping: f64,
        #[serde(default, skip_serializing_if = "is_zero_f64")]
        friction: f64,
        /// No motor holds it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loose: bool,
    },
    Collision,
    /// An armature posing the robot: each bone and the identity of the
    /// joint's object it moves.
    Rig {
        joints: Vec<(String, u64)>,
    },
}

impl RobotRecord {
    pub fn write(part: &kreate_scene::robot::RobotPart) -> Self {
        use kreate_scene::robot::RobotPart;
        let quat = |q: kreate_math::DQuat| [q.x, q.y, q.z, q.w];
        match part {
            RobotPart::Link { inertial } => RobotRecord::Link {
                inertial: inertial.as_ref().map(|i| InertialRecord {
                    translation: i.origin.translation.to_array(),
                    rotation: quat(i.origin.rotation),
                    mass: i.mass,
                    inertia: i.inertia,
                }),
            },
            RobotPart::Joint(j) => RobotRecord::Joint {
                kind: j.kind.tag().to_string(),
                rest_translation: j.rest.translation.to_array(),
                rest_rotation: quat(j.rest.rotation),
                lower: j.lower,
                upper: j.upper,
                effort: j.effort,
                velocity: j.velocity,
                mimic: j
                    .mimic
                    .as_ref()
                    .map(|m| (m.joint.clone(), m.multiplier, m.offset)),
                lower2: j.lower2,
                upper2: j.upper2,
                contact: j.contact,
                damping: j.damping,
                friction: j.friction,
                loose: j.loose,
            },
            RobotPart::Collision => RobotRecord::Collision,
            RobotPart::Rig { joints } => RobotRecord::Rig {
                joints: joints
                    .iter()
                    .map(|j| (j.bone.clone(), j.joint.raw()))
                    .collect(),
            },
        }
    }

    pub fn read(&self) -> kreate_scene::robot::RobotPart {
        use kreate_scene::robot::{Inertial, Joint, JointKind, Mimic, RobotPart};
        let quat = |q: &[f64; 4]| kreate_math::DQuat::from_xyzw(q[0], q[1], q[2], q[3]).normalize();
        match self {
            RobotRecord::Link { inertial } => RobotPart::Link {
                inertial: inertial.as_ref().map(|i| Inertial {
                    origin: kreate_math::DTransform {
                        translation: kreate_math::DVec3::from_array(i.translation),
                        rotation: quat(&i.rotation),
                        scale: kreate_math::DVec3::ONE,
                    },
                    mass: i.mass,
                    inertia: i.inertia,
                }),
            },
            RobotRecord::Joint {
                kind,
                rest_translation,
                rest_rotation,
                lower,
                upper,
                effort,
                velocity,
                mimic,
                lower2,
                upper2,
                contact,
                damping,
                friction,
                loose,
            } => RobotPart::Joint(Joint {
                kind: JointKind::from_tag(kind).unwrap_or_default(),
                rest: kreate_math::DTransform {
                    translation: kreate_math::DVec3::from_array(*rest_translation),
                    rotation: quat(rest_rotation),
                    scale: kreate_math::DVec3::ONE,
                },
                lower: *lower,
                upper: *upper,
                effort: *effort,
                velocity: *velocity,
                mimic: mimic.as_ref().map(|(joint, multiplier, offset)| Mimic {
                    joint: joint.clone(),
                    multiplier: *multiplier,
                    offset: *offset,
                }),
                lower2: *lower2,
                upper2: *upper2,
                contact: *contact,
                damping: *damping,
                friction: *friction,
                loose: *loose,
            }),
            RobotRecord::Collision => RobotPart::Collision,
            RobotRecord::Rig { joints } => RobotPart::Rig {
                joints: joints
                    .iter()
                    .map(|(bone, joint)| kreate_scene::robot::RigJoint {
                        bone: bone.clone(),
                        joint: kreate_scene::Uid::from_raw(*joint),
                    })
                    .collect(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectRecord {
    pub name: String,
    /// The object's identity, which outlives this file.
    ///
    /// Not a position and not the name: a curve, a driver or a constraint
    /// stored in a scene has to find its target when the scene is opened
    /// again, and both of the other candidates move when the user does
    /// ordinary work. See `kreate_reflect::path`.
    ///
    /// Zero, or absent, in a scene written before identities existed. Such a
    /// scene has no curves in it either — nothing could have stored a path
    /// there was nothing to point at — so a fresh id on load loses nothing.
    #[serde(default)]
    pub uid: u64,
    /// Index into [`SceneFile::objects`], not an arena id.
    ///
    /// Arena ids carry a generation and are only meaningful to the process that
    /// made them; writing one to a file would be writing down a pointer.
    pub parent: Option<usize>,
    pub translation: [f64; 3],
    /// Rotation as `xyzw`.
    pub rotation: [f64; 4],
    /// The angles it was last said in, X, Y and Z in radians, for an object
    /// that was turned by angles. The rotation is what counts; these tell two
    /// whole turns from none, and which of its triples somebody typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angles: Option<[f64; 3]>,
    pub scale: [f64; 3],
    /// Row-major 4x3 affine, the inverse of the parent's world matrix when
    /// parenting happened. Stored because recomputing it would move the object.
    pub parent_inverse: [f64; 12],
    /// The parent armature's bone it hangs from, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_bone: Option<String>,
    /// The mesh entry's key, for an object that has geometry.
    pub mesh: Option<String>,
    /// Index into [`SceneFile::cameras`], for an object that is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<usize>,
    /// Index into [`SceneFile::lights`], for an object that is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<usize>,
    /// Index into [`SceneFile::armatures`], for an object that is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armature: Option<usize>,
    /// How it holds its bones: the ones not at rest or selected, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pose: Vec<PoseBoneRecord>,
    /// IK constraints on the pose's bones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ik: Vec<IkRecord>,
    /// Bone constraints, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<ConstraintRecord>,
    /// The active bone, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_bone: Option<String>,
    /// The armature object this mesh follows, by identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<u64>,
    /// Skinned by dual quaternions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preserve_volume: bool,
    /// The vertex group being painted, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_group: Option<String>,
    /// Shape keys: name and value each, in order; the offsets are mesh layers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shape_keys: Vec<(String, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_shape: Option<String>,
    /// The key edit mode had traded into the mesh when this was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing_shape: Option<String>,
    /// Its physics settings, when it has any. See `physics_record`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<crate::physics_record::PhysicsRecord>,
    /// What it is to a robot, when it is a link, a joint or a collision
    /// shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robot: Option<RobotRecord>,
    /// Its curve, when it is a curve object. See `kreate_scene::curve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<CurveObjectRecord>,
    /// The curve it follows as the clock runs, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<FollowPathRecord>,
    /// The mate that puts it against another part, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mate: Option<MateRecord>,
    /// The picture or the film it is, to work from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<ReferenceRecord>,
    /// The script line that made its mesh, for its parameters to be changed
    /// after. See `Object::generator`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator: Option<String>,
    /// Persistent toponaming reference to the host body face this sketch or datum rides on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_face: Option<FaceRefRecord>,
    /// Persistent KOrchestra shared-entity identifier (e.g. `ent:cyl_stopper_01`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_uid: Option<String>,
    /// Mechanical/engineering kind (e.g. `cylinder`, `motor`, `conveyor`, `robot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engineering_kind: Option<String>,
    /// Engineering parameters synchronized to KOrchestra `layer:mech`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engineering_props: Option<EngineeringPropsRecord>,
    /// Per-slot materials that win over the mesh's, as indices into
    /// [`SceneFile::materials`].
    ///
    /// `null` in a position means "as the mesh says" and not "no material" —
    /// the list is positional, so overriding slot one needs an entry for slot
    /// zero and that entry must not erase it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_overrides: Vec<Option<usize>>,
    /// How it looks where that is not what it is made of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looks: Option<LooksRecord>,
    /// Which objects its light and its shadows get to, when it is a light.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_links: Option<LightLinksRecord>,
    /// Index into [`SceneFile::actions`]: the action this object plays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<usize>,
    /// Its NLA strips, bottom to top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nla: Vec<NlaStripRecord>,
    /// Its drivers. Written only when there are some, so a file without them
    /// is byte for byte what it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drivers: Vec<DriverRecord>,
    /// The modifier stack, bottom first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<ModifierRecord>,
    /// Its geometry node graph: nodes by tag, and wires as
    /// `[from_node, to_node, to_socket]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_nodes: Option<GeoGraphRecord>,
    /// Its sketch constraints: kind, vertex indices, number, held place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sketch: Vec<(String, Vec<u32>, f64, [f64; 2])>,
    /// Its sketch's lines, between its mesh's vertices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sketch_lines: Vec<[u32; 2]>,
    /// What it draws in its own plane: see `crate::drawing_record`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<crate::drawing_record::DrawingRecord>,
    /// The features that make it a body, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<FeatureRecord>,
    pub visible: bool,
    pub selectable: bool,
    /// `None` for a local datablock; otherwise the library and name it came
    /// from.
    pub linked: Option<[String; 2]>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Mechanical / engineering metadata stored inside `.kreate` `ObjectRecord`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EngineeringPropsRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_kw: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kynex_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_kg: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mount_points: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

/// Persistent toponaming reference to a host face (`kreate_scene::topo::FaceRef`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceRefRecord {
    #[serde(default)]
    pub feature_order: u64,
    pub normal: [f64; 3],
    pub center: [f64; 3],
    #[serde(default)]
    pub area: f64,
    #[serde(default)]
    pub surface_kind: u8,
}

/// Persistent toponaming reference to a body edge (`kreate_scene::topo::EdgeRef`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeRefRecord {
    #[serde(default)]
    pub feature_order: u64,
    pub start: [f64; 3],
    pub mid: [f64; 3],
    pub end: [f64; 3],
    #[serde(default)]
    pub length: f64,
    #[serde(default)]
    pub curve_kind: u8,
    /// How it stood in the body; none in the files of Kreate up to 0.29.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stood: Option<StoodRecord>,
}

/// How an edge stood in its body (`kreate_scene::topo::Stood`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoodRecord {
    /// The ways out of the body that the two faces beside it faced.
    pub out: [[f64; 3]; 2],
    /// Whether the two made an inside corner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inside: bool,
    /// Where its middle was in the box round the body, from 0 to 1.
    pub place: [f64; 3],
}

/// An armature: its bones at rest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmatureRecord {
    pub name: String,
    #[serde(default)]
    pub uid: u64,
    pub bones: Vec<BoneRecord>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_front: bool,
    /// `stick`, or absent for octahedral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// The groups its bones can be in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<BoneGroupRecord>,
    /// The poses kept for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poses: Vec<LibraryPoseRecord>,
}

/// A group of bones: its name, its colour and whether its bones are shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneGroupRecord {
    pub name: String,
    #[serde(default)]
    pub color: [f32; 3],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// A pose kept to be used again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryPoseRecord {
    pub name: String,
    #[serde(default)]
    pub bones: Vec<PoseBoneRecord>,
}

/// One bone at rest, in the armature's space. Its parent by index into the
/// same list, which is always an earlier one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneRecord {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    pub head: [f64; 3],
    pub tail: [f64; 3],
    #[serde(default)]
    pub roll: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connected: bool,
    #[serde(default = "default_bone_deform", skip_serializing_if = "is_true")]
    pub deform: bool,
    /// Edit-mode selection, as the skeleton was left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub select_head: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub select_tail: bool,
    /// What is drawn for it; absent for the bone itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// How large that is; absent for one bone's length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_size: Option<f64>,
    /// The group it is in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
}

fn default_bone_deform() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// One bone's pose: its transform relative to rest, and whether it is
/// selected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseBoneRecord {
    pub bone: String,
    pub translation: [f64; 3],
    /// `xyzw`.
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    /// The angles it is turned by, for a bone keyed as angles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub euler: Option<[f64; 3]>,
}

fn pose_bone_record(
    name: &str,
    transform: &kreate_math::DTransform,
    selected: bool,
    euler: Option<glam::DVec3>,
) -> PoseBoneRecord {
    let r = transform.rotation;
    PoseBoneRecord {
        bone: name.to_string(),
        translation: transform.translation.to_array(),
        rotation: [r.x, r.y, r.z, r.w],
        scale: transform.scale.to_array(),
        selected,
        euler: euler.map(|e| e.to_array()),
    }
}

fn pose_bone_transform(b: &PoseBoneRecord) -> kreate_math::DTransform {
    kreate_math::DTransform {
        translation: glam::DVec3::from_array(b.translation),
        rotation: glam::DQuat::from_array(b.rotation),
        scale: glam::DVec3::from_array(b.scale),
    }
}

/// One driver: what it drives, and the expression and names it reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriverRecord {
    pub property: String,
    pub index: u8,
    pub expression: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<DriverVariableRecord>,
}

/// A driver's variable. The object it reads by identity, which outlives the
/// file — zero for one pointed at nothing yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriverVariableRecord {
    pub name: String,
    #[serde(default)]
    pub target: u64,
    pub property: String,
    pub index: u8,
}

/// An action: its curves, each a property of whoever plays it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionRecord {
    pub name: String,
    #[serde(default)]
    pub uid: u64,
    /// What kind of datablock plays it — `material`, `light` — or absent for
    /// an object's, which most are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animates: Option<String>,
    pub curves: Vec<CurveRecord>,
}

/// One curve: a component of a property, and its keys.
///
/// The property by the name its type declares, for the reason
/// `kreate_reflect::path` gives: a name is code and stays put, a number would
/// silently retarget every curve the day its table was reordered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurveRecord {
    pub property: String,
    pub index: u8,
    pub keys: Vec<KeyRecord>,
    /// Written only when it is not the default hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extrapolation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyRecord {
    pub frame: f64,
    pub value: f64,
    /// Written only when it is not the default Bézier, which most keys are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpolation: Option<String>,
    /// Written only when set: what the dope sheet was showing selected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected: bool,
    /// A hand-set slope, value per frame; absent for auto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope: Option<f64>,
    /// Optional incoming (left) handle slope when broken from `slope`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slope_in: Option<f64>,
    /// How far each handle reaches, as a share of the way to the next key;
    /// absent for a third.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_in: Option<f64>,
    /// Which end an easing is at; absent for where it looks right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub easing: Option<String>,
}

/// One modifier: its kind by its stable id, whether it is on, and the
/// parameters that kind has — the others absent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModifierRecord {
    pub kind: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<[bool; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_threshold: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smooth: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constant: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    /// A bevel's strips. Absent in files from before it had any but one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<u32>,
    /// A boolean's other object, by its identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operand: Option<u64>,
    /// A weld's distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    /// A displace's strength, noise and scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    /// A simple deform's mode, axis and amount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<f32>,
    /// A screw's rise a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    /// A decimate's share of triangles kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// A path array's step and start along its path, its offset from it,
    /// and whether the copies turn with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<bool>,
    /// Weighted Normal modifier settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_sharp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_angle: Option<bool>,
}

fn enabled_default() -> bool {
    true
}

fn modifier_record(m: &kreate_scene::modifier::ModifierInstance) -> Option<ModifierRecord> {
    use kreate_mesh::modifiers::BooleanOp;
    use kreate_scene::modifier::ModifierKind as K;
    let mut r = ModifierRecord {
        kind: m.kind.id().to_string(),
        enabled: m.enabled,
        ..Default::default()
    };
    match &m.kind {
        K::Mirror(p) => {
            r.axes = Some([p.x, p.y, p.z]);
            r.merge_threshold = Some(p.merge_threshold);
        }
        K::Subdivide(p) => {
            r.levels = Some(p.levels);
            r.smooth = Some(p.smooth);
        }
        K::Array(p) => {
            r.count = Some(p.count);
            r.relative = Some(p.relative.to_array());
            r.constant = Some(p.constant.to_array());
        }
        K::Solidify(p) => {
            r.thickness = Some(p.thickness);
            r.offset = Some(p.offset);
        }
        K::Triangulate | K::Openings => {}
        K::Weld(p) => r.distance = Some(p.distance),
        K::Displace(p) => {
            r.strength = Some(p.strength);
            r.noise = Some(p.noise);
            r.scale = Some(p.scale);
        }
        K::SimpleDeform(p) => {
            r.mode = Some(p.mode.tag().to_string());
            r.axis = Some(p.axis);
            r.amount = Some(p.amount);
        }
        K::Screw(p) => {
            r.axis = Some(p.axis);
            r.angle = Some(p.angle);
            r.pitch = Some(p.pitch);
            r.segments = Some(p.steps);
            r.count = Some(p.turns);
        }
        K::Decimate(p) => r.ratio = Some(p.ratio),
        K::WeightedNormal(p) => {
            r.weight = Some(p.weight);
            r.angle = Some(p.threshold);
            r.keep_sharp = Some(p.keep_sharp);
            r.face_angle = Some(p.face_angle);
        }
        K::Shrinkwrap(m) => {
            r.operand = Some(m.target.raw());
            r.mode = Some(m.params.mode.tag().to_string());
            r.offset = Some(m.params.offset);
        }
        K::Bevel(p) => {
            r.width = Some(p.width);
            r.angle = Some(p.angle);
            r.segments = (p.segments != 1).then_some(p.segments);
        }
        K::PathArray(m) => {
            r.operand = Some(m.path.raw());
            r.count = Some(m.params.count);
            r.spacing = Some(m.params.spacing);
            r.start = Some(m.params.start);
            r.shift = Some(m.params.offset.to_array());
            r.align = Some(m.params.align);
        }
        K::Boolean(b) => {
            r.operand = Some(b.operand.raw());
            r.operation = Some(
                match b.op {
                    BooleanOp::Difference => "difference",
                    BooleanOp::Union => "union",
                    BooleanOp::Intersect => "intersect",
                }
                .to_string(),
            );
        }
        #[allow(unreachable_patterns)]
        _ => return None,
    }
    Some(r)
}

/// A modifier back from its record; `None` for a kind this build does not
/// know, which is dropped rather than guessed at.
fn modifier_from(r: &ModifierRecord) -> Option<kreate_scene::modifier::ModifierInstance> {
    use kreate_mesh::modifiers::*;
    use kreate_scene::modifier::{BooleanModifier, ModifierInstance, ModifierKind as K};
    let v3 = |a: Option<[f32; 3]>, d: kreate_math::Vec3| {
        a.map(kreate_math::Vec3::from_array).unwrap_or(d)
    };
    let kind = match r.kind.as_str() {
        "mirror" => {
            let d = MirrorParams::default();
            let [x, y, z] = r.axes.unwrap_or([d.x, d.y, d.z]);
            K::Mirror(MirrorParams {
                x,
                y,
                z,
                merge_threshold: r.merge_threshold.unwrap_or(d.merge_threshold),
            })
        }
        "subdivide" => {
            let d = SubdivideParams::default();
            K::Subdivide(SubdivideParams {
                levels: r.levels.unwrap_or(d.levels),
                smooth: r.smooth.unwrap_or(d.smooth),
            })
        }
        "array" => {
            let d = ArrayParams::default();
            K::Array(ArrayParams {
                count: r.count.unwrap_or(d.count),
                relative: v3(r.relative, d.relative),
                constant: v3(r.constant, d.constant),
            })
        }
        "solidify" => {
            let d = SolidifyParams::default();
            K::Solidify(SolidifyParams {
                thickness: r.thickness.unwrap_or(d.thickness),
                offset: r.offset.unwrap_or(d.offset),
            })
        }
        "bevel" => {
            let d = BevelParams::default();
            K::Bevel(BevelParams {
                width: r.width.unwrap_or(d.width),
                angle: r.angle.unwrap_or(d.angle),
                segments: r.segments.unwrap_or(d.segments).clamp(1, 64),
            })
        }
        "path_array" => {
            let d = PathArrayParams::default();
            K::PathArray(kreate_scene::modifier::PathArrayModifier {
                path: kreate_scene::Uid::from_raw(r.operand.unwrap_or(0)),
                params: PathArrayParams {
                    count: r.count.unwrap_or(d.count),
                    spacing: r.spacing.unwrap_or(d.spacing),
                    start: r.start.unwrap_or(d.start),
                    offset: v3(r.shift, d.offset),
                    align: r.align.unwrap_or(d.align),
                },
            })
        }
        "triangulate" => K::Triangulate,
        "openings" => K::Openings,
        "weld" => {
            let d = WeldParams::default();
            K::Weld(WeldParams {
                distance: r.distance.unwrap_or(d.distance),
            })
        }
        "displace" => {
            let d = DisplaceParams::default();
            K::Displace(DisplaceParams {
                strength: r.strength.unwrap_or(d.strength),
                noise: r.noise.unwrap_or(d.noise),
                scale: r.scale.unwrap_or(d.scale),
            })
        }
        "simple_deform" => {
            let d = SimpleDeformParams::default();
            K::SimpleDeform(SimpleDeformParams {
                mode: r
                    .mode
                    .as_deref()
                    .and_then(DeformMode::from_tag)
                    .unwrap_or(d.mode),
                axis: r.axis.unwrap_or(d.axis).min(2),
                amount: r.amount.unwrap_or(d.amount),
            })
        }
        "screw" => {
            let d = ScrewParams::default();
            K::Screw(ScrewParams {
                axis: r.axis.unwrap_or(d.axis).min(2),
                angle: r.angle.unwrap_or(d.angle),
                pitch: r.pitch.unwrap_or(d.pitch),
                steps: r.segments.unwrap_or(d.steps).clamp(3, 512),
                turns: r.count.unwrap_or(d.turns).min(1000),
            })
        }
        "decimate" => {
            let d = DecimateParams::default();
            K::Decimate(DecimateParams {
                ratio: r.ratio.unwrap_or(d.ratio).clamp(0.0, 1.0),
            })
        }
        "shrinkwrap" => {
            let d = ShrinkwrapParams::default();
            K::Shrinkwrap(kreate_scene::modifier::ShrinkwrapModifier {
                target: kreate_scene::Uid::from_raw(r.operand.unwrap_or(0)),
                params: ShrinkwrapParams {
                    mode: r
                        .mode
                        .as_deref()
                        .and_then(WrapMode::from_tag)
                        .unwrap_or(d.mode),
                    offset: r.offset.unwrap_or(d.offset),
                },
            })
        }
        "weighted_normal" => {
            let d = kreate_mesh::modifiers::WeightedNormalParams::default();
            K::WeightedNormal(kreate_mesh::modifiers::WeightedNormalParams {
                weight: r.weight.unwrap_or(d.weight),
                threshold: r.angle.unwrap_or(d.threshold),
                keep_sharp: r.keep_sharp.unwrap_or(d.keep_sharp),
                face_angle: r.face_angle.unwrap_or(d.face_angle),
            })
        }
        "boolean" => K::Boolean(BooleanModifier {
            operand: kreate_scene::Uid::from_raw(r.operand.unwrap_or(0)),
            op: match r.operation.as_deref() {
                Some("union") => BooleanOp::Union,
                Some("intersect") => BooleanOp::Intersect,
                _ => BooleanOp::Difference,
            },
        }),
        _ => return None,
    };
    Some(ModifierInstance {
        kind,
        enabled: r.enabled,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IkRecord {
    pub bone: String,
    pub target: String,
    #[serde(default)]
    pub chain: u32,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pole: String,
    #[serde(default = "full_influence")]
    pub influence: f64,
}

/// One NLA strip; its action as an index into [`SceneFile::actions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NlaStripRecord {
    pub name: String,
    pub action: usize,
    pub start: f64,
    pub action_start: f64,
    pub action_end: f64,
    #[serde(default = "full_influence")]
    pub scale: f64,
    #[serde(default = "full_influence")]
    pub repeat: f64,
    #[serde(default = "full_influence")]
    pub influence: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extend: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Replace when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub blend_in: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub blend_out: f64,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// One bone constraint: its kind by name, so a reader that does not know a
/// kind can drop it rather than read it as another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConstraintRecord {
    pub bone: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_object: Option<u64>,
    #[serde(default = "full_influence")]
    pub influence: f64,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    /// A limit's range: radians for a rotation, metres for a location.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<[f64; 3]>,
}

fn full_influence() -> f64 {
    1.0
}

/// A timeline marker as the file holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerRecord {
    pub frame: i32,
    #[serde(default)]
    pub name: String,
    /// The camera bound to it, by its place in `objects`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<usize>,
}

/// A sound on the timeline. The file itself is `sounds/<k>.<ending>`, the
/// k-th sound's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundRecord {
    pub name: String,
    #[serde(default)]
    pub ending: String,
    pub start: f64,
    #[serde(default)]
    pub skip: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(default = "full_influence")]
    pub volume: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
}

/// A picture or a film to work from. The file itself is
/// `references/<file>.<ending>`: the same one for all that show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferenceRecord {
    pub file: usize,
    #[serde(default)]
    pub ending: String,
    pub size: [u32; 2],
    pub height: f64,
    #[serde(default = "full_influence")]
    pub opacity: f64,
    /// Absent for one that is seen where it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_camera: bool,
    pub start: f64,
    #[serde(default)]
    pub skip: f64,
    #[serde(default = "full_influence")]
    pub speed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectionRecord {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide: bool,
    #[serde(default)]
    pub objects: Vec<usize>,
}

/// The scene's design settings, when any is not the default. See
/// `kreate_scene::design`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DesignRecord {
    /// The length unit's tag; absent is metres. An unknown one — from a
    /// later version — reads as metres rather than failing the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_unit: Option<String>,
    /// The dimensions left on the scene, each its two or three points.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Vec<[f64; 3]>>,
    /// Kilograms per cubic metre, when not water's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f64>,
    /// The section view, when it is on: axis, offset, flip, cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<(u32, f64, bool, bool)>,
    /// The named parameters: name, expression, last value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<(String, String, f64)>,
    /// The tag of the unit they were written in, when it is another than the
    /// one lengths are shown in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_unit: Option<String>,
    /// What is held to an expression: `sketch` with the sketch's identity
    /// and the constraint's index, or `feature` with the body's identity
    /// and the feature's order; then the expression.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<(String, u64, u64, String)>,
    /// Where the timeline is rolled back to: the last feature built, by
    /// its order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback: Option<u64>,
    /// The assembly's mates, solved together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assembly_mates: Vec<AssemblyMateRecord>,
    /// The parts held still while the mates are solved, by identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grounded: Vec<u64>,
    /// The exploded view, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exploded: Option<ExplodedRecord>,
    /// The drawing sheets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<crate::sheet_record::SheetRecord>,
    /// A building's storeys: name, floor level and height, in metres.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub storeys: Vec<(String, f64, f64)>,
    /// A building's grid: name, the axis it is across (0 for X, 1 for Y), and
    /// where along it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grid: Vec<(String, u32, f64)>,
    /// The makes of the design.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configurations: Vec<ConfigurationRecord>,
    /// Which of them it is, by its place among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<usize>,
}

/// One make of a design: see `kreate_scene::design::Configuration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigurationRecord {
    pub name: String,
    /// What the parameters are in it: name and expression.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<(String, String)>,
    /// The features it leaves out: their body's identity and their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<(u64, u64)>,
}

/// One assembly mate: see `kreate_scene::assembly::AssemblyMate`. Each side is
/// the part's identity, a point and a direction in the part's own space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssemblyMateRecord {
    /// `planar`, `concentric`, `distance`, `parallel`, `perpendicular` or
    /// `angle`. One this build does not know is dropped, as a sketch's
    /// constraint is: the other mates still hold.
    pub kind: String,
    pub body_a: u64,
    pub anchor_a: [f64; 3],
    pub axis_a: [f64; 3],
    pub body_b: u64,
    pub anchor_b: [f64; 3],
    pub axis_b: [f64; 3],
    /// The kind's number: an offset or a distance in metres, an angle in
    /// radians. Absent for a kind without one, and for a concentric mate free
    /// to slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// A planar mate's faces look at each other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}

/// The exploded view: how far out, and where each part goes at one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExplodedRecord {
    pub factor: f64,
    #[serde(default)]
    pub offsets: Vec<(u64, [f64; 3])>,
}

/// The scene's render settings. See `kreate_scene::render`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRecord {
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    /// `png`, `exr` or `mp4`; anything else reads as PNG.
    pub format: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    pub denoise: bool,
    #[serde(default)]
    pub motion_blur: bool,
    /// Absent in files from before it was a setting: the four it always was.
    #[serde(default = "default_bounces")]
    pub bounces: u32,
    #[serde(default = "default_video_quality")]
    pub video_quality: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transparent_background: bool,
}

fn default_bounces() -> u32 {
    4
}

fn default_video_quality() -> u32 {
    2
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlaybackRecord {
    pub frame: f64,
    pub start: i32,
    pub end: i32,
    pub fps: f64,
    /// The shorter stretch that is played while one is worked on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<[i32; 2]>,
}

/// The scene graph, as the file describes it.
/// A camera datablock.
///
/// Physical parameters, in the units the instruments are labelled in — see
/// `kreate_scene::camera`, which is explicit that the focal length is stored
/// and the field of view is derived. Writing the angle instead would have made
/// this file the second source of truth about a camera's framing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraRecord {
    pub name: String,
    /// The datablock's identity, which outlives this file.
    #[serde(default)]
    pub uid: u64,
    /// `perspective` or `orthographic`.
    pub projection: String,
    pub focal_length_mm: f64,
    pub sensor_width_mm: f64,
    pub sensor_height_mm: f64,
    /// `auto`, `horizontal` or `vertical`.
    pub sensor_fit: String,
    pub ortho_scale: f64,
    pub clip_near: f64,
    pub clip_far: f64,
    /// Absent for a pinhole. Distinguished from a very large number because
    /// "no depth of field" and "almost none" are different code paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_stop: Option<f64>,
    pub focus_distance: f64,
    /// A fraction of one frame's interval, not a duration.
    pub shutter: f64,
    /// Sensitivity, as an ISO number.
    ///
    /// Defaulted rather than required, so a scene written before the exposure
    /// existed loads at the base sensitivity instead of at zero — which would
    /// be a black frame.
    #[serde(default = "default_iso")]
    pub iso: f64,
    /// The ±EV dial, in stops.
    #[serde(default)]
    pub exposure_compensation: f64,
    /// The light that looks white, in kelvin; daylight, where it is not said.
    #[serde(default = "daylight", skip_serializing_if = "is_daylight")]
    pub white_balance: f64,
    #[serde(default)]
    pub shift_x: f64,
    #[serde(default)]
    pub shift_y: f64,
    /// Whether the exposure is metered off the scene.
    ///
    /// Defaulted to *on*, which is what a file written before this existed
    /// should get: those files were saved under a fixed exposure that suited
    /// whatever lit them, and a metered one lands in the same place for the
    /// scenes where it did while fixing the ones where it did not.
    #[serde(default = "default_auto_exposure")]
    pub auto_exposure: bool,
    /// Whether the meter goes by the light in the picture too.
    ///
    /// Absent from a file written before it did. One whose brightness was put
    /// right by hand then keeps what it was set for: a room opened up by five
    /// stops would come out white if the meter did the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_picture: Option<bool>,
    /// The action it plays, as an index into [`SceneFile::actions`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<usize>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// What a camera that says nothing of its white is balanced for.
fn daylight() -> f64 {
    f64::from(kreate_math::DAYLIGHT)
}

fn is_daylight(kelvin: &f64) -> bool {
    *kelvin == daylight()
}

/// What a camera from before the exposure existed is read as.
fn default_iso() -> f64 {
    100.0
}

/// And what one from before the meter existed is read as. See the field.
fn default_auto_exposure() -> bool {
    true
}

/// A light datablock.
///
/// Intensity is in the unit the *kind* uses — candela for a point or a spot,
/// lux for a sun, nits for an area light — which is what `KHR_lights_punctual`
/// holds, so a glTF export is a copy rather than a conversion. Writing a unit
/// of our own would put a rounding step in every round trip and leave nobody
/// able to say which side was authoritative.
/// A light's measured shape: see `kreate_scene::Light::profile`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileRecord {
    pub name: String,
    pub samples: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightRecord {
    pub name: String,
    /// The datablock's identity, which outlives this file.
    #[serde(default)]
    pub uid: u64,
    /// `point`, `sun`, `spot` or `area`.
    pub kind: String,
    /// The tint, linear and in the working space.
    ///
    /// Linear because that is what the document holds and what glTF holds;
    /// encoding it here would put a transfer function in the middle of a round
    /// trip for no gain. Not an amount of light — that is `intensity`.
    pub color: [f32; 3],
    pub intensity: f64,
    /// Stops on top of `intensity`. Separate because `UsdLux` has both.
    pub exposure: f64,

    /// Metres, for a point or a spot: what makes the shadow soft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
    /// Radians, for a sun: how wide the source appears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angular_diameter: Option<f64>,
    /// Radians, for a spot: the full cone angle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cone_angle: Option<f64>,
    /// The fraction of a spot's cone that fades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<f64>,
    /// `rect`, `disc` or `ellipse`, for an area light.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// Metres. A disc uses `width` as its diameter and ignores `height`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Radians, for an area light: how far off the normal it emits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread: Option<f64>,

    pub cast_shadow: bool,
    pub affect_diffuse: bool,
    pub affect_specular: bool,
    /// Written when it is off, which few lights are.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible_to_camera: bool,
    pub max_bounces: u8,

    /// Index into [`SceneFile::actions`]: what animates this light.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<usize>,
    /// A measured luminaire's shape (an IES file's), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileRecord>,
    /// The colour of its light, in kelvin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// The identity of the picture in its beam or on its face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_uid: Option<u64>,
    /// Its channel in the light mixer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// A world datablock: what light arrives from no object in particular.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldRecord {
    pub name: String,
    #[serde(default)]
    pub uid: u64,
    /// `flat`, `image` or `sky`.
    pub background: String,
    /// The flat colour, linear — and for an image background, what to fall back
    /// to.
    ///
    /// A world's background is one thing or the other, so an image background
    /// has no flat colour of its own to write and the writer puts a neutral
    /// grey here. That matters because an image that cannot be resolved on
    /// load lands on this value, and black would read as a broken file rather
    /// than a missing texture.
    ///
    /// If a world ever holds both a colour *and* an image — which is how a
    /// shading graph would express it — this field becomes the real colour and
    /// nothing about the format changes.
    pub color: [f32; 3],
    /// The background image's *identity*, not its index.
    ///
    /// An identity because an image is a datablock in its own right, and it was
    /// written here for three minor versions before the archive could carry an
    /// image at all. That is the point: the pointer survived every save in
    /// between and started resolving the day `images/` arrived, with no change
    /// to this format. An index into a list that did not exist would have had
    /// to be invented and re-invented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_uid: Option<u64>,
    pub strength: f64,
    /// Radians about the up axis.
    pub rotation: f64,
    /// The sky, for a background that is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<SkyRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<FogRecord>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// See `kreate_scene::Sky`. What a file leaves out is as a clear sky has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyRecord {
    /// Radians: over the horizon, and from north by east.
    pub elevation: f64,
    pub azimuth: f64,
    pub haze: f64,
    pub ozone: f64,
    /// Metres.
    pub altitude: f64,
    pub clouds: f64,
    pub ground: [f32; 3],
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for SkyRecord {
    fn default() -> Self {
        Self::of(&kreate_scene::Sky::default())
    }
}

impl SkyRecord {
    fn of(sky: &kreate_scene::Sky) -> Self {
        Self {
            elevation: sky.elevation,
            azimuth: sky.azimuth,
            haze: sky.haze,
            ozone: sky.ozone,
            altitude: sky.altitude,
            clouds: sky.clouds,
            ground: sky.ground.to_array(),
            extra: BTreeMap::new(),
        }
    }

    fn sky(&self) -> kreate_scene::Sky {
        let [r, g, b] = self.ground;
        kreate_scene::Sky {
            elevation: self.elevation,
            azimuth: self.azimuth,
            haze: self.haze,
            ozone: self.ozone,
            altitude: self.altitude,
            clouds: self.clouds,
            ground: kreate_math::SceneRgb::new(r, g, b),
        }
    }
}

/// See `kreate_scene::Fog`. Metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FogRecord {
    pub visibility: f64,
    pub height: f64,
    pub base: f64,
    pub color: [f32; 3],
    pub ahead: f64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for FogRecord {
    fn default() -> Self {
        Self::of(&kreate_scene::Fog::default())
    }
}

impl FogRecord {
    fn of(fog: &kreate_scene::Fog) -> Self {
        Self {
            visibility: fog.visibility,
            height: fog.height,
            base: fog.base,
            color: fog.color.to_array(),
            ahead: fog.ahead,
            extra: BTreeMap::new(),
        }
    }

    fn fog(&self) -> kreate_scene::Fog {
        let [r, g, b] = self.color;
        kreate_scene::Fog {
            visibility: self.visibility,
            height: self.height,
            base: self.base,
            color: kreate_math::SceneRgb::new(r, g, b),
            ahead: self.ahead,
        }
    }
}

/// A material datablock.
///
/// The base colour is linear, like a light's tint and like glTF's own
/// `baseColorFactor`, so crossing this boundary is a copy rather than a
/// conversion. Alpha is beside it rather than in it, because a transfer
/// function applies to three channels and never to the fourth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaterialRecord {
    pub name: String,
    /// The datablock's identity, which outlives this file.
    #[serde(default)]
    pub uid: u64,
    /// Linear, bounded by one.
    pub base_color: [f32; 3],
    pub alpha: f32,
    pub metallic: f32,
    pub roughness: f32,
    /// The base colour texture's identity, if one is assigned.
    ///
    /// A uid and not an index, for the reason [`WorldRecord::image_uid`] is
    /// one: a position says where the image sits in today's file and an
    /// identity says which image it is. And absent rather than zero when there
    /// is none, so that a file written before this field existed reads as "no
    /// texture" rather than as "the image whose uid is zero".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_uid: Option<u64>,
    /// The packed metallic-roughness map's identity. Absent for none, for the
    /// reason `image_uid` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_uid: Option<u64>,
    /// The normal map's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_uid: Option<u64>,
    /// The glow's image, by identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission_uid: Option<u64>,
    /// The occlusion map, by identity, and its strength when it is not one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_uid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_strength: Option<f32>,
    /// The normal map's strength, written only when it is not one.
    ///
    /// Absent reads as one, which is the value every file written before this
    /// field had — so an old file and a new file that never touched the dial
    /// are byte-identical, and the golden file does not move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_strength: Option<f32>,
    /// The glow's colour and strength (nits), written only when it glows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<[f32; 4]>,
    /// Transmission and index of refraction, written only for a material
    /// that is not the default solid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmission: Option<[f32; 2]>,
    /// A thin sheet of glass. See `Material::thin`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thin: bool,
    /// Below what opacity the surface is cut away, for one that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_clip: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub double_sided: bool,
    /// The layers over the plain surface, written only when there are any:
    /// specular weight, coat and its roughness, sheen colour and roughness,
    /// anisotropy and its turn, then what scatters inside and what passing
    /// through keeps. See `SurfaceLayers::to_vec`; a shorter list (a file
    /// from before the later ones) leaves those at their defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<f32>>,
    /// The material's own node graph, when it uses one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<GraphRecord>,
    /// Index into [`SceneFile::actions`]: what animates this material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<usize>,
    /// Kilograms per cubic metre, when the material says what it weighs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f64>,
    /// The physical-material library entry it was made from, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical: Option<String>,
    /// Its own engineering figures, by name, each in the unit
    /// `kreate_scene::engineering::Property::unit` tells it in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub engineering: BTreeMap<String, f64>,
    /// How its pattern lies, written only where that is not as the library
    /// has it: its scale, then its turn about X, Y and Z in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<[f32; 4]>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// What a light is told to leave alone. See `kreate_scene::LightLinks`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LightLinksRecord {
    /// The objects its light gets to; absent is all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lit: Option<ReachRecord>,
    /// The objects that cast a shadow in it; absent is all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadowed: Option<ReachRecord>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Only `objects`, by their identities; or all but them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReachRecord {
    pub only: bool,
    pub objects: Vec<u64>,
}

fn reach_record(reach: &kreate_scene::Reach) -> Option<ReachRecord> {
    (!reach.is_all()).then(|| ReachRecord {
        only: reach.only,
        objects: reach.objects.iter().map(|u| u.raw()).collect(),
    })
}

fn reach_from(record: &Option<ReachRecord>) -> kreate_scene::Reach {
    record
        .as_ref()
        .map_or_else(Default::default, |r| kreate_scene::Reach {
            only: r.only,
            objects: (r.objects.iter())
                .map(|u| kreate_scene::Uid::from_raw(*u))
                .collect(),
        })
}

/// How an object looks where that is not what it is made of. See
/// `kreate_scene::document::Looks`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LooksRecord {
    /// What each slot shows, as indices into [`SceneFile::materials`]; `null`
    /// is what it is made of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Option<usize>>,
    /// Faces of a body in a slot of their own: a point on each, the way it
    /// looks there, its area and its slot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<FaceSlotRecord>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FaceSlotRecord {
    pub at: [f64; 3],
    pub normal: [f64; 3],
    pub area: f64,
    pub slot: u32,
}

/// A material's shading graph, as the file writes it.
///
/// Nodes by tag and flat numbers rather than by serde's view of the enum:
/// `NodeKind::tag` is the stable name the module docs promise, and inserting a
/// kind must not renumber every file. An image travels as an identity, for
/// the reason `MaterialRecord::image_uid` does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphRecord {
    pub nodes: Vec<NodeRecord>,
    /// `[from_node, from_socket, to_node, to_socket]`.
    pub links: Vec<[usize; 4]>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeRecord {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_uid: Option<u64>,
    /// What a group node holds; absent for every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Box<GroupRecord>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}

/// A node group's insides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupRecord {
    pub name: String,
    pub graph: GraphRecord,
    pub inputs: Vec<PortRecord>,
    pub outputs: Vec<PortRecord>,
}

/// One of a group's sockets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PortRecord {
    pub name: String,
    /// `color`, `scalar`, `vector` or `coordinate`.
    pub socket: String,
    /// `[node, socket]` inside the group.
    pub inner: Vec<[usize; 2]>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GeoGraphRecord {
    pub nodes: Vec<NodeRecord>,
    pub links: Vec<[usize; 3]>,
}

fn geo_record(graph: &kreate_scene::geonodes::GeoGraph) -> GeoGraphRecord {
    GeoGraphRecord {
        nodes: graph
            .nodes
            .iter()
            .map(|n| NodeRecord {
                name: n.name.clone(),
                kind: n.kind.tag().to_string(),
                position: n.position,
                values: n.kind.values(),
                image_uid: None,
                group: None,
                muted: false,
            })
            .collect(),
        links: graph
            .links
            .iter()
            .map(|l| [l.from_node, l.to_node, l.to_socket])
            .collect(),
    }
}

/// A record as a geometry graph; all or nothing, as a material's is.
fn geo_from_record(record: &GeoGraphRecord) -> Option<kreate_scene::geonodes::GeoGraph> {
    use kreate_scene::geonodes::{GeoGraph, GeoNode, GeoNodeKind};
    let mut graph = GeoGraph::default();
    for n in &record.nodes {
        graph.nodes.push(GeoNode {
            name: n.name.clone(),
            kind: GeoNodeKind::from_parts(&n.kind, &n.values)?,
            position: n.position,
        });
    }
    for [from, to, socket] in &record.links {
        let _ = graph.link(*from, *to, *socket);
    }
    Some(graph)
}

/// A graph as its record.
/// How deep groups may nest in a file.
const MAX_GROUP_DEPTH: usize = 16;

fn graph_record(graph: &kreate_scene::shader::ShaderGraph, document: &Document) -> GraphRecord {
    nodes_record(&graph.nodes, &graph.links, document)
}

fn nodes_record(
    nodes: &[kreate_scene::shader::Node],
    links: &[kreate_scene::shader::Link],
    document: &Document,
) -> GraphRecord {
    use kreate_scene::shader::NodeKind;
    let port = |p: &kreate_scene::shader::GroupPort| PortRecord {
        name: p.name.clone(),
        socket: p.socket.tag().to_string(),
        inner: p.inner.iter().map(|(n, s)| [*n, *s]).collect(),
    };
    GraphRecord {
        nodes: nodes
            .iter()
            .map(|node| NodeRecord {
                name: node.name.clone(),
                kind: node.kind.tag().to_string(),
                position: node.position,
                values: node.kind.values(),
                image_uid: match node.kind {
                    NodeKind::Image { image, .. } => image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    _ => None,
                },
                group: match &node.kind {
                    NodeKind::Group(g) => Some(Box::new(GroupRecord {
                        name: g.name.clone(),
                        graph: nodes_record(&g.nodes, &g.links, document),
                        inputs: g.inputs.iter().map(port).collect(),
                        outputs: g.outputs.iter().map(port).collect(),
                    })),
                    _ => None,
                },
                muted: node.muted,
            })
            .collect(),
        links: links
            .iter()
            .map(|l| [l.from_node, l.from_socket, l.to_node, l.to_socket])
            .collect(),
    }
}

/// A record as a graph, or `None` when it cannot be one.
///
/// **All or nothing.** A node of a kind this build does not know makes the
/// whole graph unreadable, and the material falls back to its flat fields —
/// which it kept for exactly this. A graph with the unknown node dropped would
/// load, draw, and be a different material with nothing saying so. Links are
/// checked the way the editor checks them, and one the graph refuses is
/// dropped: a wire is not a material, and the file can say anything.
fn graph_from_record(
    record: &GraphRecord,
    document: &Document,
) -> Option<kreate_scene::shader::ShaderGraph> {
    let graph = nodes_from_record(record, document, 0)?;
    graph.output()?;
    Some(graph)
}

/// A record's nodes and wires, as a graph that may have no surface — a
/// group's insides. All or nothing, as [`graph_from_record`].
fn nodes_from_record(
    record: &GraphRecord,
    document: &Document,
    depth: usize,
) -> Option<kreate_scene::shader::ShaderGraph> {
    // Groups inside groups, this deep and no deeper: a file can nest them
    // without end, and every level is a call.
    if depth > MAX_GROUP_DEPTH {
        return None;
    }
    use kreate_scene::shader::{GroupPort, Link, Node, NodeGroup, NodeKind, ShaderGraph, Socket};
    let mut graph = ShaderGraph {
        name: String::new(),
        linkage: Linkage::Local,
        uid: kreate_scene::Uid::NONE,
        nodes: Vec::with_capacity(record.nodes.len()),
        links: Vec::new(),
    };
    for node in &record.nodes {
        let kind = match (&node.group, node.kind.as_str()) {
            (Some(g), "group") => {
                let inner = nodes_from_record(&g.graph, document, depth + 1)?;
                // A port is kept only where its socket is there and of its
                // type: the file can say anything.
                let ports = |ports: &[PortRecord], outputs: bool| -> Option<Vec<GroupPort>> {
                    ports
                        .iter()
                        .map(|p| {
                            let socket = Socket::from_tag(&p.socket)?;
                            let mut inner: Vec<(usize, usize)> = p
                                .inner
                                .iter()
                                .filter(|[n, s]| {
                                    inner.nodes.get(*n).is_some_and(|node| {
                                        let types = if outputs {
                                            node.kind.outputs()
                                        } else {
                                            node.kind.inputs()
                                        };
                                        types.get(*s) == Some(&socket)
                                    })
                                })
                                .map(|[n, s]| (*n, *s))
                                .collect();
                            // Each inner socket once: a port naming one over
                            // and over is the same port.
                            inner.sort_unstable();
                            inner.dedup();
                            if outputs {
                                inner.truncate(1);
                            }
                            Some(GroupPort {
                                name: p.name.clone(),
                                socket,
                                inner,
                            })
                        })
                        .collect()
                };
                NodeKind::Group(Box::new(NodeGroup {
                    name: g.name.clone(),
                    inputs: ports(&g.inputs, false)?,
                    outputs: ports(&g.outputs, true)?,
                    nodes: inner.nodes,
                    links: inner.links,
                }))
            }
            _ => {
                let image = node
                    .image_uid
                    .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw)));
                NodeKind::from_parts(&node.kind, &node.values, image)?
            }
        };
        let mut made = Node::new(node.name.clone(), kind);
        made.position = node.position;
        made.muted = node.muted;
        graph.add_node(made)?;
    }
    for [from_node, from_socket, to_node, to_socket] in &record.links {
        let _ = graph.link(Link {
            from_node: *from_node,
            from_socket: *from_socket,
            to_node: *to_node,
            to_socket: *to_socket,
        });
    }
    Some(graph)
}

/// An image datablock, as the file describes it.
///
/// The pixels are not here: they are in `images/<key>.ktile`, where `<key>` is
/// this record's position in [`SceneFile::images`]. Everything that is *about*
/// the image rather than *in* it lives here, so that reading a document's
/// image list — what it is called, how big, what space its numbers are in —
/// does not mean opening every tile file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImageRecord {
    pub name: String,
    /// The datablock's identity, which outlives this file.
    ///
    /// Load bearing here in a way it is not for a mesh: a world's background
    /// names its image by uid ([`WorldRecord::image_uid`]), and has done since
    /// before images could be written at all.
    #[serde(default)]
    pub uid: u64,
    pub width: u32,
    pub height: u32,
    /// `rgba8`, `rgba16f` or `r8`.
    pub format: String,
    /// `srgb` or `raw`. §2.1's rule: never guessed, always written down.
    pub color_space: String,
    /// The path this image was loaded from, if it was.
    ///
    /// Kept even when the pixels are also in the archive, because it is the
    /// authored thing — a user who edits `sky.hdr` outside and reopens expects
    /// the new sky, and without the path there is nothing to reload from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Whether `images/<key>.ktile` exists for this record.
    ///
    /// A statement about the file rather than a preference. Today the writer
    /// packs every image that has pixels, which is what makes a `.kreate` a
    /// single file somebody can send: an unpacked document with a texture is a
    /// document that is broken on any other machine.
    ///
    /// The thrifty version — leave a `File` image's pixels out and reload them
    /// from `path` — is a later addition and needs nothing new here, which is
    /// why this is a field and not an assumption.
    #[serde(default)]
    pub packed: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SceneFile {
    pub objects: Vec<ObjectRecord>,
    /// Indices into `objects`, in user-visible order.
    pub roots: Vec<usize>,
    /// Mesh datablock identities, by the key the archive files them under.
    ///
    /// Beside the objects rather than inside them, because a mesh is not owned
    /// by an object: two may share one, and one may belong to none at all.
    ///
    /// Empty in a scene written before identities existed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mesh_uids: BTreeMap<String, u64>,
    /// Camera datablocks, in the order the document holds them.
    ///
    /// An object refers to one by its index here, the same way it refers to a
    /// parent — a within-file link that is rebuilt on load, for which a
    /// position is right. What has to outlive the file is the *identity*, and
    /// that is `CameraRecord::uid`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cameras: Vec<CameraRecord>,
    /// Light datablocks, in the order the document holds them. An object refers
    /// to one by its index here, like a camera.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lights: Vec<LightRecord>,
    /// Armature datablocks, in the order the document holds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub armatures: Vec<ArmatureRecord>,
    /// World datablocks. More than one, because a file holding a day setup and
    /// a night setup is the ordinary case and switching between them should not
    /// mean deleting one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worlds: Vec<WorldRecord>,
    /// Material datablocks, in the order the document holds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<MaterialRecord>,
    /// Image datablocks, in the order the document holds them. The pixels of
    /// the k-th are in `images/<k>.ktile` when [`ImageRecord::packed`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageRecord>,
    /// Each mesh's material slots, by the key the archive files the mesh
    /// under, as indices into `materials`.
    ///
    /// Beside the meshes rather than inside them, for the same reason their
    /// identities are: a slot list belongs to a mesh, and a mesh is not owned
    /// by an object.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mesh_slots: BTreeMap<String, Vec<Option<usize>>>,
    /// Index into `worlds`: which one is lighting the scene.
    ///
    /// `None` is a scene lit by nothing but its own lights, which is a real
    /// thing to want rather than a missing value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_world: Option<usize>,
    /// Every action, in the order objects' `action` indices count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionRecord>,
    /// The scene's clock. Absent when it is at its defaults, so a file that
    /// never touched the timeline reads as it did before there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback: Option<PlaybackRecord>,
    /// The render settings, when they are not the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderRecord>,
    /// The physics world, when it is not the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<crate::physics_record::WorldRecord>,
    /// The camera the scene is seen and rendered through, by its place in
    /// `objects`, when one is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_camera: Option<usize>,
    /// The timeline's markers, when there are any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<MarkerRecord>,
    /// What is heard while it plays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundRecord>,
    /// The 3D cursor, when it is anywhere but the world origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<[f64; 3]>,
    /// How the 3D cursor is turned (x, y, z, w), when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_rotation: Option<[f64; 4]>,
    /// The design settings, when they are not the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<DesignRecord>,
    /// Collections, when there are any: names, whether hidden, and which
    /// objects by their place in `objects`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<CollectionRecord>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// A light datablock as the file describes it.
///
/// The kind's parameters are flattened into optional fields rather than a
/// nested enum, so that a version-1 reader carries them through its `extra` map
/// and a person can read the file. Which fields are meaningful follows `kind`.
fn light_record(light: &kreate_scene::Light, document: &Document) -> LightRecord {
    use kreate_scene::{AreaShape, LightKind};

    let mut record = LightRecord {
        name: light.name.clone(),
        uid: light.uid.raw(),
        kind: light.kind.id().to_string(),
        color: light.color.to_array(),
        intensity: light.intensity,
        exposure: light.exposure,
        radius: None,
        angular_diameter: None,
        cone_angle: None,
        blend: None,
        shape: None,
        width: None,
        height: None,
        spread: None,
        cast_shadow: light.cast_shadow,
        affect_diffuse: light.affect_diffuse,
        affect_specular: light.affect_specular,
        visible_to_camera: light.visible_to_camera,
        max_bounces: light.max_bounces,
        profile: light.profile.as_ref().map(|p| ProfileRecord {
            name: p.name.clone(),
            samples: p.samples.clone(),
        }),
        temperature: light.temperature,
        picture_uid: (light.picture)
            .and_then(|i| document.image_uid(i))
            .map(|uid| uid.raw()),
        group: light.group.clone(),
        action: None,
        extra: BTreeMap::new(),
    };
    match light.kind {
        LightKind::Point { radius } => record.radius = Some(radius),
        LightKind::Sun { angular_diameter } => record.angular_diameter = Some(angular_diameter),
        LightKind::Spot {
            radius,
            cone_angle,
            blend,
        } => {
            record.radius = Some(radius);
            record.cone_angle = Some(cone_angle);
            record.blend = Some(blend);
        }
        LightKind::Area { shape, spread } => {
            record.spread = Some(spread);
            let (name, width, height) = match shape {
                AreaShape::Rect { width, height } => ("rect", width, height),
                // A disc's diameter goes in `width`, so that a reader that only
                // understands rectangles gets a panel of about the right size
                // rather than one of side zero.
                AreaShape::Disc { radius } => ("disc", radius * 2.0, radius * 2.0),
                AreaShape::Ellipse { width, height } => ("ellipse", width, height),
            };
            record.shape = Some(name.to_string());
            record.width = Some(width);
            record.height = Some(height);
        }
    }
    record
}

/// The light a record describes.
///
/// An unknown kind, or a kind missing the parameters it needs, falls back to
/// that kind's default rather than failing the load: a scene from a later
/// version is worth opening with one lamp the wrong size, and is not worth
/// refusing. The colour and the intensity survive either way, which is what
/// the eye notices first.
fn light_from_record(record: &LightRecord, document: &Document) -> kreate_scene::Light {
    use kreate_scene::{AreaShape, LightKind};

    let kind = match record.kind.as_str() {
        "sun" => LightKind::Sun {
            angular_diameter: record
                .angular_diameter
                .unwrap_or(LightKind::SUN_ANGULAR_DIAMETER),
        },
        "spot" => LightKind::Spot {
            radius: record.radius.unwrap_or(0.05),
            cone_angle: record
                .cone_angle
                .unwrap_or(45.0 * std::f64::consts::PI / 180.0),
            blend: record.blend.unwrap_or(0.15),
        },
        "area" => {
            let width = record.width.unwrap_or(1.0);
            let height = record.height.unwrap_or(width);
            LightKind::Area {
                shape: match record.shape.as_deref() {
                    Some("disc") => AreaShape::Disc {
                        radius: width * 0.5,
                    },
                    Some("ellipse") => AreaShape::Ellipse { width, height },
                    _ => AreaShape::Rect { width, height },
                },
                spread: record.spread.unwrap_or(std::f64::consts::PI),
            }
        }
        // Including anything this build has never heard of.
        _ => LightKind::Point {
            radius: record.radius.unwrap_or(0.05),
        },
    };

    kreate_scene::Light {
        name: record.name.clone(),
        linkage: Linkage::Local,
        uid: kreate_scene::Uid::NONE,
        kind,
        color: kreate_math::SceneRgb::new(record.color[0], record.color[1], record.color[2]),
        intensity: record.intensity,
        exposure: record.exposure,
        cast_shadow: record.cast_shadow,
        affect_diffuse: record.affect_diffuse,
        affect_specular: record.affect_specular,
        visible_to_camera: record.visible_to_camera,
        max_bounces: record.max_bounces,
        action: None,
        profile: record.profile.as_ref().map(|p| kreate_scene::LightProfile {
            name: p.name.clone(),
            samples: p
                .samples
                .iter()
                .map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 })
                .take(4096)
                .collect(),
        }),
        temperature: record.temperature.filter(|k| k.is_finite()),
        picture: (record.picture_uid)
            .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
        group: record.group.clone(),
    }
}

fn world_record(world: &kreate_scene::World, document: &Document) -> WorldRecord {
    use kreate_scene::Background;

    let (background, color, image_uid) = match world.background {
        Background::Flat(color) => ("flat", color, None),
        // The colour a flat background would have is not stored for an image
        // one, so a neutral grey stands in — the field exists so that turning
        // an image off lands somewhere sensible rather than on black.
        Background::Image(id) => (
            "image",
            kreate_math::SceneRgb::new(0.05, 0.05, 0.05),
            document.image_uid(id).map(|uid| uid.raw()),
        ),
        // A blue for a reader that does not know of skies.
        Background::Sky(_) => ("sky", kreate_math::SceneRgb::new(0.25, 0.45, 0.9), None),
    };
    WorldRecord {
        name: world.name.clone(),
        uid: world.uid.raw(),
        background: background.to_string(),
        color: color.to_array(),
        image_uid,
        strength: world.strength,
        rotation: world.rotation,
        sky: world.sky().as_ref().map(SkyRecord::of),
        fog: world.fog.as_ref().map(FogRecord::of),
        extra: BTreeMap::new(),
    }
}

/// The world a record describes.
///
/// An image background whose image is not in this document comes back as the
/// flat colour beside it. Now an error case rather than the ordinary one: since
/// minor 4 the archive carries images, so a background that does not resolve
/// means the image was removed or its record is from somewhere else.
///
/// The fallback stays, and the reason it is grey rather than black is the same
/// as it was: a missing texture should read as a missing texture.
fn world_from_record(record: &WorldRecord, document: &Document) -> kreate_scene::World {
    use kreate_scene::Background;

    let color = kreate_math::SceneRgb::new(record.color[0], record.color[1], record.color[2]);
    let background = match record.background.as_str() {
        "image" => record
            .image_uid
            .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw)))
            .map(Background::Image)
            .unwrap_or(Background::Flat(color)),
        "sky" => Background::Sky(record.sky.clone().unwrap_or_default().sky()),
        _ => Background::Flat(color),
    };
    kreate_scene::World {
        name: record.name.clone(),
        linkage: Linkage::Local,
        uid: kreate_scene::Uid::NONE,
        background,
        strength: record.strength,
        rotation: record.rotation,
        fog: record.fog.as_ref().map(FogRecord::fog),
    }
}

/// A part's mate, as the file holds it: see `kreate_scene::document::Mate`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MateRecord {
    /// The part it is against, by identity.
    pub target: u64,
    pub from: [f64; 3],
    pub from_normal: [f64; 3],
    pub to: [f64; 3],
    pub to_normal: [f64; 3],
    #[serde(default)]
    pub offset: f64,
    #[serde(default)]
    pub angle: f64,
}

/// An object's path to follow, as the file holds it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FollowPathRecord {
    /// The curve object, by identity.
    pub curve: u64,
    pub start: f64,
    pub frames: f64,
    #[serde(default)]
    pub offset: f64,
    #[serde(default = "yes")]
    pub follow: bool,
    #[serde(default)]
    pub cyclic: bool,
    /// Which of its axes goes forward; not said when it is +Y.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front: Option<String>,
}

/// A curve object's curve, as the file holds it. (An animation curve is a
/// [`CurveRecord`].)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CurveObjectRecord {
    pub splines: Vec<SplineRecord>,
    pub resolution: u32,
    pub bevel_depth: f64,
    pub bevel_resolution: u32,
    #[serde(default)]
    pub extrude: f64,
    #[serde(default = "yes")]
    pub fill_caps: bool,
    #[serde(default)]
    pub fill: bool,
}

fn yes() -> bool {
    true
}

/// One point of a spline in the file: position, left handle, right handle,
/// radius, tilt.
pub type SplinePointRecord = ([f64; 3], [f64; 3], [f64; 3], f64, f64);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SplineRecord {
    /// `bezier`, `poly` or `nurbs`.
    pub kind: String,
    pub closed: bool,
    pub points: Vec<SplinePointRecord>,
}

impl CurveObjectRecord {
    pub fn write(curve: &kreate_scene::curve::Curve) -> Self {
        Self {
            splines: curve
                .splines
                .iter()
                .map(|s| SplineRecord {
                    kind: s.kind.tag().to_string(),
                    closed: s.closed,
                    points: s
                        .points
                        .iter()
                        .map(|p| {
                            (
                                p.position.to_array(),
                                p.left.to_array(),
                                p.right.to_array(),
                                p.radius,
                                p.tilt,
                            )
                        })
                        .collect(),
                })
                .collect(),
            resolution: curve.resolution,
            bevel_depth: curve.bevel_depth,
            bevel_resolution: curve.bevel_resolution,
            extrude: curve.extrude,
            fill_caps: curve.fill_caps,
            fill: curve.fill,
        }
    }

    pub fn read(&self) -> kreate_scene::curve::Curve {
        use kreate_scene::curve::{Curve, CurvePoint, Spline, SplineKind};
        let finite = |v: [f64; 3]| v.iter().all(|x| x.is_finite());
        Curve {
            splines: self
                .splines
                .iter()
                .map(|s| Spline {
                    // A kind this build does not know is read as a polyline:
                    // the points are still where they were.
                    kind: SplineKind::from_tag(&s.kind).unwrap_or(SplineKind::Poly),
                    closed: s.closed,
                    points: s
                        .points
                        .iter()
                        .filter(|(p, l, r, _, _)| finite(*p) && finite(*l) && finite(*r))
                        .map(|(p, l, r, radius, tilt)| CurvePoint {
                            position: glam::DVec3::from_array(*p),
                            left: glam::DVec3::from_array(*l),
                            right: glam::DVec3::from_array(*r),
                            radius: if radius.is_finite() { *radius } else { 1.0 },
                            tilt: if tilt.is_finite() { *tilt } else { 0.0 },
                        })
                        .collect(),
                })
                .collect(),
            resolution: self.resolution.clamp(1, 64),
            bevel_depth: if self.bevel_depth.is_finite() {
                self.bevel_depth.max(0.0)
            } else {
                0.0
            },
            bevel_resolution: self.bevel_resolution.clamp(3, 256),
            extrude: if self.extrude.is_finite() {
                self.extrude.max(0.0)
            } else {
                0.0
            },
            fill_caps: self.fill_caps,
            fill: self.fill,
        }
    }
}

/// A document plus everything in the archive this build did not recognise.
pub struct Loaded {
    pub document: Document,
    pub manifest: Manifest,
    /// Entries kept so a save does not discard them. Hand back to [`write`].
    pub unknown: Vec<UnknownEntry>,
    /// The entries whose bytes are not the ones that were written: a disk's
    /// or a copy's fault. What could be read of them is in the document, which
    /// is worth more to whoever made it than being told that it is broken.
    pub damaged: Vec<String>,
}

/// An archive entry this build has no meaning for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownEntry {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The name [`CarriedFields`] travel under in [`Loaded::unknown`]. Not an
/// entry of the archive: they go back into the records they came from.
const CARRIED: &str = "carried-fields.json";

type Fields = BTreeMap<String, serde_json::Value>;

/// The fields of `scene.json` a newer build wrote and this one does not know,
/// kept from reading a file until it is saved again.
///
/// The document has nowhere to hold them, so they go round it, beside the
/// entries this build does not know and handed back the same way. By identity
/// rather than by place: what was deleted meanwhile takes its fields with it,
/// and nothing else is given them.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct CarriedFields {
    scene: Fields,
    objects: BTreeMap<u64, Fields>,
    cameras: BTreeMap<u64, Fields>,
    lights: BTreeMap<u64, Fields>,
    worlds: BTreeMap<u64, Fields>,
    materials: BTreeMap<u64, Fields>,
    images: BTreeMap<u64, Fields>,
}

impl CarriedFields {
    fn taken_from(scene: &SceneFile) -> Self {
        // A record with no identity has nothing to find it again by.
        fn by_uid<'a>(records: impl Iterator<Item = (u64, &'a Fields)>) -> BTreeMap<u64, Fields> {
            records
                .filter(|(uid, extra)| *uid != 0 && !extra.is_empty())
                .map(|(uid, extra)| (uid, extra.clone()))
                .collect()
        }
        Self {
            scene: scene.extra.clone(),
            objects: by_uid(scene.objects.iter().map(|r| (r.uid, &r.extra))),
            cameras: by_uid(scene.cameras.iter().map(|r| (r.uid, &r.extra))),
            lights: by_uid(scene.lights.iter().map(|r| (r.uid, &r.extra))),
            worlds: by_uid(scene.worlds.iter().map(|r| (r.uid, &r.extra))),
            materials: by_uid(scene.materials.iter().map(|r| (r.uid, &r.extra))),
            images: by_uid(scene.images.iter().map(|r| (r.uid, &r.extra))),
        }
    }

    /// As an entry to carry, or `None` when there is nothing to.
    fn entry(&self) -> Option<UnknownEntry> {
        let empty = self.scene.is_empty()
            && [
                &self.objects,
                &self.cameras,
                &self.lights,
                &self.worlds,
                &self.materials,
                &self.images,
            ]
            .iter()
            .all(|m| m.is_empty());
        if empty {
            return None;
        }
        Some(UnknownEntry {
            name: CARRIED.to_string(),
            bytes: serde_json::to_vec(self).ok()?,
        })
    }

    fn put_back(mut self, scene: &mut SceneFile) {
        fn give<'a>(
            records: impl Iterator<Item = (u64, &'a mut Fields)>,
            kept: &mut BTreeMap<u64, Fields>,
        ) {
            for (uid, extra) in records {
                if let Some(fields) = kept.remove(&uid) {
                    *extra = fields;
                }
            }
        }
        scene.extra = std::mem::take(&mut self.scene);
        give(
            scene.objects.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.objects,
        );
        give(
            scene.cameras.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.cameras,
        );
        give(
            scene.lights.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.lights,
        );
        give(
            scene.worlds.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.worlds,
        );
        give(
            scene.materials.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.materials,
        );
        give(
            scene.images.iter_mut().map(|r| (r.uid, &mut r.extra)),
            &mut self.images,
        );
    }
}

/// Serialises a document into a `.kreate` archive in memory.
pub fn write(
    document: &Document,
    manifest: &Manifest,
    unknown: &[UnknownEntry],
) -> Result<Vec<u8>, ContainerError> {
    let buffer = write_to(Cursor::new(Vec::new()), document, manifest, unknown)?;
    Ok(buffer.into_inner())
}

/// Streams a `.kreate` archive directly into `writer` without buffering the
/// entire zip archive in RAM.
pub fn write_to<W: Write + Seek>(
    mut writer: W,
    document: &Document,
    manifest: &Manifest,
    unknown: &[UnknownEntry],
) -> Result<W, ContainerError> {
    {
        let mut zip = zip::ZipWriter::new(&mut writer);

        // Zeroed, not "now". A zip stores a modification time per entry, and
        // taking it from the clock would make two saves of an unchanged document
        // differ in every entry — so version control would store a fresh copy of
        // a file whose contents never changed.
        //
        // Set explicitly even though `zip` currently defaults to a fixed date:
        // that default is only fixed because zip is built without its `time`
        // feature, and a feature is exactly the sort of thing another crate in
        // the graph can turn on without anyone noticing. Then the default
        // becomes the clock and determinism goes silently.
        let epoch = zip::DateTime::default();
        // And the system named as the maker: the zip writer takes the
        // platform's otherwise, and the same document saved on Windows
        // differed from one saved on a Mac by that one byte per entry.
        let text = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(epoch)
            .system(zip::System::Unix);
        // STORED, because a deflated entry cannot be memory mapped and mapping
        // is the entire reason `.kmesh` is laid out the way it is.
        let binary = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(epoch)
            .system(zip::System::Unix)
            .large_file(true);

        zip.start_file(MANIFEST, text)?;
        zip.write_all(&canonical_json(manifest)?)?;

        // Meshes keyed by their position in the document iteration, zero
        // padded so the order in the archive matches the order in the scene
        // whether it is read by a program or by a person running `unzip -l`.
        //
        // Position rather than arena index: an arena id carries a generation and
        // is only meaningful to the process that made it. Writing one to a file
        // would be writing down a pointer.
        let mut scene = SceneFile::default();
        let shown = references_of(document);
        let index_of: BTreeMap<ObjectId, usize> = document
            .objects()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        let keys: BTreeMap<MeshId, String> = document
            .meshes()
            .enumerate()
            .map(|(slot, (id, _))| (id, mesh_key(slot)))
            .collect();
        scene.mesh_uids = keys
            .iter()
            .filter_map(|(id, key)| {
                let uid = document.mesh_uid(*id)?;
                (!uid.is_none()).then(|| (key.clone(), uid.raw()))
            })
            .collect();

        let camera_index: BTreeMap<kreate_scene::document::CameraId, usize> = document
            .cameras()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        scene.cameras = document
            .cameras()
            .map(|(_, camera)| CameraRecord {
                name: camera.name.clone(),
                uid: camera.uid.raw(),
                projection: match camera.projection {
                    kreate_scene::Projection::Perspective => "perspective".to_string(),
                    kreate_scene::Projection::Orthographic => "orthographic".to_string(),
                },
                focal_length_mm: camera.focal_length_mm,
                sensor_width_mm: camera.sensor_width_mm,
                sensor_height_mm: camera.sensor_height_mm,
                sensor_fit: camera.sensor_fit.id().to_string(),
                ortho_scale: camera.ortho_scale,
                clip_near: camera.clip_near,
                clip_far: camera.clip_far,
                f_stop: camera.f_stop,
                focus_distance: camera.focus_distance,
                shutter: camera.shutter,
                iso: camera.iso,
                exposure_compensation: camera.exposure_compensation,
                white_balance: camera.white_balance,
                shift_x: camera.shift_x,
                shift_y: camera.shift_y,
                auto_exposure: camera.auto_exposure,
                meter_picture: Some(camera.meter_picture),
                // Its number is known once the actions are listed.
                action: None,
                extra: BTreeMap::new(),
            })
            .collect();

        let armature_index: BTreeMap<kreate_scene::ArmatureId, usize> = document
            .armatures()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        scene.armatures = document
            .armatures()
            .map(|(_, a)| ArmatureRecord {
                name: a.name.clone(),
                uid: a.uid.raw(),
                bones: a
                    .bones
                    .iter()
                    .map(|b| BoneRecord {
                        name: b.name.clone(),
                        parent: b.parent,
                        head: b.head.to_array(),
                        tail: b.tail.to_array(),
                        roll: b.roll,
                        connected: b.connected,
                        deform: b.deform,
                        select_head: b.select_head,
                        select_tail: b.select_tail,
                        shape: (b.shape != Default::default()).then(|| b.shape.tag().to_string()),
                        shape_size: (b.shape_size != 1.0).then_some(b.shape_size),
                        group: b.group.clone(),
                    })
                    .collect(),
                in_front: a.in_front,
                display: match a.display {
                    kreate_scene::armature::BoneDisplay::Octahedral => None,
                    kreate_scene::armature::BoneDisplay::Stick => Some("stick".into()),
                },
                groups: a
                    .groups
                    .iter()
                    .map(|g| BoneGroupRecord {
                        name: g.name.clone(),
                        color: g.color,
                        hidden: !g.visible,
                    })
                    .collect(),
                poses: a
                    .poses
                    .iter()
                    .map(|p| LibraryPoseRecord {
                        name: p.name.clone(),
                        bones: p
                            .bones
                            .iter()
                            .map(|(bone, t)| pose_bone_record(bone, t, false, None))
                            .collect(),
                    })
                    .collect(),
            })
            .collect();

        let material_index: BTreeMap<kreate_scene::MaterialId, usize> = document
            .materials()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        // Actions before the objects that name them, by position in this
        // list — the file's convention for a reference that is rewritten
        // wholesale on load.
        let action_index: std::collections::HashMap<kreate_scene::ActionId, usize> = document
            .actions()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        for (record, (_, camera)) in scene.cameras.iter_mut().zip(document.cameras()) {
            record.action = camera.action.and_then(|a| action_index.get(&a).copied());
        }
        scene.actions = document
            .actions()
            .map(|(_, a)| ActionRecord {
                name: a.name.clone(),
                uid: a.uid.raw(),
                animates: (a.animates != kreate_scene::DatablockKind::Object)
                    .then(|| a.animates.id().to_string()),
                curves: a
                    .curves
                    .iter()
                    .filter_map(|c| {
                        Some(CurveRecord {
                            extrapolation: (c.extrapolation
                                != kreate_scene::animation::Extrapolation::Constant)
                                .then(|| c.extrapolation.tag().to_string()),
                            property: c.path.property.to_string(),
                            index: c.path.index?,
                            keys: c
                                .keys
                                .iter()
                                .map(|k| KeyRecord {
                                    frame: k.frame,
                                    value: k.value,
                                    interpolation: (k.interpolation
                                        != kreate_scene::animation::Interpolation::default())
                                    .then(|| k.interpolation.tag().to_string()),
                                    selected: k.selected,
                                    slope: k.slope,
                                    slope_in: k.slope_in,
                                    reach: k.reach,
                                    reach_in: k.reach_in,
                                    easing: (k.easing != Default::default())
                                        .then(|| k.easing.tag().to_string()),
                                })
                                .collect(),
                        })
                    })
                    .collect(),
            })
            .collect();
        scene.cursor =
            (document.cursor != kreate_math::DVec3::ZERO).then(|| document.cursor.to_array());
        scene.cursor_rotation = (document.cursor_rotation != kreate_math::DQuat::IDENTITY)
            .then(|| document.cursor_rotation.to_array());
        scene.design = (!document.design.is_default()).then(|| design_record(&document.design));
        scene.collections = document
            .collections()
            .map(|(_, c)| CollectionRecord {
                name: c.name.clone(),
                hide: c.hide,
                objects: c
                    .objects
                    .iter()
                    .filter_map(|o| index_of.get(o).copied())
                    .collect(),
            })
            .collect();
        scene.scene_camera = document
            .scene_camera
            .and_then(|c| index_of.get(&c).copied());
        scene.markers = document
            .markers
            .iter()
            .map(|m| MarkerRecord {
                frame: m.frame,
                name: m.name.clone(),
                camera: m.camera.and_then(|c| index_of.get(&c).copied()),
            })
            .collect();
        scene.sounds = document
            .sounds
            .iter()
            .map(|s| SoundRecord {
                name: s.name.clone(),
                ending: s.ending.clone(),
                start: s.start,
                skip: s.skip,
                length: s.length,
                volume: s.volume,
                mute: s.mute,
            })
            .collect();
        scene.physics = crate::physics_record::write_world(&document.physics);
        scene.render =
            (document.render != kreate_scene::render::RenderSettings::default()).then(|| {
                let r = &document.render;
                RenderRecord {
                    width: r.width,
                    height: r.height,
                    samples: r.samples,
                    format: r.format.extension().to_string(),
                    output: r.output.clone(),
                    denoise: r.denoise,
                    motion_blur: r.motion_blur,
                    bounces: r.bounces,
                    video_quality: r.video_quality,
                    transparent_background: r.transparent_background,
                }
            });
        scene.playback =
            (document.playback != kreate_scene::animation::Playback::default()).then(|| {
                let p = document.playback;
                PlaybackRecord {
                    frame: p.frame,
                    start: p.start,
                    end: p.end,
                    fps: p.fps,
                    preview: p.preview.map(|(a, b)| [a, b]),
                }
            });
        scene.materials = document
            .materials()
            .map(|(_, m)| {
                let [r, g, b] = m.base_color.to_array();
                MaterialRecord {
                    name: m.name.clone(),
                    uid: m.uid.raw(),
                    base_color: [r, g, b],
                    alpha: m.alpha,
                    metallic: m.metallic,
                    roughness: m.roughness,
                    image_uid: m
                        .base_color_image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    metallic_roughness_uid: m
                        .metallic_roughness_image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    normal_uid: m
                        .normal_image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    emission_uid: m
                        .emission_image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    occlusion_uid: m
                        .occlusion_image
                        .and_then(|id| document.image_uid(id))
                        .map(|uid| uid.raw()),
                    occlusion_strength: (m.occlusion_strength != 1.0)
                        .then_some(m.occlusion_strength),
                    normal_strength: (m.normal_strength != 1.0).then_some(m.normal_strength),
                    // The colour too when it is dark: a light turned down to
                    // nothing comes back up the colour it was.
                    emission: (m.emission_strength != 0.0
                        || m.emission != kreate_math::SceneRgb::new(1.0, 1.0, 1.0))
                    .then_some([
                        m.emission.r,
                        m.emission.g,
                        m.emission.b,
                        m.emission_strength,
                    ]),
                    transmission: (m.transmission != 0.0 || m.ior != 1.5)
                        .then_some([m.transmission, m.ior]),
                    thin: m.thin,
                    alpha_clip: m.alpha_clip,
                    double_sided: m.double_sided,
                    layers: (!m.layers.is_plain()).then(|| m.layers.to_vec()),
                    graph: m.graph.as_ref().map(|g| graph_record(g, document)),
                    action: m.action.and_then(|a| action_index.get(&a).copied()),
                    density: m.density,
                    physical: m.physical.clone(),
                    engineering: m
                        .engineering
                        .iter()
                        .map(|(p, v)| (p.tag().to_string(), v))
                        .collect(),
                    grain: (!m.grain.is_plain()).then(|| {
                        let [x, y, z] = m.grain.turn;
                        [m.grain.scale, x, y, z]
                    }),
                    extra: BTreeMap::new(),
                }
            })
            .collect();
        scene.mesh_slots = keys
            .iter()
            .filter_map(|(id, key)| {
                let slots = document.mesh_slots(*id);
                if slots.is_empty() {
                    return None;
                }
                Some((
                    key.clone(),
                    slots
                        .iter()
                        .map(|s| s.and_then(|m| material_index.get(&m).copied()))
                        .collect(),
                ))
            })
            .collect();

        let light_index: BTreeMap<kreate_scene::LightId, usize> = document
            .lights()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        scene.lights = document
            .lights()
            .map(|(_, light)| {
                let mut record = light_record(light, document);
                record.action = light.action.and_then(|a| action_index.get(&a).copied());
                record
            })
            .collect();

        // Before the worlds, because a world's background names an image and
        // the record has to exist for the name to mean anything. The document's
        // own order is the archive's, the same rule as every other datablock.
        scene.images = document
            .images()
            .map(|(_, image)| ImageRecord {
                name: image.name.clone(),
                uid: image.uid.raw(),
                width: image.width(),
                height: image.height(),
                format: image.format.id().to_string(),
                color_space: image.color_space.id().to_string(),
                path: match &image.source {
                    kreate_scene::Source::File(path) => Some(path.to_string_lossy().into_owned()),
                    _ => None,
                },
                // Every image that holds anything. See `ImageRecord::packed`
                // for why that and not something cleverer.
                packed: image.resident_tiles() > 0,
                extra: BTreeMap::new(),
            })
            .collect();

        let world_index: BTreeMap<kreate_scene::WorldId, usize> = document
            .worlds()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        scene.worlds = document
            .worlds()
            .map(|(_, world)| world_record(world, document))
            .collect();
        scene.active_world = document
            .active_world()
            .and_then(|id| world_index.get(&id).copied());

        for (id, object) in document.objects() {
            let mesh = match object.data {
                ObjectData::Mesh(m) => keys.get(&m).cloned(),
                _ => None,
            };
            let camera = match object.data {
                ObjectData::Camera(c) => camera_index.get(&c).copied(),
                _ => None,
            };
            let light = match object.data {
                ObjectData::Light(l) => light_index.get(&l).copied(),
                _ => None,
            };
            let armature = match object.data {
                ObjectData::Armature(a) => armature_index.get(&a).copied(),
                _ => None,
            };
            // Only the bones that are not simply at rest and unselected: the
            // pose is sparse in the document and stays so in the file.
            let pose: Vec<PoseBoneRecord> = object
                .pose
                .bones
                .iter()
                .filter(|b| {
                    b.selected
                        || b.euler.is_some()
                        || b.transform != kreate_math::DTransform::IDENTITY
                })
                .map(|b| pose_bone_record(&b.name, &b.transform, b.selected, b.euler))
                .collect();
            let t = &object.transform;
            let m = object.parent_inverse;
            scene.objects.push(ObjectRecord {
                name: object.name.clone(),
                uid: object.uid.raw(),
                parent: object.parent.and_then(|p| index_of.get(&p).copied()),
                translation: t.translation.to_array(),
                rotation: [t.rotation.x, t.rotation.y, t.rotation.z, t.rotation.w],
                angles: (object.euler != glam::DVec3::ZERO && object.euler.is_finite())
                    .then(|| object.euler.to_array()),
                scale: t.scale.to_array(),
                parent_inverse: affine_to_array(&m),
                parent_bone: object.parent_bone.clone(),
                mesh,
                camera,
                light,
                armature,
                pose,
                active_bone: object.pose.active.clone(),
                constraints:
                    object
                        .pose
                        .constraints
                        .iter()
                        .map(|c| {
                            let (min, max) = match &c.kind {
                                kreate_scene::armature::ConstraintKind::LimitRotation {
                                    min,
                                    max,
                                }
                                | kreate_scene::armature::ConstraintKind::LimitLocation {
                                    min,
                                    max,
                                } => (Some(min.to_array()), Some(max.to_array())),
                                _ => (None, None),
                            };
                            ConstraintRecord {
                                bone: c.bone.clone(),
                                kind: kreate_scene::armature::ConstraintKind::NAMES
                                    [c.kind.index() as usize]
                                    .to_string(),
                                target: c.target.clone(),
                                target_object: c.target_object.map(|u| u.raw()),
                                influence: c.influence,
                                enabled: c.enabled,
                                min,
                                max,
                            }
                        })
                        .collect(),
                ik: object
                    .pose
                    .ik
                    .iter()
                    .map(|c| IkRecord {
                        bone: c.bone.clone(),
                        target: c.target.clone(),
                        chain: c.chain,
                        enabled: c.enabled,
                        pole: c.pole.clone(),
                        influence: c.influence,
                    })
                    .collect(),
                skin: object.skin.map(|u| u.raw()),
                preserve_volume: object.preserve_volume,
                active_group: object.active_group.clone(),
                shape_keys: object
                    .shape_keys
                    .iter()
                    .map(|k| (k.name.clone(), k.value))
                    .collect(),
                active_shape: object.active_shape.clone(),
                editing_shape: object.editing_shape.clone(),
                physics: crate::physics_record::write(&object.physics),
                robot: object.robot.as_ref().map(RobotRecord::write),
                curve: object.curve.as_ref().map(CurveObjectRecord::write),
                path: object.path.as_ref().map(|p| FollowPathRecord {
                    curve: p.curve.raw(),
                    start: p.start,
                    frames: p.frames,
                    offset: p.offset,
                    follow: p.follow,
                    cyclic: p.cyclic,
                    front: (p.front != Default::default()).then(|| p.front.tag().into()),
                }),
                mate: object.mate.as_ref().map(|m| MateRecord {
                    target: m.target.raw(),
                    from: m.from.to_array(),
                    from_normal: m.from_normal.to_array(),
                    to: m.to.to_array(),
                    to_normal: m.to_normal.to_array(),
                    offset: m.offset,
                    angle: m.angle,
                }),
                reference: object.reference.as_deref().map(|r| ReferenceRecord {
                    file: shown
                        .iter()
                        .position(|s| std::sync::Arc::ptr_eq(&s.data, &r.data))
                        .unwrap_or(shown.len()),
                    ending: r.ending.clone(),
                    size: r.size,
                    height: r.height,
                    opacity: r.opacity,
                    depth: (r.depth != Default::default()).then(|| r.depth.tag().into()),
                    in_camera: r.in_camera,
                    start: r.start,
                    skip: r.skip,
                    speed: r.speed,
                }),
                generator: object.generator.clone(),
                host_face: object.host_face.map(|hf| FaceRefRecord {
                    feature_order: hf.feature_order,
                    normal: hf.normal,
                    center: hf.center,
                    area: hf.area,
                    surface_kind: hf.surface_kind,
                }),
                entity_uid: object.entity_uid.clone(),
                engineering_kind: object.engineering_kind.clone(),
                engineering_props: (!object.engineering_props.is_empty()).then(|| {
                    EngineeringPropsRecord {
                        stroke_mm: object.engineering_props.stroke_mm,
                        power_kw: object.engineering_props.power_kw,
                        material: object.engineering_props.material.clone(),
                        kynex_template: object.engineering_props.kynex_template.clone(),
                        mass_kg: object.engineering_props.mass_kg,
                        mount_points: object.engineering_props.mount_points.clone(),
                        extra: object.engineering_props.extra.clone(),
                    }
                }),
                material_overrides: object
                    .material_overrides
                    .iter()
                    .map(|s| s.and_then(|m| material_index.get(&m).copied()))
                    .collect(),
                looks: (!object.looks.is_empty()).then(|| LooksRecord {
                    slots: (object.looks.slots.iter())
                        .map(|s| s.and_then(|m| material_index.get(&m).copied()))
                        .collect(),
                    faces: (object.looks.faces.iter())
                        .map(|f| FaceSlotRecord {
                            at: f.at,
                            normal: f.normal,
                            area: f.area,
                            slot: f.slot,
                        })
                        .collect(),
                    extra: BTreeMap::new(),
                }),
                light_links: (!object.light_links.is_all()).then(|| LightLinksRecord {
                    lit: reach_record(&object.light_links.lit),
                    shadowed: reach_record(&object.light_links.shadowed),
                    extra: BTreeMap::new(),
                }),
                action: object.action.and_then(|a| action_index.get(&a).copied()),
                nla: object
                    .nla
                    .iter()
                    .filter_map(|s| {
                        Some(NlaStripRecord {
                            name: s.name.clone(),
                            action: *action_index.get(&s.action)?,
                            start: s.start,
                            action_start: s.action_start,
                            action_end: s.action_end,
                            scale: s.scale,
                            repeat: s.repeat,
                            influence: s.influence,
                            extend: (s.extend != kreate_scene::nla::NlaExtend::HoldForward)
                                .then(|| s.extend.tag().to_string()),
                            mute: s.mute,
                            blend: (s.blend != kreate_scene::nla::NlaBlend::Replace)
                                .then(|| s.blend.tag().to_string()),
                            blend_in: s.blend_in,
                            blend_out: s.blend_out,
                        })
                    })
                    .collect(),
                drivers: object
                    .drivers
                    .iter()
                    .map(|d| DriverRecord {
                        property: d.property.to_string(),
                        index: d.index,
                        expression: d.expression.clone(),
                        variables: d
                            .variables
                            .iter()
                            .map(|v| DriverVariableRecord {
                                name: v.name.clone(),
                                target: v.target.raw(),
                                property: v.property.to_string(),
                                index: v.index,
                            })
                            .collect(),
                    })
                    .collect(),
                modifiers: object
                    .modifiers
                    .iter()
                    .filter_map(modifier_record)
                    .collect(),
                geometry_nodes: object.geometry_nodes.as_ref().map(geo_record),
                sketch: object
                    .sketch
                    .iter()
                    .map(|c| (c.tag().to_string(), c.parts().0, c.parts().1, c.at()))
                    .collect(),
                sketch_lines: object.sketch_lines.clone(),
                drawing: object.drawing.as_deref().map(crate::drawing_record::record),
                features: features_record(object),
                visible: object.visible,
                selectable: object.selectable,
                linked: match &object.linkage {
                    Linkage::Local => None,
                    Linkage::Linked { library, name } => Some([library.clone(), name.clone()]),
                },
                extra: BTreeMap::new(),
            });
            let _ = id;
        }
        scene.roots = document
            .roots()
            .iter()
            .filter_map(|id| index_of.get(id).copied())
            .collect();

        if let Some(entry) = unknown.iter().find(|e| e.name == CARRIED) {
            if let Ok(carried) = serde_json::from_slice::<CarriedFields>(&entry.bytes) {
                carried.put_back(&mut scene);
            }
        }

        zip.start_file(SCENE, text)?;
        let scene_bytes = canonical_json(&scene)?;
        // Read back before it is kept. A number that is not finite is
        // written as `null`, which nothing reads as a number: the save
        // "worked" and the file never opened again. Refused here, the file
        // there was stays, and the save says why.
        serde_json::from_slice::<SceneFile>(&scene_bytes).map_err(|source| {
            ContainerError::Json {
                entry: format!("{SCENE} (a value that is not a finite number?)"),
                source,
            }
        })?;
        zip.write_all(&scene_bytes)?;

        {
            use rayon::prelude::*;
            const STREAM_BATCH: usize = 8;
            let meshes_vec: Vec<(usize, &kreate_mesh::MeshData)> = document
                .meshes()
                .enumerate()
                .map(|(slot, (_, m))| (slot, m))
                .collect();
            for chunk in meshes_vec.chunks(STREAM_BATCH) {
                let encoded: Vec<(usize, Vec<u8>)> = if chunk.len() > 1 {
                    chunk
                        .par_iter()
                        .map(|&(slot, mesh)| (slot, crate::kmesh::write(mesh, &[])))
                        .collect()
                } else {
                    chunk
                        .iter()
                        .map(|&(slot, mesh)| (slot, crate::kmesh::write(mesh, &[])))
                        .collect()
                };
                for (slot, bytes) in encoded {
                    zip.start_file(format!("{MESH_DIR}{}.kmesh", mesh_key(slot)), binary)?;
                    zip.write_all(&bytes)?;
                }
            }

            // STORED like the meshes, and for the same reason: a deflated entry
            // cannot be memory mapped, and a tile being already the shape a sampler
            // addresses is the whole of what `.ktile` buys.
            // Straight from the document: they are the bulk of a furnished
            // scene, and copies of eight at a time were half a gigabyte.
            for (slot, (_, image)) in document.images().enumerate() {
                if image.resident_tiles() == 0 {
                    continue;
                }
                zip.start_file(format!("{IMAGE_DIR}{}.ktile", mesh_key(slot)), binary)?;
                crate::ktile::write_to(image, &mut zip)?;
            }
        }

        // What is worked from, and the sounds: each the file it was, packed
        // already, whatever it is.
        for (k, shown) in references_of(document).into_iter().enumerate() {
            zip.start_file(entry_in(REFERENCE_DIR, k, &shown.ending), binary)?;
            zip.write_all(&shown.data)?;
        }
        for (k, sound) in document.sounds.iter().enumerate() {
            zip.start_file(entry_in(SOUND_DIR, k, &sound.ending), binary)?;
            zip.write_all(&sound.data)?;
        }

        // The bake, so a baked scene opens baked. STORED: it is mostly floats
        // that do not compress, and it is read whole.
        if !document.physics_cache.is_empty() {
            zip.start_file(PHYSICS_BAKE, binary)?;
            zip.write_all(&crate::kbake::write(&document.physics_cache))?;
        }

        // Last, and in the order they arrived, so their presence does not
        // disturb the position of anything else.
        for entry in unknown.iter().filter(|e| e.name != CARRIED) {
            zip.start_file(&entry.name, text)?;
            zip.write_all(&entry.bytes)?;
        }
        zip.finish()?;
    }
    Ok(writer)
}

/// Parses a `.kreate` archive from an in-memory or memory-mapped byte slice,
/// reading `STORED` meshes and images where they lie in it, with no copy of
/// them made on the way, and decoding them side by side on every core.
pub fn read_slice(archive: &[u8]) -> Result<Loaded, ContainerError> {
    let mut loaded = read_as_written_inner(std::io::Cursor::new(archive), Some(archive))?;
    kreate_scene::drawing_migrate::sketches_to_drawings(&mut loaded.document);
    Ok(loaded)
}

/// Parses a `.kreate` archive, bringing what an older build wrote up to
/// this one: a sketch of points and lines is a drawing now
/// (`kreate_scene::drawing_migrate`).
pub fn read<R: Read + Seek>(reader: R) -> Result<Loaded, ContainerError> {
    let mut loaded = read_as_written(reader)?;
    kreate_scene::drawing_migrate::sketches_to_drawings(&mut loaded.document);
    Ok(loaded)
}

/// Parses a `.kreate` archive as it was written, nothing brought up to
/// date: what a test of an old file reads it with.
pub fn read_as_written<R: Read + Seek>(reader: R) -> Result<Loaded, ContainerError> {
    read_as_written_inner(reader, None)
}

fn read_as_written_inner<R: Read + Seek>(
    reader: R,
    mapped: Option<&[u8]>,
) -> Result<Loaded, ContainerError> {
    use rayon::prelude::*;

    let mut zip = zip::ZipArchive::new(reader)?;
    // Every entry is read whole, so what they inflate to is bounded: a small
    // file of deflated zeros would otherwise take the machine's memory.
    let mut budget = crate::archive::Budget::default();

    let manifest: Manifest = {
        let mut file = zip
            .by_name(MANIFEST)
            .map_err(|_| ContainerError::NotAKreateDocument("no manifest.json".into()))?;
        let text = budget.read_string(&mut file)?;
        serde_json::from_str(&text).map_err(|source| ContainerError::Json {
            entry: MANIFEST.to_string(),
            source,
        })?
    };
    if manifest.format != FORMAT {
        return Err(ContainerError::NotAKreateDocument(format!(
            "format is {:?}",
            manifest.format
        )));
    }
    if manifest.min_reader_major > VERSION_MAJOR {
        return Err(ContainerError::TooNew {
            needed: manifest.min_reader_major,
        });
    }

    let scene: SceneFile = {
        let mut file = zip
            .by_name(SCENE)
            .map_err(|_| ContainerError::NotAKreateDocument("no scene.json".into()))?;
        let text = budget.read_string(&mut file)?;
        serde_json::from_str(&text).map_err(|source| ContainerError::Json {
            entry: SCENE.to_string(),
            source,
        })?
    };

    // Every entry, so unknown ones can be carried through.
    let names = zip
        .file_names()
        .map(|name| name.map(|name| name.into_owned()))
        .collect::<Result<Vec<String>, _>>()?;
    let mut raw_meshes: Vec<(String, RawBytes<'_>)> = Vec::new();
    let mut image_tiles: BTreeMap<String, RawBytes<'_>> = BTreeMap::new();
    let mut unknown = Vec::new();
    let mut bake = None;
    let mut sounds: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let heard: Vec<String> = scene
        .sounds
        .iter()
        .enumerate()
        .map(|(k, s)| entry_in(SOUND_DIR, k, &s.ending))
        .collect();
    let mut references: BTreeMap<String, std::sync::Arc<Vec<u8>>> = BTreeMap::new();
    let seen: Vec<String> = scene
        .objects
        .iter()
        .filter_map(|o| o.reference.as_ref())
        .map(|r| entry_in(REFERENCE_DIR, r.file, &r.ending))
        .collect();
    for name in names {
        if name == MANIFEST || name == SCENE {
            continue;
        }
        if let Some(key) = name
            .strip_prefix(MESH_DIR)
            .and_then(|k| k.strip_suffix(".kmesh"))
        {
            let raw = RawBytes::of(&mut zip.by_name(&name)?, mapped, &mut budget)?;
            raw_meshes.push((key.to_string(), raw));
            continue;
        }
        if let Some(key) = name
            .strip_prefix(IMAGE_DIR)
            .and_then(|k| k.strip_suffix(".ktile"))
        {
            // Kept as bytes and decoded beside its record, because the record
            // is what says whose pixels these are.
            let raw = RawBytes::of(&mut zip.by_name(&name)?, mapped, &mut budget)?;
            image_tiles.insert(key.to_string(), raw);
            continue;
        }
        if name == CARRIED {
            // Never written, so one in a file is not ours to believe.
            continue;
        }
        let mut file = zip.by_name(&name)?;
        let bytes = budget.read(&mut file)?;
        if heard.contains(&name) {
            sounds.insert(name, bytes);
        } else if seen.contains(&name) {
            references.insert(name, std::sync::Arc::new(bytes));
        } else if name == PHYSICS_BAKE {
            // A bake this build cannot read is dropped, not carried: it would
            // be a record of a simulation the scene may no longer match.
            bake = crate::kbake::read(&bytes);
        } else if !name.ends_with('/') {
            // A directory entry carries nothing and is recreated by the writer;
            // anything else is content this build cannot interpret and must not
            // discard.
            unknown.push(UnknownEntry { name, bytes });
        }
    }

    if let Some(entry) = CarriedFields::taken_from(&scene).entry() {
        unknown.push(entry);
    }

    let damaged = std::sync::Mutex::new(Vec::new());
    let whole = |raw: &RawBytes<'_>, entry: String| {
        if !raw.is_whole() {
            damaged
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(entry);
        }
    };
    let read_meshes = || -> Result<Vec<(String, MeshData)>, ContainerError> {
        raw_meshes
            .into_par_iter()
            .map(|(key, raw)| {
                whole(&raw, format!("{MESH_DIR}{key}.kmesh"));
                let mut loaded =
                    crate::kmesh::read(&raw.bytes).map_err(|source| ContainerError::Mesh {
                        key: key.clone(),
                        source,
                    })?;
                rename_legacy_uv(&mut loaded.mesh);
                Ok((key, loaded.mesh))
            })
            .collect()
    };
    // The images' tiles, in the order of their records; none for an image
    // whose tile file is not there.
    let read_images = || -> Result<Vec<Option<kreate_scene::Image>>, ContainerError> {
        let one = |(slot, record): (usize, &ImageRecord)| {
            let key = mesh_key(slot);
            let Some(raw) = image_tiles.get(&key) else {
                return Ok(None);
            };
            whole(raw, format!("{IMAGE_DIR}{key}.ktile"));
            crate::ktile::read(&raw.bytes, &record.name)
                .map(Some)
                .map_err(|source| ContainerError::Image { key, source })
        };
        scene.images.par_iter().enumerate().map(one).collect()
    };
    let (decoded, images) = rayon::join(read_meshes, read_images);
    let meshes: BTreeMap<String, MeshData> = decoded?.into_iter().collect();
    let images = images?;
    let mut damaged = damaged
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    damaged.sort();

    let mut document = Document::new();
    let mut mesh_ids: BTreeMap<String, kreate_scene::MeshId> = BTreeMap::new();
    for (key, mesh) in meshes {
        // A scene written before identities existed has none to restore, and
        // gets fresh ones. It has no curves in it either, so nothing is
        // orphaned by that.
        let id = match scene.mesh_uids.get(&key) {
            Some(raw) => document.restore_mesh(mesh, kreate_scene::Uid::from_raw(*raw)),
            None => document.add_mesh(mesh),
        };
        mesh_ids.insert(key, id);
    }

    let mut camera_ids: Vec<kreate_scene::document::CameraId> =
        Vec::with_capacity(scene.cameras.len());
    for record in &scene.cameras {
        // An unknown projection or sensor fit falls back to the default rather
        // than failing the load. A scene from a later version is worth opening
        // with one camera framed wrongly; it is not worth refusing.
        let camera = kreate_scene::Camera {
            name: record.name.clone(),
            linkage: Linkage::Local,
            uid: kreate_scene::Uid::NONE,
            projection: match record.projection.as_str() {
                "orthographic" => kreate_scene::Projection::Orthographic,
                _ => kreate_scene::Projection::Perspective,
            },
            auto_exposure: record.auto_exposure,
            meter_picture: record
                .meter_picture
                .unwrap_or(record.exposure_compensation == 0.0),
            focal_length_mm: record.focal_length_mm,
            sensor_width_mm: record.sensor_width_mm,
            sensor_height_mm: record.sensor_height_mm,
            sensor_fit: kreate_scene::SensorFit::from_id(&record.sensor_fit).unwrap_or_default(),
            ortho_scale: record.ortho_scale,
            clip_near: record.clip_near,
            clip_far: record.clip_far,
            f_stop: record.f_stop,
            focus_distance: record.focus_distance,
            shutter: record.shutter,
            iso: record.iso,
            exposure_compensation: record.exposure_compensation,
            white_balance: record.white_balance,
            shift_x: record.shift_x,
            shift_y: record.shift_y,
            // Once there are actions to find it among.
            action: None,
        };
        camera_ids.push(document.restore_camera(camera, kreate_scene::Uid::from_raw(record.uid)));
    }

    // Before anything that can name an image: a world's background and now a
    // material's base colour both resolve a uid against the document, and a
    // resolution that runs first finds nothing and silently falls back. The
    // world's has been written since minor 2 and did not resolve until minor 4,
    // because until then there was nothing to resolve to.
    for (slot, (record, tiles)) in scene.images.iter().zip(images).enumerate() {
        let mut image = match tiles {
            Some(image) => image,
            // Declared and empty, which is a real state: a 16K texture nobody
            // has painted costs its dimensions and a vector of absences. Also
            // what a record whose tile file went missing comes back as — the
            // image is still in the document and still named, so what breaks is
            // the picture and not the file.
            None => kreate_scene::Image::try_new(
                record.name.clone(),
                record.width,
                record.height,
                kreate_scene::PixelFormat::from_id(&record.format).unwrap_or_default(),
            )
            .ok_or(ContainerError::Image {
                key: mesh_key(slot),
                source: crate::ktile::KtileError::ImplausibleSize {
                    width: record.width,
                    height: record.height,
                },
            })?,
        };
        // From the record and not from the tile file, which holds neither: an
        // image's space and where it came from are about the image, not in it.
        // An unknown space falls back to sRGB rather than failing the load, the
        // same judgement as an unknown projection — a texture decoded wrongly is
        // worth opening, a document that will not open is not.
        image.color_space =
            kreate_scene::ColorSpace::from_id(&record.color_space).unwrap_or_default();
        image.source = match &record.path {
            Some(path) => kreate_scene::Source::File(std::path::PathBuf::from(path)),
            None => kreate_scene::Source::Generated,
        };
        document.restore_image(image, kreate_scene::Uid::from_raw(record.uid));
    }

    // Actions first: objects, materials and lights all name them by position.
    let action_ids: Vec<kreate_scene::ActionId> = scene
        .actions
        .iter()
        .map(|record| {
            let animates = record
                .animates
                .as_deref()
                .and_then(kreate_reflect_kind)
                .unwrap_or(kreate_scene::DatablockKind::Object);
            let mut action =
                kreate_scene::animation::Action::for_kind(record.name.clone(), animates);
            for curve in &record.curves {
                let mut made =
                    kreate_scene::animation::FCurve::new(kreate_scene::PropertyPath::component(
                        animates,
                        kreate_scene::Uid::NONE,
                        &curve.property,
                        curve.index,
                    ));
                made.keys = curve
                    .keys
                    .iter()
                    .map(|k| kreate_scene::animation::Keyframe {
                        frame: k.frame,
                        value: k.value,
                        // An interpolation this build does not know is the
                        // default: the key keeps its place and value, which
                        // are what a curve is.
                        interpolation: k
                            .interpolation
                            .as_deref()
                            .and_then(kreate_scene::animation::Interpolation::from_tag)
                            .unwrap_or_default(),
                        selected: k.selected,
                        slope: k.slope.filter(|s| s.is_finite()),
                        slope_in: k.slope_in.filter(|s| s.is_finite()),
                        reach: k.reach.filter(|r| (0.0..=1.0).contains(r)),
                        reach_in: k.reach_in.filter(|r| (0.0..=1.0).contains(r)),
                        easing: k
                            .easing
                            .as_deref()
                            .and_then(kreate_scene::animation::Easing::from_tag)
                            .unwrap_or_default(),
                    })
                    .collect();
                made.extrapolation = curve
                    .extrapolation
                    .as_deref()
                    .and_then(kreate_scene::animation::Extrapolation::from_tag)
                    .unwrap_or_default();
                made.normalise();
                action.curves.push(made);
            }
            document.restore_action(action, kreate_scene::Uid::from_raw(record.uid))
        })
        .collect();
    for (record, id) in scene.cameras.iter().zip(&camera_ids) {
        let action = record.action.and_then(|i| action_ids.get(i).copied());
        if let (Some(_), Some(camera)) = (action, document.camera_mut(*id)) {
            camera.action = action;
        }
    }
    let mut material_ids: Vec<kreate_scene::MaterialId> = Vec::with_capacity(scene.materials.len());
    for record in &scene.materials {
        let material = kreate_scene::Material {
            name: record.name.clone(),
            base_color: kreate_math::SceneRgb::new(
                record.base_color[0],
                record.base_color[1],
                record.base_color[2],
            ),
            alpha: record.alpha,
            metallic: record.metallic,
            roughness: record.roughness,
            // A uid naming an image the file does not carry leaves the texture
            // off rather than failing the load — the same judgement the world's
            // background makes, and for the same reason: a missing texture
            // should read as a missing texture.
            base_color_image: record
                .image_uid
                .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
            metallic_roughness_image: record
                .metallic_roughness_uid
                .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
            normal_image: record
                .normal_uid
                .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
            emission_image: record
                .emission_uid
                .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
            occlusion_image: record
                .occlusion_uid
                .and_then(|raw| document.image_by_uid(kreate_scene::Uid::from_raw(raw))),
            occlusion_strength: record
                .occlusion_strength
                .filter(|s| s.is_finite())
                .map_or(1.0, |s| s.clamp(0.0, 1.0)),
            normal_strength: record.normal_strength.unwrap_or(1.0),
            emission: record
                .emission
                .map_or(kreate_math::SceneRgb::new(1.0, 1.0, 1.0), |e| {
                    kreate_math::SceneRgb::new(e[0], e[1], e[2])
                }),
            emission_strength: record.emission.map_or(0.0, |e| e[3]),
            transmission: record.transmission.map_or(0.0, |t| t[0]),
            ior: record.transmission.map_or(1.5, |t| t[1]),
            thin: record.thin,
            alpha_clip: record.alpha_clip.map(|c| c.clamp(0.0, 1.0)),
            double_sided: record.double_sided,
            layers: record
                .layers
                .as_deref()
                .map(kreate_scene::shader::SurfaceLayers::from_slice)
                .unwrap_or_default(),
            graph: record
                .graph
                .as_ref()
                .and_then(|g| graph_from_record(g, &document)),
            action: record.action.and_then(|i| action_ids.get(i).copied()),
            // A density that weighs nothing, or less, is no density.
            density: record.density.filter(|d| d.is_finite() && *d > 0.0),
            physical: record.physical.clone(),
            engineering: {
                use kreate_scene::engineering::{Engineering, Property};
                let mut own = Engineering::default();
                for (tag, value) in &record.engineering {
                    if let Some(property) = Property::of(tag) {
                        own.set(property, Some(*value));
                    }
                }
                own
            },
            grain: record
                .grain
                .map_or_else(Default::default, |[scale, x, y, z]| {
                    kreate_scene::document::Grain {
                        scale,
                        turn: [x, y, z],
                    }
                    .held()
                }),
            linkage: Linkage::Local,
            uid: kreate_scene::Uid::NONE,
        };
        material_ids
            .push(document.restore_material(material, kreate_scene::Uid::from_raw(record.uid)));
    }
    // An index naming a material that is not in the file leaves the slot
    // empty, which is the same as an unassigned slot and is what the renderer
    // already draws.
    for (key, slots) in &scene.mesh_slots {
        let Some(mesh) = mesh_ids.get(key) else {
            continue;
        };
        let resolved: Vec<Option<kreate_scene::MaterialId>> = slots
            .iter()
            .map(|s| s.and_then(|i| material_ids.get(i).copied()))
            .collect();
        document.set_mesh_slots(*mesh, resolved);
    }

    let armature_ids: Vec<kreate_scene::ArmatureId> = scene
        .armatures
        .iter()
        .map(|record| {
            let mut armature = kreate_scene::armature::Armature::new(record.name.clone());
            armature.bones.clear();
            for b in &record.bones {
                armature.add_bone(kreate_scene::armature::Bone {
                    name: b.name.clone(),
                    parent: b.parent,
                    head: glam::DVec3::from_array(b.head),
                    tail: glam::DVec3::from_array(b.tail),
                    roll: b.roll,
                    connected: b.connected,
                    deform: b.deform,
                    select_head: b.select_head,
                    select_tail: b.select_tail,
                    shape: b
                        .shape
                        .as_deref()
                        .and_then(kreate_scene::armature::BoneShape::from_tag)
                        .unwrap_or_default(),
                    shape_size: b.shape_size.filter(|s| s.is_finite()).unwrap_or(1.0),
                    group: b.group.clone(),
                });
            }
            armature.groups = record
                .groups
                .iter()
                .map(|g| kreate_scene::armature::BoneGroup {
                    name: g.name.clone(),
                    color: g.color,
                    visible: !g.hidden,
                })
                .collect();
            armature.poses = record
                .poses
                .iter()
                .map(|p| kreate_scene::armature::LibraryPose {
                    name: p.name.clone(),
                    bones: p
                        .bones
                        .iter()
                        .map(|b| (b.bone.clone(), pose_bone_transform(b)))
                        .collect(),
                })
                .collect();
            armature.in_front = record.in_front;
            armature.display = match record.display.as_deref() {
                Some("stick") => kreate_scene::armature::BoneDisplay::Stick,
                _ => kreate_scene::armature::BoneDisplay::Octahedral,
            };
            document.restore_armature(armature, kreate_scene::Uid::from_raw(record.uid))
        })
        .collect();
    let mut light_ids: Vec<kreate_scene::LightId> = Vec::with_capacity(scene.lights.len());
    for record in &scene.lights {
        let mut light = light_from_record(record, &document);
        light.action = record.action.and_then(|i| action_ids.get(i).copied());
        light_ids.push(document.restore_light(light, kreate_scene::Uid::from_raw(record.uid)));
    }

    let mut world_ids: Vec<kreate_scene::WorldId> = Vec::with_capacity(scene.worlds.len());
    for record in &scene.worlds {
        let world = world_from_record(record, &document);
        world_ids.push(document.restore_world(world, kreate_scene::Uid::from_raw(record.uid)));
    }
    // An out-of-range index leaves the scene lit by its own lights rather than
    // failing the load, which is the same judgement as an unknown projection.
    if let Some(id) = scene.active_world.and_then(|i| world_ids.get(i)) {
        document.set_active_world(Some(*id));
    }

    if let Some(c) = scene
        .cursor
        .map(kreate_math::DVec3::from_array)
        .filter(|c| c.is_finite())
    {
        document.cursor = c;
    }
    if let Some(q) = scene
        .cursor_rotation
        .map(kreate_math::DQuat::from_array)
        .filter(|q| q.is_finite() && q.length() > 0.5)
    {
        document.cursor_rotation = q.normalize();
    }
    if let Some(d) = &scene.design {
        if let Some(unit) = d
            .length_unit
            .as_deref()
            .and_then(kreate_scene::design::LengthUnit::from_tag)
        {
            document.design.length_unit = unit;
        }
        document.design.measurements = d
            .measurements
            .iter()
            .map(|points| kreate_scene::design::Measurement {
                points: points
                    .iter()
                    .map(|p| kreate_math::DVec3::from_array(*p))
                    .collect(),
            })
            .filter(|m| m.is_valid())
            .collect();
        if let Some(density) = d.density.filter(|x| x.is_finite() && *x >= 0.0) {
            document.design.density = density;
        }
        document.design.parameters = d
            .parameters
            .iter()
            .filter(|(name, _, _)| kreate_scene::design::valid_parameter_name(name))
            .map(
                |(name, expression, value)| kreate_scene::design::Parameter {
                    name: name.clone(),
                    expression: expression.clone(),
                    value: if value.is_finite() { *value } else { 0.0 },
                },
            )
            .collect();
        document.design.bindings = d
            .bindings
            .iter()
            .filter_map(|(kind, a, b, expression)| {
                let target = match kind.as_str() {
                    "sketch" => kreate_scene::design::Bound::SketchDimension {
                        sketch: kreate_scene::Uid::from_raw(*a),
                        index: u32::try_from(*b).ok()?,
                    },
                    "feature" => kreate_scene::design::Bound::FeatureAmount {
                        body: kreate_scene::Uid::from_raw(*a),
                        order: *b,
                    },
                    "drawing" => kreate_scene::design::Bound::DrawingDimension {
                        drawing: kreate_scene::Uid::from_raw(*a),
                        dim: u32::try_from(*b).ok()?,
                    },
                    // The name goes with the kind, where an older Kreate
                    // finds a kind it does not know and leaves it out.
                    other => kreate_scene::design::Bound::Element {
                        object: kreate_scene::Uid::from_raw(*a),
                        name: other.strip_prefix("element ")?.to_string(),
                    },
                };
                Some(kreate_scene::design::Binding {
                    target,
                    expression: expression.clone(),
                })
            })
            .collect();
        document.design.parameter_unit = d
            .parameter_unit
            .as_deref()
            .and_then(kreate_scene::design::LengthUnit::from_tag);
        document.design.settle_parameter_unit();
        document.design.evaluate_parameters();
        document.design.rollback = d.rollback;
        document.design.section =
            d.section
                .filter(|s| s.0 <= 3 && s.1.is_finite())
                .map(|(axis, offset, flip, cap)| kreate_scene::design::Section {
                    axis,
                    offset,
                    flip,
                    cap,
                });
        document.design.assembly_mates = d
            .assembly_mates
            .iter()
            .filter_map(assembly_mate_from)
            .collect();
        document.design.sheets = d
            .sheets
            .iter()
            .map(crate::sheet_record::sheet_from)
            .collect();
        document.design.storeys = d
            .storeys
            .iter()
            .filter(|(_, level, height)| level.is_finite() && height.is_finite())
            .map(|(name, level, height)| kreate_scene::design::Storey {
                name: name.clone(),
                level: *level,
                height: *height,
            })
            .collect();
        document.design.grid = d
            .grid
            .iter()
            .filter(|(_, axis, at)| *axis < 2 && at.is_finite())
            .map(|(name, axis, at)| kreate_scene::design::GridLine {
                name: name.clone(),
                axis: *axis,
                at: *at,
            })
            .collect();
        document.design.configurations = d
            .configurations
            .iter()
            .map(|c| kreate_scene::design::Configuration {
                name: c.name.clone(),
                values: c.values.clone(),
                left_out: c
                    .left_out
                    .iter()
                    .map(|(body, order)| (kreate_scene::Uid::from_raw(*body), *order))
                    .collect(),
            })
            .collect();
        document.design.configuration = d.configuration.filter(|at| *at < d.configurations.len());
        document.design.grounded = d
            .grounded
            .iter()
            .map(|u| kreate_scene::Uid::from_raw(*u))
            .collect();
        if let Some(e) = d.exploded.as_ref().filter(|e| e.factor.is_finite()) {
            document.design.exploded = kreate_scene::assembly::ExplodedState {
                factor: e.factor,
                offsets: e
                    .offsets
                    .iter()
                    .filter(|(_, by)| by.iter().all(|v| v.is_finite()))
                    .map(|(u, by)| {
                        (
                            kreate_scene::Uid::from_raw(*u),
                            kreate_math::DVec3::from_array(*by),
                        )
                    })
                    .collect(),
            };
        }
    }
    use kreate_scene::sound::Sound;
    document.sounds = scene
        .sounds
        .iter()
        .enumerate()
        // One whose file is not there has nothing to be heard.
        .filter_map(|(k, r)| {
            Some(Sound {
                name: r.name.clone(),
                data: std::sync::Arc::new(sounds.remove(&entry_in(SOUND_DIR, k, &r.ending))?),
                ending: r.ending.clone(),
                start: if r.start.is_finite() { r.start } else { 1.0 },
                skip: r.skip.max(0.0),
                length: r.length.filter(|l| *l > 0.0),
                volume: r.volume.clamp(0.0, Sound::LOUDEST),
                mute: r.mute,
            })
        })
        .collect();
    if let Some(w) = &scene.physics {
        document.physics = crate::physics_record::read_world(w);
    }
    if let Some(r) = &scene.render {
        use kreate_scene::render::{OutputFormat, RenderSettings};
        // Sizes a file can make absurd are brought back into range rather
        // than trusted: a render of zero pixels, or of a billion, is not one.
        document.render = RenderSettings {
            width: r.width.clamp(16, 16384),
            height: r.height.clamp(16, 16384),
            samples: r.samples.clamp(1, 65536),
            format: match r.format.as_str() {
                "exr" => OutputFormat::Exr,
                "mp4" => OutputFormat::Mp4,
                _ => OutputFormat::Png,
            },
            output: r.output.clone(),
            denoise: r.denoise,
            motion_blur: r.motion_blur,
            bounces: r.bounces.clamp(1, 64),
            video_quality: r.video_quality.min(2),
            transparent_background: r.transparent_background,
        };
    }
    if let Some(p) = scene.playback {
        // Refused rather than trusted: an fps of zero divides every playback
        // step by nothing, and a file can say anything.
        if p.fps.is_finite() && p.fps > 0.0 && p.frame.is_finite() {
            document.playback = kreate_scene::animation::Playback {
                frame: p.frame,
                start: p.start,
                end: p.end.max(p.start),
                fps: p.fps,
                preview: p.preview.map(|[a, b]| (a, b.max(a))),
            };
        }
    }

    let mut object_ids: Vec<ObjectId> = Vec::with_capacity(scene.objects.len());
    for record in &scene.objects {
        let data = match &record.mesh {
            Some(key) => {
                let id = mesh_ids
                    .get(key)
                    .copied()
                    .ok_or_else(|| ContainerError::MissingMesh {
                        object: record.name.clone(),
                        key: key.clone(),
                    })?;
                ObjectData::Mesh(id)
            }
            None => match record.camera.and_then(|i| camera_ids.get(i)) {
                Some(id) => ObjectData::Camera(*id),
                None => match record.light.and_then(|i| light_ids.get(i)) {
                    Some(id) => ObjectData::Light(*id),
                    None => match record.armature.and_then(|i| armature_ids.get(i)) {
                        Some(id) => ObjectData::Armature(*id),
                        None => ObjectData::Empty,
                    },
                },
            },
        };
        let mut object = Object::new(record.name.clone(), data);
        object.transform = DTransform {
            translation: glam::DVec3::from_array(record.translation),
            rotation: glam::DQuat::from_xyzw(
                record.rotation[0],
                record.rotation[1],
                record.rotation[2],
                record.rotation[3],
            ),
            scale: glam::DVec3::from_array(record.scale),
        };
        object.euler = record.angles.map_or(glam::DVec3::ZERO, Into::into);
        object.parent_inverse = affine_from_array(&record.parent_inverse);
        object.visible = record.visible;
        object.selectable = record.selectable;
        object.action = record.action.and_then(|i| action_ids.get(i).copied());
        object.nla = record
            .nla
            .iter()
            .filter_map(|r| {
                Some(kreate_scene::nla::NlaStrip {
                    name: r.name.clone(),
                    action: *action_ids.get(r.action)?,
                    start: r.start,
                    action_start: r.action_start,
                    action_end: r.action_end,
                    scale: r.scale,
                    repeat: r.repeat,
                    influence: r.influence,
                    extend: r
                        .extend
                        .as_deref()
                        .and_then(kreate_scene::nla::NlaExtend::from_tag)
                        .unwrap_or_default(),
                    mute: r.mute,
                    blend: r
                        .blend
                        .as_deref()
                        .and_then(kreate_scene::nla::NlaBlend::from_tag)
                        .unwrap_or_default(),
                    blend_in: r.blend_in.max(0.0),
                    blend_out: r.blend_out.max(0.0),
                })
            })
            .collect();
        object.pose = kreate_scene::armature::Pose {
            constraints: record
                .constraints
                .iter()
                .filter_map(|r| {
                    use kreate_scene::armature::ConstraintKind;
                    let index = ConstraintKind::NAMES.iter().position(|n| *n == r.kind)?;
                    let mut kind = ConstraintKind::from_index(index as u32)?;
                    if let ConstraintKind::LimitRotation { min, max }
                    | ConstraintKind::LimitLocation { min, max } = &mut kind
                    {
                        if let Some(m) = r.min {
                            *min = glam::DVec3::from_array(m);
                        }
                        if let Some(m) = r.max {
                            *max = glam::DVec3::from_array(m);
                        }
                    }
                    Some(kreate_scene::armature::BoneConstraint {
                        bone: r.bone.clone(),
                        kind,
                        target: r.target.clone(),
                        target_object: r
                            .target_object
                            .filter(|&u| u != 0)
                            .map(kreate_scene::Uid::from_raw),
                        influence: r.influence,
                        enabled: r.enabled,
                    })
                })
                .collect(),
            ik: record
                .ik
                .iter()
                .map(|r| kreate_scene::armature::IkConstraint {
                    bone: r.bone.clone(),
                    target: r.target.clone(),
                    chain: r.chain,
                    enabled: r.enabled,
                    influence: r.influence.clamp(0.0, 1.0),
                    pole: r.pole.clone(),
                })
                .collect(),
            bones: record
                .pose
                .iter()
                .map(|b| kreate_scene::armature::PoseBone {
                    name: b.bone.clone(),
                    transform: pose_bone_transform(b),
                    selected: b.selected,
                    euler: b.euler.map(glam::DVec3::from_array),
                })
                .collect(),
            active: record.active_bone.clone(),
        };
        // By identity, which the file restores for every object, so the
        // armature is found whatever order the two come back in.
        object.skin = record.skin.map(kreate_scene::Uid::from_raw);
        object.preserve_volume = record.preserve_volume;
        object.active_group = record.active_group.clone();
        // Variables name their objects by identity, and every object's
        // identity is restored from the file, so these resolve whatever order
        // the objects come back in.
        object.drivers = record
            .drivers
            .iter()
            .map(|d| kreate_scene::driver::Driver {
                property: d.property.as_str().into(),
                index: d.index,
                expression: d.expression.clone(),
                variables: d
                    .variables
                    .iter()
                    .map(|v| kreate_scene::driver::DriverVariable {
                        name: v.name.clone(),
                        target: kreate_scene::Uid::from_raw(v.target),
                        property: v.property.as_str().into(),
                        index: v.index,
                    })
                    .collect(),
            })
            .collect();
        object.material_overrides = record
            .material_overrides
            .iter()
            .map(|s| s.and_then(|i| material_ids.get(i).copied()))
            .collect();
        if let Some(looks) = &record.looks {
            object.looks.slots = looks
                .slots
                .iter()
                .map(|s| s.and_then(|i| material_ids.get(i).copied()))
                .collect();
            object.looks.faces = looks
                .faces
                .iter()
                .filter(|f| {
                    let mut told = f.at.iter().chain(&f.normal).chain([&f.area]);
                    told.all(|x| x.is_finite())
                })
                .map(|f| kreate_scene::looks::FaceSlot {
                    at: f.at,
                    normal: f.normal,
                    area: f.area,
                    slot: f.slot,
                })
                .collect();
        }
        if let Some(links) = &record.light_links {
            object.light_links = kreate_scene::LightLinks {
                lit: reach_from(&links.lit),
                shadowed: reach_from(&links.shadowed),
            };
        }
        object.modifiers = record.modifiers.iter().filter_map(modifier_from).collect();
        object.geometry_nodes = record.geometry_nodes.as_ref().and_then(geo_from_record);
        // Lines naming points the mesh does not have are dropped: a line
        // to nowhere would draw from the origin.
        let points = object
            .mesh()
            .and_then(|m| document.mesh(m))
            .map_or(0, |m| m.num_verts());
        object.sketch_lines = record
            .sketch_lines
            .iter()
            .filter(|[a, b]| *a < points && *b < points)
            .copied()
            .collect();
        object.features.clear();
        object.foreign_features.clear();
        for r in &record.features {
            match feature_from(r) {
                Some(f) => object.features.push(f),
                // A kind or an operation this build has never heard of: a
                // newer build's, kept as it came. One it knows with numbers
                // it cannot use is a damaged one, and is dropped.
                None if !known_feature(r) => {
                    if let Ok(text) = serde_json::to_string(r) {
                        object.foreign_features.push(text);
                    }
                }
                None => {}
            }
        }
        object.drawing = record
            .drawing
            .as_ref()
            .map(|r| Box::new(crate::drawing_record::drawing_from(r).0));
        // A constraint of a kind this build does not know is dropped, not
        // guessed at: the rest of the sketch still holds. So is one naming a
        // point the mesh does not have, as the lines are — the solver and
        // the sketch tools index the points by it.
        object.sketch = record
            .sketch
            .iter()
            .filter_map(|(tag, points, value, at)| {
                kreate_scene::sketch::Constraint::from_parts(tag, points, *value, *at)
            })
            .filter(|c| c.points().iter().all(|v| *v < points))
            .collect();
        object.shape_keys = record
            .shape_keys
            .iter()
            .map(|(name, value)| kreate_scene::shape::ShapeKey {
                name: name.clone(),
                value: *value,
            })
            .collect();
        object.active_shape = record.active_shape.clone();
        object.editing_shape = record.editing_shape.clone();
        if let Some(p) = &record.physics {
            object.physics = crate::physics_record::read(p);
        }
        object.robot = record.robot.as_ref().map(RobotRecord::read);
        object.generator = record.generator.clone();
        object.host_face = record
            .host_face
            .as_ref()
            .map(|hf| kreate_scene::topo::FaceRef {
                feature_order: hf.feature_order,
                normal: hf.normal,
                center: hf.center,
                area: hf.area,
                surface_kind: hf.surface_kind,
            });
        object.entity_uid = record.entity_uid.clone();
        object.engineering_kind = record.engineering_kind.clone();
        if let Some(ep) = &record.engineering_props {
            object.engineering_props = kreate_scene::document::EngineeringProps {
                stroke_mm: ep.stroke_mm.filter(|v| v.is_finite()),
                power_kw: ep.power_kw.filter(|v| v.is_finite()),
                material: ep.material.clone(),
                kynex_template: ep.kynex_template.clone(),
                mass_kg: ep.mass_kg.filter(|v| v.is_finite()),
                mount_points: ep.mount_points.clone(),
                extra: ep.extra.clone(),
            };
        }
        object.curve = record.curve.as_ref().map(CurveObjectRecord::read);
        object.path = record
            .path
            .as_ref()
            .filter(|p| p.start.is_finite() && p.frames.is_finite() && p.offset.is_finite())
            .map(|p| kreate_scene::curve::FollowPath {
                curve: kreate_scene::Uid::from_raw(p.curve),
                start: p.start,
                frames: p.frames,
                offset: p.offset,
                follow: p.follow,
                cyclic: p.cyclic,
                front: p
                    .front
                    .as_deref()
                    .and_then(kreate_scene::curve::Front::from_tag)
                    .unwrap_or_default(),
            });
        object.reference = record.reference.as_ref().and_then(|r| {
            use kreate_scene::reference::{Depth, Reference};
            // One whose file is not there has nothing to be seen.
            let data = references.get(&entry_in(REFERENCE_DIR, r.file, &r.ending))?;
            let (low, high) = Reference::HEIGHTS.into_inner();
            Some(Box::new(Reference {
                data: data.clone(),
                ending: r.ending.clone(),
                size: r.size.map(|s| s.max(1)),
                height: r.height.clamp(low, high),
                opacity: r.opacity.clamp(0.0, 1.0),
                depth: r
                    .depth
                    .as_deref()
                    .and_then(Depth::from_tag)
                    .unwrap_or_default(),
                in_camera: r.in_camera,
                start: r.start,
                skip: r.skip.max(0.0),
                speed: r.speed.clamp(0.0, Reference::FASTEST),
            }))
        });
        object.mate = record
            .mate
            .as_ref()
            .filter(|m| {
                m.from
                    .iter()
                    .chain(&m.from_normal)
                    .chain(&m.to)
                    .chain(&m.to_normal)
                    .chain([&m.offset, &m.angle])
                    .all(|v| v.is_finite())
            })
            .map(|m| kreate_scene::document::Mate {
                target: kreate_scene::Uid::from_raw(m.target),
                from: glam::DVec3::from_array(m.from),
                from_normal: glam::DVec3::from_array(m.from_normal),
                to: glam::DVec3::from_array(m.to),
                to_normal: glam::DVec3::from_array(m.to_normal),
                offset: m.offset,
                angle: m.angle,
            });
        object.linkage = match &record.linked {
            None => Linkage::Local,
            Some([library, name]) => Linkage::Linked {
                library: library.clone(),
                name: name.clone(),
            },
        };
        object_ids.push(match record.uid {
            0 => document.add_object(object),
            raw => document.restore_object(object, kreate_scene::Uid::from_raw(raw)),
        });
    }

    // Parenting in a second pass: a record may name a parent that appears later
    // in the list, and the document assigns ids as objects are added.
    //
    // A cycle or a dangling index in a hand-edited file comes back as an error
    // from `set_parent` rather than as a hierarchy that loops — which would make
    // the first world-transform query run forever.
    for (record, id) in scene.objects.iter().zip(&object_ids) {
        if let Some(parent) = record.parent.and_then(|i| object_ids.get(i).copied()) {
            document
                .set_parent(*id, Some(parent))
                .map_err(|e| ContainerError::BadHierarchy {
                    object: record.name.clone(),
                    reason: e.to_string(),
                })?;
        }
    }

    // A camera index that names no camera is dropped, not trusted: the
    // markers and the scene camera are read as cameras.
    let camera = |index: Option<usize>| {
        index
            .and_then(|i| object_ids.get(i).copied())
            .filter(|id| document.is_camera(*id))
    };
    let scene_camera = camera(scene.scene_camera);
    let markers: Vec<_> = scene
        .markers
        .iter()
        .map(|m| kreate_scene::animation::Marker {
            frame: m.frame,
            name: m.name.clone(),
            camera: camera(m.camera),
        })
        .collect();
    document.scene_camera = scene_camera;
    for marker in markers {
        document.set_marker(marker);
    }

    for record in &scene.collections {
        let id = document.add_collection(kreate_scene::document::Collection {
            name: record.name.clone(),
            objects: Vec::new(),
            hide: record.hide,
        });
        for index in &record.objects {
            if let Some(object) = object_ids.get(*index) {
                document.move_to_collection(*object, Some(id));
            }
        }
    }

    // `set_parent` recomputes `parent_inverse` so the object does not move,
    // which is right when a user parents something and wrong when loading: the
    // file already recorded the value, and recomputing it from a transform that
    // has not been applied yet would shift the object. Put back what the file
    // said.
    for (record, id) in scene.objects.iter().zip(&object_ids) {
        if let Some(object) = document.object_mut(*id) {
            object.parent_inverse = affine_from_array(&record.parent_inverse);
            object.parent_bone = record.parent_bone.clone();
        }
    }

    if let Some(bake) = bake {
        document.physics_cache = std::sync::Arc::new(bake);
    }

    Ok(Loaded {
        document,
        manifest,
        unknown,
        damaged,
    })
}

/// A mesh's or an image's bytes as the archive has them.
struct RawBytes<'a> {
    bytes: std::borrow::Cow<'a, [u8]>,
    /// What they ought to sum to, where nothing has summed them on the way.
    sum: Option<u32>,
}

impl<'a> RawBytes<'a> {
    /// Where they lie, when the archive is in memory and they were stored as
    /// they are; read out of it otherwise.
    fn of<R: Read + ?Sized>(
        file: &mut zip::read::ZipFile<'_, R>,
        mapped: Option<&'a [u8]>,
        budget: &mut crate::archive::Budget,
    ) -> std::io::Result<Self> {
        if let (Some(archive), zip::CompressionMethod::Stored, Some(start)) =
            (mapped, file.compression(), file.data_start())
        {
            let start = start as usize;
            let end = start.saturating_add(file.size() as usize);
            if let Some(slice) = archive.get(start..end) {
                let name = file.name().map(|n| n.into_owned()).unwrap_or_default();
                budget.claim(&name, slice.len() as u64)?;
                return Ok(Self {
                    bytes: slice.into(),
                    sum: Some(file.crc32()),
                });
            }
        }
        Ok(Self {
            bytes: budget.read(file)?.into(),
            sum: None,
        })
    }

    /// Whether they are the bytes that were written.
    fn is_whole(&self) -> bool {
        self.sum
            .is_none_or(|sum| crc32fast::hash(&self.bytes) == sum)
    }
}

/// The archive key for the mesh in a given document slot.
/// The old name for the UV layer, from before there was one name for it.
const LEGACY_UV: &str = "uv_map";

/// Renames a mesh's UV layer to the one name it has.
///
/// **A file could carry either, and the two never met.** The importers wrote
/// `uv_map` and the UV editor and the unwrapper read `names::UV`, so a model
/// imported from glTF had coordinates the editor could not see, and coordinates
/// unwrapped in Kreate did not export. Both halves worked and neither could
/// reach the other.
///
/// Here rather than in [`crate::migrate`] because that chain rewrites
/// `scene.json`, and a UV layer lives in the binary mesh beside the positions.
/// The chain is the right place for a change to the *scene's* shape; this is a
/// change to a mesh's, and putting a JSON migration in the list that silently
/// did nothing would be worse than not having one.
///
/// Renamed and not merged: a mesh with both is one somebody built with a layer
/// actually called `uv_map`, and taking theirs away would be worse than leaving
/// it where they put it.
fn rename_legacy_uv(mesh: &mut MeshData) {
    use kreate_mesh::attribute::names;
    let attrs = mesh.attributes();
    if attrs.get(names::UV).is_some() || attrs.get(LEGACY_UV).is_none() {
        return;
    }
    if let Some(layer) = mesh.attributes_mut().remove(LEGACY_UV) {
        mesh.attributes_mut()
            .insert(names::UV, layer.domain, layer.data);
    }
}

/// One reference for each file there is among them, in the objects' order.
fn references_of(document: &Document) -> Vec<&kreate_scene::reference::Reference> {
    let mut out: Vec<&kreate_scene::reference::Reference> = Vec::new();
    for r in document
        .objects()
        .filter_map(|(_, o)| o.reference.as_deref())
    {
        if !out.iter().any(|o| std::sync::Arc::ptr_eq(&o.data, &r.data)) {
            out.push(r);
        }
    }
    out
}

/// Where the `k`-th file of its kind is in the archive. Its ending is somebody
/// else's text, and goes into a path only as letters and figures.
fn entry_in(dir: &str, k: usize, ending: &str) -> String {
    let ending: String = ending
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    format!("{dir}{k}.{ending}")
}

fn mesh_key(slot: usize) -> String {
    format!("{slot:06}")
}

/// JSON with sorted keys and a trailing newline.
///
/// Sorted because `serde_json`'s map is a `BTreeMap` unless `preserve_order` is
/// enabled, which it deliberately is not: key order that followed insertion
/// would make the bytes depend on the order a struct's fields happened to be
/// visited, and the file would differ between saves of an identical document.
fn canonical_json<T: Serialize>(value: &T) -> Result<Vec<u8>, ContainerError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|source| ContainerError::Json {
        entry: "<writing>".to_string(),
        source,
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn affine_to_array(m: &glam::DAffine3) -> [f64; 12] {
    let c = m.to_cols_array();
    [
        c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9], c[10], c[11],
    ]
}

fn affine_from_array(a: &[f64; 12]) -> glam::DAffine3 {
    glam::DAffine3::from_cols_array(a)
}

/// A datablock kind from its stable name.
fn kreate_reflect_kind(id: &str) -> Option<kreate_scene::DatablockKind> {
    kreate_scene::DatablockKind::from_id(id)
}

/// The design settings as the file holds them.
///
/// Taken apart with no `..`, so that a setting added to the scene does not
/// compile here until somebody decides how it is saved: the assembly's mates
/// were once added to the scene and silently lost on every save.
fn design_record(design: &kreate_scene::design::DesignSettings) -> DesignRecord {
    use kreate_scene::design::{Bound, DesignSettings};
    let DesignSettings {
        length_unit,
        measurements,
        density,
        section,
        parameters,
        parameter_unit,
        bindings,
        rollback,
        assembly_mates,
        grounded,
        exploded,
        sheets,
        storeys,
        grid,
        configurations,
        configuration,
    } = design;
    DesignRecord {
        length_unit: (*length_unit != Default::default()).then(|| length_unit.tag().to_string()),
        measurements: measurements
            .iter()
            .map(|m| m.points.iter().map(|p| p.to_array()).collect())
            .collect(),
        density: (*density != kreate_scene::design::DEFAULT_DENSITY).then_some(*density),
        section: section.map(|s| (s.axis, s.offset, s.flip, s.cap)),
        parameters: parameters
            .iter()
            .map(|p| (p.name.clone(), p.expression.clone(), p.value))
            .collect(),
        parameter_unit: parameter_unit.map(|u| u.tag().to_string()),
        bindings: bindings
            .iter()
            .map(|b| {
                let (kind, of, at) = match &b.target {
                    Bound::SketchDimension { sketch, index } => {
                        ("sketch".to_string(), sketch.raw(), u64::from(*index))
                    }
                    Bound::FeatureAmount { body, order } => ("feature".into(), body.raw(), *order),
                    Bound::DrawingDimension { drawing, dim } => {
                        ("drawing".into(), drawing.raw(), u64::from(*dim))
                    }
                    Bound::Element { object, name } => (format!("element {name}"), object.raw(), 0),
                };
                (kind, of, at, b.expression.clone())
            })
            .collect(),
        rollback: *rollback,
        // One that is not finite is left out here as well as on the way in: it
        // holds nothing, and would have the whole save refused.
        assembly_mates: assembly_mates
            .iter()
            .map(assembly_mate_record)
            .filter(|r| assembly_mate_from(r).is_some())
            .collect(),
        grounded: grounded.iter().map(|u| u.raw()).collect(),
        exploded: (*exploded != Default::default() && exploded.factor.is_finite()).then(|| {
            ExplodedRecord {
                factor: exploded.factor,
                offsets: exploded
                    .offsets
                    .iter()
                    .filter(|(_, by)| by.is_finite())
                    .map(|(u, by)| (u.raw(), by.to_array()))
                    .collect(),
            }
        }),
        sheets: sheets.iter().map(crate::sheet_record::record).collect(),
        storeys: storeys
            .iter()
            .filter(|s| s.level.is_finite() && s.height.is_finite())
            .map(|s| (s.name.clone(), s.level, s.height))
            .collect(),
        grid: grid
            .iter()
            .filter(|g| g.at.is_finite())
            .map(|g| (g.name.clone(), g.axis, g.at))
            .collect(),
        configurations: configurations
            .iter()
            .map(|c| ConfigurationRecord {
                name: c.name.clone(),
                values: c.values.clone(),
                left_out: c.left_out.iter().map(|(u, o)| (u.raw(), *o)).collect(),
            })
            .collect(),
        configuration: *configuration,
    }
}

fn assembly_mate_record(m: &kreate_scene::assembly::AssemblyMate) -> AssemblyMateRecord {
    use kreate_scene::assembly::AssemblyMateKind as Kind;
    let (kind, value, flip) = match m.kind {
        Kind::Planar { offset, flip } => ("planar", Some(offset), flip),
        Kind::Concentric { axial_offset } => ("concentric", axial_offset, false),
        Kind::Distance { distance } => ("distance", Some(distance), false),
        Kind::Parallel => ("parallel", None, false),
        Kind::Perpendicular => ("perpendicular", None, false),
        Kind::Angle { radians } => ("angle", Some(radians), false),
    };
    AssemblyMateRecord {
        kind: kind.to_string(),
        body_a: m.body_a.raw(),
        anchor_a: m.anchor_a.to_array(),
        axis_a: m.axis_a.to_array(),
        body_b: m.body_b.raw(),
        anchor_b: m.anchor_b.to_array(),
        axis_b: m.axis_b.to_array(),
        value,
        flip,
    }
}

fn assembly_mate_from(r: &AssemblyMateRecord) -> Option<kreate_scene::assembly::AssemblyMate> {
    use kreate_scene::assembly::{AssemblyMate, AssemblyMateKind as Kind};
    let point = |v: [f64; 3]| Some(glam::DVec3::from_array(v)).filter(|v| v.is_finite());
    if r.value.is_some_and(|v| !v.is_finite()) {
        return None;
    }
    let kind = match r.kind.as_str() {
        "planar" => Kind::Planar {
            offset: r.value?,
            flip: r.flip,
        },
        "concentric" => Kind::Concentric {
            axial_offset: r.value,
        },
        "distance" => Kind::Distance { distance: r.value? },
        "parallel" => Kind::Parallel,
        "perpendicular" => Kind::Perpendicular,
        "angle" => Kind::Angle { radians: r.value? },
        _ => return None,
    };
    Some(AssemblyMate {
        body_a: kreate_scene::Uid::from_raw(r.body_a),
        anchor_a: point(r.anchor_a)?,
        axis_a: point(r.axis_a)?,
        body_b: kreate_scene::Uid::from_raw(r.body_b),
        anchor_b: point(r.anchor_b)?,
        axis_b: point(r.axis_b)?,
        kind,
    })
}

/// One feature of a body: see `kreate_scene::feature`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureRecord {
    /// `extrude` or `revolve`.
    pub kind: String,
    /// Its sketch, by identity.
    pub sketch: u64,
    pub seeds: Vec<[f64; 2]>,
    /// `join` or `cut`.
    pub operation: String,
    #[serde(default)]
    pub distance: f64,
    #[serde(default)]
    pub symmetric: bool,
    #[serde(default)]
    pub axis: [u32; 2],
    #[serde(default)]
    pub angle: f64,
    #[serde(default)]
    pub order: u64,
    /// A pattern's copies.
    #[serde(default)]
    pub count: u32,
    /// A pattern's step, in the body's space.
    #[serde(default)]
    pub step: [f64; 3],
    /// A shell's open side, as `kreate_scene::feature::SHELL_SIDES`.
    #[serde(default)]
    pub open: u32,
    /// A sweep's path, by identity; zero for none.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub path: u64,
    /// A loft's sections after its sketch, by identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<u64>,
    /// A sheet metal feature's flanged edges, each by a point by it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<[f64; 2]>,
    /// A fillet's chosen edges, each by a point on it in the body's space;
    /// none for every sharp edge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 3]>,
    /// Persistent toponaming edge references for `Round` (fillet/chamfer).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edge_refs: Vec<EdgeRefRecord>,
    /// Persistent toponaming open-face references for `Shell`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_faces: Vec<FaceRefRecord>,
    /// What an extrude goes up to, or a split cuts along.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<GoalRecord>,
    /// The features a pattern, a ring or a mirror repeats, by their orders;
    /// none for the one before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub of: Vec<u64>,
    /// What a fillet's radius is at its other end; zero for the same.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub radius2: f64,
    /// The flanges of a plate that are not as the rest: a point by the edge in
    /// the sketch's plane, the height, and the angle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own: Vec<[f64; 4]>,
    /// Lossless serialized OCCT BREP text for `Shape::ImportedBrep`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brep_text: String,
    /// An extrude's taper is how much it widens as it goes. One without this
    /// is of a document from before 0.30, and leans as it did there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taper_widens: bool,
    /// Left out of the body for now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppressed: bool,
    /// The name it was given on the timeline; empty for its kind and place.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Fields a newer build added, kept for it.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// What a feature goes up to: a face of its body, or the plane of an object by
/// its identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<FaceRefRecord>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub plane: u64,
    /// Square to an axis of the body, this far along it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub across: Option<(u32, f64)>,
}

fn goal_record(goal: &kreate_scene::feature::Goal) -> GoalRecord {
    use kreate_scene::feature::Goal;
    let mut r = GoalRecord {
        face: None,
        plane: 0,
        across: None,
    };
    match goal {
        Goal::Face(face) => r.face = Some(face_ref_record(face)),
        Goal::Plane(plane) => r.plane = plane.raw(),
        Goal::Across { axis, at } => r.across = Some((*axis, *at)),
    }
    r
}

fn goal_from(r: &GoalRecord) -> Option<kreate_scene::feature::Goal> {
    use kreate_scene::feature::Goal;
    match (&r.face, r.across) {
        (Some(face), _) => {
            let numbers = face.normal.iter().chain(&face.center);
            let finite = numbers.chain([&face.area]).all(|v| v.is_finite());
            finite.then(|| Goal::Face(face_ref_from(face)))
        }
        (None, Some((axis, at))) => at.is_finite().then_some(Goal::Across {
            axis: axis.min(2),
            at,
        }),
        (None, None) => (r.plane != 0).then(|| Goal::Plane(kreate_scene::Uid::from_raw(r.plane))),
    }
}

fn face_ref_record(r: &kreate_scene::topo::FaceRef) -> FaceRefRecord {
    FaceRefRecord {
        feature_order: r.feature_order,
        normal: r.normal,
        center: r.center,
        area: r.area,
        surface_kind: r.surface_kind,
    }
}

fn face_ref_from(r: &FaceRefRecord) -> kreate_scene::topo::FaceRef {
    kreate_scene::topo::FaceRef {
        feature_order: r.feature_order,
        normal: r.normal,
        center: r.center,
        area: r.area,
        surface_kind: r.surface_kind,
    }
}

fn feature_record(f: &kreate_scene::feature::Feature) -> FeatureRecord {
    use kreate_scene::feature::Shape;
    let (path, sections) = match &f.shape {
        Shape::Sweep { path, .. } => (path.raw(), Vec::new()),
        Shape::Circular {
            around: Some(axis), ..
        } => (axis.raw(), Vec::new()),
        Shape::Loft { sections } => (0, sections.iter().map(|u| u.raw()).collect()),
        _ => (0, Vec::new()),
    };
    let edges = match &f.shape {
        Shape::SheetMetal { edges, .. } => edges.clone(),
        _ => Vec::new(),
    };
    let points = match &f.shape {
        Shape::Round { edges, .. } => edges.clone(),
        Shape::Draft { neutral, .. } => vec![*neutral],
        Shape::Pattern { count2, step2, .. } if *count2 > 1 => vec![*step2],
        _ => Vec::new(),
    };
    let edge_refs = match &f.shape {
        Shape::Round { edge_refs, .. } => edge_refs
            .iter()
            .map(|r| EdgeRefRecord {
                feature_order: r.feature_order,
                start: r.start,
                mid: r.mid,
                end: r.end,
                length: r.length,
                curve_kind: r.curve_kind,
                stood: r.stood.map(|s| StoodRecord {
                    out: s.sides.out,
                    inside: s.sides.inside,
                    place: s.place,
                }),
            })
            .collect(),
        _ => Vec::new(),
    };
    let open_faces = match &f.shape {
        Shape::Shell { open_faces, .. } => open_faces.iter().map(face_ref_record).collect(),
        _ => Vec::new(),
    };
    let to = match &f.shape {
        Shape::Extrude { more, .. } => more.to.as_ref().map(goal_record),
        Shape::Split { by, .. } => Some(goal_record(by)),
        _ => None,
    };
    let radius2 = match &f.shape {
        Shape::Round { radius2, .. } => *radius2,
        _ => 0.0,
    };
    let own = match &f.shape {
        Shape::SheetMetal { own, .. } => own
            .iter()
            .map(|f| [f.at[0], f.at[1], f.height, f.angle])
            .collect(),
        _ => Vec::new(),
    };
    let brep_text = match &f.shape {
        Shape::ImportedBrep { brep } => String::from_utf8_lossy(brep).into_owned(),
        _ => String::new(),
    };
    let taper_widens = match &f.shape {
        Shape::Extrude { more, .. } => more.taper != 0.0 && !more.old_lean,
        _ => false,
    };
    let (distance, symmetric, axis, angle, count, step, open) = match &f.shape {
        // An extrude's second side, start offset and taper in `step`, and
        // through all in `open`: nought and nought for the plain push, which
        // is how every file written before them reads.
        Shape::Extrude {
            distance,
            symmetric,
            more,
        } => (
            *distance,
            *symmetric,
            [0, 0],
            0.0,
            0,
            [more.second, more.offset, more.taper],
            u32::from(more.through),
        ),
        Shape::Revolve { axis, angle } => (0.0, false, *axis, *angle, 0, [0.0; 3], 0),
        Shape::Round {
            radius, distance2, ..
        } => (*radius, false, [0, 0], *distance2, 0, [0.0; 3], 0),
        Shape::Shell {
            thickness, open, ..
        } => (*thickness, false, [0, 0], 0.0, 0, [0.0; 3], *open),
        Shape::Draft { angle, pull, .. } => (0.0, false, [0, 0], *angle, 0, *pull, 0),
        Shape::Rib {
            thickness,
            depth,
            flip,
        } => (*thickness, *flip, [0, 0], *depth, 0, [0.0; 3], 0),
        Shape::ImportedBrep { .. } => (0.0, false, [0, 0], 0.0, 0, [0.0; 3], 0),
        // A grid's second direction: its count in `axis[0]`, its step in
        // `points`. A ring's angle in `angle`, its axis object in `path`.
        Shape::Pattern {
            count,
            step,
            count2,
            ..
        } => (0.0, false, [*count2, 0], 0.0, *count, *step, 0),
        Shape::Circular {
            count, axis, angle, ..
        } => (0.0, false, [*axis, 0], *angle, *count, [0.0; 3], 0),
        Shape::Mirror { axis, .. } => (0.0, false, [*axis, 0], 0.0, 0, [0.0; 3], 0),
        // Which side a split leaves out in `symmetric`.
        Shape::Split { other, .. } => (0.0, *other, [0, 0], 0.0, 0, [0.0; 3], 0),
        // A sweep's end size in `distance`, its caps in `symmetric`.
        Shape::Sweep {
            scale_end, caps, ..
        } => (*scale_end, *caps, [0, 0], 0.0, 0, [0.0; 3], 0),
        Shape::Loft { .. } => (0.0, false, [0, 0], 0.0, 0, [0.0; 3], 0),
        // A hole's depth in `distance`, through in `symmetric`, its kind in
        // `open`, its size in `count`, its diameter in `angle`.
        Shape::Hole {
            kind,
            size,
            diameter,
            depth,
            through,
        } => (*depth, *through, [0, 0], *diameter, *size, [0.0; 3], *kind),
        // A plate's thickness in `distance`, flat in `symmetric`, its
        // flanges' angle in `angle`; its bend radius, k-factor and flange
        // height in `step`.
        Shape::SheetMetal {
            thickness,
            radius,
            k_factor,
            angle,
            height,
            flat,
            ..
        } => (
            *thickness,
            *flat,
            [0, 0],
            *angle,
            0,
            [*radius, *k_factor, *height],
            0,
        ),
    };
    FeatureRecord {
        kind: f.kind_tag().into(),
        sketch: f.sketch.raw(),
        seeds: f.seeds.clone(),
        operation: f.operation.tag().into(),
        distance,
        symmetric,
        axis,
        angle,
        order: f.order,
        count,
        step,
        open,
        path,
        sections,
        edges,
        points,
        edge_refs,
        open_faces,
        to,
        of: f.repeats().map(<[u64]>::to_vec).unwrap_or_default(),
        radius2,
        own,
        brep_text,
        taper_widens,
        suppressed: f.suppressed,
        name: f.name.clone(),
        extra: BTreeMap::new(),
    }
}

/// A body's features as written: its own, and those a newer build wrote that
/// this one kept, each in its place on the timeline.
fn features_record(object: &Object) -> Vec<FeatureRecord> {
    let mut out: Vec<FeatureRecord> = object.features.iter().map(feature_record).collect();
    out.extend(
        object
            .foreign_features
            .iter()
            .filter_map(|text| serde_json::from_str::<FeatureRecord>(text).ok()),
    );
    // Stable: features of one order keep the order they were in.
    out.sort_by_key(|r| r.order);
    out
}

/// Whether this build knows a feature record's kind and operation — so that
/// one it cannot read is damaged, not newer.
fn known_feature(r: &FeatureRecord) -> bool {
    use kreate_scene::feature::Operation;
    const KINDS: [&str; 16] = [
        "extrude",
        "revolve",
        "fillet",
        "chamfer",
        "shell",
        "draft",
        "rib",
        "imported_brep",
        "pattern",
        "circular",
        "mirror",
        "split",
        "sweep",
        "loft",
        "sheet_metal",
        "hole",
    ];
    KINDS.contains(&r.kind.as_str()) && Operation::from_tag(&r.operation).is_some()
}

/// A feature of a kind this build does not know is not made into one: the
/// body is the rest of its features, and the record is kept (see
/// [`known_feature`]).
fn feature_from(r: &FeatureRecord) -> Option<kreate_scene::feature::Feature> {
    use kreate_scene::feature::{Feature, Operation, Shape};
    let shape = match r.kind.as_str() {
        "extrude" if r.distance.is_finite() => {
            let [second, offset, taper] = r.step.map(|v| if v.is_finite() { v } else { 0.0 });
            Shape::Extrude {
                distance: r.distance,
                symmetric: r.symmetric,
                more: kreate_scene::feature::ExtrudeMore {
                    second,
                    offset,
                    taper,
                    through: r.open != 0,
                    to: r.to.as_ref().and_then(goal_from),
                    old_lean: taper != 0.0 && !r.taper_widens,
                },
            }
        }
        "revolve" if r.angle.is_finite() => Shape::Revolve {
            axis: r.axis,
            angle: r.angle,
        },
        "fillet" | "chamfer" if r.distance.is_finite() => Shape::Round {
            radius: r.distance,
            chamfer: r.kind == "chamfer",
            distance2: Some(r.angle)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0),
            edges: r
                .points
                .iter()
                .copied()
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .collect(),
            edge_refs: r
                .edge_refs
                .iter()
                .map(|er| kreate_scene::topo::EdgeRef {
                    feature_order: er.feature_order,
                    start: er.start,
                    mid: er.mid,
                    end: er.end,
                    length: er.length,
                    curve_kind: er.curve_kind,
                    stood: er.stood.as_ref().map(|s| kreate_scene::topo::Stood {
                        sides: kreate_scene::topo::Sides {
                            out: s.out,
                            inside: s.inside,
                        },
                        place: s.place,
                    }),
                })
                .collect(),
            radius2: Some(r.radius2)
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0),
        },
        "shell" if r.distance.is_finite() => Shape::Shell {
            thickness: r.distance,
            open: r.open.min(6),
            open_faces: r.open_faces.iter().map(face_ref_from).collect(),
        },
        "draft" if r.angle.is_finite() && r.step.iter().all(|v| v.is_finite()) => Shape::Draft {
            angle: r.angle.clamp(-1.4, 1.4),
            pull: if r.step == [0.0; 3] {
                [0.0, 0.0, 1.0]
            } else {
                r.step
            },
            neutral: r
                .points
                .first()
                .copied()
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .unwrap_or([0.0; 3]),
        },
        "rib" if r.distance.is_finite() => Shape::Rib {
            thickness: r.distance.abs(),
            depth: Some(r.angle)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0),
            flip: r.symmetric,
        },
        "imported_brep" if !r.brep_text.is_empty() => Shape::ImportedBrep {
            brep: r.brep_text.as_bytes().to_vec(),
        },
        "pattern" if r.step.iter().all(|v| v.is_finite()) => Shape::Pattern {
            count: r.count.clamp(1, 1000),
            step: r.step,
            count2: r.axis[0].clamp(1, 1000),
            step2: r
                .points
                .first()
                .copied()
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .unwrap_or([0.0; 3]),
            of: r.of.clone(),
        },
        "circular" => Shape::Circular {
            count: r.count.clamp(1, 1000),
            axis: r.axis[0].min(2),
            // Written before it had one: all the way round.
            angle: if r.angle.is_finite() && r.angle != 0.0 {
                r.angle
            } else {
                std::f64::consts::TAU
            },
            around: (r.path != 0).then(|| kreate_scene::Uid::from_raw(r.path)),
            of: r.of.clone(),
        },
        "mirror" => Shape::Mirror {
            axis: r.axis[0].min(2),
            of: r.of.clone(),
        },
        "split" => Shape::Split {
            by: goal_from(r.to.as_ref()?)?,
            other: r.symmetric,
        },
        "sweep" if r.distance.is_finite() && r.path != 0 => Shape::Sweep {
            path: kreate_scene::Uid::from_raw(r.path),
            scale_end: r.distance,
            caps: r.symmetric,
        },
        "sheet_metal"
            if r.distance.is_finite()
                && r.distance > 0.0
                && r.angle.is_finite()
                && r.step.iter().all(|v| v.is_finite()) =>
        {
            Shape::SheetMetal {
                thickness: r.distance,
                radius: r.step[0].max(0.0),
                k_factor: r.step[1].clamp(0.0, 1.0),
                angle: r.angle,
                height: r.step[2].max(0.0),
                edges: r
                    .edges
                    .iter()
                    .filter(|e| e[0].is_finite() && e[1].is_finite())
                    .copied()
                    .collect(),
                flat: r.symmetric,
                own: r
                    .own
                    .iter()
                    .filter(|f| f.iter().all(|v| v.is_finite()))
                    .map(|f| kreate_scene::feature::OwnFlange {
                        at: [f[0], f[1]],
                        height: f[2].max(0.0),
                        angle: f[3],
                    })
                    .collect(),
            }
        }
        "hole" if r.distance.is_finite() && r.angle.is_finite() => Shape::Hole {
            kind: r.open.min(3),
            size: r.count.min(kreate_mesh::mech::METRIC.len() as u32 - 1),
            diameter: r.angle.max(0.0),
            depth: r.distance.max(0.0),
            through: r.symmetric,
        },
        "loft" => Shape::Loft {
            sections: r
                .sections
                .iter()
                .map(|u| kreate_scene::Uid::from_raw(*u))
                .collect(),
        },
        _ => return None,
    };
    Some(Feature {
        shape,
        sketch: kreate_scene::Uid::from_raw(r.sketch),
        seeds: r
            .seeds
            .iter()
            .filter(|s| s[0].is_finite() && s[1].is_finite())
            .copied()
            .collect(),
        operation: Operation::from_tag(&r.operation)?,
        order: r.order,
        suppressed: r.suppressed,
        name: r.name.clone(),
    })
}
