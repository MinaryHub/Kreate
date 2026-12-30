//! What a feature's form has beside its numbers: where an extrude ends and
//! what a split cuts along, which features a pattern repeats, the faces a
//! shell takes off, the flanges of a sheet that are unlike the rest.

use egui::Ui;
use kreate_i18n::Catalog;
use kreate_reflect::{PropertyMap, PropertyValue as V};
use kreate_scene::feature::{Goal, Shape};
use kreate_scene::Document;
use kreate_ui::command::CommandQueue;

use crate::shell::FeatureRow;

/// Where an extrude ends, or what a split cuts along.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum End {
    /// An extrude's distance.
    #[default]
    Distance,
    /// An extrude's, past all of the part.
    Through,
    /// The face it has.
    Face,
    /// A face to be clicked once the form is closed.
    Pick,
    /// A construction plane.
    Plane(String),
    /// Square to one of the body's axes, for a split.
    Across(u32),
}

/// The construction planes there are, by name.
pub fn planes(doc: &Document) -> Vec<String> {
    use kreate_ops::ops::datum::{datum_of, Datum};
    let plane = |o: &kreate_scene::Object| matches!(datum_of(o), Some(Datum::Plane { .. }));
    let all = doc.objects().filter(|(_, o)| plane(o));
    all.map(|(_, o)| o.name.clone()).collect()
}

/// The choice of an end, as one of the form's rows: an extrude's, or what a
/// split cuts along.
pub fn choose_end(ui: &mut Ui, catalog: &Catalog, planes: &[String], end: &mut End, extrude: bool) {
    let named = |end: &End| match end {
        End::Distance => catalog.get("feature-end-distance"),
        End::Through => catalog.get("feature-end-through"),
        End::Face => catalog.get("feature-end-face"),
        End::Pick => catalog.get("feature-end-pick"),
        // i18n-exempt: a plane's name is the user's own text
        End::Plane(name) => name.clone(),
        End::Across(axis) => ["X", "Y", "Z"][(*axis as usize).min(2)].to_string(),
    };
    let mut choices = match extrude {
        true => vec![End::Distance, End::Through],
        false => Vec::new(),
    };
    if matches!(end, End::Face | End::Across(_)) {
        choices.push(end.clone());
    }
    choices.push(End::Pick);
    choices.extend(planes.iter().cloned().map(End::Plane));
    egui::ComboBox::from_id_salt("feature-end")
        .selected_text(named(end))
        .show_ui(ui, |ui| {
            for choice in choices {
                let name = named(&choice);
                ui.selectable_value(end, choice, name);
            }
        });
}

/// A feature a pattern could repeat.
#[derive(Clone, Debug, PartialEq)]
struct Choice {
    place: u32,
    label: String,
    on: bool,
    was: bool,
}

/// A flange unlike the plate's others.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FlangeRow {
    /// The middle of its edge, in the world.
    at: [f64; 3],
    height: f64,
    degrees: f64,
}

/// The form of one feature.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub end: End,
    was: End,
    planes: Vec<String>,
    /// How far along its axis a split is, as shown.
    along: f64,
    choices: Vec<Choice>,
    /// The faces a shell takes off that were clicked.
    faces: usize,
    more_faces: bool,
    flanges: Vec<FlangeRow>,
    /// The flanges as they were.
    before: Vec<FlangeRow>,
    /// A fillet's radius at the other end, as shown.
    radius2: f64,
}

impl Form {
    /// The form of the feature `row` is, lengths in units of `unit` metres.
    pub fn of(doc: &Document, row: &FeatureRow, rows: &[FeatureRow], unit: f64) -> Form {
        let mut form = Form {
            planes: planes(doc),
            ..Form::default()
        };
        let body = doc.objects().find(|(_, o)| o.name == row.body);
        let Some(f) = body.and_then(|(_, o)| o.features.get(row.index as usize)) else {
            return form;
        };
        let end = |goal: &Goal| match goal {
            Goal::Face(_) => End::Face,
            Goal::Across { axis, .. } => End::Across(*axis),
            Goal::Plane(uid) => {
                let plane = doc.object_by_uid(*uid).and_then(|id| doc.object(id));
                plane.map_or(End::Face, |o| End::Plane(o.name.clone()))
            }
        };
        match &f.shape {
            Shape::Extrude { more, .. } => {
                form.end = match &more.to {
                    Some(goal) => end(goal),
                    None if more.through => End::Through,
                    None => End::Distance,
                };
            }
            Shape::Split { by, .. } => {
                form.end = end(by);
                if let Goal::Across { at, .. } = by {
                    form.along = at / unit;
                }
            }
            Shape::Shell { open_faces, .. } => form.faces = open_faces.len(),
            Shape::Round { radius2, .. } => form.radius2 = radius2 / unit,
            Shape::SheetMetal { own, .. } => {
                let place = doc.object_by_uid(f.sketch).map(|s| doc.world_transform(s));
                let place = place.unwrap_or_default();
                let world =
                    |at: [f64; 2]| place.transform_point3(glam::DVec2::from(at).extend(0.0));
                let row = |own: &kreate_scene::feature::OwnFlange| FlangeRow {
                    at: world(own.at).to_array(),
                    height: own.height / unit,
                    degrees: own.angle.to_degrees(),
                };
                form.flanges = own.iter().map(row).collect();
                form.before.clone_from(&form.flanges);
            }
            _ => {}
        }
        if let Some(of) = f.repeats() {
            // With none named it repeats the one before it.
            let before = rows.iter().filter(|r| !r.is_sketch && r.body == row.body);
            let before: Vec<&FeatureRow> = before.filter(|r| r.index < row.index).collect();
            let last = before.iter().rev().find(|r| repeated(r)).map(|r| r.index);
            let on = |r: &FeatureRow| match of.is_empty() {
                true => Some(r.index) == last,
                false => of.contains(&r.feature_order),
            };
            let choices = before.iter().filter(|r| repeated(r));
            form.choices = choices
                .map(|r| Choice {
                    place: r.index,
                    label: r.label.clone(),
                    on: on(r),
                    was: on(r),
                })
                .collect();
        }
        form.was = form.end.clone();
        form
    }

