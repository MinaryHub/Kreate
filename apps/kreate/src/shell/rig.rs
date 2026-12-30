//! A skeleton's panels: how it is drawn, its groups of bones and its kept
//! poses, and what one bone of it is, does and is held by.

use egui::Ui;
use kreate_ops::{OperatorRegistry, PropertyMap};
use kreate_reflect::PropertyValue as V;
use kreate_scene::animation;
use kreate_scene::armature::{Armature, ConstraintKind, RigPart};
use kreate_scene::document::ObjectId;
use kreate_scene::{ActionId, Document};
use kreate_ui::context_menu::{menu_row, style_menu_popup};
use kreate_ui::KeyMark;

use super::{active_bone, field_menu_text, key_mark, send_edit, toggle_key, ShellState};

/// `anim.keyframe_insert_property`'s number for the object itself, whose
/// action the bones are keyed in.
const OBJECT: u32 = 2;

/// The words for the constraints, in `ConstraintKind::NAMES`' order.
const CONSTRAINTS: [&str; ConstraintKind::NAMES.len()] = [
    "constraint-copy-location",
    "constraint-copy-rotation",
    "constraint-copy-scale",
    "constraint-damped-track",
    "constraint-limit-rotation",
    "constraint-limit-location",
    "constraint-copy-transforms",
    "constraint-child-of",
];

/// What is being typed and chosen in these panels.
#[derive(Default)]
pub struct RigPanels {
    /// The name for the next kept pose.
    pose_name: String,
    /// How much of a kept pose is put on, less than all of it: 0 is all.
    pose_less: f64,
    pose_mirrored: bool,
    pose_selected: bool,
    /// The kept pose, or the group, that is being given another name, and
    /// the name so far.
    renaming_pose: Option<(String, String)>,
    renaming_group: Option<(String, String)>,
}

fn text(p: &mut PropertyMap, name: &'static str, value: &str) {
    p.set(name, V::Text(value.to_string()));
}

/// `bone` for an operator that takes several by name, or all that are
/// selected with it.
fn with_the_selected(doc: &Document, object: ObjectId, bone: &str) -> String {
    let selected = doc.object(object).is_some_and(|o| o.pose.is_selected(bone));
    match selected {
        true => String::new(),
        false => bone.to_string(),
    }
}

/// The Armature tab: how the skeleton is drawn, its groups and its poses.
pub(super) fn draw_armature_data(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    id: kreate_scene::ArmatureId,
) {
    let (Some(armature), Some(info)) = (doc.armature(id), registry.get("armature.set_display"))
    else {
        return;
    };
    // i18n-exempt: the datablock's name is the user's own text
    ui.strong(&armature.name);
    ui.separator();
    let mut params =
        kreate_reflect::OpParams::to_map(&kreate_ops::ops::armature::display_params(armature));
    let title = state.catalog.get("panel-viewport-display");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        if kreate_ui::property_editor::property_editor(
            ui,
            &state.catalog,
            info.id,
            info.schema,
            &mut params,
        ) {
            send_edit(state, "armature.set_display", params, false);
        }
    });
    draw_rig_sections(ui, state, armature);
}

/// The groups and the kept poses, wherever a rig is posed from.
pub(super) fn draw_rig_sections(ui: &mut Ui, state: &mut ShellState, armature: &Armature) {
    let title = state.catalog.get("panel-pose-library");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_pose_library(ui, state, armature);
    });
    let title = state.catalog.get("panel-bone-groups");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_bone_groups(ui, state, armature);
    });
}

/// One field of a row that is being given another name: `Some` when it is
/// done, with the name or without.
fn rename_field(ui: &mut Ui, name: &mut String) -> Option<Option<String>> {
    let edit = ui.add(egui::TextEdit::singleline(name).desired_width(120.0));
    if !edit.has_focus() && !edit.lost_focus() {
        edit.request_focus();
    }
    if !edit.lost_focus() {
        return None;
    }
    let kept = !ui.input(|i| i.key_pressed(egui::Key::Escape));
    let name = name.trim();
    Some((kept && !name.is_empty()).then(|| name.to_string()))
}

