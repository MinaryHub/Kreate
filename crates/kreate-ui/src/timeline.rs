//! The timeline: where the scene's clock is, and a ruler to move it along.
//!
//! Blender's Timeline, the part of it every animator uses: play and stop, jump
//! to either end, the current frame and the range, and a ruler to drag the
//! clock along — scrubbing — with the selected objects' keys marked on it so
//! the next key is somewhere to aim for.
//!
//! Like every panel it changes nothing: it draws a [`TimelineView`] and
//! returns [`TimelineEdit`]s, and the application moves the clock.
//!
//! # Scrubbing lands on whole frames
//!
//! Playback runs between frames, and the clock can hold a fraction. A scrub
//! snaps to the nearest whole frame, which is what a key is put on and what an
//! animator means by "go to frame 12" — a key inserted at 12.37 because the
//! pointer was not quite still is a key nobody can hit again.

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};

/// What one frame of the panel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineView {
    pub frame: f64,
    pub start: i32,
    pub end: i32,
    pub fps: f64,
    pub playing: bool,
    /// Whether transforms key themselves: the record button.
    pub autokey: bool,
    /// Frames the selected objects have keys on.
    pub keys: Vec<f64>,
    /// The scene's markers, in frame order.
    pub markers: Vec<TimelineMarker>,
    /// Whether the active object is a camera, which a marker can be bound to.
    pub active_camera: bool,
    /// The shorter stretch that is played over and over, where one is set.
    pub preview: Option<(i32, i32)>,
    pub sounds: Vec<TimelineSound>,
    /// Whether there are keys on both sides of the clock to put one between.
    pub tween: bool,
}

/// A sound as the ruler shows it: the wave of it, where it is heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineSound {
    pub name: String,
    /// The frames it is heard from and to.
    pub start: f64,
    pub end: f64,
    /// How loud it is all along, 0 to 1, evenly spread. Empty while it is
    /// still being read.
    pub wave: Arc<Vec<f32>>,
    pub mute: bool,
}

/// A marker as the ruler shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineMarker {
    pub frame: i32,
    pub name: String,
    /// Whether a camera is bound to it: the scene cuts there.
    pub camera: bool,
}

/// What the pointer asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineEdit {
    SetFrame(f64),
    TogglePlay,
    JumpStart,
    JumpEnd,
    SetRange {
        start: i32,
        end: i32,
    },
    SetFps(f64),
    /// The stretch to play over and over, or the scene's own range again.
    SetPreview(Option<(i32, i32)>),
    /// A key on the clock's frame out of those on either side: how far, and
    /// `anim.tween`'s number for which way.
    Tween {
        factor: f64,
        mode: u32,
    },
    AddSound,
    ToggleAutokey,
    /// A marker on the frame the clock is on.
    AddMarker,
    /// The active camera bound to the marker on `frame`, or with none on
    /// the clock's frame.
    BindCamera {
        frame: Option<i32>,
    },
    /// The marker on `frame`, or with none on the clock's frame, taken away.
    RemoveMarker {
        frame: Option<i32>,
    },
    /// A marker dragged from one frame to another.
    MoveMarker {
        from: i32,
        to: i32,
    },
    RenameMarker {
        frame: i32,
        name: String,
    },
}

/// The panel's strings.
#[derive(Default)]
pub struct TimelineText {
    pub play: String,
    pub pause: String,
    pub jump_start: String,
    pub jump_end: String,
    pub start: String,
    pub end: String,
    pub fps: String,
    pub autokey: String,
    pub preview: String,
    pub preview_tip: String,
    pub tween: String,
    pub tween_tip: String,
    /// In `anim.tween`'s order.
    pub tween_modes: Vec<String>,
    pub preview_from: String,
    pub preview_to: String,
    pub preview_off: String,
    pub add_sound: String,
    /// The ruler's right-click menu.
    pub add_marker: String,
    pub bind_camera: String,
    pub rename_marker: String,
    pub remove_marker: String,
}

/// What the panel remembers.
#[derive(Clone, Debug, Default)]
pub struct TimelineState {
    /// Where it was drawn, for the application to tell whether the pointer is
    /// over it.
    pub rect: Option<Rect>,
    scrubbing: bool,
    /// A marker being dragged: the frame it is on and the one it would go to.
    dragging: Option<(i32, i32)>,
    /// The marker the right-click menu is about, when it was opened on one,
    /// and the frame it was opened over.
    menu_marker: Option<i32>,
    menu_frame: Option<i32>,
    /// A marker's name being typed: its frame and the text so far.
    renaming: Option<(i32, String)>,
    /// Whether the name field still has to take the keyboard.
    rename_focus: bool,
    /// Where the tween's slider is while it is held, and which way it goes.
    tween: Option<f64>,
    tween_mode: u32,
}

