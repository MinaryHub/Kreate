//! One set of buffers for all meshes.
//!
//! A mesh is thirteen arrays, and each was a buffer of its own: a scene of
//! fifteen hundred meshes came to twenty thousand buffers. wgpu keeps a book on
//! every one of them — what it was last used for, whether what is in it was
//! ever written — and goes through it for each pass that reads it and each
//! submission. With the draws recorded only once (see [`crate::kept`]), that
//! was most of what a frame of a large scene still cost the processor.
//!
//! So the arrays are parts of a few large buffers, in blocks. A mesh's vertices
//! are at the same place in each of the four buffers of a block, so that a draw
//! only names the place, and nothing has to be set again from one mesh to the
//! next. Its other arrays are words, all of them, and lie one behind the other
//! in one part of another buffer.
//!
//! What a mesh had is free again once the mesh is gone, and so is anything that
//! was made to write into it: a [`Place`] is held by both.

use crate::cluster::Cluster;
use crate::mesh_gpu::RenderMeshCpu;
use std::borrow::Cow;
use std::num::NonZeroU64;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

/// A place begins at a multiple of this many vertices, or words: what is bound
/// as storage begins at a multiple of 256 bytes, and the smallest of these
/// arrays has four of them for each.
const GRAIN: u32 = 64;

/// How many vertices a block has: at the least, and at the most if no mesh
/// alone has more.
const VERTICES: (u32, u32) = (1 << 16, 1 << 20);

/// The same in words, of which a mesh has some seventeen a vertex.
const WORDS: (u32, u32) = (1 << 18, 1 << 23);

/// The least that is bound: a mesh with no vertices — a sketch, which is points
/// and lines and no faces — still has its arrays bound, and a binding of no
/// bytes cannot be made.
const LEAST: u64 = 16;

/// Only a test reads what is in them.
const READ: wgpu::BufferUsages = match cfg!(test) {
    true => wgpu::BufferUsages::COPY_SRC,
    false => wgpu::BufferUsages::empty(),
};

/// One array of a mesh: a part of a buffer with other meshes in it.
#[derive(Clone, Debug)]
pub struct Part {
    buffer: wgpu::Buffer,
    offset: u64,
    size: NonZeroU64,
}

impl Part {
    fn new(buffer: &wgpu::Buffer, offset: u64, size: u64) -> Self {
        Self {
            buffer: buffer.clone(),
            offset,
            size: NonZeroU64::new(size.max(LEAST)).expect("not zero"),
        }
    }

    /// The buffer it is in.
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Where in it, in bytes.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// It, and nothing of its neighbours, for a bind group.
    pub(crate) fn entry(&self, binding: u32) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.buffer,
                offset: self.offset,
                size: Some(self.size),
            }),
        }
    }

    /// Writes over it, `at` bytes in. Not past its end, where another mesh is.
    pub(crate) fn write(&self, queue: &wgpu::Queue, at: u64, bytes: &[u8]) {
        if at + bytes.len() as u64 > self.size.get() {
            tracing::error!(
                at,
                bytes = bytes.len(),
                size = self.size.get(),
                "more was to be written than a mesh's array holds; nothing was"
            );
            return;
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, self.offset + at, bytes);
        }
    }
}

/// Which parts of a block are free: in order, and no two touch.
#[derive(Debug)]
struct Room {
    size: u32,
    free: Vec<Range<u32>>,
}

impl Room {
    fn new(size: u32) -> Self {
        let all = 0..size;
        Self {
            size,
            free: Vec::from([all]),
        }
    }

    /// Takes so much of the smallest part that has as much: the large ones are
    /// for what is large.
    fn take(&mut self, length: u32) -> Option<u32> {
        let (at, _) = self
            .free
            .iter()
            .enumerate()
            .filter(|(_, part)| part.end - part.start >= length)
            .min_by_key(|(_, part)| part.end - part.start)?;
        let part = &mut self.free[at];
        let start = part.start;
        part.start += length;
        if part.start == part.end {
            self.free.remove(at);
        }
        Some(start)
    }

    fn give_back(&mut self, part: Range<u32>) {
        let at = self.free.partition_point(|free| free.start < part.start);
        let joins_before = at > 0 && self.free[at - 1].end == part.start;
        let joins_after = self.free.get(at).is_some_and(|f| f.start == part.end);
        match (joins_before, joins_after) {
            (true, true) => {
                self.free[at - 1].end = self.free[at].end;
                self.free.remove(at);
            }
            (true, false) => self.free[at - 1].end = part.end,
            (false, true) => self.free[at].start = part.start,
            (false, false) => self.free.insert(at, part),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self.free.as_slice(), [all] if all.end - all.start == self.size)
    }
}

