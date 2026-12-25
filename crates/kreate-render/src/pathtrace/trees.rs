//! What the rays find their way through a scene by.
//!
//! It has two storeys: a tree for each shape, built once and kept for as long
//! as a scene has the shape, and one over the placings, which is all there is
//! to build when something moves. Where the device traces rays itself (`wgpu`'s
//! ray queries) both are its own acceleration structures; elsewhere they are
//! trees the shader walks.

use std::collections::{HashMap, HashSet};

use kreate_math::{Aabb, Bvh};
use rayon::prelude::*;
use wgpu::util::DeviceExt;

use super::layout::{placed_box, Placing, Run, PANEL, THING};
use super::shapes::Shapes;
use super::{rows, PtMesh, PtSurface};

/// About as many triangles as the device is asked to build trees of at once:
/// the memory it works in grows with them.
const AT_ONCE: u32 = 2_000_000;

/// The trees of the shapes there are, by what their triangles are
/// ([`Run::key`]).
#[derive(Default)]
pub(super) struct Trees {
    walked: HashMap<u64, Bvh>,
    /// And whether no ray gets through any of them: those are built so that
    /// the device does not ask.
    device: HashMap<(u64, bool), wgpu::Blas>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct GpuNode {
    min: [f32; 3],
    first: u32,
    max: [f32; 3],
    count: u32,
}

/// A node no ray enters. Far off, not inside out: the box test takes its
/// corners in either order, and `[1, -1]` was the unit cube at the origin.
const NOWHERE: GpuNode = GpuNode {
    min: [f32::MAX; 3],
    first: 0,
    max: [f32::MAX; 3],
    count: 0,
};

/// The trees as the shader walks them: the placings' first, its root the
/// walk's start, in room for as many nodes as it could have; then each
/// shape's.
pub(super) struct Walk {
    pub nodes: Vec<GpuNode>,
    pub order: Vec<u32>,
    /// Where each shape's begins.
    pub roots: Vec<u32>,
}

impl Walk {
    /// Nothing to walk, for `shapes` that the device traces itself.
    pub(super) fn none(shapes: usize) -> Self {
        Self {
            nodes: vec![NOWHERE],
            order: vec![0],
            roots: vec![0; shapes],
        }
    }
}

fn node((b, first, count): (Aabb, u32, u32)) -> GpuNode {
    GpuNode {
        min: b.min.to_array(),
        first,
        max: b.max.to_array(),
        count,
    }
}

/// The tree over the placings, as long for the same number of them wherever
/// they are: moved, they are written over it.
pub(super) fn upper(placings: &[Placing], boxes: &[Aabb]) -> (Vec<GpuNode>, Vec<u32>) {
    let placed: Vec<Aabb> = placings
        .iter()
        .map(|p| placed_box(boxes[p.run], p.to))
        .collect();
    let tree = Bvh::build_boxes(&placed);
    let mut nodes: Vec<GpuNode> = tree.flat_nodes().into_iter().map(node).collect();
    let mut order = tree.order().to_vec();
    nodes.resize(nodes.len().max(placings.len() * 2).max(1), NOWHERE);
    order.resize(order.len().max(1), 0);
    (nodes, order)
}

impl Trees {
    /// Forgets every shape's.
    pub(super) fn clear(&mut self) {
        self.walked.clear();
        self.device.clear();
    }

