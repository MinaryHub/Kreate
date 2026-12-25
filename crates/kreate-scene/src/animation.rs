//! Keyframes, curves and actions: values over time.
//!
//! §2.4's data, and the first thing that makes the scene a function of time
//! rather than a still. An [`Action`] is a datablock holding [`FCurve`]s; an
//! object plays the action it is given; a curve is one number over frames,
//! written as [`Keyframe`]s and read by [`FCurve::evaluate`].
//!
//! # A curve's path is relative to whoever plays it
//!
//! A curve names a property — `location`, component 0 — and not a target: the
//! [`PropertyPath`]'s target is [`Uid::NONE`], which here means "the object
//! playing this action". §2.4 wants an action shareable — a walk cycle on two
//! characters — and a curve that named one object by identity would move that
//! object whoever played it. The identity half of the path is still what a
//! driver or a constraint will use, where a target is the point.
//!
//! # Rotation is keyed as Euler angles
//!
//! Blender's default and every animator's expectation: three curves in
//! degrees-worth of radians, X then Y then Z, that can wind past a full turn.
//! The transform stores a quaternion, which cannot say "two turns", so keying
//! reads the quaternion out as angles and playing writes them back. The cost
//! is the known one: a key reads the rotation as it stands, so a multi-turn
//! spin is made by editing a key's value rather than by rotating past 360°.
//!
//! # Interpolation
//!
//! Constant, linear, and Bézier with Blender's *auto-clamped* handles — the
//! default a new key gets, because it is the one that looks like motion: a
//! curve eases through its keys and never overshoots one that is a peak or a
//! trough. Handles are derived from the neighbouring keys rather than stored,
//! which is what "auto" means; a graph editor that lets somebody drag a
//! handle is where stored handles arrive.

use kreate_math::{DQuat, DTransform, DVec3};
use kreate_reflect::{AnimatableDesc, DatablockKind, PropertyKind, PropertyPath, Uid};

use crate::document::Linkage;

/// How the curve travels from a key to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interpolation {
    /// Holds the key's value until the next key: a cut, a blink.
    Constant,
    Linear,
    /// Eases in and out with auto-clamped handles.
    #[default]
    Bezier,
}

impl Interpolation {
    pub const ALL: [Interpolation; 3] = [Self::Constant, Self::Linear, Self::Bezier];

    /// A stable name for files and scripts.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Linear => "linear",
            Self::Bezier => "bezier",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.tag() == tag)
    }
}

/// One key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    pub frame: f64,
    pub value: f64,
    /// How the curve leaves this key toward the next.
    pub interpolation: Interpolation,
    /// Whether the dope sheet has it selected.
    ///
    /// On the key, as Blender keeps it: selection is part of the document, so
    /// it saves, it undoes, and the operators that act on "the selected keys"
    /// can be replayed from the history without being told which they were.
    pub selected: bool,
    /// A slope set by hand, in value per frame, for a Bézier key — the graph
    /// editor's handle. `None` is auto-clamped: derived from the neighbours.
    ///
    /// A slope and not a pair of handle points: the handles stay a third of
    /// the way to each neighbour, as auto handles are, so the curve is still a
    /// cubic in the frame and one number says everything a person dragging a
    /// handle changes. Blender's handles can also be lengthened; that is the
    /// weighted-tangent feature, and it is not this one.
    pub slope: Option<f64>,
    /// Optional incoming (left) Bézier handle slope in value per frame. When
    /// `None`, the left handle mirrors `slope` (aligned tangent); when `Some`,
    /// the key has broken/independent left and right tangents (e.g. a crisp
    /// bounce off the floor).
    pub slope_in: Option<f64>,
}

/// Two keys closer than this are the same key: a key inserted where one
/// already is replaces it rather than stacking a second.
pub const SAME_FRAME: f64 = 1e-4;

/// One number over time.
#[derive(Clone, Debug, PartialEq)]
pub struct FCurve {
    pub path: PropertyPath,
    /// Sorted by frame, never two at one frame. Kept so by [`FCurve::insert`];
    /// a file that says otherwise is sorted on the way in.
    pub keys: Vec<Keyframe>,
    /// What the curve does before its first key and after its last.
    pub extrapolation: Extrapolation,
}

/// What a curve does outside its keys: Blender's Shift+E.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Extrapolation {
    /// Holds the end keys' values.
    #[default]
    Constant,
    /// Carries on along the end segments' slopes.
    Linear,
    /// Repeats the keys, end to end: a walk cycle keyed once plays forever.
    Cyclic,
}

impl Extrapolation {
    pub const ALL: [Self; 3] = [Self::Constant, Self::Linear, Self::Cyclic];

    pub fn tag(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Linear => "linear",
            Self::Cyclic => "cyclic",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.tag() == tag)
    }
}

impl FCurve {
    pub fn new(path: PropertyPath) -> Self {
        Self {
            path,
            keys: Vec::new(),
            extrapolation: Extrapolation::Constant,
        }
    }

    /// An empty curve for one component of a property of whoever plays it —
    /// the kind every action curve is. See the module docs on the target.
    pub fn owned(property: &str, index: u8) -> Self {
        Self::new(PropertyPath::component(
            DatablockKind::Object,
            Uid::NONE,
            property,
            index,
        ))
    }

    /// Puts a key at `frame`, replacing one already there.
    pub fn insert(&mut self, frame: f64, value: f64, interpolation: Interpolation) {
        // A key just put down is selected, so the next move or delete in the
        // dope sheet acts on what was just keyed.
        let key = Keyframe {
            frame,
            value,
            interpolation,
            selected: true,
            slope: None,
            slope_in: None,
        };
        match self
            .keys
            .iter()
            .position(|k| (k.frame - frame).abs() < SAME_FRAME)
        {
            // A handle somebody set survives the key being set again: keying a
            // new value is not a request to forget how the curve bends there.
            Some(at) => {
                self.keys[at] = Keyframe {
                    slope: self.keys[at].slope,
                    slope_in: self.keys[at].slope_in,
                    ..key
                }
            }
            None => {
                let at = self.keys.partition_point(|k| k.frame < frame);
                self.keys.insert(at, key);
            }
        }
    }

    /// Takes away the key at `frame`, if there is one.
    pub fn remove(&mut self, frame: f64) -> bool {
        let before = self.keys.len();
        self.keys.retain(|k| (k.frame - frame).abs() >= SAME_FRAME);
        self.keys.len() != before
    }

    /// Sorts, and drops keys that share a frame — for keys read from a file.
    pub fn normalise(&mut self) {
        self.keys
            .retain(|k| k.frame.is_finite() && k.value.is_finite());
        self.keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        self.keys
            .dedup_by(|b, a| (b.frame - a.frame).abs() < SAME_FRAME);
    }

