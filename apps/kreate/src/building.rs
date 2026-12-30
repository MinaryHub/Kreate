//! The storeys and the grid of a building: the panel that lists them, the
//! grid as it is drawn over the scene, and the walls being drawn.

use std::collections::HashMap;

use egui::{Align2, Color32, FontId, Key, Pos2, Stroke, TextEdit, Ui};
use glam::{DVec2, DVec3};
use kreate_i18n::Catalog;
use kreate_ops::ops::sheet::PLAN_HEIGHT;
use kreate_reflect::{display_length_unit, format_length, PropertyMap, PropertyValue};
use kreate_scene::design::Storey;
use kreate_scene::Document;
use kreate_ui::command::{Command, CommandQueue};
use kreate_ui::object_glyph::Projector;

/// How thick the floor between two storeys is taken to be: the walls of one
/// go up to it.
const SLAB: f64 = 0.2;
/// How high walls are where there is no storey.
const HEIGHT: f64 = 2.7;

/// The walls being drawn, as they are shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WallPreview {
    /// Their corners, the last where the pointer is.
    pub points: Vec<DVec2>,
    pub guides: Vec<[DVec2; 2]>,
    pub level: f64,
    pub thickness: f64,
    /// What is being typed, for the last of them.
    pub typed: String,
}

/// What the panel remembers.
#[derive(Default)]
pub struct BuildingDesk {
    /// The storey that is worked on, by its name: walls are drawn on its
    /// floor.
    pub storey: Option<String>,
    /// Shown cut over its floor, from above.
    pub in_plan: bool,
    /// The thickness of the walls that are drawn.
    pub thickness: Option<f64>,
    /// From one grid line to the next.
    pub spacing: Option<f64>,
    /// What is being typed: of what, and which of its values.
    typed: HashMap<(String, u8), String>,
    /// The panel is to be opened and brought into sight.
    pub show: bool,
    pub walls: Option<WallPreview>,
}

impl BuildingDesk {
    fn storey<'a>(&self, doc: &'a Document) -> Option<&'a Storey> {
        let name = self.storey.as_ref()?;
        doc.design.storeys.iter().find(|s| s.name == *name)
    }

    /// The floor walls are drawn on, and how high they go: those of the
    /// storey worked on; else of the one the 3D cursor is in; else the
    /// cursor's height.
    pub fn floor(&self, doc: &Document) -> (f64, f64) {
        let z = doc.cursor.z;
        let within = |s: &&Storey| s.level <= z + 1e-6 && z < s.level + s.height;
        let there = || doc.design.storeys.iter().find(within);
        match self.storey(doc).or_else(there) {
            Some(s) => (s.level, (s.height - SLAB).max(0.5)),
            None => (z, HEIGHT),
        }
    }

    pub fn wall_thickness(&self) -> f64 {
        self.thickness.unwrap_or(0.2)
    }
}

