//! A scene file, whatever its format, read into a document of its own.
//!
//! What Open, Import, a drop and the asset browser all read through, and what
//! `object.import` adds: one place that knows which extension is which reader,
//! so no caller has its own list to fall behind.
//!
//! # Prepared off the main thread
//!
//! Reading a large model takes long enough to stop the interface. The
//! application reads it on a thread of its own and leaves the result here,
//! with [`prepare`]; the operator that adds it finds it with [`take`] and does
//! only the adding. A file not prepared — a script replaying the step — is
//! read where it is asked for.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use kreate_scene::Document;

use crate::build::BuildNote;

/// The extensions read as scenes, beside Kreate's own `.kreate`.
pub const SCENE_FORMATS: &[&str] = &[
    "gltf", "glb", "fbx", "obj", "stl", "ply", "3mf", "off", "usd", "usda", "usdc", "usdz", "dae",
    "urdf", "step", "stp", "dxf",
];

/// Whether `path` names a file this module reads.
pub fn is_scene_file(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| e == "kreate" || SCENE_FORMATS.contains(&e.as_str()))
}

/// Reads a scene file into a fresh document, through the IR — or, for a
/// `.kreate`, the document it holds, its links refreshed.
///
/// Every format lands here, which is the point: what a file said and what the
/// document holds is one conversion in one place, and §5.7's fidelity contract
/// is written against it.
pub fn read_scene_file(path: &Path) -> Result<(Document, Vec<BuildNote>), String> {
    read_scene_file_with(path, &ReadProgress::default())
}

/// What a read is doing, for a progress bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStage {
    /// The file's bytes coming off the disk.
    Reading,
    /// The file's records being read: a CAD file's entities.
    Parsing,
    /// Exact surfaces being cut into triangles, face by face.
    Shaping,
    /// What was read becoming objects.
    Building,
}

/// How far a read has got, shared between the thread reading and the window
/// showing it — and the window's way to ask it to stop.
///
/// A large CAD file takes minutes, and a read that says nothing for minutes
/// is indistinguishable from one that has stopped.
#[derive(Debug, Default)]
pub struct ReadProgress {
    stage: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
}

impl ReadProgress {
    /// Starts a stage, `total` steps long (zero for one that cannot say).
    pub fn start(&self, stage: ReadStage, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.stage.store(stage as u8, Ordering::Relaxed);
    }
    pub fn advance(&self, done: u64) {
        self.done.store(done, Ordering::Relaxed);
    }
    /// The stage, and how far through it: `None` when it cannot say.
    pub fn get(&self) -> (ReadStage, Option<f32>) {
        let stage = match self.stage.load(Ordering::Relaxed) {
            0 => ReadStage::Reading,
            1 => ReadStage::Parsing,
            2 => ReadStage::Shaping,
            _ => ReadStage::Building,
        };
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed);
        let fraction = (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0) as f32);
        (stage, fraction)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// What a cancelled read answers.
pub const CANCELLED: &str = "cancelled";

