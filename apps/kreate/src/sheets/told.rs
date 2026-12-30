//! The document's sheets for one who is not at the window: as a file, as a
//! picture, and told in words and numbers to an assistant or a script.

use kreate_io::plot::picture;
use kreate_io::sheet::{compose, scale_label, Labels, Page};
use kreate_math::DVec2;
use kreate_ops::sheets::Stuff;
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::sheet::{Item, Look, Projection, Sheet};
use kreate_scene::Document;
use serde_json::{json, Value};

/// `sheets` as they come out on paper with the parts as they are.
pub fn pages(
    doc: &Document,
    sheets: &[Sheet],
    cache: &mut ModifierCache,
    eval: &EvalCtx,
    labels: &Labels,
) -> Vec<Page> {
    let one = |sheet: &Sheet| {
        let stuff = Stuff::of(doc, sheet, cache, eval);
        stuff.with_job(labels, |job| compose(sheet, job))
    };
    sheets.iter().map(one).collect()
}

/// The pages as a PDF, or the first of them as a DXF, which holds one.
pub fn as_file(pages: &[Page], pdf: bool) -> Vec<u8> {
    if pdf {
        let of = |p: &'_ Page| (p.width_mm * 1e-3, p.height_mm * 1e-3);
        let pages: Vec<_> = pages
            .iter()
            .map(|p| (&p.drawing, of(p).0, of(p).1))
            .collect();
        return kreate_io::pdf::write_pages(&pages);
    }
    pages.first().map_or(Vec::new(), |p| {
        kreate_io::dxf_write::write_with_sizes(&p.drawing, &p.sizes, 1e-3).into_bytes()
    })
}

/// A page as a PNG no larger than `most` pixels either way: the whole of it,
/// or one of its views with what is written about it.
pub fn as_picture(page: &Page, view: u32, most: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let paper = DVec2::new(page.width_mm, page.height_mm);
    let (lo, hi) = match page.views.iter().find(|v| v.id == view) {
        Some(v) => {
            // The sizes about it are outside its own box.
            let room = DVec2::splat(24.0);
            ((v.lo - room).max(DVec2::ZERO), (v.hi + room).min(paper))
        }
        None if view == 0 => (DVec2::ZERO, paper),
        None => return Err(format!("the sheet has no view {view}")),
    };
    let per_mm = f64::from(most) / (hi - lo).max_element().max(1.0);
    let made = picture(&page.drawing, lo * 1e-3, hi * 1e-3, per_mm);
    let mut png = Vec::new();
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &made.rgb,
            made.width,
            made.height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("cannot encode the picture: {e}"))?;
    Ok((made.width, made.height, png))
}

fn pair(p: DVec2) -> Value {
    let round = |v: f64| (v * 10.0).round() / 10.0;
    json!([round(p.x), round(p.y)])
}

/// What a sheet has on it and where, by the numbers the `sheet.*` operators
/// take, in millimetres of paper.
pub fn told(doc: &Document, sheet: &Sheet, page: &Page) -> Value {
    let views: Vec<Value> = page
        .views
        .iter()
        .map(|v| {
            let of = sheet.view(v.id);
            let mut told = json!({
                "id": v.id,
                "shows": shows(&v.look),
                "scale": scale_label(v.scale),
                "lower_left": pair(v.lo),
                "upper_right": pair(v.hi),
            });
            if of.is_some_and(|v| v.at.is_some()) {
                told["placed"] = json!(true);
            }
            if let Some((_, rows)) = page.tables.iter().find(|(id, _)| *id == v.id) {
                told["rows"] = json!(rows);
            }
            told
        })
        .collect();
    let written: Vec<Value> = sheet
        .items
        .iter()
        .map(|i| {
            let kind = match &i.item {
                Item::Size { kind, .. } => format!("{} size", kind.tag()),
                Item::Note { .. } => "note".into(),
                Item::Finish { .. } => "surface finish".into(),
                Item::Frame { what, .. } => format!("{} tolerance", what.tag()),
                Item::Datum { .. } => "datum".into(),
            };
            let mut told = json!({ "id": i.id, "kind": kind, "says": page.words_of(i.id) });
            if i.view != 0 {
                told["view"] = json!(i.view);
            }
            if let Some((_, lo, hi)) = page.items.iter().find(|b| b.0 == i.id) {
                told["lower_left"] = pair(*lo);
                told["upper_right"] = pair(*hi);
            }
            if page.lost.contains(&i.id) {
                told["lost"] = json!("what it was tied to is gone: remove it, or make it anew");
            }
            told
        })
        .collect();
    let mut block = serde_json::Map::new();
    let b = &sheet.block;
    for (name, value) in [
        ("title", &b.title),
        ("number", &b.number),
        ("revision", &b.revision),
        ("material", &b.material),
        ("author", &b.author),
        ("date", &b.date),
        ("general", &b.general),
    ] {
        if !value.is_empty() {
            block.insert(name.into(), json!(value));
        }
    }
    let objects: Vec<&str> = sheet
        .objects
        .iter()
        .filter_map(|uid| doc.objects().find(|(_, o)| o.uid == *uid))
        .map(|(_, o)| o.name.as_str())
        .collect();
    let mut said = json!({
        "name": sheet.name,
        "paper": sheet.paper.name(),
        "landscape": sheet.landscape,
        "millimetres": pair(DVec2::new(page.width_mm, page.height_mm)),
        "scale": scale_label(page.scale),
        "projection": match sheet.projection {
            Projection::Third => "third",
            Projection::First => "first",
        },
        "list": sheet.list,
        "title_block": block,
        "views": views,
        "written": written,
    });
    if !objects.is_empty() {
        said["objects"] = json!(objects);
    }
    let others = doc.design.sheets.iter().filter(|s| s.id != sheet.id);
    let others: Vec<&str> = others.map(|s| s.name.as_str()).collect();
    if !others.is_empty() {
        said["other_sheets"] = json!(others);
    }
    said
}

/// What a view shows, as `sheet.add_view` takes it.
fn shows(look: &Look) -> String {
    match look {
        Look::From(side) => side.tag().into(),
        Look::Cut { side, at, letter } => {
            let mut says = format!("section {}", side.tag());
            if let Some(at) = at {
                says += &format!(" {}mm", (at * 1e5).round() / 1e2);
            }
            if !letter.is_empty() {
                says += &format!(" ({letter}-{letter})");
            }
            says
        }
        Look::Detail { of, letter, .. } => format!("detail {letter} of view {of}"),
        Look::Table(kind) => kind.tag().into(),
    }
}
