//! The true solids of the parts that are made to a standard: what a STEP file
//! says of a bearing is cylinders and spheres, and not the triangles it is
//! shown with. From the same [`Recipe`]s as their meshes, and only with the CAD
//! kernel; without it a part is its mesh.

use kreate_math::{DAffine3, DVec2, DVec3};
use kreate_mesh::recipe::{Recipe, Section, Step};
use kreate_mesh::MeshData;
use kreate_occt::{Boolean, Loop, Piece, Shape};

/// `mesh`, which is what `recipes` make, with the solid they make kept beside
/// it, as that of a part of a CAD file is. With no recipes, or no kernel, the
/// mesh alone.
pub(crate) fn known(mut mesh: MeshData, recipes: &[Recipe]) -> MeshData {
    if recipes.is_empty() || !kreate_scene::feature::exact::enabled() {
        return mesh;
    }
    let kept = solid(recipes).filter(Shape::is_valid);
    if !kept.is_some_and(|solid| kreate_io::step_scene::keep(&mut mesh, &solid)) {
        tracing::warn!("the CAD kernel could not make a standard part's solid");
    }
    mesh
}

/// The solids of a part, as one shape.
fn solid(recipes: &[Recipe]) -> Option<Shape> {
    let solids: Vec<Shape> = recipes.iter().map(one).collect::<Option<_>>()?;
    match &solids[..] {
        [_] => solids.into_iter().next(),
        _ => Shape::compound(&solids.iter().collect::<Vec<_>>()),
    }
}

fn one(recipe: &Recipe) -> Option<Shape> {
    let mut steps = recipe.add.iter().map(step);
    let mut out = steps.next()??;
    for part in steps {
        out = out.boolean(&part?, Boolean::Join)?;
    }
    for cut in &recipe.cut {
        out = out.boolean(&step(cut)?, Boolean::Cut)?;
    }
    match recipe.place == DAffine3::IDENTITY {
        true => Some(out),
        false => placed(&out, recipe.place),
    }
}

fn placed(shape: &Shape, place: DAffine3) -> Option<Shape> {
    let m = place.to_cols_array_2d();
    let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
    shape.transformed([row(0), row(1), row(2)])
}

fn step(step: &Step) -> Option<Shape> {
    // Drawn with r along X and z along Y, turned round Y, and stood up.
    let turned = |section: Loop| {
        let face = Shape::face(&section, &[])?;
        let round = face.revolve([0.0; 3], [0.0, 1.0, 0.0], std::f64::consts::TAU)?;
        let up = DAffine3::from_rotation_x(std::f64::consts::FRAC_PI_2);
        placed(&round, up)
    };
    match step {
        Step::Prism { of, from, to } => {
            let Section { outline, holes } = of;
            let holes: Vec<Loop> = holes.iter().map(|h| pieces(h)).collect();
            let face = Shape::face(&pieces(outline), &holes)?;
            let block = face.extrude([0.0, 0.0, to - from])?;
            placed(&block, DAffine3::from_translation(DVec3::Z * *from))
        }
        Step::Turned(section) | Step::Ring(section) => turned(pieces(section)),
        Step::Ball { at, radius } => {
            let half = vec![
                Piece::Arc {
                    centre: [0.0; 2],
                    radius: *radius,
                    start: -std::f64::consts::FRAC_PI_2,
                    sweep: std::f64::consts::PI,
                },
                Piece::Line {
                    a: [0.0, *radius],
                    b: [0.0, -*radius],
                },
            ];
            placed(&turned(half)?, DAffine3::from_translation(*at))
        }
    }
}

/// How far a point may be off a circle and still be a point of it, in metres,
/// and how far round it the next may be: a hexagon's corners are on a circle
/// too, and it is not one.
const OFF: f64 = 5e-7;
const NEXT: f64 = 0.45;