/// [`read_scene_file`], saying how far it has got in `progress` and stopping
/// when it is asked to.
pub fn read_scene_file_with(
    path: &Path,
    progress: &ReadProgress,
) -> Result<(Document, Vec<BuildNote>), String> {
    progress.start(ReadStage::Reading, 0);
    if progress.cancelled() {
        return Err(CANCELLED.to_string());
    }
    let lower = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower == "kreate" {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot open: {e}"))?;
        if progress.cancelled() {
            return Err(CANCELLED.to_string());
        }
        progress.start(ReadStage::Building, 0);
        let mut document = crate::container::read_slice(&bytes)
            .map_err(|e| e.to_string())?
            .document;
        if progress.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let directory = path.parent().unwrap_or(Path::new("."));
        let _ = crate::library::refresh_links(&mut document, directory);
        return Ok((document, Vec::new()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
    if progress.cancelled() {
        return Err(CANCELLED.to_string());
    }
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Import".to_string());
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut unreadable = false;
    let garbled = || BuildNote::Read(in_a_code_page());
    // A 2D drawing comes in as a drawing, not through the mesh IR: its
    // circles stay circles a dimension can take hold of. In whatever code
    // page, as a drafting program's text is often in its own.
    if lower == "dxf" {
        let text = text_of(&bytes, &mut unreadable);
        let doc = crate::dxf_read::parse_dxf_with(&text, &name, progress)?;
        return Ok((doc, unreadable.then(garbled).into_iter().collect()));
    }
    progress.start(ReadStage::Parsing, 0);
    let named = Named::by(dir);
    let scene = match lower.as_str() {
        // A texture an FBX names but does not carry is looked for beside it.
        "fbx" => crate::parse_fbx(&bytes, &|name: &str| {
            if progress.cancelled() {
                return None;
            }
            named.read(name)
        })
        .map_err(|e| e.to_string())?,
        "3mf" => crate::parse_3mf(&bytes).map_err(|e| e.to_string())?,
        "ply" => crate::ply::parse_ply_with(&bytes, &name, progress).map_err(|e| e.to_string())?,
        "off" => {
            crate::parse_off(&text_of(&bytes, &mut unreadable), &name).map_err(|e| e.to_string())?
        }
        // glTF declares its own units and orientation, so there is nothing
        // for an option to override: second-guessing the one format that
        // bothers to say would be the wrong kind of helpful.
        "gltf" | "glb" => crate::gltf_import::parse_gltf_file(path, &Default::default())
            .map_err(|e| e.to_string())?,
        "stl" => crate::stl::parse_stl_with(&bytes, &Default::default(), progress)
            .map_err(|e| e.to_string())?,
        "obj" => obj_beside(
            dir,
            &text_of(&bytes, &mut unreadable),
            Default::default(),
            progress,
        )?,
        "dae" => crate::dae::parse_dae_file(path).map_err(|e| e.to_string())?,
        // A CAD program's names are often in its own code page.
        "step" | "stp" => {
            crate::step_read::parse_step_with(&text_of(&bytes, &mut unreadable), &name, progress)
                .map_err(|e| match e {
                    crate::step_read::StepError::Cancelled => CANCELLED.to_string(),
                    e => e.to_string(),
                })?
        }
        // USD finds what a stage references from the stage's own folder, so
        // it reads by path.
        "usd" | "usda" | "usdc" | "usdz" => {
            crate::usd_read::parse_usd_file(path).map_err(|e| e.to_string())?
        }
        "urdf" => crate::urdf::parse_urdf(&text_of(&bytes, &mut unreadable), dir, &read_part)
            .map_err(|e| e.to_string())?,
        other => return Err(format!("`.{other}` is not a scene file Kreate reads")),
    };
    if progress.cancelled() {
        return Err(CANCELLED.to_string());
    }
    progress.start(ReadStage::Building, 0);
    let mut doc = Document::new();
    let (made, mut notes) = crate::build::build_into(&scene, &mut doc);
    notes.extend(unreadable.then(garbled));
    notes.extend(scene.source.notes.into_iter().map(BuildNote::Read));
    notes.extend(named.outside_note().map(BuildNote::Read));
    if let Some(first) = made.first() {
        doc.selection.add(*first);
    }
    Ok((doc, notes))
}

/// An OBJ in units and axes the caller says — the format says neither — with
/// the materials beside it.
pub fn read_obj(
    path: &Path,
    bytes: &[u8],
    opts: crate::obj::ObjOptions,
) -> Result<crate::ir::ImportScene, String> {
    let mut unreadable = false;
    let text = text_of(bytes, &mut unreadable);
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut scene = obj_beside(dir, &text, opts, &ReadProgress::default())?;
    if unreadable {
        scene.source.notes.push(in_a_code_page());
    }
    Ok(scene)
}

fn obj_beside(
    dir: &Path,
    text: &str,
    opts: crate::obj::ObjOptions,
    progress: &ReadProgress,
) -> Result<crate::ir::ImportScene, String> {
    let named = Named::by(dir);
    let mut scene = crate::obj::parse_obj_beside(text, opts, progress, &|name| named.read(name))
        .map_err(|e| e.to_string())?;
    scene.source.notes.extend(named.outside_note());
    Ok(scene)
}

fn in_a_code_page() -> crate::LossyNote {
    crate::LossyNote::Unsupported {
        what: "the file's text is in a code page and not UTF-8, so names and text in it may be unreadable".to_string(),
    }
}

/// A text format's bytes, read whatever code page its names are in: a mesh is
/// not worth refusing for what one of its parts is called. Sets `unreadable`
/// when something in it is not UTF-8, for a note to say so.
///
/// A byte that is not UTF-8 becomes the character of its own number, and not
/// the one replacement character all of them share: two layers named in Korean
/// would otherwise come out as the same row of question marks, and everything
/// on the one would land on the other.
pub fn text_of<'a>(bytes: &'a [u8], unreadable: &mut bool) -> std::borrow::Cow<'a, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.into();
    }
    *unreadable = true;
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 8);
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|b| char::from(*b)));
    }
    out.into()
}