fn params<const N: usize>(all: [(&'static str, PropertyValue); N]) -> PropertyMap {
    crate::sheets::params(all)
}

fn text(s: impl Into<String>) -> PropertyValue {
    PropertyValue::Text(s.into())
}

/// A length typed: a number alone is in the unit lengths are shown in.
fn length(typed: &str) -> Option<f64> {
    let one = display_length_unit().metres();
    let v = match typed.trim().parse::<f64>() {
        Ok(n) => n * one,
        Err(_) => kreate_scene::expression::evaluate_in(typed.trim(), one, &|_| None).ok()?,
    };
    v.is_finite().then_some(v)
}

/// The cut a storey is looked down into from.
fn cut(level: Option<f64>) -> PropertyMap {
    params([
        ("enabled", PropertyValue::Bool(level.is_some())),
        ("axis", PropertyValue::Enum(2)),
        ("offset", PropertyValue::Float(level.unwrap_or(0.0))),
        ("flip", PropertyValue::Bool(false)),
        ("cap", PropertyValue::Bool(true)),
    ])
}

/// A field that says what it was changed to when it is entered or left.
fn field(
    ui: &mut Ui,
    typed: &mut HashMap<(String, u8), String>,
    key: (String, u8),
    now: &str,
    wide: f32,
) -> Option<String> {
    let mut buffer = typed.get(&key).cloned().unwrap_or_else(|| now.to_string());
    let id = egui::Id::new(("building-field", &key));
    // Of its own width: a table would give it what the column had.
    let edit = TextEdit::singleline(&mut buffer).id(id).desired_width(wide);
    let r = ui.add_sized([wide, ui.spacing().interact_size.y], edit);
    if r.changed() {
        typed.insert(key.clone(), buffer.clone());
    }
    if r.lost_focus() {
        let left = ui.input(|i| i.key_pressed(Key::Escape));
        let was = typed.remove(&key);
        let to = buffer.trim();
        if was.is_some() && !left && !to.is_empty() && to != now {
            return Some(to.to_string());
        }
    }
    None
}

/// The storeys, from the highest down, and the grid.
pub fn panel(
    ui: &mut Ui,
    desk: &mut BuildingDesk,
    doc: &Document,
    c: &Catalog,
    queue: &mut CommandQueue,
) {
    let t = |k: &str| c.get(k);
    if desk.storey.is_some() && desk.storey(doc).is_none() {
        desk.storey = None;
    }
    desk.in_plan &= doc.design.section.is_some();
    storeys(ui, desk, doc, c, queue);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(t("building-storey-add"))
            .on_hover_text(t("op-building-storey-add-desc"))
            .clicked()
        {
            queue.run("building.storey_add", PropertyMap::new());
        }
        let walls = doc
            .objects()
            .any(|(_, o)| kreate_scene::modifier::is_wall(o));
        if ui
            .add_enabled(walls, egui::Button::new(t("building-storeys-find")))
            .on_hover_text(t("op-building-storeys-find-desc"))
            .clicked()
        {
            queue.run("building.storeys_find", PropertyMap::new());
        }
        let any = !doc.design.storeys.is_empty();
        if ui
            .add_enabled(any, egui::Button::new(t("building-storey-copy")))
            .on_hover_text(t("op-building-storey-copy-desc"))
            .clicked()
        {
            let of = desk.storey.clone().unwrap_or_default();
            queue.run("building.storey_copy", params([("storey", text(of))]));
        }
        if desk.in_plan && ui.button(t("building-whole")).clicked() {
            desk.in_plan = false;
            queue.run("scene.section_set", cut(None));
        }
    });
    ui.separator();
    grid(ui, desk, doc, c, queue);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(t("building-wall-thickness"));
        let now = format_length(desk.wall_thickness());
        let key = ("walls".to_string(), 9);
        if let Some(v) = field(ui, &mut desk.typed, key, &now, 80.0) {
            desk.thickness = length(&v).filter(|v| (0.01..=2.0).contains(v));
        }
        if ui
            .button(t("arch-draw-walls"))
            .on_hover_text(t("wall-pen-prompt"))
            .clicked()
        {
            queue.dispatch("app.draw_walls", PropertyMap::new());
        }
    });
}

fn storeys(
    ui: &mut Ui,
    desk: &mut BuildingDesk,
    doc: &Document,
    c: &Catalog,
    queue: &mut CommandQueue,
) {
    let t = |k: &str| c.get(k);
    let all = &doc.design.storeys;
    if all.is_empty() {
        ui.weak(t("building-no-storeys"));
        return;
    }
    let wide = ((ui.available_width() - 106.0) / 3.0).clamp(44.0, 110.0);
    egui::Grid::new("building-storeys")
        .num_columns(5)
        .show(ui, |ui| {
            ui.label("");
            ui.weak(t("building-name"));
            ui.weak(t("building-level"));
            ui.weak(t("building-height"));
            ui.end_row();
            for s in all.iter().rev() {
                let on = desk.storey.as_ref() == Some(&s.name);
                if ui
                    .selectable_label(on && desk.in_plan, t("building-plan"))
                    .on_hover_text(t("building-plan-hint"))
                    .clicked()
                {
                    let shut = on && desk.in_plan;
                    desk.in_plan = !shut;
                    desk.storey = Some(s.name.clone());
                    if shut {
                        queue.run("scene.section_set", cut(None));
                    } else {
                        queue.run("scene.section_set", cut(Some(s.level + PLAN_HEIGHT)));
                        queue.push(Command::SnapToAxis(kreate_render::ViewAxis::PosZ));
                    }
                }
                let values = [
                    (0, "name", s.name.clone()),
                    (1, "level", format_length(s.level)),
                    (2, "height", format_length(s.height)),
                ];
                for (k, _, now) in values {
                    let key = (s.name.clone(), k);
                    let Some(v) = field(ui, &mut desk.typed, key, &now, wide) else {
                        continue;
                    };
                    let value = match k {
                        0 => {
                            if on {
                                desk.storey = Some(v.clone());
                            }
                            v
                        }
                        _ => match length(&v) {
                            // i18n-exempt: a number, in metres
                            Some(v) => format!("{v}"),
                            None => continue,
                        },
                    };
                    queue.run(
                        "building.storey_set",
                        params([
                            ("storey", text(&s.name)),
                            ("property", PropertyValue::Enum(k.into())),
                            ("value", text(value)),
                        ]),
                    );
                }
                if ui
                    .small_button("×")
                    .on_hover_text(t("op-building-storey-remove"))
                    .clicked()
                {
                    queue.run(
                        "building.storey_remove",
                        params([("storey", text(&s.name))]),
                    );
                }
                ui.end_row();
            }
        });
}

