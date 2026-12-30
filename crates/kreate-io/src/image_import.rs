//! Reading an image file into the tiled datablock.
//!
//! The producer `images/` was missing. An archive layout with nothing that can
//! put an image in a document is wiring with one end unattached, and this is
//! the other end.
//!
//! # What the colour space argument is for, and what it is not
//!
//! §2.1's fourth rule: **an imported image's colour space is declared, never
//! guessed.** A PNG's bytes say nothing about whether they are an albedo
//! (sRGB-encoded) or a roughness (not encoded at all), and a file format that
//! could say it mostly does not. Guessing is how a roughness map ends up run
//! through a transfer function and looking like a material that needs tuning.
//!
//! So the caller declares it, and the declaration is *about the bytes*. A float
//! file has no transfer function to undo, so for one the declaration does not
//! apply and the image comes back [`ColorSpace::Raw`] whatever was asked for.
//! That is not the loader overruling the caller: it is that the question does
//! not arise.
//!
//! # Nothing is decoded here
//!
//! An eight-bit image is stored as the bytes the file held, and
//! [`ColorSpace::decode_byte`] is applied where it is sampled. Decoding on the
//! way in would mean widening every texture to float — four times the memory
//! for the common case — to undo a function the GPU applies for free.
//!
//! # Which decoders are on
//!
//! PNG and JPEG because that is what a texture arrives as, WebP and KTX2
//! because that is what one made for a web page or a game does, and Radiance
//! HDR and EXR because that is what an environment arrives as. Nothing else,
//! deliberately: every additional decoder is parsing surface for a file
//! somebody was handed, and this crate's whole job is reading files from
//! elsewhere.

use crate::ir::{ImportImage, ImportMaterial};
use half::f16;
use kreate_scene::image::{ColorSpace, Image, PixelFormat, Source, Tile, TILE};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// What [`load_image`] reads, as files of it are called.
pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "ktx2", "hdr", "exr"];

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("this is not an image this build can read: {0}")]
    UnknownFormat(String),
    #[error("the image could not be decoded: {0}")]
    Decode(String),
    /// A width or height the datablock cannot address or allocate.
    ///
    /// A decoder will happily report a header's dimensions, and an image is a
    /// pointer per tile before any pixels arrive — so this is the same guard
    /// [`crate::ktile`] needs, for the same reason.
    #[error("an image of {width}×{height} cannot be addressed or allocated")]
    ImplausibleSize { width: u32, height: u32 },
}

/// Decodes an image file.
///
/// `space` says what the file's *byte* values mean; see the module docs. It is
/// not consulted for a float file, which has no transfer function to undo.
pub fn load_image(bytes: &[u8], name: &str, space: ColorSpace) -> Result<Image, ImageError> {
    // From the bytes and not from the extension. A file's name is what somebody
    // typed and its magic is what it is, and the two disagree often enough that
    // trusting the name means refusing files that are fine.
    let decoded = if bytes.starts_with(&KTX2) {
        let pixels = ktx2(bytes).ok_or_else(|| ImageError::Decode("damaged KTX2".to_string()))?;
        image::DynamicImage::ImageRgba8(pixels)
    } else {
        let format =
            image::guess_format(bytes).map_err(|e| ImageError::UnknownFormat(e.to_string()))?;
        image::load_from_memory_with_format(bytes, format)
            .map_err(|e| ImageError::Decode(e.to_string()))?
    };

    // A float source keeps its range, and that is the entire reason an
    // environment is worth importing at all: §2.1's working space has no upper
    // bound, and a sky squeezed into eight bits is a flat white ceiling.
    let float = matches!(
        decoded,
        image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_)
    );

    if float {
        let source = decoded.into_rgba32f();
        let (width, height) = source.dimensions();
        let mut out = declare(name, width, height, PixelFormat::Rgba16F)?;
        // Half rather than full float: an environment is sampled, not computed
        // with, and half covers the range a camera can see many times over at
        // half the memory. Sixteen megabytes for a 2K environment instead of
        // thirty-two.
        let rows = Rows::of(source.as_raw(), width, 4);
        fill(&mut out, width, height, |x, y, into| {
            for (to, v) in into.as_chunks_mut::<2>().0.iter_mut().zip(rows.from(x, y)) {
                *to = f16::from_f32(*v).to_bits().to_le_bytes();
            }
        });
        // Not `space`. A float file's numbers are already what a shader should
        // sample, so there is no transfer function to declare.
        out.color_space = ColorSpace::Raw;
        return Ok(out);
    }

    let (width, height) = (decoded.width(), decoded.height());
    let mut out = declare(name, width, height, PixelFormat::Rgba8)?;
    match &decoded {
        // What most textures are, spread out as it is put into the tiles and
        // not in a copy of its own before.
        image::DynamicImage::ImageRgb8(source) => {
            let rows = Rows::of(source.as_raw(), width, 3);
            fill(&mut out, width, height, |x, y, into| {
                let from = rows.from(x, y).as_chunks::<3>().0;
                for (to, [r, g, b]) in into.as_chunks_mut::<4>().0.iter_mut().zip(from) {
                    *to = [*r, *g, *b, 255];
                }
            });
        }
        _ => {
            let source = decoded.into_rgba8();
            let rows = Rows::of(source.as_raw(), width, 4);
            fill(&mut out, width, height, |x, y, into| {
                into.copy_from_slice(&rows.from(x, y)[..into.len()]);
            });
        }
    }
    out.color_space = space;
    Ok(out)
}

