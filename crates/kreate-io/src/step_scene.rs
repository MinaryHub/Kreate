//! A scene as a STEP file, each part of it as exactly as it is known.
//!
//! [`crate::step`] writes what a part looks like: flat faces, and a great
//! many of them round a hole. This is for a scene where more is known of
//! some of its parts:
//!
//! - one that came out of a CAD file, and has the shape it came in, is said
//!   the way that file said it, word for word ([`kreate_mesh::CadSource`]);
//! - one of those that has been stretched or mirrored since, and a body that
//!   was made here from drawings, is the solid the CAD kernel makes of it;
//! - the rest go among them as flat faces.
//!
//! What hangs in what, what each thing is called and the colour it has are in
//! the file as they are in the scene, and a part that is there twice is said
//! once. None of it but the second needs the kernel.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use glam::{DAffine3, DMat3, DVec3};
use kreate_mesh::attribute::names;
use kreate_mesh::{CadSource, MeshData};
use kreate_scene::document::name_stem;
use kreate_scene::feature::exact;
use kreate_scene::{Document, ObjectId};
use rayon::prelude::*;

use crate::step::{self, escape, list, real, triple, Writer};
use crate::step_read::part::{self, Measures, Part, Units};

/// A scene as [`write`] says it.
pub struct StepScene {
    pub text: String,
    /// How many of its objects are in it as exactly as that, and how many as
    /// flat faces.
    pub exact: usize,
    pub faceted: usize,
}

/// The STEP file of the objects in `shown`, each with its mesh as it looks,
/// or `None` where nothing more is known of any of them than that.
///
/// They hang in the file from everything they hang from in the scene; from no
/// more than holds them together where they are only what was `selected`.
/// `name` is the file's, without what comes after the dot. What is not in a
/// unit already is in the one that is `metres_per_unit` metres, or in the one
/// all the rest is in.
pub fn write(
    doc: &Document,
    shown: &[(ObjectId, Arc<MeshData>)],
    selected: bool,
    name: &str,
    metres_per_unit: f64,
) -> Option<StepScene> {
    let mut forms = Forms::default();
    let mut tree = Tree::of(doc);
    for (id, mesh) in shown {
        if doc.object(*id).is_some() {
            let own = forms.take(doc, *id, mesh);
            let node = tree.reach(*id);
            tree.nodes[node].own = Some(own);
        }
    }
    let forms = forms.all;
    let mut products = Products::default();
    let (mut root, at) = products.of(&tree, tree.roots(selected), &forms, name)?;

    // One part and nothing else is a file of that part, with no assembly to
    // say where it stands: it is moved there itself.
    let mut moved = (!same(at, DAffine3::IDENTITY)).then_some(at);
    let open = |moved: Option<&DAffine3>| -> Vec<Option<Part>> {
        forms.par_iter().map(|f| f.open(moved)).collect()
    };
    let mut opened = open(moved.as_ref());
    if moved.is_some() && opened.iter().all(Option::is_none) {
        opened = open(None);
        let part = (root, at, products.all[root].name.clone());
        root = products.whole(name, vec![part]);
        moved = None;
    }

    let mut lengths = opened.iter().flatten().map(|p| p.measures.length);
    let first = lengths.next()?;
    let metres = if lengths.all(|l| (l - first).abs() <= first * 1e-9) {
        first
    } else if step::si_prefix(metres_per_unit).is_some() {
        metres_per_unit
    } else {
        1e-3
    };
    let count = |exact: bool| {
        let of = forms.iter().zip(&opened);
        of.filter(|(_, part)| part.is_some() == exact)
            .map(|(form, _)| form.shown)
            .sum()
    };
    let (exact, faceted) = (count(true), count(false));
    let parts: Vec<Part> = forms
        .par_iter()
        .zip(opened)
        .map(|(form, part)| part.unwrap_or_else(|| form.facets(metres, moved.as_ref())))
        .collect();

    let mut out = Out::new();
    let assembly = Measures {
        length: metres,
        angle: 1.0,
        uncertainty: Some(metres * 1e-6),
    };
    let mut put: Vec<Put> = Vec::with_capacity(products.all.len());
    for (product, name) in products.all[..=root].iter().zip(products.names()) {
        let made = match &product.what {
            What::Part(form) => out.part(&name, &parts[*form], &forms[*form].colours),
            What::Group(uses) => out.group(&name, uses, &put, &assembly),
        };
        put.push(made);
    }
    Some(StepScene {
        text: step::file("Kreate model", name, &out.w.text),
        exact,
        faceted,
    })
}

