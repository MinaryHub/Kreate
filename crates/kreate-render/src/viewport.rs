//! Pipelines and the viewport pass list.
//!
//! Deliberately a hand-written list of passes rather than a general render graph.
//! An editor's pass structure is small, stable, and its ordering carries meaning
//! — the overlay layering *is* the interaction design. A declarative graph would
//! be a tax paid up front for flexibility that is not needed, and a real DAG
//! scheduler is never needed at all on a single queue.

use bytemuck::{Pod, Zeroable};
use glam::{DAffine3, Mat3, Mat4, Vec4};

use crate::camera::{Camera, Projection};
use crate::cluster_cull::{ClusterCull, CullDraws, CullView, Pass};
use crate::gpu::{self, DEPTH_CLEAR, DEPTH_FORMAT};
use crate::hiz::HiZ;
use crate::kept::{number_of, recording, Candidate, Formats, Kept};
use crate::lod::{Budget, Detail, ViewSize};
use crate::mesh_gpu::{ElementFlags, MeshCounts, RenderMeshCpu};
use crate::mesh_store::{Arrays, MeshStore, Part};
use crate::palette;
use crate::picking::PickDomain;
use crate::shadow::Mark;
use kreate_math::Aabb;
use std::sync::Arc;

/// How opaque a surface is in X-ray: Blender's default half, a little less so
/// an edge behind two surfaces still reads.
const XRAY_ALPHA: f32 = 0.4;

/// How the solid pass shades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadingMode {
    /// Three camera-relative lights, baked into `solid.wgsl`.
    ///
    /// Kept, and not a legacy path. While modelling, light that shows the
    /// *shape* is the right light — a scene lit for a render is often a scene
    /// you cannot model in, and §4.13 judged this correctly the first time.
    Studio,
    /// No light at all: every surface its plain colour, Blender's Flat.
    Flat,
    /// Edges only, every one of them — the surfaces are not drawn, so the
    /// back of the model shows through, as Blender's Wireframe does.
    Wireframe,
    /// The scene's own lights, one BRDF, through the display transform.
    ///
    /// Shades into a linear `Rgba16Float` target and resolves it in a
    /// fullscreen pass, because the transform belongs at the end on a linear
    /// image — per fragment it would apply before blending, which is the bug
    /// §2.1 records as compositing seven times too dark.
    Rendered,
    /// Blender's Material Preview: the materials as the rendered view shades
    /// them — the same passes — under a light of the application's own
    /// rather than the scene's, so a material can be judged before the scene
    /// has any lamps. The caller hands over that light; the renderer treats
    /// this as the rendered view in all but the path tracer.
    Material,
}

/// Which wires are drawn: every mesh's edges, and the objects drawn only as
/// wire (a boolean's cutters). The rendered view shows none — it is the
/// picture as it will be rendered, and a render has no wireframe.
/// How much of the light canvas's light a grid line keeps in the lit views:
/// dark enough to read through the display transform, light enough to stay
/// a floor and not a drawing.
const LIT_LIGHT_GRID_SHARE: f32 = 0.45;

/// How many unchanged frames make a view still enough to trace: twelve,
/// most of the raster mean, so a drag that pauses or a press before the
/// pointer moves is not taken for rest — two flipped between the two
/// pictures at the start of every turn. Under the raster mean's sixteen,
/// which is when a still view stops being drawn and would stop counting.
const STILL_FRAMES: u32 = 12;

/// The most seconds a frame traces the first of a view that changed for, where
/// it goes by time: see [`Viewport::path_trace_seconds`].
const NEW_VIEW: f64 = 0.012;

/// Seven pictures a second are no longer a movement: see
/// [`Viewport::path_trace_patience`].
const TOO_SLOW: f64 = 0.15;

/// How many pixels a frame traces with a shader that has not been timed: next
/// to nothing for a fast device, and a tenth of a second of an integrated one
/// whose driver has only made it in a hurry yet.
const UNTRIED: f64 = 16_384.0;

/// And on a device that keeps no time, and will never say.
const UNTIMED: f64 = 262_144.0;

pub fn wires_shown(shading: ShadingMode, overlay: bool) -> (bool, bool) {
    match shading {
        ShadingMode::Rendered => (false, false),
        ShadingMode::Wireframe => (true, true),
        // The overlay's toggle decides in every lit-by-the-viewport mode, the
        // material preview too: it is the view the application works in.
        // The application starts it on; off, the preview draws only a
        // part's edges, as a CAD program does.
        _ => (overlay, true),
    }
}

impl ShadingMode {
    /// Whether the picture goes through the lit, scene-linear passes: the
    /// rendered view and the material preview.
    pub fn lit(self) -> bool {
        matches!(self, ShadingMode::Rendered | ShadingMode::Material)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    params: [f32; 4],
    /// The camera's right, up and back in the world, for lights that turn
    /// with the view.
    camera_right: [f32; 4],
    camera_up: [f32; 4],
    camera_back: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ObjectData {
    model: [[f32; 4]; 4],
    normal_col0: [f32; 4],
    normal_col1: [f32; 4],
    normal_col2: [f32; 4],
    base_color: [f32; 4],
    /// x: one to colour the surface by the weight in its first UV coordinate,
    /// Blender's weight-paint ramp, instead of by `base_color`.
    paint: [f32; 4],
    /// The studio and flat colour of each of the first eight material slots,
    /// linear: what a run of faces on that slot is drawn in. See
    /// [`Draw::colors`].
    slot_colors: [[f32; 4]; SOLID_SLOTS],
    /// The image layer each slot shows when the solid modes show textures,
    /// four to a `vec4`; below zero for none. See [`Draw::layers`].
    slot_layers: [[f32; 4]; SOLID_SLOTS / 4],
}

/// How many material slots the studio and flat modes colour apart; faces on
/// later slots take the last one's colour.
pub const SOLID_SLOTS: usize = 8;

/// Per-draw data for the rendered pass. Matches `RenderedObject` in
/// `rendered.wgsl`.
///
/// Separate from [`ObjectData`] rather than widening it, so the studio path is
/// untouched: its uniform is a hot, per-draw write in every frame of a drag,
/// and growing it by sixteen bytes for a mode that is off would be a cost paid
/// by the mode that is on.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct RenderedObject {
    model: [[f32; 4]; 4],
    normal_col0: [f32; 4],
    normal_col1: [f32; 4],
    normal_col2: [f32; 4],
}

/// What the rendered pass needs to know about the frame.
///
/// Matches `Shading` in `shading.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ShadingGlobals {
    /// How many tiles across the target is, and how long one tile's list can
    /// be. See `crate::tiles`.
    ///
    /// The light *count* used to live here and does not any more: the shading
    /// loop reads a tile's list, and how long that list is the cull pass's
    /// answer. A count here would be a second opinion about the same question,
    /// written every frame and read by nobody.
    tiles_across: u32,
    tile_capacity: u32,
    /// The drawn region in the rendered view, zero outside it.
    region: [u32; 2],
    /// rgb: the world's radiance, linear. w: nonzero when an environment cube
    /// is bound. See `shading.wgsl`.
    world: [f32; 4],
    /// x, y: the cosine and sine of the world's rotation. z: the roughest mip.
    environment: [f32; 4],
    /// Irradiance coefficients. See `crate::environment::irradiance_sh9`.
    sh9: [[f32; 4]; 9],
    /// Turns a clip position back into a world direction. See `shading.wgsl`.
    inv_view_proj: [[f32; 4]; 4],
    /// This frame's camera, for contact shadows. See `shading.wgsl`.
    view_proj: [[f32; 4]; 4],
    /// x: contact shadows on.
    flags: [f32; 4],
    /// What is seen behind the scene, top of the frame (rgb, and w nonzero
    /// when there is a backdrop) and bottom. See `shading.wgsl`.
    backdrop: [f32; 4],
    backdrop_low: [f32; 4],
    /// See [`crate::fog::Fog::packed`].
    fog: [f32; 4],
    fog_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MarkerGlobals {
    view_proj: [[f32; 4]; 4],
    /// xy: viewport size in pixels. z: relative depth offset toward the
    /// viewer. w: unused.
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct EdgeGlobals {
    view_proj: [[f32; 4]; 4],
    params: [f32; 4],
    /// The three edge diagnostics, linear RGBA.
    ///
    /// Per frame rather than per object: they never vary by object, and they
    /// belong in the palette rather than in the shader so a contrast change is
    /// one edit instead of a hunt through WGSL.
    non_manifold_color: [f32; 4],
    seam_color: [f32; 4],
    sharp_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct EdgeObject {
    model: [[f32; 4]; 4],
    base_color: [f32; 4],
    selected_color: [f32; 4],
    flags_params: [f32; 4],
    /// x: only the selected edges (see [`EdgeShow::Selected`]). y: only the
    /// shape's. z: those as much fainter as they lie closer than `fade.z`. w:
    /// a selected edge shows as one, for the mesh's elements are shown.
    show: [f32; 4],
    /// x: the density fade of the draw as a whole. y: that of its lines over
    /// smooth surfaces, on top. z: how long one of them is on screen, in widths
    /// of its line, when it is all there; 0 for however long.
    fade: [f32; 4],
}

/// Which of a draw's edges the wireframe pass draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeShow {
    None,
    All,
    /// The wireframe overlay is off, but the mesh is being edited: its
    /// selected edges still show — what is selected has to be seen, or an
    /// edge selection is invisible in every view but the wireframe one.
    Selected,
    /// The material preview: the shape's edges, and the selected ones.
    Features,
    /// The same as part of the wireframe overlay, in its colours: see
    /// [`Draw::shape_only`].
    Shape,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ElementGlobals {
    view_proj: [[f32; 4]; 4],
    params: [f32; 4],
    layers: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ElementObject {
    model: [[f32; 4]; 4],
    selected_color: [f32; 4],
    unselected_color: [f32; 4],
    /// x: whether the rubber-band preview applies to this draw.
    ///
    /// Per draw rather than compared against an object id in the shader: the
    /// preview belongs to the one object being edited, and a flag the caller
    /// already knows is cheaper than an id round trip through two uniforms.
    flags: [f32; 4],
}

/// What a rubber-band drag would select, for the overlays to draw.
///
/// The bitset the compute reduction just produced, read directly. That is the
/// point of it being a bitset rather than a list: the highlight follows the drag
/// with no readback and no upload, so what the user sees during the drag is
/// literally what the commit will apply.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PreviewParams {
    /// x: preview active. y: domain — 0 vert, 1 edge, 2 face. z: whether the
    /// drag removes rather than adds. w: how many elements the bitset covers.
    mode: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct IdGlobals {
    view_proj: [[f32; 4]; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct IdObject {
    model: [[f32; 4]; 4],
    /// x: object id plus one. Zero is reserved for "nothing here", which is what
    /// lets an untouched id pixel mean a miss rather than object zero.
    ids: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GroundGlobals {
    view_proj: [[f32; 4]; 4],
    inv_view_row0: [f32; 4],
    inv_view_row1: [f32; 4],
    inv_view_row2: [f32; 4],
    eye_and_tan: [f32; 4],
    /// Aspect, perspective or not, the floor's eye-relative height, and how
    /// dark the darkest shadow is.
    params: [f32; 4],
    light_view_proj: [[f32; 4]; 4],
    /// Metres per unit of stored depth, metres per texel, the layer, and the
    /// height over which a shadow fades.
    light: [f32; 4],
    /// How far the shadow spreads from the footprint, in metres, and how far
    /// a shifted lens slides the picture, in NDC.
    extra: [f32; 4],
}

/// A shadow map to draw this frame: into which layer, and which draws, with
/// whether each is in the light's frame.
struct ShadowJob {
    layer: usize,
    draws: Vec<(u32, bool)>,
    drawn: crate::shadow::Drawn,
}

/// How much wider than the picture what is drawn is looked for, in half
/// widths: a wire or a vertex dot reaches a few pixels past its mesh's box.
const FRAME_MARGIN: f32 = 0.02;

/// The floor the ground shadow lies on and the map that casts onto it.
#[derive(Clone, Copy, Debug)]
struct GroundFrame {
    view: crate::shadow::ShadowView,
    /// The floor's height, eye-relative.
    floor: f32,
    /// How tall what stands on it is, for how far up a shadow still falls.
    height: f32,
    /// How far the soft edge reaches out from the footprint, in metres.
    spread: f32,
}

/// How dark the ground shadow is where a part stands on the floor: enough to
/// set it down, not so much that it reads as a hole.
const GROUND_SHADOW_OPACITY: f32 = 0.5;

/// How far above the floor a draw's top must reach to cast onto it, in
/// metres: a millimetre, so a plane lying on the floor is floor.
const GROUND_CLEARANCE: f32 = 1e-3;

/// How deep what is drawn may reach into the grid's floor, for how tall it is,
/// before the ground shadow's floor goes down with it: the foot of a walking
/// figure dips under the ground by a centimetre here and there, and the floor
/// is not to go up and down with its steps.
const GROUND_SINK: f32 = 0.03;

/// How far below the grid the ground shadow's floor lies under what reaches
/// from `lowest` to `highest`, both above the grid: not at all where that
/// stands on the grid or only dips into it, and else at its foot. From the one
/// to the other without a step, for a thing on its way down.
fn ground_below_grid(lowest: f32, highest: f32) -> f32 {
    let dip = -lowest;
    let free = (highest - lowest).max(0.0) * GROUND_SINK;
    if dip <= free {
        return 0.0;
    }
    dip * ((dip - free) / free.max(1e-6)).min(1.0)
}

/// The most the ground shadow was fitted to since the scene began to play. See
/// [`Viewport::plays`].
#[derive(Clone, Copy, Debug, Default)]
struct GroundHeld {
    /// How far below the grid its floor went.
    below: f32,
    height: f32,
    spread: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GridGlobals {
    view_proj: [[f32; 4]; 4],
    inv_view_row0: [f32; 4],
    inv_view_row1: [f32; 4],
    inv_view_row2: [f32; 4],
    eye_and_tan: [f32; 4],
    params: [f32; 4],
    /// The lattice and the two visible axis lines, linear RGBA.
    ///
    /// Passed in rather than written into the shader so the axis colours are
    /// the same three values the interface puts on a numeric field. A grid
    /// whose X is a different red from the X in the transform panel teaches
    /// the user nothing.
    line_color: [f32; 4],
    axis_x_color: [f32; 4],
    axis_y_color: [f32; 4],
}

/// Which contents a mesh's buffers hold, as a number no other contents have.
///
/// What tells a still view that a draw is the one its mean is made of. Not
/// the mesh's address: a mesh moves in memory without changing, which began
/// the mean again for nothing, and a new one can take an old one's place.
///
/// Shared with what writes the buffers on the GPU — a skin, a drag, a sculpt
/// stroke — so that a dispatch says so without its caller having to.
#[derive(Clone, Debug)]
pub(crate) struct Stamp(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl Stamp {
    fn new() -> Self {
        Self(std::sync::Arc::new(Self::next().into()))
    }

    fn next() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// The buffers hold something else now.
    pub(crate) fn touch(&self) {
        self.0
            .store(Self::next(), std::sync::atomic::Ordering::Relaxed);
    }

    fn get(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A mesh resident on the GPU.
///
/// The arrays are separate rather than interleaved so that the hot ones can be
/// rewritten without touching the cold ones — see `mesh_gpu`. Which buffers
/// they are in is up to [`crate::mesh_store`].
pub struct GpuMesh {
    /// Changed by every write that changes how the surface is drawn. The
    /// element flags are not one: only the overlays read those, and they are
    /// drawn over the mean rather than into it.
    pub(crate) stamp: Stamp,
    /// Which mesh this is: a number no other has, and so which places in the
    /// buffers.
    pub(crate) made: u64,
    /// Its vertices, indices and the rest.
    ///
    /// The surface coordinates and the colours are always there, zeroed and
    /// white for a mesh without. A pipeline's vertex layout is fixed, so "has
    /// UVs or not" would otherwise be two pipelines per material — a scene
    /// would compile twice the shaders to save eight bytes a vertex on the
    /// meshes that are not textured.
    ///
    /// The three flag arrays stand by themselves so that a selection change is
    /// a write to *these* and nothing else. That is the load-bearing part of
    /// the split: a renderer that rebuilds geometry when a selection changes
    /// turns one click on a dense mesh into a visible stall, and rubber-band
    /// selection into a slideshow.
    pub(crate) arrays: Arrays,
    /// Positions as storage, plus the edge list and its flags.
    ///
    /// Per-*mesh*, unlike the transform: geometry is shared between linked
    /// duplicates, and only the transform differs.
    edge_bind: wgpu::BindGroup,
    /// Everything the id pass, the face fill and the vertex points read:
    /// positions, the index stream, the triangle-to-face map, the edge list, the
    /// vertex map and the per-element flags.
    id_bind: wgpu::BindGroup,
    pub counts: MeshCounts,
    /// The runs of triangles that share a material slot.
    ///
    /// Kept on the CPU rather than uploaded: they are draw-call arguments, not
    /// data a shader reads. One run for almost every mesh, so the rendered
    /// pass's loop over them costs nothing until a model actually has a second
    /// material on it.
    pub submeshes: Vec<crate::mesh_gpu::Submesh>,
    /// Render vertices after the normal split, which is what the position buffer
    /// holds. Distinct from `counts.verts`, which counts *mesh* vertices.
    pub render_verts: u32,
    pub color: Vec4,
    /// Object-space bounds, for the screen-size decision. See [`crate::lod`].
    pub bounds: Aabb,
    /// The cluster records, for the cull. Nothing of its own for a mesh with
    /// no clusters.
    cluster_bind: wgpu::BindGroup,
    /// Positions, normals, records and the cluster index stream, for the draw
    /// of a mesh that has clusters.
    cluster_draw_bind: Option<wgpu::BindGroup>,
    /// How many clusters this mesh has.
    pub cluster_count: u32,
    /// Corner-to-render-vertex mapping from upload time, enabling O(corners)
    /// in-place UV buffer rewrites when vertex splits have not changed.
    corner_render: Box<[u32]>,
    /// Static edge topology/feature bits (`BOUNDARY | NON_MANIFOLD | FEATURE`)
    /// cached at upload time so selection clicks skip `corner_edges()` and
    /// Newell face-normal passes.
    edge_topo_flags: Box<[u32]>,
}

/// The per-mesh bind group layouts a `GpuMesh` needs.
///
/// Grouped rather than passed one by one: every pass that reads geometry from
/// storage adds one, and a function taking four layouts in a row is a call site
/// nobody can read.
pub struct MeshLayouts {
    pub edge: wgpu::BindGroupLayout,
    pub id: wgpu::BindGroupLayout,
    /// The cull's view of a mesh: its cluster records alone.
    pub cluster: wgpu::BindGroupLayout,
    /// The cluster draw's view: positions, normals, records and indices.
    pub cluster_draw: wgpu::BindGroupLayout,
    /// Where the meshes made with these are.
    pub(crate) store: Arc<MeshStore>,
    /// What stands for the cluster records of a mesh without.
    no_clusters: std::sync::OnceLock<wgpu::BindGroup>,
}

impl MeshLayouts {
    /// The cull binds a mesh's cluster records before it knows how many there
    /// are, so a mesh without has something bound too: the same for all.
    fn no_clusters(&self, device: &wgpu::Device) -> wgpu::BindGroup {
        let make = || {
            let none = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("no clusters"),
                size: std::mem::size_of::<crate::cluster::Cluster>() as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("no clusters"),
                layout: &self.cluster,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: none.as_entire_binding(),
                }],
            })
        };
        self.no_clusters.get_or_init(make).clone()
    }
}

impl GpuMesh {
    /// Another number when a draw of its surface is recorded another way:
    /// from other buffers, or in other runs. What is in the buffers is no
    /// part of that.
    fn mark(&self) -> Mark {
        self.submeshes.iter().fold(
            Mark::default()
                .and(self.made)
                .and(u64::from(self.counts.triangles)),
            |mark, run| {
                mark.and(u64::from(run.slot))
                    .and(u64::from(run.start))
                    .and(u64::from(run.count))
            },
        )
    }

    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layouts: &MeshLayouts,
        cpu: &RenderMeshCpu,
        color: Vec4,
    ) -> Self {
        let arrays = layouts.store.put(device, queue, &[cpu]).pop();
        Self::over(device, layouts, arrays.expect("one for one"), cpu, color)
    }

    /// Reads `meshes` and uploads them, each with its colour, in the order
    /// they come in: far sooner than one after the other. `read` is given
    /// what was read of each, for whoever else has a use for it.
    ///
    /// Some at a time: a document just opened has them all to do, and all of
    /// them at once would be a second copy of it in memory.
    pub fn upload_all(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layouts: &MeshLayouts,
        meshes: &[(&kreate_mesh::MeshData, Vec4)],
        mut read: impl FnMut(usize, RenderMeshCpu),
    ) -> Vec<Self> {
        use rayon::prelude::*;
        /// How many corners are read before any is sent.
        const AT_ONCE: u64 = 2_000_000;
        let mut out = Vec::with_capacity(meshes.len());
        let mut rest = meshes;
        while !rest.is_empty() {
            let mut corners = 0;
            let some = rest
                .iter()
                .take_while(|(mesh, _)| {
                    let room = corners < AT_ONCE;
                    corners += u64::from(mesh.num_corners());
                    room
                })
                .count();
            let (now, later) = rest.split_at(some);
            rest = later;
            let cpus: Vec<RenderMeshCpu> = now
                .par_iter()
                .map(|(mesh, _)| RenderMeshCpu::extract(mesh))
                .collect();
            let arrays = layouts
                .store
                .put(device, queue, &cpus.iter().collect::<Vec<_>>());
            for ((arrays, cpu), (_, color)) in arrays.into_iter().zip(cpus).zip(now) {
                let i = out.len();
                out.push(Self::over(device, layouts, arrays, &cpu, *color));
                read(i, cpu);
            }
        }
        out
    }

    /// The mesh whose arrays these are.
    fn over(
        device: &wgpu::Device,
        layouts: &MeshLayouts,
        arrays: Arrays,
        cpu: &RenderMeshCpu,
        color: Vec4,
    ) -> Self {
        let edge_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("edge bind group"),
            layout: &layouts.edge,
            entries: &[
                arrays.positions.entry(0),
                arrays.edge_verts.entry(1),
                arrays.edge_flags.entry(2),
            ],
        });
        let id_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("id bind group"),
            layout: &layouts.id,
            entries: &[
                arrays.positions.entry(0),
                arrays.indices.entry(1),
                arrays.tri_to_face.entry(2),
                arrays.edge_verts.entry(3),
                arrays.vert_to_render.entry(4),
                arrays.vert_flags.entry(5),
                arrays.face_flags.entry(6),
            ],
        });
        let cluster_bind = match &arrays.clusters {
            Some((records, _)) => device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mesh clusters"),
                layout: &layouts.cluster,
                entries: &[records.entry(0)],
            }),
            None => layouts.no_clusters(device),
        };
        let cluster_draw_bind = arrays.clusters.as_ref().map(|(records, indices)| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mesh cluster draw"),
                layout: &layouts.cluster_draw,
                entries: &[
                    arrays.positions.entry(0),
                    arrays.normals.entry(1),
                    records.entry(2),
                    indices.entry(3),
                    arrays.colors.entry(4),
                ],
            })
        });

        Self {
            stamp: Stamp::new(),
            made: Stamp::next(),
            arrays,
            edge_bind,
            id_bind,
            cluster_bind,
            cluster_draw_bind,
            cluster_count: cpu
                .clusters
                .as_ref()
                .map_or(0, |baked| baked.clusters.len() as u32),
            corner_render: cpu.corner_render.clone().into_boxed_slice(),
            edge_topo_flags: cpu
                .edge_flags
                .iter()
                .map(|&f| f & crate::mesh_gpu::EDGE_TOPOLOGY_MASK)
                .collect(),
            counts: cpu.counts,
            submeshes: cpu.submeshes.clone(),
            render_verts: cpu.render_verts(),
            color,
            bounds: cpu.bounds,
        }
    }

    /// The arrays a drag writes into, which are the ones the draw reads.
    ///
    /// Lent rather than copied, and deliberately the *live* ones: a deform
    /// session reads its own rest copy and writes here, so the rasteriser needs
    /// no knowledge that a drag is happening at all. Whoever binds one to write
    /// into it keeps the mesh's place too, for as long as it might: see
    /// [`crate::mesh_store`].
    pub fn colors(&self) -> &Part {
        &self.arrays.colors
    }

    pub fn positions(&self) -> &Part {
        &self.arrays.positions
    }

    pub fn normals(&self) -> &Part {
        &self.arrays.normals
    }

    /// Rewrites the positions and normals, and the triangles, which a concave
    /// face takes differently once its corners have moved.
    ///
    /// Refused, and nothing written, when `cpu` splits its vertices another
    /// way than the mesh here was split: a bevel's angle crossing the smooth
    /// limit in one place and coming back under it in another leaves as many
    /// render vertices as before, each some other corner's. The caller then
    /// uploads the mesh again.
    ///
    /// The path a transform drag would take on the CPU. It exists to prove the
    /// buffer split works; the eventual interactive path does this on the GPU
    /// from an immutable rest-position buffer, so the CPU uploads one small
    /// uniform per frame instead of the whole array.
    #[must_use]
    pub fn update_positions(&mut self, queue: &wgpu::Queue, cpu: &RenderMeshCpu) -> bool {
        if cpu.render_verts() != self.render_verts
            || cpu.counts != self.counts
            || cpu.submeshes != self.submeshes
            || cpu.corner_render[..] != self.corner_render[..]
        {
            return false;
        }
        let Arrays {
            positions,
            normals,
            indices,
            ..
        } = &self.arrays;
        positions.write(queue, 0, bytemuck::cast_slice(&cpu.positions));
        normals.write(queue, 0, bytemuck::cast_slice(&cpu.normals));
        indices.write(queue, 0, bytemuck::cast_slice(&cpu.indices));
        self.bounds = cpu.bounds;
        self.stamp.touch();
        true
    }

    /// Refreshes the cached edge topology/feature bits after a CPU re-extraction
    /// (e.g. when a position edit changed dihedral feature angles).
    pub fn refresh_edge_topology(&mut self, cpu: &RenderMeshCpu) {
        if cpu.edge_flags.len() == self.edge_topo_flags.len() {
            for (dst, &src) in self.edge_topo_flags.iter_mut().zip(&cpu.edge_flags) {
                *dst = src & crate::mesh_gpu::EDGE_TOPOLOGY_MASK;
            }
        }
    }

    /// Rewrites only the UV buffer when the mesh's new UVs remain compatible
    /// with the existing render-vertex split. Returns `false` when a new seam or
    /// sculpt face-set border requires re-splitting.
    pub fn update_uvs(&self, queue: &wgpu::Queue, mesh: &kreate_mesh::MeshData) -> bool {
        if mesh.num_verts() != self.counts.verts
            || mesh.num_edges() != self.counts.edges
            || mesh.num_faces() != self.counts.faces
        {
            return false;
        }
        let Some(uvs) =
            RenderMeshCpu::extract_compatible_uvs(mesh, &self.corner_render, self.render_verts)
        else {
            return false;
        };
        self.arrays.uvs.write(queue, 0, bytemuck::cast_slice(&uvs));
        self.stamp.touch();
        true
    }

    /// Fast selection/visibility/mark flag update directly from `mesh`, reusing
    /// this `GpuMesh`'s cached edge topology bits instead of recomputing
    /// `corner_edges()` and face dihedral angles on every selection click.
    pub fn update_flags_from_mesh(
        &self,
        queue: &wgpu::Queue,
        mesh: &kreate_mesh::MeshData,
    ) -> bool {
        if mesh.num_verts() != self.counts.verts
            || mesh.num_edges() != self.counts.edges
            || mesh.num_faces() != self.counts.faces
        {
            return false;
        }
        let flags = ElementFlags::extract_with_topology(mesh, &self.edge_topo_flags);
        self.update_flags(queue, &flags)
    }

    /// Rewrites only the three flag buffers.
    ///
    /// What a selection change costs: three small writes, no geometry touched,
    /// and the highlight is correct in the same frame. The buffers are sized from
    /// the mesh's element counts and a selection cannot change those, so a
    /// caller reaching this with a differently shaped mesh has a topology change
    /// on its hands and needs a full upload instead.
    pub fn update_flags(&self, queue: &wgpu::Queue, flags: &ElementFlags) -> bool {
        // The element counts, not the whole `MeshCounts`: what arrives here may
        // have been read off the mesh without triangulating it, so it has no
        // triangle count to agree about. See `MeshCounts::same_elements`.
        if !flags.counts.same_elements(&self.counts) {
            return false;
        }
        let Arrays {
            vert_flags,
            edge_flags,
            face_flags,
            ..
        } = &self.arrays;
        vert_flags.write(queue, 0, bytemuck::cast_slice(&flags.vert_flags));
        edge_flags.write(queue, 0, bytemuck::cast_slice(&flags.edge_flags));
        face_flags.write(queue, 0, bytemuck::cast_slice(&flags.face_flags));
        true
    }
}

/// One entry in the frame's draw list: a mesh, where to put it, and the state
/// that belongs to the *object* rather than to the geometry.
///
/// A tuple would do for the first two, but everything object-level lands here —
/// selection now, and later the outline group, the x-ray tier and the per-object
/// display mode — and each of those is precisely what cannot live on the mesh,
/// because two linked duplicates share one datablock and disagree about all of
/// them.
#[derive(Clone, Copy)]
pub struct Draw<'a> {
    pub mesh: &'a GpuMesh,
    pub transform: DAffine3,
    /// Highlights the object's wireframe. Object-mode selection; element
    /// selection travels in the mesh's own flags buffer.
    pub selected: bool,
    /// The active object: outlined lighter than the rest of the selection.
    pub active: bool,
    /// What the id pass writes for this draw, so a pick names the object rather
    /// than the geometry.
    ///
    /// Per draw and not per mesh, which is the whole reason it is here: two
    /// linked duplicates share one datablock and are different objects.
    pub object_id: u32,
    /// Whether the rubber-band preview applies to this draw.
    ///
    /// A drag resolves elements of *one* object — the one being edited — and the
    /// bitset is indexed by that mesh's element numbering. Applied to a
    /// neighbour it would highlight whatever elements happened to share those
    /// indices.
    pub preview: bool,
    /// Whether this object is off limits to screen-size simplification.
    ///
    /// True for the mesh being edited. Selection is protected too, but that is
    /// read from `selected` rather than duplicated here — see
    /// [`Draw::protected`].
    pub editing: bool,
    /// Drawn as its edges alone: no surface, no shadow, nothing in the
    /// rendered picture, but still clickable. What a boolean's cutter is shown
    /// as — see [`Draw::surface`].
    pub wire_only: bool,
    /// Its shape's edges alone are drawn where another object's every edge
    /// is, and fainter where they are close together: for what is made from
    /// parameters, a window or a roof of tiles. How its faces are cut up is
    /// nobody's to edit, and it is only seen as a net over the thing. Edited,
    /// or in the wireframe view, it shows all of them.
    pub shape_only: bool,
    /// Which of the viewport's materials this object is made of.
    ///
    /// An index, because `kreate-render` cannot see a document: the app
    /// compiles each material's shading graph and hands the results over with
    /// [`Viewport::set_materials`], the same way it hands over the lights.
    ///
    /// Zero is whatever the app put first, and the app puts a plain grey there
    /// — an object with no material assigned is not an error and not invisible.
    /// A fresh cube has no materials and should still be shaded.
    ///
    /// This is the material for slot zero, and for every slot `materials` does
    /// not name. A mesh whose faces are all on one slot — which is nearly all
    /// of them — needs nothing else.
    pub material: u32,
    /// Which class of object it is to the lamps, below
    /// [`crate::lights::CLASSES`]: a lamp says by class what it lights and what
    /// throws a shadow in its light. See [`crate::lights::PlacedLight::lit`].
    pub light_class: u32,
    /// Coloured by weight: see [`Draw::weights`].
    pub weights: bool,
    /// Sculpt mode's mask and face sets shown: see [`Draw::sculpt_overlay`].
    pub sculpt_overlay: bool,
    /// One material per mesh material *slot*, for a mesh with more than one.
    ///
    /// **Borrowed rather than owned** so that `Draw` stays `Copy` and a frame
    /// allocates nothing per object. The caller already holds the mapping: it
    /// is the object's slot list resolved through the compiled materials, and
    /// it changes when the document does rather than when the camera moves.
    ///
    /// Empty is the ordinary case and means "every slot is `material`". A slot
    /// past the end of this falls back the same way, so an object wearing
    /// fewer materials than its mesh has slots draws in the first one instead
    /// of vanishing.
    pub materials: &'a [u32],
    /// The studio and flat colour of each material slot, linear RGBA: the
    /// material's base colour, as Blender's solid mode shows it. An alpha of
    /// zero — or a slot past the end — is the object's own grey.
    pub colors: &'a [[f32; 4]],
    /// The solid-mode image each material slot shows — a layer of the
    /// viewport's [`crate::solid_textures::SolidTextures`] — or a negative
    /// for its colour. Empty: colours everywhere.
    pub layers: &'a [i32],
    /// Per slot, beside `layers`: below what alpha of its image the slot is
    /// cut away; zero, or a slot past the end, for never.
    pub clips: &'a [f32],
    /// Whether it is nowhere in the picture, filled in by
    /// [`Viewport::prepare`]. Not drawn then, but no harm if it is: its
    /// uniforms are written all the same.
    pub out_of_view: bool,
    /// How much of this object to draw, filled in by [`Viewport::prepare`].
    ///
    /// Carried on the draw rather than recomputed in each pass because four
    /// passes consult it — solid, faces, wireframe, points — and the id pass
    /// has to agree with all of them or the user can click something that was
    /// never drawn.
    pub detail: Detail,
}

impl<'a> Draw<'a> {
    pub fn new(mesh: &'a GpuMesh, transform: DAffine3) -> Self {
        Self {
            mesh,
            transform,
            selected: false,
            active: false,
            object_id: 0,
            preview: false,
            editing: false,
            wire_only: false,
            shape_only: false,
            material: 0,
            light_class: 0,
            materials: &[],
            colors: &[],
            layers: &[],
            clips: &[],
            out_of_view: false,
            weights: false,
            sculpt_overlay: false,
            // Full until measured. A draw that is never passed through
            // `prepare` renders completely, which is the safe default: the
            // failure mode of forgetting to measure is a slow frame, not a
            // missing object.
            detail: Detail::FULL,
        }
    }

    /// Colours the object by weight in the studio and flat modes: the first UV
    /// coordinate of each vertex, through Blender's weight-paint ramp. The
    /// application puts the weights there, on a copy made for the screen.
    pub fn weights(mut self, on: bool) -> Self {
        self.weights = on;
        self
    }

