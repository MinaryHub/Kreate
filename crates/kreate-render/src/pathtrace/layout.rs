//! A scene's meshes laid out for the shader: each shape stored once, in its
//! own space, and placed as often as it is there.
//!
//! So an object that moves is another placing and nothing else. Its shape
//! stays where it is, and with it all the memory on the device and the trees
//! the rays find their way by; and a scene of a million triangles through
//! which one thing travels costs, from one frame to the next, what the thing
//! does. For that to be seen the shapes are told apart by a number their owner
//! keeps ([`PtMesh::serial`]).
//!
//! Only a mesh that its placing flattens is stored where that puts it, in the
//! world: a ray cannot be carried back through a map that has no inverse.
//! What its own space is needed for — a procedural texture is read there —
//! comes besides.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use glam::{DAffine3, DMat3, DVec3, Vec3};
use kreate_math::Aabb;
use rayon::prelude::*;

use super::{PtMesh, PtSurface};

/// How many vertices or triangles are worth handing to another thread.
const SHARE: usize = 4096;

/// What a placing is, in bits, as the shader has them (`PT_FLATTENED`,
/// `PT_THING`, `PT_PANEL`): stored in the world, its own space kept besides;
/// and a thing, which every ray meets, or the panel of an area light, which
/// only a path does. The device's ray tracing passes the ones over that a ray
/// does not ask for.
pub(super) const FLATTENED: u32 = 1;
pub(super) const THING: u32 = 2;
pub(super) const PANEL: u32 = 4;

/// What makes two meshes one shape, placed twice.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Shape {
    serial: u64,
    /// Where its slices lie, for one without a number: that tells apart the
    /// meshes of one scene, but not one scene's from another's.
    lies: [usize; 5],
    vertices: usize,
    indices: usize,
    surface: u32,
    runs: Vec<(u32, u32)>,
    /// Where the world has it, for one that is stored there.
    flattened: Option<[u64; 12]>,
}

impl Shape {
    fn of(mesh: &PtMesh<'_>, flattened: Option<DAffine3>) -> Self {
        let lies = [
            mesh.positions.as_ptr() as usize,
            mesh.normals.as_ptr() as usize,
            mesh.uvs.as_ptr() as usize,
            mesh.colors.as_ptr() as usize,
            mesh.indices.as_ptr() as usize,
        ];
        Self {
            serial: mesh.serial,
            lies: if mesh.serial == 0 { lies } else { [0; 5] },
            vertices: mesh.positions.len(),
            indices: mesh.indices.len(),
            surface: mesh.surface,
            runs: mesh.runs.to_vec(),
            flattened: flattened.map(|m| m.to_cols_array().map(f64::to_bits)),
        }
    }

    /// Whether this is what `other` is, in a scene handed over before.
    pub(super) fn is_still(&self, other: &Self) -> bool {
        self.serial != 0 && self == other
    }
}

/// A shape, and where it is stored among the others.
pub(super) struct Run {
    pub shape: Shape,
    /// The first of the meshes handed over that has it.
    pub mesh: usize,
    /// Where it was moved to, for one that is stored in the world.
    pub flattened: Option<DAffine3>,
    pub first_vertex: u32,
    pub vertices: u32,
    pub first_triangle: u32,
    pub triangles: u32,
}

impl Run {
    /// Whether it lies where `other` did in a scene handed over before.
    pub(super) fn lies_where(&self, other: &Self) -> bool {
        self.first_vertex == other.first_vertex
            && self.vertices == other.vertices
            && self.first_triangle == other.first_triangle
            && self.triangles == other.triangles
            && self.flattened.is_some() == other.flattened.is_some()
    }

