//! The Drawing Sheets window: the document's sheets as they come out on
//! paper, for views to be laid out on and sizes, notes, tolerances and
//! surface finishes to be written on by pointing at the parts.
//!
//! What is on a sheet is the document's (`kreate_scene::sheet`), and what is
//! done here goes through the `sheet.*` operators, so it is undone, saved and
//! scripted like anything else. This keeps what the window needs to show it:
//! the parts gathered out of the document, and the page composed from them —
//! away from the interface, since a large model takes the exact kernel a
//! while.

use std::sync::mpsc;
use std::sync::Arc;

use kreate_i18n::Catalog;
use kreate_io::plot::{marks, Mark};
use kreate_io::sheet::{compose_again, Caught, Labels, Page, Seen};
use kreate_math::DVec2;
use kreate_ops::sheets::Stuff;
use kreate_reflect::{PropertyMap, PropertyValue};
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::sheet::{Anchor, Sheet};
use kreate_scene::Document;
use kreate_ui::CommandQueue;

mod canvas;
mod panel;
mod smart;
mod told;

pub use told::{as_file, as_picture, pages, told};

/// What the pointer does on the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Takes hold of a view or something written, and moves it.
    #[default]
    Select,
    /// A size, of whatever is pointed at.
    Size,
    Note,
    Finish,
    Tolerance,
    Datum,
    Section,
    Detail,
}

impl Tool {
    pub const ALL: [Tool; 8] = [
        Tool::Select,
        Tool::Size,
        Tool::Note,
        Tool::Finish,
        Tool::Tolerance,
        Tool::Datum,
        Tool::Section,
        Tool::Detail,
    ];

    /// The locale key of its name; with `-hint` after it, of what to do.
    fn key(self) -> &'static str {
        match self {
            Tool::Select => "sheets-tool-select",
            Tool::Size => "sheets-tool-size",
            Tool::Note => "sheets-tool-note",
            Tool::Finish => "sheets-tool-finish",
            Tool::Tolerance => "sheets-tool-tolerance",
            Tool::Datum => "sheets-tool-datum",
            Tool::Section => "sheets-tool-section",
            Tool::Detail => "sheets-tool-detail",
        }
    }
}

/// A composed page, and the sheet it is of.
struct Shown {
    sheet: Sheet,
    page: Page,
    marks: Vec<Mark>,
}

/// A page being composed.
struct Work {
    sheet: Sheet,
    stamp: u64,
    done: mpsc::Receiver<Done>,
}

struct Done {
    page: Page,
    marks: Vec<Mark>,
    lines: Seen,
    pointing: Option<Seen>,
}

/// Something being moved over the paper, from where to where it is now.
#[derive(Clone, Debug)]
struct Drag {
    id: u32,
    from: DVec2,
    to: DVec2,
    /// The middle of the view that is moved; none for something written.
    view: Option<DVec2>,
}

/// The window, and what it shows. Kept between openings.
#[derive(Default)]
pub struct SheetDesk {
    pub open: bool,
    /// The sheet shown, by its identity.
    pub current: u32,
    pub tool: Tool,
    /// The view or the thing written that is taken hold of; 0 for none, when
    /// the sheet's own settings are shown.
    pub selected: u32,

    /// The document's sheets as they are this frame, and its version.
    sheets: Vec<Sheet>,
    storeys: Vec<String>,
    /// What the sheet draws is a building, of which there are tables.
    building: bool,
    /// The names of the objects that are selected.
    picked: Vec<String>,
    /// Metres to a unit, and its symbol.
    unit: (f64, String),
    density: f64,
    version: Option<(u64, u64)>,

    stuff: Option<Arc<Stuff>>,
    stamp: u64,
    shown: Option<Shown>,
    working: Option<Work>,
    /// The sheet that could not be composed, not to be tried again.
    failed: Option<Sheet>,
    /// What composing found out about the parts, for the next time, and what
    /// is needed to tell what the pointer is at.
    lines: Option<Seen>,
    pointing: Option<Seen>,

