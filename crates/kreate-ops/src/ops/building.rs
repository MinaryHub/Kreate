//! What a building is set out by: its storeys, one over the other, and the
//! lines of its grid. They are the document's, saved with it; plans are cut
//! and named by the storeys, and drawn over the grid.

use kreate_math::DVec3;
use kreate_scene::design::{GridLine, Storey};
use kreate_scene::expression::evaluate_in;
use kreate_scene::modifier::is_slab;
use kreate_scene::{DocMut, Document, ObjectId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<StoreyAdd>();
    registry.register::<StoreySet>();
    registry.register::<StoreyRemove>();
    registry.register::<StoreysFind>();
    registry.register::<StoreyCopy>();
    registry.register::<GridAdd>();
    registry.register::<GridSet>();
    registry.register::<GridRemove>();
}

fn failed<T>(why: impl Into<String>) -> Result<T, OpError> {
    Err(OpError::Failed(why.into()))
}

/// How high a storey is when nobody says.
const HEIGHT: f64 = 3.0;

/// How near below a floor something may start and still stand on it: its
/// boards, a door's sill.
const UNDER: f64 = 0.35;

/// The place in the list of the storey called `name`; the one that is
/// highest when none is named.
fn storey_asked(d: &Document, name: &str) -> Result<usize, OpError> {
    let all = &d.design.storeys;
    let name = name.trim();
    let found = match name {
        "" => (0..all.len()).max_by(|a, b| all[*a].level.total_cmp(&all[*b].level)),
        _ => all.iter().position(|s| s.name == name),
    };
    found.ok_or_else(|| {
        OpError::Failed(match all.is_empty() {
            true => "there are no storeys yet: building.storey_add".into(),
            false => {
                let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
                format!("no storey {name:?}: there is {}", names.join(", "))
            }
        })
    })
}

fn sort(d: &mut Document) {
    d.design.storeys.sort_by(|a, b| a.level.total_cmp(&b.level));
}

/// The name a new storey gets: `1F`, `2F` up from the ground, `B1`, `B2`
/// down from it.
fn storey_name(d: &Document, below: bool) -> String {
    let taken = |n: &String| d.design.storeys.iter().any(|s| s.name == *n);
    let name = |i: usize| {
        if below {
            format!("B{i}")
        } else {
            format!("{i}F")
        }
    };
    (1..).map(name).find(|n| !taken(n)).expect("endless")
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct StoreyAddParams {
    /// Its name; empty for the next: `2F` after `1F`.
    pub name: String,
    /// How high it is, floor to floor.
    #[param(min = 0.1, soft_max = 10.0, unit = "length")]
    pub height: f64,
    /// How many, one on the other.
    #[param(min = 1, max = 200, unit = "count")]
    pub count: u32,
    /// Under the lowest there is, not over the highest.
    pub below: bool,
    /// Its floor at a height of its own, not next to the others.
    pub at_level: bool,
    #[param(unit = "length")]
    pub level: f64,
}

impl Default for StoreyAddParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            height: HEIGHT,
            count: 1,
            below: false,
            at_level: false,
            level: 0.0,
        }
    }
}

/// Adds a storey over the others, or under them.
pub struct StoreyAdd;

impl Operator for StoreyAdd {
    type Params = StoreyAddParams;
    fn id() -> &'static str {
        "building.storey_add"
    }
    fn label() -> &'static str {
        "Add Storey"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !(params.height > 0.0 && params.height.is_finite() && params.level.is_finite()) {
            return failed("the height must be above zero");
        }
        let d = doc.document_mut();
        for k in 0..params.count.clamp(1, 200) {
            let given = params.name.trim();
            let name = match k {
                0 if !given.is_empty() => given.to_string(),
                _ => storey_name(d, params.below),
            };
            if d.design.storeys.iter().any(|s| s.name == name) {
                return failed(format!("there is a storey {name:?} already"));
            }
            let all = &d.design.storeys;
            let level = if params.at_level {
                params.level + params.height * f64::from(k)
            } else if params.below {
                let lowest = all.iter().map(|s| s.level).reduce(f64::min);
                lowest.unwrap_or(0.0) - params.height
            } else {
                let top = all.iter().max_by(|a, b| a.level.total_cmp(&b.level));
                top.map_or(0.0, |s| s.level + s.height)
            };
            crate::report::say(name.clone());
            d.design.storeys.push(Storey {
                name,
                level,
                height: params.height,
            });
            sort(d);
        }
        Ok(OpResult::Finished)
    }
}

