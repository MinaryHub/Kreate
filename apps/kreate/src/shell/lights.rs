//! The Lights window: every lamp of the scene in one list, with what lights
//! it from all round, and what can be done to them without looking for them.
//!
//! A lamp is switched off and on, seen alone, made brighter in lumens, put
//! where a click in the view wants its reflection. The chosen one has below
//! the list what only a lamp has: which it is on the shelf, how warm it is,
//! whom it lights, the picture in its beam and its channel of the mixer. The
//! same rows are in the Properties, which show one lamp and not all.

use egui::{vec2, Color32, Rect, Sense, Ui};
use kreate_i18n::Catalog;
use kreate_ops::ops::{lighting, object};
use kreate_ops::{OperatorRegistry, PropertyMap};
use kreate_reflect::{OpParams, PropertyKind, PropertyValue as V};
use kreate_scene::document::ObjectData;
use kreate_scene::fixtures::{Family, Fixture, Power, FIXTURES};
use kreate_scene::light::Reach;
use kreate_scene::{Background, Document, Light, LightKind, ObjectId};
use kreate_ui::theme::Theme;
use kreate_ui::Command;

use super::materials::choices;
use super::{object_key, send_edit, ShellState};
use crate::lamps::Solo;

/// What a click in the view has the chosen lamp do there. In the order of
/// `light.aim`'s modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Show there as a reflection.
    Reflection,
    /// Light it square on.
    Light,
    /// Light its edge from behind.
    Rim,
    /// Throw its shadow somewhere: a click on it, and one where that falls.
    Shadow,
}

impl Aim {
    pub const ALL: [Self; 4] = [Self::Reflection, Self::Light, Self::Rim, Self::Shadow];

    fn key(self) -> &'static str {
        match self {
            Self::Reflection => "lights-aim-reflection",
            Self::Light => "lights-aim-light",
            Self::Rim => "lights-aim-rim",
            Self::Shadow => "lights-aim-shadow",
        }
    }
}

#[derive(Default)]
pub struct LightsWindow {
    pub open: bool,
    /// The lamps that are seen alone.
    pub solo: Solo,
    pub aiming: Option<Aim>,
    /// The row that is not a lamp is chosen: what is round the scene.
    world: bool,
    /// The objects somebody is about to name, all but which or only which a
    /// lamp is for: of which lamp, whether of its shadows, and whether only.
    linking: Option<(ObjectId, bool, bool)>,
    search: String,
    /// The channel's name that is being typed, and for whom.
    grouping: Option<(ObjectId, String)>,
}

impl LightsWindow {
    /// Another document is opened: what was said of the old one's lamps goes.
    pub fn forget_document(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }
}

/// A lamp as the list has it.
struct Row {
    id: ObjectId,
    uid: String,
    name: String,
    shown: bool,
    color: Color32,
    /// How bright, and in what.
    amount: f64,
    unit: &'static str,
    kind: LightKind,
    group: String,
}

/// The colour a light is, as bright as a screen has it.
fn color_of(light: &Light) -> Color32 {
    let c = light.tint();
    let most = c.r.max(c.g).max(c.b).max(1e-6);
    let [r, g, b] = [c.r, c.g, c.b].map(|v| {
        let v = kreate_math::linear_to_srgb((v / most).clamp(0.0, 1.0));
        (v * 255.0).round() as u8
    });
    Color32::from_rgb(r, g, b)
}

fn rows(doc: &Document) -> Vec<Row> {
    let mut rows: Vec<Row> = (doc.objects())
        .filter_map(|(id, o)| {
            let ObjectData::Light(light) = o.data else {
                return None;
            };
            let light = doc.light(light)?;
            let (amount, unit) = match light.lumens() {
                Some(lumens) => (lumens, " lm"),
                None => (light.effective_intensity(), " lx"),
            };
            Some(Row {
                id,
                uid: o.uid.raw().to_string(),
                name: o.name.clone(),
                shown: o.visible,
                color: color_of(light),
                amount,
                unit,
                kind: light.kind,
                group: light.group.trim().to_string(),
            })
        })
        .collect();
    // The groups together, and in each by name.
    rows.sort_by_cached_key(|r| (r.group.to_lowercase(), r.name.to_lowercase()));
    rows
}

fn text(key: &'static str, value: impl Into<String>) -> PropertyMap {
    let mut p = PropertyMap::new();
    p.set(key, V::Text(value.into()));
    p
}

fn choice(key: &'static str, value: usize) -> PropertyMap {
    let mut p = PropertyMap::new();
    p.set(key, V::Enum(value as u32));
    p
}

fn dragging(ui: &Ui) -> bool {
    ui.input(|i| i.pointer.any_down())
}

