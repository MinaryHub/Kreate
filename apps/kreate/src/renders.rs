//! Renders: what F12 and its kin make, what an assistant asks for, and what
//! the command line asks for.
//!
//! An [`Order`] is a copy of the document and what is wanted of it.
//! [`carry_out`] takes its pictures one after another with a [`Stills`] and
//! writes them out. A window has that done on a thread of its own
//! ([`Render`]) and is free meanwhile: the pictures are of the document as it
//! was when they were ordered.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use glam::DVec3;
use kreate_render::{Camera, Gpu, Projection};
use kreate_scene::render::{OutputFormat, RenderSettings};
use kreate_scene::{Document, ObjectId};

use crate::evaluate::{self, Evaluator};
use crate::stills::{self, Eye, Go, Look, Picture, Shot, Step, Stills};
use crate::traced::Shapes;

/// How long the device may be kept at a time while the window is being used,
/// and when it is not.
const BRIEFLY: Duration = Duration::from_millis(16);
const AT_LENGTH: Duration = Duration::from_millis(100);

/// How long after it was last touched a window counts as being used.
const IN_USE: Duration = Duration::from_millis(500);

/// How often the window hears how far a render is.
const TOLD_EVERY: Duration = Duration::from_millis(200);

/// Pixels a picture may have for its passes to be read only to be looked at: a
/// 4K one's are three quarters of a gigabyte.
const LOOKED_AT: u64 = 9_500_000;

/// And for each lamp's light to be kept apart in it, which is as much again
/// for every one of them.
const MIXED: u64 = 4_200_000;

/// A camera's way once round something, with as many stops as there are
/// pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub center: DVec3,
    /// How far from the middle, on the level.
    pub radius: f64,
    /// How far above it.
    pub height: f64,
    /// Where it sets out: the angle about Z.
    pub start: f64,
    pub stops: u32,
}

impl Orbit {
    /// The way round `center` that leads past `eye`, setting out from there.
    pub fn past(eye: DVec3, center: DVec3, stops: u32) -> Self {
        let off = eye - center;
        let level = off.truncate();
        Self {
            center,
            radius: level.length().max(0.25),
            height: off.z,
            // Straight above it there is no side to set out from: the front.
            start: if level.length_squared() > 1e-8 {
                off.y.atan2(off.x)
            } else {
                -std::f64::consts::FRAC_PI_2
            },
            stops: stops.clamp(4, 360),
        }
    }

    /// `camera` at the stop `i`, counted from zero, looking at the middle.
    pub fn aim(&self, mut camera: Camera, i: u32) -> Camera {
        let angle =
            self.start + f64::from(i) / f64::from(self.stops.max(1)) * std::f64::consts::TAU;
        let eye = self.center
            + DVec3::new(
                self.radius * angle.cos(),
                self.radius * angle.sin(),
                self.height,
            );
        let forward = (self.center - eye).normalize_or_zero();
        let up = if forward.z.abs() > 0.99 {
            DVec3::Y
        } else {
            DVec3::Z
        };
        let right = forward.cross(up).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        camera.pivot = self.center;
        // To a camera that sees no perspective the distance is how much it
        // sees, and that stays.
        if camera.projection == Projection::Perspective {
            camera.distance = eye.distance(self.center).max(1e-3);
        }
        camera.rotation =
            glam::DQuat::from_mat3(&glam::DMat3::from_cols(right, up, -forward)).normalize();
        camera
    }
}

/// Which pictures of a document are wanted.
#[derive(Clone, Debug)]
pub enum What {
    /// One, of the moment it is at, in this file.
    Still(PathBuf),
    /// Its animation, from one frame to another.
    Frames(i32, i32),
    /// The moment it is at from all sides.
    Turntable(Orbit),
}

impl What {
    /// The number of each picture, for those that have one.
    fn numbers(&self) -> Vec<Option<i32>> {
        match self {
            Self::Still(_) => vec![None],
            Self::Frames(first, last) => (*first..=*last).map(Some).collect(),
            Self::Turntable(orbit) => (1..=orbit.stops as i32).map(Some).collect(),
        }
    }
}

