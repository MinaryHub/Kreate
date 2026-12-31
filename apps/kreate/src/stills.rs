//! Finished pictures, made away from the window.
//!
//! What F12 makes, and what the command line makes: from a document that
//! nobody is editing meanwhile, and — in the window — on a thread of its own,
//! so that the work goes on while the picture is made. The scene goes through
//! the same hands as the window's ([`crate::evaluate`], [`crate::traced`],
//! [`crate::scenelights`], [`crate::materials`]) and the same path tracer, so
//! the picture is the one the view promised.

use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kreate_render::display::Display;
use kreate_render::oidn;
use kreate_render::pathtrace::{Gathered, MAX_BATCH};
use kreate_render::viewport::{Draw, GpuMesh, RenderPasses, Viewport};
use kreate_render::{Camera, Gpu, ShadingMode};
use kreate_scene::document::ObjectData;
use kreate_scene::render::RenderSettings;
use kreate_scene::{Document, ObjectId};
use rayon::prelude::*;

use crate::evaluate::{self, Evaluator};
use crate::lamps::Lamps;
use crate::materials::Materials;
use crate::relight::Channel;
use crate::scenelights::{self, Adapting, Metering, Studio};
use crate::traced;

/// The picture's pixels: what a PNG holds.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The same, as an interface samples them: it takes what it is given for
/// encoded already, and through the other view it would be decoded twice.
pub const SHOWN_AS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// How many pixels the first piece has that a shader is given. A driver may
/// run one it has not met before many times slower than it will: Intel's
/// begins with a version made in a hurry, ten times slower than the one it
/// makes meanwhile. This is a tenth of a second of an integrated card even
/// then, and next to nothing for a fast one.
const FIRST_PIECE: f64 = 16_384.0;

/// And the first of a picture, how fast the shader is being known.
const NEXT_PIECE: f64 = 262_144.0;

/// How many times as large as any that has come back a piece may be. A device
/// that has shown how fast it is with the sky may find the glass below it
/// slower.
const GROWTH: f64 = 4.0;

/// The longer side of the small picture that is looked at for how much light
/// there is in one, before it is taken; and how many samples that has.
const GLANCE: u32 = 480;
const GLANCES: u32 = 8;

/// A part of a sample keeps the device no longer than this, whatever it may
/// be kept: one row can cost many times what the row above it did, and
/// Windows takes the device away from a program that holds it for two seconds.
const PART: f64 = 0.1;

/// How a picture is shown, beyond what the document says.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub view: kreate_math::ViewTransform,
    /// What lights a scene that brings no light of its own.
    pub studio: Studio,
    pub optics: kreate_render::optics::OpticsSettings,
    /// No glow around what is brighter than white.
    pub no_bloom: bool,
    /// No shadow on the floor of the program's own rooms.
    pub no_floor_shadow: bool,
}

/// Where a picture is taken from.
#[derive(Clone, Copy, Debug)]
pub enum Eye {
    /// Through a camera of the scene.
    Through(ObjectId),
    /// From here, by the lens of a camera of the scene.
    At(Camera, ObjectId),
}

/// What is to be taken a picture of, and how.
#[derive(Clone, Copy)]
pub struct Shot<'a> {
    pub eye: Eye,
    /// The view the document was last worked in: how far off its subject was
    /// is where the exposure is metered.
    pub looking_from: Camera,
    pub settings: &'a RenderSettings,
    pub look: &'a Look,
    /// Objects that are not in the picture.
    pub aside: &'a [ObjectId],
    /// How long the shutter is open, as a share of a frame, for what moves
    /// meanwhile to be blurred; zero for an instant.
    pub shutter: f64,
    /// How many seconds after the last picture this one is, where it goes on
    /// from that: the exposure then goes over from the one to the other as an
    /// eye gets used to another room, and does not flicker. None for one that
    /// stands on its own.
    pub after: Option<f64>,
    /// Whether the picture's passes are wanted: for a compositor, or to look
    /// at.
    pub passes: bool,
    /// And each lamp's light apart in them, for the light mixer.
    pub mix: bool,
    /// Set when nobody wants the picture any more, for the denoiser, which
    /// asks nobody.
    pub off: Option<&'a Arc<AtomicBool>>,
}

/// Whether to go on with a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Go {
    /// On, keeping the device no longer than this at a time: a window that is
    /// being used wants it back sooner.
    On(Duration),
    /// No further: what there is so far is the picture.
    Stop,
    /// No further, and nobody wants it.
    Drop,
}

/// How far a picture is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Step {
    /// The device is still being made ready for this scene.
    pub preparing: bool,
    /// Which moment of the open shutter, from zero, and of how many.
    pub moment: u32,
    pub moments: u32,
    /// Which band of the picture, from zero, and of how many: a large one is
    /// not traced in one piece.
    pub band: u32,
    pub bands: u32,
    /// The samples each of the band's pixels has, and how many it is to have.
    pub samples: u32,
    pub asked: u32,
    /// They are all in, and the noise is being taken away.
    pub denoising: bool,
}

impl Step {
    /// How much of the picture that is, from nought to one.
    pub fn share(&self) -> f32 {
        let band = (self.samples as f32 / self.asked.max(1) as f32).min(1.0);
        (self.band as f32 + band) / self.bands.max(1) as f32
    }
}

/// How long the parts of a picture took.
#[derive(Clone, Copy, Debug, Default)]
pub struct Took {
    /// Running the modifiers, and handing the scene to the device.
    pub scene: Duration,
    /// Building the shader for what the scene has in it.
    pub shader: Duration,
    /// Tracing.
    pub samples: Duration,
    /// Taking the noise away.
    pub denoise: Duration,
    /// Bringing the picture, and its passes, back from the device.
    pub read: Duration,
}

/// A picture.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Rows from the top.
    pub rgba: Vec<u8>,
    /// How many samples each pixel is the mean of, at most; none where the
    /// device cannot trace, and the picture is the rasterised view's.
    pub samples: u32,
    /// Whether it has all that were asked for.
    pub finished: bool,
    pub passes: Option<Arc<Passes>>,
    pub took: Took,
}

