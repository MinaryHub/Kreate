//! What cloth, soft bodies and particles collide with: a collision object's
//! triangles in the world, with a tree to find the near ones.
//!
//! Kept in the object's own space and moved with it frame by frame: the tree
//! is refitted rather than rebuilt (`Bvh::refit`), because a collider that is
//! animated moves every frame and the shape of its tree does not change.
//!
//! Within a frame it goes from where it was to where it will be a step at a
//! time ([`Collider::head_for`], [`Collider::go`]), for cloth, which is
//! carried by what moves under it.

use std::collections::HashMap;

use kreate_math::{Aabb, Bvh, DAffine3, DMat3, Ray, Vec3};
use kreate_mesh::MeshData;

/// One collision object, where it is this frame.
#[derive(Clone, Debug)]
pub struct Collider {
    local: Vec<Vec3>,
    world: Vec<Vec3>,
    tris: Vec<[u32; 3]>,
    normals: Vec<Vec3>,
    bvh: Bvh,
    /// Where it was a frame ago and is this one, while it is on its way; and
    /// how far of it the step it is in goes at most.
    way: Option<Box<(Vec<Vec3>, Vec<Vec3>)>>,
    stride: f64,
    gone: f64,
    pub thickness: f32,
    pub friction: f32,
    pub bounciness: f32,
}

/// Where something touched a collider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    /// Where it should be: on the surface, `thickness` out on the side it
    /// came from.
    pub point: Vec3,
    /// The surface's normal, turned to the side it came from.
    pub normal: Vec3,
}

/// Which side of a collider is outside, for what can tell: a body has an
/// inside to be kept out of, a sheet has two sides that are alike.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sides {
    /// Whether it is a body.
    pub closed: bool,
    /// Its normals point into it.
    turned: bool,
    /// Triangles of a body that are no part of its skin: the lashes of a
    /// face, a leaf stuck on a trunk. Empty when all are.
    loose: Vec<bool>,
}

/// Something near a collider: what [`Collider::beside`] finds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beside {
    pub on: On,
    /// Away from the surface, unit length: out of a body, whichever side of
    /// its skin the thing is on, and on the thing's own side of a sheet.
    pub normal: Vec3,
    /// How far along it the thing is: less than nothing inside a body.
    pub apart: f32,
}

/// Friction as the settings have it, 0 slides and 1 sticks, as what it can
/// hold of the push.
pub fn grip(friction: f64) -> f64 {
    let f = friction.clamp(0.0, 1.0);
    if f >= 0.999 {
        1e9
    } else {
        f / (1.0 - f)
    }
}

/// A place on a collider's surface that moves with it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct On {
    pub triangle: u32,
    /// What each corner counts.
    pub weights: Vec3,
}

impl Collider {
    /// A collider from a mesh in its own space, placed by `world`.
    pub fn new(
        mesh: &MeshData,
        world: DAffine3,
        thickness: f64,
        friction: f64,
        bounciness: f64,
    ) -> Self {
        let tri = mesh.triangulate();
        let (tris, _) = tri.indices.as_chunks::<3>();
        let tris = tris.to_vec();
        let local = mesh.positions().to_vec();
        let mut c = Self {
            world: local.clone(),
            bvh: Bvh::build(&local, &tris),
            local,
            normals: vec![Vec3::Z; tris.len()],
            tris,
            way: None,
            stride: 0.0,
            gone: 1.0,
            thickness: thickness.max(0.0) as f32,
            friction: friction.clamp(0.0, 1.0) as f32,
            bounciness: bounciness.clamp(0.0, 1.0) as f32,
        };
        c.place(world);
        c
    }

    /// Moves it to where `world` puts it.
    pub fn place(&mut self, world: DAffine3) {
        self.way = None;
        self.stride = 0.0;
        for (w, l) in self.world.iter_mut().zip(&self.local) {
            *w = world.transform_point3(l.as_dvec3()).as_vec3();
        }
        self.settle();
    }

    /// Takes the shape of its own mesh bent, a body in another pose or a
    /// cloth that has moved: `shape` is where each vertex is now, in its own
    /// space. Where it is in the world changes when it is next placed or
    /// sent somewhere. False when that is not as many as it has.
    pub fn bend(&mut self, shape: &[Vec3]) -> bool {
        let same = shape.len() == self.local.len();
        if same {
            self.local.copy_from_slice(shape);
        }
        same
    }

