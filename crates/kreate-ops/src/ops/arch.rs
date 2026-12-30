//! Architecture: walls, doors, windows, stairs, columns, railings, slabs and
//! roofs, each one operator whose sizes and details are its parameters.
//!
//! An element keeps the line that made it (`Object::generator`), so its
//! parameters stay open after it is made: the Properties editor's
//! Architecture panel reads them back, and `object.arch_set` makes the mesh
//! again from the edited line, in place — the object, its transform, its
//! materials and anything linked to its mesh stay as they are.
//!
//! The geometry is `kreate_mesh::arch`. The materials an element comes with
//! (a door's oak and steel, a window's glass) are found by name in the
//! document and made only the first time, so a house of twenty windows has
//! one glass, which is how it is edited.

use kreate_math::{DQuat, DVec2, DVec3, SceneRgb};
use kreate_mesh::attribute::names;
use kreate_mesh::{arch, MeshData};
use kreate_reflect::{OpParams as _, PropertyMap, PropertyValue};
use kreate_scene::document::{Material, MaterialId};
use kreate_scene::{material_library, DocMut, Document, ObjectId};

use crate::layers;
use crate::operator::{Context, OpError, OpResult, Operator};
use crate::OpParams;

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<AddWall>();
    registry.register::<super::walls::AddRoom>();
    registry.register::<AddDoor>();
    registry.register::<AddWindow>();
    registry.register::<AddStairs>();
    registry.register::<AddColumn>();
    registry.register::<AddRailing>();
    registry.register::<AddSlab>();
    registry.register::<AddRoof>();
    registry.register::<AddCurtainWall>();
    registry.register::<ArchSet>();
}

/// The operators that make an architectural element, which `object.arch_set`
/// can make again.
pub const ELEMENTS: [&str; 10] = [
    "object.add_wall",
    "object.add_room",
    "object.add_door",
    "object.add_window",
    "object.add_stairs",
    "object.add_column",
    "object.add_railing",
    "object.add_slab",
    "object.add_roof",
    "object.add_curtain_wall",
];

/// Whether `line`, an object's [`generator`](kreate_scene::Object::generator),
/// makes an architectural element.
pub fn is_element(line: &str) -> bool {
    let id = line.split('(').next().unwrap_or_default().trim();
    ELEMENTS.contains(&id.strip_prefix("kreate.ops.").unwrap_or(id))
}

/// How a material looks when it is made.
pub(super) type Look = fn(&mut Material);

/// A material an element comes with.
#[derive(Clone, Copy)]
pub(super) struct Slot {
    /// What it is for, whatever it is made of: the slot `kreate_mesh::arch`
    /// gives it.
    part: usize,
    pub(super) name: &'static str,
    pub(super) look: Look,
}

/// What an element's parameters make: its name, its mesh, its slots.
pub(crate) struct Built {
    pub(super) name: &'static str,
    pub(crate) mesh: MeshData,
    pub(super) slots: Vec<Slot>,
}

/// A material by name: the document's, or a new one looking like `look`.
pub(super) fn material(doc: &mut Document, name: &str, look: Look) -> MaterialId {
    if let Some((id, _)) = doc.materials().find(|(_, m)| m.name == name) {
        return id;
    }
    let mut m = Material {
        name: name.into(),
        ..Default::default()
    };
    look(&mut m);
    doc.add_material(m)
}

/// Made of something in the library.
fn made_of(m: &mut Material, id: &str) {
    if let Some(entry) = material_library::find(id) {
        *m = entry.material(&m.name);
    }
}

/// The same, its grain running along each part.
fn grained(m: &mut Material, id: &str) {
    if let Some(entry) = material_library::find(id) {
        *m = entry.along_uv(&m.name);
    }
}

/// A wall's paint.
pub(crate) fn painted(m: &mut Material) {
    m.base_color = SceneRgb::new(0.8, 0.79, 0.76);
    m.roughness = 0.6;
}
/// What is painted to be wiped: doors' frames, skirtings, trim.
pub(super) fn satin(m: &mut Material) {
    m.base_color = SceneRgb::new(0.83, 0.82, 0.8);
    m.roughness = 0.32;
    // Under the paint, wood.
    m.density = Some(600.0);
}
/// Outside walls.
pub(crate) fn render(m: &mut Material) {
    made_of(m, "plaster_white");
}
pub(crate) fn brick(m: &mut Material) {
    made_of(m, "brick_red");
}
pub(super) fn floorboards(m: &mut Material) {
    grained(m, "oak_floor");
}
fn oak(m: &mut Material) {
    grained(m, "oak");
}
pub(crate) fn pine(m: &mut Material) {
    grained(m, "pine");
}
fn stainless(m: &mut Material) {
    made_of(m, "stainless_steel");
}
fn black_steel(m: &mut Material) {
    made_of(m, "powder_coat_black");
}
fn painted_steel(m: &mut Material) {
    m.base_color = SceneRgb::new(0.13, 0.15, 0.17);
    m.roughness = 0.42;
    m.density = Some(7850.0);
}
pub(crate) fn glass(m: &mut Material) {
    m.base_color = SceneRgb::new(0.9, 0.95, 1.0);
    m.roughness = 0.02;
    m.transmission = 1.0;
    m.ior = 1.5;
    m.density = Some(2500.0);
    // A pane: what is behind it is seen where it is.
    m.thin = true;
}
pub(crate) fn concrete(m: &mut Material) {
    made_of(m, "concrete");
}
pub(crate) fn stone(m: &mut Material) {
    made_of(m, "limestone");
}
pub(crate) fn terracotta(m: &mut Material) {
    made_of(m, "terracotta");
}
fn slate(m: &mut Material) {
    made_of(m, "slate");
}
pub(crate) fn zinc(m: &mut Material) {
    made_of(m, "zinc");
}
/// The panels of a curtain wall that are not glass, or not to be seen
/// through: enamelled behind.
fn enamelled(m: &mut Material) {
    m.base_color = SceneRgb::new(0.16, 0.19, 0.22);
    m.roughness = 0.12;
    m.density = Some(2500.0);
}
fn anodised(m: &mut Material) {
    made_of(m, "aluminum");
    m.base_color = SceneRgb::new(0.2, 0.21, 0.22);
    m.roughness = 0.38;
}
fn membrane(m: &mut Material) {
    m.base_color = SceneRgb::new(0.09, 0.09, 0.095);
    m.roughness = 0.8;
    m.density = Some(1200.0);
}

/// The line that makes the element again: its parameters, less where it
/// stands, which is the object's own.
pub(super) fn generator_line(op_id: &str, map: &PropertyMap) -> String {
    let mut kept = PropertyMap::new();
    for (name, value) in map.iter() {
        if !matches!(name, "location" | "rotation" | "in_wall") {
            kept.set(name, value.clone());
        }
    }
    as_thick_as_layers(&mut kept);
    kept.to_script_call(op_id)
}

/// A wall that is told by its layers is as thick as they are.
fn as_thick_as_layers(params: &mut PropertyMap) {
    let Some(PropertyValue::Text(layers)) = params.get("layers") else {
        return;
    };
    if let Some(thick) = layers::thickness(layers) {
        params.set("thickness", PropertyValue::Float(thick));
    }
}

