//! The object outliner.
//!
//! Rows are **virtualised twice over**, and the second one is the part that is
//! easy to miss.
//!
//! Only what is on screen is laid out — that much is `ScrollArea::show_rows`.
//! But an immediate-mode UI also punishes *building* what it does not draw, and
//! handing this widget a `Vec` of a hundred thousand rows means a hundred
//! thousand `String` clones every frame for the twenty the user can see. That
//! cost is invisible at twenty objects and ruinous at fifty thousand, which is
//! exactly the shape of bug that hides until someone opens a real scene.
//!
//! So the widget takes the row **order** — one `u32` per object, cheap enough to
//! cache and hand over whole — and a function that materialises a single row.
//! Only the visible ones are ever built.
//!
//! The crate cannot see a `Document`, so the application supplies both and
//! receives [`crate::Command`]s. Selection arithmetic — plain click, additive
//! click, range click — lives in [`resolve_click`] as a pure function over the
//! order, because that is where the bugs are and it is the part worth testing
//! without a window.

use egui::Ui;
use kreate_i18n::{Catalog, TextKind};

use crate::assets::DraggedMaterial;
use crate::{Command, CommandQueue};

/// What an object is, for the row's icon and summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Empty,
    Mesh { verts: u32, faces: u32 },
    Camera,
    Light,
    Armature,
}

impl RowKind {
    pub fn i18n_key(self) -> &'static str {
        match self {
            RowKind::Empty => "outliner-kind-empty",
            RowKind::Mesh { .. } => "outliner-kind-mesh",
            RowKind::Camera => "outliner-kind-camera",
            RowKind::Light => "outliner-kind-light",
            RowKind::Armature => "outliner-kind-armature",
        }
    }
}

/// One row of the outliner.
///
/// Built on demand for the rows on screen, never for the whole scene.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlinerRow {
    /// Opaque object handle. The UI never interprets it.
    pub id: u32,
    pub name: String,
    /// Indentation level in the hierarchy.
    pub depth: usize,
    pub selected: bool,
    pub active: bool,
    /// The object's own eye.
    pub visible: bool,
    /// Whether it is drawn at all: its eye, every parent's and its
    /// collection's. A child of a hidden parent keeps its eye open and is
    /// drawn faint, so the user sees why it is gone and that it will return.
    pub shown: bool,
    pub kind: RowKind,
    /// How many objects share this row's mesh. Greater than one means editing it
    /// changes every user, which the outliner must say before the user is
    /// surprised by it.
    pub mesh_users: usize,
    /// The datablock behind the object — the mesh, the light, the camera — by
    /// name, for the row under the object when it is expanded. `None` for an
    /// empty, which has none.
    pub data_name: Option<String>,
    /// The materials on the mesh's slots, in slot order, for the rows under
    /// the data row. Blender shows them there; a modeller looking for "which
    /// material is on this thing" looks there.
    pub materials: Vec<String>,
    /// Whether the rows after this one, at greater depth, are this object's
    /// children — which is what earns it an expander.
    pub has_children: bool,
    /// Whether this object has a parent in the document (preserved during flat
    /// search so Clear Parent stays available in context menu).
    pub has_parent: bool,
    /// An armature's bones, under its data row: name, depth in the bone
    /// hierarchy, and whether selected — Blender lists them there, and a rig
    /// of eighty bones is found by name, not by clicking in the viewport.
    pub bones: Vec<(String, usize, bool)>,
    /// Whether this camera row is the active scene/render camera at the current frame.
    pub active_camera: bool,
}

impl OutlinerRow {
    pub fn new(id: u32, name: impl Into<String>, kind: RowKind) -> Self {
        Self {
            id,
            name: name.into(),
            depth: 0,
            selected: false,
            active: false,
            visible: true,
            shown: true,
            kind,
            mesh_users: 1,
            data_name: None,
            materials: Vec::new(),
            bones: Vec::new(),
            has_children: false,
            has_parent: false,
            active_camera: false,
        }
    }
}

/// One line of the tree as drawn: which kind of row, and for an object row,
/// its position in the order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    /// "Scene Collection", Blender's root. Not an object; not selectable.
    Root,
    /// A collection's heading, by its place in the groups.
    Collection(usize),
    /// The object at this position in the order.
    Object(usize),
    /// The datablock under the object at this position.
    Data(usize),
    /// The material in this slot, under the object at this position.
    Material(usize, usize),
    /// A bone of the armature at this position, by its place in the list.
    Bone(usize, usize),
}

/// The rows on screen, given which objects are expanded.
///
/// Pure, over the order and the depths, so it can be tested without a window:
/// a collapsed parent hides everything after it that is deeper, and an
/// expanded object gains a row for its datablock and one per material. `row`
/// is consulted only for expanded objects — the ones whose children are being
/// listed — which keeps this linear in the number of objects rather than the
/// number of strings.
pub fn visible_rows(
    depths: &[u16],
    expanded: impl Fn(usize) -> bool,
    row: impl Fn(usize) -> Option<OutlinerRow>,
) -> Vec<TreeRow> {
    visible_rows_grouped(depths, &[], expanded, row)
}

/// A collection in the outliner: where its objects start in the order, its
/// name, and whether it is hidden. Its objects follow it, one level in.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlinerGroup {
    pub start: usize,
    pub name: String,
    pub hidden: bool,
    /// A heading the application makes rather than a collection — the
    /// sketches, gathered — which cannot be renamed, removed, hidden or
    /// dropped on.
    pub fixed: bool,
}

/// [`visible_rows`], with a heading row before each collection's objects.
/// `starts` are where each group begins in the order, ascending; an empty
/// collection starts where the next thing does.
pub fn visible_rows_grouped(
    depths: &[u16],
    starts: &[usize],
    expanded: impl Fn(usize) -> bool,
    row: impl Fn(usize) -> Option<OutlinerRow>,
) -> Vec<TreeRow> {
    visible_rows_grouped_ext(depths, starts, expanded, |_| true, row)
}

/// Like [`visible_rows_grouped`], with `group_open` deciding whether each
/// collection heading shows its member objects.
pub fn visible_rows_grouped_ext(
    depths: &[u16],
    starts: &[usize],
    expanded: impl Fn(usize) -> bool,
    group_open: impl Fn(usize) -> bool,
    row: impl Fn(usize) -> Option<OutlinerRow>,
) -> Vec<TreeRow> {
    let mut out = vec![TreeRow::Root];
    // The depth below which rows are hidden by a collapsed ancestor, if any.
    let mut hidden_below: Option<u16> = None;
    let mut in_closed_group = false;
    let mut next_group = 0;
    let mut heading = |index: usize,
                       out: &mut Vec<TreeRow>,
                       hidden_below: &mut Option<u16>,
                       in_closed_group: &mut bool| {
        while next_group < starts.len() && starts[next_group] <= index {
            out.push(TreeRow::Collection(next_group));
            *hidden_below = None;
            *in_closed_group = !group_open(next_group);
            next_group += 1;
        }
    };
    for (index, depth) in depths.iter().enumerate() {
        heading(index, &mut out, &mut hidden_below, &mut in_closed_group);
        if in_closed_group {
            continue;
        }
        if let Some(limit) = hidden_below {
            if *depth > limit {
                continue;
            }
            hidden_below = None;
        }
        out.push(TreeRow::Object(index));
        if expanded(index) {
            if let Some(r) = row(index) {
                if r.data_name.is_some() {
                    out.push(TreeRow::Data(index));
                }
                for slot in 0..r.materials.len() {
                    out.push(TreeRow::Material(index, slot));
                }
                for bone in 0..r.bones.len() {
                    out.push(TreeRow::Bone(index, bone));
                }
            }
        } else {
            hidden_below = Some(*depth);
        }
    }
    heading(
        usize::MAX,
        &mut out,
        &mut hidden_below,
        &mut in_closed_group,
    );
    out
}

/// The collection the object at `index` is in, if it is in one: the last to
/// start at or before it. An empty one starts where the next does, and the
/// objects are the later one's.
fn group_of(groups: &[OutlinerGroup], index: usize) -> Option<&OutlinerGroup> {
    groups.iter().rev().find(|g| g.start <= index)
}

/// How a click was modified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickModifiers {
    /// Add to or remove from the selection.
    pub additive: bool,
    /// Select everything between the active row and this one.
    pub range: bool,
}

