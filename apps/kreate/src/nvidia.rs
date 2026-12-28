//! NVIDIA's SimReady models: some three thousand everyday things — food,
//! crockery, tools, boxes, shelving, workshop and car parts — made to size
//! for training robots, and free to use, change and sell if NVIDIA is named
//! (CC BY 4.0). They are kept on Hugging Face, one folder a model, and
//! nobody asks for an account.
//!
//! What there is is the list of the folders: a model's name is its folder's.
//! A model is a USD stage in a few files beside its pictures, with settings
//! for three simulators and the pictures twice over; fetched is what is
//! seen. The pictures are large — a hundred megabytes for a small cabinet is
//! nothing out of the ordinary — so they are made the size that was asked
//! for as they come, and at the smallest NVIDIA's own small copies are taken
//! where it has made some.
//!
//! What came is read once, tidied and kept as one `.glb` file, which is what
//! is added to a scene; the files it was made of go again. Not a `.kreate`,
//! whose pictures lie open to be read in place: a computer's case with its
//! thirty would be two gigabytes at 4k.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::assets::{
    cache_root, download, percent_encode, picture_png, safe_id, thumbnail_of, Entry, Kind, Picture,
    Source,
};

/// Where a person sees the collection.
pub const PAGE: &str = "https://huggingface.co/datasets/nvidia/simready-assets";
const TREE: &str = "https://huggingface.co/api/datasets/nvidia/simready-assets/tree/main";
/// The licence of every one of them.
const LICENCE: &str = "CC-BY 4.0";
/// What a kept model is a copy of: another number, and all are made anew.
const MADE: u32 = 1;
/// The most a model may be, all its files together.
const MOST: u64 = 2 * 1024 * 1024 * 1024;

/// The folders, a page of a thousand at a time; kept for a day, and for as
/// long as there is no network.
fn folders() -> Result<Vec<String>, String> {
    let kept = cache_root()
        .ok_or("no cache folder")?
        .join("nvidia")
        .join("models.txt");
    let read = || std::fs::read_to_string(&kept).map_err(|e| e.to_string());
    let lines = |text: String| text.lines().map(str::to_string).collect::<Vec<_>>();
    let age = std::fs::metadata(&kept).and_then(|m| m.modified());
    let age = age.ok().and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a.as_secs() < 24 * 3600) {
        return read().map(lines);
    }
    let ask = || -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mut next = Some(format!("{TREE}?limit=1000"));
        for _ in 0..50 {
            let Some(page) = next.take() else { break };
            let (text, after) =
                crate::http::get_page(&page, Duration::from_secs(60), 16 * 1024 * 1024)?;
            out.extend(folders_in(&text)?);
            next = after.filter(|a| a.starts_with(TREE));
        }
        match out.is_empty() {
            true => Err("NVIDIA's list is empty".into()),
            false => Ok(out),
        }
    };
    match ask() {
        Ok(names) => {
            if let Some(folder) = kept.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            let _ = crate::prefs::write_atomic(&kept, &(names.join("\n") + "\n"));
            Ok(names)
        }
        // Offline with an old copy: the old copy.
        Err(why) => read().map(lines).map_err(|_| why),
    }
}

/// The folders in one page of Hugging Face's answer.
fn folders_in(json: &str) -> Result<Vec<String>, String> {
    let page: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Hugging Face's answer: {e}"))?;
    let all = page.as_array().ok_or("Hugging Face's answer is no list")?;
    Ok(all
        .iter()
        .filter(|f| f["type"] == "directory")
        .filter_map(|f| f["path"].as_str())
        .filter(|name| safe_id(name))
        .map(str::to_string)
        .collect())
}

