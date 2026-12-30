//! What the design's parameters hold of a building's element, under its
//! sizes: a room as wide as `span`, a stair as high as `storey`.

use std::collections::HashMap;

use egui::Ui;
use kreate_i18n::Catalog;
use kreate_reflect::{PropertyDesc, PropertyMap, PropertyValue as V, Unit};
use kreate_scene::design::{Bound, DesignSettings};
use kreate_scene::{Document, Uid};
use kreate_ui::CommandQueue;

/// The names of the element's numbers that the parameters hold, each with
/// the expression that does.
pub fn held(design: &DesignSettings, uid: Uid) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for b in &design.bindings {
        if let Bound::Element { object, name } = &b.target {
            if *object == uid {
                out.push((name.clone(), b.expression.clone()));
            }
        }
    }
    out
}

/// A number of an element as an expression that comes to it: `4000`, in the
/// unit the parameters are in.
fn as_expression(design: &DesignSettings, desc: &PropertyDesc, value: &V) -> String {
    let v = value.as_float().unwrap_or_default();
    let v = match desc.unit {
        Unit::Length => v / design.parameters_in().metres(),
        Unit::Angle => v.to_degrees(),
        _ => v,
    };
    // i18n-exempt: a number
    format!("{}", (v * 1e6).round() / 1e6)
}

/// Draws the list of what is held, to change and to let go, and a menu of
/// what could be. `typed` holds what is being typed into its fields.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    ui: &mut Ui,
    catalog: &Catalog,
    doc: &Document,
    uid: Uid,
    op_id: &str,
    schema: &'static [PropertyDesc],
    params: &PropertyMap,
    typed: &mut HashMap<String, String>,
    queue: &mut CommandQueue,
) {
    let Some(name) = doc
        .object_by_uid(uid)
        .and_then(|id| doc.object(id))
        .map(|o| o.name.clone())
    else {
        return;
    };
    let held = held(&doc.design, uid);
    let called = |of: &str| {
        let desc = schema.iter().find(|d| d.name == of);
        desc.map_or_else(
            || of.to_string(),
            |d| kreate_ui::property_editor::labels(catalog, op_id, d).0,
        )
    };
    let of = |parameter: &str| {
        let mut p = PropertyMap::new();
        p.set("kind", V::Enum(3));
        p.set("object", V::Text(name.clone()));
        p.set("parameter", V::Text(parameter.to_string()));
        p
    };
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(catalog.get("driven-title")).strong());
        ui.menu_button("+", |ui| {
            for desc in schema {
                let free = !held.iter().any(|(n, _)| n == desc.name);
                let can = kreate_ops::ops::arch::drivable(op_id, params, desc.name).is_some();
                let Some(value) = params.get(desc.name).filter(|_| free && can) else {
                    continue;
                };
                if ui.button(called(desc.name)).clicked() {
                    // As it is now, so nothing moves until it is changed.
                    let mut p = of(desc.name);
                    let now = as_expression(&doc.design, desc, value);
                    p.set("expression", V::Text(now));
                    queue.run("design.bind", p);
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(catalog.get("driven-hint"));
    });
    for (parameter, expression) in &held {
        ui.horizontal(|ui| {
            ui.label(called(parameter));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let free = ui.small_button("×");
                if free.on_hover_text(catalog.get("driven-free")).clicked() {
                    queue.run("design.unbind", of(parameter));
                }
                let key = format!("{name}\u{1}{parameter}\u{1}");
                let to = crate::configtable::field(ui, typed, &key, expression, 120.0);
                if let Some(to) = to {
                    let mut p = of(parameter);
                    p.set("expression", V::Text(to));
                    queue.run("design.bind", p);
                }
            });
        });
    }
}
