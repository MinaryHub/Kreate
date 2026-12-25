//! The pictures materials read, each on a device once.
//!
//! A 4K picture is eighty-five megabytes there with its smaller levels, and a
//! scene's materials share them: one kit of wood, metal and cloth dresses a
//! house. So a picture is put on a device once, however many materials, views
//! and ways of drawing read it, and is known again by its number
//! ([`Picture::serial`]) without a byte of it being looked at.
//!
//! **It is put there beside the window's work** ([`crate::aside`]): read out
//! of the document's tiles on another thread, and its smaller levels drawn by
//! the device itself, which has them in the time a processor takes to start.
//! Until it is there whoever reads it has one texel of its mean colour, so a
//! scene is shown at once and its pictures as they come.
//!
//! **A stroke sends what it touched.** A picture that was another a moment
//! ago, but for a few rows, is made from that one on the device and has only
//! those rows sent ([`Picture::after`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use rayon::prelude::*;

use crate::aside::{lock, run_for, Lane, Slot};

/// What a picture's bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureKind {
    /// sRGB-encoded colours: decoded by the sampler, averaged in light.
    ///
    /// The bytes go over encoded and **not decoded**. The texture is an sRGB
    /// format, so the sampler applies the transfer function on every tap and
    /// does it in the filter's precision. Handing over linear eight-bit
    /// instead would crush the darks: sRGB's twenty darkest code values land
    /// inside the first two of a linear byte, which is the banding the
    /// encoding exists to prevent.
    Color,
    /// Numbers — roughness, metallic, normals — read back exactly as stored.
    Data,
}

impl TextureKind {
    pub(crate) fn format(self) -> wgpu::TextureFormat {
        match self {
            TextureKind::Color => wgpu::TextureFormat::Rgba8UnormSrgb,
            TextureKind::Data => wgpu::TextureFormat::Rgba8Unorm,
        }
    }
}

/// How many rows are read together: as many as a tile of the document's has,
/// so that each tile is opened once.
pub const STRIP: u32 = 128;

type Read = dyn Fn(u32, &mut [u8]) + Send + Sync;

/// A picture as the application hands it over: its size, what its bytes are,
/// and a way to read them — asked for when a device wants them, which is once.
///
/// Because `kreate-render` does not see an image of the document's any more
/// than it sees a document.
pub struct Picture {
    serial: u64,
    width: u32,
    height: u32,
    kind: TextureKind,
    mean: [u8; 4],
    read: Box<Read>,
    /// The number of the picture this one was, and the strips that are others
    /// now.
    was: Option<(u64, Vec<u32>)>,
}

/// The same picture, whoever holds it: see [`Picture::serial`].
impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.serial == other.serial
    }
}

impl Eq for Picture {}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Picture {} ({} x {}, {:?})",
            self.serial, self.width, self.height, self.kind
        )
    }
}

