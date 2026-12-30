//! The tables of a building: its doors and windows by the marks they have on
//! the plans, its rooms, what its walls are built of, and how much there is
//! of everything. Read off the lines that made the elements and off their
//! shapes, so they are never behind the model.

use std::collections::HashMap;

use kreate_io::sheet::{Head, RowKind, Table, TableRow};
use kreate_math::{DVec2, DVec3};
use kreate_mesh::arch;
use kreate_reflect::OpParams as _;
use kreate_scene::modifier::{EvalCtx, ModifierCache};
use kreate_scene::sheet::{Sheet, TableKind};
use kreate_scene::{Document, ObjectId};

use crate::layers;
use crate::ops::arch::{
    AddColumnParams, AddCurtainWallParams, AddDoorParams, AddRailingParams, AddRoofParams,
    AddSlabParams, AddWindowParams,
};
use crate::ops::walls::{hole_of, line_of, quantities, standing, words, AddRoomParams};
use crate::script::Call;

/// The tables a sheet has.
pub(crate) fn asked(sheet: &Sheet) -> Vec<TableKind> {
    let mut out: Vec<TableKind> = Vec::new();
    for kind in sheet.views.iter().filter_map(|v| v.look.table()) {
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    out
}

/// Whether the doors and windows are marked on the plans: when there is a
/// table of them on any sheet, to look them up in.
pub(crate) fn marked(doc: &Document, sheet: &Sheet) -> bool {
    let of = |s: &Sheet| {
        let tables = s.views.iter().filter_map(|v| v.look.table());
        tables
            .into_iter()
            .any(|t| matches!(t, TableKind::Doors | TableKind::Windows))
    };
    of(sheet) || doc.design.sheets.iter().any(of)
}

/// How much longer an object is drawn than it was made, along its own axes.
fn scale_of(doc: &Document, id: ObjectId) -> DVec3 {
    let m = doc.world_transform(id).matrix3;
    DVec3::new(m.x_axis.length(), m.y_axis.length(), m.z_axis.length())
}

/// A door or a window, by what it is ordered as.
#[derive(Clone, Debug, PartialEq)]
struct Kind {
    door: bool,
    /// Between the frame's sides, and the hole in the wall, in millimetres.
    size: [i64; 2],
    hole: [i64; 2],
    /// Its words.
    style: String,
    glazing: String,
}

fn kind_of(doc: &Document, id: ObjectId, call: &Call) -> Option<Kind> {
    let scale = scale_of(doc, id);
    let mm = |v: f64| (v * 1e3).round() as i64;
    let (lo, hi) = hole_of(doc, id)?;
    let hole = [mm(hi.x - lo.x), mm(hi.z - lo.z)];
    let sheets = |n: u32| match n {
        0 | 1 => "{single}",
        2 => "{double-glass}",
        _ => "{triple}",
    };
    Some(match call.op_id {
        "object.add_door" => {
            let p = AddDoorParams::from_map(&call.params);
            let goes = match (p.sliding, p.leaves) {
                (true, _) => "{sliding}",
                (false, 2..) => "{double}",
                _ => "{hinged}",
            };
            let is = [
                "{panelled}",
                "{flush}",
                "{glazed}",
                "{half-glazed}",
                "{louvred}",
            ];
            let is = is[(p.style as usize).min(4)];
            Kind {
                door: true,
                size: [mm(p.width * scale.x), mm(p.height * scale.z)],
                hole,
                style: format!("{goes}, {is}"),
                glazing: String::new(),
            }
        }
        "object.add_window" => {
            let p = AddWindowParams::from_map(&call.params);
            let is = [
                "{fixed}",
                "{casement}",
                "{sliding-window}",
                "{awning}",
                "{hung}",
            ];
            let mut style = is[(p.style as usize).min(4)].to_string();
            if p.sashes > 1 && p.style != 0 {
                style += &format!(", {} {{sashes}}", p.sashes);
            }
            Kind {
                door: false,
                size: [mm(p.width * scale.x), mm(p.height * scale.z)],
                hole,
                style,
                glazing: sheets(p.sheets).into(),
            }
        }
        _ => return None,
    })
}

/// The kinds of doors and windows there are, in the order they came, and the
/// objects of each. All of the document's, so a mark is the same on every
/// sheet, whatever is drawn there.
fn kinds(doc: &Document) -> Vec<(Kind, String, Vec<ObjectId>)> {
    let mut out: Vec<(Kind, String, Vec<ObjectId>)> = Vec::new();
    for (id, _) in doc.objects() {
        let Some(call) = line_of(doc, id) else {
            continue;
        };
        let Some(kind) = kind_of(doc, id, &call) else {
            continue;
        };
        if let Some((.., of)) = out.iter_mut().find(|(k, ..)| *k == kind) {
            of.push(id);
            continue;
        }
        let n = out.iter().filter(|(k, ..)| k.door == kind.door).count() + 1;
        let letter = if kind.door { 'D' } else { 'W' };
        // i18n-exempt: a mark
        out.push((kind, format!("{letter}{n}"), vec![id]));
    }
    out
}

/// The mark of every door and window: the same for those that are alike.
pub(crate) fn marks(doc: &Document) -> HashMap<ObjectId, String> {
    let mut out = HashMap::new();
    for (_, mark, of) in kinds(doc) {
        out.extend(of.into_iter().map(|id| (id, mark.clone())));
    }
    out
}

/// The mark of every door and window, and in words what one with it is.
pub(crate) fn types(doc: &Document) -> HashMap<ObjectId, (String, String)> {
    let mut out = HashMap::new();
    let say = kreate_io::sheet::Labels::default();
    for (kind, mark, of) in kinds(doc) {
        let [w, h] = kind.size;
        // i18n-exempt: what other software is told
        let mut about = format!("{}, {w} x {h}", say.say(&kind.style));
        if !kind.glazing.is_empty() {
            about += &format!(", {} glazing", say.say(&kind.glazing));
        }
        out.extend(of.into_iter().map(|id| (id, (mark.clone(), about.clone()))));
    }
    out
}

/// How much ground a roof covers, and how much of it there is, up its
/// slopes, where it is drawn so many times as large.
pub(crate) fn roof_areas(p: &AddRoofParams, scale: DVec3) -> (f64, f64) {
    let wide = p.width + p.overhang * 2.0;
    let plan = wide * (p.length + p.overhang * 2.0) * scale.x * scale.y;
    let run = if p.kind == 2 { p.width } else { p.width * 0.5 };
    let slope = if p.kind == 3 { 0.0 } else { p.rise };
    let steep = DVec2::new(run * scale.x, slope * scale.z).length();
    (plan, plan * steep / (run * scale.x).max(1e-6))
}

/// What writes the numbers of a table.
struct Writer<'a> {
    doc: &'a Document,
    one: f64,
    unit: String,
}

