//! The Materials window: Fusion's Physical Material and Appearance dialogs.
//!
//! What this design has and what the library has, as pictures. One is put on
//! what is selected with Apply or a double click, on a part or a single face
//! by dragging it there, on many one after another with Paint; one dropped on
//! another of the design takes its place everywhere. The two tabs are Fusion's
//! two notions: what a part is made of, and what it only looks like.
//!
//! The window draws and asks. What is under the pointer is the application's
//! to find, and what is done there is an operator's.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{vec2, Color32, Rect, Sense, Ui};
use kreate_ops::{OperatorRegistry, PropertyMap};
use kreate_reflect::{OpParams, PropertyValue as V};
use kreate_scene::material_library::{self, Category, LIBRARY};
use kreate_scene::{Document, Material, MaterialId, ObjectId};
use kreate_ui::assets::DraggedMaterial;
use kreate_ui::theme::Theme;

use super::{send_edit, ShellState};
use crate::shelf::Shelf;

/// One of the pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stuff {
    /// A material of the document.
    Own(MaterialId),
    /// One of the library's, by its id.
    Library(&'static str),
    /// One of My Materials.
    Mine(MaterialId),
}

/// Which of a part's two materials the window is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// What it is made of.
    #[default]
    Physical,
    /// What it looks like.
    Appearance,
}

/// What the window wants done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    /// Put on what is selected.
    Apply(Stuff),
    /// Put on what is under the pointer.
    Drop(Stuff),
    /// Put wherever `old` is.
    Replace { old: MaterialId, with: Stuff },
    /// Copied into the design, to be changed by itself.
    Copy(Stuff),
    /// Kept in My Materials.
    Keep(MaterialId),
    /// Taken out of them.
    Forget(MaterialId),
    /// Given its star, or let it go.
    Star(&'static str, bool),
}

/// Which part of the library is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    All,
    Favorites,
    Mine,
    Of(Category),
}

/// A picture that was drawn, and what of.
pub struct Shot {
    pub texture: egui::TextureId,
    pub of: Material,
    /// How often each image on it had been written to.
    pub stamps: Vec<u64>,
}

/// One of the design's materials, as the window lists it.
struct Row {
    id: MaterialId,
    name: String,
    color: Color32,
    /// How many objects have it on or are made of it.
    uses: usize,
    /// Whether it is stuff a part can be made of, or is.
    stuff: bool,
    /// The library's, when it is as the library makes it.
    made: Option<&'static str>,
}

#[derive(Default)]
pub struct MaterialsWindow {
    pub open: bool,
    pub tab: Tab,
    pub place: Place,
    /// A drop and a click are for a face, and not for its part.
    pub to_faces: bool,
    /// The selected parts' slot it is put on; `None` is all of them.
    pub slot: Option<u32>,
    /// Clicks in the view put the chosen one on.
    pub painting: bool,
    pub chosen: Option<Stuff>,
    /// What is being dragged, and whether it is over the view.
    pub dragged: Option<Stuff>,
    pub over_view: bool,
    /// What letting go over the view would do, in words: the application's to
    /// say, as the pointer moves.
    pub says: Option<String>,
    /// And what it would do over one of the design's materials.
    replaces: Option<String>,
    pub asked: Vec<Ask>,
    /// My Materials and the stars, read when the window is first opened.
    pub shelf: Option<Shelf>,
    /// What was drawn, and what is to be: in the order of the window.
    pub shots: HashMap<Stuff, Shot>,
    pub wanted: Vec<Stuff>,
    /// Pictures nothing shows any more, for the application to let go of.
    pub spent: Vec<egui::TextureId>,
    /// Those of the frame before, which the picture on screen may still have.
    pub fading: Vec<egui::TextureId>,
    search: String,
    /// The active object the slot was chosen for.
    slot_of: Option<ObjectId>,
    atlas: Option<egui::TextureHandle>,
    /// The design's materials, at a version of the document.
    rows: Option<(u64, Arc<Vec<Row>>)>,
    /// The library's names, in a language: as shown, and to be searched.
    names: Option<(Option<String>, Names)>,
    /// The name being typed for one of the design's.
    naming: Option<(MaterialId, String)>,
    /// Whether it was open the frame before.
    seen: bool,
}

type Names = Arc<Vec<[String; 2]>>;

/// The library's pictures side by side, in the order of [`ATLAS_IDS`].
///
/// Made by `cargo test -p kreate --test material_preview -- --ignored
/// the_librarys_pictures` whenever the library changes.
const ATLAS: &[u8] = include_bytes!("../../assets/materials.jpg");
const ATLAS_IDS: &str = include_str!("../../assets/materials.txt");
/// How many are beside each other in it.
pub const ATLAS_ACROSS: u32 = 12;

/// The side of a tile's picture, and the room under it for its name.
const SIDE: f32 = 68.0;
const NAME: f32 = 27.0;

/// The colour of a material, for as long as it has no picture.
fn swatch(m: &Material) -> Color32 {
    let c = m.flat().material.base_color.as_swatch();
    let [r, g, b] = [c.r, c.g, c.b].map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8);
    Color32::from_rgb(r, g, b)
}

impl MaterialsWindow {
    /// The document `stuff` is of, for the images it has on.
    pub fn home<'a>(&'a self, doc: &'a Document, stuff: Stuff) -> &'a Document {
        match (stuff, &self.shelf) {
            (Stuff::Mine(_), Some(shelf)) => &shelf.doc,
            _ => doc,
        }
    }

    /// The material a picture is of.
    pub fn material(&self, doc: &Document, stuff: Stuff) -> Option<Material> {
        match stuff {
            Stuff::Own(id) | Stuff::Mine(id) => self.home(doc, stuff).material(id).cloned(),
            Stuff::Library(id) => Some(material_library::find(id)?.material(id)),
        }
    }

