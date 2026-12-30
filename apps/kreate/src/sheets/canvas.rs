//! The page itself: drawn as it is printed, and pointed at.

use egui::{
    pos2, vec2, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind,
};
use kreate_i18n::Catalog;
use kreate_io::plot::{dashed, letters, Mark};
use kreate_io::sheet::{catch, touch, Caught, Labels, Page, Placed, Seen, Side};
use kreate_math::{DVec2, DVec3};
use kreate_reflect::PropertyValue;
use kreate_scene::drawing::{Text, TextAlign};
use kreate_scene::sheet::{
    Anchor, Characteristic, Condition, Finishing, Item, Look, Projection, Sheet, SizeKind,
};
use kreate_ui::CommandQueue;

use super::smart::{plan, Plan};
use super::{highest, params, set, text, Drag, SheetDesk, Shown, Tool};

/// How near the pointer has to come to something, in points of the screen.
const REACH: f64 = 9.0;
const HINT: f32 = 22.0;

/// How the paper lies on the screen: millimetres up and to the right, on
/// points down and to the right.
#[derive(Clone, Copy)]
struct Sight {
    middle: Pos2,
    centre: DVec2,
    zoom: f64,
}

impl Sight {
    fn on(&self, mm: DVec2) -> Pos2 {
        let d = (mm - self.centre) * self.zoom;
        pos2(self.middle.x + d.x as f32, self.middle.y - d.y as f32)
    }

    fn from(&self, p: Pos2) -> DVec2 {
        let d = p - self.middle;
        self.centre + DVec2::new(f64::from(d.x), -f64::from(d.y)) / self.zoom
    }

    fn rect(&self, lo: DVec2, hi: DVec2) -> Rect {
        Rect::from_two_pos(self.on(lo), self.on(hi))
    }
}

pub fn draw(ui: &mut egui::Ui, desk: &mut SheetDesk, catalog: &Catalog, queue: &mut CommandQueue) {
    let area = ui.available_rect_before_wrap();
    let rect = area.with_max_y(area.bottom() - HINT);
    let id = egui::Id::new("drawing-sheet-page");
    let r = ui.interact(rect, id, Sense::click_and_drag());
    let theme = kreate_ui::theme::from_ui(ui);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, theme.sunken);

    // The keys are its own once it was clicked on, and Escape and the arrows
    // with them.
    if r.clicked() || r.drag_started() {
        r.request_focus();
    } else if r.clicked_elsewhere() {
        r.surrender_focus();
    }
    let focused = r.has_focus();
    if focused {
        let all = egui::EventFilter {
            tab: false,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, all));
    }

    let Some(sheet) = desk.sheet().cloned() else {
        return;
    };
    let size = {
        let (w, h) = sheet.paper.size_mm();
        match sheet.landscape {
            true => DVec2::new(h, w),
            false => DVec2::new(w, h),
        }
    };
    let sight = look(ui, desk, &r, rect, size);
    paper(&painter, &sight, size);

    let shown = desk.shown.take().filter(|s| s.sheet.id == sheet.id);
    if let Some(shown) = &shown {
        let em = *desk.em.get_or_insert_with(|| em_of(&painter));
        ink(&painter, &sight, &shown.marks, em);
    }
    if !desk.settled() && desk.working.is_some() && shown.is_none() || desk.failed.is_some() {
        let key = match desk.failed {
            Some(_) => "sheets-failed",
            None => "sheets-drawing",
        };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            catalog.get(key),
            FontId::proportional(15.0),
            Color32::from_gray(110),
        );
    }
    if let Some(shown) = &shown {
        let mut hand = Hand {
            desk,
            sheet: &sheet,
            page: &shown.page,
            sight,
            painter: &painter,
            r: &r,
            catalog,
            queue,
            accent: theme.accent,
            reach: (REACH / sight.zoom).clamp(0.2, 8.0),
            at: r.hover_pos().map(|p| sight.from(p)),
        };
        if focused {
            hand.keys(ui);
        }
        hand.point(ui);
    }
    // A page with something placed on it is this frame's own, and one that
    // is done meanwhile takes its place.
    if desk.shown.is_none() {
        desk.shown = shown;
    }
    hint(ui, desk, catalog, area.with_min_y(rect.bottom()), &theme);
}

