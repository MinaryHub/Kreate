//! The asset browser's library: what can be added, from where, and the
//! fetching of it.
//!
//! Of its sources, two to begin with. **Local folders** the user names, read for scene files,
//! environment images and folders of texture maps. **Poly Haven**, whose
//! models, textures and HDRIs are CC0 and whose API is free for any use,
//! asking only that requests say which program they come from and that the
//! program says where its assets come from — the panel's credit line.
//!
//! # Why curl
//!
//! For the reason `contact` gives: an HTTPS stack in Rust brings certificate
//! bundles the dependency policy does not allow, and `curl` is on every
//! machine Kreate runs on, using the system's own certificates.
//!
//! # Everything lands in the cache first
//!
//! A list, a thumbnail and an asset's files are each written under
//! [`cache_root`] and read from there, so a second look costs nothing and a
//! machine that has gone offline still has what it fetched. An asset's files
//! keep the layout its source gives them, which is what lets a glTF find the
//! textures it names beside it.
//!
//! What arrives over the network is not trusted: it is parsed by the same
//! bounded readers as a file somebody opened, and a download is capped.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// What an asset is, which decides what adding it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A scene file: added beside what is there.
    Model,
    /// A set of texture maps: a material, put on the active object.
    Material,
    /// An environment image: the world's light.
    Hdri,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Model, Self::Material, Self::Hdri];

    fn polyhaven(self) -> &'static str {
        match self {
            Kind::Model => "models",
            Kind::Material => "textures",
            Kind::Hdri => "hdris",
        }
    }
}

/// Where the assets come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Local,
    PolyHaven,
    /// ambientCG: CC0 materials and HDRIs, each a zip of its maps.
    AmbientCg,
    /// Poly Pizza: low-poly models, CC0 and CC-BY, many of them animated.
    /// Its API wants a key of the user's own; see [`polypizza_key`].
    PolyPizza,
    /// Models made by AI from words or a picture — see `crate::generate` —
    /// and kept to be added again.
    Generated,
    /// Objaverse: the Creative Commons models of Sketchfab, kept on Hugging
    /// Face — found with Sketchfab's own search, fetched from the dataset,
    /// neither asking for an account.
    Objaverse,
    /// NVIDIA's SimReady models, everyday and workshop things made to size,
    /// CC BY, kept on Hugging Face. See [`crate::nvidia`].
    Nvidia,
    /// Sketchfab itself, signed in with the user's API token: their own
    /// models, their likes, and everything downloadable. See
    /// [`crate::sketchfab`].
    Sketchfab,
}

impl Source {
    pub const ALL: [Self; 8] = [
        Self::Local,
        Self::PolyHaven,
        Self::AmbientCg,
        Self::Nvidia,
        Self::Objaverse,
        Self::PolyPizza,
        Self::Generated,
        Self::Sketchfab,
    ];

    /// Whether assets come over the network.
    pub fn online(self) -> bool {
        !matches!(self, Source::Local | Source::Generated)
    }

    /// Whether the source offers sizes to choose from. Poly Pizza's models
    /// come in the one size their maker made.
    pub fn sized(self) -> bool {
        matches!(self, Source::PolyHaven | Source::AmbientCg | Source::Nvidia)
    }

    /// Whether the source searches itself: it holds too many to list, so the
    /// search box asks it rather than filtering what was listed.
    pub fn searched(self) -> bool {
        matches!(
            self,
            Source::PolyPizza | Source::Objaverse | Source::Sketchfab
        )
    }
}

/// What a list asks a searched source for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// The words searched for; empty for what is popular.
    pub text: String,
    /// Only what moves.
    pub animated: bool,
}

/// One asset, as the browser lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Unique within its source: Poly Haven's slug, or a local path.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub source: Source,
    /// What a search matches beside the name: categories and tags.
    pub tags: Vec<String>,
    /// Who made it, for the tile's hover.
    pub authors: String,
    /// For a local asset, the file or the folder of maps.
    pub path: Option<PathBuf>,
    /// Where an online source keeps its picture and its file, when the list
    /// says so rather than a rule the source follows.
    pub thumbnail_url: Option<String>,
    pub download_url: Option<String>,
    /// The licence, when it is not the source's one for everything: Poly
    /// Pizza's models are CC0 or CC-BY, and CC-BY asks for a credit.
    pub licence: Option<String>,
    /// Whether the model moves: a character with its walk, a door that
    /// opens.
    pub animated: bool,
}

impl Entry {
    /// Nothing but the fields a list fills in for every source, for the rest
    /// to be spread over.
    pub fn blank() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: Kind::Model,
            source: Source::Local,
            tags: Vec::new(),
            authors: String::new(),
            path: None,
            thumbnail_url: None,
            download_url: None,
            licence: None,
            animated: false,
        }
    }

    /// The line a CC-BY licence asks for, `None` when nothing is owed.
    pub fn credit(&self) -> Option<String> {
        let licence = self.licence.as_deref()?;
        let upper = licence.to_ascii_uppercase();
        (upper.contains("BY") || upper.contains("ATTRIBUTION")).then(|| {
            format!(
                "\"{}\" by {} ({}) {licence}",
                self.name,
                self.authors,
                match self.source {
                    Source::PolyPizza => format!("https://poly.pizza/m/{}", self.id),
                    Source::Objaverse | Source::Sketchfab => {
                        format!("https://sketchfab.com/3d-models/{}", self.id)
                    }
                    Source::Nvidia => format!("{}/tree/main/{}", crate::nvidia::PAGE, self.id),
                    _ => self.source.tag().to_string(),
                }
            )
        })
    }

    /// Whether every word of `search` is in the name or a tag.
    pub fn matches(&self, search: &str) -> bool {
        let name = self.name.to_lowercase();
        search.split_whitespace().all(|word| {
            let word = word.to_lowercase();
            name.contains(&word) || self.tags.iter().any(|t| t.contains(&word))
        })
    }
}

/// An asset fetched and on disk, ready to add.
#[derive(Clone, Debug, PartialEq)]
pub enum Ready {
    /// A scene file.
    Model(PathBuf),
    /// Texture maps, each where it is on disk.
    Material(Maps),
    /// An environment image.
    Hdri(PathBuf),
}

/// A material's maps. Only the colour is required.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Maps {
    pub color: Option<PathBuf>,
    pub roughness: Option<PathBuf>,
    /// OpenGL-convention (+Y up), which is Kreate's.
    pub normal: Option<PathBuf>,
    pub metallic: Option<PathBuf>,
}

/// A picture as eight-bit RGBA rows: width, height, pixels.
pub type Picture = (u32, u32, Vec<u8>);

/// What a background job reports.
#[derive(Debug)]
pub enum Event {
    Listed {
        source: Source,
        kind: Kind,
        result: Result<Vec<Entry>, String>,
    },
    /// A thumbnail, as eight-bit RGBA rows; `None` when there is none.
    Thumbnail { id: String, image: Option<Picture> },
    /// How a long job — a model being made — is going.
    Progress(String),
    /// Boxed: an entry and a set of paths are several times the size of the
    /// other events, and every event would pay for them.
    Fetched {
        entry: Box<Entry>,
        result: Box<Result<Ready, String>>,
    },
}

/// The sizes Poly Haven offers that are worth fetching by default.
pub const RESOLUTIONS: [&str; 3] = ["1k", "2k", "4k"];

/// Where fetched assets are kept: beside the autosaves, in the cache the
/// platform clears when it needs room.
pub fn cache_root() -> Option<PathBuf> {
    crate::docfile::autosave_root().and_then(|dir| dir.parent().map(|p| p.join("assets")))
}

/// The local folders the browser reads, one a line.
pub fn folders_path() -> Option<PathBuf> {
    crate::prefs::config_dir().map(|dir| dir.join("asset_folders.txt"))
}

