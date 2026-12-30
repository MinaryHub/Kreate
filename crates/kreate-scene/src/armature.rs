//! Armatures: bones at rest, and the pose an object holds them in.
//!
//! §2.4's model, Blender's in shape. The **armature** is a datablock — the
//! bones as they were built, their hierarchy and their rest placement — and
//! the **pose** is on the object, because two characters sharing one skeleton
//! stand differently. A bone's pose is a transform *relative to its rest*, in
//! the bone's own axes, so the identity pose is the skeleton as built and
//! "clear the pose" is setting every transform back to the identity.
//!
//! # A bone's axes
//!
//! Blender's: the bone's Y runs from its head to its tail, and the roll turns
//! X and Z about that. Rotating a bone about its own Y twists it; about X bends
//! it forward. That is the convention every rig tutorial, every exported
//! animation and every animator's hands assume, and a different one would make
//! each of those translate.
//!
//! # Where the numbers live
//!
//! Heads and tails are in the armature object's space. A pose is evaluated
//! into matrices in that same space by [`posed`]; the object's world transform
//! goes on top, as it does for a mesh's vertices.

use kreate_math::{DAffine3, DMat3, DQuat, DTransform, DVec3};
use kreate_reflect::Uid;

use crate::document::Linkage;

/// The other side's name for a sided one — `Arm.L` → `Arm.R`, `hand_l` →
/// `hand_r`, `L_foot` → `R_foot`, `mixamorig:LeftArm` → `mixamorig:RightArm`
/// — and `None` for a name that says no side: a spine is its own mirror.
pub fn mirrored_name(name: &str) -> Option<String> {
    for (a, b) in [
        (".L", ".R"),
        ("_L", "_R"),
        ("-L", "-R"),
        (".l", ".r"),
        ("_l", "_r"),
        ("-l", "-r"),
    ] {
        if let Some(stem) = name.strip_suffix(a) {
            return Some(format!("{stem}{b}"));
        }
        if let Some(stem) = name.strip_suffix(b) {
            return Some(format!("{stem}{a}"));
        }
    }
    for (a, b) in [("L_", "R_"), ("L.", "R."), ("l_", "r_")] {
        if let Some(rest) = name.strip_prefix(a) {
            return Some(format!("{b}{rest}"));
        }
        if let Some(rest) = name.strip_prefix(b) {
            return Some(format!("{a}{rest}"));
        }
    }
    for (a, b) in [("Left", "Right"), ("left", "right"), ("LEFT", "RIGHT")] {
        if name.contains(a) {
            return Some(name.replacen(a, b, 1));
        }
        if name.contains(b) {
            return Some(name.replacen(b, a, 1));
        }
    }
    None
}

/// One bone at rest.
#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub name: String,
    /// Index into [`Armature::bones`]. Always an earlier bone, which
    /// [`Armature::add_bone`] keeps true and makes evaluation one pass.
    pub parent: Option<usize>,
    /// Armature space.
    pub head: DVec3,
    pub tail: DVec3,
    /// Radians about the bone's own Y.
    pub roll: f64,
    /// Whether its head is its parent's tail. Kept true by every edit: moving
    /// the parent's tail moves this head, and the other way round — Blender's
    /// Connected, what a chain extruded with `E` is.
    pub connected: bool,
    /// Whether this bone deforms bound meshes and is exported as a skin joint.
    /// Turn off for IK targets, pole targets, and control/mechanism bones.
    pub deform: bool,
    /// Edit-mode selection of the two ends. On the skeleton rather than the
    /// object because it is the skeleton being edited, as Blender keeps it.
    /// A connected bone's head is its parent's tail, and its flag follows.
    pub select_head: bool,
    pub select_tail: bool,
    /// What stands for the bone where it is posed: a control is told from
    /// the bones it moves by its shape.
    pub shape: BoneShape,
    /// How large that shape is, in the bone's own lengths.
    pub shape_size: f64,
    /// The group it is in, by name; empty for none. See
    /// [`Armature::groups`].
    pub group: String,
}

/// What is drawn for a bone in place of the bone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoneShape {
    /// As the armature draws its bones.
    #[default]
    Bone,
    /// A ring about the bone, for what is turned.
    Circle,
    /// A square about it, for a root or a foot.
    Square,
    /// A box, for a hand's or a foot's target.
    Cube,
    /// Three rings, for what is moved.
    Sphere,
    /// A cross of three lines, for a place to look at.
    Cross,
    /// Four arrows on a plane, for what the whole thing hangs from.
    Arrows,
}

impl BoneShape {
    /// In the order the menus and the operators number them.
    pub const ALL: [Self; 7] = [
        Self::Bone,
        Self::Circle,
        Self::Square,
        Self::Cube,
        Self::Sphere,
        Self::Cross,
        Self::Arrows,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Self::Bone => "bone",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::Cube => "cube",
            Self::Sphere => "sphere",
            Self::Cross => "cross",
            Self::Arrows => "arrows",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.tag() == tag)
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as u32
    }

    /// Its lines, in the bone's own axes about its head, half a unit out;
    /// empty for a bone drawn as a bone.
    pub fn lines(self) -> Vec<Vec<DVec3>> {
        // Across the bone: its X and Z, the bone going through the middle.
        let ring = |a: DVec3, b: DVec3| -> Vec<DVec3> {
            (0..=32)
                .map(|i| {
                    let (s, c) = (i as f64 / 32.0 * std::f64::consts::TAU).sin_cos();
                    (a * c + b * s) * 0.5
                })
                .collect()
        };
        let square = |y: f64| -> Vec<DVec3> {
            [
                (-0.5, -0.5),
                (0.5, -0.5),
                (0.5, 0.5),
                (-0.5, 0.5),
                (-0.5, -0.5),
            ]
            .map(|(x, z)| DVec3::new(x, y, z))
            .to_vec()
        };
        match self {
            Self::Bone => Vec::new(),
            Self::Circle => vec![ring(DVec3::X, DVec3::Z)],
            Self::Square => vec![square(0.0)],
            Self::Cube => {
                let mut lines = vec![square(-0.5), square(0.5)];
                lines.extend(
                    [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
                        .map(|(x, z)| vec![DVec3::new(x, -0.5, z), DVec3::new(x, 0.5, z)]),
                );
                lines
            }
            Self::Sphere => vec![
                ring(DVec3::X, DVec3::Z),
                ring(DVec3::X, DVec3::Y),
                ring(DVec3::Y, DVec3::Z),
            ],
            Self::Cross => [DVec3::X, DVec3::Y, DVec3::Z]
                .map(|a| vec![a * -0.5, a * 0.5])
                .to_vec(),
            Self::Arrows => {
                // Round the four heads and back along the shafts, one line.
                let (w, h) = (0.08, 0.18);
                let arm = [
                    (w, w),
                    (w, 0.5 - h),
                    (h, 0.5 - h),
                    (0.0, 0.5),
                    (-h, 0.5 - h),
                    (-w, 0.5 - h),
                    (-w, w),
                ];
                let mut line: Vec<DVec3> = Vec::new();
                for turn in 0..4 {
                    let (s, c) = (turn as f64 * std::f64::consts::FRAC_PI_2).sin_cos();
                    line.extend(arm.map(|(x, z)| DVec3::new(x * c - z * s, 0.0, x * s + z * c)));
                }
                line.push(line[0]);
                vec![line]
            }
        }
    }
}

