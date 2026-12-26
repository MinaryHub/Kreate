//! One part of a STEP file, as a STEP file of its own, and out of it again.
//!
//! A part is cut into triangles to be shown and worked on, and triangles do
//! not say that a hole was a cylinder. So what the file said of the part
//! stays beside its mesh ([`kreate_mesh::CadSource`]), to be what is written
//! when the part goes into a STEP file again: see `crate::step_scene`.
//!
//! It is the smallest file a CAD kernel reads as that part: the statements
//! its solids are made of, word for word, and round them the units they are
//! in and a product to hang them on. Nothing of the file's other parts is in
//! it, nor who made the file or when.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::sync::Arc;

use glam::DAffine3;

use super::{arg, num, rep_items, Entity, Model, Value, GEOMETRY};
use crate::scene_file::ReadProgress;
use crate::step::{self, list, triple, Writer};

/// The longest file of one part that is kept, in bytes. A document says of
/// itself what is in it, and one that says a gigabyte of spaces is not to
/// take a gigabyte.
const LONGEST: usize = 256 << 20;

/// What the numbers in a file mean.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Measures {
    /// Metres per unit of length.
    pub length: f64,
    /// Radians per unit of angle.
    pub angle: f64,
    /// How far apart two points may be that are meant to be one, in metres,
    /// where the file says.
    pub uncertainty: Option<f64>,
}

