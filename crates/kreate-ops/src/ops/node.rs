//! Editing a material's shading graph.
//!
//! What the node editor's gestures become. Every one of them is an operator
//! for the reasons every edit is: it undoes, it replays from the history, and
//! a script can say it. The editor itself changes nothing — it reports what the
//! pointer did and these decide what that means.
//!
//! # Which graph
//!
//! The material in a slot of the active object, the same `slot` parameter the
//! Material tab's operators take and for the same reason: the slot is
//! interface state, and an operator that read it from the interface could not
//! be replayed.
//!
//! # Nodes by index
//!
//! A node is named by its position in the graph, which is what a link names it
//! by too. Removing a node renumbers the ones after it; the editor rebuilds its
//! view from the graph every frame, so it never holds a stale index across an
//! edit. A script that removes and then refers must count, the way it would
//! with any list.
//!
//! # The surface stays
//!
//! Every edit here leaves the graph with exactly one surface. Adding refuses a
//! second (the graph already does) and removing skips the one there is. A
//! material with no output compiles to nothing, and the moment to refuse that
//! is the edit — not three frames later in a viewport that has gone grey.

use kreate_ops_derive::OpParams;
use kreate_scene::shader::{Link, Node, NodeKind, ShaderGraph};
use kreate_scene::{DocMut, Document, MaterialId};

use crate::operator::{Context, OpError, OpResult, Operator};
use crate::ops::object::{active_slot_count, material_in_slot};

pub fn register(registry: &mut crate::operator::OperatorRegistry) {
    registry.register::<UseNodes>();
    registry.register::<AddNode>();
    registry.register::<RemoveNodes>();
    registry.register::<LinkNodes>();
    registry.register::<Unlink>();
    registry.register::<TranslateNodes>();
    registry.register::<SetNodeColor>();
    registry.register::<SetNodeValue>();
    registry.register::<SetNodeImage>();
    registry.register::<DuplicateNodes>();
    registry.register::<GroupNodes>();
    registry.register::<UngroupNodes>();
    registry.register::<MuteNodes>();
}

// --- groups -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct GroupNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// The nodes, by index.
    pub nodes: Vec<u32>,
    /// What the group is called.
    pub name: String,
}

impl Default for GroupNodesParams {
    fn default() -> Self {
        Self {
            slot: 0,
            nodes: Vec::new(),
            name: "NodeGroup".into(),
        }
    }
}

/// Folds nodes into one group node: Blender's Ctrl+G. Wires from outside
/// become its inputs, wires to outside its outputs; the shader is the same.
pub struct GroupNodes;

