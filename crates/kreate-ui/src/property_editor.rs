//! Widgets generated from an operator's reflected schema.
//!
//! This is the payoff of `#[derive(OpParams)]`. Nothing here knows what
//! `mesh.bevel` is: it reads a `&[PropertyDesc]`, draws the right widget for each
//! entry with the right range, step, unit and tooltip, and hands back an edited
//! `PropertyMap`. Adding an operator adds its panel.
//!
//! Two behaviours are worth stating because they are frequent complaints about
//! modelling tools:
//!
//! - **A drag stops at the soft limit; a typed value is only bound by the hard
//!   one.** A slider that cannot be exceeded is infuriating when the useful range
//!   turns out to be wider than the designer guessed.
//! - **Angles are edited in degrees and stored in radians.** Nobody types
//!   `0.2617993877`.

/// The longest text a property offers to edit in a box, in bytes.
const LONGEST_TYPED: usize = 4096;

use egui::Ui;
use kreate_i18n::{Catalog, TextKind};
use kreate_reflect::{PropertyDesc, PropertyKind, PropertyMap, PropertyValue, Unit};

/// How a value is shown and parsed, derived from its unit.
pub struct UnitDisplay {
    /// Multiplier from stored value to displayed value.
    pub to_display: f64,
    pub suffix: &'static str,
    /// Drag increment in *display* units.
    pub default_step: f64,
    pub decimals: usize,
}

impl UnitDisplay {
    pub fn of(unit: Unit) -> Self {
        match unit {
            Unit::None | Unit::Font | Unit::Measure => Self {
                to_display: 1.0,
                suffix: "",
                default_step: 0.01,
                decimals: 3,
            },
            // In the scene's unit: a part drawn in millimetres reads
            // `12.5 mm`, not `0.0125 m`.
            Unit::Length => {
                let unit = kreate_reflect::display_length_unit();
                Self {
                    to_display: 1.0 / unit.metres(),
                    suffix: match unit {
                        kreate_reflect::LengthUnit::Metres => " m",
                        kreate_reflect::LengthUnit::Centimetres => " cm",
                        kreate_reflect::LengthUnit::Millimetres => " mm",
                        kreate_reflect::LengthUnit::Inches => " in",
                        kreate_reflect::LengthUnit::Feet => " ft",
                    },
                    default_step: match unit {
                        kreate_reflect::LengthUnit::Metres => 0.01,
                        kreate_reflect::LengthUnit::Centimetres => 0.1,
                        kreate_reflect::LengthUnit::Millimetres => 1.0,
                        kreate_reflect::LengthUnit::Inches => 0.1,
                        kreate_reflect::LengthUnit::Feet => 0.05,
                    },
                    decimals: unit.decimals(),
                }
            }
            // Stored in radians, edited in degrees.
            Unit::Angle => Self {
                to_display: 180.0 / std::f64::consts::PI,
                suffix: "\u{00B0}",
                default_step: 1.0,
                decimals: 2,
            },
            Unit::Factor => Self {
                to_display: 100.0,
                suffix: " %",
                default_step: 1.0,
                decimals: 1,
            },
            Unit::Count => Self {
                to_display: 1.0,
                suffix: "",
                default_step: 1.0,
                decimals: 0,
            },
        }
    }

    pub fn from_display(&self, shown: f64) -> f64 {
        shown / self.to_display
    }
}

/// Labels for one parameter, translated where a translation exists.
pub fn labels(catalog: &Catalog, op_id: &str, desc: &PropertyDesc) -> (String, String) {
    let name = catalog.format(&desc.name_key(op_id), TextKind::Ui, &[]);
    // The key coming back means there is no translation; then the label
    // every parameter of this name shares, and failing that the field name
    // rather than `op-mesh-bevel-param-width-name` in the panel.
    let name = if name == desc.name_key(op_id) {
        let shared = desc.shared_name_key();
        if catalog.has(&shared) {
            catalog.format(&shared, TextKind::Ui, &[])
        } else {
            prettify(desc.name)
        }
    } else {
        name
    };

    let tip = catalog.format(&desc.desc_key(op_id), TextKind::Tooltip, &[]);
    // The doc comment on the field is the fallback tooltip, which is why
    // documentation and UI text cannot drift apart.
    let tip = if tip == desc.desc_key(op_id) {
        desc.doc.to_string()
    } else {
        tip
    };
    (name, tip)
}

/// `soft_max` -> `Soft Max`, for a field with no translation yet.
fn prettify(field: &str) -> String {
    field
        .split('_')
        .map(|word| {
            let mut c = word.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Draws every parameter in `schema`, editing `values` in place.
///
/// Returns `true` if anything changed, which the caller turns into an
/// `AdjustLast` command — the adjust-last-operation panel needs no more than
/// that, because re-running with edited parameters is the same path redo takes.
pub fn property_editor(
    ui: &mut Ui,
    catalog: &Catalog,
    op_id: &str,
    schema: &[PropertyDesc],
    values: &mut PropertyMap,
) -> bool {
    property_editor_where(ui, catalog, op_id, schema, values, |_| true)
}

/// The same, drawing only the parameters `keep` accepts.
///
/// **For a parameter block that covers several shapes of the same thing.** A
/// light's cone angle, angular diameter and source radius all ride in one
/// block, because changing the *kind* is one of the edits and splitting them
/// per kind would leave the panel switching operators mid-gesture. That is
/// right for the operator and wrong for the panel: a point light was offering
/// a cone angle that did nothing, which is a control that lies.
///
/// The predicate takes the parameter's name rather than the panel filtering
/// the schema itself, so that what a kind *has* stays written down once, next
/// to the operator that reads it.
pub fn property_editor_where(
    ui: &mut Ui,
    catalog: &Catalog,
    op_id: &str,
    schema: &[PropertyDesc],
    values: &mut PropertyMap,
    keep: impl Fn(&str) -> bool,
) -> bool {
    property_editor_keyed(ui, catalog, op_id, schema, values, keep, |_| None, "").0
}

/// Whether a value is animated, as the diamond beside it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMark {
    /// Not animated: a hollow diamond, to key it.
    None,
    /// Animated, with no key on this frame.
    Animated,
    /// Keyed on this frame.
    Keyed,
}

/// The same, with a keyframe diamond beside every parameter `mark` answers for.
///
/// Blender's decorator column: a hollow diamond keys the value where it
/// stands, a lit one says it is keyed on this frame and takes that key away.
/// Returns what changed and the name of the parameter whose diamond was
/// clicked, for the caller to key or unkey — this crate knows no documents.
#[allow(clippy::too_many_arguments)]
pub fn property_editor_keyed(
    ui: &mut Ui,
    catalog: &Catalog,
    op_id: &str,
    schema: &[PropertyDesc],
    values: &mut PropertyMap,
    keep: impl Fn(&str) -> bool,
    mark: impl Fn(&str) -> Option<KeyMark>,
    key_tip: &str,
) -> (bool, Option<&'static str>) {
    let out = property_editor_full(
        ui,
        catalog,
        op_id,
        schema,
        values,
        keep,
        mark,
        key_tip,
        |_| None,
        &FieldMenuText::default(),
    );
    (out.changed, out.keyed)
}

/// What a value's right-click menu can offer: the caller says, per field,
/// since only it knows what is animatable or driven.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldMenu {
    /// It can be keyed: Insert and Delete Keyframe.
    pub animatable: bool,
    /// It has a key on this frame, so Delete Keyframe does something.
    pub keyed_here: bool,
    /// Whether each component is driven, one per component; empty for a
    /// value drivers cannot reach.
    pub driven: Vec<bool>,
    /// Reset to Default is offered.
    pub resettable: bool,
}

/// What was chosen from a value's right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldAction {
    InsertKey,
    DeleteKey,
    AddDriver(u8),
    RemoveDriver(u8),
    Reset,
}

