//! A building as IFC 4, the file other building software reads: walls that
//! know their layers and their doors, rooms, storeys, and what there is of
//! each — not shapes alone.
//!
//! What a building is made of is told by a [`Model`]; this is how it is
//! written. Nothing here knows of documents.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use kreate_math::{DAffine3, DMat3, DVec2, DVec3, Vec3};
use kreate_mesh::MeshData;
use kreate_scene::design::{GridLine, Storey};
use kreate_scene::Document;

use crate::step::{escape, list, real, Writer};

/// A material, as other software shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Material {
    pub name: String,
    /// As a screen shows it: sRGB, each 0 to 1.
    pub colour: [f32; 3],
    /// 0 for one that cannot be seen through, 1 for clear glass.
    pub clear: f32,
    /// Kilograms in a cubic metre.
    pub density: Option<f64>,
}

impl Material {
    /// A material of a document's, on the whole.
    pub fn of(doc: &Document, m: &kreate_scene::document::Material) -> Material {
        let picture = m.base_color_image.and_then(|i| doc.image(i));
        let stain = picture.map_or(Vec3::ONE, |i| {
            let pixels = crate::image_import::rgba8_of(i, kreate_scene::image::ColorSpace::Srgb);
            crate::image_import::mean_of(&pixels)
        });
        let colour = m.base_color.to_array();
        Material {
            name: m.name.clone(),
            colour: [0, 1, 2].map(|i| kreate_math::linear_to_srgb(colour[i] * stain[i])),
            // Glass that is wholly gone is not seen at all.
            clear: (1.0 - m.alpha.clamp(0.0, 1.0)).max(m.transmission.clamp(0.0, 1.0) * 0.75),
            density: m.density,
        }
    }
}

/// A corner of an outline, and a point on the way to the next where that way
/// is an arc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub at: DVec2,
    pub via: Option<DVec2>,
}

impl From<DVec2> for Corner {
    fn from(at: DVec2) -> Self {
        Corner { at, via: None }
    }
}

/// The shape of an element, in its own space, in metres.
#[derive(Clone, Debug)]
pub enum Body {
    /// An outline going straight up from the element's foot.
    Prism {
        outline: Vec<Corner>,
        holes: Vec<Vec<Corner>>,
        height: f64,
        material: Option<usize>,
    },
    /// A round one, about its middle.
    Round {
        radius: f64,
        height: f64,
        material: Option<usize>,
    },
    /// Faces, each part of a mesh that is of one material, where `place` puts
    /// it.
    Faces {
        mesh: Arc<MeshData>,
        place: DAffine3,
        /// By the mesh's slots.
        materials: Vec<Option<usize>>,
        /// These faces of it, or all when none are named.
        only: Vec<u32>,
    },
}

/// What a wall is built of, or another element is of.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Made {
    #[default]
    Unknown,
    Of(Vec<usize>),
    /// Layers across the element's Y, by material and thickness, and whether
    /// one is air: from its −Y face on, or from the +Y one when `turned`.
    Layers {
        name: String,
        layers: Vec<(usize, f64, bool)>,
        turned: bool,
    },
}

/// A value of a property.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Name(String),
    Text(String),
    Length(f64),
    Count(i64),
}

/// How much there is of something, in metres and kilograms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    Length(f64),
    Area(f64),
    Volume(f64),
    Weight(f64),
}

/// A set of properties or of amounts, by the name the standard gives it.
pub type Set<T> = (&'static str, Vec<(&'static str, T)>);

