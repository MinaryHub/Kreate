//! Faces and edges clicked on a body for one of its features: where an extrude
//! ends, the faces a shell takes off, the face a body is cut along, the edge a
//! sheet gets a flange on.
//!
//! The clicks are the application's; what they come to is here: which part of
//! the skin a click is on, and the line to run when there are enough.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{DAffine3, DVec3, Vec3};
use kreate_mesh::MeshData;
use kreate_reflect::{PropertyMap, PropertyValue as V};

/// What the clicks are for.
#[derive(Clone, Debug, PartialEq)]
pub enum For {
    /// Where an extrude ends, or what a split cuts along: a feature that is
    /// there, by its body and its place in it.
    Goal { body: String, index: u32 },
    /// The end of an extrude that is not made yet, and the rest of what it is
    /// to be.
    Extrude(PropertyMap),
    /// The faces a shell takes off: more of one that is there, or those of a
    /// new one.
    Shell { body: String, index: Option<u32> },
    /// The face a body is cut along.
    Split { body: String },
    /// The edges of a sheet that get a flange.
    Flange { body: String },
}

impl For {
    /// Whether it takes as many as are clicked, until Enter.
    pub fn several(&self) -> bool {
        matches!(self, For::Shell { .. })
    }

    /// The only body whose faces are asked for; any body's for the end of an
    /// extrude that is still to choose its own.
    pub fn body(&self) -> Option<&str> {
        match self {
            For::Extrude(_) => None,
            For::Goal { body, .. }
            | For::Shell { body, .. }
            | For::Split { body }
            | For::Flange { body } => Some(body),
        }
    }

    /// What the status line asks for.
    pub fn asks(&self) -> &'static str {
        match self {
            For::Goal { .. } | For::Extrude(_) => "feature-pick-end",
            For::Shell { .. } => "feature-pick-shell",
            For::Split { .. } => "feature-pick-split",
            For::Flange { .. } => "feature-pick-flange",
        }
    }
}

/// A piece of a body's skin, as it is shown under the pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    faces: Vec<u32>,
    /// Its outline, in the world.
    pub outline: Vec<[DVec3; 2]>,
}

/// The tool while it is on.
pub struct Tool {
    pub what: For,
    picked: Vec<(DVec3, Piece)>,
    skin: Option<Skin>,
}

impl Tool {
    pub fn new(what: For) -> Tool {
        Tool {
            what,
            picked: Vec::new(),
            skin: None,
        }
    }

    pub fn count(&self) -> usize {
        self.picked.len()
    }

    /// The outlines of what is picked.
    pub fn outlines(&self) -> Vec<[DVec3; 2]> {
        let all = self.picked.iter();
        all.flat_map(|(_, piece)| piece.outline.iter().copied())
            .collect()
    }

    /// The piece of `mesh` that `face` is of. What lies beside what in a mesh
    /// is worked out once, and the pointer asks with every move.
    pub fn piece(&mut self, mesh: &Arc<MeshData>, place: DAffine3, face: u32) -> Piece {
        let known = self.skin.take().filter(|s| Arc::ptr_eq(&s.mesh, mesh));
        let skin = known.unwrap_or_else(|| Skin::of(mesh));
        let piece = skin.piece(place, face);
        self.skin = Some(skin);
        piece
    }

    /// A click at a point of a piece: taken, or let go when it was taken
    /// already. The line to run, where one is enough.
    pub fn click(
        &mut self,
        at: DVec3,
        face: u32,
        piece: Piece,
    ) -> Option<(&'static str, PropertyMap)> {
        let there = self
            .picked
            .iter()
            .position(|(_, p)| p.faces.contains(&face));
        match there {
            Some(i) => {
                self.picked.remove(i);
            }
            None => self.picked.push((at, piece)),
        }
        if self.what.several() {
            return None;
        }
        let run = self.run();
        self.picked.clear();
        run
    }