impl Bone {
    /// The lines it is drawn with instead of a bone, in its own axes about its
    /// head; empty where it is drawn as one.
    pub fn outline(&self) -> Vec<Vec<DVec3>> {
        let size = self.length() * self.shape_size;
        let mut lines = self.shape.lines();
        lines.iter_mut().flatten().for_each(|p| *p *= size);
        lines
    }
}

/// Bones that belong together, by a colour and to be put out of the way:
/// the fingers while the arms are posed.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneGroup {
    pub name: String,
    /// Its bones' colour, as it looks on the screen.
    pub color: [f32; 3],
    /// Off, its bones are neither drawn nor picked.
    pub visible: bool,
}

/// A pose kept to be used again: a fist, a smile, the pass of a walk.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryPose {
    pub name: String,
    /// The bones it holds, by name, each as it is turned from its rest.
    pub bones: Vec<(String, DTransform)>,
}

impl Default for Bone {
    fn default() -> Self {
        Self {
            name: String::new(),
            parent: None,
            head: DVec3::ZERO,
            tail: DVec3::ZERO,
            roll: 0.0,
            connected: false,
            deform: true,
            select_head: false,
            select_tail: false,
            shape: BoneShape::Bone,
            shape_size: 1.0,
            group: String::new(),
        }
    }
}

impl Bone {
    pub fn length(&self) -> f64 {
        (self.tail - self.head).length()
    }

    /// The bone's rest frame in armature space: origin at the head, Y along
    /// the bone, X and Z turned by the roll.
    ///
    /// Blender's construction: the rotation that takes Y to the bone's
    /// direction by the shortest arc, then the roll about the bone. Pointing
    /// straight down is the one direction with no shortest arc; it is a half
    /// turn about Z, which is what Blender picks.
    pub fn rest(&self) -> DAffine3 {
        let dir = (self.tail - self.head).normalize_or_zero();
        let align = if dir == DVec3::ZERO {
            DQuat::IDENTITY
        } else if dir.dot(DVec3::Y) < -1.0 + 1e-12 {
            DQuat::from_rotation_z(std::f64::consts::PI)
        } else {
            DQuat::from_rotation_arc(DVec3::Y, dir)
        };
        let rotation = align * DQuat::from_rotation_y(self.roll);
        DAffine3::from_rotation_translation(rotation, self.head)
    }
}

/// A skeleton: bones and their hierarchy, as built.
#[derive(Clone, Debug, PartialEq)]
pub struct Armature {
    pub name: String,
    pub linkage: Linkage,
    /// Assigned by the document. See [`Uid`].
    pub uid: Uid,
    /// Parents before children.
    pub bones: Vec<Bone>,
    /// Drawn over everything, so a skeleton inside its mesh can be seen and
    /// picked — Blender's In Front.
    pub in_front: bool,
    /// How the bones are drawn.
    pub display: BoneDisplay,
    /// The groups its bones can be in, in the order they are listed.
    pub groups: Vec<BoneGroup>,
    /// The poses kept for it, in the order they are listed.
    pub poses: Vec<LibraryPose>,
}

/// How an armature's bones are drawn: Blender's first two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoneDisplay {
    /// A diamond a tenth of the way up, joined to both ends.
    #[default]
    Octahedral,
    /// A line from head to tail, for when the diamonds are in the way.
    Stick,
}

impl Armature {
    /// An armature with one bone standing a unit tall at the origin — what
    /// Blender's Add ▸ Armature makes.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            linkage: Linkage::Local,
            uid: Uid::NONE,
            bones: vec![Bone {
                name: "Bone".into(),
                parent: None,
                head: DVec3::ZERO,
                tail: DVec3::Z,
                ..Bone::default()
            }],
            in_front: false,
            display: BoneDisplay::Octahedral,
            groups: Vec::new(),
            poses: Vec::new(),
        }
    }

    /// The group bone `i` is in.
    pub fn group_of(&self, i: usize) -> Option<&BoneGroup> {
        let group = &self.bones.get(i)?.group;
        self.groups
            .iter()
            .find(|g| !group.is_empty() && g.name == *group)
    }

    /// Whether bone `i` is drawn and can be picked where it is posed.
    pub fn is_shown(&self, i: usize) -> bool {
        self.group_of(i).is_none_or(|g| g.visible)
    }

    /// Puts parents before children again after a parent changed, keeping
    /// every other bone in its order. `None` when the parents loop, which an
    /// edit must refuse before it gets here.
    pub fn sort_parents_first(&mut self) -> Option<()> {
        let n = self.bones.len();
        let mut order: Vec<usize> = Vec::with_capacity(n);
        let mut placed = vec![false; n];
        while order.len() < n {
            let before = order.len();
            for i in 0..n {
                if !placed[i] && self.bones[i].parent.is_none_or(|p| placed[p]) {
                    placed[i] = true;
                    order.push(i);
                }
            }
            if order.len() == before {
                return None;
            }
        }
        let mut new_index = vec![0; n];
        for (k, &i) in order.iter().enumerate() {
            new_index[i] = k;
        }
        self.bones = order
            .iter()
            .map(|&i| {
                let mut b = self.bones[i].clone();
                b.parent = b.parent.map(|p| new_index[p]);
                b
            })
            .collect();
        Some(())
    }

    /// Adds a bone and returns its index. A parent that is not an earlier
    /// bone is dropped rather than stored: an index pointing forwards, or at
    /// nothing, is how a hierarchy comes to loop.
    pub fn add_bone(&mut self, mut bone: Bone) -> usize {
        if bone.parent.is_some_and(|p| p >= self.bones.len()) {
            bone.parent = None;
        }
        if bone.parent.is_none() {
            bone.connected = false;
        }
        self.bones.push(bone);
        self.bones.len() - 1
    }

    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    /// A name no bone has yet: `base`, then `base.001` and on, as Blender
    /// numbers them.
    pub fn unique_name(&self, base: &str) -> String {
        if self.bone_index(base).is_none() {
            return base.to_string();
        }
        // The number is Blender's, and is replaced rather than stacked:
        // extruding from `Bone.001` makes `Bone.002`, not `Bone.001.001`.
        let base = match base.rsplit_once('.') {
            Some((stem, n)) if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) => stem,
            _ => base,
        };
        (1..)
            .map(|i| format!("{base}.{i:03}"))
            .find(|n| self.bone_index(n).is_none())
            .expect("the names run out after the integers do")
    }
}

impl Armature {
    /// Whether the bone's head is selected, a connected head answering for
    /// its parent's tail.
    pub fn head_selected(&self, i: usize) -> bool {
        let b = &self.bones[i];
        match (b.connected, b.parent) {
            (true, Some(p)) => self.bones[p].select_tail,
            _ => b.select_head,
        }
    }

    /// Whether the whole bone is selected: both ends.
    pub fn bone_selected(&self, i: usize) -> bool {
        self.head_selected(i) && self.bones[i].select_tail
    }

    /// Sets a head's selection — its parent's tail, if connected.
    pub fn set_head_selected(&mut self, i: usize, selected: bool) {
        match (self.bones[i].connected, self.bones[i].parent) {
            (true, Some(p)) => self.bones[p].select_tail = selected,
            _ => self.bones[i].select_head = selected,
        }
    }

    /// Puts every connected head back on its parent's tail, parents first.
    pub fn reconnect(&mut self) {
        for i in 0..self.bones.len() {
            if let (true, Some(p)) = (self.bones[i].connected, self.bones[i].parent) {
                self.bones[i].head = self.bones[p].tail;
            }
        }
    }

