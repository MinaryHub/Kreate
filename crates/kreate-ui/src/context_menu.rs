//! The right-click menu, and the tooltips that go on every command.
//!
//! # Why a menu at all, when everything has a key
//!
//! Because nobody knows the keys yet. A modelling application's shortcuts are
//! its whole interface once they are learned, and completely opaque before
//! that — the plan's own §3.2 counts discoverability as one of the costs of
//! building the interface from scratch. A menu under the cursor is where a user
//! looks when they do not know what is possible, and it is the one place the
//! answer can be given *and* the key taught at the same time.
//!
//! That is why every row shows its shortcut. A menu that only runs the command
//! keeps the user coming back to it; a menu that shows the key each time makes
//! itself unnecessary, which is the point.
//!
//! # Why the entries are filtered by `poll`
//!
//! An operator that cannot run is not offered. Greying it out was the
//! alternative and is worse here: a right-click menu is opened *at* something,
//! and a list where most rows are dead makes the user hunt for the live ones.
//! The menu bar can afford to show what is unavailable; a pop-up under the
//! cursor cannot.

use crate::command_info::CommandInfo;
use crate::CommandQueue;
use kreate_reflect::PropertyMap;

/// One row of the menu.
pub struct Entry {
    pub op_id: String,
    /// Parameters the row runs with, so two rows can reach one operator.
    pub params: PropertyMap,
    pub info: CommandInfo,
}

impl Entry {
    pub fn new(op_id: impl Into<String>, info: CommandInfo) -> Self {
        Self {
            op_id: op_id.into(),
            params: PropertyMap::new(),
            info,
        }
    }

    pub fn with_params(mut self, params: PropertyMap) -> Self {
        self.params = params;
        self
    }
}

/// A named group of entries, drawn with a separator between groups.
pub struct Group {
    pub title: String,
    pub entries: Vec<Entry>,
}

/// Draws `add` where `ui` stands now, with `height` points of room below that
/// place, however little room the window around it has.
///
/// A window that sizes itself hands its contents the size it had the frame
/// before, so a list in one that was short a moment ago would stay short. A
/// `set_max_height` in the middle of a column is no way out: egui then starts
/// the column again from its top, and the list lies over what was drawn there.
pub fn with_room<R>(ui: &mut egui::Ui, height: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let here = ui.available_rect_before_wrap();
    let room = egui::Rect::from_min_size(here.min, egui::vec2(here.width(), height));
    ui.scope_builder(egui::UiBuilder::new().max_rect(room), add)
        .inner
}

/// Applies a consistent, refined visual style to an open dropdown or context
/// menu popup: transparent idle rows, rounded accent-wash hover highlight,
/// subtle spacing, and comfortable minimum width.
pub fn style_menu_popup(ui: &mut egui::Ui, touch: bool) {
    let theme = crate::theme::from_ui(ui);
    ui.set_min_width(if touch { 264.0 } else { 228.0 });
    let spacing = ui.spacing_mut();
    spacing.item_spacing = egui::vec2(6.0, 2.0);
    spacing.button_padding = if touch {
        egui::vec2(12.0, 7.0)
    } else {
        egui::vec2(10.0, 4.0)
    };
    spacing.interact_size.y = if touch { 36.0 } else { 26.0 };

    let w = &mut ui.visuals_mut().widgets;
    let r = egui::CornerRadius::same(5);
    w.inactive.bg_fill = egui::Color32::TRANSPARENT;
    w.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    w.inactive.bg_stroke = egui::Stroke::NONE;
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = theme.accent_wash;
    w.hovered.weak_bg_fill = theme.accent_wash;
    w.hovered.bg_stroke = egui::Stroke::NONE;
    w.hovered.corner_radius = r;

    w.active.bg_fill = theme.accent.gamma_multiply(0.28);
    w.active.weak_bg_fill = theme.accent.gamma_multiply(0.28);
    w.active.bg_stroke = egui::Stroke::NONE;
    w.active.corner_radius = r;

    w.open.bg_fill = theme.accent_wash;
    w.open.weak_bg_fill = theme.accent_wash;
    w.open.bg_stroke = egui::Stroke::NONE;
    w.open.corner_radius = r;
}

