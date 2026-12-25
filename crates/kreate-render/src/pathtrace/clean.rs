//! What the samples are converging to, shown before they are there.
//!
//! A few dozen samples are grainy, and the eye wants to judge the light, not
//! the grain. Open Image Denoise ([`crate::oidn`]) finds in them most of what
//! thousands would show. So while a view at rest gathers samples, what it has
//! so far is cleaned on a thread of its own and shown in the mean's place:
//! after the first few, whenever they have doubled since, and once more, with
//! all care, when they are all in. A finished render does the last of these
//! alone, and waits for it.
//!
//! The sums are only read. The samples go on adding up beneath the cleaned
//! picture, so the next one is made from the light itself and not from what
//! an earlier one made of it.
//!
//! A pass over the pixels packs what a denoiser takes — light, first colour,
//! first normal, thirty-six bytes a pixel out of the hundred and twenty-eight
//! there are — into memory the processor reads; the thread hands that to the
//! denoiser as it lies, and writes what comes back into the buffer the
//! resolve pass shows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::oidn::{self, Care, Noisy};

/// How many samples a view has when it is first cleaned.
const FIRST: u32 = 4;

/// After cleaning a view that is still refining, the denoiser rests this many
/// times as long as that took: the samples are what makes the picture better,
/// and on a card they share it.
const REST: u32 = 3;

/// This long after its last picture the denoiser gives back its memory.
const IDLE: Duration = Duration::from_secs(20);

/// Light, colour and normal, three floats each.
const PACKED: u64 = 9 * 4;

/// The packing shader, for the portability tests.
pub fn source() -> &'static str {
    include_str!("../shaders/pathtrace_pack.wgsl")
}

/// What there is to clean, and where it lies.
#[derive(Clone, Copy)]
pub(super) struct Gathering<'a> {
    pub sum: &'a wgpu::Buffer,
    pub aux: &'a wgpu::Buffer,
    /// Room to pack into, when it is large enough: the tracer's copy of the
    /// view before, which nothing reads while the view stands still.
    pub room: &'a wgpu::Buffer,
    pub size: (u32, u32),
    pub transparent: bool,
}

impl Gathering<'_> {
    fn pixels(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1)
    }
}

/// A picture for the thread to clean, its pixels where it can read them.
struct Work {
    packed: wgpu::Buffer,
    size: (u32, u32),
    into: wgpu::Buffer,
    queue: wgpu::Queue,
    view: u64,
    samples: u32,
    care: Care,
    off: Arc<AtomicBool>,
}

/// What became of it.
struct Done {
    /// Its memory, for the next.
    packed: Option<wgpu::Buffer>,
    view: u64,
    samples: u32,
    care: Care,
    took: Duration,
    /// Whether there is a picture — or it was called off — or why not.
    picture: Result<bool, String>,
}

pub(super) struct Cleaner {
    pack: wgpu::ComputePipeline,
    pack_layout: wgpu::BindGroupLayout,
    hand_on: wgpu::ComputePipeline,
    hand_on_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// The cleaned picture, three floats a pixel: what the resolve pass shows.
    picture: wgpu::Buffer,
    /// How many pixels it has room for.
    pixels: u64,
    /// Memory the processor reads, between pictures.
    packed: Option<wgpu::Buffer>,
    /// Which view is being refined: results of an earlier one are dropped.
    view: u64,
    /// The samples behind the picture shown, and the care it was cleaned
    /// with; none while the mean itself is.
    shown: Option<(u32, Care)>,
    /// The samples behind the last picture asked for.
    asked: u32,
    /// Set to call off the picture being cleaned.
    under_way: Option<Arc<AtomicBool>>,
    took: Duration,
    rested: Instant,
    /// It could not be done for this view, which is not asked for again.
    failed: bool,
    /// There is no denoiser, and no more asking.
    missing: bool,
    thread: Option<mpsc::Sender<Work>>,
    done: (mpsc::Sender<Done>, mpsc::Receiver<Done>),
    /// A finished render's picture, on its way back.
    out: Vec<[f32; 3]>,
}