/// The poses kept with the skeleton: one is put on with a click.
fn draw_pose_library(ui: &mut Ui, state: &mut ShellState, armature: &Armature) {
    let t = |key: &str| state.catalog.get(key);
    let (hint, add, add_tip) = (
        t("pose-library-name"),
        t("pose-library-add"),
        t("op-pose-library-add-desc"),
    );
    let (blend, mirrored, selected) = (
        t("pose-library-blend"),
        t("pose-library-mirrored"),
        t("keys-only-selected"),
    );
    let (apply_tip, again, rename, remove, none) = (
        t("op-pose-library-apply-desc"),
        t("pose-library-again"),
        t("rig-rename"),
        t("modifier-remove-button"),
        t("pose-library-empty"),
    );
    ui.horizontal(|ui| {
        let words = egui::WidgetText::from(&add).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Button,
        );
        let spacing = ui.spacing();
        let button = words.size().x + 2.0 * spacing.button_padding.x + spacing.item_spacing.x;
        // A field is as wide as asked and its own margin on either side.
        let field = ui.available_width() - button - 10.0;
        let edit = egui::TextEdit::singleline(&mut state.rig.pose_name)
            .hint_text(hint)
            .desired_width(field.max(60.0));
        let edit = ui.add(edit);
        let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button(add).on_hover_text(add_tip).clicked() || entered {
            let mut p = PropertyMap::new();
            text(&mut p, "name", state.rig.pose_name.trim());
            state.queue.run("pose.library_add", p);
            state.rig.pose_name.clear();
        }
    });
    if armature.poses.is_empty() {
        ui.weak(none);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(blend);
        let mut percent = (1.0 - state.rig.pose_less) * 100.0;
        let slider = egui::DragValue::new(&mut percent)
            .range(0.0..=100.0)
            .suffix("%")
            .max_decimals(0);
        if ui.add(slider).changed() {
            state.rig.pose_less = 1.0 - percent / 100.0;
        }
        ui.checkbox(&mut state.rig.pose_mirrored, mirrored);
        ui.checkbox(&mut state.rig.pose_selected, selected);
    });
    for pose in &armature.poses {
        if let Some((of, name)) = &mut state.rig.renaming_pose {
            if *of == pose.name {
                if let Some(done) = rename_field(ui, name) {
                    if let Some(new) = done {
                        let mut p = PropertyMap::new();
                        text(&mut p, "name", &pose.name);
                        text(&mut p, "new_name", &new);
                        state.queue.run("pose.library_rename", p);
                    }
                    state.rig.renaming_pose = None;
                }
                continue;
            }
        }
        // i18n-exempt: the pose's name is the user's own text
        let button = egui::Button::new(&pose.name).min_size(egui::vec2(120.0, 0.0));
        let row = ui.add(button).on_hover_text(&apply_tip);
        let mut p = PropertyMap::new();
        text(&mut p, "name", &pose.name);
        if row.clicked() {
            let mut p = p.clone();
            p.set("blend", V::Float(1.0 - state.rig.pose_less));
            p.set("mirrored", V::Bool(state.rig.pose_mirrored));
            p.set("only_selected_bones", V::Bool(state.rig.pose_selected));
            state.queue.run("pose.library_apply", p);
        }
        row.context_menu(|ui| {
            style_menu_popup(ui, state.touch);
            if menu_row(ui, &again, "", true, true).clicked() {
                state.queue.run("pose.library_add", p.clone());
                ui.close();
            }
            if menu_row(ui, &rename, "", true, true).clicked() {
                state.rig.renaming_pose = Some((pose.name.clone(), pose.name.clone()));
                ui.close();
            }
            if menu_row(ui, &remove, "", true, true).clicked() {
                state.queue.run("pose.library_remove", p.clone());
                ui.close();
            }
        });
    }
}