/// The menu's words, and each component's name (X, Y, Z…).
#[derive(Clone, Debug, Default)]
pub struct FieldMenuText {
    pub insert_key: String,
    pub delete_key: String,
    pub add_driver: String,
    pub remove_driver: String,
    pub reset: String,
    pub components: [String; 4],
}

/// What a panel drawn by [`property_editor_full`] asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EditorOutcome {
    pub changed: bool,
    /// A diamond was clicked on this field.
    pub keyed: Option<&'static str>,
    /// A right-click menu entry was chosen on this field.
    pub action: Option<(&'static str, FieldAction)>,
}

/// The purple Blender marks a driven value with.
pub const DRIVEN: egui::Color32 = egui::Color32::from_rgb(0xB5, 0x86, 0xF0);

/// The whole decorated editor: diamonds, and a right-click menu on each
/// field's name and diamond — Blender's, where keying, driving and resetting
/// a value all start. A driven value's name is purple.
#[allow(clippy::too_many_arguments)]
pub fn property_editor_full(
    ui: &mut Ui,
    catalog: &Catalog,
    op_id: &str,
    schema: &[PropertyDesc],
    values: &mut PropertyMap,
    keep: impl Fn(&str) -> bool,
    mark: impl Fn(&str) -> Option<KeyMark>,
    key_tip: &str,
    menu: impl Fn(&str) -> Option<FieldMenu>,
    text: &FieldMenuText,
) -> EditorOutcome {
    let mut out = EditorOutcome::default();
    let decorated = schema.iter().any(|d| mark(d.name).is_some());
    let avail = ui.available_width().max(120.0);
    let label_w = (avail * 0.38).clamp(64.0, 128.0);
    let val_w = (avail - label_w - if decorated { 36.0 } else { 12.0 }).max(60.0);
    let row_h = ui.spacing().interact_size.y;
    egui::Grid::new(("props", op_id))
        .num_columns(if decorated { 3 } else { 2 })
        .spacing([8.0, 4.0])
        .min_col_width(16.0)
        .max_col_width(val_w.max(label_w))
        .show(ui, |ui| {
            // Hidden parameters carry context, not choices: recorded and
            // replayed, never drawn. See `PropertyDesc::hidden`.
            for desc in schema.iter().filter(|d| !d.hidden && keep(d.name)) {
                let (name, tip) = labels(catalog, op_id, desc);
                let field_menu = menu(desc.name);
                let driven = field_menu
                    .as_ref()
                    .is_some_and(|m| m.driven.iter().any(|d| *d));
                let full_tip = if tip.is_empty() {
                    name.clone()
                } else {
                    format!("{name}\n{}", crate::text::wrap_tooltip(ui, &tip))
                };
                let label_text = if driven {
                    egui::RichText::new(name).color(DRIVEN)
                } else {
                    egui::RichText::new(name)
                };
                let label = ui
                    .allocate_ui_with_layout(
                        egui::vec2(label_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(label_text)
                                    .truncate()
                                    .sense(egui::Sense::click()),
                            )
                        },
                    )
                    .inner;
                let label = label.on_hover_text(full_tip);
                if let Some(m) = &field_menu {
                    if let Some(a) = field_context_menu(&label, m, text) {
                        out.action = Some((desc.name, a));
                    }
                }
                // A vector is three rows, its name beside the first: in one row
                // with the name centred against all three, the next vector's
                // name sat nearer the last one's Z than its own X, and which
                // X belonged to which was a guess.
                let field_ctx = field_menu.as_ref().map(|m| (m, text));
                let vector = matches!(
                    (&desc.kind, values.get(desc.name)),
                    (PropertyKind::Vec3, Some(PropertyValue::Vec3(_)))
                );
                if vector {
                    let (ch, act) = vector_component(ui, Some(catalog), desc, values, 0, field_ctx);
                    out.changed |= ch;
                    if let Some(a) = act {
                        out.action = Some((desc.name, a));
                    }
                } else {
                    let (ch, act) = property_widget_with_menu(
                        ui,
                        Some(catalog),
                        op_id,
                        desc,
                        values,
                        field_ctx,
                    );
                    out.changed |= ch;
                    if let Some(a) = act {
                        out.action = Some((desc.name, a));
                    }
                }
                if decorated {
                    match mark(desc.name) {
                        Some(m) => {
                            let response = key_diamond(ui, m);
                            let response = if key_tip.is_empty() {
                                response
                            } else {
                                response.on_hover_text(key_tip)
                            };
                            if response.clicked() {
                                out.keyed = Some(desc.name);
                            }
                            if let Some(fm) = &field_menu {
                                if let Some(a) = field_context_menu(&response, fm, text) {
                                    out.action = Some((desc.name, a));
                                }
                            }
                        }
                        None => {
                            ui.label("");
                        }
                    }
                }
                ui.end_row();
                if vector {
                    for i in 1..3 {
                        ui.label("");
                        let (ch, act) =
                            vector_component(ui, Some(catalog), desc, values, i, field_ctx);
                        out.changed |= ch;
                        if let Some(a) = act {
                            out.action = Some((desc.name, a));
                        }
                        if decorated {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                }
            }
        });
    out
}

/// One component of a vector parameter, with its axis letter badge and colour.
fn vector_component(
    ui: &mut Ui,
    catalog: Option<&Catalog>,
    desc: &PropertyDesc,
    values: &mut PropertyMap,
    i: usize,
    field_ctx: Option<(&FieldMenu, &FieldMenuText)>,
) -> (bool, Option<FieldAction>) {
    let Some(PropertyValue::Vec3(mut v)) = values.get(desc.name).cloned() else {
        return (false, None);
    };
    let mut changed = false;
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        paint_axis_badge(ui, i);
        // Adding zero turns a negative zero positive, which would otherwise
        // show as "-0°" — a sign on nothing.
        let mut component = v[i] + 0.0;
        let default_i = natural_default_float(desc);
        let field = ui
            .scope(|ui| drag_float_inner(ui, catalog, desc, default_i, field_ctx, &mut component));
        axis_marker(ui, field.response.rect, i);
        if field.inner.0 {
            v[i] = component;
            changed = true;
        }
        if field.inner.1.is_some() {
            action = field.inner.1;
        }
    });
    if changed {
        values.set(desc.name, desc.clamp(PropertyValue::Vec3(v)));
    }
    (changed, action)
}