impl Picture {
    /// `read(row, out)` fills `out` with whole rows, from `row` down, of four
    /// bytes a pixel; it is called from several threads at once, for
    /// [`STRIP`] rows or, at the end, fewer. `mean` is what the picture comes
    /// to from afar, which is what is shown of it until it is there.
    pub fn new(
        (width, height): (u32, u32),
        kind: TextureKind,
        mean: [u8; 4],
        read: impl Fn(u32, &mut [u8]) + Send + Sync + 'static,
    ) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self {
            serial: LAST.fetch_add(1, Ordering::Relaxed) + 1,
            width: width.max(1),
            height: height.max(1),
            kind,
            mean,
            read: Box::new(read),
            was: None,
        }
    }

    /// One whose bytes are at hand, four to a pixel, row by row. Too few of
    /// them are made up with nothing: a half-loaded picture is a real state,
    /// and half a texture beats none.
    pub fn of_pixels(width: u32, height: u32, kind: TextureKind, mut pixels: Vec<u8>) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let row = width as usize * 4;
        pixels.resize(row * height as usize, 0);
        let mean = mean_of(&pixels, kind);
        Self::new((width, height), kind, mean, move |from, out| {
            let at = from as usize * row;
            out.copy_from_slice(&pixels[at..at + out.len()]);
        })
    }

    /// Says that this is what `before` has become, only these strips of
    /// [`STRIP`] rows being others.
    pub fn after(mut self, before: &Picture, strips: Vec<u32>) -> Self {
        if (before.width, before.height, before.kind) == (self.width, self.height, self.kind) {
            self.was = Some((before.serial, strips));
        }
        self
    }

    /// The number these very pixels are known by: no two pictures have one.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn kind(&self) -> TextureKind {
        self.kind
    }

    /// Its colour from afar, encoded as its pixels are.
    pub fn mean(&self) -> [u8; 4] {
        self.mean
    }

    fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }

    /// Fills `out` with whole rows from `from` down, which is the start of a
    /// strip.
    fn read_rows(&self, from: u32, out: &mut [u8]) {
        out.par_chunks_mut(self.row_bytes() * STRIP as usize)
            .enumerate()
            .for_each(|(i, strip)| (self.read)(from + i as u32 * STRIP, strip));
    }

    /// Every pixel, row by row.
    pub fn pixels(&self) -> Vec<u8> {
        let mut out = vec![0; self.row_bytes() * self.height as usize];
        self.read_rows(0, &mut out);
        out
    }

    /// Its size and pixels, halved until no side is over `most`.
    pub(crate) fn reduced(&self, most: u32) -> (u32, u32, Vec<u8>) {
        let (mut width, mut height) = (self.width, self.height);
        let mut pixels = self.pixels();
        while width.max(height) > most.max(1) {
            (width, height, pixels) = halved(&pixels, width, height, self.kind);
        }
        (width, height, pixels)
    }
}

/// The mean of a picture's pixels, by a few thousand of them: a colour's in
/// light.
fn mean_of(pixels: &[u8], kind: TextureKind) -> [u8; 4] {
    let count = pixels.len() / 4;
    let step = (count / 4096).max(1);
    // Not a divisor of the width, or a stripe is all that is looked at.
    let step = if step > 1 { step | 1 } else { 1 };
    let texels = pixels.as_chunks().0.iter();
    mean_of_texels(texels.step_by(step).copied(), kind)
}

/// The mean of some texels, encoded as they are: a colour's is that of its
/// light.
pub fn mean_of_texels(texels: impl Iterator<Item = [u8; 4]>, kind: TextureKind) -> [u8; 4] {
    let mut sum = [0.0f64; 4];
    let mut count = 0.0f64;
    for texel in texels {
        for (c, v) in texel.into_iter().enumerate() {
            let v = f32::from(v) / 255.0;
            sum[c] += f64::from(match (kind, c) {
                (TextureKind::Color, 0..=2) => kreate_math::srgb_to_linear(v),
                _ => v,
            });
        }
        count += 1.0;
    }
    if count == 0.0 {
        return [255; 4];
    }
    std::array::from_fn(|c| {
        let v = (sum[c] / count) as f32;
        let v = match (kind, c) {
            (TextureKind::Color, 0..=2) => kreate_math::linear_to_srgb(v),
            _ => v,
        };
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    })
}