/// Works out the new selection from a click.
///
/// Returns `(objects, active)`. Pure, and over the row *order* rather than over
/// materialised rows: this is where selection bugs live — a range click that
/// forgets one end, an additive click that fails to toggle, an active object
/// left pointing at something no longer selected — and none of them need a row's
/// name or icon to reproduce.
pub fn resolve_click(
    order: &[u32],
    selected: &[u32],
    active: Option<u32>,
    clicked_index: usize,
    modifiers: ClickModifiers,
) -> (Vec<u32>, Option<u32>) {
    let Some(clicked) = order.get(clicked_index).copied() else {
        return (Vec::new(), None);
    };

    if modifiers.range {
        // From the active row to the clicked one, inclusive at both ends. With no
        // active row there is nothing to range *from*, so it degrades to a plain
        // click rather than selecting everything.
        let anchor = active
            .and_then(|a| order.iter().position(|id| *id == a))
            .unwrap_or(clicked_index);
        let (lo, hi) = if anchor <= clicked_index {
            (anchor, clicked_index)
        } else {
            (clicked_index, anchor)
        };
        return (order[lo..=hi].to_vec(), Some(clicked));
    }

    if modifiers.additive {
        let mut objects = selected.to_vec();
        if let Some(pos) = objects.iter().position(|id| *id == clicked) {
            objects.remove(pos);
            // Deselecting the active row must move the active marker, or later
            // operators act on something the user cannot see is chosen.
            let active = objects.last().copied();
            return (objects, active);
        }
        objects.push(clicked);
        return (objects, Some(clicked));
    }

    (vec![clicked], Some(clicked))
}

/// Draws the outliner as a tree.
///
/// **Blender's shape.** A "Scene Collection" root, every object under it at
/// its hierarchy depth, and an expander on each that opens to show what the
/// object is made of — its mesh, light or camera, and the materials on the
/// mesh's slots. A collapsed parent hides its children. What a modeller comes
/// here to answer is "what is this thing, and what is on it", and a flat list
/// of names answered neither.
///
/// `order` is every object in hierarchy order; `row` materialises one by
/// position and is called for the rows on screen and for the objects that are
/// expanded. Which objects are expanded is the widget's own memory, kept in
/// egui's data by object key, so it survives the document changing.
#[allow(clippy::too_many_arguments)]
pub fn outliner(
    ui: &mut Ui,
    catalog: &Catalog,
    order: &[u32],
    depths: &[u16],
    groups: &[OutlinerGroup],
    selected: &[u32],
    active: Option<u32>,
    row: impl Fn(usize) -> Option<OutlinerRow>,
    queue: &mut CommandQueue,
) {
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    let expanded_id = ui.id().with("expanded");
    let mut expanded: std::collections::HashSet<u32> =
        ui.data(|d| d.get_temp(expanded_id)).unwrap_or_default();

    // A newly active object — picked in the viewport, most often — is shown
    // here: its parents opened, and the list scrolled to it when it is off
    // the screen. Without it, a part clicked in a robot of a hundred links
    // was somewhere in a tree of collapsed rows, and finding it was a hunt.
    let revealed_id = ui.id().with("revealed");
    let revealed: Option<u32> = ui.data(|d| d.get_temp(revealed_id)).flatten();
    let mut reveal: Option<usize> = None;
    let collapsed_groups_id = ui.id().with("collapsed-groups");
    let mut collapsed_groups: std::collections::HashSet<String> = ui
        .data(|d| d.get_temp(collapsed_groups_id))
        .unwrap_or_default();
    if active != revealed {
        ui.data_mut(|d| d.insert_temp(revealed_id, active));
        if let Some(index) = active.and_then(|a| order.iter().position(|k| *k == a)) {
            let mut opened = false;
            for above in ancestors_of(depths, index) {
                if let Some(key) = order.get(above) {
                    opened |= expanded.insert(*key);
                }
            }
            if opened {
                ui.data_mut(|d| d.insert_temp(expanded_id, expanded.clone()));
            }
            // And the collection it is in, folded away as a parent is.
            if let Some(group) = group_of(groups, index) {
                if collapsed_groups.remove(&group.name) {
                    let folded = collapsed_groups.clone();
                    ui.data_mut(|d| d.insert_temp(collapsed_groups_id, folded));
                }
            }
            reveal = Some(index);
        }
    }
    let starts: Vec<usize> = groups.iter().map(|g| g.start).collect();
    let rows = visible_rows_grouped_ext(
        depths,
        &starts,
        |index| order.get(index).is_some_and(|key| expanded.contains(key)),
        |g| {
            groups
                .get(g)
                .is_none_or(|grp| !collapsed_groups.contains(&grp.name))
        },
        &row,
    );
    let visible_order: Vec<u32> = rows
        .iter()
        .filter_map(|r| match r {
            TreeRow::Object(i) => order.get(*i).copied(),
            _ => None,
        })
        .collect();
    // As deep as the tree shown goes, so every name keeps its room.
    let deepest = rows
        .iter()
        .map(|r| match r {
            TreeRow::Object(i) => depths.get(*i).map_or(0.0, |d| *d as f32 + 1.0),
            TreeRow::Data(i) => depths.get(*i).map_or(0.0, |d| *d as f32 + 2.0),
            TreeRow::Material(i, _) | TreeRow::Bone(i, _) => {
                depths.get(*i).map_or(0.0, |d| *d as f32 + 3.0)
            }
            _ => 1.0,
        })
        .fold(1.0f32, f32::max);
    let fit = ((ui.available_width() - ROW_ROOM) / deepest).clamp(3.0, INDENT);
    let mut toggled: Option<u32> = None;
    let mut toggled_group: Option<String> = None;
    let mut expand_all: Option<bool> = None;
    // A name being typed, Blender's double-click: kept across frames until
    // Enter, a click away, or Escape.
    let rename_id = ui.id().with("renaming");
    let mut renaming: Option<Renaming> = ui.data(|d| d.get_temp(rename_id));

    // A scroll bar with room of its own, not one floating over the rows: the
    // eyes sit against the right edge, and a floating bar lay on top of them.
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
    // Scrolled to the revealed row only when it is not already in sight —
    // a row clicked here stays where it is under the pointer.
    let seen_id = ui.id().with("seen");
    let seen: Option<(usize, usize)> = ui.data(|d| d.get_temp(seen_id));
    let pitch = row_height + ui.spacing().item_spacing.y;
    let target = reveal.and_then(|index| rows.iter().position(|r| *r == TreeRow::Object(index)));
    // Near it first, by the rows' pitch, so it is laid out; then centred on
    // its own rectangle once it is drawn — rows are not all exactly a pitch
    // tall, and over hundreds of rows the estimate alone lands it at an edge.
    let pending_id = ui.id().with("reveal-pending");
    let mut pending: Option<u32> = ui.data(|d| d.get_temp(pending_id)).flatten();
    let mut area = egui::ScrollArea::vertical();
    if let Some(at) = target {
        let in_sight = seen.is_some_and(|(first, last)| at > first && at + 1 < last);
        if !in_sight {
            let half = ui.available_height() / 2.0;
            area = area.vertical_scroll_offset((at as f32 * pitch - half + pitch / 2.0).max(0.0));
            pending = active;
        }
    }
    let mut seen_now = None;
    area.auto_shrink([false, false])
        // Only the visible rows are laid out — and, because `row` is a function
        // rather than a slice, only the visible rows are *built*. The whole
        // point: a hundred thousand objects must cost the same as twenty.
        .show_rows(ui, row_height, rows.len(), |ui, visible| {
            seen_now = Some((visible.start, visible.end));
            for at in visible {
                match rows[at] {
                    TreeRow::Root => {
                        if let Some(dir) = draw_root(ui, catalog, queue) {
                            expand_all = Some(dir);
                        }
                    }
                    TreeRow::Collection(g) => {
                        if let Some(group) = groups.get(g) {
                            let group_open = !collapsed_groups.contains(&group.name);
                            let end = groups.get(g + 1).map_or(order.len(), |n| n.start);
                            let members = if group.fixed && group.start <= end && end <= order.len()
                            {
                                &order[group.start..end]
                            } else {
                                &[]
                            };
                            if draw_collection_row(
                                ui,
                                catalog,
                                group,
                                group_open,
                                fit,
                                members,
                                queue,
                                &mut renaming,
                            ) {
                                toggled_group = Some(group.name.clone());
                            }
                        }
                    }
                    TreeRow::Object(index) => {
                        let Some(data) = row(index) else { continue };
                        let open = expanded.contains(&data.id);
                        let vis_index = visible_order
                            .iter()
                            .position(|id| *id == data.id)
                            .unwrap_or(0);
                        let top = ui.cursor().min.y;
                        if draw_object_row(
                            ui,
                            catalog,
                            order,
                            depths,
                            &visible_order,
                            selected,
                            active,
                            index,
                            vis_index,
                            &data,
                            open,
                            fit,
                            queue,
                            &mut renaming,
                        ) {
                            toggled = Some(data.id);
                        }
                        if pending == Some(data.id) {
                            let rect = egui::Rect::from_x_y_ranges(
                                ui.max_rect().x_range(),
                                top..=ui.cursor().min.y,
                            );
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                            pending = None;
                        }
                    }
                    TreeRow::Data(index) => {
                        if let Some(data) = row(index) {
                            draw_data_row(ui, catalog, &data, fit, queue);
                        }
                    }
                    TreeRow::Material(index, slot) => {
                        if let Some(data) = row(index) {
                            draw_material_row(ui, &data, slot, fit, queue);
                        }
                    }
                    TreeRow::Bone(index, bone) => {
                        if let Some(data) = row(index) {
                            draw_bone_row(ui, &data, bone, fit, queue);
                        }
                    }
                }
            }
        });

    if let Some(range) = seen_now {
        ui.data_mut(|d| d.insert_temp(seen_id, range));
    }
    ui.data_mut(|d| d.insert_temp(pending_id, pending));
    ui.data_mut(|d| match renaming {
        Some(r) => {
            d.insert_temp(rename_id, r);
        }
        None => {
            d.remove::<Renaming>(rename_id);
        }
    });

    if let Some(expand) = expand_all {
        if expand {
            let mut set = expanded;
            for &id in order {
                set.insert(id);
            }
            ui.data_mut(|d| d.insert_temp(expanded_id, set));
            collapsed_groups.clear();
            ui.data_mut(|d| d.insert_temp(collapsed_groups_id, collapsed_groups));
        } else {
            ui.data_mut(|d| d.insert_temp(expanded_id, std::collections::HashSet::<u32>::new()));
            for grp in groups {
                collapsed_groups.insert(grp.name.clone());
            }
            ui.data_mut(|d| d.insert_temp(collapsed_groups_id, collapsed_groups));
        }
    } else {
        if let Some(key) = toggled {
            let mut set = expanded;
            if !set.remove(&key) {
                set.insert(key);
            }
            ui.data_mut(|d| d.insert_temp(expanded_id, set));
        }
        if let Some(name) = toggled_group {
            if !collapsed_groups.remove(&name) {
                collapsed_groups.insert(name);
            }
            ui.data_mut(|d| d.insert_temp(collapsed_groups_id, collapsed_groups));
        }
    }
}

