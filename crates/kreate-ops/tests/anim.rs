//! Keyframing through the operators, and the scene played back from them.

use kreate_math::DVec3;
use kreate_ops::operator::Context;
use kreate_ops::{History, OperatorRegistry, PropertyMap, PropertyValue};
use kreate_scene::document::{Object, ObjectData};
use kreate_scene::Document;

fn wired() -> (OperatorRegistry, History, Document, Context) {
    let mut registry = OperatorRegistry::new();
    kreate_ops::register_builtin(&mut registry);
    (
        registry,
        History::new(),
        Document::new(),
        Context::default(),
    )
}

fn key(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
    frame: f64,
) -> bool {
    let mut p = PropertyMap::new();
    p.set("frame", PropertyValue::Float(frame));
    let depth = history.entries().len();
    history
        .dispatch(registry, doc, ctx, "anim.keyframe_insert", &p)
        .expect("ran");
    history.entries().len() > depth
}

fn a_selected_empty(doc: &mut Document) -> kreate_scene::ObjectId {
    let id = doc.add_object(Object::new("Box", ObjectData::Empty));
    doc.selection.add(id);
    id
}

#[test]
fn two_keys_move_an_object_between_them() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    assert!(key(&registry, &mut history, &mut doc, &ctx, 1.0));
    doc.object_mut(id).unwrap().transform.translation = DVec3::new(10.0, 0.0, 0.0);
    assert!(key(&registry, &mut history, &mut doc, &ctx, 11.0));

    // The first key made an action, named after the object, and linked it.
    let action = doc
        .object(id)
        .unwrap()
        .action
        .expect("keying made an action");
    assert_eq!(doc.action(action).unwrap().name, "BoxAction");
    assert_eq!(doc.action(action).unwrap().key_frames(), vec![1.0, 11.0]);
    // Nine curves: three components of three properties.
    assert_eq!(doc.action(action).unwrap().curves.len(), 9);

    doc.animate(1.0);
    assert!(doc.object(id).unwrap().transform.translation.x.abs() < 1e-9);
    doc.animate(11.0);
    assert!((doc.object(id).unwrap().transform.translation.x - 10.0).abs() < 1e-9);
    doc.animate(6.0);
    let halfway = doc.object(id).unwrap().transform.translation.x;
    assert!(
        (halfway - 5.0).abs() < 1e-9,
        "eased motion is symmetric about the middle: {halfway}"
    );
    assert_eq!(doc.playback.frame, 6.0);
}

/// How far it turned about `about` from one whole frame to the next, all the
/// way from `first` to `last`; and the furthest it went back in one of them.
fn turned_about(
    doc: &mut Document,
    id: kreate_scene::ObjectId,
    about: DVec3,
    (first, last): (i32, i32),
) -> (f64, f64) {
    let (mut on, mut back) = (0.0, 0.0f64);
    doc.animate(first as f64);
    let mut before = doc.object(id).unwrap().transform.rotation;
    for frame in first + 1..=last {
        doc.animate(frame as f64);
        let now = doc.object(id).unwrap().transform.rotation;
        let mut step = now * before.inverse();
        if step.w < 0.0 {
            step = -step;
        }
        let step = step.to_scaled_axis().dot(about);
        on += step;
        back = back.max(-step);
        before = now;
    }
    (on, back)
}

#[test]
fn a_wheel_keyed_a_third_of_a_turn_at_a_time_rolls_on() {
    for (name, about) in [("x", DVec3::X), ("y", DVec3::Y), ("z", DVec3::Z)] {
        let (registry, mut history, mut doc, ctx) = wired();
        let id = a_selected_empty(&mut doc);
        key(&registry, &mut history, &mut doc, &ctx, 0.0);
        for frame in [10.0, 20.0, 30.0] {
            let line = format!("object.rotate(angle=120deg, axis=\"{name}\")");
            let ran = history.run_script(&registry, &mut doc, None, &ctx, &line);
            assert!(ran[0].result.is_ok(), "{ran:?}");
            key(&registry, &mut history, &mut doc, &ctx, frame);
        }
        let (on, back) = turned_about(&mut doc, id, about, (0, 30));
        assert!(
            (on - std::f64::consts::TAU).abs() < 1e-6 && back < 1e-6,
            "about {name} it went {on} on, and {back} back"
        );
    }
}

