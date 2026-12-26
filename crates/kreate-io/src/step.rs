//! STEP (ISO 10303-21, AP214): parts for a CAD program, as faceted solids.
//!
//! A CAD kernel's own STEP carries exact surfaces — a cylinder as a cylinder.
//! Kreate's parts are meshes, so each part goes as a faceted B-rep: every face
//! a planar polygon, the faces a closed shell when the mesh is closed, an
//! open surface model when it is not. Every CAD program reads that, measures
//! it, and can cut and join it; what it cannot do is turn a faceted cylinder
//! back into a true one, which is the honest limit of sending a mesh.
//!
//! Each part is its own product, placed in the world, in the scene's unit.
//!
//! Of a scene where more is known of some part than what it looks like, the
//! file is [`crate::step_scene`]'s.

use std::fmt::Write as _;

use kreate_math::{DAffine3, DVec3};
use kreate_mesh::MeshData;

/// The SI prefix STEP names a unit by, or `None` for a unit that is not
/// metric (inches and feet are written as millimetres).
pub(crate) fn si_prefix(metres_per_unit: f64) -> Option<&'static str> {
    [
        (1.0, "$"),
        (1e-1, ".DECI."),
        (1e-2, ".CENTI."),
        (1e-3, ".MILLI."),
        (1e-6, ".MICRO."),
        (1e-9, ".NANO."),
        (1e3, ".KILO."),
    ]
    .iter()
    .find(|(m, _)| (m - metres_per_unit).abs() < m * 1e-9)
    .map(|(_, p)| *p)
}

/// Writes `parts` as one STEP file in the unit that is `metres_per_unit`
/// metres (a non-metric one becomes millimetres). `name` is the file's.
pub fn write_step(
    name: &str,
    parts: &[(String, &MeshData, DAffine3)],
    metres_per_unit: f64,
) -> String {
    let (prefix, scale) = match si_prefix(metres_per_unit) {
        Some(p) => (p, metres_per_unit),
        None => (".MILLI.", 1e-3),
    };
    let mut w = Writer::default();
    let app = w.add("APPLICATION_CONTEXT('automotive design')");
    w.add(&format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
    ));
    let product_context = w.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let definition_context = w.add(&format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let length = w.add(&format!(
        "(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT({prefix},.METRE.))"
    ));
    let angle = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let solid_angle = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let uncertainty = w.add(&format!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#{length},'distance_accuracy_value','confusion accuracy')"
    ));
    let context = w.add(&format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncertainty}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid_angle}))REPRESENTATION_CONTEXT('Context3D','3D context'))"
    ));
    let origin = w.add("CARTESIAN_POINT('',(0.,0.,0.))");
    let z = w.add("DIRECTION('',(0.,0.,1.))");
    let x = w.add("DIRECTION('',(1.,0.,0.))");
    let placement = w.add(&format!("AXIS2_PLACEMENT_3D('',#{origin},#{z},#{x})"));

    for (part, mesh, world) in parts {
        let part = escape(part);
        let product = w.add(&format!(
            "PRODUCT('{part}','{part}','',(#{product_context}))"
        ));
        let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
        let definition = w.add(&format!(
            "PRODUCT_DEFINITION('design','',#{formation},#{definition_context})"
        ));
        let shape = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
        let (kind, faces) = facets(&mut w, &part, mesh, *world, scale);
        let kind = representation_of(kind);
        let representation = w.add(&format!(
            "{kind}('{part}',(#{faces},#{placement}),#{context})"
        ));
        w.add(&format!(
            "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
        ));
    }
    file("Kreate faceted model", name, &w.text)
}