/// Subtle inset horizontal divider between menu sections.
pub fn menu_separator(ui: &mut egui::Ui) {
    let theme = crate::theme::from_ui(ui);
    let width = ui.available_width().max(64.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 9.0), egui::Sense::hover());
    let y = rect.center().y.round();
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 8.0, y),
            egui::pos2(rect.right() - 8.0, y),
        ],
        egui::Stroke::new(1.0, theme.border.gamma_multiply(0.85)),
    );
}

/// Compact section header inside a grouped menu or popover.
pub fn menu_section_header(ui: &mut egui::Ui, title: &str) {
    let theme = crate::theme::from_ui(ui);
    let width = ui.available_width().max(64.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
    let font = egui::FontId::proportional(11.0);
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font,
        theme.text_dim,
    );
}

/// Paints a right-aligned monospace keycap badge for a menu shortcut and
/// returns its occupied width (including left gap).
fn paint_shortcut_badge(
    painter: &egui::Painter,
    rect: egui::Rect,
    shortcut: &str,
    theme: &crate::theme::Theme,
    hovered: bool,
    enabled: bool,
) -> f32 {
    if shortcut.is_empty() {
        return 0.0;
    }
    let font = egui::FontId::monospace(10.5);
    let text_color = if !enabled {
        theme.text_dim.gamma_multiply(0.45)
    } else if hovered {
        theme.text
    } else {
        theme.text_dim
    };
    let galley = painter.layout_no_wrap(shortcut.to_string(), font, text_color);
    let pad_x = 5.0;
    let badge_w = galley.size().x + pad_x * 2.0;
    let badge_h = (galley.size().y + 4.0).clamp(16.0, (rect.height() - 6.0).max(16.0));
    let badge_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - 8.0 - badge_w,
            rect.center().y - badge_h * 0.5,
        ),
        egui::vec2(badge_w, badge_h),
    );
    let bg = if hovered && enabled {
        theme.raised.gamma_multiply(0.95)
    } else {
        theme.sunken.gamma_multiply(0.85)
    };
    let stroke = if hovered && enabled {
        theme.accent.gamma_multiply(0.45)
    } else {
        theme.border.gamma_multiply(0.85)
    };
    painter.rect(
        badge_rect,
        4.0,
        bg,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    painter.galley(
        egui::pos2(
            badge_rect.left() + pad_x,
            badge_rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    badge_w + 16.0
}

/// Full-width styled menu row with transparent idle state, rounded hover
/// highlight with left accent bar, and right-aligned monospace shortcut keycap.
pub fn menu_row(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    enabled: bool,
    wide: bool,
) -> egui::Response {
    let theme = crate::theme::from_ui(ui);
    let row_h = ui.spacing().interact_size.y.clamp(24.0, 40.0);
    let label_font = egui::TextStyle::Button.resolve(ui.style());
    let label_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), label_font.clone(), theme.text)
        .size()
        .x;
    let shortcut_w = if shortcut.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(
                shortcut.to_string(),
                egui::FontId::monospace(10.5),
                theme.text_dim,
            )
            .size()
            .x
            + 28.0
    };
    let needed_w = label_w + shortcut_w + 22.0;
    let row_w = if wide {
        ui.available_width().max(needed_w)
    } else {
        needed_w.max(ui.available_width())
    };
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, row_h), sense);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = enabled && (response.hovered() || response.has_focus());
        if enabled && response.is_pointer_button_down_on() {
            painter.rect_filled(rect, 5.0, theme.accent.gamma_multiply(0.28));
        } else if hovered {
            painter.rect_filled(rect, 5.0, theme.accent_wash);
        }
        if hovered {
            let bar = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.5, rect.top() + 4.5),
                egui::pos2(rect.left() + 4.0, rect.bottom() - 4.5),
            );
            painter.rect_filled(bar, 1.5, theme.accent);
        }

        let badge_space = paint_shortcut_badge(painter, rect, shortcut, &theme, hovered, enabled);
        let text_color = if enabled {
            theme.text
        } else {
            theme.text_dim.gamma_multiply(0.55)
        };
        let label_left = rect.left() + 10.0;
        let max_label_w = (rect.right() - badge_space - 8.0 - label_left).max(20.0);
        let clip = egui::Rect::from_min_max(
            egui::pos2(label_left, rect.top()),
            egui::pos2(label_left + max_label_w, rect.bottom()),
        );
        let galley = painter.layout_no_wrap(label.to_string(), label_font, text_color);
        painter.with_clip_rect(clip).galley(
            egui::pos2(label_left, rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
    }
    response
}