    /// Shows sculpt mode's mask, from the first UV coordinate, as darkening,
    /// and its face sets, from the second, as tints.
    pub fn sculpt_overlay(mut self, on: bool) -> Self {
        self.sculpt_overlay = on;
        self
    }

    /// Sets which material this object is made of, for the rendered mode.
    pub fn with_material(mut self, material: u32) -> Self {
        self.material = material;
        self
    }

    /// Sets which lamps it is for: see [`Draw::light_class`].
    pub fn with_light_class(mut self, class: u32) -> Self {
        self.light_class = class.min(crate::lights::CLASSES - 1);
        self
    }

    /// Sets one material per mesh material slot.
    ///
    /// For an object whose faces are not all on one slot. The slice outlives
    /// the draw, which is what keeps a frame free of allocation — see
    /// [`Draw::materials`].
    pub fn with_materials(mut self, materials: &'a [u32]) -> Self {
        self.materials = materials;
        self
    }

    /// Sets the studio and flat colour of each material slot. See
    /// [`Draw::colors`].
    /// Sets the image layer each material slot shows. See [`Draw::layers`].
    pub fn with_layers(mut self, layers: &'a [i32]) -> Self {
        self.layers = layers;
        self
    }

    /// Each slot's cut-out threshold. See [`Draw::clips`].
    pub fn with_clips(mut self, clips: &'a [f32]) -> Self {
        self.clips = clips;
        self
    }

    pub fn with_colors(mut self, colors: &'a [[f32; 4]]) -> Self {
        self.colors = colors;
        self
    }

    /// Which compiled material a mesh slot draws in.
    ///
    /// Falls back to [`Draw::material`] for a slot the object does not name,
    /// so an object wearing fewer materials than its mesh has slots draws
    /// those faces in its first material rather than not at all. A hole in the
    /// model is the worse answer: it reads as broken geometry, and the thing
    /// that is actually missing is an assignment.
    pub fn material_for(&self, slot: u32) -> u32 {
        self.materials
            .get(slot as usize)
            .copied()
            .unwrap_or(self.material)
    }

    /// Marks this draw as the one being edited, exempting it from every
    /// screen-size simplification.
    pub fn editing(mut self, yes: bool) -> Self {
        self.editing = yes;
        self
    }

    /// Whether simplification is forbidden for this draw.
    ///
    /// The plan's rule, in one place: never simplify the object being edited or
    /// anything selected. Both are cases where the user is looking *for* the
    /// thing, and an editor that hides what was selected has told a lie about
    /// what exists.
    pub fn protected(&self) -> bool {
        // A wire-only draw is nothing *but* its wireframe: faded out with
        // distance, it would vanish while still being there to click.
        self.editing || self.selected || self.wire_only
    }

    /// Draws only the edges. See [`Draw::wire_only`].
    pub fn wire_only(mut self, yes: bool) -> Self {
        self.wire_only = yes;
        self
    }

    /// Draws only the shape's edges. See [`Draw::shape_only`].
    pub fn shape_only(mut self, yes: bool) -> Self {
        self.shape_only = yes;
        self
    }

    /// Whether this draw's surface is drawn: by the solid, lit and rendered
    /// passes, and in the shadows. The id pass does not ask, so a wire-only
    /// object can still be picked where its faces would be.
    pub fn surface(&self) -> bool {
        self.detail.draw && !self.wire_only
    }

    /// What a pass keeps of it: see [`crate::kept`].
    fn candidate(&self, at: u32, mark: Mark) -> Candidate {
        Candidate {
            at,
            mark: mark.get(),
            needed: self.detail.draw,
            triangles: self.mesh.counts.triangles,
        }
    }

    /// Whether a pass over the surfaces may have it among its draws: drawn,
    /// or nowhere in the picture, where being drawn does not show.
    fn may_surface(&self) -> bool {
        (self.detail.draw || self.out_of_view) && !self.wire_only && self.mesh.counts.triangles > 0
    }

    pub fn selected(mut self, yes: bool) -> Self {
        self.selected = yes;
        self
    }

    /// Marks the active object, whose outline is lighter.
    pub fn active(mut self, yes: bool) -> Self {
        self.active = yes;
        self
    }

    /// What the id pass reports when this draw is picked.
    pub fn object_id(mut self, id: u32) -> Self {
        self.object_id = id;
        self
    }

    /// Marks this draw as the one a rubber-band drag is resolving against.
    pub fn preview(mut self, yes: bool) -> Self {
        self.preview = yes;
        self
    }
}

/// The cluster draw's group 0: the shared globals and the visible list.
///
/// A free function rather than a method because it is called from inside
/// `Viewport::new`, before a `Viewport` exists, as well as on every
/// reallocation. One definition, so the two cannot disagree about binding order.
fn cluster_globals_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    visible: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cluster globals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: visible.as_entire_binding(),
            },
        ],
    })
}

/// The cluster draw's group 1: one instance slot, reached by dynamic offset.
fn cluster_instance_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    instances: &wgpu::Buffer,
    size: u64,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cluster instance"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: instances,
                offset: 0,
                size: std::num::NonZeroU64::new(size),
            }),
        }],
    })
}

/// A bind group layout of `count` read-only storage buffers.
///
/// The cluster draw reads four arrays that are all the same kind of thing, so
/// spelling out four near-identical entries would be four chances to
/// mistranscribe a binding index.
/// A mesh's vertex colour as the direct passes read it: four bytes, read
/// as fractions, at location 3.
const COLOR_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: 4,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &[wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Unorm8x4,
        offset: 0,
        shader_location: 3,
    }],
};

fn storage_bind_group_layout(
    device: &wgpu::Device,
    label: &str,
    count: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayout {
    let entries: Vec<wgpu::BindGroupLayoutEntry> = (0..count)
        .map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

/// A growable per-frame uniform array addressed by dynamic offset.
///
/// Object data is per *draw*, not per mesh: two objects can share one mesh
/// datablock — that is the whole point of referencing geometry by id — and each
/// needs its own transform. Writing into a buffer owned by the mesh means the
/// second draw overwrites the first, and both linked duplicates land on top of
/// each other.
struct UniformRing {
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    /// Distance between slots, rounded up to the device's alignment.
    stride: u32,
    capacity: u32,
    /// Reusable CPU staging slice so all object uniforms upload in one
    /// `queue.write_buffer` call per ring instead of one call per object.
    staging: Vec<u8>,
}

impl UniformRing {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        element_size: u64,
        capacity: u32,
        label: &str,
    ) -> Self {
        // Dynamic offsets must be a multiple of the device's alignment, which is
        // typically 256 bytes and never smaller than the struct.
        let align = device.limits().min_uniform_buffer_offset_alignment as u64;
        let stride = element_size.div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: stride * capacity.max(1) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(element_size),
                }),
            }],
        });
        Self {
            buffer,
            bind,
            stride: stride as u32,
            capacity: capacity.max(1),
            staging: Vec::new(),
        }
    }

    fn offset(&self, index: u32) -> u32 {
        self.stride * index
    }

    fn begin_write(&mut self, count: usize) {
        let needed = count * self.stride as usize;
        if self.staging.len() < needed {
            self.staging.resize(needed, 0);
        }
    }

    fn write_slot<T: bytemuck::Pod>(&mut self, index: usize, value: &T) {
        let bytes = bytemuck::bytes_of(value);
        let start = index * self.stride as usize;
        self.staging[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn flush(&self, queue: &wgpu::Queue, count: usize) {
        if count == 0 {
            return;
        }
        let len = count * self.stride as usize;
        queue.write_buffer(&self.buffer, 0, &self.staging[..len]);
    }

    /// Grows to hold `needed` slots, reallocating only when it must.
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        element_size: u64,
        needed: u32,
        label: &str,
    ) {
        if needed <= self.capacity {
            return;
        }
        // Geometric growth, so a scene that grows steadily does not reallocate
        // on every object added.
        let capacity = needed.next_power_of_two();
        let mut next = Self::new(device, layout, element_size, capacity, label);
        next.staging = std::mem::take(&mut self.staging);
        *self = next;
    }
}

/// A bind group layout holding one uniform buffer, visible to both stages.
fn uniform_bind_group_layout(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    uniform_layout(device, label, false, None)
}

/// The same, addressed by a dynamic offset so one buffer can hold a slot per draw.
fn dynamic_uniform_layout(
    device: &wgpu::Device,
    label: &str,
    element_size: u64,
) -> wgpu::BindGroupLayout {
    uniform_layout(device, label, true, std::num::NonZeroU64::new(element_size))
}

fn uniform_layout(
    device: &wgpu::Device,
    label: &str,
    dynamic: bool,
    min_binding_size: Option<std::num::NonZeroU64>,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size,
            },
            count: None,
        }],
    })
}

/// Layout for the wireframe pass: the mesh's three read-only storage buffers.
///
/// Per-mesh, so it holds nothing that varies between two objects sharing one
/// datablock — the transform lives in a separate, per-draw group.
fn edge_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("edge"),
        entries: &[storage(0), storage(1), storage(2)],
    })
}

/// The size of one per-draw id uniform slot.
const ID_OBJECT_SIZE: u64 = std::mem::size_of::<IdObject>() as u64;

/// The size of one per-draw element-overlay uniform slot.
const ELEMENT_OBJECT_SIZE: u64 = std::mem::size_of::<ElementObject>() as u64;

/// What a rubber-band drag in progress would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewSelection {
    /// Which element domain the bitset indexes.
    pub domain: PickDomain,
    /// Whether the drag removes from the selection rather than adding.
    pub deselect: bool,
    /// How many elements the bitset covers, so a stale bit past the end of a
    /// shrunken mesh cannot light up an element that no longer exists.
    pub elements: u32,
}

/// The colour every selected element is drawn in.
///
/// One value for vertices, edges and faces: three shades of orange would read
/// as three different states rather than as one selection. It comes from
/// [`crate::palette`] because it is the same accent the interface uses for a
/// selected row, and it goes through the transfer function on the way because
/// this value is written to an sRGB target — see the palette's module docs for
/// what it looked like when it did not.
fn selected_color() -> [f32; 4] {
    palette::display_rgba(palette::ACCENT)
}

/// Opacity of the selected-face fill.
///
/// Translucent so the shading underneath still reads: an opaque fill hides the
/// form of the thing being worked on.
const FACE_FILL_ALPHA: f32 = 0.28;

/// One id pipeline per element domain, in an occluded and an x-ray variant.
///
/// Six pipelines from one shader module. Built at startup rather than on first
/// use: pipeline creation is expensive and unpredictable, and the one place it
/// must never happen is partway through a drag — which is exactly when a user
/// first switches to vertex mode and starts clicking.
struct IdPipelines {
    /// Indexed by [`PickDomain`] through [`IdPipelines::slot`], then by whether
    /// occluded elements are selectable.
    occluded: [wgpu::RenderPipeline; 3],
    xray: [wgpu::RenderPipeline; 3],
}

impl IdPipelines {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        mesh: &wgpu::BindGroupLayout,
        object: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("id"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/id.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("id layout"),
            bind_group_layouts: &[Some(globals), Some(mesh), Some(object)],
            immediate_size: 0,
        });

        let build = |entry: &str, topology, xray: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("id"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    // No vertex buffers anywhere in this pass: every path reads
                    // geometry from storage and builds its primitives from the
                    // vertex and instance indices.
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_id"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::picking::ID_FORMAT,
                        // Ids are not colours. Blending two ids together would
                        // produce a third that names nothing.
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    // No culling, for the same reason the solid pass does none: a
                    // modeller routinely has inconsistently wound geometry
                    // mid-edit, and an element that is drawn has to be clickable.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(if xray {
                    // See-through: occluded elements are selectable, which is the
                    // whole point of the mode. Two pipeline variants of one
                    // shader, and the semantics fall out of the depth state.
                    gpu::depth_ignore_state()
                } else {
                    gpu::depth_read_state()
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let list = wgpu::PrimitiveTopology::TriangleList;
        let strip = wgpu::PrimitiveTopology::TriangleStrip;
        Self {
            occluded: [
                build("vs_face", list, false),
                build("vs_edge", strip, false),
                build("vs_vert", strip, false),
            ],
            xray: [
                build("vs_face", list, true),
                build("vs_edge", strip, true),
                build("vs_vert", strip, true),
            ],
        }
    }

    /// Which of the three geometry paths a domain draws with.
    ///
    /// Object mode draws faces: an object is picked by the surface the user
    /// clicked, and only the object id is read back.
    fn slot(domain: PickDomain) -> usize {
        match domain {
            PickDomain::Object | PickDomain::Face => 0,
            PickDomain::Edge => 1,
            PickDomain::Vert => 2,
        }
    }

    fn get(&self, domain: PickDomain, xray: bool) -> &wgpu::RenderPipeline {
        let slot = Self::slot(domain);
        if xray {
            &self.xray[slot]
        } else {
            &self.occluded[slot]
        }
    }
}

/// Layout for the rubber-band preview: what a drag in progress would select.
///
/// Its own group rather than folded into the per-mesh or per-draw ones, because
/// it is neither: the bitset belongs to the *drag*, and is the same for every
/// draw in the frame.
fn preview_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("preview"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

/// Layout for the passes that read geometry out of storage: the id pass, the
/// selected-face fill and the vertex points.
///
/// One layout for all three on purpose. They have to agree about what geometry
/// *is* — what is highlighted must be what is pickable — and sharing the binding
/// makes that structural rather than a convention someone maintains.
///
/// Per-mesh, so nothing here varies between two objects sharing a datablock. The
/// object id and the transform do vary, so they live in the per-draw group.
fn mesh_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mesh"),
        entries: &[
            storage(0),
            storage(1),
            storage(2),
            storage(3),
            storage(4),
            storage(5),
            storage(6),
        ],
    })
}

/// A material as a view draws it.
struct Dressed {
    own: Look,
    /// Something simpler that it is drawn by until its own shader is there.
    meanwhile: Option<Look>,
}

/// A shader, and the numbers and pictures it is run with.
struct Look {
    material: crate::material::Material,
    program: Arc<crate::material::Program>,
    /// The program's, once it is there.
    pipeline: Option<wgpu::RenderPipeline>,
    /// What draws its depth and nothing else, holes and all: made when that is
    /// first asked for, of a material that may have any.
    cut: Option<Arc<crate::material::Program>>,
}

impl Look {
    /// Takes up the shader and the pictures that have come since. Whether
    /// there were any.
    fn take_up(&mut self, device: &wgpu::Device, sampler: &wgpu::Sampler) -> bool {
        let mut changed = self.material.take_up(device, sampler);
        if self.pipeline.is_none() {
            self.pipeline = self.program.ready();
            changed |= self.pipeline.is_some();
        }
        changed
    }

    fn drawable(&self) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        Some((self.pipeline.as_ref()?, self.material.bind_group()))
    }
}

impl Dressed {
    fn take_up(&mut self, device: &wgpu::Device, sampler: &wgpu::Sampler) -> bool {
        let mut changed = self.own.take_up(device, sampler);
        if self.own.pipeline.is_some() {
            self.meanwhile = None;
        } else if let Some(meanwhile) = &mut self.meanwhile {
            changed |= meanwhile.take_up(device, sampler);
        }
        changed
    }

    /// Whether anything of it is still on its way.
    fn waits(&self) -> bool {
        self.own.program.building() || self.own.material.waits()
    }

    /// Whether it cannot be drawn yet, but will be.
    fn undressed(&self) -> bool {
        self.drawable().is_none()
            && (self.own.program.building()
                || self
                    .meanwhile
                    .as_ref()
                    .is_some_and(|m| m.program.building()))
    }

    /// What it is drawn with now: its own shader, or the simpler one until
    /// that is there.
    fn drawable(&self) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        self.own
            .drawable()
            .or_else(|| self.meanwhile.as_ref()?.drawable())
    }

    /// What it is seen as now, as [`Self::drawable`] draws it.
    fn seen(&self) -> Option<&Look> {
        let meanwhile = self.meanwhile.as_ref().filter(|m| m.pipeline.is_some());
        Some(&self.own)
            .filter(|own| own.pipeline.is_some())
            .or(meanwhile)
    }

    fn seen_mut(&mut self) -> Option<&mut Look> {
        let meanwhile = self.meanwhile.as_mut().filter(|m| m.pipeline.is_some());
        Some(&mut self.own)
            .filter(|own| own.pipeline.is_some())
            .or(meanwhile)
    }
}

#[derive(Default, Hash)]
struct LightingHashes {
    world: u64,
    lights: u64,
    transmissive: u64,
    materials: Vec<u64>,
    world_shape: u64,
    pictures: u64,
    fog: u64,
}

/// What draws the depth of a material with holes in it.
type Cut<'a> = (wgpu::RenderPipeline, &'a wgpu::BindGroup);

/// The draws of each pass that goes through the scene. See [`crate::kept`].
#[derive(Default)]
struct KeptPasses {
    solid: std::cell::RefCell<Kept>,
    edges: std::cell::RefCell<Kept>,
    /// The lit view's depth: what covers what is behind it, and the rest.
    whole: std::cell::RefCell<Kept>,
    rest: std::cell::RefCell<Kept>,
    lit: std::cell::RefCell<Kept>,
    glass: std::cell::RefCell<Kept>,
    /// The depth the overlays are drawn against: what is whole, and what may
    /// have holes. See [`Viewport::encode_overlay_depth`].
    under: std::cell::RefCell<Kept>,
    under_cut: std::cell::RefCell<Kept>,
}

impl KeptPasses {
    fn all(&self) -> [&std::cell::RefCell<Kept>; 8] {
        [
            &self.solid,
            &self.edges,
            &self.whole,
            &self.rest,
            &self.lit,
            &self.glass,
            &self.under,
            &self.under_cut,
        ]
    }

    fn next_frame(&self) {
        for pass in self.all() {
            pass.borrow_mut().next_frame();
        }
    }
}

/// Everything needed to draw one viewport.
pub struct Viewport {
    solid: wgpu::RenderPipeline,
    /// The scene-lit pass. See [`ShadingMode::Rendered`].
    /// The compiled materials, in the order the application set them.
    ///
    /// Empty until [`Viewport::set_materials`] is called, and a rendered pass
    /// with none draws no geometry — a material is not optional the way a
    /// light is. The end-to-end test is what says the application supplies
    /// them; there is no built-in fallback, because a fallback would be a
    /// second `material_sample` and §3's fifth decision is that there is one.
    materials: Vec<Dressed>,
    /// One shader per distinct compiled code, every one this view has drawn
    /// with.
    ///
    /// The whole reason a material's constants live in a uniform: a hundred
    /// tinted plastics are one shape and share this. Kept while the view is,
    /// so an undo or a material taken off and put back builds none again.
    material_programs: Vec<Arc<crate::material::Program>>,
    material_sampler: wgpu::Sampler,
    /// Whether a shader or a picture of the materials is still on its way.
    dressing: bool,
    /// Whether one of the materials has nothing yet to be drawn with, not
    /// even its stand-in: see [`Viewport::mode`].
    undressed: bool,
    globals_layout: wgpu::BindGroupLayout,
    rendered_object_layout: wgpu::BindGroupLayout,
    rendered_objects: UniformRing,
    /// Group 2: the DFG table, the lights, and the frame's shading globals.
    ///
    /// The convention the shading libraries declare, because WGSL will not
    /// take a storage pointer as a function parameter and a library that needs
    /// a buffer has to declare it.
    shading_layout: wgpu::BindGroupLayout,
    shading_bind: wgpu::BindGroup,
    dfg_buf: wgpu::Buffer,
    shading_globals_buf: wgpu::Buffer,
    lights: crate::lights::Lights,
    /// The depth maps, and the per-light entries that name them.
    shadows: crate::shadow::ShadowMaps,
    shadow_buf: wgpu::Buffer,
    /// What each light's shadow is, parallel to the light buffer.
    shadow_entries: Vec<crate::shadow::GpuShadow>,
    /// The frames this frame's picture reads its lights' shadows from.
    shadow_views: Vec<crate::shadow::ShadowView>,
    /// Those of them whose maps have to be drawn first, and the floor's.
    shadow_jobs: Vec<ShadowJob>,
    ground_job: Option<ShadowJob>,
    /// Of each light [`Viewport::set_lights`] was handed, what its map is
    /// drawn from: where it is and where it shines.
    light_marks: Vec<u64>,
    /// What is in their beams: see [`Viewport::set_light_pictures`].
    light_pictures: crate::light_pictures::LightPictures,
    /// [`crate::solid_textures::SolidTextures::changes`] as the mean has them.
    solid_changes: u64,
    /// Which lights reach which square of the screen.
    tiles: crate::tiles::Tiles,
    /// This frame's lights, packed once.
    ///
    /// Kept because the shadow frames are fitted in `prepare` — which is where
    /// the scene's extent is known — and packing them a second time there
    /// would be a second place for a light to mean something.
    packed_lights: Vec<crate::lights::GpuLight>,
    /// The linear image the rendered pass shades into, and the pass that turns
    /// it into a picture.
    hdr: crate::display::HdrTarget,
    screen: crate::display::ScreenResolve,
    /// The resolve's uniform and its bind group.
    ///
    /// Owned here so a frame costs a sixteen byte write: the bind group is
    /// rebuilt when the intermediate is, which is on a resize.
    screen_params: wgpu::Buffer,
    screen_bind: wgpu::BindGroup,
    /// Display-transform bind group reading the linear HDR `accum.mean` target.
    screen_accum_bind: wgpu::BindGroup,
    /// Accumulation source bind group reading `self.hdr` directly in linear HDR.
    hdr_accum_bind: wgpu::BindGroup,
    /// The world's radiance, linear. See [`Viewport::set_world`].
    ///
    /// What lights the scene when there is no environment, and it is not a
    /// special case of one: a uniform environment supplies exactly `πL` and
    /// `L` to the same function. See `shading::ambient_from`.
    world: [f32; 3],
    /// The prefiltered environment, or a one-texel placeholder.
    ///
    /// Always something, because a bind group cannot have a hole in it.
    /// `has_environment` is what says whether it means anything.
    environment: crate::environment::Environment,
    has_environment: bool,
    /// The environment's turn about up, in radians.
    world_rotation: f32,
    /// Draws the environment where there is no geometry.
    background_pipeline: wgpu::RenderPipeline,
    /// A backdrop behind the scene in place of the environment, top of the
    /// frame and bottom, linear — a studio's paper sweep, as a product shot
    /// has. The environment still lights the scene; this is only what is
    /// seen where there is nothing. With it, a final render stands its parts
    /// on a floor that catches their shadows (see `PathTracer::ground`).
    pub backdrop: Option<[[f32; 3]; 2]>,
    /// The camera's inverse, for the background's rays.
    ///
    /// Kept rather than recomputed where it is used, because `prepare` is the
    /// call that has the camera and the frame has exactly one.
    inv_view_proj: [[f32; 4]; 4],
    /// How much light the environment gives.
    ///
    /// Folded in at lookup rather than into the cube, for the same reason the
    /// rotation is: dragging the slider costs a uniform write instead of six
    /// faces and their mips. A flat world has it folded into the colour
    /// already, by `World::flat_radiance`.
    world_strength: f32,
    /// Casters the draw list does not contain, in eye-relative metres.
    ///
    /// Normally empty. What the shadows are fitted to is what is *drawn*, which
    /// [`Viewport::prepare`] works out for itself — see `set_extra_bounds` for
    /// why this exists at all.
    extra_bounds: kreate_math::Aabb,
    /// How the picture is looked at. See `kreate_math::DisplayTransform`.
    ///
    /// Private because the uniform behind it has to be written when it
    /// changes; [`Viewport::set_display`] does both.
    display: crate::display::Display,
    grid: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    /// The same with the camera as it is, and not nudged as this frame's
    /// sample is: what the overlays are drawn with, and the depth they test.
    still_globals_buf: wgpu::Buffer,
    still_globals_bind: wgpu::BindGroup,
    /// Whether this frame draws the depth again before its overlays. See
    /// [`Viewport::settle_depth`].
    depth_again: bool,
    grid_buf: wgpu::Buffer,
    grid_bind: wgpu::BindGroup,
    /// The ground shadow: drawn over the floor, read from the shadow maps'
    /// last layer, which is kept for it.
    ground_pipeline: wgpu::RenderPipeline,
    ground_buf: wgpu::Buffer,
    ground_bind: wgpu::BindGroup,
    /// This frame's floor and map, when there is a shadow to draw.
    ground: Option<GroundFrame>,
    ground_held: Option<GroundHeld>,
    /// Which draws cast onto that floor, by draw index.
    edges: wgpu::RenderPipeline,
    edge_globals_buf: wgpu::Buffer,
    /// The markers, lamp and camera glyphs, drawn over the picture against
    /// its depth. See [`crate::markers`].
    marker_globals_buf: wgpu::Buffer,
    marker_globals_bind: wgpu::BindGroup,
    marker_storage_layout: wgpu::BindGroupLayout,
    marker_lines: crate::markers::GrowingStorage,
    marker_points: crate::markers::GrowingStorage,
    marker_line_pipeline: wgpu::RenderPipeline,
    marker_point_pipeline: wgpu::RenderPipeline,
    edge_globals_bind: wgpu::BindGroup,
    object_layout: wgpu::BindGroupLayout,
    edge_object_layout: wgpu::BindGroupLayout,
    /// Per-draw object uniforms for the solid and wireframe passes.
    objects: UniformRing,
    edge_objects: UniformRing,
    /// One pipeline per element domain, in two occlusion variants. Built up
    /// front rather than on first use: a pipeline compiled during a drag is a
    /// visible hitch, and there are six of them.
    id_pipelines: IdPipelines,
    id_globals_buf: wgpu::Buffer,
    id_globals_bind: wgpu::BindGroup,
    /// The selected-face fill and the vertex points: the other two thirds of
    /// element selection.
    faces: wgpu::RenderPipeline,
    points: wgpu::RenderPipeline,
    element_globals_buf: wgpu::Buffer,
    element_globals_bind: wgpu::BindGroup,
    element_object_layout: wgpu::BindGroupLayout,
    element_objects: UniformRing,
    preview_layout: wgpu::BindGroupLayout,
    preview_buf: wgpu::Buffer,
    /// Which generation of the bitset the current bind group points at, so it is
    /// rebuilt when the reduction grows one and not on every frame of a drag.
    ///
    /// `None` means it is still pointing at the idle buffer.
    preview_generation: Option<u64>,
    /// Rebuilt whenever the bitset buffer changes, which is whenever the edited
    /// mesh grows past the last drag's capacity.
    preview_bind: wgpu::BindGroup,
    /// A zeroed bitset, bound when no drag has ever run.
    ///
    /// Cheaper than a second set of pipelines without the group, and it means
    /// the pass list has exactly one shape.
    #[allow(dead_code)]
    preview_idle_bits: wgpu::Buffer,
    id_object_layout: wgpu::BindGroupLayout,
    id_objects: UniformRing,
    pub layouts: MeshLayouts,
    /// The colour format this viewport's pipelines were built for.
    ///
    /// Kept so the warm-up can allocate a scratch target the pipelines will
    /// accept; a render pass whose attachment format differs from the pipeline
    /// is a validation error, not a silent mismatch.
    color_format: wgpu::TextureFormat,
    cull: ClusterCull,
    /// The depth pyramid, for occlusion culling.
    ///
    /// Owned here because it is built from *this* viewport's depth buffer and
    /// sized to its render target.
    hiz: HiZ,
    /// Whether the cull rejects occluded clusters.
    ///
    /// The two-pass structure that makes this sound is implemented — see
    /// [`Self::render_frame`] — so this is now safe to turn on. It stays off by
    /// default for the same reason [`Self::cluster_path`] does: the cluster path
    /// it depends on measures slower than the direct draw.
    ///
    /// Honest about the evidence: the second pass provably does work, but no
    /// scene has been found in which removing it changes a pixel. See the module
    /// docs of `tests/two_pass.rs`.
    pub occlusion_culling: bool,
    cluster_solid: wgpu::RenderPipeline,
    cluster_globals_layout: wgpu::BindGroupLayout,
    cluster_instance_layout: wgpu::BindGroupLayout,
    /// Whether the missing-clusters warning has already been said.
    ///
    /// Once per viewport, not once per frame: a warning repeated sixty times a
    /// second is a warning nobody reads.
    cluster_warning: std::sync::atomic::AtomicBool,
    /// Rebuilt when the cull reallocates; see [`ClusterCull::generation`].
    cluster_globals_bind: wgpu::BindGroup,
    cluster_instance_bind: wgpu::BindGroup,
    cluster_generation: u64,
    /// Where the surfaces go to have their edges smoothed, when
    /// [`Viewport::antialias`] is on.
    aa: crate::fxaa::Fxaa,
    /// The orange line around selected objects.
    outline: crate::outline::Outline,
    /// What is moving, at the frames round this one.
    ghosts: crate::ghosts::Ghosts,
    references: crate::references::References,
    /// Baked smoke and fire, marched over the picture.
    volumes: crate::volume::Volumes,
    /// What the volumes were last frame, so a change starts the mean again.
    volume_signature: u64,
    /// The path tracer, lazily compiled the first time path tracing is used
    /// so startup does not pay for its compute/resolve megashaders when unused.
    pathtracer: Option<crate::pathtrace::PathTracer>,
    /// Cached environment importance map so a lazily initialised path tracer
    /// inherits the active HDRI/studio environment immediately.
    pt_env_map: Option<crate::environment::ImportanceMap>,
    /// Whether the rendered view is path traced rather than rasterised.
    pub path_trace: bool,
    /// Filters the path tracer's young mean.
    denoise: crate::denoise::Denoise,
    /// Whether the path tracer's picture is denoised.
    pub path_trace_denoise: bool,
    /// How many times the path tracer's paths bounce: the render's setting
    /// while one runs, four otherwise.
    pub path_trace_bounces: u32,
    /// Film Transparent: leave background pixels at alpha = 0 in path-traced output.
    pub transparent_background: bool,
    /// The path tracer keeps each lamp's light apart, for a picture that is to
    /// be mixed when it is done: see [`crate::pathtrace::PathTracer::channels`].
    pub path_trace_mix: bool,
    /// What hangs in the air, and what draws it over the rasterised picture;
    /// and how high the eye is that the lights were last handed over for.
    fog: Option<crate::fog::Fog>,
    fog_pass: Option<crate::fog::FogPass>,
    lit_from: f64,
    /// Optional sub-region tile `[offset_x, offset_y, full_w, full_h]` for
    /// tiled high-resolution (4K/8K) path-traced renders.
    pub path_trace_tile: Option<[u32; 4]>,
    /// Adaptive sampling: a pixel stops taking samples once the standard
    /// error of its mean is under this fraction of it. Zero traces every
    /// pixel every sample.
    pub path_trace_noise_threshold: f32,
    /// Number of path-tracing samples batched into a single frame submission
    /// (`1..=pathtrace::MAX_BATCH`). Interactive views use `1`; offline F12
    /// renders batch multiple samples to cut per-frame resolve/UI overhead.
    pub path_trace_batch: u32,
    /// Whether shaders are built and pictures put on the device beside the
    /// caller's work, on threads of their own, and not while it waits. Until
    /// they are there a material is drawn by something simpler and its
    /// pictures by their mean colours, a rendered view that cannot be drawn
    /// even so is a solid one, and one that is path traced is drawn by the
    /// rasteriser. The caller goes on drawing while [`Viewport::dressing`] or
    /// [`Viewport::path_trace_building`]. Set before the materials and the
    /// path tracer's scene are.
    pub build_aside: bool,
    /// Whether a path-traced view at rest is put through Open Image Denoise
    /// as it refines, on a thread of its own, and the result shown in the
    /// mean's place. Where that is not installed the view keeps its own
    /// filter ([`Viewport::path_trace_denoise`]). The caller goes on drawing
    /// while [`Viewport::cleaning`]. A render cleans its picture itself, once,
    /// with [`Viewport::clean_traced`].
    pub path_trace_clean: bool,
    /// Whether how much light there is in a traced picture is read from it as
    /// it comes, for [`Viewport::light_in_picture`].
    pub path_trace_meter: bool,
    /// Whether the path tracer's picture is all there will ever be here: a
    /// render's, nothing laid over it and nothing rasterised. What only the
    /// rasteriser draws into is then not made. Set before the size is.
    pub traced_only: bool,
    /// Whether the path tracer's picture goes on when the scene, its light or
    /// the view change: one picture, of things that move while the shutter is
    /// open. [`Viewport::restart_accumulation`] begins the next one. Every
    /// pixel then takes every sample, still as it may look.
    pub path_trace_hold: bool,
    /// Whether a view that moved carries the last one's picture over while
    /// its own samples are few. A render's stands on its own samples, and is
    /// spared the memory that takes.
    pub path_trace_carry: bool,
    /// The most rows of the picture a frame traces, zero for all of them. A
    /// frame that traces only some traces one sample there, and the next goes
    /// on below: for a device that a whole sample would keep longer than a
    /// screen can wait.
    pub path_trace_rows: u32,
    /// About how long a frame keeps the device tracing, in seconds, in the
    /// place of [`Viewport::path_trace_batch`] and
    /// [`Viewport::path_trace_rows`]: several samples, one, or the rows of one
    /// there is time for, by how long the last ones took. For a window, which
    /// is to answer while its views refine.
    pub path_trace_seconds: Option<f64>,
    /// How many seconds a sample may take, at the most, for a view that goes
    /// by [`Viewport::path_trace_seconds`] to be traced while it moves, and
    /// its first sample in one go. Where it takes longer the rasterised
    /// picture stays on show while that sample is traced a few rows a frame.
    pub path_trace_patience: f64,
    /// First sample index and count scheduled for the current path-traced frame.
    pt_batch_start: u32,
    pt_batch_count: u32,
    /// The rows this frame traces, from the first up to the second.
    pt_rows: (u32, u32),
    /// Where the next frame goes on, a sample being traced in part; zero when
    /// every sample is whole.
    pt_row: u32,
    /// The path tracer's lens, when the view is through a camera with an
    /// aperture: depth of field.
    pub path_trace_lens: Option<crate::pathtrace::Lens>,
    /// The rendered view's reflections of what is on screen.
    ssr: crate::ssr::Ssr,
    /// Whether the rendered view reflects what is on screen.
    pub show_reflections: bool,
    /// The rendered view's glow around what is brighter than white.
    bloom: crate::bloom::Bloom,
    /// Whether the rendered view glows around its brightest light.
    pub show_bloom: bool,
    /// Real-time optical post-processing pass (Bokeh DOF, CA, vignette, grain, grading).
    optics: crate::optics::Optics,
    /// Optical post-processing and colour grading parameters.
    pub optics_settings: crate::optics::OpticsSettings,
    /// Whether the rendered view darkens where things touch, past what the
    /// shadow maps resolve. See `shading.wgsl`'s `march_from`.
    pub contact_shadows: bool,
    /// The rendered view's depth, drawn before it is shaded, for contact
    /// shadows. Its own texture: the shading pass cannot read the depth it is
    /// writing.
    contact_depth: wgpu::TextureView,
    contact_pipeline: wgpu::RenderPipeline,
    /// The camera the rendered pass draws with this frame, sample nudge and
    /// all.
    shading_view_proj: [[f32; 4]; 4],
    /// How much light each material lets through. See `set_transmissive`.
    material_transmissive: Vec<f32>,
    /// Which materials may be cut away. See `set_cut_outs`.
    material_cut_outs: Vec<bool>,
    /// The passes' draws, recorded once for many frames. Recorded where the
    /// passes are, which have the viewport only to read.
    kept: KeptPasses,
    /// To record them with.
    device: wgpu::Device,
    /// The camera the depth buffer was last drawn with, nudge and all — what
    /// the id pass must draw with to agree with it. A settled view is not
    /// redrawn, so this is the last sample's and not this frame's.
    depth_view_proj: Option<glam::Mat4>,
    /// The solids' picture, copied before glass is drawn over it: what glass
    /// shows through. Linear, the picture's own format.
    behind: (wgpu::Texture, wgpu::TextureView),
    /// How strong the glow is.
    pub bloom_intensity: f32,
    /// The running mean a still view refines itself into.
    accum: crate::accum::Accum,
    /// Whether a still view refines itself over the next frames.
    pub accumulate: bool,
    /// Temporal antialiasing: a moving view is drawn nudged differently each
    /// frame and folded into the last picture, carried to the new camera.
    /// Off, a moving view's every frame is drawn unnudged and alone.
    pub temporal_aa: bool,
    /// The last frame's camera, unnudged, and its eye: where the temporal
    /// pass carries the last picture from.
    temporal_previous: Option<(glam::Mat4, glam::DVec3)>,
    /// What the last picture was of — its size and how it was shaded —
    /// for knowing when it is no history for this one.
    temporal_key: Option<((u32, u32), u8)>,
    /// Frames drawn while moving, for each one's nudge.
    temporal_frame: u32,
    /// Whether this frame folds into the last picture.
    temporal_now: bool,
    /// This frame's nudge, in pixels.
    frame_jitter: (f32, f32),
    /// Frames already in the mean.
    accum_samples: u32,
    /// What the mean is a picture of; a different one starts it again.
    accum_signature: u64,
    /// And what it is looked at through: the display transform.
    accum_looked_at: u64,
    /// Whether this frame goes through the mean at all.
    accum_applies: bool,
    /// This frame's place in the mean, one-based; `None` when the mean is
    /// full and the frame only presents it.
    frame_sample: Option<u32>,
    /// The path tracer's mean has been denoised: the next frame resolves it
    /// onto the picture again, tracing nothing.
    resolve_again: std::cell::Cell<bool>,
    /// What the lights and the world were last set to, for the mean's
    /// signature: a lamp moved is a different picture.
    lighting_hashes: LightingHashes,
    /// The exposure the traced picture's glow was last made for.
    glow_for: f32,
    /// Whether selected objects are outlined.
    pub show_outline: bool,
    /// The surfaces see-through, Blender's X-ray: every edge behind shows.
    pub xray: bool,
    solid_xray: wgpu::RenderPipeline,
    /// The images the studio and flat modes show. See
    /// [`crate::solid_textures`].
    solid_textures: crate::solid_textures::SolidTextures,
    /// Darkens the studio view's corners and creases.
    ao: crate::ao::Ao,
    /// Whether the studio view darkens corners and creases.
    pub ambient_occlusion: bool,
    /// Smooths the surfaces' edges in the studio, flat and wireframe views.
    pub antialias: bool,
    depth: wgpu::TextureView,
    /// Allocated size of the render targets.
    size: (u32, u32),
    /// Allocated size of the lit-mode render targets (`hdr`, `ssr`, `contact_depth`, `behind`),
    /// kept at `(1, 1)` while shading in Studio/Flat/Wireframe modes.
    lit_size: (u32, u32),
    /// The sub-rectangle actually drawn into.
    ///
    /// The offscreen target is allocated in coarse steps so a panel drag does not
    /// reallocate it every frame, which means it is usually *larger* than the
    /// area on screen. Rendering into the whole thing and then sampling all of it
    /// into a smaller rectangle stretches the image — up to 7% at a 64-pixel
    /// step, which on a cube reads as "it looks wrong" rather than as a bug with
    /// an obvious cause. So the pass is restricted to the exact region and the
    /// caller samples exactly that much.
    render_size: (u32, u32),
    pub shading: ShadingMode,
    pub background: wgpu::Color,
    /// The grid's line colour, as a palette hex; see [`Viewport::set_light`].
    grid_line: u32,
    /// Whether the solid pass goes through cluster culling.
    ///
    /// Off by default, and that is a measurement rather than timidity: it is
    /// currently 2.4x *slower* than the direct path on ten million triangles,
    /// because a non-indexed cluster draw gives up the post-transform vertex
    /// cache. See the module docs of [`crate::cluster_cull`] for the numbers and
    /// for what would change them.
    ///
    /// Kept, and kept working, because occlusion culling needs exactly this
    /// machinery and is where the win actually is.
    pub cluster_path: bool,
    /// Screen-size thresholds for culling and overlay density.
    ///
    /// Public so preferences can reach it: a user on a small laptop screen may
    /// want the wireframe to thin out sooner, and one presenting to a room may
    /// want it never to.
    pub lod_budget: Budget,
    /// Whether to draw the wireframe overlay.
    pub show_wireframe: bool,
    /// Whether the material preview draws the shape's edges — where its
    /// faces turn — in dark ink, as SolidWorks's shaded-with-edges does.
    pub show_feature_edges: bool,
    /// Whether to draw the element overlays: selected-face fill and vertex
    /// points. On in edit mode and off outside it — a scene full of vertex dots
    /// is unreadable when the user is arranging objects.
    pub show_elements: bool,
    /// Whether something reads the depth of the picture after it is drawn:
    /// the id pass, which a path-traced view has no other depth for. Without
    /// it every hidden thing answers a click. On by default; an offline
    /// render, which nobody clicks in, turns it off and draws no depth.
    pub needs_pick_depth: bool,
    /// Vertex dot diameter, in pixels.
    pub point_size: f32,
    /// Wireframe line width, in pixels.
    pub wireframe_width: f32,
    /// Whether to draw the model's shadow on the floor, as Fusion does by
    /// default. In every view but the rendered one, which has its lights'.
    pub show_ground_shadow: bool,
    /// Whether the scene is being played. The ground shadow's floor, and how
    /// far its shadows spread, follow what is drawn; of an animation that
    /// comes round again they would swell and sink with every step, under
    /// everything that stands still as well. So for as long as this is on they
    /// only ever go as far as they went, and no way back.
    pub plays: bool,
    /// Whether the rendered view switches to the path tracer whenever the
    /// view is still, and back to the raster passes when it moves.
    pub path_trace_when_still: bool,
    /// Whether this adapter can path trace at all: see
    /// `AdapterSummary::can_path_trace`. Without it no scene is handed to
    /// the tracer, so nothing asks it for a frame.
    pub path_trace_allowed: bool,
    /// Whether this still view is being traced for that reason.
    auto_trace: bool,
    /// Whether the device has a clock to say how long a sample took by.
    keeps_time: bool,
    /// Whether a sample keeps the device so long that a view which is always
    /// traced is drawn by the raster passes too while it moves — or may, for
    /// all that is known. Settled as a picture begins, where a frame goes by
    /// time.
    too_slow: bool,
    /// How far down the first sample of a still view has been traced behind
    /// the rasterised picture, which is shown until it is whole.
    pt_behind: Option<u32>,
    /// Whether this frame traces some of that.
    traces_behind: bool,
    /// Whether the path tracer's shader stays the one it is from frame to
    /// frame, though a better one for the scene has been built meanwhile:
    /// [`Viewport::path_trace_prepared`] takes that up. For a caller that
    /// deals out the work by how fast the shader is.
    pub path_trace_keep_shader: bool,
    /// How many frames in a row the picture has been the same.
    still_frames: u32,
    /// Whether the rendered view is lit by the application's studio rather
    /// than the scene's own lights: then it has the ground shadow too, the
    /// studio being a floor and a room. Set by the caller each frame.
    pub studio_lit: bool,
    /// Whether to draw the ground grid. A user-facing toggle, and what lets a
    /// test compare geometry without the world-anchored lattice in the way.
    pub show_grid: bool,
    /// At most this many frames in a still view's mean, below the usual
    /// limit: what a render asks for when it wants a draft quickly, or fewer
    /// samples than the path tracer's default. `None` is the default.
    pub sample_cap: Option<u32>,
    /// Colour faces blue from the front and red from the back — Blender's Face
    /// Orientation overlay. Solid shading only.
    pub face_orientation: bool,
    /// Display scaling, applied to the pick tolerance.
    ///
    /// A tolerance chosen in pixels is a tolerance chosen for a particular
    /// screen density. Without this, picking on a high-density display is a
    /// third as forgiving as it was designed to be — which reads as the
    /// application being fussy about where you click.
    pub pick_scale: f32,
    /// The most a material's picture is on a side, on the device (set by
    /// [`crate::QualityProfile`]).
    pub max_texture_size: u32,
    /// The most bytes a scene's pictures take there together: above it, the
    /// largest are halved.
    pub texture_budget: u64,
    /// What those two came to for the materials last handed over.
    picture_limit: u32,
}

