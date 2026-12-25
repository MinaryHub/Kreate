//! The shader editor: a material's graph as boxes and wires.
//!
//! Blender's node editor, for the graph `kreate-shader` compiles. Like every
//! other panel it changes nothing: it draws a [`GraphView`] and returns the
//! [`NodeEdit`]s the pointer asked for, and the application turns those into
//! the `node.*` operators — so an edit here undoes, replays and is scriptable
//! exactly as one made any other way.
//!
//! # What it knows
//!
//! Plain data: titles, positions, socket types, the values a node holds. Not a
//! `ShaderGraph` — this crate does not see the scene model, for the reason the
//! UV editor gives — and not node *kinds*. The application says what each box
//! is; the editor draws boxes.
//!
//! # A drag is one edit
//!
//! Moving nodes moves them on screen while the pointer is down and reports one
//! [`NodeEdit::Translate`] when it lets go, so a drag is one step in the
//! history rather than a step per frame. Values dragged in a field say whether
//! the pointer is still down, and the application folds those into one step
//! the way the properties panel folds a slider.
//!
//! # Layout is separate from drawing
//!
//! Where a socket sits and what the pointer is over are pure functions of the
//! view and the camera — [`socket_position`], [`hit_socket`], [`hit_node`] —
//! so "dropping a wire here connects that" is a unit test, not something only
//! a person with a mouse can check.

use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme;

/// What travels along a wire, for drawing and for refusing a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketType {
    Color,
    Scalar,
    Vector,
    /// A mesh, in a geometry node graph.
    Geometry,
}

impl SocketType {
    /// Blender's socket colours: yellow for colour, grey for a number, purple
    /// for a vector. Borrowed because a person who knows one node editor reads
    /// a wire's type by its colour before its label.
    pub fn color(self) -> Color32 {
        match self {
            SocketType::Color => Color32::from_rgb(0xc7, 0xc7, 0x29),
            SocketType::Scalar => Color32::from_rgb(0xa1, 0xa1, 0xa1),
            SocketType::Vector => Color32::from_rgb(0x63, 0x63, 0xc7),
            SocketType::Geometry => Color32::from_rgb(0x00, 0xd6, 0xa3),
        }
    }
}

/// A value a node holds, drawn as a control in its box.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldView {
    /// A colour, as a swatch shows it.
    Color { field: u32, swatch: [f32; 3] },
    /// A number, with the range its control drags over. `label` is drawn in
    /// the control when the field stands alone — a strength on its own row —
    /// and left empty when a socket's label already sits beside it.
    Value {
        field: u32,
        value: f32,
        min: f32,
        max: f32,
        label: String,
    },
    /// Which image a texture node reads; `None` is empty.
    Image { name: Option<String> },
    /// One of a list, by index: a Math node's operation.
    Choice {
        field: u32,
        value: u32,
        options: Vec<String>,
    },
}

/// One socket.
#[derive(Clone, Debug, PartialEq)]
pub struct SocketView {
    pub label: String,
    pub ty: SocketType,
    /// For an input: whether a wire feeds it. An unfed input shows its
    /// `default` instead, which is what the compiler uses in its place.
    pub connected: bool,
    pub default: Option<FieldView>,
}

/// One node.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeView {
    pub title: String,
    /// Graph units: where the box's top-left corner sits.
    pub position: [f32; 2],
    pub outputs: Vec<SocketView>,
    /// The node's own values, drawn between its outputs and its inputs.
    pub fields: Vec<FieldView>,
    pub inputs: Vec<SocketView>,
    /// What family the node is in, for the colour of its header.
    pub family: Family,
    /// Whether this node is muted (`M`): bypassed while keeping wires intact.
    pub muted: bool,
    /// Compact pass-through junction node (`Reroute`).
    pub is_reroute: bool,
    /// Non-interactive comment backdrop box (`Frame`): `(size, rgb_tint)`.
    pub frame: Option<([f32; 2], [f32; 3])>,
}

/// Blender's header colours, by what a node does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Input,
    Texture,
    Converter,
    Vector,
    Shader,
    Geometry,
    /// Nodes folded into one.
    Group,
}

impl Family {
    fn header(self) -> Color32 {
        match self {
            Family::Input => Color32::from_rgb(0x83, 0x31, 0x4a),
            Family::Texture => Color32::from_rgb(0xa8, 0x5a, 0x24),
            Family::Converter => Color32::from_rgb(0x24, 0x62, 0x83),
            Family::Vector => Color32::from_rgb(0x3c, 0x3c, 0x83),
            Family::Shader => Color32::from_rgb(0x2b, 0x65, 0x2b),
            Family::Geometry => Color32::from_rgb(0x1e, 0x6e, 0x5a),
            Family::Group => Color32::from_rgb(0x3b, 0x55, 0x2e),
        }
    }
}

/// A wire: `(node, output)` to `(node, input)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkView {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

/// Everything one frame draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphView {
    pub nodes: Vec<NodeView>,
    pub links: Vec<LinkView>,
    /// The document's images, `(uid, name)`, for a texture node's picker.
    pub images: Vec<(String, String)>,
    /// What the Add menu offers, in the order `node.add` numbers them.
    pub addable: Vec<String>,
}

/// What the pointer asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum NodeEdit {
    Translate {
        nodes: Vec<u32>,
        x: f32,
        y: f32,
    },
    Link {
        from_node: u32,
        from_socket: u32,
        to_node: u32,
        to_socket: u32,
    },
    Unlink {
        to_node: u32,
        to_socket: u32,
    },
    Add {
        kind: u32,
        x: f32,
        y: f32,
    },
    Remove {
        nodes: Vec<u32>,
    },
    /// `continuing` while the pointer that is changing it is still down.
    SetColor {
        node: u32,
        field: u32,
        swatch: [f32; 3],
        continuing: bool,
    },
    SetValue {
        node: u32,
        field: u32,
        value: f32,
        continuing: bool,
    },
    SetImage {
        node: u32,
        uid: String,
    },
    /// Ask for a file and put it in this texture node.
    OpenImage {
        node: u32,
    },
    /// Copies of these nodes, a little way off: Shift+D.
    Duplicate {
        nodes: Vec<u32>,
    },
    /// Remember these nodes for a paste: Ctrl+C.
    Copy {
        nodes: Vec<u32>,
    },
    /// Put the remembered nodes here, in graph units: Ctrl+V.
    Paste {
        x: f32,
        y: f32,
    },
    /// Fold these nodes into a group: Ctrl+G.
    Group {
        nodes: Vec<u32>,
    },
    /// Open these group nodes back up: Alt+G.
    Ungroup {
        nodes: Vec<u32>,
    },
    /// Toggle mute on these nodes: M.
    Mute {
        nodes: Vec<u32>,
    },
}

/// The editor's strings.
pub struct NodeText {
    /// Shown when there is no graph to edit, with what to do about it.
    pub no_graph: String,
    pub use_nodes: String,
    pub add: String,
    pub no_image: String,
    pub open_image: String,
}

/// Which end of a socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Output(usize, usize),
    Input(usize, usize),
}

/// What the pointer is doing.
#[derive(Clone, Debug, Default, PartialEq)]
enum Drag {
    #[default]
    None,
    /// Moving the selection; the offset is in graph units.
    Nodes {
        offset: Vec2,
    },
    /// A box drawn on the background, from where the press was.
    Box {
        from: Pos2,
    },
    /// A wire from `from` following the pointer. `detached` is the input it
    /// was picked up from, if it was lifted off one.
    Wire {
        from: End,
        detached: Option<(usize, usize)>,
    },
    /// Blender-style `Ctrl+Right-Drag` knife stroke that cuts every wire it crosses.
    CutWire {
        points: Vec<Pos2>,
    },
    Pan,
}

/// What the editor remembers between frames, per area.
#[derive(Clone, Debug)]
pub struct NodeEditorState {
    /// Where graph origin sits relative to the panel's centre, in points.
    pub pan: Vec2,
    pub zoom: f32,
    pub selected: Vec<usize>,
    drag: Drag,
    /// Where the Add menu was opened, in graph units.
    add_at: Option<Vec2>,
    add_filter: String,
    add_just_opened: bool,
    /// Whether the view has been framed on its graph yet.
    framed: bool,
    /// The panel's rect last frame, so the application can tell whether the
    /// pointer is over it.
    pub rect: Option<Rect>,
    /// Which graph this was last shown: see [`NodeEditorState::showing`].
    shown: u64,
    /// Whether the editor's host has no duplicate, group, copy or paste for
    /// its graph: the keys for them then do nothing, rather than emptying
    /// the selection for an edit nobody carries out.
    pub plain: bool,
}