/// Full-width styled menu toggle row (checkbox + label + optional right-aligned
/// shortcut keycap) for viewport overlay and option popovers.
pub fn menu_toggle_row(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    checked: bool,
) -> egui::Response {
    let theme = crate::theme::from_ui(ui);
    let row_h = ui.spacing().interact_size.y.clamp(24.0, 40.0);
    let label_font = egui::TextStyle::Button.resolve(ui.style());
    let label_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), label_font.clone(), theme.text)
        .size()
        .x;
    let shortcut_w = if shortcut.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(
                shortcut.to_string(),
                egui::FontId::monospace(10.5),
                theme.text_dim,
            )
            .size()
            .x
            + 28.0
    };
    let row_w = ui.available_width().max(label_w + shortcut_w + 42.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, row_h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = response.hovered() || response.has_focus();
        if response.is_pointer_button_down_on() {
            painter.rect_filled(rect, 5.0, theme.accent.gamma_multiply(0.28));
        } else if hovered {
            painter.rect_filled(rect, 5.0, theme.accent_wash);
        }

        // Vector checkbox on the left.
        let box_side = 14.0;
        let box_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 16.0, rect.center().y),
            egui::vec2(box_side, box_side),
        );
        if checked {
            painter.rect_filled(box_rect, 3.5, theme.accent);
            let check_color = if theme.dark() {
                egui::Color32::from_rgb(18, 20, 24)
            } else {
                egui::Color32::WHITE
            };
            let stroke = egui::Stroke::new(1.8, check_color);
            let p0 = egui::pos2(box_rect.left() + 3.2, box_rect.center().y + 0.3);
            let p1 = egui::pos2(box_rect.center().x - 0.8, box_rect.bottom() - 3.4);
            let p2 = egui::pos2(box_rect.right() - 2.8, box_rect.top() + 3.4);
            painter.line_segment([p0, p1], stroke);
            painter.line_segment([p1, p2], stroke);
        } else {
            let stroke_col = if hovered {
                theme.text_dim
            } else {
                theme.control_edge
            };
            painter.rect(
                box_rect,
                3.5,
                theme.sunken,
                egui::Stroke::new(1.0, stroke_col),
                egui::StrokeKind::Inside,
            );
        }

        let badge_space = paint_shortcut_badge(painter, rect, shortcut, &theme, hovered, true);
        let label_left = box_rect.right() + 8.0;
        let max_label_w = (rect.right() - badge_space - 8.0 - label_left).max(20.0);
        let clip = egui::Rect::from_min_max(
            egui::pos2(label_left, rect.top()),
            egui::pos2(label_left + max_label_w, rect.bottom()),
        );
        let galley = painter.layout_no_wrap(label.to_string(), label_font, theme.text);
        painter.with_clip_rect(clip).galley(
            egui::pos2(label_left, rect.center().y - galley.size().y * 0.5),
            galley,
            theme.text,
        );
    }
    response
}

/// Full-width styled menu row representing one selectable state in a list
/// (Undo History step, shading mode, etc.), with an accent dot on the current
/// item and optional muted styling for future/inactive entries.
pub fn menu_choice_row(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    muted: bool,
) -> egui::Response {
    let theme = crate::theme::from_ui(ui);
    let row_h = ui.spacing().interact_size.y.clamp(24.0, 40.0);
    let label_font = egui::TextStyle::Button.resolve(ui.style());
    let label_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), label_font.clone(), theme.text)
        .size()
        .x;
    let row_w = ui.available_width().max(label_w + 34.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, row_h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = response.hovered() || response.has_focus();
        if response.is_pointer_button_down_on() {
            painter.rect_filled(rect, 5.0, theme.accent.gamma_multiply(0.28));
        } else if hovered || selected {
            painter.rect_filled(rect, 5.0, theme.accent_wash);
        }
        if hovered || selected {
            let bar = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.5, rect.top() + 4.5),
                egui::pos2(rect.left() + 4.0, rect.bottom() - 4.5),
            );
            painter.rect_filled(bar, 1.5, theme.accent);
        }
        let dot_center = egui::pos2(rect.left() + 14.0, rect.center().y);
        if selected {
            painter.circle_filled(dot_center, 3.2, theme.accent);
        } else {
            painter.circle_stroke(dot_center, 2.8, egui::Stroke::new(1.0, theme.border_strong));
        }
        let text_color = if selected {
            theme.text
        } else if muted {
            theme.text_dim
        } else {
            theme.text
        };
        let label_left = rect.left() + 24.0;
        let max_label_w = (rect.right() - 8.0 - label_left).max(20.0);
        let clip = egui::Rect::from_min_max(
            egui::pos2(label_left, rect.top()),
            egui::pos2(label_left + max_label_w, rect.bottom()),
        );
        let galley = painter.layout_no_wrap(label.to_string(), label_font, text_color);
        painter.with_clip_rect(clip).galley(
            egui::pos2(label_left, rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
    }
    response
}