/// Paints a compact CAD-style colored axis badge ("X", "Y", "Z") beside a vector component.
fn paint_axis_badge(ui: &mut Ui, axis: usize) {
    let theme = crate::theme::from_ui(ui);
    let col = theme.axis(axis);
    let h = ui.spacing().interact_size.y;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, h), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = col.gamma_multiply(if theme.dark() { 0.22 } else { 0.16 });
        p.rect(
            rect,
            4.0,
            bg,
            egui::Stroke::new(1.0, col.gamma_multiply(0.55)),
            egui::StrokeKind::Inside,
        );
        let text_col = if theme.dark() {
            col
        } else {
            egui::Color32::from_rgb(
                (f32::from(col.r()) * 0.72) as u8,
                (f32::from(col.g()) * 0.72) as u8,
                (f32::from(col.b()) * 0.72) as u8,
            )
        };
        // i18n-exempt: axis letters are conventionally untranslated
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            ["X", "Y", "Z"][axis.min(2)],
            egui::FontId::proportional(11.0),
            text_col,
        );
    }
}

/// The right-click menu of one field.
fn field_context_menu(
    response: &egui::Response,
    m: &FieldMenu,
    text: &FieldMenuText,
) -> Option<FieldAction> {
    let mut chosen = None;
    response.context_menu(|ui| {
        chosen = field_context_menu_items(ui, m, text);
    });
    chosen
}

fn field_context_menu_items(
    ui: &mut Ui,
    m: &FieldMenu,
    text: &FieldMenuText,
) -> Option<FieldAction> {
    crate::context_menu::style_menu_popup(ui, false);
    let mut chosen = None;
    if m.animatable {
        if crate::context_menu::menu_row(ui, &text.insert_key, "", true, true).clicked() {
            chosen = Some(FieldAction::InsertKey);
            ui.close();
        }
        if crate::context_menu::menu_row(ui, &text.delete_key, "", m.keyed_here, true).clicked() {
            chosen = Some(FieldAction::DeleteKey);
            ui.close();
        }
    }
    if !m.driven.is_empty() {
        crate::context_menu::menu_separator(ui);
        let one = m.driven.len() == 1;
        let name = |i: usize, base: &str| {
            // i18n-exempt: a translated verb and a component's letter
            if one {
                base.to_string()
            } else {
                format!("{base} ({})", text.components[i.min(3)])
            }
        };
        for (i, driven) in m.driven.iter().enumerate() {
            let (label, action) = if *driven {
                (
                    name(i, &text.remove_driver),
                    FieldAction::RemoveDriver(i as u8),
                )
            } else {
                (name(i, &text.add_driver), FieldAction::AddDriver(i as u8))
            };
            if crate::context_menu::menu_row(ui, &label, "", true, true).clicked() {
                chosen = Some(action);
                ui.close();
            }
        }
    }
    if m.resettable {
        crate::context_menu::menu_separator(ui);
        if crate::context_menu::menu_row(ui, &text.reset, "", true, true).clicked() {
            chosen = Some(FieldAction::Reset);
            ui.close();
        }
    }
    chosen
}

/// A keyframe diamond, painted: hollow, dim or lit.
pub fn key_diamond(ui: &mut Ui, mark: KeyMark) -> egui::Response {
    let size = egui::Vec2::splat(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let theme = crate::theme::from_ui(ui);
    let c = rect.center();
    let r = size.y * 0.26;
    let points = vec![
        egui::pos2(c.x, c.y - r),
        egui::pos2(c.x + r, c.y),
        egui::pos2(c.x, c.y + r),
        egui::pos2(c.x - r, c.y),
    ];
    let hover = response.hovered();
    let (fill, stroke) = match mark {
        KeyMark::Keyed => (theme.accent, theme.accent),
        KeyMark::Animated => (theme.text_dim, theme.text_dim),
        KeyMark::None => (
            egui::Color32::TRANSPARENT,
            if hover { theme.text } else { theme.text_faint },
        ),
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        fill,
        egui::Stroke::new(1.2, stroke),
    ));
    response
}

/// Draws the widget for one parameter.
pub fn property_widget(ui: &mut Ui, desc: &PropertyDesc, values: &mut PropertyMap) -> bool {
    property_widget_with_menu(ui, None, "", desc, values, None).0
}