/// What a KTX2 file begins with.
const KTX2: [u8; 12] = *b"\xabKTX 20\xbb\r\n\x1a\n";

/// The picture in a KTX2 file, as Basis Universal packs one for a graphics
/// card. `None` for one packed another way, and one that cannot be read.
fn ktx2(bytes: &[u8]) -> Option<image::RgbaImage> {
    use basisu::{DecodeFlags, TargetFormat, Transcoder};
    /// The widest a graphics card takes.
    const MOST: u32 = 16384;
    let read = || {
        let file = Transcoder::new(bytes).ok()?;
        let (width, height) = file.base_dimensions();
        if width > MOST || height > MOST || width * height > MOST * MOST / 2 {
            return None;
        }
        let pixels = file.transcode(0, TargetFormat::Rgba32, DecodeFlags::NONE);
        image::RgbaImage::from_raw(width, height, pixels.ok()?)
    };
    // Its sums are checked by nobody but the language: of twenty thousand
    // files damaged on purpose two ended in a number too large. That costs
    // the picture, and not the model it is on.
    std::panic::catch_unwind(read).ok()?
}

/// The pixels of a picture that a model came with, by its bytes whatever its
/// file is called.
fn pixels_of(bytes: &[u8]) -> Option<image::RgbaImage> {
    match bytes.starts_with(&KTX2) {
        true => ktx2(bytes),
        false => Some(image::load_from_memory(bytes).ok()?.into_rgba8()),
    }
}

/// Pixels row after row, of so many numbers each.
struct Rows<'a, T> {
    all: &'a [T],
    /// How many numbers a row has, and a pixel.
    row: usize,
    pixel: usize,
}

impl<'a, T> Rows<'a, T> {
    fn of(all: &'a [T], width: u32, pixel: usize) -> Self {
        let row = width as usize * pixel;
        Self { all, row, pixel }
    }

    /// Row `y` from pixel `x` on: less of it where the pixels end before.
    fn from(&self, x: u32, y: u32) -> &'a [T] {
        let start = y as usize * self.row;
        let end = (start + self.row).min(self.all.len());
        let from = (start + x as usize * self.pixel).min(end);
        &self.all[from..end]
    }
}