/// How wide the controls have to be for the tween's slider beside them.
const ROOM_TO_TWEEN: f32 = 700.0;

/// The flag and name of the marker under `pos`, if any: its frame.
fn marker_at(pos: Pos2, markers: &[TimelineMarker], range: (f64, f64), track: Rect) -> Option<i32> {
    let foot = track.max.y - 3.0;
    markers
        .iter()
        .filter_map(|m| {
            let x = frame_to_x(m.frame as f64, range, track);
            // The flag, and the name beside it, roughly as wide as drawn.
            let width = 14.0 + m.name.chars().count() as f32 * 6.0;
            let hit = Rect::from_min_max(
                Pos2::new(x - 7.0, foot - 13.0),
                Pos2::new(x + width, foot + 3.0),
            );
            hit.contains(pos).then(|| ((pos.x - x).abs(), m.frame))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, frame)| frame)
}

/// The frames the ruler spans: the range, with a margin either side so the
/// first and last frames are not on the panel's edge.
pub fn visible(start: i32, end: i32) -> (f64, f64) {
    let (a, b) = (start as f64, end.max(start + 1) as f64);
    let margin = ((b - a) * 0.04).max(2.0);
    (a - margin, b + margin)
}

/// A frame's x on a ruler drawn in `rect` over `range`.
pub fn frame_to_x(frame: f64, range: (f64, f64), rect: Rect) -> f32 {
    let t = (frame - range.0) / (range.1 - range.0);
    rect.min.x + (t as f32) * rect.width()
}

/// The frame under an x, the inverse of [`frame_to_x`].
pub fn x_to_frame(x: f32, range: (f64, f64), rect: Rect) -> f64 {
    let t = ((x - rect.min.x) / rect.width().max(1.0)) as f64;
    range.0 + t * (range.1 - range.0)
}

/// How many frames apart the ruler's numbers are: the smallest of 1, 2, 5,
/// 10, 20, 50… that leaves `min_gap` points between two numbers.
pub fn tick_step(points_per_frame: f32, min_gap: f32) -> i32 {
    let mut ladder = [1, 2, 5].into_iter().cycle();
    let mut decade = 1i32;
    loop {
        let m = ladder.next().unwrap_or(1);
        let step = m * decade;
        if step as f32 * points_per_frame >= min_gap {
            return step;
        }
        if m == 5 {
            decade = decade.saturating_mul(10);
            if decade > 1_000_000 {
                return step;
            }
        }
    }
}