/// The groups its bones are in: a colour, a name that selects them, and
/// whether they are seen.
fn draw_bone_groups(ui: &mut Ui, state: &mut ShellState, armature: &Armature) {
    let t = |key: &str| state.catalog.get(key);
    let (add, add_tip, none) = (
        t("bone-group-add"),
        t("op-armature-group-add-desc"),
        t("bone-group-empty"),
    );
    let (select_tip, seen_tip) = (t("bone-group-select-tip"), t("bone-group-seen-tip"));
    let (assign, leave, rename, remove) = (
        t("bone-group-assign"),
        t("bone-group-leave"),
        t("rig-rename"),
        t("modifier-remove-button"),
    );
    if ui.button(add).on_hover_text(add_tip).clicked() {
        state.queue.run("armature.group_add", PropertyMap::new());
    }
    if armature.groups.is_empty() {
        ui.weak(none);
        return;
    }
    for group in &armature.groups {
        let mut p = PropertyMap::new();
        text(&mut p, "name", &group.name);
        // All of it as it is, to change one thing of.
        let as_it_is = || {
            let mut p = p.clone();
            p.set("color", V::Vec3(group.color.map(f64::from)));
            p.set("visible", V::Bool(group.visible));
            p
        };
        ui.horizontal(|ui| {
            let mut color = group.color;
            if ui.color_edit_button_rgb(&mut color).changed() {
                let mut p = as_it_is();
                p.set("color", V::Vec3(color.map(f64::from)));
                let dragging = ui.input(|i| i.pointer.any_down());
                send_edit(state, "armature.group_set", p, dragging);
            }
            let mut seen = group.visible;
            if ui
                .checkbox(&mut seen, "")
                .on_hover_text(&seen_tip)
                .changed()
            {
                let mut p = as_it_is();
                p.set("visible", V::Bool(seen));
                state.queue.run("armature.group_set", p);
            }
            if let Some((of, name)) = &mut state.rig.renaming_group {
                if *of == group.name {
                    if let Some(done) = rename_field(ui, name) {
                        if let Some(new) = done {
                            let mut p = as_it_is();
                            text(&mut p, "new_name", &new);
                            state.queue.run("armature.group_set", p);
                        }
                        state.rig.renaming_group = None;
                    }
                    return;
                }
            }
            let count = armature
                .bones
                .iter()
                .filter(|b| b.group == group.name)
                .count();
            // i18n-exempt: the group's name is the user's own text
            let row = ui
                .button(format!("{} ({count})", group.name))
                .on_hover_text(&select_tip);
            if row.clicked() {
                let mut p = p.clone();
                p.set("extend", V::Bool(ui.input(|i| i.modifiers.shift)));
                state.queue.run("pose.select_group", p);
            }
            row.context_menu(|ui| {
                style_menu_popup(ui, state.touch);
                if menu_row(ui, &assign, "", true, true).clicked() {
                    state.queue.run("armature.group_assign", p.clone());
                    ui.close();
                }
                if menu_row(ui, &leave, "", true, true).clicked() {
                    // No name takes them out of the one they are in.
                    state.queue.run("armature.group_assign", PropertyMap::new());
                    ui.close();
                }
                if menu_row(ui, &rename, "", true, true).clicked() {
                    state.rig.renaming_group = Some((group.name.clone(), group.name.clone()));
                    ui.close();
                }
                if menu_row(ui, &remove, "", true, true).clicked() {
                    state.queue.run("armature.group_remove", p.clone());
                    ui.close();
                }
            });
        });
    }
}

/// The Bone tab: the active bone's pose, then the bone as built.
///
/// Both at once rather than one per mode: the pose is what an animator
/// changes, the rest is what a rigger changes, and seeing the one while
/// changing the other is how a person finds out which they meant.
pub(super) fn draw_bone_tab(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
) {
    let Some(object) = doc.selection.active else {
        return;
    };
    let Some((index, name)) = active_bone(doc, object) else {
        return;
    };
    // i18n-exempt: the bone's name is the user's own text
    ui.strong(&name);
    ui.separator();
    let title = state.catalog.get("panel-pose");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_pose_bone_fields(ui, state, doc, registry, object, &name);
    });
    let title = state.catalog.get("panel-bone-rest");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_rest_bone_fields(ui, state, doc, registry, object, index);
    });
    let title = state.catalog.get("panel-bone-ik");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_ik_fields(ui, state, doc, registry, object, &name);
    });
    let title = state.catalog.get("panel-bone-constraints");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_constraint_fields(ui, state, doc, registry, object, &name);
    });
    let title = state.catalog.get("panel-bone-look");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_bone_look(ui, state, doc, registry, object, index);
    });
}