    /// Takes bones out, their children going to the removed bone's parent,
    /// no longer connected — the joint they were connected at is gone.
    pub fn remove_bones(&mut self, remove: &[bool]) {
        let n = self.bones.len();
        // Where each old index lands, and each removed bone's surviving
        // ancestor, resolved parents first.
        let mut next = 0;
        let new_index: Vec<Option<usize>> = (0..n)
            .map(|i| {
                (!remove.get(i).copied().unwrap_or(false)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        let mut heir: Vec<Option<usize>> = vec![None; n];
        for i in 0..n {
            heir[i] = match new_index[i] {
                Some(k) => Some(k),
                None => self.bones[i].parent.and_then(|p| heir[p]),
            };
        }
        let mut kept = Vec::with_capacity(next);
        for (i, bone) in self.bones.iter().enumerate() {
            if new_index[i].is_none() {
                continue;
            }
            let mut b = bone.clone();
            match b.parent {
                Some(p) if new_index[p].is_none() => {
                    b.parent = heir[p];
                    b.connected = false;
                }
                Some(p) => b.parent = new_index[p],
                None => {}
            }
            kept.push(b);
        }
        self.bones = kept;
    }
}

/// One bone's pose on one object.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseBone {
    /// The bone it moves, by name — Blender's rule, and what makes a pose
    /// survive a bone being added before it.
    pub name: String,
    /// Relative to the bone's rest, in its own axes.
    pub transform: DTransform,
    pub selected: bool,
    /// The angles it is turned by, for a bone that is keyed as angles about
    /// X, then Y, then Z; `None` for one keyed as a quaternion, which is what
    /// a bone is until somebody asks. The turn itself is `transform`'s, and
    /// may have been set since without these: see [`PoseBone::angles`].
    pub euler: Option<DVec3>,
}

impl PoseBone {
    /// The angles of its turn: those it was given, while they say it still,
    /// and else the ones nearest to them.
    pub fn angles(&self) -> DVec3 {
        crate::animation::nearest_euler(self.transform.rotation, self.euler.unwrap_or(DVec3::ZERO))
    }
}

/// Which part of what holds a bone a curve switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigPart {
    /// Its inverse kinematics.
    Ik,
    /// Which of the bone's own constraints, in the stack's order.
    Constraint(usize),
}

/// How an object holds its armature's bones.
///
/// Sparse: a bone with no entry is at rest and unselected. Most bones of most
/// rigs are at rest most of the time, and a new bone needs no entry to exist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose {
    pub bones: Vec<PoseBone>,
    /// The bone the header and the sidebar show, by name.
    pub active: Option<String>,
    /// Inverse kinematics on this pose's bones, applied after the bones' own
    /// transforms, in order.
    pub ik: Vec<IkConstraint>,
    /// Bone constraints, applied after the IK, in order: Blender's Bone
    /// Constraints stack, flattened across bones.
    pub constraints: Vec<BoneConstraint>,
}

/// What a bone constraint does. Copies and the track read the target bone;
/// a limit reads nothing but the bone itself.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstraintKind {
    /// The target's head, in armature space.
    CopyLocation,
    /// The target's orientation, in armature space.
    CopyRotation,
    /// The target's scale.
    CopyScale,
    /// Turned about its head, the shortest way, until it points at the
    /// target's head: Blender's Damped Track on the bone's Y axis.
    DampedTrack,
    /// Its own rotation, as XYZ Euler angles relative to where its parent
    /// carries its rest, held between `min` and `max` (radians).
    LimitRotation { min: DVec3, max: DVec3 },
    /// Its own offset from where its parent carries its rest, in its rest's
    /// axes, held between `min` and `max` (metres): a slider's travel.
    LimitLocation { min: DVec3, max: DVec3 },
    /// Copies the target's full location, rotation, and scale.
    CopyTransforms,
    /// Dynamic parenting: follows the target's movement relative to rest
    /// (picking up a prop or switching hand space mid-shot).
    ChildOf,
}

impl ConstraintKind {
    /// Every kind, in the order the menus and the operators number them.
    pub const NAMES: [&'static str; 8] = [
        "copy_location",
        "copy_rotation",
        "copy_scale",
        "damped_track",
        "limit_rotation",
        "limit_location",
        "copy_transforms",
        "child_of",
    ];

    pub fn index(&self) -> u32 {
        match self {
            Self::CopyLocation => 0,
            Self::CopyRotation => 1,
            Self::CopyScale => 2,
            Self::DampedTrack => 3,
            Self::LimitRotation { .. } => 4,
            Self::LimitLocation { .. } => 5,
            Self::CopyTransforms => 6,
            Self::ChildOf => 7,
        }
    }

    /// The kind numbered `index`, a limit starting with no limit at all.
    pub fn from_index(index: u32) -> Option<Self> {
        let full = DVec3::splat(std::f64::consts::PI);
        Some(match index {
            0 => Self::CopyLocation,
            1 => Self::CopyRotation,
            2 => Self::CopyScale,
            3 => Self::DampedTrack,
            4 => Self::LimitRotation {
                min: -full,
                max: full,
            },
            // A kilometre each way: no limit a model will meet, and a number
            // a file can hold, which infinity is not.
            5 => Self::LimitLocation {
                min: DVec3::splat(-1000.0),
                max: DVec3::splat(1000.0),
            },
            6 => Self::CopyTransforms,
            7 => Self::ChildOf,
            _ => return None,
        })
    }

    /// Whether it reads another bone.
    pub fn has_target(&self) -> bool {
        !matches!(
            self,
            Self::LimitRotation { .. } | Self::LimitLocation { .. }
        )
    }
}

/// One constraint on one bone of a pose.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneConstraint {
    pub bone: String,
    pub kind: ConstraintKind,
    /// The bone it reads, by name. Unused by a limit or when `target_object`
    /// points directly at an external scene object.
    pub target: String,
    /// Optional external scene object target (`Uid`), allowing constraints
    /// such as `ChildOf` or `CopyTransforms` to track props outside the rig.
    pub target_object: Option<kreate_reflect::Uid>,
    /// How much of the constraint's answer the bone takes, 0 to 1.
    pub influence: f64,
    pub enabled: bool,
}

/// Blender's IK constraint: the tip of `bone` reaches for the head of
/// `target`, turning `bone` and the `chain` bones above it (all the way to
/// the root when `chain` is zero). Both by name, as the pose is.
#[derive(Clone, Debug, PartialEq)]
pub struct IkConstraint {
    pub bone: String,
    pub target: String,
    pub chain: u32,
    pub enabled: bool,
    /// How much of the reach the chain takes, 0 to 1: from where the bones'
    /// own keys have it to where the target is. What takes a hand from
    /// swinging with the arm to holding on to a rail.
    pub influence: f64,
    /// The pole: a bone whose head the chain's first joint — the elbow, the
    /// knee — bends towards. Empty for none, and the chain bends however its
    /// rest pose leans.
    pub pole: String,
}

impl Pose {
    pub fn get(&self, name: &str) -> Option<&PoseBone> {
        self.bones.iter().find(|b| b.name == name)
    }

    /// The entry for `name`, made at rest if there was none.
    pub fn entry(&mut self, name: &str) -> &mut PoseBone {
        match self.bones.iter().position(|b| b.name == name) {
            Some(i) => &mut self.bones[i],
            None => {
                self.bones.push(PoseBone {
                    name: name.into(),
                    transform: DTransform::IDENTITY,
                    selected: false,
                    euler: None,
                });
                self.bones.last_mut().expect("just pushed")
            }
        }
    }

