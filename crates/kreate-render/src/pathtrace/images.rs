//! The pictures the scene's materials read, where the shader finds them.
//!
//! They are the ones the viewport's materials read ([`crate::pictures`]), on
//! the device once. Where a shader can take any of many textures by its number
//! it reads them there, each at its own size (`pathtrace_numbered.wgsl`).
//! Elsewhere what it can index is the layers of one texture, which are all of
//! one size, so each is drawn into a layer of its own
//! (`pathtrace_layers.wgsl`): the picture as close as that size comes, and as
//! much memory again.
//!
//! Either way one that is not there yet is its mean colour until it is.

use std::num::NonZeroU32;
use std::sync::{Arc, OnceLock};

use crate::pictures::{hold, mip_levels, Held, Levels, Picture, TextureKind};

/// What a device needs for its shaders to take a texture by its number.
pub const BY_NUMBER: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
    .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
    .union(wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY);

/// The most textures there are numbers for. The last is for what is over: a
/// scene with more pictures than this shows those as white.
const MOST: u32 = 4096;

/// Whether this device's shaders can, and are let to: `KREATE_BINDLESS=0`
/// keeps to the layers.
pub(super) fn by_number_on(device: &wgpu::Device) -> bool {
    device.features().contains(BY_NUMBER)
        && device.limits().max_binding_array_elements_per_shader_stage >= MOST
        && std::env::var("KREATE_BINDLESS").map_or(true, |v| v != "0")
}

/// The size a layer has at most, and the most bytes the layers of one kind
/// take in all.
const LAYER_MAX: u32 = 4096;
const LAYERS_BUDGET: u64 = 512 << 20;

/// What a material's constants hold where its code reads one of `pictures`,
/// for each of them: by it the shader finds the picture among those handed
/// over together ([`super::PathTracer::set_scene`]).
///
/// Its number, for a device that goes by that; then which it is of its kind,
/// and whether that is numbers and not colours, for one that has layers.
pub fn places_of(pictures: &[Arc<Picture>]) -> Vec<[f32; 4]> {
    let mut of_kind = [0u32; 2];
    pictures
        .iter()
        .enumerate()
        .map(|(number, picture)| {
            let data = usize::from(picture.kind() == TextureKind::Data);
            let layer = of_kind[data];
            of_kind[data] += 1;
            let number = (number as u32).min(MOST - 1);
            [number as f32, layer as f32, data as f32, 0.0]
        })
        .collect()
}

/// How a device's shader reads the pictures, and the group they are bound in.
pub(super) struct Way {
    pub by_number: bool,
    pub layout: wgpu::BindGroupLayout,
    /// A white texel: where there is no picture, and for those over the most.
    white: OnceLock<wgpu::TextureView>,
}

/// The device pictures go to, and the way they go there.
#[derive(Clone, Copy)]
pub(super) struct On<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub way: &'a Way,
}

impl Way {
    pub fn new(device: &wgpu::Device, by_number: bool) -> Self {
        let texture = |binding, view_dimension, count| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension,
                multisampled: false,
            },
            count,
        };
        // An array of textures has its group to itself: `wgpu` lets it share
        // one with no uniform, and what followed it in the group would be
        // looked for past all the places it has, filled or not.
        let entries = match by_number {
            true => vec![texture(
                0,
                wgpu::TextureViewDimension::D2,
                NonZeroU32::new(MOST),
            )],
            false => vec![
                texture(0, wgpu::TextureViewDimension::D2Array, None),
                texture(1, wgpu::TextureViewDimension::D2Array, None),
            ],
        };
        Self {
            by_number,
            layout: device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("path trace pictures"),
                entries: &entries,
            }),
            white: OnceLock::new(),
        }
    }
}

impl On<'_> {
    fn bind(&self, resources: Vec<wgpu::BindingResource<'_>>) -> wgpu::BindGroup {
        let entries: Vec<_> = (0u32..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace pictures"),
            layout: &self.way.layout,
            entries: &entries,
        })
    }

    /// The pictures as they are now, by their numbers.
    fn bind_numbered(&self, held: &[Option<Arc<Held>>]) -> wgpu::BindGroup {
        let mut views: Vec<wgpu::TextureView> = held
            .iter()
            .flatten()
            .take(MOST as usize - 1)
            .map(|h| h.view())
            .collect();
        if views.is_empty() || held.len() > views.len() {
            views.push(self.white().clone());
        }
        let views: Vec<&wgpu::TextureView> = views.iter().collect();
        self.bind(vec![wgpu::BindingResource::TextureViewArray(&views)])
    }

    fn bind_layers(&self, layers: &[Layers; 2]) -> wgpu::BindGroup {
        let [colour, data] = layers.each_ref().map(|l| {
            l.texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        });
        self.bind(vec![
            wgpu::BindingResource::TextureView(&colour),
            wgpu::BindingResource::TextureView(&data),
        ])
    }

    fn white(&self) -> &wgpu::TextureView {
        self.way.white.get_or_init(|| {
            wgpu::util::DeviceExt::create_texture_with_data(
                self.device,
                self.queue,
                &wgpu::TextureDescriptor {
                    label: Some("path trace no picture"),
                    size: wgpu::Extent3d::default(),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[255; 4],
            )
            .create_view(&wgpu::TextureViewDescriptor::default())
        })
    }
}

