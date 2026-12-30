//! What a scene is made of and what it weighs: the parts list, and the mass
//! of one part.
//!
//! Two parts are the same when they are the same to make: the same shape at
//! the same size, of the same stuff, whether one is a linked copy of the
//! other or both were added on their own. And a part weighs what its pieces
//! do, each by the material it wears. Where nobody has said what a piece is
//! made of, there is no mass to give, and none is made up.

use std::collections::HashMap;

use kreate_math::{DAffine3, DVec3};
use kreate_mesh::attribute::names::MATERIAL_INDEX;
use kreate_mesh::MeshData;

use crate::design::DEFAULT_DENSITY;
use crate::document::{Document, Material, ObjectId};
use crate::modifier::{EvalCtx, ModifierCache};

/// How much a piece's faces have to be of one material for the piece to be
/// made of it: a painted stripe is not what a part is made of, but nor is the
/// plaster on one side of a wall.
const MOSTLY: f64 = 0.8;

/// How much there is of an object, in cubic metres, and what it weighs in
/// kilograms.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Weight {
    pub volume: f64,
    /// `None` where some of it is of nothing known.
    pub mass: Option<f64>,
}

impl Document {
    /// Kilograms per cubic metre of this material, or of the scene where that
    /// was set; `None` when neither says.
    pub fn known_density(&self, material: Option<&Material>) -> Option<f64> {
        let real = |d: &f64| d.is_finite() && *d > 0.0;
        let own = material.and_then(|m| m.density).filter(real);
        let scene = Some(self.design.density).filter(|d| real(d) && *d != DEFAULT_DENSITY);
        own.or(scene)
    }

    /// How much there is of `mesh`, as the object it is of wears it and `at`
    /// places it, and what it weighs: every closed piece by what most of it
    /// is made of, as a window's panes are glass and its frame is not.
    pub fn weight_of(&self, id: ObjectId, mesh: &MeshData, at: &DAffine3) -> Weight {
        let mut weight = Weight {
            volume: 0.0,
            mass: Some(0.0),
        };
        for piece in pieces(mesh, at) {
            weight.volume += piece.volume;
            let mut worn: Vec<(Option<f64>, f64)> = Vec::new();
            for (face, area) in &piece.faces {
                let of = self.made_of(id, slot_of(mesh, *face));
                let density = self.known_density(of.and_then(|m| self.material(m)));
                match worn.iter_mut().find(|(d, _)| *d == density) {
                    Some((_, sum)) => *sum += area,
                    None => worn.push((density, *area)),
                }
            }
            let all: f64 = worn.iter().map(|(_, a)| a).sum();
            let density = worn
                .iter()
                .find(|(_, a)| *a >= all * MOSTLY)
                .and_then(|(d, _)| *d);
            // Nothing's worth weighs nothing, whatever it is of.
            if piece.volume.abs() > 1e-15 {
                weight.mass = weight
                    .mass
                    .zip(density)
                    .map(|(mass, density)| mass + piece.volume * density);
            }
        }
        weight.volume = weight.volume.abs();
        weight.mass = weight.mass.map(f64::abs);
        weight
    }

    /// The names of the materials an object is made of, most of it first:
    /// painted red, a steel part is steel.
    pub fn materials_worn(&self, id: ObjectId, mesh: &MeshData) -> Vec<String> {
        let mut worn: Vec<(usize, f64)> = Vec::new();
        for face in 0..mesh.num_faces() as usize {
            let slot = slot_of(mesh, face);
            let area = square_of(&corners(mesh, face, &DAffine3::IDENTITY));
            match worn.iter_mut().find(|(s, _)| *s == slot) {
                Some((_, sum)) => *sum += area,
                None => worn.push((slot, area)),
            }
        }
        worn.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut names: Vec<String> = Vec::new();
        for (slot, _) in worn {
            let of = self.made_of(id, slot).and_then(|m| self.material(m));
            if let Some(m) = of {
                if !names.contains(&m.name) {
                    names.push(m.name.clone());
                }
            }
        }
        names
    }
}

/// The material slot a face is in.
fn slot_of(mesh: &MeshData, face: usize) -> usize {
    mesh.attributes()
        .get_i32(MATERIAL_INDEX)
        .and_then(|s| s.get(face))
        .map_or(0, |s| (*s).max(0) as usize)
}