/// A part of one of the blocks of a kind.
#[derive(Debug)]
struct Stretch {
    block: u64,
    part: Range<u32>,
}

#[derive(Debug)]
struct Block<B> {
    /// Which it is: no other has the same, now or later.
    number: u64,
    room: Room,
    buffers: B,
}

#[derive(Debug)]
struct Blocks<B> {
    /// How large one is: at the least, and at the most.
    sizes: (u32, u32),
    blocks: Vec<Block<B>>,
    made: u64,
}

impl<B: Clone> Blocks<B> {
    fn new(sizes: (u32, u32)) -> Self {
        Self {
            sizes,
            blocks: Vec::new(),
            made: 0,
        }
    }

    /// Room for so many, in a block there is or in a new one, for which `make`
    /// makes the buffers.
    fn take(&mut self, length: u32, make: impl FnOnce(u32) -> B) -> (Stretch, B) {
        let length = length.max(1).next_multiple_of(GRAIN);
        for block in &mut self.blocks {
            if let Some(start) = block.room.take(length) {
                let stretch = Stretch {
                    block: block.number,
                    part: start..start + length,
                };
                return (stretch, block.buffers.clone());
            }
        }
        // As much again as there is: a small scene takes little, and a large
        // one has few blocks.
        let there = self
            .blocks
            .iter()
            .fold(0u32, |sum, block| sum.saturating_add(block.room.size));
        let size = there.clamp(self.sizes.0, self.sizes.1).max(length);
        let mut room = Room::new(size);
        let start = room.take(length).unwrap_or(0);
        self.made += 1;
        let block = Block {
            number: self.made,
            room,
            buffers: make(size),
        };
        let taken = (
            Stretch {
                block: block.number,
                part: start..start + length,
            },
            block.buffers.clone(),
        );
        self.blocks.push(block);
        taken
    }

    /// Makes what was taken free again. A block with nothing in it goes, but
    /// for the smallest: a scene of one mesh being edited needs one each time.
    fn give_back(&mut self, stretch: &Stretch) {
        let Some(at) = self.blocks.iter().position(|b| b.number == stretch.block) else {
            return;
        };
        let room = &mut self.blocks[at].room;
        room.give_back(stretch.part.clone());
        if room.is_empty() && room.size > self.sizes.0 {
            self.blocks.swap_remove(at);
        }
    }
}

/// The buffers of a block of vertices: a mesh is at the same place in each.
#[derive(Clone, Debug)]
struct VertexBuffers {
    positions: wgpu::Buffer,
    normals: wgpu::Buffer,
    uvs: wgpu::Buffer,
    colors: wgpu::Buffer,
}

impl VertexBuffers {
    fn new(device: &wgpu::Device, vertices: u32) -> Self {
        use wgpu::BufferUsages as Usage;
        let buffer = |label, bytes_each: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: u64::from(vertices) * bytes_each,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            // STORAGE: the edge overlay reads both ends of an edge from it to
            // expand a screen-space line quad. COPY_SRC: a drag copies these to
            // a rest buffer on the GPU rather than having the CPU send them
            // again, which is the whole cost it exists to avoid.
            positions: buffer(
                "mesh positions",
                12,
                Usage::VERTEX | Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            ),
            // STORAGE as well as VERTEX: the direct solid pass fetches these as
            // a vertex attribute, and the cluster pass reads the same bytes as
            // an array because its vertex index comes from the cluster index
            // stream rather than from an index buffer.
            normals: buffer(
                "mesh normals",
                4,
                Usage::VERTEX | Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            ),
            uvs: buffer("mesh uvs", 8, Usage::VERTEX | Usage::COPY_DST | READ),
            colors: buffer(
                "mesh colours",
                4,
                Usage::VERTEX | Usage::STORAGE | Usage::COPY_DST | READ,
            ),
        }
    }
}

/// What is to be written for some meshes, and where.
///
/// Every write is a buffer of its own until the submission, and to make one
/// takes longer than to fill it. Meshes put together lie side by side for the
/// most part: what touches is written in one go.
#[derive(Default)]
struct Writes<'a>(Vec<Write<'a>>);

struct Write<'a> {
    buffer: wgpu::Buffer,
    /// All of the room there is for it, in bytes: what is left of that is
    /// written with zeroes, so that what lies behind it touches.
    room: Range<u64>,
    bytes: Cow<'a, [u8]>,
}