    /// The line that does what the clicks said; `None` with none of them.
    pub fn run(&self) -> Option<(&'static str, PropertyMap)> {
        let points: Vec<f64> = self
            .picked
            .iter()
            .flat_map(|(at, _)| at.to_array())
            .collect();
        if points.is_empty() {
            return None;
        }
        let mut p = PropertyMap::new();
        if let Some(body) = self.what.body() {
            p.set("body", V::Text(body.to_string()));
        }
        Some(match &self.what {
            For::Goal { index, .. } => {
                p.set("index", V::Int(i64::from(*index)));
                p.set("to_face", V::Floats(points));
                ("feature.set", p)
            }
            For::Extrude(rest) => {
                let mut p = rest.clone();
                p.set("to_face", V::Floats(points));
                ("feature.extrude", p)
            }
            For::Shell { index: Some(i), .. } => {
                p.set("index", V::Int(i64::from(*i)));
                p.set("faces", V::Floats(points));
                p.set("more_faces", V::Bool(true));
                ("feature.set", p)
            }
            For::Shell { index: None, .. } => {
                p.set("faces", V::Floats(points));
                ("feature.shell", p)
            }
            For::Split { .. } => {
                p.set("face", V::Floats(points));
                ("feature.split", p)
            }
            For::Flange { .. } => {
                p.set("edges", V::Floats(points));
                ("feature.flange", p)
            }
        })
    }
}

/// What lies beside what in a mesh, and the way each face looks.
struct Skin {
    mesh: Arc<MeshData>,
    normals: Vec<Vec3>,
    beside: HashMap<[u32; 2], Vec<u32>>,
}

/// How far two faces beside each other lean apart and are one flat one; and how
/// far, and are one round one.
const FLAT: f32 = 0.5;
const ROUND: f32 = 24.0;

impl Skin {
    fn of(mesh: &Arc<MeshData>) -> Skin {
        let p = mesh.positions();
        let mut normals = Vec::with_capacity(mesh.num_faces() as usize);
        let mut beside: HashMap<[u32; 2], Vec<u32>> = HashMap::new();
        for face in 0..mesh.num_faces() {
            let ring = mesh.face_verts(face);
            let mut normal = Vec3::ZERO;
            for (i, a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                normal += p[*a as usize].cross(p[b as usize]);
                let edge = [(*a).min(b), (*a).max(b)];
                beside.entry(edge).or_default().push(face);
            }
            normals.push(normal.normalize_or_zero());
        }
        Skin {
            mesh: mesh.clone(),
            normals,
            beside,
        }
    }

    fn edges(&self, face: u32) -> impl Iterator<Item = [u32; 2]> + '_ {
        let ring = self.mesh.face_verts(face);
        (0..ring.len()).map(move |i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            [a.min(b), a.max(b)]
        })
    }

    /// Whether the skin goes on over an edge from one face to another.
    fn goes_on(&self, from: u32, to: u32, round: bool) -> bool {
        let lean = self.normals[from as usize].dot(self.normals[to as usize]);
        let flat = lean > FLAT.to_radians().cos();
        match round {
            false => flat,
            true => !flat && lean > ROUND.to_radians().cos(),
        }
    }

    fn piece(&self, place: DAffine3, face: u32) -> Piece {
        if face as usize >= self.normals.len() {
            return Piece::default();
        }
        let of = |round: bool| {
            let mut faces = vec![face];
            let mut seen: std::collections::HashSet<u32> = faces.iter().copied().collect();
            let mut at = 0;
            while let Some(from) = faces.get(at).copied() {
                at += 1;
                for edge in self.edges(from) {
                    for to in self.beside[&edge].iter().copied() {
                        if self.goes_on(from, to, round) && seen.insert(to) {
                            faces.push(to);
                        }
                    }
                }
            }
            faces
        };
        // A flat face, whole; or, for one strip of a round one, the strips on
        // either side of it.
        let mut faces = of(false);
        if faces.len() == 1 {
            faces = of(true);
        }
        let inside: std::collections::HashSet<u32> = faces.iter().copied().collect();
        let p = self.mesh.positions();
        let world = |v: u32| place.transform_point3(p[v as usize].as_dvec3());
        let mut outline = Vec::new();
        for f in &faces {
            for edge in self.edges(*f) {
                let within = self.beside[&edge].iter().filter(|f| inside.contains(f));
                if within.count() == 1 {
                    outline.push(edge.map(world));
                }
            }
        }
        Piece { faces, outline }
    }
}

