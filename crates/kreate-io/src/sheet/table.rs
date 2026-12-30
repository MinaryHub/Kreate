//! Tables on a sheet: the doors, the windows, the rooms, what the walls are
//! built of and how much there is of everything. What they say is told with
//! the job ([`super::Job::tables`]); here they are laid out and ruled.
//!
//! Their words are asked for by a name in braces, `{width}`, and are put in
//! the reader's language when they are drawn ([`super::Labels::say`]).

use std::ops::Range;

use kreate_geom2d::DVec2;
use kreate_scene::drawing::TextAlign;
use kreate_scene::sheet::TableKind;

use super::pen::{width, Layers, Pen};
use super::{Labels, TEXT};

/// The words tables are made with, by name, and how they are in English.
pub const WORDS: [(&str, &str); 73] = [
    ("doors", "DOOR SCHEDULE"),
    ("windows", "WINDOW SCHEDULE"),
    ("rooms", "ROOM SCHEDULE"),
    ("walls", "WALL TYPES"),
    ("quantities", "QUANTITIES"),
    ("mark", "MARK"),
    ("type", "TYPE"),
    ("width", "WIDTH"),
    ("height", "HEIGHT"),
    ("hole", "OPENING"),
    ("wall", "WALL"),
    ("sill", "SILL"),
    ("glazing", "GLAZING"),
    ("count", "QTY"),
    ("storey", "STOREY"),
    ("room", "ROOM"),
    ("floor-area", "FLOOR AREA"),
    ("middle-area", "AREA TO WALL MIDDLES"),
    ("round", "PERIMETER"),
    ("wall-area", "WALL AREA"),
    ("volume", "VOLUME"),
    ("total", "TOTAL"),
    ("thickness", "THICKNESS"),
    ("length", "LENGTH"),
    ("area", "AREA"),
    ("weight", "WEIGHT"),
    ("element", "ELEMENT"),
    ("hinged", "Hinged"),
    ("double", "Double"),
    ("sliding", "Sliding"),
    ("panelled", "panelled"),
    ("flush", "flush"),
    ("glazed", "glazed"),
    ("half-glazed", "half glazed"),
    ("louvred", "louvred"),
    ("fixed", "Fixed"),
    ("casement", "Casement"),
    ("sliding-window", "Sliding"),
    ("awning", "Awning"),
    ("hung", "Sash"),
    ("sashes", "sashes"),
    ("plain", "Plain"),
    ("of-walls", "Walls"),
    ("of-doors", "Doors"),
    ("of-windows", "Windows"),
    ("of-curtain-walls", "Curtain walls"),
    ("of-slabs", "Floor slabs"),
    ("of-roofs", "Roofs"),
    ("of-stairs", "Stairs"),
    ("of-columns", "Columns"),
    ("of-railings", "Railings"),
    ("of-floors", "Floors of rooms"),
    ("of-wall-faces", "Walls inside rooms"),
    ("of-ceilings", "Ceilings"),
    ("of-skirting", "Skirting"),
    ("of-other", "Other"),
    ("none", "None"),
    ("single", "single"),
    ("double-glass", "double"),
    ("triple", "triple"),
    ("gable", "gable"),
    ("hip", "hip"),
    ("shed", "shed"),
    ("flat", "flat"),
    ("tiles", "tiles"),
    ("slates", "slates"),
    ("metal", "metal"),
    ("straight", "straight"),
    ("l", "L-shaped"),
    ("u", "U-shaped"),
    ("spiral", "spiral"),
    ("concrete", "concrete"),
    ("steel", "steel"),
];

/// A table, its cells with the names of words in them.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub kind: TableKind,
    pub heads: Vec<Head>,
    pub rows: Vec<TableRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub words: String,
    /// Of numbers, which stand under each other by their last figure.
    pub number: bool,
}

/// What a row is to the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowKind {
    #[default]
    Plain,
    /// A part of the row over it: a layer of a wall.
    Part,
    /// What those over it come to.
    Total,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableRow {
    pub kind: RowKind,
    pub cells: Vec<String>,
}