/// How many levels a full chain has, down to one texel.
pub fn mip_levels(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

/// The next smaller level of a picture, and its size.
///
/// A two-by-two box, with the last row or column reused when a side is odd —
/// what the device's own shader does (`picture_levels.wgsl`). Colours are
/// averaged in light and encoded again: the mean of black and white is half
/// the light and 188 of the bytes, and averaging the bytes darkens every
/// high-contrast texture as it recedes. Data is averaged as it is, and alpha
/// is never a colour.
pub fn halved(pixels: &[u8], width: u32, height: u32, kind: TextureKind) -> (u32, u32, Vec<u8>) {
    let decode: [f32; 256] = std::array::from_fn(|b| {
        let v = b as f32 / 255.0;
        match kind {
            TextureKind::Color => kreate_math::srgb_to_linear(v),
            TextureKind::Data => v,
        }
    });
    let encode = |v: f32| -> u8 {
        let v = v.clamp(0.0, 1.0);
        let v = match kind {
            TextureKind::Color => kreate_math::linear_to_srgb(v),
            TextureKind::Data => v,
        };
        (v * 255.0).round() as u8
    };
    let (w, h) = (width as usize, height as usize);
    let (across, down) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; across * down * 4];
    out.par_chunks_exact_mut(across * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let line = |y: usize| &pixels[y.min(h - 1) * w * 4..][..w * 4];
            let (top, bottom) = (line(2 * y), line(2 * y + 1));
            for (x, to) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (a, b) = ((2 * x).min(w - 1) * 4, (2 * x + 1).min(w - 1) * 4);
                let four = |c: usize| [top[a + c], top[b + c], bottom[a + c], bottom[b + c]];
                for (c, to) in to[..3].iter_mut().enumerate() {
                    *to = encode(four(c).iter().map(|v| decode[*v as usize]).sum::<f32>() / 4.0);
                }
                let alpha = four(3).iter().map(|v| u32::from(*v)).sum::<u32>();
                to[3] = ((alpha + 2) / 4) as u8;
            }
        });
    (across as u32, down as u32, out)
}

/// The most a side of any of `pictures` can be for them all to take no more
/// than `budget` bytes: `most`, or a half of it, and so on. The largest give
/// way first, and a small one is never made smaller than the rest are.
pub(crate) fn limit_for<'a>(
    pictures: impl Iterator<Item = &'a Arc<Picture>>,
    most: u32,
    budget: u64,
) -> u32 {
    let sizes: HashMap<u64, (u32, u32)> =
        pictures.map(|p| (p.serial, (p.width, p.height))).collect();
    let bytes = |limit: u32| -> u64 {
        sizes
            .values()
            .map(|(w, h)| {
                let over = w.max(h).div_ceil(limit).next_power_of_two();
                let (w, h) = (u64::from((w / over).max(1)), u64::from((h / over).max(1)));
                // The levels below are a third as much again.
                w * h * 4 * 4 / 3
            })
            .sum()
    };
    let mut limit = most.max(1);
    while limit > 256 && bytes(limit) > budget {
        limit /= 2;
    }
    limit
}

/// A picture on a device, or on its way there.
pub(crate) struct Held {
    pub picture: Arc<Picture>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    limit: u32,
    there: Slot<There>,
    /// One texel of its mean, for whoever draws with it before it is there.
    mean: OnceLock<wgpu::Texture>,
}

#[derive(Clone)]
struct There {
    texture: wgpu::Texture,
    /// Kept while anything it drew is, for the next picture.
    _levels: Arc<Levels>,
}

/// Everything held on any device, by the picture's number.
static HELD: Mutex<Option<HashMap<u64, Vec<Weak<Held>>>>> = Mutex::new(None);
/// Two: one reading while the other's is on its way over.
static LANE: Lane = Lane::new("pictures", 2);

fn find(device: &wgpu::Device, serial: u64, limit: Option<u32>) -> Option<Arc<Held>> {
    lock(&HELD)
        .as_ref()?
        .get(&serial)?
        .iter()
        .filter_map(Weak::upgrade)
        .find(|h| h.device == *device && limit.is_none_or(|l| l == h.limit) && !h.there.failed())
}