/// What an operator's parameter can be, by the names a panel gives them.
fn names_of<P: OpParams>(catalog: &Catalog, op: &str, field: &str) -> Vec<String> {
    let desc = P::schema().iter().find(|d| d.name == field);
    let Some(PropertyKind::Enum { variants }) = desc.map(|d| &d.kind) else {
        return Vec::new();
    };
    (variants.iter())
        .map(|v| kreate_ui::property_editor::variant_name(catalog, op, field, v))
        .collect()
}

/// The setups, in the order of the operator's `kind`.
pub(super) fn setups(catalog: &Catalog) -> Vec<String> {
    names_of::<lighting::SetupParams>(catalog, "light.setup", "kind")
}

/// The shelf: each family with its lamps, by their ids and their names.
pub(super) fn shelf(catalog: &Catalog) -> Vec<(String, Vec<(&'static str, String)>)> {
    let lamps = |family: Family| {
        (FIXTURES.iter().filter(|f| f.family == family))
            .map(|f| (f.id, catalog.get(&fixture_key(f.id))))
            .collect()
    };
    (Family::ALL.iter())
        .map(|family| (catalog.get(&family_key(*family)), lamps(*family)))
        .collect()
}

/// The window.
pub(super) fn draw(
    ctx: &egui::Context,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    view: Rect,
) {
    if !state.lights.open {
        // Nobody is left in the dark by a window that is shut.
        state.lights.aiming = None;
        state.lights.solo = Solo::default();
        return;
    }
    let mut open = true;
    let screen = ctx.content_rect();
    let size = vec2(348.0, (screen.height() - 160.0).clamp(300.0, 720.0));
    let place = match view.is_positive() {
        true => egui::pos2(view.min.x + 60.0, view.min.y + 52.0),
        false => screen.min + vec2(40.0, 60.0),
    };
    let shown = egui::Window::new(state.catalog.get("lights-window"))
        .id(egui::Id::new("lights-window"))
        .default_pos(place.max(screen.min))
        .default_size(size)
        .min_size(vec2(290.0, 260.0))
        .collapsible(false)
        .resizable(true)
        .constrain_to(screen)
        .open(&mut open)
        .show(ctx, |ui| draw_contents(ui, state, doc, registry));
    if let Some(shown) = shown {
        state.viewport_blockers.push(shown.response.rect);
    }
    state.lights.open = open;
}

/// How tall a lamp's line of the list is.
const ROW: f32 = 35.0;

fn draw_contents(ui: &mut Ui, state: &mut ShellState, doc: &Document, registry: &OperatorRegistry) {
    let theme = kreate_ui::theme::from_ui(ui);
    ui.horizontal(|ui| {
        ui.menu_button(state.catalog.get("lights-add"), |ui| {
            if let Some(id) = fixture_menu(ui, state) {
                state.queue.run("light.add_fixture", text("fixture", id));
                state.lights.world = false;
                ui.close();
            }
        });
        let setups = ui.menu_button(state.catalog.get("lights-setups"), |ui| {
            for (kind, name) in setups(&state.catalog).into_iter().enumerate() {
                if ui.button(name).clicked() {
                    state.queue.run("light.setup", choice("kind", kind));
                    state.lights.world = false;
                    ui.close();
                }
            }
            ui.separator();
            let room = ui.button(state.catalog.get("op-light-fill-room"));
            if room
                .on_hover_text(state.catalog.get("op-light-fill-room-desc"))
                .clicked()
            {
                state.queue.run("light.fill_room", PropertyMap::new());
                ui.close();
            }
        });
        setups
            .response
            .on_hover_text(state.catalog.get("lights-setups-hint"));
    });

    let all = rows(doc);
    let active = doc.selection.active.filter(|_| !state.lights.world);
    let chosen = active.and_then(|id| all.iter().find(|r| r.id == id));
    ui.add_enabled_ui(chosen.is_some(), |ui| draw_aim(ui, state, &theme));
    ui.add_space(4.0);

    // What the list leaves, and never less than half.
    let groups = all.windows(2).filter(|w| w[0].group != w[1].group).count();
    let list = (all.len() + 1) as f32 * ROW + (groups + 1) as f32 * 20.0;
    let whole = ui.available_height();
    let most = (whole - list).max(whole * 0.5);
    egui::Panel::bottom("lights-chosen")
        .resizable(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("lights-chosen-scroll")
                .max_height(most)
                // As tall as what is in it, up to that: a panel as tall as its
                // contents gives them only the height it had.
                .min_scrolled_height(most)
                .auto_shrink([false, true])
                .show(ui, |ui| match chosen {
                    _ if state.lights.world => {
                        draw_sky(ui, state, doc, registry, true);
                        draw_fog(ui, state, doc, registry);
                    }
                    Some(row) => {
                        // i18n-exempt: the user's own name for it
                        ui.strong(&row.name);
                        draw_lamp(ui, state, doc, registry, row.id, true);
                    }
                    None => {
                        let words = state.catalog.get("lights-choose");
                        let words = egui::RichText::new(words).color(theme.text_dim);
                        ui.add(egui::Label::new(words).wrap());
                    }
                });
        });
    egui::ScrollArea::vertical()
        .id_salt("lights-rows")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_world_row(ui, state, doc, &theme);
            let mut group = "";
            for row in &all {
                if row.group != group {
                    group = &row.group;
                    // i18n-exempt: the user's own name for it
                    ui.label(egui::RichText::new(group).small().color(theme.text_faint));
                }
                draw_row(ui, state, row, active == Some(row.id), &theme);
            }
            if all.is_empty() {
                let words = state.catalog.get("lights-none");
                let words = egui::RichText::new(words).color(theme.text_dim);
                ui.add(egui::Label::new(words).wrap());
            }
        });
}