/// A picture's passes, and whom the numbers in them stand for.
pub struct Passes {
    pub layers: RenderPasses,
    /// The objects' names, by [`RenderPasses::mesh_ids`] — which count from
    /// one: zero is nobody.
    pub objects: Vec<String>,
    /// The materials', by [`RenderPasses::material_ids`], which do too.
    pub materials: Vec<String>,
    /// Where the light of each of [`RenderPasses::lights`] is from.
    pub channels: Vec<Channel>,
    /// What each channel of the light in the layers is times: the exposure
    /// and the white balance.
    pub gain: [f32; 3],
}

/// How a shot is looked at.
fn display_of(shot: &crate::scenelights::Shot, view: kreate_math::ViewTransform) -> Display {
    Display {
        view,
        exposure: shot.exposure as f32,
        white: shot.white,
    }
}

/// How the noise is taken away.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter {
    None,
    /// Open Image Denoise.
    Oidn,
    /// The view's own, where that is not installed.
    Own,
}

/// Why a picture was not traced to its end.
enum Halt {
    Stopped,
    Dropped,
    Failed(String),
}

impl From<String> for Halt {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// How a picture is cut for the device: in bands across it, one below another
/// and all of a height but the last — one, if it can take the whole.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bands {
    size: (u32, u32),
    rows: u32,
}

impl Bands {
    fn of(size: (u32, u32), pixels: u64) -> Self {
        let most = (pixels / u64::from(size.0)).clamp(8, u64::from(u32::MAX)) as u32;
        // Of like heights, and not a last one of a few rows; and in eights, as
        // the tracer's groups are.
        let count = size.1.div_ceil(most);
        Self {
            size,
            rows: size.1.div_ceil(count).next_multiple_of(8),
        }
    }

    fn count(&self) -> u32 {
        self.size.1.div_ceil(self.rows)
    }

    /// The top row of band `i`, and how many it has.
    fn band(&self, i: u32) -> (u32, u32) {
        let top = i * self.rows;
        (top, self.rows.min(self.size.1 - top))
    }
}

/// How much the device is given at a time.
///
/// Two pieces are always with it, so that it begins one as it ends the other
/// and never waits for this side; how large they are goes by how long the last
/// one took.
#[derive(Default)]
struct Pace {
    /// What it has not finished, the oldest first: when it was sent, how many
    /// pixels' samples it is, and by which shader.
    flying: VecDeque<(wgpu::SubmissionIndex, Instant, f64, u32)>,
    landed: Option<Instant>,
    /// The shader in use, as the viewport counts them.
    shader: u32,
    /// Seconds a pixel's sample took by it in the last piece.
    each: Option<f64>,
    /// The largest piece it has come back with, of late.
    largest: f64,
}

impl Pace {
    /// A picture begins: the device does something else again for a while, and
    /// how fast it was is held to be so only up to a point.
    fn begin(&mut self) {
        let first = match self.each {
            Some(_) => NEXT_PIECE,
            None => FIRST_PIECE,
        };
        self.largest = first / GROWTH;
    }

    /// What is sent from here on is traced by `shader`: of another than the
    /// last nothing is known.
    fn by(&mut self, shader: u32) {
        if self.shader != shader {
            self.shader = shader;
            self.each = None;
            self.begin();
        }
    }

    /// How many pixels' samples to send now, if the device may be kept
    /// `longest` and a whole sample of the picture is `whole` of them.
    fn next(&self, longest: Duration, whole: f64) -> f64 {
        let most = self.largest * GROWTH;
        let Some(each) = self.each else {
            return most;
        };
        let longest = longest.as_secs_f64();
        let fits = longest / each;
        if fits >= whole {
            return fits.min(most);
        }
        (longest.min(PART) / each).min(most)
    }

    fn sent(&mut self, submission: wgpu::SubmissionIndex, pixels: f64) {
        let piece = (submission, Instant::now(), pixels, self.shader);
        self.flying.push_back(piece);
    }

    /// Waits until the device has no more than `left` of the pieces.
    fn land(&mut self, device: &wgpu::Device, left: usize) -> Result<(), String> {
        while self.flying.len() > left {
            let Some((submission, sent, pixels, shader)) = self.flying.pop_front() else {
                break;
            };
            kreate_render::wait::finished(device, &submission)?;
            let now = Instant::now();
            // It began when it was sent, or when the one before was done.
            let began = self.landed.map_or(sent, |landed| landed.max(sent));
            let took = now.duration_since(began).as_secs_f64();
            if shader == self.shader {
                self.each = Some((took / pixels.max(1.0)).max(1e-12));
                self.largest = self.largest.max(pixels);
            }
            self.landed = Some(now);
        }
        Ok(())
    }
}

/// An object as a device that cannot trace draws it.
struct Drawn {
    mesh: Arc<GpuMesh>,
    transform: glam::DAffine3,
    material: u32,
    slots: Vec<u32>,
    /// Which lamps it is for: see [`Lamps::class_of`].
    class: u32,
}

/// What the environment on the device was made from.
#[derive(Clone, PartialEq)]
enum Sky {
    Studio(Studio),
    Scene(Option<crate::environment::EnvironmentKey>),
}

/// Takes pictures.
pub struct Stills {
    pub gpu: Gpu,
    pub viewport: Viewport,
    /// Whether the device traces: Windows' own, that stands in for one, only
    /// rasterises.
    traced: bool,
    /// What the viewport draws into, a band at a time.
    target: wgpu::Texture,
    /// The whole picture, where it is made in more than one band.
    whole: Option<wgpu::Texture>,
    /// What is kept from one evaluation to the next. A window hands over its
    /// own, and nothing it has worked out is worked out again.
    pub evaluator: Evaluator,
    pub shapes: traced::Shapes,
    materials: Option<Materials>,
    key: Option<traced::Key>,
    sky: Option<Sky>,
    /// The objects on the device, in the order the passes number them by.
    objects: Vec<ObjectId>,
    /// The same as meshes, where the device cannot trace.
    drawn: Vec<Drawn>,
    /// Whose light goes to which of the mixer's channels.
    channels: Vec<Channel>,
    camera: Camera,
    /// What the picture's exposure is worked out from.
    metering: Option<Metering>,
    /// And the light the last one was exposed for.
    adapting: Adapting,
    pace: Pace,
}