/// A render as it is asked for.
#[derive(Clone)]
pub struct Order {
    /// The document as it is now.
    pub doc: Document,
    pub what: What,
    pub settings: RenderSettings,
    pub look: Look,
    /// The camera it is taken through, or none for the scene's own: the one
    /// the timeline's markers cut to.
    pub camera: Option<ObjectId>,
    /// The view the document was last worked in.
    pub looking_from: Camera,
    /// Objects that are not in the picture.
    pub aside: Vec<ObjectId>,
    /// Where files go when the settings name no place for them.
    pub folder: PathBuf,
    /// When it has to be over, and what there is by then is the picture.
    pub limit: Option<Duration>,
    /// Whether a picture that was stopped is written, as far as it got.
    pub partial: bool,
    /// Whether the last picture's passes are wanted to look at.
    pub passes: bool,
    /// What a window has worked out for the document already.
    pub evaluator: Evaluator,
    pub shapes: Shapes,
}

/// How far a render is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// Which picture is being made, from zero, and of how many.
    pub picture: u32,
    pub pictures: u32,
    /// Its number — a frame of the animation, a stop of the turntable — and
    /// the last one's.
    pub number: Option<(i32, i32)>,
    pub step: Step,
    pub elapsed: Duration,
    /// How much longer it will be, once that can be told.
    pub left: Option<Duration>,
}

impl Progress {
    /// How much of the whole render that is, from nought to one.
    pub fn share(&self) -> f32 {
        (self.picture as f32 + self.step.share()) / self.pictures.max(1) as f32
    }
}

/// Who a render is for: asked whether it is to go on, and told what becomes of
/// it.
pub trait Watch {
    /// How far it is, and where the picture can be seen as it comes, once
    /// there is something to be seen.
    fn going(&mut self, progress: &Progress, shown: Option<&wgpu::Texture>) -> Go;

    /// A picture is done.
    fn took(&mut self, _number: Option<i32>, _picture: &Picture) {}

    /// A file is there.
    fn wrote(&mut self, _path: &Path) {}
}

/// How a render ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// It was told to stop, or its time was up.
    Stopped,
    Failed(String),
}

/// What became of a render.
pub struct Ended {
    pub outcome: Outcome,
    /// What it wrote, in order.
    pub files: Vec<PathBuf>,
    /// The last picture it took.
    pub picture: Option<Arc<Picture>>,
}

impl Ended {
    /// It came to nothing, for this reason.
    pub fn failed(why: String) -> Self {
        Self {
            outcome: Outcome::Failed(why),
            files: Vec::new(),
            picture: None,
        }
    }
}

/// Tells how much longer something takes from how fast it went so far: since
/// the first sample, so that getting ready is not taken for a slow start.
#[derive(Default)]
struct Left(Option<(Instant, f32)>);

impl Left {
    fn at(&mut self, share: f32, now: Instant) -> Option<Duration> {
        if share <= 0.0 {
            return None;
        }
        let (since, from) = *self.0.get_or_insert((now, share));
        let done = share - from;
        (done > 0.02).then(|| {
            now.duration_since(since)
                .mul_f32(((1.0 - share) / done).max(0.0))
        })
    }
}

/// Takes the pictures of `order` and writes them. `off` is set when nobody
/// wants them any more, for the denoiser, which cannot ask.
///
/// Whatever stops it, the files it leaves are whole: a video that was stopped
/// plays what it has.
pub fn carry_out(
    stills: &mut Stills,
    order: Order,
    off: Option<&Arc<AtomicBool>>,
    watch: &mut dyn Watch,
) -> Ended {
    let film = matches!(order.what, What::Frames(..) | What::Turntable(_))
        .then(|| order.settings.video_path(&order.folder))
        .filter(|_| order.settings.video());
    // What is heard is what the scene's clock goes by; round a turntable it
    // stands still.
    let reel = match &order.what {
        What::Frames(first, _) if film.is_some() => match crate::sounds::tracks_of(&order.doc) {
            Ok(tracks) if tracks.is_empty() => None,
            Ok(tracks) => Some(crate::sounds::Reel::new(
                tracks,
                f64::from(*first),
                order.doc.playback.fps,
            )),
            Err(why) => return Ended::failed(why),
        },
        _ => None,
    };
    let film = film.map(|path| Film {
        path,
        fps: order.doc.playback.fps,
        quality: order.settings.video_quality,
        reel,
        video: None,
    });
    let format = order.settings.format;
    std::thread::scope(|threads| {
        // Written while the next one is taken, and no more than one waiting:
        // a large picture with its passes is a good part of a gigabyte.
        let (hand, pictures) = mpsc::sync_channel(0);
        let (written, files) = mpsc::channel();
        let unwanted = off.cloned().unwrap_or_default();
        let writer = std::thread::Builder::new()
            .name("render files".into())
            .spawn_scoped(threads, move || {
                write_all(&pictures, &written, format, film, &unwanted)
            });
        let writer = match writer {
            Ok(writer) => writer,
            Err(e) => return Ended::failed(e.to_string()),
        };
        let mut ended = take_all(stills, order, off, watch, hand, &files);
        match writer.join() {
            Ok(Ok(())) => {}
            Ok(Err(why)) => ended.outcome = Outcome::Failed(why),
            Err(panic) => std::panic::resume_unwind(panic),
        }
        for path in files.try_iter() {
            watch.wrote(&path);
            ended.files.push(path);
        }
        ended
    })
}