// ---------------------------------------------------------------------------
// The parts.

/// A colour as a screen has it, in millionths.
type Colour = [u32; 3];

/// A shape, which is said once however many objects have it.
struct Form<'a> {
    /// What the first of them is called, without its number and with it.
    stem: String,
    name: String,
    mesh: &'a MeshData,
    /// From where the mesh has it to where it is said to be.
    place: DAffine3,
    said: Said<'a>,
    /// Its colour, or that of each of its faces.
    colours: Vec<Option<Colour>>,
    /// How many objects have it.
    shown: usize,
}

enum Said<'a> {
    /// By the CAD file it is from.
    File(&'a [u8]),
    /// By the CAD kernel, as the text of a file.
    Kernel(String),
    /// By nothing but its mesh.
    Faces,
}

/// What tells one shape from another: where its mesh or its file is, how it
/// is stretched, and what else is said of it.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    of: usize,
    body: Option<ObjectId>,
    stretch: Option<[i64; 12]>,
    stem: String,
    colours: Vec<Option<Colour>>,
}

#[derive(Default)]
struct Forms<'a> {
    all: Vec<Form<'a>>,
    known: HashMap<Key, usize>,
    solids: Solids,
}

impl<'a> Forms<'a> {
    /// The form of an object, and where in the world that is.
    fn take(&mut self, doc: &Document, id: ObjectId, mesh: &'a Arc<MeshData>) -> (usize, DAffine3) {
        let world = doc.world_transform(id);
        let frame = upright(world);
        let stretch = frame.inverse() * world;
        let stretch = similar(stretch).unwrap_or(stretch);
        let object = doc.object(id).expect("shown");
        let source = mesh.cad_source();
        let cut = source.map_or(&[][..], |s| &s.solid.faces);

        // As its file has it, wherever that is.
        let as_said = source.and_then(|s| Some((s, rigid(stretch * s.place)?)));
        let key = Key {
            of: match source {
                Some(source) => source.solid.file.as_ptr() as usize,
                None => Arc::as_ptr(mesh) as usize,
            },
            body: (source.is_none() && !object.features.is_empty()).then_some(id),
            stretch: as_said.is_none().then(|| rounded(stretch)),
            stem: name_stem(&object.name).to_string(),
            colours: colours(doc, id, mesh, cut),
        };
        let at = as_said.map_or(frame, |(_, there)| frame * there);
        if let Some(form) = self.known.get(&key) {
            self.all[*form].shown += 1;
            return (*form, at);
        }
        let (said, place) = match as_said {
            Some((source, there)) => (Said::File(&source.solid.file), there.inverse() * stretch),
            None => {
                let solid = match source {
                    Some(source) => self.solids.of(mesh, source, stretch),
                    None => exact::placed_solid(doc, id, stretch)
                        .or_else(|| self.solids.modified(doc, id, mesh, stretch)),
                };
                let text = solid.and_then(|s| kreate_occt::step_text(&s));
                (text.map_or(Said::Faces, Said::Kernel), stretch)
            }
        };
        self.all.push(Form {
            stem: key.stem.clone(),
            name: object.name.clone(),
            mesh,
            place,
            said,
            colours: key.colours.clone(),
            shown: 1,
        });
        self.known.insert(key, self.all.len() - 1);
        (self.all.len() - 1, at)
    }
}

impl Form<'_> {
    /// What is said of it, for the file, `moved` so much: `None` where that
    /// is nothing, or damaged.
    fn open(&self, moved: Option<&DAffine3>) -> Option<Part> {
        match &self.said {
            Said::File(file) => part::open(&part::unpack(file)?, moved),
            Said::Kernel(text) => part::open(text, moved),
            Said::Faces => None,
        }
    }

    /// What it looks like, for the file, in units of `metres`.
    fn facets(&self, metres: f64, moved: Option<&DAffine3>) -> Part {
        let mut w = Writer::default();
        let place = moved.map_or(self.place, |by| *by * self.place);
        let shape = step::facets(&mut w, &escape(&self.stem), self.mesh, place, metres);
        Part {
            count: w.last,
            text: w.text,
            shapes: vec![shape],
            faces: Vec::new(),
            measures: Measures {
                length: metres,
                angle: 1.0,
                uncertainty: Some(metres * 1e-6),
            },
        }
    }
}

