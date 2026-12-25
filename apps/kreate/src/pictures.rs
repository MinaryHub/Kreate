//! The document's images, as the pictures the renderer reads.
//!
//! One picture for the same pixels, whoever asks: the window's view, the ones
//! beside it, a render on a thread of its own, the path tracer, the ball a
//! material is shown on. The renderer knows a picture again by its number and
//! has it on the device once ([`kreate_render::pictures`]), so all of them
//! share that one, and none waits for another's.
//!
//! **The same pixels are the same tiles.** A picture holds the tiles of the
//! image it is of, and a tile somebody holds is not written to — a stroke puts
//! another in its place ([`Image::tile_mut`]) — nor can another come to lie
//! where it is. So where its tiles lie says which picture an image is, without
//! a pixel being compared or a change having to be counted: a stroke undone is
//! the picture from before it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use kreate_io::image_import::{rgba8_at, rgba8_rows};
use kreate_render::pictures::{mean_of_texels, STRIP};
use kreate_render::{Picture, TextureKind};
use kreate_scene::document::ImageId;
use kreate_scene::image::{Tile, TILE};
use kreate_scene::{ColorSpace, Document, Image};

// What the renderer reads together is one row of tiles.
const _: () = assert!(STRIP == TILE);

/// What a picture is of: its size, what its numbers are, and where each of its
/// tiles lies in memory, or zero for one that is not there.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Of {
    size: (u32, u32),
    format: u8,
    space: ColorSpace,
    tiles: Arc<[usize]>,
}

impl Of {
    fn image(image: &Image, space: ColorSpace) -> Self {
        let (across, down) = image.tile_counts();
        let at = |x, y| {
            image
                .tile(x, y)
                .map_or(0, |t| std::ptr::from_ref(t) as usize)
        };
        Self {
            size: (image.width(), image.height()),
            format: image.format as u8,
            space,
            tiles: (0..down)
                .flat_map(|y| (0..across).map(move |x| at(x, y)))
                .collect(),
        }
    }

    /// The rows of tiles in which `other`, an image of the same size and kind,
    /// has another than this one.
    fn apart(&self, other: &Self) -> Vec<u32> {
        let across = self.size.0.div_ceil(TILE).max(1) as usize;
        let rows = |of: &Self| of.tiles.chunks(across).map(<[usize]>::to_vec).collect();
        let (own, others): (Vec<_>, Vec<_>) = (rows(self), rows(other));
        (0u32..)
            .zip(own.iter().zip(&others))
            .filter(|(_, (a, b))| a != b)
            .map(|(row, _)| row)
            .collect()
    }
}