fn head(words: &str) -> Head {
    Head {
        words: words.into(),
        number: false,
    }
}

fn number(words: &str) -> Head {
    Head {
        words: words.into(),
        number: true,
    }
}

fn row(kind: RowKind, cells: Vec<String>) -> TableRow {
    TableRow { kind, cells }
}

/// Square metres, cubic metres, and metres where they are added up.
fn two(v: f64) -> String {
    format!("{v:.2}")
}

fn kilograms(v: Option<f64>) -> String {
    match v {
        Some(v) if v >= 100.0 => format!("{v:.0}"),
        Some(v) => format!("{v:.1}"),
        None => "-".into(),
    }
}

impl Writer<'_> {
    /// A length in the document's unit, from millimetres.
    fn long(&self, mm: i64) -> String {
        let places = if self.one < 2e-3 { 0 } else { 3 };
        let v = format!("{:.places$}", mm as f64 * 1e-3 / self.one);
        if places == 0 {
            return v;
        }
        v.trim_end_matches('0').trim_end_matches('.').into()
    }

    fn of_unit(&self, words: &str) -> Head {
        // i18n-exempt: a unit
        number(&format!("{words} ({})", self.unit))
    }

    /// The names of the storeys some things are in, and how many in each.
    fn storeys(&self, levels: &[f64]) -> String {
        let storeys = &self.doc.design.storeys;
        let mut counts = vec![0; storeys.len()];
        for z in levels {
            // The foot of what stands on a floor is a little under it, or
            // on it.
            if let Some(i) = self.doc.design.storey_at(*z + 0.05) {
                counts[i] += 1;
            }
        }
        let mut there: Vec<usize> = (0..storeys.len()).filter(|i| counts[*i] > 0).collect();
        there.sort_by(|a, b| storeys[*a].level.total_cmp(&storeys[*b].level));
        let one = there.len() == 1;
        let names = there.iter().map(|i| match one {
            true => storeys[*i].name.clone(),
            // i18n-exempt: a name and a number
            false => format!("{}: {}", storeys[*i].name, counts[*i]),
        });
        names.collect::<Vec<_>>().join(", ")
    }

    fn openings(&self, drawn: &[ObjectId], doors: bool) -> Table {
        let mut heads = vec![
            head("{mark}"),
            head("{type}"),
            self.of_unit("{width}"),
            self.of_unit("{height}"),
            number("{hole}"),
        ];
        if doors {
            heads.push(self.of_unit("{wall}"));
        } else {
            heads.push(self.of_unit("{sill}"));
            heads.push(head("{glazing}"));
        }
        heads.push(number("{count}"));
        heads.push(head("{storey}"));
        let mut rows = Vec::new();
        for (kind, mark, of) in kinds(self.doc) {
            let of: Vec<ObjectId> = of.into_iter().filter(|id| drawn.contains(id)).collect();
            if kind.door != doors || of.is_empty() {
                continue;
            }
            // Each value once, the least first.
            let each = |f: &dyn Fn(ObjectId) -> Option<f64>| {
                let mm = |v: f64| (v * 1e3).round() as i64;
                let mut v: Vec<i64> = of.iter().filter_map(|id| f(*id).map(mm)).collect();
                v.sort_unstable();
                v.dedup();
                let v: Vec<String> = v.into_iter().map(|v| self.long(v)).collect();
                if v.is_empty() {
                    "-".to_string()
                } else {
                    v.join(", ")
                }
            };
            let wall = |id: ObjectId| standing(self.doc, self.doc.object(id)?.parent?);
            let foot = |id: ObjectId| {
                let place = self.doc.world_transform(id);
                let (lo, _) = arch::opening(self.doc.mesh(self.doc.object(id)?.mesh()?)?)?;
                Some(place.transform_point3(DVec3::Z * f64::from(lo.z)).z)
            };
            let level = |id: ObjectId| {
                let storey = || {
                    let i = self.doc.design.storey_at(foot(id)?)?;
                    Some(self.doc.design.storeys[i].level)
                };
                wall(id).map(|w| w.z[0]).or_else(storey)
            };
            let mut cells = vec![
                mark,
                kind.style.clone(),
                self.long(kind.size[0]),
                self.long(kind.size[1]),
                format!("{} × {}", self.long(kind.hole[0]), self.long(kind.hole[1])),
            ];
            if doors {
                cells.push(each(&|id| wall(id).map(|w| w.thickness)));
            } else {
                cells.push(each(&|id| {
                    Some(foot(id)? - level(id).unwrap_or(0.0)).map(|v| v.max(0.0))
                }));
                cells.push(kind.glazing.clone());
            }
            cells.push(of.len().to_string());
            let levels: Vec<f64> = of.iter().filter_map(|id| level(*id)).collect();
            cells.push(self.storeys(&levels));
            rows.push(row(RowKind::Plain, cells));
        }
        Table {
            kind: if doors {
                TableKind::Doors
            } else {
                TableKind::Windows
            },
            heads,
            rows,
        }
    }

    fn rooms(&self, drawn: &[ObjectId]) -> Table {
        struct Room {
            storey: Option<usize>,
            name: String,
            /// Inside, to the middle of the walls, round it, its walls, its
            /// height and the air in it.
            of: [f64; 6],
        }
        let mut rooms: Vec<Room> = Vec::new();
        for id in drawn {
            let Some(call) = line_of(self.doc, *id).filter(|c| c.op_id == "object.add_room") else {
                continue;
            };
            let p = AddRoomParams::from_map(&call.params);
            let scale = scale_of(self.doc, *id);
            let (Some(q), Some(o)) = (quantities(self.doc, *id), self.doc.object(*id)) else {
                continue;
            };
            let middle = arch::offset_outline(&p.inside(), p.thickness as f32 * 0.5);
            let middle = middle.map_or(0.0, |(_, m)| f64::from(arch::signed_area(&m)).abs());
            let z = self.doc.world_transform(*id).translation.z;
            rooms.push(Room {
                storey: self.doc.design.storey_at(z + 0.05),
                name: o.name.clone(),
                of: [
                    q.floor.unwrap_or(0.0),
                    middle * scale.x * scale.y,
                    q.run,
                    q.wall,
                    p.height * scale.z,
                    q.volume.unwrap_or(0.0),
                ],
            });
        }
        let storeys = &self.doc.design.storeys;
        let level = |r: &Room| r.storey.map_or(0.0, |s| storeys[s].level);
        rooms.sort_by(|a, b| level(a).total_cmp(&level(b)));
        let sum = |of: &[&Room]| {
            let of = |i: usize| of.iter().map(|r| r.of[i]).sum::<f64>();
            [of(0), of(1), of(2), of(3), of(5)]
        };
        let total = |name: String, of: &[&Room]| {
            let [floor, middle, _, wall, volume] = sum(of);
            let cells = vec![
                "{total}".into(),
                name,
                two(floor),
                two(middle),
                String::new(),
                two(wall),
                String::new(),
                two(volume),
            ];
            row(RowKind::Total, cells)
        };
        let mut rows = Vec::new();
        let mut at = 0;
        while at < rooms.len() {
            let same = rooms[at..]
                .iter()
                .take_while(|r| r.storey == rooms[at].storey)
                .count();
            let of: Vec<&Room> = rooms[at..at + same].iter().collect();
            let name = of[0]
                .storey
                .map_or(String::new(), |s| storeys[s].name.clone());
            for r in &of {
                let [floor, middle, round, wall, height, volume] = r.of;
                rows.push(row(
                    RowKind::Plain,
                    vec![
                        name.clone(),
                        r.name.clone(),
                        two(floor),
                        two(middle),
                        two(round),
                        two(wall),
                        self.long((height * 1e3).round() as i64),
                        two(volume),
                    ],
                ));
            }
            if same < rooms.len() {
                rows.push(total(name, &of));
            }
            at += same;
        }
        if rooms.len() > 1 {
            rows.push(total(String::new(), &rooms.iter().collect::<Vec<_>>()));
        }
        Table {
            kind: TableKind::Rooms,
            heads: vec![
                head("{storey}"),
                head("{room}"),
                number("{floor-area} (m²)"),
                number("{middle-area} (m²)"),
                number("{round} (m)"),
                number("{wall-area} (m²)"),
                self.of_unit("{height}"),
                number("{volume} (m³)"),
            ],
            rows,
        }
    }

    fn walls(&self, drawn: &[ObjectId], cache: &mut ModifierCache, ctx: &EvalCtx) -> Table {
        struct Sort {
            layers: Vec<layers::Layer>,
            thick: i64,
            name: String,
            much: Much,
        }
        let mut sorts: Vec<Sort> = Vec::new();
        for id in drawn {
            let Some(call) = line_of(self.doc, *id) else {
                continue;
            };
            let Some((mut much, thickness)) = wall_of(self.doc, *id) else {
                continue;
            };
            let text = words(&call, "layers");
            let made = layers::read(&text).unwrap_or_default();
            if made.is_empty() {
                much.mass = weight(self.doc, *id, cache, ctx).1;
            } else {
                let heavy: f64 = made.iter().map(|l| l.thick * l.density()).sum();
                much.mass = Some(heavy * much.area);
                much.volume = made.iter().map(|l| l.thick).sum::<f64>() * much.area;
            }
            let thick = (thickness * 1e3).round() as i64;
            let old = sorts
                .iter_mut()
                .find(|s| s.thick == thick && s.layers == made);
            if let Some(s) = old {
                s.much.add(&much);
                continue;
            }
            let name = if made.is_empty() {
                // i18n-exempt: a thickness
                format!("{{plain}} {}", self.long(thick))
            } else {
                layers::type_name(&text)
            };
            sorts.push(Sort {
                layers: made,
                thick,
                name,
                much,
            });
        }
        let mut rows = Vec::new();
        for s in &sorts {
            rows.push(row(
                RowKind::Plain,
                vec![
                    s.name.clone(),
                    self.long(s.thick),
                    two(s.much.length),
                    two(s.much.area),
                    two(s.much.volume),
                    kilograms(s.much.mass),
                ],
            ));
            for l in &s.layers {
                let volume = l.thick * s.much.area;
                rows.push(row(
                    RowKind::Part,
                    vec![
                        l.name.clone(),
                        self.long((l.thick * 1e3).round() as i64),
                        String::new(),
                        two(s.much.area),
                        two(volume),
                        match l.is_air() {
                            true => String::new(),
                            false => kilograms(Some(volume * l.density())),
                        },
                    ],
                ));
            }
        }
        Table {
            kind: TableKind::Walls,
            heads: vec![
                head("{type}"),
                self.of_unit("{thickness}"),
                number("{length} (m)"),
                number("{area} (m²)"),
                number("{volume} (m³)"),
                number("{weight} (kg)"),
            ],
            rows,
        }
    }

    fn amounts(&self, drawn: &[ObjectId], cache: &mut ModifierCache, ctx: &EvalCtx) -> Table {
        let mut sums: Vec<(String, u32, Much)> = Vec::new();
        let mut add =
            |name: String, n: u32, much: Much| match sums.iter_mut().find(|(of, ..)| *of == name) {
                Some((_, count, sum)) => {
                    *count += n;
                    sum.add(&much);
                }
                None => sums.push((name, n, much)),
            };
        // The bare rooms' floors and walls, for what covers them.
        let mut faces: [f64; 3] = [0.0; 3];
        let mut rooms = 0;
        for id in drawn {
            let Some(call) = line_of(self.doc, *id) else {
                continue;
            };
            let scale = scale_of(self.doc, *id);
            let (volume, mass) = weight(self.doc, *id, cache, ctx);
            let much = Much {
                volume,
                mass,
                ..Much::default()
            };
            let long = |x: f64, z: f64| DVec2::new(x * scale.x, z * scale.z).length();
            match call.op_id {
                "object.add_wall" | "object.add_room" => {
                    let Some((of, _)) = wall_of(self.doc, *id) else {
                        continue;
                    };
                    let layers = layers::read(&words(&call, "layers")).unwrap_or_default();
                    let mass = if layers.is_empty() {
                        mass
                    } else {
                        let heavy: f64 = layers.iter().map(|l| l.thick * l.density()).sum();
                        Some(heavy * of.area)
                    };
                    add("{of-walls}".into(), 1, Much { volume, mass, ..of });
                    let Some(q) = quantities(self.doc, *id) else {
                        continue;
                    };
                    faces[2] += q.skirting.unwrap_or(0.0);
                    if let Some(floor) = q.floor {
                        rooms += 1;
                        faces[0] += floor;
                        faces[1] += q.wall;
                    }
                }
                "object.add_door" | "object.add_window" => {
                    let door = call.op_id == "object.add_door";
                    let hole = hole_of(self.doc, *id).map(|(lo, hi)| hi - lo);
                    let area = hole.map_or(0.0, |s| s.x * s.z);
                    let name = if door { "{of-doors}" } else { "{of-windows}" };
                    add(name.into(), 1, Much { area, ..much });
                }
                "object.add_curtain_wall" => {
                    let p = AddCurtainWallParams::from_map(&call.params);
                    let length = p.length * scale.x;
                    let area = length * p.height * scale.z;
                    let of = Much {
                        length,
                        area,
                        ..much
                    };
                    add("{of-curtain-walls}".into(), 1, of);
                }
                "object.add_slab" => {
                    let p = AddSlabParams::from_map(&call.params);
                    // Less the holes the stairs come up through.
                    let area = volume / (p.thickness * scale.z).max(1e-6);
                    add("{of-slabs}".into(), 1, Much { area, ..much });
                }
                "object.add_roof" => {
                    let p = AddRoofParams::from_map(&call.params);
                    let covers = ["{tiles}", "{slates}", "{metal}", "{plain}"];
                    let covers = covers[(p.covering as usize).min(3)];
                    let (_, area) = roof_areas(&p, scale);
                    let of = Much { area, ..much };
                    add(format!("{{of-roofs}}, {covers}"), 1, of);
                }
                "object.add_stairs" => add("{of-stairs}".into(), 1, much),
                "object.add_column" => {
                    let p = AddColumnParams::from_map(&call.params);
                    let length = p.height * scale.z;
                    add("{of-columns}".into(), 1, Much { length, ..much });
                }
                "object.add_railing" => {
                    let p = AddRailingParams::from_map(&call.params);
                    let length = long(p.length, p.rise);
                    add("{of-railings}".into(), 1, Much { length, ..much });
                }
                _ => {}
            }
        }
        // In the order a building goes up in.
        let order = [
            "{of-walls}",
            "{of-curtain-walls}",
            "{of-columns}",
            "{of-slabs}",
            "{of-stairs}",
            "{of-railings}",
            "{of-roofs}",
            "{of-doors}",
            "{of-windows}",
        ];
        sums.sort_by_key(|(name, ..)| order.iter().position(|o| name.starts_with(o)));
        let mut rows: Vec<TableRow> = Vec::new();
        for (name, n, much) in &sums {
            let some = |v: f64| if v > 0.0 { two(v) } else { String::new() };
            rows.push(row(
                RowKind::Plain,
                vec![
                    name.clone(),
                    n.to_string(),
                    some(much.length),
                    some(much.area),
                    some(much.volume),
                    kilograms(much.mass),
                ],
            ));
        }
        let mut face = |name: &str, n: usize, length: f64, area: f64| {
            if length + area > 0.0 {
                let cell = |v: f64| if v > 0.0 { two(v) } else { String::new() };
                let count = if n > 0 { n.to_string() } else { String::new() };
                let none = String::new;
                rows.push(row(
                    RowKind::Plain,
                    vec![name.into(), count, cell(length), cell(area), none(), none()],
                ));
            }
        };
        face("{of-floors}", rooms, 0.0, faces[0]);
        face("{of-wall-faces}", rooms, 0.0, faces[1]);
        face("{of-skirting}", 0, faces[2], 0.0);
        Table {
            kind: TableKind::Quantities,
            heads: vec![
                head("{element}"),
                number("{count}"),
                number("{length} (m)"),
                number("{area} (m²)"),
                number("{volume} (m³)"),
                number("{weight} (kg)"),
            ],
            rows,
        }
    }
}