    /// Its vertices' places as they are stored.
    pub(super) fn places<'a>(
        &self,
        mesh: &'a PtMesh<'_>,
    ) -> impl IndexedParallelIterator<Item = Vec3> + use<'a> {
        let to = self.flattened;
        mesh.positions
            .par_iter()
            .with_min_len(SHARE)
            .map(move |p| match to {
                Some(to) => to
                    .transform_point3(Vec3::from_array(*p).as_dvec3())
                    .as_vec3(),
                None => Vec3::from_array(*p),
            })
    }

    /// The box they are in.
    pub(super) fn bounds(&self, mesh: &PtMesh<'_>) -> Aabb {
        self.places(mesh)
            .fold(|| Aabb::EMPTY, |b, p| b.extend(p))
            .reduce(|| Aabb::EMPTY, |a, b| a.union(b))
    }

    /// What its triangles are, whatever else is in the scene: a tree built
    /// for them is found again by this.
    pub(super) fn key(&self, mesh: &PtMesh<'_>) -> u64 {
        if self.shape.serial != 0 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.shape.serial, self.shape.flattened).hash(&mut h);
            return h.finish();
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x100_0000_01b3);
        };
        mix(u64::from(self.vertices));
        mix(u64::from(self.triangles));
        for p in mesh.positions.iter().flatten() {
            mix(u64::from(p.to_bits()));
        }
        for t in mesh.indices.as_chunks::<3>().0 {
            mix(u64::from(t[0]) | (u64::from(t[1]) << 21) | (u64::from(t[2]) << 42));
        }
        for bits in self.shape.flattened.iter().flatten() {
            mix(*bits);
        }
        h
    }

    /// What it is: see [`THING`] and what is beside it.
    pub(super) fn marks(&self, mesh: &PtMesh<'_>, surfaces: &[PtSurface]) -> u32 {
        let panel = mesh.wears().iter().all(|w| {
            surfaces
                .get(w.surface as usize)
                .is_some_and(|s| s.panel.is_some())
        });
        let is = if panel { PANEL } else { THING };
        is | if self.flattened.is_some() {
            FLATTENED
        } else {
            0
        }
    }

    /// Whether no ray gets through any of it: the device's ray tracing then
    /// need not ask the shader about each triangle it meets.
    pub(super) fn solid(&self, mesh: &PtMesh<'_>, surfaces: &[PtSurface]) -> bool {
        mesh.wears().iter().all(|w| {
            surfaces
                .get(w.surface as usize)
                .is_none_or(PtSurface::solid)
        })
    }
}

/// A shape in its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placing {
    /// Which of the shapes.
    pub run: usize,
    pub to: DAffine3,
    /// Which of the meshes handed over it is.
    pub mesh: usize,
}

/// The scene laid out: what [`lay_out`] makes of the meshes.
#[derive(Default)]
pub(super) struct Layout {
    pub runs: Vec<Run>,
    pub placings: Vec<Placing>,
}

/// How large a scene is.
pub(super) struct Extent {
    placings: u64,
    triangles: u64,
}

impl Extent {
    pub(super) fn of(runs: &[Run], placings: &[Placing]) -> Self {
        Self {
            placings: placings.len() as u64,
            triangles: placings
                .iter()
                .map(|p| u64::from(runs[p.run].triangles))
                .sum(),
        }
    }

    /// Whether it may be thought to be traced about as fast as one of `other`:
    /// what somebody makes of that in a step or two, and not another file.
    pub(super) fn like(&self, other: &Self) -> bool {
        let near = |now: u64, was: u64, more: u64| now <= was + was / 2 + more;
        near(self.placings, other.placings, 8) && near(self.triangles, other.triangles, 20_000)
    }
}

/// Sorts the meshes into shapes and placings. The flattened ones come first,
/// so that what is kept of their own space ([`Stored::local`]) is found by
/// the number of the vertex.
pub(super) fn lay_out(meshes: &[PtMesh<'_>]) -> Layout {
    let flattens = |m: &PtMesh<'_>| {
        let d = m.transform.matrix3.determinant();
        !(d.is_finite() && d.abs() > 1e-18 && m.transform.translation.is_finite())
    };
    let mut out = Layout::default();
    let mut stored: HashMap<Shape, usize> = HashMap::new();
    let (mut first_vertex, mut first_triangle) = (0, 0);
    for flat in [true, false] {
        for (i, mesh) in meshes.iter().enumerate() {
            let vertices = mesh.positions.len() as u32;
            let triangles = (mesh.indices.len() / 3) as u32;
            if triangles == 0 || vertices == 0 || flattens(mesh) != flat {
                continue;
            }
            let flattened = flat.then_some(mesh.transform);
            let shape = Shape::of(mesh, flattened);
            let run = match stored.get(&shape) {
                Some(&run) => run,
                None => {
                    out.runs.push(Run {
                        shape: shape.clone(),
                        mesh: i,
                        flattened,
                        first_vertex,
                        vertices,
                        first_triangle,
                        triangles,
                    });
                    first_vertex += vertices;
                    first_triangle += triangles;
                    stored.insert(shape, out.runs.len() - 1);
                    out.runs.len() - 1
                }
            };
            out.placings.push(Placing {
                run,
                to: if flat {
                    DAffine3::IDENTITY
                } else {
                    mesh.transform
                },
                mesh: i,
            });
        }
    }
    out
}