impl Viewport {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let globals_layout = uniform_bind_group_layout(device, "globals");
        let object_layout = dynamic_uniform_layout(device, "object", OBJECT_SIZE);
        let edge_object_layout = dynamic_uniform_layout(device, "edge object", EDGE_OBJECT_SIZE);
        let grid_layout = uniform_bind_group_layout(device, "grid globals");

        let camera_buffer = |label: &str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let globals_buf = camera_buffer("globals");
        let still_globals_buf = camera_buffer("still globals");
        let grid_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grid globals"),
            size: std::mem::size_of::<GridGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = |layout: &wgpu::BindGroupLayout, buf: &wgpu::Buffer, label: &str| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buf.as_entire_binding(),
                }],
            })
        };
        let edge_globals_layout = uniform_bind_group_layout(device, "edge globals");
        let edge_layout = edge_bind_group_layout(device);
        let id_layout = mesh_bind_group_layout(device);
        let cluster_draw_layout =
            storage_bind_group_layout(device, "cluster draw", 5, wgpu::ShaderStages::VERTEX);
        let id_globals_layout = uniform_bind_group_layout(device, "id globals");
        let id_object_layout = dynamic_uniform_layout(device, "id object", ID_OBJECT_SIZE);
        let id_globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("id globals"),
            size: std::mem::size_of::<IdGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let element_globals_layout = uniform_bind_group_layout(device, "element globals");
        let element_object_layout =
            dynamic_uniform_layout(device, "element object", ELEMENT_OBJECT_SIZE);
        let element_globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("element globals"),
            size: std::mem::size_of::<ElementGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let preview_layout = preview_bind_group_layout(device);
        let preview_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preview params"),
            size: std::mem::size_of::<PreviewParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // A zeroed bitset to bind when no drag is in progress, so the pass list
        // has exactly one shape and the preview group is never absent.
        let preview_idle_bits = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preview idle bits"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let preview_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("preview bind"),
            layout: &preview_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: preview_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: preview_idle_bits.as_entire_binding(),
                },
            ],
        });
        let edge_globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("edge globals"),
            size: std::mem::size_of::<EdgeGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let id_globals_bind = bind(&id_globals_layout, &id_globals_buf, "id globals bind");
        let element_globals_bind = bind(
            &element_globals_layout,
            &element_globals_buf,
            "element globals bind",
        );
        let globals_bind = bind(&globals_layout, &globals_buf, "globals bind");
        let still_globals_bind = bind(&globals_layout, &still_globals_buf, "still globals bind");
        let grid_bind = bind(&grid_layout, &grid_buf, "grid bind");
        let edge_globals_bind = bind(&edge_globals_layout, &edge_globals_buf, "edge globals bind");

        // The markers' three groups: one uniform block, and a storage buffer
        // each for the lines and the rings, grown on demand.
        let marker_globals_layout = uniform_layout(device, "marker globals layout", false, None);
        let marker_globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("marker globals"),
            size: std::mem::size_of::<MarkerGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let marker_globals_bind = bind(
            &marker_globals_layout,
            &marker_globals_buf,
            "marker globals bind",
        );
        let marker_storage_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("marker storage layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        let marker_lines = crate::markers::GrowingStorage::new(
            device,
            &marker_storage_layout,
            "marker lines",
            std::mem::size_of::<crate::markers::GpuLine>() as u64,
        );
        let marker_points = crate::markers::GrowingStorage::new(
            device,
            &marker_storage_layout,
            "marker points",
            std::mem::size_of::<crate::markers::GpuPoint>() as u64,
        );

        let solid_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("solid"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/solid.wgsl").into()),
        });
        let grid_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grid"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/grid.wgsl").into()),
        });
        let edge_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay_edge"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/overlay_edge.wgsl").into()),
        });

        // The images the solid modes can show, in group 3 — after the
        // cluster path's storage in 2, which shares this shader.
        let solid_textures = crate::solid_textures::SolidTextures::new(device);
        let solid_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("solid layout"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&object_layout),
                None,
                Some(&solid_textures.layout),
            ],
            immediate_size: 0,
        });
        let grid_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grid layout"),
            bind_group_layouts: &[Some(&grid_layout)],
            immediate_size: 0,
        });

        let edge_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("edge layout"),
            bind_group_layouts: &[
                Some(&edge_globals_layout),
                Some(&edge_layout),
                Some(&edge_object_layout),
                Some(&preview_layout),
            ],
            immediate_size: 0,
        });
        let marker_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("markers"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/markers.wgsl").into()),
        });
        let marker_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("marker layout"),
            bind_group_layouts: &[
                Some(&marker_globals_layout),
                Some(&marker_storage_layout),
                Some(&marker_storage_layout),
            ],
            immediate_size: 0,
        });
        // From here on the pipelines are only said how to be made, and so are
        // the parts that have pipelines of their own: they are made all at
        // once further down.

        // The edge overlay's recipe: a quad from the vertex and instance
        // indices, alpha-blended, tested against the solid pass but not
        // writing depth.
        let marker_pipeline = |label: &str, vs: &str, fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&marker_pl),
                vertex: wgpu::VertexState {
                    module: &marker_shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &marker_shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(gpu::depth_read_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let marker_line_pipeline = || marker_pipeline("marker lines", "vs_line", "fs_line");
        let marker_point_pipeline = || marker_pipeline("marker points", "vs_point", "fs_point");

        let id_pipelines =
            || IdPipelines::new(device, &id_globals_layout, &id_layout, &id_object_layout);

        let element_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay_element"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/overlay_element.wgsl").into()),
        });
        let element_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("element layout"),
            bind_group_layouts: &[
                Some(&element_globals_layout),
                Some(&id_layout),
                Some(&element_object_layout),
                Some(&preview_layout),
            ],
            immediate_size: 0,
        });
        let element_pipeline = |label: &str, vs: &str, fs: &str, topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&element_pl),
                vertex: wgpu::VertexState {
                    module: &element_shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &element_shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode: None,
                    ..Default::default()
                },
                // Tests against the solid pass but does not write. Overlays layer
                // by draw order and depth offset rather than fighting each other,
                // which is what stops the shimmer while orbiting.
                depth_stencil: Some(gpu::depth_read_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let faces = || {
            element_pipeline(
                "selected faces",
                "vs_face",
                "fs_face",
                wgpu::PrimitiveTopology::TriangleList,
            )
        };
        let points = || {
            element_pipeline(
                "vertex points",
                "vs_point",
                "fs_point",
                wgpu::PrimitiveTopology::TriangleStrip,
            )
        };
        let edges = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("edges"),
                layout: Some(&edge_pl),
                vertex: wgpu::VertexState {
                    module: &edge_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    // No vertex buffers: the shader reads positions from storage and
                    // builds a quad from the vertex and instance indices, so a mesh's
                    // whole wireframe is one draw call.
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &edge_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    cull_mode: None,
                    ..Default::default()
                },
                // Tests against the solid pass but does not write: overlays layer by
                // draw order and depth offset rather than fighting each other, which
                // is what stops the shimmer while orbiting.
                depth_stencil: Some(gpu::depth_read_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        // --- the rendered pass ------------------------------------------
        //
        // Built up front rather than on first use: a pipeline compiled the
        // frame somebody switches mode is a visible hitch, and this one has
        // three libraries in it.
        let rendered_object_layout =
            dynamic_uniform_layout(device, "rendered object", RENDERED_OBJECT_SIZE);
        let shading_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shading data"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The rendered view's depth, for contact shadows.
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The solids' picture, for what glass shows.
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The environment's own picture, for what shows it sharp.
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Screen-space GTAO computed from the depth prepass (`contact_depth`).
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The pictures in the lamps' beams.
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        // The path tracer reads the lights and the environment through the
        // same group, which is why that layout is visible to compute. It is
        // compiled lazily on first path-traced use to avoid startup stalls.
        let dfg = || crate::brdf::dfg_buffer(crate::brdf::albedo_table());
        let shading_globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shading globals"),
            size: std::mem::size_of::<ShadingGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights = crate::lights::Lights::new(device, 8);
        let tiles_0 = || crate::tiles::Tiles::new(device);
        let shadows_0 = || crate::shadow::ShadowMaps::new(device, &solid_textures.layout);
        let shadow_buf_0 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow entries"),
            size: (std::mem::size_of::<crate::shadow::GpuShadow>() * 8) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let environment_0 = crate::environment::Environment::placeholder(device);
        let contact_depth_0 = gpu::create_depth_texture(device, 1, 1);
        let behind_0 = behind_texture(device, 1, 1);
        // The rendered pass has no pipeline of its own any more: a material's
        // code *is* the fragment stage's second half, so the pipeline is built
        // when the material is ([`rendered_pipeline`]).

        // The depth contact shadows march through: positions only, no
        // fragment stage, the rendered pass's camera and objects.
        let contact_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contact depth"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/contact_depth.wgsl").into()),
        });
        let contact_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("contact depth layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&rendered_object_layout)],
            immediate_size: 0,
        });
        let contact_pipeline = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("contact depth"),
                layout: Some(&contact_pl),
                vertex: wgpu::VertexState {
                    module: &contact_shader,
                    entry_point: Some("contact_vertex"),
                    compilation_options: Default::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: 12,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x3,
                            offset: 0,
                            shader_location: 0,
                        }],
                    }],
                },
                fragment: None,
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(gpu::depth_write_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        // The background. The shading library, because it reads the same
        // uniform and the same cube — a second copy of either declaration is
        // the drift the parity tests exist to prevent.
        let background_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("background"),
            source: wgpu::ShaderSource::Wgsl(crate::shading::background_source().into()),
        });
        let background_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("background layout"),
            // Groups zero and one are not bound: a full-screen triangle has no
            // camera of its own and no object.
            bind_group_layouts: &[None, None, Some(&shading_layout)],
            immediate_size: 0,
        });
        let background_pipeline = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("background"),
                layout: Some(&background_pl),
                vertex: wgpu::VertexState {
                    module: &background_shader,
                    entry_point: Some("background_vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &background_shader,
                    entry_point: Some("background_fragment"),
                    compilation_options: Default::default(),
                    targets: &[
                        Some(wgpu::ColorTargetState {
                            format: crate::display::HDR_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                        // The pass's reflection images, which a background does
                        // not write: they stay clear, which is "nothing here".
                        Some(wgpu::ColorTargetState {
                            format: crate::ssr::FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::empty(),
                        }),
                        Some(wgpu::ColorTargetState {
                            format: crate::ssr::FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::empty(),
                        }),
                        Some(wgpu::ColorTargetState {
                            format: crate::ssr::FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::empty(),
                        }),
                    ],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(gpu::depth_ignore_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let depth_0 = gpu::create_depth_texture(device, width, height);
        let volumes_0 =
            || crate::volume::Volumes::new(device, color_format, crate::display::HDR_FORMAT);
        let outline_0 = || {
            crate::outline::Outline::new(
                device,
                color_format,
                &globals_layout,
                &object_layout,
                width.max(1),
                height.max(1),
            )
        };
        let hdr_0 = crate::display::HdrTarget::new(device, 1, 1);
        let screen_0 = || crate::display::ScreenResolve::new(device, color_format);
        let screen_params_buf = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("display screen params"),
                contents: &crate::display::ScreenResolve::params_of(
                    crate::display::Display::default(),
                ),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            },
        );
        let ao_0 =
            || crate::ao::Ao::new(device, color_format, &depth_0, width.max(1), height.max(1));
        let accum_0 =
            || crate::accum::Accum::new(device, color_format, width.max(1), height.max(1));

        // Two of them: the opaque one, and X-ray's — blended over what is
        // behind and writing no depth, so every surface and every edge behind
        // it shows through, as Blender's Alt+Z does.
        let solid_pipeline =
            |label: &str, blend: Option<wgpu::BlendState>, depth: wgpu::DepthStencilState| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&solid_pl),
                    vertex: wgpu::VertexState {
                        module: &solid_shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[
                            // Positions: tightly packed, 12 bytes.
                            wgpu::VertexBufferLayout {
                                array_stride: 12,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &[wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x3,
                                    offset: 0,
                                    shader_location: 0,
                                }],
                            },
                            // Normals: one octahedron-encoded u32.
                            wgpu::VertexBufferLayout {
                                array_stride: 4,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &[wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Uint32,
                                    offset: 0,
                                    shader_location: 1,
                                }],
                            },
                            // Surface coordinates, read only for the weight ramp.
                            wgpu::VertexBufferLayout {
                                array_stride: 8,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &[wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 0,
                                    shader_location: 2,
                                }],
                            },
                            // The vertex colour, a byte a channel.
                            COLOR_LAYOUT,
                        ],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &solid_shader,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: color_format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        // Backface culling stays off in the solid pass. A modeller
                        // routinely has open and inconsistently wound geometry mid-edit,
                        // and hiding it is worse than showing it: the fragment shader
                        // flips the normal instead, so a backface is lit rather than
                        // black or missing.
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(depth),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let solid = || solid_pipeline("solid", None, gpu::depth_write_state());
        let solid_xray = || {
            solid_pipeline(
                "solid x-ray",
                Some(wgpu::BlendState::ALPHA_BLENDING),
                gpu::depth_read_state(),
            )
        };

        // The cluster path: same shader module, same fragment entry point, no
        // vertex buffers at all. Everything comes from storage, indexed through
        // the visible list the cull produced.
        let cluster_globals_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cluster globals"),
                entries: &[
                    // Fragment too: `fs_main` reads the shading mode out of the
                    // same globals block, and it is deliberately the *same*
                    // fragment entry point the direct path uses.
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        // Binding 1, not 0: the direct path's `ObjectData` owns (1, 0) in this
        // module, and one module cannot declare two resources at one binding.
        let cluster_instance_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cluster instance"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        let cluster_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cluster solid layout"),
            bind_group_layouts: &[
                Some(&cluster_globals_layout),
                Some(&cluster_instance_layout),
                Some(&cluster_draw_layout),
                Some(&solid_textures.layout),
            ],
            immediate_size: 0,
        });
        let cluster_solid = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cluster solid"),
                layout: Some(&cluster_pl),
                vertex: wgpu::VertexState {
                    module: &solid_shader,
                    entry_point: Some("vs_cluster"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &solid_shader,
                    // The *same* fragment entry point as the direct path, which is
                    // what makes the two provably shade alike rather than similarly.
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    // Off, as in the direct pass. The cone test has already removed
                    // whole clusters that face away; what is left may still contain
                    // inconsistently wound geometry, and a modeller needs to see it.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(gpu::depth_write_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let grid = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("grid"),
                layout: Some(&grid_pl),
                vertex: wgpu::VertexState {
                    module: &grid_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &grid_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                // The grid's depth is its own, from the ray hit, so geometry in
                // front of it hides it — but it is only tested, never written: an
                // overlay drawn after it must not lose to a floor line.
                depth_stencil: Some(gpu::depth_read_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        // The ground shadow: the grid's way of drawing a floor, and the
        // shadow maps' array to read what stands on it.
        let ground_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ground shadow"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX.union(wgpu::ShaderStages::FRAGMENT),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let ground_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ground shadow globals"),
            size: std::mem::size_of::<GroundGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ground_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ground shadow"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/ground_shadow.wgsl").into()),
        });
        let ground_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ground shadow layout"),
            bind_group_layouts: &[Some(&ground_layout)],
            immediate_size: 0,
        });
        let ground_pipeline = || {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ground shadow"),
                layout: Some(&ground_pl),
                vertex: wgpu::VertexState {
                    module: &ground_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &ground_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                // Tested, not written, as the grid: hidden by what stands in front
                // of it, hiding nothing drawn after.
                depth_stencil: Some(gpu::depth_read_state()),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        // Now all of it at once. These are some seventy shaders, and each is a
        // few hundredths of a second for the processor: in a row, the two
        // seconds a window took to open.
        let cluster_cull = || ClusterCull::new(device);
        let hiz = || HiZ::new(device, 1, 1);
        let aa = || crate::fxaa::Fxaa::new(device, color_format, width.max(1), height.max(1));
        let denoise = || crate::denoise::Denoise::new(device, 1, 1);
        let ssr = || crate::ssr::Ssr::new(device, 1, 1);
        let bloom = || crate::bloom::Bloom::new(device);
        let optics = || crate::optics::Optics::new(device);
        crate::aside::side_by_side!(
            solid,
            solid_xray,
            cluster_solid,
            grid,
            edges,
            faces,
            points,
            marker_line_pipeline,
            marker_point_pipeline,
            id_pipelines,
            contact_pipeline,
            background_pipeline,
            ground_pipeline,
            dfg,
            cluster_cull,
            tiles_0,
            shadows_0,
            volumes_0,
            outline_0,
            screen_0,
            ao_0,
            accum_0,
            hiz,
            aa,
            denoise,
            ssr,
            bloom,
            optics,
        );

        let layouts = MeshLayouts {
            edge: edge_layout,
            id: id_layout,
            // Owned by the cull, because the cull's shader declares it and the
            // two must agree. Copied out here so a mesh can build its bind group
            // without reaching into the cull.
            cluster: cluster_cull.cluster_layout().clone(),
            cluster_draw: cluster_draw_layout,
            store: Arc::new(MeshStore::new()),
            no_clusters: std::sync::OnceLock::new(),
        };
        let dfg_buf = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("dfg"),
                contents: bytemuck::cast_slice(&dfg),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let screen_bind_0 = screen_0.bind_group(device, hdr_0.view(), &screen_params_buf);
        let mut ao_0 = ao_0;
        ao_0.set_contact_depth(device, &contact_depth_0);
        let screen_accum_bind_0 =
            screen_0.bind_group(device, accum_0.mean_view(), &screen_params_buf);
        let hdr_accum_bind_0 = accum_0.bind_source(device, hdr_0.view());
        let light_pictures = crate::light_pictures::LightPictures::none(device);
        let shading_bind = shading_bind_group(
            device,
            &shading_layout,
            &dfg_buf,
            lights.buffer(),
            &shading_globals_buf,
            &shadow_buf_0,
            shadows_0.array_view(),
            tiles_0.buffer(),
            &environment_0,
            &contact_depth_0,
            &behind_0.1,
            ao_0.resolved_view(),
            light_pictures.view(),
        );
        let ground_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground shadow"),
            layout: &ground_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ground_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(shadows_0.array_view()),
                },
            ],
        });
        let cluster_globals_bind_0 = cluster_globals_bind(
            device,
            &cluster_globals_layout,
            &globals_buf,
            cluster_cull.visible_buffer(),
        );
        let cluster_instance_bind_0 = cluster_instance_bind(
            device,
            &cluster_instance_layout,
            cluster_cull.instances_buffer(),
            cluster_cull.instance_size(),
        );

        Self {
            solid,
            solid_xray,
            solid_textures,
            xray: false,
            grid,
            globals_buf,
            globals_bind,
            still_globals_buf,
            still_globals_bind,
            depth_again: false,
            grid_buf,
            grid_bind,
            edges,
            edge_globals_buf,
            edge_globals_bind,
            marker_globals_buf,
            marker_globals_bind,
            marker_storage_layout,
            marker_lines,
            marker_points,
            marker_line_pipeline,
            marker_point_pipeline,
            id_pipelines,
            id_globals_buf,
            id_globals_bind,
            faces,
            points,
            element_globals_buf,
            element_globals_bind,
            element_objects: UniformRing::new(
                device,
                &element_object_layout,
                ELEMENT_OBJECT_SIZE,
                8,
                "element objects",
            ),
            element_object_layout,
            preview_layout,
            preview_buf,
            preview_generation: None,
            preview_bind,
            preview_idle_bits,
            id_objects: UniformRing::new(
                device,
                &id_object_layout,
                ID_OBJECT_SIZE,
                8,
                "id objects",
            ),
            id_object_layout,
            objects: UniformRing::new(device, &object_layout, OBJECT_SIZE, 8, "objects"),
            materials: Vec::new(),
            material_programs: Vec::new(),
            material_sampler: crate::material::sampler(device),
            dressing: false,
            undressed: false,
            globals_layout,
            rendered_objects: UniformRing::new(
                device,
                &rendered_object_layout,
                RENDERED_OBJECT_SIZE,
                8,
                "rendered objects",
            ),
            rendered_object_layout,
            shading_layout,
            shading_bind,
            dfg_buf,
            shading_globals_buf,
            lights,
            shadows: shadows_0,
            shadow_buf: shadow_buf_0,
            shadow_entries: Vec::new(),
            shadow_views: Vec::new(),
            shadow_jobs: Vec::new(),
            ground_job: None,
            light_marks: Vec::new(),
            light_pictures,
            solid_changes: 0,
            packed_lights: Vec::new(),
            tiles: tiles_0,
            screen_params: screen_params_buf,
            screen_bind: screen_bind_0,
            screen_accum_bind: screen_accum_bind_0,
            hdr_accum_bind: hdr_accum_bind_0,
            hdr: hdr_0,
            screen: screen_0,
            // Black: a document with no world is lit only by its lamps.
            world: [0.0; 3],
            environment: environment_0,
            background_pipeline,
            backdrop: None,
            has_environment: false,
            world_rotation: 0.0,
            world_strength: 1.0,
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            extra_bounds: kreate_math::Aabb::EMPTY,
            display: crate::display::Display::default(),
            edge_objects: UniformRing::new(
                device,
                &edge_object_layout,
                EDGE_OBJECT_SIZE,
                8,
                "edge objects",
            ),
            object_layout,
            edge_object_layout,
            layouts,
            cluster_globals_bind: cluster_globals_bind_0,
            cluster_instance_bind: cluster_instance_bind_0,
            cluster_warning: std::sync::atomic::AtomicBool::new(false),
            cluster_generation: cluster_cull.generation(),
            color_format,
            cull: cluster_cull,
            hiz,
            occlusion_culling: false,
            cluster_solid,
            cluster_globals_layout,
            cluster_instance_layout,
            ao: ao_0,
            ambient_occlusion: true,
            depth: depth_0,
            aa,
            outline: outline_0,
            ghosts: crate::ghosts::Ghosts::new(color_format),
            references: crate::references::References::new(color_format),
            volumes: volumes_0,
            volume_signature: 0,
            accum: accum_0,
            accumulate: true,
            pathtracer: None,
            pt_env_map: None,
            path_trace: false,
            path_trace_lens: None,
            denoise,
            path_trace_denoise: true,
            path_trace_bounces: 4,
            transparent_background: false,
            path_trace_mix: false,
            fog: None,
            fog_pass: None,
            lit_from: 0.0,
            path_trace_tile: None,
            path_trace_noise_threshold: 0.01,
            path_trace_batch: 1,
            build_aside: false,
            path_trace_clean: false,
            path_trace_meter: false,
            traced_only: false,
            path_trace_hold: false,
            path_trace_carry: true,
            path_trace_rows: 0,
            path_trace_seconds: None,
            path_trace_patience: TOO_SLOW,
            pt_batch_start: 1,
            pt_batch_count: 1,
            pt_rows: (0, 0),
            pt_row: 0,
            ssr,
            show_reflections: true,
            bloom,
            show_bloom: true,
            optics,
            optics_settings: crate::optics::OpticsSettings::default(),
            contact_shadows: true,
            contact_depth: contact_depth_0,
            contact_pipeline,
            shading_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            material_transmissive: Vec::new(),
            material_cut_outs: Vec::new(),
            kept: KeptPasses::default(),
            device: device.clone(),
            depth_view_proj: None,
            behind: behind_0,
            bloom_intensity: 0.12,
            accum_samples: 0,
            accum_signature: 0,
            accum_looked_at: 0,
            accum_applies: false,
            frame_sample: None,
            resolve_again: std::cell::Cell::new(false),
            temporal_aa: false,
            temporal_previous: None,
            temporal_key: None,
            temporal_frame: 0,
            temporal_now: false,
            frame_jitter: (0.0, 0.0),
            lighting_hashes: LightingHashes::default(),
            glow_for: 0.0,
            show_outline: true,
            antialias: true,
            size: (width.max(1), height.max(1)),
            lit_size: (1, 1),
            render_size: (width.max(1), height.max(1)),
            shading: ShadingMode::Studio,
            background: palette::clear(palette::VIEWPORT),
            grid_line: palette::GRID_LINE,
            show_grid: true,
            show_ground_shadow: true,
            plays: false,
            path_trace_when_still: false,
            keeps_time: device.features().contains(wgpu::Features::TIMESTAMP_QUERY),
            pt_behind: None,
            traces_behind: false,
            path_trace_keep_shader: false,
            path_trace_allowed: true,
            auto_trace: false,
            too_slow: false,
            still_frames: 0,
            studio_lit: false,
            ground_pipeline,
            ground_buf,
            ground_bind,
            ground: None,
            ground_held: None,
            sample_cap: None,
            face_orientation: false,
            cluster_path: false,
            lod_budget: Budget::default(),
            show_wireframe: true,
            show_feature_edges: true,
            show_elements: false,
            needs_pick_depth: true,
            wireframe_width: 1.5,
            point_size: 6.0,
            pick_scale: 1.0,
            max_texture_size: 4096,
            texture_budget: 3 << 30,
            picture_limit: u32::MAX,
        }
    }

    /// Applies hardware-tier budget defaults derived from [`crate::capability::Capabilities::quality_profile`].
    pub fn apply_quality_profile(&mut self, profile: crate::capability::QualityProfile) {
        self.max_texture_size = profile.max_texture_size;
        self.texture_budget = profile.texture_budget;
        self.show_reflections = profile.ssr_enabled;
        self.ambient_occlusion = profile.ao_enabled;
    }

    /// Sets the allocated size of the depth target.
    ///
    /// Clamped to the device limits in the same way the depth texture is, so the
    /// recorded size always describes what was actually allocated.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let max = device.limits().max_texture_dimension_2d;
        let size = (width.clamp(1, max), height.clamp(1, max));
        if size != self.size {
            self.size = size;
            if !self.traced_only {
                self.depth = gpu::create_depth_texture(device, size.0, size.1);
                self.aa.resize(device, size.0, size.1);
                self.outline.resize(device, size.0, size.1);
                self.accum.resize(device, size.0, size.1);
                self.screen_accum_bind =
                    self.screen
                        .bind_group(device, self.accum.mean_view(), &self.screen_params);
                self.ao.resize(device, &self.depth, size.0, size.1);
                self.rebuild_shading_bind(device);
            }
        }
        self.render_size = self.render_size.fit_within(size);
    }

    /// Currently allocated dimensions of the lit-mode render targets (`(1, 1)` when
    /// shading in Studio, Flat, or Wireframe mode).
    pub fn lit_target_size(&self) -> (u32, u32) {
        self.lit_size
    }

    /// Currently allocated dimensions of the path-tracer denoiser (`(1, 1)` when
    /// not actively path-tracing with denoising).
    pub fn denoise_target_size(&self) -> (u32, u32) {
        self.denoise.size()
    }

    /// Allocates lit-mode and path-tracing targets on demand and shrinks them back
    /// to `(1, 1)` placeholders when the active shading mode does not use them.
    fn sync_lazy_targets(&mut self, device: &wgpu::Device) {
        let want_lit = if self.mode().lit() { self.size } else { (1, 1) };
        if want_lit != self.lit_size {
            self.lit_size = want_lit;
            if !self.mode().lit() {
                self.bloom.release();
                self.optics.release();
                let _ = self.tiles.resize(device, 1, 1);
            }
            if !self.traced_only {
                self.contact_depth = gpu::create_depth_texture(device, want_lit.0, want_lit.1);
                self.ao.set_contact_depth(device, &self.contact_depth);
                self.behind = behind_texture(device, want_lit.0, want_lit.1);
                self.rebuild_shading_bind(device);
                self.ssr.resize(device, want_lit.0, want_lit.1);
            }
            self.hdr.resize(device, want_lit.0, want_lit.1);
            self.screen_bind = self
                .screen
                .bind_group(device, self.hdr.view(), &self.screen_params);
            self.hdr_accum_bind = self.accum.bind_source(device, self.hdr.view());
        }
        let want_denoise = if self.path_tracing() && self.path_trace_denoise {
            self.size
        } else {
            (1, 1)
        };
        self.denoise.resize(device, want_denoise.0, want_denoise.1);
        if self.mode() != ShadingMode::Rendered || !self.wants_path_trace_scene() {
            if let Some(pt) = self.pathtracer.as_mut() {
                pt.release_framebuffers(device);
            }
        }
    }

    /// Sets the exact region of the target that is drawn into.
    ///
    /// Must be no larger than the allocated size. Everything else — the aspect
    /// ratio, the pass viewport, and the UVs the caller should sample — follows
    /// from this rather than from the allocation.
    pub fn set_render_size(&mut self, width: u32, height: u32) {
        self.render_size = (
            width.max(1).min(self.size.0),
            height.max(1).min(self.size.1),
        );
    }

    #[inline]
    pub fn render_size(&self) -> (u32, u32) {
        self.render_size
    }

    #[inline]
    pub fn target_size(&self) -> (u32, u32) {
        self.size
    }

    /// The fraction of the target that holds the image, for the caller's UVs.
    ///
    /// Sampling the whole texture instead is the stretch this exists to avoid.
    pub fn uv_extent(&self) -> (f32, f32) {
        (
            self.render_size.0 as f32 / self.size.0 as f32,
            self.render_size.1 as f32 / self.size.1 as f32,
        )
    }

    /// Aspect ratio of the drawn region, which is what the projection needs.
    /// Baked smoke and fire to draw, seen by `camera`. Called each frame
    /// before [`Viewport::prepare`]; an empty list draws none.
    pub fn set_volumes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        volumes: &[crate::volume::VolumeData<'_>],
    ) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for v in volumes {
            (v.smoke.as_ptr() as usize, v.cells).hash(&mut h);
            v.smoke_color.map(f32::to_bits).hash(&mut h);
            (v.detail.to_bits(), v.time.to_bits()).hash(&mut h);
        }
        let signature = h.finish();
        let mut another = signature != self.volume_signature;
        self.volume_signature = signature;
        // The path tracer travels through them too; the raster march draws
        // them where it is not tracing.
        if let Some(pt) = self.pathtracer.as_mut() {
            another |= pt.set_volumes(device, queue, volumes);
            if another {
                pt.forget_history();
            }
        }
        if another {
            self.begin_again();
        }
        if self.traced_only || (volumes.is_empty() && self.volumes.is_empty()) {
            return;
        }
        let aspect = self.aspect();
        let hdr = self.mode().lit();
        self.volumes.set(
            device,
            queue,
            camera,
            aspect,
            &self.depth,
            self.render_size,
            hdr,
            volumes,
        );
    }

    /// The light canvas — [`palette::VIEWPORT_LIGHT`] and its grid — or the
    /// dark one. A change starts the picture's samples over, since the
    /// background is in every one of them.
    pub fn set_light(&mut self, light: bool) {
        let (background, grid) = if light {
            (palette::VIEWPORT_LIGHT, palette::GRID_LINE_LIGHT)
        } else {
            (palette::VIEWPORT, palette::GRID_LINE)
        };
        if self.grid_line != grid {
            self.grid_line = grid;
            self.background = palette::clear(background);
            self.begin_again();
        }
    }

    /// Whether the light canvas is on.
    pub fn is_light(&self) -> bool {
        self.grid_line == palette::GRID_LINE_LIGHT
    }

    /// The grid's line colour as the pass draws it.
    ///
    /// On the light canvas in the lit views the background goes through the
    /// display transform with the grid, and the transform's shoulder pressed
    /// the step between them flat: the lines vanished against the floor and
    /// showed only over a white model. There the line is a share of the
    /// background's own light instead — the transform keeps order, so a
    /// line that much darker stays darker.
    fn grid_line_color(&self) -> [f32; 4] {
        if self.mode().lit() && self.is_light() {
            let [r, g, b, _] = palette::display_rgba(palette::VIEWPORT_LIGHT);
            let k = LIT_LIGHT_GRID_SHARE;
            [r * k, g * k, b * k, 1.0]
        } else {
            palette::display_rgba(self.grid_line)
        }
    }

    pub fn aspect(&self) -> f64 {
        self.render_size.0 as f64 / self.render_size.1 as f64
    }

    /// Uploads per-frame uniforms.
    ///
    /// Takes `&mut self` because the per-draw uniform rings are sized by the
    /// number of *draws*, which the number of meshes does not bound.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        draws: &mut [Draw],
    ) {
        // The camera's inverse, for the background's rays. Written every frame
        // rather than when the lights change, because an orbit moves the camera
        // and nothing else — a background that only followed a light edit would
        // be a sky painted onto the screen.
        let aspect = self.render_size.0 as f64 / self.render_size.1.max(1) as f64;
        // Inverted in `f32`, which is what the projection already is: the
        // camera's matrix is single precision because it is *eye-relative*
        // (§v1's f64 world, narrowed after the subtraction), and inverting a
        // widened copy would be a longer way to the same numbers.
        //
        // What comes out of it is a direction, so the precision that matters is
        // angular and a metre at the far plane is nothing.
        self.inv_view_proj = camera.view_projection(aspect).inverse().to_cols_array_2d();
        queue.write_buffer(
            &self.shading_globals_buf,
            0,
            bytemuck::bytes_of(&self.shading_globals()),
        );
        self.kept.next_frame();
        self.shadows.next_frame();
        self.settle_tracer(device, queue, !self.path_trace_keep_shader);
        self.take_up_materials(device);
        self.solid_textures.take_up(queue);
        // Whoever took them up, here or where they were handed over.
        if self.solid_textures.changes() != self.solid_changes {
            self.solid_changes = self.solid_textures.changes();
            self.begin_again();
        }

        // Where each draw is, about the eye, and the box it is in there.
        let placed: Vec<(glam::Mat4, kreate_math::Aabb)> = draws
            .iter()
            .map(|draw| {
                let m = camera.model_matrix_relative(&draw.transform);
                (m, transformed_bounds(&m, draw.mesh.bounds))
            })
            .collect();
        let frame = crate::lod::Frustum::with_margin(&camera.view_projection(aspect), FRAME_MARGIN);

        // Measured first, because the uniforms written below carry the overlay
        // alphas the measurement produces. One place decides, and every pass —
        // including the id pass — reads that decision, so what is drawn and
        // what is clickable cannot disagree.
        for (draw, (_, box_)) in draws.iter_mut().zip(&placed) {
            // Beside the picture, or behind the eye. What is being edited is
            // asked of nothing: a drag moves it on the GPU, out of its box.
            if !draw.protected() && !frame.may_hold(box_) {
                draw.detail = Detail::HIDDEN;
                draw.out_of_view = true;
                continue;
            }
            let size = ViewSize::measure(
                draw.mesh.bounds,
                &draw.transform,
                camera,
                // The render target's height, not the widget's: at 70% dynamic
                // resolution there genuinely are fewer pixels per vertex, and
                // the decision should follow.
                self.render_size.1,
            );
            draw.detail = Detail::of(size, draw.mesh.counts, &self.lod_budget, draw.protected());
            if self.wire_fades(draw) {
                draw.detail.line_alpha =
                    Detail::line_alpha_of(size, draw.mesh.counts, &self.lod_budget);
            }
        }
        let draws: &[Draw] = draws;

        let aspect = self.aspect();

        if self.cluster_path {
            // Only the draws that survived the object-level cull are handed to
            // the cluster cull, and in the same order the draw loop will use:
            // the argument offset comes from the position in these slices, so a
            // caller that reordered in between would draw another mesh's
            // cluster list.
            let transforms: Vec<DAffine3> = draws
                .iter()
                .filter(|d| d.detail.draw)
                .map(|d| d.transform)
                .collect();
            let counts: Vec<u32> = draws
                .iter()
                .filter(|d| d.detail.draw)
                .map(|d| d.mesh.cluster_count)
                .collect();
            let colors: Vec<[f32; 4]> = draws
                .iter()
                .filter(|d| d.detail.draw)
                .map(|d| d.mesh.color.to_array())
                .collect();
            self.cull.prepare(
                device,
                queue,
                &CullView {
                    camera,
                    aspect,
                    hiz: &self.hiz,
                    occlusion: self.occlusion_culling && self.cluster_path,
                    render_height: self.render_size.1,
                    budget: &self.lod_budget,
                },
                &CullDraws {
                    transforms: &transforms,
                    cluster_counts: &counts,
                    colors: &colors,
                },
            );
            if self.cull.generation() != self.cluster_generation {
                // The shared buffers moved, so every bind group naming them is
                // stale. Rebuilt here rather than checked at draw time, because
                // a bind group that names a freed buffer fails validation at the
                // draw and the message points at the draw, not at the cause.
                self.cluster_globals_bind = cluster_globals_bind(
                    device,
                    &self.cluster_globals_layout,
                    &self.globals_buf,
                    self.cull.visible_buffer(),
                );
                self.cluster_instance_bind = cluster_instance_bind(
                    device,
                    &self.cluster_instance_layout,
                    self.cull.instances_buffer(),
                    self.cull.instance_size(),
                );
                self.cluster_generation = self.cull.generation();
            }
        }
        let unnudged = camera.view_projection(aspect);
        let view_proj = self.next_sample(unnudged, camera.eye(), draws);
        self.sync_lazy_targets(device);
        // The temporal pass: on while moving — the mean's first frame — when
        // the last picture is of the same size and shading to carry over.
        // Path tracing resolves directly into HDR and never updates `accum.mean`,
        // so it must invalidate temporal history rather than letting the first
        // raster frame after orbiting blend against stale accumulation memory.
        let key = (self.render_size, self.mode() as u8);
        let previous = self.temporal_previous.take();
        self.temporal_now = false;
        let raster_accum = self.accum_applies && !self.path_tracing();
        if self.temporal_aa && raster_accum && self.frame_sample == Some(1) {
            if let (Some((before, eye)), true) = (previous, self.temporal_key == Some(key)) {
                let (jx, jy) = self.frame_jitter;
                let moved = (camera.eye() - eye).as_vec3();
                let params = crate::accum::TemporalParams {
                    inv_current: unnudged.inverse().to_cols_array_2d(),
                    previous: before.to_cols_array_2d(),
                    moved: [moved.x, moved.y, moved.z, 0.0],
                    region: [self.render_size.0 as f32, self.render_size.1 as f32],
                    jitter: [jx, jy],
                    weight: crate::accum::TEMPORAL_WEIGHT,
                    _pad: [0.0; 3],
                };
                if self.mode().lit() {
                    self.accum.prepare_temporal_from(
                        device,
                        queue,
                        self.hdr.view(),
                        &self.depth,
                        &params,
                    );
                } else {
                    self.accum
                        .prepare_temporal(device, queue, &self.depth, &params);
                }
                self.temporal_now = true;
            }
        }
        if self.path_tracing() {
            self.temporal_previous = None;
            self.temporal_key = None;
        } else if self.accum_applies && self.frame_sample.is_some() {
            self.temporal_previous = Some((unnudged, camera.eye()));
            self.temporal_key = Some(key);
        } else {
            self.temporal_previous = previous;
        }
        if self.mode().lit() || self.traces_behind {
            self.shading_view_proj = view_proj.to_cols_array_2d();
            queue.write_buffer(
                &self.shading_globals_buf,
                0,
                bytemuck::bytes_of(&self.shading_globals()),
            );
        }
        if self.path_tracing() {
            if let Some(pt) = self.pathtracer.as_mut().filter(|_| self.path_trace_meter) {
                pt.follow_light(device, queue);
            }
            if let Some(n) = self.frame_sample {
                self.glow_for = self.display.exposure;
                self.prepare_tracer(device, queue, camera, aspect);
                if let Some(pt) = self.pathtracer.as_ref() {
                    if self.path_trace_denoise {
                        self.denoise.prepare(
                            device,
                            queue,
                            self.render_size,
                            n,
                            pt.sums(),
                            pt.aux(),
                            pt.fb_generation(),
                        );
                    }
                }
            }
            // What was traced before this frame, which is what has been
            // submitted, is what there is to denoise.
            let gathered = match self.frame_sample {
                Some(_) => self.pt_batch_start.saturating_sub(1),
                None => self.accum_samples,
            };
            let limit = self.sample_limit();
            if let Some(pt) = self.pathtracer.as_mut().filter(|_| self.accum_applies) {
                let mut another = pt.refine(device, queue, gathered, limit);
                // How much of the light glows goes by the exposure.
                another |= self.glow_for != self.display.exposure;
                if another && self.frame_sample.is_none() {
                    self.glow_for = self.display.exposure;
                    self.resolve_again.set(true);
                }
            }
        } else if self.traces_behind {
            self.prepare_tracer(device, queue, camera, aspect);
        }
        if self.mode().lit() && self.show_reflections && !self.path_tracing() {
            // As far as the view is from what it turns about, twice: a floor
            // reflects what stands on it, not the horizon.
            self.ssr.prepare(
                device,
                queue,
                &self.depth,
                self.hdr.view(),
                camera.projection_matrix(aspect),
                camera.view_rotation(),
                self.render_size,
                (camera.distance * 2.0).max(1e-3) as f32,
                self.accum_samples,
            );
        }
        if self.blooming() {
            self.bloom.prepare(
                device,
                queue,
                self.hdr.view(),
                self.render_size,
                self.size,
                self.display.exposure,
                self.bloom_intensity,
                4.0,
                self.optics_settings.bloom_anamorphic,
            );
        }
        let lens = self.blurs_by();
        if !self.optics_settings.is_neutral(lens.is_some()) {
            self.optics.prepare(
                device,
                queue,
                &self.depth,
                self.render_size,
                self.size,
                self.optics_settings,
                lens,
                camera.near_plane() as f32,
                matches!(camera.projection, crate::camera::Projection::Orthographic),
                self.display.exposure,
                self.accum_samples,
            );
        }
        self.aa.set_region(queue, self.render_size);
        // A reach that follows the view: a tenth of the way to what the view
        // is turning about, so the shading looks the same at any zoom.
        self.ao.set_view(
            queue,
            camera.projection_matrix(aspect),
            self.render_size,
            (camera.distance * 0.1).max(1e-4) as f32,
            // Gentler in the rendered view, where the lights already shade
            // the form and the occlusion is grounding rather than drawing it.
            if self.mode().lit() { 0.75 } else { 1.0 },
            self.accum_samples,
        );

        let right = camera.right().as_vec3();
        let up = camera.up().as_vec3();
        let back = right.cross(up).normalize_or_zero();
        let globals = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            params: [
                if self.mode() == ShadingMode::Studio {
                    0.0
                } else {
                    1.0
                },
                if self.face_orientation { 1.0 } else { 0.0 },
                // How opaque the surfaces are in X-ray; zero when off.
                if self.xray { XRAY_ALPHA } else { 0.0 },
                // One when orthographic: the way to the eye is then the
                // camera's back everywhere, not toward the eye point.
                if camera.projection == Projection::Orthographic {
                    1.0
                } else {
                    0.0
                },
            ],
            camera_right: right.extend(0.0).to_array(),
            camera_up: up.extend(0.0).to_array(),
            camera_back: back.extend(0.0).to_array(),
        };
        queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));
        // What is laid over the picture is not averaged over frames as the
        // picture is, so a nudge of the camera would show in it: every line
        // of the grid, every edge and the shadow on the floor shook by half a
        // pixel for as long as anything in the scene moved. So all of it is
        // drawn with the camera as it is.
        let overlay_view_proj = unnudged.to_cols_array_2d();
        let still = Globals {
            view_proj: overlay_view_proj,
            ..globals
        };
        queue.write_buffer(&self.still_globals_buf, 0, bytemuck::bytes_of(&still));

        let inv_view = camera.view_rotation().inverse();
        let eye = camera.eye().as_vec3();
        let tan_half = match camera.projection {
            Projection::Perspective => (camera.fov_y * 0.5).tan() as f32,
            // The grid's ray construction assumes a perspective frustum. An
            // orthographic camera needs a different ray origin per pixel, so it
            // is handled by widening the rays to approximate the framing until
            // the ortho path is written properly.
            Projection::Orthographic => (camera.ortho_height() * 0.5) as f32,
        };
        let grid_globals = GridGlobals {
            view_proj: overlay_view_proj,
            inv_view_row0: inv_view.row(0).to_array(),
            inv_view_row1: inv_view.row(1).to_array(),
            inv_view_row2: inv_view.row(2).to_array(),
            eye_and_tan: [eye.x, eye.y, eye.z, tan_half],
            params: [
                aspect as f32,
                if camera.projection == Projection::Perspective {
                    1.0
                } else {
                    0.0
                },
                camera.ndc_shift().x as f32,
                camera.ndc_shift().y as f32,
            ],
            line_color: self.grid_line_color(),
            axis_x_color: palette::display_rgba(palette::AXIS_X),
            axis_y_color: palette::display_rgba(palette::AXIS_Y),
        };
        queue.write_buffer(&self.grid_buf, 0, bytemuck::bytes_of(&grid_globals));

        queue.write_buffer(
            &self.edge_globals_buf,
            0,
            bytemuck::bytes_of(&EdgeGlobals {
                view_proj: overlay_view_proj,
                params: [
                    self.render_size.0 as f32,
                    self.render_size.1 as f32,
                    self.wireframe_width,
                    // Overlay layer 2. A fraction of the fragment's own depth, so
                    // it is scale-invariant: the same nudge works at a centimetre
                    // and at a kilometre, which a constant bias cannot manage.
                    EDGE_DEPTH_OFFSET,
                ],
                non_manifold_color: palette::display_rgba(palette::EDGE_NON_MANIFOLD),
                seam_color: palette::display_rgba(palette::EDGE_SEAM),
                sharp_color: palette::display_rgba(palette::EDGE_SHARP),
            }),
        );
        queue.write_buffer(
            &self.marker_globals_buf,
            0,
            bytemuck::bytes_of(&MarkerGlobals {
                view_proj: overlay_view_proj,
                params: [
                    self.render_size.0 as f32,
                    self.render_size.1 as f32,
                    // The wireframe's layer: a ring sitting on a wall wins the
                    // tie with the wall, and loses to a wall in front of it.
                    EDGE_DEPTH_OFFSET,
                    0.0,
                ],
            }),
        );

        let parallel = match camera.projection {
            Projection::Perspective => None,
            Projection::Orthographic => Some(camera.forward()),
        };
        self.references
            .prepare(queue, overlay_view_proj, camera.eye(), parallel);
        self.ghosts
            .prepare(device, queue, overlay_view_proj, camera.eye(), self.size);

        queue.write_buffer(
            &self.element_globals_buf,
            0,
            bytemuck::bytes_of(&ElementGlobals {
                view_proj: overlay_view_proj,
                params: [
                    self.render_size.0 as f32,
                    self.render_size.1 as f32,
                    self.point_size,
                    0.0,
                ],
                // The same layer offsets the id pass uses, taken from the same
                // place: the z order of the overlays on screen has to be the z
                // order in the id buffer, or the thing that looks clickable is
                // not the thing that gets clicked.
                layers: [
                    PickDomain::Face.depth_offset(),
                    PickDomain::Vert.depth_offset(),
                    FACE_FILL_ALPHA,
                    0.0,
                ],
            }),
        );

        let count = draws.len() as u32;
        self.objects
            .ensure(device, &self.object_layout, OBJECT_SIZE, count, "objects");
        self.shadows.reserve(device, count);
        self.rendered_objects.ensure(
            device,
            &self.rendered_object_layout,
            RENDERED_OBJECT_SIZE,
            count,
            "rendered objects",
        );
        self.element_objects.ensure(
            device,
            &self.element_object_layout,
            ELEMENT_OBJECT_SIZE,
            count,
            "element objects",
        );
        self.edge_objects.ensure(
            device,
            &self.edge_object_layout,
            EDGE_OBJECT_SIZE,
            count,
            "edge objects",
        );

        // What the shadows will be fitted to, whether or not it is in view.
        let drawn = placed
            .iter()
            .fold(self.extra_bounds, |all, (_, box_)| all.union(*box_));

        // One slot per draw, not per mesh. Pack all active per-object uniform
        // structs into reusable CPU staging slices and flush once per active
        // ring instead of issuing 5 separate `queue.write_buffer` calls per
        // object per frame.
        let need_objects = !self.mode().lit()
            || self.show_outline
            || draws.iter().any(|d| d.weights || d.sculpt_overlay);
        let need_rendered = self.mode().lit();
        let need_elements = self.show_elements;
        let any_editing = draws.iter().any(|d| d.editing);
        let need_edges = draws.iter().any(|d| self.edge_show(d) != EdgeShow::None);
        let need_shadows = (need_rendered && !self.path_tracing()) || self.show_ground_shadow;
        let count = draws.len();
        if need_shadows {
            self.shadows.begin_objects(count);
        }
        if need_objects {
            self.objects.begin_write(count);
        }
        if need_rendered {
            self.rendered_objects.begin_write(count);
        }
        if need_elements {
            self.element_objects.begin_write(count);
        }
        if need_edges {
            self.edge_objects.begin_write(count);
        }
        for (i, (draw, (m, _))) in draws.iter().zip(&placed).enumerate() {
            let m = *m;
            // The shadow pass draws the same geometry from a different
            // camera, so it needs the same model matrix and nothing else.
            if need_shadows {
                let see_through = self.see_through(draw);
                self.shadows.set_object(
                    i as u32,
                    &m,
                    see_through,
                    self.accum_samples,
                    Self::cut_of(draw),
                );
            }
            if !draw.detail.draw && !draw.out_of_view {
                // Drawn by no other pass.
                continue;
            }
            let normal = normal_matrix(&m);
            if need_objects {
                self.objects.write_slot(
                    i,
                    &ObjectData {
                        model: m.to_cols_array_2d(),
                        normal_col0: normal.x_axis.extend(0.0).to_array(),
                        normal_col1: normal.y_axis.extend(0.0).to_array(),
                        normal_col2: normal.z_axis.extend(0.0).to_array(),
                        base_color: draw.mesh.color.to_array(),
                        slot_colors: std::array::from_fn(|k| {
                            draw.colors
                                .get(k)
                                .copied()
                                .filter(|c| c[3] > 0.0)
                                .unwrap_or(draw.mesh.color.to_array())
                        }),
                        slot_layers: std::array::from_fn(|row| {
                            std::array::from_fn(|k| {
                                let slot = row * 4 + k;
                                // The layer whole; a cut-out's threshold in the
                                // fraction, halved so it never rounds to the next.
                                draw.layers.get(slot).map_or(-1.0, |l| {
                                    let clip = draw
                                        .clips
                                        .get(slot)
                                        .copied()
                                        .unwrap_or(0.0)
                                        .clamp(0.0, 0.998);
                                    if *l >= 0 {
                                        *l as f32 + clip * 0.5
                                    } else {
                                        *l as f32
                                    }
                                })
                            })
                        }),
                        paint: [
                            if draw.weights {
                                1.0
                            } else if draw.sculpt_overlay {
                                2.0
                            } else {
                                0.0
                            },
                            // How the outline marks it: see `outline.wgsl`.
                            if !draw.selected {
                                0.0
                            } else if draw.active {
                                1.0
                            } else {
                                0.5
                            },
                            0.0,
                            0.0,
                        ],
                    },
                );
            }
            if need_rendered {
                self.rendered_objects.write_slot(
                    i,
                    &RenderedObject {
                        model: m.to_cols_array_2d(),
                        normal_col0: normal.x_axis.extend(draw.light_class as f32).to_array(),
                        normal_col1: normal.y_axis.extend(0.0).to_array(),
                        normal_col2: normal.z_axis.extend(0.0).to_array(),
                    },
                );
            }
            if need_elements {
                self.element_objects.write_slot(
                    i,
                    &ElementObject {
                        model: m.to_cols_array_2d(),
                        selected_color: selected_color(),
                        unselected_color: palette::display_rgba(palette::HANDLE),
                        flags: [
                            f32::from(u8::from(draw.preview)),
                            // Fades the vertex dots as they grow too dense to read.
                            // The face fill shares this uniform and ignores it: a
                            // fill does not get less legible as the mesh gets
                            // denser, it stays the same colour.
                            draw.detail.point_alpha,
                            0.0,
                            0.0,
                        ],
                    },
                );
            }
            if need_edges {
                let show = self.edge_show(draw);
                self.edge_objects.write_slot(
                    i,
                    &EdgeObject {
                        model: m.to_cols_array_2d(),
                        base_color: if show == EdgeShow::Features {
                            FEATURE_INK
                        } else {
                            palette::display_rgba(palette::WIRE)
                        },
                        selected_color: selected_color(),
                        flags_params: [
                            0.55,
                            1.0,
                            edge_selection_tint(show, draw.selected),
                            f32::from(u8::from(draw.preview)),
                        ],
                        show: [
                            f32::from(u8::from(show == EdgeShow::Selected)),
                            f32::from(u8::from(matches!(
                                show,
                                EdgeShow::Features | EdgeShow::Shape
                            ))),
                            f32::from(u8::from(draw.shape_only)),
                            // A mesh keeps what was selected in it after it
                            // was last edited; that is nothing to show once
                            // its elements are not.
                            f32::from(u8::from(
                                self.show_elements && (!any_editing || draw.editing),
                            )),
                        ],
                        fade: self.edge_fade(draw, show),
                    },
                );
            }
        }
        if need_objects {
            self.objects.flush(queue, count);
        }
        if need_rendered {
            self.rendered_objects.flush(queue, count);
        }
        if need_elements {
            self.element_objects.flush(queue, count);
        }
        if need_edges {
            self.edge_objects.flush(queue, count);
        }

        // The camera as well as the geometry: a parallel light splits its map
        // along the view, so where the resolution goes depends on where the
        // user is looking.
        let aspect = self.render_size.0 as f32 / self.render_size.1.max(1) as f32;
        self.fit_tiles(device, queue, camera);
        self.fit_shadows(
            queue,
            draws,
            &placed,
            drawn,
            camera.eye(),
            crate::shadow::CameraFrustum {
                rotation: camera.rotation.as_quat(),
                fov_y: camera.fov_y as f32,
                aspect,
                shift: camera.ndc_shift().as_vec2(),
                near: camera.near() as f32,
                ortho_half_height: (camera.projection == crate::camera::Projection::Orthographic)
                    .then(|| (camera.ortho_height() * 0.5) as f32),
            },
            // The grid's plane, world zero, eye-relative.
            -camera.eye().z as f32,
        );
        if !self.shadow_jobs.is_empty() || self.ground_job.is_some() {
            self.shadows.flush_objects(queue, count);
        }
        self.write_ground(queue, &grid_globals);
        self.settle_depth(device, draws, view_proj, unnudged);
    }

    /// Decides which camera the depth buffer is of when this frame's overlays
    /// test against it, and whether it is drawn again for that.
    ///
    /// The surfaces are drawn nudged by a fraction of a pixel, another one
    /// each frame, and their depth with them. A line on a slanted face tested
    /// against that is in front of it in one frame and behind it in the next,
    /// so before the overlays the depth is drawn once more, with the camera
    /// the overlays have: positions only, and only where there is an overlay
    /// to draw and the depth there is not of this camera already.
    fn settle_depth(
        &mut self,
        device: &wgpu::Device,
        draws: &[Draw],
        view_proj: glam::Mat4,
        unnudged: glam::Mat4,
    ) {
        let traced = self.path_tracing();
        let wanted = if traced {
            self.pt_needs_raster_depth(draws)
        } else {
            self.overlays_test_depth(draws)
        };
        // A frame that is drawn writes depth with its own camera; one that
        // only presents the settled mean leaves the last one's, and a traced
        // one draws none but what is drawn for this.
        if (self.frame_sample.is_some() || !self.accum_applies) && !(traced && wanted) {
            self.depth_view_proj = Some(view_proj);
        }
        let begins = traced
            && self.frame_sample.is_some()
            && self.pt_batch_start <= 1
            && self.pt_rows.0 == 0;
        self.depth_again = wanted
            && (begins || self.depth_view_proj != Some(unnudged))
            && self.may_draw_depth(device, draws);
        if self.depth_again {
            self.depth_view_proj = Some(unnudged);
        }
    }

    /// Whether anything laid over a rasterised picture tests its depth.
    fn overlays_test_depth(&self, draws: &[Draw]) -> bool {
        // Nothing draws a surface in the wireframe view, and none of what is
        // seen through writes any depth.
        let surfaces = self.mode().lit() || (self.smoothing() && !self.xray);
        let rendered = self.mode() == ShadingMode::Rendered;
        let markers = self.marker_lines.count > 0 || self.marker_points.count > 0;
        surfaces
            && !self.traced_only
            && (self.ground.is_some()
                || (!rendered
                    && (self.show_grid || markers || self.ghosts.any() || self.references.any()))
                || self.show_elements
                || (self.show_outline && draws.iter().any(|d| d.selected))
                || draws.iter().any(|d| self.edge_show(d) != EdgeShow::None))
    }

    /// Whether what draws the depth of every surface here is there. Asks for
    /// what is not: a material with holes has a shader for it.
    fn may_draw_depth(&mut self, device: &wgpu::Device, draws: &[Draw]) -> bool {
        if !self.mode().lit() {
            return true;
        }
        let mut holed: Vec<usize> = draws
            .iter()
            .filter(|draw| draw.may_surface())
            .flat_map(|draw| {
                let runs = draw.mesh.submeshes.iter();
                runs.map(|run| draw.material_for(run.slot))
            })
            .filter(|material| self.may_cut(*material))
            .map(|material| material as usize)
            .collect();
        holed.sort_unstable();
        holed.dedup();
        let layouts = [
            &self.globals_layout,
            &self.rendered_object_layout,
            &self.shading_layout,
        ];
        let mut ready = true;
        for at in holed {
            let Some(look) = self.materials.get_mut(at).and_then(Dressed::seen_mut) else {
                continue;
            };
            let pictures = look.material.pictures();
            let program = look.cut.get_or_insert_with(|| {
                let layouts = layouts.map(Clone::clone);
                // Told from the program that shades it by the text it is
                // known by.
                let known_by = format!("{}\n// Its holes.\n", look.program.wgsl);
                crate::material::Program::of(device, &known_by, move |device, wgsl| {
                    cut_pipeline(device, &layouts, pictures, wgsl)
                })
            });
            if !self.build_aside {
                let _ = program.wait();
            }
            ready &= program.ready().is_some();
        }
        ready
    }

    /// Works out which lights reach which square of the screen.
    ///
    /// Before the shadow frames and long before the geometry, because the
    /// shading pass reads its result and a compute pass has to be recorded
    /// ahead of the pass that consumes it.
    ///
    /// Only in the mode that shades with the scene's lights. The others light
    /// themselves, and culling for them would be a compute pass whose output
    /// nothing reads.
    fn fit_tiles(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, camera: &Camera) {
        // Nor for a traced picture, whose rays go anywhere.
        if !self.mode().lit() || self.path_tracing() {
            return;
        }
        let (w, h) = self.render_size;
        if self.tiles.resize(device, w, h) {
            // The lists moved, so the bind group over them is stale.
            self.rebuild_shading_bind(device);
            // The globals carry how many tiles across the grid is, and it has
            // just changed.
            queue.write_buffer(
                &self.shading_globals_buf,
                0,
                bytemuck::bytes_of(&self.shading_globals()),
            );
        }
        let aspect = w as f32 / h.max(1) as f32;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tile cull"),
        });
        self.tiles.cull(
            device,
            queue,
            &mut encoder,
            self.lights.buffer(),
            self.lights.count(),
            camera,
            aspect,
        );
        queue.submit([encoder.finish()]);
    }

    /// Fits each casting light's shadow frame to what is being drawn.
    ///
    /// Here rather than beside [`Viewport::set_lights`] because a frustum is
    /// fitted to geometry, and this is the call that has it. That ordering was
    /// the other way round once and the cost was the whole feature: the
    /// application never told the renderer what the scene contained, so every
    /// frustum came back `None` and no shadow was ever drawn — while the
    /// renderer's own tests, which did tell it, passed.
    ///
    /// Only the maps that would come out another way are drawn again: a
    /// lamp's stays right however the camera moves, until the lamp or
    /// something in its light does. See [`crate::shadow::Drawn`].
    #[allow(clippy::too_many_arguments)]
    fn fit_shadows(
        &mut self,
        queue: &wgpu::Queue,
        draws: &[Draw],
        placed: &[(glam::Mat4, kreate_math::Aabb)],
        bounds: kreate_math::Aabb,
        eye: glam::DVec3,
        camera: crate::shadow::CameraFrustum,
        floor: f32,
    ) {
        use crate::shadow::{Drawn, GpuShadow, Mark, ShadowView, GROUND_LAYER};
        // Every light starts casting nothing, and a light whose frustum sees
        // nothing keeps that entry — which is what stops a matrix from an
        // earlier frame shadowing this one.
        self.shadow_entries.clear();
        self.shadow_views.clear();
        self.shadow_jobs.clear();
        self.ground_job = None;
        // The other modes light themselves. Fitting frames for lights nothing
        // reads would be a pass per lamp for no picture at all; and a traced
        // picture's rays ask the scene.
        let lit = self.mode().lit() && !self.path_tracing();
        let on_ground = self.has_ground(bounds);
        if !lit && !on_ground {
            self.ground = None;
            return;
        }
        // What each draw casts by; `None` for one that casts nothing.
        let casts: Vec<Option<u64>> = draws.iter().map(|d| self.cast_mark(d)).collect();
        let scene = Mark::default()
            .and_all(casts.iter().flatten().copied())
            .get();
        self.ground = match on_ground {
            true => self.fit_ground(queue, draws, placed, &casts, bounds, eye, floor),
            false => None,
        };
        if !lit {
            return;
        }
        self.shadow_entries
            .resize(self.packed_lights.len(), GpuShadow::NONE);
        // Which frames there are: of which light, which of its faces, and the
        // mark of what it is drawn from apart from the scene.
        let mut wanted: Vec<(usize, usize, ShadowView, u64)> = Vec::new();
        'lights: for (index, light) in self.packed_lights.iter().enumerate() {
            if light.flags & crate::lights::FLAG_SHADOW == 0 {
                continue;
            }
            let of = Mark::default().and(self.light_marks.get(index).copied().unwrap_or(0));
            // A point light wants a frame per cube face it can see anything
            // through, so what comes back is a list. The budget is in layers
            // and not in lights: one lamp in a room is six of them.
            for (face, view) in crate::shadow::shadow_views(light, bounds, Some(camera)) {
                if wanted.len() >= GROUND_LAYER {
                    // Out of layers. The faces already taken still shadow, and
                    // the rest of this light does not — which is the same
                    // partial answer a light past the cap gets, and better than
                    // dropping the faces that were affordable.
                    break 'lights;
                }
                let of = of.and(face as u64).and(u64::from(view.near.to_bits()));
                let of = match crate::shadow::is_parallel(light) {
                    // Its frames follow the view.
                    true => of
                        .and_all(
                            view.view_proj
                                .to_cols_array()
                                .map(|v| u64::from(v.to_bits())),
                        )
                        .and_all(eye.to_array().map(f64::to_bits)),
                    false => of,
                };
                wanted.push((index, face, view, of.get()));
            }
        }
        // Each to the layer that has it, and the rest to those left over.
        let held: Vec<Option<Drawn>> = (0..GROUND_LAYER).map(|l| self.shadows.drawn(l)).collect();
        let mut free = [true; GROUND_LAYER];
        let mut layers: Vec<Option<usize>> = wanted
            .iter()
            .map(|(_, _, _, of)| {
                let layer = held
                    .iter()
                    .zip(&free)
                    .position(|(held, free)| *free && held.is_some_and(|held| held.light == *of))?;
                free[layer] = false;
                Some(layer)
            })
            .collect();
        for layer in layers.iter_mut().filter(|l| l.is_none()) {
            *layer = free.iter().position(|free| *free);
            if let Some(layer) = layer {
                free[*layer] = false;
            }
        }
        let mut frames: Vec<Vec<(usize, ShadowView, u32)>> =
            vec![Vec::new(); self.packed_lights.len()];
        for ((index, face, view, of), layer) in wanted.into_iter().zip(layers) {
            let Some(layer) = layer else { continue };
            let held = held[layer].filter(|held| held.light == of);
            if held.is_none_or(|held| held.scene != scene) {
                // What casts in this frame. Detail is deliberately ignored: an
                // object simplified out of the picture still casts a shadow
                // onto what is left, and an object that stopped casting when
                // it got small would have its shadow blink out as the camera
                // pulled back.
                let inside = crate::lod::Frustum::of(&view.view_proj);
                let mut seen = Mark::default();
                let mut list = Vec::new();
                let shadowed = self.packed_lights[index].links[1];
                for (i, (draw, cast)) in draws.iter().zip(&casts).enumerate() {
                    let Some(cast) = cast else { continue };
                    if shadowed & (1 << draw.light_class) == 0 {
                        continue;
                    }
                    // A mesh being edited may be out of its box: see `prepare`.
                    let inside = draw.editing || inside.may_hold(&placed[i].1);
                    if inside {
                        seen = seen.and(*cast);
                    }
                    list.push((i as u32, inside));
                }
                let seen = seen.get();
                if let Some(held) = held.filter(|held| held.seen == seen) {
                    // Something moved, out of this light's sight.
                    self.shadows.keep(layer, Drawn { scene, ..held });
                } else {
                    self.shadows.set_view(queue, layer, &view);
                    self.shadow_jobs.push(ShadowJob {
                        layer,
                        draws: list,
                        drawn: Drawn {
                            light: of,
                            scene,
                            seen,
                            view,
                            eye,
                        },
                    });
                }
            }
            self.shadow_views.push(view);
            frames[index].push((face, view, layer as u32));
        }
        for (entry, frames) in self.shadow_entries.iter_mut().zip(&frames) {
            if !frames.is_empty() {
                *entry = GpuShadow::pack(frames, crate::shadow::DEPTH_BIAS);
            }
        }
        if !self.shadow_entries.is_empty() {
            queue.write_buffer(
                &self.shadow_buf,
                0,
                bytemuck::cast_slice(&self.shadow_entries),
            );
        }
    }

    /// What a draw's shadow is made of, as a number another shadow has not:
    /// its shape, its place, and what of the light it lets by. `None` for one
    /// that casts nothing.
    fn cast_mark(&self, draw: &Draw) -> Option<u64> {
        // A see-through object casts as much shadow as light it stops: all of
        // a solid's, none of clear glass's.
        let see_through = self.see_through(draw);
        if draw.mesh.counts.triangles == 0 || see_through >= 1.0 || draw.wire_only {
            return None;
        }
        let mut mark = crate::shadow::Mark::default()
            .and(draw.mesh.stamp.get())
            .and(u64::from(draw.light_class))
            .and_all(draw.transform.to_cols_array().map(f64::to_bits));
        if see_through > 0.0 {
            // Other texels drop out each time.
            mark = mark
                .and(u64::from(see_through.to_bits()))
                .and(u64::from(self.accum_samples));
        }
        if let Some((layer, clip)) = Self::cut_of(draw) {
            mark = mark
                .and(u64::from(layer))
                .and(u64::from(clip.to_bits()))
                .and(self.solid_textures.changes());
        }
        Some(mark.get())
    }

    /// One draw as a shadow pass takes it.
    fn shadow_draw<'a>(
        &self,
        index: u32,
        inside: bool,
        draw: &'a Draw,
    ) -> crate::shadow::ShadowDraw<'a> {
        crate::shadow::ShadowDraw {
            index,
            mesh: draw.mesh,
            inside,
            see_through: self.see_through(draw) > 0.0,
            cut: Self::cut_of(draw).is_some(),
        }
    }

    /// Draws one shadow map.
    fn encode_shadow(&self, encoder: &mut wgpu::CommandEncoder, job: &ShadowJob, draws: &[Draw]) {
        let list: Vec<_> = job
            .draws
            .iter()
            .filter_map(|&(i, inside)| Some(self.shadow_draw(i, inside, draws.get(i as usize)?)))
            .collect();
        self.shadows.encode(
            &self.device,
            encoder,
            job.layer,
            &self.solid_textures.bind,
            draws.len(),
            &list,
        );
        self.shadows.keep(job.layer, job.drawn);
    }

    /// Whether what is drawn casts onto a floor.
    fn has_ground(&self, bounds: kreate_math::Aabb) -> bool {
        // The rendered view's own lights cast their own shadows: only the
        // studio's floor is drawn there. Kept while the still view is traced
        // for quality, so the floor's shadow does not vanish as the view
        // comes to rest and come back as it moves; dropped when tracing was
        // asked for, as a render does.
        let rendered_without =
            self.mode() == ShadingMode::Rendered && (!self.studio_lit || self.path_trace);
        self.show_ground_shadow
            && self.mode() != ShadingMode::Wireframe
            && !rendered_without
            && !bounds.is_empty()
    }

    /// The ground shadow's frame: a map looking straight up under what is
    /// drawn and a margin round it for the soft edge, onto a floor at the
    /// grid's height — or under the model, when it reaches well below the
    /// grid, as Fusion sets its floor at the part's foot.
    ///
    /// Its map is drawn again when what stands on the floor is another thing,
    /// and not for a camera that went elsewhere.
    #[allow(clippy::too_many_arguments)]
    fn fit_ground(
        &mut self,
        queue: &wgpu::Queue,
        draws: &[Draw],
        placed: &[(glam::Mat4, kreate_math::Aabb)],
        casts: &[Option<u64>],
        bounds: kreate_math::Aabb,
        eye: glam::DVec3,
        grid: f32,
    ) -> Option<GroundFrame> {
        use crate::shadow::{Drawn, Mark, GROUND_LAYER};
        let mut below = ground_below_grid(bounds.min.z - grid, bounds.max.z - grid);
        let mut height = (bounds.max.z - grid + below).max(1e-3);
        // What the shadow can spread over: its widest is about a third of
        // the height out from the footprint.
        let size = bounds.size();
        let mut spread = size.x.max(size.y).max(height) * 0.35 + 0.05;
        let held = self.ground_held.take().filter(|_| self.plays);
        if self.plays {
            let held = held.unwrap_or_default();
            below = below.max(held.below);
            height = height.max(held.height);
            spread = spread.max(held.spread);
            self.ground_held = Some(GroundHeld {
                below,
                height,
                spread,
            });
        }
        let floor = grid - below;
        // All that is drawn, which the frame is fitted to, cast it or not.
        let extra = self.extra_bounds;
        let scene = draws
            .iter()
            .zip(casts)
            .fold(Mark::default(), |all, (draw, cast)| {
                all.and(draw.mesh.stamp.get())
                    .and_all(draw.transform.to_cols_array().map(f64::to_bits))
                    .and(cast.unwrap_or(0))
            })
            .and_all(
                [extra.min, extra.max]
                    .into_iter()
                    .flat_map(|p| p.to_array().map(|v| u64::from(v.to_bits()))),
            )
            // What else the frame is fitted to: nothing for a view at rest.
            .and_all(
                held.into_iter()
                    .flat_map(|h| [h.below, h.spread].map(|v| u64::from(v.to_bits()))),
            )
            .get();
        let held = self.shadows.drawn(GROUND_LAYER);
        let view = match held.filter(|held| held.scene == scene) {
            Some(held) => held.about(eye),
            None => {
                let pad = spread * 1.1;
                // From the foot of what dips into the floor, too: cut off at
                // the floor it would be open from below, and as high above it
                // as its top is.
                let foot = floor.min(bounds.min.z);
                let framed = kreate_math::Aabb::new(
                    kreate_math::Vec3::new(bounds.min.x - pad, bounds.min.y - pad, foot),
                    kreate_math::Vec3::new(bounds.max.x + pad, bounds.max.y + pad, bounds.max.z),
                );
                // Up from under the floor, so the map keeps undersides: see
                // `ground_shadow.wgsl`.
                let view = crate::shadow::sun_view_of(
                    kreate_math::Vec3::Z,
                    &framed.corners(),
                    framed,
                    crate::shadow::SourceSize::Angular(0.0),
                )?;
                self.shadows.set_view(queue, GROUND_LAYER, &view);
                // What casts onto the floor: everything that rises above it.
                // A floor of the user's own, a plane lying on the ground,
                // would otherwise shadow itself everywhere it is — and all
                // round it once something else reaches below the grid.
                let rises = |box_: &kreate_math::Aabb| {
                    let lies = box_.size().z <= GROUND_CLEARANCE
                        && (box_.max.z - grid).abs() <= GROUND_CLEARANCE;
                    !box_.is_empty() && !lies && box_.max.z > floor + GROUND_CLEARANCE
                };
                self.ground_job = Some(ShadowJob {
                    layer: GROUND_LAYER,
                    draws: (0u32..)
                        .zip(casts.iter().zip(placed))
                        .filter(|(_, (cast, (_, box_)))| cast.is_some() && rises(box_))
                        .map(|(i, _)| (i, true))
                        .collect(),
                    drawn: Drawn {
                        light: 0,
                        scene,
                        seen: 0,
                        view,
                        eye,
                    },
                });
                view
            }
        };
        Some(GroundFrame {
            view,
            floor,
            height,
            spread,
        })
    }

    /// The ground shadow's uniforms, from the grid's: the same camera and
    /// the same floor-finding rays.
    fn write_ground(&self, queue: &wgpu::Queue, grid: &GridGlobals) {
        let Some(frame) = self.ground else {
            return;
        };
        let [aspect, perspective, shift_x, shift_y] = grid.params;
        queue.write_buffer(
            &self.ground_buf,
            0,
            bytemuck::bytes_of(&GroundGlobals {
                view_proj: grid.view_proj,
                inv_view_row0: grid.inv_view_row0,
                inv_view_row1: grid.inv_view_row1,
                inv_view_row2: grid.inv_view_row2,
                eye_and_tan: grid.eye_and_tan,
                params: [aspect, perspective, frame.floor, GROUND_SHADOW_OPACITY],
                light_view_proj: frame.view.view_proj.to_cols_array_2d(),
                light: [
                    (frame.view.far - frame.view.near).max(1e-6),
                    frame.view.texel_world,
                    crate::shadow::GROUND_LAYER as f32,
                    // Gone by about the model's own height: a part resting on
                    // the floor is dark under it, a lamp hung over it is not.
                    (frame.height * 0.9).clamp(0.05, 50.0),
                ],
                extra: [frame.spread, shift_x, shift_y, 0.0],
            }),
        );
    }

    /// Points the overlays at what a rubber-band drag would select.
    ///
    /// `bits` is the bitset the compute reduction produced this frame, read
    /// directly rather than copied back: that is what lets the highlight follow
    /// the drag with no readback and no upload, so what the user sees during the
    /// drag is what the commit will apply.
    ///
    /// Must be called every frame the overlays are drawn, active or not. A
    /// pipeline with a bind group in its layout needs one bound, and leaving a
    /// stale one in place would keep highlighting the previous drag.
    /// Hands the scene's lights to the rendered pass.
    ///
    /// Per frame, because every position is rebased onto the camera: a light
    /// two metres from a camera parked a thousand million units out is `2.0`
    /// that way and `0.0` through absolute single precision. The eye moves, so
    /// the packing has to be redone.
    ///
    /// Taken as [`crate::lights::PlacedLight`] rather than read from a
    /// document, because this crate cannot see one. The app does the joining
    /// and the unit conversion, which is where `Light::axial_candela` lives.
    /// The world's radiance: one colour in every direction.
    ///
    /// Set beside the lights because it is one, and the brightest one in most
    /// scenes. Black is a scene lit only by its lamps, which is a real thing
    /// to want and is what a document with no world means.
    pub fn set_world(&mut self, radiance: [f32; 3]) {
        self.world = radiance;
        self.lighting_hashes.world = Self::hash_lighting(&radiance);
    }

    /// What hangs in the air, or nothing. To be called before the lights are
    /// handed over, which is when the eye it is seen from is known.
    pub fn set_fog(&mut self, device: &wgpu::Device, fog: Option<crate::fog::Fog>) {
        let fog = fog.filter(|f| f.thickness > 0.0);
        if self.fog == fog {
            return;
        }
        self.fog = fog;
        self.lighting_hashes.fog = Self::hash_lighting(&fog);
        if fog.is_some() && self.fog_pass.is_none() {
            self.fog_pass = Some(crate::fog::FogPass::new(device, &self.shading_layout));
        }
    }

    /// Hashes a lighting input for the mean's signature.
    fn hash_lighting(what: &dyn std::fmt::Debug) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{what:?}").hash(&mut h);
        h.finish()
    }

    /// Widens what the shadows are fitted to, in eye-relative metres.
    ///
    /// Not normally needed and empty by default. The shadow frames are fitted
    /// to the draws [`Viewport::prepare`] is given, because those are the scene
    /// as far as this pass is concerned: something absent from the list is not
    /// drawn, so it has nothing to cast onto and nothing to cast from.
    ///
    /// This is for the case that breaks that rule — a caster deliberately kept
    /// out of the draw list, or a frustum a caller wants larger than the
    /// geometry for its own reasons. It was a required call once, and that was
    /// wrong in the way a required call always is: the application forgot it and
    /// every shadow silently vanished, while the renderer's own tests passed.
    pub fn set_extra_bounds(&mut self, bounds: kreate_math::Aabb) {
        self.extra_bounds = bounds;
    }

    /// How many shadow maps this frame's picture reads.
    ///
    /// Exposed because the cost is invisible in the picture: a light that casts
    /// nothing is skipped by the shader as well, so a renderer that gave every
    /// light a map would draw the scene an extra time per lamp and look
    /// identical. Only a count can see that.
    pub fn shadow_pass_count(&self) -> usize {
        self.shadow_views.len()
    }

    /// How many of those are drawn this frame, rather than kept from an
    /// earlier one, and the floor's with them.
    pub fn shadow_maps_drawn(&self) -> usize {
        self.shadow_jobs.len() + usize::from(self.ground_job.is_some())
    }

    /// How many draws of surfaces, edges and shadows the last frame recorded:
    /// none, once what is drawn stays the same. See [`crate::kept`].
    pub fn draws_recorded(&self) -> usize {
        let passes = self.kept.all().map(|pass| pass.borrow().recorded());
        passes.iter().sum::<usize>() + self.shadows.draws_recorded()
    }

    pub fn set_lights(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        eye: glam::DVec3,
        lights: &[crate::lights::PlacedLight],
    ) {
        self.lighting_hashes.lights = Self::hash_lighting(&lights);
        self.lit_from = eye.z;
        let before = self.lights.capacity();
        // The count is kept by `Lights` and read by the cull pass, which is
        // now the only thing that needs to know how many of the buffer is live.
        self.lights.upload(device, queue, eye, lights);
        // The light buffer grows by being replaced, and this bind group holds
        // the old one. The capacity is what says that happened — it changes
        // only in the branch that replaces the buffer — and rebuilding only
        // then keeps a bind group per frame out of the common case.
        if self.lights.capacity() != before {
            // The shadow buffer has to keep pace: it is parallel to the lights
            // and the shader indexes both with the same number.
            self.shadow_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shadow entries"),
                size: (std::mem::size_of::<crate::shadow::GpuShadow>()
                    * self.lights.capacity().max(1) as usize) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rebuild_shading_bind(device);
            // The cull pass holds the light buffer too, and it has just moved.
            self.tiles.forget_bindings();
        }

        // Kept for `prepare`, which fits the shadow frames: it is the call
        // that sees the geometry, and a frustum is fitted to geometry.
        self.packed_lights.clear();
        self.packed_lights.extend(
            lights
                .iter()
                .map(|light| crate::lights::GpuLight::pack(light, eye)),
        );
        self.light_marks.clear();
        self.light_marks
            .extend(lights.iter().map(crate::shadow::mark_of));
        queue.write_buffer(
            &self.shading_globals_buf,
            0,
            bytemuck::bytes_of(&self.shading_globals()),
        );
    }

    /// What the shading pass needs to know about the frame.
    ///
    /// One place, because it was already written out twice and the environment
    /// would have made three — and a uniform assembled differently in three
    /// places is one that is right in two of them.
    fn shading_globals(&self) -> ShadingGlobals {
        ShadingGlobals {
            tiles_across: self.tiles.across(),
            tile_capacity: crate::tiles::MAX_LIGHTS_PER_TILE,
            region: if self.mode().lit() {
                [self.render_size.0, self.render_size.1]
            } else {
                [0, 0]
            },
            world: [
                self.world[0],
                self.world[1],
                self.world[2],
                // The flag, and it is what stops the flat colour and the cube
                // both lighting the scene. A world has one background or the
                // other.
                if self.has_environment { 1.0 } else { 0.0 },
            ],
            environment: [
                self.world_rotation.cos(),
                self.world_rotation.sin(),
                self.environment.roughest(),
                self.world_strength,
            ],
            sh9: crate::environment::sh9_bytes(self.environment.sh9()),
            inv_view_proj: self.inv_view_proj,
            view_proj: self.shading_view_proj,
            flags: [
                if self.contact_applies() { 1.0 } else { 0.0 },
                // The preview shows a glow as its colour, no brighter than a
                // white surface under the preview's own light: its nits are
                // the scene's, and against a light that is not the scene's
                // they wash out everything near them.
                if self.mode() == ShadingMode::Material {
                    let w = self.world;
                    ((0.2126 * w[0] + 0.7152 * w[1] + 0.0722 * w[2]) * 1.5).max(1e-3)
                } else {
                    0.0
                },
                // The still view's frame, for the shadow filter's turn.
                self.accum_samples as f32,
                // Nonzero when `screen_ao` (GTAO from `contact_depth`) shades
                // ambient/IBL lighting in `rendered.wgsl`.
                if self.ambient_occlusion
                    && !self.xray
                    && !self.path_tracing()
                    && !self.traces_behind
                {
                    1.0
                } else {
                    0.0
                },
            ],
            backdrop: match self.backdrop {
                Some([top, _]) => [top[0], top[1], top[2], 1.0],
                None => [0.0; 4],
            },
            backdrop_low: match self.backdrop {
                Some([_, low]) => [low[0], low[1], low[2], 0.0],
                None => [0.0; 4],
            },
            fog: crate::fog::Fog::packed(self.fog.as_ref(), self.lit_from)[0],
            fog_color: crate::fog::Fog::packed(self.fog.as_ref(), self.lit_from)[1],
        }
    }

    /// Says which materials let light through: drawn after the solids, over
    /// a copy of them. Parallel to what `set_materials` was given.
    ///
    /// How much, zero to one, and not only whether: a shadow is darkened by
    /// what does not pass, so a material at a tenth transmission keeps nine
    /// tenths of its shadow.
    pub fn set_transmissive(&mut self, transmission: &[f32]) {
        self.lighting_hashes.transmissive = Self::hash_lighting(&transmission);
        self.material_transmissive.clear();
        self.material_transmissive.extend_from_slice(transmission);
    }

    /// Says which materials may leave out parts of what wears them, by their
    /// alpha. Parallel to what `set_materials` was given.
    ///
    /// A thing that is all there is drawn into the depth first and hides what
    /// is behind it before any of that is shaded; one with holes cannot be. A
    /// material nothing was said about is taken to have them.
    pub fn set_cut_outs(&mut self, cut: &[bool]) {
        self.material_cut_outs.clear();
        self.material_cut_outs.extend_from_slice(cut);
    }

    /// Whether every pixel a draw covers is its own: drawn, none of it cut
    /// away, and nothing seen through it.
    fn covers(&self, draw: &Draw) -> bool {
        let runs = &draw.mesh.submeshes;
        runs.iter().map(|run| run.count).sum::<u32>() == draw.mesh.counts.triangles * 3
            && runs.iter().all(|run| {
                let material = draw.material_for(run.slot);
                let at = material as usize;
                !self.transmissive(material)
                    && !self.may_cut(material)
                    && self
                        .materials
                        .get(at)
                        .is_some_and(|dressed| dressed.drawable().is_some())
            })
    }

    fn transmission(&self, material: u32) -> f32 {
        self.material_transmissive
            .get(material as usize)
            .copied()
            .unwrap_or(0.0)
    }

    fn transmissive(&self, material: u32) -> bool {
        self.transmission(material) > 0.0
    }

    /// Whether a material may leave parts of its surface out. One nothing was
    /// said about may.
    fn may_cut(&self, material: u32) -> bool {
        self.material_cut_outs.get(material as usize) != Some(&false)
    }

    /// How much light passes through a whole draw: the least of its runs, so
    /// a draw with any solid part shadows as a solid.
    fn see_through(&self, draw: &Draw) -> f32 {
        if draw.mesh.submeshes.is_empty() {
            return 0.0;
        }
        draw.mesh
            .submeshes
            .iter()
            .map(|run| self.transmission(draw.material_for(run.slot)))
            .fold(1.0, f32::min)
    }

    /// Whether this frame's rendered view darkens where things touch: on, the
    /// rendered mode, and rasterised — the path tracer's shadows are exact.
    fn contact_applies(&self) -> bool {
        self.contact_shadows && self.mode().lit() && !self.path_tracing() && !self.traces_behind
    }

    /// Replaces the environment with one built from an equirectangular image.
    ///
    /// The pixels are `Rgba16Float`, which is what an environment is: §2.1's
    /// working space has no upper bound and a sky is mostly above one.
    ///
    /// Rebuilding is the *whole* of it — six faces and their mips — so this is
    /// for when the image changes and not for when the rotation does. Turning
    /// a sky is [`Viewport::set_world_rotation`], which costs a uniform write.
    pub fn set_environment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) {
        let (width, height, pixels) = crate::environment::fit(
            width,
            height,
            pixels,
            device.limits().max_texture_dimension_2d,
        );
        let pixels = &pixels[..];
        self.environment =
            crate::environment::Environment::new(device, queue, width, height, pixels);
        self.has_environment = true;
        // Where its light comes from, for the path tracer to aim at.
        let map = crate::environment::ImportanceMap::of(width, height, pixels);
        if let Some(pt) = self.pathtracer.as_mut() {
            pt.set_environment(device, Some(&map));
        }
        self.pt_env_map = Some(map);
        self.rebuild_shading_bind(device);
        queue.write_buffer(
            &self.shading_globals_buf,
            0,
            bytemuck::bytes_of(&self.shading_globals()),
        );
    }

    /// Goes back to a flat world.
    pub fn clear_environment(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !self.has_environment {
            return;
        }
        self.environment = crate::environment::Environment::placeholder(device);
        self.has_environment = false;
        self.pt_env_map = None;
        if let Some(pt) = self.pathtracer.as_mut() {
            pt.set_environment(device, None);
        }
        self.rebuild_shading_bind(device);
        queue.write_buffer(
            &self.shading_globals_buf,
            0,
            bytemuck::bytes_of(&self.shading_globals()),
        );
    }

    /// Replaces the materials a rendered frame can draw with.
    ///
    /// Each one arrives compiled: the code its graph produced, the constants
    /// that go with it, and whatever pictures it samples. The application
    /// compiles them, because `kreate-render` cannot see a document and a
    /// shading graph is one of the document's things.
    ///
    /// A shader is built per distinct *code*, not per material, which is what
    /// keeps a scene of tinted plastics to one, and a picture is on the device
    /// once whoever reads it — see [`crate::material`] and
    /// [`crate::pictures`]. A material that is as it was costs nothing, and
    /// what has to be made is made as [`Viewport::build_aside`] says: beside
    /// the caller's work, or before this returns.
    pub fn set_materials(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &[MaterialSource<'_>],
    ) {
        let limit = crate::pictures::limit_for(
            materials.iter().flat_map(|m| m.pictures),
            self.max_texture_size,
            self.texture_budget,
        );
        self.picture_limit = limit;
        let mut before = std::mem::take(&mut self.materials).into_iter();
        self.lighting_hashes.materials.clear();
        for (i, source) in materials.iter().enumerate() {
            self.lighting_hashes.materials.push(material_hash(
                i,
                source.wgsl,
                source.constants,
                source.pictures,
            ));
            let (own, meanwhile) = before.next().map(|d| (d.own, d.meanwhile)).unzip();
            let own = self.dress(
                device,
                queue,
                own,
                (source.wgsl, source.constants),
                source.pictures,
                limit,
            );
            let meanwhile = source
                .meanwhile
                .filter(|plain| self.build_aside && plain.wgsl != source.wgsl)
                .filter(|_| own.pipeline.is_none())
                .map(|plain| {
                    let code = (plain.wgsl, plain.constants);
                    self.dress(device, queue, meanwhile.flatten(), code, &[], limit)
                });
            self.materials.push(Dressed { own, meanwhile });
        }
        drop(before);
        self.dressing = true;
        if !self.build_aside {
            self.wait_for_materials();
        }
        self.take_up_materials(device);
    }

    /// Returns when every shader and picture of the materials is there.
    fn wait_for_materials(&self) {
        for dressed in &self.materials {
            dressed.own.material.wait();
            if let Err(why) = dressed.own.program.wait() {
                // A caller that waits has nothing else to show, and one that
                // is being worked on is to hear of it.
                if cfg!(debug_assertions) {
                    panic!("a material's shader: {why}");
                }
            }
        }
    }

    /// One shader with its numbers and pictures: `before` again, where it is
    /// that very one.
    fn dress(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        before: Option<Look>,
        (wgsl, constants): (&str, &[[f32; 4]]),
        pictures: &[Arc<crate::pictures::Picture>],
        limit: u32,
    ) -> Look {
        let held: Vec<_> = pictures
            .iter()
            .map(|p| crate::pictures::hold(device, queue, p, limit, true))
            .collect();
        if let Some(look) = before.filter(|look| {
            look.program.wgsl == wgsl
                && look.material.slots() == constants.len().max(1)
                && look.material.reads(&held)
        }) {
            look.material.set_constants(queue, constants);
            return look;
        }
        let known = self.material_programs.iter().find(|p| p.wgsl == wgsl);
        let program = match known {
            Some(program) => program.clone(),
            None => {
                let layouts = [
                    self.globals_layout.clone(),
                    self.rendered_object_layout.clone(),
                    self.shading_layout.clone(),
                ];
                let count = held.len();
                let program = crate::material::Program::of(device, wgsl, move |device, wgsl| {
                    rendered_pipeline(device, &layouts, count, wgsl)
                });
                self.material_programs.push(program.clone());
                program
            }
        };
        Look {
            pipeline: program.ready(),
            cut: None,
            program,
            material: crate::material::Material::of(
                device,
                &self.material_sampler,
                constants,
                held,
            ),
        }
    }

    /// Takes up the shaders and pictures that have come since the last frame.
    fn take_up_materials(&mut self, device: &wgpu::Device) {
        if !self.dressing {
            return;
        }
        // Asked before they are taken up: what comes in between is there at
        // the next frame.
        self.dressing = self.materials.iter().any(Dressed::waits);
        let mut changed = false;
        for dressed in &mut self.materials {
            changed |= dressed.take_up(device, &self.material_sampler);
        }
        let undressed = self.materials.iter().any(Dressed::undressed);
        changed |= std::mem::replace(&mut self.undressed, undressed) != undressed;
        if changed && !self.path_tracing() {
            self.begin_again();
        }
    }

    /// Whether a shader or a picture is still on its way, and the view shown
    /// with something simpler meanwhile: the caller draws again soon. See
    /// [`Viewport::build_aside`].
    pub fn dressing(&self) -> bool {
        let traced = self.path_tracing();
        (self.dressing && self.shading.lit() && !traced)
            || (traced && self.pathtracer.as_ref().is_some_and(|pt| pt.waiting()))
            || self.solid_textures.waiting()
    }

    /// What this frame shows: the mode asked for, or the solid one while a
    /// lit one has a material that cannot be drawn at all yet. A path traced
    /// picture needs none of those.
    fn mode(&self) -> ShadingMode {
        match self.shading {
            asked if self.undressed && asked.lit() && !self.path_tracing() => ShadingMode::Studio,
            asked => asked,
        }
    }

    /// Rewrites one material's numbers, leaving its code and textures alone.
    ///
    /// What a colour slider costs. The whole reason the compiler keeps
    /// constants out of the text: this is a buffer write, and the alternative
    /// is a shader and its pictures per keystroke.
    pub fn set_material_constants(
        &mut self,
        queue: &wgpu::Queue,
        index: usize,
        constants: &[[f32; 4]],
    ) {
        let Some(dressed) = self.materials.get(index) else {
            return;
        };
        dressed.own.material.set_constants(queue, constants);
        // Into the still view's signature, as a light is: a colour dragged on
        // a settled view must start its mean again, or the picture keeps the
        // old colour until something else moves.
        if let Some(slot) = self.lighting_hashes.materials.get_mut(index) {
            *slot = material_hash(index, &dressed.own.program.wgsl, constants, &[]);
        }
    }

    /// How many materials the viewport is holding.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// How many distinct shaders its materials have needed so far.
    ///
    /// For the test that says a hundred tinted plastics are one pipeline, which
    /// is the claim the whole arrangement rests on.
    pub fn material_pipeline_count(&self) -> usize {
        self.material_programs.len()
    }

    /// Turns the environment about up, and says how much light it gives.
    ///
    /// One call because they arrive together — they are two fields of the same
    /// datablock, and a caller that set one and forgot the other would have a
    /// slider that works and one beside it that does not.
    pub fn set_world_shape(&mut self, queue: &wgpu::Queue, radians: f32, strength: f32) {
        self.lighting_hashes.world_shape = Self::hash_lighting(&(radians, strength));
        self.world_rotation = radians;
        self.world_strength = strength.max(0.0);
        queue.write_buffer(
            &self.shading_globals_buf,
            0,
            bytemuck::bytes_of(&self.shading_globals()),
        );
    }

    /// The pictures in the lamps' beams, by the numbers
    /// [`crate::lights::Slide::picture`] has. `serial` is another number when
    /// any of them is another: they are read and put on the device only then.
    pub fn set_light_pictures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        serial: u64,
        pictures: &[crate::light_pictures::SlidePicture<'_>],
    ) {
        if std::mem::replace(&mut self.lighting_hashes.pictures, serial) == serial {
            return;
        }
        self.light_pictures = crate::light_pictures::LightPictures::new(device, queue, pictures);
        self.rebuild_shading_bind(device);
    }

    /// The number the lamps' pictures were last given: see
    /// [`Viewport::set_light_pictures`]. Nought is none at all.
    pub fn light_pictures_serial(&self) -> u64 {
        self.lighting_hashes.pictures
    }

    fn rebuild_shading_bind(&mut self, device: &wgpu::Device) {
        self.shading_bind = shading_bind_group(
            device,
            &self.shading_layout,
            &self.dfg_buf,
            self.lights.buffer(),
            &self.shading_globals_buf,
            &self.shadow_buf,
            self.shadows.array_view(),
            self.tiles.buffer(),
            &self.environment,
            &self.contact_depth,
            &self.behind.1,
            self.ao.resolved_view(),
            self.light_pictures.view(),
        );
    }

    /// How the picture is looked at: the view transform, the exposure and the
    /// white balance.
    ///
    /// Writes the uniform too, so the two cannot disagree — a field the
    /// caller could set without the buffer following would show as a slider
    /// that does nothing. A traced picture is not begun again for it.
    pub fn set_display(&mut self, queue: &wgpu::Queue, display: crate::display::Display) {
        self.display = display;
        queue.write_buffer(
            &self.screen_params,
            0,
            &crate::display::ScreenResolve::params_of(display),
        );
    }

    pub fn display(&self) -> crate::display::Display {
        self.display
    }

    pub fn prepare_preview(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bits: &wgpu::Buffer,
        generation: u64,
        preview: Option<PreviewSelection>,
    ) {
        let mode = match &preview {
            Some(p) => [
                1,
                match p.domain {
                    PickDomain::Vert => 0,
                    PickDomain::Edge => 1,
                    _ => 2,
                },
                u32::from(p.deselect),
                p.elements,
            ],
            None => [0; 4],
        };
        queue.write_buffer(
            &self.preview_buf,
            0,
            bytemuck::bytes_of(&PreviewParams { mode }),
        );

        // Rebuilt only when the reduction has reallocated its bitset. Rebuilding
        // every frame would put a bind group creation in the drag path, which is
        // the one path that has to stay quiet.
        if self.preview_generation != Some(generation) {
            self.preview_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("preview bind"),
                layout: &self.preview_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.preview_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: bits.as_entire_binding(),
                    },
                ],
            });
            self.preview_generation = Some(generation);
        }
    }

    /// Writes the uniforms the id pass reads.
    ///
    /// Separate from [`Viewport::prepare`] because the id pass is not drawn every
    /// frame — object mode has no element picking — and because the domain being
    /// selected in changes the radius and the depth offset.
    pub fn prepare_ids(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        draws: &[Draw],
        domain: PickDomain,
    ) {
        // The camera the depth was drawn with, not the bare one: the id pass
        // tests against that depth, and the smoothing mean draws each still
        // frame nudged by a fraction of a pixel. On a slanted face that moves
        // the depth past the id pass's tolerance, and an un-nudged id pass lost
        // whole faces — objects could only be clicked by their edges.
        let view_proj = self
            .depth_view_proj
            .unwrap_or_else(|| camera.view_projection(self.aspect()));
        queue.write_buffer(
            &self.id_globals_buf,
            0,
            bytemuck::bytes_of(&IdGlobals {
                view_proj: view_proj.to_cols_array_2d(),
                params: [
                    self.render_size.0 as f32,
                    self.render_size.1 as f32,
                    // The pick tolerance, in pixels. Scaled by the display
                    // scaling so that a tolerance chosen as "about a vertex dot
                    // and a half" stays that on a high-density screen instead of
                    // shrinking to a third of it.
                    domain.radius_px() * self.pick_scale,
                    domain.depth_offset(),
                ],
            }),
        );

        let count = draws.len() as u32;
        self.id_objects.ensure(
            device,
            &self.id_object_layout,
            ID_OBJECT_SIZE,
            count,
            "id objects",
        );
        self.id_objects.begin_write(draws.len());
        for (i, draw) in draws.iter().enumerate() {
            let m = camera.model_matrix_relative(&draw.transform);
            self.id_objects.write_slot(
                i,
                &IdObject {
                    model: m.to_cols_array_2d(),
                    // Plus one, so that an untouched pixel reads as a miss rather
                    // than as the first object in the scene.
                    ids: [draw.object_id + 1, 0, 0, 0],
                },
            );
        }
        self.id_objects.flush(queue, draws.len());
    }

    /// Records the id pass into `target`.
    ///
    /// Must run after [`Viewport::render`] in the same encoder: it tests against
    /// the depth buffer that pass produced, which is what makes occlusion in the
    /// id buffer exactly the occlusion on screen.
    pub fn render_ids(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draws: &[Draw],
        domain: PickDomain,
        xray: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ids"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Cleared to zero every frame: zero is "nothing here", and a
                    // stale id left behind would be clickable long after the
                    // element stopped being visible.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    // Loaded, never cleared. The depth this tests against is the
                    // one the visible frame was drawn with.
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        pass.set_viewport(
            0.0,
            0.0,
            self.render_size.0 as f32,
            self.render_size.1 as f32,
            0.0,
            1.0,
        );
        pass.set_pipeline(self.id_pipelines.get(domain, xray));
        pass.set_bind_group(0, &self.id_globals_bind, &[]);

        for (i, draw) in draws.iter().enumerate() {
            let mesh = draw.mesh;
            let count = match domain {
                PickDomain::Object | PickDomain::Face => mesh.counts.triangles * 3,
                PickDomain::Edge => mesh.counts.edges,
                PickDomain::Vert => mesh.counts.verts,
            };
            // Screen-size culling applies here too, and it has to: an object
            // skipped by the visible pass but present in the id buffer would be
            // clickable while invisible, and the user would select something
            // they cannot see.
            //
            // The *density* fade deliberately does not apply. It is a statement
            // about how readable an overlay is, not about what exists, and box
            // selection on a dense mesh is exactly when the id buffer matters
            // most. In practice the question rarely arises: the id pass runs on
            // the object being edited, which is protected from fading anyway.
            if count == 0 || !draw.detail.draw {
                continue;
            }
            pass.set_bind_group(1, &mesh.id_bind, &[]);
            pass.set_bind_group(
                2,
                &self.id_objects.bind,
                &[self.id_objects.offset(i as u32)],
            );
            match domain {
                // Non-indexed: the shader reads the index buffer as storage so
                // that `vertex_index` counts triangle corners and the face id is
                // a lookup. See the shader for why the obvious alternatives do
                // not work.
                PickDomain::Object | PickDomain::Face => pass.draw(0..count, 0..1),
                // Four vertices per element, one instance each: every edge or
                // vertex of a mesh in a single draw.
                PickDomain::Edge | PickDomain::Vert => pass.draw(0..4, 0..count),
            }
        }
    }

    /// Records the frame.
    /// Draws one throwaway frame that exercises every pipeline.
    ///
    /// Creating a pipeline object and *compiling* it are not the same thing.
    /// Measured on this machine: building the viewport takes 586 ms, and the
    /// first frame that uses the pipelines then costs 8.5 ms more than the
    /// steady state. That second number is the driver finishing work it deferred
    /// until a draw actually arrived.
    ///
    /// Left alone, that 8.5 ms does not land at startup. The solid pass and the
    /// grid are used on the first frame, but the overlay pipelines are not
    /// touched until the user presses Tab, and the id pass not until they hover
    /// — so the cost lands in the middle of an interaction, which is exactly the
    /// shape of hitch the plan's latency risk is about. A stall the first time
    /// you click is far worse than the same milliseconds spent before the window
    /// appears.
    ///
    /// So this runs every pipeline once, into a scratch target, against a
    /// scratch cube.
    ///
    /// The scratch target is the viewport's own allocated size rather than
    /// something tiny: a render pass requires its colour and depth attachments
    /// to have the same extent, and the depth buffer belongs to the viewport.
    /// Sizing the colour target down needs the depth resized too, which is more
    /// state to restore than a single extra frame of fill is worth.
    ///
    /// Cheap to call and safe to call twice. Callers should call it once, after
    /// construction, before the first real frame.
    pub fn warm_up(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let warm = self.size;

        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("viewport warm-up"),
            size: wgpu::Extent3d {
                width: warm.0,
                height: warm.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.color_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());

        let mesh = GpuMesh::upload(
            device,
            queue,
            &self.layouts,
            // With clusters, or the cluster pipelines are never exercised and
            // the warm-up quietly skips the very draws it exists to compile.
            &RenderMeshCpu::extract(&kreate_mesh::primitives::cube(2.0)).with_clusters(),
            Vec4::ONE,
        );

        // Every overlay on, and both cluster passes, so nothing is left for a
        // later frame to compile. Restored afterwards: warming up must not
        // change what the viewport draws.
        let saved = (
            self.show_grid,
            self.show_wireframe,
            self.show_elements,
            self.cluster_path,
            self.occlusion_culling,
        );
        self.show_grid = true;
        self.show_wireframe = true;
        self.show_elements = true;
        self.cluster_path = true;
        self.occlusion_culling = true;

        let camera = Camera::default();
        let mut draws = vec![Draw::new(&mesh, DAffine3::IDENTITY)];
        self.prepare(device, queue, &camera, &mut draws);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("warm-up"),
        });
        self.render_frame(device, queue, &mut encoder, &view, &draws);
        // The id pass too: it is the one the user provokes by moving the mouse,
        // and it has a pipeline per element domain and per x-ray setting. Reuse
        // one scratch texture across all 8 passes instead of holding 8 full-res
        // Rg32Uint targets live simultaneously during start-up.
        let ids = self.warm_id_target(device, warm);
        for domain in [
            PickDomain::Object,
            PickDomain::Face,
            PickDomain::Edge,
            PickDomain::Vert,
        ] {
            for xray in [false, true] {
                self.prepare_ids(device, queue, &camera, &draws, domain);
                self.render_ids(&mut encoder, &ids, &draws, domain, xray);
            }
        }
        queue.submit([encoder.finish()]);

        (
            self.show_grid,
            self.show_wireframe,
            self.show_elements,
            self.cluster_path,
            self.occlusion_culling,
        ) = saved;
        // Release the full-resolution Hi-Z pyramid allocated solely for the
        // warm-up pass when occlusion culling is disabled.
        if !self.occlusion_culling {
            self.hiz.resize(device, 1, 1);
        }
    }

    /// A scratch id target for the warm-up, matching the id pass format.
    fn warm_id_target(&self, device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("warm-up ids"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::picking::ID_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// The cluster cull, for tests that need to see what it decided.
    ///
    /// Exposed because the two-pass scheme is otherwise unfalsifiable from
    /// outside: its whole purpose is that the image comes out *unchanged*, so a
    /// pixel comparison cannot distinguish "both passes working" from "occlusion
    /// rejecting nothing at all". The instance counts can.
    pub fn cluster_cull(&self) -> &ClusterCull {
        &self.cull
    }

    /// The depth pyramid, as last built.
    pub fn depth_pyramid(&self) -> &HiZ {
        &self.hiz
    }

    /// Builds the depth pyramid from this viewport's depth buffer.
    ///
    /// Encoded *after* the render pass that wrote the depth and before whatever
    /// will read the pyramid. Separate from [`Self::render`] because it is a
    /// chain of compute passes and a render pass cannot be interrupted, and
    /// separate from [`Self::cull`] because the whole point of a two-pass scheme
    /// is that a cull happens on each side of this.
    pub fn build_depth_pyramid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        // Sized to the *render* target rather than the allocation: the depth
        // buffer is allocated at `size` but only `render_size` of it is drawn,
        // and a pyramid covering the undrawn remainder would summarise stale
        // depth from a larger frame.
        self.hiz
            .resize(device, self.render_size.0, self.render_size.1);
        let depth = self.depth.clone();
        self.hiz.build(device, queue, encoder, &depth);
    }

    /// Runs cluster culling, if the cluster path is on.
    ///
    /// A separate entry point because it is a *compute* pass and has to be
    /// encoded before the render pass begins — a render pass cannot be
    /// interrupted to dispatch. wgpu inserts the barrier between them, so the
    /// draw sees the instance counts this wrote.
    ///
    /// Does nothing when the cluster path is off, so a caller can always call it.
    pub fn cull(&self, encoder: &mut wgpu::CommandEncoder, draws: &[Draw]) {
        self.cull_pass(encoder, Pass::First, draws);
    }

    /// Runs one pass of the cluster cull.
    ///
    /// [`Pass::First`] is the whole cull when occlusion testing is off. With it
    /// on, the first pass tests against the pyramid as it stands from the
    /// previous frame and records what it drew, and the second re-tests only
    /// what the first rejected — against a pyramid rebuilt from the depth the
    /// first pass just wrote. See [`Pass`] for why that is sound and a single
    /// stale-pyramid test is not.
    pub fn cull_pass(&self, encoder: &mut wgpu::CommandEncoder, which: Pass, draws: &[Draw]) {
        if !self.cluster_path {
            return;
        }
        let binds: Vec<&wgpu::BindGroup> = draws
            .iter()
            .filter(|d| d.detail.draw)
            .map(|d| &d.mesh.cluster_bind)
            .collect();
        self.cull.dispatch(encoder, which, &binds);
    }

    /// Encodes a whole frame, including occlusion culling if it is on.
    ///
    /// The two-pass sequence, in order, and every step is load bearing:
    ///
    /// 1. cull against the pyramid as it stands, from the previous frame;
    /// 2. draw those survivors, clearing colour and depth;
    /// 3. rebuild the pyramid from the depth just written;
    /// 4. cull again, considering only what step 1 rejected;
    /// 5. draw those survivors and every overlay, loading the same depth;
    /// 6. rebuild the pyramid once more, so the next frame starts from complete
    ///    depth rather than from step 2 alone.
    ///
    /// Step 4 is what makes the scheme sound. A single pass against a pyramid
    /// built before the camera moved can reject a cluster that has since come
    /// into view, and the result is a hole in the model — which a user reads as
    /// corrupt geometry, not as a renderer bug. Step 4 re-tests exactly those
    /// clusters against depth from *this* frame, and because that depth contains
    /// strictly less than the full scene, its verdict can only be more
    /// permissive than the truth.
    ///
    /// Falls back to a single pass when occlusion culling is off, which is the
    /// path every existing caller takes.
    pub fn render_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draws: &[Draw],
    ) {
        if !self.cluster_path || !self.occlusion_culling {
            self.cull(encoder, draws);
            self.render(encoder, target, draws);
            return;
        }

        let smooth = self.smoothing();
        self.cull_pass(encoder, Pass::First, draws);
        {
            let surfaces = if smooth { self.aa.view() } else { target };
            let mut pass = self.begin_pass(encoder, surfaces, true);
            self.encode_solid(&mut pass, draws, Pass::First);
        }
        self.build_depth_pyramid(device, queue, encoder);

        self.cull_pass(encoder, Pass::Second, draws);
        if smooth {
            {
                let mut pass = self.begin_pass(encoder, self.aa.view(), false);
                self.encode_solid(&mut pass, draws, Pass::Second);
            }
            if self.occluding() {
                self.ao.apply(encoder, self.aa.view(), self.render_size);
            }
            self.aa.resolve(encoder, target, self.render_size);
        } else {
            let mut pass = self.begin_pass(encoder, target, false);
            self.encode_solid(&mut pass, draws, Pass::Second);
        }
        self.draw_outline(encoder, target, draws);
        self.draw_ghosts(encoder, target);
        {
            let mut pass = self.begin_pass(encoder, target, false);
            self.encode_overlays(&mut pass, draws);
        }
        // For the next frame first pass. Skipping it would leave the pyramid
        // missing everything the second pass drew, which is safe — the second
        // pass would simply have more to re-test — but wasteful, and this is
        // eleven small dispatches.
        self.build_depth_pyramid(device, queue, encoder);
    }

    /// Draws the opaque geometry, through whichever path is configured.
    ///
    /// Extracted so the two-pass occlusion scheme can call it twice with a
    /// pyramid build in between. `which` selects the cull results to draw and is
    /// ignored by the direct path, which has none.
    fn encode_solid(&self, pass: &mut wgpu::RenderPass<'_>, draws: &[Draw], which: Pass) {
        // Wireframe draws no surfaces, so nothing hides the edges behind.
        if self.mode() == ShadingMode::Wireframe {
            return;
        }
        if self.cluster_path {
            // A mesh uploaded without `RenderMeshCpu::with_clusters` has no
            // clusters to draw, and the loop below skips it on the count — so
            // the symptom is an object that silently does not appear. Said out
            // loud once, because "the cluster path renders nothing" is otherwise
            // a long afternoon.
            if !self
                .cluster_warning
                .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                let missing = draws
                    .iter()
                    .filter(|d| d.detail.draw && d.mesh.counts.triangles > 0)
                    .filter(|d| d.mesh.cluster_count == 0)
                    .count();
                if missing > 0 {
                    tracing::warn!(
                        missing,
                        "the cluster path is on but these meshes were uploaded \
                         without clusters, so they will not be drawn; use \
                         RenderMeshCpu::with_clusters"
                    );
                }
            }
            pass.set_pipeline(&self.cluster_solid);
            pass.set_bind_group(0, &self.cluster_globals_bind, &[]);
            pass.set_bind_group(3, &self.solid_textures.bind, &[]);
            // Indexed by position among the *surviving* draws, because that is
            // what `prepare` handed the cull. Enumerating all draws here would
            // shift every argument offset by however many were culled.
            for (slot, draw) in self
                .cull
                .slots(which)
                .iter()
                .zip(draws.iter().filter(|d| d.detail.draw))
            {
                // Skipped here rather than left out of the zip, which has to
                // pair slots with draws exactly as the cull counted them.
                if slot.cluster_count == 0 || draw.wire_only {
                    continue;
                }
                pass.set_bind_group(1, &self.cluster_instance_bind, &[slot.instance_offset]);
                pass.set_bind_group(2, draw.mesh.cluster_draw_bind.as_ref(), &[]);
                // The whole mesh in one draw whose instance count the GPU chose.
                // No index buffer: the vertex shader reads the cluster index
                // stream from storage, which is what lets one draw cover
                // clusters that are not contiguous in the original mesh.
                pass.draw_indirect(self.cull.args_buffer(), slot.args_offset as u64);
            }
        } else {
            self.encode_solid_directly(pass, draws, &self.globals_bind, &self.kept.solid);
        }
    }

    /// The solid pass's surfaces, seen by the camera in `globals`.
    fn encode_solid_directly(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        draws: &[Draw],
        globals: &wgpu::BindGroup,
        kept: &std::cell::RefCell<Kept>,
    ) {
        let pipeline = if self.xray {
            &self.solid_xray
        } else {
            &self.solid
        };
        let record = recording(|to, which| {
            to.set_pipeline(pipeline);
            to.set_bind_group(0, globals, &[]);
            to.set_bind_group(3, &self.solid_textures.bind, &[]);
            for &i in which {
                let mesh = draws[i as usize].mesh;
                to.set_bind_group(1, &self.objects.bind, &[self.objects.offset(i)]);
                let a = &mesh.arrays;
                to.set_vertices(&[&a.positions, &a.normals, &a.uvs, &a.colors]);
                // One call per run of faces on a material slot, the slot
                // carried as the instance index so the shader colours the
                // run in its material's colour.
                if mesh.submeshes.is_empty() {
                    to.draw_corners(a, 0..mesh.counts.triangles * 3, 0..1);
                }
                for run in &mesh.submeshes {
                    let slot = run.slot.min(SOLID_SLOTS as u32 - 1);
                    to.draw_corners(a, run.start..run.start + run.count, slot..slot + 1);
                }
            }
        });
        let list: Vec<Candidate> = (0u32..)
            .zip(draws)
            .filter(|(_, draw)| draw.may_surface())
            .map(|(at, draw)| draw.candidate(at, draw.mesh.mark()))
            .collect();
        kept.borrow_mut().play(
            &self.device,
            pass,
            Formats {
                label: "surfaces",
                colors: &[Some(self.color_format)],
            },
            Mark::default()
                .and(number_of(pipeline))
                .and(number_of(globals))
                .and(number_of(&self.solid_textures.bind))
                .and(number_of(&self.objects.bind)),
            draws.len(),
            &list,
            &record,
        );
    }

    /// The images the studio and flat modes show, one layer each in order:
    /// a slot names its image by that position in [`Draw::layers`].
    pub fn set_solid_images(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        images: &[Arc<crate::pictures::Picture>],
    ) {
        self.solid_textures
            .set(device, queue, images, self.build_aside);
    }

    /// Begins the viewport render pass.
    ///
    /// `clear` distinguishes the first pass of a frame from a later one: the
    /// two-pass occlusion scheme draws into the same colour and depth twice, and
    /// the second must load what the first wrote rather than clear it.
    fn begin_pass<'a>(
        &'a self,
        encoder: &'a mut wgpu::CommandEncoder,
        target: &'a wgpu::TextureView,
        clear: bool,
    ) -> wgpu::RenderPass<'a> {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewport"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if clear {
                        wgpu::LoadOp::Clear(self.background)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: if clear {
                        // Reversed-Z clears to 0, not 1: nothing has been drawn.
                        wgpu::LoadOp::Clear(DEPTH_CLEAR as f32)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // Draw only into the region the caller will sample. Without this the
        // image is stretched by however much the allocation was rounded up.
        pass.set_viewport(
            0.0,
            0.0,
            self.render_size.0 as f32,
            self.render_size.1 as f32,
            0.0,
            1.0,
        );
        pass
    }

    /// Which of `draw`'s edges the wireframe pass draws: all of them when
    /// the wireframe shows; else, on a mesh being edited with its elements
    /// shown, the selected ones.
    fn edge_show(&self, draw: &Draw) -> EdgeShow {
        let (all_wires, wire_only) = wires_shown(self.mode(), self.show_wireframe);
        if all_wires || (wire_only && draw.wire_only) {
            let whole = draw.wire_only || draw.editing || self.mode() == ShadingMode::Wireframe;
            if draw.shape_only && !whole {
                EdgeShow::Shape
            } else {
                EdgeShow::All
            }
        } else if self.mode() == ShadingMode::Material && self.show_feature_edges {
            // The material preview draws a part as a CAD program does, its
            // shape's edges in dark ink — and, editing, the selection.
            EdgeShow::Features
        } else if self.show_elements && draw.editing {
            EdgeShow::Selected
        } else {
            EdgeShow::None
        }
    }

    /// How `draw`'s edges thin out where they are too dense to be read as
    /// lines (see [`EdgeObject::fade`]).
    fn edge_fade(&self, draw: &Draw, show: EdgeShow) -> [f32; 4] {
        let whole = match show {
            EdgeShow::All => wire_alpha(self.mode(), draw.wire_only, draw.detail),
            _ => 1.0,
        };
        if self.mode() != ShadingMode::Wireframe && self.wire_fades(draw) {
            let long = self.lod_budget.edge_full_widths;
            [whole, draw.detail.line_alpha, long, 0.0]
        } else {
            [whole, 1.0, 0.0, 0.0]
        }
    }

    /// Whether the lines over `draw` may thin out: where a surface is under
    /// them to be seen, and nobody is editing them; and on what is selected,
    /// only while the outline says that it is.
    fn wire_fades(&self, draw: &Draw) -> bool {
        !draw.wire_only && !draw.editing && (!draw.selected || self.show_outline)
    }

    /// Draws every overlay: selected faces, the wireframe, vertex points, grid.
    ///
    /// Split out of [`Self::render`] so the two-pass scheme can draw them once,
    /// after both halves of the solid geometry. Drawing them after the first
    /// half would put them under the second half.
    fn encode_overlays(&self, pass: &mut wgpu::RenderPass<'_>, draws: &[Draw]) {
        // Every overlay pipeline has the preview group in its layout, so one is
        // always bound — pointing at a zeroed bitset with the preview switched
        // off when no drag is in progress. Built once in `new` rather than
        // branched on here, because a second pass list for the no-preview case
        // is a copy that drifts.
        let preview = &self.preview_bind;

        // The rendered view is the picture as it will be rendered: no floor
        // grid, and no lamps or cameras drawn as lines (below).
        let rendered = self.mode() == ShadingMode::Rendered;
        if rendered || !self.references.any() {
            self.draw_floor(pass);
        }

        // Only the meshes being edited show their elements. Every other
        // object is scenery in edit mode — it cannot be picked into, and its
        // vertices drawn as handles were handles that did nothing. A caller
        // that marks no draw as edited gets them on every draw, as before
        // there was a mark to read.
        let any_editing = draws.iter().any(|d| d.editing);
        let shows_elements = |draw: &Draw| !any_editing || draw.editing;

        // Selected faces first among the overlays, at the layer nearest the
        // surface, so a selected face's own edges and vertices still read on top
        // of its fill.
        if self.show_elements {
            pass.set_pipeline(&self.faces);
            pass.set_bind_group(0, &self.element_globals_bind, &[]);
            for (i, draw) in draws.iter().enumerate() {
                let mesh = draw.mesh;
                if mesh.counts.triangles == 0 || !draw.detail.draw || !shows_elements(draw) {
                    continue;
                }
                pass.set_bind_group(1, &mesh.id_bind, &[]);
                pass.set_bind_group(
                    2,
                    &self.element_objects.bind,
                    &[self.element_objects.offset(i as u32)],
                );
                pass.set_bind_group(3, preview, &[]);
                // Non-indexed, so the shader can name the face a triangle came
                // from — see the shader.
                pass.draw(0..mesh.counts.triangles * 3, 0..1);
            }
        }

        // Wireframe over the solid pass, before the grid, so geometry occludes
        // the grid but its own edges sit on top of it.
        let with_edges: Vec<Candidate> = (0u32..)
            .zip(draws)
            .filter(|(_, draw)| {
                let show = self.edge_show(draw);
                // A fully faded wireframe is skipped rather than drawn
                // transparent: at that density the draw is millions of
                // instances, and the point of the fade is not to pay for them.
                // Edges selected by themselves do not fade.
                let faded = show == EdgeShow::All
                    && wire_alpha(self.mode(), draw.wire_only, draw.detail) <= 0.0;
                show != EdgeShow::None
                    && draw.mesh.counts.edges > 0
                    && (draw.out_of_view || draw.detail.draw && !faded)
            })
            .map(|(at, draw)| {
                let mark = Mark::default()
                    .and(draw.mesh.made)
                    .and(u64::from(draw.mesh.counts.edges));
                draw.candidate(at, mark)
            })
            .collect();
        if with_edges.iter().any(|c| c.needed) {
            let record = recording(|to, which| {
                to.set_pipeline(&self.edges);
                to.set_bind_group(0, &self.edge_globals_bind, &[]);
                to.set_bind_group(3, preview, &[]);
                for &i in which {
                    let mesh = draws[i as usize].mesh;
                    to.set_bind_group(1, &mesh.edge_bind, &[]);
                    to.set_bind_group(2, &self.edge_objects.bind, &[self.edge_objects.offset(i)]);
                    // Four vertices per edge, one instance per edge: the whole
                    // wireframe of a mesh in a single draw.
                    to.draw(0..4, 0..mesh.counts.edges);
                }
            });
            self.kept.edges.borrow_mut().play(
                &self.device,
                pass,
                Formats {
                    label: "edges",
                    colors: &[Some(self.color_format)],
                },
                Mark::default()
                    .and(number_of(&self.edges))
                    .and(number_of(&self.edge_globals_bind))
                    .and(number_of(&self.edge_objects.bind))
                    .and(number_of(preview)),
                draws.len(),
                &with_edges,
                &record,
            );
        }

        // Vertex points last of the element overlays and at the nearest layer: a
        // vertex sits on top of both the edges and the faces meeting at it, or
        // the handle disappears exactly where the user needs to grab it.
        if self.show_elements {
            pass.set_pipeline(&self.points);
            pass.set_bind_group(0, &self.element_globals_bind, &[]);
            for (i, draw) in draws.iter().enumerate() {
                let mesh = draw.mesh;
                if mesh.counts.verts == 0
                    || !draw.detail.draw
                    || draw.detail.point_alpha <= 0.0
                    || !shows_elements(draw)
                {
                    continue;
                }
                pass.set_bind_group(1, &mesh.id_bind, &[]);
                pass.set_bind_group(
                    2,
                    &self.element_objects.bind,
                    &[self.element_objects.offset(i as u32)],
                );
                pass.set_bind_group(3, preview, &[]);
                pass.draw(0..4, 0..mesh.counts.verts);
            }
        }

        // The markers last, over the grid, and against the depth the solid
        // pass wrote: a lamp behind a wall is behind the wall.
        if !rendered && (self.marker_lines.count > 0 || self.marker_points.count > 0) {
            pass.set_bind_group(0, &self.marker_globals_bind, &[]);
            pass.set_bind_group(1, &self.marker_lines.bind, &[]);
            pass.set_bind_group(2, &self.marker_points.bind, &[]);
            if self.marker_lines.count > 0 {
                pass.set_pipeline(&self.marker_line_pipeline);
                pass.draw(0..4, 0..self.marker_lines.count);
            }
            if self.marker_points.count > 0 {
                pass.set_pipeline(&self.marker_point_pipeline);
                pass.draw(0..4, 0..self.marker_points.count);
            }
        }
    }

    /// Hands over this frame's markers: the lines and rings that stand for
    /// objects with no surface. See [`crate::markers`].
    ///
    /// `eye` is the camera's, so positions can be rebased before they are
    /// narrowed to `f32`: the same subtraction every world-space thing in this
    /// crate makes, and the one that keeps a glyph on its object far from the
    /// origin.
    pub fn set_markers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        eye: glam::DVec3,
        lines: &[crate::markers::OverlayLine],
        points: &[crate::markers::OverlayPoint],
    ) {
        let packed_lines: Vec<crate::markers::GpuLine> = lines
            .iter()
            .map(|l| crate::markers::GpuLine::pack(l, eye))
            .collect();
        let packed_points: Vec<crate::markers::GpuPoint> = points
            .iter()
            .map(|p| crate::markers::GpuPoint::pack(p, eye))
            .collect();
        self.marker_lines.upload(
            device,
            queue,
            &self.marker_storage_layout,
            bytemuck::cast_slice(&packed_lines),
            packed_lines.len() as u32,
        );
        self.marker_points.upload(
            device,
            queue,
            &self.marker_storage_layout,
            bytemuck::cast_slice(&packed_points),
            packed_points.len() as u32,
        );
    }

    /// Makes the path tracer ready for this frame's turn.
    fn prepare_tracer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        aspect: f64,
    ) {
        let Some(pt) = self.pathtracer.as_mut() else {
            return;
        };
        pt.white = (-self.display.exposure).exp2();
        // What has been still so far may move yet.
        pt.noise_threshold = if self.path_trace_hold {
            0.0
        } else {
            self.path_trace_noise_threshold
        };
        pt.transparent_background = self.transparent_background;
        pt.tile = self.path_trace_tile;
        pt.max_bounces = self.path_trace_bounces;
        pt.clean = self.path_trace_clean;
        pt.carry = self.path_trace_carry;
        let aspect = match self.path_trace_tile {
            Some([_, _, fw, fh]) if fw > 0 && fh > 0 => fw as f64 / fh as f64,
            _ => aspect,
        };
        pt.prepare(
            device,
            queue,
            crate::pathtrace::Look {
                projection: camera.projection_matrix(aspect),
                view: camera.view_rotation(),
                eye: camera.eye(),
                light_count: self.lights.count(),
                suns: self.lights.suns(),
                lens: self.path_trace_lens,
            },
            self.render_size,
            crate::pathtrace::Turn {
                sample: self.pt_batch_start,
                batch: self.pt_batch_count,
                rows: self.pt_rows,
            },
        );
    }

    pub fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draws: &[Draw],
    ) {
        if let Some(pt) = self.pathtracer.as_ref().filter(|_| self.traces_behind) {
            pt.gather(encoder, &self.shading_bind);
        }
        if let Some(job) = &self.ground_job {
            self.encode_shadow(encoder, job, draws);
        }
        if self.mode().lit() {
            self.render_lit(encoder, target, draws);
            return;
        }
        if self.smoothing() && self.accum_applies && self.frame_sample.is_none() {
            // A still view whose mean is full: the mean, and nothing redrawn.
            self.accum.present(encoder, target, self.render_size);
        } else if self.smoothing() {
            // The surfaces into their own image, smoothed onto the target, and
            // the overlays over that — testing the depth the surfaces wrote.
            {
                let mut pass = self.begin_pass(encoder, self.aa.view(), true);
                self.encode_solid(&mut pass, draws, Pass::First);
            }
            if self.occluding() {
                self.ao.apply(encoder, self.aa.view(), self.render_size);
            }
            match self.frame_sample.filter(|_| self.accum_applies) {
                // Into the mean, and the mean onto the target.
                Some(n) => {
                    self.aa
                        .resolve(encoder, self.accum.frame(), self.render_size);
                    if self.temporal_now {
                        self.accum.temporal(encoder, self.render_size);
                    } else {
                        self.accum.add(encoder, self.render_size, n);
                    }
                    self.accum.present(encoder, target, self.render_size);
                }
                None => self.aa.resolve(encoder, target, self.render_size),
            }
        } else {
            let mut pass = self.begin_pass(encoder, target, true);
            // Opaque geometry first, so the grid can be depth-tested against it.
            self.encode_solid(&mut pass, draws, Pass::First);
        }
        self.encode_overlay_depth(encoder, draws);
        // Smoke over the surfaces, ended by their depth; not into the mean,
        // so a still view's smoke is as sharp as its frame.
        self.volumes.draw(encoder, target, false);
        self.draw_outline(encoder, target, draws);
        self.draw_ghosts(encoder, target);
        let mut pass = self.begin_pass(encoder, target, false);
        self.encode_overlays(&mut pass, draws);
    }

    /// Takes the ghosts to be seen from now on: what is moving as it is at
    /// other frames. See [`crate::ghosts`].
    pub fn set_ghosts(
        &mut self,
        device: &wgpu::Device,
        ghosts: Option<&std::sync::Arc<Vec<crate::ghosts::Ghost>>>,
    ) {
        self.ghosts.set(device, ghosts);
    }

    /// Takes the pictures to be seen from now on, the farthest first: what
    /// is worked from. See [`crate::references`].
    pub fn set_references(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        references: Vec<crate::references::Reference>,
    ) {
        self.references.set(device, queue, references);
    }

    /// The shadow on the floor and, over it, the floor's lines.
    ///
    /// Under every other overlay: it is a floor, and where it lies in front of
    /// a model — anything below zero, seen from above — drawing it after the
    /// wireframe painted its lines across the model's edges, and writing its
    /// depth there hid the edges and markers drawn later along every grid
    /// line: edges broken into dots. Hidden by the surfaces, never hiding an
    /// overlay.
    fn draw_floor(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.ground.is_some() {
            pass.set_pipeline(&self.ground_pipeline);
            pass.set_bind_group(0, &self.ground_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        if self.show_grid && self.mode() != ShadingMode::Rendered {
            pass.set_pipeline(&self.grid);
            pass.set_bind_group(0, &self.grid_bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// What is worked from and the ghosts, over the surfaces and under the
    /// overlays. The rendered view is the picture as it will be, and has none.
    fn draw_ghosts(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        if self.mode() == ShadingMode::Rendered {
            return;
        }
        if self.references.any() {
            // The floor goes between them: its lines are behind a picture that
            // stands on it, and in front of what is under it.
            let pictures = |encoder: &mut wgpu::CommandEncoder, after: bool| {
                let (depth, size) = (&self.depth, self.render_size);
                self.references
                    .draw(&self.device, encoder, target, depth, size, after);
            };
            pictures(encoder, false);
            self.draw_floor(&mut self.begin_pass(encoder, target, false));
            pictures(encoder, true);
        }
        self.ghosts
            .draw(&self.device, encoder, target, &self.depth, self.render_size);
    }

    /// The selection outline, over the surfaces and under the overlays.
    fn draw_outline(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draws: &[Draw],
    ) {
        if !self.show_outline || !draws.iter().any(|d| d.selected) {
            return;
        }
        self.outline.draw(
            encoder,
            target,
            &self.depth,
            self.render_size,
            &self.still_globals_bind,
            &self.objects.bind,
            draws
                .iter()
                .enumerate()
                .filter(|(_, d)| d.selected && d.detail.draw && d.mesh.counts.triangles > 0)
                .map(|(i, d)| {
                    (
                        self.objects.offset(i as u32),
                        &d.mesh.arrays,
                        d.mesh.counts.triangles,
                    )
                }),
        );
    }

    /// Bloom is the rendered view's: a lens's flare is part of the picture,
    /// not of a preview made to tell parts apart.
    fn blooming(&self) -> bool {
        self.show_bloom && self.mode() == ShadingMode::Rendered
    }

    /// The lens the finishing pass blurs by, if any: a picture the path
    /// tracer makes went through it already, ray by ray.
    fn blurs_by(&self) -> Option<crate::pathtrace::Lens> {
        self.path_trace_lens.filter(|_| !self.path_tracing())
    }

    /// Starts the mean again: something the signature cannot see changed —
    /// a mesh rewritten in place, a light, a material — or the next picture
    /// of a scene that moves begins ([`Viewport::path_trace_hold`]).
    pub fn restart_accumulation(&mut self) {
        self.start_over();
        if let Some(pt) = self.pathtracer.as_mut() {
            pt.forget_history();
        }
    }

    fn start_over(&mut self) {
        self.accum_samples = 0;
        self.pt_row = 0;
        self.pt_behind = None;
    }

    /// The mean starts again, what it is of having changed — unless it is of
    /// something that moves while the shutter is open, and goes on.
    fn begin_again(&mut self) {
        if !self.path_trace_hold {
            self.start_over();
        }
    }

    /// How long the device takes over a sample of the whole picture, in
    /// seconds: not known before it has traced one, nor where it keeps no
    /// time.
    pub fn path_trace_sample_time(&self) -> Option<f64> {
        let (width, height) = self.render_size;
        let each = self.pathtracer.as_ref()?.sample_time()?;
        Some(each * f64::from(width) * f64::from(height))
    }

    /// The same, or how long it may be thought to be until then.
    fn thought_sample_time(&self) -> Option<f64> {
        let (width, height) = self.render_size;
        let each = self.pathtracer.as_ref()?.thought_time()?;
        Some(each * f64::from(width) * f64::from(height))
    }

    /// Whether the device may be thought to trace this view as fast as it can
    /// move. Of a scene or a shader it has not met it is not: a whole sample of
    /// one could keep an integrated card for seconds, and Windows takes a card
    /// away from who holds it for two.
    fn traces_quickly(&self) -> bool {
        self.thought_sample_time()
            .is_some_and(|t| t <= self.path_trace_patience)
    }

    /// The samples the next frame is to trace, and the rows of them.
    fn path_trace_turn(&self) -> (u32, u32) {
        let Some(seconds) = self.path_trace_seconds else {
            return (self.path_trace_batch, self.path_trace_rows);
        };
        let Some(whole) = self.thought_sample_time() else {
            let pixels = if self.keeps_time { UNTRIED } else { UNTIMED };
            let (width, height) = self.render_size;
            return in_frame(pixels / (f64::from(width) * f64::from(height)), height);
        };
        // Another view takes its own time, the sky the least of all and the
        // room beside it many times that: the first of one is kept short.
        let seconds = if self.accum_samples == 0 {
            seconds.min(NEW_VIEW)
        } else {
            seconds
        };
        in_frame(seconds / whole.max(1e-9), self.render_size.1)
    }

    /// Whether a still view still has frames to add, so the caller should
    /// draw again.
    pub fn accumulating(&self) -> bool {
        self.accum_applies && (self.accum_samples < self.sample_limit() || self.awaits_tracer())
    }

    /// Whether the rasterised picture stands in for a traced one, which takes
    /// its place once the view is still.
    pub fn awaits_tracer(&self) -> bool {
        self.wants_path_trace_scene()
            && self.shading == ShadingMode::Rendered
            && !self.traced_only
            && !self.path_tracing()
            && self.pathtracer.as_ref().is_some_and(|pt| pt.ready())
    }

    /// Whether a still view, all its samples traced, waits for them to be
    /// denoised, so the caller should draw again.
    pub fn cleaning(&self) -> bool {
        self.accum_applies
            && self.path_tracing()
            && self
                .pathtracer
                .as_ref()
                .is_some_and(|pt| pt.cleaning(self.accum_samples))
    }

    /// How many frames a still view takes: the raster mean's sixteen, or the
    /// path tracer's hundreds.
    fn sample_limit(&self) -> u32 {
        if self.path_tracing() {
            // A render asks for its own count, and gets it: held to the
            // view's five hundred and twelve, a render asked for a thousand
            // stopped at half and said nothing.
            return self
                .sample_cap
                .map_or(crate::pathtrace::SAMPLES, |cap| cap.clamp(1, 65_536));
        }
        let limit = crate::accum::SAMPLES;
        self.sample_cap.map_or(limit, |cap| cap.clamp(1, limit))
    }

    /// Whether the view is traced as it moves, and not only once it is still.
    fn traces_moving(&self) -> bool {
        self.path_trace && !self.too_slow
    }

    /// Whether this frame is path traced: asked for, in the rendered view,
    /// with a scene handed over.
    pub fn path_tracing(&self) -> bool {
        (self.traces_moving() || self.auto_trace)
            && self.shading == ShadingMode::Rendered
            && self.pathtracer.as_ref().is_some_and(|pt| pt.ready())
    }

    /// The path tracer's shader is for what the scene has, and a floor or
    /// smoke is part of that; one built aside is taken up as soon as it is
    /// there. Where that changes who draws the picture, it starts again.
    fn settle_tracer(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, take_up: bool) {
        let drew = self.path_tracing();
        let Some(pt) = self.pathtracer.as_mut() else {
            return;
        };
        // A floor under a backdrop, as the rasterised view has one.
        pt.ground = self.backdrop.is_some() && self.show_ground_shadow;
        let every = crate::lights::EVERY_CLASS;
        let lamps = &self.packed_lights;
        pt.links = (lamps.iter()).any(|l| l.links[0] != every || l.links[1] != every);
        pt.pictures = lamps.iter().any(|l| l.links[2] != 0);
        pt.fog = self.fog.is_some();
        pt.channels = match self.path_trace_mix {
            true => {
                let lamps = lamps.iter().map(|l| l.links[3] + 1).max().unwrap_or(0);
                (crate::pathtrace::MIXER_OTHERS + lamps).min(crate::pathtrace::MIXER_CHANNELS)
            }
            false => 0,
        };
        pt.settle(device, queue);
        let afresh = take_up && pt.poll(device, queue);
        if self.path_tracing() != drew || (afresh && drew) {
            self.begin_again();
        } else if afresh {
            self.pt_behind = None;
        }
    }

    /// Whether the scene handed over can be traced now: its shader is there,
    /// or never will be ([`Viewport::path_trace_failure`]), and so are its
    /// pictures. Until then the caller asks again. For a render, which has
    /// nothing to show before.
    pub fn path_trace_prepared(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        self.settle_tracer(device, queue, true);
        let waiting = self.pathtracer.as_ref().is_some_and(|pt| pt.waiting());
        !waiting && !self.path_trace_building()
    }

    /// Which of the path tracer's shaders is in use, by a number that is
    /// another for every other one: how fast one is says nothing of the next.
    pub fn path_trace_shader(&self) -> u32 {
        self.pathtracer.as_ref().map_or(0, |pt| pt.shader())
    }

    /// How many samples the frame last prepared traces: several, or the share
    /// of one that its rows are ([`Viewport::path_trace_rows`]).
    pub fn path_trace_share(&self) -> f32 {
        let (from, to) = self.pt_rows;
        let rows = to.saturating_sub(from) as f32 / self.render_size.1.max(1) as f32;
        self.pt_batch_count as f32 * rows
    }

    /// Whether the path tracer's shader for this scene is being built on a
    /// thread of its own, the view showing the rasterised picture meanwhile.
    pub fn path_trace_building(&self) -> bool {
        self.pathtracer.as_ref().is_some_and(|pt| pt.building())
    }

    /// Whether the path tracer is at work on this view's picture while the
    /// rasterised one is on show: its shader is being built, or a device too
    /// slow to trace the first sample in one go has traced part of it.
    pub fn path_trace_preparing(&self) -> bool {
        self.path_trace_building() || self.pt_behind.is_some()
    }

    /// Whether the next of the materials there are to try on will be traced
    /// as soon as it is there: see [`crate::pathtrace::PtTrials`].
    pub fn path_trace_ready_for_trials(&self) -> bool {
        self.pathtracer
            .as_ref()
            .is_some_and(|pt| pt.ready_for_trials())
    }

    /// Why this scene cannot be path traced, when its shader could not be
    /// built.
    pub fn path_trace_failure(&self) -> Option<String> {
        self.pathtracer.as_ref()?.failure()
    }

    /// Whether the rendered view wants the path tracer's scene: always
    /// tracing, or tracing whenever the view comes to rest.
    pub fn wants_path_trace_scene(&self) -> bool {
        self.path_trace || self.path_trace_when_still
    }

    /// Hands the path tracer its scene: the meshes, placed, the flat
    /// surfaces they are made of and the compiled materials those name.
    /// Starts its sum again.
    #[allow(clippy::too_many_arguments)]
    pub fn set_path_trace_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &[crate::pathtrace::PtMesh<'_>],
        surfaces: &[crate::pathtrace::PtSurface],
        images: &[Arc<crate::pictures::Picture>],
        materials: &crate::pathtrace::PtMaterials<'_>,
    ) {
        if !self.path_trace_allowed {
            return;
        }
        let pt = self.pathtracer.get_or_insert_with(|| {
            let mut pt = crate::pathtrace::PathTracer::new(device, &self.shading_layout);
            if let Some(map) = &self.pt_env_map {
                pt.set_environment(device, Some(map));
            }
            pt
        });
        pt.build_aside = self.build_aside;
        // Those the materials here read are no larger, where that is less:
        // of one picture there is to be one on the device.
        let limit =
            crate::pictures::limit_for(images.iter(), self.max_texture_size, self.texture_budget);
        pt.picture_limit = limit.min(self.picture_limit);
        pt.set_scene(device, queue, meshes, surfaces, images, materials);
        self.begin_again();
    }

    /// Updates path-tracer surface parameters and scalar material constants in
    /// place when geometry, transforms, shader code, and textures have not changed.
    #[must_use]
    pub fn update_path_trace_surfaces(
        &mut self,
        queue: &wgpu::Queue,
        surfaces: &[crate::pathtrace::PtSurface],
        values: &[[f32; 4]],
    ) -> bool {
        if !self.path_trace_allowed {
            return true;
        }
        if self
            .pathtracer
            .as_mut()
            .is_some_and(|pt| pt.update_surfaces(queue, surfaces, values))
        {
            self.begin_again();
            true
        } else {
            false
        }
    }

    /// Releases the path tracer's uploaded scene (BVH, geometry, textures),
    /// per-pixel accumulation buffers, and denoiser targets when leaving path
    /// tracing.
    pub fn clear_path_trace(&mut self, device: &wgpu::Device) {
        if let Some(pt) = self.pathtracer.as_mut() {
            pt.clear_scene(device);
        }
        self.denoise.resize(device, 1, 1);
        self.auto_trace = false;
    }

    /// Samples the path tracer has summed, for the header.
    pub fn path_trace_samples(&self) -> u32 {
        if self.path_tracing() {
            self.accum_samples
        } else {
            0
        }
    }

    /// Decides this frame's place in the mean and returns the projection to
    /// draw it with — nudged by a fraction of a pixel after the first.
    fn next_sample(
        &mut self,
        view_proj: glam::Mat4,
        eye: glam::DVec3,
        draws: &[Draw],
    ) -> glam::Mat4 {
        use std::hash::{Hash, Hasher};
        self.accum_applies = self.accumulate
            && (self.smoothing() || self.mode().lit())
            && !(self.cluster_path && self.occlusion_culling);
        if !self.accum_applies {
            self.start_over();
            self.frame_sample = None;
            return view_proj;
        }
        // What the picture is of: the view, the size, how it is shaded, and
        // each draw's mesh, place and look.
        let mut h = Mark::default();
        for v in view_proj.to_cols_array() {
            v.to_bits().hash(&mut h);
        }
        // And where the eye is. The projection is eye-relative, so a pan or a
        // dolly — the eye moving, the view turning not at all — leaves it
        // exactly as it was; without this, frames from every position along
        // the drag were averaged into one picture, smeared.
        for v in eye.to_array() {
            v.to_bits().hash(&mut h);
        }
        self.render_size.hash(&mut h);
        (
            self.mode() as u8,
            self.ambient_occlusion,
            self.xray,
            self.face_orientation,
            self.show_bloom,
            self.show_reflections,
            self.path_trace,
        )
            .hash(&mut h);
        self.path_trace_lens
            .map(|l| (l.radius.to_bits(), l.focus.to_bits()))
            .hash(&mut h);
        // Hash the current lighting inputs without resetting them, so setters
        // called once before a frame loop match subsequent frames.
        self.lighting_hashes.hash(&mut h);
        for d in draws {
            d.mesh.stamp.get().hash(&mut h);
            for v in d.transform.to_cols_array() {
                v.to_bits().hash(&mut h);
            }
            (
                d.material,
                d.light_class,
                d.weights,
                d.sculpt_overlay,
                d.detail.draw,
                d.wire_only,
            )
                .hash(&mut h);
        }
        let signature = h.finish();
        // The rasterised frames have their glow in them, which goes by how
        // the picture is looked at. A traced one is kept as light, and can be
        // looked at another way without beginning again.
        let looked_at = Self::hash_lighting(&self.display);
        let otherwise = std::mem::replace(&mut self.accum_looked_at, looked_at) != looked_at
            && !self.path_tracing();
        if signature != self.accum_signature || otherwise {
            self.accum_signature = signature;
            self.begin_again();
            self.still_frames = 0;
            self.auto_trace = false;
        } else {
            self.still_frames = self.still_frames.saturating_add(1);
        }
        self.traces_behind = false;
        let by_time = self.path_trace_seconds.is_some() && !self.traced_only;
        if self.accum_samples == 0 && self.pt_row == 0 {
            // A picture's first sample is traced in one go, or half of it
            // would be another picture: by a device that is quick about it.
            self.too_slow = by_time && !self.traces_quickly();
            self.auto_trace &= !self.too_slow;
        }
        // At rest long enough, and the rendered view asked to trace when it
        // is: the mean starts again, from the path tracer. Any change goes
        // back to the raster frames above, which keep up with a drag.
        if self.awaits_tracer() && self.still_frames >= STILL_FRAMES {
            if !by_time || self.traces_quickly() {
                self.too_slow = false;
                self.auto_trace = true;
                self.restart_accumulation();
            } else if self.pt_behind == Some(self.render_size.1) {
                // The first sample is whole, and is the picture from here on.
                self.start_over();
                self.auto_trace = true;
                self.accum_samples = 1;
            } else if self.accum_samples >= self.sample_limit() {
                // The mean of the rasterised frames is, and stays on show
                // while that is traced a few rows at a time.
                self.trace_behind();
                self.frame_sample = None;
                return view_proj;
            }
        }
        let limit = self.sample_limit();
        if self.accum_samples >= limit {
            self.frame_sample = None;
            self.pt_batch_count = 0;
            return view_proj;
        }
        // The mean's own nudges once still; while moving — every frame a
        // mean's first — a different one each frame for the temporal pass,
        // which the first of a still mean never has.
        let nudge = if self.temporal_aa && self.accum_samples == 0 {
            self.temporal_frame = self.temporal_frame.wrapping_add(1);
            self.temporal_frame % 8 + 1
        } else {
            self.accum_samples
        };
        let (jx, jy) = crate::accum::jitter(nudge);
        self.frame_jitter = (jx, jy);
        self.pt_batch_start = self.accum_samples + 1;
        self.pt_batch_count = 1;
        let height = self.render_size.1;
        self.pt_rows = (0, height);
        if self.path_tracing() {
            // A sample begun is made whole first, whatever has changed since.
            // The first of a view that carries the last one's picture over is
            // traced in one go: half of it from here and half from there is
            // not a picture.
            let whole = self.path_trace_carry && self.accum_samples == 0;
            let (batch, rows) = self.path_trace_turn();
            let part = rows > 0 && rows < height && !whole;
            if part || self.pt_row > 0 {
                let from = self.pt_row.min(height);
                let to = if part {
                    (from + rows.next_multiple_of(8)).min(height)
                } else {
                    height
                };
                self.pt_rows = (from, to);
                self.pt_row = if to < height { to } else { 0 };
            } else {
                self.pt_batch_count = batch
                    .clamp(1, crate::pathtrace::MAX_BATCH)
                    .min(limit - self.accum_samples);
            }
        } else {
            self.pt_row = 0;
        }
        self.frame_sample = Some(self.accum_samples + self.pt_batch_count);
        if self.pt_row == 0 {
            self.accum_samples += self.pt_batch_count;
        }
        let (w, h) = (
            self.render_size.0.max(1) as f32,
            self.render_size.1.max(1) as f32,
        );
        glam::Mat4::from_translation(glam::Vec3::new(2.0 * jx / w, -2.0 * jy / h, 0.0)) * view_proj
    }

    /// Gives this frame the next rows of a still view's first sample, as many
    /// as there is time for.
    fn trace_behind(&mut self) {
        let height = self.render_size.1;
        let from = self.pt_behind.unwrap_or(0);
        if let Some(pt) = self.pathtracer.as_mut().filter(|_| from == 0) {
            pt.forget_history();
        }
        let to = match self.path_trace_turn() {
            (_, 0) => height,
            (_, rows) => (from + rows.next_multiple_of(8)).min(height),
        };
        (self.pt_batch_start, self.pt_batch_count) = (1, 1);
        self.pt_rows = (from, to);
        self.pt_behind = Some(to);
        self.traces_behind = true;
    }

    /// A cut-out's shadow picture: the first slot's image layer and threshold,
    /// when it has both. One per object — a shadow pass draws an object whole.
    fn cut_of(draw: &Draw) -> Option<(u32, f32)> {
        let layer = *draw.layers.first()?;
        let clip = *draw.clips.first()?;
        (layer >= 0 && clip > 0.0).then_some((layer as u32, clip))
    }

    /// Whether the surfaces go through the smoothing pass: on, and there are
    /// surfaces — a wireframe has none, and its lines smooth themselves.
    fn smoothing(&self) -> bool {
        self.antialias && self.mode() != ShadingMode::Wireframe
    }

    /// Whether the surfaces are darkened in their corners: the studio view,
    /// which is lit to show shape, and only through the smoothing path — the
    /// occlusion goes into the surfaces' own image, never onto the overlays.
    fn occluding(&self) -> bool {
        self.ambient_occlusion
            && !self.xray
            && self.mode() == ShadingMode::Studio
            && self.smoothing()
    }

    /// The rendered mode, in three passes.
    ///
    /// 1. Geometry into the linear intermediate, with depth.
    /// 2. The display transform, onto the target.
    /// 3. Overlays onto the target, testing the depth the first pass wrote.
    ///
    /// The overlays come *after* the resolve, and that is the whole reason
    /// the order is this and not something simpler. They are display-referred
    /// interface — a wireframe, a vertex point, a gizmo — drawn in the palette
    /// the rest of the application uses. Putting them through the display
    /// transform would tone-map the interface, and a selection highlight that
    /// dims when the scene gets bright is not a highlight.
    ///
    /// The depth buffer is shared across the first and third, which is what
    /// lets an overlay hide behind geometry it is behind. The resolve writes
    /// no depth and tests none.
    /// The rendered view's shadow maps and its rasterised scene, into the
    /// linear picture, its depth and the reflection images.
    fn encode_lit_scene(&self, encoder: &mut wgpu::CommandEncoder, draws: &[Draw]) {
        // The shadow maps first: the geometry pass samples them, so they have
        // to be finished before it starts. Separate passes rather than one
        // with several attachments, because each is a different camera.
        for job in &self.shadow_jobs {
            self.encode_shadow(encoder, job, draws);
        }

        let want_screen_ao = self.ambient_occlusion && !self.xray;
        let primed = self.contact_applies() || want_screen_ao || self.fog.is_some();
        if primed {
            // Into the picture's own depth what covers what is behind it, so
            // that none of that is shaded; and then on, in a copy, the rest of
            // what contact shadows and the occlusion march through.
            let (mut whole, mut rest) = (Vec::new(), Vec::new());
            for (at, draw) in (0u32..).zip(draws).filter(|(_, d)| d.may_surface()) {
                let candidate = draw.candidate(at, draw.mesh.mark());
                if self.covers(draw) {
                    whole.push(candidate);
                } else if self.see_through(draw) < 0.5 {
                    // Contact is a solid's: a mostly see-through object marks
                    // none.
                    rest.push(candidate);
                }
            }
            let kept = &self.kept.whole;
            let globals = &self.globals_bind;
            self.encode_contact_depth(encoder, &self.depth, globals, true, draws, kept, &whole);
            encoder.copy_texture_to_texture(
                self.depth.texture().as_image_copy(),
                self.contact_depth.texture().as_image_copy(),
                self.depth.texture().size(),
            );
            if rest.iter().any(|c| c.needed) {
                let kept = &self.kept.rest;
                let into = &self.contact_depth;
                self.encode_contact_depth(encoder, into, globals, false, draws, kept, &rest);
            }
        }
        if want_screen_ao {
            self.ao.compute_from_contact(encoder, self.render_size);
        }

        // Always preserve gbuffer[0] (world shading normals + roughness) so
        // `read_passes()` EXR normal export stays valid even when SSR is off.
        let ssr_store = if self.show_reflections {
            wgpu::StoreOp::Store
        } else {
            wgpu::StoreOp::Discard
        };
        let glass;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport rendered"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: self.hdr.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            // The world's own radiance, which is what a direction
                            // with no geometry in it delivers. Linear, because
                            // this is a linear image — clearing to the interface's
                            // grey would put display-referred paint into it, and
                            // that is the mistake §2.1 records.
                            load: wgpu::LoadOp::Clear(if self.transparent_background {
                                wgpu::Color::TRANSPARENT
                            } else {
                                wgpu::Color {
                                    r: self.world[0] as f64,
                                    g: self.world[1] as f64,
                                    b: self.world[2] as f64,
                                    a: 1.0,
                                }
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.ssr.gbuffer()[0],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.ssr.gbuffer()[1],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: ssr_store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.ssr.gbuffer()[2],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: ssr_store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        // Reversed-Z clears to 0: nothing has been drawn.
                        load: if primed {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(DEPTH_CLEAR as f32)
                        },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Into the region the caller will sample, like every other pass.
            // This one did not, and the picture showed it: the geometry was
            // projected across the whole allocation while the wireframe over
            // it was projected across the drawn region, so whenever the two
            // differed — a window whose size is not a multiple of the
            // allocation step, which is most windows — the shaded object sat
            // a few pixels off its own outline.
            pass.set_viewport(
                0.0,
                0.0,
                self.render_size.0 as f32,
                self.render_size.1 as f32,
                0.0,
                1.0,
            );
            // The background first, at the far plane, so the geometry that
            // follows tests against it rather than the other way round.
            if !self.transparent_background {
                pass.set_pipeline(&self.background_pipeline);
                pass.set_bind_group(2, &self.shading_bind, &[]);
                pass.draw(0..3, 0..1);
            }

            glass = self.draw_rendered_runs(&mut pass, draws, false);
        }

        // Then what lets light through, over a copy of the solids: glass
        // shows what was there before it, so it is drawn after everything it
        // can show and reads the picture as it stood.
        if glass {
            encoder.copy_texture_to_texture(
                self.hdr.texture().as_image_copy(),
                self.behind.0.as_image_copy(),
                wgpu::Extent3d {
                    width: self.render_size.0,
                    height: self.render_size.1,
                    depth_or_array_layers: 1,
                },
            );
            let load = |view, keep: bool| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if keep {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        },
                        store: if keep {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    },
                })
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport rendered glass"),
                color_attachments: &[
                    load(self.hdr.view(), true),
                    load(&self.ssr.gbuffer()[0], true),
                    load(&self.ssr.gbuffer()[1], self.show_reflections),
                    load(&self.ssr.gbuffer()[2], self.show_reflections),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(
                0.0,
                0.0,
                self.render_size.0 as f32,
                self.render_size.1 as f32,
                0.0,
                1.0,
            );
            self.draw_rendered_runs(&mut pass, draws, true);
        }
    }

    /// Draws the depth of the draws in `list`, and nothing else, into
    /// `target`: over what is there, or `anew`; seen by the camera in
    /// `globals`.
    #[allow(clippy::too_many_arguments)]
    fn encode_contact_depth(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        globals: &wgpu::BindGroup,
        anew: bool,
        draws: &[Draw],
        kept: &std::cell::RefCell<Kept>,
        list: &[Candidate],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("contact depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target,
                depth_ops: Some(wgpu::Operations {
                    load: if anew {
                        wgpu::LoadOp::Clear(DEPTH_CLEAR as f32)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(
            0.0,
            0.0,
            self.render_size.0 as f32,
            self.render_size.1 as f32,
            0.0,
            1.0,
        );
        let record = recording(|to, which| {
            to.set_pipeline(&self.contact_pipeline);
            to.set_bind_group(0, globals, &[]);
            for &i in which {
                let mesh = draws[i as usize].mesh;
                to.set_bind_group(
                    1,
                    &self.rendered_objects.bind,
                    &[self.rendered_objects.offset(i)],
                );
                to.set_vertices(&[&mesh.arrays.positions]);
                to.draw_corners(&mesh.arrays, 0..mesh.counts.triangles * 3, 0..1);
            }
        });
        kept.borrow_mut().play(
            &self.device,
            &mut pass,
            Formats {
                label: "contact depth",
                colors: &[],
            },
            Mark::default()
                .and(number_of(&self.contact_pipeline))
                .and(number_of(globals))
                .and(number_of(&self.rendered_objects.bind)),
            draws.len(),
            list,
            &record,
        );
    }

    /// The rendered pass's draws: the solid runs, or the glass ones. Returns
    /// whether a run of the other kind was passed over.
    ///
    /// From the last to the first: of two in the same place the first is to be
    /// seen, as everywhere else. See [`gpu::depth_primed_state`].
    fn draw_rendered_runs(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        draws: &[Draw<'_>],
        glass: bool,
    ) -> bool {
        // What each material is drawn with, as a number; none for one that
        // was never set, or has nothing to be drawn with yet.
        let dressed: Vec<Option<u64>> = self
            .materials
            .iter()
            .map(|m| {
                let (pipeline, bind) = m.drawable()?;
                Some(
                    Mark::default()
                        .and(number_of(pipeline))
                        .and(number_of(bind))
                        .get(),
                )
            })
            .collect();
        // Whether a run is drawn here, and by what. A run naming a material
        // that was never set draws nothing. Skipped rather than substituted: a
        // stand-in would be a grey face where the user put a red one, and a
        // missing face is the complaint that gets reported.
        let by = |draw: &Draw, run: &crate::mesh_gpu::Submesh| -> Option<u64> {
            let material = draw.material_for(run.slot);
            (self.transmissive(material) == glass)
                .then(|| dressed.get(material as usize).copied().flatten())?
        };
        let mut skipped = false;
        let mut list = Vec::with_capacity(draws.len());
        for (at, draw) in draws.iter().enumerate().rev() {
            if !draw.may_surface() {
                continue;
            }
            let runs = &draw.mesh.submeshes;
            skipped |= draw.detail.draw
                && runs
                    .iter()
                    .any(|run| self.transmissive(draw.material_for(run.slot)) != glass);
            if runs.iter().any(|run| by(draw, run).is_some()) {
                let mark = runs.iter().fold(draw.mesh.mark(), |mark, run| {
                    mark.and(by(draw, run).unwrap_or(0))
                });
                list.push(draw.candidate(at as u32, mark));
            }
        }
        let record = recording(|to, which| {
            to.set_bind_group(0, &self.globals_bind, &[]);
            to.set_bind_group(2, &self.shading_bind, &[]);
            // The pipeline is the material's, so it is set inside the loop.
            // Redundant switches are avoided by remembering the last one,
            // which the recorder does, rather than by sorting: a draw order
            // that follows the material would put the objects in an order the id
            // buffer does not share, and the two have to agree about which of
            // two things in one place is seen.
            for &i in which {
                let draw = &draws[i as usize];
                let mesh = draw.mesh;
                to.set_bind_group(
                    1,
                    &self.rendered_objects.bind,
                    &[self.rendered_objects.offset(i)],
                );
                let a = &mesh.arrays;
                to.set_vertices(&[&a.positions, &a.normals, &a.uvs, &a.colors]);
                // One call per run of triangles sharing a material slot. Nearly
                // every mesh has exactly one run, so this is the same single
                // call it always was — the loop is what lets a mesh whose faces
                // carry different materials draw in more than one of them,
                // which until now it could not: `material_index` reached the
                // glTF exporter and never reached the screen.
                for run in mesh.submeshes.iter().rev() {
                    let material = draw.material_for(run.slot) as usize;
                    let drawn =
                        by(draw, run).and_then(|_| self.materials.get(material)?.drawable());
                    let Some((pipeline, bind)) = drawn else {
                        continue;
                    };
                    to.set_pipeline(pipeline);
                    to.set_bind_group(3, bind, &[]);
                    to.draw_corners(a, run.start..run.start + run.count, 0..1);
                }
            }
        });
        let kept = match glass {
            true => &self.kept.glass,
            false => &self.kept.lit,
        };
        kept.borrow_mut().play(
            &self.device,
            pass,
            Formats {
                label: "lit surfaces",
                colors: &[
                    Some(crate::display::HDR_FORMAT),
                    Some(crate::ssr::FORMAT),
                    Some(crate::ssr::FORMAT),
                    Some(crate::ssr::FORMAT),
                ],
            },
            Mark::default()
                .and(number_of(&self.globals_bind))
                .and(number_of(&self.shading_bind))
                .and(number_of(&self.rendered_objects.bind)),
            draws.len(),
            &list,
            &record,
        );
        skipped
    }

    /// Whether the id pass or any active viewport overlay in `Rendered` mode
    /// tests against `self.depth` while path tracing. Offline renders return
    /// `false` and skip rasterization entirely.
    fn pt_needs_raster_depth(&self, draws: &[Draw]) -> bool {
        !self.traced_only
            && (self.needs_pick_depth
                || self.ground.is_some()
                || self.show_elements
                || (self.show_outline && draws.iter().any(|d| d.selected))
                || draws.iter().any(|d| self.edge_show(d) != EdgeShow::None))
    }

    /// Draws the depth of the surfaces again, with the camera the overlays are
    /// drawn with, where [`Viewport::settle_depth`] found that they need it:
    /// over a rasterised frame, whose own depth is of its nudged camera, and
    /// under a path-traced one, which has none. No shadow map, no light.
    ///
    /// To be called when the frame's picture is done with the depth it had.
    fn encode_overlay_depth(&self, encoder: &mut wgpu::CommandEncoder, draws: &[Draw]) {
        if !self.depth_again {
            return;
        }
        let globals = &self.still_globals_bind;
        if !self.mode().lit() {
            // As it was drawn, into the surfaces' own image: that has been
            // taken into the mean by now, and the next frame clears it.
            let mut pass = self.begin_pass(encoder, self.aa.view(), true);
            self.encode_solid_directly(&mut pass, draws, globals, &self.kept.under);
            return;
        }
        let (mut whole, mut holed) = (Vec::new(), Vec::new());
        let cuts = self.cuts();
        for (at, draw) in (0u32..).zip(draws).filter(|(_, d)| d.may_surface()) {
            let runs = &draw.mesh.submeshes;
            if runs.iter().all(|run| self.fills(draw, run)) {
                whole.push(draw.candidate(at, draw.mesh.mark()));
            } else {
                let mark = runs.iter().fold(draw.mesh.mark(), |mark, run| {
                    let cut = cuts.get(draw.material_for(run.slot) as usize);
                    let cut = cut.and_then(Option::as_ref);
                    mark.and(u64::from(self.fills(draw, run)))
                        .and(cut.map_or(0, |(pipeline, _)| number_of(pipeline)))
                        .and(cut.map_or(0, |(_, bind)| number_of(*bind)))
                });
                holed.push(draw.candidate(at, mark));
            }
        }
        let kept = &self.kept.under;
        self.encode_contact_depth(encoder, &self.depth, globals, true, draws, kept, &whole);
        if holed.iter().any(|c| c.needed) {
            self.encode_holed_depth(encoder, draws, &holed, &cuts);
        }
    }

    /// Whether a run of a lit draw is there over all of its triangles.
    fn fills(&self, draw: &Draw, run: &crate::mesh_gpu::Submesh) -> bool {
        let material = draw.material_for(run.slot);
        let worn = self.materials.get(material as usize);
        match worn.and_then(Dressed::seen) {
            Some(_) => !self.may_cut(material),
            // The path tracer draws it whatever the rasteriser has for it,
            // which draws nothing with a material that is not there.
            None => self.path_tracing(),
        }
    }

    /// What draws the depth of each material with holes in it, where that is
    /// there: see [`Viewport::may_draw_depth`].
    fn cuts(&self) -> Vec<Option<Cut<'_>>> {
        (0u32..)
            .zip(&self.materials)
            .map(|(material, worn)| {
                let look = worn.seen().filter(|_| self.may_cut(material))?;
                Some((look.cut.as_ref()?.ready()?, look.material.bind_group()))
            })
            .collect()
    }

    /// Adds to the depth what is there of the draws in `list`, run by run:
    /// surfaces with holes in them, and those that wear one beside others.
    fn encode_holed_depth(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        draws: &[Draw],
        list: &[Candidate],
        cuts: &[Option<Cut<'_>>],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("holed depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(
            0.0,
            0.0,
            self.render_size.0 as f32,
            self.render_size.1 as f32,
            0.0,
            1.0,
        );
        let globals = &self.still_globals_bind;
        let record = recording(|to, which| {
            to.set_bind_group(0, globals, &[]);
            for &i in which {
                let draw = &draws[i as usize];
                let a = &draw.mesh.arrays;
                let offset = self.rendered_objects.offset(i);
                for run in &draw.mesh.submeshes {
                    let corners = run.start..run.start + run.count;
                    if self.fills(draw, run) {
                        to.set_pipeline(&self.contact_pipeline);
                        to.set_bind_group(1, &self.rendered_objects.bind, &[offset]);
                        to.set_vertices(&[&a.positions]);
                        to.draw_corners(a, corners, 0..1);
                        continue;
                    }
                    let material = draw.material_for(run.slot) as usize;
                    let Some(Some((pipeline, bind))) = cuts.get(material) else {
                        continue;
                    };
                    to.set_pipeline(pipeline);
                    to.set_bind_group(1, &self.rendered_objects.bind, &[offset]);
                    to.set_bind_group(2, &self.shading_bind, &[]);
                    to.set_bind_group(3, bind, &[]);
                    to.set_vertices(&[&a.positions, &a.normals, &a.uvs, &a.colors]);
                    to.draw_corners(a, corners, 0..1);
                }
            }
        });
        self.kept.under_cut.borrow_mut().play(
            &self.device,
            &mut pass,
            Formats {
                label: "holed depth",
                colors: &[],
            },
            Mark::default()
                .and(number_of(&self.contact_pipeline))
                .and(number_of(globals))
                .and(number_of(&self.shading_bind))
                .and(number_of(&self.rendered_objects.bind)),
            draws.len(),
            list,
            &record,
        );
    }

    fn render_lit(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draws: &[Draw],
    ) {
        if self.traced_only && !self.path_tracing() {
            // There is nothing here to rasterise into: `traced_only`.
            return;
        }
        if self.path_tracing() {
            // The path tracer owns HDR, denoising guides (`pt_aux`), and EXR
            // passes directly — no full lit rasterization or shadow maps are
            // needed. What interactive overlays (outlines, wireframes, edit
            // handles) test is drawn below, once for a still view.
            let again = self.resolve_again.replace(false);
            if again {
                // A denoised mean: shown through the same glow and display
                // transform, with nothing traced or filtered.
                if let Some(pt) = self.pathtracer.as_ref() {
                    pt.resolve(encoder, self.hdr.view());
                }
                if self.blooming() {
                    self.bloom.apply(encoder, self.hdr.view());
                }
                if !self.optics_settings.is_neutral(self.blurs_by().is_some()) {
                    self.optics.run(
                        encoder,
                        self.hdr.texture(),
                        self.hdr.view(),
                        self.render_size,
                    );
                }
            } else if self.frame_sample.is_some() || !self.accum_applies {
                // The tracer travels through the smoke itself — its shadows,
                // the light it scatters and the flame's glow on what is near.
                if let Some(pt) = self.pathtracer.as_ref() {
                    pt.render(encoder, &self.shading_bind, self.hdr.view());
                }
                let cleaned = self.pathtracer.as_ref().is_some_and(|pt| pt.cleaned());
                if self.path_trace_denoise && !cleaned {
                    self.denoise.apply(
                        encoder,
                        self.hdr.texture(),
                        self.hdr.view(),
                        self.render_size,
                    );
                }
                if self.blooming() {
                    self.bloom.apply(encoder, self.hdr.view());
                }
                if !self.optics_settings.is_neutral(self.blurs_by().is_some()) {
                    self.optics.run(
                        encoder,
                        self.hdr.texture(),
                        self.hdr.view(),
                        self.render_size,
                    );
                }
            }
            self.screen.draw_with(encoder, &self.screen_bind, target);
        } else if self.accum_applies && self.frame_sample.is_none() {
            // A still view whose linear HDR mean is full: resolve it through
            // the display transform with nothing redrawn.
            self.screen
                .draw_with(encoder, &self.screen_accum_bind, target);
        } else {
            self.encode_lit_scene(encoder, draws);
            self.volumes.draw(encoder, self.hdr.view(), true);
            // Screen-space GTAO has already modulated ambient/IBL inside the
            // lit pass; apply SSR reflections and pre-tonemap HDR bloom here.
            if self.show_reflections {
                self.ssr.apply(encoder, self.hdr.view(), self.render_size);
            }
            // In front of all of it, the reflections too.
            if let (Some(pass), Some(_)) = (&self.fog_pass, &self.fog) {
                pass.draw(
                    encoder,
                    &self.shading_bind,
                    self.hdr.view(),
                    self.render_size,
                );
            }
            if self.blooming() {
                self.bloom.apply(encoder, self.hdr.view());
            }
            if !self.optics_settings.is_neutral(self.blurs_by().is_some()) {
                self.optics.run(
                    encoder,
                    self.hdr.texture(),
                    self.hdr.view(),
                    self.render_size,
                );
            }
            match self.frame_sample.filter(|_| self.accum_applies) {
                // Accumulate and temporally resolve directly in linear HDR
                // (`Rgba16Float`), then apply the display transform + dithering
                // once onto the target so highlights are never compressed before
                // averaging and 8-bit dither never feeds back into TAA.
                Some(n) => {
                    if self.temporal_now {
                        self.accum.temporal(encoder, self.render_size);
                    } else {
                        self.accum
                            .add_from(encoder, &self.hdr_accum_bind, self.render_size, n);
                    }
                    self.screen
                        .draw_with(encoder, &self.screen_accum_bind, target);
                }
                None => self.screen.draw_with(encoder, &self.screen_bind, target),
            }
        }
        if self.traced_only {
            return;
        }
        self.encode_overlay_depth(encoder, draws);
        self.draw_outline(encoder, target, draws);
        self.draw_ghosts(encoder, target);

        {
            let mut pass = self.begin_pass(encoder, target, false);
            self.encode_overlays(&mut pass, draws);
        }
    }

    /// Puts `light` — a picture `size` big, scene-linear, its last channel how
    /// much of a pixel is covered — onto `target` as a traced frame of this
    /// view would be: through the glow, the lens's flaws and the display
    /// transform. For one that was not made here in one piece.
    pub fn develop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: (u32, u32),
        light: &[[f32; 4]],
    ) {
        use rayon::prelude::*;
        let size = size.fit_within(self.hdr.size());
        let texels: Vec<[u16; 4]> = light
            .par_iter()
            .map(|p| p.map(|v| half::f16::from_f32(v).to_bits()))
            .collect();
        if texels.len() < size.0 as usize * size.1 as usize {
            return;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: self.hdr.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.0 * 8),
                rows_per_image: Some(size.1),
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        self.render_size = size;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("a picture shown"),
        });
        if self.blooming() {
            self.bloom.prepare(
                device,
                queue,
                self.hdr.view(),
                size,
                self.size,
                self.display.exposure,
                self.bloom_intensity,
                4.0,
                self.optics_settings.bloom_anamorphic,
            );
            self.bloom.apply(&mut encoder, self.hdr.view());
        }
        if !self.optics_settings.is_neutral(false) {
            self.optics.prepare(
                device,
                queue,
                &self.depth,
                size,
                self.size,
                self.optics_settings,
                None,
                1.0,
                false,
                self.display.exposure,
                self.accum_samples,
            );
            self.optics
                .run(&mut encoder, self.hdr.texture(), self.hdr.view(), size);
        }
        self.screen
            .draw_with(&mut encoder, &self.screen_bind, target);
        queue.submit([encoder.finish()]);
    }
}

/// Clamps a size to fit inside another.
trait ClampTo {
    fn fit_within(self, bounds: Self) -> Self;
}

impl ClampTo for (u32, u32) {
    fn fit_within(self, bounds: Self) -> Self {
        (self.0.min(bounds.0).max(1), self.1.min(bounds.1).max(1))
    }
}

/// The shading bind group: group 2, in the order the libraries declare.
///
/// One function rather than two identical blocks, because the group is built
/// once at startup and again whenever the light buffer grows — and two copies
/// of a binding list is how a rebuild ends up pointing at a stale buffer.
#[allow(clippy::too_many_arguments)]
fn shading_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    dfg: &wgpu::Buffer,
    lights: &wgpu::Buffer,
    globals: &wgpu::Buffer,
    shadows: &wgpu::Buffer,
    maps: &wgpu::TextureView,
    tiles: &wgpu::Buffer,
    environment: &crate::environment::Environment,
    contact_depth: &wgpu::TextureView,
    behind: &wgpu::TextureView,
    screen_ao: &wgpu::TextureView,
    light_pictures: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shading data"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: dfg.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: lights.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: shadows.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(maps),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: tiles.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(environment.view()),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(environment.sampler()),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(contact_depth),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(behind),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(environment.image()),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(screen_ao),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(light_pictures),
            },
        ],
    })
}