    /// The whole of what the shader walks.
    pub(super) fn walk(
        &mut self,
        placings: &[Placing],
        shapes: &Shapes,
        meshes: &[PtMesh<'_>],
    ) -> Walk {
        let keys: Vec<u64> = shapes
            .runs
            .par_iter()
            .map(|r| r.key(&meshes[r.mesh]))
            .collect();
        let mut asked = HashSet::new();
        let missing: Vec<(u64, &Run)> = keys
            .iter()
            .copied()
            .zip(&shapes.runs)
            .filter(|(k, _)| !self.walked.contains_key(k) && asked.insert(*k))
            .collect();
        let built: Vec<(u64, Bvh)> = missing
            .par_iter()
            .map(|(key, run)| {
                let mesh = &meshes[run.mesh];
                let places: Vec<_> = run.places(mesh).collect();
                (*key, Bvh::build(&places, mesh.indices.as_chunks::<3>().0))
            })
            .collect();
        self.walked.extend(built);
        let here: HashSet<u64> = keys.iter().copied().collect();
        self.walked.retain(|k, _| here.contains(k));

        let (mut nodes, mut order) = upper(placings, &shapes.boxes);
        let mut roots = Vec::with_capacity(keys.len());
        for (run, key) in shapes.runs.iter().zip(&keys) {
            let (nodes_at, order_at) = (nodes.len() as u32, order.len() as u32);
            roots.push(nodes_at);
            let Some(tree) = self.walked.get(key).filter(|t| !t.is_empty()) else {
                nodes.push(NOWHERE);
                continue;
            };
            nodes.extend(tree.flat_nodes().into_iter().map(|n| {
                let mut n = node(n);
                n.first += if n.count > 0 { order_at } else { nodes_at };
                n
            }));
            order.extend(tree.order().iter().map(|i| i + run.first_triangle));
        }
        Walk {
            nodes,
            order,
            roots,
        }
    }

    /// The scene as the device's ray tracing takes it: what is new of the
    /// shapes built, and the placings over them. `marks` say what each shape
    /// is, and so which rays meet it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        placings: &[Placing],
        shapes: &Shapes,
        meshes: &[PtMesh<'_>],
        surfaces: &[PtSurface],
        marks: &[u32],
    ) -> wgpu::Tlas {
        let keys: Vec<(u64, bool)> = shapes
            .runs
            .par_iter()
            .map(|r| {
                let mesh = &meshes[r.mesh];
                (r.key(mesh), r.solid(mesh, surfaces))
            })
            .collect();
        let mut asked = HashSet::new();
        let missing: Vec<((u64, bool), &Run)> = keys
            .iter()
            .copied()
            .zip(&shapes.runs)
            .filter(|(k, _)| !self.device.contains_key(k) && asked.insert(*k))
            .collect();
        let mut rest = &missing[..];
        while !rest.is_empty() {
            let mut triangles = 0;
            let n = rest
                .iter()
                .take_while(|(_, run)| {
                    let room = triangles == 0 || triangles + run.triangles <= AT_ONCE;
                    triangles += run.triangles;
                    room
                })
                .count();
            let (now, later) = rest.split_at(n);
            self.build_shapes(device, queue, now, meshes);
            rest = later;
        }
        let here: HashSet<(u64, bool)> = keys.iter().copied().collect();
        self.device.retain(|k, _| here.contains(k));

        let mut top = device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("path trace scene"),
            max_instances: placings.len().max(1) as u32,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        });
        for (i, placing) in placings.iter().enumerate() {
            if let (Some(slot), Some(shape)) =
                (top.get_mut_single(i), self.device.get(&keys[placing.run]))
            {
                let mut to = [0.0; 12];
                to.copy_from_slice(rows(placing.to).as_flattened());
                let is = marks[placing.run] & (THING | PANEL);
                *slot = Some(wgpu::TlasInstance::new(shape, to, i as u32, is as u8));
            }
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path trace scene build"),
        });
        encoder.build_acceleration_structures(std::iter::empty(), [&top]);
        queue.submit([encoder.finish()]);
        top
    }

    /// Has the device build the trees of `runs`.
    fn build_shapes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        runs: &[((u64, bool), &Run)],
        meshes: &[PtMesh<'_>],
    ) {
        // Side by side: a driver takes its time to say how much room each
        // will need, and for a scene of many meshes that was most of what it
        // took to hand it over.
        let make = |(key, run): &((u64, bool), &Run)| {
            let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count: run.vertices,
                index_format: Some(wgpu::IndexFormat::Uint32),
                index_count: Some(run.triangles * 3),
                // What is asked of each candidate is asked once: a pane met
                // twice would take its share of the light twice.
                flags: if key.1 {
                    wgpu::AccelerationStructureGeometryFlags::OPAQUE
                } else {
                    wgpu::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION
                },
            };
            let blas = device.create_blas(
                &wgpu::CreateBlasDescriptor {
                    label: Some("path trace mesh"),
                    flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                    update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                },
                wgpu::BlasGeometrySizeDescriptors::Triangles {
                    descriptors: vec![size.clone()],
                },
            );
            (blas, size)
        };
        let made: Vec<_> = runs.par_iter().map(make).collect();
        let mut vertices: Vec<[f32; 3]> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut parts = Vec::with_capacity(runs.len());
        for ((key, run), (blas, size)) in runs.iter().zip(made) {
            let mesh = &meshes[run.mesh];
            let at = (vertices.len() as u32, indices.len() as u32);
            match run.flattened {
                Some(_) => {
                    vertices.extend(run.places(mesh).map(|p| p.to_array()).collect::<Vec<_>>())
                }
                None => vertices.extend_from_slice(mesh.positions),
            }
            indices.extend_from_slice(mesh.indices.as_chunks::<3>().0.as_flattened());
            parts.push((*key, blas, size, at));
        }
        let upload = |label, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::BLAS_INPUT,
            })
        };
        let vertices = upload(
            "path trace build positions",
            bytemuck::cast_slice(&vertices),
        );
        let indices = upload("path trace build indices", bytemuck::cast_slice(&indices));
        let builds: Vec<wgpu::BlasBuildEntry<'_>> = parts
            .iter()
            .map(|(_, blas, size, at)| wgpu::BlasBuildEntry {
                blas,
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![
                    wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: &vertices,
                        first_vertex: at.0,
                        vertex_stride: 12,
                        index_buffer: Some(&indices),
                        first_index: Some(at.1),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    },
                ]),
            })
            .collect();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path trace shapes build"),
        });
        encoder.build_acceleration_structures(builds.iter(), std::iter::empty());
        queue.submit([encoder.finish()]);
        drop(builds);
        self.device
            .extend(parts.into_iter().map(|(key, blas, ..)| (key, blas)));
    }
}
