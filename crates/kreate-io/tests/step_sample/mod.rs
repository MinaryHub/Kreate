//! STEP files with exact faces in them, written as CAD programs write them:
//! for the tests of what is read of those, and of what is written again.

// Each test file has its own copy, and none of them uses all of it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt::Write as _;

use glam::{dvec3, DVec3};
use kreate_io::ir::{ImportMesh, ImportScene};

/// The number of a statement. An edge that is run backwards has its number
/// with a minus.
pub type Id = i64;

/// A file in the making.
#[derive(Default)]
pub struct Cad {
    text: String,
    last: Id,
}

#[derive(Clone, Copy)]
pub struct Corner {
    pub id: Id,
    pub at: DVec3,
}

/// Faces that go up from a loop to another: what bounds the flat face below
/// them, which faces down, and the one above, which faces up.
pub struct Walls {
    pub below: Vec<Id>,
    pub above: Vec<Id>,
    pub faces: Vec<Id>,
}

/// A part or an assembly.
#[derive(Clone, Copy)]
pub struct Product {
    pub definition: Id,
    pub shape: Id,
    pub representation: Id,
    pub axes: Id,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Unit {
    /// Millimetres and radians.
    Milli,
    /// Inches and degrees.
    Inch,
}

pub fn real(v: f64) -> String {
    format!("{v:.14}")
}

pub fn list(ids: &[Id]) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
    format!("({})", ids.join(","))
}

fn flag(yes: bool) -> &'static str {
    if yes {
        ".T."
    } else {
        ".F."
    }
}

/// How often each of the knots of a spline through its first and last point
/// is there, and the knots: one apart.
fn knots(degree: usize, points: usize) -> (String, String) {
    let pieces = points - degree;
    let often = |i| if i == 0 || i == pieces { degree + 1 } else { 1 };
    let often: Vec<String> = (0..=pieces).map(|i| often(i).to_string()).collect();
    let at: Vec<String> = (0..=pieces).map(|i| real(i as f64)).collect();
    (often.join(","), at.join(","))
}

impl Cad {
    /// Puts down a statement, and answers its number.
    pub fn add(&mut self, statement: impl AsRef<str>) -> Id {
        self.last += 1;
        writeln!(self.text, "#{}={};", self.last, statement.as_ref()).unwrap();
        self.last
    }

    // -- where things are --------------------------------------------------

    pub fn point(&mut self, at: DVec3) -> Id {
        let [x, y, z] = at.to_array().map(real);
        self.add(format!("CARTESIAN_POINT('',({x},{y},{z}))"))
    }

    pub fn direction(&mut self, way: DVec3) -> Id {
        let [x, y, z] = way.to_array().map(real);
        self.add(format!("DIRECTION('',({x},{y},{z}))"))
    }

    pub fn axes(&mut self, at: DVec3, z: DVec3, x: DVec3) -> Id {
        let (at, z, x) = (self.point(at), self.direction(z), self.direction(x));
        self.add(format!("AXIS2_PLACEMENT_3D('',#{at},#{z},#{x})"))
    }

    pub fn corner(&mut self, at: DVec3) -> Corner {
        let point = self.point(at);
        let id = self.add(format!("VERTEX_POINT('',#{point})"));
        Corner { id, at }
    }

    // -- edges ---------------------------------------------------------------

    pub fn edge(&mut self, curve: Id, from: Corner, to: Corner) -> Id {
        let (from, to) = (from.id, to.id);
        self.add(format!("EDGE_CURVE('',#{from},#{to},#{curve},.T.)"))
    }

    pub fn straight(&mut self, at: DVec3, way: DVec3) -> Id {
        let (at, way) = (self.point(at), self.direction(way));
        let way = self.add(format!("VECTOR('',#{way},1.)"));
        self.add(format!("LINE('',#{at},#{way})"))
    }

    pub fn line(&mut self, from: Corner, to: Corner) -> Id {
        let line = self.straight(from.at, (to.at - from.at).normalize());
        self.edge(line, from, to)
    }

    /// Anticlockwise about `up`, from `from` to `to`: once round where they
    /// are one.
    pub fn arc(&mut self, middle: DVec3, up: DVec3, from: Corner, to: Corner) -> Id {
        let out = from.at - middle;
        let axes = self.axes(middle, up, out.normalize());
        let r = real(out.length());
        let circle = self.add(format!("CIRCLE('',#{axes},{r})"));
        self.edge(circle, from, to)
    }