impl Operator for GroupNodes {
    type Params = GroupNodesParams;
    fn id() -> &'static str {
        "node.group"
    }
    fn label() -> &'static str {
        "Make Group"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let nodes: Vec<usize> = params.nodes.iter().map(|n| *n as usize).collect();
        let name = if params.name.trim().is_empty() {
            "NodeGroup"
        } else {
            params.name.trim()
        };
        Ok(match graph.group(&nodes, name) {
            Some(_) => OpResult::Finished,
            None => OpResult::Cancelled,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct UngroupNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// The group nodes, by index; others are left alone.
    pub nodes: Vec<u32>,
}

/// Opens group nodes back into the nodes they hold: Blender's Alt+G.
pub struct UngroupNodes;

impl Operator for UngroupNodes {
    type Params = UngroupNodesParams;
    fn id() -> &'static str {
        "node.ungroup"
    }
    fn label() -> &'static str {
        "Ungroup"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut nodes: Vec<usize> = params.nodes.iter().map(|n| *n as usize).collect();
        nodes.sort_unstable();
        nodes.dedup();
        // Highest first: opening one moves only the nodes after it.
        let mut any = false;
        for n in nodes.into_iter().rev() {
            any |= graph.ungroup(n).is_some();
        }
        Ok(if any {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

// --- duplicate and paste -----------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct DuplicateNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// The material the nodes are copied from, by name; empty for this one.
    pub source: String,
    /// The nodes, by index in the source's graph.
    pub nodes: Vec<u32>,
    /// How far the copies land from the originals, in graph units.
    pub x: f64,
    pub y: f64,
}

/// Copies nodes, and the wires between them, into this graph: Blender's
/// Shift+D within one material, and Ctrl+C, Ctrl+V between two. The surface
/// is never copied — a graph has exactly one.
pub struct DuplicateNodes;

impl Operator for DuplicateNodes {
    type Params = DuplicateNodesParams;
    fn id() -> &'static str {
        "node.duplicate"
    }
    fn label() -> &'static str {
        "Duplicate Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let source: Option<ShaderGraph> = if params.source.is_empty() {
            graph_in(doc, params.slot).map(|g| g.clone())
        } else {
            doc.document()
                .materials()
                .find(|(_, m)| m.name == params.source)
                .and_then(|(_, m)| m.graph.clone())
        };
        let Some(source) = source else {
            return Ok(OpResult::Cancelled);
        };
        let picked: Vec<usize> = params
            .nodes
            .iter()
            .map(|n| *n as usize)
            .filter(|n| {
                source
                    .nodes
                    .get(*n)
                    .is_some_and(|node| !matches!(node.kind, NodeKind::Surface { .. }))
            })
            .collect();
        if picked.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut new_index = std::collections::HashMap::new();
        for &n in &picked {
            let mut node = source.nodes[n].clone();
            node.position = [
                node.position[0] + params.x as f32,
                node.position[1] + params.y as f32,
            ];
            if let Some(i) = graph.add_node(node) {
                new_index.insert(n, i);
            }
        }
        for link in &source.links {
            if let (Some(&from), Some(&to)) =
                (new_index.get(&link.from_node), new_index.get(&link.to_node))
            {
                let _ = graph.link(kreate_scene::shader::Link {
                    from_node: from,
                    to_node: to,
                    ..*link
                });
            }
        }
        Ok(if new_index.is_empty() {
            OpResult::Cancelled
        } else {
            OpResult::Finished
        })
    }
}

/// The graph of the material in `slot`, to edit, or `None` when there is no
/// such material or it has no graph.
fn graph_in<'d>(doc: &'d mut DocMut<'_>, slot: u32) -> Option<&'d mut ShaderGraph> {
    let id = material_in_slot(doc.document(), slot)?;
    doc.document_mut().material_mut(id)?.graph.as_mut()
}

/// Whether the active object's material in `slot` has a graph.
pub fn has_graph(doc: &Document, slot: u32) -> bool {
    material_in_slot(doc, slot)
        .and_then(|id| doc.material(id))
        .is_some_and(|m| m.graph.is_some())
}

fn any_graph(doc: &Document) -> bool {
    (0..active_slot_count(doc) as u32).any(|slot| has_graph(doc, slot))
}

// --- use nodes --------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct UseNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// On builds the graph from the flat fields; off takes it away and the
    /// flat fields draw again.
    pub enabled: bool,
}

impl Default for UseNodesParams {
    fn default() -> Self {
        Self {
            slot: 0,
            enabled: true,
        }
    }
}

/// Blender's "Use Nodes": gives a material a graph of its own, or takes it away.
///
/// **On builds the graph the material already is.** `ShaderGraph::for_material`
/// is the definition of what the flat fields mean, so turning nodes on changes
/// no pixel — the textures, the tint, the packed map are all there as nodes,
/// wired the way they were being drawn. A fresh surface node instead would
/// throw away every texture the moment somebody opened the editor to look.
///
/// Off discards the graph, and undo brings it back. The flat fields were never
/// touched, so the material returns to what it was before nodes.
pub struct UseNodes;

impl Operator for UseNodes {
    type Params = UseNodesParams;
    fn id() -> &'static str {
        "material.use_nodes"
    }
    fn label() -> &'static str {
        "Use Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        active_slot_count(doc) > 0
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(id) = material_in_slot(doc.document(), params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(material) = doc.document_mut().material_mut(id) else {
            return Ok(OpResult::Cancelled);
        };
        match (params.enabled, material.graph.is_some()) {
            (true, false) => material.graph = Some(ShaderGraph::for_material(material)),
            (false, true) => material.graph = None,
            // Already so. A cancel rather than an edit, so undo brings back
            // the last change and not a no-op.
            _ => return Ok(OpResult::Cancelled),
        }
        Ok(OpResult::Finished)
    }
}