/// The same, remembering where it came from.
///
/// The path is the authored thing: a user who edits `sky.hdr` outside and
/// reopens expects the new sky, and without it there is nothing to reload from.
pub fn load_image_file(path: &std::path::Path, space: ColorSpace) -> Result<Image, ImageError> {
    let bytes = std::fs::read(path).map_err(|e| ImageError::Decode(e.to_string()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Image".to_string());
    let mut image = load_image(&bytes, &name, space)?;
    image.source = Source::File(path.to_path_buf());
    Ok(image)
}

/// A picture that a model came with, as the importers take it: called `name`,
/// and known by its bytes whatever its file is called. `None` where it cannot
/// be read.
pub(crate) fn unpack(name: &str, bytes: &[u8]) -> Option<ImportImage> {
    let pixels = pixels_of(bytes)?;
    Some(ImportImage {
        name: name.to_string(),
        width: pixels.width(),
        height: pixels.height(),
        pixels: pixels.into_raw(),
    })
}

/// The same for all that a model came with, as many at a time as there are
/// processors: a furnished room has a hundred, and unpacking those one after
/// another is most of the wait for it.
pub(crate) fn unpack_all<B: AsRef<[u8]> + Send>(
    packed: Vec<(String, B)>,
) -> Vec<Option<ImportImage>> {
    packed
        .into_par_iter()
        .map(|(name, bytes)| unpack(&name, bytes.as_ref()))
        .collect()
}

/// A picture that comes in tiles, each a file of its own, as one picture: with
/// the tile that is at `[0, 0]` at the lower left, and as many tiles wide and
/// high as is returned beside it. `None` where none of them can be read.
pub(crate) fn unpack_tiles(
    name: &str,
    tiles: Vec<([u32; 2], Vec<u8>)>,
) -> Option<(ImportImage, [u32; 2])> {
    use image::{imageops, RgbaImage};
    /// As wide as every graphics card takes a picture.
    const MOST: u32 = 8192;
    let across = |side: usize| tiles.iter().map(|(at, _)| at[side] + 1).max();
    let count = [across(0)?, across(1)?];
    let sized = |tile: RgbaImage, [w, h]: [u32; 2]| match tile.dimensions() == (w, h) {
        true => tile,
        false => imageops::resize(&tile, w, h, imageops::FilterType::Triangle),
    };
    // No larger than there is room for, before the next one is unpacked.
    let read = |(at, bytes): ([u32; 2], Vec<u8>)| {
        let tile = pixels_of(&bytes)?;
        let size = [tile.width(), tile.height()];
        let fits = |side: usize| (MOST / count[side]) as f32 / size[side].max(1) as f32;
        let fits = fits(0).min(fits(1)).min(1.0);
        let size = size.map(|n| ((n as f32 * fits) as u32).max(1));
        Some((at, sized(tile, size)))
    };
    let tiles: Vec<([u32; 2], RgbaImage)> = tiles.into_par_iter().filter_map(read).collect();
    // All of the largest one's size.
    let largest = |of: fn(&RgbaImage) -> u32| tiles.iter().map(|(_, t)| of(t)).max();
    let one = [largest(RgbaImage::width)?, largest(RgbaImage::height)?];
    // Solid where there is none, as they are themselves.
    let size = [one[0] * count[0], one[1] * count[1]];
    let mut whole = RgbaImage::from_pixel(size[0], size[1], image::Rgba([0, 0, 0, 255]));
    for (at, tile) in tiles {
        let down = count[1] - 1 - at[1];
        let (x, y) = (at[0] * one[0], down * one[1]);
        imageops::replace(&mut whole, &sized(tile, one), x.into(), y.into());
    }
    let whole = ImportImage {
        name: name.to_string(),
        width: size[0],
        height: size[1],
        pixels: whole.into_raw(),
    };
    Some((whole, count))
}

/// A picture as a PNG. `None` where its pixels are not its size.
pub(crate) fn png_of(image: &ImportImage) -> Option<Vec<u8>> {
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    let count = image.width as usize * image.height as usize;
    if count == 0 || image.pixels.len() != count * 4 {
        return None;
    }
    let (w, h) = (image.width, image.height);
    let mut out = Vec::new();
    let png = PngEncoder::new(&mut out);
    let done = match is_solid(image) {
        // Without the fourth number, which says nothing here. Where there is
        // one Blender goes by it, and not by what the material says: a
        // curtain with a pattern was as solid as its picture.
        true => {
            let texels = image.pixels.as_chunks::<4>().0.iter();
            let colours: Vec<u8> = texels.flat_map(|&[r, g, b, _]| [r, g, b]).collect();
            png.write_image(&colours, w, h, ExtendedColorType::Rgb8)
        }
        false => png.write_image(&image.pixels, w, h, ExtendedColorType::Rgba8),
    };
    done.ok()?;
    Some(out)
}

/// Whether a picture is there all over, and nowhere to be seen through.
pub(crate) fn is_solid(image: &ImportImage) -> bool {
    let mut texels = image.pixels.as_chunks::<4>().0.iter();
    texels.all(|p| p[3] == 255)
}

/// The same for those of `images` that `used` names, each at its own place,
/// as many at a time as there are processors.
pub(crate) fn pngs_of(
    images: &[&ImportImage],
    used: impl IntoIterator<Item = usize>,
) -> Vec<Option<Vec<u8>>> {
    let mut wanted = vec![false; images.len()];
    for i in used {
        if let Some(slot) = wanted.get_mut(i) {
            *slot = true;
        }
    }
    images
        .par_iter()
        .zip(wanted)
        .map(|(image, wanted)| wanted.then(|| png_of(image)).flatten())
        .collect()
}

/// Whether a picture has no colour in it: a height map, where directions
/// were asked for. Read as those it would dent the surface at random.
pub(crate) fn is_grey(image: &ImportImage) -> bool {
    all_grey(&image.pixels)
}

fn all_grey(pixels: &[u8]) -> bool {
    let mut texels = pixels.as_chunks::<4>().0.iter();
    texels.all(|p| p[0].abs_diff(p[1]) < 4 && p[1].abs_diff(p[2]) < 4)
}

/// The colour a picture is on the whole, to the eye: linear, as a material
/// has its own.
pub(crate) fn mean_colour(image: &ImportImage) -> glam::Vec3 {
    mean_of(&image.pixels)
}

/// The same of pixels as they lie, four sRGB bytes each.
pub(crate) fn mean_of(pixels: &[u8]) -> glam::Vec3 {
    let texels = pixels.as_chunks::<4>().0;
    if texels.is_empty() {
        return glam::Vec3::ONE;
    }
    let mut sum = [0u64; 3];
    for texel in texels {
        for (to, from) in sum.iter_mut().zip(texel) {
            *to += u64::from(*from);
        }
    }
    let mean = |s: u64| (s as f64 / texels.len() as f64 / 255.0) as f32;
    glam::Vec3::from_array(sum.map(|s| kreate_math::srgb_to_linear(mean(s))))
}

/// Whether a document's picture has no colour in it: one number a texel, and
/// not a number in each channel.
pub fn has_no_colour(image: &Image) -> bool {
    all_grey(&rgba8_of(image, ColorSpace::Raw))
}

/// Whether the opacity of a document's picture is a shape to be cut out of
/// it: a leaf or a person on a card.
pub fn has_a_shape(image: &Image) -> bool {
    image.format != PixelFormat::R8 && cuts_a_shape(&rgba8_of(image, ColorSpace::Raw))
}

/// Whether a picture's opacity cuts a shape out of it, a leaf or a person on
/// a card, and is not some other number kept there: nearly all of it all or
/// nothing, and some of each.
pub(crate) fn is_cut_out(image: &ImportImage) -> bool {
    cuts_a_shape(&image.pixels)
}

fn cuts_a_shape(pixels: &[u8]) -> bool {
    let (mut clear, mut between, mut solid) = (0usize, 0usize, 0usize);
    for p in pixels.as_chunks::<4>().0 {
        match p[3] {
            0..=15 => clear += 1,
            16..=239 => between += 1,
            _ => solid += 1,
        }
    }
    let all = clear + between + solid;
    clear * 100 > all && solid * 100 > all && between * 5 < all
}

impl ImportMaterial {
    /// Puts on it pictures of its metal and of its roughness, each in place
    /// of the number: which of `images`, and which channel of it.
    pub(crate) fn wear_metal_and_rough(
        &mut self,
        metal: Option<(usize, usize)>,
        rough: Option<(usize, usize)>,
        images: &mut Vec<ImportImage>,
    ) {
        let part = |given: Option<(usize, usize)>| {
            let (image, channel) = given?;
            Some((images.get(image)?, channel))
        };
        let Some(both) = metal_and_rough(part(metal), part(rough)) else {
            return;
        };
        if metal.is_some() {
            self.metallic = 1.0;
        }
        if rough.is_some() {
            self.roughness = 1.0;
        }
        images.push(both);
        self.metallic_roughness_texture = Some(images.len() - 1);
    }
}

/// How rough a material is, or how much of a metal: the number, and the
/// picture there is in place of it.
pub(crate) type Amount = (f32, Option<usize>);

/// The roughness and the metal of each of `materials`, for a format that has
/// a picture for each and no number beside it: out of the ones that pack the
/// two, in grey, and times the number that goes with them there. Those
/// pictures too, whose places come after the ones of `images`.
///
/// What is the same all over is a number: a picture of a plaster wall packs a
/// metal as well, and says in every texel that there is none.
pub(crate) fn rough_and_metal<'a>(
    materials: impl Iterator<Item = &'a ImportMaterial>,
    images: &[ImportImage],
) -> (Vec<[Amount; 2]>, Vec<ImportImage>) {
    let mut greys: Vec<ImportImage> = Vec::new();
    let mut known: HashMap<(usize, usize, u32), Amount> = HashMap::new();
    let mut amount = |image: Option<usize>, channel: usize, what: &str, by: f32| {
        let Some((i, image)) = image.and_then(|i| Some((i, images.get(i)?))) else {
            return (by, None);
        };
        let key = (i, channel, by.to_bits());
        *known.entry(key).or_insert_with(|| {
            let times = |v: u8| f32::from(v) / 255.0 * by;
            let texels = image.pixels.as_chunks::<4>().0;
            let first = texels.first().map_or(255, |p| p[channel]);
            if texels.iter().all(|p| p[channel] == first) {
                return (times(first), None);
            }
            let to: [u8; 256] = std::array::from_fn(|v| (times(v as u8) * 255.0).round() as u8);
            let mut grey = image.clone();
            grey.name = format!("{} {what}", image.name);
            grey.pixels.par_chunks_mut(1 << 16).for_each(|part| {
                for texel in part.as_chunks_mut::<4>().0 {
                    let v = to[usize::from(texel[channel])];
                    *texel = [v, v, v, 255];
                }
            });
            greys.push(grey);
            (by, Some(images.len() + greys.len() - 1))
        })
    };
    let amounts = materials
        .map(|m| {
            let packed = m.metallic_roughness_texture;
            [
                amount(packed, 1, "roughness", m.roughness),
                amount(packed, 2, "metal", m.metallic),
            ]
        })
        .collect();
    (amounts, greys)
}

/// Metal and roughness from pictures of their own, as the one that glTF keeps
/// both in: roughness in its green and metal in its blue, each from the
/// channel given. White for the one there is no picture of, so the material's
/// number stands; the larger of two sizes.
fn metal_and_rough(
    metal: Option<(&ImportImage, usize)>,
    rough: Option<(&ImportImage, usize)>,
) -> Option<ImportImage> {
    let given = [rough, metal];
    let whole = |i: &ImportImage| {
        let count = i.width as usize * i.height as usize;
        count > 0 && i.pixels.len() == count * 4
    };
    if !given.iter().flatten().all(|(i, _)| whole(i)) {
        return None;
    }
    let sizes = || given.iter().flatten().map(|(i, _)| (i.width, i.height));
    let (width, height) = sizes().max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))?;
    let mut pixels = vec![255u8; width as usize * height as usize * 4];
    let across = width as usize * 4;
    pixels
        .par_chunks_mut(across)
        .enumerate()
        .for_each(|(y, row)| {
            for (from, to) in given.iter().zip([1, 2]) {
                let Some((image, channel)) = from else {
                    continue;
                };
                let (w, h) = (image.width as usize, image.height as usize);
                let from = &image.pixels[y * h / height as usize * w * 4..][..w * 4];
                for (x, texel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    texel[to] = from[x * w / width as usize * 4 + (*channel).min(3)];
                }
            }
        });
    Some(ImportImage {
        name: "metallicRoughness".into(),
        width,
        height,
        pixels,
    })
}