pub fn load_folders() -> Vec<PathBuf> {
    folders_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_folders(folders: &[PathBuf]) -> Result<(), std::io::Error> {
    let Some(path) = folders_path() else {
        return Ok(());
    };
    let text: String = folders
        .iter()
        .map(|p| format!("{}\n", p.display()))
        .collect();
    crate::prefs::write_atomic(&path, &text)
}

// --- the network ------------------------------------------------------------

/// The most one download may be. Poly Haven's 4k models are well under it.
const MAX_BYTES: u64 = 1_073_741_824;

/// Fetches `url` into `dest`, through a temporary file renamed into place —
/// so an interrupted download is never mistaken for a finished one.
pub(crate) fn download(url: &str, dest: &Path) -> Result<(), String> {
    crate::http::download_to_file(url, dest, MAX_BYTES)
}

/// `url` as text, cached at `dest` for a day: an asset list changes when
/// somebody publishes, not by the minute.
pub(crate) fn cached_text(url: &str, dest: &Path) -> Result<String, String> {
    let fresh = std::fs::metadata(dest)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 24 * 3600);
    if !fresh {
        if let Err(e) = download(url, dest) {
            // Offline with an old copy: the old copy.
            if !dest.exists() {
                return Err(e);
            }
        }
    }
    std::fs::read_to_string(dest).map_err(|e| e.to_string())
}

// --- Poly Haven ---------------------------------------------------------------

const API: &str = "https://api.polyhaven.com";

/// Poly Haven's list of one kind, as entries, by name.
pub fn parse_polyhaven_list(json: &str, kind: Kind) -> Result<Vec<Entry>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let map = value
        .as_object()
        .ok_or("the list is not an object of assets")?;
    let words = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str())
                    .map(str::to_lowercase)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out: Vec<Entry> = map
        .iter()
        .map(|(id, a)| {
            let mut tags = words(&a["categories"]);
            tags.extend(words(&a["tags"]));
            let authors = a["authors"]
                .as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            Entry {
                id: id.clone(),
                name: a["name"].as_str().unwrap_or(id).to_string(),
                kind,
                source: Source::PolyHaven,
                tags,
                authors,
                path: None,
                ..Entry::blank()
            }
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

/// What to download for one asset: each file's place under the asset's
/// directory and its URL, and what the result is once they are there.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub files: Vec<(String, String)>,
    /// The result, with paths relative to the asset's directory.
    pub ready: Ready,
}

/// Reads Poly Haven's file list for one asset at `resolution`, falling back
/// to the nearest smaller one it has.
pub fn polyhaven_plan(json: &str, kind: Kind, resolution: &str) -> Result<Plan, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let at = |key: &str| -> Option<&serde_json::Value> {
        let sizes = value.get(key)?;
        let order = RESOLUTIONS
            .iter()
            .position(|r| *r == resolution)
            .unwrap_or(0);
        RESOLUTIONS[..=order]
            .iter()
            .rev()
            .find_map(|r| sizes.get(*r))
            .or_else(|| sizes.as_object()?.values().next())
    };
    let url = |v: &serde_json::Value| v["url"].as_str().map(str::to_string);
    let name_of = |u: &str| u.rsplit('/').next().unwrap_or("file").to_string();
    match kind {
        Kind::Model => {
            let gltf = at("gltf")
                .and_then(|g| g.get("gltf"))
                .ok_or("this model has no glTF")?;
            let main = url(gltf).ok_or("the glTF has no address")?;
            let main_name = name_of(&main);
            let mut files = vec![(main_name.clone(), main)];
            if let Some(include) = gltf["include"].as_object() {
                for (relative, file) in include {
                    // Only paths that stay inside the asset's directory: a
                    // name is the file's to give, and `..` is not one.
                    if relative
                        .split(['/', '\\'])
                        .any(|p| p == ".." || p.is_empty())
                    {
                        continue;
                    }
                    if let Some(u) = url(file) {
                        files.push((relative.clone(), u));
                    }
                }
            }
            Ok(Plan {
                files,
                ready: Ready::Model(PathBuf::from(main_name)),
            })
        }
        Kind::Material => {
            let mut files = Vec::new();
            let mut map = |key: &str| -> Option<PathBuf> {
                let u = url(at(key)?.get("jpg").or_else(|| at(key)?.get("png"))?)?;
                let name = name_of(&u);
                files.push((name.clone(), u));
                Some(PathBuf::from(name))
            };
            let maps = Maps {
                color: map("Diffuse"),
                roughness: map("Rough"),
                normal: map("nor_gl"),
                metallic: map("Metal"),
            };
            if maps.color.is_none() {
                return Err("this texture has no colour map".into());
            }
            Ok(Plan {
                files,
                ready: Ready::Material(maps),
            })
        }
        Kind::Hdri => {
            let file = at("hdri")
                .and_then(|h| h.get("hdr").or_else(|| h.get("exr")))
                .ok_or("this HDRI has no image")?;
            let u = url(file).ok_or("the image has no address")?;
            let name = name_of(&u);
            Ok(Plan {
                files: vec![(name.clone(), u)],
                ready: Ready::Hdri(PathBuf::from(name)),
            })
        }
    }
}

fn under(dir: &Path, ready: Ready) -> Ready {
    let join = |p: Option<PathBuf>| p.map(|p| dir.join(p));
    match ready {
        Ready::Model(p) => Ready::Model(dir.join(p)),
        Ready::Hdri(p) => Ready::Hdri(dir.join(p)),
        Ready::Material(m) => Ready::Material(Maps {
            color: join(m.color),
            roughness: join(m.roughness),
            normal: join(m.normal),
            metallic: join(m.metallic),
        }),
    }
}

// --- local folders ------------------------------------------------------------

/// Extensions read as models, and as environments.
const SCENES: &[&str] = &[
    "gltf", "glb", "fbx", "obj", "stl", "ply", "3mf", "off", "usd", "usda", "usdc", "usdz", "dae",
    "urdf", "step", "stp", "dxf", "kreate",
];
const ENVIRONMENTS: &[&str] = &["hdr", "exr"];
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "webp"];

/// Which map an image file is, by the words texture sites put in its name.
fn map_role(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["nor_gl", "normal_gl", "normalgl", "_nrm", "normal", "_nor"])
        && !has(&["nor_dx", "normaldx"])
    {
        Some("normal")
    } else if has(&["rough"]) {
        Some("roughness")
    } else if has(&["metal"]) {
        Some("metallic")
    } else if has(&["diff", "albedo", "basecolor", "base_color", "color", "col_"]) {
        Some("color")
    } else {
        None
    }
}