/// The colour that most of an object's mesh has. Where the mesh's faces are
/// known to be so many for each face of a CAD part, that of each of those.
fn colours(doc: &Document, id: ObjectId, mesh: &MeshData, cut: &[u32]) -> Vec<Option<Colour>> {
    let slots = mesh.attributes().get_i32(names::MATERIAL_INDEX);
    let mut of_slot: HashMap<i32, Option<Colour>> = HashMap::new();
    let mut colour = |face: usize| {
        let slot = slots.and_then(|s| s.get(face)).copied().unwrap_or(0);
        *of_slot.entry(slot).or_insert_with(|| {
            let material = doc.material_id_at(id, usize::try_from(slot).ok()?)?;
            let c = doc.material(material)?.base_color;
            Some([c.r, c.g, c.b].map(|v| {
                let v = f64::from(kreate_math::linear_to_srgb(v));
                (v.clamp(0.0, 1.0) * 1e6).round() as u32
            }))
        })
    };
    let faces = mesh.num_faces();
    let all = [faces];
    let known = cut.iter().map(|n| *n as usize).sum::<usize>() == faces as usize;
    let pieces = if known && !cut.is_empty() { cut } else { &all };
    let mut from = 0;
    let each = pieces.iter().map(|n| {
        let piece = from..from + *n as usize;
        from = piece.end;
        most(piece.map(&mut colour))
    });
    each.collect()
}

/// The colour there is most of: none, where that is what most are.
fn most(colours: impl Iterator<Item = Option<Colour>>) -> Option<Colour> {
    let mut count: BTreeMap<Option<Colour>, usize> = BTreeMap::new();
    for colour in colours {
        *count.entry(colour).or_default() += 1;
    }
    count.into_iter().max_by_key(|(_, n)| *n)?.0
}

/// The solids of parts that are not as their files have them any more, each
/// read once however many there are.
#[derive(Default)]
struct Solids {
    /// By where the file is in memory.
    read: HashMap<usize, Option<Solid>>,
}

struct Solid {
    shape: kreate_occt::Shape,
    /// How much surface it has, and where the middle of that is.
    surface: (f64, DVec3),
}

impl Solids {
    /// The solid `mesh` was cut from, put where `place` puts the mesh.
    /// `None` where there is no kernel to read it.
    fn of(
        &mut self,
        mesh: &MeshData,
        source: &CadSource,
        place: DAffine3,
    ) -> Option<kreate_occt::Shape> {
        let file = &source.solid.file;
        let solid = self
            .read
            .entry(file.as_ptr() as usize)
            .or_insert_with(|| Solid::read(file))
            .as_ref()?;
        if !alike(solid.surface, surface(mesh, source.place.inverse())?) {
            return None;
        }
        placed(&solid.shape, place * source.place)
    }

    /// The solid of an object whose modifiers join others to it and cut them
    /// out of it: a part with holes drilled in it, a shaft with its keyway. As
    /// `mesh` shows it, put where `place` puts that. `None` where it has other
    /// modifiers too, or one of the objects is no solid.
    fn modified(
        &mut self,
        doc: &Document,
        id: ObjectId,
        mesh: &MeshData,
        place: DAffine3,
    ) -> Option<kreate_occt::Shape> {
        if !exact::enabled() {
            return None;
        }
        let solid = self.with_modifiers(doc, id, 0)?;
        // What is drawn as a thread and said as a plain shank or a drilled hole
        // is a little of a part; more than that is something gone wrong.
        let (own, shown) = (solid.volume(), volume(mesh));
        let near = (own - shown).abs() <= 0.15 * shown.abs() && own > 0.0;
        (near && solid.is_valid()).then_some(())?;
        placed(&solid, place)
    }

