//! The panels an animator keys in: the timeline, the dope sheet and the graph
//! editor. Each is drawn by `kreate_ui` from a view made here, and what it
//! asks for goes out as the operators that do it.

use egui::Ui;
use kreate_i18n::Catalog;
use kreate_ops::ops::anim::{self, BonesOnShow};
use kreate_ops::PropertyMap;
use kreate_reflect::PropertyValue as V;
use kreate_scene::animation::{self, FCurve};
use kreate_scene::armature::RigPart;
use kreate_scene::{ActionId, Document};
use kreate_ui::dope_sheet::{SheetKey, SheetRow};
use kreate_ui::graph_editor::{GraphCurve, GraphKey, Side, REACH};
use kreate_ui::keying::{KeyText, Way};

use super::{send_edit, Labels, ShellState};

/// The words for how a key travels, in the order `Interpolation::ALL` has
/// them, and for which end an easing is at, in `Easing::ALL`'s.
const KINDS: [&str; 13] = [
    "interp-constant",
    "interp-linear",
    "interp-bezier",
    "interp-sine",
    "interp-quad",
    "interp-cubic",
    "interp-quart",
    "interp-quint",
    "interp-expo",
    "interp-circ",
    "interp-back",
    "interp-bounce",
    "interp-elastic",
];
const ENDS: [&str; 4] = ["easing-auto", "easing-in", "easing-out", "easing-in-out"];

fn key_text(catalog: &Catalog) -> KeyText {
    let all = |keys: &[&str]| keys.iter().map(|k| catalog.get(k)).collect();
    KeyText {
        interpolation: catalog.get("sheet-interpolation"),
        kinds: all(&KINDS),
        easing: catalog.get("sheet-easing"),
        ends: all(&ENDS),
        duplicate: catalog.get("op-anim-keys-duplicate"),
        delete: catalog.get("op-anim-keys-delete"),
        copy: catalog.get("keys-copy"),
        paste: catalog.get("op-anim-keys-paste"),
        paste_mirrored: catalog.get("keys-paste-mirrored"),
        scale: catalog.get("op-anim-keys-scale"),
        only_selected: catalog.get("keys-only-selected"),
        only_selected_tip: catalog.get("keys-only-selected-tip"),
    }
}