/// The assets in `folders`, to a few levels down: each scene file a model,
/// each HDR or EXR an environment, and each folder holding a colour map a
/// material made of the maps beside it.
pub fn scan_folders(folders: &[PathBuf]) -> Vec<Entry> {
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, out: &mut Vec<Entry>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let mut images = Vec::new();
        let mut children: Vec<PathBuf> = Vec::new();
        for item in read.flatten() {
            let path = item.path();
            if path.is_dir() {
                if depth < 4 {
                    children.push(path);
                }
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let kind = if SCENES.contains(&ext.as_str()) {
                Some(Kind::Model)
            } else if ENVIRONMENTS.contains(&ext.as_str()) {
                Some(Kind::Hdri)
            } else {
                if IMAGES.contains(&ext.as_str()) {
                    images.push(path.clone());
                }
                None
            };
            if let Some(kind) = kind {
                let animated = kind == Kind::Model && moves(&path);
                out.push(Entry {
                    id: path.display().to_string(),
                    name: stem.replace(['_', '-'], " "),
                    kind,
                    source: Source::Local,
                    tags: vec![ext],
                    authors: String::new(),
                    animated,
                    path: Some(path),
                    ..Entry::blank()
                });
            }
        }
        if images.iter().any(|p| {
            map_role(&p.file_name().unwrap_or_default().to_string_lossy()) == Some("color")
        }) {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().replace(['_', '-'], " "))
                .unwrap_or_else(|| "Material".into());
            out.push(Entry {
                id: dir.display().to_string(),
                name,
                kind: Kind::Material,
                source: Source::Local,
                tags: Vec::new(),
                authors: String::new(),
                path: Some(dir.to_path_buf()),
                ..Entry::blank()
            });
        }
        children.sort();
        for child in children {
            walk(&child, depth + 1, out);
        }
    }
    for folder in folders {
        walk(folder, 0, &mut out);
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// A local material's maps, from the folder it is.
pub fn local_maps(dir: &Path) -> Maps {
    let mut maps = Maps::default();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    for path in files {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !IMAGES.contains(&ext.as_str()) {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let slot = match map_role(&name) {
            Some("color") => &mut maps.color,
            Some("roughness") => &mut maps.roughness,
            Some("normal") => &mut maps.normal,
            Some("metallic") => &mut maps.metallic,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(path);
        }
    }
    maps
}

/// A small picture of an environment image: its light squeezed into eight
/// bits, so a bright sky reads as a sky and not as white.
fn environment_thumbnail(path: &Path) -> Option<Picture> {
    let image = kreate_io::load_image_file(path, kreate_scene::ColorSpace::Raw).ok()?;
    let (w, h) = (image.width(), image.height());
    // The working-space pixels, as the world's light is uploaded: half floats.
    let halves = crate::environment::pixels_of(&image);
    let at = |x: u32, y: u32, c: usize| -> f32 {
        let i = (y as usize * w as usize + x as usize) * 8 + c * 2;
        halves
            .get(i..i + 2)
            .map_or(0.0, |b| half::f16::from_le_bytes([b[0], b[1]]).to_f32())
    };
    // Box-filtered down to fit 256 by 128, never up.
    let scale = (w as f32 / 256.0).max(h as f32 / 128.0).max(1.0);
    let (tw, th) = (
        ((w as f32 / scale).round() as u32).max(1),
        ((h as f32 / scale).round() as u32).max(1),
    );
    let mut out = Vec::with_capacity((tw * th * 4) as usize);
    for ty in 0..th {
        for tx in 0..tw {
            let (x0, y0) = ((tx as f32 * scale) as u32, (ty as f32 * scale) as u32);
            let (x1, y1) = (
                (((tx + 1) as f32 * scale) as u32).clamp(x0 + 1, w),
                (((ty + 1) as f32 * scale) as u32).clamp(y0 + 1, h),
            );
            let mut sum = [0.0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += at(x, y, c);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as f32;
            for s in sum {
                // Reinhard, then the sRGB curve: the picture, not the numbers.
                let v = (s / n).max(0.0);
                out.push((kreate_math::linear_to_srgb(v / (1.0 + v)) * 255.0).round() as u8);
            }
            out.push(255);
        }
    }
    Some((tw, th, out))
}

/// A small picture of an image file: what a local material's tile shows.
pub(crate) fn thumbnail_of(bytes: &[u8]) -> Option<Picture> {
    let image = image::load_from_memory(bytes)
        .ok()?
        // Twice the tile, for a screen of two pixels a point.
        .thumbnail(256, 256)
        .to_rgba8();
    Some((image.width(), image.height(), image.into_raw()))
}

// --- adding ------------------------------------------------------------------

/// A material made of texture maps: the colour as it is in the picture, a grey
/// map's brightness as roughness and as metal — the two in one picture, as
/// every format since glTF has them — and a normal map. `None` when the colour
/// map cannot be read.
///
/// A plain material and not a graph of nodes: its colour, roughness and
/// pictures are in the panel to change, and an export takes them with it.
///
/// The images and the material are added to `doc` directly — outside the
/// history, as an image picked for a material is; what the caller does with
/// the material is the undo step.
pub fn material_from_maps(
    doc: &mut kreate_scene::Document,
    name: &str,
    maps: &Maps,
) -> Option<kreate_scene::document::MaterialId> {
    use kreate_ops::ops::object::{packed_with, METALLIC_CHANNEL, ROUGHNESS_CHANNEL};
    use kreate_scene::ColorSpace;
    // Side by side: each file is read and unpacked by itself.
    let read = |path: &Option<PathBuf>, space| {
        path.as_ref()
            .and_then(|p| kreate_io::load_image_file(p, space).ok())
    };
    let numbers = |path| read(path, ColorSpace::Raw);
    let ((colour, normal), (roughness, metallic)) = rayon::join(
        || {
            rayon::join(
                || read(&maps.color, ColorSpace::Srgb),
                || numbers(&maps.normal),
            )
        },
        || rayon::join(|| numbers(&maps.roughness), || numbers(&maps.metallic)),
    );
    let mut material = kreate_scene::Material {
        name: name.to_string(),
        base_color: kreate_math::SceneRgb::new(1.0, 1.0, 1.0),
        base_color_image: Some(doc.add_image(colour?)),
        ..Default::default()
    };
    let channels = [
        (ROUGHNESS_CHANNEL, roughness.as_ref()),
        (METALLIC_CHANNEL, metallic.as_ref()),
    ];
    if channels.iter().any(|(_, picture)| picture.is_some()) {
        let packed = packed_with(None, &channels).ok().flatten();
        material.metallic_roughness_image = packed.map(|p| doc.add_image(p));
        // The picture says all of what it is of.
        if roughness.is_some() {
            material.roughness = 1.0;
        }
        if metallic.is_some() {
            material.metallic = 1.0;
        }
    }
    material.normal_image = normal.map(|n| doc.add_image(n));
    Some(doc.add_material(material))
}

// --- the library ----------------------------------------------------------------

/// A thumbnail asked for: the entry's id, its source, and its path if local.
type Wanted = (String, Source, Option<PathBuf>, Option<String>);

/// Lists, thumbnails and fetches, each on a thread of its own, reporting
/// through [`Library::poll`].
pub struct Library {
    tx: Sender<Event>,
    rx: Receiver<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Thumbnails asked for and not yet sent, for the few workers to share.
    thumbs: Arc<Mutex<Vec<Wanted>>>,
    thumb_workers: usize,
}

impl Library {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            wake: Arc::new(wake),
            thumbs: Arc::new(Mutex::new(Vec::new())),
            thumb_workers: 0,
        }
    }

    fn spawn(&self, job: impl FnOnce() -> Event + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), Arc::clone(&self.wake));
        std::thread::spawn(move || {
            let _ = tx.send(job());
            wake();
        });
    }

    /// Lists one kind from one source.
    pub fn list(&self, source: Source, kind: Kind, folders: Vec<PathBuf>, query: Query) {
        self.spawn(move || {
            let result = list_now(source, kind, &folders, &query);
            Event::Listed {
                source,
                kind,
                result,
            }
        });
    }

    /// Asks for an entry's thumbnail; it arrives as an [`Event::Thumbnail`].
    pub fn thumbnail(&mut self, entry: &Entry) {
        if let Ok(mut queue) = self.thumbs.lock() {
            queue.push((
                entry.id.clone(),
                entry.source,
                entry.path.clone(),
                entry.thumbnail_url.clone(),
            ));
        }
        // A few workers between them, newest request first: what is on the
        // screen now, not what scrolled past.
        while self.thumb_workers < 4 {
            self.thumb_workers += 1;
            let (queue, tx, wake) = (
                Arc::clone(&self.thumbs),
                self.tx.clone(),
                Arc::clone(&self.wake),
            );
            std::thread::spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop());
                let Some((id, source, path, url)) = next else {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                };
                let image = thumbnail_now(&id, source, path, url);
                let _ = tx.send(Event::Thumbnail { id, image });
                wake();
            });
        }
    }

    /// Gets an asset's files onto the disk, for adding.
    pub fn fetch(&self, entry: Entry, resolution: &'static str) {
        let (tx, wake) = (self.tx.clone(), Arc::clone(&self.wake));
        self.spawn(move || {
            let result = fetch(&entry, resolution, &|text| {
                let _ = tx.send(Event::Progress(text));
                wake();
            });
            Event::Fetched {
                entry: Box::new(entry),
                result: Box::new(result),
            }
        });
    }

    /// Makes a model, telling how it goes; it arrives as an
    /// [`Event::Fetched`] of a made model, to be added as any other is.
    pub fn generate(&self, request: crate::generate::Request) {
        let (tx, wake) = (self.tx.clone(), Arc::clone(&self.wake));
        std::thread::spawn(move || {
            let say = {
                let (tx, wake) = (tx.clone(), Arc::clone(&wake));
                move |text: String| {
                    let _ = tx.send(Event::Progress(text));
                    wake();
                }
            };
            let result = crate::generate::make(&request, &say);
            let entry = Entry {
                id: made_id(&request),
                name: made_name(&request),
                kind: Kind::Model,
                source: Source::Generated,
                authors: "TRELLIS".into(),
                path: result.as_ref().ok().cloned(),
                ..Entry::blank()
            };
            let _ = tx.send(Event::Fetched {
                entry: Box::new(entry),
                result: Box::new(result.map(Ready::Model)),
            });
            wake();
        });
    }

    pub fn poll(&self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }
}