    /// Sets it on its way to where `world` puts it, by [`Collider::go`].
    pub fn head_for(&mut self, world: DAffine3) {
        let place = |l: &Vec3| world.transform_point3(l.as_dvec3()).as_vec3();
        self.send(self.local.iter().map(place).collect());
    }

    /// Sets it on its way to where `other` is, which is the same thing
    /// further on. False when it is another shape altogether.
    pub fn follow(&mut self, other: &Collider) -> bool {
        let same = self.tris.len() == other.tris.len() && self.world.len() == other.world.len();
        if same {
            self.send(other.world.clone());
        }
        same
    }

    fn send(&mut self, to: Vec<Vec3>) {
        let far = |(a, b): (&Vec3, &Vec3)| f64::from(a.distance(*b));
        self.stride = self.world.iter().zip(&to).map(far).fold(0.0, f64::max);
        self.gone = 0.0;
        // Rounding alone is no movement.
        let size = f64::from(self.bvh.bounds().size().max_element());
        self.way = (self.stride > 1e-6 * size.max(1e-3))
            .then(|| Box::new((std::mem::take(&mut self.world), to)));
        if let Some(way) = &self.way {
            self.world = way.0.clone();
        } else {
            self.stride = 0.0;
        }
    }

    /// Goes on its way until `done` of it is behind it, 0 to 1.
    pub fn go(&mut self, done: f64) {
        self.gone = done;
        let Some(way) = &self.way else { return };
        let t = done.clamp(0.0, 1.0) as f32;
        for (w, (a, b)) in self.world.iter_mut().zip(way.0.iter().zip(&way.1)) {
            *w = if t >= 1.0 { *b } else { a.lerp(*b, t) };
        }
        if t >= 1.0 {
            self.way = None;
        }
        self.settle();
    }

    /// How far a point of it goes at most, should it go on to `done` of its
    /// way.
    pub fn stride_to(&self, done: f64) -> f64 {
        self.stride * (done - self.gone).max(0.0)
    }

    /// Where each vertex is, and where it is headed: the same when it is not
    /// on its way.
    pub fn path(&self) -> (&[Vec3], &[Vec3]) {
        match &self.way {
            Some(way) => (&way.0, &way.1),
            None => (&self.world, &self.world),
        }
    }

    pub fn tris(&self) -> &[[u32; 3]] {
        &self.tris
    }

    /// A tree of where each triangle goes on its way, start to end.
    pub fn swept(&self) -> Bvh {
        let mut tree = self.bvh.clone();
        if let Some(way) = &self.way {
            let round = |t: &[u32; 3]| {
                let ends = t.iter().map(|i| *i as usize);
                Aabb::from_points(ends.flat_map(|i| [way.0[i], way.1[i]]))
            };
            let boxes: Vec<Aabb> = self.tris.iter().map(round).collect();
            tree.refit_boxes(&boxes);
        }
        tree
    }

    /// The normals and the tree, for where it is.
    fn settle(&mut self) {
        for (n, t) in self.normals.iter_mut().zip(&self.tris) {
            let [a, b, c] = t.map(|i| self.world[i as usize]);
            *n = (b - a).cross(c - a).normalize_or_zero();
        }
        self.bvh.refit(&self.world, &self.tris);
    }

    pub fn bounds(&self) -> Aabb {
        self.bvh.bounds()
    }