// --- add ---------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct AddNodeParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// Which kind, in the order of `NodeKind::ADDABLE`.
    #[param(variants(
        "color",
        "value",
        "image",
        "multiply",
        "multiply_value",
        "separate_rgb",
        "normal_map",
        "mix",
        "math",
        "invert",
        "noise",
        "voronoi",
        "checker",
        "wave",
        "bump",
        "color_ramp",
        "tex_coord",
        "mapping",
        "fresnel",
        "layer_weight",
        "map_range",
        "gradient",
        "separate_xyz",
        "combine_xyz",
        "combine_rgb",
        "reroute",
        "frame",
        "bevel"
    ))]
    pub kind: u32,
    /// Where it lands, in graph units.
    pub x: f64,
    pub y: f64,
}

/// Adds a node where the pointer was.
pub struct AddNode;

impl Operator for AddNode {
    type Params = AddNodeParams;
    fn id() -> &'static str {
        "node.add"
    }
    fn label() -> &'static str {
        "Add Node"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(tag) = NodeKind::ADDABLE.get(params.kind as usize) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(kind) = NodeKind::new_of(tag) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut node = Node::new(default_name(&kind), kind);
        node.position = [params.x as f32, params.y as f32];
        match graph.add_node(node) {
            Some(_) => Ok(OpResult::Finished),
            None => Ok(OpResult::Cancelled),
        }
    }
}

/// What a new node is called: what it is, the way Blender titles its nodes.
pub fn default_name(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Color(_) => "RGB",
        NodeKind::Value(_) => "Value",
        NodeKind::Image { .. } => "Image Texture",
        NodeKind::Multiply => "Mix (Multiply)",
        NodeKind::MultiplyValue => "Math (Multiply)",
        NodeKind::SeparateRgb => "Separate RGB",
        NodeKind::NormalMap { .. } => "Normal Map",
        NodeKind::MixColor { .. } => "Mix",
        NodeKind::Math { .. } => "Math",
        NodeKind::Invert => "Invert Color",
        NodeKind::Fresnel { .. } => "Fresnel",
        NodeKind::LayerWeight { .. } => "Layer Weight",
        NodeKind::MapRange { .. } => "Map Range",
        NodeKind::Gradient { .. } => "Gradient Texture",
        NodeKind::SeparateXyz => "Separate XYZ",
        NodeKind::CombineXyz(_) => "Combine XYZ",
        NodeKind::CombineRgb(_) => "Combine RGB",
        NodeKind::Noise { .. } => "Noise Texture",
        NodeKind::Voronoi { .. } => "Voronoi Texture",
        NodeKind::Checker { .. } => "Checker Texture",
        NodeKind::Wave { .. } => "Wave Texture",
        NodeKind::Bump { .. } => "Bump",
        NodeKind::Bevel { .. } => "Bevel",
        NodeKind::ColorRamp { .. } => "Color Ramp",
        NodeKind::TexCoord => "Texture Coordinate",
        NodeKind::Mapping { .. } => "Mapping",
        NodeKind::Reroute { .. } => "Reroute",
        NodeKind::Frame { .. } => "Frame",
        NodeKind::Surface { .. } => "Principled BSDF",
        NodeKind::Group(_) => "Group",
    }
}

// --- mute --------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct MuteNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// The nodes to toggle mute on, by index.
    pub nodes: Vec<u32>,
}

/// Toggles muted state on the selected shader nodes (`M` in the node editor).
/// The Surface output node is never muted.
pub struct MuteNodes;