/// What a wall's front and its back are of.
type Faces = [(&'static str, Look); 2];

/// How thick a wall is, and what its front and its back are of, where its
/// layers say so.
pub(super) fn layered(text: &str, thickness: f64) -> Result<(f64, Option<Faces>), OpError> {
    let layers = layers::read(text).map_err(OpError::Failed)?;
    Ok(match (layers.first(), layers.last()) {
        (Some(front), Some(back)) => (
            layers.iter().map(|l| l.thick).sum(),
            Some([front.face(), back.face()]),
        ),
        _ => (thickness, None),
    })
}

/// Puts `built` in as a new object at `location`, turned by `rotation`,
/// keeping the line that made it; it is selected.
pub(super) fn place(
    doc: &mut DocMut<'_>,
    built: Built,
    generator: String,
    location: [f64; 3],
    rotation: [f64; 3],
) -> Result<OpResult, OpError> {
    let angles = DVec3::from_array(rotation);
    let turn = if angles.is_finite() {
        kreate_scene::animation::from_euler(angles)
    } else {
        DQuat::IDENTITY
    };
    let d = doc.document_mut();
    let materials: Vec<Option<MaterialId>> = built
        .slots
        .iter()
        .map(|slot| Some(material(d, slot.name, slot.look)))
        .collect();
    let object_name = d.unique_object_name(built.name);
    let id = d.add_mesh_object(object_name, built.mesh);
    let mesh_id = d.object(id).and_then(|o| o.mesh()).expect("a mesh");
    d.set_mesh_slots(mesh_id, materials);
    let o = d.object_mut(id).expect("just added");
    o.transform.translation = DVec3::from_array(location);
    o.transform.rotation = turn;
    o.generator = Some(generator);
    d.selection.clear();
    d.selection.add(id);
    d.selection.active = Some(id);
    Ok(OpResult::Finished)
}

/// Sizes must be positive and finite, or there is nothing to build.
pub(super) fn sizes(values: &[(&str, f64)]) -> Result<(), OpError> {
    for (name, v) in values {
        if !(*v > 0.0 && v.is_finite()) {
            return Err(OpError::Failed(format!("the {name} must be above zero")));
        }
    }
    Ok(())
}

/// An element: its mesh, and the materials for the slots its faces are in,
/// numbered on without the others — a flush door has no glass to repaint.
pub(super) fn made(
    name: &'static str,
    mut mesh: MeshData,
    slots: &[(&'static str, Look)],
) -> Result<Built, OpError> {
    let used = used_slots(&mesh, slots.len());
    let mut number = 0;
    let numbers: Vec<i32> = used
        .iter()
        .map(|used| {
            let n = number;
            number += i32::from(*used);
            n
        })
        .collect();
    if let Some(slots) = mesh
        .attributes_mut()
        .make_mut_i32(names::MATERIAL_INDEX)
        .filter(|_| used.contains(&false))
    {
        for s in slots {
            *s = numbers.get(*s as usize).copied().unwrap_or(0);
        }
    }
    finished(name, mesh, slots, &used)
}

/// A door or a window: its slots keep their numbers up to the last one it
/// has, since its trim is told by its own ([`arch::TRIM`]) when a wall is
/// opened for it.
fn made_opening(
    name: &'static str,
    mesh: MeshData,
    slots: &[(&'static str, Look)],
) -> Result<Built, OpError> {
    let used = used_slots(&mesh, slots.len());
    let last = used.iter().rposition(|u| *u).map_or(0, |i| i + 1);
    finished(name, mesh, slots, &vec![true; last])
}

fn used_slots(mesh: &MeshData, count: usize) -> Vec<bool> {
    let mut used = vec![false; count];
    for s in mesh
        .attributes()
        .get_i32(names::MATERIAL_INDEX)
        .into_iter()
        .flatten()
    {
        if let Some(used) = used.get_mut(*s as usize) {
            *used = true;
        }
    }
    used
}

fn finished(
    name: &'static str,
    mesh: MeshData,
    slots: &[(&'static str, Look)],
    kept: &[bool],
) -> Result<Built, OpError> {
    if mesh.num_faces() == 0 {
        return Err(OpError::Failed(format!(
            "these sizes make no {}",
            name.to_lowercase()
        )));
    }
    let slots = slots
        .iter()
        .zip(kept)
        .enumerate()
        .filter(|(_, (_, kept))| **kept)
        .map(|(part, ((name, look), _))| Slot {
            part,
            name,
            look: *look,
        })
        .collect();
    Ok(Built { name, mesh, slots })
}

/// An element's operator: `build` from its parameters, then put it in at
/// its place keeping its line. The parameters are written out beside each,
/// not made by this macro — `#[param(...)]` passed through `macro_rules!`
/// reached the derive as an opaque group and was dropped, limits and units
/// with it, without a word.
macro_rules! element {
    (
        $(#[$doc:meta])*
        $op:ident, $params:ident, $id:literal, $label:literal,
        |$p:ident| $body:block
    ) => {
        $(#[$doc])*
        pub struct $op;

        impl $op {
            fn build($p: &$params) -> Result<Built, OpError> $body
        }

        impl Operator for $op {
            type Params = $params;
            fn id() -> &'static str {
                $id
            }
            fn label() -> &'static str {
                $label
            }
            fn execute(
                params: &Self::Params,
                doc: &mut DocMut<'_>,
                _ctx: &Context,
            ) -> Result<OpResult, OpError> {
                let built = Self::build(params)?;
                let map = params.to_map();
                let line = generator_line($id, &map);
                let before = doc.document().selection.active;
                place(doc, built, line, params.location, params.rotation)?;
                super::walls::set_in_if_asked(doc.document_mut(), &map, before)?;
                Ok(OpResult::Finished)
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddWallParams {
    #[param(min = 0.01, soft_max = 30.0, unit = "length")]
    pub length: f64,
    #[param(min = 0.01, soft_max = 10.0, unit = "length")]
    pub height: f64,
    #[param(min = 0.01, soft_max = 1.0, unit = "length")]
    pub thickness: f64,
    /// What it is built of, from its front to its back, each with its
    /// thickness in millimetres: `Brick 102, Cavity 50, Insulation 100, Block
    /// 100, Plaster 13`. It is then as thick as they are; empty for a plain
    /// wall.
    pub layers: String,
    /// A skirting board's height, along the foot of both its faces; zero for
    /// none.
    #[param(min = 0.0, soft_max = 0.3, unit = "length")]
    pub skirting: f64,
    /// A cornice's height, along its head; zero for none.
    #[param(min = 0.0, soft_max = 0.3, unit = "length")]
    pub cornice: f64,
    /// How far the middle of a bent wall stands out in front of the straight
    /// line between its ends, or behind it, below zero.
    #[param(soft_min = -5.0, soft_max = 5.0, unit = "length")]
    pub bow: f64,
    /// The corners of its middle as x, y, x, y… for one that goes round
    /// corners; its length and bow are then not read.
    #[param(hidden, unit = "length")]
    pub path: Vec<f64>,
    /// From the last corner back to the first.
    #[param(hidden)]
    pub closed: bool,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl AddWallParams {
    /// Its middle, corner to corner.
    pub(crate) fn stretches(&self) -> Vec<arch::Stretch> {
        let Some(mut path) = super::walls::path_of(&self.path) else {
            let half = DVec2::new(self.length * 0.5, 0.0);
            return vec![arch::Stretch {
                from: -half,
                to: half,
                bow: self.bow,
            }];
        };
        path.dedup_by(|a, b| a.distance(*b) < 1e-4);
        if self.closed && path.len() > 2 {
            path.push(path[0]);
        }
        path.windows(2)
            .map(|w| arch::Stretch::straight(w[0], w[1]))
            .collect()
    }

    /// Whether it comes back to where it starts.
    pub(crate) fn goes_round(&self) -> bool {
        self.closed && self.path.len() > 4
    }
}

impl Default for AddWallParams {
    fn default() -> Self {
        Self {
            length: 4.0,
            height: 2.7,
            thickness: 0.2,
            layers: String::new(),
            skirting: 0.0,
            cornice: 0.0,
            bow: 0.0,
            path: Vec::new(),
            closed: false,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A wall standing on the floor: a straight run, one bent to a bow, or
    /// walls joined at their corners along a path.
    AddWall,
    AddWallParams,
    "object.add_wall",
    "Add Wall",
    |p| {
        sizes(&[
            ("length", p.length),
            ("height", p.height),
            ("thickness", p.thickness),
        ])?;
        let trim = arch::WallTrim {
            skirting: p.skirting as f32,
            cornice: p.cornice as f32,
        };
        let whole = p.path.is_empty() || super::walls::path_of(&p.path).is_some();
        let stretches = p.stretches();
        if !whole || stretches.is_empty() {
            return Err(OpError::Failed(
                "a path is two points or more, each an x and a y".into(),
            ));
        }
        if p.bow.abs() > p.length * 1.5 {
            return Err(OpError::Failed("the bow is too deep for the length".into()));
        }
        let mut path: Vec<kreate_math::Vec2> = vec![stretches[0].from.as_vec2()];
        for s in &stretches {
            path.extend(s.points().into_iter().skip(1).map(|q| q.as_vec2()));
        }
        let (thickness, faces) = layered(&p.layers, p.thickness)?;
        let (height, thickness) = (p.height as f32, thickness as f32);
        let plain = (arch::WALL_SLOTS[0], painted as Look);
        let [front, back] = faces.unwrap_or([plain; 2]);
        let slot = if front.0 == back.0 { 0 } else { 2 };
        let round = p.goes_round();
        let m = arch::wall_along(&path, round, height, thickness, trim, slot).ok_or_else(|| {
            OpError::Failed("that path folds back on itself, or has no length".into())
        })?;
        made("Wall", m, &[back, (arch::WALL_SLOTS[1], satin), front])
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddDoorParams {
    /// The opening's width.
    #[param(min = 0.1, soft_max = 3.0, unit = "length")]
    pub width: f64,
    /// The opening's height.
    #[param(min = 0.1, soft_max = 4.0, unit = "length")]
    pub height: f64,
    /// The frame's depth: the wall's thickness.
    #[param(min = 0.02, soft_max = 1.0, unit = "length")]
    pub depth: f64,
    /// The frame's width round the opening.
    #[param(min = 0.01, soft_max = 0.3, unit = "length")]
    pub frame: f64,
    /// The leaf's thickness.
    #[param(min = 0.01, soft_max = 0.1, unit = "length")]
    pub leaf_thickness: f64,
    /// What the leaf is: panelled, a flush board, glazed, glass over panels,
    /// or slats.
    #[param(variants("panelled", "flush", "glazed", "half_glazed", "louvred"))]
    pub style: u32,
    /// Panels, or panes, up the leaf; zero for a flush door.
    #[param(min = 0, max = 8, unit = "count")]
    pub panels: u32,
    /// Panels, or panes, across it.
    #[param(min = 1, max = 4, unit = "count")]
    pub panel_columns: u32,
    /// Leaves in the opening: two for a double door, up to four sliding.
    #[param(min = 1, max = 4, unit = "count")]
    pub leaves: u32,
    /// Sliding along the wall, not hung on hinges.
    pub sliding: bool,
    /// How far it is open: zero shut, one square to the wall or slid right
    /// back.
    #[param(min = 0.0, max = 1.0, unit = "factor")]
    pub open: f64,
    /// The way it opens: in, away from the front, or out.
    #[param(variants("in", "out"))]
    pub swing: u32,
    /// Its handles.
    #[param(variants("lever", "knob", "pull", "none"))]
    pub handle: u32,
    /// The handles' height above the floor.
    #[param(min = 0.05, soft_max = 2.0, unit = "length")]
    pub handle_height: f64,
    /// Which side the handles are on, seen from the front.
    #[param(variants("right", "left"))]
    pub handle_side: u32,
    /// The architrave's width round the frame, on both faces of the wall;
    /// zero for none.
    #[param(min = 0.0, soft_max = 0.2, unit = "length")]
    pub casing: f64,
    /// A sill across the floor.
    pub threshold: bool,
    /// In the selected wall or room, which opens for it, at the place nearest
    /// its location; with none selected it stands by itself.
    pub in_wall: bool,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddDoorParams {
    fn default() -> Self {
        Self {
            width: 0.9,
            height: 2.1,
            depth: 0.2,
            frame: 0.06,
            leaf_thickness: 0.04,
            style: 0,
            panels: 2,
            panel_columns: 1,
            leaves: 1,
            sliding: false,
            open: 0.0,
            swing: 0,
            handle: 0,
            handle_height: 1.0,
            handle_side: 0,
            casing: 0.07,
            threshold: false,
            in_wall: false,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A door in its frame, with its architrave, hinges and handles: hung or
    /// sliding, of one leaf or more, panelled, flush, glazed or louvred. In a
    /// wall or a room (`in_wall`), the wall is opened for it.
    AddDoor,
    AddDoorParams,
    "object.add_door",
    "Add Door",
    |p| {
        sizes(&[
            ("width", p.width),
            ("height", p.height),
            ("depth", p.depth),
            ("frame", p.frame),
        ])?;
        let m = arch::door(&arch::Door {
            width: p.width as f32,
            height: p.height as f32,
            depth: p.depth as f32,
            frame: p.frame as f32,
            leaf: p.leaf_thickness as f32,
            style: match p.style {
                1 => arch::LeafStyle::Flush,
                2 => arch::LeafStyle::Glazed,
                3 => arch::LeafStyle::HalfGlazed,
                4 => arch::LeafStyle::Louvred,
                _ => arch::LeafStyle::Panelled,
            },
            panels: p.panels,
            panel_columns: p.panel_columns,
            leaves: p.leaves,
            sliding: p.sliding,
            open: p.open as f32,
            swing_in: p.swing == 0,
            handle: match p.handle {
                1 => arch::Handle::Knob,
                2 => arch::Handle::Pull,
                3 => arch::Handle::None,
                _ => arch::Handle::Lever,
            },
            handle_height: p.handle_height as f32,
            handle_right: p.handle_side == 0,
            casing: p.casing.max(0.0) as f32,
            threshold: p.threshold,
        });
        made_opening(
            "Door",
            m,
            &[
                (arch::DOOR_SLOTS[0], oak),
                (arch::DOOR_SLOTS[1], satin),
                (arch::DOOR_SLOTS[2], stainless),
                (arch::DOOR_SLOTS[3], satin),
                (arch::DOOR_SLOTS[4], glass),
            ],
        )
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddWindowParams {
    #[param(min = 0.1, soft_max = 5.0, unit = "length")]
    pub width: f64,
    #[param(min = 0.1, soft_max = 4.0, unit = "length")]
    pub height: f64,
    /// The frame's depth.
    #[param(min = 0.02, soft_max = 1.0, unit = "length")]
    pub depth: f64,
    /// The frame's width.
    #[param(min = 0.01, soft_max = 0.3, unit = "length")]
    pub frame: f64,
    /// How high its bottom is above the floor.
    #[param(min = 0.0, soft_max = 3.0, unit = "length")]
    pub sill_height: f64,
    /// How it opens: fixed, hung at the sides, sliding, hung at the top, or
    /// up and down.
    #[param(variants("fixed", "casement", "sliding", "awning", "hung"))]
    pub style: u32,
    /// Sashes side by side, where it opens.
    #[param(min = 1, max = 8, unit = "count")]
    pub sashes: u32,
    /// How far it is open: zero shut, one as far as it goes.
    #[param(min = 0.0, max = 1.0, unit = "factor")]
    pub open: f64,
    /// The way it opens: into the room, or out.
    #[param(variants("in", "out"))]
    pub swing: u32,
    /// Panes across.
    #[param(min = 1, max = 12, unit = "count")]
    pub columns: u32,
    /// Panes up.
    #[param(min = 1, max = 12, unit = "count")]
    pub rows: u32,
    /// The bars between the panes.
    #[param(min = 0.005, soft_max = 0.2, unit = "length")]
    pub bar_width: f64,
    /// The glass's thickness, all its sheets together.
    #[param(min = 0.001, soft_max = 0.05, unit = "length")]
    pub glass_thickness: f64,
    /// Sheets of glass in a pane: two for double glazing.
    #[param(min = 1, max = 3, unit = "count")]
    pub sheets: u32,
    /// How far the sill stands out in front; zero for none.
    #[param(min = 0.0, soft_max = 0.3, unit = "length")]
    pub sill_depth: f64,
    /// The architrave's width inside, over a window board; zero for neither.
    #[param(min = 0.0, soft_max = 0.2, unit = "length")]
    pub casing: f64,
    /// In the selected wall or room, which opens for it, at the place nearest
    /// its location; with none selected it stands by itself.
    pub in_wall: bool,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddWindowParams {
    fn default() -> Self {
        Self {
            width: 1.2,
            height: 1.4,
            depth: 0.15,
            frame: 0.06,
            sill_height: 0.9,
            style: 1,
            sashes: 2,
            open: 0.0,
            swing: 1,
            columns: 2,
            rows: 1,
            bar_width: 0.036,
            glass_thickness: 0.008,
            sheets: 2,
            sill_depth: 0.04,
            casing: 0.06,
            in_wall: false,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A window: a frame and its sashes, double-glazed, that open as they are
    /// hung, on a sill, with an architrave and a board inside.
    AddWindow,
    AddWindowParams,
    "object.add_window",
    "Add Window",
    |p| {
        sizes(&[
            ("width", p.width),
            ("height", p.height),
            ("depth", p.depth),
            ("frame", p.frame),
        ])?;
        if 2.0 * p.frame >= p.width.min(p.height) {
            return Err(OpError::Failed("the frame leaves no room for glass".into()));
        }
        let m = arch::window(&arch::Window {
            width: p.width as f32,
            height: p.height as f32,
            depth: p.depth as f32,
            frame: p.frame as f32,
            sill_height: p.sill_height.max(0.0) as f32,
            style: match p.style {
                1 => arch::WindowStyle::Casement,
                2 => arch::WindowStyle::Sliding,
                3 => arch::WindowStyle::Awning,
                4 => arch::WindowStyle::Hung,
                _ => arch::WindowStyle::Fixed,
            },
            sashes: p.sashes,
            open: p.open as f32,
            swing_in: p.swing == 0,
            columns: p.columns,
            rows: p.rows,
            bar: p.bar_width as f32,
            glass: p.glass_thickness as f32,
            sheets: p.sheets,
            sill: p.sill_depth.max(0.0) as f32,
            casing: p.casing.max(0.0) as f32,
        });
        made_opening(
            "Window",
            m,
            &[
                (arch::WINDOW_SLOTS[0], satin),
                (arch::WINDOW_SLOTS[1], glass),
                (arch::WINDOW_SLOTS[2], stainless),
                (arch::WINDOW_SLOTS[3], satin),
            ],
        )
    }
);

/// How a railing's parameters name what fills it.
fn infill(style: u32) -> arch::Infill {
    match style {
        1 => arch::Infill::Glass,
        2 => arch::Infill::Bars,
        _ => arch::Infill::Balusters,
    }
}

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddStairsParams {
    /// How it goes up: straight, round a corner at a landing, back beside
    /// itself, or round a pole.
    #[param(variants("straight", "l", "u", "spiral"))]
    pub shape: u32,
    /// The way it turns, climbing.
    #[param(variants("right", "left"))]
    pub turn: u32,
    #[param(min = 0.1, soft_max = 5.0, unit = "length")]
    pub width: f64,
    /// The height it climbs: floor to floor.
    #[param(min = 0.05, soft_max = 10.0, unit = "length")]
    pub height: f64,
    /// How far its steps run, all together; a landing is on top of that.
    #[param(min = 0.05, soft_max = 20.0, unit = "length")]
    pub length: f64,
    /// How many steps; fifteen of 18 cm suit a storey.
    #[param(min = 1, max = 200, unit = "count")]
    pub steps: u32,
    /// Concrete under the treads, or open treads.
    pub solid: bool,
    /// The concrete's thickness under the steps; zero for solid down to the
    /// floor.
    #[param(min = 0.0, soft_max = 0.4, unit = "length")]
    pub waist: f64,
    /// What carries open treads: a plate at each side, one beam under their
    /// middle, or nothing.
    #[param(variants("sides", "centre", "none"))]
    pub stringers: u32,
    /// A tread's thickness.
    #[param(min = 0.005, soft_max = 0.2, unit = "length")]
    pub tread_thickness: f64,
    /// How far a tread stands out over the one below.
    #[param(min = 0.0, soft_max = 0.08, unit = "length")]
    pub nosing: f64,
    /// The sides it has a railing on, climbing.
    #[param(variants("none", "left", "right", "both"))]
    pub railing: u32,
    /// What fills the railing between its posts.
    #[param(variants("balusters", "glass", "bars"))]
    pub railing_style: u32,
    /// The handrail's height over the steps' edges.
    #[param(min = 0.2, soft_max = 1.5, unit = "length")]
    pub railing_height: f64,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddStairsParams {
    fn default() -> Self {
        Self {
            shape: 0,
            turn: 0,
            width: 1.0,
            height: 2.7,
            length: 3.6,
            steps: 15,
            solid: true,
            waist: 0.15,
            stringers: 0,
            tread_thickness: 0.04,
            nosing: 0.025,
            railing: 3,
            railing_style: 0,
            railing_height: 0.9,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// Stairs, climbing along +Y: straight, turning at a landing or round a
    /// pole, of concrete or open treads, with railings.
    AddStairs,
    AddStairsParams,
    "object.add_stairs",
    "Add Stairs",
    |p| {
        sizes(&[
            ("width", p.width),
            ("height", p.height),
            ("length", p.length),
        ])?;
        let m = arch::stairs(&arch::Stairs {
            shape: match p.shape {
                1 => arch::StairShape::L,
                2 => arch::StairShape::U,
                3 => arch::StairShape::Spiral,
                _ => arch::StairShape::Straight,
            },
            width: p.width as f32,
            height: p.height as f32,
            length: p.length as f32,
            steps: p.steps,
            turn_right: p.turn == 0,
            solid: p.solid,
            waist: p.waist.max(0.0) as f32,
            stringers: match p.stringers {
                1 => arch::Stringers::Centre,
                2 => arch::Stringers::None,
                _ => arch::Stringers::Sides,
            },
            tread: p.tread_thickness as f32,
            nosing: p.nosing.max(0.0) as f32,
            rails: [matches!(p.railing, 1 | 3), matches!(p.railing, 2 | 3)],
            railing: arch::Railing {
                height: p.railing_height as f32,
                infill: infill(p.railing_style),
                ..arch::Railing::default()
            },
        });
        made(
            "Stairs",
            m,
            &[
                (arch::STAIR_SLOTS[0], concrete),
                (arch::STAIR_SLOTS[1], oak),
                (arch::STAIR_SLOTS[2], black_steel),
                (arch::STAIR_SLOTS[3], satin),
                (arch::STAIR_SLOTS[4], oak),
                (arch::STAIR_SLOTS[5], glass),
            ],
        )
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddColumnParams {
    /// A shaft between two slabs, a classical column on a moulded base, the
    /// same with flutes, or a steel H-section.
    #[param(variants("plain", "moulded", "fluted", "steel"))]
    pub style: u32,
    #[param(min = 0.02, soft_max = 2.0, unit = "length")]
    pub diameter: f64,
    #[param(min = 0.1, soft_max = 20.0, unit = "length")]
    pub height: f64,
    /// Round, or square; a fluted one is round.
    pub round: bool,
    /// A base and a capital.
    pub base: bool,
    /// How much wider than the shaft they are.
    #[param(min = 1.0, soft_max = 3.0)]
    pub base_scale: f64,
    /// How much thinner its top is than its foot.
    #[param(min = 0.0, max = 0.5, unit = "factor")]
    pub taper: f64,
    /// Sides round a round shaft.
    #[param(min = 3, max = 256, unit = "count")]
    pub segments: u32,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddColumnParams {
    fn default() -> Self {
        Self {
            style: 1,
            diameter: 0.3,
            height: 2.7,
            round: true,
            base: true,
            base_scale: 1.35,
            taper: 0.14,
            segments: 48,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A column: plain, moulded or fluted, round or square, with a base and a
    /// capital, or a steel one bolted down.
    AddColumn,
    AddColumnParams,
    "object.add_column",
    "Add Column",
    |p| {
        sizes(&[("diameter", p.diameter), ("height", p.height)])?;
        let m = arch::column(&arch::Column {
            style: match p.style {
                1 => arch::ColumnStyle::Moulded,
                2 => arch::ColumnStyle::Fluted,
                3 => arch::ColumnStyle::Steel,
                _ => arch::ColumnStyle::Plain,
            },
            diameter: p.diameter as f32,
            height: p.height as f32,
            // Flutes go round a round one.
            round: p.round || p.style == 2,
            base: p.base,
            base_scale: p.base_scale as f32,
            taper: p.taper as f32,
            segments: p.segments,
        });
        let of: (&'static str, Look) = match p.style {
            3 => ("Structural Steel", painted_steel),
            _ => ("Stone", stone),
        };
        made("Column", m, &[of])
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddRailingParams {
    #[param(min = 0.2, soft_max = 30.0, unit = "length")]
    pub length: f64,
    #[param(min = 0.2, soft_max = 3.0, unit = "length")]
    pub height: f64,
    /// What fills it between its posts: balusters, sheets of glass, or bars
    /// along it.
    #[param(variants("balusters", "glass", "bars"))]
    pub style: u32,
    /// How far apart the balusters stand, or the bars lie, at most.
    #[param(min = 0.03, soft_max = 1.0, unit = "length")]
    pub spacing: f64,
    /// How far apart the posts stand, at most.
    #[param(min = 0.2, soft_max = 5.0, unit = "length")]
    pub post_spacing: f64,
    #[param(min = 0.005, soft_max = 0.3, unit = "length")]
    pub post_width: f64,
    #[param(min = 0.002, soft_max = 0.1, unit = "length")]
    pub baluster_width: f64,
    /// The top rail's width.
    #[param(min = 0.01, soft_max = 0.3, unit = "length")]
    pub rail_width: f64,
    /// Round posts and rails, or square.
    pub round: bool,
    /// How much higher its right end is than its left: beside a ramp.
    #[param(soft_min = -3.0, soft_max = 3.0, unit = "length")]
    pub rise: f64,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddRailingParams {
    fn default() -> Self {
        Self {
            length: 3.0,
            height: 1.0,
            style: 0,
            spacing: 0.11,
            post_spacing: 1.5,
            post_width: 0.05,
            baluster_width: 0.014,
            rail_width: 0.06,
            round: false,
            rise: 0.0,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A railing: posts on their base plates, a handrail, and balusters,
    /// glass or bars between them; level, or up a ramp.
    AddRailing,
    AddRailingParams,
    "object.add_railing",
    "Add Railing",
    |p| {
        sizes(&[
            ("length", p.length),
            ("height", p.height),
            ("spacing", p.spacing),
        ])?;
        let m = arch::railing(&arch::Railing {
            length: p.length as f32,
            height: p.height as f32,
            infill: infill(p.style),
            spacing: p.spacing as f32,
            post: p.post_width as f32,
            baluster: p.baluster_width as f32,
            rail: p.rail_width as f32,
            post_spacing: p.post_spacing as f32,
            round: p.round,
            rise: p.rise as f32,
        });
        made(
            "Railing",
            m,
            &[
                (arch::RAILING_SLOTS[0], black_steel),
                (arch::RAILING_SLOTS[1], oak),
                (arch::RAILING_SLOTS[2], glass),
            ],
        )
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddSlabParams {
    #[param(min = 0.1, soft_max = 50.0, unit = "length")]
    pub width: f64,
    #[param(min = 0.1, soft_max = 50.0, unit = "length")]
    pub length: f64,
    #[param(min = 0.01, soft_max = 1.0, unit = "length")]
    pub thickness: f64,
    /// Its corners as x, y, x, y… for one that is not a rectangle; its width
    /// and length are then not read.
    #[param(hidden, unit = "length")]
    pub outline: Vec<f64>,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddSlabParams {
    fn default() -> Self {
        Self {
            width: 4.0,
            length: 4.0,
            thickness: 0.2,
            outline: Vec::new(),
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A floor slab, its top at its origin: the level it is the floor of.
    AddSlab,
    AddSlabParams,
    "object.add_slab",
    "Add Floor Slab",
    |p| {
        sizes(&[
            ("width", p.width),
            ("length", p.length),
            ("thickness", p.thickness),
        ])?;
        let m = match super::walls::outline_of(&p.outline) {
            Some(outline) => arch::slab_of(&outline, p.thickness as f32),
            None => arch::slab(p.width as f32, p.length as f32, p.thickness as f32),
        };
        made("Floor Slab", m, &[("Concrete", concrete)])
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddRoofParams {
    /// Its shape.
    #[param(variants("gable", "hip", "shed", "flat"))]
    pub kind: u32,
    /// What keeps the rain out: clay tiles, slates, sheet metal with standing
    /// seams, or nothing over the deck.
    #[param(variants("tiles", "slates", "metal", "plain"))]
    pub covering: u32,
    /// The plan across the slopes.
    #[param(min = 0.1, soft_max = 50.0, unit = "length")]
    pub width: f64,
    /// The plan along the ridge.
    #[param(min = 0.1, soft_max = 50.0, unit = "length")]
    pub length: f64,
    /// From the eaves line up to the ridge.
    #[param(min = 0.01, soft_max = 10.0, unit = "length")]
    pub rise: f64,
    #[param(min = 0.01, soft_max = 1.0, unit = "length")]
    pub thickness: f64,
    /// How far it reaches past the walls.
    #[param(min = 0.0, soft_max = 2.0, unit = "length")]
    pub overhang: f64,
    /// Boards along its eaves and up its ends.
    pub fascia: bool,
    /// Gutters along its eaves.
    pub gutters: bool,
    /// How far down from its foot the pipes from the gutters go: the walls'
    /// height; zero for none.
    #[param(min = 0.0, soft_max = 10.0, unit = "length")]
    pub downpipes: f64,
    /// The walls under its ends, by thickness; zero leaves them open.
    #[param(min = 0.0, soft_max = 0.5, unit = "length")]
    pub end_walls: f64,
    /// How high the wall round a flat one stands; zero for none.
    #[param(min = 0.0, soft_max = 1.5, unit = "length")]
    pub parapet: f64,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddRoofParams {
    fn default() -> Self {
        Self {
            kind: 0,
            covering: 0,
            width: 6.0,
            length: 8.0,
            rise: 2.0,
            thickness: 0.15,
            overhang: 0.4,
            fascia: true,
            gutters: true,
            downpipes: 0.0,
            end_walls: 0.2,
            parapet: 0.3,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A roof over a plan — gable, hip, shed or flat — tiled, slated or in
    /// sheet metal, with its boards and gutters, its eaves at its origin's
    /// height: set it on the walls' tops.
    AddRoof,
    AddRoofParams,
    "object.add_roof",
    "Add Roof",
    |p| {
        sizes(&[
            ("width", p.width),
            ("length", p.length),
            ("rise", p.rise),
            ("thickness", p.thickness),
        ])?;
        let kind = match p.kind {
            1 => arch::RoofKind::Hip,
            2 => arch::RoofKind::Shed,
            3 => arch::RoofKind::Flat,
            _ => arch::RoofKind::Gable,
        };
        let covering = match p.covering {
            1 => arch::Covering::Slates,
            2 => arch::Covering::Metal,
            3 => arch::Covering::Plain,
            _ => arch::Covering::Tiles,
        };
        let m = arch::roof(&arch::Roof {
            kind,
            covering,
            width: p.width as f32,
            length: p.length as f32,
            rise: p.rise as f32,
            thickness: p.thickness as f32,
            overhang: p.overhang.max(0.0) as f32,
            fascia: p.fascia,
            gutters: p.gutters,
            downpipes: p.downpipes.max(0.0) as f32,
            end_walls: p.end_walls.max(0.0) as f32,
            parapet: p.parapet.max(0.0) as f32,
        });
        let flat = kind == arch::RoofKind::Flat;
        let over: (&'static str, Look) = match covering {
            arch::Covering::Plain => ("Concrete", concrete),
            _ if flat => ("Roof Membrane", membrane),
            arch::Covering::Tiles => (arch::ROOF_SLOTS[0], terracotta),
            arch::Covering::Slates => ("Roof Slates", slate),
            arch::Covering::Metal => ("Roof Sheet", zinc),
        };
        let deck: (&'static str, Look) = if flat {
            ("Concrete", concrete)
        } else {
            (arch::ROOF_SLOTS[3], pine)
        };
        made(
            "Roof",
            m,
            &[
                over,
                (arch::ROOF_SLOTS[1], satin),
                (arch::ROOF_SLOTS[2], zinc),
                deck,
                (arch::ROOM_SLOTS[1], render),
            ],
        )
    }
);

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddCurtainWallParams {
    #[param(min = 0.2, soft_max = 50.0, unit = "length")]
    pub length: f64,
    #[param(min = 0.2, soft_max = 30.0, unit = "length")]
    pub height: f64,
    /// How wide a pane is at the most: the uprights stand no further apart.
    #[param(min = 0.1, soft_max = 4.0, unit = "length")]
    pub pane_width: f64,
    /// How high a pane is at the most: the bars across lie no further apart.
    #[param(min = 0.1, soft_max = 6.0, unit = "length")]
    pub pane_height: f64,
    /// The bars' width, seen from the front.
    #[param(min = 0.01, soft_max = 0.2, unit = "length")]
    pub mullion: f64,
    /// The bars from front to back.
    #[param(min = 0.02, soft_max = 0.4, unit = "length")]
    pub depth: f64,
    #[param(min = 0.004, soft_max = 0.06, unit = "length")]
    pub glass_thickness: f64,
    /// How high the solid panels along its foot are; zero for glass down to
    /// the floor.
    #[param(min = 0.0, soft_max = 1.5, unit = "length")]
    pub foot_panel: f64,
    /// How high those along its head are, before the floor above; zero for
    /// glass up to the top.
    #[param(min = 0.0, soft_max = 1.5, unit = "length")]
    pub head_panel: f64,
    /// Where it stands: the middle of its foot.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it runs along X and
    /// faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddCurtainWallParams {
    fn default() -> Self {
        Self {
            length: 6.0,
            height: 3.0,
            pane_width: 1.2,
            pane_height: 2.4,
            mullion: 0.05,
            depth: 0.15,
            glass_thickness: 0.028,
            foot_panel: 0.0,
            head_panel: 0.0,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}

element!(
    /// A curtain wall along X: glass in a grid of metal bars, before the
    /// floors or between them.
    AddCurtainWall,
    AddCurtainWallParams,
    "object.add_curtain_wall",
    "Add Curtain Wall",
    |p| {
        sizes(&[
            ("length", p.length),
            ("height", p.height),
            ("width of a pane", p.pane_width),
            ("height of a pane", p.pane_height),
        ])?;
        let m = arch::curtain_wall(&arch::CurtainWall {
            length: p.length as f32,
            height: p.height as f32,
            pane_width: p.pane_width as f32,
            pane_height: p.pane_height as f32,
            bar: p.mullion as f32,
            depth: p.depth as f32,
            glass: p.glass_thickness as f32,
            foot: p.foot_panel as f32,
            head: p.head_panel as f32,
        });
        made(
            "Curtain Wall",
            m,
            &[
                (arch::CURTAIN_SLOTS[0], anodised),
                (arch::CURTAIN_SLOTS[1], glass),
                (arch::CURTAIN_SLOTS[2], enamelled),
            ],
        )
    }
);

/// What `op_id`'s parameters make, for `object.arch_set`.
pub(crate) fn build_line(op_id: &str, map: &PropertyMap) -> Result<Built, OpError> {
    match op_id {
        "object.add_wall" => AddWall::build(&AddWallParams::from_map(map)),
        "object.add_room" => super::walls::AddRoomParams::from_map(map).build(),
        "object.add_door" => AddDoor::build(&AddDoorParams::from_map(map)),
        "object.add_window" => AddWindow::build(&AddWindowParams::from_map(map)),
        "object.add_stairs" => AddStairs::build(&AddStairsParams::from_map(map)),
        "object.add_column" => AddColumn::build(&AddColumnParams::from_map(map)),
        "object.add_railing" => AddRailing::build(&AddRailingParams::from_map(map)),
        "object.add_slab" => AddSlab::build(&AddSlabParams::from_map(map)),
        "object.add_roof" => AddRoof::build(&AddRoofParams::from_map(map)),
        "object.add_curtain_wall" => AddCurtainWall::build(&AddCurtainWallParams::from_map(map)),
        other => Err(OpError::Failed(format!(
            "`{other}` is not an architectural element"
        ))),
    }
}

/// Whether a parameter does anything for such an element, or a panel is to
/// leave it out: a flush door has no panels to count.
pub fn answers(op_id: &str, params: &PropertyMap, name: &str) -> bool {
    match op_id {
        "object.add_wall" => {
            let p = AddWallParams::from_map(params);
            match name {
                "length" | "bow" => p.path.is_empty(),
                "thickness" => p.layers.trim().is_empty(),
                _ => true,
            }
        }
        "object.add_room" => {
            let p = super::walls::AddRoomParams::from_map(params);
            match name {
                "width" | "length" => p.outline.is_empty(),
                "thickness" => p.layers.trim().is_empty(),
                _ => true,
            }
        }
        "object.add_slab" => {
            let p = AddSlabParams::from_map(params);
            p.outline.is_empty() || !matches!(name, "width" | "length")
        }
        "object.add_door" => {
            let p = AddDoorParams::from_map(params);
            let flush = p.style == 1 || (p.style == 0 && p.panels == 0);
            match name {
                "panels" => p.style != 1,
                "panel_columns" => !flush,
                "swing" => !p.sliding,
                "handle_height" => p.handle != 3,
                _ => true,
            }
        }
        "object.add_window" => {
            let p = AddWindowParams::from_map(params);
            match name {
                "sashes" | "open" => p.style != 0,
                "swing" => matches!(p.style, 1 | 3),
                "bar_width" => p.columns > 1 || p.rows > 1,
                _ => true,
            }
        }
        "object.add_stairs" => {
            let p = AddStairsParams::from_map(params);
            let spiral = p.shape == 3;
            match name {
                "turn" => p.shape != 0,
                "solid" => !spiral,
                "waist" => !spiral && p.solid,
                "stringers" => !spiral && !p.solid,
                "railing_style" | "railing_height" => p.railing != 0,
                _ => true,
            }
        }
        "object.add_column" => {
            let p = AddColumnParams::from_map(params);
            match name {
                "round" => p.style < 2,
                "segments" => p.style == 2 || (p.style < 2 && p.round),
                "base_scale" => p.base,
                "taper" => matches!(p.style, 1 | 2),
                _ => true,
            }
        }
        "object.add_railing" => {
            let p = AddRailingParams::from_map(params);
            match name {
                "spacing" | "baluster_width" => p.style != 1,
                _ => true,
            }
        }
        "object.add_roof" => {
            let p = AddRoofParams::from_map(params);
            let flat = p.kind == 3;
            match name {
                "rise" | "fascia" | "gutters" => !flat,
                "downpipes" => !flat && p.gutters,
                "end_walls" => matches!(p.kind, 0 | 2),
                "parapet" => flat,
                _ => true,
            }
        }
        _ => true,
    }
}

/// The parameter of this name of an element, where the design's parameters
/// can hold it: a number, and one that does something for it as it is.
pub fn drivable(
    op_id: &str,
    params: &PropertyMap,
    name: &str,
) -> Option<&'static kreate_reflect::PropertyDesc> {
    use kreate_reflect::PropertyKind;
    let mut registry = crate::operator::OperatorRegistry::new();
    register(&mut registry);
    let desc = registry
        .get(op_id)?
        .schema
        .iter()
        .find(|p| p.name == name)?;
    let number = matches!(desc.kind, PropertyKind::Float | PropertyKind::Int);
    (number && !desc.hidden && answers(op_id, params, name)).then_some(desc)
}

/// Makes every element that the design's parameters hold as they now have it:
/// a room as wide as `span` says, with its doors, its floor and its ceiling.
/// One held to what it cannot be is refused, and says so. How many changed.
pub(super) fn follow_parameters(d: &mut Document) -> Result<usize, OpError> {
    use kreate_reflect::{PropertyKind, Unit};
    use kreate_scene::design::Bound;
    let metres = d.design.parameters_in().metres();
    // By the object, so that one held in three places is made once.
    let mut held: Vec<(ObjectId, Vec<(String, f64)>)> = Vec::new();
    for b in &d.design.bindings {
        let Bound::Element { object, name } = &b.target else {
            continue;
        };
        let (Some(id), Ok(v)) = (d.object_by_uid(*object), d.design.evaluate(&b.expression)) else {
            continue;
        };
        match held.iter_mut().find(|(of, _)| *of == id) {
            Some((_, all)) => all.push((name.clone(), v)),
            None => held.push((id, vec![(name.clone(), v)])),
        }
    }
    if held.is_empty() {
        return Ok(0);
    }
    let mut registry = crate::operator::OperatorRegistry::new();
    register(&mut registry);
    let mut changed = 0;
    for (id, values) in held {
        let Some(o) = d.object(id) else { continue };
        let Some(mut call) = o.generator.as_deref().and_then(|l| read_line(l).ok()) else {
            continue;
        };
        let called = o.name.clone();
        // What the line leaves out is its default.
        let mut all = registry
            .get(call.op_id)
            .map_or_else(PropertyMap::new, |i| i.defaults());
        for (name, value) in call.params.iter() {
            all.set(name, value.clone());
        }
        let mut differs = false;
        for (name, v) in values {
            // Held once, and since then something else decides it: a wall
            // drawn round a corner has no one length.
            let Some(desc) = drivable(call.op_id, &call.params, &name) else {
                continue;
            };
            let v = match desc.unit {
                Unit::Length => v * metres,
                Unit::Angle => v.to_radians(),
                _ => v,
            };
            let want = match desc.kind {
                PropertyKind::Int => PropertyValue::Int(v.round() as i64),
                _ => PropertyValue::Float(v),
            };
            let number = |v: &PropertyValue| v.as_float().unwrap_or(f64::NAN);
            let allowed = number(&desc.clamp(want.clone()));
            if (allowed - number(&want)).abs() > 1e-9 || !v.is_finite() {
                let (unit, one) = match desc.unit {
                    Unit::Length => (format!(" {}", d.design.parameters_in().symbol()), metres),
                    Unit::Angle => (" degrees".to_string(), 1f64.to_radians()),
                    _ => (String::new(), 1.0),
                };
                let told = |v: f64| (v / one * 1e4).round() / 1e4;
                return Err(OpError::Failed(format!(
                    "{called}'s {name} cannot be {}{unit}: {} is as far as it goes",
                    told(number(&want)),
                    told(allowed),
                )));
            }
            let has = all.get(desc.name).map(number);
            if has.is_none_or(|has| (has - number(&want)).abs() > 1e-9) {
                call.params.set(desc.name, want);
                differs = true;
            }
        }
        if differs {
            make_again(d, id, &call).map_err(|e| {
                OpError::Failed(format!("{called}, as the parameters have it: {e}"))
            })?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Makes an element again from its line, changed, with what is in it and what
/// goes with it: its openings, its floor and its ceiling.
fn make_again(d: &mut Document, id: ObjectId, call: &crate::script::Call) -> Result<(), OpError> {
    let kept = super::walls::keep_openings(d, id);
    rebuild(d, id, call)?;
    match kept {
        Some(kept) => super::walls::follow_wall(d, id, kept),
        None => Ok(()),
    }
}

/// What a stair is to climb: what a building's rules and a joiner ask.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StairFigures {
    /// The height of a step.
    pub riser: f64,
    /// The depth of one, edge to edge; of a spiral, where one walks.
    pub going: f64,
    /// Two risers and a going: a stride, comfortable from 0.55 to 0.7 m.
    pub stride: f64,
    /// How steep it is, in radians.
    pub pitch: f64,
}

/// A stair's figures, at the size it is drawn.
pub fn stair_figures(doc: &Document, id: ObjectId) -> Option<StairFigures> {
    let o = doc.object(id)?;
    let call = read_line(o.generator.as_deref()?).ok()?;
    if call.op_id != "object.add_stairs" {
        return None;
    }
    let p = AddStairsParams::from_map(&call.params);
    let scale = o.transform.scale.abs();
    let steps = f64::from(p.steps.max(1));
    let (riser, going) = (p.height * scale.z / steps, p.length * scale.y / steps);
    Some(StairFigures {
        riser,
        going,
        stride: 2.0 * riser + going,
        pitch: riser.atan2(going),
    })
}

/// An element's line read back: its operator and parameters.
pub fn read_line(line: &str) -> Result<crate::script::Call, OpError> {
    let mut registry = crate::operator::OperatorRegistry::new();
    register(&mut registry);
    let mut call =
        crate::script::parse_call(&registry, line).map_err(|e| OpError::Failed(e.to_string()))?;
    if !ELEMENTS.contains(&call.op_id) {
        return Err(OpError::Failed(format!(
            "`{}` is not an architectural element",
            call.op_id
        )));
    }
    // A line from a file is held to the operator's own limits before
    // anything is built from it, as the panel holds what is typed.
    if let Some(info) = registry.get(call.op_id) {
        for desc in info.schema {
            if let Some(value) = call.params.get(desc.name).cloned() {
                call.params.set(desc.name, desc.clamp(value));
            }
        }
    }
    as_thick_as_layers(&mut call.params);
    Ok(call)
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct ArchSetParams {
    /// The element's line with its new parameters, as its generator keeps
    /// it: `kreate.ops.object.add_door(width=1.0, panels=4)`.
    pub call: String,
}

/// Makes the active architectural element again from its line, changed:
/// its mesh in place, the object, its transform and its materials kept.
pub struct ArchSet;

impl Operator for ArchSet {
    type Params = ArchSetParams;
    fn id() -> &'static str {
        "object.arch_set"
    }
    fn label() -> &'static str {
        "Set Architecture"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        doc.selection
            .active
            .and_then(|id| doc.object(id))
            .is_some_and(|o| o.generator.is_some() && o.mesh().is_some())
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let d = doc.document();
        let id = d
            .selection
            .active
            .filter(|id| d.object(*id).is_some_and(|o| o.generator.is_some()))
            .ok_or_else(|| OpError::Failed("select an architectural element".into()))?;
        let call = read_line(&params.call)?;
        let d = doc.document_mut();
        make_again(d, id, &call)?;
        // What the design's parameters hold of it stays where they have it.
        follow_parameters(d)?;
        Ok(OpResult::Finished)
    }
}

/// Makes an element's mesh again from `call`, and keeps that as its line.
pub(super) fn rebuild(
    d: &mut Document,
    id: ObjectId,
    call: &crate::script::Call,
) -> Result<(), OpError> {
    let object = d.object(id);
    let mesh_id = object
        .and_then(|o| o.mesh())
        .ok_or_else(|| OpError::Failed("the element has no mesh".into()))?;
    let built = build_line(call.op_id, &call.params)?;
    let line = generator_line(call.op_id, &call.params);
    // Which slot was what, as the line it has made them.
    let was = object
        .and_then(|o| read_line(o.generator.as_deref()?).ok())
        .and_then(|c| build_line(c.op_id, &c.params).ok())
        .map_or_else(|| built.slots.clone(), |b| b.slots);
    let old = d.mesh_slots(mesh_id).to_vec();
    // The materials it has go with what they are on, so a door repainted
    // stays repainted; what it did not have gets the element's own, and so
    // does what nobody chose and is now to be something else — tiles on a
    // roof that is to be slated.
    let slots: Vec<Option<MaterialId>> = built
        .slots
        .iter()
        .map(|slot| {
            let before = was.iter().position(|s| s.part == slot.part);
            before
                .and_then(|i| Some((was[i], old.get(i).copied().flatten()?)))
                .filter(|(was, has)| {
                    let own = |m: &Material| m.name == was.name;
                    was.name == slot.name || !d.material(*has).is_some_and(own)
                })
                .map(|(_, has)| has)
                .or_else(|| Some(material(d, slot.name, slot.look)))
        })
        .collect();
    *d.mesh_mut(mesh_id).expect("the element's mesh") = built.mesh;
    d.set_mesh_slots(mesh_id, slots);
    let element = d.object_mut(id).expect("the element");
    // How its parts were painted goes with the parts too.
    let look = |part| element.looks.of(was.iter().position(|s| s.part == part)?);
    element.looks.slots = built.slots.iter().map(|s| look(s.part)).collect();
    element.generator = Some(line);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::operator::Mode;
    use crate::{OperatorRegistry, PropertyValue};
    use kreate_reflect::PropertyKind;

    fn run(
        r: &OperatorRegistry,
        h: &mut History,
        doc: &mut Document,
        id: &str,
        pairs: &[(&'static str, PropertyValue)],
    ) -> Result<OpResult, OpError> {
        let mut p = PropertyMap::new();
        for (k, v) in pairs {
            p.set(k, v.clone());
        }
        h.dispatch(r, doc, &Context { mode: Mode::Object }, id, &p)
    }

    fn setup() -> (OperatorRegistry, History, Document) {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        (r, History::new(), Document::new())
    }

    /// How wide a hole a door or a window has a wall cut.
    fn hole_width(doc: &Document, id: ObjectId) -> f32 {
        let mesh = doc.object(id).and_then(|o| o.mesh()).unwrap();
        let (lo, hi) = arch::opening(doc.mesh(mesh).unwrap()).unwrap();
        hi.x - lo.x
    }

    /// Every element is added as a closed solid, selected, with its
    /// materials and the line that made it; two windows share one glass.
    #[test]
    fn every_element_is_added_with_its_materials() {
        let (r, mut h, mut doc) = setup();
        for id in ELEMENTS.iter().chain(["object.add_window"].iter()) {
            run(&r, &mut h, &mut doc, id, &[]).unwrap_or_else(|e| panic!("{id}: {e:?}"));
            let o = doc.object(doc.selection.active.unwrap()).unwrap();
            assert!(is_element(o.generator.as_deref().unwrap()), "{id}");
            let mesh_id = o.mesh().unwrap();
            let mp = kreate_mesh::measure::mass_properties(doc.mesh(mesh_id).unwrap(), |p| p);
            assert!(mp.closed && mp.volume > 0.0, "{id}");
            assert!(doc.mesh_slots(mesh_id).iter().all(|s| s.is_some()), "{id}");
            let line = o.generator.as_deref().expect("its line kept");
            assert!(line.contains(id) && !line.contains("location"), "{line}");
        }
        // Each once and a second window, and the room's floor.
        assert_eq!(doc.object_count(), 12);
        let glass: Vec<_> = doc.materials().filter(|(_, m)| m.name == "Glass").collect();
        assert_eq!(glass.len(), 1, "one glass for both windows");
        assert!(glass[0].1.thin, "a pane: seen through, not bent");
    }

    /// Its sizes are its parameters: a wider door, and nonsense refused.
    #[test]
    fn sizes_shape_the_element_and_nonsense_is_refused() {
        let (r, mut h, mut doc) = setup();
        run(
            &r,
            &mut h,
            &mut doc,
            "object.add_door",
            &[
                ("width", PropertyValue::Float(1.2)),
                ("location", PropertyValue::Vec3([2.0, 0.0, 0.0])),
            ],
        )
        .unwrap();
        let id = doc.selection.active.unwrap();
        let (lo, hi) = doc.object_world_bounds(id).unwrap();
        assert!((lo.x + hi.x - 4.0).abs() < 1e-4);
        assert!((hole_width(&doc, id) - 1.32).abs() < 1e-4);
        assert!(run(
            &r,
            &mut h,
            &mut doc,
            "object.add_window",
            &[("frame", PropertyValue::Float(0.8))],
        )
        .is_err());
    }

    /// A door made, moved and repainted, then made wider with four panels
    /// from its kept line: the same object, still where it was moved to,
    /// still repainted, its mesh the new one — and one undo puts it back.
    #[test]
    fn an_element_is_changed_after_from_its_line() {
        let (r, mut h, mut doc) = setup();
        run(&r, &mut h, &mut doc, "object.add_door", &[]).unwrap();
        let id = doc.selection.active.unwrap();
        doc.object_mut(id).unwrap().transform.translation = DVec3::new(5.0, 0.0, 0.0);
        let mesh_id = doc.object(id).unwrap().mesh().unwrap();
        let painted = doc.add_material(Material {
            name: "Green Paint".into(),
            ..Default::default()
        });
        let mut slots = doc.mesh_slots(mesh_id).to_vec();
        slots[0] = Some(painted);
        doc.set_mesh_slots(mesh_id, slots);
        let before = doc.mesh(mesh_id).unwrap().num_faces();

        let line = doc.object(id).unwrap().generator.clone().unwrap();
        let mut call = read_line(&line).unwrap();
        call.params.set("width", PropertyValue::Float(1.2));
        call.params.set("panels", PropertyValue::Int(4));
        let changed = call.params.to_script_call(call.op_id);
        run(
            &r,
            &mut h,
            &mut doc,
            "object.arch_set",
            &[("call", PropertyValue::Text(changed))],
        )
        .unwrap();
        assert_eq!(doc.object_count(), 1, "the same object");
        let o = doc.object(id).unwrap();
        assert_eq!(o.mesh(), Some(mesh_id), "its mesh, made again");
        assert_eq!(o.transform.translation, DVec3::new(5.0, 0.0, 0.0));
        assert_eq!(doc.mesh_slots(mesh_id)[0], Some(painted), "its paint kept");
        assert!((hole_width(&doc, id) - 1.32).abs() < 1e-4);
        assert!(
            doc.mesh(mesh_id).unwrap().num_faces() > before,
            "more panels"
        );
        let kept = read_line(o.generator.as_deref().unwrap()).unwrap();
        assert_eq!(kept.params.get("panels"), Some(&PropertyValue::Int(4)));

        assert!(h.undo(&mut doc));
        assert!((hole_width(&doc, id) - 1.02).abs() < 1e-4, "undone");
    }

    /// Whatever is chosen of whatever there is to choose, an element is a
    /// closed solid, and each of its materials is on something.
    #[test]
    fn every_choice_makes_a_whole_element() {
        let (r, ..) = setup();
        for id in ELEMENTS {
            let info = r.get(id).unwrap();
            let mut lines = vec![info.defaults()];
            for desc in info.schema {
                let choices: Vec<PropertyValue> = match info.defaults().get(desc.name) {
                    Some(PropertyValue::Bool(b)) => vec![PropertyValue::Bool(!b)],
                    Some(PropertyValue::Enum(_)) => {
                        let PropertyKind::Enum { variants } = desc.kind else {
                            unreachable!("{}", desc.name)
                        };
                        (0..variants.len() as u32)
                            .map(PropertyValue::Enum)
                            .collect()
                    }
                    Some(PropertyValue::Int(n)) => vec![1, 3, n + 1]
                        .into_iter()
                        .map(PropertyValue::Int)
                        .collect(),
                    _ => continue,
                };
                // Each with each of what was chosen so far.
                for line in lines.clone() {
                    for choice in &choices {
                        let mut line = line.clone();
                        line.set(desc.name, choice.clone());
                        lines.push(line);
                    }
                }
                lines.truncate(400);
            }
            for line in lines {
                let told = line.to_script_call(id);
                let built = build_line(id, &line).unwrap_or_else(|e| panic!("{told}: {e:?}"));
                let whole = kreate_mesh::measure::mass_properties(&built.mesh, |p| p);
                assert!(whole.closed && whole.volume > 0.0, "{told}");
                let used = used_slots(&built.mesh, built.slots.len());
                let door = matches!(id, "object.add_door" | "object.add_window");
                assert!(used.last() == Some(&true), "{told}");
                assert!(door || !used.contains(&false), "{told}");
            }
        }
    }

    /// What a panel leaves out is something there is.
    #[test]
    fn what_does_nothing_is_a_parameter() {
        let (r, ..) = setup();
        let left_out = |id: &str, pairs: &[(&'static str, PropertyValue)]| {
            let info = r.get(id).unwrap();
            let mut p = info.defaults();
            for (name, value) in pairs {
                p.set(name, value.clone());
            }
            let names = info.schema.iter().map(|d| d.name);
            names
                .filter(|name| !answers(id, &p, name))
                .collect::<Vec<_>>()
        };
        use PropertyValue::{Bool, Enum};
        let door = [
            ("style", Enum(1)),
            ("sliding", Bool(true)),
            ("handle", Enum(3)),
        ];
        assert_eq!(
            left_out("object.add_door", &door),
            ["panels", "panel_columns", "swing", "handle_height"]
        );
        assert_eq!(
            left_out("object.add_window", &[("style", Enum(0))]),
            ["sashes", "open", "swing"]
        );
        assert_eq!(
            left_out(
                "object.add_stairs",
                &[("shape", Enum(3)), ("railing", Enum(0))]
            ),
            [
                "solid",
                "waist",
                "stringers",
                "railing_style",
                "railing_height"
            ]
        );
        assert_eq!(left_out("object.add_stairs", &[]), ["turn", "stringers"]);
        assert_eq!(
            left_out("object.add_column", &[("style", Enum(3))]),
            ["round", "taper", "segments"]
        );
        assert_eq!(
            left_out("object.add_column", &[("style", Enum(2))]),
            ["round"]
        );
        assert_eq!(
            left_out("object.add_railing", &[("style", Enum(1))]),
            ["spacing", "baluster_width"]
        );
        assert_eq!(left_out("object.add_roof", &[]), ["parapet"]);
        assert_eq!(
            left_out("object.add_roof", &[("kind", Enum(3))]),
            ["rise", "fascia", "gutters", "downpipes", "end_walls"]
        );
        assert!(left_out("object.add_wall", &[]).is_empty());
        let layers = [("layers", PropertyValue::Text("Brick 100".into()))];
        assert_eq!(left_out("object.add_wall", &layers), ["thickness"]);
    }

    /// A roof changed from tiles to slates is made of slate; one somebody
    /// painted stays as painted, and what they gave its boards goes with the
    /// boards when the slots before them come and go.
    #[test]
    fn what_nobody_chose_follows_the_style() {
        let (r, mut h, mut doc) = setup();
        let names = |doc: &Document, id: ObjectId| -> Vec<String> {
            let mesh = doc.object(id).and_then(|o| o.mesh()).unwrap();
            let slots = doc.mesh_slots(mesh).iter();
            slots
                .map(|m| doc.material(m.unwrap()).unwrap().name.clone())
                .collect()
        };
        let mut set = |doc: &mut Document, id: ObjectId, pairs: &[(&'static str, u32)]| {
            let line = doc.object(id).unwrap().generator.clone().unwrap();
            let mut call = read_line(&line).unwrap();
            for (name, value) in pairs {
                call.params.set(name, PropertyValue::Enum(*value));
            }
            let line = PropertyValue::Text(call.params.to_script_call(call.op_id));
            run(&r, &mut h, doc, "object.arch_set", &[("call", line)]).unwrap();
        };
        let mut h2 = History::new();
        run(&r, &mut h2, &mut doc, "object.add_roof", &[]).unwrap();
        let roof = doc.selection.active.unwrap();
        assert_eq!(names(&doc, roof)[0], "Roof Tiles");
        set(&mut doc, roof, &[("covering", 1)]);
        assert_eq!(names(&doc, roof)[0], "Roof Slates");
        let mesh = doc.object(roof).unwrap().mesh().unwrap();
        let mine = doc.add_material(Material {
            name: "Mine".into(),
            ..Default::default()
        });
        let mut slots = doc.mesh_slots(mesh).to_vec();
        slots[0] = Some(mine);
        doc.set_mesh_slots(mesh, slots);
        set(&mut doc, roof, &[("covering", 2)]);
        assert_eq!(names(&doc, roof)[0], "Mine");

        run(&r, &mut h2, &mut doc, "object.add_stairs", &[]).unwrap();
        let stairs = doc.selection.active.unwrap();
        let mesh = doc.object(stairs).unwrap().mesh().unwrap();
        let at = |names: &[String], name: &str| names.iter().position(|n| n == name);
        let treads = at(&names(&doc, stairs), "Stair Treads").unwrap();
        assert!(treads > 0, "over the concrete");
        let mut slots = doc.mesh_slots(mesh).to_vec();
        slots[treads] = Some(mine);
        doc.set_mesh_slots(mesh, slots);
        // Round a pole there is no concrete, and the treads come first.
        set(&mut doc, stairs, &[("shape", 3)]);
        let spiral = names(&doc, stairs);
        assert_eq!(spiral[0], "Mine", "{spiral:?}");
        assert!(at(&spiral, "Concrete").is_none(), "{spiral:?}");
        set(&mut doc, stairs, &[("shape", 0)]);
        assert_eq!(names(&doc, stairs)[treads], "Mine");
        let f = stair_figures(&doc, stairs).unwrap();
        assert!((f.riser - 0.18).abs() < 1e-9 && (f.going - 0.24).abs() < 1e-9);
        assert!((f.stride - 0.6).abs() < 1e-9 && f.pitch < 0.65);
        assert!(stair_figures(&doc, roof).is_none());
    }

    /// A line from a file with sizes past the limits is held to them.
    #[test]
    fn a_line_past_its_limits_is_held_to_them() {
        let call = read_line("kreate.ops.object.add_door(height=0.001, panels=99)").unwrap();
        assert_eq!(call.params.get("height"), Some(&PropertyValue::Float(0.1)));
        assert_eq!(call.params.get("panels"), Some(&PropertyValue::Int(8)));
        assert!(build_line(call.op_id, &call.params).is_ok());
    }

    /// A line naming something else is refused, and nothing changes.
    #[test]
    fn a_line_that_is_not_an_element_is_refused() {
        let (r, mut h, mut doc) = setup();
        run(&r, &mut h, &mut doc, "object.add_wall", &[]).unwrap();
        let err = run(
            &r,
            &mut h,
            &mut doc,
            "object.arch_set",
            &[(
                "call",
                PropertyValue::Text("kreate.ops.object.delete()".into()),
            )],
        );
        assert!(err.is_err());
        assert_eq!(doc.object_count(), 1);
    }
}