    /// The same in the object's own space, `deep` objects from the first.
    fn with_modifiers(
        &mut self,
        doc: &Document,
        id: ObjectId,
        deep: u32,
    ) -> Option<kreate_occt::Shape> {
        use kreate_scene::modifier::ModifierKind;
        if deep > 8 {
            return None;
        }
        let object = doc.object(id)?;
        let mut out = match object.features.is_empty() {
            false => placed(&*exact::own_solid(doc, id)?, DAffine3::IDENTITY)?,
            true => {
                let mesh = doc.mesh(object.mesh()?)?;
                let source = mesh.cad_source()?;
                let file = &source.solid.file;
                let read = self.read.entry(file.as_ptr() as usize);
                let solid = read.or_insert_with(|| Solid::read(file)).as_ref()?;
                placed(&solid.shape, source.place)?
            }
        };
        let own = doc.world_transform(id).inverse();
        for modifier in object.modifiers.iter().filter(|m| m.enabled) {
            let ModifierKind::Boolean(with) = &modifier.kind else {
                return None;
            };
            let other = doc.object_by_uid(with.operand)?;
            let solid = self.with_modifiers(doc, other, deep + 1)?;
            let solid = placed(&solid, own * doc.world_transform(other))?;
            use kreate_mesh::modifiers::BooleanOp;
            let op = match with.op {
                BooleanOp::Union => kreate_occt::Boolean::Join,
                BooleanOp::Difference => kreate_occt::Boolean::Cut,
                BooleanOp::Intersect => kreate_occt::Boolean::Common,
            };
            out = out.boolean(&solid, op)?;
        }
        Some(out)
    }
}

fn placed(shape: &kreate_occt::Shape, place: DAffine3) -> Option<kreate_occt::Shape> {
    let m = similar(place).unwrap_or(place).to_cols_array_2d();
    let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
    shape.transformed([row(0), row(1), row(2)])
}

fn volume(mesh: &MeshData) -> f64 {
    kreate_mesh::measure::mass_properties(mesh, |p| p).volume
}

/// Keeps a solid beside the mesh that is the triangles of it, as that of a
/// part of a CAD file is. False where the kernel cannot say it.
pub fn keep(mesh: &mut MeshData, solid: &kreate_occt::Shape) -> bool {
    let file = kreate_occt::step_text(solid).and_then(|text| part::pack(&text));
    let Some(file) = file else {
        return false;
    };
    let faces = Arc::new([]);
    mesh.set_cad_source(kreate_mesh::CadSolid { file, faces }, DAffine3::IDENTITY);
    true
}

/// The solid a mesh was cut from, in the mesh's own space and as the CAD
/// kernel's text of it ([`kreate_occt::Shape::to_brep_bytes`]).
///
/// `None` without the kernel, and for a mesh that is from no CAD file, has
/// another shape by now, or was not a whole solid there.
pub fn solid_of(mesh: &MeshData) -> Option<Vec<u8>> {
    let solid = Solids::default().of(mesh, mesh.cad_source()?, DAffine3::IDENTITY)?;
    let whole = solid.is_valid() && !solid.explode_solids().is_empty();
    whole.then(|| solid.to_brep_bytes()).flatten()
}

impl Solid {
    fn read(file: &[u8]) -> Option<Self> {
        if !kreate_occt::available() {
            return None;
        }
        let shape = kreate_occt::read_step_text(&part::unpack(file)?)?;
        let (area, middle) = shape.surface()?;
        Some(Self {
            shape,
            surface: (area, DVec3::from(middle)),
        })
    }
}

/// How much surface a mesh has where `place` puts it, and where the middle of
/// that is.
fn surface(mesh: &MeshData, place: DAffine3) -> Option<(f64, DVec3)> {
    let at: Vec<DVec3> = mesh
        .positions()
        .iter()
        .map(|p| place.transform_point3(p.as_dvec3()))
        .collect();
    let (mut area, mut middle) = (0.0, DVec3::ZERO);
    for face in mesh.faces() {
        let [first, rest @ ..] = face else { continue };
        let a = at[*first as usize];
        for edge in rest.windows(2) {
            let (b, c) = (at[edge[0] as usize], at[edge[1] as usize]);
            let twice = (b - a).cross(c - a).length();
            area += twice;
            middle += (a + b + c) * twice;
        }
    }
    (area > 0.0 && area.is_finite()).then(|| (area * 0.5, middle / (area * 3.0)))
}

