//! Snapping to geometry: vertices, edges, midpoints and faces.
//!
//! # The rule that shapes everything here
//!
//! **The index excludes whatever is moving.** §2.4 states it and it is not a
//! detail: a selection that can snap to itself locks solid the instant the drag
//! begins, because the nearest vertex to a moving vertex is itself, at distance
//! zero, always. Every candidate in a [`SnapWorld`] is geometry that will still
//! be where it is when the drag ends.
//!
//! # Why the index is built once, at the start
//!
//! Nothing outside the selection moves during a transform, so the candidate set
//! cannot change. Building it per frame would be the same answer at a hundred
//! times the cost, and the cost is proportional to the scene.
//!
//! # Why resolution is in screen space
//!
//! "Within fourteen pixels of the cursor" is a tolerance a user can see and that
//! behaves the same whether they are zoomed in on a bolt or looking at a
//! building. A world-space radius is neither: it catches everything when zoomed
//! out and nothing when zoomed in, and the user has to keep adjusting it. §4.9
//! makes the same argument for picking, and for the same reason — the pick
//! tolerance being in screen space is most of why picking feels right.
//!
//! Faces are the exception and are resolved by a ray, because a face is a
//! surface rather than a point: what the user means by snapping to one is the
//! place on it that they are pointing at.

use glam::{DVec3, Vec2, Vec4};
use kreate_render::Camera;

/// What a snap looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// Round the *change* to an increment. Needs no geometry.
    #[default]
    Increment,
    /// Whatever is under the cursor: a vertex, an edge's middle or a face's
    /// centre if one is near, else a point along an edge, else the face —
    /// Blender's Vertex + Edge + Face with its midpoints and centres, what
    /// `B` turns on.
    Element,
    Vertex,
    Edge,
    /// The middle of an edge, which is what centring something on a face wants.
    EdgeMidpoint,
    /// The point on a face under the cursor.
    Face,
    /// The centre of a face: what centring one part on another wants.
    FaceCentre,
}

impl Mode {
    /// Every mode, in the order the header lists them.
    pub const ALL: [Mode; 7] = [
        Mode::Increment,
        Mode::Element,
        Mode::Vertex,
        Mode::Edge,
        Mode::EdgeMidpoint,
        Mode::Face,
        Mode::FaceCentre,
    ];

    /// The catalog key for the header's name of it.
    pub fn label_key(self) -> &'static str {
        match self {
            Mode::Increment => "snap-increment",
            Mode::Element => "snap-element",
            Mode::Vertex => "snap-vertex",
            Mode::Edge => "snap-edge",
            Mode::EdgeMidpoint => "snap-midpoint",
            Mode::Face => "snap-face",
            Mode::FaceCentre => "snap-face-centre",
        }
    }

    /// Whether this mode needs a [`SnapWorld`] to resolve.
    pub fn needs_geometry(self) -> bool {
        !matches!(self, Mode::Increment)
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Increment => "increment",
            Mode::Element => "vertex/edge/face",
            Mode::Vertex => "vertex",
            Mode::Edge => "edge",
            Mode::EdgeMidpoint => "midpoint",
            Mode::Face => "face",
            Mode::FaceCentre => "face centre",
        }
    }

    /// The next mode, for a key that cycles through them.
    pub fn next(self) -> Self {
        match self {
            Mode::Increment => Mode::Element,
            Mode::Element => Mode::Vertex,
            Mode::Vertex => Mode::Edge,
            Mode::Edge => Mode::EdgeMidpoint,
            Mode::EdgeMidpoint => Mode::Face,
            Mode::Face => Mode::FaceCentre,
            Mode::FaceCentre => Mode::Increment,
        }
    }
}

/// How near the cursor a candidate has to be, in viewport pixels.
///
/// Larger than the pick tolerance, because a snap is a deliberate request: the
/// user has chosen a snap mode and is looking for something to catch on.
pub const RADIUS_PX: f32 = 14.0;

/// Opaque lazy BVH cache held by [`SnapWorld`].
///
/// Exposed only so callers may construct [`SnapWorld`] with struct update syntax
/// (`..SnapWorld::default()`) without accessing internal BVH structures.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct SnapCache(std::sync::OnceLock<std::sync::Arc<SnapIndex>>);

impl Clone for SnapCache {
    fn clone(&self) -> Self {
        let cell = std::sync::OnceLock::new();
        if let Some(built) = self.0.get() {
            let _ = cell.set(std::sync::Arc::clone(built));
        }
        Self(cell)
    }
}