/// The timeline, turning what the pointer asks for into the application's
/// clock actions — the same ones the keys and the menus reach.
pub(super) fn draw_timeline(
    ui: &mut Ui,
    state: &mut ShellState,
    area: kreate_ui::AreaId,
    l: &Labels,
) {
    use kreate_ui::timeline::TimelineEdit as E;
    let t = |key: &str| state.catalog.get(key);
    let text = kreate_ui::timeline::TimelineText {
        play: l.time_play.clone(),
        pause: l.time_pause.clone(),
        jump_start: l.time_jump_start.clone(),
        jump_end: l.time_jump_end.clone(),
        start: l.time_start.clone(),
        end: l.time_end.clone(),
        fps: t("timeline-fps"),
        autokey: l.time_autokey.clone(),
        preview: t("timeline-preview"),
        preview_tip: t("op-scene-set-preview-range-desc"),
        tween: t("op-anim-tween"),
        tween_tip: t("op-anim-tween-desc"),
        tween_modes: ["tween-between", "tween-relax", "tween-push"]
            .map(t)
            .to_vec(),
        preview_from: t("timeline-preview-from"),
        preview_to: t("timeline-preview-to"),
        preview_off: t("timeline-preview-off"),
        add_sound: t("sound-add"),
        add_marker: l.marker_add.clone(),
        bind_camera: l.marker_bind_camera.clone(),
        rename_marker: l.marker_rename.clone(),
        remove_marker: l.marker_remove.clone(),
    };
    let view = state.timeline.clone();
    let mut panel = state.timeline_views.remove(&area).unwrap_or_default();
    let edits = kreate_ui::timeline::timeline(ui, &view, &mut panel, &text);
    state.timeline_views.insert(area, panel);
    for edit in edits {
        let mut p = PropertyMap::new();
        let id = match edit {
            E::SetFps(fps) => {
                p.set("start", V::Int(view.start as i64));
                p.set("end", V::Int(view.end as i64));
                p.set("fps", V::Float(fps));
                state.queue.run("scene.set_frame_range", p);
                continue;
            }
            E::SetPreview(range) => {
                p.set("on", V::Bool(range.is_some()));
                if let Some((start, end)) = range {
                    p.set("start", V::Int(start as i64));
                    p.set("end", V::Int(end as i64));
                }
                let dragging = ui.input(|i| i.pointer.any_down());
                send_edit(state, "scene.set_preview_range", p, dragging);
                continue;
            }
            // One step however long the slider is held: the pose follows it.
            E::Tween { factor, mode } => {
                p.set("factor", V::Float(factor));
                p.set("mode", V::Enum(mode));
                let dragging = ui.input(|i| i.pointer.any_down());
                send_edit(state, "anim.tween", p, dragging);
                continue;
            }
            E::AddSound => {
                state.queue.push(kreate_ui::Command::AddSound);
                continue;
            }
            E::SetFrame(frame) => {
                p.set("frame", V::Float(frame));
                "time.set_frame"
            }
            E::TogglePlay => "time.play",
            E::JumpStart => "time.jump",
            E::JumpEnd => {
                p.set("to_end", V::Bool(true));
                "time.jump"
            }
            E::SetRange { start, end } => {
                p.set("start", V::Int(start as i64));
                p.set("end", V::Int(end as i64));
                "time.set_range"
            }
            E::ToggleAutokey => "time.toggle_autokey",
            // Without a frame, the clock's, filled in by the application.
            E::AddMarker => "marker.add",
            E::BindCamera { frame } => {
                if let Some(frame) = frame {
                    p.set("frame", V::Float(frame as f64));
                }
                "marker.camera_bind"
            }
            E::RemoveMarker { frame } => {
                if let Some(frame) = frame {
                    p.set("frame", V::Float(frame as f64));
                }
                "marker.remove"
            }
            E::MoveMarker { from, to } => {
                p.set("frame", V::Float(from as f64));
                p.set("to", V::Float(to as f64));
                "marker.move"
            }
            E::RenameMarker { frame, name } => {
                p.set("frame", V::Float(frame as f64));
                p.set("name", V::Text(name));
                "marker.rename"
            }
        };
        state.queue.dispatch(id, p);
    }
}

/// How the first selected of the keys on show travels.
fn way_of<'a>(curves: impl Iterator<Item = &'a FCurve>) -> Option<Way> {
    let key = curves.flat_map(|c| &c.keys).find(|k| k.selected)?;
    Some((key.interpolation.index(), key.easing.index()))
}

/// Each action on show with its owner's name and those of its curves that
/// are: all of them, or with `only` the selected bones'.
fn on_show(doc: &Document, only: bool) -> Vec<(ActionId, String, Vec<&FCurve>)> {
    let bones = match only {
        true => BonesOnShow::of(doc),
        false => BonesOnShow::default(),
    };
    let actions = anim::shown_actions(doc).into_iter();
    actions
        .filter_map(|id| {
            let action = doc.action(id)?;
            let owner = owner_name(doc, id).unwrap_or_else(|| action.name.clone());
            let curves = action.curves.iter();
            let curves = curves.filter(|c| bones.has(id, &c.path.property));
            Some((id, owner, curves.collect()))
        })
        .collect()
}