    /// Lets go of all that was of a document that is going.
    pub fn forget_document(&mut self) {
        self.spent
            .extend(self.shots.drain().map(|(_, s)| s.texture));
        self.chosen = self.chosen.filter(|c| !matches!(c, Stuff::Own(_)));
        self.painting = false;
        self.dragged = None;
        self.says = None;
        self.asked.clear();
        self.wanted.clear();
        self.slot_of = None;
        self.slot = None;
        self.rows = None;
        self.naming = None;
    }

    /// Shows one of its tabs, as the menus ask for it; the tab that shows
    /// already closes the window.
    pub fn show(&mut self, tab: Tab) {
        self.open = !(self.open && self.tab == tab);
        self.tab = tab;
    }

    /// Opens it for one slot of the active part, from the panel that shows
    /// what is in it.
    pub fn open_on(&mut self, doc: &Document, slot: u32) {
        self.open = true;
        self.slot_of = doc.selection.active;
        let several = self.slot_of.is_some_and(|id| doc.shown_slots(id).len() > 1);
        self.slot = several.then_some(slot);
        self.to_faces = false;
    }

    /// The design's materials, by their names.
    fn rows(&mut self, doc: &Document) -> Arc<Vec<Row>> {
        if let Some((version, rows)) = &self.rows {
            if *version == doc.version() {
                return rows.clone();
            }
        }
        let mut uses: HashMap<MaterialId, usize> = HashMap::new();
        let mut made_of = std::collections::HashSet::new();
        for (id, object) in doc.objects() {
            if object.mesh().is_none() {
                continue;
            }
            let mut on = std::collections::HashSet::new();
            for slot in 0..doc.shown_slots(id).len() {
                let made = doc.made_of(id, slot);
                made_of.extend(made);
                on.extend(made.into_iter().chain(doc.material_id_at(id, slot)));
            }
            for m in on {
                *uses.entry(m).or_default() += 1;
            }
        }
        let mut rows: Vec<Row> = doc
            .materials()
            .map(|(id, m)| {
                let of = m.physical.as_deref().and_then(material_library::find);
                let made = of.filter(|_| m.grain.is_plain() && material_library::is_as_made(m));
                Row {
                    id,
                    name: m.name.clone(),
                    color: swatch(m),
                    uses: uses.get(&id).copied().unwrap_or(0),
                    stuff: made_of.contains(&id)
                        || m.density.is_some()
                        || of.is_some_and(|e| e.category.is_stuff()),
                    made: made.map(|e| e.id),
                }
            })
            .collect();
        rows.sort_by_cached_key(|r| r.name.to_lowercase());
        let rows = Arc::new(rows);
        self.rows = Some((doc.version(), rows.clone()));
        rows
    }

    /// The library's names, and what a search looks in: the name, the id, and
    /// the shelf it is on.
    fn names(&mut self, catalog: &kreate_i18n::Catalog) -> Names {
        let locale = catalog.locales().next().map(ToString::to_string);
        if let Some((of, names)) = &self.names {
            if *of == locale {
                return names.clone();
            }
        }
        let names = LIBRARY.iter().map(|m| {
            let name = catalog.get(&m.name_key());
            let shelf = catalog.get(m.category.name_key());
            let all = format!("{name} {} {shelf}", m.id.replace('_', " "));
            [name, all.to_lowercase()]
        });
        let names = Arc::new(names.collect::<Vec<_>>());
        self.names = Some((locale, names.clone()));
        names
    }
}

/// Where a library material's picture is on the atlas.
fn on_atlas(id: &str) -> Option<Rect> {
    let at = ATLAS_IDS.lines().position(|l| l == id)? as u32;
    let down = (ATLAS_IDS.lines().count() as u32).div_ceil(ATLAS_ACROSS);
    let size = vec2(1.0 / ATLAS_ACROSS as f32, 1.0 / down as f32);
    let (x, y) = ((at % ATLAS_ACROSS) as f32, (at / ATLAS_ACROSS) as f32);
    let whole = Rect::from_min_size(egui::pos2(x * size.x, y * size.y), size);
    // A texel in, for the next one's edge not to show.
    Some(whole.shrink2(size / 128.0))
}

fn atlas(ctx: &egui::Context, state: &mut ShellState) -> Option<egui::TextureId> {
    if state.materials.atlas.is_none() {
        let read = image::load_from_memory(ATLAS).ok()?.to_rgba8();
        let size = [read.width() as usize, read.height() as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, read.as_raw());
        let loaded = ctx.load_texture("material-atlas", pixels, egui::TextureOptions::LINEAR);
        state.materials.atlas = Some(loaded);
    }
    state.materials.atlas.as_ref().map(|a| a.id())
}

/// A picture, and the part of it that is meant.
type Picture = Option<(egui::TextureId, Rect)>;

const WHOLE: Rect = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));

/// The picture of `stuff`. One of the design's own is asked for when there is
/// none of it yet or an old one, which is shown until then.
fn picture(
    state: &mut ShellState,
    doc: &Document,
    stuff: Stuff,
    atlas: Option<egui::TextureId>,
) -> Picture {
    let on = |id: &str| Some((atlas?, on_atlas(id)?));
    let id = match stuff {
        Stuff::Library(id) => return on(id),
        Stuff::Own(id) | Stuff::Mine(id) => id,
    };
    if let (Stuff::Own(_), Some((_, rows))) = (stuff, &state.materials.rows) {
        let made = rows.iter().find(|r| r.id == id).and_then(|r| r.made);
        if let Some(there) = made.and_then(on) {
            return Some(there);
        }
    }
    let home = state.materials.home(doc, stuff);
    let now = home.material(id)?;
    let shot = state.materials.shots.get(&stuff);
    let fresh = shot.is_some_and(|s| s.of == *now && s.stamps == stamps(home, now));
    let there = shot.map(|s| (s.texture, WHOLE));
    if !fresh && !state.materials.wanted.contains(&stuff) {
        state.materials.wanted.push(stuff);
    }
    there
}