/// A compiled material, as the application hands it over.
///
/// Text, numbers and pictures — nothing from the document. See
/// [`Viewport::set_materials`].
pub struct MaterialSource<'a> {
    /// The `material_sample` function `kreate-shader` produced.
    pub wgsl: &'a str,
    pub constants: &'a [[f32; 4]],
    /// In the order the code has bindings for them, which is that of
    /// `kreate_shader::Compiled::images`.
    pub pictures: &'a [Arc<crate::pictures::Picture>],
    /// What it is drawn by until its own shader is there.
    pub meanwhile: Option<Plain<'a>>,
}

/// A material simple enough to stand in for any: code that reads no picture,
/// the same for all, and the numbers it makes a likeness of this one from.
#[derive(Clone, Copy, Debug)]
pub struct Plain<'a> {
    pub wgsl: &'a str,
    pub constants: &'a [[f32; 4]],
}

/// A number that comes out another when what a material looks like may be.
fn material_hash(
    index: usize,
    wgsl: &str,
    constants: &[[f32; 4]],
    pictures: &[Arc<crate::pictures::Picture>],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (index, wgsl).hash(&mut h);
    bytemuck::cast_slice::<_, u8>(constants).hash(&mut h);
    for picture in pictures {
        picture.serial().hash(&mut h);
    }
    h.finish()
}

