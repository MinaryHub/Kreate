//! The images the studio and flat modes show: Blender's solid-mode Texture
//! colour.
//!
//! Not the rendered mode's pictures at their full size, on purpose. Those
//! modes compile no materials — that is what keeps them light — and all they
//! want of an image is its colour across the surface's UVs. So this is one
//! small array of its own, one layer per base-colour image, every image
//! resampled to one square size, with its mip chain so a distant brick wall
//! does not shimmer. A slot names its layer in the object's uniform
//! (`slot_layers`), and the solid shader reads it there.
//!
//! Making a small one of a large image is work, so it is done beside the
//! window's ([`crate::aside`]), once for all the views that show it; until it
//! is there its layer is the image's mean colour.

use std::sync::{Arc, Mutex, Weak};

use crate::aside::{lock, run_for, Lane, Slot};
use crate::pictures::{halved, mip_levels, Picture, TextureKind};

/// The largest a layer is: four layers of this cost four megabytes each with
/// their mips, which is what a modelling view can spend on a preview.
pub const MAX_SIZE: u32 = 512;
/// How many images can be shown at once; slots past these show their colour.
pub const MAX_LAYERS: usize = 16;

pub struct SolidTextures {
    pub layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pub bind: wgpu::BindGroup,
    texture: wgpu::Texture,
    layers: Vec<Layer>,
    /// Counts what has been written, for those who made something of it.
    changes: u64,
}

struct Layer {
    of: Arc<Small>,
    /// Whether the device has it, or no more than its mean colour.
    sent: bool,
}

/// An image made small: every level of a square one, the largest first.
struct Small {
    picture: Arc<Picture>,
    size: u32,
    there: Slot<Arc<Vec<Vec<u8>>>>,
}

/// Every one a view still shows.
static SMALL: Mutex<Vec<Weak<Small>>> = Mutex::new(Vec::new());
static LANE: Lane = Lane::new("solid images", 2);

impl Small {
    /// Of `picture`, `size` on a side: the one there is, or a new one on its
    /// way.
    fn of(picture: &Arc<Picture>, size: u32) -> Arc<Self> {
        let mut all = lock(&SMALL);
        all.retain(|s| s.strong_count() > 0);
        let found = all
            .iter()
            .filter_map(Weak::upgrade)
            .find(|s| s.size == size && s.picture.serial() == picture.serial());
        if let Some(found) = found {
            return found;
        }
        let made = Arc::new(Self {
            picture: picture.clone(),
            size,
            there: Slot::new(),
        });
        all.push(Arc::downgrade(&made));
        drop(all);
        let its = made.clone();
        LANE.put(move || {
            run_for(&its.there, || {
                if Arc::strong_count(&its) == 1 {
                    return Err("it was no longer wanted".into());
                }
                // To about the size first, in light: a resample alone reads
                // four texels of the hundreds that come to one.
                let (width, height, pixels) = its.picture.reduced(its.size * 2);
                Ok(Arc::new(levels_of(resample(
                    &pixels, width, height, its.size,
                ))))
            });
        });
        made
    }

    /// What is shown until it is there.
    fn mean(&self) -> Vec<Vec<u8>> {
        (0..mip_levels(self.size, self.size))
            .map(|level| {
                let side = (self.size >> level).max(1) as usize;
                self.picture.mean().repeat(side * side)
            })
            .collect()
    }
}