    /// Which of its sides is outside. A body need not be quite closed: a
    /// head with holes for its eyes has an inside for all that.
    pub fn sides(&self) -> Sides {
        // Every side of a triangle, by the vertices at its ends: a body has
        // each once this way round and once that. Two vertices in one place
        // are one: a mesh may be cut there for its picture's sake.
        let mut seen: HashMap<[u32; 3], u32> = HashMap::with_capacity(self.local.len());
        let same: Vec<u32> = (0..)
            .zip(&self.local)
            .map(|(i, p)| {
                *seen
                    .entry((*p + Vec3::ZERO).to_array().map(f32::to_bits))
                    .or_insert(i)
            })
            .collect();
        let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(self.tris.len() * 3);
        // What hangs together, by one vertex of it.
        let mut of: Vec<u32> = (0..self.local.len() as u32).collect();
        fn root(of: &mut [u32], mut i: u32) -> u32 {
            while of[i as usize] != i {
                of[i as usize] = of[of[i as usize] as usize];
                i = of[i as usize];
            }
            i
        }
        for (t, tri) in self.tris.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (same[tri[k] as usize], same[tri[(k + 1) % 3] as usize]);
                edges.push((a.min(b), a.max(b), t as u32));
                let (a, b) = (root(&mut of, a), root(&mut of, b));
                of[a.max(b) as usize] = a.min(b);
            }
        }
        edges.sort_unstable();
        // Of each piece, its edges and those with one face only.
        let mut count = vec![(0u32, 0u32); self.local.len()];
        for run in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let piece = &mut count[root(&mut of, run[0].0) as usize];
            piece.0 += 1;
            piece.1 += u32::from(run.len() == 1);
        }
        let open: Vec<bool> = self
            .tris
            .iter()
            .map(|t| {
                let (all, single) = count[root(&mut of, same[t[0] as usize]) as usize];
                single * 20 > all
            })
            .collect();
        let closed = open.iter().any(|o| !o);
        if !closed {
            return Sides::default();
        }
        let shut = self.tris.iter().zip(&open).filter(|(_, open)| !**open);
        let holds: f64 = shut
            .map(|(t, _)| {
                let [a, b, c] = t.map(|i| self.local[i as usize].as_dvec3());
                a.dot(b.cross(c))
            })
            .sum();
        Sides {
            closed,
            turned: holds < 0.0,
            loose: if open.contains(&true) {
                open
            } else {
                Vec::new()
            },
        }
    }

    /// What of its surface is within `reach` of `p`, and on which side of it
    /// `p` is. `last` is a triangle that may well be the nearest, or near it:
    /// nothing further off than that needs looking at. `near` is a list to
    /// use, whatever is in it.
    pub fn beside(
        &self,
        sides: &Sides,
        p: Vec3,
        reach: f32,
        last: Option<u32>,
        near: &mut Vec<u32>,
    ) -> Option<Beside> {
        let loose = |t: u32| sides.loose.get(t as usize) == Some(&true);
        let on = |t: u32| {
            let [a, b, c] = self.tris[t as usize].map(|i| self.world[i as usize]);
            let weights = weights_on_triangle(p, a, b, c);
            (weights, a * weights.x + b * weights.y + c * weights.z)
        };
        let known = last.filter(|t| !loose(*t)).map(|t| on(t).1.distance(p));
        let reach = known.map_or(reach, |d| reach.min(d * 1.001 + 1e-6));
        let query = Aabb {
            min: p - Vec3::splat(reach),
            max: p + Vec3::splat(reach),
        };
        if !self.bvh.bounds().intersects(&query) {
            return None;
        }
        self.bvh.overlaps(&query, near);
        let mut best: Option<(f32, On, Vec3)> = None;
        // At an edge or a corner the nearest point is several triangles', and
        // one of them alone may well say the wrong side.
        let mut facing = Vec3::ZERO;
        for &t in near.iter() {
            if loose(t) {
                continue;
            }
            let (weights, q) = on(t);
            let d = q.distance_squared(p);
            if d > reach * reach {
                continue;
            }
            let same = best.is_some_and(|(bd, _, bq)| {
                (d - bd).abs() <= bd * 1e-4 + 1e-14 && q.distance_squared(bq) <= bd * 1e-4 + 1e-14
            });
            if same {
                facing += self.normals[t as usize];
            } else if best.is_none_or(|(bd, _, _)| d < bd) {
                let on = On {
                    triangle: t,
                    weights,
                };
                best = Some((d, on, q));
                facing = self.normals[t as usize];
            }
        }
        let (d, on, q) = best?;
        let out = if sides.turned { -facing } else { facing }.normalize_or_zero();
        let (off, apart) = (p - q, d.sqrt());
        if apart < 1e-6 {
            return Some(Beside {
                on,
                normal: out,
                apart: 0.0,
            });
        }
        let inside = sides.closed && off.dot(out) < 0.0;
        let away = off / apart;
        Some(if inside {
            Beside {
                on,
                normal: -away,
                apart: -apart,
            }
        } else {
            Beside {
                on,
                normal: away,
                apart,
            }
        })
    }

    /// The nearest point of the surface within `reach` of `p`, and the
    /// triangle's normal there.
    pub fn nearest(&self, p: Vec3, reach: f32) -> Option<(Vec3, Vec3)> {
        let query = Aabb {
            min: p - Vec3::splat(reach),
            max: p + Vec3::splat(reach),
        };
        let mut near = Vec::new();
        self.bvh.overlaps(&query, &mut near);
        let mut best: Option<(f32, Vec3, Vec3)> = None;
        for t in near {
            let [a, b, c] = self.tris[t as usize].map(|i| self.world[i as usize]);
            let q = closest_on_triangle(p, a, b, c);
            let d = q.distance_squared(p);
            if d <= reach * reach && best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, q, self.normals[t as usize]));
            }
        }
        best.map(|(_, q, n)| (q, n))
    }

    /// How far from its surface something is kept.
    pub fn gap(&self) -> f32 {
        self.thickness.max(1e-4)
    }

    /// The nearest place of the surface within `reach` of `p`.
    pub fn nearest_on(&self, p: Vec3, reach: f32, near: &mut Vec<u32>) -> Option<On> {
        let query = Aabb {
            min: p - Vec3::splat(reach),
            max: p + Vec3::splat(reach),
        };
        if !self.bvh.bounds().intersects(&query) {
            return None;
        }
        self.bvh.overlaps(&query, near);
        let mut best: Option<(f32, On)> = None;
        for &t in near.iter() {
            let [a, b, c] = self.tris[t as usize].map(|i| self.world[i as usize]);
            let weights = weights_on_triangle(p, a, b, c);
            let q = a * weights.x + b * weights.y + c * weights.z;
            let d = q.distance_squared(p);
            if d <= reach * reach && best.is_none_or(|(bd, _)| d < bd) {
                let on = On {
                    triangle: t,
                    weights,
                };
                best = Some((d, on));
            }
        }
        best.map(|(_, on)| on)
    }

    /// Where a place on it is now.
    pub fn point(&self, on: On) -> Vec3 {
        let [a, b, c] = self.tris[on.triangle as usize].map(|i| self.world[i as usize]);
        a * on.weights.x + b * on.weights.y + c * on.weights.z
    }

    /// The vertices at a triangle's corners.
    pub fn corners(&self, triangle: u32) -> [u32; 3] {
        self.tris[triangle as usize]
    }

    /// A triangle's own axes, its normal the last of them.
    pub fn axes(&self, triangle: u32) -> DMat3 {
        let [a, b, _] = self.tris[triangle as usize].map(|i| self.world[i as usize]);
        let z = self.normals[triangle as usize].as_dvec3();
        let x = (b - a).as_dvec3();
        let x = (x - z * x.dot(z)).normalize_or_zero();
        DMat3::from_cols(x, z.cross(x), z)
    }

    /// Where something that went from `from` to `to` is kept, if it went
    /// through the surface or is all but on it.
    pub fn keep_out(&self, from: Vec3, to: Vec3, near: &mut Vec<u32>) -> Option<Vec3> {
        let gap = self.gap();
        if let Some((hit, n)) = self.crossing(from, to) {
            let side = if (from - hit).dot(n) >= 0.0 { n } else { -n };
            return Some(hit + side * gap);
        }
        let least = gap * 0.5;
        let on = self.nearest_on(to, least, near)?;
        let off = to - self.point(on);
        let apart = off.length();
        (apart > 1e-9).then(|| to + off * ((least - apart) / apart))
    }

    /// Whether going from `from` to `to` crosses the surface, and where.
    pub fn crossing(&self, from: Vec3, to: Vec3) -> Option<(Vec3, Vec3)> {
        let d = to - from;
        let len = d.length();
        if len < 1e-9 {
            return None;
        }
        let hit = self
            .bvh
            .raycast(&self.world, &self.tris, &Ray::new(from, d / len), len)?;
        Some((hit.point, self.normals[hit.primitive as usize]))
    }

    /// Where a point that went from `from` to `to` has to be instead, if the
    /// surface is in its way: through it, or nearer than the thickness.
    pub fn resolve(&self, from: Vec3, to: Vec3) -> Option<Contact> {
        let gap = self.thickness.max(1e-4);
        if let Some((hit, n)) = self.crossing(from, to) {
            // Out on the side it came from.
            let side = if (from - hit).dot(n) >= 0.0 { n } else { -n };
            return Some(Contact {
                point: hit + side * gap,
                normal: side,
            });
        }
        let (q, n) = self.nearest(to, gap)?;
        let away = to - q;
        // Which side it belongs on is where it was a moment ago, so a point
        // grazing a thin sheet is not flipped through it.
        let side = if (from - q).dot(n) >= 0.0 { n } else { -n };
        if away.dot(side) >= gap {
            return None;
        }
        Some(Contact {
            point: to + side * (gap - away.dot(side)),
            normal: side,
        })
    }
}