#[test]
fn a_whole_turn_typed_is_a_whole_turn_keyed() {
    for (axis, about) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
        let (registry, mut history, mut doc, ctx) = wired();
        let id = a_selected_empty(&mut doc);
        key(&registry, &mut history, &mut doc, &ctx, 0.0);
        let mut turn = [0, 0, 0];
        turn[axis] = 720;
        let [x, y, z] = turn;
        let line = format!("object.set_transform(rotation=({x}deg, {y}deg, {z}deg))");
        let ran = history.run_script(&registry, &mut doc, None, &ctx, &line);
        assert!(ran[0].result.is_ok(), "{ran:?}");
        key(&registry, &mut history, &mut doc, &ctx, 40.0);
        let (on, back) = turned_about(&mut doc, id, about, (0, 40));
        assert!(
            (on - 2.0 * std::f64::consts::TAU).abs() < 1e-6 && back < 1e-6,
            "about axis {axis} it went {on} on, and {back} back"
        );
    }
}

#[test]
fn undoing_the_first_key_takes_the_action_away_too() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    key(&registry, &mut history, &mut doc, &ctx, 1.0);
    assert!(history.undo(&mut doc));
    assert!(doc.object(id).unwrap().action.is_none());
    assert_eq!(doc.action_count(), 0, "the action outlived the undo");
}

#[test]
fn deleting_a_key_leaves_the_others_and_nothing_to_delete_is_a_cancel() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    key(&registry, &mut history, &mut doc, &ctx, 1.0);
    key(&registry, &mut history, &mut doc, &ctx, 20.0);
    let delete = |history: &mut History, doc: &mut Document, frame: f64| {
        let mut p = PropertyMap::new();
        p.set("frame", PropertyValue::Float(frame));
        let depth = history.entries().len();
        history
            .dispatch(&registry, doc, &ctx, "anim.keyframe_delete", &p)
            .expect("ran");
        history.entries().len() > depth
    };
    assert!(delete(&mut history, &mut doc, 20.0));
    let action = doc.object(id).unwrap().action.unwrap();
    assert_eq!(doc.action(action).unwrap().key_frames(), vec![1.0]);
    assert!(
        !delete(&mut history, &mut doc, 7.0),
        "a frame with no key left a step to undo"
    );
    // The last key gone: the curves go too, and the property is free again.
    assert!(delete(&mut history, &mut doc, 1.0));
    assert!(doc.action(action).unwrap().curves.is_empty());
}

#[test]
fn a_rotation_keyed_past_half_a_turn_plays_the_long_way_it_was_keyed() {
    // Euler curves, so two keys a full turn apart spin rather than stand still,
    // which is the reason rotation is keyed as angles and not a quaternion.
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    key(&registry, &mut history, &mut doc, &ctx, 1.0);
    let action = doc.object(id).unwrap().action.unwrap();
    doc.action_mut(action)
        .unwrap()
        .curve_mut("rotation_euler", 2)
        .insert(
            11.0,
            std::f64::consts::TAU,
            kreate_scene::animation::Interpolation::Linear,
        );
    doc.animate(6.0);
    let q = doc.object(id).unwrap().transform.rotation;
    // Halfway through a full turn about Z: facing backwards.
    assert!((q * DVec3::X - DVec3::NEG_X).length() < 1e-6, "{q:?}");
}

#[test]
fn keying_replays_from_the_history() {
    let (registry, mut history, mut doc, ctx) = wired();
    a_selected_empty(&mut doc);
    let start = doc.clone();
    key(&registry, &mut history, &mut doc, &ctx, 3.0);
    let script: String = history
        .entries()
        .iter()
        .map(|e| e.to_script_call())
        .collect::<Vec<_>>()
        .join("\n");
    let mut replay = start;
    let mut fresh = History::new();
    let outcomes = fresh.run_script(&registry, &mut replay, None, &ctx, &script);
    assert!(outcomes.iter().all(|o| o.result.is_ok()), "{script}");
    let frames = |d: &Document| d.actions().next().map(|(_, a)| a.key_frames());
    assert_eq!(frames(&doc), frames(&replay));
    assert_eq!(frames(&replay), Some(vec![3.0]));
}