/// How much there is of something: metres, square metres, cubic metres, and
/// kilograms where that is known of all of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Much {
    pub length: f64,
    pub area: f64,
    pub volume: f64,
    pub mass: Option<f64>,
}

impl Much {
    fn add(&mut self, o: &Much) {
        self.length += o.length;
        self.area += o.area;
        self.volume += o.volume;
        self.mass = self.mass.zip(o.mass).map(|(a, b)| a + b);
    }
}

/// A wall along its middle, less its doors and windows, and its thickness;
/// `None` for what is no wall.
pub(crate) fn wall_of(doc: &Document, id: ObjectId) -> Option<(Much, f64)> {
    let w = standing(doc, id)?;
    let q = quantities(doc, id)?;
    let length: f64 = w.middle.iter().map(|s| s.length()).sum();
    let area = (length * (w.z[1] - w.z[0]) - q.openings).max(0.0);
    let much = Much {
        length,
        area,
        volume: area * w.thickness,
        mass: None,
    };
    Some((much, w.thickness))
}

fn weight(
    doc: &Document,
    id: ObjectId,
    cache: &mut ModifierCache,
    ctx: &EvalCtx,
) -> (f64, Option<f64>) {
    let Some(mesh) = cache.evaluated(doc, id, ctx) else {
        return (0.0, None);
    };
    let w = doc.weight_of(id, &mesh, &doc.world_transform(id));
    (w.volume, w.mass)
}