    /// The curve's value at `frame`, or `None` for a curve with no keys.
    ///
    /// Before the first key and after the last, the value holds: Blender's
    /// constant extrapolation, and the only one that does not send an object
    /// flying off after its last key.
    pub fn evaluate(&self, frame: f64) -> Option<f64> {
        let first = self.keys.first()?;
        let last = self.keys.last()?;
        let n = self.keys.len();
        match self.extrapolation {
            Extrapolation::Cyclic if n >= 2 => {
                let period = last.frame - first.frame;
                if period > 0.0 && (frame < first.frame || frame > last.frame) {
                    return self.within(first.frame + (frame - first.frame).rem_euclid(period));
                }
            }
            Extrapolation::Linear if n >= 2 => {
                if frame < first.frame {
                    return Some(first.value - (first.frame - frame) * self.end_slope(true));
                }
                if frame > last.frame {
                    return Some(last.value + (frame - last.frame) * self.end_slope(false));
                }
            }
            _ => {}
        }
        self.within(frame)
    }

    /// The slope the curve leaves its first key with (`start`) or arrives at
    /// its last with: what linear extrapolation carries on along. Flat for a
    /// held segment, the straight line's for a linear one, the key's own for
    /// a Bézier — which auto-clamping makes flat at an end, as Blender's is.
    fn end_slope(&self, start: bool) -> f64 {
        let n = self.keys.len();
        if n < 2 {
            return 0.0;
        }
        let (a, b, at) = if start {
            (self.keys[0], self.keys[1], 0)
        } else {
            (self.keys[n - 2], self.keys[n - 1], n - 1)
        };
        match a.interpolation {
            Interpolation::Constant => 0.0,
            Interpolation::Linear => (b.value - a.value) / (b.frame - a.frame),
            Interpolation::Bezier => {
                if start {
                    self.slope_in(at)
                } else {
                    self.slope_out(at)
                }
            }
        }
    }

    /// The value at `frame`, holding the end keys outside them.
    fn within(&self, frame: f64) -> Option<f64> {
        let first = self.keys.first()?;
        let last = self.keys.last()?;
        if frame <= first.frame {
            return Some(first.value);
        }
        if frame >= last.frame {
            return Some(last.value);
        }
        let next = self.keys.partition_point(|k| k.frame <= frame);
        let (i, a, b) = (next - 1, self.keys[next - 1], self.keys[next]);
        let span = b.frame - a.frame;
        let t = (frame - a.frame) / span;
        Some(match a.interpolation {
            Interpolation::Constant => a.value,
            Interpolation::Linear => a.value + (b.value - a.value) * t,
            Interpolation::Bezier => {
                // Hermite with independent outgoing (right) and incoming (left)
                // handle slopes, falling back to auto-clamped slopes.
                let (m0, m1) = (self.slope_out(i) * span, self.slope_in(next) * span);
                let t2 = t * t;
                let t3 = t2 * t;
                (2.0 * t3 - 3.0 * t2 + 1.0) * a.value
                    + (t3 - 2.0 * t2 + t) * m0
                    + (-2.0 * t3 + 3.0 * t2) * b.value
                    + (t3 - t2) * m1
            }
        })
    }

    /// Outgoing (right) handle slope at key `i`, in value per frame.
    pub fn slope_out(&self, i: usize) -> f64 {
        self.slope(i)
    }

    /// Incoming (left) handle slope at key `i`, in value per frame. Uses
    /// `slope_in` when explicitly broken, otherwise mirrors `slope(i)`.
    pub fn slope_in(&self, i: usize) -> f64 {
        if let Some(slope_in) = self.keys.get(i).and_then(|k| k.slope_in) {
            return slope_in;
        }
        self.slope(i)
    }

    /// The auto-clamped slope at key `i`, in value per frame.
    ///
    /// Flat at the two ends and at any key that is a peak or a trough — the
    /// clamp, which is what keeps a bouncing ball from dipping through the
    /// floor between two keys that both say "on the floor". Otherwise the
    /// slope of the line through the two neighbours.
    pub fn slope(&self, i: usize) -> f64 {
        if let Some(slope) = self.keys.get(i).and_then(|k| k.slope) {
            return slope;
        }
        let (Some(prev), Some(next)) = (
            i.checked_sub(1).and_then(|p| self.keys.get(p)),
            self.keys.get(i + 1),
        ) else {
            return 0.0;
        };
        let here = self.keys[i].value;
        if (here - prev.value) * (next.value - here) <= 0.0 {
            return 0.0;
        }
        (next.value - prev.value) / (next.frame - prev.frame)
    }
}

/// A set of curves, played by whatever is given it.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub name: String,
    pub linkage: Linkage,
    /// Assigned by the document. See [`Uid`].
    pub uid: Uid,
    /// What kind of datablock plays it: an object's transform, a material's
    /// surface, a light's colour and brightness. Its curves' properties are
    /// that kind's — see [`animatable`].
    pub animates: DatablockKind,
    pub curves: Vec<FCurve>,
}

impl Default for Action {
    fn default() -> Self {
        Self {
            name: String::new(),
            linkage: Linkage::Local,
            uid: Uid::NONE,
            animates: DatablockKind::Object,
            curves: Vec::new(),
        }
    }
}

impl Action {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    /// An action for a kind of datablock other than an object.
    pub fn for_kind(name: impl Into<String>, animates: DatablockKind) -> Self {
        Self {
            animates,
            ..Self::new(name)
        }
    }

    /// The curve for one component of one property, made if it is not there.
    pub fn curve_mut(&mut self, property: &str, index: u8) -> &mut FCurve {
        let at = self
            .curves
            .iter()
            .position(|c| c.path.property.as_ref() == property && c.path.index == Some(index));
        match at {
            Some(at) => &mut self.curves[at],
            None => {
                self.curves.push(FCurve::new(PropertyPath::component(
                    self.animates,
                    Uid::NONE,
                    property,
                    index,
                )));
                self.curves.last_mut().expect("just pushed")
            }
        }
    }