fn corners(mesh: &MeshData, face: usize, at: &DAffine3) -> Vec<DVec3> {
    mesh.face_verts(face as _)
        .iter()
        .map(|v| at.transform_point3(mesh.positions()[*v as usize].as_dvec3()))
        .collect()
}

/// How big a face is.
fn square_of(p: &[DVec3]) -> f64 {
    (1..p.len().saturating_sub(1))
        .map(|k| (p[k] - p[0]).cross(p[k + 1] - p[0]))
        .sum::<DVec3>()
        .length()
        * 0.5
}

/// Part of a mesh that hangs together.
struct Piece {
    volume: f64,
    /// Its faces, and how big each is.
    faces: Vec<(usize, f64)>,
}

/// A mesh's pieces, each with what it holds: less than nothing for the wall
/// of a hollow inside another.
fn pieces(mesh: &MeshData, at: &DAffine3) -> Vec<Piece> {
    // Points in one place are one: a mesh from a CAD kernel, or one with
    // split normals, holds a point once for each face.
    let bounds = mesh.bounds();
    let grain = (f64::from(bounds.size().max_element()) * 1e-6).max(1e-9);
    let mut places: HashMap<[i64; 3], usize> = HashMap::new();
    let point: Vec<usize> = mesh
        .positions()
        .iter()
        .map(|p| {
            let key = p.as_dvec3().to_array().map(|c| (c / grain).round() as i64);
            let next = places.len();
            *places.entry(key).or_insert(next)
        })
        .collect();
    let mut under: Vec<usize> = (0..places.len()).collect();
    fn root(under: &mut [usize], mut i: usize) -> usize {
        while under[i] != i {
            under[i] = under[under[i]];
            i = under[i];
        }
        i
    }
    let faces = mesh.num_faces() as usize;
    for face in 0..faces {
        for pair in mesh.face_verts(face as _).windows(2) {
            let (a, b) = (point[pair[0] as usize], point[pair[1] as usize]);
            let (a, b) = (root(&mut under, a), root(&mut under, b));
            under[a] = b;
        }
    }
    // Measured from near by, for the sums to keep their digits.
    let middle = at.transform_point3(bounds.center().as_dvec3());
    let mut out: Vec<Piece> = Vec::new();
    let mut number: HashMap<usize, usize> = HashMap::new();
    for face in 0..faces {
        let Some(first) = mesh.face_verts(face as _).first() else {
            continue;
        };
        let of = root(&mut under, point[*first as usize]);
        let piece = *number.entry(of).or_insert_with(|| {
            out.push(Piece {
                volume: 0.0,
                faces: Vec::new(),
            });
            out.len() - 1
        });
        let p: Vec<DVec3> = corners(mesh, face, at)
            .iter()
            .map(|p| *p - middle)
            .collect();
        for k in 1..p.len().saturating_sub(1) {
            out[piece].volume += p[0].dot(p[k].cross(p[k + 1])) / 6.0;
        }
        out[piece].faces.push((face, square_of(&p)));
    }
    // Turned inside out by a mirrored transform, or as it was modelled: what
    // is negative as a whole is so for being that way round.
    if out.iter().map(|p| p.volume).sum::<f64>() < 0.0 {
        for piece in &mut out {
            piece.volume = -piece.volume;
        }
    }
    out
}

/// One row of the parts list.
#[derive(Clone, Debug, PartialEq)]
pub struct BomRow {
    /// Hierarchical item number (e.g. `"1"`, `"1.1"`, `"1.2"`, `"2"`).
    pub item_no: String,
    pub depth: usize,
    pub name: String,
    pub quantity: u32,
    /// What it is made of, most of it first.
    pub material: String,
    /// Along the part's own axes at the size it is in the scene, in metres.
    pub size: [f64; 3],
    /// Of one of it, in cubic metres. A part with others hanging from it is
    /// an assembly, and this is all of them and itself.
    pub volume: f64,
    /// Of one of it, in kilograms, likewise; `None` when what some of it is
    /// made of was never said.
    pub mass: Option<f64>,
    /// The objects this row counts: the parts, or the heads of assemblies.
    pub objects: Vec<ObjectId>,
    /// It is an assembly: what follows at the next depth is in it.
    pub assembly: bool,
}