/// The shapes of a part and every statement they are made of, to go into a
/// file with others.
#[derive(Debug)]
pub(crate) struct Part {
    /// The statements, numbered from one, and how many there are.
    pub text: String,
    pub count: u32,
    /// The shapes among them: what each is, and its number.
    pub shapes: Vec<(&'static str, u32)>,
    /// The numbers of its faces, in the order [`Model::each_face`] has them.
    pub faces: Vec<u32>,
    pub measures: Measures,
}

/// The file of the part that `items` are, or `None` where it would say no
/// more than the part's `triangles` triangles do: flat faces that are
/// triangles already.
pub(super) fn write(
    model: &Model<'_>,
    items: &[Value],
    measures: &Measures,
    triangles: usize,
) -> Option<String> {
    let numbers = statements_of(model, items)?;
    let mut faces = 0usize;
    let mut curved = false;
    for id in numbers.keys() {
        let e = model.get(*id)?;
        faces += usize::from(is_face(e));
        curved |= is_curved(e);
    }
    if faces == 0 || !(curved || faces * 2 <= triangles) {
        return None;
    }
    let part = take(model, items, &numbers, measures, None)?;
    let mut w = Writer {
        last: part.count,
        text: part.text,
    };

    let origin = w.add("CARTESIAN_POINT('',(0.,0.,0.))");
    let mut shapes = vec![w.add(&format!("AXIS2_PLACEMENT_3D('',#{origin},$,$)"))];
    shapes.extend(part.shapes.iter().map(|(_, n)| *n));
    let context = measures.units(&mut w).context(&mut w);
    let representation = w.add(&format!(
        "SHAPE_REPRESENTATION('',{},#{context})",
        list(&shapes)
    ));

    // The product, which is what a reader goes by.
    let app = w.add("APPLICATION_CONTEXT('automotive design')");
    w.add(&format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
    ));
    let mechanical = w.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let product = w.add(&format!("PRODUCT('part','part','',(#{mechanical}))"));
    let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let design = w.add(&format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let definition = w.add(&format!(
        "PRODUCT_DEFINITION('design','',#{formation},#{design})"
    ));
    let shape = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    w.add(&format!(
        "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
    ));
    Some(step::file("", "", &w.text))
}

/// Takes the part out of a file that has only the one: of [`write`]'s, or of
/// a CAD kernel's. With `moved`, it is where that puts it, a turn and a shift
/// in metres.
///
/// `None` for a file that is damaged or has several parts put together, and
/// for a part that says where it is in a way that is not followed here, when
/// it is to be somewhere else.
pub(crate) fn open(text: &str, moved: Option<&DAffine3>) -> Option<Part> {
    let model = Model::parse(text, &ReadProgress::default()).ok()?;
    let mut items: Vec<Value> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut measures: Option<Measures> = None;
    for id in &model.ids {
        let e = model.get(*id)?;
        if e.is("MAPPED_ITEM") || e.is("REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION") {
            return None;
        }
        for item in rep_items(e).unwrap_or(&[]) {
            let shape = model.at(item).filter(|i| GEOMETRY.contains(&i.kind()));
            if shape.is_some() && item.id().is_some_and(|id| seen.insert(id)) {
                items.push(item.clone());
                measures.get_or_insert_with(|| model.measures(e, 1e-3, 1.0));
            }
        }
    }
    let numbers = statements_of(&model, &items)?;
    take(&model, &items, &numbers, &measures?, moved)
}

/// The shapes that `items` are, each statement of theirs with the number it
/// has in `numbers`.
fn take(
    model: &Model<'_>,
    items: &[Value],
    numbers: &BTreeMap<u32, u32>,
    measures: &Measures,
    moved: Option<&DAffine3>,
) -> Option<Part> {
    let mut w = Writer {
        last: numbers.len() as u32,
        text: String::new(),
    };
    let moved = moved.map(|by| {
        let shift = by.translation / measures.length;
        DAffine3::from_mat3_translation(by.matrix3, shift)
    });
    for id in numbers.keys() {
        let placed = match &moved {
            Some(by) => elsewhere(&mut w, model, *id, by, measures.places(), numbers)?,
            None => false,
        };
        if !placed {
            copy(&mut w.text, model.statement(*id)?, numbers)?;
            w.text.push('\n');
        }
    }
    let mut shapes = Vec::with_capacity(items.len());
    for item in items {
        let id = item.id()?;
        let n = *numbers.get(&id)?;
        let kind = model.get(id)?.kind();
        shapes.push(match kind {
            // A shell with nothing round it is a surface, said the way that
            // is read everywhere.
            "CLOSED_SHELL" | "OPEN_SHELL" => {
                let model = w.add(&format!("SHELL_BASED_SURFACE_MODEL('',(#{n}))"));
                ("SHELL_BASED_SURFACE_MODEL", model)
            }
            _ => (*GEOMETRY.iter().find(|k| **k == kind)?, n),
        });
    }
    let mut faces = Vec::new();
    model.each_face(items, &mut |id, _, _| faces.extend(numbers.get(&id)));
    Some(Part {
        text: w.text,
        count: w.last,
        shapes,
        faces,
        measures: measures.clone(),
    })
}

/// Every statement that `items` are made of, down to their points, and the
/// number each has among them: in the order they are in, counted from one.
/// `None` where the file names a statement it does not have.
fn statements_of(model: &Model<'_>, items: &[Value]) -> Option<BTreeMap<u32, u32>> {
    let mut seen: HashSet<u32> = HashSet::new();
    let mut open: Vec<u32> = Vec::new();
    fn names(v: &Value, seen: &mut HashSet<u32>, open: &mut Vec<u32>) {
        match v {
            Value::Ref(id) => {
                if seen.insert(*id) {
                    open.push(*id);
                }
            }
            Value::List(l) | Value::Typed(_, l) => l.iter().for_each(|v| names(v, seen, open)),
            _ => {}
        }
    }
    for item in items {
        names(item, &mut seen, &mut open);
    }
    while let Some(id) = open.pop() {
        for (_, args) in &model.get(id)?.parts {
            for v in args {
                names(v, &mut seen, &mut open);
            }
        }
    }
    let mut ids: Vec<u32> = seen.into_iter().collect();
    ids.sort_unstable();
    Some(ids.into_iter().zip(1..).collect())
}

fn is_face(e: &Entity) -> bool {
    matches!(e.kind(), "ADVANCED_FACE" | "FACE_SURFACE" | "FACE")
}

/// Whether it is a surface that triangles only come near to.
fn is_curved(e: &Entity) -> bool {
    e.parts.iter().any(|(kind, _)| {
        (kind.ends_with("_SURFACE") && kind != "FACE_SURFACE")
            || kind.starts_with("SURFACE_OF_")
            || kind.starts_with("B_SPLINE_SURFACE")
    })
}

/// Puts down a statement as it is in its file, but for the numbers of the
/// statements it names, which are those they have now, and for what is
/// between the words.
fn copy(out: &mut String, statement: &str, numbers: &BTreeMap<u32, u32>) -> Option<()> {
    let bytes = statement.as_bytes();
    let mut i = 0;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'\'' => {
                let start = i;
                loop {
                    i += 1 + bytes.get(i + 1..)?.iter().position(|c| *c == b'\'')?;
                    // One doubled is a quote in the string, not its end.
                    if bytes.get(i + 1) != Some(&b'\'') {
                        break;
                    }
                    i += 1;
                }
                i += 1;
                for c in statement[start..i].chars() {
                    if c.is_ascii() {
                        out.push(c);
                    } else {
                        out.push_str(&step::escape(c.encode_utf8(&mut [0; 4])));
                    }
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 4 + super::find(&bytes[i + 2..], b"*/")?;
            }
            b'#' => {
                let digits = bytes[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                let id: u32 = statement[i + 1..i + 1 + digits].parse().ok()?;
                let _ = write!(out, "#{}", numbers.get(&id)?);
                i += 1 + digits;
            }
            c => {
                if !c.is_ascii_whitespace() {
                    out.push(c as char);
                }
                i += 1;
            }
        }
    }
    Some(())
}

/// Puts down a statement that says where something is, for a part that has
/// been moved `by` so much, with lengths to so many `places`. Whether it was
/// one: any other is the same wherever the part is. `None` for one of those
/// that say it in another way.
fn elsewhere(
    w: &mut Writer,
    model: &Model<'_>,
    id: u32,
    by: &DAffine3,
    places: usize,
    numbers: &BTreeMap<u32, u32>,
) -> Option<bool> {
    let e = model.get(id)?;
    let n = numbers.get(&id)?;
    let says = |kind: &str| {
        kind.contains("CARTESIAN_") || kind.contains("DIRECTION") || kind.contains("PLACEMENT")
    };
    let a = e.args();
    let three = || {
        let c = arg(a, 1).list();
        (c.len() == 3).then(|| glam::DVec3::new(num(c, 0), num(c, 1), num(c, 2)))
    };
    let said = match e.kind() {
        _ if e.complex() => return (!e.parts.iter().any(|(k, _)| says(k))).then_some(false),
        // Those with two numbers are on a surface, which has moved itself.
        "CARTESIAN_POINT" => match three() {
            Some(at) => triple(by.transform_point3(at), places),
            None => return Some(false),
        },
        "DIRECTION" => match three() {
            Some(d) => triple(by.transform_vector3(d), 15),
            None => return Some(false),
        },
        // What it does not say is along the axes of the part, and those are
        // not where they were.
        "AXIS2_PLACEMENT_3D" | "AXIS1_PLACEMENT" => {
            let along = if e.kind() == "AXIS1_PLACEMENT" { 1 } else { 2 };
            if (2..2 + along).all(|i| arg(a, i).id().is_some()) {
                return Some(false);
            }
            let frame = model.frame(&Value::Ref(id));
            let mut named = vec![*numbers.get(&arg(a, 1).id()?)?];
            for (i, axis) in [frame.z, frame.x].into_iter().take(along).enumerate() {
                named.push(match arg(a, 2 + i).id() {
                    Some(id) => *numbers.get(&id)?,
                    None => {
                        let axis = triple(by.transform_vector3(axis), 15);
                        w.add(&format!("DIRECTION('',{axis})"))
                    }
                });
            }
            let named: Vec<String> = named.iter().map(|n| format!("#{n}")).collect();
            named.join(",")
        }
        "AXIS2_PLACEMENT_2D" => return Some(false),
        kind => return (!says(kind)).then_some(false),
    };
    let name = step::escape(arg(a, 0).text());
    let _ = writeln!(w.text, "#{n}={}('{name}',{said});", e.kind());
    Some(true)
}

/// The units of a file, as statements in it.
#[derive(Clone)]
pub(crate) struct Units {
    all: String,
    near: Option<u32>,
}

impl Measures {
    /// To how many places a length has a tenth of a picometre in it: more
    /// than there is in any number, and no more than it takes.
    pub fn places(&self) -> usize {
        (13.0 + self.length.log10()).round().clamp(3.0, 15.0) as usize
    }

