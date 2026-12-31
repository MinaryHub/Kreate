//! The document: objects, datablocks, hierarchy and selection.
//!
//! # Typed arenas, not an ECS
//!
//! A modelling document holds thousands to a few million objects, and the
//! dominant cost lives *inside* meshes rather than across objects — so an ECS
//! optimises the wrong axis. Worse, archetype moves fight structural-sharing
//! undo: adding or removing a component would copy component storage on every
//! change, which is precisely what the copy-on-write design exists to avoid.
//! And what is needed here is a *serialisable, versioned document with stable
//! ids and referential integrity*, which is a different thing from an execution
//! layout.
//!
//! # Datablock indirection from day one
//!
//! An object references a mesh by id rather than owning it. That makes linked
//! duplicates and true instancing free, and it is effectively impossible to
//! retrofit once a couple of hundred call sites assume `object.mesh` is owned.
//!
//! # Copy-on-write
//!
//! Cloning a `Document` is a handful of refcount bumps: the arenas hold `Arc`
//! datablocks, and each `MeshData` in turn holds one `Arc` per attribute array.
//! Moving fifty vertices on a million-vertex mesh copies the position array and
//! nothing else. That is what makes undo snapshots affordable, gives the
//! renderer a lock-free immutable view, and lets autosave serialise on a worker
//! thread without stalling a frame.

use std::sync::Arc;

use kreate_math::{DAffine3, DQuat, DTransform, DVec3};
use kreate_mesh::arena::Arena;
use kreate_mesh::{define_id, MeshData};
use kreate_reflect::{DatablockKind, Uid};

use crate::camera::Camera;
use crate::image::Image;
use crate::light::{Light, World};

define_id! {
    /// An object in the scene graph.
    pub struct ObjectId;
}
define_id! {
    /// A mesh datablock. Several objects may share one.
    pub struct MeshId;
}
define_id! {
    /// A camera datablock.
    ///
    /// Distinct from `ObjectId`: the object is *where* the camera is and the
    /// datablock is *what* it is. Two objects can share one lens, which is
    /// what a stereo pair or a set of matched angles wants, and what §1.4's
    /// argument for meshes says about every datablock.
    pub struct CameraId;
}

kreate_mesh::define_id! {
    /// An image datablock.
    ///
    /// Several materials share one texture routinely, which is the ordinary
    /// case for datablock indirection rather than an exotic one.
    pub struct ImageId;
}

kreate_mesh::define_id! {
    /// A material datablock.
    pub struct MaterialId;
}

define_id! {
    /// A light datablock.
    ///
    /// The same separation as a camera's, and §2.2 is explicit about it: a
    /// hundred linked copies of a lamp share one bulb, so the object is *where*
    /// the light is and the datablock is *what* it is. Changing a studio's
    /// colour is then one edit rather than a hundred.
    pub struct LightId;
}

define_id! {
    /// An armature datablock: bones at rest. The pose is on the object, so
    /// two characters can share one skeleton and stand differently.
    pub struct ArmatureId;
}

define_id! {
    /// A world datablock: what light arrives from no object in particular.
    ///
    /// An arena and not a field on the document, because a studio setup is a
    /// thing to share between files — which is what library linking is for and
    /// what a bare field could not be reached by.
    pub struct WorldId;
}
define_id! {
    /// An action datablock: a set of curves, played by whatever is given it.
    ///
    /// A datablock rather than a field on the object for §2.4's reason: a walk
    /// cycle is shared between characters, and an animation that lived inside
    /// one object could not be.
    pub struct ActionId;
}

define_id! {
    /// A collection: a named grouping of objects, orthogonal to the parent
    /// hierarchy.
    pub struct CollectionId;
}

/// What an object *is*.
#[derive(Clone, Debug, PartialEq)]
pub enum ObjectData {
    /// A transform with no geometry. Useful as a pivot or a rig control.
    Empty,
    Mesh(MeshId),
    Camera(CameraId),
    Light(LightId),
    Armature(ArmatureId),
}

/// Whether a datablock is owned by this file or linked from another.
///
/// Modelled from day one even though library linking is not yet exposed:
/// retrofitting it means auditing every mutation site for "is this allowed to be
/// written", which is the kind of change that never happens cleanly.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Linkage {
    #[default]
    Local,
    /// Read-only until explicitly made local.
    Linked { library: String, name: String },
}

impl Linkage {
    pub fn is_editable(&self) -> bool {
        matches!(self, Linkage::Local)
    }
}

/// A part put face to face against another, as it was put: the two faces,
/// each by a point on it and the way it looks, in its own part's space — so
/// they stay the faces they were however the parts are moved — with the gap
/// between them and how far the part is turned about the faces' normal.
/// Fusion's planar joint, kept, where `object.mate` alone only placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mate {
    /// The part it is against, by identity.
    pub target: Uid,
    /// A point on this part's face and the face's outward normal, in this
    /// part's own space.
    pub from: DVec3,
    pub from_normal: DVec3,
    /// The same for the other part's face, in that part's space.
    pub to: DVec3,
    pub to_normal: DVec3,
    /// The gap left between the faces, in metres.
    pub offset: f64,
    /// How far it is turned about the normal from where it was put, in
    /// radians.
    pub angle: f64,
}

/// Mechanical / engineering metadata attached to an object for KOrchestra
/// Zero-Copy digital-twin synchronization (`layer:mech`) and downstream CAE,
/// electrical, control, and simulation tools.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineeringProps {
    pub stroke_mm: Option<f64>,
    pub power_kw: Option<f64>,
    pub material: Option<String>,
    pub kynex_template: Option<String>,
    pub mass_kg: Option<f64>,
    pub mount_points: Vec<String>,
    /// Additional free-form key/value parameters preserved across `.kreate` saves.
    pub extra: std::collections::BTreeMap<String, String>,
}

impl EngineeringProps {
    pub fn is_empty(&self) -> bool {
        self.stroke_mm.is_none()
            && self.power_kw.is_none()
            && self.material.as_deref().is_none_or(|s| s.trim().is_empty())
            && self
                .kynex_template
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && self.mass_kg.is_none()
            && self.mount_points.is_empty()
            && self.extra.is_empty()
    }
}

/// One object.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub name: String,
    pub parent: Option<ObjectId>,
    /// Inverse of the parent's world matrix at the moment of parenting.
    ///
    /// Without this, parenting an object teleports it: its local transform would
    /// suddenly be interpreted relative to the parent. Storing the inverse keeps
    /// the object exactly where it was.
    pub parent_inverse: DAffine3,
    /// The bone of the parent armature it follows, by name: Blender's Bone
    /// parent. The object then hangs from the bone's posed frame rather than
    /// from the armature's, and turns and moves with it rigidly — a part
    /// carried by a joint, with nothing merged and no weights painted. `None`
    /// for an ordinary parent, and when the bone is not there.
    pub parent_bone: Option<String>,
    pub transform: DTransform,
    /// The angles its rotation was last said in, by a person, a key or a
    /// driver. Asked for with [`Object::angles`], which looks whether they are
    /// still true: whatever writes the rotation alone leaves them behind.
    pub euler: DVec3,
    pub data: ObjectData,
    pub visible: bool,
    pub selectable: bool,
    pub linkage: Linkage,
    /// Per-slot materials that win over the mesh's. Usually empty.
    ///
    /// See [`MaterialOverrides`] and [`Document::material_at`].
    pub material_overrides: MaterialOverrides,
    /// How it looks where that is not what it is made of: Fusion's
    /// appearances over its physical materials. See [`Looks`].
    pub looks: Looks,
    /// Which objects its light and its shadows get to, when it is a light.
    pub light_links: crate::light::LightLinks,
    /// This object's identity, for as long as the document exists and across
    /// saves.
    ///
    /// Assigned by [`Document::add_object`] and never by a caller — which is
    /// what makes a duplicate a new object rather than a second handle on the
    /// same one. `Uid::NONE` until then.
    ///
    /// Not the same thing as an `ObjectId`: that is an arena slot with a
    /// generation only in debug builds, so in a release build a reused slot is
    /// indistinguishable from the object that used to be there. A curve keyed
    /// on one would start driving whatever was created next.
    pub uid: Uid,
    /// Applied in order to produce the geometry that is drawn.
    ///
    /// The document holds the cage the user edits; what appears on screen is the
    /// result of running this stack over it. See [`crate::modifier`] for why the
    /// evaluated result is cached outside the document rather than here.
    pub modifiers: Vec<crate::modifier::ModifierInstance>,
    /// A geometry node graph run after the stack: see [`crate::geonodes`].
    pub geometry_nodes: Option<crate::geonodes::GeoGraph>,
    /// Its sketch's constraints, on its mesh's vertices: see
    /// [`crate::sketch`]. Empty for an object that is not a sketch.
    pub sketch: Vec<crate::sketch::Constraint>,
    /// Its sketch's lines, between its mesh's vertices. Here and not as the
    /// mesh's edges because a mesh's edges are its faces', and a line drawn
    /// in a sketch bounds no face of its own until the regions are found.
    pub sketch_lines: Vec<[u32; 2]>,
    /// What it draws in its own plane, when it is a drawing: see
    /// [`crate::drawing`]. What a sketch becomes.
    pub drawing: Option<Box<crate::drawing::Drawing>>,
    /// What makes it a body: its features, run in order, are what it shows
    /// in place of its mesh. See [`crate::feature`]. Empty for anything else.
    pub features: Vec<crate::feature::Feature>,
    /// Features a newer build wrote that this one cannot run, as the file
    /// had them (each a record, in the container's own words): kept and
    /// written back in their place on the timeline, so opening and saving a
    /// newer file here does not take them out of it. The body is built from
    /// the rest.
    pub foreign_features: Vec<String>,
    /// The action this object plays, if it is animated.
    pub action: Option<ActionId>,
    /// Actions laid on the timeline under the active one: see [`crate::nla`].
    pub nla: Vec<crate::nla::NlaStrip>,
    /// Properties of this object that are expressions of others'. See
    /// [`crate::driver`].
    pub drivers: Vec<crate::driver::Driver>,
    /// How this object holds its armature's bones. Empty for anything that is
    /// not an armature, and for one at rest.
    pub pose: crate::armature::Pose,
    /// The armature object this mesh follows, by identity — what Blender's
    /// Armature modifier names. See [`crate::skin`].
    pub skin: Option<Uid>,
    /// Skin by dual quaternions rather than by the linear blend: Blender's
    /// Preserve Volume. Keeps a twisted joint round.
    pub preserve_volume: bool,
    /// The vertex group being painted and shown, by name — Blender's active
    /// group, on the object as Blender keeps it.
    pub active_group: Option<String>,
    /// Shape keys, in the order they were made, and how far each is turned up.
    pub shape_keys: Vec<crate::shape::ShapeKey>,
    /// The key the panel shows and edit mode edits; `None` for the basis.
    pub active_shape: Option<String>,
    /// The key traded into the mesh's positions while edit mode edits it —
    /// see `shape`. `None` the rest of the time.
    pub editing_shape: Option<String>,
    /// What it is to the simulation: a rigid body, a collider, cloth,
    /// particle systems. See [`crate::physics`].
    pub physics: crate::physics::ObjectPhysics,
    /// What it is to a robot: a link, a joint, a collision shape. See
    /// [`crate::robot`].
    pub robot: Option<crate::robot::RobotPart>,
    /// What makes it a curve object: the splines it shows as a wire, a tube
    /// or a ribbon, in place of its mesh. See [`crate::curve`].
    pub curve: Option<crate::curve::Curve>,
    /// Carried along a curve object as the clock runs. See
    /// [`crate::curve::FollowPath`].
    pub path: Option<crate::curve::FollowPath>,
    /// The mate that puts it against another part, kept so its gap and its
    /// turn can be changed after: see [`Mate`].
    pub mate: Option<Mate>,
    /// The picture or the film it is, stood in the scene to work from: see
    /// [`crate::reference`].
    pub reference: Option<Box<crate::reference::Reference>>,
    /// The script line that made its mesh — `object.add_door(width=0.9, …)`
    /// — kept so its parameters can be changed after (the Properties
    /// editor's Architecture panel), which makes the mesh again. Where it
    /// stands is not in it: that is the object's transform.
    pub generator: Option<String>,
    /// Persistent reference to the host body face this sketch or datum is
    /// attached to, so editing an upstream extrude/feature moves it automatically.
    pub host_face: Option<crate::topo::FaceRef>,
    /// Persistent KOrchestra shared-entity identifier (e.g. `ent:cyl_stopper_01`),
    /// preserved across saves and geometry edits.
    pub entity_uid: Option<String>,
    /// Engineering component kind (e.g. `cylinder`, `motor`, `conveyor`,
    /// `robot`, `sensor`, `valve`, `panel`, `bracket`).
    pub engineering_kind: Option<String>,
    /// Engineering properties synchronized into KOrchestra `layer:mech`.
    pub engineering_props: EngineeringProps,
}

impl Object {
    pub fn new(name: impl Into<String>, data: ObjectData) -> Self {
        Self {
            name: name.into(),
            parent: None,
            parent_inverse: DAffine3::IDENTITY,
            parent_bone: None,
            transform: DTransform::IDENTITY,
            euler: DVec3::ZERO,
            data,
            visible: true,
            selectable: true,
            linkage: Linkage::Local,
            // Empty: the mesh's slots answer unless something overrides one.
            material_overrides: MaterialOverrides::new(),
            looks: Looks::default(),
            light_links: Default::default(),
            uid: Uid::NONE,
            modifiers: Vec::new(),
            geometry_nodes: None,
            sketch: Vec::new(),
            sketch_lines: Vec::new(),
            drawing: None,
            features: Vec::new(),
            foreign_features: Vec::new(),
            action: None,
            nla: Vec::new(),
            drivers: Vec::new(),
            pose: crate::armature::Pose::default(),
            skin: None,
            preserve_volume: false,
            active_group: None,
            shape_keys: Vec::new(),
            active_shape: None,
            editing_shape: None,
            physics: crate::physics::ObjectPhysics::default(),
            robot: None,
            curve: None,
            path: None,
            mate: None,
            reference: None,
            generator: None,
            host_face: None,
            entity_uid: None,
            engineering_kind: None,
            engineering_props: EngineeringProps::default(),
        }
    }

    pub fn mesh(&self) -> Option<MeshId> {
        match self.data {
            ObjectData::Mesh(id) => Some(id),
            _ => None,
        }
    }

    /// How it is turned, in angles: about X first, then Y, then Z. What a
    /// field shows, a key holds and a driver reads.
    ///
    /// Those it was last turned to, whole turns and all; or, once something
    /// has turned it without saying angles, the ones nearest to those.
    pub fn angles(&self) -> DVec3 {
        // Not turned at all is what clearing a rotation leaves, and that is
        // no turn, not as many whole ones as it had before.
        if self.transform.rotation == DQuat::IDENTITY {
            return DVec3::ZERO;
        }
        crate::animation::nearest_euler(self.transform.rotation, self.euler)
    }

    /// Turns it to `angles` and keeps them as they are said: two whole turns
    /// look like none, and are two whole turns to the key that takes them.
    pub fn turn_to(&mut self, angles: DVec3) {
        self.transform.rotation = crate::animation::from_euler(angles).normalize();
        self.euler = angles;
    }

    /// Turns it on by `angle` about `axis`, a direction in its parent's space,
    /// its angles going the whole way with it.
    pub fn turn_by(&mut self, axis: DVec3, angle: f64) {
        let from = self.transform.rotation;
        // By quarters: nearer than that, the angles nearest the last ones are
        // the ones it passed through.
        let steps = (angle.abs() / std::f64::consts::FRAC_PI_2).ceil();
        let steps = steps.clamp(1.0, 4000.0);
        for step in 1..=steps as u32 {
            let turn = DQuat::from_axis_angle(axis, angle * f64::from(step) / steps);
            self.transform.rotation = (turn * from).normalize();
            self.keep_angles();
        }
    }

    /// Its rotation was written: its angles go on from the ones they were.
    pub fn keep_angles(&mut self) {
        self.euler = self.angles();
    }

    /// The value of a property an action or a driver can move, as its curves
    /// see it.
    pub fn channel(&self, property: &str) -> Option<DVec3> {
        match property {
            "rotation_euler" => Some(self.angles()),
            other => crate::animation::read_object(&self.transform, other),
        }
    }

    /// Resolves the persistent KOrchestra `entity_uid` for this object.
    ///
    /// Uses the explicit `entity_uid` when non-empty; otherwise derives a
    /// deterministic `ent:<kind>_<uid>` identifier from `engineering_kind` and
    /// the object's persistent [`Uid`].
    pub fn resolved_entity_uid(&self) -> Option<String> {
        if let Some(uid) = self
            .entity_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(uid.to_string());
        }
        let kind = self
            .engineering_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let clean_kind: String = kind
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let raw = self.uid.raw();
        if raw != 0 {
            Some(format!("ent:{clean_kind}_{raw:x}"))
        } else {
            let clean_name: String = self
                .name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            Some(format!("ent:{clean_kind}_{clean_name}"))
        }
    }
}

/// What an object overrides about its mesh's materials.
///
/// Empty for almost every object, which is why it is a `Vec` and not a map:
/// the common case costs a pointer and no allocation, and the uncommon one is
/// a handful of slots.
///
/// Modelled now rather than later because the alternative is auditing every
/// material lookup afterwards. Blender has exactly this — a slot links either
/// to the data or to the object — and the case it exists for is ordinary: two
/// linked copies of a chair, one of them upholstered differently.
pub type MaterialOverrides = Vec<Option<MaterialId>>;

/// How an object looks where that is not what it is made of: a steel part
/// painted red is red to the eye and steel to the scales.
///
/// The mesh's slots, and the object's overrides of them, say what the parts
/// *are*: their density, their name in the parts list. What is here lies over
/// that and is only seen, on this one object — a linked copy keeps its own
/// looks. Taken off again, the stuff itself shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looks {
    /// What each slot shows; `None`, or past the end, is what it is made of.
    pub slots: MaterialOverrides,
    /// Faces of a body that have a slot of their own, to look otherwise than
    /// the rest of it. A mesh's faces say theirs themselves
    /// (`material_index`); a body's are made again with each change to its
    /// features, so these are found on it by where they are.
    pub faces: Vec<FaceSlot>,
}

impl Looks {
    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none) && self.faces.is_empty()
    }

    /// What a slot shows instead of what it is made of.
    pub fn of(&self, slot: usize) -> Option<MaterialId> {
        self.slots.get(slot).copied().flatten()
    }

    /// Has `slot` show `material`, or with `None` what it is made of.
    pub fn set(&mut self, slot: usize, material: Option<MaterialId>) {
        if self.slots.len() <= slot && material.is_some() {
            self.slots.resize(slot + 1, None);
        }
        if let Some(at) = self.slots.get_mut(slot) {
            *at = material;
        }
        while self.slots.last() == Some(&None) {
            self.slots.pop();
        }
    }

    /// The same with every material named by `other`'s: for a copy into
    /// another document. One it has no name for shows what is under it.
    pub fn named(&self, mut other: impl FnMut(MaterialId) -> Option<MaterialId>) -> Self {
        Self {
            slots: self.slots.iter().map(|s| other((*s)?)).collect(),
            faces: self.faces.clone(),
        }
    }
}

/// A face of a body in a slot of its own: see [`Looks::faces`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceSlot {
    /// A point on the face, and the way it looked there, in the body's space.
    pub at: [f64; 3],
    pub normal: [f64; 3],
    /// How big all of the face was, in square metres.
    pub area: f64,
    pub slot: u32,
}

/// What [`Document::purge_unused`] removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Purged {
    pub meshes: usize,
    pub materials: usize,
    pub images: usize,
}