/// The rendered pass, with one material's code on the end of it, for so many
/// pictures; `layouts` are the groups before the material's own.
fn rendered_pipeline(
    device: &wgpu::Device,
    layouts: &[wgpu::BindGroupLayout; 3],
    pictures: usize,
    material: &str,
) -> wgpu::RenderPipeline {
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    material_pipeline(
        device,
        layouts,
        pictures,
        material,
        ("rendered", "fs_rendered"),
        &[
            // The linear intermediate, not the window: this pass writes
            // light and the resolve writes a picture.
            target(crate::display::HDR_FORMAT),
            // What the reflections need, beside it: see `Ssr`.
            target(crate::ssr::FORMAT),
            target(crate::ssr::FORMAT),
            target(crate::ssr::FORMAT),
        ],
    )
}

/// The depth, and nothing else, of a surface that wears a material with holes
/// in it: what [`rendered_pipeline`] leaves out this leaves out.
fn cut_pipeline(
    device: &wgpu::Device,
    layouts: &[wgpu::BindGroupLayout; 3],
    pictures: usize,
    material: &str,
) -> wgpu::RenderPipeline {
    let stage = ("holed depth", "fs_cut");
    material_pipeline(device, layouts, pictures, material, stage, &[])
}

/// A pass over surfaces that wear a material: its code on the end of the
/// rendered pass's, and `stage`, a label and which of the fragment stages
/// there is run.
fn material_pipeline(
    device: &wgpu::Device,
    layouts: &[wgpu::BindGroupLayout; 3],
    pictures: usize,
    material: &str,
    (label, stage): (&str, &str),
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    let [globals, object, shading] = layouts;
    let own = crate::material::layout(device, pictures);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(globals), Some(object), Some(shading), Some(&own)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(crate::shading::rendered_source_with(material).into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_rendered"),
            compilation_options: Default::default(),
            buffers: &[
                wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    }],
                },
                wgpu::VertexBufferLayout {
                    array_stride: 4,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Uint32,
                        offset: 0,
                        shader_location: 1,
                    }],
                },
                wgpu::VertexBufferLayout {
                    array_stride: 8,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 0,
                        shader_location: 2,
                    }],
                },
                COLOR_LAYOUT,
            ],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(stage),
            compilation_options: Default::default(),
            targets,
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            // Not culled, for the reason the solid pass is not: a modeller has
            // open and inconsistently wound geometry mid-edit, and the fragment
            // shader flips the normal instead.
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(gpu::depth_primed_state()),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// A box around a transformed box.
///
/// The centre through the matrix and the extent through its absolute value,
/// which is exact for an axis-aligned box and is one transform rather than
/// eight. The result is the tightest axis-aligned box containing the
/// transformed one, which is all a shadow frustum needs.
fn transformed_bounds(m: &glam::Mat4, b: kreate_math::Aabb) -> kreate_math::Aabb {
    if b.is_empty() {
        return kreate_math::Aabb::EMPTY;
    }
    let centre = m.transform_point3(b.center());
    let half = b.size() * 0.5;
    let extent = glam::Vec3::new(
        m.x_axis.x.abs() * half.x + m.y_axis.x.abs() * half.y + m.z_axis.x.abs() * half.z,
        m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z,
        m.x_axis.z.abs() * half.x + m.y_axis.z.abs() * half.y + m.z_axis.z.abs() * half.z,
    );
    kreate_math::Aabb::new(centre - extent, centre + extent)
}