    /// Puts down the units, and how exact the numbers in them are.
    pub fn units(&self, w: &mut Writer) -> Units {
        let length = match step::si_prefix(self.length) {
            Some(p) => w.add(&format!("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT({p},.METRE.))")),
            None => {
                let metre = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.))");
                let size = w.add(&format!(
                    "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{metre})",
                    exactly(self.length)
                ));
                let powers = w.add("DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.)");
                let known = [(0.0254, "INCH"), (0.3048, "FOOT")];
                let name = known
                    .iter()
                    .find(|(m, _)| (m - self.length).abs() < m * 1e-9)
                    .map_or("UNIT", |(_, name)| *name);
                w.add(&format!(
                    "(CONVERSION_BASED_UNIT('{name}',#{size})LENGTH_UNIT()NAMED_UNIT(#{powers}))"
                ))
            }
        };
        let radian = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        let angle = if self.angle == 1.0 {
            radian
        } else {
            let size = w.add(&format!(
                "PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE({}),#{radian})",
                exactly(self.angle)
            ));
            let powers = w.add("DIMENSIONAL_EXPONENTS(0.,0.,0.,0.,0.,0.,0.)");
            w.add(&format!(
                "(CONVERSION_BASED_UNIT('DEGREE',#{size})NAMED_UNIT(#{powers})PLANE_ANGLE_UNIT())"
            ))
        };
        let solid = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let near = self.uncertainty.map(|u| {
            w.add(&format!(
                "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{length},'distance_accuracy_value','')",
                exactly(u / self.length)
            ))
        });
        Units {
            all: list(&[length, angle, solid]),
            near,
        }
    }
}