/// These tables of the objects a sheet draws.
pub(crate) fn tables(
    doc: &Document,
    kinds: &[TableKind],
    drawn: &[ObjectId],
    cache: &mut ModifierCache,
    ctx: &EvalCtx,
) -> Vec<Table> {
    let unit = doc.design.length_unit;
    let w = Writer {
        doc,
        one: unit.metres(),
        unit: unit.symbol().into(),
    };
    let mut make = |kind: &TableKind| match kind {
        TableKind::Doors => w.openings(drawn, true),
        TableKind::Windows => w.openings(drawn, false),
        TableKind::Rooms => w.rooms(drawn),
        TableKind::Walls => w.walls(drawn, cache, ctx),
        TableKind::Quantities => w.amounts(drawn, cache, ctx),
    };
    kinds.iter().map(&mut make).collect()
}

#[cfg(test)]
mod tests {
    use kreate_io::sheet::{compose, Labels, Page};
    use kreate_scene::drawing::EntityKind;

    use super::*;
    use crate::history::History;
    use crate::operator::Context;
    use crate::sheets::Stuff;
    use crate::OperatorRegistry;

    const HOUSE: &[(&str, &str)] = &[
        (
            "Kitchen",
            "object.add_room(width=5, length=4, height=2.6, \
             layers='Render 10, Insulation 100, Concrete 180, Plaster 10', skirting=0.1)",
        ),
        (
            "Front Door",
            "object.add_door(width=0.9, height=2.1, in_wall=True)",
        ),
        (
            "Hall",
            "object.add_room(width=3, length=4, height=2.6, thickness=0.2, location=(10, 0, 0))",
        ),
        (
            "Back Door",
            "object.add_door(width=0.9, height=2.1, in_wall=True, location=(10, -2, 0))",
        ),
        (
            "Window",
            "object.add_window(width=1.2, height=1.2, sill_height=0.9, location=(20, 0, 0))",
        ),
        (
            "Bedroom",
            "object.add_room(width=5, length=4, height=2.4, thickness=0.2, location=(0, 0, 2.9))",
        ),
        (
            "Glass",
            "object.add_curtain_wall(length=4, height=2.5, location=(0, 9, 0))",
        ),
        (
            "Slab",
            "object.add_slab(width=5, length=4, thickness=0.2, location=(30, 0, 0))",
        ),
        ("", "building.storeys_find()"),
    ];