/// What an element is, with the words the standard has for its kind.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Wall,
    Slab(&'static str),
    Covering(&'static str),
    Column,
    Stair(&'static str),
    Railing,
    Roof(&'static str),
    CurtainWall,
    /// How it opens, and its width and height.
    Door(&'static str, [f64; 2]),
    /// How it is parted, and its width and height.
    Window(&'static str, [f64; 2]),
    /// A room's inside.
    Space,
    /// What it is not known to be.
    Other,
}

/// A hole through an element, box-shaped, and what is set in it.
#[derive(Clone, Debug)]
pub struct Hole {
    /// What tells it from all others in the file.
    pub key: String,
    /// Where its foot's middle is, in the world.
    pub place: DAffine3,
    /// Along X, across, and up.
    pub size: DVec3,
    /// The door or window in it, by its place in [`Model::elements`].
    pub filled: Option<usize>,
}

/// A wall, a door, a room.
#[derive(Clone, Debug)]
pub struct Element {
    pub kind: Kind,
    /// What tells it from all others in the file; the same whenever the file
    /// is written, so that who has the last one sees what changed.
    pub key: String,
    pub name: String,
    /// What others of its type are too: `D1`, `Cavity wall, brick outside`.
    pub type_name: String,
    /// What the type is, in words.
    pub about: String,
    pub storey: usize,
    /// Where it stands in the world, turned but not stretched.
    pub place: DAffine3,
    /// Along the middle of a wall, in its own space.
    pub axis: Vec<Corner>,
    pub body: Vec<Body>,
    pub made: Made,
    pub holes: Vec<Hole>,
    pub properties: Vec<Set<Value>>,
    pub amounts: Option<Set<Amount>>,
}

impl Element {
    pub fn new(kind: Kind, key: String, name: String) -> Element {
        Element {
            kind,
            key,
            name,
            type_name: String::new(),
            about: String::new(),
            storey: 0,
            place: DAffine3::IDENTITY,
            axis: Vec::new(),
            body: Vec::new(),
            made: Made::Unknown,
            holes: Vec::new(),
            properties: Vec::new(),
            amounts: None,
        }
    }
}

/// A building with everything in it.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub name: String,
    /// What the identities are made from, with each element's key: the
    /// document's name.
    pub seed: String,
    /// Written in millimetres, or in metres.
    pub millimetres: bool,
    /// At least one.
    pub storeys: Vec<Storey>,
    pub grid: Vec<GridLine>,
    /// How far the lines of the grid go.
    pub reach: [DVec2; 2],
    pub materials: Vec<Material>,
    pub elements: Vec<Element>,
}

/// An identity as IFC writes one: 128 bits in 22 letters, always the same
/// from the same words.
fn identity(seed: &str, key: &str) -> String {
    // FNV-1a, 128 bits wide.
    let mut hash: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    let bytes = seed.bytes().chain([0]).chain(key.bytes());
    for b in bytes {
        hash = (hash ^ u128::from(b)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
    }
    // Marked as an identity made from a name.
    hash = hash & !(0xf << 76) | (0x8 << 76);
    hash = hash & !(0x3 << 62) | (0x2 << 62);
    const LETTERS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";
    (0..22)
        .rev()
        .map(|i| char::from(LETTERS[(hash >> (i * 6) & 63) as usize]))
        .collect()
}

/// `values`, by the word before each.
fn refs(ids: &[u32]) -> String {
    list(ids)
}

/// A name in quotes, or `$` for none.
fn quoted(s: &str) -> String {
    match s.trim() {
        "" => "$".into(),
        s => format!("'{}'", escape(s)),
    }
}

/// The turn and place of a transform, without its stretch: what an IFC
/// placement can say. A mirrored one keeps its Z and its X.
pub fn rigid(t: &DAffine3) -> DAffine3 {
    let z = t.matrix3.z_axis.normalize_or_zero();
    let x = t.matrix3.x_axis;
    let x = (x - z * x.dot(z)).normalize_or_zero();
    let turn = if z == DVec3::ZERO || x == DVec3::ZERO {
        DMat3::IDENTITY
    } else {
        DMat3::from_cols(x, z.cross(x), z)
    };
    DAffine3::from_mat3_translation(turn, t.translation)
}

struct File<'a> {
    w: Writer,
    m: &'a Model,
    /// A metre in the file's unit, and the places a length has.
    one: f64,
    places: usize,
    body: u32,
    axis: u32,
    /// The styles and the materials put down, by [`Model::materials`].
    styles: Vec<Option<u32>>,
    materials: Vec<Option<u32>>,
    /// The layer sets, by what they are.
    layers: HashMap<String, u32>,
    kilogram_metre: u32,
}

impl File<'_> {
    fn id(&self, key: &str) -> String {
        format!("'{}'", identity(&self.m.seed, key))
    }

    fn long(&self, metres: f64) -> String {
        real(metres * self.one, self.places)
    }

    fn point2(&mut self, p: DVec2) -> u32 {
        let (x, y) = (self.long(p.x), self.long(p.y));
        self.w.add(&format!("IFCCARTESIANPOINT(({x},{y}))"))
    }

    fn point3(&mut self, p: DVec3) -> u32 {
        let [x, y, z] = p.to_array().map(|v| self.long(v));
        self.w.add(&format!("IFCCARTESIANPOINT(({x},{y},{z}))"))
    }

    fn direction(&mut self, d: DVec3) -> u32 {
        let [x, y, z] = d.to_array().map(|v| real(v, 9));
        self.w.add(&format!("IFCDIRECTION(({x},{y},{z}))"))
    }

    /// Where something stands, by the place of what it stands in.
    fn placement(&mut self, within: Option<u32>, place: &DAffine3) -> u32 {
        let at = self.point3(place.translation);
        let (x, z) = (place.matrix3.x_axis, place.matrix3.z_axis);
        let turned = x.distance(DVec3::X) > 1e-9 || z.distance(DVec3::Z) > 1e-9;
        let axes = if turned {
            let (z, x) = (self.direction(z), self.direction(x));
            format!("#{z},#{x}")
        } else {
            "$,$".into()
        };
        let axes = self.w.add(&format!("IFCAXIS2PLACEMENT3D(#{at},{axes})"));
        let within = within.map_or("$".into(), |w| format!("#{w}"));
        self.w.add(&format!("IFCLOCALPLACEMENT({within},#{axes})"))
    }

    /// An outline as a curve; one that is closed comes back to its start.
    fn curve(&mut self, corners: &[Corner], closed: bool) -> u32 {
        let n = corners.len();
        let runs = if closed { n } else { n.saturating_sub(1) };
        if corners[..runs].iter().all(|c| c.via.is_none()) {
            let mut points: Vec<u32> = corners.iter().map(|c| self.point2(c.at)).collect();
            if closed {
                points.push(points[0]);
            }
            return self.w.add(&format!("IFCPOLYLINE({})", refs(&points)));
        }
        let mut points: Vec<DVec2> = Vec::new();
        let mut segments: Vec<String> = Vec::new();
        for (i, corner) in corners[..runs].iter().enumerate() {
            points.push(corner.at);
            let from = points.len();
            // The last way of a closed one ends at the first point again, by
            // its number.
            let last = closed && i + 1 == runs;
            segments.push(match corner.via {
                Some(via) => {
                    points.push(via);
                    let to = if last { 1 } else { from + 2 };
                    format!("IFCARCINDEX(({from},{},{to}))", from + 1)
                }
                None => {
                    let to = if last { 1 } else { from + 1 };
                    format!("IFCLINEINDEX(({from},{to}))")
                }
            });
        }
        if !closed {
            points.push(corners[n - 1].at);
        }
        let points: Vec<String> = points
            .iter()
            .map(|p| format!("({},{})", self.long(p.x), self.long(p.y)))
            .collect();
        let points = self
            .w
            .add(&format!("IFCCARTESIANPOINTLIST2D(({}))", points.join(",")));
        self.w.add(&format!(
            "IFCINDEXEDPOLYCURVE(#{points},({}),.F.)",
            segments.join(",")
        ))
    }

    /// Goes straight up from its foot.
    fn extruded(&mut self, profile: u32, height: f64) -> u32 {
        let up = self.direction(DVec3::Z);
        let height = self.long(height);
        self.w.add(&format!(
            "IFCEXTRUDEDAREASOLID(#{profile},$,#{up},{height})"
        ))
    }

    /// How a material looks, put down when it is first asked for.
    fn style(&mut self, material: usize) -> Option<u32> {
        let m = self.m.materials.get(material)?;
        if let Some(id) = self.styles[material] {
            return Some(id);
        }
        let [r, g, b] = m.colour.map(|v| real(f64::from(v.clamp(0.0, 1.0)), 4));
        let colour = self.w.add(&format!("IFCCOLOURRGB($,{r},{g},{b})"));
        let clear = real(f64::from(m.clear.clamp(0.0, 1.0)), 3);
        let shading = self.w.add(&format!(
            "IFCSURFACESTYLERENDERING(#{colour},{clear},$,$,$,$,$,$,.NOTDEFINED.)"
        ));
        let name = quoted(&m.name);
        let id = self
            .w
            .add(&format!("IFCSURFACESTYLE({name},.BOTH.,(#{shading}))"));
        self.styles[material] = Some(id);
        Some(id)
    }

    fn material(&mut self, material: usize) -> Option<u32> {
        let m = self.m.materials.get(material)?;
        if let Some(id) = self.materials[material] {
            return Some(id);
        }
        let name = escape(m.name.trim());
        let id = self.w.add(&format!("IFCMATERIAL('{name}',$,$)"));
        if let Some(density) = m.density.filter(|d| d.is_finite() && *d > 0.0) {
            let unit = self.kilogram_metre;
            let value = self.w.add(&format!(
                "IFCPROPERTYSINGLEVALUE('MassDensity',$,IFCMASSDENSITYMEASURE({}),#{unit})",
                real(density, 3)
            ));
            self.w.add(&format!(
                "IFCMATERIALPROPERTIES('Pset_MaterialCommon',$,(#{value}),#{id})"
            ));
        }
        self.materials[material] = Some(id);
        Some(id)
    }

    fn styled(&mut self, item: u32, material: Option<usize>) {
        if let Some(style) = material.and_then(|m| self.style(m)) {
            self.w.add(&format!("IFCSTYLEDITEM(#{item},(#{style}),$)"));
        }
    }

    /// The parts of a mesh that are each of one material, as triangles.
    fn faces(
        &mut self,
        mesh: &MeshData,
        place: &DAffine3,
        of: &[Option<usize>],
        only: &[u32],
    ) -> Vec<u32> {
        let flip = place.matrix3.determinant() < 0.0;
        let mut parts: Vec<(Option<usize>, Vec<[u32; 3]>)> = Vec::new();
        let slots = mesh
            .attributes()
            .get_i32(kreate_mesh::attribute::names::MATERIAL_INDEX);
        let positions = mesh.positions();
        let mut points: Vec<Vec3> = Vec::new();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        let every: Vec<u32> = match only {
            [] => (0..mesh.num_faces()).collect(),
            some => some.to_vec(),
        };
        for f in every {
            let ring = mesh.face_verts(f);
            points.clear();
            points.extend(ring.iter().map(|v| positions[*v as usize]));
            triangles.clear();
            kreate_mesh::tessellate::triangulate_polygon(&points, &mut triangles);
            let slot = slots.and_then(|s| s.get(f as usize)).map_or(0, |s| *s);
            let material = of.get(slot.max(0) as usize).copied().flatten();
            let part = match parts.iter().position(|(m, _)| *m == material) {
                Some(i) => i,
                None => {
                    parts.push((material, Vec::new()));
                    parts.len() - 1
                }
            };
            parts[part].1.extend(triangles.iter().map(|t| {
                let [a, b, c] = t.map(|i| ring[i as usize]);
                if flip {
                    [a, c, b]
                } else {
                    [a, b, c]
                }
            }));
        }
        let whole = parts.len() == 1 && only.is_empty();
        let closed = whole && kreate_mesh::measure::is_closed(mesh);
        let mut out = Vec::new();
        for (material, triangles) in parts {
            if triangles.is_empty() {
                continue;
            }
            // Its own points, numbered from one.
            let mut number = vec![0u32; positions.len()];
            let mut coordinates = String::new();
            let mut last = 0;
            for v in triangles.iter().flatten() {
                let at = &mut number[*v as usize];
                if *at > 0 {
                    continue;
                }
                last += 1;
                *at = last;
                let p = place.transform_point3(positions[*v as usize].as_dvec3());
                let [x, y, z] = p.to_array().map(|v| self.long(v));
                let comma = if last > 1 { "," } else { "" };
                let _ = write!(coordinates, "{comma}({x},{y},{z})");
            }
            let points = self
                .w
                .add(&format!("IFCCARTESIANPOINTLIST3D(({coordinates}))"));
            let mut index = String::new();
            for (i, t) in triangles.iter().enumerate() {
                let [a, b, c] = t.map(|v| number[v as usize]);
                let comma = if i > 0 { "," } else { "" };
                let _ = write!(index, "{comma}({a},{b},{c})");
            }
            let closed = if closed { ".T." } else { ".F." };
            let set = self.w.add(&format!(
                "IFCTRIANGULATEDFACESET(#{points},$,{closed},({index}),$)"
            ));
            self.styled(set, material);
            out.push(set);
        }
        out
    }

    /// An element's shape, `None` when there is nothing of it.
    fn shape(&mut self, e: &Element) -> Option<u32> {
        let mut shapes = Vec::new();
        if e.axis.len() > 1 {
            let curve = self.curve(&e.axis, false);
            let context = self.axis;
            shapes.push(self.w.add(&format!(
                "IFCSHAPEREPRESENTATION(#{context},'Axis','Curve2D',(#{curve}))"
            )));
        }
        let mut items = Vec::new();
        let mut meshes = false;
        for b in &e.body {
            match b {
                Body::Prism {
                    outline,
                    holes,
                    height,
                    material,
                } => {
                    if outline.len() < 3 {
                        continue;
                    }
                    let outer = self.curve(&turning(outline, true), true);
                    let holes: Vec<u32> = holes
                        .iter()
                        .filter(|h| h.len() > 2)
                        .map(|h| self.curve(&turning(h, false), true))
                        .collect();
                    let profile = if holes.is_empty() {
                        format!("IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#{outer})")
                    } else {
                        let holes = refs(&holes);
                        format!("IFCARBITRARYPROFILEDEFWITHVOIDS(.AREA.,$,#{outer},{holes})")
                    };
                    let profile = self.w.add(&profile);
                    let solid = self.extruded(profile, *height);
                    self.styled(solid, *material);
                    items.push(solid);
                }
                Body::Round {
                    radius,
                    height,
                    material,
                } => {
                    let radius = self.long(*radius);
                    let profile = self
                        .w
                        .add(&format!("IFCCIRCLEPROFILEDEF(.AREA.,$,$,{radius})"));
                    let solid = self.extruded(profile, *height);
                    self.styled(solid, *material);
                    items.push(solid);
                }
                Body::Faces {
                    mesh,
                    place,
                    materials,
                    only,
                } => {
                    meshes = true;
                    items.extend(self.faces(mesh, place, materials, only));
                }
            }
        }
        if !items.is_empty() {
            let kind = if meshes { "Tessellation" } else { "SweptSolid" };
            let (context, items) = (self.body, refs(&items));
            shapes.push(self.w.add(&format!(
                "IFCSHAPEREPRESENTATION(#{context},'Body','{kind}',{items})"
            )));
        }
        if shapes.is_empty() {
            return None;
        }
        let shapes = refs(&shapes);
        Some(
            self.w
                .add(&format!("IFCPRODUCTDEFINITIONSHAPE($,$,{shapes})")),
        )
    }

    /// The set of layers a wall has, put down when it is first asked for.
    fn layer_set(&mut self, name: &str, layers: &[(usize, f64, bool)]) -> u32 {
        let key = format!("{name} {layers:?}");
        if let Some(id) = self.layers.get(&key) {
            return *id;
        }
        let ids: Vec<u32> = layers
            .iter()
            .map(|(material, thick, air)| {
                let of = self.m.materials.get(*material);
                let name = of.map_or("$".into(), |m| quoted(&m.name));
                let of = self.material(*material);
                let of = of.map_or("$".into(), |m| format!("#{m}"));
                let thick = self.long(*thick);
                let air = if *air { ".T." } else { ".F." };
                self.w.add(&format!(
                    "IFCMATERIALLAYER({of},{thick},{air},{name},$,$,$)"
                ))
            })
            .collect();
        let id = self.w.add(&format!(
            "IFCMATERIALLAYERSET({},{},$)",
            refs(&ids),
            quoted(name)
        ));
        self.layers.insert(key, id);
        id
    }

    fn of_material(&mut self, key: &str, things: &[u32], material: u32) {
        let id = self.id(key);
        let things = refs(things);
        self.w.add(&format!(
            "IFCRELASSOCIATESMATERIAL({id},$,$,$,{things},#{material})"
        ));
    }

    /// What an element is made of, said of it.
    fn made(&mut self, e: &Element, product: u32) {
        let material = match &e.made {
            Made::Unknown => None,
            Made::Of(of) if of.len() < 2 => of.first().and_then(|m| self.material(*m)),
            Made::Of(of) => {
                let parts: Vec<u32> = of
                    .iter()
                    .filter_map(|m| {
                        let name = quoted(&self.m.materials.get(*m)?.name);
                        let of = self.material(*m)?;
                        let part = format!("IFCMATERIALCONSTITUENT({name},$,#{of},$,$)");
                        Some(self.w.add(&part))
                    })
                    .collect();
                let parts = refs(&parts);
                Some(
                    self.w
                        .add(&format!("IFCMATERIALCONSTITUENTSET($,$,{parts})")),
                )
            }
            Made::Layers {
                name,
                layers,
                turned,
            } => {
                let set = self.layer_set(name, layers);
                let half = layers.iter().map(|l| l.1).sum::<f64>() * 0.5;
                let (sense, from) = if *turned {
                    (".NEGATIVE.", half)
                } else {
                    (".POSITIVE.", -half)
                };
                let from = self.long(from);
                Some(self.w.add(&format!(
                    "IFCMATERIALLAYERSETUSAGE(#{set},.AXIS2.,{sense},{from},$)"
                )))
            }
        };
        if let Some(material) = material {
            self.of_material(&format!("{} material", e.key), &[product], material);
        }
    }

    /// What there is to know of an element, and how much there is of it.
    fn told(&mut self, e: &Element, product: u32) {
        let mut sets = Vec::new();
        for (set, values) in &e.properties {
            let values: Vec<u32> = values
                .iter()
                .map(|(name, value)| {
                    let value = match value {
                        Value::Name(v) => format!("IFCIDENTIFIER('{}')", escape(v)),
                        Value::Text(v) => format!("IFCLABEL('{}')", escape(v)),
                        Value::Length(v) => {
                            format!("IFCPOSITIVELENGTHMEASURE({})", self.long(*v))
                        }
                        Value::Count(v) => format!("IFCCOUNTMEASURE({v})"),
                    };
                    self.w
                        .add(&format!("IFCPROPERTYSINGLEVALUE('{name}',$,{value},$)"))
                })
                .collect();
            if values.is_empty() {
                continue;
            }
            let (id, values) = (self.id(&format!("{} {set}", e.key)), refs(&values));
            sets.push((
                *set,
                self.w
                    .add(&format!("IFCPROPERTYSET({id},$,'{set}',$,{values})")),
            ));
        }
        if let Some((set, amounts)) = &e.amounts {
            let amounts: Vec<u32> = amounts
                .iter()
                .map(|(name, amount)| {
                    let (kind, value) = match amount {
                        Amount::Length(v) => ("LENGTH", self.long(*v)),
                        Amount::Area(v) => ("AREA", real(*v, 6)),
                        Amount::Volume(v) => ("VOLUME", real(*v, 6)),
                        Amount::Weight(v) => ("WEIGHT", real(*v, 3)),
                    };
                    self.w
                        .add(&format!("IFCQUANTITY{kind}('{name}',$,$,{value},$)"))
                })
                .collect();
            if !amounts.is_empty() {
                let (id, amounts) = (self.id(&format!("{} {set}", e.key)), refs(&amounts));
                sets.push((
                    *set,
                    self.w
                        .add(&format!("IFCELEMENTQUANTITY({id},$,'{set}',$,$,{amounts})")),
                ));
            }
        }
        for (set, what) in sets {
            let id = self.id(&format!("{} has {set}", e.key));
            self.w.add(&format!(
                "IFCRELDEFINESBYPROPERTIES({id},$,$,$,(#{product}),#{what})"
            ));
        }
    }

    /// Puts an element down, standing in `within` at `place`.
    fn element(&mut self, e: &Element, within: u32, place: &DAffine3) -> (u32, u32) {
        let at = self.placement(Some(within), place);
        let shape = self.shape(e).map_or("$".into(), |s| format!("#{s}"));
        let (id, name) = (self.id(&e.key), quoted(&e.name));
        let sort = quoted(&e.type_name);
        let start = format!("{id},$,{name},$,{sort},#{at},{shape}");
        let tag = quoted(&e.key);
        let of = |name: &str, kind: &str| format!("{name}({start},{tag},.{kind}.)");
        let line = match &e.kind {
            Kind::Wall => of("IFCWALL", "NOTDEFINED"),
            Kind::Slab(kind) => of("IFCSLAB", kind),
            Kind::Covering(kind) => of("IFCCOVERING", kind),
            Kind::Column => of("IFCCOLUMN", "COLUMN"),
            Kind::Stair(kind) => of("IFCSTAIR", kind),
            Kind::Railing => of("IFCRAILING", "NOTDEFINED"),
            Kind::Roof(kind) => of("IFCROOF", kind),
            Kind::CurtainWall => of("IFCCURTAINWALL", "NOTDEFINED"),
            Kind::Other => of("IFCBUILDINGELEMENTPROXY", "NOTDEFINED"),
            Kind::Door(goes, [w, h]) => {
                let (w, h) = (self.long(*w), self.long(*h));
                format!("IFCDOOR({start},{tag},{h},{w},.DOOR.,.{goes}.,$)")
            }
            Kind::Window(parts, [w, h]) => {
                let (w, h) = (self.long(*w), self.long(*h));
                format!("IFCWINDOW({start},{tag},{h},{w},.WINDOW.,.{parts}.,$)")
            }
            Kind::Space => format!("IFCSPACE({start},{name},.ELEMENT.,.SPACE.,$)"),
        };
        let product = self.w.add(&line);
        self.made(e, product);
        self.told(e, product);
        (product, at)
    }

    /// The types there are, each with the elements that are of it.
    fn types(&mut self, products: &[u32]) {
        let mut types: Vec<(&Element, String, Vec<u32>)> = Vec::new();
        for (e, product) in self.m.elements.iter().zip(products) {
            if e.type_name.trim().is_empty() {
                continue;
            }
            let what = match &e.kind {
                Kind::Wall => "IFCWALLTYPE .NOTDEFINED.".to_string(),
                Kind::Slab(kind) => format!("IFCSLABTYPE .{kind}."),
                Kind::Column => "IFCCOLUMNTYPE .COLUMN.".to_string(),
                Kind::Door(goes, _) => format!("IFCDOORTYPE .DOOR.,.{goes}.,$,$"),
                Kind::Window(parts, _) => format!("IFCWINDOWTYPE .WINDOW.,.{parts}.,$,$"),
                _ => continue,
            };
            let old = types
                .iter_mut()
                .find(|(o, w, _)| *w == what && o.type_name == e.type_name);
            match old {
                Some((.., of)) => of.push(*product),
                None => types.push((e, what, vec![*product])),
            }
        }
        for (e, what, of) in types {
            let key = format!("type {what} {}", e.type_name);
            let (entity, rest) = what.split_once(' ').unwrap_or_default();
            let (id, name, about) = (self.id(&key), quoted(&e.type_name), quoted(&e.about));
            let sort = self
                .w
                .add(&format!("{entity}({id},$,{name},{about},$,$,$,$,$,{rest})"));
            if let Made::Layers { name, layers, .. } = &e.made {
                let set = self.layer_set(name, layers);
                self.of_material(&format!("{key} material"), &[sort], set);
            }
            let (id, of) = (self.id(&format!("{key} of")), refs(&of));
            self.w
                .add(&format!("IFCRELDEFINESBYTYPE({id},$,$,$,{of},#{sort})"));
        }
    }

    /// The lines of the grid, seen from above.
    fn grid(&mut self, within: u32) -> Option<u32> {
        let m = self.m;
        let [lo, hi] = m.reach;
        let mut sides: [Vec<u32>; 2] = [Vec::new(), Vec::new()];
        let mut lines = Vec::new();
        for l in &m.grid {
            let ends = match l.axis {
                0 => [DVec2::new(l.at, lo.y), DVec2::new(l.at, hi.y)],
                _ => [DVec2::new(lo.x, l.at), DVec2::new(hi.x, l.at)],
            };
            let ends = ends.map(|p| self.point2(p));
            let line = self.w.add(&format!("IFCPOLYLINE({})", refs(&ends)));
            lines.push(line);
            let name = quoted(&l.name);
            let axis = self.w.add(&format!("IFCGRIDAXIS({name},#{line},.T.)"));
            sides[(l.axis != 0) as usize].push(axis);
        }
        // One that goes only one way is no grid.
        if sides.iter().any(Vec::is_empty) {
            return None;
        }
        let at = self.placement(Some(within), &DAffine3::IDENTITY);
        let (context, lines) = (self.axis, refs(&lines));
        let set = self.w.add(&format!("IFCGEOMETRICCURVESET({lines})"));
        let shape = self.w.add(&format!(
            "IFCSHAPEREPRESENTATION(#{context},'FootPrint','GeometricCurveSet',(#{set}))"
        ));
        let shape = self
            .w
            .add(&format!("IFCPRODUCTDEFINITIONSHAPE($,$,(#{shape}))"));
        let id = self.id("grid");
        let [u, v] = sides.map(|s| refs(&s));
        Some(self.w.add(&format!(
            "IFCGRID({id},$,'Grid',$,$,#{at},#{shape},{u},{v},$,.RECTANGULAR.)"
        )))
    }

    fn holds(&mut self, key: &str, whole: u32, parts: &[u32]) {
        if !parts.is_empty() {
            let (id, parts) = (self.id(key), refs(parts));
            self.w
                .add(&format!("IFCRELAGGREGATES({id},$,$,$,#{whole},{parts})"));
        }
    }
}

/// An outline that goes round anticlockwise, or the other way.
fn turning(outline: &[Corner], left: bool) -> Vec<Corner> {
    let n = outline.len();
    let area: f64 = (0..n)
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % n]);
            match a.via {
                Some(via) => a.at.perp_dot(via) + via.perp_dot(b.at),
                None => a.at.perp_dot(b.at),
            }
        })
        .sum();
    if (area > 0.0) == left {
        return outline.to_vec();
    }
    // The way to the next is now the way from the one before.
    (0..n)
        .rev()
        .map(|i| Corner {
            at: outline[i].at,
            via: outline[(i + n - 1) % n].via,
        })
        .collect()
}