/// The objects that hang from none, or from what is no part of the scene,
/// and where each stands: at its foot when it has a shape.
fn roots(d: &Document) -> Vec<(ObjectId, f64)> {
    d.objects()
        .filter(|(_, o)| o.parent.is_none())
        .map(|(id, o)| {
            let place = d.world_transform(id);
            let foot = o.mesh().and_then(|m| d.mesh(m)).map(|m| {
                let b = m.bounds();
                let floor = is_slab(o);
                (0..8)
                    .map(|i| {
                        let pick =
                            |bit: usize, a: f32, b: f32| if i >> bit & 1 == 0 { a } else { b };
                        // A floor is where its top is.
                        let low = if floor { b.max.z } else { b.min.z };
                        let p = kreate_math::Vec3::new(
                            pick(0, b.min.x, b.max.x),
                            pick(1, b.min.y, b.max.y),
                            pick(2, low, b.max.z),
                        );
                        place.transform_point3(p.as_dvec3()).z
                    })
                    .fold(f64::INFINITY, f64::min)
            });
            let z = foot
                .filter(|z| z.is_finite())
                .unwrap_or(place.translation.z);
            // One set a little into the floor stands on it all the same; a
            // sill board may hang under its wall's foot.
            (id, z.max(place.translation.z.min(z + UNDER)))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct StoreySetParams {
    /// The storey, by its name.
    pub storey: String,
    /// What is changed.
    #[param(variants("name", "level", "height"))]
    pub property: u32,
    /// What it is to be: a name, or a length, `3.2` or `3200mm`.
    pub value: String,
    /// Whether what stands on the floors that move goes with them.
    pub carry: bool,
}

impl Default for StoreySetParams {
    fn default() -> Self {
        Self {
            storey: String::new(),
            property: 0,
            value: String::new(),
            carry: true,
        }
    }
}

/// Changes a storey's name, its level, or its height. The storeys over it
/// go up or down with it, and what stands on them.
pub struct StoreySet;

impl Operator for StoreySet {
    type Params = StoreySetParams;
    fn id() -> &'static str {
        "building.storey_set"
    }
    fn label() -> &'static str {
        "Set Storey"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.storeys.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let at = storey_asked(d, &params.storey)?;
        let value = params.value.trim();
        if params.property == 0 {
            if value.is_empty() {
                return failed("a storey needs a name");
            }
            if d.design
                .storeys
                .iter()
                .enumerate()
                .any(|(i, s)| i != at && s.name == value)
            {
                return failed(format!("there is a storey {value:?} already"));
            }
            d.design.storeys[at].name = value.into();
            return Ok(OpResult::Finished);
        }
        let v = evaluate_in(value, 1.0, &|_| None)
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| OpError::Failed(format!("{value:?} is no length")))?;
        let was = d.design.storeys[at].clone();
        // From which floor up everything moves, and by how much.
        let (from, by) = match params.property {
            1 => (was.level, v - was.level),
            _ if v <= 0.0 => return failed("the height must be above zero"),
            _ => (was.level + was.height, v - was.height),
        };
        if params.carry && by.abs() > 1e-9 {
            let moving: Vec<ObjectId> = roots(d)
                .into_iter()
                .filter(|(_, z)| *z >= from - UNDER.min(was.height * 0.25))
                .map(|(id, _)| id)
                .collect();
            for id in moving {
                if let Some(o) = d.object_mut(id) {
                    o.transform.translation.z += by;
                }
            }
        }
        if params.property == 2 {
            d.design.storeys[at].height = v;
        } else {
            d.design.storeys[at].level = v;
        }
        for (i, s) in d.design.storeys.iter_mut().enumerate() {
            if i != at && s.level >= from - 1e-6 {
                s.level += by;
            }
        }
        sort(d);
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct StoreyRemoveParams {
    /// The storey, by its name; empty for the highest.
    pub storey: String,
}

/// Takes a storey off the list. What stands on it stays.
pub struct StoreyRemove;

impl Operator for StoreyRemove {
    type Params = StoreyRemoveParams;
    fn id() -> &'static str {
        "building.storey_remove"
    }
    fn label() -> &'static str {
        "Remove Storey"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.storeys.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let at = storey_asked(d, &params.storey)?;
        d.design.storeys.remove(at);
        Ok(OpResult::Finished)
    }
}

