//! What a drawing sheet is composed from, gathered out of the document: the
//! parts as they show, their exact shapes, the parts list, the holes that are
//! tapped. The same for the page on the screen, a file, a script and an
//! assistant, so they all have the same sheet.

use std::collections::HashMap;
use std::sync::Arc;

use kreate_io::sheet::{tie, Building, Job, Labels, Part, PartRow, Seen, Table, Thread};
use kreate_math::{DAffine3, DVec3};
use kreate_mesh::mech::METRIC;
use kreate_mesh::modifiers::BooleanOp;
use kreate_mesh::MeshData;
use kreate_scene::feature::Shape;
use kreate_scene::modifier::{EvalCtx, ModifierCache, ModifierKind};
use kreate_scene::sheet::{Anchor, Sheet};
use kreate_scene::{Document, ObjectId, Uid};

use crate::schedule;

/// How many faces parts without an exact shape may have together for them to
/// be drawn with those that have one, by the exact kernel. Over it the wait
/// is long, and all are drawn from their meshes.
const MOST_FACETS: u32 = 4000;

struct Piece {
    id: ObjectId,
    of: Uid,
    mesh: Arc<MeshData>,
    place: DAffine3,
    row: Option<usize>,
}

/// The parts a sheet draws, and what is known of them.
pub struct Stuff {
    pieces: Vec<Piece>,
    solids: Vec<Option<kreate_occt::Shape>>,
    /// All of them as one exact shape, when they can be.
    whole: Option<kreate_occt::Shape>,
    rows: Vec<PartRow>,
    threads: Vec<Thread>,
    /// What they are to a building, when there are walls among them.
    building: Option<Building>,
    /// What the tables on the sheet say.
    tables: Vec<Table>,
    metres_per_unit: f64,
    unit: String,
}

impl Stuff {
    /// What `sheet` draws of the document as it stands: the objects it names,
    /// or all that are shown.
    pub fn of(doc: &Document, sheet: &Sheet, cache: &mut ModifierCache, ctx: &EvalCtx) -> Stuff {
        Stuff::gather(doc, sheet, cache, ctx, true)
    }