/// The whole file. `when` is when it was made, `2026-05-01T12:00:00`, and may
/// be empty.
pub fn write(m: &Model, file_name: &str, when: &str) -> String {
    let mut f = File {
        w: Writer::default(),
        m,
        one: if m.millimetres { 1e3 } else { 1.0 },
        places: if m.millimetres { 3 } else { 6 },
        body: 0,
        axis: 0,
        styles: vec![None; m.materials.len()],
        materials: vec![None; m.materials.len()],
        layers: HashMap::new(),
        kilogram_metre: 0,
    };
    let length = if m.millimetres { ".MILLI." } else { "$" };
    let length =
        f.w.add(&format!("IFCSIUNIT(*,.LENGTHUNIT.,{length},.METRE.)"));
    let units = [
        length,
        f.w.add("IFCSIUNIT(*,.AREAUNIT.,$,.SQUARE_METRE.)"),
        f.w.add("IFCSIUNIT(*,.VOLUMEUNIT.,$,.CUBIC_METRE.)"),
        f.w.add("IFCSIUNIT(*,.PLANEANGLEUNIT.,$,.RADIAN.)"),
        f.w.add("IFCSIUNIT(*,.MASSUNIT.,.KILO.,.GRAM.)"),
    ];
    let metre = f.w.add("IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.)");
    let parts = [
        f.w.add(&format!("IFCDERIVEDUNITELEMENT(#{},1)", units[4])),
        f.w.add(&format!("IFCDERIVEDUNITELEMENT(#{metre},-3)")),
    ];
    f.kilogram_metre = f.w.add(&format!(
        "IFCDERIVEDUNIT({},.MASSDENSITYUNIT.,$)",
        refs(&parts)
    ));
    let units = f.w.add(&format!("IFCUNITASSIGNMENT({})", refs(&units)));
    let zero = f.point3(DVec3::ZERO);
    let world = f.w.add(&format!("IFCAXIS2PLACEMENT3D(#{zero},$,$)"));
    let near = if m.millimetres { "1.E-2" } else { "1.E-5" };
    let context = f.w.add(&format!(
        "IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,{near},#{world},$)"
    ));
    let mut sub = |name: &str, view: &str| {
        f.w.add(&format!(
            "IFCGEOMETRICREPRESENTATIONSUBCONTEXT('{name}','Model',*,*,*,*,#{context},$,.{view}.,$)"
        ))
    };
    let (body, axis) = (sub("Body", "MODEL_VIEW"), sub("Axis", "GRAPH_VIEW"));
    (f.body, f.axis) = (body, axis);

    let name = match m.name.trim() {
        // i18n-exempt: what the file is of, for other software
        "" => "Building",
        name => name,
    };
    let name = quoted(name);
    let id = f.id("project");
    let project = f.w.add(&format!(
        "IFCPROJECT({id},$,{name},$,$,$,$,(#{context}),#{units})"
    ));
    let at = f.placement(None, &DAffine3::IDENTITY);
    let id = f.id("site");
    let site = f.w.add(&format!(
        "IFCSITE({id},$,'Site',$,$,#{at},$,$,.ELEMENT.,$,$,$,$,$)"
    ));
    let at = f.placement(Some(at), &DAffine3::IDENTITY);
    let id = f.id("building");
    let building = f.w.add(&format!(
        "IFCBUILDING({id},$,{name},$,$,#{at},$,$,.ELEMENT.,$,$,$)"
    ));
    f.holds("project of", project, &[site]);
    f.holds("site of", site, &[building]);
    let grid = f.grid(at);

    let mut storeys: Vec<(u32, u32)> = Vec::new();
    for (i, s) in m.storeys.iter().enumerate() {
        let place = DAffine3::from_translation(DVec3::Z * s.level);
        let at = f.placement(Some(at), &place);
        let (id, name) = (f.id(&format!("storey {i}")), quoted(&s.name));
        let level = f.long(s.level);
        storeys.push((
            f.w.add(&format!(
                "IFCBUILDINGSTOREY({id},$,{name},$,$,#{at},$,{name},.ELEMENT.,{level})"
            )),
            at,
        ));
    }
    let all: Vec<u32> = storeys.iter().map(|s| s.0).collect();
    f.holds("building of", building, &all);

    // What is set in a hole stands where that hole is, so it comes after.
    let mut products = vec![0u32; m.elements.len()];
    let mut holes: HashMap<usize, (u32, u32, DAffine3)> = HashMap::new();
    let filling: Vec<usize> = m
        .elements
        .iter()
        .flat_map(|e| e.holes.iter().filter_map(|h| h.filled))
        .collect();
    let (after, before): (Vec<usize>, Vec<usize>) =
        (0..m.elements.len()).partition(|i| filling.contains(i));
    for i in before.into_iter().chain(after) {
        let e = &m.elements[i];
        let storey = e.storey.min(m.storeys.len().saturating_sub(1));
        let Some((_, stands)) = storeys.get(storey).copied() else {
            break;
        };
        let floor = DAffine3::from_translation(DVec3::Z * m.storeys[storey].level);
        let hole = holes.get(&i).copied();
        let (within, from) = hole.map_or((stands, floor), |(_, at, place)| (at, place));
        let (product, at) = f.element(e, within, &(from.inverse() * e.place));
        products[i] = product;
        if let Some((hole, ..)) = hole {
            let id = f.id(&format!("{} fills", e.key));
            f.w.add(&format!(
                "IFCRELFILLSELEMENT({id},$,$,$,#{hole},#{product})"
            ));
        }
        for h in &e.holes {
            let half = h.size.truncate() * 0.5;
            let corners = [
                DVec2::new(-half.x, -half.y),
                DVec2::new(half.x, -half.y),
                half,
                DVec2::new(-half.x, half.y),
            ];
            let mut opening = Element::new(Kind::Other, h.key.clone(), String::new());
            opening.body.push(Body::Prism {
                outline: corners.map(Corner::from).to_vec(),
                holes: Vec::new(),
                height: h.size.z,
                material: None,
            });
            let place = f.placement(Some(at), &(e.place.inverse() * h.place));
            let shape = f.shape(&opening).unwrap_or_default();
            let (id, tag) = (f.id(&h.key), quoted(&h.key));
            let hole = f.w.add(&format!(
                "IFCOPENINGELEMENT({id},$,'Opening',$,$,#{place},#{shape},{tag},.OPENING.)"
            ));
            let id = f.id(&format!("{} voids", h.key));
            f.w.add(&format!(
                "IFCRELVOIDSELEMENT({id},$,$,$,#{product},#{hole})"
            ));
            if let Some(filled) = h.filled {
                holes.insert(filled, (hole, place, h.place));
            }
        }
    }
    for (i, (storey, _)) in storeys.iter().enumerate() {
        let of = |space: bool| -> Vec<u32> {
            m.elements
                .iter()
                .zip(&products)
                .filter(|(e, _)| e.storey.min(m.storeys.len() - 1) == i)
                .filter(|(e, _)| (e.kind == Kind::Space) == space)
                .map(|(_, p)| *p)
                .collect()
        };
        f.holds(&format!("storey {i} of"), *storey, &of(true));
        let there = of(false);
        if !there.is_empty() {
            let (id, there) = (f.id(&format!("storey {i} holds")), refs(&there));
            f.w.add(&format!(
                "IFCRELCONTAINEDINSPATIALSTRUCTURE({id},$,$,$,{there},#{storey})"
            ));
        }
    }
    if let Some(grid) = grid {
        let id = f.id("building holds");
        f.w.add(&format!(
            "IFCRELCONTAINEDINSPATIALSTRUCTURE({id},$,$,$,(#{grid}),#{building})"
        ));
    }
    f.types(&products);
    format!(
        "ISO-10303-21;\nHEADER;\n\
         FILE_DESCRIPTION(('ViewDefinition [DesignTransferView_V1.0]'),'2;1');\n\
         FILE_NAME('{}','{}',(''),(''),'Kreate','Kreate','');\n\
         FILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
        escape(file_name),
        escape(when),
        f.w.text
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_is_the_same_each_time_and_no_other() {
        let a = identity("House", "wall 1");
        assert_eq!(a, identity("House", "wall 1"));
        assert_ne!(a, identity("House", "wall 2"));
        assert_ne!(a, identity("Hous", "ewall 1"));
        assert_eq!(a.len(), 22);
        // 128 bits: the first letter has two of them.
        assert!(matches!(a.as_bytes()[0], b'0'..=b'3'), "{a}");
    }

    #[test]
    fn an_outline_turned_round_keeps_its_arcs() {
        let c = |x: f64, y: f64, via: Option<(f64, f64)>| Corner {
            at: DVec2::new(x, y),
            via: via.map(|(x, y)| DVec2::new(x, y)),
        };
        let one = [
            c(0.0, 0.0, Some((1.0, -0.5))),
            c(2.0, 0.0, None),
            c(2.0, 1.0, None),
        ];
        assert_eq!(turning(&one, true), one);
        let back = turning(&one, false);
        assert_eq!(back[0], c(2.0, 1.0, None));
        assert_eq!(back[1], c(2.0, 0.0, Some((1.0, -0.5))));
        assert_eq!(turning(&back, true).len(), 3);
    }

    #[test]
    fn a_mirrored_place_stands_the_right_way_round() {
        let t = DAffine3::from_scale(DVec3::new(-1.0, 1.0, 2.0));
        let r = rigid(&t);
        assert!((r.matrix3.determinant() - 1.0).abs() < 1e-12);
        assert_eq!(r.matrix3.z_axis, DVec3::Z);
    }
}