/// The pictures there are, for as long as somebody has them.
#[derive(Default)]
struct Known {
    by_tiles: HashMap<Of, Weak<Picture>>,
    /// What each image was when it was last asked for.
    last: HashMap<(ImageId, ColorSpace), (Of, Weak<Picture>)>,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// The picture an image of the document's is now, its numbers read as `space`
/// says. One the document has lost is a white one: a material that names it
/// still has a picture for every place its code has for one.
///
/// Colours are handed over as they are encoded, and numbers as they are: see
/// [`TextureKind::Color`]. A tile that is not there is transparent black — a
/// partly loaded image is a real state, and half a texture beats none.
pub fn of(doc: &Document, id: ImageId, space: ColorSpace) -> Arc<Picture> {
    let Some(image) = doc.image(id) else {
        return lost(kind_of(space));
    };
    let of = Of::image(image, space);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_with(Known::default);
    let picture = match known.by_tiles.get(&of).and_then(Weak::upgrade) {
        Some(picture) => picture,
        None => {
            known.by_tiles.retain(|_, p| p.strong_count() > 0);
            known.last.retain(|_, (_, p)| p.strong_count() > 0);
            let made = made_of(image, space);
            // A stroke later: only the rows it touched are others.
            let before = known.last.get(&(id, space));
            let before = before.and_then(|(was, p)| Some((was, p.upgrade()?)));
            let made =
                match before.filter(|(was, _)| (was.size, was.format) == (of.size, of.format)) {
                    Some((was, before)) => made.after(&before, of.apart(was)),
                    None => made,
                };
            let picture = Arc::new(made);
            known.by_tiles.insert(of.clone(), Arc::downgrade(&picture));
            picture
        }
    };
    known
        .last
        .insert((id, space), (of, Arc::downgrade(&picture)));
    picture
}

/// Which way a shader reads an image of this space.
pub fn kind_of(space: ColorSpace) -> TextureKind {
    match space {
        ColorSpace::Srgb => TextureKind::Color,
        ColorSpace::Raw => TextureKind::Data,
    }
}

fn made_of(image: &Image, space: ColorSpace) -> Picture {
    let (width, height) = (image.width(), image.height());
    let (across, down) = image.tile_counts();
    let tiles: Vec<Option<Arc<Tile>>> = (0..down)
        .flat_map(|y| (0..across).map(move |x| image.tile_handle(x, y)))
        .collect();
    let format = image.format;
    let read = move |from: u32, out: &mut [u8]| {
        let row = (from / TILE * across) as usize;
        let tile = |x: u32| tiles.get(row + x as usize)?.as_deref();
        rgba8_rows(tile, format, space, width, out);
    };
    Picture::new((width, height), kind_of(space), mean_of(image, space), read)
}

/// What an image comes to from afar, by a few thousand of its pixels.
fn mean_of(image: &Image, space: ColorSpace) -> [u8; 4] {
    // An odd step, or of a pattern as wide as a tile one stripe is looked at.
    let every = |side: u32| {
        let step = (side / 64).max(1) | 1;
        (step / 2..side).step_by(step as usize)
    };
    let texels = every(image.height())
        .flat_map(|y| every(image.width()).map(move |x| rgba8_at(image, space, x, y)));
    mean_of_texels(texels, kind_of(space))
}

/// The one there is where an image is not.
fn lost(kind: TextureKind) -> Arc<Picture> {
    static WHITE: Mutex<[Option<Arc<Picture>>; 2]> = Mutex::new([None, None]);
    let mut white = WHITE.lock().unwrap_or_else(PoisonError::into_inner);
    white[usize::from(kind == TextureKind::Data)]
        .get_or_insert_with(|| Arc::new(Picture::of_pixels(1, 1, kind, vec![255; 4])))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_scene::PixelFormat;

    /// An image whose every pixel says where it is.
    fn numbered(width: u32, height: u32) -> Image {
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| [(i % width % 256) as u8, (i / width % 256) as u8, 7, 255])
            .collect();
        let space = ColorSpace::Srgb;
        kreate_io::image_import::image_from_rgba8("N", width, height, &pixels, space).expect("made")
    }

    #[test]
    fn the_same_pixels_are_the_same_picture_whoever_asks() {
        let mut doc = Document::new();
        let id = doc.add_image(numbered(300, 200));
        let first = of(&doc, id, ColorSpace::Srgb);
        assert_eq!(of(&doc, id, ColorSpace::Srgb).serial(), first.serial());
        // A copy of the document, as a render on another thread has, and
        // another image made of the same tiles.
        let mut copy = doc.clone();
        assert_eq!(of(&copy, id, ColorSpace::Srgb).serial(), first.serial());
        let again = copy.image(id).expect("it is there").clone();
        let again = copy.add_image(again);
        assert_eq!(of(&copy, again, ColorSpace::Srgb).serial(), first.serial());
        // Read another way it is another.
        let raw = of(&doc, id, ColorSpace::Raw);
        assert_ne!(raw.serial(), first.serial());
        assert_eq!(
            (raw.kind(), first.kind()),
            (TextureKind::Data, TextureKind::Color)
        );
        // And so is another image with the same numbers in tiles of its own:
        // nothing has said that the two are alike.
        let other = doc.add_image(numbered(300, 200));
        assert_ne!(of(&doc, other, ColorSpace::Srgb).serial(), first.serial());
    }

