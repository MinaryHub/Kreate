//! What is worked from, as it is seen: the pictures and the films that stand
//! in the scene, each at the clock's frame. See `kreate_scene::reference`.
//!
//! A film's pictures are taken apart by a thread of its own, a few ahead of
//! the clock, so that it plays with the scene; one that is not ready yet
//! leaves the one before it standing.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use kreate_io::movie::Movie;
use kreate_render::{Among, Camera, Pixels};
use kreate_scene::document::ObjectId;
use kreate_scene::reference::{Depth, Reference};
use kreate_scene::Document;
use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use openh264::OpenH264API;

/// The longest side a picture is shown with. Larger ones are made smaller by
/// a whole number.
const LONGEST: u32 = 2048;

/// What a film's pictures may take, those that are kept.
const ROOM: usize = 320 << 20;

/// How many are taken apart ahead of the clock.
const AHEAD: usize = 16;

/// Looks at it as far as it is there when whoever held it fell over.
fn hold<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// By how much a picture of this size is made smaller.
fn smaller(size: [u32; 2]) -> u32 {
    size[0].max(size[1]).div_ceil(LONGEST).max(1)
}

/// `size` as it is when it has been turned and made smaller.
fn made(size: [u32; 2], turn: u8, by: u32) -> (u32, u32) {
    let [w, h] = size.map(|s| (s / by).max(1));
    match turn % 2 {
        0 => (w, h),
        _ => (h, w),
    }
}

/// A picture as it comes out of the film — brightness, and colour at half the
/// size — as it is shown: upright, and no larger than there is a use for.
fn shown(from: &impl YUVSource, turn: u8, by: u32) -> Option<Pixels> {
    let (w, h) = from.dimensions();
    let size = made([w as u32, h as u32], turn, by);
    let (across, down, part) = from.strides();
    let (ys, us, vs) = (from.y(), from.u(), from.v());
    // Every row that is looked at has to be there, all of it.
    let whole = |plane: &[u8], stride: usize, w: usize, h: usize| {
        w <= stride && plane.len() >= stride * h.saturating_sub(1) + w
    };
    let (half_w, half_h) = (w.div_ceil(2), h.div_ceil(2));
    // The colour's last row and column may not be there for an odd size.
    let (cw, ch) = (half_w.min(down), half_h.min(us.len() / down.max(1)));
    if w == 0 || h == 0 || cw == 0 || ch == 0 || part != down {
        return None;
    }
    if !whole(ys, across, w, h) || !whole(us, down, cw, ch) || !whole(vs, down, cw, ch) {
        return None;
    }
    // What the numbers mean, which films of these sizes agree on.
    let (red, green_v, green_u, blue) = match w.min(h) > 576 {
        true => (1.7927, 0.5329, 0.2132, 2.1124),
        false => (1.5960, 0.8130, 0.3918, 2.0172),
    };
    let whole = |v: f64| (v * 65536.0).round() as i32;
    let (light, red, green_v, green_u, blue) = (
        whole(255.0 / 219.0),
        whole(red),
        whole(green_v),
        whole(green_u),
        whole(blue),
    );
    let by = by as usize;
    let (out_w, out_h) = (size.0 as usize, size.1 as usize);
    let mut rgba = vec![255u8; 4 * out_w * out_h];
    for (oy, row) in rgba.chunks_exact_mut(4 * out_w).enumerate() {
        for (ox, out) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // Where it is in the film's own picture.
            let (x, y) = match turn % 4 {
                0 => (ox, oy),
                1 => (oy, out_w - 1 - ox),
                2 => (out_w - 1 - ox, out_h - 1 - oy),
                _ => (out_h - 1 - oy, ox),
            };
            let (x, y) = (x * by, y * by);
            let mut sum = 0u32;
            let mut many = 0u32;
            for y in y..(y + by).min(h) {
                for v in &ys[y * across + x..y * across + (x + by).min(w)] {
                    sum += u32::from(*v);
                    many += 1;
                }
            }
            let at = (y / 2).min(ch - 1) * down + (x / 2).min(cw - 1);
            let bright = light * ((sum / many.max(1)) as i32 - 16);
            let (u, v) = (i32::from(us[at]) - 128, i32::from(vs[at]) - 128);
            let byte = |v: i32| ((v + 32768) >> 16).clamp(0, 255) as u8;
            *out = [
                byte(bright + red * v),
                byte(bright - green_v * v - green_u * u),
                byte(bright + blue * u),
                255,
            ];
        }
    }
    Some(Pixels { size, rgba })
}