/// `picture` on this device, no side of it over `limit`: the one that is
/// there, or a new one on its way — which another thread sees to, or with
/// `aside` false this one before it returns.
pub(crate) fn hold(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    picture: &Arc<Picture>,
    limit: u32,
    aside: bool,
) -> Arc<Held> {
    // As large as it is, whatever more is allowed: a limit above it makes no
    // other picture of it.
    let own = picture.width.max(picture.height);
    let limit = limit.min(device.limits().max_texture_dimension_2d).max(1);
    let limit = limit.min(own);
    // A stroke's few rows are sent before this returns: sooner done than
    // waited for, and the next stroke starts from it.
    let stroke = |(serial, strips): &(u64, Vec<u32>)| {
        strips.len() <= 8
            && find(device, *serial, Some(limit)).is_some_and(|h| h.there.ready().is_some())
    };
    let aside = aside && !picture.was.as_ref().is_some_and(stroke);
    let held = match find(device, picture.serial, Some(limit)) {
        Some(held) => held,
        None => {
            let held = Arc::new(Held {
                picture: picture.clone(),
                device: device.clone(),
                queue: queue.clone(),
                limit,
                there: Slot::new(),
                mean: OnceLock::new(),
            });
            {
                let mut all = lock(&HELD);
                let all = all.get_or_insert_with(HashMap::new);
                all.retain(|_, some| {
                    some.retain(|h| h.strong_count() > 0);
                    !some.is_empty()
                });
                all.entry(picture.serial)
                    .or_default()
                    .push(Arc::downgrade(&held));
            }
            if !aside {
                run_for(&held.there, || held.put());
                return held;
            }
            let its = held.clone();
            LANE.put(move || {
                run_for(&its.there, || {
                    // Nobody waits for it any more: the scene has moved on.
                    match Arc::strong_count(&its) {
                        1 => Err("it was no longer wanted".into()),
                        _ => its.put(),
                    }
                });
            });
            held
        }
    };
    if !aside {
        let _ = held.there.wait();
    }
    held
}

impl Held {
    /// Whether it is neither there nor given up.
    pub fn on_its_way(&self) -> bool {
        self.there.making()
    }

    /// Returns once it is there or has been given up.
    pub fn wait(&self) {
        let _ = self.there.wait();
    }