/// The shape that stands for the bone while it is posed, and its group.
fn draw_bone_look(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    object: ObjectId,
    index: usize,
) {
    let (Some((_, armature)), Some(info)) =
        (doc.armature_of(object), registry.get("armature.bone_shape"))
    else {
        return;
    };
    let bone = &armature.bones[index];
    let bones = with_the_selected(doc, object, &bone.name);
    let mut p = PropertyMap::new();
    text(&mut p, "bones", &bones);
    p.set("shape", V::Enum(bone.shape.index()));
    p.set("size", V::Float(bone.shape_size));
    if kreate_ui::property_editor::property_editor_where(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        &mut p,
        |name| name != "bones",
    ) {
        let dragging = ui.input(|i| i.pointer.any_down());
        send_edit(state, info.id, p, dragging);
    }
    let mut group = bone.group.clone();
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("bone-group"));
        egui::ComboBox::from_id_salt(("bone-group", index))
            .selected_text(or_none(&group))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut group, String::new(), NONE);
                for g in &armature.groups {
                    ui.selectable_value(&mut group, g.name.clone(), g.name.as_str());
                }
            });
    });
    if group != bone.group {
        let mut p = PropertyMap::new();
        text(&mut p, "name", &group);
        text(&mut p, "bones", &bones);
        state.queue.run("armature.group_assign", p);
    }
}

/// What a list shows when nothing is chosen.
const NONE: &str = "\u{2014}";

fn or_none(name: &str) -> String {
    match name.is_empty() {
        true => NONE.to_string(),
        false => name.to_string(),
    }
}

/// A list of the other bones to choose one from.
fn bone_choice(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    armature: &Armature,
    without: &str,
    empty: bool,
    chosen: &mut String,
) -> egui::Response {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(or_none(chosen))
        .show_ui(ui, |ui| {
            if empty {
                ui.selectable_value(chosen, String::new(), NONE);
            }
            for b in armature.bones.iter().filter(|b| b.name != without) {
                ui.selectable_value(chosen, b.name.clone(), b.name.as_str());
            }
        })
        .response
}

/// The switch of what holds a bone, with the diamond that keys it.
fn draw_switch(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    action: Option<ActionId>,
    path: &str,
    label: &str,
    on: &mut bool,
) {
    ui.checkbox(on, label);
    let tip = state.catalog.get("key-property");
    if kreate_ui::key_diamond(ui, key_mark(doc, action, path))
        .on_hover_text(tip)
        .clicked()
    {
        toggle_key(state, doc, action, OBJECT, 0, path);
    }
}