/// Whether two surfaces, by how much of them there is and where the middle of
/// it is, can be one solid's: the one its own, the other its triangles'.
///
/// The mesh is of what the file says, so they are as good as always; not
/// where the kernel read the file another way, with a face left out or turned
/// inside out, and there the triangles are what was seen and are written.
fn alike(solid: (f64, DVec3), mesh: (f64, DVec3)) -> bool {
    let size = solid.0.max(mesh.0).sqrt();
    (solid.0 - mesh.0).abs() <= 0.05 * solid.0.max(mesh.0)
        && solid.1.distance(mesh.1) <= 0.05 * size
}

// ---------------------------------------------------------------------------
// Where they are.

/// The turn and the shift in a placement, without what it stretches.
fn upright(m: DAffine3) -> DAffine3 {
    let turn = || {
        let x = m.matrix3.x_axis.try_normalize()?;
        let y = m.matrix3.y_axis;
        let y = (y - x * y.dot(x)).try_normalize()?;
        Some(DMat3::from_cols(x, y, x.cross(y)))
    };
    DAffine3::from_mat3_translation(turn().unwrap_or(DMat3::IDENTITY), m.translation)
}

/// A placement that is a turn and a shift and no more, but for the rounding
/// of the numbers it was made with: without that.
fn rigid(m: DAffine3) -> Option<DAffine3> {
    let turn = upright(m);
    let off = (turn.matrix3 - m.matrix3).to_cols_array();
    off.iter().all(|v| v.abs() <= 1e-6).then_some(turn)
}

/// The same for one that makes everything larger or smaller besides, all of
/// it as much, or is a mirror. The kernel keeps a cylinder a cylinder through
/// that, and through nothing else.
fn similar(m: DAffine3) -> Option<DAffine3> {
    let size = m.matrix3.determinant();
    let size = size.abs().cbrt().copysign(size);
    if !size.is_normal() {
        return None;
    }
    let turn = rigid(DAffine3::from_mat3(m.matrix3 * size.recip()))?;
    // One that does nothing but for the rounding does nothing.
    let near = size.round();
    let size = if (size - near).abs() <= 1e-9 {
        near
    } else {
        size
    };
    Some(DAffine3::from_mat3_translation(
        turn.matrix3 * size,
        m.translation,
    ))
}

/// A placement in billionths, to tell two apart by.
fn rounded(m: DAffine3) -> [i64; 12] {
    m.to_cols_array().map(|v| (v * 1e9).round() as i64)
}

fn same(a: DAffine3, b: DAffine3) -> bool {
    rounded(a) == rounded(b)
}

// ---------------------------------------------------------------------------
// What hangs in what.

/// The objects that are shown, and all that they hang from.
struct Tree<'d> {
    doc: &'d Document,
    nodes: Vec<Node>,
    index: HashMap<ObjectId, usize>,
    /// Which object is before which in the scene.
    rank: HashMap<ObjectId, usize>,
}

struct Node {
    id: ObjectId,
    name: String,
    /// Where it stands in the world.
    frame: DAffine3,
    parent: Option<usize>,
    children: Vec<usize>,
    /// Its form, and where in the world that is.
    own: Option<(usize, DAffine3)>,
}

impl<'d> Tree<'d> {
    fn of(doc: &'d Document) -> Self {
        Self {
            doc,
            nodes: Vec::new(),
            index: HashMap::new(),
            rank: doc.objects().map(|(id, _)| id).zip(0..).collect(),
        }
    }

    /// The place of an object among the nodes, which come after what they
    /// hang from.
    fn reach(&mut self, id: ObjectId) -> usize {
        let (mut above, mut chain) = (None, Vec::new());
        let mut next = Some(id);
        let mut seen = HashSet::new();
        while let Some((id, object)) = next.and_then(|id| Some((id, self.doc.object(id)?))) {
            if let Some(known) = self.index.get(&id) {
                above = Some(*known);
                break;
            }
            // Nothing hangs from itself, but a damaged file can say so.
            if !seen.insert(id) {
                break;
            }
            chain.push((id, object));
            next = object.parent;
        }
        for (id, object) in chain.into_iter().rev() {
            let node = self.nodes.len();
            self.nodes.push(Node {
                id,
                name: object.name.clone(),
                frame: upright(self.doc.world_transform(id)),
                parent: above,
                children: Vec::new(),
                own: None,
            });
            if let Some(above) = above {
                self.nodes[above].children.push(node);
            }
            self.index.insert(id, node);
            above = Some(node);
        }
        above.expect("the object itself")
    }