fn grid(
    ui: &mut Ui,
    desk: &mut BuildingDesk,
    doc: &Document,
    c: &Catalog,
    queue: &mut CommandQueue,
) {
    let t = |k: &str| c.get(k);
    let all = &doc.design.grid;
    if all.is_empty() {
        ui.weak(t("building-no-grid"));
    }
    egui::Grid::new("building-grid")
        .num_columns(4)
        .show(ui, |ui| {
            for g in all {
                // i18n-exempt: the names of the axes
                ui.label(["X", "Y"][g.axis.min(1) as usize]);
                for (k, now, wide) in [(3, g.name.clone(), 50.0), (4, format_length(g.at), 90.0)] {
                    let key = (g.name.clone(), k);
                    let Some(v) = field(ui, &mut desk.typed, key, &now, wide) else {
                        continue;
                    };
                    let value = match k {
                        3 => v,
                        _ => match length(&v) {
                            // i18n-exempt: a number, in metres
                            Some(v) => format!("{v}"),
                            None => continue,
                        },
                    };
                    queue.run(
                        "building.grid_set",
                        params([
                            ("line", text(&g.name)),
                            ("property", PropertyValue::Enum(u32::from(k == 4))),
                            ("value", text(value)),
                        ]),
                    );
                }
                if ui
                    .small_button("×")
                    .on_hover_text(t("op-building-grid-remove"))
                    .clicked()
                {
                    queue.run("building.grid_remove", params([("line", text(&g.name))]));
                }
                ui.end_row();
            }
        });
    ui.horizontal_wrapped(|ui| {
        ui.label(t("building-spacing"));
        let spacing = desk.spacing.unwrap_or(6.0);
        let key = ("grid".to_string(), 8);
        if let Some(v) = field(ui, &mut desk.typed, key, &format_length(spacing), 70.0) {
            desk.spacing = length(&v).filter(|v| *v > 0.01);
        }
        for (axis, key) in [(0, "building-grid-x"), (1, "building-grid-y")] {
            if ui
                .button(t(key))
                .on_hover_text(t("op-building-grid-add-desc"))
                .clicked()
            {
                queue.run(
                    "building.grid_add",
                    params([
                        ("axis", PropertyValue::Enum(axis)),
                        ("after_last", PropertyValue::Bool(true)),
                        ("spacing", PropertyValue::Float(spacing)),
                    ]),
                );
            }
        }
    });
}

/// A straight line of the world, drawn as far as it is before the eye.
fn line(painter: &egui::Painter, p: &Projector, a: DVec3, b: DVec3, stroke: Stroke) {
    // In pieces: one end may be behind the eye.
    const PIECES: u32 = 16;
    let at = |i: u32| p.project(a.lerp(b, f64::from(i) / f64::from(PIECES)));
    if let (Some(a), Some(b)) = (at(0), at(PIECES)) {
        painter.line_segment([a, b], stroke);
        return;
    }
    for i in 0..PIECES {
        if let (Some(a), Some(b)) = (at(i), at(i + 1)) {
            painter.line_segment([a, b], stroke);
        }
    }
}

/// The grid on the floor that is worked on, and the walls being drawn.
pub fn draw_over(
    painter: &egui::Painter,
    projector: &Projector,
    doc: &Document,
    desk: &BuildingDesk,
) {
    let grid = &doc.design.grid;
    if !grid.is_empty() {
        let level = desk.floor(doc).0;
        // Past the walls, and past each other.
        let mut lo = DVec2::INFINITY;
        let mut hi = DVec2::NEG_INFINITY;
        for g in grid {
            let k = g.axis.min(1) as usize;
            lo[k] = lo[k].min(g.at);
            hi[k] = hi[k].max(g.at);
        }
        for w in kreate_ops::ops::walls::wall_runs(doc) {
            lo = lo.min(w.from).min(w.to);
            hi = hi.max(w.from).max(w.to);
        }
        for k in 0..2 {
            if !lo[k].is_finite() {
                (lo[k], hi[k]) = (-5.0, 5.0);
            }
        }
        let past = ((hi - lo).max_element() * 0.08).clamp(1.0, 5.0);
        let ink = Color32::from_rgb(150, 170, 205);
        for g in grid {
            let k = g.axis.min(1) as usize;
            let (mut a, mut b) = (lo - past, hi + past);
            a[k] = g.at;
            b[k] = g.at;
            let (a, b) = (a.extend(level), b.extend(level));
            line(
                painter,
                projector,
                a,
                b,
                Stroke::new(1.0, ink.gamma_multiply(0.7)),
            );
            for (end, other) in [(a, b), (b, a)] {
                let Some(at) = projector.project(end) else {
                    continue;
                };
                let way = projector
                    .project(end.lerp(other, 0.01))
                    .map_or(egui::Vec2::ZERO, |q| (at - q).normalized());
                let middle = at + way * 11.0;
                painter.circle(
                    middle,
                    11.0,
                    Color32::from_black_alpha(140),
                    Stroke::new(1.0, ink),
                );
                painter.text(
                    middle,
                    Align2::CENTER_CENTER,
                    &g.name,
                    FontId::proportional(12.0),
                    Color32::WHITE,
                );
            }
        }
    }
    if let Some(walls) = &desk.walls {
        draw_walls(painter, projector, walls);
    }
}

