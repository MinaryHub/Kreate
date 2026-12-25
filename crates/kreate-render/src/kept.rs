//! Draws recorded once and played again, frame after frame.
//!
//! A draw is a handful of calls, and wgpu checks and tracks every one of them
//! each time it is recorded: about five microseconds a draw, and a scene of
//! fifteen hundred things is drawn into four shadow maps, the depth and the
//! picture. That was most of what the processor did for a frame, and more than
//! the card did. But what is drawn is the same from one frame to the next
//! while only the camera moves — or a thing does, since where things are is in
//! a buffer the draws point into. So they are recorded into render bundles,
//! which are checked when they are made and cost a third to play, a group of
//! draws in each; and a group is recorded again when something in it is not
//! what it was.
//!
//! What comes into the picture has to be recorded, and a camera brings things
//! into it every frame. But a small thing out of the picture costs next to
//! nothing drawn there, and shows nothing: so those are recorded with the rest
//! of their group while most of it is seen, and a moving camera settles into
//! recording nothing.

use crate::mesh_store::{Arrays, Part};
use crate::shadow::Mark;
use std::ops::Range;

/// How many draws are in a group at the least. Fewer, and what a bundle costs
/// by itself is more than it saves.
const GROUP: usize = 64;

/// How many groups there are at the most, or a few more. Each bundle holds a
/// table as long as the device has buffers, so groups of a fixed size would
/// take memory by the square of the scene's.
const GROUPS: usize = 8;

/// The triangles of a thing small enough to draw where nobody sees it.
const LIGHT: u32 = 2048;

/// A draw a pass may play.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Candidate {
    /// Its place among the frame's draws.
    pub at: u32,
    /// Another number when what is recorded for it is another thing.
    pub mark: u64,
    /// Whether it has to be drawn. One that does not is out of the picture,
    /// and drawing it changes nothing.
    pub needed: bool,
    pub triangles: u32,
}

/// What a pass draws into, beside a depth: a bundle is made for that.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Formats<'a> {
    pub label: &'a str,
    pub colors: &'a [Option<wgpu::TextureFormat>],
}

/// Where draws are recorded: straight into a pass, or into a bundle. What they
/// are drawn with has to be there for `'a`.
///
/// Nothing is set that is already: meshes share their buffers, so from one draw
/// to the next there is mostly only where the object is to be set.
pub(crate) struct Recorder<'r, 'p, 'a> {
    to: To<'r, 'p, 'a>,
    pipeline: Option<&'a wgpu::RenderPipeline>,
    /// Those bound without an offset.
    groups: [Option<&'a wgpu::BindGroup>; 4],
    vertices: [Option<&'a wgpu::Buffer>; 4],
    indices: Option<&'a wgpu::Buffer>,
}

enum To<'r, 'p, 'a> {
    Pass(&'r mut wgpu::RenderPass<'p>),
    Bundle(&'r mut wgpu::RenderBundleEncoder<'a>),
}

/// The same call on either.
macro_rules! either {
    ($to:expr, $r:ident => $call:expr) => {
        match $to {
            To::Pass($r) => $call,
            To::Bundle($r) => $call,
        }
    };
}

impl<'r, 'p, 'a> Recorder<'r, 'p, 'a> {
    /// Into a pass of which nothing is known, so everything is set once.
    pub fn pass(pass: &'r mut wgpu::RenderPass<'p>) -> Self {
        Self::new(To::Pass(pass))
    }

    fn bundle(bundle: &'r mut wgpu::RenderBundleEncoder<'a>) -> Self {
        Self::new(To::Bundle(bundle))
    }

    fn new(to: To<'r, 'p, 'a>) -> Self {
        Self {
            to,
            pipeline: None,
            groups: [None; 4],
            vertices: [None; 4],
            indices: None,
        }
    }

    pub fn set_pipeline(&mut self, pipeline: &'a wgpu::RenderPipeline) {
        if self.pipeline.replace(pipeline) != Some(pipeline) {
            either!(&mut self.to, r => r.set_pipeline(pipeline));
        }
    }