impl<'a> Writes<'a> {
    fn add(&mut self, buffer: &wgpu::Buffer, room: Range<u64>, bytes: impl Into<Cow<'a, [u8]>>) {
        self.0.push(Write {
            buffer: buffer.clone(),
            room,
            bytes: bytes.into(),
        });
    }

    /// Those that touch, together.
    fn runs(&mut self) -> impl Iterator<Item = &[Write<'a>]> {
        self.0
            .sort_unstable_by(|a, b| (&a.buffer, a.room.start).cmp(&(&b.buffer, b.room.start)));
        self.0
            .chunk_by(|a, b| a.buffer == b.buffer && a.room.end == b.room.start)
    }

    fn send(mut self, queue: &wgpu::Queue) {
        for run in self.runs() {
            let [first, .., last] = run else {
                let [one] = run else { continue };
                one.send(queue);
                continue;
            };
            let all = first.room.start..last.room.end;
            let Some(size) = NonZeroU64::new(all.end - all.start) else {
                continue;
            };
            let Some(mut view) = queue.write_buffer_with(&first.buffer, all.start, size) else {
                continue;
            };
            let mut rest = view.slice(..);
            for write in run {
                let (room, behind) = rest.split_at((write.room.end - write.room.start) as usize);
                let (mut bytes, mut left) = room.split_at(write.bytes.len());
                bytes.copy_from_slice(&write.bytes);
                left.fill(0);
                rest = behind;
            }
        }
    }
}

impl Write<'_> {
    fn send(&self, queue: &wgpu::Queue) {
        if !self.bytes.is_empty() {
            queue.write_buffer(&self.buffer, self.room.start, &self.bytes);
        }
    }
}

/// Where every mesh of a viewport's is.
#[derive(Debug)]
pub(crate) struct MeshStore {
    vertices: Mutex<Blocks<VertexBuffers>>,
    words: Mutex<Blocks<wgpu::Buffer>>,
}

/// What one mesh has of the store, and gives back when it is dropped.
///
/// Held by the mesh, and by whatever has a bind group that writes into it: a
/// drag's last dispatch must not end up in the mesh that came after.
#[derive(Debug)]
pub(crate) struct Place {
    store: Arc<MeshStore>,
    vertices: Stretch,
    words: Stretch,
}

impl Drop for Place {
    fn drop(&mut self) {
        locked(&self.store.vertices).give_back(&self.vertices);
        locked(&self.store.words).give_back(&self.words);
    }
}

