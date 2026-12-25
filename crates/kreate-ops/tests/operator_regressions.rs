//! What an operator must not lose or leave behind: the settings a script line
//! did not mention, a joined part's colours, the solver's copy of a mate, the
//! object beside the one being worked on.

use kreate_math::glam::{DVec3, Vec3};
use kreate_mesh::attribute::{names, Domain};
use kreate_mesh::{ArenaIndex, MeshData};
use kreate_ops::operator::{Context, Mode};
use kreate_ops::{History, OpResult, OperatorRegistry, PropertyMap, PropertyValue};
use kreate_scene::{Document, Material, MaterialId, ObjectId};

struct Bench {
    registry: OperatorRegistry,
    history: History,
    doc: Document,
    ctx: Context,
}

impl Bench {
    fn new() -> Self {
        let mut registry = OperatorRegistry::new();
        kreate_ops::register_builtin(&mut registry);
        Self {
            registry,
            history: History::new(),
            doc: Document::new(),
            ctx: Context::default(),
        }
    }

    fn line(&mut self, line: &str) -> Result<OpResult, String> {
        self.history
            .run_script(&self.registry, &mut self.doc, None, &self.ctx, line)
            .pop()
            .expect("one line")
            .result
            .map_err(|e| e.to_string())
    }

    /// Lines that must each do something.
    fn run(&mut self, script: &str) {
        for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert_eq!(self.line(line), Ok(OpResult::Finished), "{line}");
        }
    }

    fn active(&self) -> ObjectId {
        self.doc.selection.active.expect("an active object")
    }

    fn uid(&self, id: ObjectId) -> String {
        self.doc.object_uid(id).unwrap().raw().to_string()
    }

    /// A cube two units across.
    fn cube(&mut self, name: &str, at: DVec3) -> ObjectId {
        let id = self
            .doc
            .add_mesh_object(name, kreate_mesh::primitives::cube(2.0));
        self.doc.object_mut(id).unwrap().transform.translation = at;
        id
    }

    fn select(&mut self, ids: &[ObjectId]) {
        self.doc.selection.objects = ids.to_vec();
        self.doc.selection.active = ids.last().copied();
    }

    fn mesh(&self, id: ObjectId) -> &MeshData {
        let mesh = self.doc.object(id).unwrap().mesh().unwrap();
        self.doc.mesh(mesh).unwrap()
    }

    fn mesh_mut(&mut self, id: ObjectId) -> &mut MeshData {
        let mesh = self.doc.object(id).unwrap().mesh().unwrap();
        self.doc.mesh_mut(mesh).unwrap()
    }

    /// The slots of `id`'s mesh, and its one material when it has one.
    fn paint(&mut self, id: ObjectId, name: &str) -> MaterialId {
        let material = self.doc.add_material(Material {
            name: name.into(),
            ..Material::default()
        });
        let mesh = self.doc.object(id).unwrap().mesh().unwrap();
        self.doc.set_mesh_slots(mesh, vec![Some(material)]);
        material
    }

    /// The material each face of `id` shows.
    fn face_materials(&self, id: ObjectId) -> Vec<Option<MaterialId>> {
        let mesh = self.mesh(id);
        let layer = mesh.attributes().get_i32(names::MATERIAL_INDEX);
        (0..mesh.num_faces() as usize)
            .map(|f| {
                let slot = layer.map_or(0, |l| l[f]).max(0);
                self.doc.material_id_at(id, slot as usize)
            })
            .collect()
    }

    fn body(&self) -> ObjectId {
        self.doc
            .objects()
            .find(|(_, o)| !o.features.is_empty())
            .map(|(id, _)| id)
            .expect("a body")
    }
}

// --- a line that names one setting --------------------------------------------

/// The numbers in a debug print to within rounding: an angle written as Euler
/// and read back is the same angle.
fn rounded(text: &str) -> String {
    let is_number = |c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | 'e');
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain([' ']) {
        if is_number(c) {
            word.push(c);
            continue;
        }
        match word.parse::<f64>() {
            Ok(v) => out.push_str(&format!("{:.6}", if v.abs() < 5e-7 { 0.0 } else { v })),
            Err(_) => out.push_str(&word),
        }
        word.clear();
        out.push(c);
    }
    out
}

/// Everything the listed operators set, as text.
fn state(doc: &Document) -> String {
    let active = doc.selection.active;
    let object = active.and_then(|id| doc.object(id));
    let armature = active.and_then(|id| doc.armature_of(id)).map(|(_, a)| a);
    rounded(&format!(
        "{object:#?}\n{armature:#?}\n{:#?}\n{:#?}\n{:#?}",
        doc.render, doc.playback, doc.design.section
    ))
}