/// The files a model names, read for it: each from where it says, or else by
/// its file name alone from beside the model — what one copied from another
/// machine still has.
///
/// Never from another computer. A name that starts with two slashes is a
/// network share, and Windows signs in to whichever one it is asked for: a
/// model from a stranger could collect the user's credentials by naming its
/// own. One on the share the model itself is on is no news to anybody.
pub(crate) struct Named<'a> {
    dir: &'a Path,
    outside: Outside,
}

impl<'a> Named<'a> {
    /// By a model in `dir`.
    pub(crate) fn by(dir: &'a Path) -> Self {
        Self {
            dir,
            outside: Outside::default(),
        }
    }

    pub(crate) fn read(&self, name: &str) -> Option<Vec<u8>> {
        let name = name.replace('\\', "/");
        let bare = name.rsplit('/').next().filter(|n| !n.is_empty())?;
        let at = stays_here(self.dir, &name).then(|| self.dir.join(&name));
        at.and_then(|at| self.outside.read(self.dir, &at))
            .or_else(|| self.outside.read(self.dir, &self.dir.join(bare)))
    }

    /// What was read from anywhere but the model's folder, for its report.
    pub(crate) fn outside_note(&self) -> Option<crate::LossyNote> {
        self.outside.note()
    }
}

/// What a model may have from outside its folder, by the file's ending: a
/// picture, or a part of the model itself.
const FROM_OUTSIDE: [&str; 21] = [
    "png", "jpg", "jpeg", "jpe", "jfif", "hdr", "pic", "exr", "tga", "tif", "tiff", "bmp", "gif",
    "webp", "dds", "psd", "mtl", "usd", "usda", "usdc", "usdz",
];

/// The files read for a model from outside the folder it is in.
///
/// They have to be read: 3ds Max and Maya write whole paths, and keep their
/// pictures anywhere on the disk. But a model may come from a stranger and
/// name any file there is, so it is given a picture and nothing else, and
/// what it was given is told.
#[derive(Default)]
pub(crate) struct Outside(std::cell::RefCell<Vec<String>>);

impl Outside {
    /// The file at `path`, for a model in `dir`, if it may have it.
    pub(crate) fn read(&self, dir: &Path, path: &Path) -> Option<Vec<u8>> {
        let inside = is_below(dir, path);
        let ending = path.extension().unwrap_or_default().to_string_lossy();
        let picture = || FROM_OUTSIDE.iter().any(|e| ending.eq_ignore_ascii_case(e));
        if !inside && !picture() {
            return None;
        }
        // A device or a pipe is no file, and reading one may never end.
        if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let path = path.to_string_lossy();
        let mut given = self.0.borrow_mut();
        if !inside && !given.iter().any(|p| *p == path) {
            given.push(path.into_owned());
        }
        Some(bytes)
    }

    pub(crate) fn note(&self) -> Option<crate::LossyNote> {
        /// More than that is a number.
        const TOLD: usize = 8;
        let given = self.0.borrow();
        if given.is_empty() {
            return None;
        }
        let mut what = format!(
            "read from outside the model's folder: {}",
            given[..given.len().min(TOLD)].join(", ")
        );
        if given.len() > TOLD {
            what.push_str(&format!(" and {} more", given.len() - TOLD));
        }
        Some(crate::LossyNote::Unsupported { what })
    }
}