/// A material, deliberately a "standard surface" and nothing more.
///
/// Its parameters map near-1:1 onto both glTF metal-rough and
/// `UsdPreviewSurface`, which were designed to match each other. Arbitrary
/// shader graphs are a separate problem and are never imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    /// The base colour: a reflectance, bounded by one.
    ///
    /// Typed rather than `[f32; 4]`, which is what this was before §2.1's
    /// colour work: a bare array says nothing about which space it is in, and
    /// the two colour bugs that discipline was introduced after were both a
    /// value in the wrong one. For a dielectric this is the diffuse albedo and
    /// for a metal the specular colour — `metallic` says which, which is the
    /// whole trick of the metal-roughness parameterisation.
    ///
    /// glTF's `baseColorFactor` is linear too, so the boundary is a copy and
    /// not a decode.
    pub base_color: kreate_math::SceneRgb,
    /// Opacity. Separate from the colour because it is not one: a transfer
    /// function applies to the three and never to this.
    pub alpha: f32,
    pub metallic: f32,
    pub roughness: f32,
    /// A texture multiplying the base colour, if one is assigned.
    ///
    /// A field beside the numbers rather than a node the user wired, for the
    /// reason v1 §5.6 gave the standard surface a fast path: the graph is the
    /// canonical form and these are a shorter route to the same model, which is
    /// what [`crate::shader::ShaderGraph::for_material`] exists to make
    /// checkable. When there is a node editor to build one in, a material will
    /// carry its own graph and this becomes the thing that graph is built from
    /// on the way in.
    pub base_color_image: Option<ImageId>,
    /// glTF's `metallicRoughnessTexture`: roughness in green, metallic in blue.
    ///
    /// Each channel *multiplies* its dial, the way the base colour map
    /// multiplies the colour — so a map assigned over a roughness of 1 means
    /// what the map says, and the dial goes on meaning something afterwards.
    /// Red is left alone: glTF packs occlusion there, and a map that serves
    /// both is the ordinary case.
    pub metallic_roughness_image: Option<ImageId>,
    /// A tangent-space normal map, +Y up (the OpenGL and glTF convention).
    pub normal_image: Option<ImageId>,
    /// How far the normal map tilts the surface. glTF's `normalTexture.scale`:
    /// it scales the map's X and Y before the vector is renormalised, so zero
    /// is a flat surface and one is the map as painted.
    pub normal_strength: f32,
    /// A colour image the glow is multiplied by: where a surface glows, and in
    /// what colour — a screen, a lit window. glTF's `emissiveTexture`.
    pub emission_image: Option<ImageId>,
    /// glTF's occlusion map: how much of the surroundings' light reaches in,
    /// in red. See [`MaterialMap::Occlusion`].
    pub occlusion_image: Option<ImageId>,
    /// How much of the occlusion map is used, 0 to 1: glTF's `strength`.
    pub occlusion_strength: f32,
    /// The colour the surface glows with, beside how brightly.
    ///
    /// Two fields rather than one radiance, the way a light keeps its tint
    /// apart from its intensity: the colour is what somebody picks from a
    /// swatch and the strength is the number they turn up, and a single
    /// premultiplied colour makes "brighter, same hue" a three-field edit.
    pub emission: kreate_math::SceneRgb,
    /// How bright the glow is, in nits (cd/m²) — the unit §7.1 gave area
    /// lights, because an emitting surface *is* one. Zero is no glow at all,
    /// which is the default: most surfaces only reflect.
    pub emission_strength: f32,
    /// How much of the light that is not reflected passes through rather than
    /// being scattered back: zero is a solid, one is glass. glTF's
    /// `KHR_materials_transmission`.
    pub transmission: f32,
    /// The index of refraction, for what passes through: 1.5 for glass, 1.33
    /// for water. glTF's `KHR_materials_ior`, and its default.
    pub ior: f32,
    /// A thin sheet — a window pane, a bubble — rather than a solid of
    /// glass: what is seen through it is not shifted, as through a pane it
    /// is not, the way out undoing the bend of the way in. The rasterised
    /// view bends what is behind a surface by its front face alone, and
    /// through a pane that put the frame behind it somewhere else and moved
    /// it with the view. glTF's transmission without `KHR_materials_volume`.
    pub thin: bool,
    /// Where the surface is cut away: wherever its opacity — `alpha`, times
    /// the base colour image's alpha — is below this. glTF's `MASK` and its
    /// `alphaCutoff`: a leaf drawn on a card. `None` is solid throughout.
    pub alpha_clip: Option<f32>,
    /// Whether both sides of thin geometry (foliage, cloth, labels) are drawn.
    pub double_sided: bool,
    /// The layers over the plain surface: a varnish, a sheen, a brushed
    /// highlight, a specular weight. See [`crate::shader::SurfaceLayers`].
    pub layers: crate::shader::SurfaceLayers,
    /// The material's own shading graph, once somebody has asked for one.
    ///
    /// `None` is the fast path v1 §5.6 describes: the flat fields above *are*
    /// the material, and [`crate::shader::ShaderGraph::for_material`] reaches
    /// the same model by a shorter route. `Some` is Blender's "Use Nodes": the
    /// graph is authoritative and the flat fields are what the material was
    /// before, kept so that turning nodes off gives it back.
    ///
    /// Inline rather than a datablock of its own. A graph shared between
    /// materials is Blender's node *group*, which is a different feature and
    /// wants its own identity; a material's tree belongs to the material.
    pub graph: Option<crate::shader::ShaderGraph>,
    /// The action animating this material's values, if any.
    pub action: Option<ActionId>,
    /// What the stuff weighs, kilograms per cubic metre, when the material
    /// says: a part made of it is weighed by this rather than by the scene's
    /// density. Fusion's physical material, look and mass in one.
    pub density: Option<f64>,
    /// The library entry it was made from, by id
    /// ([`crate::material_library`]), so choosing the same one again reuses it.
    pub physical: Option<String>,
    /// What an engineer asks of the stuff — how stiff it is, what it bears —
    /// where that is not the library's figure for it, or it is no stuff of the
    /// library's. [`crate::material_library::engineering_of`] gives both.
    pub engineering: crate::engineering::Engineering,
    /// How the pattern of the library's stuff lies in the part: the way wood's
    /// grain runs, and how large it is. See [`Grain`].
    pub grain: Grain,
    pub linkage: Linkage,
    /// Assigned by the document. See [`Uid`].
    pub uid: Uid,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: "Material".into(),
            base_color: kreate_math::SceneRgb::new(0.8, 0.8, 0.8),
            alpha: 1.0,
            metallic: 0.0,
            roughness: 0.5,
            base_color_image: None,
            metallic_roughness_image: None,
            normal_image: None,
            normal_strength: 1.0,
            emission_image: None,
            occlusion_image: None,
            occlusion_strength: 1.0,
            emission: kreate_math::SceneRgb::new(1.0, 1.0, 1.0),
            emission_strength: 0.0,
            transmission: 0.0,
            ior: 1.5,
            thin: false,
            alpha_clip: None,
            double_sided: false,
            layers: crate::shader::SurfaceLayers::default(),
            graph: None,
            action: None,
            density: None,
            physical: None,
            engineering: Default::default(),
            grain: Grain::default(),
            linkage: Linkage::Local,
            uid: Uid::NONE,
        }
    }
}

/// How the pattern of a material of the library's lies: Fusion's texture
/// scale and rotation, for the stuff whose pattern is worked out and not a
/// picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grain {
    /// How many times as large as the library has it.
    pub scale: f32,
    /// Turned about X, then Y, then Z, in degrees, from the way the library
    /// has it: wood's grain, and brushed metal's, along X.
    pub turn: [f32; 3],
}

impl Default for Grain {
    fn default() -> Self {
        Self {
            scale: 1.0,
            turn: [0.0; 3],
        }
    }
}

impl Grain {
    /// Along one of the object's axes, 0 to 2.
    pub fn along(axis: usize) -> Self {
        // What takes that axis of the point to X, where the grain is read.
        let turn = match axis {
            1 => [0.0, 0.0, -90.0],
            2 => [0.0, 90.0, 0.0],
            _ => [0.0; 3],
        };
        Self {
            turn,
            ..Self::default()
        }
    }

    /// The axis it runs along, when it is one.
    pub fn axis(&self) -> Option<usize> {
        (0..3).find(|a| Self::along(*a).turn == self.turn)
    }

    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// Held to what can be drawn.
    pub fn held(self) -> Self {
        let turn = self.turn.map(|a| if a.is_finite() { a } else { 0.0 });
        let scale = match self.scale.is_finite() && self.scale > 0.0 {
            true => self.scale.clamp(0.01, 100.0),
            false => 1.0,
        };
        Self { scale, turn }
    }
}

/// A material as one without nodes has it. See [`Material::flat`].
#[derive(Clone, Debug)]
pub struct Flat {
    pub material: Material,
    /// The inputs of its surface that something a material without nodes
    /// cannot have is wired into, by their numbers.
    pub beyond: Vec<usize>,
}

/// Which of a material's images: the texture slots a standard surface has.
///
/// One enum rather than three fields read by name everywhere, because every
/// place that touches one touches all of them — the file, the clipboard, the
/// operator, the panel — and a map added later must not be one those places
/// forget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaterialMap {
    BaseColor,
    MetallicRoughness,
    Normal,
    Emission,
    /// How much of the light from the surroundings reaches into each
    /// crease, in red: glTF's occlusion map. Often the same picture as the
    /// metal-roughness one, its red channel otherwise unused.
    Occlusion,
}

impl MaterialMap {
    /// Every map, in the order the panel lists them and the operator numbers
    /// them.
    pub const ALL: [MaterialMap; 5] = [
        MaterialMap::BaseColor,
        MaterialMap::MetallicRoughness,
        MaterialMap::Normal,
        MaterialMap::Emission,
        MaterialMap::Occlusion,
    ];

    /// A stable name for scripts and files. Not the discriminant, for the
    /// reason `NodeKind::tag` gives.
    pub fn tag(self) -> &'static str {
        match self {
            MaterialMap::BaseColor => "base_color",
            MaterialMap::MetallicRoughness => "metallic_roughness",
            MaterialMap::Normal => "normal",
            MaterialMap::Emission => "emission",
            MaterialMap::Occlusion => "occlusion",
        }
    }

    /// What the numbers in an image in this slot are.
    ///
    /// **Declared by the slot, not guessed from the file** (§2.1). A base colour
    /// is a reflectance somebody chose by eye, which is what an eight-bit file
    /// holds; a roughness or a normal is a measurement, and running it through
    /// sRGB's curve moves every value but the two ends.
    pub fn color_space(self) -> crate::image::ColorSpace {
        match self {
            MaterialMap::BaseColor | MaterialMap::Emission => crate::image::ColorSpace::Srgb,
            MaterialMap::MetallicRoughness | MaterialMap::Normal | MaterialMap::Occlusion => {
                crate::image::ColorSpace::Raw
            }
        }
    }
}

impl Material {
    /// The layers the material is shaded with: its graph's surface's, when it
    /// has a graph, or its own.
    pub fn surface_layers(&self) -> crate::shader::SurfaceLayers {
        use crate::shader::{NodeKind, SurfaceLayers};
        let from_graph = self.graph.as_ref().and_then(|g| {
            let kind = &g.nodes.get(g.output()?)?.kind;
            match kind {
                NodeKind::Surface {
                    specular,
                    coat,
                    coat_roughness,
                    sheen_color,
                    sheen_roughness,
                    anisotropy,
                    anisotropy_rotation,
                    subsurface,
                    subsurface_color,
                    subsurface_radius,
                    attenuation_color,
                    attenuation_distance,
                    diffuse_roughness,
                    coat_ior,
                    coat_tint,
                    iridescence,
                    iridescence_ior,
                    iridescence_thickness,
                    shadow_catcher,
                    dispersion,
                    dispersion_abbe,
                    ..
                } => Some(SurfaceLayers {
                    specular: *specular,
                    coat: *coat,
                    coat_roughness: *coat_roughness,
                    sheen_color: *sheen_color,
                    sheen_roughness: *sheen_roughness,
                    anisotropy: *anisotropy,
                    anisotropy_rotation: *anisotropy_rotation,
                    subsurface: *subsurface,
                    subsurface_color: *subsurface_color,
                    subsurface_radius: *subsurface_radius,
                    attenuation_color: *attenuation_color,
                    attenuation_distance: *attenuation_distance,
                    diffuse_roughness: *diffuse_roughness,
                    coat_ior: *coat_ior,
                    coat_tint: *coat_tint,
                    iridescence: *iridescence,
                    iridescence_ior: *iridescence_ior,
                    iridescence_thickness: *iridescence_thickness,
                    shadow_catcher: *shadow_catcher,
                    dispersion: *dispersion,
                    dispersion_abbe: *dispersion_abbe,
                }),
                _ => None,
            }
        });
        from_graph.unwrap_or(self.layers)
    }

    /// What the surface emits on its own: the colour times the strength, in
    /// nits. The number the renderer adds to what it reflects.
    pub fn emitted(&self) -> kreate_math::SceneRgb {
        let k = self.emission_strength.max(0.0);
        kreate_math::SceneRgb::new(
            self.emission.r * k,
            self.emission.g * k,
            self.emission.b * k,
        )
    }

    /// The graph this material shades with: its own, or the one its flat
    /// fields are.
    ///
    /// The one question every consumer asks — the compiler, the exporter, the
    /// node editor — answered in one place, so none of them can quietly read
    /// the flat fields of a material whose graph says something else.
    pub fn shading_graph(&self) -> crate::shader::ShaderGraph {
        match &self.graph {
            Some(graph) => graph.clone(),
            None => crate::shader::ShaderGraph::for_material(self),
        }
    }

    /// The material without nodes that is nearest to this one: the numbers of
    /// its surface and the pictures that feed it plainly. What a panel, a
    /// script and a file format go by, that have no nodes. Where something
    /// else is wired in it has the number and the picture it was given
    /// itself. Of a material without nodes, the same one.
    pub fn flat(&self) -> Flat {
        use crate::shader::NodeKind;
        let mut flat = Material {
            name: self.name.clone(),
            base_color: self.base_color,
            alpha: self.alpha,
            metallic: self.metallic,
            roughness: self.roughness,
            base_color_image: self.base_color_image,
            metallic_roughness_image: self.metallic_roughness_image,
            normal_image: self.normal_image,
            normal_strength: self.normal_strength,
            emission_image: self.emission_image,
            occlusion_image: self.occlusion_image,
            occlusion_strength: self.occlusion_strength,
            emission: self.emission,
            emission_strength: self.emission_strength,
            transmission: self.transmission,
            ior: self.ior,
            thin: self.thin,
            alpha_clip: self.alpha_clip,
            double_sided: self.double_sided,
            layers: self.surface_layers(),
            graph: None,
            action: self.action,
            density: self.density,
            physical: self.physical.clone(),
            engineering: self.engineering,
            grain: self.grain,
            linkage: self.linkage.clone(),
            uid: self.uid,
        };
        let mut beyond = Vec::new();
        let surface = self.graph.as_ref().and_then(|g| Some((g, g.output()?)));
        let Some((graph, at)) = surface else {
            return Flat {
                material: flat,
                beyond,
            };
        };
        if let NodeKind::Surface {
            base_color,
            metallic,
            roughness,
            emission,
            transmission,
            ior,
            alpha,
            clip,
            ..
        } = &graph.nodes[at].kind
        {
            let fed = |socket| graph.incoming(at, socket).is_some();
            (flat.transmission, flat.ior, flat.alpha) = (*transmission, *ior, *alpha);
            flat.alpha_clip = (*clip > 0.0).then_some(*clip);
            // Its colour.
            match graph.plain_input(0).filter(|f| f.channel.is_none()) {
                Some(from) => (flat.base_color, flat.base_color_image) = (from.by, from.image),
                None if fed(0) => beyond.push(0),
                None => (flat.base_color, flat.base_color_image) = (*base_color, None),
            }
            // Its metal and its roughness, which share a picture: blue and
            // green of it. A number of its own beside the other's picture is
            // only right as nothing, which that picture does not change.
            let number = |socket, own: f32| match graph.plain_input(socket) {
                Some(from) => Some((from.image.zip(from.channel), from.by.r)),
                None if fed(socket) => None,
                None => Some((None, own)),
            };
            let (metal, rough) = (number(1, *metallic), number(2, *roughness));
            let picture = |of: Option<(Option<(ImageId, usize)>, f32)>| of?.0;
            let image = picture(rough).or(picture(metal)).map(|(image, _)| image);
            let right = |of: Option<(Option<(ImageId, usize)>, f32)>, channel| match of {
                Some((Some(from), _)) => Some(from) == image.map(|i| (i, channel)),
                Some((None, by)) => image.is_none() || by == 0.0,
                None => false,
            };
            match right(metal, 2) && right(rough, 1) {
                true => {
                    flat.metallic_roughness_image = image;
                    flat.metallic = metal.map_or(flat.metallic, |m| m.1);
                    flat.roughness = rough.map_or(flat.roughness, |r| r.1);
                }
                false => {
                    for (socket, of) in [(1, metal), (2, rough)] {
                        if let (Some((None, by)), false) = (of, fed(socket)) {
                            match socket {
                                1 => flat.metallic = by,
                                _ => flat.roughness = by,
                            }
                        }
                    }
                    beyond.extend([1, 2].into_iter().filter(|s| fed(*s)));
                }
            }
            match graph.plain_normal() {
                Some((image, strength)) => {
                    (flat.normal_image, flat.normal_strength) = (Some(image), strength);
                }
                None if fed(3) => beyond.push(3),
                None => flat.normal_image = None,
            }
            // The glow: as it was set, or as the surface has it, whose colour
            // and strength are one there.
            let glow = graph.plain_input(4).filter(|f| f.channel.is_none());
            let mut colour = *emission;
            match glow {
                Some(from) => {
                    flat.emission_image = from.image;
                    let by = from.by;
                    colour = kreate_math::SceneRgb::new(
                        colour.r * by.r,
                        colour.g * by.g,
                        colour.b * by.b,
                    );
                }
                None if fed(4) => beyond.push(4),
                None => flat.emission_image = None,
            }
            if colour != self.emitted() {
                let most = colour.r.max(colour.g).max(colour.b);
                flat.emission_strength = most.max(0.0);
                if most > 0.0 {
                    let (r, g, b) = (colour.r / most, colour.g / most, colour.b / most);
                    flat.emission = kreate_math::SceneRgb::new(r, g, b);
                }
            }
            // Cut out by the colour picture's own opacity.
            let cut = graph.plain_input(5);
            let by_picture = cut.is_some_and(|f| {
                f.channel == Some(3) && f.image == flat.base_color_image && *clip > 0.0
            });
            if fed(5) && !by_picture {
                beyond.push(5);
            }
            match graph.plain_occlusion() {
                Some((image, strength)) => {
                    (flat.occlusion_image, flat.occlusion_strength) = (Some(image), strength);
                }
                None if fed(6) => beyond.push(6),
                None => flat.occlusion_image = None,
            }
            let rest = graph.links.iter().filter(|l| l.to_node == at);
            beyond.extend(rest.map(|l| l.to_socket).filter(|s| *s > 6));
        }
        Flat {
            material: flat,
            beyond,
        }
    }

    /// Every image the material holds, in its graph and in its maps: the maps
    /// under a graph too, since turning nodes off gives them back.
    pub fn images(&self) -> Vec<ImageId> {
        let mut out = self.graph.as_ref().map(|g| g.images()).unwrap_or_default();
        for image in MaterialMap::ALL.iter().filter_map(|m| self.map(*m)) {
            if !out.contains(&image) {
                out.push(image);
            }
        }
        out
    }

    /// The image in one of the material's texture slots.
    pub fn map(&self, map: MaterialMap) -> Option<ImageId> {
        match map {
            MaterialMap::BaseColor => self.base_color_image,
            MaterialMap::MetallicRoughness => self.metallic_roughness_image,
            MaterialMap::Normal => self.normal_image,
            MaterialMap::Emission => self.emission_image,
            MaterialMap::Occlusion => self.occlusion_image,
        }
    }

    /// The slot itself, to assign or clear.
    pub fn map_mut(&mut self, map: MaterialMap) -> &mut Option<ImageId> {
        match map {
            MaterialMap::BaseColor => &mut self.base_color_image,
            MaterialMap::MetallicRoughness => &mut self.metallic_roughness_image,
            MaterialMap::Normal => &mut self.normal_image,
            MaterialMap::Emission => &mut self.emission_image,
            MaterialMap::Occlusion => &mut self.occlusion_image,
        }
    }
}

/// A named group of objects — Blender's collection, one level under the
/// scene. An object is in at most one; one in none is in the scene itself.
#[derive(Clone, Debug, Default)]
pub struct Collection {
    pub name: String,
    pub objects: Vec<ObjectId>,
    /// Hidden in the viewport, and everything in it with it.
    pub hide: bool,
}

/// What is currently selected.
///
/// Object-level selection lives here; *mesh element* selection lives in
/// attribute layers on the mesh itself, so it round-trips through edit mode and
/// shares structurally under undo with no extra machinery.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub objects: Vec<ObjectId>,
    /// The object a modal operator acts on and the properties panel shows.
    /// Always also present in `objects` when set.
    pub active: Option<ObjectId>,
}

impl Selection {
    pub fn clear(&mut self) {
        self.objects.clear();
        self.active = None;
    }

    pub fn contains(&self, id: ObjectId) -> bool {
        self.objects.contains(&id)
    }

    pub fn add(&mut self, id: ObjectId) {
        if !self.contains(id) {
            self.objects.push(id);
        }
        self.active = Some(id);
    }

    /// Adds many at once, the last one active: `add` for each, without
    /// looking through what is selected again for every one.
    pub fn add_all(&mut self, ids: impl IntoIterator<Item = ObjectId>) {
        let mut held = self.lookup();
        for id in ids {
            if held.insert(id) {
                self.objects.push(id);
            }
            self.active = Some(id);
        }
    }

    /// The selection as a set, for asking about every object of a scene:
    /// `contains` reads the whole selection each time.
    pub fn lookup(&self) -> std::collections::HashSet<ObjectId> {
        self.objects.iter().copied().collect()
    }

    pub fn remove(&mut self, id: ObjectId) {
        self.remove_all([id]);
    }