type Args = Vec<(&'static str, String)>;

fn call(op: &str, args: &Args) -> String {
    let args: Vec<String> = args.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{op}({})", args.join(", "))
}

fn nothing(_: &mut Bench) -> Args {
    Vec::new()
}

fn curve(b: &mut Bench) -> Args {
    b.run("object.add_curve(shape=\"path\")");
    Vec::new()
}

fn spline(b: &mut Bench) -> Args {
    curve(b);
    vec![("spline", "0".into())]
}

fn point(b: &mut Bench) -> Args {
    curve(b);
    vec![("spline", "0".into()), ("index", "1".into())]
}

fn follower(b: &mut Bench) -> Args {
    b.run(
        "object.add_curve(shape=\"path\")
         object.rename(name=\"Rail\")
         object.add_primitive(shape=\"cube\")
         object.follow_path(curve=\"Rail\")",
    );
    Vec::new()
}

fn shape_key(b: &mut Bench) -> Args {
    b.run("object.add_primitive(shape=\"cube\")\nobject.shape_key_add()");
    vec![("name", "\"Key 1\"".into())]
}

fn strip(b: &mut Bench) -> Args {
    b.run(
        "object.add_primitive(shape=\"cube\")
         anim.keyframe_insert(frame=1.0)
         anim.nla_push_down()",
    );
    vec![("index", "0".into())]
}

fn driven(b: &mut Bench) -> Args {
    b.run("object.add_primitive(shape=\"cube\")");
    let target = format!("\"{}/location/0\"", b.uid(b.active()));
    b.run(&format!("anim.driver_add(target={target})"));
    b.run(&format!("anim.driver_variable_add(target={target})"));
    vec![("target", target), ("variable", "0".into())]
}

fn armature(b: &mut Bench) -> Args {
    rig(b);
    Vec::new()
}

fn rig(b: &mut Bench) -> Args {
    b.run("object.add_armature()");
    let (id, _) = b.doc.armature_of(b.active()).unwrap();
    let bone = |name: &str, parent, z: f64| kreate_scene::armature::Bone {
        name: name.into(),
        parent,
        head: DVec3::new(0.0, 0.0, z),
        tail: DVec3::new(0.0, 0.0, z + 1.0),
        ..Default::default()
    };
    let a = b.doc.armature_mut(id).unwrap();
    a.add_bone(bone("Root", None, 0.0));
    a.add_bone(bone("Child", Some(0), 1.0));
    vec![("bone", "\"Child\"".into())]
}

fn ik(b: &mut Bench) -> Args {
    let at = rig(b);
    b.run("pose.ik_add(bone=\"Child\", target=\"Root\")");
    at
}

fn constrained(b: &mut Bench) -> Args {
    rig(b);
    b.run("pose.constraint_add(bone=\"Child\", target=\"Root\", kind=\"copy_scale\")");
    vec![("index", "0".into())]
}

/// A dimension's id, in a drawing of its own.
fn dimension(b: &mut Bench) -> u32 {
    b.run(
        "draft.new()
         draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))
         draft.dimension(kind=\"aligned\", refs=\"1\", value=0.05)",
    );
    let drawing = b.doc.object(b.active()).unwrap().drawing.clone().unwrap();
    let mut entities = drawing.entities.iter();
    entities
        .find(|e| matches!(e.kind, kreate_scene::drawing::EntityKind::Dimension(_)))
        .unwrap()
        .id
        .0
}

/// An operator, what it needs first, all its settings, and the one a second
/// line changes.
type Case = (
    &'static str,
    fn(&mut Bench) -> Args,
    &'static [(&'static str, &'static str)],
    (&'static str, &'static str),
);

const CASES: &[Case] = &[
    (
        "render.set_settings",
        nothing,
        &[
            ("width", "640"),
            ("height", "360"),
            ("samples", "64"),
            ("format", "\"exr\""),
            ("output", "\"out/a.exr\""),
            ("denoise", "False"),
            ("motion_blur", "True"),
            ("bounces", "5"),
            ("video_quality", "\"high\""),
            ("transparent_background", "True"),
        ],
        ("samples", "256"),
    ),
    (
        "scene.set_frame_range",
        nothing,
        &[("start", "10"), ("end", "90"), ("fps", "30.0")],
        ("end", "100"),
    ),
    (
        "scene.section_set",
        nothing,
        &[
            ("enabled", "True"),
            ("axis", "2"),
            ("offset", "0.3"),
            ("flip", "True"),
            ("cap", "False"),
        ],
        ("offset", "0.4"),
    ),
    (
        "curve.set",
        curve,
        &[
            ("resolution", "7"),
            ("bevel_depth", "0.1"),
            ("bevel_resolution", "5"),
            ("extrude", "0.2"),
            ("fill_caps", "False"),
            ("fill", "True"),
        ],
        ("bevel_depth", "0.3"),
    ),
    (
        "curve.point_set",
        point,
        &[
            ("position", "(1.0, 2.0, 3.0)"),
            ("left", "(0.0, 2.0, 3.0)"),
            ("right", "(2.0, 2.0, 3.0)"),
            ("radius", "0.5"),
            ("tilt", "0.25"),
        ],
        ("radius", "0.75"),
    ),
    (
        "curve.spline_set",
        spline,
        &[("kind", "\"nurbs\""), ("closed", "False")],
        ("closed", "True"),
    ),
    (
        "object.follow_path_set",
        follower,
        &[
            ("curve", "\"Rail\""),
            ("start", "5.0"),
            ("frames", "50.0"),
            ("offset", "0.25"),
            ("follow", "False"),
            ("cyclic", "True"),
        ],
        ("frames", "60.0"),
    ),
    (
        "object.shape_key_set",
        shape_key,
        &[("value", "0.7")],
        ("new_name", "\"Smile\""),
    ),
    (
        "anim.nla_strip_set",
        strip,
        &[
            ("start", "12.0"),
            ("scale", "2.0"),
            ("repeat", "3.0"),
            ("influence", "0.5"),
            ("extend", "\"nothing\""),
            ("mute", "False"),
            ("blend", "\"add\""),
            ("blend_in", "4.0"),
            ("blend_out", "5.0"),
        ],
        ("mute", "True"),
    ),
    (
        "anim.driver_variable_set",
        driven,
        &[
            ("name", "\"a\""),
            ("object", "\"1\""),
            ("property", "\"scale\""),
            ("index", "2"),
        ],
        ("name", "\"b\""),
    ),
    (
        "anim.driver_variable_set",
        driven,
        &[
            ("name", "\"a\""),
            ("object", "\"1\""),
            ("path", "\"shape:Smile\""),
            ("index", "0"),
        ],
        ("name", "\"b\""),
    ),
    (
        "armature.set_display",
        armature,
        &[("in_front", "True"), ("display", "\"octahedral\"")],
        ("display", "\"stick\""),
    ),
    (
        "armature.bone_set",
        rig,
        &[
            ("name", "\"Child\""),
            ("parent", "\"Root\""),
            ("connected", "False"),
            ("deform", "False"),
            ("head", "(0.0, 1.0, 1.0)"),
            ("tail", "(0.0, 1.0, 3.0)"),
            ("roll", "0.1"),
        ],
        ("roll", "0.2"),
    ),
    (
        "pose.set_bone",
        rig,
        &[
            ("location", "(0.1, 0.2, 0.3)"),
            ("rotation", "(0.4, 0.5, 0.6)"),
            ("scale", "(1.0, 2.0, 3.0)"),
        ],
        ("location", "(0.7, 0.2, 0.3)"),
    ),
    (
        "pose.ik_set",
        ik,
        &[
            ("target", "\"Root\""),
            ("chain", "1"),
            ("enabled", "False"),
            ("pole", "\"Root\""),
        ],
        ("chain", "3"),
    ),
    (
        "pose.constraint_set",
        constrained,
        &[
            ("kind", "\"limit_location\""),
            ("target", "\"Root\""),
            ("influence", "0.4"),
            ("enabled", "False"),
            ("min", "(-1.0, -2.0, -3.0)"),
            ("max", "(1.0, 2.0, 3.0)"),
        ],
        ("influence", "0.6"),
    ),
];

/// A script line changes what it names and leaves the rest: each operator
/// with its settings away from the defaults, then one of them changed by a
/// line that says nothing about the others.
#[test]
fn a_line_that_names_one_setting_leaves_the_others() {
    for (op, setup, settings, (name, value)) in CASES {
        // All of it set, then the one: or all of it set to that at once.
        let mut stepwise = Bench::new();
        let at = setup(&mut stepwise);
        let mut all = at.clone();
        all.extend(settings.iter().map(|(k, v)| (*k, v.to_string())));
        stepwise.run(&call(op, &all));
        let mut one = at;
        one.push((*name, value.to_string()));
        stepwise.run(&call(op, &one));

        let mut at_once = Bench::new();
        setup(&mut at_once);
        all.retain(|(k, _)| k != name);
        all.push((*name, value.to_string()));
        at_once.run(&call(op, &all));

        let (got, want) = (state(&stepwise.doc), state(&at_once.doc));
        let differs: Vec<_> = got
            .lines()
            .zip(want.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert!(
            got == want,
            "{op}({name}=…) reset something it was not told to: {differs:#?}"
        );
    }
}

/// A dimension only turned driving again holds the size it measures. Not in
/// the table: what a dimension drives and what it reads are not the same
/// setting set twice.
#[test]
fn a_dimension_turned_driving_keeps_its_size() {
    let mut b = Bench::new();
    let id = dimension(&mut b);
    let size = |b: &Bench| {
        let drawing = b.doc.object(b.active()).unwrap().drawing.clone().unwrap();
        let mut dims = drawing.entities.iter().filter_map(|e| match &e.kind {
            kreate_scene::drawing::EntityKind::Dimension(d) => Some((d.value, d.driving)),
            _ => None,
        });
        dims.next().unwrap()
    };
    b.run(&format!("draft.dimension_set(id={id}, driving=False)"));
    assert!((size(&b).0 - 0.05).abs() < 1e-9 && !size(&b).1);
    b.run(&format!("draft.dimension_set(id={id}, driving=True)"));
    assert!(
        (size(&b).0 - 0.05).abs() < 1e-9 && size(&b).1,
        "{:?}",
        size(&b)
    );
    // A size says to drive by it, as it always has.
    b.run(&format!("draft.dimension_set(id={id}, driving=False)"));
    b.run(&format!("draft.dimension_set(id={id}, value=0.06)"));
    assert_eq!(size(&b), (0.06, true));
}

/// Only the point given: its handles go with it, as they do when it is
/// dragged, and keep their reach.
#[test]
fn moving_a_curve_point_by_script_takes_its_handles_along() {
    let mut b = Bench::new();
    b.run("object.add_curve(shape=\"bezier\")");
    let point = |b: &Bench| {
        let o = b.doc.object(b.active()).unwrap();
        o.curve.as_ref().unwrap().splines[0].points[1]
    };
    let before = point(&b);
    b.run("curve.point_set(index=1, position=(5.0, 1.0, 0.0))");
    let after = point(&b);
    assert_eq!(after.position, DVec3::new(5.0, 1.0, 0.0));
    for (then, now) in [(before.left, after.left), (before.right, after.right)] {
        let (then, now) = (then - before.position, now - after.position);
        assert!(then.distance(now) < 1e-9, "{before:?} became {after:?}");
    }
}

/// A path for a camera is a list of places: smooth through them, or straight
/// from one to the next, and round again when it is closed.
#[test]
fn a_curve_goes_through_the_points_it_is_given() {
    let mut b = Bench::new();
    let points = "[(0, 0, 1), (2, 0, 1.5), (2, 3, 2), (0, 3, 1)]";
    for (more, passes, segments) in [
        ("", true, 3),
        (", closed=True", true, 4),
        (", shape=\"path\"", true, 3),
        (", shape=\"nurbs\"", false, 3),
    ] {
        b.run(&format!(
            "object.add_curve(points={points}, location=(0, 0, 1){more})"
        ));
        let o = b.doc.object(b.active()).unwrap();
        let curve = o.curve.as_ref().unwrap();
        assert_eq!(o.transform.translation, DVec3::Z, "{more}");
        assert_eq!(curve.splines[0].segment_count(), segments, "{more}");
        let (run, _) = curve.sampled().remove(0);
        let on_it = |p: DVec3| run.iter().any(|s| s.position.distance(p) < 1e-9);
        assert!(on_it(DVec3::new(0.0, 0.0, 1.0)), "{more}");
        assert_eq!(on_it(DVec3::new(2.0, 3.0, 2.0)), passes, "{more}");
    }
    for (line, why) in [
        ("points=[(0, 0, 1)]", "at least two"),
        ("points=[(0, 0, 1), (1, 0, 0)], closed=True", "three"),
        (
            "shape=\"circle\", points=[(0, 0, 1), (1, 0, 0)]",
            "no points",
        ),
    ] {
        let told = b.line(&format!("object.add_curve({line})"));
        let told = told.expect_err(line);
        assert!(told.contains(why), "{line}: {told}");
    }
}

// --- edge slide ----------------------------------------------------------------

/// A slide begins where the pointer is, at nothing yet: that is a start, and
/// not an operator with nothing to do.
#[test]
fn an_edge_slide_gesture_starts_at_zero() {
    let mut b = Bench::new();
    let id = b
        .doc
        .add_mesh_object("Grid", kreate_mesh::primitives::grid(4.0, 4, 4));
    b.select(&[id]);
    b.ctx.mode = Mode::EditMesh;
    let mesh = b.mesh(id);
    let row: Vec<u32> = (0..mesh.num_edges())
        .filter(|e| {
            let ends = mesh.edges()[*e as usize];
            ends.iter()
                .all(|v| mesh.positions()[*v as usize].y.abs() < 1e-4)
        })
        .collect();
    assert_eq!(row.len(), 4);
    b.run(&format!("mesh.select_set(mode=\"edge\", elements={row:?})"));
    let before = b.mesh(id).positions().to_vec();
    let at = |f: f64| {
        let mut p = PropertyMap::new();
        p.set("factor", PropertyValue::Float(f));
        p
    };
    let mut drag = b
        .history
        .begin_modal(
            &b.registry,
            &mut b.doc,
            None,
            &b.ctx,
            "mesh.edge_slide",
            &at(0.0),
        )
        .unwrap()
        .expect("the slide starts");
    assert_eq!(b.mesh(id).positions(), before, "and has moved nothing yet");
    b.history
        .update_modal(&b.registry, &mut b.doc, None, &b.ctx, &mut drag, &at(0.5))
        .unwrap();
    b.history.commit_modal(drag);
    assert_ne!(b.mesh(id).positions(), before);
}

// --- join and separate ---------------------------------------------------------

#[test]
fn joined_parts_keep_their_colours_and_share_the_slots_they_share() {
    let mut b = Bench::new();
    let red_cube = b.cube("Red", DVec3::ZERO);
    let also_blue = b.cube("AlsoBlue", DVec3::X * 4.0);
    let bare = b.cube("Bare", DVec3::X * 12.0);
    let blue_cube = b.cube("Blue", DVec3::X * 8.0);
    let red = b.paint(red_cube, "Red");
    let blue = b.paint(blue_cube, "Blue");
    // Blue by the object's own override, over a slot that says red.
    let mesh = b.doc.object(also_blue).unwrap().mesh().unwrap();
    b.doc.set_mesh_slots(mesh, vec![Some(red)]);
    b.doc
        .object_mut(also_blue)
        .unwrap()
        .material_overrides
        .push(Some(blue));
    b.select(&[red_cube, also_blue, bare, blue_cube]);
    b.run("object.join()");
    let shown = b.face_materials(blue_cube);
    assert_eq!(shown.len(), 24);
    let count = |m: Option<MaterialId>| shown.iter().filter(|s| **s == m).count();
    assert_eq!(count(Some(blue)), 12, "its own and the overridden one");
    assert_eq!(count(Some(red)), 6);
    assert_eq!(count(None), 6, "a part with no material stays without");
    let mesh = b.doc.object(blue_cube).unwrap().mesh().unwrap();
    assert_eq!(b.doc.mesh_slots(mesh).len(), 3, "no slot listed twice");
}

#[test]
fn joining_parts_without_materials_adds_no_slots() {
    let mut b = Bench::new();
    let one = b.cube("One", DVec3::ZERO);
    let two = b.cube("Two", DVec3::X * 4.0);
    b.select(&[one, two]);
    b.run("object.join()");
    let mesh = b.doc.object(two).unwrap().mesh().unwrap();
    assert!(b.doc.mesh_slots(mesh).is_empty());
}

#[test]
fn a_separated_part_keeps_its_colours() {
    let mut b = Bench::new();
    let cube = b.cube("Cube", DVec3::ZERO);
    let red = b.paint(cube, "Red");
    b.select(&[cube]);
    b.ctx.mode = Mode::EditMesh;
    b.run("mesh.select_set(mode=\"face\", elements=[0])\nmesh.separate()");
    let part = b.active();
    assert_ne!(part, cube);
    assert_eq!(b.face_materials(part), vec![Some(red)]);
}

// --- assemblies ------------------------------------------------------------------

/// The gap changed, and the mate taken off, are changed for the solver too.
#[test]
fn the_solver_follows_a_mate_that_is_edited_or_removed() {
    let mut b = Bench::new();
    let base = b.cube("Base", DVec3::ZERO);
    let lid = b.cube("Lid", DVec3::new(5.0, 0.0, 0.0));
    let (base_uid, lid_uid) = (b.uid(base), b.uid(lid));
    b.run(&format!(
        "object.mate(uid=\"{lid_uid}\", target=\"{base_uid}\", from=(5, 0, -1), \
         from_normal=(0, 0, -1), to=(0, 0, 1), to_normal=(0, 0, 1))"
    ));
    let height = |b: &Bench| b.doc.world_transform(lid).translation.z;
    assert!((height(&b) - 2.0).abs() < 1e-6);
    b.run(&format!("object.mate_set(uid=\"{lid_uid}\", offset=0.5)"));
    assert!((height(&b) - 2.5).abs() < 1e-6);
    b.line("assembly.solve()").unwrap();
    assert!((height(&b) - 2.5).abs() < 1e-4, "back at {}", height(&b));

    b.run(&format!("object.mate_set(uid=\"{lid_uid}\", remove=True)"));
    assert!(
        b.doc.design.assembly_mates.is_empty(),
        "nothing left to pull it"
    );
    b.history.undo(&mut b.doc);
    assert_eq!(b.doc.design.assembly_mates.len(), 1);
}

/// A joint takes over from the mates that put its part where it was.
#[test]
fn a_joint_leaves_no_mate_to_pull_its_part_away() {
    let mut b = Bench::new();
    let base = b.cube("Base", DVec3::ZERO);
    let lid = b.cube("Lid", DVec3::new(5.0, 0.0, 0.0));
    let (base_uid, lid_uid) = (b.uid(base), b.uid(lid));
    let faces = "from=(0, 0, 1), from_normal=(0, 0, -1), to=(0, 0, 1), to_normal=(0, 0, 1)";
    b.run(&format!(
        "object.mate(uid=\"{lid_uid}\", target=\"{base_uid}\", from=(5, 0, -1), \
         from_normal=(0, 0, -1), to=(0, 0, 1), to_normal=(0, 0, 1))\n\
         assembly.joint(uid=\"{lid_uid}\", target=\"{base_uid}\", {faces}, offset=0.25)"
    ));
    assert!(b.doc.object(lid).unwrap().mate.is_none());
    assert!(b.doc.design.assembly_mates.is_empty());
}

/// Each part ends as far out as its own place says, however deep it hangs.
#[test]
fn an_exploded_view_is_the_same_nested_or_not() {
    let places = [-6.0, 0.0, 9.0];
    let explode = |nested: bool| -> Vec<f64> {
        let mut b = Bench::new();
        let ids: Vec<_> = places
            .iter()
            .enumerate()
            .map(|(i, x)| b.cube(&format!("P{i}"), DVec3::X * *x))
            .collect();
        if nested {
            b.doc.set_parent(ids[1], Some(ids[0])).unwrap();
            b.doc.set_parent(ids[2], Some(ids[1])).unwrap();
        }
        b.run("assembly.explode(amount=1.0)");
        ids.iter()
            .map(|id| b.doc.world_transform(*id).translation.x)
            .collect()
    };
    let (flat, nested) = (explode(false), explode(true));
    for (a, n) in flat.iter().zip(&nested) {
        assert!((a - n).abs() < 1e-9, "{flat:?} but nested {nested:?}");
    }
}

// --- features on a plain mesh ------------------------------------------------------

/// Through all is through all of a thick mesh too.
#[test]
fn a_hole_through_a_plain_mesh_comes_out_the_other_side() {
    let mut b = Bench::new();
    let block = b.cube("Block", DVec3::ZERO);
    b.doc.cursor = DVec3::new(0.0, 0.0, 1.0);
    b.run(
        "draft.new(plane=3)
         draft.point(at=(0, 0, 0))
         feature.hole(diameter=0.5, through=True, target=\"Block\")",
    );
    let volume = kreate_mesh::measure::mass_properties(b.mesh(block), |p| p).volume;
    let want = 8.0 - std::f64::consts::PI * 0.25 * 0.25 * 2.0;
    assert!((volume - want).abs() < 0.02, "{volume} against {want}");
}

/// A cut with no profile to cut with is refused, not made into a new part.
#[test]
fn a_sweep_that_cannot_cut_says_so() {
    let mut b = Bench::new();
    b.cube("Block", DVec3::ZERO);
    let path = b.doc.add_mesh_object(
        "Path",
        MeshData::from_faces(vec![Vec3::ZERO, Vec3::new(0.5, 0.0, 0.0)], &[]),
    );
    b.doc.object_mut(path).unwrap().sketch_lines = vec![[0, 1]];
    b.select(&[path]);
    let objects = b.doc.object_count();
    let why = b
        .line("feature.sweep(operation=\"cut\", target=\"Block\")")
        .unwrap_err();
    assert!(why.contains("profile"), "{why}");
    assert_eq!(b.doc.object_count(), objects);
    // On its own it is still the round one.
    b.run("feature.sweep()");
    assert_eq!(b.doc.object_count(), objects + 1);
}

// --- placing and sizing ----------------------------------------------------------------

#[test]
fn a_body_is_placed_and_sized_by_what_it_shows() {
    let mut b = Bench::new();
    b.run(
        "draft.new()
         draft.rectangle(a=(0, 0, 0), b=(0.04, 0.02, 0))
         feature.extrude(seeds=[0.002, 0.002], distance=0.01)",
    );
    let body = b.body();
    let box_of = |b: &Bench| {
        let mesh = kreate_scene::modifier::shown_base(&b.doc, body).unwrap();
        let world = b.doc.world_transform(body);
        mesh.positions()
            .iter()
            .map(|p| world.transform_point3(p.as_dvec3()))
            .fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p), hi.max(p))
            })
    };
    b.select(&[body]);
    // Turned over, it hangs from its origin.
    b.run(
        "object.set_transform(location=(0.0, 0.0, 0.3), rotation=(3.141592653589793, 0.0, 0.0))
         object.place_on()",
    );
    let (lo, _) = box_of(&b);
    assert!(lo.z.abs() < 1e-6, "its bottom at {}", lo.z);
    b.run("object.set_dimensions(dimensions=(0.08, 0.0, 0.0))");
    let (lo, hi) = box_of(&b);
    assert!((hi.x - lo.x - 0.08).abs() < 1e-6, "{}", hi.x - lo.x);
}

#[test]
fn a_mirrored_object_is_resized_and_stays_mirrored() {
    let mut b = Bench::new();
    let cube = b.cube("Cube", DVec3::ZERO);
    b.doc.object_mut(cube).unwrap().transform.scale = DVec3::new(-1.0, 1.0, 1.0);
    b.select(&[cube]);
    b.run("object.set_dimensions(dimensions=(4.0, 6.0, 0.0))");
    assert_eq!(
        b.doc.object(cube).unwrap().transform.scale,
        DVec3::new(-2.0, 3.0, 1.0)
    );
}

/// Every selected object on the floor, a child too, whichever was selected
/// first.
#[test]
fn a_parent_and_its_child_both_land_on_the_floor() {
    for child_first in [true, false] {
        let mut b = Bench::new();
        let parent = b.cube("Parent", DVec3::new(0.0, 0.0, 5.0));
        let child = b.cube("Child", DVec3::new(4.0, 0.0, 9.0));
        b.doc.set_parent(child, Some(parent)).unwrap();
        b.select(&if child_first {
            [child, parent]
        } else {
            [parent, child]
        });
        b.run("object.place_on()");
        for id in [parent, child] {
            let z = b.doc.world_transform(id).translation.z;
            assert!((z - 1.0).abs() < 1e-9, "child first {child_first}: {z}");
        }
    }
}

// --- several meshes in edit mode, and holes ---------------------------------------------

/// A cube with its first face left out.
fn open_cube() -> MeshData {
    let whole = kreate_mesh::primitives::cube(2.0);
    let faces: Vec<Vec<u32>> = (1..whole.num_faces())
        .map(|f| whole.face_verts(f).to_vec())
        .collect();
    MeshData::from_faces(whole.positions().to_vec(), &faces)
}

#[test]
fn a_fill_leaves_the_objects_nothing_is_selected_in() {
    for other in [
        kreate_mesh::primitives::cube(2.0), // closed: nothing to fill
        open_cube(),                        // one hole, which nobody chose
    ] {
        let mut b = Bench::new();
        let holed = b.doc.add_mesh_object("Holed", open_cube());
        let faces = other.num_faces();
        let beside = b.doc.add_mesh_object("Beside", other);
        b.select(&[beside, holed]);
        b.ctx.mode = Mode::EditMesh;
        // The hole's own four edges.
        let bm = kreate_mesh::BMesh::from_mesh_data(b.mesh(holed));
        let open: Vec<[u32; 2]> = bm
            .edge_ids()
            .filter(|e| bm.edge_faces(*e).len() == 1)
            .filter_map(|e| bm.edge_verts(e))
            .map(|[a, c]| [a.index().min(c.index()), a.index().max(c.index())])
            .collect();
        let border: Vec<u32> = (0..b.mesh(holed).num_edges())
            .filter(|e| {
                let [p, q] = b.mesh(holed).edges()[*e as usize];
                open.contains(&[p.min(q), p.max(q)])
            })
            .collect();
        assert_eq!(border.len(), 4);
        kreate_mesh::selection::ensure_layers(b.mesh_mut(holed));
        for e in border {
            kreate_mesh::selection::set_selected(b.mesh_mut(holed), Domain::Edge, e, true);
        }
        b.run("mesh.fill()");
        assert_eq!(b.mesh(holed).num_faces(), 6);
        assert_eq!(b.mesh(beside).num_faces(), faces, "the other is untouched");
    }
}

/// Holes are capped in the same order every time: a later step that names a
/// face by its number has to find it there again on redo.
#[test]
fn a_repair_makes_the_same_faces_each_time() {
    // Several open boxes in one mesh, one hole each.
    let part = open_cube();
    let mut positions = Vec::new();
    let mut faces: Vec<Vec<u32>> = Vec::new();
    for i in 0..8 {
        let base = positions.len() as u32;
        let along = Vec3::X * (3.0 * i as f32);
        positions.extend(part.positions().iter().map(|p| *p + along));
        faces.extend(
            (0..part.num_faces()).map(|f| part.face_verts(f).iter().map(|v| v + base).collect()),
        );
    }
    let holed = MeshData::from_faces(positions, &faces);
    let repaired = || -> Vec<Vec<u32>> {
        let mut b = Bench::new();
        let id = b.doc.add_mesh_object("Boxes", holed.clone());
        b.select(&[id]);
        b.ctx.mode = Mode::EditMesh;
        b.run("mesh.repair_manifold()");
        let m = b.mesh(id);
        (0..m.num_faces())
            .map(|f| m.face_verts(f).to_vec())
            .collect()
    };
    let first = repaired();
    assert_eq!(first.len(), 48);
    for _ in 0..4 {
        assert_eq!(repaired(), first);
    }
}

// --- shape keys ---------------------------------------------------------------------------

/// A renamed key is still the one its driver moves.
#[test]
fn a_renamed_shape_key_keeps_its_driver() {
    let mut b = Bench::new();
    b.run("object.add_primitive(shape=\"cube\")\nobject.shape_key_add()");
    let id = b.active();
    b.run(&format!(
        "anim.driver_add(target=\"{}\", expression=\"0.5\")",
        kreate_ops::ops::driver::driver_target(
            b.doc.object_uid(id).unwrap().raw(),
            "shape:Key 1",
            0
        )
    ));
    b.run("object.shape_key_set(name=\"Key 1\", new_name=\"Grin\")");
    let o = b.doc.object(id).unwrap();
    assert_eq!(o.shape_keys[0].name, "Grin");
    assert_eq!(&*o.drivers[0].property, "shape:Grin");
    assert_eq!(o.active_shape.as_deref(), Some("Grin"));
    let layer = kreate_scene::shape::layer("Grin");
    assert!(b.mesh(id).attributes().get(&layer).is_some());
    // A name already taken is said, and changes nothing.
    b.run("object.shape_key_add()");
    let second = b.doc.object(id).unwrap().shape_keys[1].name.clone();
    let why = b.line(&format!(
        "object.shape_key_set(name=\"{second}\", new_name=\"Grin\")"
    ));
    assert!(why.unwrap_err().contains("Grin"));
    assert_eq!(b.doc.object(id).unwrap().shape_keys[1].name, second);
}

// --- importing ----------------------------------------------------------------------------

/// A file of `doc` beside the others of these tests, by the way a script
/// writes its path.
fn as_a_file(doc: &Document, name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("kreate-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.kreate"));
    let bytes = kreate_io::container::write(doc, &Default::default(), &[]).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().replace('\\', "/")
}