/// Whether `path` is in `dir` or in a folder below it, by how they are
/// written.
fn is_below(dir: &Path, path: &Path) -> bool {
    use std::path::Component;
    let plain = |path: &Path| {
        let path = plain_path(&path.to_string_lossy());
        // One name, however it is written.
        if cfg!(windows) {
            path.to_lowercase()
        } else {
            path
        }
    };
    let (dir, path) = (plain(dir), plain(path));
    let Ok(rest) = Path::new(&path).strip_prefix(&dir) else {
        return false;
    };
    let mut depth = 0;
    rest.components().all(|part| {
        depth += match part {
            Component::Normal(_) => 1,
            Component::CurDir => 0,
            Component::ParentDir => -1,
            _ => return false,
        };
        depth >= 0
    })
}

/// Whether a file named by a model in `dir` is on this computer, or on the
/// computer the model is on. See [`Named`].
pub(crate) fn stays_here(dir: &Path, named: &str) -> bool {
    elsewhere(dir, named).is_none()
}

/// The computer a file named by something in `dir` is on, when that is
/// neither this one nor the one `dir` is on. Empty when it cannot be told.
pub(crate) fn elsewhere(dir: &Path, named: &str) -> Option<String> {
    let dir = dir.to_string_lossy();
    // Steps up from a device path are taken by Windows, past the drive too.
    // Not from `\\?\` itself: joining to that resolves them first.
    let climbs = named.split(['/', '\\']).any(is_dots);
    if climbs && is_device(&dir) && !dir.starts_with(r"\\?\") {
        return Some(String::new());
    }
    let there = host_of(named)?;
    let same = !there.is_empty() && host_of(&dir).is_some_and(|here| here == there);
    (!same).then_some(there)
}

/// A path as it is written without `\\?\`, which is only a longer way to say
/// it and is how Windows gives back a path it was asked to resolve:
/// `C:/a` for `\\?\C:\a`, and `//host/a` for `\\?\UNC\host\a`. With forward
/// slashes. Anything else is as it was.
pub(crate) fn plain_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let Some(rest) = path.strip_prefix("//?/") else {
        return path;
    };
    // `..` there may be a step out of the drive or the share.
    if rest.split('/').any(is_dots) {
        return path;
    }
    let drive = rest.as_bytes();
    if drive.len() >= 2
        && drive[0].is_ascii_alphabetic()
        && drive[1] == b':'
        && matches!(drive.get(2), None | Some(b'/'))
    {
        return rest.to_string();
    }
    match rest.get(..4) {
        Some(unc) if unc.eq_ignore_ascii_case("unc/") => format!("//{}", &rest[4..]),
        _ => path,
    }
}

/// Whether a path has a step up in it.
pub(crate) fn climbs(path: &str) -> bool {
    path.split(['/', '\\']).any(|p| is_dots(p) && p != ".")
}