/// What a made model is called: by the words it was made from, or its picture.
fn made_name(request: &crate::generate::Request) -> String {
    match request {
        crate::generate::Request::Text(words) => words.clone(),
        crate::generate::Request::Image(p) => p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// The id a made model arrives under, known before it is made.
pub fn made_id(request: &crate::generate::Request) -> String {
    format!("generated:{}", made_name(request))
}

/// An asset's picture, here and now: fetched once and kept, or read from
/// beside it. What the browser's workers ask, and the connector's search.
pub fn thumbnail_now(
    id: &str,
    source: Source,
    path: Option<PathBuf>,
    url: Option<String>,
) -> Option<Picture> {
    let id = id.to_string();
    match source {
        Source::PolyHaven => cache_root().and_then(|root| {
            let dest = root.join("polyhaven").join("thumbs").join(format!("{id}_256.png"));
            if !dest.exists() {
                download(
                    &format!(
                        "https://cdn.polyhaven.com/asset_img/thumbs/{id}.png?width=256&height=256"
                    ),
                    &dest,
                )
                .ok()?;
            }
            thumbnail_of(&std::fs::read(dest).ok()?)
        }),
        Source::AmbientCg => cache_root().and_then(|root| {
            let dest = root.join("ambientcg").join("thumbs").join(format!("{id}.png"));
            if !dest.exists() {
                download(
                    &format!("https://acg-media.struffelproductions.com/file/ambientCG-Web/media/thumbnail/256-PNG/{id}.png"),
                    &dest,
                )
                .ok()?;
            }
            thumbnail_of(&std::fs::read(dest).ok()?)
        }),
        // The picture a made model was made from, beside it.
        Source::Generated => path.and_then(|p| {
            thumbnail_of(&std::fs::read(p.with_extension("png")).ok()?)
        }),
        Source::Nvidia => crate::nvidia::thumbnail(&id),
        Source::PolyPizza | Source::Objaverse | Source::Sketchfab => cache_root().and_then(|root| {
            let url = url?;
            if !safe_id(&id) {
                return None;
            }
            let dest = root.join(source.tag()).join("thumbs").join(&id);
            if !dest.exists() {
                download(&url, &dest).ok()?;
            }
            thumbnail_of(&std::fs::read(dest).ok()?)
        }),
        Source::Local => path.and_then(|p| {
            let file = if p.is_dir() { local_maps(&p).color? } else { p };
            let ext = file.extension()?.to_string_lossy().to_lowercase();
            if ENVIRONMENTS.contains(&ext.as_str()) {
                return environment_thumbnail(&file);
            }
            if SCENES.contains(&ext.as_str()) {
                return model_thumbnail(&file);
            }
            if !IMAGES.contains(&ext.as_str()) {
                return None;
            }
            thumbnail_of(&std::fs::read(file).ok()?)
        }),
    }
}

/// A model file's picture: read, drawn, and kept in the cache by the file's
/// path, size and time, so it is drawn once.
fn model_thumbnail(file: &Path) -> Option<Picture> {
    let meta = std::fs::metadata(file).ok()?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        file.hash(&mut h);
        meta.len().hash(&mut h);
        meta.modified().ok().hash(&mut h);
        h.finish()
    };
    let kept = cache_root().map(|r| r.join("local-thumbs").join(format!("{key:016x}.png")));
    if let Some(bytes) = kept.as_ref().and_then(|k| std::fs::read(k).ok()) {
        if let Some(picture) = thumbnail_of(&bytes) {
            return Some(picture);
        }
    }
    let (doc, _) = kreate_io::scene_file::read_scene_file(file).ok()?;
    let default_rgb = [0.86f32, 0.90, 1.0];
    let mut colored = Vec::new();
    for (id, object) in doc.objects() {
        // A body's own mesh is not what it shows.
        let body = kreate_scene::feature::body_of(&doc, id);
        let held = || object.mesh().and_then(|m| doc.mesh(m));
        let mesh = match body.as_ref().or_else(held) {
            Some(mesh) if !mesh.is_empty() => mesh,
            _ => continue,
        };
        let base_rgb = doc
            .material_at(id, 0)
            .or_else(|| {
                object
                    .material_overrides
                    .iter()
                    .flatten()
                    .next()
                    .and_then(|mid| doc.material(*mid))
            })
            .map(|mat| {
                let s = mat.base_color.as_swatch();
                [s.r, s.g, s.b]
            })
            .unwrap_or(default_rgb);
        let world = doc.world_transform(id);
        let p: Vec<glam::DVec3> = mesh
            .positions()
            .iter()
            .map(|q| world.transform_point3(q.as_dvec3()))
            .collect();
        for f in 0..mesh.num_faces() {
            let ring = mesh.face_verts(f);
            for i in 1..ring.len().saturating_sub(1) {
                colored.push((
                    [
                        p[ring[0] as usize],
                        p[ring[i] as usize],
                        p[ring[i + 1] as usize],
                    ],
                    base_rgb,
                ));
            }
        }
    }
    let picture = draw_colored_triangles(&colored, 256)?;
    if let (Some(path), Some(png)) = (kept, picture_png(&picture)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, png);
    }
    Some(picture)
}

/// Triangles drawn as a model's tile: from the front right and a little
/// above, filling the square, lit from over the viewer's shoulder, on
/// nothing.
pub fn draw_triangles(triangles: &[[glam::DVec3; 3]], size: u32) -> Option<Picture> {
    let colored: Vec<([glam::DVec3; 3], [f32; 3])> =
        triangles.iter().map(|t| (*t, [0.86, 0.90, 1.0])).collect();
    draw_colored_triangles(&colored, size)
}

pub fn draw_colored_triangles(
    triangles: &[([glam::DVec3; 3], [f32; 3])],
    size: u32,
) -> Option<Picture> {
    use glam::DVec3;
    if triangles.is_empty() {
        return None;
    }
    // Looking from (+X, -Y, +Z) toward the middle.
    let toward = DVec3::new(-1.0, 1.0, -0.7).normalize();
    let right = toward.cross(DVec3::Z).normalize();
    let up = right.cross(toward);
    let light = (-toward + up * 0.6 - right * 0.4).normalize();
    let flat: Vec<[(f64, f64, f64); 3]> = triangles
        .iter()
        .map(|(t, _)| t.map(|p| (p.dot(right), p.dot(up), p.dot(toward))))
        .collect();
    let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    for t in &flat {
        for (u, v, _) in t {
            lo = (lo.0.min(*u), lo.1.min(*v));
            hi = (hi.0.max(*u), hi.1.max(*v));
        }
    }
    let extent = (hi.0 - lo.0).max(hi.1 - lo.1);
    if extent <= 0.0 {
        return None;
    }
    let n = size as usize;
    let margin = 0.06;
    let scale = n as f64 * (1.0 - 2.0 * margin) / extent;
    let (cu, cv) = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
    let to_px = |(u, v, d): (f64, f64, f64)| {
        (
            n as f64 / 2.0 + (u - cu) * scale,
            n as f64 / 2.0 - (v - cv) * scale,
            d,
        )
    };
    let mut depth = vec![f64::MAX; n * n];
    let mut pixels = vec![0u8; n * n * 4];
    for (t, (world, tint)) in flat.iter().zip(triangles) {
        let normal = (world[1] - world[0])
            .cross(world[2] - world[0])
            .normalize_or_zero();
        // Either side faces the light: a file's winding is not to be trusted.
        let lit = (0.28 + 0.72 * normal.dot(light).abs()).clamp(0.0, 1.0) as f32;
        let rgb_bytes = [
            (lit * tint[0].clamp(0.05, 1.0) * 255.0).round() as u8,
            (lit * tint[1].clamp(0.05, 1.0) * 255.0).round() as u8,
            (lit * tint[2].clamp(0.05, 1.0) * 255.0).round() as u8,
            255,
        ];
        let [a, b, c] = t.map(to_px);
        let area = (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1);
        if area.abs() < 1e-12 {
            continue;
        }
        let x0 = a.0.min(b.0).min(c.0).floor().max(0.0) as usize;
        let x1 = (a.0.max(b.0).max(c.0).ceil() as usize).min(n);
        let y0 = a.1.min(b.1).min(c.1).floor().max(0.0) as usize;
        let y1 = (a.1.max(b.1).max(c.1).ceil() as usize).min(n);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let w0 = ((b.0 - px) * (c.1 - py) - (c.0 - px) * (b.1 - py)) / area;
                let w1 = ((c.0 - px) * (a.1 - py) - (a.0 - px) * (c.1 - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let d = w0 * a.2 + w1 * b.2 + w2 * c.2;
                let at = y * n + x;
                if d < depth[at] {
                    depth[at] = d;
                    pixels[at * 4..at * 4 + 4].copy_from_slice(&rgb_bytes);
                }
            }
        }
    }
    Some((size, size, pixels))
}