/// Returns true if `id` is a real physical mesh part (not a camera, light,
/// sketch/drawing, or empty helper).
fn is_bom_part(doc: &Document, id: ObjectId) -> bool {
    doc.object(id).is_some_and(|obj| {
        obj.visible
            && obj.mesh().is_some()
            && obj.drawing.is_none()
            && obj.sketch_lines.is_empty()
            && obj.curve.is_none()
    })
}

/// A shape at the size it is, to tell another of the same by.
struct Known {
    points: Vec<DVec3>,
    corners: Vec<u32>,
    material: String,
}

/// The shapes met so far.
#[derive(Default)]
struct Shapes(Vec<Known>);

impl Shapes {
    /// Which of them this is, taken in when it is a new one. By every point
    /// of it, from its lowest corner on: a part made to the left hand has all
    /// the measures of the one to the right.
    fn which(&mut self, mesh: &MeshData, scale: DVec3, material: &str) -> usize {
        let points: Vec<DVec3> = mesh
            .positions()
            .iter()
            .map(|p| p.as_dvec3() * scale)
            .collect();
        let low = points
            .iter()
            .copied()
            .reduce(DVec3::min)
            .unwrap_or_default();
        let high = points
            .iter()
            .copied()
            .reduce(DVec3::max)
            .unwrap_or_default();
        let near = ((high - low).max_element() * 1e-5).max(1e-9);
        let same = |k: &Known| {
            k.material == material
                && k.points.len() == points.len()
                && k.corners == mesh.corner_verts()
                && k.points
                    .iter()
                    .zip(&points)
                    .all(|(a, b)| (*a - (*b - low)).abs().max_element() <= near)
        };
        if let Some(at) = self.0.iter().position(same) {
            return at;
        }
        self.0.push(Known {
            points: points.iter().map(|p| *p - low).collect(),
            corners: mesh.corner_verts().to_vec(),
            material: material.to_string(),
        });
        self.0.len() - 1
    }
}

/// A name without the number that made it its own: `Bracket.002`'s is
/// `Bracket`.
fn plain_name(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, n)) if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => name,
    }
}

/// Part of the tree: a part, or an assembly of what is in it.
struct Node {
    row: BomRow,
    /// Which shape it is itself; `None` for an empty that only groups.
    shape: Option<usize>,
    within: Vec<Node>,
}

impl Node {
    fn same(&self, other: &Node) -> bool {
        self.shape == other.shape
            // Two that only group are one assembly when what is in them is.
            && (self.shape.is_some() || !self.within.is_empty())
            && self.within.len() == other.within.len()
            && self
                .within
                .iter()
                .zip(&other.within)
                .all(|(a, b)| a.row.quantity == b.row.quantity && a.same(b))
    }
}

struct Lister<'a> {
    doc: &'a Document,
    children: HashMap<Option<ObjectId>, Vec<ObjectId>>,
    eval: &'a mut ModifierCache,
    shapes: Shapes,
}