    pub fn transform(&self, name: &str) -> DTransform {
        self.get(name)
            .map(|b| b.transform)
            .unwrap_or(DTransform::IDENTITY)
    }

    pub fn is_selected(&self, name: &str) -> bool {
        self.get(name).is_some_and(|b| b.selected)
    }

    /// Whether bone `name` is keyed as angles.
    pub fn is_euler(&self, name: &str) -> bool {
        self.get(name).is_some_and(|b| b.euler.is_some())
    }

    /// The influence and the switch of what holds `bone` there.
    fn rig(&self, bone: &str, part: RigPart) -> Option<(f64, bool)> {
        match part {
            RigPart::Ik => {
                let ik = self.ik.iter().find(|c| c.bone == bone)?;
                Some((ik.influence, ik.enabled))
            }
            RigPart::Constraint(k) => {
                let c = self.constraints.iter().filter(|c| c.bone == bone).nth(k)?;
                Some((c.influence, c.enabled))
            }
        }
    }

    /// `influence`, or `enabled` as 0 or 1, of what holds `bone` there.
    pub fn rig_value(&self, bone: &str, part: RigPart, property: &str) -> Option<f64> {
        let (influence, enabled) = self.rig(bone, part)?;
        match property {
            "influence" => Some(influence),
            "enabled" => Some(f64::from(u8::from(enabled))),
            _ => None,
        }
    }

    /// Sets what [`Pose::rig_value`] reads; nothing happens where there is no
    /// such part.
    pub fn set_rig_value(&mut self, bone: &str, part: RigPart, property: &str, value: f64) {
        let (influence, enabled) = match part {
            RigPart::Ik => match self.ik.iter_mut().find(|c| c.bone == bone) {
                Some(ik) => (&mut ik.influence, &mut ik.enabled),
                None => return,
            },
            RigPart::Constraint(k) => {
                let mut own = self.constraints.iter_mut().filter(|c| c.bone == bone);
                match own.nth(k) {
                    Some(c) => (&mut c.influence, &mut c.enabled),
                    None => return,
                }
            }
        };
        match property {
            "influence" => *influence = value.clamp(0.0, 1.0),
            "enabled" => *enabled = value >= 0.5,
            _ => {}
        }
    }

    /// Which of its bone's own constraints the one at `index` in the stack
    /// is.
    pub fn own_index(&self, index: usize) -> Option<usize> {
        let bone = &self.constraints.get(index)?.bone;
        let before = self.constraints[..index].iter();
        Some(before.filter(|c| c.bone == *bone).count())
    }
}

/// Every bone's posed frame, in armature space, in bone order.
///
/// A bone's frame is its parent's posed frame, then where it sits on the parent
/// at rest, then its own pose: `P_parent · (R_parent⁻¹ · R) · L`. For a root
/// the parent is the armature itself: `R · L`.
pub fn posed(armature: &Armature, pose: &Pose) -> Vec<DAffine3> {
    posed_with_targets(armature, pose, &|_| None)
}

/// Like [`posed`], additionally resolving constraints that target external
/// scene objects (`target_object`) into armature space via `resolve_object`.
pub fn posed_with_targets(
    armature: &Armature,
    pose: &Pose,
    resolve_object: &dyn Fn(kreate_reflect::Uid) -> Option<DAffine3>,
) -> Vec<DAffine3> {
    let mut frames = posed_fk(armature, pose);
    for ik in pose.ik.iter().filter(|c| c.enabled && c.influence > 0.0) {
        solve_ik(armature, pose, &mut frames, ik);
    }
    for c in pose.constraints.iter().filter(|c| c.enabled) {
        apply_constraint(armature, &mut frames, c, resolve_object);
    }
    frames
}

/// One bone constraint, applied to the frames as they stand. The bones below
/// the constrained one are carried along rigidly, so what a constraint or an
/// IK solve earlier did to them is kept.
fn apply_constraint(
    armature: &Armature,
    frames: &mut [DAffine3],
    c: &BoneConstraint,
    resolve_object: &dyn Fn(kreate_reflect::Uid) -> Option<DAffine3>,
) {
    let Some(i) = armature.bone_index(&c.bone) else {
        return;
    };
    let t = c.influence.clamp(0.0, 1.0);
    if t == 0.0 {
        return;
    }
    // Resolve target frame (and rest frame for ChildOf): prefer an external
    // object target when set, otherwise another bone in the same armature.
    let target_pair: Option<(DAffine3, DAffine3)> = if let Some(uid) = c.target_object {
        resolve_object(uid).map(|m| (m, DAffine3::IDENTITY))
    } else {
        armature
            .bone_index(&c.target)
            .filter(|&j| j != i)
            .map(|j| (frames[j], armature.bones[j].rest()))
    };
    if c.kind.has_target() && target_pair.is_none() {
        return;
    }
    let before = frames[i];
    let (scale, rotation, translation) = before.to_scale_rotation_translation();
    let after = match &c.kind {
        ConstraintKind::CopyLocation => {
            let goal = target_pair.expect("checked").0.translation;
            DAffine3::from_scale_rotation_translation(scale, rotation, translation.lerp(goal, t))
        }
        ConstraintKind::CopyRotation => {
            let (_, goal, _) = target_pair
                .expect("checked")
                .0
                .to_scale_rotation_translation();
            DAffine3::from_scale_rotation_translation(scale, rotation.slerp(goal, t), translation)
        }
        ConstraintKind::CopyScale => {
            let (goal, _, _) = target_pair
                .expect("checked")
                .0
                .to_scale_rotation_translation();
            DAffine3::from_scale_rotation_translation(scale.lerp(goal, t), rotation, translation)
        }
        ConstraintKind::CopyTransforms => {
            let (gs, gr, gt) = target_pair
                .expect("checked")
                .0
                .to_scale_rotation_translation();
            DAffine3::from_scale_rotation_translation(
                scale.lerp(gs, t),
                rotation.slerp(gr, t),
                translation.lerp(gt, t),
            )
        }
        ConstraintKind::ChildOf => {
            let (target_posed, target_rest) = target_pair.expect("checked");
            let delta = target_posed * target_rest.inverse();
            let carried = delta * before;
            let (gs, gr, gt) = carried.to_scale_rotation_translation();
            DAffine3::from_scale_rotation_translation(
                scale.lerp(gs, t),
                rotation.slerp(gr, t),
                translation.lerp(gt, t),
            )
        }
        ConstraintKind::DampedTrack => {
            let to = target_pair.expect("checked").0.translation - translation;
            let along = before.matrix3.mul_vec3(DVec3::Y);
            if to.length_squared() < 1e-18 || along.length_squared() < 1e-18 {
                return;
            }
            let turn = DQuat::IDENTITY.slerp(
                DQuat::from_rotation_arc(along.normalize(), to.normalize()),
                t,
            );
            DAffine3::from_translation(translation)
                * DAffine3::from_quat(turn)
                * DAffine3::from_translation(-translation)
                * before
        }
        ConstraintKind::LimitLocation { min, max } => {
            let base = pose_base(armature, frames, i);
            let local = base.inverse() * before;
            let (s, r, tr) = local.to_scale_rotation_translation();
            let held = tr.clamp(*min, max.max(*min));
            base * DAffine3::from_scale_rotation_translation(s, r, tr.lerp(held, t))
        }
        ConstraintKind::LimitRotation { min, max } => {
            let base = pose_base(armature, frames, i);
            let local = base.inverse() * before;
            let (s, r, tr) = local.to_scale_rotation_translation();
            let most = max.max(*min);
            // The angles nearest the middle of what is allowed: a turn that
            // can be said within the limits is within them.
            let euler = crate::animation::nearest_euler(r, (*min + most) * 0.5);
            let held = crate::animation::from_euler(euler.clamp(*min, most));
            base * DAffine3::from_scale_rotation_translation(s, r.slerp(held, t), tr)
        }
    };
    frames[i] = after;
    // The bones hanging below follow it.
    let carry = after * before.inverse();
    let mut moved = vec![false; armature.bones.len()];
    moved[i] = true;
    for (j, bone) in armature.bones.iter().enumerate().skip(i + 1) {
        if bone.parent.is_some_and(|p| moved[p]) {
            frames[j] = carry * frames[j];
            moved[j] = true;
        }
    }
}