    /// Takes many out at once: `remove` for each, without looking through
    /// what is selected again for every one.
    pub fn remove_all(&mut self, ids: impl IntoIterator<Item = ObjectId>) {
        let ids: std::collections::HashSet<ObjectId> = ids.into_iter().collect();
        self.objects.retain(|o| !ids.contains(o));
        if self.active.is_some_and(|a| ids.contains(&a)) {
            self.active = self.objects.last().copied();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

/// Why a reparent was refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReparentError {
    #[error("object does not exist")]
    NoSuchObject,
    #[error("parent does not exist")]
    NoSuchParent,
    #[error("that would create a cycle in the hierarchy")]
    WouldCycle,
}

/// A whole document.
#[derive(Clone, Debug, Default)]
pub struct Document {
    /// `Arc`ed, as meshes are: a copy of the document — every undo step, and
    /// the agreed scene a shared session keeps — shares the objects it did not
    /// change, and those compare by pointer. A write goes through
    /// `Arc::make_mut`.
    objects: Arena<ObjectId, Arc<Object>>,
    /// Meshes are `Arc`ed so a document clone is a refcount bump. The `MeshData`
    /// inside is itself copy-on-write per attribute array.
    meshes: Arena<MeshId, MeshEntry>,
    materials: Arena<MaterialId, Arc<Material>>,
    cameras: Arena<CameraId, Arc<Camera>>,
    /// Images are `Arc`ed like meshes, and each one is itself tiled with an
    /// `Arc` per tile — so a document clone is a refcount bump and a brush
    /// stroke copies the tiles it touched. See [`crate::image`].
    images: Arena<ImageId, Arc<Image>>,
    lights: Arena<LightId, Arc<Light>>,
    worlds: Arena<WorldId, Arc<World>>,
    actions: Arena<ActionId, Arc<crate::animation::Action>>,
    armatures: Arena<ArmatureId, Arc<crate::armature::Armature>>,
    /// The scene's clock: the frame it is on, the range it plays, how fast.
    pub playback: crate::animation::Playback,
    /// The 3D cursor, in the world: where new objects appear, what a rotation
    /// can turn about, and where Set Origin can put an origin. The scene's, as
    /// Blender keeps it, so it is saved with the file.
    pub cursor: kreate_math::DVec3,
    /// How the 3D cursor is turned: the work plane. Its Z is the plane's
    /// normal; the Cursor orientation constrains to its axes, and new objects
    /// are set square to it. Identity is the ground.
    pub cursor_rotation: kreate_math::DQuat,
    /// The camera the scene is seen and rendered through, when one is
    /// chosen (Blender's Set Active Camera). A marker with a camera bound
    /// overrides it from its frame on; see [`Document::camera_at`].
    pub scene_camera: Option<ObjectId>,
    /// The timeline's markers, in frame order, at most one to a frame.
    pub markers: Vec<crate::animation::Marker>,
    /// What is heard while it plays, in the order they are listed.
    pub sounds: Vec<crate::sound::Sound>,
    /// The unit it is drawn in, and what else a design keeps. See
    /// [`crate::design`].
    pub design: crate::design::DesignSettings,
    /// How a finished picture is made. See [`crate::render`].
    pub render: crate::render::RenderSettings,
    /// Gravity, steps, and the frames a bake covers. See [`crate::physics`].
    pub physics: crate::physics::PhysicsWorld,
    /// The last bake: what plays. Behind an `Arc` so a snapshot keeps it for
    /// the price of a pointer. Not saved with the file.
    pub physics_cache: Arc<crate::physics::PhysicsCache>,
    /// Which world is lighting the scene.
    ///
    /// A pointer and not the world itself, so that swapping a lighting setup is
    /// one assignment and the setup that was there is still in the file. `None`
    /// is a scene lit by nothing but its own lights, which is a real thing to
    /// want and not a missing value to paper over.
    active_world: Option<WorldId>,
    collections: Arena<CollectionId, Collection>,
    /// Objects with no parent, in user-visible order.
    roots: Vec<ObjectId>,
    pub selection: Selection,
    /// Bumped on every mutation. A cheap "has anything changed" check for
    /// callers that cannot use `Arc::ptr_eq` on a specific array.
    version: u64,
    /// The last identity handed out for each kind of datablock.
    ///
    /// Travels with the document, which is what makes undo and redo
    /// identity-preserving: undoing a creation restores the counter, so redoing
    /// it hands out the *same* id and a curve pointing at the object is still
    /// pointing at it. A counter living outside the snapshot would give the
    /// redone object a new identity and orphan its animation.
    uids: UidCounters,
    /// Which participant of a shared session this copy is; 0 outside one.
    /// See [`Document::set_uid_site`].
    site: u16,
    /// The last identity this participant handed out, in its own range.
    site_uids: UidCounters,
    /// Which object holds each identity. A shared session looks objects up
    /// by identity for every one a patch names, and a walk of the arena per
    /// lookup made a scene of fifty thousand parts take seconds a patch.
    /// Kept in step by the only places objects come and go:
    /// `insert_object` and `remove_object`.
    object_index: std::collections::HashMap<Uid, ObjectId>,
    /// The same for meshes: `add_mesh`, `restore_mesh`, the purge and a
    /// patch's new ones.
    mesh_index: std::collections::HashMap<Uid, MeshId>,
    /// The objects' names, for naming a new one.
    names: names::ObjectNames,
}

mod names;
pub use names::stem as name_stem;
mod sync;
pub use sync::{BlockKey, Changes, SITE_SHIFT};

/// A mesh datablock: its geometry and its identity.
///
/// The identity sits beside the data rather than in a table alongside the
/// arena, because a table has to be kept in step and this cannot drift.
#[derive(Clone, Debug)]
struct MeshEntry {
    uid: Uid,
    data: Arc<MeshData>,
    /// The material slots this mesh's faces index into.
    ///
    /// A face's `material_index` attribute is a slot number, not a document
    /// id, and this is the list it numbers. Two reasons it has to be that way
    /// round: a `MeshData` has to be transferable between documents, where an
    /// arena id means nothing; and `edit::join` already offsets each part's
    /// indices as it merges, which is only coherent against a per-mesh list.
    ///
    /// On the *mesh* rather than the object because a linked copy shares the
    /// mesh (§1.4), so it shares the slots — assigning a material to one copy
    /// assigns it to all of them, which is what an artist means by "the
    /// material of this chair". [`Object::material_overrides`] is how one copy
    /// differs.
    ///
    /// `None` in a slot is a slot nothing is assigned to, which is the state
    /// of every freshly added cube.
    slots: Vec<Option<MaterialId>>,
}

/// The last identity issued for each kind.
///
/// One counter per kind, so the numbers stay small and a person reading a scene
/// file can match a curve to its target by eye. [`DatablockKind`] is what keeps
/// object 1 and mesh 1 apart.
#[derive(Clone, Debug, Default, PartialEq)]
struct UidCounters {
    object: Uid,
    mesh: Uid,
    camera: Uid,
    image: Uid,
    light: Uid,
    world: Uid,
    material: Uid,
    action: Uid,
    armature: Uid,
}

impl UidCounters {
    fn of(&mut self, kind: DatablockKind) -> &mut Uid {
        match kind {
            DatablockKind::Object => &mut self.object,
            DatablockKind::Mesh => &mut self.mesh,
            DatablockKind::Camera => &mut self.camera,
            DatablockKind::Image => &mut self.image,
            DatablockKind::Material => &mut self.material,
            DatablockKind::Light => &mut self.light,
            DatablockKind::World => &mut self.world,
            DatablockKind::Action => &mut self.action,
            DatablockKind::Armature => &mut self.armature,
        }
    }

    /// Each counter the higher of the two.
    fn max_with(&mut self, other: &UidCounters) {
        self.object = self.object.max(other.object);
        self.mesh = self.mesh.max(other.mesh);
        self.camera = self.camera.max(other.camera);
        self.image = self.image.max(other.image);
        self.light = self.light.max(other.light);
        self.world = self.world.max(other.world);
        self.material = self.material.max(other.material);
        self.action = self.action.max(other.action);
        self.armature = self.armature.max(other.armature);
    }
}

/// What takes `frame` back. One scaled to nothing along an axis has no such
/// thing: its inverse is not made of finite numbers, and a document with one
/// in it cannot be saved. What hangs from it then simply rides on it.
fn undoing(frame: DAffine3) -> Option<DAffine3> {
    Some(frame.inverse()).filter(|m| m.is_finite())
}

impl Document {
    pub fn new() -> Self {
        Self::default()
    }

    /// A counter that increases on every mutation.
    ///
    /// **Monotonic, including across undo.** A caching consumer — the GPU mesh
    /// cache, an evaluation cache, an autosave timer — compares it against the
    /// version it last saw, so a version that can go *backwards* is worse than no
    /// version at all: restoring a snapshot and re-running an operator lands on
    /// the same number the cache already holds, and the cache concludes nothing
    /// changed while the document underneath it is different.
    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Replaces this document's contents with `other`, keeping the version
    /// moving forward.
    ///
    /// This is how undo puts a snapshot back. It is not `*self = other`, because
    /// that would carry the snapshot's older version along with it — see
    /// [`Document::version`].
    pub fn adopt(&mut self, other: Document) {
        // In a session the counters never go back. The identities handed out
        // since the snapshot have been sent to the others; handing one out
        // again names a different object with an identity a peer already
        // holds, and last writer wins would merge the two.
        let counters = (self.site != 0).then(|| (self.uids.clone(), self.site_uids.clone()));
        self.put_back(other);
        if let Some((uids, site_uids)) = counters {
            self.uids.max_with(&uids);
            self.site_uids.max_with(&site_uids);
        }
    }

    /// Puts back `was`, an earlier copy of this document, as if nothing had
    /// been done to it since: the identities handed out meanwhile are handed
    /// out again.
    ///
    /// For what was only tried here. In a shared session what was sent to the
    /// others has its identities for good: see [`Document::adopt`].
    pub fn put_back(&mut self, was: Document) {
        let next = self.version.max(was.version) + 1;
        // Which participant this copy is belongs to the session, not to the
        // content: an undo to a step from before the session started must not
        // end it here, nor one from during it put a copy that has left back in.
        let site = self.site;
        *self = was;
        self.version = next;
        if self.site != site {
            self.set_uid_site(site);
        }
    }

    #[inline]
    fn touch(&mut self) {
        self.version += 1;
    }

    /// For the drivers, which write only when a value changed and must not
    /// bump the version otherwise — the application re-runs them whenever the
    /// version moves, and a run that always moved it would never settle.
    pub(crate) fn touch_version(&mut self) {
        self.touch();
    }

    /// An object to write without counting as a change; see `touch_version`.
    pub(crate) fn object_untouched_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.names.changed(id);
        self.objects.get_mut(id).map(Arc::make_mut)
    }

    /// Approximate heap bytes this snapshot keeps alive that `after` does not:
    /// the document as it went on, or the next snapshot that was taken of it.
    ///
    /// Summed over an undo stack, each snapshot beside the next and the last
    /// beside the live document, it is what the stack costs: a mesh that was
    /// replaced is in every snapshot from when it was made, and counted by the
    /// last of them alone.
    ///
    /// By what stands at each id and with no table of what is held where, so
    /// it can be asked after every operator. Such a table of all the snapshots
    /// was made after each one before, and with a thousand steps back in a
    /// scene of a thousand objects it took a quarter of a second.
    pub fn bytes_beside(&self, after: &Document) -> usize {
        let mut total = std::mem::size_of::<Document>()
            + (self.objects.len() + self.meshes.len() + self.images.len())
                * std::mem::size_of::<usize>()
                * 8;
        for (id, entry) in self.meshes.iter() {
            let now = after.meshes.get(id).map(|entry| &entry.data);
            if !now.is_some_and(|now| Arc::ptr_eq(now, &entry.data)) {
                total += entry.data.bytes_beside(now.map(|now| &**now));
            }
        }
        for (id, image) in self.images.iter() {
            let now = after.images.get(id);
            if !now.is_some_and(|now| Arc::ptr_eq(now, image)) {
                total += image.bytes_beside(now.map(|now| &**now));
            }
        }
        for (id, object) in self.objects.iter() {
            let now = after.objects.get(id);
            if !now.is_some_and(|now| Arc::ptr_eq(now, object)) {
                total += std::mem::size_of::<Object>()
                    + object
                        .drawing
                        .as_deref()
                        .map_or(0, crate::drawing::Drawing::approx_bytes)
                    + object.features.capacity() * std::mem::size_of::<crate::feature::Feature>()
                    + object.sketch.capacity() * std::mem::size_of::<crate::sketch::Constraint>();
            }
        }
        total
    }

    // --- objects ------------------------------------------------------------

    /// Adds an object, numbered (`.001`) if another object has its name.
    ///
    /// As Blender does: a name is how a person and a script find an object,
    /// and two of the same is one neither can find — a script that added two
    /// cubes could not join them, because it could not say which was which.
    pub fn add_object(&mut self, mut object: Object) -> ObjectId {
        object.name = self.names.free(&self.objects, &object.name);
        let uid = self.issue(DatablockKind::Object);
        self.insert_object(object, uid)
    }

    /// `name`, or the first `name.NNN` no object has. A name that already ends
    /// in a number counts on from its stem, so a copy of `Cube.001` is
    /// `Cube.002` rather than `Cube.001.001`.
    pub fn unique_object_name(&self, name: &str) -> String {
        if name.is_empty() || !self.objects.iter().any(|(_, o)| o.name == name) {
            return name.to_string();
        }
        let stem = names::stem(name);
        let existing: std::collections::HashSet<&str> =
            self.objects.iter().map(|(_, o)| o.name.as_str()).collect();
        (1..)
            .map(|i| format!("{stem}.{i:03}"))
            .find(|n| !existing.contains(n.as_str()))
            .expect("names run out after integers")
    }

    /// Adds an object with an identity it already had.
    ///
    /// For a loader restoring a scene, and for nothing else: ordinary creation
    /// goes through [`Document::add_object`], which is what stops a duplicate
    /// silently inheriting the original's identity. The counter is advanced
    /// past `uid` so that the next new object cannot collide with anything the
    /// file already used — including ids the file skipped, which is the case a
    /// naive "count what we loaded" would get wrong.
    ///
    /// `Uid::NONE` issues a fresh identity instead of storing it. That is what
    /// a hand-edited or truncated file can present, and storing it would put a
    /// datablock with no identity into the document — which every lookup would
    /// then have to guard against, forever, for one bad file. Refusing it here
    /// means **no datablock in a document holds `Uid::NONE`**, and that is an
    /// invariant rather than a hope.
    pub fn restore_object(&mut self, object: Object, uid: Uid) -> ObjectId {
        if uid.is_none() {
            return self.add_object(object);
        }
        self.uids.object = self.uids.object.max(uid);
        self.insert_object(object, uid)
    }

    fn insert_object(&mut self, mut object: Object, uid: Uid) -> ObjectId {
        object.uid = uid;
        let has_parent = object.parent.is_some();
        let id = self.objects.insert(Arc::new(object));
        self.object_index.insert(uid, id);
        self.names.changed(id);
        if !has_parent {
            self.roots.push(id);
        }
        self.touch();
        id
    }

    /// The next identity for a kind of datablock.
    fn issue(&mut self, kind: DatablockKind) -> Uid {
        if self.site != 0 {
            // In a shared session each participant numbers in its own range,
            // so two people adding a cube at once make two cubes.
            let base = Uid::from_raw(u64::from(self.site) << SITE_SHIFT);
            let counter = self.site_uids.of(kind);
            *counter = (*counter).max(base).next();
            return *counter;
        }
        let counter = self.uids.of(kind);
        *counter = counter.next();
        *counter
    }

    /// The last identity this copy has handed out for a kind of datablock: to
    /// ask [`Document::made_after`] later which ones it has made since.
    pub fn last_uid(&self, kind: DatablockKind) -> Uid {
        if self.site == 0 {
            return *self.uids.clone().of(kind);
        }
        let base = Uid::from_raw(u64::from(self.site) << SITE_SHIFT);
        (*self.site_uids.clone().of(kind)).max(base)
    }

    /// Whether `uid` was handed out after `last`, and by this copy: in a
    /// shared session another participant's are higher or lower by whose they
    /// are, and not by when.
    pub fn made_after(&self, last: Uid, uid: Uid) -> bool {
        let own = self.site == 0 || uid.raw() >> SITE_SHIFT == u64::from(self.site);
        own && uid > last
    }

    /// This object's identity, for a property path.
    pub fn object_uid(&self, id: ObjectId) -> Option<Uid> {
        self.objects.get(id).map(|o| o.uid)
    }

    /// The object with this identity, if it is still here.
    ///
    /// A linear scan. The alternative is a map to keep in step, and the callers
    /// are a curve resolving once per frame and a file loader resolving once
    /// per link — at the scale of a scene's object count that is nothing, and
    /// it becomes a map the moment a measurement says so.
    /// `Uid::NONE` finds nothing, and needs no special case to do so: no
    /// datablock in a document holds it — see [`Document::restore_object`] —
    /// so the scan simply matches nothing. A guard here would be a branch
    /// nothing can take, which is worse than none: a reader would take it for
    /// evidence that the invariant is not relied on.
    pub fn object_by_uid(&self, uid: Uid) -> Option<ObjectId> {
        let id = *self.object_index.get(&uid)?;
        if self.objects.get(id).is_some_and(|o| o.uid == uid) {
            return Some(id);
        }
        // An index out of step is a bug in its upkeep; answered right anyway.
        debug_assert!(false, "the object index is out of step for {uid:?}");
        self.objects
            .iter()
            .find(|(_, o)| o.uid == uid)
            .map(|(id, _)| id)
    }

    /// This mesh datablock's identity.
    pub fn mesh_uid(&self, id: MeshId) -> Option<Uid> {
        self.meshes.get(id).map(|m| m.uid)
    }

    /// The mesh datablock with this identity, if it is still here.
    pub fn mesh_by_uid(&self, uid: Uid) -> Option<MeshId> {
        let id = *self.mesh_index.get(&uid)?;
        if self.meshes.get(id).is_some_and(|m| m.uid == uid) {
            return Some(id);
        }
        debug_assert!(false, "the mesh index is out of step for {uid:?}");
        self.meshes
            .iter()
            .find(|(_, m)| m.uid == uid)
            .map(|(id, _)| id)
    }

    pub fn object(&self, id: ObjectId) -> Option<&Object> {
        self.objects.get(id).map(Arc::as_ref)
    }

    /// Mutable access, bumping the version.
    ///
    /// Deliberately not an `IndexMut`: every write should be visible as a write.
    pub fn object_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        let found = self.objects.get_mut(id).is_some();
        if found {
            self.version += 1;
            // What is written may be the name.
            self.names.changed(id);
        }
        self.objects.get_mut(id).map(Arc::make_mut)
    }