impl Table {
    /// The table as rows of words, its headings first: for a spreadsheet, or
    /// for one who reads it without looking.
    pub fn read(&self, words: &Labels) -> Vec<Vec<String>> {
        let heads = self.heads.iter().map(|h| words.say(&h.words)).collect();
        let rows = self
            .rows
            .iter()
            .map(|r| r.cells.iter().map(|c| words.say(c)).collect());
        std::iter::once(heads).chain(rows).collect()
    }
}

/// How far a part's name is moved in, in heights of its letters.
const INWARD: f64 = 1.4;
/// Between two pieces of a table that is broken, in millimetres.
const BETWEEN: f64 = 6.0;

/// A table laid out for a sheet, in millimetres of paper.
pub(super) struct Laying {
    pub title: String,
    /// How tall its letters are.
    h: f64,
    heads: Vec<(String, bool)>,
    rows: Vec<(RowKind, Vec<String>)>,
    widths: Vec<f64>,
    /// The rows of each of the pieces it is broken into, side by side.
    pieces: Vec<Range<usize>>,
    pub size: DVec2,
}

impl Laying {
    /// In no more than `room`, broken into pieces and written smaller as it
    /// has to be.
    pub fn of(table: &Table, words: &Labels, height: f64, room: DVec2) -> Laying {
        let title = words.say(&format!("{{{}}}", table.kind.tag()));
        let heads: Vec<(String, bool)> = table
            .heads
            .iter()
            .map(|h| (words.say(&h.words), h.number))
            .collect();
        let mut rows: Vec<(RowKind, Vec<String>)> = table
            .rows
            .iter()
            .map(|r| (r.kind, r.cells.iter().map(|c| words.say(c)).collect()))
            .collect();
        if rows.is_empty() {
            rows.push((RowKind::Plain, vec![words.say("{none}")]));
        }
        let wide: Vec<f64> = heads
            .iter()
            .enumerate()
            .map(|(i, (head, _))| {
                let cells = rows.iter().filter_map(|(kind, cells)| {
                    let inward = if i == 0 && *kind == RowKind::Part {
                        INWARD
                    } else {
                        0.0
                    };
                    Some(width(cells.get(i)?, 1.0) + inward)
                });
                cells.fold(width(head, 1.0), f64::max) + 1.6
            })
            .collect();
        let mut laying = Laying {
            title,
            h: height,
            heads,
            rows,
            widths: Vec::new(),
            pieces: Vec::new(),
            size: DVec2::ZERO,
        };
        loop {
            laying.break_up(&wide, room.y);
            if laying.size.x <= room.x || laying.h < 1.3 {
                return laying;
            }
            laying.h *= 0.92;
        }
    }

    /// How tall its letters are.
    pub fn height(&self) -> f64 {
        self.h
    }

    fn row(&self) -> f64 {
        self.h * 2.4
    }

    fn over(&self) -> f64 {
        TEXT.max(self.h) + 3.0
    }

    fn break_up(&mut self, wide: &[f64], tall: f64) {
        self.widths = wide.iter().map(|w| w * self.h).collect();
        let row = self.row();
        let most = (((tall - self.over()) / row) as usize)
            .saturating_sub(1)
            .max(1);
        self.pieces.clear();
        let mut from = 0;
        while from < self.rows.len() {
            let mut to = (from + most).min(self.rows.len());
            // What belongs to the row over it goes with it.
            let goes_on = |r: usize| self.rows.get(r).is_some_and(|r| r.0 != RowKind::Plain);
            let mut back = to;
            while back > from + 1 && goes_on(back) {
                back -= 1;
            }
            if back > from + most / 2 {
                to = back;
            }
            self.pieces.push(from..to);
            from = to;
        }
        let one: f64 = self.widths.iter().sum();
        let n = self.pieces.len() as f64;
        let deep = self.pieces.iter().map(|p| p.len()).max().unwrap_or(0) + 1;
        self.size = DVec2::new(
            one * n + BETWEEN * (n - 1.0),
            self.over() + deep as f64 * row,
        );
    }