/// The point of triangle `abc` nearest `p`.
pub fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let w = weights_on_triangle(p, a, b, c);
    a * w.x + b * w.y + c * w.z
}

/// What each corner of triangle `abc` counts in the point of it nearest `p`.
/// Ericson's, §5.1.5.
pub fn weights_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return Vec3::X;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return Vec3::Y;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return Vec3::new(1.0 - v, v, 0.0);
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return Vec3::Z;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return Vec3::new(1.0 - w, 0.0, w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return Vec3::new(0.0, 1.0 - w, w);
    }
    let denom = 1.0 / (va + vb + vc);
    Vec3::new(va, vb, vc) * denom
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor() -> Collider {
        let mesh = kreate_mesh::primitives::plane(4.0);
        Collider::new(&mesh, DAffine3::IDENTITY, 0.05, 0.0, 0.0)
    }

    #[test]
    fn the_nearest_point_of_a_triangle() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X, Vec3::Y);
        assert!(
            closest_on_triangle(Vec3::new(0.2, 0.2, 5.0), a, b, c)
                .distance(Vec3::new(0.2, 0.2, 0.0))
                < 1e-6
        );
        assert_eq!(closest_on_triangle(Vec3::new(-1.0, -1.0, 0.0), a, b, c), a);
        assert_eq!(
            closest_on_triangle(Vec3::new(0.5, -3.0, 0.0), a, b, c),
            Vec3::new(0.5, 0.0, 0.0)
        );
    }

    #[test]
    fn a_point_falling_through_the_floor_is_put_back_on_top() {
        let f = floor();
        let c = f
            .resolve(Vec3::new(0.3, 0.1, 0.2), Vec3::new(0.3, 0.1, -0.4))
            .expect("it went through");
        assert!((c.point.z - 0.05).abs() < 1e-4, "{:?}", c.point);
        assert!(c.normal.z > 0.99);
    }

    #[test]
    fn a_point_from_below_stays_below_and_one_far_away_is_left_alone() {
        let f = floor();
        let c = f
            .resolve(Vec3::new(0.0, 0.0, -0.2), Vec3::new(0.0, 0.0, -0.01))
            .expect("inside the thickness");
        assert!((c.point.z + 0.05).abs() < 1e-4, "{:?}", c.point);
        assert!(f
            .resolve(Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 0.5))
            .is_none());
        assert!(
            f.resolve(Vec3::new(9.0, 0.0, 1.0), Vec3::new(9.0, 0.0, -1.0))
                .is_none(),
            "beside the floor"
        );
    }

    #[test]
    fn a_body_has_an_inside_and_a_sheet_has_not() {
        let mut near = Vec::new();
        let f = floor();
        let sides = f.sides();
        assert!(!sides.closed);
        for z in [0.02, -0.02] {
            let b = f
                .beside(&sides, Vec3::new(0.1, 0.2, z), 0.1, None, &mut near)
                .expect("near");
            assert!(b.apart > 0.0 && b.normal.z * z > 0.0, "{b:?}");
        }
        let cube = kreate_mesh::primitives::cube(2.0);
        let c = Collider::new(&cube, DAffine3::IDENTITY, 0.0, 0.0, 0.0);
        let sides = c.sides();
        assert!(sides.closed);
        // Beside a face, an edge and a corner, on either side of each.
        for way in [Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::ONE] {
            let edge = way;
            for (by, inside) in [(0.05, false), (-0.05, true)] {
                let p = edge + way.normalize() * by;
                let b = c.beside(&sides, p, 0.2, None, &mut near).expect("near");
                assert_eq!(b.apart < 0.0, inside, "{p}: {b:?}");
                assert!(b.normal.dot(way) > 0.0, "{p}: {b:?}");
            }
        }
        // Inside out, its inside is still in it.
        let turned: Vec<Vec<u32>> = (0..cube.num_faces())
            .map(|f| cube.face_verts(f).iter().rev().copied().collect())
            .collect();
        let mesh = MeshData::from_faces(cube.positions().to_vec(), &turned);
        let c = Collider::new(&mesh, DAffine3::IDENTITY, 0.0, 0.0, 0.0);
        let b = c
            .beside(&c.sides(), Vec3::X * 0.95, 0.2, None, &mut near)
            .expect("near");
        assert!(b.apart < 0.0 && b.normal.x > 0.9, "{b:?}");
    }

    #[test]
    fn a_moved_collider_is_where_it_was_moved() {
        let mut f = floor();
        f.place(DAffine3::from_translation(kreate_math::DVec3::new(
            0.0, 0.0, 2.0,
        )));
        let c = f
            .resolve(Vec3::new(0.0, 0.0, 3.0), Vec3::new(0.0, 0.0, 1.0))
            .expect("hit");
        assert!((c.point.z - 2.05).abs() < 1e-4);
    }
}