    pub fn objects(&self) -> impl Iterator<Item = (ObjectId, &Object)> {
        self.objects.iter().map(|(id, o)| (id, o.as_ref()))
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    #[inline]
    pub fn roots(&self) -> &[ObjectId] {
        &self.roots
    }

    /// The materials that something is made of: that a mesh has in a slot, or
    /// an object instead of its mesh's.
    pub fn materials_in_use(&self) -> std::collections::HashSet<MaterialId> {
        let slots = self.meshes.values().flat_map(|entry| entry.slots.iter());
        let own = self.objects.values();
        let own = own.flat_map(|o| o.material_overrides.iter().chain(&o.looks.slots));
        slots.chain(own).flatten().copied().collect()
    }

    /// Puts `with` wherever `material` is — what a mesh or an object is made
    /// of, and how one looks — or, with `None`, leaves nothing there. Returns
    /// how many places that was.
    pub fn replace_material(&mut self, material: MaterialId, with: Option<MaterialId>) -> usize {
        let mut places = 0;
        let mut put = |slots: &mut Vec<Option<MaterialId>>| {
            for slot in slots.iter_mut().filter(|s| **s == Some(material)) {
                *slot = with;
                places += 1;
            }
        };
        let meshes: Vec<MeshId> = self.meshes.ids().collect();
        for mesh in meshes {
            let holds = |e: &MeshEntry| e.slots.contains(&Some(material));
            if self.meshes.get(mesh).is_some_and(holds) {
                put(&mut self.meshes.get_mut(mesh).expect("there").slots);
            }
        }
        let holds = |o: &Object| {
            o.material_overrides.contains(&Some(material))
                || o.looks.slots.contains(&Some(material))
        };
        let objects: Vec<ObjectId> = self
            .objects()
            .filter(|(_, o)| holds(o))
            .map(|(id, _)| id)
            .collect();
        for id in objects {
            if let Some(o) = self.object_mut(id) {
                put(&mut o.material_overrides);
                put(&mut o.looks.slots);
            }
        }
        self.touch();
        places
    }

    /// Takes a material out of the document, and out of every slot that has
    /// it. Returns whether it was there.
    pub fn remove_material(&mut self, material: MaterialId) -> bool {
        self.replace_material(material, None);
        let gone = self.materials.remove(material).is_some();
        if gone {
            self.touch();
        }
        gone
    }

    /// The images that a material, a world or a light shows.
    pub fn images_in_use(&self) -> std::collections::HashSet<ImageId> {
        let skies = self.worlds.values().filter_map(|w| w.image());
        let skies = skies.chain(self.lights.values().filter_map(|l| l.picture));
        let shown = self.materials.values().flat_map(|m| m.images());
        shown.chain(skies).collect()
    }

    /// Removes what nothing uses: meshes no object shows, materials no slot
    /// holds, and images no material or world reaches. Blender's Purge.
    ///
    /// In that order, because each frees the next: a mesh's slots may be the
    /// last place a material was used, and a material the last thing that
    /// reached an image. Returns how many of each went.
    pub fn purge_unused(&mut self) -> Purged {
        let mut purged = Purged::default();
        let shown: std::collections::HashSet<MeshId> =
            self.objects.values().filter_map(|o| o.mesh()).collect();
        let meshes: Vec<MeshId> = self.meshes.ids().filter(|m| !shown.contains(m)).collect();
        for mesh in meshes {
            if let Some(entry) = self.meshes.remove(mesh) {
                if self.mesh_index.get(&entry.uid) == Some(&mesh) {
                    self.mesh_index.remove(&entry.uid);
                }
            }
            purged.meshes += 1;
        }

        let held = self.materials_in_use();
        let materials: Vec<MaterialId> =
            self.materials.ids().filter(|m| !held.contains(m)).collect();
        for material in materials {
            self.materials.remove(material);
            purged.materials += 1;
        }

        purged.images = self.purge_images();
        if purged != Purged::default() {
            self.touch();
        }
        purged
    }

    /// Removes the images no material or world reaches, and returns how many.
    pub fn purge_images(&mut self) -> usize {
        let reached = self.images_in_use();
        let images: Vec<ImageId> = self.images.ids().filter(|i| !reached.contains(i)).collect();
        for image in &images {
            self.images.remove(*image);
        }
        if !images.is_empty() {
            self.touch();
        }
        images.len()
    }

    /// What an object is made of, kilograms per cubic metre: its first
    /// material that says, or the scene's density.
    pub fn density_of(&self, id: ObjectId) -> f64 {
        (0..self.own_slot_span(id))
            .filter_map(|slot| self.material(self.made_of(id, slot)?)?.density)
            .next()
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(self.design.density)
    }

    /// Whether `id` is an object that is a camera.
    pub fn is_camera(&self, id: ObjectId) -> bool {
        self.object(id)
            .is_some_and(|o| matches!(o.data, ObjectData::Camera(_)))
    }

    /// The marker frame and camera that win at `frame`: the last bound marker
    /// at or before it, or — before the first — the first, as Blender has it.
    fn marker_camera_entry(&self, frame: f64) -> Option<(i32, ObjectId)> {
        // A frame a hair short of a whole one is that one: playback lands
        // between frames, and 11.9999 is frame 12 to the eye.
        let at = (frame + 1e-6).floor();
        let bound = || {
            self.markers.iter().filter_map(|m| {
                m.camera
                    .filter(|c| self.is_camera(*c))
                    .map(|c| (m.frame, c))
            })
        };
        bound()
            .filter(|(f, _)| (*f as f64) <= at)
            .max_by_key(|(f, _)| *f)
            .or_else(|| bound().min_by_key(|(f, _)| *f))
    }

    /// The frame of the marker whose camera binding currently wins at `frame`.
    pub fn marker_camera_frame(&self, frame: f64) -> Option<i32> {
        self.marker_camera_entry(frame).map(|(f, _)| f)
    }

    /// The camera the markers cut to at `frame`: the last marker at or
    /// before it that has a camera, or — before the first — the first, as
    /// Blender has it. `None` when no marker has a camera.
    pub fn marker_camera(&self, frame: f64) -> Option<ObjectId> {
        self.marker_camera_entry(frame).map(|(_, c)| c)
    }

    /// The camera the scene is seen through at `frame`: a marker's, else
    /// the scene camera. `None` when neither is set, and the caller picks.
    pub fn camera_at(&self, frame: f64) -> Option<ObjectId> {
        self.marker_camera(frame)
            .or(self.scene_camera.filter(|c| self.is_camera(*c)))
    }

    /// Puts a marker in frame order, replacing one on the same frame.
    pub fn set_marker(&mut self, marker: crate::animation::Marker) {
        match self
            .markers
            .binary_search_by_key(&marker.frame, |m| m.frame)
        {
            Ok(i) => self.markers[i] = marker,
            Err(i) => self.markers.insert(i, marker),
        }
        self.touch();
    }

    /// Removes many objects, each as [`Document::remove_object`] does: what
    /// hung from them hangs from the nearest object above that stays, where
    /// it was. One pass over the scene rather than one for each.
    pub fn remove_objects(&mut self, ids: &[ObjectId]) {
        let going: std::collections::HashSet<ObjectId> = ids
            .iter()
            .copied()
            .filter(|id| self.objects.get(*id).is_some())
            .collect();
        if going.is_empty() {
            return;
        }
        // Read while everything is still there; see `remove_object`.
        let orphans: Vec<(ObjectId, DAffine3, Option<ObjectId>)> = self
            .objects
            .iter()
            .filter(|(id, _)| !going.contains(id))
            .filter_map(|(id, o)| {
                let mut above = o.parent.filter(|p| going.contains(p))?;
                // Bounded, so a parent loop in a file cannot hang this.
                let mut left = self.objects.len();
                let stays = loop {
                    match self.objects.get(above).and_then(|o| o.parent) {
                        Some(p) if going.contains(&p) && left > 0 => {
                            above = p;
                            left -= 1;
                        }
                        Some(p) if going.contains(&p) => break None,
                        other => break other,
                    }
                };
                Some((id, self.above(id), stays))
            })
            .collect();
        for (child, above, stays) in orphans {
            let inverse = stays.map(|p| undoing(self.world_transform(p)));
            let Some(c) = self.objects.get_mut(child).map(Arc::make_mut) else {
                continue;
            };
            c.parent = stays;
            c.parent_bone = None;
            match inverse {
                Some(inverse) => {
                    c.parent_inverse = inverse.map_or(DAffine3::IDENTITY, |i| i * above);
                }
                None => {
                    c.parent_inverse = DAffine3::IDENTITY;
                    c.transform = DTransform::from_affine(above * c.transform.to_affine());
                    self.roots.push(child);
                }
            }
        }
        for id in &going {
            if let Some(removed) = self.objects.remove(*id) {
                if self.object_index.get(&removed.uid) == Some(id) {
                    self.object_index.remove(&removed.uid);
                }
                self.names.changed(*id);
            }
        }
        self.roots.retain(|r| !going.contains(r));
        self.selection.objects.retain(|o| !going.contains(o));
        if self.selection.active.is_some_and(|a| going.contains(&a)) {
            self.selection.active = self.selection.objects.last().copied();
        }
        if self.scene_camera.is_some_and(|c| going.contains(&c)) {
            self.scene_camera = None;
        }
        for marker in &mut self.markers {
            if marker.camera.is_some_and(|c| going.contains(&c)) {
                marker.camera = None;
            }
        }
        for (_, c) in self.collections.iter_mut() {
            c.objects.retain(|o| !going.contains(o));
        }
        self.touch();
    }

    /// Removes an object and reparents its children to its own parent.
    ///
    /// Silently orphaning children would leave the hierarchy referring to a dead
    /// id; deleting them recursively is a different operation and should be the
    /// caller's explicit choice.
    pub fn remove_object(&mut self, id: ObjectId) -> Option<Object> {
        self.objects.get(id)?;
        // What each child hangs from now — the parent's world frame, its
        // bone's, and the inverse kept from parenting — read while the parent
        // is still there. Handed to the grandparent as it is, the child's own
        // transform would be read against a different frame and the child
        // would jump.
        let children: Vec<(ObjectId, DAffine3)> = self
            .objects
            .iter()
            .filter(|(_, o)| o.parent == Some(id))
            .map(|(cid, _)| cid)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|cid| (cid, self.above(cid)))
            .collect();
        let removed = self.objects.remove(id)?;
        if self.object_index.get(&removed.uid) == Some(&id) {
            self.object_index.remove(&removed.uid);
        }
        self.names.changed(id);
        let grandparent_inverse = removed.parent.map(|g| undoing(self.world_transform(g)));
        for (child, above) in children {
            if let Some(c) = self.objects.get_mut(child).map(Arc::make_mut) {
                c.parent = removed.parent;
                c.parent_bone = None;
                match grandparent_inverse {
                    // The same frame, kept as the inverse against the new one.
                    Some(inverse) => {
                        c.parent_inverse = inverse.map_or(DAffine3::IDENTITY, |i| i * above);
                    }
                    // A root's transform is its world: the frame goes into it.
                    None => {
                        c.parent_inverse = DAffine3::IDENTITY;
                        c.transform = DTransform::from_affine(above * c.transform.to_affine());
                    }
                }
            }
            if removed.parent.is_none() {
                self.roots.push(child);
            }
        }
        self.roots.retain(|r| *r != id);
        self.selection.remove(id);
        // References by slot: a slot is reused by the next object added, and
        // a release build does not check generations, so a stale one would
        // silently name whatever camera came next.
        if self.scene_camera == Some(id) {
            self.scene_camera = None;
        }
        for marker in &mut self.markers {
            if marker.camera == Some(id) {
                marker.camera = None;
            }
        }
        for (_, c) in self.collections.iter_mut() {
            c.objects.retain(|o| *o != id);
        }
        self.touch();
        Some(Arc::unwrap_or_clone(removed))
    }

    /// Reparents, keeping the object's world transform.
    ///
    /// Refuses to create a cycle. A cycle here is not a cosmetic problem: every
    /// world-transform walk would recurse forever.
    pub fn set_parent(
        &mut self,
        id: ObjectId,
        parent: Option<ObjectId>,
    ) -> Result<(), ReparentError> {
        if self.objects.get(id).is_none() {
            return Err(ReparentError::NoSuchObject);
        }
        if let Some(p) = parent {
            if self.objects.get(p).is_none() {
                return Err(ReparentError::NoSuchParent);
            }
            if p == id || self.is_ancestor(id, p) {
                return Err(ReparentError::WouldCycle);
            }
        }

        let was_root = self.objects[id].parent.is_none();
        let old_above = if was_root {
            DAffine3::IDENTITY
        } else {
            self.above(id)
        };
        let parent_inverse = match parent {
            Some(p) => undoing(self.world_transform(p))
                .map(|inv| if was_root { inv } else { inv * old_above })
                .unwrap_or(DAffine3::IDENTITY),
            None => DAffine3::IDENTITY,
        };
        {
            let o = Arc::make_mut(&mut self.objects[id]);
            o.parent = parent;
            o.parent_inverse = parent_inverse;
            o.parent_bone = None;
            if parent.is_none() && !was_root {
                let world_affine = old_above * o.transform.to_affine();
                if world_affine.is_finite() {
                    o.transform = DTransform::from_affine(world_affine);
                }
            }
        }
        match (was_root, parent.is_none()) {
            (true, false) => self.roots.retain(|r| *r != id),
            (false, true) => self.roots.push(id),
            _ => {}
        }
        self.touch();
        Ok(())
    }

    /// Hangs `id` from `parent`, its own transform left as it is and read from
    /// the parent's origin from now on: what an operator that has just made a
    /// part, or is about to place it, wants. [`Document::set_parent`] keeps it
    /// where it stands instead.
    ///
    /// Written straight into the object, a parent left it among the
    /// [`Document::roots`] too, and the outliner showed it twice.
    pub fn hang_from(&mut self, id: ObjectId, parent: ObjectId) -> Result<(), ReparentError> {
        self.set_parent(id, Some(parent))?;
        if let Some(o) = self.object_mut(id) {
            o.parent_inverse = DAffine3::IDENTITY;
        }
        Ok(())
    }

    /// Parents `id` to bone `bone` of the armature object `armature`, where it
    /// stands: from now on it moves as the bone does. Blender's Ctrl+P ▸
    /// Bone.
    pub fn set_parent_bone(
        &mut self,
        id: ObjectId,
        armature: ObjectId,
        bone: &str,
    ) -> Result<(), ReparentError> {
        if self.bone_frame(armature, bone).is_none() {
            return Err(ReparentError::NoSuchParent);
        }
        self.set_parent(id, Some(armature))?;
        let frame =
            self.world_transform(armature) * self.bone_frame(armature, bone).expect("checked");
        let o = Arc::make_mut(&mut self.objects[id]);
        o.parent_inverse = undoing(frame).unwrap_or(DAffine3::IDENTITY);
        o.parent_bone = Some(bone.to_string());
        self.touch();
        Ok(())
    }

    /// Bone `bone` of the armature object `armature` as it is posed now, in
    /// the armature's space — IK and constraints included.
    pub fn bone_frame(&self, armature: ObjectId, bone: &str) -> Option<DAffine3> {
        let (_, a) = self.armature_of(armature)?;
        let index = a.bone_index(bone)?;
        let pose = &self.object(armature)?.pose;
        crate::armature::posed(a, pose).get(index).copied()
    }

    /// What `id`'s own transform is relative to: its parent's world frame —
    /// the bone's, for one parented to a bone — times the inverse kept from
    /// the moment of parenting. `world_transform(id)` is this times the
    /// object's transform.
    pub fn above(&self, id: ObjectId) -> DAffine3 {
        let Some(o) = self.objects.get(id) else {
            return DAffine3::IDENTITY;
        };
        match o.parent {
            Some(p) => {
                let mut frame = self.world_transform(p);
                if let Some(bone) = o.parent_bone.as_deref().and_then(|b| self.bone_frame(p, b)) {
                    frame *= bone;
                }
                frame * o.parent_inverse
            }
            None => DAffine3::IDENTITY,
        }
    }

    /// Whether `ancestor` is somewhere above `id` in the hierarchy.
    pub fn is_ancestor(&self, ancestor: ObjectId, id: ObjectId) -> bool {
        let mut current = self.objects.get(id).and_then(|o| o.parent);
        // Bounded by the object count: a malformed document with a pre-existing
        // cycle must not hang the application.
        for _ in 0..=self.objects.slot_count() {
            match current {
                Some(c) if c == ancestor => return true,
                Some(c) => current = self.objects.get(c).and_then(|o| o.parent),
                None => return false,
            }
        }
        false
    }

    /// World matrix, walking the parent chain.
    ///
    /// `parent_world * parent_inverse * local`, so an object stays put when it is
    /// parented and follows the parent thereafter.
    ///
    /// Iterative, not recursive. The recursive form is shorter and overflows the
    /// stack on a deep chain — and a deep chain is not exotic: a rig, a spine, a
    /// length of chain links. A few thousand deep is enough, and the failure is a
    /// hard crash rather than anything a user could act on.
    ///
    /// The walk up is bounded by the arena's slot count, so a document that
    /// already contains a parent cycle returns a wrong answer rather than
    /// hanging. `set_parent` refuses to create one; a corrupt file is the case
    /// this covers.
    pub fn world_transform(&self, id: ObjectId) -> DAffine3 {
        let mut chain: Vec<ObjectId> = Vec::new();
        let mut current = Some(id);
        for _ in 0..=self.objects.slot_count() {
            let Some(next) = current else { break };
            if self.objects.get(next).is_none() {
                break;
            }
            chain.push(next);
            current = self.objects[next].parent;
        }

        // Multiplied from the root down, which is the order the recursive form
        // effectively unwound in.
        let mut world = DAffine3::IDENTITY;
        for id in chain.iter().rev() {
            let object = &self.objects[*id];
            let local = object.transform.to_affine();
            world = match object.parent {
                Some(parent) => {
                    // `world` is the parent's here: the chain runs root down.
                    let bone = object
                        .parent_bone
                        .as_deref()
                        .and_then(|b| self.bone_frame(parent, b))
                        .unwrap_or(DAffine3::IDENTITY);
                    world * bone * object.parent_inverse * local
                }
                None => local,
            };
        }
        world
    }

    /// World-space position in millimetres and XYZ Euler rotation in degrees.
    ///
    /// Kreate stores scene coordinates in metres; multiplying by `1000.0`
    /// gives the millimetres expected by KOrchestra `layer:mech`, `get_scene`,
    /// and `kreatec inspect --json`.
    pub fn object_world_pose_mm_deg(&self, id: ObjectId) -> Option<([f64; 3], [f64; 3])> {
        let obj = self.object(id)?;
        let world = self.world_transform(id);
        let trans = world.translation;
        let rot = glam::DMat4::from(world).to_scale_rotation_translation().1;
        let rot = if rot.is_finite() && rot.length_squared() > 1e-12 {
            rot.normalize()
        } else {
            obj.transform.rotation
        };
        let euler = crate::animation::to_euler(rot);
        let pos_mm = [trans.x * 1000.0, trans.y * 1000.0, trans.z * 1000.0];
        let rot_deg = [
            euler.x.to_degrees(),
            euler.y.to_degrees(),
            euler.z.to_degrees(),
        ];
        Some((pos_mm, rot_deg))
    }

    /// Slash-delimited hierarchy path from the root down to `id` (e.g. `"AssyCell/Stopper01"`).
    pub fn object_hierarchy_path(&self, id: ObjectId) -> Option<String> {
        self.object(id)?;
        let mut names = Vec::new();
        let mut current = Some(id);
        for _ in 0..=self.objects.slot_count() {
            let Some(next) = current else { break };
            let Some(obj) = self.object(next) else { break };
            names.push(obj.name.as_str());
            current = obj.parent;
        }
        names.reverse();
        Some(names.join("/"))
    }

    /// Depth-first traversal from the roots, parents before children.
    ///
    /// The children are indexed in one pass first. Searching every object for
    /// the children of each node instead is the obvious way to write this and is
    /// quadratic: at a hundred thousand objects it is ten billion comparisons,
    /// and the outliner asks for this whenever the scene changes. The cost is
    /// invisible at twenty objects, which is why it needs saying rather than
    /// measuring.
    pub fn hierarchy(&self) -> Vec<(ObjectId, usize)> {
        use kreate_mesh::arena::ArenaIndex as _;

        let slots = self.objects.slot_count();
        // Flat CSR rather than a `Vec` per parent: one allocation instead of one
        // per object, and the counting pass is the same walk either way.
        let mut counts = vec![0u32; slots + 1];
        for (_, object) in self.objects.iter() {
            if let Some(parent) = object.parent {
                counts[parent.index() as usize + 1] += 1;
            }
        }
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        let offsets = counts.clone();
        let mut cursor = counts;
        let mut children = vec![None; offsets[slots] as usize];
        for (id, object) in self.objects.iter() {
            if let Some(parent) = object.parent {
                let slot = &mut cursor[parent.index() as usize];
                children[*slot as usize] = Some(id);
                *slot += 1;
            }
        }
        let children_of = |parent: ObjectId| -> &[Option<ObjectId>] {
            let i = parent.index() as usize;
            &children[offsets[i] as usize..offsets[i + 1] as usize]
        };

        let mut out = Vec::with_capacity(self.objects.len());
        let mut stack: Vec<(ObjectId, usize)> =
            self.roots.iter().rev().map(|id| (*id, 0)).collect();
        while let Some((id, depth)) = stack.pop() {
            if self.objects.get(id).is_none() {
                continue;
            }
            out.push((id, depth));
            // Reversed onto the stack so they come back off in arena order,
            // which is what makes the outliner's row order reproducible.
            for child in children_of(id).iter().rev().flatten() {
                stack.push((*child, depth + 1));
            }
            // A pre-existing cycle would otherwise loop forever here.
            if out.len() > slots {
                break;
            }
        }
        out
    }

    // --- datablocks ---------------------------------------------------------

    pub fn add_mesh(&mut self, mesh: MeshData) -> MeshId {
        let uid = self.issue(DatablockKind::Mesh);
        self.touch();
        let id = self.meshes.insert(MeshEntry {
            uid,
            data: Arc::new(mesh),
            // A mesh arrives with no material slots. A freshly added cube has
            // no materials, which is a state and not an omission.
            slots: Vec::new(),
        });
        self.mesh_index.insert(uid, id);
        id
    }

    /// Adds a mesh with an identity it already had. See
    /// [`Document::restore_object`], including what `Uid::NONE` does.
    pub fn restore_mesh(&mut self, mesh: MeshData, uid: Uid) -> MeshId {
        if uid.is_none() {
            return self.add_mesh(mesh);
        }
        self.uids.mesh = self.uids.mesh.max(uid);
        self.touch();
        let id = self.meshes.insert(MeshEntry {
            uid,
            data: Arc::new(mesh),
            // A mesh arrives with no material slots. A freshly added cube has
            // no materials, which is a state and not an omission.
            slots: Vec::new(),
        });
        self.mesh_index.insert(uid, id);
        id
    }

    pub fn mesh(&self, id: MeshId) -> Option<&MeshData> {
        self.meshes.get(id).map(|m| m.data.as_ref())
    }

    /// Copy-on-write access to a mesh.
    ///
    /// Clones the `MeshData` only if it is shared with a snapshot — and even then
    /// the clone is a set of refcount bumps, because `MeshData`'s own arrays are
    /// individually `Arc`ed.
    pub fn mesh_mut(&mut self, id: MeshId) -> Option<&mut MeshData> {
        self.version += 1;
        self.meshes.get_mut(id).map(|m| Arc::make_mut(&mut m.data))
    }

    /// The mesh datablock as a shared handle.
    ///
    /// A consumer that keeps a clone of this can tell whether the mesh changed
    /// with `Arc::ptr_eq` — free, and exact, with no invalidation discipline to
    /// forget. Holding the clone is what makes it work: `Arc::make_mut` only
    /// copies when the handle is shared, so a cache that does *not* hold one
    /// would watch the document mutate in place behind an unchanged pointer.
    pub fn mesh_arc(&self, id: MeshId) -> Option<&Arc<MeshData>> {
        self.meshes.get(id).map(|m| &m.data)
    }