    pub fn set_bind_group(&mut self, index: u32, group: &'a wgpu::BindGroup, offsets: &[u32]) {
        if let Some(last) = self.groups.get_mut(index as usize) {
            let set = offsets.is_empty().then_some(group);
            if std::mem::replace(last, set) == set && set.is_some() {
                return;
            }
        }
        either!(&mut self.to, r => r.set_bind_group(index, group, offsets));
    }

    /// What the vertices are read from, slot by slot: arrays of one mesh.
    pub fn set_vertices(&mut self, arrays: &[&'a Part]) {
        for (slot, (array, last)) in arrays.iter().zip(&mut self.vertices).enumerate() {
            let buffer = array.buffer();
            if last.replace(buffer) != Some(buffer) {
                either!(&mut self.to, r => r.set_vertex_buffer(slot as u32, buffer.slice(..)));
            }
        }
    }

    pub fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
        either!(&mut self.to, r => r.draw(vertices, instances));
    }

    /// Draws triangles of the mesh whose arrays these are: its corners, by
    /// their numbers in its own index array.
    pub fn draw_corners(&mut self, mesh: &'a Arrays, corners: Range<u32>, instances: Range<u32>) {
        const FOUR_BYTES: wgpu::IndexFormat = wgpu::IndexFormat::Uint32;
        let buffer = mesh.indices.buffer();
        if self.indices.replace(buffer) != Some(buffer) {
            either!(&mut self.to, r => r.set_index_buffer(buffer.slice(..), FOUR_BYTES));
        }
        let first = mesh.first_index;
        let corners = first + corners.start..first + corners.end;
        let vertex = mesh.first_vertex as i32;
        either!(&mut self.to, r => r.draw_indexed(corners, vertex, instances));
    }
}

/// Records the draws numbered so, and everything they are drawn with: a
/// bundle has nothing set but what was set in it.
pub(crate) type Record<'a> = dyn Fn(&mut Recorder<'_, '_, 'a>, &[u32]) + 'a;

/// A closure as a [`Record`], which it cannot be told to be where it is
/// written.
pub(crate) fn recording<'a, F>(record: F) -> F
where
    F: Fn(&mut Recorder<'_, '_, 'a>, &[u32]) + 'a,
{
    record
}

/// One pass's draws, kept.
#[derive(Debug)]
pub(crate) struct Kept {
    groups: Vec<Group>,
    /// How many draws are in each.
    size: usize,
    /// How many frames ago it was last played.
    idle: u32,
    /// How many draws were recorded since the frame began.
    recorded: usize,
}

#[derive(Debug, Default)]
struct Group {
    /// What all of its draws are drawn with, as a number.
    common: u64,
    /// What is in the bundle: each draw's place and mark, in order.
    held: Vec<(u32, u64)>,
    bundle: Option<wgpu::RenderBundle>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            size: 0,
            idle: u32::MAX,
            recorded: 0,
        }
    }
}

impl Kept {
    /// Says that another frame begins. What the last one did not play is let
    /// go, and with it the buffers of whatever has been deleted since.
    pub fn next_frame(&mut self) {
        self.recorded = 0;
        self.idle = self.idle.saturating_add(1);
        if self.idle > 1 {
            self.groups = Vec::new();
        }
    }

    /// How many draws were recorded since the frame began.
    pub fn recorded(&self) -> usize {
        self.recorded
    }