/// Drawers a model is in, which say nothing of what it is.
const DRAWERS: &[&str] = &[
    "appliance",
    "consumable",
    "cookware",
    "decor",
    "dishware",
    "equipment",
    "factory",
    "fixture",
    "food",
    "furniture",
    "grocery",
    "hardware",
    "kitchenware",
    "misc",
    "primitives",
    "stationary",
    "stationery",
    "tool",
    "tools",
    "utensil",
    "utensils",
    "warehouse",
];
/// And those within one, of `food`.
const SHELVES: &[&str] = &["beverage", "packaged", "prepared", "processed", "produce"];

/// The words of a folder's name: `handTool_pliers_groove_joint_8in_b01` is
/// hand, tool, pliers, groove, joint, 8in, b01.
fn words(folder: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in folder.split(['_', '-']).filter(|p| !p.is_empty()) {
        let mut word = String::new();
        let mut before: Option<char> = None;
        for c in part.chars() {
            // A capital after a small letter begins another word.
            if c.is_ascii_uppercase() && before.is_some_and(|b| b.is_ascii_lowercase()) {
                out.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
            before = Some(c);
        }
        out.push(word);
    }
    out
}

/// What a model is called: its folder's name in words, without the drawer it
/// is in where what is left says what it is.
fn title(folder: &str) -> String {
    let mut rest = folder;
    for drawers in [DRAWERS, SHELVES] {
        let Some((drawer, inner)) = rest.split_once('_') else {
            break;
        };
        // More than its number.
        if !drawers.contains(&drawer) || !inner.contains('_') {
            break;
        }
        rest = inner;
    }
    let mut name = words(rest).join(" ");
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

fn entry_of(folder: &str) -> Entry {
    Entry {
        id: folder.to_string(),
        name: title(folder),
        kind: Kind::Model,
        source: Source::Nvidia,
        tags: words(folder),
        authors: "NVIDIA".into(),
        licence: Some(LICENCE.into()),
        ..Entry::blank()
    }
}

/// Every model there is, by name.
pub fn list(kind: Kind) -> Result<Vec<Entry>, String> {
    if kind != Kind::Model {
        return Ok(Vec::new());
    }
    let mut out: Vec<Entry> = folders()?.iter().map(|f| entry_of(f)).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

/// A file of the collection, by where it is in it.
fn address(path: &str) -> String {
    let parts: Vec<String> = path.split('/').map(percent_encode).collect();
    format!("{PAGE}/resolve/main/{}", parts.join("/"))
}

/// A model's picture: NVIDIA's own, made the size of a tile and kept.
pub fn thumbnail(id: &str) -> Option<Picture> {
    if !safe_id(id) {
        return None;
    }
    let kept = cache_root()?
        .join("nvidia")
        .join("thumbs")
        .join(format!("{id}.png"));
    if let Ok(bytes) = std::fs::read(&kept) {
        return thumbnail_of(&bytes);
    }
    let whole = kept.with_extension("whole");
    // Named after the stage, which is in one of two forms.
    ["usd", "usda"].iter().find(|form| {
        let of = format!("{id}/simready_usd/.thumbs/256x256/sm_{id}_01.{form}.png");
        download(&address(&of), &whole).is_ok()
    })?;
    let bytes = std::fs::read(&whole).ok();
    let _ = std::fs::remove_file(&whole);
    let small = thumbnail_of(&bytes?)?;
    let _ = std::fs::write(&kept, picture_png(&small)?);
    Some(small)
}

/// One file to fetch: where it is in the collection, and where it goes
/// beside the others.
#[derive(Clone, Debug, PartialEq)]
struct File {
    from: String,
    to: String,
    picture: bool,
}

/// What is to be fetched of a model, and which of it is the stage.
#[derive(Debug, PartialEq)]
struct Plan {
    files: Vec<File>,
    stage: String,
}

/// Reads Hugging Face's list of a model's files for what is seen of it, with
/// NVIDIA's small copies of the pictures where `small` will do.
fn plan(id: &str, json: &str, small: bool) -> Result<Plan, String> {
    let all: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Hugging Face's answer: {e}"))?;
    let all = all.as_array().ok_or("Hugging Face's answer is no list")?;
    let sizes: std::collections::HashMap<&str, u64> = all
        .iter()
        .filter(|f| f["type"] == "file")
        .filter_map(|f| Some((f["path"].as_str()?, f["size"].as_u64().unwrap_or(0))))
        .collect();
    let top = format!("{id}/simready_usd/");
    let mut files = Vec::new();
    let mut stages = Vec::new();
    let mut total = 0u64;
    for (&path, size) in &sizes {
        let Some(to) = path.strip_prefix(&top) else {
            continue;
        };
        let parts: Vec<&str> = to.split('/').collect();
        // A name is the list's to give, and becomes a place on this disk.
        let odd = |p: &&str| p.is_empty() || p.starts_with('.') || p.contains(['\\', ':']);
        // What a simulator is told, and what it was made from.
        let other = ["source_assets", "runnables", "MuJoCo", "Newton", "PhysX"];
        if parts.iter().any(|p| odd(p) || other.contains(p)) {
            continue;
        }
        let (stem, form) = to.rsplit_once('.').unwrap_or((to, ""));
        let form = form.to_ascii_lowercase();
        let picture = matches!(form.as_str(), "png" | "jpg" | "jpeg");
        let layer = matches!(form.as_str(), "usd" | "usda" | "usdc");
        if !(picture || layer) || stem.contains("/instances_") {
            continue;
        }
        if layer && parts.len() == 1 {
            stages.push(to.to_string());
        }
        let mut from = path.to_string();
        let mut bytes = *size;
        if small && picture {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let copy = format!("{folder}/.thumbs/512x512/{name}.png");
            if let Some(size) = sizes.get(copy.as_str()) {
                (from, bytes) = (copy, *size);
            }
        }
        total = total.saturating_add(bytes);
        let to = to.to_string();
        files.push(File { from, to, picture });
    }
    if total > MOST {
        return Err(format!("`{id}` is {} MB, which is too much", total >> 20));
    }
    files.sort_by(|a, b| a.to.cmp(&b.to));
    stages.sort();
    let named = format!("sm_{id}_01.");
    let stage = stages.iter().find(|s| s.starts_with(&named));
    let stage = stage.or(stages.first()).cloned();
    Ok(Plan {
        files,
        stage: stage.ok_or_else(|| format!("`{id}` has no USD stage"))?,
    })
}

/// How many dots wide the pictures are at most, for a size as the browser
/// offers them.
fn dots(resolution: &str) -> u32 {
    match resolution {
        "4k" => 4096,
        "2k" => 2048,
        _ => 1024,
    }
}

/// A picture file no larger than `most` either way. One that cannot be read
/// stays as it is, for the reader to say so.
fn shrink(file: &Path, most: u32) -> Result<(), String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let Ok(image) = image::load_from_memory(&bytes) else {
        return Ok(());
    };
    drop(bytes);
    if image.width().max(image.height()) <= most {
        return Ok(());
    }
    // Of eight bits: sixteen are more than a picture on a cup is given.
    let small = image.resize(most, most, image::imageops::FilterType::Triangle);
    let small = match small.color().has_alpha() {
        true => image::DynamicImage::ImageRgba8(small.to_rgba8()),
        false => image::DynamicImage::ImageRgb8(small.to_rgb8()),
    };
    small
        .save_with_format(file, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

/// A model on the disk, as one file, kept for next time. `say` is told how
/// the fetching goes.
pub fn fetch(entry: &Entry, resolution: &str, say: &dyn Fn(String)) -> Result<PathBuf, String> {
    let id = entry.id.as_str();
    if !safe_id(id) {
        return Err(format!("`{id}` is not an asset name"));
    }
    let root = cache_root().ok_or("no cache folder")?.join("nvidia");
    let most = dots(resolution);
    let name = format!("{id}-{most}-{MADE}");
    let kept = root.join("models").join(format!("{name}.glb"));
    if kept.exists() {
        return Ok(kept);
    }
    let (json, _) = crate::http::get_page(
        &format!("{TREE}/{id}?recursive=true"),
        Duration::from_secs(60),
        16 * 1024 * 1024,
    )?;
    let plan = plan(id, &json, most == 1024)?;
    let dir = root.join("fetched").join(&name);
    gather(&plan.files, &dir, most, say)?;
    let made = keep(&dir.join(&plan.stage), entry, &kept);
    // Read or not: what cannot be read now is fetched anew next time.
    let _ = std::fs::remove_dir_all(&dir);
    made.map(|()| kept)
}

/// Fetches the files that are not there yet, a few side by side.
fn gather(files: &[File], dir: &Path, most: u32, say: &dyn Fn(String)) -> Result<(), String> {
    let next = AtomicUsize::new(0);
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let (tell, told) = std::sync::mpsc::channel();
    let one = |file: &File| -> Result<(), String> {
        let dest = dir.join(&file.to);
        if dest.exists() {
            return Ok(());
        }
        // Under another name until it is the size it should be: what is there
        // under its own is done with.
        let coming = dir.join(format!("{}.coming", file.to));
        download(&address(&file.from), &coming)?;
        if file.picture {
            shrink(&coming, most)?;
        }
        std::fs::rename(&coming, &dest).map_err(|e| e.to_string())
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let tell = tell.clone();
            let (next, failed, one) = (&next, &failed, &one);
            scope.spawn(move || {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if failed.lock().is_ok_and(|f| f.is_some()) {
                        break;
                    }
                    if let Err(why) = one(file) {
                        if let Ok(mut failed) = failed.lock() {
                            failed.get_or_insert(why);
                        }
                    }
                    let _ = tell.send(());
                }
            });
        }
        drop(tell);
        say(format!("asset-fetching-files|0/{}", files.len()));
        for (done, ()) in told.iter().enumerate() {
            say(format!("asset-fetching-files|{}/{}", done + 1, files.len()));
        }
    });
    match failed.into_inner() {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(why),
        Err(_) => Err("the fetching broke off".into()),
    }
}

/// The stage, read, tidied and written as one file.
fn keep(stage: &Path, entry: &Entry, to: &Path) -> Result<(), String> {
    let mut scene = kreate_io::usd_read::parse_usd_file(stage).map_err(|e| e.to_string())?;
    if scene.meshes.is_empty() {
        return Err("there is nothing to see in this model".into());
    }
    scene.without_empties();
    for n in &mut scene.nodes {
        n.name = match n.parent {
            None => entry.name.clone(),
            Some(_) => part(&n.name, &entry.id).to_string(),
        };
    }
    let mut doc = kreate_scene::Document::new();
    kreate_io::build::build_into(&scene, &mut doc);
    let (whole, _) = kreate_io::build::scene_from_document(&doc);
    // Without what is worked out again when it is read.
    let options = kreate_io::GltfExportOptions {
        tangents: false,
        ..Default::default()
    };
    let (bytes, _) = kreate_io::write_gltf_scene(&whole, &options);
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let coming = to.with_extension("coming");
    std::fs::write(&coming, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&coming, to).map_err(|e| e.to_string())
}

/// A part's name without what NVIDIA numbers its objects and meshes by:
/// `lever_obj_01` is the lever, and `sm_drink_a01_cap` the drink's cap.
fn part<'a>(name: &'a str, id: &str) -> &'a str {
    let own = name.strip_prefix("sm_").and_then(|n| n.strip_prefix(id));
    let own = own.and_then(|n| n.strip_prefix('_'));
    let name = own.filter(|n| !n.is_empty()).unwrap_or(name);
    for mark in ["_obj_", "_mesh_"] {
        if let Some((what, number)) = name.rsplit_once(mark) {
            if !what.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
                return what;
            }
        }
    }
    name
}

#[cfg(test)]
mod tests;