/// `pixels` (`width` × `height`) resampled to `size` square, bilinear in the
/// encoded values — a preview's accuracy, and what keeps this free of a
/// decode per texel.
fn resample(pixels: &[u8], width: u32, height: u32, size: u32) -> Vec<u8> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    if pixels.len() < w * h * 4 {
        out.resize((size * size * 4) as usize, 255);
        return out;
    }
    for y in 0..size {
        for x in 0..size {
            let fx = (x as f32 + 0.5) / size as f32 * w as f32 - 0.5;
            let fy = (y as f32 + 0.5) / size as f32 * h as f32 - 0.5;
            let (x0, y0) = (fx.floor().max(0.0) as usize, fy.floor().max(0.0) as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (tx, ty) = (
                (fx - x0 as f32).clamp(0.0, 1.0),
                (fy - y0 as f32).clamp(0.0, 1.0),
            );
            for c in 0..4 {
                let at = |px: usize, py: usize| pixels[(py * w + px) * 4 + c] as f32;
                let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                out.push((top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    out
}

/// A square image and every smaller level of it.
fn levels_of(level0: Vec<u8>) -> Vec<Vec<u8>> {
    let mut side = (level0.len() / 4).isqrt() as u32;
    let mut levels = vec![level0];
    while side > 1 {
        let above = &levels[levels.len() - 1];
        let (next, _, level) = halved(above, side, side, TextureKind::Color);
        side = next;
        levels.push(level);
    }
    levels
}

impl SolidTextures {
    pub fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("solid textures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        })
    }

    /// Nothing to show yet: one empty layer, which no slot names.
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = Self::layout(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("solid textures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let (texture, bind) = Self::array(device, &layout, &sampler, 1, 1);
        Self {
            layout,
            sampler,
            bind,
            texture,
            layers: Vec::new(),
            changes: 0,
        }
    }

    /// How many images it holds now.
    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// Replaces what it holds with `pictures`, one layer each, the first
    /// [`MAX_LAYERS`] of them: before this returns, or `aside`, and then the
    /// caller has [`SolidTextures::take_up`] them.
    pub fn set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pictures: &[Arc<Picture>],
        aside: bool,
    ) {
        let pictures = &pictures[..pictures.len().min(MAX_LAYERS)];
        // As large as the largest image needs, a power of two, no more than
        // the cap.
        let largest = pictures.iter().map(|p| p.width().max(p.height())).max();
        let size = largest
            .unwrap_or(1)
            .clamp(1, MAX_SIZE)
            .next_power_of_two()
            .min(MAX_SIZE);
        let layers: Vec<Arc<Small>> = pictures.iter().map(|p| Small::of(p, size)).collect();
        let same = |(held, of): (&Layer, &Arc<Small>)| Arc::ptr_eq(&held.of, of);
        if layers.len() != self.layers.len() || !self.layers.iter().zip(&layers).all(same) {
            (self.texture, self.bind) = Self::array(
                device,
                &self.layout,
                &self.sampler,
                size,
                layers.len().max(1) as u32,
            );
            self.layers = layers
                .into_iter()
                .map(|of| Layer { of, sent: false })
                .collect();
            self.changes += 1;
            if aside {
                for (i, layer) in self.layers.iter().enumerate() {
                    if layer.of.there.ready().is_none() {
                        self.write(queue, i as u32, &layer.of.mean());
                    }
                }
            }
        }
        if !aside {
            for layer in &self.layers {
                let _ = layer.of.there.wait();
            }
        }
        self.take_up(queue);
    }

    /// Whether one of them is still on its way.
    pub fn waiting(&self) -> bool {
        self.layers.iter().any(|l| !l.sent && l.of.there.making())
    }

    /// Sends the device those that have come since. Whether there were any.
    pub fn take_up(&mut self, queue: &wgpu::Queue) -> bool {
        let come: Vec<_> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.sent)
            .filter_map(|(i, l)| Some((i, l.of.there.ready()?)))
            .collect();
        for (i, levels) in &come {
            self.write(queue, *i as u32, levels);
            self.layers[*i].sent = true;
        }
        self.changes += come.len() as u64;
        !come.is_empty()
    }

    /// Another number when what it holds is another.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    fn write(&self, queue: &wgpu::Queue, layer: u32, levels: &[Vec<u8>]) {
        for (level, bytes) in levels.iter().enumerate() {
            let side = (self.texture.width() >> level).max(1);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * 4),
                    rows_per_image: Some(side),
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn array(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        size: u32,
        layers: u32,
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("solid textures"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers,
            },
            mip_level_count: mip_levels(size, size),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("solid textures"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (texture, bind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_a_flat_colour_and_scales_a_checker() {
        let red = [200u8, 10, 10, 255].repeat(4);
        let out = resample(&red, 2, 2, 8);
        assert_eq!(out.len(), 8 * 8 * 4);
        assert!(out.chunks(4).all(|p| p == [200, 10, 10, 255]));
        // Left half black, right half white: still so at a larger size.
        let half = [[0u8, 0, 0, 255], [255, 255, 255, 255]].concat();
        let out = resample(&half, 2, 1, 4);
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
        assert_eq!(&out[12..16], &[255, 255, 255, 255]);
    }

    /// A small one is made once for however many views show it, has every
    /// level down to one texel, and stands as its mean colour till then.
    #[test]
    fn an_image_is_made_small_once_with_every_level() {
        let picture = Arc::new(Picture::of_pixels(
            1000,
            500,
            TextureKind::Color,
            [90, 120, 30, 255].repeat(1000 * 500),
        ));
        let small = Small::of(&picture, 256);
        assert!(Arc::ptr_eq(&small, &Small::of(&picture, 256)));
        assert!(!Arc::ptr_eq(&small, &Small::of(&picture, 128)));
        let crate::aside::Made::Ready(levels) = small.there.wait() else {
            panic!("it was made");
        };
        assert_eq!(levels.len() as u32, mip_levels(256, 256));
        for (own, mean) in levels.iter().zip(small.mean()) {
            assert_eq!(own.len(), mean.len());
            assert_eq!(own, &mean, "a flat colour is its own mean");
        }
    }
}
