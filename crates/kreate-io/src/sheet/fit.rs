//! The views of a sheet put wherever there is room for them.
//!
//! Rows and columns are how a drawing is read, but each is as wide as the
//! widest thing in it: one section, or a table of doors, and everything else
//! was drawn small beside empty paper. Here only what has to be in line is —
//! the views of a part about its front one, the plans and the elevations of
//! a building row by row — and the rest goes into the paper they leave, that
//! beside the title block with it.

use super::*;

/// How tall the letters of a table may be, for it to leave room: its own, and
/// the least two that ISO 3098 has.
const LETTERS: [f64; 3] = [f64::INFINITY, SMALL, 1.8];

/// What may be left about each view, over what it wants for its sizes.
const GAPS: [f64; 5] = [12.0, 8.0, 5.0, 2.0, 0.0];

/// Puts the views wherever there is room for them, when that lets them be
/// drawn larger than `in_rows` — the scale they have in rows and columns, and
/// whether there was room for them. Says at what scale, and leaves them as
/// they are when it is no larger.
pub(super) fn fit(
    laid: &mut [Laid],
    sheet: &Sheet,
    job: &Job,
    frame: (DVec2, DVec2),
    list: &PartsList,
    in_rows: (f64, bool),
) -> Option<f64> {
    let building = job.building.is_some();
    let cells = match building {
        true => vec![None; laid.len()],
        false => cells_about(laid, sheet.projection),
    };
    // A part's views and nothing else have their places.
    let more = laid
        .iter()
        .zip(&cells)
        .any(|(l, cell)| cell.is_none() && (l.is_cut() || l.table.is_some() || l.circle.is_some()));
    if in_rows.1 && !building && !more {
        return None;
    }
    let chosen = sheet.scale.filter(|s| s.is_finite() && *s > 0.0);
    let scales: Vec<f64> = match chosen {
        Some(_) if in_rows.1 => return None,
        Some(s) => vec![s],
        None => SCALES
            .into_iter()
            .filter(|s| standard_scale(*s) == *s)
            .filter(|s| !in_rows.1 || *s > in_rows.0 * (1.0 + 1e-9))
            .collect(),
    };
    let edge = DVec2::splat(4.0);
    let title = DVec2::new(frame.1.x - TITLE_W, frame.0.y);
    let title = (title, title + DVec2::new(TITLE_W, TITLE_H));
    let boxes = list.boxes.iter().map(|b| (b.0, b.1));
    let taken = boxes.chain([title]).map(|(a, b)| (a - edge, b + edge));
    let order = match building {
        true => building_order(laid)
            .into_iter()
            .filter(|i| laid[*i].table.is_none() && laid[*i].side != Side::Iso)
            .collect(),
        false => Vec::new(),
    };
    let mut fitting = Fitting {
        sizes: Vec::new(),
        rooms: rooms(laid, job),
        cells,
        order,
        paper: frame,
        taken: taken.collect(),
        laid,
    };
    // The tables as they are, and written smaller.
    let own = laid.iter().filter_map(|l| Some(l.table.as_ref()?.height()));
    let own = own.fold(0.0, f64::max);
    let room = frame.1 - frame.0 - DVec2::new(12.0, TITLE_H.max(list.height) + 16.0);
    let mut written: Vec<(f64, Vec<DVec2>)> = Vec::new();
    for h in LETTERS.map(|h| h.min(own)) {
        if written.iter().any(|(there, _)| *there <= h) {
            continue;
        }
        let size = |l: &Laid| match h < own {
            true => l.table_at(job, h, room).map_or(l.size() * 1e3, |t| t.size),
            false => l.size() * 1e3,
        };
        written.push((h, laid.iter().map(size).collect()));
    }
    let across = fitting.order.len().max(1);
    for scale in scales {
        for (h, sizes) in &written {
            fitting.sizes.clone_from(sizes);
            if !fitting.could(scale) {
                continue;
            }
            let tries = GAPS.into_iter().flat_map(|gap| {
                (1..=across)
                    .rev()
                    .map(move |across| Try { scale, gap, across })
            });
            let Some(spots) = tries.into_iter().find_map(|of| fitting.put(of)) else {
                continue;
            };
            let about = std::mem::take(&mut fitting.cells);
            for (l, (at, scale)) in laid.iter_mut().zip(spots) {
                if let Some(table) = l.table_at(job, *h, room).filter(|_| *h < own) {
                    l.hi = l.lo + table.size * 1e-3;
                    l.table = Some(table);
                }
                (l.at, l.scale) = (at, scale);
            }
            by_hand(laid, &about);
            return Some(scale);
        }
    }
    None
}