    /// Selects (or, with `select` false, deselects) the keys of `property` —
    /// or of every curve — whose frames are within `min..=max`.
    pub fn select_range(
        &mut self,
        property: Option<&str>,
        min: f64,
        max: f64,
        select: bool,
    ) -> bool {
        let mut changed = false;
        for curve in self
            .curves
            .iter_mut()
            .filter(|c| property.is_none_or(|p| c.path.property.as_ref() == p))
        {
            for key in &mut curve.keys {
                if key.frame >= min - 1e-9 && key.frame <= max + 1e-9 && key.selected != select {
                    key.selected = select;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Sets every key's selection with `f`. Returns whether anything changed.
    pub fn select_all_with(&mut self, f: impl Fn(bool) -> bool) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            for key in &mut curve.keys {
                let to = f(key.selected);
                changed |= to != key.selected;
                key.selected = to;
            }
        }
        changed
    }

    pub fn any_selected(&self) -> bool {
        self.curves
            .iter()
            .any(|c| c.keys.iter().any(|k| k.selected))
    }

    /// Selects the keys of one component of one property within a frame
    /// range and a value range: the graph editor's box, where a key is a point
    /// on a plane and not a column on a row.
    pub fn select_region(
        &mut self,
        property: &str,
        index: u8,
        frames: (f64, f64),
        values: (f64, f64),
    ) -> bool {
        let mut changed = false;
        for curve in self
            .curves
            .iter_mut()
            .filter(|c| c.path.property.as_ref() == property && c.path.index == Some(index))
        {
            for key in &mut curve.keys {
                let inside = key.frame >= frames.0 - 1e-9
                    && key.frame <= frames.1 + 1e-9
                    && key.value >= values.0
                    && key.value <= values.1;
                if inside && !key.selected {
                    key.selected = true;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Changes the value of the selected keys by `by`.
    pub fn offset_selected_values(&mut self, by: f64) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            for key in curve.keys.iter_mut().filter(|k| k.selected) {
                key.value += by;
                changed |= by != 0.0;
            }
        }
        changed
    }

    /// Sets the hand-set slope of the selected keys: `None` for auto.
    pub fn set_selected_slope(&mut self, slope: Option<f64>) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            for key in curve.keys.iter_mut().filter(|k| k.selected) {
                changed |= key.slope != slope;
                key.slope = slope;
            }
        }
        changed
    }

    /// Moves the selected keys by `offset` frames.
    ///
    /// A moved key landing where an unselected key is replaces it, as it does
    /// in Blender: two keys at one frame is not a state a curve can be in, and
    /// the one being moved is the one somebody meant.
    pub fn move_selected(&mut self, offset: f64) -> bool {
        let mut moved = false;
        for curve in &mut self.curves {
            let (mut going, staying): (Vec<Keyframe>, Vec<Keyframe>) =
                curve.keys.iter().partition(|k| k.selected);
            if going.is_empty() {
                continue;
            }
            for key in &mut going {
                key.frame += offset;
            }
            let mut keys: Vec<Keyframe> = staying
                .into_iter()
                .filter(|k| !going.iter().any(|g| (g.frame - k.frame).abs() < SAME_FRAME))
                .collect();
            keys.extend(going);
            keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            curve.keys = keys;
            moved = true;
        }
        moved
    }

    /// Takes away the selected keys, and any curve left with none.
    pub fn delete_selected(&mut self) -> bool {
        let before: usize = self.curves.iter().map(|c| c.keys.len()).sum();
        for curve in &mut self.curves {
            curve.keys.retain(|k| !k.selected);
        }
        self.curves.retain(|c| !c.keys.is_empty());
        let after: usize = self.curves.iter().map(|c| c.keys.len()).sum();
        after != before
    }

    /// Duplicates the selected keys shifted by `offset` frames, selecting the
    /// newly created copies and deselecting the originals (Blender's `Shift+D`).
    pub fn duplicate_selected(&mut self, offset: f64) -> bool {
        let mut duplicated = false;
        for curve in &mut self.curves {
            let mut copies: Vec<Keyframe> =
                curve.keys.iter().filter(|k| k.selected).copied().collect();
            if copies.is_empty() {
                continue;
            }
            for k in &mut curve.keys {
                k.selected = false;
            }
            for copy in &mut copies {
                copy.frame += offset;
                copy.selected = true;
            }
            let mut merged: Vec<Keyframe> = curve
                .keys
                .drain(..)
                .filter(|k| {
                    !copies
                        .iter()
                        .any(|c| (c.frame - k.frame).abs() < SAME_FRAME)
                })
                .collect();
            merged.extend(copies);
            merged.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            curve.keys = merged;
            duplicated = true;
        }
        duplicated
    }

    /// Sets how the selected keys travel to the next.
    /// Sets how the curves with a selected key carry on past their ends.
    pub fn set_selected_extrapolation(&mut self, extrapolation: Extrapolation) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            if curve.keys.iter().any(|k| k.selected) && curve.extrapolation != extrapolation {
                curve.extrapolation = extrapolation;
                changed = true;
            }
        }
        changed
    }

    /// Smooths the selected keys: each between two others moves a half of
    /// the way towards their mean — Blender's Smooth Keys, one pass. The
    /// ends stay put, so a held pose at either end stays held.
    pub fn smooth_selected(&mut self) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            let before: Vec<f64> = curve.keys.iter().map(|k| k.value).collect();
            for i in 1..curve.keys.len().saturating_sub(1) {
                if !curve.keys[i].selected {
                    continue;
                }
                let v = 0.25 * before[i - 1] + 0.5 * before[i] + 0.25 * before[i + 1];
                if v != before[i] {
                    curve.keys[i].value = v;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Bakes the selected stretch of each curve: a key on every whole frame
    /// from its first selected key to its last, each holding the value the
    /// curve had there, in straight lines — Blender's Sample Keyframes. What
    /// a game engine or a format with no Bézier wants.
    pub fn bake_selected(&mut self) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            let selected: Vec<f64> = curve
                .keys
                .iter()
                .filter(|k| k.selected)
                .map(|k| k.frame)
                .collect();
            let (Some(first), Some(last)) = (selected.first().copied(), selected.last().copied())
            else {
                continue;
            };
            if last - first < 1.0 {
                continue;
            }
            let mut frames = vec![first];
            let mut f = first.floor() + 1.0;
            while f < last {
                frames.push(f);
                f += 1.0;
            }
            frames.push(last);
            let values: Vec<f64> = frames
                .iter()
                .map(|f| curve.evaluate(*f).unwrap_or(0.0))
                .collect();
            curve
                .keys
                .retain(|k| k.frame < first - SAME_FRAME || k.frame > last + SAME_FRAME);
            for (f, v) in frames.iter().zip(values) {
                curve.insert(*f, v, Interpolation::Linear);
            }
            changed = true;
        }
        changed
    }

    pub fn set_selected_interpolation(&mut self, interpolation: Interpolation) -> bool {
        let mut changed = false;
        for curve in &mut self.curves {
            for key in curve.keys.iter_mut().filter(|k| k.selected) {
                changed |= key.interpolation != interpolation;
                key.interpolation = interpolation;
            }
        }
        changed
    }

    /// Every frame some curve has a key on, sorted, once each.
    pub fn key_frames(&self) -> Vec<f64> {
        let mut frames: Vec<f64> = self
            .curves
            .iter()
            .flat_map(|c| c.keys.iter().map(|k| k.frame))
            .collect();
        frames.sort_by(f64::total_cmp);
        frames.dedup_by(|b, a| (*b - *a).abs() < SAME_FRAME);
        frames
    }
}

/// The scene's clock: where it is, the range it plays, how fast.
///
/// Document state, saved with the file, as Blender's frame range is. Changing
/// the frame is not an edit — nothing is undone by stepping back through the
/// timeline — so it is written directly rather than through an operator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    pub frame: f64,
    pub start: i32,
    pub end: i32,
    pub fps: f64,
}