    /// What hangs from nothing: the top of the file. Where only something was
    /// `selected`, that is no more than what holds it all together.
    fn roots(&self, selected: bool) -> Vec<usize> {
        let mut roots: Vec<usize> = (0..self.nodes.len())
            .filter(|i| self.nodes[*i].parent.is_none())
            .collect();
        while let (true, [only]) = (selected, &roots[..]) {
            let node = &self.nodes[*only];
            let ([child], None) = (&node.children[..], node.own) else {
                break;
            };
            roots = vec![*child];
        }
        self.sort(&mut roots);
        roots
    }

    fn sort(&self, nodes: &mut [usize]) {
        nodes.sort_by_key(|n| self.rank.get(&self.nodes[*n].id));
    }
}

/// What the file has: every part, and every group of them.
#[derive(Default)]
struct Products {
    /// A group comes after all that is in it.
    all: Vec<Product>,
    of_form: HashMap<usize, usize>,
    groups: HashMap<GroupKey, usize>,
}

type GroupKey = (String, Vec<(usize, [i64; 12])>);

struct Product {
    /// What the first object that is one is called, without its number and
    /// with it.
    stem: String,
    name: String,
    what: What,
}

enum What {
    /// The form it is.
    Part(usize),
    Group(Vec<Use>),
}

/// A product in a group: which, where in it, and what it is called there.
type Use = (usize, DAffine3, String);