    /// A spline with these points, from the first of them to the last.
    pub fn spline(&mut self, degree: usize, points: &[DVec3]) -> Id {
        let ids: Vec<Id> = points.iter().map(|p| self.point(*p)).collect();
        let (often, at) = knots(degree, points.len());
        self.add(format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',{degree},{},.UNSPECIFIED.,.F.,.F.,({often}),({at}),.UNSPECIFIED.)",
            list(&ids)
        ))
    }

    // -- faces ---------------------------------------------------------------

    /// A bound, of which the file does not say whether it is the outside.
    pub fn bound(&mut self, edges: &[Id]) -> Id {
        let oriented = |edge: &Id| {
            let way = flag(*edge > 0);
            self.add(format!("ORIENTED_EDGE('',*,*,#{},{way})", edge.abs()))
        };
        let edges: Vec<Id> = edges.iter().map(oriented).collect();
        let ring = self.add(format!("EDGE_LOOP('',{})", list(&edges)));
        self.add(format!("FACE_BOUND('',#{ring},.T.)"))
    }

    /// A face on a surface, facing as that does or the other way. It is to the
    /// left of its loops, as seen from where it faces.
    pub fn face(&mut self, surface: Id, same: bool, loops: &[&[Id]]) -> Id {
        let bounds: Vec<Id> = loops.iter().map(|edges| self.bound(edges)).collect();
        let bounds = list(&bounds);
        self.add(format!(
            "ADVANCED_FACE('',{bounds},#{surface},{})",
            flag(same)
        ))
    }

    /// All of a surface: what bounds it is a point on it.
    pub fn all_of(&mut self, surface: Id, on: DVec3) -> Id {
        let on = self.corner(on);
        let ring = self.add(format!("VERTEX_LOOP('',#{})", on.id));
        let bound = self.add(format!("FACE_BOUND('',#{ring},.T.)"));
        self.add(format!("ADVANCED_FACE('',(#{bound}),#{surface},.T.)"))
    }

    /// A flat face across the way it faces.
    pub fn flat(&mut self, at: DVec3, facing: DVec3, loops: &[&[Id]]) -> Id {
        let axes = self.axes(at, facing, facing.any_orthonormal_vector());
        let plane = self.add(format!("PLANE('',#{axes})"));
        self.face(plane, true, loops)
    }

    /// A spline surface whose points are in `rows`.
    pub fn splines(&mut self, degrees: [usize; 2], rows: &[Vec<DVec3>]) -> Id {
        let points: Vec<String> = rows
            .iter()
            .map(|row| {
                let row: Vec<Id> = row.iter().map(|p| self.point(*p)).collect();
                list(&row)
            })
            .collect();
        let (often_u, at_u) = knots(degrees[0], rows.len());
        let (often_v, at_v) = knots(degrees[1], rows[0].len());
        self.add(format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',{},{},({}),.UNSPECIFIED.,.F.,.F.,.F.,({often_u}),({often_v}),({at_u}),({at_v}),.UNSPECIFIED.)",
            degrees[0],
            degrees[1],
            points.join(",")
        ))
    }

    /// All of such a surface. Its edges are the splines that the first and the
    /// last of the rows are, and of the ends of them all.
    pub fn patch(&mut self, degrees: [usize; 2], rows: &[Vec<DVec3>]) -> Id {
        let surface = self.splines(degrees, rows);
        let columns = rows[0].len();
        let last = rows.len() - 1;
        let column = |k: usize| -> Vec<DVec3> { rows.iter().map(|row| row[k]).collect() };
        let [a, b, c, d] = [
            rows[0][0],
            rows[last][0],
            rows[last][columns - 1],
            rows[0][columns - 1],
        ]
        .map(|at| self.corner(at));
        let along = self.spline(degrees[0], &column(0));
        let up = self.spline(degrees[1], &rows[last]);
        let back = self.spline(degrees[0], &column(columns - 1));
        let first = self.spline(degrees[1], &rows[0]);
        let edges = [
            self.edge(along, a, b),
            self.edge(up, b, c),
            -self.edge(back, d, c),
            -self.edge(first, a, d),
        ];
        self.face(surface, true, &[&edges])
    }

    /// The four sides of a box.
    pub fn sides(&mut self, lo: DVec3, hi: DVec3) -> Walls {
        let round = [(lo.x, lo.y), (hi.x, lo.y), (hi.x, hi.y), (lo.x, hi.y)];
        let [low, high] = [lo.z, hi.z].map(|z| round.map(|(x, y)| self.corner(dvec3(x, y, z))));
        let next = |i: usize| (i + 1) % 4;
        let below: Vec<Id> = (0..4).map(|i| self.line(low[i], low[next(i)])).collect();
        let above: Vec<Id> = (0..4).map(|i| self.line(high[i], high[next(i)])).collect();
        let up: Vec<Id> = (0..4).map(|i| self.line(low[i], high[i])).collect();
        let faces = (0..4)
            .map(|i| {
                let way = low[next(i)].at - low[i].at;
                let facing = way.cross(DVec3::Z).normalize();
                let edges = [below[i], up[next(i)], -above[i], -up[i]];
                self.flat(low[i].at, facing, &[&edges])
            })
            .collect();
        Walls {
            below: below.iter().rev().map(|edge| -edge).collect(),
            above,
            faces,
        }
    }

    /// A round bar's side, or with `hole` a drilled hole's, straight up from
    /// the middle of its lower end.
    pub fn round(&mut self, at: DVec3, r: f64, h: f64, hole: bool) -> Walls {
        let up = DVec3::Z * h;
        let low = self.corner(at + DVec3::X * r);
        let high = self.corner(low.at + up);
        let below = self.arc(at, DVec3::Z, low, low);
        let above = self.arc(at + up, DVec3::Z, high, high);
        let seam = self.line(low, high);
        let axes = self.axes(at, DVec3::Z, DVec3::X);
        let surface = self.add(format!("CYLINDRICAL_SURFACE('',#{axes},{})", real(r)));
        let (out, sign) = if hole {
            ([seam, above, -seam, -below], -1)
        } else {
            ([below, seam, -above, -seam], 1)
        };
        Walls {
            below: vec![-below * sign],
            above: vec![above * sign],
            faces: vec![self.face(surface, !hole, &[&out])],
        }
    }

    // -- solids ----------------------------------------------------------------

    pub fn solid(&mut self, name: &str, faces: &[Id]) -> Id {
        let shell = self.add(format!("CLOSED_SHELL('',{})", list(faces)));
        self.add(format!("MANIFOLD_SOLID_BREP('{name}',#{shell})"))
    }

    pub fn sheet(&mut self, faces: &[Id]) -> Id {
        let shell = self.add(format!("OPEN_SHELL('',{})", list(faces)));
        self.add(format!("SHELL_BASED_SURFACE_MODEL('',(#{shell}))"))
    }

    pub fn block(&mut self, lo: DVec3, hi: DVec3) -> Id {
        let sides = self.sides(lo, hi);
        let mut faces = sides.faces;
        faces.push(self.flat(lo, -DVec3::Z, &[&sides.below]));
        faces.push(self.flat(hi, DVec3::Z, &[&sides.above]));
        self.solid("Block", &faces)
    }

    /// A round bar standing on the origin, and its faces: the side, the lower
    /// end and the upper one.
    pub fn bar(&mut self, r: f64, h: f64) -> (Id, [Id; 3]) {
        let side = self.round(DVec3::ZERO, r, h, false);
        let faces = [
            side.faces[0],
            self.flat(DVec3::ZERO, -DVec3::Z, &[&side.below]),
            self.flat(DVec3::Z * h, DVec3::Z, &[&side.above]),
        ];
        (self.solid("Bar", &faces), faces)
    }

    /// A round bar standing on the origin, half as thick at its upper end: a
    /// cone, whose slope is in the unit that angles are in.
    pub fn taper(&mut self, r: f64, h: f64, unit: Unit) -> Id {
        let up = DVec3::Z * h;
        let [a, b] = [DVec3::X * r, DVec3::X * r / 2.0 + up].map(|at| self.corner(at));
        let below = self.arc(DVec3::ZERO, DVec3::Z, a, a);
        let above = self.arc(up, DVec3::Z, b, b);
        let slope = (r / 2.0 / h).atan();
        let slope = match unit {
            Unit::Milli => slope,
            Unit::Inch => slope.to_degrees(),
        };
        let axes = self.axes(up, -DVec3::Z, DVec3::X);
        let cone = self.add(format!(
            "CONICAL_SURFACE('',#{axes},{},{})",
            real(r / 2.0),
            real(slope)
        ));
        let faces = [
            self.face(cone, true, &[&[below], &[-above]]),
            self.flat(DVec3::ZERO, -DVec3::Z, &[&[-below]]),
            self.flat(up, DVec3::Z, &[&[above]]),
        ];
        self.solid("Taper", &faces)
    }

    /// A round bar along x with a ball for its near end: two faces that are
    /// curved each in its own way.
    pub fn pin(&mut self, r: f64, long: f64) -> Id {
        let (near, far) = (DVec3::ZERO, DVec3::X * long);
        let [a, b] = [near, far].map(|at| self.corner(at + DVec3::Y * r));
        let [round_a, round_b] =
            [(near, a), (far, b)].map(|(at, on)| self.arc(at, DVec3::X, on, on));
        let axes = self.axes(near, DVec3::X, DVec3::Y);
        let side = self.add(format!("CYLINDRICAL_SURFACE('',#{axes},{})", real(r)));
        let ball = self.add(format!("SPHERICAL_SURFACE('',#{axes},{})", real(r)));
        let faces = [
            self.face(side, true, &[&[round_a], &[-round_b]]),
            self.face(ball, true, &[&[-round_a]]),
            self.flat(far, DVec3::X, &[&[round_b]]),
        ];
        self.solid("Pin", &faces)
    }

    // -- the file ----------------------------------------------------------------

    pub fn context(&mut self, unit: Unit) -> Id {
        let (length, angle) = match unit {
            Unit::Milli => (
                self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))"),
                self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))"),
            ),
            Unit::Inch => {
                let milli = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
                let inch = self.add(format!(
                    "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#{milli})"
                ));
                let powers = self.add("DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.)");
                let length = self.add(format!(
                    "(CONVERSION_BASED_UNIT('INCH',#{inch})LENGTH_UNIT()NAMED_UNIT(#{powers}))"
                ));
                let radian = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
                let degree = self.add(format!(
                    "PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE({}),#{radian})",
                    real(1f64.to_radians())
                ));
                let powers = self.add("DIMENSIONAL_EXPONENTS(0.,0.,0.,0.,0.,0.,0.)");
                let angle = self.add(format!(
                    "(CONVERSION_BASED_UNIT('DEGREE',#{degree})NAMED_UNIT(#{powers})PLANE_ANGLE_UNIT())"
                ));
                (length, angle)
            }
        };
        let solid = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let near = self.add(format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-05),#{length},'distance_accuracy_value','')"
        ));
        self.add(format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{near}))\
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid}))REPRESENTATION_CONTEXT('',''))"
        ))
    }

    /// A product, and the shape it has.
    pub fn product(&mut self, name: &str, kind: &str, items: &[Id], context: Id) -> Product {
        let axes = self.axes(DVec3::ZERO, DVec3::Z, DVec3::X);
        let items: Vec<Id> = std::iter::once(axes).chain(items.iter().copied()).collect();
        let representation = self.add(format!("{kind}('{name}',{},#{context})", list(&items)));
        let app = self.add("APPLICATION_CONTEXT('automotive design')");
        let mechanical = self.add(format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
        let product = self.add(format!("PRODUCT('{name}','{name}','',(#{mechanical}))"));
        let formation = self.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let design = self.add(format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
        ));
        let definition = self.add(format!(
            "PRODUCT_DEFINITION('design','',#{formation},#{design})"
        ));
        let shape = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
        self.add(format!(
            "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
        ));
        Product {
            definition,
            shape,
            representation,
            axes,
        }
    }

    pub fn part(&mut self, name: &str, shapes: &[Id], unit: Unit) -> Product {
        let context = self.context(unit);
        self.product(name, "SHAPE_REPRESENTATION", shapes, context)
    }

    /// An assembly, in millimetres: each of its parts, where the middle and
    /// the z and x axes of that are in it, and what it is called there.
    pub fn assembly(&mut self, name: &str, uses: &[(Product, [DVec3; 3], &str)]) -> Product {
        let context = self.context(Unit::Milli);
        let places: Vec<Id> = uses
            .iter()
            .map(|(_, [at, z, x], _)| self.axes(*at, *z, *x))
            .collect();
        let whole = self.product(name, "SHAPE_REPRESENTATION", &places, context);
        for ((part, _, called), there) in uses.iter().zip(places) {
            let moves = self.add(format!(
                "ITEM_DEFINED_TRANSFORMATION('','',#{},#{there})",
                part.axes
            ));
            let placed = self.add(format!(
                "(REPRESENTATION_RELATIONSHIP('','',#{},#{})\
                 REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{moves})\
                 SHAPE_REPRESENTATION_RELATIONSHIP())",
                part.representation, whole.representation
            ));
            let used = self.add(format!(
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE('{called}','{called}','',#{},#{},$)",
                whole.definition, part.definition
            ));
            let used = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{used})"));
            self.add(format!(
                "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{placed},#{used})"
            ));
        }
        whole
    }

    pub fn colour(&mut self, item: Id, [r, g, b]: [f64; 3]) {
        let rgb = self.add(format!(
            "COLOUR_RGB('',{},{},{})",
            real(r),
            real(g),
            real(b)
        ));
        let colour = self.add(format!("FILL_AREA_STYLE_COLOUR('',#{rgb})"));
        let fill = self.add(format!("FILL_AREA_STYLE('',(#{colour}))"));
        let surface = self.add(format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let side = self.add(format!("SURFACE_SIDE_STYLE('',(#{surface}))"));
        let both = self.add(format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = self.add(format!("PRESENTATION_STYLE_ASSIGNMENT((#{both}))"));
        self.add(format!("STYLED_ITEM('',(#{style}),#{item})"));
    }

    pub fn file(self) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
             FILE_NAME('sample','',(''),(''),'','','');\n\
             FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\n\
             DATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
            self.text
        )
    }
}