    /// Draws what is needed of `candidates` into `pass`, which come in the
    /// order they are drawn in, up or down the frame's `draws`.
    ///
    /// `common` is what they are all drawn with, as a number: every pipeline
    /// and bind group `record` sets that is not of a draw's own.
    ///
    /// Leaves the pass with no pipeline and nothing bound.
    #[allow(clippy::too_many_arguments)]
    pub fn play<'a>(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        into: Formats<'_>,
        common: Mark,
        draws: usize,
        candidates: &[Candidate],
        record: &Record<'a>,
    ) {
        // What is played once is not worth keeping: a picture taken, a lamp's
        // map that stays right however the camera moves.
        let again = self.idle <= 1;
        self.idle = 0;
        if !again {
            let needed: Vec<u32> = candidates
                .iter()
                .filter(|c| c.needed)
                .map(|c| c.at)
                .collect();
            self.recorded += needed.len();
            if !needed.is_empty() {
                record(&mut Recorder::pass(pass), &needed);
            }
            return;
        }
        let size = draws.div_ceil(GROUPS).next_power_of_two().max(GROUP);
        if size != self.size {
            self.size = size;
            self.groups.clear();
        }
        self.groups
            .resize_with(draws.div_ceil(size), Group::default);
        let mut order = Vec::with_capacity(self.groups.len());
        let of = |c: &Candidate| c.at as usize / size;
        let mut there = vec![false; self.groups.len()];
        for these in candidates.chunk_by(|a, b| of(a) == of(b)) {
            let number = of(&these[0]);
            there[number] = true;
            // Nothing of it is seen: not drawn, and kept for when it is.
            if !these.iter().any(|c| c.needed) {
                continue;
            }
            let group = &mut self.groups[number];
            if !group.serves(common, these) {
                self.recorded += group.record(device, into, common, these, record);
            }
            order.push(number);
        }
        for (group, there) in self.groups.iter_mut().zip(there) {
            if !there {
                *group = Group::default();
            }
        }
        pass.execute_bundles(
            order
                .iter()
                .filter_map(|number| self.groups[*number].bundle.as_ref()),
        );
    }
}

impl Group {
    /// Whether the bundle there is draws all it has to, nothing that is not
    /// what it was, and not much more.
    fn serves(&self, common: Mark, these: &[Candidate]) -> bool {
        if self.common != common.get() {
            return false;
        }
        let mut held = self.held.iter().peekable();
        let mut played = Played::default();
        for c in these {
            match held.next_if(|(at, _)| *at == c.at) {
                Some((_, mark)) if *mark != c.mark => return false,
                Some(_) => played.add(c),
                None if c.needed => return false,
                None => {}
            }
        }
        // One left over is of a draw that is not there any more.
        held.peek().is_none() && played.worth_it()
    }

    /// Makes the bundle again. Returns how many draws are in it.
    fn record<'a>(
        &mut self,
        device: &wgpu::Device,
        into: Formats<'_>,
        common: Mark,
        these: &[Candidate],
        record: &Record<'a>,
    ) -> usize {
        // What is small comes along, seen or not, if that is worth it.
        let along = |c: &&Candidate| c.needed || c.triangles <= LIGHT;
        let mut played = Played::default();
        these.iter().filter(along).for_each(|c| played.add(c));
        let all = played.worth_it();
        self.held = these
            .iter()
            .filter(|c| c.needed || all && along(c))
            .map(|c| (c.at, c.mark))
            .collect();
        self.common = common.get();
        if self.held.is_empty() {
            self.bundle = None;
            return 0;
        }
        let mut encoder =
            device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some(into.label),
                color_formats: into.colors,
                depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                    format: crate::gpu::DEPTH_FORMAT,
                    depth_read_only: false,
                    // There is none.
                    stencil_read_only: true,
                }),
                sample_count: 1,
                multiview: None,
            });
        let which: Vec<u32> = self.held.iter().map(|(at, _)| *at).collect();
        record(&mut Recorder::bundle(&mut encoder), &which);
        self.bundle = Some(encoder.finish(&wgpu::RenderBundleDescriptor {
            label: Some(into.label),
        }));
        which.len()
    }
}

/// What a bundle draws, of what is seen and beside it.
#[derive(Default)]
struct Played {
    needed: usize,
    beside: usize,
    /// The triangles of what is beside.
    triangles: u64,
}

impl Played {
    fn add(&mut self, c: &Candidate) {
        if c.needed {
            self.needed += 1;
        } else {
            self.beside += 1;
            self.triangles += u64::from(c.triangles);
        }
    }

    /// Whether playing it all is less than recording what is seen: no more
    /// draws beside than twice that, and no large thing among them.
    fn worth_it(&self) -> bool {
        self.beside <= self.needed * 2 + GROUP / 4 && self.triangles <= 64 * u64::from(LIGHT)
    }
}

