//! The `.mtl` beside an OBJ: its materials, and the pictures they name.
//!
//! The format is older than any surface model in use now and says little; what
//! its few numbers mean here is what Blender makes of them, that being the
//! program most of these files come from and go to: `Ns` as a roughness,
//! `map_Bump` as a normal map, and a picture in `map_Kd` in place of the plain
//! colour rather than multiplied by it.

use std::collections::HashMap;
use std::fmt::Write as _;

use glam::Vec3;

use crate::ir::{ImportImage, ImportMaterial, LossyNote};

/// Reads the files an OBJ names, which are found from beside it.
pub type Beside<'a> = dyn Fn(&str) -> Option<Vec<u8>> + 'a;

/// What reading a library's pictures fills in: each once, however many
/// materials name it.
#[derive(Default)]
pub(crate) struct Pictures {
    pub images: Vec<ImportImage>,
    read: HashMap<String, Option<usize>>,
    pub notes: Vec<LossyNote>,
}

impl Pictures {
    fn get(&mut self, name: &str, file: &Beside<'_>) -> Option<usize> {
        if let Some(known) = self.read.get(name) {
            return *known;
        }
        let decoded = file(name).and_then(|bytes| image::load_from_memory(&bytes).ok());
        let index = decoded.map(|decoded| {
            let rgba = decoded.to_rgba8();
            let bare = name.rsplit(['/', '\\']).next().unwrap_or(name);
            let stem = bare.rsplit_once('.').map_or(bare, |(stem, _)| stem);
            self.images.push(ImportImage {
                name: stem.to_string(),
                width: rgba.width(),
                height: rgba.height(),
                pixels: rgba.into_raw(),
            });
            self.images.len() - 1
        });
        if index.is_none() {
            self.notes.push(LossyNote::Unsupported {
                what: format!("the picture {name} could not be read"),
            });
        }
        self.read.insert(name.to_string(), index);
        index
    }
}

/// A map line's file, after its options, and its `-bm`.
///
/// The file is all that is left, spaces with it: a name with a space in it is
/// written bare by everything that writes one.
fn map_file(rest: &str) -> Option<(&str, Option<f32>)> {
    let mut rest = rest.trim();
    let mut bump = None;
    while rest.starts_with('-') {
        let (option, after) = rest.split_once(char::is_whitespace)?;
        let most = match option {
            "-blendu" | "-blendv" | "-boost" | "-bm" | "-cc" | "-clamp" | "-imfchan"
            | "-texres" | "-type" => 1,
            "-mm" => 2,
            "-o" | "-s" | "-t" => 3,
            // Not an option: a file whose name starts with a dash.
            _ => break,
        };
        rest = after.trim_start();
        for nth in 0..most {
            let Some((value, after)) = rest.split_once(char::is_whitespace) else {
                break;
            };
            let number = value.parse::<f32>().ok();
            // Three numbers at most: `-s 2 file` is allowed.
            if most == 3 && nth > 0 && number.is_none() {
                break;
            }
            if option == "-bm" {
                bump = number.filter(|b| b.is_finite());
            }
            rest = after.trim_start();
        }
    }
    (!rest.is_empty()).then_some((rest, bump))
}

/// The materials of one `.mtl`, by name, added to `out`. A material named
/// twice is the first of them, as every reader has it.
pub(crate) fn read(
    text: &str,
    file: &Beside<'_>,
    pictures: &mut Pictures,
    out: &mut HashMap<String, ImportMaterial>,
) {
    // The material being read, and its opacity picture: put on at its end,
    // whichever of the two was named first.
    let mut current: Option<ImportMaterial> = None;
    let mut mask: Option<usize> = None;
    let mut keep = |m: Option<ImportMaterial>, mask: Option<usize>, pictures: &mut Pictures| {
        let Some(mut m) = m else { return };
        if m.base_color_texture.is_some() {
            m.base_color[..3].fill(1.0);
        }
        if let Some(mask) = mask {
            cut_out(&mut m, mask, pictures);
        }
        out.entry(m.name.clone()).or_insert(m);
    };
    for line in text.lines() {
        let line = line.trim();
        let (keyword, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if keyword.eq_ignore_ascii_case("newmtl") {
            keep(current.take(), mask.take(), pictures);
            current = Some(ImportMaterial {
                name: rest.to_string(),
                ..Default::default()
            });
            continue;
        }
        let Some(m) = current.as_mut() else { continue };
        let numbers: Vec<f32> = rest
            .split_whitespace()
            .map_while(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .collect();
        // One number is a grey; `Kd spectral …` and `Kd xyz …` are nobody's.
        let colour = || match numbers.as_slice() {
            [r, g, b, ..] => Some(Vec3::new(*r, *g, *b).max(Vec3::ZERO)),
            [v] => Some(Vec3::splat(v.max(0.0))),
            _ => None,
        };
        let number = || numbers.first().copied();
        let unit = || number().map(|v| v.clamp(0.0, 1.0));
        match keyword.to_ascii_lowercase().as_str() {
            "kd" => {
                if let Some(c) = colour() {
                    let c = c.min(Vec3::ONE);
                    m.base_color[..3].copy_from_slice(&c.to_array());
                }
            }
            "ke" => {
                if let Some(c) = colour() {
                    // Past one is brightness, which is kept beside the colour.
                    let strength = c.max_element().max(1.0);
                    m.emissive = c / strength;
                    m.emissive_strength = strength;
                }
            }
            "ns" => {
                if let Some(n) = number() {
                    m.roughness = 1.0 - (n.clamp(0.0, 1000.0) / 1000.0).sqrt();
                }
            }
            "ni" => {
                if let Some(n) = number().filter(|n| *n >= 1.0) {
                    m.ior = n;
                }
            }
            "d" => {
                if let Some(a) = unit() {
                    m.base_color[3] = a;
                }
            }
            "tr" => {
                if let Some(t) = unit() {
                    m.base_color[3] = 1.0 - t;
                }
            }
            // The physically based extension, where a file has it.
            "pr" => m.roughness = unit().unwrap_or(m.roughness),
            "pm" => m.metallic = unit().unwrap_or(m.metallic),
            "map_kd" => {
                if let Some(i) = map_file(rest).and_then(|(f, _)| pictures.get(f, file)) {
                    m.base_color_texture = Some(i);
                }
            }
            "map_ke" => {
                if let Some(i) = map_file(rest).and_then(|(f, _)| pictures.get(f, file)) {
                    m.emissive_texture = Some(i);
                    if m.emissive == Vec3::ZERO {
                        m.emissive = Vec3::ONE;
                    }
                }
            }
            "map_bump" | "bump" | "norm" => {
                let Some((f, bump)) = map_file(rest) else {
                    continue;
                };
                let Some(i) = pictures.get(f, file) else {
                    continue;
                };
                // A height map is grey, and read as directions it would dent
                // the surface at random.
                let grey = pictures.images[i]
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0].abs_diff(p[1]) < 4 && p[1].abs_diff(p[2]) < 4);
                if grey {
                    pictures.notes.push(LossyNote::Unsupported {
                        what: format!("{}: {f} is a height map, which is not read", m.name),
                    });
                } else {
                    m.normal_texture = Some(i);
                    m.normal_scale = bump.unwrap_or(1.0);
                }
            }
            "map_d" => {
                mask = map_file(rest).and_then(|(f, _)| pictures.get(f, file));
            }
            _ => {}
        }
    }
    keep(current, mask, pictures);
}