/// Draws a command as a full-width styled menu row with its shortcut keycap
/// and tooltip.
///
/// The shortcut goes on the right of the row in a subtle monospace keycap
/// badge, which is where every application in this category puts it and
/// therefore where the eye already looks.
pub fn command_button(ui: &mut egui::Ui, info: &CommandInfo, wide: bool) -> (egui::Response, bool) {
    let response = menu_row(ui, &info.name, &info.shortcut, true, wide);
    let response = if info.has_tooltip() {
        response.on_hover_text(info.tooltip())
    } else {
        response
    };
    let chosen = response.clicked();
    (response, chosen)
}

/// Whether `op_id` starts an interactive modal gesture in the application's
/// dispatcher (Move, Rotate, Scale, Extrude, Inset, Bevel, Loop Cut, Knife,
/// Edge Slide, UV Transform) rather than executing a static one-shot operator.
fn is_interactive_modal(op_id: &str) -> bool {
    matches!(
        op_id,
        "object.translate"
            | "mesh.translate"
            | "pose.translate"
            | "object.rotate"
            | "mesh.rotate"
            | "pose.rotate"
            | "object.scale"
            | "mesh.scale"
            | "pose.scale"
            | "mesh.edge_slide"
            | "mesh.extrude_region"
            | "mesh.inset"
            | "mesh.bevel"
            | "mesh.loop_cut"
            | "mesh.knife"
            | "uv.transform"
    )
}

/// Queues what choosing `entry` does.
///
/// An application command (opening another menu) and interactive modal
/// operators (when invoked with default empty parameters) go through the
/// application dispatcher the same way their shortcuts do.
pub fn choose(entry: &Entry, queue: &mut CommandQueue) {
    if entry.op_id.starts_with("app.")
        || (entry.params.is_empty() && is_interactive_modal(&entry.op_id))
    {
        queue.dispatch(entry.op_id.clone(), entry.params.clone());
    } else {
        queue.run(entry.op_id.clone(), entry.params.clone());
    }
}

/// Computes the natural (unscrolled) vertical height of `groups` for a given
/// row height `row_h` (clamped to `24.0..=40.0` matching `menu_row`).
pub fn natural_height_for_row(groups: &[Group], row_h: f32) -> f32 {
    let row_h = row_h.clamp(24.0, 40.0);
    let gap = 2.0_f32;
    let mut items = 0usize;
    let mut total = 0.0_f32;
    let mut drew_group = false;
    for group in groups {
        if group.entries.is_empty() {
            continue;
        }
        if drew_group {
            total += 9.0;
            items += 1;
        }
        drew_group = true;
        if !group.title.is_empty() {
            total += 18.0;
            items += 1;
        }
        total += group.entries.len() as f32 * row_h;
        items += group.entries.len();
    }
    if items > 1 {
        total += (items - 1) as f32 * gap;
    }
    total
}

/// Computes the natural (unscrolled) vertical height of `groups` using `ui`'s
/// current row height.
pub fn natural_height(ui: &egui::Ui, groups: &[Group]) -> f32 {
    natural_height_for_row(groups, ui.spacing().interact_size.y)
}

fn draw_groups(ui: &mut egui::Ui, groups: &[Group], queue: &mut CommandQueue) -> bool {
    let mut chosen = false;
    let mut drew_any = false;
    for group in groups {
        if group.entries.is_empty() {
            continue;
        }
        if drew_any {
            menu_separator(ui);
        }
        drew_any = true;
        if !group.title.is_empty() {
            menu_section_header(ui, &group.title);
        }
        for entry in &group.entries {
            let (_, clicked) = command_button(ui, &entry.info, true);
            if clicked {
                choose(entry, queue);
                chosen = true;
            }
        }
    }
    chosen
}

