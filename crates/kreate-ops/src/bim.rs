//! What a document is as a building, for an IFC file: each stretch of a wall
//! with its layers and the holes its doors and windows are set in, the rooms,
//! the slabs, everything in its storey, and how much there is of each.
//!
//! Read back from the lines that made the elements. One that was changed by
//! hand since is what it is by name, and goes as the faces it has.

use std::collections::HashMap;
use std::sync::Arc;

use kreate_io::ifc::Value;
use kreate_io::ifc::{rigid, Amount, Body, Corner, Element, Hole, Kind, Made, Material, Model};
use kreate_math::{DAffine3, DMat3, DVec2, DVec3, Vec3};
use kreate_mesh::arch::{self, Stretch};
use kreate_mesh::attribute::names::MATERIAL_INDEX;
use kreate_mesh::MeshData;
use kreate_reflect::OpParams as _;
use kreate_scene::design::DesignSettings;
use kreate_scene::modifier::{openings_against, ModifierKind};
use kreate_scene::{Document, ObjectId};

use crate::building::beside;
use crate::layers;
use crate::ops::arch::{
    build_line, stair_figures, AddColumnParams, AddCurtainWallParams, AddDoorParams,
    AddRailingParams, AddRoofParams, AddSlabParams, AddStairsParams, AddWallParams,
    AddWindowParams,
};
use crate::ops::walls::{line_of, openings_of, quantities, standing, words, AddRoomParams};
use crate::schedule;
use crate::script::Call;

/// How far a hole goes on past the faces it is through: two faces in one
/// place are a doubtful cut to many a program.
const PAST: f64 = 0.02;

/// These objects as a building. `seed` is what its identities are made from:
/// the same for the same document, so that an element is known again in a
/// later file.
pub fn model(doc: &Document, shown: &[(ObjectId, Arc<MeshData>)], name: &str, seed: &str) -> Model {
    let mut storeys = doc.design.storeys.clone();
    if storeys.is_empty() {
        storeys = crate::ops::building::storeys_of(doc);
    }
    let mut bounds = kreate_math::Aabb::EMPTY;
    for (id, mesh) in shown {
        let place = doc.world_transform(*id);
        for p in mesh.positions() {
            bounds = bounds.extend(place.transform_point3(p.as_dvec3()).as_vec3());
        }
    }
    if storeys.is_empty() {
        storeys.push(kreate_scene::design::Storey {
            // i18n-exempt: what other software is told
            name: "Ground Floor".into(),
            level: 0.0,
            height: 0.0,
        });
    }
    let (lo, hi) = (bounds.min.as_dvec3(), bounds.max.as_dvec3());
    let mut g = Gather {
        doc,
        m: Model {
            name: name.into(),
            seed: seed.into(),
            millimetres: doc.design.length_unit.metres() < 5e-3,
            storeys: storeys.clone(),
            grid: doc.design.grid.clone(),
            reach: [lo.truncate() - 2.0, hi.truncate() + 2.0],
            ..Default::default()
        },
        storeys: DesignSettings {
            storeys,
            ..Default::default()
        },
        materials: HashMap::new(),
        openings: HashMap::new(),
        types: schedule::types(doc),
    };
    let calls: Vec<Option<Call>> = shown.iter().map(|(id, _)| line_of(doc, *id)).collect();
    let opens = |c: &Option<Call>| {
        let op = c.as_ref().map(|c| c.op_id);
        matches!(op, Some("object.add_door" | "object.add_window"))
    };
    // The walls name the doors and windows in them.
    for ((id, mesh), call) in shown.iter().zip(&calls).filter(|(_, c)| opens(c)) {
        if let Some(call) = call {
            g.opening(*id, mesh, call);
        }
    }
    for ((id, mesh), call) in shown.iter().zip(&calls).filter(|(_, c)| !opens(c)) {
        g.element(*id, mesh, call.as_ref());
    }
    g.m
}

struct Gather<'a> {
    doc: &'a Document,
    m: Model,
    /// The storeys, to find one by a height.
    storeys: DesignSettings,
    /// The materials put in, by name.
    materials: HashMap<String, usize>,
    /// The doors and windows put in.
    openings: HashMap<ObjectId, usize>,
    /// Their marks, and what they are.
    types: HashMap<ObjectId, (String, String)>,
}

fn millimetres(v: f64) -> String {
    let mm = format!("{:.1}", v * 1e3);
    mm.trim_end_matches('0').trim_end_matches('.').into()
}

/// Upright, however it is turned.
fn is_upright(place: &DAffine3) -> bool {
    place.transform_vector3(DVec3::Z).normalize_or_zero().z > 0.999
}

/// What an outline goes round, the ways that bend by the middle of each.
fn area_of(outline: &[Corner]) -> f64 {
    let n = outline.len();
    let side = |i: usize| {
        let (a, b) = (outline[i].at, outline[(i + 1) % n].at);
        let straight = a.perp_dot(b) * 0.5;
        let Some(via) = outline[i].via else {
            return straight;
        };
        // And between the straight way and the arc.
        let bow = Stretch {
            from: a,
            to: b,
            bow: -(b - a).normalize_or_zero().perp_dot(via - a),
        };
        straight
            + bow
                .arc()
                .map_or(0.0, |(_, r, _, turn)| r * r * 0.5 * (turn - turn.sin()))
    };
    (0..n).map(side).sum::<f64>().abs()
}

