//! The parts a workshop buys are the size their standards say, whole, and
//! with the CAD kernel there, cylinders and cones in a STEP file.

use std::sync::Arc;

use kreate_io::step_scene;
use kreate_mesh::measure::mass_properties;
use kreate_mesh::MeshData;

use kreate_ops::script::{objects_called, take_apart};
use kreate_ops::{Context, History, OpResult, OperatorRegistry, PropertyKind};
use kreate_scene::feature::exact;
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::{Document, ObjectId};

/// The scene these lines make, or what the first that fails says.
fn run(script: &str) -> Result<Document, String> {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut history = History::new();
    let mut doc = Document::new();
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let told = |why: String| format!("{line}: {why}");
        let apart = take_apart(&registry, line).map_err(|e| told(e.to_string()))?;
        if !apart.objects.is_empty() {
            let objects = objects_called(&doc, &apart.objects).expect(line);
            doc.selection.active = objects.last().copied();
            doc.selection.objects = objects;
        }
        let done = history.run_line(&registry, &mut doc, None, &Context::default(), &apart);
        match done.map_err(|e| told(e.to_string()))?.0 {
            OpResult::Finished => {}
            other => return Err(told(format!("{other:?}"))),
        }
    }
    Ok(doc)
}

/// Every object that is a part to look at, as it looks.
fn shown(doc: &Document) -> Vec<(ObjectId, Arc<MeshData>)> {
    let mut cache = ModifierCache::new();
    doc.objects()
        .filter(|(_, o)| o.visible)
        .filter_map(|(id, _)| Some((id, cache.evaluated(doc, id, &EvalCtx::still())?)))
        .filter(|(_, m)| m.num_faces() > 0)
        .collect()
}

fn volume(mesh: &MeshData) -> f64 {
    mass_properties(mesh, |p| p).volume
}

/// The one part a line makes: its name, how much there is of it in cubic
/// millimetres and how far it goes each way.
#[track_caller]
fn part(line: &str) -> (String, f64, [f64; 3]) {
    let doc = run(line).unwrap_or_else(|why| panic!("{why}"));
    let parts = shown(&doc);
    let [(id, mesh)] = &parts[..] else {
        panic!("{line}: {} parts", parts.len())
    };
    assert!(mesh.validate().is_empty(), "{line}");
    let size = mesh.bounds().size().as_dvec3() * 1e3;
    in_step(&doc, line);
    let name = doc.object(*id).unwrap().name.clone();
    (name, volume(mesh) * 1e9, size.to_array())
}

/// What a scene's STEP file says, with every part of it exact: with the
/// kernel, that file; without, nothing.
#[track_caller]
fn in_step(doc: &Document, what: &str) -> Option<String> {
    let parts = shown(doc);
    let out = step_scene::write(doc, &parts, false, "test", 1e-3);
    if !exact::enabled() {
        assert!(out.is_none(), "{what}");
        return None;
    }
    let out = out.unwrap_or_else(|| panic!("{what}: nothing exact"));
    assert_eq!((out.exact, out.faceted), (parts.len(), 0), "{what}");
    Some(out.text)
}

#[track_caller]
fn near(a: f64, b: f64, slack: f64, what: &str) {
    assert!((a - b).abs() <= slack, "{what}: {a}, and {b} was wanted");
}