/// The fields of what holds a bone, drawn from `op`'s schema, with a diamond
/// for how much of it is taken. Whether one was changed.
#[allow(clippy::too_many_arguments)]
fn draw_hold_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    action: Option<ActionId>,
    (op, path): (&str, &str),
    params: &mut PropertyMap,
    keep: impl Fn(&str) -> bool,
) -> bool {
    let Some(info) = registry.get(op) else {
        return false;
    };
    let words = field_menu_text(&state.catalog);
    let tip = state.catalog.get("key-property");
    let mark = |field: &str| (field == "influence").then(|| key_mark(doc, action, path));
    let out = kreate_ui::property_editor_full(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        params,
        keep,
        mark,
        &tip,
        |field| {
            Some(kreate_ui::FieldMenu {
                animatable: mark(field).is_some(),
                keyed_here: mark(field) == Some(KeyMark::Keyed),
                driven: Vec::new(),
                resettable: true,
            })
        },
        &words,
    );
    if out.keyed == Some("influence") {
        toggle_key(state, doc, action, OBJECT, 0, path);
    }
    let mut changed = out.changed;
    match out.action {
        Some((_, kreate_ui::FieldAction::InsertKey | kreate_ui::FieldAction::DeleteKey)) => {
            toggle_key(state, doc, action, OBJECT, 0, path);
        }
        Some((field, kreate_ui::FieldAction::Reset)) => {
            if let Some(default) = info.defaults().get(field).cloned() {
                params.set(field, default);
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

/// The bone's constraints, each drawn from the set operator's schema, and a
/// menu to add one.
fn draw_constraint_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    object: ObjectId,
    bone: &str,
) {
    let Some(o) = doc.object(object) else { return };
    let Some((_, armature)) = doc.armature_of(object) else {
        return;
    };
    ui.menu_button(state.catalog.get("op-pose-constraint-add"), |ui| {
        style_menu_popup(ui, state.touch);
        for (i, key) in CONSTRAINTS.iter().enumerate() {
            let label = state.catalog.get(key);
            if menu_row(ui, &label, "", true, true).clicked() {
                let mut p = PropertyMap::new();
                p.set("kind", V::Enum(i as u32));
                text(&mut p, "bone", bone);
                state.queue.run("pose.constraint_add", p);
                ui.close();
            }
        }
    });
    for (index, c) in o.pose.constraints.iter().enumerate() {
        if c.bone != bone {
            continue;
        }
        ui.separator();
        // By which of the bone's own it is, as its curves have it.
        let part = RigPart::Constraint(o.pose.own_index(index).unwrap_or(0));
        let path = |what| animation::rig_path(bone, part, what);
        let mut enabled = c.enabled;
        let mut target = c.target.clone();
        let mut onto = c.target_object;
        ui.horizontal(|ui| {
            let label = state.catalog.get(CONSTRAINTS[c.kind.index() as usize]);
            draw_switch(
                ui,
                state,
                doc,
                o.action,
                &path("enabled"),
                &label,
                &mut enabled,
            );
            if ui
                .small_button(state.catalog.get("modifier-remove-button"))
                .on_hover_text(state.catalog.get("op-pose-constraint-remove"))
                .clicked()
            {
                let mut p = PropertyMap::new();
                p.set("index", V::Int(index as i64));
                state.queue.run("pose.constraint_remove", p);
            }
        });
        if c.kind.has_target() {
            // A bone of its own rig, or something else in the scene: the
            // sword a hand holds, the hand of another figure.
            let own = state.catalog.get("constraint-own-rig");
            let name = |id| doc.object(id).map(|o| o.name.clone());
            let there = onto.and_then(|uid| doc.object_by_uid(uid));
            ui.horizontal(|ui| {
                ui.label(state.catalog.get("constraint-target-object"));
                egui::ComboBox::from_id_salt(("constraint-object", index))
                    .selected_text(there.and_then(name).unwrap_or(own.clone()))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut onto, None, own);
                        for (id, other) in doc.objects().filter(|(id, _)| *id != object) {
                            ui.selectable_value(&mut onto, doc.object_uid(id), &other.name);
                        }
                    });
            });
            let (of, without) = match there {
                Some(id) => (doc.armature_of(id).map(|(_, a)| a), ""),
                None => (Some(armature), bone),
            };
            if let Some(of) = of {
                ui.horizontal(|ui| {
                    ui.label(state.catalog.get("ik-target"));
                    let salt = ("constraint-target", index);
                    bone_choice(ui, salt, of, without, there.is_some(), &mut target);
                });
            }
        }
        let params = kreate_ops::ops::pose::constraint_params(index, c);
        let mut map = unkeyed(&params);
        let shown = |field: &str| {
            field == "influence" || (!c.kind.has_target() && matches!(field, "min" | "max"))
        };
        let changed = draw_hold_fields(
            ui,
            state,
            doc,
            registry,
            o.action,
            ("pose.constraint_set", &path("influence")),
            &mut map,
            shown,
        );
        let elsewhere = onto != c.target_object;
        if changed || elsewhere || enabled != c.enabled || target != c.target {
            // Another object's bones are other bones.
            if elsewhere {
                target.clear();
            }
            map.set("enabled", V::Bool(enabled));
            text(&mut map, "target", &target);
            let onto = onto.map(|u| u.raw().to_string());
            text(&mut map, "target_object", &onto.unwrap_or_default());
            let dragging = ui.input(|i| i.pointer.any_down());
            send_edit(state, "pose.constraint_set", map, dragging);
        }
    }
}