impl Gather<'_> {
    fn storey(&self, z: f64) -> usize {
        // The foot of what stands on a floor is a little under it, or on it.
        self.storeys.storey_at(z + 0.05).unwrap_or(0)
    }

    fn key(&self, id: ObjectId) -> String {
        self.doc
            .object_uid(id)
            .map_or_else(String::new, |uid| uid.to_string())
    }

    fn name(&self, id: ObjectId) -> String {
        self.doc
            .object(id)
            .map_or_else(String::new, |o| o.name.clone())
    }

    fn put(&mut self, material: Material) -> usize {
        if let Some(i) = self.materials.get(&material.name) {
            return *i;
        }
        let i = self.m.materials.len();
        self.materials.insert(material.name.clone(), i);
        self.m.materials.push(material);
        i
    }

    /// The material an object has in a slot.
    fn material(&mut self, id: ObjectId, slot: usize) -> Option<usize> {
        let m = self.doc.material_at(id, slot)?;
        if let Some(i) = self.materials.get(&m.name) {
            return Some(*i);
        }
        Some(self.put(Material::of(self.doc, m)))
    }

    /// The faces of a mesh as they are, and what they are of.
    fn faces(
        &mut self,
        id: ObjectId,
        mesh: &Arc<MeshData>,
        place: &DAffine3,
        only: Vec<u32>,
    ) -> (Body, Made) {
        let slots = mesh.attributes().get_i32(MATERIAL_INDEX);
        let mut used: Vec<usize> = match slots {
            Some(slots) if only.is_empty() => slots.iter().map(|s| (*s).max(0) as usize).collect(),
            Some(slots) => {
                let of = |f: &u32| slots.get(*f as usize).map_or(0, |s| (*s).max(0) as usize);
                only.iter().map(of).collect()
            }
            None => vec![0],
        };
        used.sort_unstable();
        used.dedup();
        let count = used.last().map_or(1, |s| s + 1);
        let mut materials = vec![None; count];
        let mut of = Vec::new();
        for s in used {
            materials[s] = self.material(id, s);
            of.extend(materials[s].filter(|m| !of.contains(m)));
        }
        let body = Body::Faces {
            mesh: mesh.clone(),
            place: place.inverse() * self.doc.world_transform(id),
            materials,
            only,
        };
        let made = if of.is_empty() {
            Made::Unknown
        } else {
            Made::Of(of)
        };
        (body, made)
    }

    /// Whether an object is still what its line makes: not changed by hand,
    /// nor by a modifier other than the one that opens it.
    fn as_made(&self, id: ObjectId, call: &Call) -> bool {
        let Some(o) = self.doc.object(id) else {
            return false;
        };
        let plain = |m: &kreate_scene::modifier::ModifierInstance| {
            !m.enabled || matches!(m.kind, ModifierKind::Openings)
        };
        let mesh = o.mesh().and_then(|m| self.doc.mesh(m));
        let (Some(mesh), Ok(built)) = (mesh, build_line(call.op_id, &call.params)) else {
            return false;
        };
        let same = |(a, b): (&Vec3, &Vec3)| a.distance_squared(*b) < 1e-8;
        o.modifiers.iter().all(plain)
            && mesh.num_faces() == built.mesh.num_faces()
            && mesh.positions().len() == built.mesh.positions().len()
            && mesh
                .positions()
                .iter()
                .zip(built.mesh.positions())
                .all(same)
    }

    /// How much of an object there is, by its shape.
    fn weight(&self, id: ObjectId, mesh: &MeshData) -> Vec<(&'static str, Amount)> {
        let w = self.doc.weight_of(id, mesh, &self.doc.world_transform(id));
        let mut out = Vec::new();
        if w.volume > 0.0 {
            out.push(("NetVolume", Amount::Volume(w.volume)));
        }
        if let Some(mass) = w.mass.filter(|m| *m > 0.0) {
            out.push(("NetWeight", Amount::Weight(mass)));
        }
        out
    }

    /// A door or a window, in its own space, opening along its Y.
    fn opening(&mut self, id: ObjectId, mesh: &Arc<MeshData>, call: &Call) {
        let world = self.doc.world_transform(id);
        let mut place = rigid(&world);
        let hole = self.hole(id);
        let size = hole.map_or([0.0; 2], |(lo, hi)| [hi.x - lo.x, hi.z - lo.z]);
        let kind = if call.op_id == "object.add_door" {
            let p = AddDoorParams::from_map(&call.params);
            // Which way it opens, and which side it is hung on, seen that
            // way. A mirrored one opens the other way.
            let mirrored = world.matrix3.determinant() < 0.0;
            let mut left = p.handle_side == 0;
            if (p.swing == 0) == mirrored && !p.sliding {
                place *= DAffine3::from_rotation_z(std::f64::consts::PI);
                left = !left;
            }
            Kind::Door(
                match (p.sliding, p.leaves, left) {
                    (true, 2.., _) => "DOUBLE_DOOR_SLIDING",
                    (true, _, true) => "SLIDING_TO_LEFT",
                    (true, _, false) => "SLIDING_TO_RIGHT",
                    (false, 2.., _) => "DOUBLE_DOOR_SINGLE_SWING",
                    (false, _, true) => "SINGLE_SWING_LEFT",
                    (false, _, false) => "SINGLE_SWING_RIGHT",
                },
                size,
            )
        } else {
            let p = AddWindowParams::from_map(&call.params);
            let parts = match (p.style, p.sashes) {
                (0, _) => "SINGLE_PANEL",
                (4, _) => "DOUBLE_PANEL_HORIZONTAL",
                (2, 0..=2) | (_, 2) => "DOUBLE_PANEL_VERTICAL",
                (_, 0..=1) => "SINGLE_PANEL",
                (_, 3) => "TRIPLE_PANEL_VERTICAL",
                _ => "NOTDEFINED",
            };
            Kind::Window(parts, size)
        };
        let door = matches!(kind, Kind::Door(..));
        let (mark, about) = self.types.get(&id).cloned().unwrap_or_default();
        let mut e = Element::new(kind, self.key(id), self.name(id));
        let (body, made) = self.faces(id, mesh, &place, Vec::new());
        e.body.push(body);
        e.made = made;
        e.place = place;
        e.storey = self.storey(place.translation.z);
        if !mark.is_empty() {
            let set = if door {
                "Pset_DoorCommon"
            } else {
                "Pset_WindowCommon"
            };
            e.properties
                .push((set, vec![("Reference", Value::Name(mark.clone()))]));
        }
        (e.type_name, e.about) = (mark, about);
        let [w, h] = size;
        if w * h > 0.0 {
            let set = if door {
                "Qto_DoorBaseQuantities"
            } else {
                "Qto_WindowBaseQuantities"
            };
            let amounts = vec![
                ("Width", Amount::Length(w)),
                ("Height", Amount::Length(h)),
                ("Perimeter", Amount::Length((w + h) * 2.0)),
                ("Area", Amount::Area(w * h)),
            ];
            e.amounts = Some((set, amounts));
        }
        self.openings.insert(id, self.m.elements.len());
        self.m.elements.push(e);
    }

    /// The hole a door or window wants, in the space [`rigid`] gives it.
    fn hole(&self, id: ObjectId) -> Option<(DVec3, DVec3)> {
        let world = self.doc.world_transform(id);
        let (lo, hi) = arch::opening(self.doc.mesh(self.doc.object(id)?.mesh()?)?)?;
        let to = rigid(&world).inverse() * world;
        let (a, b) = (
            to.transform_point3(lo.as_dvec3()),
            to.transform_point3(hi.as_dvec3()),
        );
        Some((a.min(b), a.max(b)))
    }

    fn element(&mut self, id: ObjectId, mesh: &Arc<MeshData>, call: Option<&Call>) {
        let op = call.map_or("", |c| c.op_id);
        if let (Some(call), "object.add_wall" | "object.add_room") = (call, op) {
            if op == "object.add_room" {
                self.room(id, call);
            }
            if self.wall(id, mesh, call) {
                return;
            }
        }
        let world = self.doc.world_transform(id);
        let scale = {
            let m = world.matrix3;
            DVec3::new(m.x_axis.length(), m.y_axis.length(), m.z_axis.length())
        };
        let mut e = Element::new(Kind::Other, self.key(id), self.name(id));
        e.place = rigid(&world);
        let mut foot = f64::INFINITY;
        for p in mesh.positions() {
            foot = foot.min(world.transform_point3(p.as_dvec3()).z);
        }
        e.storey = self.storey(foot);
        let of = |set: &'static str, mut first: Vec<(&'static str, Amount)>, more: Vec<_>| {
            first.extend(more);
            Some((set, first)).filter(|(_, a)| !a.is_empty())
        };
        let weight = match op {
            "" => Vec::new(),
            _ => self.weight(id, mesh),
        };
        let params = call.map(|c| &c.params);
        match (op, params) {
            ("object.add_wall" | "object.add_room", _) => {
                e.kind = Kind::Wall;
                e.amounts = of("Qto_WallBaseQuantities", Vec::new(), weight);
            }
            ("object.add_slab", Some(params)) => {
                let p = AddSlabParams::from_map(params);
                self.slab(id, mesh, call, &p, &mut e);
            }
            ("object.add_column", Some(params)) => {
                let p = AddColumnParams::from_map(params);
                self.column(id, call, &p, scale, &mut e);
                let mut first = vec![("Length", Amount::Length(p.height * scale.z))];
                match e.body.first() {
                    Some(Body::Prism { outline, .. }) => {
                        let area = Amount::Area(area_of(outline));
                        first.push(("CrossSectionArea", area));
                    }
                    Some(Body::Round { radius, .. }) => {
                        let area = Amount::Area(std::f64::consts::PI * radius * radius);
                        first.push(("CrossSectionArea", area));
                    }
                    _ => {}
                }
                e.amounts = of("Qto_ColumnBaseQuantities", first, weight);
            }
            ("object.add_stairs", Some(params)) => {
                let p = AddStairsParams::from_map(params);
                e.kind = Kind::Stair(match p.shape {
                    1 => "QUARTER_TURN_STAIR",
                    2 => "HALF_TURN_STAIR",
                    3 => "SPIRAL_STAIR",
                    _ => "STRAIGHT_RUN_STAIR",
                });
                if let Some(f) = stair_figures(self.doc, id) {
                    let set = vec![
                        ("NumberOfRiser", Value::Count(p.steps.into())),
                        ("RiserHeight", Value::Length(f.riser)),
                        ("TreadLength", Value::Length(f.going)),
                    ];
                    e.properties.push(("Pset_StairCommon", set));
                }
            }
            ("object.add_railing", Some(params)) => {
                let p = AddRailingParams::from_map(params);
                e.kind = Kind::Railing;
                let long = DVec2::new(p.length * scale.x, p.rise * scale.z).length();
                let high = Value::Length(p.height * scale.z);
                e.properties
                    .push(("Pset_RailingCommon", vec![("Height", high)]));
                let long = vec![("Length", Amount::Length(long))];
                e.amounts = of("Qto_RailingBaseQuantities", long, Vec::new());
            }
            ("object.add_roof", Some(params)) => {
                let p = AddRoofParams::from_map(params);
                e.kind = Kind::Roof(match p.kind {
                    1 => "HIP_ROOF",
                    2 => "SHED_ROOF",
                    3 => "FLAT_ROOF",
                    _ => "GABLE_ROOF",
                });
                let (plan, area) = schedule::roof_areas(&p, scale);
                let areas = vec![
                    ("GrossArea", Amount::Area(area)),
                    ("NetArea", Amount::Area(area)),
                    ("ProjectedArea", Amount::Area(plan)),
                ];
                e.amounts = of("Qto_RoofBaseQuantities", areas, Vec::new());
            }
            ("object.add_curtain_wall", Some(params)) => {
                let p = AddCurtainWallParams::from_map(params);
                e.kind = Kind::CurtainWall;
                let (long, high) = (p.length * scale.x, p.height * scale.z);
                let sizes = vec![
                    ("Length", Amount::Length(long)),
                    ("Height", Amount::Length(high)),
                    ("Width", Amount::Length(p.depth * scale.y)),
                    ("GrossSideArea", Amount::Area(long * high)),
                    ("NetSideArea", Amount::Area(long * high)),
                ];
                e.amounts = of("Qto_CurtainWallQuantities", sizes, Vec::new());
            }
            _ => {}
        }
        if e.body.is_empty() {
            let (body, made) = self.faces(id, mesh, &e.place, Vec::new());
            e.body.push(body);
            e.made = made;
        }
        self.m.elements.push(e);
    }

    /// A slab going up from its underside, with the holes stairs have in it.
    /// It belongs to the storey it is the floor of; one over a room to that
    /// room's.
    fn slab(
        &mut self,
        id: ObjectId,
        mesh: &Arc<MeshData>,
        call: Option<&Call>,
        p: &AddSlabParams,
        e: &mut Element,
    ) {
        let doc = self.doc;
        let world = doc.world_transform(id);
        let thick = world
            .transform_vector3(DVec3::Z * p.thickness)
            .length()
            .max(1e-6);
        let over = doc.object(id).and_then(|o| {
            let room = o
                .parent
                .filter(|p| line_of(doc, *p).is_some_and(|c| c.op_id == "object.add_room"))?;
            (o.transform.translation.z > 1e-3).then_some(room)
        });
        let level = over.map_or(world.translation.z, |r| {
            doc.world_transform(r).translation.z
        });
        e.storey = self.storey(level);
        e.kind = match over {
            // A ceiling's boards, and no floor of what is over it.
            Some(_) if thick < 0.07 => Kind::Covering("CEILING"),
            _ => Kind::Slab("FLOOR"),
        };
        let (mut area, mut round, mut gross) = (0.0, 0.0, 0.0);
        if is_upright(&world) && call.is_some_and(|c| self.as_made(id, c)) {
            let middle = Vec3::new(0.0, 0.0, -p.thickness as f32 * 0.5);
            let to = e.place.inverse() * world;
            let mut loops: Vec<Vec<DVec2>> =
                kreate_mesh::section::section_loops(mesh, middle, Vec3::Z)
                    .iter()
                    .map(|l| {
                        let see = |q: &Vec3| to.transform_point3(q.as_dvec3()).truncate();
                        without_straight(&l.iter().map(see).collect::<Vec<_>>())
                    })
                    .filter(|l| l.len() > 2)
                    .collect();
            let size = |l: &[DVec2]| area_of(&corners(l));
            loops.sort_by(|a, b| size(b).total_cmp(&size(a)));
            // The largest that hold no other first, the holes in them after.
            let mut parts: Vec<(Vec<DVec2>, Vec<Vec<DVec2>>)> = Vec::new();
            for l in loops {
                match parts.iter_mut().find(|(o, _)| holds(o, l[0])) {
                    Some((_, holes)) => holes.push(l),
                    None => parts.push((l, Vec::new())),
                }
            }
            let material = self.material(id, 0);
            for (outline, holes) in parts {
                let whole = size(&outline);
                gross += whole;
                area += whole - holes.iter().map(|h| size(h)).sum::<f64>();
                let n = outline.len();
                round += (0..n)
                    .map(|i| outline[i].distance(outline[(i + 1) % n]))
                    .sum::<f64>();
                e.body.push(Body::Prism {
                    outline: corners(&outline),
                    holes: holes.iter().map(|h| corners(h)).collect(),
                    height: thick,
                    material,
                });
            }
            e.place.translation.z -= thick;
            e.made = material.map_or(Made::Unknown, |m| Made::Of(vec![m]));
        }
        let mut amounts = vec![("Width", Amount::Length(thick))];
        if area > 0.0 {
            amounts.push(("Perimeter", Amount::Length(round)));
            amounts.push(("GrossArea", Amount::Area(gross)));
            amounts.push(("NetArea", Amount::Area(area)));
            amounts.push(("GrossVolume", Amount::Volume(gross * thick)));
        }
        amounts.extend(self.weight(id, mesh));
        let set = match e.kind {
            Kind::Slab(_) => "Qto_SlabBaseQuantities",
            _ => {
                let kept = ["Width", "GrossArea", "NetArea"];
                amounts.retain(|(name, _)| kept.contains(name));
                "Qto_CoveringBaseQuantities"
            }
        };
        e.amounts = Some((set, amounts));
    }

    /// A plain column by its section; any other keeps its faces.
    fn column(
        &mut self,
        id: ObjectId,
        call: Option<&Call>,
        p: &AddColumnParams,
        scale: DVec3,
        e: &mut Element,
    ) {
        e.kind = Kind::Column;
        let what = match (p.style, p.round) {
            (3, _) => "Steel",
            (_, true) => "Round",
            _ => "Square",
        };
        // i18n-exempt: what other software is told
        e.type_name = format!("{what} {}", millimetres(p.diameter * scale.x));
        let as_made = call.is_some_and(|c| self.as_made(id, c));
        if p.style != 0 || p.base || !as_made {
            return;
        }
        let height = p.height * scale.z;
        let material = self.material(id, 0);
        let half = DVec2::new(scale.x, scale.y) * p.diameter * 0.5;
        if !p.round {
            let outline = [
                DVec2::new(-half.x, -half.y),
                DVec2::new(half.x, -half.y),
                half,
                DVec2::new(-half.x, half.y),
            ];
            e.body.push(Body::Prism {
                outline: corners(&outline),
                holes: Vec::new(),
                height,
                material,
            });
        } else if (half.x - half.y).abs() < 1e-6 {
            e.body.push(Body::Round {
                radius: half.x,
                height,
                material,
            });
        } else {
            return;
        }
        e.made = material.map_or(Made::Unknown, |m| Made::Of(vec![m]));
    }

    /// A room's inside, by its name.
    fn room(&mut self, id: ObjectId, call: &Call) {
        let world = self.doc.world_transform(id);
        if !is_upright(&world) {
            return;
        }
        let p = AddRoomParams::from_map(&call.params);
        let place = rigid(&world);
        let to = place.inverse() * world;
        let outline: Vec<DVec2> = p
            .inside()
            .iter()
            .map(|q| to.transform_point3(q.as_dvec2().extend(0.0)).truncate())
            .collect();
        let height = to.transform_vector3(DVec3::Z * p.height).z;
        let mut e = Element::new(Kind::Space, format!("{}.room", self.key(id)), self.name(id));
        e.place = place;
        e.storey = self.storey(world.translation.z);
        e.body.push(Body::Prism {
            outline: corners(&outline),
            holes: Vec::new(),
            height,
            material: None,
        });
        if let Some(q) = quantities(self.doc, id) {
            let floor = q.floor.unwrap_or(0.0);
            let amounts = vec![
                ("Height", Amount::Length(height)),
                ("GrossPerimeter", Amount::Length(q.run)),
                ("GrossFloorArea", Amount::Area(floor)),
                ("NetFloorArea", Amount::Area(floor)),
                ("GrossWallArea", Amount::Area(q.wall + q.openings)),
                ("NetWallArea", Amount::Area(q.wall)),
                ("GrossVolume", Amount::Volume(q.volume.unwrap_or(0.0))),
                ("NetVolume", Amount::Volume(q.volume.unwrap_or(0.0))),
            ];
            e.amounts = Some(("Qto_SpaceBaseQuantities", amounts));
        }
        self.m.elements.push(e);
    }

    /// A wall, or those of a room, each stretch by itself: `false` for one
    /// that is to go as the faces it has.
    fn wall(&mut self, id: ObjectId, mesh: &Arc<MeshData>, call: &Call) -> bool {
        let doc = self.doc;
        let Some(w) = standing(doc, id).filter(|_| self.as_made(id, call)) else {
            return false;
        };
        let room = call.op_id == "object.add_room";
        let round = room || AddWallParams::from_map(&call.params).goes_round();
        let turned = doc.world_transform(id).matrix3.determinant() < 0.0;
        let half = w.thickness * 0.5;
        // Its middle as one line, and where on that each stretch starts.
        let (mut line, mut starts): (Vec<DVec2>, Vec<usize>) = (Vec::new(), Vec::new());
        for s in &w.middle {
            let points = s.points();
            if line.is_empty() {
                line.push(points[0]);
            }
            starts.push(line.len() - 1);
            line.extend(&points[1..]);
        }
        starts.push(line.len().saturating_sub(1));
        let sides = [half, -half].map(|by| beside(&line, round, by));
        let [Some(right), Some(left)] = sides else {
            return false;
        };
        if right.len() != line.len() || left.len() != line.len() {
            return false;
        }

        let text = words(call, "layers");
        let told = layers::read(&text).unwrap_or_default();
        let sum: f64 = told.iter().map(|l| l.thick).sum();
        let made = if told.is_empty() {
            Made::Unknown
        } else {
            let scale = w.thickness / sum.max(1e-9);
            let layers = told.iter().map(|l| {
                let mut look = kreate_scene::document::Material::default();
                l.face().1(&mut look);
                look.name.clone_from(&l.name);
                look.density = Some(l.density()).filter(|d| *d > 0.0);
                let m = self.put(Material::of(doc, &look));
                (m, l.thick * scale, l.is_air())
            });
            Made::Layers {
                layers: layers.collect(),
                name: layers::type_name(&text),
                turned,
            }
        };
        let type_name = match told.is_empty() {
            // i18n-exempt: what other software is told
            true => format!("Plain {}", millimetres(w.thickness)),
            false => layers::type_name(&text),
        };
        let slots = mesh.attributes().get_i32(MATERIAL_INDEX);
        // What its front is of, by a face of the wall's that looks that way.
        let front = self.front_of(id, mesh, room);
        let plain = |m: Option<usize>| m.map_or(Made::Unknown, |m| Made::Of(vec![m]));
        let heavy: f64 = told.iter().map(|l| l.thick * l.density()).sum();

        let first = self.m.elements.len();
        let many = w.middle.len() > 1;
        let height = w.z[1] - w.z[0];
        for (i, s) in w.middle.iter().enumerate() {
            let x = s.along();
            let turn = DMat3::from_cols(x.extend(0.0), x.perp().extend(0.0), DVec3::Z);
            let place = DAffine3::from_mat3_translation(turn, s.from.extend(w.z[0]));
            let here = |p: DVec2| DVec2::new((p - s.from).dot(x), (p - s.from).dot(x.perp()));
            let (a, b) = (starts[i], starts[i + 1]);
            // Round the outside of a bend, and the inside.
            let via = |off: f64| {
                s.arc()?;
                let (p, along) = s.at(s.length() * 0.5);
                Some(here(p - along.perp() * off))
            };
            let outline = vec![
                Corner {
                    at: here(right[a]),
                    via: via(half),
                },
                here(right[b]).into(),
                Corner {
                    at: here(left[b]),
                    via: via(-half),
                },
                here(left[a]).into(),
            ];
            let foot = area_of(&outline);
            let (key, name) = (self.key(id), self.name(id));
            let name = match (room, many) {
                // i18n-exempt: what other software is told
                (true, _) => format!("{name} wall {}", i + 1),
                (_, true) => format!("{name} {}", i + 1),
                _ => name,
            };
            let mut e = Element::new(Kind::Wall, format!("{key}.{}", i + 1), name);
            e.type_name.clone_from(&type_name);
            e.place = place;
            e.storey = self.storey(w.z[0]);
            e.axis = vec![
                Corner {
                    at: here(s.from),
                    via: via(0.0),
                },
                here(s.to).into(),
            ];
            e.body.push(Body::Prism {
                outline,
                holes: Vec::new(),
                height,
                material: front,
            });
            e.made = match &made {
                Made::Unknown => plain(front),
                m => m.clone(),
            };
            let reference = vec![("Reference", Value::Name(type_name.clone()))];
            e.properties.push(("Pset_WallCommon", reference));
            let long = s.length();
            e.amounts = Some((
                "Qto_WallBaseQuantities",
                vec![
                    ("Length", Amount::Length(long)),
                    ("Width", Amount::Length(w.thickness)),
                    ("Height", Amount::Length(height)),
                    ("GrossFootprintArea", Amount::Area(foot)),
                    ("GrossSideArea", Amount::Area(long * height)),
                    ("GrossVolume", Amount::Volume(foot * height)),
                ],
            ));
            self.m.elements.push(e);
        }

        // Its doors and windows, and those of a wall against it that go
        // through this one too.
        let mut open = vec![0.0; w.middle.len()];
        let own = openings_of(doc, id).into_iter().map(|o| (o, true));
        let against = openings_against(doc, id).into_iter().map(|o| (o, false));
        for (o, own) in own.chain(against) {
            let Some((mut lo, hi)) = self.hole(o) else {
                continue;
            };
            let place = rigid(&doc.world_transform(o));
            let middle = place.transform_point3((lo + hi) * 0.5);
            let off = |s: &Stretch| s.locate(middle.truncate()).1;
            let nearest = (0..w.middle.len())
                .min_by(|a, b| off(&w.middle[*a]).total_cmp(&off(&w.middle[*b])));
            let Some(i) = nearest else { continue };
            let s = &w.middle[i];
            let on = s.at(s.locate(middle.truncate()).0.clamp(0.0, s.length())).0;
            let across = place.inverse().transform_point3(on.extend(middle.z)).y;
            let wide = hi.x - lo.x;
            // How much a bent wall leaves the straight on the way through.
            let sag = s.arc().map_or(0.0, |(_, r, ..)| {
                r - (r * r - wide * wide * 0.25).max(0.0).sqrt()
            });
            let up = |z: f64| place.translation.z + z;
            let tall = up(hi.z).min(w.z[1]) - up(lo.z).max(w.z[0]);
            open[i] += wide * tall.max(0.0);
            // A door's goes on into the floor, which it does not open.
            if (up(lo.z) - w.z[0]).abs() < PAST {
                lo.z -= PAST;
            }
            let at = DVec3::new((lo.x + hi.x) * 0.5, across, lo.z);
            let filled = self.openings.get(&o).copied().filter(|_| own);
            let e = &mut self.m.elements[first + i];
            e.holes.push(Hole {
                key: format!("{}.hole.{}", e.key, doc.object_uid(o).unwrap_or_default()),
                place: place * DAffine3::from_translation(at),
                size: DVec3::new(wide, w.thickness + (sag + PAST) * 2.0, hi.z - lo.z),
                filled,
            });
            let storey = e.storey;
            if let Some(door) = filled {
                self.m.elements[door].storey = storey;
            }
        }
        for (i, open) in open.into_iter().enumerate() {
            let side = w.middle[i].length() * height;
            let Some((_, amounts)) = &mut self.m.elements[first + i].amounts else {
                continue;
            };
            let gross = amounts.iter().find_map(|(name, a)| match a {
                Amount::Volume(v) if *name == "GrossVolume" => Some(*v),
                _ => None,
            });
            let net = (side - open).max(0.0);
            amounts.push(("NetSideArea", Amount::Area(net)));
            let volume = gross.unwrap_or(0.0) - open * w.thickness;
            amounts.push(("NetVolume", Amount::Volume(volume.max(0.0))));
            if heavy > 0.0 {
                amounts.push(("NetWeight", Amount::Weight(heavy * net)));
            }
        }

        // The boards along its foot, and along its head.
        let trim = |name| crate::ops::walls::number(call, name, 0.0) > 0.0;
        let boards: [(bool, &'static str, &str); 2] = [
            // i18n-exempt: what other software is told
            (trim("skirting"), "SKIRTINGBOARD", "Skirting"),
            // i18n-exempt: what other software is told
            (trim("cornice"), "MOLDING", "Cornice"),
        ];
        let slot = self.trim_slot(room, mesh);
        let world = doc.world_transform(id);
        for (there, kind, what) in boards {
            let Some(slots) = slots.filter(|_| there) else {
                continue;
            };
            let low = kind == "SKIRTINGBOARD";
            let only: Vec<u32> = (0..mesh.num_faces())
                .filter(|f| slots.get(*f as usize) == Some(&slot))
                .filter(|f| {
                    let ring = mesh.face_verts(*f);
                    let z = |v: &u32| f64::from(mesh.positions()[*v as usize].z);
                    let z = ring.iter().map(z).sum::<f64>() / ring.len().max(1) as f64;
                    let z = world.transform_point3(DVec3::Z * z).z;
                    (z < (w.z[0] + w.z[1]) * 0.5) == low
                })
                .collect();
            if only.is_empty() {
                continue;
            }
            let (key, name) = (self.key(id), self.name(id));
            let word = what.to_lowercase();
            let mut e = Element::new(
                Kind::Covering(kind),
                format!("{key}.{word}"),
                format!("{name} {word}"),
            );
            e.place = rigid(&world);
            e.storey = self.storey(w.z[0]);
            let (body, made) = self.faces(id, mesh, &e.place, only);
            e.body.push(body);
            e.made = made;
            self.m.elements.push(e);
        }
        true
    }

    /// The slot a wall's boards are in: the one after its back, and a room's
    /// last.
    fn trim_slot(&self, room: bool, mesh: &MeshData) -> i32 {
        let last = mesh
            .attributes()
            .get_i32(MATERIAL_INDEX)
            .and_then(|s| s.iter().max().copied())
            .unwrap_or(0);
        if room {
            last
        } else {
            1
        }
    }

    /// What a wall's front is of, which is the outside of a room's.
    fn front_of(&mut self, id: ObjectId, mesh: &MeshData, room: bool) -> Option<usize> {
        let last = self.trim_slot(true, mesh);
        // A room has its inside, its outside and its boards; a wall its back,
        // its boards if any, and its front where that is another.
        let slot = if room { last.min(1) } else { last };
        let front = usize::try_from(slot).unwrap_or(0);
        let slot = match room || front != 1 {
            true => front,
            // The boards were last, both sides being alike; or there are
            // none, and it is the front.
            false => match line_of(self.doc, id) {
                Some(c)
                    if crate::ops::walls::number(&c, "skirting", 0.0)
                        + crate::ops::walls::number(&c, "cornice", 0.0)
                        > 0.0 =>
                {
                    0
                }
                _ => front,
            },
        };
        self.material(id, slot)
    }
}

