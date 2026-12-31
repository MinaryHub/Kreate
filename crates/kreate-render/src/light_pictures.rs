//! The pictures in lamps' beams: a slide in front of a spot, a screen's picture
//! on a panel.
//!
//! Every lamp is looked at by one shader, in a loop, so their pictures cannot
//! each be a texture of its own there: they are the layers of one, all of a
//! size. A slide is read blurred — by how far off what it is thrown on is, or
//! how rough what mirrors it — so each layer has its smaller levels, down to
//! its mean.

/// How many texels a layer is across and down.
pub const SIDE: u32 = 512;
/// Its levels, from that down to one texel.
pub const LEVELS: u32 = SIDE.ilog2() + 1;
/// How many layers there are at most: a lamp whose picture is past it shines as
/// if it had none.
pub const MOST: usize = 16;

/// A picture to be put in a beam.
#[derive(Clone, Copy)]
pub struct SlidePicture<'a> {
    pub width: u32,
    pub height: u32,
    /// `Rgba16Float` texels, rows from the top: what gets through of each
    /// colour, one being all of it.
    pub pixels: &'a [u8],
    /// Whether it keeps its shape, black beside it, as before a spot; or is
    /// stretched over all of the square, as over a panel's face.
    pub keeps_shape: bool,
}

/// The layers, as the shader has them.
pub struct LightPictures {
    view: wgpu::TextureView,
    count: u32,
}

type Texel = [f32; 3];