fn locked<T>(what: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A mesh's arrays, on the device.
#[derive(Debug)]
pub(crate) struct Arrays {
    pub positions: Part,
    pub normals: Part,
    pub uvs: Part,
    pub colors: Part,
    pub indices: Part,
    pub tri_to_face: Part,
    pub vert_to_render: Part,
    pub vert_flags: Part,
    pub face_flags: Part,
    pub edge_verts: Part,
    pub edge_flags: Part,
    /// The cluster records and their indices, of a mesh that has them.
    pub clusters: Option<(Part, Part)>,
    /// Where its vertices begin in the buffers they are in: what a draw adds to
    /// each index.
    pub first_vertex: u32,
    /// Where its indices begin in theirs.
    pub first_index: u32,
    pub place: Arc<Place>,
}

impl MeshStore {
    pub fn new() -> Self {
        Self {
            vertices: Mutex::new(Blocks::new(VERTICES)),
            words: Mutex::new(Blocks::new(WORDS)),
        }
    }

    /// Finds places for meshes and writes them there.
    pub fn put(
        self: &Arc<Self>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &[&RenderMeshCpu],
    ) -> Vec<Arrays> {
        let mut writes = Writes::default();
        let all = meshes
            .iter()
            .map(|cpu| self.place(device, cpu, &mut writes))
            .collect();
        writes.send(queue);
        all
    }

    /// Finds a place for one, and has it written there.
    fn place<'a>(
        self: &Arc<Self>,
        device: &wgpu::Device,
        cpu: &'a RenderMeshCpu,
        writes: &mut Writes<'a>,
    ) -> Arrays {
        let count = cpu.positions.len();
        let (vertices, buffers) =
            locked(&self.vertices).take(count as u32, |size| VertexBuffers::new(device, size));
        let Range { start, end } = vertices.part;
        let mut part = |buffer: &wgpu::Buffer, bytes_each: u64, bytes: Cow<'a, [u8]>| {
            let size = count as u64 * bytes_each;
            debug_assert_eq!(bytes.len() as u64, size, "one for each vertex");
            let room = u64::from(start) * bytes_each..u64::from(end) * bytes_each;
            let part = Part::new(buffer, room.start, size);
            writes.add(buffer, room, bytes);
            part
        };
        let positions = part(
            &buffers.positions,
            12,
            bytemuck::cast_slice(&cpu.positions).into(),
        );
        let normals = part(
            &buffers.normals,
            4,
            bytemuck::cast_slice(&cpu.normals).into(),
        );
        let uvs = part(&buffers.uvs, 8, bytemuck::cast_slice(&cpu.uvs).into());
        let colors = if cpu.colors.len() == count {
            bytemuck::cast_slice(&cpu.colors).into()
        } else {
            // White for every vertex when the mesh has no colours, so the
            // passes that read them need not ask.
            vec![u8::MAX; count * 4].into()
        };
        let colors = part(&buffers.colors, 4, colors);

        // Whatever the caller decided with `RenderMeshCpu::with_clusters`. Not
        // baked here, because the bake costs a second copy of the whole index
        // stream and the path that reads it is off by default.
        let (records, record_indices): (&[Cluster], &[u32]) = match &cpu.clusters {
            Some(baked) => (&baked.clusters, &baked.indices),
            None => (&[], &[]),
        };
        // INDEX and STORAGE both for the first: the id pass draws faces
        // *non-indexed* and reads it as an array, because `vertex_index` in an
        // indexed draw is the vertex fetched from the index buffer and says
        // nothing about which triangle is being drawn — and WebGPU has no
        // portable primitive index.
        //
        // The edge list is authored against render vertices and changes only
        // when topology does; the flags change on selection alone, and are
        // written over by themselves.
        let words: [&'a [u8]; 9] = [
            bytemuck::cast_slice(&cpu.indices),
            bytemuck::cast_slice(&cpu.tri_to_face),
            bytemuck::cast_slice(&cpu.vert_to_render),
            bytemuck::cast_slice(&cpu.vert_flags),
            bytemuck::cast_slice(&cpu.face_flags),
            bytemuck::cast_slice(&cpu.edge_verts),
            bytemuck::cast_slice(&cpu.edge_flags),
            bytemuck::cast_slice(records),
            bytemuck::cast_slice(record_indices),
        ];
        let (starts, total) = one_behind_the_other(words.map(<[u8]>::len));
        let (stretch, buffer) = locked(&self.words).take(total, |size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh words"),
                size: u64::from(size) * 4,
                usage: wgpu::BufferUsages::INDEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | READ,
                mapped_at_creation: false,
            })
        });
        let first_word = stretch.part.start;
        let mut parts = words.iter().enumerate().map(|(i, bytes)| {
            let start = starts[i];
            let end = starts.get(i + 1).copied().unwrap_or(total);
            let room = u64::from(first_word + start) * 4..u64::from(first_word + end) * 4;
            let part = Part::new(&buffer, room.start, bytes.len() as u64);
            writes.add(&buffer, room, *bytes);
            part
        });
        let mut next = || parts.next().expect("nine of them");
        let (indices, tri_to_face, vert_to_render) = (next(), next(), next());
        let (vert_flags, face_flags) = (next(), next());
        let (edge_verts, edge_flags) = (next(), next());
        let clusters = (next(), next());
        Arrays {
            positions,
            normals,
            uvs,
            colors,
            indices,
            tri_to_face,
            vert_to_render,
            vert_flags,
            face_flags,
            edge_verts,
            edge_flags,
            clusters: (!records.is_empty()).then_some(clusters),
            first_vertex: start,
            first_index: first_word,
            place: Arc::new(Place {
                store: self.clone(),
                vertices,
                words: stretch,
            }),
        }
    }

    /// How many buffers there are, and how many places in them are taken.
    #[cfg(test)]
    fn holds(&self) -> (usize, bool) {
        let vertices = locked(&self.vertices);
        let words = locked(&self.words);
        (
            vertices.blocks.len() * 4 + words.blocks.len(),
            vertices.blocks.iter().all(|b| b.room.is_empty())
                && words.blocks.iter().all(|b| b.room.is_empty()),
        )
    }
}

