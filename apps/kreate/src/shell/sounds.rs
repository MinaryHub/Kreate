//! The scene's sounds: what is heard as it plays and in its video, and when.

use egui::Ui;
use kreate_ops::{OperatorRegistry, PropertyMap};
use kreate_reflect::PropertyValue as V;
use kreate_scene::Document;
use kreate_ui::Command;

use super::{send_edit, ShellState};

pub(super) fn draw_sounds(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
) {
    if ui
        .button(state.catalog.get("sound-add"))
        .on_hover_text(state.catalog.get("op-sound-add-desc"))
        .clicked()
    {
        state.queue.push(Command::AddSound);
    }
    let Some(info) = registry.get("sound.set") else {
        return;
    };
    for (index, sound) in doc.sounds.iter().enumerate() {
        ui.separator();
        ui.push_id(("sound", index), |ui| {
            let mut params = kreate_reflect::OpParams::to_map(
                &kreate_ops::ops::sound::sound_params(index, sound),
            );
            let mut changed = false;
            ui.horizontal(|ui| {
                let mut heard = !sound.mute;
                if ui
                    .checkbox(&mut heard, "")
                    .on_hover_text(state.catalog.get("sound-heard-tip"))
                    .changed()
                {
                    params.set("mute", V::Bool(!heard));
                    changed = true;
                }
                // i18n-exempt: the sound's name is the user's own text
                ui.add(egui::Label::new(egui::RichText::new(&sound.name).strong()).truncate());
                if ui
                    .small_button(state.catalog.get("modifier-remove-button"))
                    .clicked()
                {
                    let mut p = PropertyMap::new();
                    p.set("index", V::Int(index as i64));
                    state.queue.run("sound.remove", p);
                }
            });
            changed |= kreate_ui::property_editor::property_editor_where(
                ui,
                &state.catalog,
                info.id,
                info.schema,
                &mut params,
                |name| matches!(name, "start" | "skip" | "length" | "volume"),
            );
            if changed {
                let dragging = ui.input(|i| i.pointer.any_down());
                send_edit(state, info.id, params, dragging);
            }
        });
    }
}