/// The frames from the bones' own transforms alone, before any constraint.
pub fn posed_fk(armature: &Armature, pose: &Pose) -> Vec<DAffine3> {
    let mut out: Vec<DAffine3> = Vec::with_capacity(armature.bones.len());
    for bone in &armature.bones {
        let rest = bone.rest();
        let local = pose.transform(&bone.name).to_affine();
        let frame = match bone
            .parent
            .and_then(|p| Some((out.get(p)?, armature.bones.get(p)?)))
        {
            Some((parent_posed, parent)) => *parent_posed * parent.rest().inverse() * rest * local,
            None => rest * local,
        };
        out.push(frame);
    }
    out
}

/// How many passes the solver makes at most, and how close is close enough —
/// a hundred-thousandth of the chain's length.
const IK_PASSES: usize = 32;
const IK_CLOSE: f64 = 1e-5;

/// Turns the chain ending at `ik.bone` so its tip reaches the target's head
/// (cyclic coordinate descent: each bone in turn, from the tip up, turned
/// about its head to point the tip at the target), then carries every bone
/// hanging below the chain along with it.
fn solve_ik(armature: &Armature, pose: &Pose, frames: &mut [DAffine3], ik: &IkConstraint) {
    let (Some(tip_bone), Some(target)) = (
        armature.bone_index(&ik.bone),
        armature.bone_index(&ik.target),
    ) else {
        return;
    };
    // The chain, tip first. A target inside its own chain would chase itself.
    let mut chain = vec![tip_bone];
    while ik.chain == 0 || chain.len() < ik.chain as usize {
        match armature.bones[*chain.last().expect("not empty")].parent {
            Some(p) => chain.push(p),
            None => break,
        }
    }
    if chain.contains(&target) || is_ancestor(armature, tip_bone, target) {
        return;
    }
    // Where the chain's bones have it by themselves, for a reach that is
    // only part of the way.
    let own: Vec<DAffine3> = match ik.influence < 1.0 {
        true => frames.to_vec(),
        false => Vec::new(),
    };
    let goal = frames[target].translation;
    let length = armature.bones[tip_bone].length();
    let tip = |frames: &[DAffine3]| frames[tip_bone].transform_point3(DVec3::Y * length);
    let reach: f64 = chain
        .iter()
        .map(|b| armature.bones[*b].length())
        .sum::<f64>()
        .max(1e-9);
    let freedoms: Vec<Freedom> = chain
        .iter()
        .map(|b| freedom(pose, &armature.bones[*b].name))
        .collect();
    let all_free = freedoms.iter().all(|f| *f == Freedom::Free);
    // A straight chain with the goal on its own line gives the solver no
    // side to bend to: every bone already points at it. Bend the first
    // joint a little first — towards the pole when there is one. Not for a
    // chain of hinges: tipping it off the line would turn them about axes
    // they do not have, and a hinge bends to its own side anyway.
    if chain.len() >= 2 && all_free {
        let root = frames[*chain.last().expect("not empty")].translation;
        let line = (tip(frames) - root).normalize_or_zero();
        let off_line = |p: DVec3| (p - root).cross(line).length();
        let straight = chain
            .iter()
            .all(|b| off_line(frames[*b].translation) < 1e-6 * reach);
        if line != DVec3::ZERO && straight && off_line(goal) < 1e-6 * reach {
            let side = armature
                .bone_index(&ik.pole)
                .map(|p| frames[p].translation - root)
                .map(|v| v - line * v.dot(line))
                .filter(|v| v.length_squared() > 1e-18)
                .unwrap_or_else(|| line.any_orthonormal_vector());
            let axis = side.normalize().cross(line).normalize_or_zero();
            // The whole chain tipped off the line about its root: the
            // solver then has a side to fold the joints back from.
            let about = DAffine3::from_translation(root)
                * DAffine3::from_quat(DQuat::from_axis_angle(axis, -0.2))
                * DAffine3::from_translation(-root);
            for &c in &chain {
                frames[c] = about * frames[c];
            }
        }
    }
    for _ in 0..IK_PASSES {
        if tip(frames).distance(goal) < IK_CLOSE * reach {
            break;
        }
        for (k, &j) in chain.iter().enumerate() {
            let pivot = frames[j].translation;
            let (from, to) = (tip(frames) - pivot, goal - pivot);
            if from.length_squared() < 1e-18 || to.length_squared() < 1e-18 {
                continue;
            }
            let turn = match freedoms[k] {
                Freedom::Locked => continue,
                Freedom::Free => DQuat::from_rotation_arc(from.normalize(), to.normalize()),
                // About the hinge alone, and only as far as its limits: the
                // tip's and the goal's directions seen along the axis, the
                // turn between them added to where the hinge stands, held.
                Freedom::Hinge { min, max } => {
                    let axis = frames[j].matrix3.mul_vec3(DVec3::Z).normalize_or_zero();
                    let (f, g) = (from - axis * from.dot(axis), to - axis * to.dot(axis));
                    if axis == DVec3::ZERO
                        || f.length_squared() < 1e-18
                        || g.length_squared() < 1e-18
                    {
                        continue;
                    }
                    let delta = f.cross(g).dot(axis).atan2(f.dot(g));
                    let base = pose_base(armature, frames, j);
                    let (_, r, _) = (base.inverse() * frames[j]).to_scale_rotation_translation();
                    let now = twist_about_z(r);
                    let next = (now + delta).clamp(min, max);
                    DQuat::from_axis_angle(axis, next - now)
                }
            };
            let about = DAffine3::from_translation(pivot)
                * DAffine3::from_quat(turn)
                * DAffine3::from_translation(-pivot);
            // Bone `j` and the chain below it, which hang from it.
            for &c in &chain[..=k] {
                frames[c] = about * frames[c];
            }
        }
    }
    // The pole: the whole chain turned about the line from its root to the
    // goal until its first joint is on the pole's side. The tip is on that
    // line, so it stays on the goal.
    if let Some(pole) = armature.bone_index(&ik.pole).filter(|p| !chain.contains(p)) {
        if chain.len() >= 2 {
            let root = frames[*chain.last().expect("not empty")].translation;
            let joint = frames[chain[chain.len() - 2]].translation;
            let axis = (goal - root).normalize_or_zero();
            let flat = |v: DVec3| v - axis * v.dot(axis);
            let (bend, want) = (flat(joint - root), flat(frames[pole].translation - root));
            if axis != DVec3::ZERO && bend.length_squared() > 1e-18 && want.length_squared() > 1e-18
            {
                let (bend, want) = (bend.normalize(), want.normalize());
                let angle = bend.cross(want).dot(axis).atan2(bend.dot(want));
                let about = DAffine3::from_translation(root)
                    * DAffine3::from_quat(DQuat::from_axis_angle(axis, angle))
                    * DAffine3::from_translation(-root);
                for &c in &chain {
                    frames[c] = about * frames[c];
                }
            }
        }
    }
    if !own.is_empty() {
        // Each joint turned part of the way, from the root of the chain out:
        // the tip goes over in an arc, as an arm does, and no bone stretches.
        let turned = |frames: &[DAffine3], b: usize| {
            let local = pose_base(armature, frames, b).inverse() * frames[b];
            local.to_scale_rotation_translation()
        };
        let ways: Vec<_> = chain
            .iter()
            .map(|&b| (turned(&own, b), turned(frames, b)))
            .collect();
        for (&b, (from, to)) in chain.iter().zip(ways).rev() {
            let t = ik.influence;
            let local = DAffine3::from_scale_rotation_translation(
                from.0.lerp(to.0, t),
                from.1.slerp(to.1, t),
                from.2.lerp(to.2, t),
            );
            frames[b] = pose_base(armature, frames, b) * local;
        }
    }
    // Everything else hanging from the chain follows it, as the forward pass
    // would have put it — parents come before children, so one sweep.
    let mut moved = vec![false; armature.bones.len()];
    for &c in &chain {
        moved[c] = true;
    }
    for (i, bone) in armature.bones.iter().enumerate() {
        if chain.contains(&i) {
            continue;
        }
        let Some(p) = bone.parent.filter(|p| moved[*p]) else {
            continue;
        };
        let local = pose.transform(&bone.name).to_affine();
        frames[i] = frames[p] * armature.bones[p].rest().inverse() * bone.rest() * local;
        moved[i] = true;
    }
}