impl NodeEditorState {
    /// Says which graph is about to be drawn, by any number that is its
    /// own. When it is another than last time, what was selected and how
    /// the view was framed are let go: they are by node number, and the
    /// same numbers in another graph are other nodes — X then removed
    /// nodes of a material nobody had touched.
    pub fn showing(&mut self, graph: u64) {
        if graph != self.shown {
            self.shown = graph;
            self.selected.clear();
            self.drag = Drag::None;
            self.add_at = None;
            self.add_filter.clear();
            self.add_just_opened = false;
            self.framed = false;
        }
    }
}

impl Default for NodeEditorState {
    fn default() -> Self {
        Self {
            pan: Vec2::ZERO,
            zoom: 1.0,
            selected: Vec::new(),
            drag: Drag::None,
            add_at: None,
            add_filter: String::new(),
            add_just_opened: false,
            framed: false,
            rect: None,
            shown: 0,
            plain: false,
        }
    }
}

// --- geometry ----------------------------------------------------------------

/// A node's width, in graph units.
pub const NODE_WIDTH: f32 = 180.0;
const HEADER: f32 = 24.0;
const ROW: f32 = 22.0;
const PAD: f32 = 6.0;
const SOCKET_RADIUS: f32 = 5.0;
const REROUTE_SIZE: f32 = 20.0;

/// Which row each part of a node sits on: outputs, then fields, then inputs.
fn rows(node: &NodeView) -> usize {
    node.outputs.len() + node.fields.len() + node.inputs.len()
}

/// A node's box, in graph units.
pub fn node_rect(node: &NodeView) -> Rect {
    if node.is_reroute {
        return Rect::from_min_size(
            Pos2::new(node.position[0], node.position[1]),
            Vec2::splat(REROUTE_SIZE),
        );
    }
    if let Some((sz, _)) = node.frame {
        let w = sz[0].max(120.0);
        let h = sz[1].max(80.0);
        return Rect::from_min_size(
            Pos2::new(node.position[0], node.position[1]),
            Vec2::new(w, h),
        );
    }
    let size = Vec2::new(NODE_WIDTH, HEADER + rows(node) as f32 * ROW + PAD);
    Rect::from_min_size(Pos2::new(node.position[0], node.position[1]), size)
}

/// The vertical middle of row `row`, in graph units from the box's top.
fn row_middle(row: usize) -> f32 {
    HEADER + (row as f32 + 0.5) * ROW
}

/// Where a socket sits, in graph units.
pub fn socket_position(view: &GraphView, end: End) -> Option<Pos2> {
    match end {
        End::Output(n, s) => {
            let node = view.nodes.get(n)?;
            (s < node.outputs.len()).then(|| {
                let r = node_rect(node);
                if node.is_reroute {
                    r.right_center()
                } else {
                    Pos2::new(r.max.x, r.min.y + row_middle(s))
                }
            })
        }
        End::Input(n, s) => {
            let node = view.nodes.get(n)?;
            (s < node.inputs.len()).then(|| {
                let r = node_rect(node);
                if node.is_reroute {
                    r.left_center()
                } else {
                    let row = node.outputs.len() + node.fields.len() + s;
                    Pos2::new(r.min.x, r.min.y + row_middle(row))
                }
            })
        }
    }
}

/// The camera: graph units to screen points and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub centre: Pos2,
    pub pan: Vec2,
    pub zoom: f32,
}

impl Camera {
    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        self.centre + (p.to_vec2() + self.pan) * self.zoom
    }
    pub fn to_graph(&self, p: Pos2) -> Pos2 {
        ((p - self.centre) / self.zoom - self.pan).to_pos2()
    }
    fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }
}

/// The socket under a screen point, if any. Generous on purpose: a socket is
/// a small target and missing it starts a node drag instead.
pub fn hit_socket(view: &GraphView, camera: &Camera, pointer: Pos2) -> Option<End> {
    let reach = (SOCKET_RADIUS * 2.2 * camera.zoom).max(8.0);
    let mut best: Option<(f32, End)> = None;
    for (n, node) in view.nodes.iter().enumerate() {
        let ends = (0..node.outputs.len())
            .map(move |s| End::Output(n, s))
            .chain((0..node.inputs.len()).map(move |s| End::Input(n, s)));
        for end in ends {
            let Some(at) = socket_position(view, end) else {
                continue;
            };
            let d = camera.to_screen(at).distance(pointer);
            if d <= reach && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, end));
            }
        }
    }
    best.map(|(_, end)| end)
}

/// The node under a screen point: regular/reroute nodes sit above Frame
/// backdrops, and within each layer the topmost (last drawn) wins.
pub fn hit_node(view: &GraphView, camera: &Camera, pointer: Pos2) -> Option<usize> {
    (0..view.nodes.len())
        .rev()
        .find(|n| {
            view.nodes[*n].frame.is_none()
                && camera.rect(node_rect(&view.nodes[*n])).contains(pointer)
        })
        .or_else(|| {
            (0..view.nodes.len()).rev().find(|n| {
                view.nodes[*n].frame.is_some()
                    && camera.rect(node_rect(&view.nodes[*n])).contains(pointer)
            })
        })
}

/// Whether a wire may be dropped from `a` onto `b`: an output onto an input
/// or the other way, of one type (or adapting a Reroute), between two
/// different nodes.
pub fn compatible(view: &GraphView, a: End, b: End) -> Option<(usize, usize, usize, usize)> {
    let (out, inp) = match (a, b) {
        (End::Output(on, os), End::Input(inn, is)) | (End::Input(inn, is), End::Output(on, os)) => {
            ((on, os), (inn, is))
        }
        _ => return None,
    };
    if out.0 == inp.0 {
        return None;
    }
    let from_node = view.nodes.get(out.0)?;
    let to_node = view.nodes.get(inp.0)?;
    let from = from_node.outputs.get(out.1)?;
    let to = to_node.inputs.get(inp.1)?;
    let reroute_adapts = to_node.is_reroute
        || (from_node.is_reroute && !from_node.inputs.first().is_some_and(|i| i.connected));
    (from.ty == to.ty || reroute_adapts).then_some((out.0, out.1, inp.0, inp.1))
}

/// The pan and zoom that fit every node in `size`.
pub fn frame(view: &GraphView, size: Vec2) -> (Vec2, f32) {
    let Some(bounds) = view.nodes.iter().map(node_rect).reduce(|a, b| a.union(b)) else {
        return (Vec2::ZERO, 1.0);
    };
    let margin = 40.0;
    let zoom = ((size.x - margin) / bounds.width())
        .min((size.y - margin) / bounds.height())
        .clamp(MIN_ZOOM, 1.0);
    (-bounds.center().to_vec2(), zoom)
}

const MIN_ZOOM: f32 = 0.4;
const MAX_ZOOM: f32 = 2.0;

// --- the panel ---------------------------------------------------------------