/// Draws the grouped entries into an open menu up to `max_h` vertical pixels,
/// expanding the parent `Ui`'s max height so stale `AreaState` bounds from an
/// earlier shorter menu never crush a taller menu down to `ScrollArea`'s 64px
/// minimum. When `reset_scroll` is `true`, a scrollable menu resets to top.
pub fn menu_body_with_max_height(
    ui: &mut egui::Ui,
    groups: &[Group],
    queue: &mut CommandQueue,
    max_h: f32,
    reset_scroll: bool,
) -> bool {
    let max_h = max_h.max(96.0);
    ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
    let content_h = natural_height(ui, groups);
    ui.set_max_height(max_h);
    if content_h <= max_h {
        draw_groups(ui, groups, queue)
    } else {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("context-menu-scroll")
            .max_height(max_h)
            .auto_shrink([false, true]);
        if reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| draw_groups(ui, groups, queue)).inner
    }
}

/// Draws the grouped entries into an open menu, queuing whatever is chosen.
///
/// Returns whether something was chosen, so the caller can close the menu. A
/// menu that stayed open after running a command would put its own popup between
/// the user and the result they asked to see.
pub fn menu_body(ui: &mut egui::Ui, groups: &[Group], queue: &mut CommandQueue) -> bool {
    let max_h = (ui.ctx().content_rect().height() - 48.0).max(200.0);
    menu_body_with_max_height(ui, groups, queue, max_h, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, shortcut: &str) -> CommandInfo {
        CommandInfo {
            name: name.to_string(),
            description: String::new(),
            shortcut: shortcut.to_string(),
        }
    }

    #[test]
    fn room_is_made_below_what_is_there_already() {
        let ctx = egui::Context::default();
        let run = |rows: usize| {
            let (mut above, mut list) = (egui::Rect::ZERO, egui::Rect::ZERO);
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run_ui(raw, |ui| {
                    egui::Area::new(egui::Id::new("room"))
                        .fixed_pos(egui::pos2(20.0, 20.0))
                        .show(ui.ctx(), |ui| {
                            above = ui.label("A heading").rect;
                            list = with_room(ui, 300.0, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(300.0)
                                    .show(ui, |ui| {
                                        for row in 0..rows {
                                            ui.label(format!("Row {row}"));
                                        }
                                    })
                                    .inner_rect
                            });
                        });
                });
            }
            (above, list)
        };
        let (above, short) = run(1);
        assert!(short.top() >= above.bottom(), "{short:?} is over {above:?}");
        // The window was short a frame ago, and the list gets its room anyway.
        let (above, long) = run(100);
        assert!(long.top() >= above.bottom(), "{long:?} is over {above:?}");
        assert!((long.height() - 300.0).abs() < 1.0, "{long:?}");
    }

    #[test]
    fn an_entry_carries_its_parameters() {
        // Two rows reaching one operator with different arguments is the same
        // mechanism the keymap uses, and it is why "Add Cube" and "Add Sphere"
        // are not two operators.
        let mut params = PropertyMap::new();
        params.set("shape", kreate_reflect::PropertyValue::Enum(1));
        let entry = Entry::new("object.add_primitive", info("Cube", "A")).with_params(params);
        assert_eq!(entry.op_id, "object.add_primitive");
        assert!(entry.params.get("shape").is_some());
    }

    #[test]
    fn an_application_row_is_dispatched_and_an_operator_row_is_run() {
        // The right-click menu's Add opens the Add menu, which is the
        // application's and not an operator: queued as one, it did nothing.
        let mut queue = CommandQueue::default();
        choose(
            &Entry::new("app.menu", info("Add...", "Shift A")),
            &mut queue,
        );
        choose(
            &Entry::new("object.delete", info("Delete", "X")),
            &mut queue,
        );
        let commands = queue.drain();
        assert!(
            matches!(&commands[0], crate::Command::Dispatch { op_id, .. } if op_id == "app.menu")
        );
        assert!(
            matches!(&commands[1], crate::Command::RunOperator { op_id, .. } if op_id == "object.delete")
        );
    }

    #[test]
    fn an_entry_with_no_parameters_starts_empty() {
        let entry = Entry::new("mesh.extrude_region", info("Extrude", "E"));
        assert!(entry.params.is_empty());
    }

    /// A click on a row, through egui's own input: the menu has to queue the
    /// row's command. Two frames, press then release, as a real click is.
    #[test]
    fn clicking_a_row_queues_its_command() {
        let ctx = egui::Context::default();
        let groups = vec![Group {
            title: "Mesh".into(),
            entries: vec![
                Entry::new("object.add_primitive", info("Plane", "")),
                Entry::new("object.add_primitive", info("Cube", "")),
            ],
        }];
        let mut queue = CommandQueue::default();
        let mut rects = Vec::new();
        let frame =
            |events: Vec<egui::Event>, queue: &mut CommandQueue, rects: &mut Vec<egui::Rect>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut chosen = false;
                let _ = ctx.run_ui(raw, |ui| {
                    egui::Area::new(egui::Id::new("menu"))
                        .fixed_pos(egui::pos2(10.0, 10.0))
                        .show(ui.ctx(), |ui| {
                            ui.set_min_width(180.0);
                            ui.set_max_width(180.0);
                            chosen = menu_body(ui, &groups, queue);
                            rects.clear();
                        });
                });
                chosen
            };
        frame(vec![], &mut queue, &mut rects);
        // The second row, a little in from its left edge: title, then two rows.
        let at = egui::pos2(30.0, 10.0 + 20.0 + 24.0 + 10.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(at)], &mut queue, &mut rects);
        frame(vec![button(true)], &mut queue, &mut rects);
        let chosen = frame(vec![button(false)], &mut queue, &mut rects);
        assert!(chosen, "the click chose nothing");
        assert_eq!(queue.drain().len(), 1);
    }

    #[test]
    fn a_large_menu_after_a_one_row_menu_expands_to_its_full_height() {
        let ctx = egui::Context::default();
        let short_groups = vec![Group {
            title: "Object".into(),
            entries: vec![Entry::new("app.menu", info("Add...", "Shift+A"))],
        }];
        let large_groups = vec![
            Group {
                title: "Transform".into(),
                entries: vec![
                    Entry::new("object.translate", info("Move", "G")),
                    Entry::new("object.rotate", info("Rotate", "R")),
                    Entry::new("object.scale", info("Scale", "S")),
                ],
            },
            Group {
                title: "Object".into(),
                entries: vec![
                    Entry::new("app.menu", info("Add...", "Shift+A")),
                    Entry::new("object.duplicate", info("Duplicate", "Shift+D")),
                    Entry::new("object.join", info("Join", "Ctrl+J")),
                    Entry::new("object.boolean", info("Union", "")),
                    Entry::new("object.boolean", info("Difference", "")),
                    Entry::new("object.delete", info("Delete", "X")),
                ],
            },
        ];

        let run_menu = |groups: &[Group]| -> egui::Rect {
            let mut queue = CommandQueue::default();
            let mut menu_rect = egui::Rect::ZERO;
            for _ in 0..2 {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run_ui(raw, |ui| {
                    let area = egui::Area::new(egui::Id::new("viewport-context-menu"))
                        .fixed_pos(egui::pos2(300.0, 200.0))
                        .show(ui.ctx(), |ui| {
                            ui.set_max_height(704.0);
                            egui::Frame::popup(ui.style())
                                .inner_margin(egui::Margin::symmetric(6, 6))
                                .show(ui, |ui| {
                                    style_menu_popup(ui, false);
                                    ui.set_max_width(248.0);
                                    ui.set_min_width(248.0);
                                    let _ = menu_body_with_max_height(
                                        ui, groups, &mut queue, 690.0, true,
                                    );
                                });
                        });
                    menu_rect = area.response.rect;
                });
            }
            menu_rect
        };

        let short_rect = run_menu(&short_groups);
        assert!(
            short_rect.height() < 90.0,
            "1-row menu unexpectedly tall: {short_rect:?}"
        );

        let large_rect = run_menu(&large_groups);
        assert!(
            large_rect.height() > 240.0,
            "9-row menu after 1-row menu stayed crushed at {large_rect:?}"
        );
    }
}
