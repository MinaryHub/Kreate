//! What the dope sheet and the graph editor have in common: how keys travel,
//! copying them, stretching them, and whose keys are shown.

use egui::{Pos2, Rect, Sense, Stroke, Ui, Vec2};

/// How keys travel to the next, and which end an easing is at: the numbers
/// that `anim.keys_interpolation` takes.
pub type Way = (u32, u32);

/// How many of the ways are not easings: held, straight, by the handles.
const PLAIN: usize = 3;

/// The words both editors use.
#[derive(Clone, Debug, Default)]
pub struct KeyText {
    pub interpolation: String,
    /// In `anim.keys_interpolation`'s order.
    pub kinds: Vec<String>,
    pub easing: String,
    /// Which end: by itself, in, out, both.
    pub ends: Vec<String>,
    pub duplicate: String,
    pub delete: String,
    pub copy: String,
    pub paste: String,
    pub paste_mirrored: String,
    pub scale: String,
    pub only_selected: String,
    pub only_selected_tip: String,
}

/// The rows that say how the selected keys travel, the way they do now
/// marked. What was chosen, if anything was.
pub(crate) fn way_rows(ui: &mut Ui, text: &KeyText, now: Option<Way>) -> Option<Way> {
    let mut chosen = None;
    crate::context_menu::menu_section_header(ui, &text.interpolation);
    let (plain, eased) = text.kinds.split_at(PLAIN.min(text.kinds.len()));
    let end = now.map(|(_, end)| end).unwrap_or(0);
    for (i, label) in plain.iter().enumerate() {
        let on = now.is_some_and(|(kind, _)| kind == i as u32);
        if crate::context_menu::menu_choice_row(ui, label, on, false).clicked() {
            chosen = Some((i as u32, 0));
        }
    }
    if eased.is_empty() {
        return chosen;
    }
    // Ten more rows would be a menu taller than many a screen.
    crate::context_menu::menu_section_header(ui, &text.easing);
    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(228.0);
        ui.add_space(8.0);
        for (i, label) in eased.iter().enumerate() {
            let kind = (PLAIN + i) as u32;
            let on = now.is_some_and(|(now, _)| now == kind);
            if ui.selectable_label(on, label).clicked() {
                chosen = Some((kind, end));
            }
        }
    });
    let kind = now.map(|(kind, _)| kind).filter(|k| *k >= PLAIN as u32);
    ui.add_enabled_ui(kind.is_some(), |ui| {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            for (i, label) in text.ends.iter().enumerate() {
                let on = kind.is_some() && end == i as u32;
                if ui.selectable_label(on, label).clicked() {
                    chosen = kind.map(|kind| (kind, i as u32));
                }
            }
        });
    });
    chosen
}

/// The switch between the selected bones' keys and everybody's, drawn in
/// `rect`. Whether it was turned.
pub(crate) fn only_selected_switch(ui: &mut Ui, rect: Rect, text: &KeyText, on: bool) -> bool {
    let theme = crate::theme::from_ui(ui);
    let id = ui.id().with("only-selected-bones");
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_text(&text.only_selected_tip);
    let painter = ui.painter().with_clip_rect(rect);
    if response.hovered() {
        painter.rect_filled(rect, 3.0, theme.raised);
    }
    let c = Pos2::new(rect.min.x + 10.0, rect.center().y);
    let square = Rect::from_center_size(c, Vec2::splat(11.0));
    painter.rect(
        square,
        2.0,
        if on { theme.accent } else { theme.sunken },
        Stroke::new(1.0, theme.border_strong),
        egui::StrokeKind::Inside,
    );
    if on {
        let ink = Stroke::new(1.5, theme.sunken);
        let at = |x: f32, y: f32| c + Vec2::new(x, y);
        painter.line_segment([at(-3.0, 0.0), at(-0.8, 2.4)], ink);
        painter.line_segment([at(-0.8, 2.4), at(3.2, -2.6)], ink);
    }
    painter.text(
        Pos2::new(rect.min.x + 20.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &text.only_selected,
        egui::FontId::proportional(11.0),
        theme.text_dim,
    );
    response.clicked()
}

/// Copy and paste of this frame: they come as events of their own, not as
/// keys. What there is to paste is `Some`, and whether Shift is held with it.
pub(crate) fn copied_or_pasted(ui: &Ui) -> (bool, Option<(String, bool)>) {
    ui.input(|i| {
        let mut out = (false, None);
        for event in &i.events {
            match event {
                egui::Event::Copy => out.0 = true,
                egui::Event::Paste(what) => out.1 = Some((what.clone(), i.modifiers.shift)),
                _ => {}
            }
        }
        out
    })
}

/// How far a stretch about `about` has gone that began at `from`, now that
/// the pointer is at `to`, all three on the screen: by how much farther it is
/// from the middle. One that began at the middle itself has nothing to
/// compare with, and goes by the distance.
pub(crate) fn stretch(about: f32, from: f32, to: f32) -> f64 {
    let arm = from - about;
    let factor = if arm.abs() < 16.0 {
        1.0 + (to - from) / 100.0
    } else {
        (to - about) / arm
    };
    // Two digits are what a hand can aim for.
    ((f64::from(factor) * 100.0).round() / 100.0).clamp(0.01, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretch_goes_by_how_far_the_pointer_is_from_the_middle() {
        assert_eq!(stretch(100.0, 200.0, 300.0), 2.0);
        assert_eq!(stretch(100.0, 200.0, 150.0), 0.5);
        // To the left of the middle, farther left is longer.
        assert_eq!(stretch(300.0, 200.0, 100.0), 2.0);
        // From the middle itself.
        assert_eq!(stretch(100.0, 102.0, 152.0), 1.5);
        assert!(stretch(100.0, 200.0, -500.0) > 0.0, "never inside out");
    }
}