/// Puts down a mesh as faces that are each flat, where `place` puts it, in
/// units of `metres`: what they are, a solid or a surface, and its number.
/// `name` is as [`escape`] has it.
pub(crate) fn facets(
    w: &mut Writer,
    name: &str,
    mesh: &MeshData,
    place: DAffine3,
    metres: f64,
) -> (&'static str, u32) {
    let points: Vec<u32> = mesh
        .positions()
        .iter()
        .map(|p| {
            // Six places: the points are single precision, and more digits
            // would only write down its rounding.
            let at = place.transform_point3(p.as_dvec3()) / metres;
            w.add(&format!("CARTESIAN_POINT('',{})", triple(at, 6)))
        })
        .collect();
    let flip = place.matrix3.determinant() < 0.0;
    let positions: Vec<DVec3> = mesh.positions().iter().map(|p| p.as_dvec3()).collect();
    let mut faces = Vec::new();
    let mut add_face = |w: &mut Writer, ring: &[u32]| {
        let mut ids: Vec<u32> = ring.iter().map(|v| points[*v as usize]).collect();
        if flip {
            ids.reverse();
        }
        let poly = w.add(&format!("POLY_LOOP('',{})", list(&ids)));
        let bound = w.add(&format!("FACE_OUTER_BOUND('',#{poly},.T.)"));
        faces.push(w.add(&format!("FACE('',(#{bound}))")));
    };
    for f in 0..mesh.num_faces() {
        let ring = mesh.face_verts(f);
        if ring.len() < 3 {
            continue;
        }
        // A face that is not flat cannot be one planar polygon: its
        // triangles go instead.
        if ring.len() == 3 || is_planar(&positions, ring) {
            add_face(w, ring);
        } else {
            let points: Vec<_> = ring
                .iter()
                .map(|v| positions[*v as usize].as_vec3())
                .collect();
            let mut tris = Vec::new();
            kreate_mesh::tessellate::triangulate_polygon(&points, &mut tris);
            for t in tris {
                add_face(w, &t.map(|i| ring[i as usize]));
            }
        }
    }
    let faces = list(&faces);
    if kreate_mesh::measure::is_closed(mesh) {
        let shell = w.add(&format!("CLOSED_SHELL('',{faces})"));
        let solid = w.add(&format!("FACETED_BREP('{name}',#{shell})"));
        ("FACETED_BREP", solid)
    } else {
        let shell = w.add(&format!("OPEN_SHELL('',{faces})"));
        let model = w.add(&format!("SHELL_BASED_SURFACE_MODEL('{name}',(#{shell}))"));
        ("SHELL_BASED_SURFACE_MODEL", model)
    }
}

/// The kind of representation that holds shapes of this kind.
pub(crate) fn representation_of(shape: &str) -> &'static str {
    match shape {
        "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" => "ADVANCED_BREP_SHAPE_REPRESENTATION",
        "FACETED_BREP" => "FACETED_BREP_SHAPE_REPRESENTATION",
        "SHELL_BASED_SURFACE_MODEL" => "MANIFOLD_SURFACE_SHAPE_REPRESENTATION",
        _ => "SHAPE_REPRESENTATION",
    }
}

/// A whole file: `statements`, what they are and what the file is called.
pub(crate) fn file(what: &str, name: &str, statements: &str) -> String {
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('{}'),'2;1');\n\
         FILE_NAME('{}','',(''),(''),'Kreate','Kreate','');\n\
         FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n\
         {statements}ENDSEC;\nEND-ISO-10303-21;\n",
        escape(what),
        escape(name)
    )
}

/// Statements as they are put down, each with the next number.
#[derive(Default)]
pub(crate) struct Writer {
    /// The number the last one has.
    pub last: u32,
    pub text: String,
}

impl Writer {
    pub fn add(&mut self, entity: &str) -> u32 {
        self.last += 1;
        let _ = writeln!(self.text, "#{}={entity};", self.last);
        self.last
    }

    /// Puts down `count` statements that are numbered from one among
    /// themselves, and answers what has been added to those numbers.
    pub fn put(&mut self, statements: &str, count: u32) -> u32 {
        let before = self.last;
        self.last += count;
        self.text.reserve(statements.len() + statements.len() / 4);
        let mut quoted = false;
        let mut rest = statements;
        while let Some(at) = rest.find(['\'', '#']) {
            let (plain, mark) = rest.split_at(at + 1);
            self.text.push_str(plain);
            rest = mark;
            // A quote in a string is two, which close it and open it again.
            if plain.ends_with('\'') {
                quoted = !quoted;
                continue;
            }
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if let (false, Ok(n)) = (quoted, rest[..digits].parse::<u32>()) {
                let _ = write!(self.text, "{}", n + before);
                rest = &rest[digits..];
            }
        }
        self.text.push_str(rest);
        before
    }
}

/// Statements named in a list, by their numbers.
pub(crate) fn list(numbers: &[u32]) -> String {
    let names: Vec<String> = numbers.iter().map(|n| format!("#{n}")).collect();
    format!("({})", names.join(","))
}

/// The three numbers of a point or a direction.
pub(crate) fn triple(v: DVec3, places: usize) -> String {
    let [x, y, z] = v.to_array().map(|c| real(c, places));
    format!("({x},{y},{z})")
}

/// A real as STEP writes one, always with a point: to so many places, and no
/// more of them than there is something in.
pub(crate) fn real(v: f64, places: usize) -> String {
    let text = format!("{v:.places$}");
    let text = text.trim_end_matches('0');
    match text {
        "-0." => "0.".to_string(),
        _ if text.contains('.') => text.to_string(),
        _ => format!("{text}."),
    }
}

