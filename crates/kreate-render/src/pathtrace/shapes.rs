//! The scene's shapes in the device's memory.
//!
//! They stay there from one scene to the next. Where the shapes of the next
//! are as long as the ones before them, only what is another shape is written
//! again: nothing for a thing that moved, one mesh for one that was bent.

use std::collections::HashMap;

use kreate_math::Aabb;
use wgpu::util::DeviceExt;

use super::layout::{store, Run, Shape, Stored};
use super::PtMesh;

pub(super) struct Shapes {
    pub runs: Vec<Run>,
    /// The box each is in, where it is stored.
    pub boxes: Vec<Aabb>,
    pub positions: wgpu::Buffer,
    pub normals: wgpu::Buffer,
    pub uvs: wgpu::Buffer,
    pub colors: wgpu::Buffer,
    pub triangles: wgpu::Buffer,
    /// The flattened ones' own space: see [`Stored::local`].
    pub local: wgpu::Buffer,
}

impl Shapes {
    /// Puts `runs` — the shapes of `meshes` — where the shader reads them,
    /// over the ones `before` if they fit.
    pub(super) fn put(
        before: Option<Shapes>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        runs: Vec<Run>,
        meshes: &[PtMesh<'_>],
    ) -> Self {
        let boxes = {
            let known: HashMap<&Shape, Aabb> = before
                .iter()
                .flat_map(|b| b.runs.iter().map(|r| &r.shape).zip(b.boxes.iter().copied()))
                .filter(|(s, _)| s.is_still(s))
                .collect();
            runs.iter()
                .map(|r| {
                    known
                        .get(&r.shape)
                        .copied()
                        .unwrap_or_else(|| r.bounds(&meshes[r.mesh]))
                })
                .collect()
        };
        let fits = |b: &Shapes| {
            b.runs.len() == runs.len() && runs.iter().zip(&b.runs).all(|(r, b)| r.lies_where(b))
        };
        match before.filter(fits) {
            Some(before) => {
                for (run, was) in runs.iter().zip(&before.runs) {
                    if !run.shape.is_still(&was.shape) {
                        before.write(queue, run, &store(&[run], meshes));
                    }
                }
                Self {
                    runs,
                    boxes,
                    ..before
                }
            }
            None => {
                let all = store(&runs.iter().collect::<Vec<_>>(), meshes);
                Self::new(device, runs, boxes, &all)
            }
        }
    }

    fn new(device: &wgpu::Device, runs: Vec<Run>, boxes: Vec<Aabb>, all: &Stored) -> Self {
        Self {
            runs,
            boxes,
            positions: buffer(device, "path trace positions", &all.positions),
            normals: buffer(device, "path trace normals", &all.normals),
            uvs: buffer(device, "path trace uvs", &all.uvs),
            colors: buffer(device, "path trace colours", &all.colors),
            triangles: buffer(device, "path trace triangles", &all.triangles),
            local: buffer(device, "path trace local", &all.local),
        }
    }

    /// Writes one shape over the one that lay where it does.
    fn write(&self, queue: &wgpu::Queue, run: &Run, one: &Stored) {
        let (v, t) = (u64::from(run.first_vertex), u64::from(run.first_triangle));
        queue.write_buffer(
            &self.positions,
            v * 16,
            bytemuck::cast_slice(&one.positions),
        );
        queue.write_buffer(&self.normals, v * 16, bytemuck::cast_slice(&one.normals));
        queue.write_buffer(&self.uvs, v * 8, bytemuck::cast_slice(&one.uvs));
        queue.write_buffer(&self.colors, v * 4, bytemuck::cast_slice(&one.colors));
        queue.write_buffer(
            &self.triangles,
            t * 16,
            bytemuck::cast_slice(&one.triangles),
        );
        queue.write_buffer(&self.local, v * 32, bytemuck::cast_slice(&one.local));
    }
}

/// `data` as the shader's to read, and writable; a few zeroes for nothing,
/// which cannot be bound.
pub(super) fn buffer<T: bytemuck::Pod>(
    device: &wgpu::Device,
    label: &str,
    data: &[T],
) -> wgpu::Buffer {
    let bytes: &[u8] = bytemuck::cast_slice(data);
    // Of nothing, room for one all the same: a shader's array has at least
    // that, and a scene with no mesh in it is one of the sky alone.
    let none = vec![0; size_of::<T>().max(64).next_multiple_of(16)];
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: if bytes.is_empty() { &none } else { bytes },
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    })
}