/// The curves the graph editor shows, sampled to be drawn.
fn graph_curves(doc: &Document, catalog: &Catalog, only: bool) -> Vec<GraphCurve> {
    let p = doc.playback;
    let mut curves = Vec::new();
    for (id, owner, shown) in on_show(doc, only) {
        let (Some(action), Some(uid)) = (doc.action(id), doc.action_uid(id)) else {
            continue;
        };
        for curve in shown {
            let (Some(index), Some(first), Some(last)) =
                (curve.path.index, curve.keys.first(), curve.keys.last())
            else {
                continue;
            };
            let property = curve.path.property.as_ref();
            let described = animation::describe(action.animates, property);
            let count = described.map(|d| d.components).unwrap_or(1);
            let is_color = described.is_some_and(|d| d.kind == kreate_reflect::PropertyKind::Color);
            // Which of the axes it is of, for its colour and its letter. A
            // quaternion's W is of none, and its X, Y and Z come after it.
            let (axis, letters) = match (count, index) {
                (4, 0) => (None, ["W"; 3]),
                (4, i) => (Some(i as usize - 1), ["X", "Y", "Z"]),
                (1, _) => (None, [""; 3]),
                (_, i) if is_color => (Some(i as usize), ["R", "G", "B"]),
                (_, i) => (Some(i as usize), ["X", "Y", "Z"]),
            };
            // X red, Y green, Z blue, as the axes everywhere else are; a
            // colour's R, G and B the same, and a single number white.
            let color = match axis {
                None => egui::Color32::from_gray(210),
                Some(0) => egui::Color32::from_rgb(0xe0, 0x5a, 0x5a),
                Some(1) => egui::Color32::from_rgb(0x7c, 0xc4, 0x4c),
                Some(_) => egui::Color32::from_rgb(0x5a, 0x8c, 0xe0),
            };
            let letter = letters.get(axis.unwrap_or(0)).copied().unwrap_or("");
            let channel = channel_label(catalog, property);
            // Sampled over the range and the keys, with room either side, at
            // most a thousand points: enough to draw, not a thousand per frame
            // of a long scene.
            let from = first.frame.min(p.start as f64) - 20.0;
            let to = last.frame.max(p.end as f64) + 20.0;
            let step = ((to - from) / 1000.0).max(0.25);
            let mut samples = Vec::new();
            let mut f = from;
            while f <= to {
                if let Some(v) = curve.evaluate(f) {
                    samples.push([f, v]);
                }
                f += step;
            }
            let keys = curve.keys.iter().enumerate();
            let keys = keys.map(|(i, k)| GraphKey {
                frame: k.frame,
                value: k.value,
                selected: k.selected,
                slope: curve.slope_out(i),
                slope_in: curve.slope_in(i),
                before: i
                    .checked_sub(1)
                    .map(|j| k.frame - curve.keys[j].frame)
                    .unwrap_or(10.0),
                after: curve
                    .keys
                    .get(i + 1)
                    .map(|n| n.frame - k.frame)
                    .unwrap_or(10.0),
                reach_in: k.reach_in.unwrap_or(REACH),
                reach: k.reach.unwrap_or(REACH),
            });
            curves.push(GraphCurve {
                // i18n-exempt: the owner's name is the user's own text
                label: format!("{owner}: {channel} {letter}"),
                // By the number the curve has itself, which is what the
                // operators know it by.
                target: anim::curve_target(uid.raw(), property, index),
                color,
                keys: keys.collect(),
                samples,
            });
        }
    }
    curves
}