/// A scene's pictures.
pub(super) struct Images {
    /// See [`places_of`].
    places: Vec<[f32; 4]>,
    /// Each of them, in the same order — but none where a layer has the whole
    /// of one, which then need not be kept for the tracer.
    held: Vec<Option<Arc<Held>>>,
    /// Which were on their way when last looked at.
    on_their_way: Vec<bool>,
    /// The colours' and the numbers', where the device goes by layers.
    layers: Option<[Layers; 2]>,
    pub bind: wgpu::BindGroup,
}

impl Images {
    /// `pictures` as the shader finds them, no side of any over `limit`. What
    /// `before` had of them stays where it is. Those not on the device yet are
    /// put there before this returns, or `aside`, and then the caller has
    /// [`Images::take_up`] them.
    pub fn put(
        before: Option<Images>,
        on: On<'_>,
        pictures: &[Arc<Picture>],
        limit: u32,
        aside: bool,
    ) -> Self {
        let places = places_of(pictures);
        let (held_before, layers_before) = before.map(|b| (b.held, b.layers)).unzip();
        let layers = (!on.way.by_number).then(|| {
            let (colour, data) = layers_before.flatten().map(|[c, d]| (c, d)).unzip();
            [(TextureKind::Color, colour), (TextureKind::Data, data)]
                .map(|(kind, before)| Layers::of(before, on.device, kind, pictures))
        });
        let has = |place: &[f32; 4], picture: &Picture| {
            let layers = layers.as_ref();
            layers.is_some_and(|l| l[place[2] as usize].has(place, picture))
        };
        let held: Vec<_> = pictures
            .iter()
            .zip(&places)
            .map(|(picture, place)| {
                (!has(place, picture)).then(|| hold(on.device, on.queue, picture, limit, true))
            })
            .collect();
        drop(held_before);
        if !aside {
            held.iter().flatten().for_each(|h| h.wait());
        }
        if on.way.by_number && pictures.len() >= MOST as usize {
            tracing::warn!(
                "the scene's materials read {} pictures: of those, {} are traced",
                pictures.len(),
                MOST - 1
            );
        }
        let bind = match &layers {
            Some(layers) => on.bind_layers(layers),
            None => on.bind_numbered(&[]),
        };
        let mut images = Self {
            places,
            // Of none as yet: every one is new to the group.
            on_their_way: Vec::new(),
            held,
            layers,
            bind,
        };
        images.take_up(on);
        images
    }

    /// What a surface's own picture is to the shader: see `pt_surfaces`.
    /// Below zero for none.
    pub fn place(&self, by_number: bool, picture: Option<usize>) -> f32 {
        let place = picture.and_then(|p| self.places.get(p));
        place.map_or(-1.0, |p| p[usize::from(!by_number)])
    }

    /// Whether one is still on its way, and its mean read in its place.
    pub fn waiting(&self) -> bool {
        self.on_their_way.contains(&true)
    }

    /// Has the shader read those that have come since it was last asked, and
    /// says whether there are any.
    pub fn take_up(&mut self, on: On<'_>) -> bool {
        // Asked before they are read: one that comes in between is taken up
        // the next time.
        let now: Vec<bool> = self
            .held
            .iter()
            .map(|h| h.as_ref().is_some_and(|h| h.on_its_way()))
            .collect();
        if now == self.on_their_way {
            return false;
        }
        self.on_their_way = now;
        let Some(layers) = &mut self.layers else {
            self.bind = on.bind_numbered(&self.held);
            return true;
        };
        let mut encoder = on
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("path trace layers"),
            });
        let levels = Levels::on(on.device);
        for (i, held) in self.held.iter_mut().enumerate() {
            let Some(it) = held.as_ref() else { continue };
            let (place, whole) = (self.places[i], !self.on_their_way[i]);
            let layers = &mut layers[place[2] as usize];
            layers.draw(&mut encoder, &levels, &place, it, whole);
            if whole {
                *held = None;
            }
        }
        on.queue.submit([encoder.finish()]);
        true
    }
}