#[cfg(test)]
mod bounds_tests {
    use super::*;

    #[test]
    fn a_rotated_box_needs_a_bigger_box() {
        // The whole reason the fitting takes a matrix. A scene of translations
        // never asks this — and a sweep that dropped the rotation entirely
        // walked through every device test, because the floor is larger than
        // anything standing on it and sets the bounds by itself.
        let unit = kreate_math::Aabb::new(glam::Vec3::splat(-0.5), glam::Vec3::splat(0.5));
        let turned = glam::Mat4::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let fitted = transformed_bounds(&turned, unit);
        // A unit square turned forty-five degrees is as wide as its diagonal.
        let root_two = std::f32::consts::SQRT_2;
        assert!(
            (fitted.size().x - root_two).abs() < 1e-5,
            "a turned box came out {} wide",
            fitted.size().x
        );
        // And the axis it was turned about is unchanged.
        assert!((fitted.size().z - 1.0).abs() < 1e-5);
    }

    #[test]
    fn a_moved_box_moves_and_a_scaled_one_grows() {
        let unit = kreate_math::Aabb::new(glam::Vec3::splat(-0.5), glam::Vec3::splat(0.5));
        let moved = transformed_bounds(
            &glam::Mat4::from_translation(glam::Vec3::new(3.0, 0.0, 0.0)),
            unit,
        );
        assert!((moved.center().x - 3.0).abs() < 1e-6);
        assert!((moved.size().x - 1.0).abs() < 1e-6);

        let scaled = transformed_bounds(
            &glam::Mat4::from_scale(glam::Vec3::new(4.0, 1.0, 1.0)),
            unit,
        );
        assert!((scaled.size().x - 4.0).abs() < 1e-6);

        // Nothing is not somewhere: an empty box through any matrix stays
        // empty, or a scene with one invisible object gets a frustum fitted to
        // the origin.
        assert!(transformed_bounds(&glam::Mat4::IDENTITY, kreate_math::Aabb::EMPTY).is_empty());
    }
}