    /// A number that changes when what [`Stuff::of`] gathers would: for one
    /// who keeps it to know when to gather it again.
    pub fn stamp(doc: &Document, sheet: &Sheet, cache: &mut ModifierCache, ctx: &EvalCtx) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        doc.design.length_unit.symbol().hash(&mut h);
        doc.design.density.to_bits().hash(&mut h);
        for s in &doc.design.storeys {
            (&s.name, s.level.to_bits(), s.height.to_bits()).hash(&mut h);
        }
        for g in &doc.design.grid {
            (&g.name, g.axis, g.at.to_bits()).hash(&mut h);
        }
        let tables = schedule::asked(sheet);
        tables.hash(&mut h);
        // The marks go by all the doors there are, drawn or not.
        let marked = schedule::marked(doc, sheet);
        marked.hash(&mut h);
        for (id, o) in doc.objects() {
            if marked && kreate_scene::modifier::is_opening(o) {
                (o.uid, &o.generator).hash(&mut h);
            }
            if !drawn(doc, id, &sheet.objects) {
                continue;
            }
            let Some(mesh) = cache.evaluated(doc, id, ctx) else {
                continue;
            };
            (o.uid, &o.name, Arc::as_ptr(&mesh) as usize).hash(&mut h);
            // A wall of other layers can have the shape it had.
            o.generator.hash(&mut h);
            for v in doc.world_transform(id).to_cols_array() {
                v.to_bits().hash(&mut h);
            }
            for slot in 0..64 {
                let Some(m) = doc.material_at(id, slot) else {
                    break;
                };
                (&m.name, m.density.map(f64::to_bits)).hash(&mut h);
            }
        }
        h.finish()
    }

    /// The parts alone, to find a point on them.
    pub fn meshes_of(doc: &Document, sheet: &Sheet) -> Stuff {
        let mut cache = ModifierCache::default();
        Stuff::gather(doc, sheet, &mut cache, &EvalCtx::default(), false)
    }

    fn gather(
        doc: &Document,
        sheet: &Sheet,
        cache: &mut ModifierCache,
        ctx: &EvalCtx,
        all: bool,
    ) -> Stuff {
        let mut pieces: Vec<Piece> = Vec::new();
        for (id, o) in doc.objects() {
            if !drawn(doc, id, &sheet.objects) {
                continue;
            }
            let Some(mesh) = cache.evaluated(doc, id, ctx) else {
                continue;
            };
            if mesh.num_faces() == 0 {
                continue;
            }
            pieces.push(Piece {
                id,
                of: o.uid,
                mesh,
                place: doc.world_transform(id),
                row: None,
            });
        }
        let unit = doc.design.length_unit;
        let mut stuff = Stuff {
            pieces,
            solids: Vec::new(),
            whole: None,
            rows: Vec::new(),
            threads: Vec::new(),
            building: None,
            tables: Vec::new(),
            metres_per_unit: unit.metres(),
            unit: unit.symbol().to_string(),
        };
        if all {
            stuff.list(doc, cache);
            let ids: Vec<ObjectId> = stuff.objects().collect();
            stuff.building = crate::building::of(doc, &ids, schedule::marked(doc, sheet));
            stuff.tables = schedule::tables(doc, &schedule::asked(sheet), &ids, cache, ctx);
            stuff.exact(doc);
            stuff.threads = threads(doc, &stuff.pieces);
        }
        stuff
    }

    /// The parts list: a part once, however many there are of it.
    fn list(&mut self, doc: &Document, cache: &mut ModifierCache) {
        let ids: Vec<ObjectId> = self.pieces.iter().map(|p| p.id).collect();
        let listed = kreate_scene::parts::flat_parts(doc, cache, Some(&ids));
        let mut row_of: HashMap<ObjectId, usize> = HashMap::new();
        for (i, row) in listed.iter().enumerate() {
            row_of.extend(row.objects.iter().map(|id| (*id, i)));
        }
        for piece in &mut self.pieces {
            piece.row = row_of.get(&piece.id).copied();
        }
        self.rows = listed
            .into_iter()
            .map(|r| PartRow {
                name: r.name,
                count: r.quantity,
                material: r.material,
            })
            .collect();
    }

    fn exact(&mut self, doc: &Document) {
        use kreate_scene::feature::exact;
        if !exact::enabled() {
            return;
        }
        self.solids = self
            .pieces
            .iter()
            .map(|p| exact::world_solid(doc, p.id))
            .collect();
        let without = self.pieces.iter().zip(&self.solids);
        let facets: u32 = without
            .filter(|(_, s)| s.is_none())
            .map(|(p, _)| p.mesh.num_faces())
            .sum();
        if self.solids.iter().all(Option::is_none) || facets > MOST_FACETS {
            return;
        }
        let made: Vec<Option<kreate_occt::Shape>> = self
            .pieces
            .iter()
            .zip(&self.solids)
            .map(|(p, s)| s.is_none().then(|| faceted(&p.mesh, p.place)).flatten())
            .collect();
        let each: Vec<&kreate_occt::Shape> = self
            .solids
            .iter()
            .zip(&made)
            .filter_map(|(s, m)| s.as_ref().or(m.as_ref()))
            .collect();
        if each.len() == self.pieces.len() {
            self.whole = kreate_occt::Shape::compound(&each);
        }
    }

    /// Nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The objects drawn.
    pub fn objects(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.pieces.iter().map(|p| p.id)
    }

    /// The parts list.
    pub fn rows(&self) -> &[PartRow] {
        &self.rows
    }

    /// One object of each line of the parts list, in its order.
    pub fn one_of_each(&self) -> Vec<Uid> {
        (0..self.rows.len())
            .filter_map(|r| self.pieces.iter().find(|p| p.row == Some(r)).map(|p| p.of))
            .collect()
    }

    /// Hands what a sheet is composed from to `f`.
    pub fn with_job<R>(&self, labels: &Labels, f: impl FnOnce(&Job) -> R) -> R {
        let parts = self.parts();
        let job = Job {
            exact: self.whole.as_ref(),
            rows: self.rows.clone(),
            threads: self.threads.clone(),
            building: self.building.as_ref(),
            tables: &self.tables,
            metres_per_unit: self.metres_per_unit,
            unit: self.unit.clone(),
            labels: labels.clone(),
            ..Job::new(&parts)
        };
        f(&job)
    }

    fn parts(&self) -> Vec<Part<'_>> {
        let mut out = Vec::with_capacity(self.pieces.len());
        for (i, p) in self.pieces.iter().enumerate() {
            out.push(Part {
                mesh: &p.mesh,
                place: p.place,
                solid: self.solids.get(i).and_then(Option::as_ref),
                of: Some(p.of),
                row: p.row,
            });
        }
        out
    }

    /// The box about the parts as a side sees them, in metres.
    pub fn seen_from(&self, side: kreate_scene::sheet::Side) -> Option<[kreate_math::DVec2; 2]> {
        let mut lo = kreate_math::DVec2::splat(f64::INFINITY);
        let mut hi = kreate_math::DVec2::splat(f64::NEG_INFINITY);
        for p in &self.pieces {
            for v in p.mesh.positions() {
                let at = side.project(p.place.transform_point3(v.as_dvec3()));
                lo = lo.min(at);
                hi = hi.max(at);
            }
        }
        lo.is_finite().then_some([lo, hi])
    }

    /// Points of the world tied to the parts they are on.
    pub fn tie(&self, points: &[DVec3]) -> Vec<Anchor> {
        let mut seen = Seen::default();
        self.with_job(&Labels::default(), |job| {
            points.iter().map(|p| tie(*p, job, &mut seen)).collect()
        })
    }
}

/// Whether what a sheet draws is a building, with walls, and is drawn as one.
pub fn is_building(doc: &Document, sheet: &Sheet) -> bool {
    doc.objects()
        .any(|(id, o)| kreate_scene::modifier::is_wall(o) && drawn(doc, id, &sheet.objects))
}