/// The objects above the one at `index`, nearest first: each earlier row
/// shallower than the last found. Hierarchy order puts a parent before its
/// children, so walking back is walking up.
pub fn ancestors_of(depths: &[u16], index: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let Some(mut depth) = depths.get(index).copied() else {
        return out;
    };
    for i in (0..index).rev() {
        if depth == 0 {
            break;
        }
        if depths[i] < depth {
            out.push(i);
            depth = depths[i];
        }
    }
    out
}

/// Indentation per level of the tree, in points.
const INDENT: f32 = 14.0;

/// Room kept for a row's name, eye and expander, in points.
const ROW_ROOM: f32 = 170.0;

/// One or more object rows being dragged together, by their keys.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DraggedObjects(Vec<u32>);

/// Outlines a row something can be dropped on while a drag hovers it.
fn drop_highlight(ui: &Ui, response: &egui::Response) {
    if response.dnd_hover_payload::<DraggedObjects>().is_some() {
        highlight(ui, response);
    }
}

fn highlight(ui: &Ui, response: &egui::Response) {
    let theme = crate::theme::from_ui(ui);
    ui.painter().rect_stroke(
        response.rect.expand(1.0),
        2.0,
        egui::Stroke::new(1.5, theme.accent),
        egui::StrokeKind::Outside,
    );
}

/// What is being renamed in place, and the text typed so far.
#[derive(Clone, Debug, PartialEq)]
enum Renaming {
    Object(u32, String),
    /// By its current name, which is how the operators find a collection.
    Collection(String, String),
}

/// The field a name is typed into. `Some(true)` to keep what was typed —
/// Enter, or a click elsewhere, as Blender takes it — `Some(false)` on
/// Escape, `None` while typing.
fn rename_field(ui: &mut Ui, text: &mut String) -> Option<bool> {
    let w = (ui.available_width() - 8.0).max(60.0);
    let output = egui::TextEdit::singleline(text).desired_width(w).show(ui);
    let response = output.response;
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        return Some(false);
    }
    if response.lost_focus() {
        return Some(true);
    }
    if !response.has_focus() {
        response.request_focus();
        let mut state = output.state;
        let len = text.chars().count();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(len),
            )));
        state.store(ui.ctx(), response.id);
    }
    None
}

fn normalize_nonempty_name(raw: &str) -> Option<String> {
    let normalized = kreate_i18n::normalize(raw.trim());
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn draw_root(ui: &mut Ui, catalog: &Catalog, queue: &mut CommandQueue) -> Option<bool> {
    let mut expand_all = None;
    let row_resp = ui
        .horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            collection_icon(ui, rect);
            ui.label(
                egui::RichText::new(catalog.format("outliner-scene-collection", TextKind::Ui, &[]))
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if root_icon_button(
                    ui,
                    catalog.format("outliner-new-collection", TextKind::Tooltip, &[]),
                    |p, c, ink| {
                        let s = 4.2;
                        let stroke = egui::Stroke::new(1.5, ink);
                        p.line_segment(
                            [egui::pos2(c.x - s, c.y), egui::pos2(c.x + s, c.y)],
                            stroke,
                        );
                        p.line_segment(
                            [egui::pos2(c.x, c.y - s), egui::pos2(c.x, c.y + s)],
                            stroke,
                        );
                    },
                )
                .clicked()
                {
                    queue.push(Command::RunOperator {
                        op_id: "collection.add".into(),
                        params: kreate_reflect::PropertyMap::new(),
                    });
                }
                if root_icon_button(
                    ui,
                    catalog.format("outliner-collapse-all", TextKind::Tooltip, &[]),
                    |p, c, ink| {
                        let s = 3.2;
                        p.add(egui::Shape::convex_polygon(
                            vec![
                                egui::Pos2::new(c.x - s * 0.5, c.y - s),
                                egui::Pos2::new(c.x - s * 0.5, c.y + s),
                                egui::Pos2::new(c.x + s * 0.65, c.y),
                            ],
                            ink,
                            egui::Stroke::NONE,
                        ));
                    },
                )
                .clicked()
                {
                    expand_all = Some(false);
                }
                if root_icon_button(
                    ui,
                    catalog.format("outliner-expand-all", TextKind::Tooltip, &[]),
                    |p, c, ink| {
                        let s = 3.2;
                        p.add(egui::Shape::convex_polygon(
                            vec![
                                egui::Pos2::new(c.x - s, c.y - s * 0.5),
                                egui::Pos2::new(c.x + s, c.y - s * 0.5),
                                egui::Pos2::new(c.x, c.y + s * 0.65),
                            ],
                            ink,
                            egui::Stroke::NONE,
                        ));
                    },
                )
                .clicked()
                {
                    expand_all = Some(true);
                }
            });
        })
        .response;
    drop_highlight(ui, &row_resp);
    if let Some(dragged) = row_resp.dnd_release_payload::<DraggedObjects>() {
        for id in &dragged.0 {
            queue.push(Command::MoveObjectToCollection {
                object: *id,
                collection: String::new(),
            });
        }
    }
    expand_all
}