/// The geometry a drag may snap to: everything that is not moving.
#[derive(Clone, Debug, Default)]
pub struct SnapWorld {
    pub verts: Vec<DVec3>,
    pub edges: Vec<[DVec3; 2]>,
    pub tris: Vec<[DVec3; 3]>,
    /// Each face's centre: the mean of its corners.
    pub centres: Vec<DVec3>,
    /// Which centre each triangle's face has, by index into `centres`.
    pub tri_face: Vec<u32>,
    /// Lazily built spatial BVH index over the geometry above, shared across
    /// clones in O(1) via `Arc`.
    #[doc(hidden)]
    pub index: SnapCache,
}

/// Flat median-split BVH for sub-millisecond screen-space & ray snapping on
/// large 3D scenes and CAD assemblies.
#[derive(Debug)]
struct BvhNode {
    min: DVec3,
    max: DVec3,
    /// When `count > 0`, leaf covering `indices[start..start + count]`.
    /// When `count == 0`, interior node with children `start` and `right`.
    start: u32,
    count: u32,
    right: u32,
}

#[derive(Debug, Default)]
struct FlatBvh {
    nodes: Vec<BvhNode>,
    indices: Vec<u32>,
}

impl FlatBvh {
    fn build(bounds: &[(DVec3, DVec3)], leaf_size: usize) -> Self {
        let n = bounds.len();
        if n == 0 {
            return Self::default();
        }
        let mut indices: Vec<u32> = (0..n as u32).collect();
        let mut nodes = Vec::with_capacity((2 * n / leaf_size.max(1)).max(1));
        Self::build_rec(bounds, &mut indices, 0, n, leaf_size.max(1), &mut nodes);
        Self { nodes, indices }
    }

    fn build_rec(
        bounds: &[(DVec3, DVec3)],
        indices: &mut [u32],
        start: usize,
        end: usize,
        leaf_size: usize,
        nodes: &mut Vec<BvhNode>,
    ) -> u32 {
        let mut min = DVec3::splat(f64::INFINITY);
        let mut max = DVec3::splat(f64::NEG_INFINITY);
        for &idx in &indices[start..end] {
            let (lo, hi) = bounds[idx as usize];
            min = min.min(lo);
            max = max.max(hi);
        }
        let node_idx = nodes.len() as u32;
        let count = end - start;
        if count <= leaf_size {
            nodes.push(BvhNode {
                min,
                max,
                start: start as u32,
                count: count as u32,
                right: 0,
            });
            return node_idx;
        }
        let extent = max - min;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        let mid = start + count / 2;
        indices[start..end].select_nth_unstable_by(mid - start, |&a, &b| {
            let ca = (bounds[a as usize].0[axis] + bounds[a as usize].1[axis]) * 0.5;
            let cb = (bounds[b as usize].0[axis] + bounds[b as usize].1[axis]) * 0.5;
            ca.total_cmp(&cb)
        });
        nodes.push(BvhNode {
            min,
            max,
            start: 0,
            count: 0,
            right: 0,
        });
        let left = Self::build_rec(bounds, indices, start, mid, leaf_size, nodes);
        let right = Self::build_rec(bounds, indices, mid, end, leaf_size, nodes);
        nodes[node_idx as usize].start = left;
        nodes[node_idx as usize].right = right;
        node_idx
    }

    /// Visits every leaf whose world AABB projects within `radius_px` of `cursor`
    /// (or straddles the camera near plane).
    fn visit_screen(
        &self,
        cursor: (f32, f32),
        radius_px: f32,
        proj: &FastProjector,
        mut on_item: impl FnMut(usize) -> f32,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let mut current_radius = radius_px;
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if !proj.aabb_near_cursor(node.min, node.max, cursor, current_radius) {
                continue;
            }
            if node.count > 0 {
                let s = node.start as usize;
                let e = s + node.count as usize;
                for &idx in &self.indices[s..e] {
                    current_radius = on_item(idx as usize);
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.right;
                stack[sp + 1] = node.start;
                sp += 2;
            }
        }
    }