/// Where bone `index` would stand with its own pose at rest: its parent's
/// posed frame carrying its rest, in armature space. What a bone's pose is
/// relative to — and so what a limit holds it against.
pub fn pose_base(armature: &Armature, frames: &[DAffine3], index: usize) -> DAffine3 {
    let bone = &armature.bones[index];
    match bone
        .parent
        .and_then(|p| Some((frames.get(p)?, armature.bones.get(p)?)))
    {
        Some((parent_posed, parent)) => *parent_posed * parent.rest().inverse() * bone.rest(),
        None => bone.rest(),
    }
}

/// How far `q` turns about Z: its twist, as an angle in (-π, π]. What a
/// hinge's position is when the hinge turns about its own Z.
pub fn twist_about_z(q: DQuat) -> f64 {
    let pi = std::f64::consts::PI;
    (2.0 * q.z.atan2(q.w) + pi).rem_euclid(2.0 * pi) - pi
}

/// How a pose's limits let a bone turn, as the IK solver honours them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Freedom {
    /// Any way at all.
    Free,
    /// About its own Z only, between these angles: a Limit Rotation that
    /// holds X and Y at nothing — a robot's revolute joint.
    Hinge { min: f64, max: f64 },
    /// Not at all: every axis held at nothing.
    Locked,
}

fn freedom(pose: &Pose, bone: &str) -> Freedom {
    let held = |min: f64, max: f64| min >= -1e-9 && max <= 1e-9;
    for c in &pose.constraints {
        if !c.enabled || c.bone != bone || c.influence < 1.0 - 1e-9 {
            continue;
        }
        if let ConstraintKind::LimitRotation { min, max } = c.kind {
            let (x, y, z) = (held(min.x, max.x), held(min.y, max.y), held(min.z, max.z));
            if x && y && z {
                return Freedom::Locked;
            }
            if x && y {
                return Freedom::Hinge {
                    min: min.z,
                    max: max.z.max(min.z),
                };
            }
        }
    }
    Freedom::Free
}

/// The pose transform that puts bone `index` at `frame` (armature space),
/// given the frames of the bones before it — the inverse of one step of
/// [`posed`], and what an edit in world terms turns into.
pub fn pose_for_frame(
    armature: &Armature,
    frames: &[DAffine3],
    index: usize,
    frame: DAffine3,
) -> DTransform {
    let bone = &armature.bones[index];
    let base = match bone
        .parent
        .and_then(|p| Some((frames.get(p)?, armature.bones.get(p)?)))
    {
        Some((parent_posed, parent)) => *parent_posed * parent.rest().inverse() * bone.rest(),
        None => bone.rest(),
    };
    DTransform::from_affine(base.inverse() * frame)
}

/// Whether `ancestor` is `bone` or above it.
pub fn is_ancestor(armature: &Armature, ancestor: usize, mut bone: usize) -> bool {
    for _ in 0..=armature.bones.len() {
        if bone == ancestor {
            return true;
        }
        match armature.bones.get(bone).and_then(|b| b.parent) {
            Some(p) => bone = p,
            None => return false,
        }
    }
    false
}