/// What a file brings is one thing by the name it is given: two parts hang
/// from an empty at their foot, and one part alone takes the name itself.
#[test]
fn what_is_imported_goes_by_one_name() {
    // Two cubes a metre across, side by side: 3 × 1 × 1, on the ground at x = 1.
    let mut file = Document::new();
    for (name, x) in [("Seat", 0.5), ("Back", 2.5)] {
        let id = file.add_mesh_object(name, kreate_mesh::primitives::cube(1.0));
        file.object_mut(id).unwrap().transform.translation = DVec3::new(x, 0.0, 0.5);
    }
    let pair = as_a_file(&file, "pair");
    let mut b = Bench::new();
    b.run(&format!(
        "object.import(path=\"{pair}\", name=\"Chair\", height=2, offset=(10, 0, 0))"
    ));
    let chair = b.active();
    let top = b.doc.object(chair).unwrap();
    assert_eq!(top.name, "Chair");
    // Twice as tall, about the file's origin, then moved: its foot's middle.
    assert_eq!(top.transform.translation, DVec3::new(13.0, 0.0, 0.0));
    let parts: Vec<ObjectId> = b.doc.selection.objects.clone();
    assert_eq!(parts.len(), 3, "all of it is selected");
    for id in parts.into_iter().filter(|id| *id != chair) {
        let part = b.doc.object(id).unwrap();
        assert_eq!(part.parent, Some(chair), "{}", part.name);
        let x = if part.name == "Seat" { 11.0 } else { 15.0 };
        let at = b.doc.world_transform(id).translation;
        assert!(
            (at - DVec3::new(x, 0.0, 1.0)).length() < 1e-9,
            "{} at {at}",
            part.name
        );
    }
    // Without a name, apart as the file has them.
    b.run(&format!("object.import(path=\"{pair}\")"));
    let apart: Vec<_> = b.doc.selection.objects.clone();
    assert_eq!(apart.len(), 2);
    assert!(apart
        .iter()
        .all(|id| b.doc.object(*id).unwrap().parent.is_none()));

    // One thing takes the name, numbered when another has it.
    let mut file = Document::new();
    let body = file.add_mesh_object("Object_4", kreate_mesh::primitives::cube(1.0));
    let knob = file.add_mesh_object("Object_5", kreate_mesh::primitives::cube(0.1));
    file.object_mut(knob).unwrap().parent = Some(body);
    let one = as_a_file(&file, "one");
    b.run(&format!("object.import(path=\"{one}\", name=\"Chair\")"));
    let top = b.doc.object(b.active()).unwrap();
    assert_eq!(
        top.name, "Chair.001",
        "what the other hangs from is the active one"
    );
    assert!(top.mesh().is_some(), "and no empty was put over it");
}