    /// Every mesh datablock, in arena slot order.
    ///
    /// Deterministic, which is what lets the debug-build validation hook name
    /// the same datablock on every run.
    pub fn meshes(&self) -> impl Iterator<Item = (MeshId, &MeshData)> + '_ {
        self.meshes.iter().map(|(id, m)| (id, m.data.as_ref()))
    }

    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// How many objects reference this mesh.
    ///
    /// Greater than one means a linked duplicate: editing the mesh changes every
    /// user, and the UI must say so before the user is surprised by it.
    pub fn mesh_users(&self, id: MeshId) -> usize {
        self.objects
            .values()
            .filter(|o| o.mesh() == Some(id))
            .count()
    }

    /// How many objects reference each mesh, by mesh slot.
    ///
    /// One pass for the whole scene. Asking [`Document::mesh_users`] per row is
    /// quadratic, and the outliner is exactly the caller that wants it for every
    /// object at once — which is how a scene of a hundred thousand objects turns
    /// a panel into ten billion comparisons.
    pub fn mesh_user_counts(&self) -> Vec<u32> {
        use kreate_mesh::arena::ArenaIndex as _;

        let mut counts = vec![0u32; self.meshes.slot_count()];
        for object in self.objects.values() {
            if let Some(mesh) = object.mesh() {
                if let Some(slot) = counts.get_mut(mesh.index() as usize) {
                    *slot += 1;
                }
            }
        }
        counts
    }

    /// The live handle for an object slot, if that slot is occupied.
    ///
    /// How an index that came from outside — an outliner row, a GPU id buffer, a
    /// script — becomes a handle, in constant time. Scanning for a matching
    /// index is what the outliner used to do, once per key, which made resolving
    /// a large selection quadratic.
    ///
    /// A slot that has been *reused* resolves to whatever occupies it now: the
    /// index carries no generation, so that is the best available answer and the
    /// window between a delete and a click is a frame. A slot that is simply
    /// empty resolves to nothing.
    pub fn object_at_slot(&self, index: u32) -> Option<ObjectId> {
        self.objects.handle_at(index)
    }

    // --- armatures ----------------------------------------------------------

    pub fn add_armature(&mut self, armature: crate::armature::Armature) -> ArmatureId {
        let uid = self.issue(DatablockKind::Armature);
        self.touch();
        self.armatures
            .insert(Arc::new(crate::armature::Armature { uid, ..armature }))
    }

    /// Adds an armature with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_armature(
        &mut self,
        armature: crate::armature::Armature,
        uid: Uid,
    ) -> ArmatureId {
        if uid.is_none() {
            return self.add_armature(armature);
        }
        self.uids.armature = self.uids.armature.max(uid);
        self.touch();
        self.armatures
            .insert(Arc::new(crate::armature::Armature { uid, ..armature }))
    }

    pub fn armature(&self, id: ArmatureId) -> Option<&crate::armature::Armature> {
        self.armatures.get(id).map(|a| a.as_ref())
    }

    /// Copy-on-write access to an armature.
    pub fn armature_mut(&mut self, id: ArmatureId) -> Option<&mut crate::armature::Armature> {
        self.touch();
        self.armatures.get_mut(id).map(Arc::make_mut)
    }

    /// Every armature datablock, in arena slot order.
    pub fn armatures(&self) -> impl Iterator<Item = (ArmatureId, &crate::armature::Armature)> {
        self.armatures.iter().map(|(id, a)| (id, a.as_ref()))
    }

    pub fn armature_uid(&self, id: ArmatureId) -> Option<Uid> {
        self.armatures.get(id).map(|a| a.uid)
    }

    /// The armature an object is, if it is one.
    pub fn armature_of(
        &self,
        object: ObjectId,
    ) -> Option<(ArmatureId, &crate::armature::Armature)> {
        match self.object(object)?.data {
            ObjectData::Armature(id) => Some((id, self.armature(id)?)),
            _ => None,
        }
    }

    /// Renames a shape key everywhere it is named: its layer on the mesh, the
    /// key of every object that shows that mesh, the curves of those objects'
    /// actions, and the drivers that turn it or read it.
    ///
    /// The layer is the mesh's, so an object sharing it whose key kept the old
    /// name would lose the shape. Returns false, changing nothing, if `object`
    /// has no such key, or the new name is taken on the mesh or by any object
    /// that shares it.
    pub fn rename_shape_key(&mut self, object: ObjectId, old: &str, new: &str) -> bool {
        if old == new || new.trim().is_empty() {
            return false;
        }
        let Some(o) = self.object(object) else {
            return false;
        };
        let Some(mesh) = o.mesh() else {
            return false;
        };
        if !o.shape_keys.iter().any(|k| k.name == old) {
            return false;
        }
        let holders: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|(_, o)| o.mesh() == Some(mesh))
            .map(|(id, _)| id)
            .collect();
        let taken = holders
            .iter()
            .any(|id| self.objects[*id].shape_keys.iter().any(|k| k.name == new))
            || self
                .mesh(mesh)
                .is_some_and(|m| m.attributes().contains(&crate::shape::layer(new)));
        if taken {
            return false;
        }
        // The layer, and the mark beside it while edit mode has the key.
        for name in [crate::shape::layer, crate::shape::basis_mark] {
            let (from, to) = (name(old), name(new));
            if self
                .mesh(mesh)
                .is_some_and(|m| m.attributes().contains(&from))
            {
                if let Some(m) = self.mesh_mut(mesh) {
                    if let Some(layer) = m.attributes_mut().remove(&from) {
                        m.attributes_mut().insert(&to, layer.domain, layer.data);
                    }
                }
            }
        }
        // A driver's name for the key, and a curve's.
        let (old_driven, new_driven) = (format!("shape:{old}"), format!("shape:{new}"));
        let (old_path, new_path) = (
            crate::animation::shape_path(old),
            crate::animation::shape_path(new),
        );
        let mut actions: Vec<ActionId> = Vec::new();
        let mut uids: Vec<Uid> = Vec::new();
        for id in &holders {
            let o = Arc::make_mut(&mut self.objects[*id]);
            uids.push(o.uid);
            for k in o.shape_keys.iter_mut().filter(|k| k.name == old) {
                k.name = new.to_string();
            }
            for held in [&mut o.active_shape, &mut o.editing_shape] {
                if held.as_deref() == Some(old) {
                    *held = Some(new.to_string());
                }
            }
            for d in &mut o.drivers {
                if *d.property == *old_driven {
                    d.property = new_driven.as_str().into();
                }
            }
            // Its action, and those its strips play, as for a bone.
            for action in o.action.into_iter().chain(o.nla.iter().map(|s| s.action)) {
                if !actions.contains(&action) {
                    actions.push(action);
                }
            }
        }
        for action in actions {
            let named = |a: &crate::animation::Action| {
                a.curves.iter().any(|c| *c.path.property == *old_path)
            };
            if !self.action(action).is_some_and(named) {
                continue;
            }
            if let Some(action) = self.action_mut(action) {
                for curve in &mut action.curves {
                    if *curve.path.property == *old_path {
                        curve.path.property = new_path.as_str().into();
                    }
                }
            }
        }
        // Anyone's driver may read the key.
        self.rename_in_drivers(&uids, |property| {
            (*property == *old_driven).then(|| new_driven.clone())
        });
        self.touch();
        true
    }

    /// Has every driver that reads one of the objects `of` by an old name read
    /// it by the new one: `renamed` gives it, for a property that has one.
    fn rename_in_drivers(&mut self, of: &[Uid], renamed: impl Fn(&str) -> Option<String>) {
        let anew = |v: &crate::driver::DriverVariable| {
            of.contains(&v.target)
                .then(|| renamed(&v.property))
                .flatten()
        };
        let readers: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|(_, o)| {
                let mut read = o.drivers.iter().flat_map(|d| &d.variables);
                read.any(|v| anew(v).is_some())
            })
            .map(|(id, _)| id)
            .collect();
        for id in readers {
            let o = Arc::make_mut(&mut self.objects[id]);
            for v in o.drivers.iter_mut().flat_map(|d| d.variables.iter_mut()) {
                if let Some(property) = anew(v) {
                    v.property = property.as_str().into();
                }
            }
        }
    }

    /// Renames a bone everywhere it is named: the skeleton, the pose of every
    /// object that holds it, the curves of those objects' actions, and the
    /// drivers that read it.
    ///
    /// Blender's behaviour, and the reason a pose and a curve name bones by
    /// name is bearable: a rename that left them behind would silently drop
    /// the bone's pose and animation. Returns false, changing nothing, if the
    /// new name is taken or the old one is not there.
    pub fn rename_bone(&mut self, armature: ArmatureId, old: &str, new: &str) -> bool {
        let Some(a) = self.armature(armature) else {
            return false;
        };
        if old == new || new.is_empty() || a.bone_index(new).is_some() {
            return false;
        }
        let Some(i) = a.bone_index(old) else {
            return false;
        };
        if let Some(a) = self.armature_mut(armature) {
            a.bones[i].name = new.to_string();
            let kept = a.poses.iter_mut().flat_map(|p| &mut p.bones);
            for (bone, _) in kept.filter(|(bone, _)| bone == old) {
                *bone = new.to_string();
            }
        }
        let holders: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|(_, o)| o.data == ObjectData::Armature(armature))
            .map(|(id, _)| id)
            .collect();
        // `bone:Arm.L.rotation_euler`: a name may have dots in it.
        let uids: Vec<Uid> = holders.iter().map(|id| self.objects[*id].uid).collect();
        self.rename_in_drivers(&uids, |property| {
            let (bone, property) = property.strip_prefix("bone:")?.rsplit_once('.')?;
            (bone == old).then(|| format!("bone:{new}.{property}"))
        });
        let (old_prefix, new_prefix) = (
            crate::animation::bone_path(old, ""),
            crate::animation::bone_path(new, ""),
        );
        for id in holders {
            let action = {
                let Some(o) = self.objects.get_mut(id).map(Arc::make_mut) else {
                    continue;
                };
                for b in &mut o.pose.bones {
                    if b.name == old {
                        b.name = new.to_string();
                    }
                }
                if o.pose.active.as_deref() == Some(old) {
                    o.pose.active = Some(new.to_string());
                }
                for c in &mut o.pose.constraints {
                    if c.bone == old {
                        c.bone = new.to_string();
                    }
                    if c.target == old {
                        c.target = new.to_string();
                    }
                }
                for c in &mut o.pose.ik {
                    if c.bone == old {
                        c.bone = new.to_string();
                    }
                    if c.target == old {
                        c.target = new.to_string();
                    }
                    if c.pole == old {
                        c.pole = new.to_string();
                    }
                }
                if let Some(crate::robot::RobotPart::Rig { joints }) = &mut o.robot {
                    for j in joints.iter_mut().filter(|j| j.bone == old) {
                        j.bone = new.to_string();
                    }
                }
                // Its action, and those its strips play: a walk pushed down
                // to a strip named the bone as much as the action in hand.
                let mut actions: Vec<ActionId> = o.action.into_iter().collect();
                for strip in &o.nla {
                    if !actions.contains(&strip.action) {
                        actions.push(strip.action);
                    }
                }
                actions
            };
            // Objects hanging from the bone keep hanging from it.
            let hanging: Vec<ObjectId> = self
                .objects
                .iter()
                .filter(|(_, c)| c.parent == Some(id) && c.parent_bone.as_deref() == Some(old))
                .map(|(c, _)| c)
                .collect();
            for c in hanging {
                let child = Arc::make_mut(&mut self.objects[c]);
                {
                    child.parent_bone = Some(new.to_string());
                }
            }
            for action in action {
                let Some(action) = self.action_mut(action) else {
                    continue;
                };
                for curve in &mut action.curves {
                    if let Some(rest) = curve.path.property.strip_prefix(old_prefix.as_str()) {
                        curve.path.property = format!("{new_prefix}{rest}").into();
                    }
                }
            }
            // And the weight layers of every mesh that follows this armature:
            // a vertex group is named after its bone, and one left behind is
            // a mesh that stops moving with it.
            let Some(uid) = self.object_uid(id) else {
                continue;
            };
            let meshes: Vec<MeshId> = self
                .objects
                .iter()
                .filter(|(_, o)| o.skin == Some(uid))
                .filter_map(|(_, o)| o.mesh())
                .collect();
            for mesh in meshes {
                let (from, to) = (
                    crate::skin::weight_layer(old),
                    crate::skin::weight_layer(new),
                );
                if self
                    .mesh(mesh)
                    .is_some_and(|m| m.attributes().contains(&from))
                {
                    if let Some(m) = self.mesh_mut(mesh) {
                        if let Some(layer) = m.attributes_mut().remove(&from) {
                            m.attributes_mut().insert(&to, layer.domain, layer.data);
                        }
                    }
                }
            }
        }
        self.touch();
        true
    }

    /// An armature object's bones, posed, in armature space (resolving any
    /// bone constraints that target external scene objects).
    pub fn posed_bones_local(&self, armature_obj: ObjectId) -> Vec<DAffine3> {
        let Some((_, armature)) = self.armature_of(armature_obj) else {
            return Vec::new();
        };
        let Some(o) = self.object(armature_obj) else {
            return Vec::new();
        };
        let has_external = o
            .pose
            .constraints
            .iter()
            .any(|c| c.enabled && c.target_object.is_some());
        if !has_external {
            return crate::armature::posed(armature, &o.pose);
        }
        let inv_world = self.world_transform(armature_obj).inverse();
        crate::armature::posed_with_targets(armature, &o.pose, &|uid| {
            let target_id = self.object_by_uid(uid)?;
            if target_id == armature_obj {
                return None;
            }
            Some(inv_world * self.world_transform(target_id))
        })
    }

    /// The armature a bound mesh object follows, and the matrices its bones
    /// move its vertices by, in its own space — or `None` when it follows
    /// nothing, or something that is no longer an armature.
    pub fn skin_matrices(&self, object: ObjectId) -> Option<(ArmatureId, Vec<DAffine3>)> {
        let target = self.object_by_uid(self.object(object)?.skin?)?;
        let (id, armature) = self.armature_of(target)?;
        let mesh_to_armature =
            self.world_transform(target).inverse() * self.world_transform(object);
        let back = mesh_to_armature.inverse();
        let frames = self.posed_bones_local(target);
        let matrices = frames
            .iter()
            .zip(&armature.bones)
            .map(|(p, bone)| back * *p * bone.rest().inverse() * mesh_to_armature)
            .collect();
        Some((id, matrices))
    }

    /// An armature object's bones, posed, in world space.
    pub fn posed_bones(&self, object: ObjectId) -> Vec<DAffine3> {
        let world = self.world_transform(object);
        self.posed_bones_local(object)
            .into_iter()
            .map(|f| world * f)
            .collect()
    }

    // --- cameras ------------------------------------------------------------

    pub fn add_camera(&mut self, camera: Camera) -> CameraId {
        let uid = self.issue(DatablockKind::Camera);
        self.touch();
        self.cameras.insert(Arc::new(Camera { uid, ..camera }))
    }

    /// Adds a camera with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_camera(&mut self, camera: Camera, uid: Uid) -> CameraId {
        if uid.is_none() {
            return self.add_camera(camera);
        }
        self.uids.camera = self.uids.camera.max(uid);
        self.touch();
        self.cameras.insert(Arc::new(Camera { uid, ..camera }))
    }

    pub fn camera(&self, id: CameraId) -> Option<&Camera> {
        self.cameras.get(id).map(|c| c.as_ref())
    }

    /// Copy-on-write access to a camera.
    pub fn camera_mut(&mut self, id: CameraId) -> Option<&mut Camera> {
        self.touch();
        self.cameras.get_mut(id).map(Arc::make_mut)
    }

    /// Every camera datablock, in arena slot order.
    pub fn cameras(&self) -> impl Iterator<Item = (CameraId, &Camera)> {
        self.cameras.iter().map(|(id, c)| (id, c.as_ref()))
    }

    pub fn camera_count(&self) -> usize {
        self.cameras.len()
    }

    pub fn camera_uid(&self, id: CameraId) -> Option<Uid> {
        self.cameras.get(id).map(|c| c.uid)
    }

    pub fn camera_by_uid(&self, uid: Uid) -> Option<CameraId> {
        self.cameras
            .iter()
            .find(|(_, c)| c.uid == uid)
            .map(|(id, _)| id)
    }

    // --- images -------------------------------------------------------------

    pub fn add_image(&mut self, image: Image) -> ImageId {
        let uid = self.issue(DatablockKind::Image);
        self.touch();
        let mut image = image;
        image.uid = uid;
        self.images.insert(Arc::new(image))
    }

    /// Adds an image with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_image(&mut self, image: Image, uid: Uid) -> ImageId {
        if uid.is_none() {
            return self.add_image(image);
        }
        self.uids.image = self.uids.image.max(uid);
        self.touch();
        let mut image = image;
        image.uid = uid;
        self.images.insert(Arc::new(image))
    }

    pub fn image(&self, id: ImageId) -> Option<&Image> {
        self.images.get(id).map(|i| i.as_ref())
    }

    /// Copy-on-write access to an image.
    ///
    /// The outer `make_mut` copies the image's *structure* — its dimensions and
    /// its vector of tile handles — and not its pixels: the handles are cloned,
    /// so the tiles stay shared until one is written to. Which is what makes a
    /// stroke on a shared texture cost the tiles it touched.
    pub fn image_mut(&mut self, id: ImageId) -> Option<&mut Image> {
        self.touch();
        self.images.get_mut(id).map(Arc::make_mut)
    }

    pub fn images(&self) -> impl Iterator<Item = (ImageId, &Image)> {
        self.images.iter().map(|(id, i)| (id, i.as_ref()))
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    pub fn image_uid(&self, id: ImageId) -> Option<Uid> {
        self.images.get(id).map(|i| i.uid)
    }

    pub fn image_by_uid(&self, uid: Uid) -> Option<ImageId> {
        self.images
            .iter()
            .find(|(_, i)| i.uid == uid)
            .map(|(id, _)| id)
    }

    // --- actions ------------------------------------------------------------

    pub fn add_action(&mut self, action: crate::animation::Action) -> ActionId {
        let uid = self.issue(DatablockKind::Action);
        self.touch();
        self.actions
            .insert(Arc::new(crate::animation::Action { uid, ..action }))
    }

    /// Adds an action with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_action(&mut self, action: crate::animation::Action, uid: Uid) -> ActionId {
        if uid.is_none() {
            return self.add_action(action);
        }
        self.uids.action = self.uids.action.max(uid);
        self.touch();
        self.actions
            .insert(Arc::new(crate::animation::Action { uid, ..action }))
    }

    pub fn action(&self, id: ActionId) -> Option<&crate::animation::Action> {
        self.actions.get(id).map(|a| a.as_ref())
    }

    /// Copy-on-write access to an action.
    pub fn action_mut(&mut self, id: ActionId) -> Option<&mut crate::animation::Action> {
        self.touch();
        self.actions.get_mut(id).map(Arc::make_mut)
    }

    pub fn actions(&self) -> impl Iterator<Item = (ActionId, &crate::animation::Action)> {
        self.actions.iter().map(|(id, a)| (id, a.as_ref()))
    }

    pub fn action_count(&self) -> usize {
        self.actions.len()
    }

    pub fn action_uid(&self, id: ActionId) -> Option<Uid> {
        self.actions.get(id).map(|a| a.uid)
    }

    pub fn action_by_uid(&self, uid: Uid) -> Option<ActionId> {
        self.actions
            .iter()
            .find(|(_, a)| a.uid == uid)
            .map(|(id, _)| id)
    }

    /// Plays every animated object's action at `frame`, and moves the clock
    /// there.
    ///
    /// Blender's model: an animated property *is* its curve's value at the
    /// current frame, written into the property so that every reader — the
    /// renderer, picking, the panels — sees the animated scene without knowing
    /// animation exists. Not an edit: stepping through the timeline leaves
    /// nothing to undo, and a change to a keyed property that is not keyed is
    /// replaced the next time the frame moves, as it is in Blender.
    ///
    /// Returns how many objects moved, so a caller can skip a redraw when a
    /// frame change animated nothing.
    pub fn animate(&mut self, frame: f64) -> usize {
        self.playback.frame = frame;
        let animated: Vec<(ObjectId, Option<ActionId>)> = self
            .objects
            .iter()
            .filter(|(_, o)| o.action.is_some() || !o.nla.is_empty())
            .map(|(id, o)| (id, o.action))
            .collect();
        let mut moved = 0;
        // Materials and lights, which play their own actions: the colour of a
        // warning light blinking, a lamp dimming at dusk.
        let materials: Vec<(MaterialId, ActionId)> = self
            .materials
            .iter()
            .filter_map(|(id, m)| m.action.map(|a| (id, a)))
            .collect();
        for (id, action) in materials {
            let Some(action) = self.actions.get(action).cloned() else {
                continue;
            };
            if let Some(m) = self.materials.get_mut(id).map(Arc::make_mut) {
                let before = m.clone();
                crate::animation::apply_to_material(&action, frame, m);
                moved += usize::from(
                    m.base_color != before.base_color
                        || m.metallic != before.metallic
                        || m.roughness != before.roughness
                        || m.alpha != before.alpha
                        || m.normal_strength != before.normal_strength,
                );
            }
        }
        let lights: Vec<(LightId, ActionId)> = self
            .lights
            .iter()
            .filter_map(|(id, l)| l.action.map(|a| (id, a)))
            .collect();
        for (id, action) in lights {
            let Some(action) = self.actions.get(action).cloned() else {
                continue;
            };
            if let Some(l) = self.lights.get_mut(id).map(Arc::make_mut) {
                let before = (l.color, l.intensity, l.exposure);
                crate::animation::apply_to_light(&action, frame, l);
                moved += usize::from(before != (l.color, l.intensity, l.exposure));
            }
        }
        let cameras: Vec<(CameraId, ActionId)> = self
            .cameras
            .iter()
            .filter_map(|(id, c)| c.action.map(|a| (id, a)))
            .collect();
        for (id, action) in cameras {
            let Some(action) = self.actions.get(action).cloned() else {
                continue;
            };
            if let Some(c) = self.cameras.get_mut(id).map(Arc::make_mut) {
                let before = c.clone();
                crate::animation::apply_to_camera(&action, frame, c);
                moved += usize::from(*c != before);
            }
        }
        for (object, action) in animated {
            let action = action.and_then(|a| self.actions.get(a).cloned());
            // The strips, bottom to top, each with the action it plays.
            let strips: Vec<(crate::nla::NlaStrip, _)> = self
                .objects
                .get(object)
                .map(|o| {
                    o.nla
                        .iter()
                        .filter_map(|s| Some((s.clone(), self.actions.get(s.action)?.clone())))
                        .collect()
                })
                .unwrap_or_default();
            let Some(o) = self.objects.get_mut(object).map(Arc::make_mut) else {
                continue;
            };
            let before = o.transform;
            let pose_before = o.pose.clone();
            let shapes_before = o.shape_keys.clone();
            // What the strips key starts each frame from the channel's own
            // rest — not moved, not turned, not scaled, a shape at nothing —
            // as in Blender. Started from where the last frame left it, a
            // strip that adds flew the object away as it played, and one of
            // part influence crept on with every frame; the same frame
            // asked for twice gave two poses.
            {
                let mut euler = o.angles();
                let mut turned = false;
                for (strip, played) in &strips {
                    if strip.action_frame(frame).is_none() || strip.influence <= 0.0 {
                        continue;
                    }
                    for curve in &played.curves {
                        let property = curve.path.property.as_ref();
                        if let Some((bone, channel)) = crate::animation::parse_bone_path(property) {
                            // What holds a bone is on, and all of it, until
                            // something says otherwise.
                            if let Some((part, what)) = crate::animation::parse_rig(channel) {
                                o.pose.set_rig_value(bone, part, what, 1.0);
                                continue;
                            }
                            let rest = &mut o.pose.entry(bone).transform;
                            match channel {
                                "location" => rest.translation = DVec3::ZERO,
                                "scale" => rest.scale = DVec3::ONE,
                                _ => rest.rotation = kreate_math::DQuat::IDENTITY,
                            }
                            continue;
                        }
                        if let Some(key) = crate::animation::parse_shape_path(property) {
                            if let Some(k) = o.shape_keys.iter_mut().find(|k| k.name == key) {
                                k.value = 0.0;
                            }
                            continue;
                        }
                        let Some(i) = curve.path.index.map(|i| i as usize).filter(|i| *i <= 2)
                        else {
                            continue;
                        };
                        match property {
                            "location" => o.transform.translation[i] = 0.0,
                            "scale" => o.transform.scale[i] = 1.0,
                            "rotation_euler" => {
                                euler[i] = 0.0;
                                turned = true;
                            }
                            _ => {}
                        }
                    }
                }
                if turned {
                    o.turn_to(euler);
                }
            }
            for (strip, played) in &strips {
                let Some(local) = strip.action_frame(frame) else {
                    continue;
                };
                let t = strip.effective_influence(frame);
                if t <= 0.0 {
                    continue;
                }
                if strip.blend == crate::nla::NlaBlend::Replace {
                    let mut transform = o.transform;
                    let under = o.angles();
                    let mut angles = under;
                    crate::animation::apply_to_object(played, local, &mut transform, &mut angles);
                    o.transform = crate::nla::mix_transform(o.transform, transform, t);
                    o.euler = under.lerp(angles, t.min(1.0));
                } else {
                    // Channel by channel: only what the strip keys is met.
                    let mut euler = o.angles();
                    let mut turned = false;
                    for curve in &played.curves {
                        let (Some(i), Some(value)) = (curve.path.index, curve.evaluate(local))
                        else {
                            continue;
                        };
                        let i = i as usize;
                        if i > 2 {
                            continue;
                        }
                        let b = strip.blend;
                        match curve.path.property.as_ref() {
                            "location" => {
                                o.transform.translation[i] =
                                    b.mix(o.transform.translation[i], value, t)
                            }
                            "scale" => o.transform.scale[i] = b.mix(o.transform.scale[i], value, t),
                            "rotation_euler" => {
                                euler[i] = b.mix(euler[i], value, t);
                                turned = true;
                            }
                            _ => {}
                        }
                    }
                    if turned {
                        o.turn_to(euler);
                    }
                }
                // What it gives its bones, read onto a pose that changes
                // nothing, and that laid on the one there is.
                let mut own = crate::armature::Pose::default();
                for curve in &played.curves {
                    let bone = crate::animation::parse_bone_path(&curve.path.property);
                    let Some((bone, channel)) = bone else {
                        continue;
                    };
                    if let Some((part, what)) = crate::animation::parse_rig(channel) {
                        let under = o.pose.rig_value(bone, part, what);
                        if let (Some(under), Some(value)) = (under, curve.evaluate(local)) {
                            let value = strip.blend.mix(under, value, t);
                            o.pose.set_rig_value(bone, part, what, value);
                        }
                        continue;
                    }
                    own.entry(bone).transform = match strip.blend {
                        crate::nla::NlaBlend::Replace => o.pose.transform(bone),
                        blend => blend.nothing(),
                    };
                }
                crate::animation::apply_to_pose(played, local, &mut own);
                for bone in &own.bones {
                    let under = o.pose.transform(&bone.name);
                    o.pose.entry(&bone.name).transform =
                        strip.blend.mix_bone(under, bone.transform, t);
                }
                for curve in &played.curves {
                    let key = crate::animation::parse_shape_path(&curve.path.property);
                    let (Some(key), Some(value)) = (key, curve.evaluate(local)) else {
                        continue;
                    };
                    if let Some(k) = o.shape_keys.iter_mut().find(|k| k.name == key) {
                        let value = strip.blend.mix(k.value as f64, value.clamp(0.0, 1.0), t);
                        k.value = value.clamp(0.0, 1.0) as f32;
                    }
                }
            }
            if let Some(action) = &action {
                let mut angles = o.angles();
                crate::animation::apply_to_object(action, frame, &mut o.transform, &mut angles);
                o.euler = angles;
                // And the bones, from the same action: Blender's model, where
                // one action is a character's placement and its pose together.
                crate::animation::apply_to_pose(action, frame, &mut o.pose);
                // And the shape keys' values.
                crate::animation::apply_to_shapes(action, frame, &mut o.shape_keys);
            }
            if o.transform != before || o.pose != pose_before || o.shape_keys != shapes_before {
                moved += 1;
            }
        }
        // The baked rigid bodies, over whatever their keys said: a body the
        // simulation moves is where the simulation put it.
        let cache = self.physics_cache.clone();
        for track in &cache.rigid {
            let Some(id) = self.object_by_uid(track.object) else {
                continue;
            };
            let Some(at) = cache.index(frame, track.frames.len()) else {
                continue;
            };
            // Looked at before it is written: a write copies an object an
            // undo step or a session's agreed scene shares.
            if self
                .objects
                .get(id)
                .is_some_and(|o| o.transform != track.frames[at])
            {
                if let Some(o) = self.objects.get_mut(id).map(Arc::make_mut) {
                    o.transform = track.frames[at];
                    o.keep_angles();
                    moved += 1;
                }
            }
        }
        if moved > 0 {
            self.touch();
        }
        // After the keys, so a driver wins over a curve on the same property
        // and reads the frame's values rather than the last frame's; then
        // the robots' joints, from the bones the keys and drivers placed.
        let driven = self.drive();
        moved + driven + self.sync_robot_rigs()
    }

    // --- lights -------------------------------------------------------------

    pub fn add_light(&mut self, light: Light) -> LightId {
        let uid = self.issue(DatablockKind::Light);
        self.touch();
        self.lights.insert(Arc::new(Light { uid, ..light }))
    }

    /// Adds a light with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_light(&mut self, light: Light, uid: Uid) -> LightId {
        if uid.is_none() {
            return self.add_light(light);
        }
        self.uids.light = self.uids.light.max(uid);
        self.touch();
        self.lights.insert(Arc::new(Light { uid, ..light }))
    }

    pub fn light(&self, id: LightId) -> Option<&Light> {
        self.lights.get(id).map(|l| l.as_ref())
    }

    /// Copy-on-write access to a light.
    pub fn light_mut(&mut self, id: LightId) -> Option<&mut Light> {
        self.touch();
        self.lights.get_mut(id).map(Arc::make_mut)
    }

    /// Every light datablock, in arena slot order.
    pub fn lights(&self) -> impl Iterator<Item = (LightId, &Light)> {
        self.lights.iter().map(|(id, l)| (id, l.as_ref()))
    }

    pub fn light_count(&self) -> usize {
        self.lights.len()
    }

    pub fn light_uid(&self, id: LightId) -> Option<Uid> {
        self.lights.get(id).map(|l| l.uid)
    }

    pub fn light_by_uid(&self, uid: Uid) -> Option<LightId> {
        self.lights
            .iter()
            .find(|(_, l)| l.uid == uid)
            .map(|(id, _)| id)
    }

    /// Every light in the scene with the transform that places it.
    ///
    /// The join a renderer actually needs, and the reason it is here rather
    /// than at each call site: a light's direction and position come from the
    /// *object*, its colour and intensity from the datablock, and a caller that
    /// walks objects itself gets the linked-copy case wrong by reading the
    /// datablock once. Invisible objects are skipped, because turning an object
    /// off has to turn its light off — anything else makes the eye icon a lie.
    pub fn lit_by(&self) -> impl Iterator<Item = (ObjectId, &Light, DAffine3)> + '_ {
        self.objects.iter().filter_map(move |(id, object)| {
            if !self.is_shown(id) {
                return None;
            }
            let ObjectData::Light(light) = object.data else {
                return None;
            };
            Some((id, self.light(light)?, self.world_transform(id)))
        })
    }

    // --- worlds -------------------------------------------------------------

    pub fn add_world(&mut self, world: World) -> WorldId {
        let uid = self.issue(DatablockKind::World);
        self.touch();
        self.worlds.insert(Arc::new(World { uid, ..world }))
    }

    /// Adds a world with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_world(&mut self, world: World, uid: Uid) -> WorldId {
        if uid.is_none() {
            return self.add_world(world);
        }
        self.uids.world = self.uids.world.max(uid);
        self.touch();
        self.worlds.insert(Arc::new(World { uid, ..world }))
    }

    pub fn world(&self, id: WorldId) -> Option<&World> {
        self.worlds.get(id).map(|w| w.as_ref())
    }

    /// Copy-on-write access to a world.
    pub fn world_mut(&mut self, id: WorldId) -> Option<&mut World> {
        self.touch();
        self.worlds.get_mut(id).map(Arc::make_mut)
    }

    pub fn worlds(&self) -> impl Iterator<Item = (WorldId, &World)> {
        self.worlds.iter().map(|(id, w)| (id, w.as_ref()))
    }

    pub fn world_count(&self) -> usize {
        self.worlds.len()
    }

    pub fn world_uid(&self, id: WorldId) -> Option<Uid> {
        self.worlds.get(id).map(|w| w.uid)
    }

    pub fn world_by_uid(&self, uid: Uid) -> Option<WorldId> {
        self.worlds
            .iter()
            .find(|(_, w)| w.uid == uid)
            .map(|(id, _)| id)
    }

    /// Which world is lighting the scene, if any.
    pub fn active_world(&self) -> Option<WorldId> {
        self.active_world
    }

    /// Lights the scene with `world`, or with nothing.
    ///
    /// A world that is not in this document is refused rather than stored: an
    /// active pointer to nothing would have every consumer of the background
    /// carry a "and if it is missing" branch for a state no honest path
    /// produces.
    pub fn set_active_world(&mut self, world: Option<WorldId>) -> bool {
        if let Some(id) = world {
            if self.worlds.get(id).is_none() {
                return false;
            }
        }
        self.active_world = world;
        self.touch();
        true
    }

    // --- materials ----------------------------------------------------------

    pub fn add_material(&mut self, material: Material) -> MaterialId {
        let uid = self.issue(DatablockKind::Material);
        self.touch();
        self.materials
            .insert(Arc::new(Material { uid, ..material }))
    }

    /// Adds a material with an identity it already had. See
    /// [`Document::restore_object`].
    pub fn restore_material(&mut self, material: Material, uid: Uid) -> MaterialId {
        if uid.is_none() {
            return self.add_material(material);
        }
        self.uids.material = self.uids.material.max(uid);
        self.touch();
        self.materials
            .insert(Arc::new(Material { uid, ..material }))
    }

    pub fn material(&self, id: MaterialId) -> Option<&Material> {
        self.materials.get(id).map(|m| m.as_ref())
    }

    /// Copy-on-write access to a material.
    pub fn material_mut(&mut self, id: MaterialId) -> Option<&mut Material> {
        self.touch();
        self.materials.get_mut(id).map(Arc::make_mut)
    }

    pub fn materials(&self) -> impl Iterator<Item = (MaterialId, &Material)> {
        self.materials.iter().map(|(id, m)| (id, m.as_ref()))
    }

    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    pub fn material_uid(&self, id: MaterialId) -> Option<Uid> {
        self.materials.get(id).map(|m| m.uid)
    }

    pub fn material_by_uid(&self, uid: Uid) -> Option<MaterialId> {
        self.materials
            .iter()
            .find(|(_, m)| m.uid == uid)
            .map(|(id, _)| id)
    }

    // --- material slots -----------------------------------------------------

    /// The material slots a mesh's faces index into.
    pub fn mesh_slots(&self, mesh: MeshId) -> &[Option<MaterialId>] {
        self.meshes.get(mesh).map(|m| &m.slots[..]).unwrap_or(&[])
    }

    /// Replaces a mesh's slot list.
    pub fn set_mesh_slots(&mut self, mesh: MeshId, slots: Vec<Option<MaterialId>>) -> bool {
        let Some(entry) = self.meshes.get_mut(mesh) else {
            return false;
        };
        entry.slots = slots;
        self.touch();
        true
    }

    /// Puts `material` in slot `slot`, growing the list if it is short.
    ///
    /// Growing rather than refusing, because a mesh imported with a face
    /// pointing at slot three is exactly the case this has to cope with, and
    /// refusing would lose the assignment rather than the index.
    pub fn set_mesh_slot(
        &mut self,
        mesh: MeshId,
        slot: usize,
        material: Option<MaterialId>,
    ) -> bool {
        let Some(entry) = self.meshes.get_mut(mesh) else {
            return false;
        };
        if entry.slots.len() <= slot {
            entry.slots.resize(slot + 1, None);
        }
        entry.slots[slot] = material;
        self.touch();
        true
    }

    /// The material an object shows in `slot`.
    ///
    /// The one place the override rule lives: the object's list wins where it
    /// has an entry, the mesh's answers otherwise. A second copy of this rule
    /// anywhere is a place for the two to disagree about which chair is
    /// upholstered.
    ///
    /// `None` for a slot nothing is assigned to, for an index past the end,
    /// and for an object with no mesh. None of those is an error: a freshly
    /// added cube has no materials at all, and the renderer draws it with a
    /// default surface rather than refusing.
    pub fn material_at(&self, object: ObjectId, slot: usize) -> Option<&Material> {
        self.material(self.material_id_at(object, slot)?)
    }

    /// Which material a slot resolves to, rather than the material itself.
    ///
    /// The same rule, and the reason it is the one with the body: editing a
    /// material needs the id, and a caller that worked it out separately would
    /// be a second opinion about whether the object's override or the mesh's
    /// slot wins.
    ///
    /// Past the object's own slots come its particle instances' — see
    /// [`Document::particle_slot_bases`] — so a particle drawn as another
    /// object wears that object's materials.
    pub fn material_id_at(&self, object: ObjectId, slot: usize) -> Option<MaterialId> {
        self.resolved(object, slot, Self::own_material_id_at)
    }

    /// What a slot is made of, whatever it looks like: the object's override
    /// of the mesh's slot, or that. What it weighs and what the parts list
    /// calls it go by this; what is drawn, by [`Document::material_id_at`].
    pub fn made_of(&self, object: ObjectId, slot: usize) -> Option<MaterialId> {
        self.resolved(object, slot, Self::own_made_of)
    }

    /// `own` of the object's slot, or of the particle instance's that it is.
    fn resolved(
        &self,
        object: ObjectId,
        slot: usize,
        own: impl Fn(&Self, ObjectId, usize) -> Option<MaterialId>,
    ) -> Option<MaterialId> {
        let span = self.own_slot_span(object);
        if slot < span {
            return own(self, object, slot);
        }
        let bases = self.particle_slot_bases(object);
        bases
            .iter()
            .zip(&self.objects.get(object)?.physics.particles)
            .filter_map(|(base, s)| Some((base.as_ref()?, s.instance?)))
            .find_map(|(base, uid)| {
                let instance = self.object_by_uid(uid)?;
                let local = slot.checked_sub(*base)?;
                (local < self.own_slot_span(instance))
                    .then(|| own(self, instance, local))
                    .flatten()
            })
    }

    fn own_material_id_at(&self, object: ObjectId, slot: usize) -> Option<MaterialId> {
        let look = self.objects.get(object)?.looks.of(slot);
        look.or_else(|| self.own_made_of(object, slot))
    }

    fn own_made_of(&self, object: ObjectId, slot: usize) -> Option<MaterialId> {
        let object = self.objects.get(object)?;
        if let Some(Some(overridden)) = object.material_overrides.get(slot) {
            return Some(*overridden);
        }
        let mesh = object.mesh()?;
        *self.meshes.get(mesh)?.slots.get(slot)?
    }

    /// Has a slot be made of `material`: in the object's override where it
    /// has one, else in its mesh, for all that show that.
    pub fn set_made_of(&mut self, object: ObjectId, slot: usize, material: Option<MaterialId>) {
        let over = |o: &Object| matches!(o.material_overrides.get(slot), Some(Some(_)));
        if self.objects.get(object).is_some_and(|o| over(o)) {
            if let Some(o) = self.object_mut(object) {
                o.material_overrides[slot] = material;
            }
        } else if let Some(mesh) = self.objects.get(object).and_then(|o| o.mesh()) {
            self.set_mesh_slot(mesh, slot, material);
        }
    }

    /// What each of an object's own slots shows, as many as its faces may
    /// name: for whoever takes the object apart, or writes it to a file that
    /// has one material to a slot.
    pub fn shown_slots(&self, object: ObjectId) -> Vec<Option<MaterialId>> {
        let Some(o) = self.objects.get(object) else {
            return Vec::new();
        };
        let mesh = o.mesh().map_or(0, |m| self.mesh_slots(m).len());
        let span = mesh
            .max(o.material_overrides.len())
            .max(o.looks.slots.len());
        (0..span)
            .map(|slot| self.own_material_id_at(object, slot))
            .collect()
    }

    /// How many slot numbers an object's own faces use: its mesh's slots or
    /// its overrides, whichever reach further, and at least one.
    fn own_slot_span(&self, object: ObjectId) -> usize {
        let Some(o) = self.objects.get(object) else {
            return 1;
        };
        let mesh = o
            .mesh()
            .and_then(|m| self.meshes.get(m))
            .map_or(0, |e| e.slots.len());
        mesh.max(o.material_overrides.len())
            .max(o.looks.slots.len())
            .max(1)
    }

    /// Where each of an object's particle systems' instance slots begin in
    /// the object's drawn mesh, `None` for a system drawn without one.
    ///
    /// After the object's own slots, one instance after another, so the
    /// numbers a copy of the instance carries — the instance's own — only
    /// need this added to name the same materials from the emitter.
    pub fn particle_slot_bases(&self, object: ObjectId) -> Vec<Option<usize>> {
        let Some(o) = self.objects.get(object) else {
            return Vec::new();
        };
        let mut next = self.own_slot_span(object);
        o.physics
            .particles
            .iter()
            .map(|s| {
                if s.kind != crate::physics::ParticleKind::Emitter {
                    return None;
                }
                let instance = self.object_by_uid(s.instance?)?;
                self.objects.get(instance)?.mesh()?;
                let base = next;
                next += self.own_slot_span(instance);
                Some(base)
            })
            .collect()
    }

    /// How many slots an object is drawn with: its own and its particle
    /// instances'. What a draw walks to resolve every face's material.
    pub fn drawn_slot_count(&self, object: ObjectId) -> usize {
        let own = self
            .objects
            .get(object)
            .and_then(|o| o.mesh())
            .and_then(|m| self.meshes.get(m))
            .map_or(0, |e| e.slots.len());
        let Some(o) = self.objects.get(object) else {
            return own;
        };
        let mut end = own;
        for (base, s) in self
            .particle_slot_bases(object)
            .iter()
            .zip(&o.physics.particles)
        {
            if let (Some(base), Some(instance)) =
                (base, s.instance.and_then(|u| self.object_by_uid(u)))
            {
                end = end.max(base + self.own_slot_span(instance));
            }
        }
        end
    }

    pub fn add_collection(&mut self, collection: Collection) -> CollectionId {
        self.touch();
        self.collections.insert(collection)
    }

    pub fn collection(&self, id: CollectionId) -> Option<&Collection> {
        self.collections.get(id)
    }

    pub fn collection_mut(&mut self, id: CollectionId) -> Option<&mut Collection> {
        self.touch();
        self.collections.get_mut(id)
    }

    /// Every collection, in the order they were made.
    pub fn collections(&self) -> impl Iterator<Item = (CollectionId, &Collection)> {
        self.collections.iter()
    }

    /// The collection called `name`, if there is one.
    pub fn find_collection(&self, name: &str) -> Option<CollectionId> {
        self.collections
            .iter()
            .find(|(_, c)| c.name == name)
            .map(|(id, _)| id)
    }

    /// The collection `object` is in, if any.
    pub fn collection_of(&self, object: ObjectId) -> Option<CollectionId> {
        self.collections
            .iter()
            .find(|(_, c)| c.objects.contains(&object))
            .map(|(id, _)| id)
    }

    /// Puts `object` in `into` — out of whichever it was in — or, with
    /// `None`, in the scene itself.
    pub fn move_to_collection(&mut self, object: ObjectId, into: Option<CollectionId>) {
        self.touch();
        for (_, c) in self.collections.iter_mut() {
            c.objects.retain(|o| *o != object);
        }
        if let Some(c) = into.and_then(|id| self.collections.get_mut(id)) {
            c.objects.push(object);
        }
    }

    /// Removes a collection; what was in it goes back to the scene.
    pub fn remove_collection(&mut self, id: CollectionId) -> Option<Collection> {
        self.touch();
        self.collections.remove(id)
    }

    /// Whether `object` is drawn: its own eye, every parent's above it, and
    /// its collection's.
    ///
    /// A parent hidden hides what hangs from it — the chair goes with the
    /// table — while each child keeps its own eye for when the parent comes
    /// back. Linear in the members of the hidden collections — nothing at all
    /// when none is hidden, which is the ordinary case.
    pub fn is_shown(&self, object: ObjectId) -> bool {
        let mut at = Some(object);
        // Bounded by the object count, so a parent loop cannot hang the
        // viewport; the parenting operators refuse one, but a file may not.
        for _ in 0..=self.objects.len() {
            let Some(id) = at else { break };
            match self.objects.get(id) {
                Some(o) if o.visible => at = o.parent,
                _ => return false,
            }
        }
        !self
            .collections
            .iter()
            .any(|(_, c)| c.hide && c.objects.contains(&object))
    }

    // --- convenience --------------------------------------------------------

    /// Adds a mesh object in one step.
    pub fn add_mesh_object(&mut self, name: impl Into<String>, mesh: MeshData) -> ObjectId {
        let mesh_id = self.add_mesh(mesh);
        self.add_object(Object::new(name, ObjectData::Mesh(mesh_id)))
    }

    /// Duplicates an object so that it *shares* the original's mesh.
    ///
    /// The cheap duplicate, and the reason for datablock indirection: geometry is
    /// not copied, so a thousand instances cost a thousand transforms.
    pub fn duplicate_linked(&mut self, id: ObjectId) -> Option<ObjectId> {
        // Numbered by `add_object`, which counts on from a name that already
        // ends in one.
        let copy = Object::clone(self.objects.get(id)?);
        Some(self.add_object(copy))
    }

    /// Duplicates an object *and* its mesh, so the two can diverge.
    pub fn duplicate_full(&mut self, id: ObjectId) -> Option<ObjectId> {
        let mut copy = Object::clone(self.objects.get(id)?);
        // Numbered by `add_object`, which counts on from a name that already
        // ends in one.
        if let ObjectData::Mesh(mesh_id) = copy.data {
            let cloned = self.mesh(mesh_id)?.clone();
            // The slots with it, pointing at the same materials, as Blender's
            // Shift+D does. They live on the entry rather than in the mesh, so
            // copying the mesh alone gave a copy with no materials: grey.
            let slots = self.meshes.get(mesh_id)?.slots.clone();
            let new = self.add_mesh(cloned);
            self.set_mesh_slots(new, slots);
            copy.data = ObjectData::Mesh(new);
        }
        // A skeleton too, as Blender's full duplicate does: the copy is a
        // character that can be rebuilt without rebuilding the original.
        if let ObjectData::Armature(armature_id) = copy.data {
            let cloned = self.armature(armature_id)?.clone();
            copy.data = ObjectData::Armature(self.add_armature(cloned));
        }
        Some(self.add_object(copy))
    }

    /// One mesh object's box in world space: its own mesh's vertices — what
    /// its features or its curve make, for a body or a curve — carried
    /// through its world transform. `None` for anything without a mesh, or
    /// with an empty one.
    ///
    /// The base mesh, before modifiers: what a script built and can reason
    /// about. A mirror or an array modifier makes the picture bigger than this.
    pub fn object_world_bounds(&self, id: ObjectId) -> Option<(DVec3, DVec3)> {
        let mesh = crate::modifier::shown_base(self, id)?;
        let world = self.world_transform(id);
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for p in mesh.positions() {
            let w = world.transform_point3(p.as_dvec3());
            lo = lo.min(w);
            hi = hi.max(w);
        }
        (lo.x <= hi.x).then_some((lo, hi))
    }

    /// Bounding box of the whole scene, in world space.
    ///
    /// Every visible object counts: a mesh by its vertices, and anything
    /// without a surface — a lamp, a camera, an empty — by where it is. This
    /// is what Frame All frames, and Blender's frames the lamp and the camera
    /// too; a new document whose lamp sat outside the first view read as a
    /// document with no lamp in it.
    ///
    /// By the mesh each holds, which for a body is empty: building every body
    /// here would build them all again for whoever has them evaluated.
    pub fn world_bounds(&self) -> kreate_math::Aabb {
        let mut bounds = kreate_math::Aabb::EMPTY;
        for (id, object) in self.objects.iter() {
            if !self.is_shown(id) {
                continue;
            }
            let world = self.world_transform(id);
            match object.mesh().and_then(|m| self.mesh(m)) {
                Some(mesh) => {
                    for p in mesh.positions() {
                        let w =
                            world.transform_point3(DVec3::new(p.x as f64, p.y as f64, p.z as f64));
                        bounds = bounds.extend(w.as_vec3());
                    }
                }
                None => {
                    bounds = bounds.extend(world.translation.as_vec3());
                    // A rig is as big as its bones, not its origin.
                    if let Some((_, armature)) = self.armature_of(id) {
                        for (bone, frame) in armature.bones.iter().zip(self.posed_bones(id)) {
                            bounds = bounds.extend(frame.translation.as_vec3());
                            bounds = bounds
                                .extend(frame.transform_point3(DVec3::Y * bone.length()).as_vec3());
                        }
                    }
                }
            }
        }
        bounds
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_particle_instance_wears_its_own_materials_on_the_emitter() {
        use crate::physics::{ParticleKind, ParticleSettings};
        let mut doc = super::Document::new();
        let ground = doc.add_mesh_object("Ground", kreate_mesh::primitives::plane(2.0));
        let leaf = doc.add_mesh_object("Leaf", kreate_mesh::primitives::cube(0.2));
        let grass = doc.add_material(super::Material {
            name: "Grass".into(),
            ..Default::default()
        });
        let bark = doc.add_material(super::Material {
            name: "Bark".into(),
            ..Default::default()
        });
        let green = doc.add_material(super::Material {
            name: "Green".into(),
            ..Default::default()
        });
        let ground_mesh = doc.object(ground).unwrap().mesh().unwrap();
        let leaf_mesh = doc.object(leaf).unwrap().mesh().unwrap();
        doc.set_mesh_slots(ground_mesh, vec![Some(grass)]);
        doc.set_mesh_slots(leaf_mesh, vec![Some(bark), Some(green)]);
        let leaf_uid = doc.object_uid(leaf).unwrap();
        let mut system = ParticleSettings::new("Leaves", ParticleKind::Emitter);
        system.instance = Some(leaf_uid);
        let hair = ParticleSettings::new("Fur", ParticleKind::Hair);
        let o = doc.object_mut(ground).unwrap();
        o.physics.particles.push(hair);
        o.physics.particles.push(system);

        assert_eq!(doc.particle_slot_bases(ground), vec![None, Some(1)]);
        assert_eq!(doc.drawn_slot_count(ground), 3);
        assert_eq!(doc.material_id_at(ground, 0), Some(grass));
        assert_eq!(doc.material_id_at(ground, 1), Some(bark));
        assert_eq!(doc.material_id_at(ground, 2), Some(green));
        assert_eq!(doc.material_id_at(ground, 3), None);
        // The instance itself is untouched by being one.
        assert_eq!(doc.material_id_at(leaf, 0), Some(bark));
        assert_eq!(doc.drawn_slot_count(leaf), 2);
    }

    use super::*;
    use kreate_math::DQuat;

    #[test]
    fn a_deep_parent_chain_does_not_overflow_the_stack() {
        // A rig, a spine, a length of chain links. The recursive form of
        // `world_transform` is shorter and dies here — and it dies as a hard
        // crash on the first frame that asks for a transform, which is not
        // something a user can act on or a report anyone can read.
        //
        // Depth rather than breadth: it is the chain length that costs stack
        // frames, and a flat scene of the same size is fine either way.
        // Parented at construction rather than with `set_parent`, which asks for
        // the parent's world transform and so builds a chain in quadratic time.
        // The hierarchy is the same; only the cost of making it differs.
        let mut doc = Document::new();
        let mut parent = None;
        for i in 0..20_000 {
            let mut object = Object::new(format!("Link{i}"), ObjectData::Empty);
            object.parent = parent;
            object.transform.translation = DVec3::Z;
            parent = Some(doc.add_object(object));
        }

        let leaf = parent.expect("the chain was built");
        let world = doc.world_transform(leaf);
        assert!(
            world.translation.is_finite(),
            "the deepest link has a usable transform: {world:?}"
        );
    }

    fn doc_with_cube() -> (Document, ObjectId) {
        let mut d = Document::new();
        let id = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        (d, id)
    }

    #[test]
    fn adding_an_object_registers_it_as_a_root() {
        let (d, id) = doc_with_cube();
        assert_eq!(d.object_count(), 1);
        assert_eq!(d.roots(), &[id]);
        assert_eq!(d.object(id).unwrap().name, "Cube");
    }

    #[test]
    fn what_was_made_since_is_told_in_a_session_and_out_of_one() {
        for site in [0, 2] {
            let (mut d, before) = doc_with_cube();
            d.set_uid_site(site);
            // Another participant's, numbered above all of this one's.
            let theirs = Uid::from_raw((5 << SITE_SHIFT) + 1);
            if site != 0 {
                d.restore_object(Object::new("Theirs", ObjectData::Empty), theirs);
            }
            let last = d.last_uid(DatablockKind::Object);
            let made = |d: &Document| -> Vec<ObjectId> {
                let ids = d.objects().map(|(id, _)| id);
                ids.filter(|id| d.made_after(last, d.object_uid(*id).unwrap()))
                    .collect()
            };
            assert!(made(&d).is_empty(), "site {site}");
            let a = d.add_mesh_object("A", kreate_mesh::primitives::cube(1.0));
            let b = d.add_mesh_object("B", kreate_mesh::primitives::cube(1.0));
            assert_eq!(made(&d), vec![a, b], "site {site}");
            assert!(!made(&d).contains(&before));
        }
    }

    #[test]
    fn in_a_shared_session_an_undo_neither_leaves_it_nor_reuses_an_identity() {
        // A step from before the session: undoing to it must keep this copy
        // participant 2, and the next object must not take an identity that
        // was already handed out (and sent) since.
        let (mut d, _) = doc_with_cube();
        let before_session = d.clone();
        d.set_uid_site(2);
        let sent = d.add_mesh_object("Sent", kreate_mesh::primitives::cube(1.0));
        let sent_uid = d.object_uid(sent).unwrap();
        d.adopt(before_session);
        assert_eq!(d.uid_site(), 2);
        let next = d.add_mesh_object("Next", kreate_mesh::primitives::cube(1.0));
        let next_uid = d.object_uid(next).unwrap();
        assert_ne!(next_uid, sent_uid);
        assert_eq!(next_uid.raw() >> SITE_SHIFT, 2, "still in its own range");

        // And outside a session, undo stays identity-preserving: redoing a
        // creation hands out the same identity it did the first time.
        let (mut d, _) = doc_with_cube();
        let snapshot = d.clone();
        let a = d.add_mesh_object("A", kreate_mesh::primitives::cube(1.0));
        let first = d.object_uid(a).unwrap();
        d.adopt(snapshot);
        let again = d.add_mesh_object("A", kreate_mesh::primitives::cube(1.0));
        assert_eq!(d.object_uid(again).unwrap(), first);
    }

    #[test]
    fn what_was_only_tried_leaves_no_identity_behind() {
        for site in [0, 2] {
            let (mut d, _) = doc_with_cube();
            d.set_uid_site(site);
            let was = d.clone();
            let add = |d: &mut Document| {
                let id = d.add_mesh_object("Tried", kreate_mesh::primitives::cube(1.0));
                d.object_uid(id).unwrap()
            };
            let (first, version) = (add(&mut d), d.version());
            d.put_back(was.clone());
            assert!(d.version() > version, "no cache may take it for the other");
            assert!(d.unchanged_since(&was) && d.uid_site() == site);
            assert_eq!(add(&mut d), first, "site {site}");
        }
    }

    #[test]
    fn adopting_a_snapshot_moves_the_version_forward_not_back() {
        // The defect this guards: a cache keyed on the version sees the same
        // number after "restore, then re-run" as it saw before, concludes nothing
        // changed, and keeps drawing the old geometry.
        let (mut d, _) = doc_with_cube();
        let snapshot = d.clone();
        d.add_mesh_object("Second", kreate_mesh::primitives::cube(1.0));
        let after_edit = d.version();
        assert!(after_edit > snapshot.version());

        d.adopt(snapshot);
        assert_eq!(d.object_count(), 1, "the content really is the older one");
        assert!(
            d.version() > after_edit,
            "the version went backwards: {} is not past {after_edit}",
            d.version()
        );
    }

    #[test]
    fn repeated_adopt_and_edit_never_repeats_a_version() {
        let (mut d, _) = doc_with_cube();
        let mut seen = std::collections::HashSet::new();
        seen.insert(d.version());
        for _ in 0..10 {
            let snapshot = d.clone();
            d.add_mesh_object("Temp", kreate_mesh::primitives::cube(1.0));
            assert!(seen.insert(d.version()), "version {} repeated", d.version());
            d.adopt(snapshot);
            assert!(seen.insert(d.version()), "version {} repeated", d.version());
        }
    }

    #[test]
    fn version_advances_on_mutation() {
        let (mut d, id) = doc_with_cube();
        let before = d.version();
        d.object_mut(id).unwrap().transform.translation.x = 1.0;
        assert!(d.version() > before);
    }

    #[test]
    fn a_linked_duplicate_shares_geometry() {
        // The payoff of datablock indirection: a thousand instances cost a
        // thousand transforms, not a thousand meshes.
        let (mut d, id) = doc_with_cube();
        let copy = d.duplicate_linked(id).unwrap();
        let mesh_id = d.object(id).unwrap().mesh().unwrap();
        assert_eq!(d.object(copy).unwrap().mesh(), Some(mesh_id));
        assert_eq!(d.mesh_count(), 1, "geometry must not be copied");
        assert_eq!(d.mesh_users(mesh_id), 2);
    }

    #[test]
    fn a_full_duplicate_lets_the_copies_diverge() {
        let (mut d, id) = doc_with_cube();
        let copy = d.duplicate_full(id).unwrap();
        let a = d.object(id).unwrap().mesh().unwrap();
        let b = d.object(copy).unwrap().mesh().unwrap();
        assert_ne!(a, b);
        assert_eq!(d.mesh_count(), 2);

        d.mesh_mut(b).unwrap().positions_mut()[0] = kreate_math::Vec3::splat(9.0);
        assert_ne!(
            d.mesh(a).unwrap().positions()[0],
            d.mesh(b).unwrap().positions()[0]
        );
    }

    #[test]
    fn purging_removes_only_what_nothing_reaches() {
        let mut d = Document::new();
        let cube = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let gone = d.add_mesh_object("Gone", kreate_mesh::primitives::cube(2.0));
        let image = d.add_image(crate::Image::new(
            "wood.png",
            2,
            2,
            crate::PixelFormat::Rgba8,
        ));
        let stray = d.add_image(crate::Image::new(
            "stray.png",
            2,
            2,
            crate::PixelFormat::Rgba8,
        ));
        let used = d.add_material(Material::default());
        let textured = d.add_material(Material {
            base_color_image: Some(image),
            ..Material::default()
        });
        let _orphan = d.add_material(Material::default());
        let cube_mesh = d.object(cube).unwrap().mesh().unwrap();
        let gone_mesh = d.object(gone).unwrap().mesh().unwrap();
        d.set_mesh_slots(cube_mesh, vec![Some(used)]);
        d.set_mesh_slots(gone_mesh, vec![Some(textured)]);
        d.remove_object(gone);

        let purged = d.purge_unused();
        assert_eq!(
            purged,
            Purged {
                meshes: 1,
                materials: 2,
                images: 2
            }
        );
        assert!(d.material(used).is_some() && d.mesh(cube_mesh).is_some());
        assert!(d.material(textured).is_none(), "its only mesh went first");
        assert!(d.image(image).is_none() && d.image(stray).is_none());
        assert_eq!(
            d.purge_unused(),
            Purged::default(),
            "a second purge finds nothing"
        );
    }

    #[test]
    fn a_purge_keeps_the_maps_a_material_goes_back_to_without_its_nodes() {
        let mut d = Document::new();
        let cube = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(1.0));
        let image = d.add_image(crate::Image::new("Wood", 2, 2, crate::PixelFormat::Rgba8));
        let wood = d.add_material(Material {
            base_color_image: Some(image),
            // A graph that shows no image at all.
            graph: Some(crate::shader::ShaderGraph::for_material(
                &Material::default(),
            )),
            ..Material::default()
        });
        let mesh = d.object(cube).unwrap().mesh().unwrap();
        d.set_mesh_slots(mesh, vec![Some(wood)]);
        assert_eq!(d.purge_unused(), Purged::default());
        assert!(d.image(image).is_some());
    }

    #[test]
    fn renaming_a_shape_key_renames_it_wherever_it_is_named() {
        use crate::animation::{shape_path, Action, Interpolation};
        use crate::driver::{Driver, DriverVariable};
        let mut d = Document::new();
        let mut mesh = kreate_mesh::primitives::cube(1.0);
        crate::shape::add_layer(&mut mesh, "Old", &[]);
        crate::shape::add_layer(&mut mesh, "Other", &[]);
        let a = d.add_mesh_object("A", mesh);
        let shared = d.object(a).unwrap().mesh().unwrap();
        let b = d.add_object(Object::new("B", ObjectData::Mesh(shared)));
        let reader = d.add_mesh_object("Reader", kreate_mesh::primitives::cube(1.0));
        let actions = ["Say", "Laid"].map(|name| {
            let mut action = Action::new(name);
            action
                .curve_mut(&shape_path("Old"), 0)
                .insert(1.0, 1.0, Interpolation::Linear);
            d.add_action(action)
        });
        for id in [a, b] {
            let o = d.object_mut(id).unwrap();
            for name in ["Old", "Other"] {
                o.shape_keys.push(crate::shape::ShapeKey {
                    name: name.into(),
                    value: 0.0,
                });
            }
            o.active_shape = Some("Old".into());
            o.drivers.push(Driver::new("shape:Old", 0, "0.5"));
        }
        // One keys it, the other plays it from a strip.
        d.object_mut(a).unwrap().action = Some(actions[0]);
        d.object_mut(b).unwrap().nla.push(crate::nla::NlaStrip::new(
            "S",
            actions[1],
            1.0,
            (1.0, 2.0),
        ));
        let mut reads = DriverVariable::new("x");
        reads.target = d.object_uid(b).unwrap();
        reads.property = "shape:Old".into();
        let mut driver = Driver::new("location", 0, "x");
        driver.variables.push(reads);
        d.object_mut(reader).unwrap().drivers.push(driver);

        let before = d.version();
        assert!(!d.rename_shape_key(a, "Old", "Other"), "taken");
        assert!(!d.rename_shape_key(a, "Gone", "New"), "not there");
        assert!(!d.rename_shape_key(a, "Old", " "));
        assert_eq!(d.version(), before, "a refusal changes nothing");

        // In the middle of an edit of it, too.
        let traded = d.mesh_mut(shared).unwrap();
        assert!(crate::shape::trade_in(traded, "Old"));
        d.object_mut(a).unwrap().editing_shape = Some("Old".into());
        assert!(d.rename_shape_key(a, "Old", "New"));
        assert!(crate::shape::trade_out(d.mesh_mut(shared).unwrap(), "New"));
        let layers = d.mesh(shared).unwrap().attributes();
        assert!(layers.contains(&crate::shape::layer("New")));
        assert!(!layers.contains(&crate::shape::layer("Old")));
        assert!(!layers.contains(&crate::shape::basis_mark("Old")));
        assert!(!layers.contains(&crate::shape::basis_mark("New")));
        for id in [a, b] {
            let o = d.object(id).unwrap();
            assert_eq!(o.shape_keys[0].name, "New");
            assert_eq!(o.active_shape.as_deref(), Some("New"));
            assert_eq!(&*o.drivers[0].property, "shape:New");
        }
        assert_eq!(d.object(a).unwrap().editing_shape.as_deref(), Some("New"));
        for action in actions {
            let path = &d.action(action).unwrap().curves[0].path.property;
            assert_eq!(**path, *shape_path("New"));
        }
        let read = &d.object(reader).unwrap().drivers[0].variables[0];
        assert_eq!(&*read.property, "shape:New");
    }

    #[test]
    fn renaming_a_bone_is_followed_by_the_drivers_that_read_it() {
        use crate::armature::{Armature, Bone};
        use crate::driver::{Driver, DriverVariable};
        let mut d = Document::new();
        let mut rig = |name: &str| {
            let mut bones = Armature::new(name);
            bones.bones[0].name = "Arm.L".into();
            bones.add_bone(Bone {
                name: "Arm".into(),
                ..Default::default()
            });
            let armature = d.add_armature(bones);
            let object = d.add_object(Object::new(name, ObjectData::Armature(armature)));
            (armature, d.object_uid(object).unwrap())
        };
        let ((rig, one), (_, other)) = (rig("One"), rig("Other"));
        let mut driver = Driver::new("location", 0, "a + b + c");
        for (name, target, property) in [
            ("a", one, "bone:Arm.L.rotation_euler"),
            ("b", one, "bone:Arm.location"),
            ("c", other, "bone:Arm.L.rotation_euler"),
        ] {
            let mut reads = DriverVariable::new(name);
            reads.target = target;
            reads.property = property.into();
            driver.variables.push(reads);
        }
        let reader = d.add_object(Object::new("Reader", ObjectData::Empty));
        d.object_mut(reader).unwrap().drivers.push(driver);

        assert!(d.rename_bone(rig, "Arm.L", "Upper.L"));
        let reads: Vec<_> = d.object(reader).unwrap().drivers[0]
            .variables
            .iter()
            .map(|v| v.property.to_string())
            .collect();
        // The bone's own, and neither its neighbour's nor another rig's.
        assert_eq!(
            reads,
            [
                "bone:Upper.L.rotation_euler",
                "bone:Arm.location",
                "bone:Arm.L.rotation_euler"
            ]
        );
    }

    #[test]
    fn a_new_object_never_takes_a_name_in_use() {
        let mut d = Document::new();
        let a = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let b = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let c = d.duplicate_full(b).unwrap();
        let names: Vec<_> = [a, b, c]
            .iter()
            .map(|id| d.object(*id).unwrap().name.clone())
            .collect();
        assert_eq!(names, ["Cube", "Cube.001", "Cube.002"]);
    }

    #[test]
    fn a_full_duplicate_wears_the_same_materials() {
        let (mut d, id) = doc_with_cube();
        let red = d.add_material(Material::default());
        let mesh = d.object(id).unwrap().mesh().unwrap();
        d.set_mesh_slots(mesh, vec![Some(red)]);
        let copy = d.duplicate_full(id).unwrap();
        assert_eq!(d.material_id_at(copy, 0), Some(red));
        // Its own list, though: a slot changed on the copy leaves the original.
        let copied = d.object(copy).unwrap().mesh().unwrap();
        d.set_mesh_slots(copied, vec![None]);
        assert_eq!(d.material_id_at(id, 0), Some(red));
    }

    #[test]
    fn what_hangs_from_a_parent_scaled_to_nothing_has_a_place() {
        // The inverse of such a frame is not made of finite numbers, and a
        // document with one in it cannot be saved.
        let flat = DTransform {
            scale: DVec3::new(1.0, 1.0, 0.0),
            ..DTransform::IDENTITY
        };
        for alone in [true, false] {
            let mut d = Document::new();
            let [top, middle, child] = ["Top", "Middle", "Child"]
                .map(|name| d.add_object(Object::new(name, ObjectData::Empty)));
            d.set_parent(middle, Some(top)).unwrap();
            d.set_parent(child, Some(middle)).unwrap();
            d.object_mut(top).unwrap().transform = flat;
            if alone {
                d.remove_object(middle);
            } else {
                d.remove_objects(&[middle]);
            }
            let left = d.object(child).unwrap();
            assert_eq!(left.parent, Some(top));
            assert!(left.parent_inverse.is_finite(), "{alone}: {left:?}");
        }
        let mut d = Document::new();
        let armature = d.add_armature(crate::armature::Armature::new("Rig"));
        let bone = d.armature(armature).unwrap().bones[0].name.clone();
        let rig = d.add_object(Object::new("Rig", ObjectData::Armature(armature)));
        d.object_mut(rig).unwrap().transform = flat;
        let hat = d.add_object(Object::new("Hat", ObjectData::Empty));
        d.set_parent_bone(hat, rig, &bone).unwrap();
        assert!(d.object(hat).unwrap().parent_inverse.is_finite());
    }

    #[test]
    fn parenting_does_not_move_the_object() {
        // The bug `parent_inverse` exists to prevent: without it, parenting
        // reinterprets the local transform relative to the parent and the child
        // visibly teleports.
        let mut d = Document::new();
        let parent = d.add_object(Object::new("Parent", ObjectData::Empty));
        d.object_mut(parent).unwrap().transform =
            DTransform::from_translation(DVec3::new(10.0, 0.0, 0.0));

        let child = d.add_object(Object::new("Child", ObjectData::Empty));
        d.object_mut(child).unwrap().transform =
            DTransform::from_translation(DVec3::new(1.0, 2.0, 3.0));
        let before = d.world_transform(child).translation;

        d.set_parent(child, Some(parent)).unwrap();
        let after = d.world_transform(child).translation;
        assert!(
            (after - before).length() < 1e-12,
            "child moved from {before:?} to {after:?} on parenting"
        );
    }

    #[test]
    fn a_child_follows_its_parent_after_parenting() {
        let mut d = Document::new();
        let parent = d.add_object(Object::new("Parent", ObjectData::Empty));
        let child = d.add_object(Object::new("Child", ObjectData::Empty));
        d.set_parent(child, Some(parent)).unwrap();

        d.object_mut(parent).unwrap().transform =
            DTransform::from_translation(DVec3::new(0.0, 5.0, 0.0));
        assert!(
            (d.world_transform(child).translation - DVec3::new(0.0, 5.0, 0.0)).length() < 1e-12
        );
    }

    #[test]
    fn rotating_a_parent_carries_its_child_around() {
        let mut d = Document::new();
        let parent = d.add_object(Object::new("Parent", ObjectData::Empty));
        let child = d.add_object(Object::new("Child", ObjectData::Empty));
        d.object_mut(child).unwrap().transform =
            DTransform::from_translation(DVec3::new(1.0, 0.0, 0.0));
        d.set_parent(child, Some(parent)).unwrap();

        d.object_mut(parent).unwrap().transform =
            DTransform::from_rotation(DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2));
        let w = d.world_transform(child).translation;
        assert!((w - DVec3::new(0.0, 1.0, 0.0)).length() < 1e-9, "got {w:?}");
    }

    #[test]
    fn reparenting_refuses_to_create_a_cycle() {
        // Not cosmetic: a cycle makes every world-transform walk recurse forever.
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        let c = d.add_object(Object::new("C", ObjectData::Empty));
        d.set_parent(b, Some(a)).unwrap();
        d.set_parent(c, Some(b)).unwrap();

        assert_eq!(d.set_parent(a, Some(c)), Err(ReparentError::WouldCycle));
        assert_eq!(d.set_parent(a, Some(a)), Err(ReparentError::WouldCycle));
        // The refusal must leave the hierarchy untouched.
        assert_eq!(d.object(a).unwrap().parent, None);
    }

    #[test]
    fn reparenting_updates_the_root_list() {
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        assert_eq!(d.roots().len(), 2);
        d.set_parent(b, Some(a)).unwrap();
        assert_eq!(d.roots(), &[a]);
        d.set_parent(b, None).unwrap();
        assert_eq!(d.roots().len(), 2);
    }

    /// Hung from another, an object is read from there, and is no longer one
    /// of those at the top.
    #[test]
    fn what_hangs_from_another_is_not_at_the_top() {
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        for (id, x) in [(a, 5.0), (b, 1.0)] {
            d.object_mut(id).unwrap().transform.translation = DVec3::new(x, 0.0, 0.0);
        }
        d.hang_from(b, a).unwrap();
        assert_eq!(d.roots(), &[a]);
        assert_eq!(d.hierarchy(), vec![(a, 0), (b, 1)]);
        assert_eq!(d.world_transform(b).translation.x, 6.0);
        assert_eq!(d.hang_from(a, b), Err(ReparentError::WouldCycle));
    }

    #[test]
    fn removing_an_object_reparents_its_children() {
        // Orphaning them would leave the hierarchy pointing at a dead id.
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        let c = d.add_object(Object::new("C", ObjectData::Empty));
        d.set_parent(b, Some(a)).unwrap();
        d.set_parent(c, Some(b)).unwrap();

        d.remove_object(b).unwrap();
        assert_eq!(d.object(c).unwrap().parent, Some(a));
        assert!(d.object(b).is_none());
        assert_eq!(d.hierarchy().len(), 2);
    }

    #[test]
    fn removing_a_parent_leaves_its_children_where_they_stand() {
        // B moved and turned, C under it: with B gone, C hangs from A (or
        // from nothing) but must not move in the world.
        for under_a in [true, false] {
            let mut d = Document::new();
            let a = d.add_object(Object::new("A", ObjectData::Empty));
            let b = d.add_object(Object::new("B", ObjectData::Empty));
            let c = d.add_object(Object::new("C", ObjectData::Empty));
            d.object_mut(a).unwrap().transform.translation = DVec3::new(0.0, 0.0, 1.0);
            if under_a {
                d.set_parent(b, Some(a)).unwrap();
            }
            {
                let t = &mut d.object_mut(b).unwrap().transform;
                t.translation = DVec3::new(3.0, 0.0, 0.0);
                t.rotation = kreate_math::DQuat::from_rotation_z(0.7);
            }
            d.object_mut(c).unwrap().transform.translation = DVec3::new(0.0, 2.0, 0.0);
            d.set_parent(c, Some(b)).unwrap();
            {
                let t = &mut d.object_mut(b).unwrap().transform;
                t.rotation = kreate_math::DQuat::from_rotation_z(1.2);
            }
            let before = d.world_transform(c);
            d.remove_object(b).unwrap();
            let after = d.world_transform(c);
            assert!(
                before.abs_diff_eq(after, 1e-9),
                "C moved: {before:?} -> {after:?}"
            );
        }
    }

    #[test]
    fn removing_an_object_clears_it_from_the_selection() {
        let (mut d, id) = doc_with_cube();
        d.selection.add(id);
        d.remove_object(id);
        assert!(d.selection.is_empty());
        assert_eq!(d.selection.active, None);
    }

    #[test]
    fn hierarchy_lists_parents_before_children_with_depth() {
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        let c = d.add_object(Object::new("C", ObjectData::Empty));
        d.set_parent(b, Some(a)).unwrap();
        d.set_parent(c, Some(b)).unwrap();

        assert_eq!(d.hierarchy(), vec![(a, 0), (b, 1), (c, 2)]);
    }

    #[test]
    fn a_held_handle_makes_a_change_detectable_by_pointer() {
        // The mechanism a GPU cache uses instead of a version stamp. It works
        // only because the cache holds a handle: with a unique handle,
        // `Arc::make_mut` mutates in place and the pointer never changes.
        let (mut d, id) = doc_with_cube();
        let mesh_id = d.object(id).unwrap().mesh().unwrap();
        let held = d.mesh_arc(mesh_id).unwrap().clone();

        assert!(Arc::ptr_eq(&held, d.mesh_arc(mesh_id).unwrap()));
        d.mesh_mut(mesh_id).unwrap().positions_mut()[0] = kreate_math::Vec3::splat(3.0);
        assert!(
            !Arc::ptr_eq(&held, d.mesh_arc(mesh_id).unwrap()),
            "the edit must be visible as a different handle"
        );
    }

    #[test]
    fn without_a_held_handle_an_edit_is_invisible_to_a_pointer_check() {
        // Stated as a test because it is the trap: a cache that stores only the
        // id would compare unchanged pointers and never rebuild.
        let (mut d, id) = doc_with_cube();
        let mesh_id = d.object(id).unwrap().mesh().unwrap();
        let before = Arc::as_ptr(d.mesh_arc(mesh_id).unwrap());

        d.mesh_mut(mesh_id).unwrap().positions_mut()[0] = kreate_math::Vec3::splat(3.0);
        assert_eq!(
            before,
            Arc::as_ptr(d.mesh_arc(mesh_id).unwrap()),
            "a uniquely-owned handle is mutated in place, so the pointer is stable"
        );
    }

    #[test]
    fn a_document_clone_shares_mesh_storage() {
        // The property the whole undo design rests on: a snapshot is refcount
        // bumps, not a deep copy.
        let (mut d, id) = doc_with_cube();
        let mesh_id = d.object(id).unwrap().mesh().unwrap();
        let snapshot = d.clone();

        d.mesh_mut(mesh_id).unwrap().positions_mut()[0] = kreate_math::Vec3::splat(5.0);

        assert_eq!(
            snapshot.mesh(mesh_id).unwrap().positions()[0],
            kreate_mesh::primitives::cube(2.0).positions()[0],
            "the snapshot must not see the edit"
        );
        // And the topology arrays are still shared, not copied.
        assert!(std::ptr::eq(
            d.mesh(mesh_id).unwrap().corner_verts().as_ptr(),
            snapshot.mesh(mesh_id).unwrap().corner_verts().as_ptr(),
        ));
    }

    #[test]
    fn selection_tracks_an_active_object() {
        let mut d = Document::new();
        let a = d.add_object(Object::new("A", ObjectData::Empty));
        let b = d.add_object(Object::new("B", ObjectData::Empty));
        d.selection.add(a);
        d.selection.add(b);
        assert_eq!(d.selection.active, Some(b));
        assert_eq!(d.selection.objects.len(), 2);

        // Adding twice must not duplicate the entry.
        d.selection.add(b);
        assert_eq!(d.selection.objects.len(), 2);

        d.selection.remove(b);
        assert_eq!(
            d.selection.active,
            Some(a),
            "active falls back to what is left"
        );

        // Many at once, as one after another.
        let c = d.add_object(Object::new("C", ObjectData::Empty));
        d.selection.add_all([b, c]);
        d.selection.remove_all([c, a]);
        assert_eq!(d.selection.objects, [b]);
        assert_eq!(d.selection.active, Some(b));
    }

    #[test]
    fn linked_datablocks_are_not_editable() {
        let m = Material {
            linkage: Linkage::Linked {
                library: "lib.kreate".into(),
                name: "Steel".into(),
            },
            ..Material::default()
        };
        assert!(!m.linkage.is_editable());
        assert!(Material::default().linkage.is_editable());
    }

    #[test]
    fn world_bounds_account_for_transforms() {
        let mut d = Document::new();
        let id = d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        d.object_mut(id).unwrap().transform =
            DTransform::from_translation(DVec3::new(10.0, 0.0, 0.0));
        let b = d.world_bounds();
        assert!((b.center().x - 10.0).abs() < 1e-4, "got {}", b.center().x);
        assert!((b.size().x - 2.0).abs() < 1e-4);
    }

    #[test]
    fn a_lamp_extends_the_bounds_to_where_it_is() {
        // Frame All has to bring the lamp into view, or a new document reads
        // as one with no lamp in it. A lamp has no vertices, so it counts by
        // its origin.
        let mut d = Document::new();
        d.add_mesh_object("Cube", kreate_mesh::primitives::cube(2.0));
        let before = d.world_bounds();
        let light = d.add_light(crate::Light::of_kind("Lamp", crate::LightKind::BULB));
        let mut lamp = Object::new("Lamp", ObjectData::Light(light));
        lamp.transform.translation = DVec3::new(3.0, -3.0, 5.0);
        d.add_object(lamp);
        let after = d.world_bounds();
        assert!(
            after.max.z >= 5.0 - 1e-6,
            "the lamp at z=5 is outside {after:?}"
        );
        assert!(after.max.x >= 3.0 - 1e-6 && after.min.y <= -3.0 + 1e-6);
        assert!(
            after.max.z > before.max.z,
            "the lamp did not extend the bounds"
        );
    }

    #[test]
    fn hidden_objects_do_not_affect_world_bounds() {
        let mut d = Document::new();
        d.add_mesh_object("Visible", kreate_mesh::primitives::cube(2.0));
        let hidden = d.add_mesh_object("Hidden", kreate_mesh::primitives::cube(2.0));
        d.object_mut(hidden).unwrap().transform =
            DTransform::from_translation(DVec3::new(1000.0, 0.0, 0.0));
        d.object_mut(hidden).unwrap().visible = false;
        assert!(d.world_bounds().max.x < 2.0);
    }

    #[test]
    fn a_hidden_parent_hides_its_children_and_they_return_with_it() {
        let mut d = Document::new();
        let table = d.add_mesh_object("Table", kreate_mesh::primitives::cube(1.0));
        let chair = d.add_mesh_object("Chair", kreate_mesh::primitives::cube(1.0));
        let cushion = d.add_mesh_object("Cushion", kreate_mesh::primitives::cube(1.0));
        d.set_parent(chair, Some(table)).unwrap();
        d.set_parent(cushion, Some(chair)).unwrap();
        d.object_mut(table).unwrap().visible = false;
        // Hidden all the way down, though their own eyes are open.
        assert!(!d.is_shown(chair) && !d.is_shown(cushion));
        assert!(d.object(cushion).unwrap().visible);
        d.object_mut(table).unwrap().visible = true;
        assert!(d.is_shown(chair) && d.is_shown(cushion));
        // A child hidden on its own stays hidden; its parent does not.
        d.object_mut(chair).unwrap().visible = false;
        assert!(d.is_shown(table) && !d.is_shown(cushion));
    }

    #[test]
    fn an_empty_document_is_coherent() {
        let d = Document::new();
        assert_eq!(d.object_count(), 0);
        assert!(d.roots().is_empty());
        assert!(d.hierarchy().is_empty());
        assert!(d.world_bounds().is_empty());
    }
}