/// The bone's four corners at its widest, a tenth of the way up: the points
/// Blender's octahedral bone is drawn through. Armature space, from a frame.
pub fn octahedron(frame: &DAffine3, length: f64) -> [DVec3; 6] {
    let m: DMat3 = frame.matrix3;
    let head = frame.translation;
    let y = m * DVec3::Y * length;
    let w = 0.1 * length;
    let (x, z) = (m * DVec3::X * w, m * DVec3::Z * w);
    let ring = head + y * 0.1;
    [head, ring + x, ring + z, ring - x, ring - z, head + y]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-9
    }

    fn arm() -> Armature {
        let mut a = Armature::new("Arm");
        a.bones[0].name = "Upper".into();
        a.add_bone(Bone {
            name: "Lower".into(),
            parent: Some(0),
            head: DVec3::Z,
            tail: DVec3::new(0.0, 0.0, 2.0),
            roll: 0.0,
            ..Default::default()
        });
        a
    }

    #[test]
    fn a_bones_y_runs_from_head_to_tail() {
        let b = Bone {
            name: "B".into(),
            parent: None,
            head: DVec3::new(1.0, 0.0, 0.0),
            tail: DVec3::new(1.0, 0.0, 3.0),
            roll: 0.0,
            ..Default::default()
        };
        let r = b.rest();
        assert!(close(r.translation, DVec3::new(1.0, 0.0, 0.0)));
        assert!(close(r.matrix3 * DVec3::Y, DVec3::Z));
        // Straight down, the one direction with no shortest arc.
        let down = Bone {
            tail: DVec3::new(1.0, 0.0, -2.0),
            ..b.clone()
        };
        assert!(close(down.rest().matrix3 * DVec3::Y, DVec3::NEG_Z));
        // The roll turns X about the bone.
        let rolled = Bone {
            roll: std::f64::consts::FRAC_PI_2,
            ..b
        };
        let x0 = b_x(&Bone {
            roll: 0.0,
            ..rolled.clone()
        });
        let x1 = b_x(&rolled);
        assert!(
            x0.dot(x1).abs() < 1e-9,
            "a quarter roll left X where it was"
        );
    }

    fn b_x(b: &Bone) -> DVec3 {
        b.rest().matrix3 * DVec3::X
    }

    #[test]
    fn at_rest_the_pose_is_the_skeleton_as_built() {
        let a = arm();
        let frames = posed(&a, &Pose::default());
        assert!(close(frames[1].translation, DVec3::Z));
        assert!(close(frames[1].matrix3 * DVec3::Y, DVec3::Z));
    }

    #[test]
    fn bending_a_parent_carries_its_child() {
        let a = arm();
        let mut pose = Pose::default();
        // A quarter turn about the upper bone's own X bends it over.
        pose.entry("Upper").transform.rotation =
            DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        let frames = posed(&a, &pose);
        let elbow = frames[1].translation;
        let tip = frames[1].transform_point3(DVec3::Y * a.bones[1].length());
        assert!(
            (elbow.z).abs() < 1e-9,
            "the child's head did not follow its parent's tail: {elbow:?}"
        );
        assert!((elbow.length() - 1.0).abs() < 1e-9);
        assert!(
            ((tip - elbow).length() - 1.0).abs() < 1e-9,
            "the child changed length"
        );
        assert!(
            close(tip - elbow, elbow),
            "the child did not keep pointing along its parent"
        );
    }

    #[test]
    fn a_frame_turns_back_into_the_pose_that_makes_it() {
        let a = arm();
        let mut pose = Pose::default();
        pose.entry("Upper").transform.rotation = DQuat::from_rotation_z(0.4);
        pose.entry("Lower").transform = DTransform {
            translation: DVec3::new(0.1, 0.2, 0.0),
            rotation: DQuat::from_rotation_x(0.3),
            scale: DVec3::splat(1.5),
        };
        let frames = posed(&a, &pose);
        let back = pose_for_frame(&a, &frames, 1, frames[1]);
        let want = pose.transform("Lower");
        assert!(close(back.translation, want.translation));
        assert!(back.rotation.dot(want.rotation).abs() > 1.0 - 1e-12);
        assert!(close(back.scale, want.scale));
    }

    #[test]
    fn names_are_numbered_and_parents_only_point_back() {
        let mut a = arm();
        assert_eq!(a.unique_name("Lower"), "Lower.001");
        assert_eq!(a.unique_name("Hand"), "Hand");
        // Numbered from the stem, not stacked on the number.
        a.bones[1].name = "Lower.001".into();
        assert_eq!(a.unique_name("Lower.001"), "Lower.002");
        let i = a.add_bone(Bone {
            name: "Loose".into(),
            parent: Some(99),
            head: DVec3::ZERO,
            tail: DVec3::Y,
            roll: 0.0,
            ..Default::default()
        });
        assert_eq!(a.bones[i].parent, None);
        assert!(is_ancestor(&a, 0, 1));
        assert!(!is_ancestor(&a, 1, 0));
    }

    /// The arm, a hand hanging off the forearm, and a loose IK target.
    fn rig() -> Armature {
        let mut a = arm();
        a.add_bone(Bone {
            name: "Hand".into(),
            parent: Some(1),
            head: DVec3::new(0.0, 0.0, 2.0),
            tail: DVec3::new(0.0, 0.0, 2.3),
            connected: true,
            ..Default::default()
        });
        a.add_bone(Bone {
            name: "Target".into(),
            parent: None,
            head: DVec3::new(1.2, 0.0, 0.9),
            tail: DVec3::new(1.2, 0.0, 1.2),
            ..Default::default()
        });
        a
    }

    fn constrained(kind: ConstraintKind, target: &str, influence: f64) -> BoneConstraint {
        BoneConstraint {
            bone: "Hand".into(),
            kind,
            target: target.into(),
            target_object: None,
            influence,
            enabled: true,
        }
    }

    /// A chain of four with a free bone beside it to copy from.
    fn with_target() -> Armature {
        let mut a = Armature::new("Rig");
        a.bones[0].name = "Upper".into();
        for (name, parent, from, to) in [
            ("Lower", 0, 1.0, 2.0),
            ("Hand", 1, 2.0, 2.5),
            ("Finger", 2, 2.5, 2.7),
        ] {
            a.add_bone(Bone {
                name: name.into(),
                parent: Some(parent),
                head: DVec3::new(0.0, 0.0, from),
                tail: DVec3::new(0.0, 0.0, to),
                connected: true,
                ..Default::default()
            });
        }
        a.add_bone(Bone {
            name: "Goal".into(),
            head: DVec3::new(2.0, 1.0, 0.5),
            tail: DVec3::new(2.0, 1.0, 1.5),
            ..Default::default()
        });
        a
    }

    fn goal_pose() -> Pose {
        let mut pose = Pose::default();
        pose.entry("Goal").transform.rotation =
            DQuat::from_rotation_x(0.9) * DQuat::from_rotation_z(0.4);
        pose.entry("Goal").transform.scale = DVec3::new(1.5, 0.5, 2.0);
        pose.entry("Lower").transform.rotation = DQuat::from_rotation_y(0.3);
        pose
    }

    #[test]
    fn copy_location_puts_the_head_on_the_target_and_carries_the_children() {
        let a = with_target();
        let mut pose = goal_pose();
        let free = posed(&a, &pose);
        pose.constraints
            .push(constrained(ConstraintKind::CopyLocation, "Goal", 1.0));
        let f = posed(&a, &pose);
        assert!(f[2].translation.distance(f[4].translation) < 1e-9);
        // The finger kept its place on the hand.
        let rel = |f: &[DAffine3]| f[2].inverse() * f[3];
        assert!(rel(&f).abs_diff_eq(rel(&free), 1e-9));
        // Half the influence: half the way.
        pose.constraints[0].influence = 0.5;
        let h = posed(&a, &pose);
        let half = free[2].translation.lerp(f[4].translation, 0.5);
        assert!(h[2].translation.distance(half) < 1e-9);
    }

    #[test]
    fn copy_rotation_and_scale_take_the_target_s_and_keep_the_rest() {
        let a = with_target();
        let mut pose = goal_pose();
        let free = posed(&a, &pose);
        pose.constraints
            .push(constrained(ConstraintKind::CopyRotation, "Goal", 1.0));
        let f = posed(&a, &pose);
        let (_, r, t) = f[2].to_scale_rotation_translation();
        let (_, goal, _) = f[4].to_scale_rotation_translation();
        assert!(r.angle_between(goal) < 1e-6);
        assert!(t.distance(free[2].translation) < 1e-9);
        pose.constraints[0].kind = ConstraintKind::CopyScale;
        let f = posed(&a, &pose);
        let (s, r, _) = f[2].to_scale_rotation_translation();
        assert!(s.abs_diff_eq(DVec3::new(1.5, 0.5, 2.0), 1e-6), "{s}");
        let (_, r0, _) = free[2].to_scale_rotation_translation();
        assert!(r.angle_between(r0) < 1e-6);
    }

    #[test]
    fn damped_track_points_the_bone_at_the_target() {
        let a = with_target();
        let mut pose = goal_pose();
        pose.constraints
            .push(constrained(ConstraintKind::DampedTrack, "Goal", 1.0));
        let f = posed(&a, &pose);
        let along = f[2].matrix3.mul_vec3(DVec3::Y).normalize();
        let to = (f[4].translation - f[2].translation).normalize();
        assert!(along.dot(to) > 1.0 - 1e-9);
        // The head stays where it was.
        let free = posed(&a, &goal_pose());
        assert!(f[2].translation.distance(free[2].translation) < 1e-9);
    }

    #[test]
    fn limit_rotation_holds_the_bone_inside_its_range() {
        let a = with_target();
        let mut pose = goal_pose();
        pose.entry("Hand").transform.rotation = DQuat::from_rotation_x(1.2);
        let limit = ConstraintKind::LimitRotation {
            min: DVec3::new(-0.5, -0.1, -0.1),
            max: DVec3::new(0.5, 0.1, 0.1),
        };
        pose.constraints.push(constrained(limit, "", 1.0));
        let f = posed(&a, &pose);
        let mut held = pose.clone();
        held.constraints.clear();
        held.entry("Hand").transform.rotation = DQuat::from_rotation_x(0.5);
        let want = posed(&a, &held);
        assert!(f[2].abs_diff_eq(want[2], 1e-9));
        assert!(f[3].abs_diff_eq(want[3], 1e-9));
        // Inside the range: nothing moves.
        pose.entry("Hand").transform.rotation = DQuat::from_rotation_x(0.2);
        let mut free = pose.clone();
        free.constraints.clear();
        assert!(posed(&a, &pose)[2].abs_diff_eq(posed(&a, &free)[2], 1e-9));
    }

    #[test]
    fn a_disabled_or_targetless_constraint_does_nothing() {
        let a = with_target();
        let mut pose = goal_pose();
        let free = posed(&a, &pose);
        pose.constraints.push(BoneConstraint {
            enabled: false,
            ..constrained(ConstraintKind::CopyLocation, "Goal", 1.0)
        });
        pose.constraints
            .push(constrained(ConstraintKind::CopyLocation, "Nobody", 1.0));
        pose.constraints
            .push(constrained(ConstraintKind::CopyLocation, "Hand", 1.0));
        assert_eq!(posed(&a, &pose), free);
    }

    fn ik(chain: u32) -> IkConstraint {
        IkConstraint {
            bone: "Lower".into(),
            target: "Target".into(),
            chain,
            enabled: true,
            influence: 1.0,
            pole: String::new(),
        }
    }

    /// Between swinging free and holding on, the arm goes over without a
    /// jump at either end and keeps its lengths all the way.
    #[test]
    fn a_reach_of_part_influence_is_between_the_two() {
        let a = rig();
        let at = |influence: f64| {
            let pose = Pose {
                ik: vec![IkConstraint { influence, ..ik(2) }],
                ..Default::default()
            };
            posed(&a, &pose)
        };
        let tip = |f: &[DAffine3]| f[1].transform_point3(DVec3::Y * a.bones[1].length());
        let free = posed(&a, &Pose::default());
        let (none, held) = (at(0.0), at(1.0));
        assert_eq!(none, free);
        assert!(tip(&at(0.999_9)).distance(tip(&held)) < 1e-3);
        assert!(tip(&at(0.000_1)).distance(tip(&free)) < 1e-3);
        let mut last = tip(&free);
        for i in 1..=10 {
            let frames = at(i as f64 / 10.0);
            let now = tip(&frames);
            assert!(
                now.distance(last) < 0.6,
                "{i}: jumped {}",
                now.distance(last)
            );
            let elbow = frames[0].transform_point3(DVec3::Y * a.bones[0].length());
            assert!(elbow.distance(frames[1].translation) < 1e-9, "{i}");
            // The hand comes along.
            assert!(frames[2].translation.distance(now) < 1e-9, "{i}");
            last = now;
        }
    }

    #[test]
    fn a_control_shapes_lines_are_about_the_bone() {
        for shape in BoneShape::ALL {
            let lines = shape.lines();
            assert_eq!(lines.is_empty(), shape == BoneShape::Bone);
            for p in lines.iter().flatten() {
                assert!(p.abs().max_element() < 0.5 + 1e-9, "{shape:?}: {p}");
            }
            assert_eq!(BoneShape::from_tag(shape.tag()), Some(shape));
        }
    }

    #[test]
    fn ik_brings_the_forearms_tip_to_the_target_and_the_hand_along() {
        let a = rig();
        let pose = Pose {
            ik: vec![ik(2)],
            ..Default::default()
        };
        let frames = posed(&a, &pose);
        let tip = frames[1].transform_point3(DVec3::Y * a.bones[1].length());
        assert!(tip.distance(DVec3::new(1.2, 0.0, 0.9)) < 1e-3, "{tip:?}");
        // The upper arm still starts where it did; the forearm starts at its tip.
        assert!(close(frames[0].translation, DVec3::ZERO));
        let elbow = frames[0].transform_point3(DVec3::Y * a.bones[0].length());
        assert!(elbow.distance(frames[1].translation) < 1e-9);
        // The hand is carried to the wrist.
        assert!(
            frames[2].translation.distance(tip) < 1e-9,
            "the hand stayed behind"
        );
        // Off, the arm stands as it was.
        let off = Pose {
            ik: vec![IkConstraint {
                enabled: false,
                ..ik(2)
            }],
            ..Default::default()
        };
        assert!(close(posed(&a, &off)[1].translation, DVec3::Z));
    }

    #[test]
    fn out_of_reach_the_chain_points_straight_at_the_target() {
        let mut a = rig();
        a.bones[3].head = DVec3::new(10.0, 0.0, 0.0);
        a.bones[3].tail = DVec3::new(10.0, 0.0, 1.0);
        let frames = posed(
            &a,
            &Pose {
                ik: vec![ik(0)],
                ..Default::default()
            },
        );
        let tip = frames[1].transform_point3(DVec3::Y * a.bones[1].length());
        assert!((tip - DVec3::new(2.0, 0.0, 0.0)).length() < 1e-2, "{tip:?}");
    }

    #[test]
    fn a_chain_of_one_turns_only_the_forearm() {
        let a = rig();
        let frames = posed(
            &a,
            &Pose {
                ik: vec![ik(1)],
                ..Default::default()
            },
        );
        assert!(
            close(frames[0].matrix3 * DVec3::Y, DVec3::Z),
            "the upper arm moved"
        );
        let dir = (frames[1].matrix3 * DVec3::Y).normalize();
        let want = (DVec3::new(1.2, 0.0, 0.9) - DVec3::Z).normalize();
        assert!(dir.dot(want) > 0.999, "{dir:?}");
    }

    #[test]
    fn a_pole_decides_which_way_the_elbow_bends() {
        // The target straight above-ish in X, so the arm has to bend; a pole
        // bone out on +Y and then on -Y puts the elbow on that side.
        let mut a = rig();
        a.bones[3].head = DVec3::new(0.0, 0.0, 1.5);
        a.bones[3].tail = DVec3::new(0.0, 0.0, 1.8);
        for side in [1.0, -1.0] {
            let mut rig = a.clone();
            rig.add_bone(Bone {
                name: "Pole".into(),
                head: DVec3::new(0.0, 3.0 * side, 1.0),
                tail: DVec3::new(0.0, 3.0 * side, 1.3),
                ..Default::default()
            });
            let pose = Pose {
                ik: vec![IkConstraint {
                    pole: "Pole".into(),
                    ..ik(2)
                }],
                ..Default::default()
            };
            let frames = posed(&rig, &pose);
            let elbow = frames[1].translation;
            assert!(elbow.y * side > 0.3, "side {side}: elbow at {elbow:?}");
            let tip = frames[1].transform_point3(DVec3::Y * rig.bones[1].length());
            assert!(
                tip.distance(DVec3::new(0.0, 0.0, 1.5)) < 1e-3,
                "the pole pulled the tip off the target: {tip:?}"
            );
        }
    }

    #[test]
    fn sided_names_mirror_and_middle_ones_do_not() {
        for (a, b) in [
            ("Arm.L", "Arm.R"),
            ("hand_l", "hand_r"),
            ("L_foot", "R_foot"),
            ("mixamorig:LeftArm", "mixamorig:RightArm"),
            ("thigh.R", "thigh.L"),
        ] {
            assert_eq!(mirrored_name(a).as_deref(), Some(b), "{a}");
            assert_eq!(mirrored_name(b).as_deref(), Some(a), "{b}");
        }
        assert_eq!(mirrored_name("Spine"), None);
        assert_eq!(mirrored_name("Head"), None);
    }
}