/// Draws the editor. `view` is `None` when the material has no graph, and the
/// panel offers to make one.
pub fn node_editor(
    ui: &mut Ui,
    view: Option<&GraphView>,
    state: &mut NodeEditorState,
    text: &NodeText,
    use_nodes: &mut bool,
) -> Vec<NodeEdit> {
    let mut out = Vec::new();
    let theme = theme::from_ui(ui);
    let rect = ui.available_rect_before_wrap();
    if rect.width() < 32.0 || rect.height() < 32.0 {
        return out;
    }
    state.rect = Some(rect);
    let background = ui.allocate_rect(rect, Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, theme.sunken);

    let Some(view) = view else {
        state.framed = false;
        let centre = rect.center();
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(Rect::from_center_size(centre, Vec2::new(260.0, 60.0))),
            |ui| {
                ui.vertical_centered(|ui| {
                    ui.weak(&text.no_graph);
                    if ui.button(&text.use_nodes).clicked() {
                        *use_nodes = true;
                    }
                });
            },
        );
        return out;
    };
    // Every node index the state holds must still name a node: the graph may
    // have lost some since last frame, by undo or by a script.
    state.selected.retain(|n| *n < view.nodes.len());

    if !state.framed {
        let (pan, zoom) = frame(view, rect.size());
        state.pan = pan;
        state.zoom = zoom;
        state.framed = true;
    }

    // Zoom about the pointer, pan with the middle button.
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
                let before = Camera {
                    centre: rect.center(),
                    pan: state.pan,
                    zoom: state.zoom,
                };
                let anchor = before.to_graph(pointer);
                state.zoom = (state.zoom * (1.0 + scroll * 0.0015)).clamp(MIN_ZOOM, MAX_ZOOM);
                let after = Camera {
                    centre: rect.center(),
                    pan: state.pan,
                    zoom: state.zoom,
                };
                // Keep the graph point under the pointer where it was.
                state.pan += after.to_graph(pointer) - anchor;
            }
        }
    }
    if background.dragged_by(egui::PointerButton::Middle) {
        state.pan += background.drag_delta() / state.zoom;
        state.drag = Drag::Pan;
    }

    let camera = Camera {
        centre: rect.center(),
        pan: state.pan,
        zoom: state.zoom,
    };
    draw_grid(&painter, rect, &camera, theme.base);

    // Where each node is drawn this frame: moved by a drag in progress.
    let offset = match state.drag {
        Drag::Nodes { offset } => offset,
        _ => Vec2::ZERO,
    };
    let shown = |n: usize| -> Vec2 {
        if state.selected.contains(&n) {
            offset
        } else {
            Vec2::ZERO
        }
    };

    // Frame comment backdrops sit behind wires and regular nodes.
    let pointer = ui.input(|i| i.pointer.interact_pos());
    for (n, node) in view.nodes.iter().enumerate() {
        if node.frame.is_some() {
            draw_frame_node(
                ui,
                &painter,
                view,
                n,
                node,
                &camera,
                shown(n),
                state,
                &theme,
                text,
                &mut out,
            );
        }
    }

    // Wires under the boxes.
    for link in &view.links {
        let (Some(a), Some(b)) = (
            socket_position(view, End::Output(link.from.0, link.from.1)),
            socket_position(view, End::Input(link.to.0, link.to.1)),
        ) else {
            continue;
        };
        let ty = view.nodes[link.from.0].outputs[link.from.1].ty;
        let picked_up = matches!(state.drag, Drag::Wire { detached: Some(d), .. } if d == link.to);
        if picked_up {
            continue;
        }
        wire(
            &painter,
            camera.to_screen(a + shown(link.from.0)),
            camera.to_screen(b + shown(link.to.0)),
            ty.color(),
            camera.zoom,
        );
    }

    // The boxes and reroute dots, and the controls inside them.
    for (n, node) in view.nodes.iter().enumerate() {
        if node.frame.is_some() {
            continue;
        }
        draw_node(
            ui,
            &painter,
            view,
            n,
            node,
            &camera,
            shown(n),
            state,
            &theme,
            text,
            &mut out,
        );
    }

    // A wire being dragged.
    if let Drag::Wire { from, .. } = state.drag {
        if let (Some(start), Some(p)) = (socket_position(view, from), pointer) {
            let ty = socket_type(view, from).unwrap_or(SocketType::Scalar);
            let start = camera.to_screen(start);
            let (a, b) = match from {
                End::Output(..) => (start, p),
                End::Input(..) => (p, start),
            };
            wire(&painter, a, b, ty.color(), camera.zoom);
        }
    }

    // --- the pointer ---------------------------------------------------------
    let press = ui.input(|i| i.pointer.primary_pressed());
    let release = ui.input(|i| i.pointer.primary_released());
    let sec_press = ui.input(|i| i.pointer.secondary_pressed());
    let sec_release = ui.input(|i| i.pointer.secondary_released());
    let shift = ui.input(|i| i.modifiers.shift);
    let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
    // Only presses that land on the background or a node's body count here.
    // A control inside a box is a widget above the background, and egui's
    // hit test gives it the press — so the background is not "hovered" then,
    // and a click on a colour does not also start dragging its node.
    let on_panel = background.hovered();

    // Blender-style Ctrl+Right-Drag: slash across wires to disconnect them.
    if sec_press && ctrl && on_panel {
        if let Some(p) = pointer {
            state.drag = Drag::CutWire { points: vec![p] };
        }
    }
    if let Drag::CutWire { ref mut points } = state.drag {
        if let Some(p) = pointer {
            if points.last().is_none_or(|&last| last.distance(p) > 3.0) {
                points.push(p);
            }
        }
        if points.len() >= 2 {
            painter.add(egui::Shape::line(
                points.clone(),
                Stroke::new(2.0, Color32::from_rgb(235, 72, 72)),
            ));
        }
        if sec_release {
            let cut = match std::mem::take(&mut state.drag) {
                Drag::CutWire { points } => points,
                _ => Vec::new(),
            };
            if cut.len() >= 2 {
                for link in &view.links {
                    let (Some(a), Some(b)) = (
                        socket_position(view, End::Output(link.from.0, link.from.1)),
                        socket_position(view, End::Input(link.to.0, link.to.1)),
                    ) else {
                        continue;
                    };
                    let sa = camera.to_screen(a + shown(link.from.0));
                    let sb = camera.to_screen(b + shown(link.to.0));
                    if wire_crosses_stroke(sa, sb, camera.zoom, &cut) {
                        out.push(NodeEdit::Unlink {
                            to_node: link.to.0 as u32,
                            to_socket: link.to.1 as u32,
                        });
                    }
                }
            }
        }
    }

    if press && on_panel {
        if let Some(p) = pointer {
            if let Some(end) = hit_socket(view, &camera, p) {
                state.drag = match end {
                    // Lifting a wire off an input picks the wire up, the way
                    // Blender does: drop it elsewhere to move it, or on
                    // nothing to disconnect it.
                    End::Input(n, s) => match view.links.iter().find(|l| l.to == (n, s)) {
                        Some(link) => Drag::Wire {
                            from: End::Output(link.from.0, link.from.1),
                            detached: Some((n, s)),
                        },
                        None => Drag::Wire {
                            from: end,
                            detached: None,
                        },
                    },
                    End::Output(..) => Drag::Wire {
                        from: end,
                        detached: None,
                    },
                };
            } else if let Some(n) = hit_node(view, &camera, p) {
                if shift {
                    if let Some(at) = state.selected.iter().position(|s| *s == n) {
                        state.selected.remove(at);
                    } else {
                        state.selected.push(n);
                    }
                } else if !state.selected.contains(&n) {
                    state.selected = vec![n];
                }
                if state.selected.contains(&n) {
                    state.drag = Drag::Nodes { offset: Vec2::ZERO };
                }
            } else {
                if !shift {
                    state.selected.clear();
                }
                state.drag = Drag::Box { from: p };
            }
        }
    }
    if let (Drag::Box { from }, Some(p)) = (&state.drag, pointer) {
        let r = Rect::from_two_pos(*from, p);
        ui.painter().rect_stroke(
            r,
            0.0,
            egui::Stroke::new(1.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }

    if let Drag::Nodes { offset } = &mut state.drag {
        let delta = ui.input(|i| i.pointer.delta());
        *offset += delta / camera.zoom;
    }

    if release {
        match std::mem::take(&mut state.drag) {
            Drag::Box { from } => {
                if let Some(p) = pointer {
                    let r = Rect::from_two_pos(from, p);
                    if r.width() > 3.0 || r.height() > 3.0 {
                        for (n, node) in view.nodes.iter().enumerate() {
                            let at = node_rect(node);
                            let on = Rect::from_two_pos(
                                camera.to_screen(at.min),
                                camera.to_screen(at.max),
                            );
                            if on.intersects(r) && !state.selected.contains(&n) {
                                state.selected.push(n);
                            }
                        }
                    }
                }
            }
            Drag::Nodes { offset } if offset.length() > 0.0 => {
                let mut nodes: Vec<u32> = state.selected.iter().map(|n| *n as u32).collect();
                nodes.sort_unstable();
                out.push(NodeEdit::Translate {
                    nodes,
                    x: offset.x,
                    y: offset.y,
                });
            }
            Drag::Wire { from, detached } => {
                let target = pointer.and_then(|p| hit_socket(view, &camera, p));
                let joined = target.and_then(|t| compatible(view, from, t));
                match (joined, detached) {
                    (Some((fnode, fsock, tnode, tsock)), detached) => {
                        if let Some((dn, ds)) = detached {
                            if (dn, ds) != (tnode, tsock) {
                                out.push(NodeEdit::Unlink {
                                    to_node: dn as u32,
                                    to_socket: ds as u32,
                                });
                            }
                        }
                        out.push(NodeEdit::Link {
                            from_node: fnode as u32,
                            from_socket: fsock as u32,
                            to_node: tnode as u32,
                            to_socket: tsock as u32,
                        });
                    }
                    (None, Some((dn, ds))) => {
                        out.push(NodeEdit::Unlink {
                            to_node: dn as u32,
                            to_socket: ds as u32,
                        });
                    }
                    (None, None) => {}
                }
            }
            _ => {}
        }
    }

    // --- keys and the Add menu -----------------------------------------------
    if hovered && !ui.ctx().egui_wants_keyboard_input() {
        let (delete, add, home) = ui.input(|i| {
            (
                crate::text::physical_key_pressed(i, egui::Key::X)
                    || crate::text::physical_key_pressed(i, egui::Key::Delete),
                crate::text::physical_key_pressed_with(i, egui::Key::A, |m| m.shift),
                crate::text::physical_key_pressed(i, egui::Key::Home),
            )
        });
        // By the key event's own modifiers: a press arrives with them.
        let pressed_with = |key: egui::Key, want: fn(egui::Modifiers) -> bool| {
            ui.input(|i| crate::text::physical_key_pressed_with(i, key, want))
        };
        let all = pressed_with(egui::Key::A, |m| !m.shift && !m.alt && !m.command);
        let none = pressed_with(egui::Key::A, |m| m.alt);
        let whole = !state.plain;
        let duplicate = pressed_with(egui::Key::D, |m| m.shift);
        let group = whole && pressed_with(egui::Key::G, |m| m.command && !m.alt);
        let ungroup = whole && pressed_with(egui::Key::G, |m| m.alt && !m.command);
        let mute = whole && pressed_with(egui::Key::M, |m| !m.shift && !m.alt && !m.command);
        // Copy and paste arrive as events of their own, not as key presses.
        let (copy, paste) = ui.input(|i| {
            (
                whole && i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                whole && i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))),
            )
        });
        let sorted = |state: &NodeEditorState| {
            let mut nodes: Vec<u32> = state.selected.iter().map(|n| *n as u32).collect();
            nodes.sort_unstable();
            nodes
        };
        if all {
            state.selected = (0..view.nodes.len()).collect();
        }
        if none {
            state.selected.clear();
        }
        if duplicate && !state.selected.is_empty() {
            out.push(NodeEdit::Duplicate {
                nodes: sorted(state),
            });
            // The copies are the next nodes; they are what is selected now.
            let count = view.nodes.len();
            let made = state.selected.len();
            state.selected = (count..count + made).collect();
        }
        if group && !state.selected.is_empty() {
            out.push(NodeEdit::Group {
                nodes: sorted(state),
            });
            state.selected.clear();
        }
        if ungroup && !state.selected.is_empty() {
            out.push(NodeEdit::Ungroup {
                nodes: sorted(state),
            });
            state.selected.clear();
        }
        if mute && !state.selected.is_empty() {
            out.push(NodeEdit::Mute {
                nodes: sorted(state),
            });
        }
        if copy && !state.selected.is_empty() {
            out.push(NodeEdit::Copy {
                nodes: sorted(state),
            });
        }
        if paste {
            if let Some(p) = pointer {
                let at = camera.to_graph(p);
                out.push(NodeEdit::Paste { x: at.x, y: at.y });
            }
        }
        if delete && !state.selected.is_empty() {
            let mut nodes: Vec<u32> = state.selected.iter().map(|n| *n as u32).collect();
            nodes.sort_unstable();
            out.push(NodeEdit::Remove { nodes });
            state.selected.clear();
        }
        if add {
            state.add_at = pointer.map(|p| camera.to_graph(p).to_vec2());
            state.add_filter.clear();
            state.add_just_opened = true;
        }
        if home {
            let (pan, zoom) = frame(view, rect.size());
            state.pan = pan;
            state.zoom = zoom;
        }
    }
    if background.secondary_clicked() && !ctrl {
        state.add_at = pointer.map(|p| camera.to_graph(p).to_vec2());
        state.add_filter.clear();
        state.add_just_opened = true;
    }
    if let Some(at) = state.add_at {
        let anchor = camera.to_screen(at.to_pos2());
        let mut close = false;
        let area = egui::Area::new(ui.id().with("node-add"))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor)
            .show(ui.ctx(), |ui| {
                let theme = crate::theme::from_ui(ui);
                ui.set_max_height(348.0);
                egui::Frame::popup(ui.style())
                    .corner_radius(egui::CornerRadius::same(8))
                    .stroke(Stroke::new(1.0, theme.border_strong))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(216.0);
                        ui.horizontal(|ui| {
                            let (icon_rect, _) =
                                ui.allocate_exact_size(egui::vec2(16.0, 22.0), Sense::hover());
                            let c = icon_rect.center() + egui::vec2(-1.0, -1.0);
                            let st = Stroke::new(1.4, theme.text_dim);
                            ui.painter().circle_stroke(c, 4.5, st);
                            ui.painter().line_segment(
                                [c + egui::vec2(3.2, 3.2), c + egui::vec2(6.0, 6.0)],
                                st,
                            );
                            let clear_w: f32 = if state.add_filter.is_empty() {
                                0.0
                            } else {
                                20.0
                            };
                            let search = ui.add(
                                egui::TextEdit::singleline(&mut state.add_filter)
                                    .hint_text(&text.add)
                                    .desired_width((190.0f32 - clear_w).max(120.0)),
                            );
                            if state.add_just_opened {
                                search.request_focus();
                                state.add_just_opened = false;
                            }
                            if !state.add_filter.is_empty() {
                                let (xr, xresp) =
                                    ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
                                if xresp.hovered() {
                                    ui.painter().rect_filled(xr, 4.0, theme.border);
                                }
                                let xc = xr.center();
                                let r = 3.2;
                                let xs = Stroke::new(
                                    1.4,
                                    if xresp.hovered() {
                                        theme.text
                                    } else {
                                        theme.text_dim
                                    },
                                );
                                ui.painter().line_segment(
                                    [xc + Vec2::new(-r, -r), xc + Vec2::new(r, r)],
                                    xs,
                                );
                                ui.painter().line_segment(
                                    [xc + Vec2::new(-r, r), xc + Vec2::new(r, -r)],
                                    xs,
                                );
                                if xresp.clicked() {
                                    state.add_filter.clear();
                                    state.add_just_opened = true;
                                }
                            }
                        });
                        let needle = state.add_filter.trim().to_lowercase();
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let mut first_match: Option<u32> = None;
                        crate::context_menu::menu_separator(ui);
                        crate::context_menu::style_menu_popup(ui, false);
                        egui::ScrollArea::vertical()
                            .id_salt("node-add-scroll")
                            .max_height(280.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (kind, label) in view.addable.iter().enumerate() {
                                    if !needle.is_empty() && !label.to_lowercase().contains(&needle)
                                    {
                                        continue;
                                    }
                                    let is_first = first_match.is_none();
                                    if is_first {
                                        first_match = Some(kind as u32);
                                    }
                                    let highlight = !needle.is_empty() && is_first;
                                    let resp = if highlight {
                                        crate::context_menu::menu_choice_row(ui, label, true, false)
                                    } else {
                                        crate::context_menu::menu_row(ui, label, "", true, true)
                                    };
                                    if resp.clicked() {
                                        out.push(NodeEdit::Add {
                                            kind: kind as u32,
                                            x: at.x,
                                            y: at.y,
                                        });
                                        close = true;
                                    }
                                }
                            });
                        if enter {
                            if let Some(kind) = first_match {
                                out.push(NodeEdit::Add {
                                    kind,
                                    x: at.x,
                                    y: at.y,
                                });
                                close = true;
                            }
                        }
                    });
            });
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let clicked_away =
            press && on_panel && pointer.is_none_or(|p| !area.response.rect.contains(p));
        if close || escape || clicked_away {
            state.add_at = None;
            state.add_filter.clear();
        }
    }
    out
}