/// Where arrays of so many bytes begin, in words, each at a place of its own
/// however little it has; and how many words they take together.
fn one_behind_the_other<const N: usize>(bytes: [usize; N]) -> ([u32; N], u32) {
    let mut total = 0;
    let starts = bytes.map(|bytes| {
        let start = total;
        total += (bytes.div_ceil(4).max(1) as u32).next_multiple_of(GRAIN);
        start
    });
    (starts, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_given_back_joins_what_was_free_beside_it() {
        let mut room = Room::new(640);
        let [a, b, c] = [64, 128, 64].map(|n| room.take(n).unwrap());
        assert_eq!((a, b, c), (0, 64, 192));
        assert!(!room.is_empty());
        room.give_back(a..64);
        room.give_back(c..256);
        assert_eq!(room.free, [0..64, 192..640]);
        room.give_back(b..192);
        assert!(room.is_empty());
        assert_eq!(room.free, vec![0..640]);
        // And in every other order.
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 1, 0]] {
            let taken = [64, 128, 64].map(|n| {
                let start = room.take(n).unwrap();
                start..start + n
            });
            for i in order {
                let part: &Range<u32> = &taken[i];
                room.give_back(part.clone());
            }
            assert!(room.is_empty(), "{order:?}: {:?}", room.free);
        }
    }

    #[test]
    fn a_small_thing_goes_where_only_a_small_thing_fits() {
        let mut room = Room::new(1024);
        let all: Vec<u32> = (0..4).map(|_| room.take(256).unwrap()).collect();
        assert_eq!(room.take(64), None);
        room.give_back(all[0]..256);
        room.give_back(all[2]..576);
        // Free: 256 at the front, and 64 in the middle.
        assert_eq!(room.take(64), Some(512));
        assert_eq!(room.take(256), Some(0));
        assert_eq!(room.take(1), None);
    }

    #[test]
    fn a_block_goes_when_nothing_is_in_it() {
        let mut blocks: Blocks<u32> = Blocks::new((128, 512));
        // `make` is told how large it is to be.
        let (first, size) = blocks.take(100, |size| size);
        assert_eq!((first.part.clone(), size), (0..128, 128));
        // As much again as there is.
        let (second, size) = blocks.take(1, |size| size);
        assert_eq!((second.part.clone(), size), (0..64, 128));
        let (third, size) = blocks.take(128, |size| size);
        assert_eq!((third.part.clone(), size), (0..128, 256));
        // One that needs more has a block just for it.
        let (large, size) = blocks.take(1000, |size| size);
        assert_eq!((large.part.clone(), size), (0..1024, 1024));
        assert_eq!(blocks.blocks.len(), 4);
        blocks.give_back(&large);
        blocks.give_back(&third);
        assert_eq!(blocks.blocks.len(), 2, "the larger two are gone");
        blocks.give_back(&first);
        blocks.give_back(&second);
        assert_eq!(blocks.blocks.len(), 2, "the small ones stay");
        assert!(blocks.blocks.iter().all(|b| b.room.is_empty()));
        // Given back once more, to a block that is gone: nothing happens.
        blocks.give_back(&large);
    }

    #[test]
    fn arrays_lie_apart_and_none_is_left_out() {
        let (starts, total) = one_behind_the_other([0, 4, 256, 260, 0]);
        assert_eq!(starts, [0, 64, 128, 192, 320]);
        assert_eq!(total, 384);
        assert!(starts.iter().all(|s| s * 4 % 256 == 0));
    }

    fn device() -> Option<crate::Gpu> {
        let opts = crate::GpuOptions::default();
        let instance = crate::Gpu::create_instance(&opts);
        pollster::block_on(crate::Gpu::new(instance, &opts, None)).ok()
    }

    #[test]
    fn many_meshes_are_in_few_buffers_and_leave_nothing_behind() {
        let Some(gpu) = device() else { return };
        let store = Arc::new(MeshStore::new());
        let cube = RenderMeshCpu::extract(&kreate_mesh::primitives::cube(1.0));
        let mut all: Vec<Arrays> = (0..1000)
            .flat_map(|_| store.put(&gpu.device, &gpu.queue, &[&cube]))
            .collect();
        all.extend(store.put(&gpu.device, &gpu.queue, &[&cube; 1000]));
        let (buffers, _) = store.holds();
        assert!(buffers <= 20, "{buffers} buffers for 2,000 cubes");
        // No two in one place.
        let mut places: Vec<_> = all
            .iter()
            .map(|a| (number(&a.positions), a.first_vertex, a.first_index))
            .collect();
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), all.len());
        // One of them held on to by something else.
        let held = all[1000].place.clone();
        drop(all);
        assert!(!store.holds().1, "given back while it was still in use");
        drop(held);
        let (buffers, empty) = store.holds();
        assert!(empty);
        assert!(buffers <= 10, "{buffers} buffers for nothing");
    }

    fn number(part: &Part) -> u64 {
        crate::kept::number_of(part.buffer())
    }

    /// What is in some parts of a mesh's, all read in one go.
    fn read_back(gpu: &crate::Gpu, parts: &[&Part]) -> Vec<Vec<u8>> {
        let size: u64 = parts.iter().map(|p| p.size.get()).sum();
        let back = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let mut at = 0;
        for part in parts {
            let size = part.size.get();
            encoder.copy_buffer_to_buffer(part.buffer(), part.offset(), &back, at, size);
            at += size;
        }
        gpu.queue.submit([encoder.finish()]);
        crate::wait::mapped(&gpu.device, &back, size).expect("mapped");
        let all = back.slice(..).get_mapped_range().to_vec();
        let mut rest = &all[..];
        parts
            .iter()
            .map(|p| {
                let (now, later) = rest.split_at(p.size.get() as usize);
                rest = later;
                now.to_vec()
            })
            .collect()
    }

    /// Written together, whole neighbours at a time, each mesh still has its
    /// own arrays where it is told they are — also where the room is in
    /// pieces, left by meshes that are gone.
    #[test]
    fn meshes_put_together_have_what_each_would_have_alone() {
        let Some(gpu) = device() else { return };
        let store = Arc::new(MeshStore::new());
        let read = |mesh: kreate_mesh::MeshData| RenderMeshCpu::extract(&mesh);
        let cube = read(kreate_mesh::primitives::cube(1.0));
        let grid = read(kreate_mesh::primitives::grid(9.0, 9, 9));
        let mut painted = read(kreate_mesh::primitives::cube(2.0));
        painted.colors = (0..painted.positions.len() as u32).collect();
        let baked = read(kreate_mesh::primitives::grid(9.0, 9, 9)).with_clusters();
        let empty = read(kreate_mesh::MeshData::empty());
        let mut before: Vec<_> = (0..40)
            .flat_map(|i| {
                let one = [&cube, &grid][i % 2];
                store.put(&gpu.device, &gpu.queue, &[one])
            })
            .collect();
        let mut i = 0;
        before.retain(|_| {
            i += 1;
            i % 3 != 0
        });
        let meshes = [&grid, &cube, &empty, &painted, &baked, &cube, &grid, &grid];
        let put = store.put(&gpu.device, &gpu.queue, &meshes);
        assert_eq!(put.len(), meshes.len());
        for (arrays, cpu) in put.iter().zip(meshes) {
            let white = vec![u32::MAX; cpu.positions.len()];
            let colors = match cpu.colors.len() == cpu.positions.len() {
                true => &cpu.colors,
                false => &white,
            };
            let mut parts: Vec<(&Part, &[u8])> = vec![
                (&arrays.positions, bytemuck::cast_slice(&cpu.positions)),
                (&arrays.normals, bytemuck::cast_slice(&cpu.normals)),
                (&arrays.uvs, bytemuck::cast_slice(&cpu.uvs)),
                (&arrays.colors, bytemuck::cast_slice(colors)),
                (&arrays.indices, bytemuck::cast_slice(&cpu.indices)),
                (&arrays.tri_to_face, bytemuck::cast_slice(&cpu.tri_to_face)),
                (
                    &arrays.vert_to_render,
                    bytemuck::cast_slice(&cpu.vert_to_render),
                ),
                (&arrays.vert_flags, bytemuck::cast_slice(&cpu.vert_flags)),
                (&arrays.face_flags, bytemuck::cast_slice(&cpu.face_flags)),
                (&arrays.edge_verts, bytemuck::cast_slice(&cpu.edge_verts)),
                (&arrays.edge_flags, bytemuck::cast_slice(&cpu.edge_flags)),
            ];
            if let (Some((records, indices)), Some(baked)) = (&arrays.clusters, &cpu.clusters) {
                parts.push((records, bytemuck::cast_slice(&baked.clusters)));
                parts.push((indices, bytemuck::cast_slice(&baked.indices)));
            }
            let there = read_back(&gpu, &parts.iter().map(|(p, _)| *p).collect::<Vec<_>>());
            for (i, (there, (_, bytes))) in there.iter().zip(&parts).enumerate() {
                assert_eq!(&there[..bytes.len()], *bytes, "array {i}");
            }
        }
    }
}
