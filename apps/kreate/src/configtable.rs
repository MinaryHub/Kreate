//! The makes of one design as a table, under its parameters: a column for each
//! configuration, a row for each parameter and for each feature of the body.

use std::collections::HashMap;

use egui::Ui;
use kreate_i18n::Catalog;
use kreate_reflect::{PropertyMap, PropertyValue as V};
use kreate_scene::design::Configuration;
use kreate_scene::{Document, Uid};
use kreate_ui::CommandQueue;

use crate::shell::FeatureRow;

/// A feature that a configuration can leave out.
struct Row<'a> {
    body: &'a str,
    uid: Uid,
    order: u64,
    label: &'a str,
}

/// The features the table is to have rows for: the active body's, and any
/// other a configuration leaves out.
fn rows<'a>(doc: &Document, table: &[Configuration], features: &'a [FeatureRow]) -> Vec<Row<'a>> {
    let active = doc.selection.active.and_then(|id| doc.object(id));
    let active = active.map(|o| o.name.as_str());
    let mut out = Vec::new();
    for f in features.iter().filter(|f| !f.is_sketch) {
        let Some((id, _)) = doc.objects().find(|(_, o)| o.name == f.body) else {
            continue;
        };
        let Some(uid) = doc.object_uid(id) else {
            continue;
        };
        let left_out = |c: &Configuration| c.left_out.contains(&(uid, f.feature_order));
        if Some(f.body.as_str()) == active || table.iter().any(left_out) {
            out.push(Row {
                body: &f.body,
                uid,
                order: f.feature_order,
                label: &f.label,
            });
        }
    }
    out
}

/// Every configuration as it is now: the one the design is, from the design.
fn table(doc: &Document) -> Vec<Configuration> {
    let all = doc.design.configurations.iter().enumerate();
    all.map(|(i, c)| match Some(i) == doc.design.configuration {
        true => doc.as_configuration(&c.name),
        false => c.clone(),
    })
    .collect()
}

/// Draws the table. `typed` holds what is being typed into its fields.
pub fn draw(
    ui: &mut Ui,
    catalog: &Catalog,
    doc: &Document,
    features: &[FeatureRow],
    typed: &mut HashMap<String, String>,
    queue: &mut CommandQueue,
) {
    if doc.design.parameters.is_empty() && !features.iter().any(|f| !f.is_sketch) {
        return;
    }
    ui.separator();
    let table = table(doc);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(catalog.get("config-title")).strong());
        let add = ui.small_button(catalog.get("config-add"));
        if add.on_hover_text(catalog.get("config-add-hint")).clicked() {
            queue.run("design.config_add", PropertyMap::new());
        }
    });
    if table.is_empty() {
        ui.weak(catalog.get("config-hint"));
        return;
    }
    let of = |c: &Configuration| {
        let mut p = PropertyMap::new();
        p.set("name", V::Text(c.name.clone()));
        p
    };
    egui::ScrollArea::horizontal()
        .id_salt("config-table")
        .show(ui, |ui| {
            egui::Grid::new("config-grid").striped(true).show(ui, |ui| {
                ui.label("");
                for (i, c) in table.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let now = Some(i) == doc.design.configuration;
                        // i18n-exempt: the configuration's own name
                        let name = ui.selectable_label(now, &c.name);
                        if name.on_hover_text(catalog.get("config-use-hint")).clicked() && !now {
                            queue.run("design.config_use", of(c));
                        }
                        ui.menu_button("…", |ui| {
                            let to = field(ui, typed, &format!("{}\u{1}", c.name), &c.name, 120.0);
                            if let Some(to) = to {
                                let mut p = of(c);
                                p.set("to", V::Text(to));
                                queue.run("design.config_rename", p);
                                ui.close();
                            }
                            if ui.button(catalog.get("config-remove")).clicked() {
                                queue.run("design.config_remove", of(c));
                                ui.close();
                            }
                        });
                    });
                }
                ui.end_row();
                for p in &doc.design.parameters {
                    // i18n-exempt: the parameter's own name
                    ui.label(&p.name);
                    for c in &table {
                        let value = c.values.iter().find(|(name, _)| *name == p.name);
                        let value = value.map_or(p.expression.as_str(), |(_, value)| value);
                        let key = format!("{}\u{1}{}", c.name, p.name);
                        if let Some(value) = field(ui, typed, &key, value, 72.0) {
                            let mut m = of(c);
                            m.set("parameter", V::Text(p.name.clone()));
                            m.set("value", V::Text(value));
                            queue.run("design.config_set", m);
                        }
                    }
                    ui.end_row();
                }
                for row in rows(doc, &table, features) {
                    // i18n-exempt: the feature's own name
                    ui.label(row.label).on_hover_text(row.body);
                    for c in &table {
                        let mut there = !c.left_out.contains(&(row.uid, row.order));
                        let has = ui.checkbox(&mut there, "");
                        if has.on_hover_text(catalog.get("config-has-hint")).changed() {
                            let mut m = of(c);
                            m.set("body", V::Text(row.body.to_string()));
                            m.set("index", V::Int(row.order as i64));
                            m.set("present", V::Bool(there));
                            queue.run("design.config_feature", m);
                        }
                    }
                    ui.end_row();
                }
            });
        });
}