impl Operator for MuteNodes {
    type Params = MuteNodesParams;
    fn id() -> &'static str {
        "node.mute"
    }
    fn label() -> &'static str {
        "Mute Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut changed = false;
        for &idx in &params.nodes {
            if let Some(node) = graph.nodes.get_mut(idx as usize) {
                if !matches!(node.kind, NodeKind::Surface { .. } | NodeKind::Frame { .. }) {
                    node.muted = !node.muted;
                    changed = true;
                }
            }
        }
        Ok(if changed {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

// --- remove ------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct RemoveNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    /// The nodes, by index.
    pub nodes: Vec<u32>,
}

/// Removes nodes and every wire touching them. The surface is never removed.
pub struct RemoveNodes;

impl Operator for RemoveNodes {
    type Params = RemoveNodesParams;
    fn id() -> &'static str {
        "node.remove"
    }
    fn label() -> &'static str {
        "Delete Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut doomed: Vec<usize> = params
            .nodes
            .iter()
            .map(|n| *n as usize)
            .filter(|n| {
                graph
                    .nodes
                    .get(*n)
                    .is_some_and(|node| !matches!(node.kind, NodeKind::Surface { .. }))
            })
            .collect();
        if doomed.is_empty() {
            return Ok(OpResult::Cancelled);
        }
        // Highest first, so each removal leaves the indices still to come
        // pointing at the nodes they meant.
        doomed.sort_unstable();
        doomed.dedup();
        for node in doomed.into_iter().rev() {
            graph.remove_node(node);
        }
        Ok(OpResult::Finished)
    }
}

// --- link and unlink ---------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct LinkNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    #[param(min = 0.0)]
    pub from_node: u32,
    #[param(min = 0.0)]
    pub from_socket: u32,
    #[param(min = 0.0)]
    pub to_node: u32,
    #[param(min = 0.0)]
    pub to_socket: u32,
}

/// Connects an output to an input, replacing whatever fed that input.
///
/// A link the graph refuses — mismatched types, a cycle, a socket that is not
/// there — is a cancel with nothing to undo, not an error: dropping a wire in
/// the wrong place is an ordinary gesture.
pub struct LinkNodes;

impl Operator for LinkNodes {
    type Params = LinkNodesParams;
    fn id() -> &'static str {
        "node.link"
    }
    fn label() -> &'static str {
        "Link Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let link = Link {
            from_node: params.from_node as usize,
            from_socket: params.from_socket as usize,
            to_node: params.to_node as usize,
            to_socket: params.to_socket as usize,
        };
        if graph.links.contains(&link) {
            return Ok(OpResult::Cancelled);
        }
        match graph.link(link) {
            Ok(()) => Ok(OpResult::Finished),
            Err(_) => Ok(OpResult::Cancelled),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct UnlinkParams {
    #[param(min = 0.0)]
    pub slot: u32,
    #[param(min = 0.0)]
    pub to_node: u32,
    #[param(min = 0.0)]
    pub to_socket: u32,
}

/// Disconnects whatever feeds one input. The input falls back to its own value.
pub struct Unlink;

impl Operator for Unlink {
    type Params = UnlinkParams;
    fn id() -> &'static str {
        "node.unlink"
    }
    fn label() -> &'static str {
        "Disconnect"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let before = graph.links.len();
        graph.links.retain(|l| {
            !(l.to_node == params.to_node as usize && l.to_socket == params.to_socket as usize)
        });
        Ok(if graph.links.len() == before {
            OpResult::Cancelled
        } else {
            OpResult::Finished
        })
    }
}

// --- move --------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct TranslateNodesParams {
    #[param(min = 0.0)]
    pub slot: u32,
    pub nodes: Vec<u32>,
    /// How far, in graph units.
    pub x: f64,
    pub y: f64,
}

/// Moves nodes. One step for a whole drag: the editor moves them on screen
/// while the pointer is down and sends this when it lets go.
pub struct TranslateNodes;

impl Operator for TranslateNodes {
    type Params = TranslateNodesParams;
    fn id() -> &'static str {
        "node.translate"
    }
    fn label() -> &'static str {
        "Move Nodes"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        if params.x == 0.0 && params.y == 0.0 {
            return Ok(OpResult::Cancelled);
        }
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let mut moved = false;
        let mut seen = std::collections::HashSet::new();
        for node in &params.nodes {
            if !seen.insert(*node) {
                continue;
            }
            if let Some(node) = graph.nodes.get_mut(*node as usize) {
                node.position[0] += params.x as f32;
                node.position[1] += params.y as f32;
                moved = true;
            }
        }
        Ok(if moved {
            OpResult::Finished
        } else {
            OpResult::Cancelled
        })
    }
}