/// The floors a building has: where its rooms' and walls' feet are, with
/// room for a head between one and the next. From the lowest up, with the
/// top of the highest walls after them.
fn floors(d: &Document) -> Vec<f64> {
    let mut feet: Vec<(f64, f64)> = d
        .objects()
        .filter(|(id, _)| d.is_shown(*id))
        .filter_map(|(id, _)| super::walls::standing(d, id))
        .map(|w| (w.z[0], w.z[1]))
        .collect();
    feet.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<f64> = Vec::new();
    let mut top = f64::NEG_INFINITY;
    for (foot, head) in feet {
        if out.last().is_none_or(|f| foot - f > 1.8) {
            out.push(foot);
        }
        top = top.max(head);
    }
    if !out.is_empty() {
        out.push(top);
    }
    out
}

/// The storeys the walls and rooms there are stand in, those that are known
/// already by their names; none where there are no walls.
pub(crate) fn storeys_of(d: &Document) -> Vec<Storey> {
    let floors = floors(d);
    // The ground floor is the one nearest the ground.
    let ground = floors
        .iter()
        .enumerate()
        .take(floors.len().saturating_sub(1))
        .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .map_or(0, |(i, _)| i);
    let storey = |(i, w): (usize, &[f64])| {
        // One that was there keeps its name.
        let was = &d.design.storeys;
        let named = was.iter().find(|s| (s.level - w[0]).abs() < 0.05);
        Storey {
            name: match named {
                Some(s) => s.name.clone(),
                None if i >= ground => format!("{}F", i - ground + 1),
                None => format!("B{}", ground - i),
            },
            level: w[0],
            height: w[1] - w[0],
        }
    };
    floors.windows(2).enumerate().map(storey).collect()
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct StoreysFindParams {}

/// Makes the list of storeys from the walls and rooms there are: a storey
/// where some stand, as high as to the next.
pub struct StoreysFind;

impl Operator for StoreysFind {
    type Params = StoreysFindParams;
    fn id() -> &'static str {
        "building.storeys_find"
    }
    fn label() -> &'static str {
        "Storeys from Walls"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.objects()
            .any(|(_, o)| kreate_scene::modifier::is_wall(o))
    }
    fn execute(
        _params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let found = storeys_of(d);
        if found.is_empty() {
            return failed("there are no walls or rooms to find storeys by");
        }
        d.design.storeys = found;
        let names: Vec<&str> = d.design.storeys.iter().map(|s| s.name.as_str()).collect();
        crate::report::say(names.join(", "));
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct StoreyCopyParams {
    /// The storey, by its name; empty for the highest.
    pub storey: String,
    /// How many copies, one on the other.
    #[param(min = 1, max = 100, unit = "count")]
    pub count: u32,
}

impl Default for StoreyCopyParams {
    fn default() -> Self {
        Self {
            storey: String::new(),
            count: 1,
        }
    }
}

/// Copies everything that stands in a storey to new storeys on top of it;
/// those that were over it go up.
pub struct StoreyCopy;

impl Operator for StoreyCopy {
    type Params = StoreyCopyParams;
    fn id() -> &'static str {
        "building.storey_copy"
    }
    fn label() -> &'static str {
        "Copy Storey Up"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.storeys.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let at = storey_asked(d, &params.storey)?;
        let storey = d.design.storeys[at].clone();
        if storey.height <= 0.0 {
            return failed(format!("{} has no height", storey.name));
        }
        let count = params.count.clamp(1, 100);
        let top = storey.level + storey.height;
        let under = UNDER.min(storey.height * 0.25);
        // Lamps, cameras and what else has no shape is the scene's.
        let shaped = |d: &Document, id: ObjectId| {
            d.object(id)
                .is_some_and(|o| o.mesh().is_some() || o.curve.is_some())
        };
        let all = roots(d);
        let inside: Vec<ObjectId> = all
            .iter()
            .filter(|(id, z)| *z >= storey.level - under && *z < top - under && shaped(d, *id))
            .map(|(id, _)| *id)
            .collect();
        if inside.is_empty() {
            return failed(format!("nothing stands in {}", storey.name));
        }
        let up = storey.height * f64::from(count);
        for (id, z) in &all {
            if *z >= top - under {
                if let Some(o) = d.object_mut(*id) {
                    o.transform.translation.z += up;
                }
            }
        }
        for s in &mut d.design.storeys {
            if s.level >= top - 1e-6 {
                s.level += up;
            }
        }
        for k in 1..=count {
            let d = doc.document_mut();
            d.selection.clear();
            for id in &inside {
                d.selection.add(*id);
            }
            super::object::Duplicate::execute(
                &super::object::DuplicateParams {
                    linked: false,
                    children: true,
                },
                doc,
                ctx,
            )?;
            let d = doc.document_mut();
            for id in d.selection.objects.clone() {
                // What hangs from one of them goes with it.
                if let Some(o) = d.object_mut(id).filter(|o| o.parent.is_none()) {
                    o.transform.translation += DVec3::Z * storey.height * f64::from(k);
                }
            }
            let name = storey_name(d, false);
            crate::report::say(name.clone());
            d.design.storeys.push(Storey {
                name,
                level: storey.level + storey.height * f64::from(k),
                height: storey.height,
            });
            sort(d);
        }
        Ok(OpResult::Finished)
    }
}