/// An image datablock from eight-bit RGBA rows, as a file carried them.
///
/// For pixels that arrive already decoded from a container — a glTF's embedded
/// PNG, which the glTF reader has unpacked — rather than as a file of their
/// own. `space` says what the bytes mean, for the reason [`load_image`]'s
/// does. Short pixels leave the rest of the image at zero rather than failing:
/// a truncated buffer is a damaged file, and half a texture beats no model.
pub fn image_from_rgba8(
    name: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
    space: ColorSpace,
) -> Result<Image, ImageError> {
    let mut out = declare(name, width, height, PixelFormat::Rgba8)?;
    let rows = Rows::of(pixels, width, 4);
    fill(&mut out, width, height, |x, y, into| {
        let from = rows.from(x, y);
        // Whole pixels, where they end in the middle of a row.
        let count = into.len().min(from.len()) / 4 * 4;
        into[..count].copy_from_slice(&from[..count]);
    });
    out.color_space = space;
    Ok(out)
}

/// An image's pixels as eight-bit RGBA rows, top row first.
///
/// The inverse of [`image_from_rgba8`], and what a writer or an upload wants.
/// Eight-bit images come out as stored; a single channel is replicated and
/// opaque; a float image is encoded for `space` — sRGB for a colour, clamped
/// numbers for data — and loses its range above one, which is the caller's to
/// note. Tiles that are not resident read as transparent black.
pub fn rgba8_of(image: &Image, space: ColorSpace) -> Vec<u8> {
    let row = image.width() as usize * 4;
    let mut out = vec![0u8; row * image.height() as usize];
    out.par_chunks_mut((row * TILE as usize).max(1))
        .enumerate()
        .for_each(|(down, rows)| {
            let tile = |across| image.tile(across, down as u32);
            rgba8_rows(tile, image.format, space, image.width(), rows);
        });
    out
}

