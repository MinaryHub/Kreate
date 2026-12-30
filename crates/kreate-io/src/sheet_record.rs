//! Drawing sheets as `scene.json` holds them: see `kreate_scene::sheet`.
//!
//! A view and what is written on it are each an object that says what it is,
//! so a kind this build does not know is left out and the rest of the sheet
//! is read.

use kreate_math::{DVec2, DVec3};
use kreate_scene::sheet::{
    Anchor, Characteristic, Condition, Finishing, Hold, Item, Look, Paper, Projection, Sheet,
    SheetItem, SheetView, Side, SizeKind, TableKind, TitleBlock,
};
use kreate_scene::Uid;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::drawing_record::{tolerance_from, tolerance_value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetRecord {
    pub id: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `A4` to `A0`.
    pub paper: String,
    #[serde(default = "yes")]
    pub landscape: bool,
    /// `first` or `third`.
    #[serde(default)]
    pub projection: String,
    /// Paper length over model length; absent, the largest that fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// What the title block says, each line that says something.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub block: Map<String, Value>,
    /// The objects drawn, by identity; none for all that are shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<u64>,
    #[serde(default = "yes")]
    pub list: bool,
    #[serde(default)]
    pub views: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Value>,
    /// The next identity to give a view or an item.
    #[serde(default)]
    pub next: u32,
}

fn yes() -> bool {
    true
}

/// The title block's lines by their names, which are also how the operators
/// ask for them.
pub const BLOCK: [&str; 7] = [
    "title", "number", "revision", "material", "author", "date", "general",
];

fn block_line<'a>(b: &'a mut TitleBlock, name: &str) -> Option<&'a mut String> {
    Some(match name {
        "title" => &mut b.title,
        "number" => &mut b.number,
        "revision" => &mut b.revision,
        "material" => &mut b.material,
        "author" => &mut b.author,
        "date" => &mut b.date,
        "general" => &mut b.general,
        _ => return None,
    })
}

pub fn record(sheet: &Sheet) -> SheetRecord {
    // Taken apart with no `..`: something added to a sheet does not compile
    // here until somebody decides how it is saved.
    let Sheet {
        id,
        name,
        paper,
        landscape,
        projection,
        scale,
        block,
        objects,
        list,
        views,
        items,
        next,
    } = sheet;
    let mut said = block.clone();
    let mut lines = Map::new();
    for name in BLOCK {
        if let Some(line) = block_line(&mut said, name).filter(|l| !l.is_empty()) {
            lines.insert(name.into(), Value::from(std::mem::take(line)));
        }
    }
    SheetRecord {
        id: *id,
        name: name.clone(),
        paper: paper.name().into(),
        landscape: *landscape,
        projection: match projection {
            Projection::First => "first",
            Projection::Third => "third",
        }
        .into(),
        scale: scale.filter(|s| s.is_finite()),
        block: lines,
        objects: objects.iter().map(|u| u.raw()).collect(),
        list: *list,
        views: views.iter().map(view_value).collect(),
        items: items.iter().map(item_value).collect(),
        next: *next,
    }
}

pub fn sheet_from(r: &SheetRecord) -> Sheet {
    let mut block = TitleBlock::default();
    for (name, value) in &r.block {
        if let (Some(line), Some(text)) = (block_line(&mut block, name), value.as_str()) {
            *line = text.into();
        }
    }
    let views: Vec<SheetView> = r.views.iter().filter_map(view_from).collect();
    let items: Vec<SheetItem> = r.items.iter().filter_map(item_from).collect();
    let used = views.iter().map(|v| v.id).chain(items.iter().map(|i| i.id));
    Sheet {
        id: r.id,
        name: r.name.clone(),
        paper: Paper::from_name(&r.paper).unwrap_or_default(),
        landscape: r.landscape,
        projection: match r.projection.as_str() {
            "first" => Projection::First,
            _ => Projection::Third,
        },
        scale: r.scale.filter(|s| s.is_finite() && *s > 0.0),
        block,
        objects: r.objects.iter().map(|u| Uid::from_raw(*u)).collect(),
        list: r.list,
        next: r.next.max(used.max().unwrap_or(0).saturating_add(1)),
        views,
        items,
    }
}