fn property_widget_with_menu(
    ui: &mut Ui,
    catalog: Option<&Catalog>,
    op_id: &str,
    desc: &PropertyDesc,
    values: &mut PropertyMap,
    field_ctx: Option<(&FieldMenu, &FieldMenuText)>,
) -> (bool, Option<FieldAction>) {
    let current = values.get(desc.name).cloned();
    let mut changed = false;
    let mut action = None;

    match (&desc.kind, current) {
        (PropertyKind::Bool, Some(PropertyValue::Bool(mut v))) => {
            if ui.checkbox(&mut v, "").changed() {
                values.set(desc.name, PropertyValue::Bool(v));
                changed = true;
            }
        }

        (PropertyKind::Int, Some(PropertyValue::Int(v))) => {
            let mut n = v;
            let (ch, act) = drag_int_with_catalog(ui, catalog, desc, field_ctx, &mut n);
            if ch {
                values.set(desc.name, desc.clamp(PropertyValue::Int(n)));
                changed = true;
            }
            if act.is_some() {
                action = act;
            }
        }

        (PropertyKind::Float, Some(PropertyValue::Float(v))) => {
            let mut f = v;
            let (ch, act) = drag_float_with_catalog(ui, catalog, desc, field_ctx, &mut f);
            if ch {
                values.set(desc.name, desc.clamp(PropertyValue::Float(f)));
                changed = true;
            }
            if act.is_some() {
                action = act;
            }
        }

        (PropertyKind::Vec3, Some(PropertyValue::Vec3(v))) => {
            // **Stacked, not in a row.** Three labelled fields want about 240
            // points and the properties column is nearer 180, so the row ran
            // off the right edge and Z was simply not on screen — a location
            // you cannot read in the panel whose job is to show it. Blender
            // stacks these for the same reason, in both its properties editor
            // and its sidebar, and the axis markers make the column scan as
            // fast as a row did.
            let mut out = v;
            ui.vertical(|ui| {
                for (i, slot) in out.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        paint_axis_badge(ui, i);
                        let mut component = *slot + 0.0;
                        let default_i = natural_default_float(desc);
                        let field = ui.scope(|ui| {
                            drag_float_inner(
                                ui,
                                catalog,
                                desc,
                                default_i,
                                field_ctx,
                                &mut component,
                            )
                        });
                        axis_marker(ui, field.response.rect, i);
                        if field.inner.0 {
                            *slot = component;
                            changed = true;
                        }
                        if field.inner.1.is_some() {
                            action = field.inner.1;
                        }
                    });
                }
            });
            if changed {
                values.set(desc.name, desc.clamp(PropertyValue::Vec3(out)));
            }
        }

        (PropertyKind::Color, Some(PropertyValue::Vec3(v))) => {
            // A bar that opens a picker, and nothing else on the row.
            //
            // The three numbers *are* worth having — a base colour is often a
            // measured reflectance somebody needs to type exactly — but they
            // belong in the picker, which already carries R/G/B, H/S/V and a
            // hex field. Beside the swatch they did not fit: the properties
            // column is a column, and three float fields ran off the right
            // edge of it with the last one cut in half. A value you cannot
            // read is worse than one behind a click.
            //
            // The values are display-referred already: `as_swatch` encodes,
            // which is why a default base colour of 0.8 scene-linear reads
            // 0.906. So they go to the picker as they are. Handing it
            // scene-linear numbers would put the wheel's midpoint where the
            // eye finds nothing.
            let mut rgb = [v[0] as f32, v[1] as f32, v[2] as f32];
            let response = ui
                .scope(|ui| {
                    // A wide bar rather than a small square, so that the
                    // colour is legible as a colour.
                    let width = ui.available_width().clamp(48.0, 160.0);
                    ui.spacing_mut().interact_size.x = width;
                    egui::widgets::color_picker::color_edit_button_rgb(ui, &mut rgb)
                })
                .inner;
            if response.changed() {
                let out = [rgb[0] as f64, rgb[1] as f64, rgb[2] as f64];
                values.set(desc.name, desc.clamp(PropertyValue::Vec3(out)));
                changed = true;
            }
            // Right-clicking the colour bar lets a user copy or type an exact
            // `#RRGGBB` hex code (`egui`'s RGB picker omits a hex box), plus any
            // animation/driver/reset actions from the field menu.
            let hex_id = ui.make_persistent_id((desc.name, "hex-edit"));
            let hex_last_id = ui.make_persistent_id((desc.name, "hex-last"));
            let cur_hex = format!(
                "#{:02X}{:02X}{:02X}",
                (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            );
            let prev_hex: Option<String> = ui.data(|d| d.get_temp(hex_last_id));
            if prev_hex.as_deref() != Some(cur_hex.as_str()) {
                ui.data_mut(|d| {
                    d.remove::<String>(hex_id);
                    d.insert_temp(hex_last_id, cur_hex.clone());
                });
            }
            response.context_menu(|ui| {
                crate::context_menu::style_menu_popup(ui, false);
                let mut buf: String = ui
                    .data_mut(|d| d.get_temp(hex_id))
                    .unwrap_or_else(|| cur_hex.clone());
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut buf)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(116.0)
                        // i18n-exempt: universal #RRGGBB hex notation
                        .hint_text("#RRGGBB"),
                );
                if edit.changed() {
                    ui.data_mut(|d| d.insert_temp(hex_id, buf.clone()));
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if let Some(parsed) = parse_hex_rgb(&buf) {
                        values.set(desc.name, desc.clamp(PropertyValue::Vec3(parsed)));
                        changed = true;
                        ui.data_mut(|d| d.remove::<String>(hex_id));
                        ui.close();
                    }
                }
                if let Some((fm, ft)) = field_ctx {
                    if fm.animatable || !fm.driven.is_empty() || fm.resettable {
                        crate::context_menu::menu_separator(ui);
                        if let Some(a) = field_context_menu_items(ui, fm, ft) {
                            action = Some(a);
                        }
                    }
                }
            });
        }

        // Text too long to be typed is not offered for typing: a box holding
        // megabytes is laid out every frame, which stops the application.
        // Its size is what a person can use.
        (PropertyKind::Text, Some(PropertyValue::Text(v))) if v.len() > LONGEST_TYPED => {
            // i18n-exempt: a byte count
            ui.weak(format!("{} bytes", v.len()));
        }
        // A font: picked from the computer's, by name, with a filter to
        // type into — a system has hundreds.
        (PropertyKind::Text, Some(PropertyValue::Text(v))) if desc.unit == Unit::Font => {
            let shown = if v.trim().is_empty() {
                kreate_fonts::DEFAULT_FONT_NAME.to_string()
            } else {
                v.clone()
            };
            let filter_id = ui.make_persistent_id((desc.name, "font-filter"));
            let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();
            egui::ComboBox::from_id_salt((desc.name, "font"))
                .selected_text(&shown)
                .width(ui.available_width().clamp(120.0, 260.0))
                .height(320.0)
                .show_ui(ui, |ui| {
                    crate::context_menu::style_menu_popup(ui, false);
                    ui.text_edit_singleline(&mut filter);
                    crate::context_menu::menu_separator(ui);
                    let needle = filter.to_lowercase();
                    for name in kreate_fonts::font_names() {
                        if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                            continue;
                        }
                        if crate::context_menu::menu_choice_row(ui, &name, name == shown, false)
                            .clicked()
                        {
                            values.set(desc.name, PropertyValue::Text(name));
                            changed = true;
                            ui.close();
                        }
                    }
                });
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        }
        (PropertyKind::Text, Some(PropertyValue::Text(v))) => {
            let mut text = v;
            let w = ui.available_width().clamp(60.0, 220.0);
            if ui
                .add(egui::TextEdit::singleline(&mut text).desired_width(w))
                .changed()
            {
                // Normalise on the way in: Hangul arriving as decomposed jamo
                // from a paste or an IME renders as separate marks and compares
                // unequal to the same word typed normally.
                values.set(
                    desc.name,
                    PropertyValue::Text(kreate_i18n::korean::normalize(&text)),
                );
                changed = true;
            }
        }

        (PropertyKind::Enum { variants }, Some(PropertyValue::Enum(v))) => {
            let selected = variants.get(v as usize).copied().unwrap_or("?");
            let mut choice = v;
            let w = ui.available_width().clamp(60.0, 200.0);
            egui::ComboBox::from_id_salt((desc.name, "enum"))
                .width(w)
                .truncate()
                .selected_text(enum_variant_label(catalog, op_id, desc.name, selected))
                .show_ui(ui, |ui| {
                    crate::context_menu::style_menu_popup(ui, false);
                    for (i, variant) in variants.iter().enumerate() {
                        let lbl = enum_variant_label(catalog, op_id, desc.name, variant);
                        if crate::context_menu::menu_choice_row(ui, &lbl, choice == i as u32, false)
                            .clicked()
                        {
                            choice = i as u32;
                            changed = true;
                            ui.close();
                        }
                    }
                });
            if changed {
                values.set(desc.name, desc.clamp(PropertyValue::Enum(choice)));
            }
        }

        // A resolved element set: shown as a count, not as values. A thousand
        // spinners is not a way to edit a selection, and the thing that does
        // edit one is the viewport.
        //
        // A bare number rather than a phrase, so there is no prose here to need
        // translating — the row's own label already says what is being counted.
        (PropertyKind::Ints, Some(PropertyValue::Ints(v))) => {
            ui.weak(v.len().to_string());
        }
        (PropertyKind::Floats, Some(PropertyValue::Floats(v))) => {
            ui.weak(v.len().to_string());
        }

        // The value is missing or has the wrong type — from an older file, or a
        // schema that changed. Show it as unavailable rather than guessing, and
        // never panic on a document the application can otherwise open.
        (_, other) => {
            let what = other
                .map(|v| v.kind_name().to_string())
                .unwrap_or_else(|| "missing".into());
            ui.weak(format!("<{what}>"));
        }
    }
    (changed, action)
}