// --- the dope sheet's edits --------------------------------------------------

fn run(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
    op: &str,
    params: &[(&'static str, PropertyValue)],
) -> bool {
    let mut p = PropertyMap::new();
    for (k, v) in params {
        p.set(k, v.clone());
    }
    let depth = history.entries().len();
    history.dispatch(registry, doc, ctx, op, &p).expect("ran");
    history.entries().len() > depth
}

/// A selected object keyed at 1, 10 and 20, with nothing selected in its keys.
fn keyed(
    registry: &OperatorRegistry,
    history: &mut History,
    doc: &mut Document,
    ctx: &Context,
) -> (kreate_scene::ObjectId, u64) {
    let id = a_selected_empty(doc);
    for f in [1.0, 10.0, 20.0] {
        key(registry, history, doc, ctx, f);
    }
    run(
        registry,
        history,
        doc,
        ctx,
        "anim.keys_select_all",
        &[("action", PropertyValue::Enum(1))],
    );
    let action = doc.object(id).unwrap().action.unwrap();
    (id, doc.action_uid(action).unwrap().raw())
}

fn selected_frames(doc: &Document, id: kreate_scene::ObjectId, property: &str) -> Vec<f64> {
    let action = doc.object(id).unwrap().action.unwrap();
    let mut out: Vec<f64> = doc
        .action(action)
        .unwrap()
        .curves
        .iter()
        .filter(|c| c.path.property.as_ref() == property)
        .flat_map(|c| c.keys.iter().filter(|k| k.selected).map(|k| k.frame))
        .collect();
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

#[test]
fn a_box_selects_its_rows_between_its_frames() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (id, uid) = keyed(&registry, &mut history, &mut doc, &ctx);
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_box",
        &[
            (
                "targets",
                PropertyValue::Text(kreate_ops::ops::anim::row_target(uid, Some("location")))
            ),
            ("frame_min", PropertyValue::Float(5.0)),
            ("frame_max", PropertyValue::Float(25.0)),
        ]
    ));
    assert_eq!(selected_frames(&doc, id, "location"), vec![10.0, 20.0]);
    assert!(selected_frames(&doc, id, "scale").is_empty());
    // A click without extend replaces; with extend it adds.
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_box",
        &[
            (
                "targets",
                PropertyValue::Text(kreate_ops::ops::anim::row_target(uid, None)),
            ),
            ("frame_min", PropertyValue::Float(0.5)),
            ("frame_max", PropertyValue::Float(1.5)),
            ("extend", PropertyValue::Bool(true)),
        ],
    );
    assert_eq!(selected_frames(&doc, id, "location"), vec![1.0, 10.0, 20.0]);
    assert_eq!(selected_frames(&doc, id, "scale"), vec![1.0]);
}

#[test]
fn moving_keys_moves_the_animation_and_undo_puts_them_back() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (id, uid) = keyed(&registry, &mut history, &mut doc, &ctx);
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_box",
        &[
            (
                "targets",
                PropertyValue::Text(kreate_ops::ops::anim::row_target(uid, None)),
            ),
            ("frame_min", PropertyValue::Float(20.0)),
            ("frame_max", PropertyValue::Float(20.0)),
        ],
    );
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_move",
        &[("offset", PropertyValue::Float(5.0))]
    ));
    let action = doc.object(id).unwrap().action.unwrap();
    assert_eq!(
        doc.action(action).unwrap().key_frames(),
        vec![1.0, 10.0, 25.0]
    );
    assert!(history.undo(&mut doc));
    assert_eq!(
        doc.action(action).unwrap().key_frames(),
        vec![1.0, 10.0, 20.0]
    );
    // Nothing selected: a move is a cancel.
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_all",
        &[("action", PropertyValue::Enum(1))],
    );
    assert!(!run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_move",
        &[("offset", PropertyValue::Float(5.0))]
    ));
}