/// What a file moves by keys of its own plays where it was put, in the size
/// it was given.
#[test]
fn an_animated_import_plays_where_it_was_put() {
    let mut maker = Bench::new();
    maker.run(
        "object.add_primitive(shape=\"cube\", size=1)
         anim.keys_set(target=\"Cube/location/x\", frames=[1, 11], values=[0, 1], interpolation=\"linear\")",
    );
    let file = as_a_file(&maker.doc, "moving");
    let mut b = Bench::new();
    b.run(&format!(
        "object.import(path=\"{file}\", height=2, offset=(0, 5, 0))"
    ));
    let held = b.active();
    assert_eq!(b.doc.object(held).unwrap().name, "moving");
    let cube = b.doc.objects().find(|(_, o)| o.name == "Cube").unwrap().0;
    let at = |b: &mut Bench, frame: f64| {
        b.doc.playback.frame = frame;
        b.doc.animate(frame);
        b.doc.world_transform(cube).translation
    };
    let (first, last) = (at(&mut b, 1.0), at(&mut b, 11.0));
    assert!((first - DVec3::new(0.0, 5.0, first.z)).length() < 1e-9);
    assert!(
        (last - DVec3::new(2.0, 5.0, last.z)).length() < 1e-9,
        "{last}"
    );
}