/// What a panel calls one of the things a parameter can be, for a menu that
/// has them each as an entry.
pub fn variant_name(catalog: &Catalog, op_id: &str, field: &str, variant: &str) -> String {
    enum_variant_label(Some(catalog), op_id, field, variant)
}

fn enum_variant_label(
    catalog: Option<&Catalog>,
    op_id: &str,
    field: &str,
    variant: &str,
) -> String {
    if let Some(c) = catalog {
        let slug = variant.replace(['_', '.'], "-");
        let field_slug = field.replace('_', "-");
        if !op_id.is_empty() {
            let op_slug = op_id.replace(['_', '.'], "-");
            let specific = format!("enum-{op_slug}-{field_slug}-{slug}");
            if c.has(&specific) {
                return c.format(&specific, TextKind::Ui, &[]);
            }
        }
        let by_field = format!("enum-{field_slug}-{slug}");
        if c.has(&by_field) {
            return c.format(&by_field, TextKind::Ui, &[]);
        }
        let common = format!("enum-{slug}");
        if c.has(&common) {
            return c.format(&common, TextKind::Ui, &[]);
        }
    }
    prettify(variant)
}

fn parse_hex_rgb(text: &str) -> Option<[f64; 3]> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    // Cut by bytes below, which would land inside a Korean letter — three
    // bytes long, and typed here whenever the keyboard was left in Korean.
    if !hex.is_ascii() {
        return None;
    }
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some([
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        ])
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some([
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        ])
    } else {
        None
    }
}

/// How `drag` reads what was typed, and that a field opened and left as it
/// was says nothing: it keeps its number.
///
/// egui reads the text back whenever a field loses the focus, typed in or
/// not, and the text is the number rounded to what the field shows. Clicking
/// into 45.1234° and out again made it 45.12°, a step to undo and a part
/// that had moved.
pub fn read_typed<'a>(
    ui: &Ui,
    drag: egui::DragValue<'a>,
    parse: impl Fn(&str) -> Option<f64> + 'a,
) -> egui::DragValue<'a> {
    // The number the field shows, and how: one closure draws it and the
    // other is asked about it.
    let shown = std::rc::Rc::new(std::cell::RefCell::new((0.0, String::new())));
    let drawn = shown.clone();
    let formatter = ui.style().number_formatter.clone();
    drag.custom_formatter(move |value, decimals| {
        let text = formatter.format(value, decimals);
        *drawn.borrow_mut() = (value, text.clone());
        text
    })
    .custom_parser(move |typed| {
        let (value, text) = &*shown.borrow();
        let read = parse(typed)?;
        // By what they say rather than letter by letter: how many zeroes
        // follow the point changes with the keys held.
        Some(if parse(text) == Some(read) {
            *value
        } else {
            read
        })
    })
}

/// A plain number as typed: spaces anywhere, and the typographic minus the
/// fields are drawn with.
pub fn parse_plain(text: &str) -> Option<f64> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '\u{2212}' { '-' } else { c })
        .collect();
    text.parse().ok()
}

/// Evaluates user-typed numbers, arithmetic (`100/3`, `12+8`), and unit
/// suffixes (`25mm`, `1.5in`, `45°`, `50%`) into the widget's display unit.
fn parse_display_float(text: &str, unit: Unit, to_display: f64) -> Option<f64> {
    use kreate_reflect::expr::{self, Unit as ExprUnit};
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    match unit {
        Unit::Length => expr::eval(trimmed, ExprUnit::Length)
            .ok()
            .map(|metres| metres * to_display),
        Unit::Angle => expr::eval(trimmed, ExprUnit::Angle)
            .ok()
            .map(|radians| radians * to_display),
        Unit::Factor => {
            let body = trimmed.trim_end_matches('%').trim();
            expr::eval(body, ExprUnit::Factor).ok()
        }
        // As it is stored, unless it says what it is.
        Unit::Measure => [ExprUnit::Factor, ExprUnit::Length, ExprUnit::Angle]
            .into_iter()
            .find_map(|unit| expr::eval(trimmed, unit).ok()),
        Unit::None | Unit::Font | Unit::Count => expr::eval(trimmed, ExprUnit::Factor).ok(),
    }
}

/// Scrub step in *display* units (`default_step` is already in display units,
/// while an explicit `desc.step` is in stored units).
fn display_scrub_step(desc: &PropertyDesc, display: &UnitDisplay) -> f64 {
    desc.step
        .map_or(display.default_step, |s| s * display.to_display)
}