#[cfg(test)]
mod uid_tests {
    use super::*;
    use kreate_mesh::primitives;

    fn doc_with(n: usize) -> (Document, Vec<ObjectId>) {
        let mut doc = Document::new();
        let mut ids = Vec::new();
        for i in 0..n {
            let mesh = doc.add_mesh(primitives::cube(1.0 + i as f32));
            ids.push(doc.add_object(Object::new(format!("Cube{i}"), ObjectData::Mesh(mesh))));
        }
        (doc, ids)
    }

    #[test]
    fn every_datablock_gets_an_identity_and_no_two_share_one() {
        let (doc, ids) = doc_with(4);
        let mut seen: Vec<Uid> = Vec::new();
        for id in &ids {
            let uid = doc.object_uid(*id).expect("an identity");
            assert!(!uid.is_none());
            assert!(!seen.contains(&uid), "{uid} was handed out twice");
            seen.push(uid);
        }
        assert_eq!(doc.object_by_uid(seen[2]), Some(ids[2]));
    }

    #[test]
    fn renaming_an_object_does_not_change_its_identity() {
        // The whole reason identities exist. Blender's name-based paths break
        // here, and renaming is the first thing anyone does after adding an
        // object.
        let (mut doc, ids) = doc_with(1);
        let before = doc.object_uid(ids[0]).expect("an identity");
        doc.object_mut(ids[0]).expect("object").name = "Something else".to_string();
        assert_eq!(doc.object_uid(ids[0]), Some(before));
        assert_eq!(doc.object_by_uid(before), Some(ids[0]));
    }