/// Takes the pictures one after another, and hands each on to be written.
fn take_all(
    stills: &mut Stills,
    order: Order,
    off: Option<&Arc<AtomicBool>>,
    watch: &mut dyn Watch,
    hand: mpsc::SyncSender<(PathBuf, Arc<Picture>)>,
    files: &mpsc::Receiver<PathBuf>,
) -> Ended {
    let Order {
        mut doc,
        what,
        settings,
        look,
        camera,
        looking_from,
        aside,
        folder,
        limit,
        partial,
        passes,
        evaluator,
        shapes,
    } = order;
    (stills.evaluator, stills.shapes) = (evaluator, shapes);
    let mut ended = Ended {
        outcome: Outcome::Done,
        files: Vec::new(),
        picture: None,
    };
    let started = Instant::now();
    let numbers = what.numbers();
    let last = numbers.last().copied().flatten();
    let pixels = u64::from(settings.width) * u64::from(settings.height);
    let (small, mixable) = (pixels <= LOOKED_AT, pixels <= MIXED);
    let mut left = Left::default();
    let mut seen = false;
    // What the picture before was taken through, and which it was.
    let mut before = None;
    for (i, number) in numbers.iter().copied().enumerate() {
        if let (What::Frames(..), Some(frame)) = (&what, number) {
            evaluate::pose(&mut doc, f64::from(frame));
            evaluate::settle(&mut doc);
        }
        // By the whole frame, not the moments its shutter is open, which reach
        // back into the frame before the cut.
        let Some(camera) = camera.or_else(|| stills::camera_of(&doc, None)) else {
            ended.outcome = Outcome::Failed("the scene has no camera".into());
            break;
        };
        let eye = match &what {
            What::Turntable(orbit) => {
                let aspect = f64::from(settings.width.max(1)) / f64::from(settings.height.max(1));
                let view = stills::view_through(&doc, camera, looking_from, aspect);
                Eye::At(orbit.aim(view, i as u32), camera)
            }
            _ => Eye::Through(camera),
        };
        // How long after it this one is, unless there is a cut between them.
        let after = before
            .replace((camera, number))
            .filter(|(through, _)| *through == camera)
            .and_then(|(_, last)| Some((number? - last?).abs()))
            .map(|frames| f64::from(frames) / doc.playback.fps.max(1.0));
        let shot = Shot {
            eye,
            looking_from,
            after,
            settings: &settings,
            look: &look,
            aside: &aside,
            // Nothing moves while the camera goes round it.
            shutter: match &what {
                What::Turntable(_) => 0.0,
                _ if !settings.motion_blur => 0.0,
                _ => stills::shutter_of(&doc, camera),
            },
            passes: settings.format == OutputFormat::Exr
                || passes && small && i + 1 == numbers.len(),
            // Of one picture: a film's would be eight times as large.
            mix: numbers.len() == 1 && mixable,
            off,
        };
        let mut going = |step: &Step, shown: &wgpu::Texture| {
            for path in files.try_iter() {
                watch.wrote(&path);
                ended.files.push(path);
            }
            let now = Instant::now();
            let mut progress = Progress {
                picture: i as u32,
                pictures: numbers.len() as u32,
                number: number.zip(last),
                step: *step,
                elapsed: now.duration_since(started),
                left: None,
            };
            progress.left = left.at(progress.share(), now);
            seen |= step.samples > 0;
            let told = watch.going(&progress, seen.then_some(shown));
            match told {
                Go::On(_) if limit.is_some_and(|limit| progress.elapsed >= limit) => Go::Stop,
                told => told,
            }
        };
        let picture = match stills.take(&mut doc, &shot, &mut going) {
            Ok(Some(picture)) => Arc::new(picture),
            Ok(None) => {
                ended.outcome = Outcome::Stopped;
                break;
            }
            Err(why) => {
                ended.outcome = Outcome::Failed(why);
                break;
            }
        };
        watch.took(number, &picture);
        let finished = picture.finished;
        // Of an animation that was stopped, the last frame that is whole.
        if finished || ended.picture.is_none() {
            ended.picture = Some(picture.clone());
        }
        if finished || partial {
            let to = match (&what, number) {
                (What::Still(path), _) => path.clone(),
                (_, number) => settings.frame_path(&folder, number.unwrap_or_default()),
            };
            // It takes no more when it could not write one, and says why.
            if hand.send((to, picture)).is_err() {
                break;
            }
        }
        if !finished {
            ended.outcome = Outcome::Stopped;
            break;
        }
    }
    ended
}