/// The number of a pipeline, a bind group or a buffer, which no other of its
/// kind has, now or later.
pub(crate) fn number_of(thing: &impl std::hash::Hash) -> u64 {
    let mut mark = Mark::default();
    thing.hash(&mut mark);
    mark.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(held: &[(u32, u64)]) -> Group {
        Group {
            common: Mark::default().get(),
            held: held.to_vec(),
            bundle: None,
        }
    }

    fn some(list: &[(u32, u64, bool)]) -> Vec<Candidate> {
        list.iter()
            .map(|&(at, mark, needed)| Candidate {
                at,
                mark,
                needed,
                triangles: 12,
            })
            .collect()
    }

    #[test]
    fn a_bundle_serves_while_it_has_what_is_needed_and_nothing_stale() {
        let kept = group(&[(0, 7), (2, 8), (3, 9)]);
        let serves = |list: &[(u32, u64, bool)]| kept.serves(Mark::default(), &some(list));
        let same = [(0, 7, true), (2, 8, true), (3, 9, true)];
        assert!(serves(&same));
        // One went out of the picture: still served.
        assert!(serves(&[(0, 7, true), (2, 8, false), (3, 9, true)]));
        // One out of the picture that was never recorded is not missed.
        assert!(serves(&[
            (0, 7, true),
            (1, 5, false),
            (2, 8, true),
            (3, 9, true)
        ]));
        // One came into it.
        assert!(!serves(&[
            (0, 7, true),
            (1, 5, true),
            (2, 8, true),
            (3, 9, true)
        ]));
        // One is another thing now, seen or not.
        assert!(!serves(&[(0, 7, true), (2, 4, true), (3, 9, true)]));
        assert!(!serves(&[(0, 7, true), (2, 4, false), (3, 9, true)]));
        // One is gone, from the middle and from the end.
        assert!(!serves(&[(0, 7, true), (3, 9, true)]));
        assert!(!serves(&[(0, 7, true), (2, 8, true)]));
        // All are drawn with something else.
        assert!(!kept.serves(Mark::default().and(1), &some(&same)));
    }

    #[test]
    fn a_bundle_is_not_kept_for_things_nobody_sees() {
        let many: Vec<(u32, u64)> = (0..64).map(|i| (i, 1)).collect();
        let kept = group(&many);
        let seen = |count: u32| {
            let list: Vec<_> = (0..64).map(|i| (i, 1, i < count)).collect();
            kept.serves(Mark::default(), &some(&list))
        };
        assert!(seen(64));
        assert!(seen(30));
        assert!(!seen(8), "seven draws of eight are of what is not seen");
        // Nor for a large one, however few they are.
        let mut list = some(&(0..64).map(|i| (i, 1, i > 0)).collect::<Vec<_>>());
        assert!(kept.serves(Mark::default(), &list));
        list[0].triangles = 1_000_000;
        assert!(!kept.serves(Mark::default(), &list));
    }

    #[test]
    fn it_works_down_the_list_as_well_as_up() {
        // The lit pass draws from the last to the first.
        let kept = group(&[(9, 1), (5, 2), (4, 3)]);
        let down = some(&[(9, 1, true), (7, 6, false), (5, 2, true), (4, 3, false)]);
        assert!(kept.serves(Mark::default(), &down));
        let wants = some(&[(9, 1, true), (7, 6, true), (5, 2, true), (4, 3, false)]);
        assert!(!kept.serves(Mark::default(), &wants));
    }

    #[test]
    fn what_was_not_played_is_let_go() {
        let mut kept = Kept {
            groups: vec![group(&[(0, 1)])],
            size: GROUP,
            idle: 0,
            recorded: 0,
        };
        kept.next_frame();
        assert_eq!(kept.groups.len(), 1, "played in the frame before");
        kept.next_frame();
        assert!(kept.groups.is_empty());
        assert!(Kept::default().idle > 1, "never played, so not again");
    }
}