impl Units {
    /// Puts down a space for a representation to be in, measured in these.
    pub fn context(&self, w: &mut Writer) -> u32 {
        let near = self.near.map_or(String::new(), |n| {
            format!("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{n}))")
        });
        w.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3){near}GLOBAL_UNIT_ASSIGNED_CONTEXT({})\
             REPRESENTATION_CONTEXT('',''))",
            self.all
        ))
    }
}

/// A number to its last digit, with the point STEP wants in every one.
fn exactly(v: f64) -> String {
    let text = format!("{v:E}");
    match text.split_once('E') {
        Some((digits, power)) if !digits.contains('.') => format!("{digits}.E{power}"),
        _ => text,
    }
}

/// A part's file as it is kept.
pub(crate) fn pack(text: &str) -> Option<Arc<[u8]>> {
    if text.len() > LONGEST {
        return None;
    }
    let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    out.write_all(text.as_bytes()).ok()?;
    Some(out.finish().ok()?.into())
}

/// The text of a part's file, from how it is kept.
pub(crate) fn unpack(file: &[u8]) -> Option<String> {
    let mut text = String::new();
    let long = flate2::read::DeflateDecoder::new(file)
        .take(LONGEST as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (long <= LONGEST).then_some(text)
}

impl Model<'_> {
    /// What the numbers of a representation are measured in: what its own
    /// context says, and for what that does not, metres per unit of `length`
    /// and radians per unit of `angle`.
    pub(super) fn measures(&self, representation: &Entity, length: f64, angle: f64) -> Measures {
        let context = self.context(representation);
        let unit = |kind| {
            let unit = context.and_then(|c| self.unit_in(c, kind));
            unit.filter(|u: &f64| u.is_normal() && *u > 0.0)
        };
        Measures {
            length: unit("LENGTH_UNIT").unwrap_or(length),
            angle: unit("PLANE_ANGLE_UNIT").unwrap_or(angle),
            uncertainty: context.and_then(|c| self.uncertainty(c)),
        }
    }

    /// How far apart two points may be that are meant to be one, in metres,
    /// where the context says.
    fn uncertainty(&self, context: &Entity) -> Option<f64> {
        let listed = context.part("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT")?;
        arg(listed, 0).list().iter().find_map(|u| {
            let e = self.at(u)?;
            // One entity, or several in one: the value and its unit come
            // first either way.
            let a = e
                .part("UNCERTAINTY_MEASURE_WITH_UNIT")
                .filter(|a| a.len() >= 2 && arg(a, 0).num().is_some())
                .or_else(|| e.part("MEASURE_WITH_UNIT"))?;
            let metres = arg(a, 0).num()? * self.unit_factor(arg(a, 1), "LENGTH_UNIT", 0)?;
            (metres.is_finite() && metres > 0.0).then_some(metres)
        })
    }
}