#[test]
fn delete_and_interpolation_act_on_the_selection_only() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (id, uid) = keyed(&registry, &mut history, &mut doc, &ctx);
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_box",
        &[
            (
                "targets",
                PropertyValue::Text(kreate_ops::ops::anim::row_target(uid, None)),
            ),
            ("frame_min", PropertyValue::Float(1.0)),
            ("frame_max", PropertyValue::Float(1.0)),
        ],
    );
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_interpolation",
        &[("interpolation", PropertyValue::Enum(0))]
    ));
    let action = doc.object(id).unwrap().action.unwrap();
    for curve in &doc.action(action).unwrap().curves {
        assert_eq!(
            curve.keys[0].interpolation,
            kreate_scene::animation::Interpolation::Constant
        );
        assert_eq!(
            curve.keys[1].interpolation,
            kreate_scene::animation::Interpolation::Bezier
        );
    }
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_delete",
        &[]
    ));
    assert_eq!(doc.action(action).unwrap().key_frames(), vec![10.0, 20.0]);
    assert!(
        !run(
            &registry,
            &mut history,
            &mut doc,
            &ctx,
            "anim.keys_delete",
            &[]
        ),
        "nothing selected, yet a step"
    );
}

#[test]
fn a_new_key_is_selected_so_the_next_edit_acts_on_it() {
    let (registry, mut history, mut doc, ctx) = wired();
    let (id, _) = keyed(&registry, &mut history, &mut doc, &ctx);
    key(&registry, &mut history, &mut doc, &ctx, 30.0);
    assert_eq!(selected_frames(&doc, id, "location"), vec![30.0]);
}

// --- auto-keying --------------------------------------------------------------

#[test]
fn an_autokeyed_move_keys_its_location_in_the_same_step() {
    // The move and its key are one step: undo takes both, and the object is
    // neither moved nor keyed afterwards. A separate step would leave a moved,
    // unkeyed object that snaps back the next time the frame changes.
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    let depth = history.entries().len();
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "object.translate",
        &[
            ("translation", PropertyValue::Vec3([2.0, 0.0, 0.0])),
            ("autokey", PropertyValue::Bool(true)),
            ("key_frame", PropertyValue::Float(8.0)),
        ]
    ));
    assert_eq!(
        history.entries().len(),
        depth + 1,
        "the key was a step of its own"
    );
    let action = doc.object(id).unwrap().action.expect("the move keyed");
    let a = doc.action(action).unwrap();
    assert_eq!(a.key_frames(), vec![8.0]);
    assert!(
        a.curves
            .iter()
            .all(|c| c.path.property.as_ref() == "location"),
        "a move keyed more than location"
    );
    assert_eq!(a.curves[0].keys[0].value, 2.0);

    assert!(history.undo(&mut doc));
    assert!(doc.object(id).unwrap().action.is_none());
    assert_eq!(doc.object(id).unwrap().transform.translation.x, 0.0);
}

#[test]
fn a_rotation_keys_the_location_it_moved_too() {
    // Turning about a pivot that is not the object's origin moves it; keying
    // only the rotation would snap it back to where it stood.
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "object.rotate",
        &[
            ("angle", PropertyValue::Float(0.5)),
            ("autokey", PropertyValue::Bool(true)),
            ("key_frame", PropertyValue::Float(3.0)),
        ],
    );
    let action = doc.object(id).unwrap().action.unwrap();
    let mut properties: Vec<String> = doc
        .action(action)
        .unwrap()
        .curves
        .iter()
        .map(|c| c.path.property.to_string())
        .collect();
    properties.sort();
    properties.dedup();
    assert_eq!(
        properties,
        vec!["location".to_string(), "rotation_euler".to_string()]
    );
}

#[test]
fn without_autokey_a_move_keys_nothing_and_the_flag_is_kept_off_the_panels() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "object.translate",
        &[("translation", PropertyValue::Vec3([1.0, 0.0, 0.0]))],
    );
    assert!(doc.object(id).unwrap().action.is_none());
    // Recorded and replayed, never drawn: the schema says so.
    let info = registry.get("object.translate").unwrap();
    for name in ["autokey", "key_frame"] {
        let desc = info
            .schema
            .iter()
            .find(|d| d.name == name)
            .expect("a parameter");
        assert!(desc.hidden, "{name} would show in the adjust-last panel");
    }
    assert!(
        !info
            .schema
            .iter()
            .find(|d| d.name == "translation")
            .unwrap()
            .hidden
    );
}