// -- what came of it -------------------------------------------------------------

/// The file of one part that is these solids or sheets, in millimetres.
pub fn one(mut cad: Cad, shapes: &[Id]) -> String {
    cad.part("Part", shapes, Unit::Milli);
    cad.file()
}

/// What there is to measure of a mesh, in the unit its points are in.
pub struct Look {
    pub triangles: usize,
    pub area: f64,
    /// The middle of its surface.
    pub middle: DVec3,
    pub volume: f64,
    /// How long the edges are together that have a triangle on one side only.
    pub open: f64,
}

pub fn look(mesh: &ImportMesh) -> Look {
    let at: Vec<DVec3> = mesh.positions.iter().map(|p| p.as_dvec3()).collect();
    let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
    let mut look = Look {
        triangles: mesh.faces.len(),
        area: 0.0,
        middle: DVec3::ZERO,
        volume: 0.0,
        open: 0.0,
    };
    for face in &mesh.faces {
        let [i, j, k] = [face[0], face[1], face[2]];
        let [a, b, c] = [i, j, k].map(|i| at[i as usize]);
        let area = (b - a).cross(c - a).length() / 2.0;
        look.area += area;
        look.middle += (a + b + c) / 3.0 * area;
        look.volume += a.dot(b.cross(c)) / 6.0;
        for (a, b) in [(i, j), (j, k), (k, i)] {
            *sides.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
        }
    }
    look.middle /= look.area;
    let open = sides.into_iter().filter(|(_, n)| *n != 0);
    look.open = open
        .map(|((a, b), _)| at[a as usize].distance(at[b as usize]))
        .sum();
    look
}

pub fn read(text: &str) -> ImportScene {
    kreate_io::step_read::parse_step(text, "file").expect("a STEP file")
}

#[track_caller]
pub fn near(value: f64, exact: f64, share: f64) {
    let off = (value - exact).abs() / exact.abs();
    assert!(off <= share, "{value} against {exact}: {off:.4} off");
}

/// Reads a file of one part, all of which is to be followed, and looks at it.
#[track_caller]
pub fn followed(text: &str) -> Look {
    let scene = read(text);
    assert_eq!(scene.source.notes, []);
    assert_eq!(scene.meshes.len(), 1);
    look(&scene.meshes[0])
}

/// That the CAD kernel, where there is one, sees as much of a part in
/// millimetres as we do: or the file would not say what it is meant to.
#[track_caller]
pub fn as_the_kernel(text: &str, look: &Look) {
    if let Some((area, _)) = kreate_occt::read_step_text(text).and_then(|s| s.surface()) {
        near(look.area * 1e-6, area, 0.02);
    }
}

/// The same for one that is a solid, which is to be closed.
#[track_caller]
pub fn solid(text: &str) -> Look {
    let look = followed(text);
    assert_eq!(look.open, 0.0, "no edge has a face on one side only");
    look
}