/// The name after another: `B` after `A`, `AA` after `Z`, `3` after `2`,
/// `X4` after `X3`.
fn next_name(name: &str) -> String {
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        let (head, n) = name.split_at(name.len() - digits);
        let n: u64 = n.parse().unwrap_or(0);
        return format!("{head}{}", n + 1);
    }
    let mut letters: Vec<char> = name.chars().collect();
    for i in (0..letters.len()).rev() {
        match letters[i] {
            'Z' => letters[i] = 'A',
            'z' => letters[i] = 'a',
            c if c.is_ascii_alphabetic() => {
                letters[i] = (c as u8 + 1) as char;
                return letters.into_iter().collect();
            }
            _ => break,
        }
    }
    match name.is_empty() {
        true => "1".into(),
        false => format!("A{}", letters.into_iter().collect::<String>()),
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct GridAddParams {
    /// Which axis the lines are across: those at an X run along Y, and are
    /// `1`, `2`, `3`; those at a Y run along X, and are `A`, `B`, `C`.
    #[param(variants("x", "y"))]
    pub axis: u32,
    /// Where the first is along it.
    #[param(unit = "length")]
    pub at: f64,
    /// From one to the next.
    #[param(min = 0.01, soft_max = 20.0, unit = "length")]
    pub spacing: f64,
    #[param(min = 1, max = 200, unit = "count")]
    pub count: u32,
    /// The first one's name, the others counted on from it; empty for the
    /// next that is free.
    pub name: String,
    /// After the last there is across this axis, a spacing on, not at `at`.
    pub after_last: bool,
}

impl Default for GridAddParams {
    fn default() -> Self {
        Self {
            axis: 0,
            at: 0.0,
            spacing: 6.0,
            count: 1,
            name: String::new(),
            after_last: false,
        }
    }
}

/// Adds lines a building is set out by.
pub struct GridAdd;

impl Operator for GridAdd {
    type Params = GridAddParams;
    fn id() -> &'static str {
        "building.grid_add"
    }
    fn label() -> &'static str {
        "Add Grid Lines"
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if !(params.at.is_finite() && params.spacing.is_finite() && params.spacing > 0.0) {
            return failed("the spacing must be above zero");
        }
        let d = doc.document_mut();
        let axis = params.axis.min(1);
        let last = d
            .design
            .grid
            .iter()
            .filter(|g| g.axis == axis)
            .max_by(|a, b| a.at.total_cmp(&b.at))
            .cloned();
        let from = match &last {
            Some(l) if params.after_last => l.at + params.spacing,
            _ => params.at,
        };
        let mut name = match (params.name.trim(), &last) {
            ("", Some(l)) => next_name(&l.name),
            ("", None) => ["1", "A"][axis as usize].to_string(),
            (n, _) => n.to_string(),
        };
        for k in 0..params.count.clamp(1, 200) {
            while d.design.grid.iter().any(|g| g.name == name) {
                if k == 0 && !params.name.trim().is_empty() {
                    return failed(format!("there is a line {name:?} already"));
                }
                name = next_name(&name);
            }
            crate::report::say(name.clone());
            d.design.grid.push(GridLine {
                name: name.clone(),
                axis,
                at: from + params.spacing * f64::from(k),
            });
            name = next_name(&name);
        }
        let key = |g: &GridLine| (g.axis, g.at);
        d.design
            .grid
            .sort_by(|a, b| key(a).0.cmp(&key(b).0).then(key(a).1.total_cmp(&key(b).1)));
        Ok(OpResult::Finished)
    }
}

