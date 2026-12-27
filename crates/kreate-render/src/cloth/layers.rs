//! What a cloth on the card needs to be kept off itself.
//!
//! How much is near how much is only known when it has been looked for, on the
//! card: there is room for so much, the card counts what there was, and
//! where that was more the frame is done again with twice the room.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use kreate_math::Aabb;
use rayon::prelude::*;
use wgpu::util::DeviceExt as _;

use super::{compute, entry, read, write, ClothInput, SIDE};

/// A tree as `Bvh` has it: its nodes, and its things in the order they are in
/// it.
#[derive(Clone, Debug)]
pub struct ClothTree {
    pub nodes: Vec<(Aabb, u32, u32)>,
    pub order: Vec<u32>,
}

/// What of a cloth is kept off what.
#[derive(Clone, Debug)]
pub struct ClothLayers {
    /// How far, metres.
    pub gap: f32,
    /// What was nearer than this at rest is beside one another in the sheet.
    pub reach: f32,
    pub edges: Vec<[u32; 2]>,
    /// How far round each vertex faces are looked for.
    pub off: Vec<f32>,
    /// Where each vertex was at rest.
    pub rest: Vec<Vec3>,
    pub faces: ClothTree,
    pub lines: ClothTree,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct Layout {
    tris: u32,
    edges: u32,
    nodes: u32,
    order: u32,
    levels: u32,
    off: u32,
    rest: u32,
    lines: u32,
    count: u32,
    edge_count: u32,
    finds: u32,
    pairs: u32,
    wrong: u32,
    reach: f32,
    pad: [u32; 2],
}

/// How many numbers there are ahead of the vertices' in the buffer of what
/// was found.
const NEAR: usize = 8;

/// The shaders.
pub(super) struct Stages {
    pub begin: wgpu::ComputePipeline,
    pub drift: wgpu::ComputePipeline,
    pub ways: wgpu::ComputePipeline,
    pub fit: wgpu::ComputePipeline,
    pub corners: wgpu::ComputePipeline,
    pub lines: wgpu::ComputePipeline,
    pub meet: wgpu::ComputePipeline,
    pub part: wgpu::ComputePipeline,
    pub forget: wgpu::ComputePipeline,
    pub settle: wgpu::ComputePipeline,
    pub count_finds: wgpu::ComputePipeline,
    pub count_pairs: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    counting: wgpu::BindGroupLayout,
}

impl Stages {
    pub fn new(device: &wgpu::Device, cloth: &wgpu::BindGroupLayout) -> Option<Self> {
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cloth layers"),
                entries,
            })
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let own = layout(&[
            entry(0, uniform, false),
            read(1),
            write(2),
            write(3),
            write(4),
            write(5),
            write(6),
        ]);
        let counting = layout(&[write(0), write(1), entry(2, uniform, false)]);
        let module = |source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("cloth layers"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let layers = module(include_str!("../shaders/cloth_layers.wgsl"));
        let count = module(include_str!("../shaders/cloth_count.wgsl"));
        let (own, counting) = (&own, &counting);
        let stage = |name| compute(device, &layers, &[Some(cloth), Some(own)], name);
        let counted = |name| compute(device, &count, &[Some(counting)], name);
        let names = [
            "begin_layers",
            "drift",
            "ways",
            "fit",
            "corners",
            "lines",
            "meet",
            "part",
            "forget",
            "settle",
        ];
        let made: Vec<_> = names.into_par_iter().map(stage).collect();
        let mut made = made.into_iter();
        Some(Self {
            begin: made.next()?,
            drift: made.next()?,
            ways: made.next()?,
            fit: made.next()?,
            corners: made.next()?,
            lines: made.next()?,
            meet: made.next()?,
            part: made.next()?,
            forget: made.next()?,
            settle: made.next()?,
            count_finds: counted("count_finds"),
            count_pairs: counted("count_pairs"),
            layout: own.clone(),
            counting: counting.clone(),
        })
    }
}

/// How much there is room for.
#[derive(Clone, Copy, Debug)]
struct Room {
    finds: u32,
    pairs: u32,
}

/// A cloth's layers on the card.
pub(super) struct Layered {
    layout: Layout,
    vertices: usize,
    room: Room,
    /// The nodes that are equally far from the root, the farthest first: the
    /// runs of them.
    pub levels: Vec<std::ops::Range<usize>>,
    sheet: wgpu::Buffer,
    boxes: wgpu::Buffer,
    /// What ended the last step on the wrong side, and what did when the
    /// frame began.
    pub wrong: wgpu::Buffer,
    pub wrong_before: wgpu::Buffer,
    roomy: Roomy,
}