/// How often each image on a material has been written to.
pub fn stamps(doc: &Document, m: &Material) -> Vec<u64> {
    let maps = kreate_scene::MaterialMap::ALL;
    let maps = maps.into_iter().filter_map(|map| m.map(map));
    let nodes = m.graph.iter().flat_map(|g| g.images());
    let images = maps.chain(nodes).filter_map(|id| doc.image(id));
    images.map(|i| i.revision()).collect()
}

fn paint_picture(ui: &Ui, rect: Rect, picture: Picture, color: Color32, tint: Color32) {
    match picture {
        Some((texture, uv)) => egui::Image::new((texture, rect.size()))
            .uv(uv)
            .corner_radius(6)
            .tint(tint)
            .paint_at(ui, rect),
        None => {
            ui.painter().rect_filled(rect, 6.0, color);
        }
    }
}

/// A star: full, or only its outline.
fn paint_star(ui: &Ui, middle: egui::Pos2, radius: f32, full: bool, color: Color32) {
    let points: Vec<egui::Pos2> = (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { radius } else { radius * 0.44 };
            let a = std::f32::consts::PI * (i as f32 / 5.0 - 0.5);
            middle + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    if full {
        // From the middle out: egui fills only an outline that never turns in.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(middle, color);
        for p in &points {
            mesh.colored_vertex(*p, color);
        }
        for i in 0..10u32 {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
        }
        ui.painter().add(mesh);
    }
    let outline = egui::Shape::closed_line(points, egui::Stroke::new(1.0, color));
    ui.painter().add(outline);
}

/// A row of choices, one of them on: each with its name and its hint. The one
/// that was clicked.
pub(super) fn choices(
    ui: &mut Ui,
    theme: &Theme,
    of: &[(String, String)],
    on: usize,
) -> Option<usize> {
    let mut picked = None;
    egui::Frame::new()
        .fill(theme.sunken)
        .stroke(egui::Stroke::new(1.0, theme.border))
        .corner_radius(5)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, (name, hint)) in of.iter().enumerate() {
                    let words = egui::RichText::new(name);
                    let (words, fill, edge) = match i == on {
                        true => (
                            words.strong().color(theme.text),
                            theme.accent_wash,
                            egui::Stroke::new(1.0, theme.accent.gamma_multiply(0.55)),
                        ),
                        false => (
                            words.color(theme.text_dim),
                            Color32::TRANSPARENT,
                            egui::Stroke::NONE,
                        ),
                    };
                    let button = egui::Button::new(words).fill(fill).stroke(edge);
                    let mut response = ui.add(button.corner_radius(4));
                    if !hint.is_empty() {
                        response = response.on_hover_text(hint);
                    }
                    if response.clicked() && i != on {
                        picked = Some(i);
                    }
                }
            });
        });
    picked
}

/// What a tile shows.
struct Tile {
    stuff: Stuff,
    name: String,
    color: Color32,
    /// Whether it has its star; `None` cannot have one.
    star: Option<bool>,
    /// Drawn paler: nothing has it on.
    idle: bool,
    hint: String,
}