/// Where the paper is looked at from, after this frame's turning of the
/// wheel and pushing of the paper.
fn look(ui: &egui::Ui, desk: &mut SheetDesk, r: &egui::Response, rect: Rect, size: DVec2) -> Sight {
    let all = DVec2::new(f64::from(rect.width()), f64::from(rect.height())) - 24.0;
    let fit = (all / size).min_element().max(0.05);
    let zoom = *desk.zoom.get_or_insert_with(|| {
        desk.centre = size * 0.5;
        fit
    });
    let mut sight = Sight {
        middle: rect.center(),
        centre: desk.centre,
        zoom,
    };
    if r.contains_pointer() {
        let (by, pinch, at) = ui.input(|i| {
            let wheel = i.smooth_scroll_delta.y;
            (wheel, i.zoom_delta(), i.pointer.hover_pos())
        });
        let by = f64::from((by * 0.004).exp() * pinch);
        if let Some(at) = at.filter(|_| (by - 1.0).abs() > 1e-6) {
            let held = sight.from(at);
            sight.zoom = (zoom * by).clamp(fit * 0.5, fit * 80.0);
            // What is under the pointer stays there.
            sight.centre += held - sight.from(at);
        }
    }
    let push = r.dragged_by(egui::PointerButton::Middle)
        || r.dragged_by(egui::PointerButton::Secondary)
        || (r.dragged() && desk.tool == Tool::Select && desk.drag.is_none() && !r.drag_started());
    if push {
        let d = r.drag_delta();
        sight.centre -= DVec2::new(f64::from(d.x), -f64::from(d.y)) / sight.zoom;
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    sight.centre = sight.centre.clamp(DVec2::ZERO, size);
    desk.centre = sight.centre;
    desk.zoom = Some(sight.zoom);
    sight
}

fn paper(painter: &egui::Painter, sight: &Sight, size: DVec2) {
    let paper = sight.rect(DVec2::ZERO, size);
    painter.rect_filled(
        paper.translate(vec2(3.0, 3.0)),
        0.0,
        Color32::from_black_alpha(70),
    );
    painter.rect_filled(paper, 0.0, Color32::WHITE);
}

/// How large a font of the interface has to be asked for, for its letters to
/// be as wide as the paper's are: ten of them, one beside another.
fn em_of(painter: &egui::Painter) -> f32 {
    let wide = |n: usize| {
        let words = "H".repeat(n);
        let laid = painter.layout_no_wrap(words, FontId::proportional(100.0), Color32::BLACK);
        laid.size().x
    };
    let paper = |n: usize| {
        let t = Text {
            at: DVec2::ZERO,
            height: 0.07,
            rotation: 0.0,
            content: "H".repeat(n),
            align: TextAlign::Left,
            font: String::new(),
        };
        let all = letters(&t);
        let x = || all.iter().flatten().map(|p| p.x);
        x().fold(f64::MIN, f64::max) - x().fold(f64::MAX, f64::min)
    };
    // Both for an em of a hundred: points there, millimetres here.
    let paper = ((paper(11) - paper(1)) * 1e3) as f32;
    let screen = wide(11) - wide(1);
    if screen > 1.0 && paper > 1.0 {
        (paper / screen).clamp(0.5, 2.0)
    } else {
        1.0
    }
}

/// What is on the paper.
fn ink(painter: &egui::Painter, sight: &Sight, marks: &[Mark], em: f32) {
    let clip = painter.clip_rect().expand(2.0);
    let on = |p: &DVec2| sight.on(*p * 1e3);
    let mut shapes: Vec<Shape> = Vec::with_capacity(marks.len());
    for mark in marks {
        match mark {
            Mark::Stroke {
                points,
                closed,
                ink,
            } => {
                let around = Rect::from_points(&points.iter().map(on).collect::<Vec<_>>());
                if !around.expand(1.0).intersects(clip) {
                    continue;
                }
                let [r, g, b] = ink.colour;
                let width = (ink.width * 1e3 * sight.zoom) as f32;
                // Thinner than a point it is paler and not thinner.
                let colour = Color32::from_rgb(r, g, b).gamma_multiply(width.clamp(0.55, 1.0));
                let stroke = Stroke::new(width.max(1.0), colour);
                let round: f64 = ink.dashes.iter().sum();
                if ink.dashes.is_empty() || round * 1e3 * sight.zoom < 2.0 {
                    let line: Vec<Pos2> = points.iter().map(on).collect();
                    shapes.push(match (closed, line.as_slice()) {
                        (true, _) => Shape::closed_line(line, stroke),
                        (_, [a, b]) => Shape::line_segment([*a, *b], stroke),
                        _ => Shape::line(line, stroke),
                    });
                    continue;
                }
                let mut path = points.clone();
                if *closed {
                    path.extend(points.first().copied());
                }
                let gaps = dashed(&path, &ink.dashes);
                shapes.extend(
                    gaps.iter()
                        .map(|(a, b)| Shape::line_segment([on(a), on(b)], stroke)),
                );
            }
            Mark::Words { text, colour } => {
                let at = on(&text.at);
                let tall = (text.height * 1e3 * sight.zoom) as f32;
                let reach = tall * (text.content.chars().count() as f32 + 1.0);
                if !Rect::from_center_size(at, vec2(reach, reach) * 2.0).intersects(clip) {
                    continue;
                }
                let [r, g, b] = *colour;
                let colour = Color32::from_rgb(r, g, b);
                // In steps, for not every turn of the wheel to want letters
                // of a size of their own.
                let size = (tall / 0.7 * em * 4.0).round() / 4.0;
                if size < 2.0 {
                    continue;
                }
                let laid = painter.layout_no_wrap(
                    text.content.clone(),
                    FontId::proportional(size),
                    colour,
                );
                let foot = laid.rows.first().map_or(0.0, |row| {
                    row.pos.y + row.glyphs.first().map_or(0.0, |g| g.pos.y)
                });
                let along = match text.align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => 0.5,
                    TextAlign::Right => 1.0,
                } * laid.size().x;
                let turn = egui::emath::Rot2::from_angle(-text.rotation as f32);
                let corner = at - turn * vec2(along, foot);
                let words = egui::epaint::TextShape::new(corner, laid, colour);
                shapes.push(words.with_angle(-text.rotation as f32).into());
            }
        }
    }
    painter.extend(shapes);
}