/// Whether an object is on a sheet of these, or of all that are shown when
/// it is of none.
fn drawn(doc: &Document, id: ObjectId, objects: &[Uid]) -> bool {
    let there = match objects {
        [] => doc.is_shown(id),
        _ => named_or_within(doc, id, objects),
    };
    let part = |o: &kreate_scene::Object| o.drawing.is_none() && o.mesh().is_some();
    there && doc.object(id).is_some_and(part)
}

/// Whether an object is one of these, or hangs from one of them: a wall named
/// has its doors.
fn named_or_within(doc: &Document, id: ObjectId, objects: &[Uid]) -> bool {
    let mut at = Some(id);
    for _ in 0..64 {
        let Some(o) = at.and_then(|id| doc.object(id)) else {
            return false;
        };
        if objects.contains(&o.uid) {
            // What is hidden in it is not drawn with it: a hole's cutter.
            return at == Some(id) || doc.object(id).is_some_and(|o| o.visible);
        }
        at = o.parent;
    }
    false
}

/// A mesh as a shape of the exact kernel, a flat face for each triangle: so
/// that parts that are only meshes hide, and are hidden by, exact ones.
pub fn faceted(mesh: &MeshData, place: DAffine3) -> Option<kreate_occt::Shape> {
    if !kreate_occt::available() || mesh.num_faces() == 0 {
        return None;
    }
    let positions: Vec<[f64; 3]> = mesh
        .positions()
        .iter()
        .map(|p| place.transform_point3(p.as_dvec3()).to_array())
        .collect();
    let triangles = mesh.triangulate().indices.as_chunks::<3>().0.to_vec();
    kreate_occt::Shape::from_triangles(&positions, &triangles)
}

/// The holes that are tapped: the hole features that say so, and the tapped
/// holes' cutters.
fn threads(doc: &Document, pieces: &[Piece]) -> Vec<Thread> {
    let mut out = Vec::new();
    for piece in pieces {
        let Some(o) = doc.object(piece.id) else {
            continue;
        };
        let active = kreate_scene::feature::active_features(doc, &o.features);
        let mut holes: Vec<Thread> = Vec::new();
        for f in &active {
            if matches!(
                f.shape,
                Shape::Pattern { .. } | Shape::Circular { .. } | Shape::Mirror { .. }
            ) {
                holes.iter_mut().for_each(|h| h.repeated = true);
            }
            let Shape::Hole {
                kind: 3,
                size,
                depth,
                through,
                ..
            } = f.shape
            else {
                continue;
            };
            let Some((sketch, size)) = doc.object_by_uid(f.sketch).zip(METRIC.get(size as usize))
            else {
                continue;
            };
            let world = doc.world_transform(sketch);
            let out = world.transform_vector3(DVec3::Z).normalize_or(DVec3::Z);
            for p in kreate_scene::feature::hole_points(doc, sketch) {
                holes.push(Thread {
                    at: world.transform_point3(p.extend(0.0)),
                    out,
                    name: size.name.into(),
                    drill: size.tap_drill() * 1e-3,
                    depth: (!through).then_some(depth),
                    repeated: false,
                });
            }
        }
        out.extend(holes);
        for m in o.modifiers.iter().filter(|m| m.enabled) {
            let ModifierKind::Boolean(b) = &m.kind else {
                continue;
            };
            if b.op != BooleanOp::Difference {
                continue;
            }
            let Some((id, cutter)) = doc
                .object_by_uid(b.operand)
                .and_then(|id| Some((id, doc.object(id)?)))
            else {
                continue;
            };
            // "Hole M6 tapped", and ".001" after a second one.
            let mut words = cutter.name.split_whitespace();
            let size = match (words.next(), words.next(), words.next()) {
                (Some("Hole"), Some(size), Some(last)) if last.starts_with("tapped") => {
                    METRIC.iter().find(|m| m.name == size)
                }
                _ => None,
            };
            let thread = words.next().is_some_and(|w| w.starts_with("thread"));
            let (Some(size), false) = (size, thread) else {
                continue;
            };
            let world = doc.world_transform(id);
            let up = world.transform_vector3(DVec3::Z);
            let Some(mesh) = cutter.mesh().and_then(|m| doc.mesh(m)) else {
                continue;
            };
            // How deep its walls go, below the plane it is put on, and
            // whether that is out of the part on the other side.
            let low = f64::from(mesh.bounds().min.z);
            let drill = size.tap_drill() * 1e-3;
            let point = f64::from(
                mesh.positions()
                    .iter()
                    .filter(|p| f64::from(p.truncate().length()) > drill * 0.25)
                    .map(|p| p.z)
                    .fold(f32::MAX, f32::min),
            );
            let foot = world.transform_point3(DVec3::Z * low);
            let way = up.normalize_or(DVec3::Z);
            let beyond = piece
                .mesh
                .positions()
                .iter()
                .map(|p| (piece.place.transform_point3(p.as_dvec3()) - foot).dot(way))
                .fold(f64::MAX, f64::min);
            out.push(Thread {
                at: world.translation,
                out: way,
                name: size.name.into(),
                drill,
                depth: (beyond < -1e-6).then_some(-point * up.length()),
                repeated: false,
            });
        }
    }
    out
}