/// What was done in the window.
#[derive(Default)]
struct Done {
    asked: Vec<Ask>,
    chosen: Option<Stuff>,
    dragged: Option<Stuff>,
    /// An operator to run on one of the design's.
    run: Option<(&'static str, MaterialId)>,
}

/// The tiles in rows, as many beside each other as there is room for.
fn draw_tiles(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    atlas: Option<egui::TextureId>,
    tiles: &[Tile],
    done: &mut Done,
) {
    let gap = 6.0;
    let across = ((ui.available_width() + gap) / (SIDE + gap)).floor();
    let across = across.max(1.0) as usize;
    ui.spacing_mut().item_spacing = vec2(gap, 4.0);
    for line in tiles.chunks(across) {
        ui.horizontal(|ui| {
            for tile in line {
                draw_tile(ui, state, doc, atlas, tile, done);
            }
        });
    }
}

fn draw_tile(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    atlas: Option<egui::TextureId>,
    tile: &Tile,
    done: &mut Done,
) {
    let theme = kreate_ui::theme::from_ui(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(SIDE, SIDE + NAME), Sense::hover());
    let id = ui.id().with(("material-tile", tile.stuff));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let face = Rect::from_min_size(rect.min, egui::Vec2::splat(SIDE));
    let shown = picture(state, doc, tile.stuff, atlas);
    let tint = match tile.idle {
        true => Color32::from_white_alpha(150),
        false => Color32::WHITE,
    };
    paint_picture(ui, face, shown, tile.color, tint);

    // One of the design's is a place to drop another on.
    let carried = state.materials.dragged.filter(|d| *d != tile.stuff);
    let onto = match (tile.stuff, carried) {
        (Stuff::Own(old), Some(with)) => response
            .dnd_hover_payload::<DraggedMaterial>()
            .map(|_| (old, with)),
        _ => None,
    };
    let chosen = state.materials.chosen == Some(tile.stuff);
    let edge = match (chosen || onto.is_some(), response.hovered()) {
        (true, _) => Some(egui::Stroke::new(2.0, theme.accent)),
        (false, true) => Some(egui::Stroke::new(1.0, theme.border_strong)),
        (false, false) => None,
    };
    if let Some(edge) = edge {
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(face, 6.0, edge, inside);
    }
    if let Some((old, with)) = onto {
        let args = [("old", tile.name.as_str())];
        let says = state.catalog.get_args("materials-drop-replaces", &args);
        state.materials.replaces = Some(says);
        if response.dnd_release_payload::<DraggedMaterial>().is_some() {
            done.asked.push(Ask::Replace { old, with });
            state.materials.dragged = None;
        }
    }

    // Its name, in two lines at most.
    let color = if chosen { theme.text } else { theme.text_dim };
    let font = egui::FontId::proportional(10.5);
    let mut words = egui::text::LayoutJob::simple(tile.name.clone(), font, color, SIDE);
    words.halign = egui::Align::Center;
    words.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(words);
    let top = egui::pos2(rect.center().x, face.max.y + 2.0);
    ui.painter().galley(top, galley, color);

    let mut starred = false;
    if let (Some(on), Stuff::Library(id)) = (tile.star, tile.stuff) {
        if on || response.contains_pointer() {
            let corner = face.right_top() + vec2(-20.0, 2.0);
            let corner = Rect::from_min_size(corner, vec2(18.0, 18.0));
            let star = ui.interact(corner, response.id.with("star"), Sense::click());
            let dark = Color32::from_black_alpha(if star.hovered() { 190 } else { 110 });
            ui.painter().circle_filled(corner.center(), 9.0, dark);
            let color = match on || star.hovered() {
                true => Color32::from_rgb(0xF2, 0xC1, 0x4E),
                false => Color32::WHITE,
            };
            paint_star(ui, corner.center(), 5.5, on, color);
            starred = star.clicked();
            if starred {
                done.asked.push(Ask::Star(id, !on));
            }
        }
    }
    if response.drag_started() {
        response.dnd_set_drag_payload(DraggedMaterial);
        done.dragged = Some(tile.stuff);
        done.chosen = Some(tile.stuff);
    }
    if response.double_clicked() && !starred {
        done.asked.push(Ask::Apply(tile.stuff));
    }
    if (response.clicked() || response.secondary_clicked()) && !starred {
        done.chosen = Some(tile.stuff);
    }
    let response = match state.materials.dragged {
        Some(_) => response,
        None => response.on_hover_text(&tile.hint),
    };
    response.context_menu(|ui| draw_tile_menu(ui, state, tile, done));
}

fn draw_tile_menu(ui: &mut Ui, state: &ShellState, tile: &Tile, done: &mut Done) {
    use kreate_ui::context_menu::{menu_row, menu_separator, style_menu_popup};
    style_menu_popup(ui, state.touch);
    let row = |ui: &mut Ui, key: &str| {
        let hit = menu_row(ui, &state.catalog.get(key), "", true, true).clicked();
        if hit {
            ui.close();
        }
        hit
    };
    if row(ui, "materials-apply") {
        done.asked.push(Ask::Apply(tile.stuff));
    }
    match tile.stuff {
        Stuff::Library(id) => {
            if row(ui, "materials-menu-edit") {
                done.asked.push(Ask::Copy(tile.stuff));
            }
            let on = tile.star == Some(true);
            let key = match on {
                true => "materials-menu-unfavorite",
                false => "materials-menu-favorite",
            };
            if row(ui, key) {
                done.asked.push(Ask::Star(id, !on));
            }
        }
        Stuff::Mine(id) => {
            if row(ui, "materials-menu-edit") {
                done.asked.push(Ask::Copy(tile.stuff));
            }
            menu_separator(ui);
            if row(ui, "materials-menu-forget") {
                done.asked.push(Ask::Forget(id));
            }
        }
        Stuff::Own(id) => {
            if row(ui, "materials-menu-duplicate") {
                done.asked.push(Ask::Copy(tile.stuff));
            }
            if row(ui, "materials-menu-select") {
                done.run = Some(("material.select_objects", id));
            }
            if row(ui, "materials-menu-keep") {
                done.asked.push(Ask::Keep(id));
            }
            menu_separator(ui);
            if row(ui, "materials-menu-delete") {
                done.run = Some(("material.delete", id));
            }
        }
    }
}

fn library_tile(state: &ShellState, at: usize, names: &[[String; 2]]) -> Tile {
    let entry = &LIBRARY[at];
    let stars = state.materials.shelf.as_ref().map(|s| &s.stars);
    let name = names[at][0].clone();
    let hint = match entry.category.is_stuff() {
        // i18n-exempt: a translated name, and a weight in its unit
        true => format!("{name}\n{:.0} kg/m³", entry.density),
        false => name.clone(),
    };
    let [r, g, b] = [entry.color >> 16, entry.color >> 8, entry.color].map(|c| c as u8);
    Tile {
        stuff: Stuff::Library(entry.id),
        name,
        color: Color32::from_rgb(r, g, b),
        star: Some(stars.is_some_and(|s| s.contains(entry.id))),
        idle: false,
        hint,
    }
}

/// How many objects have it, in words.
fn uses(catalog: &kreate_i18n::Catalog, count: usize) -> String {
    match count {
        0 => catalog.get("materials-uses-none"),
        1 => catalog.get("materials-uses-one"),
        n => catalog.get_args("materials-uses", &[("count", n.to_string().as_str())]),
    }
}

/// The window, and what is dragged out of it over the view.
pub(super) fn draw(
    ctx: &egui::Context,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    view: Rect,
) {
    let window = &mut state.materials;
    window.over_view = false;
    window.replaces = None;
    window.wanted.clear();
    let new = !std::mem::replace(&mut window.seen, window.open);
    if !window.open {
        window.painting = false;
        window.dragged = None;
        return;
    }
    let shelf = window
        .shelf
        .get_or_insert_with(|| Shelf::load(crate::prefs::config_dir()));
    // One that is gone, by an undo or a purge, is no longer chosen.
    let there = window.chosen.is_some_and(|stuff| match stuff {
        Stuff::Own(id) => doc.material(id).is_some(),
        Stuff::Mine(id) => shelf.doc.material(id).is_some(),
        Stuff::Library(_) => true,
    });
    if !there {
        window.chosen = None;
        window.painting = false;
    }
    // It opens on what the active part has.
    if let (true, None, Some(active)) = (new, window.chosen, doc.selection.active) {
        let slot = window.slot.map_or(0, |s| s as usize);
        let has = match window.tab {
            Tab::Physical => doc.made_of(active, slot),
            Tab::Appearance => doc.material_id_at(active, slot),
        };
        window.chosen = has.map(Stuff::Own);
    }
    if !egui::DragAndDrop::has_payload_of_type::<DraggedMaterial>(ctx) {
        window.dragged = None;
    }
    let atlas = atlas(ctx, state);
    let mut open = true;
    let mut done = Done::default();
    let screen = ctx.content_rect();
    let size = vec2(336.0, (screen.height() - 160.0).clamp(300.0, 660.0));
    let place = match view.is_positive() {
        true => egui::pos2(view.max.x - size.x - 60.0, view.min.y + 40.0),
        false => screen.min + vec2(40.0, 60.0),
    };
    let shown = egui::Window::new(state.catalog.get("materials-window"))
        .id(egui::Id::new("materials-window"))
        .default_pos(place.max(screen.min))
        .default_size(size)
        .min_size(vec2(252.0, 300.0))
        .collapsible(false)
        .resizable(true)
        .constrain_to(screen)
        .open(&mut open)
        .show(ctx, |ui| {
            draw_contents(ui, state, doc, registry, atlas, &mut done);
        });
    if let Some(shown) = shown {
        state.viewport_blockers.push(shown.response.rect);
    }
    let window = &mut state.materials;
    window.open = open;
    if let Some(chosen) = done.chosen {
        if window.chosen != Some(chosen) {
            window.naming = None;
        }
        window.chosen = Some(chosen);
    }
    if done.dragged.is_some() {
        window.dragged = done.dragged;
    }
    window.asked.append(&mut done.asked);
    if let Some((op, uid)) = done
        .run
        .and_then(|(op, id)| Some((op, doc.material_uid(id)?)))
    {
        let mut p = PropertyMap::new();
        p.set("material", V::Text(uid.raw().to_string()));
        state.queue.run(op, p);
    }
    draw_dragged(ctx, state, doc, atlas, view);
}

/// The picture that goes with the pointer, and the drop on the view.
fn draw_dragged(
    ctx: &egui::Context,
    state: &mut ShellState,
    doc: &Document,
    atlas: Option<egui::TextureId>,
    view: Rect,
) {
    let Some(stuff) = state.materials.dragged else {
        return;
    };
    let Some(at) = ctx.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let blocked = state.viewport_blockers.iter().any(|r| r.contains(at));
    let over = view.contains(at) && !blocked;
    state.materials.over_view = over;
    if ctx.input(|i| i.pointer.any_released()) {
        if over {
            state.materials.asked.push(Ask::Drop(stuff));
        }
        egui::DragAndDrop::clear_payload(ctx);
        state.materials.dragged = None;
        return;
    }
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let shown = picture(state, doc, stuff, atlas);
    let says = match over {
        true => state.materials.says.clone(),
        false => state.materials.replaces.take(),
    };
    egui::Area::new(egui::Id::new("material-dragged"))
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(at + vec2(14.0, 14.0))
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            paint_picture(ui, rect, shown, Color32::GRAY, Color32::WHITE);
            if let Some(says) = says {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    // i18n-exempt: made of translated words and the user's names
                    ui.label(egui::RichText::new(says).small());
                });
            }
        });
}