/// The shelf as a menu: the one that was clicked.
fn fixture_menu(ui: &mut Ui, state: &ShellState) -> Option<&'static str> {
    let mut picked = None;
    for family in Family::ALL {
        ui.menu_button(state.catalog.get(&family_key(family)), |ui| {
            for f in FIXTURES.iter().filter(|f| f.family == family) {
                let name = state.catalog.get(&fixture_key(f.id));
                if ui.button(name).on_hover_text(about(f)).clicked() {
                    picked = Some(f.id);
                    ui.close();
                }
            }
        });
    }
    picked
}

fn family_key(family: Family) -> String {
    format!("fixture-family-{}", family.name().to_lowercase())
}

fn fixture_key(id: &str) -> String {
    format!("fixture-{}", id.replace('_', "-"))
}

/// What is on a lamp's box.
fn about(f: &Fixture) -> String {
    let power = match f.power {
        Power::Lumens(v) => format!("{v:.0} lm"),
        Power::Nits(v) => format!("{v:.0} cd/m²"),
        Power::Lux(v) => format!("{v} lx"),
    };
    format!("{power}, {:.0} K", f.kelvin)
}

fn draw_aim(ui: &mut Ui, state: &mut ShellState, theme: &Theme) {
    ui.horizontal(|ui| {
        ui.label(state.catalog.get("lights-aim"))
            .on_hover_text(state.catalog.get("lights-aim-hint"));
        let of = Aim::ALL.map(|a| {
            let hint = state.catalog.get(&format!("{}-hint", a.key()));
            (state.catalog.get(a.key()), hint)
        });
        let on = Aim::ALL
            .iter()
            .position(|a| state.lights.aiming == Some(*a));
        if let Some(i) = choices(ui, theme, &of, on.unwrap_or(usize::MAX)) {
            state.lights.aiming = Some(Aim::ALL[i]);
        }
        if on.is_some()
            && ui
                .small_button(super::CLEAR_GLYPH)
                .on_hover_text(state.catalog.get("lights-aim-stop"))
                .clicked()
        {
            state.lights.aiming = None;
        }
    });
}

/// A row's frame: lit when it is the chosen one.
fn framed(ui: &mut Ui, on: bool, theme: &Theme, body: impl FnOnce(&mut Ui)) {
    let fill = match on {
        true => theme.accent_wash,
        false => Color32::TRANSPARENT,
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| ui.horizontal(body));
}

/// The button that shows one light alone: when it was clicked, whether along
/// with those that already are, which Shift or Ctrl does.
fn solo_button(ui: &mut Ui, state: &ShellState, on: bool, theme: &Theme) -> Option<bool> {
    // i18n-exempt: a mixing desk's letter
    let words = egui::RichText::new("S").strong();
    let (words, fill) = match on {
        true => (words.color(theme.base), theme.accent),
        false => (words.color(theme.text_dim), theme.raised),
    };
    let button = egui::Button::new(words)
        .fill(fill)
        .corner_radius(4)
        .min_size(vec2(20.0, 18.0));
    let clicked = ui
        .add(button)
        .on_hover_text(state.catalog.get("lights-solo"))
        .clicked();
    let along = ui.input(|i| i.modifiers.shift || i.modifiers.command);
    clicked.then_some(along)
}