/// The room each view wants, with that for the lines of the sections on it.
fn rooms(laid: &[Laid], job: &Job) -> Vec<Room> {
    let mut rooms: Vec<Room> = laid.iter().map(|l| l.room).collect();
    for l in laid {
        let Some(o) = line_on(laid, l, job.building.is_some()) else {
            continue;
        };
        let (r, out) = (&mut rooms[o], laid[o].out);
        let look = laid[o].side.project(-l.side.basis().0);
        if look.x.abs() > 0.5 {
            // What the view is called goes under the letter.
            let name = match name_of(&laid[o], job).is_empty() {
                true => 0.0,
                false => TEXT + 3.0,
            };
            r.below = r.below.max(out.below + PAST + name);
            r.above = r.above.max(out.above + PAST);
        } else {
            r.left = r.left.max(out.left + PAST);
            r.right = r.right.max(out.right + PAST);
        }
    }
    rooms
}

/// A box of paper, from its lower left corner to its upper right one.
type Box2 = (DVec2, DVec2);

/// What is let go of a coordinate, in millimetres.
const NEAR: f64 = 1e-6;

/// What is kept free between a view's sizes and the ends of the line of a
/// section on it, with its letter.
const PAST: f64 = 8.0;

/// The paper that is free: the largest boxes there are with nothing in them,
/// which lie over each other.
struct Free(Vec<Box2>);

impl Free {
    fn take(&mut self, lo: DVec2, hi: DVec2) {
        let mut left: Vec<Box2> = Vec::with_capacity(self.0.len() + 4);
        for (a, b) in self.0.drain(..) {
            let apart = lo.x >= b.x - NEAR
                || hi.x <= a.x + NEAR
                || lo.y >= b.y - NEAR
                || hi.y <= a.y + NEAR;
            if apart {
                left.push((a, b));
                continue;
            }
            for (a, b) in [
                (a, DVec2::new(lo.x, b.y)),
                (DVec2::new(hi.x, a.y), b),
                (a, DVec2::new(b.x, lo.y)),
                (DVec2::new(a.x, hi.y), b),
            ] {
                if b.x - a.x > NEAR && b.y - a.y > NEAR {
                    left.push((a, b));
                }
            }
        }
        // One within another says nothing more; of two alike the first stays.
        let within = |i: usize, j: usize| {
            let ((a, b), (c, d)) = (left[i], left[j]);
            a.cmpge(c - NEAR).all() && b.cmple(d + NEAR).all()
        };
        self.0 = (0..left.len())
            .filter(|i| {
                !(0..left.len()).any(|j| j != *i && within(*i, j) && (j < *i || !within(j, *i)))
            })
            .map(|i| left[i])
            .collect();
    }

    /// Whether all of a box is free.
    fn has(&self, lo: DVec2, hi: DVec2) -> bool {
        let within = |(a, b): &Box2| lo.cmpge(*a - NEAR).all() && hi.cmple(*b + NEAR).all();
        self.0.iter().any(within)
    }