// --- materials and lights -----------------------------------------------------

#[test]
fn a_materials_colour_and_a_lamps_brightness_play_between_their_keys() {
    let (registry, mut history, mut doc, ctx) = wired();
    let mesh = doc.add_mesh(kreate_mesh::primitives::cube(1.0));
    let material = doc.add_material(kreate_scene::Material {
        base_color: kreate_math::SceneRgb::new(1.0, 0.0, 0.0),
        ..Default::default()
    });
    doc.set_mesh_slots(mesh, vec![Some(material)]);
    let cube = doc.add_object(Object::new("Cube", ObjectData::Mesh(mesh)));
    doc.selection.add(cube);

    let key_property =
        |history: &mut History, doc: &mut Document, frame: f64, datablock: u32, property: &str| {
            run(
                &registry,
                history,
                doc,
                &ctx,
                "anim.keyframe_insert_property",
                &[
                    ("frame", PropertyValue::Float(frame)),
                    ("datablock", PropertyValue::Enum(datablock)),
                    ("property", PropertyValue::Text(property.to_string())),
                ],
            )
        };
    assert!(key_property(&mut history, &mut doc, 1.0, 0, "base_color"));
    doc.material_mut(material).unwrap().base_color = kreate_math::SceneRgb::new(0.0, 0.0, 1.0);
    assert!(key_property(&mut history, &mut doc, 11.0, 0, "base_color"));
    let action = doc
        .material(material)
        .unwrap()
        .action
        .expect("the material got an action");
    assert_eq!(
        doc.action(action).unwrap().animates,
        kreate_scene::DatablockKind::Material
    );
    doc.animate(1.0);
    assert_eq!(doc.material(material).unwrap().base_color.r, 1.0);
    doc.animate(11.0);
    assert_eq!(doc.material(material).unwrap().base_color.b, 1.0);
    // A misspelt property is refused, and leaves no action behind.
    assert!(!key_property(&mut history, &mut doc, 1.0, 0, "colour"));

    // A lamp, dimming.
    let light = doc.add_light(kreate_scene::Light::of_kind(
        "Bulb",
        kreate_scene::LightKind::BULB,
    ));
    let lamp = doc.add_object(Object::new("Lamp", ObjectData::Light(light)));
    doc.selection.clear();
    doc.selection.add(lamp);
    doc.light_mut(light).unwrap().intensity = 1000.0;
    assert!(key_property(&mut history, &mut doc, 1.0, 1, "intensity"));
    doc.light_mut(light).unwrap().intensity = 0.0;
    assert!(key_property(&mut history, &mut doc, 21.0, 1, "intensity"));
    doc.animate(11.0);
    let mid = doc.light(light).unwrap().intensity;
    assert!((mid - 500.0).abs() < 1e-6, "{mid}");
    // The lamp's action is on show in the dope sheet with the lamp selected.
    assert!(kreate_ops::ops::anim::shown_actions(&doc)
        .contains(&doc.light(light).unwrap().action.unwrap()));

    // And its key comes off again.
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keyframe_delete_property",
        &[
            ("frame", PropertyValue::Float(21.0)),
            ("datablock", PropertyValue::Enum(1)),
            ("property", PropertyValue::Text("intensity".into())),
        ]
    ));
    let action = doc.light(light).unwrap().action.unwrap();
    assert_eq!(doc.action(action).unwrap().key_frames(), vec![1.0]);
}