/// A coloured strip down the left edge of an axis field.
///
/// The letter says which axis; the colour is what lets the eye find the right
/// box without reading. It is the same three colours as the grid and the
/// navigation gizmo — see [`crate::theme::Theme::axis`] — which is the point:
/// after a week the user reaches for "the red one" without deciding to.
///
/// Drawn rather than styled because egui has no per-widget border, and drawn
/// *after* the field so it is not painted over.
fn axis_marker(ui: &Ui, rect: egui::Rect, axis: usize) {
    const WIDTH: f32 = 2.0;
    if rect.width() <= WIDTH {
        return;
    }
    let strip = egui::Rect::from_min_max(rect.min, egui::pos2(rect.min.x + WIDTH, rect.max.y));
    ui.painter().rect_filled(
        strip,
        egui::CornerRadius {
            nw: ui.visuals().widgets.inactive.corner_radius.nw,
            sw: ui.visuals().widgets.inactive.corner_radius.sw,
            ne: 0,
            se: 0,
        },
        crate::theme::from_ui(ui).axis(axis),
    );
}

/// Fallback reset value only for well-known spatial fields when no operator
/// `FieldMenu` is supplied; avoids resetting IOR/Roughness/Samples to `0`.
fn natural_default_float(desc: &PropertyDesc) -> Option<f64> {
    let base: f64 = match desc.name {
        "scale" => 1.0,
        "location" | "rotation" | "offset" => 0.0,
        _ => return None,
    };
    Some(base.clamp(
        desc.min.unwrap_or(f64::NEG_INFINITY),
        desc.max.unwrap_or(f64::INFINITY),
    ))
}

fn scrub_speed_for_modifiers(ui: &Ui, base: f64) -> f64 {
    let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
    if shift {
        (base * 0.1).max(1e-4)
    } else if ctrl {
        base * 5.0
    } else {
        base
    }
}

fn drag_float_with_catalog(
    ui: &mut Ui,
    catalog: Option<&Catalog>,
    desc: &PropertyDesc,
    field_ctx: Option<(&FieldMenu, &FieldMenuText)>,
    value: &mut f64,
) -> (bool, Option<FieldAction>) {
    drag_float_inner(
        ui,
        catalog,
        desc,
        natural_default_float(desc),
        field_ctx,
        value,
    )
}

fn drag_float_inner(
    ui: &mut Ui,
    catalog: Option<&Catalog>,
    desc: &PropertyDesc,
    default_stored: Option<f64>,
    field_ctx: Option<(&FieldMenu, &FieldMenuText)>,
    value: &mut f64,
) -> (bool, Option<FieldAction>) {
    let display = UnitDisplay::of(desc.unit);
    let initial_shown = *value * display.to_display;
    let mut shown = initial_shown;

    let step = scrub_speed_for_modifiers(ui, display_scrub_step(desc, &display));
    let unit = desc.unit;
    let to_display = display.to_display;
    let drag = egui::DragValue::new(&mut shown)
        .speed(step)
        .suffix(display.suffix)
        .max_decimals(display.decimals)
        .clamp_existing_to_range(false)
        // Typed, it is the number once it is finished: taken a keystroke at
        // a time, "12.5" was three steps to undo and the object jumped
        // through 1 and 12 on the way.
        .update_while_editing(false);
    let mut drag = read_typed(ui, drag, move |s| parse_display_float(s, unit, to_display));

    // Hard bounds apply to both typing and dragging; soft bounds clamp pointer
    // drags below while leaving typed numbers free up to the hard limit.
    let hard_lo = desc
        .min
        .map(|lo| lo * display.to_display)
        .unwrap_or(f64::NEG_INFINITY);
    let hard_hi = desc
        .max
        .map(|hi| hi * display.to_display)
        .unwrap_or(f64::INFINITY);
    if hard_lo.is_finite() || hard_hi.is_finite() {
        drag = drag.range(hard_lo..=hard_hi);
    }

    let response = ui.add(drag);

    // Subtle bottom fill indicator on bounded [0..1] factor fields (Metallic,
    // Roughness, Weights) so a column of percentages reads visually like sliders.
    if desc.unit == Unit::Factor {
        let lo = desc.soft_min.or(desc.min).unwrap_or(0.0);
        let hi = desc.soft_max.or(desc.max).unwrap_or(1.0);
        if (hi - lo) > 1e-6 && response.rect.width() > 8.0 {
            let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
            if t > 0.0 {
                let bar = egui::Rect::from_min_max(
                    egui::pos2(response.rect.min.x + 1.0, response.rect.max.y - 2.0),
                    egui::pos2(
                        response.rect.min.x + 1.0 + (response.rect.width() - 2.0) * t,
                        response.rect.max.y - 0.5,
                    ),
                );
                let accent = crate::theme::from_ui(ui).accent.gamma_multiply(0.55);
                ui.painter().rect_filled(bar, 1.0, accent);
            }
        }
    }

    let mut menu_changed = false;
    let mut field_action = None;
    if let Some(c) = catalog {
        let clip_id = egui::Id::new("kreate-num-clip");
        let initial_stored = *value;
        response.context_menu(|ui| {
            crate::context_menu::style_menu_popup(ui, false);
            let copy_lbl = c.format("num-menu-copy", TextKind::Ui, &[]);
            if crate::context_menu::menu_row(ui, &copy_lbl, "", true, true).clicked() {
                ui.data_mut(|d| d.insert_temp(clip_id, (initial_stored, desc.unit)));
                ui.ctx().copy_text(format!("{initial_shown}"));
                ui.close();
            }
            let clipped: Option<(f64, Unit)> = ui.data(|d| d.get_temp(clip_id));
            let paste_lbl = c.format("num-menu-paste", TextKind::Ui, &[]);
            if crate::context_menu::menu_row(ui, &paste_lbl, "", clipped.is_some(), true).clicked()
            {
                if let Some((v, cu)) = clipped {
                    let next = if cu == desc.unit {
                        v
                    } else {
                        display.from_display(v * UnitDisplay::of(cu).to_display)
                    };
                    *value = next.clamp(
                        desc.min.unwrap_or(f64::NEG_INFINITY),
                        desc.max.unwrap_or(f64::INFINITY),
                    );
                    menu_changed = true;
                }
                ui.close();
            }
            if let Some((fm, ft)) = field_ctx {
                if fm.animatable || !fm.driven.is_empty() || fm.resettable {
                    crate::context_menu::menu_separator(ui);
                    if let Some(a) = field_context_menu_items(ui, fm, ft) {
                        field_action = Some(a);
                    }
                }
            } else if let Some(def) = default_stored {
                crate::context_menu::menu_separator(ui);
                let reset_lbl = c.format("field-reset", TextKind::Ui, &[]);
                if crate::context_menu::menu_row(
                    ui,
                    &reset_lbl,
                    "",
                    (*value - def).abs() > 1e-12,
                    true,
                )
                .clicked()
                {
                    *value = def;
                    menu_changed = true;
                    ui.close();
                }
            }
        });
    }

    let changed = if menu_changed {
        true
    } else if response.changed() {
        if response.dragged() {
            if let Some(lo) = desc.soft_min.or(desc.min) {
                let lo_shown = (lo * display.to_display).min(initial_shown);
                shown = shown.max(lo_shown);
            }
            if let Some(hi) = desc.soft_max.or(desc.max) {
                let hi_shown = (hi * display.to_display).max(initial_shown);
                shown = shown.min(hi_shown);
            }
        }
        *value = display.from_display(shown);
        true
    } else {
        false
    };
    (changed, field_action)
}