/// What a channel of a packed picture is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reading {
    /// One channel of the picture.
    Channel(usize),
    /// How bright it is: a picture of one thing alone, however it was saved.
    Brightness,
}

/// Pictures of numbers put into the red, the green and the blue of one, as
/// glTF packs occlusion, roughness and metal: a channel nothing is given for is
/// one throughout. As large as the largest of them, in eight-bit RGBA rows;
/// `None` of no picture at all.
pub fn packed(parts: [Option<(&Image, Reading)>; 3]) -> Option<(u32, u32, Vec<u8>)> {
    let sizes = parts.iter().flatten().map(|(i, _)| (i.width(), i.height()));
    let (w, h) = sizes.reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))?;
    // Each read once, however many channels come from it.
    let mut read: Vec<(&Image, Vec<u8>)> = Vec::new();
    for (image, _) in parts.iter().flatten() {
        if !read.iter().any(|(i, _)| std::ptr::eq(*i, *image)) {
            read.push((image, rgba8_of(image, ColorSpace::Raw)));
        }
    }
    let row = w as usize * 4;
    let mut out = vec![255u8; row * h as usize];
    out.par_chunks_mut(row.max(1))
        .enumerate()
        .for_each(|(y, to)| {
            for (channel, part) in parts.iter().enumerate() {
                let Some((image, reading)) = part else {
                    continue;
                };
                let held = read.iter().find(|(i, _)| std::ptr::eq(*i, *image));
                let (iw, ih) = (image.width() as usize, image.height() as usize);
                let Some((_, pixels)) = held.filter(|_| iw > 0 && ih > 0) else {
                    continue;
                };
                let from = &pixels[y * ih / h as usize * iw * 4..][..iw * 4];
                for (x, to) in to.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let from = &from[x * iw / w as usize * 4..][..4];
                    to[channel] = match reading {
                        Reading::Channel(c) => from[*c],
                        Reading::Brightness => {
                            let sum: u32 = from[..3].iter().map(|v| *v as u32).sum();
                            ((sum + 1) / 3) as u8
                        }
                    };
                }
            }
        });
    Some((w, h, out))
}

/// The rows of one row of an image's tiles, as [`rgba8_of`] has them: as many
/// as `out` has room for, from the tiles' first down. `tile` gives the tiles
/// by how far across they are.
///
/// For whoever wants an image a part at a time, and holds its tiles and not
/// the image.
pub fn rgba8_rows<'a>(
    tile: impl Fn(u32) -> Option<&'a Tile>,
    format: PixelFormat,
    space: ColorSpace,
    width: u32,
    out: &mut [u8],
) {
    let (width, side) = (width as usize, TILE as usize);
    let stride = format.bytes_per_pixel();
    for across in 0..width.div_ceil(side) {
        let held = tile(across as u32).map(Tile::bytes);
        let from = across * side;
        let count = side.min(width - from);
        for (y, row) in out.chunks_exact_mut(width * 4).take(side).enumerate() {
            let to = &mut row[from * 4..][..count * 4];
            let Some(held) = held else {
                to.fill(0);
                continue;
            };
            let texels = &held[y * side * stride..][..count * stride];
            match format {
                PixelFormat::Rgba8 => to.copy_from_slice(texels),
                _ => to
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(texels.chunks_exact(stride))
                    .for_each(|(to, from)| *to = texel(format, space, from)),
            }
        }
    }
}

/// One of the pixels [`rgba8_of`] gives, which is to be in the image.
pub fn rgba8_at(image: &Image, space: ColorSpace, x: u32, y: u32) -> [u8; 4] {
    let stride = image.format.bytes_per_pixel();
    let at = (y % TILE * TILE + x % TILE) as usize * stride;
    image.tile(x / TILE, y / TILE).map_or([0; 4], |t| {
        texel(image.format, space, &t.bytes()[at..][..stride])
    })
}

/// One texel as four bytes. See [`rgba8_of`].
fn texel(format: PixelFormat, space: ColorSpace, bytes: &[u8]) -> [u8; 4] {
    match format {
        PixelFormat::Rgba8 => [bytes[0], bytes[1], bytes[2], bytes[3]],
        PixelFormat::R8 => [bytes[0], bytes[0], bytes[0], 255],
        PixelFormat::Rgba16F => {
            let channel = |i: usize| {
                let v = f16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])
                    .to_f32()
                    .clamp(0.0, 1.0);
                let e = match space {
                    ColorSpace::Srgb => kreate_math::linear_to_srgb(v),
                    ColorSpace::Raw => v,
                };
                (e * 255.0).round() as u8
            };
            let alpha = f16::from_le_bytes([bytes[6], bytes[7]])
                .to_f32()
                .clamp(0.0, 1.0);
            [
                channel(0),
                channel(1),
                channel(2),
                (alpha * 255.0).round() as u8,
            ]
        }
    }
}