/// A picture as a PNG.
pub fn picture_png(picture: &Picture) -> Option<Vec<u8>> {
    let (w, h, pixels) = picture;
    let image = image::RgbaImage::from_raw(*w, *h, pixels.clone())?;
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .ok()?;
    Some(bytes)
}

/// One kind from one source, here and now: what [`Library::list`] does on a
/// thread, for a caller that waits — the connector, answering a search.
pub fn list_now(
    source: Source,
    kind: Kind,
    folders: &[PathBuf],
    query: &Query,
) -> Result<Vec<Entry>, String> {
    match source {
        Source::Local => Ok(scan_folders(folders)
            .into_iter()
            .filter(|e| e.kind == kind)
            .collect()),
        Source::PolyHaven => cache_root()
            .ok_or_else(|| "no cache folder".to_string())
            .and_then(|root| {
                cached_text(
                    &format!("{API}/assets?t={}", kind.polyhaven()),
                    &root
                        .join("polyhaven")
                        .join(format!("{}.json", kind.polyhaven())),
                )
            })
            .and_then(|json| parse_polyhaven_list(&json, kind)),
        Source::AmbientCg => ambientcg_list(kind),
        Source::PolyPizza => polypizza_list(kind, query),
        Source::Generated => Ok(if kind == Kind::Model {
            generated_list()
        } else {
            Vec::new()
        }),
        Source::Nvidia => crate::nvidia::list(kind),
        Source::Objaverse => crate::objaverse::list(kind, query),
        Source::Sketchfab => crate::sketchfab::list(kind, query),
    }
}

/// The models made so far, newest first, each named by what it was made of.
fn generated_list() -> Vec<Entry> {
    crate::generate::folder()
        .map(|dir| generated_in(&dir))
        .unwrap_or_default()
}

fn generated_in(dir: &Path) -> Vec<Entry> {
    let mut found: Vec<(std::time::SystemTime, Entry)> = std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "glb"))
        .map(|path| {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            // `words-1791600000000`: the words, without the time.
            let words = stem
                .rsplit_once('-')
                .filter(|(_, t)| t.chars().all(|c| c.is_ascii_digit()))
                .map_or(stem.as_str(), |(w, _)| w)
                .replace('-', " ");
            let when = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (
                when,
                Entry {
                    id: path.display().to_string(),
                    name: words,
                    kind: Kind::Model,
                    source: Source::Generated,
                    authors: "TRELLIS".into(),
                    path: Some(path),
                    ..Entry::blank()
                },
            )
        })
        .collect();
    found.sort_by_key(|a| std::cmp::Reverse(a.0));
    found.into_iter().map(|(_, e)| e).collect()
}

impl Source {
    /// The name the connector uses.
    pub fn tag(self) -> &'static str {
        match self {
            Source::Local => "local",
            Source::PolyHaven => "polyhaven",
            Source::AmbientCg => "ambientcg",
            Source::PolyPizza => "polypizza",
            Source::Generated => "generated",
            Source::Nvidia => "nvidia",
            Source::Objaverse => "objaverse",
            Source::Sketchfab => "sketchfab",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.tag() == tag)
    }
}

impl Kind {
    /// The name the connector uses.
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Model => "model",
            Kind::Material => "material",
            Kind::Hdri => "hdri",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tag() == tag)
    }
}

fn fetch(entry: &Entry, resolution: &str, say: &dyn Fn(String)) -> Result<Ready, String> {
    match entry.source {
        Source::Local => {
            let path = entry.path.clone().ok_or("the asset has no path")?;
            Ok(match entry.kind {
                Kind::Model => Ready::Model(path),
                Kind::Hdri => Ready::Hdri(path),
                Kind::Material => Ready::Material(local_maps(&path)),
            })
        }
        Source::PolyHaven => {
            // A slug from the list, and still checked: it becomes a folder.
            if entry.id.is_empty()
                || !entry
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(format!("`{}` is not an asset name", entry.id));
            }
            let root = cache_root().ok_or("no cache folder")?;
            let dir = root
                .join("polyhaven")
                .join(entry.kind.polyhaven())
                .join(&entry.id)
                .join(resolution);
            let json = cached_text(
                &format!("{API}/files/{}", entry.id),
                &root
                    .join("polyhaven")
                    .join("files")
                    .join(format!("{}.json", entry.id)),
            )?;
            let plan = polyhaven_plan(&json, entry.kind, resolution)?;
            for (relative, url) in &plan.files {
                let dest = dir.join(relative);
                if !dest.exists() {
                    download(url, &dest)?;
                }
            }
            Ok(under(&dir, plan.ready))
        }
        Source::AmbientCg => ambientcg_fetch(entry, resolution),
        Source::PolyPizza => polypizza_fetch(entry),
        Source::Generated => entry
            .path
            .clone()
            .map(Ready::Model)
            .ok_or_else(|| "the model has no file".to_string()),
        Source::Nvidia => crate::nvidia::fetch(entry, resolution, say).map(Ready::Model),
        Source::Objaverse => crate::objaverse::fetch(entry).map(Ready::Model),
        Source::Sketchfab => crate::sketchfab::fetch(entry).map(Ready::Model),
    }
}

// --- Poly Pizza -------------------------------------------------------------

const PIZZA_API: &str = "https://api.poly.pizza/v1";

/// Whether `id` is safe to name a file by: an id from a list, still
/// checked, because it becomes a path.
pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Where the user's Poly Pizza key is kept: in Kreate's settings folder,
/// readable by the user alone. Never in a document, never in the
/// repository: it is theirs, from poly.pizza/settings/api.
pub fn polypizza_key_path() -> Option<PathBuf> {
    crate::prefs::config_dir().map(|d| d.join("polypizza-key"))
}