impl Products {
    /// Everything below `roots`, as one product, and where in the world that
    /// is. `name` is what several of them together are called.
    fn of(
        &mut self,
        tree: &Tree<'_>,
        roots: Vec<usize>,
        forms: &[Form<'_>],
        name: &str,
    ) -> Option<(usize, DAffine3)> {
        let mut open = roots.clone();
        let mut below = HashSet::new();
        while let Some(node) = open.pop() {
            below.insert(node);
            open.extend(&tree.nodes[node].children);
        }
        let mut made: HashMap<usize, (usize, DAffine3)> = HashMap::new();
        // Those that hang from it come after it: from the last one on.
        for i in (0..tree.nodes.len()).rev().filter(|i| below.contains(i)) {
            let node = &tree.nodes[i];
            let own = node.own.map(|(form, at)| (self.part(form, forms), at));
            if let (Some(own), []) = (own, &node.children[..]) {
                made.insert(i, own);
                continue;
            }
            // The world is where the one that holds everything is.
            let frame = match roots[..] {
                [only] if only == i => DAffine3::IDENTITY,
                _ => node.frame,
            };
            let to = frame.inverse();
            let mut uses: Vec<Use> = Vec::new();
            uses.extend(own.map(|(product, at)| (product, to * at, node.name.clone())));
            let mut children = node.children.clone();
            tree.sort(&mut children);
            uses.extend(children.iter().filter_map(|child| {
                let (product, at) = made.get(child)?;
                Some((*product, to * *at, tree.nodes[*child].name.clone()))
            }));
            let group = self.group(name_stem(&node.name), &node.name, uses);
            made.insert(i, (group, frame));
        }
        match roots[..] {
            [] => None,
            [only] => made.get(&only).copied(),
            _ => {
                let uses = roots.iter().filter_map(|root| {
                    let (product, at) = made.get(root)?;
                    Some((*product, *at, tree.nodes[*root].name.clone()))
                });
                let uses = uses.collect();
                Some((self.whole(name, uses), DAffine3::IDENTITY))
            }
        }
    }

    fn part(&mut self, form: usize, forms: &[Form<'_>]) -> usize {
        if let Some(known) = self.of_form.get(&form) {
            return *known;
        }
        let product = self.add(&forms[form].stem, &forms[form].name, What::Part(form));
        self.of_form.insert(form, product);
        product
    }

    /// A group of these, or the one there is that has the same in it.
    fn group(&mut self, stem: &str, name: &str, uses: Vec<Use>) -> usize {
        let within = uses.iter().map(|(product, at, _)| (*product, rounded(*at)));
        let key = (stem.to_string(), within.collect());
        if let Some(known) = self.groups.get(&key) {
            // The first in the scene are the last here, and what each thing in
            // it is called is what it is called in the first.
            let product = &mut self.all[*known];
            product.name = name.to_string();
            product.what = What::Group(uses);
            return *known;
        }
        let product = self.add(stem, name, What::Group(uses));
        self.groups.insert(key, product);
        product
    }

    /// A group that no object is, of all there is in the file called `name`.
    fn whole(&mut self, name: &str, uses: Vec<Use>) -> usize {
        self.group(name, &format!("{name} assembly"), uses)
    }

    fn add(&mut self, stem: &str, name: &str, what: What) -> usize {
        self.all.push(Product {
            stem: stem.to_string(),
            name: name.to_string(),
            what,
        });
        self.all.len() - 1
    }

    /// What each of them is called in the file, no two the same: what its
    /// object is, and without the number on the end where that is free.
    fn names(&self) -> Vec<String> {
        let mut names = vec![String::new(); self.all.len()];
        let mut taken: HashSet<String> = HashSet::new();
        // One that has no number is the one the name is for.
        for plain in [true, false] {
            // The first in the scene are the last here.
            for (product, named) in self.all.iter().zip(&mut names).rev() {
                let Product { stem, name, .. } = product;
                if (stem == name) == plain {
                    let numbered = (1..).map(|n| format!("{name}.{n}"));
                    *named = [stem.clone(), name.clone()]
                        .into_iter()
                        .chain(numbered)
                        .find(|name| !taken.contains(name))
                        .expect("numbers do not end");
                    taken.insert(named.clone());
                }
            }
        }
        names
    }
}

// ---------------------------------------------------------------------------
// The file.

/// A product that is in the file: what others name it by.
struct Put {
    definition: u32,
    representation: u32,
    /// Its own axes, which are what is put somewhere in a group.
    axes: u32,
}

struct Out {
    w: Writer,
    product_context: u32,
    definition_context: u32,
    units: HashMap<[u64; 3], Units>,
    styles: HashMap<Colour, u32>,
    /// How many products have been put in groups.
    used: usize,
}

impl Out {
    fn new() -> Self {
        let mut w = Writer::default();
        let app = w.add("APPLICATION_CONTEXT('automotive design')");
        w.add(&format!(
            "APPLICATION_PROTOCOL_DEFINITION('international standard',\
             'automotive_design',2000,#{app})"
        ));
        let product_context = w.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
        let definition_context = w.add(&format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
        ));
        Self {
            w,
            product_context,
            definition_context,
            units: HashMap::new(),
            styles: HashMap::new(),
            used: 0,
        }
    }

    /// A space of its own for a representation: two that are put together are
    /// not to be in the same one.
    fn context(&mut self, measures: &Measures) -> u32 {
        let key = [
            measures.length.to_bits(),
            measures.angle.to_bits(),
            measures.uncertainty.map_or(0, f64::to_bits),
        ];
        let w = &mut self.w;
        let units = self.units.entry(key).or_insert_with(|| measures.units(w));
        units.context(w)
    }

    fn axes(&mut self, at: DAffine3, measures: &Measures) -> u32 {
        let origin = triple(at.translation / measures.length, measures.places());
        let origin = self.w.add(&format!("CARTESIAN_POINT('',{origin})"));
        let [z, x] = [at.matrix3.z_axis, at.matrix3.x_axis]
            .map(|axis| self.w.add(&format!("DIRECTION('',{})", triple(axis, 15))));
        self.w
            .add(&format!("AXIS2_PLACEMENT_3D('',#{origin},#{z},#{x})"))
    }

    /// The product whose shape a representation is.
    fn product(&mut self, name: &str, representation: u32, axes: u32) -> Put {
        let w = &mut self.w;
        let product = w.add(&format!(
            "PRODUCT('{name}','{name}','',(#{}))",
            self.product_context
        ));
        w.add(&format!(
            "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
        ));
        let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let definition = w.add(&format!(
            "PRODUCT_DEFINITION('design','',#{formation},#{})",
            self.definition_context
        ));
        let shape = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
        w.add(&format!(
            "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
        ));
        Put {
            definition,
            representation,
            axes,
        }
    }

    fn part(&mut self, name: &str, part: &Part, colours: &[Option<Colour>]) -> Put {
        let name = escape(name);
        let before = self.w.put(&part.text, part.count);
        let context = self.context(&part.measures);
        let axes = self.axes(DAffine3::IDENTITY, &part.measures);
        let mut kinds = part.shapes.iter().map(|s| step::representation_of(s.0));
        let kind = kinds
            .next()
            .filter(|first| kinds.all(|kind| kind == *first))
            .unwrap_or("SHAPE_REPRESENTATION");
        let shapes: Vec<u32> = part.shapes.iter().map(|(_, n)| n + before).collect();
        let items: Vec<u32> = std::iter::once(axes)
            .chain(shapes.iter().copied())
            .collect();
        let representation = self
            .w
            .add(&format!("{kind}('{name}',{},#{context})", list(&items)));
        let put = self.product(&name, representation, axes);

        // The colour most of it has is the solid's, and any other is on the
        // face that has it.
        let whole = most(colours.iter().copied());
        let mut styled: Vec<u32> = Vec::new();
        for shape in &shapes {
            styled.extend(whole.map(|c| self.styled(*shape, c)));
        }
        if part.faces.len() == colours.len() {
            for (face, colour) in part.faces.iter().zip(colours) {
                if let Some(colour) = colour.filter(|_| *colour != whole) {
                    styled.push(self.styled(face + before, colour));
                }
            }
        }
        if !styled.is_empty() {
            self.w.add(&format!(
                "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',{},#{context})",
                list(&styled)
            ));
        }
        put
    }

    fn styled(&mut self, item: u32, colour: Colour) -> u32 {
        let w = &mut self.w;
        let style = *self.styles.entry(colour).or_insert_with(|| {
            let [r, g, b] = colour.map(|c| real(f64::from(c) / 1e6, 6));
            let rgb = w.add(&format!("COLOUR_RGB('',{r},{g},{b})"));
            let of_fill = w.add(&format!("FILL_AREA_STYLE_COLOUR('',#{rgb})"));
            let fill = w.add(&format!("FILL_AREA_STYLE('',(#{of_fill}))"));
            let surface = w.add(&format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
            let side = w.add(&format!("SURFACE_SIDE_STYLE('',(#{surface}))"));
            let both = w.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
            w.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{both}))"))
        });
        w.add(&format!("STYLED_ITEM('',(#{style}),#{item})"))
    }