/// A closed outline of points as what it is drawn of: arcs where they go round
/// one, straight lines between the rest.
fn pieces(points: &[DVec2]) -> Loop {
    let n = points.len();
    if n >= 12 {
        if let Some((centre, radius)) = circle(points[0], points[n / 3], points[2 * n / 3]) {
            let all = (0..n).all(|i| {
                let next = points[(i + 1) % n];
                on(centre, radius, points[i]) && points[i].distance(next) < NEXT * radius
            });
            if all {
                let centre = centre.to_array();
                return vec![Piece::Circle { centre, radius }];
            }
        }
    }
    // From its sharpest corner, for no arc to be under way there.
    let sharp = |i: usize| {
        let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        (b - a).normalize_or_zero().dot((c - b).normalize_or_zero())
    };
    let first = (0..n).min_by(|a, b| sharp(*a).total_cmp(&sharp(*b)));
    let first = first.unwrap_or(0);
    let at = |i: usize| points[(first + i) % n];
    let mut out = Loop::new();
    let mut from = 0;
    while from < n {
        // As long as it goes on being one, from three chords up.
        let ends = (from + 3..=n).map_while(|to| Some((arc(&at, from, to)?, to)));
        if let Some((arc, to)) = ends.last() {
            out.push(arc);
            from = to;
            continue;
        }
        let (a, b) = (at(from), at(from + 1));
        if a.distance(b) > 1e-9 {
            let (a, b) = (a.to_array(), b.to_array());
            out.push(Piece::Line { a, b });
        }
        from += 1;
    }
    // With no corner anywhere, it began in the middle of an arc, which the
    // last piece came round to: the two are one.
    if let [Piece::Arc {
        centre,
        radius,
        sweep,
        ..
    }, .., Piece::Arc {
        centre: c,
        radius: r,
        sweep: s,
        ..
    }] = &mut out[..]
    {
        let apart = DVec2::from(*centre).distance(DVec2::from(*c));
        let same = apart < OFF && (*radius - *r).abs() < OFF && *sweep * *s > 0.0;
        if same && (*s + *sweep).abs() < 6.2 {
            *s += *sweep;
            out.remove(0);
        }
    }
    out
}

/// The arc from one point through all the next to another, if they are on one.
fn arc(at: &impl Fn(usize) -> DVec2, from: usize, to: usize) -> Option<Piece> {
    let (a, b) = (at(from), at(to));
    let (centre, radius) = circle(a, at((from + to) / 2), b)?;
    let mut sweep = 0.0;
    for i in from..to {
        let (p, q) = (at(i) - centre, at(i + 1) - centre);
        let step = p.angle_to(q);
        // On it, and all of them the same way round.
        if !on(centre, radius, at(i + 1)) || step.abs() > NEXT || step * sweep < 0.0 {
            return None;
        }
        sweep += step;
    }
    let start = (a - centre).to_angle();
    (sweep.abs() > 1e-6 && sweep.abs() < 6.2).then_some(Piece::Arc {
        centre: centre.to_array(),
        radius,
        start,
        sweep,
    })
}

fn on(centre: DVec2, radius: f64, p: DVec2) -> bool {
    (p.distance(centre) - radius).abs() < OFF
}

/// The circle through three points; none where they are as good as in a line.
fn circle(a: DVec2, b: DVec2, c: DVec2) -> Option<(DVec2, f64)> {
    let (u, v) = (b - a, c - a);
    let twice = 2.0 * u.perp_dot(v);
    if twice.abs() < 1e-6 * u.length() * v.length() {
        return None;
    }
    let (uu, vv) = (u.length_squared(), v.length_squared());
    let to = DVec2::new(v.y * uu - u.y * vv, u.x * vv - v.x * uu) / twice;
    let radius = to.length();
    (radius < 10.0).then_some((a + to, radius))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_mesh::mech::{hexagon, key_outline, round};

    fn kinds(of: &Loop) -> (usize, usize, usize) {
        let mut out = (0, 0, 0);
        for piece in of {
            match piece {
                Piece::Line { .. } => out.0 += 1,
                Piece::Arc { .. } => out.1 += 1,
                _ => out.2 += 1,
            }
        }
        out
    }

    fn ends(piece: &Piece) -> [DVec2; 2] {
        match piece {
            Piece::Line { a, b } => [DVec2::from(*a), DVec2::from(*b)],
            Piece::Arc {
                centre,
                radius,
                start,
                sweep,
            } => [*start, start + sweep]
                .map(|a| DVec2::from(*centre) + DVec2::from_angle(a) * *radius),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_outline_is_told_as_it_was_drawn() {
        assert_eq!(kinds(&pieces(&round(0.01, 48))), (0, 0, 1));
        assert_eq!(kinds(&pieces(&hexagon(0.01))), (6, 0, 0));
        let key = pieces(&key_outline(0.03, 0.006));
        assert_eq!(kinds(&key), (2, 2, 0));
        for (i, piece) in key.iter().enumerate() {
            let next = ends(&key[(i + 1) % key.len()])[0];
            assert!(ends(piece)[1].distance(next) < 1e-9, "{key:?}");
        }
        for piece in &key {
            if let Piece::Arc { radius, sweep, .. } = piece {
                assert!((radius - 0.003).abs() < 1e-9);
                assert!((sweep - std::f64::consts::PI).abs() < 1e-6);
            }
        }
    }
}