#[test]
fn a_script_line_mentions_autokeying_only_when_it_was_on() {
    let (registry, mut history, mut doc, ctx) = wired();
    a_selected_empty(&mut doc);
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "object.translate",
        &[("translation", PropertyValue::Vec3([1.0, 0.0, 0.0]))],
    );
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "object.translate",
        &[
            ("translation", PropertyValue::Vec3([1.0, 0.0, 0.0])),
            ("autokey", PropertyValue::Bool(true)),
            ("key_frame", PropertyValue::Float(8.0)),
        ],
    );
    let lines: Vec<String> = history
        .entries()
        .iter()
        .map(|e| e.to_script_call())
        .collect();
    assert!(!lines[0].contains("autokey"), "{}", lines[0]);
    assert!(
        lines[1].contains("autokey=True") && lines[1].contains("key_frame=8.0"),
        "{}",
        lines[1]
    );
    // And the quiet line still replays to the same thing: nothing keyed.
    let mut replay = Document::new();
    let id = a_selected_empty(&mut replay);
    let mut fresh = History::new();
    fresh.run_script(&registry, &mut replay, None, &ctx, &lines.join("\n"));
    let action = replay
        .object(id)
        .unwrap()
        .action
        .expect("the second line keyed");
    assert_eq!(replay.action(action).unwrap().key_frames(), vec![8.0]);
}

// --- the graph editor's edits ----------------------------------------------------

#[test]
fn a_region_selects_points_and_a_move_can_change_their_values() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    key(&registry, &mut history, &mut doc, &ctx, 1.0);
    doc.object_mut(id).unwrap().transform.translation.x = 4.0;
    key(&registry, &mut history, &mut doc, &ctx, 10.0);
    let action = doc.object(id).unwrap().action.unwrap();
    let uid = doc.action_uid(action).unwrap().raw();
    // Location X at frame 10 has value 4; Y and Z there are 0. A box over
    // values 3..5 on the X curve takes only that key.
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_region",
        &[
            (
                "targets",
                PropertyValue::Text(kreate_ops::ops::anim::curve_target(uid, "location", 0))
            ),
            ("frame_min", PropertyValue::Float(0.0)),
            ("frame_max", PropertyValue::Float(20.0)),
            ("value_min", PropertyValue::Float(3.0)),
            ("value_max", PropertyValue::Float(5.0)),
        ]
    ));
    let selected: Vec<(String, f64)> = doc
        .action(action)
        .unwrap()
        .curves
        .iter()
        .flat_map(|c| {
            c.keys.iter().filter(|k| k.selected).map(move |k| {
                (
                    format!("{}{}", c.path.property, c.path.index.unwrap()),
                    k.frame,
                )
            })
        })
        .collect();
    assert_eq!(selected, vec![("location0".to_string(), 10.0)]);

    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_move",
        &[("value", PropertyValue::Float(2.0))]
    ));
    doc.animate(10.0);
    assert!((doc.object(id).unwrap().transform.translation.x - 6.0).abs() < 1e-9);
}

#[test]
fn a_handle_can_be_set_by_hand_and_given_back_to_auto() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    key(&registry, &mut history, &mut doc, &ctx, 1.0);
    key(&registry, &mut history, &mut doc, &ctx, 11.0);
    let action = doc.object(id).unwrap().action.unwrap();
    let uid = doc.action_uid(action).unwrap().raw();
    let target = kreate_ops::ops::anim::curve_target(uid, "location", 2);
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.key_set_slope",
        &[
            ("target", PropertyValue::Text(target)),
            ("frame", PropertyValue::Float(1.0)),
            ("slope", PropertyValue::Float(0.5)),
        ]
    ));
    doc.animate(6.0);
    assert!(
        doc.object(id).unwrap().transform.translation.z > 0.5,
        "the handle did not bend the curve"
    );
    // Every key selected, then back to auto: the curve is flat again.
    run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_select_all",
        &[("action", PropertyValue::Enum(0))],
    );
    assert!(run(
        &registry,
        &mut history,
        &mut doc,
        &ctx,
        "anim.keys_handle_type",
        &[("kind", PropertyValue::Enum(0))]
    ));
    doc.animate(6.0);
    assert!(doc.object(id).unwrap().transform.translation.z.abs() < 1e-9);
}