/// A name as a STEP string holds it: a quote doubled, a backslash doubled,
/// and everything that is not plain ASCII as `\X2\…\X0\`, UTF-16 in hex —
/// the format is ASCII, and another program reads raw UTF-8 as noise.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut wide = false;
    for c in s.chars() {
        let plain = (' '..='~').contains(&c);
        if plain == wide {
            out.push_str(if wide { "\\X0\\" } else { "\\X2\\" });
            wide = !wide;
        }
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            c if plain => out.push(c),
            c => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "{unit:04X}");
                }
            }
        }
    }
    if wide {
        out.push_str("\\X0\\");
    }
    out
}

/// Every corner within a hair of the face's plane.
fn is_planar(points: &[DVec3], ring: &[u32]) -> bool {
    let p: Vec<DVec3> = ring.iter().map(|v| points[*v as usize]).collect();
    let mut n = DVec3::ZERO;
    for i in 0..p.len() {
        n += p[i].cross(p[(i + 1) % p.len()]);
    }
    let n = n.normalize_or_zero();
    if n == DVec3::ZERO {
        return false;
    }
    let size = p
        .iter()
        .map(|q| (*q - p[0]).length())
        .fold(0.0, f64::max)
        .max(1e-12);
    p.iter().all(|q| (*q - p[0]).dot(n).abs() <= size * 1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_is_a_closed_faceted_solid_in_millimetres() {
        let cube = kreate_mesh::primitives::cube(0.02);
        let at = DAffine3::from_translation(DVec3::new(0.1, 0.0, 0.0));
        let text = write_step("part.step", &[("Bracket's".to_string(), &cube, at)], 1e-3);
        assert!(text.starts_with("ISO-10303-21;"));
        assert!(text.trim_end().ends_with("END-ISO-10303-21;"));
        assert!(text.contains("SI_UNIT(.MILLI.,.METRE.)"));
        assert!(text.contains("PRODUCT('Bracket''s'"));
        assert!(text.contains("CLOSED_SHELL"));
        assert_eq!(text.matches("POLY_LOOP").count(), 6, "a cube's six quads");
        assert!(text.contains("(110.,10.,10.)"), "100 mm out, 20 mm across");
        // Every reference points at an entity that exists.
        let defined = text.matches("\n#").count();
        for r in text.split('#').skip(1) {
            let n: usize = r
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap();
            assert!(n >= 1 && n <= defined, "#{n} of {defined}");
        }
    }

    #[test]
    fn an_open_surface_is_a_surface_model_and_inches_go_as_millimetres() {
        let plane = kreate_mesh::primitives::plane(1.0);
        let text = write_step("p", &[("Sheet".into(), &plane, DAffine3::IDENTITY)], 0.0254);
        assert!(text.contains("OPEN_SHELL"));
        assert!(text.contains("SHELL_BASED_SURFACE_MODEL"));
        assert!(text.contains(".MILLI."));
    }

    #[test]
    fn reals_always_have_a_point() {
        assert_eq!(real(10.0, 6), "10.");
        assert_eq!(real(-0.5, 6), "-0.5");
        assert_eq!(real(0.0, 6), "0.");
        assert_eq!(real(-0.0, 6), "0.");
        assert_eq!(real(-1e-9, 6), "0.");
        assert_eq!(real(1e-9, 9), "0.000000001");
    }

    /// Statements taken from elsewhere get the numbers that come next, and a
    /// `#` in a name is no number.
    #[test]
    fn statements_put_in_are_numbered_on() {
        let mut w = Writer::default();
        assert_eq!(w.add("FIRST()"), 1);
        let more = "#1=POINT('it''s #1 of 2',(1.,2.));\n#2=LINE('',#1,(#1,#3));\n#3=END('');\n";
        assert_eq!(w.put(more, 3), 1);
        assert_eq!(w.add("LAST(#4)"), 5);
        assert_eq!(
            w.text,
            "#1=FIRST();\n#2=POINT('it''s #1 of 2',(1.,2.));\n\
             #3=LINE('',#2,(#2,#4));\n#4=END('');\n#5=LAST(#4);\n"
        );
    }

    #[test]
    fn a_name_of_any_kind_is_plain_ascii_and_reads_back() {
        let cube = kreate_mesh::primitives::cube(0.02);
        let name = r"브래킷 'A'\2 é😀";
        let text = write_step(name, &[(name.to_string(), &cube, DAffine3::IDENTITY)], 1.0);
        assert!(text.is_ascii());
        assert!(
            text.contains(r"\X2\BE0CB798D0B7\X0\ ''A''\\2 \X2\00E9D83DDE00\X0\"),
            "{text}"
        );
        let read = crate::step_read::parse_step(&text, "part").expect("reads back");
        assert!(
            read.nodes.iter().any(|n| n.name == name),
            "{:?}",
            read.nodes.iter().map(|n| &n.name).collect::<Vec<_>>()
        );
    }
}