fn draw_contents(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    atlas: Option<egui::TextureId>,
    done: &mut Done,
) {
    let theme = kreate_ui::theme::from_ui(ui);
    let t = |key: &str| state.catalog.get(key);
    let tabs = [
        (
            t("materials-tab-physical"),
            t("materials-tab-physical-hint"),
        ),
        (
            t("materials-tab-appearance"),
            t("materials-tab-appearance-hint"),
        ),
    ];
    let on = usize::from(state.materials.tab == Tab::Appearance);
    if let Some(i) = choices(ui, &theme, &tabs, on) {
        state.materials.tab = [Tab::Physical, Tab::Appearance][i];
    }
    draw_target(ui, state, doc, &theme);
    ui.add_space(2.0);

    // What is chosen, at the bottom, whatever is scrolled above it.
    if let Some(chosen) = state.materials.chosen {
        let most = ui.available_height() * 0.5;
        egui::Panel::bottom("material-chosen")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("material-chosen-scroll")
                    .max_height(most)
                    // As tall as what is in it, up to that: a panel as tall as
                    // its contents gives them only the height it had.
                    .min_scrolled_height(most)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        draw_chosen(ui, state, doc, registry, atlas, chosen, done);
                    });
            });
    }

    let rows = state.materials.rows(doc);
    let physical = state.materials.tab == Tab::Physical;
    let shown: Vec<Tile> = rows
        .iter()
        .filter(|r| r.stuff || !physical)
        .map(|r| Tile {
            stuff: Stuff::Own(r.id),
            name: r.name.clone(),
            color: r.color,
            star: None,
            idle: r.uses == 0,
            // i18n-exempt: the user's own name, and translated words
            hint: format!("{}\n{}", r.name, uses(&state.catalog, r.uses)),
        })
        .collect();
    let title = state.catalog.get("materials-in-design");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        if shown.is_empty() {
            let words = state.catalog.get("materials-in-design-empty");
            ui.add(egui::Label::new(egui::RichText::new(words).color(theme.text_dim)).wrap());
            return;
        }
        let line = SIDE + NAME + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("materials-in-design")
            .max_height((ui.available_height() * 0.4).max(line))
            .auto_shrink([false, true])
            .show(ui, |ui| draw_tiles(ui, state, doc, atlas, &shown, done));
        if rows.iter().any(|r| r.uses == 0) {
            let button = ui
                .small_button(state.catalog.get("materials-remove-unused"))
                .on_hover_text(state.catalog.get("materials-remove-unused-hint"));
            if button.clicked() {
                state.queue.run("data.purge", PropertyMap::new());
            }
        }
    });
    ui.add_space(2.0);

    let title = state.catalog.get("materials-library");
    kreate_ui::panel::section(ui, &title, true, |ui| {
        draw_library(ui, state, doc, atlas, &theme, done);
    });
}