/// Inverse transpose of a matrix's linear part.
///
/// Only equal to the rotation when the scale is uniform. Using the model matrix
/// directly tilts every normal under non-uniform scale, which reads as broken
/// shading rather than as a transform bug.
fn normal_matrix(model: &Mat4) -> Mat3 {
    Mat3::from_mat4(*model).inverse().transpose()
}

/// Sizes of the per-draw uniform blocks, used both to allocate the rings and to
/// declare `min_binding_size` on their layouts.
const OBJECT_SIZE: u64 = std::mem::size_of::<ObjectData>() as u64;
const RENDERED_OBJECT_SIZE: u64 = std::mem::size_of::<RenderedObject>() as u64;
const EDGE_OBJECT_SIZE: u64 = std::mem::size_of::<EdgeObject>() as u64;

/// Relative depth nudge for the wireframe, as a fraction of the fragment's own
/// depth. Layer 2 in the overlay stack: above filled faces, below vertex points.
const EDGE_DEPTH_OFFSET: f32 = 3.0e-4;

/// Depth format, re-exported so callers configuring an offscreen viewport target
/// do not have to reach into `gpu`.
pub const VIEWPORT_DEPTH_FORMAT: wgpu::TextureFormat = DEPTH_FORMAT;

/// The wireframe's strength for one draw: the density fade, except where the
/// wire is all there is of the object — the wireframe shading mode, a
/// wire-only draw. There the fade made whole objects vanish as the view drew
/// back, and come back as it closed in: a CAD part of a hundred thousand
/// triangles faded away a few metres off.
/// The ink of a part's edges in the material preview: near black, a little
/// under opaque, as a CAD program draws them.
const FEATURE_INK: [f32; 4] = [0.02, 0.02, 0.025, 0.9];