fn draw_row(ui: &mut Ui, state: &mut ShellState, row: &Row, on: bool, theme: &Theme) {
    framed(ui, on, theme, |ui| {
        let (eye, response) = ui.allocate_exact_size(egui::Vec2::splat(18.0), Sense::click());
        kreate_ui::outliner::eye_icon(ui, eye, row.shown, response.hovered());
        let response = response.on_hover_text(state.catalog.get("lights-switch"));
        if response.clicked() {
            state.queue.push(Command::SetVisible {
                object: object_key(row.id),
                visible: !row.shown,
            });
        }
        let alone = state.lights.solo.lamps.contains(&row.id);
        if let Some(along) = solo_button(ui, state, alone, theme) {
            state.lights.solo.turn(row.id, along);
        }
        let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::hover());
        let dimmed = if row.shown { 1.0 } else { 0.35 };
        paint_lamp(ui, dot, row.kind, row.color.gamma_multiply(dimmed), theme);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut amount = row.amount;
            let field = egui::DragValue::new(&mut amount)
                .speed((row.amount * 0.006).max(0.05))
                .range(0.0..=1e8)
                .max_decimals(digits(row.amount))
                .suffix(row.unit);
            let field = ui.add_sized(vec2(84.0, 18.0), field);
            if field.changed() {
                let mut p = text("lights", row.uid.clone());
                p.set("lumens", V::Float(amount));
                let dragging = dragging(ui);
                send_edit(state, "light.set_power", p, dragging);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let color = match row.shown {
                    true => theme.text,
                    false => theme.text_faint,
                };
                // i18n-exempt: the user's own name for it
                let name = egui::RichText::new(&row.name).color(color);
                let name = egui::Label::new(name)
                    .truncate()
                    .selectable(false)
                    .sense(Sense::click());
                if ui.add(name).clicked() {
                    let key = object_key(row.id);
                    state.queue.push(Command::SetSelection {
                        objects: vec![key],
                        active: Some(key),
                    });
                    state.lights.world = false;
                }
            });
        });
    });
}

/// The decimals worth having of an amount of light.
fn digits(amount: f64) -> usize {
    match amount {
        a if a < 1.0 => 3,
        a if a < 100.0 => 1,
        _ => 0,
    }
}

/// A small picture of the kind of lamp it is, in its colour.
fn paint_lamp(ui: &Ui, rect: Rect, kind: LightKind, color: Color32, theme: &Theme) {
    let p = ui.painter();
    let c = rect.center();
    let edge = egui::Stroke::new(1.0, theme.border_strong);
    match kind {
        LightKind::Point { .. } => {
            p.circle(c, 5.0, color, edge);
        }
        LightKind::Sun { .. } => {
            p.circle(c, 3.6, color, edge);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let way = vec2(a.cos(), a.sin());
                p.line_segment(
                    [c + way * 5.2, c + way * 7.4],
                    egui::Stroke::new(1.3, color),
                );
            }
        }
        LightKind::Spot { .. } => {
            let points = vec![
                c + vec2(-1.8, -5.5),
                c + vec2(1.8, -5.5),
                c + vec2(6.0, 5.5),
                c + vec2(-6.0, 5.5),
            ];
            p.add(egui::Shape::convex_polygon(points, color, edge));
        }
        LightKind::Area { .. } => {
            let face = Rect::from_center_size(c, vec2(12.0, 9.0));
            p.rect(face, 1.5, color, edge, egui::StrokeKind::Inside);
        }
    }
}

fn draw_world_row(ui: &mut Ui, state: &mut ShellState, doc: &Document, theme: &Theme) {
    let world = doc.active_world().and_then(|id| doc.world(id));
    let on = state.lights.world;
    framed(ui, on, theme, |ui| {
        // Where a lamp has its eye.
        ui.allocate_exact_size(egui::Vec2::splat(18.0), Sense::hover());
        let alone = state.lights.solo.world;
        if let Some(along) = solo_button(ui, state, alone, theme) {
            state.lights.solo.turn_world(along);
        }
        let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::hover());
        let sky = match world.map(|w| &w.background) {
            Some(Background::Flat(c)) => {
                let s = c.as_swatch();
                let [r, g, b] = [s.r, s.g, s.b].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
                Color32::from_rgb(r, g, b)
            }
            _ => Color32::from_rgb(0x6F, 0xA8, 0xDC),
        };
        let edge = egui::Stroke::new(1.0, theme.border_strong);
        ui.painter().circle(dot.center(), 6.0, sky, edge);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let now = world.map_or(0.0, |w| w.strength);
            let mut strength = now;
            let field = egui::DragValue::new(&mut strength)
                .speed((now * 0.01).max(0.005))
                .range(0.0..=1e6)
                .max_decimals(digits(now).max(1))
                .prefix("× ");
            if ui.add_sized(vec2(84.0, 18.0), field).changed() {
                let mut p = match world {
                    Some(world) => object::world_params(world).to_map(),
                    None => PropertyMap::new(),
                };
                p.set("strength", V::Float(strength));
                let dragging = dragging(ui);
                send_edit(state, "world.set_properties", p, dragging);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let name = egui::Label::new(state.catalog.get("lights-world"))
                    .truncate()
                    .selectable(false)
                    .sense(Sense::click());
                if ui.add(name).clicked() {
                    state.lights.world = true;
                    state.lights.aiming = None;
                }
            });
        });
    });
}