fn socket_type(view: &GraphView, end: End) -> Option<SocketType> {
    match end {
        End::Output(n, s) => view.nodes.get(n)?.outputs.get(s).map(|x| x.ty),
        End::Input(n, s) => view.nodes.get(n)?.inputs.get(s).map(|x| x.ty),
    }
}

fn draw_grid(painter: &egui::Painter, rect: Rect, camera: &Camera, colour: Color32) {
    let step = 40.0 * camera.zoom;
    if step < 8.0 {
        return;
    }
    let origin = camera.to_screen(Pos2::ZERO);
    let first_x = rect.min.x + (origin.x - rect.min.x).rem_euclid(step);
    let first_y = rect.min.y + (origin.y - rect.min.y).rem_euclid(step);
    let mut x = first_x;
    while x < rect.max.x {
        let mut y = first_y;
        while y < rect.max.y {
            painter.circle_filled(Pos2::new(x, y), 1.0, colour);
            y += step;
        }
        x += step;
    }
}

/// A wire: a curve leaving the output going right and arriving at the input
/// from the left, the way every node editor draws one.
fn wire(painter: &egui::Painter, a: Pos2, b: Pos2, colour: Color32, zoom: f32) {
    let reach = ((b.x - a.x).abs() * 0.5).max(40.0 * zoom);
    let curve = egui::epaint::CubicBezierShape::from_points_stroke(
        [a, a + Vec2::new(reach, 0.0), b - Vec2::new(reach, 0.0), b],
        false,
        Color32::TRANSPARENT,
        Stroke::new(2.0 * zoom.max(0.6), colour),
    );
    painter.add(curve);
}