fn hint(
    ui: &egui::Ui,
    desk: &SheetDesk,
    catalog: &Catalog,
    rect: Rect,
    theme: &kreate_ui::theme::Theme,
) {
    let more = !desk.picks.is_empty() || desk.place.is_some();
    let key = format!(
        "{}-hint{}",
        desk.tool.key(),
        if more { "-then" } else { "" }
    );
    let words = if desk.tool == Tool::Select || !more {
        catalog.get(&format!("{}-hint", desk.tool.key()))
    } else {
        catalog.get(&key)
    };
    let at = rect.left_center() + vec2(2.0, 1.0);
    let painter = ui.painter_at(rect);
    painter.text(
        at,
        Align2::LEFT_CENTER,
        words,
        FontId::proportional(12.0),
        theme.text_dim,
    );
    let shown = desk.shown.as_ref();
    if let Some(shown) = shown {
        let scale = kreate_io::sheet::scale_label(shown.page.scale);
        let mut says = scale;
        if !shown.page.lost.is_empty() {
            let n = shown.page.lost.len().to_string();
            let lost = catalog.format("sheets-lost", kreate_i18n::TextKind::Ui, &[("n", &n)]);
            says = format!("{lost}   {says}");
        }
        painter.text(
            rect.right_center() + vec2(-4.0, 1.0),
            Align2::RIGHT_CENTER,
            says,
            FontId::proportional(12.0),
            theme.text_dim,
        );
    }
}