    #[test]
    fn a_duplicate_is_a_new_object_and_not_a_second_handle() {
        // `duplicate_linked` clones the whole struct, identity field included,
        // so the assignment has to happen on the way *in* to the document
        // rather than being trusted from the caller. Two objects sharing an
        // identity would have a curve drive both.
        let (mut doc, ids) = doc_with(1);
        let original = doc.object_uid(ids[0]).expect("an identity");

        let linked = doc.duplicate_linked(ids[0]).expect("duplicates");
        assert_ne!(doc.object_uid(linked), Some(original));
        assert_eq!(doc.object_by_uid(original), Some(ids[0]));

        // And a full duplicate's *mesh* is a new datablock with a new identity,
        // which is the difference between the two duplicate operations.
        let full = doc.duplicate_full(ids[0]).expect("duplicates");
        let original_mesh = doc
            .object(ids[0])
            .and_then(|o| o.mesh())
            .and_then(|m| doc.mesh_uid(m))
            .expect("an identity");
        let copy_mesh = doc
            .object(full)
            .and_then(|o| o.mesh())
            .and_then(|m| doc.mesh_uid(m))
            .expect("an identity");
        assert_ne!(original_mesh, copy_mesh);

        // Where a *linked* duplicate shares the datablock and therefore its
        // identity, which is what makes them linked.
        let linked_mesh = doc
            .object(linked)
            .and_then(|o| o.mesh())
            .and_then(|m| doc.mesh_uid(m))
            .expect("an identity");
        assert_eq!(linked_mesh, original_mesh);
    }