/// The user's Poly Pizza key, when they have given one.
pub fn polypizza_key() -> Option<String> {
    let key = std::fs::read_to_string(polypizza_key_path()?).ok()?;
    let key = key.trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// Keeps `key` for next time, or forgets it when empty.
pub fn save_polypizza_key(key: &str) -> Result<(), String> {
    let path = polypizza_key_path().ok_or("no settings folder")?;
    let key = key.trim();
    if key.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    // Something that could only be a header's worth of letters: a key with
    // a line break in it would add a header of its own.
    if !key.chars().all(|c| c.is_ascii_graphic()) || key.len() > 200 {
        return Err("that does not look like a Poly Pizza key".into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, key).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// The reason a source refused, worded for the panel.
pub const KEY_REFUSED: &str = "Poly Pizza did not accept the key";
/// The reason a source was not asked: there is no key to ask with. The
/// panel shows the box for one instead of this.
pub const KEY_MISSING: &str = "Poly Pizza needs a key";

/// `url` from Poly Pizza's API, with the key.
fn pizza_get(url: &str, key: &str) -> Result<String, String> {
    let (code, body) = crate::http::get_status_and_text(
        url,
        &[("X-Auth-Token", key)],
        std::time::Duration::from_secs(60),
        16 * 1024 * 1024,
    )?;
    match code {
        200 => Ok(body),
        401 | 403 => Err(KEY_REFUSED.into()),
        429 => Err("Poly Pizza asks to wait a moment; try again shortly".into()),
        other => Err(format!("Poly Pizza answered {other}")),
    }
}

/// Poly Pizza's answer — a search, or what is popular — as entries.
pub fn parse_polypizza(json: &str) -> Result<Vec<Entry>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let results = value["results"]
        .as_array()
        .ok_or("Poly Pizza's answer has no results")?;
    let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
    Ok(results
        .iter()
        .filter_map(|m| {
            let id = text(&m["ID"])?;
            if !safe_id(&id) {
                return None;
            }
            let mut tags: Vec<String> = m["Tags"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(|s| s.as_str())
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(category) = m["Category"].as_str() {
                tags.push(category.to_lowercase());
            }
            Some(Entry {
                name: text(&m["Title"]).unwrap_or_else(|| id.clone()),
                kind: Kind::Model,
                source: Source::PolyPizza,
                tags,
                authors: text(&m["Creator"]["Username"]).unwrap_or_default(),
                thumbnail_url: text(&m["Thumbnail"]).filter(|u| u.starts_with("https://")),
                download_url: text(&m["Download"]).filter(|u| u.starts_with("https://")),
                licence: text(&m["Licence"]),
                animated: m["Animated"].as_bool().unwrap_or(false),
                id,
                ..Entry::blank()
            })
        })
        .collect())
}

/// One asset by its id, here and now: from the list a source keeps, or —
/// for a source that searches itself — asked for by name.
pub fn find_now(
    source: Source,
    kind: Kind,
    folders: &[PathBuf],
    id: &str,
) -> Result<Entry, String> {
    if source == Source::Objaverse {
        return crate::objaverse::find(id);
    }
    if source == Source::Sketchfab {
        return crate::sketchfab::find(id);
    }
    if source == Source::PolyPizza {
        if !safe_id(id) {
            return Err(format!("`{id}` is not an asset name"));
        }
        let key = polypizza_key().ok_or(KEY_MISSING)?;
        let json = pizza_get(&format!("{PIZZA_API}/model/{id}"), &key)?;
        // One model, in the shape a search's results hold.
        let one: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let wrapped = serde_json::json!({ "results": [one] }).to_string();
        return parse_polypizza(&wrapped)?
            .into_iter()
            .next()
            .ok_or_else(|| format!("no model called `{id}` in polypizza"));
    }
    list_now(source, kind, folders, &Query::default())?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("no {} called `{id}` in {}", kind.tag(), source.tag()))
}

/// What Poly Pizza has for `query`: models only, it has nothing else.
fn polypizza_list(kind: Kind, query: &Query) -> Result<Vec<Entry>, String> {
    if kind != Kind::Model {
        return Ok(Vec::new());
    }
    let key = polypizza_key().ok_or(KEY_MISSING)?;
    let mut params = vec!["limit=50".to_string()];
    if query.animated {
        params.push("animated=true".into());
    }
    let words = query.text.trim();
    let url = if words.is_empty() {
        format!("{PIZZA_API}/popular?{}", params.join("&"))
    } else {
        format!(
            "{PIZZA_API}/search/{}?{}",
            percent_encode(words),
            params.join("&")
        )
    };
    let mut entries = parse_polypizza(&pizza_get(&url, &key)?)?;
    // Asked for, and checked: a search that ignored the filter still shows
    // only what moves.
    if query.animated {
        entries.retain(|e| e.animated);
    }
    Ok(entries)
}

/// A search's words, safe in a URL's path.
pub(crate) fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A Poly Pizza model on the disk, kept for next time.
fn polypizza_fetch(entry: &Entry) -> Result<Ready, String> {
    if !safe_id(&entry.id) {
        return Err(format!("`{}` is not an asset name", entry.id));
    }
    let url = entry
        .download_url
        .as_deref()
        .ok_or("Poly Pizza gave no file for this model")?;
    let dest = cache_root()
        .ok_or("no cache folder")?
        .join("polypizza")
        .join("models")
        .join(format!("{}.glb", entry.id));
    if !dest.exists() {
        download(url, &dest)?;
    }
    Ok(Ready::Model(dest))
}

/// Whether a model file moves: a glTF with animations, an FBX with curves.
/// Read from the head of the file, so a folder of large models is still
/// listed in a moment.
pub fn moves(path: &Path) -> bool {
    use std::io::Read;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::new();
    match ext.as_str() {
        // The JSON is all a glTF says about itself; a binary one carries it
        // first, after a twenty-byte header.
        "gltf" => {
            let _ = file.take(8 << 20).read_to_end(&mut head);
        }
        "glb" => {
            let mut file = file;
            let mut header = [0u8; 20];
            if file.read_exact(&mut header).is_err() || &header[..4] != b"glTF" {
                return false;
            }
            let length = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
            let _ = file
                .take(u64::from(length.min(8 << 20)))
                .read_to_end(&mut head);
        }
        "fbx" => {
            let _ = file.take(64 << 20).read_to_end(&mut head);
            return contains(&head, b"AnimationCurveNode");
        }
        _ => return false,
    }
    contains(&head, b"\"animations\"")
        && !contains(&head, b"\"animations\":[]")
        && !contains(&head, b"\"animations\" : []")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

// --- ambientCG --------------------------------------------------------------

const ACG_API: &str = "https://ambientcg.com/api/v2/full_json";

/// ambientCG's name for a kind; it has no models.
fn ambientcg_type(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Material => Some("Material"),
        Kind::Hdri => Some("HDRI"),
        Kind::Model => None,
    }
}

/// One page of ambientCG's list as entries, and whether another follows.
pub fn parse_ambientcg_page(json: &str, kind: Kind) -> Result<(Vec<Entry>, bool), String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let assets = value["foundAssets"]
        .as_array()
        .ok_or("the list has no assets")?;
    let entries = assets
        .iter()
        .filter_map(|a| {
            let id = a["assetId"].as_str()?.to_string();
            let mut tags: Vec<String> = a["tags"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(|s| s.as_str())
                        .map(str::to_lowercase)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(category) = a["category"].as_str() {
                tags.push(category.to_lowercase());
            }
            Some(Entry {
                name: a["displayName"].as_str().unwrap_or(&id).to_string(),
                id,
                kind,
                source: Source::AmbientCg,
                tags,
                authors: "ambientCG".into(),
                path: None,
                ..Entry::blank()
            })
        })
        .collect::<Vec<_>>();
    let more = !value["nextPageHttp"].is_null() && !entries.is_empty();
    Ok((entries, more))
}

/// Every ambientCG asset of a kind, each page cached for a day.
///
/// The first page says how many there are; the rest are asked for at once
/// rather than one after another — ambientCG takes seconds a page, and nine
/// in a row was half a minute before the first picture.
fn ambientcg_list(kind: Kind) -> Result<Vec<Entry>, String> {
    let Some(ty) = ambientcg_type(kind) else {
        return Ok(Vec::new());
    };
    let root = cache_root().ok_or("no cache folder")?;
    let page = move |offset: usize| -> Result<String, String> {
        cached_text(
            &format!("{ACG_API}?type={ty}&limit=250&offset={offset}&sort=popular&include=tagData"),
            &root.join("ambientcg").join(format!("{ty}_{offset}.json")),
        )
    };
    let first = page(0)?;
    let total = serde_json::from_str::<serde_json::Value>(&first)
        .ok()
        .and_then(|v| v["numberOfResults"].as_u64())
        .unwrap_or(0) as usize;
    let (mut out, _) = parse_ambientcg_page(&first, kind)?;
    // Bounded: a count from the network sizes no more than forty pages.
    let offsets: Vec<usize> = (1..total.div_ceil(250).min(40)).map(|n| n * 250).collect();
    let pages: Vec<std::thread::JoinHandle<Result<String, String>>> = offsets
        .into_iter()
        .map(|offset| {
            let page = page.clone();
            std::thread::spawn(move || page(offset))
        })
        .collect();
    for handle in pages {
        let json = handle
            .join()
            .map_err(|_| "a page of the list could not be read".to_string())??;
        out.extend(parse_ambientcg_page(&json, kind)?.0);
    }
    Ok(out)
}

/// Downloads an ambientCG asset's zip and takes out what Kreate reads: a
/// material's maps, or an HDRI's EXR.
fn ambientcg_fetch(entry: &Entry, resolution: &str) -> Result<Ready, String> {
    if entry.id.is_empty()
        || !entry
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!("`{}` is not an asset name", entry.id));
    }
    let size = resolution.to_ascii_uppercase();
    let file = match entry.kind {
        Kind::Material => format!("{}_{size}-JPG", entry.id),
        Kind::Hdri => format!("{}_{size}", entry.id),
        Kind::Model => return Err("ambientCG has no models".into()),
    };
    let root = cache_root().ok_or("no cache folder")?;
    let dir = root.join("ambientcg").join(&file);
    let zip = dir.join(format!("{file}.zip"));
    if !zip.exists() {
        download(&format!("https://ambientcg.com/get?file={file}.zip"), &zip)?;
    }
    let wanted = |name: &str| {
        let lower = name.to_ascii_lowercase();
        match entry.kind {
            Kind::Hdri => lower.ends_with(".exr") || lower.ends_with(".hdr"),
            _ => lower.ends_with(".jpg") || lower.ends_with(".png"),
        }
    };
    let extracted = unzip_flat(&zip, &dir, wanted)?;
    match entry.kind {
        Kind::Hdri => extracted
            .into_iter()
            .next()
            .map(Ready::Hdri)
            .ok_or_else(|| "the download has no HDR image".into()),
        _ => {
            let maps = local_maps(&dir);
            if maps.color.is_none() {
                return Err("the download has no colour map".into());
            }
            Ok(Ready::Material(maps))
        }
    }
}