/// A collection's heading: its chevron, its icon, its name, and its eye.
#[allow(clippy::too_many_arguments)]
fn draw_collection_row(
    ui: &mut Ui,
    catalog: &Catalog,
    group: &OutlinerGroup,
    open: bool,
    indent_px: f32,
    fixed_members: &[u32],
    queue: &mut CommandQueue,
    renaming: &mut Option<Renaming>,
) -> bool {
    let mut toggled = false;
    let row_resp = ui
        .horizontal(|ui| {
            ui.add_space(indent_px.max(12.0) - 12.0);
            let (chevron, chev_resp) =
                ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::click());
            paint_chevron(ui, chevron, open, chev_resp.hovered());
            if chev_resp.clicked() {
                toggled = true;
            }
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            collection_icon(ui, rect);
            if group.fixed {
                ui.label(egui::RichText::new(&group.name).weak());
            } else {
                let typing = match renaming {
                    Some(Renaming::Collection(name, text)) if *name == group.name => Some(text),
                    _ => None,
                };
                if let Some(text) = typing {
                    if let Some(keep) = rename_field(ui, text) {
                        if keep {
                            if let Some(clean) = normalize_nonempty_name(text) {
                                let mut params = kreate_reflect::PropertyMap::new();
                                params.set(
                                    "name",
                                    kreate_reflect::PropertyValue::Text(group.name.clone()),
                                );
                                params.set("new_name", kreate_reflect::PropertyValue::Text(clean));
                                queue.push(Command::RunOperator {
                                    op_id: "collection.rename".into(),
                                    params,
                                });
                            }
                        }
                        *renaming = None;
                    }
                } else {
                    let mut label = egui::RichText::new(&group.name);
                    if group.hidden {
                        label = label.weak();
                    }
                    let response = ui.add(
                        egui::Label::new(label)
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    let response = response.on_hover_text(&group.name);
                    if response.double_clicked() {
                        *renaming =
                            Some(Renaming::Collection(group.name.clone(), group.name.clone()));
                    }
                    // Blender's right-click on a collection: rename it, or take it
                    // away and leave what was in it in the scene.
                    response.context_menu(|ui| {
                        crate::context_menu::style_menu_popup(ui, false);
                        let rename_lbl = catalog.format("outliner-rename", TextKind::Ui, &[]);
                        if crate::context_menu::menu_row(ui, &rename_lbl, "", true, true).clicked()
                        {
                            *renaming =
                                Some(Renaming::Collection(group.name.clone(), group.name.clone()));
                            ui.close();
                        }
                        let remove_lbl =
                            catalog.format("outliner-remove-collection", TextKind::Ui, &[]);
                        if crate::context_menu::menu_row(ui, &remove_lbl, "", true, true).clicked()
                        {
                            let mut params = kreate_reflect::PropertyMap::new();
                            params.set(
                                "name",
                                kreate_reflect::PropertyValue::Text(group.name.clone()),
                            );
                            queue.push(Command::RunOperator {
                                op_id: "collection.remove".into(),
                                params,
                            });
                            ui.close();
                        }
                    });
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (eye, response) =
                    ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::click());
                eye_icon(ui, eye, !group.hidden, response.hovered());
                let response = response.on_hover_text(catalog.format(
                    if group.hidden {
                        "outliner-show"
                    } else {
                        "outliner-hide"
                    },
                    TextKind::Tooltip,
                    &[],
                ));
                if response.clicked() {
                    if group.fixed {
                        let visible = group.hidden;
                        for &id in fixed_members {
                            queue.push(Command::SetVisible {
                                object: id,
                                visible,
                            });
                        }
                    } else {
                        let mut params = kreate_reflect::PropertyMap::new();
                        params.set(
                            "name",
                            kreate_reflect::PropertyValue::Text(group.name.clone()),
                        );
                        params.set("visible", kreate_reflect::PropertyValue::Bool(group.hidden));
                        queue.push(Command::RunOperator {
                            op_id: "collection.set_visible".into(),
                            params,
                        });
                    }
                }
            });
        })
        .response;
    if !group.fixed {
        drop_highlight(ui, &row_resp);
        if let Some(dragged) = row_resp.dnd_release_payload::<DraggedObjects>() {
            for id in &dragged.0 {
                queue.push(Command::MoveObjectToCollection {
                    object: *id,
                    collection: group.name.clone(),
                });
            }
        }
    }
    toggled
}