/// A file that is one picture, as it is shown.
fn still(data: &[u8]) -> Result<Pixels, String> {
    let image = image::load_from_memory(data).map_err(|why| why.to_string())?;
    let size = [image.width(), image.height()];
    let image = match smaller(size) {
        1 => image,
        by => {
            let (w, h) = made(size, 0, by);
            image.thumbnail_exact(w, h)
        }
    };
    let image = image.into_rgba8();
    Ok(Pixels {
        size: image.dimensions(),
        rgba: image.into_raw(),
    })
}

fn decoder() -> Result<Decoder, String> {
    // They come out in the order they are shown only if they are not asked
    // for one by one.
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    let decoder = Decoder::with_api_config(OpenH264API::from_source(), config);
    decoder.map_err(|why| why.to_string())
}

/// Takes a film apart, from wherever it is asked to.
struct Reader<'a> {
    movie: &'a Movie,
    data: &'a [u8],
    decoder: Decoder,
    /// The packet that is read next.
    next: usize,
    /// The picture that comes out next, in the order they are shown.
    coming: usize,
    /// The picture it began with. One that is shown before it and read after
    /// is foretold from others that were not read.
    from: usize,
    /// Something could not be read: which picture comes next is a guess until
    /// it begins anew.
    lost: bool,
    /// One packet, as it is handed over.
    packet: Vec<u8>,
}

impl<'a> Reader<'a> {
    /// One that comes to the picture `at` before long.
    fn new(movie: &'a Movie, data: &'a [u8], at: usize) -> Result<Self, String> {
        let next = movie.key_before(at);
        let from = movie.packets.get(next).map_or(0, |p| p.shown);
        Ok(Self {
            movie,
            data,
            decoder: decoder()?,
            next,
            coming: from,
            from,
            lost: false,
            packet: Vec::new(),
        })
    }

    /// Whether going on is the way to the picture `at`, or beginning again
    /// nearer to it.
    fn leads_to(&self, at: usize) -> bool {
        self.coming <= at && self.movie.key_before(at) <= self.next
    }

    fn over(&self) -> bool {
        self.next >= self.movie.packets.len()
    }

    /// Reads one packet on, and hands `take` what comes out of it.
    fn read(&mut self, mut take: impl FnMut(usize, &dyn Fn(u8, u32) -> Option<Pixels>)) {
        let Some(packet) = self.movie.packets.get(self.next) else {
            return;
        };
        let whole = self.movie.packet(self.data, self.next, &mut self.packet);
        if packet.key && self.lost {
            // Whatever was damaged is behind.
            self.rest(&mut take);
            if let Ok(anew) = decoder() {
                self.decoder = anew;
                (self.coming, self.from) = (packet.shown, packet.shown);
                self.lost = false;
            }
        }
        self.next += 1;
        if packet.shown >= self.from {
            match self.decoder.decode(&self.packet).map_err(drop) {
                Ok(Some(out)) => {
                    take(self.coming, &|turn, by| shown(&out, turn, by));
                    self.coming += 1;
                }
                // They come in another order than they are shown in, and it
                // waits for one that is before it.
                Ok(None) => self.lost |= !whole,
                Err(()) => self.lost = true,
            }
        }
        if self.over() {
            self.rest(&mut take);
        }
    }

    /// What the decoder still has.
    fn rest(&mut self, take: &mut impl FnMut(usize, &dyn Fn(u8, u32) -> Option<Pixels>)) {
        for out in self.decoder.flush_remaining().into_iter().flatten() {
            take(self.coming, &|turn, by| shown(&out, turn, by));
            self.coming += 1;
        }
    }
}