/// Draws the timeline. Returns what the pointer and the controls asked for.
pub fn timeline(
    ui: &mut Ui,
    view: &TimelineView,
    state: &mut TimelineState,
    text: &TimelineText,
) -> Vec<TimelineEdit> {
    let mut out = Vec::new();
    let theme = crate::theme::from_ui(ui);
    let full = ui.available_rect_before_wrap();
    if full.width() < 40.0 || full.height() < 30.0 {
        return out;
    }
    state.rect = Some(full);

    // --- the controls ----------------------------------------------------------
    let bar_height = ui.spacing().interact_size.y + 6.0;
    let bar = Rect::from_min_size(full.min, Vec2::new(full.width(), bar_height));
    ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
        ui.horizontal_centered(|ui| {
            if icon_button(ui, Icon::JumpStart)
                .on_hover_text(&text.jump_start)
                .clicked()
            {
                out.push(TimelineEdit::JumpStart);
            }
            let (icon, tip) = if view.playing {
                (Icon::Pause, &text.pause)
            } else {
                (Icon::Play, &text.play)
            };
            if icon_button(ui, icon).on_hover_text(tip).clicked() {
                out.push(TimelineEdit::TogglePlay);
            }
            if icon_button(ui, Icon::JumpEnd)
                .on_hover_text(&text.jump_end)
                .clicked()
            {
                out.push(TimelineEdit::JumpEnd);
            }
            ui.separator();
            // The record button: a red dot, lit while on — Blender's, and a
            // state rather than an action, so it shows which it is in.
            if record_button(ui, view.autokey)
                .on_hover_text(&text.autokey)
                .clicked()
            {
                out.push(TimelineEdit::ToggleAutokey);
            }
            ui.separator();
            let mut frame = view.frame.round() as i32;
            if ui
                .add(
                    egui::DragValue::new(&mut frame)
                        .speed(0.25)
                        .update_while_editing(false),
                )
                .changed()
            {
                out.push(TimelineEdit::SetFrame(frame as f64));
            }
            ui.separator();
            // The stretch that is played: the scene's, or while the button is
            // lit a shorter one of its own.
            let (mut start, mut end) = view.preview.unwrap_or((view.start, view.end));
            if ui
                .selectable_label(view.preview.is_some(), &text.preview)
                .on_hover_text(&text.preview_tip)
                .clicked()
            {
                out.push(TimelineEdit::SetPreview(match view.preview {
                    Some(_) => None,
                    None => Some((view.start, view.end)),
                }));
            }
            ui.label(&text.start);
            let a = ui.add(
                egui::DragValue::new(&mut start)
                    .speed(0.25)
                    .update_while_editing(false),
            );
            ui.label(&text.end);
            let b = ui.add(
                egui::DragValue::new(&mut end)
                    .speed(0.25)
                    .range(start + 1..=i32::MAX)
                    .update_while_editing(false),
            );
            if a.changed() || b.changed() {
                let end = end.max(start + 1);
                out.push(match view.preview {
                    Some(_) => TimelineEdit::SetPreview(Some((start, end))),
                    None => TimelineEdit::SetRange { start, end },
                });
            }
            if view.fps > 0.0 && !text.fps.is_empty() {
                ui.separator();
                let mut fps = view.fps;
                // i18n-exempt: numeric FPS rate with translated label
                let fps_label = format!("{} {:.0}", text.fps, fps);
                egui::ComboBox::from_id_salt("timeline-fps")
                    .selected_text(fps_label)
                    .width(72.0)
                    .show_ui(ui, |ui| {
                        crate::context_menu::style_menu_popup(ui, false);
                        for preset_fps in [24.0, 25.0, 30.0, 60.0] {
                            // i18n-exempt: numeric frame rate
                            let lbl = format!("{preset_fps:.0} FPS");
                            if crate::context_menu::menu_choice_row(
                                ui,
                                &lbl,
                                (fps - preset_fps).abs() < 0.05,
                                false,
                            )
                            .clicked()
                            {
                                out.push(TimelineEdit::SetFps(preset_fps));
                                ui.close();
                            }
                        }
                        crate::context_menu::menu_separator(ui);
                        let drag = egui::DragValue::new(&mut fps).range(1.0..=240.0).speed(0.5);
                        let drag = crate::property_editor::read_typed(
                            ui,
                            drag,
                            crate::property_editor::parse_plain,
                        );
                        if ui.add(drag).changed() {
                            out.push(TimelineEdit::SetFps(fps));
                        }
                    });
            }
            if full.width() >= ROOM_TO_TWEEN {
                ui.separator();
                tween_slider(ui, view.tween, state, text, &mut out);
            }
        });
    });

    // --- the ruler -------------------------------------------------------------
    let track = Rect::from_min_max(Pos2::new(full.min.x, bar.max.y), full.max);
    let response = ui.allocate_rect(track, Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(track);
    painter.rect_filled(track, 0.0, theme.sunken);
    let range = visible(view.start, view.end);
    let points_per_frame = track.width() / (range.1 - range.0) as f32;

    // Active playback range highlighted with `theme.base` and crisp start/end ticks.
    let label_band = 16.0;
    let a = frame_to_x(view.start as f64, range, track);
    let b = frame_to_x(view.end as f64, range, track);
    let active_rect = Rect::from_min_max(
        Pos2::new(a.max(track.min.x), track.min.y),
        Pos2::new(b.min(track.max.x), track.max.y),
    );
    if active_rect.width() > 0.0 {
        painter.rect_filled(active_rect, 0.0, theme.base);
    }
    painter.rect_filled(
        Rect::from_min_max(track.min, Pos2::new(track.max.x, track.min.y + label_band)),
        0.0,
        theme.raised.gamma_multiply(0.65),
    );
    painter.line_segment(
        [
            Pos2::new(track.min.x, track.min.y + label_band),
            Pos2::new(track.max.x, track.min.y + label_band),
        ],
        Stroke::new(1.0, theme.border),
    );
    for edge_x in [a, b] {
        if edge_x >= track.min.x && edge_x <= track.max.x {
            painter.line_segment(
                [
                    Pos2::new(edge_x, track.min.y),
                    Pos2::new(edge_x, track.max.y),
                ],
                Stroke::new(1.0, theme.border_strong),
            );
        }
    }

    let step = tick_step(points_per_frame, 44.0);
    let first = ((range.0 / step as f64).ceil() as i64) * step as i64;
    let mut f = first;
    while (f as f64) <= range.1 {
        let x = frame_to_x(f as f64, range, track);
        painter.line_segment(
            [
                Pos2::new(x, track.min.y + label_band),
                Pos2::new(x, track.max.y),
            ],
            Stroke::new(1.0, theme.border),
        );
        painter.text(
            Pos2::new(x, track.min.y + 2.0),
            egui::Align2::CENTER_TOP,
            f.to_string(),
            egui::FontId::proportional(11.0),
            theme.text_faint,
        );
        f += step as i64;
    }

    // What is played over and over, in a colour of its own over the numbers.
    if let Some((from, to)) = view.preview {
        let (a, b) = (
            frame_to_x(from as f64, range, track),
            frame_to_x(to as f64, range, track),
        );
        let ink = Color32::from_rgb(0xe0, 0x9a, 0x3c);
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(a, track.min.y),
                Pos2::new(b.max(a + 1.0), track.min.y + label_band),
            ),
            0.0,
            ink.gamma_multiply(0.25),
        );
        for x in [a, b] {
            painter.line_segment(
                [Pos2::new(x, track.min.y), Pos2::new(x, track.max.y)],
                Stroke::new(1.5, ink),
            );
        }
    }

    // Sounds, each a wave to key to, one under the other.
    let lane = (track.max.y - track.min.y - label_band) / view.sounds.len().max(1) as f32;
    for (i, sound) in view.sounds.iter().enumerate() {
        let top = track.min.y + label_band + lane * i as f32;
        let place = Rect::from_min_max(
            Pos2::new(frame_to_x(sound.start, range, track), top + 1.0),
            Pos2::new(frame_to_x(sound.end, range, track), top + lane - 1.0),
        );
        draw_wave(&painter, &theme, place, sound);
    }

    // Keys, as diamonds on the middle of the track.
    let mid = (track.min.y + label_band + track.max.y) / 2.0;
    let key_stroke = Stroke::new(
        1.0,
        if theme.dark() {
            theme.sunken
        } else {
            theme.border_strong
        },
    );
    for key in &view.keys {
        let x = frame_to_x(*key, range, track);
        let r = 4.5;
        let on = (key - view.frame).abs() < 1e-3;
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(x, mid - r),
                Pos2::new(x + r, mid),
                Pos2::new(x, mid + r),
                Pos2::new(x - r, mid),
            ],
            if on { theme.accent } else { theme.text_dim },
            key_stroke,
        ));
    }

    // Markers along the foot of the track: a flag and its name, the ones
    // that cut to a camera in the accent colour, with a faint line up.
    for marker in &view.markers {
        // One being dragged is drawn where it would go.
        let frame = match state.dragging {
            Some((from, to)) if from == marker.frame => to,
            _ => marker.frame,
        };
        let x = frame_to_x(frame as f64, range, track);
        if x < track.min.x - 1.0 || x > track.max.x + 1.0 {
            continue;
        }
        let ink = if marker.camera {
            theme.accent
        } else {
            theme.text_dim
        };
        let foot = track.max.y - 3.0;
        painter.line_segment(
            [Pos2::new(x, track.min.y + label_band), Pos2::new(x, foot)],
            Stroke::new(1.0, ink.gamma_multiply(0.35)),
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(x, foot - 9.0),
                Pos2::new(x + 5.0, foot),
                Pos2::new(x - 5.0, foot),
            ],
            ink,
            Stroke::NONE,
        ));
        painter.text(
            Pos2::new(x + 7.0, foot),
            egui::Align2::LEFT_BOTTOM,
            &marker.name,
            egui::FontId::proportional(11.0),
            ink,
        );
    }

    // The clock: a line through the track and its frame in a badge with pointer on the ruler.
    let x = frame_to_x(view.frame, range, track);
    painter.line_segment(
        [Pos2::new(x, track.min.y), Pos2::new(x, track.max.y)],
        Stroke::new(2.0, theme.accent),
    );
    let on_accent = if theme.dark() {
        Color32::from_rgb(16, 18, 22)
    } else {
        Color32::WHITE
    };
    let label = format!("{}", view.frame.round() as i64);
    let galley = painter.layout_no_wrap(label, egui::FontId::monospace(10.5), on_accent);
    let tag = Rect::from_center_size(
        Pos2::new(x, track.min.y + 8.0),
        galley.size() + Vec2::new(10.0, 3.0),
    );
    painter.rect_filled(tag, 4.0, theme.accent);
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(x - 3.0, tag.max.y),
            Pos2::new(x + 3.0, tag.max.y),
            Pos2::new(x, tag.max.y + 3.5),
        ],
        theme.accent,
        Stroke::NONE,
    ));
    painter.galley(tag.center() - galley.size() / 2.0, galley, on_accent);

    // Right-click: markers — the one under the pointer, or the one on the
    // clock's frame.
    let here = view.frame.round() as i32;
    let hit = |p: Option<Pos2>| p.and_then(|p| marker_at(p, &view.markers, range, track));
    if response.secondary_clicked() {
        state.menu_marker = hit(response.interact_pointer_pos());
    }
    let target = state
        .menu_marker
        .or_else(|| view.markers.iter().any(|m| m.frame == here).then_some(here));
    if response.secondary_clicked() {
        let at = response.interact_pointer_pos();
        state.menu_frame = at.map(|p| x_to_frame(p.x, range, track).round() as i32);
    }
    let menu_frame = state.menu_frame.unwrap_or(here);
    response.context_menu(|ui| {
        crate::context_menu::style_menu_popup(ui, false);
        let (from, to) = view.preview.unwrap_or((view.start, view.end));
        if crate::context_menu::menu_row(ui, &text.preview_from, "", true, true).clicked() {
            let to = if menu_frame < to { to } else { view.end };
            let to = to.max(menu_frame + 1);
            out.push(TimelineEdit::SetPreview(Some((menu_frame, to))));
            ui.close();
        }
        if crate::context_menu::menu_row(ui, &text.preview_to, "", true, true).clicked() {
            let from = if from < menu_frame { from } else { view.start };
            let from = from.min(menu_frame - 1);
            out.push(TimelineEdit::SetPreview(Some((from, menu_frame))));
            ui.close();
        }
        let set = view.preview.is_some();
        if crate::context_menu::menu_row(ui, &text.preview_off, "", set, true).clicked() {
            out.push(TimelineEdit::SetPreview(None));
            ui.close();
        }
        crate::context_menu::menu_separator(ui);
        if crate::context_menu::menu_row(ui, &text.add_sound, "", true, true).clicked() {
            out.push(TimelineEdit::AddSound);
            ui.close();
        }
        crate::context_menu::menu_separator(ui);
        if crate::context_menu::menu_row(ui, &text.add_marker, "", true, true).clicked() {
            out.push(TimelineEdit::AddMarker);
            ui.close();
        }
        if crate::context_menu::menu_row(ui, &text.bind_camera, "", view.active_camera, true)
            .clicked()
        {
            out.push(TimelineEdit::BindCamera { frame: target });
            ui.close();
        }
        if crate::context_menu::menu_row(ui, &text.rename_marker, "", target.is_some(), true)
            .clicked()
        {
            if let Some(frame) = target {
                let name = view
                    .markers
                    .iter()
                    .find(|m| m.frame == frame)
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                state.renaming = Some((frame, name));
                state.rename_focus = true;
            }
            ui.close();
        }
        if crate::context_menu::menu_row(ui, &text.remove_marker, "", target.is_some(), true)
            .clicked()
        {
            out.push(TimelineEdit::RemoveMarker { frame: target });
            ui.close();
        }
    });

    // A marker's name, typed in place of it: Enter or a click away keeps
    // it, Escape does not.
    if let Some((frame, name)) = state.renaming.as_mut() {
        let x = frame_to_x(*frame as f64, range, track);
        let foot = track.max.y - 3.0;
        let field = Rect::from_min_size(Pos2::new(x + 5.0, foot - 18.0), Vec2::new(130.0, 18.0));
        let edit = ui.put(
            field,
            egui::TextEdit::singleline(name).font(egui::FontId::proportional(11.0)),
        );
        if state.rename_focus {
            edit.request_focus();
            state.rename_focus = false;
        } else if edit.lost_focus() {
            if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                out.push(TimelineEdit::RenameMarker {
                    frame: *frame,
                    name: name.trim().to_string(),
                });
            }
            state.renaming = None;
        }
    }

    // A double click on a marker names it; a click on one goes to its frame.
    let pressed_on = hit(ui.input(|i| i.pointer.press_origin()));
    if response.double_clicked() {
        if let Some(frame) = hit(response.interact_pointer_pos()) {
            let name = view
                .markers
                .iter()
                .find(|m| m.frame == frame)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            state.renaming = Some((frame, name));
            state.rename_focus = true;
            state.scrubbing = false;
        }
    }

    // Dragging a marker moves it, by whole frames; dropped, it is moved.
    if response.drag_started() {
        if let Some(frame) = pressed_on {
            state.dragging = Some((frame, frame));
        }
    }
    if let Some((from, _)) = state.dragging {
        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
            let to = x_to_frame(p.x, range, track).round() as i32;
            state.dragging = Some((from, to));
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            if let Some((from, to)) = state.dragging.take() {
                if from != to {
                    out.push(TimelineEdit::MoveMarker { from, to });
                }
            }
        }
        return out;
    }

    // Scrubbing: press anywhere else on the track and drag. A click on a
    // marker goes to its frame.
    if response.clicked() && pressed_on.is_some() {
        if let Some(frame) = pressed_on.filter(|f| *f as f64 != view.frame) {
            out.push(TimelineEdit::SetFrame(frame as f64));
        }
    } else if response.drag_started() || response.clicked() {
        state.scrubbing = true;
    }
    if state.scrubbing {
        if let Some(p) = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.interact_pos()))
        {
            let frame = x_to_frame(p.x, range, track).round();
            if (frame - view.frame).abs() > 1e-9 {
                out.push(TimelineEdit::SetFrame(frame));
            }
        }
    }
    if response.drag_stopped() || (state.scrubbing && !ui.input(|i| i.pointer.any_down())) {
        state.scrubbing = false;
    }
    out
}