/// Draws one object's row. Returns whether its expander was clicked.
#[allow(clippy::too_many_arguments)]
fn draw_object_row(
    ui: &mut Ui,
    catalog: &Catalog,
    order: &[u32],
    depths: &[u16],
    visible_order: &[u32],
    selected: &[u32],
    active: Option<u32>,
    index: usize,
    vis_index: usize,
    row: &OutlinerRow,
    open: bool,
    indent_px: f32,
    queue: &mut CommandQueue,
    renaming: &mut Option<Renaming>,
) -> bool {
    let mut toggled = false;
    // The active or selected row: full-width selection wash painted behind the
    // row in a slot reserved before the widgets are laid out.
    let behind = ui.painter().add(egui::Shape::Noop);
    let mut name_hovered = false;
    let drawn = ui.horizontal(|ui| {
        ui.add_space(indent_px * (row.depth as f32 + 1.0));

        // The expander: a chevron when there is something to open, a gap the
        // same width when there is not, so the icons line up.
        let expandable = row.has_children || row.data_name.is_some();
        let (chevron, response) =
            ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::click());
        if expandable {
            paint_chevron(ui, chevron, open, response.hovered());
            if response.clicked() {
                toggled = true;
            }
        }

        // A drawn icon for what the object is, the way Blender's tree says
        // mesh, light or camera before the name does.
        let (icon_rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
        object_icon(ui, row.kind, icon_rect, row.shown);
        ui.interact(
            icon_rect,
            ui.id().with(("kind", row.id)),
            egui::Sense::hover(),
        )
        .on_hover_text(catalog.format(row.kind.i18n_key(), TextKind::Tooltip, &[]));

        let mut label = egui::RichText::new(&row.name);
        if row.active {
            label = label.strong();
        }
        if !row.shown {
            label = label.weak();
        }

        let typing = match renaming {
            Some(Renaming::Object(id, text)) if *id == row.id => Some(text),
            _ => None,
        };
        if let Some(text) = typing {
            if let Some(keep) = rename_field(ui, text) {
                if keep {
                    if let Some(clean) = normalize_nonempty_name(text) {
                        // The rename acts on the active object, which the click
                        // that began this made this one — and which something
                        // else may have changed while the name was typed: an
                        // undo, a script, the assistant.
                        if !row.active {
                            queue.push(Command::SetSelection {
                                objects: vec![row.id],
                                active: Some(row.id),
                            });
                        }
                        let mut params = kreate_reflect::PropertyMap::new();
                        params.set("name", kreate_reflect::PropertyValue::Text(clean));
                        queue.push(Command::RunOperator {
                            op_id: "object.rename".into(),
                            params,
                        });
                    }
                }
                *renaming = None;
            }
        } else {
            let badge_reserve = if row.mesh_users > 1 { 34.0 } else { 0.0 }
                + if row.active_camera { 38.0 } else { 0.0 };
            let name_w = (ui.available_width() - 24.0 - badge_reserve).max(40.0);
            let (hit_rect, response) =
                ui.allocate_exact_size(egui::vec2(name_w, 18.0), egui::Sense::click_and_drag());
            if ui.is_rect_visible(hit_rect) {
                let galley = egui::WidgetText::from(label).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    hit_rect.width(),
                    egui::TextStyle::Body,
                );
                let text_pos = egui::pos2(
                    hit_rect.left() + 2.0,
                    hit_rect.center().y - galley.size().y * 0.5,
                );
                ui.painter().with_clip_rect(hit_rect).galley(
                    text_pos,
                    galley,
                    ui.visuals().text_color(),
                );
            }
            let response = response.on_hover_text(&row.name);
            name_hovered = response.hovered();
            // Drag the name onto another to parent it there, or onto a
            // collection's heading to move it in — Blender's outliner.
            // Dragging any selected item carries the whole multi-selection.
            if response.drag_started() {
                let payload = if row.selected && selected.len() > 1 {
                    DraggedObjects(selected.to_vec())
                } else {
                    DraggedObjects(vec![row.id])
                };
                response.dnd_set_drag_payload(payload);
            }
            if response.clicked() {
                let modifiers = ui.input(|i| ClickModifiers {
                    additive: i.modifiers.ctrl || i.modifiers.command,
                    range: i.modifiers.shift,
                });
                let (objects, active) =
                    resolve_click(visible_order, selected, active, vis_index, modifiers);
                queue.push(Command::SetSelection { objects, active });
            }
            // Blender's double-click: rename in place. Framing it is the
            // numpad's full stop.
            if response.double_clicked() {
                queue.push(Command::SetSelection {
                    objects: vec![row.id],
                    active: Some(row.id),
                });
                *renaming = Some(Renaming::Object(row.id, row.name.clone()));
            }
            response.context_menu(|ui| {
                crate::context_menu::style_menu_popup(ui, false);
                let select_target = |queue: &mut CommandQueue| {
                    if !row.selected {
                        queue.push(Command::SetSelection {
                            objects: vec![row.id],
                            active: Some(row.id),
                        });
                    }
                };
                let rename_lbl = catalog.format("outliner-rename", TextKind::Ui, &[]);
                if crate::context_menu::menu_row(ui, &rename_lbl, "", true, true).clicked() {
                    queue.push(Command::SetSelection {
                        objects: vec![row.id],
                        active: Some(row.id),
                    });
                    *renaming = Some(Renaming::Object(row.id, row.name.clone()));
                    ui.close();
                }
                let frame_lbl = catalog.format("outliner-frame", TextKind::Ui, &[]);
                if crate::context_menu::menu_row(ui, &frame_lbl, "", true, true).clicked() {
                    select_target(queue);
                    queue.push(Command::FrameSelection);
                    ui.close();
                }
                if row.has_children {
                    let hier_lbl = catalog.format("outliner-select-hierarchy", TextKind::Ui, &[]);
                    if crate::context_menu::menu_row(ui, &hier_lbl, "", true, true).clicked() {
                        let base = depths.get(index).copied().unwrap_or(0);
                        let mut subtree = vec![row.id];
                        for (j, d) in depths.iter().enumerate().skip(index + 1) {
                            if *d <= base {
                                break;
                            }
                            if let Some(id) = order.get(j) {
                                subtree.push(*id);
                            }
                        }
                        queue.push(Command::SetSelection {
                            objects: subtree,
                            active: Some(row.id),
                        });
                        ui.close();
                    }
                }
                if row.has_parent || row.depth > 0 {
                    let clear_lbl = catalog.format("outliner-clear-parent", TextKind::Ui, &[]);
                    if crate::context_menu::menu_row(ui, &clear_lbl, "", true, true).clicked() {
                        select_target(queue);
                        let mut params = kreate_reflect::PropertyMap::new();
                        params.set("clear", kreate_reflect::PropertyValue::Bool(true));
                        queue.push(Command::RunOperator {
                            op_id: "object.parent".into(),
                            params,
                        });
                        ui.close();
                    }
                }
                if matches!(row.kind, RowKind::Camera) {
                    crate::context_menu::menu_separator(ui);
                    let set_active_lbl =
                        catalog.format("view-camera-set-active", TextKind::Ui, &[]);
                    if crate::context_menu::menu_row(
                        ui,
                        &set_active_lbl,
                        "",
                        !row.active_camera,
                        true,
                    )
                    .clicked()
                    {
                        let mut params = kreate_reflect::PropertyMap::new();
                        params.set(
                            "camera",
                            kreate_reflect::PropertyValue::Text(row.name.clone()),
                        );
                        params.set("clear_markers", kreate_reflect::PropertyValue::Bool(true));
                        queue.push(Command::RunOperator {
                            op_id: "scene.camera_set".into(),
                            params,
                        });
                        ui.close();
                    }
                    let look_lbl = catalog.format("camera-look-through", TextKind::Ui, &[]);
                    if crate::context_menu::menu_row(ui, &look_lbl, "", true, true).clicked() {
                        queue.push(Command::SetSelection {
                            objects: vec![row.id],
                            active: Some(row.id),
                        });
                        queue.push(Command::Dispatch {
                            op_id: "view.camera_set_active".into(),
                            params: kreate_reflect::PropertyMap::new(),
                        });
                        ui.close();
                    }
                }
                crate::context_menu::menu_separator(ui);
                let dup_lbl = catalog.format("outliner-duplicate", TextKind::Ui, &[]);
                if crate::context_menu::menu_row(ui, &dup_lbl, "", true, true).clicked() {
                    select_target(queue);
                    queue.push(Command::RunOperator {
                        op_id: "object.duplicate".into(),
                        params: kreate_reflect::PropertyMap::new(),
                    });
                    ui.close();
                }
                let del_lbl = catalog.format("outliner-delete", TextKind::Ui, &[]);
                if crate::context_menu::menu_row(ui, &del_lbl, "", true, true).clicked() {
                    select_target(queue);
                    queue.push(Command::RunOperator {
                        op_id: "object.delete".into(),
                        params: kreate_reflect::PropertyMap::new(),
                    });
                    ui.close();
                }
            });
        }

        // Active scene/render camera badge.
        if row.active_camera {
            let theme = crate::theme::from_ui(ui);
            let badge = catalog.format("camera-active-badge", TextKind::Ui, &[]);
            egui::Frame::new()
                .fill(theme.accent_wash)
                .stroke(egui::Stroke::new(1.0, theme.accent.gamma_multiply(0.75)))
                .corner_radius(3)
                .inner_margin(egui::Margin::symmetric(4, 0))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(badge)
                            .monospace()
                            .size(9.5)
                            .strong()
                            .color(theme.accent),
                    )
                    .on_hover_text(catalog.format(
                        "camera-active-badge-hint",
                        TextKind::Tooltip,
                        &[],
                    ));
                });
        }

        // A shared mesh is worth flagging in place: editing it changes every
        // user, and a user who does not know that reads the result as a bug.
        if row.mesh_users > 1 {
            let theme = crate::theme::from_ui(ui);
            egui::Frame::new()
                .fill(theme.sunken)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .corner_radius(3)
                .inner_margin(egui::Margin::symmetric(4, 0))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(format!("\u{00D7}{}", row.mesh_users))
                            .monospace()
                            .size(10.5)
                            .color(theme.text_dim),
                    )
                    .on_hover_text(catalog.format(
                        "outliner-shared-mesh",
                        TextKind::Tooltip,
                        &[("count", &row.mesh_users.to_string())],
                    ));
                });
        }

        // The eye, against the right edge where Blender keeps it. On the row
        // and not on the selection: hiding acts on what is in the way.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (eye, response) =
                ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::click());
            eye_icon(ui, eye, row.visible, response.hovered());
            let response = response.on_hover_text(catalog.format(
                if row.visible {
                    "outliner-hide"
                } else {
                    "outliner-show"
                },
                TextKind::Tooltip,
                &[],
            ));
            if response.clicked() {
                queue.push(Command::SetVisible {
                    object: row.id,
                    visible: !row.visible,
                });
            }
        });
    });
    drop_highlight(ui, &drawn.response);
    if let Some(dragged) = drawn.response.dnd_release_payload::<DraggedObjects>() {
        for id in &dragged.0 {
            if *id != row.id {
                queue.push(Command::ParentObject {
                    child: *id,
                    parent: row.id,
                });
            }
        }
    }
    // A material out of the Materials window, on what can have one.
    if matches!(row.kind, RowKind::Mesh { .. }) {
        if drawn
            .response
            .dnd_hover_payload::<DraggedMaterial>()
            .is_some()
        {
            highlight(ui, &drawn.response);
        }
        if drawn
            .response
            .dnd_release_payload::<DraggedMaterial>()
            .is_some()
        {
            queue.push(Command::MaterialOnto { object: row.id });
        }
    }
    let full_rect =
        egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), drawn.response.rect.y_range());
    let theme = crate::theme::from_ui(ui);
    if row.active {
        let edge = egui::Rect::from_min_max(
            egui::pos2(full_rect.min.x, full_rect.min.y + 2.5),
            egui::pos2(full_rect.min.x + 2.5, full_rect.max.y - 2.5),
        );
        ui.painter().set(
            behind,
            egui::Shape::Vec(vec![
                egui::Shape::rect_filled(full_rect, 4.0, theme.accent_wash),
                egui::Shape::rect_filled(edge, 1.2, theme.accent),
            ]),
        );
    } else if row.selected {
        let edge = egui::Rect::from_min_max(
            egui::pos2(full_rect.min.x, full_rect.min.y + 3.0),
            egui::pos2(full_rect.min.x + 2.0, full_rect.max.y - 3.0),
        );
        ui.painter().set(
            behind,
            egui::Shape::Vec(vec![
                egui::Shape::rect_filled(full_rect, 4.0, theme.accent_wash.gamma_multiply(0.6)),
                egui::Shape::rect_filled(edge, 1.0, theme.accent.gamma_multiply(0.55)),
            ]),
        );
    } else if drawn.response.hovered() || name_hovered {
        ui.painter().set(
            behind,
            egui::Shape::rect_filled(full_rect, 4.0, theme.raised.gamma_multiply(0.65)),
        );
    }
    if row.depth > 0 {
        paint_tree_guides(ui, full_rect, row.depth, indent_px);
    }
    toggled
}