impl Lister<'_> {
    fn nodes(&mut self, parent: Option<ObjectId>, depth: usize) -> Vec<Node> {
        let mut out: Vec<Node> = Vec::new();
        for id in self.children.remove(&parent).unwrap_or_default() {
            let Some(node) = self.node(id, depth) else {
                continue;
            };
            match out.iter_mut().find(|n| n.same(&node)) {
                Some(n) => {
                    n.row.quantity += 1;
                    n.row.objects.extend(node.row.objects);
                }
                None => out.push(node),
            }
        }
        // Each by the name its likes share, unless another part has it too.
        let name = |id: &ObjectId| self.doc.object(*id).map(|o| plain_name(&o.name));
        let shared: Vec<Option<&str>> = out
            .iter()
            .map(|n| {
                let first = name(n.row.objects.first()?)?;
                let all = n.row.objects.iter().all(|id| name(id) == Some(first));
                all.then_some(first)
            })
            .collect();
        for (i, node) in out.iter_mut().enumerate() {
            let Some(name) = shared[i] else { continue };
            if shared.iter().filter(|s| **s == Some(name)).count() == 1 {
                node.row.name = name.to_string();
            }
        }
        out
    }

    fn node(&mut self, id: ObjectId, depth: usize) -> Option<Node> {
        let doc = self.doc;
        let object = doc.object(id).filter(|o| o.visible)?;
        let within = self.nodes(Some(id), depth + 1);
        let part = is_bom_part(doc, id);
        if !part && within.is_empty() {
            return None;
        }
        let mut row = BomRow {
            item_no: String::new(),
            depth,
            name: object.name.clone(),
            quantity: 1,
            material: String::new(),
            size: [0.0; 3],
            volume: 0.0,
            mass: Some(0.0),
            objects: vec![id],
            assembly: !within.is_empty(),
        };
        let mut shape = None;
        let mesh = part
            .then(|| self.eval.evaluated(doc, id, &EvalCtx::still()))
            .flatten()
            .filter(|m| m.num_verts() > 0);
        if let Some(mesh) = mesh {
            let world = doc.world_transform(id);
            let (scale, _, _) = world.to_scale_rotation_translation();
            row.material = doc.materials_worn(id, &mesh).join(", ");
            row.size = (mesh.bounds().size().as_dvec3() * scale.abs()).to_array();
            let weight = doc.weight_of(id, &mesh, &world);
            (row.volume, row.mass) = (weight.volume, weight.mass);
            shape = Some(self.shapes.which(&mesh, scale, &row.material));
        }
        // What hangs from it is in it: a plate with bolts mated to it weighs
        // what they do too.
        for child in &within {
            let n = f64::from(child.row.quantity);
            row.volume += child.row.volume * n;
            row.mass = row.mass.zip(child.row.mass).map(|(a, b)| a + b * n);
        }
        Some(Node { row, shape, within })
    }
}

/// The parts list of the scene as it is shown: what stands on its own and
/// what hangs from it, the same parts counted, without cameras, lights,
/// drawings and empty helpers.
pub fn build_bom(doc: &Document) -> Vec<BomRow> {
    let mut children: HashMap<Option<ObjectId>, Vec<ObjectId>> = HashMap::new();
    for (id, o) in doc.objects() {
        children.entry(o.parent).or_default().push(id);
    }
    let nodes = Lister {
        doc,
        children,
        eval: &mut ModifierCache::new(),
        shapes: Shapes::default(),
    }
    .nodes(None, 0);
    fn write(nodes: Vec<Node>, prefix: &str, out: &mut Vec<BomRow>) {
        for (i, mut node) in nodes.into_iter().enumerate() {
            node.row.item_no = format!("{prefix}{}", i + 1);
            let prefix = format!("{}.", node.row.item_no);
            out.push(node.row);
            write(node.within, &prefix, out);
        }
    }
    let mut rows = Vec::new();
    write(nodes, "", &mut rows);
    rows
}

/// The parts list without its assemblies: every part that is one thing to
/// make or buy, and how many of it there are in all of the scene, or in these
/// objects of it.
pub fn flat_parts(
    doc: &Document,
    eval: &mut ModifierCache,
    of: Option<&[ObjectId]>,
) -> Vec<BomRow> {
    let parts = doc
        .objects()
        .map(|(id, _)| id)
        .filter(|id| is_bom_part(doc, *id) && doc.is_shown(*id))
        .filter(|id| of.is_none_or(|of| of.contains(id)))
        .collect();
    let nodes = Lister {
        doc,
        children: HashMap::from([(None, parts)]),
        eval,
        shapes: Shapes::default(),
    }
    .nodes(None, 0);
    let numbered = nodes.into_iter().enumerate().map(|(i, mut node)| {
        node.row.item_no = (i + 1).to_string();
        node.row
    });
    numbered.collect()
}