/// The graph editor, over the curves of every action the dope sheet shows.
pub(super) fn draw_graph_editor(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    area: kreate_ui::AreaId,
    l: &Labels,
) {
    use kreate_ui::graph_editor::GraphEdit as E;
    let only = state.only_selected_bones();
    let p = doc.playback;
    let view = kreate_ui::graph_editor::GraphView {
        curves: graph_curves(doc, &state.catalog, only),
        frame: p.frame,
        start: p.start,
        end: p.end,
        only_selected: state.posing.then_some(state.keys_only_selected),
        way: way_of(on_show(doc, only).into_iter().flat_map(|(_, _, c)| c)),
    };
    let text = kreate_ui::graph_editor::GraphText {
        empty: l.sheet_empty.clone(),
        keys: key_text(&state.catalog),
        constant: l.interp_constant.clone(),
        linear: l.interp_linear.clone(),
        handles_tip: state.catalog.get("graph-handles-tip"),
        handles: l.graph_handles.clone(),
        auto: l.handle_auto.clone(),
        flat: l.handle_flat.clone(),
        extrapolation: state.catalog.get("graph-extrapolation"),
        cyclic: state.catalog.get("extrapolation-cyclic"),
    };
    let mut panel = state.graph_views.remove(&area).unwrap_or_default();
    let edits = kreate_ui::graph_editor::graph_editor(ui, &view, &mut panel, &text);
    state.graph_views.insert(area, panel);
    for edit in edits {
        let mut p = PropertyMap::new();
        match edit {
            E::Select {
                targets,
                frames,
                values,
                extend,
            } => {
                p.set("targets", V::Text(targets.join(" ")));
                p.set("frame_min", V::Float(frames.0));
                p.set("frame_max", V::Float(frames.1));
                p.set("value_min", V::Float(values.0));
                p.set("value_max", V::Float(values.1));
                p.set("extend", V::Bool(extend));
                state.queue.run("anim.keys_select_region", p);
            }
            E::SelectAll(action) => {
                p.set("action", V::Enum(action));
                state.queue.run("anim.keys_select_all", p);
            }
            E::Move { frames, value } => {
                p.set("offset", V::Float(frames));
                p.set("value", V::Float(value));
                state.queue.run("anim.keys_move", p);
            }
            E::Scale { time, size, about } => {
                p.set("time", V::Float(time));
                p.set("size", V::Float(size));
                p.set("about", V::Float(about));
                state.queue.run("anim.keys_scale", p);
            }
            E::Delete => state.queue.run("anim.keys_delete", p),
            E::Copy => copy_keys(ui, state, doc),
            E::Paste { text, mirrored } => paste_keys(state, text, mirrored),
            E::OnlySelected(on) => state.keys_only_selected = on,
            E::Interpolation(way) => set_way(state, way),
            E::HandleType(kind) => {
                p.set("kind", V::Enum(kind));
                state.queue.run("anim.keys_handle_type", p);
            }
            E::Extrapolation(mode) => {
                p.set("extrapolation", V::Enum(mode));
                state.queue.run("anim.keys_extrapolation", p);
            }
            E::Smooth => state.queue.run("anim.keys_smooth", p),
            E::Bake => state.queue.run("anim.keys_bake", p),
            E::SetSlope {
                target,
                frame,
                slope,
                side,
                reach,
            } => {
                p.set("target", V::Text(target));
                p.set("frame", V::Float(frame));
                p.set("slope", V::Float(slope));
                p.set(
                    "side",
                    V::Enum(match side {
                        None => 0,
                        Some(Side::Out) => 1,
                        Some(Side::In) => 2,
                    }),
                );
                if let Some(reach) = reach {
                    p.set("reach", V::Float(reach));
                }
                state.queue.run("anim.key_set_slope", p);
            }
            E::SetFrame(frame) => {
                p.set("frame", V::Float(frame));
                state.queue.dispatch("time.set_frame", p);
            }
        }
    }
}

/// The selected keys travel this way from here on.
fn set_way(state: &mut ShellState, (kind, easing): Way) {
    let mut p = PropertyMap::new();
    p.set("interpolation", V::Enum(kind));
    p.set("easing", V::Enum(easing));
    state.queue.run("anim.keys_interpolation", p);
}

/// Copies the selected keys: for this window, and to the system's clipboard
/// for another one.
fn copy_keys(ui: &Ui, state: &mut ShellState, doc: &Document) {
    let only = state.only_selected_bones();
    let Some((text, count)) = kreate_ops::ops::keys_copy::copied(doc, only) else {
        let none = state.catalog.get("keys-copy-none");
        state.say(&none);
        return;
    };
    let count = count.to_string();
    let said = state.catalog.get_args("keys-copied", &[("count", &count)]);
    state.say(&said);
    ui.ctx().copy_text(text.clone());
    state.key_clipboard = Some(text);
}

/// Pastes copied keys at the clock's frame: those on the system's clipboard
/// if that is what it holds, and otherwise the last ones copied here.
fn paste_keys(state: &mut ShellState, text: Option<String>, mirrored: bool) {
    let text = text.filter(|t| kreate_ops::ops::keys_copy::are_keys(t));
    let Some(data) = text.or_else(|| state.key_clipboard.clone()) else {
        let none = state.catalog.get("keys-paste-none");
        state.say(&none);
        return;
    };
    let mut p = PropertyMap::new();
    p.set("data", V::Text(data));
    p.set("mirrored", V::Bool(mirrored));
    state.queue.run("anim.keys_paste", p);
}