/// The slider that puts a key between two others: where it is held the pose
/// follows, and let go it is back in the middle for the next.
fn tween_slider(
    ui: &mut Ui,
    enabled: bool,
    state: &mut TimelineState,
    text: &TimelineText,
    out: &mut Vec<TimelineEdit>,
) {
    // Half way between the two keys, and nothing yet of the other two.
    let rest = if state.tween_mode == 0 { 0.5 } else { 0.0 };
    ui.add_enabled_ui(enabled, |ui| {
        ui.menu_button(
            text.tween_modes
                .get(state.tween_mode as usize)
                .unwrap_or(&text.tween),
            |ui| {
                crate::context_menu::style_menu_popup(ui, false);
                for (i, label) in text.tween_modes.iter().enumerate() {
                    let on = state.tween_mode == i as u32;
                    if crate::context_menu::menu_choice_row(ui, label, on, false).clicked() {
                        state.tween_mode = i as u32;
                        ui.close();
                    }
                }
            },
        )
        .response
        .on_hover_text(&text.tween_tip);
        let mut factor = state.tween.unwrap_or(rest);
        ui.spacing_mut().slider_width = 110.0;
        let slider = ui
            .add(
                egui::Slider::new(&mut factor, 0.0..=1.0)
                    .clamping(egui::SliderClamping::Never)
                    .custom_formatter(|n, _| format!("{:.0}%", n * 100.0))
                    .custom_parser(|s| {
                        let percent: f64 = s.trim().trim_end_matches('%').parse().ok()?;
                        Some(percent / 100.0)
                    }),
            )
            .on_hover_text(&text.tween_tip);
        if slider.changed() {
            state.tween = Some(factor);
            out.push(TimelineEdit::Tween {
                factor,
                mode: state.tween_mode,
            });
        }
        if !ui.input(|i| i.pointer.any_down()) && !slider.has_focus() {
            state.tween = None;
        }
    });
}