/// The parts list as a table for a spreadsheet, lengths in the unit given by
/// its metres and its symbol. Masses are left out where they are not known.
pub fn format_bom_csv(rows: &[BomRow], metres: f64, unit: &str) -> String {
    use std::fmt::Write as _;
    let mut csv = format!(
        "Item,Part,Quantity,Material,Size X ({unit}),Size Y ({unit}),Size Z ({unit}),Volume ({unit}3),Mass each (kg),Mass total (kg)\n"
    );
    let quote = |text: &str| {
        if text.contains([',', '"', '\n']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text.to_string()
        }
    };
    for r in rows {
        let [x, y, z] = r.size.map(|v| v / metres);
        let mass = |times: f64| {
            r.mass
                .map(|m| format!("{:.6}", m * times))
                .unwrap_or_default()
        };
        let _ = writeln!(
            csv,
            "{},{},{},{},{x:.4},{y:.4},{z:.4},{:.4},{},{}",
            r.item_no,
            quote(&r.name),
            r.quantity,
            quote(&r.material),
            r.volume / metres.powi(3),
            mass(1.0),
            mass(f64::from(r.quantity)),
        );
    }
    csv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Object, ObjectData};
    use kreate_math::DQuat;

    fn block(doc: &mut Document, name: &str, side: f32) -> ObjectId {
        doc.add_mesh_object(name, kreate_mesh::primitives::cube(side))
    }

    fn rows(bom: &[BomRow]) -> Vec<(&str, &str, u32)> {
        bom.iter()
            .map(|r| (&*r.item_no, &*r.name, r.quantity))
            .collect()
    }

    fn stuff(doc: &mut Document, name: &str, density: Option<f64>) -> crate::MaterialId {
        doc.add_material(Material {
            name: name.into(),
            density,
            ..Default::default()
        })
    }

    #[test]
    fn parts_added_on_their_own_are_counted_as_one() {
        let mut doc = Document::new();
        for (i, name) in ["Pin", "Pin.001", "Pin.002"].iter().enumerate() {
            let id = block(&mut doc, name, 0.01);
            let o = doc.object_mut(id).unwrap();
            o.transform.translation.x = i as f64;
            o.transform.rotation = DQuat::from_rotation_z(i as f64);
        }
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Pin", 3)]);
        assert_eq!(bom[0].objects.len(), 3);
        assert_eq!(bom[0].mass, None, "nobody said what it is of");
        // Another size of the same name: each keeps the name it has.
        block(&mut doc, "Pin.003", 0.02);
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Pin", 3), ("2", "Pin.003", 1)]);
        // Another material is another part.
        let steel = stuff(&mut doc, "Steel", Some(7850.0));
        let first = doc.objects().next().unwrap().0;
        doc.object_mut(first).unwrap().material_overrides = vec![Some(steel)];
        let bom = build_bom(&doc);
        assert_eq!(bom.len(), 3, "{bom:?}");
        assert_eq!(bom[0].material, "Steel");
        assert!((bom[0].mass.unwrap() - 0.00785).abs() < 1e-6);
        assert_eq!(bom[1].mass, None);
    }

    /// A left hand is not a right hand, however alike they measure.
    #[test]
    fn a_mirrored_part_is_another() {
        let wedge = |x: f32| {
            let mut m = kreate_mesh::primitives::cube(1.0);
            for p in m.positions_mut() {
                if p.z > 0.0 && p.y > 0.0 {
                    p.x += x;
                }
            }
            m
        };
        let mut doc = Document::new();
        doc.add_mesh_object("Left", wedge(0.3));
        doc.add_mesh_object("Right", wedge(-0.3));
        doc.add_mesh_object("Left.001", wedge(0.3));
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Left", 2), ("2", "Right", 1)]);
        let other = doc.add_mesh_object("Left.002", wedge(0.3));
        doc.object_mut(other).unwrap().transform.scale.x = -1.0;
        assert_eq!(build_bom(&doc).len(), 3);
    }

    #[test]
    fn a_part_weighs_what_its_pieces_do() {
        let mut doc = Document::new();
        // Two cubes in one mesh, one of glass and one of steel.
        let one = kreate_mesh::primitives::cube(0.1);
        let mut points = one.positions().to_vec();
        let count = points.len() as u32;
        points.extend(one.positions().iter().map(|p| *p + kreate_math::Vec3::X));
        let mut faces: Vec<Vec<u32>> = one.faces().map(<[u32]>::to_vec).collect();
        let half = faces.len();
        faces.extend(
            one.faces()
                .map(|f| f.iter().map(|v| v + count).collect::<Vec<u32>>()),
        );
        let mut mesh = MeshData::from_faces(points, &faces);
        let slots: Vec<i32> = (0..faces.len()).map(|f| i32::from(f >= half)).collect();
        mesh.attributes_mut().insert(
            MATERIAL_INDEX,
            kreate_mesh::attribute::Domain::Face,
            kreate_mesh::attribute::AttrData::I32(slots.into()),
        );
        let id = doc.add_mesh_object("Pair", mesh.clone());
        let held = doc.object(id).unwrap().mesh().unwrap();
        let glass = stuff(&mut doc, "Glass", Some(2500.0));
        let steel = stuff(&mut doc, "Steel", Some(7850.0));
        doc.set_mesh_slots(held, vec![Some(glass), Some(steel)]);
        assert_eq!(doc.materials_worn(id, &mesh), ["Glass", "Steel"]);
        let weight = doc.weight_of(id, &mesh, &DAffine3::IDENTITY);
        assert!((weight.volume - 0.002).abs() < 1e-8);
        assert!((weight.mass.unwrap() - 10.35).abs() < 1e-4, "{weight:?}");
        // Turned inside out by its place it weighs the same.
        let mirrored = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 1.0));
        let weight = doc.weight_of(id, &mesh, &mirrored);
        assert!((weight.mass.unwrap() - 10.35).abs() < 1e-4, "{weight:?}");
        // One of them of nothing known: nor is the whole, till the scene says.
        let odd = stuff(&mut doc, "Odd", None);
        doc.set_mesh_slots(held, vec![Some(glass), Some(odd)]);
        let weigh = |doc: &Document| doc.weight_of(id, &mesh, &DAffine3::IDENTITY).mass;
        assert_eq!(weigh(&doc), None);
        doc.design.density = 2000.0;
        assert!((weigh(&doc).unwrap() - 4.5).abs() < 1e-4);
    }

    #[test]
    fn a_hollow_is_not_weighed() {
        let mut doc = Document::new();
        doc.design.density = 2000.0;
        let out = kreate_mesh::primitives::cube(0.2);
        let within = kreate_mesh::primitives::cube(0.1);
        let mut points = out.positions().to_vec();
        let count = points.len() as u32;
        points.extend_from_slice(within.positions());
        let mut faces: Vec<Vec<u32>> = out.faces().map(<[u32]>::to_vec).collect();
        faces.extend(
            within
                .faces()
                .map(|f| f.iter().rev().map(|v| v + count).collect::<Vec<u32>>()),
        );
        let mesh = MeshData::from_faces(points, &faces);
        let id = doc.add_mesh_object("Shell", mesh.clone());
        let weight = doc.weight_of(id, &mesh, &DAffine3::IDENTITY);
        assert!((weight.volume - 0.007).abs() < 1e-8, "{weight:?}");
        assert!((weight.mass.unwrap() - 14.0).abs() < 1e-4, "{weight:?}");
    }

    #[test]
    fn what_hangs_from_a_part_is_in_it() {
        let mut doc = Document::new();
        let sub = doc.add_object(Object::new("Gearbox", ObjectData::Empty));
        for name in ["M4_Bolt", "M4_Bolt.001"] {
            let id = block(&mut doc, name, 0.01);
            doc.set_parent(id, Some(sub)).unwrap();
        }
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Gearbox", 1), ("1.1", "M4_Bolt", 2)]);
        assert!(bom[0].assembly && !bom[1].assembly);
        // The same assembly again is two of it, not a second list.
        let again = doc.add_object(Object::new("Gearbox.001", ObjectData::Empty));
        for name in ["M4_Bolt.002", "M4_Bolt.003"] {
            let id = block(&mut doc, name, 0.01);
            doc.set_parent(id, Some(again)).unwrap();
        }
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Gearbox", 2), ("1.1", "M4_Bolt", 2)]);
        // And without the assemblies there are four of the bolt.
        let flat = flat_parts(&doc, &mut ModifierCache::new(), None);
        assert_eq!(rows(&flat), [("1", "M4_Bolt", 4)]);
        let csv = format_bom_csv(&bom, 1e-3, "mm");
        assert!(
            csv.starts_with("Item,Part,Quantity,Material,Size X (mm),"),
            "{csv}"
        );
        assert!(csv.contains("\n1.1,M4_Bolt,2,,10.0000,"), "{csv}");
        assert!(csv.trim_end().ends_with(",,"), "no mass is made up: {csv}");
    }

    #[test]
    fn a_list_leaves_out_cameras_lights_and_helpers_and_adds_up_mass() {
        let mut doc = Document::new();
        doc.design.density = 7850.0;
        let cam = doc.add_camera(crate::Camera::default());
        doc.add_object(Object::new("Camera", ObjectData::Camera(cam)));
        let light = doc.add_light(crate::Light::default());
        doc.add_object(Object::new("Sun", ObjectData::Light(light)));
        doc.add_object(Object::new("Helper", ObjectData::Empty));
        let sub = doc.add_object(Object::new("Frame", ObjectData::Empty));
        // A 10 cm cube is 7.85 kg of steel.
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.1));
        for _ in 0..2 {
            let id = doc.add_object(Object::new("Block", ObjectData::Mesh(m)));
            doc.set_parent(id, Some(sub)).unwrap();
        }
        let bom = build_bom(&doc);
        assert_eq!(rows(&bom), [("1", "Frame", 1), ("1.1", "Block", 2)]);
        assert!((bom[1].mass.unwrap() - 7.85).abs() < 1e-3, "{bom:?}");
        assert!((bom[0].mass.unwrap() - 15.7).abs() < 1e-3, "{bom:?}");
    }

    #[test]
    fn a_list_measures_what_is_shown_at_its_size_and_a_parent_weighs_itself_too() {
        let mut doc = Document::new();
        doc.design.density = 2000.0;
        let m = doc.add_mesh(kreate_mesh::primitives::cube(0.1));
        let plate = doc.add_object(Object::new("Plate", ObjectData::Mesh(m)));
        // Two the same, one of them turned, and a linked copy half as big.
        for (name, scale, turn) in [("Pin", 1.0, 0.0), ("Pin", 1.0, 0.7), ("Stud", 0.5, 0.0)] {
            let id = doc.add_object(Object::new(name, ObjectData::Mesh(m)));
            let o = doc.object_mut(id).unwrap();
            o.transform.scale = DVec3::splat(scale);
            o.transform.rotation = DQuat::from_rotation_x(turn);
            doc.set_parent(id, Some(plate)).unwrap();
        }
        // A body made from features holds an empty mesh, as the operators
        // that start one leave it.
        let empty = doc.add_mesh(MeshData::empty());
        let hollow = doc.add_object(Object::new("Body", ObjectData::Mesh(empty)));
        doc.set_parent(hollow, Some(plate)).unwrap();
        let bom = build_bom(&doc);
        assert_eq!(
            rows(&bom),
            [
                ("1", "Plate", 1),
                ("1.1", "Pin", 2),
                ("1.2", "Stud", 1),
                ("1.3", "Body", 1)
            ]
        );
        assert!((bom[2].size[0] - 0.05).abs() < 1e-6, "{:?}", bom[2]);
        // The plate is 2 kg, its two pins as much each, the stud an eighth.
        assert!((bom[0].mass.unwrap() - 6.25).abs() < 1e-3, "{:?}", bom[0]);
        assert_eq!(bom[3].size, [0.0; 3], "nothing, not minus infinity");
    }

    #[test]
    fn a_list_measures_the_body_a_sketch_makes() {
        let mut doc = Document::new();
        doc.design.density = 2000.0;
        let corners = [(0.0, 0.0), (0.1, 0.0), (0.1, 0.1), (0.0, 0.1)]
            .map(|(x, y)| kreate_math::Vec3::new(x, y, 0.0));
        let square = MeshData::from_faces(corners.to_vec(), &[]);
        let sketch = doc.add_mesh_object("Sketch", square);
        doc.object_mut(sketch).unwrap().sketch_lines = vec![[0, 1], [1, 2], [2, 3], [3, 0]];
        let held = doc.add_mesh(MeshData::empty());
        let body = doc.add_object(Object::new("Body", ObjectData::Mesh(held)));
        doc.object_mut(body).unwrap().features = vec![crate::feature::Feature {
            sketch: doc.object_uid(sketch).unwrap(),
            shape: crate::feature::Shape::Extrude {
                distance: 0.2,
                symmetric: false,
                more: Default::default(),
            },
            seeds: vec![[0.05, 0.05]],
            operation: crate::feature::Operation::Join,
            order: 1,
            suppressed: false,
            name: String::new(),
        }];
        let bom = build_bom(&doc);
        assert_eq!(bom.len(), 1, "{bom:?}");
        assert!((bom[0].mass.unwrap() - 4.0).abs() < 1e-3, "{:?}", bom[0]);
        assert!((bom[0].size[2] - 0.2).abs() < 1e-6, "{:?}", bom[0]);
    }
}