fn corners(points: &[DVec2]) -> Vec<Corner> {
    points.iter().copied().map(Corner::from).collect()
}

/// Whether an outline goes round a point.
fn holds(outline: &[DVec2], p: DVec2) -> bool {
    let n = outline.len();
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) {
            let x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            inside ^= x > p.x;
        }
    }
    inside
}

/// An outline without the points that lie on the line between their
/// neighbours.
fn without_straight(points: &[DVec2]) -> Vec<DVec2> {
    let mut p = points.to_vec();
    p.dedup_by(|a, b| a.distance(*b) < 1e-5);
    if p.len() > 1 && p[0].distance(p[p.len() - 1]) < 1e-5 {
        p.pop();
    }
    let n = p.len();
    (0..n)
        .filter(|i| {
            let (a, b, c) = (p[(i + n - 1) % n], p[*i], p[(i + 1) % n]);
            (b - a)
                .normalize_or_zero()
                .perp_dot((c - b).normalize_or_zero())
                .abs()
                > 1e-4
        })
        .map(|i| p[i])
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use kreate_scene::modifier::{EvalCtx, ModifierCache};

    use super::*;
    use crate::history::History;
    use crate::operator::Context;
    use crate::OperatorRegistry;

    fn site(lines: &[&str]) -> Document {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let (mut h, mut d) = (History::new(), Document::new());
        for line in lines {
            let line = format!("kreate.ops.{line}");
            let call = crate::script::parse_call(&r, &line).expect(&line);
            h.dispatch(&r, &mut d, &Context::default(), call.op_id, &call.params)
                .unwrap_or_else(|e| panic!("{line}: {e:?}"));
        }
        d
    }

    fn told(d: &Document) -> Model {
        let mut cache = ModifierCache::new();
        let ids: Vec<ObjectId> = d.objects().map(|(id, _)| id).collect();
        let shown: Vec<_> = ids
            .into_iter()
            .filter_map(|id| Some((id, cache.evaluated(d, id, &EvalCtx::still())?)))
            .collect();
        model(d, &shown, "House", "House")
    }

    fn of<'a>(m: &'a Model, kind: &Kind) -> Vec<&'a Element> {
        m.elements.iter().filter(|e| e.kind == *kind).collect()
    }

    fn amount(e: &Element, name: &str) -> f64 {
        let (_, amounts) = e.amounts.as_ref().expect("amounts");
        let found = amounts.iter().find(|(n, _)| *n == name);
        match found
            .unwrap_or_else(|| panic!("no {name} in {amounts:?}"))
            .1
        {
            Amount::Length(v) | Amount::Area(v) | Amount::Volume(v) | Amount::Weight(v) => v,
        }
    }

    const HOUSE: [&str; 6] = [
        "object.add_room(width=5, length=4, height=2.6, ceiling=True, \
         layers='Render 10, Insulation 120, Concrete 200, Plaster 13')",
        "object.add_door(width=0.9, height=2.1, in_wall=True, location=(0, -2, 0))",
        "object.add_room(width=5, length=4, height=2.6, location=(0, 0, 3))",
        "object.add_window(width=1.2, height=1.2, in_wall=True, location=(0, -2, 3))",
        "object.add_stairs(shape='straight', width=0.9, height=3, length=3.4, steps=16, \
         location=(0, -1.7, 0))",
        "object.add_column(style='plain', diameter=0.3, height=2.6, base=False, \
         location=(8, 0, 0))",
    ];

    #[test]
    fn a_house_is_told_by_its_elements() {
        let m = told(&site(&HOUSE));
        let names: Vec<&str> = m.storeys.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["1F", "2F"], "found, though nobody made any");
        let walls = of(&m, &Kind::Wall);
        assert_eq!(walls.len(), 8);
        assert_eq!(walls.iter().filter(|w| w.storey == 1).count(), 4);
        let Made::Layers { layers, name, .. } = &walls[0].made else {
            panic!("{:?}", walls[0].made);
        };
        assert_eq!(
            (layers.len(), name.as_str()),
            (4, "Concrete, insulated outside")
        );
        // The door is in its hole, and so is the window.
        let holes: Vec<&Hole> = walls.iter().flat_map(|w| &w.holes).collect();
        assert_eq!(holes.len(), 2);
        let filled: Vec<&Kind> = holes
            .iter()
            .map(|h| &m.elements[h.filled.expect("filled")].kind)
            .collect();
        assert!(matches!(filled[0], Kind::Door("SINGLE_SWING_LEFT", _)));
        assert!(matches!(filled[1], Kind::Window(..)));
        // One side of the room: 5 long inside, 0.343 thick, less the door's.
        let first = walls.iter().find(|w| !w.holes.is_empty()).unwrap();
        let hole = 1.02 * 2.16;
        let volume = (5.0 + 5.686) * 0.5 * 0.343 * 2.6 - hole * 0.343;
        assert!((amount(first, "NetVolume") - volume).abs() < 1e-3);
        // The rooms, and the floors, one with a hole for the stairs.
        let rooms = of(&m, &Kind::Space);
        assert_eq!(rooms.len(), 2);
        assert!((amount(rooms[0], "NetFloorArea") - 20.0).abs() < 1e-6);
        let slabs = of(&m, &Kind::Slab("FLOOR"));
        assert_eq!(slabs.len(), 3);
        let open = |e: &&&Element| {
            let net = amount(e, "GrossArea") - amount(e, "NetArea");
            net > 0.5
        };
        let areas: Vec<(f64, f64)> = slabs
            .iter()
            .map(|e| (amount(e, "GrossArea"), amount(e, "NetArea")))
            .collect();
        assert_eq!(slabs.iter().filter(open).count(), 2, "{areas:?}");
        for s in &slabs {
            let by_shape = amount(s, "NetVolume");
            let by_plan = amount(s, "NetArea") * amount(s, "Width");
            assert!((by_shape - by_plan).abs() < 1e-3, "{by_shape} {by_plan}");
        }
        let column = of(&m, &Kind::Column)[0];
        assert!(matches!(column.body[0], Body::Round { .. }));
        assert_eq!(column.type_name, "Round 300");
    }

    /// Every number a line names is a line, and no identity is there twice.
    #[test]
    fn the_file_holds_together() {
        let m = told(&site(&HOUSE));
        let text = kreate_io::ifc::write(&m, "House.ifc", "");
        let data = text.split("DATA;\n").nth(1).unwrap();
        let mut made = HashSet::new();
        let mut identities = HashSet::new();
        let mut lines = 0;
        for line in data.lines().take_while(|l| l.starts_with('#')) {
            lines += 1;
            let (number, rest) = line.split_once('=').unwrap();
            // What is named was put down before it.
            for at in rest.match_indices('#').map(|(i, _)| i) {
                let digits: String = rest[at + 1..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                assert!(made.contains(&format!("#{digits}")), "{line}");
            }
            made.insert(number.to_string());
            let inside = rest.split_once('(').unwrap().1;
            if let Some(id) = inside.strip_prefix('\'').filter(|_| rest.contains("',$,")) {
                let id: String = id.chars().take_while(|c| *c != '\'').collect();
                if id.len() == 22 {
                    assert!(identities.insert(id.clone()), "{id} is there twice");
                }
            }
        }
        assert_eq!(made.len(), lines);
        assert!(identities.len() > 60, "{}", identities.len());
        for what in ["IFCRELFILLSELEMENT", "IFCRELVOIDSELEMENT"] {
            assert_eq!(text.matches(what).count(), 2, "{what}");
        }
        assert_eq!(text.matches("IFCMATERIALLAYERSETUSAGE").count(), 4);
        assert_eq!(text, kreate_io::ifc::write(&m, "House.ifc", ""));
    }

    /// What was changed by hand is written as it is now.
    #[test]
    fn a_wall_changed_by_hand_goes_by_its_faces() {
        let mut d = site(&["object.add_wall(length=4, height=2.6, thickness=0.2)"]);
        let id = d.selection.active.unwrap();
        let mesh = d.object(id).unwrap().mesh().unwrap();
        let m = told(&d);
        assert!(matches!(m.elements[0].body[0], Body::Prism { .. }));
        d.mesh_mut(mesh).unwrap().positions_mut()[0].z -= 0.3;
        let m = told(&d);
        assert_eq!(m.elements.len(), 1);
        assert_eq!(m.elements[0].kind, Kind::Wall);
        assert!(matches!(m.elements[0].body[0], Body::Faces { .. }));
    }

    #[test]
    fn a_mirrored_door_opens_the_other_way() {
        let door = "object.add_door(width=0.9, height=2.1)";
        let mut d = site(&[door]);
        let goes = |d: &Document| match told(d).elements[0].kind {
            Kind::Door(goes, _) => goes,
            ref k => panic!("{k:?}"),
        };
        assert_eq!(goes(&d), "SINGLE_SWING_LEFT");
        let id = d.selection.active.unwrap();
        d.object_mut(id).unwrap().transform.scale.x = -1.0;
        assert_eq!(goes(&d), "SINGLE_SWING_RIGHT");
        let other = "object.add_door(width=0.9, height=2.1, swing='out')";
        assert_eq!(goes(&site(&[other])), "SINGLE_SWING_RIGHT");
    }

    /// A door between two rooms opens the walls of both, and is in one.
    #[test]
    fn a_door_through_two_walls_makes_two_holes() {
        let d = site(&[
            "object.add_room(width=4, length=4, height=2.6, thickness=0.1)",
            "object.add_room(width=4, length=4, height=2.6, thickness=0.1, \
             location=(0, 4.2, 0))",
            "object.add_door(width=0.9, height=2.1, in_wall=True, location=(0, 2.05, 0))",
        ]);
        let m = told(&d);
        let holes: Vec<&Hole> = m.elements.iter().flat_map(|e| &e.holes).collect();
        assert_eq!(holes.len(), 2);
        assert_eq!(holes.iter().filter(|h| h.filled.is_some()).count(), 1);
    }

    #[test]
    fn a_bent_wall_is_as_large_as_it_is() {
        let d = site(&["object.add_wall(length=3, height=2.6, thickness=0.15, bow=0.6)"]);
        let m = told(&d);
        let wall = &m.elements[0];
        assert!(wall.axis[0].via.is_some());
        let by = amount(wall, "Length") * 0.15 * 2.6;
        let volume = amount(wall, "GrossVolume");
        assert!((volume - by).abs() < by * 0.01, "{volume} {by}");
    }
}