// --- values ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct SetNodeColorParams {
    #[param(min = 0.0)]
    pub slot: u32,
    #[param(min = 0.0)]
    pub node: u32,
    /// Which of the node's colours. Zero for an RGB node's own colour, a
    /// surface's base colour and a checker's first; one for a checker's
    /// second. A Color Ramp's stops by number.
    #[param(min = 0.0)]
    pub field: u32,
    /// As a swatch shows it, the way `material.set_properties` takes it.
    #[param(color)]
    pub color: [f64; 3],
}

impl Default for SetNodeColorParams {
    fn default() -> Self {
        Self {
            slot: 0,
            node: 0,
            field: 0,
            color: [0.8, 0.8, 0.8],
        }
    }
}

/// Sets a colour a node holds.
pub struct SetNodeColor;

impl Operator for SetNodeColor {
    type Params = SetNodeColorParams;
    fn id() -> &'static str {
        "node.set_color"
    }
    fn label() -> &'static str {
        "Set Node Color"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(node) = graph.nodes.get_mut(params.node as usize) else {
            return Ok(OpResult::Cancelled);
        };
        // Through the same conversion the material panel uses: a reflectance
        // picked from a swatch.
        let colour = kreate_math::Srgb::new(
            params.color[0] as f32,
            params.color[1] as f32,
            params.color[2] as f32,
        )
        .as_reflectance();
        match (&mut node.kind, params.field) {
            (NodeKind::Color(c), 0) => *c = colour,
            (NodeKind::Surface { base_color, .. }, 0) => *base_color = colour,
            (NodeKind::Surface { emission, .. }, 1) => {
                let peak = emission.r.max(emission.g).max(emission.b);
                let strength = if peak > 1e-6 { peak } else { 1.0 };
                *emission = kreate_math::SceneRgb {
                    r: colour.r * strength,
                    g: colour.g * strength,
                    b: colour.b * strength,
                };
            }
            (NodeKind::Surface { sheen_color, .. }, 2) => *sheen_color = colour,
            (NodeKind::Frame { color, .. }, 0) => *color = colour,
            (NodeKind::Checker { color1, .. }, 0) => *color1 = colour,
            (NodeKind::Checker { color2, .. }, 1) => *color2 = colour,
            (NodeKind::ColorRamp { stops, .. }, i) if (i as usize) < stops.len() => {
                stops[i as usize].1 = colour
            }
            _ => return Ok(OpResult::Cancelled),
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetNodeValueParams {
    #[param(min = 0.0)]
    pub slot: u32,
    #[param(min = 0.0)]
    pub node: u32,
    /// Which of the node's numbers: zero for a Value node's value and a Normal
    /// Map's strength; one and two for a surface's metallic and roughness —
    /// the numbering `NodeKind::values` uses, less the surface's colour. A
    /// texture's scale is zero; a Noise's detail, roughness and distortion
    /// one to three, a Voronoi's randomness one, and a Wave's distortion,
    /// detail, detail scale and bands-or-rings one to four. An image's
    /// projection (zero by UV, one box) is zero, its box blend and scale one
    /// and two. A bump's strength and distance are zero and one. A Color Ramp's
    /// blending is zero, its number of stops one, and each stop's position
    /// two onwards; a Mapping's location, rotation and scale are zero to
    /// eight, three each. A Fresnel's IOR and a Layer Weight's blend are
    /// zero; a Map Range's value, from-min, from-max, to-min and to-max zero
    /// to four; a Gradient's kind zero; a Combine's three numbers zero to two.
    #[param(min = 0.0)]
    pub field: u32,
    pub value: f64,
}

/// Sets a number a node holds.
pub struct SetNodeValue;

impl Operator for SetNodeValue {
    type Params = SetNodeValueParams;
    fn id() -> &'static str {
        "node.set_value"
    }
    fn label() -> &'static str {
        "Set Node Value"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        let Some(node) = graph.nodes.get_mut(params.node as usize) else {
            return Ok(OpResult::Cancelled);
        };
        let v = params.value as f32;
        match (&mut node.kind, params.field) {
            (NodeKind::Value(x), 0) => *x = v,
            (NodeKind::NormalMap { strength }, 0) => *strength = v.max(0.0),
            (NodeKind::MixColor { factor }, 0) => *factor = v.clamp(0.0, 1.0),
            (NodeKind::Math { op, .. }, 0) => {
                *op = kreate_scene::shader::MathOp::from_index(v.round().max(0.0) as u32)
            }
            (NodeKind::Math { a, .. }, 1) => *a = v,
            (NodeKind::Math { b, .. }, 2) => *b = v,
            (NodeKind::Surface { metallic, .. }, 1) => *metallic = v.clamp(0.0, 1.0),
            (NodeKind::Surface { roughness, .. }, 2) => *roughness = v.clamp(0.0, 1.0),
            (NodeKind::Surface { transmission, .. }, 3) => *transmission = v.clamp(0.0, 1.0),
            (NodeKind::Surface { ior, .. }, 4) => *ior = v.clamp(1.0, 4.0),
            (NodeKind::Surface { coat, .. }, 5) => *coat = v.clamp(0.0, 1.0),
            (NodeKind::Surface { coat_roughness, .. }, 6) => *coat_roughness = v.clamp(0.0, 1.0),
            (NodeKind::Surface { alpha, .. }, 7) => *alpha = v.clamp(0.0, 1.0),
            (NodeKind::Surface { clip, .. }, 8) => *clip = v.clamp(0.0, 1.0),
            (NodeKind::Surface { specular, .. }, 9) => *specular = v.clamp(0.0, 2.0),
            (NodeKind::Surface { emission, .. }, 10) => {
                let s = v.max(0.0);
                let peak = emission.r.max(emission.g).max(emission.b);
                let (tr, tg, tb) = if peak > 1e-6 {
                    (emission.r / peak, emission.g / peak, emission.b / peak)
                } else {
                    (1.0, 1.0, 1.0)
                };
                *emission = kreate_math::SceneRgb {
                    r: tr * s,
                    g: tg * s,
                    b: tb * s,
                };
            }
            (NodeKind::Noise { scale, .. }, 0)
            | (NodeKind::Voronoi { scale, .. }, 0)
            | (NodeKind::Checker { scale, .. }, 0)
            | (NodeKind::Wave { scale, .. }, 0) => *scale = v,
            (NodeKind::Noise { detail, .. }, 1) | (NodeKind::Wave { detail, .. }, 2) => {
                *detail = v.clamp(0.0, 15.0)
            }
            (NodeKind::Noise { roughness, .. }, 2) => *roughness = v.clamp(0.0, 1.0),
            (NodeKind::Noise { distortion, .. }, 3) | (NodeKind::Wave { distortion, .. }, 1) => {
                *distortion = v
            }
            (NodeKind::Voronoi { randomness, .. }, 1) => *randomness = v.clamp(0.0, 1.0),
            (NodeKind::Wave { detail_scale, .. }, 3) => *detail_scale = v,
            (NodeKind::ColorRamp { interpolation, .. }, 0) => {
                *interpolation =
                    kreate_scene::shader::RampMode::from_index(v.round().max(0.0) as u32)
            }
            (NodeKind::ColorRamp { count, .. }, 1) => {
                *count = (v.round() as i64).clamp(2, kreate_scene::shader::RAMP_STOPS as i64) as u8
            }
            (NodeKind::ColorRamp { stops, .. }, i) if (2..2 + stops.len() as u32).contains(&i) => {
                stops[i as usize - 2].0 = v.clamp(0.0, 1.0)
            }
            (
                NodeKind::Mapping {
                    location,
                    rotation,
                    scale,
                },
                i,
            ) if i < 9 => {
                let i = i as usize;
                [location, rotation, scale][i / 3][i % 3] = v
            }
            (NodeKind::Bump { strength, .. }, 0) => *strength = v.clamp(0.0, 1.0),
            (NodeKind::Bump { distance, .. }, 1) => *distance = v,
            (NodeKind::Bevel { radius, .. }, 0) => *radius = v.max(0.0),
            (NodeKind::Bevel { samples, .. }, 1) => {
                *samples = (v.round() as i64).clamp(1, 16) as u32
            }
            (NodeKind::Image { projection, .. }, 0) => {
                *projection =
                    kreate_scene::shader::Projection::from_index(v.round().max(0.0) as u32)
            }
            (NodeKind::Image { blend, .. }, 1) => *blend = v.clamp(0.0, 1.0),
            (NodeKind::Image { scale, .. }, 2) => *scale = v,
            (NodeKind::Fresnel { ior }, 0) => *ior = v.max(0.0),
            (NodeKind::LayerWeight { blend }, 0) => *blend = v.clamp(0.0, 1.0),
            (
                NodeKind::MapRange {
                    value,
                    from_min,
                    from_max,
                    to_min,
                    to_max,
                },
                i,
            ) if i < 5 => *[value, from_min, from_max, to_min, to_max][i as usize] = v,
            (NodeKind::Gradient { kind }, 0) => {
                *kind = kreate_scene::shader::GradientKind::from_index(v.round().max(0.0) as u32)
            }
            (NodeKind::CombineXyz(c) | NodeKind::CombineRgb(c), i) if i < 3 => c[i as usize] = v,
            (NodeKind::Wave { kind, .. }, 4) => {
                *kind = kreate_scene::shader::WaveKind::from_index(v.round().max(0.0) as u32)
            }
            (NodeKind::Frame { size, .. }, 0) => size[0] = v.clamp(120.0, 2000.0),
            (NodeKind::Frame { size, .. }, 1) => size[1] = v.clamp(80.0, 2000.0),
            _ => return Ok(OpResult::Cancelled),
        }
        Ok(OpResult::Finished)
    }
}