    #[test]
    fn a_stroke_is_another_picture_and_undoing_it_the_one_before() {
        let mut doc = Document::new();
        let id = doc.add_image(numbered(300, 400));
        let before = doc.clone();
        let first = of(&doc, id, ColorSpace::Srgb);
        let paint = |doc: &mut Document, value: u8| {
            let image = doc.image_mut(id).expect("it is there");
            image.tile_mut(1, 2).expect("a tile").bytes_mut()[..4].fill(value);
        };
        paint(&mut doc, 9);
        let painted = of(&doc, id, ColorSpace::Srgb);
        assert_ne!(painted.serial(), first.serial());
        assert_eq!(of(&before, id, ColorSpace::Srgb).serial(), first.serial());
        // The picture still has what it had: the stroke did not write into it.
        let at = (256 * 300 + 128) * 4;
        assert_eq!(first.pixels()[at..at + 4], [128, 0, 7, 255]);
        assert_eq!(painted.pixels()[at..at + 4], [9; 4]);
        // Another stroke on the undone image, which has then been written to
        // as often as the first one was: another picture all the same.
        let mut doc = before;
        paint(&mut doc, 10);
        let other = of(&doc, id, ColorSpace::Srgb);
        assert_ne!(other.serial(), painted.serial());
        assert_eq!(other.pixels()[at..at + 4], [10; 4]);
    }

    #[test]
    fn what_a_stroke_touched_is_told_by_its_rows_of_tiles() {
        let mut image = numbered(300, 400);
        let first = Of::image(&image, ColorSpace::Srgb);
        // Held, as a picture holds them: a stroke then makes others.
        let _held: Vec<_> = (0..12).map(|i| image.tile_handle(i % 3, i / 3)).collect();
        for (x, y) in [(2, 1), (0, 3), (1, 3)] {
            image.tile_mut(x, y).expect("a tile").bytes_mut()[0] = 1;
        }
        assert_eq!(Of::image(&image, ColorSpace::Srgb).apart(&first), [1, 3]);
        assert!(first.apart(&first.clone()).is_empty());
    }

    #[test]
    fn a_picture_reads_as_the_image_does() {
        // A size that is not a multiple of a tile, and more rows of tiles than
        // are read together.
        let image = numbered(200, 1500);
        let picture = made_of(&image, ColorSpace::Srgb);
        assert_eq!((picture.width(), picture.height()), (200, 1500));
        assert_eq!(
            picture.pixels(),
            kreate_io::image_import::rgba8_of(&image, ColorSpace::Srgb)
        );
        // Eight-bit colours go over as they are encoded, and a mask as an
        // opaque grey: a clear one would make what wears it vanish.
        let mut mask = Image::new("Mask", 4, 4, PixelFormat::R8);
        mask.tile_mut(0, 0).expect("one tile").bytes_mut()[0] = 90;
        let mask = made_of(&mask, ColorSpace::Raw);
        assert_eq!(mask.pixels()[..8], [90, 90, 90, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn a_mean_is_that_of_the_whole_image() {
        // Half black and half white, in light and not in the encoding.
        let mut image = Image::new("Halves", 1024, 1024, PixelFormat::Rgba8);
        for y in 0..8 {
            for x in 0..8 {
                let value = if x < 4 { 0 } else { 255 };
                let tile = image.tile_mut(x, y).expect("a tile").bytes_mut();
                tile.fill(value);
            }
        }
        let colour = mean_of(&image, ColorSpace::Srgb);
        assert!((186..=190).contains(&colour[0]), "{colour:?}");
        let data = mean_of(&image, ColorSpace::Raw);
        assert!((126..=129).contains(&data[0]), "{data:?}");
    }

    #[test]
    fn an_image_the_document_has_lost_is_white() {
        let mut doc = Document::new();
        let id = doc.add_image(numbered(4, 4));
        let empty = Document::new();
        let white = of(&empty, id, ColorSpace::Raw);
        assert_eq!((white.width(), white.height()), (1, 1));
        assert_eq!(white.pixels(), [255; 4]);
        assert_eq!(white.kind(), TextureKind::Data);
    }
}