fn draw_walls(painter: &egui::Painter, projector: &Projector, w: &WallPreview) {
    let ink = Color32::from_rgb(255, 214, 90);
    let see = |p: DVec2| projector.project(p.extend(w.level));
    for [a, b] in &w.guides {
        let stroke = Stroke::new(1.0, Color32::from_rgb(120, 200, 255));
        line(
            painter,
            projector,
            a.extend(w.level),
            b.extend(w.level),
            stroke,
        );
    }
    let last = w.points.len().saturating_sub(2);
    for (i, s) in w.points.windows(2).enumerate() {
        let way = (s[1] - s[0]).normalize_or_zero();
        let aside = way.perp() * w.thickness * 0.5;
        // With its corners' squares, so that they look joined.
        let over = way * w.thickness * 0.5;
        let ring = [
            s[0] - over + aside,
            s[1] + over + aside,
            s[1] + over - aside,
            s[0] - over - aside,
        ];
        let ring: Vec<Pos2> = ring.into_iter().filter_map(see).collect();
        if ring.len() == 4 {
            painter.add(egui::Shape::convex_polygon(
                ring,
                ink.gamma_multiply(0.22),
                Stroke::new(1.0, ink),
            ));
        }
        let Some(at) = see((s[0] + s[1]) * 0.5) else {
            continue;
        };
        let typing = i == last && !w.typed.is_empty();
        let words = if typing {
            // i18n-exempt: a number and its unit, as it is typed
            format!("{}| {}", w.typed, display_length_unit().symbol())
        } else {
            format_length(s[0].distance(s[1]))
        };
        let galley = painter.layout_no_wrap(words, FontId::proportional(13.0), Color32::BLACK);
        let size = galley.size() + egui::vec2(8.0, 4.0);
        let rect = egui::Rect::from_center_size(at + egui::vec2(0.0, -16.0), size);
        painter.rect_filled(rect, 3.0, ink);
        painter.galley(rect.min + egui::vec2(4.0, 2.0), galley, Color32::BLACK);
    }
    for p in &w.points {
        if let Some(p) = see(*p) {
            painter.circle_filled(p, 3.0, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walls_are_drawn_on_the_storey_worked_on() {
        let mut doc = Document::new();
        let mut desk = BuildingDesk::default();
        doc.cursor = DVec3::new(1.0, 2.0, 0.5);
        assert_eq!(desk.floor(&doc), (0.5, HEIGHT));
        for (name, level) in [("1F", 0.0), ("2F", 3.0)] {
            doc.design.storeys.push(Storey {
                name: name.into(),
                level,
                height: 3.0,
            });
        }
        // The one the cursor is in, or the one that was chosen.
        assert_eq!(desk.floor(&doc).0, 0.0);
        desk.storey = Some("2F".into());
        assert_eq!(desk.floor(&doc).0, 3.0);
        assert!((desk.floor(&doc).1 - 2.8).abs() < 1e-9);
    }

    /// The keys the panel asks for, read out of it.
    #[test]
    fn every_word_in_the_panel_is_in_the_catalogs() {
        let source = include_str!("building.rs");
        let source = source.split("#[cfg(test)]").next().unwrap();
        let ours = |s: &&str| {
            let starts = ["building-", "op-building-", "arch-", "wall-pen-"];
            starts.iter().any(|p| s.starts_with(p)) && !s.contains(' ')
        };
        let mut keys: Vec<&str> = source.split('"').filter(ours).collect();
        // What widgets are told apart by, and no words.
        keys.retain(|k| !["building-field", "building-storeys", "building-grid"].contains(k));
        keys.extend([
            "panel-building",
            "wall-pen-too-few",
            "op-app-draw-walls-desc",
        ]);
        assert!(keys.len() > 20, "{}", keys.len());
        for locale in ["en", "ko"] {
            let catalog = crate::shell::load_catalog(locale);
            for key in &keys {
                assert!(catalog.has(key), "{locale}: {key}");
            }
        }
    }
}