/// What the reading thread and the application tell each other.
#[derive(Default)]
struct Told {
    /// The picture the clock is at.
    wanted: usize,
    /// Nobody is looking any more.
    closed: bool,
    /// Those that are ready.
    ready: BTreeMap<usize, Arc<Pixels>>,
    /// Why there will be none.
    failed: Option<String>,
}

impl Told {
    /// The first picture from the clock's on that is not ready, if it is time
    /// for it.
    fn missing(&self, last: usize, ahead: usize) -> Option<usize> {
        let end = (self.wanted + ahead).min(last);
        (self.wanted..=end).find(|i| !self.ready.contains_key(i))
    }

    /// The one to show for `at`: itself, or the nearest before it, or the
    /// first there is.
    fn nearest(&self, at: usize) -> Option<&Arc<Pixels>> {
        let before = self.ready.range(..=at).next_back();
        before.or(self.ready.iter().next()).map(|(_, p)| p)
    }

    /// Keeps no more than `most`: those farthest from the clock go.
    fn tidy(&mut self, most: usize) {
        while self.ready.len() > most {
            let (Some(first), Some(last)) = (
                self.ready.keys().next().copied(),
                self.ready.keys().next_back().copied(),
            ) else {
                return;
            };
            let far = |i: usize| i.abs_diff(self.wanted);
            let goes = if far(first) >= far(last) { first } else { last };
            self.ready.remove(&goes);
        }
    }
}

type Shared = Arc<(Mutex<Told>, Condvar)>;