/// What of it depends on how much room there is.
struct Roomy {
    found: wgpu::Buffer,
    groups: wgpu::Buffer,
    bind: wgpu::BindGroup,
    count: wgpu::BindGroup,
}

fn empty(device: &wgpu::Device, size: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cloth layers"),
        size: size.max(32) as u64,
        usage,
        mapped_at_creation: false,
    })
}

impl Layered {
    pub fn new(
        device: &wgpu::Device,
        stages: &Stages,
        input: &ClothInput,
        layers: &ClothLayers,
        moves: &wgpu::Buffer,
    ) -> Option<Self> {
        let n = input.points.len();
        let (faces, lines) = (&layers.faces, &layers.lines);
        let mut sheet: Vec<u32> = Vec::new();
        let mut put = |words: &mut dyn Iterator<Item = u32>| {
            let at = sheet.len() as u32;
            sheet.extend(words);
            at
        };
        // Both trees in one: the edges' nodes and things after the faces'.
        let (nodes_before, things_before) = (faces.nodes.len() as u32, faces.order.len() as u32);
        let mut nodes: Vec<[u32; 2]> = faces.nodes.iter().map(|(_, f, c)| [*f, *c]).collect();
        nodes.extend(lines.nodes.iter().map(|(_, first, count)| match count {
            0 => [first + nodes_before, 0],
            _ => [first + things_before, *count],
        }));
        let (order, levels) = by_level(&nodes, &[0, nodes_before as usize]);
        let rest = layers.rest.iter().flat_map(|p| p.to_array());
        let layout = Layout {
            tris: put(&mut input.tris.iter().flatten().copied()),
            edges: put(&mut layers.edges.iter().flatten().copied()),
            nodes: put(&mut nodes.iter().flatten().copied()),
            order: put(&mut faces.order.iter().chain(&lines.order).copied()),
            levels: put(&mut order.iter().copied()),
            off: put(&mut layers.off.iter().map(|f| f.to_bits())),
            rest: put(&mut rest.map(f32::to_bits)),
            lines: nodes_before,
            count: nodes.len() as u32,
            // With no edges there is no tree of them to go down.
            edge_count: if lines.nodes.is_empty() {
                0
            } else {
                layers.edges.len() as u32
            },
            wrong: (n / 2).next_power_of_two().max(4096) as u32 - 1,
            reach: layers.reach,
            ..Layout::default()
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let copied = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        let sheet = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("cloth sheet"),
            contents: bytemuck::cast_slice(&sheet),
            usage: storage,
        });
        let boxes = empty(device, (nodes.len() + n) * 32, storage);
        let remembered = (layout.wrong as usize + 1) * 8;
        let wrong = empty(device, remembered, storage | copied);
        let wrong_before = empty(device, remembered, copied);
        let room = Room {
            finds: (n * 12).max(4096) as u32,
            pairs: (n * 4).max(4096) as u32,
        };
        let roomy = Roomy::new(
            device,
            stages,
            Layout {
                finds: room.finds,
                pairs: room.pairs,
                ..layout
            },
            n,
            [&sheet, &boxes, moves, &wrong],
        )?;
        Some(Self {
            layout,
            vertices: n,
            room,
            levels,
            sheet,
            boxes,
            wrong,
            wrong_before,
            roomy,
        })
    }

    pub fn bind(&self) -> &wgpu::BindGroup {
        &self.roomy.bind
    }

    pub fn count(&self) -> &wgpu::BindGroup {
        &self.roomy.count
    }

    pub fn groups(&self) -> &wgpu::Buffer {
        &self.roomy.groups
    }

    /// Where the counts of what was found are.
    pub fn found(&self) -> &wgpu::Buffer {
        &self.roomy.found
    }

    pub fn edge_count(&self) -> u32 {
        self.layout.edge_count
    }

    pub fn remembered(&self) -> u32 {
        self.layout.wrong + 1
    }

    /// Whether there was room for so many finds and pairs. Where not, room
    /// is made: nothing when there can be none.
    pub fn had_room(
        &mut self,
        device: &wgpu::Device,
        stages: &Stages,
        moves: &wgpu::Buffer,
        [finds, pairs]: [u32; 2],
    ) -> Option<bool> {
        if finds <= self.room.finds && pairs <= self.room.pairs {
            return Some(true);
        }
        let limits = device.limits();
        let bytes = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let groups = u64::from(limits.max_compute_workgroups_per_dimension);
        // Twice what was wanted, or as much as there can be of things that
        // take so many bytes.
        let more = |had: u32, wanted: u32, size: u64| match wanted > had {
            true => {
                let most = (bytes / size).min(groups * u64::from(SIDE));
                let room = (u64::from(wanted) * 2).min(most) as u32;
                (room >= wanted).then_some(room)
            }
            false => Some(had),
        };
        self.room = Room {
            // Twice their size, for what else is in the same buffer.
            finds: more(self.room.finds, finds, 16)?,
            pairs: more(self.room.pairs, pairs, 64)?,
        };
        let layout = Layout {
            finds: self.room.finds,
            pairs: self.room.pairs,
            ..self.layout
        };
        let others = [&self.sheet, &self.boxes, moves, &self.wrong];
        self.roomy = Roomy::new(device, stages, layout, self.vertices, others)?;
        Some(false)
    }
}