/// The samples and the rows a frame is given when there is time in it for
/// `share` of a sample of the whole picture, `height` rows of it. A sample
/// that nearly fits is made whole: in parts, it would take two frames.
fn in_frame(share: f64, height: u32) -> (u32, u32) {
    if share >= 0.75 {
        return ((share as u32).clamp(1, crate::pathtrace::MAX_BATCH), 0);
    }
    let rows = (share * f64::from(height)) as u32;
    (1, rows.next_multiple_of(8).max(8))
}

fn wire_alpha(shading: ShadingMode, wire_only: bool, detail: crate::lod::Detail) -> f32 {
    if shading == ShadingMode::Wireframe || wire_only {
        1.0
    } else {
        detail.wire_alpha
    }
}

/// Whether object-mode selection recolours the edge pass orange.
///
/// Full wireframes recolour on selection so selected objects stand out in
/// wireframe views. CAD feature edges (`EdgeShow::Features`) in Material
/// preview stay dark ink — `Outline Selected` provides the orange silhouette,
/// while individual selected edges in edit mode still colour via `FLAG_SELECTED`.
fn edge_selection_tint(show: EdgeShow, selected: bool) -> f32 {
    f32::from(u8::from(selected && show != EdgeShow::Features))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_ground_goes_down_with_what_is_deep_and_not_with_a_step() {
        use super::ground_below_grid as below;
        assert_eq!(below(0.0, 1.7), 0.0);
        assert_eq!(below(0.4, 1.7), 0.0);
        assert_eq!(below(-0.03, 1.7), 0.0, "a foot in the ground");
        assert_eq!(below(-1.0, 1.0), 1.0, "a part round the origin");
        assert_eq!(below(-2.0, -1.0), 2.0);
        assert_eq!(below(-1.0, -1.0), 1.0, "a plane");
        // And without a step between the two.
        let (mut last, step) = (0.0, 1e-3);
        for i in 0..400 {
            let next = below(-(i as f32) * step, 1.7);
            assert!((0.0..step * 5.0).contains(&(next - last)), "{i}: {next}");
            last = next;
        }
    }

    #[test]
    fn a_frame_is_given_what_there_is_time_for() {
        // Several samples where they fit, never more than a batch holds.
        assert_eq!(in_frame(3.9, 1080), (3, 0));
        assert_eq!(in_frame(1e9, 1080), (crate::pathtrace::MAX_BATCH, 0));
        assert_eq!(in_frame(0.8, 1080), (1, 0));
        // Else some of the rows, and always some.
        assert_eq!(in_frame(0.5, 1080), (1, 544));
        assert_eq!(in_frame(0.0, 1080), (1, 8));
        assert_eq!(in_frame(1e-9, 0), (1, 8));
    }

    #[test]
    fn the_rendered_view_draws_no_wires() {
        assert_eq!(wires_shown(ShadingMode::Rendered, true), (false, false));
        assert_eq!(wires_shown(ShadingMode::Studio, true), (true, true));
        assert_eq!(wires_shown(ShadingMode::Studio, false), (false, true));
        assert_eq!(wires_shown(ShadingMode::Wireframe, false), (true, true));
        // The material preview follows the overlay's toggle.
        assert_eq!(wires_shown(ShadingMode::Material, true), (true, true));
        assert_eq!(wires_shown(ShadingMode::Material, false), (false, true));
    }

    use super::*;

    /// Far off, a dense mesh's overlay fades — but in the wireframe mode the
    /// wire is the object, and it stays.
    #[test]
    fn the_wireframe_mode_never_fades_its_wires() {
        let far = crate::lod::Detail {
            draw: true,
            wire_alpha: 0.0,
            line_alpha: 0.0,
            point_alpha: 0.0,
        };
        assert_eq!(wire_alpha(ShadingMode::Studio, false, far), 0.0);
        assert_eq!(wire_alpha(ShadingMode::Wireframe, false, far), 1.0);
        assert_eq!(wire_alpha(ShadingMode::Studio, true, far), 1.0);
    }

    #[test]
    fn feature_edges_stay_dark_ink_on_selected_objects() {
        assert_eq!(edge_selection_tint(EdgeShow::Features, true), 0.0);
        assert_eq!(edge_selection_tint(EdgeShow::Features, false), 0.0);
        assert_eq!(edge_selection_tint(EdgeShow::All, true), 1.0);
        assert_eq!(edge_selection_tint(EdgeShow::All, false), 0.0);
    }

    #[test]
    fn uniform_structs_meet_std140_alignment() {
        // A uniform block must be a multiple of 16 bytes, and a mat4x4 must start
        // on a 16-byte boundary. Getting this wrong does not fail loudly; it
        // garbles a matrix, which then looks like a camera bug.
        assert_eq!(std::mem::size_of::<Globals>() % 16, 0);
        assert_eq!(std::mem::size_of::<ObjectData>() % 16, 0);
        assert_eq!(std::mem::size_of::<GridGlobals>() % 16, 0);
        assert_eq!(std::mem::size_of::<Globals>(), 128);
        assert_eq!(
            std::mem::size_of::<ObjectData>(),
            144 + 16 * SOLID_SLOTS + 4 * SOLID_SLOTS
        );
        assert_eq!(std::mem::size_of::<GridGlobals>(), 192);
        assert_eq!(std::mem::size_of::<EdgeGlobals>() % 16, 0);
        assert_eq!(std::mem::size_of::<EdgeGlobals>(), 128);
    }

    #[test]
    fn normal_matrix_matches_the_rotation_when_scale_is_uniform() {
        let m = Mat4::from_scale_rotation_translation(
            glam::Vec3::splat(2.0),
            glam::Quat::from_rotation_z(0.7),
            glam::Vec3::new(3.0, 0.0, 0.0),
        );
        let n = normal_matrix(&m);
        let rotated = (n * glam::Vec3::X).normalize();
        let expected = (Mat3::from_mat4(m) * glam::Vec3::X).normalize();
        assert!((rotated - expected).length() < 1e-5);
    }

    #[test]
    fn normal_matrix_compensates_for_non_uniform_scale() {
        let m = Mat4::from_scale(glam::Vec3::new(1.0, 1.0, 0.1));
        let n = (normal_matrix(&m) * glam::Vec3::Z).normalize();
        assert!((n - glam::Vec3::Z).length() < 1e-5);
        // The naive path, which would tilt the normal on any sloped surface.
        let naive = (Mat3::from_mat4(m) * glam::Vec3::new(1.0, 0.0, 1.0)).normalize();
        let correct = (normal_matrix(&m) * glam::Vec3::new(1.0, 0.0, 1.0)).normalize();
        assert!(
            (naive - correct).length() > 0.5,
            "the two must differ under non-uniform scale, or the test proves nothing"
        );
    }

    #[test]
    fn the_drawn_region_drives_the_aspect_ratio_not_the_allocation() {
        // The defect: an offscreen target allocated in coarse steps is larger
        // than the area on screen, and projecting for the allocation while
        // sampling it into a smaller rectangle stretches the image.
        //
        // Exercised through the size arithmetic rather than a device, because
        // that is where the mistake is.
        let alloc = (960u32, 384u32);
        let exact = (960u32, 356u32);
        let aspect_from_alloc = alloc.0 as f64 / alloc.1 as f64;
        let aspect_from_exact = exact.0 as f64 / exact.1 as f64;
        assert!(
            (aspect_from_alloc - aspect_from_exact).abs() > 0.15,
            "the two aspects must differ, or the test proves nothing"
        );

        let uv = (
            exact.0 as f32 / alloc.0 as f32,
            exact.1 as f32 / alloc.1 as f32,
        );
        assert!((uv.0 - 1.0).abs() < 1e-6, "width was not rounded");
        assert!(uv.1 < 0.94, "height was rounded up, so the UV must be < 1");
    }

    #[test]
    fn shaders_parse() {
        // naga is already in the dependency tree via wgpu; parsing the shaders
        // here turns a syntax error into a unit-test failure instead of a blank
        // window and a validation message at run time.
        for (name, src) in [
            ("solid", include_str!("shaders/solid.wgsl")),
            ("grid", include_str!("shaders/grid.wgsl")),
        ] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name}.wgsl failed to parse: {e:?}"));
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::default(),
            );
            validator
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}.wgsl failed validation: {e:?}"));
        }
    }
}

/// The copy of the solids' picture glass reads.
fn behind_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("behind glass"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::display::HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// A finished render's passes, read back from the viewport: what an EXR
/// carries beside the picture. Rows from the top, `width * height` each.
#[derive(Clone)]
pub struct RenderPasses {
    pub width: u32,
    pub height: u32,
    /// The picture, scene-linear, before the view transform — times the
    /// exposure, so mid grey is near 0.18 as on screen, and balanced for white
    /// as it is there. So is all the light in the other passes.
    pub combined: Vec<[f32; 4]>,
    /// The surface's normal in the world, zero where nothing was drawn.
    pub normal: Vec<[f32; 3]>,
    /// Distance from the camera along its view axis, in metres; 1e10 where
    /// nothing was drawn, as Blender writes it.
    pub depth: Vec<f32>,
    /// Primary surface reflectance albedo (`0..=1`, white on background).
    pub albedo: Vec<[f32; 3]>,
    /// Direct + indirect diffuse lighting pass (exposure-scaled scene-linear).
    pub diffuse: Vec<[f32; 3]>,
    /// Direct + indirect specular / glossy lighting pass (exposure-scaled scene-linear).
    pub specular: Vec<[f32; 3]>,
    /// Direct self-emission + sky/background lighting pass (exposure-scaled scene-linear).
    pub emission: Vec<[f32; 3]>,
    /// Primary hit surface/material slot index + 1 (`0` where background).
    pub material_ids: Vec<u32>,
    /// Which of the meshes the path tracer was handed is met first, plus one;
    /// zero where none is, and all over a picture that was not traced.
    pub mesh_ids: Vec<u32>,
    /// The picture by where its light is from, exposure-scaled: see
    /// [`crate::pathtrace::Gathered::lights`].
    pub lights: Vec<Vec<[f32; 3]>>,
}

impl RenderPasses {
    /// The passes of what the path tracer gathered, for the picture made of
    /// it: `combined`, times the `display`'s gain already. `forward` is the
    /// camera's view direction.
    pub fn of_traced(
        gathered: crate::pathtrace::Gathered,
        combined: Vec<[f32; 4]>,
        display: crate::display::Display,
        forward: glam::Vec3,
    ) -> Self {
        let gain = display.gain();
        let forward = forward.normalize_or_zero();
        let exposed = |mut v: Vec<[f32; 3]>| {
            for light in &mut v {
                *light = std::array::from_fn(|c| light[c] * gain[c]);
            }
            v
        };
        let depth = gathered
            .first
            .iter()
            .map(|at| {
                if at[3] < 0.5 {
                    1e10
                } else {
                    glam::Vec3::new(at[0], at[1], at[2]).dot(forward)
                }
            })
            .collect();
        Self {
            width: gathered.width,
            height: gathered.height,
            combined,
            normal: gathered.normal,
            depth,
            albedo: gathered.albedo,
            diffuse: exposed(gathered.diffuse),
            specular: exposed(gathered.specular),
            emission: exposed(gathered.emission),
            material_ids: gathered.material_ids,
            mesh_ids: gathered.mesh_ids,
            lights: gathered.lights.into_iter().map(exposed).collect(),
        }
    }
}

/// Half floats, as a texture's bytes have them.
fn halves(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| half::f16::from_le_bytes(*c).to_f32())
        .collect()
}

/// Reads `region` of one texture, `bytes` per pixel, rows from the top.
///
/// The whole texture is copied and the region cut out here: a depth texture
/// may only be copied whole, and the allocation is rounded up past the
/// region — which a region-sized copy of depth refuses.
fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    aspect: wgpu::TextureAspect,
    bytes: u32,
    (w, h): (u32, u32),
) -> Result<Vec<u8>, String> {
    let (full_w, full_h) = (texture.width(), texture.height());
    let (w, h) = (w.min(full_w), h.min(full_h));
    let row = (full_w * bytes).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pass readback"),
        size: (row * full_h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("pass readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(full_h),
            },
        },
        wgpu::Extent3d {
            width: full_w,
            height: full_h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    crate::wait::mapped(device, &buffer, buffer.size())?;
    let mut out = Vec::with_capacity((w * h * bytes) as usize);
    {
        let data = buffer.slice(..).get_mapped_range();
        for y in 0..h as usize {
            let start = y * row as usize;
            out.extend_from_slice(&data[start..start + (w * bytes) as usize]);
        }
    }
    buffer.unmap();
    Ok(out)
}

impl Viewport {
    /// What the path tracer has gathered for the picture on screen: see
    /// [`crate::pathtrace::PathTracer::read_gathered`].
    pub fn read_traced(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        passes: bool,
    ) -> Result<crate::pathtrace::Gathered, String> {
        let Some(pt) = self.pathtracer.as_ref() else {
            return Err("the view is not path traced".into());
        };
        if !self.path_tracing() {
            return Err("the view is not path traced".into());
        }
        pt.read_gathered(device, queue, passes)
    }

    /// How much light the surfaces in the traced picture stand in, in lux, as
    /// last read from it ([`Viewport::path_trace_meter`]): what its exposure is
    /// best worked out from. None as long as nothing was, for this scene or
    /// for one it came from.
    pub fn light_in_picture(&self) -> Option<f32> {
        self.pathtracer.as_ref()?.light()
    }

    /// The same of the picture as it stands, waiting for it; none when there
    /// is next to nothing in it.
    pub fn read_light_in_picture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<f32>, String> {
        let traced = self.path_tracing();
        match self.pathtracer.as_mut().filter(|_| traced) {
            Some(pt) => pt.light_now(device, queue),
            None => Err("the view is not path traced".into()),
        }
    }

    /// Denoises the path-traced picture as it stands and waits for it: a
    /// finished render's. The next frame shows it through the glow and the
    /// display transform as the tracer's own would be, and traces nothing.
    /// False when it was given up, `off` having been set meanwhile.
    pub fn clean_traced(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        off: Option<&std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<bool, String> {
        let samples = self.accum_samples;
        if !self.path_tracing() {
            return Err("the view is not path traced".into());
        }
        let Some(pt) = self.pathtracer.as_mut() else {
            return Err("the view is not path traced".into());
        };
        let done = pt.clean_now(device, queue, samples, off)?;
        self.resolve_again.set(done);
        Ok(done)
    }

    /// The last drawn frame's light, as an EXR's picture is: scene-linear, the
    /// glow and the lens in it, times `display`'s gain; and how much of each
    /// pixel is covered.
    pub fn read_light(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        display: crate::display::Display,
    ) -> Result<Vec<[f32; 4]>, String> {
        use rayon::prelude::*;
        let gain = display.gain();
        let bytes = read_texture(
            device,
            queue,
            self.hdr.texture(),
            wgpu::TextureAspect::All,
            8,
            self.render_size,
        )?;
        let texels: &[[u8; 8]] = bytes.as_chunks().0;
        Ok(texels
            .par_iter()
            .map(|t| {
                let half = |i: usize| half::f16::from_le_bytes([t[i * 2], t[i * 2 + 1]]).to_f32();
                let a = half(3).clamp(0.0, 1.0);
                [0, 1, 2, 3].map(|i| if i < 3 { half(i) * gain[i] * a } else { a })
            })
            .collect())
    }

    /// The last drawn frame's passes, for a render's EXR, as `display` has
    /// them exposed; `forward` is the camera's view direction.
    pub fn read_passes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        display: crate::display::Display,
        forward: glam::Vec3,
    ) -> Result<RenderPasses, String> {
        let combined = self.read_light(device, queue, display)?;
        if self.path_tracing() {
            let gathered = self.read_traced(device, queue, true)?;
            return Ok(RenderPasses::of_traced(
                gathered, combined, display, forward,
            ));
        }
        let size = self.render_size;
        let n = (size.0 * size.1) as usize;
        let forward = forward.normalize_or_zero();
        let g = halves(&read_texture(
            device,
            queue,
            self.ssr.gbuffer()[0].texture(),
            wgpu::TextureAspect::All,
            8,
            size,
        )?);
        let normal = (0..n)
            .map(|i| [g[i * 4], g[i * 4 + 1], g[i * 4 + 2]])
            .collect();
        let d = read_texture(
            device,
            queue,
            self.depth.texture(),
            wgpu::TextureAspect::DepthOnly,
            4,
            size,
        )?;
        let unproject = self
            .depth_view_proj
            .unwrap_or(glam::Mat4::IDENTITY)
            .inverse();
        let depth = (0..n)
            .map(|i| {
                let z = f32::from_le_bytes([d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]]);
                // Reversed-Z clears to zero: nothing was drawn here.
                if z <= 0.0 {
                    return 1e10;
                }
                let (x, y) = ((i as u32 % size.0) as f32, (i as u32 / size.0) as f32);
                let ndc = glam::Vec2::new(
                    (x + 0.5) / size.0 as f32 * 2.0 - 1.0,
                    1.0 - (y + 0.5) / size.1 as f32 * 2.0,
                );
                let p = unproject * glam::Vec4::new(ndc.x, ndc.y, z, 1.0);
                // Eye-relative, so the eye is the origin.
                (p.truncate() / p.w).dot(forward)
            })
            .collect();
        let diffuse = combined.iter().map(|c| [c[0], c[1], c[2]]).collect();
        Ok(RenderPasses {
            width: size.0,
            height: size.1,
            combined,
            normal,
            depth,
            albedo: vec![[1.0; 3]; n],
            diffuse,
            specular: vec![[0.0; 3]; n],
            emission: vec![[0.0; 3]; n],
            material_ids: vec![0; n],
            mesh_ids: vec![0; n],
            lights: Vec::new(),
        })
    }
}

impl Viewport {
    /// Which object each pixel of the last drawn frame shows: the draw's
    /// `object_id` plus one, zero where nothing is. Rows from the top, the
    /// drawn region's size. For a render's Cryptomatte.
    ///
    /// The picking pass in object mode, drawn whole into a texture of its own
    /// and read back: the same test against the same depth the picture had.
    pub fn read_object_ids(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        draws: &[Draw],
    ) -> Result<Vec<u32>, String> {
        self.prepare_ids(device, queue, camera, draws, PickDomain::Object);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("object ids"),
            size: wgpu::Extent3d {
                width: self.size.0,
                height: self.size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::picking::ID_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("object ids"),
        });
        self.render_ids(&mut encoder, &view, draws, PickDomain::Object, false);
        queue.submit([encoder.finish()]);
        let bytes = read_texture(
            device,
            queue,
            &texture,
            wgpu::TextureAspect::All,
            8,
            self.render_size,
        )?;
        Ok(bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
            .collect())
    }
}