#[derive(Clone, Debug, Default, PartialEq, OpParams)]
pub struct SetNodeImageParams {
    #[param(min = 0.0)]
    pub slot: u32,
    #[param(min = 0.0)]
    pub node: u32,
    /// The image's identity, in decimal; empty for none. See
    /// `SetMaterialImageParams::uid` on why an identity.
    pub uid: String,
}

/// Points an Image Texture node at an image, or at none.
pub struct SetNodeImage;

impl Operator for SetNodeImage {
    type Params = SetNodeImageParams;
    fn id() -> &'static str {
        "node.set_image"
    }
    fn label() -> &'static str {
        "Set Node Image"
    }
    fn poll(_ctx: &Context, doc: &Document) -> bool {
        any_graph(doc)
    }
    fn execute(
        params: &Self::Params,
        doc: &mut DocMut<'_>,
        _ctx: &Context,
    ) -> Result<OpResult, OpError> {
        let image = match params.uid.trim() {
            "" => None,
            text => {
                let Ok(raw) = text.parse::<u64>() else {
                    return Ok(OpResult::Cancelled);
                };
                match doc
                    .document()
                    .image_by_uid(kreate_scene::Uid::from_raw(raw))
                {
                    Some(image) => Some(image),
                    None => return Ok(OpResult::Cancelled),
                }
            }
        };
        let Some(graph) = graph_in(doc, params.slot) else {
            return Ok(OpResult::Cancelled);
        };
        match graph
            .nodes
            .get_mut(params.node as usize)
            .map(|n| &mut n.kind)
        {
            Some(NodeKind::Image { image: slot, .. }) => {
                if *slot == image {
                    return Ok(OpResult::Cancelled);
                }
                *slot = image;
                Ok(OpResult::Finished)
            }
            _ => Ok(OpResult::Cancelled),
        }
    }
}

/// The material being edited in `slot`, for callers that want its id.
pub fn material_of(doc: &Document, slot: u32) -> Option<MaterialId> {
    material_in_slot(doc, slot)
}