fn drag_int_with_catalog(
    ui: &mut Ui,
    catalog: Option<&Catalog>,
    desc: &PropertyDesc,
    field_ctx: Option<(&FieldMenu, &FieldMenuText)>,
    value: &mut i64,
) -> (bool, Option<FieldAction>) {
    let initial = *value;
    let mut n = initial;
    let speed = scrub_speed_for_modifiers(ui, desc.step.unwrap_or(1.0));
    let mut drag = egui::DragValue::new(&mut n)
        .speed(speed)
        .clamp_existing_to_range(false)
        .update_while_editing(false)
        .custom_parser(|s| {
            kreate_reflect::expr::eval(s.trim(), kreate_reflect::expr::Unit::Factor)
                .ok()
                .map(|x| x.round())
        });
    let hard_lo = desc.min.map(|lo| lo as i64).unwrap_or(i64::MIN);
    let hard_hi = desc.max.map(|hi| hi as i64).unwrap_or(i64::MAX);
    if desc.min.is_some() || desc.max.is_some() {
        drag = drag.range(hard_lo..=hard_hi);
    }
    let response = ui.add(drag);
    let mut menu_changed = false;
    let mut field_action = None;
    if let Some(c) = catalog {
        let clip_id = egui::Id::new("kreate-num-clip");
        response.context_menu(|ui| {
            crate::context_menu::style_menu_popup(ui, false);
            let copy_lbl = c.format("num-menu-copy", TextKind::Ui, &[]);
            if crate::context_menu::menu_row(ui, &copy_lbl, "", true, true).clicked() {
                ui.data_mut(|d| d.insert_temp(clip_id, (initial as f64, Unit::Count)));
                ui.ctx().copy_text(initial.to_string());
                ui.close();
            }
            let clipped: Option<(f64, Unit)> = ui.data(|d| d.get_temp(clip_id));
            let paste_lbl = c.format("num-menu-paste", TextKind::Ui, &[]);
            if crate::context_menu::menu_row(ui, &paste_lbl, "", clipped.is_some(), true).clicked()
            {
                if let Some((v, cu)) = clipped {
                    let raw = if cu == Unit::Count || cu == Unit::None {
                        v
                    } else {
                        v * UnitDisplay::of(cu).to_display
                    };
                    *value = (raw.round() as i64).clamp(hard_lo, hard_hi);
                    menu_changed = true;
                }
                ui.close();
            }
            if let Some((fm, ft)) = field_ctx {
                if fm.animatable || !fm.driven.is_empty() || fm.resettable {
                    crate::context_menu::menu_separator(ui);
                    if let Some(a) = field_context_menu_items(ui, fm, ft) {
                        field_action = Some(a);
                    }
                }
            }
        });
    }
    let changed = if menu_changed {
        true
    } else if response.changed() {
        if response.dragged() {
            if let Some(lo) = desc.soft_min.or(desc.min) {
                n = n.max((lo as i64).min(initial));
            }
            if let Some(hi) = desc.soft_max.or(desc.max) {
                n = n.min((hi as i64).max(initial));
            }
        }
        *value = n;
        true
    } else {
        false
    };
    (changed, field_action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(name: &'static str, kind: PropertyKind, unit: Unit) -> PropertyDesc {
        PropertyDesc {
            name,
            kind,
            min: None,
            max: None,
            soft_min: None,
            soft_max: None,
            step: None,
            unit,
            doc: "",
            hidden: false,
        }
    }

    #[test]
    fn angles_are_edited_in_degrees_and_stored_in_radians() {
        // Nobody types 0.2617993877.
        let d = UnitDisplay::of(Unit::Angle);
        let radians = 15f64.to_radians();
        assert!((radians * d.to_display - 15.0).abs() < 1e-9);
        assert!((d.from_display(15.0) - radians).abs() < 1e-12);
        assert_eq!(d.suffix, "\u{00B0}");
    }

    /// Runs one float field a frame at a time.
    struct Field {
        ctx: egui::Context,
        desc: PropertyDesc,
        value: f64,
        rect: egui::Rect,
        time: f64,
    }

    impl Field {
        fn new(unit: Unit, value: f64) -> Self {
            let mut field = Self {
                ctx: egui::Context::default(),
                desc: desc("angle", PropertyKind::Float, unit),
                value,
                rect: egui::Rect::NOTHING,
                time: 0.0,
            };
            field.frame(vec![]);
            field.frame(vec![]);
            field
        }

        /// Whether the field said it had been changed.
        fn frame(&mut self, events: Vec<egui::Event>) -> bool {
            self.time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut changed = false;
            let (desc, value, rect) = (&self.desc, &mut self.value, &mut self.rect);
            let _ = self.ctx.run_ui(raw, |ui| {
                let at = ui.cursor().min;
                (changed, _) = drag_float_with_catalog(ui, None, desc, None, value);
                *rect = egui::Rect::from_min_max(at, ui.min_rect().max);
            });
            changed
        }

        /// Clicks into the field, types, and presses Enter; whether any of it
        /// changed the value.
        fn edit(&mut self, typed: &str) -> bool {
            let pos = self.rect.min + egui::vec2(12.0, 8.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let mut changed = self.frame(vec![egui::Event::PointerMoved(pos)]);
            changed |= self.frame(vec![button(true)]);
            changed |= self.frame(vec![button(false)]);
            changed |= self.frame(vec![]);
            assert!(self.ctx.memory(|m| m.focused()).is_some(), "not opened");
            if !typed.is_empty() {
                changed |= self.frame(vec![egui::Event::Text(typed.into())]);
            }
            changed |= self.frame(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
            for _ in 0..3 {
                changed |= self.frame(vec![]);
            }
            changed
        }
    }

    /// The field shows a rounded number, and only typing makes that the
    /// value.
    #[test]
    fn a_field_opened_and_left_keeps_its_number() {
        for (unit, value) in [
            (Unit::Angle, 45.123_456_f64.to_radians()),
            (Unit::Factor, 1.0 / 3.0),
            (Unit::Length, -0.123_456_789),
        ] {
            let mut field = Field::new(unit, value);
            assert!(!field.edit(""), "{unit:?} said it changed");
            assert_eq!(field.value, value, "{unit:?}");
        }
        let mut field = Field::new(Unit::Angle, 45.123_456_f64.to_radians());
        assert!(field.edit("45"));
        assert!((field.value.to_degrees() - 45.0).abs() < 1e-9);
    }

    /// A colour code typed with the keyboard in Korean is not a code, and
    /// was a crash: its letters are three bytes each.
    #[test]
    fn a_hex_colour_that_is_not_ascii_is_refused() {
        for text in ["한글", "가", "#가", "#가나"] {
            assert_eq!(parse_hex_rgb(text), None, "{text}");
        }
        assert_eq!(parse_hex_rgb("#fff"), Some([1.0; 3]));
    }

    #[test]
    fn factors_are_edited_as_percentages() {
        let d = UnitDisplay::of(Unit::Factor);
        assert!((0.25 * d.to_display - 25.0).abs() < 1e-9);
        assert!((d.from_display(25.0) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn lengths_are_shown_in_metres_without_conversion() {
        let d = UnitDisplay::of(Unit::Length);
        assert_eq!(d.to_display, 1.0);
        assert_eq!(d.suffix, " m");
        // Four decimals, so a millimetre is editable.
        assert!(d.decimals >= 4);
    }

    #[test]
    fn counts_drag_in_whole_steps() {
        let d = UnitDisplay::of(Unit::Count);
        assert_eq!(d.default_step, 1.0);
        assert_eq!(d.decimals, 0);
    }

    #[test]
    fn unit_conversions_round_trip() {
        for unit in [
            Unit::None,
            Unit::Length,
            Unit::Angle,
            Unit::Factor,
            Unit::Count,
        ] {
            let d = UnitDisplay::of(unit);
            let stored = 0.375;
            assert!(
                (d.from_display(stored * d.to_display) - stored).abs() < 1e-12,
                "{unit:?} does not round-trip"
            );
        }
    }

    #[test]
    fn field_names_become_readable_labels_without_a_translation() {
        // A new parameter must not show `soft_max` or a raw i18n key in the panel.
        assert_eq!(prettify("soft_max"), "Soft Max");
        assert_eq!(prettify("width"), "Width");
        assert_eq!(prettify("clamp_overlap"), "Clamp Overlap");
        assert_eq!(prettify(""), "");
    }

    #[test]
    fn labels_prefer_a_translation_and_fall_back_to_the_field() {
        let mut catalog = Catalog::new();
        catalog
            .add(
                "ko-KR",
                "op-mesh-bevel-param-width-name = 폭\nop-mesh-bevel-param-width-desc = 베벨의 폭입니다.\n",
            )
            .unwrap();

        let mut d = desc("width", PropertyKind::Float, Unit::Length);
        d.doc = "Width of the bevel.";
        let (name, tip) = labels(&catalog, "mesh.bevel", &d);
        assert_eq!(name, "폭");
        assert_eq!(tip, "베벨의 폭입니다.");

        // An untranslated parameter falls back to the field name and its doc
        // comment, so documentation and UI text cannot drift apart.
        let mut other = desc("clamp_overlap", PropertyKind::Bool, Unit::None);
        other.doc = "Clamp the width.";
        let (name, tip) = labels(&catalog, "mesh.bevel", &other);
        assert_eq!(name, "Clamp Overlap");
        assert_eq!(tip, "Clamp the width.");
    }

    #[test]
    fn the_tooltip_toggle_suppresses_translated_tooltips_only() {
        // English menus with Korean tooltips, and the reverse, are both things
        // Korean professionals ask for.
        let mut catalog = Catalog::new();
        catalog
            .add(
                "ko-KR",
                "op-x-param-w-name = 폭\nop-x-param-w-desc = 설명\n",
            )
            .unwrap();
        catalog.options.tooltips = false;

        let mut d = desc("w", PropertyKind::Float, Unit::None);
        d.doc = "fallback doc";
        let (name, tip) = labels(&catalog, "x", &d);
        assert_eq!(name, "폭", "the label is still translated");
        assert_eq!(
            tip, "fallback doc",
            "the tooltip falls back to the doc comment"
        );
    }

    #[test]
    fn a_soft_range_is_narrower_than_the_hard_one_the_widget_enforces() {
        // The distinction the drag widget relies on: it clamps to the soft range,
        // while a typed value is bound only by the hard range.
        let d = PropertyDesc {
            name: "width",
            kind: PropertyKind::Float,
            min: Some(0.0),
            max: Some(100.0),
            soft_min: Some(0.0),
            soft_max: Some(1.0),
            step: Some(0.01),
            unit: Unit::Length,
            doc: "",
            hidden: false,
        };
        assert!(d.soft_max.unwrap() < d.max.unwrap());
        // And the hard range is what actually constrains a stored value.
        assert_eq!(
            d.clamp(PropertyValue::Float(50.0)),
            PropertyValue::Float(50.0)
        );
        assert_eq!(
            d.clamp(PropertyValue::Float(500.0)),
            PropertyValue::Float(100.0)
        );
    }

    #[test]
    fn numeric_fields_parse_units_arithmetic_and_keep_gentle_scrub_steps() {
        let angle_d = desc("angle", PropertyKind::Float, Unit::Angle);
        let angle_disp = UnitDisplay::of(Unit::Angle);
        assert!(
            (display_scrub_step(&angle_d, &angle_disp) - 1.0).abs() < 1e-9,
            "angle default step is 1 degree, not 57.3 degrees"
        );
        let parsed_deg =
            parse_display_float("30 + 15°", Unit::Angle, angle_disp.to_display).unwrap();
        assert!((parsed_deg - 45.0).abs() < 1e-9);

        let factor_d = desc("roughness", PropertyKind::Float, Unit::Factor);
        let factor_disp = UnitDisplay::of(Unit::Factor);
        assert!((display_scrub_step(&factor_d, &factor_disp) - 1.0).abs() < 1e-9);
        assert_eq!(
            parse_display_float("100 / 4 %", Unit::Factor, factor_disp.to_display),
            Some(25.0)
        );

        let len_disp = UnitDisplay::of(Unit::Length);
        let parsed_len = parse_display_float("25mm", Unit::Length, len_disp.to_display).unwrap();
        assert!((len_disp.from_display(parsed_len) - 0.025).abs() < 1e-12);

        let rgb = parse_hex_rgb("#FF8000").unwrap();
        assert!(
            (rgb[0] - 1.0).abs() < 1e-6 && (rgb[1] - 128.0 / 255.0).abs() < 1e-6 && rgb[2] == 0.0
        );
    }
}