    #[test]
    fn an_identity_is_not_reused_when_a_slot_is() {
        // The failure an `ObjectId` cannot avoid. Arena slots are reused, and
        // the generation that would tell them apart is only compiled in for a
        // debug build — so a curve keyed on a slot starts driving whatever is
        // created next. In a release build, silently.
        let (mut doc, ids) = doc_with(1);
        let gone = doc.object_uid(ids[0]).expect("an identity");
        doc.remove_object(ids[0]);
        assert_eq!(doc.object_by_uid(gone), None);

        let replacement = doc.add_object(Object::new("Next", ObjectData::Empty));
        assert_ne!(
            doc.object_uid(replacement),
            Some(gone),
            "the identity of a deleted object was handed out again"
        );
        assert_eq!(doc.object_by_uid(gone), None);
    }

    #[test]
    fn the_counters_travel_with_the_document_so_undo_preserves_identity() {
        // Undo restores a whole `Document`, counters included, which is what
        // makes undo and redo identity-preserving: the redone object is the
        // same object, and a curve pointing at it still points at it.
        //
        // A counter living outside the snapshot would give the redone object a
        // fresh identity and orphan its animation — and the user would see an
        // undo followed by a redo silently lose their keys.
        let (mut doc, _) = doc_with(1);
        let snapshot = doc.clone();

        let added = doc.add_object(Object::new("Added", ObjectData::Empty));
        let uid = doc.object_uid(added).expect("an identity");

        // Undo, then redo the same creation.
        doc = snapshot;
        let redone = doc.add_object(Object::new("Added", ObjectData::Empty));
        assert_eq!(
            doc.object_uid(redone),
            Some(uid),
            "redoing a creation should reach the same object"
        );
    }

    #[test]
    fn objects_and_meshes_number_separately() {
        // One counter per kind keeps the numbers small enough for a person to
        // match a curve to its target by eye in a scene file. `DatablockKind`
        // is what stops object 1 and mesh 1 being confused, and it is carried
        // in the path rather than in the id.
        let (doc, ids) = doc_with(1);
        let object = doc.object_uid(ids[0]).expect("an identity");
        let mesh = doc
            .object(ids[0])
            .and_then(|o| o.mesh())
            .and_then(|m| doc.mesh_uid(m))
            .expect("an identity");
        assert_eq!(object, Uid::FIRST);
        assert_eq!(mesh, Uid::FIRST);
    }

    #[test]
    fn a_restored_identity_pushes_the_counter_past_it() {
        // What a loader needs. A file holding ids 1, 2 and 40 must not have the
        // next new object collide with 40 — including the case a naive "count
        // what we loaded" gets wrong, where the file skipped numbers because
        // objects were deleted before it was saved.
        let mut doc = Document::new();
        doc.restore_object(Object::new("A", ObjectData::Empty), Uid::from_raw(1));
        doc.restore_object(Object::new("B", ObjectData::Empty), Uid::from_raw(40));
        let next = doc.add_object(Object::new("C", ObjectData::Empty));
        assert_eq!(doc.object_uid(next), Some(Uid::from_raw(41)));

        // And restoring out of order does not walk the counter backwards.
        let mut doc = Document::new();
        doc.restore_object(Object::new("A", ObjectData::Empty), Uid::from_raw(40));
        doc.restore_object(Object::new("B", ObjectData::Empty), Uid::from_raw(1));
        let next = doc.add_object(Object::new("C", ObjectData::Empty));
        assert_eq!(doc.object_uid(next), Some(Uid::from_raw(41)));
    }

    #[test]
    fn nothing_in_a_document_holds_the_unassigned_identity() {
        // The invariant `object_by_uid` relies on instead of a guard. An object
        // holds `Uid::NONE` between `Object::new` and being added, and a
        // hand-edited file can ask for it back — so the restore path issues one
        // rather than storing nothing, and every lookup is spared a branch it
        // would otherwise carry forever for the sake of one bad file.
        let (mut doc, _) = doc_with(2);
        assert!(Object::new("Loose", ObjectData::Empty).uid.is_none());

        let restored =
            doc.restore_object(Object::new("FromABadFile", ObjectData::Empty), Uid::NONE);
        assert!(
            doc.object_uid(restored).is_some_and(|u| !u.is_none()),
            "restoring nothing stored nothing"
        );
        let mesh = doc.restore_mesh(primitives::cube(1.0), Uid::NONE);
        assert!(doc.mesh_uid(mesh).is_some_and(|u| !u.is_none()));

        for (_, object) in doc.objects() {
            assert!(!object.uid.is_none(), "{} has no identity", object.name);
        }
        for (id, _) in doc.meshes() {
            assert!(doc.mesh_uid(id).is_some_and(|u| !u.is_none()));
        }

        // And so the unassigned id finds nothing, without being asked about.
        assert_eq!(doc.object_by_uid(Uid::NONE), None);
        assert_eq!(doc.mesh_by_uid(Uid::NONE), None);
    }
}