#[test]
fn the_object_tab_diamond_keys_one_property_of_the_object() {
    let (registry, mut history, mut doc, ctx) = wired();
    let id = a_selected_empty(&mut doc);
    doc.object_mut(id).unwrap().transform.translation = DVec3::new(1.0, 2.0, 3.0);
    let mut p = PropertyMap::new();
    p.set("frame", PropertyValue::Float(5.0));
    p.set("datablock", PropertyValue::Enum(2));
    p.set("property", PropertyValue::Text("location".into()));
    history
        .dispatch(
            &registry,
            &mut doc,
            &ctx,
            "anim.keyframe_insert_property",
            &p,
        )
        .expect("ran");
    let action = doc
        .object(id)
        .unwrap()
        .action
        .expect("keying made the object's action");
    let a = doc.action(action).unwrap();
    assert_eq!(a.curves.len(), 3, "location only");
    assert_eq!(a.curves[1].keys[0].value, 2.0);
    history
        .dispatch(
            &registry,
            &mut doc,
            &ctx,
            "anim.keyframe_delete_property",
            &p,
        )
        .expect("ran");
    assert!(doc.action(action).unwrap().curves.is_empty());
}

// --- anim.keys_set: all the keys of one property, in one line ----------------

/// Runs `lines` on a scene of its own, one after another, and gives it back
/// with what the last one said when it failed.
fn after(lines: &str) -> (Document, Option<String>) {
    let (registry, mut history, mut doc, ctx) = wired();
    let done = history.run_script(&registry, &mut doc, None, &ctx, lines);
    let failed = done
        .iter()
        .find_map(|line| line.result.as_ref().err().map(|e| e.to_string()));
    (doc, failed)
}

fn named(doc: &Document, name: &str) -> kreate_scene::ObjectId {
    doc.objects().find(|(_, o)| o.name == name).expect(name).0
}

#[test]
fn a_property_is_keyed_whole_or_by_one_of_its_numbers() {
    let (mut doc, failed) = after(
        "object.add_primitive(shape=\"cube\")\n\
         object.rename(name=\"Ball\")\n\
         anim.keys_set(target=\"Ball/location\", frames=[0, 10], \
             values=[0, 0, 0, 1, 2, 3], interpolation=\"linear\")\n\
         anim.keys_set(target=\"Ball/location/z\", frames=[0, 5, 10], values=[1, 0, 1], \
             interpolation=\"constant\", extrapolation=\"cyclic\")\n\
         anim.keys_set(target=\"Ball/rotation/y\", frames=[0, 40], values=[0, 720deg], \
             interpolation=\"linear\", extrapolation=\"linear\")\n",
    );
    assert_eq!(failed, None);
    let ball = named(&doc, "Ball");
    doc.animate(5.0);
    let at = doc.object(ball).unwrap().transform.translation;
    // X and Y by the first line; Z by the second, which put all of its keys
    // in the place of the first one's.
    assert!((at - DVec3::new(0.5, 1.0, 0.0)).length() < 1e-9, "{at}");
    doc.animate(12.0);
    let z = doc.object(ball).unwrap().transform.translation.z;
    assert_eq!(z, 1.0, "it did not begin again after its last key");
    let (on, back) = turned_about(&mut doc, ball, DVec3::Y, (0, 60));
    assert!((on - 3.0 * std::f64::consts::TAU).abs() < 1e-6 && back < 1e-9);
}

#[test]
fn keys_that_are_there_stay_when_they_are_to() {
    let (doc, failed) = after(
        "object.add_primitive(shape=\"cube\")\n\
         object.rename(name=\"Ball\")\n\
         anim.keys_set(target=\"Ball/scale/x\", frames=[0, 10, 20], values=[1, 2, 3], \
             extrapolation=\"cyclic\")\n\
         anim.keys_set(target=\"Ball/scale/x\", frames=[10, 30], values=[5, 6], keep=True)\n",
    );
    assert_eq!(failed, None);
    let action = doc.object(named(&doc, "Ball")).unwrap().action.unwrap();
    let curve = &doc.action(action).unwrap().curves[0];
    let keys: Vec<(f64, f64)> = curve.keys.iter().map(|k| (k.frame, k.value)).collect();
    assert_eq!(keys, [(0.0, 1.0), (10.0, 5.0), (20.0, 3.0), (30.0, 6.0)]);
    assert_eq!(
        curve.extrapolation,
        kreate_scene::animation::Extrapolation::Cyclic,
        "adding keys took away how the curve goes on"
    );
}