impl Roomy {
    fn new(
        device: &wgpu::Device,
        stages: &Stages,
        layout: Layout,
        vertices: usize,
        [sheet, boxes, moves, wrong]: [&wgpu::Buffer; 4],
    ) -> Option<Self> {
        let limits = device.limits();
        let most = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let groups = u64::from(limits.max_compute_workgroups_per_dimension);
        let finds = (NEAR + vertices + layout.finds as usize * 2) * 4;
        let pairs = layout.pairs as usize * 64;
        let many = u64::from(layout.finds.max(layout.pairs)).div_ceil(u64::from(SIDE));
        let largest = [sheet.size(), boxes.size(), finds as u64, pairs as u64];
        if largest.iter().any(|b| *b > most) || many > groups {
            return None;
        }
        let storage = wgpu::BufferUsages::STORAGE;
        let found = empty(device, finds, storage | wgpu::BufferUsages::COPY_SRC);
        let pairs = empty(device, pairs, storage);
        let groups = empty(device, 24, storage | wgpu::BufferUsages::INDIRECT);
        let uniform = |contents: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cloth layers"),
                contents,
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        let room = uniform(bytemuck::bytes_of(&[layout.finds, layout.pairs, 0, 0]));
        let layout = uniform(bytemuck::bytes_of(&layout));
        let bind = |layout, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers
                .iter()
                .zip(0..)
                .map(|(buffer, binding)| wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cloth layers"),
                layout,
                entries: &entries,
            })
        };
        Some(Self {
            bind: bind(
                &stages.layout,
                &[&layout, sheet, boxes, &found, &pairs, moves, wrong],
            ),
            count: bind(&stages.counting, &[&found, &groups, &room]),
            found,
            groups,
        })
    }
}

/// The nodes under `roots` by how far each is from its root, the farthest
/// first, and the runs of those that are equally far.
fn by_level(nodes: &[[u32; 2]], roots: &[usize]) -> (Vec<u32>, Vec<std::ops::Range<usize>>) {
    let there = roots.iter().filter(|r| **r < nodes.len());
    let mut level: Vec<u32> = there.map(|r| *r as u32).collect();
    level.dedup();
    let mut levels: Vec<Vec<u32>> = Vec::new();
    while !level.is_empty() {
        let next = level.iter().filter_map(|n| match nodes[*n as usize] {
            [first, 0] => Some([first, first + 1]),
            _ => None,
        });
        let next = next.flatten().collect();
        levels.push(std::mem::replace(&mut level, next));
    }
    let mut order = Vec::with_capacity(nodes.len());
    let mut runs = Vec::new();
    for level in levels.iter().rev() {
        let first = order.len();
        order.extend(level);
        runs.push(first..order.len());
    }
    (order, runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_comes_after_its_parts() {
        // Two trees: one of five nodes, one that is a single leaf.
        let nodes = [[1, 0], [0, 2], [3, 0], [2, 2], [4, 1], [5, 3]];
        let (order, runs) = by_level(&nodes, &[0, 5]);
        assert_eq!(runs, [0..2, 2..4, 4..6]);
        assert_eq!(order, [3, 4, 1, 2, 0, 5]);
        // No second tree.
        let (order, _) = by_level(&nodes[..5], &[0, 5]);
        assert_eq!(order, [3, 4, 1, 2, 0]);
    }
}
