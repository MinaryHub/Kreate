//! The `.mtl` beside an OBJ: its materials, and the pictures they name.
//!
//! The format is older than any surface model in use now and says little; what
//! its few numbers mean here is what Blender makes of them, that being the
//! program most of these files come from and go to: `Ns` as a roughness,
//! `map_Bump` as a normal map, and a picture in `map_Kd` in place of the plain
//! colour rather than multiplied by it. Roughness and metal are its extension's
//! too: `Pr` and `Pm`, and a picture of each in `map_Pr` and `map_Pm`. Glass is
//! a surface that is hardly there, by `d`; how much of it is glass is in `Pt`,
//! which is Kreate's own: its transmission, and how solid it is beside that.

use std::collections::HashMap;
use std::fmt::Write as _;

use glam::{Affine2, Vec2, Vec3};

use crate::image_import::Amount;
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
    /// Reads all of `names` that have not been, unpacking them at once.
    fn look_at<'n>(&mut self, names: impl Iterator<Item = &'n str>, file: &Beside<'_>) {
        let mut new: Vec<&str> = Vec::new();
        for name in names {
            if !self.read.contains_key(name) && !new.contains(&name) {
                new.push(name);
            }
        }
        let packed = new.iter().map(|name| {
            let bare = name.rsplit(['/', '\\']).next().unwrap_or(name);
            let stem = bare.rsplit_once('.').map_or(bare, |(stem, _)| stem);
            (stem.to_string(), file(name).unwrap_or_default())
        });
        let unpacked = crate::image_import::unpack_all(packed.collect());
        for (name, image) in new.into_iter().zip(unpacked) {
            let index = image.map(|image| {
                self.images.push(image);
                self.images.len() - 1
            });
            if index.is_none() {
                self.notes.push(LossyNote::Unsupported {
                    what: format!("the picture {name} could not be read"),
                });
            }
            self.read.insert(name.to_string(), index);
        }
    }

    fn get(&self, name: &str) -> Option<usize> {
        *self.read.get(name)?
    }
}

/// A map line: its file, how strong a bump it is (`-bm`), and how it lies on
/// the surface: so many times over (`-s`), and moved (`-o`).
struct Map<'a> {
    file: &'a str,
    bump: Option<f32>,
    lie: Affine2,
}

/// Reads a map line, its options first.
///
/// The file is all that is left, spaces with it: a name with a space in it is
/// written bare by everything that writes one.
fn map_line(rest: &str) -> Option<Map<'_>> {
    let mut rest = rest.trim();
    let mut bump = None;
    let (mut times, mut moved) = (Vec2::ONE, Vec2::ZERO);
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
            let number = value.parse::<f32>().ok().filter(|v| v.is_finite());
            // Three numbers at most: `-s 2 file` is allowed.
            if most == 3 && nth > 0 && number.is_none() {
                break;
            }
            match (option, number) {
                ("-bm", _) => bump = number,
                ("-s", Some(v)) if nth < 2 && v != 0.0 => times[nth] = v,
                ("-o", Some(v)) if nth < 2 => moved[nth] = v,
                _ => {}
            }
            rest = after.trim_start();
        }
    }
    (!rest.is_empty()).then_some(Map {
        file: rest,
        bump,
        lie: Affine2::from_scale_angle_translation(times, 0.0, moved),
    })
}

/// A material whose lines are being read. Its pictures are put on at its end,
/// whichever of them and of its numbers was named first.
#[derive(Default)]
struct Making {
    m: ImportMaterial,
    colour: Option<(Affine2, usize)>,
    normal: Option<(Affine2, usize)>,
    rough: Option<(Affine2, usize)>,
    metal: Option<(Affine2, usize)>,
    glow: Option<(Affine2, usize)>,
    mask: Option<(Affine2, usize)>,
    /// Its transmission, and its opacity in place of `d`.
    glass: Option<(f32, f32)>,
}

impl Making {
    /// The material, and how its pictures lie.
    fn done(self, pictures: &mut Pictures) -> (ImportMaterial, Affine2) {
        let mut m = self.m;
        let maps = [
            ("colour", self.colour, true),
            ("normal", self.normal, true),
            ("roughness", self.rough, true),
            ("metal", self.metal, true),
            ("emission", self.glow, false),
        ];
        let (lie, maps) = crate::ir::laid_alike(&m.name, maps, &mut pictures.notes);
        let [colour, normal, rough, metal, glow] = maps;
        m.base_color_texture = colour;
        m.normal_texture = normal;
        m.emissive_texture = glow;
        if colour.is_some() {
            m.base_color[..3].fill(1.0);
        }
        if self.glow.is_some() && glow.is_none() {
            m.emissive = Vec3::ZERO;
        } else if glow.is_some() && m.emissive == Vec3::ZERO {
            m.emissive = Vec3::ONE;
        }
        let grey = |i: Option<usize>| i.map(|i| (i, 0));
        m.wear_metal_and_rough(grey(metal), grey(rough), &mut pictures.images);
        if let Some((transmission, alpha)) = self.glass {
            m.transmission = transmission;
            m.base_color[3] = alpha;
        }
        if let Some((_, mask)) = self.mask {
            cut_out(&mut m, mask, &mut pictures.images, &mut pictures.notes);
        }
        (m, lie.unwrap_or(Affine2::IDENTITY))
    }
}