/// Puts the opacity picture `mask` where a material keeps it: in the alpha of
/// its colour's picture.
fn cut_out(m: &mut ImportMaterial, mask: usize, pictures: &mut Pictures) {
    // Nearly always leaves and fences: cut out where it is clear.
    m.alpha_clip = Some(0.5);
    let b = &pictures.images[mask];
    let a = match m.base_color_texture {
        // The one picture for both: its alpha is the opacity already.
        Some(colour) if colour == mask => return,
        Some(colour) => &pictures.images[colour],
        // A plain colour, cut to shape.
        None => &ImportImage {
            name: String::new(),
            pixels: vec![255; b.pixels.len()],
            ..*b
        },
    };
    if (a.width, a.height) != (b.width, b.height) {
        pictures.notes.push(LossyNote::Unsupported {
            what: format!(
                "{}: its opacity picture is another size than its colour's, and is not read",
                m.name
            ),
        });
        m.alpha_clip = None;
        return;
    }
    // Its alpha, where it has one that says anything; its grey otherwise.
    let by_alpha = b.pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
    let mut both = a.clone();
    both.name = format!("{} {}", a.name, b.name).trim().to_string();
    for (to, from) in both
        .pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(b.pixels.as_chunks::<4>().0)
    {
        to[3] = if by_alpha { from[3] } else { from[0] };
    }
    pictures.images.push(both);
    m.base_color_texture = Some(pictures.images.len() - 1);
}

/// A name as an OBJ and its `.mtl` can both say it: many readers stop at a
/// space, and every one at the end of the line.
pub(crate) fn plain_name(name: &str) -> String {
    let plain: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() || c == '#' {
                '_'
            } else {
                c
            }
        })
        .collect();
    if plain.is_empty() {
        "material".to_string()
    } else {
        plain
    }
}

/// Writes one material, its pictures by the paths they were written to.
pub(crate) fn write(
    out: &mut String,
    name: &str,
    m: &ImportMaterial,
    pictures: &[Option<String>],
    notes: &mut Vec<LossyNote>,
) {
    let picture = |i: Option<usize>| i.and_then(|i| pictures.get(i)?.as_deref());
    let [r, g, b, a] = m.base_color;
    let e = m.emissive * m.emissive_strength;
    let _ = writeln!(out, "\nnewmtl {name}");
    let _ = writeln!(
        out,
        "Ns {}",
        (1.0 - m.roughness.clamp(0.0, 1.0)).powi(2) * 1000.0
    );
    let _ = writeln!(out, "Kd {r} {g} {b}");
    let _ = writeln!(out, "Ke {} {} {}", e.x, e.y, e.z);
    let _ = writeln!(out, "Ni {}", m.ior);
    let _ = writeln!(out, "d {a}");
    let _ = writeln!(out, "Pr {}", m.roughness);
    let _ = writeln!(out, "Pm {}", m.metallic);
    if let Some(p) = picture(m.base_color_texture) {
        let _ = writeln!(out, "map_Kd {p}");
        if m.alpha_clip.is_some() {
            let _ = writeln!(out, "map_d {p}");
        }
    }
    if let Some(p) = picture(m.emissive_texture) {
        let _ = writeln!(out, "map_Ke {p}");
    }
    if let Some(p) = picture(m.normal_texture) {
        let _ = writeln!(out, "map_Bump -bm {} {p}", m.normal_scale);
    }
    if m.metallic_roughness_texture.is_some() || m.occlusion_texture.is_some() {
        notes.push(LossyNote::Unsupported {
            what: format!(
                "{}: an .mtl has nowhere for a roughness, metal or occlusion picture",
                m.name
            ),
        });
    }
}
