//! Object ▸ Animation ▸ Make Motion: a movement for the active person or
//! skeleton out of words or a file, and one for their face out of a voice or
//! a file.
//!
//! The window says what is wanted and hears what came of it; the making is
//! [`crate::movement`]'s, and what puts it on is an operator.

use std::path::{Path, PathBuf};

use kreate_i18n::Catalog;
use kreate_scene::Document;
use kreate_ui::{Command, CommandQueue};
use kreate_voice::{kit, Wish, MOODS, SPEAKERS};

use crate::movement::{self, Order, LONGEST};

/// Which file is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Movement,
    Voice,
    Table,
}

impl Slot {
    /// By its number, as [`Command::PickMotionFile`] has it.
    pub fn of(number: u32) -> Option<Self> {
        let all = [Self::Movement, Self::Voice, Self::Table];
        all.into_iter().find(|slot| *slot as u32 == number)
    }
}

/// How it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Said {
    #[default]
    Nothing,
    /// It is going on: how, in words.
    Going(String),
    Done(String),
    Wrong(String),
}

/// What is chosen in the window, kept between openings.
#[derive(Clone, Debug, PartialEq)]
pub struct MakeMotion {
    pub open: bool,
    /// The face's movement, or the body's.
    pub face: bool,
    /// The body's from a file, or from words; the face's from one, or from a
    /// voice.
    pub from_file: [bool; 2],
    pub words: String,
    pub seconds: f64,
    /// Which of the ways of doing it.
    pub variation: u32,
    /// The files, by [`Slot`].
    pub files: [Option<PathBuf>; 3],
    /// `anim.motion`'s `place`.
    pub place: u32,
    /// And its `blend`, in frames.
    pub blend: f64,
    pub wish: Wish,
    /// Whether the recording goes on the timeline with the face that says it.
    pub with_sound: bool,
    /// The megabytes a voice still needs fetched; none when it is all there.
    pub to_fetch: u64,
    pub said: Said,
}

impl Default for MakeMotion {
    fn default() -> Self {
        Self {
            open: false,
            face: false,
            from_file: [false; 2],
            words: String::new(),
            seconds: 5.0,
            variation: 1,
            files: [None, None, None],
            place: 0,
            blend: 0.0,
            wish: Wish::default(),
            with_sound: true,
            to_fetch: 0,
            said: Said::Nothing,
        }
    }
}

impl MakeMotion {
    /// Opens the window, and looks whether what a voice needs is there.
    pub fn show(&mut self) {
        self.open = true;
        self.look();
    }

    pub fn look(&mut self) {
        self.to_fetch = movement::to_fetch();
    }

    pub fn file(&self, slot: Slot) -> Option<&Path> {
        self.files[slot as usize].as_deref()
    }

    /// The file it is to come out of, if out of one.
    fn slot(&self) -> Option<Slot> {
        match (self.face, self.from_file[usize::from(self.face)]) {
            (false, true) => Some(Slot::Movement),
            (false, false) => None,
            (true, true) => Some(Slot::Table),
            (true, false) => Some(Slot::Voice),
        }
    }

    /// What is to be made first; nothing when the movement is in a file
    /// already.
    pub fn order(&self) -> Option<Order> {
        match self.slot() {
            None => Some(Order::Words {
                words: self.words.trim().to_string(),
                seconds: self.seconds,
                seed: self.variation,
            }),
            Some(Slot::Voice) => Some(Order::Voice {
                sound: self.file(Slot::Voice)?.to_path_buf(),
                wish: self.wish.clone(),
            }),
            Some(_) => None,
        }
    }

    fn going(&self) -> bool {
        matches!(self.said, Said::Going(_))
    }

    /// Whether everything that is needed has been given.
    fn ready(&self) -> bool {
        match self.slot() {
            None => movement::sentences(&self.words) > 0,
            Some(Slot::Voice) => self.to_fetch == 0 && self.file(Slot::Voice).is_some(),
            Some(slot) => self.file(slot).is_some(),
        }
    }
}