    fn group(&mut self, name: &str, uses: &[Use], put: &[Put], measures: &Measures) -> Put {
        let name = escape(name);
        let context = self.context(measures);
        let axes = self.axes(DAffine3::IDENTITY, measures);
        let mut all = vec![axes];
        for (_, at, _) in uses {
            all.push(self.axes(*at, measures));
        }
        let representation = self.w.add(&format!(
            "SHAPE_REPRESENTATION('{name}',{},#{context})",
            list(&all)
        ));
        let group = self.product(&name, representation, axes);
        for ((product, _, name), there) in uses.iter().zip(&all[1..]) {
            let Put {
                definition,
                representation: shape,
                axes: own,
            } = &put[*product];
            self.used += 1;
            let w = &mut self.w;
            let moves = w.add(&format!(
                "ITEM_DEFINED_TRANSFORMATION('','',#{own},#{there})"
            ));
            let placed = w.add(&format!(
                "(REPRESENTATION_RELATIONSHIP('','',#{shape},#{representation})\
                 REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{moves})\
                 SHAPE_REPRESENTATION_RELATIONSHIP())"
            ));
            let used = w.add(&format!(
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE('{}','{}','',#{},#{definition},$)",
                self.used,
                escape(name),
                group.definition
            ));
            let used = w.add(&format!(
                "PRODUCT_DEFINITION_SHAPE('Placement','Placement of an item',#{used})"
            ));
            w.add(&format!(
                "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{placed},#{used})"
            ));
        }
        group
    }
}