/// A named frame on the timeline, and the camera the scene cuts to there.
///
/// Blender's timeline markers with a camera bound: from a marker's frame on,
/// the scene is seen through its camera, until the next marker that has one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marker {
    pub frame: i32,
    pub name: String,
    /// The camera object bound to it, if one is.
    pub camera: Option<crate::document::ObjectId>,
}

impl Default for Playback {
    /// Frames 1 to 250 at 24 a second: Blender's defaults, which is to say
    /// ten seconds of film.
    fn default() -> Self {
        Self {
            frame: 1.0,
            start: 1,
            end: 250,
            fps: 24.0,
        }
    }
}

impl Playback {
    /// The frame after `dt` seconds of playing, looping at the end.
    pub fn advanced(&self, dt: f64) -> f64 {
        let (start, end) = (self.start as f64, self.end.max(self.start) as f64);
        let next = self.frame + dt * self.fps;
        if next > end + 1.0 - 1e-9 {
            start + (next - start).rem_euclid(end + 1.0 - start)
        } else {
            next
        }
    }
}

// --- what an object animates ------------------------------------------------

/// The properties of an object a curve can drive.
pub const OBJECT_ANIMATABLE: &[AnimatableDesc] = &[
    AnimatableDesc {
        name: "location",
        kind: PropertyKind::Vec3,
        components: 3,
        doc: "Where the object is, relative to its parent.",
    },
    AnimatableDesc {
        name: "rotation_euler",
        kind: PropertyKind::Vec3,
        components: 3,
        doc: "Its rotation as angles about X, then Y, then Z, in radians.",
    },
    AnimatableDesc {
        name: "scale",
        kind: PropertyKind::Vec3,
        components: 3,
        doc: "Its size along each of its own axes.",
    },
];

/// The properties of a material a curve can drive.
///
/// The flat surface's numbers, and the pattern a material of the library has of
/// them. One with nodes of somebody's own is shaded by those, so animating
/// these changes what it would be without them — the graph's own values are
/// keyed when the node editor learns to key them.
pub const MATERIAL_ANIMATABLE: &[AnimatableDesc] = &[
    AnimatableDesc {
        name: "base_color",
        kind: PropertyKind::Color,
        components: 3,
        doc: "The surface's colour, linear.",
    },
    AnimatableDesc {
        name: "metallic",
        kind: PropertyKind::Float,
        components: 1,
        doc: "Metal or not.",
    },
    AnimatableDesc {
        name: "roughness",
        kind: PropertyKind::Float,
        components: 1,
        doc: "How blurred reflections are.",
    },
    AnimatableDesc {
        name: "alpha",
        kind: PropertyKind::Float,
        components: 1,
        doc: "Opacity.",
    },
    AnimatableDesc {
        name: "normal_strength",
        kind: PropertyKind::Float,
        components: 1,
        doc: "How far the normal map tilts the surface.",
    },
];

/// The properties of a light a curve can drive.
pub const LIGHT_ANIMATABLE: &[AnimatableDesc] = &[
    AnimatableDesc {
        name: "color",
        kind: PropertyKind::Color,
        components: 3,
        doc: "The light's tint, linear.",
    },
    AnimatableDesc {
        name: "intensity",
        kind: PropertyKind::Float,
        components: 1,
        doc: "How much light, in the kind's unit.",
    },
    AnimatableDesc {
        name: "exposure",
        kind: PropertyKind::Float,
        components: 1,
        doc: "Brightness in stops, on top of the intensity.",
    },
];

/// What a kind of datablock can have animated.
pub fn animatable(kind: DatablockKind) -> &'static [AnimatableDesc] {
    match kind {
        DatablockKind::Object => OBJECT_ANIMATABLE,
        DatablockKind::Material => MATERIAL_ANIMATABLE,
        DatablockKind::Light => LIGHT_ANIMATABLE,
        _ => &[],
    }
}

/// A material's animatable value, as its components.
pub fn read_material(m: &crate::document::Material, property: &str) -> Option<Vec<f64>> {
    Some(match property {
        "base_color" => m.base_color.to_array().iter().map(|c| *c as f64).collect(),
        "metallic" => vec![m.metallic as f64],
        "roughness" => vec![m.roughness as f64],
        "alpha" => vec![m.alpha as f64],
        "normal_strength" => vec![m.normal_strength as f64],
        _ => return None,
    })
}

/// Plays `action` onto a material at `frame`.
pub fn apply_to_material(action: &Action, frame: f64, m: &mut crate::document::Material) {
    crate::material_library::change(m, |m| play_on_material(action, frame, m));
}

fn play_on_material(action: &Action, frame: f64, m: &mut crate::document::Material) {
    let mut colour = m.base_color.to_array();
    for curve in &action.curves {
        let (Some(i), Some(v)) = (curve.path.index, curve.evaluate(frame)) else {
            continue;
        };
        let v = v as f32;
        match (curve.path.property.as_ref(), i) {
            ("base_color", 0..=2) => colour[i as usize] = v.max(0.0),
            ("metallic", 0) => m.metallic = v.clamp(0.0, 1.0),
            ("roughness", 0) => m.roughness = v.clamp(0.0, 1.0),
            ("alpha", 0) => m.alpha = v.clamp(0.0, 1.0),
            ("normal_strength", 0) => m.normal_strength = v.max(0.0),
            _ => {}
        }
    }
    m.base_color = kreate_math::SceneRgb::new(colour[0], colour[1], colour[2]);
}

/// A light's animatable value, as its components.
pub fn read_light(l: &crate::light::Light, property: &str) -> Option<Vec<f64>> {
    Some(match property {
        "color" => l.color.to_array().iter().map(|c| *c as f64).collect(),
        "intensity" => vec![l.intensity],
        "exposure" => vec![l.exposure],
        _ => return None,
    })
}

/// Plays `action` onto a light at `frame`.
pub fn apply_to_light(action: &Action, frame: f64, l: &mut crate::light::Light) {
    let mut colour = l.color.to_array();
    for curve in &action.curves {
        let (Some(i), Some(v)) = (curve.path.index, curve.evaluate(frame)) else {
            continue;
        };
        match (curve.path.property.as_ref(), i) {
            ("color", 0..=2) => colour[i as usize] = (v as f32).max(0.0),
            // A light cannot give out less than nothing: a Bézier easing to
            // zero may undershoot, and a negative lamp darkens what it lights.
            ("intensity", 0) => l.intensity = v.max(0.0),
            ("exposure", 0) => l.exposure = v,
            _ => {}
        }
    }
    l.color = kreate_math::SceneRgb::new(colour[0], colour[1], colour[2]);
}

// --- what a pose animates ---------------------------------------------------