/// The catalog's words for the moods, in the network's order.
const MOOD_KEYS: [&str; 10] = [
    "motion-mood-amazement",
    "motion-mood-anger",
    "motion-mood-cheekiness",
    "motion-mood-disgust",
    "motion-mood-fear",
    "motion-mood-grief",
    "motion-mood-joy",
    "motion-mood-breathless",
    "motion-mood-pain",
    "motion-mood-sadness",
];

const PLACE_KEYS: [&str; 3] = [
    "motion-place-here",
    "motion-place-recorded",
    "motion-place-spot",
];

/// The window; where it is, for the viewport to leave alone.
pub fn draw(
    ctx: &egui::Context,
    m: &mut MakeMotion,
    doc: &Document,
    catalog: &Catalog,
    queue: &mut CommandQueue,
) -> Option<egui::Rect> {
    if !m.open {
        return None;
    }
    let t = |key: &str| catalog.get(key);
    let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let win = egui::Window::new(t("op-anim-make-motion"))
        .id(egui::Id::new("make-motion"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .constrain_to(ctx.content_rect())
        // Beside whom it is about, who stands in the middle.
        .default_pos(ctx.content_rect().min + egui::vec2(56.0, 116.0))
        .show(ctx, |ui| {
            ui.set_width(WIDTH.min(ctx.content_rect().width() - 24.0));
            ui.spacing_mut().item_spacing.y = 7.0;
            let going = m.going();
            ui.add_enabled_ui(!going, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut m.face, false, t("motion-body"));
                    ui.selectable_value(&mut m.face, true, t("motion-face"));
                });
                ui.separator();
                if m.face {
                    face(ui, m, catalog, queue);
                } else {
                    body(ui, m, catalog, queue);
                }
            });
            ui.separator();
            foot(ui, m, doc, catalog, queue);
        });
    m.open = open;
    win.map(|win| win.response.rect)
}

const WIDTH: f32 = 380.0;

/// A line of explanation, smaller and quieter than the rest.
fn note(ui: &mut egui::Ui, text: String) {
    let dim = kreate_ui::theme::from_ui(ui).text_dim;
    let text = egui::RichText::new(text).small().color(dim);
    ui.add(egui::Label::new(text).wrap());
}

/// Choosing a file, and the name of the one chosen.
fn chooser(
    ui: &mut egui::Ui,
    m: &MakeMotion,
    slot: Slot,
    catalog: &Catalog,
    kinds: &str,
    queue: &mut CommandQueue,
) {
    ui.horizontal(|ui| {
        if ui.button(catalog.get("motion-choose")).clicked() {
            queue.push(Command::PickMotionFile { slot: slot as u32 });
        }
        if let Some(path) = m.file(slot) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // i18n-exempt: a file's name
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(path.display().to_string());
        }
    });
    if m.file(slot).is_none() {
        note(ui, catalog.get(kinds));
    }
}