/// The pictures of one kind: a layer each, all of one size.
struct Layers {
    texture: wgpu::Texture,
    /// The number of the picture each layer has, and whether the whole of it
    /// or only its mean.
    holds: Vec<Option<(u64, bool)>>,
}

impl Layers {
    /// Room for those of `pictures` that are of this kind: `before` again,
    /// where it is as large as they need.
    fn of(
        before: Option<Layers>,
        device: &wgpu::Device,
        kind: TextureKind,
        pictures: &[Arc<Picture>],
    ) -> Self {
        let sides: Vec<u32> = pictures
            .iter()
            .filter(|p| p.kind() == kind)
            .map(|p| p.width().max(p.height()))
            .collect();
        // With no picture there is a small layer nobody reads.
        let size = match sides.is_empty() {
            true => 4,
            false => layer_size(&sides),
        };
        let most = device.limits().max_texture_array_layers as usize;
        let count = sides.len().clamp(1, most);
        let fits = |b: &Layers| b.texture.width() == size && b.holds.len() == count;
        if let Some(before) = before.filter(fits) {
            return before;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path trace pictures"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: count as u32,
            },
            mip_level_count: mip_levels(size, size),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: kind.format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        Self {
            texture,
            holds: vec![None; count],
        }
    }

    /// Whether the whole of `picture` is where `place` says.
    fn has(&self, place: &[f32; 4], picture: &Picture) -> bool {
        self.holds.get(place[1] as usize) == Some(&Some((picture.serial(), true)))
    }

    /// Draws `held` where `place` says, unless it is there already.
    fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        levels: &Levels,
        place: &[f32; 4],
        held: &Held,
        whole: bool,
    ) {
        let layer = place[1] as usize;
        let now = Some((held.picture.serial(), whole));
        // One over the most layers there can be has none.
        let Some(holds) = self.holds.get_mut(layer).filter(|h| **h != now) else {
            return;
        };
        *holds = now;
        levels.fit(encoder, &held.view(), &self.texture, layer as u32);
    }
}

/// The size of layers for pictures whose larger sides are `sides`: as large
/// as the largest, a power of two, and halved until they all fit in the
/// budget.
fn layer_size(sides: &[u32]) -> u32 {
    // Never under five hundred and twelve: a small picture is made larger as a
    // sampler would, and there are to be texels enough for how it does.
    let largest = sides.iter().max().map_or(512, |s| (*s).max(512));
    let mut size = largest.min(LAYER_MAX).next_power_of_two();
    let count = sides.len().max(1) as u64;
    // A full chain of levels is a third again.
    while size > 64 && count * u64::from(size) * u64::from(size) * 4 * 4 / 3 > LAYERS_BUDGET {
        size /= 2;
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(kind: TextureKind) -> Arc<Picture> {
        Arc::new(Picture::of_pixels(1, 1, kind, vec![255; 4]))
    }

    /// Each picture has a number among them all and a layer among its kind.
    #[test]
    fn a_picture_is_found_by_its_number_or_by_its_layer() {
        use TextureKind::{Color, Data};
        let all = [Color, Data, Data, Color, Data].map(picture);
        assert_eq!(
            places_of(&all),
            [
                [0.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 1.0, 0.0],
                [2.0, 1.0, 1.0, 0.0],
                [3.0, 1.0, 0.0, 0.0],
                [4.0, 2.0, 1.0, 0.0],
            ]
        );
        // What there is no number for is the last one's, which is white.
        let many = vec![picture(Color); MOST as usize + 3];
        let places = places_of(&many);
        assert_eq!(places[MOST as usize - 2][0], (MOST - 2) as f32);
        assert_eq!(places[MOST as usize + 2][0], (MOST - 1) as f32);
        assert_eq!(places[MOST as usize + 2][1], (MOST + 2) as f32);
    }

    /// Layers keep the pictures' detail, within the budget.
    #[test]
    fn layers_are_as_large_as_the_largest_picture_while_they_fit() {
        assert_eq!(layer_size(&[1000]), 1024);
        assert_eq!(layer_size(&[16, 40]), 512);
        assert_eq!(layer_size(&[9000]), 4096);
        // Three hundred of them do not fit at that size.
        assert!(layer_size(&[1000; 300]) < 1024);
    }
}