#[test]
fn a_light_a_material_a_shape_and_a_bone_are_keyed_the_same_way() {
    let (mut doc, failed) = after(
        "object.add_primitive(shape=\"cube\")\n\
         object.rename(name=\"Face\")\n\
         object.shape_key_add(name=\"Basis\")\n\
         object.shape_key_add(name=\"Smile\")\n\
         anim.keys_set(target=\"Face/shape:Smile\", frames=[0, 10], values=[0, 1])\n\
         material.new(name=\"Oak\")\n\
         material.link(uid=\"Oak\")\n\
         anim.keys_set(target=\"Oak/base_color\", frames=[0, 10], values=[0, 0, 0, 1, 0.5, 0])\n\
         anim.keys_set(target=\"Face/roughness\", frames=[0, 10], values=[0.25, 0.75])\n\
         object.add_light(kind=\"point\")\n\
         object.rename(name=\"Lamp\")\n\
         anim.keys_set(target=\"Lamp/intensity\", frames=[0, 10], values=[0, 80])\n\
         object.add_armature(bone=\"Arm\")\n\
         object.rename(name=\"Rig\")\n\
         anim.keys_set(target=\"Rig/Arm/rotation\", frames=[0, 10, 20], \
             values=[0, 0, 0, 90deg, 0, 0, 180deg, 0, 0])\n\
         anim.keys_set(target=\"Rig/Arm/location/y\", frames=[0], values=[0.5])\n",
    );
    assert_eq!(failed, None);
    doc.animate(10.0);
    let face = doc.object(named(&doc, "Face")).unwrap();
    assert_eq!(face.shape_keys.last().unwrap().value, 1.0);
    let oak = doc.materials().find(|(_, m)| m.name == "Oak").unwrap().1;
    // A swatch, as every colour of a line is: half as bright to the eye is a
    // fifth of the light.
    assert!(
        (oak.base_color.g - 0.214).abs() < 1e-3,
        "{:?}",
        oak.base_color
    );
    assert!((oak.roughness - 0.75).abs() < 1e-6);
    let lamp = doc
        .lights()
        .find(|(_, l)| l.name.contains("oint"))
        .or(doc.lights().next());
    assert_eq!(lamp.unwrap().1.intensity, 80.0);
    let rig = doc.object(named(&doc, "Rig")).unwrap();
    let arm = rig.pose.transform("Arm");
    let quarter = kreate_math::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
    assert!(arm.rotation.dot(quarter).abs() > 1.0 - 1e-12);
    assert_eq!(arm.translation.y, 0.5);
}

#[test]
fn a_line_of_keys_that_cannot_be_says_why_and_leaves_nothing() {
    let scene = "object.add_primitive(shape=\"cube\")\nobject.rename(name=\"Ball\")\n";
    for (line, why) in [
        (
            "target=\"Ball/location/z\", frames=[0, 10], values=[1]",
            "wants 2 numbers",
        ),
        (
            "target=\"Ball/location\", frames=[0, 10], values=[1, 2]",
            "wants 6 numbers",
        ),
        ("target=\"Bal/location/z\", frames=[0], values=[1]", "Ball"),
        (
            "target=\"Ball/postion/z\", frames=[0], values=[1]",
            "location, rotation",
        ),
        (
            "target=\"Ball/location/w\", frames=[0], values=[1]",
            "x, y and z",
        ),
        (
            "target=\"Ball\", frames=[0], values=[1]",
            "`target` says what",
        ),
        (
            "target=\"Ball/location/z\", frames=[4, 4], values=[1, 2]",
            "there twice",
        ),
        ("target=\"Ball/location/z\"", "`frames` says when"),
        (
            "target=\"Ball/roughness\", frames=[0], values=[1]",
            "no material yet",
        ),
    ] {
        let (doc, failed) = after(&format!("{scene}anim.keys_set({line})\n"));
        let failed = failed.unwrap_or_default();
        assert!(failed.contains(why), "{line}: {failed:?}, and no {why:?}");
        assert_eq!(doc.action_count(), 0, "{line} left an action behind");
    }
}