/// Reads a film for as long as somebody looks.
fn run(movie: &Movie, data: &[u8], shared: &Shared) {
    let (told, news) = &**shared;
    let by = smaller(movie.size);
    let (w, h) = made(movie.size, 0, by);
    let most = (ROOM / (4 * w as usize * h as usize).max(1)).clamp(4, 512);
    // A step back is into what was on the way here: to begin anew for each is
    // to read all there is from the last picture that stands by itself.
    let (ahead, behind) = (AHEAD.min(most / 3), most / 3);
    let last = movie.times.len().saturating_sub(1);
    let mut reader: Option<Reader<'_>> = None;
    loop {
        // What is asked for next.
        let (target, wanted) = {
            let mut told = hold(told);
            loop {
                if told.closed || told.failed.is_some() {
                    return;
                }
                if let Some(target) = told.missing(last, ahead) {
                    break (target, told.wanted);
                }
                told = news.wait(told).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let going = reader.take().filter(|r| r.leads_to(target) && !r.over());
        let going = match going {
            Some(reader) => Ok(reader),
            None => Reader::new(movie, data, target),
        };
        let mut now = match going {
            Ok(reader) => reader,
            Err(why) => {
                hold(told).failed = Some(why);
                return;
            }
        };
        let mut out: Vec<(usize, Arc<Pixels>)> = Vec::new();
        now.read(|i, picture| {
            // Those long before it are only on the way.
            if i + behind >= wanted {
                out.extend(picture(movie.turn, by).map(|p| (i, Arc::new(p))));
            }
        });
        let mut told = hold(told);
        told.ready.extend(out);
        // It should have been there, and is not: damaged. The one before it
        // stands for it, or there is nothing to be had.
        if (now.coming > target || now.over()) && !told.ready.contains_key(&target) {
            match told.nearest(target).cloned() {
                Some(instead) => {
                    told.ready.insert(target, instead);
                }
                None if now.over() => {
                    told.failed = Some("none of its pictures can be read".into());
                }
                None => {}
            }
        }
        told.tidy(most);
        reader = Some(now);
    }
}

/// A film, and the thread that reads it.
struct Film {
    movie: Arc<Movie>,
    shared: Shared,
}

impl Film {
    fn new(data: &Arc<Vec<u8>>) -> Result<Self, String> {
        let movie = Arc::new(Movie::read(data).map_err(|why| why.to_string())?);
        let shared = Shared::default();
        let (its, film, data) = (shared.clone(), movie.clone(), data.clone());
        std::thread::Builder::new()
            .name("reference film".into())
            .spawn(move || run(&film, &data, &its))
            .map_err(|why| why.to_string())?;
        Ok(Self { movie, shared })
    }

    /// The picture for `seconds`, and whether it is the one.
    fn at(&self, seconds: f64) -> (Option<Arc<Pixels>>, bool) {
        let at = self.movie.picture_at(seconds);
        let (told, news) = &*self.shared;
        let mut told = hold(told);
        if told.wanted != at {
            told.wanted = at;
            news.notify_one();
        }
        let there = told.ready.contains_key(&at) || told.failed.is_some();
        (told.nearest(at).cloned(), there)
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        let (told, news) = &*self.shared;
        hold(told).closed = true;
        news.notify_one();
    }
}

/// A picture, or why there is none, once it has been read.
type Read = Arc<Mutex<Option<Result<Arc<Pixels>, String>>>>;

enum Kind {
    /// One picture.
    Still(Read),
    Film(Film),
    Failed,
}

/// One file that is looked at.
struct Open {
    data: Arc<Vec<u8>>,
    kind: Kind,
    /// What stood last, until there is another.
    last: Option<Arc<Pixels>>,
}

impl Open {
    fn new(r: &Reference) -> Self {
        let kind = if r.is_film() {
            match Film::new(&r.data) {
                Ok(film) => Kind::Film(film),
                Err(why) => {
                    tracing::warn!("a reference cannot be shown: {why}");
                    Kind::Failed
                }
            }
        } else {
            let slot = Arc::new(Mutex::new(None));
            let (put, data) = (slot.clone(), r.data.clone());
            let reading = std::thread::Builder::new().name("reference picture".into());
            let reading = reading.spawn(move || {
                let picture = still(&data).map(Arc::new);
                *hold(&put) = Some(picture);
            });
            match reading {
                Ok(_) => Kind::Still(slot),
                Err(_) => Kind::Failed,
            }
        };
        Self {
            data: r.data.clone(),
            kind,
            last: None,
        }
    }

    /// What is seen of it at `seconds`, and whether that is what there is to
    /// see.
    fn at(&mut self, seconds: f64) -> (Option<Arc<Pixels>>, bool) {
        let (picture, there) = match &self.kind {
            Kind::Still(slot) => match &*hold(slot) {
                Some(Ok(picture)) => (Some(picture.clone()), true),
                Some(Err(_)) => (None, true),
                None => (None, false),
            },
            Kind::Film(film) => film.at(seconds),
            Kind::Failed => (None, true),
        };
        if picture.is_some() {
            self.last = picture;
        }
        (self.last.clone(), there)
    }
}

/// How the scene is looked at.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub camera: &'a Camera,
    /// The camera of the scene it is seen through, if it is.
    pub through: Option<ObjectId>,
}

/// The files that are being looked at.
#[derive(Default)]
pub struct Footage {
    open: Vec<Open>,
}

impl Footage {
    /// What there is to be drawn of `doc`, the farthest first, and whether
    /// all of it is as it should be: `false` while something is still read.
    pub fn follow(
        &mut self,
        doc: &Document,
        seen: Seen<'_>,
    ) -> (Vec<kreate_render::Reference>, bool) {
        let shown: Vec<_> = doc
            .objects()
            .filter_map(|(id, o)| Some((id, o.reference.as_deref()?)))
            .filter(|(id, r)| {
                doc.is_shown(*id) && r.opacity > 0.0 && (!r.in_camera || seen.through.is_some())
            })
            .collect();
        // Hidden or gone: it is not read any longer.
        let looked_at = |open: &Open| shown.iter().any(|(_, r)| Arc::ptr_eq(&r.data, &open.data));
        self.open.retain(looked_at);
        let mut whole = true;
        let mut out = Vec::with_capacity(shown.len());
        for (id, r) in shown {
            let open = self.open.iter().position(|o| Arc::ptr_eq(&o.data, &r.data));
            let open = open.unwrap_or_else(|| {
                self.open.push(Open::new(r));
                self.open.len() - 1
            });
            let seconds = r.at(doc.playback.frame, doc.playback.fps);
            let (picture, there) = self.open[open].at(seconds);
            whole &= there;
            let Some(pixels) = picture else { continue };
            let corners = match seen.through.filter(|_| r.in_camera) {
                Some(camera) => over_the_shot(doc, camera, seen.camera, r.aspect()),
                None => {
                    let world = doc.world_transform(id);
                    r.corners().map(|c| world.transform_point3(c))
                }
            };
            if !corners.iter().all(|c| c.is_finite()) {
                continue;
            }
            let among = match r.depth {
                Depth::InFront => Among::Over,
                Depth::Behind => Among::Behind,
                Depth::InScene if r.in_camera => Among::Behind,
                Depth::InScene => Among::Surfaces,
            };
            let picture = kreate_render::Reference {
                pixels,
                corners,
                opacity: r.opacity as f32,
                among,
            };
            // The farther back, the earlier.
            let layer = match (among, r.in_camera) {
                (Among::Behind, true) => 0,
                (Among::Behind, false) => 1,
                (Among::Surfaces, _) => 2,
                (Among::Over, _) => 3,
            };
            let middle = (corners[0] + corners[2]) / 2.0;
            let away = (middle - seen.camera.eye()).dot(seen.camera.forward());
            out.push((layer, away, picture));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
        (out.into_iter().map(|(_, _, p)| p).collect(), whole)
    }

    /// [`Self::follow`], once everything is there: for a picture that is
    /// taken only once.
    pub fn settle(&mut self, doc: &Document, seen: Seen<'_>) -> Vec<kreate_render::Reference> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let (out, whole) = self.follow(doc, seen);
            if whole || std::time::Instant::now() > until {
                return out;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

/// The corners of a picture `aspect` wide for its height, laid over what the
/// scene's camera `shot` takes, as large as goes in: `view` looks through it.
fn over_the_shot(
    doc: &Document,
    shot: ObjectId,
    view: &Camera,
    aspect: f64,
) -> [kreate_math::DVec3; 4] {
    let r = &doc.render;
    let taken = f64::from(r.width.max(1)) / f64::from(r.height.max(1));
    let shot = crate::stills::view_through(doc, shot, *view, taken);
    let (x, y) = match aspect > taken {
        true => (1.0, taken / aspect),
        false => (aspect / taken, 1.0),
    };
    [(-x, y), (x, y), (x, -y), (-x, -y)].map(|(x, y)| {
        let (from, along) = shot.ray(glam::Vec2::new(x as f32, y as f32), taken);
        let ahead = shot.forward();
        from + along * ((shot.pivot - from).dot(ahead) / along.dot(ahead))
    })
}

/// Where the corners of `r` are on the screen, all four of them.
fn on_screen(
    doc: &Document,
    id: ObjectId,
    r: &Reference,
    projector: &kreate_ui::object_glyph::Projector,
) -> Option<[egui::Pos2; 4]> {
    let world = doc.world_transform(id);
    let mut out = [egui::Pos2::ZERO; 4];
    for (to, corner) in out.iter_mut().zip(r.corners()) {
        *to = projector.project(world.transform_point3(corner))?;
    }
    Some(out)
}

/// The reference under the pointer, where nothing else is. One that fills the camera's picture is chosen in the
/// outliner, as a click beside everything is meant to choose nothing.
pub fn under(
    doc: &Document,
    projector: &kreate_ui::object_glyph::Projector,
    at: egui::Pos2,
) -> Option<ObjectId> {
    let hit = |corners: &[egui::Pos2; 4]| {
        let side = |i: usize| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            (b - a).rot90().dot(at - a)
        };
        let sides = [0, 1, 2, 3].map(side);
        sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
    };
    let area = |c: &[egui::Pos2; 4]| ((c[2] - c[0]).rot90().dot(c[3] - c[1])).abs();
    let hits = doc.objects().filter_map(|(id, o)| {
        let r = o.reference.as_deref().filter(|r| !r.in_camera)?;
        let there = o.selectable && doc.is_shown(id);
        let corners = on_screen(doc, id, r, projector).filter(|_| there)?;
        hit(&corners).then_some((area(&corners), id))
    });
    // The smallest: it is what can be aimed at beside the others.
    hits.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id)| id)
}

/// The edge of each that is selected.
pub fn draw_edges(
    painter: &egui::Painter,
    projector: &kreate_ui::object_glyph::Projector,
    doc: &Document,
    ink: egui::Color32,
) {
    for id in &doc.selection.objects {
        let r = doc.object(*id).and_then(|o| o.reference.as_deref());
        let Some(r) = r.filter(|r| !r.in_camera && doc.is_shown(*id)) else {
            continue;
        };
        if let Some(corners) = on_screen(doc, *id, r, projector) {
            let edge = egui::Stroke::new(1.5, ink);
            painter.add(egui::Shape::closed_line(corners.to_vec(), edge));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_math::DVec3;
    use kreate_scene::document::{Object, ObjectData};

    /// A film `frames` long at 24 a second, each brighter than the one before
    /// it, with a white corner at the top left.
    fn film(frames: u32) -> Vec<u8> {
        let name = format!("kreate-footage-{}-{frames}.mp4", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut video = crate::video::Video::new(&path, 64, 32, 24.0, 100).unwrap();
        for i in 0..frames {
            let mut rgba = Vec::new();
            for y in 0..32 {
                for x in 0..64 {
                    let v = if x < 16 && y < 8 { 255 } else { grey(i) };
                    rgba.extend([v, v, v, 255]);
                }
            }
            video.push(&rgba, 64, 32).unwrap();
        }
        video.finish().unwrap();
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    fn grey(i: u32) -> u8 {
        (40 + 4 * i) as u8
    }

    fn at(p: &Pixels, x: u32, y: u32) -> u8 {
        p.rgba[4 * (y * p.size.0 + x) as usize]
    }

    fn scene(r: Reference) -> (Document, ObjectId) {
        let mut doc = Document::new();
        let mut o = Object::new("Walk", ObjectData::Empty);
        o.reference = Some(Box::new(r));
        let id = doc.add_object(o);
        doc.playback.fps = 24.0;
        (doc, id)
    }

    #[test]
    fn a_film_is_at_the_clocks_frame_whichever_way_it_goes() {
        let (mut doc, id) = scene(Reference {
            data: Arc::new(film(40)),
            ending: "mp4".into(),
            size: [64, 32],
            start: 5.0,
            ..Reference::default()
        });
        let camera = Camera::default();
        let seen = Seen {
            camera: &camera,
            through: None,
        };
        let mut footage = Footage::default();
        for (frame, picture) in [
            (1.0, 0),
            (5.0, 0),
            (6.0, 1),
            (30.0, 25),
            (12.0, 7),
            (44.0, 39),
            (99.0, 39),
            (5.0, 0),
        ] {
            doc.playback.frame = frame;
            let out = footage.settle(&doc, seen);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].pixels.size, (64, 32));
            let got = at(&out[0].pixels, 40, 20);
            let want = grey(picture);
            assert!(got.abs_diff(want) <= 2, "frame {frame}: {got} for {want}");
        }
        // Hidden, it is let go of.
        doc.object_mut(id).unwrap().visible = false;
        assert!(footage.settle(&doc, seen).is_empty());
        assert!(footage.open.is_empty());
    }

    /// How the pictures of a film are whose picture `i` is as bright as
    /// `40 + 4 * (i % 50)`: how many of them, in an order that jumps about.
    fn as_they_should_be(data: Vec<u8>) -> usize {
        let movie = Movie::read(&data).unwrap();
        let many = movie.times.len();
        let (mut doc, _) = scene(Reference {
            data: Arc::new(data),
            ending: "mp4".into(),
            ..Reference::default()
        });
        let camera = Camera::default();
        let seen = Seen {
            camera: &camera,
            through: None,
        };
        let mut footage = Footage::default();
        let straight = 0..many;
        let about = (0..many).map(|i| i * 29 % many);
        for i in straight.chain(about) {
            doc.playback.frame = 1.0 + i as f64;
            let out = footage.settle(&doc, seen);
            let p = &out[0].pixels;
            let got = at(p, p.size.0 / 2, p.size.1 / 3);
            let want = (40 + 4 * (i % 50)) as u8;
            assert!(got.abs_diff(want) <= 3, "picture {i}: {got} for {want}");
        }
        many
    }

    /// Written by x264 with three pictures between two that are foretold from
    /// both sides: they are read in another order than they are shown in.
    #[test]
    fn pictures_come_in_the_order_they_are_shown() {
        let film = include_bytes!("footage/b_frames.mp4");
        assert_eq!(as_they_should_be(film.to_vec()), 40);
    }

    /// `KREATE_FILM`: a film whose pictures are as bright as they should be.
    #[test]
    #[ignore]
    fn a_film_from_elsewhere() {
        let path = std::env::var("KREATE_FILM").expect("KREATE_FILM");
        let begun = std::time::Instant::now();
        let many = as_they_should_be(std::fs::read(path).unwrap());
        println!("{many} pictures, twice, in {:?}", begun.elapsed());
    }

    #[test]
    fn a_film_that_was_taken_lying_down_is_put_upright() {
        // Its white corner is at the top left as it is kept.
        let data = film(1);
        let movie = Movie::read(&data).unwrap();
        for (turn, size, corner) in [
            (0, (64, 32), (2, 2)),
            (1, (32, 64), (29, 2)),
            (2, (64, 32), (61, 29)),
            (3, (32, 64), (2, 61)),
        ] {
            let mut seen = None;
            let mut reader = Reader::new(&movie, &data, 0).unwrap();
            while !reader.over() {
                reader.read(|_, picture| seen = picture(turn, 1));
            }
            let seen = seen.unwrap();
            assert_eq!(seen.size, size);
            assert!(at(&seen, corner.0, corner.1) > 240, "turn {turn}");
            assert!(at(&seen, size.0 / 2, size.1 / 2) < 60);
        }
    }

    #[test]
    fn a_large_picture_is_made_smaller() {
        assert_eq!(smaller([1920, 1080]), 1);
        assert_eq!(smaller([3840, 2160]), 2);
        assert_eq!(made([3840, 2160], 1, 2), (1080, 1920));
    }

    #[test]
    fn a_damaged_film_shows_nothing_and_ends() {
        let mut data = film(3);
        // The pictures, and not where they are.
        let at = data.windows(4).position(|w| w == b"mdat").unwrap() + 8;
        data[at..at + 200].fill(0x55);
        let (doc, _) = scene(Reference {
            data: Arc::new(data),
            ending: "mp4".into(),
            ..Reference::default()
        });
        let camera = Camera::default();
        let seen = Seen {
            camera: &camera,
            through: None,
        };
        let begun = std::time::Instant::now();
        Footage::default().settle(&doc, seen);
        assert!(begun.elapsed().as_secs() < 10);
    }

    #[test]
    fn it_fills_what_the_camera_takes() {
        let (mut doc, _) = scene(Reference::default());
        let camera = doc.add_camera(kreate_scene::Camera::new("Shot"));
        let mut o = Object::new("Shot", ObjectData::Camera(camera));
        o.transform.translation = DVec3::new(3.0, -8.0, 2.0);
        o.transform.rotation = kreate_math::DQuat::from_rotation_x(1.2);
        let shot = doc.add_object(o);
        (doc.render.width, doc.render.height) = (1920, 1080);
        // Looked at in a window of another shape.
        let window = 2.0;
        let view = crate::stills::view_through(&doc, shot, Camera::default(), window);
        let [a, _, c, _] = over_the_shot(&doc, shot, &view, 16.0 / 9.0);
        let to = |p: DVec3| {
            let clip = view.view_projection(window) * (p - view.eye()).as_vec3().extend(1.0);
            (clip.x / clip.w, clip.y / clip.w)
        };
        let (left, top) = to(a);
        let (right, bottom) = to(c);
        assert!((left + right).abs() < 1e-4 && (top + bottom).abs() < 1e-4);
        // As the lens takes it: as wide as the window or as high.
        let shape = f64::from(right - left) * window / f64::from(top - bottom);
        assert!((shape - 16.0 / 9.0).abs() < 1e-3, "{shape}");
    }
}