/// An animation in one file.
struct Film {
    path: PathBuf,
    fps: f64,
    quality: u32,
    /// What is heard along it.
    reel: Option<crate::sounds::Reel>,
    /// Opened with the first frame, which says how large it is.
    video: Option<crate::video::Video>,
}

impl Film {
    fn push(&mut self, picture: &Picture) -> Result<(), String> {
        let (w, h) = (picture.width, picture.height);
        let video = match &mut self.video {
            Some(video) => video,
            none => {
                let mut video = crate::video::Video::new(&self.path, w, h, self.fps, self.quality)?;
                if let Some(reel) = self.reel.take() {
                    video.hear(reel)?;
                }
                none.insert(video)
            }
        };
        video.push(&picture.rgba, w, h)
    }
}

/// Writes pictures as they come: each to its own file, or all into the `film`.
/// Once they are `unwanted` it waits for no more of them: the next may be long
/// in coming, and what there is of a video is only a video when it is finished.
fn write_all(
    pictures: &mpsc::Receiver<(PathBuf, Arc<Picture>)>,
    written: &mpsc::Sender<PathBuf>,
    format: OutputFormat,
    mut film: Option<Film>,
    unwanted: &AtomicBool,
) -> Result<(), String> {
    let mut done = Ok(());
    loop {
        let (path, picture) = match pictures.recv_timeout(Duration::from_millis(50)) {
            Ok(next) => next,
            Err(mpsc::RecvTimeoutError::Timeout) if !unwanted.load(Ordering::Relaxed) => continue,
            Err(_) => break,
        };
        done = match &mut film {
            Some(film) => film.push(&picture),
            None => save(&path, &picture, format).map(|()| {
                let _ = written.send(path);
            }),
        };
        if done.is_err() {
            break;
        }
    }
    // The index is what makes a video play: it gets one however many frames it
    // was given.
    if let Some(Film {
        path,
        video: Some(video),
        ..
    }) = film
    {
        video.finish()?;
        let _ = written.send(path);
    }
    done
}

/// Writes one picture: as an EXR with its passes, or as what is seen, a PNG.
pub fn save(path: &Path, picture: &Picture, format: OutputFormat) -> Result<(), String> {
    let cannot = |e: String| format!("{}: {e}", path.display());
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|e| cannot(e.to_string()))?;
    }
    let bytes = match (format, &picture.passes) {
        (OutputFormat::Exr, Some(passes)) => crate::exr::exr_of(passes),
        (OutputFormat::Exr, None) => return Err(cannot("the picture has no passes".into())),
        // A still of a scene whose animations are videos is a picture.
        (OutputFormat::Png | OutputFormat::Mp4, _) => png_of(picture)?,
    };
    std::fs::write(path, bytes).map_err(|e| cannot(e.to_string()))
}

/// A picture as a PNG.
pub fn png_of(picture: &Picture) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &picture.rgba,
            picture.width,
            picture.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("cannot encode the picture: {e}"))?;
    Ok(png)
}

/// What a window hears of its render.
pub enum News {
    Going(Progress),
    /// Where the picture can be seen as it comes, as [`stills::SHOWN_AS`].
    Showing(wgpu::Texture),
    /// This file is there.
    Wrote(PathBuf),
    /// It is over, and this is the last there is to hear.
    Ended(Ended),
}