/// The materials of one `.mtl`, by name and each with how its pictures lie,
/// added to `out`. A material named twice is the first of them, as every
/// reader has it.
pub(crate) fn read(
    text: &str,
    file: &Beside<'_>,
    pictures: &mut Pictures,
    out: &mut HashMap<String, (ImportMaterial, Affine2)>,
) {
    let maps = [
        "map_kd", "map_ke", "map_bump", "bump", "norm", "map_d", "map_pr", "map_pm",
    ];
    let named = text.lines().filter_map(|line| {
        let (keyword, rest) = line.trim().split_once(char::is_whitespace)?;
        let is_map = maps.iter().any(|m| keyword.eq_ignore_ascii_case(m));
        is_map.then(|| map_line(rest)).flatten().map(|m| m.file)
    });
    pictures.look_at(named, file);
    let mut current: Option<Making> = None;
    let mut keep = |making: Option<Making>, pictures: &mut Pictures| {
        if let Some(making) = making {
            let name = making.m.name.clone();
            out.entry(name).or_insert_with(|| making.done(pictures));
        }
    };
    for line in text.lines() {
        let line = line.trim();
        let (keyword, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if keyword.eq_ignore_ascii_case("newmtl") {
            keep(current.take(), pictures);
            let mut making = Making::default();
            making.m.name = rest.to_string();
            current = Some(making);
            continue;
        }
        let Some(making) = current.as_mut() else {
            continue;
        };
        let m = &mut making.m;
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
        let picture = |pictures: &Pictures| {
            let map = map_line(rest)?;
            Some((map.lie, pictures.get(map.file)?))
        };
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
            "pt" => {
                let alpha = numbers.get(1).map_or(1.0, |a| a.clamp(0.0, 1.0));
                making.glass = unit().map(|t| (t, alpha));
            }
            "map_pr" => making.rough = picture(pictures),
            "map_pm" => making.metal = picture(pictures),
            "map_kd" => making.colour = picture(pictures),
            "map_ke" => making.glow = picture(pictures),
            "map_d" => making.mask = picture(pictures),
            "map_bump" | "bump" | "norm" => {
                let Some((lie, i)) = picture(pictures) else {
                    continue;
                };
                if crate::image_import::is_grey(&pictures.images[i]) {
                    let file = &pictures.images[i].name;
                    let what = format!("{}: {file} is a height map, which is not read", m.name);
                    pictures.notes.push(LossyNote::Unsupported { what });
                } else {
                    making.normal = Some((lie, i));
                    m.normal_scale = map_line(rest).and_then(|m| m.bump).unwrap_or(1.0);
                }
            }
            _ => {}
        }
    }
    keep(current, pictures);
}

/// Puts the opacity picture `mask` where a material keeps it: in the alpha of
/// its colour's picture.
pub(crate) fn cut_out(
    m: &mut ImportMaterial,
    mask: usize,
    images: &mut Vec<ImportImage>,
    notes: &mut Vec<LossyNote>,
) {
    // Nearly always leaves and fences: cut out where it is clear.
    m.alpha_clip = Some(0.5);
    let b = &images[mask];
    let a = match m.base_color_texture {
        // The one picture for both: its alpha is the opacity already.
        Some(colour) if colour == mask => return,
        Some(colour) => &images[colour],
        // A plain colour, cut to shape.
        None => &ImportImage {
            name: String::new(),
            pixels: vec![255; b.pixels.len()],
            ..*b
        },
    };
    if (a.width, a.height) != (b.width, b.height) {
        notes.push(LossyNote::Unsupported {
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
    images.push(both);
    m.base_color_texture = Some(images.len() - 1);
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

/// Writes one material, its pictures by the paths they were written to, its
/// roughness and metal as they are by themselves, and how `solid` it looks.
pub(crate) fn write(
    out: &mut String,
    name: &str,
    m: &ImportMaterial,
    solid: f32,
    [rough, metal]: [Amount; 2],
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
        (1.0 - rough.0.clamp(0.0, 1.0)).powi(2) * 1000.0
    );
    let _ = writeln!(out, "Kd {r} {g} {b}");
    let _ = writeln!(out, "Ke {} {} {}", e.x, e.y, e.z);
    let _ = writeln!(out, "Ni {}", m.ior);
    let _ = writeln!(out, "d {solid}");
    if m.transmission > 0.0 {
        let _ = writeln!(out, "Pt {} {a}", m.transmission);
    }
    let _ = writeln!(out, "Pr {}", rough.0);
    let _ = writeln!(out, "Pm {}", metal.0);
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
    if let Some(p) = picture(rough.1) {
        let _ = writeln!(out, "map_Pr {p}");
    }
    if let Some(p) = picture(metal.1) {
        let _ = writeln!(out, "map_Pm {p}");
    }
    if m.occlusion_texture.is_some() {
        notes.push(LossyNote::Unsupported {
            what: format!("{}: an .mtl has nowhere for an occlusion picture", m.name),
        });
    }
}