    /// What was pointed at so far with the tool in hand, and on which view.
    picks: Vec<Caught>,
    place: Option<Anchor>,
    on_view: u32,
    drag: Option<Drag>,
    /// The sheet as it would be with what is being placed or moved.
    preview: Option<Sheet>,
    /// Text being typed: of which sheet, which thing and which property.
    typed: Option<(u32, u32, &'static str, String)>,
    /// The highest number there was when something was made, for it to be
    /// taken hold of once it is there; and whether its words are to be
    /// typed over.
    made: Option<(u32, bool)>,
    type_now: bool,
    /// How many sheets there were, when a new one is waited for.
    new_sheet: Option<usize>,

    /// The paper's millimetre in the middle of the window, and how many
    /// points of the screen a millimetre is; none before it is fitted.
    centre: DVec2,
    zoom: Option<f64>,
    /// How large the font has to be asked for, over what a letter's em is.
    em: Option<f32>,
}

impl SheetDesk {
    fn sheet(&self) -> Option<&Sheet> {
        self.sheets.iter().find(|s| s.id == self.current)
    }

    /// Whether a page is on show, and of the sheet as it is.
    pub fn settled(&self) -> bool {
        self.sheet().is_none_or(|s| {
            self.working.is_none() && self.shown.as_ref().is_some_and(|w| w.sheet == *s)
        })
    }

    /// Puts down what is in hand: the last pick, then the tool, then what is
    /// taken hold of. Whether there was anything.
    fn put_down(&mut self) -> bool {
        self.preview = None;
        if self.drag.take().is_some() {
            return true;
        }
        if !self.picks.is_empty() || self.place.is_some() {
            self.picks.clear();
            self.place = None;
            return true;
        }
        if self.tool != Tool::Select {
            self.tool = Tool::Select;
            return true;
        }
        std::mem::take(&mut self.selected) != 0
    }

    fn take_up(&mut self, tool: Tool) {
        self.picks.clear();
        self.place = None;
        self.preview = None;
        self.drag = None;
        self.tool = tool;
    }

    /// Reads the document afresh and sees to it that the page is the sheet's,
    /// composing it beside the interface. With `wait` it is done on return.
    pub fn refresh(
        &mut self,
        doc: &Document,
        cache: &mut ModifierCache,
        eval: &EvalCtx,
        labels: &Labels,
        ctx: &egui::Context,
        wait: bool,
    ) {
        if !self.open {
            if self.stuff.is_some() {
                self.let_go();
            }
            return;
        }
        let picked = doc.objects().filter(|(id, _)| doc.selection.contains(*id));
        self.picked = picked.map(|(_, o)| o.name.clone()).collect();
        let version = (doc.version(), eval.time.frame().to_bits());
        // What is the design's own does not count as a new version.
        let design = &doc.design;
        let same = self.sheets == design.sheets
            && self
                .storeys
                .iter()
                .eq(design.storeys.iter().map(|s| &s.name))
            && self.unit.0 == design.length_unit.metres()
            && self.density == design.density;
        if self.version != Some(version) || !same {
            self.version = Some(version);
            self.read(doc, cache, eval);
        }
        loop {
            self.take_in(wait);
            self.start(labels, ctx);
            if !wait || self.working.is_none() {
                break;
            }
        }
    }

    /// Forgets the parts, which a closed window should not keep.
    fn let_go(&mut self) {
        self.take_up(Tool::Select);
        self.stuff = None;
        self.shown = None;
        self.working = None;
        self.failed = None;
        self.lines = None;
        self.pointing = None;
        self.version = None;
        self.stamp = 0;
    }