#[test]
fn a_screw_has_its_standards_sizes_and_its_name() {
    // The head's diameter, all of its length, and what is in the name.
    for (kind, name, across, long) in [
        ("cap_screw", "ISO 4762 M6x20", 10.0, 26.0),
        ("countersunk_screw", "ISO 10642 M6x20", 11.36, 20.0),
        ("button_screw", "ISO 7380-1 M6x20", 10.5, 23.3),
        ("set_screw_flat", "ISO 4026 M6x20", 6.0, 20.0),
        ("set_screw_cone", "ISO 4027 M6x20", 6.0, 20.0),
        ("set_screw_dog", "ISO 4028 M6x20", 6.0, 20.0),
        ("set_screw_cup", "ISO 4029 M6x20", 6.0, 20.0),
    ] {
        for thread in [false, true] {
            let line = format!(
                r#"object.add_fastener(kind="{kind}", size="M6", length=20mm, thread={thread})"#
            );
            let (called, volume, size) = part(&line);
            assert_eq!(called, name);
            near(size[0], across, 0.12, &line);
            near(size[2], long, 0.12, &line);
            assert!(volume > 300.0 && volume < 1500.0, "{line}: {volume}");
        }
    }
    // One no standard has in that size is refused, and why is said.
    let small = run(r#"object.add_fastener(kind="set_screw_dog", size="M6", length=2mm)"#);
    let why = small.expect_err("too short for its point and its socket");
    assert!(why.contains("ISO 4028") || why.contains("mm"), "{why}");
}

#[test]
fn every_size_there_is_can_be_made() {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    let mut lines = Vec::new();
    for (op, param, also) in [
        ("object.add_pin", "size", r#", kind="parallel""#),
        ("object.add_retaining_ring", "shaft", ""),
        ("object.add_retaining_ring", "bore", r#", kind="bore""#),
        ("object.add_frame_profile", "size", ""),
    ] {
        let schema = registry.get(op).expect(op).schema;
        let of = schema.iter().find(|p| p.name == param).expect(param);
        let PropertyKind::Enum { variants } = of.kind else {
            panic!("{op} {param}")
        };
        for size in variants.iter() {
            lines.push(format!(r#"{op}({param}="{size}"{also})"#));
        }
    }
    assert_eq!(lines.len(), 14 + 35 + 32 + 8);
    for line in lines {
        let (_, volume, size) = part(&line);
        assert!(volume > 0.1 && size[2] > 0.3, "{line}: {volume} {size:?}");
    }
}

#[test]
fn pins_rings_and_profiles_are_called_what_they_are_ordered_by() {
    let (name, volume, size) = part(r#"object.add_pin(size="8", length=30mm)"#);
    assert_eq!(name, "ISO 8734 8x30");
    near(size[0], 8.0, 0.02, &name);
    near(size[2], 30.0, 1e-3, &name);
    near(volume, std::f64::consts::PI * 16.0 * 30.0, 45.0, &name);

    let (name, _, size) = part(r#"object.add_retaining_ring(shaft="20")"#);
    assert_eq!(name, "DIN 471 20x1.2");
    near(size[2], 1.2, 1e-3, &name);
    assert!(size[0] > 22.0 && size[0] < 29.0, "{size:?}");
    let (name, _, size) = part(r#"object.add_retaining_ring(kind="bore", bore="20")"#);
    assert_eq!(name, "DIN 472 20x1");
    near(size[0], 21.0, 0.5, &name);

    let (name, volume, size) = part("object.add_o_ring(inside=20mm, thickness=2.62mm)");
    assert_eq!(name, "O-ring 20x2.62");
    near(size[0], 25.24, 0.02, &name);
    let round = std::f64::consts::PI.powi(2) * 22.62 * 1.31f64.powi(2);
    near(volume, round, 0.03 * round, &name);

    let (name, _, size) = part(r#"object.add_frame_profile(size="40x80_slot_8", length=500mm)"#);
    assert_eq!(name, "Profile 40x80 slot 8 L500");
    for (is, wanted) in size.into_iter().zip([40.0, 80.0, 500.0]) {
        near(is, wanted, 1e-2, &name);
    }
}

/// What turns with a shaft, and what it turns in.
#[test]
fn drive_parts_are_exact_in_a_step_file() {
    for line in [
        r#"object.add_fastener(kind="hex_bolt", size="M8", length=30mm)"#,
        r#"object.add_fastener(kind="nut", size="M8")"#,
        r#"object.add_fastener(kind="washer", size="M8")"#,
        "object.add_bearing()",
        "object.add_shaft(diameter=20mm, length=100mm)",
        "object.add_shaft(diameter=20mm, length=100mm, keyway=true, key_length=30mm, with_key=true)",
        "object.add_pulley()",
        "object.add_sprocket()",
    ] {
        let doc = run(line).unwrap_or_else(|why| panic!("{why}"));
        if let Some(text) = in_step(&doc, line) {
            assert!(text.contains("CYLINDRICAL_SURFACE"), "{line}");
        }
    }
    // Balls are spheres.
    let doc = run("object.add_bearing()").unwrap();
    if let Some(text) = in_step(&doc, "a bearing") {
        assert!(text.contains("SPHERICAL_SURFACE"));
    }
}

/// A shaft with a hole across it, drilled as a modifier.
#[test]
fn a_hole_in_a_bought_part_is_a_hole_in_the_step_file() {
    let shaft = "object.add_shaft(diameter=20mm, length=100mm)";
    let plain = run(shaft).unwrap_or_else(|why| panic!("{why}"));
    let name = plain.objects().next().expect("it").1.name.clone();
    let doc = run(&format!(
        r#"{shaft}
        object.hole(target="{name}", size="M6", location=(0, 0, 100mm), through=false, depth=30mm)"#
    ))
    .unwrap_or_else(|why| panic!("{why}"));
    let count = |doc: &Document| {
        in_step(doc, "a shaft").map(|text| text.matches("CYLINDRICAL_SURFACE").count())
    };
    if let (Some(before), Some(after)) = (count(&plain), count(&doc)) {
        assert!(
            after > before,
            "{before} cylinders, and {after} with a hole"
        );
    }
}