    fn site(more: &[(&str, &str)]) -> Document {
        let mut r = OperatorRegistry::new();
        crate::register_builtin(&mut r);
        let (mut h, mut d) = (History::new(), Document::new());
        d.design.length_unit = kreate_scene::design::LengthUnit::Millimetres;
        for (name, line) in HOUSE.iter().chain(more) {
            let line = format!("kreate.ops.{line}");
            let call = crate::script::parse_call(&r, &line).expect(&line);
            h.dispatch(&r, &mut d, &Context::default(), call.op_id, &call.params)
                .unwrap_or_else(|e| panic!("{line}: {e:?}"));
            if !name.is_empty() {
                let id = d.selection.active.expect("something new");
                d.object_mut(id).expect("there").name = (*name).into();
            }
        }
        d
    }

    fn table(d: &Document, kind: TableKind) -> Vec<Vec<String>> {
        let all: Vec<ObjectId> = d.objects().map(|(id, _)| id).collect();
        let mut cache = ModifierCache::new();
        let made = tables(d, &[kind], &all, &mut cache, &EvalCtx::still());
        made[0].read(&Labels::default())
    }

    #[test]
    fn doors_that_are_alike_are_one_row() {
        let d = site(&[]);
        let t = table(&d, TableKind::Doors);
        assert_eq!(t.len(), 2, "{t:?}");
        assert_eq!(t[0][2], "WIDTH (mm)");
        assert_eq!(t[1][0], "D1");
        assert_eq!(&t[1][2..4], ["900", "2100"]);
        assert_eq!(t[1][5], "200, 300", "the walls they are in");
        assert_eq!(&t[1][6..], ["2", "1F"]);
        let w = table(&d, TableKind::Windows);
        assert_eq!(w[1][0], "W1");
        assert_eq!(&w[1][2..4], ["1200", "1200"]);
        assert_eq!(w[1][5], "900", "{w:?}");
        // One made wider is another kind.
        let other = [(
            "",
            "object.add_door(width=1, height=2.1, location=(40, 0, 0))",
        )];
        let t = table(&site(&other), TableKind::Doors);
        assert_eq!((t[1][0].as_str(), t[2][0].as_str()), ("D1", "D2"));
    }