impl Drop for Cleaner {
    fn drop(&mut self) {
        self.call_off();
    }
}

impl Cleaner {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path trace pack"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let buffer = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let uniform = wgpu::BufferBindingType::Uniform;
        let pipeline = |entry: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(entry),
                entries,
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(entry),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    }),
                ),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            });
            (pipeline, layout)
        };
        let (pack, pack_layout) = pipeline(
            "pack_picture",
            &[
                buffer(0, uniform),
                buffer(1, read),
                buffer(2, read),
                buffer(3, write),
            ],
        );
        let (hand_on, hand_on_layout) = pipeline(
            "hand_on",
            &[buffer(0, uniform), buffer(4, write), buffer(5, read)],
        );
        Self {
            pack,
            pack_layout,
            hand_on,
            hand_on_layout,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("path trace pack params"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            picture: picture_buffer(device, 1),
            pixels: 1,
            packed: None,
            view: 0,
            shown: None,
            asked: 0,
            under_way: None,
            took: Duration::ZERO,
            rested: Instant::now(),
            failed: false,
            missing: false,
            thread: None,
            done: mpsc::channel(),
            out: Vec::new(),
        }
    }

    /// The cleaned picture, for the resolve pass.
    pub(super) fn picture(&self) -> &wgpu::Buffer {
        &self.picture
    }

    /// Whether that is what there is to see, rather than the mean.
    pub(super) fn shows(&self) -> bool {
        self.shown.is_some()
    }

    /// Makes room for a picture of `pixels`; whether [`Cleaner::picture`] is
    /// another buffer now.
    pub(super) fn fit(&mut self, device: &wgpu::Device, pixels: u64) -> bool {
        if pixels <= self.pixels {
            return false;
        }
        self.picture = picture_buffer(device, pixels);
        self.pixels = pixels;
        self.shown = None;
        true
    }

    /// Gives back the memory pictures take, and the denoiser's own.
    pub(super) fn release(&mut self, device: &wgpu::Device) {
        self.forget();
        self.packed = None;
        self.out = Vec::new();
        if self.pixels > 1 {
            self.picture = picture_buffer(device, 1);
            self.pixels = 1;
            oidn::rest();
        }
    }

    /// The view starts over: what was cleaned was of another.
    pub(super) fn forget(&mut self) {
        self.call_off();
        self.view += 1;
        self.shown = None;
        self.asked = 0;
        self.failed = false;
    }

    fn call_off(&self) {
        if let Some(off) = &self.under_way {
            off.store(true, Ordering::Relaxed);
        }
    }

    /// Whether a view with all its `samples` still waits for its last picture.
    pub(super) fn unfinished(&self, samples: u32) -> bool {
        !self.missing && !self.failed && !self.finished(samples)
    }

    fn finished(&self, samples: u32) -> bool {
        matches!(self.shown, Some((n, Care::Finished)) if n >= samples)
    }

    /// How a view of `samples` out of `limit` ought to be cleaned now, if it
    /// ought to be.
    fn due(&self, samples: u32, limit: u32) -> Option<Care> {
        if self.missing || self.failed || self.under_way.is_some() || samples == 0 {
            return None;
        }
        if samples >= limit {
            return (!self.finished(samples)).then_some(Care::Finished);
        }
        let more = samples >= FIRST.max(self.asked * 2);
        let rested = self.asked == 0 || self.rested.elapsed() >= self.took * REST;
        (more && rested).then_some(Care::Passing)
    }

    /// Once a frame while the view stands still, `samples` of `limit` being
    /// in: takes up a picture that is ready, and has the next one cleaned when
    /// it is time to. Whether there is another picture to show.
    pub(super) fn refine(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gathering: Gathering<'_>,
        samples: u32,
        limit: u32,
    ) -> bool {
        let another = self.take_up();
        if gathering.pixels() > self.pixels {
            return another;
        }
        if let Some(care) = self.due(samples, limit) {
            self.ask(device, queue, gathering, samples, care);
        }
        another
    }

    /// Takes what the thread has done. Whether it is a picture of this view.
    fn take_up(&mut self) -> bool {
        let mut another = false;
        while let Ok(done) = self.done.1.try_recv() {
            self.under_way = None;
            self.packed = done.packed;
            self.took = done.took;
            self.rested = Instant::now();
            match done.picture {
                Err(e) if !oidn::available() => {
                    tracing::debug!("{e}: the view is shown with its own filter");
                    self.missing = true;
                }
                _ if done.view != self.view => {}
                Ok(true) => {
                    self.shown = Some((done.samples, done.care));
                    another = true;
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!("the view could not be denoised: {e}");
                    self.failed = true;
                }
            }
        }
        another
    }

    /// Packs what has been gathered and copies it to memory the processor can
    /// read once the device is done.
    fn read_back(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gathering: Gathering<'_>,
    ) -> wgpu::Buffer {
        let bytes = gathering.pixels() * PACKED;
        let (w, h) = gathering.size;
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&[w, h, u32::from(gathering.transparent), 0]),
        );
        let own;
        let room = if gathering.room.size() >= bytes {
            gathering.room
        } else {
            own = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("path trace packed"),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            &own
        };
        let packed = self
            .packed
            .take()
            .filter(|b| b.size() >= bytes && b.size() / 4 <= bytes)
            .unwrap_or_else(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("path trace packed, read back"),
                    size: bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                })
            });
        let bind = bind(
            device,
            &self.pack_layout,
            &[
                (0, &self.params),
                (1, gathering.sum),
                (2, gathering.aux),
                (3, room),
            ],
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("path trace pack"),
        });
        run(&mut encoder, &self.pack, &bind, gathering.size);
        encoder.copy_buffer_to_buffer(room, 0, &packed, 0, bytes);
        queue.submit([encoder.finish()]);
        packed
    }

    /// Has the thread clean what has been gathered.
    fn ask(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gathering: Gathering<'_>,
        samples: u32,
        care: Care,
    ) {
        let Some(thread) = self.thread() else {
            self.missing = true;
            return;
        };
        self.asked = samples;
        let packed = self.read_back(device, queue, gathering);
        let off = Arc::new(AtomicBool::new(false));
        self.under_way = Some(off.clone());
        let work = Work {
            packed: packed.clone(),
            size: gathering.size,
            into: self.picture.clone(),
            queue: queue.clone(),
            view: self.view,
            samples,
            care,
            off,
        };
        let done = self.done.0.clone();
        packed
            .slice(..gathering.pixels() * PACKED)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                let (view, samples, care) = (work.view, work.samples, work.care);
                let lost = match mapped {
                    Ok(()) => thread.send(work).err().map(|e| e.to_string()),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = lost {
                    let _ = done.send(Done {
                        packed: None,
                        view,
                        samples,
                        care,
                        took: Duration::ZERO,
                        picture: Err(e),
                    });
                }
            });
    }

    /// The thread that cleans this view's pictures, started with the first.
    fn thread(&mut self) -> Option<mpsc::Sender<Work>> {
        if self.thread.is_none() {
            let (work, orders) = mpsc::channel();
            let done = self.done.0.clone();
            std::thread::Builder::new()
                .name("view denoiser".into())
                .spawn(move || clean_pictures(&orders, &done))
                .map_err(|e| tracing::warn!("no thread to denoise the view on: {e}"))
                .ok()?;
            self.thread = Some(work);
        }
        self.thread.clone()
    }

    /// Cleans what has been gathered with all care, waiting until it is done
    /// or called `off`: false then.
    pub(super) fn now(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        gathering: Gathering<'_>,
        samples: u32,
        off: Option<&Arc<AtomicBool>>,
    ) -> Result<bool, String> {
        let packed = self.read_back(device, queue, gathering);
        let bytes = gathering.pixels() * PACKED;
        crate::wait::mapped(device, &packed, bytes)?;
        let done = clean(
            &packed,
            gathering.size,
            Care::Finished,
            off,
            &mut self.out,
            queue,
            &self.picture,
        )?;
        packed.unmap();
        self.packed = Some(packed);
        if done {
            self.shown = Some((samples, Care::Finished));
        }
        Ok(done)
    }

    /// What [`Cleaner::hand_on`] needs to put the picture shown in the place
    /// of the light in `before`, the tracer's copy of a view being left; none
    /// when the mean is shown, which is the light there.
    pub(super) fn to_hand_on(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        before: &wgpu::Buffer,
        size: (u32, u32),
    ) -> Option<wgpu::BindGroup> {
        self.shown?;
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&[size.0, size.1, 0, 0]),
        );
        Some(bind(
            device,
            &self.hand_on_layout,
            &[(0, &self.params), (4, before), (5, &self.picture)],
        ))
    }

    pub(super) fn hand_on(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        bind: &wgpu::BindGroup,
        size: (u32, u32),
    ) {
        run(encoder, &self.hand_on, bind, size);
    }
}