fn body(ui: &mut egui::Ui, m: &mut MakeMotion, catalog: &Catalog, queue: &mut CommandQueue) {
    let t = |key: &str| catalog.get(key);
    ui.horizontal(|ui| {
        ui.radio_value(&mut m.from_file[0], false, t("motion-from-words"));
        ui.radio_value(&mut m.from_file[0], true, t("motion-from-file"));
    });
    if m.from_file[0] {
        chooser(ui, m, Slot::Movement, catalog, "motion-kinds", queue);
    } else {
        ui.add(
            egui::TextEdit::multiline(&mut m.words)
                .id_salt("make-motion-words")
                .hint_text(t("motion-words-hint"))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
    }
    egui::Grid::new("make-motion-body")
        .num_columns(2)
        .show(ui, |ui| {
            if !m.from_file[0] {
                ui.label(t("motion-seconds"));
                ui.add(
                    egui::DragValue::new(&mut m.seconds)
                        .range(1.0..=LONGEST)
                        .speed(0.05)
                        .max_decimals(1)
                        .suffix(" s"),
                );
                ui.end_row();
                ui.label(t("motion-variation"));
                ui.add(egui::DragValue::new(&mut m.variation).range(1..=9999))
                    .on_hover_text(t("motion-variation-hint"));
                ui.end_row();
            }
            ui.label(t("motion-place"));
            egui::ComboBox::from_id_salt("make-motion-place")
                .width(200.0)
                .selected_text(t(PLACE_KEYS[m.place.min(2) as usize]))
                .show_ui(ui, |ui| {
                    for (i, key) in (0..).zip(PLACE_KEYS) {
                        ui.selectable_value(&mut m.place, i, t(key));
                    }
                });
            ui.end_row();
            ui.label(t("motion-blend"));
            ui.add(
                egui::DragValue::new(&mut m.blend)
                    .range(0.0..=1000.0)
                    .speed(0.2)
                    .max_decimals(0),
            )
            .on_hover_text(t("motion-blend-hint"));
            ui.end_row();
        });
    if !m.from_file[0] {
        note(ui, t("motion-words-note"));
    }
}

fn face(ui: &mut egui::Ui, m: &mut MakeMotion, catalog: &Catalog, queue: &mut CommandQueue) {
    let t = |key: &str| catalog.get(key);
    ui.horizontal(|ui| {
        ui.radio_value(&mut m.from_file[1], false, t("motion-from-voice"));
        ui.radio_value(&mut m.from_file[1], true, t("motion-from-file"));
    });
    if m.from_file[1] {
        chooser(ui, m, Slot::Table, catalog, "motion-table-kinds", queue);
        return;
    }
    if !kit::runs_here() {
        note(ui, t("motion-voice-not-here"));
        return;
    }
    if m.to_fetch > 0 {
        let mb = m.to_fetch.to_string();
        ui.add(egui::Label::new(catalog.get_args("motion-install-what", &[("mb", &mb)])).wrap());
        ui.hyperlink_to(t("motion-license-nvidia"), kit::NETWORK_LICENSE);
        ui.hyperlink_to(t("motion-license-microsoft"), kit::RUNTIME_LICENSE);
        if ui.button(t("motion-install")).clicked() {
            queue.push(Command::InstallVoice);
        }
        return;
    }
    chooser(ui, m, Slot::Voice, catalog, "motion-voice-kinds", queue);
    egui::Grid::new("make-motion-face")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label(t("motion-speaker"));
            egui::ComboBox::from_id_salt("make-motion-speaker")
                .width(200.0)
                // i18n-exempt: a name
                .selected_text(&m.wish.speaker)
                .show_ui(ui, |ui| {
                    for name in SPEAKERS {
                        // i18n-exempt: a name
                        ui.selectable_value(&mut m.wish.speaker, name.to_string(), name);
                    }
                })
                .response
                .on_hover_text(t("motion-speaker-hint"));
            ui.end_row();
            ui.label(t("motion-mood"));
            let mood = MOODS.iter().position(|mood| *mood == m.wish.mood);
            egui::ComboBox::from_id_salt("make-motion-mood")
                .width(200.0)
                .selected_text(t(mood.map_or("motion-mood-heard", |i| MOOD_KEYS[i])))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut m.wish.mood, String::new(), t("motion-mood-heard"));
                    for (mood, key) in MOODS.iter().zip(MOOD_KEYS) {
                        ui.selectable_value(&mut m.wish.mood, mood.to_string(), t(key));
                    }
                });
            ui.end_row();
            if mood.is_some() {
                ui.label(t("motion-mood-much"));
                ui.add(egui::Slider::new(&mut m.wish.much, 0.0..=1.0).max_decimals(2));
                ui.end_row();
            }
        });
    ui.checkbox(&mut m.wish.blinks, t("motion-blinks"));
    ui.checkbox(&mut m.with_sound, t("motion-with-sound"))
        .on_hover_text(t("motion-with-sound-hint"));
    note(ui, t("motion-voice-note"));
    if ui.small_button(t("motion-remove")).clicked() {
        queue.push(Command::RemoveVoice);
    }
}