/// `params` for the application to say whether it is keyed: a panel that
/// says what it does not show would say that it is not.
fn unkeyed(params: &impl kreate_reflect::OpParams) -> PropertyMap {
    let mut map = params.to_map();
    map.unset("autokey");
    map.unset("key_frame");
    map
}

/// The bone's IK constraint: which bone it reaches for, how many bones turn,
/// whether it is on — or a button to give it one.
fn draw_ik_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    object: ObjectId,
    bone: &str,
) {
    let Some(o) = doc.object(object) else { return };
    let Some((_, armature)) = doc.armature_of(object) else {
        return;
    };
    let mut only_bone = PropertyMap::new();
    text(&mut only_bone, "bone", bone);
    let Some(ik) = o.pose.ik.iter().find(|c| c.bone == bone).cloned() else {
        if ui.button(state.catalog.get("op-pose-ik-add")).clicked() {
            state.queue.run("pose.ik_add", only_bone);
        }
        return;
    };
    let path = |what| animation::rig_path(bone, RigPart::Ik, what);
    let mut now = ik.clone();
    ui.horizontal(|ui| {
        let label = state.catalog.get("ik-enabled");
        let on = &mut now.enabled;
        draw_switch(ui, state, doc, o.action, &path("enabled"), &label, on);
        if ui
            .small_button(state.catalog.get("modifier-remove-button"))
            .on_hover_text(state.catalog.get("op-pose-ik-remove"))
            .clicked()
        {
            state.queue.run("pose.ik_remove", only_bone);
        }
    });
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("ik-target"));
        let salt = ("ik-target", bone);
        bone_choice(ui, salt, armature, bone, false, &mut now.target);
    });
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("ik-pole"));
        let salt = ("ik-pole", bone);
        bone_choice(ui, salt, armature, bone, true, &mut now.pole)
            .on_hover_text(state.catalog.get("ik-pole-desc"));
    });
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("ik-chain"));
        ui.add(egui::DragValue::new(&mut now.chain).range(0..=64))
            .on_hover_text(state.catalog.get("ik-chain-desc"));
    });
    let mut map = unkeyed(&kreate_ops::ops::pose::IkParams {
        bone: bone.to_string(),
        target: now.target.clone(),
        chain: now.chain,
        enabled: now.enabled,
        pole: now.pole.clone(),
        influence: now.influence,
        ..Default::default()
    });
    let changed = draw_hold_fields(
        ui,
        state,
        doc,
        registry,
        o.action,
        ("pose.ik_set", &path("influence")),
        &mut map,
        |field| field == "influence",
    );
    if changed || now != ik {
        let dragging = ui.input(|i| i.pointer.any_down());
        send_edit(state, "pose.ik_set", map, dragging);
    }
}