    /// The lower left corner of a box of this size put as high as it goes,
    /// and there as far to the left; over, under or beside where it is to be
    /// `in_line` with something, if it can be.
    fn place(&self, size: DVec2, in_line: Option<DVec2>) -> Option<DVec2> {
        let corners = |(a, b): &Box2| {
            let (least, most) = (*a, *b - size);
            let corner = DVec2::new(least.x, most.y);
            let to = in_line.unwrap_or(corner).clamp(least, most.max(least));
            let with = |k: usize| in_line.is_some_and(|to_be| (to_be[k] - to[k]).abs() < NEAR);
            [
                (false, corner),
                (with(0), DVec2::new(to.x, corner.y)),
                (with(1), DVec2::new(corner.x, to.y)),
            ]
        };
        let better = |(p, a): &(bool, DVec2), (q, b): &(bool, DVec2)| {
            let higher = a.y.total_cmp(&b.y);
            p.cmp(q).then(higher).then(b.x.total_cmp(&a.x))
        };
        self.0
            .iter()
            .filter(|(a, b)| (*b - *a).cmpge(size - NEAR).all())
            .flat_map(corners)
            .max_by(better)
            .map(|(_, at)| at)
    }
}

/// What is tried: how large it is all drawn, how much is left about each
/// view, and how many of a building's go beside each other.
#[derive(Clone, Copy)]
struct Try {
    scale: f64,
    gap: f64,
    across: usize,
}

/// Where a view goes: its middle, and its scale.
type Spot = (DVec2, f64);

struct Fitting<'a> {
    laid: &'a [Laid<'a>],
    /// How large each is at full size, a table at its own.
    sizes: Vec<DVec2>,
    rooms: Vec<Room>,
    /// The cells of those about the front, and the order of a building's.
    cells: Vec<Option<(i32, i32)>>,
    order: Vec<usize>,
    paper: Box2,
    taken: Vec<Box2>,
}