/// The pointer over the page.
struct Hand<'a> {
    desk: &'a mut SheetDesk,
    sheet: &'a Sheet,
    page: &'a Page,
    sight: Sight,
    painter: &'a egui::Painter,
    r: &'a egui::Response,
    catalog: &'a Catalog,
    queue: &'a mut CommandQueue,
    accent: Color32,
    /// How near is near, in millimetres of paper.
    reach: f64,
    /// Where it is on the paper, when it is over it.
    at: Option<DVec2>,
}

impl Hand<'_> {
    fn keys(&mut self, ui: &egui::Ui) {
        let hit = |k: Key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if hit(Key::Escape) && !self.desk.put_down() {
            self.r.surrender_focus();
        }
        if hit(Key::F) || hit(Key::Home) {
            self.desk.zoom = None;
        }
        let held = self.desk.selected;
        if held == 0 {
            return;
        }
        if hit(Key::Delete) || hit(Key::Backspace) || hit(Key::X) {
            self.desk.selected = 0;
            self.queue.run(
                "sheet.remove",
                params([
                    ("sheet", text(&self.sheet.name)),
                    ("id", PropertyValue::Int(held.into())),
                ]),
            );
            return;
        }
        let step = if ui.input(|i| i.modifiers.shift) {
            10.0
        } else {
            1.0
        };
        let go = |k: Key| ui.input_mut(|i| i.consume_key(i.modifiers, k));
        for (key, way) in [
            (Key::ArrowLeft, DVec2::NEG_X),
            (Key::ArrowRight, DVec2::X),
            (Key::ArrowUp, DVec2::Y),
            (Key::ArrowDown, DVec2::NEG_Y),
        ] {
            if go(key) {
                self.shift(held, way * step);
            }
        }
    }

    /// Moves a view or something written, by millimetres of paper.
    fn shift(&mut self, id: u32, by: DVec2) {
        if let Some(v) = self.page.views.iter().find(|v| v.id == id) {
            let to = (v.lo + v.hi) * 0.5 + by;
            self.put(id, to);
        } else {
            self.queue.run(
                "sheet.move",
                params([
                    ("sheet", text(&self.sheet.name)),
                    ("id", PropertyValue::Int(id.into())),
                    ("x", PropertyValue::Float(by.x)),
                    ("y", PropertyValue::Float(by.y)),
                ]),
            );
        }
    }

    /// Puts the middle of a view somewhere on the paper.
    fn put(&mut self, view: u32, to: DVec2) {
        let to = format!("{:.2}, {:.2}", to.x, to.y);
        set(self.queue, self.sheet, view, "at", &to);
    }

    fn point(&mut self, ui: &egui::Ui) {
        if let Some((lo, hi)) = self.box_of(self.desk.selected) {
            self.frame(lo, hi, 1.6, self.accent);
        }
        if self.desk.tool == Tool::Select {
            self.select(ui);
            return;
        }
        if self.at.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        // Another button is for pushing the paper.
        let click = self.r.clicked();
        match self.desk.tool {
            Tool::Select => {}
            Tool::Size => self.size(click),
            Tool::Section => self.section(click),
            Tool::Detail => self.detail(click),
            _ => self.write(click),
        }
    }

    fn box_of(&self, id: u32) -> Option<(DVec2, DVec2)> {
        let view = self.page.views.iter().find(|v| v.id == id);
        let item = self.page.items.iter().find(|i| i.0 == id);
        view.map(|v| (v.lo, v.hi))
            .or_else(|| item.map(|(_, lo, hi)| (*lo, *hi)))
    }

    fn frame(&self, lo: DVec2, hi: DVec2, width: f32, colour: Color32) {
        self.painter.rect_stroke(
            self.sight.rect(lo, hi).expand(4.0),
            2.0,
            Stroke::new(width, colour),
            StrokeKind::Middle,
        );
    }

    /// The view a place is in, or beside by no more than `slack`: of those
    /// there the smallest.
    fn view_at(&self, at: DVec2, slack: f64) -> Option<&Placed> {
        self.page
            .views
            .iter()
            .filter(|v| at.cmpge(v.lo - slack).all() && at.cmple(v.hi + slack).all())
            .min_by(|a, b| {
                let size = |v: &Placed| (v.hi - v.lo).element_product();
                size(a).total_cmp(&size(b))
            })
    }

    // --- taking hold --------------------------------------------------------

    fn select(&mut self, ui: &egui::Ui) {
        if let Some(mut drag) = self.desk.drag.take() {
            if let Some(at) = self.r.interact_pointer_pos().map(|p| self.sight.from(p)) {
                drag.to = at;
            }
            let by = self.moved(&drag);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if self.r.dragged() {
                let mut sheet = self.sheet.clone();
                match drag.view {
                    Some(middle) => {
                        if let Some(v) = sheet.view_mut(drag.id) {
                            v.at = Some(middle + by);
                        }
                    }
                    None => match sheet.item_mut(drag.id) {
                        Some(i) => match &mut i.item {
                            Item::Size { offset, .. } => *offset += by,
                            _ => i.at += by,
                        },
                        None => return,
                    },
                }
                self.desk.preview = Some(sheet);
                self.desk.drag = Some(drag);
                return;
            }
            self.desk.preview = None;
            if by.length() * self.sight.zoom > 2.0 {
                match drag.view {
                    Some(middle) => self.put(drag.id, middle + by),
                    None => self.shift(drag.id, by),
                }
            }
            return;
        }
        let Some(at) = self.at else {
            return;
        };
        // Where the button went down, once it is known to be a drag.
        let pressed = ui.input(|i| i.pointer.press_origin());
        let start = self.r.drag_started_by(egui::PointerButton::Primary);
        let from = pressed.filter(|_| start).map_or(at, |p| self.sight.from(p));
        let hit = self
            .page
            .item_at(from, self.reach)
            .or_else(|| self.view_at(from, 0.0).map(|v| v.id));
        if let Some((lo, hi)) = hit.and_then(|id| self.box_of(id)) {
            let faint = self.accent.gamma_multiply(0.55);
            self.frame(lo, hi, 1.0, faint);
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if self.r.clicked() {
            self.desk.selected = hit.unwrap_or(0);
        }
        if let (true, Some(id)) = (start, hit) {
            self.desk.selected = id;
            let view = self.page.views.iter().find(|v| v.id == id);
            self.desk.drag = Some(Drag {
                id,
                from,
                to: at,
                view: view.map(|v| (v.lo + v.hi) * 0.5),
            });
        }
    }

    /// How far something is moved: a view so that it is level with another,
    /// or right over it, when it nearly is.
    fn moved(&self, drag: &Drag) -> DVec2 {
        let by = drag.to - drag.from;
        let Some(middle) = drag.view else {
            return by;
        };
        let mut to = middle + by;
        let near = 7.0 / self.sight.zoom;
        let others = self.page.views.iter().filter(|v| v.id != drag.id);
        let others: Vec<DVec2> = others.map(|v| (v.lo + v.hi) * 0.5).collect();
        let line = Stroke::new(1.0, self.accent.gamma_multiply(0.7));
        let clip = self.painter.clip_rect();
        if let Some(o) = others.iter().find(|o| (o.x - to.x).abs() < near) {
            to.x = o.x;
            self.painter
                .vline(self.sight.on(*o).x, clip.y_range(), line);
        }
        if let Some(o) = others.iter().find(|o| (o.y - to.y).abs() < near) {
            to.y = o.y;
            self.painter
                .hline(clip.x_range(), self.sight.on(*o).y, line);
        }
        to - middle
    }

    // --- pointing at the parts ----------------------------------------------

    /// Hands the parts, and what is known of them, to `f`.
    fn parts<R>(&mut self, f: impl FnOnce(&kreate_io::sheet::Job, &mut Seen) -> R) -> Option<R> {
        let stuff = self.desk.stuff.clone()?;
        let seen = self.desk.pointing.as_mut()?;
        Some(stuff.with_job(&Labels::default(), |job| f(job, seen)))
    }

    /// The view that is written on: the one something was pointed at on, or
    /// the one the pointer is at.
    fn working_view(&self, at: DVec2) -> Option<Placed> {
        let begun = !self.desk.picks.is_empty() || self.desk.place.is_some();
        match begun {
            true => {
                let on = self.desk.on_view;
                self.page.views.iter().find(|v| v.id == on).cloned()
            }
            false => self.view_at(at, 5.0).cloned(),
        }
    }

    fn mark(&self, c: &Caught, view: &Placed, colour: Color32) {
        let on = |a: &Anchor| self.sight.on(view.see(a.at));
        let line = Stroke::new(2.6, colour);
        match c {
            Caught::Point(p) => {
                let square = Rect::from_center_size(on(p), vec2(9.0, 9.0));
                self.painter
                    .rect_stroke(square, 0.0, Stroke::new(2.0, colour), StrokeKind::Middle);
            }
            Caught::Edge { ends: [a, b], .. } => {
                self.painter.line_segment([on(a), on(b)], line);
            }
            Caught::Circle { middle, rim, .. } => {
                let r = on(middle).distance(on(rim));
                self.painter.circle_stroke(on(middle), r, line);
            }
        }
    }

    fn made(&mut self, words: bool) {
        self.desk.made = Some((highest(self.sheet).unwrap_or(0), words));
        self.desk.preview = None;
        self.desk.picks.clear();
        self.desk.place = None;
    }

    fn size(&mut self, click: bool) {
        let Some(at) = self.at else {
            return;
        };
        let Some(view) = self.working_view(at) else {
            return;
        };
        let reach = self.reach;
        let caught = self
            .parts(|job, seen| catch(at, &view, reach, job, seen))
            .flatten()
            // The same again is a place to put it, and nothing more to go by.
            .filter(|c| !self.desk.picks.contains(c) && self.desk.picks.len() < 2);
        for p in &self.desk.picks {
            self.mark(p, &view, self.accent);
        }
        let mut picks = self.desk.picks.clone();
        if let Some(c) = &caught {
            self.mark(c, &view, self.accent.gamma_multiply(0.7));
            picks.push(c.clone());
            if click {
                self.desk.picks = picks;
                self.desk.on_view = view.id;
                return;
            }
        }
        // As it will be when the number is put here.
        let Some(plan) = plan(&self.desk.picks, &view, at) else {
            self.desk.preview = None;
            return;
        };
        if click {
            self.write_size(&view, &plan);
            return;
        }
        let mut sheet = self.sheet.clone();
        let item = Item::Size {
            kind: plan.kind,
            points: plan.points,
            offset: plan.offset,
            text: plan.text,
            tolerance: None,
        };
        sheet.add_item(view.id, DVec2::ZERO, item);
        self.desk.preview = Some(sheet);
    }

    fn write_size(&mut self, view: &Placed, plan: &Plan) {
        let kind = SizeKind::ALL.iter().position(|k| *k == plan.kind);
        let points = plan.points.iter().flat_map(|p| p.at.to_array()).collect();
        self.queue.run(
            "sheet.add_size",
            params([
                ("sheet", text(&self.sheet.name)),
                ("view", PropertyValue::Int(view.id.into())),
                ("kind", PropertyValue::Enum(kind.unwrap_or(0) as u32)),
                ("points", PropertyValue::Floats(points)),
                ("x", PropertyValue::Float(plan.offset.x)),
                ("y", PropertyValue::Float(plan.offset.y)),
                ("text", text(&plan.text)),
            ]),
        );
        self.made(false);
    }

    /// Notes and symbols: what they are about first, and then where they go.
    fn write(&mut self, click: bool) {
        let Some(at) = self.at else {
            return;
        };
        let tool = self.desk.tool;
        let name = ("sheet", text(&self.sheet.name));
        let Some(to) = self.desk.place.clone() else {
            let view = self.working_view(at);
            let reach = self.reach;
            let found = view.as_ref().and_then(|v| {
                self.parts(|job, seen| touch(at, v, reach, click, job, seen))
                    .flatten()
            });
            if let (Some(a), Some(v)) = (&found, &view) {
                self.mark(
                    &Caught::Point(a.clone()),
                    v,
                    self.accent.gamma_multiply(0.7),
                );
            }
            if click {
                match (found, view) {
                    (Some(a), Some(v)) => {
                        self.desk.place = Some(a);
                        self.desk.on_view = v.id;
                    }
                    // Words need not be about anything.
                    _ if tool == Tool::Note => {
                        let words = self.catalog.get("sheets-note-new");
                        self.queue.run(
                            "sheet.add_note",
                            params([
                                name,
                                ("text", text(words)),
                                ("x", PropertyValue::Float(at.x)),
                                ("y", PropertyValue::Float(at.y)),
                            ]),
                        );
                        self.made(true);
                    }
                    _ => {}
                }
            }
            return;
        };
        let Some(view) = self.working_view(at) else {
            self.desk.place = None;
            return;
        };
        self.mark(&Caught::Point(to.clone()), &view, self.accent);
        let mut by = at - view.see(to.at);
        // A surface's finish stands on the surface when it is not taken off.
        if tool == Tool::Finish && by.length() * self.sight.zoom < 12.0 {
            by = DVec2::ZERO;
        }
        let words = self.catalog.get("sheets-note-new");
        let item = match tool {
            Tool::Note => Item::Note {
                text: words.clone(),
                to: Some(to.clone()),
            },
            Tool::Finish => Item::Finish {
                ra: 3.2,
                how: Finishing::Machined,
                to: to.clone(),
            },
            Tool::Tolerance => Item::Frame {
                what: Characteristic::Flatness,
                tolerance: 1e-4,
                round: false,
                condition: Condition::None,
                datums: Vec::new(),
                to: Some(to.clone()),
            },
            _ => Item::Datum {
                letter: next_datum(self.sheet),
                to: to.clone(),
            },
        };
        if !click {
            let mut sheet = self.sheet.clone();
            sheet.add_item(view.id, by, item);
            self.desk.preview = Some(sheet);
            return;
        }
        let mut p = params([
            name,
            ("view", PropertyValue::Int(view.id.into())),
            ("point", PropertyValue::Vec3(to.at.to_array())),
            ("x", PropertyValue::Float(by.x)),
            ("y", PropertyValue::Float(by.y)),
        ]);
        let op = match tool {
            Tool::Note => {
                p.set("arrow", PropertyValue::Bool(true));
                p.set("text", text(words));
                "sheet.add_note"
            }
            Tool::Finish => "sheet.add_finish",
            Tool::Tolerance => "sheet.add_tolerance",
            _ => "sheet.add_datum",
        };
        self.queue.run(op, p);
        self.made(tool == Tool::Note);
    }

    // --- views from views ---------------------------------------------------

    /// The place of the page that is meant for a cut or a detail to go
    /// through: a corner or a middle that is near, or where the pointer is.
    fn through(&mut self, at: DVec2, view: &Placed) -> DVec2 {
        let reach = self.reach;
        match self.parts(|job, seen| catch(at, view, reach, job, seen)) {
            Some(Some(c @ (Caught::Point(_) | Caught::Circle { .. }))) => {
                self.mark(&c, view, self.accent.gamma_multiply(0.7));
                match c {
                    Caught::Point(p) => view.see(p.at),
                    Caught::Circle { middle, .. } => view.see(middle.at),
                    Caught::Edge { .. } => at,
                }
            }
            _ => at,
        }
    }

    fn section(&mut self, click: bool) {
        let Some(at) = self.at else {
            return;
        };
        let Some(view) = self.working_view(at).filter(|v| v.side != Side::Iso) else {
            return;
        };
        let line = Stroke::new(2.0, self.accent);
        let Some(place) = self.desk.place.clone() else {
            let at = self.through(at, &view);
            let on = self.sight.on(at);
            let (lo, hi) = (self.sight.on(view.lo), self.sight.on(view.hi));
            self.painter.vline(on.x, hi.y - 8.0..=lo.y + 8.0, line);
            self.painter.hline(lo.x - 8.0..=hi.x + 8.0, on.y, line);
            if click {
                self.desk.place = Some(Anchor::free(on_page(&view, at)));
                self.desk.on_view = view.id;
            }
            return;
        };
        // The side the pointer is on is the side it is looked at from, or
        // away from where the views go the other way about.
        let (from, middle) = (view.see(place.at), (view.lo + view.hi) * 0.5);
        let d = at - from;
        let across = d.x.abs() > d.y.abs();
        let way = match across {
            true => view.side.basis().1 * d.x.signum(),
            false => view.side.up() * d.y.signum(),
        };
        let toward = match self.sheet.projection {
            Projection::Third => way,
            Projection::First => -way,
        };
        let on = self.sight.on(from);
        let (lo, hi) = (self.sight.on(view.lo), self.sight.on(view.hi));
        match across {
            true => self.painter.vline(on.x, hi.y - 8.0..=lo.y + 8.0, line),
            false => self.painter.hline(lo.x - 8.0..=hi.x + 8.0, on.y, line),
        };
        let side = Side::ALL
            .into_iter()
            .find(|s| s.basis().0.dot(toward) > 0.999);
        let Some((side, axis)) = side.and_then(|s| Some((s, s.axis()?))) else {
            return;
        };
        let cut = place.at[axis];
        // Level with the view it is of.
        let to = match across {
            true => DVec2::new(at.x, middle.y),
            false => DVec2::new(middle.x, at.y),
        };
        if view.has(at) {
            self.desk.preview = None;
            return;
        }
        if !click {
            let mut sheet = self.sheet.clone();
            let letter = sheet.next_letter();
            let id = sheet.add_view(Look::Cut {
                side,
                at: Some(cut),
                letter,
            });
            if let Some(v) = sheet.view_mut(id) {
                v.at = Some(to);
            }
            self.desk.preview = Some(sheet);
            return;
        }
        self.queue.run(
            "sheet.add_view",
            params([
                ("sheet", text(&self.sheet.name)),
                // i18n-exempt: what a script says
                ("view", text(format!("section {} {cut:.9}", side.tag()))),
                ("placed", PropertyValue::Bool(true)),
                ("x", PropertyValue::Float(to.x)),
                ("y", PropertyValue::Float(to.y)),
            ]),
        );
        self.made(false);
        self.desk.tool = Tool::Select;
    }

    fn detail(&mut self, click: bool) {
        let Some(at) = self.at else {
            return;
        };
        let Some(view) = self.working_view(at) else {
            return;
        };
        let line = Stroke::new(2.0, self.accent);
        let Some(place) = self.desk.place.clone() else {
            let at = self.through(at, &view);
            self.painter.circle_stroke(self.sight.on(at), 14.0, line);
            if click {
                self.desk.place = Some(Anchor::free(on_page(&view, at)));
                self.desk.on_view = view.id;
            }
            return;
        };
        let middle = view.see(place.at);
        let radius = middle.distance(at);
        let screen = (radius * self.sight.zoom) as f32;
        self.painter
            .circle_stroke(self.sight.on(middle), screen.max(2.0), line);
        if !click || radius < 0.5 {
            return;
        }
        self.queue.run(
            "sheet.add_detail",
            params([
                ("sheet", text(&self.sheet.name)),
                ("of", PropertyValue::Int(view.id.into())),
                ("point", PropertyValue::Vec3(place.at.to_array())),
                ("radius", PropertyValue::Float(radius * 1e-3 / view.scale)),
            ]),
        );
        self.made(false);
        self.desk.tool = Tool::Select;
    }
}

/// A place of a view on its page, in the world: there is no telling how far
/// off it is, and it does not matter.
fn on_page(view: &Placed, at: DVec2) -> DVec3 {
    let p = view.to_page(at);
    view.side.basis().1 * p.x + view.side.up() * p.y
}

/// The letter the next datum gets, as `sheet.add_datum` gives it.
fn next_datum(sheet: &Sheet) -> String {
    let taken = |c: &String| {
        let mut all = sheet.items.iter();
        all.any(|i| matches!(&i.item, Item::Datum { letter, .. } if letter == c))
    };
    ('A'..='Z')
        .filter(|c| !matches!(c, 'I' | 'O'))
        .map(String::from)
        .find(|c| !taken(c))
        .unwrap_or_else(|| "A".into())
}

impl Shown {
    /// Something of it that is taken hold of has lost what it is tied to.
    pub fn is_lost(&self, id: u32) -> bool {
        self.page.lost.contains(&id)
    }
}