    fn read(&mut self, doc: &Document, cache: &mut ModifierCache, eval: &EvalCtx) {
        self.sheets.clone_from(&doc.design.sheets);
        self.storeys = doc.design.storeys.iter().map(|s| s.name.clone()).collect();
        let unit = doc.design.length_unit;
        self.unit = (unit.metres(), unit.symbol().to_string());
        self.density = doc.design.density;
        // The new sheet, or the first when the one there was is gone.
        if self.new_sheet.is_some_and(|n| self.sheets.len() > n) {
            self.new_sheet = None;
            self.turn_to(self.sheets.iter().map(|s| s.id).max().unwrap_or(0));
        }
        if self.sheet().is_none() {
            self.turn_to(self.sheets.first().map_or(0, |s| s.id));
        }
        let Some(sheet) = self.sheet().cloned() else {
            self.stuff = None;
            self.shown = None;
            return;
        };
        if let Some((before, words)) = self.made {
            if let Some(id) = highest(&sheet).filter(|id| *id > before) {
                self.made = None;
                self.selected = id;
                self.type_now = words;
            }
        }
        if sheet.view(self.selected).is_none() && sheet.item(self.selected).is_none() {
            self.selected = 0;
        }
        self.building = kreate_ops::sheets::is_building(doc, &sheet);
        let stamp = Stuff::stamp(doc, &sheet, cache, eval);
        if self.stuff.is_none() || stamp != self.stamp {
            self.stamp = stamp;
            self.stuff = Some(Arc::new(Stuff::of(doc, &sheet, cache, eval)));
            self.lines = None;
            self.pointing = None;
            self.failed = None;
            // Drawn of other parts than there are now.
            if let Some(shown) = &mut self.shown {
                shown.sheet.next = 0;
            }
        }
    }

    /// Shows another sheet.
    pub fn turn_to(&mut self, id: u32) {
        if id != self.current {
            self.take_up(Tool::Select);
            self.current = id;
            self.selected = 0;
            self.zoom = None;
        }
    }

    /// Takes in a page that is done.
    fn take_in(&mut self, wait: bool) {
        let Some(work) = &self.working else {
            return;
        };
        let done = if wait {
            work.done
                .recv()
                .map_err(|_| mpsc::TryRecvError::Disconnected)
        } else {
            work.done.try_recv()
        };
        if let Err(mpsc::TryRecvError::Empty) = done {
            return;
        }
        let Some(work) = self.working.take() else {
            return;
        };
        match done {
            // Of parts that have changed since, it is of no use.
            Ok(_) if work.stamp != self.stamp => {}
            Ok(done) => {
                self.lines = Some(done.lines);
                if done.pointing.is_some() {
                    self.pointing = done.pointing;
                }
                self.shown = Some(Shown {
                    sheet: work.sheet,
                    page: done.page,
                    marks: done.marks,
                });
            }
            Err(_) => self.failed = Some(work.sheet),
        }
    }

