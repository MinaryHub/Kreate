//! The light mixer beside a finished picture, and the scale beside its map of
//! lux: what [`crate::relight`] and [`crate::lux`] work out, to be turned and
//! read.

use egui::{vec2, Color32, Rect, Ui};
use kreate_i18n::Catalog;
use kreate_ui::theme::Theme;

use crate::lux::{written, LuxMap};
use crate::relight::{Level, Mixer, Source};
use crate::stills::Passes;

/// What was done to the mixer in a frame.
#[derive(Default)]
pub(super) struct Done {
    /// The picture is another.
    pub changed: bool,
    /// What `light.mix` is to do to the scene.
    pub apply: Option<String>,
}

/// The mixer's channels, one under the other.
pub(super) fn draw_mixer(
    ui: &mut Ui,
    catalog: &Catalog,
    mixer: &mut Mixer,
    passes: &Passes,
) -> Done {
    let theme = kreate_ui::theme::from_ui(ui);
    let mut done = Done::default();
    ui.horizontal(|ui| {
        ui.strong(catalog.get("mixer-title"));
        if !mixer.ready() {
            ui.spinner();
        }
    });
    if !mixer.ready() {
        ui.weak(catalog.get("mixer-preparing"));
    }
    ui.add_enabled_ui(mixer.ready(), |ui| {
        let room = (ui.available_height() - 64.0).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("mixer-channels")
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for i in mixer.live.clone() {
                    ui.push_id(i, |ui| {
                        done.changed |= draw_channel(ui, catalog, mixer, passes, i, &theme);
                    });
                    ui.add_space(4.0);
                }
            });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let reset = egui::Button::new(catalog.get("mixer-reset"));
            if ui.add_enabled(!mixer.untouched(), reset).clicked() {
                mixer.reset();
                done.changed = true;
            }
            let script = mixer.script(passes);
            let apply = egui::Button::new(catalog.get("mixer-apply"));
            let apply = ui
                .add_enabled(script.is_some(), apply)
                .on_hover_text(catalog.get("mixer-apply-hint"));
            if apply.clicked() {
                mixer.applied();
                done.apply = script;
            }
        });
    });
    done
}

fn name_of(catalog: &Catalog, passes: &Passes, i: usize) -> String {
    match passes.channels.get(i) {
        Some(c) if !c.name.is_empty() => c.name.clone(),
        Some(c) => catalog.get(match c.source {
            Source::World => "lights-world",
            Source::Glow => "mixer-glow",
            Source::Lamps(_) => "mixer-others",
        }),
        None => catalog.get("mixer-others"),
    }
}

fn draw_channel(
    ui: &mut Ui,
    catalog: &Catalog,
    mixer: &mut Mixer,
    passes: &Passes,
    i: usize,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    let alone = mixer.solo == Some(i);
    let level = &mut mixer.levels[i];
    ui.horizontal(|ui| {
        let switch = ui.checkbox(&mut level.on, "");
        changed |= switch.on_hover_text(catalog.get("lights-switch")).changed();
        // i18n-exempt: a mixing desk's letter
        let words = egui::RichText::new("S").strong();
        let (words, fill) = match alone {
            true => (words.color(theme.base), theme.accent),
            false => (words.color(theme.text_dim), theme.raised),
        };
        let solo = egui::Button::new(words)
            .fill(fill)
            .corner_radius(4)
            .min_size(vec2(20.0, 18.0));
        if ui
            .add(solo)
            .on_hover_text(catalog.get("mixer-solo"))
            .clicked()
        {
            mixer.solo = (!alone).then_some(i);
            changed = true;
        }
        let mut gel = level.gel;
        if ui.color_edit_button_rgb(&mut gel).changed() {
            level.gel = gel;
            changed = true;
        }
        let name = name_of(catalog, passes, i);
        // i18n-exempt: the user's own name for it, or a translated one
        ui.add(egui::Label::new(name).truncate());
    });
    ui.horizontal(|ui| {
        let slider = egui::Slider::new(&mut level.stops, -6.0..=6.0)
            .step_by(0.05)
            .custom_formatter(|v, _| format!("{v:+.2}"))
            .suffix(" EV");
        ui.spacing_mut().slider_width = (ui.available_width() - 86.0).max(60.0);
        let slider = ui.add(slider);
        changed |= slider.changed();
        if slider.double_clicked() {
            level.stops = Level::default().stops;
            changed = true;
        }
    });
    changed
}

/// The colours of the map of lux with what they stand for, over the picture's
/// right edge.
pub(super) fn draw_scale(ui: &Ui, over: Rect, map: &LuxMap, mean: &str) {
    const STEPS: usize = 48;
    let p = ui.painter_at(over);
    let height = (over.height() * 0.7).min(260.0);
    let bar = Rect::from_center_size(
        egui::pos2(over.right() - 84.0, over.center().y),
        vec2(14.0, height),
    );
    let paper = Rect::from_min_max(
        bar.min - vec2(10.0, 32.0),
        egui::pos2(over.right() - 6.0, bar.max.y + 12.0),
    );
    p.rect_filled(paper, 4.0, Color32::from_black_alpha(170));
    let span = (map.to / map.from).ln();
    let color = |t: f32| {
        let [r, g, b] = map.color(map.from * (span * t).exp());
        Color32::from_rgb(r, g, b)
    };
    let mut mesh = egui::Mesh::default();
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let y = egui::lerp(bar.max.y..=bar.min.y, t);
        mesh.colored_vertex(egui::pos2(bar.min.x, y), color(t));
        mesh.colored_vertex(egui::pos2(bar.max.x, y), color(t));
        if i > 0 {
            let at = i as u32 * 2;
            mesh.add_triangle(at - 2, at - 1, at);
            mesh.add_triangle(at - 1, at, at + 1);
        }
    }
    p.add(mesh);
    let font = egui::FontId::proportional(11.0);
    for mark in map.marks() {
        let t = (mark / map.from).ln() / span;
        let y = egui::lerp(bar.max.y..=bar.min.y, t);
        let stroke = egui::Stroke::new(1.0, Color32::WHITE);
        p.line_segment(
            [egui::pos2(bar.max.x, y), egui::pos2(bar.max.x + 4.0, y)],
            stroke,
        );
        p.text(
            egui::pos2(bar.max.x + 7.0, y),
            egui::Align2::LEFT_CENTER,
            written(mark),
            font.clone(),
            Color32::WHITE,
        );
    }
    p.text(
        egui::pos2(paper.min.x + 6.0, paper.min.y + 5.0),
        egui::Align2::LEFT_TOP,
        mean,
        font,
        Color32::WHITE,
    );
}