    /// The picture as a shader reads it — or, until it is there, its mean.
    pub fn view(&self) -> wgpu::TextureView {
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        match self.there.ready() {
            Some(it) => view(&it.texture),
            None => view(self.mean.get_or_init(|| {
                wgpu::util::DeviceExt::create_texture_with_data(
                    &self.device,
                    &self.queue,
                    &wgpu::TextureDescriptor {
                        label: Some("a picture's mean"),
                        size: wgpu::Extent3d::default(),
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.picture.kind.format(),
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    &self.picture.mean,
                )
            })),
        }
    }

    /// Puts it on the device, smaller where it does not fit.
    fn put(&self) -> Result<There, String> {
        let mut limit = self.limit;
        loop {
            match self.put_within(limit) {
                Err(why) if limit > 256 => {
                    tracing::warn!("{:?} at {limit}: {why}; at half of that", self.picture);
                    limit /= 2;
                }
                it => return it,
            }
        }
    }

    fn put_within(&self, limit: u32) -> Result<There, String> {
        let started = std::time::Instant::now();
        let (device, picture) = (&self.device, &*self.picture);
        let levels = Levels::on(device);
        let texture_of = |width: u32, height: u32| {
            let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("a picture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mip_levels(width, height),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: picture.kind.format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            match pollster::block_on(memory.pop()) {
                None => Ok(texture),
                Some(e) => Err(e.to_string()),
            }
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("a picture"),
        });
        let (width, height) = (picture.width, picture.height);
        let whole = width.max(height) <= limit;
        // Made from what it was, where that is still here.
        let was = picture.was.as_ref().filter(|_| whole);
        let was = was.and_then(|(serial, strips)| {
            let it = find(device, *serial, Some(limit))?.there.ready()?;
            (it.texture.size() == size_of_level(width, height, 0)).then_some((it.texture, strips))
        });
        let (texture, sent) = match was {
            Some((before, strips)) => {
                let texture = texture_of(width, height)?;
                for level in 0..mip_levels(width, height) {
                    let at = |texture| wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: level,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    };
                    encoder.copy_texture_to_texture(
                        at(&before),
                        at(&texture),
                        size_of_level(width, height, level),
                    );
                }
                for run in runs_of(strips) {
                    let (from, to) = (run.start * STRIP, (run.end * STRIP).min(height));
                    if from < to {
                        let read = |row: u32, out: &mut [u8]| picture.read_rows(row, out);
                        self.send(&mut encoder, &texture, from..to, read)?;
                        levels.draw(&mut encoder, &texture, 0, Some(from..to));
                    }
                }
                (texture, strips.len() as u32 * STRIP)
            }
            None if whole => {
                let texture = texture_of(width, height)?;
                let read = |row: u32, out: &mut [u8]| picture.read_rows(row, out);
                self.send(&mut encoder, &texture, 0..height, read)?;
                levels.draw(&mut encoder, &texture, 0, None);
                (texture, height)
            }
            None => {
                let (width, height, pixels) = picture.reduced(limit);
                let texture = texture_of(width, height)?;
                let read = |row: u32, out: &mut [u8]| {
                    let at = row as usize * width as usize * 4;
                    out.copy_from_slice(&pixels[at..at + out.len()]);
                };
                self.send(&mut encoder, &texture, 0..height, read)?;
                levels.draw(&mut encoder, &texture, 0, None);
                (texture, height)
            }
        };
        self.queue.submit([encoder.finish()]);
        tracing::debug!(
            "{picture:?}: {} x {}, {sent} rows sent in {:.1} ms",
            texture.width(),
            texture.height(),
            started.elapsed().as_secs_f64() * 1e3
        );
        Ok(There {
            texture,
            _levels: levels,
        })
    }

    /// Has `encoder` copy these rows onto the texture, read by `read` straight
    /// into memory the device copies from.
    fn send(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        rows: std::ops::Range<u32>,
        read: impl Fn(u32, &mut [u8]),
    ) -> Result<(), String> {
        /// Read this many together, by as many threads as there are strips.
        const TOGETHER: u32 = STRIP * 8;
        let row = texture.width() as usize * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let mut some = vec![0u8; row * TOGETHER.min(rows.len() as u32) as usize];
        for from in rows.clone().step_by(TOGETHER as usize) {
            let count = TOGETHER.min(rows.end - from);
            let some = &mut some[..row * count as usize];
            read(from, some);
            let memory = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("a picture's rows"),
                size: (stride * count as usize) as u64,
                usage: wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            });
            if let Some(e) = pollster::block_on(memory.pop()) {
                return Err(e.to_string());
            }
            {
                let mut mapped = buffer.slice(..).get_mapped_range_mut();
                if stride == row {
                    mapped.copy_from_slice(some);
                } else {
                    for (i, from) in some.chunks_exact(row).enumerate() {
                        mapped
                            .slice(i * stride..i * stride + row)
                            .copy_from_slice(from);
                    }
                }
            }
            buffer.unmap();
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(stride as u32),
                        rows_per_image: Some(count),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: from,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: texture.width(),
                    height: count,
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(())
    }
}

fn size_of_level(width: u32, height: u32, level: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: (width >> level).max(1),
        height: (height >> level).max(1),
        depth_or_array_layers: 1,
    }
}

/// Numbers as the stretches they come in, in order.
fn runs_of(numbers: &[u32]) -> Vec<std::ops::Range<u32>> {
    let mut sorted = numbers.to_vec();
    sorted.sort_unstable();
    let mut runs: Vec<std::ops::Range<u32>> = Vec::new();
    for n in sorted {
        match runs.last_mut() {
            Some(run) if n <= run.end => run.end = run.end.max(n + 1),
            _ => runs.push(n..n + 1),
        }
    }
    runs
}

/// The shader that draws a level from the one above it, and a picture at
/// another size, for the portability tests.
pub fn levels_source() -> &'static str {
    include_str!("shaders/picture_levels.wgsl")
}