/// What only a lamp has, for the one that is active. `whole` with its numbers
/// too, where they are not already beside it.
pub(super) fn draw_lamp(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    id: ObjectId,
    whole: bool,
) {
    let Some(object) = doc.object(id) else {
        return;
    };
    let ObjectData::Light(light) = object.data else {
        return;
    };
    let Some(light) = doc.light(light) else {
        return;
    };
    ui.push_id(("lamp", id), |ui| {
        draw_shelf(ui, state, light);
        draw_warmth(ui, state, light);
        if whole {
            draw_numbers(ui, state, registry, light);
        }
        let title = state.catalog.get("lights-section-links");
        let links = &object.light_links;
        kreate_ui::panel::section(ui, &title, !links.is_all(), |ui| {
            draw_reach(ui, state, doc, id, false, &links.lit);
            draw_reach(ui, state, doc, id, true, &links.shadowed);
        });
        if lighting::takes_picture(light) {
            let title = state.catalog.get("lights-section-picture");
            kreate_ui::panel::section(ui, &title, light.picture.is_some(), |ui| {
                draw_picture(ui, state, doc, light);
            });
        }
        let title = state.catalog.get("lights-section-mixer");
        kreate_ui::panel::section(ui, &title, !light.group.is_empty(), |ui| {
            draw_group(ui, state, doc, id, light);
        });
    });
}

/// How much light it gives, and another lamp off the shelf in its place.
fn draw_shelf(ui: &mut Ui, state: &mut ShellState, light: &Light) {
    ui.horizontal(|ui| {
        ui.menu_button(state.catalog.get("lights-change"), |ui| {
            if let Some(id) = fixture_menu(ui, state) {
                state.queue.run("light.use_fixture", text("fixture", id));
                ui.close();
            }
        });
        if let Some(lumens) = light.lumens() {
            let mut now = lumens;
            let field = egui::DragValue::new(&mut now)
                .speed((lumens * 0.006).max(0.05))
                .range(0.0..=1e8)
                .max_decimals(digits(lumens))
                .suffix(" lm");
            let field = ui
                .add(field)
                .on_hover_text(state.catalog.get("op-light-set-power-desc"));
            if field.changed() {
                let mut p = PropertyMap::new();
                p.set("lumens", V::Float(now));
                let dragging = dragging(ui);
                send_edit(state, "light.set_power", p, dragging);
            }
        }
    });
}

/// The ends of the strip: a candle, and a sky away from the sun.
const WARMEST: f64 = 1_500.0;
const COLDEST: f64 = 12_000.0;

/// Where a temperature is on the strip: even steps of one over the kelvin are
/// what look evenly apart.
fn along(kelvin: f64) -> f64 {
    (1.0 / WARMEST - 1.0 / kelvin.clamp(WARMEST, COLDEST)) / (1.0 / WARMEST - 1.0 / COLDEST)
}

/// The temperature at a place of it.
fn kelvin_at(t: f64) -> f64 {
    1.0 / (1.0 / WARMEST - t.clamp(0.0, 1.0) * (1.0 / WARMEST - 1.0 / COLDEST))
}