/// Whether it goes on parts or on faces, and on which slot.
fn draw_target(ui: &mut Ui, state: &mut ShellState, doc: &Document, theme: &Theme) {
    let active = doc.selection.active;
    if state.materials.slot_of != active {
        state.materials.slot_of = active;
        state.materials.slot = None;
    }
    let slots = active.map_or(Vec::new(), |id| {
        let name = |slot| match doc.material_at(id, slot) {
            Some(m) => m.name.clone(),
            None => state.catalog.get("material-empty-slot"),
        };
        (0..doc.shown_slots(id).len()).map(name).collect()
    });
    let appearance = state.materials.tab == Tab::Appearance;
    if !appearance {
        state.materials.to_faces = false;
        if slots.len() < 2 {
            return;
        }
    }
    ui.horizontal_wrapped(|ui| {
        if appearance {
            ui.label(state.catalog.get("materials-apply-to"));
            let of = ["materials-to-parts", "materials-to-faces"];
            let of = of.map(|key| (state.catalog.get(key), String::new()));
            let on = usize::from(state.materials.to_faces);
            if let Some(i) = choices(ui, theme, &of, on) {
                state.materials.to_faces = i == 1;
            }
        }
        if slots.len() < 2 || state.materials.to_faces {
            return;
        }
        ui.label(state.catalog.get("materials-slot"));
        let all = state.catalog.get("materials-slot-all");
        let named = |slot: u32| {
            let name = slots.get(slot as usize).map_or("", String::as_str);
            // i18n-exempt: a number and the user's own name
            format!("{slot}: {name}")
        };
        // Its glass is not to become steel by a click that was for the frame.
        if !appearance && state.materials.slot.is_none() {
            state.materials.slot = Some(0);
        }
        egui::ComboBox::from_id_salt("materials-slot")
            .selected_text(state.materials.slot.map_or(all.clone(), named))
            .width(110.0)
            .show_ui(ui, |ui| {
                let slot = &mut state.materials.slot;
                if appearance {
                    ui.selectable_value(slot, None, all);
                }
                for at in 0..slots.len() as u32 {
                    ui.selectable_value(slot, Some(at), named(at));
                }
            });
    });
}

fn draw_library(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    atlas: Option<egui::TextureId>,
    theme: &Theme,
    done: &mut Done,
) {
    let physical = state.materials.tab == Tab::Physical;
    let categories = Category::ALL.into_iter();
    let categories = categories.filter(|c| c.is_stuff() || !physical);
    let places: Vec<Place> = [Place::All, Place::Favorites, Place::Mine]
        .into_iter()
        .chain(categories.map(Place::Of))
        .collect();
    let mut place = state.materials.place;
    if !places.contains(&place) {
        place = Place::All;
    }
    let name = |place: Place| {
        state.catalog.get(match place {
            Place::All => "materials-shelf-all",
            Place::Favorites => "materials-shelf-favorites",
            Place::Mine => "materials-shelf-mine",
            Place::Of(c) => c.name_key(),
        })
    };
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("materials-shelf")
            .selected_text(name(place))
            .width(118.0)
            .height(420.0)
            .show_ui(ui, |ui| {
                for one in &places {
                    ui.selectable_value(&mut place, *one, name(*one));
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut state.materials.search)
                .hint_text(state.catalog.get("materials-search"))
                .desired_width(f32::INFINITY),
        );
    });
    state.materials.place = place;
    ui.add_space(4.0);

    let names = state.materials.names(&state.catalog);
    let wanted = state.materials.search.trim().to_lowercase();
    let words: Vec<&str> = wanted.split_whitespace().collect();
    let found = |text: &str| words.iter().all(|w| text.contains(w));
    // Each group under its heading, when more than one shelf is looked at.
    let mut groups: Vec<(Option<String>, Vec<Tile>)> = Vec::new();
    if place == Place::Mine || (place == Place::All && !words.is_empty()) {
        let shelf = state.materials.shelf.iter();
        let mut mine: Vec<Tile> = shelf
            .flat_map(|s| s.doc.materials())
            .filter(|(_, m)| found(&m.name.to_lowercase()))
            .map(|(id, m)| Tile {
                stuff: Stuff::Mine(id),
                name: m.name.clone(),
                color: swatch(m),
                star: None,
                idle: false,
                hint: m.name.clone(),
            })
            .collect();
        mine.sort_by_cached_key(|t| t.name.to_lowercase());
        let heading = (place == Place::All).then(|| name(Place::Mine));
        groups.push((heading, mine));
    }
    for category in Category::ALL {
        if physical && !category.is_stuff() {
            continue;
        }
        let shelf = state.materials.shelf.as_ref();
        let on = |id: &str| match place {
            Place::All => true,
            Place::Favorites => shelf.is_some_and(|s| s.stars.contains(id)),
            Place::Mine => false,
            Place::Of(c) => c == category,
        };
        let tiles = LIBRARY
            .iter()
            .enumerate()
            .filter(|(at, m)| m.category == category && on(m.id) && found(&names[*at][1]))
            .map(|(at, _)| library_tile(state, at, &names));
        let tiles: Vec<Tile> = tiles.collect();
        match (place, groups.last_mut()) {
            // The favourites are few: together.
            (Place::Favorites, Some((_, all))) => all.extend(tiles),
            (Place::All, _) => groups.push((Some(name(Place::Of(category))), tiles)),
            _ => groups.push((None, tiles)),
        }
    }
    groups.retain(|(_, tiles)| !tiles.is_empty());
    egui::ScrollArea::vertical()
        .id_salt("materials-library")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if groups.is_empty() {
                let words = state.catalog.get(match place {
                    Place::Favorites if words.is_empty() => "materials-favorites-empty",
                    Place::Mine if words.is_empty() => "materials-mine-empty",
                    _ => "materials-none-found",
                });
                let words = egui::RichText::new(words).color(theme.text_dim);
                ui.add(egui::Label::new(words).wrap());
            }
            for (heading, tiles) in groups {
                if let Some(heading) = heading {
                    let words = egui::RichText::new(heading).small().strong();
                    ui.label(words.color(theme.text_dim));
                }
                draw_tiles(ui, state, doc, atlas, &tiles, done);
                ui.add_space(4.0);
            }
        });
}