fn line_asked(d: &Document, name: &str) -> Result<usize, OpError> {
    let all = &d.design.grid;
    all.iter()
        .position(|g| g.name == name.trim())
        .ok_or_else(|| {
            let names: Vec<&str> = all.iter().map(|g| g.name.as_str()).collect();
            OpError::Failed(match names.is_empty() {
                true => "there are no grid lines yet: building.grid_add".into(),
                false => format!("no line {:?}: there is {}", name.trim(), names.join(", ")),
            })
        })
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct GridSetParams {
    /// The line, by its name.
    pub line: String,
    /// What is changed: its name, or where it is.
    #[param(variants("name", "at"))]
    pub property: u32,
    /// What it is to be: a name, or a length, `7.2` or `7200mm`.
    pub value: String,
}

/// Changes a grid line's name, or its place.
pub struct GridSet;

impl Operator for GridSet {
    type Params = GridSetParams;
    fn id() -> &'static str {
        "building.grid_set"
    }
    fn label() -> &'static str {
        "Set Grid Line"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.grid.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        let at = line_asked(d, &params.line)?;
        let value = params.value.trim();
        if params.property == 0 {
            if value.is_empty() {
                return failed("a line needs a name");
            }
            if d.design
                .grid
                .iter()
                .enumerate()
                .any(|(i, g)| i != at && g.name == value)
            {
                return failed(format!("there is a line {value:?} already"));
            }
            d.design.grid[at].name = value.into();
        } else {
            d.design.grid[at].at = evaluate_in(value, 1.0, &|_| None)
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| OpError::Failed(format!("{value:?} is no length")))?;
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct GridRemoveParams {
    /// The line, by its name; empty for all of them.
    pub line: String,
}

/// Takes a grid line away, or all of them.
pub struct GridRemove;

impl Operator for GridRemove {
    type Params = GridRemoveParams;
    fn id() -> &'static str {
        "building.grid_remove"
    }
    fn label() -> &'static str {
        "Remove Grid Line"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        !doc.design.grid.is_empty()
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document_mut();
        if params.line.trim().is_empty() {
            d.design.grid.clear();
        } else {
            let at = line_asked(d, &params.line)?;
            d.design.grid.remove(at);
        }
        Ok(OpResult::Finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::OperatorRegistry;

    struct Site(OperatorRegistry, History, Document);

    impl Site {
        fn new() -> Self {
            let mut r = OperatorRegistry::new();
            crate::register_builtin(&mut r);
            Self(r, History::new(), Document::new())
        }

        fn run(&mut self, line: &str) -> Result<(), String> {
            let line = format!("kreate.ops.{line}");
            let call = crate::script::parse_call(&self.0, &line).map_err(|e| e.to_string())?;
            let ctx = Context::default();
            let Self(r, h, d) = self;
            h.dispatch(r, d, &ctx, call.op_id, &call.params)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }

        /// Adds something, and names it.
        fn add(&mut self, name: &str, line: &str) {
            self.run(line).expect(line);
            let id = self.2.selection.active.expect("something new");
            self.2.object_mut(id).expect("there").name = name.into();
        }

        fn storeys(&self) -> Vec<(String, f64, f64)> {
            let round = |v: f64| (v * 1e6).round() / 1e6;
            let of = |s: &Storey| (s.name.clone(), round(s.level), round(s.height));
            self.2.design.storeys.iter().map(of).collect()
        }

        fn z(&self, name: &str) -> f64 {
            let (id, _) = self.2.objects().find(|(_, o)| o.name == name).expect(name);
            (self.2.world_transform(id).translation.z * 1e6).round() / 1e6
        }
    }

    #[test]
    fn storeys_stand_on_each_other_and_carry_what_is_in_them() {
        let mut s = Site::new();
        s.run("building.storey_add(count=2, height=3)").unwrap();
        s.run("building.storey_add(below=True, height=2.5)")
            .unwrap();
        let named = |n: &str, l: f64, h: f64| (n.to_string(), l, h);
        assert_eq!(
            s.storeys(),
            [
                named("B1", -2.5, 2.5),
                named("1F", 0.0, 3.0),
                named("2F", 3.0, 3.0)
            ]
        );
        s.add("Low", "object.add_room()");
        s.add("High", "object.add_room(location=(0, 0, 3))");
        // The ground floor higher: what is on the next goes up.
        s.run("building.storey_set(storey='1F', property='height', value='3400mm')")
            .unwrap();
        assert_eq!(s.storeys()[2], named("2F", 3.4, 3.0));
        assert_eq!((s.z("Low"), s.z("High")), (0.0, 3.4));
        s.run("building.storey_set(storey='1F', property='level', value='0.5')")
            .unwrap();
        assert_eq!(
            s.storeys()[0],
            named("B1", -2.5, 2.5),
            "what is under it stays"
        );
        assert_eq!((s.z("Low"), s.z("High")), (0.5, 3.9));
        s.run("building.storey_set(storey='2F', property='name', value='Attic')")
            .unwrap();
        assert!(s
            .run("building.storey_set(storey='1F', property='name', value='Attic')")
            .is_err());
        assert!(s
            .run("building.storey_set(storey='9F', property='name', value='x')")
            .is_err());
        s.run("building.storey_remove(storey='B1')").unwrap();
        assert_eq!(s.storeys().len(), 2);
    }

    #[test]
    fn storeys_are_found_from_the_walls_and_copied_with_what_is_in_them() {
        let mut s = Site::new();
        assert!(s.run("building.storeys_find()").is_err());
        s.add("A", "object.add_room(height=2.6)");
        s.add("Door", "object.add_door(in_wall=True)");
        s.add(
            "W",
            "object.add_wall(height=2.6, length=2, location=(8, 0, 0))",
        );
        s.add("B", "object.add_room(height=2.4, location=(0, 0, 2.9))");
        s.run("building.storeys_find()").unwrap();
        let named = |n: &str, l: f64, h: f64| (n.to_string(), l, h);
        assert_eq!(s.storeys(), [named("1F", 0.0, 2.9), named("2F", 2.9, 2.4)]);
        let before = s.2.objects().count();
        s.run("building.storey_copy(storey='1F', count=2)").unwrap();
        assert_eq!(
            s.storeys(),
            [
                named("1F", 0.0, 2.9),
                named("3F", 2.9, 2.9),
                named("4F", 5.8, 2.9),
                named("2F", 8.7, 2.4),
            ]
        );
        assert_eq!(s.z("B"), 8.7);
        // The room, its floor, its door and the wall, twice.
        let more = s.2.objects().count() - before;
        assert_eq!(more, 8);
        let doors: Vec<_> =
            s.2.objects()
                .filter(|(_, o)| kreate_scene::modifier::is_opening(o))
                .collect();
        assert_eq!(doors.len(), 3);
        assert!(doors.iter().all(|(_, o)| o.parent.is_some()));
    }

    #[test]
    fn a_grid_counts_its_lines_on() {
        let mut s = Site::new();
        s.run("building.grid_add(axis='x', count=3, spacing=6)")
            .unwrap();
        s.run("building.grid_add(axis='y', count=2, spacing=4.5, at=-1)")
            .unwrap();
        s.run("building.grid_add(axis='x', after_last=True, spacing=3)")
            .unwrap();
        let all = |s: &Site| -> Vec<(String, u32, f64)> {
            let g = &s.2.design.grid;
            g.iter().map(|g| (g.name.clone(), g.axis, g.at)).collect()
        };
        let line = |n: &str, a: u32, at: f64| (n.to_string(), a, at);
        assert_eq!(
            all(&s),
            [
                line("1", 0, 0.0),
                line("2", 0, 6.0),
                line("3", 0, 12.0),
                line("4", 0, 15.0),
                line("A", 1, -1.0),
                line("B", 1, 3.5),
            ]
        );
        s.run("building.grid_set(line='4', property='at', value='16500mm')")
            .unwrap();
        assert_eq!(all(&s)[3], line("4", 0, 16.5));
        assert!(s
            .run("building.grid_set(line='4', property='name', value='A')")
            .is_err());
        s.run("building.grid_remove(line='A')").unwrap();
        assert_eq!(all(&s).len(), 5);
        s.run("building.grid_remove()").unwrap();
        assert!(all(&s).is_empty());
        assert_eq!(next_name("Z"), "AA");
        assert_eq!(next_name("AZ"), "BA");
        assert_eq!(next_name("X9"), "X10");
    }
}