/// The datablock under an expanded object: what it is made of.
fn draw_data_row(
    ui: &mut Ui,
    catalog: &Catalog,
    row: &OutlinerRow,
    indent_px: f32,
    queue: &mut CommandQueue,
) {
    let Some(name) = &row.data_name else { return };
    let resp = ui
        .horizontal(|ui| {
            ui.add_space(indent_px * (row.depth as f32 + 2.0) + 12.0);
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            object_icon(ui, row.kind, icon_rect, true);
            let text = match row.kind {
                RowKind::Mesh { verts, faces } => format!("{name}  {verts}v {faces}f"),
                _ => name.clone(),
            };
            let tip = format!(
                "{text}\n{}",
                catalog.format(row.kind.i18n_key(), TextKind::Tooltip, &[])
            );
            let label = ui
                .add(
                    egui::Label::new(egui::RichText::new(text).weak())
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip);
            if label.clicked() {
                queue.push(Command::InspectData { object: row.id });
            }
        })
        .response;
    let full_rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), resp.rect.y_range());
    paint_tree_guides(ui, full_rect, row.depth + 1, indent_px);
}

/// One material slot under an expanded object.
fn draw_material_row(
    ui: &mut Ui,
    row: &OutlinerRow,
    slot: usize,
    indent_px: f32,
    queue: &mut CommandQueue,
) {
    let Some(name) = row.materials.get(slot) else {
        return;
    };
    let resp = ui
        .horizontal(|ui| {
            ui.add_space(indent_px * (row.depth as f32 + 3.0) + 12.0);
            let theme = crate::theme::from_ui(ui);
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            // The material's sphere, the same mark the properties tab wears.
            ui.painter()
                .circle_filled(rect.center(), 4.0, theme.text_dim);
            let label = ui
                .add(
                    egui::Label::new(egui::RichText::new(name).weak())
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(name);
            if label.clicked() {
                queue.push(Command::InspectMaterial {
                    object: row.id,
                    slot: slot as u32,
                });
            }
        })
        .response;
    let full_rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), resp.rect.y_range());
    paint_tree_guides(ui, full_rect, row.depth + 2, indent_px);
}

/// One bone under an expanded armature. A click selects it, as a click on
/// the bone in the viewport would.
fn draw_bone_row(
    ui: &mut Ui,
    row: &OutlinerRow,
    bone: usize,
    indent_px: f32,
    queue: &mut CommandQueue,
) {
    let Some((name, depth, selected)) = row.bones.get(bone) else {
        return;
    };
    let behind = ui.painter().add(egui::Shape::Noop);
    let resp = ui
        .horizontal(|ui| {
            ui.add_space(indent_px * (row.depth as f32 + 3.0 + *depth as f32) + 12.0);
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
            object_icon(ui, RowKind::Armature, rect, true);
            if ui.add(egui::Button::new(name).frame(false)).clicked() {
                let extend = ui.input(|i| i.modifiers.shift);
                queue.push(crate::Command::SelectBone {
                    object: row.id,
                    bone: name.clone(),
                    extend,
                });
            }
        })
        .response;
    let full_rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), resp.rect.y_range());
    if *selected {
        let theme = crate::theme::from_ui(ui);
        ui.painter().set(
            behind,
            egui::Shape::rect_filled(full_rect, 4.0, theme.accent_wash),
        );
    }
    paint_tree_guides(ui, full_rect, row.depth + 2 + *depth, indent_px);
}

/// Compact vector icon button used in the outliner Scene Collection root row.
fn root_icon_button(
    ui: &mut Ui,
    tip: String,
    paint: impl FnOnce(&egui::Painter, egui::Pos2, egui::Color32),
) -> egui::Response {
    let theme = crate::theme::from_ui(ui);
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter().rect_filled(rect, 4.0, theme.raised);
        }
        let ink = if response.hovered() {
            theme.text
        } else {
            theme.text_dim
        };
        paint(ui.painter(), rect.center(), ink);
    }
    response.on_hover_text(tip)
}

/// Subtle vertical hierarchy guide lines aligned under each ancestor indent level.
fn paint_tree_guides(ui: &Ui, row_rect: egui::Rect, levels: usize, step: f32) {
    let theme = crate::theme::from_ui(ui);
    let stroke = egui::Stroke::new(1.0, theme.border.gamma_multiply(0.85));
    let painter = ui.painter();
    for d in 1..=levels {
        let x = (row_rect.min.x + step * (d as f32) + 6.0).round();
        if x < row_rect.max.x - 16.0 {
            painter.line_segment(
                [
                    egui::pos2(x, row_rect.top()),
                    egui::pos2(x, row_rect.bottom()),
                ],
                stroke,
            );
        }
    }
}