/// A sound where it is heard: as loud as it is there, about the middle.
fn draw_wave(
    painter: &egui::Painter,
    theme: &crate::theme::Theme,
    place: Rect,
    sound: &TimelineSound,
) {
    let clip = painter.clip_rect().intersect(place);
    if clip.width() <= 0.0 || clip.height() <= 0.0 {
        return;
    }
    let painter = painter.with_clip_rect(clip);
    let strength = if sound.mute { 0.25 } else { 0.6 };
    let ink = Color32::from_rgb(0x4f, 0xa8, 0x9a).gamma_multiply(strength);
    painter.rect_filled(place, 2.0, ink.gamma_multiply(0.3));
    let (middle, half) = (place.center().y, place.height() * 0.5);
    if !sound.wave.is_empty() {
        // The loudest of what falls on each point across.
        let across = |x: f32| (x - place.min.x) / place.width() * sound.wave.len() as f32;
        let mut x = clip.min.x.floor();
        while x < clip.max.x {
            let from = (across(x).max(0.0) as usize).min(sound.wave.len() - 1);
            let to =
                (across(x + 1.0).max(0.0) as usize).clamp(from + 1, sound.wave.len().max(from + 1));
            let loud = sound.wave[from..to].iter().fold(0.0f32, |a, b| a.max(*b));
            let reach = (loud.min(1.0) * half).max(0.5);
            painter.line_segment(
                [
                    Pos2::new(x + 0.5, middle - reach),
                    Pos2::new(x + 0.5, middle + reach),
                ],
                Stroke::new(1.0, ink),
            );
            x += 1.0;
        }
    }
    painter.text(
        Pos2::new(clip.min.x + 4.0, place.min.y + 1.0),
        egui::Align2::LEFT_TOP,
        &sound.name,
        egui::FontId::proportional(10.0),
        theme.text_faint,
    );
}