/// The properties of a bone's pose a curve can drive: Blender's pose-bone
/// channels, with the rotation a quaternion as Blender's default is — a bone
/// turns in every direction, and Euler angles lock up exactly where a
/// shoulder does.
pub const BONE_ANIMATABLE: &[AnimatableDesc] = &[
    AnimatableDesc {
        name: "location",
        kind: PropertyKind::Vec3,
        components: 3,
        doc: "Where the bone is moved from rest, in its own axes.",
    },
    AnimatableDesc {
        name: "rotation_quaternion",
        kind: PropertyKind::Float,
        components: 4,
        doc: "How it is turned from rest, as W, X, Y, Z.",
    },
    AnimatableDesc {
        name: "scale",
        kind: PropertyKind::Vec3,
        components: 3,
        doc: "Its size along its own axes.",
    },
];

/// The path a curve on a bone's pose has: Blender's, so it reads as the same
/// thing to anyone who has seen one — `pose.bones["Upper"].location`.
///
/// On the *object's* action, as Blender keeps them: one action animates a
/// character, its placement and its bones together.
pub fn bone_path(bone: &str, property: &str) -> String {
    format!("pose.bones[\"{bone}\"].{property}")
}

/// A shape key's value, as a curve drives it: Blender's path,
/// `key_blocks["Smile"].value`, on the object's action.
pub const SHAPE_ANIMATABLE: &[AnimatableDesc] = &[AnimatableDesc {
    name: "value",
    kind: PropertyKind::Float,
    components: 1,
    doc: "How far the shape key is turned up.",
}];

pub fn shape_path(key: &str) -> String {
    format!("key_blocks[\"{key}\"].value")
}

/// The key a shape-key path names, if it is one.
pub fn parse_shape_path(path: &str) -> Option<&str> {
    path.strip_prefix("key_blocks[\"")?
        .strip_suffix("\"].value")
}

/// Plays the shape-key curves of `action` onto `keys` at `frame`.
pub fn apply_to_shapes(action: &Action, frame: f64, keys: &mut [crate::shape::ShapeKey]) {
    for curve in &action.curves {
        let Some(name) = parse_shape_path(&curve.path.property) else {
            continue;
        };
        let Some(value) = curve.evaluate(frame) else {
            continue;
        };
        if let Some(k) = keys.iter_mut().find(|k| k.name == name) {
            k.value = value.clamp(0.0, 1.0) as f32;
        }
    }
}

/// The bone and the property of a pose path, if it is one.
pub fn parse_bone_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("pose.bones[\"")?;
    let (bone, property) = rest.split_once("\"].")?;
    Some((bone, property))
}

/// What a curve's property is, on an action that animates `kind`: an entry of
/// [`animatable`], or of [`BONE_ANIMATABLE`] for a pose path.
pub fn describe(kind: DatablockKind, property: &str) -> Option<&'static AnimatableDesc> {
    if kind == DatablockKind::Object {
        if let Some((_, p)) = parse_bone_path(property) {
            return BONE_ANIMATABLE.iter().find(|d| d.name == p);
        }
        if parse_shape_path(property).is_some() {
            return SHAPE_ANIMATABLE.first();
        }
    }
    animatable(kind).iter().find(|d| d.name == property)
}

/// A bone's pose values, as the curves see them. The quaternion is W, X, Y, Z.
pub fn read_bone(t: &DTransform, property: &str) -> Option<Vec<f64>> {
    Some(match property {
        "location" => t.translation.to_array().to_vec(),
        "rotation_quaternion" => vec![t.rotation.w, t.rotation.x, t.rotation.y, t.rotation.z],
        "scale" => t.scale.to_array().to_vec(),
        _ => return None,
    })
}

/// Plays the pose curves of `action` onto `pose` at `frame`. A bone nothing
/// keys is left as it is; a quaternion is normalised after its four curves
/// are read, since four numbers each moving in a line are not a rotation
/// between the keys.
pub fn apply_to_pose(action: &Action, frame: f64, pose: &mut crate::armature::Pose) {
    let mut turned: Vec<(String, [f64; 4])> = Vec::new();
    for curve in &action.curves {
        let Some((bone, property)) = parse_bone_path(&curve.path.property) else {
            continue;
        };
        let (Some(index), Some(value)) = (curve.path.index, curve.evaluate(frame)) else {
            continue;
        };
        let i = index as usize;
        match property {
            "location" if i < 3 => pose.entry(bone).transform.translation[i] = value,
            "scale" if i < 3 => pose.entry(bone).transform.scale[i] = value,
            "rotation_quaternion" if i < 4 => {
                let at = match turned.iter().position(|(b, _)| b == bone) {
                    Some(at) => at,
                    None => {
                        let q = pose.transform(bone).rotation;
                        turned.push((bone.to_string(), [q.w, q.x, q.y, q.z]));
                        turned.len() - 1
                    }
                };
                turned[at].1[i] = value;
            }
            _ => {}
        }
    }
    for (bone, [w, x, y, z]) in turned {
        let q = DQuat::from_xyzw(x, y, z, w);
        if q.length_squared() > 1e-24 {
            pose.entry(&bone).transform.rotation = q.normalize();
        }
    }
}

/// A rotation as Blender's XYZ Euler angles: X applied first, then Y, then Z.
///
/// Of all the triples that say it, the one with the smallest angles: a third
/// of a turn about Y is (0°, 120°, 0°), and not the (180°, 60°, 180°) that
/// comes to the same. For something that goes on turning, see
/// [`nearest_euler`].
pub fn to_euler(q: DQuat) -> DVec3 {
    nearest_euler(q, DVec3::ZERO)
}

/// The Euler angles of `q` (see [`from_euler`]) that are nearest `near`.
///
/// Every rotation has two XYZ triples, and each angle any number of whole
/// turns. The one nearest the angles it had a moment ago is the one that goes
/// on from them: a wheel past half a turn is at 190°, not back at -170°, and
/// two keys either side of there turn it on by twenty degrees and not round
/// the other way by three hundred and forty.
///
/// `near` itself, to the last digit, when it already says this rotation.
pub fn nearest_euler(q: DQuat, near: DVec3) -> DVec3 {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    let near = if near.is_finite() { near } else { DVec3::ZERO };
    let said = from_euler(near);
    if said.abs_diff_eq(q, 1e-12) || (-said).abs_diff_eq(q, 1e-12) {
        return near;
    }
    // Whole turns put on each angle until it is within half a turn of the one
    // it is to be near. Just half a turn away it stays as it is.
    let unwound = |v: DVec3| {
        let away = (near - v) / TAU;
        v + ((away.abs() - DVec3::splat(1e-9)).round() * away.signum()) * TAU
    };
    let (z, y, x) = q.to_euler(kreate_math::glam::EulerRot::ZYX);
    if FRAC_PI_2 - y.abs() < 1e-6 {
        // Straight up or straight down, X and Z turn about the same line, and
        // the rotation says only what they come to together: X stays where it
        // was, and Z has the rest.
        let up = y.signum();
        let together = x - up * z;
        return unwound(DVec3::new(near.x, y, up * (near.x - together)));
    }
    let one = unwound(DVec3::new(x, y, z));
    let other = unwound(DVec3::new(x + PI, PI - y, z + PI));
    if one.distance_squared(near) <= other.distance_squared(near) + 1e-9 {
        one
    } else {
        other
    }
}