    #[test]
    fn rooms_are_added_up_by_storey() {
        let t = table(&site(&[]), TableKind::Rooms);
        let of = |name: &str| {
            t.iter()
                .find(|r| r[1] == name)
                .unwrap_or_else(|| panic!("{t:?}"))
        };
        assert_eq!(of("Kitchen")[2], "20.00");
        // To the middle of walls 300 thick.
        assert_eq!(of("Kitchen")[3], format!("{:.2}", 5.3 * 4.3));
        assert_eq!(of("Kitchen")[4], "18.00");
        assert_eq!(of("Bedroom")[0], "2F");
        let totals: Vec<&Vec<String>> = t.iter().filter(|r| r[0] == "TOTAL").collect();
        assert_eq!(totals.len(), 3, "{t:?}");
        assert_eq!(totals[0][2], "32.00");
        assert_eq!(totals[2][2], "52.00");
    }

    #[test]
    fn walls_are_told_by_their_layers() {
        let t = table(&site(&[]), TableKind::Walls);
        let first = &t[1];
        assert_eq!(first[1], "300", "{t:?}");
        let concrete = t.iter().find(|r| r[0] == "Concrete").expect("a layer");
        assert_eq!(concrete[1], "180");
        // Round the middle, 19.2 m, 2.6 m high, less the door's hole.
        let area: f64 = first[3].parse().unwrap();
        let hole = 1.02 * 2.16;
        assert!((area - (19.2 * 2.6 - hole)).abs() < 0.06, "{area}");
        let volume: f64 = concrete[4].parse().unwrap();
        assert!((volume - area * 0.18).abs() < 0.01, "{volume}");
        assert!(t.iter().any(|r| r[0] == "Plain 200"), "{t:?}");
    }