/// The expander: right when folded, down when open.
fn paint_chevron(ui: &Ui, rect: egui::Rect, open: bool, hovered: bool) {
    let theme = crate::theme::from_ui(ui);
    let ink = if hovered { theme.text } else { theme.text_dim };
    let c = rect.center();
    let s = 3.0;
    let points = if open {
        vec![
            egui::Pos2::new(c.x - s, c.y - s * 0.5),
            egui::Pos2::new(c.x + s, c.y - s * 0.5),
            egui::Pos2::new(c.x, c.y + s * 0.6),
        ]
    } else {
        vec![
            egui::Pos2::new(c.x - s * 0.5, c.y - s),
            egui::Pos2::new(c.x - s * 0.5, c.y + s),
            egui::Pos2::new(c.x + s * 0.6, c.y),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(points, ink, egui::Stroke::NONE));
}

/// Blender's collection icon: a box with a lid.
fn collection_icon(ui: &Ui, rect: egui::Rect) {
    let theme = crate::theme::from_ui(ui);
    let line = egui::Stroke::new(1.2, theme.text_dim);
    let body = egui::Rect::from_center_size(
        rect.center() + egui::Vec2::new(0.0, 1.5),
        egui::Vec2::new(11.0, 8.0),
    );
    ui.painter()
        .rect_stroke(body, 1.0, line, egui::StrokeKind::Middle);
    ui.painter().line_segment(
        [
            egui::Pos2::new(body.min.x - 1.0, body.min.y),
            egui::Pos2::new(body.max.x + 1.0, body.min.y),
        ],
        line,
    );
}

/// The icon for what an object is.
pub(crate) fn object_icon(ui: &Ui, kind: RowKind, rect: egui::Rect, visible: bool) {
    let theme = crate::theme::from_ui(ui);
    let ink = if !visible {
        theme.text_faint
    } else {
        match kind {
            RowKind::Mesh { .. } => {
                if theme.dark() {
                    egui::Color32::from_rgb(138, 196, 212)
                } else {
                    egui::Color32::from_rgb(38, 114, 136)
                }
            }
            RowKind::Light => {
                if theme.dark() {
                    egui::Color32::from_rgb(232, 192, 92)
                } else {
                    egui::Color32::from_rgb(168, 116, 16)
                }
            }
            RowKind::Camera => theme.info,
            RowKind::Armature => {
                if theme.dark() {
                    egui::Color32::from_rgb(112, 204, 168)
                } else {
                    egui::Color32::from_rgb(30, 128, 92)
                }
            }
            RowKind::Empty => theme.text_dim,
        }
    };
    let p = ui.painter();
    let c = rect.center();
    let s = rect.width() * 0.34;
    let line = egui::Stroke::new(1.2, ink);
    match kind {
        // A cube in isometric outline: three visible faces.
        RowKind::Mesh { .. } => {
            let top = egui::Pos2::new(c.x, c.y - s);
            let left = egui::Pos2::new(c.x - s, c.y - s * 0.5);
            let right = egui::Pos2::new(c.x + s, c.y - s * 0.5);
            let bottom = egui::Pos2::new(c.x, c.y + s);
            let bl = egui::Pos2::new(c.x - s, c.y + s * 0.5);
            let br = egui::Pos2::new(c.x + s, c.y + s * 0.5);
            p.add(egui::Shape::closed_line(
                vec![top, right, br, bottom, bl, left],
                line,
            ));
            p.line_segment([left, c], line);
            p.line_segment([right, c], line);
            p.line_segment([c, bottom], line);
        }
        // A bulb: a circle on a short base.
        RowKind::Light => {
            p.circle_stroke(egui::Pos2::new(c.x, c.y - s * 0.25), s * 0.8, line);
            p.line_segment(
                [
                    egui::Pos2::new(c.x - s * 0.35, c.y + s * 0.75),
                    egui::Pos2::new(c.x + s * 0.35, c.y + s * 0.75),
                ],
                line,
            );
            p.line_segment(
                [
                    egui::Pos2::new(c.x - s * 0.25, c.y + s * 1.05),
                    egui::Pos2::new(c.x + s * 0.25, c.y + s * 1.05),
                ],
                line,
            );
        }
        // A camera: a body with a lens pointing right.
        RowKind::Camera => {
            let body = egui::Rect::from_center_size(
                egui::Pos2::new(c.x - s * 0.25, c.y),
                egui::Vec2::new(s * 1.5, s * 1.2),
            );
            p.rect_stroke(body, 1.0, line, egui::StrokeKind::Middle);
            p.add(egui::Shape::convex_polygon(
                vec![
                    egui::Pos2::new(body.max.x, c.y - s * 0.35),
                    egui::Pos2::new(body.max.x + s * 0.7, c.y - s * 0.7),
                    egui::Pos2::new(body.max.x + s * 0.7, c.y + s * 0.7),
                    egui::Pos2::new(body.max.x, c.y + s * 0.35),
                ],
                egui::Color32::TRANSPARENT,
                line,
            ));
        }
        // A bone: Blender's octahedron, seen side on — a long thin diamond
        // leaning to the right.
        RowKind::Armature => {
            let head = egui::Pos2::new(c.x - s * 0.8, c.y + s * 0.8);
            let tail = egui::Pos2::new(c.x + s * 0.8, c.y - s * 0.8);
            // A quarter of the way up, a little either side of the axis.
            let waist = head + (tail - head) * 0.25;
            let side = egui::vec2(s * 0.3, s * 0.3);
            p.add(egui::Shape::closed_line(
                vec![head, waist + side, tail, waist - side],
                line,
            ));
        }
        // An empty: three axes from a point.
        RowKind::Empty => {
            p.line_segment(
                [egui::Pos2::new(c.x - s, c.y), egui::Pos2::new(c.x + s, c.y)],
                line,
            );
            p.line_segment(
                [egui::Pos2::new(c.x, c.y - s), egui::Pos2::new(c.x, c.y + s)],
                line,
            );
        }
    }
}

/// The eye that says whether an object is shown, open or shut.
pub fn eye_icon(ui: &Ui, rect: egui::Rect, open: bool, hovered: bool) {
    let theme = crate::theme::from_ui(ui);
    let ink = match (open, hovered) {
        (true, _) => theme.text_dim,
        (false, true) => theme.text_dim,
        (false, false) => theme.text_faint,
    };
    let p = ui.painter();
    let c = rect.center();
    let w = rect.width() * 0.36;
    let h = rect.height() * 0.22;
    let line = egui::Stroke::new(1.2, ink);
    // The lid: two arcs meeting at the corners.
    let upper: Vec<egui::Pos2> = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let x = c.x - w + 2.0 * w * t;
            let y = c.y - h * (1.0 - (2.0 * t - 1.0).powi(2));
            egui::Pos2::new(x, y)
        })
        .collect();
    p.add(egui::Shape::line(upper, line));
    if open {
        let lower: Vec<egui::Pos2> = (0..=12)
            .map(|i| {
                let t = i as f32 / 12.0;
                let x = c.x - w + 2.0 * w * t;
                let y = c.y + h * (1.0 - (2.0 * t - 1.0).powi(2));
                egui::Pos2::new(x, y)
            })
            .collect();
        p.add(egui::Shape::line(lower, line));
        p.circle_filled(c, h * 0.55, ink);
    } else {
        // Shut: the lid alone, with lashes, which is how a closed eye reads
        // at sixteen pixels.
        for dx in [-0.6f32, 0.0, 0.6] {
            let x = c.x + dx * w;
            p.line_segment(
                [
                    egui::Pos2::new(x, c.y - h * 0.2),
                    egui::Pos2::new(x + dx * 1.5, c.y + h * 0.9),
                ],
                line,
            );
        }
    }
}