/// Draws the smaller levels of a texture, each from the one above it, and a
/// picture at another size.
pub(crate) struct Levels {
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    /// For a picture at another size: as materials read one.
    to_fit: wgpu::Sampler,
    /// A level from the one above it: a colour's, and data's.
    level: [wgpu::RenderPipeline; 2],
    /// A picture to fit: a colour's, and data's.
    fit: [wgpu::RenderPipeline; 2],
}

static LEVELS: Mutex<Vec<Weak<Levels>>> = Mutex::new(Vec::new());

impl Levels {
    /// The device's: made when its first picture is put there.
    pub fn on(device: &wgpu::Device) -> Arc<Self> {
        // Held while it is made: the next picture's thread wants the same.
        let mut all = lock(&LEVELS);
        all.retain(|l| l.strong_count() > 0);
        let found = all
            .iter()
            .filter_map(Weak::upgrade)
            .find(|l| l.device == *device);
        if let Some(found) = found {
            return found;
        }
        let made = Arc::new(Self::new(device));
        all.push(Arc::downgrade(&made));
        made
    }

    fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("picture levels"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let to_fit = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("picture to fit"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("picture levels"),
            source: wgpu::ShaderSource::Wgsl(levels_source().into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("picture levels"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, kind: TextureKind| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("picture levels"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_level"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: kind.format(),
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let both = |entry| [TextureKind::Color, TextureKind::Data].map(|k| pipeline(entry, k));
        Self {
            device: device.clone(),
            level: both("fs_level"),
            fit: both("fs_fit"),
            layout,
            to_fit,
        }
    }

    /// Draws every level under the first of one of `texture`'s layers, or of
    /// each what `rows` of the first come to there.
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        layer: u32,
        rows: Option<std::ops::Range<u32>>,
    ) {
        let mut rows = rows;
        for level in 1..texture.mip_level_count() {
            if let Some(r) = rows.as_mut() {
                let height = size_of_level(1, texture.height(), level).height;
                // Rounded outwards: a row is made of two of those above.
                let to = r.end.div_ceil(2).clamp(1, height);
                *r = (r.start / 2).min(to - 1)..to;
            }
            let above = one_level(texture, layer, level - 1);
            self.pass(encoder, &self.level, &above, (texture, layer, level), &rows);
        }
    }

    /// Draws the whole of `from` over one of `to`'s layers, at that size, and
    /// every level under it.
    pub fn fit(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        from: &wgpu::TextureView,
        to: &wgpu::Texture,
        layer: u32,
    ) {
        self.pass(encoder, &self.fit, from, (to, layer, 0), &None);
        self.draw(encoder, to, layer, None);
    }

    /// Draws one level of one layer, or some of its rows.
    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &[wgpu::RenderPipeline; 2],
        from: &wgpu::TextureView,
        (to, layer, level): (&wgpu::Texture, u32, u32),
        rows: &Option<std::ops::Range<u32>>,
    ) {
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("picture levels"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(from),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.to_fit),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("picture levels"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &one_level(to, layer, level),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: match rows {
                        Some(_) => wgpu::LoadOp::Load,
                        None => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(r) = rows {
            let width = size_of_level(to.width(), 1, level).width;
            pass.set_scissor_rect(0, r.start, width, r.end - r.start);
        }
        pass.set_pipeline(&pipelines[usize::from(!to.format().is_srgb())]);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// One level of one of a texture's layers, to be drawn on or read.
fn one_level(texture: &wgpu::Texture, layer: u32, level: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_mip_level: level,
        mip_level_count: Some(1),
        base_array_layer: layer,
        array_layer_count: Some(1),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(width: u32, height: u32, seed: u32) -> Vec<u8> {
        (0..width * height * 4)
            .map(|i| {
                let v = (i ^ seed).wrapping_mul(0x9e37_79b9);
                (v >> 24) as u8
            })
            .collect()
    }

    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let opts = crate::GpuOptions::default();
        let instance = crate::Gpu::create_instance(&opts);
        let gpu = pollster::block_on(crate::Gpu::new(instance, &opts, None)).ok()?;
        Some((gpu.device.clone(), gpu.queue.clone()))
    }

    /// A level of a texture, as bytes.
    fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        level: u32,
    ) -> Vec<u8> {
        let size = size_of_level(texture.width(), texture.height(), level);
        let stride = (size.width * 4).next_multiple_of(256);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(stride * size.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(size.height),
                },
            },
            size,
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = buffer.slice(..).get_mapped_range();
        mapped
            .chunks_exact(stride as usize)
            .flat_map(|row| row[..size.width as usize * 4].to_vec())
            .collect()
    }

    fn texture_of(held: &Held) -> wgpu::Texture {
        held.there.ready().expect("it is there").texture
    }

    /// Black and white checks come to half the light, which sRGB writes as
    /// 188: averaging the bytes would give 128, a fifth of the light, and
    /// every checked, striped or speckled texture would go dark as it recedes.
    /// Data is exactly the arithmetic mean, and alpha is a colour in neither.
    #[test]
    fn a_smaller_level_averages_a_colours_light_and_datas_numbers() {
        let level0: Vec<u8> = [255u8, 0, 0, 255]
            .iter()
            .flat_map(|v| [*v, *v, *v, 255])
            .collect();
        let (w, h, colour) = halved(&level0, 2, 2, TextureKind::Color);
        assert_eq!((w, h, colour), (1, 1, vec![188, 188, 188, 255]));
        let (_, _, data) = halved(&level0, 2, 2, TextureKind::Data);
        assert_eq!(data, vec![128, 128, 128, 255]);
        // And a side that is odd, or one texel, still halves down to one.
        assert_eq!(mip_levels(1, 1), 1);
        assert_eq!(mip_levels(256, 256), 9);
        assert_eq!(mip_levels(300, 20), 9);
        let (mut w, mut h, mut px) = (300, 20, checks(300, 20, 1));
        for _ in 1..9 {
            (w, h, px) = halved(&px, w, h, TextureKind::Data);
            assert_eq!(px.len(), (w * h * 4) as usize);
        }
        assert_eq!((w, h), (1, 1));
    }

    #[test]
    fn a_picture_says_what_it_comes_to_from_afar() {
        let grey = Picture::of_pixels(64, 64, TextureKind::Data, vec![77; 64 * 64 * 4]);
        assert_eq!(grey.mean(), [77; 4]);
        let mut halves = vec![0u8; 64 * 64 * 4];
        halves[64 * 32 * 4..].fill(255);
        let colour = Picture::of_pixels(64, 64, TextureKind::Color, halves.clone());
        assert!((i32::from(colour.mean()[0]) - 188).abs() < 4);
        let data = Picture::of_pixels(64, 64, TextureKind::Data, halves);
        assert!((i32::from(data.mean()[0]) - 128).abs() < 4);
        // Too few bytes are a picture half there, not a panic.
        let short = Picture::of_pixels(4, 4, TextureKind::Data, vec![255; 8]);
        assert_eq!(short.pixels().len(), 64);
        assert_eq!(
            &short.pixels()[..12],
            &[255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0]
        );
    }

    /// The largest pictures give way to a budget, by halves, and the small
    /// ones stay as they are; the same picture twice counts once.
    #[test]
    fn pictures_that_do_not_fit_are_halved_from_the_largest_down() {
        let of = |w, h| Arc::new(Picture::new((w, h), TextureKind::Data, [0; 4], |_, _| ()));
        let (big, small) = (of(4096, 4096), of(512, 512));
        let mb = 1 << 20;
        let all = [&big, &small, &big];
        let limit = |budget| limit_for(all.into_iter(), 4096, budget);
        assert_eq!(limit(100 * mb), 4096);
        assert_eq!(limit(80 * mb), 2048);
        assert_eq!(limit(10 * mb), 1024);
        assert_eq!(limit(0), 256, "never to nothing");
        assert_eq!(limit_for([].into_iter(), 4096, 0), 4096, "of none, no less");
    }

    #[test]
    fn strips_beside_each_other_are_sent_together() {
        assert_eq!(runs_of(&[]), vec![]);
        assert_eq!(runs_of(&[4, 1, 2, 2]), vec![1..3, 4..5]);
    }

    /// What is on the device is the picture, to the byte, and its levels are
    /// what the processor makes of it — of a size that divides evenly and of
    /// one that does not.
    #[test]
    fn a_picture_arrives_whole_with_every_level() {
        let Some((device, queue)) = device() else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        for (w, h, kind) in [
            (256, 256, TextureKind::Color),
            (75, 300, TextureKind::Color),
            (130, 47, TextureKind::Data),
        ] {
            let pixels = checks(w, h, 5);
            let picture = Arc::new(Picture::of_pixels(w, h, kind, pixels.clone()));
            let held = hold(&device, &queue, &picture, 4096, true);
            held.wait();
            let texture = texture_of(&held);
            assert_eq!(texture.mip_level_count(), mip_levels(w, h));
            assert_eq!(read(&device, &queue, &texture, 0), pixels);
            let (mut lw, mut lh, mut above) = (w, h, pixels);
            for level in 1..texture.mip_level_count() {
                let own = read(&device, &queue, &texture, level);
                (lw, lh, above) = halved(&above, lw, lh, kind);
                let off = own
                    .iter()
                    .zip(&above)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(off <= 1, "level {level} of {w} x {h} is off by {off}");
                // Not adding one rounding to the next.
                above = own;
            }
        }
    }

    /// One picture is on a device once, whoever asks, and goes when the last
    /// who held it does; a limit under its size makes a smaller one, halved
    /// in light; and one that changed in a few rows comes out as if it had
    /// been sent whole.
    #[test]
    fn a_picture_is_held_once_and_a_stroke_makes_it_from_what_it_was() {
        let Some((device, queue)) = device() else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        let (w, h) = (64, 600);
        let pixels = checks(w, h, 9);
        let picture = Arc::new(Picture::of_pixels(w, h, TextureKind::Color, pixels.clone()));
        let first = hold(&device, &queue, &picture, 4096, false);
        let again = hold(&device, &queue, &picture, 1024, true);
        assert!(Arc::ptr_eq(&first, &again), "one, whatever more is allowed");
        let small = hold(&device, &queue, &picture, 300, false);
        assert!(!Arc::ptr_eq(&first, &small));
        let texture = texture_of(&small);
        assert_eq!((texture.width(), texture.height()), (32, 300));
        assert_eq!(
            read(&device, &queue, &texture, 0),
            halved(&pixels, w, h, TextureKind::Color).2
        );

        // Painted in the second and the last strip.
        let mut painted = pixels.clone();
        for row in [130usize, 131, 599] {
            painted[row * 256..row * 256 + 256].fill(200);
        }
        let now = Picture::of_pixels(w, h, TextureKind::Color, painted.clone());
        let now = Arc::new(now.after(&picture, vec![1, 4]));
        let made = hold(&device, &queue, &now, 4096, false);
        let whole = Arc::new(Picture::of_pixels(w, h, TextureKind::Color, painted));
        let whole = hold(&device, &queue, &whole, 4096, false);
        for level in 0..mip_levels(w, h) {
            assert_eq!(
                read(&device, &queue, &texture_of(&made), level),
                read(&device, &queue, &texture_of(&whole), level),
                "level {level}"
            );
        }
        // The one before is as it was.
        assert_eq!(read(&device, &queue, &texture_of(&first), 0), pixels);

        let gone = Arc::downgrade(&first);
        drop((first, again, small));
        assert!(gone.upgrade().is_none());
        assert!(find(&device, picture.serial(), None).is_none());
    }
}