/// A field that says what was typed once it is left, and nothing when that is
/// what was there; Escape is "never mind".
pub(crate) fn field(
    ui: &mut Ui,
    typed: &mut HashMap<String, String>,
    key: &str,
    value: &str,
    width: f32,
) -> Option<String> {
    let mut text = typed.get(key).cloned().unwrap_or_else(|| value.to_string());
    let id = ui.id().with(key);
    let shown = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .desired_width(width),
    );
    if shown.changed() {
        typed.insert(key.to_string(), text.clone());
    }
    if !shown.lost_focus() {
        return None;
    }
    typed.remove(key);
    let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let text = text.trim().to_string();
    (!escaped && !text.is_empty() && text != value).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2};
    use kreate_ops::operator::{Context, Mode};
    use kreate_ops::{History, OperatorRegistry};
    use kreate_ui::Command;

    struct Rig {
        doc: Document,
        registry: OperatorRegistry,
        history: History,
        catalog: Catalog,
        ctx: egui::Context,
        typed: HashMap<String, String>,
        /// What the last frame had written, and where.
        said: Vec<(String, Pos2)>,
        time: f64,
    }

    impl Rig {
        fn new(script: &str) -> Rig {
            let mut registry = OperatorRegistry::new();
            kreate_ops::register_builtin(&mut registry);
            let mut rig = Rig {
                doc: Document::new(),
                registry,
                history: History::new(),
                catalog: crate::shell::load_catalog("en"),
                ctx: egui::Context::default(),
                typed: HashMap::new(),
                said: Vec::new(),
                time: 0.0,
            };
            kreate_ui::install_fonts(&rig.ctx);
            for line in script.lines() {
                let call = kreate_ops::script::parse_call(&rig.registry, line).expect(line);
                rig.run(call.op_id, &call.params);
                // What is made is what is worked on.
                let mut all = rig.doc.objects();
                let body = all.find(|(_, o)| !o.features.is_empty());
                let body = body.map(|(id, _)| id);
                drop(all);
                rig.doc.selection.active = body.or(rig.doc.selection.active);
            }
            rig.frame(vec![]);
            rig.frame(vec![]);
            rig
        }

        fn run(&mut self, op: &str, params: &PropertyMap) {
            let ctx = Context { mode: Mode::Object };
            self.history
                .dispatch(&self.registry, &mut self.doc, &ctx, op, params)
                .unwrap_or_else(|e| panic!("{op}: {e}"));
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.2;
            let size = egui::vec2(700.0, 400.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let rows = crate::sketching::feature_rows(&self.doc, &self.catalog, &|_| Vec::new());
            let mut queue = CommandQueue::new();
            let ctx = self.ctx.clone();
            let out = ctx.run_ui(input, |ui| {
                draw(
                    ui,
                    &self.catalog,
                    &self.doc,
                    &rows,
                    &mut self.typed,
                    &mut queue,
                );
            });
            self.said.clear();
            for clipped in &out.shapes {
                if let egui::Shape::Text(t) = &clipped.shape {
                    let middle = t.pos + t.galley.size() * 0.5;
                    self.said.push((t.galley.text().to_string(), middle));
                }
            }
            for command in queue.drain() {
                match command {
                    Command::RunOperator { op_id, params, .. } => self.run(&op_id, &params),
                    other => panic!("{other:?}"),
                }
            }
        }

        /// The places a text is written at, from the left.
        fn at(&self, text: &str) -> Vec<Pos2> {
            let all = self.said.iter().filter(|(t, _)| t == text);
            let mut all: Vec<Pos2> = all.map(|(_, at)| *at).collect();
            all.sort_by(|a, b| a.x.total_cmp(&b.x));
            all
        }

        fn click(&mut self, at: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        }

        fn value(&self, name: &str) -> f64 {
            let p = self.doc.design.parameters.iter().find(|p| p.name == name);
            p.expect(name).value
        }
    }

    #[test]
    fn a_design_is_made_another_by_its_name_and_a_cell_is_typed_into() {
        let mut rig = Rig::new(
            "kreate.ops.design.parameter_set(name=\"width\", expression=\"40\")\n\
             kreate.ops.design.config_add(name=\"Short\")\n\
             kreate.ops.design.config_add(name=\"Long\")\n\
             kreate.ops.design.config_set(name=\"Long\", parameter=\"width\", value=\"90\")",
        );
        assert_eq!(rig.value("width"), 90.0);
        rig.click(rig.at("Short")[0]);
        assert_eq!(rig.doc.design.configuration, Some(0));
        assert_eq!(rig.value("width"), 40.0);
        // The long one is changed while the design is the short one.
        rig.click(rig.at("90")[0]);
        rig.key(Key::A, Modifiers::COMMAND);
        rig.frame(vec![Event::Text("95".into())]);
        rig.key(Key::Enter, Modifiers::NONE);
        rig.frame(vec![]);
        assert_eq!(rig.value("width"), 40.0);
        rig.click(rig.at("Long")[0]);
        assert_eq!(rig.value("width"), 95.0);
        // Escape leaves a cell as it was.
        rig.click(rig.at("95")[0]);
        rig.frame(vec![Event::Text("1".into())]);
        rig.key(Key::Escape, Modifiers::NONE);
        rig.frame(vec![]);
        assert_eq!(rig.value("width"), 95.0);
        assert!(rig.typed.is_empty());
    }

    #[test]
    fn a_feature_is_left_out_of_one_and_not_of_the_other() {
        let mut rig = Rig::new(
            "kreate.ops.draft.new(plane=\"xy\")\n\
             kreate.ops.draft.rectangle(a=(0, 0, 0), b=(0.04, 0.04, 0))\n\
             kreate.ops.feature.extrude(distance=0.01)\n\
             kreate.ops.feature.shell(thickness=0.002)\n\
             kreate.ops.design.config_add(name=\"Full\")\n\
             kreate.ops.design.config_add(name=\"Hollow\")",
        );
        let body = rig.doc.objects().find(|(_, o)| o.features.len() == 2);
        let id = body.expect("a body").0;
        // The box under the name of the first, in the shell's row.
        let names: Vec<String> = rig.said.iter().map(|(t, _)| t.clone()).collect();
        let shell = rig.said.iter().find(|(t, _)| t.starts_with("Shell"));
        let shell = shell.unwrap_or_else(|| panic!("{names:?}")).1;
        let full = rig.at("Full")[0];
        rig.click(Pos2::new(full.x - 14.0, shell.y));
        let suppressed = |rig: &Rig| rig.doc.object(id).expect("a body").features[1].suppressed;
        assert!(!suppressed(&rig), "the design is the other one");
        assert_eq!(rig.doc.design.configurations[0].left_out.len(), 1);
        rig.click(full);
        assert!(suppressed(&rig));
    }
}