    /// Visits triangles front-to-back along a ray, pruning any node farther than
    /// the closest hit distance returned by `on_item`.
    fn visit_ray(
        &self,
        origin: DVec3,
        inv_dir: DVec3,
        mut best_t: f64,
        mut on_item: impl FnMut(usize, f64) -> f64,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = [(0u32, 0.0f64); 64];
        let mut sp = 0usize;
        if let Some(t) = ray_aabb(
            origin,
            inv_dir,
            self.nodes[0].min,
            self.nodes[0].max,
            best_t,
        ) {
            stack[0] = (0, t);
            sp = 1;
        }
        while sp > 0 {
            sp -= 1;
            let (idx, t_entry) = stack[sp];
            if t_entry >= best_t {
                continue;
            }
            let node = &self.nodes[idx as usize];
            if node.count > 0 {
                let s = node.start as usize;
                let e = s + node.count as usize;
                for &item in &self.indices[s..e] {
                    best_t = on_item(item as usize, best_t);
                }
            } else {
                let left = node.start;
                let right = node.right;
                let tl = ray_aabb(
                    origin,
                    inv_dir,
                    self.nodes[left as usize].min,
                    self.nodes[left as usize].max,
                    best_t,
                );
                let tr = ray_aabb(
                    origin,
                    inv_dir,
                    self.nodes[right as usize].min,
                    self.nodes[right as usize].max,
                    best_t,
                );
                match (tl, tr) {
                    (Some(a), Some(b)) if sp + 2 <= stack.len() => {
                        // Push farther child first so nearer child pops first.
                        if a <= b {
                            stack[sp] = (right, b);
                            stack[sp + 1] = (left, a);
                        } else {
                            stack[sp] = (left, a);
                            stack[sp + 1] = (right, b);
                        }
                        sp += 2;
                    }
                    (Some(a), None) if sp < stack.len() => {
                        stack[sp] = (left, a);
                        sp += 1;
                    }
                    (None, Some(b)) if sp < stack.len() => {
                        stack[sp] = (right, b);
                        sp += 1;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[derive(Debug)]
struct SnapIndex {
    verts: FlatBvh,
    edges: FlatBvh,
    centres: FlatBvh,
    tris: FlatBvh,
    vert_count: usize,
    edge_count: usize,
    centre_count: usize,
    tri_count: usize,
}

impl SnapIndex {
    fn build(world: &SnapWorld) -> Self {
        let vert_bounds: Vec<(DVec3, DVec3)> = world.verts.iter().map(|&p| (p, p)).collect();
        let edge_bounds: Vec<(DVec3, DVec3)> = world
            .edges
            .iter()
            .map(|e| (e[0].min(e[1]), e[0].max(e[1])))
            .collect();
        let centre_bounds: Vec<(DVec3, DVec3)> = world.centres.iter().map(|&p| (p, p)).collect();
        let tri_bounds: Vec<(DVec3, DVec3)> = world
            .tris
            .iter()
            .map(|t| (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2])))
            .collect();
        Self {
            verts: FlatBvh::build(&vert_bounds, 32),
            edges: FlatBvh::build(&edge_bounds, 32),
            centres: FlatBvh::build(&centre_bounds, 32),
            tris: FlatBvh::build(&tri_bounds, 16),
            vert_count: world.verts.len(),
            edge_count: world.edges.len(),
            centre_count: world.centres.len(),
            tri_count: world.tris.len(),
        }
    }
}

/// Precomputed camera projection matrix + eye position, computed once per
/// `resolve()` instead of once per vertex/edge endpoint.
struct FastProjector {
    eye: DVec3,
    vp: glam::Mat4,
    viewport: (f32, f32),
}

impl FastProjector {
    fn new(camera: &Camera, viewport: (f32, f32)) -> Self {
        let aspect = (viewport.0 / viewport.1.max(1.0)) as f64;
        Self {
            eye: camera.eye(),
            vp: camera.view_projection(aspect),
            viewport,
        }
    }

    #[inline]
    fn project(&self, point: DVec3) -> Option<(f32, f32)> {
        let relative = point - self.eye;
        let clip =
            self.vp * Vec4::new(relative.x as f32, relative.y as f32, relative.z as f32, 1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let inv_w = 1.0 / clip.w;
        let ndc_x = clip.x * inv_w;
        let ndc_y = clip.y * inv_w;
        Some((
            (ndc_x * 0.5 + 0.5) * self.viewport.0,
            (0.5 - ndc_y * 0.5) * self.viewport.1,
        ))
    }

    /// Returns `false` only when all 8 AABB corners are guaranteed behind the
    /// camera or outside `[cursor ± radius_px]` on screen.
    #[inline]
    fn aabb_near_cursor(&self, min: DVec3, max: DVec3, cursor: (f32, f32), radius_px: f32) -> bool {
        let xs = [min.x, max.x];
        let ys = [min.y, max.y];
        let zs = [min.z, max.z];
        let mut s_min_x = f32::INFINITY;
        let mut s_max_x = f32::NEG_INFINITY;
        let mut s_min_y = f32::INFINITY;
        let mut s_max_y = f32::NEG_INFINITY;
        let mut any_in_front = false;
        let mut any_behind = false;
        for &x in &xs {
            for &y in &ys {
                for &z in &zs {
                    let rel = DVec3::new(x, y, z) - self.eye;
                    let clip = self.vp * Vec4::new(rel.x as f32, rel.y as f32, rel.z as f32, 1.0);
                    if clip.w <= 0.0 {
                        any_behind = true;
                    } else {
                        any_in_front = true;
                        let inv_w = 1.0 / clip.w;
                        let sx = (clip.x * inv_w * 0.5 + 0.5) * self.viewport.0;
                        let sy = (0.5 - clip.y * inv_w * 0.5) * self.viewport.1;
                        s_min_x = s_min_x.min(sx);
                        s_max_x = s_max_x.max(sx);
                        s_min_y = s_min_y.min(sy);
                        s_max_y = s_max_y.max(sy);
                    }
                }
            }
        }
        if !any_in_front {
            return false;
        }
        if any_behind {
            // Box straddles the camera plane — conservatively descend.
            return true;
        }
        cursor.0 >= s_min_x - radius_px
            && cursor.0 <= s_max_x + radius_px
            && cursor.1 >= s_min_y - radius_px
            && cursor.1 <= s_max_y + radius_px
    }
}

#[inline]
fn ray_aabb(origin: DVec3, inv_dir: DVec3, min: DVec3, max: DVec3, max_t: f64) -> Option<f64> {
    let (t0, t1) = ((min - origin) * inv_dir, (max - origin) * inv_dir);
    // Zero times infinity: the ray runs in the plane of this side, which is
    // within the slab all the way along.
    let within = t0.is_nan_mask() | t1.is_nan_mask();
    let near = DVec3::select(within, DVec3::NEG_INFINITY, t0.min(t1));
    let far = DVec3::select(within, DVec3::INFINITY, t0.max(t1));
    let tmin = near.max_element().max(0.0);
    let tmax = far.min_element().min(max_t);
    (tmax >= tmin).then_some(tmin)
}

impl SnapWorld {
    pub fn is_empty(&self) -> bool {
        self.verts.is_empty() && self.edges.is_empty() && self.tris.is_empty()
    }

    fn index(&self) -> &SnapIndex {
        self.index
            .0
            .get_or_init(|| std::sync::Arc::new(SnapIndex::build(self)))
    }

    /// Adds a mesh's geometry, in world space, skipping the vertices given.
    ///
    /// `moving` is what the transform is about to displace, sorted. An edge or a
    /// face with *any* moving vertex is skipped whole: half of it would move and
    /// the point snapped to would not be where it appeared to be.
    pub fn add_mesh(
        &mut self,
        mesh: &kreate_mesh::MeshData,
        to_world: &glam::DAffine3,
        moving: &[u32],
    ) {
        let positions = mesh.positions();
        let has_moving = !moving.is_empty();
        let is_moving = |v: u32| has_moving && moving.binary_search(&v).is_ok();
        let world = |v: u32| -> DVec3 {
            let p = positions[v as usize];
            to_world.transform_point3(DVec3::new(p.x as f64, p.y as f64, p.z as f64))
        };

        self.verts.reserve(mesh.num_verts() as usize);
        if has_moving {
            for v in 0..mesh.num_verts() {
                if !is_moving(v) {
                    self.verts.push(world(v));
                }
            }
        } else {
            for p in positions {
                self.verts.push(
                    to_world.transform_point3(DVec3::new(p.x as f64, p.y as f64, p.z as f64)),
                );
            }
        }
        self.edges.reserve(mesh.num_edges() as usize);
        for edge in mesh.edges() {
            if is_moving(edge[0]) || is_moving(edge[1]) {
                continue;
            }
            self.edges.push([world(edge[0]), world(edge[1])]);
        }
        self.centres.reserve(mesh.num_faces() as usize);
        for face in 0..mesh.num_faces() {
            let ring = mesh.face_verts(face);
            if ring.len() < 3 || (has_moving && ring.iter().any(|v| is_moving(*v))) {
                continue;
            }
            self.centres.push(centre(ring.iter().map(|v| world(*v))));
            let face_index = self.centres.len() as u32 - 1;
            // A fan, which is enough for a ray test against a planar face and
            // close enough for one that is not. A face being snapped to is being
            // pointed at, so an exact triangulation would buy nothing a user
            // could see.
            let p0 = world(ring[0]);
            for i in 1..ring.len() - 1 {
                self.tris.push([p0, world(ring[i]), world(ring[i + 1])]);
                self.tri_face.push(face_index);
            }
        }
        // Reset cached index if geometry was appended after an earlier resolve.
        let _ = self.index.0.take();
    }
}

impl SnapWorld {
    /// Adds only the part of a mesh that `only` names — its vertices, and the
    /// edges and faces made of nothing else — in world space. What a snap
    /// base is picked from: the points of what is about to move.
    pub fn add_mesh_only(
        &mut self,
        mesh: &kreate_mesh::MeshData,
        to_world: &glam::DAffine3,
        only: &[u32],
    ) {
        let listed = |v: u32| only.binary_search(&v).is_ok();
        let positions = mesh.positions();
        let world = |v: u32| -> DVec3 {
            let p = positions[v as usize];
            to_world.transform_point3(DVec3::new(p.x as f64, p.y as f64, p.z as f64))
        };
        for &v in only {
            if v < mesh.num_verts() {
                self.verts.push(world(v));
            }
        }
        for edge in mesh.edges() {
            if listed(edge[0]) && listed(edge[1]) {
                self.edges.push([world(edge[0]), world(edge[1])]);
            }
        }
        for face in 0..mesh.num_faces() {
            let ring = mesh.face_verts(face);
            if ring.len() < 3 || !ring.iter().all(|v| listed(*v)) {
                continue;
            }
            self.centres.push(centre(ring.iter().map(|v| world(*v))));
            let face_index = self.centres.len() as u32 - 1;
            let p0 = world(ring[0]);
            for i in 1..ring.len() - 1 {
                self.tris.push([p0, world(ring[i]), world(ring[i + 1])]);
                self.tri_face.push(face_index);
            }
        }
        let _ = self.index.0.take();
    }
}

/// The mean of some points.
fn centre(points: impl Iterator<Item = DVec3>) -> DVec3 {
    let (sum, n) = points.fold((DVec3::ZERO, 0usize), |(s, n), p| (s + p, n + 1));
    sum / n.max(1) as f64
}

/// What kind of thing a snap caught, for drawing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Vertex,
    Edge,
    /// The middle of an edge.
    Midpoint,
    Face,
    /// The centre of a face.
    Centre,
}

impl Element {
    pub fn label(self) -> &'static str {
        match self {
            Element::Vertex => "vertex",
            Element::Edge => "edge",
            Element::Midpoint => "midpoint",
            Element::Face => "face",
            Element::Centre => "centre",
        }
    }
}

/// A point a drag can snap to.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub point: DVec3,
    pub element: Element,
    /// Distance from the cursor in pixels, for choosing between candidates.
    pub distance_px: f32,
}

/// Finds what the cursor is near, or `None` if nothing is within the radius.
pub fn resolve(
    world: &SnapWorld,
    mode: Mode,
    cursor: (f32, f32),
    camera: &Camera,
    viewport: (f32, f32),
) -> Option<Hit> {
    if world.is_empty() {
        return None;
    }
    let proj = FastProjector::new(camera, viewport);
    match mode {
        Mode::Increment => None,
        // The points first — corners, edges' middles, faces' centres — the
        // nearest of them to the cursor: each is a place someone aims at, and
        // a middle could never be caught if sliding along the edge, which is
        // always nearer, came first. Then a point along an edge, then the
        // face: the smaller thing is the more deliberate aim, and a corner
        // could never be caught if the face around it always won.
        Mode::Element => nearest_of_points(world, cursor, &proj)
            .or_else(|| nearest_on_edges(world, cursor, &proj))
            .or_else(|| under_cursor(world, cursor, camera, viewport)),
        Mode::Vertex => nearest_vert(world, cursor, &proj),
        Mode::EdgeMidpoint => nearest_midpoint(world, cursor, &proj),
        Mode::Edge => nearest_on_edges(world, cursor, &proj),
        Mode::Face => under_cursor(world, cursor, camera, viewport),
        // The centre nearest the cursor; failing that, the centre of the face
        // under it, so a large face is caught from anywhere on it.
        Mode::FaceCentre => nearest_centre(world, cursor, &proj)
            .or_else(|| centre_under_cursor(world, cursor, camera, viewport)),
    }
}

/// The places a sketch catches on what is modelled: the nearest corner,
/// edge middle or face centre within reach, then a point along an edge.
/// [`Mode::Element`] without the face, which would catch from anywhere over
/// a part — a face's centre is caught only near it.
pub fn resolve_points_and_edges(
    world: &SnapWorld,
    cursor: (f32, f32),
    camera: &Camera,
    viewport: (f32, f32),
) -> Option<Hit> {
    if world.is_empty() {
        return None;
    }
    let proj = FastProjector::new(camera, viewport);
    nearest_of_points(world, cursor, &proj).or_else(|| nearest_on_edges(world, cursor, &proj))
}

/// The nearest corner, edge middle or face centre to the cursor; on a tie a
/// corner, then a middle, as the smaller aim.
fn nearest_of_points(world: &SnapWorld, cursor: (f32, f32), proj: &FastProjector) -> Option<Hit> {
    let corner = nearest_vert(world, cursor, proj);
    let middle = nearest_midpoint(world, cursor, proj);
    let centre = nearest_centre(world, cursor, proj);
    [corner, middle, centre]
        .into_iter()
        .flatten()
        .fold(None, |best: Option<Hit>, hit| match best {
            Some(b) if b.distance_px <= hit.distance_px => Some(b),
            _ => Some(hit),
        })
}

fn nearest_vert(world: &SnapWorld, cursor: (f32, f32), proj: &FastProjector) -> Option<Hit> {
    let idx = world.index();
    let mut best: Option<Hit> = None;
    let mut test = |point: DVec3| -> f32 {
        let limit = best.map_or(RADIUS_PX, |b| b.distance_px);
        if let Some(px) = proj.project(point) {
            let distance = (px.0 - cursor.0).hypot(px.1 - cursor.1);
            if distance <= limit && best.is_none_or(|b| distance < b.distance_px) {
                best = Some(Hit {
                    point,
                    element: Element::Vertex,
                    distance_px: distance,
                });
                return distance;
            }
        }
        limit
    };
    idx.verts
        .visit_screen(cursor, RADIUS_PX, proj, |i| test(world.verts[i]));
    for &point in world.verts.get(idx.vert_count..).unwrap_or(&[]) {
        test(point);
    }
    best
}

fn nearest_midpoint(world: &SnapWorld, cursor: (f32, f32), proj: &FastProjector) -> Option<Hit> {
    let idx = world.index();
    let mut best: Option<Hit> = None;
    let mut test = |edge: &[DVec3; 2]| -> f32 {
        let limit = best.map_or(RADIUS_PX, |b| b.distance_px);
        let point = (edge[0] + edge[1]) * 0.5;
        if let Some(px) = proj.project(point) {
            let distance = (px.0 - cursor.0).hypot(px.1 - cursor.1);
            if distance <= limit && best.is_none_or(|b| distance < b.distance_px) {
                best = Some(Hit {
                    point,
                    element: Element::Midpoint,
                    distance_px: distance,
                });
                return distance;
            }
        }
        limit
    };
    idx.edges
        .visit_screen(cursor, RADIUS_PX, proj, |i| test(&world.edges[i]));
    for edge in world.edges.get(idx.edge_count..).unwrap_or(&[]) {
        test(edge);
    }
    best
}

fn nearest_centre(world: &SnapWorld, cursor: (f32, f32), proj: &FastProjector) -> Option<Hit> {
    let idx = world.index();
    let mut best: Option<Hit> = None;
    let mut test = |point: DVec3| -> f32 {
        let limit = best.map_or(RADIUS_PX, |b| b.distance_px);
        if let Some(px) = proj.project(point) {
            let distance = (px.0 - cursor.0).hypot(px.1 - cursor.1);
            if distance <= limit && best.is_none_or(|b| distance < b.distance_px) {
                best = Some(Hit {
                    point,
                    element: Element::Centre,
                    distance_px: distance,
                });
                return distance;
            }
        }
        limit
    };
    idx.centres
        .visit_screen(cursor, RADIUS_PX, proj, |i| test(world.centres[i]));
    for &point in world.centres.get(idx.centre_count..).unwrap_or(&[]) {
        test(point);
    }
    best
}

/// The nearest point *along* an edge, rather than at its ends.
///
/// Resolved on the projected segment and then mapped back along the edge, so
/// that sliding towards a long edge catches the part of it beside the cursor
/// rather than whichever end happens to be closer.
fn nearest_on_edges(world: &SnapWorld, cursor: (f32, f32), proj: &FastProjector) -> Option<Hit> {
    let idx = world.index();
    let mut best: Option<Hit> = None;
    let mut test = |edge: &[DVec3; 2]| -> f32 {
        let limit = best.map_or(RADIUS_PX, |b| b.distance_px);
        let (Some(a), Some(b)) = (proj.project(edge[0]), proj.project(edge[1])) else {
            return limit;
        };
        let ab = Vec2::new(b.0 - a.0, b.1 - a.1);
        let ap = Vec2::new(cursor.0 - a.0, cursor.1 - a.1);
        let length2 = ab.length_squared();
        // A degenerate projection — an edge seen end-on — has no direction to
        // slide along. Its endpoints are still candidates through the vertex
        // mode, so nothing is lost by skipping it here.
        if length2 < 1e-6 {
            return limit;
        }
        let t = (ap.dot(ab) / length2).clamp(0.0, 1.0);
        let on_screen = (a.0 + ab.x * t, a.1 + ab.y * t);
        let distance = (on_screen.0 - cursor.0).hypot(on_screen.1 - cursor.1);
        if distance <= limit && best.is_none_or(|b| distance < b.distance_px) {
            // The same fraction along the edge in world space. Not exact under
            // perspective — the screen midpoint of a receding edge is not its world
            // midpoint — and near enough for a snap the user is aiming by eye.
            let point = edge[0] + (edge[1] - edge[0]) * t as f64;
            best = Some(Hit {
                point,
                element: Element::Edge,
                distance_px: distance,
            });
            return distance;
        }
        limit
    };
    idx.edges
        .visit_screen(cursor, RADIUS_PX, proj, |i| test(&world.edges[i]));
    for edge in world.edges.get(idx.edge_count..).unwrap_or(&[]) {
        test(edge);
    }
    best
}

fn cursor_ray(cursor: (f32, f32), camera: &Camera, viewport: (f32, f32)) -> (DVec3, DVec3, DVec3) {
    let aspect = (viewport.0 / viewport.1.max(1.0)) as f64;
    let ndc = glam::Vec2::new(
        cursor.0 / viewport.0.max(1.0) * 2.0 - 1.0,
        1.0 - cursor.1 / viewport.1.max(1.0) * 2.0,
    );
    let (origin, dir) = camera.ray(ndc, aspect);
    let inv = DVec3::new(
        if dir.x.abs() > 1e-18 {
            1.0 / dir.x
        } else {
            f64::INFINITY
        },
        if dir.y.abs() > 1e-18 {
            1.0 / dir.y
        } else {
            f64::INFINITY
        },
        if dir.z.abs() > 1e-18 {
            1.0 / dir.z
        } else {
            f64::INFINITY
        },
    );
    (origin, dir, inv)
}

/// Where a ray through the cursor first meets a face.
fn under_cursor(
    world: &SnapWorld,
    cursor: (f32, f32),
    camera: &Camera,
    viewport: (f32, f32),
) -> Option<Hit> {
    let (origin, direction, inv_dir) = cursor_ray(cursor, camera, viewport);
    let idx = world.index();
    let mut nearest: Option<(f64, DVec3)> = None;
    idx.tris
        .visit_ray(origin, inv_dir, f64::INFINITY, |i, best_t| {
            if let Some(t) = ray_triangle(origin, direction, &world.tris[i]) {
                if t < best_t {
                    nearest = Some((t, origin + direction * t));
                    return t;
                }
            }
            best_t
        });
    for tri in world.tris.get(idx.tri_count..).unwrap_or(&[]) {
        if let Some(t) = ray_triangle(origin, direction, tri) {
            if nearest.is_none_or(|(best, _)| t < best) {
                nearest = Some((t, origin + direction * t));
            }
        }
    }
    nearest.map(|(_, point)| Hit {
        point,
        element: Element::Face,
        // A face hit is under the cursor by construction, so there is no
        // distance to rank it by. Zero, which also means it beats nothing.
        distance_px: 0.0,
    })
}

/// The centre of the face under the cursor: the nearest face a ray through
/// the cursor meets, wherever on it the cursor is.
fn centre_under_cursor(
    world: &SnapWorld,
    cursor: (f32, f32),
    camera: &Camera,
    viewport: (f32, f32),
) -> Option<Hit> {
    let (origin, direction, inv_dir) = cursor_ray(cursor, camera, viewport);
    let idx = world.index();
    let mut nearest: Option<(f64, usize)> = None;
    idx.tris
        .visit_ray(origin, inv_dir, f64::INFINITY, |i, best_t| {
            if let Some(t) = ray_triangle(origin, direction, &world.tris[i]) {
                if t < best_t {
                    nearest = Some((t, i));
                    return t;
                }
            }
            best_t
        });
    for (offset, tri) in world
        .tris
        .get(idx.tri_count..)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        if let Some(t) = ray_triangle(origin, direction, tri) {
            if nearest.is_none_or(|(best, _)| t < best) {
                nearest = Some((t, idx.tri_count + offset));
            }
        }
    }
    let (_, tri) = nearest?;
    let face = *world.tri_face.get(tri)? as usize;
    Some(Hit {
        point: *world.centres.get(face)?,
        element: Element::Centre,
        distance_px: 0.0,
    })
}

/// Möller–Trumbore, double sided.
///
/// Double sided on purpose: a snap is aiming at a surface, and refusing the back
/// of one would make snapping stop working when the user orbits past it.
fn ray_triangle(origin: DVec3, direction: DVec3, tri: &[DVec3; 3]) -> Option<f64> {
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let h = direction.cross(e2);
    let a = e1.dot(h);
    if a.abs() < 1e-12 {
        return None;
    }
    let f = 1.0 / a;
    let s = origin - tri[0];
    let u = f * s.dot(h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = f * direction.dot(q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = f * e2.dot(q);
    (t > 1e-9).then_some(t)
}

/// A world point in viewport pixels, or `None` when it is behind the camera.
///
/// Camera-relative, because the view projection is built that way: §4.10 puts
/// the camera at the origin so that a scene far from the world origin does not
/// jitter, and a projection that forgot to subtract the eye would be wrong by
/// exactly the camera's position.
pub fn project(point: DVec3, camera: &Camera, viewport: (f32, f32)) -> Option<(f32, f32)> {
    FastProjector::new(camera, viewport).project(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bvh_snap_matches_vertex_edge_midpoint_and_face_on_multi_mesh_scene() {
        let mut world = SnapWorld::default();
        let cube = kreate_mesh::primitives::cube(1.0);
        // Populate 64 distinct cubes in a 4x4x4 grid so BVH builds multi-level trees.
        for x in 0..4 {
            for y in 0..4 {
                for z in 0..4 {
                    let xf = glam::DAffine3::from_translation(DVec3::new(
                        x as f64 * 3.0,
                        y as f64 * 3.0,
                        z as f64 * 3.0,
                    ));
                    world.add_mesh(&cube, &xf, &[]);
                }
            }
        }
        let camera = crate::startup::starting_camera();
        let viewport = (1280.0f32, 720.0f32);
        let corner = DVec3::new(0.5, 0.5, 0.5);
        let px = project(corner, &camera, viewport).expect("corner visible");

        let v_hit = resolve(&world, Mode::Vertex, px, &camera, viewport).expect("vertex hit");
        assert_eq!(v_hit.element, Element::Vertex);
        assert!((v_hit.point - corner).length() < 1e-5);

        let mid = DVec3::new(0.5, 0.0, 0.5);
        let mid_px = project(mid, &camera, viewport).expect("midpoint visible");
        let m_hit =
            resolve(&world, Mode::EdgeMidpoint, mid_px, &camera, viewport).expect("midpoint hit");
        assert_eq!(m_hit.element, Element::Midpoint);
        assert!((m_hit.point - mid).length() < 1e-5);

        let face_pt = DVec3::new(0.1, 0.1, 0.5);
        let f_px = project(face_pt, &camera, viewport).expect("face visible");
        let f_hit = resolve(&world, Mode::Face, f_px, &camera, viewport).expect("face hit");
        assert_eq!(f_hit.element, Element::Face);
        assert!((f_hit.point.z - 0.5).abs() < 1e-3);
    }

    /// A face caught in an orthographic view is caught where the pointer is,
    /// not where a perspective ray from the eye would have met it.
    #[test]
    fn a_face_is_caught_under_the_pointer_in_an_orthographic_view() {
        let mut world = SnapWorld::default();
        let cube = kreate_mesh::primitives::cube(4.0);
        world.add_mesh(&cube, &glam::DAffine3::IDENTITY, &[]);
        let camera = Camera {
            projection: kreate_render::Projection::Orthographic,
            // Well below the face, so that the two kinds of ray part.
            pivot: DVec3::new(0.0, 0.0, -5.0),
            rotation: glam::DQuat::IDENTITY,
            distance: 15.0,
            ..crate::startup::starting_camera()
        };
        let viewport = (1280.0f32, 720.0f32);
        let on_top = DVec3::new(1.4, -1.1, 2.0);
        let px = project(on_top, &camera, viewport).expect("in view");
        let hit = resolve(&world, Mode::Face, px, &camera, viewport).expect("the top");
        assert!((hit.point - on_top).length() < 1e-3, "{}", hit.point);
    }
}
