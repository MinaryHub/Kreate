//! The row over the page — which sheet, which tool, what comes out — and the
//! settings beside it, of the sheet or of what is taken hold of on it.

use egui::{ComboBox, Key, TextEdit, Ui};
use kreate_i18n::{Catalog, TextKind};
use kreate_reflect::PropertyValue;
use kreate_scene::sheet::{
    scale_label, Characteristic, Condition, Finishing, Item, Look, Paper, Projection, Sheet,
    SheetItem, SheetView, Side, SizeKind, TableKind, SCALES,
};
use kreate_ui::{Command, CommandQueue};

use super::{highest, params, set, text, SheetDesk, Tool};

/// What there is to be laid on a sheet at once.
const VIEWS: [&str; 7] = ["front", "back", "left", "right", "top", "bottom", "iso"];
const SECTIONS: [&str; 3] = ["section front", "section right", "section top"];

pub fn head(ui: &mut Ui, desk: &mut SheetDesk, c: &Catalog, queue: &mut CommandQueue) {
    let t = |k: &str| c.get(k);
    ui.horizontal_wrapped(|ui| {
        let now = desk.sheet().map(|s| s.name.clone()).unwrap_or_default();
        if !desk.sheets.is_empty() {
            let mut to = desk.current;
            ComboBox::from_id_salt("sheets-which")
                .width(130.0)
                .selected_text(&now)
                .show_ui(ui, |ui| {
                    for s in &desk.sheets {
                        ui.selectable_value(&mut to, s.id, &s.name);
                    }
                });
            desk.turn_to(to);
        }
        ui.menu_button(t("sheets-sheet"), |ui| {
            new_ones(ui, desk, c, queue);
            if desk.sheet().is_none() {
                return;
            }
            ui.separator();
            let of = || params([("sheet", text(&now))]);
            if ui.button(t("op-sheet-copy")).clicked() {
                desk.new_sheet = Some(desk.sheets.len());
                queue.run("sheet.copy", of());
                ui.close();
            }
            if ui.button(t("op-sheet-each-part")).clicked() {
                queue.run("sheet.each_part", of());
                ui.close();
            }
            if ui.button(t("sheets-delete")).clicked() {
                queue.run("sheet.remove", of());
                ui.close();
            }
        });
        if desk.sheet().is_none() {
            return;
        }
        ui.menu_button(t("sheets-export"), |ui| {
            let id = desk.current;
            for (key, sheet, pdf) in [
                ("sheets-export-pdf", id, true),
                ("sheets-export-dxf", id, false),
                ("sheets-export-all", 0, true),
            ] {
                if ui.button(t(key)).clicked() {
                    queue.push(Command::ExportSheet { sheet, pdf });
                    ui.close();
                }
            }
        });
        ui.separator();
        for tool in Tool::ALL {
            let hint = t(&format!("{}-hint", tool.key()));
            let on = desk.tool == tool;
            if ui
                .selectable_label(on, t(tool.key()))
                .on_hover_text(hint)
                .clicked()
            {
                desk.take_up(tool);
            }
        }
        ui.separator();
        ui.menu_button(t("sheets-add-view"), |ui| {
            let sheet = now.clone();
            let storeys = desk.storeys.clone();
            let building = desk.building;
            let mut add = |ui: &mut Ui, label: String, view: &str| {
                if ui.button(label).clicked() {
                    let p = params([("sheet", text(&sheet)), ("view", text(view))]);
                    queue.run("sheet.add_view", p);
                    desk.made = desk
                        .sheet()
                        .and_then(highest)
                        .or(Some(0))
                        .map(|n| (n, false));
                    ui.close();
                }
            };
            for view in VIEWS {
                add(ui, t(&format!("sheets-side-{view}")), view);
            }
            ui.separator();
            for view in SECTIONS {
                let key = format!("sheets-{}", view.replace(' ', "-"));
                add(ui, t(&key), view);
            }
            ui.separator();
            if storeys.is_empty() {
                add(ui, t("sheets-plan"), "plan");
            }
            for s in storeys {
                let label = c.format("sheets-plan-of", TextKind::Ui, &[("storey", &s)]);
                add(ui, label, &format!("plan {s}"));
            }
            if building {
                ui.separator();
                for kind in TableKind::ALL {
                    add(ui, t(&format!("sheets-table-{}", kind.tag())), kind.tag());
                }
            }
        });
        if ui.button(t("sheets-fit")).clicked() {
            desk.zoom = None;
        }
        if desk.working.is_some() {
            ui.spinner();
        }
    });
}

