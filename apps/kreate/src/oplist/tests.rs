use super::*;

fn registry() -> OperatorRegistry {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    registry
}

/// An assistant is told what every operator does, by the interface's own
/// description or by a note here — and by one of them, for the two not to say
/// different things.
#[test]
fn every_operator_is_described_once() {
    let registry = registry();
    let catalog = crate::shell::load_catalog("en-US");
    for info in registry.iter() {
        let shown = catalog.has(&kreate_ui::command_info::description_key(info.id));
        assert_ne!(
            shown,
            notes::of(info.id).is_some(),
            "{}: described in the interface: {shown}",
            info.id
        );
    }
    for pair in notes::NOTES.windows(2) {
        assert!(pair[0].0 < pair[1].0, "{} is out of order", pair[1].0);
    }
    for (id, _) in notes::NOTES {
        assert!(registry.get(id).is_some(), "{id} is no operator");
    }
}

/// What the listing gives as an operator's line is one that a script takes.
#[test]
fn every_call_can_be_written_as_it_is_given() {
    let registry = registry();
    for info in registry.iter().filter(|i| !i.keeps) {
        let call = Entry::Operator(info).call(false);
        kreate_ops::script::parse_call(&registry, &format!("kreate.ops.{call}"))
            .unwrap_or_else(|e| panic!("{call}: {e}"));
    }
}

#[test]
fn a_few_are_told_in_full_and_many_by_name() {
    let registry = registry();
    let one = listing(&registry, "object.add_primitive");
    let all = one["operators"].as_array().unwrap();
    assert_eq!(all.len(), 1);
    let call = all[0]["call"].as_str().unwrap();
    assert!(
        call.starts_with("kreate.ops.object.add_primitive(shape='cube', size=0.5, "),
        "{call}"
    );
    let shape = all[0]["params"][0].as_str().unwrap();
    assert!(shape.contains("|cylinder|"), "{shape}");

    // What the line of one that keeps what it is not told leaves out.
    let one = listing(&registry, "kreate.ops.material.set_properties");
    let call = one["operators"][0]["call"].as_str().unwrap();
    assert!(
        call.contains("(slot=0, material, color, metallic, "),
        "{call}"
    );

    let family = listing(&registry, "mesh.");
    let lines = family["operators"].as_array().unwrap();
    assert!(lines.len() > 40, "{}", lines.len());
    assert!(lines.iter().all(|l| l.is_string()));

    let all = listing(&registry, "");
    let mesh = all["families"]["mesh"].as_str().unwrap();
    assert!(mesh.split(' ').any(|n| n == "bevel"), "{mesh}");
    assert!(all["families"]["image"].as_str().unwrap().contains("open"));
}

/// A person's hundred sliders are told by their names, and what else there is
/// to it as ever.
#[test]
fn a_hundred_sliders_are_told_together() {
    let registry = registry();
    let told = listing(&registry, "object.add_human");
    let one = &told["operators"][0];
    let call = one["call"].as_str().unwrap();
    assert!(call.contains("age="), "{call}");
    assert!(!call.contains("nose_width"), "{call}");
    let params: Vec<&str> = one["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(params.iter().any(|p| p.starts_with("age (1 to 90)")));
    let both_ways = params.iter().find(|p| p.starts_with("and -1.5 to 1.5"));
    assert!(both_ways.is_some_and(|p| p.contains(", nose_width, ")));
}

/// An answer that is too long for the client is put aside in a file that not
/// every one of them can read.
#[test]
fn no_answer_is_longer_than_an_assistant_is_shown() {
    let registry = registry();
    let long = |v: &Value| v.to_string().chars().count();
    let all = listing(&registry, "");
    assert!(long(&all) < 9_000, "{}", long(&all));
    for family in all["families"].as_object().unwrap().keys() {
        let told = listing(&registry, &format!("{family}."));
        assert!(long(&told) < 30_000, "{family}: {}", long(&told));
    }
    for info in registry.iter() {
        let told = listing(&registry, info.id);
        assert!(long(&told) < 9_000, "{}: {}", info.id, long(&told));
    }
}

#[test]
fn words_find_the_operator_that_is_meant() {
    let registry = registry();
    let texts = texts(&registry);
    for (words, wanted) in [
        ("구멍", "feature.hole"),
        ("구멍을 뚫기", "feature.hole"),
        ("mirror", "object.modifier_set_mirror"),
        ("fillet", "feature.round"),
        ("round the edges", "feature.round"),
        ("bevel edges", "mesh.bevel"),
        ("cylinder", "object.add_primitive"),
        ("subtract one mesh from another", "object.boolean"),
        ("duplicate", "object.duplicate"),
        ("point the camera at something", "object.look_at"),
        ("window in a wall", "object.add_window"),
        ("stairs", "object.add_stairs"),
        ("texture from noise", "image.generate"),
        ("open an image file", "image.open"),
        ("switch to edit mode", "object.mode_set"),
        ("keyframe", "anim.keyframe_insert"),
        ("inverse kinematics", "pose.ik_set"),
        ("array of copies", "object.modifier_set_array"),
        ("pipe along a path", "object.add_sweep"),
        ("object.add_gear", "object.add_gear"),
        ("material color", "material.set_properties"),
    ] {
        let found = ranked(&registry, texts, words);
        let first: Vec<&str> = found.iter().take(6).map(|(_, e)| e.id()).collect();
        assert!(first.contains(&wanted), "{words}: {first:?}");
    }
    assert!(ranked(&registry, texts, "zzzz-nothing").is_empty());
}

#[test]
fn a_comment_is_told_without_what_is_for_the_source() {
    let doc = "How long. See [`Other::thing`] on why. **Never** below `x`, e.g. at zero. It is §2.2 that says so.";
    assert_eq!(plain(doc), "How long. Never below x, e.g. at zero.");
    assert_eq!(shortened("One. Two. Three.", 9), "One. Two.");
    let reasons = "Which slot. A parameter rather than document state. Blender keeps it.";
    assert_eq!(plain(reasons), "Which slot.");
    let long = shortened("this goes on and on without a stop to be seen", 16);
    assert_eq!(long, "this goes on…");
    assert_eq!(shortened("", 5), "");
}