/// Shapes as the shader reads them, one after another.
#[derive(Default)]
pub(super) struct Stored {
    pub positions: Vec<[f32; 4]>,
    pub normals: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<u32>,
    /// Three vertices — counted from the scene's first — and a surface.
    pub triangles: Vec<[u32; 4]>,
    /// A flattened one's vertices in its object's space, two to each: the
    /// position, then the normal.
    pub local: Vec<[f32; 4]>,
}

/// Writes out `runs`, each of them whole.
pub(super) fn store(runs: &[&Run], meshes: &[PtMesh<'_>]) -> Stored {
    let vertices: usize = runs.iter().map(|r| r.vertices as usize).sum();
    let triangles: usize = runs.iter().map(|r| r.triangles as usize).sum();
    let mut out = Stored {
        positions: vec![[0.0; 4]; vertices],
        normals: vec![[0.0; 4]; vertices],
        uvs: vec![[0.0; 2]; vertices],
        colors: vec![u32::MAX; vertices],
        triangles: vec![[0; 4]; triangles],
        local: Vec::new(),
    };
    let mut positions = &mut out.positions[..];
    let mut normals = &mut out.normals[..];
    let mut uvs = &mut out.uvs[..];
    let mut colors = &mut out.colors[..];
    let mut faces = &mut out.triangles[..];
    for run in runs {
        let mesh = &meshes[run.mesh];
        let (n, t) = (run.vertices as usize, run.triangles as usize);
        fn next<'a, T>(rest: &mut &'a mut [T], n: usize) -> &'a mut [T] {
            let (now, later) = std::mem::take(rest).split_at_mut(n);
            *rest = later;
            now
        }
        next(&mut positions, n)
            .par_iter_mut()
            .zip(run.places(mesh))
            .for_each(|(to, p)| *to = [p.x, p.y, p.z, 1.0]);
        let turned = run.flattened.map(|to| turns_normals(to.matrix3));
        next(&mut normals, n)
            .par_iter_mut()
            .zip(mesh.normals.par_iter().with_min_len(SHARE))
            .for_each(|(to, n)| {
                let n = match turned {
                    Some(m) => (m * n.as_dvec3()).normalize_or_zero().as_vec3(),
                    None => *n,
                };
                *to = [n.x, n.y, n.z, 0.0];
            });
        // Fewer of these than vertices, or none: the rest keep what they
        // were made with.
        next(&mut uvs, n)
            .iter_mut()
            .zip(mesh.uvs)
            .for_each(|(to, uv)| *to = *uv);
        next(&mut colors, n)
            .iter_mut()
            .zip(mesh.colors)
            .for_each(|(to, c)| *to = *c);
        let base = run.first_vertex;
        let faces = next(&mut faces, t);
        let corners = mesh.indices.as_chunks::<3>().0;
        for w in mesh.wears() {
            faces[w.from..w.to]
                .par_iter_mut()
                .zip(corners[w.from..w.to].par_iter().with_min_len(SHARE))
                .for_each(|(to, t)| *to = [base + t[0], base + t[1], base + t[2], w.surface]);
        }
        if run.flattened.is_some() {
            for i in 0..n {
                let p = mesh.positions[i];
                let n = mesh.normals.get(i).copied().unwrap_or(Vec3::ZERO);
                out.local.push([p[0], p[1], p[2], 1.0]);
                out.local.push([n.x, n.y, n.z, 0.0]);
            }
        }
    }
    out
}

/// What carries normals along when `m` carries places: its inverse's transpose
/// — but for the length of what comes out, which a map without an inverse has
/// as well. Squashed flat, the two faces left have the normals they should.
fn turns_normals(m: DMat3) -> DMat3 {
    let side = if m.determinant() < 0.0 { -1.0 } else { 1.0 };
    DMat3::from_cols(
        m.y_axis.cross(m.z_axis) * side,
        m.z_axis.cross(m.x_axis) * side,
        m.x_axis.cross(m.y_axis) * side,
    )
}