    /// Draws it with its upper left corner at `corner`.
    pub fn draw(&self, pen: &mut Pen, layers: &Layers, corner: DVec2) {
        let row = self.row();
        let base = corner - DVec2::new(0.0, TEXT.max(self.h) + 0.5);
        pen.text(
            layers.text,
            base,
            TEXT.max(self.h),
            &self.title,
            TextAlign::Left,
        );
        let one: f64 = self.widths.iter().sum();
        let top = corner.y - self.over();
        for (k, piece) in self.pieces.iter().enumerate() {
            let left = corner.x + (one + BETWEEN) * k as f64;
            let foot = top - row * (piece.len() + 1) as f64;
            pen.rect(
                layers.border,
                DVec2::new(left, foot),
                DVec2::new(left + one, top),
            );
            let mut x = left;
            for w in &self.widths[..self.widths.len().saturating_sub(1)] {
                x += w;
                pen.line(layers.dim, DVec2::new(x, foot), DVec2::new(x, top));
            }
            let level = |i: usize| top - row * i as f64;
            let across = |pen: &mut Pen, layer, y: f64| {
                pen.line(layer, DVec2::new(left, y), DVec2::new(left + one, y));
            };
            across(pen, layers.border, level(1));
            let heads: Vec<String> = self.heads.iter().map(|(h, _)| h.clone()).collect();
            self.cells(pen, layers, left, level(1), RowKind::Plain, &heads);
            for (i, (kind, cells)) in self.rows[piece.clone()].iter().enumerate() {
                if i > 0 && *kind != RowKind::Part {
                    let total = *kind == RowKind::Total;
                    let layer = if total { layers.text } else { layers.dim };
                    across(pen, layer, level(i + 1));
                }
                self.cells(pen, layers, left, level(i + 2), *kind, cells);
            }
        }
    }

    fn cells(
        &self,
        pen: &mut Pen,
        layers: &Layers,
        left: f64,
        foot: f64,
        kind: RowKind,
        cells: &[String],
    ) {
        let h = self.h;
        let pad = h * 0.8;
        let mut x = left;
        for (i, w) in self.widths.iter().enumerate() {
            let Some(words) = cells.get(i) else { break };
            let base = foot + (self.row() - h) * 0.5;
            let inward = match (i, kind) {
                (0, RowKind::Part) => INWARD * h,
                _ => 0.0,
            };
            let (at, align) = if self.heads[i].1 {
                (x + w - pad, TextAlign::Right)
            } else {
                (x + pad + inward, TextAlign::Left)
            };
            if !words.is_empty() {
                pen.text(layers.text, DVec2::new(at, base), h, words, align);
            }
            x += w;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_put_in_by_name() {
        let mut l = Labels::default();
        assert_eq!(l.say("{width} (mm)"), "WIDTH (mm)");
        assert_eq!(l.say("Room {a} of {width"), "Room {a} of {width");
        assert_eq!(l.say("Brick 102"), "Brick 102");
        l.words.insert("width".into(), "폭".into());
        assert_eq!(l.say("{width}{height}"), "폭HEIGHT");
        let mut names: Vec<&str> = WORDS.iter().map(|(n, _)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), WORDS.len());
        for kind in TableKind::ALL {
            assert_ne!(l.say(&format!("{{{}}}", kind.tag())), kind.tag());
        }
    }

    #[test]
    fn a_long_table_is_broken_and_a_wide_one_written_smaller() {
        let table = Table {
            kind: TableKind::Rooms,
            heads: ["{room}", "{floor-area} (m²)"]
                .iter()
                .enumerate()
                .map(|(i, w)| Head {
                    words: (*w).into(),
                    number: i > 0,
                })
                .collect(),
            rows: (0..100)
                .map(|i| TableRow {
                    kind: RowKind::Plain,
                    cells: vec![format!("Room {i}"), format!("{i}.00")],
                })
                .collect(),
        };
        let room = DVec2::new(380.0, 200.0);
        let l = Laying::of(&table, &Labels::default(), 2.5, room);
        assert!(l.pieces.len() > 1 && l.size.y <= room.y && l.size.x <= room.x);
        assert_eq!(l.pieces.iter().map(|p| p.len()).sum::<usize>(), 100);
        let narrow = Laying::of(&table, &Labels::default(), 2.5, DVec2::new(100.0, 200.0));
        assert!(narrow.h < l.h);
        let none = Table {
            rows: Vec::new(),
            ..table
        };
        assert_eq!(
            Laying::of(&none, &Labels::default(), 2.5, room).rows[0].1,
            ["None"]
        );
    }
}