/// The edge of a sheet metal body's plate that is nearest a point of the world,
/// in the world: the one a flange would go on.
pub fn plate_edge(doc: &kreate_scene::Document, body: &str, at: DVec3) -> Option<[DVec3; 2]> {
    use kreate_scene::feature::{plate_edge_at, sheet_plate, Shape};
    let (_, o) = doc.objects().find(|(_, o)| o.name == body)?;
    let sheet = |f: &&kreate_scene::feature::Feature| matches!(f.shape, Shape::SheetMetal { .. });
    let f = o.features.iter().find(sheet)?;
    let sketch = doc.world_transform(doc.object_by_uid(f.sketch)?);
    let plate = sheet_plate(doc, f)?;
    let point = sketch.inverse().transform_point3(at);
    let edge = plate_edge_at(&plate, point.truncate().to_array())?;
    let n = plate.outline.len();
    Some([edge, (edge + 1) % n].map(|i| {
        let p = plate.outline[i].as_dvec2();
        sketch.transform_point3(p.extend(0.0))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Arc<MeshData> {
        Arc::new(kreate_mesh::primitives::cube(2.0))
    }

    #[test]
    fn a_click_takes_a_whole_face_and_the_next_lets_it_go() {
        let mesh = cube();
        let mut tool = Tool::new(For::Shell {
            body: "Part".into(),
            index: None,
        });
        assert_eq!(tool.run(), None);
        let place = DAffine3::from_translation(DVec3::X);
        for face in [0, 1] {
            let piece = tool.piece(&mesh, place, face);
            assert_eq!(piece.faces, [face]);
            assert_eq!(piece.outline.len(), 4);
            assert_eq!(tool.click(DVec3::splat(f64::from(face)), face, piece), None);
        }
        assert_eq!(tool.outlines().len(), 8);
        let piece = tool.piece(&mesh, place, 0);
        tool.click(DVec3::ZERO, 0, piece);
        let (op, p) = tool.run().expect("one is left");
        assert_eq!(op, "feature.shell");
        assert_eq!(p.get("faces"), Some(&V::Floats(vec![1.0; 3])));
        assert_eq!(p.get("body"), Some(&V::Text("Part".into())));
    }

    #[test]
    fn a_round_face_is_one_piece_and_the_flat_ones_are_not_of_it() {
        let mesh = Arc::new(kreate_mesh::primitives::cylinder(1.0, 2.0, 32));
        let mut tool = Tool::new(For::Goal {
            body: "Part".into(),
            index: 2,
        });
        let side = (0..mesh.num_faces())
            .find(|f| mesh.face_verts(*f).len() == 4)
            .expect("a side");
        let piece = tool.piece(&mesh, DAffine3::IDENTITY, side);
        assert_eq!(piece.faces.len(), 32);
        // One click is enough for an end, and the tool is empty after it.
        let (op, p) = tool.click(DVec3::Z, side, piece).expect("a line");
        assert_eq!((op, tool.count()), ("feature.set", 0));
        assert_eq!(p.get("to_face"), Some(&V::Floats(vec![0.0, 0.0, 1.0])));
        assert_eq!(p.get("index"), Some(&V::Int(2)));
    }

    #[test]
    fn an_extrude_keeps_what_it_was_to_be() {
        let mut rest = PropertyMap::new();
        rest.set("operation", V::Enum(1));
        let mut tool = Tool::new(For::Extrude(rest));
        let piece = tool.piece(&cube(), DAffine3::IDENTITY, 0);
        let (op, p) = tool.click(DVec3::Y, 0, piece).expect("a line");
        assert_eq!(op, "feature.extrude");
        assert_eq!(p.get("operation"), Some(&V::Enum(1)));
        assert_eq!(p.get("to_face"), Some(&V::Floats(vec![0.0, 1.0, 0.0])));
    }
}