/// On whom, from when, and the button; how it goes and what came of it.
fn foot(
    ui: &mut egui::Ui,
    m: &MakeMotion,
    doc: &Document,
    catalog: &Catalog,
    queue: &mut CommandQueue,
) {
    let t = |key: &str| catalog.get(key);
    let theme = kreate_ui::theme::from_ui(ui);
    let fits = if m.face {
        kreate_ops::ops::motion::has_face(doc)
    } else {
        kreate_ops::ops::motion::moves(doc)
    };
    let whom = doc.selection.active.filter(|_| fits);
    match whom.and_then(|id| doc.object(id)) {
        Some(object) => {
            let frame = doc.playback.frame.round().to_string();
            let about = [("name", object.name.as_str()), ("frame", &frame)];
            ui.add(egui::Label::new(catalog.get_args("motion-whom", &about)).wrap());
        }
        None => {
            let key = if m.face {
                "motion-nobody-face"
            } else {
                "motion-nobody"
            };
            let text = egui::RichText::new(t(key)).color(theme.warn_color());
            ui.add(egui::Label::new(text).wrap());
        }
    }
    match m.said.clone() {
        Said::Nothing => {}
        Said::Going(how) => {
            ui.horizontal(|ui| {
                ui.spinner();
                // i18n-exempt: composed from translated templates
                ui.label(how);
            });
        }
        Said::Done(what) => {
            // i18n-exempt: an operator's report
            ui.add(egui::Label::new(what).wrap());
        }
        Said::Wrong(why) => {
            // i18n-exempt: an error
            let text = egui::RichText::new(why).color(theme.error_color());
            ui.add(egui::Label::new(text).wrap());
        }
    }
    if m.going() {
        if ui.button(t("motion-stop")).clicked() {
            queue.push(Command::StopMotion);
        }
        return;
    }
    let make = if m.slot().is_some_and(|slot| slot != Slot::Voice) {
        "motion-apply"
    } else {
        "motion-make"
    };
    let can = whom.is_some() && m.ready();
    if ui.add_enabled(can, egui::Button::new(t(make))).clicked() {
        queue.push(Command::MakeMotion);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_for_is_what_is_chosen() {
        let mut m = MakeMotion {
            words: " A person waves. ".into(),
            variation: 7,
            ..MakeMotion::default()
        };
        let words = Order::Words {
            words: "A person waves.".into(),
            seconds: 5.0,
            seed: 7,
        };
        assert!(m.ready());
        assert_eq!(m.order(), Some(words));
        // Out of a file there is nothing to make, and without one nothing to
        // put on.
        m.from_file[0] = true;
        assert!(!m.ready() && m.order().is_none());
        m.files[Slot::Movement as usize] = Some("walk.bvh".into());
        assert!(m.ready() && m.order().is_none());
        // A voice needs what it needs.
        m.face = true;
        m.files[Slot::Voice as usize] = Some("a.wav".into());
        m.to_fetch = 850;
        assert!(!m.ready());
        m.to_fetch = 0;
        assert!(m.ready());
        let voice = m.order();
        assert!(matches!(&voice, Some(Order::Voice { sound, .. }) if sound == Path::new("a.wav")));
        m.from_file[1] = true;
        assert!(!m.ready() && m.order().is_none());
    }

    /// The keys this file asks for, read out of it.
    #[test]
    fn every_word_in_the_window_is_in_the_catalogs() {
        let source = include_str!("make_motion.rs");
        let (source, _) = source.split_once("#[cfg(test)]").expect("the tests");
        let mut keys: Vec<&str> = source
            .split('"')
            .filter(|s| s.starts_with("motion-") || s.starts_with("op-anim-"))
            .collect();
        keys.extend(["motion-moving", "motion-listening", "motion-fetching"]);
        keys.push("motion-checking");
        assert!(keys.len() > 40);
        for locale in ["en", "ko"] {
            let catalog = crate::shell::load_catalog(locale);
            for key in &keys {
                assert!(catalog.has(key), "{locale}: {key}");
            }
        }
    }
}