/// The colour of its light by its temperature: a strip from a candle to a blue
/// sky, to be clicked on.
fn draw_warmth(ui: &mut Ui, state: &mut ShellState, light: &Light) {
    const STEPS: u32 = 24;
    let theme = kreate_ui::theme::from_ui(ui);
    let mut wanted = None;
    ui.horizontal(|ui| {
        let size = vec2((ui.available_width() - 74.0).max(80.0), 16.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let mut mesh = egui::Mesh::default();
        for i in 0..=STEPS {
            let t = i as f32 / STEPS as f32;
            let color = color_of(&Light {
                temperature: Some(kelvin_at(f64::from(t))),
                ..Light::new("")
            });
            let x = egui::lerp(rect.x_range(), t);
            mesh.colored_vertex(egui::pos2(x, rect.min.y), color);
            mesh.colored_vertex(egui::pos2(x, rect.max.y), color);
            if i > 0 {
                let at = i * 2;
                mesh.add_triangle(at - 2, at - 1, at);
                mesh.add_triangle(at - 1, at, at + 1);
            }
        }
        ui.painter().add(mesh);
        let edge = egui::Stroke::new(1.0, theme.control_edge);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(rect, 2.0, edge, inside);
        if let Some(kelvin) = light.temperature {
            let x = egui::lerp(rect.x_range(), along(kelvin) as f32);
            let mark = Rect::from_center_size(egui::pos2(x, rect.center().y), vec2(4.0, 20.0));
            let edge = egui::Stroke::new(1.0, Color32::BLACK);
            ui.painter().rect(mark, 1.0, Color32::WHITE, edge, inside);
        }
        if response.clicked() || response.dragged() {
            if let Some(at) = response.interact_pointer_pos() {
                let t = f64::from((at.x - rect.min.x) / rect.width());
                wanted = Some((kelvin_at(t) / 50.0).round() * 50.0);
            }
        }
        response.on_hover_text(state.catalog.get("lights-warmth-hint"));
        let mut kelvin = light.temperature.unwrap_or(0.0);
        let field = egui::DragValue::new(&mut kelvin)
            .speed(20.0)
            .range(0.0..=20_000.0)
            .max_decimals(0)
            .custom_formatter(|k, _| match k > 0.0 {
                true => format!("{k:.0} K"),
                false => "—".into(),
            });
        if ui.add_sized(vec2(64.0, 18.0), field).changed() {
            wanted = Some(kelvin);
        }
    });
    if let Some(kelvin) = wanted {
        let mut p = object::light_params(light).to_map();
        p.set("temperature", V::Float(kelvin));
        let dragging = dragging(ui);
        send_edit(state, "light.set_properties", p, dragging);
    }
}

/// The numbers of its kind: the Properties have the rest.
fn draw_numbers(ui: &mut Ui, state: &mut ShellState, registry: &OperatorRegistry, light: &Light) {
    const THESE: [&str; 11] = [
        "kind",
        "color",
        "exposure",
        "radius",
        "angular_diameter",
        "cone_angle",
        "blend",
        "shape",
        "width",
        "height",
        "spread",
    ];
    let Some(info) = registry.get("light.set_properties") else {
        return;
    };
    let mut params = object::light_params(light).to_map();
    let kind = match params.get("kind") {
        Some(V::Enum(k)) => *k,
        _ => 0,
    };
    let changed = kreate_ui::property_editor::property_editor_where(
        ui,
        &state.catalog,
        info.id,
        info.schema,
        &mut params,
        |name| object::light_param_applies(kind, name) && THESE.contains(&name),
    );
    if changed {
        let dragging = dragging(ui);
        send_edit(state, info.id, params, dragging);
    }
}

/// The names of the objects a reach is about, for as long as there is room.
fn named(doc: &Document, reach: &Reach) -> String {
    let names: Vec<&str> = (reach.objects.iter())
        .filter_map(|uid| doc.object(doc.object_by_uid(*uid)?))
        .map(|o| o.name.as_str())
        .collect();
    match names.as_slice() {
        [] => "—".into(),
        [a] => (*a).to_string(),
        [a, b] => format!("{a}, {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} +{}", rest.len()),
    }
}

/// Whom its light gets to, or whose shadows are in it, and the list to choose
/// them from.
fn draw_reach(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    lamp: ObjectId,
    shadows: bool,
    reach: &Reach,
) {
    let Some(uid) = doc.object_uid(lamp) else {
        return;
    };
    // Said which way already, and not whom yet.
    let pending = match state.lights.linking {
        Some((of, s, only)) if of == lamp && s == shadows && reach.is_all() => Some(only),
        _ => None,
    };
    let chosen = (!reach.is_all()).then_some(reach.only).or(pending);
    let now = match chosen {
        None => state.catalog.get("lights-reach-all"),
        Some(only) => {
            let key = match only {
                true => "lights-reach-only",
                false => "lights-reach-all-but",
            };
            let names = named(doc, reach);
            state.catalog.get_args(key, &[("names", &names)])
        }
    };
    let label = state.catalog.get(match shadows {
        true => "lights-shadows-from",
        false => "lights-lights",
    });
    // The operator's `reach`: only, all_but, all, add, remove.
    let send = |state: &mut ShellState, how: u32, objects: String| {
        let mut p = text("lights", uid.raw().to_string());
        p.set("objects", V::Text(objects));
        p.set("what", V::Enum(u32::from(shadows)));
        p.set("reach", V::Enum(how));
        state.queue.run("light.link", p);
    };
    ui.horizontal(|ui| {
        ui.label(label);
        let stays = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(now)
            .config(stays)
            .ui(ui, |ui| {
                ui.set_min_width(220.0);
                let all = state.catalog.get("lights-reach-all");
                if ui.radio(chosen.is_none(), all).clicked() {
                    state.lights.linking = None;
                    if !reach.is_all() {
                        send(state, 2, String::new());
                    }
                }
                for (way, key) in [
                    (true, "lights-reach-only-these"),
                    (false, "lights-reach-all-but-these"),
                ] {
                    let on = chosen == Some(way);
                    if ui.radio(on, state.catalog.get(key)).clicked() && !on {
                        state.lights.linking = Some((lamp, shadows, way));
                        if !reach.is_all() {
                            let uids: Vec<String> = (reach.objects.iter())
                                .map(|u| u.raw().to_string())
                                .collect();
                            send(state, u32::from(!way), uids.join(","));
                        }
                    }
                }
                let Some(only) = chosen else {
                    return;
                };
                ui.separator();
                if let Some((who, there)) = draw_objects(ui, state, doc, reach) {
                    let last = reach.objects.len() == 1;
                    match (reach.is_all(), there) {
                        (true, _) => send(state, u32::from(!only), who),
                        // With nobody left it is for all again, until one is
                        // ticked: a lamp for nobody is one that is broken.
                        (false, false) if last => {
                            state.lights.linking = Some((lamp, shadows, only));
                            send(state, 2, String::new());
                        }
                        (false, there) => send(state, if there { 3 } else { 4 }, who),
                    }
                }
            });
    });
}

/// The scene's objects with a tick at those `reach` is about: the one whose
/// tick was changed, and to what.
fn draw_objects(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    reach: &Reach,
) -> Option<(String, bool)> {
    /// More than anybody looks through; the search finds the rest.
    const MOST: usize = 300;
    let field = egui::TextEdit::singleline(&mut state.lights.search)
        .hint_text(state.catalog.get("lights-search"))
        .desired_width(f32::INFINITY);
    ui.add(field);
    let wanted = state.lights.search.trim().to_lowercase();
    let mut all: Vec<_> = (doc.objects())
        .filter(|(_, o)| !matches!(o.data, ObjectData::Light(_) | ObjectData::Camera(_)))
        .filter(|(_, o)| wanted.is_empty() || o.name.to_lowercase().contains(&wanted))
        .map(|(_, o)| (o.uid, &o.name))
        .collect();
    all.sort_by_cached_key(|(uid, name)| (!reach.objects.contains(uid), name.to_lowercase()));
    let mut changed = None;
    egui::ScrollArea::vertical()
        .id_salt("lights-objects")
        .max_height(240.0)
        .show(ui, |ui| {
            for (uid, name) in all.into_iter().take(MOST) {
                let mut on = reach.objects.contains(&uid);
                // i18n-exempt: the user's own name for it
                if ui.checkbox(&mut on, name).changed() {
                    changed = Some((uid.raw().to_string(), on));
                }
            }
        });
    changed
}

/// What a spot throws or a panel shows.
fn draw_picture(ui: &mut Ui, state: &mut ShellState, doc: &Document, light: &Light) {
    ui.horizontal(|ui| {
        ui.menu_button(state.catalog.get("lights-pattern"), |ui| {
            let op = "light.set_pattern";
            let names = names_of::<lighting::SetPatternParams>(&state.catalog, op, "pattern");
            for (i, name) in names.into_iter().enumerate() {
                if ui.button(name).clicked() {
                    state.queue.run(op, choice("pattern", i));
                    ui.close();
                }
            }
        });
        ui.menu_button(state.catalog.get("lights-picture"), |ui| {
            if ui
                .button(state.catalog.get("lights-picture-file"))
                .clicked()
            {
                state.queue.push(Command::PickLightPicture);
                ui.close();
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for (_, image) in doc.images() {
                        // i18n-exempt: the user's own name for it
                        if ui.button(&image.name).clicked() {
                            let uid = image.uid.raw().to_string();
                            state.queue.run("light.set_picture", text("uid", uid));
                            ui.close();
                        }
                    }
                });
        });
    });
    if let Some(image) = light.picture.and_then(|id| doc.image(id)) {
        ui.horizontal(|ui| {
            // i18n-exempt: the user's own name for it
            ui.label(&image.name);
            if ui
                .small_button(super::CLEAR_GLYPH)
                .on_hover_text(state.catalog.get("lights-picture-clear"))
                .clicked()
            {
                state.queue.run("light.set_picture", text("uid", ""));
            }
        });
        return;
    }
    let words = state.catalog.get(match light.kind {
        LightKind::Area { .. } => "lights-picture-none-area",
        _ => "lights-picture-none-spot",
    });
    ui.add(egui::Label::new(egui::RichText::new(words).weak()).wrap());
}