/// A one-line summary of a row, for the status bar.
pub fn summarise(catalog: &Catalog, row: &OutlinerRow) -> String {
    match row.kind {
        RowKind::Mesh { verts, faces } => catalog.format(
            "outliner-mesh-summary",
            TextKind::Ui,
            &[
                ("name", &row.name),
                ("verts", &verts.to_string()),
                ("faces", &faces.to_string()),
            ],
        ),
        other => catalog.format(other.i18n_key(), TextKind::Ui, &[("name", &row.name)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(n: u32) -> Vec<u32> {
        (0..n).collect()
    }

    fn plain() -> ClickModifiers {
        ClickModifiers {
            additive: false,
            range: false,
        }
    }
    fn additive() -> ClickModifiers {
        ClickModifiers {
            additive: true,
            range: false,
        }
    }
    fn range() -> ClickModifiers {
        ClickModifiers {
            additive: false,
            range: true,
        }
    }

    #[test]
    fn a_plain_click_selects_only_that_row() {
        let (objects, active) = resolve_click(&order(5), &[0, 1, 2], Some(1), 3, plain());
        assert_eq!(objects, vec![3]);
        assert_eq!(active, Some(3));
    }

    #[test]
    fn an_additive_click_adds_to_the_selection() {
        let (objects, active) = resolve_click(&order(5), &[1], Some(1), 3, additive());
        assert_eq!(objects, vec![1, 3]);
        assert_eq!(active, Some(3));
    }

    #[test]
    fn an_additive_click_on_a_selected_row_removes_it() {
        let (objects, _) = resolve_click(&order(5), &[1, 3], Some(3), 3, additive());
        assert_eq!(objects, vec![1]);
    }

    #[test]
    fn deselecting_the_active_row_moves_the_active_marker() {
        // Otherwise later operators act on something the user cannot see is
        // chosen.
        let (objects, active) = resolve_click(&order(5), &[1, 3], Some(3), 3, additive());
        assert_eq!(active, Some(1));
        assert!(objects.contains(&1));
    }

    #[test]
    fn a_range_click_includes_both_ends() {
        let (objects, active) = resolve_click(&order(6), &[1], Some(1), 4, range());
        assert_eq!(objects, vec![1, 2, 3, 4]);
        assert_eq!(active, Some(4));
    }

    #[test]
    fn a_range_click_works_upward_too() {
        let (objects, _) = resolve_click(&order(6), &[4], Some(4), 1, range());
        assert_eq!(objects, vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_range_click_with_no_anchor_degrades_to_a_plain_click() {
        // Selecting everything would be a destructive surprise from a Shift the
        // user was holding for something else.
        let (objects, _) = resolve_click(&order(6), &[], None, 3, range());
        assert_eq!(objects, vec![3]);
    }

    #[test]
    fn a_range_click_whose_anchor_has_left_the_scene_degrades_too() {
        // The active object can be deleted between frames; ranging from an id
        // that is no longer in the order has no meaning.
        let (objects, _) = resolve_click(&order(6), &[], Some(99), 3, range());
        assert_eq!(objects, vec![3]);
    }

    #[test]
    fn a_click_outside_the_order_selects_nothing() {
        // A stale row index from a frame where the scene was larger.
        let (objects, active) = resolve_click(&order(3), &[1], Some(1), 7, plain());
        assert!(objects.is_empty());
        assert_eq!(active, None);
    }

    #[test]
    fn resolving_a_click_does_not_depend_on_row_contents() {
        // The reason this takes the order rather than materialised rows: at a
        // hundred thousand objects, building rows to answer a click is the same
        // mistake as building them to draw twenty.
        let big = order(100_000);
        let (objects, active) = resolve_click(&big, &[0], Some(0), 99_999, range());
        assert_eq!(objects.len(), 100_000);
        assert_eq!(active, Some(99_999));
    }

    // --- the tree ---------------------------------------------------------

    fn leaf(id: u32) -> OutlinerRow {
        OutlinerRow::new(id, "x", RowKind::Empty)
    }

    /// Draws three objects, the last two in the collection "Parts", and says
    /// which were drawn and what was asked for. `before` runs in the same
    /// interface first, to set what the widget remembers.
    fn drawn(
        ctx: &egui::Context,
        active: Option<u32>,
        events: Vec<egui::Event>,
        before: impl Fn(&mut Ui),
    ) -> (Vec<usize>, Vec<Command>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let parts = [OutlinerGroup {
            start: 1,
            name: "Parts".into(),
            hidden: false,
            fixed: false,
        }];
        let seen = std::cell::RefCell::new(Vec::new());
        let mut queue = CommandQueue::default();
        let _ = ctx.run_ui(raw, |ui| {
            seen.borrow_mut().clear();
            before(ui);
            outliner(
                ui,
                &Catalog::new(),
                &[10, 11, 12],
                &[0, 1, 1],
                &parts,
                &active.map_or(vec![], |a| vec![a]),
                active,
                |index| {
                    seen.borrow_mut().push(index);
                    let mut row = leaf(10 + index as u32);
                    row.active = active == Some(row.id);
                    Some(row)
                },
                &mut queue,
            );
        });
        (seen.into_inner(), queue.drain())
    }

    /// Picked in the viewport, an object in a folded collection is shown: the
    /// collection opens as a folded parent does, and can be folded again.
    #[test]
    fn a_newly_active_object_opens_its_collection() {
        let ctx = egui::Context::default();
        let fold = |ui: &mut Ui| {
            let id = ui.id().with("collapsed-groups");
            let folded = std::collections::HashSet::from(["Parts".to_string()]);
            ui.data_mut(|d| d.insert_temp(id, folded));
        };
        let (rows, _) = drawn(&ctx, None, vec![], fold);
        assert!(rows.contains(&0) && !rows.contains(&2), "{rows:?}");
        let (rows, _) = drawn(&ctx, Some(12), vec![], |_| {});
        assert!(rows.contains(&2), "{rows:?}");
        let (rows, _) = drawn(&ctx, Some(12), vec![], fold);
        assert!(!rows.contains(&2), "still active, not newly: {rows:?}");
    }

    /// A name typed for one object is that object's, whatever became active
    /// while it was typed.
    #[test]
    fn a_rename_names_the_object_it_was_begun_on() {
        let enter = || {
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]
        };
        let begin = |ui: &mut Ui| {
            let id = ui.id().with("renaming");
            ui.data_mut(|d| d.insert_temp(id, Renaming::Object(10, "Lid".into())));
        };
        for active in [12, 10] {
            let ctx = egui::Context::default();
            drawn(&ctx, Some(active), vec![], begin);
            drawn(&ctx, Some(active), vec![], |_| {});
            let (_, asked) = drawn(&ctx, Some(active), enter(), |_| {});
            let (selects, renames): (Vec<_>, Vec<_>) = asked
                .iter()
                .partition(|c| matches!(c, Command::SetSelection { .. }));
            assert!(
                matches!(renames[..], [Command::RunOperator { op_id, .. }] if op_id == "object.rename"),
                "{asked:?}"
            );
            if active == 10 {
                assert!(selects.is_empty(), "already the one: {asked:?}");
            } else {
                assert!(
                    matches!(
                        &asked[0],
                        Command::SetSelection {
                            active: Some(10),
                            ..
                        }
                    ),
                    "{asked:?}"
                );
            }
        }
    }

    #[test]
    fn the_tree_starts_with_the_scene_collection() {
        let rows = visible_rows(&[], |_| false, |_| None);
        assert_eq!(rows, vec![TreeRow::Root]);
    }

    #[test]
    fn the_ancestors_of_a_row_are_the_shallower_rows_before_it() {
        // 0
        //   1
        //     2
        //   3
        //     4
        //       5
        // 6
        let depths = [0, 1, 2, 1, 2, 3, 0];
        assert_eq!(ancestors_of(&depths, 5), vec![4, 3, 0]);
        assert_eq!(ancestors_of(&depths, 2), vec![1, 0]);
        assert!(ancestors_of(&depths, 6).is_empty());
        assert!(ancestors_of(&depths, 0).is_empty());
    }

    #[test]
    fn a_collapsed_parent_hides_everything_deeper_after_it() {
        // Parent at depth 0, two children at depth 1, a grandchild at 2, then a
        // sibling of the parent at depth 0 again.
        let depths = [0u16, 1, 2, 1, 0];
        let rows = visible_rows(&depths, |_| false, |i| Some(leaf(i as u32)));
        assert_eq!(
            rows,
            vec![TreeRow::Root, TreeRow::Object(0), TreeRow::Object(4)]
        );
    }

    #[test]
    fn a_collapsed_collection_hides_its_objects_but_keeps_its_heading() {
        let depths = [0u16, 0, 0, 0];
        let starts = [1usize, 3usize];
        let rows = visible_rows_grouped_ext(
            &depths,
            &starts,
            |_| false,
            |g| g != 0,
            |i| Some(leaf(i as u32)),
        );
        assert_eq!(
            rows,
            vec![
                TreeRow::Root,
                TreeRow::Object(0),
                TreeRow::Collection(0),
                TreeRow::Collection(1),
                TreeRow::Object(3),
            ]
        );
    }

    #[test]
    fn an_expanded_parent_shows_its_children_but_their_collapsed_children_stay_hidden() {
        let depths = [0u16, 1, 2, 1, 0];
        let rows = visible_rows(&depths, |i| i == 0, |i| Some(leaf(i as u32)));
        assert_eq!(
            rows,
            vec![
                TreeRow::Root,
                TreeRow::Object(0),
                TreeRow::Object(1),
                TreeRow::Object(3),
                TreeRow::Object(4),
            ],
            "the grandchild under the collapsed child must not show"
        );
    }

    #[test]
    fn an_expanded_armature_lists_its_bones_under_its_data() {
        let rows = visible_rows(
            &[0u16],
            |_| true,
            |_| {
                let mut r = OutlinerRow::new(9, "Rig", RowKind::Armature);
                r.data_name = Some("Arm".into());
                r.bones = vec![("Upper".into(), 0, false), ("Forearm".into(), 1, true)];
                Some(r)
            },
        );
        assert_eq!(
            rows,
            vec![
                TreeRow::Root,
                TreeRow::Object(0),
                TreeRow::Data(0),
                TreeRow::Bone(0, 0),
                TreeRow::Bone(0, 1)
            ]
        );
        // Folded, no bones.
        let rows = visible_rows(&[0u16], |_| false, |_| None);
        assert_eq!(rows, vec![TreeRow::Root, TreeRow::Object(0)]);
    }

    #[test]
    fn an_expanded_object_shows_what_it_is_made_of() {
        let depths = [0u16];
        let rows = visible_rows(
            &depths,
            |_| true,
            |_| {
                let mut r = OutlinerRow::new(7, "Cube", RowKind::Mesh { verts: 8, faces: 6 });
                r.data_name = Some("Cube".into());
                r.materials = vec!["Body".into(), "Trim".into()];
                Some(r)
            },
        );
        assert_eq!(
            rows,
            vec![
                TreeRow::Root,
                TreeRow::Object(0),
                TreeRow::Data(0),
                TreeRow::Material(0, 0),
                TreeRow::Material(0, 1),
            ]
        );
    }

    #[test]
    fn an_empty_has_no_data_row_even_when_expanded() {
        let rows = visible_rows(&[0u16], |_| true, |_| Some(leaf(1)));
        assert_eq!(rows, vec![TreeRow::Root, TreeRow::Object(0)]);
    }

    #[test]
    fn a_collection_heading_comes_before_its_objects_and_an_empty_one_still_shows() {
        // Objects 0 and 1 in the first collection, the second empty, 2 loose.
        let depths = [1u16, 1, 0];
        let rows = visible_rows_grouped(&depths, &[0, 2], |_| false, |_| None);
        assert_eq!(
            rows,
            vec![
                TreeRow::Root,
                TreeRow::Collection(0),
                TreeRow::Object(0),
                TreeRow::Object(1),
                TreeRow::Collection(1),
                TreeRow::Object(2),
            ]
        );
        // A collection with nothing after it at all.
        let rows = visible_rows_grouped(&[0u16], &[1], |_| false, |_| None);
        assert_eq!(
            rows,
            vec![TreeRow::Root, TreeRow::Object(0), TreeRow::Collection(0)]
        );
    }
}