fn two(p: DVec2) -> Value {
    json!([p.x, p.y])
}

fn three(p: DVec3) -> Value {
    json!([p.x, p.y, p.z])
}

fn numbers<const N: usize>(v: Option<&Value>) -> Option<[f64; N]> {
    let list = v?.as_array()?;
    let mut out = [0.0; N];
    if list.len() != N {
        return None;
    }
    for (o, n) in out.iter_mut().zip(list) {
        *o = n.as_f64().filter(|n| n.is_finite())?;
    }
    Some(out)
}

fn id_of(v: &Value, name: &str) -> Option<u32> {
    v.get(name)?.as_u64()?.try_into().ok()
}

fn text_of(v: &Value, name: &str) -> String {
    v.get(name).and_then(Value::as_str).unwrap_or("").into()
}

fn number_of(v: &Value, name: &str) -> Option<f64> {
    v.get(name)?.as_f64().filter(|n| n.is_finite())
}

fn view_value(view: &SheetView) -> Value {
    let SheetView {
        id,
        look,
        at,
        scale,
        hidden,
        sizes,
        caption,
    } = view;
    let mut v = match look {
        Look::From(side) => json!({"type": "from", "side": side.tag()}),
        Look::Cut { side, at, letter } => {
            json!({"type": "cut", "side": side.tag(), "cut": at, "letter": letter})
        }
        Look::Detail {
            of,
            centre,
            radius,
            letter,
        } => json!({
            "type": "detail", "of": of, "centre": two(*centre), "radius": radius,
            "letter": letter,
        }),
        Look::Table(kind) => json!({"type": "table", "table": kind.tag()}),
    };
    v["id"] = json!(id);
    v["hidden"] = json!(hidden);
    v["sizes"] = json!(sizes);
    if let Some(at) = at.filter(|p| p.is_finite()) {
        v["at"] = two(at);
    }
    if let Some(scale) = scale.filter(|s| s.is_finite()) {
        v["scale"] = json!(scale);
    }
    if !caption.is_empty() {
        v["caption"] = json!(caption);
    }
    v
}

fn view_from(v: &Value) -> Option<SheetView> {
    let side = || Side::from_tag(v.get("side")?.as_str()?);
    let look = match v.get("type")?.as_str()? {
        "from" => Look::From(side()?),
        "cut" => Look::Cut {
            side: side()?,
            at: number_of(v, "cut"),
            letter: text_of(v, "letter"),
        },
        "detail" => Look::Detail {
            of: id_of(v, "of")?,
            centre: DVec2::from_array(numbers(v.get("centre"))?),
            radius: number_of(v, "radius")?,
            letter: text_of(v, "letter"),
        },
        "table" => Look::Table(TableKind::from_tag(v.get("table")?.as_str()?)?),
        _ => return None,
    };
    let mut view = SheetView::new(id_of(v, "id")?, look);
    let said =
        |name: &str, otherwise: bool| v.get(name).and_then(Value::as_bool).unwrap_or(otherwise);
    view.hidden = said("hidden", view.hidden);
    view.sizes = said("sizes", view.sizes);
    view.at = numbers(v.get("at")).map(DVec2::from_array);
    view.scale = number_of(v, "scale").filter(|s| *s > 0.0);
    view.caption = text_of(v, "caption");
    Some(view)
}

fn anchor_value(a: &Anchor) -> Value {
    let mut v = json!({"at": three(a.at)});
    if let Some(of) = a.of {
        v["of"] = json!(of.raw());
        v["local"] = three(a.local);
        v["share"] = three(a.share);
        v["hold"] = json!(a.hold.tag());
    }
    v
}