/// The glowing triangles, for the path tracer to aim at: each one's index
/// (its bits, in the first float), the cumulative distribution of area times
/// luminance (the second) and the placing it is seen through (its bits, the
/// third); and that weight's total. A mesh placed twice glows twice.
///
/// Picked in proportion to how much light each gives — a big bright panel
/// more often than a small dim one — and a point on the one picked uniformly,
/// so the probability of a point is luminance over the total, whatever the
/// triangle's size. The shader relies on that.
pub(super) fn emitters_of(
    placings: &[Placing],
    runs: &[Run],
    meshes: &[PtMesh<'_>],
    surfaces: &[PtSurface],
) -> (Vec<[f32; 4]>, f32) {
    let luminance = |s: &PtSurface| {
        let c = s.emission;
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    };
    let glowing: Vec<Vec<(u32, [DVec3; 3], f64)>> = runs
        .iter()
        .map(|run| {
            let mesh = &meshes[run.mesh];
            let mut out = Vec::new();
            for w in mesh.wears() {
                let light = surfaces.get(w.surface as usize).map_or(0.0, luminance);
                if light.is_nan() || light <= 0.0 {
                    continue;
                }
                for t in w.from..w.to {
                    let corners = mesh.indices.as_chunks::<3>().0[t].map(|v| {
                        let p = Vec3::from_array(mesh.positions[v as usize]).as_dvec3();
                        run.flattened.map_or(p, |to| to.transform_point3(p))
                    });
                    out.push((run.first_triangle + t as u32, corners, f64::from(light)));
                }
            }
            out
        })
        .collect();
    let mut out = Vec::new();
    let mut total = 0.0f64;
    let mut ends = Vec::new();
    for (i, placing) in placings.iter().enumerate() {
        for (triangle, corners, light) in &glowing[placing.run] {
            let [a, b, c] = corners.map(|p| placing.to.transform_point3(p));
            let area = 0.5 * (b - a).cross(c - a).length();
            if area.is_nan() || area <= 0.0 {
                continue;
            }
            total += area * light;
            ends.push(total);
            out.push([
                f32::from_bits(*triangle),
                0.0,
                f32::from_bits(i as u32),
                0.0,
            ]);
        }
    }
    for (e, end) in out.iter_mut().zip(ends) {
        e[1] = (end / total) as f32;
    }
    (out, total as f32)
}

/// The world box of a box seen through a placing: its eight corners moved.
pub(super) fn placed_box(b: Aabb, m: DAffine3) -> Aabb {
    let mut out = Aabb::EMPTY;
    for k in 0..8 {
        let corner = Vec3::new(
            if k & 1 == 0 { b.min.x } else { b.max.x },
            if k & 2 == 0 { b.min.y } else { b.max.y },
            if k & 4 == 0 { b.min.z } else { b.max.z },
        );
        out = out.extend(m.transform_point3(corner.as_dvec3()).as_vec3());
    }
    out
}

/// How far below the ground the scene reaches, as a height: zero when it does
/// not. `boxes` are the shapes' own.
pub(super) fn lowest(
    placings: &[Placing],
    runs: &[Run],
    meshes: &[PtMesh<'_>],
    boxes: &[Aabb],
) -> f32 {
    let mut deep: Vec<(f32, &Placing)> = placings
        .iter()
        .map(|p| (placed_box(boxes[p.run], p.to).min.z, p))
        .filter(|(z, _)| *z < 0.0)
        .collect();
    deep.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut lowest = 0.0f64;
    for (z, placing) in deep {
        // The box of a thing that leans reaches lower than the thing does;
        // from here on not even the boxes reach lower than what was found.
        if f64::from(z) >= lowest {
            break;
        }
        let (row, up) = (placing.to.matrix3.row(2), placing.to.translation.z);
        let run = &runs[placing.run];
        let foot = run
            .places(&meshes[run.mesh])
            .map(|p| row.dot(p.as_dvec3()) + up)
            .reduce(|| f64::INFINITY, f64::min);
        lowest = lowest.min(foot);
    }
    lowest as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh<'a>(
        positions: &'a [[f32; 3]],
        normals: &'a [Vec3],
        indices: &'a [u32],
        transform: DAffine3,
    ) -> PtMesh<'a> {
        PtMesh {
            positions,
            uvs: &[],
            normals,
            colors: &[],
            indices,
            transform,
            surface: 0,
            light_class: 0,
            runs: &[],
            serial: 0,
        }
    }

    const CORNERS: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    const UP: [Vec3; 3] = [Vec3::Z; 3];
    const ONE: [u32; 3] = [0, 1, 2];

    /// The same slices handed over twice are one stored shape, placed twice;
    /// a copy of them is a shape of its own; and a glowing triangle placed at
    /// twice the size glows four times as much.
    #[test]
    fn a_mesh_handed_over_twice_is_stored_once_and_placed_twice() {
        let copy = CORNERS;
        let away = DAffine3::from_translation(DVec3::new(5.0, 0.0, -2.0));
        let bigger = DAffine3::from_scale(DVec3::splat(2.0));
        let meshes = [
            mesh(&CORNERS, &UP, &ONE, away),
            mesh(&CORNERS, &UP, &ONE, bigger),
            mesh(&copy, &UP, &ONE, away),
        ];
        let layout = lay_out(&meshes);
        assert_eq!(layout.runs.len(), 2, "the copy's shape and the shared one");
        let placed: Vec<_> = layout
            .placings
            .iter()
            .map(|p| (p.run, p.to, p.mesh))
            .collect();
        assert_eq!(placed, [(0, away, 0), (0, bigger, 1), (1, away, 2)]);
        // Both are kept in their own space, so that moving one moves nothing
        // that is stored.
        let runs: Vec<&Run> = layout.runs.iter().collect();
        let stored = store(&runs, &meshes);
        assert_eq!(stored.positions[0], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(stored.positions[3], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(stored.triangles, [[0, 1, 2, 0], [3, 4, 5, 0]]);
        assert!(stored.local.is_empty());
        let glow = PtSurface {
            emission: [1.0; 3],
            ..Default::default()
        };
        let (emitters, total) = emitters_of(&layout.placings, &layout.runs, &meshes, &[glow]);
        assert_eq!(emitters.len(), 3);
        assert!((total - 0.5 * (1.0 + 1.0 + 4.0)).abs() < 1e-5, "{total}");
        assert_eq!(emitters[2][1], 1.0, "the shares end at all of it");
    }

    /// A placing that flattens its mesh cannot be undone, so the rays could
    /// not be carried into it: such a mesh goes into the world instead, and
    /// its own space is kept beside.
    #[test]
    fn a_flattened_mesh_is_moved_into_the_world() {
        let flat = DAffine3::from_scale_rotation_translation(
            DVec3::new(1.0, 1.0, 0.0),
            glam::DQuat::IDENTITY,
            DVec3::new(0.0, 0.0, 3.0),
        );
        let meshes = [
            mesh(&CORNERS, &UP, &ONE, DAffine3::IDENTITY),
            mesh(&CORNERS, &UP, &ONE, flat),
        ];
        let layout = lay_out(&meshes);
        assert_eq!(layout.runs.len(), 2);
        // First, whatever the order they came in, under a placing that moves
        // nothing, and still known for the mesh it was.
        assert_eq!(layout.runs[0].flattened, Some(flat));
        assert_eq!(layout.placings[0].to, DAffine3::IDENTITY);
        assert_eq!(layout.placings[0].mesh, 1);
        let runs: Vec<&Run> = layout.runs.iter().collect();
        let stored = store(&runs, &meshes);
        assert_eq!(stored.positions[1], [1.0, 0.0, 3.0, 1.0]);
        assert_eq!(stored.local.len(), 6);
        assert_eq!(stored.local[2], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(stored.local[3], [0.0, 0.0, 1.0, 0.0]);
        // The way it was squashed is the way it faces.
        assert_eq!(stored.normals[0], [0.0, 0.0, 1.0, 0.0]);
    }

    /// Normals go along with a squashed, turned or mirrored mesh as its
    /// inverse's transpose has them, and with one that has no inverse as they
    /// ought to.
    #[test]
    fn normals_are_carried_through_a_map_without_an_inverse() {
        let lean = glam::DMat3::from_rotation_x(0.7);
        for scale in [
            DVec3::new(2.0, 0.5, 1.0),
            DVec3::new(-1.0, 1.0, 3.0),
            DVec3::splat(1e-7),
        ] {
            let m = lean * DMat3::from_diagonal(scale);
            let n = DVec3::new(0.3, -0.5, 0.8);
            let (ours, theirs) = (turns_normals(m) * n, m.inverse().transpose() * n);
            assert!(
                (ours.normalize() - theirs.normalize()).length() < 1e-9,
                "{scale}: {ours} and {theirs}"
            );
        }
        let flat = lean * DMat3::from_diagonal(DVec3::new(1.0, 1.0, 0.0));
        let up = (turns_normals(flat) * DVec3::new(0.2, 0.0, 0.9)).normalize();
        assert!((up - lean * DVec3::Z).length() < 1e-9, "{up}");
    }

    /// A shape its owner has numbered is known again in the next scene, moved
    /// or not; another number, or another material on it, is another shape.
    #[test]
    fn a_numbered_shape_is_known_again() {
        let numbered = |serial, surface, transform| PtMesh {
            serial,
            surface,
            light_class: 0,
            ..mesh(&CORNERS, &UP, &ONE, transform)
        };
        let moved = DAffine3::from_translation(DVec3::X);
        let one = |m: PtMesh<'_>| lay_out(&[m]).runs.remove(0);
        let first = one(numbered(7, 0, DAffine3::IDENTITY));
        assert!(one(numbered(7, 0, moved)).shape.is_still(&first.shape));
        assert!(!one(numbered(8, 0, moved)).shape.is_still(&first.shape));
        assert!(!one(numbered(7, 1, moved)).shape.is_still(&first.shape));
        let plain = one(numbered(0, 0, DAffine3::IDENTITY));
        assert!(!plain.shape.is_still(&plain.shape), "one without a number");
        // Other triangles at the same place make another key.
        let turned = [0u32, 2, 1];
        let meshes = [
            mesh(&CORNERS, &UP, &ONE, moved),
            mesh(&CORNERS, &UP, &turned, moved),
        ];
        let layout = lay_out(&meshes);
        assert_ne!(
            layout.runs[0].key(&meshes[0]),
            layout.runs[1].key(&meshes[1])
        );
    }

    /// What somebody makes of a scene in a step is like it; another file, or
    /// the same with a forest put in, is not.
    #[test]
    fn a_scene_is_like_one_it_was_made_from() {
        let scene = |placings, triangles| Extent {
            placings,
            triangles,
        };
        let room = scene(200, 400_000);
        for (placings, triangles, like) in [
            (200, 400_000, true),
            (1, 12, true),
            (201, 410_000, true),
            (300, 600_000, true),
            (400, 400_000, false),
            (200, 1_000_000, false),
        ] {
            let now = scene(placings, triangles);
            assert_eq!(now.like(&room), like, "{placings}, {triangles}");
        }
        // The first things put into an empty one are little enough.
        assert!(scene(6, 5_000).like(&scene(0, 0)));
        assert!(!scene(6, 50_000).like(&scene(0, 0)));
    }

    /// Where a mesh changes surface part way.
    #[test]
    fn a_mesh_wears_what_its_runs_say() {
        let indices = [0u32, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2];
        let runs = [(3u32, 5u32), (9, 6)];
        let mut m = mesh(&CORNERS, &UP, &indices, DAffine3::IDENTITY);
        m.runs = &runs;
        let worn = |m: &PtMesh<'_>| -> Vec<(usize, usize, u32)> {
            m.wears()
                .iter()
                .map(|w| (w.from, w.to, w.surface))
                .collect()
        };
        assert_eq!(worn(&m), [(0, 1, 0), (1, 3, 5), (3, 4, 6)]);
        // From the first triangle on, what the mesh is said to wear is worn
        // nowhere.
        let whole = [(0u32, 5u32)];
        m.runs = &whole;
        assert_eq!(worn(&m), [(0, 4, 5)]);
        m.runs = &[];
        assert_eq!(worn(&m), [(0, 4, 0)]);
        let layout = lay_out(&[m]);
        let stored = store(
            &[&layout.runs[0]],
            &[mesh(&CORNERS, &UP, &indices, DAffine3::IDENTITY)],
        );
        assert_eq!(stored.triangles.len(), 4);
    }

    /// How far down a scene goes is its own depth, not its boxes'.
    #[test]
    fn the_lowest_point_is_a_vertex() {
        let lean = DAffine3::from_rotation_translation(
            glam::DQuat::from_rotation_x(0.5),
            DVec3::new(0.0, 0.0, -1.0),
        );
        let meshes = [
            mesh(&CORNERS, &UP, &ONE, lean),
            mesh(&CORNERS, &UP, &ONE, DAffine3::from_translation(DVec3::Z)),
        ];
        let layout = lay_out(&meshes);
        let boxes: Vec<Aabb> = layout
            .runs
            .iter()
            .map(|r| r.bounds(&meshes[r.mesh]))
            .collect();
        let foot = |l: &Layout, m: &[PtMesh<'_>]| lowest(&l.placings, &l.runs, m, &boxes);
        assert_eq!(foot(&layout, &meshes), -1.0);
        let above = lay_out(&meshes[1..]);
        assert_eq!(foot(&above, &meshes[1..]), 0.0);
    }
}