/// What is chosen: its picture, what can be done with it, and what it is like.
fn draw_chosen(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    atlas: Option<egui::TextureId>,
    chosen: Stuff,
    done: &mut Done,
) {
    let Some(material) = state.materials.material(doc, chosen) else {
        return;
    };
    let theme = kreate_ui::theme::from_ui(ui);
    let entry = material.physical.as_deref();
    let entry = entry.and_then(material_library::find);
    let shown = picture(state, doc, chosen, atlas);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
        paint_picture(ui, rect, shown, swatch(&material), Color32::WHITE);
        ui.vertical(|ui| {
            match (chosen, entry) {
                (Stuff::Own(id), _) => draw_name(ui, state, id, &material),
                (Stuff::Library(_), Some(entry)) => {
                    ui.strong(state.catalog.get(&entry.name_key()));
                }
                // i18n-exempt: the user's own name for it
                _ => {
                    ui.strong(&material.name);
                }
            }
            let shelf = entry.map(|e| state.catalog.get(e.category.name_key()));
            let used = match chosen {
                Stuff::Own(id) => {
                    let rows = state.materials.rows(doc);
                    let row = rows.iter().find(|r| r.id == id);
                    row.map(|r| uses(&state.catalog, r.uses))
                }
                _ => None,
            };
            let about: Vec<String> = shelf.into_iter().chain(used).collect();
            // i18n-exempt: translated words
            let about = egui::RichText::new(about.join(" · "));
            ui.label(about.small().color(theme.text_dim));
            draw_actions(ui, state, doc, chosen, done);
        });
    });

    let physical = state.materials.tab == Tab::Physical;
    let title = state.catalog.get("materials-section-physical");
    if !matches!(chosen, Stuff::Own(_)) {
        kreate_ui::panel::section(ui, &title, physical, |ui| {
            draw_figures(ui, state, &material);
        });
        return;
    }
    let look = state.catalog.get("materials-section-look");
    kreate_ui::panel::section(ui, &look, false, |ui| {
        draw_look_fields(ui, state, registry, &material);
    });
    kreate_ui::panel::section(ui, &title, false, |ui| {
        draw_physical_fields(ui, state, registry, &material);
    });
    if material_library::has_grain(&material) {
        let title = state.catalog.get("materials-section-grain");
        kreate_ui::panel::section(ui, &title, false, |ui| {
            draw_grain_fields(ui, state, registry, &material);
        });
    }
}

/// The name of one of the design's, in a field: Enter or a click away keeps
/// what is typed.
fn draw_name(ui: &mut Ui, state: &mut ShellState, id: MaterialId, material: &Material) {
    let mut text = match &state.materials.naming {
        Some((of, text)) if *of == id => text.clone(),
        _ => material.name.clone(),
    };
    let field = ui
        .add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY))
        .on_hover_text(state.catalog.get("materials-name"));
    if field.changed() {
        state.materials.naming = Some((id, text.clone()));
    }
    if field.lost_focus() {
        state.materials.naming = None;
        let kept = !ui.input(|i| i.key_pressed(egui::Key::Escape));
        let name = kreate_i18n::normalize(text.trim());
        if kept && !name.is_empty() && name != material.name {
            let mut p = PropertyMap::new();
            p.set("material", V::Text(material.uid.raw().to_string()));
            p.set("name", V::Text(name));
            state.queue.run("material.rename", p);
        }
    }
}

fn draw_actions(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    chosen: Stuff,
    done: &mut Done,
) {
    let selected = || {
        let ids = doc.selection.active.iter().chain(&doc.selection.objects);
        ids.filter_map(|id| doc.object(*id))
    };
    let on_parts = selected().any(|o| o.mesh().is_some());
    let t = |key: &str| state.catalog.get(key);
    ui.horizontal_wrapped(|ui| {
        let apply = ui
            .add_enabled(on_parts, egui::Button::new(t("materials-apply")))
            .on_hover_text(t("materials-apply-hint"))
            .on_disabled_hover_text(t("materials-select-first"));
        if apply.clicked() {
            done.asked.push(Ask::Apply(chosen));
        }
        let paint = ui
            .selectable_label(state.materials.painting, t("materials-paint"))
            .on_hover_text(t("materials-paint-hint"));
        if paint.clicked() {
            state.materials.painting = !state.materials.painting;
        }
        if !matches!(chosen, Stuff::Own(_)) && ui.button(t("materials-menu-edit")).clicked() {
            done.asked.push(Ask::Copy(chosen));
        }
        let appearance = state.materials.tab == Tab::Appearance;
        if appearance && selected().any(|o| !o.looks.is_empty()) {
            let clear = ui
                .button(t("materials-clear"))
                .on_hover_text(t("op-material-clear-appearance-desc"));
            if clear.clicked() {
                let mut p = PropertyMap::new();
                let slot = state.materials.slot.map_or(-1, i64::from);
                p.set("slot", V::Int(slot));
                state.queue.run("material.clear_appearance", p);
            }
        }
    });
}