/// Which of the mixer's channels it goes to: its own, or one it shares.
fn draw_group(ui: &mut Ui, state: &mut ShellState, doc: &Document, id: ObjectId, light: &Light) {
    let mut groups: Vec<&str> = (doc.lights())
        .map(|(_, l)| l.group.trim())
        .filter(|g| !g.is_empty())
        .collect();
    groups.sort_unstable();
    groups.dedup();
    let own = state.catalog.get("lights-group-own");
    let now = light.group.trim();
    let mut wanted = None;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("lights-group")
            .selected_text(if now.is_empty() { own.as_str() } else { now })
            .show_ui(ui, |ui| {
                if ui.selectable_label(now.is_empty(), &own).clicked() {
                    wanted = Some(String::new());
                }
                for g in &groups {
                    // i18n-exempt: the user's own name for it
                    if ui.selectable_label(now == *g, *g).clicked() {
                        wanted = Some((*g).to_string());
                    }
                }
            });
        let mut typed = match &state.lights.grouping {
            Some((of, typed)) if *of == id => typed.clone(),
            _ => String::new(),
        };
        let field = egui::TextEdit::singleline(&mut typed)
            .hint_text(state.catalog.get("lights-group-new"))
            .desired_width(f32::INFINITY);
        let field = ui.add(field);
        if field.changed() {
            state.lights.grouping = Some((id, typed.clone()));
        }
        if field.lost_focus() {
            state.lights.grouping = None;
            let kept = !ui.input(|i| i.key_pressed(egui::Key::Escape));
            let typed = kreate_i18n::normalize(typed.trim());
            if kept && !typed.is_empty() {
                wanted = Some(typed);
            }
        }
    });
    if let Some(group) = wanted.filter(|g| g != now) {
        state.queue.run("light.set_group", text("group", group));
    }
    let words = egui::RichText::new(state.catalog.get("lights-mixer-note"));
    ui.add(egui::Label::new(words.small().weak()).wrap());
}