impl Fitting<'_> {
    /// Whether there is as much paper as all of it takes, wherever it goes.
    fn could(&self, scale: f64) -> bool {
        let much = |i: usize| {
            let least = match self.laid[i].side {
                Side::Iso if self.laid[i].table.is_none() => 0.39,
                _ => 1.0,
            };
            let size = self.sizes[i] * self.laid[i].own_scale().unwrap_or(scale * least);
            let r = self.room(i, 0.0);
            (size.x + r.left + r.right) * (size.y + r.below + r.above)
        };
        let paper = (self.paper.1 - self.paper.0).element_product();
        (0..self.laid.len()).map(much).sum::<f64>() <= paper
    }

    fn free(&self) -> Free {
        let mut free = Free(vec![self.paper]);
        for (lo, hi) in &self.taken {
            free.take(*lo, *hi);
        }
        free
    }

    fn scale_of(&self, i: usize, scale: f64) -> f64 {
        self.laid[i].own_scale().unwrap_or(scale)
    }

    fn room(&self, i: usize, gap: f64) -> Room {
        let r = self.rooms[i];
        Room {
            left: r.left + gap,
            right: r.right + gap,
            below: r.below + gap,
            above: r.above + gap,
        }
    }

    /// The box a view wants with its middle at `at`.
    fn about(&self, i: usize, (at, scale): Spot, gap: f64) -> Box2 {
        let (half, r) = (self.sizes[i] * scale * 0.5, self.room(i, gap));
        (
            at - half - DVec2::new(r.left, r.below),
            at + half + DVec2::new(r.right, r.above),
        )
    }

    /// Where it all goes, if there is room for it.
    fn put(&self, of: Try) -> Option<Vec<Spot>> {
        let mut free = self.free();
        let mut spots: Vec<Option<Spot>> = vec![None; self.laid.len()];
        if self.order.is_empty() {
            self.about_the_front(of, &free, &mut spots)?;
        } else {
            self.row_by_row(of, &free, &mut spots)?;
        }
        for (i, spot) in spots.iter().enumerate() {
            if let Some(spot) = spot {
                let (lo, hi) = self.about(i, *spot, of.gap);
                free.take(lo, hi);
            }
        }
        // What is as large as it is, the largest first; then what may be
        // drawn smaller; and the details last, which are of the others.
        let mut rest: Vec<usize> = (0..self.laid.len())
            .filter(|i| spots[*i].is_none())
            .collect();
        let rank = |i: usize| {
            let l = &self.laid[i];
            match (l.circle.is_some(), l.is_cut() || l.table.is_some()) {
                (true, _) => 2,
                (_, false) => 1,
                _ => 0,
            }
        };
        let much = |i: usize| self.sizes[i].element_product();
        rest.sort_by(|a, b| {
            let larger = match rank(*a) {
                2 => std::cmp::Ordering::Equal,
                _ => much(*b).total_cmp(&much(*a)),
            };
            rank(*a).cmp(&rank(*b)).then(larger)
        });
        for i in rest {
            // A section goes in line with the view from the same side.
            let same = |j: &usize| {
                let (l, o) = (&self.laid[i], &self.laid[*j]);
                l.is_cut() && o.side == l.side && o.circle.is_none() && o.table.is_none()
            };
            let with = (0..spots.len())
                .filter(same)
                .find_map(|j| Some(spots[j]?.0));
            let scales = self.may_be(i, of.scale, &spots);
            let spot = scales.into_iter().find_map(|scale| {
                let (lo, hi) = self.about(i, (DVec2::ZERO, scale), of.gap);
                Some((free.place(hi - lo, with.map(|at| at + lo))? - lo, scale))
            })?;
            let (lo, hi) = self.about(i, spot, of.gap);
            free.take(lo, hi);
            spots[i] = Some(spot);
        }
        let mut spots: Vec<Spot> = spots.into_iter().collect::<Option<_>>()?;
        self.centre(&mut spots, of.gap);
        Some(spots)
    }

    /// The scales a view may have when the sheet's is `scale`, the one it is
    /// best at first.
    fn may_be(&self, i: usize, scale: f64, spots: &[Option<Spot>]) -> Vec<f64> {
        let l = &self.laid[i];
        if let Some(own) = l.own_scale() {
            return vec![own];
        }
        let larger = |least: f64| SCALES.iter().rev().copied().find(|v| *v >= least);
        match &l.view.look {
            // Smaller than this it tells no more than what it is of.
            Look::Detail { of, .. } => {
                let of = self.laid.iter().position(|o| o.view.id == *of);
                let of = of.and_then(|o| spots[o]).map_or(scale, |s| s.1);
                [1.99, 1.5]
                    .into_iter()
                    .filter_map(|k| larger(of * k))
                    .collect()
            }
            Look::Cut { .. } => vec![scale],
            _ => {
                let mut all = vec![scale];
                let mut v = standard_scale(scale * 0.99);
                while v >= scale * 0.39 && v < all[all.len() - 1] {
                    all.push(v);
                    v = standard_scale(v * 0.99);
                }
                all
            }
        }
    }

    /// The views about the front one, in line with it, from the upper left
    /// corner on.
    fn about_the_front(&self, of: Try, free: &Free, spots: &mut [Option<Spot>]) -> Option<()> {
        // Before what is in a column or a row, the most of it, and after.
        let mut cols: std::collections::BTreeMap<i32, [f64; 3]> = Default::default();
        let mut rows = cols.clone();
        let widen = |of: &mut [f64; 3], by: [f64; 3]| {
            (0..3).for_each(|k| of[k] = of[k].max(by[k]));
        };
        let there = || {
            self.cells
                .iter()
                .enumerate()
                .filter_map(|(i, c)| Some((i, (*c)?)))
        };
        for (i, (c, r)) in there() {
            let size = self.sizes[i] * self.scale_of(i, of.scale);
            let room = self.room(i, of.gap);
            widen(cols.entry(c).or_default(), [room.left, size.x, room.right]);
            widen(rows.entry(r).or_default(), [room.above, size.y, room.below]);
        }
        let middles = |of: &std::collections::BTreeMap<i32, [f64; 3]>| {
            let mut at = 0.0;
            let step = |(k, v): (&i32, &[f64; 3])| {
                let from = at;
                at += v.iter().sum::<f64>();
                (*k, from + v[0] + v[1] * 0.5)
            };
            of.iter().map(step).collect::<HashMap<_, _>>()
        };
        let (xs, ys) = (middles(&cols), middles(&rows));
        let corner = DVec2::new(self.paper.0.x, self.paper.1.y);
        for (i, (c, r)) in there() {
            let spot = (
                corner + DVec2::new(xs[&c], -ys[&r]),
                self.scale_of(i, of.scale),
            );
            let (lo, hi) = self.about(i, spot, of.gap);
            if !free.has(lo, hi) {
                return None;
            }
            spots[i] = Some(spot);
        }
        Some(())
    }

    /// A building's plans, elevations and sections, as many in a row as go,
    /// on one line.
    fn row_by_row(&self, of: Try, free: &Free, spots: &mut [Option<Spot>]) -> Option<()> {
        let mut top = self.paper.1.y;
        // The places of a row, and how far down it goes.
        let lie = |row: &[usize], top: f64| -> Option<(Vec<Spot>, f64)> {
            let (mut above, mut tall, mut below) = (0.0f64, 0.0f64, 0.0f64);
            for i in row {
                let r = self.room(*i, of.gap);
                above = above.max(r.above);
                tall = tall.max(self.sizes[*i].y * self.scale_of(*i, of.scale));
                below = below.max(r.below);
            }
            let y = top - above - tall * 0.5;
            let mut x = self.paper.0.x;
            let mut out = Vec::with_capacity(row.len());
            for i in row {
                let scale = self.scale_of(*i, of.scale);
                let r = self.room(*i, of.gap);
                let wide = self.sizes[*i].x * scale;
                let spot = (DVec2::new(x + r.left + wide * 0.5, y), scale);
                let (lo, hi) = self.about(*i, spot, of.gap);
                if !free.has(lo, hi) {
                    return None;
                }
                x = hi.x;
                out.push(spot);
            }
            Some((out, top - above - tall - below))
        };
        let mut left = self.order.as_slice();
        while !left.is_empty() {
            let most = left.len().min(of.across);
            let go = (1..=most).take_while(|n| lie(&left[..*n], top).is_some());
            let (row, after) = left.split_at(go.last()?);
            let (there, foot) = lie(row, top)?;
            for (i, spot) in row.iter().zip(there) {
                spots[*i] = Some(spot);
            }
            (left, top) = (after, foot);
        }
        Some(())
    }

    /// What is left over of the paper on one side goes to both.
    fn centre(&self, spots: &mut [Spot], gap: f64) {
        let free = self.free();
        let boxes: Vec<Box2> = (0..spots.len())
            .map(|i| self.about(i, spots[i], gap))
            .collect();
        let lo = boxes.iter().fold(DVec2::INFINITY, |v, b| v.min(b.0));
        let hi = boxes.iter().fold(DVec2::NEG_INFINITY, |v, b| v.max(b.1));
        let by = ((self.paper.1 - hi) - (lo - self.paper.0)) * 0.5;
        // As far as it goes without lying over the title block.
        let ways = [1.0, 0.75, 0.5, 0.25].map(|k| by * k);
        let ways = ways.into_iter().chain([by * DVec2::X, by * DVec2::Y]);
        let goes = |by: &DVec2| boxes.iter().all(|(lo, hi)| free.has(*lo + *by, *hi + *by));
        if let Some(by) = ways.into_iter().find(goes) {
            spots.iter_mut().for_each(|s| s.0 += by);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_free_is_all_there_is_beside_what_was_taken() {
        let p = DVec2::new;
        let mut free = Free(vec![(p(0.0, 0.0), p(100.0, 60.0))]);
        free.take(p(0.0, 30.0), p(40.0, 60.0));
        assert_eq!(free.0.len(), 2);
        assert!(free.has(p(40.0, 0.0), p(100.0, 60.0)));
        assert!(free.has(p(0.0, 0.0), p(100.0, 30.0)));
        assert!(!free.has(p(30.0, 20.0), p(50.0, 40.0)));
        // As high as it goes, and there as far to the left.
        assert_eq!(free.place(p(20.0, 10.0), None), Some(p(40.0, 50.0)));
        assert_eq!(free.place(p(80.0, 10.0), None), Some(p(0.0, 20.0)));
        assert_eq!(free.place(p(80.0, 40.0), None), None);
        // In line with something, lower down.
        let under = free.place(p(20.0, 10.0), Some(p(5.0, 70.0)));
        assert_eq!(under, Some(p(5.0, 20.0)));
        // What is taken all of leaves nothing.
        free.take(p(-1.0, -1.0), p(101.0, 61.0));
        assert!(free.0.is_empty());
    }
}