/// Wakes the window, for it to hear the news.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a window has to say to its render.
struct Wishes {
    stop: AtomicBool,
    /// Nobody wants it any more.
    off: Arc<AtomicBool>,
    /// When the window was last touched, in milliseconds since `began`, plus
    /// one: zero is never.
    touched: AtomicU64,
    began: Instant,
}

impl Wishes {
    fn in_use(&self) -> bool {
        let touched = self.touched.load(Ordering::Relaxed);
        let now = self.began.elapsed().as_millis() as u64 + 1;
        touched > 0 && now.saturating_sub(touched) < IN_USE.as_millis() as u64
    }
}

/// A render under way on a thread of its own. Given up when it is let go of.
pub struct Render {
    news: mpsc::Receiver<News>,
    wishes: Arc<Wishes>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Render {
    /// Sets out on `order` with the window's own device.
    pub fn start(gpu: Gpu, order: Order, wake: Wake) -> Result<Self, String> {
        let (tell, news) = mpsc::channel();
        let wishes = Arc::new(Wishes {
            stop: AtomicBool::new(false),
            off: Arc::new(AtomicBool::new(false)),
            touched: AtomicU64::new(0),
            began: Instant::now(),
        });
        let mut window = Window {
            tell,
            wishes: wishes.clone(),
            wake,
            told: None,
            shown: None,
        };
        let work = move || {
            let off = window.wishes.off.clone();
            // The device refusing something is a panic, in whoever asked it:
            // it costs this render, and nothing else.
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut stills = Stills::beside(gpu);
                carry_out(&mut stills, order, Some(&off), &mut window)
            }));
            // What the denoiser holds for a large picture is as large, and the
            // views of the window have the device to themselves again.
            kreate_render::oidn::rest();
            let ended = ended.unwrap_or_else(|panic| Ended::failed(said(&*panic)));
            window.hear(News::Ended(ended));
        };
        let thread = std::thread::Builder::new()
            .name("render".into())
            .spawn(work)
            .map_err(|e| format!("cannot start a thread for the render: {e}"))?;
        Ok(Self {
            news,
            wishes,
            thread: Some(thread),
        })
    }

    /// The next piece of news, if there is any.
    pub fn news(&self) -> Option<News> {
        self.news.try_recv().ok()
    }

    /// Waits for the next piece of news; none when there is no more to come.
    pub fn next(&self) -> Option<News> {
        self.news.recv().ok()
    }

    /// Has it go no further: what there is so far is the picture.
    pub fn stop(&self) {
        self.wishes.stop.store(true, Ordering::Relaxed);
    }

    /// Gives it up, and waits for it to end no longer than `patience`. Between
    /// two pieces of a picture it ends at once; a scene that is being worked
    /// out, or a simulation, is not to be interrupted, and the program that is
    /// being closed goes without it. False when that is so.
    pub fn leave(mut self, patience: Duration) -> bool {
        self.wishes.off.store(true, Ordering::Relaxed);
        let Some(thread) = self.thread.take() else {
            return true;
        };
        let until = Instant::now() + patience;
        while !thread.is_finished() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = thread.join();
        true
    }

    /// The window is being used, and wants the device back soon.
    pub fn touched(&self) {
        let now = self.wishes.began.elapsed().as_millis() as u64 + 1;
        self.wishes.touched.store(now, Ordering::Relaxed);
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        self.wishes.off.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a panic said.
fn said(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "the render came to grief".into())
}

/// The window, as the render's thread knows it.
struct Window {
    tell: mpsc::Sender<News>,
    wishes: Arc<Wishes>,
    wake: Wake,
    /// When it last heard how far the render is, and about which picture.
    told: Option<(Instant, u32)>,
    shown: Option<wgpu::Texture>,
}

impl Window {
    fn hear(&self, news: News) {
        // A window that is gone has nothing to hear.
        if self.tell.send(news).is_ok() {
            (self.wake)();
        }
    }
}