fn anchor_from(v: Option<&Value>) -> Option<Anchor> {
    let v = v?;
    let at = DVec3::from_array(numbers(v.get("at"))?);
    let of = v.get("of").and_then(Value::as_u64).map(Uid::from_raw);
    let there = |name: &str| numbers(v.get(name)).map(DVec3::from_array);
    match (of, there("local"), there("share")) {
        (Some(of), Some(local), Some(share)) => Some(Anchor {
            at,
            of: Some(of),
            local,
            share,
            hold: Hold::from_tag(&text_of(v, "hold")).unwrap_or_default(),
        }),
        _ => Some(Anchor::free(at)),
    }
}

/// Where the anchor of something that may have none is kept.
fn tied(v: &mut Value, to: &Option<Anchor>) {
    if let Some(to) = to {
        v["to"] = anchor_value(to);
    }
}

fn item_value(i: &SheetItem) -> Value {
    let SheetItem { id, view, at, item } = i;
    let mut v = match item {
        Item::Size {
            kind,
            points,
            offset,
            text,
            tolerance,
        } => {
            let points: Vec<Value> = points.iter().map(anchor_value).collect();
            let mut v = json!({
                "type": "size", "kind": kind.tag(), "points": points, "offset": two(*offset),
            });
            if !text.is_empty() {
                v["text"] = json!(text);
            }
            if let Some(t) = tolerance {
                v["tolerance"] = tolerance_value(t);
            }
            v
        }
        Item::Note { text, to } => {
            let mut v = json!({"type": "note", "text": text});
            tied(&mut v, to);
            v
        }
        Item::Finish { ra, how, to } => {
            json!({"type": "finish", "ra": ra, "how": how.tag(), "to": anchor_value(to)})
        }
        Item::Frame {
            what,
            tolerance,
            round,
            condition,
            datums,
            to,
        } => {
            let mut v = json!({
                "type": "frame", "what": what.tag(), "tolerance": tolerance, "round": round,
                "condition": condition_tag(*condition), "datums": datums,
            });
            tied(&mut v, to);
            v
        }
        Item::Datum { letter, to } => {
            json!({"type": "datum", "letter": letter, "to": anchor_value(to)})
        }
    };
    v["id"] = json!(id);
    v["view"] = json!(view);
    v["at"] = two(*at);
    v
}

fn condition_tag(c: Condition) -> &'static str {
    match c {
        Condition::None => "none",
        Condition::Most => "most",
        Condition::Least => "least",
    }
}

fn item_from(v: &Value) -> Option<SheetItem> {
    let to = || anchor_from(v.get("to"));
    let tag = |name: &str| v.get(name).and_then(Value::as_str);
    let item = match tag("type")? {
        "size" => {
            let kind = SizeKind::from_tag(tag("kind")?)?;
            let points: Vec<Anchor> = v
                .get("points")?
                .as_array()?
                .iter()
                .filter_map(|p| anchor_from(Some(p)))
                .collect();
            if points.len() < kind.points() {
                return None;
            }
            Item::Size {
                kind,
                points,
                offset: numbers(v.get("offset")).map_or(DVec2::ZERO, DVec2::from_array),
                text: text_of(v, "text"),
                tolerance: v.get("tolerance").and_then(tolerance_from),
            }
        }
        "note" => Item::Note {
            text: text_of(v, "text"),
            to: to(),
        },
        "finish" => Item::Finish {
            ra: number_of(v, "ra")?,
            how: tag("how").and_then(Finishing::from_tag).unwrap_or_default(),
            to: to()?,
        },
        "frame" => Item::Frame {
            what: Characteristic::from_tag(tag("what")?)?,
            tolerance: number_of(v, "tolerance")?,
            round: v.get("round").and_then(Value::as_bool).unwrap_or(false),
            condition: match tag("condition") {
                Some("most") => Condition::Most,
                Some("least") => Condition::Least,
                _ => Condition::None,
            },
            datums: v
                .get("datums")
                .and_then(Value::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(|d| d.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default(),
            to: to(),
        },
        "datum" => Item::Datum {
            letter: text_of(v, "letter"),
            to: to()?,
        },
        _ => return None,
    };
    Some(SheetItem {
        id: id_of(v, "id")?,
        view: id_of(v, "view").unwrap_or(0),
        at: numbers(v.get("at")).map_or(DVec2::ZERO, DVec2::from_array),
        item,
    })
}