/// The auto-key toggle: a dot, red and on a lit button while recording.
fn record_button(ui: &mut Ui, on: bool) -> egui::Response {
    let size = Vec2::splat(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let visuals = ui.style().interact(&response);
    let theme = crate::theme::from_ui(ui);
    ui.painter().rect_filled(
        rect,
        3.0,
        if on {
            theme.accent_wash
        } else {
            visuals.weak_bg_fill
        },
    );
    let dot = if on {
        Color32::from_rgb(0xe0, 0x3c, 0x3c)
    } else {
        visuals.fg_stroke.color
    };
    ui.painter()
        .circle_filled(rect.center(), rect.height() * 0.2, dot);
    response
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Pause,
    JumpStart,
    JumpEnd,
}

/// A small square button with a painted transport icon — painted because the
/// bundled font has no glyphs for them.
fn icon_button(ui: &mut Ui, icon: Icon) -> egui::Response {
    let size = Vec2::splat(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let visuals = ui.style().interact(&response);
    ui.painter().rect_filled(rect, 3.0, visuals.weak_bg_fill);
    let c = rect.center();
    let s = rect.height() * 0.22;
    let colour = visuals.fg_stroke.color;
    let triangle = |tip: f32| {
        vec![
            Pos2::new(c.x - s * tip, c.y - s),
            Pos2::new(c.x + s * tip, c.y),
            Pos2::new(c.x - s * tip, c.y + s),
        ]
    };
    let painter = ui.painter();
    match icon {
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                triangle(1.0),
                colour,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            for dx in [-s * 0.55, s * 0.55] {
                painter.rect_filled(
                    Rect::from_center_size(Pos2::new(c.x + dx, c.y), Vec2::new(s * 0.5, s * 2.0)),
                    0.0,
                    colour,
                );
            }
        }
        Icon::JumpStart | Icon::JumpEnd => {
            let flip = if matches!(icon, Icon::JumpEnd) {
                1.0
            } else {
                -1.0
            };
            let pts: Vec<Pos2> = triangle(0.8)
                .into_iter()
                .map(|p| Pos2::new(c.x + (p.x - c.x) * flip, p.y))
                .collect();
            painter.add(egui::Shape::convex_polygon(pts, colour, Stroke::NONE));
            let bar_x = c.x + flip * s * 1.0;
            painter.line_segment(
                [Pos2::new(bar_x, c.y - s), Pos2::new(bar_x, c.y + s)],
                Stroke::new(2.0, colour),
            );
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_goes_to_a_place_and_back() {
        let rect = Rect::from_min_size(Pos2::new(40.0, 0.0), Vec2::new(600.0, 50.0));
        let range = visible(1, 250);
        for frame in [1.0, 17.0, 125.5, 250.0] {
            let back = x_to_frame(frame_to_x(frame, range, rect), range, rect);
            assert!((back - frame).abs() < 1e-3, "{frame} came back as {back}");
        }
        // And the whole range is on the ruler, with room either side.
        assert!(frame_to_x(1.0, range, rect) > rect.min.x);
        assert!(frame_to_x(250.0, range, rect) < rect.max.x);
    }

    #[test]
    fn the_numbers_never_crowd() {
        for ppf in [0.1f32, 0.5, 1.0, 3.0, 12.0, 80.0] {
            let step = tick_step(ppf, 44.0);
            assert!(
                step as f32 * ppf >= 44.0,
                "{ppf} points a frame gave a step of {step}"
            );
            // And not needlessly sparse: the next smaller step would crowd.
            let smaller = [1, 2, 5]
                .iter()
                .flat_map(|m| (0..7).map(move |d| m * 10i32.pow(d)))
                .filter(|s| *s < step)
                .max();
            if let Some(smaller) = smaller {
                assert!(
                    (smaller as f32) * ppf < 44.0,
                    "{ppf}: {smaller} would have fitted"
                );
            }
        }
    }

    /// Drives the panel with real pointer events, a frame at a time.
    fn scrub(from_frame: f64, to_frame: f64) -> Vec<TimelineEdit> {
        drag(from_frame, to_frame, false)
    }

    /// A press at one frame dragged to another: across the middle of the
    /// track, or along its foot, where the markers' flags are.
    fn drag(from_frame: f64, to_frame: f64, on_flags: bool) -> Vec<TimelineEdit> {
        let ctx = egui::Context::default();
        let mut state = TimelineState::default();
        let view = TimelineView {
            frame: 1.0,
            start: 1,
            end: 100,
            fps: 24.0,
            playing: false,
            autokey: false,
            keys: vec![10.0],
            // A marker under the drag: it must not catch the pointer.
            markers: vec![TimelineMarker {
                frame: 40,
                name: "Cam".into(),
                camera: true,
            }],
            active_camera: false,
            // What lies under the track does not catch it either.
            preview: Some((30, 50)),
            sounds: vec![TimelineSound {
                name: "Voice".into(),
                start: 10.0,
                end: 90.0,
                wave: Arc::new(vec![0.0, 1.0, 0.4, 2.0]),
                mute: false,
            }],
            tween: false,
        };
        let text = TimelineText::default();
        let mut out = Vec::new();
        let mut time = 0.0;
        let mut run =
            |events: Vec<egui::Event>, out: &mut Vec<TimelineEdit>, state: &mut TimelineState| {
                time += 1.0 / 60.0;
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 120.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                };
                let _ = ctx.run_ui(raw, |ui| out.extend(timeline(ui, &view, state, &text)));
            };
        run(vec![], &mut Vec::new(), &mut state);
        run(vec![], &mut Vec::new(), &mut state);
        let track = {
            let r = state.rect.unwrap();
            Rect::from_min_max(Pos2::new(r.min.x, r.min.y + 40.0), r.max)
        };
        let at = |f: f64| {
            let range = visible(1, 100);
            // The track starts below the control bar; any y inside it will do.
            Pos2::new(
                frame_to_x(
                    f,
                    range,
                    Rect::from_min_max(Pos2::new(track.min.x, 0.0), Pos2::new(track.max.x, 1.0)),
                ),
                if on_flags {
                    track.max.y - 6.0
                } else {
                    track.center().y
                },
            )
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let (a, b) = (at(from_frame), at(to_frame));
        run(vec![egui::Event::PointerMoved(a)], &mut out, &mut state);
        run(vec![button(a, true)], &mut out, &mut state);
        for i in 1..=4 {
            run(
                vec![egui::Event::PointerMoved(a + (b - a) * (i as f32 / 4.0))],
                &mut out,
                &mut state,
            );
        }
        run(vec![button(b, false)], &mut out, &mut state);
        out
    }

    #[test]
    fn scrubbing_moves_the_clock_to_whole_frames_under_the_pointer() {
        let edits = scrub(20.0, 60.0);
        let frames: Vec<f64> = edits
            .iter()
            .filter_map(|e| match e {
                TimelineEdit::SetFrame(f) => Some(*f),
                _ => None,
            })
            .collect();
        assert!(!frames.is_empty(), "a scrub moved nothing: {edits:?}");
        assert!(
            frames.iter().all(|f| f.fract() == 0.0),
            "a scrub landed between frames: {frames:?}"
        );
        let last = *frames.last().unwrap();
        assert!(
            (last - 60.0).abs() <= 1.0,
            "the scrub ended at {last}, not under the pointer"
        );
        assert!(
            frames.windows(2).all(|w| w[0] <= w[1]),
            "the clock went backwards on a forward drag"
        );
    }

    #[test]
    fn a_marker_dragged_by_its_flag_moves_and_the_clock_stays() {
        let out = drag(40.0, 60.0, true);
        assert!(
            out.contains(&TimelineEdit::MoveMarker { from: 40, to: 60 }),
            "{out:?}"
        );
        assert!(
            !out.iter().any(|e| matches!(e, TimelineEdit::SetFrame(_))),
            "dragging a marker is not scrubbing: {out:?}"
        );
    }
}
