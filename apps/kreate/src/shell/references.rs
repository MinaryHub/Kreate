//! The panel of a picture or a film that is worked from.

use egui::Ui;
use kreate_ops::OperatorRegistry;
use kreate_scene::reference::Reference;

use super::{send_edit, ShellState};

pub(super) fn draw_reference(
    ui: &mut Ui,
    state: &mut ShellState,
    registry: &OperatorRegistry,
    r: &Reference,
) {
    let Some(info) = registry.get("reference.set") else {
        return;
    };
    let title = state.catalog.get(match r.is_film() {
        true => "panel-reference-film",
        false => "panel-reference",
    });
    kreate_ui::panel::section(ui, &title, true, |ui| {
        let given = kreate_ops::ops::reference::reference_params(r);
        let mut params = kreate_reflect::OpParams::to_map(&given);
        let changed = kreate_ui::property_editor::property_editor_where(
            ui,
            &state.catalog,
            info.id,
            info.schema,
            &mut params,
            |name| match name {
                // It fills the camera's picture, however tall it stands.
                "height" => !r.in_camera,
                "start" | "skip" | "speed" => r.is_film(),
                _ => true,
            },
        );
        if changed {
            let dragging = ui.input(|i| i.pointer.any_down());
            send_edit(state, info.id, params, dragging);
        }
        if r.in_camera {
            ui.weak(state.catalog.get("reference-in-camera-note"));
        }
    });
}