/// A name as an address writes it, `%20` for a space, as the file has it.
pub(crate) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // By its bytes: after a `%` that is only one there may be any letter.
        let digit = |at: usize| b.get(at).and_then(|c| char::from(*c).to_digit(16));
        match (b[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `.`, `..`, and what Windows may take for them once it has trimmed a name.
fn is_dots(part: &str) -> bool {
    part.starts_with('.') && part.chars().all(|c| c == '.' || c == ' ')
}

/// Whether a path names a device, which any other computer can be reached
/// through.
fn is_device(path: &str) -> bool {
    let path = path.replace('\\', "/");
    ["//?/", "//./", "/??/"].iter().any(|p| path.starts_with(p))
}

/// The computer a path names, in any of the ways Windows takes one: `None`
/// for a path on this one, and empty for one that cannot be told.
fn host_of(path: &str) -> Option<String> {
    let path = plain_path(path);
    if is_device(&path) {
        return Some(String::new());
    }
    let mut parts = path.strip_prefix("//")?.split('/');
    let host = parts.next().unwrap_or("");
    if [host, parts.next().unwrap_or("")].into_iter().any(is_dots) {
        return Some(String::new());
    }
    Some(host.to_lowercase())
}

/// A mesh file a robot description names, in Kreate's axes and metres. ROS
/// takes an STL or an OBJ as metres and Z up, whatever a printer or another
/// program would, so they are read that way here; a format that says its own
/// axes and units (glTF, COLLADA) is read by what it says.
pub fn read_part(path: &Path) -> Result<crate::ir::ImportScene, String> {
    let lower = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let bytes = || std::fs::read(path).map_err(|e| format!("cannot read: {e}"));
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "part".to_string());
    let scene = match lower.as_str() {
        "stl" => crate::stl::parse_stl(
            &bytes()?,
            &crate::stl::StlOptions {
                unit_scale: 1.0,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?,
        "obj" => obj_beside(
            path.parent().unwrap_or(Path::new(".")),
            &text_of(&bytes()?, &mut false),
            crate::obj::ObjOptions {
                axis: kreate_math::AxisConvention::KREATE,
                unit_scale: 1.0,
            },
            &ReadProgress::default(),
        )?,
        "ply" => crate::parse_ply(&bytes()?, &name).map_err(|e| e.to_string())?,
        "dae" => crate::dae::parse_dae_file(path).map_err(|e| e.to_string())?,
        "gltf" | "glb" => crate::gltf_import::parse_gltf_file(path, &Default::default())
            .map_err(|e| e.to_string())?,
        "usd" | "usda" | "usdc" | "usdz" => {
            crate::usd_read::parse_usd_file(path).map_err(|e| e.to_string())?
        }
        other => return Err(format!("`.{other}` meshes are not read")),
    };
    let mut scene = scene.baked_to_kreate();
    // A part's one mesh by the file's name: an STL's own name is "stl".
    let single = scene.meshes.len() == 1;
    for m in &mut scene.meshes {
        if single || m.name.is_empty() || m.name == "Import" {
            m.name = name.clone();
        }
    }
    Ok(scene)
}

/// Documents read ahead, by path and the file's modification time.
type Prepared = HashMap<PathBuf, (Option<SystemTime>, Arc<Document>)>;

fn prepared() -> &'static Mutex<Prepared> {
    static PREPARED: OnceLock<Mutex<Prepared>> = OnceLock::new();
    PREPARED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Leaves a document read from `path` for [`take`] to find.
pub fn prepare(path: &Path, document: Document) {
    if let Ok(mut map) = prepared().lock() {
        map.insert(path.to_path_buf(), (modified(path), Arc::new(document)));
    }
}

/// The document read ahead from `path`, if it is there and the file has not
/// changed since; or the file, read now.
pub fn take(path: &Path) -> Result<Arc<Document>, String> {
    let ready = prepared().lock().ok().and_then(|mut map| map.remove(path));
    match ready {
        Some((when, document)) if when == modified(path) => Ok(document),
        _ => read_scene_file(path).map(|(document, _)| Arc::new(document)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percent_is_only_read_before_a_number() {
        assert_eq!(percent_decode("a%20b%2Ec"), "a b.c");
        assert_eq!(percent_decode("%EB%82%98%EB%AC%B4.png"), "나무.png");
        // A sign that somebody meant, before letters of more than one byte.
        assert_eq!(percent_decode("50%나무.png"), "50%나무.png");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%+1%2"), "%+1%2");
    }

    fn a_cube_file(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).expect("made");
        let mesh = kreate_mesh::primitives::cube(1.0);
        let path = dir.join("cube.obj");
        std::fs::write(
            &path,
            crate::write_obj(&[("Cube".to_string(), &mesh)], Default::default()),
        )
        .expect("written");
        path
    }

    #[test]
    fn a_file_is_read_by_its_extension_and_a_stranger_is_refused() {
        let dir = std::env::temp_dir().join(format!("kreate-scenefile-{}", std::process::id()));
        let path = a_cube_file(&dir);
        let (doc, _) = read_scene_file(&path).expect("read");
        assert_eq!(doc.objects().count(), 1);
        assert!(is_scene_file(&path) && !is_scene_file(Path::new("notes.txt")));
        let other = dir.join("notes.txt");
        std::fs::write(&other, "hello").expect("written");
        assert!(read_scene_file(&other).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prepared_document_is_taken_once_and_a_changed_file_is_read_again() {
        let dir = std::env::temp_dir().join(format!("kreate-prepared-{}", std::process::id()));
        let path = a_cube_file(&dir);
        // What was prepared is what is taken — here, a document of two
        // objects standing for the file's one.
        let mut two = Document::new();
        two.add_mesh_object("A", kreate_mesh::primitives::cube(1.0));
        two.add_mesh_object("B", kreate_mesh::primitives::cube(1.0));
        prepare(&path, two);
        assert_eq!(take(&path).expect("taken").objects().count(), 2);
        // Taken once: the second time reads the file.
        assert_eq!(take(&path).expect("read").objects().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod robots_and_stages {
    use super::*;

    #[test]
    fn a_robot_and_a_stage_open_through_the_one_reader() {
        let dir = std::env::temp_dir().join(format!("kreate-robot-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("meshes")).unwrap();
        // A link's mesh as ROS has it: metres, and a capital extension.
        std::fs::write(
            dir.join("meshes").join("arm.STL"),
            "solid arm\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 0.5 0 0\nvertex 0 0.5 0\nendloop\nendfacet\nendsolid arm\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("bot.urdf"),
            r#"<robot name="bot">
                <link name="base"/>
                <link name="arm"><visual><geometry><mesh filename="meshes/arm.stl"/></geometry></visual></link>
                <joint name="hinge" type="continuous">
                  <parent link="base"/><child link="arm"/>
                  <origin xyz="0 0 1"/><axis xyz="0 0 1"/>
                </joint>
            </robot>"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("stage.usda"),
            "#usda 1.0\n(\n    upAxis = \"Z\"\n    metersPerUnit = 1\n)\ndef Cube \"Box\" { double size = 1 }\n",
        )
        .unwrap();
        let (robot, _) = read_scene_file(&dir.join("bot.urdf")).unwrap();
        let (stage, _) = read_scene_file(&dir.join("stage.usda")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = robot.objects().map(|(_, o)| o.name.as_str()).collect();
        for want in ["base", "hinge", "arm"] {
            assert!(names.contains(&want), "{want} in {names:?}");
        }
        // The STL in metres, a metre up: its far corner half a metre out.
        let (id, mesh) = robot
            .objects()
            .find_map(|(id, o)| match o.data {
                kreate_scene::document::ObjectData::Mesh(m) => Some((id, robot.mesh(m)?)),
                _ => None,
            })
            .unwrap();
        let w = robot.world_transform(id);
        let far = mesh
            .positions()
            .iter()
            .map(|p| w.transform_point3(p.as_dvec3()))
            .fold(0.0f64, |a, p| a.max(p.x));
        assert!((far - 0.5).abs() < 1e-6, "{far}");
        assert!(stage.objects().any(|(_, o)| o.name == "Box"));
        assert!(is_scene_file(Path::new("x.usdz")) && is_scene_file(Path::new("x.URDF")));
    }

    #[test]
    fn cancelled_progress_stops_mesh_and_drawing_imports() {
        let p = ReadProgress::default();
        p.cancel();
        assert_eq!(
            crate::obj::parse_obj_with(
                "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
                Default::default(),
                &p
            )
            .unwrap_err()
            .to_string(),
            CANCELLED
        );
        assert_eq!(
            crate::stl::parse_stl_with(
                b"solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n",
                &Default::default(),
                &p,
            )
            .unwrap_err()
            .to_string(),
            CANCELLED
        );
        assert_eq!(
            crate::ply::parse_ply_with(
                b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n",
                "mesh",
                &p,
            )
            .unwrap_err()
            .to_string(),
            CANCELLED
        );
        assert_eq!(
            crate::dxf_read::parse_dxf_with(
                "0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n",
                "d",
                &p
            )
            .unwrap_err(),
            CANCELLED
        );
    }

    /// `한글` and `도면`, in Korean Windows' own code page.
    const HANGUL: [&[u8]; 2] = [&[0xc7, 0xd1, 0xb1, 0xdb], &[0xb5, 0xb5, 0xb8, 0xe9]];

    #[test]
    fn a_name_in_a_code_page_does_not_cost_the_mesh() {
        let dir = std::env::temp_dir().join(format!("kreate-cp949-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let path = dir.join("part.obj");
        let mut bytes = Vec::new();
        for (name, first) in HANGUL.iter().zip([1, 4]) {
            bytes.extend_from_slice(b"o ");
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(b"\nv 0 0 0\nv 1 0 0\nv 1 1 0\n");
            bytes.extend_from_slice(format!("f {first} {} {}\n", first + 1, first + 2).as_bytes());
        }
        std::fs::write(&path, &bytes).expect("written");
        let (doc, notes) = read_scene_file(&path).expect("the mesh reads");
        let mut names: Vec<_> = doc.objects().map(|(_, o)| o.name.clone()).collect();
        names.dedup();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(
            notes.iter().any(|n| matches!(n, BuildNote::Read(
                crate::LossyNote::Unsupported { what }) if what.contains("code page"))),
            "{notes:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_layers_named_in_a_code_page_stay_two() {
        let dir = std::env::temp_dir().join(format!("kreate-cp949-dxf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let path = dir.join("plan.dxf");
        let mut bytes = b"0\nSECTION\n2\nENTITIES\n".to_vec();
        for (layer, x) in HANGUL.iter().zip([0, 5]) {
            bytes.extend_from_slice(b"0\nLINE\n8\n");
            bytes.extend_from_slice(layer);
            bytes.extend_from_slice(format!("\n10\n{x}\n20\n0\n11\n{x}\n21\n9\n").as_bytes());
        }
        bytes.extend_from_slice(b"0\nENDSEC\n0\nEOF\n");
        std::fs::write(&path, &bytes).expect("written");
        let (doc, notes) = read_scene_file(&path).expect("the drawing reads");
        let drawing = doc
            .objects()
            .find_map(|(_, o)| o.drawing.as_ref())
            .expect("a drawing");
        let drawn: std::collections::HashSet<_> =
            drawing.entities.iter().map(|e| e.layer).collect();
        assert_eq!(drawn.len(), 2, "both lines are on one layer");
        assert_eq!(notes.len(), 1, "{notes:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_holds_what_is_below_it() {
        let dir = Path::new("C:/models/car");
        let here = |name: &str| is_below(dir, &dir.join(name));
        for inside in ["a.png", "tex/a.png", "./a.png", "tex/../a.png"] {
            assert!(here(inside), "{inside}");
        }
        for outside in [
            "../a.png",
            "tex/../../a.png",
            "tex/../../car/a.png",
            "..",
            "/a.png",
        ] {
            assert!(!here(outside), "{outside}");
        }
        assert!(!is_below(dir, Path::new("C:/models/cart/a.png")));
        assert!(is_below(Path::new(""), Path::new("tex/a.png")));
        assert!(is_below(Path::new("."), Path::new("./tex/a.png")));
        // However the same folder is written.
        #[cfg(windows)]
        for same in [r"c:\Models\Car\a.png", r"\\?\C:\models\car\tex\a.png"] {
            assert!(is_below(dir, Path::new(same)), "{same}");
        }
    }

    /// A model gets the picture it names by its whole path, and it is said
    /// that it did; it gets no other file from outside its folder.
    #[test]
    fn a_model_has_pictures_from_elsewhere_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("kreate-outside-{}", std::process::id()));
        let (dir, far) = (root.join("models"), root.join("textures"));
        std::fs::create_dir_all(dir.join("tex")).expect("made");
        std::fs::create_dir_all(far.join("folder.png")).expect("made");
        let png = {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 90, 40, 255]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .expect("encoded");
            bytes.into_inner()
        };
        for at in [
            far.join("wood.png"),
            far.join("secret.txt"),
            dir.join("tex/oak.png"),
        ] {
            std::fs::write(at, &png).expect("written");
        }
        let named = Named::by(&dir);
        let whole = |name: &str| far.join(name).display().to_string();
        assert!(named.read("tex/oak.png").is_some());
        assert!(named.read(r"tex\..\tex\oak.png").is_some());
        assert!(named.outside_note().is_none(), "all of it from its folder");
        for refused in [
            whole("secret.txt"),
            "../textures/secret.txt".into(),
            whole("folder.png"),
            whole("nothing.png"),
            "..".into(),
        ] {
            assert!(named.read(&refused).is_none(), "{refused}");
        }
        assert!(named.outside_note().is_none());
        assert!(named.read(&whole("wood.png")).is_some());
        assert!(named.read("../textures/wood.png").is_some());

        // Through a whole model: what it was given is in the report.
        let path = dir.join("chair.obj");
        let mtl = format!(
            "newmtl Wood\nmap_Kd {}\nnewmtl Sly\nmap_Kd {}\n",
            whole("wood.png"),
            whole("secret.txt")
        );
        std::fs::write(dir.join("chair.mtl"), mtl).expect("written");
        let obj = "mtllib chair.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nusemtl Wood\nf 1/1 2/2 3/3\nusemtl Sly\nf 1/1 3/3 4/2\n";
        std::fs::write(&path, obj).expect("written");
        let (doc, notes) = read_scene_file(&path).expect("read");
        assert_eq!(doc.images().count(), 1, "the wood, and not the text file");
        let told: Vec<&str> = notes
            .iter()
            .filter_map(|n| match n {
                BuildNote::Read(crate::LossyNote::Unsupported { what }) => Some(what.as_str()),
                _ => None,
            })
            .filter(|what| what.contains("outside the model's folder"))
            .collect();
        assert_eq!(told.len(), 1, "{notes:?}");
        assert!(told[0].contains("wood.png") && !told[0].contains("secret"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_on_another_computer_is_not_asked_for() {
        let here = Path::new("C:/models");
        assert!(stays_here(here, "tex/a.png"));
        assert!(stays_here(here, "/tex/a.png"));
        assert!(!stays_here(here, r"\\evil\share\a.png"));
        assert!(!stays_here(here, "//evil/share/a.png"));
        assert!(!stays_here(here, r"\\?\UNC\evil\share\a.png"));
        let share = Path::new(r"\\Studio\show");
        assert!(stays_here(share, r"\\studio\tex\a.png"));
        assert!(!stays_here(share, r"\\evil\tex\a.png"));
        // The long way to write a path is the same path.
        assert!(stays_here(here, r"\\?\C:\tex\a.png"));
        assert!(stays_here(share, r"\\?\UNC\studio\tex\a.png"));
        assert!(stays_here(
            Path::new(r"\\?\UNC\studio\show"),
            r"\\Studio\tex\a.png"
        ));
        for sly in [
            r"\\.\UNC\evil\share\a.png",
            r"\??\UNC\evil\share\a.png",
            r"/\evil/share/a.png",
            r"\\?\unc\evil\share\a.png",
            r"\\?\GLOBALROOT\Device\Mup\evil\share\a.png",
            r"\\?\C:evil",
            r"\\.\C:\..\UNC\evil\share\a.png",
            r"//?/C:/../UNC/evil/share/a.png",
            r"//?/C:/.. /UNC/evil/share/a.png",
        ] {
            assert!(!stays_here(here, sly), "{sly}");
        }
        // Nor from the share's own name up to another's.
        for sly in [
            r"\\.\UNC\studio\..\evil\share\a.png",
            r"//?/UNC/studio/../evil/share/a.png",
            r"\\studio\..\evil\share\a.png",
        ] {
            assert!(!stays_here(share, sly), "{sly}");
        }
        let up = "../../UNC/evil/share/a.png";
        assert!(stays_here(here, up));
        assert!(!stays_here(Path::new(r"\\.\C:\models"), up));
        assert!(!stays_here(Path::new("//?/C:/models"), up));
    }
}