/// A curve's property as a person reads it: the channel's name, and for a
/// bone's the bone's name before it — "Upper: Rotation".
pub(super) fn channel_label(catalog: &Catalog, property: &str) -> String {
    let channel = |p: &str| catalog.get(&format!("channel-{}", p.replace('_', "-")));
    if let Some(shape) = animation::parse_shape_path(property) {
        // i18n-exempt: a shape key's name is the user's own text
        return format!("{}: {shape}", catalog.get("channel-shape"));
    }
    let Some((bone, p)) = animation::parse_bone_path(property) else {
        return channel(property);
    };
    let what = match animation::parse_rig(p) {
        None => channel(p),
        // i18n-exempt: translated words and a number
        Some((RigPart::Ik, what)) => format!("{} {}", catalog.get("channel-ik"), channel(what)),
        Some((RigPart::Constraint(k), what)) => {
            let of = catalog.get_args("channel-constraint", &[("number", &(k + 1).to_string())]);
            // i18n-exempt: translated words and a number
            format!("{of} {}", channel(what))
        }
    };
    // i18n-exempt: a bone's name is the user's own text
    format!("{bone}: {what}")
}

/// What plays an action: the object, material, lamp or camera it belongs to,
/// by name.
fn owner_name(doc: &Document, action: ActionId) -> Option<String> {
    let mut objects = doc.objects();
    let object = objects.find(|(_, o)| o.action == Some(action));
    let object = object.map(|(_, o)| o.name.clone());
    let material = || {
        let mut all = doc.materials();
        let found = all.find(|(_, m)| m.action == Some(action));
        found.map(|(_, m)| m.name.clone())
    };
    let light = || {
        let mut all = doc.lights();
        let found = all.find(|(_, l)| l.action == Some(action));
        found.map(|(_, l)| l.name.clone())
    };
    let camera = || {
        let mut all = doc.cameras();
        let found = all.find(|(_, c)| c.action == Some(action));
        found.map(|(_, c)| c.name.clone())
    };
    object.or_else(material).or_else(light).or_else(camera)
}

/// The dope sheet's rows: every action on show — the objects', then their
/// materials' and lamps' — in the order the operators act on them, each with
/// its owner's name and a row per property that is keyed.
fn sheet_rows(doc: &Document, catalog: &Catalog, only: bool) -> Vec<SheetRow> {
    let mut rows = Vec::new();
    for (id, owner, shown) in on_show(doc, only) {
        let (Some(action), Some(uid)) = (doc.action(id), doc.action_uid(id)) else {
            continue;
        };
        // A key per frame on a row, selected if any key there is — what the
        // summary row and a property's row both mean by one diamond.
        let keys_of = |property: Option<&str>| -> Vec<SheetKey> {
            let of = |c: &&&FCurve| property.is_none_or(|p| c.path.property.as_ref() == p);
            let mut all: Vec<SheetKey> = shown
                .iter()
                .filter(of)
                .flat_map(|c| &c.keys)
                .map(|k| SheetKey {
                    frame: k.frame,
                    selected: k.selected,
                })
                .collect();
            all.sort_by(|a, b| a.frame.total_cmp(&b.frame));
            all.dedup_by(|k, kept| {
                let same = (k.frame - kept.frame).abs() < animation::SAME_FRAME;
                kept.selected |= same && k.selected;
                same
            });
            all
        };
        rows.push(SheetRow {
            // i18n-exempt: a datablock's name is the user's own text
            label: owner,
            depth: 0,
            target: anim::row_target(uid.raw(), None),
            keys: keys_of(None),
        });
        // What its kind has, in that order, then each bone's channels and
        // each shape key, in the order they were first keyed.
        let kinds = animation::animatable(action.animates);
        let mut paths: Vec<&str> = Vec::new();
        for path in shown.iter().map(|c| c.path.property.as_ref()) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths.sort_by_key(|p| {
            kinds
                .iter()
                .position(|d| d.name == *p)
                .unwrap_or(kinds.len())
        });
        for path in paths {
            rows.push(SheetRow {
                label: channel_label(catalog, path),
                depth: 1,
                target: anim::row_target(uid.raw(), Some(path)),
                keys: keys_of(Some(path)),
            });
        }
    }
    rows
}