fn new_ones(ui: &mut Ui, desk: &mut SheetDesk, c: &Catalog, queue: &mut CommandQueue) {
    let tables = TableKind::ALL.map(TableKind::tag).join(", ");
    for (key, views) in [
        ("sheets-new", ""),
        ("sheets-new-front", "front"),
        ("sheets-new-plan", "plan"),
        ("sheets-new-tables", &tables),
    ] {
        if key == "sheets-new-tables" && !desk.building {
            continue;
        }
        if ui.button(c.get(key)).clicked() {
            desk.new_sheet = Some(desk.sheets.len());
            queue.run("sheet.new", params([("views", text(views))]));
            ui.close();
        }
    }
}

/// The window while the document has no sheet.
pub fn nothing_yet(ui: &mut Ui, desk: &mut SheetDesk, c: &Catalog, queue: &mut CommandQueue) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.3).max(8.0));
        ui.label(c.get("sheets-none"));
        ui.add_space(8.0);
        if ui.button(c.get("sheets-new")).clicked() {
            desk.new_sheet = Some(0);
            queue.run("sheet.new", params([]));
        }
        if ui.button(c.get("sheets-new-plan")).clicked() {
            desk.new_sheet = Some(0);
            queue.run("sheet.new", params([("views", text("plan"))]));
        }
    });
}

/// The rows of settings, and where what they are changed to goes.
struct Rows<'a> {
    desk: &'a mut SheetDesk,
    sheet: Sheet,
    /// What they are of: a view, something written, or 0 for the sheet.
    id: u32,
    c: &'a Catalog,
    queue: &'a mut CommandQueue,
}

impl Rows<'_> {
    fn t(&self, key: &str) -> String {
        self.c.get(key)
    }

    fn set(&mut self, property: &str, value: &str) {
        set(self.queue, &self.sheet, self.id, property, value);
    }

    /// Words, sent when they are entered or left.
    fn words(&mut self, ui: &mut Ui, label: &str, property: &'static str, now: &str, hint: &str) {
        self.typed(ui, label, property, now, hint, 1, |v| v);
    }

    #[allow(clippy::too_many_arguments)]
    fn typed(
        &mut self,
        ui: &mut Ui,
        label: &str,
        property: &'static str,
        now: &str,
        hint: &str,
        lines: usize,
        send: impl Fn(String) -> String,
    ) {
        ui.label(self.t(label));
        let own = (self.sheet.id, self.id, property);
        let typing = self
            .desk
            .typed
            .as_ref()
            .filter(|(s, i, p, _)| (*s, *i, *p) == own);
        let mut buffer = typing.map_or_else(|| now.to_string(), |t| t.3.clone());
        let id = egui::Id::new(("sheets-field", own));
        let field = if lines > 1 {
            TextEdit::multiline(&mut buffer).desired_rows(lines)
        } else {
            TextEdit::singleline(&mut buffer)
        };
        let wide = ui.available_width().max(60.0);
        let r = ui.add(field.id(id).hint_text(hint).desired_width(wide));
        if r.changed() {
            self.desk.typed = Some((own.0, own.1, own.2, buffer.clone()));
        }
        if r.lost_focus() {
            let left = ui.input(|i| i.key_pressed(Key::Escape));
            if self.desk.typed.take().is_some() && !left && buffer != now {
                self.set(property, &send(buffer));
            }
        }
        ui.end_row();
    }

    /// One of several; each with what it is sent as, and shown as.
    fn choice(
        &mut self,
        ui: &mut Ui,
        label: &str,
        property: &str,
        now: &str,
        all: &[(String, String)],
    ) {
        ui.label(self.t(label));
        let shown = all.iter().find(|(v, _)| v == now).map(|(_, s)| s.clone());
        let mut to = now.to_string();
        ComboBox::from_id_salt(("sheets-choice", property.to_string()))
            .width(ui.available_width().clamp(60.0, 170.0))
            .selected_text(shown.unwrap_or_else(|| now.to_string()))
            .show_ui(ui, |ui| {
                for (value, shown) in all {
                    ui.selectable_value(&mut to, value.clone(), shown);
                }
            });
        if to != now {
            self.set(property, &to);
        }
        ui.end_row();
    }

    fn check(&mut self, ui: &mut Ui, label: &str, property: &str, now: bool) {
        let mut to = now;
        ui.label("");
        ui.checkbox(&mut to, self.t(label));
        if to != now {
            self.set(property, if to { "true" } else { "false" });
        }
        ui.end_row();
    }

    fn scale(&mut self, ui: &mut Ui, now: Option<f64>, otherwise: &str) {
        let mut all = vec![("auto".to_string(), self.t(otherwise))];
        all.extend(SCALES.iter().map(|s| (scale_label(*s), scale_label(*s))));
        let now = now.map_or("auto".to_string(), scale_label);
        self.choice(ui, "sheet-scale", "scale", &now, &all);
    }

    /// Names for a list of tags, by a locale key before each.
    fn named(&self, key: &str, tags: impl Iterator<Item = &'static str>) -> Vec<(String, String)> {
        tags.map(|tag| {
            let key = format!("{key}{}", tag.replace('_', "-"));
            (tag.to_string(), self.c.get(&key))
        })
        .collect()
    }

    /// A length as it is typed back: a number alone is in the scene's unit.
    fn with_unit(&self) -> impl Fn(String) -> String {
        let symbol = self.desk.unit.1.clone();
        move |v| match v.trim().parse::<f64>() {
            // i18n-exempt: a number and its unit
            Ok(n) => format!("{n}{symbol}"),
            Err(_) => v,
        }
    }

    fn delete(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        if ui.button(self.t("sheets-delete")).clicked() {
            let id = self.id;
            self.desk.selected = 0;
            self.queue.run(
                "sheet.remove",
                params([
                    ("sheet", text(&self.sheet.name)),
                    ("id", PropertyValue::Int(id.into())),
                ]),
            );
        }
    }
}