/// The camera a picture of `doc` is taken through: the one named, or the one
/// this frame's marker cuts to, the active one, or the first there is.
pub fn camera_of(doc: &Document, name: Option<&str>) -> Option<ObjectId> {
    let cameras = || {
        doc.objects()
            .filter(|(_, o)| matches!(o.data, ObjectData::Camera(_)))
    };
    if let Some(name) = name {
        return cameras().find(|(_, o)| o.name == name).map(|(id, _)| id);
    }
    doc.camera_at(doc.playback.frame)
        .or_else(|| doc.selection.active.filter(|a| doc.is_camera(*a)))
        .or_else(|| cameras().next().map(|(id, _)| id))
}

/// The scene camera that `object` is, if it is one.
fn scene_camera(doc: &Document, object: ObjectId) -> Option<&kreate_scene::Camera> {
    match doc.object(object).map(|o| &o.data) {
        Some(ObjectData::Camera(c)) => doc.camera(*c),
        _ => None,
    }
}

/// The viewport's camera, seeing what the scene camera `object` sees in a
/// picture `aspect` times as wide as it is high. `from` is the view it is
/// entered from: the distance to what it turns about is kept.
pub fn view_through(doc: &Document, object: ObjectId, from: Camera, aspect: f64) -> Camera {
    let (_, rotation, eye) = doc.world_transform(object).to_scale_rotation_translation();
    let mut to = from;
    to.rotation = rotation.normalize();
    to.shift_x = 0.0;
    to.shift_y = 0.0;
    to.projection = kreate_render::Projection::Perspective;
    to.distance = from.distance.max(1.0);
    if let Some(camera) = scene_camera(doc, object) {
        to.shift_x = camera.shift_x;
        to.shift_y = camera.shift_y;
        let fov = camera.fov_y(aspect);
        if fov.is_finite() && fov > 0.0 {
            to.fov_y = fov;
        }
        if camera.projection == kreate_scene::camera::Projection::Orthographic {
            to.projection = kreate_render::Projection::Orthographic;
            let aspect = if aspect.is_finite() && aspect > 1e-6 {
                aspect
            } else {
                1.0
            };
            let height = (camera.ortho_scale / aspect).max(1e-4);
            let half = (to.fov_y * 0.5).tan().max(1e-4);
            to.distance = (height / (2.0 * half)).max(1e-4);
        }
    }
    to.pivot = eye + to.forward() * to.distance;
    to
}

/// The path tracer's lens for the scene camera `object`, if it has an
/// aperture.
pub fn lens_of(doc: &Document, object: ObjectId) -> Option<kreate_render::pathtrace::Lens> {
    let camera = scene_camera(doc, object)?;
    let f = camera.f_stop?;
    Some(kreate_render::pathtrace::Lens {
        radius: (camera.focal_length_mm / 1000.0 / f / 2.0) as f32,
        focus: camera.focus_distance as f32,
    })
}

/// How long the shutter of the scene camera `object` is open, as a share of a
/// frame.
pub fn shutter_of(doc: &Document, object: ObjectId) -> f64 {
    scene_camera(doc, object).map_or(0.0, |c| c.shutter)
}

/// How many moments of an open shutter a picture of `samples` is the mean of,
/// each with its share of them. As many as there can be: what moves is a row
/// of copies where they are few, and moving it on takes the device no time to
/// speak of. A thing that `bends` is made anew for each, which does.
fn moments_of(samples: u32, bends: bool) -> u32 {
    match bends {
        false => samples.clamp(4, 128),
        true => (samples / 4).clamp(4, 32),
    }
}

/// The moment to trace as the `turn`th of `moments`: how far from the middle
/// of the time the shutter is open, as a share of it.
///
/// The middle first, which is what the picture is exposed for, and each after
/// it far from the ones before: a picture stopped half way is a blur of half
/// as many copies, not the first half of the way.
fn moment_at(turn: u32, moments: u32) -> f64 {
    let bits = moments.next_power_of_two().trailing_zeros();
    // The bits of a number the other way round go up and down by halves,
    // quarters, eighths. Those past the last moment are left out.
    let place = (0..1u32 << bits)
        .map(|i| i.reverse_bits().checked_shr(32 - bits).unwrap_or(0))
        .filter(|i| *i < moments)
        .nth(turn as usize)
        .unwrap_or(0);
    let place = (place + moments / 2) % moments.max(1);
    (f64::from(place) + 0.5) / f64::from(moments.max(1)) - 0.5
}

/// Asks whether to go on, and how long the device may be kept if so.
fn ask(
    going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    step: &Step,
    shown: &wgpu::Texture,
) -> Result<Duration, Halt> {
    match going(step, shown) {
        Go::On(longest) => Ok(longest),
        Go::Stop => Err(Halt::Stopped),
        Go::Drop => Err(Halt::Dropped),
    }
}

impl Stills {
    /// On this machine's fastest graphics device, taken for this alone.
    pub fn new() -> Result<Self, String> {
        let opts = kreate_render::GpuOptions::default();
        let (gpu, _) =
            pollster::block_on(Gpu::start(&opts, |_| Ok(None))).map_err(|e| e.to_string())?;
        Ok(Self::beside(gpu))
    }

    /// On a device that others use besides: the window's.
    pub fn beside(gpu: Gpu) -> Self {
        let traced = gpu.info.can_path_trace();
        let mut v = Viewport::new(&gpu.device, FORMAT, 1, 1);
        v.apply_quality_profile(gpu.caps.quality_profile());
        v.path_trace_allowed = traced;
        v.path_trace = traced;
        v.traced_only = traced;
        v.path_trace_carry = false;
        // How much is traced at a time goes by how fast the shader is.
        v.path_trace_keep_shader = true;
        // The scene is traced once all there is to it is there; meanwhile it is
        // asked whether to go on. A device that only rasterises is waited for.
        v.build_aside = traced;
        v.shading = ShadingMode::Rendered;
        v.show_grid = false;
        v.show_wireframe = false;
        v.show_outline = false;
        v.needs_pick_depth = false;
        let target = target(&gpu.device, (1, 1));
        Self {
            gpu,
            viewport: v,
            traced,
            target,
            whole: None,
            evaluator: Evaluator::default(),
            shapes: traced::Shapes::default(),
            materials: None,
            key: None,
            sky: None,
            objects: Vec::new(),
            drawn: Vec::new(),
            channels: Vec::new(),
            camera: Camera::default(),
            metering: None,
            adapting: Adapting::default(),
            pace: Pace::default(),
        }
    }