/// A bone's pose, with diamonds and the right-click menu: the Bone tab and
/// the sidebar in pose mode.
pub(super) fn draw_pose_bone_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    object: ObjectId,
    bone: &str,
) {
    let (Some(o), Some(info)) = (doc.object(object), registry.get("pose.set_bone")) else {
        return;
    };
    let euler = o.pose.is_euler(bone);
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("bone-rotation-mode"))
            .on_hover_text(state.catalog.get("op-pose-rotation-mode-desc"));
        for (mode, key) in [(0, "bone-quaternion"), (1, "bone-euler")] {
            let on = u32::from(euler) == mode;
            if ui.selectable_label(on, state.catalog.get(key)).clicked() && !on {
                let mut p = PropertyMap::new();
                text(&mut p, "bones", &with_the_selected(doc, object, bone));
                p.set("mode", V::Enum(mode));
                state.queue.run("pose.rotation_mode", p);
            }
        }
    });
    let mut params = unkeyed(&kreate_ops::ops::pose::pose_bone_params(&o.pose, bone));
    // The pose property a field drives, as its curve names it.
    let path = |field: &str| {
        let property = match field {
            "location" => "location",
            "rotation" if euler => "rotation_euler",
            "rotation" => "rotation_quaternion",
            "scale" => "scale",
            _ => return None,
        };
        Some(animation::bone_path(bone, property))
    };
    let words = field_menu_text(&state.catalog);
    let tip = state.catalog.get("key-property");
    let out = kreate_ui::property_editor_full(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        &mut params,
        |_| true,
        |field| path(field).map(|p| key_mark(doc, o.action, &p)),
        &tip,
        |field| {
            let p = path(field)?;
            Some(kreate_ui::FieldMenu {
                animatable: true,
                keyed_here: key_mark(doc, o.action, &p) == KeyMark::Keyed,
                driven: Vec::new(),
                resettable: true,
            })
        },
        &words,
    );
    if out.changed {
        let dragging = ui.ctx().input(|i| i.pointer.any_down());
        send_edit(state, "pose.set_bone", params.clone(), dragging);
    }
    if let Some(p) = out.keyed.and_then(path) {
        toggle_key(state, doc, o.action, OBJECT, 0, &p);
    }
    if let Some((field, action)) = out.action {
        match (action, path(field)) {
            (kreate_ui::FieldAction::InsertKey | kreate_ui::FieldAction::DeleteKey, Some(p)) => {
                toggle_key(state, doc, o.action, OBJECT, 0, &p);
            }
            (kreate_ui::FieldAction::Reset, _) => {
                if let Some(default) = info.defaults().get(field).cloned() {
                    params.set(field, default);
                    state.queue.run(info.id, params);
                }
            }
            _ => {}
        }
    }
}

/// A bone as built, with its parent picked from the armature's other bones:
/// the Bone tab and the sidebar in the skeleton's edit mode.
pub(super) fn draw_rest_bone_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    object: ObjectId,
    index: usize,
) {
    let (Some((_, armature)), Some(info)) =
        (doc.armature_of(object), registry.get("armature.bone_set"))
    else {
        return;
    };
    let Some(bone) = kreate_ops::ops::armature::bone_params(armature, index) else {
        return;
    };
    let mut params = kreate_reflect::OpParams::to_map(&bone);
    let mut changed = kreate_ui::property_editor::property_editor_where(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        &mut params,
        |name| name != "parent",
    );
    // The parent from a list, as Blender's is: every bone that would not make
    // a loop, and none.
    let none = state.catalog.get("drivers-none");
    let current = match bone.parent.is_empty() {
        true => none.clone(),
        false => bone.parent.clone(),
    };
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("bone-parent"));
        egui::ComboBox::from_id_salt(("bone-parent", index))
            .selected_text(current)
            .show_ui(ui, |ui| {
                let mut pick = |value: &str, shown: &str| {
                    if ui.selectable_label(bone.parent == value, shown).clicked()
                        && bone.parent != value
                    {
                        text(&mut params, "parent", value);
                        changed = true;
                    }
                };
                pick("", &none);
                for (i, b) in armature.bones.iter().enumerate() {
                    if !kreate_scene::armature::is_ancestor(armature, index, i) {
                        pick(&b.name, &b.name);
                    }
                }
            });
    });
    if changed {
        let dragging = ui.ctx().input(|i| i.pointer.any_down());
        send_edit(state, "armature.bone_set", params, dragging);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_constraint_there_is_has_its_name_in_its_place() {
        // The panel had six names for eight constraints, and a bone with one
        // of the other two took the window down.
        let catalog = super::super::load_catalog("en-US");
        for (key, name) in CONSTRAINTS.iter().zip(ConstraintKind::NAMES) {
            assert_eq!(*key, format!("constraint-{}", name.replace('_', "-")));
            assert!(catalog.has(key), "{key}");
        }
    }
}