fn picture_buffer(device: &wgpu::Device, pixels: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("path trace cleaned"),
        size: pixels * 12,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: &[(u32, &wgpu::Buffer)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = buffers
        .iter()
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("path trace pack"),
        layout,
        entries: &entries,
    })
}

fn run(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    bind: &wgpu::BindGroup,
    size: (u32, u32),
) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("path trace pack"),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.dispatch_workgroups(size.0.div_ceil(8), size.1.div_ceil(8), 1);
}

/// `packed` — mapped — cleaned, by way of `out`, into the buffer `into`; false
/// when it was called off.
fn clean(
    packed: &wgpu::Buffer,
    size: (u32, u32),
    care: Care,
    off: Option<&Arc<AtomicBool>>,
    out: &mut Vec<[f32; 3]>,
    queue: &wgpu::Queue,
    into: &wgpu::Buffer,
) -> Result<bool, String> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let n = width * height;
    out.resize(n, [0.0; 3]);
    let whole = {
        let bytes = packed.slice(..n as u64 * PACKED).get_mapped_range();
        let all: &[[f32; 3]] = bytemuck::cast_slice(&bytes);
        let noisy = Noisy {
            width,
            height,
            color: &all[..n],
            albedo: &all[n..2 * n],
            normal: &all[2 * n..],
        };
        oidn::denoise_unless(off, &noisy, care, out)?
    };
    if whole {
        queue.write_buffer(into, 0, bytemuck::cast_slice(out));
    }
    Ok(whole)
}

/// The thread: one picture after another, until the view is gone.
fn clean_pictures(orders: &mpsc::Receiver<Work>, done: &mpsc::Sender<Done>) {
    let mut out = Vec::new();
    loop {
        let work = match orders.recv_timeout(IDLE) {
            Ok(work) => work,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Nobody has asked for a while. The next one waits a moment
                // longer; until then the memory is the scene's.
                if !out.is_empty() {
                    out = Vec::new();
                    oidn::rest();
                }
                match orders.recv() {
                    Ok(work) => work,
                    Err(_) => break,
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let began = Instant::now();
        let picture = clean(
            &work.packed,
            work.size,
            work.care,
            Some(&work.off),
            &mut out,
            &work.queue,
            &work.into,
        );
        work.packed.unmap();
        let took = began.elapsed();
        tracing::debug!(
            "cleaned {} samples ({:?}) in {:.0} ms",
            work.samples,
            work.care,
            took.as_secs_f64() * 1e3
        );
        let done = done.send(Done {
            packed: Some(work.packed),
            view: work.view,
            samples: work.samples,
            care: work.care,
            took,
            picture,
        });
        if done.is_err() {
            break;
        }
    }
    if !out.is_empty() {
        oidn::rest();
    }
}