    /// Takes a picture of `doc` at the frame it is at. `going` is asked again
    /// and again whether to go on, and told how far it is and where the
    /// picture can be seen as it comes.
    ///
    /// `None` when there is none: it was stopped before a sample was in, or
    /// nobody wanted it any more.
    pub fn take(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<Option<Picture>, String> {
        if !self.traced {
            return self.rasterise(doc, shot, going);
        }
        let frame = doc.playback.frame;
        let moments = if shot.shutter > 0.0 {
            moments_of(shot.settings.samples, self.bends(doc, shot))
        } else {
            1
        };
        let taken = self.trace(doc, shot, moments, going);
        if moments > 1 {
            // The clock goes back to where it was.
            evaluate::pose(doc, frame);
            evaluate::settle(doc);
        }
        taken
    }

    /// Whether anything has another shape when the shutter closes than it had
    /// when it opened, and not only another place.
    fn bends(&mut self, doc: &mut Document, shot: &Shot<'_>) -> bool {
        let frame = doc.playback.frame;
        let [opened, closed] = [-0.5, 0.5].map(|at| {
            evaluate::pose(doc, frame + shot.shutter * at);
            evaluate::settle(doc);
            self.evaluator.run(doc, shot.aside)
        });
        evaluate::pose(doc, frame);
        opened.len() != closed.len()
            || opened
                .iter()
                .zip(&closed)
                .any(|((a, was), (b, is))| a != b || !Arc::ptr_eq(was, is))
    }

    fn trace(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        moments: u32,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<Option<Picture>, String> {
        let limits = self.gpu.device.limits();
        let room = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
            / 96;
        let pixels = u64::from(self.gpu.caps.quality_profile().path_trace_pixels).min(room);
        let bands = Bands::of(self.size_of(shot.settings), pixels);
        let filter = match shot.settings.denoise {
            false => Filter::None,
            true if oidn::available() => Filter::Oidn,
            true => Filter::Own,
        };
        self.fit(bands);
        self.dress(shot, bands.count() > 1);
        let v = &mut self.viewport;
        v.path_trace_hold = moments > 1;
        v.path_trace_denoise = filter == Filter::Own;
        let each = shot.settings.samples.max(1).div_ceil(moments);
        let mut step = Step {
            moments,
            bands: bands.count(),
            asked: each * moments,
            ..Step::default()
        };
        let mut took = Took::default();
        let mut gathered = None;
        let traced = self.gather(doc, shot, bands, &mut step, &mut took, &mut gathered, going);
        let finished = match traced {
            Ok(()) => true,
            Err(Halt::Stopped) => false,
            Err(Halt::Dropped) => return Ok(None),
            Err(Halt::Failed(why)) => return Err(why),
        };
        let samples = match &gathered {
            Some(_) if finished => step.asked,
            Some(_) => step.samples.max(1),
            None => self.viewport.path_trace_samples(),
        };
        if samples == 0 {
            return Ok(None);
        }
        step.denoising = filter != Filter::None;
        if going(&step, self.shown()) == Go::Drop {
            return Ok(None);
        }
        let at = Instant::now();
        let gathered = match gathered {
            Some(mut all) => {
                if !self.develop(shot, bands, filter, &mut all)? {
                    return Ok(None);
                }
                Some(all).filter(|all| all.height == bands.size.1)
            }
            None => {
                if filter == Filter::Oidn && !self.clean(shot, samples)? {
                    return Ok(None);
                }
                None
            }
        };
        took.denoise = at.elapsed();
        let at = Instant::now();
        let rgba = self.read(bands.size, shot.settings.transparent_background)?;
        let passes = match shot.passes {
            true if bands.count() == 1 || gathered.is_some() => self.passes(doc, gathered)?,
            _ => None,
        };
        took.read = at.elapsed();
        Ok(Some(Picture {
            width: bands.size.0,
            height: bands.size.1,
            rgba,
            samples,
            finished,
            passes,
            took,
        }))
    }

    /// The size a picture is made at: the settings', if a device has it.
    fn size_of(&self, settings: &RenderSettings) -> (u32, u32) {
        let most = self.gpu.device.limits().max_texture_dimension_2d;
        (
            settings.width.clamp(16, most),
            settings.height.clamp(16, most),
        )
    }

    /// Makes room for a picture.
    fn fit(&mut self, bands: Bands) {
        let device = &self.gpu.device;
        let size = |t: &wgpu::Texture| (t.width(), t.height());
        if size(&self.target) != bands.size {
            self.target = target(device, bands.size);
            self.viewport.resize(device, bands.size.0, bands.size.1);
        }
        if bands.count() == 1 {
            self.whole = None;
        } else if self.whole.as_ref().map(size) != Some(bands.size) {
            self.whole = Some(target(device, bands.size));
        }
    }

    /// Where the picture can be seen as it comes.
    fn shown(&self) -> &wgpu::Texture {
        self.whole.as_ref().unwrap_or(&self.target)
    }

    /// Sets the viewport to the settings and the look. What a lens does to a
    /// whole picture — glow, dark corners — is not done to one of its `parts`.
    fn dress(&mut self, shot: &Shot<'_>, parts: bool) {
        let v = &mut self.viewport;
        v.show_ground_shadow = !shot.look.no_floor_shadow;
        v.show_bloom = !shot.look.no_bloom && !parts;
        v.optics_settings = match parts {
            true => Default::default(),
            false => shot.look.optics,
        };
        v.path_trace_bounces = shot.settings.bounces;
        v.path_trace_mix = shot.passes && shot.mix;
        v.transparent_background = shot.settings.transparent_background;
        v.path_trace_noise_threshold = quiet_enough(shot.settings.samples);
    }

    /// Traces every band, `gathered` taking them in where there are several.
    #[allow(clippy::too_many_arguments)]
    fn gather(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        bands: Bands,
        step: &mut Step,
        took: &mut Took,
        gathered: &mut Option<Gathered>,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<(), Halt> {
        let frame = doc.playback.frame;
        for band in 0..bands.count() {
            let (top, rows) = bands.band(band);
            (step.band, step.samples) = (band, 0);
            let v = &mut self.viewport;
            v.path_trace_tile = (bands.count() > 1).then_some([0, top, bands.size.0, bands.size.1]);
            v.set_render_size(bands.size.0, rows);
            self.pace.begin();
            let traced = self.trace_band(doc, shot, bands.size, frame, step, took, going);
            if matches!(traced, Err(Halt::Dropped | Halt::Failed(_))) {
                return traced;
            }
            let at = Instant::now();
            let device = &self.gpu.device;
            self.pace.land(device, 0)?;
            step.samples = self.viewport.path_trace_samples();
            took.samples += at.elapsed();
            if bands.count() > 1 && step.samples > 0 {
                let part = self.read_band(shot.passes)?;
                match gathered {
                    Some(above) => above.append(part),
                    None => *gathered = Some(part),
                }
            }
            traced?;
        }
        Ok(())
    }

    /// Traces one band: at each moment the shutter is open, its share of the
    /// samples.
    #[allow(clippy::too_many_arguments)]
    fn trace_band(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        size: (u32, u32),
        frame: f64,
        step: &mut Step,
        took: &mut Took,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<(), Halt> {
        let moments = step.moments;
        for moment in 0..moments {
            step.moment = moment;
            let at = Instant::now();
            if moments > 1 {
                evaluate::pose(doc, frame + shot.shutter * moment_at(moment, moments));
                evaluate::settle(doc);
            }
            if step.band == 0 || moments > 1 {
                self.set_scene(doc, shot, size, moment == 0 && step.band == 0)?;
            }
            took.scene += at.elapsed();
            let at = Instant::now();
            self.make_ready(step, going)?;
            took.shader += at.elapsed();
            let at = Instant::now();
            if moment == 0 {
                if step.band == 0 {
                    self.meter(shot, size, step, going)?;
                }
                self.viewport.restart_accumulation();
            }
            let sampled = self.sample(step.asked / moments * (moment + 1), step, going);
            took.samples += at.elapsed();
            sampled?;
        }
        Ok(())
    }

    /// Exposes the picture for the light there is in it, where its camera goes
    /// by that and not only by the light at its subject.
    fn meter(
        &mut self,
        shot: &Shot<'_>,
        size: (u32, u32),
        step: &Step,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<(), Halt> {
        let Some(metering) = self.metering.take().filter(Metering::reads_picture) else {
            return Ok(());
        };
        let read = self.glance(size, step, going)?;
        if shot.after.is_none() {
            self.adapting = Adapting::default();
        }
        let read = read.map(|lux| {
            let seconds = shot.after.unwrap_or_default();
            self.adapting.to(f64::from(lux), seconds)
        });
        let display = display_of(&metering.shot(read), shot.look.view);
        self.viewport.set_display(&self.gpu.queue, display);
        Ok(())
    }

    /// How much light the surfaces in the picture stand in, in lux, by a small
    /// one of a few samples: as sure of that as the whole picture is, and for
    /// a fast device a matter of milliseconds.
    fn glance(
        &mut self,
        size: (u32, u32),
        step: &Step,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<Option<f32>, Halt> {
        let (device, queue) = (self.gpu.device.clone(), self.gpu.queue.clone());
        let v = &mut self.viewport;
        let (region, tile) = (v.render_size(), v.path_trace_tile.take());
        let scale = (f64::from(GLANCE) / f64::from(size.0.max(size.1))).min(1.0);
        let small = |side: u32| ((f64::from(side) * scale) as u32).max(1);
        let (width, height) = (small(size.0), small(size.1));
        v.set_render_size(width, height);
        // No light is too bright for a picture that is not exposed yet.
        let unexposed = Display {
            exposure: -60.0,
            ..v.display()
        };
        v.set_display(&queue, unexposed);
        v.restart_accumulation();
        // Not where the picture is seen as it comes.
        let aside = view_of(&target(&device, (width, height)));
        let shown = self.shown().clone();
        let seen = self.trace_to(GLANCES, &aside, None, &mut |_| ask(going, step, &shown));
        let light = seen.and_then(|()| {
            self.pace.land(&device, 0)?;
            Ok(self.viewport.read_light_in_picture(&device, &queue)?)
        });
        self.viewport.path_trace_tile = tile;
        self.viewport.set_render_size(region.0, region.1);
        if light.is_err() {
            // Nor is what there is of it the picture.
            self.viewport.restart_accumulation();
        }
        light
    }

    /// Waits for the shader this scene is traced with, which is built beside.
    fn make_ready(
        &mut self,
        step: &mut Step,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<(), Halt> {
        let (device, queue) = (self.gpu.device.clone(), self.gpu.queue.clone());
        while !self.viewport.path_trace_prepared(&device, &queue) {
            step.preparing = true;
            ask(going, step, self.shown())?;
            std::thread::sleep(Duration::from_millis(10));
        }
        step.preparing = false;
        match self.viewport.path_trace_failure() {
            Some(why) => Err(Halt::Failed(why)),
            None => Ok(()),
        }
    }

    /// Traces until every pixel has `to` samples.
    fn sample(
        &mut self,
        to: u32,
        step: &mut Step,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<(), Halt> {
        let view = view_of(&self.target);
        let shown = self.shown().clone();
        let band = Some(step.band);
        self.trace_to(to, &view, band, &mut |samples| {
            step.samples = samples;
            ask(going, step, &shown)
        })?;
        step.samples = self.viewport.path_trace_samples();
        Ok(())
    }

    /// The same onto `view`, a piece at a time, each put in its place in the
    /// whole picture if it is of a `band` of that. `on` is told how many
    /// samples there are, and says how long the device may be kept.
    fn trace_to(
        &mut self,
        to: u32,
        view: &wgpu::TextureView,
        band: Option<u32>,
        on: &mut dyn FnMut(u32) -> Result<Duration, Halt>,
    ) -> Result<(), Halt> {
        let (device, queue) = (self.gpu.device.clone(), self.gpu.queue.clone());
        let (width, height) = self.viewport.render_size();
        let whole = f64::from(width) * f64::from(height);
        self.viewport.sample_cap = Some(to);
        loop {
            let samples = self.viewport.path_trace_samples();
            if samples >= to {
                return Ok(());
            }
            let longest = on(samples)?;
            // One made for more than the scene has gives way to the scene's
            // own as soon as that is built.
            self.viewport.path_trace_prepared(&device, &queue);
            self.pace.by(self.viewport.path_trace_shader());
            let share = self.pace.next(longest, whole) / whole;
            let v = &mut self.viewport;
            v.path_trace_batch = (share as u32).clamp(1, MAX_BATCH);
            v.path_trace_rows = if share < 1.0 {
                ((share * f64::from(height)) as u32).max(8)
            } else {
                0
            };
            let sent = self.draw(view, band);
            let pixels = f64::from(self.viewport.path_trace_share()) * whole;
            self.pace.sent(sent, pixels);
            self.pace.land(&device, 1)?;
        }
    }

    /// What the band just traced has gathered, filtered if the view does that.
    fn read_band(&self, passes: bool) -> Result<Gathered, String> {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let mut part = self.viewport.read_traced(device, queue, passes)?;
        if self.viewport.path_trace_denoise {
            part.color = self
                .viewport
                .read_light(device, queue, Display::default())?
                .into_par_iter()
                .map(|[r, g, b, a]| match a > 1e-4 {
                    true => [r / a, g / a, b / a],
                    false => [0.0; 3],
                })
                .collect();
        }
        Ok(part)
    }

    /// Takes the noise from a picture in one piece, which `samples` were
    /// traced for. False when it was called off.
    fn clean(&mut self, shot: &Shot<'_>, samples: u32) -> Result<bool, String> {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let v = &mut self.viewport;
        // Drawn once more, and nothing traced for it.
        v.sample_cap = Some(samples);
        match v.clean_traced(device, queue, shot.off) {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(why) => {
                // The view's own filter, which wants a sample to go with.
                tracing::warn!("Open Image Denoise: {why}; the view's own filter is used");
                v.path_trace_denoise = true;
                v.sample_cap = Some(samples + 1);
            }
        }
        let view = view_of(&self.target);
        self.draw(&view, Some(0));
        Ok(true)
    }

    /// Makes the picture of what was gathered band by band: the noise taken
    /// from the whole of it, or it would show where they meet, and the glow
    /// and the lens put on. False when it was called off.
    fn develop(
        &mut self,
        shot: &Shot<'_>,
        bands: Bands,
        filter: Filter,
        all: &mut Gathered,
    ) -> Result<bool, String> {
        if filter == Filter::Oidn {
            let mut clean = vec![[0.0; 3]; all.color.len()];
            let noisy = oidn::Noisy {
                width: all.width as usize,
                height: all.height as usize,
                color: &all.color,
                albedo: &all.albedo,
                normal: &all.normal,
            };
            match oidn::denoise_unless(shot.off, &noisy, oidn::Care::Finished, &mut clean) {
                Ok(true) => all.color = clean,
                Ok(false) => return Ok(false),
                Err(why) => tracing::warn!("Open Image Denoise: {why}; the noise is left in"),
            }
        }
        let mut light: Vec<[f32; 4]> = all
            .color
            .par_iter()
            .zip(&all.coverage)
            .map(|(c, a)| [c[0], c[1], c[2], *a])
            .collect();
        // Rows a picture that was stopped never got to are left out of it.
        light.resize(bands.size.0 as usize * bands.size.1 as usize, [0.0; 4]);
        self.dress(shot, false);
        let view = view_of(&self.target);
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        self.viewport
            .develop(device, queue, &view, bands.size, &light);
        Ok(true)
    }

    /// The picture's passes: of what was `gathered` band by band, or of what
    /// the device has.
    fn passes(
        &self,
        doc: &Document,
        gathered: Option<Gathered>,
    ) -> Result<Option<Arc<Passes>>, String> {
        let (device, queue, v) = (&self.gpu.device, &self.gpu.queue, &self.viewport);
        let display = v.display();
        let forward = self.camera.forward().as_vec3();
        let layers = match gathered {
            Some(all) => {
                let light = v.read_light(device, queue, display)?;
                RenderPasses::of_traced(all, light, display, forward)
            }
            None => v.read_passes(device, queue, display, forward)?,
        };
        let name = |id: &ObjectId| doc.object(*id).map(|o| o.name.clone());
        Ok(Some(Arc::new(Passes {
            channels: match layers.lights.is_empty() {
                true => Vec::new(),
                false => self.channels.clone(),
            },
            gain: display.gain(),
            layers,
            objects: self
                .objects
                .iter()
                .map(|id| name(id).unwrap_or_default())
                .collect(),
            materials: self
                .materials
                .as_ref()
                .map(|m| m.names_by_index(doc))
                .unwrap_or_default(),
        })))
    }

    /// The picture of a device that cannot trace: the rasterised view's.
    fn rasterise(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        going: &mut dyn FnMut(&Step, &wgpu::Texture) -> Go,
    ) -> Result<Option<Picture>, String> {
        let mut took = Took::default();
        let at = Instant::now();
        let bands = Bands::of(self.size_of(shot.settings), u64::MAX);
        self.fit(bands);
        self.dress(shot, false);
        self.viewport.set_render_size(bands.size.0, bands.size.1);
        self.set_scene(doc, shot, bands.size, true)?;
        self.viewport.restart_accumulation();
        took.scene = at.elapsed();
        let at = Instant::now();
        let view = view_of(&self.target);
        let mut step = Step {
            moments: 1,
            bands: 1,
            asked: kreate_render::accum::SAMPLES,
            ..Step::default()
        };
        let mut finished = true;
        loop {
            match going(&step, self.shown()) {
                Go::On(_) => {}
                Go::Stop if step.samples == 0 => return Ok(None),
                Go::Stop => {
                    finished = false;
                    break;
                }
                Go::Drop => return Ok(None),
            }
            let sent = self.draw(&view, Some(0));
            kreate_render::wait::finished(&self.gpu.device, &sent)?;
            step.samples += 1;
            if !self.viewport.accumulating() {
                break;
            }
        }
        took.samples = at.elapsed();
        let at = Instant::now();
        let rgba = self.read(bands.size, shot.settings.transparent_background)?;
        let passes = if shot.passes {
            self.passes(doc, None)?
        } else {
            None
        };
        took.read = at.elapsed();
        Ok(Some(Picture {
            width: bands.size.0,
            height: bands.size.1,
            rgba,
            samples: 0,
            finished,
            passes,
            took,
        }))
    }

    /// Hands the device whatever of the scene it does not have already.
    fn set_scene(
        &mut self,
        doc: &mut Document,
        shot: &Shot<'_>,
        size: (u32, u32),
        expose: bool,
    ) -> Result<(), String> {
        let evaluated = self.evaluator.run(doc, shot.aside);
        let doc = &*doc;
        let aspect = f64::from(size.0) / f64::from(size.1);
        let (camera, lens) = match shot.eye {
            Eye::Through(camera) => (view_through(doc, camera, shot.looking_from, aspect), camera),
            Eye::At(view, camera) => (view, camera),
        };
        self.camera = camera;
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let v = &mut self.viewport;
        v.path_trace_lens = lens_of(doc, lens);

        // The light: the scene's own, or the program's for one that brings
        // none.
        let studio = scenelights::uses_studio(doc);
        v.studio_lit = studio;
        let preview = studio.then(|| shot.look.studio.preview(doc));
        v.backdrop = preview.as_ref().and_then(|p| p.backdrop);
        v.set_world(
            preview
                .as_ref()
                .map_or_else(|| scenelights::world_radiance(doc), |p| p.world),
        );
        let sky = match studio {
            true => Sky::Studio(shot.look.studio.clone()),
            false => Sky::Scene(crate::environment::key_of(
                doc,
                crate::environment::SKY_WIDTH,
            )),
        };
        if self.sky.as_ref() != Some(&sky) {
            let picture = match &sky {
                Sky::Studio(studio) => Some(studio.picture()?),
                Sky::Scene(key) => key
                    .as_ref()
                    .and_then(|key| crate::environment::picture_of(doc, key)),
            };
            match picture {
                Some((width, height, pixels)) => {
                    v.set_environment(device, queue, width, height, &pixels)
                }
                None => v.clear_environment(device, queue),
            }
            self.sky = Some(sky);
        }
        let (rotation, strength) = match &preview {
            Some(p) => (p.yaw, 1.0),
            None => crate::environment::shape_of(doc),
        };
        v.set_world_shape(queue, rotation, strength);

        let materials = Materials::compile(doc);
        let lamps = match &preview {
            Some(p) => Lamps::of_preview(p),
            None => Lamps::culled(doc, &Default::default(), camera.pivot),
        };
        let scene = traced::Scene {
            doc,
            evaluated: &evaluated,
            materials: &materials,
            lamps: &lamps,
        };
        self.channels = lamps.mixer();
        let shown = scene.shown();
        self.objects = shown.iter().map(|(id, _, _)| *id).collect();
        if self.traced {
            let key = scene.key();
            if self.key != Some(key) {
                let same_structure = self.key.map(|(s, _)| s) == Some(key.0);
                if !(same_structure && scene.refresh(&mut [&mut *v], queue)) {
                    scene.hand_to(&mut self.shapes, &mut [&mut *v], device, queue);
                }
                self.key = Some(key);
            }
        } else {
            materials.hand_to(&mut [&mut *v], device, queue);
            // Linked copies are drawn from one.
            let mut which = std::collections::HashMap::new();
            let mut meshes = Vec::new();
            for (_, mesh, _) in &shown {
                which.entry(Arc::as_ptr(mesh)).or_insert_with(|| {
                    meshes.push((mesh.as_ref(), glam::Vec4::ONE));
                    meshes.len() - 1
                });
            }
            let meshes: Vec<Arc<GpuMesh>> =
                GpuMesh::upload_all(device, queue, &v.layouts, &meshes, |_, _| ())
                    .into_iter()
                    .map(Arc::new)
                    .collect();
            self.drawn = shown
                .iter()
                .map(|(id, mesh, transform)| Drawn {
                    mesh: meshes[which[&Arc::as_ptr(mesh)]].clone(),
                    transform: *transform,
                    material: materials.index_of(doc, *id),
                    slots: materials.slots_of(doc, *id),
                    class: lamps.class_of(*id),
                })
                .collect();
        }
        self.materials = Some(materials);

        let views = std::iter::once((&mut *v, camera.eye()));
        lamps.hand_to(doc, views, device, queue);
        if expose {
            let time = kreate_math::SceneTime::new(doc.playback.frame, doc.playback.fps)
                .unwrap_or_default();
            let metering =
                Metering::of(doc, Some(lens), preview.as_ref(), time.rate(), camera.pivot);
            v.set_display(queue, display_of(&metering.shot(None), shot.look.view));
            self.metering = Some(metering);
        }
        let volumes = volumes_at(doc, doc.playback.frame);
        v.set_volumes(device, queue, &camera, &volumes);
        Ok(())
    }

    /// Draws the next samples, and hands them to the device; and a `band` of
    /// the picture goes to its place among the others.
    fn draw(&mut self, view: &wgpu::TextureView, band: Option<u32>) -> wgpu::SubmissionIndex {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let mut draws: Vec<Draw<'_>> = self
            .drawn
            .iter()
            .map(|d| {
                Draw::new(&d.mesh, d.transform)
                    .with_material(d.material)
                    .with_materials(&d.slots)
                    .with_light_class(d.class)
            })
            .collect();
        self.viewport
            .prepare(device, queue, &self.camera, &mut draws);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("still"),
        });
        self.viewport.render(&mut encoder, view, &draws);
        if let Some((whole, band)) = self.whole.as_ref().zip(band) {
            let (width, height) = self.viewport.render_size();
            let [_, top, _, _] = self.viewport.path_trace_tile.unwrap_or_default();
            debug_assert_eq!(top == 0, band == 0);
            let mut to = whole.as_image_copy();
            to.origin.y = top;
            encoder.copy_texture_to_texture(
                self.target.as_image_copy(),
                to,
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        queue.submit([encoder.finish()])
    }

    /// The picture's bytes, rows from the top.
    fn read(&self, (w, h): (u32, u32), transparent: bool) -> Result<Vec<u8>, String> {
        let device = &self.gpu.device;
        let row = (w * 4).div_ceil(256) * 256;
        let bytes = u64::from(row) * u64::from(h);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("still"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("still"),
        });
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            self.target.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        kreate_render::wait::mapped(device, &buffer, bytes)?;
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for line in buffer
            .slice(..)
            .get_mapped_range()
            .chunks_exact(row as usize)
        {
            rgba.extend_from_slice(&line[..(w * 4) as usize]);
        }
        if !transparent {
            // The target's alpha is the compositing's own affair.
            for p in rgba.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        }
        Ok(rgba)
    }
}

fn target(device: &wgpu::Device, (width, height): (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("still"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[SHOWN_AS],
    })
}

fn view_of(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The baked smoke and fire of `doc` at `frame`: each shown gas domain's
/// grid.
pub fn volumes_at(doc: &Document, frame: f64) -> Vec<kreate_render::volume::VolumeData<'_>> {
    doc.objects()
        .filter(|(id, _)| doc.is_shown(*id))
        .filter_map(|(_, o)| {
            let Some(kreate_scene::physics::Fluid::Domain(d)) = o.physics.fluid else {
                return None;
            };
            let (track, at) = doc.physics_cache.gas_at(o.uid, frame)?;
            Some(kreate_render::volume::VolumeData {
                cells: track.cells.map(|c| c as u32),
                smoke: &at.smoke,
                flame: &at.flame,
                min: track.bounds.min.as_dvec3(),
                max: track.bounds.max.as_dvec3(),
                smoke_color: d.smoke_color.as_vec3().to_array(),
                detail: d.detail as f32,
                time: (frame / doc.playback.fps.max(1.0)) as f32,
            })
        })
        .collect()
}

/// How quiet a pixel has to be for the path tracer to stop adding to it —
/// its mean's standard error as a share of the mean — by how many samples a
/// render asked for: a hundredth for the view and a quick render, less for
/// one asked for more, or the samples it asked for were never taken where
/// the picture was nearly, and not quite, clean.
pub fn quiet_enough(samples: u32) -> f32 {
    if samples >= 1024 {
        0.002
    } else if samples >= 256 {
        0.004
    } else {
        0.01
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_is_cut_in_bands_that_cover_it() {
        let whole = Bands::of((1920, 1080), 4_500_000);
        assert_eq!((whole.count(), whole.band(0)), (1, (0, 1080)));
        for (size, pixels) in [
            ((3840, 2160), 4_500_000),
            ((7680, 4320), 4_500_000),
            ((1001, 4999), 1_100_000),
            ((16384, 16384), 1_100_000),
        ] {
            let bands = Bands::of(size, pixels);
            let mut next = 0;
            for i in 0..bands.count() {
                let (top, rows) = bands.band(i);
                assert_eq!(top, next);
                assert!(rows > 0);
                // Eight more at the most, for the rounding.
                let most = pixels / u64::from(size.0) + 8;
                assert!(u64::from(rows) <= most, "{rows} of {most} at {size:?}");
                next += rows;
            }
            assert_eq!(next, size.1, "{size:?}");
        }
    }

    #[test]
    fn a_piece_is_as_large_as_the_device_has_shown_itself_fast() {
        let whole = 2_000_000.0;
        let long = Duration::from_millis(200);
        let mut pace = Pace::default();
        pace.begin();
        pace.by(1);
        assert_eq!(pace.next(long, whole), FIRST_PIECE);
        // Ten milliseconds a sample: twenty fit, but no more than four times
        // the largest that has come back.
        pace.each = Some(0.01 / whole);
        assert_eq!(pace.next(long, whole), FIRST_PIECE);
        pace.largest = whole;
        assert_eq!(pace.next(long, whole), 4.0 * whole);
        pace.largest = 10.0 * whole;
        assert!((pace.next(long, whole) / whole - 20.0).abs() < 1e-6);
        // A second a sample: a tenth of one at a time.
        pace.each = Some(1.0 / whole);
        assert!((pace.next(long, whole) / whole - 0.1).abs() < 1e-6);
        let short = Duration::from_millis(20);
        assert!((pace.next(short, whole) / whole - 0.02).abs() < 1e-6);
    }

    /// What a device has shown of one shader says nothing of the next, which
    /// its driver may have made in a hurry.
    #[test]
    fn a_shader_not_met_before_is_begun_with_a_little() {
        let whole = 2_000_000.0;
        let long = Duration::from_millis(200);
        let mut pace = Pace::default();
        pace.begin();
        pace.by(1);
        pace.each = Some(0.001 / whole);
        pace.largest = 10.0 * whole;
        // The next picture by the same one, in a bigger step.
        pace.begin();
        pace.by(1);
        assert_eq!(pace.next(long, whole), NEXT_PIECE);
        pace.by(2);
        assert_eq!(pace.next(long, whole), FIRST_PIECE);
        assert_eq!(pace.each, None);
    }

    #[test]
    fn a_shutter_opens_for_a_few_moments_at_least() {
        assert_eq!(moments_of(1, false), 4);
        assert_eq!(moments_of(64, false), 64);
        assert_eq!(moments_of(4096, false), 128);
        assert_eq!(moments_of(64, true), 16);
    }

    /// Every moment has its turn, as far apart as they can be from the first
    /// on: the first half of them are spread over the whole time.
    #[test]
    fn moments_are_taken_from_all_over_the_shutters_time() {
        for moments in [1, 4, 6, 32, 50, 64] {
            let n = f64::from(moments);
            let mut all: Vec<f64> = (0..moments).map(|i| moment_at(i, moments)).collect();
            assert!(all[0].abs() <= 0.5 / n + 1e-9, "{moments}: {}", all[0]);
            let half = &mut all[..(moments / 2) as usize];
            half.sort_by(f64::total_cmp);
            let gap = half.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
            assert!(gap <= 4.0 / n + 1e-9, "{moments}: {gap}");
            all.sort_by(f64::total_cmp);
            for (i, at) in all.iter().enumerate() {
                let even = (i as f64 + 0.5) / n - 0.5;
                assert!((at - even).abs() < 1e-9, "{moments}: {at} for {even}");
            }
        }
    }

    #[test]
    fn a_step_says_how_much_is_done() {
        let step = Step {
            band: 1,
            bands: 4,
            samples: 32,
            asked: 64,
            ..Step::default()
        };
        assert!((step.share() - 0.375).abs() < 1e-6);
        assert_eq!(Step::default().share(), 0.0);
    }
}