pub fn settings(ui: &mut Ui, desk: &mut SheetDesk, c: &Catalog, queue: &mut CommandQueue) {
    let Some(sheet) = desk.sheet().cloned() else {
        return;
    };
    // What was typed about something else is sent before that is gone from
    // sight.
    let id = desk.selected;
    if let Some((of, thing, property, value)) = desk.typed.take() {
        if (of, thing) == (sheet.id, id) {
            desk.typed = Some((of, thing, property, value));
        } else if let Some(s) = desk.sheets.iter().find(|s| s.id == of) {
            set(queue, s, thing, property, &value);
        }
    }
    let mut rows = Rows {
        desk,
        sheet: sheet.clone(),
        id,
        c,
        queue,
    };
    egui::ScrollArea::vertical()
        .id_salt("sheets-settings")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if let Some(v) = sheet.view(id) {
                rows.view(ui, v);
            } else if let Some(i) = sheet.item(id) {
                rows.item(ui, i);
            } else {
                rows.sheet(ui);
            }
        });
}

fn grid<R>(ui: &mut Ui, name: &str, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Grid::new(name).num_columns(2).show(ui, f).inner
}

impl Rows<'_> {
    fn sheet(&mut self, ui: &mut Ui) {
        let picked = self.desk.picked.clone();
        let s = self.sheet.clone();
        grid(ui, "sheets-sheet-grid", |ui| {
            self.words(ui, "sheets-name", "name", &s.name, "");
            let paper: Vec<(String, String)> = Paper::ALL
                .iter()
                .map(|p| (p.name().to_string(), p.name().to_string()))
                .collect();
            self.choice(ui, "sheet-paper", "paper", s.paper.name(), &paper);
            self.check(ui, "sheet-landscape", "landscape", s.landscape);
            self.scale(ui, s.scale, "sheet-scale-auto");
            let ways = [
                ("third".to_string(), self.t("sheet-l-third")),
                ("first".to_string(), self.t("sheet-l-first")),
            ];
            let now = match s.projection {
                Projection::Third => "third",
                Projection::First => "first",
            };
            self.choice(ui, "sheet-projection", "projection", now, &ways);
            self.check(ui, "sheets-list", "list", s.list);
        });
        ui.separator();
        ui.label(match s.objects.len() {
            0 => self.t("sheets-draws-all"),
            n => {
                let n = n.to_string();
                self.c
                    .format("sheets-draws-some", TextKind::Ui, &[("n", &n)])
            }
        });
        ui.horizontal_wrapped(|ui| {
            let only = ui.add_enabled(
                !picked.is_empty(),
                egui::Button::new(self.t("sheets-draw-selected")),
            );
            if only.clicked() {
                self.set("objects", &picked.join(","));
            }
            let all = egui::Button::new(self.t("sheets-draw-all"));
            if ui.add_enabled(!s.objects.is_empty(), all).clicked() {
                self.set("objects", "");
            }
        });
        ui.separator();
        ui.strong(self.t("sheets-title-block"));
        let b = &s.block;
        grid(ui, "sheets-title-grid", |ui| {
            for (label, property, now) in [
                ("sheets-b-title", "title", &b.title),
                ("sheets-b-number", "number", &b.number),
                ("sheets-b-revision", "revision", &b.revision),
                ("sheets-b-material", "material", &b.material),
                ("sheets-b-author", "author", &b.author),
                ("sheets-b-date", "date", &b.date),
            ] {
                self.words(ui, label, property, now, "");
            }
            self.words(ui, "sheets-b-general", "general", &b.general, "ISO 2768-mK");
        });
    }

    fn view(&mut self, ui: &mut Ui, v: &SheetView) {
        ui.strong(self.t(match v.look {
            Look::From(_) => "sheets-view",
            Look::Cut { .. } => "sheets-tool-section",
            Look::Detail { .. } => "sheets-tool-detail",
            Look::Table(_) => "sheets-table",
        }));
        let sides = |flat: bool| {
            let all = Side::ALL
                .into_iter()
                .filter(move |s| !flat || *s != Side::Iso);
            all.map(Side::tag)
        };
        grid(ui, "sheets-view-grid", |ui| {
            match &v.look {
                Look::From(side) => {
                    let all = self.named("sheets-side-", sides(false));
                    self.choice(ui, "sheets-from", "side", side.tag(), &all);
                }
                Look::Cut { side, at, letter } => {
                    let all = self.named("sheets-side-", sides(true));
                    self.choice(ui, "sheets-from", "side", side.tag(), &all);
                    let (one, symbol) = self.desk.unit.clone();
                    let now = at.map_or(String::new(), |at| {
                        // i18n-exempt: a number and its unit
                        format!("{} {symbol}", trimmed(at / one))
                    });
                    let send = self.with_unit();
                    let middle = self.t("sheets-cut-middle");
                    self.typed(ui, "sheets-cut-at", "cut", &now, &middle, 1, send);
                    self.words(ui, "sheets-letter", "letter", letter, "");
                }
                Look::Detail { radius, letter, .. } => {
                    self.words(ui, "sheets-letter", "letter", letter, "");
                    let now = format!("{radius:.3}");
                    self.words(ui, "sheets-detail-radius", "radius", &now, "");
                }
                Look::Table(kind) => {
                    let all = TableKind::ALL.into_iter().map(TableKind::tag);
                    let all = self.named("sheets-table-", all);
                    self.choice(ui, "sheets-table", "table", kind.tag(), &all);
                    self.words(ui, "sheets-caption", "caption", &v.caption, "");
                    return;
                }
            }
            let otherwise = match v.look {
                Look::Detail { .. } => "sheets-scale-double",
                _ => "sheets-scale-sheet",
            };
            self.scale(ui, v.scale, otherwise);
            self.words(ui, "sheets-caption", "caption", &v.caption, "");
            self.check(ui, "sheets-hidden", "hidden", v.hidden);
            self.check(ui, "sheets-sizes", "sizes", v.sizes);
        });
        let page = self.desk.shown.as_ref().map(|s| &s.page);
        let table = page.and_then(|p| p.tables.iter().find(|(id, _)| *id == v.id));
        if let Some((_, rows)) = table {
            // As a spreadsheet takes one from the clipboard.
            let copy = ui
                .button(self.t("sheets-table-copy"))
                .on_hover_text(self.t("sheets-table-copy-hint"));
            if copy.clicked() {
                let lines: Vec<String> = rows.iter().map(|r| r.join("\t")).collect();
                ui.ctx().copy_text(lines.join("\n"));
            }
        }
        if v.at.is_some() && ui.button(self.t("sheets-place-auto")).clicked() {
            self.set("at", "auto");
        }
        self.delete(ui);
    }

    fn item(&mut self, ui: &mut Ui, i: &SheetItem) {
        let lost = self.desk.shown.as_ref().is_some_and(|s| s.is_lost(i.id));
        let name = match &i.item {
            Item::Size { .. } => "sheets-tool-size",
            Item::Note { .. } => "sheets-tool-note",
            Item::Finish { .. } => "sheets-tool-finish",
            Item::Frame { .. } => "sheets-tool-tolerance",
            Item::Datum { .. } => "sheets-tool-datum",
        };
        ui.strong(self.t(name));
        if lost {
            let theme = kreate_ui::theme::from_ui(ui);
            ui.colored_label(theme.axis_x, self.t("sheets-lost-this"));
        }
        let one = self.desk.unit.0;
        grid(ui, "sheets-item-grid", |ui| match &i.item {
            Item::Size {
                kind,
                points,
                text,
                tolerance,
                ..
            } => {
                let round = matches!(kind, SizeKind::Diameter | SizeKind::Radius);
                let angle = *kind == SizeKind::Angle;
                if !angle {
                    let all = SizeKind::ALL.into_iter().filter(|k| {
                        points.len() >= k.points()
                            && *k != SizeKind::Angle
                            && matches!(k, SizeKind::Diameter | SizeKind::Radius) == round
                    });
                    let all = self.named("sheets-kind-", all.map(SizeKind::tag));
                    self.choice(ui, "sheets-kind", "kind", kind.tag(), &all);
                }
                self.words(ui, "sheets-size-text", "text", text, "<>");
                let one = if angle { 1f64.to_radians() } else { one };
                let now = tolerance.as_ref();
                let now = now.map(|t| kreate_ops::ops::sheet::tolerance_text(t, one));
                let now = now.unwrap_or_default();
                self.words(ui, "sheets-tolerance", "tolerance", &now, "±0.1   H7");
            }
            Item::Note { text, .. } => {
                let keep = |v: String| v;
                self.typed(ui, "sheets-text", "text", text, "", 4, keep);
                if std::mem::take(&mut self.desk.type_now) {
                    let own = (self.sheet.id, self.id, "text");
                    let id = egui::Id::new(("sheets-field", own));
                    ui.memory_mut(|m| m.request_focus(id));
                    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let all = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(text.chars().count()),
                    );
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), id);
                }
            }
            Item::Finish { ra, how, .. } => {
                self.words(ui, "sheets-ra", "ra", &trimmed(*ra), "");
                let all = self.named(
                    "sheets-how-",
                    Finishing::ALL.into_iter().map(Finishing::tag),
                );
                self.choice(ui, "sheets-how", "how", how.tag(), &all);
            }
            Item::Frame {
                what,
                tolerance,
                round,
                condition,
                datums,
                ..
            } => {
                let tags = Characteristic::ALL.into_iter().map(Characteristic::tag);
                let all = self.named("sheets-gdt-", tags);
                self.choice(ui, "sheets-what", "what", what.tag(), &all);
                self.words(
                    ui,
                    "sheets-tolerance",
                    "tolerance",
                    &trimmed(tolerance / one),
                    "",
                );
                self.check(ui, "sheets-round-zone", "round", *round);
                let now = match condition {
                    Condition::None => "none",
                    Condition::Most => "most",
                    Condition::Least => "least",
                };
                let all = self.named("sheets-condition-", ["none", "most", "least"].into_iter());
                self.choice(ui, "sheets-condition", "condition", now, &all);
                if what.takes_datums() {
                    self.words(ui, "sheets-datums", "datums", &datums.join(", "), "A, B");
                }
            }
            Item::Datum { letter, .. } => {
                self.words(ui, "sheets-letter", "letter", letter, "");
            }
        });
        self.delete(ui);
    }
}

/// A number without the noughts at its end.
fn trimmed(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0" } else { s }.to_string()
}