impl Watch for Window {
    fn going(&mut self, progress: &Progress, shown: Option<&wgpu::Texture>) -> Go {
        if self.wishes.off.load(Ordering::Relaxed) {
            return Go::Drop;
        }
        if self.wishes.stop.load(Ordering::Relaxed) {
            return Go::Stop;
        }
        let recent = self
            .told
            .is_some_and(|(at, picture)| at.elapsed() < TOLD_EVERY && picture == progress.picture);
        if !recent || progress.step.denoising {
            self.told = Some((Instant::now(), progress.picture));
            if let Some(shown) = shown.filter(|t| self.shown.as_ref() != Some(t)) {
                self.shown = Some(shown.clone());
                self.hear(News::Showing(shown.clone()));
            }
            self.hear(News::Going(*progress));
        }
        Go::On(if self.wishes.in_use() {
            BRIEFLY
        } else {
            AT_LENGTH
        })
    }

    fn wrote(&mut self, path: &Path) {
        self.hear(News::Wrote(path.to_path_buf()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turntable_sets_out_from_the_view_and_goes_once_round() {
        let center = DVec3::new(1.0, 2.0, 3.0);
        let eye = center + DVec3::new(0.0, -4.0, 1.5);
        let orbit = Orbit::past(eye, center, 8);
        let at = |i| orbit.aim(Camera::default(), i);
        assert!(at(0).eye().distance(eye) < 1e-9);
        // A quarter of the way it is at the side, as high and as far.
        let side = center + DVec3::new(4.0, 0.0, 1.5);
        assert!(at(2).eye().distance(side) < 1e-9, "{:?}", at(2).eye());
        for i in 0..8 {
            let camera = at(i);
            let to = (center - camera.eye()).normalize();
            assert!(camera.forward().distance(to) < 1e-9);
            // And it does not tilt.
            assert!((camera.rotation * DVec3::X).z.abs() < 1e-9);
        }
        assert_eq!(What::Turntable(orbit).numbers().len(), 8);
    }

    #[test]
    fn a_turntable_without_perspective_keeps_what_it_sees() {
        let flat = Camera {
            projection: Projection::Orthographic,
            distance: 7.0,
            ..Camera::default()
        };
        let orbit = Orbit::past(DVec3::new(0.0, 0.0, 9.0), DVec3::ZERO, 1);
        assert_eq!(orbit.stops, 4);
        assert_eq!(orbit.aim(flat, 0).distance, 7.0);
        // From straight above, the way sets out in front.
        assert!((orbit.start + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
    }

    #[test]
    fn the_time_left_goes_by_how_fast_the_samples_come() {
        let start = Instant::now();
        let mut left = Left::default();
        // Getting ready took ten seconds, and says nothing.
        assert_eq!(left.at(0.0, start), None);
        let first = start + Duration::from_secs(10);
        assert_eq!(left.at(0.1, first), None);
        assert_eq!(left.at(0.11, first + Duration::from_secs(1)), None);
        let at = left.at(0.4, first + Duration::from_secs(3)).unwrap();
        assert!((at.as_secs_f32() - 6.0).abs() < 1e-3, "{at:?}");
        let at = left.at(1.0, first + Duration::from_secs(9)).unwrap();
        assert_eq!(at, Duration::ZERO);
    }

    #[test]
    fn progress_counts_the_pictures_and_what_there_is_of_this_one() {
        let progress = Progress {
            picture: 1,
            pictures: 4,
            number: Some((11, 13)),
            step: Step {
                samples: 8,
                asked: 16,
                bands: 1,
                ..Step::default()
            },
            elapsed: Duration::ZERO,
            left: None,
        };
        assert!((progress.share() - 0.375).abs() < 1e-6);
        assert_eq!(What::Frames(-1, 1).numbers(), [Some(-1), Some(0), Some(1)]);
    }

    /// A picture that cannot be written ends the render, and says why.
    #[test]
    fn a_picture_with_no_place_to_go_says_so() {
        let picture = Picture {
            width: 2,
            height: 1,
            rgba: vec![255; 8],
            samples: 1,
            finished: true,
            passes: None,
            took: Default::default(),
        };
        let dir = std::env::temp_dir().join(format!("kreate-renders-{}", std::process::id()));
        let to = dir.join("a").join("picture.png");
        save(&to, &picture, OutputFormat::Png).unwrap();
        let back = image::open(&to).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (2, 1));
        // Its folder is a file.
        let why = save(&to.join("b.png"), &picture, OutputFormat::Png).unwrap_err();
        assert!(why.contains("b.png"), "{why}");
        assert!(save(&to, &picture, OutputFormat::Exr).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