/// The heights of the sun somebody wants without thinking in degrees.
const HOURS: [(&str, f64); 5] = [
    ("sky-morning", 18.0),
    ("sky-noon", 60.0),
    ("sky-golden", 5.0),
    ("sky-sunset", 0.5),
    ("sky-dusk", -5.0),
];

/// A sky worked out from the air: its numbers, or how to have one. `open`
/// where it is what somebody came for.
pub(super) fn draw_sky(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
    open: bool,
) {
    let Some(info) = registry.get("world.set_sky") else {
        return;
    };
    let world = doc.active_world().and_then(|id| doc.world(id));
    let there = world.and_then(lighting::sky_params_of);
    let title = state.catalog.get("lights-section-sky");
    kreate_ui::panel::section(ui, &title, open || there.is_some(), |ui| {
        let mut params = there.clone().unwrap_or_default();
        let mut wanted = None;
        ui.horizontal_wrapped(|ui| {
            for (key, degrees) in HOURS {
                let up = f64::to_radians(degrees);
                let on = (there.as_ref()).is_some_and(|p| (p.elevation - up).abs() < 1e-4);
                if ui.selectable_label(on, state.catalog.get(key)).clicked() && !on {
                    params.elevation = up;
                    wanted = Some((params.to_map(), false));
                }
            }
        });
        if there.is_some() {
            let mut map = params.to_map();
            let changed = kreate_ui::property_editor::property_editor(
                ui,
                &state.catalog,
                info.id,
                info.schema,
                &mut map,
            );
            if changed {
                wanted = Some((map, dragging(ui)));
            }
        } else {
            let words = egui::RichText::new(state.catalog.get("lights-sky-none")).weak();
            ui.add(egui::Label::new(words).wrap());
        }
        if let Some((map, dragging)) = wanted {
            send_edit(state, info.id, map, dragging);
        }
    });
}

/// What hangs in the air.
pub(super) fn draw_fog(
    ui: &mut Ui,
    state: &mut ShellState,
    doc: &Document,
    registry: &OperatorRegistry,
) {
    let Some(info) = registry.get("world.set_fog") else {
        return;
    };
    let world = doc.active_world().and_then(|id| doc.world(id));
    let there = world.and_then(lighting::fog_params_of);
    let title = state.catalog.get("lights-section-fog");
    kreate_ui::panel::section(ui, &title, there.is_some(), |ui| {
        let mut on = there.is_some();
        if ui
            .checkbox(&mut on, state.catalog.get("lights-fog-on"))
            .changed()
        {
            let p = lighting::SetFogParams {
                on,
                ..there.clone().unwrap_or_default()
            };
            state.queue.run(info.id, p.to_map());
        }
        let Some(params) = &there else {
            return;
        };
        let mut map = params.to_map();
        let changed = kreate_ui::property_editor::property_editor_where(
            ui,
            &state.catalog,
            info.id,
            info.schema,
            &mut map,
            |name| name != "on",
        );
        if changed {
            let dragging = dragging(ui);
            send_edit(state, info.id, map, dragging);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_goes_from_warm_to_cold_and_back() {
        assert!(along(WARMEST) < 1e-9 && along(COLDEST) > 1.0 - 1e-9);
        for kelvin in [1900.0, 2700.0, 4000.0, 6500.0, 9000.0] {
            assert!((kelvin_at(along(kelvin)) - kelvin).abs() < 1e-6);
        }
    }

    #[test]
    fn everything_on_the_shelf_has_a_name() {
        for locale in ["en-US", "ko-KR"] {
            let catalog = crate::shell::load_catalog(locale);
            let missing = catalog.missing_in(locale);
            let aims =
                (Aim::ALL.iter()).flat_map(|a| [a.key().into(), format!("{}-hint", a.key())]);
            let keys = (FIXTURES.iter().map(|f| fixture_key(f.id)))
                .chain(Family::ALL.map(family_key))
                .chain(HOURS.map(|(key, _)| key.to_string()))
                .chain(aims);
            for key in keys {
                assert!(catalog.has(&key), "{key}");
                assert!(!missing.contains(&key), "{locale}: {key}");
            }
        }
    }
}