/// The rows a selection is of, with an owner's own row, which stands for all
/// of it, as the rows that are shown under it.
fn rows_meant(rows: &[SheetRow], targets: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for target in targets {
        let under: Vec<&String> = match target.ends_with('/') {
            true => rows
                .iter()
                .filter(|r| r.depth > 0 && r.target.starts_with(&target))
                .map(|r| &r.target)
                .collect(),
            false => vec![&target],
        };
        for target in under {
            if !out.contains(target) {
                out.push(target.clone());
            }
        }
    }
    out
}

/// The dope sheet, over the selected objects' actions — what Blender's shows
/// with Only Show Selected, and what the `anim.keys_*` operators act on.
pub(super) fn draw_dope_sheet(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    area: kreate_ui::AreaId,
    l: &Labels,
) {
    use kreate_ui::dope_sheet::SheetEdit as E;
    let only = state.only_selected_bones();
    let view = kreate_ui::dope_sheet::SheetView {
        rows: sheet_rows(doc, &state.catalog, only),
        frame: doc.playback.frame,
        start: doc.playback.start,
        end: doc.playback.end,
        only_selected: state.posing.then_some(state.keys_only_selected),
        way: way_of(on_show(doc, only).into_iter().flat_map(|(_, _, c)| c)),
    };
    let text = kreate_ui::dope_sheet::SheetText {
        empty: l.sheet_empty.clone(),
        keys: key_text(&state.catalog),
    };
    let mut panel = state.sheet_views.remove(&area).unwrap_or_default();
    let edits = kreate_ui::dope_sheet::dope_sheet(ui, &view, &mut panel, &text);
    state.sheet_views.insert(area, panel);
    for edit in edits {
        let mut p = PropertyMap::new();
        match edit {
            E::Select {
                targets,
                frame_min,
                frame_max,
                extend,
            } => {
                let targets = match only {
                    true => rows_meant(&view.rows, targets),
                    false => targets,
                };
                p.set("targets", V::Text(targets.join(" ")));
                p.set("frame_min", V::Float(frame_min));
                p.set("frame_max", V::Float(frame_max));
                p.set("extend", V::Bool(extend));
                state.queue.run("anim.keys_select_box", p);
            }
            E::SelectAll(action) => {
                p.set("action", V::Enum(action));
                state.queue.run("anim.keys_select_all", p);
            }
            E::Move { offset } => {
                p.set("offset", V::Float(offset));
                state.queue.run("anim.keys_move", p);
            }
            E::Scale { time } => {
                p.set("time", V::Float(time));
                state.queue.run("anim.keys_scale", p);
            }
            E::Duplicate => {
                p.set("offset", V::Float(0.0));
                state.queue.run("anim.keys_duplicate", p);
            }
            E::Delete => state.queue.run("anim.keys_delete", p),
            E::Copy => copy_keys(ui, state, doc),
            E::Paste { text, mirrored } => paste_keys(state, text, mirrored),
            E::OnlySelected(on) => state.keys_only_selected = on,
            E::Interpolation(way) => set_way(state, way),
            E::SetFrame(frame) => {
                p.set("frame", V::Float(frame));
                state.queue.dispatch("time.set_frame", p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::animation::{bone_path, rig_path, shape_path, Action, Interpolation};
    use kreate_scene::armature::{Armature, Bone, PoseBone};
    use kreate_scene::document::{Object, ObjectData};

    /// A rig of two bones, both turned, the first of them selected.
    fn rig(euler: bool) -> Document {
        let mut doc = Document::new();
        let mut armature = Armature::new("Rig");
        armature.bones = ["Upper", "Lower"]
            .map(|name| Bone {
                name: name.into(),
                ..Bone::default()
            })
            .to_vec();
        let armature = doc.add_armature(armature);
        let id = doc.add_object(Object::new("Rig", ObjectData::Armature(armature)));
        let mut action = Action::new("Walk");
        let (turn, count) = match euler {
            true => ("rotation_euler", 3),
            false => ("rotation_quaternion", 4),
        };
        for bone in ["Upper", "Lower"] {
            for i in 0..count {
                for frame in [1.0, 11.0] {
                    let curve = action.curve_mut(&bone_path(bone, turn), i);
                    curve.insert(frame, f64::from(i), Interpolation::default());
                }
            }
        }
        let action = doc.add_action(action);
        let o = doc.object_mut(id).unwrap();
        o.action = Some(action);
        o.pose.bones.push(PoseBone {
            name: "Upper".into(),
            transform: Default::default(),
            selected: true,
            euler: None,
        });
        doc.selection.add(id);
        doc.selection.active = Some(id);
        doc
    }

    fn catalog() -> Catalog {
        super::super::load_catalog("en-US")
    }

    #[test]
    fn a_curve_goes_back_to_the_operators_by_its_own_number() {
        // A quaternion's X was sent back as the number of its colour, one
        // less: what was dragged was W.
        for (euler, letters) in [(false, "WXYZ"), (true, "XYZ")] {
            let doc = rig(euler);
            let curves = graph_curves(&doc, &catalog(), true);
            assert_eq!(curves.len(), letters.len());
            for (i, (curve, letter)) in curves.iter().zip(letters.chars()).enumerate() {
                assert!(curve.target.ends_with(&format!("/{i}")), "{}", curve.target);
                assert!(curve.label.ends_with(letter), "{}", curve.label);
                // And it is that curve's own keys that are drawn there.
                assert_eq!(curve.keys[0].value, i as f64);
            }
        }
    }

    #[test]
    fn with_bones_selected_only_theirs_are_shown() {
        let mut doc = rig(false);
        let labels = |doc: &Document, only| -> Vec<String> {
            let rows = sheet_rows(doc, &catalog(), only);
            rows.into_iter().map(|r| r.label).collect()
        };
        assert_eq!(labels(&doc, true), ["Rig", "Upper: Rotation"]);
        assert_eq!(labels(&doc, false).len(), 3);
        // A click on the rig's own row is of what is seen under it.
        let rows = sheet_rows(&doc, &catalog(), true);
        let meant = rows_meant(&rows, vec![rows[0].target.clone()]);
        assert_eq!(meant, vec![rows[1].target.clone()]);
        // With none selected, everything: an empty sheet tells nobody
        // anything.
        let id = doc.selection.active.unwrap();
        doc.object_mut(id).unwrap().pose.bones.clear();
        assert_eq!(labels(&doc, true).len(), 3);
    }

    #[test]
    fn every_channel_has_a_name() {
        let catalog = catalog();
        for kind in animation::ANIMATED {
            for d in animation::animatable(*kind) {
                let key = format!("channel-{}", d.name.replace('_', "-"));
                assert!(catalog.has(&key), "{key}");
            }
        }
        let said = |p: &str| channel_label(&catalog, p);
        assert_eq!(said(&shape_path("Smile")), "Shape: Smile");
        assert_eq!(
            said(&rig_path("Hand", RigPart::Ik, "influence")),
            "Hand: IK Influence"
        );
        assert_eq!(
            said(&rig_path("Hand", RigPart::Constraint(1), "enabled")),
            "Hand: Constraint 2 Enabled"
        );
    }

    #[test]
    fn every_way_a_key_travels_has_a_name() {
        let catalog = catalog();
        assert_eq!(KINDS.len(), Interpolation::ALL.len());
        assert_eq!(ENDS.len(), animation::Easing::ALL.len());
        for (key, tag) in KINDS
            .iter()
            .zip(Interpolation::ALL.map(|i| i.tag()))
            .chain(ENDS.iter().zip(animation::Easing::ALL.map(|e| e.tag())))
        {
            assert!(key.ends_with(&tag.replace('_', "-")), "{key} is not {tag}");
            assert!(catalog.has(key), "{key}");
        }
    }
}