/// The inverse of [`to_euler`].
pub fn from_euler(angles: DVec3) -> DQuat {
    DQuat::from_euler(
        kreate_math::glam::EulerRot::ZYX,
        angles.z,
        angles.y,
        angles.x,
    )
}

/// A transform's animatable values, as the curves see them.
pub fn read_object(t: &DTransform, property: &str) -> Option<DVec3> {
    Some(match property {
        "location" => t.translation,
        "rotation_euler" => to_euler(t.rotation),
        "scale" => t.scale,
        _ => return None,
    })
}

/// Plays `action` onto `transform` at `frame`: every keyed component is set,
/// and every component nothing keys is left as it was.
///
/// `angles` are the transform's own (`Object::angles`), and become the ones it
/// was turned to. They are asked for and not read off the rotation, because
/// the rotation does not say them: with Y alone keyed past a quarter turn, X
/// and Z came back as half a turn each, and stayed so with the next frame's Y.
pub fn apply_to_object(
    action: &Action,
    frame: f64,
    transform: &mut DTransform,
    angles: &mut DVec3,
) {
    let mut location = transform.translation;
    let mut turned = false;
    let mut scale = transform.scale;
    for curve in &action.curves {
        let (Some(index), Some(value)) = (curve.path.index, curve.evaluate(frame)) else {
            continue;
        };
        let i = index as usize;
        if i > 2 {
            continue;
        }
        match curve.path.property.as_ref() {
            "location" => location[i] = value,
            "scale" => scale[i] = value,
            "rotation_euler" => {
                angles[i] = value;
                turned = true;
            }
            _ => {}
        }
    }
    transform.translation = location;
    transform.scale = scale;
    if turned {
        transform.rotation = from_euler(*angles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(keys: &[(f64, f64, Interpolation)]) -> FCurve {
        let mut c = FCurve::new(PropertyPath::component(
            DatablockKind::Object,
            Uid::NONE,
            "location",
            0,
        ));
        for (f, v, i) in keys {
            c.insert(*f, *v, *i);
        }
        c
    }

    #[test]
    fn a_key_lands_in_order_and_replaces_one_at_its_frame() {
        let mut c = curve(&[
            (10.0, 1.0, Interpolation::Linear),
            (1.0, 0.0, Interpolation::Linear),
        ]);
        c.insert(5.0, 3.0, Interpolation::Linear);
        c.insert(10.0, 7.0, Interpolation::Linear);
        let frames: Vec<f64> = c.keys.iter().map(|k| k.frame).collect();
        assert_eq!(frames, vec![1.0, 5.0, 10.0]);
        assert_eq!(
            c.keys[2].value, 7.0,
            "a second key at a frame stacked instead of replacing"
        );
        assert!(c.remove(5.0));
        assert!(!c.remove(5.0));
        assert_eq!(c.keys.len(), 2);
    }

    #[test]
    fn each_interpolation_travels_the_way_it_says() {
        use Interpolation::*;
        let at = |i| {
            curve(&[(0.0, 0.0, i), (10.0, 10.0, i)])
                .evaluate(2.5)
                .unwrap()
        };
        assert_eq!(at(Constant), 0.0);
        assert!((at(Linear) - 2.5).abs() < 1e-12);
        // Eased: slower than linear leaving the first key.
        let eased = at(Bezier);
        assert!(eased < 2.5 && eased > 0.0, "{eased}");
        // And it passes through every key exactly.
        let c = curve(&[(0.0, 0.0, Bezier), (5.0, 4.0, Bezier), (10.0, 1.0, Bezier)]);
        for k in &c.keys {
            assert!((c.evaluate(k.frame).unwrap() - k.value).abs() < 1e-12);
        }
    }

    #[test]
    fn before_the_first_key_and_after_the_last_the_value_holds() {
        let c = curve(&[
            (5.0, 2.0, Interpolation::Linear),
            (9.0, 6.0, Interpolation::Linear),
        ]);
        assert_eq!(c.evaluate(-100.0), Some(2.0));
        assert_eq!(c.evaluate(1000.0), Some(6.0));
        assert_eq!(FCurve::new(c.path.clone()).evaluate(3.0), None);
    }

    #[test]
    fn a_peak_is_not_overshot() {
        // The clamp. A ball keyed on the floor, in the air, on the floor must
        // never go below the floor or above its highest key between them.
        let c = curve(&[
            (0.0, 0.0, Interpolation::Bezier),
            (10.0, 5.0, Interpolation::Bezier),
            (20.0, 0.0, Interpolation::Bezier),
            (22.0, 0.3, Interpolation::Bezier),
        ]);
        for step in 0..=220 {
            let v = c.evaluate(step as f64 / 10.0).unwrap();
            assert!(
                (-1e-9..=5.0 + 1e-9).contains(&v),
                "frame {}: {v}",
                step as f64 / 10.0
            );
        }
    }

    #[test]
    fn euler_angles_go_there_and_back() {
        for angles in [
            DVec3::new(0.3, -0.2, 1.1),
            DVec3::new(-1.0, 0.4, 0.0),
            DVec3::new(0.0, 0.0, -2.5),
        ] {
            let back = to_euler(from_euler(angles));
            assert!(
                (back - angles).length() < 1e-9,
                "{angles:?} came back as {back:?}"
            );
        }
        // X first, then Y, then Z: rotating +X by 90° about Z after nothing
        // else lands on +Y.
        let q = from_euler(DVec3::new(0.0, 0.0, std::f64::consts::FRAC_PI_2));
        assert!((q * DVec3::X - DVec3::Y).length() < 1e-9);
    }

    #[test]
    fn playing_keyed_components_leaves_the_rest_alone() {
        let mut action = Action::new("Move");
        action
            .curve_mut("location", 0)
            .insert(1.0, 0.0, Interpolation::Linear);
        action
            .curve_mut("location", 0)
            .insert(11.0, 10.0, Interpolation::Linear);
        let mut t = DTransform {
            translation: DVec3::new(99.0, 5.0, 6.0),
            ..DTransform::IDENTITY
        };
        let mut angles = DVec3::ZERO;
        apply_to_object(&action, 6.0, &mut t, &mut angles);
        assert!((t.translation.x - 5.0).abs() < 1e-12);
        assert_eq!((t.translation.y, t.translation.z), (5.0, 6.0));
        assert_eq!(
            t.rotation,
            DQuat::IDENTITY,
            "an unkeyed rotation was rewritten"
        );
    }

    /// Oak whose colour is keyed: its grain goes with it. The number used to
    /// play and the wood to stay as it was.
    #[test]
    fn a_keyed_colour_plays_on_a_material_of_the_library() {
        let oak = crate::material_library::find("oak").expect("oak");
        let mut material = oak.material("Oak");
        let mut action = Action::new("Stain");
        for (i, value) in [0.1, 0.05, 0.02].into_iter().enumerate() {
            let curve = action.curve_mut("base_color", i as _);
            curve.insert(1.0, value, Interpolation::Linear);
        }
        let before = material.graph.clone();
        apply_to_material(&action, 1.0, &mut material);
        let stained = kreate_math::SceneRgb::new(0.1, 0.05, 0.02);
        assert_eq!(material.base_color, stained);
        assert_ne!(material.graph, before);
        assert!(crate::material_library::has_own_finish(&material));
    }

    #[test]
    fn playback_loops_at_the_end_of_the_range() {
        let p = Playback {
            frame: 249.0,
            start: 1,
            end: 250,
            fps: 24.0,
        };
        // One frame on: 250, still inside.
        assert!((p.advanced(1.0 / 24.0) - 250.0).abs() < 1e-9);
        // Two on: past the end, back to the start.
        assert!((p.advanced(2.0 / 24.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_file_with_keys_out_of_order_is_put_right() {
        let mut c = curve(&[]);
        c.keys = vec![
            Keyframe {
                frame: 5.0,
                value: 1.0,
                interpolation: Interpolation::Linear,
                selected: false,
                slope: None,
                slope_in: None,
            },
            Keyframe {
                frame: 1.0,
                value: 0.0,
                interpolation: Interpolation::Linear,
                selected: false,
                slope: None,
                slope_in: None,
            },
            Keyframe {
                frame: 5.0,
                value: 9.0,
                interpolation: Interpolation::Linear,
                selected: false,
                slope: None,
                slope_in: None,
            },
            Keyframe {
                frame: f64::NAN,
                value: 0.0,
                interpolation: Interpolation::Linear,
                selected: false,
                slope: None,
                slope_in: None,
            },
        ];
        c.normalise();
        let frames: Vec<f64> = c.keys.iter().map(|k| k.frame).collect();
        assert_eq!(frames, vec![1.0, 5.0]);
    }

    fn two_curve_action() -> Action {
        let mut a = Action::new("A");
        for (f, v) in [(1.0, 0.0), (10.0, 5.0), (20.0, 2.0)] {
            a.curve_mut("location", 0)
                .insert(f, v, Interpolation::Linear);
            a.curve_mut("scale", 1).insert(f, v, Interpolation::Linear);
        }
        a.select_all_with(|_| false);
        a
    }

    fn selected(a: &Action, property: &str) -> Vec<f64> {
        a.curves
            .iter()
            .filter(|c| c.path.property.as_ref() == property)
            .flat_map(|c| c.keys.iter().filter(|k| k.selected).map(|k| k.frame))
            .collect()
    }

    #[test]
    fn a_range_selects_only_its_property_and_its_frames() {
        let mut a = two_curve_action();
        assert!(a.select_range(Some("location"), 9.5, 20.5, true));
        assert_eq!(selected(&a, "location"), vec![10.0, 20.0]);
        assert!(
            selected(&a, "scale").is_empty(),
            "a location row selected scale keys"
        );
        assert!(
            !a.select_range(Some("location"), 9.5, 20.5, true),
            "reselecting reported a change"
        );
    }

    #[test]
    fn moving_selected_keys_replaces_what_they_land_on_and_keeps_order() {
        let mut a = two_curve_action();
        a.select_range(None, 10.0, 10.0, true);
        assert!(a.move_selected(10.0));
        for curve in &a.curves {
            let frames: Vec<f64> = curve.keys.iter().map(|k| k.frame).collect();
            assert_eq!(frames, vec![1.0, 20.0], "{}", curve.path.property);
            // The key that moved is the one that stayed at 20: value 5, not 2.
            assert_eq!(curve.keys[1].value, 5.0);
        }
    }

    #[test]
    fn deleting_the_selection_leaves_the_rest_and_drops_empty_curves() {
        let mut a = two_curve_action();
        a.select_range(Some("scale"), 0.0, 100.0, true);
        a.select_range(Some("location"), 1.0, 1.0, true);
        assert!(a.delete_selected());
        assert_eq!(a.curves.len(), 1, "the emptied scale curve stayed");
        assert_eq!(a.curves[0].keys.len(), 2);
        assert!(
            !a.delete_selected(),
            "nothing selected, and something was deleted"
        );
    }

    #[test]
    fn interpolation_changes_only_the_selected_keys() {
        let mut a = two_curve_action();
        a.select_range(None, 1.0, 1.0, true);
        assert!(a.set_selected_interpolation(Interpolation::Constant));
        for curve in &a.curves {
            assert_eq!(curve.keys[0].interpolation, Interpolation::Constant);
            assert_eq!(curve.keys[1].interpolation, Interpolation::Linear);
        }
    }

    #[test]
    fn a_hand_set_slope_bends_the_curve_and_auto_gives_it_back() {
        let mut c = curve(&[
            (0.0, 0.0, Interpolation::Bezier),
            (10.0, 0.0, Interpolation::Bezier),
        ]);
        // Flat keys at the same value: auto is a straight line.
        assert!(c.evaluate(5.0).unwrap().abs() < 1e-12);
        c.keys[0].slope = Some(1.0);
        // Leaving upwards now, so the middle is above.
        assert!(c.evaluate(5.0).unwrap() > 0.5);
        assert_eq!(c.slope(0), 1.0);
        c.keys[0].slope = None;
        assert_eq!(c.slope(0), 0.0);
        // Keying the frame again keeps the handle.
        c.keys[0].slope = Some(2.0);
        c.insert(0.0, 3.0, Interpolation::Bezier);
        assert_eq!(c.keys[0].slope, Some(2.0));
        assert_eq!(c.keys[0].value, 3.0);
    }

    #[test]
    fn a_region_selects_by_value_as_well_as_frame() {
        let mut a = two_curve_action();
        // Keys of location X: (1,0) (10,5) (20,2). A box over values 1..6
        // between frames 5 and 25 takes 10 and 20, not 1.
        assert!(a.select_region("location", 0, (5.0, 25.0), (1.0, 6.0)));
        assert_eq!(selected(&a, "location"), vec![10.0, 20.0]);
        assert!(a.offset_selected_values(1.0));
        let x = a
            .curves
            .iter()
            .find(|c| c.path.property.as_ref() == "location")
            .unwrap();
        assert_eq!(
            x.keys.iter().map(|k| k.value).collect::<Vec<_>>(),
            vec![0.0, 6.0, 3.0]
        );
    }

    #[test]
    fn a_bone_path_reads_back_and_plays_onto_the_pose() {
        let path = bone_path("Upper Arm", "rotation_quaternion");
        assert_eq!(path, "pose.bones[\"Upper Arm\"].rotation_quaternion");
        assert_eq!(
            parse_bone_path(&path),
            Some(("Upper Arm", "rotation_quaternion"))
        );
        assert_eq!(parse_bone_path("location"), None);
        assert_eq!(
            describe(DatablockKind::Object, &path).map(|d| d.components),
            Some(4)
        );
        assert_eq!(
            describe(DatablockKind::Object, "location").map(|d| d.components),
            Some(3)
        );

        // Half a turn about X over ten frames, keyed as a quaternion.
        let mut a = Action::new("Wave");
        let q1 = DQuat::from_rotation_x(1.0);
        for (i, v) in [1.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
            a.curve_mut(&path, i as u8)
                .insert(1.0, v, Interpolation::Linear);
        }
        for (i, v) in [q1.w, q1.x, q1.y, q1.z].into_iter().enumerate() {
            a.curve_mut(&path, i as u8)
                .insert(11.0, v, Interpolation::Linear);
        }
        a.curve_mut(&bone_path("Upper Arm", "location"), 2)
            .insert(1.0, 0.5, Interpolation::Linear);
        let mut pose = crate::armature::Pose::default();
        apply_to_pose(&a, 11.0, &mut pose);
        let t = pose.transform("Upper Arm");
        assert!(t.rotation.dot(q1).abs() > 1.0 - 1e-12);
        assert_eq!(t.translation.z, 0.5);
        // Between the keys it is still a rotation.
        apply_to_pose(&a, 6.0, &mut pose);
        assert!((pose.transform("Upper Arm").rotation.length() - 1.0).abs() < 1e-12);
        // And an object transform ignores the bone's curves.
        let mut t = DTransform::IDENTITY;
        let mut angles = DVec3::ZERO;
        apply_to_object(&a, 11.0, &mut t, &mut angles);
        assert_eq!((t, angles), (DTransform::IDENTITY, DVec3::ZERO));
    }

    fn degrees(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x.to_radians(), y.to_radians(), z.to_radians())
    }

    #[test]
    fn a_turn_is_said_in_its_smallest_angles() {
        for angles in [
            degrees(0.0, 120.0, 0.0),
            degrees(0.0, -170.0, 0.0),
            degrees(20.0, 100.0, -30.0),
            degrees(0.0, 90.0, 0.0),
            degrees(0.0, -90.0, 35.0),
            degrees(150.0, 0.0, 0.0),
        ] {
            let back = to_euler(from_euler(angles));
            assert!((back - angles).length() < 1e-9, "{angles} came as {back}");
        }
    }

    /// Round and round on every axis at once: the angles nearest the last
    /// ones say the turn, and never leave them by more than it turned.
    #[test]
    fn the_nearest_angles_go_on_from_the_last_ones() {
        let at = |n: f64| degrees(7.0 * n, 40.0 * (n * 0.05).sin(), -11.0 * n);
        let mut last = at(0.0);
        for n in 1..400 {
            let should = at(n as f64);
            let q = from_euler(should);
            let now = nearest_euler(q, last);
            assert!((now - should).length() < 1e-9, "{n}: {now}, not {should}");
            assert!(from_euler(now).dot(q).abs() > 1.0 - 1e-12);
            last = now;
        }
        // And straight up, where X and Z turn about one line, the turn it
        // says is still the turn it was asked for.
        for near in [DVec3::ZERO, degrees(40.0, 80.0, 700.0)] {
            for up in [90.0, -90.0] {
                let q = from_euler(degrees(25.0, up, 60.0));
                let now = nearest_euler(q, near);
                assert!(from_euler(now).dot(q).abs() > 1.0 - 1e-9, "{now}");
                assert!((now - near).abs().max_element() <= std::f64::consts::PI + 1e-6);
            }
        }
        // What it already says stays to the last digit, whole turns and all.
        let said = degrees(0.0, 720.0 + 95.0, 0.0);
        assert_eq!(nearest_euler(from_euler(said), said), said);
    }

    #[test]
    fn extrapolation_holds_carries_on_or_repeats() {
        let mut c = FCurve::owned("location", 0);
        c.insert(10.0, 1.0, Interpolation::Linear);
        c.insert(20.0, 3.0, Interpolation::Linear);
        c.insert(30.0, 2.0, Interpolation::Linear);
        assert_eq!(c.evaluate(0.0), Some(1.0));
        assert_eq!(c.evaluate(40.0), Some(2.0));
        c.extrapolation = Extrapolation::Linear;
        // Along the first segment's slope (0.2 a frame) and the last's (-0.1).
        assert!((c.evaluate(0.0).unwrap() - (1.0 - 2.0)).abs() < 1e-12);
        assert!((c.evaluate(40.0).unwrap() - (2.0 - 1.0)).abs() < 1e-12);
        c.extrapolation = Extrapolation::Cyclic;
        // A period of twenty frames, both ways.
        for f in [12.5, 20.0, 27.0] {
            assert!((c.evaluate(f + 20.0).unwrap() - c.evaluate(f).unwrap()).abs() < 1e-12);
            assert!((c.evaluate(f - 40.0).unwrap() - c.evaluate(f).unwrap()).abs() < 1e-12);
        }
        // Inside the keys nothing changes.
        assert!((c.evaluate(15.0).unwrap() - 2.0).abs() < 1e-12);
    }

    #[test]
    fn smoothing_pulls_a_spike_down_and_leaves_the_ends() {
        let mut a = Action::new("A");
        let c = a.curve_mut("location", 0);
        for (f, v) in [(1.0, 0.0), (2.0, 4.0), (3.0, 0.0)] {
            c.insert(f, v, Interpolation::Linear);
        }
        assert!(a.smooth_selected());
        let v: Vec<f64> = a.curves[0].keys.iter().map(|k| k.value).collect();
        assert_eq!(v, vec![0.0, 2.0, 0.0]);
    }

    #[test]
    fn baking_keys_every_frame_and_keeps_the_shape() {
        let mut a = Action::new("A");
        let c = a.curve_mut("location", 0);
        c.insert(1.0, 0.0, Interpolation::Bezier);
        c.insert(9.0, 5.0, Interpolation::Bezier);
        let before: Vec<f64> = (1..=9)
            .map(|f| a.curves[0].evaluate(f as f64).unwrap())
            .collect();
        assert!(a.bake_selected());
        let c = &a.curves[0];
        assert_eq!(c.keys.len(), 9);
        assert!(c
            .keys
            .iter()
            .all(|k| k.interpolation == Interpolation::Linear));
        for (f, v) in (1..=9).zip(before) {
            assert!((c.evaluate(f as f64).unwrap() - v).abs() < 1e-12);
        }
    }
}