    #[test]
    fn everything_is_counted() {
        let t = table(&site(&[]), TableKind::Quantities);
        let of = |name: &str| {
            t.iter()
                .find(|r| r[0] == name)
                .unwrap_or_else(|| panic!("{t:?}"))
        };
        assert_eq!(of("Doors")[1], "2");
        assert_eq!(of("Curtain walls")[2..4], ["4.00", "10.00"]);
        assert_eq!(of("Floors of rooms")[3], "52.00");
        assert_eq!(of("Walls")[1], "3");
        // The one, and those under the rooms, as far as their walls go.
        let slab = of("Floor slabs");
        let area = 20.0 + 5.6 * 4.6 + 3.4 * 4.4 + 5.4 * 4.4;
        assert_eq!(slab[3], format!("{area:.2}"));
        assert_eq!(slab[4], format!("{:.2}", area * 0.2));
        assert!(!slab[5].starts_with('-'), "{slab:?}");
    }

    fn page(d: &Document, name: usize) -> Page {
        let sheet = &d.design.sheets[name];
        let mut cache = ModifierCache::new();
        let stuff = Stuff::of(d, sheet, &mut cache, &EvalCtx::still());
        stuff.with_job(&Labels::default(), |job| compose(sheet, job))
    }

    fn told(p: &Page) -> Vec<String> {
        let all = p.drawing.entities.iter();
        all.filter_map(|e| match &e.kind {
            EntityKind::Text(t) => Some(t.content.clone()),
            _ => None,
        })
        .collect()
    }