    /// The rows for a feature of this kind, after those of its numbers.
    pub fn rows(&mut self, ui: &mut Ui, catalog: &Catalog, kind: &str, suffix: &str) {
        match kind {
            "extrude" => {
                ui.end_row();
                ui.label(catalog.get("feature-end"));
                choose_end(ui, catalog, &self.planes, &mut self.end, true);
            }
            "split" => {
                ui.label(catalog.get("feature-split-along"));
                choose_end(ui, catalog, &self.planes, &mut self.end, false);
                if matches!(self.end, End::Across(_)) {
                    ui.end_row();
                    ui.label(catalog.get("feature-distance"));
                    let along = egui::DragValue::new(&mut self.along).speed(0.1);
                    ui.add(along.suffix(suffix));
                }
            }
            "pattern" | "circular" | "mirror" if !self.choices.is_empty() => {
                ui.end_row();
                ui.label(catalog.get("feature-repeats"));
                ui.vertical(|ui| {
                    for choice in &mut self.choices {
                        ui.checkbox(&mut choice.on, &choice.label);
                    }
                });
            }
            "shell" => {
                ui.end_row();
                ui.label(catalog.get("feature-open-faces"));
                ui.horizontal(|ui| {
                    ui.label(self.faces.to_string());
                    ui.toggle_value(&mut self.more_faces, catalog.get("feature-open-faces-pick"))
                        .on_hover_text(catalog.get("feature-open-faces-hint"));
                });
            }
            "fillet" => {
                ui.end_row();
                ui.label(catalog.get("feature-radius2"));
                let far = egui::DragValue::new(&mut self.radius2).speed(0.1);
                ui.add(far.range(0.0..=10000.0).suffix(suffix))
                    .on_hover_text(catalog.get("feature-radius2-hint"));
            }
            "sheet_metal" => {
                for flange in &mut self.flanges {
                    ui.end_row();
                    ui.label(catalog.get("feature-own-flange"));
                    ui.horizontal(|ui| {
                        let height = egui::DragValue::new(&mut flange.height).speed(0.1);
                        ui.add(height.range(0.0..=100000.0).suffix(suffix));
                        let turn = egui::DragValue::new(&mut flange.degrees).speed(1.0);
                        ui.add(turn.range(-180.0..=180.0).suffix("°"));
                    });
                }
            }
            _ => {}
        }
    }

    /// Whether every choice is one that can be made: a pattern repeats
    /// something.
    pub fn ready(&self) -> bool {
        self.choices.is_empty() || self.choices.iter().any(|c| c.on)
    }

    /// What the form says, for `feature.set`.
    pub fn write(&self, kind: &str, p: &mut PropertyMap, unit: f64) {
        match kind {
            "extrude" => {
                p.set("through", V::Bool(self.end == End::Through));
                match &self.end {
                    End::Plane(name) if self.end != self.was => {
                        p.set("to_plane", V::Text(name.clone()));
                    }
                    End::Distance => p.set("to_distance", V::Bool(true)),
                    _ => {}
                }
            }
            "split" => match &self.end {
                End::Plane(name) if self.end != self.was => {
                    p.set("to_plane", V::Text(name.clone()));
                }
                End::Across(_) => {
                    p.set("aux_flags", V::Int(4));
                    p.set("aux_f64", V::Float(self.along * unit));
                }
                _ => {}
            },
            "pattern" | "circular" | "mirror" if self.choices.iter().any(|c| c.on != c.was) => {
                let on = self.choices.iter().filter(|c| c.on);
                p.set("features", V::Ints(on.map(|c| c.place).collect()));
            }
            "fillet" => {
                p.set("aux_flags", V::Int(1 | 4));
                p.set("aux_f64", V::Float(self.radius2 * unit));
            }
            _ => {}
        }
    }

    /// What is still to be done once the feature is set: flanges, and faces to
    /// be clicked.
    pub fn after(&self, row: &FeatureRow, queue: &mut CommandQueue, unit: f64) {
        for (now, was) in self.flanges.iter().zip(&self.before) {
            if now == was {
                continue;
            }
            let mut p = PropertyMap::new();
            p.set("body", V::Text(row.body.clone()));
            p.set("edges", V::Floats(now.at.to_vec()));
            p.set("height", V::Float(now.height * unit));
            p.set("angle", V::Float(now.degrees.to_radians()));
            queue.run("feature.flange", p);
        }
        if self.end == End::Pick || self.more_faces {
            let mut p = PropertyMap::new();
            p.set("body", V::Text(row.body.clone()));
            p.set("index", V::Int(i64::from(row.index)));
            p.set("faces", V::Bool(self.more_faces));
            queue.dispatch("app.feature_pick", p);
        }
    }
}

/// Whether a pattern can repeat the feature a row is.
fn repeated(row: &FeatureRow) -> bool {
    !matches!(
        row.kind.as_str(),
        "fillet" | "chamfer" | "shell" | "draft" | "split" | "sketch"
    )
}