    /// Begins to compose the page wanted, when it is not the one there is.
    fn start(&mut self, labels: &Labels, ctx: &egui::Context) {
        let (Some(stuff), None) = (&self.stuff, &self.working) else {
            return;
        };
        let Some(sheet) = self.preview.as_ref().or(self.sheet()) else {
            return;
        };
        if self.shown.as_ref().is_some_and(|s| s.sheet == *sheet)
            || self.failed.as_ref() == Some(sheet)
        {
            return;
        }
        let (sheet, stuff) = (sheet.clone(), stuff.clone());
        let mut lines = self.lines.take().unwrap_or_default();
        let point = self.pointing.is_none();
        let (labels, ctx) = (labels.clone(), ctx.clone());
        let (tell, done) = mpsc::channel();
        let of = sheet.clone();
        let made = std::thread::Builder::new()
            .name("drawing-sheet".into())
            .spawn(move || {
                let done = stuff.with_job(&labels, |job| {
                    let page = compose_again(&of, job, &mut lines);
                    let pointing = point.then(|| lines.for_pointing(job));
                    let marks = marks(&page.drawing);
                    (page, marks, pointing)
                });
                let (page, marks, pointing) = done;
                // Nobody listens any more when the window was closed.
                let _ = tell.send(Done {
                    page,
                    marks,
                    lines,
                    pointing,
                });
                ctx.request_repaint();
            });
        match made {
            Ok(_) => {
                self.working = Some(Work {
                    sheet,
                    stamp: self.stamp,
                    done,
                })
            }
            Err(_) => self.failed = Some(sheet),
        }
    }
}

/// The highest number a view or something written has.
fn highest(sheet: &Sheet) -> Option<u32> {
    let views = sheet.views.iter().map(|v| v.id);
    views.chain(sheet.items.iter().map(|i| i.id)).max()
}

/// The words that are drawn on a sheet itself.
pub fn labels(c: &Catalog) -> Labels {
    let t = |k: &str| c.get(k);
    Labels {
        title: t("sheet-l-title"),
        number: t("sheet-l-number"),
        revision: t("sheet-l-revision"),
        scale: t("sheet-l-scale"),
        projection: t("sheet-l-projection"),
        first_angle: t("sheet-l-first"),
        third_angle: t("sheet-l-third"),
        material: t("sheet-l-material"),
        drawn: t("sheet-l-drawn"),
        date: t("sheet-l-date"),
        unit: t("sheet-l-unit"),
        item: t("sheet-l-item"),
        part: t("sheet-l-part"),
        quantity: t("sheet-l-qty"),
        more: c.format("sheet-l-more", kreate_i18n::TextKind::Ui, &[("n", "{n}")]),
        section: c.format(
            "sheet-l-section",
            kreate_i18n::TextKind::Ui,
            &[("a", "{a}")],
        ),
        detail: c.format("sheet-l-detail", kreate_i18n::TextKind::Ui, &[("a", "{a}")]),
        plan: t("sheet-l-plan"),
        storey_plan: c.format(
            "sheet-l-storey-plan",
            kreate_i18n::TextKind::Ui,
            &[("storey", "{storey}")],
        ),
        elevations: [
            t("sheet-l-front"),
            t("sheet-l-right"),
            t("sheet-l-left"),
            t("sheet-l-back"),
        ],
        up: t("sheet-l-up"),
        down: t("sheet-l-down"),
        through: t("sheet-l-through"),
        words: kreate_io::sheet::WORDS
            .iter()
            .map(|(name, _)| (name.to_string(), t(&format!("sheet-word-{name}"))))
            .collect(),
    }
}

/// An operator's parameters.
pub(crate) fn params<const N: usize>(all: [(&'static str, PropertyValue); N]) -> PropertyMap {
    let mut map = PropertyMap::new();
    for (name, value) in all {
        map.set(name, value);
    }
    map
}

pub(crate) fn text(s: impl Into<String>) -> PropertyValue {
    PropertyValue::Text(s.into())
}

/// Changes one property of a sheet, or of something on it, as `sheet.set`
/// has them.
fn set(queue: &mut CommandQueue, sheet: &Sheet, id: u32, property: &str, value: &str) {
    queue.run(
        "sheet.set",
        params([
            ("sheet", text(&sheet.name)),
            ("id", PropertyValue::Int(id.into())),
            ("property", text(property)),
            ("value", text(value)),
        ]),
    );
}

/// The window. Returns where it is, for the scene behind it not to take what
/// is done over it.
pub fn draw(
    ctx: &egui::Context,
    desk: &mut SheetDesk,
    catalog: &Catalog,
    queue: &mut CommandQueue,
) -> Option<egui::Rect> {
    if !desk.open {
        return None;
    }
    let mut open = true;
    let screen = ctx.content_rect();
    let win = egui::Window::new(catalog.get("sheets-window"))
        .id(egui::Id::new("drawing-sheets"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .constrain_to(screen)
        .default_pos(screen.min + egui::vec2(48.0, 84.0))
        .default_size((screen.size() - egui::vec2(96.0, 150.0)).max(egui::vec2(320.0, 240.0)))
        .min_size([320.0, 240.0])
        .show(ctx, |ui| {
            // As large as the window is, whatever is in it.
            let all = ui.available_rect_before_wrap();
            ui.allocate_rect(all, egui::Sense::hover());
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(all));
            panel::head(&mut ui, desk, catalog, queue);
            ui.separator();
            if desk.sheet().is_none() {
                panel::nothing_yet(&mut ui, desk, catalog, queue);
            } else {
                let left = ui.available_rect_before_wrap();
                let wide = (left.width() * 0.36).clamp(120.0, 260.0);
                let split = left.right() - wide;
                let page = left.with_max_x(split - 6.0);
                let side = left.with_min_x(split);
                let mut one = ui.new_child(egui::UiBuilder::new().max_rect(page));
                canvas::draw(&mut one, desk, catalog, queue);
                let mut other = ui.new_child(egui::UiBuilder::new().max_rect(side));
                other.set_clip_rect(side.intersect(ui.clip_rect()));
                panel::settings(&mut other, desk, catalog, queue);
            }
        });
    desk.open = open;
    win.map(|w| w.response.rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2};
    use kreate_math::DVec3;
    use kreate_ops::operator::{Context, Mode};
    use kreate_ops::{History, OperatorRegistry};
    use kreate_scene::sheet::{Item, SizeKind};
    use kreate_ui::Command;

    /// The window over a document, worked with the pointer and the keys.
    struct Rig {
        registry: OperatorRegistry,
        history: History,
        doc: Document,
        cache: ModifierCache,
        ctx: egui::Context,
        desk: SheetDesk,
        catalog: Catalog,
        time: f64,
    }

    impl Rig {
        fn new(lines: &str) -> Self {
            let mut registry = OperatorRegistry::new();
            kreate_ops::register_builtin(&mut registry);
            let mut rig = Self {
                registry,
                history: History::new(),
                doc: Document::new(),
                cache: ModifierCache::new(),
                ctx: egui::Context::default(),
                desk: SheetDesk::default(),
                catalog: crate::shell::load_catalog("en"),
                time: 0.0,
            };
            kreate_ui::install_fonts(&rig.ctx);
            for line in lines.lines() {
                let call = kreate_ops::script::parse_call(&rig.registry, line).expect(line);
                rig.run(call.op_id, &call.params);
            }
            rig.desk.open = true;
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
            let labels = labels(&self.catalog);
            let eval = EvalCtx::at(Default::default());
            let (doc, cache) = (&self.doc, &mut self.cache);
            self.desk
                .refresh(doc, cache, &eval, &labels, &self.ctx, true);
            let mut queue = CommandQueue::new();
            self.time += 0.2;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let _ = ctx.run_ui(input, |ui| {
                draw(ui.ctx(), &mut self.desk, &self.catalog, &mut queue);
            });
            for command in queue.drain() {
                match command {
                    Command::RunOperator { op_id, params, .. } => self.run(&op_id, &params),
                    other => panic!("{other:?}"),
                }
            }
        }

        /// Where a point of the parts is on the screen, as a view shows it.
        fn on(&self, view: usize, p: [f64; 3], away: [f64; 2]) -> Pos2 {
            let shown = self.desk.shown.as_ref().expect("a page");
            let mm = shown.page.views[view].see(DVec3::from(p) * 1e-3) + DVec2::from(away);
            let page = egui::Id::new("drawing-sheet-page");
            let middle = self
                .ctx
                .read_response(page)
                .expect("the page")
                .rect
                .center();
            let d = (mm - self.desk.centre) * self.desk.zoom.expect("a fitted page");
            middle + egui::vec2(d.x as f32, -d.y as f32)
        }

        fn button(at: Pos2, pressed: bool) -> Event {
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }
        }

        fn click(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![Self::button(at, true)]);
            self.frame(vec![Self::button(at, false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key) {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            self.frame(vec![]);
        }

        fn sheet(&self) -> &Sheet {
            &self.doc.design.sheets[0]
        }
    }

    const CUBE: &str = "kreate.ops.object.add_primitive(shape=\"cube\", size=0.04)\n\
                        kreate.ops.sheet.new(views=\"front\", scale=\"1:1\", paper=\"A4\")";

    #[test]
    fn a_size_is_pointed_out_put_down_and_taken_off() {
        let mut rig = Rig::new(CUBE);
        assert!(rig.desk.settled());
        rig.desk.take_up(Tool::Size);
        let edge = rig.on(0, [6.0, 0.0, 20.0], [0.0, 0.0]);
        rig.click(edge);
        assert_eq!(rig.desk.picks.len(), 1, "the top edge");
        rig.click(rig.on(0, [0.0, 0.0, 20.0], [0.0, 14.0]));
        let items = &rig.sheet().items;
        assert_eq!(items.len(), 1);
        let Item::Size { kind, offset, .. } = &items[0].item else {
            panic!("{items:?}");
        };
        assert_eq!(*kind, SizeKind::Horizontal);
        assert!((offset.y - 14.0).abs() < 0.5, "{offset}");
        // It is taken hold of, for its tolerance to be typed.
        let id = items[0].id;
        assert_eq!(rig.desk.selected, id);
        assert!(rig.desk.picks.is_empty());
        rig.key(Key::Escape);
        assert_eq!(rig.desk.tool, Tool::Select);
        assert_eq!(rig.desk.selected, id);
        rig.key(Key::Delete);
        assert!(rig.sheet().items.is_empty());
        assert_eq!(rig.sheet().views.len(), 1);
    }

    #[test]
    fn a_view_is_dragged_and_nudged() {
        let mut rig = Rig::new(CUBE);
        assert_eq!(rig.sheet().views[0].at, None);
        let from = rig.on(0, [0.0, 0.0, 0.0], [0.0, 0.0]);
        let to = rig.on(0, [0.0, 0.0, 0.0], [25.0, -10.0]);
        let before = {
            let v = &rig.desk.shown.as_ref().unwrap().page.views[0];
            (v.lo + v.hi) * 0.5
        };
        rig.frame(vec![Event::PointerMoved(from)]);
        rig.frame(vec![Rig::button(from, true)]);
        rig.frame(vec![Event::PointerMoved(from + (to - from) * 0.5)]);
        rig.frame(vec![Event::PointerMoved(to)]);
        rig.frame(vec![]);
        assert_eq!(rig.sheet().views[0].at, None, "only shown so far");
        rig.frame(vec![Rig::button(to, false)]);
        rig.frame(vec![]);
        let at = rig.sheet().views[0].at.expect("where it was let go");
        assert!(
            (at - before).distance(DVec2::new(25.0, -10.0)) < 0.2,
            "{at} {before}"
        );
        rig.key(Key::ArrowLeft);
        let on = rig.sheet().views[0].at.unwrap();
        assert!((on.x - at.x + 1.0).abs() < 0.02 && (on.y - at.y).abs() < 0.02);
    }

    /// The keys this window asks for, read out of it.
    #[test]
    fn every_word_in_the_window_is_in_the_catalogs() {
        let mut keys: Vec<String> = Vec::new();
        for source in [
            include_str!("sheets.rs"),
            include_str!("sheets/panel.rs"),
            include_str!("sheets/canvas.rs"),
        ] {
            let source = source.split("#[cfg(test)]").next().unwrap();
            let words = source.split('"').filter(|s| {
                let own = s.starts_with("sheet-") || s.starts_with("sheets-");
                (own || s.starts_with("op-sheet-")) && !s.ends_with('-') && !s.contains(['{', ' '])
            });
            keys.extend(words.map(String::from));
        }
        // What widgets are told apart by, and no words.
        keys.retain(|k| {
            let ids = ["which", "field", "choice", "settings"];
            !k.ends_with("-grid") && !ids.iter().any(|i| k == &format!("sheets-{i}"))
        });
        for tool in Tool::ALL {
            keys.push(format!("{}-hint", tool.key()));
            if tool != Tool::Select {
                keys.push(format!("{}-hint-then", tool.key()));
            }
        }
        let tags = |key: &str, all: Vec<&str>| -> Vec<String> {
            let all = all.into_iter();
            all.map(|t| format!("sheets-{key}-{}", t.replace('_', "-")))
                .collect()
        };
        use kreate_scene::sheet::{Characteristic, Finishing, Side};
        keys.extend(tags("side", Side::ALL.map(Side::tag).to_vec()));
        keys.extend(tags("how", Finishing::ALL.map(Finishing::tag).to_vec()));
        keys.extend(tags(
            "gdt",
            Characteristic::ALL.map(Characteristic::tag).to_vec(),
        ));
        keys.extend(tags("condition", vec!["none", "most", "least"]));
        keys.extend(tags("section", vec!["front", "right", "top"]));
        let kinds = SizeKind::ALL.into_iter().filter(|k| *k != SizeKind::Angle);
        keys.extend(tags("kind", kinds.map(SizeKind::tag).collect()));
        assert!(keys.len() > 110, "{}", keys.len());
        for locale in ["en", "ko"] {
            let catalog = crate::shell::load_catalog(locale);
            for key in &keys {
                assert!(catalog.has(key), "{locale}: {key}");
            }
        }
    }
}