    /// The marks are on the plans when there is a table to look them up in,
    /// and only then.
    #[test]
    fn a_table_on_a_sheet_marks_the_plans() {
        let d = site(&[("", "sheet.new(views='plan 1F', paper='A2')")]);
        assert!(!told(&page(&d, 0)).iter().any(|w| w == "D1"));
        let d = site(&[
            ("", "sheet.new(views='plan 1F', paper='A2')"),
            (
                "",
                "sheet.new(views='doors, rooms, quantities', paper='A3')",
            ),
        ]);
        let plan = told(&page(&d, 0));
        assert_eq!(plan.iter().filter(|w| *w == "D1").count(), 2, "{plan:?}");
        let p = page(&d, 1);
        let words = told(&p);
        for w in [
            "DOOR SCHEDULE",
            "ROOM SCHEDULE",
            "Kitchen",
            "QUANTITIES",
            "D1",
        ] {
            assert!(words.iter().any(|t| t == w), "no {w:?} in {words:?}");
        }
        assert_eq!(p.views.len(), 3);
        for (i, a) in p.views.iter().enumerate() {
            assert!(a.lo.cmpge(DVec2::new(20.0, 10.0)).all(), "{a:?}");
            assert!(
                a.hi.x <= p.width_mm - 10.0 && a.hi.y <= p.height_mm - 10.0,
                "{a:?}"
            );
            assert_eq!(a.scale, 1.0);
            for b in &p.views[i + 1..] {
                let over = a.hi.min(b.hi) - a.lo.max(b.lo);
                assert!(over.min_element() <= 0.0, "{a:?} {b:?}");
            }
        }
    }

    /// All the tables on one sheet are on the paper, whatever its size: clear
    /// of each other and of the title block.
    #[test]
    fn every_table_stays_on_the_paper() {
        for paper in ["A4", "A3", "A2"] {
            let line = format!(
                "sheet.new(views='doors, windows, rooms, walls, quantities', paper='{paper}')"
            );
            let d = site(&[("", &line)]);
            let p = page(&d, 0);
            assert_eq!(p.views.len(), 5, "{paper}");
            let title = DVec2::new(p.width_mm - 10.0 - 180.0, 10.0 + 40.0);
            for (i, a) in p.views.iter().enumerate() {
                assert!(a.lo.cmpge(DVec2::new(20.0, 10.0)).all(), "{paper}: {a:?}");
                let hi = DVec2::new(p.width_mm, p.height_mm) - 10.0;
                assert!(a.hi.cmple(hi).all(), "{paper}: {a:?}");
                assert!(a.hi.x <= title.x || a.lo.y >= title.y, "{paper}: {a:?}");
                for b in &p.views[i + 1..] {
                    let over = a.hi.min(b.hi) - a.lo.max(b.lo);
                    assert!(over.min_element() <= 0.0, "{paper}: {a:?} {b:?}");
                }
            }
        }
    }
}