/// An empty image of the decoded size, or an error if that size is absurd.
fn declare(name: &str, width: u32, height: u32, format: PixelFormat) -> Result<Image, ImageError> {
    Image::try_new(name, width, height, format).ok_or(ImageError::ImplausibleSize { width, height })
}

/// Puts the image's pixels into tiles: `run(x, y, into)` writes those of row
/// `y` from `x` on that `into` has room for.
///
/// Tile by tile rather than row by row, so each tile is touched once and
/// allocated once, and as many at a time as there are processors. The edge
/// tiles keep the blank beyond the image's logical size: tiles are always
/// square and always full, which is what keeps the special case out of every
/// sampler (see [`kreate_scene::image`]).
fn fill(image: &mut Image, width: u32, height: u32, run: impl Fn(u32, u32, &mut [u8]) + Sync) {
    let (across, down) = image.tile_counts();
    let (format, stride) = (image.format, image.format.bytes_per_pixel());
    let tiles: Vec<Arc<Tile>> = (0..across as usize * down as usize)
        .into_par_iter()
        .map(|i| {
            let (left, top) = (i as u32 % across * TILE, i as u32 / across * TILE);
            let count = TILE.min(width - left) as usize * stride;
            let mut tile = Tile::blank(format);
            for (y, row) in (top..height.min(top + TILE))
                .zip(tile.bytes_mut().chunks_exact_mut(TILE as usize * stride))
            {
                run(left, y, &mut row[..count]);
            }
            Arc::new(tile)
        })
        .collect();
    for (i, tile) in (0u32..).zip(tiles) {
        image.set_tile(i % across, i / across, Some(tile));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny PNG, encoded here so the test carries its own fixture.
    ///
    /// Written rather than checked in as bytes: a literal blob is a fixture
    /// nobody can change, and the thing being checked is where the pixels land,
    /// which needs them to be recognisable.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        let mut pixels = image::RgbaImage::new(width, height);
        for (x, y, p) in pixels.enumerate_pixels_mut() {
            // Recognisable: the red channel is the column and the green the
            // row, so a pixel that lands in the wrong tile says where it came
            // from.
            *p = image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, 255]);
        }
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut buffer, image::ImageFormat::Png)
            .expect("png encodes");
        buffer.into_inner()
    }

    /// Reads one pixel back out of the tiles.
    fn pixel_at(image: &Image, x: u32, y: u32) -> Vec<u8> {
        let stride = image.format.bytes_per_pixel();
        let tile = image
            .tile(x / TILE, y / TILE)
            .expect("the tile is resident");
        let at = ((y % TILE) * TILE + (x % TILE)) as usize * stride;
        tile.bytes()[at..at + stride].to_vec()
    }

    #[test]
    fn every_pixel_lands_in_the_tile_it_belongs_to() {
        // The one thing this module actually does, and the one that goes wrong
        // silently: an off-by-one in the tile walk shifts a texture by a row
        // and looks like a slightly soft image rather than a bug.
        //
        // 300×200 is deliberately not a multiple of 128 — the ragged edge is
        // where a walk written for whole tiles breaks.
        let image = load_image(&png(300, 200), "Test", ColorSpace::Srgb).expect("decodes");
        assert_eq!(image.width(), 300);
        assert_eq!(image.height(), 200);
        assert_eq!(image.tile_counts(), (3, 2));
        for (x, y) in [(0, 0), (127, 127), (128, 128), (299, 199), (200, 5)] {
            assert_eq!(
                pixel_at(&image, x, y),
                vec![(x % 256) as u8, (y % 256) as u8, 7, 255],
                "the pixel at ({x}, {y}) is not the one that belongs there"
            );
        }
    }

    fn picture(name: &str, texels: &[[u8; 4]]) -> ImportImage {
        ImportImage {
            name: name.into(),
            width: texels.len() as u32,
            height: 1,
            pixels: texels.concat(),
        }
    }

    #[test]
    fn what_a_packed_picture_says_all_over_is_a_number() {
        let images = [
            picture("other", &[[1, 2, 3, 4]]),
            picture("steel", &[[9, 100, 51, 255], [9, 200, 51, 255]]),
        ];
        let steel = ImportMaterial {
            metallic_roughness_texture: Some(1),
            roughness: 0.5,
            metallic: 0.5,
            ..Default::default()
        };
        let plain = ImportMaterial {
            roughness: 0.3,
            metallic: 0.7,
            ..Default::default()
        };
        let all = [&steel, &plain, &steel];
        let (amounts, greys) = rough_and_metal(all.into_iter(), &images);
        // A fifth all over, and half of that; the roughness a picture, made
        // once, that comes after the two there are.
        assert_eq!(amounts[0][1], (0.1, None));
        assert_eq!(amounts[0][0], (0.5, Some(2)));
        assert_eq!(amounts[1], [(0.3, None), (0.7, None)]);
        assert_eq!(amounts[2], amounts[0]);
        assert_eq!(greys.len(), 1);
        assert_eq!(greys[0].name, "steel roughness");
        assert_eq!(greys[0].pixels, [50, 50, 50, 255, 100, 100, 100, 255]);
    }

    #[test]
    fn two_pictures_of_two_sizes_make_one_of_the_larger() {
        let metal = picture("metal", &[[10, 0, 0, 255], [20, 0, 0, 255]]);
        let rough = picture(
            "rough",
            &[
                [1, 0, 0, 255],
                [2, 0, 0, 255],
                [3, 0, 0, 255],
                [4, 0, 0, 255],
            ],
        );
        let mut images = vec![metal, rough];
        let mut m = ImportMaterial::default();
        m.wear_metal_and_rough(Some((0, 0)), Some((1, 0)), &mut images);
        assert_eq!((m.metallic, m.roughness), (1.0, 1.0));
        let both = &images[m.metallic_roughness_texture.unwrap()];
        assert_eq!((both.width, both.height), (4, 1));
        let texels: Vec<[u8; 4]> = both.pixels.as_chunks::<4>().0.to_vec();
        assert_eq!(texels[0], [255, 1, 10, 255]);
        assert_eq!(texels[3], [255, 4, 20, 255]);
    }

    #[test]
    fn a_tile_past_the_edge_keeps_the_blank() {
        // Tiles are always square and always full, and what is beyond the
        // image's logical size is the blank. A walk that wrapped instead would
        // put column 0 there, which is a texture that repeats a sliver of
        // itself along its right edge.
        let image = load_image(&png(300, 200), "Test", ColorSpace::Srgb).expect("decodes");
        // 300 wide is two whole tiles and 44 pixels, so x = 44.. of tile 2 is
        // past the end.
        let tile = image.tile(2, 0).expect("resident");
        // Row 0, column 44 of the tile — which is x = 300 of the image, one
        // past its right edge.
        let at = 44 * 4;
        assert_eq!(&tile.bytes()[at..at + 4], &[0, 0, 0, 0]);
        // And the pixel just inside it is the real one.
        assert_eq!(pixel_at(&image, 299, 0), vec![(299 % 256) as u8, 0, 7, 255]);
    }

    #[test]
    fn a_picture_without_alpha_is_opaque_and_its_pixels_in_their_places() {
        let mut buffer = std::io::Cursor::new(Vec::new());
        let pixels =
            image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([(x % 256) as u8, y as u8, 9]));
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(&mut buffer, image::ImageFormat::Png)
            .expect("png encodes");
        let image = load_image(&buffer.into_inner(), "Test", ColorSpace::Srgb).expect("decodes");
        for (x, y) in [(0u32, 0u32), (127, 127), (128, 128), (299, 0), (299, 199)] {
            let wanted = [(x % 256) as u8, y as u8, 9, 255];
            assert_eq!(pixel_at(&image, x, y), wanted, "at {x},{y}");
            assert_eq!(rgba8_at(&image, ColorSpace::Srgb, x, y), wanted);
        }
    }

    #[test]
    fn rows_come_back_out_of_the_tiles_as_they_went_in() {
        // Ragged on both sides, and with a tile that is not there.
        let (width, height) = (300u32, 200u32);
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| [(i % 251) as u8, (i / width) as u8, 3, 200])
            .collect();
        let mut image =
            image_from_rgba8("Rows", width, height, &pixels, ColorSpace::Raw).expect("made");
        assert_eq!(rgba8_of(&image, ColorSpace::Raw), pixels);
        image.set_tile(1, 0, None);
        let row = width as usize * 4;
        // Into a buffer that has been used before: what is not there is
        // nothing, not what was in it.
        let mut some = vec![77u8; row * 100];
        rgba8_rows(
            |across| image.tile(across, 0),
            image.format,
            ColorSpace::Raw,
            width,
            &mut some,
        );
        assert_eq!(some, rgba8_of(&image, ColorSpace::Raw)[..row * 100]);
        assert_eq!(some[128 * 4..256 * 4], [0; 128 * 4]);
        assert_eq!(some[256 * 4..row], pixels[256 * 4..row]);
        assert_eq!(rgba8_at(&image, ColorSpace::Raw, 130, 5), [0; 4]);
        // Pixels that end too soon leave the rest empty.
        let short = &pixels[..row * 3 + 4 * 130 + 2];
        let image = image_from_rgba8("Short", width, height, short, ColorSpace::Raw).expect("made");
        let back = rgba8_of(&image, ColorSpace::Raw);
        assert_eq!(back[..row * 3 + 4 * 130], short[..row * 3 + 4 * 130]);
        assert!(back[row * 3 + 4 * 130..].iter().all(|v| *v == 0));
    }

    #[test]
    fn eight_bit_pixels_are_not_decoded_on_the_way_in() {
        // The declaration is carried, not applied. Decoding here would widen
        // every texture to float — four times the memory for the common case —
        // to undo a function the GPU applies for free.
        let image = load_image(&png(8, 8), "Test", ColorSpace::Srgb).expect("decodes");
        assert_eq!(image.color_space, ColorSpace::Srgb);
        assert_eq!(image.format, PixelFormat::Rgba8);
        // 7 in the blue channel, exactly as written. Decoded, it would be about
        // 0.002 and could not be a byte at all.
        assert_eq!(pixel_at(&image, 0, 0)[2], 7);
    }

    #[test]
    fn what_the_caller_declares_is_what_the_image_carries() {
        // §2.1's rule. A roughness map and an albedo are the same bytes and a
        // different space, and nothing in the file says which.
        let bytes = png(8, 8);
        let albedo = load_image(&bytes, "Albedo", ColorSpace::Srgb).expect("decodes");
        let roughness = load_image(&bytes, "Roughness", ColorSpace::Raw).expect("decodes");
        assert_eq!(albedo.color_space, ColorSpace::Srgb);
        assert_eq!(roughness.color_space, ColorSpace::Raw);
        // And the bytes are the same, which is what makes the space the only
        // thing telling them apart.
        assert_eq!(pixel_at(&albedo, 3, 3), pixel_at(&roughness, 3, 3));
    }

    /// A Radiance HDR holding one very bright pixel.
    fn hdr(value: f32) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        let mut pixels = image::Rgb32FImage::new(4, 4);
        for p in pixels.pixels_mut() {
            *p = image::Rgb([value, value * 0.5, 0.25]);
        }
        image::codecs::hdr::HdrEncoder::new(&mut buffer)
            .encode(
                pixels
                    .as_raw()
                    .chunks(3)
                    .map(|c| image::Rgb([c[0], c[1], c[2]]))
                    .collect::<Vec<_>>()
                    .as_slice(),
                4,
                4,
            )
            .expect("hdr encodes");
        buffer.into_inner()
    }

    #[test]
    fn an_environment_keeps_the_range_that_is_the_reason_to_have_one() {
        // The whole argument for `Rgba16F`. A sky is mostly above one, and
        // eight bits would make a sun and a wall the same white — which is
        // §2.1's clipping complaint arriving one step earlier, at the import.
        let image = load_image(&hdr(600.0), "Sky", ColorSpace::Srgb).expect("decodes");
        assert_eq!(image.format, PixelFormat::Rgba16F);
        let p = pixel_at(&image, 1, 1);
        let red = f16::from_le_bytes([p[0], p[1]]).to_f32();
        // Radiance is a shared-exponent format, so the value comes back close
        // rather than exact — what matters is that it is nowhere near one.
        assert!(
            red > 500.0,
            "a 600-unit sky came back as {red}, which is a clipped sky"
        );
    }

    #[test]
    fn a_float_file_is_linear_whatever_the_caller_declares() {
        // Not the loader overruling the caller: a float file has no transfer
        // function to undo, so the question the declaration answers does not
        // arise. Asserted for both answers so it cannot be an accident of the
        // default.
        for declared in [ColorSpace::Srgb, ColorSpace::Raw] {
            let image = load_image(&hdr(2.0), "Sky", declared).expect("decodes");
            assert_eq!(image.color_space, ColorSpace::Raw);
        }
    }

    #[test]
    fn something_that_is_not_an_image_is_refused_rather_than_guessed_at() {
        assert!(matches!(
            load_image(b"not an image at all", "x", ColorSpace::Srgb),
            Err(ImageError::UnknownFormat(_))
        ));
        // And a file whose magic is right and whose body is not.
        let mut broken = png(8, 8);
        let tail = broken.len() - 20;
        broken.truncate(tail);
        assert!(load_image(&broken, "x", ColorSpace::Srgb).is_err());
    }

    #[test]
    fn the_bottom_edge_keeps_the_blank_too() {
        // The right edge had a test and the bottom did not, and the walk has a
        // separate bound for each — so a break that clamped the row instead of
        // stopping repeated the last row of the image down the rest of the tile
        // and nothing noticed. A texture that repeats a sliver of itself along
        // one edge is exactly the kind of wrong that reads as "slightly soft".
        let image = load_image(&png(300, 200), "Test", ColorSpace::Srgb).expect("decodes");
        // 200 tall is one whole tile and 72 rows, so row 72.. of tile row 1 is
        // past the end.
        let tile = image.tile(0, 1).expect("resident");
        let at = (72 * TILE) as usize * 4;
        assert_eq!(&tile.bytes()[at..at + 4], &[0, 0, 0, 0]);
        // And the row just inside it is the real one.
        assert_eq!(pixel_at(&image, 0, 199), vec![0, 199, 7, 255]);
    }

    #[test]
    fn a_size_no_image_could_have_is_answered_rather_than_reached() {
        // Called directly, because it cannot be reached through `load_image`:
        // the decoder applies its own limits and refuses an absurd header
        // before this sees it. That makes the guard a second line of defence
        // behind somebody else's first, and the reason to keep it is that the
        // first belongs to a dependency — a decoder that raises its limits, or
        // a format added later that has none, arrives here.
        assert!(matches!(
            declare("Absurd", 1 << 31, 1 << 31, PixelFormat::Rgba8),
            Err(ImageError::ImplausibleSize { .. })
        ));
    }

    #[test]
    fn a_file_loaded_from_disk_remembers_where_it_came_from() {
        // The path is the authored thing, and the only way to check it is
        // through a real file — which is why nothing else here does.
        let path = std::env::temp_dir().join(format!(
            "kreate-image-import-{}-{:?}.png",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, png(16, 16)).expect("writes");
        let image = load_image_file(&path, ColorSpace::Raw).expect("loads");
        let _ = std::fs::remove_file(&path);

        match &image.source {
            Source::File(remembered) => assert_eq!(remembered, &path),
            other => panic!("it came back as {other:?}"),
        }
        // And the name comes from the file rather than being invented.
        assert!(image.name.starts_with("kreate-image-import-"));
        assert_eq!(image.color_space, ColorSpace::Raw);
    }
}