/// Takes the files `wanted` from a zip into `dir`, by their names alone — a
/// path inside a downloaded zip is not one to write to — and returns where
/// they went. Already-extracted files are left as they are.
fn unzip_flat(
    zip: &Path,
    dir: &Path,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>, String> {
    use std::io::Read;
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut item = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = item
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        else {
            continue;
        };
        if !wanted(&name) {
            continue;
        }
        let dest = dir.join(&name);
        if !dest.exists() {
            // Capped as a download is: a zip says how big its parts are, and
            // a part that claims a little and unpacks to a lot is not read on.
            let mut bytes = Vec::new();
            item.by_ref()
                .take(1 << 30)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            std::fs::write(&dest, bytes).map_err(|e| e.to_string())?;
        }
        out.push(dest);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{
        "wooden_floor": {"name": "Wooden Floor", "categories": ["floor", "wood"], "tags": ["Planks"], "authors": {"Rob": "All"}},
        "aerial_rocks": {"name": "Aerial Rocks", "categories": ["rock"], "tags": [], "authors": {"Ana": "All", "Bo": "Photos"}}
    }"#;

    #[test]
    fn an_ambientcg_page_reads_and_says_whether_another_follows() {
        let page = r#"{"foundAssets": [
            {"assetId": "Wood049", "displayName": "Wood 049", "tags": ["Planks", "floor"], "category": "Wood"},
            {"assetId": "Rock030", "displayName": "Rock 030", "tags": [], "category": "Rock"}
        ], "nextPageHttp": "https://ambientcg.com/api/v2/full_json?offset=250"}"#;
        let (entries, more) = parse_ambientcg_page(page, Kind::Material).expect("parses");
        assert!(more);
        assert_eq!(entries[0].id, "Wood049");
        assert!(entries[0].matches("wood planks"));
        assert_eq!(entries[1].source, Source::AmbientCg);
        let last = r#"{"foundAssets": [], "nextPageHttp": null}"#;
        assert!(!parse_ambientcg_page(last, Kind::Hdri).expect("parses").1);
    }

    #[test]
    fn a_zip_gives_up_its_files_by_name_and_no_further() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("kreate-unzip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let zip_path = dir.join("pack.zip");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).expect("made"));
            let options = zip::write::SimpleFileOptions::default();
            for name in [
                "Wood_Color.jpg",
                "deep/Wood_NormalGL.jpg",
                "../escape.jpg",
                "Wood.blend",
            ] {
                zip.start_file(name, options).expect("a part");
                zip.write_all(b"x").expect("written");
            }
            zip.finish().expect("finished");
        }
        let out = dir.join("out");
        std::fs::create_dir_all(&out).expect("made");
        let got = unzip_flat(&zip_path, &out, |n| n.ends_with(".jpg")).expect("unzipped");
        let names: Vec<String> = got
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Wood_Color.jpg", "Wood_NormalGL.jpg"]);
        assert!(!dir.join("escape.jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_reads_by_name_and_searches_its_tags() {
        let entries = parse_polyhaven_list(LIST, Kind::Material).expect("parses");
        assert_eq!(entries[0].name, "Aerial Rocks");
        assert_eq!(entries[0].authors, "Ana, Bo");
        assert!(entries[1].matches("planks"));
        assert!(entries[1].matches("wood FLOOR"));
        assert!(!entries[1].matches("rock"));
    }

    #[test]
    fn a_models_plan_keeps_its_textures_beside_it_and_inside_its_folder() {
        let files = r#"{"gltf": {"1k": {"gltf": {"url": "https://dl/x/Chair.gltf", "include": {
            "Chair.bin": {"url": "https://dl/x/Chair.bin"},
            "textures/chair_diff_1k.jpg": {"url": "https://dl/x/chair_diff_1k.jpg"},
            "../../escape.txt": {"url": "https://dl/x/escape.txt"}
        }}}}}"#;
        let plan = polyhaven_plan(files, Kind::Model, "2k").expect("plans");
        assert_eq!(plan.ready, Ready::Model(PathBuf::from("Chair.gltf")));
        let names: Vec<&str> = plan.files.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"textures/chair_diff_1k.jpg"));
        assert!(!names.iter().any(|n| n.contains("..")), "{names:?}");
    }

    #[test]
    fn a_textures_plan_takes_its_maps_at_the_size_asked_or_smaller() {
        let files = r#"{
            "Diffuse": {"1k": {"jpg": {"url": "https://dl/a_diff_1k.jpg"}}, "2k": {"jpg": {"url": "https://dl/a_diff_2k.jpg"}}},
            "Rough": {"1k": {"jpg": {"url": "https://dl/a_rough_1k.jpg"}}},
            "nor_gl": {"2k": {"jpg": {"url": "https://dl/a_nor_gl_2k.jpg"}}}
        }"#;
        let plan = polyhaven_plan(files, Kind::Material, "2k").expect("plans");
        let Ready::Material(maps) = plan.ready else {
            panic!("a material")
        };
        assert_eq!(maps.color, Some(PathBuf::from("a_diff_2k.jpg")));
        assert_eq!(maps.roughness, Some(PathBuf::from("a_rough_1k.jpg")));
        assert_eq!(maps.normal, Some(PathBuf::from("a_nor_gl_2k.jpg")));
        assert_eq!(maps.metallic, None);
        assert!(polyhaven_plan("{}", Kind::Material, "1k").is_err());
    }

    #[test]
    fn an_hdris_plan_prefers_the_hdr() {
        let files = r#"{"hdri": {"1k": {"exr": {"url": "https://dl/s.exr"}, "hdr": {"url": "https://dl/s.hdr"}}}}"#;
        let plan = polyhaven_plan(files, Kind::Hdri, "1k").expect("plans");
        assert_eq!(plan.ready, Ready::Hdri(PathBuf::from("s.hdr")));
    }

    #[test]
    fn maps_make_a_material_that_reads_each_and_goes_out_with_them() {
        let dir = std::env::temp_dir().join(format!("kreate-maps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let write = |name: &str, colour: [u8; 3]| {
            let path = dir.join(name);
            let [r, g, b] = colour;
            image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]))
                .save(&path)
                .expect("written");
            path
        };
        let maps = Maps {
            color: Some(write("wood_diff.png", [200, 100, 50])),
            roughness: Some(write("wood_rough.png", [90, 90, 90])),
            normal: Some(write("wood_nor_gl.png", [128, 128, 255])),
            metallic: None,
        };
        let mut doc = kreate_scene::Document::new();
        let id = material_from_maps(&mut doc, "Wood", &maps).expect("made");
        let material = doc.material(id).expect("it is there").clone();
        assert!(material.graph.is_none(), "its numbers are in the panel");
        assert_eq!(material.metallic, 0.0, "no metal map");
        assert_eq!(material.roughness, 1.0, "the picture says it");
        let packed = material.metallic_roughness_image.expect("a picture");
        let packed = doc.image(packed).expect("it is there");
        assert_eq!(packed.color_space, kreate_scene::ColorSpace::Raw);
        let texel = kreate_io::image_import::rgba8_at(packed, packed.color_space, 1, 1);
        assert_eq!(texel, [255, 90, 255, 255], "roughness in green");

        let graph = material.shading_graph();
        let compiled = kreate_shader::compile_with(&graph, |id| {
            doc.image(id)
                .map(|i| i.color_space)
                .unwrap_or(kreate_scene::ColorSpace::Srgb)
        })
        .expect("compiles");
        // The colour is a colour and the rest are numbers.
        let mut spaces = compiled.image_spaces.clone();
        spaces.sort_by_key(|s| *s != kreate_scene::ColorSpace::Srgb);
        use kreate_scene::ColorSpace::{Raw, Srgb};
        assert_eq!(spaces, vec![Srgb, Raw, Raw]);

        // And a file of another format has the three.
        let (scene, notes) = kreate_io::build::scene_from_document(&doc);
        assert!(notes.is_empty(), "{notes:?}");
        let out = scene.materials.iter().find(|m| m.name == "Wood");
        let out = out.expect("it goes out");
        assert!(out.base_color_texture.is_some());
        assert!(out.metallic_roughness_texture.is_some());
        assert!(out.normal_texture.is_some());
        assert_eq!(scene.images.len(), 3);

        assert!(material_from_maps(&mut doc, "None", &Maps::default()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_environment_file_has_a_picture_whose_bright_sky_is_not_white() {
        let dir = std::env::temp_dir().join(format!("kreate-envthumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        // A sky four times brighter than white on top, a dim ground below.
        let (w, h) = (64u32, 32u32);
        let value = |top: f32, bottom: f32| -> Vec<f32> {
            (0..w * h)
                .map(|i| if i / w < h / 2 { top } else { bottom })
                .collect()
        };
        let (r, g, b) = (value(4.0, 0.05), value(4.0, 0.05), value(6.0, 0.05));
        let channels =
            [("R", &r), ("G", &g), ("B", &b)].map(|(name, values)| kreate_io::exr::Channel {
                name,
                values,
                full_float: false,
            });
        let bytes = kreate_io::exr::write(w, h, &channels, &[]);
        let path = dir.join("sky.exr");
        std::fs::write(&path, bytes).expect("written");
        let (tw, th, pixels) = environment_thumbnail(&path).expect("a picture");

        assert!(tw > 0 && th > 0);
        let top = &pixels[..4];
        let bottom = &pixels[pixels.len() - 4..];
        assert!(
            top[2] < 255 && top[2] > 200,
            "the sky is bright, not clipped: {top:?}"
        );
        assert!(bottom[0] < 80, "the ground is dark: {bottom:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_is_read_for_models_environments_and_materials() {
        let root = std::env::temp_dir().join(format!("kreate-assets-{}", std::process::id()));
        let wood = root.join("textures").join("oak_planks");
        std::fs::create_dir_all(&wood).expect("made");
        for (path, bytes) in [
            (root.join("chair.glb"), &b"glb"[..]),
            (root.join("sky_1k.hdr"), b"hdr"),
            (wood.join("oak_planks_diff_1k.jpg"), b"jpg"),
            (wood.join("oak_planks_rough_1k.jpg"), b"jpg"),
            (wood.join("oak_planks_nor_gl_1k.jpg"), b"jpg"),
            (wood.join("oak_planks_nor_dx_1k.jpg"), b"jpg"),
            (root.join("notes.txt"), b"txt"),
        ] {
            std::fs::write(path, bytes).expect("written");
        }
        let entries = scan_folders(std::slice::from_ref(&root));
        let kinds: Vec<(Kind, &str)> = entries.iter().map(|e| (e.kind, e.name.as_str())).collect();
        assert!(kinds.contains(&(Kind::Model, "chair")), "{kinds:?}");
        assert!(kinds.contains(&(Kind::Hdri, "sky 1k")));
        assert!(kinds.contains(&(Kind::Material, "oak planks")));
        assert_eq!(entries.len(), 3);
        let maps = local_maps(&wood);
        assert!(maps
            .color
            .is_some_and(|p| p.ends_with("oak_planks_diff_1k.jpg")));
        assert!(maps
            .normal
            .is_some_and(|p| p.ends_with("oak_planks_nor_gl_1k.jpg")));
        assert!(maps.roughness.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_poly_pizza_answer_reads_with_its_licence_and_whether_it_moves() {
        let json = r#"{"total": 2, "results": [
            {"ID": "8h3Kq2", "Title": "Fox", "Creator": {"Username": "Quaternius"},
             "Thumbnail": "https://static.poly.pizza/8h3Kq2.webp",
             "Download": "https://static.poly.pizza/8h3Kq2.glb",
             "Licence": "CC0 1.0", "Animated": true, "Tags": ["Animal"], "Category": "Animals"},
            {"ID": "z9", "Title": "Chair", "Creator": {"Username": "someone"},
             "Thumbnail": "http://insecure/z9.jpg", "Download": "https://static.poly.pizza/z9.glb",
             "Licence": "CC-BY 3.0", "Animated": false},
            {"ID": "../../etc", "Title": "Escape"}
        ]}"#;
        let entries = parse_polypizza(json).expect("parses");
        assert_eq!(entries.len(), 2, "an id that is a path is dropped");
        let fox = &entries[0];
        assert_eq!((fox.id.as_str(), fox.name.as_str()), ("8h3Kq2", "Fox"));
        assert!(fox.animated && fox.kind == Kind::Model && fox.source == Source::PolyPizza);
        assert!(
            fox.tags.contains(&"animal".to_string()) && fox.tags.contains(&"animals".to_string())
        );
        assert_eq!(fox.credit(), None, "CC0 asks nothing");
        let chair = &entries[1];
        assert_eq!(chair.thumbnail_url, None, "only https is fetched");
        let credit = chair.credit().expect("CC-BY asks for a credit");
        assert!(
            credit.contains("\"Chair\" by someone") && credit.contains("CC-BY 3.0"),
            "{credit}"
        );
        assert!(credit.contains("poly.pizza/m/z9"), "{credit}");
    }

    #[test]
    fn a_search_is_safe_in_a_url_and_ids_safe_as_names() {
        assert_eq!(percent_encode("low poly/dog"), "low%20poly%2Fdog");
        assert_eq!(percent_encode("나무"), "%EB%82%98%EB%AC%B4");
        assert!(safe_id("8h3Kq2") && safe_id("a_b-c"));
        assert!(!safe_id("") && !safe_id("../x") && !safe_id("a b"));
    }

    #[test]
    fn a_model_file_says_whether_it_moves() {
        let dir = std::env::temp_dir().join(format!("kreate-moves-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let still = dir.join("still.gltf");
        std::fs::write(&still, r#"{"asset":{"version":"2.0"},"nodes":[{}]}"#).expect("written");
        let empty = dir.join("empty.gltf");
        std::fs::write(&empty, r#"{"asset":{"version":"2.0"},"animations":[]}"#).expect("written");
        let walking = dir.join("walk.gltf");
        std::fs::write(
            &walking,
            r#"{"asset":{"version":"2.0"},"animations":[{"name":"Walk","channels":[],"samplers":[]}]}"#,
        )
        .expect("written");
        // A binary one: its JSON first, after the header.
        let json = br#"{"asset":{"version":"2.0"},"animations":[{"name":"Run"}]}  "#;
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((20 + json.len()) as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(json);
        let running = dir.join("run.glb");
        std::fs::write(&running, glb).expect("written");
        assert!(!moves(&still) && !moves(&empty));
        assert!(moves(&walking) && moves(&running));
        assert!(!moves(&dir.join("missing.glb")));
        // And the folder's list marks it.
        let listed = scan_folders(std::slice::from_ref(&dir));
        let walk = listed.iter().find(|e| e.name == "walk").expect("listed");
        assert!(walk.animated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn made_models_are_listed_by_their_words_newest_first() {
        let dir = std::env::temp_dir().join(format!("kreate-made-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        std::fs::write(dir.join("a-red-hydrant-1791600000000.glb"), b"glTF").expect("written");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("stool-1791600000001.glb"), b"glTF").expect("written");
        std::fs::write(dir.join("stool-1791600000001.png"), b"png").expect("written");
        let listed = generated_in(&dir);
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["stool", "a red hydrant"]);
        assert!(listed
            .iter()
            .all(|e| e.source == Source::Generated && e.kind == Kind::Model));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_model_file_gets_a_drawn_picture() {
        let dir = std::env::temp_dir().join(format!("kreate-model-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let path = dir.join("block.obj");
        std::fs::write(
            &path,
            kreate_io::write_obj(
                &[("Block".to_string(), &kreate_mesh::primitives::cube(1.0))],
                Default::default(),
            ),
        )
        .expect("written");
        let (w, h, pixels) =
            thumbnail_now("block", Source::Local, Some(path), None).expect("drawn");
        assert_eq!((w, h), (256, 256));
        let covered = pixels.chunks(4).filter(|p| p[3] == 255).count();
        assert!(
            covered > 256 * 256 / 5,
            "the block fills the tile: {covered}"
        );
        // Three faces seen, three shades.
        let mut shades: Vec<u8> = pixels
            .chunks(4)
            .filter(|p| p[3] == 255)
            .map(|p| p[2])
            .collect();
        shades.sort();
        shades.dedup();
        assert!(shades.len() >= 3, "{shades:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