impl LightPictures {
    /// None: one black texel, since a binding cannot be left out.
    pub fn none(device: &wgpu::Device) -> Self {
        Self {
            view: view_of(&texture(device, 1, 1, 1)),
            count: 0,
        }
    }

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, pictures: &[SlidePicture<'_>]) -> Self {
        use rayon::prelude::*;
        let pictures = &pictures[..pictures.len().min(MOST)];
        if pictures.is_empty() {
            return Self::none(device);
        }
        let whole = texture(device, SIDE, LEVELS, pictures.len() as u32);
        let layers: Vec<Vec<Vec<u8>>> = pictures.par_iter().map(levels).collect();
        for (layer, levels) in (0u32..).zip(&layers) {
            for (level, bytes) in (0u32..).zip(levels) {
                let side = SIDE >> level;
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &whole,
                        mip_level: level,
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
                        bytes_per_row: Some(side * 8),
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
        Self {
            view: view_of(&whole),
            count: pictures.len() as u32,
        }
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// How many there are.
    pub fn count(&self) -> u32 {
        self.count
    }
}

fn texture(device: &wgpu::Device, side: u32, levels: u32, layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("light pictures"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn view_of(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// A picture's layer, every level of it, as it goes up.
fn levels(picture: &SlidePicture<'_>) -> Vec<Vec<u8>> {
    let mut level = squared(picture);
    let mut side = SIDE as usize;
    let mut out = vec![packed(&level)];
    while side > 1 {
        let half = side / 2;
        let at = |x: usize, y: usize| level[y * side + x];
        level = (0..half * half)
            .map(|i| {
                let (x, y) = (i % half * 2, i / half * 2);
                let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                [0, 1, 2].map(|c| four.iter().map(|t| t[c]).sum::<f32>() / 4.0)
            })
            .collect();
        side = half;
        out.push(packed(&level));
    }
    out
}

fn packed(texels: &[Texel]) -> Vec<u8> {
    texels
        .iter()
        .flat_map(|t| [t[0], t[1], t[2], 1.0])
        .flat_map(|v| half::f16::from_f32(v).to_le_bytes())
        .collect()
}

/// The picture made square: across first, then down.
fn squared(picture: &SlidePicture<'_>) -> Vec<Texel> {
    let (w, h) = (
        picture.width.max(1) as usize,
        picture.height.max(1) as usize,
    );
    let side = SIDE as usize;
    // What there is of it, and none of what is clear.
    let read = |x: usize, y: usize| -> Texel {
        let from = (y * w + x) * 8;
        let Some(texel) = picture.pixels.get(from..from + 8) else {
            return [0.0; 3];
        };
        let v: Vec<f32> = (texel.as_chunks::<2>().0.iter())
            .map(|b| half::f16::from_le_bytes(*b).to_f32())
            .collect();
        let alpha = v[3].clamp(0.0, 1.0);
        [v[0], v[1], v[2]].map(|c| {
            if c.is_finite() {
                c.max(0.0) * alpha
            } else {
                0.0
            }
        })
    };
    let long = w.max(h) as f64;
    let part = |n: usize| match picture.keeps_shape {
        true => n as f64 / long,
        false => 1.0,
    };
    let across = weights(w, side, part(w));
    let down = weights(h, side, part(h));
    let sum = |of: &[(usize, f32)], at: &dyn Fn(usize) -> Texel| {
        of.iter().fold([0.0f32; 3], |all, &(i, by)| {
            let t = at(i);
            [0, 1, 2].map(|c| all[c] + t[c] * by)
        })
    };
    let rows: Vec<Texel> = (0..h)
        .flat_map(|y| across.iter().map(move |of| (y, of)))
        .map(|(y, of)| sum(of, &|x| read(x, y)))
        .collect();
    down.iter()
        .flat_map(|of| (0..side).map(move |x| (x, of)))
        .map(|(x, of)| sum(of, &|y| rows[y * side + x]))
        .collect()
}

/// For each of `to` texels, which of the `from` ones it is made of and how much
/// of each: a tent as wide as either's texel, the wider of the two. The
/// picture covers `part` of the way across, in the middle; what is beside it is
/// made of nothing.
fn weights(from: usize, to: usize, part: f64) -> Vec<Vec<(usize, f32)>> {
    let each = from as f64 / (to as f64 * part);
    let wide = each.max(1.0);
    (0..to)
        .map(|i| {
            // Its middle, in the picture's texels.
            let at = ((i as f64 + 0.5) / to as f64 - 0.5) / part * from as f64 + from as f64 * 0.5;
            if at < 0.0 || at > from as f64 {
                return Vec::new();
            }
            let first = (at - wide - 0.5).floor().max(0.0) as usize;
            let last = ((at + wide + 0.5).ceil() as usize).min(from);
            let mut of: Vec<(usize, f64)> = (first..last)
                .map(|j| (j, 1.0 - (j as f64 + 0.5 - at).abs() / wide))
                .filter(|(_, by)| *by > 0.0)
                .collect();
            let all: f64 = of.iter().map(|(_, by)| by).sum();
            if all <= 0.0 {
                of = vec![((at as usize).min(from - 1), 1.0)];
            }
            let all = all.max(1e-9);
            let all = if of.len() == 1 { of[0].1 } else { all };
            of.into_iter()
                .map(|(j, by)| (j, (by / all) as f32))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, of: impl Fn(u32, u32) -> [f32; 4]) -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| of(x, y))
            .flat_map(|v| half::f16::from_f32(v).to_le_bytes())
            .collect()
    }

    fn texel(level: &[u8], side: usize, x: usize, y: usize) -> [f32; 3] {
        let from = (y * side + x) * 8;
        [0, 2, 4].map(|c| half::f16::from_le_bytes([level[from + c], level[from + c + 1]]).to_f32())
    }

    #[test]
    fn a_layers_last_level_is_its_mean() {
        // The left half lets red by, the right nothing.
        let pixels = picture(64, 64, |x, _| [f32::from(u8::from(x < 32)), 0.0, 0.0, 1.0]);
        let made = levels(&SlidePicture {
            width: 64,
            height: 64,
            pixels: &pixels,
            keeps_shape: false,
        });
        assert_eq!(made.len(), LEVELS as usize);
        let side = SIDE as usize;
        assert!(texel(&made[0], side, side / 4, side / 2)[0] > 0.99);
        assert!(texel(&made[0], side, side * 3 / 4, side / 2)[0] < 0.01);
        let mean = texel(&made[LEVELS as usize - 1], 1, 0, 0);
        assert!((mean[0] - 0.5).abs() < 0.01, "{mean:?}");
        assert_eq!(mean[1], 0.0);
    }

    #[test]
    fn a_wide_picture_keeps_its_shape_before_a_spot_and_fills_a_panel() {
        let pixels = picture(200, 100, |_, _| [1.0; 4]);
        let made = |keeps_shape| {
            squared(&SlidePicture {
                width: 200,
                height: 100,
                pixels: &pixels,
                keeps_shape,
            })
        };
        let side = SIDE as usize;
        let at = |of: &[Texel], x: usize, y: usize| of[y * side + x][0];
        let kept = made(true);
        // Nothing over and under it, and all of it from side to side.
        assert_eq!(at(&kept, side / 2, side / 8), 0.0);
        assert!((at(&kept, side / 2, side / 2) - 1.0).abs() < 1e-3);
        assert!((at(&kept, 2, side / 2) - 1.0).abs() < 1e-3);
        let filled = made(false);
        assert!(filled.iter().all(|t| (t[0] - 1.0).abs() < 1e-3));
    }

    #[test]
    fn what_is_clear_in_it_lets_nothing_by() {
        let pixels = picture(8, 8, |_, y| [1.0, 1.0, 1.0, f32::from(u8::from(y < 4))]);
        let made = squared(&SlidePicture {
            width: 8,
            height: 8,
            pixels: &pixels,
            keeps_shape: true,
        });
        let side = SIDE as usize;
        assert!(made[side * (side / 4) + side / 2][1] > 0.99);
        assert!(made[side * (side * 3 / 4) + side / 2][1] < 0.01);
    }
}