/// Evaluates whether any segment of the knife polyline `stroke` intersects the
/// cubic Bezier wire from `a` to `b`.
fn wire_crosses_stroke(a: Pos2, b: Pos2, zoom: f32, stroke: &[Pos2]) -> bool {
    let reach = ((b.x - a.x).abs() * 0.5).max(40.0 * zoom);
    let p0 = a;
    let p1 = a + Vec2::new(reach, 0.0);
    let p2 = b - Vec2::new(reach, 0.0);
    let p3 = b;
    const STEPS: usize = 16;
    let eval = |t: f32| -> Pos2 {
        let u = 1.0 - t;
        let v = p0.to_vec2() * (u * u * u)
            + p1.to_vec2() * (3.0 * u * u * t)
            + p2.to_vec2() * (3.0 * u * t * t)
            + p3.to_vec2() * (t * t * t);
        v.to_pos2()
    };
    let mut prev = p0;
    for i in 1..=STEPS {
        let cur = eval(i as f32 / STEPS as f32);
        for seg in stroke.windows(2) {
            if segments_intersect(prev, cur, seg[0], seg[1]) {
                return true;
            }
        }
        prev = cur;
    }
    false
}

/// Inclusive 2D segment intersection test for knife wire-cutting (handles
/// strokes passing directly through a polyline sample vertex).
fn segments_intersect(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    let r = b - a;
    let s = d - c;
    let denom = r.x * s.y - r.y * s.x;
    if denom.abs() > 1e-6 {
        let q = c - a;
        let t = (q.x * s.y - q.y * s.x) / denom;
        let u = (q.x * r.y - q.y * r.x) / denom;
        (-1e-5..=1.0 + 1e-5).contains(&t) && (-1e-5..=1.0 + 1e-5).contains(&u)
    } else {
        // Collinear overlap check.
        let q = c - a;
        if (q.x * r.y - q.y * r.x).abs() > 1e-4 {
            return false;
        }
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| {
            a0.min(a1) <= b0.max(b1) && b0.min(b1) <= a0.max(a1)
        };
        overlap(a.x, b.x, c.x, d.x) && overlap(a.y, b.y, c.y, d.y)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_frame_node(
    ui: &mut Ui,
    painter: &egui::Painter,
    view: &GraphView,
    n: usize,
    node: &NodeView,
    camera: &Camera,
    offset: Vec2,
    state: &NodeEditorState,
    theme: &theme::Theme,
    text: &NodeText,
    out: &mut Vec<NodeEdit>,
) {
    let Some((_, tint)) = node.frame else {
        return;
    };
    let graph_rect = node_rect(node).translate(offset);
    let r = camera.rect(graph_rect);
    if !painter.clip_rect().intersects(r) {
        return;
    }
    let z = camera.zoom;
    let radius = (6.0 * z) as u8;
    let rgb = [
        (tint[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (tint[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (tint[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];
    let body_fill = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 58);
    let header_fill = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 145);
    painter.rect_filled(r, radius, body_fill);
    let header = Rect::from_min_size(r.min, Vec2::new(r.width(), HEADER * z));
    painter.rect_filled(
        header,
        egui::CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        header_fill,
    );
    let font = egui::FontId::proportional(12.5 * z);
    painter.text(
        header.left_center() + Vec2::new(8.0 * z, 0.0),
        egui::Align2::LEFT_CENTER,
        &node.title,
        font.clone(),
        Color32::WHITE,
    );
    let selected = state.selected.contains(&n);
    let outline = if selected {
        Stroke::new(2.0, theme.accent)
    } else {
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 180),
        )
    };
    painter.rect_stroke(r, radius, outline, egui::StrokeKind::Outside);

    // When selected and zoomed in enough, show compact resize/color controls along
    // the top bar inside the Frame so users can adjust it in-place.
    if selected && z >= 0.55 && !node.fields.is_empty() {
        let count = node.fields.len().max(1) as f32;
        let strip_y = graph_rect.min.y + HEADER + 4.0;
        let pad = 8.0;
        let total_w = (graph_rect.width() - pad * 2.0).max(60.0);
        let gap = 6.0;
        let item_w = ((total_w - gap * (count - 1.0)) / count).max(24.0);
        for (i, field) in node.fields.iter().enumerate() {
            let cell = camera.rect(Rect::from_min_size(
                Pos2::new(graph_rect.min.x + pad + i as f32 * (item_w + gap), strip_y),
                Vec2::new(item_w, ROW - 2.0),
            ));
            control(ui, cell, (n, i), field, &font, view, text, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_node(
    ui: &mut Ui,
    painter: &egui::Painter,
    view: &GraphView,
    n: usize,
    node: &NodeView,
    camera: &Camera,
    offset: Vec2,
    state: &NodeEditorState,
    theme: &theme::Theme,
    text: &NodeText,
    out: &mut Vec<NodeEdit>,
) {
    let graph_rect = node_rect(node).translate(offset);
    let r = camera.rect(graph_rect);
    if !painter.clip_rect().intersects(r) {
        return;
    }
    let z = camera.zoom;
    let selected = state.selected.contains(&n);

    // Compact circular junction dot for Reroute nodes.
    if node.is_reroute {
        let ty = node
            .outputs
            .first()
            .or_else(|| node.inputs.first())
            .map(|s| s.ty)
            .unwrap_or(SocketType::Color);
        let fill = if node.muted {
            Color32::from_rgb(0x6e, 0x45, 0x45)
        } else {
            ty.color()
        };
        let stroke = if selected {
            Stroke::new(2.0, theme.accent)
        } else {
            Stroke::new(1.25, Color32::BLACK)
        };
        painter.circle(r.center(), (REROUTE_SIZE * 0.38) * z, fill, stroke);
        return;
    }

    let radius = (5.0 * z) as u8;
    let body_fill = if node.muted {
        theme.sunken
    } else {
        theme.raised
    };
    painter.rect_filled(r, radius, body_fill);
    let header = Rect::from_min_size(r.min, Vec2::new(r.width(), HEADER * z));
    let header_fill = if node.muted {
        Color32::from_rgb(0x5c, 0x35, 0x35)
    } else {
        node.family.header()
    };
    painter.rect_filled(
        header,
        egui::CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        header_fill,
    );
    let font = egui::FontId::proportional(12.5 * z);
    painter.text(
        header.left_center() + Vec2::new(8.0 * z, 0.0),
        egui::Align2::LEFT_CENTER,
        &node.title,
        font.clone(),
        if node.muted {
            Color32::from_rgb(0xcc, 0xbb, 0xbb)
        } else {
            Color32::WHITE
        },
    );
    if node.muted {
        painter.text(
            header.right_center() - Vec2::new(8.0 * z, 0.0),
            egui::Align2::RIGHT_CENTER,
            "M",
            font.clone(),
            Color32::from_rgb(0xf2, 0x74, 0x74),
        );
    }
    let outline = if selected {
        Stroke::new(2.0, theme.accent)
    } else if node.muted {
        Stroke::new(1.25, Color32::from_rgb(0xb8, 0x4b, 0x4b))
    } else {
        Stroke::new(1.0, theme.border)
    };
    painter.rect_stroke(r, radius, outline, egui::StrokeKind::Outside);

    let row_rect = |row: usize| {
        let top = graph_rect.min.y + HEADER + row as f32 * ROW;
        camera.rect(Rect::from_min_size(
            Pos2::new(graph_rect.min.x + 10.0, top + 1.0),
            Vec2::new(NODE_WIDTH - 20.0, ROW - 2.0),
        ))
    };
    let dot = |at: Pos2, ty: SocketType| {
        painter.circle(
            at,
            SOCKET_RADIUS * z,
            ty.color(),
            Stroke::new(1.0, Color32::BLACK),
        );
    };

    let mut row = 0;
    for (s, socket) in node.outputs.iter().enumerate() {
        let at =
            camera.to_screen(socket_position(view, End::Output(n, s)).unwrap_or_default() + offset);
        dot(at, socket.ty);
        painter.text(
            row_rect(row).right_center(),
            egui::Align2::RIGHT_CENTER,
            &socket.label,
            font.clone(),
            theme.text,
        );
        row += 1;
    }
    let show_controls = z >= 0.45;
    for field in &node.fields {
        if show_controls {
            control(ui, row_rect(row), (n, row), field, &font, view, text, out);
        }
        row += 1;
    }
    for (s, socket) in node.inputs.iter().enumerate() {
        let at =
            camera.to_screen(socket_position(view, End::Input(n, s)).unwrap_or_default() + offset);
        dot(at, socket.ty);
        let cell = row_rect(row);
        match (&socket.default, socket.connected, show_controls) {
            (Some(field), false, true) => {
                // Label on the left half, the value it takes on the right.
                let (left, right) = cell.split_left_right_at_fraction(0.45);
                painter.text(
                    left.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &socket.label,
                    font.clone(),
                    theme.text_dim,
                );
                control(ui, right, (n, row), field, &font, view, text, out);
            }
            _ => {
                painter.text(
                    cell.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &socket.label,
                    font.clone(),
                    theme.text_dim,
                );
            }
        }
        row += 1;
    }
}

/// One field's control, placed in `cell`.
#[allow(clippy::too_many_arguments)]
fn control(
    ui: &mut Ui,
    cell: Rect,
    (n, row): (usize, usize),
    field: &FieldView,
    font: &egui::FontId,
    view: &GraphView,
    text: &NodeText,
    out: &mut Vec<NodeEdit>,
) {
    let down = ui.input(|i| i.pointer.any_down());
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(cell)
            .id_salt(("node-field", n, row)),
        |ui| {
            ui.style_mut().override_font_id = Some(font.clone());
            ui.spacing_mut().interact_size.y = cell.height();
            match field {
                FieldView::Color { field, swatch } => {
                    let mut value = *swatch;
                    let response = ui.add_sized(cell.size(), |ui: &mut Ui| {
                        egui::color_picker::color_edit_button_rgb(ui, &mut value)
                    });
                    if response.changed() || value != *swatch {
                        out.push(NodeEdit::SetColor {
                            node: n as u32,
                            field: *field,
                            swatch: value,
                            continuing: down,
                        });
                    }
                }
                FieldView::Value {
                    field,
                    value,
                    min,
                    max,
                    label,
                } => {
                    let mut v = *value;
                    let prefix = if label.is_empty() {
                        String::new()
                    } else {
                        format!("{label}  ")
                    };
                    let drag = egui::DragValue::new(&mut v)
                        .range(*min..=*max)
                        // By the range, within what a hand can aim: an
                        // open-ended value moved ten thousand a pixel.
                        .speed((((*max - *min) / 200.0) as f64).clamp(0.001, 0.1))
                        .max_decimals(3)
                        .update_while_editing(false)
                        .prefix(prefix);
                    let drag = crate::property_editor::read_typed(
                        ui,
                        drag,
                        crate::property_editor::parse_plain,
                    );
                    let response = ui.add_sized(cell.size(), drag);
                    if response.changed() && v != *value {
                        out.push(NodeEdit::SetValue {
                            node: n as u32,
                            field: *field,
                            value: v,
                            continuing: down,
                        });
                    }
                }
                FieldView::Choice {
                    field,
                    value,
                    options,
                } => {
                    let mut chosen = *value as usize;
                    egui::ComboBox::from_id_salt(("node-choice", n, *field))
                        .width(cell.width())
                        .selected_text(options.get(chosen).cloned().unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, label) in options.iter().enumerate() {
                                ui.selectable_value(&mut chosen, i, label);
                            }
                        });
                    if chosen != *value as usize {
                        out.push(NodeEdit::SetValue {
                            node: n as u32,
                            field: *field,
                            value: chosen as f32,
                            continuing: false,
                        });
                    }
                }
                FieldView::Image { name } => {
                    let shown = name.clone().unwrap_or_else(|| text.no_image.clone());
                    egui::ComboBox::from_id_salt(("node-image", n))
                        .width(cell.width())
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(name.is_none(), &text.no_image)
                                .clicked()
                            {
                                out.push(NodeEdit::SetImage {
                                    node: n as u32,
                                    uid: String::new(),
                                });
                            }
                            for (uid, label) in &view.images {
                                // i18n-exempt: an image's name is the user's own text
                                if ui
                                    .selectable_label(
                                        name.as_deref() == Some(label.as_str()),
                                        label,
                                    )
                                    .clicked()
                                {
                                    out.push(NodeEdit::SetImage {
                                        node: n as u32,
                                        uid: uid.clone(),
                                    });
                                }
                            }
                            ui.separator();
                            if ui.button(&text.open_image).clicked() {
                                out.push(NodeEdit::OpenImage { node: n as u32 });
                            }
                        });
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(label: &str, ty: SocketType) -> SocketView {
        SocketView {
            label: label.into(),
            ty,
            connected: false,
            default: None,
        }
    }

    /// A Value node on the left feeding a surface on the right.
    fn two() -> GraphView {
        GraphView {
            nodes: vec![
                NodeView {
                    title: "Value".into(),
                    position: [-300.0, 0.0],
                    outputs: vec![socket("Value", SocketType::Scalar)],
                    fields: vec![FieldView::Value {
                        field: 0,
                        value: 0.5,
                        min: 0.0,
                        max: 1.0,
                        label: String::new(),
                    }],
                    inputs: vec![],
                    family: Family::Input,
                    muted: false,
                    is_reroute: false,
                    frame: None,
                },
                NodeView {
                    title: "Surface".into(),
                    position: [0.0, 0.0],
                    outputs: vec![],
                    fields: vec![],
                    inputs: vec![
                        socket("Base Color", SocketType::Color),
                        socket("Metallic", SocketType::Scalar),
                        socket("Roughness", SocketType::Scalar),
                    ],
                    family: Family::Shader,
                    muted: false,
                    is_reroute: false,
                    frame: None,
                },
            ],
            links: vec![],
            images: vec![],
            addable: vec![],
        }
    }

    fn camera() -> Camera {
        Camera {
            centre: Pos2::new(400.0, 300.0),
            pan: Vec2::new(50.0, -20.0),
            zoom: 1.5,
        }
    }

    #[test]
    fn the_camera_goes_there_and_back() {
        let c = camera();
        for p in [Pos2::ZERO, Pos2::new(-300.0, 45.0), Pos2::new(12.5, -99.0)] {
            let back = c.to_graph(c.to_screen(p));
            assert!(back.distance(p) < 1e-3, "{p:?} came back as {back:?}");
        }
    }

    #[test]
    fn outputs_are_on_the_right_and_inputs_on_the_left_in_row_order() {
        let view = two();
        let out = socket_position(&view, End::Output(0, 0)).unwrap();
        assert_eq!(out.x, -300.0 + NODE_WIDTH);
        let inputs: Vec<Pos2> = (0..3)
            .map(|s| socket_position(&view, End::Input(1, s)).unwrap())
            .collect();
        assert!(inputs.iter().all(|p| p.x == 0.0));
        assert!(
            inputs.windows(2).all(|w| w[0].y < w[1].y),
            "inputs are not in order down the box"
        );
        // Every socket is inside its box's height.
        let r = node_rect(&view.nodes[1]);
        assert!(inputs
            .iter()
            .all(|p| p.y > r.min.y + HEADER && p.y < r.max.y));
        assert_eq!(socket_position(&view, End::Input(1, 3)), None);
    }

    #[test]
    fn the_socket_under_the_pointer_is_the_one_it_is_on() {
        let view = two();
        let c = camera();
        for end in [
            End::Output(0, 0),
            End::Input(1, 0),
            End::Input(1, 1),
            End::Input(1, 2),
        ] {
            let at = c.to_screen(socket_position(&view, end).unwrap());
            assert_eq!(hit_socket(&view, &c, at + Vec2::new(2.0, 1.0)), Some(end));
        }
        // And the middle of a box is a node, not a socket.
        let middle = c.to_screen(node_rect(&view.nodes[1]).center());
        assert_eq!(hit_socket(&view, &c, middle), None);
        assert_eq!(hit_node(&view, &c, middle), Some(1));
        assert_eq!(
            hit_node(&view, &c, c.to_screen(Pos2::new(-1000.0, -1000.0))),
            None
        );
    }

    #[test]
    fn a_wire_joins_an_output_to_an_input_of_its_own_type_only() {
        let view = two();
        // A number into roughness, from either end.
        assert_eq!(
            compatible(&view, End::Output(0, 0), End::Input(1, 2)),
            Some((0, 0, 1, 2))
        );
        assert_eq!(
            compatible(&view, End::Input(1, 2), End::Output(0, 0)),
            Some((0, 0, 1, 2))
        );
        // A number into a colour, an input into an input.
        assert_eq!(compatible(&view, End::Output(0, 0), End::Input(1, 0)), None);
        assert_eq!(compatible(&view, End::Input(1, 1), End::Input(1, 2)), None);
    }

    #[test]
    fn framing_puts_every_node_on_screen() {
        let view = two();
        let size = Vec2::new(500.0, 300.0);
        let (pan, zoom) = frame(&view, size);
        let c = Camera {
            centre: Pos2::new(250.0, 150.0),
            pan,
            zoom,
        };
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        for node in &view.nodes {
            let r = c.rect(node_rect(node));
            assert!(
                screen.contains_rect(r),
                "{} is off screen: {r:?}",
                node.title
            );
        }
    }

    // --- gestures, through egui ----------------------------------------------
    //
    // The functions above say where things are; these say what a *drag* does,
    // by feeding the editor real pointer events a frame at a time. Without
    // them the only check on "pull a wire and let go" is a person with a mouse.

    struct Rig {
        ctx: egui::Context,
        state: NodeEditorState,
        view: GraphView,
        time: f64,
    }

    impl Rig {
        fn new(view: GraphView) -> Self {
            let mut rig = Self {
                ctx: egui::Context::default(),
                state: NodeEditorState::default(),
                view,
                time: 0.0,
            };
            // Two quiet frames: the first frames the view, the second gives
            // egui last frame's widget rects to hit-test against.
            rig.frame(vec![]);
            rig.frame(vec![]);
            rig
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<NodeEdit> {
            self.time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let text = NodeText {
                no_graph: String::new(),
                use_nodes: String::new(),
                add: String::new(),
                no_image: String::new(),
                open_image: String::new(),
            };
            let mut out = Vec::new();
            let (state, view) = (&mut self.state, &self.view);
            let _ = self.ctx.run_ui(raw, |ui| {
                let mut asked = false;
                out = node_editor(ui, Some(view), state, &text, &mut asked);
            });
            out
        }

        fn camera(&self) -> Camera {
            Camera {
                centre: self.state.rect.expect("drawn").center(),
                pan: self.state.pan,
                zoom: self.state.zoom,
            }
        }

        fn screen(&self, end: End) -> Pos2 {
            self.camera()
                .to_screen(socket_position(&self.view, end).unwrap())
        }

        /// Press at `a`, drag to `b` over a few frames, release; every edit
        /// the gesture produced.
        fn drag(&mut self, a: Pos2, b: Pos2) -> Vec<NodeEdit> {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let mut out = Vec::new();
            out.extend(self.frame(vec![egui::Event::PointerMoved(a)]));
            out.extend(self.frame(vec![button(a, true)]));
            for step in 1..=4 {
                let p = a + (b - a) * (step as f32 / 4.0);
                out.extend(self.frame(vec![egui::Event::PointerMoved(p)]));
            }
            out.extend(self.frame(vec![button(b, false)]));
            out.extend(self.frame(vec![]));
            out
        }
    }

    #[test]
    fn dragging_a_node_is_one_translate_by_the_distance_dragged() {
        let mut rig = Rig::new(two());
        let zoom = rig.state.zoom;
        let body = rig.camera().body_of(0);
        let edits = rig.drag(body, body + Vec2::new(60.0, 30.0));
        let moves: Vec<&NodeEdit> = edits
            .iter()
            .filter(|e| matches!(e, NodeEdit::Translate { .. }))
            .collect();
        assert_eq!(moves.len(), 1, "a drag was not one edit: {edits:?}");
        let NodeEdit::Translate { nodes, x, y } = moves[0] else {
            unreachable!()
        };
        assert_eq!(nodes, &vec![0]);
        // Screen points back to graph units.
        assert!(
            (x - 60.0 / zoom).abs() < 0.5 && (y - 30.0 / zoom).abs() < 0.5,
            "{x} {y}"
        );
    }

    #[test]
    fn pulling_a_wire_from_an_output_to_an_input_links_them() {
        let mut rig = Rig::new(two());
        let from = rig.screen(End::Output(0, 0));
        let to = rig.screen(End::Input(1, 2));
        let edits = rig.drag(from, to);
        assert_eq!(
            edits,
            vec![NodeEdit::Link {
                from_node: 0,
                from_socket: 0,
                to_node: 1,
                to_socket: 2
            }]
        );
    }

    #[test]
    fn a_wire_dropped_on_the_wrong_type_does_nothing() {
        let mut rig = Rig::new(two());
        let from = rig.screen(End::Output(0, 0));
        let to = rig.screen(End::Input(1, 0));
        assert_eq!(rig.drag(from, to), vec![]);
    }

    #[test]
    fn a_wire_lifted_off_an_input_and_dropped_on_nothing_is_disconnected() {
        let mut view = two();
        view.links.push(LinkView {
            from: (0, 0),
            to: (1, 2),
        });
        view.nodes[1].inputs[2].connected = true;
        let mut rig = Rig::new(view);
        let from = rig.screen(End::Input(1, 2));
        let edits = rig.drag(from, from + Vec2::new(-40.0, 120.0));
        assert_eq!(
            edits,
            vec![NodeEdit::Unlink {
                to_node: 1,
                to_socket: 2
            }]
        );
    }

    #[test]
    fn a_wire_lifted_off_one_input_onto_another_moves_there() {
        let mut view = two();
        view.links.push(LinkView {
            from: (0, 0),
            to: (1, 2),
        });
        view.nodes[1].inputs[2].connected = true;
        let mut rig = Rig::new(view);
        let from = rig.screen(End::Input(1, 2));
        let to = rig.screen(End::Input(1, 1));
        assert_eq!(
            rig.drag(from, to),
            vec![
                NodeEdit::Unlink {
                    to_node: 1,
                    to_socket: 2
                },
                NodeEdit::Link {
                    from_node: 0,
                    from_socket: 0,
                    to_node: 1,
                    to_socket: 1
                },
            ]
        );
    }

    #[test]
    fn x_deletes_what_is_selected_and_only_that() {
        let mut rig = Rig::new(two());
        let body = rig.camera().body_of(1);
        // A click selects without moving.
        let edits = rig.drag(body, body);
        assert!(edits.is_empty(), "a click moved something: {edits:?}");
        assert_eq!(rig.state.selected, vec![1]);
        let key = |pressed| egui::Event::Key {
            key: egui::Key::X,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        };
        let edits = rig.frame(vec![egui::Event::PointerMoved(body), key(true)]);
        assert_eq!(edits, vec![NodeEdit::Remove { nodes: vec![1] }]);
        rig.frame(vec![key(false)]);
        assert!(rig.state.selected.is_empty());
    }

    #[test]
    fn a_box_on_the_background_selects_what_it_touches() {
        let mut rig = Rig::new(two());
        let (a, b) = (rig.camera().body_of(0), rig.camera().body_of(1));
        // From well outside both to past both: both.
        let from = Pos2::new(a.x.min(b.x) - 150.0, a.y.min(b.y) - 150.0);
        let to = Pos2::new(a.x.max(b.x) + 150.0, a.y.max(b.y) + 150.0);
        let edits = rig.drag(from, to);
        assert!(edits.is_empty(), "a box made an edit: {edits:?}");
        let mut got = rig.state.selected.clone();
        got.sort_unstable();
        assert_eq!(got, vec![0, 1]);
        // A box from just outside the second's corner into it, starting
        // fresh: only it.
        let r = node_rect(&rig.view.nodes[1]);
        let corner = rig.camera().to_screen(r.max);
        let edits = rig.drag(
            Pos2::new(corner.x + 10.0, corner.y + 10.0),
            Pos2::new(corner.x - 20.0, corner.y - 20.0),
        );
        assert!(edits.is_empty());
        assert_eq!(rig.state.selected, vec![1]);
    }

    #[test]
    fn shift_d_duplicates_the_selection_and_selects_the_copies() {
        let mut rig = Rig::new(two());
        let body = rig.camera().body_of(1);
        rig.drag(body, body);
        let key = |pressed| egui::Event::Key {
            key: egui::Key::D,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };
        let edits = rig.frame(vec![egui::Event::PointerMoved(body), key(true)]);
        assert_eq!(edits, vec![NodeEdit::Duplicate { nodes: vec![1] }]);
        // The copy is the next node, once the operator has made it.
        assert_eq!(rig.state.selected, vec![2]);
    }

    #[test]
    fn ctrl_g_groups_the_selection_and_alt_g_ungroups_it() {
        let mut rig = Rig::new(two());
        let body = rig.camera().body_of(1);
        let key = |modifiers| egui::Event::Key {
            key: egui::Key::G,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        rig.drag(body, body);
        let edits = rig.frame(vec![
            egui::Event::PointerMoved(body),
            key(egui::Modifiers::COMMAND),
        ]);
        assert_eq!(edits, vec![NodeEdit::Group { nodes: vec![1] }]);
        assert!(rig.state.selected.is_empty());
        rig.drag(body, body);
        let edits = rig.frame(vec![
            egui::Event::PointerMoved(body),
            key(egui::Modifiers::ALT),
        ]);
        assert_eq!(edits, vec![NodeEdit::Ungroup { nodes: vec![1] }]);
        // A plain G is neither.
        rig.drag(body, body);
        let edits = rig.frame(vec![
            egui::Event::PointerMoved(body),
            key(egui::Modifiers::NONE),
        ]);
        assert!(!edits
            .iter()
            .any(|e| matches!(e, NodeEdit::Group { .. } | NodeEdit::Ungroup { .. })));
    }

    #[test]
    fn dragging_in_a_field_changes_the_value_and_not_the_node() {
        // The control sits on top of the box. A drag there is the control's:
        // the value changes, and the node stays where it is.
        let mut rig = Rig::new(two());
        let field = rig
            .camera()
            .to_screen(Pos2::new(-300.0 + NODE_WIDTH / 2.0, HEADER + ROW * 1.5));
        let edits = rig.drag(field, field + Vec2::new(80.0, 0.0));
        assert!(
            !edits
                .iter()
                .any(|e| matches!(e, NodeEdit::Translate { .. })),
            "a drag in a field moved the node: {edits:?}"
        );
        assert!(
            edits.iter().any(|e| matches!(
                e,
                NodeEdit::SetValue {
                    node: 0,
                    field: 0,
                    ..
                }
            )),
            "the field did not change: {edits:?}"
        );
    }

    #[test]
    fn ctrl_right_drag_cuts_crossed_wires() {
        let mut view = two();
        view.links.push(LinkView {
            from: (0, 0),
            to: (1, 2),
        });
        view.nodes[1].inputs[2].connected = true;
        let mut rig = Rig::new(view);
        // Link from output (0, 0) to input (1, 2) runs horizontally across the gap.
        let a = rig.screen(End::Output(0, 0));
        let b = rig.screen(End::Input(1, 2));
        let mid = Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
        let top = Pos2::new(mid.x, mid.y - 60.0);
        let bot = Pos2::new(mid.x, mid.y + 60.0);

        // Sanity check the geometry helper directly.
        assert!(wire_crosses_stroke(a, b, rig.camera().zoom, &[top, bot]));
        assert!(!wire_crosses_stroke(
            a,
            b,
            rig.camera().zoom,
            &[
                Pos2::new(mid.x, mid.y - 120.0),
                Pos2::new(mid.x, mid.y - 80.0)
            ]
        ));

        // Drive the full Ctrl+Right-Drag sequence through the node editor UI.
        let mods = egui::Modifiers::CTRL;
        let run_ctrl = |rig: &mut Rig, events: Vec<egui::Event>| -> Vec<NodeEdit> {
            rig.time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
                time: Some(rig.time),
                modifiers: mods,
                events,
                ..Default::default()
            };
            let text = NodeText {
                no_graph: String::new(),
                use_nodes: String::new(),
                add: String::new(),
                no_image: String::new(),
                open_image: String::new(),
            };
            let mut out = Vec::new();
            let (state, view) = (&mut rig.state, &rig.view);
            let _ = rig.ctx.run_ui(raw, |ui| {
                let mut asked = false;
                out = node_editor(ui, Some(view), state, &text, &mut asked);
            });
            out
        };
        run_ctrl(&mut rig, vec![egui::Event::PointerMoved(top)]);
        run_ctrl(
            &mut rig,
            vec![egui::Event::PointerButton {
                pos: top,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: mods,
            }],
        );
        run_ctrl(&mut rig, vec![egui::Event::PointerMoved(bot)]);
        let edits = run_ctrl(
            &mut rig,
            vec![egui::Event::PointerButton {
                pos: bot,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: mods,
            }],
        );
        assert_eq!(
            edits,
            vec![NodeEdit::Unlink {
                to_node: 1,
                to_socket: 2,
            }]
        );
        // Ctrl+RMB must not open the Add menu.
        assert!(rig.state.add_at.is_none());
    }

    #[test]
    fn the_kinds_to_add_are_listed_below_the_field() {
        let mut view = two();
        view.addable = (0..30).map(|i| format!("Kind {i}")).collect();
        let rig = Rig::new(view);
        let mut state = rig.state;
        state.add_at = Some(Vec2::ZERO);
        state.add_filter = "kind".into();
        let text = NodeText {
            no_graph: String::new(),
            use_nodes: String::new(),
            add: String::new(),
            no_image: String::new(),
            open_image: String::new(),
        };
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
                ..Default::default()
            };
            shapes = rig
                .ctx
                .run_ui(raw, |ui| {
                    let mut asked = false;
                    node_editor(ui, Some(&rig.view), &mut state, &text, &mut asked);
                })
                .shapes;
        }
        let place = |wanted: &str| {
            shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == wanted => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted} was not drawn"))
        };
        let (field, first) = (place("kind"), place("Kind 0"));
        assert!(
            first.top() >= field.bottom(),
            "the first kind, {first:?}, lies over the field, {field:?}"
        );
    }

    #[test]
    fn mute_key_reroute_and_frame_layering_work() {
        let mut view = two();
        // Add a Reroute node (currently typed as Color) and a Frame covering node 1.
        view.nodes.push(NodeView {
            title: "Reroute".into(),
            position: [-100.0, 20.0],
            outputs: vec![socket("", SocketType::Color)],
            fields: vec![],
            inputs: vec![socket("", SocketType::Color)],
            family: Family::Converter,
            muted: false,
            is_reroute: true,
            frame: None,
        });
        view.nodes.push(NodeView {
            title: "Frame".into(),
            position: [-20.0, -20.0],
            outputs: vec![],
            fields: vec![],
            inputs: vec![],
            family: Family::Group,
            muted: false,
            is_reroute: false,
            frame: Some(([300.0, 220.0], [0.2, 0.3, 0.4])),
        });

        // Reroute adapts to Scalar output from node 0 despite currently being Color.
        assert_eq!(
            compatible(&view, End::Output(0, 0), End::Input(2, 0)),
            Some((0, 0, 2, 0))
        );

        // Even though the Frame (index 3) is later in the list than node 1, clicking
        // inside node 1 selects node 1, while clicking empty Frame area selects Frame 3.
        let c = camera();
        let on_surface = c.to_screen(node_rect(&view.nodes[1]).center());
        assert_eq!(hit_node(&view, &c, on_surface), Some(1));
        let on_frame_only = c.to_screen(Pos2::new(240.0, 160.0));
        assert_eq!(hit_node(&view, &c, on_frame_only), Some(3));

        // Pressing M with node 1 selected emits NodeEdit::Mute.
        let mut rig = Rig::new(view);
        let body = rig.camera().body_of(1);
        rig.drag(body, body);
        let edits = rig.frame(vec![
            egui::Event::PointerMoved(body),
            egui::Event::Key {
                key: egui::Key::M,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert_eq!(edits, vec![NodeEdit::Mute { nodes: vec![1] }]);
    }

    impl Camera {
        /// The centre of node `n`'s box, on screen — its body, away from
        /// every socket.
        fn body_of(&self, n: usize) -> Pos2 {
            let view = two();
            self.to_screen(node_rect(&view.nodes[n]).center() + Vec2::new(0.0, 4.0))
        }
    }
}