/// The fields of operator `id` that `keep` names, and what they are changed to
/// sent, for `material` wherever it is.
fn draw_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    registry: &OperatorRegistry,
    material: &Material,
    (id, mut params): (&str, PropertyMap),
    keep: impl Fn(&str) -> bool,
) {
    let Some(info) = registry.get(id) else {
        return;
    };
    params.set("material", V::Text(material.uid.raw().to_string()));
    let changed = kreate_ui::property_editor::property_editor_where(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        &mut params,
        keep,
    );
    if changed {
        let dragging = ui.input(|i| i.pointer.any_down());
        send_edit(state, info.id, params, dragging);
    }
}

/// The few numbers most looks come down to; the Material tab has the rest.
fn draw_look_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    registry: &OperatorRegistry,
    material: &Material,
) {
    if material.graph.is_some() && !material_library::has_own_finish(material) {
        ui.weak(state.catalog.get("material-uses-nodes"));
        return;
    }
    let params = kreate_ops::ops::object::material_params(material, 0).to_map();
    let few = |name: &str| {
        matches!(
            name,
            "color"
                | "metallic"
                | "roughness"
                | "coat"
                | "sheen"
                | "transmission"
                | "alpha"
                | "emission"
                | "emission_strength"
        )
    };
    let id = "material.set_properties";
    draw_fields(ui, state, registry, material, (id, params), few);
}

/// What a material weighs and bears, to be set.
pub(super) fn draw_physical_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    registry: &OperatorRegistry,
    material: &Material,
) {
    let params = kreate_ops::ops::material::SetPhysicalParams::of(material).to_map();
    let figures = |name: &str| !matches!(name, "slot" | "material");
    let id = "material.set_physical";
    draw_fields(ui, state, registry, material, (id, params), figures);
    ui.weak(egui::RichText::new(state.catalog.get("materials-figures-note")).small());
}

/// Which way the grain runs, and how large it is.
pub(super) fn draw_grain_fields(
    ui: &mut Ui,
    state: &mut ShellState,
    registry: &OperatorRegistry,
    material: &Material,
) {
    let params = kreate_ops::ops::material::SetGrainParams {
        rotation: material.grain.turn.map(|a| f64::from(a).to_radians()),
        scale: f64::from(material.grain.scale),
        ..Default::default()
    }
    .to_map();
    let now = material.grain.axis();
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("materials-grain-along"));
        for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
            // i18n-exempt: an axis
            let button = ui.selectable_label(now == Some(axis), name);
            if button.clicked() && now != Some(axis) {
                let mut p = params.clone();
                p.set("material", V::Text(material.uid.raw().to_string()));
                p.set("axis", V::Text(name.to_lowercase()));
                state.queue.run("material.set_grain", p);
            }
        }
    });
    let turned = |name: &str| matches!(name, "rotation" | "scale");
    let id = "material.set_grain";
    draw_fields(ui, state, registry, material, (id, params), turned);
}

/// What a material weighs and bears, to be read.
fn draw_figures(ui: &mut Ui, state: &ShellState, material: &Material) {
    let theme = kreate_ui::theme::from_ui(ui);
    let density = material.density.map(|d| ("density", d, "kg/m³"));
    let figures = material_library::engineering_of(material);
    let rest = figures.iter().map(|(p, v)| (p.tag(), v, p.unit().0));
    egui::Grid::new("material-figures")
        .num_columns(2)
        .spacing([12.0, 3.0])
        .show(ui, |ui| {
            for (tag, value, unit) in density.into_iter().chain(rest) {
                let name = state.catalog.get(&format!("materials-figure-{tag}"));
                ui.label(egui::RichText::new(name).color(theme.text_dim));
                // i18n-exempt: a number in its unit
                ui.label(format!("{} {unit}", plain(value)));
                ui.end_row();
            }
        });
    ui.weak(egui::RichText::new(state.catalog.get("materials-figures-note")).small());
}

/// A figure with no more digits than it means.
pub fn plain(value: f64) -> String {
    let digits = match value.abs() {
        v if v >= 100.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    let text = format!("{value:.digits$}");
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A material that is new to the library has no picture until the pictures
    /// are made again, and one put between others would shift them all.
    #[test]
    fn every_material_of_the_library_has_its_picture() {
        let ids: Vec<&str> = LIBRARY.iter().map(|m| m.id).collect();
        let drawn: Vec<&str> = ATLAS_IDS.lines().collect();
        assert_eq!(drawn, ids, "make the library's pictures again");
        let read = image::load_from_memory(ATLAS).expect("a picture");
        let side = read.width() / ATLAS_ACROSS;
        let down = (ids.len() as u32).div_ceil(ATLAS_ACROSS);
        assert_eq!(read.width(), side * ATLAS_ACROSS);
        assert_eq!(read.height(), side * down);
        for id in ids {
            let on = on_atlas(id).expect(id);
            assert!(WHOLE.contains_rect(on), "{id}: {on:?}");
        }
    }

    #[test]
    fn every_material_and_every_figure_has_a_name() {
        for locale in ["en-US", "ko-KR"] {
            let catalog = crate::shell::load_catalog(locale);
            let materials = LIBRARY.iter().map(|m| m.name_key());
            let shelves = Category::ALL.iter().map(|c| c.name_key().to_string());
            let figures = kreate_scene::engineering::Property::ALL;
            let figures = figures
                .iter()
                .map(|p| format!("materials-figure-{}", p.tag()));
            for key in materials.chain(shelves).chain(figures) {
                assert!(catalog.has(&key), "{locale}: {key}");
            }
        }
    }

    #[test]
    fn a_figure_is_written_with_the_digits_it_means() {
        let told = [7850.0, 210.0, 68.9, 12.0, 0.33, 0.3, 1.0].map(plain);
        assert_eq!(told, ["7850", "210", "68.9", "12", "0.33", "0.3", "1"]);
    }
}
